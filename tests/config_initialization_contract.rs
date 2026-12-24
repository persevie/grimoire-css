//! Configuration errors preserve existing data; absent configs can initialize.
use grimoire_css_lib::config::ConfigFs;
use serde_json::json;
use std::{fs, process::Command};
use tempfile::tempdir;

#[test]
fn malformed_config_is_preserved_by_all_config_commands() {
    let root = tempdir().unwrap();
    let path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = b"{ invalid JSON";
    fs::write(&path, original).unwrap();
    for mode in ["build", "init"] {
        let run = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .arg(mode)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(!run.status.success(), "{mode}");
        assert_eq!(fs::read(&path).unwrap(), original, "{mode}");
    }
}

#[test]
fn dependency_io_failure_does_not_replace_main_config() {
    let root = tempdir().unwrap();
    let path = root.path().join("grimoire/config/grimoire.config.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original =
        serde_json::to_vec(&json!({"projects":[],"variables":{"keep":"value"}})).unwrap();
    fs::write(&path, &original).unwrap();
    fs::write(root.path().join("grimoire/animations"), "not a directory").unwrap();
    for mode in ["build", "init"] {
        let run = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .arg(mode)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(!run.status.success(), "{mode}");
        assert_eq!(fs::read(&path).unwrap(), original, "{mode}");
    }
}

#[test]
fn missing_main_config_can_initialize_defaults() {
    for mode in ["init", "build"] {
        let root = tempdir().unwrap();
        let run = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .arg(mode)
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(run.status.success(), "{mode}: {run:?}");
        let config = ConfigFs::load(root.path()).unwrap();
        assert_eq!(config.projects.len(), 1);
        // The default project writes one file, dist/styles.css.
        assert_eq!(config.projects[0].output_dir_path.as_deref(), Some("dist"));
        assert_eq!(
            config.projects[0].single_output_file_name.as_deref(),
            Some("styles.css")
        );
    }
}
