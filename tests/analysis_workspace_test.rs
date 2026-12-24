#![cfg(feature = "analyzer")]
use grimoire_css_lib::{
    GrimoireCssError,
    analyzer::{AnalysisWorkspace, Analyzer},
};
use serde_json::json;
use std::{
    fs,
    sync::{Arc, mpsc},
    thread,
};
#[test]
fn workspace_lifetime_versions_roles_queue_and_stale_fences_use_public_api() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
    let cfg = dir.path().join("grimoire/config/grimoire.config.json");
    fs::write(
        &cfg,
        serde_json::to_vec(
            &json!({"lock":false,"projects":[{"projectName":"main","inputPaths":["src/**/*.html"],"output":"dist/main.css"}]}),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("src/a.html"), "\"color:red\"").unwrap();
    fs::write(dir.path().join("src/b.html"), "\"height:2px\"").unwrap();
    fs::write(dir.path().join(".browserslistrc"), "defaults").unwrap();
    let root = AnalysisWorkspace::open(dir.path()).unwrap();
    let a = root.root().join("src/a.html");
    let first = root
        .task()
        .unwrap()
        .query(|snapshot, _| Ok((snapshot.file_count(), snapshot.extracted_sources())))
        .unwrap();
    assert_eq!(first, (2, 2));
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(snapshot.extracted_sources()))
            .unwrap(),
        0
    );
    root.open_document(&a, 10, "\"😀 color:blue\"".into())
        .unwrap();
    let old = root.task().unwrap();
    assert!(
        root.change_document(&a, 11, "\"😀 color:green\"".into())
            .unwrap()
    );
    assert!(
        matches!(old.query(|_, _| Ok(())), Err(GrimoireCssError::Cancelled)),
        "queued work cannot adopt a new epoch"
    );
    let version = root.generation().unwrap();
    assert!(
        !root
            .change_document(&a, 11, "\"color:pink\"".into())
            .unwrap()
    );
    assert!(
        !root
            .change_document(&a, 9, "\"color:pink\"".into())
            .unwrap()
    );
    assert_eq!(root.generation().unwrap(), version);
    root.task()
        .unwrap()
        .query(|snapshot, _| {
            assert_eq!(snapshot.extracted_sources(), 1);
            assert_eq!(snapshot.document_version(&a), Some(11));
            assert_eq!(
                Analyzer::refs_spell_snapshot(snapshot, "color:green")?.len(),
                1
            );
            Ok(())
        })
        .unwrap();
    let denied = root.change_document(&a, 12, "x".repeat(64 * 1024 * 1024 + 1));
    assert!(matches!(
        denied,
        Err(GrimoireCssError::ResourceLimit {
            resource: "source bytes",
            ..
        })
    ));
    assert!(
        matches!(
            root.task()
                .unwrap()
                .query(|snapshot, _| Ok(snapshot.file_count())),
            Err(GrimoireCssError::ResourceLimit { .. })
        ),
        "rejected editor version must not expose the previous accepted snapshot"
    );
    assert_eq!(root.document_version(&a).unwrap(), Some(12));
    assert!(
        !root
            .change_document(&a, 11, "\"color:pink\"".into())
            .unwrap()
    );
    assert!(
        root.change_document(&a, 13, "\"color:green\"".into())
            .unwrap()
    );
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(snapshot.document_version(&a)))
            .unwrap(),
        Some(13)
    );
    // A close/reopen may arrive before any query observes the close.
    root.close_document(&a).unwrap();
    root.open_document(&a, 1, "\"color:blue\"".into()).unwrap();
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(Analyzer::refs_spell_snapshot(snapshot, "color:blue")?.len()))
            .unwrap(),
        1
    );
    let config = root.root().join("grimoire/config/grimoire.config.json");
    root.open_document(&config, 1, "{\"example\":\"color:gold\"}".into())
        .unwrap();
    let scratch = root.root().join("scratch.txt");
    root.open_document(&scratch, 1, "\"color:gold\"".into())
        .unwrap();
    root.task()
        .unwrap()
        .query(|snapshot, _| {
            assert_eq!(snapshot.file_count(), 2);
            assert!(Analyzer::refs_spell_snapshot(snapshot, "color:gold")?.is_empty());
            assert!(snapshot.document(&scratch)?.is_some());
            Ok(())
        })
        .unwrap();
    let future = root.root().join("src/new.html");
    root.open_document(&future, 1, "\"color:cyan\"".into())
        .unwrap();
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(snapshot.file_count()))
            .unwrap(),
        3
    );
    root.close_document(&future).unwrap();
    // A model-only request must not consume pending disk invalidation.
    root.close_document(&a).unwrap();
    fs::write(&a, "\"color:orange\"").unwrap();
    root.invalidate(std::slice::from_ref(&a)).unwrap();
    root.task()
        .unwrap()
        .model(|root, _| Analyzer::load_config(root).map(|_| ()))
        .unwrap();
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(Analyzer::refs_spell_snapshot(snapshot, "color:orange")?.len()))
            .unwrap(),
        1
    );
    // Input mutation never waits on the engine mutex, and invalidates an active result.
    let (ready_tx, ready_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let task = root.task().unwrap();
    let work = thread::spawn(move || {
        task.query(|_, _| {
            ready_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok("obsolete")
        })
    });
    ready_rx.recv().unwrap();
    root.change_document(&scratch, 2, "\"color:pink\"".into())
        .unwrap();
    resume_tx.send(()).unwrap();
    assert!(matches!(
        work.join().unwrap(),
        Err(GrimoireCssError::Cancelled)
    ));
    let task = root.task().unwrap();
    let cancel = task.cancellation();
    cancel.cancel();
    assert!(matches!(
        task.query(|_, _| Ok(())),
        Err(GrimoireCssError::Cancelled)
    ));
    let tasks = (0..33).map(|_| root.task().unwrap()).collect::<Vec<_>>();
    assert!(matches!(root.task(), Err(GrimoireCssError::ServerBusy)));
    drop(tasks);
    assert!(root.task().is_ok());
    let initial = root.task().unwrap().build().unwrap();
    assert_eq!(
        initial.changed_artifacts,
        vec![std::path::PathBuf::from("dist/main.css")]
    );
    let noop = root.task().unwrap().build().unwrap();
    assert_eq!(noop.counters.captured_sources, Some(0));
    assert_eq!(noop.counters.extracted_sources, Some(0));
    assert_eq!(noop.counters.optimizer_calls, Some(0));
    assert!(noop.changed_artifacts.is_empty());
    fs::write(&a, "\"color:blue\"").unwrap();
    root.invalidate(std::slice::from_ref(&a)).unwrap();
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(Analyzer::refs_spell_snapshot(snapshot, "color:blue")?.len()))
            .unwrap(),
        1
    );
    assert_eq!(
        root.task()
            .unwrap()
            .query(|snapshot, _| Ok(snapshot.extracted_sources()))
            .unwrap(),
        0,
        "analysis must not replay paths already consumed while build waits"
    );
    let dirty = root.task().unwrap().build().unwrap();
    assert_eq!(dirty.counters.reconciliation_runs, 0);
    assert_eq!(dirty.config_generation, initial.config_generation);
    assert!(dirty.snapshot_id > initial.snapshot_id);
    assert!(
        fs::read_to_string(root.root().join("dist/main.css"))
            .unwrap()
            .contains("color\\:blue")
    );
    let others = (0..3)
        .map(|_| AnalysisWorkspace::open(dir.path()).unwrap())
        .collect::<Vec<_>>();
    assert!(matches!(
        AnalysisWorkspace::open(dir.path()),
        Err(GrimoireCssError::ServerBusy)
    ));
    others[0].close().unwrap();
    let replacement = AnalysisWorkspace::open(dir.path()).unwrap();
    drop(replacement);
    drop(others);
    let others = (0..3)
        .map(|_| AnalysisWorkspace::open(dir.path()).unwrap())
        .collect::<Vec<_>>();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let task = root.task().unwrap();
    let work = thread::spawn(move || {
        task.query(|_, _| {
            ready_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok(())
        })
    });
    ready_rx.recv().unwrap();
    let held = Arc::clone(&root);
    root.close().unwrap();
    assert!(
        matches!(
            AnalysisWorkspace::open(dir.path()),
            Err(GrimoireCssError::ServerBusy)
        ),
        "active owner retains its root slot until engines drain"
    );
    resume_tx.send(()).unwrap();
    assert!(matches!(
        work.join().unwrap(),
        Err(GrimoireCssError::Cancelled)
    ));
    let replacement = AnalysisWorkspace::open(dir.path()).unwrap();
    drop(replacement);
    drop(others);
    assert!(matches!(held.task(), Err(GrimoireCssError::Cancelled)));
    assert!(matches!(
        held.close_document(&a),
        Err(GrimoireCssError::Cancelled)
    ));
    assert!(matches!(
        held.invalidate(std::slice::from_ref(&a)),
        Err(GrimoireCssError::Cancelled)
    ));
}
