# Art & UI Verification Tools Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Extend `godot-runtime-mcp` from 16 to 22 tools (plus 2 ergonomic upgrades) to support hover/tooltip verification, live window resizing, frame-accurate video recording, runtime performance telemetry, 3D scene inspection with a read-only inspection camera, filtered UI trees, and property-equality waits.

**Architecture:** All runtime observation and input commands execute inside `bridge/mcp_bridge.gd` (embedded via `include_str!` in `src/session/mod.rs`) over the existing NDJSON JSON-RPC TCP channel. Rust (`src/mcp/tools.rs`, `src/session/mod.rs`, and a new `src/video.rs`) handles schema definition, parameter validation, dynamic RPC timeouts, session state updates, evidence provenance tagging, and FFmpeg video encoding from raw RGB24 frame streams.

**Tech Stack:** Rust 2021 (`tokio`, `serde_json`, `base64`, `png`), GDScript (Godot 4 `SceneTree` script), FFmpeg CLI (optional runtime dependency for `godot_record_video`).

**Spec:** User-approved enhancement requirements from session design review (no separate spec document exists; all binding contracts are codified verbatim in Global Constraints and Task sections below).

## Global Constraints

- Zero focus steal: all tools run strictly inside the existing isolated virtual display session (`linux-weston-gl`, `linux-xvfb`, or platform backend); never spawn desktop windows.
- Provenance contract (`evidence_class` & `session_mutated`):
  - `godot_hover`: `evidence_class: "gui_input"`, does NOT set `session_mutated: true`.
  - `godot_resize`, `godot_get_metrics`, `godot_get_scene_tree`, `godot_record_video`, `godot_get_ui_tree`, `godot_wait_until`: `evidence_class: "observed"`, do NOT set `session_mutated: true`.
  - `godot_inspect_3d`: `evidence_class: "inspection_camera"`, does NOT set `session_mutated: true`, and unconditionally restores the original active `Camera3D`, UI visibility, and frees the temporary camera before returning.
- Every commit must compile cleanly (`cargo test --lib` and targeted integration tests) and keep `tool_definitions()` count in `src/mcp/tools.rs` and `EXPECTED_TOOLS` in `tests/integration_mcp.rs` synchronized with the tools added in that task.
- Parameter validation errors return structured `ToolCallOutput::invalid_params(...)` (`error: "invalid_params"`); bridge RPC errors return `McpError::BridgeRpc` without crashing or terminating the session.
- Keep `Cargo.toml` dependencies unchanged (no new crates required; use `tokio::process::Command` for `ffmpeg`).
- All new bridge methods in `bridge/mcp_bridge.gd` must use static GDScript typing consistent with existing file style and emit zero Godot warnings/errors.

## Review Focus

1. **Disabled-control hover:** Hovering a disabled `Control` (e.g., `DisabledButton`) must succeed rather than failing with `ERR_DISABLED` so disabled-reason tooltips can be verified — pinned in Task 1.
2. **Live resize state sync (shrink + grow):** `godot_resize` must update `SessionInfo` (`godot_list_sessions`) and produce matching PNG dimensions in subsequent `godot_screenshot` calls for both shrinking (`1280x720 -> 800x600`) and growing (`800x600 -> 1280x720`) — pinned in Task 2.
3. **3D inspection camera restoration & gimbal edge case:** `godot_inspect_3d` must restore the original active `Camera3D` and UI node visibility even at near-vertical `pitch_deg` (`89.5`) and never flip `session_mutated: true` — pinned in Task 4.
4. **Video odd-dimension padding & temp-file cleanup:** `godot_record_video` must pad odd frame widths/heights for `yuv420p` (`pad=ceil(iw/2)*2:ceil(ih/2)*2`) and always delete the temporary raw RGB24 capture file even when `ffmpeg` is missing or exits non-zero — pinned in Task 5.
5. **Session preservation on `property_equals` timeout & `max_nodes` truncation:** A `godot_wait_until` `property_equals` timeout must return bridge RPC error `-32020` without killing the session, and `godot_get_ui_tree` with `max_nodes` must report `truncated: true` cleanly — pinned in Task 1.

---

### Task 1: `godot_hover`, `godot_get_ui_tree` Filters, and `godot_wait_until` `property_equals`

**Files:**
- Modify: `bridge/mcp_bridge.gd` (`_dispatch`, `_walk_ui_tree`, `_handle_get_ui_tree`, new `_handle_hover`, `_check_wait_condition`, `_handle_wait_until`)
- Modify: `src/session/mod.rs` (`attach_evidence_class` and its unit test)
- Modify: `src/mcp/tools.rs` (`tool_definitions`, `dispatch_tool_with_config`, `handle_get_ui_tree`, new `handle_hover`, `handle_wait_until`, unit tests)
- Modify: `tests/fixtures/sample_ui/scenes/main.gd` & `tests/fixtures/sample_ui/scenes/main.tscn` (add `tooltip_text` on `DisabledButton` and `hover_count` on `ActionButton`)
- Modify: `tests/integration_mcp.rs` (`EXPECTED_TOOLS` 16 -> 17 + live integration test)

**Interfaces:**
- Consumes: existing `_resolve_control`, `_resolve_point`, `_ensure_scrolled_into_view`, `_control_screen_rect`, `_get_dotted_property`, `_variant_to_json` in `bridge/mcp_bridge.gd`.
- Produces:
  - MCP tool `godot_hover` (bridge method `"hover"`): params `{ session_id?, node_path?, text?, text_match?, match_index?, x?, y?, coordinate_space?, park?, dwell_ms?, settle_frames?, force? }` -> returns `{ resolved_node_path, hovered_screen_pos: [x, y], parked: bool, evidence_class: "gui_input" }`.
  - Extended `godot_get_ui_tree`: optional params `text_filter: string`, `name_filter: string`, `max_nodes: integer >= 1`; returns additional field `truncated: bool`.
  - Extended `godot_wait_until`: new condition `"property_equals"` with `node_path: string`, `property: string`, `value: any`, optional `tolerance: number >= 0` (default `0.0001`).

- [ ] **Step 1: Add fixture support and write failing unit + integration tests**
  - In `tests/fixtures/sample_ui/scenes/main.tscn`, add `tooltip_text = "Locked by test policy"` on `DisabledButton`.
  - In `tests/fixtures/sample_ui/scenes/main.gd`, add `var hover_count: int = 0` and connect `action_button.mouse_entered.connect(func(): hover_count += 1)`.
  - In `src/mcp/tools.rs` tests: update `test_tool_definitions_contain_all_16_tools_with_schemas` -> `test_tool_definitions_contain_all_17_tools_with_schemas` adding `"godot_hover"`, and add validation assertions in `test_dispatch_tool_validation_and_unknown_tool` for:
    - `godot_hover` rejecting negative `dwell_ms` (`-1`), `dwell_ms > 5000`, negative `settle_frames` (`-1`)
    - `godot_get_ui_tree` rejecting `max_nodes: 0`
    - `godot_wait_until` rejecting `"property_equals"` missing `node_path` or `property` or negative `tolerance`
  - In `src/session/mod.rs` `test_attach_evidence_class_tags_results`: assert `attach_evidence_class("hover", false, ...)` sets `"gui_input"`.
  - In `tests/integration_mcp.rs`: update `EXPECTED_TOOLS` to 17 tools (`"godot_hover"`) and add `#[tokio::test] async fn test_mcp_hover_ui_tree_filters_and_property_equals()` covering:
    1. `godot_hover` on `%ActionButton` increments `hover_count` to `>= 1` and returns `evidence_class == "gui_input"`.
    2. `godot_hover` on `DisabledButton` (`node_path: "/root/Main/MainLayout/DisabledButton"`) succeeds (does NOT return `ERR_DISABLED`) and returns its `hovered_screen_pos`.
    3. `godot_hover` with `park: true` succeeds with `parked: true` and `hovered_screen_pos == [0.0, 0.0]`.
    4. `godot_get_ui_tree` with `text_filter: "increment"` returns only matching `ActionButton` (case-insensitive) and `truncated: false`; `name_filter: "Dup"` returns both `DupFirst` and `DupSecond`; `max_nodes: 2` returns at most 2 control nodes and `truncated: true`.
    5. `godot_click` on `%ActionButton` + `godot_wait_until` with `condition: "property_equals"`, `node_path: "/root/Main/MainLayout/StatusLabel"`, `property: "text"`, `value: "Count: 1"` succeeds; `property: "modulate.a"`, `value: 1.0`, `tolerance: 0.01` succeeds; `property_equals` with impossible value `value: "Never"` and `timeout_ms: 400` returns bridge RPC `-32020` while keeping the session alive.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL (`16 != 17`, missing `godot_hover` validation, `"hover"` tagged `"observed"` instead of `"gui_input"`).

- [ ] **Step 3: Implement bridge handlers in `bridge/mcp_bridge.gd`**
  - Add `"hover": outcome = await _handle_hover(params)` in `_dispatch`.
  - Implement `_handle_hover(params: Dictionary) -> Dictionary`:
    - Parse `park: bool = bool(params.get("park", false))`, `dwell_ms: int = clampi(int(params.get("dwell_ms", 0)), 0, 5000)`, `settle_frames: int = maxi(0, int(params.get("settle_frames", 2)))`, `force: bool = bool(params.get("force", false))`.
    - If `park`: `hover_pos = Vector2.ZERO`, `resolved_path = null`.
    - Else if `node_path` or `text` provided: resolve control via `_resolve_control(params)`; unless `force`, verify `_is_node_visible_respecting_layers(target)` (else `ERR_NOT_VISIBLE`) and non-zero `_control_screen_rect` (else `ERR_ZERO_SIZE`), scroll into view via `_ensure_scrolled_into_view(target)`, and **explicitly allow disabled controls**; compute `hover_pos = _control_screen_rect(target).get_center()`.
    - Else if `x` and `y` provided: resolve via `_resolve_point`.
    - Else return `ERR_INVALID_PARAMS`.
    - Dispatch `Input.warp_mouse(hover_pos)` and `InputEventMouseMotion` (`position`, `global_position` = `hover_pos`), await `settle_frames` `process_frame`s. If `dwell_ms > 0`, loop awaiting `process_frame` until `Time.get_ticks_msec() - start_ms >= dwell_ms`.
    - Return `_ok({ "resolved_node_path": resolved_path, "hovered_screen_pos": [snappedf(hover_pos.x, 0.01), snappedf(hover_pos.y, 0.01)], "parked": park })`.
  - Extend `_walk_ui_tree` and `_handle_get_ui_tree(params)`:
    - Accept optional `text_filter: String` (lowercased), `name_filter: String` (lowercased), and `max_nodes: int` (`-1` when unset).
    - Pass a mutable counter `state: Dictionary = {"count": 0, "truncated": false}`.
    - A Control matches filters when `(text_filter.is_empty() or _extract_control_text(c).to_lower().contains(text_filter))` AND `(name_filter.is_empty() or str(c.name).to_lower().contains(name_filter))`.
    - If filters are active and `c` doesn't match, flatten its matching descendants upward (same pattern as `interactive_only`).
    - When `max_nodes > 0` and `state["count"] >= max_nodes`, set `state["truncated"] = true` and stop collecting further controls.
    - Return `"truncated": bool(state["truncated"])` in `_handle_get_ui_tree` result.
  - Extend `_check_wait_condition` and `_handle_wait_until(params)` for `"property_equals"`:
    - Add helper `_json_values_equal(actual: Variant, expected: Variant, tolerance: float) -> bool`: handles `int`/`float` numeric comparison (`absf(float(actual) - float(expected)) <= tolerance`), `Array` element-wise recursive comparison, `Dictionary` key/value recursive comparison, and exact equality for `bool`/`String`/`null`.
    - In `_check_wait_condition`, when `condition == "property_equals"`: require non-empty `node_path` and `property` (else `ERR_INVALID_PARAMS`), find node (if null, `satisfied: false`), read via `_get_dotted_property(n, prop_path)` (if error, return `satisfied: false` with error info in `state` so transient missing properties wait until timeout instead of aborting early), convert `_variant_to_json(val)` and compare with `_json_values_equal(actual_json, expected_val, tolerance)`.

- [ ] **Step 4: Wire Rust schemas, validation, and evidence tagging**
  - In `src/session/mod.rs` `attach_evidence_class`: add `"hover"` to the `"gui_input"` match arm (`"click" | "hover" | "type" | "key" | "scroll" | "drag"`).
  - In `src/mcp/tools.rs`:
    - Add `godot_hover` tool definition & `handle_hover` (validates `x`/`y` numbers, `dwell_ms` `0..=5000`, `settle_frames >= 0`; passes dynamic timeout `Duration::from_millis(dwell_ms + 10_000)` via `call_bridge_with_timeout`).
    - Add `text_filter`, `name_filter`, `max_nodes` (`>= 1`) to `godot_get_ui_tree` schema and `handle_get_ui_tree`.
    - Add `"property_equals"` to `godot_wait_until` `condition` enum plus `property`, `value`, `tolerance` (`>= 0.0`) properties and validation in `handle_wait_until` (require `node_path` and `property` when `condition == "property_equals"`).

- [ ] **Step 5: Run unit & live integration tests**
  - Run: `cargo test --lib && cargo test --test integration_mcp test_mcp_initialize_and_list test_mcp_hover_ui_tree_filters_and_property_equals`
  - Expected: All tests PASS with pristine output.

- [ ] **Step 6: Commit**
  - Run: `git add bridge/mcp_bridge.gd src/session/mod.rs src/mcp/tools.rs tests/fixtures/sample_ui/scenes/main.gd tests/fixtures/sample_ui/scenes/main.tscn tests/integration_mcp.rs && git commit -m "feat: add godot_hover, UI tree filters, and wait_until property_equals"`

---

### Task 2: Live Window Resize (`godot_resize`)

**Files:**
- Modify: `bridge/mcp_bridge.gd` (`_dispatch`, new `_handle_resize`)
- Modify: `src/session/mod.rs` (new `SessionManager::resize`)
- Modify: `src/mcp/tools.rs` (`tool_definitions`, `dispatch_tool_with_config`, new `handle_resize`, unit tests)
- Modify: `tests/integration_mcp.rs` (`EXPECTED_TOOLS` 17 -> 18 + live resize test)

**Interfaces:**
- Consumes: `Resolution::parse` in `src/config.rs`, `parse_u32_pair` and `attach_evidence_class` in `src/session/mod.rs`, `_get_window_size` and `_get_viewport_size` in `bridge/mcp_bridge.gd`.
- Produces:
  - `SessionManager::resize(&self, session_id: Option<&str>, width: u32, height: u32, settle_frames: u32) -> Result<Value>`
  - MCP tool `godot_resize` (bridge method `"resize"`): params `{ session_id?, resolution?, width?, height?, settle_frames? }` -> returns `{ requested_size: [w, h], window_size: [w, h], viewport_size: [w, h], evidence_class: "observed" }` and updates `SessionInfo.window_size`, `viewport_size`, and `resolution`.

- [ ] **Step 1: Write failing unit + integration tests**
  - In `src/mcp/tools.rs` tests: update tool list test to 18 tools including `"godot_resize"`, and add validation tests verifying `godot_resize` rejects: missing both `resolution` and `width`/`height`, partial `width` without `height`, out-of-range dimensions (`width: 32` or `width: 9000`, `height: 32` or `height: 5000`), invalid `resolution: "bad"`, negative `settle_frames`.
  - In `tests/integration_mcp.rs`: update `EXPECTED_TOOLS` to 18 tools (`"godot_resize"`) and add `#[tokio::test] async fn test_mcp_resize_updates_session_and_screenshot_dimensions()` that:
    1. Launches `sample_ui` at `1280x720`.
    2. Calls `godot_resize` with `{ "resolution": "800x600" }`, asserts `window_size == [800, 600]`, `evidence_class == "observed"`.
    3. Calls `godot_list_sessions`, asserts session `window_size == [800, 600]` and `resolution == "800x600"`, `session_mutated == false`.
    4. Calls `godot_screenshot` (`inline_image: false`), asserts `image_size == [800, 600]`.
    5. Calls `godot_resize` with `{ "width": 1280, "height": 720 }`, asserts `window_size == [1280, 720]` and subsequent `godot_screenshot` has `image_size == [1280, 720]`.
    6. Stops session cleanly.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL (`17 != 18`, unknown tool `godot_resize`).

- [ ] **Step 3: Implement `_handle_resize` in `bridge/mcp_bridge.gd`**
  - Add `"resize": outcome = await _handle_resize(params)` in `_dispatch`.
  - Validate `width` (`64..=7680`) and `height` (`64..=4320`), `settle_frames = maxi(0, int(params.get("settle_frames", 2)))`.
  - Call `DisplayServer.window_set_size(Vector2i(w, h))` and `root.size = Vector2i(w, h)`.
  - Await `settle_frames` `process_frame`s + `await RenderingServer.frame_post_draw`.
  - Return `_ok({ "requested_size": [w, h], "window_size": _get_window_size(), "viewport_size": _get_viewport_size() })`.

- [ ] **Step 4: Implement `SessionManager::resize` and `godot_resize` tool**
  - In `src/session/mod.rs`: implement `SessionManager::resize(&self, session_id: Option<&str>, width: u32, height: u32, settle_frames: u32) -> Result<Value>` following `reload`'s session-lock and crash-handling pattern; on success update `session.hello.window_size`, `session.hello.viewport_size`, and `session.resolution = Resolution { width: actual_w, height: actual_h }`, call `attach_evidence_class("resize", false, &mut res)`, and return `Ok(res)`.
  - In `src/mcp/tools.rs`: add `godot_resize` tool schema (`session_id`, `resolution`, `width`, `height`, `settle_frames`) and `handle_resize` validating either `resolution` (`Resolution::parse`) or both `width` & `height` (`64..=7680`, `64..=4320`), rejecting ambiguous mismatch if both `resolution` and `width`/`height` are passed with different values.

- [ ] **Step 5: Run unit & live integration tests**
  - Run: `cargo test --lib && cargo test --test integration_mcp test_mcp_initialize_and_list test_mcp_resize_updates_session_and_screenshot_dimensions`
  - Expected: All tests PASS with pristine output.

- [ ] **Step 6: Commit**
  - Run: `git add bridge/mcp_bridge.gd src/session/mod.rs src/mcp/tools.rs tests/integration_mcp.rs && git commit -m "feat: add live window godot_resize tool"`

---

### Task 3: Performance & Rendering Telemetry (`godot_get_metrics`)

**Files:**
- Modify: `bridge/mcp_bridge.gd` (`_dispatch`, new `_handle_get_metrics`)
- Modify: `src/mcp/tools.rs` (`tool_definitions`, `dispatch_tool_with_config`, new `handle_get_metrics`, unit tests)
- Modify: `tests/integration_mcp.rs` (`EXPECTED_TOOLS` 18 -> 19 + live metrics test)

**Interfaces:**
- Consumes: `SessionManager::call_bridge_with_timeout`.
- Produces:
  - MCP tool `godot_get_metrics` (bridge method `"get_metrics"`): params `{ session_id?, frames? }` (`1..=300`, default `30`) -> returns `{ frames_sampled, elapsed_ms, fps: { avg, min, max }, frame_time_ms: { avg, p50, p95, max }, process_ms_avg, physics_ms_avg, draw_calls_avg, primitives_avg, objects_avg, video_mem_bytes, static_mem_bytes, evidence_class: "observed" }`.

- [ ] **Step 1: Write failing unit + integration tests**
  - In `src/mcp/tools.rs` tests: update tool list test to 19 tools including `"godot_get_metrics"`, and add validation tests verifying `godot_get_metrics` rejects `frames: 0` and `frames: 301`.
  - In `tests/integration_mcp.rs`: update `EXPECTED_TOOLS` to 19 tools (`"godot_get_metrics"`) and add `#[tokio::test] async fn test_mcp_get_metrics_samples_live_frames()` launching `sample_ui`, calling `godot_get_metrics` with `{ "frames": 10 }`, asserting `frames_sampled == 10`, `elapsed_ms > 0`, `frame_time_ms["avg"] > 0.0`, `frame_time_ms["p95"] >= frame_time_ms["p50"]`, `fps["avg"] > 0.0`, `draw_calls_avg >= 0.0`, `evidence_class == "observed"`, and `godot_list_sessions` confirms `session_mutated == false`.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL (`18 != 19`, unknown tool `godot_get_metrics`).

- [ ] **Step 3: Implement `_handle_get_metrics` in `bridge/mcp_bridge.gd`**
  - Add `"get_metrics": outcome = await _handle_get_metrics(params)` in `_dispatch`.
  - Validate `frames: int = int(params.get("frames", 30))` in `1..=300` (else `ERR_INVALID_PARAMS`).
  - Await one initial `process_frame`, record `prev_us = Time.get_ticks_usec()` and `start_us = prev_us`.
  - Loop `frames` times: `await process_frame`, measure `dt_ms = float(now_us - prev_us) / 1000.0`, append `dt_ms` to `frame_times: Array[float]`, sample `Performance.get_monitor(...)` for `TIME_FPS`, `TIME_PROCESS` (`* 1000.0`), `TIME_PHYSICS_PROCESS` (`* 1000.0`), `RENDER_TOTAL_DRAW_CALLS_IN_FRAME`, `RENDER_TOTAL_PRIMITIVES_IN_FRAME`, `RENDER_TOTAL_OBJECTS_IN_FRAME`, `RENDER_VIDEO_MEM_USED`, `MEMORY_STATIC`.
  - Sort `frame_times` to compute `p50` (index `int(floor((n - 1) * 0.50))`), `p95` (index `int(floor((n - 1) * 0.95))`), `max`, and `avg`; compute `fps` `avg`/`min`/`max` from sampled FPS values (or `1000.0 / dt_ms` fallback if monitor returns `0.0`).
  - Return `_ok({...})` with values rounded cleanly (`snappedf(..., 0.01)` for floats).

- [ ] **Step 4: Add `godot_get_metrics` schema and handler in `src/mcp/tools.rs`**
  - Add `godot_get_metrics` definition and `handle_get_metrics`: validate `frames` `1..=300` (default `30`), compute RPC timeout `Duration::from_millis(((frames as u64) * 100 + 5_000).max(10_000))`, call `manager.call_bridge_with_timeout(..., "get_metrics", ..., false, Some(rpc_timeout))`.

- [ ] **Step 5: Run unit & live integration tests**
  - Run: `cargo test --lib && cargo test --test integration_mcp test_mcp_initialize_and_list test_mcp_get_metrics_samples_live_frames`
  - Expected: All tests PASS with pristine output.

- [ ] **Step 6: Commit**
  - Run: `git add bridge/mcp_bridge.gd src/mcp/tools.rs tests/integration_mcp.rs && git commit -m "feat: add godot_get_metrics performance telemetry tool"`

---

### Task 4: 3D Scene Tree (`godot_get_scene_tree`) & Read-Only Inspection Camera (`godot_inspect_3d`)

**Files:**
- Create: `tests/fixtures/sample_ui/scenes/scene_3d.tscn` (minimal 3D fixture: `Node3D` root `Scene3D`, `Camera3D` `MainCamera` with `current = true`, `DirectionalLight3D`, `MeshInstance3D` `HeroBox` with `BoxMesh` at `(0, 1, 0)`, `CanvasLayer` `HudLayer` with `Label` `HudTitle`)
- Modify: `bridge/mcp_bridge.gd` (`_dispatch`, new `_handle_get_scene_tree`, new `_compute_subtree_world_aabb`, new `_handle_inspect_3d`)
- Modify: `src/session/mod.rs` (`attach_evidence_class` tagging `"inspect_3d"` as `"inspection_camera"` + unit test)
- Modify: `src/mcp/tools.rs` (`tool_definitions`, `dispatch_tool_with_config`, new `handle_get_scene_tree`, new `handle_inspect_3d`, unit tests)
- Modify: `tests/integration_mcp.rs` (`EXPECTED_TOOLS` 19 -> 21 + live 3D inspection test)

**Interfaces:**
- Consumes: `SHOT_COUNTER`, `session_artifacts_dir`, `ToolCallOutput::ok_with_image` in `src/mcp/tools.rs`.
- Produces:
  - MCP tool `godot_get_scene_tree` (bridge method `"get_scene_tree"`): params `{ session_id?, root_path?, node_type?, name_filter?, max_depth?, max_nodes? }` -> returns `{ tree, truncated, evidence_class: "observed" }` with 3D transform/AABB/Camera3D metadata.
  - MCP tool `godot_inspect_3d` (bridge method `"inspect_3d"`): params `{ session_id?, node_path?, target?: [x, y, z], distance?, yaw_deg?, pitch_deg?, fov?, near?, far?, hide_ui?, settle_frames?, output_path?, inline_image? }` -> returns `{ path, image_size, target, camera_position, distance, yaw_deg, pitch_deg, fov, near, restored_camera_path, session_mutated, evidence_class: "inspection_camera" }` (+ optional inline PNG).

- [ ] **Step 1: Create 3D fixture scene and write failing unit + integration tests**
  - Create `tests/fixtures/sample_ui/scenes/scene_3d.tscn` (valid Godot 4 `.tscn`, `[gd_scene format=3]`, containing `Scene3D` (`Node3D`), `MainCamera` (`Camera3D`, `current = true`, `transform` at `(0, 3, 6)` looking at origin), `Sun` (`DirectionalLight3D`), `HeroBox` (`MeshInstance3D` with `BoxMesh` at `(0, 0.5, 0)`), and `HudLayer` (`CanvasLayer`) -> `HudTitle` (`Label`, `text = "3D HUD"`).
  - In `src/session/mod.rs` `test_attach_evidence_class_tags_results`: assert `attach_evidence_class("inspect_3d", false, ...)` sets `"inspection_camera"`.
  - In `src/mcp/tools.rs` tests: update tool list test to 21 tools including `"godot_get_scene_tree"` and `"godot_inspect_3d"`, and add validation tests verifying:
    - `godot_get_scene_tree` rejects `max_depth: 0`, `max_nodes: 0`
    - `godot_inspect_3d` rejects missing both `node_path` and `target`, invalid `target` (not 3 numbers), `distance <= 0.0`, `fov <= 1.0` or `fov >= 179.0`, `near <= 0.0`, `far <= near`, `pitch_deg` outside `-89.9..=89.9`.
  - In `tests/integration_mcp.rs`: update `EXPECTED_TOOLS` to 21 tools and add `#[tokio::test] async fn test_mcp_scene_tree_and_inspect_3d_restores_camera_and_ui()` that:
    1. Launches `sample_ui` with `scene: "res://scenes/scene_3d.tscn"`.
    2. Calls `godot_get_scene_tree` with `{ "node_type": "MeshInstance3D" }`, asserts `HeroBox` is returned with `aabb.size` `[1.0, 1.0, 1.0]` and `evidence_class == "observed"`.
    3. Calls `godot_inspect_3d` with `{ "node_path": "/root/Scene3D/HeroBox", "pitch_deg": 89.5, "near": 0.005, "hide_ui": true, "inline_image": true }`, asserts:
       - `evidence_class == "inspection_camera"`
       - `session_mutated == false`
       - `restored_camera_path == "/root/Scene3D/MainCamera"`
       - inline PNG is valid 1280×720
    4. Verifies via `godot_get_property` that `/root/Scene3D/MainCamera` still has `current == true`, `/root/Scene3D/HudLayer` still has `visible == true`, and `godot_get_scene_tree` shows zero leftover temporary inspection cameras.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL (`19 != 21`, `"inspect_3d"` tagged `"observed"` instead of `"inspection_camera"`).

- [ ] **Step 3: Implement `_handle_get_scene_tree` and `_handle_inspect_3d` in `bridge/mcp_bridge.gd`**
  - Add `"get_scene_tree"` and `"inspect_3d"` cases in `_dispatch`.
  - Implement `_compute_subtree_world_aabb(node: Node) -> Dictionary` returning `{ "valid": bool, "aabb": AABB }`: walks `node` and descendants; for each `VisualInstance3D`, transforms all 8 corners of `vi.get_aabb()` by `vi.global_transform` and merges into world `AABB`.
  - Implement `_handle_get_scene_tree(params)`:
    - Walk from `root_path` (default `"/root"`) up to `max_depth` (default `12`) and `max_nodes` (default `250`, tracking `truncated: bool`).
    - Filter by optional `node_type` (`node.is_class(node_type)`) and `name_filter` (case-insensitive substring on `node.name`), flattening matching descendants when filters are active.
    - Serialize common fields (`path`, `name`, `class`, `children`), `visible` when `CanvasItem`/`CanvasLayer`/`Node3D`, plus `Node3D` (`global_position`, `global_rotation_deg`, `scale`), `VisualInstance3D` (`aabb`: `{ position, size, center }` from world-transformed corners), and `Camera3D` (`current`, `fov`, `near`, `far`, `projection`).
  - Implement `_handle_inspect_3d(params)`:
    - Require `output_path` plus either `node_path` (must exist and be `Node3D`, else `ERR_NODE_NOT_FOUND` / `ERR_INVALID_NODE_TYPE`) or `target` (3-element numeric array).
    - Compute `target_vec: Vector3` and auto `distance`: if `node_path`, compute `_compute_subtree_world_aabb(target_node)`; if valid, `target_vec = aabb.get_center()` and default `distance = maxf(aabb.size.length() * 1.4, 0.25)`; else `target_vec = target_node.global_position` and default `distance = 3.0`. Override with explicit `distance` if provided.
    - Compute camera position from spherical coords (`yaw_deg` default `35.0`, `pitch_deg` default `25.0`, clamped `-89.9..89.9`):
      `offset = Vector3(cos(pitch) * sin(yaw), sin(pitch), cos(pitch) * cos(yaw)) * distance`, `cam_pos = target_vec + offset`.
    - Choose `up_vec`: if `absf(pitch_deg) >= 89.0`, use `Vector3(-sin(yaw), 0.0, -cos(yaw)).normalized()` so `look_at` never degenerates collinearly with `Vector3.UP`.
    - Save `prev_cam: Camera3D = root.get_camera_3d()` and `prev_cam_path`.
    - If `hide_ui`: save prior `visible` of direct `CanvasLayer` / `Control` children of `current_scene` (and any `CanvasLayer` autoloads under `root`), hide them.
    - Create temporary `Camera3D` (`name = "__mcp_inspect_cam"`), set `fov`, `near`, `far`, add to `root`, set `global_position = cam_pos`, call `look_at(target_vec, up_vec)`, set `current = true`.
    - Await `settle_frames` `process_frame`s + `await RenderingServer.frame_post_draw`, capture PNG to `output_path`.
    - **Unconditional cleanup before returning (even if capture/save fails):** restore `prev_cam.current = true` if valid, restore every saved UI node's `visible`, remove and `free()` temp camera, await 1 `process_frame`.
    - Return `_ok({ "path", "image_size", "target", "camera_position", "distance", "yaw_deg", "pitch_deg", "fov", "near", "restored_camera_path" })`.

- [ ] **Step 4: Wire Rust schemas, validation, and `"inspection_camera"` provenance**
  - In `src/session/mod.rs` `attach_evidence_class`: add `else if method == "inspect_3d" { "inspection_camera" }` BEFORE the `"observed"` fallback.
  - In `src/mcp/tools.rs`: add `godot_get_scene_tree` and `godot_inspect_3d` definitions and handlers (`handle_inspect_3d` reuses `SHOT_COUNTER` / `session_artifacts_dir` / inline PNG encoding like `handle_screenshot` and inserts `"evidence_class": "inspection_camera"` + `"session_mutated": session_mutated`).

- [ ] **Step 5: Run unit & live integration tests**
  - Run: `cargo test --lib && cargo test --test integration_mcp test_mcp_initialize_and_list test_mcp_scene_tree_and_inspect_3d_restores_camera_and_ui`
  - Expected: All tests PASS with pristine output.

- [ ] **Step 6: Commit**
  - Run: `git add bridge/mcp_bridge.gd src/session/mod.rs src/mcp/tools.rs tests/fixtures/sample_ui/scenes/scene_3d.tscn tests/integration_mcp.rs && git commit -m "feat: add godot_get_scene_tree and read-only godot_inspect_3d camera tools"`

---

### Task 5: Video / Motion Clip Recording (`godot_record_video`)

**Files:**
- Create: `src/video.rs` (FFmpeg discovery, arg construction with odd-dimension padding, raw RGB24 encoding, unconditional temp raw file cleanup, unit tests)
- Modify: `src/lib.rs` (export `pub mod video;`)
- Modify: `bridge/mcp_bridge.gd` (`_dispatch`, new `_handle_record_frames`)
- Modify: `src/mcp/tools.rs` (`tool_definitions`, `dispatch_tool_with_config`, new `handle_record_video`, unit tests)
- Modify: `tests/integration_mcp.rs` (`EXPECTED_TOOLS` 21 -> 22 + live video recording test)

**Interfaces:**
- Consumes: `SHOT_COUNTER`, `session_artifacts_dir`, `SessionManager::call_bridge_with_timeout`.
- Produces:
  - `video::VideoFormat` (`Mp4`, `Webm`)
  - `video::build_ffmpeg_args(raw_path: &Path, width: u32, height: u32, fps: f64, output_path: &Path, format: VideoFormat) -> Vec<String>`
  - `video::encode_raw_rgb_video(raw_path: &Path, width: u32, height: u32, fps: f64, output_path: &Path, format: VideoFormat) -> Result<u64>` (returns output file size in bytes; always removes `raw_path`)
  - MCP tool `godot_record_video` (bridge method `"record_frames"`): params `{ session_id?, duration_ms?, frames?, fps?, format?, output_path? }` -> returns `{ path, format, resolution: [w, h], frames_captured, target_fps, actual_fps, elapsed_ms, bytes, session_mutated, evidence_class: "observed" }`.

- [ ] **Step 1: Write failing unit tests in `src/video.rs`, `src/mcp/tools.rs`, and live integration test**
  - In `src/video.rs` unit tests:
    - `test_build_ffmpeg_args_mp4_includes_even_padding_and_faststart`: asserts `-f rawvideo`, `-pixel_format rgb24`, `-video_size 1281x721`, `-vf pad=ceil(iw/2)*2:ceil(ih/2)*2`, `-c:v libx264`, `-pix_fmt yuv420p`, `-movflags +faststart`.
    - `test_build_ffmpeg_args_webm_uses_vp9`: asserts `-c:v libvpx-vp9` and `-vf pad=ceil(iw/2)*2:ceil(ih/2)*2`.
    - `test_encode_cleans_up_raw_file_even_on_missing_binary`: invokes internal `encode_with_binary(Path::new("/nonexistent/ffmpeg"), ...)` with a real temp raw file and asserts it returns `Err` AND the temp raw file was deleted!
  - In `src/mcp/tools.rs` tests: update tool list test to 22 tools including `"godot_record_video"`, and validate rejections: `duration_ms: 50` (< 100), `duration_ms: 30_001` (> 30000), `frames: 1` (< 2), `frames: 601` (> 600), `fps: 0`, `fps: 61`, `format: "avi"`.
  - In `tests/integration_mcp.rs`: update `EXPECTED_TOOLS` to 22 tools (`"godot_record_video"`) and add `#[tokio::test] async fn test_mcp_record_video_creates_playable_mp4_and_cleans_raw()` (skips if `godot` or `ffmpeg` unavailable): launches `sample_ui`, calls `godot_record_video` with `{ "frames": 10, "fps": 15, "format": "mp4" }`, asserts output `.mp4` exists, `bytes > 512`, `frames_captured == 10`, `resolution == [1280, 720]`, `evidence_class == "observed"`, `session_mutated == false`, and zero `*.rgb` temp files remain in `artifacts_dir`.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL (missing `video` module / `21 != 22`).

- [ ] **Step 3: Implement `src/video.rs` and export in `src/lib.rs`**
  - Implement `VideoFormat::parse`, `build_ffmpeg_args`, `encode_raw_rgb_video`, and `encode_with_binary`.
  - Ensure `raw_path` is removed via a drop guard or explicit cleanup on all return paths (success, spawn failure, non-zero exit).
  - Create parent directories of `output_path` if missing.
  - On non-zero `ffmpeg` exit, include stderr tail in `McpError::Io` / `McpError::Config` so failures are immediately diagnosable.

- [ ] **Step 4: Implement `_handle_record_frames` in `bridge/mcp_bridge.gd`**
  - Add `"record_frames": outcome = await _handle_record_frames(params)` in `_dispatch`.
  - Parse `raw_path` (required), `frame_count` (`2..=600`), `target_fps` (`1..=60`, default `24`).
  - Open `FileAccess.open(raw_path, FileAccess.WRITE)` (on error return `ERR_SAVE_FAILED`).
  - Compute `min_interval_usec = int(round(1_000_000.0 / float(target_fps)))`.
  - Capture `frame_count` frames: wait `RenderingServer.frame_post_draw`, pace to `min_interval_usec` by awaiting additional `process_frame`s when faster than `target_fps`, read `root.get_texture().get_image()`, record `width`/`height` on frame 0 (if a later frame differs in size, `img.resize(width, height)`), call `img.convert(Image.FORMAT_RGB8)`, write `file.store_buffer(img.get_data())`.
  - Close file, compute `elapsed_ms` and `actual_fps = snappedf(float(frames_captured) / maxf(float(elapsed_ms) / 1000.0, 0.001), 0.01)`, return `_ok({ "raw_path", "width", "height", "frames_captured", "actual_fps", "elapsed_ms" })`.

- [ ] **Step 5: Wire `godot_record_video` in `src/mcp/tools.rs`**
  - Compute `frame_count`: if `frames` provided use it (`2..=600`), else `((duration_ms as f64 / 1000.0) * fps as f64).round().clamp(2.0, 600.0) as u64`.
  - Allocate temp `raw_path` in `artifacts_dir` (`rec-{seq}.rgb`) and default `output_path` (`clip-{seq}.{ext}`).
  - Compute dynamic RPC timeout `Duration::from_millis(((frame_count * 1000 / fps.max(1)) + 20_000).max(20_000))`.
  - Call bridge `"record_frames"`, then `video::encode_raw_rgb_video(&raw_path, width, height, encode_fps, &output_path, format).await` (using `target_fps` or `actual_fps.clamp(1.0, 60.0)` — use `target_fps as f64` for consistent playback pacing, while reporting both `target_fps` and `actual_fps` honestly in JSON!).
  - Attach `session_mutated` and `evidence_class: "observed"`.

- [ ] **Step 6: Run unit & live integration tests**
  - Run: `cargo test --lib && cargo test --test integration_mcp test_mcp_initialize_and_list test_mcp_record_video_creates_playable_mp4_and_cleans_raw`
  - Expected: All tests PASS with pristine output.

- [ ] **Step 7: Commit**
  - Run: `git add src/video.rs src/lib.rs bridge/mcp_bridge.gd src/mcp/tools.rs tests/integration_mcp.rs && git commit -m "feat: add godot_record_video motion clip capture tool"`

---

### Task 6: Version Bump (`0.2.0`), Companion Skill (`SKILL.md`), README & Full Verification

**Files:**
- Modify: `Cargo.toml` (`version = "0.2.0"`) and `Cargo.lock`
- Modify: `skills/godot-runtime-mcp/SKILL.md` (document all 6 new tools, `godot_get_ui_tree` filters, `godot_wait_until` `property_equals`, and `inspection_camera` provenance rule)
- Modify: `README.md` (update tool count & concise tool reference table for all 22 tools)

**Interfaces:**
- Consumes: Final tool names, schemas, and provenance rules from Tasks 1–5.
- Produces: Release-ready `v0.2.0` package with passing full test suite and clean `cargo clippy --all-targets`.

- [ ] **Step 1: Bump version to `0.2.0` in `Cargo.toml`**
  - Update `version = "0.1.1"` -> `version = "0.2.0"`.

- [ ] **Step 2: Update `skills/godot-runtime-mcp/SKILL.md` and `README.md`**
  - In `skills/godot-runtime-mcp/SKILL.md`:
    - Add `godot_hover` (tooltip verification + `park: true` before clean screenshots), `godot_resize` (live multi-resolution verification), `godot_record_video` (motion clips for shaders/animations/cameras), `godot_get_metrics` (FPS/frame-time/draw-call telemetry), `godot_get_scene_tree` (general/3D node tree), and `godot_inspect_3d` (read-only close-up 3D camera, explicitly noting `evidence_class: "inspection_camera"` provenance rule alongside `state_mutated`).
    - Document `godot_get_ui_tree` filters (`text_filter`, `name_filter`, `max_nodes`) and `godot_wait_until` `property_equals`.
  - In `README.md`: update tool table/counts to reflect all 22 tools cleanly and note `ffmpeg` requirement for `godot_record_video`.

- [ ] **Step 3: Run full test suite & clippy**
  - Run: `cargo test && cargo clippy --all-targets -- -D warnings`
  - Expected: All unit tests and all integration tests (`integration_cli`, `integration_mcp`, `integration_session`) PASS with zero clippy warnings.

- [ ] **Step 4: Commit**
  - Run: `git add Cargo.toml Cargo.lock skills/godot-runtime-mcp/SKILL.md README.md && git commit -m "docs: bump v0.2.0 and document new art/UI verification tools"`
