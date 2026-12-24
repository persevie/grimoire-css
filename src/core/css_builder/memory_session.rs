//! Retained memory inputs, per-source contributions and atomic report replacement.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "Memory session tests exercise explicit close")
)]
use super::*;
use crate::core::{
    cancellation::BuildCancellation,
    output_budget::{OutputBudget, PROCESS_OUTPUT_BUDGET},
    parser::file_index::FileContribution,
    source_file::SourceText,
};

/// Generator settings change independently of versioned document content.
#[derive(Clone, Debug, Default)]
pub struct MemorySettings {
    pub variables: Option<Vec<(String, String)>>,
    pub scrolls: Option<std::collections::HashMap<String, crate::core::ScrollDefinition>>,
    pub custom_animations: std::collections::HashMap<String, String>,
    /// Browserslist queries. None sets no browser targets; use Some("defaults") explicitly.
    pub browserslist_content: Option<String>,
    /// The area and clause names of the project.
    pub names: crate::core::ProjectNames,
    /// The token mode of the project.
    pub tokens: crate::core::TokenPolicy,
    /// The tokens that the CSS of the project declares.
    pub css_tokens: crate::core::css_tokens::CssTokens,
}

#[derive(Clone)]
struct Document {
    version: u64,
    source: Option<Arc<SourceFile>>,
    contribution: Option<Arc<FileContribution>>,
    invalid: bool,
}

#[derive(Debug)]
pub(crate) struct MemoryOutput {
    pub(crate) name: String,
    pub(crate) content: Arc<SourceText>,
    expansion_cost: usize,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct MemoryCounters {
    pub(crate) captured_sources: usize,
    pub(crate) extracted_sources: usize,
    pub(crate) prepared_projects: usize,
    pub(crate) optimizer_calls: usize,
}

#[derive(Debug)]
pub(crate) struct MemoryReport {
    pub(crate) snapshot: u64,
    pub(crate) config_generation: u64,
    pub(crate) outputs: Arc<[Arc<MemoryOutput>]>,
    pub(crate) changed_projects: Vec<usize>,
    pub(crate) counters: MemoryCounters,
    pub(crate) stale_documents: usize,
}

struct Snapshot {
    documents: Vec<Vec<Document>>,
    outputs: Arc<[Arc<MemoryOutput>]>,
}

pub(crate) struct MemorySession<O> {
    context: MemoryBuildContext,
    optimizer: O,
    pending: Option<Vec<Vec<Document>>>,
    committed: Option<Snapshot>,
    snapshot: u64,
    pending_captures: usize,
    stale_documents: usize,
    output_budget: Arc<OutputBudget>,
    config_generation: u64,
    settings_dirty: bool,
    invalid_settings: bool,
}

impl<O: CssOptimizer> MemorySession<O> {
    pub(crate) fn document_slots(&self, project: usize) -> Result<usize, GrimoireCssError> {
        self.pending
            .as_ref()
            .or_else(|| self.committed.as_ref().map(|snapshot| &snapshot.documents))
            .and_then(|projects| projects.get(project))
            .map(Vec::len)
            .ok_or_else(|| invalid_operation("unknown memory project"))
    }

    pub(crate) fn new(config: ConfigInMemory, optimizer: O) -> Result<Self, GrimoireCssError> {
        Self::with_output_budget(config, optimizer, PROCESS_OUTPUT_BUDGET.clone())
    }
    fn with_output_budget(
        mut config: ConfigInMemory,
        optimizer: O,
        output_budget: Arc<OutputBudget>,
    ) -> Result<Self, GrimoireCssError> {
        crate::core::spell::check_scroll_definitions(&config.scrolls)?;
        let mut documents = Vec::with_capacity(config.projects.len());
        let mut captures = 0;
        for (project_index, project) in config.projects.iter_mut().enumerate() {
            let mut project_sources = Vec::with_capacity(project.content.len());
            for (source_index, text) in std::mem::take(&mut project.content).into_iter().enumerate()
            {
                let name = format!("memory:{project_index}/{source_index}");
                let source = Arc::new(SourceFile::new(None, name, text)?);
                project_sources.push(Document {
                    version: 0,
                    source: Some(source),
                    contribution: None,
                    invalid: false,
                });
                captures += 1;
            }
            documents.push(project_sources);
        }
        let context = MemoryBuildContext::new(config, Some(GenerationCache::shared()));
        // Validate generator settings without compiling or optimizing output.
        CssBuilderInMemory::with_scope(&context.config, &optimizer, context.cache.clone())?;
        Ok(Self {
            context,
            optimizer,
            pending: Some(documents),
            committed: None,
            snapshot: 0,
            pending_captures: captures,
            stale_documents: 0,
            output_budget,
            config_generation: 1,
            settings_dirty: false,
            invalid_settings: false,
        })
    }

    /// Capture into a pending slot. A failed capture cannot turn into a clean no-op.
    pub(crate) fn replace_document(
        &mut self,
        project: usize,
        source: usize,
        version: u64,
        text: Option<String>,
    ) -> Result<(), GrimoireCssError> {
        let projects = self
            .pending
            .as_ref()
            .or_else(|| self.committed.as_ref().map(|s| &s.documents))
            .expect("session has input state");
        let sources = projects
            .get(project)
            .ok_or_else(|| invalid_operation("unknown memory project"))?;
        if source > sources.len() {
            return Err(invalid_operation("unknown memory source"));
        }
        if let Some(current) = sources.get(source) {
            if version < current.version || (version == current.version && !current.invalid) {
                self.stale_documents += 1;
                return Ok(());
            }
        } else if projects.iter().map(Vec::len).sum::<usize>() == 10_000 {
            return Err(crate::core::input_limits::exceeded(
                "memory document slots",
                10_000,
                (0, 0),
            ));
        }
        self.ensure_pending();
        if source == self.pending.as_ref().unwrap()[project].len() {
            self.pending.as_mut().unwrap()[project].push(Document {
                version,
                source: None,
                contribution: None,
                invalid: true,
            });
        }
        let document = &mut self.pending.as_mut().unwrap()[project][source];
        document.version = version;
        document.invalid = true;
        document.contribution = None;
        document.source = match text {
            Some(text) => {
                let source = SourceFile::new(None, format!("memory:{project}/{source}"), text)?;
                self.pending_captures += 1;
                Some(Arc::new(source))
            }
            None => None,
        };
        document.invalid = false;
        Ok(())
    }

    fn ensure_pending(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(
                self.committed
                    .as_ref()
                    .expect("initialized session")
                    .documents
                    .clone(),
            );
        }
    }
    pub(crate) fn close_document(
        &mut self,
        project: usize,
        source: usize,
    ) -> Result<(), GrimoireCssError> {
        let current = self
            .pending
            .as_ref()
            .or_else(|| self.committed.as_ref().map(|s| &s.documents))
            .and_then(|projects| projects.get(project))
            .and_then(|sources| sources.get(source))
            .ok_or_else(|| invalid_operation("unknown memory source"))?;
        if current.source.is_none() && !current.invalid {
            return Ok(());
        }
        self.ensure_pending();
        let current = &mut self.pending.as_mut().unwrap()[project][source];
        current.source = None;
        current.contribution = None;
        current.invalid = false;
        Ok(())
    }
    pub(crate) fn replace_settings(
        &mut self,
        settings: MemorySettings,
        make_optimizer: impl FnOnce(&str) -> Result<O, GrimoireCssError>,
    ) -> Result<(), GrimoireCssError> {
        self.ensure_pending();
        self.invalid_settings = true;
        self.settings_dirty = true;
        let config = ConfigInMemory {
            projects: self
                .context
                .config
                .projects
                .iter()
                .map(|p| crate::core::ConfigInMemoryEntry {
                    name: p.name.clone(),
                    content: Vec::new(),
                })
                .collect(),
            variables: settings.variables,
            scrolls: settings.scrolls,
            custom_animations: settings.custom_animations,
            browserslist_content: settings.browserslist_content,
            names: settings.names,
            tokens: settings.tokens,
            css_tokens: settings.css_tokens,
        };
        crate::core::spell::check_scroll_definitions(&config.scrolls)?;
        let optimizer = make_optimizer(config.browserslist_content.as_deref().unwrap_or_default())?;
        let context = MemoryBuildContext::new(config, Some(GenerationCache::shared()));
        CssBuilderInMemory::with_scope(&context.config, &optimizer, context.cache.clone())?;
        let old_names = self.context.config.scrolls.as_ref();
        let new_names = context.config.scrolls.as_ref();
        let same_names = old_names.map_or(0, |names| names.len())
            == new_names.map_or(0, |names| names.len())
            && old_names
                .into_iter()
                .flat_map(|names| names.keys())
                .all(|name| new_names.is_some_and(|names| names.contains_key(name)));
        if !same_names {
            for document in self.pending.as_mut().unwrap().iter_mut().flatten() {
                document.contribution = None;
            }
        }
        self.context = context;
        self.optimizer = optimizer;
        self.invalid_settings = false;
        Ok(())
    }
    pub(crate) fn reconcile(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<MemoryReport, GrimoireCssError> {
        cancel.check()?;
        self.ensure_pending();
        for document in self.pending.as_mut().unwrap().iter_mut().flatten() {
            document.contribution = None;
        }
        self.build(cancel)
    }

    pub(crate) fn build(
        &mut self,
        cancel: &BuildCancellation,
    ) -> Result<MemoryReport, GrimoireCssError> {
        cancel.check()?;
        if self.invalid_settings {
            return Err(invalid_operation("pending memory settings are invalid"));
        }
        if self.pending.is_none() {
            return Ok(MemoryReport {
                snapshot: self.snapshot,
                config_generation: self.config_generation,
                outputs: self.committed.as_ref().unwrap().outputs.clone(),
                changed_projects: Vec::new(),
                counters: MemoryCounters::default(),
                stale_documents: std::mem::take(&mut self.stale_documents),
            });
        }
        let _worker = crate::core::build_workers::WorkerPermit::acquire(Some(cancel))?;
        let next_snapshot = self
            .snapshot
            .checked_add(1)
            .ok_or_else(|| GrimoireCssError::RuntimeError("session snapshot overflow".into()))?;
        let next_generation = if self.settings_dirty {
            self.config_generation.checked_add(1).ok_or_else(|| {
                GrimoireCssError::RuntimeError("config generation overflow".into())
            })?
        } else {
            self.config_generation
        };
        let documents = self.pending.as_mut().unwrap();
        let parser = Parser::new().with_scrolls(&self.context.config.scrolls);
        let mut counters = MemoryCounters {
            captured_sources: self.pending_captures,
            ..MemoryCounters::default()
        };
        let builder = CssBuilderInMemory::with_scope(
            &self.context.config,
            &self.optimizer,
            self.context.cache.clone(),
        )?;
        builder.css_builder.begin_build()?;
        let mut outputs = Vec::with_capacity(documents.len());
        let mut changed_projects = Vec::new();
        for (index, sources) in documents.iter_mut().enumerate() {
            cancel.check()?;
            if sources.iter().any(|source| source.invalid) {
                return Err(GrimoireCssError::SourceChanged {
                    path: format!("memory:{index}").into(),
                });
            }
            let previous = self.committed.as_ref().map(|s| &s.documents[index]);
            let unchanged = !self.settings_dirty
                && previous.is_some_and(|previous| {
                    previous.len() == sources.len()
                        && previous.iter().zip(sources.iter()).all(|(old, new)| {
                            old.version == new.version
                                && (new.source.is_none() || new.contribution.is_some())
                                && match (&old.source, &new.source) {
                                    (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                                    (None, None) => true,
                                    _ => false,
                                }
                        })
                });
            if unchanged {
                let output = self.committed.as_ref().unwrap().outputs[index].clone();
                builder
                    .css_builder
                    .charge_cached(output.expansion_cost, (0, 0), &None)?;
                outputs.push(output);
                continue;
            }
            for document in sources.iter_mut() {
                cancel.check()?;
                if document.contribution.is_none()
                    && let Some(source) = &document.source
                {
                    counters.extracted_sources += 1;
                    document.contribution = Some(FileContribution::from_source_cancellable(
                        source, &parser, cancel,
                    )?);
                }
            }
            let (css, cost) =
                self.context
                    .compile_project(&builder.css_builder, sources, cancel)?;
            counters.prepared_projects += 1;
            counters.optimizer_calls += 1;
            cancel.check()?;
            let reservation = self.output_budget.reserve(css.len())?;
            let content = Arc::new(SourceText::prepared(
                css.into_boxed_str(),
                reservation,
                None,
            ));
            let output = Arc::new(MemoryOutput {
                name: self.context.config.projects[index].name.clone(),
                content,
                expansion_cost: cost,
            });
            if self
                .committed
                .as_ref()
                .is_none_or(|old| old.outputs[index].content.as_str() != output.content.as_str())
            {
                changed_projects.push(index);
            }
            outputs.push(output);
        }
        cancel.check()?;
        let outputs: Arc<[Arc<MemoryOutput>]> = outputs.into();
        self.committed = Some(Snapshot {
            documents: self.pending.take().unwrap(),
            outputs: outputs.clone(),
        });
        self.snapshot = next_snapshot;
        self.config_generation = next_generation;
        self.settings_dirty = false;
        self.pending_captures = 0;
        Ok(MemoryReport {
            snapshot: self.snapshot,
            config_generation: self.config_generation,
            outputs,
            changed_projects,
            counters,
            stale_documents: std::mem::take(&mut self.stale_documents),
        })
    }

    pub(crate) fn close(self) {}
}

fn invalid_operation(reason: &str) -> GrimoireCssError {
    GrimoireCssError::InvalidSessionOperation(reason.into())
}

impl MemoryBuildContext {
    fn compile_project(
        &self,
        builder: &CssBuilder<'_>,
        sources: &[Document],
        cancel: &BuildCancellation,
    ) -> Result<(String, usize), GrimoireCssError> {
        let mut seen = HashSet::new();
        let shared = HashSet::new();
        let mut batches = Vec::new();
        for document in sources {
            cancel.check()?;
            let (Some(source), Some(contribution)) = (&document.source, &document.contribution)
            else {
                continue;
            };
            let mut ignored_count = 0;
            for (_, message) in &contribution.ignored {
                super::report_ambient_problem(source, Some(message), &mut ignored_count);
            }
            let mut classes = Vec::new();
            contribution.collect_classes_for_build(&mut classes, &mut seen, |raw, span| {
                let problem =
                    builder.ambient_problem(raw, span, &shared, &self.config.scrolls, source)?;
                Ok(super::report_ambient_problem(
                    source,
                    problem.as_deref(),
                    &mut ignored_count,
                ))
            })?;
            batches.push(builder.prepare_cached_classes(
                &self.cache,
                classes,
                &shared,
                &self.config.scrolls,
                Some(source.clone()),
                false,
            )?);
        }
        let uses: Vec<_> = batches
            .iter()
            .flat_map(|batch| &batch.tokens)
            .filter_map(|token| {
                token.rules.as_ref().map(|rules| PreparedRuleUse {
                    rules,
                    token: &token.token,
                    span: token.span,
                    source: token.source.as_ref(),
                })
            })
            .collect();
        cancel.check()?;
        let css = builder.combine_prepared_to_optimized_css_string(&uses)?;
        cancel.check()?;
        let cost = batches.iter().map(|batch| batch.expansion_cost()).sum();
        for batch in &batches {
            batch.retain(builder, &self.cache);
        }
        Ok((css, cost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        core::{ConfigInMemoryEntry, ScrollDefinition},
        infrastructure::LightningCssOptimizer,
    };
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    struct Observed {
        native: LightningCssOptimizer,
        calls: Arc<AtomicUsize>,
        cancel: BuildCancellation,
        armed: Arc<AtomicBool>,
    }
    impl Observed {
        fn new() -> Self {
            Self {
                native: LightningCssOptimizer::new_from("defaults").unwrap(),
                calls: Arc::new(AtomicUsize::new(0)),
                cancel: BuildCancellation::default(),
                armed: Arc::new(AtomicBool::new(false)),
            }
        }
    }
    impl CssOptimizer for Observed {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let result = self.native.optimize(css);
            if self.armed.load(Ordering::Acquire) {
                self.cancel.cancel();
            }
            result
        }
        fn validate(&self, css: &str) -> Result<(), GrimoireCssError> {
            self.native.validate(css)
        }
        fn settings_identity(&self) -> Option<String> {
            self.native.settings_identity()
        }
    }
    fn config() -> ConfigInMemory {
        ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![
                ConfigInMemoryEntry {
                    name: "a".into(),
                    content: vec!["\"color:red\"".into(), "\"color:blue color:red\"".into()],
                },
                ConfigInMemoryEntry {
                    name: "b".into(),
                    content: vec!["\"width:10px\"".into()],
                },
            ],
            variables: None,
            scrolls: None,
            custom_animations: HashMap::new(),
            browserslist_content: Some("defaults".into()),
        }
    }
    #[test]
    fn ordinary_noop_does_not_wait_for_busy_build_workers() {
        let _serial = crate::core::build_workers::TEST_ALL_SLOTS.lock().unwrap();
        use crate::core::build_workers::WorkerPermit;
        let mut session = MemorySession::new(config(), Observed::new()).unwrap();
        let first = session.build(&BuildCancellation::default()).unwrap();
        let snapshot = first.snapshot;
        let held: Vec<_> = (0..WorkerPermit::limit())
            .map(|_| WorkerPermit::acquire(None).unwrap())
            .collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let child = std::thread::spawn(move || {
            let result = session.build(&BuildCancellation::default());
            tx.send(result.map(|report| (report.snapshot, report.counters)))
                .unwrap();
        });
        let result = rx.recv_timeout(std::time::Duration::from_millis(100));
        drop(held);
        child.join().unwrap();
        let (actual, counters) = result.unwrap().unwrap();
        assert_eq!(actual, snapshot);
        assert_eq!(counters, MemoryCounters::default());
    }

    fn css(report: &MemoryReport, project: usize) -> &str {
        report.outputs[project].content.as_str()
    }
    fn assert_clean(report: &MemoryReport, config: &ConfigInMemory) {
        let optimizer = LightningCssOptimizer::new_from("defaults").unwrap();
        let clean = CssBuilderInMemory::new_with_cache(config, &optimizer, None)
            .unwrap()
            .build()
            .unwrap();
        for (actual, expected) in report.outputs.iter().zip(&clean) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.content.as_str(), expected.content);
        }
        assert_eq!(report.outputs.len(), clean.len());
    }

    #[test]
    fn one_hundred_noops_do_no_work_and_keep_outputs_and_source_identity() {
        let optimizer = Observed::new();
        let calls = optimizer.calls.clone();
        let mut session = MemorySession::new(config(), optimizer).unwrap();
        assert!(
            session
                .context
                .config
                .projects
                .iter()
                .all(|p| p.content.is_empty())
        );
        let first = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(
            first.counters,
            MemoryCounters {
                captured_sources: 3,
                extracted_sources: 3,
                prepared_projects: 2,
                optimizer_calls: 2
            }
        );
        assert_eq!(
            css(&first, 0),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        assert_clean(&first, &config());
        let source = session.committed.as_ref().unwrap().documents[0][0]
            .source
            .as_ref()
            .unwrap()
            .clone();
        let contribution = session.committed.as_ref().unwrap().documents[0][0]
            .contribution
            .as_ref()
            .unwrap()
            .clone();
        for _ in 0..100 {
            let report = session.build(&BuildCancellation::default()).unwrap();
            assert_eq!(report.snapshot, first.snapshot);
            assert_eq!(report.counters, MemoryCounters::default());
            assert!(report.changed_projects.is_empty());
            assert!(Arc::ptr_eq(&first.outputs, &report.outputs));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        let retained = &session.committed.as_ref().unwrap().documents[0][0];
        assert!(Arc::ptr_eq(&source, retained.source.as_ref().unwrap()));
        assert!(Arc::ptr_eq(
            &contribution,
            retained.contribution.as_ref().unwrap()
        ));
    }

    #[test]
    fn dirty_source_alone_is_extracted_and_duplicate_rules_keep_canonical_order() {
        let optimizer = Observed::new();
        let calls = optimizer.calls.clone();
        let mut session = MemorySession::new(config(), optimizer).unwrap();
        let first = session.build(&BuildCancellation::default()).unwrap();
        let sibling = session.committed.as_ref().unwrap().documents[0][1]
            .contribution
            .as_ref()
            .unwrap()
            .clone();
        session
            .replace_document(0, 0, 1, Some("\"color:green\"".into()))
            .unwrap();
        let edited = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(
            edited.counters,
            MemoryCounters {
                captured_sources: 1,
                extracted_sources: 1,
                prepared_projects: 1,
                optimizer_calls: 1
            }
        );
        assert_eq!(edited.changed_projects, vec![0]);
        assert!(Arc::ptr_eq(&first.outputs[1], &edited.outputs[1]));
        assert!(Arc::ptr_eq(
            &sibling,
            session.committed.as_ref().unwrap().documents[0][1]
                .contribution
                .as_ref()
                .unwrap()
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(
            css(&edited, 0),
            ".color\\:blue{color:#00f}.color\\:green{color:green}.color\\:red{color:red}"
        );
        let mut clean = config();
        clean.projects[0].content[0] = "\"color:green\"".into();
        assert_clean(&edited, &clean);
        assert_eq!(
            css(&first, 0),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        session
            .replace_document(0, 0, 1, Some("\"color:yellow\"".into()))
            .unwrap();
        let stale = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(stale.stale_documents, 1);
        assert_eq!(stale.snapshot, edited.snapshot);
        assert_eq!(stale.counters, MemoryCounters::default());
        session.replace_document(0, 0, 2, None).unwrap();
        let deleted = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(deleted.counters.extracted_sources, 0);
        assert_eq!(
            css(&deleted, 0),
            ".color\\:blue{color:#00f}.color\\:red{color:red}"
        );
        session
            .replace_document(0, 0, 3, Some("\"color:red\"".into()))
            .unwrap();
        assert_clean(
            &session.build(&BuildCancellation::default()).unwrap(),
            &config(),
        );
    }

    #[test]
    fn cancellation_and_malformed_source_keep_last_report_and_pending_input() {
        let optimizer = Observed::new();
        let cancel = optimizer.cancel.clone();
        let armed = optimizer.armed.clone();
        let calls = optimizer.calls.clone();
        let mut session = MemorySession::new(config(), optimizer).unwrap();
        let first = session.build(&BuildCancellation::default()).unwrap();
        session
            .replace_document(0, 0, 1, Some("\"color:green\"".into()))
            .unwrap();
        armed.store(true, Ordering::Release);
        assert!(matches!(
            session.build(&cancel),
            Err(GrimoireCssError::Cancelled)
        ));
        assert!(session.pending.is_some());
        assert_eq!(session.snapshot, first.snapshot);
        assert!(Arc::ptr_eq(
            &session.committed.as_ref().unwrap().outputs,
            &first.outputs
        ));
        let before = calls.load(Ordering::Relaxed);
        assert!(matches!(
            session.build(&cancel),
            Err(GrimoireCssError::Cancelled)
        ));
        assert_eq!(calls.load(Ordering::Relaxed), before);
        armed.store(false, Ordering::Release);
        let recovered = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(recovered.snapshot, first.snapshot + 1);
        assert!(css(&recovered, 0).contains("color:green"));
        session
            .replace_document(0, 0, 2, Some("<p class='color:red]'>".into()))
            .unwrap();
        let error = session.build(&BuildCancellation::default()).unwrap_err();
        assert_eq!(error.source().unwrap().name(), "memory:0/0");
        assert_eq!(session.snapshot, recovered.snapshot);
        assert!(Arc::ptr_eq(
            &session.committed.as_ref().unwrap().outputs,
            &recovered.outputs
        ));
        session
            .replace_document(0, 0, 3, Some("\"color:red\"".into()))
            .unwrap();
        assert_clean(
            &session.build(&BuildCancellation::default()).unwrap(),
            &config(),
        );
    }

    #[test]
    fn returned_output_keeps_quota_until_last_owner_after_session_close() {
        let exact = ".color\\:red{color:red}".len();
        let budget = Arc::new(OutputBudget::new(exact));
        let mut config = config();
        config.projects.truncate(1);
        config.projects[0].content = vec!["\"color:red\"".into()];
        let mut session =
            MemorySession::with_output_budget(config.clone(), Observed::new(), budget.clone())
                .unwrap();
        let report = session.build(&BuildCancellation::default()).unwrap();
        let retained = report.outputs[0].content.clone();
        session.close();
        let mut next = MemorySession::with_output_budget(config, Observed::new(), budget).unwrap();
        assert!(matches!(
            next.build(&BuildCancellation::default()),
            Err(GrimoireCssError::ResourceLimit {
                resource: "prepared output bytes",
                ..
            })
        ));
        drop(report);
        assert!(next.build(&BuildCancellation::default()).is_err());
        drop(retained);
        assert_eq!(
            css(&next.build(&BuildCancellation::default()).unwrap(), 0),
            ".color\\:red{color:red}"
        );
    }

    #[test]
    fn rejected_capture_stays_dirty_until_body_is_resubmitted() {
        let mut session = MemorySession::new(config(), Observed::new()).unwrap();
        let first = session.build(&BuildCancellation::default()).unwrap();
        let error = session
            .replace_document(
                0,
                0,
                1,
                Some("x".repeat(crate::core::input_limits::MAX_SOURCE_BYTES + 1)),
            )
            .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "source bytes",
                ..
            }
        ));
        assert!(matches!(
            session.build(&BuildCancellation::default()),
            Err(GrimoireCssError::SourceChanged { .. })
        ));
        assert_eq!(session.snapshot, first.snapshot);
        assert!(Arc::ptr_eq(
            &session.committed.as_ref().unwrap().outputs,
            &first.outputs
        ));
        session
            .replace_document(0, 0, 1, Some("\"color:green\"".into()))
            .unwrap();
        let retried = session.build(&BuildCancellation::default()).unwrap();
        assert_eq!(retried.snapshot, first.snapshot + 1);
        assert!(css(&retried, 0).contains("color:green"));
    }

    #[test]
    fn reused_project_still_charges_aggregate_expansion_limit() {
        let mut config = config();
        config.scrolls = Some(HashMap::from([(
            "many".into(),
            ScrollDefinition {
                spells: vec!["color:red".into(); 100_000],
                spells_by_args: None,
                declared_property: false,
            },
        )]));
        config.projects[0].content = vec!["many".into()];
        config.projects[1].content = vec![String::new()];
        let mut session = MemorySession::new(config, Observed::new()).unwrap();
        let first = session.build(&BuildCancellation::default()).unwrap();
        session
            .replace_document(1, 0, 1, Some("\"width:10px\"".into()))
            .unwrap();
        let error = session.build(&BuildCancellation::default()).unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "expanded CSS pieces",
                limit: 100_000,
                ..
            }
        ));
        assert_eq!(session.snapshot, first.snapshot);
        assert!(Arc::ptr_eq(
            &session.committed.as_ref().unwrap().outputs,
            &first.outputs
        ));
    }
}
