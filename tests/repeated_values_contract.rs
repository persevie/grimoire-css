//! `suggest-scrolls` names the color and length literals that repeat and the ones
//! that a token of the project already has.

#![cfg(feature = "analyzer")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

/// A project with two pages. `extra` adds keys to the config.
fn project(pages: &[&[&str]], extra: Value) -> TempDir {
    let root = tempdir().unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(
        root.path().join("grimoire/tokens.css"),
        ":root{--space-2:8px;--radius-md:8px;--ink:#102030}",
    )
    .unwrap();
    let mut inputs = Vec::new();
    for (index, classes) in pages.iter().enumerate() {
        let name = format!("page{index}.html");
        let body = classes
            .iter()
            .map(|class| format!("<p class=\"{class}\">x</p>\n"))
            .collect::<String>();
        fs::write(root.path().join(&name), body).unwrap();
        inputs.push(name);
    }
    let mut config = json!({
        "projects": [{"inputPaths": inputs, "output": "dist/styles.css"}]
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    root
}

fn suggest(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(root)
        .arg("suggest-scrolls")
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

const PAGES: &[&[&str]] = &[
    &[
        "color:#1D4ED8",
        "border:1px_solid_#1d4ed8",
        "padding:13px",
        "margin:13px_auto",
        "color:#abc",
        "width:13px",
        "color:$brand",
    ],
    &[
        "background-color:#1d4ed8",
        "gap:13px",
        "outline-color:#aabbcc",
        "padding:8px",
        "color:#FF0000",
        "color:#102030",
        "padding:0_1px",
        "--tone:#1d4ed8",
    ],
];

fn tokens() -> Value {
    json!({
        "variables": {"brand": "#ff0000"},
        "shared": [{"output": "dist/base.css", "styles": ["grimoire/tokens.css"]}]
    })
}

#[test]
fn repeated_literals_are_listed_by_count_then_value() {
    // The value after normalization, the count, up to three places; the default
    // threshold is three uses. `width:13px`, `0`, `1px` and `--tone:` are not literals of the
    // token mode, and a literal that occurs twice stays out.
    let root = project(PAGES, tokens());
    let report = suggest(root.path(), &[]);
    // The places stay relative when --root is not the canonical path of the project.
    let elsewhere = tempfile::tempdir().unwrap();
    let given = root.path().to_str().unwrap();
    assert_eq!(suggest(elsewhere.path(), &["--root", given]), report);
    assert_eq!(
        report["repeated_values"],
        json!([
            {
                "value": "#1d4ed8",
                "count": 3,
                "places": ["page0.html:1:11", "page0.html:2:11", "page1.html:1:11"],
                "more_places": 0
            },
            {
                "value": "13px",
                "count": 3,
                "places": ["page0.html:3:11", "page0.html:4:11", "page1.html:2:11"],
                "more_places": 0
            }
        ])
    );
}

#[test]
fn a_literal_that_a_token_has_names_the_token() {
    // A config variable, a CSS token and a value that two tokens share. One use is
    // enough: the replacement needs no new token.
    let root = project(PAGES, tokens());
    let report = suggest(root.path(), &[]);
    assert_eq!(
        report["use_variable"],
        json!([
            {
                "value": "#102030",
                "count": 1,
                "places": ["page1.html:6:11"],
                "more_places": 0,
                "use": ["$ink"]
            },
            {
                "value": "#ff0000",
                "count": 1,
                "places": ["page1.html:5:11"],
                "more_places": 0,
                "use": ["$brand"]
            },
            {
                "value": "8px",
                "count": 1,
                "places": ["page1.html:4:11"],
                "more_places": 0,
                "use": ["$radius-md", "$space-2"]
            }
        ])
    );
}

#[test]
fn the_threshold_and_the_limit_are_options() {
    // --min-uses; --top limits each list and the rest is counted.
    let root = project(PAGES, tokens());
    let two = suggest(root.path(), &["--min-uses", "2"]);
    let values = |report: &Value| {
        report["repeated_values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["value"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(values(&two), ["#1d4ed8", "13px", "#aabbcc"]);
    let four = suggest(root.path(), &["--min-uses", "4"]);
    assert!(four.get("repeated_values").is_none(), "{four}");
    assert!(four.get("use_variable").is_some(), "{four}");

    let one = suggest(root.path(), &["--top", "1", "--min-uses", "2"]);
    assert_eq!(values(&one), ["#1d4ed8"]);
    assert_eq!(one["more_repeated_values"], json!(2));
    assert_eq!(one["use_variable"].as_array().unwrap().len(), 1);
    assert_eq!(one["more_use_variable"], json!(2));
}

#[test]
fn the_lists_of_the_token_mode_change_what_is_a_literal() {
    // The definitions are the ones of the token mode, with the mode off or on.
    let mut config = tokens();
    config["tokens"] = json!({"level": "off", "also": ["width"], "except": ["margin", "gap"]});
    let root = project(PAGES, config);
    let report = suggest(root.path(), &["--min-uses", "2"]);
    let lengths = report["repeated_values"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["value"] == "13px")
        .map(|item| item["count"].as_u64().unwrap())
        .collect::<Vec<_>>();
    // `padding:13px` and `width:13px`; `margin` and `gap` are excepted.
    assert_eq!(lengths, [2]);
}

#[test]
fn a_project_without_such_literals_has_the_output_of_before() {
    // The keys of the scroll candidates do not change, and no key is added.
    let pages: &[&[&str]] = &[
        &["display:flex gap:$space-2", "display:flex gap:$space-2"],
        &["display:flex gap:$space-2", "color:red"],
    ];
    let root = project(pages, tokens());
    let report = suggest(root.path(), &[]);
    let keys = report
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(keys, ["candidates", "found", "next", "shown"], "{report}");
    assert_eq!(report["found"], json!(1));
}
