---
name: godot-runtime-mcp
description: Run, inspect, and drive live Godot 4 scenes in an isolated runtime session via godot-runtime-mcp instead of launching desktop windows or writing temporary GDScript probes.
---

# Godot Runtime Verification with `godot-runtime-mcp`

Use the `godot-runtime-mcp` MCP tools whenever you need to launch a Godot 4 project, inspect its live UI or scene tree, audit layout geometry, resize viewports, sample performance metrics, drive mouse/hover/keyboard/scroll/drag input, capture screenshots/3D close-ups/motion clips, or check runtime logs.

## Core Rules

1. **Never launch desktop Godot windows or write throwaway `/tmp/*.gd` test scripts** when `godot-runtime-mcp` tools are available. Sessions use `linux-weston-gl` or `linux-xvfb` on Linux and `macos-native` on macOS, with zero focus steal and automatic cleanup.
2. **Inspect structure before pixels.** Call `godot_get_ui_tree` / `godot_get_scene_tree` and `godot_audit_layout` before taking screenshots so you know node paths, transforms/AABBs, and deterministic layout defects up front.
3. **Prefer targeted captures & clean hover state.** Pass `node_path` (with `padding_px`) to `godot_screenshot` for UI widgets; use `godot_inspect_3d` for close-up 3D mesh/material/lighting inspection; call `godot_hover` with `park: true` before clean screenshots if a hovered control would alter visuals.
4. **Always use deterministic waits.** Use `godot_wait_until` (`node_exists`, `node_visible`, `node_hidden`, `text_contains`, `layout_stable`, `frames`, `property_equals`) instead of arbitrary sleeps.
5. **Respect provenance (`evidence_class` & `session_mutated`).**
   - Observation/lifecycle tools emit `evidence_class: "observed"`; GUI input tools (`godot_click`, `godot_hover`, `godot_type`, `godot_key`, `godot_scroll`, `godot_drag`) emit `evidence_class: "gui_input"`.
   - `godot_inspect_3d` emits `evidence_class: "inspection_camera"` and unconditionally restores the original camera and UI visibility without mutating session state (`session_mutated` stays unchanged); treat its image as a temporary inspection angle rather than the normal gameplay camera.
   - Calling `godot_call` marks `session_mutated: true` and `evidence_class: "state_mutated"`; never present state-mutated screenshots or logs as unmodified runtime behavior without noting the mutation or resetting via `godot_reload` (`hard_restart: true`).
6. **Always clean up.** Call `godot_stop` when finished so no Godot or compositor processes linger.

## Standard Verification Workflow

1. **Launch**
   ```json
   {
     "project_path": "/abs/path/to/project",
     "scene": "res://scenes/main.tscn",
     "resolution": "1280x720",
     "isolated_user_dir": true
   }
   ```
   Optional launch parameters: `locale`, `renderer` (`auto`, `metal`, `vulkan`, `opengl3`, `software_vulkan`, `software_gl`), `gpu_index`, `godot_executable`, `auto_import`, `extra_args`, `launch_timeout_ms`.

   On macOS, use the official Godot.app 4.8-stable in an Aqua login session on Apple Silicon with macOS 15 or later. The `macos-native` backend accepts `auto` (Metal, then OpenGL3), `metal`, and `opengl3`.

2. **Inspect Trees, Audit Layout & Sample Telemetry**
   - `godot_get_ui_tree`: set `only_visible: true` (default) and `interactive_only: true` for clickable targets; narrow large trees with `root_path`, `max_depth` (default `12`), `text_filter`, `name_filter`, and `max_nodes` (returns `truncated: true` when capped).
   - `godot_get_scene_tree`: walk general/3D runtime nodes with `node_type` (`is_class` filter), `name_filter`, `root_path`, `max_depth`, and `max_nodes` (default `250`, sets `truncated: true` when exceeded); returns `Node3D` transforms, `VisualInstance3D` world AABBs, and `Camera3D` metadata.
   - `godot_audit_layout`: runs `out_of_viewport`, `sibling_overlap`, `zero_size_visible`, and `text_overflow` checks across visible `Control` nodes.
   - `godot_get_metrics`: sample `frames` (`1..=300`, default `30`) for FPS, avg/p50/p95/max frame time, draw calls, primitives, objects, and VRAM/static memory.

3. **Drive Real Input, Resize & Wait**
   - `godot_click`: target by `node_path` (supports `%UniqueName`), `text` (`text_match`: `"exact"` | `"contains"`, `match_index`), or `x`/`y` (`coordinate_space`: `"screen"` | `"logical"`).
   - `godot_hover`: move pointer over a `Control` (including disabled controls for tooltip testing), coordinates, or pass `park: true` to park at `(0, 0)` before clean screenshots (`dwell_ms` `0..=5000`, `settle_frames` default `2`, `force`).
   - `godot_type`: type into a `node_path` or focused Control (`clear_first`, `submit`).
   - `godot_key`: send key presses with optional `modifiers` (`ctrl`, `shift`, `alt`, `meta`) and `repeat`.
   - `godot_scroll` / `godot_drag`: wheel scrolling (`up`, `down`, `left`, `right`) and pointer drags (`from`, `to`).
   - `godot_resize`: resize the live window and root viewport (`resolution` `"WxH"` or `width` + `height`, `settle_frames` default `2`) for multi-resolution layout checks without restarting.
   - `godot_wait_until`: wait for UI/scene transitions (`node_exists`, `node_visible`, `node_hidden`, `text_contains`, `layout_stable`, `frames`, or `property_equals` with `node_path`, `property`, `value`, and optional `tolerance`, up to `timeout_ms` max `600000`).
   - `godot_get_property`: inspect any node property or dotted sub-property (e.g. `modulate.a`).
   - `godot_call`: invoke a method on a runtime node (escape hatch; marks `session_mutated: true` and `evidence_class: "state_mutated"`).

4. **Capture Visual Evidence & Logs**
   - `godot_screenshot`: pass `node_path` for cropped widget checks or omit for full viewport; set `settle_frames` if animations need frames to settle.
   - `godot_inspect_3d`: read-only orbit camera framing `node_path` or `[x, y, z]` `target` (`distance`, `yaw_deg`, `pitch_deg`, `fov`, `near`, `far`, `hide_ui`, `settle_frames`); unconditionally restores original camera & UI and emits `evidence_class: "inspection_camera"`.
   - `godot_record_video`: record a motion clip (`mp4` or `webm`, `duration_ms` `100..=30000` or `frames` `2..=600`, `fps` `1..=60`) for shaders, animations, and camera motion (requires `ffmpeg` on `PATH` or `GODOT_RUNTIME_MCP_FFMPEG`).
   - `godot_get_logs`: poll incremental Godot stdout/stderr using cursor tracking (`since_cursor`, `level`: `"all"` | `"warnings"` | `"errors"`, `limit`).

5. **Inspect, Reload, or Stop**
   - `godot_list_sessions`: inspect active sessions (`scene`, `window_size`, `viewport_size`, `uptime_ms`, `session_mutated`).
   - `godot_reload`: switch `scene` or reload in-place (`hard_restart: false`), or restart Godot cleanly on the warm virtual display and reset `session_mutated` (`hard_restart: true`).
   - `godot_stop`: pass `session_id` or `all: true` at the end of verification.
