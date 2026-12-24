#![cfg(feature = "analyzer")]
use grimoire_css_lib::{GrimoireCssError, analyzer::Analyzer};
use serde_json::json;
use std::fs;

fn project(token: &str, inner: Vec<String>, outer: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
    fs::write(
        dir.path().join("index.html"),
        format!("\n\n<div class=\"gap:8px {token}\"></div>"),
    )
    .unwrap();
    fs::write(
        dir.path().join("grimoire/config/grimoire.config.json"),
        json!({
            "projects":[{"inputPaths":["index.html"],"output":"out.css"}],
            "scrolls":[{"name":"inner","spells":inner}, {"name":"outer","spells":[outer]}]
        })
        .to_string(),
    )
    .unwrap();
    dir
}

#[test]
fn index_composition_errors_are_atomic_and_retain_original_occurrence() {
    for (token, outer) in [("outer", "{::before}inner"), ("{::before}inner", "inner")] {
        let dir = project(
            token,
            vec!["padding:1px".into(), "{_span}color:var(--rejected)".into()],
            outer,
        );
        let index = Analyzer::index(dir.path(), 100).unwrap();
        assert_eq!(index.errors.len(), 1);
        let error = &index.errors[0];
        assert_eq!(error.file, "index.html");
        assert_eq!(error.byte_offset, "\n\n<div class=\"gap:8px ".len());
        assert_eq!(error.byte_len, token.len());
        assert!(error.message.contains(token));
        assert_eq!(index.top_expanded_spells.len(), 1);
        assert_eq!(index.top_expanded_spells[0].spell, "gap:8px");
        assert!(index.css_variables_read.is_empty());
        assert!(Analyzer::stats(dir.path(), None, None, 100).is_ok());
        let lint = Analyzer::lint(dir.path()).unwrap();
        assert!(!lint.errors.is_empty());
    }
}

#[test]
fn index_does_not_downgrade_composition_resource_limits() {
    let clause = std::iter::repeat_n("&", 18).collect::<Vec<_>>().join("_+_");
    let dir = project(
        "outer",
        vec![format!("{{{clause}}}color:red")],
        "{&.a,&.b}inner",
    );
    assert!(matches!(
        Analyzer::index(dir.path(), 100),
        Err(GrimoireCssError::ResourceLimit { .. })
    ));
}
