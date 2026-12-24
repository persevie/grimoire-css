use grimoire_css_lib::{
    build, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry, ScrollDefinition},
};
use serde_json::json;
use std::{collections::HashMap, fs};
use tempfile::{TempDir, tempdir};

fn fixture(single_output: bool) -> TempDir {
    let root = tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(
        root.path().join("src/styles.ts"),
        r#"
const styles = ["display:flex", "card", "{:hover}box:12px", "color:red"];
const dynamic = `background:${color}`;
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("src/theme.json"),
        r#"{"classes":["display:flex","card","color:red"]}"#,
    )
    .unwrap();
    fs::write(
        root.path().join("src/widget.rs"),
        r#"let styles = ["card", "color:red"];"#,
    )
    .unwrap();
    let mut project = json!({
        "projectName": "main", "inputPaths": ["src"], "output":"dist/"
    });
    if single_output {
        project["output"] = json!("dist/main.css");
    }
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&json!({
            "optimize": true,
            "projects": [project],
            "scrolls": [{"name":"card", "spells":["padding:8px"]}]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root.path()
            .join("grimoire/config/grimoire.extra.scrolls.json"),
        r#"{
        "scrolls":[{"name":"box", "spells":["width:$"]}]
    }"#,
    )
    .unwrap();
    root
}

#[test]
fn filesystem_builds_discover_plain_spells_and_external_scrolls_in_all_output_modes() {
    for single_output in [false, true] {
        let root = fixture(single_output);
        build(root.path()).unwrap();
        let paths = if single_output {
            vec!["dist/main.css"]
        } else {
            vec!["dist/styles.css", "dist/theme.css", "dist/widget.css"]
        };
        for path in paths {
            let css = fs::read_to_string(root.path().join(path)).unwrap();
            assert!(css.contains(".card{padding:8px}"), "{path}: {css}");
            assert!(css.contains(".color\\:red{color:red}"), "{path}: {css}");
            assert_eq!(css.matches(".card{").count(), 1, "{path}: {css}");
            assert_eq!(css.matches(".color\\:red{").count(), 1, "{path}: {css}");
            assert!(!css.contains(".g\\!"), "{path}: {css}");
            if path != "dist/theme.css" && path != "dist/widget.css" {
                assert!(css.contains(":hover{width:12px}"), "{path}: {css}");
            }
        }
    }
}

#[test]
fn in_memory_build_uses_the_same_discovery_and_deduplication() {
    let config = ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "styles".into(),
            content: vec![r#"const styles = ["card", "color:red", "card"];"#.into()],
        }],
        variables: None,
        scrolls: Some(HashMap::from([(
            "card".into(),
            ScrollDefinition {
                spells: vec!["padding:8px".into()],
                spells_by_args: None,
                declared_property: false,
            },
        )])),
        custom_animations: HashMap::new(),
        browserslist_content: None,
    };
    let output = build_in_memory(&config).unwrap();
    assert_eq!(output.len(), 1);
    assert_eq!(
        output[0].content,
        ".card{padding:8px}.color\\:red{color:red}"
    );
}

#[cfg(feature = "analyzer")]
#[test]
fn analyzer_finds_all_plain_occurrences_with_exact_source_spans() {
    use grimoire_css_lib::analyzer::Analyzer;
    let root = fixture(true);
    let index = Analyzer::index(root.path(), 100).unwrap();
    assert!(index.errors.is_empty(), "{:?}", index.errors);
    assert_eq!(
        index
            .scroll_references
            .iter()
            .filter(|r| r.scroll == "card")
            .count(),
        3
    );
    assert!(
        index
            .scroll_references
            .iter()
            .any(|r| r.scroll == "box" && r.arity == 1)
    );
    let refs = Analyzer::refs_spell(root.path(), "color:red").unwrap();
    assert_eq!(refs.len(), 3);
    for reference in refs {
        let occurrence = reference.occurrence;
        let content = fs::read_to_string(root.path().join(&occurrence.file)).unwrap();
        assert_eq!(
            &content[occurrence.byte_offset..occurrence.byte_offset + occurrence.byte_len],
            "color:red"
        );
    }
}

#[cfg(feature = "analyzer")]
#[test]
fn analyzer_reads_input_directories_with_and_without_implicit_inputs() {
    use grimoire_css_lib::analyzer::Analyzer;
    let root = tempdir().unwrap();
    // The brackets are glob metacharacters; a pattern found the directory, so its name is literal.
    let pages = root.path().join("site/pages[1]");
    fs::create_dir_all(&pages).unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(pages.join("index.html"), r#"<p class="top:7px">x</p>"#).unwrap();
    for input in ["site", "site/page*", "."] {
        for exclude in [false, true] {
            fs::write(
                root.path().join("grimoire/config/grimoire.config.json"),
                serde_json::to_vec(&json!({"projects": [{
                    "projectName": "main", "inputPaths": [input], "output": "dist/main.css",
                    "excludeImplicitInputs": exclude
                }]}))
                .unwrap(),
            )
            .unwrap();
            let refs = Analyzer::refs_spell(root.path(), "top:7px").unwrap();
            let files: Vec<_> = refs.iter().map(|r| r.occurrence.file.as_str()).collect();
            assert_eq!(files, ["site/pages[1]/index.html"], "{input} {exclude}");
        }
    }
}
