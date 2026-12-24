//! Typed composition boundary for disk and memory sessions.
pub use super::css_builder::css_builder_in_memory::session::MemorySettings;
use super::{
    ConfigInMemory, GrimoireCssError, SourceText,
    cancellation::{BuildCancellation, RequestGeneration},
    css_builder::{
        css_builder_fs::session::{DiskReport, DiskSession},
        css_builder_in_memory::session::{MemoryReport, MemorySession},
    },
    publisher::PublicationKind,
    session_budget::RootPermit,
    source_store::SourceStore,
};
use crate::{commands::build::capture_session_settings, infrastructure::LightningCssOptimizer};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Optional reductions of the fixed safety defaults. Other spec caps remain shared.
#[derive(Clone, Debug)]
pub struct SessionLimits {
    pub pending_paths: usize,
    pub capture_attempts: usize,
}
impl Default for SessionLimits {
    fn default() -> Self {
        Self {
            pending_paths: 1024,
            capture_attempts: 2,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SessionOptions {
    /// Ceiling: a serial engine may use fewer slots. No environment override.
    pub jobs: usize,
    /// Extra input grants. The primary disk root is always included.
    pub allowed_input_roots: Vec<PathBuf>,
    pub limits: SessionLimits,
}
impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            jobs: 1,
            allowed_input_roots: Vec::new(),
            limits: SessionLimits::default(),
        }
    }
}
impl SessionOptions {
    fn validate(&self, memory: bool) -> Result<(), GrimoireCssError> {
        if self.jobs == 0
            || self.jobs > super::build_workers::WorkerPermit::limit()
            || !(1..=1024).contains(&self.limits.pending_paths)
            || !(1..=2).contains(&self.limits.capture_attempts)
        {
            return Err(invalid("options exceed fixed limits or contain zero"));
        }
        if memory && !self.allowed_input_roots.is_empty() {
            return Err(invalid("memory sessions do not accept filesystem grants"));
        }
        Ok(())
    }
}
#[derive(Debug)]
pub enum Change {
    PathChanged(PathBuf),
    PathRemoved(PathBuf),
    DocumentChanged {
        uri: String,
        version: u64,
        text: String,
    },
    DocumentClosed {
        uri: String,
    },
    /// None reloads disk settings; Some replaces memory settings only.
    ConfigChanged(Option<MemorySettings>),
}
#[derive(Default, Debug)]
pub struct ChangeSet {
    pub changes: Vec<Change>,
}

/// Cheap immutable CSS view. Clones retain the original process output lease.
#[derive(Clone, Debug)]
pub struct CompiledOutput {
    pub name: String,
    pub content: Arc<SourceText>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum SessionDiagnostic {
    StaleDocuments(usize),
    Message(String),
}
#[derive(Debug, PartialEq, Eq)]
pub struct SessionCounters {
    pub capture_attempts: usize,
    pub captured_sources: Option<usize>,
    pub extracted_sources: Option<usize>,
    pub prepared_projects: Option<usize>,
    pub optimizer_calls: Option<usize>,
    pub rejected_stale_results: usize,
    pub reconciliation_runs: usize,
}
impl Default for SessionCounters {
    fn default() -> Self {
        Self {
            capture_attempts: 0,
            captured_sources: Some(0),
            extracted_sources: Some(0),
            prepared_projects: Some(0),
            optimizer_calls: Some(0),
            rejected_stale_results: 0,
            reconciliation_runs: 0,
        }
    }
}
#[derive(Debug)]
pub struct BuildReport {
    pub snapshot_id: u64,
    pub request_generation: u64,
    pub config_generation: u64,
    pub changed_artifacts: Vec<PathBuf>,
    pub unchanged_artifacts: Vec<PathBuf>,
    pub removed_artifacts: Vec<PathBuf>,
    pub compiled_outputs: Vec<CompiledOutput>,
    pub diagnostics: Vec<SessionDiagnostic>,
    pub counters: SessionCounters,
    pub reconciliation_required: bool,
}
#[derive(Clone, Default)]
pub struct Cancellation(BuildCancellation);
impl Cancellation {
    #[cfg(feature = "analyzer")]
    pub(crate) fn control(&self) -> &BuildCancellation {
        &self.0
    }
    pub(crate) fn signal_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.0.signal_flag()
    }
    pub(crate) fn is_cancelled(&self) -> bool {
        self.0.check().is_err()
    }
    pub fn cancel(&self) {
        self.0.cancel();
    }
}
/// Invalidates in-flight work only. Submit the corresponding ChangeSet separately.
#[derive(Clone)]
pub struct SessionRequest(RequestGeneration);
impl SessionRequest {
    pub fn invalidate(&self) -> Result<u64, GrimoireCssError> {
        self.0.advance()
    }
}
type Loader = Box<
    dyn FnMut(&SourceStore) -> Result<(super::ConfigFs, LightningCssOptimizer), GrimoireCssError>
        + Send,
>;
type Disk = DiskSession<LightningCssOptimizer, Loader>;

// Only the disk constructor roots this vtable. A consumer that creates memory
// sessions can therefore discard filesystem capture and publication code.
trait DiskEngine: Send {
    fn root(&self) -> &Path;
    fn build(&mut self, cancel: &BuildCancellation) -> Result<DiskReport, GrimoireCssError>;
    fn invalidate(&mut self, changes: Vec<Change>) -> Result<(), GrimoireCssError>;
    fn mark_config_dirty(&mut self);
    fn build_pending(&mut self, cancel: &BuildCancellation)
    -> Result<DiskReport, GrimoireCssError>;
    fn reconcile(&mut self, cancel: &BuildCancellation) -> Result<DiskReport, GrimoireCssError>;
    fn refresh_metadata(&mut self) -> Result<bool, GrimoireCssError>;
}

impl DiskEngine for Disk {
    fn root(&self) -> &Path {
        self.root()
    }
    fn build(&mut self, cancel: &BuildCancellation) -> Result<DiskReport, GrimoireCssError> {
        self.build(cancel)
    }
    fn invalidate(&mut self, changes: Vec<Change>) -> Result<(), GrimoireCssError> {
        self.invalidate(changes.into_iter().filter_map(|change| match change {
            Change::PathChanged(path) | Change::PathRemoved(path) => Some(path),
            _ => None,
        }))
    }
    fn mark_config_dirty(&mut self) {
        self.mark_config_dirty();
    }
    fn build_pending(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<DiskReport, GrimoireCssError> {
        self.build_pending(cancel)
    }
    fn reconcile(&mut self, cancel: &BuildCancellation) -> Result<DiskReport, GrimoireCssError> {
        self.reconcile(cancel)
    }
    fn refresh_metadata(&mut self) -> Result<bool, GrimoireCssError> {
        self.refresh_metadata()
    }
}

enum Engine {
    Disk(Box<dyn DiskEngine>),
    Memory(Box<MemorySession<LightningCssOptimizer>>),
}
pub struct BuildSession {
    engine: Engine,
    requests: RequestGeneration,
    _root: Option<RootPermit>,
    pending_messages: Vec<String>,
}
impl BuildSession {
    /// Reads existing config. No generated artifacts are written until build.
    pub fn open(root: impl AsRef<Path>, options: SessionOptions) -> Result<Self, GrimoireCssError> {
        options.validate(false)?;
        Self::open_admitted(root, options, Some(RootPermit::acquire()?))
    }
    /// Caller retains the witness until this session is dropped, under its serial root owner.
    #[cfg(feature = "analyzer")]
    pub(crate) fn open_shared_root(
        root: impl AsRef<Path>,
        options: SessionOptions,
        _witness: &RootPermit,
    ) -> Result<Self, GrimoireCssError> {
        options.validate(false)?;
        Self::open_admitted(root, options, None)
    }
    fn open_admitted(
        root: impl AsRef<Path>,
        options: SessionOptions,
        root_slot: Option<RootPermit>,
    ) -> Result<Self, GrimoireCssError> {
        let messages = crate::buffer::MessageScope::new();
        let root = std::path::absolute(root)?;
        let capture_root = root.clone();
        let loader: Loader = Box::new(move |store| capture_session_settings(&capture_root, store));
        let engine = DiskSession::open_with_limits(
            root,
            &options.allowed_input_roots,
            options.limits.pending_paths,
            options.limits.capture_attempts,
            loader,
        )?;
        let requests = engine.request_handle();
        Ok(Self {
            engine: Engine::Disk(Box::new(engine)),
            requests,
            _root: root_slot,
            pending_messages: messages.finish(),
        })
    }
    /// Each initial source has the URI `memory:<project>/<element>` and version 0.
    /// This operation and all memory session methods perform no filesystem I/O.
    pub fn open_in_memory(
        config: ConfigInMemory,
        options: SessionOptions,
    ) -> Result<Self, GrimoireCssError> {
        options.validate(true)?;
        let root_slot = RootPermit::acquire()?;
        let messages = crate::buffer::MessageScope::new();
        let optimizer = LightningCssOptimizer::new_from(
            config.browserslist_content.as_deref().unwrap_or_default(),
        )?;
        Ok(Self {
            engine: Engine::Memory(Box::new(MemorySession::new(config, optimizer)?)),
            requests: RequestGeneration::default(),
            _root: Some(root_slot),
            pending_messages: messages.finish(),
        })
    }
    pub fn request_handle(&self) -> SessionRequest {
        SessionRequest(self.requests.clone())
    }
    /// Number of materialized source slots, including invalid inputs and tombstones.
    /// Reads pending input when present; does not build or change session state.
    /// Disk sessions and unknown memory projects return InvalidSessionOperation.
    pub fn memory_document_slots(&self, project: usize) -> Result<usize, GrimoireCssError> {
        match &self.engine {
            Engine::Memory(engine) => engine.document_slots(project),
            Engine::Disk(_) => Err(invalid("slot query requires a memory session")),
        }
    }
    pub fn build(&mut self, cancel: &Cancellation) -> Result<BuildReport, GrimoireCssError> {
        let messages = crate::buffer::MessageScope::new();
        let result = match &mut self.engine {
            Engine::Disk(engine) => engine
                .build(&cancel.0)
                .map(|report| disk_report(report, engine.root())),
            Engine::Memory(engine) => {
                let control = self.requests.bind(&cancel.0);
                let ticket = control.request_generation().expect("bound request");
                engine.build(&control).map(|r| memory_report(r, ticket))
            }
        };
        self.report_messages(result, messages)
    }
    pub fn apply(
        &mut self,
        changes: ChangeSet,
        cancel: &Cancellation,
    ) -> Result<BuildReport, GrimoireCssError> {
        let messages = crate::buffer::MessageScope::new();
        cancel.0.check()?;
        // Validate mode and URI syntax for the whole set before touching pending state.
        for change in &changes.changes {
            match (&self.engine, change) {
                (
                    Engine::Disk(_),
                    Change::PathChanged(_) | Change::PathRemoved(_) | Change::ConfigChanged(None),
                ) => {}
                (
                    Engine::Memory(_),
                    Change::DocumentChanged { uri, .. } | Change::DocumentClosed { uri },
                ) => {
                    document_slot(uri)?;
                }
                (Engine::Memory(_), Change::ConfigChanged(Some(_))) => {}
                _ => return Err(invalid("change does not match session mode")),
            }
        }
        if !changes.changes.is_empty() {
            self.pending_messages.clear();
        }
        let result = match &mut self.engine {
            Engine::Disk(engine) => {
                let settings = changes
                    .changes
                    .iter()
                    .any(|c| matches!(c, Change::ConfigChanged(None)));
                engine.invalidate(changes.changes)?;
                if settings {
                    engine.mark_config_dirty();
                }
                let report = engine.build_pending(&cancel.0)?;
                Ok(disk_report(report, engine.root()))
            }
            Engine::Memory(engine) => {
                let ticket = if changes.changes.is_empty() {
                    self.requests.current()
                } else {
                    self.requests.advance()?
                };
                let control = self.requests.bind_ticket(&cancel.0, ticket);
                for change in changes.changes {
                    control.check()?;
                    match change {
                        Change::DocumentChanged { uri, version, text } => {
                            let (project, source) = document_slot(&uri)?;
                            engine.replace_document(project, source, version, Some(text))?;
                        }
                        Change::DocumentClosed { uri } => {
                            let (project, source) = document_slot(&uri)?;
                            engine.close_document(project, source)?;
                        }
                        Change::ConfigChanged(Some(settings)) => {
                            engine.replace_settings(settings, LightningCssOptimizer::new_from)?
                        }
                        _ => unreachable!("validated mode"),
                    }
                }
                engine.build(&control).map(|r| memory_report(r, ticket))
            }
        };
        self.report_messages(result, messages)
    }
    /// Disk verifies actual content and membership; memory retains immutable text.
    pub fn reconcile(&mut self, cancel: &Cancellation) -> Result<BuildReport, GrimoireCssError> {
        self.pending_messages.clear();
        let messages = crate::buffer::MessageScope::new();
        let mut report = match &mut self.engine {
            Engine::Disk(engine) => {
                let report = engine.reconcile(&cancel.0)?;
                disk_report(report, engine.root())
            }
            Engine::Memory(engine) => {
                let control = self.requests.bind(&cancel.0);
                memory_report(
                    engine.reconcile(&control)?,
                    control.request_generation().expect("bound request"),
                )
            }
        };
        report.counters.reconciliation_runs = 1;
        self.report_messages(Ok(report), messages)
    }
    pub(crate) fn refresh_metadata(&mut self) -> Result<bool, GrimoireCssError> {
        let _messages = crate::buffer::MessageScope::new();
        match &mut self.engine {
            Engine::Disk(engine) => engine.refresh_metadata(),
            Engine::Memory(_) => Err(invalid("metadata refresh requires a disk session")),
        }
    }
    fn report_messages(
        &mut self,
        result: Result<BuildReport, GrimoireCssError>,
        messages: crate::buffer::MessageScope,
    ) -> Result<BuildReport, GrimoireCssError> {
        let mut report = match result {
            Ok(report) => report,
            Err(error) => {
                self.pending_messages.clear();
                return Err(error);
            }
        };
        for message in std::mem::take(&mut self.pending_messages)
            .into_iter()
            .chain(messages.finish())
        {
            report.diagnostics.push(SessionDiagnostic::Message(message));
        }
        Ok(report)
    }
    /// Drop all input state; leave successfully published artifacts intact.
    pub fn close(self) {}
}
fn invalid(reason: &str) -> GrimoireCssError {
    GrimoireCssError::InvalidSessionOperation(reason.into())
}
fn document_slot(uri: &str) -> Result<(usize, usize), GrimoireCssError> {
    let (project, source) = uri
        .strip_prefix("memory:")
        .and_then(|value| value.split_once('/'))
        .ok_or_else(|| invalid("expected memory:<project>/<element> URI"))?;
    fn index(s: &str) -> Result<usize, GrimoireCssError> {
        if s.is_empty()
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(invalid("invalid memory URI index"));
        }
        s.parse().map_err(|_| invalid("memory URI index overflow"))
    }
    Ok((index(project)?, index(source)?))
}
fn disk_report(report: DiskReport, root: &Path) -> BuildReport {
    let relative = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_owned();
    BuildReport {
        snapshot_id: report.snapshot,
        request_generation: report.request_generation,
        config_generation: report.config_generation,
        changed_artifacts: report
            .paths(PublicationKind::Changed)
            .map(relative)
            .collect(),
        unchanged_artifacts: report
            .paths(PublicationKind::Unchanged)
            .map(relative)
            .collect(),
        removed_artifacts: report
            .paths(PublicationKind::Removed)
            .map(relative)
            .collect(),
        compiled_outputs: Vec::new(),
        diagnostics: Vec::new(),
        counters: SessionCounters {
            capture_attempts: report.capture_attempts,
            captured_sources: report.noop.then_some(0),
            extracted_sources: report.noop.then_some(0),
            prepared_projects: report.noop.then_some(0),
            optimizer_calls: report.noop.then_some(0),
            ..SessionCounters::default()
        },
        reconciliation_required: report.reconciliation_required,
    }
}
fn memory_report(report: MemoryReport, request: u64) -> BuildReport {
    let counters = SessionCounters {
        captured_sources: Some(report.counters.captured_sources),
        extracted_sources: Some(report.counters.extracted_sources),
        prepared_projects: Some(report.counters.prepared_projects),
        optimizer_calls: Some(report.counters.optimizer_calls),
        rejected_stale_results: report.stale_documents,
        ..SessionCounters::default()
    };
    let mut changed = Vec::new();
    let mut unchanged = Vec::new();
    for (index, output) in report.outputs.iter().enumerate() {
        if report.changed_projects.contains(&index) {
            changed.push(output.name.clone().into());
        } else {
            unchanged.push(output.name.clone().into());
        }
    }
    BuildReport {
        snapshot_id: report.snapshot,
        request_generation: request,
        config_generation: report.config_generation,
        changed_artifacts: changed,
        unchanged_artifacts: unchanged,
        removed_artifacts: Vec::new(),
        compiled_outputs: report
            .outputs
            .iter()
            .map(|o| CompiledOutput {
                name: o.name.clone(),
                content: o.content.clone(),
            })
            .collect(),
        diagnostics: if report.stale_documents == 0 {
            Vec::new()
        } else {
            vec![SessionDiagnostic::StaleDocuments(report.stale_documents)]
        },
        counters,
        reconciliation_required: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ConfigInMemoryEntry;
    // Root-cap assertions are process-wide; unrelated session tests serialize here.
    static SESSIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn config() -> ConfigInMemory {
        ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "main".into(),
                content: vec!["\"color:red\"".into()],
            }],
            variables: None,
            scrolls: None,
            custom_animations: Default::default(),
            browserslist_content: Some("defaults".into()),
        }
    }
    fn apply(session: &mut BuildSession, changes: Vec<Change>) -> BuildReport {
        session
            .apply(ChangeSet { changes }, &Cancellation::default())
            .unwrap()
    }
    fn edit(uri: &str, version: u64, text: &str) -> Change {
        Change::DocumentChanged {
            uri: uri.into(),
            version,
            text: text.into(),
        }
    }
    fn css(report: &BuildReport) -> &str {
        report.compiled_outputs[0].content.as_str()
    }
    #[test]
    fn memory_versions_close_recreate_and_new_slot_match_clean_css() {
        let _serial = SESSIONS.lock().unwrap();
        let mut session =
            BuildSession::open_in_memory(config(), SessionOptions::default()).unwrap();
        let first = session.build(&Cancellation::default()).unwrap();
        assert_eq!(first.config_generation, 1);
        assert_eq!(first.changed_artifacts, vec![PathBuf::from("main")]);
        assert!(first.removed_artifacts.is_empty() && !first.reconciliation_required);
        let blue = apply(&mut session, vec![edit("memory:0/0", 3, "\"color:blue\"")]);
        assert!(css(&blue).contains("blue"));
        assert!(css(&first).contains("red"));
        let stale = apply(&mut session, vec![edit("memory:0/0", 2, "\"color:green\"")]);
        assert_eq!(stale.snapshot_id, blue.snapshot_id);
        assert_eq!(
            stale.diagnostics,
            vec![SessionDiagnostic::StaleDocuments(1)]
        );
        assert_eq!(stale.counters.rejected_stale_results, 1);
        let closed = apply(
            &mut session,
            vec![Change::DocumentClosed {
                uri: "memory:0/0".into(),
            }],
        );
        assert_eq!(css(&closed), "");
        assert_eq!(closed.config_generation, 1);
        let stale_reopen = apply(&mut session, vec![edit("memory:0/0", 3, "\"color:green\"")]);
        assert_eq!(css(&stale_reopen), "");
        let recreated = apply(
            &mut session,
            vec![
                edit("memory:0/0", 4, "\"color:green\""),
                edit("memory:0/1", 1, "\"width:9px\""),
            ],
        );
        let mut clean = config();
        clean.projects[0].content = vec!["\"color:green\"".into(), "\"width:9px\"".into()];
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let expected = crate::core::CssBuilderInMemory::new(&clean, &optimizer)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(css(&recreated), expected[0].content);
        let noop = session.build(&Cancellation::default()).unwrap();
        assert_eq!(noop.counters, SessionCounters::default());
        assert_eq!(noop.unchanged_artifacts, vec![PathBuf::from("main")]);
        assert!(Arc::ptr_eq(
            &recreated.compiled_outputs[0].content,
            &noop.compiled_outputs[0].content
        ));
        let reconciled = session.reconcile(&Cancellation::default()).unwrap();
        assert_eq!(css(&reconciled), css(&noop));
        assert_eq!(reconciled.counters.extracted_sources, Some(2));
        assert_eq!(reconciled.counters.reconciliation_runs, 1);
        session.close();
        assert!(css(&first).contains("red"));
    }
    #[test]
    fn settings_failure_stays_dirty_and_preserves_committed_generation() {
        let _serial = SESSIONS.lock().unwrap();
        let mut cfg = config();
        cfg.projects[0].content = vec!["\"width:$wide\"".into()];
        cfg.variables = Some(vec![("wide".into(), "10px".into())]);
        let mut session = BuildSession::open_in_memory(cfg, SessionOptions::default()).unwrap();
        let old = session.build(&Cancellation::default()).unwrap();
        assert!(css(&old).contains("10px"));
        let bad = MemorySettings {
            browserslist_content: Some("definitely invalid browsers query xyz".into()),
            ..Default::default()
        };
        assert!(
            session
                .apply(
                    ChangeSet {
                        changes: vec![Change::ConfigChanged(Some(bad))]
                    },
                    &Cancellation::default()
                )
                .is_err()
        );
        assert!(session.build(&Cancellation::default()).is_err());
        let settings = MemorySettings {
            variables: Some(vec![("wide".into(), "20px".into())]),
            ..Default::default()
        };
        let updated = apply(&mut session, vec![Change::ConfigChanged(Some(settings))]);
        assert_eq!(updated.config_generation, old.config_generation + 1);
        assert!(css(&updated).contains("20px"));
        assert!(css(&old).contains("10px"));
        let stale = apply(&mut session, vec![edit("memory:0/0", 0, "\"color:red\"")]);
        assert_eq!(stale.snapshot_id, updated.snapshot_id);
        assert_eq!(
            stale.diagnostics,
            vec![SessionDiagnostic::StaleDocuments(1)]
        );
        let handle = session.request_handle();
        let ticket = handle.invalidate().unwrap();
        let result = session.build(&Cancellation::default()).unwrap();
        assert_eq!(result.request_generation, ticket);
        let cancelled = Cancellation::default();
        cancelled.cancel();
        assert!(matches!(
            session.apply(
                ChangeSet {
                    changes: vec![edit("memory:0/0", 1, "\"color:blue\"")]
                },
                &cancelled
            ),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(
            session.build(&Cancellation::default()).unwrap().snapshot_id,
            result.snapshot_id
        );
    }
    fn fixture() -> tempfile::TempDir {
        let root =
            tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        std::fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        std::fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
        std::fs::write(root.path().join("a.txt"), "\"color:red\"").unwrap();
        std::fs::write(root.path().join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&serde_json::json!({
            "optimize":true, "projects": [{"projectName":"main", "inputPaths":["*.txt"], "output":"out/main.css"}]
        })).unwrap()).unwrap();
        root
    }
    #[test]
    fn disk_open_is_readonly_reports_relative_paths_and_reconciles_overflow() {
        let _serial = SESSIONS.lock().unwrap();
        let root = fixture();
        let config_path = root.path().join("grimoire/config/grimoire.config.json");
        let before = std::fs::read(&config_path).unwrap();
        let mut session = BuildSession::open(
            root.path(),
            SessionOptions {
                limits: SessionLimits {
                    pending_paths: 1,
                    capture_attempts: 1,
                },
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!root.path().join("out").exists());
        assert_eq!(std::fs::read(&config_path).unwrap(), before);
        let first = session.build(&Cancellation::default()).unwrap();
        assert_eq!(first.counters.capture_attempts, 1);
        assert_eq!(first.changed_artifacts, vec![PathBuf::from("out/main.css")]);
        let wrong = session.apply(
            ChangeSet {
                changes: vec![
                    Change::PathChanged("a.txt".into()),
                    edit("memory:0/0", 1, "\"color:green\""),
                ],
            },
            &Cancellation::default(),
        );
        assert!(matches!(
            wrong,
            Err(GrimoireCssError::InvalidSessionOperation(_))
        ));
        assert_eq!(
            session.build(&Cancellation::default()).unwrap().snapshot_id,
            first.snapshot_id
        );
        std::fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        let changed = apply(&mut session, vec![Change::PathChanged("a.txt".into())]);
        assert!(
            std::fs::read_to_string(root.path().join("out/main.css"))
                .unwrap()
                .contains("blue")
        );
        assert!(changed.request_generation > first.request_generation);
        std::fs::write(root.path().join("b.txt"), "\"width:7px\"").unwrap();
        assert!(matches!(
            session.apply(
                ChangeSet {
                    changes: vec![
                        Change::PathChanged("b.txt".into()),
                        Change::PathRemoved("gone.txt".into())
                    ]
                },
                &Cancellation::default()
            ),
            Err(GrimoireCssError::ReconciliationRequired)
        ));
        let repaired = session.reconcile(&Cancellation::default()).unwrap();
        assert!(repaired.snapshot_id > changed.snapshot_id);
        assert!(
            std::fs::read_to_string(root.path().join("out/main.css"))
                .unwrap()
                .contains("7px")
        );
        let reloaded = apply(&mut session, vec![Change::ConfigChanged(None)]);
        assert!(reloaded.config_generation > repaired.config_generation);
        session.close();
        assert!(root.path().join("out/main.css").exists());
    }
    #[test]
    fn fifth_root_is_busy_until_close_and_invalid_options_never_consume_a_slot() {
        let _serial = SESSIONS.lock().unwrap();
        let mut sessions = Vec::new();
        for _ in 0..4 {
            sessions
                .push(BuildSession::open_in_memory(config(), SessionOptions::default()).unwrap());
        }
        assert!(matches!(
            BuildSession::open_in_memory(config(), SessionOptions::default()),
            Err(GrimoireCssError::ServerBusy)
        ));
        sessions.pop().unwrap().close();
        let replacement =
            BuildSession::open_in_memory(config(), SessionOptions::default()).unwrap();
        drop(replacement);
        drop(sessions);
        for jobs in [0, crate::core::build_workers::WorkerPermit::limit() + 1] {
            assert!(matches!(
                BuildSession::open_in_memory(
                    config(),
                    SessionOptions {
                        jobs,
                        ..Default::default()
                    }
                ),
                Err(GrimoireCssError::InvalidSessionOperation(_))
            ));
        }
        let mut memory = BuildSession::open_in_memory(config(), SessionOptions::default()).unwrap();
        for uri in [
            "memory:00/0",
            "memory:0/01",
            "memory:0/0/1",
            "memory:/0",
            "memory:0/999999999999999999999999999",
        ] {
            assert!(
                memory
                    .apply(
                        ChangeSet {
                            changes: vec![edit(uri, 1, "\"color:blue\"")]
                        },
                        &Cancellation::default()
                    )
                    .is_err()
            );
        }
        assert!(matches!(
            memory.apply(
                ChangeSet {
                    changes: vec![Change::PathRemoved("a.txt".into())]
                },
                &Cancellation::default()
            ),
            Err(GrimoireCssError::InvalidSessionOperation(_))
        ));
    }
    #[test]
    fn disk_apply_keeps_its_capture_ticket_after_newer_request_arrives() {
        let _serial = SESSIONS.lock().unwrap();
        let root = fixture();
        let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
        let first = session.build(&Cancellation::default()).unwrap();
        let handle = session.request_handle();
        if let Engine::Disk(engine) = &mut session.engine {
            std::fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
            engine
                .invalidate(vec![Change::PathChanged("a.txt".into())])
                .unwrap();
            handle.invalidate().unwrap();
            assert!(matches!(
                engine.build_pending(&BuildCancellation::default()),
                Err(GrimoireCssError::Cancelled)
            ));
            assert!(
                std::fs::read_to_string(root.path().join("out/main.css"))
                    .unwrap()
                    .contains("red")
            );
        } else {
            unreachable!()
        }
        let latest = session.build(&Cancellation::default()).unwrap();
        assert!(latest.snapshot_id > first.snapshot_id);
        assert!(
            std::fs::read_to_string(root.path().join("out/main.css"))
                .unwrap()
                .contains("blue")
        );
    }
    #[test]
    fn metadata_poll_uses_accepted_versions_and_keeps_events_during_commit() {
        let _serial = SESSIONS.lock().unwrap();
        let root = fixture();
        let main = root.path().join("grimoire/config/grimoire.config.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&main).unwrap()).unwrap();
        config["critical"] =
            serde_json::json!([{"fileToInlinePaths":["page.html"],"styles":["display:grid"]}]);
        config["lock"] = serde_json::json!(true);
        std::fs::write(&main, serde_json::to_vec(&config).unwrap()).unwrap();
        std::fs::write(
            root.path().join("page.html"),
            "<head></head><p class='color:red'>",
        )
        .unwrap();
        let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
        let new_file = root.path().join("b.txt");
        let report = crate::core::publisher::with_session_events(
            move |event, index, _| {
                if matches!(
                    event,
                    crate::core::publisher::PublicationEvent::AfterReplace
                ) && index == 0
                {
                    std::fs::write(&new_file, "\"width:23px\"").unwrap();
                }
            },
            || session.build(&Cancellation::default()),
        )
        .unwrap();
        assert!(
            session.refresh_metadata().unwrap(),
            "new glob member during commit must stay pending"
        );
        let next = session.build(&Cancellation::default()).unwrap();
        assert!(next.snapshot_id > report.snapshot_id);
        assert!(
            std::fs::read_to_string(root.path().join("out/main.css"))
                .unwrap()
                .contains("23px")
        );
        for _ in 0..3 {
            assert!(
                !session.refresh_metadata().unwrap(),
                "own HTML/lock/output writes must not loop"
            );
        }
        std::fs::write(
            root.path()
                .join("grimoire/config/grimoire.new.variables.json"),
            "{\"wide\":\"12px\"}",
        )
        .unwrap();
        assert!(
            session.refresh_metadata().unwrap(),
            "selected settings listing change"
        );
        session.build(&Cancellation::default()).unwrap();
        assert!(!session.refresh_metadata().unwrap());
        std::fs::write(root.path().join("a.txt"), "\"color:blue\"").unwrap();
        assert!(session.refresh_metadata().unwrap());
        session.build(&Cancellation::default()).unwrap();
        assert!(
            std::fs::read_to_string(root.path().join("out/main.css"))
                .unwrap()
                .contains("blue")
        );
    }
    #[test]
    fn session_reports_scope_messages_without_retaining_or_consuming_caller_logs() {
        let _serial = SESSIONS.lock().unwrap();
        let _caller_scope = crate::buffer::MessageScope::new();
        crate::buffer::add_message("caller-owned message".into());
        let root = fixture();
        std::fs::write(
            root.path()
                .join("grimoire/config/grimoire.extra.variables.json"),
            serde_json::to_vec(&serde_json::json!({"variables":{"wide":"10px"}})).unwrap(),
        )
        .unwrap();
        let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
        let first = session.build(&Cancellation::default()).unwrap();
        assert!(first.diagnostics.iter().any(|d| matches!(d, SessionDiagnostic::Message(m) if m.contains("Loaded external variables"))));
        for _ in 0..5 {
            let report = apply(&mut session, vec![Change::ConfigChanged(None)]);
            assert!(report.diagnostics.iter().any(|d| matches!(d, SessionDiagnostic::Message(m) if m.contains("Loaded external variables"))));
            assert_eq!(crate::buffer::read_messages(), vec!["caller-owned message"]);
            assert!(!session.refresh_metadata().unwrap());
            let noop = session.build(&Cancellation::default()).unwrap();
            assert!(noop.diagnostics.is_empty());
        }
        std::fs::write(
            root.path().join("grimoire/config/grimoire.config.json"),
            "{",
        )
        .unwrap();
        assert!(session.reconcile(&Cancellation::default()).is_err());
        assert_eq!(crate::buffer::read_messages(), vec!["caller-owned message"]);
    }
    mod cleanup_faults {
        use crate::core::publisher::{PublicationEvent, with_session_events};
        use crate::{
            BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, SessionOptions,
        };
        use serde_json::json;
        use std::{
            fs,
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
        };

        fn exercise(cancel_commit: bool) {
            let _serial = super::SESSIONS.lock().unwrap();
            for lock in [false, true] {
                for single in [false, true] {
                    let root =
                        tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
                            .unwrap();
                    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
                    fs::create_dir(root.path().join("sources")).unwrap();
                    fs::write(root.path().join("sources/a.txt"), "\"width:2px\"").unwrap();
                    fs::write(root.path().join("z.txt"), "\"height:3px\"").unwrap();
                    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
                    let mut first = json!({"projectName":"main","inputPaths":["sources/*.txt"],"output":"out/"});
                    if single {
                        first["output"] = json!("out/a.css");
                    }
                    let mut config = json!({"optimize":true,"lock":lock,"projects":[first,{"projectName":"other","inputPaths":["z.txt"],"output":"out/z.css"}]});
                    let cfg = root.path().join("grimoire/config/grimoire.config.json");
                    fs::write(&cfg, serde_json::to_vec(&config).unwrap()).unwrap();
                    let mut session =
                        BuildSession::open(root.path(), SessionOptions::default()).unwrap();
                    let initial = session.build(&Cancellation::default()).unwrap();
                    let old = root.path().join("out/a.css");
                    let other = root.path().join("out/z.css");
                    fs::remove_file(root.path().join("sources/a.txt")).unwrap();
                    config["projects"].as_array_mut().unwrap().remove(0);
                    fs::write(&cfg, serde_json::to_vec(&config).unwrap()).unwrap();
                    fs::write(root.path().join("z.txt"), "\"height:4px\"").unwrap();
                    let changes = || ChangeSet {
                        changes: vec![
                            Change::PathRemoved("sources/a.txt".into()),
                            Change::PathChanged("z.txt".into()),
                            Change::ConfigChanged(None),
                        ],
                    };
                    let cancel = Cancellation::default();
                    let signal = cancel.clone();
                    let watched = old.clone();
                    let fired = Arc::new(AtomicBool::new(false));
                    let observed = fired.clone();
                    let result = with_session_events(
                        move |event, _, areas| {
                            if matches!(event, PublicationEvent::AfterReplace)
                                && !watched.exists()
                                && !observed.swap(true, Ordering::SeqCst)
                            {
                                if cancel_commit {
                                    signal.cancel();
                                } else {
                                    let stage = areas
                                        .iter()
                                        .map(|area| area.join("z.css"))
                                        .find(|path| path.is_file())
                                        .expect("later native staged replacement");
                                    fs::remove_file(stage).unwrap();
                                }
                            }
                        },
                        || session.apply(changes(), &cancel),
                    );
                    assert!(
                        fired.load(Ordering::SeqCst),
                        "deletion hook was not reached"
                    );
                    if cancel_commit {
                        assert!(matches!(result, Err(GrimoireCssError::Cancelled)));
                    } else {
                        assert!(matches!(result, Err(GrimoireCssError::Io(_))), "{result:?}");
                    }
                    assert_eq!(fs::read_to_string(&old).unwrap(), ".width\\:2px{width:2px}");
                    assert_eq!(
                        fs::read_to_string(&other).unwrap(),
                        ".height\\:3px{height:3px}"
                    );
                    let retried = session.apply(changes(), &Cancellation::default()).unwrap();
                    assert!(retried.snapshot_id > initial.snapshot_id);
                    assert!(!old.exists());
                    assert_eq!(
                        fs::read_to_string(other).unwrap(),
                        ".height\\:4px{height:4px}"
                    );
                    if !lock {
                        assert!(!root.path().join("grimoire/grimoire.lock.json").exists());
                    }
                    session.close();
                }
            }
        }
        #[test]
        fn public_api_rejects_late_foreign_edit_after_initial_output_observation() {
            let _serial = super::SESSIONS.lock().unwrap();
            for lock in [true] {
                for single in [false, true] {
                    let root =
                        tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap())
                            .unwrap();
                    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
                    fs::write(root.path().join("a.txt"), "\"width:2px\"").unwrap();
                    fs::write(root.path().join("b.txt"), "\"height:3px\"").unwrap();
                    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
                    let mut project =
                        json!({"projectName":"main","inputPaths":["*.txt"],"output":"out/"});
                    if single {
                        project["output"] = json!("out/a.css");
                    }
                    let config = json!({"optimize":true,"lock":lock,"projects":[project]});
                    fs::write(
                        root.path().join("grimoire/config/grimoire.config.json"),
                        serde_json::to_vec(&config).unwrap(),
                    )
                    .unwrap();
                    let mut session =
                        BuildSession::open(root.path(), SessionOptions::default()).unwrap();
                    session.build(&Cancellation::default()).unwrap();
                    fs::write(root.path().join("b.txt"), "\"height:4px\"").unwrap();
                    let foreign = root.path().join("out/a.css");
                    let target = foreign.clone();
                    let fired = Arc::new(AtomicBool::new(false));
                    let observed = fired.clone();
                    let result = with_session_events(
                        move |event, _, _| {
                            if matches!(event, PublicationEvent::Staged)
                                && !observed.swap(true, Ordering::SeqCst)
                            {
                                fs::write(&target, "FOREIGN").unwrap();
                            }
                        },
                        || {
                            session.apply(
                                ChangeSet {
                                    changes: vec![Change::PathChanged("b.txt".into())],
                                },
                                &Cancellation::default(),
                            )
                        },
                    );
                    assert!(fired.load(Ordering::SeqCst));
                    assert!(result.is_err(), "late edit must reject publication");
                    assert_eq!(fs::read_to_string(&foreign).unwrap(), "FOREIGN");
                    session.close();
                }
            }
        }
        #[test]
        fn public_api_cancel_during_cleanup_rolls_back_and_can_retry() {
            exercise(true);
        }
        #[test]
        fn public_api_native_failure_during_cleanup_rolls_back_and_can_retry() {
            exercise(false);
        }
    }
}
