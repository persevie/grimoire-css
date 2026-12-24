#![cfg(feature = "analyzer")]

use serde_json::Value;
use serde_json::json;
use std::{fs, process::Command};
use tempfile::tempdir;

fn write_fixture_repo() -> tempfile::TempDir {
    let dir = tempdir().expect("tempdir");

    fs::create_dir_all(dir.path().join("src")).expect("create src/");
    let input_file = dir.path().join("src/index.html");
    fs::write(&input_file, r#"<div class="display:flex"></div>"#).expect("write index.html");

    fs::create_dir_all(dir.path().join("grimoire/config")).expect("create grimoire/config/");
    let cfg = json!({
        "projects": [
            {
                "projectName": "main",
                "inputPaths": [input_file.to_string_lossy()], "output": "dist/styles.css"
            }
        ]
    });
    fs::write(
        dir.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_string_pretty(&cfg).expect("serialize config"),
    )
    .expect("write config");

    dir
}

fn run_verb(root: &std::path::Path, verb: &str, args: &[&str]) -> Value {
    let exe = env!("CARGO_BIN_EXE_grimoire_css");
    let mut cmd = Command::new(exe);

    cmd.arg(verb)
        .arg("--root")
        .arg(root)
        .arg("--json")
        .args(args);

    let out = cmd.output().expect("run inspection command");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    serde_json::from_slice(&out.stdout).expect("stdout json")
}

#[test]
fn refs_finds_spells() {
    let dir = write_fixture_repo();

    let v = run_verb(dir.path(), "refs", &["display:flex"]);
    assert_eq!(v["query"], "display:flex");

    let results = v["results"].as_array().expect("results array");
    assert!(!results.is_empty());

    assert_eq!(results[0]["kind"], "spell");
    assert_eq!(results[0]["name"], "display:flex");

    let refs = results[0]["refs"].as_array().expect("refs array");
    assert_eq!(refs.len(), 1);
}

#[test]
fn stats_token_supports_spells() {
    let dir = write_fixture_repo();

    let v = run_verb(dir.path(), "stats", &["--token", "display:flex"]);
    assert_eq!(v["token"]["kind"], "spell");
    assert_eq!(v["token"]["name"], "display:flex");
    assert_eq!(v["token"]["count"], 1);
}

#[test]
fn flat_verbs_replace_fi() {
    let dir = write_fixture_repo();
    assert!(run_verb(dir.path(), "lint", &[]).is_object());
    assert!(run_verb(dir.path(), "index", &[]).is_object());
    assert!(run_verb(dir.path(), "config", &[]).is_object());
    assert!(run_verb(dir.path(), "suggest-scrolls", &[]).is_object());
    assert_eq!(
        run_verb(dir.path(), "list", &["scrolls"]),
        json!({"scrolls": []})
    );
    let explained = run_verb(dir.path(), "explain", &["display:flex", "md__gap:8px"]);
    let explained = explained.as_array().expect("one result per spell");
    assert_eq!(explained.len(), 2);
    assert_eq!(explained[1]["class_token"], "md__gap:8px");

    // The old namespace is gone: `fi` is an unknown mode.
    let out = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(dir.path())
        .args(["fi", "explain", "display:flex"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn explain_prints_css_text_by_default() {
    let dir = write_fixture_repo();
    let out = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
        .current_dir(dir.path())
        .args(["explain", "display:flex", "{:hover}color:red"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("/* display:flex */\n"), "{text}");
    assert!(text.contains("display:flex;"), "{text}");
    assert!(text.contains("/* {:hover}color:red */\n"), "{text}");
    assert!(text.contains(":hover"), "{text}");
}

#[test]
fn suggest_scrolls_prints_each_candidate_once_with_its_places() {
    // Repeating every spell at every location makes large responses grow unnecessarily.
    let dir = tempdir().expect("tempdir");
    for page in ["a.html", "b.html", "c.html"] {
        fs::write(
            dir.path().join(page),
            "<a class=\"color:red padding:4px font-size:15px\"></a>\n<p class=\"color:red padding:4px margin:0\"></p>\n",
        )
        .expect("write page");
    }
    fs::create_dir_all(dir.path().join("grimoire/config")).expect("create grimoire/config/");
    fs::write(
        dir.path().join("grimoire/config/grimoire.config.json"),
        r#"{"projects": [{"inputPaths": ["*.html"], "output": "dist/styles.css"}]}"#,
    )
    .expect("write config");

    let v = run_verb(dir.path(), "suggest-scrolls", &[]);
    let candidates = v["candidates"].as_array().expect("candidates");
    assert_eq!(v["shown"], candidates.len());
    assert!(v["found"].as_u64().unwrap() >= candidates.len() as u64);
    let link = candidates
        .iter()
        .find(|c| c["spells"] == json!(["color:red", "font-size:15px", "padding:4px"]))
        .expect("the spells of <a> repeat on three pages");
    assert_eq!(link["count"], 3);
    assert_eq!(
        link["places"],
        json!(["a.html:1:11", "b.html:1:11", "c.html:1:11"])
    );
    let shared = candidates
        .iter()
        .find(|c| c["spells"] == json!(["color:red", "padding:4px"]))
        .expect("color and padding repeat on six elements");
    assert_eq!(shared["count"], 6);
    // The first three places and the number of the others.
    assert_eq!(shared["places"].as_array().unwrap().len(), 3);
    assert_eq!(shared["more_places"], 3);
    for candidate in candidates {
        let keys: Vec<_> = candidate.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["count", "more_places", "places", "spells"]);
    }
    assert!(
        v["next"]
            .as_str()
            .unwrap()
            .contains("top-level \"scrolls\"")
    );

    let one = run_verb(dir.path(), "suggest-scrolls", &["--top", "1"]);
    assert_eq!(one["shown"], 1);
    assert_eq!(one["candidates"].as_array().unwrap().len(), 1);
}
