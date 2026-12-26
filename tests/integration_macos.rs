#![cfg(target_os = "macos")]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::{
    assert_pid_dead, assert_valid_non_black_png, fixture_project_path, require_live_environment,
    McpTestClient,
};
use godot_runtime_mcp::config::{RendererMode, Resolution};
use godot_runtime_mcp::session::{LaunchOptions, SessionManager};
use godot_runtime_mcp::McpError;
use serde_json::{json, Value};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn output(command: &mut Command) -> Option<String> {
    let result = command.output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

fn screenshot_path(result: &Value) -> &Path {
    Path::new(result["path"].as_str().expect("screenshot path"))
}

#[tokio::test]
async fn test_macos_native_metal_and_opengl3_launch_screenshot() {
    if !require_live_environment("macOS renderers") {
        return;
    }
    let manager = SessionManager::new(None);
    let temp = tempfile::tempdir().unwrap();
    let resolution = Resolution {
        width: 1280,
        height: 720,
    };
    for (renderer, expected) in [
        (RendererMode::Auto, "metal"),
        (RendererMode::Opengl3, "opengl3"),
    ] {
        let info = manager
            .launch(LaunchOptions {
                project_path: fixture_project_path(),
                renderer,
                resolution,
                launch_timeout_ms: 30_000,
                ..LaunchOptions::default()
            })
            .await
            .expect("launch sample UI");

        assert_eq!(info.backend, "macos-native");
        assert_eq!(info.renderer, expected);
        let path = temp.path().join(format!("{expected}.png"));
        let (shot, _) = manager
            .call_bridge(
                Some(&info.session_id),
                "screenshot",
                json!({"output_path": path}),
                false,
            )
            .await
            .expect("capture sample UI");
        assert_valid_non_black_png(
            screenshot_path(&shot),
            Some((resolution.width, resolution.height)),
        );
        manager.shutdown_all().await;
    }
}

fn front_application() -> Option<String> {
    let front = output(Command::new("lsappinfo").arg("front"))?;
    output(Command::new("lsappinfo").args(["info", "-only", "bundleid", &front]))
}

fn textedit_pid() -> Option<i32> {
    let pids = output(Command::new("pgrep").args(["-x", "TextEdit"]))?;
    pids.lines().next()?.parse().ok()
}

struct ProcessGuard(i32);

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            // The guarded process or process group was started by this test.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}

fn initialize(client: &mut McpTestClient) {
    client.send_json(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": { "name": "macos-e2e", "version": "1" }
        }
    }));
    let response = client.recv_json(Duration::from_secs(10));
    assert!(response.get("result").is_some(), "{response}");
    client.send_json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
}

fn call(client: &mut McpTestClient, id: u32, name: &str, args: Value) -> Value {
    client.send_json(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}
    }));
    let response = client.recv_json(Duration::from_secs(40));
    assert_eq!(response["id"], id);
    assert_eq!(response["result"]["isError"], false, "{name}: {response}");
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).expect("tool output as JSON")
}

fn launch(client: &mut McpTestClient) -> Value {
    call(
        client,
        2,
        "godot_launch",
        json!({
            "project_path": fixture_project_path(), "auto_import": false,
            "resolution": "1280x720", "launch_timeout_ms": 30000
        }),
    )
}

#[test]
fn test_macos_zero_focus_cursor_and_window_disruption() {
    if !require_live_environment("macOS desktop isolation") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let probe = temp.path().join("desktop_probe");
    let status = Command::new("cc")
        .arg(fixture("macos_desktop_probe.c"))
        .args(["-framework", "ApplicationServices", "-o"])
        .arg(&probe)
        .status()
        .unwrap();
    assert!(status.success(), "compile desktop probe");

    let textedit_was_running = textedit_pid().is_some();
    if output(Command::new("open").args(["-a", "TextEdit"])).is_none() {
        common::require_or_skip("TextEdit unavailable");
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while !front_application().is_some_and(|front| front.contains("com.apple.TextEdit")) {
        assert!(
            Instant::now() < deadline,
            "TextEdit did not become frontmost"
        );
        thread::sleep(Duration::from_millis(50));
    }
    let _textedit =
        (!textedit_was_running).then(|| ProcessGuard(textedit_pid().expect("TextEdit PID")));
    let cursor = || output(Command::new(&probe).arg("cursor")).expect("read physical cursor");
    let expected_cursor = cursor();

    let done = AtomicBool::new(false);
    let pid = AtomicU32::new(0);
    thread::scope(|scope| {
        struct StopPolling<'a>(&'a AtomicBool);
        impl Drop for StopPolling<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let poll = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                let front = front_application();
                assert!(
                    front
                        .as_ref()
                        .is_some_and(|app| app.contains("com.apple.TextEdit")),
                    "frontmost app changed: {front:?}"
                );
                assert_eq!(cursor(), expected_cursor, "physical cursor moved");
                let godot_pid = pid.load(Ordering::Relaxed);
                if godot_pid > 0 {
                    assert_eq!(
                        output(Command::new(&probe).args(["windows", &godot_pid.to_string()]))
                            .as_deref(),
                        Some("0"),
                        "Godot window became visible"
                    );
                }
                thread::sleep(Duration::from_millis(50));
            }
        });

        let stop_polling = StopPolling(&done);
        let mut client = McpTestClient::spawn();
        initialize(&mut client);
        let info = launch(&mut client);
        let godot_pid = info["pid"].as_u64().expect("Godot PID") as u32;
        let mut godot = ProcessGuard(-(godot_pid as i32));
        pid.store(godot_pid, Ordering::Relaxed);

        let shot = call(
            &mut client,
            3,
            "godot_screenshot",
            json!({"output_path": temp.path().join("before.png")}),
        );
        assert_valid_non_black_png(screenshot_path(&shot), Some((1280, 720)));
        call(
            &mut client,
            4,
            "godot_click",
            json!({"node_path": "%ActionButton"}),
        );
        let input = "/root/Main/MainLayout/NameInput";
        call(
            &mut client,
            5,
            "godot_type",
            json!({"node_path": input, "text": "abcdef"}),
        );
        call(
            &mut client,
            6,
            "godot_type",
            json!({"node_path": input, "text": "focus test", "clear_first": true}),
        );
        let typed = call(
            &mut client,
            10,
            "godot_get_property",
            json!({"node_path": input, "property": "text"}),
        );
        assert_eq!(typed["value"], "focus test");
        let resize = call(
            &mut client,
            7,
            "godot_resize",
            json!({"resolution": "800x600"}),
        );
        assert_eq!(resize["window_size"], json!([800, 600]));
        let crop = call(
            &mut client,
            8,
            "godot_screenshot",
            json!({
                "node_path": "%ActionButton", "output_path": temp.path().join("crop.png")
            }),
        );
        assert!(crop["crop_rect"].is_array(), "{crop}");
        assert_valid_non_black_png(screenshot_path(&crop), None);
        call(&mut client, 9, "godot_stop", json!({"all": true}));
        assert_pid_dead(godot_pid, Duration::from_secs(3));
        godot.0 = 0;
        assert_eq!(cursor(), expected_cursor, "physical cursor moved");
        drop(stop_polling);
        poll.join().expect("desktop state remained unchanged");
    });
}

#[tokio::test]
async fn test_macos_isolated_user_dir_uses_home_override() {
    if !require_live_environment("macOS user directory isolation") {
        return;
    }
    let manager = SessionManager::new(None);
    let info = manager
        .launch(LaunchOptions {
            project_path: fixture("macos_user_dir"),
            isolated_user_dir: true,
            auto_import: false,
            ..LaunchOptions::default()
        })
        .await
        .expect("launch isolation fixture");
    let (result, _) = manager
        .call_bridge(
            Some(&info.session_id),
            "call",
            json!({
                "node_path": "/root/Main", "method": "report_user_dir", "args": []
            }),
            false,
        )
        .await
        .unwrap();
    let reported = result["result"].as_str().unwrap();
    assert!(
        reported.contains("/xdg/home/Library/Application Support/Godot"),
        "{reported}"
    );
    assert!(
        !Path::new(reported).starts_with(dirs::home_dir().unwrap()),
        "{reported}"
    );
    assert!(
        Path::new(reported).join("probe.txt").is_file(),
        "{reported}"
    );
    manager.shutdown_all().await;
}

#[test]
fn test_macos_sigkill_supervisor_quits_godot() {
    if !require_live_environment("macOS supervisor watchdog") {
        return;
    }
    let mut client = McpTestClient::spawn();
    initialize(&mut client);
    let info = launch(&mut client);
    let pid = info["pid"].as_u64().expect("Godot PID") as u32;
    let mut godot = ProcessGuard(-(pid as i32));
    client.kill_supervisor();
    assert_pid_dead(pid, Duration::from_secs(10));
    godot.0 = 0;
}

#[tokio::test]
async fn test_macos_failed_preflight_aborts_before_window_launch() {
    if !require_live_environment("macOS injection failure") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join("fake-godot");
    let pidfile = temp.path().join("preflight.pid");
    // Build a native executable so system-shell dyld policies cannot end
    // preflight before the fixture starts and records its process ID.
    let status = Command::new("cc")
        .arg(fixture("macos_stalled_godot.c"))
        .arg("-o")
        .arg(&executable)
        .status()
        .expect("compile stalled preflight fixture");
    assert!(status.success(), "compile stalled preflight fixture");
    std::fs::copy(
        fixture("macos_user_dir/project.godot"),
        temp.path().join("project.godot"),
    )
    .unwrap();

    let manager = SessionManager::new(None);
    let err = manager
        .launch(LaunchOptions {
            project_path: temp.path().to_owned(),
            godot_executable: Some(executable),
            renderer: RendererMode::Metal,
            auto_import: false,
            launch_timeout_ms: 15_000,
            ..LaunchOptions::default()
        })
        .await
        .expect_err("failed preflight must abort launch");
    let pid = std::fs::read_to_string(pidfile)
        .unwrap_or_else(|file_err| {
            panic!("preflight PID unavailable: {file_err}; launch error: {err}")
        })
        .trim()
        .parse::<u32>()
        .unwrap();
    let mut godot = ProcessGuard(-(pid as i32));
    assert!(
        matches!(err, McpError::DisplayBackend(message) if (message.contains("injection handshake failed") || message.contains("injection preflight")) && message.contains("Godot.app"))
    );
    assert_pid_dead(pid, Duration::from_secs(3));
    godot.0 = 0;
    assert!(manager.list_sessions().await.is_empty());
}
