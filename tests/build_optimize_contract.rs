//! `build` writes the CSS of spells as written; `--optimize` and
//! `"optimize": true` minify and rewrite it for browser targets; `explain` shows what `build` writes.
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

// `system-ui` is the value that `defaults` targets expand; `0.5` is the number a minifier shortens.
const SPELLS: &str = "font-family:system-ui,_sans-serif opacity:0.5";

fn project(optimize_in_config: bool, browserslist: Option<&str>) -> tempfile::TempDir {
    let root = tempdir().unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("index.html"),
        format!("<div class=\"{SPELLS}\"></div>"),
    )
    .unwrap();
    let mut json = serde_json::json!({
        "projects": [{"projectName": "main", "inputPaths": ["index.html"], "output":"dist/styles.css"}]
    });
    if optimize_in_config {
        json["optimize"] = serde_json::json!(true);
    }
    fs::write(&config, serde_json::to_vec(&json).unwrap()).unwrap();
    if let Some(queries) = browserslist {
        fs::write(root.path().join(".browserslistrc"), queries).unwrap();
    }
    root
}

fn grimoire(root: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn built_css(root: &Path, args: &[&str]) -> String {
    grimoire(root, args);
    fs::read_to_string(root.join("dist/styles.css")).unwrap()
}

#[test]
fn default_build_writes_spells_as_written_and_no_browserslist() {
    let root = project(false, None);
    let css = built_css(root.path(), &["build"]);
    assert!(
        css.contains("{font-family:system-ui, sans-serif;}"),
        "{css}"
    );
    assert!(css.contains("{opacity:0.5;}"), "{css}");
    assert!(!root.path().join(".browserslistrc").exists());
}

#[test]
fn default_build_ignores_an_existing_browserslist() {
    let root = project(false, Some("defaults"));
    let css = built_css(root.path(), &["build"]);
    assert!(
        css.contains("{font-family:system-ui, sans-serif;}"),
        "{css}"
    );
}

#[test]
fn optimize_flag_and_config_option_minify_for_modern_targets_without_a_browserslist() {
    for (config, args) in [
        (false, &["build", "--optimize"][..]),
        (true, &["build"][..]),
    ] {
        let root = project(config, None);
        let css = built_css(root.path(), args);
        assert!(css.contains("opacity:.5"), "{config}: {css}");
        assert!(
            css.contains("font-family:system-ui,sans-serif}"),
            "{config}: {css}"
        );
        assert!(!root.path().join(".browserslistrc").exists(), "{config}");
    }
}

#[test]
fn optimize_uses_the_targets_of_an_existing_browserslist() {
    let root = project(false, Some("defaults"));
    let css = built_css(root.path(), &["build", "--optimize"]);
    // `defaults` include browsers without system-ui, so the optimizer adds fallback families.
    assert!(css.contains("system-ui,-apple-system"), "{css}");
}

#[test]
#[cfg(feature = "analyzer")]
fn explain_shows_the_css_that_a_default_build_writes() {
    for spell in [
        "font-family:system-ui,_sans-serif",
        "opacity:0.5",
        "md__gap:8px",
        "{:hover}color:red",
    ] {
        let root = project(false, None);
        fs::write(
            root.path().join("index.html"),
            format!("<div class=\"{spell}\"></div>"),
        )
        .unwrap();
        let built = built_css(root.path(), &["build"]);
        let explained: serde_json::Value =
            serde_json::from_str(&grimoire(root.path(), &["explain", spell, "--json"])).unwrap();
        let preview = explained[0]["css"]
            .as_str()
            .unwrap_or_else(|| panic!("{explained}"));
        assert_eq!(preview, built, "{spell}");
    }
}
