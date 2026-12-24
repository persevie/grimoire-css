#![cfg(feature = "analyzer")]
use grimoire_css_lib::analyzer::{AnalysisWorkspace, Analyzer};
use serde_json::json;
use std::fs;
#[test]
fn dry_intersections_keep_duplicate_locations_and_full_original_groups() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&json!({"projects":[{"projectName":"main","inputPaths":["*.html"], "output": "dist/styles.css"}]}))
            .unwrap(),
    )
    .unwrap();
    let inputs = [
        "color:red height:1px width:2px",
        "color:red height:1px width:2px",
        "color:red height:1px",
        "color:red height:1px width:3px",
        "color:blue width:2px",
    ];
    for (i, input) in inputs.into_iter().enumerate() {
        fs::write(
            root.path().join(format!("{i}.html")),
            format!("🧙 <x class=\"{input}\">"),
        )
        .unwrap();
    }
    let workspace = AnalysisWorkspace::open(root.path()).unwrap();
    workspace
        .task()
        .unwrap()
        .query(|snapshot, cancel| {
            let result = Analyzer::dry_candidates_snapshot_cancellable(snapshot, 2, 2, cancel)?;
            assert_eq!(result.class_occurrences, 5);
            assert_eq!(result.candidates.len(), 2);
            let common = result
                .candidates
                .iter()
                .find(|item| item.tokens == ["color:red", "height:1px"])
                .unwrap();
            assert_eq!(common.support, 4);
            assert_eq!(
                common
                    .occurrences
                    .iter()
                    .map(|o| o.file.as_str())
                    .collect::<Vec<_>>(),
                ["0.html", "1.html", "2.html", "3.html"]
            );
            assert_eq!(
                common.occurrences[0].tokens,
                ["color:red", "height:1px", "width:2px"],
                "DTO keeps original full group"
            );
            assert_eq!(common.occurrences[0].line, 1);
            assert_eq!(
                common.occurrences[0].column, 16,
                "byte column after non-BMP prefix"
            );
            let repeated = result
                .candidates
                .iter()
                .find(|item| item.tokens == ["color:red", "height:1px", "width:2px"])
                .unwrap();
            assert_eq!(repeated.support, 2);
            let supported = Analyzer::dry_candidates_snapshot(snapshot, 3, 2)?;
            assert_eq!(supported.candidates.len(), 1);
            assert_eq!(supported.candidates[0].support, 4);
            let wide = Analyzer::dry_candidates_snapshot(snapshot, 2, 3)?;
            assert_eq!(wide.candidates.len(), 1);
            assert_eq!(wide.candidates[0].support, 2);
            Ok(())
        })
        .unwrap();
    workspace.close().unwrap();
    let single = tempfile::tempdir().unwrap();
    fs::create_dir_all(single.path().join("grimoire/config")).unwrap();
    fs::write(
        single.path().join("grimoire/config/grimoire.config.json"),
        fs::read(root.path().join("grimoire/config/grimoire.config.json")).unwrap(),
    )
    .unwrap();
    fs::write(
        single.path().join("one.html"),
        "<x class=\"color:red height:1px\">",
    )
    .unwrap();
    assert!(
        Analyzer::dry_candidates(single.path(), 1, 2)
            .unwrap()
            .candidates
            .is_empty(),
        "a single group cannot intersect with itself"
    );
}

#[test]
fn dry_normalization_keeps_first_accepted_position_and_owned_results() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        r#"{"projects":[{"projectName":"main","inputPaths":["*.html"], "output": "dist/styles.css"}]}"#,
    )
    .unwrap();
    let input = "🧙 <x class=\"ordinary width:2px color:red width:2px\">";
    for name in ["a.html", "b.html"] {
        fs::write(root.path().join(name), input).unwrap();
    }
    let result = {
        let workspace = AnalysisWorkspace::open(root.path()).unwrap();
        let result = workspace
            .task()
            .unwrap()
            .query(|snapshot, cancel| {
                Analyzer::dry_candidates_snapshot_cancellable(snapshot, 2, 2, cancel)
            })
            .unwrap();
        workspace.close().unwrap();
        result
    };
    // DTO ownership must outlive the snapshot even when mining borrows its text.
    fs::remove_file(root.path().join("a.html")).unwrap();
    let candidate = &result.candidates[0];
    assert_eq!(result.class_occurrences, 2);
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(candidate.tokens, ["color:red", "width:2px"]);
    assert_eq!(candidate.support, 2);
    assert_eq!(candidate.occurrences[0].file, "a.html");
    assert_eq!(candidate.occurrences[1].file, "b.html");
    for occurrence in &candidate.occurrences {
        assert_eq!(occurrence.tokens, ["color:red", "width:2px"]);
        assert_eq!(occurrence.line, 1);
        assert_eq!(occurrence.column, input.find("width:2px").unwrap() + 1);
    }
}

// Candidates with the same size and support keep the order of their spells on every run, so a
// list cut to the first few shows the same ones.
#[test]
fn equal_dry_candidates_are_listed_in_spell_order() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("grimoire/config")).unwrap();
    fs::write(
        root.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&json!({"projects":[{"projectName":"main","inputPaths":["*.html"], "output": "dist/styles.css"}]}))
            .unwrap(),
    )
    .unwrap();
    let expected: Vec<_> = (10..30)
        .map(|n| vec![format!("height:{n}px"), format!("width:{n}px")])
        .collect();
    let page: String = expected
        .iter()
        .rev()
        .map(|spells| format!("<x class=\"{}\">", spells.join(" ")))
        .collect();
    for name in ["a.html", "b.html"] {
        fs::write(root.path().join(name), &page).unwrap();
    }
    for _ in 0..3 {
        let found = Analyzer::dry_candidates(root.path(), 2, 2).unwrap();
        let listed: Vec<_> = found.candidates.into_iter().map(|c| c.tokens).collect();
        assert_eq!(listed, expected);
    }
}
