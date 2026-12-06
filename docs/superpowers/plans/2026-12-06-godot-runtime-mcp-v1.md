# `godot-runtime-mcp` v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `godot-runtime-mcp` v1: a single static Rust binary providing a zero-focus-steal virtual-display supervisor (Linux headless Weston GL + Xvfb/software, with a compiling Windows v1.1 stub), an embedded `--script` Godot 4 runtime bridge, a 16-tool MCP `stdio` server, and `init`/`setup`/`doctor`/`probe` CLI commands.

**Architecture:** The Rust supervisor manages per-session isolated virtual displays (`DisplayBackend` trait), spawns Godot 4 with an embedded GDScript bridge (`bridge/mcp_bridge.gd`) injected via `--script`, and communicates over loopback TCP (`127.0.0.1:0`) using authenticated newline-delimited JSON-RPC 2.0. The MCP `stdio` server exposes 16 high-signal observation, layout-audit, input-injection, screenshot, log, and escape-hatch tools with strict evidence provenance (`observed` / `gui_input` / `state_mutated`).

**Tech Stack:** Rust (2021 edition, `tokio`, `clap`, `serde`, `serde_json`, `toml`, `thiserror`, `async-trait`, `rand`, `base64`, `dirs`, `fs2`, `libc`, `png`), Godot 4.2+ / 4.3+ GDScript (`extends SceneTree`), Linux `weston` (headless GL) & `Xvfb` (X11/OpenGL3/lavapipe).

**Spec:** `docs/superpowers/specs/2026-12-06-godot-runtime-mcp-design.md`

## Global Constraints

- Zero desktop disruption: always strip `DISPLAY`, `WAYLAND_DISPLAY`, and `WAYLAND_SOCKET` from the Godot child environment before injecting the virtual backend's display variable; always pass `--single-window`, `--audio-driver Dummy`, and `--accessibility-driver dummy`.
- Zero target-project pollution: never modify target Godot repositories or `project.godot`; inject `bridge/mcp_bridge.gd` from a per-session temp directory via `--script` and isolate `user://` via `XDG_DATA_HOME`/`XDG_CONFIG_HOME`/`XDG_CACHE_HOME` when `isolated_user_dir: true`.
- Strict stdout purity in `serve` mode: `stdout` carries ONLY MCP JSON-RPC frames; all internal diagnostics go strictly to `stderr`.
- Process safety: never call `pkill` by process name; only signal PIDs/PGIDs owned by `ManagedSession`, using `setsid`/`setpgid` + `PR_SET_PDEATHSIG(SIGTERM)` on Linux.
- Honest provenance: `godot_call` sets `evidence_class: "state_mutated"` and sticky `session_mutated: true`; `godot_reload(hard_restart: false)` keeps `session_mutated: true`; only `hard_restart: true` resets `session_mutated: false`.
- Windows v1 boundary: `Win32DesktopBackend` under `#[cfg(windows)]` is a minimal compiling stub returning `UnsupportedInV1` while keeping `DisplayBackend::spawn_godot` ready for v1.1.
- Weston headless flags: always pass `--backend=headless --renderer=gl --idle-time=0 --no-config` (plus `--shell=kiosk` with automatic retry without `--shell=kiosk` if rejected).
- Godot version floor: 4.3+ primary Wayland path; 4.2+ X11/`Xvfb` fallback.

## Review Focus

1. **Wrong token or garbage connection on the supervisor's bridge TCP port:** Supervisor rejects non-matching handshakes/garbage without crashing or consuming the session slot, and keeps accepting until the real Godot bridge connects or `launch_timeout_ms` expires (pinned in Task 3).
2. **Non-UTF8 Godot output and large (>1 MiB) NDJSON UI-tree responses:** Log collector decodes lossy UTF-8 without panicking; bridge NDJSON framing buffers dynamically up to a 32 MiB cap so large UI trees never truncate mid-JSON (pinned in Task 3).
3. **Target Godot project crash during startup under `renderer: "auto"`:** `SessionManager` classifies display/WSI failures separately from project/GDScript crashes so a syntax error or missing scene fails fast with stderr tail instead of cascading through fallback backends (pinned in Task 5).
4. **Abrupt MCP client disconnect (stdin EOF) with multiple active sessions:** `serve` catches EOF, tears down every active session and its process group, and exits cleanly with zero orphan `godot`/`weston`/`Xvfb` processes (pinned in Task 6).
5. **Pre-existing user agent configs with sibling MCP servers or malformed syntax:** `setup` preserves unrelated keys verbatim, writes a `.bak` backup before modifying, and aborts cleanly without corrupting malformed files (pinned in Task 7).

---

### Task 1: Crate Scaffold, Error Types, Config & Godot Discovery

**Files:**
- Create: `Cargo.toml`
- Create: `.gitignore`
- Create: `LICENSE`
- Create: `src/lib.rs`
- Create: `src/error.rs`
- Create: `src/config.rs`
- Create: `src/main.rs`

**Interfaces:**
- Consumes: none (foundation task)
- Produces:
  - `pub enum McpError` in `src/error.rs` (variants: `Config`, `GodotNotFound`, `DisplayBackend`, `UnsupportedInV1`, `BridgeAuth`, `BridgeDisconnected`, `BridgeRpc { code: i64, message: String, data: Option<serde_json::Value> }`, `Timeout`, `SessionNotFound`, `AmbiguousSession`, `ProcessCrashed`, `Io`)
  - `pub type Result<T> = std::result::Result<T, McpError>;`
  - `pub enum BackendKind { Auto, LinuxWestonGl, LinuxXvfb, Win32Desktop }`
  - `pub enum RendererMode { Auto, Vulkan, Opengl3, SoftwareVulkan, SoftwareGl }`
  - `pub struct Resolution { pub width: u32, pub height: u32 }` with `Resolution::parse(s: &str) -> Result<Self>` and `Display`
  - `pub struct AppConfig { pub godot: GodotConfig, pub display: DisplayConfig, pub session: SessionConfig }` with `load_config(path: Option<&Path>) -> Result<Option<AppConfig>>`, `save_config(path: Option<&Path>, cfg: &AppConfig) -> Result<PathBuf>`, `default_config_path() -> Result<PathBuf>`
  - `pub struct DiscoveredGodot { pub path: PathBuf, pub version: Option<String>, pub source: String }`
  - `pub fn discover_godot_executables() -> Vec<DiscoveredGodot>`
  - `pub fn resolve_godot_executable(override_path: Option<&Path>, env_override: Option<&str>, config: Option<&AppConfig>) -> Result<PathBuf>`

- [ ] **Step 1: Create repo metadata (`Cargo.toml`, `.gitignore`, `LICENSE`)**

Create `Cargo.toml` for package `godot-runtime-mcp` (`version = "0.1.0"`, `edition = "2021"`, `license = "MIT"`, lib + bin `godot-runtime-mcp`) with dependencies: `tokio` (`full`), `clap` (`derive`), `serde` (`derive`), `serde_json`, `toml`, `thiserror`, `async-trait`, `rand`, `base64`, `dirs`, `fs2`, `png`, and `[target.'cfg(unix)'.dependencies] libc = "0.2"`. Add `[dev-dependencies] tempfile = "3"`.
Create `.gitignore` ignoring `/target`, `/.superpowers/`, `*.bak`, and `tests/fixtures/**/.godot/`.
Create MIT `LICENSE` (`2026 Bekir Efe Ozturk`).

- [ ] **Step 2: Write unit tests for `Resolution`, `AppConfig`, and executable resolution in `src/config.rs`**

Add `#[cfg(test)] mod tests` verifying:
- `test_resolution_parse_valid`: `"1280x720"` -> `1280, 720`; `"1920X1080"` -> `1920, 1080`.
- `test_resolution_parse_invalid`: `"0x720"`, `"1280x0"`, `"abc"`, `"1280"`, `"20000x20000"` all return `Err(McpError::Config(_))`.
- `test_config_toml_roundtrip`: `save_config` -> `load_config` preserves `executable`, `preferred_backend`, `preferred_renderer`, `gpu_index`, `default_resolution`, `max_fps`, `isolated_user_dir`, `launch_timeout_ms`, `command_timeout_ms`.
- `test_load_missing_config_returns_none`: non-existent path returns `Ok(None)`.
- `test_resolve_godot_executable_precedence`: override path beats env var, env var beats config, config beats discovery; non-existent explicit override returns `Err(McpError::GodotNotFound(_))`.

- [ ] **Step 3: Implement `src/error.rs`, `src/config.rs`, `src/lib.rs`, and `src/main.rs` CLI skeleton**

Implement `McpError` with `thiserror::Error` and helper `to_error_json(&self) -> serde_json::Value`.
Implement `AppConfig` with SDD Section 9 defaults (`default_resolution = "1280x720"`, `max_fps = 60`, `isolated_user_dir = true`, `launch_timeout_ms = 30_000`, `command_timeout_ms = 10_000`).
Implement `discover_godot_executables()` scanning `GODOT_RUNTIME_MCP_GODOT`, `GODOT`, `PATH` (`godot`, `godot4`, `godot-mono`), Steam Linux (`~/.local/share/Steam/steamapps/common/Godot Engine/godot.x11.opt.tools.64` and `godot*`), and Flatpak (`org.godotengine.Godot`), deduplicating by canonical path and probing `--version` with a short timeout.
Implement `src/main.rs` with `clap` derive subcommands (`Init`, `Setup`, `Doctor`, `Probe`, `Serve`) printing a placeholder message until wired in Tasks 6–7.

- [ ] **Step 4: Run tests and verify compilation**

Run: `cargo test --lib`
Expected: PASS (all config tests pass, zero compiler warnings).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock .gitignore LICENSE src/
git commit -m "feat: scaffold crate, error types, config, and Godot discovery"
```

---

### Task 2: Display Backends & Process Group Management

**Files:**
- Create: `src/session/mod.rs` (initial export for `process`)
- Create: `src/session/process.rs`
- Create: `src/display/mod.rs`
- Create: `src/display/linux_weston.rs`
- Create: `src/display/linux_xvfb.rs`
- Create: `src/display/windows_desktop.rs`
- Modify: `src/lib.rs` (export `pub mod display; pub mod session;`)

**Interfaces:**
- Consumes: `McpError`, `Result`, `BackendKind`, `RendererMode`, `Resolution` from Task 1
- Produces:
  - `pub struct DisplaySpec { pub width: u32, pub height: u32, pub renderer: RendererMode, pub gpu_index: Option<u32>, pub session_dir: PathBuf }`
  - `pub struct DisplayLaunchContext { pub env_vars: Vec<(String, String)>, pub env_remove: Vec<String>, pub godot_args: Vec<String>, pub backend_name: String, pub effective_renderer: String }`
  - `pub struct GodotCommandSpec { pub executable: PathBuf, pub args: Vec<String>, pub env_vars: Vec<(String, String)>, pub env_remove: Vec<String>, pub cwd: Option<PathBuf> }`
  - `pub struct ManagedChild` in `src/session/process.rs` with `spawn_isolated(cmd: tokio::process::Command) -> Result<Self>`, `id(&self) -> Option<u32>`, `take_stdout/stderr`, `try_wait`, `wait`, `terminate_group(&mut self, grace: Duration) -> Result<Option<i32>>` (sends `SIGTERM` to `-pgid`, waits `grace`, then `SIGKILL` to `-pgid`; `Drop` sends `SIGKILL` to `-pgid` if still alive)
  - `#[async_trait] pub trait DisplayBackend: Send + Sync { async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext>; fn spawn_godot(&self, cmd: &GodotCommandSpec, ctx: &DisplayLaunchContext) -> Result<ManagedChild>; fn is_alive(&mut self) -> bool; fn stderr_tail(&self) -> String; async fn stop(&mut self) -> Result<()>; }`
  - `pub struct BackendAttempt { pub backend: BackendKind, pub renderer: RendererMode }`
  - `pub fn plan_backend_attempts(preferred_backend: BackendKind, requested_renderer: RendererMode) -> Vec<BackendAttempt>`
  - `pub fn create_backend(kind: BackendKind) -> Result<Box<dyn DisplayBackend>>`
  - `pub fn find_lavapipe_icd() -> Option<PathBuf>`

- [ ] **Step 1: Write unit tests for backend planning, env isolation, and process group teardown**

In `src/display/mod.rs`:
- `test_plan_auto_cascades_in_priority_order`: `(Auto, Auto)` yields `[(LinuxWestonGl, Vulkan), (LinuxWestonGl, Opengl3), (LinuxXvfb, SoftwareGl), (LinuxXvfb, SoftwareVulkan)]` on Linux.
- `test_plan_explicit_vulkan_does_not_downgrade`: `(LinuxWestonGl, Vulkan)` yields ONLY `[(LinuxWestonGl, Vulkan)]` (never falls back to OpenGL3/software).
- `test_plan_software_renderer_switches_to_xvfb`: `(LinuxWestonGl, SoftwareVulkan)` yields `[(LinuxXvfb, SoftwareVulkan)]`; `(LinuxWestonGl, SoftwareGl)` yields `[(LinuxXvfb, SoftwareGl)]`.
- `test_env_remove_always_strips_host_display_vars`: verify both `LinuxWestonGlBackend` and `LinuxXvfbBackend` context builders include `"DISPLAY"`, `"WAYLAND_DISPLAY"`, `"WAYLAND_SOCKET"` in `env_remove`.
In `src/session/process.rs`:
- `test_managed_child_terminates_process_group_without_orphans`: spawn a `sh -c "sleep 60 & sleep 60"` child via `ManagedChild::spawn_isolated`, record its PGID, call `terminate_group`, verify neither parent nor background `sleep 60` survives (`kill(-pgid, 0)` returns `ESRCH`).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib display process`
Expected: FAIL (modules/functions not implemented).

- [ ] **Step 3: Implement `ManagedChild` (`src/session/process.rs`)**

Use `tokio::process::Command` with `unsafe { cmd.pre_exec(...) }` on `#[cfg(unix)]` calling `libc::setsid()` and `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)` (on `target_os = "linux"`). Store `pgid: i32` and `reaped: bool`. Implement `terminate_group` sending `SIGTERM` to `-pgid`, polling `try_wait` up to `grace`, escalating to `SIGKILL` on `-pgid`, and reaping. Implement `Drop` sending `SIGKILL` to `-pgid` if `!self.reaped`.

- [ ] **Step 4: Implement `DisplayBackend`, `LinuxWestonGlBackend`, `LinuxXvfbBackend`, and `Win32DesktopBackend`**

- `LinuxWestonGlBackend`:
  - Picks writable `XDG_RUNTIME_DIR` (uses existing env if writable dir, else creates `session_dir/xdg-runtime` with `0700` permissions).
  - Socket name `godot-mcp-<pid>-<8hex>`.
  - Spawns `weston --backend=headless --renderer=gl --idle-time=0 --no-config --shell=kiosk --width=<W> --height=<H> --socket=<sock>` via `ManagedChild::spawn_isolated`, collecting stderr asynchronously into a bounded buffer.
  - Polls `<runtime_dir>/<sock>` existence + `UnixStream::connect` check up to 5s; if Weston exits early with `--shell` / `kiosk` error in stderr, retries once without `--shell=kiosk`.
  - Sets `godot_args`: for `Vulkan` -> `["--display-driver", "wayland", "--rendering-driver", "vulkan"]` (+ `["--gpu-index", N]` if `gpu_index` set); for `Opengl3` -> `["--display-driver", "wayland", "--rendering-driver", "opengl3", "--rendering-method", "gl_compatibility"]`.
- `LinuxXvfbBackend`:
  - Creates a pipe (`libc::pipe`), passes write-end FD to `Xvfb -displayfd <fd> -screen 0 <W>x<H>x24 -nolisten tcp` (clearing `FD_CLOEXEC` on write-end in `pre_exec`), reads the allocated display number (`":<N>"`) with 5s timeout.
  - Sets `env_vars` with `DISPLAY=:<N>`, plus `LIBGL_ALWAYS_SOFTWARE=1` for `SoftwareGl`, or `VK_ICD_FILENAMES=<lavapipe_icd>` for `SoftwareVulkan` (using `find_lavapipe_icd()` searching `/usr/share/vulkan/icd.d/lvp_icd.*.json` and `/etc/vulkan/icd.d/`).
  - Sets `godot_args`: `--display-driver x11` + `--rendering-driver opengl3 --rendering-method gl_compatibility` (for `Opengl3`/`SoftwareGl`) or `--rendering-driver vulkan` (for `Vulkan`/`SoftwareVulkan`).
- `Win32DesktopBackend`: under `#[cfg(windows)]`, implements `DisplayBackend` returning `Err(McpError::UnsupportedInV1(...))`.
- Default `spawn_godot` helper for Unix backends applies `ctx.env_remove` then `cmd.env_remove` then `ctx.env_vars` then `cmd.env_vars`, prepends `ctx.godot_args` + `cmd.args`, and spawns via `ManagedChild::spawn_isolated`.

- [ ] **Step 5: Add live Linux virtual-display smoke tests (skip gracefully if binary missing)**

Add integration tests in `src/display/linux_weston.rs` and `src/display/linux_xvfb.rs` that start the backend at `320x240`, assert `is_alive()`, call `stop()`, and assert `!is_alive()`.

- [ ] **Step 6: Run tests and verify pass**

Run: `cargo test --lib display process`
Expected: PASS (all unit + live Linux display backend tests pass).

- [ ] **Step 7: Commit**

```bash
git add src/lib.rs src/session/ src/display/
git commit -m "feat: add DisplayBackend trait, Weston/Xvfb backends, and PGID process manager"
```

---

### Task 3: Async Log Ring Buffer & Bridge TCP JSON-RPC Client

**Files:**
- Create: `src/session/logs.rs`
- Create: `src/bridge/mod.rs`
- Create: `src/bridge/protocol.rs`
- Modify: `src/session/mod.rs` (export `pub mod logs;`)
- Modify: `src/lib.rs` (export `pub mod bridge;`)

**Interfaces:**
- Consumes: `McpError`, `Result` from Task 1
- Produces:
  - `pub enum LogStream { Stdout, Stderr }`
  - `pub enum LogLevel { Info, Warning, Error }`
  - `pub struct LogEntry { pub seq: u64, pub stream: LogStream, pub level: LogLevel, pub timestamp_ms: u64, pub text: String }`
  - `pub struct LogQueryResult { pub next_cursor: u64, pub entries: Vec<LogEntry>, pub truncated: bool }`
  - `pub struct LogBuffer` (thread-safe `Arc<Mutex<...>>` inner, default capacity `4_000`) with `new(capacity: usize)`, `push_line(stream, text)`, `spawn_pipe_reader<R: AsyncRead + Unpin + Send + 'static>(reader: R, stream: LogStream)`, `read_since(since_cursor: Option<u64>, level_filter: &str, limit: usize) -> LogQueryResult`, `tail(n: usize) -> Vec<LogEntry>`
  - `pub struct BridgeHello { pub token: String, pub godot_version: String, pub display_driver: String, pub rendering_driver: String, pub gpu_device: Option<String>, pub viewport_size: [u32; 2], pub window_size: [u32; 2], pub scene: String, pub bootstrap_warnings: Vec<String> }`
  - `pub struct BridgeListener` with `bind() -> Result<Self>`, `port(&self) -> u16`, `token(&self) -> &str`, `accept_hello(self, timeout: Duration) -> Result<(BridgeClient, BridgeHello)>`
  - `pub struct BridgeClient` with `call(&self, method: &str, params: serde_json::Value, timeout: Duration) -> Result<serde_json::Value>`

- [ ] **Step 1: Write unit tests for `LogBuffer` and `BridgeListener`/`BridgeClient` (including Review Focus #1 and #2)**

In `src/session/logs.rs`:
- `test_log_buffer_cursor_and_truncation`: push 5 lines into capacity-3 buffer -> `read_since(Some(0), "all", 10)` returns last 3 lines with `truncated: true`, `next_cursor: 5`; subsequent `read_since(None, "all", 10)` returns empty with `truncated: false`.
- `test_log_buffer_severity_classification`: `"ERROR: boom"` -> `Error`, `"SCRIPT ERROR: nil"` -> `Error`, `"WARNING: slow"` -> `Warning`, `"hello"` -> `Info`.
- `test_log_pipe_reader_handles_non_utf8_bytes` *(Review Focus #2)*: feed `b"ok\n\xff\xfe bad utf8\n"` into a duplex stream and assert 2 decoded entries without panic.

In `src/bridge/mod.rs`:
- `test_bridge_rejects_wrong_token_and_garbage_then_accepts_valid_hello` *(Review Focus #1)*: connect client 1 sending garbage `"NOT JSON\n"`, connect client 2 sending `bridge/hello` with wrong token, then connect client 3 with valid token -> `accept_hello` rejects clients 1 & 2 silently/cleanly and succeeds with client 3!
- `test_bridge_roundtrip_and_large_frame` *(Review Focus #2)*: send a request and return a >2 MiB JSON payload over NDJSON -> `BridgeClient::call` parses it intact without truncation; also verify >32 MiB frame returns an error rather than OOMing.
- `test_bridge_call_timeout_and_disconnect`: stalled peer triggers `Err(McpError::Timeout(_))`; dropped peer triggers `Err(McpError::BridgeDisconnected(_))`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib logs bridge`
Expected: FAIL.

- [ ] **Step 3: Implement `src/session/logs.rs`**

Use `VecDeque<LogEntry>` bounded at `capacity`, tracking `next_seq: u64`, `dropped_before_seq: u64`, and `last_read_cursor: u64`. `spawn_pipe_reader` reads raw bytes by `\n` via `tokio::io::BufReader::read_until(b'\n', ...)` and converts via `String::from_utf8_lossy` trimming `\r\n`.

- [ ] **Step 4: Implement `src/bridge/protocol.rs` and `src/bridge/mod.rs`**

- `BridgeListener::bind()` binds `tokio::net::TcpListener::bind("127.0.0.1:0")` and generates a 32-byte (64-hex-char) random token via `rand`.
- `accept_hello` loops within remaining deadline accepting TCP sockets, reading the first NDJSON line (capped at 1 MiB for hello), validating `method == "bridge/hello"` and constant-time-comparable `params.token == expected_token`; invalid peers are dropped while the accept loop continues until valid hello or deadline expiry.
- `BridgeClient` serializes outgoing requests behind an internal `tokio::sync::Mutex` (1 in-flight request per connection matching bridge FIFO ordering) with monotonic `id: u64`, reading lines dynamically via `read_until(b'\n', ...)` capped at `32 * 1024 * 1024` bytes.

- [ ] **Step 5: Run tests and verify pass**

Run: `cargo test --lib logs bridge`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/lib.rs src/session/ src/bridge/
git commit -m "feat: add async log ring buffer and authenticated TCP JSON-RPC bridge"
```

---

### Task 4: Embedded Godot 4 Runtime Bridge & Fixture Project

**Files:**
- Create: `bridge/mcp_bridge.gd`
- Create: `tests/fixtures/sample_ui/project.godot`
- Create: `tests/fixtures/sample_ui/autoload/test_state.gd`
- Create: `tests/fixtures/sample_ui/scenes/main.gd`
- Create: `tests/fixtures/sample_ui/scenes/main.tscn`

**Interfaces:**
- Consumes: TCP handshake & NDJSON JSON-RPC 2.0 contract from Task 3 (`GODOT_RUNTIME_MCP_PORT`, `GODOT_RUNTIME_MCP_TOKEN`, optional `GODOT_RUNTIME_MCP_SCENE`)
- Produces:
  - `bridge/mcp_bridge.gd` handling JSON-RPC methods:
    - `get_ui_tree(root_path?, only_visible?, interactive_only?, max_depth?)`
    - `audit_layout(root_path?, checks?)`
    - `screenshot(output_path, node_path?, padding_px?, settle_frames?)`
    - `click(node_path?, text?, text_match?, match_index?, x?, y?, coordinate_space?, button?, double_click?, modifiers?, warp_mouse?, force?)`
    - `type(text, node_path?, clear_first?, submit?)`
    - `key(key, modifiers?, repeat?)`
    - `scroll(node_path?, x?, y?, direction, steps?, coordinate_space?)`
    - `drag(from, to, button?, steps?, coordinate_space?)`
    - `wait_until(condition, node_path?, text?, frames?, timeout_ms?)`
    - `get_property(node_path, property)`
    - `call(node_path, method, args?)`
    - `reload_scene(scene?)`
    - `quit()`
  - `tests/fixtures/sample_ui/` Godot 4 fixture project exercising autoloads, buttons, text input, scrolling, occlusion modal, and toggleable layout defects.

- [ ] **Step 1: Create the minimal Godot 4 fixture project (`tests/fixtures/sample_ui/`)**

Create `tests/fixtures/sample_ui/project.godot` (`config_version=5`, `run/main_scene="res://scenes/main.tscn"`, `[autoload] TestState="*res://autoload/test_state.gd"`, `[display] window/stretch/mode="canvas_items"`, `window/stretch/aspect="expand"`, `window/size/viewport_width=1280`, `window/size/viewport_height=720`).
Create `autoload/test_state.gd` (`extends Node`, `var boot_count: int = 1`, `var counter: int = 0`, `func bump(delta: int = 1) -> int`).
Create `scenes/main.tscn` + `scenes/main.gd` containing:
- `StatusLabel` (`Label`, starts `"Ready"`)
- `ActionButton` (`Button`, unique name `%ActionButton`, text `"Increment"`, increments `TestState.counter` and updates `StatusLabel` to `"Count: %d"`)
- `DisabledButton` (`Button`, text `"Disabled"`, `disabled = true`)
- `DuplicateRow` with two visible buttons both titled `"Dup"` (tests strict ambiguity error + `match_index`)
- `NameInput` (`LineEdit`, placeholder `"Enter name"`) updating `StatusLabel` on `text_submitted`
- `ScrollBox` (`ScrollContainer`, fixed `240x120`) with a `VBoxContainer` containing 10 buttons (`Item 0` .. `Item 9`), where `Item 9` starts scrolled out of view (tests auto-scroll-into-view and `scroll`)
- `ModalOverlay` (`ColorRect` / `Panel`, hidden by default, `mouse_filter = STOP`, covers `ActionButton` when shown via `show_modal(true)` to test occlusion detection and `force: true`)
- `DefectPanel` (`Control`, hidden by default, shown via `show_defects(true)`) containing 4 intentional defects:
  1. `OffscreenLabel` positioned at `x = 1250, w = 200` (`out_of_viewport`)
  2. `OverlapA` and `OverlapB` sibling buttons overlapping by `40x20` (`sibling_overlap`)
  3. `ZeroSizeLabel` visible with `custom_minimum_size = Vector2(0, 0)` and `size = Vector2(0, 0)` (`zero_size_visible`)
  4. `ClippedLabel` with `clip_text = true`, fixed width `30`, text `"Very Long Clipped Text String"` (`text_overflow`)
- Expose helper methods on root `Main` (`show_modal(bool)`, `show_defects(bool)`, `get_scroll_v() -> int`) for deterministic testing via `godot_call`/`godot_get_property`.

- [ ] **Step 2: Implement `bridge/mcp_bridge.gd`**

Write `bridge/mcp_bridge.gd` (`extends SceneTree`) cleanly structured with helper functions:
- `_initialize()` -> `call_deferred("_start")`.
- `_start()`:
  - Check `DisplayServer.get_name() == "headless"` -> `push_error(...)`, `quit(2)`.
  - Parse `GODOT_RUNTIME_MCP_PORT`, `GODOT_RUNTIME_MCP_TOKEN`, `GODOT_RUNTIME_MCP_SCENE`.
  - `_bootstrap_autoloads()`: iterate `ProjectSettings.get_property_list()`, match `autoload/*` with leading `*`, instantiate `.tscn`/`.scn` or `.gd`, add to `root`, record errors into `_bootstrap_warnings`.
  - `_load_scene(scene_path)`: instantiate scene, `root.add_child(scene)`, set `current_scene = scene`.
  - Connect `StreamPeerTCP` to `127.0.0.1:<port>`, poll until `STATUS_CONNECTED` (timeout 5s), send `bridge/hello` JSON-RPC notification with `token`, `godot_version` (`Engine.get_version_info()["string"]`), `display_driver` (`DisplayServer.get_name()`), `rendering_driver` (`RenderingServer.get_current_rendering_driver_name()`), `gpu_device` (`RenderingServer.get_video_adapter_name()`), `viewport_size`, `window_size`, `scene`, and `bootstrap_warnings`.
- `_process(_delta)`: poll `_peer`, buffer incoming UTF-8 bytes into `_rx_buf`, split on `\n`, enqueue decoded JSON requests into `_queue`; when `!_busy` and `!_queue.is_empty()`, pop FIFO and call `_dispatch(req)`.
- Coordinate space helpers:
  - `_control_logical_rect(c: Control) -> Rect2`
  - `_control_screen_rect(c: Control) -> Rect2` (transforms via `c.get_viewport().get_screen_transform()`, walking up parent `SubViewportContainer`s if inside a `SubViewport`).
- Selector & actionability helpers:
  - `_resolve_control(params)` supporting `node_path`, `%UniqueName`, `text` (strips BBCode for `RichTextLabel` via `get_parsed_text()`, trims, supports `text_match: "exact" | "contains"`), strict ambiguity check returning error code `-32010` with candidate paths array unless `match_index` provided.
  - `_ensure_scrolled_into_view(c: Control)`: walks ancestors for `ScrollContainer` and calls `ensure_control_visible(c)` + awaits 1 `process_frame`.
  - `_find_occluder(target: Control, screen_point: Vector2) -> Control`: walks visible `Control`s in reverse draw order (respecting `CanvasLayer.layer` and `z_index` / tree order) checking `MOUSE_FILTER_STOP` containing `screen_point` that is neither `target` nor a descendant/ancestor of `target`.
- Implement all 13 RPC handlers (`get_ui_tree`, `audit_layout`, `screenshot`, `click`, `type`, `key`, `scroll`, `drag`, `wait_until`, `get_property`, `call`, `reload_scene`, `quit`) matching SDD Sections 7 & 8.
- `_variant_to_json(v)` safely serializing primitives, `Vector2`/`Vector2i`/`Vector3`/`Rect2`/`Color`/`NodePath`/`Array`/`Dictionary`, and falling back to `str(v)` for `Object`s.

- [ ] **Step 3: Syntax-check `bridge/mcp_bridge.gd` and fixture scripts with real Godot 4**

Run:
```bash
GODOT="$HOME/.local/share/Steam/steamapps/common/Godot Engine/godot.x11.opt.tools.64"
"$GODOT" --headless --path tests/fixtures/sample_ui --check-only --script "$PWD/bridge/mcp_bridge.gd"
"$GODOT" --headless --path tests/fixtures/sample_ui --check-only --script res://scenes/main.gd
"$GODOT" --headless --path tests/fixtures/sample_ui --check-only --script res://autoload/test_state.gd
```
Expected: All three exit with code `0` and zero parse errors.

- [ ] **Step 4: Commit**

```bash
git add bridge/mcp_bridge.gd tests/fixtures/sample_ui/
git commit -m "feat: add embedded Godot 4 runtime bridge and UI test fixture"
```

---

### Task 5: Session Manager & Live Godot Integration Tests

**Files:**
- Modify: `src/session/mod.rs`
- Create: `tests/integration_session.rs`

**Interfaces:**
- Consumes: `AppConfig`, `BackendKind`, `RendererMode`, `Resolution`, `resolve_godot_executable` (Task 1); `DisplayBackend`, `DisplaySpec`, `GodotCommandSpec`, `plan_backend_attempts`, `create_backend` (Task 2); `LogBuffer`, `BridgeListener`, `BridgeClient`, `BridgeHello` (Task 3); `include_str!("../../bridge/mcp_bridge.gd")` (Task 4)
- Produces:
  - `pub struct LaunchOptions { pub project_path: PathBuf, pub scene: Option<String>, pub godot_executable: Option<PathBuf>, pub resolution: Resolution, pub locale: Option<String>, pub renderer: RendererMode, pub gpu_index: Option<u32>, pub isolated_user_dir: bool, pub auto_import: bool, pub extra_args: Vec<String>, pub launch_timeout_ms: u64 }`
  - `pub struct SessionInfo { pub session_id: String, pub pid: u32, pub project_path: PathBuf, pub scene: String, pub backend: String, pub renderer: String, pub fallback_used: bool, pub fallback_reason: Option<String>, pub gpu_device: Option<String>, pub godot_version: String, pub window_size: [u32; 2], pub viewport_size: [u32; 2], pub artifacts_dir: PathBuf, pub session_mutated: bool, pub bootstrap_warnings: Vec<String>, pub uptime_ms: u64 }`
  - `pub struct SessionManager` (`Arc<SessionManager>`-friendly) with:
    - `new(config: Option<AppConfig>) -> Self`
    - `launch(&self, opts: LaunchOptions) -> Result<SessionInfo>`
    - `list_sessions(&self) -> Vec<SessionInfo>`
    - `reload(&self, session_id: Option<&str>, scene: Option<String>, hard_restart: bool) -> Result<SessionInfo>`
    - `stop(&self, session_id: Option<&str>, all: bool) -> Result<StopResult>`
    - `call_bridge(&self, session_id: Option<&str>, method: &str, params: serde_json::Value, mutates_state: bool) -> Result<(serde_json::Value, bool)>` (returns `(result, session_mutated)`)
    - `get_logs(&self, session_id: Option<&str>, since_cursor: Option<u64>, level: &str, limit: usize) -> Result<LogQueryResult>`
    - `session_artifacts_dir(&self, session_id: Option<&str>) -> Result<PathBuf>`
    - `shutdown_all(&self)`

- [ ] **Step 1: Write unit + live Godot integration tests in `tests/integration_session.rs` (including Review Focus #3)**

Write tests covering:
- `test_startup_crash_under_auto_renderer_fails_fast_without_cascading` *(Review Focus #3)*: launch fixture project with invalid `scene: Some("res://scenes/does_not_exist.tscn")` and `renderer: RendererMode::Auto` -> asserts fast failure containing stderr/bridge error and `fallback_used` did not retry 4 backends.
- `test_e2e_fixture_weston_and_xvfb`: run full flow on `LinuxWestonGl` (when `weston` present) and `LinuxXvfb` (when `Xvfb` present):
  1. Launch `tests/fixtures/sample_ui` with `auto_import: true`, assert `bootstrap_warnings` empty and `TestState` autoload exists (`get_property("/root/TestState", "boot_count") == 1`).
  2. `get_ui_tree` returns `ActionButton`, `DisabledButton`, `NameInput`, `ScrollBox`.
  3. `audit_layout` on clean scene returns `summary.total == 0`.
  4. `click(node_path: "%ActionButton")` -> `StatusLabel` text becomes `"Count: 1"` (`evidence_class == "gui_input"`).
  5. `click(text: "Dup")` fails with strict ambiguity error listing both candidates; `click(text: "Dup", match_index: 1)` succeeds.
  6. `click(node_path: ".../DisabledButton")` fails with actionability error.
  7. `click(text: "Item 9")` auto-scrolls inside `ScrollBox` and clicks cleanly.
  8. `call("/root/Main", "show_modal", [true])` sets `session_mutated == true`; `click("%ActionButton")` fails with `occluded` naming `ModalOverlay`; `click("%ActionButton", force: true)` succeeds; `call("/root/Main", "show_modal", [false])`.
  9. `type(node_path: ".../NameInput", text: "Magnate", submit: true)` updates `StatusLabel`.
  10. `call("/root/Main", "show_defects", [true])` -> `audit_layout` detects all 4 issue types (`out_of_viewport`, `sibling_overlap`, `zero_size_visible`, `text_overflow`).
  11. `screenshot` (full `1280x720` + cropped to `%ActionButton`) creates valid non-black PNGs with expected dimensions (`png::Decoder`).
  12. `reload(hard_restart: false)` reloads scene in-place and **keeps `session_mutated == true`**; `reload(hard_restart: true)` restarts Godot on the warm display and **resets `session_mutated == false`**.
  13. `get_logs` returns structured entries with advancing `next_cursor`.
  14. `stop` exits cleanly and leaves zero processes in the session's PGID.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test integration_session`
Expected: FAIL (`SessionManager` not implemented).

- [ ] **Step 3: Implement `src/session/mod.rs`**

Implement `SessionManager` and `ManagedSession`:
- Validate `project_path.join("project.godot").exists()`.
- Check `<project_path>/.godot/`: if missing and `auto_import == true`, lock `<temp_dir>/godot-runtime-mcp-import-<hash>.lock` via `fs2::FileExt::lock_exclusive()` and run `godot --headless --path <project_path> --editor --import`; if missing and `auto_import == false`, push a clear warning into `bootstrap_warnings`.
- Materialize `BRIDGE_GD` (`include_str!("../../bridge/mcp_bridge.gd")`) into `<session_dir>/mcp_bridge.gd`.
- When `isolated_user_dir == true`, create `<session_dir>/xdg/{data,config,cache}` and pass `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME` in Godot env.
- Classify startup failure carefully: if `DisplayBackend::start` fails OR Godot stderr contains Vulkan WSI surface error (`VK_ERROR_SURFACE_LOST_KHR` / `Couldn't get Vulkan surface` / `Failed to create Vulkan`) before hello completes, allow cascade to next attempt when `renderer == Auto`; if Godot exits due to script/scene error (e.g. `SCRIPT ERROR`, `Parse Error`, `Cannot load`, non-zero exit after display initialized cleanly without WSI error), fail fast immediately with exit code + last 40 lines of Godot & compositor logs!
- Implement `resolve_session_id`: if `Some(id)` look up exact match; if `None` and `sessions.len() == 1` return that session; if `0` return `SessionNotFound`; if `>1` return `AmbiguousSession` listing active IDs.
- Implement `hard_restart: true` in `reload`: gracefully quit + reap old `ManagedChild`, keep the running `DisplayBackend` warm, bind a new `BridgeListener` + fresh token, re-spawn Godot on the existing `DisplayLaunchContext`, await hello, and reset `session_mutated = false`!

- [ ] **Step 4: Run integration tests on real Godot 4**

Run: `cargo test --test integration_session -- --nocapture`
Expected: PASS on both Weston GL and Xvfb, zero orphan processes.

- [ ] **Step 5: Commit**

```bash
git add src/session/mod.rs tests/integration_session.rs
git commit -m "feat: implement SessionManager with warm reload, provenance tracking, and E2E tests"
```

---

### Task 6: MCP Stdio Server & Full 16-Tool Surface

**Files:**
- Create: `src/mcp/mod.rs`
- Create: `src/mcp/tools.rs`
- Modify: `src/lib.rs` (export `pub mod mcp;`)
- Modify: `src/main.rs` (wire `serve` subcommand)
- Create: `tests/integration_mcp.rs`

**Interfaces:**
- Consumes: `SessionManager`, `LaunchOptions`, `SessionInfo` (Task 5); `AppConfig`, `Resolution`, `RendererMode` (Task 1)
- Produces:
  - `pub async fn run_stdio_server(config: Option<AppConfig>) -> Result<()>` in `src/mcp/mod.rs`
  - `pub fn tool_definitions() -> Vec<serde_json::Value>` in `src/mcp/tools.rs` (all 16 MCP tool JSON schemas)
  - `pub async fn dispatch_tool(manager: &SessionManager, name: &str, args: serde_json::Value) -> ToolCallOutput`

- [ ] **Step 1: Write MCP stdio integration tests in `tests/integration_mcp.rs` (including Review Focus #4)**

Spawn compiled `env!("CARGO_BIN_EXE_godot-runtime-mcp")` with `serve`, communicating over piped stdin/stdout:
- `test_mcp_initialize_and_list_all_16_tools`: send `initialize` + `notifications/initialized` + `tools/list`; assert protocol version, server info `"godot-runtime-mcp"`, and exact set of all 16 tool names from SDD Section 8.
- `test_mcp_launch_screenshot_and_eof_cleanup` *(Review Focus #4)*: call `godot_launch` on `tests/fixtures/sample_ui`, call `godot_get_ui_tree`, call `godot_screenshot` (`inline_image: true`) verifying both a JSON text content block (`path`, `image_size`, `evidence_class: "observed"`) and an `image` content block (`mimeType: "image/png"`, valid base64 PNG), record child PID from response, then **drop stdin (abrupt EOF) without calling `godot_stop`** -> assert `serve` exits cleanly within 5s and the Godot PID is dead (`ESRCH`)!

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test integration_mcp`
Expected: FAIL (`serve` not wired).

- [ ] **Step 3: Implement `src/mcp/tools.rs` and `src/mcp/mod.rs`, wire `serve` in `src/main.rs`**

- Implement spec-compliant MCP stdio JSON-RPC 2.0 loop (`2024-11-05` / `2025-03-26` negotiation): reads newline-delimited JSON-RPC from `tokio::io::stdin()`, writes single-line JSON-RPC responses strictly to `tokio::io::stdout()` with `flush()`, ignores notifications without `id`, logs internal errors strictly to `stderr`.
- Handle `tokio::signal::ctrl_c()` / `SIGTERM` AND `stdin` EOF cleanly by calling `manager.shutdown_all().await` before returning `Ok(())`.
- Implement all 16 tool schemas and handlers in `src/mcp/tools.rs`:
  `godot_launch`, `godot_list_sessions`, `godot_reload`, `godot_stop`, `godot_get_ui_tree`, `godot_audit_layout`, `godot_screenshot` (reads saved PNG and attaches MCP `{"type":"image","data":"<b64>","mimeType":"image/png"}` when `inline_image` defaults to `true`), `godot_get_logs`, `godot_click`, `godot_type`, `godot_key`, `godot_scroll`, `godot_drag`, `godot_wait_until`, `godot_get_property`, `godot_call`.
- Ensure every tool response includes `evidence_class` and structured error reporting (`isError: true` with actionable JSON details) instead of crashing the server.

- [ ] **Step 4: Run tests and verify pass**

Run: `cargo test --test integration_mcp -- --nocapture`
Expected: PASS (all 16 tools listed, inline PNG verified, EOF orphan cleanup verified).

- [ ] **Step 5: Commit**

```bash
git add src/lib.rs src/main.rs src/mcp/ tests/integration_mcp.rs
git commit -m "feat: implement MCP stdio server and all 16 Godot runtime tools"
```

---

### Task 7: Smoke Probe Engine, Multi-Agent `setup`, `init`, `doctor`, and `probe` CLI

**Files:**
- Create: `src/probe.rs`
- Create: `src/setup.rs`
- Modify: `src/lib.rs` (export `pub mod probe; pub mod setup;`)
- Modify: `src/main.rs` (wire `init`, `setup`, `doctor`, `probe`)
- Create: `tests/integration_cli.rs`

**Interfaces:**
- Consumes: `AppConfig`, `discover_godot_executables`, `load_config`, `save_config` (Task 1); `DisplayBackend`, `find_lavapipe_icd` (Task 2); `SessionManager` (Task 5)
- Produces:
  - `pub struct ProbeCandidateResult { pub backend: BackendKind, pub renderer: RendererMode, pub gpu_index: Option<u32>, pub success: bool, pub elapsed_ms: u64, pub gpu_device: Option<String>, pub error: Option<String> }`
  - `pub struct ProbeReport { pub recommended: Option<ProbeCandidateResult>, pub results: Vec<ProbeCandidateResult> }`
  - `pub async fn run_smoke_probe(godot_executable: &Path, test_all: bool) -> ProbeReport` in `src/probe.rs`
  - `pub enum ConfigFormat { Json, Toml }`
  - `pub struct AgentTarget { pub id: &'static str, pub display_name: &'static str, pub config_rel_path: &'static str, pub format: ConfigFormat, pub root_key: &'static str }`
  - `pub fn known_agents() -> &'static [AgentTarget]` (Claude Code, Codex, OpenCode, Antigravity, Gemini CLI, Cursor, VS Code, Cline, Windsurf, Zed, Pi, OMP)
  - `pub fn apply_agent_setup(target: &AgentTarget, config_path: &Path, binary_path: &Path, dry_run: bool, uninstall: bool) -> Result<SetupActionReport>`

- [ ] **Step 1: Write unit tests for `setup.rs` (including Review Focus #5) and CLI smoke tests**

In `src/setup.rs`:
- `test_json_setup_preserves_siblings_creates_backup_and_uninstalls` *(Review Focus #5)*: seed temp JSON file with an existing `"other-mcp"` entry, run `apply_agent_setup(dry_run: false, uninstall: false)` -> assert `.bak` created, both `"other-mcp"` and `"godot-runtime-mcp"` present; re-run (idempotency) -> unchanged; run with `uninstall: true` -> `"godot-runtime-mcp"` removed while `"other-mcp"` remains intact.
- `test_toml_setup_codex_preserves_siblings_and_uninstalls`: seed temp TOML with `[mcp_servers.other]` -> upsert `[mcp_servers.godot-runtime-mcp]`, verify valid TOML with both preserved, then uninstall cleanly.
- `test_malformed_json_aborts_without_corrupting_file` *(Review Focus #5)*: seed invalid JSON `"{ broken"` -> `apply_agent_setup` returns `Err` and file bytes are byte-for-byte identical.
- `test_dry_run_makes_zero_filesystem_changes`: verify `dry_run: true` returns preview diff and does not create or edit the file.

In `tests/integration_cli.rs`:
- `test_cli_doctor_json_and_probe`: run `godot-runtime-mcp doctor --json` and `godot-runtime-mcp probe`, assert valid JSON output and at least one successful probe result on this Linux host.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib setup` and `cargo test --test integration_cli`
Expected: FAIL.

- [ ] **Step 3: Implement `src/probe.rs`**

Embed a tiny self-contained Godot 4 probe fixture (`project.godot` + `probe.tscn` with a solid non-black `ColorRect` + `Label`) as string constants, materialize to a `TempDir`, run `SessionManager::launch` + `screenshot` (verifying PNG is not all-black/blank via `png::Decoder`) across `(LinuxWestonGl, Vulkan)` (trying `gpu_index: None`, then `Some(0)`, `Some(1)` if WSI surface error occurs on dual-GPU!), `(LinuxWestonGl, Opengl3)`, `(LinuxXvfb, SoftwareGl)`, `(LinuxXvfb, SoftwareVulkan)`. Stop at first passing candidate unless `test_all == true`.

- [ ] **Step 4: Implement `src/setup.rs` and wire `init`, `setup`, `doctor`, `probe` in `src/main.rs`**

- `setup.rs`: declarative `AGENT_TARGETS` table supporting JSON (`mcpServers` for Claude Code/Antigravity/Gemini CLI/Cursor/Cline/Windsurf, `mcp` for OpenCode, `servers` for VS Code, `context_servers` for Zed, etc.) and TOML (`mcp_servers` for Codex). Always write `<path>.bak` before modifying an existing file; never modify on parse error or `--dry-run`.
- `main.rs`:
  - `init` (`--non-interactive`, `--godot <path>`, `--skip-setup`): discovers Godot, checks `weston`/`Xvfb`/lavapipe (printing exact distro install hint if missing, never running `sudo`), runs `run_smoke_probe`, saves `config.toml`, prints MCP snippets, and optionally runs `setup`.
  - `setup` (`--agents <csv>`, `--all`, `--dry-run`, `--uninstall`, `--binary <path>`).
  - `doctor` (`--json`, `--skip-probe`): reports Godot executable/version, config path, detected backends (`weston` version, `Xvfb`, lavapipe ICD), probe status & latency, and remediation hints.
  - `probe` (`--all`, `--godot <path>`): prints formatted matrix benchmark table.

- [ ] **Step 5: Run tests and verify pass**

Run: `cargo test --lib setup && cargo test --test integration_cli -- --nocapture`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/lib.rs src/main.rs src/probe.rs src/setup.rs tests/integration_cli.rs
git commit -m "feat: add smoke probe engine, multi-agent setup, init, doctor, and probe CLI"
```

---

### Task 8: Companion Skill, Documentation, CI Workflow & Live Magnate Verification

**Files:**
- Create: `skills/godot-runtime-mcp/SKILL.md`
- Create: `README.md`
- Create: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: Final compiled `godot-runtime-mcp` binary and all CLI/MCP contracts from Tasks 1–7
- Produces:
  - `skills/godot-runtime-mcp/SKILL.md` (installable via `npx skills add dethrandir/godot-runtime-mcp`)
  - `README.md` documenting installation, `init`/`setup`/`doctor`/`probe`, all 16 MCP tools, architecture, and Windows v1.1 roadmap
  - `.github/workflows/ci.yml` running `fmt`, `clippy`, Linux unit tests, and Windows `cargo check` for the v1.1 stub

- [ ] **Step 1: Write `skills/godot-runtime-mcp/SKILL.md`, `README.md`, and `.github/workflows/ci.yml`**

- `skills/godot-runtime-mcp/SKILL.md`: concise frontmatter (`name: godot-runtime-mcp`, `description: ...`) instructing AI agents to prefer `godot-runtime-mcp` tools over launching desktop Godot windows or writing throwaway `/tmp/*.gd` scripts; workflow order (`godot_launch` -> `godot_get_ui_tree` / `godot_audit_layout` -> `godot_click`/`godot_type`/`godot_wait_until` -> targeted cropped `godot_screenshot` -> `godot_get_logs` -> `godot_stop`); provenance hygiene (`session_mutated`).
- `README.md`: concise, clear public OSS README with quickstart, tool reference table, `setup` multi-agent list, skill install command, and platform/renderer matrix.
- `.github/workflows/ci.yml`: Linux job (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib`) + Windows job (`runs-on: windows-latest`, `cargo check --all-targets` verifying `Win32DesktopBackend` stub compiles cleanly on MSVC).

- [ ] **Step 2: Run full quality gate (`fmt`, `clippy`, full test suite)**

Run:
```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
Expected: All pass with zero warnings and zero failures.

- [ ] **Step 3: Live end-to-end verification against `/home/efe/magnate`**

Run `target/debug/godot-runtime-mcp doctor` and drive `target/debug/godot-runtime-mcp serve` over stdio against `/home/efe/magnate` (`res://scenes/game.tscn`, `1280x720`, locale `"tr"`):
- Verify `godot_launch` starts on `linux-weston-gl` + `vulkan` with zero desktop windows and zero focus steal.
- Verify `godot_get_ui_tree` returns Magnate's HUD controls (`TopBar`, buttons).
- Verify `godot_audit_layout` completes cleanly.
- Verify `godot_screenshot` (full + cropped node) produces valid non-black PNGs at exact dimensions.
- Verify `godot_stop` leaves zero orphan `godot` / `weston` processes (`pgrep -af "godot-mcp"` empty).

- [ ] **Step 4: Commit**

```bash
git add skills/ README.md .github/
git commit -m "docs: add companion agent skill, README, and GitHub Actions CI"
```
