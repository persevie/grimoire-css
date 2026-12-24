//! Compile each example directly from the Tailwind migration table in the CLI guide.

use serde_json::json;
use std::{fs, path::Path, process::Command, process::Output};
use tempfile::tempdir;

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

/// The spell of each row `  form  =>  spell`.
fn rows(guide: &str) -> Vec<String> {
    guide
        .lines()
        .filter_map(|line| line.split_once("=>"))
        .map(|(_, spell)| spell.trim().to_string())
        .collect()
}

#[test]
fn each_row_of_the_table_builds_without_a_warning() {
    let root = tempdir().unwrap();
    let root = root.path();
    let guide = text(&cli(root, &["guide", "tailwind"]));
    let spells = rows(&guide);
    assert_eq!(spells.len(), 29, "{spells:?}");
    assert!(
        spells.iter().all(|spell| !spell.contains(' ')),
        "{spells:?}"
    );

    // The project of the guide: `init --tokens` and the config lines that the guide shows.
    let body = spells
        .iter()
        .map(|spell| format!("<p class=\"{spell}\">x</p>\n"))
        .collect::<String>();
    fs::write(
        root.join("index.html"),
        format!(
            "<!doctype html><html><head><link rel=\"stylesheet\" href=\"dist/base.css\"><link rel=\"stylesheet\" href=\"dist/styles.css\"></head><body>\n{body}</body></html>\n"
        ),
    )
    .unwrap();
    let init = cli(root, &["init", "--auto", "--tokens"]);
    assert!(init.status.success(), "{}", text(&init));
    let config_path = root.join("grimoire/config/grimoire.config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    // The table shows the syntax; the token mode is checked by the next test.
    config.as_object_mut().unwrap().remove("tokens");
    config["clauses"] = json!({
        "group-hover": ".group:hover_&",
        "peer-checked": ".peer:checked_~_&",
        "dark": "[data-theme=dark]_&"
    });
    config["areas"] = json!({
        "tablet": "(width>=900px)",
        "motion-reduce": "(prefers-reduced-motion:reduce)"
    });
    config["scrolls"] = json!([
        {"name": "btn", "spells": ["padding:$space-2_$space-4", "border-radius:$radius-md"]}
    ]);
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    // Each line of the config that the guide prints is in the config of this test.
    for line in [
        "\"group-hover\": \".group:hover_&\"",
        "\"peer-checked\": \".peer:checked_~_&\"",
        "\"dark\": \"[data-theme=dark]_&\"",
        "\"tablet\": \"(width>=900px)\"",
        "\"motion-reduce\": \"(prefers-reduced-motion:reduce)\"",
        "{\"name\": \"btn\", \"spells\": [\"padding:$space-2_$space-4\", \"border-radius:$radius-md\"]}",
    ] {
        assert!(guide.contains(line), "guide lacks {line}");
    }

    let build = cli(root, &["build"]);
    let shown = text(&build);
    assert!(build.status.success(), "{shown}");
    assert!(!shown.contains("warning"), "{shown}");
    let distinct = spells
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    assert_eq!(distinct, spells.len(), "a spell is in two rows");
    assert!(
        shown.contains(&format!(
            "Wrote dist/styles.css: 2 scroll activation(s), {} standalone spell(s)",
            distinct - 2
        )),
        "{shown}"
    );

    let css = fs::read_to_string(root.join("dist/styles.css")).unwrap();
    for rule in [
        "@media (min-width: 768px){",
        ":hover{text-decoration:underline;}",
        ":first-child{margin-top:0;}",
        ":nth-child(odd){opacity:0.5;}",
        ":has(:checked){font-weight:700;}",
        "[data-state=open]{display:block;}",
        "[aria-expanded=true]{font-weight:700;}",
        ">svg{width:16px;}",
        ".group:hover .",
        ".peer:checked ~ .",
        "[data-theme=dark] .",
        "@media (prefers-color-scheme:dark){",
        "@media print{",
        "@media (prefers-reduced-motion:reduce){",
        "@supports (display:grid){",
        "@container (width>=28rem){",
        "{display:block !important;}",
        "@media (width>=900px){",
        "padding:var(--space-4);",
        "gap:var(--space-2);",
        "font-size:var(--text-lg);",
        "border-radius:var(--radius-md);",
        "padding:var(--space-2) var(--space-4);",
        "@layer components{",
    ] {
        assert!(css.contains(rule), "{rule}: {css}");
    }
    // The group of two properties gives both rules for one class.
    assert!(css.contains("opacity:0.8;"), "{css}");
}

#[test]
fn the_literal_of_the_guide_gives_the_warning_of_the_token_mode() {
    // The guide says: with "tokens": "warn", padding:13px gives a warning.
    let root = tempdir().unwrap();
    let root = root.path();
    fs::write(root.join("index.html"), "<p class=\"padding:13px\">x</p>").unwrap();
    assert!(cli(root, &["init", "--auto", "--tokens"]).status.success());
    let shown = text(&cli(root, &["build"]));
    assert!(
        shown.contains("Length 13px in 'padding:13px' is not a token."),
        "{shown}"
    );
}

#[test]
fn the_topic_is_listed_and_the_handbook_does_not_grow() {
    let root = tempdir().unwrap();
    let help = text(&cli(root.path(), &["guide", "--help"]));
    assert!(help.contains("  tailwind   "), "{help}");
    let handbook = text(&cli(root.path(), &["guide"]));
    assert!(
        !handbook.contains("From Tailwind CSS"),
        "the topic must stay out of the handbook"
    );
    let unknown = cli(root.path(), &["guide", "tailwnd"]);
    assert!(!unknown.status.success());
    assert!(text(&unknown).contains("tailwind"), "{}", text(&unknown));
}
