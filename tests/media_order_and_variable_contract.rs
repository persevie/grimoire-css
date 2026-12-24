use serde_json::{Value, json};
use std::{fs, process::Command};
use tempfile::tempdir;

/// Builds one page and returns the CSS, or panics with the CLI output.
fn build(config: Value, classes: &str) -> String {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<div class=\"{classes}\"></div>"),
    )
    .unwrap();
    let mut config = config;
    config["projects"] = json!([{"projectName": "main", "inputPaths": ["index.html"],
        "output":"dist/styles.css"}]);
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root.path())
        .arg("build")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fs::read_to_string(root.path().join("dist/styles.css")).unwrap()
}

fn position(css: &str, needle: &str) -> usize {
    css.find(needle)
        .unwrap_or_else(|| panic!("{needle} not in {css}"))
}

#[test]
fn media_blocks_follow_the_lower_width_bound() {
    // A later block wins at equal specificity, so a wider area must come later.
    let css = build(
        json!({}),
        "lg__gap:3px (min-width:40em)__gap:0px md__gap:2px (width>=900px)__gap:9px sm__gap:1px xl__gap:4px",
    );
    // 40em is 640px: it ties with sm and keeps the class order. The build writes each query as
    // generated, so the order is the engine's own, not the optimizer's.
    assert!(
        position(&css, "(min-width:40em)") < position(&css, "(min-width: 640px)"),
        "{css}"
    );
    let order = [
        "(min-width: 640px)",
        "(min-width: 768px)",
        "(width>=900px)",
        "(min-width: 1024px)",
        "(min-width: 1280px)",
    ];
    let found: Vec<usize> = order.iter().map(|needle| position(&css, needle)).collect();
    assert!(found.windows(2).all(|pair| pair[0] < pair[1]), "{css}");
}

#[test]
fn a_query_without_a_lower_width_bound_comes_after_the_width_blocks() {
    let css = build(json!({}), "print__color:black lg__color:red md__color:blue");
    assert!(
        position(&css, "(min-width: 768px)") < position(&css, "(min-width: 1024px)"),
        "{css}"
    );
    assert!(
        position(&css, "(min-width: 1024px)") < position(&css, "@media print"),
        "{css}"
    );
}

#[test]
fn a_scroll_spell_reads_a_config_variable_and_keeps_its_argument() {
    let css = build(
        json!({
            "variables": {"primary": "#3b5bdb"},
            "scrolls": [{"name": "btn", "spells": ["background-color:$primary", "padding:$"]}]
        }),
        "btn:8px",
    );
    assert!(css.contains("background-color:#3b5bdb"), "{css}");
    assert!(css.contains("padding:8px"), "{css}");
}

#[test]
fn a_variable_name_that_starts_with_another_name_keeps_its_own_value() {
    for variables in [
        json!({"primary": "#3b5bdb", "primary-hover": "#2f4ac0"}),
        json!({"primary-hover": "#2f4ac0", "primary": "#3b5bdb"}),
    ] {
        let css = build(
            json!({"variables": variables}),
            "color:$primary {:hover}color:$primary-hover border:1px_solid_$primary",
        );
        assert!(css.contains("color:#3b5bdb"), "{css}");
        assert!(css.contains(":hover{color:#2f4ac0;}"), "{css}");
        assert!(css.contains("border:1px solid #3b5bdb"), "{css}");
        assert!(!css.contains("-hover}"), "{css}");
    }
}
