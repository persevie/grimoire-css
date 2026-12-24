//! Compile source strings without filesystem access.

use std::collections::HashSet;
use std::sync::Arc;

use crate::core::{
    CssOptimizer, GrimoireCssError,
    capture_budget::{CaptureBudget, PROCESS_CAPTURE_BUDGET},
    compiled_css::CompiledCssInMemory,
    config::config_in_memory::ConfigInMemory,
    parser::Parser,
    source_file::SourceFile,
};

use super::{
    CssBuilder, PreparedRuleUse,
    generation_cache::{CacheScope, GenerationCache, SharedCache},
};

#[path = "memory_session.rs"]
pub(crate) mod session;

/// Manages CSS compilation purely in memory
pub struct CssBuilderInMemory<'a> {
    css_builder: CssBuilder<'a>,
    config: &'a ConfigInMemory,
    parser: Parser,
    cache: CacheScope,
}

/// Full immutable settings and one generation across short-lived builders.
pub(crate) struct MemoryBuildContext {
    config: ConfigInMemory,
    cache: CacheScope,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Tests build directly from the memory context")
)]
impl MemoryBuildContext {
    pub(crate) fn new(config: ConfigInMemory, cache: Option<SharedCache>) -> Self {
        Self {
            config,
            cache: CacheScope::new(cache),
        }
    }

    pub(crate) fn build<O: CssOptimizer>(
        &self,
        optimizer: &O,
    ) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
        CssBuilderInMemory::with_scope(&self.config, optimizer, self.cache.clone())?.build()
    }
}

impl<'a> CssBuilderInMemory<'a> {
    pub fn new<O: CssOptimizer>(
        config: &'a ConfigInMemory,
        optimizer: &'a O,
    ) -> Result<Self, GrimoireCssError> {
        Self::new_with_cache(config, optimizer, Some(GenerationCache::shared()))
    }

    pub(crate) fn new_with_cache<O: CssOptimizer>(
        config: &'a ConfigInMemory,
        optimizer: &'a O,
        cache: Option<SharedCache>,
    ) -> Result<Self, GrimoireCssError> {
        Self::with_scope(config, optimizer, CacheScope::new(cache))
    }

    fn with_scope<O: CssOptimizer>(
        config: &'a ConfigInMemory,
        optimizer: &'a O,
        cache: CacheScope,
    ) -> Result<Self, GrimoireCssError> {
        crate::core::spell::check_scroll_definitions(&config.scrolls)?;
        let css_builder = CssBuilder::new(optimizer, &config.variables, &config.custom_animations)?
            .with_names(&config.names)?
            .with_tokens(&config.tokens)?
            .with_css_tokens(&config.css_tokens)?;
        let parser = Parser::new().with_scrolls(&config.scrolls);

        Ok(Self {
            css_builder,
            config,
            parser,
            cache,
        })
    }

    /// Compile each configured project into its own named output.
    pub fn build(&mut self) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
        let _worker = crate::core::build_workers::WorkerPermit::acquire(None)?;
        self.build_with_budget(&PROCESS_CAPTURE_BUDGET)
    }

    fn build_with_budget(
        &mut self,
        budget: &Arc<CaptureBudget>,
    ) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
        // Admit the entire logical input snapshot before generation. Earlier
        // projects cannot release content to bypass the aggregate limit.
        let sources = self
            .config
            .projects
            .iter()
            .map(|project| {
                project
                    .content
                    .iter()
                    .map(|content| {
                        SourceFile::capture(None, &project.name, content, budget).map(Arc::new)
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.css_builder.begin_build()?;
        let mut results = Vec::new();

        for (project, sources) in self.config.projects.iter().zip(&sources) {
            let mut seen_class_names = HashSet::new();
            let shared_spells = HashSet::new();
            let mut spells = Vec::new();
            let mut batches = Vec::new();

            // Source rank precedes class-context priority. Each element keeps its
            // own quote state and byte spans; only raw-token dedup crosses sources.
            for source in sources {
                let content = source.content().expect("captured memory text").as_str();
                let mut class_names = Vec::new();
                let mut ignored_count = 0;
                self.parser
                    .collect_candidates_filtered(
                        content,
                        &mut class_names,
                        &mut seen_class_names,
                        |raw, span, problem| {
                            let problem = match problem {
                                Some(message) => Some(message),
                                None => self.css_builder.ambient_problem(
                                    raw,
                                    span,
                                    &shared_spells,
                                    &self.config.scrolls,
                                    source,
                                )?,
                            };
                            Ok(report_ambient_problem(
                                source,
                                problem.as_deref(),
                                &mut ignored_count,
                            ))
                        },
                    )
                    .map_err(|error| error.with_source(source.clone()))?;

                if self.cache.enabled() {
                    batches.push(self.css_builder.prepare_cached_classes(
                        &self.cache,
                        class_names,
                        &shared_spells,
                        &self.config.scrolls,
                        Some(source.clone()),
                        false,
                    )?);
                } else {
                    spells.extend(self.css_builder.expand_classes(
                        class_names,
                        &shared_spells,
                        &self.config.scrolls,
                        Some(source.clone()),
                    )?);
                }
            }

            // Combine spells into CSS
            // Avoid validate() + optimize() double-parsing for the common success path.
            let css = if self.cache.enabled() {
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
                let css = self
                    .css_builder
                    .combine_prepared_to_optimized_css_string(&uses)?;
                for batch in &batches {
                    batch.retain(&self.css_builder, &self.cache);
                }
                css
            } else {
                self.css_builder
                    .combine_spells_to_optimized_css_string(&spells)?
            };

            results.push(CompiledCssInMemory {
                name: project.name.clone(),
                content: css,
            });
        }

        Ok(results)
    }
}

fn report_ambient_problem(
    source: &SourceFile,
    problem: Option<&str>,
    ignored_count: &mut usize,
) -> bool {
    let Some(message) = problem else {
        return true;
    };
    if *ignored_count < crate::core::parser::file_index::MAX_IGNORED_PER_SOURCE {
        crate::buffer::add_message(format!("warning: {}: {message}", source.name()));
        *ignored_count += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn owned_context_reuses_generation_and_changed_full_config_cannot_reuse_old_rules() {
        let cache = GenerationCache::shared();
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let settings = optimizer.settings_identity();
        let mut config = memory_config(&["\"width:$size\""]);
        config.variables = Some(vec![("size".into(), "10px".into())]);
        let context = MemoryBuildContext::new(config.clone(), Some(cache.clone()));
        assert_eq!(
            context.build(&optimizer).unwrap()[0].content,
            ".width\\:\\$size{width:10px}"
        );
        let original = context
            .cache
            .get(settings.as_deref(), "width:$size")
            .unwrap();
        assert_eq!(
            context.build(&optimizer).unwrap()[0].content,
            ".width\\:\\$size{width:10px}"
        );
        let reused = context
            .cache
            .get(settings.as_deref(), "width:$size")
            .unwrap();
        assert!(
            Arc::ptr_eq(&original, &reused),
            "ephemeral builder must reuse the context generation"
        );
        config.variables = Some(vec![("size".into(), "20px".into())]);
        let changed = MemoryBuildContext::new(config.clone(), Some(cache));
        assert_eq!(
            changed.build(&optimizer).unwrap()[0].content,
            ".width\\:\\$size{width:20px}"
        );
        let replacement = changed
            .cache
            .get(settings.as_deref(), "width:$size")
            .unwrap();
        assert!(!Arc::ptr_eq(&original, &replacement));
        let clean = CssBuilderInMemory::new_with_cache(&config, &optimizer, None)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            changed.build(&optimizer).unwrap()[0].content,
            clean[0].content
        );
    }

    #[test]
    fn full_config_generation_replaces_transitive_variable_animation_and_browser_results() {
        let cache = GenerationCache::shared();
        for (color, end, browsers) in [
            ("red", "1", "defaults"),
            ("blue", "0.5", "defaults"),
            ("blue", "0.5", "ie 11"),
        ] {
            let mut config = memory_config(&["\"card width:$size animation:1s_p05motion\""]);
            config.variables = Some(vec![(
                "size".into(),
                if color == "red" { "10px" } else { "20px" }.into(),
            )]);
            config.scrolls = Some(HashMap::from([
                (
                    "card".into(),
                    ScrollDefinition {
                        spells: vec!["leaf".into()],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
                (
                    "leaf".into(),
                    ScrollDefinition {
                        spells: vec![format!("color:{color}")],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
            ]));
            config.custom_animations.insert(
                "p05motion".into(),
                format!("@keyframes p05motion{{from{{opacity:0}}to{{opacity:{end}}}}}.GRIMOIRE_CSS_ANIMATION{{animation:1s p05motion;}}"),
            );
            config.browserslist_content = Some(browsers.into());
            let optimizer =
                crate::infrastructure::LightningCssOptimizer::new_from(browsers).unwrap();
            let mut builder =
                CssBuilderInMemory::new_with_cache(&config, &optimizer, Some(cache.clone()))
                    .unwrap();
            let cold = builder.build().unwrap().remove(0).content;
            assert!(
                cold.contains(if color == "red" {
                    ".card{color:red}"
                } else {
                    ".card{color:#00f}"
                }),
                "{cold}"
            );
            assert!(
                cold.contains(&format!("opacity:{end}"))
                    || (end == "0.5" && cold.contains("opacity:.5")),
                "{cold}"
            );
            assert!(
                cold.contains(if color == "red" {
                    "width:10px"
                } else {
                    "width:20px"
                }),
                "{cold}"
            );
            assert!(cold.contains("@keyframes p05motion"));
            assert!(cache.lock().unwrap().entries() >= 2);
            assert_eq!(builder.build().unwrap()[0].content, cold);
            let mut uncached =
                CssBuilderInMemory::new_with_cache(&config, &optimizer, None).unwrap();
            assert_eq!(uncached.build().unwrap()[0].content, cold);
        }
        // Same names but a changed transitive definition must expose its cycle.
        let mut broken = memory_config(&["class=\"card\""]);
        broken.scrolls = Some(HashMap::from([(
            "card".into(),
            ScrollDefinition {
                spells: vec!["card".into()],
                spells_by_args: None,
                declared_property: false,
            },
        )]));
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let error = CssBuilderInMemory::new_with_cache(&broken, &optimizer, Some(cache))
            .unwrap()
            .build()
            .unwrap_err();
        assert!(error.to_string().contains("Cycle detected"));
        assert!(error.source().is_some());
    }

    #[test]
    fn cache_capacity_and_unknown_optimizer_do_not_change_css_or_errors() {
        let optimizer = crate::infrastructure::LightningCssOptimizer::new_from("defaults").unwrap();
        let config =
            memory_config(&["\"color:red sm__color:blue width:mrs(10px_20px_400px_800px)\""]);
        let mut normal = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let expected = normal.build().unwrap().remove(0).content;
        for _ in 0..2 {
            assert_eq!(normal.build().unwrap()[0].content, expected);
        }
        let cache = GenerationCache::reduced(1);
        let mut no_store =
            CssBuilderInMemory::new_with_cache(&config, &optimizer, Some(cache.clone())).unwrap();
        for _ in 0..2 {
            assert_eq!(no_store.build().unwrap()[0].content, expected);
        }
        assert_eq!(cache.lock().unwrap().entries(), 0);
        let opaque = MockOptimizer;
        let cache = GenerationCache::shared();
        let mut builder =
            CssBuilderInMemory::new_with_cache(&config, &opaque, Some(cache.clone())).unwrap();
        let first = builder.build().unwrap().remove(0).content;
        assert_eq!(builder.build().unwrap()[0].content, first);
        assert_eq!(cache.lock().unwrap().entries(), 0);
        let malformed = memory_config(&["<p class='color:red]'>"]);
        let error = CssBuilderInMemory::new_with_cache(&malformed, &optimizer, Some(cache))
            .unwrap()
            .build()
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
    }

    #[test]
    fn expansion_limit_is_build_wide_across_sources_and_projects_before_generation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Observed(AtomicUsize);
        impl CssOptimizer for Observed {
            fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(css.into())
            }
            fn validate(&self, _: &str) -> Result<(), GrimoireCssError> {
                Ok(())
            }
        }
        for separate_projects in [false, true] {
            let mut config = memory_config(&["branch"]);
            config.scrolls = Some(HashMap::from([
                (
                    "leaf".into(),
                    ScrollDefinition {
                        spells: vec!["color:red".into(); 100],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
                (
                    "branch".into(),
                    ScrollDefinition {
                        spells: vec!["leaf".into(); 1000],
                        spells_by_args: None,
                        declared_property: false,
                    },
                ),
            ]));
            if separate_projects {
                config.projects.push(ConfigInMemoryEntry {
                    name: "second".into(),
                    content: vec!["\"color:blue\"".into()],
                });
            } else {
                config.projects[0].content.push("\"color:blue\"".into());
            }
            let optimizer = Observed(AtomicUsize::new(0));
            let error = CssBuilderInMemory::new(&config, &optimizer)
                .unwrap()
                .build()
                .unwrap_err();
            assert!(matches!(
                error,
                GrimoireCssError::ResourceLimit {
                    resource: "expanded CSS pieces",
                    limit: 100_000,
                    ..
                }
            ));
            assert_eq!(
                error.source().unwrap().content().unwrap().as_str(),
                "\"color:blue\""
            );
            assert_eq!(
                optimizer.0.load(Ordering::Relaxed),
                usize::from(separate_projects)
            );
        }
    }

    use super::*;
    use crate::core::ScrollDefinition;
    use crate::core::config::config_in_memory::ConfigInMemoryEntry;
    use std::collections::HashMap;

    fn memory_config(elements: &[&str]) -> ConfigInMemory {
        ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "memory".into(),
                content: elements.iter().map(|text| (*text).to_owned()).collect(),
            }],
            variables: None,
            scrolls: None,
            custom_animations: HashMap::new(),
            browserslist_content: None,
        }
    }

    #[test]
    fn memory_snapshot_respects_exact_bytes_and_counts_equal_and_empty_elements() {
        let budget = Arc::new(CaptureBudget::new(22, 2));
        let optimizer = MockOptimizer;
        let config = memory_config(&["\"color:red\"", "\"color:red\""]);
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        for _ in 0..2 {
            let result = builder.build_with_budget(&budget).unwrap();
            assert_eq!(result[0].content, ".color\\:red{color:red;}");
        }
        let config = memory_config(&["\"color:red\"", "\"color:red\"", ""]);
        let error = CssBuilderInMemory::new(&config, &optimizer)
            .unwrap()
            .build_with_budget(&budget)
            .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "captured files",
                limit: 2,
                ..
            }
        ));
        assert!(error.source().unwrap().content().is_none());
    }

    #[test]
    fn memory_snapshot_rejects_across_projects_before_generation_and_releases_partial_capture() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct ObservedOptimizer(AtomicUsize);
        impl CssOptimizer for ObservedOptimizer {
            fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(css.to_owned())
            }
            fn validate(&self, _: &str) -> Result<(), GrimoireCssError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        }
        let budget = Arc::new(CaptureBudget::new(11, 2));
        let optimizer = ObservedOptimizer(AtomicUsize::new(0));
        let mut config = memory_config(&["\"color:red\""]);
        config.projects.push(ConfigInMemoryEntry {
            name: "second".into(),
            content: vec!["x".into()],
        });
        let error = CssBuilderInMemory::new(&config, &optimizer)
            .unwrap()
            .build_with_budget(&budget)
            .unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "captured content bytes",
                limit: 11,
                ..
            }
        ));
        assert_eq!(error.source().unwrap().name(), "second");
        assert_eq!(
            optimizer.0.load(Ordering::Relaxed),
            0,
            "no project generation before full admission"
        );
        config.projects.pop();
        CssBuilderInMemory::new(&config, &optimizer)
            .unwrap()
            .build_with_budget(&budget)
            .unwrap();
        assert_eq!(
            optimizer.0.load(Ordering::Relaxed),
            1,
            "failed candidate must release partial admission"
        );
    }

    #[test]
    fn memory_error_and_diagnostic_share_content_until_the_final_owner_drops() {
        use crate::infrastructure::GrimoireCssDiagnostic;
        use miette::Diagnostic;
        let malformed = "<p class='color:red]'>";
        let budget = Arc::new(CaptureBudget::new(malformed.len(), 1));
        let optimizer = MockOptimizer;
        let error = {
            let config = memory_config(&[malformed]);
            CssBuilderInMemory::new(&config, &optimizer)
                .unwrap()
                .build_with_budget(&budget)
                .unwrap_err()
        };
        let retained = error.source().unwrap().content().unwrap().clone();
        let diagnostic = GrimoireCssDiagnostic::from(&error);
        let src = match &diagnostic {
            GrimoireCssDiagnostic::InvalidSpellFormat { src: Some(src), .. }
            | GrimoireCssDiagnostic::CompileError { src: Some(src), .. } => src,
            _ => panic!("expected sourced malformed-token diagnostic"),
        };
        assert!(
            Arc::ptr_eq(src.content().unwrap(), &retained),
            "rendering must not copy content"
        );
        let mut rendered = String::new();
        miette::GraphicalReportHandler::new()
            .render_report(&mut rendered, &diagnostic)
            .unwrap();
        assert!(rendered.contains("color:red]") && diagnostic.source_code().is_some());
        drop(error);
        let config = memory_config(&["\"color:red\""]);
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        assert!(builder.build_with_budget(&budget).is_err());
        drop(diagnostic);
        assert!(
            builder.build_with_budget(&budget).is_err(),
            "escaped content Arc retains charge"
        );
        drop(retained);
        assert_eq!(
            builder.build_with_budget(&budget).unwrap()[0].content,
            ".color\\:red{color:red;}"
        );
    }

    struct MockOptimizer;

    impl CssOptimizer for MockOptimizer {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            Ok(css.to_string())
        }

        fn validate(&self, _css: &str) -> Result<(), GrimoireCssError> {
            Ok(())
        }
    }

    #[test]
    fn test_builder_empty_config() {
        let config = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![],
            variables: None,
            scrolls: None,
            custom_animations: HashMap::new(),
            browserslist_content: None,
        };

        let optimizer = MockOptimizer;
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let result = builder.build().unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn oversized_memory_source_is_not_cloned_into_an_error_snapshot() {
        let config = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "oversized".into(),
                content: vec![" ".repeat(64 * 1024 * 1024 + 1)],
            }],
            variables: None,
            scrolls: None,
            custom_animations: HashMap::new(),
            browserslist_content: None,
        };
        let optimizer = MockOptimizer;
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let error = builder.build().unwrap_err();
        assert!(matches!(
            error,
            GrimoireCssError::ResourceLimit {
                resource: "source bytes",
                limit: 67108864,
                ..
            }
        ));
        let source = error.source().unwrap();
        assert_eq!(source.name(), "oversized");
        assert!(source.content().is_none());
    }

    #[test]
    fn test_builder_with_simple_project() {
        let config = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "test".to_string(),
                content: vec!["<p class='display:flex'>".to_string()],
            }],
            variables: None,
            scrolls: None,
            custom_animations: HashMap::new(),
            browserslist_content: None,
        };

        let optimizer = MockOptimizer;
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let result = builder.build().unwrap();

        println!("result: {result:?}");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, "test");
        assert!(result[0].content.eq(".display\\:flex{display:flex;}"));
    }

    #[test]
    fn test_builder_with_plain_scroll_invocation() {
        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "complex-card".to_string(),
            ScrollDefinition {
                spells: vec![
                    "height:$".to_string(),
                    "color:$".to_string(),
                    "width:$".to_string(),
                ],
                spells_by_args: None,
                declared_property: false,
            },
        );

        let config = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "test".to_string(),
                content: vec!["<div class=\"complex-card:120px_red_100px\"></div>".to_string()],
            }],
            variables: None,
            scrolls: Some(scrolls_map),
            custom_animations: HashMap::new(),
            browserslist_content: None,
        };

        let optimizer = MockOptimizer;
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let result = builder.build().unwrap();

        assert_eq!(result.len(), 1);
        let css = &result[0].content;

        // Expanded properties bind to the named scroll invocation selector.
        assert!(css.contains(".complex-card\\:120px\\_red\\_100px{height:120px;}"));
        assert!(css.contains(".complex-card\\:120px\\_red\\_100px{color:red;}"));
        assert!(css.contains(".complex-card\\:120px\\_red\\_100px{width:100px;}"));

        assert!(!css.contains(".height\\:120px"));
        assert!(!css.contains(".color\\:red"));
        assert!(!css.contains(".width\\:100px"));
    }

    #[test]
    fn test_builder_with_plain_scroll_invocation_with_prefixes() {
        let mut scrolls_map: HashMap<String, ScrollDefinition> = HashMap::new();
        scrolls_map.insert(
            "complex-card".to_string(),
            ScrollDefinition {
                spells: vec![
                    "height:$".to_string(),
                    "color:$".to_string(),
                    "width:$".to_string(),
                ],
                spells_by_args: None,
                declared_property: false,
            },
        );

        let config = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "test".to_string(),
                // Prefixes live on the scroll invocation and must apply to all expanded spells.
                // - md__      => @media (min-width: 768px)
                // - {:hover_>_p} => ":hover > p" clause
                content: vec![
                    "<div class=\"md__{:hover_>_p}complex-card:120px_red_100px\"></div>"
                        .to_string(),
                ],
            }],
            variables: None,
            scrolls: Some(scrolls_map),
            custom_animations: HashMap::new(),
            browserslist_content: None,
        };

        let optimizer = MockOptimizer;
        let mut builder = CssBuilderInMemory::new(&config, &optimizer).unwrap();
        let result = builder.build().unwrap();

        assert_eq!(result.len(), 1);
        let css = &result[0].content;

        // Ensure the area prefix becomes a media query.
        assert!(css.contains("@media (min-width: 768px)"));
        // Ensure the clause survives the selector replacement.
        assert!(css.contains(":hover > p"));

        // Keep the invocation selector after property expansion.
        assert!(
            css.contains(".md\\_\\_\\{\\:hover\\_\\>\\_p\\}complex-card\\:120px\\_red\\_100px")
        );

        assert!(!css.contains(".md\\_\\_\\{\\_\\>\\_p\\}hover\\:height\\:120px"));
        assert!(!css.contains(".md\\_\\_\\{\\_\\>\\_p\\}hover\\:color\\:red"));
        assert!(!css.contains(".md\\_\\_\\{\\_\\>\\_p\\}hover\\:width\\:100px"));
    }
}
