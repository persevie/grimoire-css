//! Resolve configured patterns through the capture attempt's root authority.
use super::{
    GrimoireCssError,
    directory_listing::{DirectoryListing, DirectoryPath, EntryType, ListedPath, ListingEntry},
    metadata_budget::{self, MetadataReservation},
    source_store::{DiscoveryKind, DiscoveryMetadata, SourceStore},
};
use glob::{MatchOptions, Pattern};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// The most listings that a walk holds ahead of itself at once. Measured on macOS arm64 (median
/// of 20 interleaved builds): 300 nested pages built 4.7 % slower with 64 than with 256 and 1.9 %
/// slower with 128; 5,000 nested pages built in the same time with each, and 256 had the highest
/// peak memory.
const AHEAD_DIRECTORIES: usize = 128;

/// The most admitted metadata bytes that a walk holds ahead of itself at once, a small part of the
/// process budget. It bounds directories with many entries. Each thread may take one more
/// listing after a portion reaches it.
const AHEAD_BYTES: usize = 1024 * 1024;

/// The fewest directories that a portion lists on several threads; below it the walk lists the
/// directory itself. Measured on macOS arm64 (median of 12 interleaved builds of 300 and of 5,000
/// nested pages): 2, 4 and 8 stayed within 2 % of each other.
const AHEAD_MINIMUM: usize = 4;

pub(crate) fn implicit_input_name_allowed(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| !name.starts_with('.') && name != "node_modules")
}

/// Implicit inputs leave out hidden names, `node_modules` and links. `listed` is the type that
/// the directory listing reported for `path`.
pub(crate) fn implicit_input_path_allowed(path: &Path, listed: EntryType) -> bool {
    path.file_name().is_some_and(implicit_input_name_allowed) && listed != EntryType::Symlink
}

#[cfg(feature = "analyzer")]
pub(crate) fn implicit_input_suffix_allowed(path: &Path) -> bool {
    path.components()
        .all(|component| implicit_input_name_allowed(component.as_os_str()))
}

#[cfg(feature = "analyzer")]
pub(crate) fn implicit_glob_match_allowed(root: &Path, pattern: &str, path: &Path) -> bool {
    let Some(prefix_end) = glob_prefix_end(pattern) else {
        return true;
    };
    path.strip_prefix(root.join(&pattern[..prefix_end]))
        .is_ok_and(implicit_input_suffix_allowed)
}

/// `path` as pattern text that matches only itself. A Windows device prefix (`\\?\`) is
/// path syntax, not a glob metacharacter.
pub(crate) fn literal_pattern(path: &Path) -> String {
    let text = path.to_string_lossy();
    let prefix_len = match path.components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().len(),
        _ => 0,
    };
    format!(
        "{}{}",
        &text[..prefix_len],
        Pattern::escape(&text[prefix_len..])
    )
}

fn glob_prefix_end(pattern: &str) -> Option<usize> {
    let first_meta = pattern.find(['*', '?', '[', ']'])?;
    Some(
        pattern[..first_meta]
            .rfind(std::path::is_separator)
            .map_or(0, |index| index + 1),
    )
}

/// What discovery observed of a matched path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Found {
    /// The listing of a canonical directory reported this kind, so the path is canonical.
    Listed(DiscoveryKind),
    /// The path is a link, was written by the author, lies below a directory that was listed
    /// under another path, or belongs to a session fork: membership resolves it in full.
    Resolve,
}

/// One path that a pattern matched. It takes the vector slot of a `PathBuf`.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DiscoveredPath {
    pub(crate) path: Box<Path>,
    pub(crate) found: Found,
}

impl ListingEntry for DiscoveredPath {
    fn owned_bytes(&self) -> usize {
        self.path.as_os_str().len()
    }
}

impl std::ops::Deref for DiscoveredPath {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

/// The kind of a listed entry when its path is its canonical path: the entry is not a link, the
/// directory was listed under its canonical path, and the store is not a session fork. A link,
/// a path the author wrote and every path of a session fork return `None`: they are resolved
/// in full.
pub(crate) fn listed_kind(
    store: &SourceStore,
    entry: &DirectoryPath<ListedPath>,
) -> Option<DiscoveryKind> {
    if !entry.derivable() || store.uses_retained_views() {
        return None;
    }
    match entry.kind? {
        EntryType::File => Some(DiscoveryKind::RegularFile),
        EntryType::Directory => Some(DiscoveryKind::Directory),
        EntryType::Other => Some(DiscoveryKind::Other),
        EntryType::Symlink => None,
    }
}

/// Lists the directory `path`. `listed` tells whether its listed kind made `path` canonical.
pub(crate) fn list(
    store: &SourceStore,
    path: &Path,
    listed: bool,
) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
    #[cfg(unix)]
    if listed {
        return store.derived_entries(path);
    }
    let _ = listed;
    store.listed_entries(path)
}

/// A path the author wrote; discovery resolves it in full.
fn written(
    store: &SourceStore,
    path: PathBuf,
) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
    store.collect_directory([Ok(ListedPath {
        path: path.into_boxed_path(),
        kind: None,
    })])
}

fn resolved(path: PathBuf) -> Result<DiscoveredPath, GrimoireCssError> {
    Ok(DiscoveredPath {
        path: path.into_boxed_path(),
        found: Found::Resolve,
    })
}

/// Standalone consumers share the process quota with build capture attempts.
#[cfg(any(test, feature = "analyzer"))]
pub(crate) fn resolve_pattern(
    root: &Path,
    pattern: &str,
    exclude_implicit_inputs: bool,
) -> Result<DirectoryListing<DiscoveredPath>, GrimoireCssError> {
    resolve_with_context(
        root,
        &SourceStore::new(root),
        pattern,
        exclude_implicit_inputs,
    )
}

#[cfg(test)]
pub(crate) fn resolve_pattern_in_store(
    root: &Path,
    store: &SourceStore,
    pattern: &str,
) -> Result<DirectoryListing<DiscoveredPath>, GrimoireCssError> {
    resolve_with_context(root, store, pattern, false)
}

#[cfg(any(test, feature = "analyzer"))]
fn resolve_with_context(
    root: &Path,
    store: &SourceStore,
    pattern: &str,
    exclude_implicit_inputs: bool,
) -> Result<DirectoryListing<DiscoveredPath>, GrimoireCssError> {
    resolve_inner(root, store, pattern, None, exclude_implicit_inputs, 1).map_err(|error| {
        match error {
            GrimoireCssError::Io(error) => {
                io::Error::new(error.kind(), format!("Input pattern {pattern:?}: {error}")).into()
            }
            error => error,
        }
    })
}

/// Build-only artifact pruning. Tooling retains its independent walk contract. Every path of
/// a wildcard pattern already passed the exclusions; a literal returns its metadata.
pub(crate) fn resolve_pattern_excluding(
    root: &Path,
    store: &SourceStore,
    pattern: &str,
    exclusions: &super::artifact_manifest::ArtifactExclusions,
    exclude_implicit_inputs: bool,
    jobs: usize,
) -> Result<(DirectoryListing<DiscoveredPath>, Option<DiscoveryMetadata>), GrimoireCssError> {
    if !pattern.contains(['*', '?', '[', ']']) {
        let path = root.join(pattern);
        let metadata = match store.discovery_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                // Preserve generated/missing literal error priority. A failed
                // root observation never becomes a successful resolution.
                let canonical = super::output_plan::location(&std::path::absolute(&path)?)?;
                if exclusions.contains(&path, &canonical)? {
                    return Err(GrimoireCssError::OutputConflict { path, owners: None });
                }
                require_literal(&path)?;
                return Err(error);
            }
        };
        if exclusions.contains(&path, &metadata.canonical)? {
            return Err(GrimoireCssError::OutputConflict { path, owners: None });
        }
        let paths = store.collect_directory([resolved(path)])?;
        return Ok((paths, Some(metadata)));
    }
    resolve_inner(
        root,
        store,
        pattern,
        Some(exclusions),
        exclude_implicit_inputs,
        jobs,
    )
    .map(|paths| (paths, None))
}

fn require_literal(path: &Path) -> Result<(), GrimoireCssError> {
    if !path.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Required input does not exist: {}", path.display()),
        )
        .into());
    }
    Ok(())
}

/// Walks `pattern`. With more than one job a `**` step lists directories ahead of the walk on
/// several threads.
fn resolve_inner(
    root: &Path,
    store: &SourceStore,
    pattern: &str,
    exclusions: Option<&super::artifact_manifest::ArtifactExclusions>,
    exclude_implicit_inputs: bool,
    jobs: usize,
) -> Result<DirectoryListing<DiscoveredPath>, GrimoireCssError> {
    if !pattern.contains(['*', '?', '[', ']']) {
        let path = root.join(pattern);
        require_literal(&path)?;
        store.discovery_info(&path)?;
        return store.collect_directory([resolved(path)]);
    }

    let mut reservation = store.metadata_reservation();
    let component_count = pattern.split_terminator(std::path::is_separator).count();
    let charge = pattern
        .len()
        .checked_mul(128)
        .and_then(|bytes| {
            component_count
                .checked_mul(512 + size_of::<Pattern>())
                .and_then(|components| bytes.checked_add(components))
        })
        .ok_or_else(|| reservation.overflow())?;
    reservation.grow(charge)?;
    // Validate the complete syntax before any filesystem work. The temporary
    // compiler storage and retained component compilers share this envelope.
    let compile = |text| {
        Pattern::new(text)
            .map_err(|error| GrimoireCssError::GlobPatternError(format!("{pattern}: {error}")))
    };
    drop(compile(pattern)?);
    let prefix_end = glob_prefix_end(pattern).expect("pattern syntax");
    let scope = root.join(&pattern[..prefix_end]);
    let mut components = Vec::new();
    components
        .try_reserve_exact(component_count)
        .map_err(allocation)?;
    for component in pattern[prefix_end..].split_terminator(std::path::is_separator) {
        if !component.is_empty() {
            components.push(compile(component)?);
        }
    }
    match store.discovery_info(&scope) {
        Ok((_, true)) => (),
        Ok((_, false)) => return store.collect_directory(std::iter::empty()),
        Err(GrimoireCssError::Io(error))
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return store.collect_directory(std::iter::empty());
        }
        Err(error) => return Err(error),
    }
    let initial = written(store, scope)?;
    let mut walk = PatternWalk {
        store,
        exclusions,
        exclude_implicit_inputs,
        components,
        require_directory: pattern.ends_with(std::path::is_separator),
        tasks: Vec::new(),
        task_slots: 0,
        visited: HashSet::new(),
        ahead: (jobs > 1 && !store.uses_retained_views()).then(|| ListingsAhead {
            jobs,
            held: HashMap::new(),
            bytes: 0,
            stopped: false,
            used: false,
        }),
        reservation,
    };
    for path in initial {
        walk.push(Task {
            path,
            component: 0,
            emit_directory: false,
        })?;
    }
    let found = store.collect_directory(std::iter::from_fn(|| walk.next_path().transpose()));
    match found {
        // What the walk held ahead counts against the budget that its own work needs. One job
        // holds nothing ahead, so the pattern ends as it does with one job.
        Err(error)
            if metadata_budget::is_exhausted(&error)
                && walk.ahead.as_ref().is_some_and(|ahead| ahead.used) =>
        {
            drop(walk);
            resolve_inner(root, store, pattern, exclusions, exclude_implicit_inputs, 1)
        }
        found => found,
    }
}

/// Whether a pattern component holds a wildcard. A component without one names one entry.
fn is_wildcard(component: &str) -> bool {
    component.contains(['*', '?', '['])
}

/// Whether the name of a listed entry matches a wildcard component. A name that is not UTF-8
/// never matches.
fn matches_component(component: &Pattern, entry: &ListedPath) -> bool {
    entry
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            component.matches_with(
                name,
                MatchOptions {
                    require_literal_separator: true,
                    ..MatchOptions::new()
                },
            )
        })
}

fn allocation(error: std::collections::TryReserveError) -> GrimoireCssError {
    GrimoireCssError::RuntimeError(format!("Pattern discovery allocation failed: {error}"))
}

struct Task {
    path: DirectoryPath<ListedPath>,
    component: usize,
    emit_directory: bool,
}

type VisitedKey = (PathBuf, usize);

struct PatternWalk<'a> {
    store: &'a SourceStore,
    exclusions: Option<&'a super::artifact_manifest::ArtifactExclusions>,
    exclude_implicit_inputs: bool,
    components: Vec<Pattern>,
    require_directory: bool,
    tasks: Vec<Task>,
    task_slots: usize,
    visited: HashSet<VisitedKey>,
    /// `None` with one job and for a store with retained views.
    ahead: Option<ListingsAhead>,
    // Declared after owned allocations so storage drops before its admission.
    reservation: MetadataReservation,
}

/// Listings of directories that a `**` step will list, made ahead of the walk on several threads
/// and held by canonical path until the walk takes them. The walk still decides order,
/// exclusions, cycles and errors: a held error is reported only when the walk takes it.
struct ListingsAhead {
    jobs: usize,
    held: HashMap<Box<Path>, Result<DirectoryListing<ListedPath>, GrimoireCssError>>,
    /// The admitted metadata bytes of the held listings.
    bytes: usize,
    /// A budget refusal of a listing ahead ended listing ahead for this walk.
    stopped: bool,
    /// The walk listed a directory ahead.
    used: bool,
}

impl PatternWalk<'_> {
    /// Lists the directory `path` for a step of the walk.
    fn list(
        &self,
        path: &Path,
        derived: bool,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        #[cfg(test)]
        tests::LISTED.with(|paths| paths.borrow_mut().push(path.to_path_buf()));
        list(self.store, path, derived)
    }

    /// The listing of the directory `path` for a `**` step. A directory with a derived canonical
    /// path comes from the listings ahead; when they do not hold it, a portion lists it first.
    fn list_globstar(
        &mut self,
        path: &Path,
        derived: bool,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        if derived && let Some(mut ahead) = self.ahead.take() {
            if !ahead.stopped && !ahead.held.contains_key(path) {
                self.list_ahead(&mut ahead, path)?;
            }
            let held = ahead.held.remove(path);
            if let Some(Ok(listing)) = &held {
                ahead.bytes -= listing.admitted_bytes();
            }
            self.ahead = Some(ahead);
            if let Some(listing) = held {
                return listing;
            }
        }
        self.list(path, derived)
    }

    /// Whether the walk will list the derived directory `path` under a `**` step, as far as the
    /// listings ahead can tell: it is not held and the exclusions let the walk enter it. A failed
    /// exclusion test makes it no candidate; work ahead never fails the walk.
    fn will_list(&self, ahead: &ListingsAhead, path: &Path) -> bool {
        !ahead.held.contains_key(path)
            && !self
                .exclusions
                .is_some_and(|exclusions| exclusions.contains(path, path).unwrap_or(true))
    }

    /// One portion: lists `needed` and the directories that the walk will list next, level by
    /// level on several threads, into the room that `AHEAD_DIRECTORIES` and `AHEAD_BYTES` leave.
    /// The first level is `needed` and the pending `**` directories of the stack, in the order the
    /// walk takes them; each next level the subdirectories of the level before. A level below
    /// `AHEAD_MINIMUM` directories ends the portion. A budget refusal drops everything held and
    /// ends listing ahead for this walk.
    fn list_ahead(&self, ahead: &mut ListingsAhead, needed: &Path) -> Result<(), GrimoireCssError> {
        let room = AHEAD_DIRECTORIES.saturating_sub(ahead.held.len());
        let mut level: Vec<Box<Path>> = vec![needed.into()];
        for task in self.tasks.iter().rev() {
            if level.len() >= room {
                break;
            }
            if self.components[task.component].as_str() == "**"
                && listed_kind(self.store, &task.path) == Some(DiscoveryKind::Directory)
                && !level.iter().any(|path| **path == *task.path.path)
                && self.will_list(ahead, &task.path.path)
            {
                level.push(task.path.path.clone());
            }
        }
        let store = self.store;
        while level.len() >= AHEAD_MINIMUM {
            let room_bytes = AHEAD_BYTES.saturating_sub(ahead.bytes);
            let listed = AtomicUsize::new(0);
            let Some(results) = super::build_workers::run_ordered(
                &level,
                ahead.jobs,
                || listed.load(Ordering::Acquire) < room_bytes,
                |path| {
                    let listing = list(store, path, true);
                    if let Ok(listing) = &listing {
                        listed.fetch_add(listing.admitted_bytes(), Ordering::AcqRel);
                    }
                    Ok(listing)
                },
            )?
            else {
                return Ok(());
            };
            ahead.used = true;
            let mut taken = Vec::new();
            for (path, result) in level.into_iter().zip(results) {
                // An item that no thread took is not held; the job itself never fails.
                let Some(Ok(listing)) = result else {
                    continue;
                };
                #[cfg(test)]
                tests::LISTED_AHEAD.with(|paths| paths.borrow_mut().push(path.to_path_buf()));
                match &listing {
                    Err(error) if metadata_budget::is_exhausted(error) => {
                        ahead.held.clear();
                        ahead.bytes = 0;
                        ahead.stopped = true;
                        return Ok(());
                    }
                    Ok(entries) => {
                        ahead.bytes += entries.admitted_bytes();
                        taken.push(path.clone());
                    }
                    Err(_) => {}
                }
                ahead.held.insert(path, listing);
            }
            // The next level: the subdirectories of this level's listings, in the room left.
            let mut next: Vec<Box<Path>> = Vec::new();
            for path in &taken {
                let Some(Ok(entries)) = ahead.held.get(path) else {
                    continue;
                };
                if !entries.derivable() {
                    continue;
                }
                for entry in entries.iter() {
                    if ahead.held.len() + next.len() >= AHEAD_DIRECTORIES
                        || ahead.bytes >= AHEAD_BYTES
                    {
                        break;
                    }
                    if entry.kind == Some(EntryType::Directory)
                        && (!self.exclude_implicit_inputs
                            || implicit_input_path_allowed(&entry.path, EntryType::Directory))
                        && self.will_list(ahead, &entry.path)
                    {
                        next.push(entry.path.clone());
                    }
                }
            }
            #[cfg(test)]
            tests::PEAK_HELD.with(|peak| peak.set(peak.get().max(ahead.held.len())));
            level = next;
        }
        Ok(())
    }

    fn push_child(&mut self, task: Task) -> Result<(), GrimoireCssError> {
        let listed = task.path.kind.expect("listed entry type");
        if !self.exclude_implicit_inputs || implicit_input_path_allowed(&task.path.path, listed) {
            self.push(task)?;
        }
        Ok(())
    }

    fn push(&mut self, task: Task) -> Result<(), GrimoireCssError> {
        if self.tasks.len() == self.task_slots {
            let next = self
                .task_slots
                .checked_mul(2)
                .map(|slots| slots.max(4))
                .ok_or_else(|| self.reservation.overflow())?;
            let bytes = (next - self.task_slots)
                .checked_mul(size_of::<Task>())
                .ok_or_else(|| self.reservation.overflow())?;
            self.reservation.grow(bytes)?;
            self.tasks
                .try_reserve_exact(next - self.tasks.len())
                .map_err(allocation)?;
            self.task_slots = next;
        }
        self.tasks.push(task);
        Ok(())
    }

    fn visit(&mut self, canonical: PathBuf, component: usize) -> Result<bool, GrimoireCssError> {
        let key = (canonical, component);
        if self.visited.contains(&key) {
            return Ok(false);
        }
        let table_bytes = if self.visited.len() == self.visited.capacity() {
            // Rust 1.100.1 with hashbrown 0.17.1: at most 87.5% load, geometric
            // buckets and <=16 control/alignment bytes for this non-ZST key.
            (self.visited.len() + 1)
                .max(4)
                .checked_next_power_of_two()
                .and_then(|buckets| buckets.checked_mul(2))
                .and_then(|buckets| buckets.checked_mul(size_of::<VisitedKey>() + 1))
                .and_then(|bytes| bytes.checked_add(16))
                .ok_or_else(|| self.reservation.overflow())?
        } else {
            0
        };
        let bytes = table_bytes
            .checked_add(key.0.capacity())
            .ok_or_else(|| self.reservation.overflow())?;
        self.reservation.grow(bytes)?;
        self.visited.try_reserve(1).map_err(allocation)?;
        self.visited.insert(key);
        Ok(true)
    }

    fn next_path(&mut self) -> Result<Option<DiscoveredPath>, GrimoireCssError> {
        while let Some(task) = self.tasks.pop() {
            let listed = listed_kind(self.store, &task.path);
            let resolved;
            let (canonical, kind) = match listed {
                Some(kind) => (&*task.path.path, kind),
                None => {
                    let metadata = self.store.discovery_metadata(&task.path.path)?;
                    resolved = metadata.canonical;
                    (resolved.as_path(), metadata.kind)
                }
            };
            let directory = kind == DiscoveryKind::Directory;
            if let Some(exclusions) = self.exclusions
                && exclusions.contains(&task.path.path, canonical)?
            {
                continue;
            }
            let found = || {
                Ok(Some(DiscoveredPath {
                    path: task.path.path.clone(),
                    found: listed.map_or(Found::Resolve, Found::Listed),
                }))
            };
            if task.component == self.components.len() {
                if !self.require_directory || directory {
                    return found();
                }
                continue;
            }
            if !directory {
                continue;
            }
            let component = &self.components[task.component];
            if component.as_str() == "**" {
                if !self.visit(canonical.to_path_buf(), task.component)? {
                    continue;
                }
                let mut next = task.component + 1;
                while next < self.components.len() && self.components[next].as_str() == "**" {
                    next += 1;
                }
                let children = self.list_globstar(&task.path.path, listed.is_some())?;
                // A wildcard step after `**` takes its matches from this listing, so the
                // directory is listed once. A step that starts with `.` keeps its own listing for
                // the `.` and `..` names, which a listing does not hold.
                let matches =
                    match self.components.get(next) {
                        Some(after)
                            if is_wildcard(after.as_str()) && !after.as_str().starts_with('.') =>
                        {
                            Some(self.store.collect_matches(&children, |entry| {
                                matches_component(after, entry)
                            })?)
                        }
                        _ => None,
                    };
                for path in children.into_iter().rev() {
                    self.push_child(Task {
                        path,
                        component: task.component,
                        emit_directory: true,
                    })?;
                }
                // The matches are taken before the subdirectories, as the step of their own was.
                if let Some(matches) = matches {
                    for path in matches.into_iter().rev() {
                        self.push_child(Task {
                            path,
                            component: next + 1,
                            emit_directory: false,
                        })?;
                    }
                } else if next < self.components.len() {
                    self.push(Task {
                        path: task.path,
                        component: next,
                        emit_directory: false,
                    })?;
                } else if task.emit_directory {
                    return found();
                }
                continue;
            }

            let text = component.as_str();
            let children = if is_wildcard(text) {
                let mut children = self.list(&task.path.path, listed.is_some())?;
                children.retain(|entry| matches_component(component, entry));
                children
            } else {
                let path = task.path.path.join(text);
                match std::fs::symlink_metadata(&path) {
                    // The implicit-input rule applies to a written component as to a listed one.
                    Ok(metadata)
                        if self.exclude_implicit_inputs
                            && !(path.file_name().is_some_and(implicit_input_name_allowed)
                                && !metadata.is_symlink()) =>
                    {
                        self.store.collect_directory(std::iter::empty())?
                    }
                    Ok(_) => written(self.store, path)?,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                }
            };
            // read_dir omits `.` and `..`. Consider them only for patterns
            // that start with a literal dot.
            let specials = [".", ".."]
                .map(|name| text.starts_with('.') && is_wildcard(text) && component.matches(name));
            for (name, matches) in [".", ".."].into_iter().zip(specials) {
                if matches && !self.exclude_implicit_inputs {
                    for path in written(self.store, task.path.path.join(name))? {
                        self.push(Task {
                            path,
                            component: task.component + 1,
                            emit_directory: false,
                        })?;
                    }
                }
            }
            for path in children.into_iter().rev() {
                let task = Task {
                    path,
                    component: task.component + 1,
                    emit_directory: false,
                };
                if task.path.kind.is_some() {
                    self.push_child(task)?;
                } else {
                    self.push(task)?;
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::core::artifact_manifest::ArtifactExclusions;
    use crate::core::metadata_budget::MetadataBudget;
    use std::{
        cell::{Cell, RefCell},
        fs,
        path::PathBuf,
        sync::Arc,
    };
    use tempfile::tempdir;

    thread_local! {
        /// The directories that the walk on this thread listed itself, in order.
        pub(super) static LISTED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        /// The directories whose listings ahead the walk on this thread held, in order.
        pub(super) static LISTED_AHEAD: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        /// The most listings that the walk on this thread held ahead at once.
        pub(super) static PEAK_HELD: Cell<usize> = const { Cell::new(0) };
    }

    /// What one walk returned, and which directories it listed itself and ahead.
    #[cfg(unix)]
    struct Walked {
        found: Result<Vec<PathBuf>, String>,
        listed: Vec<PathBuf>,
        ahead: Vec<PathBuf>,
    }

    #[cfg(unix)]
    fn walk(root: &Path, store: &SourceStore, pattern: &str, jobs: usize) -> Walked {
        LISTED.with(|listed| listed.borrow_mut().clear());
        LISTED_AHEAD.with(|listed| listed.borrow_mut().clear());
        PEAK_HELD.with(|peak| peak.set(0));
        let exclusions = ArtifactExclusions::new();
        let found = resolve_inner(root, store, pattern, Some(&exclusions), false, jobs)
            .map(|found| found.iter().map(|found| found.path.to_path_buf()).collect())
            .map_err(|error| error.to_string());
        Walked {
            found,
            listed: LISTED.with(RefCell::take),
            ahead: LISTED_AHEAD.with(RefCell::take),
        }
    }

    /// Walks with several jobs until the walk lists ahead: other tests may hold every worker
    /// permit for a while.
    #[cfg(unix)]
    fn walk_ahead(root: &Path, store: impl Fn() -> SourceStore, pattern: &str) -> Walked {
        for _ in 0..2000 {
            let walked = walk(root, &store(), pattern, 7);
            if !walked.ahead.is_empty() {
                return walked;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no listing ahead");
    }

    /// `site` with `count` subdirectories `dNNN` of `pages` pages each; the root is canonical.
    #[cfg(unix)]
    fn wide_tree(count: usize, pages: usize) -> (tempfile::TempDir, PathBuf) {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap().join("root");
        for directory in 0..count {
            let directory = root.join(format!("site/d{directory:03}"));
            fs::create_dir_all(&directory).unwrap();
            for page in 0..pages {
                fs::write(directory.join(format!("page-{page}.html")), "").unwrap();
            }
        }
        (fixture, root)
    }

    fn paths(root: &Path, pattern: &str) -> Vec<PathBuf> {
        resolve_pattern(root, pattern, false)
            .unwrap()
            .iter()
            .map(|found| found.path.to_path_buf())
            .collect()
    }

    #[test]
    fn authored_pattern_semantics_and_literal_root() {
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("project[1]-🧙");
        fs::create_dir_all(root.join("src/deep/next")).unwrap();
        for name in [
            "a.html",
            "z.html",
            ".hidden.html",
            "é.html",
            "[1].html",
            "deep/b.html",
            "deep/next/c.html",
            "note.txt",
        ] {
            fs::write(root.join("src").join(name), "").unwrap();
        }
        let expected = [
            ".hidden.html",
            "[1].html",
            "a.html",
            "deep/b.html",
            "deep/next/c.html",
            "z.html",
            "é.html",
        ]
        .map(|path| root.join("src").join(path));
        assert_eq!(paths(&root, "src/**/*.html"), expected);
        assert_eq!(paths(&root, "src/**/**/*.html"), expected);
        assert_eq!(
            paths(&root, "src/[az].html"),
            [root.join("src/a.html"), root.join("src/z.html")]
        );
        assert_eq!(paths(&root, "src/[[]1].html"), [root.join("src/[1].html")]);
        assert_eq!(
            paths(&root, "src/?.html"),
            ["a.html", "z.html", "é.html"].map(|path| root.join("src").join(path))
        );
        assert_eq!(
            paths(&root, "src/**"),
            [root.join("src/deep"), root.join("src/deep/next")]
        );
        assert_eq!(paths(&root, "src/*/"), [root.join("src/deep")]);
        assert_eq!(paths(&root, "src/deep"), [root.join("src/deep")]);
        assert!(paths(&root, "missing/**/*.html").is_empty());
        assert!(paths(&root, "src/note.txt/*").is_empty());
        assert!(paths(&root, "src/note.txt/sub/*.html").is_empty());
        assert!(resolve_pattern(&root, "missing.html", false).is_err());
        assert!(matches!(
            resolve_pattern(Path::new("does-not-exist"), "bad[", false),
            Err(GrimoireCssError::GlobPatternError(_))
        ));
    }

    // A `**` step and the wildcard step after it list each directory once; the matches keep the
    // order of a step of their own.
    #[test]
    fn globstar_and_the_next_wildcard_list_each_directory_once() {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap();
        let directories = ["site", "site/a", "site/a/x", "site/b"].map(|path| root.join(path));
        for directory in &directories {
            fs::create_dir_all(directory).unwrap();
            fs::write(directory.join("page.html"), "").unwrap();
            fs::write(directory.join("note.txt"), "").unwrap();
        }
        LISTED.with(|listed| listed.borrow_mut().clear());
        let mut expected = directories
            .clone()
            .map(|directory| directory.join("page.html"));
        expected.sort();
        assert_eq!(paths(&root, "site/**/*.html"), expected);
        let mut listed = LISTED.with(RefCell::take);
        listed.sort();
        assert_eq!(listed, directories);
    }

    // A tree larger than what a walk holds ahead at once: every directory is listed once, by the
    // walk or ahead of it, in several portions, and the walk finds what one job finds.
    #[cfg(unix)]
    #[test]
    fn listings_ahead_of_a_large_tree_list_each_directory_once() {
        let (_fixture, root) = wide_tree(3 * AHEAD_DIRECTORIES, 2);
        for directory in 0..AHEAD_DIRECTORIES {
            let nested = root.join(format!("site/d{directory:03}/nested"));
            fs::create_dir(&nested).unwrap();
            fs::write(nested.join("deep.html"), "").unwrap();
        }
        let one = walk(&root, &SourceStore::new(&root), "site/**/*.html", 1);
        assert!(one.ahead.is_empty());
        let several = walk_ahead(&root, || SourceStore::new(&root), "site/**/*.html");
        assert_eq!(several.found, one.found);
        assert_eq!(one.found.unwrap().len(), 7 * AHEAD_DIRECTORIES);
        let mut listed = [several.listed, several.ahead.clone()].concat();
        listed.sort();
        let mut directories = one.listed;
        directories.sort();
        assert_eq!(listed, directories, "each directory once");
        assert!(
            several.ahead.len() > AHEAD_DIRECTORIES,
            "{}",
            several.ahead.len()
        );
        assert!(PEAK_HELD.with(Cell::get) <= AHEAD_DIRECTORIES);
    }

    // A listing ahead that failed reports its error when the walk reaches the directory, as one
    // job does. An error that the walk never reaches is not reported: the walk stops earlier.
    #[cfg(unix)]
    #[test]
    fn held_listing_errors_are_reported_only_where_the_walk_reaches_them() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (fixture, root) = wide_tree(20, 1);
        let locked = root.join("site/d010");
        let original = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let control = fs::read_dir(&locked);
        let reached_one = walk(&root, &SourceStore::new(&root), "site/**/*.html", 1);
        let reached = walk_ahead(&root, || SourceStore::new(&root), "site/**/*.html");
        let outside = fixture.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, root.join("site/d003/out")).unwrap();
        let earlier_one = walk(&root, &SourceStore::new(&root), "site/**/*.html", 1);
        let earlier = walk_ahead(&root, || SourceStore::new(&root), "site/**/*.html");
        fs::set_permissions(&locked, original).unwrap();
        assert!(
            matches!(control, Err(error) if error.kind() == io::ErrorKind::PermissionDenied),
            "requires real unprivileged permissions"
        );
        assert!(reached.ahead.contains(&locked));
        assert!(
            reached_one
                .found
                .as_ref()
                .unwrap_err()
                .contains("Permission denied")
        );
        assert_eq!(reached.found, reached_one.found);
        assert!(earlier.ahead.contains(&locked));
        assert!(
            earlier_one
                .found
                .as_ref()
                .unwrap_err()
                .contains("outside the allowed root")
        );
        assert_eq!(earlier.found, earlier_one.found);
    }

    // A budget at which one job just walks the tree: listings ahead must not make the walk fail.
    // A refusal of a listing ahead drops what is held; a refusal of the walk's own work after
    // listing ahead walks the pattern again with one job.
    #[cfg(unix)]
    #[test]
    fn a_budget_refusal_while_listing_ahead_ends_as_one_job() {
        let (_fixture, root) = wide_tree(40, 6);
        let store =
            |limit| SourceStore::with_metadata_budget(&root, &Arc::new(MetadataBudget::new(limit)));
        let pattern = "site/**/*.html";
        let builds = |limit| walk(&root, &store(limit), pattern, 1).found.is_ok();
        let (mut low, mut high) = (0, 1 << 20);
        assert!(builds(high));
        while low + 1 < high {
            let middle = (low + high) / 2;
            if builds(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        let one = walk(&root, &store(high), pattern, 1);
        let several = walk_ahead(&root, || store(high), pattern);
        assert!(one.found.is_ok());
        assert_eq!(several.found, one.found);
        let refused = walk(&root, &store(low), pattern, 1);
        assert!(
            refused
                .found
                .as_ref()
                .unwrap_err()
                .contains("discovery metadata bytes")
        );
        assert_eq!(walk(&root, &store(low), pattern, 7).found, refused.found);
    }

    // One job lists nothing ahead and starts no thread; several jobs do both.
    #[cfg(unix)]
    #[test]
    fn one_job_lists_nothing_ahead_and_starts_no_thread() {
        let (_fixture, root) = wide_tree(20, 1);
        let (one, threads) = crate::core::build_workers::observe_threads(|| {
            walk(&root, &SourceStore::new(&root), "site/**/*.html", 1)
        });
        assert!(one.ahead.is_empty());
        assert!(threads.is_empty(), "{threads:?}");
        let (several, threads) = crate::core::build_workers::observe_threads(|| {
            walk_ahead(&root, || SourceStore::new(&root), "site/**/*.html")
        });
        assert_eq!(several.found, one.found);
        assert!(!threads.is_empty());
    }

    #[test]
    fn pinned_glob_differential_on_acyclic_tree() {
        let fixture = tempdir().unwrap();
        let root = fixture.path();
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        for name in [
            "root.txt",
            ".hidden",
            "a/x.txt",
            "a/é.txt",
            "a/b/z.txt",
            "a/b/other.html",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        for pattern in [
            "*",
            "**",
            "**/*",
            "**/*.txt",
            "a/**/**/?.txt",
            "a/[!x].txt",
            "a/*/",
            "a/*/../*.txt",
            "a/.*",
            "a/b/..",
            "a//*.txt",
        ] {
            let joined = format!("{}/{}", Pattern::escape(root.to_str().unwrap()), pattern);
            let mut oracle = glob::glob(&joined)
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            oracle.sort();
            assert_eq!(paths(root, pattern), oracle, "{pattern}");
        }
        let absolute = root.join("a/*.txt");
        assert_eq!(
            paths(root, absolute.to_str().unwrap()),
            paths(root, "a/*.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn canonical_cycles_terminate_and_outside_candidates_fail_closed() {
        use std::os::unix::fs::symlink;
        let fixture = tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir_all(root.join("z-tree")).unwrap();
        fs::write(root.join("z-tree/page.html"), "inside").unwrap();
        symlink("z-tree", root.join("a-alias")).unwrap();
        symlink("..", root.join("z-tree/loop")).unwrap();
        assert_eq!(paths(&root, "**/*.html"), [root.join("a-alias/page.html")]);
        let outside = fixture.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("SENTINEL.html"), "outside").unwrap();
        symlink(&outside, root.join("escape")).unwrap();
        for pattern in [
            "escape/*.html",
            "**/*.html",
            outside.join("*.html").to_str().unwrap(),
            outside.join("SENTINEL.html").to_str().unwrap(),
        ] {
            assert!(
                matches!(resolve_pattern(&root, pattern, false), Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied),
                "{pattern}"
            );
        }
        assert_eq!(
            fs::read_to_string(outside.join("SENTINEL.html")).unwrap(),
            "outside"
        );
    }

    #[test]
    #[cfg(unix)]
    fn build_literals_keep_generated_missing_and_root_error_priority() {
        use crate::core::artifact_manifest::ArtifactExclusions;
        use std::os::unix::fs::symlink;

        let fixture = tempdir().unwrap();
        let root = fixture.path().join("project");
        fs::create_dir(&root).unwrap();
        let outside = fixture.path().join("outside.css");
        fs::write(&outside, [0xff]).unwrap();
        symlink(&outside, root.join("alias.css")).unwrap();
        let store = SourceStore::new(&root);
        let mut generated = ArtifactExclusions::new();
        generated.output(&outside).unwrap();
        let missing = root.join("generated.css");
        generated.output(&missing).unwrap();

        for pattern in ["alias.css", "generated.css"] {
            let error = resolve_pattern_excluding(&root, &store, pattern, &generated, false, 1)
                .err()
                .expect("generated literals must conflict");
            assert!(matches!(error, GrimoireCssError::OutputConflict { .. }));
        }
        let ordinary = ArtifactExclusions::new();
        let error = resolve_pattern_excluding(&root, &store, "alias.css", &ordinary, false, 1)
            .err()
            .expect("ordinary outside input must fail");
        assert!(
            matches!(error, GrimoireCssError::Io(ref error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        let error = resolve_pattern_excluding(&root, &store, "missing.css", &ordinary, false, 1)
            .err()
            .expect("required missing literal must fail");
        assert!(
            matches!(error, GrimoireCssError::Io(ref error) if error.kind() == io::ErrorKind::NotFound
            && error.to_string() == format!("Required input does not exist: {}", root.join("missing.css").display()))
        );
        assert_eq!(fs::read(&outside).unwrap(), [0xff]);
    }

    #[test]
    fn build_literal_metadata_keeps_listing_admission_before_content() {
        use crate::core::artifact_manifest::ArtifactExclusions;

        let fixture = tempdir().unwrap();
        fs::write(fixture.path().join("input.bin"), [0xff]).unwrap();
        let budget = Arc::new(MetadataBudget::new(0));
        let store = SourceStore::with_metadata_budget(fixture.path(), &budget);
        let result = resolve_pattern_excluding(
            fixture.path(),
            &store,
            "input.bin",
            &ArtifactExclusions::new(),
            false,
            1,
        );
        assert!(matches!(
            result,
            Err(GrimoireCssError::ResourceLimit {
                resource: "discovery metadata bytes",
                limit: 0,
                ..
            })
        ));
    }

    #[test]
    fn quota_rejects_before_compilation_or_listing_and_releases_partial_state() {
        let fixture = tempdir().unwrap();
        fs::write(fixture.path().join("one.html"), "").unwrap();
        let budget = Arc::new(MetadataBudget::new(0));
        let store = SourceStore::with_metadata_budget(fixture.path(), &budget);
        assert!(matches!(
            resolve_pattern_in_store(fixture.path(), &store, "bad["),
            Err(GrimoireCssError::ResourceLimit {
                resource: "discovery metadata bytes",
                limit: 0,
                ..
            })
        ));
        // Enough for pattern compilation, not for this actual large listing.
        let budget = Arc::new(MetadataBudget::new(8192));
        let store = SourceStore::with_metadata_budget(fixture.path(), &budget);
        for index in 0..100 {
            fs::write(
                fixture
                    .path()
                    .join(format!("entry-{index:03}-{}", "x".repeat(80))),
                "",
            )
            .unwrap();
        }
        assert!(matches!(
            resolve_pattern_in_store(fixture.path(), &store, "*.html"),
            Err(GrimoireCssError::ResourceLimit {
                resource: "discovery metadata bytes",
                limit: 8192,
                ..
            })
        ));
        let mut reclaimed = store.metadata_reservation();
        reclaimed.grow(8192).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn actual_permission_failure_is_not_an_empty_match() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = tempdir().unwrap();
        let locked = fixture.path().join("search-only");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("closing].html"), "inside").unwrap();
        let original = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o111)).unwrap();
        let control = fs::read_dir(&locked);
        let literal = resolve_pattern(fixture.path(), "search-only/closing].html", false);
        let wildcard = resolve_pattern(fixture.path(), "search-only/*.html", false);
        fs::set_permissions(&locked, original).unwrap();
        assert!(
            matches!(control, Err(error) if error.kind() == io::ErrorKind::PermissionDenied),
            "requires real unprivileged permissions"
        );
        assert_eq!(*literal.unwrap()[0].path, *locked.join("closing].html"));
        assert!(
            matches!(wildcard, Err(GrimoireCssError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
        );
    }

    #[test]
    fn literal_result_exact_native_storage_boundary() {
        let fixture = tempdir().unwrap();
        fs::write(fixture.path().join("one.html"), "").unwrap();
        // A result fits the slot of a `PathBuf`, which is larger on Windows, and is charged the exact bytes of its path.
        assert!(size_of::<DiscoveredPath>() <= size_of::<PathBuf>());
        let path = fixture.path().join("one.html");
        let charge = path.as_os_str().len() + 4 * size_of::<DiscoveredPath>();
        for limit in [charge - 1, charge] {
            let budget = Arc::new(MetadataBudget::new(limit));
            let store = SourceStore::with_metadata_budget(fixture.path(), &budget);
            let result = resolve_pattern_in_store(fixture.path(), &store, "one.html");
            if limit == charge {
                assert_eq!(*result.unwrap()[0].path, *path);
            } else {
                assert!(
                    matches!(result, Err(GrimoireCssError::ResourceLimit { resource: "discovery metadata bytes", limit: actual, .. }) if actual == limit)
                );
            }
            budget.reservation().grow(limit).unwrap();
        }
    }

    #[test]
    fn result_owner_retains_admission_after_store_drop() {
        let fixture = tempdir().unwrap();
        fs::write(fixture.path().join("one.html"), "").unwrap();
        let budget = Arc::new(MetadataBudget::new(8192));
        let store = SourceStore::with_metadata_budget(fixture.path(), &budget);
        let mut matches = resolve_pattern_in_store(fixture.path(), &store, "*.html")
            .unwrap()
            .into_iter();
        let selected = matches.next().unwrap();
        drop(matches);
        drop(store);
        assert!(budget.reservation().grow(8192).is_err());
        drop(selected);
        budget.reservation().grow(8192).unwrap();
    }

    /// A tree whose root path is canonical, with links, a cycle, a FIFO and decomposed names.
    #[cfg(unix)]
    fn canonical_tree() -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::symlink;
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap().join("root");
        fs::create_dir_all(root.join("site/Sub")).unwrap();
        fs::create_dir_all(root.join("site/cafe\u{301}")).unwrap();
        fs::create_dir_all(fixture.path().join("outside")).unwrap();
        fs::write(fixture.path().join("outside/SENTINEL.html"), "").unwrap();
        for file in ["site/a.html", "site/Sub/b.html", "site/cafe\u{301}/c.html"] {
            fs::write(root.join(file), "").unwrap();
        }
        symlink("site", root.join("alias")).unwrap();
        symlink("a.html", root.join("site/file-link.html")).unwrap();
        symlink(".", root.join("site/loop")).unwrap();
        symlink(fixture.path().join("outside"), root.join("outer")).unwrap();
        let fifo = std::process::Command::new("/usr/bin/mkfifo")
            .arg(root.join("site/pipe.html"))
            .status()
            .unwrap();
        assert!(fifo.success());
        (fixture, root)
    }

    #[cfg(unix)]
    #[test]
    fn listed_kinds_are_canonical_and_links_are_resolved_in_full() {
        let (_fixture, root) = canonical_tree();
        let store = SourceStore::new(&root);
        let mut listed = 0;
        let patterns = [
            "site/**/*",
            "alias/**/*",
            "s*/*.html",
            "./site/*",
            "site/./Sub/*",
        ];
        for pattern in patterns {
            for found in resolve_with_context(&root, &store, pattern, false)
                .unwrap()
                .iter()
            {
                let metadata = fs::symlink_metadata(&found.path).unwrap();
                let Found::Listed(kind) = found.found else {
                    continue;
                };
                listed += 1;
                assert!(!metadata.is_symlink(), "{}", found.path.display());
                let canonical = fs::canonicalize(&found.path).unwrap();
                assert_eq!(canonical.as_os_str(), found.path.as_os_str());
                let actual = if metadata.is_file() {
                    DiscoveryKind::RegularFile
                } else if metadata.is_dir() {
                    DiscoveryKind::Directory
                } else {
                    DiscoveryKind::Other
                };
                assert_eq!(kind, actual, "{}", found.path.display());
            }
        }
        // Files, directories and the FIFO below `site`, and once more through `s*/*.html`.
        assert!(listed >= 8, "listed kinds were used {listed} times");
        // Links, paths below a directory link and paths written with `.` are resolved in full.
        for pattern in [
            "alias/**/*",
            "site/*-link.html",
            "site/loop",
            "./site/*",
            "site/./Sub/*",
        ] {
            let found = resolve_with_context(&root, &store, pattern, false).unwrap();
            assert!(!found.is_empty(), "{pattern}");
            assert!(
                found.iter().all(|found| found.found == Found::Resolve),
                "{pattern}"
            );
        }
        // Another letter case names the same directory on a case-insensitive disk. Its entries
        // are not canonical paths, so none takes a listed kind.
        if root.join("SITE").exists() {
            let found = resolve_with_context(&root, &store, "SITE/*.html", false).unwrap();
            assert!(!found.is_empty());
            assert!(found.iter().all(|found| found.found == Found::Resolve));
        }
    }

    #[cfg(unix)]
    #[test]
    fn membership_canonical_paths_equal_full_resolution() {
        let (_fixture, root) = canonical_tree();
        fs::remove_file(root.join("site/pipe.html")).unwrap();
        let store = SourceStore::new(&root);
        let exclusions = crate::core::artifact_manifest::ArtifactExclusions::new();
        let parser = crate::core::parser::ParserFs::new(&root);
        let patterns =
            ["site/**/*.html", "alias", "SITE/*.html", "site/loop/*.html"].map(String::from);
        let sources = parser
            .discover_sources(&patterns, &store, &exclusions, false, 1)
            .unwrap();
        let mut canonical = sources
            .iter()
            .map(|source| {
                assert_eq!(fs::canonicalize(&source.path).unwrap(), source.canonical);
                source.canonical.clone()
            })
            .collect::<Vec<_>>();
        canonical.sort();
        canonical.dedup();
        assert_eq!(canonical.len(), sources.len());
        let mut expected = ["site/a.html", "site/Sub/b.html", "site/cafe\u{301}/c.html"]
            .map(|file| fs::canonicalize(root.join(file)).unwrap());
        expected.sort();
        assert_eq!(canonical, expected);
        // A directory link to a place outside the root stays an error.
        let outside =
            parser.discover_sources(&["outer/*.html".to_owned()], &store, &exclusions, false, 1);
        assert!(outside.is_err());
    }
}
