//! Static lint and build diagnostics share codes and messages for individual tokens.

use grimoire_css_lib::{BuildOptions, build_with};
use serde_json::{Value, json};
#[cfg(feature = "analyzer")]
use std::path::Path;
use std::{collections::BTreeSet, fs, process::Command};
use tempfile::{TempDir, tempdir};

/// One class per line: the token and the code of its advisory.
const ADVISORIES: [(&str, &str); 13] = [
    ("tablet__gap:4px", "not_an_area"),
    ("hover__color:red", "state_as_area"),
    ("color:", "empty_value"),
    ("color:blue;", "trailing_semicolon"),
    ("{:hover}colr:red", "unknown_property"),
    ("colr:red", "similar_property"),
    ("{_a}md__color:red", "misplaced_prefix"),
    ("{:placeholder}color:gray", "pseudo_element_with_one_colon"),
    ("{:md}color:red", "area_as_pseudo_class"),
    ("{:hoverr}color:red", "unknown_pseudo_class"),
    ("@foo_(x)__color:red", "unknown_at_rule"),
    ("{&div}color:red", "name_after_ampersand"),
    ("{.my_class}color:red", "underscore_in_clause"),
];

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

#[cfg(feature = "analyzer")]
fn lint(root: &Path) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("lint")
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

type Finding = (String, String, String, u64, u64);

#[cfg(feature = "analyzer")]
fn findings(messages: &Value) -> BTreeSet<Finding> {
    messages
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["code"].as_str().unwrap().to_string(),
                item["message"].as_str().unwrap().to_string(),
                item["occurrence"]["token"].as_str().unwrap().to_string(),
                item["occurrence"]["line"].as_u64().unwrap(),
                item["occurrence"]["column"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn lint_reports_the_advisories_of_the_build_with_their_codes() {
    // The same code, text, token and place as the build warning.
    let classes = ADVISORIES.map(|(class, _)| class);
    let root = project(&classes, json!({}));
    let options = BuildOptions {
        dry_run: true,
        ..Default::default()
    };
    let summary = build_with(root.path(), &options).unwrap();
    let from_build = summary
        .spell_warnings
        .iter()
        .map(|warning| {
            (
                warning.code.to_string(),
                warning.message.clone(),
                warning.token.clone(),
                warning.line as u64,
                warning.column as u64,
            )
        })
        .collect::<BTreeSet<Finding>>();
    #[cfg(feature = "analyzer")]
    {
        let from_lint = findings(&lint(root.path())["warnings"]);
        assert_eq!(from_lint, from_build);
    }

    let expected = ADVISORIES
        .iter()
        .zip(2..)
        .map(|((class, code), line)| (code.to_string(), class.to_string(), line))
        .collect::<BTreeSet<_>>();
    let found = from_build
        .iter()
        .map(|(code, _, token, line, _)| (code.clone(), token.clone(), *line))
        .collect::<BTreeSet<_>>();
    assert_eq!(found, expected);
}

#[test]
#[cfg(feature = "analyzer")]
fn lint_reports_a_length_without_a_unit() {
    // A direct spell and a scroll that expands to the length.
    let scrolls = json!({"scrolls": [{"name": "box", "spells": ["padding:$"]}]});
    let root = project(
        &["margin:4px_8", "box:6", "line-height:1.5 padding:8px"],
        scrolls,
    );
    let report = lint(root.path());
    let found = findings(&report["errors"])
        .into_iter()
        .map(|(code, message, token, line, _)| (code, message, token, line))
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 2, "{report}");
    assert_eq!(found[0].0, "unitless_length");
    assert!(
        found
            .iter()
            .any(|(_, message, token, line)| token == "margin:4px_8"
                && *line == 2
                && message.starts_with("Number 8 has no unit in 'margin:4px 8'.")),
        "{report}"
    );
    assert!(
        found
            .iter()
            .any(|(_, message, token, line)| token == "box:6"
                && *line == 3
                && message.starts_with("Number 6 has no unit in 'padding:6'.")),
        "{report}"
    );
}

#[test]
#[cfg(feature = "analyzer")]
fn lint_of_a_project_without_findings_is_empty() {
    let root = project(
        &[
            "display:flex gap:8px",
            "md__{:hover}color:#1d4ed8",
            "card another-class md:flex",
        ],
        json!({}),
    );
    assert_eq!(
        lint(root.path()),
        json!({"errors": [], "notes": [], "warnings": []})
    );
}

#[test]
fn lint_does_not_report_what_needs_the_context_of_a_file() {
    // The build reports the conflict; the handbook names `build --dry-run` for it.
    let root = project(&["color:red color:blue"], json!({}));
    #[cfg(feature = "analyzer")]
    {
        assert_eq!(
            lint(root.path()),
            json!({"errors": [], "notes": [], "warnings": []})
        );
    }

    let options = BuildOptions {
        dry_run: true,
        ..Default::default()
    };
    assert_eq!(
        build_with(root.path(), &options).unwrap().overrides.len(),
        1
    );

    let guide = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .args(["guide", "commands"])
        .output()
        .unwrap();
    let guide = String::from_utf8_lossy(&guide.stdout);
    assert!(
        guide.contains("lint checks each class on its own") && guide.contains("build --dry-run"),
        "{guide}"
    );
}
