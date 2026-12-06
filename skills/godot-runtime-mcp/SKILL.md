---
name: godot-runtime-mcp
description: Run, inspect, and drive live Godot 4 scenes inside an isolated virtual display via godot-runtime-mcp instead of launching desktop windows or writing temporary GDScript probes.
---

# Godot Runtime Verification with `godot-runtime-mcp`

Use the `godot-runtime-mcp` MCP tools whenever you need to launch a Godot 4 project, inspect its live UI tree, verify layout geometry, click/type/scroll/drag through scenes, capture screenshots, or check runtime logs.

## Core Rules

1. **Never launch desktop Godot windows or write throwaway `/tmp/*.gd` test scripts** when `godot-runtime-mcp` tools are available. Virtual display sessions (`linux-weston-gl` / `linux-xvfb`) run with zero focus steal and clean up automatically.
2. **Inspect structure before pixels.** Call `godot_get_ui_tree` and `godot_audit_layout` before taking screenshots so you know node paths, bounds, and deterministic layout defects up front.
3. **Prefer targeted cropped screenshots.** Pass `node_path` (with `padding_px`) to `godot_screenshot` when checking a specific panel or widget; reserve full-viewport captures for whole-screen composition checks.
4. **Always use deterministic waits.** Use `godot_wait_until` (`node_exists`, `node_visible`, `node_hidden`, `text_contains`, `layout_stable`, `frames`) instead of arbitrary sleeps.
5. **Respect provenance (`session_mutated`).** Keep verification read-only + input-driven whenever possible. Calling `godot_call` marks `session_mutated: true` and `evidence_class: "state_mutated"`; never present state-mutated screenshots or logs as unmodified runtime behavior without noting the mutation or resetting via `godot_reload` (`hard_restart: true`).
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
   Optional launch parameters: `locale`, `renderer` (`auto`, `vulkan`, `opengl3`, `software_vulkan`, `software_gl`), `gpu_index`, `godot_executable`, `auto_import`, `extra_args`, `launch_timeout_ms`.

2. **Inspect UI Tree & Audit Layout**
   - `godot_get_ui_tree`: set `only_visible: true` (default) and `interactive_only: true` when looking for clickable targets; use `root_path` and `max_depth` to narrow large trees.
   - `godot_audit_layout`: runs `out_of_viewport`, `sibling_overlap`, `zero_size_visible`, and `text_overflow` checks across visible `Control` nodes.

3. **Drive Real Input & Wait**
   - `godot_click`: target by `node_path` (supports `%UniqueName`), `text` (`text_match`: `"exact"` | `"contains"`, `match_index`), or `x`/`y` (`coordinate_space`: `"screen"` | `"logical"`).
   - `godot_type`: type into a `node_path` or focused Control (`clear_first`, `submit`).
   - `godot_key`: send key presses with optional `modifiers` (`ctrl`, `shift`, `alt`, `meta`) and `repeat`.
   - `godot_scroll` / `godot_drag`: wheel scrolling (`up`, `down`, `left`, `right`) and pointer drags (`from`, `to`).
   - `godot_wait_until`: wait for UI/layout transitions (`layout_stable`, `node_visible`, `text_contains`, `frames`, etc., up to `timeout_ms` max `600000`).
   - `godot_get_property`: inspect any node property or dotted sub-property (e.g. `modulate.a`).

4. **Capture Visual Evidence & Logs**
   - `godot_screenshot`: pass `node_path` for cropped widget checks or omit for full viewport; set `settle_frames` if animations need frames to settle.
   - `godot_get_logs`: poll incremental Godot stdout/stderr using cursor tracking (`since_cursor`, `level`: `"all"` | `"warnings"` | `"errors"`, `limit`).

5. **Reload or Stop**
   - `godot_reload`: switch `scene` or reload in-place (`hard_restart: false`), or restart Godot cleanly on the warm virtual display and reset `session_mutated` (`hard_restart: true`).
   - `godot_stop`: pass `session_id` or `all: true` at the end of verification.
