# godot-runtime-mcp

Zero-focus-steal virtual-display supervisor and [Model Context Protocol (MCP)](https://modelcontextprotocol.io) server for Godot 4 runtime automation.

`godot-runtime-mcp` lets AI coding agents launch real Godot 4 scenes in an isolated headless Wayland (Weston) or Xvfb display, inspect live `Control` UI trees, run deterministic layout audits, drive mouse/keyboard input through Godot's `Input` pipeline, capture frame-accurate screenshots, and stream incremental logs — without opening desktop windows or stealing focus.

## Features

- **Zero focus steal:** Spawns Godot inside an isolated `linux-weston-gl` (hardware Vulkan / OpenGL3) or `linux-xvfb` (Mesa `software_gl` / Lavapipe `software_vulkan`) session with host `DISPLAY`, `WAYLAND_DISPLAY`, and `WAYLAND_SOCKET` scrubbed.
- **Warm compositor reuse:** `godot_reload` with `hard_restart: true` restarts Godot against the warm virtual display without tearing down Weston/Xvfb. Weston headless launches with `--backend=headless --renderer=gl --idle-time=0 --no-config` (default `desktop-shell`; `--shell=kiosk` is intentionally avoided because Weston 14.0.2's `kiosk-shell.so` segfaults when a second Wayland client connects on warm restarts).
- **16 MCP tools over stdio:** Full session lifecycle, Control UI tree inspection, 4-check layout auditing, cropped/full PNG screenshots, incremental cursor-based log reading, real input injection, deterministic waits, property reads, and provenance-tagged method calls.
- **Multi-agent `setup` & diagnostics:** Auto-discovers Godot 4, probes available display/renderer combinations (`init`, `probe`, `doctor`), and configures 12 coding agents non-destructively with `.bak` backups.

## Installation

### Prerequisites

- **Rust toolchain** (1.75+ / 2021 edition)
- **Godot 4** binary (4.x)
- **Linux virtual display dependencies:**
  - Fedora / RHEL: `sudo dnf install weston xorg-x11-server-Xvfb mesa-vulkan-drivers`
  - Debian / Ubuntu: `sudo apt install weston xvfb mesa-vulkan-drivers`
  - Arch: `sudo pacman -S weston xorg-server-xvfb vulkan-icd-loader vulkan-swrast`

### Build & Install

```bash
cargo install --git https://github.com/dethrandir/godot-runtime-mcp
```

Or build from a local checkout:

```bash
git clone https://github.com/dethrandir/godot-runtime-mcp.git
cd godot-runtime-mcp
cargo build --release
```

### Quickstart

```bash
# 1. Discover Godot, smoke-probe display backends, save config.toml, and configure detected agents
godot-runtime-mcp init

# 2. Verify environment readiness anytime
godot-runtime-mcp doctor

# 3. Install the companion agent skill (recommended)
npx skills add dethrandir/godot-runtime-mcp
```

## CLI Reference

| Command | Purpose | Key Flags |
| --- | --- | --- |
| `init` | Discover Godot, probe backends, write `config.toml`, and configure detected agents | `--non-interactive`, `--godot <PATH>`, `--skip-setup`, `--config <PATH>` |
| `setup` | Install or remove the `godot-runtime-mcp` MCP entry in coding agent configs | `--agents <CSV>`, `--all`, `--dry-run`, `--uninstall`, `--binary <PATH>`, `--list` |
| `doctor` | Inspect Godot resolution, Weston/Xvfb/Lavapipe availability, and run smoke probe | `--json`, `--skip-probe`, `--config <PATH>`, `--godot <PATH>` |
| `probe` | Run the embedded smoke probe across backend/renderer candidates | `--all`, `--godot <PATH>`, `--json` |
| `serve` | Start the MCP JSON-RPC server over stdio | — |

Configuration is stored in your user config directory (typically `~/.config/godot-runtime-mcp/config.toml`). Godot resolution checks `--godot` -> `GODOT_RUNTIME_MCP_GODOT` -> `config.toml` -> auto-discovery (`GODOT`, `PATH`, Steam installs, Flatpak installs).

### Supported Coding Agents (`setup`)

`godot-runtime-mcp setup` preserves existing sibling MCP servers and top-level keys, writes a `.bak` backup before editing, and supports `--dry-run` and `--uninstall`.

| Agent ID | Display Name | Config Path (under `~`) | Format / Root Key |
| --- | --- | --- | --- |
| `claude` | Claude Code | `.claude.json` | `json:mcpServers` |
| `codex` | Codex | `.codex/config.toml` | `toml:mcp_servers` |
| `opencode` | OpenCode | `.config/opencode/opencode.json` | `json:mcp` |
| `antigravity` | Antigravity | `.gemini/antigravity/mcp_config.json` | `json:mcpServers` |
| `gemini` | Gemini CLI | `.gemini/settings.json` | `json:mcpServers` |
| `cursor` | Cursor | `.cursor/mcp.json` | `json:mcpServers` |
| `vscode` | VS Code | `.config/Code/User/mcp.json` | `json:servers` |
| `cline` | Cline | `.config/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` | `json:mcpServers` |
| `windsurf` | Windsurf | `.codeium/windsurf/mcp_config.json` | `json:mcpServers` |
| `zed` | Zed | `.config/zed/settings.json` | `json:context_servers` |
| `pi` | Pi | `.pi/agent/mcp.json` | `json:mcpServers` |
| `omp` | OMP | `.omp/mcp.json` | `json:mcpServers` |

## MCP Tool Reference (16 Tools)

| Tool | Description | Key Parameters |
| --- | --- | --- |
| `godot_launch` | Launch a Godot 4 project inside an isolated virtual display | `project_path` (req), `scene`, `godot_executable`, `resolution`, `locale`, `renderer`, `gpu_index`, `isolated_user_dir`, `auto_import`, `extra_args`, `launch_timeout_ms` |
| `godot_list_sessions` | List active sessions with status, scene, resolution, uptime, and `session_mutated` | — |
| `godot_reload` | Reload current scene, switch scenes, or restart Godot on the warm display | `session_id`, `scene`, `hard_restart` |
| `godot_stop` | Gracefully stop one or all sessions and tear down their virtual displays | `session_id`, `all` |
| `godot_get_ui_tree` | Inspect runtime `Control` hierarchy with logical/screen rects, text, focus, visibility | `session_id`, `root_path`, `only_visible`, `interactive_only`, `max_depth` |
| `godot_audit_layout` | Run deterministic UI geometry checks on visible `Control` nodes | `session_id`, `root_path`, `checks` (`out_of_viewport`, `sibling_overlap`, `zero_size_visible`, `text_overflow`) |
| `godot_screenshot` | Capture full-viewport or node-cropped PNG with optional inline MCP image | `session_id`, `node_path`, `padding_px`, `output_path`, `inline_image`, `settle_frames` |
| `godot_get_logs` | Read incremental stdout/stderr entries using sequence cursors | `session_id`, `since_cursor`, `level` (`all`, `warnings`, `errors`), `limit` |
| `godot_click` | Click a `Control` (`node_path`, `%UniqueName`, `text`) or screen/logical coordinates | `session_id`, `node_path`, `text`, `text_match`, `match_index`, `x`, `y`, `coordinate_space`, `button`, `double_click`, `modifiers`, `warp_mouse`, `force` |
| `godot_type` | Type text into the focused `Control` (optionally clicking `node_path` first) | `text` (req), `session_id`, `node_path`, `clear_first`, `submit` |
| `godot_key` | Dispatch key press/release events with modifiers and repeat count | `key` (req), `session_id`, `modifiers`, `repeat` |
| `godot_scroll` | Send mouse wheel scroll events at a `node_path` or coordinates | `direction` (req: `up`, `down`, `left`, `right`), `session_id`, `node_path`, `x`, `y`, `steps`, `coordinate_space` |
| `godot_drag` | Drag pointer from one `node_path`/coordinate endpoint to another | `from` (req), `to` (req), `session_id`, `button`, `steps`, `coordinate_space` |
| `godot_wait_until` | Wait deterministically for a scene/UI condition (`timeout_ms` up to `600000`) | `condition` (req: `node_exists`, `node_visible`, `node_hidden`, `text_contains`, `layout_stable`, `frames`), `session_id`, `node_path`, `text`, `frames`, `timeout_ms` |
| `godot_get_property` | Read a runtime Node property (including dotted sub-properties like `modulate.a`) | `node_path` (req), `property` (req), `session_id` |
| `godot_call` | Invoke a method on a runtime Node (marks `session_mutated: true`) | `node_path` (req), `method` (req), `args`, `session_id` |

### Evidence & Provenance

Observation and lifecycle tools emit `"evidence_class": "observed"` and GUI input tools (`godot_click`, `godot_type`, `godot_key`, `godot_scroll`, `godot_drag`) emit `"evidence_class": "gui_input"`; neither mutates session state. Calling `godot_call` flips the session's `session_mutated` flag to `true` and reports `"evidence_class": "state_mutated"`. Session-status (`godot_launch`, `godot_list_sessions`, `godot_reload`), `godot_screenshot`, and `godot_call` payloads report `session_mutated` so agents know whether runtime state was altered outside normal user input; `godot_reload` with `hard_restart: true` resets `session_mutated` back to `false`.

## Architecture

```
MCP Client (Claude, Codex, Cursor, ...)
   │  stdio JSON-RPC 2.0
   ▼
godot-runtime-mcp (Rust)
   ├── SessionManager ──► DisplayBackend (linux-weston-gl / linux-xvfb / win32-desktop stub)
   ├── LogBuffer (async stdout/stderr ring buffer with seq cursors)
   └── BridgeListener (127.0.0.1 ephemeral TCP, per-session auth token)
          ▲  newline-delimited JSON-RPC
          │
     Godot 4 (--script <temp>/mcp_bridge.gd)
          └── SceneTree + Input injection + DisplayServer/Viewport capture
```

- **Zero project modification:** `bridge/mcp_bridge.gd` is compiled into the Rust binary via `include_str!` and materialized into a per-session temp directory at launch. Target Godot projects never need plugin files or edits.
- **Process-group isolation:** Virtual displays and Godot processes are launched in isolated process groups (`PR_SET_PDEATHSIG` on Linux) and gracefully terminated on `godot_stop` or server shutdown.

## Platform & Renderer Matrix

| Platform | Backend | Renderers | Status |
| --- | --- | --- | --- |
| Linux | `linux-weston-gl` | `vulkan`, `opengl3` | Supported (v1 default when available) |
| Linux | `linux-xvfb` | `software_gl`, `software_vulkan` (Lavapipe) | Supported (v1 fallback) |
| Windows | `win32-desktop` (`Win32DesktopBackend`) | — | Planned for **v1.1** (compile-time stub returning `UnsupportedInV1` in v1) |

### Windows v1.1 Roadmap

`Win32DesktopBackend` (`src/display/windows_desktop.rs`) is wired into the `DisplayBackend` trait and verified via `cargo check` on Windows MSVC in CI. v1.1 will implement isolated Win32 desktop/offscreen session hosting and WSI/DXGI frame capture without focus steal.

## License

MIT — see [LICENSE](LICENSE).
