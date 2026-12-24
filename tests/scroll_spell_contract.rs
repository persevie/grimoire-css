//! An element of a scroll that is not a spell stops the build
//! with the fix. Before, the build silently dropped it and wrote the CSS without the table stripes.
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn project(spells: &[&str]) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let config_json = json!({
        "projects": [{"inputPaths": ["index.html"], "output": "dist/styles.css"}],
        "scrolls": [{"name": "compare-row", "spells": spells}],
    });
    fs::write(&config, serde_json::to_vec(&config_json).unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        "<table><tr class=\"compare-row\"></tr></table>",
    )
    .unwrap();
    root
}

fn run(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn an_effect_without_colon_in_a_scroll_stops_the_build_with_the_fix() {
    let root = project(&["color:red", "nth-child(even)background-color:#f2f4f8"]);
    let (ok, out) = run(root.path(), &["build"]);
    assert!(!ok, "{out}");
    for expected in [
        "'nth-child(even)background-color:#f2f4f8' in the scroll 'compare-row' is not a spell.",
        "index.html:1:19",
        "{:nth-child(even)}background-color:#f2f4f8",
    ] {
        assert!(out.contains(expected), "{expected}: {out}");
    }
    assert!(!root.path().join("dist/styles.css").exists());
    // explain uses the same scroll expansion.
    #[cfg(feature = "analyzer")]
    {
        let (ok, out) = run(root.path(), &["explain", "compare-row"]);
        assert!(!ok, "{out}");
        assert!(out.contains("is not a spell."), "{out}");
    }
}

#[test]
fn a_pseudo_element_without_focus_in_a_scroll_stops_the_build() {
    let root = project(&["::-webkit-details-marker:display_none"]);
    let (ok, out) = run(root.path(), &["build"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("A pseudo-element too. Example: {::marker}color:red"),
        "{out}"
    );
    // `r` is an SVG property, but `::-webkit-details-marke` is not an effect: no wrong fix.
    assert!(!out.contains("Correct:"), "{out}");
}

#[test]
fn the_corrected_scroll_builds_the_stripes() {
    let root = project(&[
        "{:nth-child(even)}background-color:#f2f4f8",
        "{::-webkit-details-marker}display:none",
    ]);
    let (ok, out) = run(root.path(), &["build"]);
    assert!(ok, "{out}");
    let css = fs::read_to_string(root.path().join("dist/styles.css")).unwrap();
    assert!(
        css.contains(".compare-row:nth-child(even){background-color:#f2f4f8;}"),
        "{css}"
    );
    assert!(
        css.contains("::-webkit-details-marker{display:none;}"),
        "{css}"
    );
}

fn built_css(root: &Path, args: &[&str]) -> String {
    let (ok, out) = run(root, args);
    assert!(ok, "{out}");
    fs::read_to_string(root.join("dist/styles.css")).unwrap()
}

fn position(css: &str, text: &str) -> usize {
    css.find(text)
        .unwrap_or_else(|| panic!("no '{text}' in {css}"))
}

#[test]
fn an_area_in_a_scroll_comes_after_the_base_rules_in_any_written_order() {
    // `@media` was written first, and the base rule with the same weight beat it.
    for spells in [
        ["md__margin:1px", "margin:2px"],
        ["margin:2px", "md__margin:1px"],
    ] {
        let root = project(&spells);
        let css = built_css(root.path(), &["build"]);
        assert!(
            position(&css, "margin:2px") < position(&css, "@media"),
            "{css}"
        );
    }
}

#[test]
fn areas_of_a_scroll_and_of_plain_spells_are_ordered_by_width() {
    // `lg__` in a scroll stayed before `md__` of a plain spell, so md won on wide screens.
    let root = project(&["color:red", "lg__gap:1px"]);
    let page = root.path().join("index.html");
    let html = fs::read_to_string(&page).unwrap();
    fs::write(&page, format!("{html}\n<p class=\"md__gap:2px\"></p>\n")).unwrap();
    let css = built_css(root.path(), &["build"]);
    assert!(
        position(&css, "min-width: 768px") < position(&css, "min-width: 1024px"),
        "{css}"
    );
}

#[test]
fn a_scroll_with_an_area_writes_its_base_spells_first_inside_the_area() {
    let root = project(&["lg__gap:1px", "gap:2px"]);
    let page = root.path().join("index.html");
    let html = fs::read_to_string(&page).unwrap();
    fs::write(&page, html.replace("class=\"", "class=\"md__")).unwrap();
    let css = built_css(root.path(), &["build"]);
    assert!(
        position(&css, "gap:2px") < position(&css, "gap:1px"),
        "{css}"
    );
}
