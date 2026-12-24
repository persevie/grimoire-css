use std::path::Path;

use crate::{
    buffer::add_message,
    commands::init::{init_existing_with_store, init_with_store},
    core::{
        CompiledCssInMemory, ConfigInMemory, CssBuilderFs, CssBuilderInMemory, CssOptimizer,
        GrimoireCssError, build_summary::BuildSummary, source_store::SourceStore,
    },
    infrastructure::LightningCssOptimizer,
};

/// Read-only settings capture used by disk sessions; never initializes files.
pub(crate) fn capture_session_settings(
    root: &Path,
    store: &SourceStore,
) -> Result<(crate::core::ConfigFs, LightningCssOptimizer), GrimoireCssError> {
    let config = init_existing_with_store(root, "build", store)?;
    let optimizer = LightningCssOptimizer::for_build(root, store, config.optimize)?;
    Ok((config, optimizer))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    /// Minify and rewrite the CSS for browser targets (`build --optimize`); the config option
    /// `"optimize": true` does the same.
    pub optimize: bool,
    /// Run the build without changing a file (`build --dry-run`). The summary says what the
    /// build would write. A missing config is an error: the dry run does not create it.
    pub dry_run: bool,
}

/// Capture initialization dependencies and source inputs in one explicit attempt.
pub fn build(
    current_dir: &Path,
    mode: &str,
    options: BuildOptions,
) -> Result<BuildSummary, GrimoireCssError> {
    build_with_factory(current_dir, mode, options, |store, _attempt, optimize| {
        LightningCssOptimizer::for_build(current_dir, store, optimize)
    })
}

const MAX_SNAPSHOT_ATTEMPTS: usize = 2;

fn build_with_factory<O: CssOptimizer>(
    current_dir: &Path,
    mode: &str,
    options: BuildOptions,
    mut optimizer: impl FnMut(&SourceStore, usize, bool) -> Result<O, GrimoireCssError>,
) -> Result<BuildSummary, GrimoireCssError> {
    let mut invalidation = None;
    for attempt in 0..MAX_SNAPSHOT_ATTEMPTS {
        match capture_attempt(current_dir, mode, attempt, options, &mut optimizer) {
            Ok((summary, stylesheet_root_advice)) => {
                // CLI output reads the message buffer; library callers get the value.
                for message in summary.messages(current_dir) {
                    add_message(message);
                }
                if let Some(advice) = stylesheet_root_advice {
                    add_message(advice);
                }
                return Ok(summary);
            }
            Err(error @ GrimoireCssError::SourceChanged { .. }) => invalidation = Some(error),
            Err(GrimoireCssError::Io(ref error))
                if attempt > 0 && error.kind() == std::io::ErrorKind::NotFound =>
            {
                return Err(
                    invalidation.unwrap_or_else(|| GrimoireCssError::SourceChanged {
                        path: current_dir.to_owned(),
                    }),
                );
            }
            Err(error) => return Err(error),
        }
    }
    Err(
        invalidation.unwrap_or_else(|| GrimoireCssError::SourceChanged {
            path: current_dir.to_owned(),
        }),
    )
}

fn capture_attempt<O: CssOptimizer>(
    current_dir: &Path,
    mode: &str,
    attempt: usize,
    options: BuildOptions,
    optimizer: &mut impl FnMut(&SourceStore, usize, bool) -> Result<O, GrimoireCssError>,
) -> Result<(BuildSummary, Option<String>), GrimoireCssError> {
    let store = SourceStore::new(current_dir);
    // Creating a missing config is a write, so a dry run requires the config.
    let config = if attempt == 0 && !options.dry_run {
        init_with_store(current_dir, mode, &store)?
    } else {
        match init_existing_with_store(current_dir, mode, &store) {
            Err(GrimoireCssError::Io(error))
                if options.dry_run && error.kind() == std::io::ErrorKind::NotFound =>
            {
                return Err(GrimoireCssError::InvalidInput(format!(
                    "Missing config at {}. A dry run does not create it. Run the build without --dry-run or run init --auto.",
                    // Not `Filesystem::get_config_path`: that function creates the directories.
                    current_dir
                        .join("grimoire/config/grimoire.config.json")
                        .display()
                )));
            }
            config => config?,
        }
    };
    let css_optimizer = optimizer(&store, attempt, options.optimize || config.optimize)?;
    let mut builder = CssBuilderFs::new(&config, current_dir, &css_optimizer)?;
    builder.set_dry_run(options.dry_run);
    builder.build_with_store(&store)?;
    Ok((
        builder.take_summary(),
        builder.take_stylesheet_root_advice(),
    ))
}

pub fn build_in_memory<O: CssOptimizer>(
    css_optimizer: &O,
    config_in_memory: &ConfigInMemory,
) -> Result<Vec<CompiledCssInMemory>, GrimoireCssError> {
    CssBuilderInMemory::new(config_in_memory, css_optimizer)?.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
        fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
        fs::write(root.path().join("input.html"), "<p class='color:red'>").unwrap();
        fs::write(root.path().join("page.html"), "<head></head>").unwrap();
        fs::write(root.path().join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&json!({
            "optimize":true,
            "projects":[{"projectName":"main","inputPaths":["input.html"],"output":"dist/main.css"}],
            "shared":[{"output":"dist/shared.css","styles":["color:blue"]}],
            "critical":[{"fileToInlinePaths":["page.html"],"styles":["display:grid"]}]
        })).unwrap()).unwrap();
        root
    }

    // Each real initialization boundary fails before any generated write.
    #[test]
    fn initialization_failures_preserve_all_artifacts_and_main_config() {
        for failure in [
            "main-json",
            "external-json",
            "animation-utf8",
            "browser-utf8",
            "browser-query",
        ] {
            let root = fixture();
            let main = root.path().join("grimoire/config/grimoire.config.json");
            match failure {
                "main-json" => fs::write(&main, "{").unwrap(),
                "external-json" => fs::write(
                    root.path()
                        .join("grimoire/config/grimoire.bad.variables.json"),
                    "{",
                )
                .unwrap(),
                "animation-utf8" => {
                    fs::create_dir(root.path().join("grimoire/animations")).unwrap();
                    fs::write(root.path().join("grimoire/animations/bad.css"), [0xff]).unwrap();
                }
                "browser-utf8" => fs::write(root.path().join(".browserslistrc"), [0xff]).unwrap(),
                "browser-query" => {
                    fs::write(root.path().join(".browserslistrc"), "unknownbrowser 1").unwrap()
                }
                _ => unreachable!(),
            }
            fs::create_dir(root.path().join("dist")).unwrap();
            let paths = [
                root.path().join("dist/main.css"),
                root.path().join("dist/shared.css"),
                root.path().join("page.html"),
            ];
            for path in &paths {
                fs::write(path, "sentinel").unwrap();
            }
            let original = fs::read(&main).unwrap();
            assert!(
                build(root.path(), "build", BuildOptions::default()).is_err(),
                "{failure}"
            );
            for path in paths {
                assert_eq!(fs::read_to_string(path).unwrap(), "sentinel", "{failure}");
            }
            assert_eq!(fs::read(main).unwrap(), original, "{failure}");
        }
    }

    // A key outside the schema fails the build before any output is written.
    #[test]
    fn unknown_config_keys_fail_the_build_without_outputs() {
        let root = fixture();
        let path = root.path().join("grimoire/config/grimoire.config.json");
        for (pointer, key) in [
            ("", "cssVariables"),
            ("/projects/0", "reset"),
            ("/shared/0", "inputPaths"),
        ] {
            let mut value: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let original = fs::read(&path).unwrap();
            value.pointer_mut(pointer).unwrap()[key] = json!(null);
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            let error = crate::build(root.path()).unwrap_err().to_string();
            // A key valid at another level names its place; others keep the serde text.
            assert!(
                error.contains(&format!("unknown field `{key}`"))
                    || error.contains(&format!("'{key}' is a")),
                "{error}"
            );
            assert!(!root.path().join("dist").exists(), "{key}");
            fs::write(&path, original).unwrap();
        }
    }

    // Captured animation lookup reaches actual Lightning CSS generation.
    // The same authored CSS is also composed as raw shared and critical input.
    #[test]
    fn shared_animation_text_generates_authored_css_in_filesystem_and_memory_builds() {
        let root = fixture();
        let css = "@keyframes turn{to{opacity:0}}.GRIMOIRE_CSS_ANIMATION{animation:turn 1s}";
        fs::create_dir(root.path().join("grimoire/animations")).unwrap();
        fs::write(root.path().join("grimoire/animations/turn.css"), css).unwrap();
        fs::write(root.path().join("input.html"), "\"g-anim:turn\"").unwrap();
        let path = root.path().join("grimoire/config/grimoire.config.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["shared"][0]["styles"] = json!(["grimoire/animations/turn.css"]);
        value["critical"][0]["styles"] = json!(["grimoire/animations/turn.css"]);
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
        crate::build(root.path()).unwrap();
        let expected = ".g-anim\\:turn{animation:1s turn}@keyframes turn{to{opacity:0}}";
        assert_eq!(
            fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
            expected
        );
        assert_eq!(
            fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
            "@keyframes turn{to{opacity:0}}.GRIMOIRE_CSS_ANIMATION{animation:1s turn}"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("page.html")).unwrap(),
            "<head><style data-grimoire-critical-css>@keyframes turn{to{opacity:0}}.GRIMOIRE_CSS_ANIMATION{animation:1s turn}</style></head>"
        );
        let memory = ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![crate::config::ConfigInMemoryEntry {
                name: "memory".into(),
                content: vec!["\"g-anim:turn\"".into()],
            }],
            variables: None,
            scrolls: None,
            custom_animations: [("turn".into(), css.into())].into(),
            browserslist_content: Some("defaults".into()),
        };
        let output = crate::build_in_memory(&memory).unwrap();
        assert_eq!(output[0].content, expected);
        let mut programmatic = crate::config::ConfigFs::default();
        let admitted = std::sync::Arc::new(crate::config::SourceText::new(css.into()).unwrap());
        programmatic
            .custom_animations
            .insert("turn".into(), admitted.clone());
        assert!(std::sync::Arc::ptr_eq(
            &programmatic.clone().custom_animations["turn"],
            &admitted
        ));
    }

    // A discovered matching dependency cannot disappear into an is_file
    // filter, nor permit initialization to replace a present main config.
    #[cfg(unix)]
    #[test]
    fn required_missing_or_outside_dependencies_do_not_replace_main() {
        use std::os::unix::fs::symlink;
        for failure in [
            "missing-external",
            "missing-animation",
            "outside-animation",
            "external-directory",
            "animation-directory",
        ] {
            let root = fixture();
            let outside = tempfile::tempdir().unwrap();
            match failure {
                "missing-external" => symlink(
                    outside.path().join("missing"),
                    root.path()
                        .join("grimoire/config/grimoire.missing.variables.json"),
                )
                .unwrap(),
                "external-directory" => fs::create_dir(
                    root.path()
                        .join("grimoire/config/grimoire.directory.variables.json"),
                )
                .unwrap(),
                _ => {
                    fs::create_dir(root.path().join("grimoire/animations")).unwrap();
                    let path = root.path().join("grimoire/animations/required.css");
                    if failure == "animation-directory" {
                        fs::create_dir(path).unwrap();
                    } else {
                        let target = outside.path().join("outside.css");
                        if failure == "outside-animation" {
                            fs::write(&target, "\"color:blue\"").unwrap();
                        }
                        symlink(target, path).unwrap();
                    }
                }
            }
            let main = root.path().join("grimoire/config/grimoire.config.json");
            let original = fs::read(&main).unwrap();
            assert!(crate::build(root.path()).is_err(), "{failure}");
            assert_eq!(fs::read(main).unwrap(), original, "{failure}");
            assert!(!root.path().join("dist").exists(), "{failure}");
        }
    }
    struct EditingOptimizer<'a> {
        native: LightningCssOptimizer,
        action: &'a (dyn Fn() + Send + Sync),
        enabled: bool,
        edited: std::sync::atomic::AtomicBool,
    }
    impl CssOptimizer for EditingOptimizer<'_> {
        fn optimize(&self, css: &str) -> Result<String, GrimoireCssError> {
            if self.enabled && !self.edited.swap(true, std::sync::atomic::Ordering::AcqRel) {
                (self.action)();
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

    // Optimize mode, so the fixture's `.browserslistrc` is a captured setting.
    fn existing_native(
        root: &Path,
        store: &SourceStore,
        _attempt: usize,
    ) -> Result<LightningCssOptimizer, GrimoireCssError> {
        LightningCssOptimizer::for_build(root, store, true)
    }

    fn seed_sentinels(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        fs::create_dir_all(root.join("dist")).unwrap();
        [
            "dist/main.css",
            "dist/shared.css",
            "page.html",
            "grimoire/grimoire.lock.json",
        ]
        .into_iter()
        .map(|name| {
            let path = root.join(name);
            let text = if name == "page.html" {
                "<head></head>"
            } else {
                "SENTINEL"
            };
            fs::write(&path, text).unwrap();
            (path, text.as_bytes().to_vec())
        })
        .collect()
    }

    #[test]
    fn actual_first_change_recaptures_source_config_browser_raw_and_membership() {
        for action in [
            "source",
            "config",
            "browser",
            "raw",
            "membership",
            "delete-last",
            "spell-file-add",
            "lock",
        ] {
            let root = fixture();
            let main = root.path().join("grimoire/config/grimoire.config.json");
            let mut config: serde_json::Value =
                serde_json::from_slice(&fs::read(&main).unwrap()).unwrap();
            // Keep the changed project tokens independent of shared-spell exclusion.
            config["shared"][0]["styles"] = json!(["display:block"]);
            if action == "lock" {
                config["lock"] = json!(true);
            }
            if action == "config" {
                config["variables"] = json!({"size":"12px"});
                fs::write(root.path().join("input.html"), "\"width:$size\"").unwrap();
            }
            if action == "raw" {
                fs::write(root.path().join("raw.css"), "body{color:red}").unwrap();
                config["shared"][0]["styles"] = json!(["raw.css"]);
            }
            if matches!(action, "membership" | "delete-last") {
                fs::create_dir(root.path().join("inputs")).unwrap();
                fs::write(root.path().join("inputs/a.html"), "\"color:red\"").unwrap();
                config["projects"][0]["inputPaths"] = json!(["inputs"]);
            }
            fs::write(&main, serde_json::to_vec(&config).unwrap()).unwrap();
            let sentinels = if action == "lock" {
                crate::build(root.path()).unwrap();
                [
                    "dist/main.css",
                    "dist/shared.css",
                    "page.html",
                    "grimoire/grimoire.lock.json",
                ]
                .into_iter()
                .map(|name| {
                    let path = root.path().join(name);
                    let bytes = fs::read(&path).unwrap();
                    (path, bytes)
                })
                .collect()
            } else {
                seed_sentinels(root.path())
            };
            let change = || match action {
                "source" => fs::write(root.path().join("input.html"), "\"color:blue\"").unwrap(),
                "config" => {
                    let mut new = config.clone();
                    new["variables"]["size"] = json!("20px");
                    fs::write(&main, serde_json::to_vec(&new).unwrap()).unwrap();
                }
                "browser" => {
                    fs::write(root.path().join(".browserslistrc"), "last 1 chrome version").unwrap()
                }
                "raw" => fs::write(root.path().join("raw.css"), "body{color:blue}").unwrap(),
                "membership" => {
                    fs::write(root.path().join("inputs/b.html"), "\"color:blue\"").unwrap()
                }
                "spell-file-add" => {
                    fs::write(root.path().join("display:block"), "body{color:blue}").unwrap()
                }
                "delete-last" => fs::remove_file(root.path().join("inputs/a.html")).unwrap(),
                "lock" => {
                    let path = root.path().join("grimoire/grimoire.lock.json");
                    let bytes = fs::read(&path).unwrap();
                    fs::remove_file(&path).unwrap();
                    fs::write(path, bytes).unwrap();
                }
                _ => unreachable!(),
            };
            let mut attempts = Vec::new();
            let mut settings = Vec::new();
            build_with_factory(
                root.path(),
                "build",
                BuildOptions::default(),
                |store, attempt, _| {
                    attempts.push(attempt);
                    if attempt == 1 {
                        for (path, bytes) in &sentinels {
                            assert_eq!(
                                fs::read(path).unwrap(),
                                *bytes,
                                "first attempt must not publish"
                            );
                        }
                    }
                    let native = existing_native(root.path(), store, attempt)?;
                    settings.push(native.settings_identity());
                    Ok(EditingOptimizer {
                        native,
                        action: &change,
                        enabled: attempt == 0,
                        edited: Default::default(),
                    })
                },
            )
            .unwrap();
            assert_eq!(attempts, [0, 1], "{action}");
            let css = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
            match action {
                "source" => assert_eq!(css, ".color\\:blue{color:#00f}"),
                "config" => assert_eq!(css, ".width\\:\\$size{width:20px}"),
                "membership" => assert_eq!(css, ".color\\:blue{color:#00f}.color\\:red{color:red}"),
                "raw" => assert_eq!(
                    fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
                    "body{color:#00f}"
                ),
                "browser" => assert_ne!(settings[0], settings[1]),
                "spell-file-add" => assert_eq!(
                    fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
                    "body{color:#00f}"
                ),
                "delete-last" => assert!(css.is_empty()),
                "lock" => assert_eq!(css, ".color\\:red{color:red}"),
                _ => unreachable!(),
            }
            // An independent normal clean build of current inputs has the same full artifact bytes.
            let outputs: Vec<_> = ["dist/main.css", "dist/shared.css", "page.html"]
                .into_iter()
                .map(|name| {
                    (
                        root.path().join(name),
                        fs::read(root.path().join(name)).unwrap(),
                    )
                })
                .collect();
            crate::build(root.path()).unwrap();
            for (path, bytes) in outputs {
                assert_eq!(fs::read(path).unwrap(), bytes);
            }
            eprintln!(
                "action={action}: attempts={attempts:?}, sentinels/independent CSS/current full artifacts Pass"
            );
        }
    }

    #[test]
    fn two_actual_changes_exhaust_attempts_without_partial_publication() {
        let root = fixture();
        let sentinels = seed_sentinels(root.path());
        let changed = std::sync::atomic::AtomicUsize::new(0);
        let change = || {
            let count = changed.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            fs::write(
                root.path().join("input.html"),
                if count == 0 {
                    "color:blue"
                } else {
                    "color:green"
                },
            )
            .unwrap();
        };
        let mut attempts = Vec::new();
        let result = build_with_factory(
            root.path(),
            "build",
            BuildOptions::default(),
            |store, attempt, _| {
                attempts.push(attempt);
                Ok(EditingOptimizer {
                    native: existing_native(root.path(), store, attempt)?,
                    action: &change,
                    enabled: true,
                    edited: Default::default(),
                })
            },
        );
        assert!(
            matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
            "{result:?}"
        );
        assert_eq!(attempts, [0, 1]);
        assert_eq!(changed.load(std::sync::atomic::Ordering::Acquire), 2);
        for (path, bytes) in sentinels {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn retry_preserves_deleted_required_inputs_without_creating_defaults() {
        // `.browserslistrc` is optional; its deletion is covered by
        // `deleted_browserslist_is_recaptured_and_builds_with_modern_targets`.
        for name in [
            "grimoire/config/grimoire.config.json",
            "input.html",
            "required.css",
        ] {
            let root = fixture();
            if name == "required.css" {
                fs::write(root.path().join(name), "body{color:red}").unwrap();
                let main = root.path().join("grimoire/config/grimoire.config.json");
                let mut config: serde_json::Value =
                    serde_json::from_slice(&fs::read(&main).unwrap()).unwrap();
                config["shared"][0]["styles"] = json!([name]);
                fs::write(main, serde_json::to_vec(&config).unwrap()).unwrap();
            }
            let sentinels = seed_sentinels(root.path());
            let path = root.path().join(name);
            let change = || fs::remove_file(&path).unwrap();
            let mut attempts = Vec::new();
            let result = build_with_factory(
                root.path(),
                "build",
                BuildOptions::default(),
                |store, attempt, _| {
                    attempts.push(attempt);
                    Ok(EditingOptimizer {
                        native: existing_native(root.path(), store, attempt)?,
                        action: &change,
                        enabled: attempt == 0,
                        edited: Default::default(),
                    })
                },
            );
            assert!(
                matches!(result, Err(GrimoireCssError::SourceChanged { .. })),
                "{name}: {result:?}"
            );
            // The retry reads the config before it creates the optimizer.
            let retried: &[usize] = if name.ends_with(".json") {
                &[0]
            } else {
                &[0, 1]
            };
            assert_eq!(attempts, retried, "{name}");
            assert!(!path.exists(), "retry recreated {name}");
            for (path, bytes) in sentinels {
                assert_eq!(fs::read(path).unwrap(), bytes);
            }
        }
    }

    #[test]
    fn required_raw_style_errors_do_not_retry_or_publish() {
        for mode in ["missing", "directory", "utf8", "malformed-spell"] {
            let root = fixture();
            let sentinels = seed_sentinels(root.path());
            let raw = root.path().join("required.css");
            if mode == "directory" {
                fs::create_dir(&raw).unwrap();
            }
            if mode == "utf8" {
                fs::write(&raw, [0xff]).unwrap();
            }
            let main = root.path().join("grimoire/config/grimoire.config.json");
            let mut config: serde_json::Value =
                serde_json::from_slice(&fs::read(&main).unwrap()).unwrap();
            config["shared"][0]["styles"] = json!([if mode == "malformed-spell" {
                "color:red]"
            } else {
                "required.css"
            }]);
            fs::write(main, serde_json::to_vec(&config).unwrap()).unwrap();
            let mut attempts = Vec::new();
            let result = build_with_factory(
                root.path(),
                "build",
                BuildOptions::default(),
                |store, attempt, _| {
                    attempts.push(attempt);
                    existing_native(root.path(), store, attempt)
                },
            );
            assert!(
                result.is_err(),
                "{mode}: silently accepted a required dependency failure"
            );
            assert_eq!(attempts, [0]);
            for (path, bytes) in sentinels {
                assert_eq!(fs::read(path).unwrap(), bytes);
            }
        }
    }
    #[test]
    // The first build writes the config and no `.browserslistrc`.
    fn initial_build_writes_the_config_and_no_browserslist() {
        let root = tempfile::tempdir().unwrap();
        crate::build(root.path()).unwrap();
        assert!(!root.path().join(".browserslistrc").exists());
        let config: serde_json::Value = serde_json::from_slice(
            &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
        )
        .unwrap();
        // The config has no version field.
        assert!(config.get("version").is_none(), "{config}");
    }

    // With --optimize, a `.browserslistrc` deleted during the build is a settings change; the retry
    // records its absence and builds with the modern targets instead of failing or recreating it.
    #[test]
    fn deleted_browserslist_is_recaptured_and_builds_with_modern_targets() {
        let root = fixture();
        let path = root.path().join(".browserslistrc");
        let change = || fs::remove_file(&path).unwrap();
        let mut attempts = Vec::new();
        let result = build_with_factory(
            root.path(),
            "build",
            BuildOptions {
                optimize: true,
                dry_run: false,
            },
            |store, attempt, optimize| {
                attempts.push(attempt);
                Ok(EditingOptimizer {
                    native: LightningCssOptimizer::for_build(root.path(), store, optimize)?,
                    action: &change,
                    enabled: attempt == 0,
                    edited: Default::default(),
                })
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(attempts, [0, 1]);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn actual_publication_io_failure_is_not_retried() {
        use std::os::unix::fs::PermissionsExt;
        let root = fixture();
        let sentinels = seed_sentinels(root.path());
        let parent = root.path().join("dist");
        let change = || fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let mut attempts = Vec::new();
        let result = build_with_factory(
            root.path(),
            "build",
            BuildOptions::default(),
            |store, attempt, _| {
                attempts.push(attempt);
                Ok(EditingOptimizer {
                    native: existing_native(root.path(), store, attempt)?,
                    action: &change,
                    enabled: true,
                    edited: Default::default(),
                })
            },
        );
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            matches!(result, Err(GrimoireCssError::Io(ref error)) if error.kind() == std::io::ErrorKind::PermissionDenied),
            "{result:?}"
        );
        assert_eq!(attempts, [0]);
        for (path, bytes) in sentinels {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }
}
