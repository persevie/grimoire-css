#![cfg(feature = "lsp")]

use serde_json::Value;
use tempfile::tempdir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{Duration, timeout},
};
use tower_lsp::lsp_types::Url;

fn write_repo_for_lsp() -> tempfile::TempDir {
    let dir = tempdir().expect("tempdir");

    let html = dir.path().join("src/index.html");
    std::fs::create_dir_all(html.parent().unwrap()).unwrap();
    std::fs::write(&html, r#"<div class="display:flex"></div>"#).unwrap();

    std::fs::create_dir_all(dir.path().join("grimoire/config")).unwrap();
    std::fs::write(
        dir.path().join("grimoire/config/grimoire.config.json"),
        serde_json::to_vec(&serde_json::json!({
            "projects": [{
                "projectName": "main",
                "inputPaths": [html], "output": "dist/styles.css"
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    dir
}

fn write_repo_without_config_for_lsp() -> tempfile::TempDir {
    let dir = tempdir().expect("tempdir");

    let html = dir.path().join("src/index.html");
    std::fs::create_dir_all(html.parent().unwrap()).unwrap();
    std::fs::write(&html, r#"<div class=\"display:flex\"></div>"#).unwrap();

    dir
}

fn lsp_message(body: &Value) -> Vec<u8> {
    let json = serde_json::to_vec(body).expect("json");
    let mut out = Vec::new();
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", json.len()).as_bytes());
    out.extend_from_slice(&json);
    out
}

async fn read_one_lsp_message(stdout: &mut tokio::process::ChildStdout) -> Value {
    let mut header = Vec::<u8>::new();

    loop {
        let mut b = [0u8; 1];
        stdout.read_exact(&mut b).await.expect("read header byte");
        header.push(b[0]);
        if header.len() >= 4 && &header[header.len() - 4..] == b"\r\n\r\n" {
            break;
        }
        assert!(header.len() < 16 * 1024, "header too large");
    }

    let header_str = String::from_utf8_lossy(&header);
    let mut content_len: usize = 0;
    for line in header_str.split("\r\n") {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Content-Length:") {
            content_len = rest.trim().parse::<usize>().expect("content length");
        }
    }
    assert!(content_len > 0, "missing Content-Length");

    let mut body = vec![0u8; content_len];
    stdout.read_exact(&mut body).await.expect("read body");
    serde_json::from_slice(&body).expect("json body")
}

async fn read_response_by_id(stdout: &mut tokio::process::ChildStdout, id: i64) -> Value {
    loop {
        let msg = timeout(Duration::from_secs(3), read_one_lsp_message(stdout))
            .await
            .expect("timeout");

        if msg.get("id").and_then(|v| v.as_i64()) == Some(id) {
            return msg;
        }
        // Ignore notifications / other responses.
    }
}

#[tokio::test]
async fn lsp_stdio_initialize_advertises_canonical_commands() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });

    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 1).await;

    assert_eq!(
        resp["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        resp["result"]["capabilities"]["experimental"]["grimoireCss"]["parserApiVersion"],
        2
    );
    let cmds = resp["result"]["capabilities"]["executeCommandProvider"]["commands"]
        .as_array()
        .expect("commands array");

    assert!(cmds.iter().any(|v| v == "grimoirecss.explain"));
    assert!(cmds.iter().any(|v| v == "grimoirecss.refs"));
    assert!(cmds.iter().any(|v| v == "grimoirecss.stats"));

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_refs_and_stats_work() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    let refs = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.refs",
            "arguments": ["display:flex", true]
        }
    });
    stdin.write_all(&lsp_message(&refs)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 10).await;
    assert_eq!(resp["result"]["query"], "display:flex");

    let stats = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.stats",
            "arguments": [{"token":"display:flex","silent": true, "top": 10}]
        }
    });
    stdin.write_all(&lsp_message(&stats)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 11).await;
    assert_eq!(resp["result"]["token"]["kind"], "spell");
    assert_eq!(resp["result"]["token"]["name"], "display:flex");
    assert_eq!(resp["result"]["token"]["count"], 1);

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_unknown_returns_error() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    let unknown = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.__unknown",
            "arguments": []
        }
    });
    stdin.write_all(&lsp_message(&unknown)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 99).await;

    assert!(
        resp.get("error").is_some(),
        "expected JSON-RPC error response"
    );
    assert_eq!(resp["error"]["code"].as_i64(), Some(-32601));

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_explain_missing_token_is_invalid_params() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    let explain = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.explain",
            "arguments": []
        }
    });
    stdin.write_all(&lsp_message(&explain)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 100).await;

    assert!(
        resp.get("error").is_some(),
        "expected JSON-RPC error response"
    );
    assert_eq!(resp["error"]["code"].as_i64(), Some(-32602));

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_refs_missing_query_is_invalid_params() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    let refs = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 101,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.refs",
            "arguments": []
        }
    });
    stdin.write_all(&lsp_message(&refs)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 101).await;

    assert!(
        resp.get("error").is_some(),
        "expected JSON-RPC error response"
    );
    assert_eq!(resp["error"]["code"].as_i64(), Some(-32602));

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_stats_unknown_token_returns_hint_object() {
    let repo = write_repo_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    let stats = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 102,
        "method": "workspace/executeCommand",
        "params": {
            "command": "grimoirecss.stats",
            "arguments": [{"token":"definitely-not-a-real-token","silent": true}]
        }
    });
    stdin.write_all(&lsp_message(&stats)).await.unwrap();
    let resp = read_response_by_id(&mut stdout, 102).await;

    assert!(resp.get("error").is_none(), "expected successful response");
    assert_eq!(resp["result"]["token"]["error"], "Unknown token");
    assert!(
        resp["result"]["token"]["hint"]
            .as_str()
            .unwrap_or("")
            .contains("scroll")
    );

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_requires_workspace_root() {
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    // Intentionally skip `initialize` so the server has no workspace root.
    let cases: &[(&str, Value)] = &[
        ("grimoirecss.listScrolls", serde_json::json!([])),
        ("grimoirecss.listVars", serde_json::json!([])),
        ("grimoirecss.index", serde_json::json!([])),
        ("grimoirecss.lint", serde_json::json!([])),
        ("grimoirecss.configSummary", serde_json::json!([])),
        ("grimoirecss.dryCandidates", serde_json::json!([])),
        ("grimoirecss.refs", serde_json::json!(["display:flex"])),
        ("grimoirecss.explain", serde_json::json!(["display:flex"])),
        (
            "grimoirecss.stats",
            serde_json::json!([{"token":"display:flex"}]),
        ),
    ];

    for (i, (command, arguments)) in cases.iter().enumerate() {
        let id = 2000 + i as i64;
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "workspace/executeCommand",
            "params": {
                "command": command,
                "arguments": arguments
            }
        });
        stdin.write_all(&lsp_message(&req)).await.unwrap();
        let resp = read_response_by_id(&mut stdout, id).await;
        assert!(resp.get("error").is_some(), "expected error for {command}");
        let code = resp["error"]["code"].as_i64();
        assert!(
            matches!(code, Some(-32002) | Some(-32602)),
            "unexpected error code for {command}: {code:?}"
        );
        let msg = resp["error"]["message"].as_str().unwrap_or("");
        assert!(
            msg.contains("initialized") || msg.contains("workspace root"),
            "unexpected error message for {command}: {msg}"
        );
    }

    // Send exit; don't block the test if the server doesn't terminate immediately.
    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();
    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

#[tokio::test]
async fn lsp_stdio_execute_command_missing_config_is_internal_error() {
    let repo = write_repo_without_config_for_lsp();
    let exe = env!("CARGO_BIN_EXE_grimoire_css_lsp");

    let mut child = Command::new(exe)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    let root_uri = Url::from_directory_path(repo.path()).expect("workspace URI");

    let init = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "rootUri": root_uri,
            "capabilities": {}
        }
    });
    stdin.write_all(&lsp_message(&init)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 1).await;

    // Commands that are expected to require a repo config.
    let cases: &[(&str, Value)] = &[
        ("grimoirecss.listScrolls", serde_json::json!([])),
        ("grimoirecss.listVars", serde_json::json!([])),
        ("grimoirecss.index", serde_json::json!([50])),
        ("grimoirecss.lint", serde_json::json!([true])),
        ("grimoirecss.configSummary", serde_json::json!([true])),
        ("grimoirecss.dryCandidates", serde_json::json!([2, 2, true])),
        (
            "grimoirecss.refs",
            serde_json::json!(["display:flex", true]),
        ),
        (
            "grimoirecss.stats",
            serde_json::json!([{"token":"display:flex","silent": true}]),
        ),
    ];

    for (i, (command, arguments)) in cases.iter().enumerate() {
        let id = 3000 + i as i64;
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "workspace/executeCommand",
            "params": {
                "command": command,
                "arguments": arguments
            }
        });
        stdin.write_all(&lsp_message(&req)).await.unwrap();
        let resp = read_response_by_id(&mut stdout, id).await;

        assert!(resp.get("error").is_some(), "expected error for {command}");
        assert_eq!(resp["error"]["code"].as_i64(), Some(-32603));

        // The server includes the underlying error string in `error.data.error`.
        let underlying = resp["error"]["data"]["error"].as_str().unwrap_or("");
        assert!(
            !underlying.is_empty(),
            "expected error.data.error for {command}"
        );
        assert!(
            underlying.contains("config")
                || underlying.contains("grimoire")
                || underlying.contains("No such file")
                || underlying.contains("os error"),
            "unexpected underlying error for {command}: {underlying}"
        );
    }

    let shutdown = serde_json::json!({"jsonrpc":"2.0","id": 2, "method":"shutdown","params": null});
    stdin.write_all(&lsp_message(&shutdown)).await.unwrap();
    let _ = read_response_by_id(&mut stdout, 2).await;

    let exit = serde_json::json!({"jsonrpc":"2.0","method":"exit","params": null});
    stdin.write_all(&lsp_message(&exit)).await.unwrap();

    let _ = timeout(Duration::from_secs(2), child.wait()).await;
}

async fn tooling_command(
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut tokio::process::ChildStdout,
    id: i64,
    name: &str,
    args: Value,
) -> Value {
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","id":id,"method":"workspace/executeCommand","params":{"command":format!("grimoirecss.{name}"),"arguments":args}}))).await.unwrap();
    let response = read_response_by_id(stdout, id).await;
    assert!(response.get("error").is_none(), "{response}");
    response["result"].clone()
}
#[tokio::test]
async fn shared_tooling_stdio_uses_unsaved_core_ranges_versions_and_config_model() {
    let root = write_repo_for_lsp();
    let file = root.path().join("src/index.html");
    let other = root.path().join("src/other.html");
    std::fs::write(&file, "<x class=\"color:red box\">").unwrap();
    std::fs::write(&other, "<x class=\"color:red box\">").unwrap();
    let config = root.path().join("grimoire/config/grimoire.config.json");
    std::fs::write(&config,serde_json::to_vec(&serde_json::json!({"projects":[{"projectName":"main","inputPaths":["src/**/*.html"], "output": "dist/styles.css"}],"scrolls":[{"name":"box","spells":["height:1px"]}]})).unwrap()).unwrap();
    let uri = Url::from_file_path(&file).unwrap();
    let config_uri = Url::from_file_path(&config).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_grimoire_css_lsp"))
        .current_dir(root.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"rootUri":Url::from_directory_path(root.path()).unwrap(),"capabilities":{}}}))).await.unwrap();
    let initialized = read_response_by_id(&mut stdout, 1).await;
    assert!(
        initialized["result"]["capabilities"]["executeCommandProvider"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "grimoirecss.tokenAt")
    );
    stdin
        .write_all(&lsp_message(
            &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        ))
        .await
        .unwrap();
    // A real client must answer the server's dynamic registration request.
    loop {
        let message = timeout(Duration::from_secs(3), read_one_lsp_message(&mut stdout))
            .await
            .unwrap();
        if message["method"] == "client/registerCapability" {
            stdin
                .write_all(&lsp_message(
                    &serde_json::json!({"jsonrpc":"2.0","id":message["id"],"result":null}),
                ))
                .await
                .unwrap();
            break;
        }
    }
    let text = "🧙 <x class=\"width:calc(100%_-_2px) box\">";
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"html","version":10,"text":text}}}))).await.unwrap();
    let token = tooling_command(
        &mut stdin,
        &mut stdout,
        2,
        "tokenAt",
        serde_json::json!([{"uri":uri,"position":{"line":0,"character":23},"version":10}]),
    )
    .await;
    assert_eq!(token["token"], "width:calc(100%_-_2px)");
    assert_eq!(token["version"], 10);
    assert_eq!(
        token["range"],
        serde_json::json!({"start":{"line":0,"character":13},"end":{"line":0,"character":35}})
    );
    let ranges = tooling_command(
        &mut stdin,
        &mut stdout,
        3,
        "documentSpells",
        serde_json::json!([{"uri":uri}]),
    )
    .await;
    assert_eq!(ranges.as_array().unwrap().len(), 2);
    assert_eq!(ranges[0], token["range"]);
    let dry = tooling_command(
        &mut stdin,
        &mut stdout,
        14,
        "dryCandidates",
        serde_json::json!([2, 1, true]),
    )
    .await;
    assert_eq!(dry["candidates"].as_array().unwrap().len(), 1);
    assert_eq!(dry["candidates"][0]["tokens"], serde_json::json!(["box"]));
    assert_eq!(dry["candidates"][0]["support"], 2);

    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","id":4,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":23}}}))).await.unwrap();
    let hover = read_response_by_id(&mut stdout, 4).await;
    assert!(hover.get("error").is_none(), "{hover}");
    assert_eq!(hover["result"]["range"], token["range"]);
    for (version, text) in [
        (11, "🧙 <x class=\"color:blue box\">"),
        (10, "color:pink"),
        (11, "color:pink"),
    ] {
        stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":text}]}}))).await.unwrap();
    }
    let refs = tooling_command(
        &mut stdin,
        &mut stdout,
        5,
        "refs",
        serde_json::json!(["color:blue", true]),
    )
    .await;
    assert_eq!(refs["results"][0]["refs"].as_array().unwrap().len(), 1);
    assert_eq!(
        refs["results"][0]["refs"][0]["occurrence"]["byte_offset"],
        15
    );
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","id":6,"method":"textDocument/references","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":25},"context":{"includeDeclaration":false}}}))).await.unwrap();
    let refs = read_response_by_id(&mut stdout, 6).await;
    let refs = refs["result"].as_array().expect("project references");
    assert_eq!(refs.len(), 2);
    let unsaved = refs
        .iter()
        .find(|location| location["uri"] == uri.as_str())
        .unwrap();
    assert_eq!(
        unsaved["range"],
        serde_json::json!({"start":{"line":0,"character":24},"end":{"line":0,"character":27}})
    );
    let config_text = r#"{"🧙":"color:\u0072ed","projects":[{"projectName":"main","inputPaths":["src/**/*.html"], "output": "dist/styles.css"}],"scrolls":[{"name":"box","spells":["height:1px"]}]}"#;
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":config_uri,"languageId":"json","version":1,"text":config_text}}}))).await.unwrap();
    let config_token = tooling_command(
        &mut stdin,
        &mut stdout,
        7,
        "tokenAt",
        serde_json::json!([{"uri":config_uri,"position":{"line":0,"character":11},"version":1}]),
    )
    .await;
    assert_eq!(config_token["token"], "color:red");
    assert_eq!(
        config_token["range"],
        serde_json::json!({"start":{"line":0,"character":7},"end":{"line":0,"character":21}})
    );
    let index = tooling_command(
        &mut stdin,
        &mut stdout,
        8,
        "index",
        serde_json::json!([0, true]),
    )
    .await;
    assert_eq!(
        index["files_scanned"], 2,
        "open config is not a source file"
    );
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}))).await.unwrap();
    let refs = tooling_command(
        &mut stdin,
        &mut stdout,
        9,
        "refs",
        serde_json::json!(["color:blue", true]),
    )
    .await;
    assert!(refs["results"].as_array().unwrap().is_empty());
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"html","version":1,"text":"\"color:green\""}}}))).await.unwrap();
    let token = tooling_command(
        &mut stdin,
        &mut stdout,
        10,
        "tokenAt",
        serde_json::json!([{"uri":uri,"position":{"line":0,"character":3},"version":1}]),
    )
    .await;
    assert_eq!(token["token"], "color:green");
    // Old-version requests may finish before the edit, or be cancelled. They may
    // never adopt the new spelling and present it as editor version 1.
    for id in 20..60 {
        stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","id":id,"method":"workspace/executeCommand","params":{"command":"grimoirecss.tokenAt","arguments":[{"uri":uri,"position":{"line":0,"character":3},"version":1}]}}))).await.unwrap();
    }
    stdin.write_all(&lsp_message(&serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"\"color:purple\""}]}}))).await.unwrap();
    let mut replies = std::collections::HashSet::new();
    while replies.len() < 40 {
        let response = timeout(Duration::from_secs(3), read_one_lsp_message(&mut stdout))
            .await
            .unwrap();
        if let Some(id) = response.get("id").and_then(Value::as_i64)
            && (20..60).contains(&id)
        {
            assert!(replies.insert(id));
            if let Some(error) = response.get("error") {
                assert!(
                    error["code"] == -32800 || error["message"] == "server_busy",
                    "{response}"
                );
            } else {
                assert_eq!(response["result"]["version"], 1);
                assert_eq!(response["result"]["token"], "color:green");
            }
        }
    }
    let fresh = tooling_command(
        &mut stdin,
        &mut stdout,
        60,
        "tokenAt",
        serde_json::json!([{"uri":uri,"position":{"line":0,"character":3},"version":2}]),
    )
    .await;
    assert_eq!(fresh["token"], "color:purple");
    stdin
        .write_all(&lsp_message(
            &serde_json::json!({"jsonrpc":"2.0","id":61,"method":"shutdown"}),
        ))
        .await
        .unwrap();
    let shutdown = read_response_by_id(&mut stdout, 61).await;
    assert!(shutdown.get("error").is_none(), "{shutdown}");
    stdin
        .write_all(&lsp_message(
            &serde_json::json!({"jsonrpc":"2.0","method":"exit"}),
        ))
        .await
        .unwrap();
    drop(stdin);
    assert!(
        timeout(Duration::from_secs(3), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}
