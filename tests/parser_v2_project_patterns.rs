//! Preserve discovery intent and resolve it at public consumer boundaries.
use grimoire_css_lib::{build, config::ConfigFs};
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

fn fixture(patterns: &[&str], multiple: bool) -> TempDir {
    let root = tempdir().unwrap();
    prepare(root.path(), patterns, multiple);
    root
}

fn prepare(root: &Path, patterns: &[&str], multiple: bool) {
    fs::create_dir_all(root.join("grimoire/config")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(".browserslistrc"), "defaults").unwrap();
    let mut project = json!({"projectName":"main", "inputPaths":patterns,"output":"dist/"});
    if !multiple {
        project["output"] = json!("dist/main.css");
    }
    fs::write(
        root.join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&json!({"optimize": true,"projects":[project]})).unwrap(),
    )
    .unwrap();
}

#[test]
fn saved_loaded_model_retains_patterns_and_new_membership() {
    let root = fixture(&["src/b*.txt", "src/*.txt"], false);
    fs::write(root.path().join("src/a.txt"), "\"color:red\"").unwrap();
    let config = ConfigFs::load(root.path()).unwrap();
    assert_eq!(config.projects[0].input_paths, ["src/b*.txt", "src/*.txt"]);
    config.save(root.path()).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved["projects"][0]["inputPaths"],
        json!(["src/b*.txt", "src/*.txt"])
    );
    fs::write(root.path().join("src/b.txt"), "\"color:blue\"").unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        r".color\:blue{color:#00f}.color\:red{color:red}"
    );
    fs::remove_file(root.path().join("src/b.txt")).unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        r".color\:red{color:red}"
    );
}

#[test]
fn root_is_literal_and_matched_filenames_are_not_reinterpreted() {
    let parent = tempdir().unwrap();
    let root = parent.path().join("project[1]");
    prepare(&root, &["src/*.txt"], true);
    fs::write(root.join("src/[name].txt"), "\"color:red\"").unwrap();
    fs::write(root.join("src/other.txt"), "\"color:blue\"").unwrap();
    build(&root).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("dist/[name].css")).unwrap(),
        r".color\:red{color:red}"
    );
    assert_eq!(
        fs::read_to_string(root.join("dist/other.css")).unwrap(),
        r".color\:blue{color:#00f}"
    );
}

#[test]
fn configured_glob_keeps_its_meaning_even_if_same_spelling_file_exists() {
    let root = fixture(&["src/[ab].txt"], false);
    fs::write(root.path().join("src/[ab].txt"), "\"color:green\"").unwrap();
    fs::write(root.path().join("src/a.txt"), "\"color:red\"").unwrap();
    fs::write(root.path().join("src/b.txt"), "\"color:blue\"").unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        r".color\:blue{color:#00f}.color\:red{color:red}"
    );
}

#[test]
fn missing_literal_and_invalid_glob_fail_without_replacing_existing_output() {
    for pattern in ["src/missing.txt", "src/[broken"] {
        let root = fixture(&[pattern], false);
        fs::create_dir_all(root.path().join("dist")).unwrap();
        fs::write(root.path().join("dist/main.css"), "previous").unwrap();
        let error = build(root.path()).unwrap_err();
        assert!(error.to_string().contains(pattern), "{error}");
        let cli = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .arg("build")
            .output()
            .unwrap();
        assert!(!cli.status.success());
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&cli.stdout),
            String::from_utf8_lossy(&cli.stderr)
        );
        assert!(diagnostic.contains(pattern), "{diagnostic}");
        assert_eq!(
            fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
            "previous"
        );
    }
    let root = fixture(&["src/missing*.txt"], false);
    build(root.path()).unwrap();
    assert_eq!(fs::read(root.path().join("dist/main.css")).unwrap(), b"");
}

#[test]
#[cfg(unix)]
fn glob_traversal_permission_error_remains_an_error() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture(&["src/**/*.txt"], false);
    let denied = root.path().join("src/denied");
    fs::create_dir(&denied).unwrap();
    fs::write(denied.join("input.txt"), "\"color:red\"").unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("dist/main.css"), "previous").unwrap();
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let restore = Restore(denied.clone());
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    let permission_denied = fs::read_dir(&denied).unwrap_err().kind();
    let result = build(root.path());
    drop(restore);
    assert_eq!(permission_denied, std::io::ErrorKind::PermissionDenied);
    let error = result.unwrap_err();
    assert!(error.to_string().contains("denied"), "{error}");
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        "previous"
    );
}

#[cfg(feature = "analyzer")]
#[test]
fn analyzer_and_summary_resolve_configured_patterns() {
    use grimoire_css_lib::analyzer::Analyzer;
    let root = fixture(&["src/*.txt"], false);
    fs::write(root.path().join("src/[name].txt"), "\"color:red\"").unwrap();
    fs::write(root.path().join("src/b.txt"), "\"color:blue\"").unwrap();
    let summary = Analyzer::config_summary(root.path()).unwrap();
    assert_eq!(
        summary.projects[0].input_paths,
        ["src/[name].txt", "src/b.txt"]
    );
    let index = Analyzer::index(root.path(), 0).unwrap();
    assert_eq!(index.files_scanned, 2);
    assert_eq!(index.token_occurrences, 2);
    assert!(index.errors.is_empty());
}
