//! Preserve critical discovery intent and fail before artifact writes.
use grimoire_css_lib::{build, config::ConfigFs};
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn prepare(root: &Path, patterns: &[&str]) {
    fs::create_dir_all(root.join("grimoire/config")).unwrap();
    fs::create_dir_all(root.join("html")).unwrap();
    fs::write(root.join(".browserslistrc"), "defaults").unwrap();
    fs::write(root.join("input.txt"), "\"color:blue\"").unwrap();
    fs::write(
        root.join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&json!({
            "optimize": true,
            "projects":[{"projectName":"main","inputPaths":["input.txt"],"output":"dist/main.css"}],
            "shared":[{"output":"dist/shared.css","styles":["display:grid"]}],
            "critical":[{"fileToInlinePaths":patterns,"styles":["color:red"]}]
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn critical_raw_model_and_round_trip_keep_unmatched_patterns() {
    let root = tempdir().unwrap();
    prepare(root.path(), &["html/b*.html", "html/*.html"]);
    fs::write(root.path().join("html/a.html"), "<head></head>").unwrap();
    let config = ConfigFs::load(root.path()).unwrap();
    assert_eq!(
        config.critical.as_ref().unwrap()[0].file_to_inline_paths,
        ["html/b*.html", "html/*.html"]
    );
    config.save(root.path()).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved["critical"][0]["fileToInlinePaths"],
        json!(["html/b*.html", "html/*.html"])
    );
    fs::write(root.path().join("html/b.html"), "<head></head>").unwrap();
    build(root.path()).unwrap();
    for path in ["html/a.html", "html/b.html"] {
        assert_eq!(
            fs::read_to_string(root.path().join(path)).unwrap(),
            r#"<head><style data-grimoire-critical-css>.color\:red{color:red}</style></head>"#
        );
    }
}

#[test]
fn critical_matching_keeps_root_and_matched_names_literal() {
    let parent = tempdir().unwrap();
    let root = parent.path().join("project[1]");
    prepare(&root, &["html/*.html"]);
    fs::write(
        root.join("html/page[1].html"),
        "<head><style data-grimoire-critical-css>old</style></head>",
    )
    .unwrap();
    build(&root).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("html/page[1].html")).unwrap(),
        r#"<head><style data-grimoire-critical-css>.color\:red{color:red}</style></head>"#
    );
}

#[test]
fn critical_discovery_errors_precede_project_shared_and_html_writes() {
    for pattern in ["html/missing.html", "html/[broken", "html"] {
        let root = tempdir().unwrap();
        prepare(root.path(), &[pattern]);
        fs::create_dir(root.path().join("dist")).unwrap();
        fs::write(root.path().join("dist/main.css"), "project-before").unwrap();
        fs::write(root.path().join("dist/shared.css"), "shared-before").unwrap();
        fs::write(root.path().join("html/existing.html"), "html-before").unwrap();
        let error = build(root.path()).unwrap_err();
        assert!(error.to_string().contains(pattern), "{error}");
        let cli = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .current_dir(root.path())
            .arg("build")
            .output()
            .unwrap();
        assert!(!cli.status.success());
        assert_eq!(
            fs::read(root.path().join("dist/main.css")).unwrap(),
            b"project-before"
        );
        assert_eq!(
            fs::read(root.path().join("dist/shared.css")).unwrap(),
            b"shared-before"
        );
        assert_eq!(
            fs::read(root.path().join("html/existing.html")).unwrap(),
            b"html-before"
        );
    }
}

#[test]
fn relative_library_root_is_not_joined_twice_for_critical_targets() {
    let cwd = std::env::current_dir().unwrap();
    let root = tempfile::Builder::new()
        .prefix("critical-relative-")
        .tempdir_in(&cwd)
        .unwrap();
    prepare(root.path(), &["html/*.html"]);
    fs::write(root.path().join("html/a.html"), "<head></head>").unwrap();
    build(root.path().strip_prefix(&cwd).unwrap()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("html/a.html")).unwrap(),
        r#"<head><style data-grimoire-critical-css>.color\:red{color:red}</style></head>"#
    );
}

#[test]
#[cfg(unix)]
fn critical_traversal_permission_failure_precedes_artifact_writes() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempdir().unwrap();
    prepare(root.path(), &["html/**/*.html"]);
    let denied = root.path().join("html/denied");
    fs::create_dir(&denied).unwrap();
    fs::write(denied.join("input.html"), "html-before").unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("dist/main.css"), "project-before").unwrap();
    fs::write(root.path().join("dist/shared.css"), "shared-before").unwrap();
    struct Restore(std::path::PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let restore = Restore(denied.clone());
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    let permission = fs::read_dir(&denied).unwrap_err().kind();
    let result = build(root.path());
    drop(restore);
    assert_eq!(permission, std::io::ErrorKind::PermissionDenied);
    assert!(result.unwrap_err().to_string().contains("denied"));
    assert_eq!(
        fs::read(root.path().join("dist/main.css")).unwrap(),
        b"project-before"
    );
    assert_eq!(
        fs::read(root.path().join("dist/shared.css")).unwrap(),
        b"shared-before"
    );
    assert_eq!(fs::read(denied.join("input.html")).unwrap(), b"html-before");
}

#[test]
fn empty_critical_glob_is_valid_and_keeps_other_outputs() {
    let root = tempdir().unwrap();
    prepare(root.path(), &["html/none*.html"]);
    fs::write(root.path().join("html/a.html"), "<head></head>").unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/main.css")).unwrap(),
        r".color\:blue{color:#00f}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
        r".display\:grid{display:grid}"
    );
    assert_eq!(
        fs::read(root.path().join("html/a.html")).unwrap(),
        b"<head></head>"
    );
}
