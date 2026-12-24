use grimoire_css_lib::{GrimoireCssError, build};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn project(inputs: &[&str], directory: &str, single: Option<&str>) -> Value {
    let output = format!("{directory}/{}", single.unwrap_or_default());
    json!({"projectName":"test", "inputPaths":inputs, "output":output})
}

fn fixture(config: Value) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("input.html"), "<p class='color:red'>").unwrap();
    fs::write(root.path().join("other.html"), "<p class='color:blue'>").unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    let mut config = config;
    config["optimize"] = json!(true);
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    root
}

fn rejects_without_writes(root: &Path, output: &str) {
    let config = fs::read(root.join("grimoire/config/grimoire.config.json")).unwrap();
    let input = fs::read(root.join("input.html")).unwrap();
    let path = root.join(output);
    let sentinel = fs::read(&path).ok();
    assert!(matches!(
        build(root),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
    assert_eq!(fs::read(&path).ok(), sentinel);
    assert_eq!(fs::read(root.join("input.html")).unwrap(), input);
    assert_eq!(
        fs::read(root.join("grimoire/config/grimoire.config.json")).unwrap(),
        config
    );
    assert!(!root.join("grimoire/grimoire.lock.json").exists());
}

#[test]
fn different_project_and_shared_owners_conflict_even_with_identical_css() {
    let first = project(&["input.html"], "dist", Some("same.css"));
    for config in [
        json!({"projects":[first.clone(), first.clone()],"lock":true}),
        json!({"projects":[first.clone()],"shared":[{"output":"dist/same.css","styles":["color:red"]}],"lock":true}),
    ] {
        let root = fixture(config);
        fs::write(root.path().join("dist/same.css"), "preserve").unwrap();
        rejects_without_writes(root.path(), "dist/same.css");
    }
}

#[test]
fn duplicate_basename_outputs_conflict_but_repeated_same_source_deduplicates() {
    let root = fixture(json!({"projects":[project(&["a/file.html","b/file.html"], "dist", None)]}));
    for name in ["a", "b"] {
        fs::create_dir(root.path().join(name)).unwrap();
        fs::write(root.path().join(name).join("file.html"), "\"color:red\"").unwrap();
    }
    rejects_without_writes(root.path(), "dist/file.css");
    let root = fixture(json!({"projects":[project(&["input.html","input.html"], "dist", None)]}));
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/input.css")).unwrap(),
        ".color\\:red{color:red}"
    );
}

#[test]
fn ordinary_output_cannot_overwrite_read_dependency_or_critical_owner() {
    let root = fixture(json!({"projects":[project(&["input.html"], ".", Some("input.html"))]}));
    rejects_without_writes(root.path(), "input.html");
    let root = fixture(
        json!({"projects":[project(&["input.html"], "dist", Some("first.css"))],
        "critical":[{"fileToInlinePaths":["other.html"],"styles":["color:red"]},
                    {"fileToInlinePaths":["other.html"],"styles":["color:red"]}]}),
    );
    fs::write(root.path().join("dist/first.css"), "preserve").unwrap();
    rejects_without_writes(root.path(), "dist/first.css");
}

#[test]
fn generation_failure_retains_original_text_before_streaming_release() {
    let root = fixture(json!({"projects":[project(&["input.html"], "dist", Some("same.css"))]}));
    let original = "🧙 <p class='width:mrs(invalid)'>";
    fs::write(root.path().join("input.html"), original).unwrap();
    let error = build(root.path()).unwrap_err();
    let source = error
        .source()
        .expect("generation error has its original source");
    assert_eq!(source.content().unwrap().as_str(), original);
    fs::write(root.path().join("input.html"), "replacement-secret").unwrap();
    assert_eq!(source.content().unwrap().as_str(), original);
    assert!(!root.path().join("dist/same.css").exists());
}

#[cfg(unix)]
#[test]
fn real_symlink_parent_alias_and_hardlink_targets_are_checked_before_writes() {
    use std::os::unix::fs::symlink;
    let root = fixture(
        json!({"projects":[project(&["input.html"], "dist", Some("same.css")),
        project(&["other.html"], "alias", Some("same.css"))]}),
    );
    symlink("dist", root.path().join("alias")).unwrap();
    rejects_without_writes(root.path(), "dist/same.css");
    for kind in ["symlink", "hardlink"] {
        let root =
            fixture(json!({"projects":[project(&["input.html"], "dist", Some("same.css"))]}));
        let output = root.path().join("dist/same.css");
        if kind == "symlink" {
            symlink("../input.html", &output).unwrap();
        } else {
            fs::hard_link(root.path().join("input.html"), &output).unwrap();
        }
        rejects_without_writes(root.path(), "dist/same.css");
    }
}
