//! Settings reload reuses only admitted snapshots and always validates before commit.
use grimoire_css_lib::{BuildSession, Cancellation, Change, ChangeSet, SessionOptions};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, sync::Mutex};
static SERIAL: Mutex<()> = Mutex::new(());
fn apply(session: &mut BuildSession, changes: Vec<Change>) -> grimoire_css_lib::BuildReport {
    session
        .apply(ChangeSet { changes }, &Cancellation::default())
        .unwrap()
}
fn fixture(lock: bool) -> (tempfile::TempDir, Value) {
    let root = tempfile::tempdir_in(fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    fs::write(root.path().join("a.txt"), "\"width:$wide\"").unwrap();
    let cfg = json!({"optimize": true,"lock":lock,"variables":{"wide":"2px"},"projects":[{"projectName":"main","inputPaths":["a.txt"],"output":"out/main.css"}]});
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&cfg).unwrap(),
    )
    .unwrap();
    (root, cfg)
}
#[test]
fn settings_values_rebuild_and_hidden_source_edit_forces_fresh_retry() {
    let _serial = SERIAL.lock().unwrap();
    for lock in [false, true] {
        let (root, mut cfg) = fixture(lock);
        let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
        let first = session.build(&Cancellation::default()).unwrap();
        cfg["variables"]["wide"] = json!("3px");
        let path = root.path().join("grimoire/config/grimoire.config.json");
        fs::write(&path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let values = apply(&mut session, vec![Change::ConfigChanged(None)]);
        assert_eq!(values.config_generation, first.config_generation + 1);
        assert_eq!(
            fs::read_to_string(root.path().join("out/main.css")).unwrap(),
            ".width\\:\\$wide{width:3px}"
        );
        fs::write(root.path().join("a.txt"), "\"width:4px\"").unwrap();
        cfg["variables"]["wide"] = json!("5px");
        fs::write(path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let hidden = apply(&mut session, vec![Change::ConfigChanged(None)]);
        assert_eq!(
            hidden.counters.capture_attempts, 2,
            "stale admitted source must trigger full fresh retry"
        );
        assert_eq!(
            fs::read_to_string(root.path().join("out/main.css")).unwrap(),
            ".width\\:4px{width:4px}"
        );
        assert!(
            hidden
                .changed_artifacts
                .contains(&PathBuf::from("out/main.css"))
        );
        session.close();
    }
}
#[test]
fn changed_registry_names_recapture_instead_of_using_old_recognition() {
    let _serial = SERIAL.lock().unwrap();
    for lock in [false, true] {
        let (root, mut cfg) = fixture(lock);
        fs::write(root.path().join("a.txt"), "custom").unwrap();
        cfg["scrolls"] = json!([{"name":"custom","spells":["width:2px"]}]);
        let path = root.path().join("grimoire/config/grimoire.config.json");
        fs::write(&path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        let mut session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
        session.build(&Cancellation::default()).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("out/main.css")).unwrap(),
            ".custom{width:2px}"
        );
        cfg["scrolls"] = json!([{"name":"renamed","spells":["width:3px"]}]);
        fs::write(path, serde_json::to_vec(&cfg).unwrap()).unwrap();
        apply(&mut session, vec![Change::ConfigChanged(None)]);
        assert_eq!(
            fs::read_to_string(root.path().join("out/main.css")).unwrap(),
            ""
        );
        session.close();
    }
}
