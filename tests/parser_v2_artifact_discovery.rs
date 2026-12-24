use grimoire_css_lib::{GrimoireCssError, build};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn fixture(patterns: &[&str], bundle: Option<&str>) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for path in ["grimoire/config", "src", "dist"] {
        fs::create_dir_all(root.path().join(path)).unwrap();
    }
    fs::write(root.path().join("src/a.html"), "\"color:red\"").unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    let mut project = json!({"projectName":"main","inputPaths":patterns,"output":"dist/"});
    if let Some(bundle) = bundle {
        project["output"] = json!(format!("dist/{bundle}"));
    }
    write_config(root.path(), json!({"projects":[project],"lock":false}));
    root
}

fn write_config(root: &Path, mut config: Value) {
    config["optimize"] = json!(true);
    fs::write(
        root.join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}

#[test]
fn bundle_artifact_exclusion_uses_declared_path_and_not_extension() {
    let root = fixture(&["**/*.html"], Some("bundle.html"));
    let path = root.path().join("dist/bundle.html");
    fs::write(&path, "<p class='color:red]'>").unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        ".color\\:red{color:red}"
    );
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        ".color\\:red{color:red}"
    );
}

#[test]
fn multiple_output_directory_membership_excludes_prior_generated_payload() {
    let root = fixture(&["src", "dist"], None);
    let path = root.path().join("dist/a.css");
    fs::write(&path, "class='color:red]'").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();
    }
    build(root.path()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        ".color\\:red{color:red}"
    );
    build(root.path()).unwrap();
    assert_eq!(fs::read_dir(root.path().join("dist")).unwrap().count(), 1);
}

#[test]
fn literal_artifact_reference_still_fails_after_an_earlier_glob_hit() {
    for present in [true, false] {
        let root = fixture(&["**/*.html", "dist/bundle.html"], Some("bundle.html"));
        let output = root.path().join("dist/bundle.html");
        if present {
            fs::write(&output, "preserve").unwrap();
        }
        assert!(matches!(
            build(root.path()),
            Err(GrimoireCssError::OutputConflict { .. })
        ));
        assert_eq!(
            fs::read_to_string(&output).ok(),
            present.then(|| "preserve".into())
        );
    }
    let root = fixture(&["dist/required.css"], None);
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
    let root = fixture(&["src/missing.html"], Some("bundle.css"));
    assert!(
        matches!(build(root.path()), Err(GrimoireCssError::Io(error)) if error.kind()==std::io::ErrorKind::NotFound)
    );
    assert!(!root.path().join("dist/bundle.css").exists());
}

#[test]
fn lock_and_shared_artifacts_do_not_become_inputs_of_a_broad_glob() {
    let root = fixture(&["**/*"], Some("bundle.css"));
    let mut config: Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    config["shared"] = json!([{"output":"dist/shared.css","styles":["color:blue"]}]);
    write_config(root.path(), config);
    fs::write(root.path().join("dist/shared.css"), "class='color:red]'").unwrap();
    fs::write(
        root.path().join("grimoire/grimoire.lock.json"),
        "class='color:blue]'",
    )
    .unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("grimoire/grimoire.lock.json")).unwrap(),
        "class='color:blue]'"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("dist/shared.css")).unwrap(),
        ".color\\:blue{color:#00f}"
    );
}

#[cfg(unix)]
#[test]
fn artifact_aliases_and_disabled_lock_symlinks_preserve_source_authority() {
    use std::os::unix::fs::symlink;
    let root = fixture(&["src", "alias.html"], Some("bundle.html"));
    fs::write(root.path().join("dist/bundle.html"), "preserve").unwrap();
    symlink("dist/bundle.html", root.path().join("alias.html")).unwrap();
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
    assert_eq!(
        fs::read_to_string(root.path().join("dist/bundle.html")).unwrap(),
        "preserve"
    );

    let root = fixture(&["**/*"], Some("bundle.css"));
    symlink(
        "../src/a.html",
        root.path().join("grimoire/grimoire.lock.json"),
    )
    .unwrap();
    build(root.path()).unwrap();
    assert_eq!(
        fs::read_to_string(root.path().join("dist/bundle.css")).unwrap(),
        ".color\\:red{color:red}"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("src/a.html")).unwrap(),
        "\"color:red\""
    );
}

#[test]
fn explicit_raw_dependency_on_a_declared_artifact_fails_before_writes() {
    let root = fixture(&["src"], Some("bundle.css"));
    let mut config: Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    config["shared"] = json!([{"output":"dist/shared.css","styles":["dist/bundle.css"]}]);
    write_config(root.path(), config);
    assert!(matches!(
        build(root.path()),
        Err(GrimoireCssError::OutputConflict { .. })
    ));
    assert!(!root.path().join("dist/bundle.css").exists());
    assert!(!root.path().join("dist/shared.css").exists());
}

#[test]
fn known_shared_spells_are_not_treated_as_prospective_filenames() {
    let root = fixture(&["src"], Some("bundle.css"));
    let mut config: Value = serde_json::from_slice(
        &fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    let value = "x".repeat(4096);
    config["shared"] =
        json!([{"output":"dist/shared.css","styles":[format!("--message:{value}")]}]);
    write_config(root.path(), config);
    build(root.path()).unwrap();
    let css = fs::read_to_string(root.path().join("dist/shared.css")).unwrap();
    assert!(css.contains(&format!("{{--message:{value}}}")));
}
