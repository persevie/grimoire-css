//! Prepare project styles, shared CSS and critical HTML before publishing owned files.

use crate::{
    buffer::add_message,
    core::{
        ConfigFs, ConfigFsCritical, ConfigFsCssCustomProperties, CssOptimizer, GrimoireCssError,
        SourceFile,
        artifact_manifest::ArtifactExclusions,
        file_tracker::OwnershipLock,
        input_paths::{Found, resolve_pattern_excluding},
        output_plan::{OutputOwner, OutputPlan},
        parser::file_index::{ClassPlacement, FileContribution, FileIndex, Scan},
        parser::parser_fs::SourcePath,
        parser::{Parser, ParserFs},
        prepared_artifact::PreparedArtifact,
        settings_identity::SettingsIdentity,
        source_store::{DiscoveryKind, SourceRole, SourceStore},
        spell::Spell,
    },
};
#[cfg(test)]
use std::fs;
use std::{
    collections::{HashMap, HashSet},
    env,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::CssBuilder;
use super::css_builder_base::{PreparedRuleUse, PreparedRules};
use super::generation_cache::{CacheScope, SharedCache};

#[path = "disk_session.rs"]
pub(crate) mod session;

type CriticalCssEntries = Vec<(PathBuf, Arc<str>)>;

type CriticalIndex = HashMap<PathBuf, (Arc<SourceFile>, Arc<FileContribution>)>;

#[derive(Default)]
struct PreparedCritical {
    artifacts: Vec<PreparedArtifact>,
    index: CriticalIndex,
}

struct CriticalInput<'a> {
    entry: &'a ConfigFsCritical,
    paths: Vec<PathBuf>,
}

struct ProjectInput<'a> {
    project: &'a crate::core::ConfigFsProject,
    sources: Vec<ProjectSource>,
}

struct ProjectSource {
    source: Arc<SourceFile>,
    contribution: Arc<FileContribution>,
}

/// One captured project file and its scan, made before the ordered merge adopts it.
struct PreparedFile {
    source: Arc<SourceFile>,
    scan: Scan,
}

/// Captures one project file and scans it unless `index` already holds its captured version.
/// Uses shared references only, so several threads can prepare different files at once.
fn prepare_file(
    store: &SourceStore,
    index: &FileIndex,
    path: &SourcePath,
    recognition: &crate::core::parser::Parser,
    cancel: Option<&crate::core::cancellation::BuildCancellation>,
) -> Result<PreparedFile, GrimoireCssError> {
    let (_, source) = store.capture_project(&path.path, &path.canonical)?;
    let scan = index.scan(&source, recognition, cancel)?;
    Ok(PreparedFile { source, scan })
}

/// The fewest distinct project files that are prepared on several threads. Measured on macOS
/// arm64 (median of 12 interleaved builds of a 30-page site): a minimum of 8 or 16 gave the same
/// time; with 32 the site built on one thread and took 1.3 times as long. From 3 to 6 files
/// the difference stayed within the noise of one series.
/// Below it, a build starts no threads and keeps one project text in memory at a time.
const PARALLEL_FILE_MINIMUM: usize = 8;

/// The fewest outputs of a build (bundles and per-page outputs) that are prepared on several
/// threads. Measured on macOS arm64 (median of 40 interleaved builds of a 7-file project with
/// one output per page): 7 outputs on several threads took 11 % more processor time than on one
/// thread and were not faster.
const PARALLEL_OUTPUT_MINIMUM: usize = 8;

/// The threads that prepare `units` outputs: one below `PARALLEL_OUTPUT_MINIMUM`.
fn output_jobs(units: usize, jobs: usize) -> usize {
    if units < PARALLEL_OUTPUT_MINIMUM {
        1
    } else {
        jobs
    }
}

/// The captured text that a portion prepares ahead of the merge before it stops taking files.
/// Each thread may take one more file after the portion reaches it. Measured on macOS arm64
/// with 4, 8 and 16 MiB (64 KiB pages in one and in several outputs, 1,500 small pages): the
/// median build time of 4 MiB was within 2 % of the fastest value in each case, and it keeps
/// the least text in memory.
const LOOKAHEAD_BYTES: usize = 4 * 1024 * 1024;

/// Files prepared ahead of the merge: one slot per canonical project file, taken by its first
/// path. Another path of the same file (an alias) gets no slot: the merge captures it after the
/// file, as one job does, so two threads never read one file. The merge takes them in project and
/// path order. Files are prepared in portions: when the merge needs a slot that
/// no portion has tried, a portion prepares that slot and the following ones on several threads
/// until their captured text reaches the look-ahead.
struct PreparedFiles<'m> {
    /// The slot of each project path, in project and path order; `None` for an alias.
    order: Vec<Option<usize>>,
    /// The path of each slot. Slots are numbered by the first appearance of their file.
    paths: Vec<&'m SourcePath>,
    slots: Vec<Option<Result<PreparedFile, GrimoireCssError>>>,
    /// The first slot that no portion has tried. Every slot below it is prepared or merged.
    unprepared: usize,
    cursor: usize,
    jobs: usize,
    /// The captured bytes after which a portion takes no further file.
    lookahead: usize,
}

impl<'m> PreparedFiles<'m> {
    /// Numbers the distinct project paths. Returns `None` when preparation stays on the calling
    /// thread: one job or fewer than `PARALLEL_FILE_MINIMUM` distinct files. The merge then
    /// prepares each file just before it merges the file.
    fn new(membership: &'m [Vec<SourcePath>], jobs: usize, lookahead: usize) -> Option<Self> {
        if jobs <= 1 {
            return None;
        }
        let mut slots = HashMap::new();
        let mut paths: Vec<&SourcePath> = Vec::new();
        let order: Vec<Option<usize>> = membership
            .iter()
            .flatten()
            .map(|path| {
                let slot = *slots.entry(path.canonical.as_path()).or_insert_with(|| {
                    paths.push(path);
                    paths.len() - 1
                });
                (paths[slot].path == path.path).then_some(slot)
            })
            .collect();
        if paths.len() < PARALLEL_FILE_MINIMUM {
            return None;
        }
        Some(Self {
            order,
            slots: paths.iter().map(|_| None).collect(),
            paths,
            unprepared: 0,
            cursor: 0,
            jobs,
            lookahead,
        })
    }

    /// Takes the preparation of the next project path, after a portion prepares it if no portion
    /// has tried it. A failed preparation returns its error here, so the build reports the first
    /// failure in project and path order. `None`: the path is an alias; the merge prepares it.
    fn next(
        &mut self,
        store: &SourceStore,
        index: &FileIndex,
        recognition: &crate::core::parser::Parser,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<Option<PreparedFile>, GrimoireCssError> {
        let Some(slot) = self.order[self.cursor] else {
            return Ok(None);
        };
        if slot == self.unprepared {
            self.prepare_portion(store, index, recognition, cancel)?;
        }
        self.slots[slot]
            .take()
            .ok_or_else(|| {
                GrimoireCssError::RuntimeError(
                    "Project file was not prepared before its merge".into(),
                )
            })?
            .map(Some)
    }

    /// Prepares the slots from `unprepared` on, on the calling thread and on extra threads, while
    /// the captured text of this portion stays below the look-ahead and no lower slot failed.
    /// When no thread starts (one slot left, no free permit), it prepares only the first slot,
    /// on the calling thread.
    fn prepare_portion(
        &mut self,
        store: &SourceStore,
        index: &FileIndex,
        recognition: &crate::core::parser::Parser,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
    ) -> Result<(), GrimoireCssError> {
        let start = self.unprepared;
        let lookahead = self.lookahead;
        let ahead = AtomicUsize::new(0);
        let results = crate::core::build_workers::run_ordered(
            &self.paths[start..],
            self.jobs,
            || ahead.load(Ordering::Acquire) < lookahead,
            |path| {
                #[cfg(test)]
                let _thread = tests::PreparingThread::enter(cancel);
                let file = cancel
                    .map_or(Ok(()), |cancel| cancel.check())
                    .and_then(|()| prepare_file(store, index, path, recognition, cancel))?;
                let bytes = file.source.content().map_or(0, |text| text.len());
                ahead.fetch_add(bytes, Ordering::AcqRel);
                Ok(file)
            },
        )?;
        match results {
            Some(results) => {
                // Taken slots are the first ones; a slot above the first failure stays empty.
                let taken = results
                    .iter()
                    .rposition(Option::is_some)
                    .map_or(0, |i| i + 1);
                for (slot, result) in self.slots[start..start + taken].iter_mut().zip(results) {
                    *slot = result;
                }
                self.unprepared = start + taken;
            }
            None => {
                self.slots[start] = Some(prepare_file(
                    store,
                    index,
                    self.paths[start],
                    recognition,
                    cancel,
                ));
                self.unprepared = start + 1;
            }
        }
        Ok(())
    }

    /// Records the merged source of the path that `next` returned. A repeated path then gets
    /// the source that a second capture returns from the store: its project text is released.
    fn merged(&mut self, source: &Arc<SourceFile>, contribution: &Arc<FileContribution>) {
        if let Some(slot) = self.order[self.cursor] {
            self.slots[slot] = Some(Ok(PreparedFile {
                source: source.clone(),
                scan: Scan::Ready(contribution.clone()),
            }));
        }
        self.cursor += 1;
    }

    /// Gives up every file prepared ahead of the merge, after the merge met a slot whose
    /// preparation exhausted the capture budget. Slots below that slot are merged and their texts
    /// are released. Each higher slot's capture is removed from the store and dropped, so its
    /// text no longer holds a capture charge; a failed preparation may hold its text too. The
    /// store and the budget are then as one job leaves them before it prepares the current path.
    fn abandon(mut self, store: &SourceStore) -> Result<(), GrimoireCssError> {
        let current = self.order[self.cursor].expect("an alias is not prepared ahead");
        for (path, slot) in self.paths[current + 1..]
            .iter()
            .zip(self.slots.drain(current + 1..))
        {
            store.forget_project_capture(&path.path)?;
            drop(slot);
        }
        Ok(())
    }
}

/// Returns the prepared file of `path`, the next path of the merge, or prepares it now. Files
/// prepared ahead of the merge keep their texts until the merge reaches them. When that exhausts
/// the capture budget, the build continues from `path` as one job does: it abandons the files
/// prepared ahead and prepares each later file just before it merges the file. Portions do not
/// start again.
fn next_prepared_file(
    prepared: &mut Option<PreparedFiles<'_>>,
    store: &SourceStore,
    index: &FileIndex,
    path: &SourcePath,
    recognition: &crate::core::parser::Parser,
    cancel: Option<&crate::core::cancellation::BuildCancellation>,
) -> Result<PreparedFile, GrimoireCssError> {
    if let Some(files) = prepared.as_mut() {
        match files.next(store, index, recognition, cancel) {
            Err(error) if crate::core::capture_budget::is_exhausted(&error) => {
                if let Some(files) = prepared.take() {
                    files.abandon(store)?;
                }
            }
            Ok(None) => (),
            result => return result.map(|file| file.expect("prepared file")),
        }
    }
    prepare_file(store, index, path, recognition, cancel)
}

/// The look-ahead of this build. A test may set a smaller one for its own thread.
fn lookahead_bytes() -> usize {
    #[cfg(test)]
    if let Some(bytes) = tests::LOOKAHEAD.get() {
        return bytes;
    }
    LOOKAHEAD_BYTES
}

type CapturedInputs = HashMap<PathBuf, Arc<SourceFile>>;

/// 1-based line and column of `token` at byte `offset`; (0, 0) if the token is no longer at its
/// captured offset (the file changed after capture).
fn position(text: &str, offset: usize, token: &str) -> (usize, usize) {
    match text.get(offset..) {
        Some(rest) if rest.starts_with(token) => {
            let before = &text[..offset];
            let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
            (before.matches('\n').count() + 1, column + 1)
        }
        _ => (0, 0),
    }
}

/// One prepared output of a project.
struct PreparedOutput {
    artifact: PreparedArtifact,
    spells: usize,
    spell_warnings: Vec<crate::core::build_summary::SpellWarning>,
    report: crate::core::build_summary::OutputReport,
    pages: Vec<(PathBuf, Vec<Box<str>>, PathBuf)>,
}

/// One project's prepared artifacts and what the build summary needs from them.
#[derive(Default)]
struct ProjectOutcome {
    /// Moved into the build's artifact list; `output_paths` keeps their paths.
    artifacts: Vec<PreparedArtifact>,
    output_paths: Vec<PathBuf>,
    spells: usize,
    spell_warnings: Vec<crate::core::build_summary::SpellWarning>,
    /// What each output contains.
    reports: Vec<crate::core::build_summary::OutputReport>,
    /// Spells that override another spell on the same element.
    overrides: Vec<crate::core::build_summary::SpellOverride>,
    more_overrides: usize,
    /// HTML inputs: path, stylesheet `href`s and the project output they need.
    pages: Vec<(PathBuf, Vec<Box<str>>, PathBuf)>,
}

/// Reset prepended to a shared or critical entry with `"reset": true`: the rules of Preflight of Tailwind CSS
/// 4.3.3 with its default theme values. Authored custom properties and styles follow it and win.
/// Preflight: MIT License, Copyright (c) Tailwind Labs, Inc. https://github.com/tailwindlabs/tailwindcss
const RESET_CSS: &str = include_str!("preflight.css");
// An ambient rejection is provisional. A later explicit occurrence must
// still compile strictly, with its own source span.
type PreparedRuleTable = HashMap<String, Result<Option<PreparedRules>, String>>;

type ProjectSourceKey = (PathBuf, crate::core::source_file::CapturedSourceVersion);
enum RetainedProject {
    Bundle(Vec<ProjectSourceKey>, Vec<PreparedArtifact>),
    Files(HashMap<ProjectSourceKey, PreparedArtifact>),
}

/// One attempt's complete manifest. Config owns the raw ordered patterns/settings;
/// SourceStore owns canonical source records, logical bindings and init queries.
struct BuildManifest<'config, 'attempt> {
    config: &'config ConfigFs,
    store: &'attempt SourceStore,
    projects: &'attempt [Vec<SourcePath>],
    stable_membership: bool,
    critical: Vec<CriticalInput<'config>>,
    settings: SettingsIdentity,
    outputs: OutputPlan,
    lock: Option<&'attempt OwnershipLock>,
    raw_inputs: &'attempt CapturedInputs,
    /// The threads of the second discovery and of the final check: the build's file jobs, one in
    /// a session.
    jobs: usize,
}

impl BuildManifest<'_, '_> {
    fn validate(
        &self,
        builder: &CssBuilderFs<'_>,
        stage_dirs: &[PathBuf],
    ) -> Result<(), GrimoireCssError> {
        let changed = || GrimoireCssError::SourceChanged {
            path: builder.current_dir.to_owned(),
        };
        let discovery_error = |error| match error {
            GrimoireCssError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => changed(),
            GrimoireCssError::InvalidPath(_) | GrimoireCssError::OutputConflict { .. } => changed(),
            error => error,
        };
        let mut exclusions = builder.artifact_exclusions().map_err(discovery_error)?;
        exclusions.include_stages(stage_dirs);
        if let Some(lock) = self.lock {
            exclusions.include_outputs(lock.paths());
        }
        if !self.stable_membership {
            let membership = builder
                .discover_projects_with_exclusions(self.store, &exclusions, self.jobs)
                .and_then(|membership| {
                    // Critical discovery keeps the declared view. Only project
                    // filtering adds the membership-derived multiple outputs.
                    let mut project_exclusions = exclusions.clone();
                    builder.include_project_outputs(&mut project_exclusions, &membership, None)?;
                    builder.filter_artifacts(membership, &project_exclusions)
                });
            let membership = membership.map_err(discovery_error)?;
            if membership.as_slice() != self.projects {
                return Err(changed());
            }
        }
        let critical = builder
            .resolve_critical_targets_with_exclusions(self.store, &exclusions)
            .map_err(discovery_error)?;
        if !critical
            .iter()
            .map(|input| &input.paths)
            .eq(self.critical.iter().map(|input| &input.paths))
        {
            return Err(changed());
        }
        if self.settings
            != SettingsIdentity::capture(
                self.config,
                builder.css_builder.optimizer_settings_identity(),
            )
        {
            return Err(changed());
        }
        for style in self
            .config
            .shared
            .iter()
            .flatten()
            .filter(|entry| !entry.output_path.is_empty())
            .flat_map(|entry| entry.styles.iter().flatten())
            .chain(
                self.critical
                    .iter()
                    .filter(|input| !input.paths.is_empty())
                    .flat_map(|input| input.entry.styles.iter().flatten()),
            )
        {
            let path = builder.current_dir.join(style);
            if path.is_file() != self.raw_inputs.contains_key(&path) {
                return Err(GrimoireCssError::SourceChanged { path });
            }
        }
        self.store.validate(self.jobs)?;
        self.outputs.validate()
    }
}

/// Manages the process of compiling and building CSS files with filesystem persistence.
pub struct CssBuilderFs<'a> {
    css_builder: CssBuilder<'a>,
    config: &'a ConfigFs,
    current_dir: &'a Path,
    recovery: Option<Arc<crate::core::PublicationRecovery>>,
    critical_index: CriticalIndex,
    membership: Option<Vec<Vec<SourcePath>>>,
    project_cache: Vec<Option<RetainedProject>>,
    previous_publication: Option<crate::core::publisher::SessionPublication<'a>>,
    /// Summary of the last one-shot build (empty for retained sessions).
    summary: crate::core::build_summary::BuildSummary,
    stylesheet_root_advice: Option<String>,
    /// Stop before publication (`build --dry-run`).
    dry_run: bool,
}

/// Owns immutable settings and retained state without borrowing its own fields.
pub(crate) struct FsBuildContext {
    config: ConfigFs,
    cache: CacheScope,
    recovery: Option<Arc<crate::core::PublicationRecovery>>,
    critical_index: CriticalIndex,
    index: FileIndex,
    membership: Option<Vec<Vec<SourcePath>>>,
    project_cache: Vec<Option<RetainedProject>>,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Tests build directly from a supplied source store"
    )
)]
impl FsBuildContext {
    pub(crate) fn new(config: ConfigFs, cache: Option<SharedCache>) -> Self {
        Self {
            config,
            cache: CacheScope::new(cache),
            recovery: None,
            critical_index: HashMap::new(),
            index: FileIndex::new(),
            membership: None,
            project_cache: Vec::new(),
        }
    }

    fn with_retained_index(mut self, previous: &Self) -> Self {
        self.index = previous.index.fork();
        self
    }

    pub(crate) fn build_with_store<O: CssOptimizer>(
        &mut self,
        root: &Path,
        optimizer: &O,
        store: &SourceStore,
    ) -> Result<(), GrimoireCssError> {
        self.build_with_store_cancellable(
            root,
            optimizer,
            store,
            &crate::core::cancellation::BuildCancellation::default(),
        )
    }

    pub(crate) fn build_with_store_cancellable<O: CssOptimizer>(
        &mut self,
        root: &Path,
        optimizer: &O,
        store: &SourceStore,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<(), GrimoireCssError> {
        self.build_report_with_store(root, optimizer, store, cancel)
            .map(|_| ())
    }

    fn build_report_with_store<O: CssOptimizer>(
        &mut self,
        root: &Path,
        optimizer: &O,
        store: &SourceStore,
        cancel: &crate::core::cancellation::BuildCancellation,
    ) -> Result<crate::core::publisher::PublicationReport, GrimoireCssError> {
        self.build_report_using_worker(root, optimizer, store, cancel, None, None)
            .map(|(report, _)| report)
    }
    fn build_report_using_worker<O: CssOptimizer>(
        &mut self,
        root: &Path,
        optimizer: &O,
        store: &SourceStore,
        cancel: &crate::core::cancellation::BuildCancellation,
        worker: Option<&crate::core::build_workers::WorkerPermit>,
        previous: Option<crate::core::publisher::SessionPublication<'_>>,
    ) -> Result<
        (
            crate::core::publisher::PublicationReport,
            crate::core::build_summary::BuildSummary,
        ),
        GrimoireCssError,
    > {
        let mut report = crate::core::publisher::PublicationReport::default();
        cancel.check()?;
        let mut builder = CssBuilderFs::new(&self.config, root, optimizer)?;
        builder.previous_publication = previous;
        std::mem::swap(&mut builder.recovery, &mut self.recovery);
        std::mem::swap(&mut builder.critical_index, &mut self.critical_index);
        std::mem::swap(&mut builder.membership, &mut self.membership);
        std::mem::swap(&mut builder.project_cache, &mut self.project_cache);
        let result = builder.build_with_store_mode::<true>(
            store,
            Some(&self.cache),
            Some(&mut self.index),
            Some(cancel),
            Some(&mut report),
            worker,
        );
        // Preserve committed state and recovery even when this attempt failed.
        std::mem::swap(&mut builder.recovery, &mut self.recovery);
        std::mem::swap(&mut builder.critical_index, &mut self.critical_index);
        std::mem::swap(&mut builder.membership, &mut self.membership);
        std::mem::swap(&mut builder.project_cache, &mut self.project_cache);
        if result.is_ok() {
            for cached in self.project_cache.iter_mut().flatten() {
                let mut accept = |output: &mut PreparedArtifact| {
                    if let Ok(index) = report
                        .artifacts
                        .binary_search_by(|entry| entry.path.cmp(&output.path))
                    {
                        output.accepted = Some(report.artifacts[index].identity.clone());
                    }
                };
                match cached {
                    RetainedProject::Bundle(_, outputs) => outputs.iter_mut().for_each(&mut accept),
                    RetainedProject::Files(files) => files.values_mut().for_each(&mut accept),
                }
            }
        }
        result.map(|_| (report, builder.take_summary()))
    }

    fn adopt_published_inputs(
        &mut self,
        store: &SourceStore,
        report: &crate::core::publisher::PublicationReport,
    ) -> bool {
        let mut complete = store.adopt_prepared(
            self.critical_index
                .iter()
                .map(|(path, (source, contribution))| {
                    (path.as_path(), source.clone(), contribution.content_hash)
                }),
            |path| report.version(path),
        );
        for (source, contribution) in self.critical_index.values() {
            complete &= self.index.adopt_prepared(source, contribution.clone());
        }
        complete
    }
}

impl<'a> CssBuilderFs<'a> {
    pub fn new<O: CssOptimizer>(
        config: &'a ConfigFs,
        current_dir: &'a Path,
        optimizer: &'a O,
    ) -> Result<Self, GrimoireCssError> {
        crate::core::spell::check_scroll_definitions(&config.scrolls)?;
        let css_builder = CssBuilder::new(optimizer, &config.variables, &config.custom_animations)?
            .with_names(&config.names)?
            .with_tokens(&config.tokens)?
            .with_css_tokens(&config.css_tokens)?;

        Ok(Self {
            css_builder,
            config,
            current_dir,
            recovery: None,
            critical_index: HashMap::new(),
            membership: None,
            project_cache: Vec::new(),
            previous_publication: None,
            summary: Default::default(),
            stylesheet_root_advice: None,
            dry_run: false,
        })
    }

    /// A dry run performs every step before publication and changes no file.
    pub(crate) fn set_dry_run(&mut self, dry_run: bool) {
        self.dry_run = dry_run;
    }

    /// Executes the build process, compiling CSS based on the provided configuration.
    ///
    /// Processes each project, compiles shared and critical CSS, and writes the output files.
    ///
    /// # Errors
    ///
    /// Returns a `GrimoireCssError` if any step in the build process fails.
    #[cfg(test)]
    pub fn build(&mut self) -> Result<(), GrimoireCssError> {
        self.build_with_store(&SourceStore::new(self.current_dir))
    }

    pub(crate) fn build_with_store(&mut self, store: &SourceStore) -> Result<(), GrimoireCssError> {
        self.build_with_store_mode::<false>(store, None, None, None, None, None)
    }

    fn build_with_store_mode<const CACHED: bool>(
        &mut self,
        store: &SourceStore,
        cache: Option<&CacheScope>,
        mut index: Option<&mut FileIndex>,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
        report: Option<&mut crate::core::publisher::PublicationReport>,
        worker: Option<&crate::core::build_workers::WorkerPermit>,
    ) -> Result<(), GrimoireCssError> {
        self.stylesheet_root_advice = None;
        let check_cancel = || {
            if CACHED {
                cancel.expect("retained build control").check()
            } else {
                Ok(())
            }
        };
        check_cancel()?;
        if let Some(recovery) = &self.recovery
            && recovery.is_pending()
        {
            return Err(GrimoireCssError::PublicationRecoveryRequired {
                recovery: recovery.clone(),
            });
        }
        self.recovery = None;
        let _owned_worker = if worker.is_none() {
            Some(crate::core::build_workers::WorkerPermit::acquire(cancel)?)
        } else {
            None
        };
        self.css_builder.begin_build()?;
        // Discovery errors must precede project/shared artifact writes. Membership
        // belongs to this build, so a reused builder sees newly matched targets.
        let settings =
            SettingsIdentity::capture(self.config, self.css_builder.optimizer_settings_identity());
        let lock = self
            .config
            .lock
            .unwrap_or(false)
            .then(|| {
                if let Some(previous) = self.previous_publication.and_then(|s| s.previous) {
                    let accepted_lock =
                        previous.version(&self.current_dir.join("grimoire/grimoire.lock.json"));
                    let mut outputs = previous.artifacts.iter().peekable();
                    OwnershipLock::load_known(self.current_dir, accepted_lock, |path| {
                        while outputs.peek().is_some_and(|old| old.path.as_path() < path) {
                            outputs.next();
                        }
                        outputs
                            .peek()
                            .filter(|old| old.path == path)
                            .and_then(|old| old.version)
                    })
                } else {
                    OwnershipLock::load(self.current_dir)
                }
            })
            .transpose()?;

        let mut exclusions = self.artifact_exclusions()?;
        if let Some(lock) = &lock {
            exclusions.include_outputs(lock.paths());
        }
        let critical_inputs = self.resolve_critical_targets_with_exclusions(store, &exclusions)?;
        // Unset `GRIMOIRE_CSS_JOBS` lets file and output preparation use the pool. A retained
        // session prepares its outputs on one worker.
        let limit = crate::core::build_workers::WorkerPermit::limit();
        let file_jobs = Self::jobs_from_env()?.unwrap_or(limit).min(limit);
        let jobs = if CACHED { 1 } else { file_jobs };
        let stable_membership = CACHED && store.membership_unchanged() && self.membership.is_some();
        let membership = if stable_membership {
            self.membership
                .as_ref()
                .expect("accepted membership")
                .clone()
        } else {
            self.discover_projects_with_exclusions(store, &exclusions, jobs)?
        };
        self.include_project_outputs(&mut exclusions, &membership, lock.as_ref())?;
        let membership = if stable_membership {
            membership
        } else {
            self.filter_artifacts(membership, &exclusions)?
        };
        #[cfg(test)]
        crate::core::race_points::reached(
            crate::core::race_points::Stage::Discovered,
            self.current_dir,
        );
        let (raw_inputs, html_inputs) =
            self.capture_dependencies_filtered(store, &critical_inputs, Some(&exclusions))?;
        let (projects, prepared_rules) = self.capture_membership::<CACHED>(
            store,
            &membership,
            cache,
            index.as_deref_mut(),
            cancel,
            file_jobs,
        )?;
        store.release_parsed_text()?;
        let outputs = self.plan_outputs(&projects, &critical_inputs, store, lock.as_ref())?;
        let mut manifest = BuildManifest {
            config: self.config,
            store,
            projects: &membership,
            stable_membership,
            critical: critical_inputs,
            settings,
            outputs,
            lock: lock.as_ref(),
            raw_inputs: &raw_inputs,
            jobs,
        };

        let mut prepared = Vec::new();
        if CACHED {
            let mut cache = std::mem::take(&mut self.project_cache);
            cache.resize_with(projects.len(), || None);
            // Sessions: warnings of the projects (or files) this build prepares again.
            let mut summary = crate::core::build_summary::BuildSummary::default();
            let result = (|| {
                for (rank, project) in projects.iter().enumerate() {
                    check_cancel()?;
                    prepared.extend(self.prepare_retained_project(
                        project,
                        &prepared_rules,
                        &mut cache[rank],
                        &mut summary,
                    )?);
                    check_cancel()?;
                }
                Ok::<_, GrimoireCssError>(())
            })();
            self.project_cache = cache;
            result?;
            self.summary = summary;
        } else {
            let outcomes = self.prepare_projects(&projects, &prepared_rules, jobs)?;
            let outcomes: Vec<_> = projects
                .iter()
                .zip(outcomes)
                .map(|(project, mut outcome)| {
                    prepared.append(&mut outcome.artifacts);
                    (project, outcome)
                })
                .collect();
            let mut summary = crate::core::build_summary::BuildSummary::default();
            let shared_outputs: Vec<PathBuf> = self
                .config
                .shared
                .iter()
                .flatten()
                .filter(|shared| !shared.output_path.is_empty())
                .map(|shared| self.current_dir.join(&shared.output_path))
                .collect();
            for (project, outcome) in outcomes {
                summary.outputs.extend(outcome.output_paths);
                summary.spell_uses += outcome.spells;
                if outcome.spells == 0 && !project.sources.is_empty() {
                    summary
                        .projects_without_spells
                        .push((project.project.project_name.clone(), project.sources.len()));
                } else if project.sources.is_empty()
                    && project.project.single_output_file_name.is_some()
                {
                    // The empty output file needs its cause.
                    summary
                        .projects_without_inputs
                        .push(project.project.project_name.clone());
                }
                summary.spell_warnings.extend(outcome.spell_warnings);
                summary.output_reports.extend(outcome.reports);
                summary.overrides.extend(outcome.overrides);
                summary.more_overrides += outcome.more_overrides;
                for (page, hrefs, own) in outcome.pages {
                    summary.pages_checked += 1;
                    for output in std::iter::once(&own).chain(&shared_outputs) {
                        let matched = crate::core::build_summary::matched_stylesheet_href(
                            &page,
                            &hrefs,
                            output,
                            self.current_dir,
                        );
                        if let Some(href) = matched {
                            if self.stylesheet_root_advice.is_none() && href.starts_with('/') {
                                self.stylesheet_root_advice =
                                    crate::core::build_summary::stylesheet_root_advice(
                                        &page,
                                        output,
                                        self.current_dir,
                                    );
                            }
                        } else {
                            summary
                                .unlinked_pages
                                .push(crate::core::build_summary::UnlinkedPage {
                                    page: page.clone(),
                                    output: output.clone(),
                                });
                        }
                    }
                }
            }
            summary.dry_run = self.dry_run;
            self.summary = summary;
        }
        drop(prepared_rules);
        check_cancel()?;
        for (path, css) in self.compile_shared_css(&raw_inputs)?.into_iter().flatten() {
            prepared.push(PreparedArtifact::generated(path, css)?);
        }
        let compiled_paths: HashSet<_> = if CACHED || lock.is_some() {
            prepared
                .iter()
                .map(|artifact| artifact.path.clone())
                .collect()
        } else {
            HashSet::new()
        };
        let compiled_paths = manifest.outputs.canonical_subset(&compiled_paths);
        let critical_css = self.compile_critical_css(&manifest.critical, &raw_inputs)?;
        check_cancel()?;
        let mut critical =
            self.prepare_critical_html_mode::<CACHED>(&critical_css, &html_inputs, cancel, index)?;
        check_cancel()?;
        prepared.append(&mut critical.artifacts);
        if let Some(lock) = &lock {
            // canonical_subset already supplied canonical keys from the fresh plan.
            for path in lock.paths().filter(|path| !compiled_paths.contains(*path)) {
                manifest.outputs.claim_stale(path, store)?;
            }
        }
        if let Some(previous) = self
            .previous_publication
            .and_then(|session| session.previous)
        {
            for old in previous
                .artifacts
                .iter()
                .filter(|old| old.owned_css && !compiled_paths.contains(&old.path))
            {
                let (canonical, metadata) = crate::core::output_plan::OutputLocations::default()
                    .identity(&old.path)
                    .map_err(|_| GrimoireCssError::ArtifactModified {
                        path: old.path.clone(),
                    })?;
                if canonical != old.path
                    || metadata
                        .as_ref()
                        .map(crate::core::filesystem::InputVersion::of)
                        .transpose()?
                        != old.version
                    || old.version.is_none()
                {
                    return Err(GrimoireCssError::ArtifactModified {
                        path: old.path.clone(),
                    });
                }
                manifest.outputs.claim_stale(&old.path, store)?;
            }
        }
        let validate = |stage_dirs: &[PathBuf]| {
            #[cfg(test)]
            crate::core::race_points::reached(
                crate::core::race_points::Stage::Validation,
                self.current_dir,
            );
            check_cancel()?;
            manifest.validate(self, stage_dirs)?;
            #[cfg(test)]
            crate::core::publisher::session_validation_finished();
            check_cancel()
        };
        if self.dry_run {
            // The same manifest validation as before a publication; then stop without one.
            return validate(&[]);
        }
        let publication = if CACHED {
            crate::core::publisher::publish_session(
                prepared,
                manifest.outputs.targets(),
                &html_inputs,
                lock.as_ref(),
                &compiled_paths,
                validate,
                self.previous_publication,
            )
            .map(|value| *report.expect("retained report") = value)
        } else if let Some(lock) = &lock {
            crate::core::publisher::publish_locked(
                prepared,
                manifest.outputs.targets(),
                &html_inputs,
                lock,
                &compiled_paths,
                validate,
            )
            .map(drop)
        } else {
            crate::core::publisher::publish(
                prepared,
                manifest.outputs.targets(),
                &html_inputs,
                validate,
            )
        };
        drop(manifest);
        self.finish_publication(publication)?;
        std::mem::swap(&mut self.critical_index, &mut critical.index);
        if CACHED {
            self.membership = Some(membership);
        }

        Ok(())
    }

    fn finish_publication(
        &mut self,
        result: Result<(), GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        if let Err(GrimoireCssError::PublicationRecoveryRequired { recovery }) = &result {
            self.recovery = Some(recovery.clone());
        }
        result
    }

    #[cfg(test)]
    fn capture_projects(
        &self,
        store: &SourceStore,
    ) -> Result<Vec<ProjectInput<'a>>, GrimoireCssError> {
        let membership = self.discover_projects(store)?;
        let mut exclusions = self.artifact_exclusions()?;
        self.include_project_outputs(&mut exclusions, &membership, None)?;
        self.capture_membership::<false>(
            store,
            &self.filter_artifacts(membership, &exclusions)?,
            None,
            None,
            None,
            1,
        )
        .map(|(projects, _)| projects)
    }

    #[cfg(test)]
    fn discover_projects(
        &self,
        store: &SourceStore,
    ) -> Result<Vec<Vec<SourcePath>>, GrimoireCssError> {
        self.discover_projects_with_exclusions(store, &self.artifact_exclusions()?, 1)
    }

    /// The membership of every project. Each pattern walk may list directories ahead of itself
    /// on up to `jobs` threads.
    fn discover_projects_with_exclusions(
        &self,
        store: &SourceStore,
        exclusions: &ArtifactExclusions,
        jobs: usize,
    ) -> Result<Vec<Vec<SourcePath>>, GrimoireCssError> {
        let parser = ParserFs::new(self.current_dir);
        self.config
            .projects
            .iter()
            .map(|project| {
                parser.discover_sources(
                    &project.input_paths,
                    store,
                    exclusions,
                    project.exclude_implicit_inputs,
                    jobs,
                )
            })
            .collect()
    }

    fn artifact_exclusions(&self) -> Result<ArtifactExclusions, GrimoireCssError> {
        let mut artifacts = ArtifactExclusions::new();
        for project in &self.config.projects {
            if let Some(name) = &project.single_output_file_name {
                artifacts.output(&self.project_output_directory(project).join(name))?;
            }
        }
        for shared in self.config.shared.iter().flatten() {
            if !shared.output_path.is_empty() {
                artifacts.output(&self.current_dir.join(&shared.output_path))?;
            }
        }
        if let Some(previous) = self
            .previous_publication
            .and_then(|session| session.previous)
        {
            artifacts.include_outputs(
                previous
                    .artifacts
                    .iter()
                    .filter(|old| old.owned_css)
                    .map(|old| &old.path),
            );
        }
        artifacts.lock_slot(
            &self.current_dir.join("grimoire/grimoire.lock.json"),
            self.config.lock.unwrap_or(false),
        )?;
        Ok(artifacts)
    }

    fn include_project_outputs(
        &self,
        artifacts: &mut ArtifactExclusions,
        membership: &[Vec<SourcePath>],
        lock: Option<&OwnershipLock>,
    ) -> Result<(), GrimoireCssError> {
        for (rank, project) in self.config.projects.iter().enumerate() {
            if project.single_output_file_name.is_some() {
                continue;
            }
            let directory = self.project_output_directory(project);
            let mut reservation =
                crate::core::metadata_budget::PROCESS_METADATA_BUDGET.reservation();
            let accepted: HashMap<_, _> =
                match self.project_cache.get(rank).and_then(Option::as_ref) {
                    Some(RetainedProject::Files(files)) => {
                        reservation.grow(
                            files
                                .len()
                                .checked_mul(std::mem::size_of::<(
                                    &Path,
                                    &crate::core::prepared_artifact::OutputIdentity,
                                )>())
                                .ok_or_else(|| reservation.overflow())?,
                        )?;
                        files
                            .values()
                            .filter_map(|output| {
                                output
                                    .accepted
                                    .as_deref()
                                    .map(|identity| (output.path.as_path(), identity))
                            })
                            .collect()
                    }
                    _ => HashMap::new(),
                };
            for source in membership.get(rank).into_iter().flatten() {
                let output = source.path.with_extension("css");
                let name = output
                    .file_name()
                    .ok_or_else(|| GrimoireCssError::InvalidPath(output.display().to_string()))?;
                let path = directory.join(name);
                match accepted.get(path.as_path()) {
                    Some(identity)
                        if lock
                            .and_then(|lock| lock.observed(&path, identity))
                            .is_some() =>
                    {
                        artifacts.include_outputs(std::iter::once(&identity.path));
                    }
                    Some(identity) => artifacts.output_known(&path, identity)?,
                    None => artifacts.output(&path)?,
                }
            }
        }
        Ok(())
    }

    fn filter_artifacts(
        &self,
        membership: Vec<Vec<SourcePath>>,
        artifacts: &ArtifactExclusions,
    ) -> Result<Vec<Vec<SourcePath>>, GrimoireCssError> {
        let mut retained = Vec::new();
        let mut canonical_files = HashSet::new();
        for sources in membership {
            let mut inputs = Vec::new();
            for source in sources {
                if artifacts.contains(&source.path, &source.canonical)? {
                    if source.literal {
                        return Err(GrimoireCssError::OutputConflict {
                            path: source.path,
                            owners: None,
                        });
                    }
                    continue;
                }
                if source.missing {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("Required input does not exist: {}", source.path.display()),
                    )
                    .into());
                }
                if !canonical_files.contains(&source.canonical) {
                    if canonical_files.len() == 10_000 {
                        return Err(crate::core::input_limits::exceeded(
                            "snapshot files",
                            10_000,
                            (0, 0),
                        ));
                    }
                    canonical_files.insert(source.canonical.clone());
                }
                inputs.push(source);
            }
            retained.push(inputs);
        }
        Ok(retained)
    }

    fn capture_membership<const CACHED: bool>(
        &self,
        store: &SourceStore,
        membership: &[Vec<SourcePath>],
        cache: Option<&CacheScope>,
        retained_index: Option<&mut FileIndex>,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
        file_jobs: usize,
    ) -> Result<(Vec<ProjectInput<'a>>, PreparedRuleTable), GrimoireCssError> {
        let recognition = crate::core::parser::Parser::new().with_scrolls(&self.config.scrolls);
        let mut local_index = FileIndex::new();
        let index = if CACHED {
            retained_index.expect("retained file index")
        } else {
            &mut local_index
        };
        index.use_registry(&recognition);
        let scan_cancel = if CACHED {
            Some(cancel.expect("retained build control"))
        } else {
            None
        };
        let mut prepared = PreparedFiles::new(membership, file_jobs, lookahead_bytes());
        let mut prepared_rules = PreparedRuleTable::new();
        let projects = self
            .config
            .projects
            .iter()
            .zip(membership)
            .map(|(project, paths)| {
                let mut sources = Vec::new();
                for path in paths {
                    if let Some(cancel) = scan_cancel {
                        cancel.check()?;
                    }
                    let PreparedFile { source, scan } = next_prepared_file(
                        &mut prepared,
                        store,
                        index,
                        path,
                        &recognition,
                        scan_cancel,
                    )?;
                    let contribution = index.admit(&source, scan, &recognition, scan_cancel)?;
                    let mut new_classes = Vec::new();
                    for occurrence in contribution.unique_occurrences() {
                        let raw = occurrence.token.as_ref();
                        let ambient = occurrence.priority == 2;
                        match prepared_rules.get(raw) {
                            Some(Ok(_)) => continue,
                            Some(Err(_)) if ambient => continue,
                            _ => {}
                        }
                        if ambient
                            && let Some(message) = self.css_builder.ambient_problem(
                                raw,
                                occurrence.span,
                                &self.config.shared_spells,
                                &self.config.scrolls,
                                &source,
                            )?
                        {
                            prepared_rules.insert(raw.to_owned(), Err(message));
                            continue;
                        }
                        prepared_rules.insert(raw.to_owned(), Ok(None));
                        new_classes.push((raw.to_owned(), occurrence.span));
                    }
                    if !new_classes.is_empty()
                        && CACHED
                        && let Some(cache) = cache
                        && cache.enabled()
                    {
                        let batch = self.css_builder.prepare_cached_classes(
                            cache,
                            new_classes,
                            &self.config.shared_spells,
                            &self.config.scrolls,
                            Some(source.clone()),
                            true,
                        )?;
                        for token in batch.tokens {
                            prepared_rules.insert(token.token, Ok(token.rules));
                        }
                    } else if !new_classes.is_empty() {
                        let spells = self.css_builder.expand_classes(
                            new_classes,
                            &self.config.shared_spells,
                            &self.config.scrolls,
                            Some(source.clone()),
                        )?;
                        let rules = self.css_builder.prepare_rules(&spells)?;
                        for (spell, rules) in spells.into_iter().zip(rules) {
                            let entry =
                                prepared_rules.get_mut(&spell.raw_spell).ok_or_else(|| {
                                    GrimoireCssError::RuntimeError(
                                        "Prepared spell changed its captured raw token".into(),
                                    )
                                })?;
                            *entry = Ok(Some(rules));
                        }
                    }
                    let source = if CACHED && source.content().is_none() {
                        source
                    } else {
                        store.release_project_text(&source, contribution.content_hash)?;
                        Arc::new(source.without_text())
                    };
                    if let Some(prepared) = prepared.as_mut() {
                        prepared.merged(&source, &contribution);
                    }
                    sources.push(ProjectSource {
                        source,
                        contribution,
                    });
                }
                Ok(ProjectInput { project, sources })
            })
            .collect::<Result<Vec<_>, GrimoireCssError>>()?;
        Ok((projects, prepared_rules))
    }

    fn plan_outputs(
        &self,
        projects: &[ProjectInput<'_>],
        critical: &[CriticalInput<'_>],
        store: &SourceStore,
        lock: Option<&OwnershipLock>,
    ) -> Result<OutputPlan, GrimoireCssError> {
        store.with_input_aliases(|inputs| {
            let mut plan = OutputPlan::new();
            let mut claim =
                |path: &Path,
                 owner,
                 known: Option<&crate::core::prepared_artifact::OutputIdentity>| {
                    let observed = known
                        .and_then(|identity| lock.and_then(|lock| lock.observed(path, identity)));
                    match observed {
                        Some(metadata) => {
                            plan.claim_observed(path, owner, inputs, known, Some(metadata))
                        }
                        None => plan.claim_with_inputs(path, owner, inputs, known),
                    }
                };
            for (rank, input) in projects.iter().enumerate() {
                let directory = self.project_output_directory(input.project);
                if let Some(name) = &input.project.single_output_file_name {
                    claim(
                        &directory.join(name),
                        OutputOwner::Bundle(rank),
                        match self.project_cache.get(rank).and_then(Option::as_ref) {
                            Some(RetainedProject::Bundle(_, outputs)) => outputs
                                .first()
                                .and_then(|output| output.accepted.as_deref()),
                            _ => None,
                        },
                    )?;
                } else {
                    for input_source in &input.sources {
                        let contribution = &input_source.contribution;
                        let source = input_source.source.path().expect("disk index path");
                        let output = source.with_extension("css");
                        let name = output.file_name().ok_or_else(|| {
                            GrimoireCssError::InvalidPath(output.display().to_string())
                        })?;
                        claim(
                            &directory.join(name),
                            OutputOwner::Source(rank, source.to_owned(), contribution.content_hash),
                            match self.project_cache.get(rank).and_then(Option::as_ref) {
                                Some(RetainedProject::Files(files)) => files
                                    .get(&(
                                        source.to_owned(),
                                        input_source
                                            .source
                                            .captured_version()
                                            .expect("disk version")
                                            .clone(),
                                    ))
                                    .and_then(|output| output.accepted.as_deref()),
                                _ => None,
                            },
                        )?;
                    }
                }
            }
            for (rank, entry) in self.config.shared.iter().flatten().enumerate() {
                if !entry.output_path.is_empty() {
                    claim(
                        &self.current_dir.join(&entry.output_path),
                        OutputOwner::Shared(rank),
                        None,
                    )?;
                }
            }
            for (rank, input) in critical.iter().enumerate() {
                for path in &input.paths {
                    claim(path, OutputOwner::Critical(rank), None)?;
                }
            }
            if self.config.lock.unwrap_or(false) {
                claim(
                    &self.current_dir.join("grimoire/grimoire.lock.json"),
                    OutputOwner::Lock,
                    None,
                )?;
            }
            Ok(plan)
        })
    }

    fn project_output_directory(&self, project: &crate::core::ConfigFsProject) -> PathBuf {
        self.current_dir.join(
            project
                .output_dir_path
                .as_deref()
                .unwrap_or("grimoire/dist"),
        )
    }

    #[cfg(test)]
    fn capture_dependencies(
        &self,
        store: &SourceStore,
        critical: &[CriticalInput<'_>],
    ) -> Result<(CapturedInputs, CapturedInputs), GrimoireCssError> {
        self.capture_dependencies_filtered(store, critical, None)
    }

    fn capture_dependencies_filtered(
        &self,
        store: &SourceStore,
        critical: &[CriticalInput<'_>],
        exclusions: Option<&ArtifactExclusions>,
    ) -> Result<(CapturedInputs, CapturedInputs), GrimoireCssError> {
        let mut raw = HashMap::new();
        let mut html = HashMap::new();
        for entry in self.config.shared.iter().flatten() {
            if !entry.output_path.is_empty() {
                self.capture_styles(
                    store,
                    entry.styles.as_deref(),
                    SourceRole::SharedCss,
                    exclusions,
                    &mut raw,
                )?;
            }
        }
        for input in critical {
            if input.paths.is_empty() {
                continue;
            }
            self.capture_styles(
                store,
                input.entry.styles.as_deref(),
                SourceRole::CriticalCss,
                exclusions,
                &mut raw,
            )?;
            for path in &input.paths {
                let (_, source) = store.capture(path, SourceRole::CriticalHtml)?;
                html.insert(path.clone(), source);
            }
        }
        Ok((raw, html))
    }

    fn capture_styles(
        &self,
        store: &SourceStore,
        styles: Option<&[String]>,
        role: SourceRole,
        exclusions: Option<&ArtifactExclusions>,
        inputs: &mut CapturedInputs,
    ) -> Result<(), GrimoireCssError> {
        for style in styles.into_iter().flatten() {
            let path = self.current_dir.join(style);
            // Existing file precedence; known spells never become prospective paths.
            let raw = path.is_file()
                || Spell::new_with_names(
                    style,
                    &self.config.shared_spells,
                    &self.config.scrolls,
                    &self.config.names,
                    (0, 0),
                    None,
                )?
                .is_none();
            if raw {
                if let Some(exclusions) = exclusions {
                    let canonical =
                        crate::core::output_plan::location(&std::path::absolute(&path)?)?;
                    if exclusions.contains(&path, &canonical)? {
                        return Err(GrimoireCssError::OutputConflict { path, owners: None });
                    }
                }
                let (_, source) = store.capture(&path, role)?;
                inputs.insert(path, source);
            }
        }
        Ok(())
    }

    /// Prepare shared stylesheets from the captured inputs.
    fn compile_shared_css(
        &self,
        inputs: &CapturedInputs,
    ) -> Result<Option<Vec<(PathBuf, String)>>, GrimoireCssError> {
        self.config.shared.as_ref().map_or(Ok(None), |shared| {
            let mut compiled_shared_css = Vec::new();

            for shared_item in shared {
                if shared_item.output_path.is_empty() {
                    add_message("Output path is empty. Skipping.".to_string());
                    continue;
                }

                let mut composed_css = String::new();
                if shared_item.reset {
                    composed_css.push_str(RESET_CSS);
                }

                if let Some(custom_properties_css) =
                    Self::compose_custom_css_properties(&shared_item.css_custom_properties)
                {
                    composed_css.push_str(&custom_properties_css);
                }

                if let Some(shared_styles) = &shared_item.styles {
                    let extra_css = self.compose_extra_css(shared_styles, inputs)?;
                    composed_css.push_str(&extra_css);
                }

                if !composed_css.is_empty() {
                    compiled_shared_css.push((
                        self.current_dir.join(&shared_item.output_path),
                        self.css_builder.optimize_css(&composed_css)?,
                    ));
                }
            }

            Ok(Some(compiled_shared_css))
        })
    }

    /// Resolve one build's critical membership before any artifact writes.
    #[cfg(test)]
    fn resolve_critical_targets(
        &self,
        store: &SourceStore,
    ) -> Result<Vec<CriticalInput<'a>>, GrimoireCssError> {
        self.resolve_critical_targets_with_exclusions(store, &self.artifact_exclusions()?)
    }

    fn resolve_critical_targets_with_exclusions(
        &self,
        store: &SourceStore,
        exclusions: &ArtifactExclusions,
    ) -> Result<Vec<CriticalInput<'a>>, GrimoireCssError> {
        let mut inputs = Vec::new();
        for entry in self.config.critical.iter().flatten() {
            let mut paths = Vec::new();
            let mut canonical = HashSet::new();
            for pattern in &entry.file_to_inline_paths {
                let (resolved_paths, mut metadata) = resolve_pattern_excluding(
                    self.current_dir,
                    store,
                    pattern,
                    exclusions,
                    false,
                    1,
                )?;
                for found in resolved_paths {
                    let path = &found.path;
                    let (key, regular_file) = match (metadata.take(), found.found) {
                        (Some(metadata), _) => (
                            metadata.canonical,
                            Some(metadata.kind == DiscoveryKind::RegularFile),
                        ),
                        (None, Found::Listed(kind)) => {
                            (path.to_path_buf(), Some(kind == DiscoveryKind::RegularFile))
                        }
                        (None, Found::Resolve) => (store.discovery_info(path)?.0, None),
                    };
                    if exclusions.in_stage_directory(&key) {
                        continue;
                    }
                    if !regular_file.unwrap_or_else(|| path.is_file()) {
                        return Err(GrimoireCssError::InvalidPath(format!(
                            "Critical target is not a file: {}",
                            path.display()
                        )));
                    }
                    // Every matched leaf must be a direct regular output, even
                    // when an earlier pattern already found its canonical target.
                    let (key, _) = crate::core::output_plan::target_identity(path)?;
                    if canonical.insert(key) {
                        paths.push(path.to_path_buf());
                    }
                }
            }
            inputs.push(CriticalInput { entry, paths });
        }
        Ok(inputs)
    }

    /// Compile each nonempty entry once and share its payload across targets.
    fn compile_critical_css(
        &self,
        inputs: &[CriticalInput<'_>],
        raw_inputs: &CapturedInputs,
    ) -> Result<CriticalCssEntries, GrimoireCssError> {
        let mut compiled_critical_css: CriticalCssEntries = Vec::new();

        for input in inputs {
            if input.paths.is_empty() {
                add_message("No critical targets matched. Skipping.".to_string());
                continue;
            }
            let critical_item = input.entry;

            let mut composed_css = String::new();
            if critical_item.reset {
                composed_css.push_str(RESET_CSS);
            }

            if let Some(custom_properties_css) =
                Self::compose_custom_css_properties(&critical_item.css_custom_properties)
            {
                composed_css.push_str(&custom_properties_css);
            }

            if let Some(shared_styles) = &critical_item.styles {
                let extra_css = self.compose_extra_css(shared_styles, raw_inputs)?;
                composed_css.push_str(&extra_css);
            }

            if !composed_css.is_empty() {
                let optimized_css: Arc<str> =
                    Arc::from(self.css_builder.optimize_css(&composed_css)?);

                for path_to_inline in &input.paths {
                    compiled_critical_css
                        .push((path_to_inline.clone(), Arc::clone(&optimized_css)));
                }
            }
        }

        Ok(compiled_critical_css)
    }

    /// Emit custom properties in configuration order.
    fn compose_custom_css_properties(
        raw_custom_css_properties: &Option<Vec<ConfigFsCssCustomProperties>>,
    ) -> Option<String> {
        raw_custom_css_properties.as_ref().map(|items| {
            items
                .iter()
                .map(Self::format_css_custom_properties_item)
                .collect()
        })
    }

    fn format_css_custom_properties_item(
        css_custom_properties_item: &ConfigFsCssCustomProperties,
    ) -> String {
        let variables = css_custom_properties_item
            .css_variables
            .iter()
            .map(|(var_name, var_value)| format!("--{var_name}: {var_value};"))
            .collect::<Vec<_>>()
            .join(" ");
        let rule = format!("{} {{{variables}}}", css_custom_properties_item.selector);
        match &css_custom_properties_item.at_rule {
            Some(at_rule) => format!("{at_rule} {{{rule}}}"),
            None => rule,
        }
    }

    /// Combine raw shared styles before optimization.
    fn compose_extra_css(
        &self,
        shared_styles: &[String],
        inputs: &CapturedInputs,
    ) -> Result<String, GrimoireCssError> {
        let mut seen = HashSet::new();
        let mut files_content = Vec::new();
        let mut classes = Vec::new();

        for item in shared_styles {
            if !seen.insert(item.clone()) {
                continue;
            }

            let path = self.current_dir.join(item);
            if let Some(source) = inputs.get(&path) {
                files_content.push(source.content().expect("captured raw CSS").as_str());
            } else {
                classes.push((item.clone(), (0, 0)));
            }
        }

        // Shared roots themselves must not be excluded as shared project tokens.
        let spells = self.css_builder.expand_classes(
            classes,
            &HashSet::new(),
            &self.config.scrolls,
            None,
        )?;
        let mut raw_css = self.css_builder.combine_spells_to_css_string(&spells)?;

        if !files_content.is_empty() {
            for contents in files_content {
                raw_css.push_str(contents);
            }
        }

        // Important: callers are responsible for running optimization exactly once.
        Ok(raw_css)
    }

    /// Exact borrowed proof of the existing single block at the insertion point.
    fn critical_is_current(&self, original: &str, css: &str) -> bool {
        let mut blocks = critical_blocks(original);
        let Some(block) = blocks.next() else {
            return false;
        };
        if blocks.next().is_some()
            || original[block.clone()]
                .strip_prefix("<style data-grimoire-critical-css>")
                .and_then(|text| text.strip_suffix("</style>"))
                != Some(css)
        {
            return false;
        }
        let tail = &original[block.end..];
        match tail.rfind("</head>") {
            Some(0) => true,
            Some(_) => false,
            None => tail.is_empty() && !original[..block.start].contains("</head>"),
        }
    }

    #[cfg(test)]
    fn prepare_critical_html(
        &self,
        entries: &[(PathBuf, Arc<str>)],
        inputs: &CapturedInputs,
    ) -> Result<PreparedCritical, GrimoireCssError> {
        self.prepare_critical_html_mode::<false>(entries, inputs, None, None)
    }

    fn prepare_critical_html_mode<const CANCELLABLE: bool>(
        &self,
        entries: &[(PathBuf, Arc<str>)],
        inputs: &CapturedInputs,
        cancel: Option<&crate::core::cancellation::BuildCancellation>,
        mut index: Option<&mut FileIndex>,
    ) -> Result<PreparedCritical, GrimoireCssError> {
        let parser = Parser::new().with_scrolls(&self.config.scrolls);
        let mut prepared = PreparedCritical::default();
        for (path, css) in entries {
            let mut contribution = |source: &Arc<SourceFile>| {
                if CANCELLABLE {
                    if let Some((previous, contribution)) = self.critical_index.get(path)
                        && source.captured_version().is_some()
                        && previous.captured_version() == source.captured_version()
                    {
                        return Ok(contribution.clone());
                    }
                    index
                        .as_deref_mut()
                        .expect("retained file index")
                        .contribution_cancellable(
                            source,
                            &parser,
                            cancel.expect("retained build control"),
                        )
                } else {
                    FileContribution::from_source(source, &parser)
                }
            };

            let source = inputs.get(path).ok_or_else(|| {
                GrimoireCssError::RuntimeError(format!(
                    "Critical input was not captured: {}",
                    path.display()
                ))
            })?;
            let original = source.content().expect("captured critical HTML").as_str();
            if self.critical_is_current(original, css) {
                let contribution = contribution(source)?;
                prepared
                    .index
                    .insert(path.clone(), (source.clone(), contribution));
                continue;
            }
            let removed: usize = critical_blocks(original).map(|m| m.len()).sum();
            const OPEN: &str = "<style data-grimoire-critical-css>";
            const CLOSE: &str = "</style>";
            let length = original
                .len()
                .checked_sub(removed)
                .and_then(|len| len.checked_add(OPEN.len()))
                .and_then(|len| len.checked_add(css.len()))
                .and_then(|len| len.checked_add(CLOSE.len()))
                .ok_or_else(|| {
                    crate::core::input_limits::exceeded(
                        "prepared output bytes",
                        64 * 1024 * 1024,
                        (0, 0),
                    )
                })?;
            let (artifact, candidate) =
                PreparedArtifact::build_for_source(path.clone(), source, length, |updated| {
                    let mut offset = 0;
                    for block in critical_blocks(original) {
                        updated.push_str(&original[offset..block.start]);
                        offset = block.end;
                    }
                    updated.push_str(&original[offset..]);
                    let index = updated.rfind("</head>").unwrap_or(updated.len());
                    let style = format!("{OPEN}{css}{CLOSE}");
                    updated.insert_str(index, &style);
                })
                .map_err(|error| error.with_source(Arc::new(source.without_text())))?;
            if artifact.text() == original {
                drop(artifact);
                drop(candidate);
                let contribution = contribution(source)?;
                prepared
                    .index
                    .insert(path.clone(), (source.clone(), contribution));
                continue;
            }
            let mut before = Vec::new();
            if CANCELLABLE {
                before = contribution(source)?.classes(&mut HashSet::new());
            } else {
                parser
                    .collect_candidates(original, &mut before, &mut HashSet::new())
                    .map_err(|error| error.with_source(source.clone()))?;
            }
            let candidate_contribution = contribution(&candidate)?;
            if !candidate_contribution
                .matches_ordered_tokens(before.iter().map(|(token, _)| token.as_str()))
            {
                return Err(GrimoireCssError::OutputFeedback { path: path.clone() });
            }
            prepared
                .index
                .insert(path.clone(), (candidate, candidate_contribution));
            prepared.artifacts.push(artifact);
        }
        Ok(prepared)
    }

    fn prepare_retained_project(
        &self,
        input: &ProjectInput<'a>,
        prepared_rules: &PreparedRuleTable,
        cached: &mut Option<RetainedProject>,
        summary: &mut crate::core::build_summary::BuildSummary,
    ) -> Result<Vec<PreparedArtifact>, GrimoireCssError> {
        let keys: Vec<ProjectSourceKey> = input
            .sources
            .iter()
            .map(|source| {
                (
                    source.source.path().expect("disk source path").to_owned(),
                    source
                        .source
                        .captured_version()
                        .expect("captured disk version")
                        .clone(),
                )
            })
            .collect();
        if input.project.single_output_file_name.is_some() {
            if let Some(RetainedProject::Bundle(previous, outputs)) = cached
                && *previous == keys
            {
                return Ok(outputs.clone());
            }
            // Pure cached bytes may be evicted before admission of a replacement.
            *cached = None;
            let outcome = self.prepare_one_project(input, prepared_rules)?;
            if outcome.spells == 0 && !input.sources.is_empty() {
                summary
                    .projects_without_spells
                    .push((input.project.project_name.clone(), input.sources.len()));
            } else if input.sources.is_empty() {
                // This branch has one output file; the empty file needs its cause.
                summary
                    .projects_without_inputs
                    .push(input.project.project_name.clone());
            }
            summary.spell_warnings.extend(outcome.spell_warnings);
            summary.overrides.extend(outcome.overrides);
            summary.more_overrides += outcome.more_overrides;
            let outputs = outcome.artifacts;
            *cached = Some(RetainedProject::Bundle(keys, outputs.clone()));
            return Ok(outputs);
        }
        if !matches!(cached, Some(RetainedProject::Files(_))) {
            *cached = Some(RetainedProject::Files(HashMap::new()));
        }
        let Some(RetainedProject::Files(files)) = cached else {
            unreachable!()
        };
        let live: HashSet<_> = keys.iter().collect();
        files.retain(|key, _| live.contains(key));
        let mut outputs = Vec::with_capacity(keys.len());
        for (key, source) in keys.into_iter().zip(&input.sources) {
            if let Some(output) = files.get(&key) {
                outputs.push(output.clone());
                continue;
            }
            let one = ProjectInput {
                project: input.project,
                sources: vec![ProjectSource {
                    source: source.source.clone(),
                    contribution: source.contribution.clone(),
                }],
            };
            let outcome = self.prepare_one_project(&one, prepared_rules)?;
            summary.spell_warnings.extend(outcome.spell_warnings);
            summary.overrides.extend(outcome.overrides);
            summary.more_overrides += outcome.more_overrides;
            let mut prepared = outcome.artifacts;
            let output = prepared.pop().expect("one source produces one output");
            files.insert(key, output.clone());
            outputs.push(output);
        }
        Ok(outputs)
    }

    /// Prepares the outputs of every project: a bundled output is one unit, each per-page
    /// output is one unit. Units run on up to `jobs` threads; their results are joined in project
    /// and path order, so warnings, reports, overrides and the first error keep their order.
    fn prepare_projects(
        &self,
        projects: &[ProjectInput<'a>],
        prepared_rules: &PreparedRuleTable,
        jobs: usize,
    ) -> Result<Vec<ProjectOutcome>, GrimoireCssError> {
        let units: Vec<(usize, Option<usize>)> = projects
            .iter()
            .enumerate()
            .flat_map(|(rank, project)| {
                let pages = if project.project.single_output_file_name.is_some() {
                    0..0
                } else {
                    0..project.sources.len()
                };
                let bundle = project
                    .project
                    .single_output_file_name
                    .is_some()
                    .then_some((rank, None));
                bundle
                    .into_iter()
                    .chain(pages.map(move |source| (rank, Some(source))))
            })
            .collect();
        let prepare = |&(rank, source): &(usize, Option<usize>)| {
            self.prepare_output(&projects[rank], source, prepared_rules)
        };
        let jobs = output_jobs(units.len(), jobs);
        let results = match crate::core::build_workers::run_ordered(&units, jobs, || true, prepare)?
        {
            Some(results) => results,
            None => {
                let mut results = Vec::with_capacity(units.len());
                for unit in &units {
                    results.push(Some(Ok(prepare(unit)?)));
                }
                results
            }
        };
        let mut results = results.into_iter();
        let mut outcomes = Vec::with_capacity(projects.len());
        let mut units = units.iter().peekable();
        for (rank, project) in projects.iter().enumerate() {
            let mut outcome = ProjectOutcome::default();
            for input_source in &project.sources {
                Self::collect_overrides(
                    input_source,
                    &mut outcome.overrides,
                    &mut outcome.more_overrides,
                );
            }
            while units.next_if(|unit| unit.0 == rank).is_some() {
                let output = results.next().flatten().ok_or_else(|| {
                    GrimoireCssError::RuntimeError("Output was not prepared".into())
                })??;
                outcome.output_paths.push(output.artifact.path.clone());
                outcome.artifacts.push(output.artifact);
                outcome.spells += output.spells;
                outcome.spell_warnings.extend(output.spell_warnings);
                outcome.reports.push(output.report);
                outcome.pages.extend(output.pages);
            }
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    /// Prepares the outputs of one project on the calling thread.
    fn prepare_one_project(
        &self,
        input: &ProjectInput<'a>,
        prepared_rules: &PreparedRuleTable,
    ) -> Result<ProjectOutcome, GrimoireCssError> {
        let mut outcomes = self.prepare_projects(std::slice::from_ref(input), prepared_rules, 1)?;
        Ok(outcomes.pop().expect("one outcome per project"))
    }

    /// Prepares one output of `input`: its bundle (`source` is `None`) or the output of one page.
    /// Counts the spell uses written to it and collects ignored classes that look like malformed
    /// spells.
    fn prepare_output(
        &self,
        input: &ProjectInput<'a>,
        source: Option<usize>,
        prepared_rules: &PreparedRuleTable,
    ) -> Result<PreparedOutput, GrimoireCssError> {
        let project = input.project;
        let project_output_dir_path = self.project_output_directory(project);
        let mut spell_warnings = Vec::new();
        let mut pages = Vec::new();
        let (path, uses) = match source {
            None => {
                let single_output_file_name = project
                    .single_output_file_name
                    .as_ref()
                    .expect("bundled output");
                let path = project_output_dir_path.join(single_output_file_name);
                for input_source in &input.sources {
                    Self::push_page(&mut pages, input_source, &path);
                }
                let mut uses = Vec::new();
                let mut seen = HashSet::new();
                for input_source in &input.sources {
                    let classes = input_source.contribution.classes(&mut seen);
                    uses.extend(Self::prepared_uses(
                        classes,
                        input_source,
                        prepared_rules,
                        &mut spell_warnings,
                        &self.config.scrolls,
                        &self.config.names,
                    )?);
                }
                (path, uses)
            }
            Some(source) => {
                let input_source = &input.sources[source];
                let page = input_source
                    .source
                    .path()
                    .expect("captured disk source path");
                let output = page.with_extension("css");
                let path = project_output_dir_path.join(output.file_name().ok_or_else(|| {
                    GrimoireCssError::InvalidPath(output.to_string_lossy().into_owned())
                })?);
                let classes = input_source.contribution.classes(&mut HashSet::new());
                let uses = Self::prepared_uses(
                    classes,
                    input_source,
                    prepared_rules,
                    &mut spell_warnings,
                    &self.config.scrolls,
                    &self.config.names,
                )?;
                Self::push_page(&mut pages, input_source, &path);
                (path, uses)
            }
        };
        let css = self
            .css_builder
            .combine_prepared_to_optimized_css_string(&uses)?;
        let mut report = crate::core::build_summary::OutputReport {
            path: path.clone(),
            spells: uses.len(),
            css_bytes: css.len(),
            ..Default::default()
        };
        for rule_use in &uses {
            rule_use.rules.report_facts(&mut report);
        }
        Ok(PreparedOutput {
            spells: uses.len(),
            spell_warnings,
            report,
            pages,
            artifact: PreparedArtifact::generated(path, css)?,
        })
    }

    /// An HTML input and the output it needs; other inputs are not pages.
    fn push_page(
        pages: &mut Vec<(PathBuf, Vec<Box<str>>, PathBuf)>,
        input: &ProjectSource,
        output: &Path,
    ) {
        let Some(path) = input.source.path() else {
            return;
        };
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        {
            pages.push((
                path.to_path_buf(),
                input.contribution.stylesheet_hrefs.clone(),
                output.to_path_buf(),
            ));
        }
    }

    /// Spells that override another spell on the same element, with their positions.
    /// Adds the overrides of `input` that the summary shows and counts the others. The text of a
    /// parsed file is released, so a file with a shown override is read one more time.
    fn collect_overrides(
        input: &ProjectSource,
        overrides: &mut Vec<crate::core::build_summary::SpellOverride>,
        more_overrides: &mut usize,
    ) {
        let found = &input.contribution.overrides;
        let shown = crate::core::build_summary::SHOWN_OUTPUTS
            .saturating_sub(overrides.len())
            .min(found.len());
        *more_overrides += found.len() - shown;
        if shown == 0 {
            return;
        }
        let path = input
            .source
            .path()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let reread;
        let text = match input.source.content() {
            Some(content) => content.as_str(),
            None => {
                reread = std::fs::read_to_string(&path).unwrap_or_default();
                reread.as_str()
            }
        };
        let token = |(start, len): (usize, usize)| {
            text.get(start..start + len).unwrap_or_default().to_string()
        };
        overrides.extend(found[..shown].iter().map(|item| {
            let second = token(item.span);
            let (line, column) = position(text, item.span.0, &second);
            crate::core::build_summary::SpellOverride {
                path: path.clone(),
                line,
                column,
                first: token(item.first),
                second,
            }
        }));
    }

    fn prepared_uses<'rules>(
        classes: Vec<(String, (usize, usize))>,
        input: &'rules ProjectSource,
        prepared: &'rules PreparedRuleTable,
        spell_warnings: &mut Vec<crate::core::build_summary::SpellWarning>,
        scrolls: &Option<HashMap<String, crate::core::ScrollDefinition>>,
        names: &crate::core::ProjectNames,
    ) -> Result<Vec<PreparedRuleUse<'rules>>, GrimoireCssError> {
        let mut uses = Vec::new();
        let mut reread: Option<String> = None;
        let template = input
            .source
            .path()
            .and_then(crate::core::template_advice::TemplateKind::of);
        let mut ignored_count = input.contribution.ignored.len();
        // A file that is shared by outputs of one project reports these once per output.
        for (span, message) in &input.contribution.ignored {
            let path = input
                .source
                .path()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            let text = match input.source.content() {
                Some(content) => content.as_str(),
                None => {
                    reread.get_or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default())
                }
            };
            let token = text
                .get(span.0..span.0 + span.1)
                .unwrap_or_default()
                .to_string();
            let (line, column) = position(text, span.0, &token);
            spell_warnings.push(crate::core::build_summary::SpellWarning {
                path,
                line,
                column,
                token,
                message: message.to_string(),
                code: "skipped_token",
            });
        }
        // Only HTML pages need checks for misplaced classes and stylesheet links.
        let page = input.source.path().is_some_and(|path| {
            path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
            })
        });
        for (offset, placement) in input.contribution.misplaced_classes.iter().filter(|_| page) {
            let path = input
                .source
                .path()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            let text = match input.source.content() {
                Some(content) => content.as_str(),
                None => {
                    reread.get_or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default())
                }
            };
            let code = match placement {
                ClassPlacement::InsideAttribute(_) => "class_inside_attribute",
                ClassPlacement::AfterQuote(_) => "spell_after_quote",
            };
            let (token, message) = match placement {
                ClassPlacement::InsideAttribute(attribute) => {
                    let value = text
                        .get(..*offset)
                        .and_then(|head| {
                            head.rfind(['"', '\''])
                                .map(|quote| head[quote + 1..].trim_end())
                        })
                        .unwrap_or_default();
                    (
                        "class=",
                        format!(
                            "'class=' is inside the value of {attribute}: its quote closes after class=, so the spells after it are not in a class attribute. Close {attribute} first: {attribute}=\"{value}\" class=\"…\""
                        ),
                    )
                }
                ClassPlacement::AfterQuote(len) => {
                    let token = text.get(*offset..*offset + len).unwrap_or_default();
                    (
                        token,
                        format!(
                            "The class attribute closes before '{token}', so the browser does not apply the spell to this element. Move the closing quote after the spell."
                        ),
                    )
                }
            };
            let (line, column) = position(text, *offset, token);
            spell_warnings.push(crate::core::build_summary::SpellWarning {
                path,
                line,
                column,
                token: token.to_string(),
                message,
                code,
            });
        }
        // The template language takes the class before the browser sees it.
        // Each file is checked by its own occurrences: the classes below skip a token that
        // an earlier source of the output has. A distinct token is reported once for a file.
        if let Some(kind) = template {
            let mut reported = HashSet::new();
            for occurrence in &input.contribution.occurrences {
                let token: &str = &occurrence.token;
                if !token.contains('{')
                    || !matches!(prepared.get(token), Some(Ok(Some(_))))
                    || reported.contains(token)
                {
                    continue;
                }
                let path = input
                    .source
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                let text = match input.source.content() {
                    Some(content) => content.as_str(),
                    None => reread
                        .get_or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default()),
                };
                let Some((code, message)) = crate::core::template_advice::template_advice(
                    kind,
                    text,
                    occurrence.span.0,
                    token,
                ) else {
                    continue;
                };
                reported.insert(token);
                let (line, column) = position(text, occurrence.span.0, token);
                spell_warnings.push(crate::core::build_summary::SpellWarning {
                    path,
                    line,
                    column,
                    token: token.to_string(),
                    message,
                    code,
                });
            }
        }
        for (raw, span) in classes {
            let (token, rules) = prepared.get_key_value(&raw).ok_or_else(|| {
                GrimoireCssError::RuntimeError("Captured token has no prepared entry".into())
            })?;
            if let Ok(Some(rules)) = rules {
                uses.push(PreparedRuleUse {
                    rules,
                    token,
                    span,
                    source: Some(&input.source),
                });
            }
            let advisory = match rules {
                Err(message) => {
                    if ignored_count == crate::core::parser::file_index::MAX_IGNORED_PER_SOURCE {
                        continue;
                    }
                    ignored_count += 1;
                    Some(("skipped_token", message.clone()))
                }
                // An advisory about the form of the token comes before one about a value.
                Ok(rules) => Spell::advisory(&raw, scrolls, names)
                    .map(|found| (found.code, found.message))
                    .or_else(|| {
                        let (code, warning) = rules.as_ref()?.value_warning()?;
                        Some((code, warning.to_string()))
                    }),
            };
            if let Some((code, message)) = advisory {
                let path = input
                    .source
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                // Parsed text is released before preparation; a warning re-reads its file once.
                let text = match input.source.content() {
                    Some(content) => content.as_str(),
                    None => reread
                        .get_or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default()),
                };
                let (line, column) = position(text, span.0, &raw);
                spell_warnings.push(crate::core::build_summary::SpellWarning {
                    path,
                    line,
                    column,
                    token: raw,
                    message,
                    code,
                });
            }
        }
        Ok(uses)
    }

    /// Summary of the last build.
    pub(crate) fn take_summary(&mut self) -> crate::core::build_summary::BuildSummary {
        std::mem::take(&mut self.summary)
    }

    pub(crate) fn take_stylesheet_root_advice(&mut self) -> Option<String> {
        self.stylesheet_root_advice.take()
    }

    /// The worker count that `GRIMOIRE_CSS_JOBS` requests, or `None` when it is unset.
    fn jobs_from_env() -> Result<Option<usize>, GrimoireCssError> {
        #[cfg(test)]
        if let Some(jobs) = tests::JOBS.get() {
            return Ok(Some(jobs));
        }
        match env::var("GRIMOIRE_CSS_JOBS") {
            Ok(v) => Self::parse_jobs(&v).map(|jobs| Some(Self::cap_jobs_to_machine(jobs))),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(e) => Err(GrimoireCssError::InvalidInput(format!(
                "Failed to read GRIMOIRE_CSS_JOBS: {e}"
            ))),
        }
    }

    fn parse_jobs(raw: &str) -> Result<usize, GrimoireCssError> {
        let trimmed = raw.trim();
        let jobs: usize = trimmed.parse().map_err(|_| {
            GrimoireCssError::InvalidInput(format!(
                "Invalid GRIMOIRE_CSS_JOBS value '{trimmed}': expected a positive integer"
            ))
        })?;

        if jobs == 0 {
            return Err(GrimoireCssError::InvalidInput(
                "GRIMOIRE_CSS_JOBS must be >= 1".to_string(),
            ));
        }

        Ok(jobs)
    }

    fn cap_jobs_to_machine(requested: usize) -> usize {
        requested.clamp(1, crate::core::build_workers::WorkerPermit::limit())
    }
}

/// Exact nonoverlapping literal OPEN / earliest CLOSE blocks, with byte ranges.
fn critical_blocks(original: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    const OPEN: &str = "<style data-grimoire-critical-css>";
    const CLOSE: &str = "</style>";
    let mut offset = 0;
    std::iter::from_fn(move || {
        let start = offset + original[offset..].find(OPEN)?;
        let body = start + OPEN.len();
        let end = body + original[body..].find(CLOSE)? + CLOSE.len();
        offset = end;
        Some(start..end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ConfigFsCritical;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct EditingOptimizer<'a> {
        native: crate::infrastructure::LightningCssOptimizer,
        edit: &'a (dyn Fn() + Send + Sync),
        edited: std::sync::atomic::AtomicBool,
    }

    impl CssOptimizer for EditingOptimizer<'_> {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            if !self.edited.swap(true, std::sync::atomic::Ordering::AcqRel) {
                (self.edit)();
            }
            self.native.optimize(css)
        }
        fn validate(&self, css: &str) -> Result<(), GrimoireCssError> {
            self.native.validate(css)
        }
        fn settings_identity(&self) -> Option<String> {
            self.native.settings_identity()
        }
    }

    #[test]
    fn retained_attempt_reuses_released_contributions_and_only_recaptures_dirty_source() {
        use crate::core::capture_budget::CaptureBudget;
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        fs::write(&a, "\"color:red\"").unwrap();
        fs::write(&b, "\"display:block\"").unwrap();
        let budget = Arc::new(CaptureBudget::new(72, 4));
        let store = SourceStore::with_budget(root.path(), &budget);
        let mut config = create_test_config();
        config.projects = vec![project("kept", &["a.txt", "b.txt"], Some("bundle.css"))];
        config.lock = Some(false);
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut context = FsBuildContext::new(
            config,
            Some(super::super::generation_cache::GenerationCache::shared()),
        );
        context
            .build_with_store(root.path(), &optimizer, &store)
            .unwrap();
        let parser = Parser::new();
        let (_, a_view) = store.capture(&a, SourceRole::Project).unwrap();
        let (_, b_view) = store.capture(&b, SourceRole::Project).unwrap();
        assert!(a_view.content().is_none() && b_view.content().is_none());
        let original_a = context.index.contribution(&a_view, &parser).unwrap();
        let original_b = context.index.contribution(&b_view, &parser).unwrap();
        // No capture capacity remains: an unintended input read would fail admission.
        let guard = SourceFile::capture(None, "occupied", &"x".repeat(72), &budget).unwrap();
        let unchanged = store.fork_changed(&[]).unwrap();
        context
            .build_with_store(root.path(), &optimizer, &unchanged)
            .unwrap();
        let (_, same_b) = unchanged.capture(&b, SourceRole::Project).unwrap();
        assert!(Arc::ptr_eq(
            &original_b,
            &context.index.contribution(&same_b, &parser).unwrap()
        ));
        drop(guard);
        fs::write(&a, "\"color:green\"").unwrap();
        let guard = SourceFile::capture(None, "occupied", &"x".repeat(59), &budget).unwrap();
        let changed = unchanged.fork_changed(std::slice::from_ref(&a)).unwrap();
        context
            .build_with_store(root.path(), &optimizer, &changed)
            .unwrap();
        let (_, new_a) = changed.capture(&a, SourceRole::Project).unwrap();
        let (_, same_b) = changed.capture(&b, SourceRole::Project).unwrap();
        assert!(!Arc::ptr_eq(
            &original_a,
            &context.index.contribution(&new_a, &parser).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &original_b,
            &context.index.contribution(&same_b, &parser).unwrap()
        ));
        let output = root.path().join("dist/kept/bundle.css");
        let accepted = fs::read_to_string(&output).unwrap();
        assert_eq!(
            accepted,
            ".color\\:green{color:green}.display\\:block{display:block}"
        );
        drop(guard);
        fs::write(&a, "<p class='color:red]'>").unwrap();
        let broken = changed.fork_changed(std::slice::from_ref(&a)).unwrap();
        let error = context
            .build_with_store(root.path(), &optimizer, &broken)
            .unwrap_err();
        assert_eq!(
            error.source().unwrap().content().unwrap().as_str(),
            "<p class='color:red]'>"
        );
        assert_eq!(fs::read_to_string(output).unwrap(), accepted);
        assert!(Arc::ptr_eq(
            &original_b,
            &context.index.contribution(&same_b, &parser).unwrap()
        ));
    }

    #[test]
    fn retained_glob_attempt_add_delete_recreate_has_no_phantom_contributions() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        let c = root.path().join("c.txt");
        fs::write(&a, "\"color:red\"").unwrap();
        fs::write(&b, "\"color:blue\"").unwrap();
        let mut config = create_test_config();
        config.lock = Some(false);
        config.projects = vec![project("glob", &["*.txt"], Some("bundle.css"))];
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut context = FsBuildContext::new(
            config,
            Some(super::super::generation_cache::GenerationCache::shared()),
        );
        let store = SourceStore::new(root.path());
        context
            .build_with_store(root.path(), &optimizer, &store)
            .unwrap();
        let (_, old_b) = store.capture(&b, SourceRole::Project).unwrap();
        let kept = context.index.contribution(&old_b, &Parser::new()).unwrap();
        fs::remove_file(&a).unwrap();
        fs::write(&c, "\"color:green\"").unwrap();
        let next = store.fork_changed(&[a.clone(), c.clone()]).unwrap();
        context
            .build_with_store(root.path(), &optimizer, &next)
            .unwrap();
        let output = root.path().join("dist/glob/bundle.css");
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            ".color\\:blue{color:#00f}.color\\:green{color:green}"
        );
        let (_, same_b) = next.capture(&b, SourceRole::Project).unwrap();
        assert!(Arc::ptr_eq(
            &kept,
            &context.index.contribution(&same_b, &Parser::new()).unwrap()
        ));
        fs::write(&a, "\"color:red\"").unwrap();
        let recreated = next.fork_changed(std::slice::from_ref(&a)).unwrap();
        context
            .build_with_store(root.path(), &optimizer, &recreated)
            .unwrap();
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            ".color\\:blue{color:#00f}.color\\:green{color:green}.color\\:red{color:red}"
        );
    }

    #[test]
    fn retained_fs_cancellation_after_optimizer_preserves_published_css() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.txt");
        fs::write(&a, "\"color:red\"").unwrap();
        let mut config = create_test_config();
        config.lock = Some(false);
        config.projects = vec![project("cancel", &["a.txt"], Some("bundle.css"))];
        let native = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut context = FsBuildContext::new(
            config,
            Some(super::super::generation_cache::GenerationCache::shared()),
        );
        let store = SourceStore::new(root.path());
        context
            .build_with_store(root.path(), &native, &store)
            .unwrap();
        let output = root.path().join("dist/cancel/bundle.css");
        let previous = fs::read(&output).unwrap();
        fs::write(&a, "\"color:green\"").unwrap();
        let cancel = crate::core::cancellation::BuildCancellation::default();
        let edit = || cancel.cancel();
        let optimizer = EditingOptimizer {
            native: crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap(),
            edit: &edit,
            edited: std::sync::atomic::AtomicBool::new(false),
        };
        let next = store.fork_changed(std::slice::from_ref(&a)).unwrap();
        assert!(matches!(
            context.build_with_store_cancellable(root.path(), &optimizer, &next, &cancel),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(fs::read(&output).unwrap(), previous);
        let retry = store.fork_changed(std::slice::from_ref(&a)).unwrap();
        context
            .build_with_store_cancellable(
                root.path(),
                &native,
                &retry,
                &crate::core::cancellation::BuildCancellation::default(),
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(output).unwrap(),
            ".color\\:green{color:green}"
        );
    }

    // Mutate real filesystem state at the actual optimizer boundary.
    #[test]
    fn retained_cache_recaptures_source_and_raw_css_and_preserves_committed_outputs_on_error() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.txt"), "\"color:red\"").unwrap();
        fs::write(root.path().join("raw.css"), "a{display:grid}").unwrap();
        let mut config = create_test_config();
        config.projects = vec![project("cached", &["a.txt"], Some("bundle.css"))];
        config.shared = Some(vec![crate::core::ConfigFsShared {
            reset: false,
            output_path: "shared.css".into(),
            styles: Some(vec!["raw.css".into()]),
            css_custom_properties: None,
        }]);
        let cache = super::super::generation_cache::GenerationCache::shared();
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut context = FsBuildContext::new(config, Some(cache.clone()));
        context
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap();
        let settings = optimizer.settings_identity();
        let original = context.cache.get(settings.as_deref(), "color:red").unwrap();
        context
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap();
        assert!(Arc::ptr_eq(
            &original,
            &context.cache.get(settings.as_deref(), "color:red").unwrap()
        ));
        let output = root.path().join("dist/cached/bundle.css");
        assert_eq!(
            fs::read_to_string(&output).unwrap(),
            ".color\\:red{color:red}"
        );
        assert!(cache.lock().unwrap().entries() > 0);
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        fs::write(root.path().join("raw.css"), "a{display:flex}").unwrap();
        context
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap();
        let accepted = fs::read_to_string(&output).unwrap();
        assert_eq!(accepted, ".color\\:blue{color:#00f}");
        let shared = fs::read_to_string(root.path().join("shared.css")).unwrap();
        assert!(shared.contains("display:flex"));
        fs::write(root.path().join("a.txt"), "<p class='color:red]'>").unwrap();
        let error = context
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap_err();
        assert!(
            error
                .source()
                .unwrap()
                .content()
                .unwrap()
                .as_str()
                .contains("color:red]")
        );
        assert_eq!(fs::read_to_string(output).unwrap(), accepted);
        assert_eq!(
            fs::read_to_string(root.path().join("shared.css")).unwrap(),
            shared
        );
    }

    /// A project file or its directory changes after the first discovery, after the file's
    /// read, or before the final validation. A build that fails publishes nothing; a build that
    /// succeeds publishes the state after the change.
    #[cfg(unix)]
    #[test]
    fn changes_between_discovery_and_publication() {
        use crate::core::race_points::{Stage, with_hook};
        use std::os::unix::fs::symlink;
        let mut outcomes = Vec::new();
        for stage in [Stage::Discovered, Stage::Read, Stage::Validation] {
            for change in [
                "content",
                "removal",
                "link-inside",
                "link-outside",
                "parent-link",
                "new-file",
            ] {
                let fixture = tempfile::tempdir().unwrap();
                let base = fs::canonicalize(fixture.path()).unwrap();
                let root = base.join("project");
                for directory in ["grimoire/config", "site/pages", "copy/pages", "dist"] {
                    fs::create_dir_all(root.join(directory)).unwrap();
                }
                fs::create_dir_all(base.join("outside")).unwrap();
                for directory in ["site/pages", "copy/pages"] {
                    fs::write(
                        root.join(directory).join("a.html"),
                        r#"<b class="color:red">"#,
                    )
                    .unwrap();
                    fs::write(
                        root.join(directory).join("b.html"),
                        r#"<b class="margin:0">"#,
                    )
                    .unwrap();
                }
                fs::write(base.join("outside/a.html"), r#"<b class="color:blue">"#).unwrap();
                fs::write(root.join("dist/main.css"), "sentinel").unwrap();
                fs::write(
                    root.join("grimoire/config/grimoire.config.json"),
                    serde_json::to_vec(&serde_json::json!({
                        "projects":[{"projectName":"main","inputPaths":["site/**/*.html"],"output":"dist/main.css"}],
                        "lock":false
                    }))
                    .unwrap(),
                )
                .unwrap();
                let changed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let hook = {
                    let (root, base, changed) = (root.clone(), base.clone(), changed.clone());
                    move |reached: Stage, path: &Path| {
                        if reached != stage
                            || (stage == Stage::Read && !path.ends_with("pages/a.html"))
                            || changed.swap(true, std::sync::atomic::Ordering::AcqRel)
                        {
                            return;
                        }
                        let page = root.join("site/pages/a.html");
                        match change {
                            "content" => fs::write(&page, r#"<b class="color:green">"#).unwrap(),
                            "removal" => fs::remove_file(&page).unwrap(),
                            "link-inside" => {
                                fs::remove_file(&page).unwrap();
                                symlink(root.join("copy/pages/b.html"), &page).unwrap();
                            }
                            "link-outside" => {
                                fs::remove_file(&page).unwrap();
                                symlink(base.join("outside/a.html"), &page).unwrap();
                            }
                            "parent-link" => {
                                fs::write(
                                    root.join("copy/pages/a.html"),
                                    r#"<b class="color:green">"#,
                                )
                                .unwrap();
                                fs::rename(root.join("site/pages"), root.join("moved")).unwrap();
                                symlink(root.join("copy/pages"), root.join("site/pages")).unwrap();
                            }
                            "new-file" => fs::write(
                                root.join("site/pages/c.html"),
                                r#"<b class="padding:0">"#,
                            )
                            .unwrap(),
                            _ => unreachable!(),
                        }
                    }
                };
                let build = || {
                    let store = SourceStore::new(&root);
                    let config = ConfigFs::load_with_store(&root, &store).unwrap();
                    let optimizer = crate::infrastructure::LightningCssOptimizer::for_build(
                        &root, &store, false,
                    )
                    .unwrap();
                    let mut builder = CssBuilderFs::new(&config, &root, &optimizer).unwrap();
                    builder.build_with_store(&store).map(|_| ())
                };
                let result = with_hook(&root, hook, build);
                assert!(
                    changed.load(std::sync::atomic::Ordering::Acquire),
                    "{stage:?} {change}"
                );
                let outcome = match result {
                    Ok(()) => "built".to_owned(),
                    Err(GrimoireCssError::SourceChanged { .. }) => "source_changed".to_owned(),
                    Err(GrimoireCssError::Io(error)) => format!("io {:?}", error.kind()),
                    Err(error) => format!("other {error}"),
                };
                let published = fs::read_to_string(root.join("dist/main.css")).unwrap();
                if outcome == "built" {
                    // A build that succeeds publishes the state after the change, as a new
                    // build of that state does.
                    build().unwrap();
                    assert_eq!(
                        published,
                        fs::read_to_string(root.join("dist/main.css")).unwrap(),
                        "{stage:?} {change}"
                    );
                } else {
                    assert_eq!(published, "sentinel", "{stage:?} {change}: {outcome}");
                }
                outcomes.push(format!("{stage:?} {change}: {outcome}"));
            }
        }
        assert_eq!(outcomes, EXPECTED_OUTCOMES);
    }

    #[cfg(unix)]
    const EXPECTED_OUTCOMES: [&str; 18] = [
        "Discovered content: built",
        "Discovered removal: io NotFound",
        "Discovered link-inside: source_changed",
        "Discovered link-outside: source_changed",
        "Discovered parent-link: source_changed",
        "Discovered new-file: source_changed",
        "Read content: source_changed",
        "Read removal: source_changed",
        "Read link-inside: source_changed",
        "Read link-outside: source_changed",
        "Read parent-link: source_changed",
        "Read new-file: source_changed",
        "Validation content: source_changed",
        "Validation removal: source_changed",
        "Validation link-inside: source_changed",
        "Validation link-outside: io PermissionDenied",
        "Validation parent-link: source_changed",
        "Validation new-file: source_changed",
    ];

    #[test]
    fn attempt_manifest_detects_membership_and_output_edits_before_writes() {
        for action in [
            "project-add",
            "project-remove",
            "critical-add",
            "external-add",
            "external-remove",
            "animation-add",
            "animation-remove",
            "output-replace",
            "raw-edit",
            "browser-edit",
            "main-edit",
            "unrelated",
        ] {
            let root = tempfile::tempdir().unwrap();
            for directory in ["grimoire/config", "inputs", "pages", "dist"] {
                fs::create_dir_all(root.path().join(directory)).unwrap();
            }
            fs::write(root.path().join("inputs/a.txt"), "\"color:red\"").unwrap();
            fs::write(root.path().join("pages/a.html"), "<head></head>").unwrap();
            fs::write(root.path().join("dist/main.css"), "sentinel").unwrap();
            let external = root
                .path()
                .join("grimoire/config/grimoire.extra.variables.json");
            fs::write(&external, "{}").unwrap();
            if action == "animation-remove" {
                fs::create_dir(root.path().join("grimoire/animations")).unwrap();
                fs::write(
                    root.path().join("grimoire/animations/a.css"),
                    "@keyframes a{to{opacity:1}}",
                )
                .unwrap();
            }
            fs::write(root.path().join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&serde_json::json!({
                "optimize":true,
                "projects":[{"projectName":"main","inputPaths":["inputs"],"output":"dist/main.css"}],
                "shared":[{"output":"dist/shared.css","styles":["raw.css"]}],
                "critical":[{"fileToInlinePaths":["pages/*.html","pages/a.html"],"styles":["display:grid"]}],
                "lock":false
            })).unwrap()).unwrap();
            fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
            fs::write(root.path().join("raw.css"), "body{color:red}").unwrap();
            let store = SourceStore::new(root.path());
            let native =
                crate::infrastructure::LightningCssOptimizer::for_build(root.path(), &store, true)
                    .unwrap();
            let config = ConfigFs::load_with_store(root.path(), &store).unwrap();
            let edit = || match action {
                "project-add" => {
                    fs::write(root.path().join("inputs/b.txt"), "\"color:blue\"").unwrap()
                }
                "project-remove" => fs::remove_file(root.path().join("inputs/a.txt")).unwrap(),
                "critical-add" => {
                    fs::write(root.path().join("pages/b.html"), "<head></head>").unwrap()
                }
                "external-add" => fs::write(
                    root.path()
                        .join("grimoire/config/grimoire.new.scrolls.json"),
                    "[]",
                )
                .unwrap(),
                "external-remove" => fs::remove_file(&external).unwrap(),
                "animation-add" => {
                    fs::create_dir(root.path().join("grimoire/animations")).unwrap();
                    fs::write(
                        root.path().join("grimoire/animations/new.css"),
                        "@keyframes n{to{opacity:0}}",
                    )
                    .unwrap();
                }
                "animation-remove" => {
                    fs::remove_file(root.path().join("grimoire/animations/a.css")).unwrap()
                }
                "output-replace" => {
                    fs::write(root.path().join("dist/main.css"), "external-edit").unwrap()
                }
                "raw-edit" => fs::write(root.path().join("raw.css"), "body{color:blue}").unwrap(),
                "browser-edit" => {
                    fs::write(root.path().join(".browserslistrc"), "safari 12").unwrap()
                }
                "main-edit" => fs::write(
                    root.path().join("grimoire/config/grimoire.config.json"),
                    "{}",
                )
                .unwrap(),
                "unrelated" => {
                    fs::create_dir(root.path().join("grimoire/animations")).unwrap();
                    fs::write(
                        root.path().join("grimoire/animations/notes.txt"),
                        "unrelated",
                    )
                    .unwrap();
                    fs::write(root.path().join("grimoire/config/notes.txt"), "unrelated").unwrap()
                }
                _ => unreachable!(),
            };
            let optimizer = EditingOptimizer {
                native,
                edit: &edit,
                edited: std::sync::atomic::AtomicBool::new(false),
            };
            let mut builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
            let result = builder.build_with_store(&store);
            if action == "unrelated" {
                result.unwrap();
                assert_eq!(
                    fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
                    ".color\\:red{color:red}"
                );
                let html = fs::read_to_string(root.path().join("pages/a.html")).unwrap();
                assert_eq!(
                    html,
                    r"<head><style data-grimoire-critical-css>.display\:grid{display:grid}</style></head>"
                );
            } else {
                assert!(!root.path().join("dist/shared.css").exists(), "{action}");
                assert!(
                    matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
                    "{action}: {result:?}"
                );
                assert_eq!(
                    fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
                    if action == "output-replace" {
                        "external-edit"
                    } else {
                        "sentinel"
                    },
                    "{action}"
                );
                assert_eq!(
                    fs::read_to_string(root.path().join("pages/a.html")).unwrap(),
                    "<head></head>",
                    "{action}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn actual_recovery_result_fences_builder_until_explicit_reconcile() {
        use crate::core::publisher::{PublicationEvent, publish_with};
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let mut plan = OutputPlan::new();
        let store = SourceStore::new(root.path());
        let mut paths = Vec::new();
        for (rank, name) in ["a", "b"].iter().enumerate() {
            let directory = root.path().join(name);
            fs::create_dir(&directory).unwrap();
            let path = directory.join("out.css");
            fs::write(&path, "old").unwrap();
            plan.claim(&path, OutputOwner::Bundle(rank), &store)
                .unwrap();
            paths.push(path);
        }
        let prepared = paths
            .iter()
            .map(|path| PreparedArtifact::generated(path.clone(), "new".into()).unwrap())
            .collect();
        let result = publish_with(
            prepared,
            plan.targets(),
            &HashMap::new(),
            |_| Ok(()),
            |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    for path in &paths {
                        fs::set_permissions(
                            path.parent().unwrap(),
                            fs::Permissions::from_mode(0o500),
                        )
                        .unwrap();
                    }
                }
            },
        );
        let config = ConfigFs::default();
        let optimizer = MockOptimizer;
        let mut builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        let GrimoireCssError::PublicationRecoveryRequired { recovery } =
            builder.finish_publication(result).unwrap_err()
        else {
            panic!("real rollback must fail")
        };
        for path in &paths {
            fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let GrimoireCssError::PublicationRecoveryRequired { recovery: fenced } =
            builder.build().unwrap_err()
        else {
            panic!("ordinary continuation must stay fenced")
        };
        assert!(Arc::ptr_eq(&recovery, &fenced));
        recovery.reconcile().unwrap();
        builder.build().unwrap();
        for path in paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "old");
        }
    }

    struct MockOptimizer;

    #[test]
    fn streaming_index_releases_ordinary_text_and_shares_reversed_memberships() {
        let root = tempfile::tempdir().unwrap();
        let mut text = " ".repeat(64 * 1024 - 6);
        text.push_str("color:red ");
        for name in ["a", "b", "c"] {
            fs::write(root.path().join(name), &text).unwrap();
        }
        let store = SourceStore::with_budget(
            root.path(),
            &Arc::new(crate::core::capture_budget::CaptureBudget::new(
                96 * 1024,
                10,
            )),
        );
        let config = ConfigFs {
            projects: vec![
                project("ab", &["a", "b", "c"], Some("bundle.css")),
                project("ba", &["c", "b", "a"], Some("bundle.css")),
            ],
            ..ConfigFs::default()
        };
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        let projects = builder.capture_projects(&store).unwrap();
        assert!(
            projects
                .iter()
                .flat_map(|p| &p.sources)
                .all(|s| s.source.content().is_none())
        );
        assert!(Arc::ptr_eq(
            &projects[0].sources[0].contribution,
            &projects[1].sources[2].contribution
        ));
        for name in ["a", "b", "c"] {
            assert!(
                store
                    .capture(&root.path().join(name), SourceRole::Project)
                    .unwrap()
                    .1
                    .content()
                    .is_none()
            );
        }
        store.validate(1).unwrap();
    }

    impl CssOptimizer for MockOptimizer {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            Ok(css.to_string() + "_optimized")
        }

        fn validate(&self, _raw_css: &str) -> Result<(), GrimoireCssError> {
            Ok(())
        }
    }

    fn create_test_config() -> ConfigFs {
        ConfigFs::default()
    }

    #[test]
    fn test_cssbuilder_new() {
        let config = create_test_config();
        let current_dir = Path::new(".");
        let optimizer = MockOptimizer;

        let builder = CssBuilderFs::new(&config, current_dir, &optimizer);
        assert!(builder.is_ok());
    }

    #[test]
    fn test_cssbuilder_combine_spells_to_css() {
        let config = create_test_config();
        let current_dir = Path::new(".");
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, current_dir, &optimizer).unwrap();

        let spell = Spell::new_with_names(
            "display:grid",
            &config.shared_spells,
            &config.scrolls,
            &config.names,
            (0, 0),
            None,
        )
        .unwrap()
        .unwrap();

        let spells = vec![spell];

        let result = builder.css_builder.combine_spells_to_css_string(&spells);
        assert!(result.is_ok());

        let assembled_css = result.unwrap();
        assert_eq!(assembled_css, ".display\\:grid{display:grid;}");
    }

    #[test]
    fn test_cssbuilder_optimize_css() {
        let config = create_test_config();
        let current_dir = Path::new(".");
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, current_dir, &optimizer).unwrap();

        let raw_css = ".display\\:grid{display:grid;}";
        let result = builder.css_builder.optimize_css(raw_css);
        assert!(result.is_ok());

        let optimized_css = result.unwrap();
        assert_eq!(optimized_css, ".display\\:grid{display:grid;}_optimized");
    }

    #[test]
    fn test_compose_extra_css_is_raw_not_optimized() {
        let config = create_test_config();
        let current_dir = Path::new(".");
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, current_dir, &optimizer).unwrap();

        let raw = builder
            .compose_extra_css(&["display:grid".to_string()], &HashMap::new())
            .unwrap();
        // compose_extra_css returns raw CSS; optimization is the caller's responsibility.
        assert_eq!(raw, ".display\\:grid{display:grid;}");
    }

    #[test]
    fn test_compile_critical_css_shares_payload_across_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.html"), "<head></head>").unwrap();
        fs::write(root.path().join("b.html"), "<head></head>").unwrap();
        let mut config = create_test_config();
        config.critical = Some(vec![ConfigFsCritical {
            reset: false,
            file_to_inline_paths: vec!["a.html".to_string(), "b.html".to_string()],
            styles: Some(vec!["display:grid".to_string()]),
            css_custom_properties: None,
        }]);

        let current_dir = root.path();
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, current_dir, &optimizer).unwrap();

        let inputs = builder
            .resolve_critical_targets(&SourceStore::new(root.path()))
            .unwrap();
        let compiled = builder
            .compile_critical_css(&inputs, &HashMap::new())
            .unwrap();
        assert_eq!(compiled.len(), 2);
        assert!(Arc::ptr_eq(&compiled[0].1, &compiled[1].1));
        assert_eq!(
            compiled[0].1.as_ref(),
            ".display\\:grid{display:grid;}_optimized"
        );
    }

    #[test]
    fn same_builder_rediscovers_critical_membership_without_config_reload() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::create_dir(root.path().join("html")).unwrap();
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&serde_json::json!({
                "optimize":true,"projects":[],
                "critical":[{"fileToInlinePaths":["html/*.html"],"styles":["display:grid"]}]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(root.path().join("html/a.html"), "<head></head>").unwrap();
        let config = ConfigFs::load(root.path()).unwrap();
        let optimizer = MockOptimizer;
        let mut builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        builder.build().unwrap();
        assert!(
            fs::read_to_string(root.path().join("html/a.html"))
                .unwrap()
                .contains("data-grimoire-critical-css")
        );
        fs::remove_file(root.path().join("html/a.html")).unwrap();
        fs::write(root.path().join("html/b.html"), "<head></head>").unwrap();
        builder.build().unwrap();
        assert!(
            fs::read_to_string(root.path().join("html/b.html"))
                .unwrap()
                .contains("data-grimoire-critical-css")
        );
        assert_eq!(
            config.critical.as_ref().unwrap()[0].file_to_inline_paths,
            ["html/*.html"]
        );
    }

    fn project(name: &str, paths: &[&str], single: Option<&str>) -> crate::core::ConfigFsProject {
        crate::core::ConfigFsProject {
            project_name: name.into(),
            input_paths: paths.iter().map(|path| (*path).into()).collect(),
            exclude_implicit_inputs: false,
            output_dir_path: Some(format!("dist/{name}")),
            single_output_file_name: single.map(str::to_owned),
        }
    }

    #[cfg(unix)]
    #[test]
    fn captured_projects_share_canonical_order_and_keep_alias_output_names() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("a.txt"), "\"color:red\"").unwrap();
        fs::write(root.path().join("b.txt"), "\"color:blue\"").unwrap();
        fs::hard_link(root.path().join("a.txt"), root.path().join("hard.txt")).unwrap();
        symlink("a.txt", root.path().join("alias.txt")).unwrap();
        let mut config = create_test_config();
        config.projects = vec![
            project("ab", &["a.txt", "b.txt"], Some("bundle.css")),
            project("ba", &["b.txt", "a.txt"], Some("bundle.css")),
            project("multi", &["alias.txt", "a.txt", "hard.txt", "b.txt"], None),
        ];
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        CssBuilderFs::new(&config, root.path(), &optimizer)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("dist/ab/bundle.css")).unwrap(),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("dist/ba/bundle.css")).unwrap(),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        let mut names = fs::read_dir(root.path().join("dist/multi"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(
            names,
            ["alias.css", "b.css", "hard.css"].map(std::ffi::OsString::from)
        );
        assert_eq!(
            fs::read_to_string(root.path().join("dist/multi/alias.css")).unwrap(),
            ".color\\:red{color:red}"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("dist/multi/hard.css")).unwrap(),
            ".color\\:red{color:red}"
        );
    }

    #[test]
    fn project_raw_and_critical_consumers_share_captured_buffers() {
        let root = tempfile::tempdir().unwrap();
        let raw_path = root.path().join("raw.css");
        let html_path = root.path().join("page.html");
        fs::write(&raw_path, "/* 'color:red' */ .raw{display:block}").unwrap();
        let original = "<head></head><p class='color:blue'>";
        fs::write(&html_path, original).unwrap();
        let mut config = create_test_config();
        config.projects = vec![project(
            "main",
            &["raw.css", "page.html"],
            Some("bundle.css"),
        )];
        config.shared = Some(vec![crate::core::ConfigFsShared {
            reset: false,
            output_path: "dist/shared.css".into(),
            styles: Some(vec!["raw.css".into()]),
            css_custom_properties: None,
        }]);
        config.critical = Some(vec![ConfigFsCritical {
            reset: false,
            file_to_inline_paths: vec!["page.html".into()],
            styles: Some(vec!["raw.css".into()]),
            css_custom_properties: None,
        }]);
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        let store = SourceStore::new(root.path());
        let critical = builder.resolve_critical_targets(&store).unwrap();
        let (raw, html) = builder.capture_dependencies(&store, &critical).unwrap();
        let projects = builder.capture_projects(&store).unwrap();
        store.validate(1).unwrap();
        assert!(
            projects[0]
                .sources
                .iter()
                .all(|entry| entry.source.content().is_none())
        );
        let (_, raw_view) = store.capture(&raw_path, SourceRole::Project).unwrap();
        let (_, html_view) = store.capture(&html_path, SourceRole::Project).unwrap();
        assert!(Arc::ptr_eq(
            raw_view.content().unwrap(),
            raw[&raw_path].content().unwrap()
        ));
        assert!(Arc::ptr_eq(
            html_view.content().unwrap(),
            html[&html_path].content().unwrap()
        ));
        builder.build().unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("dist/main/bundle.css")).unwrap(),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
            ".raw{display:block}"
        );
        assert_eq!(
            fs::read_to_string(&html_path).unwrap(),
            "<head><style data-grimoire-critical-css>.raw{display:block}</style></head><p class='color:blue'>"
        );
        assert_eq!(
            html[&html_path].content().unwrap().as_str(),
            original,
            "retained earlier-attempt text must stay immutable after another build"
        );
    }

    // The actual project/config/animation consumers all use the same
    // metadata admission boundary, before generated artifact writes.
    #[test]
    fn directory_metadata_failures_preserve_all_artifacts_and_release_admission() {
        use crate::core::metadata_budget::MetadataBudget;
        for boundary in [
            "project",
            "project-glob",
            "critical-glob",
            "external-config",
            "animation",
        ] {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
            fs::create_dir(root.path().join("inputs")).unwrap();
            fs::write(root.path().join("inputs/first.txt"), "\"color:red\"").unwrap();
            fs::write(root.path().join("page.html"), "<head></head>").unwrap();
            fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
            let config_path = root.path().join("grimoire/config/grimoire.config.json");
            fs::write(&config_path, serde_json::to_vec(&serde_json::json!({
                "optimize":true,
                "projects":[{"projectName":"main","inputPaths":[if boundary == "project-glob" { "inputs/*.txt" } else if boundary == "critical-glob" { "inputs/first.txt" } else { "inputs" }],"output":"dist/main.css"}],
                "shared":[{"output":"dist/shared.css","styles":["color:blue"]}],
                "critical":[{"fileToInlinePaths":[if boundary == "critical-glob" { "inputs/*.html" } else { "page.html" }],"styles":["display:grid"]}]
            })).unwrap()).unwrap();
            let directory = match boundary {
                "project" | "project-glob" | "critical-glob" => root.path().join("inputs"),
                "external-config" => root.path().join("grimoire/config"),
                _ => {
                    let path = root.path().join("grimoire/animations");
                    fs::create_dir(&path).unwrap();
                    path
                }
            };
            for index in 0..64 {
                fs::write(directory.join(format!("entry-{index:03}.txt")), "").unwrap();
            }
            fs::create_dir(root.path().join("dist")).unwrap();
            let outputs = [
                root.path().join("dist/main.css"),
                root.path().join("dist/shared.css"),
                root.path().join("page.html"),
            ];
            for output in &outputs {
                fs::write(output, "sentinel").unwrap();
            }
            let original_config = fs::read(&config_path).unwrap();
            let budget = Arc::new(MetadataBudget::new(4096));
            let store = SourceStore::with_metadata_budget(root.path(), &budget);
            let result = (|| {
                let optimizer = crate::infrastructure::LightningCssOptimizer::for_build(
                    root.path(),
                    &store,
                    true,
                )?;
                let config = ConfigFs::load_with_store(root.path(), &store)?;
                CssBuilderFs::new(&config, root.path(), &optimizer)?.build_with_store(&store)
            })();
            assert!(
                matches!(
                    result,
                    Err(GrimoireCssError::ResourceLimit {
                        resource: "discovery metadata bytes",
                        limit: 4096,
                        ..
                    })
                ),
                "{boundary}: {result:?}"
            );
            for output in outputs {
                assert_eq!(
                    fs::read_to_string(output).unwrap(),
                    "sentinel",
                    "{boundary}"
                );
            }
            assert_eq!(
                fs::read(&config_path).unwrap(),
                original_config,
                "{boundary}"
            );
            // The surviving store legitimately retains admitted config/browser
            // locations. Drop that attempt before checking a full refund.
            drop(store);
            budget.reservation().grow(4096).unwrap();
        }
    }

    #[test]
    fn capture_failures_preserve_every_existing_artifact_before_generation() {
        for failure in [
            "missing-project",
            "invalid-project",
            "invalid-raw",
            "invalid-html",
        ] {
            let root = tempfile::tempdir().unwrap();
            fs::write(root.path().join("good.txt"), "\"color:red\"").unwrap();
            fs::write(root.path().join("second.txt"), "\"color:blue\"").unwrap();
            fs::write(root.path().join("raw.css"), ".raw{display:block}").unwrap();
            fs::write(root.path().join("page.html"), "<head></head>").unwrap();
            let mut config = create_test_config();
            config.projects = vec![
                project("first", &["good.txt"], Some("bundle.css")),
                project("second", &["second.txt"], Some("bundle.css")),
            ];
            config.shared = Some(vec![crate::core::ConfigFsShared {
                reset: false,
                output_path: "dist/shared.css".into(),
                styles: Some(vec!["raw.css".into()]),
                css_custom_properties: None,
            }]);
            config.critical = Some(vec![ConfigFsCritical {
                reset: false,
                file_to_inline_paths: vec!["page.html".into()],
                styles: Some(vec!["color:red".into()]),
                css_custom_properties: None,
            }]);
            for path in [
                "dist/first/bundle.css",
                "dist/second/bundle.css",
                "dist/shared.css",
            ] {
                fs::create_dir_all(root.path().join(path).parent().unwrap()).unwrap();
                fs::write(root.path().join(path), format!("ORIGINAL:{path}")).unwrap();
            }
            match failure {
                "missing-project" => fs::remove_file(root.path().join("second.txt")).unwrap(),
                "invalid-project" => fs::write(root.path().join("second.txt"), [0xff]).unwrap(),
                "invalid-raw" => fs::write(root.path().join("raw.css"), [0xff]).unwrap(),
                "invalid-html" => fs::write(root.path().join("page.html"), [0xff]).unwrap(),
                _ => unreachable!(),
            }
            let original_html = fs::read(root.path().join("page.html")).unwrap();
            let optimizer =
                crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
            let error = CssBuilderFs::new(&config, root.path(), &optimizer)
                .unwrap()
                .build()
                .unwrap_err();
            assert!(
                matches!(error, GrimoireCssError::Io(_)),
                "{failure}: {error}"
            );
            for path in [
                "dist/first/bundle.css",
                "dist/second/bundle.css",
                "dist/shared.css",
            ] {
                assert_eq!(
                    fs::read_to_string(root.path().join(path)).unwrap(),
                    format!("ORIGINAL:{path}"),
                    "{failure}"
                );
            }
            assert_eq!(
                fs::read(root.path().join("page.html")).unwrap(),
                original_html
            );
        }
    }

    #[test]
    fn reused_builder_captures_a_fresh_attempt_after_source_edit() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("input.txt"), "\"color:red\"").unwrap();
        let mut config = create_test_config();
        config.projects = vec![project("main", &["input.txt"], Some("bundle.css"))];
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        builder.build().unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("dist/main/bundle.css")).unwrap(),
            ".color\\:red{color:red}"
        );
        fs::write(root.path().join("input.txt"), "\"color:blue\"").unwrap();
        builder.build().unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("dist/main/bundle.css")).unwrap(),
            ".color\\:blue{color:#00f}"
        );
    }

    #[test]
    fn test_parse_jobs_defaults_and_validation() {
        assert_eq!(CssBuilderFs::parse_jobs("1").unwrap(), 1);
        assert_eq!(CssBuilderFs::parse_jobs("  4 ").unwrap(), 4);
        assert!(CssBuilderFs::parse_jobs("0").is_err());
        assert!(CssBuilderFs::parse_jobs("-1").is_err());
        assert!(CssBuilderFs::parse_jobs("abc").is_err());
    }
    #[test]
    fn candidate_critical_spans_use_the_shared_prepared_html_with_all_priorities() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("page.html");
        let original = "<head><style data-grimoire-critical-css>very_long_old_style_padding</style></head><p class='color:red color:red' className='color:blue'>🧙 'color:green'";
        fs::write(&path, original).unwrap();
        let store = SourceStore::new(root.path());
        let (_, source) = store.capture(&path, SourceRole::CriticalHtml).unwrap();
        let config = ConfigFs::default();
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        let inputs = HashMap::from([(path.clone(), source)]);
        let prepared = builder
            .prepare_critical_html(&[(path.clone(), Arc::from("a{display:grid}"))], &inputs)
            .unwrap();
        assert_eq!(prepared.artifacts.len(), 1);
        let (candidate, contribution) = prepared.index.get(&path).unwrap();
        let text = candidate.content().unwrap().as_str();
        assert_eq!(
            prepared.artifacts[0].text().as_ptr(),
            text.as_ptr(),
            "one physical HTML allocation"
        );
        assert_ne!(text.find("color:blue"), original.find("color:blue"));
        let expected = [
            ("color:blue", 0),
            ("color:red", 1),
            ("color:red", 1),
            ("color:green", 2),
        ];
        assert_eq!(
            contribution
                .occurrences
                .iter()
                .map(|o| (o.token.as_ref(), o.priority))
                .collect::<Vec<_>>(),
            expected
        );
        for occurrence in &contribution.occurrences {
            assert_eq!(
                &text[occurrence.span.0..occurrence.span.0 + occurrence.span.1],
                occurrence.token.as_ref()
            );
        }
        assert_eq!(
            contribution.occurrences[0].span,
            (text.find("color:blue").unwrap(), 10)
        );
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            original,
            "candidate preparation has no publication side effect"
        );
    }

    #[test]
    fn exact_current_block_proof_preserves_head_eof_and_multiple_block_semantics() {
        let root = tempfile::tempdir().unwrap();
        let config = ConfigFs::default();
        let optimizer = MockOptimizer;
        let builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
        let block = "<style data-grimoire-critical-css>a{color:red}</style>";
        let cases = [
            (format!("<head>{block}</head>"), true),
            (format!("no-head{block}"), true),
            (format!("<head>{block}</head>tail"), true),
            (format!("<head>{block}x</head>"), false),
            (format!("<head>{block}</head><head></head>"), false),
            (format!("</head>{block}"), false),
            (format!("{block}{block}"), false),
            (
                "<head><style data-grimoire-critical-css>a{color:blue}</style></head>".into(),
                false,
            ),
        ];
        for (text, current) in cases {
            assert_eq!(
                builder.critical_is_current(&text, "a{color:red}"),
                current,
                "{text}"
            );
            let path = root.path().join("page.html");
            let source = Arc::new(
                SourceFile::new(Some(path.clone()), "page.html".into(), text.clone()).unwrap(),
            );
            let prepared = builder
                .prepare_critical_html(
                    &[(path.clone(), Arc::from("a{color:red}"))],
                    &HashMap::from([(path.clone(), source.clone())]),
                )
                .unwrap();
            if current {
                assert!(prepared.artifacts.is_empty());
                assert!(Arc::ptr_eq(&prepared.index[&path].0, &source));
            } else {
                assert_eq!(prepared.artifacts.len(), 1);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn failed_actual_publication_preserves_previous_committed_critical_index() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        struct PermissionOptimizer<'a> {
            armed: &'a AtomicBool,
            directory: &'a Path,
        }
        impl CssOptimizer for PermissionOptimizer<'_> {
            fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
                if self.armed.load(Ordering::Acquire) {
                    fs::set_permissions(self.directory, fs::Permissions::from_mode(0o500))?;
                }
                Ok(css.to_owned())
            }
            fn validate(&self, _css: &str) -> Result<(), GrimoireCssError> {
                Ok(())
            }
        }
        let root = tempfile::tempdir().unwrap();
        let pages = root.path().join("pages");
        fs::create_dir(&pages).unwrap();
        let path = pages.join("page.html");
        fs::write(&path, "<head></head><p class='color:red'>").unwrap();
        let config = ConfigFs {
            projects: Vec::new(),
            lock: Some(false),
            critical: Some(vec![ConfigFsCritical {
                reset: false,
                file_to_inline_paths: vec!["pages/page.html".into()],
                styles: Some(vec!["display:grid".into()]),
                css_custom_properties: None,
            }]),
            ..ConfigFs::default()
        };
        let armed = AtomicBool::new(false);
        let optimizer = PermissionOptimizer {
            armed: &armed,
            directory: &pages,
        };
        let mut builder = FsBuildContext::new(config, None);
        builder
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap();
        let previous = builder.critical_index[&path].clone();
        let edit = format!("🧙\n{}", fs::read_to_string(&path).unwrap());
        fs::write(&path, &edit).unwrap();
        armed.store(true, Ordering::Release);
        let result =
            builder.build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()));
        fs::set_permissions(&pages, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            matches!(result, Err(GrimoireCssError::Io(ref error)) if error.kind() == std::io::ErrorKind::PermissionDenied),
            "{result:?}"
        );
        assert!(Arc::ptr_eq(&builder.critical_index[&path].0, &previous.0));
        assert!(Arc::ptr_eq(&builder.critical_index[&path].1, &previous.1));
        assert_eq!(fs::read_to_string(&path).unwrap(), edit);
        armed.store(false, Ordering::Release);
        builder
            .build_with_store(root.path(), &optimizer, &SourceStore::new(root.path()))
            .unwrap();
        let current = &builder.critical_index[&path];
        assert!(!Arc::ptr_eq(&current.0, &previous.0));
        assert_eq!(current.0.content().unwrap().as_str(), edit);
        assert_eq!(
            current.1.occurrences[0].span,
            (edit.find("color:red").unwrap(), 9)
        );
    }
    #[test]
    fn critical_literal_ranges_preserve_first_close_and_nonoverlap() {
        let open = "<style data-grimoire-critical-css>";
        let close = "</style>";
        let regex =
            regex::Regex::new(r"(?s)<style data-grimoire-critical-css>.*?</style>").unwrap();
        let cases = [
            "",
            "text🌍",
            open,
            close,
            "<style data-grimoire-critical-css >x</style>",
            "<style DATA-grimoire-critical-css>x</style>",
            "<style data-grimoire-critical-css>x</STYLE>",
            "<style data-grimoire-critical-css>α\nβ</style>",
            "<style data-grimoire-critical-css><style data-grimoire-critical-css>x</style>z</style>",
            "<style data-grimoire-critical-css>α</style><style data-grimoire-critical-css>β</style>",
        ];
        assert_eq!(
            critical_blocks(&format!("{open}α{close}{open}β{close}")).collect::<Vec<_>>(),
            vec![
                0..open.len() + 2 + close.len(),
                open.len() + 2 + close.len()..2 * (open.len() + 2 + close.len())
            ]
        );
        for first in cases {
            for second in cases {
                let text = format!("前{first}{second}後");
                let expected: Vec<_> = regex.find_iter(&text).map(|m| m.range()).collect();
                assert_eq!(
                    critical_blocks(&text).collect::<Vec<_>>(),
                    expected,
                    "{text:?}"
                );
            }
        }
    }

    std::thread_local! {
        /// The job count that `jobs_from_env` returns on this thread instead of reading
        /// `GRIMOIRE_CSS_JOBS`, which is shared by every test of the process.
        pub(super) static JOBS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
        /// The look-ahead of builds that start on this thread instead of `LOOKAHEAD_BYTES`.
        pub(super) static LOOKAHEAD: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    /// The outcome of one build with its own capture budget.
    struct BudgetBuild {
        result: Result<(), String>,
        /// Every file below `dist`, by path.
        css: std::collections::BTreeMap<PathBuf, Vec<u8>>,
        summary: crate::core::build_summary::BuildSummary,
        retained: (usize, usize),
        peak_files: usize,
        peak_bytes: usize,
    }

    fn output_files(directory: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let mut pending = vec![directory.to_owned()];
        while let Some(directory) = pending.pop() {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    files.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    /// Builds `config` with a new store over `budget`, with `jobs` file jobs (`None`: the
    /// default, the pool limit).
    fn build_with_budget(
        root: &Path,
        config: &ConfigFs,
        budget: crate::core::capture_budget::CaptureBudget,
        jobs: Option<usize>,
    ) -> BudgetBuild {
        let budget = Arc::new(budget);
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let outputs = root.join("dist");
        let _ = fs::remove_dir_all(&outputs);
        JOBS.set(jobs);
        let mut builder = CssBuilderFs::new(config, root, &optimizer).unwrap();
        let result = builder
            .build_with_store(&SourceStore::with_budget(root, &budget))
            .map_err(|error| match &error {
                GrimoireCssError::ResourceLimit { .. } => {
                    format!("{error} in {}", error_path(&error).display())
                }
                _ => error.to_string(),
            });
        JOBS.set(None);
        BudgetBuild {
            result,
            css: output_files(&outputs),
            summary: builder.summary.clone(),
            retained: budget.retained(),
            peak_files: budget.peak_files(),
            peak_bytes: budget.peak_bytes(),
        }
    }

    /// Builds with one job, then with the default job count until a build holds more captured
    /// files at one time than the one-job build (other tests may hold every permit for a while).
    /// Every default build must equal the one-job build. Returns the one-job build.
    fn assert_default_jobs_equal_one_job(
        root: &Path,
        config: &ConfigFs,
        budget: impl Fn() -> crate::core::capture_budget::CaptureBudget,
    ) -> BudgetBuild {
        let one = build_with_budget(root, config, budget(), Some(1));
        for _ in 0..200 {
            let default = build_with_budget(root, config, budget(), None);
            assert_eq!(default.result, one.result);
            assert!(default.css == one.css, "outputs differ");
            assert_eq!(default.summary, one.summary);
            assert_eq!(default.retained, one.retained);
            if default.peak_files > one.peak_files {
                return one;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no build prepared files ahead of the merge");
    }

    /// Twelve project files of one size; file 3 also has a token that the build skips with a
    /// warning. Returns the root, the config, the file names and the size of one file.
    fn equal_files() -> (tempfile::TempDir, ConfigFs, Vec<String>, usize) {
        let (root, config, names) = listed_files(12);
        for (i, name) in names.iter().enumerate() {
            let skipped = if i == 3 {
                "tablet__gap:4px"
            } else {
                "display:grid"
            };
            fs::write(
                root.path().join(name),
                format!("<p class=\"color:red padding:{i:02}px {skipped}\">"),
            )
            .unwrap();
        }
        let size = fs::metadata(root.path().join(&names[0])).unwrap().len() as usize;
        (root, config, names, size)
    }

    // A build with fewer outputs than the minimum prepares them on the calling thread.
    #[test]
    fn few_outputs_are_prepared_on_one_thread() {
        assert_eq!(output_jobs(PARALLEL_OUTPUT_MINIMUM - 1, 7), 1);
        assert_eq!(output_jobs(PARALLEL_OUTPUT_MINIMUM, 7), 7);
        assert_eq!(output_jobs(5_000, 3), 3);
    }

    // Outputs are prepared on several threads by unit: each page of a per-page project and each
    // bundle. Outputs, warnings and reports keep the order of one job.
    #[test]
    fn outputs_prepared_by_unit_equal_one_job() {
        let (root, mut config, names, _) = equal_files();
        for (i, name) in names.iter().enumerate() {
            fs::write(
                root.path().join(name),
                format!("<p class=\"color:red padding:{i:02}px tablet__gap:{i}px\">"),
            )
            .unwrap();
        }
        let listed: Vec<&str> = names.iter().map(String::as_str).collect();
        config.projects = vec![
            project("pages", &listed[..8], None),
            project("bundle", &listed[4..], Some("bundle.css")),
            project("more", &listed[8..], None),
        ];
        let budget = || crate::core::capture_budget::CaptureBudget::new(1 << 24, 1_000);
        let one = build_with_budget(root.path(), &config, budget(), Some(1));
        assert_eq!(one.result, Ok(()));
        assert_eq!(one.css.len(), 13);
        assert_eq!(one.summary.spell_warnings.len(), 20);
        for _ in 0..20 {
            let default = build_with_budget(root.path(), &config, budget(), None);
            assert_eq!(default.result, one.result);
            assert!(default.css == one.css, "outputs differ");
            assert_eq!(default.summary, one.summary);
        }
    }

    // The files fit the capture budget one at a time but not all at once. A build with several
    // file jobs prepares files ahead, meets the exhausted budget, and continues as one job: it
    // succeeds with the one-job outputs, warnings and retained charge.
    #[test]
    fn preparation_ahead_over_the_capture_bytes_continues_as_one_job() {
        let (root, config, _, size) = equal_files();
        let one = assert_default_jobs_equal_one_job(root.path(), &config, || {
            crate::core::capture_budget::CaptureBudget::new(3 * size, 1_000)
        });
        assert_eq!(one.result, Ok(()));
        assert_eq!(one.peak_files, 1);
        assert!(!one.summary.spell_warnings.is_empty());
    }

    // The same with the file count of the capture budget.
    #[test]
    fn preparation_ahead_over_the_captured_files_continues_as_one_job() {
        let (root, config, _, _) = equal_files();
        let one = assert_default_jobs_equal_one_job(root.path(), &config, || {
            crate::core::capture_budget::CaptureBudget::new(1 << 20, 3)
        });
        assert_eq!(one.result, Ok(()));
        assert_eq!(one.peak_files, 1);
    }

    // A file larger than the whole capture budget fails the build with the error that one job
    // reports, although lower files exhaust the budget first when they are prepared ahead.
    #[test]
    fn file_above_the_capture_budget_fails_as_with_one_job() {
        let (root, config, names, size) = equal_files();
        fs::write(
            root.path().join(&names[5]),
            format!("<p class=\"color:red\">{}", " ".repeat(4 * size)),
        )
        .unwrap();
        let one = assert_default_jobs_equal_one_job(root.path(), &config, || {
            crate::core::capture_budget::CaptureBudget::new(3 * size, 1_000)
        });
        let error = one.result.unwrap_err();
        assert!(error.contains("captured content bytes"), "{error}");
        assert!(error.ends_with(names[5].as_str()), "{error}");
    }

    // When the merge meets a slot whose preparation exhausted the capture budget, the files
    // prepared ahead of it, a failed scan included, leave the store and the budget: the budget
    // then holds only the text of the current file, as one job does at that point.
    #[test]
    fn switch_to_one_job_releases_every_file_prepared_ahead() {
        let (root, _, names) = listed_files(4);
        let too_long = format!(
            "<p class=\"{}\">",
            "a".repeat(crate::core::input_limits::MAX_TOKEN_BYTES + 1)
        );
        fs::write(root.path().join(&names[2]), &too_long).unwrap();
        let paths: Vec<SourcePath> = names
            .iter()
            .map(|name| {
                let path = root.path().join(name);
                SourcePath {
                    canonical: fs::canonicalize(&path).unwrap(),
                    path,
                    literal: true,
                    missing: false,
                }
            })
            .collect();
        let budget = Arc::new(crate::core::capture_budget::CaptureBudget::new(1 << 20, 3));
        let store = SourceStore::with_budget(root.path(), &budget);
        let recognition = crate::core::parser::Parser::new();
        let mut index = FileIndex::new();
        index.use_registry(&recognition);
        // Higher files are prepared first and fill the budget; the lowest one then fails.
        let mut slots: Vec<_> = paths[1..]
            .iter()
            .map(|path| Some(prepare_file(&store, &index, path, &recognition, None)))
            .collect();
        assert!(matches!(
            slots[1],
            Some(Err(GrimoireCssError::ResourceLimit {
                resource: "token bytes",
                ..
            }))
        ));
        let first = prepare_file(&store, &index, &paths[0], &recognition, None);
        assert!(
            matches!(&first, Err(error) if crate::core::capture_budget::is_exhausted(error)),
            "{:?}",
            first.as_ref().err()
        );
        slots.insert(0, Some(first));
        let mut prepared = Some(PreparedFiles {
            order: vec![Some(0), Some(1), Some(2), Some(3)],
            paths: paths.iter().collect(),
            slots,
            unprepared: 4,
            cursor: 0,
            jobs: 2,
            lookahead: usize::MAX,
        });
        let file = next_prepared_file(&mut prepared, &store, &index, &paths[0], &recognition, None)
            .unwrap();
        assert!(prepared.is_none());
        let first_size = fs::metadata(&paths[0].path).unwrap().len() as usize;
        assert_eq!(budget.retained(), (first_size, 1));
        for path in &paths[1..] {
            assert!(!store.has_captured_path(&path.path).unwrap());
        }
        assert_eq!(
            file.source.content().unwrap().as_str(),
            fs::read_to_string(&paths[0].path).unwrap()
        );
    }

    /// `count` listed project files of `size` bytes each.
    fn sized_files(count: usize, size: usize) -> (tempfile::TempDir, ConfigFs, Vec<String>) {
        let (root, config, names) = listed_files(count);
        for (i, name) in names.iter().enumerate() {
            let head = format!("<p class=\"color:red padding:{i}px\">");
            let padding = " ".repeat(size - head.len());
            fs::write(root.path().join(name), head + &padding).unwrap();
        }
        (root, config, names)
    }

    /// Runs `check` with builds on this thread preparing at most `bytes` ahead of the merge.
    fn with_lookahead<R>(bytes: usize, check: impl FnOnce() -> R) -> R {
        LOOKAHEAD.set(Some(bytes));
        let result = check();
        LOOKAHEAD.set(None);
        result
    }

    // The project text is twelve look-aheads. Files prepared ahead of the merge never hold more
    // than the look-ahead plus one file per thread and the file being merged, and a build that
    // prepares on several threads holds several files at once.
    #[test]
    fn preparation_ahead_stays_within_the_lookahead() {
        const SIZE: usize = 4096;
        let limit = crate::core::build_workers::WorkerPermit::limit();
        if limit < 2 {
            return;
        }
        let (root, config, _) = sized_files(48, SIZE);
        let budget = || crate::core::capture_budget::CaptureBudget::new(1 << 30, 10_000);
        with_lookahead(4 * SIZE, || {
            let one = build_with_budget(root.path(), &config, budget(), Some(1));
            assert_eq!(one.result, Ok(()));
            assert_eq!((one.peak_files, one.peak_bytes), (1, SIZE));
            let bound = 4 * SIZE + (limit + 1) * SIZE;
            for _ in 0..50 {
                let default = build_with_budget(root.path(), &config, budget(), None);
                assert_eq!(default.result, one.result);
                assert!(default.css == one.css, "outputs differ");
                assert!(
                    default.peak_bytes <= bound,
                    "{} bytes live, bound {bound}",
                    default.peak_bytes
                );
                if default.peak_files >= 2 {
                    return;
                }
            }
            panic!("no build prepared files ahead of the merge");
        });
    }

    // Each file gets one slot, taken by its first path; another path of the same file gets none,
    // so no two threads read one file. A repeated path takes its file's slot.
    #[cfg(unix)]
    #[test]
    fn prepared_slots_are_numbered_by_file() {
        let (root, _, names) = listed_files(9);
        std::os::unix::fs::symlink(&names[1], root.path().join("alias.txt")).unwrap();
        let source = |name: &str| {
            let path = root.path().join(name);
            SourcePath {
                canonical: fs::canonicalize(&path).unwrap(),
                path,
                literal: true,
                missing: false,
            }
        };
        let mut first: Vec<SourcePath> = names.iter().map(|name| source(name)).collect();
        first.push(source("alias.txt"));
        let second = vec![source(&names[1]), source("alias.txt")];
        let membership = vec![first, second];
        let prepared = PreparedFiles::new(&membership, 4, lookahead_bytes()).unwrap();
        assert_eq!(prepared.paths.len(), 9);
        let mut expected: Vec<Option<usize>> = (0..9).map(Some).collect();
        expected.extend([None, Some(1), None]);
        assert_eq!(prepared.order, expected);
    }

    // A later portion meets a path that an earlier portion merged, in a second project, and a
    // symlink alias of a merged file, whose output is named by the alias. Both build as with one
    // job.
    #[cfg(unix)]
    #[test]
    fn later_portion_with_repeated_and_aliased_paths_builds_as_one_job() {
        const SIZE: usize = 1024;
        let (root, mut config, names) = sized_files(24, SIZE);
        std::os::unix::fs::symlink(&names[2], root.path().join("alias.txt")).unwrap();
        config.projects.push(project(
            "again",
            &[&names[0], &names[1], "alias.txt", &names[23]],
            None,
        ));
        let one = with_lookahead(3 * SIZE, || {
            assert_default_jobs_equal_one_job(root.path(), &config, || {
                crate::core::capture_budget::CaptureBudget::new(1 << 30, 10_000)
            })
        });
        assert_eq!(one.result, Ok(()));
        // One output per file of the second project, named by its path.
        let names: Vec<_> = one
            .css
            .keys()
            .map(|path| path.strip_prefix(root.path()).unwrap().to_owned())
            .collect();
        assert!(
            names.contains(&PathBuf::from("dist/again/alias.css")),
            "{names:?}"
        );
        assert_eq!(names.len(), 5, "{names:?}");
    }

    // A file in a later portion fails its scan. The build reports that file's error, as one
    // job does.
    #[test]
    fn failure_in_a_later_portion_is_reported_as_with_one_job() {
        const SIZE: usize = 1024;
        let (root, config, names) = sized_files(24, SIZE);
        fs::write(
            root.path().join(&names[15]),
            format!(
                "<p class=\"{}\">",
                "a".repeat(crate::core::input_limits::MAX_TOKEN_BYTES + 1)
            ),
        )
        .unwrap();
        let one = with_lookahead(3 * SIZE, || {
            assert_default_jobs_equal_one_job(root.path(), &config, || {
                crate::core::capture_budget::CaptureBudget::new(1 << 30, 10_000)
            })
        });
        let error = one.result.unwrap_err();
        assert!(error.contains("token bytes"), "{error}");
        assert!(error.ends_with(names[15].as_str()), "{error}");
    }

    // A large file in a later portion fits the capture budget alone, as one job holds it, but
    // not with the files prepared next to it. The build continues as one job from there.
    #[test]
    fn capture_budget_exhausted_in_a_later_portion_continues_as_one_job() {
        const SIZE: usize = 1024;
        let (root, config, names) = sized_files(24, SIZE);
        fs::write(
            root.path().join(&names[16]),
            format!("<p class=\"color:red\">{}", " ".repeat(7 * SIZE - 30)),
        )
        .unwrap();
        let one = with_lookahead(2 * SIZE, || {
            assert_default_jobs_equal_one_job(root.path(), &config, || {
                crate::core::capture_budget::CaptureBudget::new(7 * SIZE, 10_000)
            })
        });
        assert_eq!(one.result, Ok(()));
        assert_eq!(one.peak_files, 1);
    }

    /// Counts the threads that run file preparation at the same time, in the whole process.
    pub(super) struct PreparingThread;
    static PREPARING: AtomicUsize = AtomicUsize::new(0);
    static PEAK_PREPARING: AtomicUsize = AtomicUsize::new(0);

    /// The cancellation flag of a build that a test cancels when the build starts preparation.
    static CANCEL_IN_PREPARATION: std::sync::Mutex<Option<Arc<std::sync::atomic::AtomicBool>>> =
        std::sync::Mutex::new(None);

    impl PreparingThread {
        pub(super) fn enter(cancel: Option<&crate::core::cancellation::BuildCancellation>) -> Self {
            let now = PREPARING.fetch_add(1, Ordering::AcqRel) + 1;
            PEAK_PREPARING.fetch_max(now, Ordering::AcqRel);
            if let Some(cancel) = cancel {
                let mut armed = CANCEL_IN_PREPARATION.lock().unwrap();
                if armed
                    .as_ref()
                    .is_some_and(|flag| Arc::ptr_eq(flag, &cancel.signal_flag()))
                {
                    *armed = None;
                    cancel.cancel();
                }
            }
            Self
        }
    }

    impl Drop for PreparingThread {
        fn drop(&mut self) {
            PREPARING.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// A project of `count` text files in one listed order. Returns the root and the paths.
    fn listed_files(count: usize) -> (tempfile::TempDir, ConfigFs, Vec<String>) {
        let root = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..count).map(|i| format!("f{i:02}.txt")).collect();
        for (i, name) in names.iter().enumerate() {
            fs::write(
                root.path().join(name),
                format!("<p class=\"color:red padding:{i}px\">"),
            )
            .unwrap();
        }
        let mut config = create_test_config();
        let listed: Vec<&str> = names.iter().map(String::as_str).collect();
        config.projects = vec![project("listed", &listed, Some("bundle.css"))];
        (root, config, names)
    }

    fn build_error(root: &Path, config: &ConfigFs) -> GrimoireCssError {
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        CssBuilderFs::new(config, root, &optimizer)
            .unwrap()
            .build()
            .unwrap_err()
    }

    fn error_path(error: &GrimoireCssError) -> PathBuf {
        error
            .source()
            .and_then(|source| source.path())
            .unwrap_or_else(|| panic!("error without a source path: {error}"))
            .to_owned()
    }

    // Preparation runs ahead of the merge; the build still reports the first failure in path
    // order, whichever thread fails first.
    #[test]
    fn parallel_preparation_reports_the_first_failed_file_in_path_order() {
        let too_long = format!(
            "<p class=\"{}\">",
            "a".repeat(crate::core::input_limits::MAX_TOKEN_BYTES + 1)
        );
        for (first, second) in [(10, 30), (2, 39), (37, 38)] {
            let (root, config, names) = listed_files(40);
            fs::write(root.path().join(&names[first]), &too_long).unwrap();
            fs::write(root.path().join(&names[second]), &too_long).unwrap();
            let error = build_error(root.path(), &config);
            assert!(
                matches!(error, GrimoireCssError::ResourceLimit { .. }),
                "{error}"
            );
            assert_eq!(
                error_path(&error).file_name().unwrap(),
                names[first].as_str()
            );
        }
    }

    // The merge error of an earlier file wins over a preparation failure of a later file.
    #[test]
    fn later_preparation_failure_does_not_hide_an_earlier_merge_error() {
        let (root, config, names) = listed_files(40);
        fs::write(root.path().join(&names[5]), "<p class='color:red]'>").unwrap();
        fs::write(
            root.path().join(&names[6]),
            format!(
                "<p class=\"{}\">",
                "a".repeat(crate::core::input_limits::MAX_TOKEN_BYTES + 1)
            ),
        )
        .unwrap();
        let error = build_error(root.path(), &config);
        assert!(
            !matches!(error, GrimoireCssError::ResourceLimit { .. }),
            "{error}"
        );
        assert!(error.to_string().contains("red]"), "{error}");
        assert_eq!(error_path(&error).file_name().unwrap(), names[5].as_str());
    }

    #[test]
    fn file_preparation_threads_stay_within_the_worker_budget_and_release_permits() {
        let limit = crate::core::build_workers::WorkerPermit::limit();
        let (root, config, _) = listed_files(64);
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let expected = {
            let builder = CssBuilderFs::new(&config, root.path(), &optimizer).unwrap();
            let mut builder = builder;
            builder.build().unwrap();
            fs::read(root.path().join("dist/listed/bundle.css")).unwrap()
        };
        // Other tests take permits too, so a build may stay on one thread; retry until one
        // build prepares on several threads.
        for _ in 0..50 {
            if PEAK_PREPARING.load(Ordering::Acquire) >= limit.min(2) {
                break;
            }
            CssBuilderFs::new(&config, root.path(), &optimizer)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(
                fs::read(root.path().join("dist/listed/bundle.css")).unwrap(),
                expected
            );
        }
        let peak = PEAK_PREPARING.load(Ordering::Acquire);
        assert!(peak >= limit.min(2), "no build prepared files in parallel");
        assert!(peak <= limit, "{peak} preparing threads, limit {limit}");
        // Every permit returns to the pool: collect all of them before a deadline.
        let _serial = crate::core::build_workers::TEST_ALL_SLOTS.lock().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut held = Vec::new();
        while held.len() < limit && std::time::Instant::now() < deadline {
            match crate::core::build_workers::WorkerPermit::try_acquire().unwrap() {
                Some(permit) => held.push(permit),
                None => std::thread::yield_now(),
            }
        }
        assert_eq!(held.len(), limit);
    }

    // A retained session cancelled while several threads prepare its files returns `Cancelled`,
    // keeps the published output, and builds the edit on the next request.
    #[test]
    fn retained_session_cancelled_during_parallel_preparation_stays_reusable() {
        let (root, mut config, names) = listed_files(48);
        config.lock = Some(false);
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let mut context = FsBuildContext::new(
            config,
            Some(super::super::generation_cache::GenerationCache::shared()),
        );
        let store = SourceStore::new(root.path());
        context
            .build_with_store(root.path(), &optimizer, &store)
            .unwrap();
        let output = root.path().join("dist/listed/bundle.css");
        let paths: Vec<PathBuf> = names.iter().map(|name| root.path().join(name)).collect();
        // Other tests take permits too, so an attempt may prepare on one thread and finish;
        // each attempt edits every file so preparation scans them again.
        let mut cancelled = false;
        for attempt in 0..50 {
            let previous = fs::read(&output).unwrap();
            for (i, path) in paths.iter().enumerate() {
                fs::write(
                    path,
                    format!("<p class=\"margin:{attempt}px padding:{i}px\">"),
                )
                .unwrap();
            }
            let next = store.fork_changed(&paths).unwrap();
            let cancel = crate::core::cancellation::BuildCancellation::default();
            *CANCEL_IN_PREPARATION.lock().unwrap() = Some(cancel.signal_flag());
            let result =
                context.build_with_store_cancellable(root.path(), &optimizer, &next, &cancel);
            let armed = CANCEL_IN_PREPARATION.lock().unwrap().take();
            if armed.is_none() {
                assert!(matches!(result, Err(GrimoireCssError::Cancelled)));
                assert_eq!(fs::read(&output).unwrap(), previous);
                cancelled = true;
                break;
            }
            result.unwrap();
        }
        assert!(cancelled, "no attempt prepared files on several threads");
        let retry = store.fork_changed(&paths).unwrap();
        context
            .build_with_store_cancellable(
                root.path(),
                &optimizer,
                &retry,
                &crate::core::cancellation::BuildCancellation::default(),
            )
            .unwrap();
        let css = fs::read_to_string(&output).unwrap();
        assert!(css.contains("padding:47px"), "{css}");
    }
}
