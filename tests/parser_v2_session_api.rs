//! External library boundary: typed sessions, immutable payloads and shared admission.
use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, SessionCounters,
    SessionDiagnostic, SessionLimits, SessionOptions, SourceText,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

static SESSIONS: Mutex<()> = Mutex::new(());

fn memory_config() -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec!["\"width:2px\"".into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: Some("defaults".into()),
    }
}

#[test]
fn public_memory_session_keeps_payload_versions_and_has_a_clean_noop() {
    let _serial = SESSIONS.lock().unwrap();
    let cancel = Cancellation::default();
    let mut session =
        BuildSession::open_in_memory(memory_config(), SessionOptions::default()).unwrap();
    let first = session.build(&cancel).unwrap();
    let retained: Arc<SourceText> = first.compiled_outputs[0].content.clone();
    assert_eq!(retained.as_str(), ".width\\:2px{width:2px}");
    let noop = session.build(&cancel).unwrap();
    assert_eq!(noop.snapshot_id, first.snapshot_id);
    assert_eq!(noop.counters, SessionCounters::default());
    assert!(Arc::ptr_eq(&retained, &noop.compiled_outputs[0].content));
    let changed = session
        .apply(
            ChangeSet {
                changes: vec![Change::DocumentChanged {
                    uri: "memory:0/0".into(),
                    version: 1,
                    text: "\"width:3px\"".into(),
                }],
            },
            &cancel,
        )
        .unwrap();
    assert!(changed.snapshot_id > first.snapshot_id);
    assert_eq!(
        changed.compiled_outputs[0].content.as_str(),
        ".width\\:3px{width:3px}"
    );
    let stale = session
        .apply(
            ChangeSet {
                changes: vec![Change::DocumentChanged {
                    uri: "memory:0/0".into(),
                    version: 1,
                    text: "\"width:4px\"".into(),
                }],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(stale.snapshot_id, changed.snapshot_id);
    assert_eq!(
        stale.diagnostics,
        vec![SessionDiagnostic::StaleDocuments(1)]
    );
    session.close();
    assert_eq!(retained.as_str(), ".width\\:2px{width:2px}");
}

#[test]
fn public_disk_session_is_readonly_until_build_and_overflow_requires_reconcile() {
    let _serial = SESSIONS.lock().unwrap();
    let root = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    std::fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    std::fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    std::fs::write(root.path().join("a.txt"), "\"width:2px\"").unwrap();
    let config = serde_json::to_vec(&serde_json::json!({
        "optimize": true, "projects": [{"projectName":"main",
        "inputPaths":["a.txt"], "output":"out/main.css"}]
    }))
    .unwrap();
    let path = root.path().join("grimoire/config/grimoire.config.json");
    std::fs::write(&path, &config).unwrap();
    let cancel = Cancellation::default();
    let mut session = BuildSession::open(
        root.path(),
        SessionOptions {
            limits: SessionLimits {
                pending_paths: 1,
                capture_attempts: 2,
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), config);
    assert!(!root.path().join("out").exists());
    let first = session.build(&cancel).unwrap();
    assert_eq!(first.changed_artifacts, vec![PathBuf::from("out/main.css")]);
    let css = root.path().join("out/main.css");
    assert_eq!(
        std::fs::read_to_string(&css).unwrap(),
        ".width\\:2px{width:2px}"
    );
    std::fs::write(root.path().join("a.txt"), "\"width:4px\"").unwrap();
    assert!(matches!(
        session.apply(
            ChangeSet {
                changes: vec![
                    Change::PathChanged("a.txt".into()),
                    Change::PathRemoved("gone.txt".into())
                ]
            },
            &cancel
        ),
        Err(GrimoireCssError::ReconciliationRequired)
    ));
    assert!(matches!(
        session.build(&cancel),
        Err(GrimoireCssError::ReconciliationRequired)
    ));
    assert_eq!(
        std::fs::read_to_string(&css).unwrap(),
        ".width\\:2px{width:2px}"
    );
    let reconciled = session.reconcile(&cancel).unwrap();
    assert!(reconciled.snapshot_id > first.snapshot_id);
    assert_eq!(reconciled.counters.reconciliation_runs, 1);
    assert_eq!(
        std::fs::read_to_string(&css).unwrap(),
        ".width\\:4px{width:4px}"
    );
    session.close();
    assert!(css.exists());
}

#[test]
fn public_root_limit_is_process_wide_and_close_releases_the_slot() {
    let _serial = SESSIONS.lock().unwrap();
    let mut sessions = (0..4)
        .map(|_| BuildSession::open_in_memory(memory_config(), SessionOptions::default()).unwrap())
        .collect::<Vec<_>>();
    assert!(matches!(
        BuildSession::open_in_memory(memory_config(), SessionOptions::default()),
        Err(GrimoireCssError::ServerBusy)
    ));
    sessions.pop().unwrap().close();
    let replacement =
        BuildSession::open_in_memory(memory_config(), SessionOptions::default()).unwrap();
    replacement.close();
}

#[test]
fn public_memory_settings_reuse_recognition_until_scroll_names_change() {
    use grimoire_css_lib::{MemorySettings, config::ScrollDefinition};
    use std::collections::HashMap;
    let _serial = SESSIONS.lock().unwrap();
    let definition = |name: &str, value: &str| {
        Some(HashMap::from([(
            name.to_owned(),
            ScrollDefinition {
                spells: vec![value.to_owned()],
                spells_by_args: None,
                declared_property: false,
            },
        )]))
    };
    let mut config = memory_config();
    config.projects[0].content = vec!["\"width:$wide\"".into(), "custom".into()];
    config.variables = Some(vec![("wide".into(), "2px".into())]);
    config.scrolls = definition("custom", "height:3px");
    let cancel = Cancellation::default();
    let mut session = BuildSession::open_in_memory(config, SessionOptions::default()).unwrap();
    let first = session.build(&cancel).unwrap();
    assert_eq!(
        first.compiled_outputs[0].content.as_str(),
        ".custom{height:3px}.width\\:\\$wide{width:2px}"
    );
    let mut settings = MemorySettings {
        variables: Some(vec![("wide".into(), "4px".into())]),
        scrolls: definition("custom", "height:5px"),
        browserslist_content: Some("defaults".into()),
        ..Default::default()
    };
    let values = session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(Some(settings.clone()))],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        values.counters.extracted_sources,
        Some(0),
        "value/body changes must retain recognized contributions"
    );
    assert_eq!(
        values.compiled_outputs[0].content.as_str(),
        ".custom{height:5px}.width\\:\\$wide{width:4px}"
    );
    assert_eq!(values.config_generation, first.config_generation + 1);
    assert_eq!(
        first.compiled_outputs[0].content.as_str(),
        ".custom{height:3px}.width\\:\\$wide{width:2px}"
    );
    settings.scrolls = definition("renamed", "height:7px");
    let names = session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(Some(settings))],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        names.counters.extracted_sources,
        Some(2),
        "name changes must re-extract existing sources"
    );
    assert_eq!(
        names.compiled_outputs[0].content.as_str(),
        ".width\\:\\$wide{width:4px}"
    );
    session.close();
}
