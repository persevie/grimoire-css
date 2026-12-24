//! One explicit capture attempt; canonical keys share admitted immutable text.
#[cfg(unix)]
use super::UnixInputRoot;
use super::{Filesystem, GrimoireCssError, SourceFile, filesystem::InputVersion};
use super::{
    PROCESS_CAPTURE_BUDGET,
    capture_budget::CaptureBudget,
    directory_listing::{DirectoryListing, ListedPath, ListingEntry},
    metadata_budget::{MetadataBudget, PROCESS_METADATA_BUDGET},
};
use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};

/// The fewest bindings whose final check runs on several threads. Measured on macOS arm64 (median
/// of 12 interleaved builds of 300 and 1,500 pages and of 5,000 nested pages): a check on one
/// thread was 4 to 5 % slower at 300 and 5,000 pages; minimums of 128, 512 and 2,048 stayed within
/// 3 % of each other except 2,048 at 1,500 pages, 3.5 % slower than 128.
const VALIDATION_MINIMUM: usize = 128;

/// The bindings of one chunk of the final check. Chunks of 64 and 256 stayed within 1 % of each
/// other in the same measurement; smaller chunks share the work more evenly.
const VALIDATION_CHUNK: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SourceId(usize);

#[derive(Clone, Copy, Debug)]
pub(crate) enum SourceRole {
    Project = 1,
    SharedCss = 2,
    CriticalCss = 4,
    CriticalHtml = 8,
    Config = 16,
    ExternalConfig = 32,
    Browserslist = 64,
    Animation = 128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DiscoveryKind {
    RegularFile,
    Directory,
    Other,
}

/// One discovery observation; content capture still obtains a fresh root grant.
pub(crate) struct DiscoveryMetadata {
    pub canonical: PathBuf,
    pub kind: DiscoveryKind,
}

#[derive(Clone)]
struct Entry {
    id: SourceId,
    version: InputVersion,
    source: Arc<SourceFile>,
    roles: u8,
    content_hash: Option<u64>,
}

#[derive(Clone)]
struct Binding {
    canonical: PathBuf,
    version: InputVersion,
}

/// Fingerprint hint only; never authorizes equality, reuse or filesystem access.
pub(crate) fn content_hash(content: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DirectorySelection {
    ExternalConfig(String),
    Animations,
    DraftHtml,
    /// The project root, for a `.browserslistrc` that `--optimize` found absent.
    Browserslist,
}

impl DirectorySelection {
    pub(super) fn matches(&self, path: &Path) -> bool {
        match self {
            Self::ExternalConfig(suffix) => path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("grimoire."))
                .is_some_and(|name| name.ends_with(suffix)),
            Self::Animations => {
                path.extension().is_some_and(|extension| extension == "css")
                    && path.file_stem().is_some_and(|name| name.to_str().is_some())
            }
            Self::DraftHtml => path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".html")),
            Self::Browserslist => path
                .file_name()
                .is_some_and(|name| name == ".browserslistrc"),
        }
    }
}

#[derive(Clone)]
struct DirectoryQuery {
    path: PathBuf,
    selection: DirectorySelection,
    members: Vec<PathBuf>,
}

#[derive(Default, Clone)]
struct CaptureState {
    next_id: usize,
    entries: HashMap<PathBuf, Entry>,
    bindings: HashMap<PathBuf, Binding>,
    queries: Vec<DirectoryQuery>,
    /// Canonical paths that one thread is reading without the lock. Another capture of such a
    /// file waits for that read, so a file is read and charged to the budgets once; each counts
    /// against the file limit.
    reading: HashSet<PathBuf>,
}

enum Claim<'s> {
    Captured((SourceId, Arc<SourceFile>)),
    Read(ReadClaim<'s>),
}

/// A read of one canonical path without the store lock. Ends when its read is recorded or,
/// on any failure, when it is dropped; either wakes the captures that wait for it.
struct ReadClaim<'s> {
    store: &'s SourceStore,
    canonical: Option<PathBuf>,
}

impl Drop for ReadClaim<'_> {
    fn drop(&mut self) {
        if let Some(canonical) = self.canonical.take() {
            self.store
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .reading
                .remove(&canonical);
            self.store.read_done.notify_all();
        }
    }
}

/// Borrowed for one output-planning batch while capture membership is fixed.
pub(crate) struct InputAliases<'a> {
    entries: &'a HashMap<PathBuf, Entry>,
    #[cfg(unix)]
    native: Vec<((u64, u64), &'a Path)>,
}
impl InputAliases<'_> {
    pub(crate) fn overlaps(
        &self,
        path: &Path,
        metadata: Option<&std::fs::Metadata>,
        critical: bool,
    ) -> bool {
        if let Some(entry) = self.entries.get(path)
            && !(critical
                && entry.roles & !(SourceRole::Project as u8 | SourceRole::CriticalHtml as u8) == 0)
        {
            return true;
        }
        #[cfg(unix)]
        if let Some(metadata) = metadata {
            use std::os::unix::fs::MetadataExt;
            let id = (metadata.dev(), metadata.ino());
            let start = self.native.partition_point(|(key, _)| *key < id);
            return self.native[start..]
                .iter()
                .take_while(|(key, _)| *key == id)
                .any(|(_, canonical)| *canonical != path);
        }
        #[cfg(not(unix))]
        let _ = metadata;
        false
    }
}

pub(crate) struct SourceStore {
    root: PathBuf,
    #[cfg(unix)]
    authority: once_cell::sync::OnceCell<UnixInputRoot>,
    #[cfg(unix)]
    extra_authorities: Vec<UnixInputRoot>,
    allowed_roots: Vec<PathBuf>,
    state: Mutex<CaptureState>,
    /// Signalled when a read in `CaptureState::reading` ends.
    read_done: Condvar,
    budget: Arc<CaptureBudget>,
    metadata_budget: Arc<MetadataBudget>,
    max_files: usize,
    retained_views: bool,
    stable_membership: bool,
}

impl SourceStore {
    pub(crate) fn with_input_aliases<R>(
        &self,
        work: impl FnOnce(&InputAliases<'_>) -> Result<R, GrimoireCssError>,
    ) -> Result<R, GrimoireCssError> {
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        #[cfg(unix)]
        let mut reservation = self.metadata_reservation();
        #[cfg(unix)]
        reservation.grow(
            state
                .entries
                .len()
                .checked_mul(std::mem::size_of::<((u64, u64), &Path)>())
                .ok_or_else(|| reservation.overflow())?,
        )?;
        let aliases = InputAliases {
            entries: &state.entries,
            #[cfg(unix)]
            native: {
                let mut native: Vec<_> = state
                    .entries
                    .iter()
                    .map(|(path, entry)| (entry.version.native_id(), path.as_path()))
                    .collect();
                native.sort_unstable();
                native
            },
        };
        work(&aliases)
    }

    pub(crate) fn output_overlaps_input(
        &self,
        path: &Path,
        metadata: Option<&std::fs::Metadata>,
        critical: bool,
    ) -> Result<bool, GrimoireCssError> {
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        Ok(state.entries.iter().any(|(canonical, entry)| {
            let same = canonical == path
                || metadata.is_some_and(|metadata| entry.version.same_file(metadata));
            let allowed = critical
                && canonical == path
                && entry.roles & !(SourceRole::Project as u8 | SourceRole::CriticalHtml as u8) == 0;
            same && !allowed
        }))
    }

    pub(crate) fn settings_changed_by(&self, path: &Path) -> Result<bool, GrimoireCssError> {
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        let settings = SourceRole::Config as u8
            | SourceRole::ExternalConfig as u8
            | SourceRole::Browserslist as u8
            | SourceRole::Animation as u8;
        Ok(state.bindings.iter().any(|(display, binding)| {
            (display == path
                || binding.canonical == path
                || display.starts_with(path)
                || binding.canonical.starts_with(path))
                && state
                    .entries
                    .get(&binding.canonical)
                    .is_some_and(|entry| entry.roles & settings != 0)
        }) || state.queries.iter().any(|query| {
            query.path == path
                || query.path.starts_with(path)
                || (path.starts_with(&query.path) && query.selection.matches(path))
        }))
    }

    /// Adopt an already published prepared source without post-commit filesystem I/O.
    /// False requires reconciliation; it must not turn a completed commit into Err.
    pub(crate) fn adopt_prepared<'a>(
        &self,
        updates: impl Iterator<Item = (&'a Path, Arc<SourceFile>, u64)>,
        version: impl Fn(&Path) -> Option<InputVersion>,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let mut complete = true;
        for (path, source, fingerprint) in updates {
            let Some(display) = path
                .is_absolute()
                .then(|| std::path::absolute(path).ok())
                .flatten()
            else {
                complete = false;
                continue;
            };
            let Some(canonical) = state.bindings.get(&display).map(|b| b.canonical.clone()) else {
                complete = false;
                continue;
            };
            let Some(version) = version(&canonical) else {
                complete = false;
                continue;
            };
            let Some(entry) = state.entries.get_mut(&canonical) else {
                complete = false;
                continue;
            };
            entry.source = source;
            entry.version = version;
            entry.content_hash = Some(fingerprint);
            for binding in state
                .bindings
                .values_mut()
                .filter(|binding| binding.canonical == canonical)
            {
                binding.version = version;
            }
        }
        complete
    }

    /// The index keeps tokens/spans; only raw/HTML consumers keep disk payloads.
    pub(crate) fn release_project_text(
        &self,
        source: &SourceFile,
        fingerprint: u64,
    ) -> Result<(), GrimoireCssError> {
        let display = std::path::absolute(source.path().expect("project disk path"))?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        let CaptureState {
            entries, bindings, ..
        } = &mut *state;
        if let Some(entry) = bindings
            .get(&display)
            .and_then(|binding| entries.get_mut(&binding.canonical))
        {
            entry.content_hash = Some(fingerprint);
            if entry.source.content().is_some()
                && entry.roles
                    & (SourceRole::SharedCss as u8
                        | SourceRole::CriticalCss as u8
                        | SourceRole::CriticalHtml as u8
                        | SourceRole::Animation as u8)
                    == 0
            {
                entry.source = Arc::new(entry.source.without_text());
            }
        }
        Ok(())
    }

    /// Removes the capture that a build read ahead of its merge and then gave up: the entry of the
    /// file that `path` is bound to, and every binding to that entry. Only an entry that still
    /// holds its text and has the project role only is removed. Otherwise nothing changes: a
    /// released text or a dependency role stays, as a build that captures one file at a time
    /// leaves it. The capture charge of the text returns when the last other owner of the text
    /// drops it; a later capture of the path reads the file again.
    pub(crate) fn forget_project_capture(&self, path: &Path) -> Result<(), GrimoireCssError> {
        let display = std::path::absolute(path)?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        let CaptureState {
            entries, bindings, ..
        } = &mut *state;
        let Some(canonical) = bindings.get(&display).map(|binding| &binding.canonical) else {
            return Ok(());
        };
        if !entries.get(canonical).is_some_and(|entry| {
            entry.source.content().is_some() && entry.roles == SourceRole::Project as u8
        }) {
            return Ok(());
        }
        let canonical = canonical.clone();
        entries.remove(&canonical);
        bindings.retain(|_, binding| binding.canonical != canonical);
        Ok(())
    }

    pub(crate) fn release_parsed_text(&self) -> Result<(), GrimoireCssError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        for entry in state.entries.values_mut() {
            if entry.content_hash.is_none() {
                entry.content_hash = entry
                    .source
                    .content()
                    .map(|text| content_hash(text.as_str()));
            }
            if entry.source.content().is_some()
                && entry.roles
                    & (SourceRole::SharedCss as u8
                        | SourceRole::CriticalCss as u8
                        | SourceRole::CriticalHtml as u8
                        | SourceRole::Animation as u8)
                    == 0
            {
                entry.source = Arc::new(entry.source.without_text());
            }
        }
        Ok(())
    }

    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            #[cfg(unix)]
            authority: once_cell::sync::OnceCell::new(),
            #[cfg(unix)]
            extra_authorities: Vec::new(),
            allowed_roots: Vec::new(),
            state: Mutex::new(CaptureState::default()),
            read_done: Condvar::new(),
            budget: PROCESS_CAPTURE_BUDGET.clone(),
            metadata_budget: PROCESS_METADATA_BUDGET.clone(),
            max_files: 10_000,
            retained_views: false,
            stable_membership: false,
        }
    }

    pub(crate) fn with_allowed_roots(
        root: &Path,
        additional: &[PathBuf],
    ) -> Result<Self, GrimoireCssError> {
        let mut store = Self::new(root);
        if additional.is_empty() {
            return Ok(store);
        }
        store.allowed_roots.push(std::fs::canonicalize(root)?);
        #[cfg(unix)]
        store.authority()?.check_root()?;
        for path in additional {
            if !path.is_absolute() {
                return Err(GrimoireCssError::InvalidInput(
                    "input roots must be absolute".into(),
                ));
            }
            let canonical = std::fs::canonicalize(path)?;
            if !store.allowed_roots.contains(&canonical) {
                #[cfg(unix)]
                store
                    .extra_authorities
                    .push(UnixInputRoot::new(&canonical)?);
                #[cfg(not(unix))]
                if !std::fs::metadata(&canonical)?.is_dir() {
                    return Err(GrimoireCssError::InvalidPath(
                        canonical.display().to_string(),
                    ));
                }
                store.allowed_roots.push(canonical);
            }
        }
        Ok(store)
    }

    /// Fork immutable captured versions; changed files and their aliases recapture.
    /// Private caller supplies absolute/resolved paths as in capture().
    pub(crate) fn fork_changed(&self, changed: &[PathBuf]) -> Result<Self, GrimoireCssError> {
        let mut fork = self.fresh_attempt()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?
            .clone();
        fork.stable_membership = !changed.is_empty()
            && changed.iter().all(|path| {
                state
                    .bindings
                    .get(path)
                    .and_then(|binding| state.entries.get(&binding.canonical))
                    .is_some_and(|entry| {
                        entry.roles & SourceRole::Project as u8 != 0
                            && entry.roles
                                & !(SourceRole::Project as u8 | SourceRole::CriticalHtml as u8)
                                == 0
                    })
                    && path.is_file()
            });
        let invalid: std::collections::HashSet<_> = state
            .bindings
            .iter()
            .filter(|(display, binding)| {
                changed.iter().any(|path| {
                    *display == path
                        || binding.canonical == *path
                        || display.starts_with(path)
                        || binding.canonical.starts_with(path)
                })
            })
            .map(|(_, binding)| binding.canonical.clone())
            .collect();
        state
            .entries
            .retain(|canonical, _| !invalid.contains(canonical));
        state
            .bindings
            .retain(|_, binding| !invalid.contains(&binding.canonical));
        fork.state = Mutex::new(state);
        fork.retained_views = true;
        Ok(fork)
    }

    /// Retain project snapshots across a settings notification, not settings views.
    /// Full discovery and validate() still observe membership and every binding.
    pub(crate) fn fork_settings(&self, changed: &[PathBuf]) -> Result<Self, GrimoireCssError> {
        let mut invalidate = changed.to_vec();
        {
            let state = self.state.lock().map_err(|_| {
                GrimoireCssError::RuntimeError("Source store lock is poisoned".into())
            })?;
            for (path, binding) in &state.bindings {
                if state
                    .entries
                    .get(&binding.canonical)
                    .is_some_and(|entry| entry.roles != SourceRole::Project as u8)
                {
                    invalidate.push(path.clone());
                }
            }
        }
        let mut fork = self.fork_changed(&invalidate)?;
        fork.stable_membership = false;
        fork.state
            .get_mut()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?
            .queries
            .clear();
        Ok(fork)
    }

    pub(crate) fn membership_unchanged(&self) -> bool {
        self.stable_membership
    }

    /// Full recapture keeps the session's original authority and process quotas.
    pub(crate) fn fresh_attempt(&self) -> Result<Self, GrimoireCssError> {
        let mut fork = Self::new(&self.root);
        #[cfg(unix)]
        if let Some(root) = self.authority.get() {
            fork.authority = once_cell::sync::OnceCell::with_value(root.try_clone()?);
        }
        fork.allowed_roots = self.allowed_roots.clone();
        #[cfg(unix)]
        {
            fork.extra_authorities = self
                .extra_authorities
                .iter()
                .map(UnixInputRoot::try_clone)
                .collect::<Result<_, _>>()?;
        }
        fork.budget = self.budget.clone();
        fork.metadata_budget = self.metadata_budget.clone();
        fork.max_files = self.max_files;
        Ok(fork)
    }

    #[cfg(test)]
    pub(crate) fn with_budget(root: &Path, budget: &Arc<CaptureBudget>) -> Self {
        let mut store = Self::new(root);
        store.budget = budget.clone();
        store
    }

    #[cfg(unix)]
    pub(crate) fn authority(&self) -> Result<&UnixInputRoot, GrimoireCssError> {
        self.authority
            .get_or_try_init(|| UnixInputRoot::new(&self.root))
    }

    #[cfg(unix)]
    fn authority_for(&self, path: &Path) -> Result<&UnixInputRoot, GrimoireCssError> {
        if self.extra_authorities.is_empty() {
            return self.authority();
        }
        self.authority_for_canonical(&std::fs::canonicalize(path)?)
    }

    /// The root whose canonical path contains `canonical`, which the caller already resolved.
    #[cfg(unix)]
    fn authority_for_canonical(
        &self,
        canonical: &Path,
    ) -> Result<&UnixInputRoot, GrimoireCssError> {
        let primary = self.authority()?;
        if self.extra_authorities.is_empty() {
            return Ok(primary);
        }
        let selected = std::iter::once(primary)
            .chain(&self.extra_authorities)
            .zip(&self.allowed_roots)
            .find(|(_, root)| canonical.starts_with(root))
            .map(|(authority, _)| authority);
        selected.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "input resolves outside explicit roots",
            )
            .into()
        })
    }

    #[cfg(test)]
    pub(crate) fn with_metadata_budget(root: &Path, budget: &Arc<MetadataBudget>) -> Self {
        let mut store = Self::new(root);
        store.metadata_budget = budget.clone();
        store
    }

    pub(crate) fn metadata_reservation(&self) -> super::metadata_budget::MetadataReservation {
        self.metadata_budget.reservation()
    }

    /// Resolve discovery identity/type without opening or reading file contents.
    pub(crate) fn discovery_info(&self, path: &Path) -> Result<(PathBuf, bool), GrimoireCssError> {
        let metadata = self.discovery_metadata(path)?;
        Ok((
            metadata.canonical,
            metadata.kind == DiscoveryKind::Directory,
        ))
    }

    pub(crate) fn discovery_metadata(
        &self,
        path: &Path,
    ) -> Result<DiscoveryMetadata, GrimoireCssError> {
        if self.retained_views {
            let state = self.state.lock().map_err(|_| {
                GrimoireCssError::RuntimeError("Source store lock is poisoned".into())
            })?;
            if let Some(binding) = state.bindings.get(path) {
                // This is an admitted immutable file view, not a new read grant.
                // validate() still resolves every physical binding before commit.
                return Ok(DiscoveryMetadata {
                    canonical: binding.canonical.clone(),
                    kind: DiscoveryKind::RegularFile,
                });
            }
        }
        #[cfg(unix)]
        {
            let prepared = self.authority_for(path)?.prepare(path)?;
            let kind = if prepared.is_directory() {
                DiscoveryKind::Directory
            } else if prepared.is_regular_file() {
                DiscoveryKind::RegularFile
            } else {
                DiscoveryKind::Other
            };
            Ok(DiscoveryMetadata {
                canonical: prepared.canonical_path().to_owned(),
                kind,
            })
        }
        #[cfg(not(unix))]
        {
            let (canonical, _) = self.prepare(path)?;
            let metadata = std::fs::metadata(&canonical)?;
            let kind = if metadata.is_dir() {
                DiscoveryKind::Directory
            } else if metadata.is_file() {
                DiscoveryKind::RegularFile
            } else {
                DiscoveryKind::Other
            };
            Ok(DiscoveryMetadata { canonical, kind })
        }
    }

    /// A session fork answers for its bound paths from their admitted views.
    pub(crate) fn uses_retained_views(&self) -> bool {
        self.retained_views
    }

    pub(crate) fn collect_directory<E: ListingEntry>(
        &self,
        entries: impl IntoIterator<Item = Result<E, GrimoireCssError>>,
    ) -> Result<DirectoryListing<E>, GrimoireCssError> {
        DirectoryListing::capture(entries, &self.metadata_budget)
    }

    /// Admits the typed entries of an opened directory.
    #[cfg(unix)]
    pub(crate) fn collect_listed(
        &self,
        opened: super::filesystem::OpenedDirectory<'_>,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        DirectoryListing::capture_in(
            opened.listed_under_canonical_path(),
            opened.map(|entry| {
                entry.map(|(path, kind)| ListedPath {
                    path: path.into_boxed_path(),
                    kind: Some(kind),
                })
            }),
            &self.metadata_budget,
        )
    }

    /// Admits copies of the entries of `listing` that `predicate` selects.
    pub(crate) fn collect_matches(
        &self,
        listing: &DirectoryListing<ListedPath>,
        predicate: impl Fn(&ListedPath) -> bool,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        listing.select(predicate, &self.metadata_budget)
    }

    /// Lists the directory `path` with the type of each entry, after resolving `path` in full.
    pub(crate) fn listed_entries(
        &self,
        path: &Path,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        #[cfg(unix)]
        {
            self.collect_listed(self.authority_for(path)?.prepare(path)?.open_directory()?)
        }
        #[cfg(not(unix))]
        {
            use super::directory_listing::EntryType;
            self.prepare(path)?;
            DirectoryListing::capture_in(
                false,
                std::fs::read_dir(path)?.map(|entry| {
                    let entry = entry?;
                    let file_type = entry.file_type()?;
                    let kind = if file_type.is_symlink() {
                        EntryType::Symlink
                    } else if file_type.is_dir() {
                        EntryType::Directory
                    } else if file_type.is_file() {
                        EntryType::File
                    } else {
                        EntryType::Other
                    };
                    Ok(ListedPath {
                        path: entry.path().into_boxed_path(),
                        kind: Some(kind),
                    })
                }),
                &self.metadata_budget,
            )
        }
    }

    /// Lists the directory `path`, which a listing of its canonical parent reported as a
    /// directory, so `path` is canonical. The path is not resolved again.
    #[cfg(unix)]
    pub(crate) fn derived_entries(
        &self,
        path: &Path,
    ) -> Result<DirectoryListing<ListedPath>, GrimoireCssError> {
        self.collect_listed(self.authority_for_canonical(path)?.listed_directory(path)?)
    }

    /// Enumerate through this attempt's opened root, admitting owned metadata.
    pub(crate) fn directory_entries(
        &self,
        path: &Path,
    ) -> Result<DirectoryListing, GrimoireCssError> {
        #[cfg(unix)]
        let entries = self
            .authority_for(path)?
            .prepare(path)?
            .open_directory()?
            .paths();
        #[cfg(not(unix))]
        let entries = {
            self.prepare(path)?;
            std::fs::read_dir(path)?.map(|entry| {
                entry
                    .map(|entry| entry.path())
                    .map_err(GrimoireCssError::from)
            })
        };
        self.collect_directory(entries)
    }

    /// Record the exact semantic listing used by initialization, without rereading.
    pub(crate) fn observe_directory(
        &self,
        path: &Path,
        selection: DirectorySelection,
        entries: &[PathBuf],
    ) -> Result<(), GrimoireCssError> {
        let members: Vec<_> = entries
            .iter()
            .filter(|path| selection.matches(path))
            .cloned()
            .collect();
        let mut state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        if let Some(previous) = state
            .queries
            .iter()
            .find(|query| query.path == path && query.selection == selection)
        {
            if previous.members != members {
                return Err(Self::changed(path));
            }
        } else {
            state.queries.push(DirectoryQuery {
                path: path.to_owned(),
                selection,
                members,
            });
        }
        Ok(())
    }

    fn validate_queries(&self, queries: &[DirectoryQuery]) -> Result<(), GrimoireCssError> {
        for query in queries {
            let entries = match self.directory_entries(&query.path) {
                Ok(entries) => Some(entries),
                Err(GrimoireCssError::Io(error))
                    if error.kind() == std::io::ErrorKind::NotFound =>
                {
                    if query.selection != DirectorySelection::Animations {
                        return Err(Self::changed(&query.path));
                    }
                    None
                }
                Err(error) => return Err(error),
            };
            let current = entries
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter(|path| query.selection.matches(path));
            if !current.eq(query.members.iter()) {
                return Err(Self::changed(&query.path));
            }
        }
        Ok(())
    }

    pub(crate) fn has_captured_path(&self, path: &Path) -> Result<bool, GrimoireCssError> {
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        Ok(state.bindings.contains_key(path) || state.entries.contains_key(path))
    }
    /// Metadata-only watch comparison against this accepted snapshot. Does not
    /// adopt the physical observation as a new baseline or authorize content reads.
    pub(crate) fn for_each_metadata_change(
        &self,
        observed: &Self,
        mut changed: impl FnMut(&Path),
    ) -> Result<(), GrimoireCssError> {
        observed.check_root()?;
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        for (path, binding) in &state.bindings {
            #[cfg(unix)]
            let current = observed
                .authority_for(path)?
                .prepare(path)
                .map(|p| p.version());
            #[cfg(not(unix))]
            let current = observed.prepare(path).map(|(_, version)| version);
            match current {
                Ok(version) if version == binding.version => {}
                Ok(_) => changed(path),
                Err(GrimoireCssError::Io(error))
                    if error.kind() == std::io::ErrorKind::NotFound =>
                {
                    changed(path)
                }
                Err(error) => return Err(error),
            }
        }
        for query in &state.queries {
            let listing = match observed.directory_entries(&query.path) {
                Ok(listing) => Some(listing),
                Err(GrimoireCssError::Io(error))
                    if error.kind() == std::io::ErrorKind::NotFound =>
                {
                    None
                }
                Err(error) => return Err(error),
            };
            if !listing
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter(|p| query.selection.matches(p))
                .eq(query.members.iter())
            {
                changed(&query.path);
            }
        }
        observed.check_root()
    }

    pub(crate) fn check_root(&self) -> Result<(), GrimoireCssError> {
        #[cfg(unix)]
        if let Some(root) = self.authority.get() {
            root.check_root()?;
        }
        #[cfg(unix)]
        for root in &self.extra_authorities {
            root.check_root()?;
        }
        Ok(())
    }

    fn changed(path: &Path) -> GrimoireCssError {
        GrimoireCssError::SourceChanged {
            path: path.to_owned(),
        }
    }

    #[cfg(not(unix))]
    fn prepare(&self, path: &Path) -> Result<(PathBuf, InputVersion), GrimoireCssError> {
        let root = std::fs::canonicalize(&self.root)?;
        let canonical = std::fs::canonicalize(path)?;
        if !canonical.starts_with(root)
            && !self
                .allowed_roots
                .iter()
                .any(|root| canonical.starts_with(root))
        {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
        let version = InputVersion::of(&std::fs::metadata(&canonical)?)?;
        Ok((canonical, version))
    }

    pub(crate) fn capture(
        &self,
        path: &Path,
        role: SourceRole,
    ) -> Result<(SourceId, Arc<SourceFile>), GrimoireCssError> {
        self.capture_at(path, role, None)
    }

    pub(crate) fn capture_project(
        &self,
        path: &Path,
        canonical: &Path,
    ) -> Result<(SourceId, Arc<SourceFile>), GrimoireCssError> {
        self.capture_at(path, SourceRole::Project, Some(canonical))
    }

    fn capture_at(
        &self,
        path: &Path,
        role: SourceRole,
        expected: Option<&Path>,
    ) -> Result<(SourceId, Arc<SourceFile>), GrimoireCssError> {
        if self.retained_views {
            let mut state = self.state.lock().map_err(|_| {
                GrimoireCssError::RuntimeError("Source store lock is poisoned".into())
            })?;
            let CaptureState {
                bindings, entries, ..
            } = &mut *state;
            if let Some(binding) = bindings.get(path) {
                if expected.is_some_and(|expected| expected != binding.canonical) {
                    return Err(Self::changed(path));
                }
                let entry = entries
                    .get_mut(&binding.canonical)
                    .expect("captured binding");
                if entry.source.content().is_none() && !matches!(role, SourceRole::Project) {
                    return Err(GrimoireCssError::RuntimeError(
                        "Dependency payload requested after project text release".into(),
                    ));
                }
                entry.roles |= role as u8;
                let source = if entry.source.path() == Some(path) {
                    entry.source.clone()
                } else {
                    Arc::new(SourceFile::alias(
                        path,
                        &entry.source,
                        &self.metadata_budget,
                    )?)
                };
                return Ok((entry.id, source));
            }
        }
        #[cfg(unix)]
        if !self.retained_views
            && matches!(role, SourceRole::Project)
            && let Some(expected) = expected
            && let Some(captured) = self.capture_discovered(path, expected)?
        {
            return Ok(captured);
        }
        #[cfg(unix)]
        let prepared = self.authority_for(path)?.prepare(path)?;
        #[cfg(unix)]
        let (canonical, version) = (prepared.canonical_path().to_owned(), prepared.version());
        #[cfg(not(unix))]
        let (canonical, version) = self.prepare(path)?;

        if expected.is_some_and(|expected| expected != canonical) {
            return Err(Self::changed(path));
        }

        let display = std::path::absolute(path)?;
        let claim = match self.claim(path, &display, &canonical, version, role)? {
            Claim::Captured(captured) => return Ok(captured),
            Claim::Read(claim) => claim,
        };
        #[cfg(unix)]
        let source = Arc::new(Filesystem::read_prepared_with_budget(
            prepared,
            &self.budget,
            &self.metadata_budget,
        )?);
        #[cfg(not(unix))]
        let source = Arc::new(Filesystem::read_source_file_with_budget(
            path,
            &self.budget,
            &self.metadata_budget,
        )?);
        #[cfg(test)]
        super::race_points::reached(super::race_points::Stage::Read, path);
        #[cfg(unix)]
        let verified = self.authority_for(path)?.prepare(path)?;
        #[cfg(unix)]
        let same = verified.canonical_path() == canonical && verified.version() == version;
        #[cfg(not(unix))]
        let same = self.prepare(path)? == (canonical.clone(), version);
        if !same {
            return Err(Self::changed(path));
        }
        self.insert(claim, path, display, version, role, source)
    }

    /// Under the lock: the capture that the store already holds, or a claim to read `canonical`
    /// without the lock. Waits while another thread reads the same file.
    fn claim(
        &self,
        path: &Path,
        display: &Path,
        canonical: &Path,
        version: InputVersion,
        role: SourceRole,
    ) -> Result<Claim<'_>, GrimoireCssError> {
        let mut state = self.lock_state()?;
        loop {
            if let Some(captured) =
                self.captured(&mut state, path, display, canonical, version, role)?
            {
                return Ok(Claim::Captured(captured));
            }
            if !state.reading.contains(canonical) {
                break;
            }
            state = self.read_done.wait(state).map_err(|_| Self::poisoned())?;
        }
        Ok(Claim::Read(self.reserve(&mut state, canonical)?))
    }

    /// Reserves a read of `canonical`, counted against the file limit until it ends.
    fn reserve(
        &self,
        state: &mut CaptureState,
        canonical: &Path,
    ) -> Result<ReadClaim<'_>, GrimoireCssError> {
        if state.entries.len() + state.reading.len() == self.max_files {
            return Err(super::input_limits::exceeded(
                "snapshot files",
                self.max_files,
                (0, 0),
            ));
        }
        state.reading.insert(canonical.to_owned());
        Ok(ReadClaim {
            store: self,
            canonical: Some(canonical.to_owned()),
        })
    }

    /// Records the read of a claimed file and ends the claim.
    fn insert(
        &self,
        mut claim: ReadClaim<'_>,
        path: &Path,
        display: PathBuf,
        version: InputVersion,
        role: SourceRole,
        source: Arc<SourceFile>,
    ) -> Result<(SourceId, Arc<SourceFile>), GrimoireCssError> {
        let canonical = claim.canonical.take().expect("an open claim");
        let mut state = self.lock_state()?;
        state.reading.remove(&canonical);
        let recorded = (|| {
            if let Some(binding) = state.bindings.get(&display)
                && (binding.canonical != canonical || binding.version != version)
            {
                return Err(Self::changed(path));
            }
            let id = SourceId(state.next_id);
            state.next_id = state
                .next_id
                .checked_add(1)
                .ok_or_else(|| GrimoireCssError::RuntimeError("Source id exhausted".into()))?;
            state.entries.insert(
                canonical.clone(),
                Entry {
                    id,
                    version,
                    source: source.clone(),
                    roles: role as u8,
                    content_hash: None,
                },
            );
            state
                .bindings
                .entry(display)
                .or_insert(Binding { canonical, version });
            Ok((id, source))
        })();
        drop(state);
        self.read_done.notify_all();
        recorded
    }

    fn poisoned() -> GrimoireCssError {
        GrimoireCssError::RuntimeError("Source store lock is poisoned".into())
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, CaptureState>, GrimoireCssError> {
        self.state.lock().map_err(|_| Self::poisoned())
    }

    /// The capture of `canonical` at `version` that the store already holds, bound to `path`.
    /// `None` when it holds no entry for `canonical`; `source_changed` when the path is bound to
    /// another file or version, or the held entry has another version.
    fn captured(
        &self,
        state: &mut CaptureState,
        path: &Path,
        display: &Path,
        canonical: &Path,
        version: InputVersion,
        role: SourceRole,
    ) -> Result<Option<(SourceId, Arc<SourceFile>)>, GrimoireCssError> {
        if let Some(binding) = state.bindings.get(display)
            && (binding.canonical != canonical || binding.version != version)
        {
            return Err(Self::changed(path));
        }
        let Some(entry) = state.entries.get_mut(canonical) else {
            return Ok(None);
        };
        if version != entry.version {
            return Err(Self::changed(path));
        }
        if entry.source.content().is_none() && !matches!(role, SourceRole::Project) {
            return Err(GrimoireCssError::RuntimeError(
                "Dependency payload requested after project text release".into(),
            ));
        }
        let source = if entry.source.path() == Some(path) {
            entry.source.clone()
        } else {
            Arc::new(SourceFile::alias(
                path,
                &entry.source,
                &self.metadata_budget,
            )?)
        };
        entry.roles |= role as u8;
        let id = entry.id;
        state
            .bindings
            .entry(display.to_owned())
            .or_insert_with(|| Binding {
                canonical: canonical.to_owned(),
                version,
            });
        Ok(Some((id, source)))
    }

    /// Captures a project file that discovery found at its own canonical path and that the store
    /// holds neither by its path nor by its canonical path. The file is opened from the root
    /// along that path without following links, and the version of the opened descriptor must be
    /// the same before and after the read. `None`: the file takes the full resolution.
    /// `validate` checks the path again before publication.
    #[cfg(unix)]
    fn capture_discovered(
        &self,
        path: &Path,
        canonical: &Path,
    ) -> Result<Option<(SourceId, Arc<SourceFile>)>, GrimoireCssError> {
        use std::path::Component;
        // Only a path that is its own canonical path, plain and below a root, is opened as it
        // is: opening it without following links opens exactly the discovered file. A path that
        // reaches its file through a link can be retargeted, so it is resolved again; anything
        // else is reported as before.
        let display = std::path::absolute(path)?;
        if display.as_os_str() != canonical.as_os_str() {
            return Ok(None);
        }
        let Ok(authority) = self.authority_for_canonical(canonical) else {
            return Ok(None);
        };
        if !canonical.starts_with(authority.path())
            || !canonical
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
        {
            return Ok(None);
        }
        let claim = {
            let mut state = self.lock_state()?;
            if state.bindings.contains_key(&display)
                || state.entries.contains_key(canonical)
                || state.reading.contains(canonical)
            {
                return Ok(None);
            }
            self.reserve(&mut state, canonical)?
        };
        let (file, metadata) =
            authority
                .open_discovered_file(path, canonical)
                .map_err(|error| {
                    Filesystem::input_error_with_metadata(path, error, &self.metadata_budget)
                })?;
        let version = InputVersion::of(&metadata)?;
        let source = Arc::new(SourceFile::capture_reader_with_metadata(
            Some(path),
            &path.to_string_lossy(),
            &file,
            metadata.len() as usize,
            &self.budget,
            &self.metadata_budget,
        )?);
        #[cfg(test)]
        super::race_points::reached(super::race_points::Stage::Read, path);
        if InputVersion::of(&file.metadata()?)? != version {
            return Err(Self::changed(path));
        }
        self.insert(claim, path, display, version, SourceRole::Project, source)
            .map(Some)
    }

    #[cfg(unix)]
    fn regular_binding_matches<'a>(
        display: &'a Path,
        binding: &Binding,
        parents: &mut HashMap<&'a Path, PathBuf>,
        reservation: &mut super::metadata_budget::MetadataReservation,
    ) -> Result<bool, GrimoireCssError> {
        let metadata = match std::fs::symlink_metadata(display) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(Self::changed(display));
            }
            Err(error) => return Err(error.into()),
        };
        if !metadata.is_file()
            || metadata.is_symlink()
            || InputVersion::of(&metadata)? != binding.version
            || display.file_name() != binding.canonical.file_name()
        {
            return Ok(false);
        }
        let Some(parent) = display.parent() else {
            return Ok(false);
        };
        if !parents.contains_key(parent) {
            let canonical = std::fs::canonicalize(parent)?;
            reservation.grow(
                std::mem::size_of::<(&Path, PathBuf)>()
                    .checked_add(canonical.as_os_str().len())
                    .ok_or_else(|| reservation.overflow())?,
            )?;
            parents.insert(parent, canonical);
        }
        Ok(Some(parents[parent].as_path()) == binding.canonical.parent())
    }

    /// Checks that `display` still leads to the bound canonical file with the bound version.
    /// `parents` holds the resolved parent directories of the bindings checked before.
    fn check_binding<'a>(
        &self,
        display: &'a Path,
        binding: &Binding,
        parents: &mut HashMap<&'a Path, PathBuf>,
        reservation: &mut super::metadata_budget::MetadataReservation,
    ) -> Result<(), GrimoireCssError> {
        #[cfg(unix)]
        if Self::regular_binding_matches(display, binding, parents, reservation)? {
            return Ok(());
        }
        #[cfg(not(unix))]
        let _ = (parents, reservation);
        let removed = |error| match error {
            GrimoireCssError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
                Self::changed(display)
            }
            error => error,
        };
        #[cfg(unix)]
        let current = self
            .authority_for(display)?
            .prepare(display)
            .map_err(removed)?;
        #[cfg(unix)]
        let same =
            current.canonical_path() == binding.canonical && current.version() == binding.version;
        #[cfg(not(unix))]
        let same =
            self.prepare(display).map_err(removed)? == (binding.canonical.clone(), binding.version);
        if !same {
            return Err(Self::changed(display));
        }
        Ok(())
    }

    /// Checks the bindings of `chunk` in order, with a map of resolved parents of its own, and
    /// stops at the first failure.
    fn check_bindings(&self, chunk: &[(&Path, &Binding)]) -> Result<(), GrimoireCssError> {
        let mut parents = HashMap::new();
        let mut reservation = self.metadata_reservation();
        for (display, binding) in chunk {
            self.check_binding(display, binding, &mut parents, &mut reservation)?;
        }
        Ok(())
    }

    /// Verify captured file versions and semantic directory queries before publication. The
    /// bindings are checked in the order of their display paths, in chunks on up to `jobs`
    /// threads; the first failure in that order is reported. The state lock stays with the
    /// calling thread for the whole check.
    pub(crate) fn validate(&self, jobs: usize) -> Result<(), GrimoireCssError> {
        self.check_root()?;
        let state = self
            .state
            .lock()
            .map_err(|_| GrimoireCssError::RuntimeError("Source store lock is poisoned".into()))?;
        let mut reservation = self.metadata_reservation();
        reservation.grow(
            state
                .bindings
                .len()
                .checked_mul(size_of::<(&Path, &Binding)>())
                .ok_or_else(|| reservation.overflow())?,
        )?;
        let mut bindings: Vec<(&Path, &Binding)> = state
            .bindings
            .iter()
            .map(|(display, binding)| (display.as_path(), binding))
            .collect();
        bindings.sort_unstable_by(|a, b| a.0.as_os_str().cmp(b.0.as_os_str()));
        let chunks: Vec<_> = bindings.chunks(VALIDATION_CHUNK).collect();
        let checked = if bindings.len() < VALIDATION_MINIMUM {
            None
        } else {
            super::build_workers::run_ordered(
                &chunks,
                jobs,
                || true,
                |chunk| self.check_bindings(chunk),
            )?
        };
        match checked {
            // A chunk above the first failed chunk is not checked; the lowest failure comes first.
            Some(results) => {
                if let Some(error) = results.into_iter().flatten().find_map(Result::err) {
                    return Err(error);
                }
            }
            None => self.check_bindings(&bindings)?,
        }
        self.validate_queries(&state.queries)?;
        self.check_root()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::parser::ParserFs;
    use crate::infrastructure::GrimoireCssDiagnostic;
    use std::fs;
    use tempfile::tempdir;

    /// Threads that capture one file at the same time, by its path, by an alias and as a
    /// discovered project file, get one entry: every capture has its id and its text.
    #[cfg(unix)]
    #[test]
    fn concurrent_captures_of_one_file_share_one_entry() {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap();
        let page = root.join("a.html");
        fs::write(&page, "page").unwrap();
        std::os::unix::fs::symlink("a.html", root.join("alias.html")).unwrap();
        for _ in 0..20 {
            let store = SourceStore::new(&root);
            let barrier = std::sync::Barrier::new(12);
            let ids: Vec<SourceId> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..12)
                    .map(|thread| {
                        let (store, barrier, page, root) = (&store, &barrier, &page, &root);
                        scope.spawn(move || {
                            barrier.wait();
                            let (id, source) = match thread % 3 {
                                0 => store.capture(page, SourceRole::Project),
                                1 => store.capture(&root.join("alias.html"), SourceRole::Project),
                                _ => store.capture_project(page, page),
                            }
                            .unwrap();
                            assert_eq!(source.content().unwrap().as_str(), "page");
                            id
                        })
                    })
                    .collect();
                threads
                    .into_iter()
                    .map(|thread| thread.join().unwrap())
                    .collect()
            });
            assert!(ids.iter().all(|id| *id == ids[0]));
            let state = store.state.lock().unwrap();
            assert_eq!(state.entries.len(), 1);
            assert_eq!(state.bindings.len(), 2);
        }
    }

    /// Reads in flight count against the file limit: captures of more distinct files than the
    /// limit at the same time record no more files than the limit, and the others fail with it.
    #[test]
    fn concurrent_captures_never_exceed_the_file_limit() {
        let fixture = tempdir().unwrap();
        let root = fs::canonicalize(fixture.path()).unwrap();
        let pages: Vec<PathBuf> = (0..12).map(|n| root.join(format!("{n}.html"))).collect();
        for page in &pages {
            fs::write(page, "x".repeat(1 << 16)).unwrap();
        }
        for _ in 0..20 {
            let mut store = SourceStore::new(&root);
            store.max_files = 3;
            let barrier = std::sync::Barrier::new(pages.len());
            let results: Vec<bool> = std::thread::scope(|scope| {
                let threads: Vec<_> = pages
                    .iter()
                    .map(|page| {
                        let (store, barrier) = (&store, &barrier);
                        scope.spawn(move || {
                            barrier.wait();
                            match store.capture(page, SourceRole::Project) {
                                Ok(_) => true,
                                Err(error) => {
                                    assert!(
                                        error.to_string().contains("snapshot files"),
                                        "{error}"
                                    );
                                    false
                                }
                            }
                        })
                    })
                    .collect();
                threads
                    .into_iter()
                    .map(|thread| thread.join().unwrap())
                    .collect()
            });
            assert_eq!(results.iter().filter(|captured| **captured).count(), 3);
            assert_eq!(store.state.lock().unwrap().entries.len(), 3);
        }
    }

    /// A project file whose path or a parent directory became a link after discovery is
    /// reported as changed and not read through the link.
    #[cfg(unix)]
    #[test]
    fn discovered_capture_never_follows_a_replaced_component() {
        use std::os::unix::fs::symlink;
        for change in ["none", "file-link", "parent-link", "outside-link"] {
            let fixture = tempdir().unwrap();
            let base = fs::canonicalize(fixture.path()).unwrap();
            let root = base.join("root");
            fs::create_dir_all(root.join("site")).unwrap();
            fs::create_dir_all(root.join("copy")).unwrap();
            fs::create_dir_all(base.join("outside")).unwrap();
            fs::write(root.join("site/a.html"), "site").unwrap();
            fs::write(root.join("copy/a.html"), "copy").unwrap();
            fs::write(base.join("outside/a.html"), "outside").unwrap();
            let page = root.join("site/a.html");
            match change {
                "none" => {}
                "file-link" => {
                    fs::remove_file(&page).unwrap();
                    symlink(root.join("copy/a.html"), &page).unwrap();
                }
                "parent-link" => {
                    fs::rename(root.join("site"), root.join("moved")).unwrap();
                    symlink(root.join("copy"), root.join("site")).unwrap();
                }
                "outside-link" => {
                    fs::remove_file(&page).unwrap();
                    symlink(base.join("outside/a.html"), &page).unwrap();
                }
                _ => unreachable!(),
            }
            let store = SourceStore::new(&root);
            let result = store.capture_project(&page, &page);
            if change == "none" {
                let (_, source) = result.unwrap();
                assert_eq!(source.content().unwrap().as_str(), "site");
                store.validate(1).unwrap();
            } else {
                assert!(
                    matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
                    "{change}: {result:?}"
                );
            }
        }
    }

    /// A discovered project file that vanished, cannot be read or is not regular keeps the
    /// error of a resolved capture.
    #[cfg(unix)]
    #[test]
    fn discovered_capture_keeps_the_errors_of_a_resolved_capture() {
        use std::os::unix::fs::PermissionsExt;
        for case in ["missing", "unreadable", "fifo", "directory"] {
            let fixture = tempdir().unwrap();
            let root = fs::canonicalize(fixture.path()).unwrap();
            let page = root.join("a.html");
            match case {
                "missing" => {}
                "unreadable" => {
                    fs::write(&page, "page").unwrap();
                    fs::set_permissions(&page, fs::Permissions::from_mode(0o000)).unwrap();
                }
                "fifo" => assert!(
                    std::process::Command::new("/usr/bin/mkfifo")
                        .arg(&page)
                        .status()
                        .unwrap()
                        .success()
                ),
                "directory" => fs::create_dir(&page).unwrap(),
                _ => unreachable!(),
            }
            let discovered = SourceStore::new(&root).capture_project(&page, &page);
            let resolved = SourceStore::new(&root).capture(&page, SourceRole::Project);
            let render =
                |result: &Result<(SourceId, Arc<SourceFile>), GrimoireCssError>| match result {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => format!("{error:?}"),
                };
            assert_ne!(render(&discovered), "ok", "{case}");
            assert_eq!(render(&discovered), render(&resolved), "{case}");
            if case == "unreadable" {
                fs::set_permissions(&page, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
    }

    // The final check of many bindings runs in chunks on several threads. It finds a change in
    // the last chunk and, of several changed files, reports the first in path order, as one job
    // does. One job starts no thread.
    #[test]
    fn final_check_reports_the_first_changed_path_in_path_order() {
        let fixture = tempdir().unwrap();
        let count = VALIDATION_MINIMUM.max(4 * VALIDATION_CHUNK);
        let directories = ["a", "b", "c"];
        let mut paths = Vec::new();
        for index in 0..count {
            let directory = fixture.path().join(directories[index % 3]);
            fs::create_dir_all(&directory).unwrap();
            let path = directory.join(format!("page-{index:05}.html"));
            fs::write(&path, "c:red").unwrap();
            paths.push(path);
        }
        paths.sort();
        let store = SourceStore::new(fixture.path());
        for path in &paths {
            store.capture(path, SourceRole::Project).unwrap();
        }
        let check = |jobs| {
            crate::core::build_workers::observe_threads(|| match store.validate(jobs) {
                Err(GrimoireCssError::SourceChanged { path }) => Some(path),
                Ok(()) => None,
                Err(error) => panic!("{error}"),
            })
        };
        assert_eq!(check(1).0, None);
        let last = &paths[count - 1];
        fs::write(last, "c:blue;").unwrap();
        let middle = &paths[count / 2];
        for changed in [last, middle] {
            if changed == middle {
                fs::write(middle, "c:green;").unwrap();
            }
            let (found, threads) = check(1);
            assert_eq!(found.as_ref(), Some(changed));
            assert!(threads.is_empty(), "{threads:?}");
            // Other tests may hold every worker permit for a while.
            let parallel = (0..2000).any(|_| {
                let (found, threads) = check(7);
                assert_eq!(found.as_ref(), Some(changed));
                let started = !threads.is_empty();
                if !started {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                started
            });
            assert!(parallel, "no check ran on several threads");
        }
    }

    #[cfg(unix)]
    #[test]
    fn final_binding_validation_rejects_parent_retarget_even_for_same_native_leaf() {
        use std::os::unix::fs::symlink;
        let root = tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(first.join("a.txt"), "c:red").unwrap();
        fs::hard_link(first.join("a.txt"), second.join("a.txt")).unwrap();
        let alias = root.path().join("alias");
        symlink(&first, &alias).unwrap();
        let path = alias.join("a.txt");
        let store = SourceStore::new(root.path());
        store.capture(&path, SourceRole::Project).unwrap();
        store.validate(1).unwrap();
        let version = InputVersion::of(&fs::metadata(&path).unwrap()).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink(&second, &alias).unwrap();
        assert_eq!(
            InputVersion::of(&fs::metadata(&path).unwrap()).unwrap(),
            version
        );
        assert!(matches!(
            store.validate(1),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn explicit_sibling_grant_supports_capture_glob_and_rejects_other_roots() {
        use std::os::unix::fs::symlink;
        let base = tempdir().unwrap();
        let primary = base.path().join("main");
        let extra = base.path().join("shared");
        let other = base.path().join("other");
        for root in [&primary, &extra, &other] {
            fs::create_dir(root).unwrap();
        }
        fs::write(extra.join("a.txt"), "c:red").unwrap();
        fs::write(other.join("b.txt"), "c:blue").unwrap();
        let plain = SourceStore::new(&primary);
        assert!(
            plain
                .capture(&extra.join("a.txt"), SourceRole::Project)
                .is_err()
        );
        let store =
            SourceStore::with_allowed_roots(&primary, std::slice::from_ref(&extra)).unwrap();
        assert_eq!(
            store
                .capture(&extra.join("a.txt"), SourceRole::Project)
                .unwrap()
                .1
                .content()
                .unwrap()
                .as_str(),
            "c:red"
        );
        let matches =
            crate::core::input_paths::resolve_pattern_in_store(&primary, &store, "../shared/*.txt")
                .unwrap();
        assert_eq!(matches.len(), 1);
        symlink(other.join("b.txt"), extra.join("escape.txt")).unwrap();
        assert!(
            store
                .capture(&extra.join("escape.txt"), SourceRole::Project)
                .is_err()
        );
        store.validate(1).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fresh_attempt_preserves_explicit_root_handle_instead_of_regranting_replacement() {
        let base = tempdir().unwrap();
        let primary = base.path().join("main");
        let extra = base.path().join("shared");
        fs::create_dir(&primary).unwrap();
        fs::create_dir(&extra).unwrap();
        fs::write(extra.join("a.txt"), "c:red").unwrap();
        let store =
            SourceStore::with_allowed_roots(&primary, std::slice::from_ref(&extra)).unwrap();
        store
            .capture(&extra.join("a.txt"), SourceRole::Project)
            .unwrap();
        let fresh = store.fresh_attempt().unwrap();
        assert_eq!(
            fresh
                .capture(&extra.join("a.txt"), SourceRole::Project)
                .unwrap()
                .1
                .content()
                .unwrap()
                .as_str(),
            "c:red"
        );
        fs::rename(&extra, base.path().join("old-shared")).unwrap();
        fs::create_dir(&extra).unwrap();
        fs::write(extra.join("a.txt"), "c:blue").unwrap();
        assert!(matches!(
            store.fresh_attempt(),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(matches!(
            store.validate(1),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(matches!(
            store.fork_changed(&[]),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn retained_views_are_logical_snapshots_and_never_bypass_commit_validation() {
        use std::os::unix::fs::symlink;
        let root = tempdir().unwrap();
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        let alias = root.path().join("alias.txt");
        fs::write(&a, "c:red").unwrap();
        fs::write(&b, "c:blue").unwrap();
        symlink(&a, &alias).unwrap();
        let store = SourceStore::new(root.path());
        let (_, old) = store.capture(&alias, SourceRole::Project).unwrap();
        let next = store.fork_changed(&[]).unwrap();
        fs::remove_file(&alias).unwrap();
        symlink(&b, &alias).unwrap();
        assert_eq!(
            next.discovery_info(&alias).unwrap().0,
            fs::canonicalize(&a).unwrap()
        );
        assert!(Arc::ptr_eq(
            &old,
            &next.capture(&alias, SourceRole::Project).unwrap().1
        ));
        assert!(matches!(
            next.validate(1),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        let notified = next.fork_changed(std::slice::from_ref(&alias)).unwrap();
        assert_eq!(
            notified
                .capture(&alias, SourceRole::Project)
                .unwrap()
                .1
                .content()
                .unwrap()
                .as_str(),
            "c:blue"
        );
        notified.validate(1).unwrap();
        fs::write(&b, "c:cyan").unwrap();
        assert!(matches!(
            notified.validate(1),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
    }

    // A project capture that a build gave up is removed with every binding to it, and its charge
    // returns once its last owner drops it. A capture that a dependency also uses, and a capture
    // whose text is already released, stay as they are.
    #[cfg(unix)]
    #[test]
    fn forgetting_a_project_capture_removes_only_a_project_text() {
        use std::os::unix::fs::symlink;
        let root = tempdir().unwrap();
        let page = root.path().join("page.txt");
        let alias = root.path().join("alias.txt");
        let shared = root.path().join("shared.css");
        let released = root.path().join("released.txt");
        fs::write(&page, "color:red").unwrap();
        symlink("page.txt", &alias).unwrap();
        fs::write(&shared, "b{}").unwrap();
        fs::write(&released, "display:block").unwrap();
        let budget = Arc::new(CaptureBudget::new(1024, 16));
        let store = SourceStore::with_budget(root.path(), &budget);
        let (page_id, page_source) = store.capture(&page, SourceRole::Project).unwrap();
        let (alias_id, alias_source) = store.capture(&alias, SourceRole::Project).unwrap();
        assert_eq!(alias_id, page_id);
        let (shared_id, _) = store.capture(&shared, SourceRole::Project).unwrap();
        store.capture(&shared, SourceRole::SharedCss).unwrap();
        let (released_id, released_source) = store.capture(&released, SourceRole::Project).unwrap();
        store.release_project_text(&released_source, 7).unwrap();
        drop(released_source);
        assert_eq!(budget.retained(), (9 + 3, 2));

        store.forget_project_capture(&alias).unwrap();
        let canonical = fs::canonicalize(&page).unwrap();
        for path in [&page, &alias, &canonical] {
            assert!(
                !store.has_captured_path(path).unwrap(),
                "{}",
                path.display()
            );
        }
        // The caller still owns the text; the charge returns with it.
        assert_eq!(budget.retained(), (9 + 3, 2));
        drop((page_source, alias_source));
        assert_eq!(budget.retained(), (3, 1));
        let (again_id, again) = store.capture(&page, SourceRole::Project).unwrap();
        assert_ne!(again_id, page_id);
        assert_eq!(again.content().unwrap().as_str(), "color:red");
        assert_eq!(budget.retained(), (9 + 3, 2));

        store.forget_project_capture(&shared).unwrap();
        let (kept_id, kept) = store.capture(&shared, SourceRole::SharedCss).unwrap();
        assert_eq!(kept_id, shared_id);
        assert_eq!(kept.content().unwrap().as_str(), "b{}");
        store.forget_project_capture(&released).unwrap();
        let (kept_id, kept) = store.capture(&released, SourceRole::Project).unwrap();
        assert_eq!(kept_id, released_id);
        assert!(kept.content().is_none());
        assert_eq!(budget.retained(), (9 + 3, 2));
    }

    #[cfg(unix)]
    #[test]
    fn fork_invalidates_all_aliases_without_reusing_retained_source_id() {
        use std::os::unix::fs::symlink;
        let root = tempdir().unwrap();
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        let alias = root.path().join("alias.txt");
        fs::write(&a, "c:red").unwrap();
        fs::write(&b, "w:10px").unwrap();
        symlink(&a, &alias).unwrap();
        let store = SourceStore::new(root.path());
        let (a_id, original) = store.capture(&a, SourceRole::Project).unwrap();
        assert_eq!(store.capture(&alias, SourceRole::Project).unwrap().0, a_id);
        let (b_id, retained) = store.capture(&b, SourceRole::Project).unwrap();
        fs::write(&a, "c:green").unwrap();
        let next = store.fork_changed(std::slice::from_ref(&alias)).unwrap();
        let (new_id, changed) = next.capture(&a, SourceRole::Project).unwrap();
        assert_ne!(new_id, b_id);
        assert_ne!(new_id, a_id);
        assert_eq!(original.content().unwrap().as_str(), "c:red");
        assert_eq!(changed.content().unwrap().as_str(), "c:green");
        let (_, view) = next.capture(&alias, SourceRole::Project).unwrap();
        assert_eq!(view.captured_version(), changed.captured_version());
        let (kept_id, kept) = next.capture(&b, SourceRole::Project).unwrap();
        assert_eq!(kept_id, b_id);
        assert!(Arc::ptr_eq(&retained, &kept));
        fs::remove_file(&a).unwrap();
        let removed = next.fork_changed(std::slice::from_ref(&a)).unwrap();
        assert!(
            matches!(removed.capture(&alias,SourceRole::Project),Err(GrimoireCssError::Io(ref error)) if error.kind()==std::io::ErrorKind::NotFound)
        );
        assert_eq!(retained.content().unwrap().as_str(), "w:10px");
    }

    #[cfg(unix)]
    #[test]
    fn retained_and_fresh_attempts_keep_original_root_authority() {
        let outer = tempdir().unwrap();
        let root = outer.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a.txt"), "c:red").unwrap();
        let store = SourceStore::new(&root);
        store
            .capture(&root.join("a.txt"), SourceRole::Project)
            .unwrap();
        fs::rename(&root, outer.path().join("original")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a.txt"), "c:blue").unwrap();
        assert!(matches!(
            store.fork_changed(&[]),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(matches!(
            store.fresh_attempt(),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn project_capture_rejects_retargeted_discovery_identity_before_content_admission() {
        use std::os::unix::fs::symlink;
        let root = tempdir().unwrap();
        fs::write(root.path().join("a"), "c:red").unwrap();
        fs::write(root.path().join("b"), "c:blue").unwrap();
        let alias = root.path().join("alias");
        symlink("a", &alias).unwrap();
        let store = SourceStore::with_budget(root.path(), &Arc::new(CaptureBudget::new(0, 0)));
        let canonical = store.discovery_info(&alias).unwrap().0;
        fs::remove_file(&alias).unwrap();
        symlink("b", &alias).unwrap();
        assert!(matches!(
            store.capture_project(&alias, &canonical),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(store.state.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn manifest_keeps_hashes_roles_and_snapshot_count_after_text_release() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("project"), "c:red").unwrap();
        fs::write(root.path().join("config"), "{}").unwrap();
        fs::write(root.path().join("third"), "").unwrap();
        let mut store = SourceStore::new(root.path());
        store.max_files = 2;
        let (id, project) = store
            .capture(&root.path().join("project"), SourceRole::Project)
            .unwrap();
        store
            .release_project_text(&project, content_hash("c:red"))
            .unwrap();
        drop(project);
        let (_, config) = store
            .capture(&root.path().join("config"), SourceRole::Config)
            .unwrap();
        store
            .capture(&root.path().join("config"), SourceRole::ExternalConfig)
            .unwrap();
        store.release_parsed_text().unwrap();
        drop(config);
        let state = store.state.lock().unwrap();
        assert_eq!(state.entries.len(), 2);
        let project = &state.entries[&fs::canonicalize(root.path().join("project")).unwrap()];
        assert_eq!(
            (project.id, project.content_hash, project.roles),
            (id, Some(content_hash("c:red")), 1)
        );
        let config = &state.entries[&fs::canonicalize(root.path().join("config")).unwrap()];
        assert_eq!(
            (config.content_hash, config.roles),
            (Some(content_hash("{}")), 48)
        );
        assert!(
            state
                .entries
                .values()
                .all(|entry| entry.source.content().is_none())
        );
        drop(state);
        fs::write(root.path().join("third"), [0xff]).unwrap();
        assert!(
            matches!(
                store.capture(&root.path().join("third"), SourceRole::Browserslist),
                Err(GrimoireCssError::ResourceLimit {
                    resource: "snapshot files",
                    limit: 2,
                    ..
                })
            ),
            "the attempt-wide existing file limit must reject before invalid UTF8 is read"
        );
    }

    fn budgeted(root: &Path, budget: &Arc<CaptureBudget>) -> SourceStore {
        SourceStore::with_budget(root, budget)
    }

    #[cfg(unix)]
    #[test]
    fn batch_input_aliases_preserve_critical_role_and_native_collisions() {
        let root = tempdir().unwrap();
        let path = root.path().join("input");
        let hard = root.path().join("hard");
        fs::write(&path, "c:red").unwrap();
        fs::hard_link(&path, &hard).unwrap();
        let store = SourceStore::new(root.path());
        store.capture(&path, SourceRole::Project).unwrap();
        let canonical = fs::canonicalize(&path).unwrap();
        let hard = fs::canonicalize(&hard).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        store
            .with_input_aliases(|aliases| {
                assert!(aliases.overlaps(&canonical, Some(&metadata), false));
                assert!(!aliases.overlaps(&canonical, Some(&metadata), true));
                assert!(aliases.overlaps(&hard, Some(&metadata), true));
                Ok(())
            })
            .unwrap();
        store.capture(&path, SourceRole::SharedCss).unwrap();
        store
            .with_input_aliases(|aliases| {
                assert!(aliases.overlaps(&canonical, Some(&metadata), true));
                Ok(())
            })
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn aliases_share_one_admission_but_hardlinks_are_distinct() {
        use std::os::unix::fs::symlink;
        let fixture = tempdir().unwrap();
        let path = fixture.path().join("input");
        fs::write(&path, "c:red").unwrap();
        fs::hard_link(&path, fixture.path().join("hardlink")).unwrap();
        symlink("input", fixture.path().join("alias")).unwrap();
        fs::write(fixture.path().join("other"), "x").unwrap();
        let budget = Arc::new(CaptureBudget::new(10, 2));
        let store = budgeted(fixture.path(), &budget);
        let (id, first) = store.capture(&path, SourceRole::Project).unwrap();
        let (alias_id, alias) = store
            .capture(&fixture.path().join("alias"), SourceRole::SharedCss)
            .unwrap();
        assert_eq!(id, alias_id);
        assert!(Arc::ptr_eq(
            first.content().unwrap(),
            alias.content().unwrap()
        ));
        assert_eq!(alias.path(), Some(fixture.path().join("alias").as_path()));
        let (hard_id, hard) = store
            .capture(&fixture.path().join("hardlink"), SourceRole::CriticalCss)
            .unwrap();
        assert_ne!(hard_id, id);
        assert!(!Arc::ptr_eq(
            first.content().unwrap(),
            hard.content().unwrap()
        ));
        assert!(matches!(
            store.capture(&fixture.path().join("other"), SourceRole::Project),
            Err(GrimoireCssError::ResourceLimit { .. })
        ));
        drop(store);
        let next = budgeted(fixture.path(), &budget);
        assert!(
            next.capture(&fixture.path().join("other"), SourceRole::Project)
                .is_err()
        );
        drop(hard);
        assert_eq!(
            next.capture(&fixture.path().join("other"), SourceRole::Project)
                .unwrap()
                .1
                .content()
                .unwrap()
                .as_str(),
            "x"
        );
        assert_eq!(first.content().unwrap().as_str(), "c:red");
        drop(alias);
    }

    #[test]
    fn concurrent_roles_share_the_actual_captured_allocation() {
        let fixture = tempdir().unwrap();
        let path = fixture.path().join("input");
        fs::write(&path, "c:red").unwrap();
        let store = budgeted(fixture.path(), &Arc::new(CaptureBudget::new(5, 1)));
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let handles: Vec<_> = [
                SourceRole::Project,
                SourceRole::SharedCss,
                SourceRole::CriticalCss,
                SourceRole::CriticalHtml,
            ]
            .into_iter()
            .map(|role| {
                let (store, barrier, path) = (&store, &barrier, &path);
                scope.spawn(move || {
                    barrier.wait();
                    store.capture(path, role).unwrap()
                })
            })
            .collect();
            let captures: Vec<_> = handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect();
            for (id, source) in &captures {
                assert_eq!(*id, captures[0].0);
                assert!(Arc::ptr_eq(
                    source.content().unwrap(),
                    captures[0].1.content().unwrap()
                ));
            }
        });
        let state = store.state.lock().unwrap();
        let entries = &state.entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries.values().next().unwrap().roles,
            15,
            "all four authored roles must remain recorded"
        );
    }

    #[test]
    fn failed_decode_is_not_cached_and_diagnostic_owner_keeps_admission() {
        let fixture = tempdir().unwrap();
        let path = fixture.path().join("input");
        let original = "<p class='color:red]'>";
        fs::write(&path, [0xff]).unwrap();
        let budget = Arc::new(CaptureBudget::new(original.len(), 1));
        let store = budgeted(fixture.path(), &budget);
        assert!(store.capture(&path, SourceRole::Project).is_err());
        assert!(store.state.lock().unwrap().entries.is_empty());
        fs::write(&path, original).unwrap();
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        let classes = ParserFs::new(fixture.path())
            .classes_from_source(&source, &mut Default::default())
            .unwrap();
        let error = crate::core::spell::Spell::generate_spells_from_classes(
            classes,
            &Default::default(),
            &None,
            Some(source.clone()),
        )
        .unwrap_err();
        let diagnostic = GrimoireCssDiagnostic::from(&error);
        drop(error);
        drop(source);
        drop(store);
        fs::write(&path, "replacement").unwrap();
        let next = budgeted(fixture.path(), &budget);
        assert!(
            next.capture(&path, SourceRole::Project).is_err(),
            "the real retained diagnostic must still own the old text charge"
        );
        use miette::Diagnostic;
        let read = diagnostic
            .source_code()
            .unwrap()
            .read_span(&(0, original.len()).into(), 0, 0)
            .unwrap();
        assert!(std::str::from_utf8(read.data()).unwrap().contains(original));
        drop(read);
        drop(diagnostic);
        assert_eq!(
            next.capture(&path, SourceRole::Project)
                .unwrap()
                .1
                .content()
                .unwrap()
                .as_str(),
            "replacement"
        );
    }

    #[cfg(unix)]
    #[test]
    fn retargeted_alias_cannot_bind_two_versions_in_one_attempt() {
        use std::os::unix::fs::symlink;
        for observe_again in [false, true] {
            let fixture = tempdir().unwrap();
            fs::write(fixture.path().join("a"), "c:red").unwrap();
            fs::write(fixture.path().join("b"), "c:tan").unwrap();
            let alias = fixture.path().join("alias");
            symlink("a", &alias).unwrap();
            let store = SourceStore::new(fixture.path());
            let (_, original) = store.capture(&alias, SourceRole::Project).unwrap();
            fs::remove_file(&alias).unwrap();
            symlink("b", &alias).unwrap();
            let result = if observe_again {
                store.capture(&alias, SourceRole::SharedCss).map(|_| ())
            } else {
                store.validate(1)
            };
            assert!(
                matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
                "an alias redirected to another canonical input must invalidate its already captured binding"
            );
            assert_eq!(original.content().unwrap().as_str(), "c:red");
        }
    }

    #[cfg(unix)]
    #[test]
    fn same_mtime_and_length_edits_change_the_observed_version() {
        use std::os::unix::fs::MetadataExt;
        let fixture = tempdir().unwrap();
        let path = fixture.path().join("input");
        fs::write(&path, "c:red").unwrap();
        let original = fs::metadata(&path).unwrap();
        let store = SourceStore::new(fixture.path());
        let (_, source) = store.capture(&path, SourceRole::Project).unwrap();
        fs::write(&path, "c:tan").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(original.modified().unwrap())
            .unwrap();
        let changed = fs::metadata(&path).unwrap();
        assert_eq!(original.modified().unwrap(), changed.modified().unwrap());
        assert_eq!(original.len(), changed.len());
        assert_ne!(
            (original.ctime(), original.ctime_nsec()),
            (changed.ctime(), changed.ctime_nsec()),
            "real fixture must change ctime"
        );
        assert!(matches!(
            store.capture(&path, SourceRole::SharedCss),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert!(matches!(
            store.validate(1),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert_eq!(source.content().unwrap().as_str(), "c:red");
    }
}
