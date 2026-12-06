use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use tempfile::TempDir;

const EXPECTED_TOOLS: [&str; 16] = [
    "godot_launch",
    "godot_list_sessions",
    "godot_reload",
    "godot_stop",
    "godot_get_ui_tree",
    "godot_audit_layout",
    "godot_screenshot",
    "godot_get_logs",
    "godot_click",
    "godot_type",
    "godot_key",
    "godot_scroll",
    "godot_drag",
    "godot_wait_until",
    "godot_get_property",
    "godot_call",
];

fn fixture_project_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample_ui")
}

fn binary_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(name).is_file())
}

fn has_godot_available() -> bool {
    godot_runtime_mcp::resolve_godot_executable(
        None,
        std::env::var("GODOT_RUNTIME_MCP_GODOT").ok().as_deref(),
        None,
    )
    .is_ok()
}

struct McpTestClient {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<String>,
    _config_dir: TempDir,
}

impl McpTestClient {
    fn spawn() -> Self {
        let config_dir = TempDir::new().expect("create temp config dir");
        let bin = env!("CARGO_BIN_EXE_godot-runtime-mcp");
        let mut child = Command::new(bin)
            .arg("serve")
            .env("XDG_CONFIG_HOME", config_dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn godot-runtime-mcp serve");

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout: ChildStdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            child,
            stdin: Some(stdin),
            rx,
            _config_dir: config_dir,
        }
    }

    fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{line}").expect("write line to stdin");
        stdin.flush().expect("flush stdin");
    }

    fn send_json(&mut self, msg: &Value) {
        let serialized = serde_json::to_string(msg).expect("serialize JSON-RPC message");
        self.send_raw(&serialized);
    }

    fn recv_json(&self, timeout: Duration) -> Value {
        let line = self
            .rx
            .recv_timeout(timeout)
            .expect("expected JSON-RPC response on stdout before timeout");
        serde_json::from_str(&line).unwrap_or_else(|e| {
            panic!("stdout line was not valid JSON-RPC ({e}): {line:?}");
        })
    }

    fn drop_stdin(&mut self) {
        drop(self.stdin.take());
    }

    fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait().expect("try_wait child") {
                Some(status) => return status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        panic!("serve process did not exit within {timeout:?}");
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

impl Drop for McpTestClient {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
fn assert_pid_dead(pid: u32) {
    let raw_pid = pid as i32;
    assert!(raw_pid > 0, "expected positive pid");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        // Safety: signal 0 probes process existence without sending a signal.
        let pid_rc = unsafe { libc::kill(raw_pid, 0) };
        let pid_err = std::io::Error::last_os_error().raw_os_error();
        // Safety: signal 0 probes process group existence without sending a signal.
        let pgid_rc = unsafe { libc::kill(-raw_pid, 0) };
        let pgid_err = std::io::Error::last_os_error().raw_os_error();

        if pid_rc == -1
            && pid_err == Some(libc::ESRCH)
            && pgid_rc == -1
            && pgid_err == Some(libc::ESRCH)
        {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "Godot process/group {raw_pid} still alive (pid_rc={pid_rc}, pid_err={pid_err:?}, pgid_rc={pgid_rc}, pgid_err={pgid_err:?})"
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn test_mcp_initialize_and_list_all_16_tools() {
    let mut client = McpTestClient::spawn();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "integration-test", "version": "0.1.0" }
        }
    }));

    let init_resp = client.recv_json(Duration::from_secs(5));
    assert_eq!(init_resp["jsonrpc"], "2.0");
    assert_eq!(init_resp["id"], 1);
    assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(
        init_resp["result"]["serverInfo"]["name"],
        "godot-runtime-mcp"
    );
    assert!(init_resp["result"]["serverInfo"]["version"].is_string());
    assert!(init_resp["result"]["capabilities"]["tools"].is_object());

    // Notification without id must not emit any response.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "ping"
    }));
    let ping_resp = client.recv_json(Duration::from_secs(5));
    assert_eq!(ping_resp["id"], 2);
    assert_eq!(ping_resp["result"], json!({}));

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/list",
        "params": {}
    }));
    let list_resp = client.recv_json(Duration::from_secs(5));
    assert_eq!(list_resp["id"], 3);

    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools/list result.tools must be an array");
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool["name"].as_str().expect("tool name must be string");
        assert!(
            tool["description"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false),
            "tool {name} missing description"
        );
        assert_eq!(
            tool["inputSchema"]["type"], "object",
            "tool {name} inputSchema.type must be object"
        );
        names.insert(name.to_string());
    }

    let expected: BTreeSet<String> = EXPECTED_TOOLS.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(names, expected, "tool list mismatch");

    client.drop_stdin();
    let status = client.wait_exit(Duration::from_secs(5));
    assert!(status.success(), "serve exited with non-zero: {status}");
}

#[test]
fn test_mcp_error_reporting_and_protocol_edge_cases() {
    let mut client = McpTestClient::spawn();

    // Unsupported protocol version falls back to 2025-03-26; supported 2024-11-05 is echoed.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "initialize",
        "params": { "protocolVersion": "2024-11-05" }
    }));
    let init_old = client.recv_json(Duration::from_secs(5));
    assert_eq!(init_old["result"]["protocolVersion"], "2024-11-05");

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "initialize",
        "params": { "protocolVersion": "1999-01-01" }
    }));
    let init_fallback = client.recv_json(Duration::from_secs(5));
    assert_eq!(init_fallback["result"]["protocolVersion"], "2025-03-26");

    // Malformed JSON returns -32700 and keeps server alive.
    client.send_raw("{not-json");
    let parse_err = client.recv_json(Duration::from_secs(5));
    assert_eq!(parse_err["error"]["code"], -32700);

    // Unknown method returns -32601.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "resources/list"
    }));
    let method_err = client.recv_json(Duration::from_secs(5));
    assert_eq!(method_err["id"], 12);
    assert_eq!(method_err["error"]["code"], -32601);

    // Unknown tool returns structured isError: true.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "tools/call",
        "params": { "name": "godot_nonexistent", "arguments": {} }
    }));
    let unknown_tool = client.recv_json(Duration::from_secs(5));
    assert_eq!(unknown_tool["id"], 13);
    assert_eq!(unknown_tool["result"]["isError"], true);
    let err_payload: Value = serde_json::from_str(
        unknown_tool["result"]["content"][0]["text"]
            .as_str()
            .expect("text content"),
    )
    .expect("structured JSON error");
    assert_eq!(err_payload["error"], "unknown_tool");

    // Calling session tool without active session returns structured session_not_found error.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "tools/call",
        "params": { "name": "godot_get_ui_tree", "arguments": {} }
    }));
    let no_session = client.recv_json(Duration::from_secs(5));
    assert_eq!(no_session["id"], 14);
    assert_eq!(no_session["result"]["isError"], true);
    let no_sess_payload: Value = serde_json::from_str(
        no_session["result"]["content"][0]["text"]
            .as_str()
            .expect("text content"),
    )
    .expect("structured JSON error");
    assert_eq!(no_sess_payload["error"], "session_not_found");

    // Invalid params on godot_launch returns structured invalid_params error.
    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 15,
        "method": "tools/call",
        "params": { "name": "godot_launch", "arguments": {} }
    }));
    let bad_params = client.recv_json(Duration::from_secs(5));
    assert_eq!(bad_params["id"], 15);
    assert_eq!(bad_params["result"]["isError"], true);
    let bad_params_payload: Value = serde_json::from_str(
        bad_params["result"]["content"][0]["text"]
            .as_str()
            .expect("text content"),
    )
    .expect("structured JSON error");
    assert_eq!(bad_params_payload["error"], "invalid_params");

    client.drop_stdin();
    let status = client.wait_exit(Duration::from_secs(5));
    assert!(status.success());
}

#[test]
fn test_mcp_serve_rejects_malformed_config_on_stderr() {
    let config_dir = TempDir::new().expect("temp dir");
    let cfg_subdir = config_dir.path().join("godot-runtime-mcp");
    std::fs::create_dir_all(&cfg_subdir).expect("create config dir");
    std::fs::write(cfg_subdir.join("config.toml"), "not = [valid toml").expect("write bad toml");

    let output = Command::new(env!("CARGO_BIN_EXE_godot-runtime-mcp"))
        .arg("serve")
        .env("XDG_CONFIG_HOME", config_dir.path())
        .stdin(Stdio::null())
        .output()
        .expect("run serve with malformed config");

    assert!(!output.status.success());
    assert!(
        output.stdout.is_empty(),
        "stdout must stay empty on startup error, got: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("config") || stderr.contains("parse"),
        "expected config error on stderr, got: {stderr}"
    );
}

#[test]
fn test_mcp_launch_screenshot_and_eof_cleanup() {
    if !has_godot_available() {
        eprintln!("skipping live MCP test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live MCP test: neither weston nor Xvfb found in PATH");
        return;
    }

    let mut client = McpTestClient::spawn();

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "e2e-test", "version": "0.1.0" }
        }
    }));
    let init_resp = client.recv_json(Duration::from_secs(5));
    assert_eq!(init_resp["id"], 1);

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "godot_launch",
            "arguments": {
                "project_path": fixture_project_path(),
                "auto_import": true,
                "resolution": "1280x720",
                "launch_timeout_ms": 30000
            }
        }
    }));

    let launch_resp = client.recv_json(Duration::from_secs(35));
    assert_eq!(launch_resp["id"], 2);
    assert_eq!(
        launch_resp["result"]["isError"], false,
        "godot_launch failed: {launch_resp}"
    );
    let launch_info: Value = serde_json::from_str(
        launch_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("launch text content"),
    )
    .expect("launch JSON");
    assert_eq!(launch_info["evidence_class"], "observed");
    let pid = launch_info["pid"].as_u64().expect("pid u64") as u32;
    assert!(pid > 0, "expected positive Godot PID");

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "godot_get_ui_tree",
            "arguments": {}
        }
    }));
    let tree_resp = client.recv_json(Duration::from_secs(10));
    assert_eq!(tree_resp["id"], 3);
    assert_eq!(tree_resp["result"]["isError"], false);
    let tree_json: Value = serde_json::from_str(
        tree_resp["result"]["content"][0]["text"]
            .as_str()
            .expect("ui tree text"),
    )
    .expect("ui tree JSON");
    assert_eq!(tree_json["evidence_class"], "observed");
    assert!(tree_json["tree"].is_object());

    client.send_json(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "godot_screenshot",
            "arguments": {
                "inline_image": true
            }
        }
    }));
    let shot_resp = client.recv_json(Duration::from_secs(15));
    assert_eq!(shot_resp["id"], 4);
    assert_eq!(
        shot_resp["result"]["isError"], false,
        "godot_screenshot failed: {shot_resp}"
    );
    let contents = shot_resp["result"]["content"]
        .as_array()
        .expect("screenshot content array");
    assert_eq!(contents.len(), 2, "expected text + image content blocks");

    let shot_meta: Value =
        serde_json::from_str(contents[0]["text"].as_str().expect("shot text")).expect("shot JSON");
    assert_eq!(shot_meta["evidence_class"], "observed");
    assert_eq!(shot_meta["session_mutated"], false);
    let shot_path = shot_meta["path"].as_str().expect("shot path");
    assert!(
        PathBuf::from(shot_path).is_file(),
        "screenshot path should exist on disk before EOF cleanup: {shot_path}"
    );
    let img_size = shot_meta["image_size"].as_array().expect("image_size");
    assert_eq!(img_size, &vec![json!(1280), json!(720)]);

    assert_eq!(contents[1]["type"], "image");
    assert_eq!(contents[1]["mimeType"], "image/png");
    let b64 = contents[1]["data"].as_str().expect("image base64 data");
    let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .expect("valid base64 image");
    assert!(
        png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "decoded bytes must be a valid PNG"
    );
    let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut raw = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut raw).expect("valid PNG frame");
    assert_eq!((info.width, info.height), (1280, 720));

    // Review Focus #4: drop stdin abruptly without calling godot_stop!
    client.drop_stdin();
    let status = client.wait_exit(Duration::from_secs(5));
    assert!(
        status.success(),
        "serve should exit cleanly on stdin EOF, got: {status}"
    );

    #[cfg(unix)]
    assert_pid_dead(pid);
}

#[tokio::test]
async fn test_mcp_wait_until_timeout_exceeding_command_timeout_preserves_session() {
    if !has_godot_available() {
        eprintln!("skipping live wait_until test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live wait_until test: neither weston nor Xvfb found in PATH");
        return;
    }

    let cfg = godot_runtime_mcp::config::AppConfig {
        session: godot_runtime_mcp::config::SessionConfig {
            command_timeout_ms: 500,
            ..Default::default()
        },
        ..Default::default()
    };
    let manager = godot_runtime_mcp::session::SessionManager::new(Some(cfg));

    let launch_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_launch",
        json!({
            "project_path": fixture_project_path(),
            "auto_import": true,
            "resolution": "1280x720",
            "launch_timeout_ms": 30000
        }),
    )
    .await;
    assert!(!launch_out.is_error, "launch failed: {launch_out:?}");

    // timeout_ms (800) > command_timeout_ms (500): must return bridge ERR_WAIT_TIMEOUT (-32020)
    // rather than killing the session via outer RPC timeout.
    let wait_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_wait_until",
        json!({
            "condition": "node_exists",
            "node_path": "/root/DoesNotExistAtAll",
            "timeout_ms": 800
        }),
    )
    .await;
    assert!(wait_out.is_error, "wait_until should return timeout error");
    let wait_err: Value = serde_json::from_str(
        wait_out.content[0]["text"]
            .as_str()
            .expect("error text content"),
    )
    .expect("structured JSON error");
    assert_eq!(wait_err["error"], "bridge_rpc_error");
    assert_eq!(wait_err["rpc_code"], -32020);

    // Verify session is still alive and responsive after the wait timeout.
    let sessions = manager.list_sessions().await;
    assert_eq!(
        sessions.len(),
        1,
        "session must stay alive after wait_until timeout"
    );

    let tree_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_get_ui_tree", json!({})).await;
    assert!(
        !tree_out.is_error,
        "session should still respond after wait_until timeout: {tree_out:?}"
    );

    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}
