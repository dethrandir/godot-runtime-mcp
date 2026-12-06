use std::path::{Path, PathBuf};
use std::time::Instant;

use godot_runtime_mcp::config::{
    AppConfig, BackendKind, DisplayConfig, GodotConfig, RendererMode, Resolution, SessionConfig,
};
use godot_runtime_mcp::session::{LaunchOptions, SessionManager};
use godot_runtime_mcp::McpError;
use serde_json::{json, Value};
use tempfile::TempDir;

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

fn tree_contains_name(node: &Value, target_name: &str) -> bool {
    if node.get("name").and_then(Value::as_str) == Some(target_name) {
        return true;
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        return children
            .iter()
            .any(|child| tree_contains_name(child, target_name));
    }
    false
}

fn assert_valid_non_black_png(path: &Path, expected_dims: Option<(u32, u32)>) -> (u32, u32) {
    let file = std::fs::File::open(path).expect("screenshot PNG should exist");
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("valid PNG frame");

    if let Some((ew, eh)) = expected_dims {
        assert_eq!(
            (info.width, info.height),
            (ew, eh),
            "unexpected PNG dimensions for {}",
            path.display()
        );
    } else {
        assert!(info.width > 0 && info.height > 0);
    }

    let bytes = &buf[..info.buffer_size()];
    let bpp = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        other => panic!("unexpected PNG color type: {other:?}"),
    };
    let has_non_black = bytes.chunks_exact(bpp).any(|px| match bpp {
        1 | 2 => px[0] > 0,
        3 | 4 => px[0] > 0 || px[1] > 0 || px[2] > 0,
        _ => false,
    });
    assert!(has_non_black, "PNG {} was completely black", path.display());
    (info.width, info.height)
}

#[cfg(unix)]
fn assert_pgid_gone(pgid: u32) {
    let pgid = pgid as i32;
    assert!(pgid > 0, "expected positive pid/pgid");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        // Safety: signal 0 probes process group existence without delivering a signal.
        let rc = unsafe { libc::kill(-pgid, 0) };
        if rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            panic!("process group -{pgid} still exists after stop");
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[tokio::test]
async fn test_startup_crash_under_auto_renderer_fails_fast_without_cascading() {
    if !has_godot_available() {
        eprintln!("skipping live test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live test: neither weston nor Xvfb found in PATH");
        return;
    }

    let manager = SessionManager::new(None);
    let started = Instant::now();
    let err = manager
        .launch(LaunchOptions {
            project_path: fixture_project_path(),
            scene: Some("res://scenes/does_not_exist.tscn".to_string()),
            resolution: Resolution {
                width: 1280,
                height: 720,
            },
            renderer: RendererMode::Auto,
            auto_import: true,
            launch_timeout_ms: 30_000,
            ..LaunchOptions::default()
        })
        .await
        .expect_err("launching nonexistent scene must fail");

    let elapsed = started.elapsed();
    let msg = err.to_string();
    assert!(
        matches!(err, McpError::ProcessCrashed(_)),
        "expected ProcessCrashed for missing scene crash, got {err:?}"
    );
    assert!(
        msg.contains("does_not_exist.tscn") || msg.contains("Failed to load scene"),
        "expected scene error details in message, got:\n{msg}"
    );
    assert!(
        !msg.contains("fallback_used") && !msg.contains("cascad"),
        "crash should fail fast without cascading across backends:\n{msg}"
    );
    assert!(
        elapsed.as_secs_f32() < 15.0,
        "startup crash took too long ({elapsed:?}), suggesting unwanted backend cascade"
    );
    assert!(manager.list_sessions().await.is_empty());
}

async fn run_full_e2e_flow(backend_kind: BackendKind, renderer: RendererMode) {
    let config = AppConfig {
        godot: GodotConfig::default(),
        display: DisplayConfig {
            preferred_backend: backend_kind,
            preferred_renderer: renderer,
            gpu_index: None,
            default_resolution: Resolution {
                width: 1280,
                height: 720,
            },
            max_fps: 60,
        },
        session: SessionConfig::default(),
    };

    let manager = SessionManager::new(Some(config));

    // 1. Launch sample_ui with auto_import: true, assert bootstrap_warnings empty & TestState autoload booted.
    let info = manager
        .launch(LaunchOptions {
            project_path: fixture_project_path(),
            resolution: Resolution {
                width: 1280,
                height: 720,
            },
            renderer,
            auto_import: true,
            launch_timeout_ms: 30_000,
            ..LaunchOptions::default()
        })
        .await
        .unwrap_or_else(|e| panic!("launch failed for {backend_kind}/{renderer}: {e}"));

    let session_id = info.session_id.clone();
    let initial_pid = info.pid;
    assert!(initial_pid > 0);
    assert_eq!(info.backend, backend_kind.as_str());
    assert!(
        info.bootstrap_warnings.is_empty(),
        "expected empty bootstrap_warnings, got {:?}",
        info.bootstrap_warnings
    );
    assert!(!info.session_mutated);

    let (boot_prop, mutated) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/TestState", "property": "boot_count" }),
            false,
        )
        .await
        .expect("TestState autoload should exist");
    assert_eq!(boot_prop["value"], 1);
    assert!(!mutated);

    // 2. get_ui_tree returns ActionButton, DisabledButton, NameInput, ScrollBox.
    let (ui_tree, _) = manager
        .call_bridge(Some(&session_id), "get_ui_tree", json!({}), false)
        .await
        .expect("get_ui_tree should succeed");
    let tree = &ui_tree["tree"];
    for expected_name in ["ActionButton", "DisabledButton", "NameInput", "ScrollBox"] {
        assert!(
            tree_contains_name(tree, expected_name),
            "expected UI tree to contain '{expected_name}': {tree}"
        );
    }

    // 3. audit_layout on clean scene returns summary.total == 0.
    let (clean_audit, _) = manager
        .call_bridge(Some(&session_id), "audit_layout", json!({}), false)
        .await
        .expect("audit_layout should succeed");
    assert_eq!(
        clean_audit["summary"]["total"], 0,
        "expected clean scene to have 0 layout defects, got {clean_audit}"
    );

    // 4. click(%ActionButton) -> StatusLabel text becomes "Count: 1".
    let (click_res, mutated) = manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "node_path": "%ActionButton" }),
            false,
        )
        .await
        .expect("click %ActionButton should succeed");
    assert!(!mutated);
    assert_eq!(click_res["evidence_class"], "gui_input");
    assert_eq!(
        click_res["resolved_node_path"],
        "/root/Main/MainLayout/ActionButton"
    );

    let (status_prop, _) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/Main/MainLayout/StatusLabel", "property": "text" }),
            false,
        )
        .await
        .unwrap();
    assert_eq!(status_prop["value"], "Count: 1");

    // 5. click(text: "Dup") fails with strict ambiguity error listing both candidates; match_index: 1 succeeds.
    let dup_err = manager
        .call_bridge(Some(&session_id), "click", json!({ "text": "Dup" }), false)
        .await
        .expect_err("ambiguous text selector should fail");
    match dup_err {
        McpError::BridgeRpc {
            code,
            message: _,
            data,
        } => {
            assert_eq!(code, -32010);
            let candidates = data
                .as_ref()
                .and_then(|d| d.get("candidates"))
                .and_then(Value::as_array)
                .expect("ambiguity error must include candidates");
            assert_eq!(candidates.len(), 2);
            let joined = format!("{candidates:?}");
            assert!(joined.contains("DupFirst") && joined.contains("DupSecond"));
        }
        other => panic!("expected BridgeRpc ambiguity error, got {other:?}"),
    }

    let (dup_ok, _) = manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "text": "Dup", "match_index": 1 }),
            false,
        )
        .await
        .expect("click with match_index: 1 should succeed");
    assert_eq!(
        dup_ok["resolved_node_path"],
        "/root/Main/MainLayout/DuplicateRow/DupSecond"
    );

    // 6. click(DisabledButton) fails with actionability error.
    let disabled_err = manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "node_path": "/root/Main/MainLayout/DisabledButton" }),
            false,
        )
        .await
        .expect_err("clicking disabled button should fail");
    match disabled_err {
        McpError::BridgeRpc { code, message, .. } => {
            assert_eq!(code, -32012);
            assert!(message.to_lowercase().contains("disabled"));
        }
        other => panic!("expected BridgeRpc disabled error, got {other:?}"),
    }

    // 7. click(text: "Item 9") auto-scrolls inside ScrollBox and clicks cleanly.
    let (item9_res, mutated) = manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "text": "Item 9" }),
            false,
        )
        .await
        .expect("click Item 9 should auto-scroll and succeed");
    assert!(!mutated);
    assert_eq!(
        item9_res["resolved_node_path"],
        "/root/Main/MainLayout/ScrollBox/ScrollList/Item9"
    );
    let (scroll_v, _) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/Main/MainLayout/ScrollBox", "property": "scroll_vertical" }),
            false,
        )
        .await
        .unwrap();
    assert!(
        scroll_v["value"].as_i64().unwrap_or(0) > 0,
        "expected ScrollBox.scroll_vertical > 0 after auto-scroll, got {scroll_v}"
    );

    // 8. show_modal(true) sets session_mutated = true; click(%ActionButton) fails occluded naming ModalOverlay;
    //    force: true succeeds; show_modal(false).
    let (_, mutated) = manager
        .call_bridge(
            Some(&session_id),
            "call",
            json!({ "node_path": "/root/Main", "method": "show_modal", "args": [true] }),
            true,
        )
        .await
        .expect("show_modal(true) should succeed");
    assert!(mutated);

    let occluded_err = manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "node_path": "%ActionButton" }),
            false,
        )
        .await
        .expect_err("clicking occluded button should fail");
    match occluded_err {
        McpError::BridgeRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, -32014);
            assert!(message.to_lowercase().contains("occluded"));
            assert!(
                message.contains("ModalOverlay")
                    || data
                        .as_ref()
                        .and_then(|d| d.get("occluder_path"))
                        .and_then(Value::as_str)
                        .is_some_and(|p| p.contains("ModalOverlay")),
                "expected occluder to name ModalOverlay, got message={message:?} data={data:?}"
            );
        }
        other => panic!("expected BridgeRpc occluded error, got {other:?}"),
    }

    manager
        .call_bridge(
            Some(&session_id),
            "click",
            json!({ "node_path": "%ActionButton", "force": true }),
            false,
        )
        .await
        .expect("force click should bypass occlusion");

    manager
        .call_bridge(
            Some(&session_id),
            "call",
            json!({ "node_path": "/root/Main", "method": "show_modal", "args": [false] }),
            true,
        )
        .await
        .expect("show_modal(false) should succeed");

    // 9. type(NameInput, "Magnate", submit: true) updates StatusLabel.
    manager
        .call_bridge(
            Some(&session_id),
            "type",
            json!({
                "node_path": "/root/Main/MainLayout/NameInput",
                "text": "Magnate",
                "submit": true
            }),
            false,
        )
        .await
        .expect("type into NameInput should succeed");

    let (status_after_type, _) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/Main/MainLayout/StatusLabel", "property": "text" }),
            false,
        )
        .await
        .unwrap();
    assert_eq!(status_after_type["value"], "Name: Magnate");

    // 10. show_defects(true) -> audit_layout detects all 4 defect types.
    manager
        .call_bridge(
            Some(&session_id),
            "call",
            json!({ "node_path": "/root/Main", "method": "show_defects", "args": [true] }),
            true,
        )
        .await
        .expect("show_defects(true) should succeed");

    let (defect_audit, _) = manager
        .call_bridge(Some(&session_id), "audit_layout", json!({}), false)
        .await
        .expect("audit_layout on defect panel should succeed");
    let by_type = &defect_audit["summary"]["by_type"];
    for defect_kind in [
        "out_of_viewport",
        "sibling_overlap",
        "zero_size_visible",
        "text_overflow",
    ] {
        assert!(
            by_type[defect_kind].as_u64().unwrap_or(0) >= 1,
            "expected defect '{defect_kind}' >= 1, got {defect_audit}"
        );
    }

    // 11. screenshot (full 1280x720 + cropped to %ActionButton) produces valid non-black PNGs.
    let artifacts_dir = manager
        .session_artifacts_dir(Some(&session_id))
        .await
        .expect("artifacts_dir should exist");
    let full_png = artifacts_dir.join("full.png");
    let crop_png = artifacts_dir.join("action_button.png");

    let (full_shot, _) = manager
        .call_bridge(
            Some(&session_id),
            "screenshot",
            json!({ "output_path": full_png }),
            false,
        )
        .await
        .expect("full screenshot should succeed");
    assert_eq!(full_shot["image_size"], json!([1280, 720]));
    assert_valid_non_black_png(&full_png, Some((1280, 720)));

    let (crop_shot, _) = manager
        .call_bridge(
            Some(&session_id),
            "screenshot",
            json!({
                "node_path": "%ActionButton",
                "output_path": crop_png,
                "padding_px": 8
            }),
            false,
        )
        .await
        .expect("cropped screenshot should succeed");
    let cw = crop_shot["image_size"][0].as_u64().unwrap() as u32;
    let ch = crop_shot["image_size"][1].as_u64().unwrap() as u32;
    assert!(cw > 0 && cw < 1280 && ch > 0 && ch < 720);
    assert_valid_non_black_png(&crop_png, Some((cw, ch)));

    // 12. reload(hard_restart: false) keeps session_mutated == true;
    //     reload(hard_restart: true) restarts Godot on warm display and resets session_mutated == false.
    let soft_reloaded = manager
        .reload(Some(&session_id), None, false)
        .await
        .expect("soft reload should succeed");
    assert!(
        soft_reloaded.session_mutated,
        "soft reload must preserve session_mutated == true"
    );
    assert_eq!(soft_reloaded.pid, initial_pid);

    let (status_after_soft, _) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/Main/MainLayout/StatusLabel", "property": "text" }),
            false,
        )
        .await
        .unwrap();
    assert_eq!(status_after_soft["value"], "Ready");

    // Soft reload with an invalid scene returns BridgeRpc without killing the healthy session.
    let bad_reload_err = manager
        .reload(
            Some(&session_id),
            Some("res://scenes/does_not_exist.tscn".to_string()),
            false,
        )
        .await
        .expect_err("soft reload of missing scene should return BridgeRpc");
    assert!(
        matches!(bad_reload_err, McpError::BridgeRpc { .. }),
        "expected BridgeRpc error on invalid soft reload, got {bad_reload_err:?}"
    );
    assert_eq!(manager.list_sessions().await.len(), 1);
    let recovered = manager
        .reload(Some(&session_id), None, false)
        .await
        .expect("session should remain alive and recover on valid reload");
    assert!(recovered.session_mutated);

    let hard_reloaded = manager
        .reload(Some(&session_id), None, true)
        .await
        .expect("hard restart reload should succeed");
    assert!(
        !hard_reloaded.session_mutated,
        "hard restart must reset session_mutated == false"
    );
    assert!(hard_reloaded.pid > 0);
    assert_ne!(hard_reloaded.pid, initial_pid);

    let (counter_after_hard, _) = manager
        .call_bridge(
            Some(&session_id),
            "get_property",
            json!({ "node_path": "/root/TestState", "property": "counter" }),
            false,
        )
        .await
        .unwrap();
    assert_eq!(counter_after_hard["value"], 0);

    // 13. get_logs returns structured entries with advancing next_cursor.
    let logs_1 = manager
        .get_logs(Some(&session_id), Some(0), "all", 200)
        .await
        .expect("get_logs should succeed");
    assert!(!logs_1.entries.is_empty());
    assert!(logs_1.next_cursor > 0);

    let logs_2 = manager
        .get_logs(Some(&session_id), None, "all", 200)
        .await
        .expect("incremental get_logs should succeed");
    assert!(logs_2.next_cursor >= logs_1.next_cursor);

    // 14. stop exits cleanly and leaves zero processes in the session's PGID.
    let stop_res = manager
        .stop(Some(&session_id), false)
        .await
        .expect("stop should succeed");
    assert_eq!(stop_res.stopped_sessions, vec![session_id.clone()]);
    assert_eq!(stop_res.exit_codes.get(&session_id), Some(&Some(0)));
    assert!(manager.list_sessions().await.is_empty());

    #[cfg(unix)]
    {
        assert_pgid_gone(initial_pid);
        assert_pgid_gone(hard_reloaded.pid);
    }
}

#[tokio::test]
async fn test_e2e_fixture_weston_and_xvfb() {
    if !has_godot_available() {
        eprintln!("skipping E2E fixture test: no Godot 4 executable found");
        return;
    }

    if binary_in_path("weston") {
        // Test LinuxWestonGl with RendererMode::Auto (exercises dual-GPU Vulkan / GL fallback smoothly).
        run_full_e2e_flow(BackendKind::LinuxWestonGl, RendererMode::Auto).await;
    } else {
        eprintln!("skipping LinuxWestonGl E2E run: `weston` not found in PATH");
    }

    if binary_in_path("Xvfb") {
        run_full_e2e_flow(BackendKind::LinuxXvfb, RendererMode::SoftwareGl).await;
    } else {
        eprintln!("skipping LinuxXvfb E2E run: `Xvfb` not found in PATH");
    }
}

#[tokio::test]
async fn test_auto_import_false_warns_when_dot_godot_missing() {
    if !has_godot_available() {
        eprintln!("skipping test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping test: neither weston nor Xvfb found in PATH");
        return;
    }

    let tmp = TempDir::new().unwrap();
    let proj_dir = tmp.path().join("copy_proj");
    copy_dir_without_dot_godot(&fixture_project_path(), &proj_dir);

    let manager = SessionManager::new(None);
    let info = manager
        .launch(LaunchOptions {
            project_path: proj_dir,
            auto_import: false,
            launch_timeout_ms: 30_000,
            ..LaunchOptions::default()
        })
        .await
        .expect("launch with auto_import=false should still boot sample_ui");

    assert!(
        info.bootstrap_warnings
            .iter()
            .any(|w| w.contains(".godot/")),
        "expected missing .godot/ warning, got {:?}",
        info.bootstrap_warnings
    );

    manager.shutdown_all().await;
    assert!(manager.list_sessions().await.is_empty());
}

#[tokio::test]
async fn test_canvas_items_stretch_scales_screen_rect_and_clicks_accurately() {
    if !has_godot_available() {
        eprintln!("skipping stretched-coordinate test: no Godot 4 executable found");
        return;
    }
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping stretched-coordinate test: neither weston nor Xvfb found in PATH");
        return;
    }

    // sample_ui has project viewport 1280x720 with stretch mode "canvas_items".
    // Launching at 1600x900 introduces a 1.25x stretch factor between logical and window pixels.
    let manager = SessionManager::new(None);
    let info = manager
        .launch(LaunchOptions {
            project_path: fixture_project_path(),
            resolution: Resolution {
                width: 1600,
                height: 900,
            },
            auto_import: true,
            launch_timeout_ms: 30_000,
            ..LaunchOptions::default()
        })
        .await
        .expect("launch at 1600x900 should succeed");

    assert_eq!(info.window_size, [1600, 900]);
    assert_eq!(info.viewport_size, [1280, 720]);

    let (tree_res, _) = manager
        .call_bridge(
            Some(&info.session_id),
            "get_ui_tree",
            json!({ "root_path": "/root/Main", "only_visible": true }),
            false,
        )
        .await
        .expect("get_ui_tree should succeed");

    fn find_node<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
        if node.get("name").and_then(Value::as_str) == Some(name) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|child| find_node(child, name))
    }

    let action_btn = find_node(&tree_res["tree"], "ActionButton")
        .expect("ActionButton should appear in UI tree");
    let logical = action_btn["logical_rect"].as_array().unwrap();
    let screen = action_btn["screen_rect"].as_array().unwrap();
    let scale_x = screen[2].as_f64().unwrap() / logical[2].as_f64().unwrap();
    let scale_y = screen[3].as_f64().unwrap() / logical[3].as_f64().unwrap();
    assert!(
        (scale_x - 1.25).abs() < 0.05 && (scale_y - 1.25).abs() < 0.05,
        "expected ~1.25x canvas_items scale in screen_rect, got logical={logical:?} screen={screen:?}"
    );

    // Click ScrollBox Item 9 (located away from top-left origin so unscaled coordinates would miss)
    // and ActionButton via selector to confirm scaled click coordinates hit cleanly.
    let (click_res, _) = manager
        .call_bridge(
            Some(&info.session_id),
            "click",
            json!({ "node_path": "%ActionButton" }),
            false,
        )
        .await
        .expect("clicking %ActionButton under 1.25x stretch should succeed");
    let clicked_pos = click_res["clicked_screen_pos"].as_array().unwrap();
    let expected_cx = screen[0].as_f64().unwrap() + screen[2].as_f64().unwrap() * 0.5;
    let expected_cy = screen[1].as_f64().unwrap() + screen[3].as_f64().unwrap() * 0.5;
    assert!(
        (clicked_pos[0].as_f64().unwrap() - expected_cx).abs() < 1.0
            && (clicked_pos[1].as_f64().unwrap() - expected_cy).abs() < 1.0,
        "clicked_screen_pos {clicked_pos:?} should match scaled screen_rect center ({expected_cx}, {expected_cy})"
    );

    let (status_prop, _) = manager
        .call_bridge(
            Some(&info.session_id),
            "get_property",
            json!({ "node_path": "/root/Main/MainLayout/StatusLabel", "property": "text" }),
            false,
        )
        .await
        .expect("get_property StatusLabel should succeed");
    assert_eq!(status_prop["value"], "Count: 1");

    // Also verify clicking an item in ScrollBox under 1.25x stretch hits and focuses it accurately.
    let (item9_click, _) = manager
        .call_bridge(
            Some(&info.session_id),
            "click",
            json!({ "text": "Item 9" }),
            false,
        )
        .await
        .expect("clicking Item 9 under 1.25x stretch should succeed");
    assert_eq!(
        item9_click["focused_path"], "/root/Main/MainLayout/ScrollBox/ScrollList/Item9",
        "item9_click={item9_click}"
    );

    // Verify clean layout audit still passes with 0 false positives under 1.25x stretch.
    let (audit_res, _) = manager
        .call_bridge(Some(&info.session_id), "audit_layout", json!({}), false)
        .await
        .expect("audit_layout should succeed");
    assert_eq!(audit_res["summary"]["total"], 0);

    manager.shutdown_all().await;
    assert!(manager.list_sessions().await.is_empty());
}

fn copy_dir_without_dot_godot(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == ".godot" {
            continue;
        }
        let target = dst.join(name);
        if entry.file_type().unwrap().is_dir() {
            copy_dir_without_dot_godot(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
