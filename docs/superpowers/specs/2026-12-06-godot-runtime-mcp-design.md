# `godot-runtime-mcp` — Software Design Document

**Date:** 2026-12-06
**Status:** Approved (2026-12-06)
**Repository:** `github.com/dethrandir/godot-runtime-mcp` (public, Apache-2.0 or MIT — MIT recommended)
**Local Path:** `/home/efe/Documents/godot-runtime-mcp`

---

## 1. Intent & Why

AI coding agents developing Godot 4 games routinely need to launch the real engine to verify UI layouts, test input flows, inspect rendering, and capture screenshots. Godot's built-in `--headless` flag switches to the `Dummy` renderer and produces no rendered frames, forcing agents to launch graphical Godot windows on the user's active desktop session. During iterative UI work (e.g., auditing 15–20 panels in sequence), this repeatedly pops windows onto the user's screen, steals keyboard/mouse focus, and hijacks the physical cursor (`Input.warp_mouse`).

`godot-runtime-mcp` solves this by providing a **Playwright-equivalent MCP server and CLI for Godot 4 runtime automation**:
- Launches real GPU-rendered (or software-rendered fallback) Godot 4 instances inside an **isolated virtual display** so zero windows appear on the user's desktop, zero focus is stolen, and zero audio leaks.
- Keeps Godot running as a **persistent per-session process** instead of cold-booting per screenshot (reducing multi-panel verification from minutes to a few seconds).
- Gives AI agents **structured runtime observability and deterministic interaction** (`Control` UI tree, deterministic layout audit, cropped screenshots, real `InputEvent` injection, condition-based waiting, and incremental logs) without modifying the target Godot project repository.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- **Zero desktop disruption:** No windows appear on the user's active desktop/taskbar, keyboard/mouse focus is never stolen, physical cursor is never moved, and audio is muted (`--audio-driver Dummy`).
- **Zero target-project pollution:** Works against any Godot 4 project without adding files, addons, or `project.godot` edits to the target repository.
- **Cross-platform, cross-GPU, cross-renderer architecture:**
  - **v1 (Linux):** Full implementation and live validation on Linux (AMD & NVIDIA GPUs, dual-GPU systems, Vulkan Forward+/Mobile, OpenGL3 Compatibility, and software fallback via `Xvfb` + Mesa `lavapipe`/`llvmpipe`).
  - **v1.1 (Windows):** Win32 hidden desktop (`CreateDesktopW` + `STARTUPINFO.lpDesktop` + Job Object) backend plugging into the same `DisplayBackend` trait, validated on a real Windows machine.
- **Parallel-safe sessions:** Multiple agents or worktrees can launch concurrent Godot sessions at different resolutions/locales without socket, port, or `user://` collisions.
- **Self-configuring onboarding:** `godot-runtime-mcp init` and `doctor` detect installed Godot binaries, verify display backends, run a fast smoke probe to select the fastest working renderer/GPU combination, persist `config.toml`, and emit ready-to-paste MCP client configuration snippets.
- **High-signal, low-token MCP tools:** Agents can inspect UI trees, detect layout defects deterministically, click/type/scroll/drag, wait on semantic conditions, capture full or node-cropped screenshots, read incremental logs, and inspect/mutate game state with explicit provenance tracking.

### Non-Goals (v1)
- **Godot Editor automation:** Editing `.tscn`/`.gd` files, controlling the Godot Editor UI, or replacing static GDScript LSP/editor MCP servers.
- **OS-level desktop automation:** Testing real window manager decorations, multi-monitor DPI transitions, OS-level IME composition, or physical pointer focus across desktop apps.
- **Video/streaming capture:** Continuous 60 FPS video streaming over MCP.
- **Godot 3.x support:** Godot 4.x only (4.3+ primary Wayland path; 4.2+ X11/Xvfb fallback).
- **Standalone non-MCP imperative CLI verbs** (`click`, `screenshot`, etc.): v1 exposes `init`, `doctor`, `probe`, and `serve` (MCP stdio). Adding direct CLI commands over the same engine library is deferred post-v1.

### Anti-Goals (Failure even if technically working)
- **Silent hangs:** A stuck compositor idle lock (e.g., Weston's default 300s `idle-time`), unresponsive Godot process, or dead bridge must never hang an MCP call indefinitely. Every operation has an explicit timeout and actionable diagnostics.
- **Orphaned background processes:** Killing or disconnecting the MCP client must never leave stray `weston`, `Xvfb`, or `godot` processes burning GPU/RAM.
- **Touching user processes or saves:** `godot_stop` and cleanup must only terminate processes belonging to its own session process group; never kill the user's editor or manually launched game, and never pollute the user's real `user://` save directory when `isolated_user_dir` is enabled (default `true`).
- **False confidence in test evidence:** Calling a game API directly (`godot_call`) to open a panel must never look indistinguishable from clicking a button via Godot's input pipeline.

---

## 3. Constraints

- **Target engine versions:** Godot 4.2+ (`--display-driver x11`), Godot 4.3+ (`--display-driver wayland` + `x11`). Live v1 validation target is Godot 4.7.2 on Linux (dual-GPU AMD iGPU + NVIDIA RTX 5070 Ti, Weston 14.0.2, Xvfb).
- **Godot `--script` autoload behavior:** Launching Godot with `--script <path>` (`extends SceneTree`) bypasses Godot's default `MainLoop` autoload initialization. For general-purpose compatibility with arbitrary Godot 4 projects, the embedded bridge must read `autoload/*` entries from `ProjectSettings` and instantiate/register them on `root` before loading the target scene (best-effort for GDScript/PackedScene autoloads; limitations for C#/custom `MainLoop` projects must be documented and surfaced cleanly).
- **GPU/Compositor matching on Linux:** On dual-GPU systems, headless Weston GL selects a DRM render node (e.g., `/dev/dri/renderD129` = NVIDIA), while Godot may default to another Vulkan device (e.g., Device #1 = AMD iGPU), causing `VK_ERROR_SURFACE_LOST_KHR` (`-1000000000`). The probe and supervisor must pair `--gpu-index` with the compositor's GPU (or fall back cleanly to `opengl3` / `Xvfb` + `lavapipe`).
- **Weston headless flags:** Weston must always be launched with `--backend=headless --renderer=gl --idle-time=0 --no-config --shell=kiosk` (or fallback without `--shell=kiosk` if unavailable in an older Weston build; detected during `doctor`/launch) so idle screen-locking never freezes Wayland frame callbacks.
  - *v1 implementation note:* `--shell=kiosk` is omitted in v1 because Weston 14.0.2's `kiosk-shell.so` segfaults on a second client during warm `hard_restart: true` (while `--idle-time=0 --no-config` already prevents idle screen-locking).
- **Single-window embedding:** Godot must be launched with `--single-window` so `PopupMenu`, `AcceptDialog`, and tooltips render inside `root`'s viewport and remain visible in `root.get_texture().get_image()` and reachable by `Input.parse_input_event()`.
- **No `user://` CLI flag in Godot 4:** Godot 4 does not provide `--user-data-dir`; `user://` isolation is achieved by overriding `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, and `XDG_CACHE_HOME` on Linux (and `APPDATA` / `LOCALAPPDATA` on Windows) to a per-session temp directory.
- **Windows validation constraint:** Development happens on Linux. The `DisplayBackend` abstraction and Windows module scaffolding/conditional compilation (`#[cfg(windows)]`) are part of the v1 architecture, while live Win32 `CreateDesktopW` verification is scheduled for v1.1 on a Windows host.

---

## 4. Approaches Considered

### Approach 1: Single Static Rust Binary + Embedded `--script` GDScript Bridge *(Chosen)*
- **Design:** A single Rust binary (`godot-runtime-mcp`) implements the CLI (`init`, `doctor`, `probe`, `serve`), MCP `stdio` server, `DisplayBackend` supervisor, session/process-group manager, and bridge client. The Godot runtime bridge (`mcp_bridge.gd`) is embedded via `include_str!` and materialized into a per-session temp directory on launch, injected via `--script`.
- **Trade-offs:**
  - *Pros:* Zero runtime dependencies (no Node/Python required); clean single-binary distribution; first-class Linux process-group/parent-death management and direct Win32 `CreateDesktopW`/`CreateProcessW`/Job Object bindings in v1.1 without sidecar helpers; zero edits to target Godot repos.
  - *Cons:* Longer compile times than TypeScript/Python; slightly higher friction than `npx` for users without `cargo` (mitigated post-v1 by GitHub Releases prebuilt binaries and optional thin npm/shell installers).

### Approach 2: TypeScript (Node.js) MCP Server + Embedded `--script` GDScript Bridge
- **Design:** Node.js/TypeScript server using `@modelcontextprotocol/sdk`, distributed via `npx`, spawning `weston`/`Xvfb` and Godot via `child_process`.
- **Trade-offs:**
  - *Pros:* Fast iteration and effortless `npx` install in MCP client configs.
  - *Cons:* Requires Node.js runtime; Windows `CreateDesktopW` + `STARTUPINFO.lpDesktop` + Job Object cannot be invoked natively from Node without maintaining a separate C#/Rust/C++ native launcher or N-API addon.

### Approach 3: Godot Project Addon (`addons/...`) + Thin External Supervisor
- **Design:** Users install a Godot plugin/Autoload into every target project; external supervisor only starts the virtual display and Godot.
- **Trade-offs:**
  - *Pros:* Preserves Godot's native startup sequence for edge-case projects with custom `MainLoop` or C# autoload chains.
  - *Cons:* Pollutes every target repository and worktree (`addons/`, `project.godot`), violating the zero-modification goal. (An opt-in autoload compatibility mode can still be added later without changing the protocol.)

**Decision:** User selected **Approach 1** (Rust binary + embedded `--script` bridge) under the public repository name `godot-runtime-mcp`.

---

## 5. System Architecture

```
┌─────────────────────────────────────────────────────────────────────────┐
│ AI Agent / MCP Client (Claude Code, OpenCode, Cursor, Antigravity, ...) │
└───────────────────────────────┬─────────────────────────────────────────┘
                                │ MCP over stdio (JSON-RPC 2.0)
                                ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                    godot-runtime-mcp (Rust Binary)                      │
│  ┌─────────────┐  ┌──────────────────┐  ┌────────────────────────────┐  │
│  │ CLI Layer   │  │ MCP Server       │  │ Config & Probe Engine      │  │
│  │ init/doctor │  │ (stdio, tools,   │  │ (Godot discovery, GPU/     │  │
│  │ probe/serve │  │  image responses)│  │  renderer smoke probe)     │  │
│  └─────────────┘  └────────┬─────────┘  └────────────────────────────┘  │
│                            ▼                                            │
│  ┌───────────────────────────────────────────────────────────────────┐  │
│  │ Session Manager (Map<SessionId, ManagedSession>)                  │  │
│  │ - Isolated temp dir (bridge script, screenshots, user:// root)    │  │
│  │ - Process-group lifecycle & Drop cleanup (zero orphans)           │  │
│  │ - Ring-buffered stdout/stderr log collector with cursor IDs       │  │
│  └──────────────┬──────────────────────────────────┬─────────────────┘  │
│                 │ spawns & owns                    │ TCP 127.0.0.1:port │
│                 ▼                                  │ (NDJSON + token)   │
│  ┌──────────────────────────────┐                  │                    │
│  │ DisplayBackend Trait         │                  │                    │
│  │ - LinuxWestonGlBackend       │                  │                    │
│  │ - LinuxXvfbBackend           │                  │                    │
│  │ - Win32DesktopBackend (v1.1) │                  │                    │
│  └──────────────┬───────────────┘                  │                    │
└─────────────────┼──────────────────────────────────┼────────────────────┘
                  │ isolated WAYLAND_DISPLAY / DISPLAY
                  ▼                                  ▼
┌─────────────────────────────────────────────────────────────────────────┐
│ Isolated Virtual Display (weston headless GL or Xvfb)                   │
│  ┌───────────────────────────────────────────────────────────────────┐  │
│  │ Godot 4 Process (--script <tmp>/mcp_bridge.gd --single-window     │  │
│  │                  --audio-driver Dummy --accessibility-driver dummy)│  │
│  │  - Autoload bootstrapper (from ProjectSettings)                   │  │
│  │  - Target game scene under SceneTree.root                         │  │
│  │  - TCP JSON-RPC server (polled in _process)                       │  │
│  │  - UI Tree / Layout Auditor / Input Injector / Capture / Waiter   │  │
│  └───────────────────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────────────┘
```

### Design Calls (Explicitly Marked as Builder/Architect Proposals)
The following concrete engineering choices fill in details not specified directly by the user; they are designed to be reversible and clean:
1. **Transport between Rust supervisor and `mcp_bridge.gd`:** Loopback TCP (`127.0.0.1:<ephemeral_port>`) with newline-delimited JSON-RPC 2.0 (NDJSON) and a per-session 256-bit random hex auth token passed via environment variable (`GODOT_RUNTIME_MCP_TOKEN`). *Reason:* Godot 4's `TCPServer` + `StreamPeerTCP` works identically on Linux and Windows (unlike Unix domain sockets), avoids stdin/stdout pollution from game logs, and the auth token prevents local process hijacking.
2. **Who listens on TCP:** The **Rust supervisor** binds `127.0.0.1:0` before launching Godot, passing `GODOT_RUNTIME_MCP_PORT` and `GODOT_RUNTIME_MCP_TOKEN` via environment variables; `mcp_bridge.gd` connects outbound to the supervisor on startup and sends a `hello` handshake. *Reason:* Eliminates port-allocation races inside Godot, eliminates connect-retry polling loops, and immediately detects startup crashes when the child exits before connecting.
3. **MCP SDK:** Use official Rust MCP SDK (`rmcp`) if stable and ergonomic at implementation time, or a minimal spec-compliant MCP stdio JSON-RPC 2.0 layer over `tokio` (builder's choice, provided full MCP 2025-03-26 / 2024-11-05 stdio compatibility with `tools/list`, `tools/call`, text + image content blocks).
4. **Screenshot delivery:** Always save PNG to a deterministic path inside the session's artifact directory (or user-specified `output_path`) and return the file path + metadata (`width`, `height`, `logical_size`). Optionally return an inline MCP `ImageContent` (base64 PNG) controlled by `inline_image: bool` (default `true`). *Reason:* Vision-capable MCP clients see the image immediately without an extra file read, while agents that prefer disk paths (or want to save context tokens) can set `inline_image: false`.
5. **Default session limit:** Support multiple concurrent sessions per MCP server instance (keyed by `session_id`), defaulting to the single active session when `session_id` is omitted on tool calls if exactly one session exists. *Reason:* Keeps the common single-session workflow ergonomic while seamlessly supporting multi-resolution or parallel-scene comparisons.
6. **Soft reload provenance (`godot_reload`):** `hard_restart: false` reloads only `current_scene` in-place (`<1s`) and **preserves `session_mutated: true`** if `godot_call` was ever called during that Godot process lifetime (because autoload singletons, GDScript `static var`s, and GDExtension state survive a scene reload). Only `hard_restart: true` (restarting the Godot process while keeping the virtual display warm) resets `session_mutated: false`. *Reason:* Enforces Anti-Goal #4 strictly without risky in-process autoload teardown.
7. **Runtime backend/renderer fallback policy:**
   - When `renderer` is `"auto"` (default), `godot_launch` starts with the configured backend/renderer. If the **display backend** itself cannot start or fails WSI/Vulkan surface creation (distinct from a target-project GDScript/scene crash), it cascades to the next viable tier in the matrix (splitting `launch_timeout_ms` across attempts) and reports `fallback_used: true` + `fallback_reason`.
   - When `renderer` is explicitly requested (e.g., `"vulkan"`, `"opengl3"`, `"software_vulkan"`, `"software_gl"`), `godot_launch` automatically pairs `software_*` with `linux-xvfb` (even if `preferred_backend` is `linux-weston-gl`) and **fails fast** if the explicitly requested renderer cannot initialize—never silently downgrading an explicit `"vulkan"` request to OpenGL3/software.
8. **Selector strictness & Playwright-style actionability:** Selector-based input (`node_path`, `text`, `%UniqueName`) is strict: matching multiple visible nodes returns an error listing all candidate paths (disambiguate with `node_path` or `match_index`). `text` matching strips BBCode on `RichTextLabel`, trims whitespace, and defaults to exact match (`text_match: "exact" | "contains"`). When `force: false` (default), `godot_click` auto-scrolls targets inside a `ScrollContainer` into view, and fails with a structured actionability error if the target is `disabled` or occluded at the click point by a higher-order `Control` with `mouse_filter == STOP` (reporting the occluding node path). Passing `force: true` bypasses actionability checks and injects the click at the resolved coordinates anyway.
9. **Uninitialized `serve` & Godot executable precedence:** Executable resolution follows `godot_launch.godot_executable` > `GODOT_RUNTIME_MCP_GODOT` env var > `config.toml [godot].executable` > automatic discovery. If `serve` is invoked with no `config.toml`, `godot_launch` performs on-demand discovery + lightweight default backend selection in memory without writing `config.toml` behind the user's back, and includes a `bootstrap_warnings` hint to run `godot-runtime-mcp init` for cached optimal GPU/renderer probing.
10. **Fresh worktree import cache (`.godot/`):** Godot 4 projects in fresh git worktrees lack `.godot/` import caches. By default (`auto_import: false`), `godot_launch` checks whether `<project_path>/.godot/` exists; if missing, it warns in `bootstrap_warnings` (or fails fast with a clear message if asset loading errors occur) and suggests running `--headless --editor --import` or passing `auto_import: true`. When `auto_import: true`, `godot_launch` acquires an advisory per-project lockfile in the temp directory and runs `godot --headless --path <project_path> --editor --import` before spawning the graphical session so concurrent launches on the same worktree never race.

---

## 6. Display Backend & Renderer Matrix

### `DisplayBackend` Trait (Cross-Platform Abstraction)
```rust
pub struct DisplaySpec {
    pub width: u32,
    pub height: u32,
    pub renderer: RendererMode,      // Auto | Vulkan | Opengl3 | SoftwareVulkan | SoftwareGl
    pub gpu_index: Option<u32>,
    pub session_dir: PathBuf,
}

pub struct DisplayLaunchContext {
    pub env_vars: Vec<(String, String)>,        // e.g. WAYLAND_DISPLAY, DISPLAY, VK_ICD_FILENAMES
    pub env_remove: Vec<String>,                // strip host DISPLAY / WAYLAND_DISPLAY to guarantee isolation
    pub godot_args: Vec<String>,                // --display-driver, --rendering-driver, --rendering-method, --gpu-index
    pub backend_name: String,                   // e.g. "linux-weston-gl", "linux-xvfb-lavapipe"
    pub effective_renderer: String,             // e.g. "vulkan", "opengl3"
}

#[async_trait]
pub trait DisplayBackend: Send + Sync {
    async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext>;
    fn spawn_godot(&self, cmd: &GodotCommandSpec, ctx: &DisplayLaunchContext) -> Result<ManagedChild>;
    fn is_alive(&mut self) -> bool;
    async fn stop(&mut self) -> Result<()>;
}
```

### Critical Isolation Rule (`env_remove`)
When spawning Godot under any Linux virtual display backend, the supervisor **must explicitly unset** the host's `DISPLAY`, `WAYLAND_DISPLAY`, and `WAYLAND_SOCKET` from the child environment before injecting the virtual backend's variable. This makes it structurally impossible for Godot to accidentally connect to the user's live desktop if a backend misbehaves.

### Linux Backends (v1)
| Priority | Backend | Virtual Display Command | Godot Flags & Env | Use Case |
|---|---|---|---|---|
| 1 | `linux-weston-gl` + `vulkan` | `weston --backend=headless --renderer=gl --idle-time=0 --no-config --shell=kiosk --width=<W> --height=<H> --socket=<sock>` | `WAYLAND_DISPLAY=<sock>`, `--display-driver wayland --rendering-driver vulkan [--gpu-index N]` | Primary GPU-accelerated Vulkan Forward+/Mobile (Godot 4.3+). Verified 4.9s on RTX 5070 Ti. |
| 2 | `linux-weston-gl` + `opengl3` | Same as above | `WAYLAND_DISPLAY=<sock>`, `--display-driver wayland --rendering-driver opengl3 --rendering-method gl_compatibility` | GPU-accelerated fallback when Vulkan WSI fails or no Vulkan GPU is available. |
| 3 | `linux-xvfb` + `opengl3` / `llvmpipe` | `Xvfb :<N> -screen 0 <W>x<H>x24 -nolisten tcp` (or `-displayfd` to avoid display number races!) | `DISPLAY=:<N>`, `LIBGL_ALWAYS_SOFTWARE=1` (if software), `--display-driver x11 --rendering-driver opengl3 --rendering-method gl_compatibility` | Godot 4.2, headless servers/CI, or systems without Weston. |
| 4 | `linux-xvfb` + `lavapipe` | Same `Xvfb -displayfd` | `DISPLAY=:<N>`, `VK_ICD_FILENAMES=<detected lvp_icd.json>`, `--display-driver x11 --rendering-driver vulkan` | Pure CPU Vulkan when Forward+ shaders are strictly required without a GPU. |

**Important Linux implementation details:**
- **Display number race avoidance (`Xvfb`):** Use `Xvfb -displayfd <fd> -screen 0 <W>x<H>x24 -nolisten tcp` rather than hardcoded `:99` so parallel sessions never collide.
- **Weston readiness:** Wait for `$XDG_RUNTIME_DIR/<sock>` to exist and accept a connection (with timeout, e.g., 5s), and monitor Weston's stderr for fatal errors (e.g., missing `gl-renderer` or unsupported `--shell=kiosk`, falling back to launching without `--shell=kiosk` if needed).
- **Weston `XDG_RUNTIME_DIR`:** Use the existing `$XDG_RUNTIME_DIR` if set and writable, or create a `0700` per-session runtime directory so Weston works even in minimal CI shells.
- **GPU index detection:** During `probe` / `init`, if `linux-weston-gl` + `vulkan` fails with surface error or hangs on default GPU, automatically try `--gpu-index 0`, `--gpu-index 1`, etc. (discovered from `godot --verbose` or DRM/Vulkan enumeration) and persist the working `gpu_index` in `config.toml`.
- **Standard Godot flags always added by supervisor:**
  - `--path <project_path>`
  - `--script <session_dir>/mcp_bridge.gd`
  - `--resolution <W>x<H>`
  - `--single-window`
  - `--audio-driver Dummy`
  - `--accessibility-driver dummy`
  - `--max-fps <cfg_max_fps>` (default `60`)
  - Optional: `--language <locale>`

### Windows Backend (v1 Stub, v1.1 Implementation)
- **v1 scope (user-decided):** Ship a minimal compiling `#[cfg(windows)]` `Win32DesktopBackend` stub implementing `DisplayBackend` (including `spawn_godot`) that returns a clear `UnsupportedInV1` error—no untested Win32 FFI blind code in v1.
- **v1.1 scope (validated on a real Windows host):** Implement `Win32DesktopBackend` using Win32 `CreateDesktopW("GodotRuntimeMcp_<id>", ...)`, `CreateProcessW` with `STARTUPINFO.lpDesktop` inside `spawn_godot`, and a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) for guaranteed orphan-free cleanup, supporting `vulkan`, `d3d12`, `opengl3`, and software fallback. Putting `spawn_godot` directly on `DisplayBackend` in v1 guarantees v1.1 drops in without refactoring `SessionManager`.

---

## 7. Embedded Godot Runtime Bridge (`mcp_bridge.gd`)

The bridge is a single self-contained GDScript file (`extends SceneTree`) embedded into the Rust binary via `include_str!("bridge/mcp_bridge.gd")` and written to `<session_dir>/mcp_bridge.gd` before launch.

### 7.1 Startup & Autoload Bootstrap
1. Verify `DisplayServer.get_name() != "headless"`; if headless, emit structured error and `quit(2)`.
2. Read `GODOT_RUNTIME_MCP_PORT`, `GODOT_RUNTIME_MCP_TOKEN`, and optional `GODOT_RUNTIME_MCP_SCENE` from `OS.get_environment(...)`.
3. **Autoload bootstrap:** Iterate `ProjectSettings.get_property_list()` for keys starting with `"autoload/"`. For each entry whose value starts with `"*"` (enabled singleton):
   - Strip `"*"`, resolve resource path (`res://...`).
   - If `.tscn`/`.scn`: `load(path).instantiate()`.
   - If `.gd`: `load(path).new()`.
   - Set `node.name = autoload_name` and `root.add_child(node)`.
   - Record any skipped/failed autoloads (e.g., C# `.cs` if Mono unsupported, or parse errors) into a `bootstrap_warnings` list returned in the `hello` handshake.
4. **Target scene load:** Load `GODOT_RUNTIME_MCP_SCENE` if provided, otherwise `ProjectSettings.get_setting("application/run/main_scene")`. Instantiate, add to `root`, and set `current_scene = scene`.
5. **Connect to supervisor:** Open `StreamPeerTCP` to `127.0.0.1:<port>`, send `{"jsonrpc":"2.0","method":"bridge/hello","params":{"token":"...","godot_version":"...","display_driver":"...","rendering_driver":"...","viewport_size":[w,h],"window_size":[w,h],"scene":"...","bootstrap_warnings":[...]}}`.
6. **Command loop:** In `_process(_delta)`, poll `StreamPeerTCP` for newline-delimited JSON-RPC requests, dispatch async handlers (`await`ing frames/signals as needed), and write JSON-RPC responses. Only one mutating/capture command executes at a time (FIFO queue inside bridge) to guarantee deterministic frame ordering.

### 7.2 Coordinate Space Model
Godot `Control` nodes live in logical canvas/viewport coordinates (e.g., `1152x648` under `canvas_items` stretch mode), while the rendered window/PNG may be `1280x720`, and nodes may sit inside `CanvasLayer` or `SubViewport`.
- For every `Control`, the bridge computes:
  - `logical_rect`: `[x, y, w, h]` from `control.get_global_rect()`
  - `screen_rect`: `[x, y, w, h]` transformed via the control's owning viewport (`control.get_viewport().get_screen_transform() * logical_rect`, composing `SubViewportContainer` transforms recursively when inside a `SubViewport`).
- Click/hover/scroll/drag coordinates accept either:
  - A selector (`node_path`, `text`, or `unique_name` like `%TreasuryButton`), resolved by the bridge to the center of its `screen_rect`, OR
  - Explicit `{x, y}` with `coordinate_space: "screen" | "logical"` (default `"screen"`, matching PNG pixels so agents reading a screenshot can click exact pixels directly!).

### 7.3 Deterministic Input Injection
- **Selector resolution & actionability:**
  - `node_path` resolves via `root.get_node_or_null(...)`; `%UniqueName` searches unique-name nodes; `text` matches visible controls' trimmed text (BBCode stripped for `RichTextLabel`) using `text_match: "exact" | "contains"` (default `"exact"`).
  - If a selector matches multiple visible controls and `match_index` is omitted, return a strict ambiguity error containing up to 10 candidate `node_path`s.
  - Unless `force: true`, verify the target control is visible in tree, has non-zero `screen_rect`, is not `disabled`, auto-scroll it into view if nested inside a `ScrollContainer`, and verify it is not occluded at the resolved click point by a higher-layer/z-order visible `Control` with `mouse_filter == MOUSE_FILTER_STOP` (returning a structured `occluded` error with the blocking node's `node_path`).
- **Click (`click`):**
  1. Resolve target point `(x, y)` in window/screen coordinates and run actionability checks (unless coordinate-only or `force: true`).
  2. Optionally call `Input.warp_mouse(pos)` (safe because Godot runs inside an isolated virtual display; configurable via `warp_mouse: bool`, default `true` so hover tooltips/states trigger identically to real usage).
  3. Dispatch `InputEventMouseMotion` to `pos`, await `process_frame`.
  4. Dispatch `InputEventMouseButton` (`pressed = true`, button `left|right|middle`, optional `double_click`, modifiers), await `process_frame`.
  5. Dispatch `InputEventMouseButton` (`pressed = false`), await `process_frame`.
  6. Always release pressed buttons even on error (no stuck inputs).
- **Type (`type`):** Focus target `node_path` if supplied (via click), then for each Unicode character dispatch press+release `InputEventKey` with `unicode`, `keycode`, and `physical_keycode`, awaiting `process_frame` between events.
- **Key (`key`):** Parse key name (`"Escape"`, `"Tab"`, `"Enter"`, `"F1"`, `"Space"`, `"KeyA"` / `"A"`, etc.) + modifiers (`["ctrl", "shift", "alt", "meta"]`), dispatch press+release `InputEventKey`.
- **Scroll (`scroll`):** Move pointer to target (node or `{x, y}`), emit `MOUSE_BUTTON_WHEEL_UP`/`DOWN`/`LEFT`/`RIGHT` press+release for `steps` iterations.
- **Drag (`drag`):** Move to `from`, press button, interpolate `InputEventMouseMotion` across `steps` frames (default `8`) to `to`, release button.

### 7.4 Frame-Accurate Capture & Cropping
1. Await `RenderingServer.frame_post_draw` (after optional `settle_frames`, default `1`).
2. Read `var img := root.get_texture().get_image()`.
3. If `node_path` is provided: compute the node's `screen_rect` clamped to image bounds (plus optional `padding_px`, default `8`), and call `img = img.get_region(crop_rect)`.
4. Save PNG to `<output_path>` and return `{ path, image_size: [w, h], viewport_size, window_size, crop_rect }`.

### 7.5 Smart Waiting (`wait_until`)
Replaces brittle `for i in range(8): await process_frame` loops with deterministic condition polling checked every `process_frame` until satisfied or `timeout_ms` elapses (default `5000`):
- `node_exists`: `node_path` resolves to a valid node.
- `node_visible`: `node_path` resolves to a `CanvasItem` with `is_visible_in_tree() == true` and (for `Control`) non-zero size.
- `node_hidden`: `node_path` does not exist or `is_visible_in_tree() == false`.
- `text_contains`: `node_path`'s text (`text` / `get_parsed_text()`) contains `expected`.
- `layout_stable`: all visible `Control` rects under `root_path` (or full tree) remain unchanged for `stable_frames` consecutive frames (default `2`).
- `frames`: explicit N `process_frame` ticks (escape hatch when an animation/tick needs fixed frames).

### 7.6 UI Tree Serialization & Deterministic Layout Audit
- **`get_ui_tree`:** Walks `Control` nodes under `root_path` (default `/root`), filtering by `only_visible` (default `true`), `max_depth` (default `12`), and optional `interactive_only` (`BaseButton`, `LineEdit`, `TextEdit`, `OptionButton`, `SpinBox`, `Slider`, `TabBar`, `ItemList`, `Tree`, or `mouse_filter != IGNORE` with focus). Each node emits compact JSON:
  ```json
  {
    "path": "/root/Game/UI/GameHUD/TopBar/TreasuryButton",
    "name": "TreasuryButton",
    "class": "Button",
    "text": "1,420",
    "visible": true,
    "disabled": false,
    "focused": false,
    "mouse_filter": "stop",
    "logical_rect": [120, 8, 96, 32],
    "screen_rect": [133, 9, 107, 36],
    "children": []
  }
  ```
- **`audit_layout`:** Runs deterministic checks over visible `Control` nodes under `root_path` (default `/root`) and returns structured findings grouped by severity:
  1. `out_of_viewport`: visible control with `screen_rect` extending outside `[0, 0, viewport_w, viewport_h]` (ignoring controls intentionally clipped inside a `ScrollContainer` or `clip_contents` ancestor that is itself in-bounds!).
  2. `sibling_overlap`: two visible sibling controls under a non-overlay container whose `screen_rect` intersection exceeds `min_overlap_px` (default `4px`), excluding `Control`/`Panel` containers meant to layer children unless both are leaf interactive/text controls.
  3. `zero_size_visible`: visible leaf control (`Label`, `Button`, `RichTextLabel`, `TextureRect`, `LineEdit`, etc.) with `width <= 0` or `height <= 0`.
  4. `text_overflow`: `Label` / `Button` where `get_minimum_size().x > size.x + 1` (or `clip_text` / `text_overrun_behavior` actively truncating text) or `RichTextLabel` where content overflows non-scrolling height.

### 7.7 Evidence Provenance Tagging
Every action/observation response includes an `evidence_class` field:
- `"observed"` — read-only inspection (`get_ui_tree`, `audit_layout`, `screenshot`, `get_logs`, `get_property`).
- `"gui_input"` — exercised through Godot's real `Input.parse_input_event()` pipeline (`click`, `type`, `key`, `scroll`, `drag`).
- `"state_mutated"` — direct scene/script mutation via `godot_call` (plus session-level `session_mutated: true` sticky flag set whenever `godot_call` is used since last launch/reload, so agents and reviewers always know whether a screenshot came from pure user input or a fixture shortcut).

---

## 8. MCP Tool Surface

All tools are exposed via MCP `stdio` (`godot-runtime-mcp serve`). Every tool returns structured JSON (plus MCP `ImageContent` for `godot_screenshot` when `inline_image: true`). Every tool has a default timeout and returns actionable error messages on failure (including recent Godot stderr tail if the process crashed).

### Session Management
1. **`godot_launch`**
   - *Params:* `project_path` (required), `scene?` (`res://...`), `godot_executable?` (per-session override for multi-version Godot setups), `resolution?` (default `"1280x720"`), `locale?`, `renderer?` (`auto|vulkan|opengl3|software_vulkan|software_gl`), `gpu_index?`, `isolated_user_dir?` (default `true`), `auto_import?` (default `false`; when `true`, runs a locked `--headless --editor --import` if `.godot/` is missing), `extra_args?` (`string[]`), `launch_timeout_ms?` (default `30000`).
   - *Returns:* `{ session_id, pid, backend, renderer, fallback_used, fallback_reason?, gpu_device, godot_version, window_size, viewport_size, scene, artifacts_dir, bootstrap_warnings }`.
2. **`godot_list_sessions`**
   - *Params:* none.
   - *Returns:* active sessions with status, project path, scene, uptime, resolution, and `session_mutated` flag.
3. **`godot_reload`**
   - *Params:* `session_id?`, `scene?` (optional scene switch), `hard_restart?` (default `false`; `false` reloads `current_scene` in-place in `<1s` while preserving `session_mutated` if `godot_call` was used; `true` restarts the Godot process on the warm virtual display and resets `session_mutated: false`).
   - *Returns:* updated session metadata and current `session_mutated` flag.
4. **`godot_stop`**
   - *Params:* `session_id?` (or `all: true`).
   - *Returns:* `{ stopped_sessions, exit_codes }`. Gracefully sends `bridge/quit`, waits up to 3s, then sends `SIGTERM`/`SIGKILL` strictly to the session's process group (Godot + its virtual display) and cleans up temp runtime files (optionally preserving exported PNGs if user passed an explicit `output_path`).

### Observation & Verification
5. **`godot_get_ui_tree`**
   - *Params:* `session_id?`, `root_path?` (default `"/root"`), `only_visible?` (default `true`), `interactive_only?` (default `false`), `max_depth?` (default `12`).
   - *Returns:* `{ evidence_class: "observed", window_size, viewport_size, focused_path, tree }`.
6. **`godot_audit_layout`**
   - *Params:* `session_id?`, `root_path?` (default `"/root"`), `checks?` (subset of `["out_of_viewport", "sibling_overlap", "zero_size_visible", "text_overflow"]`, default all).
   - *Returns:* `{ evidence_class: "observed", summary: { total, by_type }, issues: [{ type, severity, node_path, other_node_path?, rect, detail }] }`.
7. **`godot_screenshot`**
   - *Params:* `session_id?`, `node_path?` (optional crop target), `padding_px?` (default `8`), `output_path?` (optional absolute path), `inline_image?` (default `true`), `settle_frames?` (default `1`).
   - *Returns:* JSON metadata (`{ evidence_class: "observed", session_mutated, path, image_size, window_size, viewport_size, crop_rect }`) + MCP `ImageContent` (PNG) when `inline_image` is true.
8. **`godot_get_logs`**
   - *Params:* `session_id?`, `since_cursor?` (integer sequence ID; if omitted, returns logs since the previous `godot_get_logs` call for that session), `level?` (`all|warnings|errors`), `limit?` (default `200`).
   - *Returns:* `{ evidence_class: "observed", next_cursor, entries: [{ seq, stream: "stdout"|"stderr", level, timestamp_ms, text }], truncated }`.

### Deterministic Interaction
9. **`godot_click`**
   - *Params:* `session_id?`, target (one of `node_path`, `text`, or `x`+`y`), `text_match?` (`"exact"|"contains"`, default `"exact"`), `match_index?` (optional 0-based disambiguator), `coordinate_space?` (`"screen"|"logical"`, default `"screen"`), `button?` (`"left"|"right"|"middle"`, default `"left"`), `double_click?` (default `false`), `modifiers?`, `warp_mouse?` (default `true`), `force?` (default `false`; bypasses disabled/occlusion checks).
   - *Returns:* `{ evidence_class: "gui_input", resolved_node_path?, clicked_screen_pos, focused_path }`.
10. **`godot_type`**
    - *Params:* `session_id?`, `text` (required), `node_path?` (optional click-to-focus before typing), `clear_first?` (default `false`, sends `Ctrl+A` + `Backspace` via key events), `submit?` (default `false`, presses `Enter`).
    - *Returns:* `{ evidence_class: "gui_input", focused_path, chars_sent }`.
11. **`godot_key`**
    - *Params:* `session_id?`, `key` (required, e.g. `"Escape"`, `"Tab"`, `"Enter"`, `"F5"`, `"Space"`, `"A"`), `modifiers?` (`["ctrl","shift","alt","meta"]`), `repeat?` (default `1`).
    - *Returns:* `{ evidence_class: "gui_input", focused_path }`.
12. **`godot_scroll`**
    - *Params:* `session_id?`, target (`node_path` or `x`+`y`), `direction` (`"up"|"down"|"left"|"right"`), `steps?` (default `3`), `coordinate_space?`.
    - *Returns:* `{ evidence_class: "gui_input", screen_pos, steps }`.
13. **`godot_drag`**
    - *Params:* `session_id?`, `from` (`{node_path}` or `{x, y}`), `to` (`{node_path}` or `{x, y}`), `button?` (default `"left"`), `steps?` (default `8`), `coordinate_space?`.
    - *Returns:* `{ evidence_class: "gui_input", from_screen_pos, to_screen_pos }`.
14. **`godot_wait_until`**
    - *Params:* `session_id?`, `condition` (`"node_exists"|"node_visible"|"node_hidden"|"text_contains"|"layout_stable"|"frames"`), `node_path?`, `text?`, `frames?`, `timeout_ms?` (default `5000`).
    - *Returns:* `{ evidence_class: "observed", satisfied: true, elapsed_ms, frames_waited }` (or structured timeout error with current node state).

### Escape Hatch (Fixture Setup & State Inspection)
15. **`godot_get_property`**
    - *Params:* `session_id?`, `node_path` (required), `property` (required, supports dotted path e.g. `"modulate.a"`).
    - *Returns:* `{ evidence_class: "observed", node_path, property, value }` (JSON-serialized Variant).
16. **`godot_call`**
    - *Params:* `session_id?`, `node_path` (required), `method` (required), `args?` (JSON array, default `[]`).
    - *Returns:* `{ evidence_class: "state_mutated", session_mutated: true, node_path, method, result }`.

---

## 9. CLI Commands & Configuration

### CLI Subcommands
- **`godot-runtime-mcp init`**
  1. Discovers Godot 4 executables (`PATH`, Steam default Linux/Windows paths, Flatpak, Scoop/Winget, `GODOT` env var); lets user confirm or enter a custom path.
  2. Checks system display backends on Linux (`weston` + GL renderer support, `Xvfb`, Mesa `lvp_icd*.json`). If missing, prints exact distro package install command (`dnf`, `apt`, `pacman`, etc.) and does not silently run `sudo`.
  3. Runs a 3–5 second **smoke probe** using an embedded minimal Godot fixture project (a `Control` + `ColorRect` + `Label`) across the backend/renderer priority matrix, verifying a non-blank rendered PNG and measuring wall time.
  4. Saves optimal defaults to `$XDG_CONFIG_HOME/godot-runtime-mcp/config.toml` (Linux) or `%APPDATA%\godot-runtime-mcp\config.toml` (Windows).
  5. Prints ready-to-paste MCP server configuration JSON for Claude Code, OpenCode, Cursor, and generic MCP clients.
- **`godot-runtime-mcp setup`**
  - Declarative multi-agent MCP installer supporting auto-detection across major coding agents (Claude Code, Codex, OpenCode, Antigravity, Gemini CLI, Cursor, VS Code, Cline, Windsurf, Zed, Pi, OMP, etc.).
  - Supports `--agents <list>`, `--all`, `--dry-run` (shows exact JSON/TOML changes without modifying disk), and `--uninstall`.
  - Performs idempotent config upserts with automatic backup before editing existing config files; also invoked optionally at the end of `init` (and by future `curl | sh` / PowerShell install scripts).
- **`godot-runtime-mcp doctor`**
  - Non-interactive diagnostic report (text or `--json`): configured Godot path & version, detected backends, Vulkan ICDs, GPU devices, smoke probe pass/fail + latency, and actionable remediation hints.
- **`godot-runtime-mcp probe`**
  - Re-runs the smoke probe matrix (optionally `--all` to benchmark every available backend/renderer/GPU combination) and prints a comparison table.
- **`godot-runtime-mcp serve`**
  - Starts the MCP server over `stdio`. Logs internal diagnostics exclusively to `stderr` (never `stdout`, which is reserved strictly for MCP JSON-RPC frames).

### `config.toml` Schema
```toml
[godot]
executable = "/home/efe/.local/share/Steam/steamapps/common/Godot Engine/godot.x11.opt.tools.64"

[display]
preferred_backend = "linux-weston-gl" # auto | linux-weston-gl | linux-xvfb | win32-desktop
preferred_renderer = "vulkan"         # auto | vulkan | opengl3 | software_vulkan | software_gl
gpu_index = 0                         # optional integer
default_resolution = "1280x720"
max_fps = 60

[session]
isolated_user_dir = true
launch_timeout_ms = 30000
command_timeout_ms = 10000
```

---

## 10. Process Lifecycle, Safety & Error Handling

- **Orphan prevention (Linux):**
  - Spawn virtual display (`weston` / `Xvfb`) and `godot` in dedicated process groups (`setsid` / `setpgid`) with `PR_SET_PDEATHSIG(SIGTERM)` where supported, so even if `godot-runtime-mcp` is killed with `SIGKILL`, the kernel signals child processes to exit.
  - Register `SIGINT` / `SIGTERM` handlers and `stdin` EOF detection in `serve` mode; on shutdown, iterate all active sessions and cleanly tear down Godot → virtual display → temp directories.
- **Process isolation:** Only PIDs/PGIDs spawned by a `ManagedSession` are ever signaled. Never runs `pkill` by process name.
- **Crash & hang diagnostics:** If Godot exits unexpectedly during launch or mid-session, or a bridge call times out:
  - Return a structured MCP error containing `exit_code`, `signal` (if any), `backend`, `renderer`, and the last 40 lines of Godot `stdout`/`stderr` + compositor stderr.
  - Mark the session as dead and clean up its virtual display.
- **Log ring buffer:** Supervisor reads Godot's `stdout` and `stderr` pipes asynchronously into a bounded ring buffer (e.g., 4,000 lines per session) with monotonically increasing `seq` IDs, classifying Godot `ERROR:` / `SCRIPT ERROR:` / `WARNING:` lines automatically.

---

## 11. Verification & Testing Strategy

1. **Rust unit tests (`cargo test`):**
   - Config parsing/serialization, Godot binary discovery heuristics, resolution parser, JSON-RPC framing/auth handshake, log ring buffer & cursor pagination, MCP tool schema validation, command timeout & error formatting.
2. **Fixture-based integration tests (real Godot 4 + virtual display):**
   - Ship a tiny self-contained Godot 4 fixture project inside `tests/fixtures/sample_ui/` (with an `[autoload]` singleton, buttons, `LineEdit`, `ScrollContainer`, intentional overlapping/clipped controls for `audit_layout`, and a `CanvasLayer` + `SubViewport` test case).
   - Verify end-to-end: launch on `weston-gl` AND `xvfb`, verify autoload booted, `get_ui_tree`, `audit_layout` catches all 4 defect classes, `click`/`type`/`key`/`scroll`/`drag` mutate UI state, `wait_until` resolves deterministically, `screenshot` (full + cropped) produces valid non-black PNGs at exact dimensions, `reload` resets state, and `stop` leaves zero orphan processes (`weston`, `Xvfb`, `godot`).
3. **Live validation on Magnate (`/home/efe/magnate`):**
   - Run `godot-runtime-mcp doctor` and `serve` against Magnate: open `res://scenes/game.tscn`, capture full & cropped UI panels, inspect UI tree, click HUD buttons, verify zero desktop windows, zero focus steal, and fast persistent-session turnaround.

---

## 12. Repository Structure & What's Left to the Builder

Proposed crate layout (builder may refine internal module splits as needed):
```text
godot-runtime-mcp/
├── Cargo.toml
├── LICENSE                      # MIT
├── README.md
├── skills/
│   └── godot-runtime-mcp/
│       └── SKILL.md             # Companion agent skill (installable via `npx skills add`)
├── docs/
│   └── superpowers/specs/2026-12-06-godot-runtime-mcp-design.md
├── bridge/
│   └── mcp_bridge.gd            # Embedded via include_str!
├── src/
│   ├── main.rs                  # CLI entry (init, setup, doctor, probe, serve)
│   ├── config.rs                # config.toml load/save & Godot discovery
│   ├── setup.rs                 # Declarative multi-agent MCP config installer
│   ├── probe.rs                 # Embedded smoke-probe fixture & backend matrix tester
│   ├── display/
│   │   ├── mod.rs               # DisplayBackend trait & selector
│   │   ├── linux_weston.rs      # Headless Weston GL backend
│   │   ├── linux_xvfb.rs        # Xvfb + OpenGL3/lavapipe backend
│   │   └── windows_desktop.rs   # v1.1 Win32 CreateDesktopW stub (#[cfg(windows)])
│   ├── bridge/
│   │   ├── mod.rs               # Bridge TCP listener, NDJSON framing, auth handshake
│   │   └── protocol.rs          # Typed request/response structs
│   ├── session/
│   │   ├── mod.rs               # SessionManager, ManagedSession, process groups
│   │   └── logs.rs              # Bounded async log ring buffer & severity classifier
│   └── mcp/
│       ├── mod.rs               # MCP stdio server & tool router
│       └── tools.rs             # Tool schemas & handlers
└── tests/
    ├── fixtures/sample_ui/      # Minimal Godot 4 fixture project for integration tests
    └── integration_*.rs
```

### Explicitly Left to the Builder
- Choice of Rust MCP crate (`rmcp` vs. lightweight custom MCP stdio JSON-RPC handler) and CLI crate (`clap` derive).
- Exact internal async task topology (`tokio` channels/locks) within `SessionManager` and `BridgeClient`.
- Exact heuristic thresholds for `audit_layout` false-positive avoidance (e.g., ignoring invisible/transparent background `Control`s, handling `MarginContainer`/`CenterContainer` wrappers) as long as all 4 defect categories pass fixture tests with zero false positives on clean layouts.
- GitHub Actions CI workflow setup (Linux `cargo test` + `clippy` + `fmt` + Windows `cargo check --target x86_64-pc-windows-msvc` compile verification for the v1.1 stub).
