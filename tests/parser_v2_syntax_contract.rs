//! Complete-token diagnostics, independent of CSS property semantics.
use grimoire_css_lib::{
    GrimoireCssError, Spell, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry, ScrollDefinition},
};
use std::collections::{HashMap, HashSet};

fn definitions() -> Option<HashMap<String, ScrollDefinition>> {
    Some(HashMap::from([(
        "card".into(),
        ScrollDefinition {
            spells: vec!["color:red".into()],
            spells_by_args: None,
            declared_property: false,
        },
    )]))
}

fn malformed() -> Vec<&'static str> {
    vec![
        "color:red]",
        "width:[1px",
        "--x:[a)",
        "{_padding:card",
        "color:red/*",
        "color:red/*/",
        "color:red\\",
        "color:${color}",
        "color:red{suffix}",
        "--x:fn({data})",
    ]
}

fn memory(source: String) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: vec![source],
        }],
        variables: None,
        scrolls: definitions(),
        custom_animations: HashMap::new(),
        browserslist_content: Some("defaults".into()),
    }
}

#[test]
fn explicit_malformed_tokens_return_diagnostics_instead_of_some_or_none() {
    let mut missed = Vec::new();
    for raw in malformed() {
        let result = Spell::new(raw, &HashSet::new(), &definitions(), (0, raw.len()), None);
        if result.is_ok() {
            missed.push(raw);
        }
    }
    assert!(missed.is_empty(), "missing direct diagnostics: {missed:?}");
}

#[test]
fn literal_malformed_tokens_report_original_source_span() {
    let mut missed = Vec::new();
    for raw in malformed() {
        let source = format!("<div class=`{raw}`></div>");
        match build_in_memory(&memory(source.clone())) {
            Ok(_) => missed.push(format!("{raw}: successful build")),
            Err(GrimoireCssError::CompileError {
                span,
                source_file: Some(file),
                ..
            })
            | Err(GrimoireCssError::InvalidSpellFormat {
                span,
                source_file: Some(file),
                ..
            }) => {
                assert_eq!(span, (12, raw.len()), "{raw}");
                assert_eq!(file.content().unwrap().as_str(), source);
            }
            Err(other) => missed.push(format!("{raw}: unsourced diagnostic {other}")),
        }
    }
    assert!(missed.is_empty(), "missing literal diagnostics: {missed:?}");
}

#[test]
fn in_memory_compile_errors_report_the_invalid_media_part_at_its_spell() {
    let area = "(width>=30rem)_(width<60rem)";
    let raw = format!("md__{area}__gap:8px");
    let source = format!("<div class=\"{raw}\"></div>");
    match build_in_memory(&memory(source.clone())) {
        Err(GrimoireCssError::CompileError {
            span,
            help: Some(help),
            source_file: Some(file),
            ..
        }) => {
            assert_eq!(span, (12, raw.len()));
            assert_eq!(file.content().unwrap().as_str(), source);
            assert!(
                help.starts_with(&format!("The media area '{area}' is invalid.")),
                "{help}"
            );
        }
        _ => panic!("expected a sourced media-area compile error"),
    }
}

#[test]
fn in_memory_bare_pseudo_class_help_keeps_the_source_span() {
    let raw = "{open}color:navy";
    let source = format!("<summary class=\"{raw}\">More</summary>");
    match build_in_memory(&memory(source.clone())) {
        Err(GrimoireCssError::InvalidSpellFormat {
            span,
            help: Some(help),
            source_file: Some(file),
            ..
        }) => {
            assert_eq!(span, (16, raw.len()));
            assert_eq!(file.content().unwrap().as_str(), source);
            assert!(help.contains("Correct: {:open}color:navy"), "{help}");
            assert!(help.contains("For a condition on an ancestor"), "{help}");
        }
        _ => panic!("expected a sourced bare pseudo-class error"),
    }
}

#[test]
fn ordinary_classes_and_valid_css_data_keep_existing_meaning() {
    for raw in [
        "ordinary]",
        "widget[name=value",
        "supports-[display:grid]:grid",
        "{_{:p}color:red",
        "(min-width:600px__color:red",
        "color:",
    ] {
        assert!(
            Spell::new(raw, &HashSet::new(), &definitions(), (0, raw.len()), None)
                .unwrap()
                .is_none(),
            "{raw}"
        );
    }
    for raw in [
        "--empty:",
        "card",
        "card:",
        "content:']{'",
        "--x:\\[data\\]",
        "color:red/*]({*/",
        "background-image:url(https://example.test/icons/*)",
        "{:hover[data-x='[)']}color:red",
        "(min-width:600px)__color:red",
    ] {
        assert!(
            Spell::new(raw, &HashSet::new(), &definitions(), (0, raw.len()), None)
                .unwrap()
                .is_some(),
            "{raw}"
        );
    }
}

#[test]
fn malformed_ambient_input_does_not_publish_or_hide_later_tokens() {
    for source in [
        "\"color:red]\" \"color:blue\"",
        "\"width:[1px\" \"color:blue\"",
        "\"{_{:p}color:red\" \"color:blue\"",
        "\"color:red\\ color:blue\"",
        "\"--x:fn({data})\" \"color:blue\"",
    ] {
        let result = build_in_memory(&memory(source.into())).unwrap();
        assert_eq!(result[0].content, ".color\\:blue{color:#00f}", "{source}");
    }
}

#[test]
fn unknown_assignment_wrappers_do_not_absorb_static_strings() {
    for source in [
        "const theme=resolve(\"color:red\");",
        "const n=process({style:'color:red'});",
    ] {
        let result = build_in_memory(&memory(source.into())).unwrap();
        assert_eq!(result[0].content, ".color\\:red{color:red}", "{source}");
    }
}

#[test]
fn nested_equals_in_media_prefix_keeps_api_and_discovery_in_agreement() {
    for area in ["(width>=600px)", "(width<=1200px)"] {
        let raw = format!("{area}__color:red");
        let spell = Spell::new(&raw, &HashSet::new(), &None, (0, raw.len()), None)
            .unwrap()
            .unwrap();
        assert_eq!(spell.area(), area);
        let result = build_in_memory(&memory(format!("\"{raw}\""))).unwrap();
        assert!(
            result[0].content.contains("color:red"),
            "{raw}: {}",
            result[0].content
        );
    }
}
