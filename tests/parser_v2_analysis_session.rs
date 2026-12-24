#![cfg(feature = "analyzer")]
use grimoire_css_lib::{
    Cancellation, GrimoireCssError,
    analyzer::{AnalysisSession, Analyzer},
};
use serde_json::json;
use std::{fs, sync::Arc};

#[test]
fn public_queries_share_captured_views_and_versioned_overlays() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
    let config_path = dir.path().join("grimoire/config/grimoire.config.json");
    let config = json!({"projects":[{"projectName":"main","inputPaths":["*.html"], "output": "dist/styles.css"}],"scrolls":[{"name":"box","spells":["width:1px"]}]});
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    fs::write(
        dir.path().join("a.html"),
        "😀\r\n<div class=\"color:red box\"></div>",
    )
    .unwrap();
    fs::write(dir.path().join("b.html"), "<p class=\"color:red box\"></p>").unwrap();
    let mut session = AnalysisSession::open(dir.path()).unwrap();
    let path = session.root().join("a.html");
    let cancel = Cancellation::default();
    // Root lifetime admission is independent of static one-shot wrappers.
    let other_roots: Vec<_> = (0..3)
        .map(|_| AnalysisSession::open(dir.path()).unwrap())
        .collect();
    assert!(matches!(
        AnalysisSession::open(dir.path()),
        Err(GrimoireCssError::ServerBusy)
    ));
    assert_eq!(Analyzer::index(dir.path(), 0).unwrap().files_scanned, 2);
    drop(other_roots);
    let initial = session.snapshot(&cancel).unwrap();
    assert_eq!(initial.extracted_sources(), 2);
    let initial_view = initial.document(&path).unwrap().unwrap();
    assert!(
        initial_view.source().content().is_none(),
        "disk text is released"
    );
    assert_eq!(
        Analyzer::refs_spell_snapshot(&initial, "color:red")
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        Analyzer::dry_candidates_snapshot(&initial, 2, 2)
            .unwrap()
            .candidates
            .len(),
        1
    );
    assert!(Analyzer::lint_snapshot(&initial).unwrap().errors.is_empty());
    let repeated = session.snapshot(&cancel).unwrap();
    assert_eq!(repeated.extracted_sources(), 0);
    assert!(Arc::ptr_eq(
        initial_view,
        repeated.document(&path).unwrap().unwrap()
    ));
    assert!(
        session
            .update_document(&path, 10, "😀 <p class=\"color:blue box\"></p>".into())
            .unwrap()
    );
    let edited = session.snapshot(&cancel).unwrap();
    assert_eq!(edited.extracted_sources(), 1);
    assert_eq!(
        Analyzer::refs_spell_snapshot(&edited, "color:blue")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        Analyzer::refs_spell_snapshot(&edited, "color:red")
            .unwrap()
            .len(),
        1
    );
    let view = edited.document(&path).unwrap().unwrap();
    let item = view.token_at_utf16(0, 13).unwrap();
    assert_eq!(item.token, "color:blue");
    assert_eq!(item.range.start.utf16_column, 13);
    assert_eq!(item.range.start.byte_column, 15);
    let generation = session.request_handle().generation();
    for version in [10, 9] {
        assert!(
            !session
                .update_document(&path, version, "\"color:green\"".into())
                .unwrap()
        );
    }
    assert_eq!(generation, session.request_handle().generation());
    assert_eq!(session.snapshot(&cancel).unwrap().extracted_sources(), 0);
    assert_eq!(
        Analyzer::refs_spell_snapshot(&initial, "color:red")
            .unwrap()
            .len(),
        2,
        "old snapshot stays immutable"
    );
    fs::write(&path, "\"color:orange\"").unwrap();
    session.close_document(&path).unwrap();
    let closed = session.snapshot(&cancel).unwrap();
    assert_eq!(closed.extracted_sources(), 1);
    assert_eq!(
        Analyzer::refs_spell_snapshot(&closed, "color:orange")
            .unwrap()
            .len(),
        1
    );
    assert!(
        Analyzer::refs_spell_snapshot(&closed, "color:blue")
            .unwrap()
            .is_empty()
    );
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(matches!(
        session.snapshot(&cancelled),
        Err(GrimoireCssError::Cancelled)
    ));
    // Configuration changes invalidate recognition even when source bytes are unchanged.
    let mut changed = config;
    changed["scrolls"][0]["spells"] = json!(["width:2px"]);
    fs::write(&config_path, serde_json::to_vec(&changed).unwrap()).unwrap();
    session.invalidate(&[config_path]).unwrap();
    let changed = session.snapshot(&cancel).unwrap();
    assert!(
        Analyzer::refs_spell_snapshot(&changed, "width:1px")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        Analyzer::refs_spell_snapshot(&changed, "width:2px")
            .unwrap()
            .len(),
        1
    );
    // didClose must drop an overlay even if the disk source was removed meanwhile.
    assert!(
        session
            .update_document(&path, 11, "\"color:pink\"".into())
            .unwrap()
    );
    session.snapshot(&cancel).unwrap();
    fs::remove_file(&path).unwrap();
    session.close_document(&path).unwrap();
    let deleted = session.snapshot(&cancel).unwrap();
    assert_eq!(deleted.file_count(), 1);
    assert!(deleted.document(&path).unwrap().is_none());
    #[cfg(unix)]
    {
        drop(session);
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("project");
        let write_root = |token: &str| {
            fs::create_dir_all(root.join("grimoire/config")).unwrap();
            fs::write(
                root.join("grimoire/config/grimoire.config.json"),
                serde_json::to_vec(
                    &json!({"projects":[{"projectName":"main","inputPaths":["*.html"], "output": "dist/styles.css"}]}),
                )
                .unwrap(),
            )
            .unwrap();
            fs::write(root.join("a.html"), token).unwrap();
        };
        write_root("color:red");
        let mut pinned = AnalysisSession::open(&root).unwrap();
        pinned.snapshot(&cancel).unwrap();
        fs::rename(&root, parent.path().join("original")).unwrap();
        write_root("color:blue");
        pinned.refresh().unwrap();
        assert!(
            matches!(
                pinned.snapshot(&cancel),
                Err(GrimoireCssError::SourceChanged { .. })
            ),
            "full configuration recapture must not grant a replacement root by name"
        );
    }
}
