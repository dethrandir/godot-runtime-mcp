use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use tempfile::TempDir;

const EXPECTED_TOOLS: [&str; 22] = [
    "godot_launch",
    "godot_list_sessions",
    "godot_reload",
    "godot_resize",
    "godot_stop",
    "godot_get_ui_tree",
    "godot_get_scene_tree",
    "godot_audit_layout",
    "godot_screenshot",
    "godot_inspect_3d",
    "godot_record_video",
    "godot_get_logs",
    "godot_get_metrics",
    "godot_click",
    "godot_hover",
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
fn test_mcp_initialize_and_list_all_22_tools() {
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

fn collect_control_names(node: &Value, out: &mut Vec<String>) {
    if node.get("screen_rect").is_some() {
        if let Some(name) = node["name"].as_str() {
            out.push(name.to_string());
        }
    }
    if let Some(children) = node["children"].as_array() {
        for child in children {
            collect_control_names(child, out);
        }
    }
}

fn parse_tool_json(out: &godot_runtime_mcp::mcp::ToolCallOutput) -> Value {
    serde_json::from_str(
        out.content[0]["text"]
            .as_str()
            .expect("tool output text content"),
    )
    .expect("valid tool JSON payload")
}

#[tokio::test]
async fn test_mcp_hover_ui_tree_filters_and_property_equals() {
    if !has_godot_available() {
        eprintln!("skipping live hover/ui_tree/property_equals test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!(
            "skipping live hover/ui_tree/property_equals test: neither weston nor Xvfb found in PATH"
        );
        return;
    }

    let manager = godot_runtime_mcp::session::SessionManager::new(None);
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

    // 1. Hover ActionButton -> increments hover_count and returns evidence_class: gui_input.
    let hover_action_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_hover",
        json!({ "node_path": "%ActionButton" }),
    )
    .await;
    assert!(
        !hover_action_out.is_error,
        "godot_hover on %ActionButton failed: {hover_action_out:?}"
    );
    let hover_action_val = parse_tool_json(&hover_action_out);
    assert_eq!(hover_action_val["evidence_class"], "gui_input");
    assert_eq!(
        hover_action_val["resolved_node_path"],
        "/root/Main/MainLayout/ActionButton"
    );
    assert_eq!(hover_action_val["parked"], false);
    assert_eq!(
        hover_action_val["hovered_screen_pos"]
            .as_array()
            .expect("hovered_screen_pos array")
            .len(),
        2
    );

    let hover_count_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_property",
        json!({ "node_path": "/root/Main", "property": "hover_count" }),
    )
    .await;
    assert!(
        !hover_count_out.is_error,
        "godot_get_property hover_count failed: {hover_count_out:?}"
    );
    let hover_count_val = parse_tool_json(&hover_count_out);
    assert!(
        hover_count_val["value"].as_i64().unwrap_or(0) >= 1,
        "expected hover_count >= 1, got {hover_count_val}"
    );

    // 2. Hover DisabledButton -> succeeds (does not return ERR_DISABLED).
    let hover_disabled_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_hover",
        json!({ "node_path": "/root/Main/MainLayout/DisabledButton" }),
    )
    .await;
    assert!(
        !hover_disabled_out.is_error,
        "godot_hover on DisabledButton failed: {hover_disabled_out:?}"
    );
    let hover_disabled_val = parse_tool_json(&hover_disabled_out);
    assert_eq!(hover_disabled_val["evidence_class"], "gui_input");
    assert_eq!(hover_disabled_val["parked"], false);
    assert_eq!(
        hover_disabled_val["hovered_screen_pos"]
            .as_array()
            .expect("hovered_screen_pos array")
            .len(),
        2
    );

    // 3. Hover with park: true -> parked: true and hovered_screen_pos == [0.0, 0.0].
    let hover_park_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_hover", json!({ "park": true }))
            .await;
    assert!(
        !hover_park_out.is_error,
        "godot_hover park failed: {hover_park_out:?}"
    );
    let hover_park_val = parse_tool_json(&hover_park_out);
    assert_eq!(hover_park_val["parked"], true);
    assert_eq!(hover_park_val["hovered_screen_pos"], json!([0.0, 0.0]));
    assert_eq!(hover_park_val["evidence_class"], "gui_input");

    // 4. UI tree filters: text_filter, name_filter, max_nodes.
    let tree_text_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_ui_tree",
        json!({ "text_filter": "increment" }),
    )
    .await;
    assert!(
        !tree_text_out.is_error,
        "godot_get_ui_tree text_filter failed: {tree_text_out:?}"
    );
    let tree_text_val = parse_tool_json(&tree_text_out);
    assert_eq!(tree_text_val["truncated"], false);
    let mut text_names = Vec::new();
    collect_control_names(&tree_text_val["tree"], &mut text_names);
    assert_eq!(text_names, vec!["ActionButton".to_string()]);

    let tree_name_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_ui_tree",
        json!({ "name_filter": "Dup" }),
    )
    .await;
    assert!(
        !tree_name_out.is_error,
        "godot_get_ui_tree name_filter failed: {tree_name_out:?}"
    );
    let tree_name_val = parse_tool_json(&tree_name_out);
    assert_eq!(tree_name_val["truncated"], false);
    let mut dup_names = Vec::new();
    collect_control_names(&tree_name_val["tree"], &mut dup_names);
    assert!(
        dup_names.contains(&"DupFirst".to_string()) && dup_names.contains(&"DupSecond".to_string()),
        "expected DupFirst and DupSecond in {dup_names:?}"
    );

    let tree_max_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_ui_tree",
        json!({ "max_nodes": 2 }),
    )
    .await;
    assert!(
        !tree_max_out.is_error,
        "godot_get_ui_tree max_nodes failed: {tree_max_out:?}"
    );
    let tree_max_val = parse_tool_json(&tree_max_out);
    assert_eq!(tree_max_val["truncated"], true);
    let mut max_names = Vec::new();
    collect_control_names(&tree_max_val["tree"], &mut max_names);
    assert!(
        max_names.len() <= 2,
        "expected at most 2 control nodes, got {}: {max_names:?}",
        max_names.len()
    );

    // 5. Click ActionButton + wait_until property_equals (exact, float tolerance, and timeout -32020).
    let click_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_click",
        json!({ "node_path": "%ActionButton" }),
    )
    .await;
    assert!(!click_out.is_error, "godot_click failed: {click_out:?}");

    let wait_text_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_wait_until",
        json!({
            "condition": "property_equals",
            "node_path": "/root/Main/MainLayout/StatusLabel",
            "property": "text",
            "value": "Count: 1"
        }),
    )
    .await;
    assert!(
        !wait_text_out.is_error,
        "godot_wait_until property_equals text failed: {wait_text_out:?}"
    );
    let wait_text_val = parse_tool_json(&wait_text_out);
    assert_eq!(wait_text_val["satisfied"], true);
    assert_eq!(wait_text_val["evidence_class"], "observed");

    let wait_alpha_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_wait_until",
        json!({
            "condition": "property_equals",
            "node_path": "/root/Main/MainLayout/StatusLabel",
            "property": "modulate.a",
            "value": 1.0,
            "tolerance": 0.01
        }),
    )
    .await;
    assert!(
        !wait_alpha_out.is_error,
        "godot_wait_until property_equals modulate.a failed: {wait_alpha_out:?}"
    );

    let wait_timeout_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_wait_until",
        json!({
            "condition": "property_equals",
            "node_path": "/root/Main/MainLayout/StatusLabel",
            "property": "text",
            "value": "Never",
            "timeout_ms": 400
        }),
    )
    .await;
    assert!(
        wait_timeout_out.is_error,
        "property_equals with impossible value must timeout"
    );
    let wait_err = parse_tool_json(&wait_timeout_out);
    assert_eq!(wait_err["error"], "bridge_rpc_error");
    assert_eq!(wait_err["rpc_code"], -32020);

    // Session must remain alive, unmutated, and free of bridge script warnings/errors.
    let sessions = manager.list_sessions().await;
    assert_eq!(sessions.len(), 1);
    assert!(
        !sessions[0].session_mutated,
        "hover, get_ui_tree, click, and wait_until must not set session_mutated"
    );
    let logs_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_logs",
        json!({ "level": "warnings" }),
    )
    .await;
    assert!(!logs_out.is_error, "godot_get_logs failed: {logs_out:?}");
    let logs_val = parse_tool_json(&logs_out);
    if let Some(entries) = logs_val["entries"].as_array() {
        for entry in entries {
            let text = entry["text"].as_str().unwrap_or("");
            assert!(
                !text.contains("mcp_bridge.gd") && !text.contains("main.gd"),
                "unexpected Godot warning/error from bridge or fixture script: {text}"
            );
        }
    }
    let check_tree_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_get_ui_tree", json!({})).await;
    assert!(
        !check_tree_out.is_error,
        "session must remain responsive after property_equals timeout: {check_tree_out:?}"
    );

    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}

#[tokio::test]
async fn test_mcp_resize_updates_session_and_screenshot_dimensions() {
    if !has_godot_available() {
        eprintln!("skipping live resize test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live resize test: neither weston nor Xvfb found in PATH");
        return;
    }

    let manager = godot_runtime_mcp::session::SessionManager::new(None);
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

    // 2. Resize via resolution string "800x600".
    let resize_800_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_resize",
        json!({ "resolution": "800x600" }),
    )
    .await;
    assert!(
        !resize_800_out.is_error,
        "godot_resize 800x600 failed: {resize_800_out:?}"
    );
    let resize_800_val = parse_tool_json(&resize_800_out);
    assert_eq!(resize_800_val["requested_size"], json!([800, 600]));
    assert_eq!(resize_800_val["window_size"], json!([800, 600]));
    assert_eq!(resize_800_val["evidence_class"], "observed");

    // 3. Verify godot_list_sessions reflects the resized window_size, resolution, and session_mutated == false.
    let list_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_list_sessions", json!({})).await;
    assert!(
        !list_out.is_error,
        "godot_list_sessions failed: {list_out:?}"
    );
    let list_val = parse_tool_json(&list_out);
    let sessions = list_val["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["window_size"], json!([800, 600]));
    assert_eq!(sessions[0]["resolution"], "800x600");
    assert_eq!(sessions[0]["session_mutated"], false);

    // 4. Screenshot reflects 800x600.
    let shot_800_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_screenshot",
        json!({ "inline_image": false }),
    )
    .await;
    assert!(
        !shot_800_out.is_error,
        "godot_screenshot 800x600 failed: {shot_800_out:?}"
    );
    let shot_800_val = parse_tool_json(&shot_800_out);
    assert_eq!(shot_800_val["image_size"], json!([800, 600]));

    // 5. Resize back to 1280x720 via explicit width & height.
    let resize_1280_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_resize",
        json!({ "width": 1280, "height": 720 }),
    )
    .await;
    assert!(
        !resize_1280_out.is_error,
        "godot_resize 1280x720 failed: {resize_1280_out:?}"
    );
    let resize_1280_val = parse_tool_json(&resize_1280_out);
    assert_eq!(resize_1280_val["requested_size"], json!([1280, 720]));
    assert_eq!(resize_1280_val["window_size"], json!([1280, 720]));
    assert_eq!(resize_1280_val["evidence_class"], "observed");

    let shot_1280_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_screenshot",
        json!({ "inline_image": false }),
    )
    .await;
    assert!(
        !shot_1280_out.is_error,
        "godot_screenshot 1280x720 failed: {shot_1280_out:?}"
    );
    let shot_1280_val = parse_tool_json(&shot_1280_out);
    assert_eq!(shot_1280_val["image_size"], json!([1280, 720]));

    // Verify no bridge or fixture script warnings/errors were logged.
    let logs_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_logs",
        json!({ "level": "warnings" }),
    )
    .await;
    assert!(!logs_out.is_error, "godot_get_logs failed: {logs_out:?}");
    let logs_val = parse_tool_json(&logs_out);
    if let Some(entries) = logs_val["entries"].as_array() {
        for entry in entries {
            let text = entry["text"].as_str().unwrap_or("");
            assert!(
                !text.contains("mcp_bridge.gd") && !text.contains("main.gd"),
                "unexpected Godot warning/error from bridge or fixture script: {text}"
            );
        }
    }

    // 6. Stop session cleanly.
    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}

#[tokio::test]
async fn test_mcp_get_metrics_samples_live_frames() {
    if !has_godot_available() {
        eprintln!("skipping live metrics test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live metrics test: neither weston nor Xvfb found in PATH");
        return;
    }

    let manager = godot_runtime_mcp::session::SessionManager::new(None);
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

    let metrics_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_metrics",
        json!({ "frames": 10 }),
    )
    .await;
    assert!(
        !metrics_out.is_error,
        "godot_get_metrics failed: {metrics_out:?}"
    );
    let metrics = parse_tool_json(&metrics_out);
    assert_eq!(metrics["frames_sampled"], 10);
    assert!(
        metrics["elapsed_ms"].as_f64().unwrap_or(0.0) > 0.0,
        "elapsed_ms should be > 0: {metrics}"
    );
    let avg_ft = metrics["frame_time_ms"]["avg"].as_f64().unwrap_or(0.0);
    let p50_ft = metrics["frame_time_ms"]["p50"].as_f64().unwrap_or(0.0);
    let p95_ft = metrics["frame_time_ms"]["p95"].as_f64().unwrap_or(0.0);
    let max_ft = metrics["frame_time_ms"]["max"].as_f64().unwrap_or(0.0);
    assert!(avg_ft > 0.0, "frame_time_ms.avg should be > 0: {metrics}");
    assert!(
        p95_ft >= p50_ft,
        "frame_time_ms.p95 ({p95_ft}) should be >= p50 ({p50_ft}): {metrics}"
    );
    assert!(
        max_ft >= p95_ft,
        "frame_time_ms.max ({max_ft}) should be >= p95 ({p95_ft}): {metrics}"
    );
    let avg_fps = metrics["fps"]["avg"].as_f64().unwrap_or(0.0);
    let min_fps = metrics["fps"]["min"].as_f64().unwrap_or(0.0);
    let max_fps = metrics["fps"]["max"].as_f64().unwrap_or(0.0);
    assert!(avg_fps > 0.0, "fps.avg should be > 0: {metrics}");
    assert!(
        max_fps >= avg_fps && avg_fps >= min_fps && min_fps > 0.0,
        "fps stats should satisfy max >= avg >= min > 0: {metrics}"
    );
    assert!(
        metrics["process_ms_avg"].as_f64().unwrap_or(-1.0) >= 0.0,
        "process_ms_avg should be >= 0: {metrics}"
    );
    assert!(
        metrics["physics_ms_avg"].as_f64().unwrap_or(-1.0) >= 0.0,
        "physics_ms_avg should be >= 0: {metrics}"
    );
    assert!(
        metrics["draw_calls_avg"].as_f64().unwrap_or(-1.0) >= 0.0,
        "draw_calls_avg should be >= 0: {metrics}"
    );
    assert!(
        metrics["primitives_avg"].as_f64().unwrap_or(-1.0) >= 0.0,
        "primitives_avg should be >= 0: {metrics}"
    );
    assert!(
        metrics["objects_avg"].as_f64().unwrap_or(-1.0) >= 0.0,
        "objects_avg should be >= 0: {metrics}"
    );
    assert!(
        metrics["video_mem_bytes"].as_u64().is_some(),
        "video_mem_bytes should be an unsigned integer: {metrics}"
    );
    assert!(
        metrics["static_mem_bytes"].as_u64().unwrap_or(0) > 0,
        "static_mem_bytes should be > 0: {metrics}"
    );
    assert_eq!(metrics["evidence_class"], "observed");

    let list_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_list_sessions", json!({})).await;
    assert!(
        !list_out.is_error,
        "godot_list_sessions failed: {list_out:?}"
    );
    let list_val = parse_tool_json(&list_out);
    let sessions = list_val["sessions"].as_array().expect("sessions array");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["session_mutated"], false);

    // Verify no bridge or fixture script warnings/errors were logged.
    let logs_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_logs",
        json!({ "level": "warnings" }),
    )
    .await;
    assert!(!logs_out.is_error, "godot_get_logs failed: {logs_out:?}");
    let logs_val = parse_tool_json(&logs_out);
    if let Some(entries) = logs_val["entries"].as_array() {
        for entry in entries {
            let text = entry["text"].as_str().unwrap_or("");
            assert!(
                !text.contains("mcp_bridge.gd") && !text.contains("main.gd"),
                "unexpected Godot warning/error from bridge or fixture script: {text}"
            );
        }
    }

    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}

fn find_scene_node_by_name<'a>(node: &'a Value, target_name: &str) -> Option<&'a Value> {
    if node.get("name").and_then(Value::as_str) == Some(target_name) {
        return Some(node);
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            if let Some(found) = find_scene_node_by_name(child, target_name) {
                return Some(found);
            }
        }
    }
    None
}

fn collect_scene_nodes_matching<'a>(
    node: &'a Value,
    pred: &impl Fn(&Value) -> bool,
    out: &mut Vec<&'a Value>,
) {
    if pred(node) {
        out.push(node);
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            collect_scene_nodes_matching(child, pred, out);
        }
    }
}

#[tokio::test]
async fn test_mcp_scene_tree_and_inspect_3d_restores_camera_and_ui() {
    if !has_godot_available() {
        eprintln!("skipping live 3D inspect test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live 3D inspect test: neither weston nor Xvfb found in PATH");
        return;
    }

    let manager = godot_runtime_mcp::session::SessionManager::new(None);
    let launch_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_launch",
        json!({
            "project_path": fixture_project_path(),
            "scene": "res://scenes/scene_3d.tscn",
            "auto_import": true,
            "resolution": "1280x720",
            "launch_timeout_ms": 30000
        }),
    )
    .await;
    assert!(!launch_out.is_error, "launch failed: {launch_out:?}");

    // 2. godot_get_scene_tree filtering for MeshInstance3D finds HeroBox with world AABB [1.0, 1.0, 1.0].
    let tree_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_scene_tree",
        json!({ "node_type": "MeshInstance3D" }),
    )
    .await;
    assert!(
        !tree_out.is_error,
        "godot_get_scene_tree failed: {tree_out:?}"
    );
    let tree_val = parse_tool_json(&tree_out);
    assert_eq!(tree_val["evidence_class"], "observed");
    let hero_box = find_scene_node_by_name(&tree_val["tree"], "HeroBox")
        .expect("HeroBox must be present in filtered scene tree");
    let size = hero_box["aabb"]["size"]
        .as_array()
        .expect("HeroBox aabb.size must be an array");
    assert_eq!(size.len(), 3);
    for (idx, expected) in [1.0_f64, 1.0_f64, 1.0_f64].into_iter().enumerate() {
        let actual = size[idx].as_f64().expect("aabb.size element must be f64");
        assert!(
            (actual - expected).abs() < 1e-4,
            "HeroBox aabb.size[{idx}] expected {expected}, got {actual}"
        );
    }

    // 3. godot_inspect_3d with steep pitch, small near plane, hide_ui, and inline_image.
    let inspect_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_inspect_3d",
        json!({
            "node_path": "/root/Scene3D/HeroBox",
            "pitch_deg": 89.5,
            "near": 0.005,
            "hide_ui": true,
            "inline_image": true
        }),
    )
    .await;
    assert!(
        !inspect_out.is_error,
        "godot_inspect_3d failed: {inspect_out:?}"
    );
    assert_eq!(
        inspect_out.content.len(),
        2,
        "expected text + image content blocks"
    );
    let inspect_val = parse_tool_json(&inspect_out);
    assert_eq!(inspect_val["evidence_class"], "inspection_camera");
    assert_eq!(inspect_val["session_mutated"], false);
    assert_eq!(
        inspect_val["restored_camera_path"],
        "/root/Scene3D/MainCamera"
    );
    assert_eq!(inspect_val["image_size"], json!([1280, 720]));
    let shot_path = inspect_val["path"].as_str().expect("path string");
    assert!(
        PathBuf::from(shot_path).is_file(),
        "inspect_3d PNG file missing at {shot_path}"
    );

    assert_eq!(inspect_out.content[1]["type"], "image");
    assert_eq!(inspect_out.content[1]["mimeType"], "image/png");
    let b64 = inspect_out.content[1]["data"]
        .as_str()
        .expect("image base64 data");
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

    // 4. Verify MainCamera is still current, HudLayer is still visible, and no temp camera remains.
    let cam_prop_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_property",
        json!({
            "node_path": "/root/Scene3D/MainCamera",
            "property": "current"
        }),
    )
    .await;
    assert!(
        !cam_prop_out.is_error,
        "godot_get_property MainCamera.current failed: {cam_prop_out:?}"
    );
    assert_eq!(parse_tool_json(&cam_prop_out)["value"], true);

    let hud_prop_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_property",
        json!({
            "node_path": "/root/Scene3D/HudLayer",
            "property": "visible"
        }),
    )
    .await;
    assert!(
        !hud_prop_out.is_error,
        "godot_get_property HudLayer.visible failed: {hud_prop_out:?}"
    );
    assert_eq!(parse_tool_json(&hud_prop_out)["value"], true);

    let cam_tree_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_scene_tree",
        json!({ "node_type": "Camera3D" }),
    )
    .await;
    assert!(
        !cam_tree_out.is_error,
        "godot_get_scene_tree Camera3D failed: {cam_tree_out:?}"
    );
    let cam_tree_val = parse_tool_json(&cam_tree_out);
    let mut temp_cams = Vec::new();
    collect_scene_nodes_matching(
        &cam_tree_val["tree"],
        &|n| {
            n.get("name")
                .and_then(Value::as_str)
                .map(|s| s.starts_with("__mcp_inspect"))
                .unwrap_or(false)
        },
        &mut temp_cams,
    );
    assert!(
        temp_cams.is_empty(),
        "temporary inspection cameras must be cleaned up, found: {temp_cams:?}"
    );

    // Verify no bridge or fixture warnings/errors were logged.
    let logs_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_logs",
        json!({ "level": "warnings" }),
    )
    .await;
    assert!(!logs_out.is_error, "godot_get_logs failed: {logs_out:?}");
    let logs_val = parse_tool_json(&logs_out);
    if let Some(entries) = logs_val["entries"].as_array() {
        for entry in entries {
            let text = entry["text"].as_str().unwrap_or("");
            assert!(
                !text.contains("mcp_bridge.gd"),
                "unexpected Godot warning/error from bridge: {text}"
            );
        }
    }

    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}

#[tokio::test]
async fn test_mcp_record_video_creates_playable_mp4_and_cleans_raw() {
    if !has_godot_available() {
        eprintln!("skipping live record_video test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("ffmpeg") {
        eprintln!("skipping live record_video test: ffmpeg not found in PATH");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live record_video test: neither weston nor Xvfb found in PATH");
        return;
    }

    let manager = godot_runtime_mcp::session::SessionManager::new(None);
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

    let artifacts_dir = manager
        .session_artifacts_dir(None)
        .await
        .expect("session artifacts_dir");

    let rec_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_record_video",
        json!({
            "frames": 10,
            "fps": 15,
            "format": "mp4"
        }),
    )
    .await;
    assert!(!rec_out.is_error, "godot_record_video failed: {rec_out:?}");
    let rec_val = parse_tool_json(&rec_out);
    assert_eq!(rec_val["format"], "mp4");
    assert_eq!(rec_val["resolution"], json!([1280, 720]));
    assert_eq!(rec_val["frames_captured"], 10);
    assert_eq!(rec_val["target_fps"], 15);
    assert!(
        rec_val["actual_fps"].as_f64().unwrap_or(0.0) > 0.0,
        "actual_fps must be > 0: {rec_val}"
    );
    assert!(
        rec_val["elapsed_ms"].as_f64().unwrap_or(0.0) > 0.0,
        "elapsed_ms must be > 0: {rec_val}"
    );
    let bytes = rec_val["bytes"].as_u64().unwrap_or(0);
    assert!(bytes > 512, "mp4 bytes must be > 512, got {bytes}");
    assert_eq!(rec_val["evidence_class"], "observed");
    assert_eq!(rec_val["session_mutated"], false);

    let out_path = PathBuf::from(rec_val["path"].as_str().expect("path string"));
    assert!(
        out_path.is_file(),
        "output mp4 file missing at {}",
        out_path.display()
    );
    assert_eq!(out_path.extension().and_then(|e| e.to_str()), Some("mp4"));
    assert_eq!(
        std::fs::metadata(&out_path).expect("mp4 metadata").len(),
        bytes
    );

    let leftover_rgb: Vec<_> = std::fs::read_dir(&artifacts_dir)
        .expect("read artifacts_dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("rgb"))
        .map(|e| e.path())
        .collect();
    assert!(
        leftover_rgb.is_empty(),
        "temporary .rgb files must be cleaned up, found: {leftover_rgb:?}"
    );

    let logs_out = godot_runtime_mcp::mcp::dispatch_tool(
        &manager,
        "godot_get_logs",
        json!({ "level": "warnings" }),
    )
    .await;
    assert!(!logs_out.is_error, "godot_get_logs failed: {logs_out:?}");
    let logs_val = parse_tool_json(&logs_out);
    if let Some(entries) = logs_val["entries"].as_array() {
        for entry in entries {
            let text = entry["text"].as_str().unwrap_or("");
            assert!(
                !text.contains("mcp_bridge.gd"),
                "unexpected Godot warning/error from bridge: {text}"
            );
        }
    }

    let stop_out =
        godot_runtime_mcp::mcp::dispatch_tool(&manager, "godot_stop", json!({ "all": true })).await;
    assert!(!stop_out.is_error, "godot_stop failed: {stop_out:?}");
    assert!(manager.list_sessions().await.is_empty());
}
