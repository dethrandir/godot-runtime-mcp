# godot-runtime-mcp

Zero-focus-steal Godot runtime supervisor and [Model Context Protocol (MCP)](https://modelcontextprotocol.io) server for Godot 4 runtime automation.

`godot-runtime-mcp` lets AI coding agents launch real Godot 4 scenes through isolated Weston or Xvfb displays on Linux or non-activating native windows on Apple Silicon macOS, inspect live `Control` UI and 3D scene trees, run deterministic layout audits, resize viewports live, sample frame-time/rendering metrics, drive mouse/hover/keyboard input through Godot's `Input` pipeline, capture frame-accurate screenshots, 3D orbit views, and FFmpeg video clips, and stream incremental logs — without opening desktop windows or stealing focus.

## Features

- **Linux display isolation** uses `linux-weston-gl` (hardware Vulkan or OpenGL3) or `linux-xvfb` (Mesa `software_gl` or Lavapipe `software_vulkan`). Each session clears the host display variables.
- **macOS display isolation** uses `macos-native` with `metal` by default and `opengl3` as a fallback. Godot's window is transparent and click-through, stays out of the Dock and app switcher, and leaves the foreground app and physical cursor alone.
- **Warm compositor reuse:** `godot_reload` with `hard_restart: true` restarts Godot against the warm virtual display without tearing down Weston/Xvfb. Weston headless launches with `--backend=headless --renderer=gl --idle-time=0 --no-config` (default `desktop-shell`; `--shell=kiosk` is intentionally avoided because Weston 14.0.2's `kiosk-shell.so` segfaults when a second Wayland client connects on warm restarts).
- **22 MCP tools over stdio:** Full session lifecycle, live viewport resizing, Control UI & 3D scene tree inspection, 4-check layout auditing, frame/rendering performance telemetry, cropped/full PNG screenshots, read-only 3D orbit inspection, FFmpeg MP4/WebM motion clips, incremental cursor-based log reading, real input injection (including hover/tooltip checks), deterministic waits, property reads, and provenance-tagged method calls.
- **Multi-agent `setup` & diagnostics:** Auto-discovers Godot 4, probes available display/renderer combinations (`init`, `probe`, `doctor`), and configures 17 coding agents (with JSONC support, OS-specific paths, env overrides, and `.bak` backups).

## Quickstart

### One-line install (recommended)

**Linux / macOS (`curl`):**

```bash
curl -fsSL https://raw.githubusercontent.com/dethrandir/godot-runtime-mcp/main/install.sh | sh
```

**Linux / macOS (`wget`):**

```bash
wget -qO- https://raw.githubusercontent.com/dethrandir/godot-runtime-mcp/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/dethrandir/godot-runtime-mcp/main/install.ps1 | iex
```

The installer automates four steps:
1. Installs the `godot-runtime-mcp` binary (from GitHub Releases when available, or `cargo install --git https://github.com/dethrandir/godot-runtime-mcp --locked` fallback).
2. Runs `godot-runtime-mcp init --non-interactive --skip-setup` to discover Godot 4 and probe virtual display backends (non-fatal if Godot is not installed yet).
3. Runs `godot-runtime-mcp setup --all` to configure all 17 supported coding agents non-destructively.
4. Installs the companion agent skill via `npx -y skills add dethrandir/godot-runtime-mcp -y` when `npx` is available.

Pass installer flags with `sh -s -- --dry-run` (supports `--no-init`, `--no-setup`, `--no-skill`, `--from-source`, `--agents <csv>`, `--dry-run`). If you install a new coding agent later, re-run `godot-runtime-mcp setup --all` (or `npx add-mcp` for additional MCP clients).

## Installation

### Prerequisites

On Linux, install Godot 4 and the virtual display dependencies for your distribution.

- Fedora / RHEL: `sudo dnf install weston xorg-x11-server-Xvfb mesa-vulkan-drivers`
- Debian / Ubuntu: `sudo apt install weston xvfb mesa-vulkan-drivers`
- Arch: `sudo pacman -S weston xorg-server-xvfb vulkan-icd-loader vulkan-swrast`

On macOS, use an Apple Silicon Mac running macOS 15 or later in an Aqua GUI login session. Install the official Godot 4.8-stable `Godot.app` in `/Applications`, or set `--godot`, `GODOT_RUNTIME_MCP_GODOT`, or the config file to the bundle or its `Contents/MacOS/Godot` executable. The native backend uses Metal or OpenGL3 directly and requires no Weston, Xvfb, or Lavapipe. Vulkan and MoltenVK are outside the supported macOS renderer set. If macOS blocks a browser download, open the official app in Finder to approve it before using the CLI.

Install FFmpeg on `PATH` or set `GODOT_RUNTIME_MCP_FFMPEG` to use `godot_record_video`. Source builds require a Rust toolchain and, on macOS, the Xcode command-line tools.

### Build from Source

```bash
cargo install --git https://github.com/dethrandir/godot-runtime-mcp --locked
```

Or build from a local checkout:

```bash
git clone https://github.com/dethrandir/godot-runtime-mcp.git
cd godot-runtime-mcp
cargo build --release
```

Then initialize and verify your environment:

```bash
godot-runtime-mcp init
godot-runtime-mcp doctor
npx skills add dethrandir/godot-runtime-mcp
```

## CLI Reference

| Command | Purpose | Key Flags |
| --- | --- | --- |
| `init` | Discover Godot, probe backends, write `config.toml`, and configure detected agents | `--non-interactive`, `--godot <PATH>`, `--skip-setup`, `--config <PATH>` |
| `setup` | Install or remove the `godot-runtime-mcp` MCP entry in coding agent configs | `--agents <CSV>`, `--all`, `--dry-run`, `--uninstall`, `--binary <PATH>`, `--list` |
| `doctor` | Inspect Godot resolution, platform display prerequisites, and smoke probe results | `--json`, `--skip-probe`, `--config <PATH>`, `--godot <PATH>` |
| `probe` | Run the embedded smoke probe across backend/renderer candidates | `--all`, `--godot <PATH>`, `--json` |
| `serve` | Start the MCP JSON-RPC server over stdio | — |

Configuration is stored in your user config directory, typically `~/.config/godot-runtime-mcp/config.toml` on Linux or `~/Library/Application Support/godot-runtime-mcp/config.toml` on macOS. Godot resolution checks `--godot`, `GODOT_RUNTIME_MCP_GODOT`, the config file, then auto-discovery. On macOS, discovery includes `Godot*.app` bundles in `/Applications` and `~/Applications`. On Linux it includes `PATH`, Steam and Flatpak.

On macOS, `doctor --json` includes the OS version, architecture, GUI session and backend in the `macos` block. `probe --all` tests `metal` and `opengl3` in that order.

### Supported Coding Agents (`setup`)

`godot-runtime-mcp setup` preserves existing sibling MCP servers and top-level keys, parses JSONC (comments and trailing commas) and empty 0-byte config files cleanly, detects agents via config directories or CLI binaries on `PATH`, writes a `.bak` backup before editing, and supports `--dry-run` and `--uninstall`.

| Agent ID | Display Name | Default Config Path (under `~`) | Format / Root Key | Env Override / Notes |
| --- | --- | --- | --- | --- |
| `claude` | Claude Code | `.claude.json` | `json:mcpServers` | `CLAUDE_CONFIG_DIR` |
| `codex` | Codex | `.codex/config.toml` | `toml:mcp_servers` | `CODEX_HOME` |
| `opencode` | OpenCode | `.config/opencode/opencode.json` | `json:mcp` | `OPENCODE_CONFIG_DIR`, `XDG_CONFIG_HOME`; prefers `opencode.jsonc` when present |
| `antigravity` | Antigravity | `.gemini/antigravity/mcp_config.json` | `json:mcpServers` | — |
| `antigravity-cli` | Antigravity CLI | `.gemini/config/mcp_config.json` | `json:mcpServers` | CLI binary: `agy` |
| `gemini` | Gemini CLI | `.gemini/settings.json` | `json:mcpServers` | `GEMINI_CLI_HOME` |
| `cursor` | Cursor | `.cursor/mcp.json` | `json:mcpServers` | — |
| `vscode` | VS Code | `.config/Code/User/mcp.json` | `json:servers` | OS-specific (`%APPDATA%\Code\User`, `~/Library/Application Support/Code/User`, `$XDG_CONFIG_HOME/Code/User`) |
| `cline` | Cline | `.config/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` | `json:mcpServers` | Uses OS-specific VS Code User directory |
| `windsurf` | Windsurf | `.codeium/windsurf/mcp_config.json` | `json:mcpServers` | — |
| `zed` | Zed | `.config/zed/settings.json` | `json:context_servers` | `XDG_CONFIG_HOME` on Linux |
| `pi` | Pi | `.pi/agent/mcp.json` | `json:mcpServers` | — |
| `omp` | OMP | `.omp/mcp.json` | `json:mcpServers` | — |
| `kiro` | Kiro | `.kiro/settings/mcp.json` | `json:mcpServers` | `KIRO_HOME` |
| `qwen` | Qwen Code | `.qwen/settings.json` | `json:mcpServers` | `QWEN_HOME` |
| `copilot-cli` | Copilot CLI | `.copilot/mcp-config.json` | `json:mcpServers` | `COPILOT_HOME` |
| `zcode` | ZCode | `.zcode/cli/config.json` | `json:mcp.servers` | Nested `mcp.servers.<name>` + sets `features.mcp = true` on install |

## MCP Tool Reference (22 Tools)

| Tool | Description | Key Parameters |
| --- | --- | --- |
| `godot_launch` | Launch a Godot 4 project inside an isolated virtual display | `project_path` (req), `scene`, `godot_executable`, `resolution`, `locale`, `renderer`, `gpu_index`, `isolated_user_dir`, `auto_import`, `extra_args`, `launch_timeout_ms` |
| `godot_list_sessions` | List active sessions with scene, window/viewport size, uptime, and `session_mutated` | — |
| `godot_reload` | Reload current scene, switch scenes, or restart Godot on the warm display | `session_id`, `scene`, `hard_restart` |
| `godot_resize` | Resize the active session window and root viewport live without restarting | `session_id`, `resolution`, `width`, `height`, `settle_frames` |
| `godot_stop` | Gracefully stop one or all sessions and tear down their virtual displays | `session_id`, `all` |
| `godot_get_ui_tree` | Inspect runtime `Control` hierarchy with logical/screen rects, text, focus, visibility | `session_id`, `root_path`, `only_visible`, `interactive_only`, `max_depth`, `text_filter`, `name_filter`, `max_nodes` |
| `godot_get_scene_tree` | Inspect general/3D runtime scene tree (`Node3D` transforms, world AABBs, `Camera3D` info) | `session_id`, `root_path`, `node_type`, `name_filter`, `max_depth`, `max_nodes` |
| `godot_audit_layout` | Run deterministic UI geometry checks on visible `Control` nodes | `session_id`, `root_path`, `checks` (`out_of_viewport`, `sibling_overlap`, `zero_size_visible`, `text_overflow`) |
| `godot_screenshot` | Capture full-viewport or node-cropped PNG with optional inline MCP image | `session_id`, `node_path`, `padding_px`, `output_path`, `inline_image`, `settle_frames` |
| `godot_inspect_3d` | Capture a read-only 3D orbit camera close-up and unconditionally restore camera & UI | `session_id`, `node_path`, `target`, `distance`, `yaw_deg`, `pitch_deg`, `fov`, `near`, `far`, `hide_ui`, `settle_frames`, `output_path`, `inline_image` |
| `godot_record_video` | Record a motion clip (`mp4` or `webm`) from the running viewport (requires `ffmpeg`) | `session_id`, `duration_ms`, `frames`, `fps`, `format`, `output_path` |
| `godot_get_logs` | Read incremental stdout/stderr entries using sequence cursors | `session_id`, `since_cursor`, `level` (`all`, `warnings`, `errors`), `limit` |
| `godot_get_metrics` | Sample live FPS, frame-time percentiles, draw calls, primitives, objects, and memory | `session_id`, `frames` (`1..=300`, default `30`) |
| `godot_click` | Click a `Control` (`node_path`, `%UniqueName`, `text`) or screen/logical coordinates | `session_id`, `node_path`, `text`, `text_match`, `match_index`, `x`, `y`, `coordinate_space`, `button`, `double_click`, `modifiers`, `warp_mouse`, `force` |
| `godot_hover` | Hover over a `Control` (including disabled controls for tooltips), point, or `park: true` | `session_id`, `node_path`, `text`, `text_match`, `match_index`, `x`, `y`, `coordinate_space`, `park`, `dwell_ms`, `settle_frames`, `force` |
| `godot_type` | Type text into the focused `Control` (optionally clicking `node_path` first) | `text` (req), `session_id`, `node_path`, `clear_first`, `submit` |
| `godot_key` | Dispatch key press/release events with modifiers and repeat count | `key` (req), `session_id`, `modifiers`, `repeat` |
| `godot_scroll` | Send mouse wheel scroll events at a `node_path` or coordinates | `direction` (req: `up`, `down`, `left`, `right`), `session_id`, `node_path`, `x`, `y`, `steps`, `coordinate_space` |
| `godot_drag` | Drag pointer from one `node_path`/coordinate endpoint to another | `from` (req), `to` (req), `session_id`, `button`, `steps`, `coordinate_space` |
| `godot_wait_until` | Wait deterministically for a scene/UI condition (`timeout_ms` up to `600000`) | `condition` (req: `node_exists`, `node_visible`, `node_hidden`, `text_contains`, `layout_stable`, `frames`, `property_equals`), `session_id`, `node_path`, `text`, `property`, `value`, `tolerance`, `frames`, `timeout_ms` |
| `godot_get_property` | Read a runtime Node property (including dotted sub-properties like `modulate.a`) | `node_path` (req), `property` (req), `session_id` |
| `godot_call` | Invoke a method on a runtime Node (marks `session_mutated: true`) | `node_path` (req), `method` (req), `args`, `session_id` |

### Evidence & Provenance

Observation and lifecycle tools (`godot_launch`, `godot_list_sessions`, `godot_reload`, `godot_resize`, `godot_stop`, `godot_get_ui_tree`, `godot_get_scene_tree`, `godot_audit_layout`, `godot_screenshot`, `godot_record_video`, `godot_get_logs`, `godot_get_metrics`, `godot_wait_until`, `godot_get_property`) emit `"evidence_class": "observed"`, and GUI input tools (`godot_click`, `godot_hover`, `godot_type`, `godot_key`, `godot_scroll`, `godot_drag`) emit `"evidence_class": "gui_input"`; neither mutates session state. `godot_inspect_3d` emits `"evidence_class": "inspection_camera"` and unconditionally restores the active camera and UI visibility without flipping `session_mutated`. Calling `godot_call` flips the session's `session_mutated` flag to `true` and reports `"evidence_class": "state_mutated"`. Session-status (`godot_launch`, `godot_list_sessions`, `godot_reload`), capture (`godot_screenshot`, `godot_inspect_3d`, `godot_record_video`), and `godot_call` payloads report `session_mutated` so agents know whether runtime state was altered outside normal user input; `godot_reload` with `hard_restart: true` resets `session_mutated` back to `false`.

## Architecture

```
MCP Client (Claude, Codex, Cursor, ...)
   │  stdio JSON-RPC 2.0
   ▼
godot-runtime-mcp (Rust)
   ├── SessionManager ──► DisplayBackend (linux-weston-gl / linux-xvfb / macos-native / win32-desktop stub)
   ├── LogBuffer (async stdout/stderr ring buffer with seq cursors)
   └── BridgeListener (127.0.0.1 ephemeral TCP, per-session auth token)
          ▲  newline-delimited JSON-RPC
          │
     Godot 4 (--script <temp>/mcp_bridge.gd)
          └── SceneTree + Input injection + DisplayServer/Viewport capture
```

- **Zero project modification:** `bridge/mcp_bridge.gd` is compiled into the Rust binary via `include_str!` and materialized into a per-session temp directory at launch. Target Godot projects never need plugin files or edits.
- **Process-group isolation** uses `setsid` on Linux and macOS. On Linux, `PR_SET_PDEATHSIG` protects against orphaned processes. On macOS, the native window helper monitors the supervisor PID and exits if the supervisor dies. The server checks that the embedded library loads during a headless preflight and confirms the same PID handshake on the actual launch before accepting a bridge connection.

## Platform & Renderer Matrix

| Platform | Backend | Renderers | Status |
| --- | --- | --- | --- |
| Linux | `linux-weston-gl` | `vulkan`, `opengl3` | Supported (v1 default when available) |
| Linux | `linux-xvfb` | `software_gl`, `software_vulkan` (Lavapipe) | Supported (v1 fallback) |
| macOS | `macos-native` | `metal` (default), `opengl3` | Apple Silicon, macOS 15+, official Godot 4.8-stable |
| Windows | `win32-desktop` (`Win32DesktopBackend`) | — | Planned for **v1.1** (compile-time stub returning `UnsupportedInV1` in v1) |

### Windows v1.1 Roadmap

`Win32DesktopBackend` (`src/display/windows_desktop.rs`) is wired into the `DisplayBackend` trait and verified via `cargo check` on Windows MSVC in CI. v1.1 will implement isolated Win32 desktop/offscreen session hosting and WSI/DXGI frame capture without focus steal.

## License

MIT — see [LICENSE](LICENSE).
