//! Read-only public slot introspection for a host's named-source ledger.
use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, MemorySettings,
    SessionCounters, SessionOptions,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};

fn memory() -> BuildSession {
    BuildSession::open_in_memory(
        ConfigInMemory {
            css_tokens: Default::default(),
            tokens: Default::default(),
            names: Default::default(),
            projects: vec![ConfigInMemoryEntry {
                name: "preview".into(),
                content: vec!["\"width:2px\"".into()],
            }],
            variables: None,
            scrolls: None,
            custom_animations: Default::default(),
            browserslist_content: None,
        },
        SessionOptions::default(),
    )
    .unwrap()
}

fn edit(slot: usize, version: u64, text: String) -> Change {
    Change::DocumentChanged {
        uri: format!("memory:0/{slot}"),
        version,
        text,
    }
}

#[test]
fn slot_query_preserves_noop_tombstone_and_dirty_settings() {
    let mut session = memory();
    let cancel = Cancellation::default();
    assert_eq!(session.memory_document_slots(0).unwrap(), 1);
    assert!(matches!(
        session.memory_document_slots(1),
        Err(GrimoireCssError::InvalidSessionOperation(_))
    ));
    let first = session.build(&cancel).unwrap();
    for _ in 0..3 {
        assert_eq!(session.memory_document_slots(0).unwrap(), 1);
    }
    let noop = session.build(&cancel).unwrap();
    assert_eq!(noop.snapshot_id, first.snapshot_id);
    assert_eq!(noop.config_generation, first.config_generation);
    assert_eq!(noop.request_generation, first.request_generation);
    assert_eq!(noop.counters, SessionCounters::default());
    session
        .apply(
            ChangeSet {
                changes: vec![Change::DocumentClosed {
                    uri: "memory:0/0".into(),
                }],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(session.memory_document_slots(0).unwrap(), 1);
    assert!(
        session
            .apply(
                ChangeSet {
                    changes: vec![Change::ConfigChanged(Some(MemorySettings {
                        browserslist_content: Some("this-browser-does-not-exist".into()),
                        ..Default::default()
                    }))],
                },
                &cancel,
            )
            .is_err()
    );
    assert_eq!(session.memory_document_slots(0).unwrap(), 1);
    assert!(matches!(
        session.build(&cancel),
        Err(GrimoireCssError::InvalidSessionOperation(_))
    ));
    assert_eq!(
        first.compiled_outputs[0].content.as_str(),
        ".width\\:2px{width:2px}"
    );
}

#[test]
fn failed_append_and_cancellation_reveal_actual_slots_without_clearing_dirty_input() {
    let mut session = memory();
    let cancel = Cancellation::default();
    let first = session.build(&cancel).unwrap();
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(matches!(
        session.apply(
            ChangeSet {
                changes: vec![edit(1, 0, "\"height:3px\"".into())]
            },
            &cancelled
        ),
        Err(GrimoireCssError::Cancelled)
    ));
    assert_eq!(session.memory_document_slots(0).unwrap(), 1);
    // Actual public apply admits this prefix before it rejects the next project.
    assert!(matches!(
        session.apply(
            ChangeSet {
                changes: vec![
                    edit(1, 0, "\"height:3px\"".into()),
                    Change::DocumentChanged {
                        uri: "memory:1/0".into(),
                        version: 0,
                        text: "\"width:99px\"".into()
                    }
                ]
            },
            &cancel
        ),
        Err(GrimoireCssError::InvalidSessionOperation(_))
    ));
    assert_eq!(session.memory_document_slots(0).unwrap(), 2);
    assert!(matches!(
        session.build(&cancelled),
        Err(GrimoireCssError::Cancelled)
    ));
    assert_eq!(session.memory_document_slots(0).unwrap(), 2);
    assert_eq!(
        first.compiled_outputs[0].content.as_str(),
        ".width\\:2px{width:2px}"
    );
    let recovered = session.build(&cancel).unwrap();
    assert_eq!(
        recovered.compiled_outputs[0].content.as_str(),
        ".height\\:3px{height:3px}.width\\:2px{width:2px}"
    );
    // A capture error happens after the slot exists, before any candidate commit.
    assert!(matches!(
        session.apply(
            ChangeSet {
                changes: vec![edit(2, 0, "x".repeat(64 * 1024 * 1024 + 1))]
            },
            &cancel
        ),
        Err(GrimoireCssError::ResourceLimit {
            resource: "source bytes",
            ..
        })
    ));
    assert_eq!(session.memory_document_slots(0).unwrap(), 3);
    assert!(matches!(
        session.build(&cancel),
        Err(GrimoireCssError::SourceChanged { .. })
    ));
    let repaired = session
        .apply(
            ChangeSet {
                changes: vec![
                    edit(2, 1, "\"color:red\"".into()),
                    edit(3, 0, "\"display:block\"".into()),
                ],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(session.memory_document_slots(0).unwrap(), 4);
    assert_eq!(
        repaired.compiled_outputs[0].content.as_str(),
        ".color\\:red{color:red}.display\\:block{display:block}.height\\:3px{height:3px}.width\\:2px{width:2px}"
    );
}

#[test]
fn disk_slot_query_rejects_without_publishing() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("grimoire/config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("grimoire.config.json"), serde_json::to_vec(&serde_json::json!({
        "optimize": true,
        "projects": [{ "projectName": "preview", "inputPaths": ["a.txt"], "output":"out/preview.css" }]
    })).unwrap()).unwrap();
    std::fs::write(root.path().join("a.txt"), "\"width:2px\"").unwrap();
    std::fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    let session = BuildSession::open(root.path(), SessionOptions::default()).unwrap();
    assert!(matches!(
        session.memory_document_slots(0),
        Err(GrimoireCssError::InvalidSessionOperation(_))
    ));
    assert!(!root.path().join("out").exists());
}
