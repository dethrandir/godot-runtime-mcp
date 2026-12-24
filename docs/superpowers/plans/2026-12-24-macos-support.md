# macOS (Apple Silicon) Support Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Bring `godot-runtime-mcp`'s zero-focus-steal, no-visible-window promise to modern Apple Silicon Macs (macOS 15+, Godot 4.8-stable) with all 22 MCP tools working against a real GPU-rendered Godot instance, while preserving Linux behaviour.

**Architecture:** A small Objective-C dylib (`macos/macos_inject.m`) is compiled and ad-hoc signed by `build.rs` on macOS, embedded into the Rust binary, and injected into the official `Godot.app` via `DYLD_INSERT_LIBRARIES`. The dylib forces accessory activation, makes Godot windows transparent/click-through without key-window activation, fakes key/main notifications, and blocks activation APIs and cursor warps. A mandatory launch handshake (marker file containing the child PID) ensures a launch without successful injection fails loudly and kills the process group; it never falls back to a visible window. A new `macos-native` `DisplayBackend` selects `metal` (default, fallback `opengl3`) and rejects Vulkan/MoltenVK. Per-session `HOME` redirection isolates Godot's `user://` on macOS; a parent-PID watchdog in the embedded GDScript bridge prevents orphans; screenshot crop math becomes scale-ratio based for Retina.

**Tech Stack:** Rust 2021 (`tokio`, `serde`, `clap`), Objective-C/AppKit/CoreGraphics/ApplicationServices, `clang` + `codesign` (build-time only), GDScript (Godot 4 `SceneTree` bridge), GitHub Actions (`macos-15`, `macos-26` arm64), shell (`install.sh`).

**Spec:** `docs/superpowers/specs/2026-12-24-macos-support-design.md` (approved). All mechanism claims below are verified by the spike on branch `spike/macos-display` (run `51636225852`).

## Global Constraints

- **Support boundary:** Apple Silicon (`aarch64-apple-darwin`), macOS 15+, official Godot **4.8-stable**. No Intel tuning, no macOS < 15, no Godot 3, no Windows work in this plan.
- **Zero-focus-steal invariant:** No visible Godot window, no Dock/Cmd+Tab entry, frontmost app never changes, physical cursor never moves. Never fall back to launching without successful injection.
- **Mechanism only as verified:** `metal`/`forward_plus` preferred, `opengl3`/`gl_compatibility` fallback; `vulkan`, `software_vulkan`, `software_gl` are rejected on macOS. Do not use `--headless` (dummy renderer) or `--embedded` (unavailable in release builds).
- **Linux behaviour unchanged:** existing Linux planning order, renderer semantics, compositor reuse, and tests must remain equivalent. Existing Linux-specific unit tests that assume Linux enum variants must be `#[cfg(target_os = "linux")]`-gated, and Linux-specific integration tests must be gated, not silently deleted.
- **No new Cargo dependencies** (no `cc`/`bindgen` crates); use `std::process::Command` from `build.rs` and `objc` runtime directly in Objective-C.
- **Verification gate after every task:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --lib` must pass locally (Linux). macOS CI additionally runs `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1` integration tests; with that variable set, **any skip path is a test failure**, never a silent return.
- **Do not commit the untracked local `AGENTS.md`.** Before every commit run `git status --short` and stage only the listed files.

## Review Focus

1. **Mandatory injection handshake & stale markers:** `spawn_godot` removes any stale marker before spawn, waits for `pid=<child_pid>` within a bounded timeout, and on timeout/mismatch/early exit terminates the whole process group and returns a `DisplayBackend` error pointing at the official `Godot.app` requirement. Tested via a fake Godot script that ignores `DYLD_INSERT_LIBRARIES` — pinned in Tasks 2 and 5.
2. **Renderer planning matrix is platform-pure and tested on Linux:** default macOS plan is `[(macos-native, metal), (macos-native, opengl3)]`; explicit `metal`/`opengl3` is single-attempt (no downgrade); explicit `vulkan`/`software_*` is rejected with an actionable error. Linux plans remain byte-for-byte equivalent; pinned in Task 1.
3. **`HOME` isolation leaves Linux untouched:** on macOS, `isolated_user_dir: true` sets child `HOME` to a per-session dir and creates `Library/Application Support/Godot` and `Library/Caches/Godot`; on Linux no `HOME` override is emitted. Verified by unit tests and a live macOS test reading `OS.get_user_data_dir()`, pinned in Tasks 3 and 5.
4. **No skip masquerading as evidence on macOS CI:** every live integration test uses the shared gate; `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1` turns a missing Godot/ffmpeg/non-Aqua display into a panic. CI matrix runs `macos-15` and `macos-26` with `--test-threads=1`, pinned in Task 5.
5. **Orphan cleanup after supervisor `SIGKILL`:** bridge `_process` checks `OS.is_process_running(parent_pid)` about once per second even before TCP connection state matters, and quits Godot; live test kills `serve` with `SIGKILL` and asserts the Godot PID disappears, pinned in Tasks 3 and 5.
6. **Scale-safe screenshot crop:** `_handle_screenshot` scales the control screen rect by `image_size / viewport_visible_rect` before applying pixel `padding_px` and clipping, so 2x Retina and `canvas_items` stretch both crop correctly; pinned in Task 3 (existing stretch e2e must still pass).
7. **Retina/scale-1 CI:** CI runs on scale-1 VMs; ratio math must be a no-op (1.0) there so existing crop tests remain exact while still being correct for 2x.

---

### Task 1: Platform Types, `metal` Renderer, and Pure Platform Planning

**Files:**
- Modify: `src/config.rs` (`BackendKind`, `RendererMode`)
- Modify: `src/display/mod.rs` (`plan_backend_attempts*`, new pure `plan_attempts_for_platform`, `create_backend`, tests)
- Modify: `src/mcp/tools.rs` (`godot_launch` renderer schema, `parse_renderer_mode`, invalid-renderer message, tests)
- Modify: `src/session/mod.rs` (callers of `plan_backend_attempts*`, existing unit tests)

**Interfaces:**
- Consumes: existing `BackendKind`, `RendererMode`, `BackendAttempt`, `McpError::Config`.
- Produces:
  - `BackendKind::MacosNative` with `as_str() == "macos-native"` and serde kebab-case `"macos-native"`.
  - `RendererMode::Metal` with `as_str() == "metal"` and serde snake_case `"metal"`.
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum TargetPlatform { Linux, Macos, Windows, Other }` (in `src/display/mod.rs`).
  - `pub fn plan_attempts_for_platform(platform: TargetPlatform, preferred_backend: BackendKind, preferred_renderer: RendererMode, requested_renderer: RendererMode) -> Result<Vec<BackendAttempt>>`.
  - `plan_backend_attempts(...)` and `plan_backend_attempts_with_preferred(...)` keep their names but return `Result<Vec<BackendAttempt>>` and delegate to `plan_attempts_for_platform(current_platform(), ...)`.

- [ ] **Step 1: Write failing unit tests for platform planning and renderer parsing**
  - In `src/display/mod.rs` tests add `test_plan_macos_defaults_to_metal_then_opengl3`:
    - `plan_attempts_for_platform(TargetPlatform::Macos, BackendKind::Auto, RendererMode::Auto, RendererMode::Auto).unwrap()` equals `[MacosNative/Metal, MacosNative/Opengl3]`.
    - same for preferred `(MacosNative, Auto)` and `(Auto, Metal)` if you choose to honor a Metal config preference as first tier.
  - Add `test_plan_macos_explicit_renderers_single_attempt_without_downgrade`:
    - explicit `Metal` -> `[MacosNative/Metal]`; explicit `Opengl3` -> `[MacosNative/Opengl3]`; store `preferred_renderer: Opengl3` + requested `Metal` -> single `Metal`.
  - Add `test_plan_macos_rejects_vulkan_and_software_renderers`:
    - requested `Vulkan`, `SoftwareVulkan`, `SoftwareGl` each return `Err(McpError::Config(_))` whose message mentions `macOS` and lists `auto`, `metal`, `opengl3`.
  - Add `test_plan_linux_unchanged_and_macos_preferred_backend_rejected`:
    - `plan_attempts_for_platform(TargetPlatform::Linux, Auto, Auto, Auto)` equals existing 4-tier order.
    - `plan_attempts_for_platform(TargetPlatform::Macos, BackendKind::LinuxWestonGl, Auto, Auto)` returns `Err(McpError::Config(_))` telling the user to use `auto`/`macos-native`.
  - In `src/mcp/tools.rs` tests: add `"metal"` acceptance in `parse_renderer_mode` (or via `parse_launch_options` with `renderer: "metal"`), assert schema enum contains `"metal"`, and invalid renderer error still lists valid modes including `metal`.
  - Keep existing Linux tests but gate the Linux-enum-dependent ones with `#[cfg(target_os = "linux")]` and update expected values to unwrap `Result`:
    - `test_plan_auto_cascades_in_priority_order` (also avoid unused-variable on macOS: put whole test body or test under Linux cfg, and add pure Linux matrix test above).
    - `test_plan_explicit_vulkan_does_not_downgrade`
    - `test_plan_software_renderer_switches_to_xvfb`
    - `src/session/mod.rs::test_expand_launch_attempts_adds_gpu_zero_only_when_unset` (gate to Linux; optionally add a macOS variant asserting no gpu expansion).
    - Verify `test_plan_with_preferred_*` tests remain Linux-gated as they already are; adjust `.unwrap()`.

- [ ] **Step 2: Run unit tests to verify RED failure**
  - Run: `cargo test --lib`
  - Expected: FAIL to compile/assert on missing `MacosNative`/`Metal` variants and old `Vec` return type.

- [ ] **Step 3: Implement enums and pure planning**
  - In `src/config.rs`:
    - Add `MacosNative` to `BackendKind` (after `LinuxXvfb`) and map `as_str` to `"macos-native"`.
    - Add `Metal` to `RendererMode` (after `Opengl3`) and map `as_str` to `"metal"`.
  - In `src/display/mod.rs`:
    - Add `TargetPlatform` and `fn current_platform() -> TargetPlatform` using `cfg!(target_os = "linux")`, `cfg!(target_os = "macos")`, `cfg!(windows)`.
    - Move existing Linux branch logic into `TargetPlatform::Linux` arm of `plan_attempts_for_platform`, preserving exact ordering and behavior; Windows arm mirrors current Windows logic (single attempt); Other arm errors clearly (`unsupported platform`) or keeps single attempt only for existing tests—prefer explicit `Err(McpError::Config("no supported display backend for this platform"))`.
    - macOS arm:
      - backend validation: accept preferred `Auto` or `MacosNative`; resolve to `MacosNative`; reject any Linux/Win32 preferred backend with `McpError::Config` mentioning macOS and `auto`/`macos-native`.
      - requested renderer:
        - `Auto`: first renderer is `preferred_renderer` if it is `Metal` or `Opengl3`, else `Metal`; return `[first, other_supported]` where the other is the remaining one (`Metal`/`Opengl3`) so default is `[Metal, Opengl3]`. Never include Vulkan/Software in Auto plan.
        - `Metal` | `Opengl3`: single attempt with that renderer.
        - `Vulkan` | `SoftwareVulkan` | `SoftwareGl`: `Err(McpError::Config(format!("renderer '{}' is not supported on macOS; use 'auto', 'metal', or 'opengl3'", requested_renderer)))`.
    - Change `plan_backend_attempts*` public functions to return `Result<Vec<BackendAttempt>>`; update `src/session/mod.rs` launch to `plan_backend_attempts_with_preferred(...)?` and tests to `.unwrap()`.
    - In `create_backend`, add exhaustive `MacosNative` arm:
      - `#[cfg(target_os = "macos")]` initially return `Err(McpError::UnsupportedInV1("macos-native backend is implemented in Task 2".into()))`; `#[cfg(not(target_os = "macos"))]` return `Err(McpError::UnsupportedInV1("macos-native display backend is only supported on macOS".into()))`. Task 2 replaces the macOS arm.
  - In `src/mcp/tools.rs`:
    - Add `"metal"` to the `renderer` schema `enum` and mention macOS support in description.
    - Add `"metal" => Ok(RendererMode::Metal)` to `parse_renderer_mode`; update the invalid error list to `auto, metal, vulkan, opengl3, software_vulkan, or software_gl`.

- [ ] **Step 4: Verify Linux behavior unchanged**
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib`
  - Expected: PASS on Linux; all pre-existing Linux planning assertions pass unchanged.

- [ ] **Step 5: Commit**
  - Run: `git add src/config.rs src/display/mod.rs src/mcp/tools.rs src/session/mod.rs && git commit -m "feat: add macOS platform types and renderer planning"`

---

### Task 2: Embedded Injector Dylib and `MacosNativeBackend`

**Files:**
- Create: `macos/macos_inject.m`
- Create: `build.rs`
- Create: `src/display/macos_native.rs`
- Modify: `src/display/mod.rs` (module declaration, `DisplayBackend::spawn_godot` becomes `async fn`, `parse_inject_marker`, `create_backend`, tests)
- Modify: `src/display/linux_weston.rs`, `src/display/linux_xvfb.rs`, `src/display/windows_desktop.rs` (`async fn spawn_godot`)
- Modify: `src/session/mod.rs` (`.await` on both `backend.spawn_godot(...)` call sites)

**Interfaces:**
- Consumes: `DisplayBackend` trait, `spawn_godot_with_context`, `ManagedChild::terminate_group`, `McpError::DisplayBackend`.
- Produces:
  - `macos/macos_inject.m`: dylib injected via `DYLD_INSERT_LIBRARIES`.
  - `build.rs`: on `CARGO_CFG_TARGET_OS == "macos"` compiles and signs dylib, emits `cargo:rustc-env=GODOT_RUNTIME_MCP_INJECT_DYLIB=<abs path>`; no-op on other targets.
  - `pub fn parse_inject_marker(contents: &str) -> Option<u32>` in `src/display/mod.rs` (always compiled, unit-tested on Linux): parses exactly `pid=<decimal>\n` (trim trailing newline/CRLF; reject non-numeric/extra lines).
  - `#[cfg(target_os = "macos")] pub struct MacosNativeBackend` implementing `DisplayBackend`:
    - `pub fn new() -> Self` (timeout field `inject_ready_timeout: Duration` default 5s for tests).
    - `start(&mut self, spec)`: renderer mapping `Auto|Metal -> "metal"` (`--rendering-driver metal --rendering-method forward_plus`), `Opengl3 -> "opengl3"` (`--rendering-driver opengl3 --rendering-method gl_compatibility`), reject Vulkan/Software with `DisplayBackend` error; write embedded dylib bytes to `spec.session_dir/libgodot_runtime_macos_inject.dylib` with executable permissions; remove stale marker; return context with `DYLD_INSERT_LIBRARIES`, `GODOT_RUNTIME_MCP_INJECT_READY=<session_dir>/inject_ready`, `env_remove: host_display_env_remove()`, `backend_name: "macos-native"`, `effective_renderer` set.
    - `async fn spawn_godot(&self, cmd, ctx)`: remove stale marker; spawn with `spawn_godot_with_context`; get child pid (`child.id()`); wait up to timeout for marker file with matching pid while polling `child.try_wait()`; on failure/timeout/exit/mismatch, `child.terminate_group(Duration::from_secs(1)).await` and return `McpError::DisplayBackend("macOS injection handshake failed ... official Godot.app ... entitlements ...")`; on success return child.
    - `is_alive`: `!self.stopped` (backend has no compositor subprocess; Godot liveness is tracked by `ManagedChild` in session).
    - `stderr_tail`: `String::new()`; `stop`: mark stopped, remove dylib/marker files if present.
  - Trait change: `#[async_trait] pub trait DisplayBackend { async fn spawn_godot(...) -> Result<ManagedChild>; ... }`; update Linux/Win stubs and session callers (launch and `hard_restart_session`) to `.await`.

- [ ] **Step 1: Write failing tests (Linux-runnable marker parsing + trait compile)**
  - Add `parse_inject_marker` stub returning `None` and tests in `src/display/mod.rs`:
    - `parse_inject_marker("pid=4242\n") == Some(4242)`, `"pid=1\r\n" == Some(1)`, rejects `""`, `"pid=abc"`, `"pid=12\npid=13\n"`, `"other=1"`.
  - Add `#[cfg(target_os = "macos")]` unit tests in `src/display/macos_native.rs`:
    - start context contains Metal args/env and writes dylib file.
    - marker handshake rejects a spawned `sleep 5` process within a short timeout (<500ms in test) and leaves process group dead (`kill(-pgid, 0)` → ESRCH).
  - Run `cargo test --lib`; expected RED on missing `parse_inject_marker`/module.

- [ ] **Step 2: Implement `macos/macos_inject.m`**
  - Include `<AppKit/AppKit.h>`, `<ApplicationServices/ApplicationServices.h>`, `<objc/runtime.h>`, `<unistd.h>`, `<fcntl.h>`, `<stdio.h>`, `<stdlib.h>`, `<string.h>`, `<errno.h>`.
  - Helpers `swizzle_instance(Class, SEL, IMP)` using `class_getInstanceMethod` + `method_setImplementation`, logging `[macos-inject]` lines to stderr only on failure.
  - Method replacements (no SPIKE mode gates; always enforced):
    - `-[NSApplication setActivationPolicy:]` → always call original with `NSApplicationActivationPolicyAccessory`.
    - `-[NSApplication activate]`, `-[NSApplication activateIgnoringOtherApps:]`, `-[NSRunningApplication activateWithOptions:]` → no-op / return YES (no activation).
    - `-[NSWindow makeKeyAndOrderFront:]` → set `alphaValue = 0.0`, `ignoresMouseEvents = YES`, call saved original `orderFront:` IMP via `@selector(orderFront:)`, then `dispatch_async(dispatch_get_main_queue(), ...)` calling delegate `windowDidBecomeKey:` and `windowDidBecomeMain:` with `NSWindowDidBecomeKeyNotification` / `NSWindowDidBecomeMainNotification` so `DisplayServer.window_is_focused()` stays true.
    - `-[NSWindow makeKeyWindow]` → no-op.
  - C interpositions with `__attribute__((section("__DATA,__interpose")))` (matching spike): `TransformProcessType` returns 0; `CGWarpMouseCursorPosition` and `CGDisplayMoveCursorToPoint` return `kCGErrorSuccess` without moving the cursor.
  - `__attribute__((constructor))`: install all swizzles/interpositions first; then if `GODOT_RUNTIME_MCP_INJECT_READY` is set and non-empty, write `pid=<getpid()>\n` to `<marker>.tmp.<pid>` and `rename()` to marker path (fallback direct write if rename fails); on error log to stderr. No environment variable means inject without marker (useful for manual debugging only; sessions must require marker).

- [ ] **Step 3: Implement `build.rs`**
  - Always print `cargo:rerun-if-changed=build.rs` and `cargo:rerun-if-changed=macos/macos_inject.m`.
  - Only when `env::var("CARGO_CFG_TARGET_OS") == Ok("macos".into())`:
    - `arch = match CARGO_CFG_TARGET_ARCH { "aarch64" => "arm64", "x86_64" => "x86_64", other => panic! }`.
    - Output `$OUT_DIR/libgodot_runtime_macos_inject.dylib`.
    - Run `clang -dynamiclib -fobjc-arc -framework AppKit -framework ApplicationServices -arch <arch> -o <out> macos/macos_inject.m`; on non-zero status panic with stderr.
    - Run `codesign --force --sign - <out>`; panic on failure.
    - Print `cargo:rustc-env=GODOT_RUNTIME_MCP_INJECT_DYLIB=<out>`.
  - Non-mac targets do nothing (no clang dependency on Linux/Windows).

- [ ] **Step 4: Implement `src/display/macos_native.rs`, async trait, and wiring**
  - Embed dylib under `#[cfg(target_os = "macos")]`: `static INJECT_DYLIB: &[u8] = include_bytes!(env!("GODOT_RUNTIME_MCP_INJECT_DYLIB"));`.
  - Use `#[cfg(target_os = "macos")]` on all file contents (mirror `linux_weston.rs` style); declare `pub mod macos_native;` in `src/display/mod.rs`.
  - Implement backend as specified in Interfaces; use `tokio::time::sleep(Duration::from_millis(25))` and `tokio::time::Instant` for handshake deadline; read marker via `std::fs::read_to_string` and validate with `parse_inject_marker` equals child pid. On any failure include marker path / child pid / last known marker content (if any) and the official `Godot.app` entitlement explanation in error.
  - Update `create_backend(BackendKind::MacosNative)` on macOS to `Ok(Box::new(macos_native::MacosNativeBackend::new()))`; on non-macOS keep `UnsupportedInV1`.
  - Update `DisplayBackend::spawn_godot` to `async fn`; remove `async_trait` cfg issue for windows stub (`#[cfg(windows)] use async_trait::async_trait;` already); make Linux implementations `async fn spawn_godot(...)`; add `.await?` at both session call sites.

- [ ] **Step 5: Verify**
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib`
  - Expected: PASS on Linux. On macOS (CI in Task 5) `build.rs` compiles/signs dylib and unit tests pass; if locally on a Mac, also run `cargo test --lib`.

- [ ] **Step 6: Commit**
  - Run: `git add build.rs macos/macos_inject.m src/display/mod.rs src/display/macos_native.rs src/display/linux_weston.rs src/display/linux_xvfb.rs src/display/windows_desktop.rs src/session/mod.rs && git commit -m "feat: add injected macOS native display backend"`

---

### Task 3: Session Environment (`HOME` Isolation, Parent PID) and Bridge Safety

**Files:**
- Modify: `src/session/mod.rs` (`IsolatedUserDirs`, `prepare_isolated_user_dirs`, `build_godot_command_spec`, tests)
- Modify: `bridge/mcp_bridge.gd` (`_start`, `_process` watchdog, `_handle_screenshot` scale-aware crop)
- Modify: `tests/fixtures/sample_ui` only if needed (prefer no fixture change; macOS isolation test uses its own fixture in Task 5)

**Interfaces:**
- Consumes: `build_godot_command_spec` callers in `SessionManager::launch` and `hard_restart_session`; `OS.get_environment`, `OS.is_process_running`, `Time.get_ticks_msec`, `root.get_visible_rect()`.
- Produces:
  - `IsolatedUserDirs { data: PathBuf, config: PathBuf, cache: PathBuf, home: Option<PathBuf> }`.
  - On macOS `prepare_isolated_user_dirs` creates `session_dir/xdg/home/Library/Application Support/Godot` and `session_dir/xdg/home/Library/Caches/Godot`, sets `home: Some(session_dir/xdg/home)`; on non-macOS `home: None` and existing layout unchanged.
  - `build_godot_command_spec` always adds `GODOT_RUNTIME_MCP_PARENT_PID=<std::process::id()>`; when `xdg_dirs.home` is `Some`, adds `HOME=<home>` (plus existing XDG vars); on Linux `home` is `None` so no `HOME` env is emitted.
  - Bridge watchdog: `_parent_pid: int`, `_last_parent_check_ms: int`; parse env in `_start`; check at top of `_process` every ~1000ms before connection checks; if `_parent_pid > 0 && not OS.is_process_running(_parent_pid)` call `quit(0)` and return `true`.
  - `_handle_screenshot`: after obtaining `img`, read `var vr: Rect2 = root.get_visible_rect()`; `scale_x = float(full_w) / maxf(vr.size.x, 1.0)`, `scale_y = float(full_h) / maxf(vr.size.y, 1.0)`; convert `srect` to image pixels via `Rect2(srect.position.x * scale_x, srect.position.y * scale_y, srect.size.x * scale_x, srect.size.y * scale_y)` before `grow(float(padding_px))` and clipping.

- [ ] **Step 1: Write failing unit tests**
  - In `src/session/mod.rs` tests:
    - `test_build_godot_command_spec_sets_parent_pid_env`: build spec with `xdg_dirs: None`, assert env contains `GODOT_RUNTIME_MCP_PARENT_PID == std::process::id().to_string()`.
    - `test_build_godot_command_spec_sets_home_only_when_isolated_home_present`: construct `IsolatedUserDirs` with `home: Some(PathBuf::from("/tmp/fake-home"))` and assert env includes `HOME` and all three `XDG_*`; construct with `home: None` and assert no `HOME` entry.
    - Under `#[cfg(target_os = "macos")]`: `test_prepare_isolated_user_dirs_creates_macos_library_dirs` asserts `home` is Some, both `Library/Application Support/Godot` and `Library/Caches/Godot` exist.
  - Run `cargo test --lib`; expected RED on missing env vars/field.

- [ ] **Step 2: Implement session env changes**
  - Update `IsolatedUserDirs` and `prepare_isolated_user_dirs` with `#[cfg(target_os = "macos")]` block creating the Library dirs and setting `home`; non-mac sets `home: None`.
  - In `build_godot_command_spec`: push `GODOT_RUNTIME_MCP_PARENT_PID`; inside existing `if let Some(dirs) = xdg_dirs` block, if `let Some(home) = &dirs.home` push `HOME`. Ensure both launch and hard-restart use the same function (they already do).
  - Run unit tests → PASS.

- [ ] **Step 3: Implement bridge watchdog and scale-aware crop**
  - In `bridge/mcp_bridge.gd` add fields near top and initialize in `_start` (after display check, before network handshake is fine): parse `OS.get_environment("GODOT_RUNTIME_MCP_PARENT_PID").to_int()`; only accept `> 0`. Use `str.is_valid_int()` before conversion.
  - In `_process`: at very beginning:
    ```gdscript
    if _parent_pid > 0:
        var now_ms: int = Time.get_ticks_msec()
        if now_ms - _last_parent_check_ms >= 1000:
            _last_parent_check_ms = now_ms
            if not OS.is_process_running(_parent_pid):
                quit(0)
                return true
    ```
    Initialize `_last_parent_check_ms = -1000` (or 0) so first check happens promptly; do not gate it on `_connected`.
  - In `_handle_screenshot` implement scale factors before padding/clipping exactly as in Interfaces; keep `crop_rect_json` in image pixels and preserve full-viewport path untouched.
  - Keep GDScript static typing style; no new warnings/errors in Godot output.

- [ ] **Step 4: Verify on Linux (live integration if tools available)**
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib`
  - If locally available: `cargo test --test integration_session test_canvas_items_stretch_scales_screen_rect_and_clicks_accurately -- --nocapture` and `cargo test --test integration_mcp test_mcp_resize_updates_session_and_screenshot_dimensions -- --nocapture` (both need Godot + weston/Xvfb). Expected PASS; crop behavior unchanged at scale 1 and stretch.

- [ ] **Step 5: Commit**
  - Run: `git add src/session/mod.rs bridge/mcp_bridge.gd && git commit -m "feat: isolate macOS user dir, add parent watchdog and scale-safe crop"`

---

### Task 4: Discovery, Probe, Doctor, and Setup Support on macOS

**Files:**
- Modify: `src/config.rs` (macOS `.app` bundle discovery and path normalization, tests)
- Modify: `src/probe.rs` (macOS probe branch and tests)
- Modify: `src/main.rs` (`DoctorReport` macOS info, backend summary, hints, healthy logic)
- Modify: `src/setup.rs` (macOS path tests if missing, ensure lib tests pass on macOS)

**Interfaces:**
- Consumes: `resolve_godot_executable`, `discover_godot_executables`, `run_smoke_probe`, `BackendKind::MacosNative`, `RendererMode::Metal`.
- Produces:
  - `normalize_godot_override(path: &Path) -> PathBuf` (in `src/config.rs`, always compiled + unit-tested): if path is a directory ending in `.app` and `Contents/MacOS/Godot` is a file, return that binary path; otherwise return path unchanged (also handle explicit path ending in `.app` even if not yet checked? only normalize when directory exists; if `.app` path is missing, leave as-is so error reports user path).
  - macOS discovery candidates (under `#[cfg(target_os = "macos")]`, using testable helper `discover_macos_app_bundles_in(roots: &[PathBuf]) -> Vec<PathBuf>`):
    - `/Applications/Godot.app/Contents/MacOS/Godot`
    - `/Applications/Godot_mono.app/Contents/MacOS/Godot`
    - `~/Applications/Godot*.app/Contents/MacOS/Godot` (scan directory entries, case-insensitive prefix `godot`, suffix `.app`, binary at `Contents/MacOS/Godot`)
    - Applied in `resolve_godot_executable` to explicit override, `GODOT_RUNTIME_MCP_GODOT` env, and config path; applied to env/config in `discover_godot_executables` too. Add discovered source `"macos-app"`.
  - `PUBLIC_MACOS_PROBE_CANDIDATES: [(BackendKind, RendererMode); 2] = [(MacosNative, Metal), (MacosNative, Opengl3)]` + `probe.rs` `#[cfg(target_os = "macos")]` branch: run first; if first passed and `!test_all` return `finalize_report`; else run second (and with `--all` run both); no GPU index retries. Replace catch-all cfg with `#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]`.
  - `MacosDoctorInfo { os_version: Option<String>, arch: String, gui_session: Option<String>, backend: String }` in `src/main.rs`; `DoctorReport` gains `#[serde(skip_serializing_if = "Option::is_none")] macos: Option<MacosDoctorInfo>`; populated only on macOS via `sw_vers -productVersion` and `launchctl managername` (trimmed), arch `std::env::consts::ARCH`, backend `"macos-native"`.
  - Doctor human summary on macOS prints macOS OS/arch/gui session/backend instead of Linux rows; hints add macOS hint when GUI session is not `Aqua` ("run from an Aqua GUI login session...") and when resolved Godot path is not an official `.app` bundle (`.../Contents/MacOS/Godot`), advise official Godot.app 4.8-stable. `healthy` on macOS requires resolved Godot, no config error, GUI session == `Aqua`, and passing probe unless `--skip-probe` (for `--skip-probe`, healthy requires resolved Godot + no config error + Aqua). Linux logic remains unchanged (`weston || xvfb` + probe).

- [ ] **Step 1: Write failing tests**
  - `src/config.rs` tests:
    - `test_normalize_godot_override_resolves_app_bundle`: create `Fake.app/Contents/MacOS/Godot` with exec bit; assert normalizing `Fake.app` equals binary path; normalizing a plain executable path returns unchanged; missing bundle directory unchanged.
    - `test_discover_macos_app_bundles_in_finds_official_and_user_apps`: temp roots with `Godot.app/Contents/MacOS/Godot`, `Godot_mono.app/...`, `Godot_4.8.app/...`, `Other.app/...`; assert helper finds Godot-named bundles and ignores non-Godot; only assert path results (helper compiled on all Unix for testability).
  - `src/probe.rs` test: `test_macos_probe_candidate_order_is_metal_then_opengl3` iterates `MACOS_PROBE_CANDIDATES` (make array always compiled, used only in mac branch; or function) and asserts exact tuple order.
  - `src/setup.rs`: add `#[cfg(target_os = "macos")]` test `test_macos_vscode_and_cline_paths` asserting `~/Library/Application Support/Code/User/mcp.json` and cline path under same dir; verify any existing lib test that assumes Linux-style paths is `#[cfg]`-gated (do not weaken coverage).
  - Run `cargo test --lib`; expected RED.

- [ ] **Step 2: Implement config discovery/normalization**
  - Add normalization helper and apply before `is_file()` checks in `resolve_godot_executable` for override/env/config, and when pushing env entries in `discover_godot_executables`.
  - Add `macos_app_bundle_dirs()` + `discover_macos_app_bundles_in` (read dirs, filter names, check `Contents/MacOS/Godot` file with execute bit via `is_candidate_executable`); push candidates in `discover_godot_executables` under `#[cfg(target_os = "macos")]` with source `"macos-app"`; dedupe remains handled by existing `seen` set.
  - Update `GodotNotFound` error text to mention `/Applications/Godot.app` on macOS (keep Linux text substantially same).

- [ ] **Step 3: Implement probe and doctor**
  - `probe.rs`: define `const MACOS_PROBE_CANDIDATES` (available under cfg test or always) and add `#[cfg(target_os = "macos")]` branch running `run_candidate(..., MacosNative, Metal, None)`, early-return on success when `!test_all`, then `Opengl3`. Remove/disable catch-all branch on macOS.
  - `main.rs`:
    - Add `MacosDoctorInfo` struct and `macos` field to `DoctorReport` with `#[serde(skip_serializing_if = "Option::is_none")]`.
    - Add `fn detect_macos_info() -> Option<MacosDoctorInfo>` returning `None` on non-macOS; on macOS run `Command::new("sw_vers").arg("-productVersion")` and `Command::new("launchctl").arg("managername")`, capture trimmed first line; on command failure set field `None`.
    - In `run_doctor`: `let macos = detect_macos_info();` pass to `print_backend_summary(&backends, macos.as_ref())`, `build_remediation_hints(..., macos.as_ref())`; compute `has_any_backend = if let Some(m) = &macos { m.gui_session.as_deref() == Some("Aqua") } else { backends.weston.available || backends.xvfb.available }`; set report `macos`.
    - In `run_init`: obtain `macos`, pass to `print_backend_summary` and hints so init output is useful on macOS.
    - `print_probe_table` already prints backend/renderer; works.
  - `setup.rs`: verify macOS path tests; adjust tests only if platform-specific assumptions; no production changes expected beyond any compile fixes.

- [ ] **Step 4: Verify**
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib`
  - On a Mac or via macOS CI (Task 5), run `cargo run -- doctor --json --skip-probe` and check `macos.backend == "macos-native"`.

- [ ] **Step 5: Commit**
  - Run: `git add src/config.rs src/probe.rs src/main.rs src/setup.rs && git commit -m "feat: support macOS discovery, probe and doctor"`

---

### Task 5: Integration Test Gating, macOS E2E Tests, and macOS CI Matrix

**Files:**
- Create: `tests/common/mod.rs`
- Create: `tests/integration_macos.rs`
- Create: `tests/fixtures/macos_user_dir/project.godot`, `main.tscn`, `main.gd`
- Create: `tests/fixtures/macos_desktop_probe.c`
- Modify: `tests/integration_mcp.rs`, `tests/integration_session.rs`, `tests/integration_cli.rs` (shared gating, remove ad-hoc checks, platform-aware probe assertions)
- Modify: `.github/workflows/ci.yml` (new `macos` job)

**Interfaces:**
- Consumes: existing integration test suites, `McpTestClient` pattern, session launch API, `SessionInfo.pid`, `load_config`, `resolve_godot_executable`, `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION`.
- Produces:
  - `tests/common/mod.rs`:
    - `pub fn binary_in_path(name: &str) -> bool`
    - `pub fn host_godot_executable() -> Option<PathBuf>`
    - `pub fn require_or_skip(reason: &str) -> bool` — if `std::env::var("GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION").as_deref() == Ok("1")`, `panic!("integration prerequisite missing: {reason}")`; else `eprintln!("skipping: {reason}")` and return false.
    - `pub fn display_available() -> bool` — Linux: `weston` or `Xvfb` in PATH; macOS: `Command::new("launchctl").arg("managername")` trimmed output == `"Aqua"`; other: false.
    - `pub fn require_live_environment(test: &str) -> bool` — checks host Godot resolvable, then `display_available()`, returning false/panicking via `require_or_skip` with clear reasons naming the test.
    - `pub fn require_ffmpeg(test: &str) -> bool` — `ffmpeg` in PATH or `GODOT_RUNTIME_MCP_FFMPEG` set/executable, via `require_or_skip`.
    - `pub fn bin_path() -> &'static str` (`env!("CARGO_BIN_EXE_godot-runtime-mcp")`) used by CLI and macOS MCP tests.
  - `tests/fixtures/macos_user_dir`: minimal Godot 4 project (Control root + Label + script) with method `report_user_dir() -> String: return OS.get_user_data_dir()` and `_ready()` writing `user://probe.txt`; project name unique (`MacosUserDirProbe`) and `run/main_scene` set.
  - `tests/fixtures/macos_desktop_probe.c`: CLI helper compiled by the macOS test with `cc <src> -framework ApplicationServices -o <tmp>/desktop_probe`:
    - `desktop_probe cursor` prints `x,y` (CGEventCreate + CGEventGetLocation, as in spike `curpos.c`).
    - `desktop_probe windows <pid>` prints count of on-screen windows (`CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID)`) where `kCGWindowOwnerPID == pid` and `kCGWindowAlpha > 0` and layer is 0 (normal window).
  - `tests/integration_macos.rs` with `#![cfg(target_os = "macos")]` and `mod common;` tests listed below.
  - `.github/workflows/ci.yml` `macos` job matrix `os: [macos-15, macos-26]` on arm64.

- [ ] **Step 1: Create shared gating helpers and refactor existing tests**
  - Add `tests/common/mod.rs` with helpers above; add `mod common;` to each integration test file and remove duplicated `binary_in_path`/`host_godot_executable` definitions (keep other local helpers).
  - Replace all live skip gates:
    - `tests/integration_mcp.rs`: each live test begins with `if !common::require_live_environment("test_name") { return; }`; video test additionally checks `common::require_ffmpeg(...)`. Preserve non-Godot protocol tests untouched.
    - `tests/integration_session.rs`: live tests use `common::require_live_environment(...)`; gate `test_e2e_fixture_weston_and_xvfb` with `#[cfg(target_os = "linux")]` and inside replace weston/Xvfb missing checks with `common::require_or_skip(...)`-style checks so REQUIRE=1 fails instead of skipping; Windows compile only requires no Unix import issues.
    - `tests/integration_cli.rs`: live doctor/probe/init tests use `common::require_live_environment(...)`; update `test_cli_probe_all_json_runs_matrix`: Linux expects `>= 4` results; macOS expects exactly the two `macos-native` candidates (`metal` then `opengl3`) and at least one success; add macOS assertions in doctor test: `doc_json["macos"]["backend"] == "macos-native"`, `doc_json["macos"]["gui_session"] == "Aqua"`, `doc_json["macos"]["arch"]` non-empty, and `doc_json["macos"]["os_version"]` present; Linux asserts `doc_json.get("macos").is_none()` (optional).
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib`; compile integration tests with `cargo test --no-run` (or `cargo check --tests`). Expected PASS on Linux.

- [ ] **Step 2: Add macOS fixtures and `tests/integration_macos.rs`**
  - Add `tests/fixtures/macos_user_dir` project and `tests/fixtures/macos_desktop_probe.c`.
  - Implement `tests/integration_macos.rs` with self-contained test helpers (local MCP stdio client adapted from `integration_mcp.rs`; helper compile path via `cc` and `CARGO_MANIFEST_DIR/tests/fixtures/macos_desktop_probe.c`; `lsappinfo` front bundle id helper `lsappinfo front` → `lsappinfo info -only bundleid <asn>`; cleanup guards killing TextEdit/Godot/supervisor on drop):
    1. `test_macos_native_metal_and_opengl3_launch_screenshot`:
       - `if !common::require_live_environment("test_macos_native_metal_and_opengl3_launch_screenshot") { return; }`
       - launch `sample_ui` via default `SessionManager::new(None)` (Auto → MacosNative/Metal); assert `info.backend == "macos-native"`, `info.renderer == "metal"`; screenshot via bridge `screenshot` or `SessionManager` call (write to temp path), assert non-black PNG 1280x720 or requested dims; stop.
       - launch another session with `LaunchOptions { renderer: RendererMode::Opengl3, ... }`; assert `info.renderer == "opengl3"`; verify non-black screenshot; stop.
    2. `test_macos_zero_focus_cursor_and_window_disruption`:
       - compile desktop probe helper; start `open -a TextEdit`, wait (≤10s) until frontmost bundle id is `com.apple.TextEdit` (if TextEdit unavailable, only skip via `require_or_skip("TextEdit unavailable")`);
       - record cursor via helper; start poll thread every 50ms recording front bundle id changes; assert bundle remains TextEdit while running;
       - spawn `bin_path()` with `serve`, initialize MCP, launch `sample_ui` (via `godot_launch`), get launched session pid; assert `desktop_probe windows <pid>` == 0 while polling (sample multiple times, including before/after actions);
       - perform `godot_screenshot`, `godot_click` on `%ActionButton` (or a Control resolved from UI tree), `godot_type` into a `LineEdit` (find via `godot_get_ui_tree` / known fixture node), `godot_resize` to `800x600`, `godot_screenshot` again, `godot_stop`;
       - assert front poll saw no non-TextEdit bundle id, cursor equals initial `x,y`, window count remained 0; quit TextEdit.
    3. `test_macos_isolated_user_dir_uses_home_override`:
       - launch `macos_user_dir` via `SessionManager` with `isolated_user_dir: true`; call bridge `call` `{ "node_path": "/root/Main", "method": "report_user_dir", "args": [] }` (use `SessionManager::call_bridge` with `"call"`); parse result string; assert it contains `"/xdg/home/Library/Application Support/Godot"` and does not start with real `dirs::home_dir()` path; assert `Path::new(&reported).join("probe.txt")` exists; stop.
    4. `test_macos_sigkill_supervisor_quits_godot`:
       - spawn MCP `serve` child; initialize; launch `sample_ui`; read session `pid` from launch result JSON; send `SIGKILL` to supervisor (`libc::kill(supervisor_pid, SIGKILL)`), wait/reap supervisor; poll up to 10s for Godot pid/group gone (`libc::kill(pid, 0)` ESRCH); if timeout kill process group and panic; ensure guard cleanup.
    5. `test_macos_injection_failure_aborts_launch_without_window`:
       - write temp executable `fake-godot.sh`: `#!/bin/sh\necho $$ > "$FAKE_PID_FILE"\nsleep 30\n`; ensure executable; set `FAKE_PID_FILE` in parent env (or embed path in script) before launch;
       - `SessionManager` config preferred backend `MacosNative`, preferred renderer `Metal`; launch fixture `sample_ui` with `godot_executable: fake`, `renderer: Metal`, `auto_import: false`, launch timeout 15s; expect `Err(McpError::DisplayBackend(msg))` where msg contains `injection` or `Godot.app`; read pid file and assert process/group dead within 3s.
  - Run `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo check --tests` on Linux (macOS test file compiles to empty due to `#![cfg]`; ensure no Linux unused-warning issues in shared helpers, e.g. `#[allow(dead_code)]` on helpers where needed).

- [ ] **Step 3: Add macOS CI job**
  - In `.github/workflows/ci.yml` add:
    ```yaml
    macos:
      name: macOS arm64 (clippy, unit, live integration)
      runs-on: ${{ matrix.os }}
      strategy:
        fail-fast: false
        matrix:
          os: [macos-15, macos-26]
      timeout-minutes: 45
      steps:
        - uses: actions/checkout@v4
        - uses: dtolnay/rust-toolchain@stable
          with:
            components: clippy
        - uses: Swatinem/rust-cache@v2
          with:
            key: macos-${{ matrix.os }}
        - name: Install FFmpeg if missing
          run: command -v ffmpeg >/dev/null 2>&1 || brew install ffmpeg
        - name: Download pinned Godot 4.8-stable
          shell: bash
          run: |
            set -euo pipefail
            VERSION=4.8-stable
            DEST="$RUNNER_TEMP/godot"
            mkdir -p "$DEST"
            ASSET="Godot_v${VERSION}_macos.arm64.zip"
            BASE="https://github.com/godotengine/godot/releases/download/${VERSION}"
            if ! curl -fL -o "$RUNNER_TEMP/godot.zip" "$BASE/$ASSET"; then
              ASSET="Godot_v${VERSION}_macos.universal.zip"
              curl -fL -o "$RUNNER_TEMP/godot.zip" "$BASE/$ASSET"
            fi
            curl -fL -o "$RUNNER_TEMP/SHA512-SUMS.txt" "$BASE/SHA512-SUMS.txt"
            (cd "$RUNNER_TEMP" && grep " ${ASSET}$" SHA512-SUMS.txt | shasum -a 512 -c -)
            unzip -q "$RUNNER_TEMP/godot.zip" -d "$DEST"
            test -x "$DEST/Godot.app/Contents/MacOS/Godot"
            "$DEST/Godot.app/Contents/MacOS/Godot" --version
            echo "GODOT_RUNTIME_MCP_GODOT=$DEST/Godot.app/Contents/MacOS/Godot" >> "$GITHUB_ENV"
        - name: Clippy
          run: cargo clippy --all-targets -- -D warnings
        - name: Unit tests
          run: cargo test --lib
        - name: Live integration tests (no skips allowed)
          env:
            GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION: "1"
          run: cargo test --test integration_session --test integration_mcp --test integration_cli --test integration_macos -- --test-threads=1
        - name: Collect macOS diagnostics on failure
          if: failure()
          shell: bash
          run: |
            mkdir -p "$RUNNER_TEMP/macos-diag"
            { launchctl managername || true; sw_vers || true; lsappinfo front || true; pgrep -lf Godot || true; } > "$RUNNER_TEMP/macos-diag/env.txt" 2>&1
            echo "$GODOT_RUNTIME_MCP_GODOT" >> "$RUNNER_TEMP/macos-diag/env.txt" 2>&1 || true
        - uses: actions/upload-artifact@v4
          if: failure()
          with:
            name: macos-diag-${{ matrix.os }}
            path: ${{ runner.temp }}/macos-diag
            if-no-files-found: warn
    ```
    Adjust checksum grep pattern to the actual format of `SHA512-SUMS.txt` (e.g., `*` prefix or two spaces) so it matches `ASSET`; verify during first CI run. If `macos-15` in this repository is arm64 per spike; if runner turns out Intel, fail fast on `uname -m` check (`test "$(uname -m)" = "arm64"`).

- [ ] **Step 4: Verify locally on Linux and remotely on macOS**
  - Local: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib && cargo check --tests`
  - Push branch and trigger macOS workflow; expected both `macos-15` and `macos-26` jobs PASS with zero skipped live tests. Fix any macOS-only compile/test issues in a follow-up commit within this task if needed.

- [ ] **Step 5: Commit**
  - Run: `git add tests/common/mod.rs tests/integration_macos.rs tests/fixtures/macos_user_dir tests/fixtures/macos_desktop_probe.c tests/integration_mcp.rs tests/integration_session.rs tests/integration_cli.rs .github/workflows/ci.yml && git commit -m "test: add macOS integration gates, e2e coverage and CI matrix"`

---

### Task 6: Release Artifact, Installer, and Documentation

**Files:**
- Modify: `.github/workflows/release.yml`
- Modify: `install.sh`
- Modify: `README.md`
- Modify: `skills/godot-runtime-mcp/SKILL.md`
- Modify: local `AGENTS.md` (untracked; **do not commit**)

**Interfaces:**
- Consumes: existing release matrix/packaging, `install.sh` `detect_target`, README platform matrix, skill renderer docs.
- Produces: `godot-runtime-mcp-aarch64-apple-darwin.tar.gz` release asset built on `macos-15`; installer selects it only on `Darwin:arm64`; docs describe macOS support boundary, official Godot.app prerequisite, `metal` renderer.

- [ ] **Step 1: Update release workflow**
  - Add matrix entry:
    ```yaml
    - os: macos-15
      target: aarch64-apple-darwin
      archive: tar.gz
    ```
  - Rename `Package Linux tarball` step to `Package tarball`; before tar on macOS (`if: matrix.target == 'aarch64-apple-darwin'`) run `codesign --force --sign - "target/${{ matrix.target }}/release/godot-runtime-mcp"`; verify archive name matches `install.sh` expected `godot-runtime-mcp-aarch64-apple-darwin.tar.gz`.
  - Existing `release` job `sha256sum godot-runtime-mcp-*` picks up the new asset automatically; no extra change.
  - No Intel asset added.

- [ ] **Step 2: Update `install.sh`**
  - Change `Darwin:x86_64)` case to `printf ""` (with a short comment that Intel macOS is unsupported and falls back to source build) so it never requests a nonexistent `x86_64-apple-darwin` prebuilt; keep `Darwin:arm64|Darwin:aarch64)` → `aarch64-apple-darwin`.
  - Validate syntax: `sh -n install.sh`; optionally run `GODOT_MCP_DRY_RUN=1 sh install.sh` on Linux to confirm no regression.

- [ ] **Step 3: Update README and skill docs**
  - `README.md`:
    - Intro/features: mention macOS 15+ Apple Silicon support using `macos-native` non-activating injected window (no visible window, no Dock/Cmd+Tab entry, no focus steal, cursor never moves) and `metal` (fallback `opengl3`); keep Linux details.
    - Prerequisites: split Linux and macOS; macOS requires Apple Silicon, macOS 15+, official `Godot.app` 4.8-stable (`.app` bundle or `Contents/MacOS/Godot`; installed via `--godot`/`GODOT_RUNTIME_MCP_GODOT`/config or `/Applications`), FFmpeg optional, no Weston/Xvfb/lavapipe; note Vulkan/MoltenVK unsupported; note Gatekeeper/quarantine workaround (`xattr -dr com.apple.quarantine <path>`) if downloaded via browser; Intel/older macOS out of scope.
    - CLI reference: `doctor`/`probe`/discovery mention macOS app bundle and macOS doctor block.
    - Architecture/platform matrix: add `macOS | macos-native | metal (default), opengl3 | Supported (Apple Silicon, macOS 15+, Godot 4.8-stable)`; update diagram backend list and process isolation wording (`PR_SET_PDEATHSIG` Linux-only, parent-PID watchdog + SETSID on macOS).
  - `skills/godot-runtime-mcp/SKILL.md`: core rule/mention platform display sessions (`linux-weston-gl`/`linux-xvfb` on Linux, `macos-native` on macOS); renderer options list includes `metal`; add note that macOS requires official Godot.app 4.8-stable and uses `macos-native` (metal/opengl3).
  - Local `AGENTS.md` (untracked): update layout/gotchas/verify prose for `macos/macos_inject.m`, `build.rs`, macOS CI matrix + `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1`; leave file untracked and out of commit.

- [ ] **Step 4: Verify and commit everything except `AGENTS.md`**
  - Run: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --lib && sh -n install.sh`
  - Run `git status --short`; confirm `AGENTS.md` remains untracked and is not staged.
  - Run: `git add .github/workflows/release.yml install.sh README.md skills/godot-runtime-mcp/SKILL.md && git commit -m "docs: document and ship macOS Apple Silicon support"`
  - Final check: `git log --oneline -7` shows the spec commit plus one commit per task; `git status --short` shows only `?? AGENTS.md`.
