//! Observable lock ownership and cleanup contracts through the public build.
use grimoire_css_lib::{GrimoireCssError, build};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn configure(root: &Path, output: &str, enabled: bool) {
    fs::write(root.join("grimoire/config/grimoire.config.json"), serde_json::to_vec(&json!({
        "optimize": true, "lock": enabled,
        "projects": [{"projectName":"main", "inputPaths":["src"], "output": format!("dist/{output}")}]
    })).unwrap()).unwrap();
}
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::create_dir(root.path().join("dist")).unwrap();
    fs::write(root.path().join("src/a.txt"), "\"color:red\"").unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    configure(root.path(), "old.html", true);
    root
}
fn lock(root: &Path) -> std::path::PathBuf {
    root.join("grimoire/grimoire.lock.json")
}

#[test]
fn previous_owned_output_is_removed_with_deterministic_noop_lock_and_foreign_files_preserved() {
    let root = fixture();
    build(root.path()).unwrap();
    let before = fs::read(lock(root.path())).unwrap();
    let version = fs::metadata(lock(root.path())).unwrap().modified().unwrap();
    fs::write(root.path().join("dist/foreign.css"), "foreign").unwrap();
    build(root.path()).unwrap();
    assert_eq!(fs::read(lock(root.path())).unwrap(), before);
    assert_eq!(
        fs::metadata(lock(root.path())).unwrap().modified().unwrap(),
        version
    );
    configure(root.path(), "new.css", true);
    build(root.path()).unwrap();
    assert!(!root.path().join("dist/old.html").exists());
    assert_eq!(
        fs::read_to_string(root.path().join("dist/new.css")).unwrap(),
        ".color\\:red{color:red}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("dist/foreign.css")).unwrap(),
        "foreign"
    );
    let manifest: Value = serde_json::from_slice(&fs::read(lock(root.path())).unwrap()).unwrap();
    assert_eq!(manifest["outputs"].as_array().unwrap().len(), 1);
}

#[test]
fn byte_equal_foreign_output_is_never_adopted_and_disabled_lock_never_cleans() {
    let root = fixture();
    fs::write(root.path().join("dist/old.html"), ".color\\:red{color:red}").unwrap();
    build(root.path()).unwrap();
    let manifest: Value = serde_json::from_slice(&fs::read(lock(root.path())).unwrap()).unwrap();
    assert!(manifest["outputs"].as_array().unwrap().is_empty());
    configure(root.path(), "new.css", true);
    build(root.path()).unwrap();
    assert!(root.path().join("dist/old.html").exists());
    let before = fs::read(lock(root.path())).unwrap();
    configure(root.path(), "third.css", false);
    build(root.path()).unwrap();
    assert!(root.path().join("dist/new.css").exists());
    assert_eq!(fs::read(lock(root.path())).unwrap(), before);
}

#[test]
fn modified_foreign_legacy_and_copied_root_locks_fail_before_any_publication() {
    for mode in [
        "content",
        "identity",
        "arbitrary",
        "legacy",
        "root",
        "missing",
    ] {
        let root = fixture();
        build(root.path()).unwrap();
        let owned = root.path().join("dist/old.html");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(lock(root.path())).unwrap()).unwrap();
        match mode {
            "content" => fs::write(&owned, "modified").unwrap(),
            "identity" => {
                fs::remove_file(&owned).unwrap();
                fs::write(&owned, ".color\\:red{color:red}").unwrap();
            }
            "arbitrary" => {
                let foreign = fs::canonicalize(root.path().join("src/a.txt")).unwrap();
                manifest["outputs"][0]["path"] = json!(foreign.as_os_str().as_encoded_bytes());
            }
            "legacy" => manifest = json!({"paths":["src/a.txt"]}),
            "root" => manifest["root"] = json!(b"/foreign".to_vec()),
            "missing" => fs::remove_file(&owned).unwrap(),
            _ => unreachable!(),
        }
        if !matches!(mode, "content" | "identity" | "missing") {
            fs::write(lock(root.path()), serde_json::to_vec(&manifest).unwrap()).unwrap();
        }
        let old_lock = fs::read(lock(root.path())).unwrap();
        let source = fs::read(root.path().join("src/a.txt")).unwrap();
        configure(root.path(), "new.css", true);
        let result = build(root.path());
        if mode == "missing" {
            result.unwrap();
            assert!(root.path().join("dist/new.css").exists());
        } else {
            assert!(
                result.is_err(),
                "{mode}: unexpectedly accepted foreign ownership"
            );
            assert!(!root.path().join("dist/new.css").exists());
            assert_eq!(fs::read(lock(root.path())).unwrap(), old_lock);
        }
        assert_eq!(fs::read(root.path().join("src/a.txt")).unwrap(), source);
    }
}

#[cfg(unix)]
#[test]
fn symlink_lock_and_symlink_former_artifact_never_authorize_deletion() {
    use std::os::unix::fs::symlink;
    for link_lock in [false, true] {
        let root = fixture();
        build(root.path()).unwrap();
        let target = if link_lock {
            lock(root.path())
        } else {
            root.path().join("dist/old.html")
        };
        fs::remove_file(&target).unwrap();
        symlink(root.path().join("src/a.txt"), &target).unwrap();
        configure(root.path(), "new.css", true);
        assert!(matches!(
            build(root.path()),
            Err(GrimoireCssError::OutputConflict { .. } | GrimoireCssError::ArtifactModified { .. })
        ));
        assert_eq!(
            fs::read_to_string(root.path().join("src/a.txt")).unwrap(),
            "\"color:red\""
        );
        assert!(!root.path().join("dist/new.css").exists());
    }
}

#[test]
fn verified_stale_outputs_and_crash_stages_are_excluded_from_broad_discovery() {
    let root = fixture();
    build(root.path()).unwrap();
    fs::create_dir_all(root.path().join("src/.grimoire-stage-123-7/nested")).unwrap();
    fs::write(
        root.path()
            .join("src/.grimoire-stage-123-7/nested/poison.txt"),
        "\"color:blue]\"",
    )
    .unwrap();
    fs::create_dir(root.path().join("src/.grimoire-stage-pid-7")).unwrap();
    fs::write(
        root.path().join("src/.grimoire-stage-pid-7/lookalike.txt"),
        "\"display:grid\"",
    )
    .unwrap();
    let mut config = json!({"optimize": true,"lock":true,"projects":[{"projectName":"main","inputPaths":["**/*"],"output":"dist/new.css"}]});
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    build(root.path()).unwrap();
    assert!(!root.path().join("dist/old.html").exists());
    assert!(
        fs::read_to_string(root.path().join("dist/new.css"))
            .unwrap()
            .contains("display:grid")
    );
    assert!(
        root.path()
            .join("src/.grimoire-stage-123-7/nested/poison.txt")
            .exists(),
        "namespace is exclusion, never cleanup authority"
    );
    config["projects"][0]["inputPaths"] = json!(["src/.grimoire-stage-123-7/nested/poison.txt"]);
    fs::write(config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
}

#[test]
fn oversized_lock_is_rejected_before_outputs() {
    let root = fixture();
    let file = fs::File::create(lock(root.path())).unwrap();
    file.set_len(64 * 1024 * 1024 + 1).unwrap();
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::ResourceLimit {
            resource: "input bytes",
            ..
        })
    ));
    assert!(!root.path().join("dist/old.html").exists());
}

#[test]
fn copied_lock_and_explicit_previous_output_inputs_fail_without_deleting_sources() {
    let first = fixture();
    build(first.path()).unwrap();
    let second = fixture();
    // A copied lock cannot authorize cleanup in another project, even if its root
    // path is edited to match. Its native root/artifact identities remain foreign.
    let mut copied: Value = serde_json::from_slice(&fs::read(lock(first.path())).unwrap()).unwrap();
    copied["root"] = json!(
        fs::canonicalize(second.path())
            .unwrap()
            .as_os_str()
            .as_encoded_bytes()
    );
    fs::write(lock(second.path()), serde_json::to_vec(&copied).unwrap()).unwrap();
    assert!(matches!(
        build(second.path()),
        Err(GrimoireCssError::ArtifactModified { .. })
    ));
    assert!(!second.path().join("dist/old.html").exists());
    assert!(first.path().join("dist/old.html").is_file());
    let config_path = first.path().join("grimoire/config/grimoire.config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    config["projects"][0]["inputPaths"] = json!(["dist/old.html"]);
    config["projects"][0]["output"] = json!("dist/new.css");
    fs::write(config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let old_bytes = fs::read(first.path().join("dist/old.html")).unwrap();
    assert!(matches!(
        build(first.path()),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
    assert_eq!(
        fs::read(first.path().join("dist/old.html")).unwrap(),
        old_bytes
    );
    assert!(!first.path().join("dist/new.css").exists());
}

#[test]
fn critical_html_is_not_stale_cleanup_owned_and_crash_globs_do_not_capture_it() {
    let root = fixture();
    let page = root.path().join("src/page.html");
    fs::write(&page, "<head></head><p class='color:blue'>").unwrap();
    fs::create_dir_all(root.path().join("src/.grimoire-stage-123-8")).unwrap();
    let crash = root.path().join("src/.grimoire-stage-123-8/old.html");
    fs::write(&crash, "\"color:red]\"").unwrap();
    let config_path = root.path().join("grimoire/config/grimoire.config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    config["critical"] = json!([{"fileToInlinePaths":["src/**/*.html"],"styles":["display:grid"]}]);
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    build(root.path()).unwrap();
    let prepared = fs::read(&page).unwrap();
    assert!(String::from_utf8_lossy(&prepared).contains("data-grimoire-critical-css"));
    assert_eq!(fs::read_to_string(&crash).unwrap(), "\"color:red]\"");
    configure(root.path(), "new.css", true);
    build(root.path()).unwrap();
    assert_eq!(fs::read(&page).unwrap(), prepared);
}
