//! Check the public parser and build against the current spell fixtures.
use grimoire_css_lib::{
    GrimoireCssError, Spell, build, build_in_memory,
    config::{ConfigInMemory, ConfigInMemoryEntry, ScrollDefinition},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    process::Command,
};
use tempfile::{TempDir, tempdir};

#[derive(Deserialize)]
struct Oracle {
    version: u32,
    registry: Registry,
    cases: Vec<Fixture>,
}

#[derive(Deserialize)]
struct Registry {
    scrolls: BTreeMap<String, Scroll>,
}

#[derive(Deserialize)]
struct Scroll {
    spells: Vec<String>,
}

#[derive(Deserialize)]
struct Fixture {
    id: String,
    sources: Vec<String>,
    expected_occurrences: Vec<Occurrence>,
    expected_build_tokens: Vec<String>,
    expected_errors: Vec<ExpectedError>,
    expected_css: Option<String>,
    baseline_delta: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
struct Occurrence {
    source: usize,
    byte_offset: usize,
    byte_len: usize,
    token: String,
}

#[derive(Deserialize)]
struct ExpectedError {
    code: String,
    source: usize,
    byte_offset: usize,
    byte_len: usize,
}

#[derive(Deserialize)]
struct Golden {
    version: u32,
    declared_deltas: Vec<String>,
    css_by_fixture: BTreeMap<String, Option<String>>,
}

fn fixtures() -> (Oracle, Golden) {
    let oracle: Oracle = serde_json::from_str(include_str!("fixtures/parser_v2_oracle_v3.json"))
        .expect("normative oracle JSON");
    let mut golden: Golden =
        serde_json::from_str(include_str!("fixtures/parser_v2_baseline_css_v2.json"))
            .expect("frozen baseline CSS JSON");
    assert_eq!(oracle.version, 3);
    assert_eq!(golden.version, 2);
    let declared: Vec<_> = oracle
        .cases
        .iter()
        .filter(|case| case.baseline_delta)
        .map(|case| case.id.clone())
        .collect();
    assert_eq!(declared, ["F33"]);
    let retained: Vec<_> = golden
        .declared_deltas
        .iter()
        .filter(|id| oracle.cases.iter().any(|case| &case.id == *id))
        .cloned()
        .collect();
    assert_eq!(declared, retained);
    let baseline: HashSet<_> = oracle
        .cases
        .iter()
        .filter(|case| !case.baseline_delta)
        .map(|case| &case.id)
        .collect();
    assert_eq!(
        baseline,
        golden.css_by_fixture.keys().collect::<HashSet<_>>()
    );
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        for occurrence in &case.expected_occurrences {
            assert_eq!(
                &case.sources[occurrence.source]
                    [occurrence.byte_offset..occurrence.byte_offset + occurrence.byte_len],
                occurrence.token,
                "{} normative UTF-8 span",
                case.id
            );
        }
        if let Some(css) = &case.expected_css {
            assert_eq!(golden.css_by_fixture[&case.id].as_ref(), Some(css));
        }
        assert_eq!(
            golden.css_by_fixture[&case.id].is_none(),
            !case.expected_errors.is_empty(),
            "{} frozen success/error classification",
            case.id
        );
    }
    let cascade: BTreeMap<String, String> =
        serde_json::from_str(include_str!("fixtures/parser_v2_cascade_css.json"))
            .expect("reviewed project CSS deltas for the cascade order");
    for (id, css) in cascade {
        let previous = golden
            .css_by_fixture
            .get_mut(&id)
            .expect("frozen fixture id");
        assert!(previous.as_ref().is_some_and(|old| old != &css), "{id}");
        *previous = Some(css);
    }
    (oracle, golden)
}

fn scrolls(registry: &Registry) -> Option<HashMap<String, ScrollDefinition>> {
    Some(
        registry
            .scrolls
            .iter()
            .map(|(name, scroll)| {
                (
                    name.clone(),
                    ScrollDefinition {
                        spells: scroll.spells.clone(),
                        spells_by_args: None,
                        declared_property: false,
                    },
                )
            })
            .collect(),
    )
}

fn memory_config(case: &Fixture, registry: &Registry) -> ConfigInMemory {
    ConfigInMemory {
        css_tokens: Default::default(),
        tokens: Default::default(),
        names: Default::default(),
        projects: vec![ConfigInMemoryEntry {
            name: "main".into(),
            content: case.sources.clone(),
        }],
        variables: None,
        scrolls: scrolls(registry),
        custom_animations: HashMap::new(),
        browserslist_content: Some("defaults".into()),
    }
}

fn source_path(source: usize) -> String {
    format!("src/source-{source}.txt")
}

fn filesystem_fixture(case: &Fixture, registry: &Registry) -> TempDir {
    let root = tempdir().expect("isolated fixture");
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    fs::write(root.path().join(".browserslistrc"), "defaults").unwrap();
    let mut paths = Vec::new();
    for (index, source) in case.sources.iter().enumerate() {
        let path = source_path(index);
        fs::write(root.path().join(&path), source).unwrap();
        paths.push(path);
    }
    let definitions: Vec<_> = registry
        .scrolls
        .iter()
        .map(|(name, scroll)| json!({"name":name, "spells":scroll.spells}))
        .collect();
    let config = json!({
        "optimize": true,
        "projects":[{"projectName":"main","inputPaths":paths,
            "output":"dist/main.css"}],
        "scrolls":definitions,
    });
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    root
}

fn compare_css(case: &Fixture, actual: &str, golden: &Golden) -> Result<(), String> {
    let expected = golden.css_by_fixture[&case.id]
        .as_deref()
        .expect("CSS comparison is for successful fixtures");
    if actual == expected {
        Ok(())
    } else {
        Err(format!(
            "{} CSS mismatch\nactual: {actual:?}\nexpected: {expected:?}",
            case.id
        ))
    }
}

fn assert_sourced_error(case: &Fixture, error: &GrimoireCssError) {
    let expected = &case.expected_errors[0];
    assert_eq!(expected.code, "invalid_spell", "{} error contract", case.id);
    let span = match error {
        GrimoireCssError::CompileError { span, .. }
        | GrimoireCssError::InvalidSpellFormat { span, .. } => *span,
        other => panic!("{} expected sourced invalid spell: {other:?}", case.id),
    };
    assert_eq!(span, (expected.byte_offset, expected.byte_len));
    assert!(error.to_string().contains("unclosed '('"));
    assert!(
        error.source().is_some(),
        "{} missing source context",
        case.id
    );
}

#[test]
fn baseline_spell_api_accepts_declared_tokens_and_rejects_explicit_malformed_value() {
    let (oracle, _) = fixtures();
    let definitions = scrolls(&oracle.registry);
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        for token in &case.expected_build_tokens {
            let parsed = Spell::new(token, &HashSet::new(), &definitions, (0, token.len()), None)
                .unwrap_or_else(|error| panic!("{} {token}: {error}", case.id))
                .unwrap_or_else(|| panic!("{} {token}: missing Spell", case.id));
            assert_eq!(parsed.raw_spell, *token);
        }
        for expected in &case.expected_errors {
            let raw = &case.sources[expected.source]
                [expected.byte_offset..expected.byte_offset + expected.byte_len];
            let error = Spell::new(
                raw,
                &HashSet::new(),
                &definitions,
                (expected.byte_offset, expected.byte_len),
                None,
            )
            .unwrap_err();
            assert!(error.to_string().contains("unclosed '('"));
        }
    }
}

#[test]
fn baseline_in_memory_builds_match_exact_css_and_error_spans() {
    let (oracle, golden) = fixtures();
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        let result = build_in_memory(&memory_config(case, &oracle.registry));
        if case.expected_errors.is_empty() {
            let outputs = result.unwrap_or_else(|error| panic!("{}: {error}", case.id));
            assert_eq!(outputs.len(), 1);
            assert_eq!(outputs[0].name, "main");
            compare_css(case, &outputs[0].content, &golden).unwrap();
        } else {
            let error = result.unwrap_err();
            assert_sourced_error(case, &error);
            let source = error.source().unwrap();
            assert!(source.path().is_none());
            assert_eq!(source.name(), "main");
            assert_eq!(
                source.content().unwrap().as_str(),
                case.sources[case.expected_errors[0].source]
            );
        }
    }
}

#[test]
fn memory_and_disk_emit_the_same_canonical_css_for_f33() {
    let (oracle, _) = fixtures();
    let case = oracle.cases.iter().find(|case| case.id == "F33").unwrap();
    let root = filesystem_fixture(case, &oracle.registry);
    build(root.path()).unwrap();
    let disk = fs::read_to_string(root.path().join("dist/main.css")).unwrap();
    assert_eq!(disk, r".color\:blue{color:#00f}.color\:red{color:red}");
    let memory = build_in_memory(&memory_config(case, &oracle.registry)).unwrap();
    assert_eq!(memory[0].content, disk);
}

#[test]
fn memory_literal_group_cannot_close_in_another_content_element() {
    let (oracle, _) = fixtures();
    let case = oracle.cases.iter().find(|case| case.id == "F08").unwrap();
    let mut config = memory_config(case, &oracle.registry);
    config.projects[0].content = vec!["class=\"".into(), "height:calc(10px\"".into()];
    let outputs = build_in_memory(&config).unwrap();
    assert_eq!(outputs[0].content, "");
}

#[test]
fn memory_error_in_later_source_keeps_original_bytes_and_local_span() {
    let (oracle, _) = fixtures();
    let case = oracle.cases.iter().find(|case| case.id == "F24").unwrap();
    let mut config = memory_config(case, &oracle.registry);
    config.projects[0]
        .content
        .insert(0, "// 🧙 unrelated preface".into());
    let error = build_in_memory(&config).unwrap_err();
    assert_sourced_error(case, &error);
    let source = error.source().unwrap();
    assert_eq!(source.name(), "main");
    assert_eq!(source.content().unwrap().as_str(), case.sources[0]);
}

#[test]
fn baseline_filesystem_builds_match_exact_css_and_error_spans() {
    let (oracle, golden) = fixtures();
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        let root = filesystem_fixture(case, &oracle.registry);
        let result = build(root.path());
        let output = root.path().join("dist/main.css");
        if case.expected_errors.is_empty() {
            result.unwrap_or_else(|error| panic!("{}: {error}", case.id));
            compare_css(case, &fs::read_to_string(output).unwrap(), &golden).unwrap();
        } else {
            let error = result.unwrap_err();
            assert_sourced_error(case, &error);
            assert_eq!(
                error.source().unwrap().path(),
                Some(
                    root.path()
                        .join(source_path(case.expected_errors[0].source))
                        .as_path()
                )
            );
            assert!(!output.exists(), "{} failure wrote output", case.id);
        }
    }
}

#[test]
fn baseline_cli_builds_match_exact_css_and_report_malformed_source() {
    let (oracle, golden) = fixtures();
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        let root = filesystem_fixture(case, &oracle.registry);
        let run = Command::new(env!("CARGO_BIN_EXE_grimoire_css"))
            .arg("build")
            .current_dir(root.path())
            .env("GRIMOIRE_JOBS", "1")
            .output()
            .unwrap();
        let output = root.path().join("dist/main.css");
        if case.expected_errors.is_empty() {
            assert!(run.status.success(), "{}: {run:?}", case.id);
            compare_css(case, &fs::read_to_string(output).unwrap(), &golden).unwrap();
        } else {
            assert!(!run.status.success(), "{} missing CLI failure", case.id);
            let diagnostic = format!(
                "{}{}",
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            );
            assert!(diagnostic.contains("unclosed '('"));
            assert!(diagnostic.contains("source-0.txt"));
            assert!(!output.exists(), "{} failure wrote output", case.id);
        }
    }
}

#[test]
fn css_order_guard_rejects_permuted_real_output() {
    let (oracle, golden) = fixtures();
    let case = oracle.cases.iter().find(|case| case.id == "F19").unwrap();
    let output = build_in_memory(&memory_config(case, &oracle.registry)).unwrap();
    let actual = &output[0].content;
    compare_css(case, actual, &golden).unwrap();
    let mut rules: Vec<_> = actual.split_inclusive('}').collect();
    assert_eq!(rules.len(), 2, "two equal-specificity rules");
    rules.reverse();
    assert!(compare_css(case, &rules.concat(), &golden).is_err());
}

#[cfg(feature = "analyzer")]
fn analyzer_occurrences(root: &std::path::Path, case: &Fixture) -> Vec<Occurrence> {
    use grimoire_css_lib::analyzer::Analyzer;
    let index = Analyzer::index(root, usize::MAX)
        .unwrap_or_else(|error| panic!("{} analyzer: {error}", case.id));
    if case.expected_errors.is_empty() {
        assert!(index.errors.is_empty(), "{}: {:?}", case.id, index.errors);
    } else {
        assert_eq!(index.errors.len(), case.expected_errors.len());
        for (actual, expected) in index.errors.iter().zip(&case.expected_errors) {
            assert_eq!(actual.file, source_path(expected.source));
            assert_eq!(actual.byte_offset, expected.byte_offset);
            assert_eq!(actual.byte_len, expected.byte_len);
            assert!(actual.message.contains("unclosed '('"));
        }
    }
    // Query actual expanded names, not expected fixture names: extra recognition
    // must remain observable. Scroll expansion may return one raw span repeatedly.
    let mut references: Vec<_> = index
        .scroll_references
        .into_iter()
        .map(|reference| reference.occurrence)
        .collect();
    for expanded in index.top_expanded_spells {
        references.extend(
            Analyzer::refs_spell(root, &expanded.spell)
                .unwrap()
                .into_iter()
                .map(|reference| reference.occurrence),
        );
    }
    let mut actual = Vec::new();
    for occurrence in references {
        let source = case
            .sources
            .iter()
            .enumerate()
            .find_map(|(source, _)| (occurrence.file == source_path(source)).then_some(source))
            .expect("occurrence belongs to an input source");
        let end = occurrence.byte_offset + occurrence.byte_len;
        assert_eq!(
            &case.sources[source][occurrence.byte_offset..end],
            occurrence.token
        );
        actual.push(Occurrence {
            source,
            byte_offset: occurrence.byte_offset,
            byte_len: occurrence.byte_len,
            token: occurrence.token,
        });
    }
    actual.sort();
    actual.dedup();
    actual
}

#[cfg(feature = "analyzer")]
fn compare_occurrences(case: &Fixture, actual: &[Occurrence]) -> Result<(), String> {
    if actual == case.expected_occurrences {
        Ok(())
    } else {
        Err(format!(
            "{} occurrence mismatch\nactual: {actual:?}\nexpected: {:?}",
            case.id, case.expected_occurrences
        ))
    }
}

#[cfg(feature = "analyzer")]
#[test]
fn baseline_analyzer_preserves_all_accepted_occurrences_and_utf8_spans() {
    let (oracle, _) = fixtures();
    for case in oracle.cases.iter().filter(|case| !case.baseline_delta) {
        let root = filesystem_fixture(case, &oracle.registry);
        let actual = analyzer_occurrences(root.path(), case);
        compare_occurrences(case, &actual).unwrap();
    }
}

#[cfg(feature = "analyzer")]
#[test]
fn occurrence_guard_rejects_a_missing_real_duplicate() {
    let (oracle, _) = fixtures();
    let case = oracle.cases.iter().find(|case| case.id == "F18").unwrap();
    let root = filesystem_fixture(case, &oracle.registry);
    let mut actual = analyzer_occurrences(root.path(), case);
    compare_occurrences(case, &actual).unwrap();
    assert_eq!(actual.len(), 2);
    assert_ne!(actual[0].byte_offset, actual[1].byte_offset);
    actual.pop();
    assert!(compare_occurrences(case, &actual).is_err());
}
