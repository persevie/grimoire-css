//! A host must observe failed settings until it explicitly repairs them.
use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, GrimoireCssError, MemorySettings,
    SessionOptions, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};

#[test]
fn invalid_settings_do_not_become_a_clean_noop_and_can_be_repaired() {
    let config = ConfigInMemory {
        names: Default::default(),
        tokens: Default::default(),
        css_tokens: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "preview".into(),
            content: vec!["\"width:2px\"".into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: None,
    };
    let mut session =
        BuildSession::open_in_memory(config.clone(), SessionOptions::default()).unwrap();
    let cancel = Cancellation::default();
    let accepted = session.build(&cancel).unwrap();
    let old = accepted.compiled_outputs[0].content.clone();
    let result = session.apply(
        ChangeSet {
            changes: vec![Change::ConfigChanged(Some(MemorySettings {
                browserslist_content: Some("this-browser-does-not-exist".into()),
                ..Default::default()
            }))],
        },
        &cancel,
    );
    assert!(matches!(result, Err(GrimoireCssError::InvalidInput(_))));
    assert!(matches!(
        session.build(&cancel),
        Err(GrimoireCssError::InvalidSessionOperation(_))
    ));
    assert_eq!(old.as_str(), ".width\\:2px{width:2px}");
    let repaired = session
        .apply(
            ChangeSet {
                changes: vec![Change::ConfigChanged(Some(MemorySettings::default()))],
            },
            &cancel,
        )
        .unwrap();
    assert_eq!(
        repaired.compiled_outputs[0].content.as_str(),
        ".width\\:2px{width:2px}"
    );
    assert_eq!(
        build_in_memory(&config).unwrap()[0].content,
        ".width\\:2px{width:2px}"
    );
    assert!(repaired.config_generation > accepted.config_generation);
    session.close();
    assert_eq!(old.as_str(), ".width\\:2px{width:2px}");
}
