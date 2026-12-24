//! Public None/query policy at creation and after replacing memory settings.
use grimoire_css_lib::{
    BuildSession, Cancellation, Change, ChangeSet, MemorySettings, SessionOptions, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};

const UNPREFIXED: &str = ".user-select\\:none{user-select:none}";
const PREFIXED: &str = ".user-select\\:none{-webkit-user-select:none;user-select:none}";

fn cases() -> [(Option<&'static str>, &'static str); 5] {
    [
        (None, UNPREFIXED),
        (Some(""), UNPREFIXED),
        (Some("defaults"), PREFIXED),
        (Some("chrome 120"), UNPREFIXED),
        (Some("safari 15"), PREFIXED),
    ]
}

fn config(targets: Option<&str>) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec!["\"user-select:none\"".into()],
        }],
        variables: None,
        scrolls: None,
        custom_animations: Default::default(),
        browserslist_content: targets.map(str::to_owned),
    }
}

#[test]
fn public_memory_creation_uses_the_same_explicit_targets_as_one_shot() {
    for (targets, expected) in cases() {
        let config = config(targets);
        let fresh = build_in_memory(&config).unwrap();
        assert_eq!(fresh[0].content, expected, "one-shot {targets:?}");
        let mut session = BuildSession::open_in_memory(config, SessionOptions::default()).unwrap();
        let report = session.build(&Cancellation::default()).unwrap();
        assert_eq!(
            report.compiled_outputs[0].content.as_str(),
            expected,
            "session creation {targets:?}"
        );
        session.close();
    }
}

#[test]
fn memory_builds_skip_bad_ambient_rules_and_report_the_warning() {
    let mut config = config(None);
    config.projects[0].content =
        vec![r#"const example = "{:not()}color:red"; const kept = "gap:8px";"#.into()];
    let expected = r".gap\:8px{gap:8px}";
    assert_eq!(build_in_memory(&config).unwrap()[0].content, expected);
    assert!(
        grimoire_css_lib::get_logged_messages()
            .iter()
            .any(|message| {
                message.contains("warning: main: '{:not()}color:red' is outside a class attribute")
            })
    );
    let mut session = BuildSession::open_in_memory(config, SessionOptions::default()).unwrap();
    let report = session.build(&Cancellation::default()).unwrap();
    assert_eq!(report.compiled_outputs[0].content.as_str(), expected);
    assert!(report.diagnostics.iter().any(|diagnostic| matches!(
        diagnostic, grimoire_css_lib::SessionDiagnostic::Message(message)
            if message.contains("warning: memory:0/0: '{:not()}color:red' is outside a class attribute")
    )));
}

#[test]
fn public_memory_settings_replacement_preserves_none_and_explicit_queries() {
    let mut session =
        BuildSession::open_in_memory(config(Some("defaults")), SessionOptions::default()).unwrap();
    let initial = session.build(&Cancellation::default()).unwrap();
    assert_eq!(initial.compiled_outputs[0].content.as_str(), PREFIXED);
    let retained = initial.compiled_outputs[0].content.clone();
    let mut generation = initial.config_generation;
    for (targets, expected) in cases() {
        let report = session
            .apply(
                ChangeSet {
                    changes: vec![Change::ConfigChanged(Some(MemorySettings {
                        browserslist_content: targets.map(str::to_owned),
                        ..Default::default()
                    }))],
                },
                &Cancellation::default(),
            )
            .unwrap();
        assert_eq!(
            report.compiled_outputs[0].content.as_str(),
            expected,
            "settings replacement {targets:?}"
        );
        assert_eq!(
            build_in_memory(&config(targets)).unwrap()[0].content,
            expected
        );
        assert!(report.config_generation > generation);
        generation = report.config_generation;
        assert_eq!(report.counters.extracted_sources, Some(0));
    }
    session.close();
    assert_eq!(retained.as_str(), PREFIXED);
}
