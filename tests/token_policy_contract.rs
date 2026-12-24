//! The token mode. With the config key `tokens`, a color or a length that is written
//! as a literal gives a warning or stops the build.

use grimoire_css_lib::{
    BuildOptions, BuildSession, Cancellation, Change, ChangeSet, MemorySettings, SessionOptions,
    build_in_memory, build_with,
    config::{ConfigInMemory, ConfigInMemoryEntry, TokenLevel, TokenPolicy},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

fn variables() -> Value {
    json!({
        "brand": "#1d4ed8",
        "ink": "#fff",
        "shadow": "#000",
        "space-2": "8px",
        "text-sm": "14px"
    })
}

fn project(classes: &[&str], extra: Value) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let body = classes
        .iter()
        .map(|class| format!("<p class=\"{class}\">x</p>\n"))
        .collect::<String>();
    fs::write(
        root.path().join("index.html"),
        format!(
            "<!doctype html><html><head><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><body>\n{body}</body></html>\n"
        ),
    )
    .unwrap();
    let mut config = json!({
        "variables": variables(),
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}]
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    root
}

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

type Finding = (String, String, String);

/// Code, message and token of each warning of a real build.
fn build_warnings(root: &Path) -> BTreeSet<Finding> {
    build_with(root, &BuildOptions::default())
        .unwrap()
        .spell_warnings
        .iter()
        .map(|warning| {
            (
                warning.code.to_string(),
                warning.message.clone(),
                warning.token.clone(),
            )
        })
        .collect()
}

/// Code, message and token (empty for a style of the config) of the `lint` lists.
#[cfg(feature = "analyzer")]
fn lint(root: &Path) -> (BTreeSet<Finding>, BTreeSet<Finding>) {
    let output = cli(root, &["lint"]);
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    let list = |key: &str| {
        report[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["code"].as_str().unwrap().to_string(),
                    item["message"].as_str().unwrap().to_string(),
                    item["occurrence"]["token"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect::<BTreeSet<_>>()
    };
    (list("warnings"), list("errors"))
}

fn color(value: &str, pair: &str, advice: &str, token: &str) -> Finding {
    (
        "token_color".to_string(),
        format!("Color {value} in '{pair}' is not a token. {advice}"),
        token.to_string(),
    )
}

fn length(value: &str, pair: &str, advice: &str, token: &str) -> Finding {
    (
        "token_length".to_string(),
        format!("Length {value} in '{pair}' is not a token. {advice}"),
        token.to_string(),
    )
}

const LIST: &str =
    "Use a token: $name or var(--name); grimoire_css list vars prints the declared ones.";

#[test]
fn the_level_warn_reports_each_literal_in_build_and_lint() {
    let root = project(
        &[
            "color:#1d4ed9",
            "background-color:#1D4ED8",
            "color:#FFF",
            "border:1px_solid_#e5e7eb",
            "color:tomato",
            "box-shadow:0_1px_2px_g-rgba(#000_0.25)",
            "padding:13px",
            "margin:0_auto_8PX",
            "md__{:hover}font-size:14px",
            "border-radius:calc($space-2_+_3px)",
            "gap:8px;width:13px",
        ],
        json!({"tokens": "warn"}),
    );
    let expected = BTreeSet::from([
        color("#1d4ed9", "color:#1d4ed9", LIST, "color:#1d4ed9"),
        color(
            "#1D4ED8",
            "background-color:#1D4ED8",
            "Use $brand.",
            "background-color:#1D4ED8",
        ),
        color("#FFF", "color:#FFF", "Use $ink.", "color:#FFF"),
        color(
            "#e5e7eb",
            "border:1px_solid_#e5e7eb",
            LIST,
            "border:1px_solid_#e5e7eb",
        ),
        color("tomato", "color:tomato", LIST, "color:tomato"),
        color(
            "g-rgba(#000 0.25)",
            "box-shadow:0_1px_2px_g-rgba(#000_0.25)",
            LIST,
            "box-shadow:0_1px_2px_g-rgba(#000_0.25)",
        ),
        length("13px", "padding:13px", LIST, "padding:13px"),
        length(
            "8PX",
            "margin:0_auto_8PX",
            "Use $space-2.",
            "margin:0_auto_8PX",
        ),
        length(
            "14px",
            "font-size:14px",
            "Use $text-sm.",
            "md__{:hover}font-size:14px",
        ),
        length(
            "3px",
            "border-radius:calc($space-2_+_3px)",
            LIST,
            "border-radius:calc($space-2_+_3px)",
        ),
        length("8px", "gap:8px", "Use $space-2.", "gap:8px;width:13px"),
    ]);
    assert_eq!(build_warnings(root.path()), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(lint(root.path()), (expected, BTreeSet::new()));
    assert!(root.path().join("dist/styles.css").is_file());
}

#[test]
fn tokens_and_allowed_values_give_no_message() {
    let root = project(
        &[
            "color:$brand",
            "color:var(--tone)",
            "color:transparent",
            "color:currentColor",
            "color:inherit",
            "border:1px_solid_$brand",
            "box-shadow:0_1px_2px_g-rgba($shadow_0.25)",
            "background:color-mix(in_srgb,$brand,$ink)",
            "padding:$space-2",
            "padding:$(space-2)_0",
            "padding:0_1px_100%",
            "margin:calc($space-2_+_1px)",
            "width:13px",
            "border-width:3px",
            "line-height:1.5",
            "transition-duration:200ms",
            "grid-template-columns:repeat(3,1fr)",
            "--tone:#fff",
            "animation-name:red",
        ],
        json!({"tokens": "error"}),
    );
    assert_eq!(build_warnings(root.path()), BTreeSet::new());
    #[cfg(feature = "analyzer")]
    assert_eq!(lint(root.path()), (BTreeSet::new(), BTreeSet::new()));
}

#[test]
fn the_lists_also_and_except_change_the_checked_properties() {
    let classes = [
        "width:13px",
        "inset-inline:4px",
        "font-size:15px",
        "border-top-color:#111",
        "padding:13px",
    ];
    let root = project(
        &classes,
        json!({"tokens": {
            "level": "warn",
            "also": ["width", "inset*"],
            "except": ["font-size", "border-top*"]
        }}),
    );
    let expected = BTreeSet::from([
        length("13px", "width:13px", LIST, "width:13px"),
        length("4px", "inset-inline:4px", LIST, "inset-inline:4px"),
        length("13px", "padding:13px", LIST, "padding:13px"),
    ]);
    assert_eq!(build_warnings(root.path()), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(lint(root.path()).0, expected);
}

#[test]
fn the_level_error_stops_the_build_and_lint_reports_errors() {
    let root = project(
        &["color:$brand", "padding:13px"],
        json!({"tokens": "error"}),
    );
    for arguments in [
        &["build"][..],
        &["build", "--dry-run"],
        &["build", "--optimize"],
    ] {
        let output = cli(root.path(), arguments);
        let shown = text(&output);
        assert!(!output.status.success(), "{arguments:?}: {shown}");
        assert!(
            shown.contains("Length 13px in 'padding:13px' is not a token."),
            "{arguments:?}: {shown}"
        );
        assert!(!root.path().join("dist/styles.css").exists());
    }
    #[cfg(feature = "analyzer")]
    {
        let explain = cli(root.path(), &["explain", "padding:13px"]);
        assert!(!explain.status.success(), "{}", text(&explain));
        assert!(
            text(&explain).contains("is not a token"),
            "{}",
            text(&explain)
        );

        let expected = BTreeSet::from([length("13px", "padding:13px", LIST, "padding:13px")]);
        #[cfg(feature = "analyzer")]
        assert_eq!(lint(root.path()), (BTreeSet::new(), expected));
    }
}

#[test]
fn a_scroll_is_checked_by_its_leaves_and_its_argument_by_the_property() {
    let scrolls = json!([
        {"name": "card", "spells": ["padding:$space-2", "border:1px_solid_#e5e7eb"]},
        {"name": "pad", "spells": ["padding:$"]},
        {"name": "wide", "spells": ["width:$"]}
    ]);
    let root = project(
        &["card", "pad:13px", "pad:$space-2", "wide:13px"],
        json!({"tokens": "warn", "scrolls": scrolls}),
    );
    let expected = BTreeSet::from([
        color("#e5e7eb", "border:1px_solid_#e5e7eb", LIST, "card"),
        length("13px", "padding:13px", LIST, "pad:13px"),
    ]);
    assert_eq!(build_warnings(root.path()), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(lint(root.path()).0, expected);
}

#[test]
fn the_styles_of_shared_and_critical_are_checked() {
    let styles = |level: &str| {
        json!({
            "tokens": level,
            "shared": [{"output": "dist/shared.css", "styles": ["color:#123456", "padding:$space-2"]}],
            "critical": [{"fileToInlinePaths": ["index.html"], "styles": ["margin:13px"]}]
        })
    };
    let root = project(&["color:$brand"], styles("warn"));
    #[cfg(feature = "analyzer")]
    let expected = BTreeSet::from([
        color("#123456", "color:#123456", LIST, ""),
        length("13px", "margin:13px", LIST, ""),
    ]);
    #[cfg(feature = "analyzer")]
    let (warnings, errors) = lint(root.path());
    #[cfg(feature = "analyzer")]
    let tokens = |found: BTreeSet<Finding>| {
        found
            .into_iter()
            .filter(|(code, _, _)| code.starts_with("token_"))
            .collect::<BTreeSet<_>>()
    };
    #[cfg(feature = "analyzer")]
    assert_eq!(tokens(warnings), expected);
    #[cfg(feature = "analyzer")]
    assert_eq!(tokens(errors), BTreeSet::new());
    assert!(cli(root.path(), &["build"]).status.success());

    let root = project(&["color:$brand"], styles("error"));
    #[cfg(feature = "analyzer")]
    let (warnings, errors) = lint(root.path());
    #[cfg(feature = "analyzer")]
    assert_eq!(tokens(warnings), BTreeSet::new());
    #[cfg(feature = "analyzer")]
    assert_eq!(tokens(errors), expected);
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("is not a token"),
        "{}",
        text(&output)
    );
}

#[test]
fn a_token_message_comes_after_the_other_warnings_of_the_token() {
    let root = project(
        &[
            "tablet__color:#123456",
            "border:1px_solidd_#123456",
            "color:#123456;padding:13px",
        ],
        json!({"tokens": "warn"}),
    );
    let codes = build_warnings(root.path())
        .into_iter()
        .map(|(code, _, token)| (token, code))
        .collect::<BTreeSet<_>>();
    let expected = BTreeSet::from([
        (
            "tablet__color:#123456".to_string(),
            "not_an_area".to_string(),
        ),
        (
            "border:1px_solidd_#123456".to_string(),
            "invalid_value".to_string(),
        ),
        (
            "color:#123456;padding:13px".to_string(),
            "token_color".to_string(),
        ),
    ]);
    assert_eq!(codes, expected);
}

#[test]
fn without_the_key_and_with_off_nothing_changes() {
    let classes = ["color:#1d4ed9", "padding:13px", "border:1px_solid_tomato"];
    let plain = project(&classes, json!({}));
    let off = project(&classes, json!({"tokens": "off"}));
    let off_object = project(
        &classes,
        json!({"tokens": {"level": "off", "also": ["width"]}}),
    );
    let css = |root: &TempDir| fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert_eq!(build_warnings(plain.path()), BTreeSet::new());
    for root in [&off, &off_object] {
        assert_eq!(build_warnings(root.path()), BTreeSet::new());
        #[cfg(feature = "analyzer")]
        assert_eq!(lint(root.path()), (BTreeSet::new(), BTreeSet::new()));
        assert_eq!(css(root), css(&plain));
    }
}

#[test]
fn a_wrong_value_of_the_key_is_a_config_error() {
    for (tokens, expected) in [
        (json!("strict"), "'strict' is not a level"),
        (
            json!({"level": "warn", "also": ["widht"]}),
            "\"tokens.also\": 'widht'",
        ),
        (
            json!({"level": "warn", "except": ["zz*"]}),
            "\"tokens.except\": 'zz*'",
        ),
    ] {
        let root = project(&["color:red"], json!({"tokens": tokens}));
        let output = cli(root.path(), &["build"]);
        assert!(!output.status.success(), "{tokens}");
        assert!(
            text(&output).contains(expected),
            "{tokens}: {}",
            text(&output)
        );
    }
    let root = project(
        &["color:red"],
        json!({"tokens": {"level": "warn", "only": ["width"]}}),
    );
    assert!(!cli(root.path(), &["build"]).status.success());
}

#[test]
#[cfg(feature = "analyzer")]
fn config_prints_the_mode() {
    let root = project(
        &["color:$brand"],
        json!({"tokens": {"level": "error", "except": ["font-size"]}}),
    );
    let config: Value = serde_json::from_slice(&cli(root.path(), &["config"]).stdout).unwrap();
    assert_eq!(
        config["tokens"],
        json!({"level": "error", "except": ["font-size"]})
    );
    let root = project(&["color:$brand"], json!({"tokens": "warn"}));
    let config: Value = serde_json::from_slice(&cli(root.path(), &["config"]).stdout).unwrap();
    assert_eq!(config["tokens"], json!("warn"));
    let root = project(&["color:$brand"], json!({}));
    let config: Value = serde_json::from_slice(&cli(root.path(), &["config"]).stdout).unwrap();
    assert!(config.get("tokens").is_none(), "{config}");
}

fn memory_config(content: &str, tokens: TokenPolicy) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec![content.into()],
        }],
        variables: Some(vec![("brand".into(), "#1d4ed8".into())]),
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
        names: Default::default(),
        tokens,
    }
}

fn level(level: TokenLevel) -> TokenPolicy {
    TokenPolicy {
        level,
        ..Default::default()
    }
}

#[test]
fn a_build_in_memory_stops_at_the_level_error_and_checks_the_policy() {
    let source = "<p class=\"color:#1d4ed8\">";
    assert!(build_in_memory(&memory_config(source, TokenPolicy::default())).is_ok());
    assert!(build_in_memory(&memory_config(source, level(TokenLevel::Warn))).is_ok());
    let error = build_in_memory(&memory_config(source, level(TokenLevel::Error))).unwrap_err();
    assert!(
        format!("{error:?}")
            .contains("Color #1d4ed8 in 'color:#1d4ed8' is not a token. Use $brand."),
        "{error:?}"
    );
    let wrong = TokenPolicy {
        level: TokenLevel::Warn,
        also: vec!["widht".into()],
        except: Vec::new(),
    };
    let error = build_in_memory(&memory_config(source, wrong)).unwrap_err();
    assert!(
        error.to_string().contains("\"tokens.also\": 'widht'"),
        "{error}"
    );
}

#[test]
fn sessions_take_a_change_of_the_mode() {
    // The mode is a setting of a session in memory and of a session of files.
    let cancel = Cancellation::default();
    let mut memory = BuildSession::open_in_memory(
        memory_config("<p class=\"color:#1d4ed8\">", TokenPolicy::default()),
        SessionOptions::default(),
    )
    .unwrap();
    memory.build(&cancel).unwrap();
    let changed = memory.apply(
        ChangeSet {
            changes: vec![Change::ConfigChanged(Some(MemorySettings {
                variables: Some(vec![("brand".into(), "#1d4ed8".into())]),
                tokens: level(TokenLevel::Error),
                ..Default::default()
            }))],
        },
        &cancel,
    );
    let error = format!(
        "{:?}",
        match changed {
            Err(error) => error,
            Ok(_) => panic!("the level error stops the build"),
        }
    );
    assert!(error.contains("is not a token"), "{error}");
    memory.close();

    let root = project(&["color:#1d4ed8"], json!({}));
    let mut files = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
    files.build(&cancel).unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    config["tokens"] = json!("error");
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let changed = files.apply(
        ChangeSet {
            changes: vec![Change::ConfigChanged(None)],
        },
        &cancel,
    );
    let error = format!(
        "{:?}",
        match changed {
            Err(error) => error,
            Ok(_) => panic!("the level error stops the build"),
        }
    );
    assert!(error.contains("is not a token"), "{error}");
    files.close();
}

#[test]
fn the_guide_and_the_schema_describe_the_key() {
    // The spells of the guide line are the spells of the tests above.
    let root = project(&["color:$brand"], json!({}));
    let guide = text(&cli(root.path(), &["guide", "config"]));
    for part in [
        "\"tokens\": \"warn\"",
        "color:$brand",
        "\"also\"",
        "\"except\"",
    ] {
        assert!(guide.contains(part), "guide lacks {part}: {guide}");
    }
    let schema: Value =
        serde_json::from_str(include_str!("../src/core/config/config-schema.json")).unwrap();
    let forms = schema["properties"]["tokens"]["oneOf"].as_array().unwrap();
    assert_eq!(forms[1]["enum"], json!(["off", "warn", "error"]));
    assert_eq!(forms[2]["additionalProperties"], json!(false));
    assert_eq!(forms[2]["required"], json!(["level"]));
}
