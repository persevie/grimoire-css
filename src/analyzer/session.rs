//! Root-owned captured sources and immutable query snapshots shared by adapters.
use super::Analyzer;
use crate::{
    Cancellation, GrimoireCssError, SourceFile,
    core::{
        ConfigFs,
        build_workers::WorkerPermit,
        cancellation::RequestGeneration,
        input_paths::{implicit_glob_match_allowed, implicit_input_suffix_allowed},
        parser::{IndexedSource, Parser, file_index::FileIndex},
        session_budget::{PendingPaths, RootPermit},
        source_store::{SourceRole, SourceStore},
    },
};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Invalidates running query work without mutating or relabelling an old snapshot.
#[derive(Clone)]
pub struct AnalysisRequest(RequestGeneration);
impl AnalysisRequest {
    pub fn invalidate(&self) -> Result<u64, GrimoireCssError> {
        self.0.advance()
    }
    pub fn generation(&self) -> u64 {
        self.0.current()
    }
}

pub(super) struct IndexedFile {
    pub(super) project: bool,
    pub(super) version: Option<i64>,
    pub(super) view: Result<Arc<IndexedSource>, String>,
}

pub struct AnalysisSnapshot {
    pub(super) root: PathBuf,
    pub(super) config: Arc<ConfigFs>,
    pub(super) files: BTreeMap<PathBuf, IndexedFile>,
    generation: u64,
    extracted_sources: usize,
}
impl AnalysisSnapshot {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Actual fresh extractions in the capture which produced this snapshot.
    pub fn extracted_sources(&self) -> usize {
        self.extracted_sources
    }
    pub fn file_count(&self) -> usize {
        self.files.values().filter(|file| file.project).count()
    }
    pub(super) fn project_files(
        &self,
    ) -> impl Iterator<Item = (&PathBuf, &Result<Arc<IndexedSource>, String>)> {
        self.files
            .iter()
            .filter(|(_, file)| file.project)
            .map(|(path, file)| (path, &file.view))
    }
    pub fn project_sources(&self) -> impl Iterator<Item = (&Path, Result<&IndexedSource, &str>)> {
        self.project_files().map(|(path, view)| {
            (
                path.as_path(),
                view.as_ref().map(Arc::as_ref).map_err(String::as_str),
            )
        })
    }
    pub fn document_version(&self, path: &Path) -> Option<i64> {
        self.files.get(path).and_then(|file| file.version)
    }
    #[cfg(feature = "lsp")]
    pub(crate) fn config_handle(&self) -> Arc<ConfigFs> {
        self.config.clone()
    }
    pub fn config(&self) -> &ConfigFs {
        &self.config
    }
    pub fn document(&self, path: &Path) -> Result<Option<&Arc<IndexedSource>>, GrimoireCssError> {
        self.files
            .get(path)
            .map(|entry| {
                entry
                    .view
                    .as_ref()
                    .map_err(|message| GrimoireCssError::InvalidInput(message.clone()))
            })
            .transpose()
    }
}

struct Document {
    version: i64,
    source: Arc<SourceFile>,
}

pub struct AnalysisSession {
    root: PathBuf,
    store: SourceStore,
    config: Arc<ConfigFs>,
    index: FileIndex,
    documents: BTreeMap<PathBuf, Document>,
    pending: PendingPaths,
    settings_dirty: bool,
    requests: RequestGeneration,
    _root_permit: Option<RootPermit>,
}
impl AnalysisSession {
    pub fn open(root: &Path) -> Result<Self, GrimoireCssError> {
        Self::open_admitted(root, Some(RootPermit::acquire()?))
    }
    pub(super) fn one_shot(root: &Path) -> Result<Self, GrimoireCssError> {
        Self::open_admitted(root, None)
    }
    fn open_admitted(root: &Path, permit: Option<RootPermit>) -> Result<Self, GrimoireCssError> {
        let root = std::fs::canonicalize(root)?;
        let store = SourceStore::new(&root);
        let config = Arc::new(ConfigFs::load_read_only_with_store(&root, &store)?);
        let store = store.fork_changed(&[])?;
        Ok(Self {
            root,
            store,
            config,
            index: FileIndex::new(),
            documents: BTreeMap::new(),
            pending: PendingPaths::new(1024),
            settings_dirty: false,
            requests: RequestGeneration::default(),
            _root_permit: permit,
        })
    }
    pub fn request_handle(&self) -> AnalysisRequest {
        AnalysisRequest(self.requests.clone())
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    fn absolute(&self, path: &Path) -> Result<PathBuf, GrimoireCssError> {
        document_path(&self.root, path)
    }
    pub fn invalidate(&mut self, paths: &[PathBuf]) -> Result<(), GrimoireCssError> {
        self.requests.advance()?;
        for path in paths {
            let path = self.absolute(path)?;
            self.settings_dirty |= self.store.settings_changed_by(&path)?;
            if !self.pending.insert(path) {
                self.pending.clear();
                self.settings_dirty = true;
                break;
            }
        }
        Ok(())
    }
    /// False means an equal/older editor version was ignored without invalidation.
    pub fn update_document(
        &mut self,
        path: &Path,
        version: i64,
        text: String,
    ) -> Result<bool, GrimoireCssError> {
        let path = self.absolute(path)?;
        if self
            .documents
            .get(&path)
            .is_some_and(|old| version <= old.version)
        {
            return Ok(false);
        }
        let source = Arc::new(SourceFile::new(
            Some(path.clone()),
            path.display().to_string(),
            text,
        )?);
        self.update_captured_document(&path, version, source)
    }
    pub(super) fn update_captured_document(
        &mut self,
        path: &Path,
        version: i64,
        source: Arc<SourceFile>,
    ) -> Result<bool, GrimoireCssError> {
        let path = self.absolute(path)?;
        if self
            .documents
            .get(&path)
            .is_some_and(|old| version <= old.version)
        {
            return Ok(false);
        }
        if source.path() != Some(path.as_path()) || source.content().is_none() {
            return Err(GrimoireCssError::InvalidInput(
                "Overlay requires admitted text at its document path".into(),
            ));
        }
        self.requests.advance()?;
        self.documents.insert(path, Document { version, source });
        Ok(true)
    }
    pub(super) fn invalidate_all(&mut self) -> Result<(), GrimoireCssError> {
        self.requests.advance()?;
        self.settings_dirty = true;
        Ok(())
    }
    pub fn close_document(&mut self, path: &Path) -> Result<(), GrimoireCssError> {
        let path = self.absolute(path)?;
        self.documents.remove(&path);
        self.invalidate(&[path])
    }
    /// Metadata refresh is explicit for non-editor consumers; it never proves a
    /// simultaneous filesystem snapshot or detects all same-metadata edits.
    pub fn refresh(&mut self) -> Result<(), GrimoireCssError> {
        match self.store.validate(1) {
            Ok(()) => Ok(()),
            Err(GrimoireCssError::SourceChanged { .. }) => {
                self.requests.advance()?;
                self.settings_dirty = true;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    fn unsaved_project_path(&self, path: &Path) -> Result<bool, GrimoireCssError> {
        if !self.documents.contains_key(path) {
            return Ok(false);
        }
        let options = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        for project in &self.config.projects {
            for raw in &project.input_paths {
                let literal = if Path::new(raw).is_absolute() {
                    PathBuf::from(raw)
                } else {
                    self.root.join(raw)
                };
                if !raw.contains(['*', '?', '[', ']']) {
                    let resolved = document_path(&self.root, &literal)?;
                    if path == resolved
                        || (resolved.is_dir()
                            && path.strip_prefix(&resolved).is_ok_and(|suffix| {
                                !project.exclude_implicit_inputs
                                    || implicit_input_suffix_allowed(suffix)
                            }))
                    {
                        return Ok(true);
                    }
                } else {
                    let pattern = if Path::new(raw).is_absolute() {
                        raw.clone()
                    } else {
                        format!(
                            "{}/{}",
                            glob::Pattern::escape(&self.root.to_string_lossy()),
                            raw
                        )
                    };
                    let pattern = glob::Pattern::new(&pattern)
                        .map_err(|error| GrimoireCssError::GlobPatternError(error.to_string()))?;
                    if pattern.matches_path_with(path, options)
                        && (!project.exclude_implicit_inputs
                            || implicit_glob_match_allowed(&self.root, raw, path))
                    {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
    pub fn snapshot(
        &mut self,
        cancel: &Cancellation,
    ) -> Result<Arc<AnalysisSnapshot>, GrimoireCssError> {
        let control = self.requests.bind(cancel.control());
        let _worker = WorkerPermit::acquire(Some(&control))?;
        self.capture_snapshot(&control)
    }
    pub(super) fn snapshot_unadmitted(
        &mut self,
        cancel: &Cancellation,
    ) -> Result<Arc<AnalysisSnapshot>, GrimoireCssError> {
        let control = self.requests.bind(cancel.control());
        self.capture_snapshot(&control)
    }
    fn capture_snapshot(
        &mut self,
        control: &crate::core::cancellation::BuildCancellation,
    ) -> Result<Arc<AnalysisSnapshot>, GrimoireCssError> {
        control.check()?;
        if self.settings_dirty {
            let store = self.store.fresh_attempt()?;
            let config = Arc::new(ConfigFs::load_read_only_with_store(&self.root, &store)?);
            self.config = config;
            self.store = store.fork_changed(&[])?;
            self.index.reset();
        } else if !self.pending.is_empty() {
            self.store = self.store.fork_changed(self.pending.as_slice())?;
        }
        let parser = Parser::new().with_scrolls(&self.config.scrolls);
        let mut paths = HashSet::new();
        for project in &self.config.projects {
            for pattern in &project.input_paths {
                control.check()?;
                for path in Analyzer::expand_input_pattern(
                    &self.root,
                    pattern,
                    project.exclude_implicit_inputs,
                )? {
                    if path.is_file() {
                        paths.insert(std::fs::canonicalize(path)?);
                    }
                }
            }
        }
        let mut selected = paths
            .into_iter()
            .map(|path| (path, true))
            .collect::<BTreeMap<_, _>>();
        for path in self.documents.keys() {
            selected.entry(path.clone()).or_insert(false);
        }
        let mut files = BTreeMap::new();
        let mut extracted = 0;
        for (path, selected_project) in selected {
            control.check()?;
            let project = selected_project || self.unsaved_project_path(&path)?;
            // Non-project settings use their config model, not source extraction.
            if !project && self.store.settings_changed_by(&path)? {
                continue;
            }
            let version = self.documents.get(&path).map(|document| document.version);
            let captured = if let Some(document) = self.documents.get(&path) {
                Ok(document.source.clone())
            } else {
                self.store
                    .capture(&path, SourceRole::Project)
                    .map(|(_, source)| source)
            };
            let view = captured.and_then(|source| {
                let (view, fresh) = self.index.indexed_source(&source, &parser, control)?;
                extracted += usize::from(fresh);
                if !self.documents.contains_key(&path) {
                    self.store
                        .release_project_text(&source, view.content_hash())?;
                }
                Ok(view)
            });
            // Resource/cancellation failures cannot become a successful partial snapshot.
            match view {
                Ok(view) => {
                    files.insert(
                        path,
                        IndexedFile {
                            project,
                            version,
                            view: Ok(view),
                        },
                    );
                }
                Err(
                    error @ (GrimoireCssError::Cancelled | GrimoireCssError::ResourceLimit { .. }),
                ) => return Err(error),
                Err(error) => {
                    files.insert(
                        path,
                        IndexedFile {
                            project,
                            version,
                            view: Err(error.to_string()),
                        },
                    );
                }
            }
        }
        control.check()?;
        let views = files
            .values()
            .filter_map(|entry| entry.view.as_ref().ok().cloned())
            .collect::<Vec<_>>();
        self.index.retain_queries(&views);
        let snapshot = Arc::new(AnalysisSnapshot {
            root: self.root.clone(),
            config: self.config.clone(),
            files,
            generation: control.request_generation().expect("bound query request"),
            extracted_sources: extracted,
        });
        self.pending.clear();
        self.settings_dirty = false;
        Ok(snapshot)
    }
}

/// Canonical keys include existing parent aliases for deleted/new editor files.
pub(super) fn document_path(root: &Path, path: &Path) -> Result<PathBuf, GrimoireCssError> {
    let path = std::path::absolute(if path.is_absolute() {
        path.to_owned()
    } else {
        root.join(path)
    })?;
    match std::fs::canonicalize(&path) {
        Ok(canonical) => Ok(canonical),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                match std::fs::canonicalize(parent) {
                    Ok(parent) => return Ok(parent.join(name)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Ok(path)
        }
        Err(error) => Err(error.into()),
    }
}
