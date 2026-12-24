use super::*;
use crate::core::build_workers::WorkerPermit;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn call(server: &McpServer, name: &str, arguments: Value) -> Value {
    server
        .dispatch(json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":name, "arguments":arguments}}))
        .unwrap()
}

#[test]
#[ignore = "process-wide worker boundary; run alone"]
fn actual_dispatch_bounds_queue_and_import_does_not_nest_workers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
    std::fs::write(dir.path().join("src/a.html"), r#"<x class="c:red">"#).unwrap();
    std::fs::write(
        dir.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(
            &json!({"projects":[{"projectName":"main", "inputPaths":["src/**/*.html"],
                    "output":"dist/main.css"}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let server = Arc::new(McpServer::new(dir.path().to_path_buf()));
    let root = server.workspace().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let active = root.task().unwrap();
    let active = thread::spawn(move || {
        active.query(|_, _| {
            ready_tx.send(()).unwrap();
            resume_rx.recv().unwrap();
            Ok(())
        })
    });
    ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let queued = (0..32)
        .map(|_| {
            let server = server.clone();
            thread::spawn(move || call(&server, "grimoire_index", json!({})))
        })
        .collect::<Vec<_>>();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match root.task() {
            Err(GrimoireCssError::ServerBusy) => break,
            Ok(probe) => drop(probe),
            Err(error) => panic!("unexpected admission error: {error}"),
        }
        assert!(
            Instant::now() < deadline,
            "all32 dispatches must reach admission"
        );
        thread::yield_now();
    }
    let (done_tx, done_rx) = mpsc::channel();
    let overflow_server = server.clone();
    let overflow = thread::spawn(move || {
        done_tx
            .send(call(&overflow_server, "grimoire_index", json!({})))
            .unwrap();
    });
    let response = done_rx.recv_timeout(Duration::from_secs(1));
    resume_tx.send(()).unwrap();
    active.join().unwrap().unwrap();
    for child in queued {
        assert_eq!(child.join().unwrap()["result"]["isError"], false);
    }
    overflow.join().unwrap();
    let response = response.expect("overflow must return while active request stays blocked");
    assert_eq!(response["result"]["isError"], true);
    assert!(
        response["result"]["structuredContent"]["error"]
            .as_str()
            .unwrap()
            .contains("server_busy")
    );
    assert_eq!(
        root.task()
            .unwrap()
            .query(|view, _| Ok(view.extracted_sources()))
            .unwrap(),
        0
    );

    let _serial = crate::core::build_workers::TEST_ALL_SLOTS.lock().unwrap();
    let held = (1..WorkerPermit::limit())
        .map(|_| WorkerPermit::acquire(None).unwrap())
        .collect::<Vec<_>>();
    let (done_tx, done_rx) = mpsc::channel();
    let import = thread::spawn(move || {
        done_tx
            .send(call(
                &server,
                "grimoire_import_css",
                json!({
                    "content":".card { color: blue; }", "import_name":"cards"
                }),
            ))
            .unwrap();
    });
    let completed_with_one_slot = done_rx.recv_timeout(Duration::from_secs(3));
    // Always unblock a regressed implementation before asserting the deadline.
    drop(held);
    import.join().unwrap();
    let response = completed_with_one_slot.expect("import must not wait for a nested worker slot");
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert_eq!(
        response["result"]["structuredContent"]["data"]["valid"], true,
        "{response}"
    );
}
