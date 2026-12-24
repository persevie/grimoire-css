//! Compile multiple declarations under one area and selector clause.

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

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

/// The stylesheet and the build text of a project that must build.
fn built(classes: &[&str], extra: Value) -> (String, String) {
    let root = project(classes, extra);
    let output = cli(root.path(), &["build"]);
    assert!(output.status.success(), "{classes:?}: {}", text(&output));
    (
        fs::read_to_string(root.path().join("dist/styles.css")).unwrap(),
        text(&output),
    )
}

fn build_error(class: &str) -> String {
    let root = project(&[class], json!({}));
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success(), "{class} must stop the build");
    text(&output)
}

#[test]
fn each_declaration_gets_a_rule_with_the_class_of_the_whole_spell() {
    let (css, _) = built(&["color:navy;opacity:0.8"], json!({}));
    assert_eq!(
        css,
        ".color\\:navy\\;opacity\\:0\\.8{color:navy;}.color\\:navy\\;opacity\\:0\\.8{opacity:0.8;}"
    );
}

#[test]
fn the_area_and_the_clause_apply_to_every_declaration() {
    let (css, _) = built(
        &["md__{:hover}color:navy;opacity:0.8;padding:4px_8px"],
        json!({}),
    );
    let class = ".md\\_\\_\\{\\:hover\\}color\\:navy\\;opacity\\:0\\.8\\;padding\\:4px\\_8px:hover";
    assert_eq!(
        css,
        format!(
            "@media (min-width: 768px){{{class}{{color:navy;}}{class}{{opacity:0.8;}}{class}{{padding:4px 8px;}}}}"
        )
    );

    let (css, _) = built(&["{_a,:focus}color:red;text-decoration:none"], json!({}));
    assert!(css.contains(" a,"), "{css}");
    assert!(css.matches("{color:red;}").count() == 1, "{css}");
    assert!(css.matches("{text-decoration:none;}").count() == 1, "{css}");
}

#[test]
fn a_semicolon_in_a_string_or_in_parentheses_does_not_separate() {
    let (css, _) = built(
        &[
            "content:'a;b'",
            "background-image:url(data:image/png;base64,AAAA)",
        ],
        json!({}),
    );
    assert!(css.contains("{content:'a;b';}"), "{css}");
    assert!(
        css.contains("{background-image:url(data:image/png;base64,AAAA);}"),
        "{css}"
    );

    let (css, _) = built(&["content:'a;b';color:red"], json!({}));
    assert!(css.contains("{content:'a;b';}"), "{css}");
    assert!(css.contains("{color:red;}"), "{css}");
}

#[test]
fn every_declaration_is_checked_as_a_spell() {
    let error = build_error("color:navy;opcity:0.8");
    assert!(error.contains("'opcity:0.8'"), "{error}");
    assert!(
        error.contains("opacity"),
        "the error names the similar property: {error}"
    );

    let error = build_error("color:navy;;opacity:0.8");
    assert!(error.contains("has nothing between two ';'"), "{error}");

    let error = build_error("color:navy;bold");
    assert!(error.contains("'bold'"), "{error}");

    let error = build_error("color:navy;padding:12");
    assert!(
        error.contains("Number 12 has no unit in 'padding:12'."),
        "{error}"
    );

    let error = build_error("color:navy;margin:$nope");
    assert!(error.contains("Unknown variable '$nope'."), "{error}");

    let error = build_error("color:navy;width:calc(100%-8px)");
    assert!(error.contains("without spaces"), "{error}");
}

#[test]
fn a_scroll_is_not_a_declaration_of_a_group() {
    let root = project(
        &["color:navy;chip"],
        json!({"scrolls": [{"name": "chip", "spells": ["padding:4px"]}]}),
    );
    let output = cli(root.path(), &["build"]);
    assert!(!output.status.success());
    let error = text(&output);
    assert!(error.contains("'chip'"), "{error}");
    assert!(error.contains("separate class"), "{error}");
}

#[test]
fn variables_functions_important_and_animations_work_in_each_declaration() {
    let extra = json!({"variables": {"brand": "#2563eb"}});
    let (css, _) = built(
        &[
            "color:$brand;background-color:g-darken(#ffffff_10);margin:0_!important;animation:fade-in_1s",
        ],
        extra,
    );
    assert!(css.contains("{color:#2563eb;}"), "{css}");
    assert!(css.contains("{margin:0 !important;}"), "{css}");
    assert!(css.contains("@keyframes fade-in"), "{css}");
    assert!(css.contains("animation:"), "{css}");
    assert!(css.contains("{background-color:#e6e6e6;}"), "{css}");
}

#[test]
fn a_trailing_semicolon_keeps_its_warning() {
    // Reject a trailing semicolon in both single and grouped declarations.
    let (css, message) = built(&["color:blue;"], json!({}));
    assert_eq!(css, ".color\\:blue\\;{color:blue;}");
    assert!(message.contains("ends with ';'"), "{message}");

    let (css, message) = built(&["color:blue;opacity:0.5;"], json!({}));
    assert!(
        css.contains("{color:blue;}") && css.contains("{opacity:0.5;}"),
        "{css}"
    );
    assert!(message.contains("ends with ';'"), "{message}");
}

#[test]
fn the_order_of_classes_does_not_change_the_css() {
    // Groups and scrolls precede standalone spells.
    let (first, _) = built(
        &["opacity:1 {:hover}color:navy;opacity:0.8 color:red"],
        json!({}),
    );
    let (second, _) = built(
        &["color:red {:hover}color:navy;opacity:0.8 opacity:1"],
        json!({}),
    );
    assert_eq!(first, second);
    let group = first.find("{color:navy;}").unwrap();
    assert!(group < first.find("{color:red;}").unwrap(), "{first}");
    assert!(group < first.find("{opacity:1;}").unwrap(), "{first}");
}

#[test]
fn a_conflict_is_found_for_every_declaration_of_a_group() {
    let (_, message) = built(&["color:navy;opacity:0.8 opacity:0.5"], json!({}));
    assert!(
        message.contains("'color:navy;opacity:0.8' and 'opacity:0.5' set the same property"),
        "{message}"
    );
    let (_, message) = built(&["opacity:0.5 md__color:navy;opacity:0.8"], json!({}));
    assert!(
        !message.contains("set the same property"),
        "another area: {message}"
    );
    let (_, message) = built(
        &["{:hover}opacity:0.5 {:hover}color:navy;opacity:0.8"],
        json!({}),
    );
    assert!(message.contains("set the same property"), "{message}");
    let (_, message) = built(
        &["a:hover color:navy;opacity:0.8 padding:0;margin:0"],
        json!({}),
    );
    assert!(!message.contains("set the same property"), "{message}");
    // A property written twice in one group is a CSS fallback.
    let (css, message) = built(&["width:100px;width:fit-content"], json!({}));
    assert!(!message.contains("set the same property"), "{message}");
    assert!(css.find("{width:100px;}").unwrap() < css.find("{width:fit-content;}").unwrap());
}

#[test]
fn the_summary_and_the_tools_count_a_group_by_its_declarations() {
    #[cfg(feature = "analyzer")]
    {
        let root = project(
            &[
                "md__{:hover}color:navy;opacity:0.8",
                "padding:4px;margin:4px_8",
            ],
            json!({}),
        );
        let output = cli(root.path(), &["lint"]);
        let lint: Value = serde_json::from_slice(&output.stdout).unwrap();
        let errors = lint["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{lint}");
        assert_eq!(errors[0]["code"], "unitless_length");
        assert_eq!(errors[0]["occurrence"]["token"], "padding:4px;margin:4px_8");
    }

    let root = project(&["md__{:hover}color:navy;opacity:0.8"], json!({}));
    let output = cli(root.path(), &["build"]);
    let message = text(&output);
    assert!(output.status.success(), "{message}");
    assert!(!message.contains("scroll activation"), "{message}");

    #[cfg(feature = "analyzer")]
    {
        let index: Value = serde_json::from_slice(&cli(root.path(), &["index"]).stdout).unwrap();
        assert_eq!(index["scroll_references"], json!([]), "{index}");
        let expanded = index["top_expanded_spells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["spell"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert!(expanded.contains(&"opacity:0.8".to_string()), "{index}");

        let refs: Value =
            serde_json::from_slice(&cli(root.path(), &["refs", "opacity:0.8"]).stdout).unwrap();
        assert!(
            refs.to_string()
                .contains("md__{:hover}color:navy;opacity:0.8"),
            "{refs}"
        );

        let explain = cli(
            root.path(),
            &["explain", "md__{:hover}color:navy;opacity:0.8"],
        );
        let explained = text(&explain);
        assert!(
            explained.contains("{color:navy;}") && explained.contains("{opacity:0.8;}"),
            "{explained}"
        );
    }
}

#[test]
fn a_scroll_of_the_config_takes_a_group() {
    let extra = json!({"scrolls": [{"name": "text-link", "spells": ["color:navy", "{:hover}color:blue;text-decoration:underline"]}]});
    let (css, _) = built(&["md__text-link"], extra);
    assert!(css.contains("{color:navy;}"), "{css}");
    assert!(css.contains(":hover{color:blue;}"), "{css}");
    assert!(css.contains(":hover{text-decoration:underline;}"), "{css}");
    assert!(css.starts_with("@media (min-width: 768px){"), "{css}");
}
