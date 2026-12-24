use grimoire_css_lib::{
    GrimoireCssError, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry},
};
use std::collections::HashMap;

fn config(content: Vec<String>) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "memory".into(),
            content,
        }],
        variables: None,
        scrolls: None,
        custom_animations: HashMap::new(),
        browserslist_content: None,
    }
}

#[test]
fn public_memory_snapshot_enforces_default_aggregate_bytes_and_file_count() {
    let mut content: Vec<String> = (0..4).map(|_| " ".repeat(64 * 1024 * 1024)).collect();
    content.push(" ".into());
    let error = build_in_memory(&config(content)).unwrap_err();
    assert!(matches!(
        error,
        GrimoireCssError::ResourceLimit {
            resource: "captured content bytes",
            limit: 268435456,
            ..
        }
    ));
    assert!(error.source().unwrap().content().is_none());
    drop(error);

    let error = build_in_memory(&config(vec![String::new(); 10001])).unwrap_err();
    assert!(matches!(
        error,
        GrimoireCssError::ResourceLimit {
            resource: "captured files",
            limit: 10000,
            ..
        }
    ));
    assert!(error.source().unwrap().content().is_none());
    let outputs = build_in_memory(&config(vec!["\"color:red\"".into()])).unwrap();
    assert_eq!(outputs[0].content, ".color\\:red{color:red}");
}
