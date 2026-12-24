//! Shared, bounded adapter owner. Notifications never wait for scanning/query work.
use super::{AnalysisSession, AnalysisSnapshot};
use crate::{
    BuildReport, BuildSession, Cancellation, GrimoireCssError, SessionOptions, SourceFile,
    core::{
        build_workers::WorkerPermit,
        session_budget::{PendingPaths, RootPermit},
        source_store::{SourceRole, SourceStore},
    },
};
use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone)]
struct Overlay {
    incarnation: u64,
    version: i64,
    source: Result<Arc<SourceFile>, Arc<GrimoireCssError>>,
}
struct Inputs {
    documents: BTreeMap<PathBuf, Overlay>,
    pending: PendingPaths,
    reconcile: bool,
    epoch: u64,
    next_incarnation: u64,
    active: Option<Cancellation>,
    closed: bool,
}
impl Inputs {
    fn changed(&mut self) -> Result<(), GrimoireCssError> {
        self.epoch = self
            .epoch
            .checked_add(1)
            .ok_or_else(|| GrimoireCssError::RuntimeError("analysis epoch overflow".into()))?;
        if let Some(cancel) = &self.active {
            cancel.cancel();
        }
        Ok(())
    }
    fn dirty(&mut self, path: PathBuf) {
        if !self.reconcile && !self.pending.insert(path) {
            self.pending.clear();
            self.reconcile = true;
        }
    }
}
#[derive(Default)]
struct Engine {
    session: Option<AnalysisSession>,
    incarnations: BTreeMap<PathBuf, u64>,
    build: Option<Box<BuildSession>>,
    build_epoch: Option<u64>,
    build_dirty: bool,
    analysis_epoch: Option<u64>,
}
/// Canonical root for tooling analysis and optional disk builds. One existing root permit.
pub struct AnalysisWorkspace {
    root: PathBuf,
    inputs: Mutex<Inputs>,
    engine: Mutex<Engine>,
    admitted: AtomicUsize,
    permit: Mutex<Option<RootPermit>>,
}
impl fmt::Debug for AnalysisWorkspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnalysisWorkspace")
            .field("root", &self.root)
            .field("admitted", &self.admitted.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}
fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, GrimoireCssError> {
    mutex
        .lock()
        .map_err(|_| GrimoireCssError::RuntimeError("analysis workspace lock poisoned".into()))
}
fn input_error(error: &GrimoireCssError) -> GrimoireCssError {
    match error {
        GrimoireCssError::ResourceLimit {
            resource,
            limit,
            span,
            source_file,
        } => GrimoireCssError::ResourceLimit {
            resource,
            limit: *limit,
            span: *span,
            source_file: source_file.clone(),
        },
        _ => GrimoireCssError::RuntimeError(format!("Editor input rejected: {error}")),
    }
}
impl AnalysisWorkspace {
    pub fn open(root: &Path) -> Result<Arc<Self>, GrimoireCssError> {
        let permit = RootPermit::acquire()?;
        let root = std::fs::canonicalize(root)?;
        if !root.is_dir() {
            return Err(GrimoireCssError::InvalidInput(
                "analysis root is not a directory".into(),
            ));
        }
        Ok(Arc::new(Self {
            root,
            inputs: Mutex::new(Inputs {
                documents: BTreeMap::new(),
                pending: PendingPaths::new(1024),
                reconcile: false,
                epoch: 0,
                next_incarnation: 0,
                active: None,
                closed: false,
            }),
            engine: Mutex::new(Engine::default()),
            admitted: AtomicUsize::new(0),
            permit: Mutex::new(Some(permit)),
        }))
    }
    fn ensure_open(&self) -> Result<(), GrimoireCssError> {
        if lock(&self.inputs)?.closed {
            Err(GrimoireCssError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn generation(&self) -> Result<u64, GrimoireCssError> {
        Ok(lock(&self.inputs)?.epoch)
    }
    pub fn document_path(&self, path: &Path) -> Result<PathBuf, GrimoireCssError> {
        super::session::document_path(&self.root, path)
    }
    pub fn document_version(&self, path: &Path) -> Result<Option<i64>, GrimoireCssError> {
        let path = self.document_path(path)?;
        Ok(lock(&self.inputs)?
            .documents
            .get(&path)
            .map(|doc| doc.version))
    }
    pub fn open_document(
        &self,
        path: &Path,
        version: i64,
        text: String,
    ) -> Result<(), GrimoireCssError> {
        self.ensure_open()?;
        let path = self.document_path(path)?;
        let source = SourceFile::new(Some(path.clone()), path.display().to_string(), text)
            .map(Arc::new)
            .map_err(Arc::new);
        let outcome = source
            .as_ref()
            .map(|_| ())
            .map_err(|error| input_error(error));
        let mut state = lock(&self.inputs)?;
        if state.closed {
            return Err(GrimoireCssError::Cancelled);
        }
        state.next_incarnation = state.next_incarnation.checked_add(1).ok_or_else(|| {
            GrimoireCssError::RuntimeError("document incarnation overflow".into())
        })?;
        let incarnation = state.next_incarnation;
        state.changed()?;
        state.documents.insert(
            path,
            Overlay {
                incarnation,
                version,
                source,
            },
        );
        outcome
    }
    pub fn change_document(
        &self,
        path: &Path,
        version: i64,
        text: String,
    ) -> Result<bool, GrimoireCssError> {
        self.ensure_open()?;
        let path = self.document_path(path)?;
        {
            let state = lock(&self.inputs)?;
            if state.closed {
                return Err(GrimoireCssError::Cancelled);
            }
            if state
                .documents
                .get(&path)
                .is_some_and(|old| version <= old.version)
            {
                return Ok(false);
            }
        }
        let source = SourceFile::new(Some(path.clone()), path.display().to_string(), text)
            .map(Arc::new)
            .map_err(Arc::new);
        let outcome = source
            .as_ref()
            .map(|_| ())
            .map_err(|error| input_error(error));
        let mut state = lock(&self.inputs)?;
        if state.closed {
            return Err(GrimoireCssError::Cancelled);
        }
        if state
            .documents
            .get(&path)
            .is_some_and(|old| version <= old.version)
        {
            return Ok(false);
        }
        let incarnation = if let Some(old) = state.documents.get(&path) {
            old.incarnation
        } else {
            state.next_incarnation = state.next_incarnation.checked_add(1).ok_or_else(|| {
                GrimoireCssError::RuntimeError("document incarnation overflow".into())
            })?;
            state.next_incarnation
        };
        state.changed()?;
        state.documents.insert(
            path,
            Overlay {
                incarnation,
                version,
                source,
            },
        );
        outcome.map(|_| true)
    }
    pub fn close_document(&self, path: &Path) -> Result<(), GrimoireCssError> {
        self.ensure_open()?;
        let path = self.document_path(path)?;
        let mut state = lock(&self.inputs)?;
        if state.closed {
            return Err(GrimoireCssError::Cancelled);
        }
        state.changed()?;
        state.documents.remove(&path);
        state.dirty(path);
        Ok(())
    }
    pub fn invalidate(&self, paths: &[PathBuf]) -> Result<(), GrimoireCssError> {
        self.ensure_open()?;
        let paths = paths
            .iter()
            .map(|path| self.document_path(path))
            .collect::<Result<Vec<_>, _>>()?;
        let mut state = lock(&self.inputs)?;
        if state.closed {
            return Err(GrimoireCssError::Cancelled);
        }
        state.changed()?;
        if paths.is_empty() {
            state.reconcile = true;
            state.pending.clear()
        } else {
            for path in paths {
                state.dirty(path)
            }
        }
        Ok(())
    }
    pub fn close(&self) -> Result<(), GrimoireCssError> {
        {
            let mut state = lock(&self.inputs)?;
            state.changed()?;
            state.closed = true;
            state.documents.clear();
            state.pending.clear();
        }
        match self.engine.try_lock() {
            Ok(mut engine) => {
                *engine = Engine::default();
                lock(&self.permit)?.take();
            }
            Err(std::sync::TryLockError::WouldBlock) => {}
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(GrimoireCssError::RuntimeError(
                    "analysis workspace lock poisoned".into(),
                ));
            }
        }
        Ok(())
    }
    /// Admission happens on the caller/event loop before a blocking job is spawned.
    pub fn task(self: &Arc<Self>) -> Result<AnalysisTask, GrimoireCssError> {
        let inputs = lock(&self.inputs)?;
        if inputs.closed {
            return Err(GrimoireCssError::Cancelled);
        }
        let epoch = inputs.epoch;
        self.admitted
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(1).filter(|next| *next <= 33)
            })
            .map_err(|_| GrimoireCssError::ServerBusy)?;
        Ok(AnalysisTask {
            workspace: self.clone(),
            cancel: Cancellation::default(),
            epoch,
        })
    }
}
/// An owned slot: at most one running and 32 queued tasks for this root.
pub struct AnalysisTask {
    workspace: Arc<AnalysisWorkspace>,
    cancel: Cancellation,
    epoch: u64,
}
impl Drop for AnalysisTask {
    fn drop(&mut self) {
        self.workspace.admitted.fetch_sub(1, Ordering::AcqRel);
    }
}
impl AnalysisTask {
    pub fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }
    #[cfg(feature = "mcp")]
    pub(crate) fn run<T>(
        self,
        work: impl FnOnce(&mut WorkspaceRequest<'_>) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        self.execute(work)
    }
    fn execute<T>(
        &self,
        work: impl FnOnce(&mut WorkspaceRequest<'_>) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        self.cancel.control().check()?;
        let mut engine = lock(&self.workspace.engine)?;
        let (epoch, documents, paths, reconcile) = {
            let mut inputs = lock(&self.workspace.inputs)?;
            if inputs.closed {
                *engine = Engine::default();
                lock(&self.workspace.permit)?.take();
                return Err(GrimoireCssError::Cancelled);
            }
            if inputs.epoch != self.epoch {
                return Err(GrimoireCssError::Cancelled);
            }
            inputs.active = Some(self.cancel.clone());
            (
                inputs.epoch,
                inputs.documents.clone(),
                inputs.pending.as_slice().to_vec(),
                inputs.reconcile,
            )
        };
        let (result, consumed, changed, built) = {
            let mut request = WorkspaceRequest {
                workspace: &self.workspace,
                engine: &mut engine,
                documents: &documents,
                paths: &paths,
                reconcile,
                epoch,
                cancel: &self.cancel,
                snapshot: None,
                consumed: false,
                changed: false,
                built: false,
            };
            let result = work(&mut request);
            (result, request.consumed, request.changed, request.built)
        };
        let mut inputs = lock(&self.workspace.inputs)?;
        inputs.active = None;
        if inputs.closed {
            *engine = Engine::default();
            lock(&self.workspace.permit)?.take();
        }
        self.cancel.control().check()?;
        if inputs.closed || inputs.epoch != epoch {
            return Err(GrimoireCssError::Cancelled);
        }
        if changed {
            inputs.epoch = inputs
                .epoch
                .checked_add(1)
                .ok_or_else(|| GrimoireCssError::RuntimeError("analysis epoch overflow".into()))?;
            inputs.pending.clear();
            inputs.reconcile = true;
        }
        if built {
            engine.build_epoch = Some(inputs.epoch);
        }
        if consumed {
            engine.analysis_epoch = Some(inputs.epoch);
        }
        let analysis_current =
            engine.session.is_none() || engine.analysis_epoch == Some(inputs.epoch);
        let build_current = engine.build.is_none() || engine.build_epoch == Some(inputs.epoch);
        if analysis_current && build_current {
            inputs.pending.clear();
            inputs.reconcile = false;
        }
        result
    }
    pub fn query<T>(
        self,
        work: impl FnOnce(&AnalysisSnapshot, &Cancellation) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        self.execute(|request| request.query(work))
    }
    pub fn model<T>(
        self,
        work: impl FnOnce(&Path, &Cancellation) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        self.execute(|request| request.model(work))
    }
    pub fn document(self, path: &Path) -> Result<Arc<SourceFile>, GrimoireCssError> {
        self.execute(|request| request.document(path))
    }
    /// Disk build uses saved inputs; editor overlays affect analysis only.
    pub fn build(self) -> Result<BuildReport, GrimoireCssError> {
        self.execute(|request| request.build())
    }
}

/// One admitted serial operation. A composite adapter request shares one snapshot.
pub(crate) struct WorkspaceRequest<'a> {
    workspace: &'a AnalysisWorkspace,
    engine: &'a mut Engine,
    documents: &'a BTreeMap<PathBuf, Overlay>,
    paths: &'a [PathBuf],
    reconcile: bool,
    epoch: u64,
    cancel: &'a Cancellation,
    snapshot: Option<Arc<AnalysisSnapshot>>,
    consumed: bool,
    changed: bool,
    built: bool,
}
impl WorkspaceRequest<'_> {
    fn snapshot(&mut self) -> Result<Arc<AnalysisSnapshot>, GrimoireCssError> {
        if let Some(snapshot) = &self.snapshot {
            return Ok(snapshot.clone());
        }
        for document in self.documents.values() {
            if let Err(error) = &document.source {
                return Err(input_error(error));
            }
        }
        if self.engine.session.is_none() {
            self.engine.session = Some(AnalysisSession::one_shot(&self.workspace.root)?);
        }
        let session = self
            .engine
            .session
            .as_mut()
            .expect("initialized analysis session");
        let expired = self
            .engine
            .incarnations
            .iter()
            .filter(|(path, incarnation)| {
                self.documents
                    .get(*path)
                    .is_none_or(|doc| doc.incarnation != **incarnation)
            })
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        for path in expired {
            session.close_document(&path)?;
            self.engine.incarnations.remove(&path);
        }
        for (path, doc) in self.documents {
            session.update_captured_document(
                path,
                doc.version,
                doc.source
                    .as_ref()
                    .map_err(|error| input_error(error))?
                    .clone(),
            )?;
            self.engine
                .incarnations
                .insert(path.clone(), doc.incarnation);
        }
        if self.engine.analysis_epoch != Some(self.epoch) {
            if self.reconcile {
                session.invalidate_all()?;
            } else if !self.paths.is_empty() {
                session.invalidate(self.paths)?;
            } else {
                session.refresh()?;
            }
        } else {
            session.refresh()?;
        }
        let snapshot = session.snapshot_unadmitted(self.cancel)?;
        self.consumed = true;
        self.engine.analysis_epoch = Some(self.epoch);
        self.snapshot = Some(snapshot.clone());
        Ok(snapshot)
    }
    pub(crate) fn query<T>(
        &mut self,
        work: impl FnOnce(&AnalysisSnapshot, &Cancellation) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        let _worker = WorkerPermit::acquire(Some(self.cancel.control()))?;
        let snapshot = self.snapshot()?;
        let result = work(&snapshot, self.cancel);
        self.cancel.control().check()?;
        result
    }
    pub(crate) fn model<T>(
        &mut self,
        work: impl FnOnce(&Path, &Cancellation) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        let _worker = WorkerPermit::acquire(Some(self.cancel.control()))?;
        let result = work(&self.workspace.root, self.cancel);
        self.cancel.control().check()?;
        result
    }
    pub(crate) fn document(&mut self, path: &Path) -> Result<Arc<SourceFile>, GrimoireCssError> {
        let path = self.workspace.document_path(path)?;
        if let Some(doc) = self.documents.get(&path) {
            self.cancel.control().check()?;
            return doc.source.clone().map_err(|error| input_error(&error));
        }
        self.model(|root, _| {
            SourceStore::new(root)
                .capture(&path, SourceRole::Project)
                .map(|(_, source)| source)
        })
    }
    fn edited(&mut self) {
        self.snapshot = None;
        self.engine.session = None;
        self.engine.incarnations.clear();
        self.engine.build_dirty = true;
        self.changed = true;
        self.built = false;
        self.consumed = false;
        self.engine.analysis_epoch = None;
    }
    #[cfg(feature = "mcp")]
    pub(crate) fn edit<T>(
        &mut self,
        work: impl FnOnce(&Path, &Cancellation) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        let result = self.model(work);
        self.edited();
        result
    }
    /// Domain mutation that owns its engine worker admission internally.
    #[cfg(feature = "mcp")]
    pub(crate) fn edit_with_engines<T>(
        &mut self,
        work: impl FnOnce(&Path) -> Result<T, GrimoireCssError>,
    ) -> Result<T, GrimoireCssError> {
        self.cancel.control().check()?;
        let result = work(&self.workspace.root);
        self.edited();
        self.cancel.control().check()?;
        result
    }
    #[cfg(feature = "mcp")]
    pub(crate) fn check_project(&mut self) -> Result<super::ProjectCheckResult, GrimoireCssError> {
        let config = self.model(|root, _| super::Analyzer::validate_config(root))?;
        if !config.valid {
            return Ok(super::Analyzer::invalid_project_check(config));
        }
        let (index, lint) = self.query(|snapshot, _| {
            Ok((
                super::Analyzer::index_snapshot(snapshot, 0)?,
                super::Analyzer::lint_snapshot(snapshot)?,
            ))
        })?;
        let build = self.build().map(|_| ());
        Ok(super::Analyzer::project_check_parts(
            config, index, lint, build,
        ))
    }
    pub(crate) fn build(&mut self) -> Result<BuildReport, GrimoireCssError> {
        self.cancel.control().check()?;
        let config = self
            .workspace
            .root
            .join("grimoire/config/grimoire.config.json");
        if !config.try_exists()? {
            // A missing config takes the CLI bootstrap transaction, which writes it.
            let result = crate::build(&self.workspace.root);
            self.edited();
            self.engine.build = None;
            result?;
        }
        if self.engine.build.is_none() {
            let permit = lock(&self.workspace.permit)?;
            let permit = permit.as_ref().ok_or(GrimoireCssError::Cancelled)?;
            self.engine.build = Some(Box::new(BuildSession::open_shared_root(
                &self.workspace.root,
                SessionOptions::default(),
                permit,
            )?));
        }
        let behind = self.engine.build_epoch != Some(self.epoch);
        let reconcile = self.engine.build_dirty || (behind && self.reconcile);
        let session = self
            .engine
            .build
            .as_mut()
            .expect("initialized disk session");
        let result = if reconcile {
            session.reconcile(self.cancel)
        } else if behind && !self.paths.is_empty() {
            let changes = crate::ChangeSet {
                changes: self
                    .paths
                    .iter()
                    .cloned()
                    .map(crate::Change::PathChanged)
                    .collect(),
            };
            session.apply(changes, self.cancel)
        } else {
            session.refresh_metadata()?;
            match session.build(self.cancel) {
                Err(GrimoireCssError::ReconciliationRequired) => session.reconcile(self.cancel),
                other => other,
            }
        };
        if result.is_ok() {
            self.engine.build_dirty = false;
            self.engine.build_epoch = Some(self.epoch);
            self.built = true;
        }
        result
    }
}
