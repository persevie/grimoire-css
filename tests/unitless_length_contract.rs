//! Reject missing length units before optimization can silently supply pixels.

use grimoire_css_lib::{
    build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path, process::Command, process::Output};
use tempfile::{TempDir, tempdir};

fn project(class: &str, extra: Value) -> TempDir {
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

const MODES: [&[&str]; 2] = [&["build"], &["build", "--optimize"]];

/// The diagnostic of a build that must fail, checked in both build modes.
fn build_error(class: &str, extra: Value) -> String {
    let mut errors = MODES.map(|mode| {
        let root = project(class, extra.clone());
        let output = cli(root.path(), mode);
        assert!(!output.status.success(), "{class} must stop {mode:?}");
        assert!(
            !root.path().join("dist/styles.css").exists(),
            "{class}: a failed build must not publish CSS"
        );
        // The temporary root differs between the two runs.
        let root_text = root.path().canonicalize().unwrap().display().to_string();
        text(&output)
            .replace(&root_text, "ROOT")
            // On Windows the messages keep the root as the shell wrote it.
            .replace(&root.path().display().to_string(), "ROOT")
    });
    assert_eq!(
        errors[0], errors[1],
        "{class}: both modes report the same error"
    );
    std::mem::take(&mut errors[0])
}

/// The stylesheets of a build that must succeed: plain, then optimized.
fn built_css(class: &str, extra: Value) -> [String; 2] {
    MODES.map(|mode| {
        let root = project(class, extra.clone());
        let output = cli(root.path(), mode);
        assert!(
            output.status.success(),
            "{class} {mode:?}: {}",
            text(&output)
        );
        fs::read_to_string(root.path().join("dist/styles.css")).unwrap()
    })
}

#[test]
fn a_length_without_a_unit_stops_both_build_modes() {
    let error = build_error("color:red padding:12", json!({}));
    assert!(
        error.contains("Number 12 has no unit in 'padding:12'."),
        "{error}"
    );
    assert!(error.contains("index.html:2:"), "{error}");
    assert!(error.contains("Write 12px"), "{error}");
}

#[test]
fn the_rule_covers_shorthands_functions_areas_and_clauses() {
    for (class, number) in [
        ("margin:4px_8", "8"),
        ("border:1_solid_red", "1"),
        ("box-shadow:0_2_4px_red", "2"),
        ("transform:translateX(10)", "10"),
        ("grid-template-columns:repeat(3,100)", "100"),
        ("md__font-size:18", "18"),
        ("{:hover}width:200", "200"),
    ] {
        let error = build_error(class, json!({}));
        assert!(
            error.contains(&format!("Number {number} has no unit")),
            "{class}: {error}"
        );
    }
}

#[test]
fn substituted_values_and_important_are_checked() {
    let variables = json!({"variables": {"w": "8"}});
    let error = build_error("width:$w", variables);
    assert!(
        error.contains("Number 8 has no unit in 'width:8'."),
        "{error}"
    );

    let scrolls = json!({"scrolls": [{"name": "box", "spells": ["padding:$"]}]});
    let error = build_error("box:6", scrolls);
    assert!(
        error.contains("Number 6 has no unit in 'padding:6'."),
        "{error}"
    );

    let error = build_error("gap:8_!important", json!({}));
    assert!(error.contains("Number 8 has no unit"), "{error}");
}

#[test]
fn valid_numbers_build_in_both_modes() {
    // Each declaration is in the plain CSS as written.
    let class = "line-height:1.5 flex:1 z-index:10 opacity:0.5 font-weight:700 \
                 aspect-ratio:16/9 grid-row:2 scale:1.1 margin:0_auto \
                 padding:0 width:calc(2_*_8px) transform:scale(1.5) \
                 grid-template-columns:repeat(2,1fr) height:var(--h,12) --gap:12";
    let [plain, optimized] = built_css(class, json!({}));
    for declaration in [
        "{line-height:1.5;}",
        "{flex:1;}",
        "{z-index:10;}",
        "{margin:0 auto;}",
        "{width:calc(2 * 8px);}",
        "{height:var(--h,12);}",
        "{--gap:12;}",
    ] {
        assert!(plain.contains(declaration), "{declaration}: {plain}");
    }
    assert!(optimized.contains("line-height:1.5"), "{optimized}");
    assert!(!optimized.contains("2px"), "{optimized}");
}

#[test]
fn a_property_of_the_config_keeps_its_number() {
    // The parser keeps an unknown property as raw tokens. In the SVG property the
    // number is a valid length in user units.
    let properties = json!({"properties": ["my-size", "stroke-width"]});
    let [plain, optimized] = built_css("my-size:12 stroke-width:2", properties);
    assert!(plain.contains("{my-size:12;}"), "{plain}");
    assert!(plain.contains("{stroke-width:2;}"), "{plain}");
    assert!(optimized.contains("my-size:12}"), "{optimized}");
    // The optimizer writes the SVG user unit as pixels; the meaning is the same.
    assert!(optimized.contains("stroke-width:2px}"), "{optimized}");
}

#[test]
fn explain_and_build_in_memory_return_the_same_error() {
    #[cfg(feature = "analyzer")]
    {
        let root = project("color:red", json!({}));
        let output = cli(root.path(), &["explain", "padding:12"]);
        assert!(!output.status.success());
        assert!(
            text(&output).contains("Number 12 has no unit"),
            "{}",
            text(&output)
        );
    }

    let error = build_in_memory(&ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec!["<p class=\"padding:12\"></p>".into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: HashMap::new(),
        browserslist_content: None,
    })
    .unwrap_err()
    .to_string();
    assert!(error.contains("Number 12 has no unit"), "{error}");
}
