//! Serialized disk engine state; adapters provide configuration capture/optimizer.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Direct open and close helpers are used by disk session tests"
    )
)]
use super::*;
use crate::core::{
    cancellation::{BuildCancellation, RequestGeneration},
    publisher::{PublicationKind, PublicationReport},
};

#[derive(Debug)]
pub(crate) struct DiskReport {
    pub(crate) snapshot: u64,
    pub(crate) request_generation: u64,
    pub(crate) capture_attempts: usize,
    pub(crate) config_generation: u64,
    pub(crate) publication: Arc<PublicationReport>,
    pub(crate) noop: bool,
    pub(crate) reconciliation_required: bool,
}
impl DiskReport {
    pub(crate) fn paths(&self, kind: PublicationKind) -> impl Iterator<Item = &Path> {
        self.publication
            .artifacts
            .iter()
            .filter(move |artifact| {
                if self.noop {
                    kind == PublicationKind::Unchanged && artifact.version.is_some()
                } else {
                    artifact.kind == kind
                }
            })
            .map(|artifact| artifact.path.as_path())
    }
}

pub(crate) struct DiskSession<O, L> {
    root: PathBuf,
    context: FsBuildContext,
    optimizer: O,
    loader: L,
    accepted: SourceStore,
    pending: crate::core::session_budget::PendingPaths,
    max_attempts: usize,
    last: Option<Arc<PublicationReport>>,
    snapshot: u64,
    config_generation: u64,
    needs_reload: bool,
    settings_reload: bool,
    reconciliation_required: bool,
    recovery: Option<Arc<crate::core::PublicationRecovery>>,
    requests: RequestGeneration,
    known_request: u64,
}
impl<O: CssOptimizer, L: FnMut(&SourceStore) -> Result<(ConfigFs, O), GrimoireCssError>>
    DiskSession<O, L>
{
    pub(crate) fn open(root: PathBuf, loader: L) -> Result<Self, GrimoireCssError> {
        Self::open_with_limits(root, &[], 1024, 2, loader)
    }
    pub(crate) fn open_with_limits(
        root: PathBuf,
        grants: &[PathBuf],
        pending_limit: usize,
        max_attempts: usize,
        mut loader: L,
    ) -> Result<Self, GrimoireCssError> {
        if !root.is_absolute() {
            return Err(GrimoireCssError::InvalidInput(
                "session root must be absolute".into(),
            ));
        }
        let store = SourceStore::with_allowed_roots(&root, grants)?;
        #[cfg(unix)]
        store.authority()?.check_root()?;
        let (config, optimizer) = loader(&store)?;
        CssBuilderFs::new(&config, &root, &optimizer)?;
        Ok(Self {
            root,
            context: FsBuildContext::new(
                config,
                Some(super::super::generation_cache::GenerationCache::shared()),
            ),
            optimizer,
            loader,
            accepted: store,
            pending: crate::core::session_budget::PendingPaths::new(pending_limit),
            max_attempts,
            last: None,
            snapshot: 0,
            config_generation: 1,
            needs_reload: false,
            settings_reload: false,
            reconciliation_required: false,
            recovery: None,
            requests: RequestGeneration::default(),
            known_request: 0,
        })
    }
    pub(crate) fn invalidate(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> Result<(), GrimoireCssError> {
        self.needs_reload |= self.requests.current() != self.known_request;
        self.known_request = self.requests.advance()?;
        if self.reconciliation_required {
            return Ok(());
        }
        for path in paths {
            let path = if path.is_absolute() {
                path
            } else {
                self.root.join(path)
            };
            let path = std::path::absolute(path)?;
            let settings = self.accepted.settings_changed_by(&path)?;
            self.needs_reload |= settings;
            self.settings_reload |= settings;
            if !self.pending.insert(path) {
                self.pending.clear();
                self.reconciliation_required = true;
                break;
            }
        }
        Ok(())
    }
    pub(crate) fn mark_config_dirty(&mut self) {
        self.needs_reload = true;
        self.settings_reload = true;
    }
    pub(crate) fn build(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<DiskReport, GrimoireCssError> {
        let control = self.requests.bind(cancel);
        self.build_bound(&control)
    }
    pub(crate) fn build_pending(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<DiskReport, GrimoireCssError> {
        let control = self.requests.bind_ticket(cancel, self.known_request);
        self.build_bound(&control)
    }
    fn build_bound(&mut self, control: &BuildCancellation) -> Result<DiskReport, GrimoireCssError> {
        control.check()?;
        if let Some(recovery) = &self.recovery
            && recovery.is_pending()
        {
            return Err(GrimoireCssError::PublicationRecoveryRequired {
                recovery: recovery.clone(),
            });
        }
        if self.reconciliation_required {
            return Err(GrimoireCssError::ReconciliationRequired);
        }
        self.run_attempts(control)
    }
    /// Poll metadata against captured versions, not a post-build physical re-stat.
    pub(crate) fn refresh_metadata(&mut self) -> Result<bool, GrimoireCssError> {
        let observed = self.accepted.fresh_attempt()?;
        let mut changes = Vec::new();
        let mut overflow = false;
        let mut record = |path: &Path| {
            if overflow || changes.iter().any(|p| p == path) {
                return;
            }
            if changes.len() == 1024 {
                changes.clear();
                overflow = true;
            } else {
                changes.push(path.to_owned());
            }
        };
        self.accepted
            .for_each_metadata_change(&observed, &mut record)?;
        let builder = CssBuilderFs::new(&self.context.config, &self.root, &self.optimizer)?;
        let mut exclusions = builder.artifact_exclusions()?;
        if let Some(last) = &self.last {
            for artifact in &last.artifacts {
                // Critical HTML is both an accepted input and an artifact.
                if artifact.version.is_some() && !self.accepted.has_captured_path(&artifact.path)? {
                    exclusions.include_outputs(std::iter::once(&artifact.path));
                }
                let current = match std::fs::symlink_metadata(&artifact.path) {
                    Ok(metadata) => Some(crate::core::filesystem::InputVersion::of(&metadata)?),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                if current != artifact.version {
                    record(&artifact.path);
                }
            }
        }
        let membership = builder.discover_projects_with_exclusions(&observed, &exclusions, 1)?;
        builder.include_project_outputs(&mut exclusions, &membership, None)?;
        let membership = builder.filter_artifacts(membership, &exclusions)?;
        if let Some(accepted) = &self.context.membership {
            for (old, current) in accepted.iter().zip(&membership) {
                if old != current {
                    for path in old.iter().chain(current) {
                        record(&path.path);
                    }
                }
            }
        }
        // Critical pattern expansion is metadata-only and includes new HTML targets.
        let critical = builder.resolve_critical_targets_with_exclusions(&observed, &exclusions)?;
        for input in critical {
            for path in input.paths {
                if !self.accepted.has_captured_path(&path)? {
                    record(&path);
                }
            }
        }
        if overflow {
            self.known_request = self.requests.advance()?;
            self.pending.clear();
            self.reconciliation_required = true;
            Ok(true)
        } else if changes.is_empty() {
            Ok(false)
        } else {
            self.invalidate(changes)?;
            Ok(true)
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    pub(crate) fn request_handle(&self) -> RequestGeneration {
        self.requests.clone()
    }
    fn run_attempts(&mut self, cancel: &BuildCancellation) -> Result<DiskReport, GrimoireCssError> {
        let control = cancel;
        let mut invalidation = None;
        self.needs_reload |= control.request_generation() != Some(self.known_request);
        for attempt in 0..self.max_attempts {
            match self.run(
                control,
                self.needs_reload,
                attempt == 0
                    && self.settings_reload
                    && !self.reconciliation_required
                    && self.recovery.is_none(),
            ) {
                Ok(mut report) => {
                    report.capture_attempts = if report.noop { 0 } else { attempt + 1 };
                    self.known_request = report.request_generation;
                    return Ok(report);
                }
                Err(error @ GrimoireCssError::SourceChanged { .. })
                    if attempt + 1 < self.max_attempts =>
                {
                    self.needs_reload = true;
                    // The same request ticket is retained, including after recapture.
                    control.check()?;
                    invalidation = Some(error);
                }
                Err(GrimoireCssError::Io(ref error))
                    if attempt == 1 && error.kind() == std::io::ErrorKind::NotFound =>
                {
                    return Err(invalidation.expect("second attempt follows invalidation"));
                }
                Err(error) => {
                    if matches!(
                        error,
                        GrimoireCssError::Io(_) | GrimoireCssError::SourceChanged { .. }
                    ) || control.request_generation() != Some(self.requests.current())
                    {
                        self.needs_reload = true;
                    }
                    return Err(error);
                }
            }
        }
        unreachable!("two attempts always return")
    }
    pub(crate) fn reconcile(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<DiskReport, GrimoireCssError> {
        let control = self.requests.bind(cancel);
        control.check()?;
        self.needs_reload = true;
        self.settings_reload = false;
        if let Some(recovery) = &self.recovery {
            let _worker = crate::core::build_workers::WorkerPermit::acquire(Some(&control))?;
            recovery.reconcile()?;
        }
        self.run_attempts(&control)
    }
    fn run(
        &mut self,
        cancel: &BuildCancellation,
        reload: bool,
        retain_projects: bool,
    ) -> Result<DiskReport, GrimoireCssError> {
        cancel.check()?;
        if !reload
            && self.pending.is_empty()
            && let Some(last) = &self.last
        {
            return Ok(DiskReport {
                snapshot: self.snapshot,
                request_generation: cancel.request_generation().unwrap_or(0),
                capture_attempts: 0,
                config_generation: self.config_generation,
                publication: last.clone(),
                noop: true,
                reconciliation_required: false,
            });
        }
        let worker = crate::core::build_workers::WorkerPermit::acquire(Some(cancel))?;
        let next = self
            .snapshot
            .checked_add(1)
            .ok_or_else(|| GrimoireCssError::RuntimeError("session snapshot overflow".into()))?;
        let next_generation = if reload {
            self.config_generation.checked_add(1).ok_or_else(|| {
                GrimoireCssError::RuntimeError("config generation overflow".into())
            })?
        } else {
            self.config_generation
        };
        let candidate = if retain_projects {
            self.accepted.fork_settings(self.pending.as_slice())?
        } else if reload {
            self.accepted.fresh_attempt()?
        } else {
            self.accepted.fork_changed(self.pending.as_slice())?
        };
        let mut replacement = if reload {
            let (config, optimizer) = (self.loader)(&candidate)?;
            Some((
                {
                    let context = FsBuildContext::new(
                        config,
                        Some(super::super::generation_cache::GenerationCache::shared()),
                    );
                    if retain_projects {
                        context.with_retained_index(&self.context)
                    } else {
                        context
                    }
                },
                optimizer,
            ))
        } else {
            None
        };
        let (context, optimizer) = match replacement.as_mut() {
            Some((context, optimizer)) => (context, &*optimizer),
            None => (&mut self.context, &self.optimizer),
        };
        let mut restored = std::sync::Mutex::new(Vec::new());
        let (report, summary) = match context.build_report_using_worker(
            &self.root,
            optimizer,
            &candidate,
            cancel,
            Some(&worker),
            Some(crate::core::publisher::SessionPublication {
                previous: self.last.as_deref(),
                cancel,
                restored: &restored,
                skipped_css: &[],
            }),
        ) {
            Ok(built) => built,
            Err(error) => {
                if !restored.get_mut().expect("rollback proofs").is_empty()
                    && let Some(last) = &mut self.last
                {
                    for (path, version) in restored.into_inner().expect("rollback proofs") {
                        if let Some(artifact) = Arc::make_mut(last)
                            .artifacts
                            .iter_mut()
                            .find(|a| a.path == path)
                        {
                            artifact.identity =
                                Arc::new(crate::core::prepared_artifact::OutputIdentity {
                                    path,
                                    version: Some(version),
                                });
                        }
                    }
                }

                if let GrimoireCssError::PublicationRecoveryRequired { recovery } = &error {
                    self.recovery = Some(recovery.clone());
                    self.needs_reload = true;
                }
                return Err(error);
            }
        };
        // The session reports the summary warnings of the projects this build prepared.
        for warning in summary.warnings(&self.root) {
            crate::buffer::add_message(warning);
        }
        // Publication already completed. Adoption performs no filesystem calls;
        // missing proof requires reconciliation, never an error after new CSS.
        self.reconciliation_required = !context.adopt_published_inputs(&candidate, &report);
        if let Some((context, optimizer)) = replacement {
            self.context = context;
            self.optimizer = optimizer;
        }
        self.accepted = candidate;
        self.snapshot = next;
        self.config_generation = next_generation;
        self.pending.clear();
        self.needs_reload = false;
        self.settings_reload = false;
        self.recovery = None;
        let publication = Arc::new(report);
        self.last = Some(publication.clone());
        Ok(DiskReport {
            snapshot: next,
            request_generation: cancel.request_generation().unwrap_or(0),
            capture_attempts: 1,
            config_generation: next_generation,
            publication,
            noop: false,
            reconciliation_required: self.reconciliation_required,
        })
    }
    pub(crate) fn close(self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands::build::capture_session_settings, infrastructure::LightningCssOptimizer};
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    type ReloadAssertion = Arc<std::sync::Mutex<Option<(PathBuf, Vec<u8>)>>>;
    struct Observed {
        native: LightningCssOptimizer,
        calls: Arc<AtomicUsize>,
        cancel: BuildCancellation,
        armed: Arc<AtomicBool>,
        edit: Arc<std::sync::Mutex<Option<(PathBuf, String)>>>,
        repeat_edit: Arc<AtomicBool>,
        request: Arc<std::sync::Mutex<Option<RequestGeneration>>>,
        loads: Arc<AtomicUsize>,
        reload_assertion: ReloadAssertion,
    }
    impl CssOptimizer for Observed {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let result = self.native.optimize(css);
            let edit = if self.repeat_edit.load(Ordering::Acquire) {
                self.edit.lock().unwrap().clone()
            } else {
                self.edit.lock().unwrap().take()
            };
            if let Some((path, text)) = edit {
                fs::write(path, text).unwrap();
            }
            if let Some(request) = self.request.lock().unwrap().take() {
                request.advance().unwrap();
            }
            if self.armed.load(Ordering::Acquire) {
                self.cancel.cancel();
            }
            result
        }
        fn validate(&self, css: &str) -> Result<(), GrimoireCssError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.native.validate(css)
        }
        fn settings_identity(&self) -> Option<String> {
            self.native.settings_identity()
        }
    }
    fn fixture() -> tempfile::TempDir {
        let root =
            tempfile::TempDir::new_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
        fs::write(root.path().join("a.txt"), "\"color:red\"").unwrap();
        fs::write(
            root.path().join("page.html"),
            "<head></head><p class='width:1px'>",
        )
        .unwrap();
        let config = serde_json::json!({"optimize":true,
            "projects":[{"projectName":"main","inputPaths":["a.txt","page.html"],"output":"dist/main/main.css"}],
            "critical":[{"fileToInlinePaths":["page.html"],"styles":["display:grid"]}],"lock":true});
        fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        root
    }
    fn open(
        root: &Path,
    ) -> DiskSession<
        Observed,
        impl FnMut(&SourceStore) -> Result<(ConfigFs, Observed), GrimoireCssError>,
    > {
        let directory = root.to_owned();
        let calls = Arc::new(AtomicUsize::new(0));
        let armed = Arc::new(AtomicBool::new(false));
        let cancel = BuildCancellation::default();
        let edit = Arc::new(std::sync::Mutex::new(None));
        let repeat_edit = Arc::new(AtomicBool::new(false));
        let request = Arc::new(std::sync::Mutex::new(None));
        let loads = Arc::new(AtomicUsize::new(0));
        let reload_assertion: ReloadAssertion = Arc::new(std::sync::Mutex::new(None));
        DiskSession::open(directory.clone(), move |store| {
            if loads.fetch_add(1, Ordering::Relaxed) > 0
                && let Some((path, bytes)) = reload_assertion.lock().unwrap().take()
            {
                assert_eq!(fs::read(path).unwrap(), bytes);
            }
            let (config, native) = capture_session_settings(&directory, store)?;
            Ok((
                config,
                Observed {
                    native,
                    calls: calls.clone(),
                    cancel: cancel.clone(),
                    armed: armed.clone(),
                    edit: edit.clone(),
                    repeat_edit: repeat_edit.clone(),
                    request: request.clone(),
                    loads: loads.clone(),
                    reload_assertion: reload_assertion.clone(),
                },
            ))
        })
        .unwrap()
    }

    #[test]
    fn disk_open_and_one_hundred_noops_preserve_native_outputs_without_work() {
        let root = fixture();
        let mut session = open(root.path());
        assert!(!root.path().join("dist").exists());
        assert_eq!(
            fs::read_to_string(root.path().join("page.html")).unwrap(),
            "<head></head><p class='width:1px'>"
        );
        let first = session.build(&BuildCancellation::default()).unwrap();
        assert!(!first.noop && !first.reconciliation_required);
        assert_eq!(first.snapshot, 1);
        assert_eq!(first.config_generation, 1);
        let calls = session.optimizer.calls.load(Ordering::Relaxed);
        let css = root.path().join("dist/main/main.css");
        let page = root.path().join("page.html");
        let before = (
            fs::metadata(&css).unwrap().modified().unwrap(),
            fs::metadata(&page).unwrap().modified().unwrap(),
        );
        for _ in 0..100 {
            let report = session.build(&BuildCancellation::default()).unwrap();
            assert!(report.noop);
            assert_eq!(report.snapshot, 1);
            assert_eq!(report.config_generation, 1);
            assert!(Arc::ptr_eq(&report.publication, &first.publication));
            assert_eq!(report.paths(PublicationKind::Changed).count(), 0);
            assert_eq!(report.paths(PublicationKind::Removed).count(), 0);
            assert!(report.paths(PublicationKind::Unchanged).any(|p| p == css));
        }
        assert_eq!(session.optimizer.calls.load(Ordering::Relaxed), calls);
        assert_eq!(
            before,
            (
                fs::metadata(&css).unwrap().modified().unwrap(),
                fs::metadata(&page).unwrap().modified().unwrap()
            )
        );
        session.close();
        assert!(css.is_file() && page.is_file());
    }

    #[test]
    fn own_critical_publication_adopts_observed_version_and_exact_contribution() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let page = root.path().join("page.html");
        let css = root.path().join("dist/main/main.css");
        let (_, captured) = session
            .accepted
            .capture(&page, SourceRole::CriticalHtml)
            .unwrap();
        assert_eq!(
            captured.content().unwrap().as_str(),
            fs::read_to_string(&page).unwrap()
        );
        let prepared = session.context.critical_index[&page].1.clone();
        let from_index = session
            .context
            .index
            .contribution(&captured, &Parser::new())
            .unwrap();
        assert!(Arc::ptr_eq(&prepared, &from_index));
        assert_eq!(
            prepared.occurrences[0].span.0,
            captured
                .content()
                .unwrap()
                .as_str()
                .find("width:1px")
                .unwrap()
        );
        session.accepted.validate(1).unwrap();
        fs::write(root.path().join("a.txt"), "\"color:green\"").unwrap();
        session.invalidate(vec![PathBuf::from("a.txt")]).unwrap();
        let edited = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(edited.snapshot, first.snapshot + 1);
        assert_eq!(edited.config_generation, first.config_generation);
        assert!(edited.paths(PublicationKind::Changed).any(|p| p == css));
        assert!(edited.paths(PublicationKind::Unchanged).any(|p| p == page));
        assert!(Arc::ptr_eq(
            &prepared,
            &session.context.critical_index[&page].1
        ));
        assert!(fs::read_to_string(&css).unwrap().contains("color:green"));
        session.accepted.validate(1).unwrap();
    }

    #[test]
    fn disk_error_and_cancellation_keep_last_snapshot_and_dirty_retry() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let css = root.path().join("dist/main/main.css");
        let before = fs::read(&css).unwrap();
        fs::write(root.path().join("a.txt"), "<p class='color:red]'>").unwrap();
        session.invalidate(vec![PathBuf::from("a.txt")]).unwrap();
        assert!(session.build(&BuildCancellation::default()).is_err());
        assert_eq!(session.snapshot, first.snapshot);
        assert_eq!(fs::read(&css).unwrap(), before);
        assert!(Arc::ptr_eq(
            session.last.as_ref().unwrap(),
            &first.publication
        ));
        fs::write(root.path().join("a.txt"), "\"color:green\"").unwrap();
        let fixed = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(fixed.snapshot, first.snapshot + 1);
        let before = fs::read(&css).unwrap();
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        session.invalidate(vec![PathBuf::from("a.txt")]).unwrap();
        session.optimizer.armed.store(true, Ordering::Release);
        let cancel = session.optimizer.cancel.clone();
        assert!(matches!(
            session.build(&cancel),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(session.snapshot, fixed.snapshot);
        assert_eq!(fs::read(&css).unwrap(), before);
        session.optimizer.armed.store(false, Ordering::Release);
        assert!(!session.build(&BuildCancellation::default()).unwrap().noop);
        assert!(fs::read_to_string(css).unwrap().contains("color:#00f"));
    }

    #[test]
    fn explicit_reconcile_recaptures_config_raw_css_and_source_after_lost_events() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let a = root.path().join("a.txt");
        let before = fs::metadata(&a).unwrap();
        fs::write(&a, "\"color:tan\"").unwrap();
        fs::File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        assert_eq!(before.len(), fs::metadata(&a).unwrap().len());
        assert!(session.build(&BuildCancellation::default()).unwrap().noop);
        let config_path = root.path().join("grimoire/config/grimoire.config.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        config["critical"][0]["styles"] = serde_json::json!(["display:flex"]);
        config["shared"] = serde_json::json!([{"output":"dist/shared.css","styles":["raw.css"]}]);
        fs::write(root.path().join("raw.css"), "body{margin:0}").unwrap();
        fs::write(config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        let reconciled = session.reconcile(&BuildCancellation::default()).unwrap();
        assert_eq!(reconciled.config_generation, first.config_generation + 1);
        assert!(
            fs::read_to_string(root.path().join("dist/main/main.css"))
                .unwrap()
                .contains("color:tan")
        );
        assert!(
            fs::read_to_string(root.path().join("dist/shared.css"))
                .unwrap()
                .contains("margin:0")
        );
        assert!(
            fs::read_to_string(root.path().join("page.html"))
                .unwrap()
                .contains("display:flex")
        );
        assert!(!reconciled.reconciliation_required);
        fs::remove_file(root.path().join("raw.css")).unwrap();
        assert!(session.reconcile(&BuildCancellation::default()).is_err());
        assert_eq!(session.snapshot, reconciled.snapshot);
    }

    #[test]
    fn pending_overflow_requires_explicit_reconciliation() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        // Full process cap is tested alone in session_budget; this fixture
        // lowers the local cap so parallel tests cannot consume each other's slots.
        session.pending = crate::core::session_budget::PendingPaths::new(1);
        session
            .invalidate((0..2).map(|i| PathBuf::from(format!("new{i}.txt"))))
            .unwrap();
        assert!(session.pending.is_empty());
        assert!(session.reconciliation_required);
        assert!(matches!(
            session.build(&BuildCancellation::default()),
            Err(GrimoireCssError::ReconciliationRequired)
        ));
        assert_eq!(session.snapshot, first.snapshot);
        let reconciled = session.reconcile(&BuildCancellation::default()).unwrap();
        assert!(!reconciled.reconciliation_required);
        assert!(!reconciled.noop);
        assert!(session.build(&BuildCancellation::default()).unwrap().noop);
    }
    #[test]
    fn settings_notification_reloads_and_deleted_output_is_reported_only_once() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let config_path = root.path().join("grimoire/config/grimoire.config.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        config["projects"][0]["output"] = serde_json::json!("dist/main/renamed.css");
        fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        session.invalidate(vec![config_path]).unwrap();
        let changed = session.build(&BuildCancellation::default()).unwrap();
        let old = root.path().join("dist/main/main.css");
        let new = root.path().join("dist/main/renamed.css");
        assert_eq!(changed.config_generation, first.config_generation + 1);
        assert!(changed.paths(PublicationKind::Removed).any(|p| p == old));
        assert!(changed.paths(PublicationKind::Changed).any(|p| p == new));
        assert!(!old.exists() && new.is_file());
        let noop = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(noop.paths(PublicationKind::Removed).count(), 0);
        assert!(!noop.paths(PublicationKind::Unchanged).any(|p| p == old));
        // A deleted `.browserslistrc` is a settings change, not an error; the session reloads and
        // optimizes for the modern targets.
        let browser = root.path().join(".browserslistrc");
        fs::remove_file(&browser).unwrap();
        session.invalidate(vec![browser]).unwrap();
        let modern = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(modern.config_generation, changed.config_generation + 1);
    }

    #[test]
    fn prepared_cache_skips_only_unchanged_projects_and_individual_outputs() {
        for multiple in [false, true] {
            let root = fixture();
            fs::write(root.path().join("b.txt"), "\"height:7px\"").unwrap();
            let config_path = root.path().join("grimoire/config/grimoire.config.json");
            let mut cfg: serde_json::Value =
                serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
            cfg.as_object_mut().unwrap().remove("critical");
            cfg["lock"] = serde_json::json!(false);
            cfg["projects"][0]["inputPaths"] = serde_json::json!(["a.txt"]);
            if multiple {
                cfg["projects"][0]["inputPaths"] = serde_json::json!(["a.txt", "b.txt"]);
                cfg["projects"][0]["output"] = serde_json::json!("dist/main/");
            } else {
                cfg["projects"].as_array_mut().unwrap().push(serde_json::json!({"projectName":"other", "inputPaths":["b.txt"],"output":"dist/other/other.css"}));
            }
            fs::write(&config_path, serde_json::to_vec(&cfg).unwrap()).unwrap();
            let mut session = open(root.path());
            session.build(&BuildCancellation::default()).unwrap();
            let before = session.optimizer.calls.load(Ordering::Relaxed);
            assert_eq!(before, 4); // Two token optimizations plus two outputs.
            let untouched = root.path().join(if multiple {
                "dist/main/b.css"
            } else {
                "dist/other/other.css"
            });
            let untouched_bytes = fs::read(&untouched).unwrap();
            let untouched_mtime = fs::metadata(&untouched).unwrap().modified().unwrap();
            fs::write(root.path().join("a.txt"), "\"height:7px\"").unwrap();
            session.invalidate([PathBuf::from("a.txt")]).unwrap();
            let report = session.build(&BuildCancellation::default()).unwrap();
            assert_eq!(session.optimizer.calls.load(Ordering::Relaxed) - before, 1);
            assert_eq!(report.paths(PublicationKind::Changed).count(), 1);
            assert_eq!(fs::read(&untouched).unwrap(), untouched_bytes);
            assert_eq!(
                fs::metadata(&untouched).unwrap().modified().unwrap(),
                untouched_mtime
            );
            let edited = root.path().join(if multiple {
                "dist/main/a.css"
            } else {
                "dist/main/main.css"
            });
            assert_eq!(
                fs::read_to_string(&edited).unwrap(),
                r".height\:7px{height:7px}"
            );
            let before_clean = fs::read(&edited).unwrap();
            let store = SourceStore::new(root.path());
            let (cfg, native) = capture_session_settings(root.path(), &store).unwrap();
            CssBuilderFs::new(&cfg, root.path(), &native)
                .unwrap()
                .build_with_store(&store)
                .unwrap();
            assert_eq!(fs::read(&edited).unwrap(), before_clean);
        }
    }

    #[test]
    fn retained_glob_manifest_rebuilds_for_notifications_and_reconciliation() {
        let root = fixture();
        let cfg_path = root.path().join("grimoire/config/grimoire.config.json");
        let mut cfg: serde_json::Value =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        cfg.as_object_mut().unwrap().remove("critical");
        cfg["projects"][0]["inputPaths"] = serde_json::json!(["*.txt"]);
        fs::write(&cfg_path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let mut session = open(root.path());
        session.build(&BuildCancellation::default()).unwrap();
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        session.invalidate([PathBuf::from("a.txt")]).unwrap();
        session.build(&BuildCancellation::default()).unwrap();
        let css = root.path().join("dist/main/main.css");
        assert!(fs::read_to_string(&css).unwrap().contains("color:#00f"));
        fs::write(root.path().join("b.txt"), "\"height:7px\"").unwrap();
        session.invalidate([PathBuf::from("b.txt")]).unwrap();
        session.build(&BuildCancellation::default()).unwrap();
        assert!(fs::read_to_string(&css).unwrap().contains("height:7px"));
        fs::remove_file(root.path().join("b.txt")).unwrap();
        session.invalidate([PathBuf::from("b.txt")]).unwrap();
        session.build(&BuildCancellation::default()).unwrap();
        assert!(!fs::read_to_string(&css).unwrap().contains("height:7px"));
        fs::write(root.path().join("lost.txt"), "\"height:9px\"").unwrap();
        fs::write(root.path().join("a.txt"), "\"color:red\"").unwrap();
        session.invalidate([PathBuf::from("a.txt")]).unwrap();
        session.build(&BuildCancellation::default()).unwrap();
        assert!(!fs::read_to_string(&css).unwrap().contains("height:9px"));
        session.reconcile(&BuildCancellation::default()).unwrap();
        assert!(fs::read_to_string(&css).unwrap().contains("height:9px"));
    }

    #[test]
    fn retained_candidate_rejects_foreign_edit_before_any_publication() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let css_path = root.path().join("dist/main/main.css");
        let old_css = fs::read(&css_path).unwrap();
        let html_path = root.path().join("page.html");
        let foreign_html = format!("{}\n", fs::read_to_string(&html_path).unwrap());
        *session.optimizer.edit.lock().unwrap() = Some((html_path.clone(), foreign_html.clone()));
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        session.invalidate([PathBuf::from("a.txt")]).unwrap();
        assert!(matches!(
            session.run(&BuildCancellation::default(), false, false),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert_eq!(session.snapshot, first.snapshot);
        assert_eq!(fs::read(&css_path).unwrap(), old_css);
        assert_eq!(fs::read_to_string(&html_path).unwrap(), foreign_html);
    }

    #[test]
    fn physical_changes_recapture_once_and_exhaust_exactly_two_attempts() {
        for persistent in [false, true] {
            let root = fixture();
            let mut session = open(root.path());
            let first = session.build(&BuildCancellation::default()).unwrap();
            let css = root.path().join("dist/main/main.css");
            let old = fs::read(&css).unwrap();
            *session.optimizer.reload_assertion.lock().unwrap() = Some((css.clone(), old.clone()));
            *session.optimizer.edit.lock().unwrap() =
                Some((root.path().join("a.txt"), "\"color:green\"".into()));
            session
                .optimizer
                .repeat_edit
                .store(persistent, Ordering::Release);
            fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
            session.invalidate([PathBuf::from("a.txt")]).unwrap();
            let result = session.build(&BuildCancellation::default());
            assert_eq!(session.optimizer.loads.load(Ordering::Relaxed), 2);
            if persistent {
                assert!(matches!(
                    result,
                    Err(GrimoireCssError::SourceChanged { .. })
                ));
                assert_eq!(session.snapshot, first.snapshot);
                assert_eq!(fs::read(&css).unwrap(), old);
            } else {
                let report = result.unwrap();
                assert_eq!(report.snapshot, first.snapshot + 1);
                assert_eq!(report.capture_attempts, 2);
                assert_eq!(report.config_generation, first.config_generation + 1);
                assert!(fs::read_to_string(&css).unwrap().contains("color:green"));
            }
        }
    }

    #[test]
    fn cancellation_after_final_manifest_validation_preserves_last_snapshot() {
        use crate::core::publisher::{PublicationEvent, with_session_events};
        for newer_request in [false, true] {
            let root = fixture();
            let mut session = open(root.path());
            let first = session.build(&BuildCancellation::default()).unwrap();
            let css = root.path().join("dist/main/main.css");
            let old = fs::read(&css).unwrap();
            fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
            session.invalidate([PathBuf::from("a.txt")]).unwrap();
            let cancel = BuildCancellation::default();
            let trigger = cancel.clone();
            let requests = session.request_handle();
            let observed = Arc::new(AtomicBool::new(false));
            let seen = observed.clone();
            let result = with_session_events(
                move |event, _, _| {
                    if matches!(event, PublicationEvent::Validated) {
                        seen.store(true, Ordering::Release);
                        if newer_request {
                            requests.advance().unwrap();
                        } else {
                            trigger.cancel();
                        }
                    }
                },
                || session.build(&cancel),
            );
            assert!(observed.load(Ordering::Acquire));
            assert!(matches!(result, Err(GrimoireCssError::Cancelled)));
            assert_eq!(session.snapshot, first.snapshot);
            assert_eq!(fs::read(&css).unwrap(), old);
            let latest = session.build(&BuildCancellation::default()).unwrap();
            assert_eq!(latest.snapshot, first.snapshot + 1);
            assert!(fs::read_to_string(&css).unwrap().contains("color:#00f"));
        }
    }

    #[test]
    fn newer_request_cancels_old_candidate_without_retagging_it() {
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let css = root.path().join("dist/main/main.css");
        let old = fs::read(&css).unwrap();
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        session.invalidate([PathBuf::from("a.txt")]).unwrap();
        let request = session.request_handle();
        let old_request = request.current();
        *session.optimizer.request.lock().unwrap() = Some(request.clone());
        assert!(matches!(
            session.build(&BuildCancellation::default()),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(session.snapshot, first.snapshot);
        assert_eq!(fs::read(&css).unwrap(), old);
        assert!(request.current() > old_request);
        let latest = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(latest.request_generation, request.current());
        assert_eq!(latest.snapshot, first.snapshot + 1);
        assert!(fs::read_to_string(&css).unwrap().contains("color:#00f"));
    }

    #[cfg(unix)]
    #[test]
    fn actual_driver_failed_rollback_fences_until_native_reconcile() {
        use crate::core::publisher::{PublicationEvent, with_session_events};
        use std::os::unix::fs::PermissionsExt;
        let root = fixture();
        fs::write(root.path().join("b.txt"), "\"height:7px\"").unwrap();
        let path = root.path().join("grimoire/config/grimoire.config.json");
        let mut cfg: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        cfg.as_object_mut().unwrap().remove("critical");
        cfg["lock"] = serde_json::json!(false);
        cfg["projects"][0]["inputPaths"] = serde_json::json!(["a.txt"]);
        cfg["projects"].as_array_mut().unwrap().push(serde_json::json!({"projectName":"other","inputPaths":["b.txt"],"output":"dist/other/other.css"}));
        fs::write(&path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let parents = vec![
            root.path().join("dist/main"),
            root.path().join("dist/other"),
        ];
        struct Restore(Vec<PathBuf>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
                }
            }
        }
        let restore = Restore(parents.clone());
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        fs::write(root.path().join("b.txt"), "\"height:8px\"").unwrap();
        session
            .invalidate([PathBuf::from("a.txt"), PathBuf::from("b.txt")])
            .unwrap();
        let result = with_session_events(
            move |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    for p in &parents {
                        fs::set_permissions(p, fs::Permissions::from_mode(0o500)).unwrap();
                    }
                }
            },
            || session.build(&BuildCancellation::default()),
        );
        let Err(GrimoireCssError::PublicationRecoveryRequired { recovery }) = result else {
            panic!("expected actual failed rollback")
        };
        assert!(recovery.is_pending());
        assert_eq!(session.snapshot, first.snapshot);
        assert!(matches!(
            session.build(&BuildCancellation::default()),
            Err(GrimoireCssError::PublicationRecoveryRequired { .. })
        ));
        assert!(session.reconcile(&BuildCancellation::default()).is_err());
        assert!(recovery.is_pending());
        drop(restore);
        let latest = session.reconcile(&BuildCancellation::default()).unwrap();
        assert!(!recovery.is_pending());
        assert_eq!(latest.snapshot, first.snapshot + 1);
        assert!(
            fs::read_to_string(root.path().join("dist/main/main.css"))
                .unwrap()
                .contains("color:#00f")
        );
        assert!(
            fs::read_to_string(root.path().join("dist/other/other.css"))
                .unwrap()
                .contains("height:8px")
        );
    }

    #[test]
    fn actual_successful_html_rollback_requires_fresh_single_retry() {
        use crate::core::publisher::{PublicationEvent, with_session_events};
        let root = fixture();
        fs::create_dir_all(root.path().join("deps")).unwrap();
        fs::write(root.path().join("deps/raw.css"), ".extra{height:7px}").unwrap();
        let cfg_path = root.path().join("grimoire/config/grimoire.config.json");
        let mut cfg: serde_json::Value =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        cfg["projects"][0]["output"] = serde_json::json!("zz/main.css");
        cfg["critical"][0]["styles"] = serde_json::json!(["deps/raw.css"]);
        fs::write(cfg_path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let html = root.path().join("page.html");
        let css = root.path().join("zz/main.css");
        let old_html = fs::read(&html).unwrap();
        let old_css = fs::read(&css).unwrap();
        let old_version = session
            .accepted
            .capture(&html, SourceRole::CriticalHtml)
            .unwrap()
            .1
            .captured_version()
            .unwrap()
            .clone();
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        fs::write(root.path().join("deps/raw.css"), ".extra{height:8px}").unwrap();
        session
            .invalidate([PathBuf::from("a.txt"), PathBuf::from("deps/raw.css")])
            .unwrap();
        let result = with_session_events(
            |event, index, areas| {
                if matches!(event, PublicationEvent::BeforeReplace) && index == 1 {
                    let stage = areas
                        .iter()
                        .map(|p| p.join("main.css"))
                        .find(|p| p.is_file())
                        .unwrap();
                    fs::remove_file(stage).unwrap();
                }
            },
            || session.build(&BuildCancellation::default()),
        );
        assert!(matches!(result, Err(GrimoireCssError::Io(_))));
        assert_eq!(session.snapshot, first.snapshot);
        assert_eq!(fs::read(&html).unwrap(), old_html);
        assert_eq!(fs::read(&css).unwrap(), old_css);
        let report = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(report.capture_attempts, 1);
        assert_eq!(report.snapshot, first.snapshot + 1);
        assert_eq!(report.config_generation, first.config_generation + 1);
        assert_ne!(
            session
                .accepted
                .capture(&html, SourceRole::CriticalHtml)
                .unwrap()
                .1
                .captured_version(),
            Some(&old_version)
        );
        assert!(fs::read_to_string(html).unwrap().contains("height:8px"));
        assert!(fs::read_to_string(css).unwrap().contains("color:#00f"));
    }

    #[test]
    fn newer_request_after_commit_start_returns_completed_old_ticket() {
        use crate::core::publisher::{PublicationEvent, with_session_events};
        let root = fixture();
        let mut session = open(root.path());
        session.build(&BuildCancellation::default()).unwrap();
        fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        session.invalidate([PathBuf::from("a.txt")]).unwrap();
        let requests = session.request_handle();
        let old = requests.current();
        let signal = requests.clone();
        let report = with_session_events(
            move |event, index, _| {
                if matches!(event, PublicationEvent::AfterReplace) && index == 0 {
                    signal.advance().unwrap();
                }
            },
            || session.build(&BuildCancellation::default()),
        )
        .unwrap();
        assert_eq!(report.request_generation, old);
        assert!(requests.current() > old);
        assert!(
            fs::read_to_string(root.path().join("dist/main/main.css"))
                .unwrap()
                .contains("color:#00f")
        );
        let newer = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(newer.request_generation, requests.current());
        assert!(!newer.noop);
    }

    #[test]
    fn clean_noop_does_not_reopen_root_and_reconcile_detects_root_loss() {
        let outer =
            tempfile::TempDir::new_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let root = fixture();
        let mut session = open(root.path());
        let first = session.build(&BuildCancellation::default()).unwrap();
        let moved = outer.path().join("moved");
        fs::rename(root.path(), &moved).unwrap();
        let noop = session.build(&BuildCancellation::default()).unwrap();
        assert!(noop.noop);
        assert_eq!(noop.snapshot, first.snapshot);
        assert!(session.reconcile(&BuildCancellation::default()).is_err());
        assert_eq!(session.snapshot, first.snapshot);
        fs::rename(&moved, root.path()).unwrap();
        assert!(
            !session
                .reconcile(&BuildCancellation::default())
                .unwrap()
                .noop
        );
    }
}
