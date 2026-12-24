//! A `$name` that no config variable matches stops the build.

use grimoire_css_lib::{
    build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

fn project(class: &str, variables: Option<Value>, scrolls: Option<Value>) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<p\n  class=\"{class}\">x</p>\n"),
    )
    .unwrap();
    let mut config = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}]
    });
    if let Some(variables) = variables {
        config["variables"] = variables;
    }
    if let Some(scrolls) = scrolls {
        config["scrolls"] = scrolls;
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

fn brand() -> Option<Value> {
    Some(json!({"brand": "#2563eb", "brand-hover": "#1d4ed8", "surface": "#fff"}))
}

/// Builds a project that must succeed and returns its stylesheet.
fn built_css(class: &str, variables: Option<Value>, scrolls: Option<Value>) -> String {
    let root = project(class, variables, scrolls);
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{class}: {}", text(&output));
    fs::read_to_string(root.path().join("dist/styles.css")).unwrap()
}

/// Builds a project that must fail and returns the diagnostic text.
fn build_error(class: &str, variables: Option<Value>, scrolls: Option<Value>) -> String {
    let root = project(class, variables, scrolls);
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success(), "{class} must stop the build");
    assert!(
        !root.path().join("dist/styles.css").exists(),
        "{class}: a failed build must not publish CSS"
    );
    text(&output)
}

#[test]
fn an_unknown_variable_stops_the_build_and_names_the_variable() {
    // The name is the longest run of name characters after '$'.
    let error = build_error("padding:4px margin:$space-2x", brand(), None);
    assert!(error.contains("Unknown variable '$space-2x'."), "{error}");
    assert!(error.contains("index.html:2:"), "{error}");
    assert!(error.contains("brand, brand-hover, surface"), "{error}");
    assert!(error.contains("grimoire_css list vars"), "{error}");
    assert!(error.contains("quotes"), "{error}");
}

#[test]
fn the_help_names_a_declared_variable_one_edit_away() {
    let error = build_error("color:$surfce", brand(), None);
    assert!(error.contains("Unknown variable '$surfce'."), "{error}");
    assert!(error.contains("Did you mean '$surface'?"), "{error}");
}

#[test]
fn the_help_says_when_the_config_declares_no_variables() {
    // Unknown references also fail when the config omits `variables`.
    let error = build_error("color:$brand", None, None);
    assert!(error.contains("Unknown variable '$brand'."), "{error}");
    assert!(error.contains("declares no variables"), "{error}");
}

#[test]
fn at_most_five_declared_names_are_listed_in_order() {
    let variables = json!({"g": "1", "a": "1", "f": "1", "b": "1", "e": "1", "c": "1", "d": "1"});
    let error = build_error("order:$zz", Some(variables), None);
    assert!(error.contains("a, b, c, d, e and 2 more"), "{error}");
}

#[test]
fn the_rule_covers_areas_clauses_functions_and_custom_properties() {
    for class in [
        "md__gap:$nope",
        "{:hover}color:$nope",
        "width:calc(100%_-_$nope)",
        "color:g-darken($nope_10)",
        "border:1px_solid_$nope",
        "--accent:$nope",
    ] {
        let error = build_error(class, brand(), None);
        assert!(
            error.contains("Unknown variable '$nope'."),
            "{class}: {error}"
        );
    }
}

#[test]
fn literal_text_keeps_its_dollar_sign() {
    // Quoted strings, comments and unquoted url() are literal.
    let css = built_css(
        "content:'$5_$nope' background-image:url($nope.png) color:red/*$nope*/",
        brand(),
        None,
    );
    assert!(css.contains("content:'$5 $nope'"), "{css}");
    assert!(css.contains("url($nope.png)"), "{css}");
    assert!(css.contains("color:red"), "{css}");
}

#[test]
fn declared_variables_are_substituted_as_before() {
    // Longest declared name; substitution inside quotes and url() stays.
    let css = built_css(
        "color:$brand background-color:$brand-hover content:'$brand' \
         box-shadow:0_0_0_1px_$brand,0_0_0_2px_$surface",
        brand(),
        None,
    );
    assert!(css.contains("{color:#2563eb;}"), "{css}");
    assert!(css.contains("{background-color:#1d4ed8;}"), "{css}");
    assert!(css.contains("content:'#2563eb'"), "{css}");
    assert!(css.contains("0 0 0 1px #2563eb,0 0 0 2px #fff"), "{css}");
}

#[test]
fn scroll_arguments_pass_and_an_unknown_name_in_a_scroll_stops_the_build() {
    let good = json!([{"name": "chip", "spells": ["padding:$", "color:$brand", "margin:$2"]}]);
    let css = built_css("chip:4px_8px", brand(), Some(good));
    assert!(css.contains("{padding:4px;}"), "{css}");
    assert!(css.contains("{color:#2563eb;}"), "{css}");
    assert!(css.contains("{margin:8px;}"), "{css}");

    let bad = json!([{"name": "chip", "spells": ["padding:$", "color:$brnd"]}]);
    let error = build_error("chip:4px", brand(), Some(bad));
    assert!(error.contains("Unknown variable '$brnd'."), "{error}");
    assert!(error.contains("Did you mean '$brand'?"), "{error}");
}

#[test]
#[cfg(feature = "analyzer")]
fn explain_returns_the_same_error() {
    let root = project("color:red", brand(), None);
    let output = cli(root.path(), &["explain", "margin:$nope"]);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("Unknown variable '$nope'."),
        "{}",
        text(&output)
    );
}

#[test]
fn build_in_memory_returns_the_same_error() {
    let error = build_in_memory(&ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec!["<p class=\"margin:$nope\"></p>".into()],
        }],
        variables: Some(vec![("brand".into(), "#2563eb".into())]),
        scrolls: None,
        custom_animations: HashMap::new(),
        browserslist_content: None,
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("Unknown variable '$nope'."), "{error}");
}

#[test]
#[cfg(feature = "analyzer")]
fn lint_reports_each_occurrence_with_its_place() {
    // Tokens of the project sources, including a scroll that expands to the name.
    let scrolls = json!([{"name": "chip", "spells": ["color:$brnd"]}]);
    let root = project(
        "color:$brand margin:$nope chip content:'$nope'",
        brand(),
        Some(scrolls),
    );
    let output = cli(root.path(), &["lint"]);
    let lint: Value = serde_json::from_slice(&output.stdout).unwrap();
    let found = lint["errors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["code"] == "unknown_variable")
        .map(|item| {
            (
                item["occurrence"]["token"].as_str().unwrap().to_string(),
                item["occurrence"]["line"].as_u64().unwrap(),
                item["message"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 2, "{lint}");
    assert_eq!((found[0].0.as_str(), found[0].1), ("margin:$nope", 2));
    assert!(
        found[0].2.starts_with("Unknown variable '$nope'."),
        "{lint}"
    );
    assert_eq!(found[1].0, "chip");
    assert!(found[1].2.contains("Did you mean '$brand'?"), "{lint}");
}

#[test]
#[cfg(feature = "analyzer")]
fn lint_is_unchanged_for_a_project_without_unknown_variables() {
    let root = project("color:$brand content:'$nope' padding:4px", brand(), None);
    let output = cli(root.path(), &["lint"]);
    let lint: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(lint, json!({"errors": [], "notes": [], "warnings": []}));
}

#[test]
fn text_after_a_declared_name_must_be_a_unit_of_a_number() {
    let variables = || Some(json!({"brand": "#2563eb", "gap": "4px", "w": "8", "half": "0.5"}));
    let css = built_css(
        "width:$wpx height:$w% margin:$wrem flex-grow:$half z-index:$w",
        variables(),
        None,
    );
    assert!(css.contains("{width:8px;}"), "{css}");
    assert!(css.contains("{height:8%;}"), "{css}");
    assert!(css.contains("{margin:8rem;}"), "{css}");
    assert!(css.contains("{z-index:8;}"), "{css}");
    assert!(css.contains("{flex-grow:0.5;}"), "{css}");

    for (class, name) in [
        ("color:$brandd", "brandd"),
        ("color:$brand-x", "brand-x"),
        ("color:$brands", "brands"),
        ("gap:$gap2", "gap2"),
        ("gap:$gappx", "gappx"),
        ("width:$wide", "wide"),
    ] {
        let error = build_error(class, variables(), None);
        assert!(
            error.contains(&format!("Unknown variable '${name}'.")),
            "{class}: {error}"
        );
    }
    let error = build_error("color:$brandd", variables(), None);
    assert!(error.contains("Did you mean '$brand'?"), "{error}");
}

#[test]
fn a_scroll_argument_outside_a_scroll_stops_the_build() {
    for (class, marker) in [
        ("margin:$1", "$1"),
        ("padding:$", "$"),
        ("gap:4px_$2", "$2"),
    ] {
        let error = build_error(class, brand(), None);
        assert!(
            error.contains(&format!("Scroll argument '{marker}' is outside a scroll.")),
            "{class}: {error}"
        );
    }
    // Quoted text and a custom property keep the characters.
    let css = built_css(
        "content:'$1_$' --cash:$/**/primary --price:$1",
        brand(),
        None,
    );
    assert!(css.contains("content:'$1 $'"), "{css}");
    assert!(css.contains("{--cash:$/**/primary;}"), "{css}");
    assert!(css.contains("{--price:$1;}"), "{css}");

    #[cfg(feature = "analyzer")]
    {
        let root = project("margin:$1 color:$brand", brand(), None);
        let output = cli(root.path(), &["lint"]);
        let lint: Value = serde_json::from_slice(&output.stdout).unwrap();
        let errors = lint["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{lint}");
        assert_eq!(errors[0]["code"], "scroll_argument_outside_scroll");
        assert_eq!(errors[0]["occurrence"]["token"], "margin:$1");
    }
}

#[test]
fn a_name_in_parentheses_joins_the_text_after_it() {
    let variables = || Some(json!({"ns": "app", "brand": "#2563eb", "n": "4"}));
    let css = built_css(
        "grid-area:$(ns)-header z-index:$(n)0 color:$(brand) --id:$(ns)|_$(n)",
        variables(),
        None,
    );
    assert!(css.contains("{grid-area:app-header;}"), "{css}");
    assert!(css.contains("{z-index:40;}"), "{css}");
    assert!(css.contains("{color:#2563eb;}"), "{css}");
    assert!(css.contains("{--id:app_4;}"), "{css}");

    let error = build_error("grid-area:$(nss)-header", variables(), None);
    assert!(error.contains("Unknown variable '$nss'."), "{error}");
    assert!(error.contains("Did you mean '$ns'?"), "{error}");

    // Quoted text keeps the characters and substitutes as before: only `$name` is read there.
    let css = built_css("content:'$(ns)'", variables(), None);
    assert!(
        css.contains("content:'$(ns)'") || css.contains("content:'app'"),
        "{css}"
    );
}
