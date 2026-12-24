# macOS (Apple Silicon) support — design

**Date:** 2026-12-24
**Status:** Approved for implementation
**Scope:** macOS support for modern Apple Silicon systems. Windows is out of scope and will get its own spec. Linux behaviour must not change.

## 1. Goal and support boundary

Bring the existing Linux promise to modern Apple Silicon Macs without a degraded mode:

- No window appears on the user's desktop, Dock, or Cmd+Tab.
- The frontmost application never changes; keyboard focus is never stolen.
- The physical cursor never moves, even when tools use `Input.warp_mouse`.
- Audio stays muted (`--audio-driver Dummy`), no target project files are modified.
- All 22 MCP tools work against a real Godot 4 instance with GPU rendering (Godot's `--headless` dummy renderer is not used).

Support boundary:

- **Target:** Apple Silicon (`aarch64-apple-darwin`), macOS 15+ (Sequoia and later). Verification targets are GitHub-hosted `macos-15` and `macos-26` arm64 runners.
- **Godot:** pinned and tested against **4.8-stable** official macOS build. Older Godot versions and Intel Macs are not supported targets (best-effort only, no CI commitment).
- **Out of scope:** macOS < 15, Intel tuning, notarization/App Store, Godot 3, Windows.

## 2. Verified mechanism (spike evidence)

A throwaway spike (branch `spike/macos-display`, workflow run `51636225852`, Godot 4.8-stable) proved the mechanism on both `macos-15` arm64 and `macos-26` arm64 GitHub runners (Apple Paravirtual GPU, real Aqua WindowServer session):

| Check | Result |
| --- | --- |
| Render with `metal` / `forward_plus` | Works; 6-color test scene, 800x600 screenshot, ~120–240 fps |
| Render with `opengl3` / `gl_compatibility` | Works (ANGLE Metal renderer) |
| Render with `vulkan` (MoltenVK) | Works on macOS 15, **gray frame on macOS 26** → do not use on macOS |
| Focus steal (injected) | Front app stays `com.apple.TextEdit` (polled every 50 ms) |
| Focus steal (control, no injection) | Godot becomes frontmost; cursor moves 900,700 → 242,177 |
| Visible window | Desktop `screencapture` shows only TextEdit; no Dock icon; Godot viewport still renders |
| Interaction | Button click registered, `LineEdit` received typed `"hi"`, resize 640x480 → 800x600, `DisplayServer.window_is_focused()` true |
| Cursor with injection | Stays at 900,700 across click/hover tests |
| Intel runner | No Metal/Vulkan; software OpenGL ~8 fps — out of scope |

Mechanism: a small Objective-C dylib is injected into Godot with `DYLD_INSERT_LIBRARIES`. The official `Godot.app` is signed with the `com.apple.security.cs.allow-dyld-environment-variables` and `com.apple.security.cs.disable-library-validation` entitlements, so an ad-hoc-signed dylib loads without modifying Godot or disabling SIP (verified on all runners).

The dylib interposes public AppKit/CoreGraphics entry points:

- `-[NSApplication setActivationPolicy:]` → force `NSApplicationActivationPolicyAccessory` (no Dock/Cmd+Tab entry).
- `-[NSApplication activate]`, `activateIgnoringOtherApps:`, `-[NSRunningApplication activateWithOptions:]`, `TransformProcessType` → blocked.
- `-[NSWindow makeKeyAndOrderFront:]` → `orderFront:` only, plus `alphaValue = 0`, `ignoresMouseEvents = YES`, and synthetic `windowDidBecomeKey:` / `windowDidBecomeMain:` delegate notifications so Godot still believes the window is focused.
- `-[NSWindow makeKeyWindow]` → blocked.
- `CGWarpMouseCursorPosition` and `CGDisplayMoveCursorToPoint` → blocked so `Input.warp_mouse` cannot move the real cursor.

Rejected alternatives: `--headless` (dummy renderer, no frames), `--embedded` (`TOOLS_ENABLED` only, unavailable in release builds), `open -g` / accessory policy alone (spike control still stole focus and moved the cursor), private `CGVirtualDisplay` (fragile, private API).

## 3. Architecture

### 3.1 Platform types and renderer planning

- `BackendKind::MacosNative` (`macos-native`) added to `src/config.rs` (serde kebab-case and `as_str` in sync).
- `RendererMode::Metal` (`metal`) added; MCP `renderer` enum and config accept `metal`.
- `plan_backend_attempts_with_preferred` gains a real `#[cfg(target_os = "macos")]` branch (and the catch-all only errors for unsupported platforms). Planning is extracted behind a pure `plan_attempts_for_platform(platform, preferred_backend, preferred_renderer, requested_renderer)` so macOS ordering is unit-tested on Linux too.
- macOS plans:
  - `Auto` / preferred `macos-native` + renderer `Auto` → `(macos-native, metal)`, fallback `(macos-native, opengl3)`.
  - Explicit `metal` or `opengl3` → single attempt with that renderer (no downgrade, matching Linux explicit-renderer semantics).
  - `vulkan`, `software_vulkan`, `software_gl` on macOS → rejected with an actionable error (`use auto, metal, or opengl3`). Vulkan/MoltenVK is deliberately unsupported on macOS.
- `create_backend(MacosNative)` returns the real backend on macOS and `UnsupportedInV1`/`DisplayBackend` error elsewhere.
- `src/display/mod.rs` keeps `spawn_godot_with_context`; `StderrBuffer`/reader helpers are Linux-only and are not needed by the macOS backend (no compositor subprocess).

### 3.2 Embedded injected dylib

- Source lives at `macos/macos_inject.m`. `build.rs` (only when `CARGO_CFG_TARGET_OS == "macos"`) compiles it with `clang -dynamiclib -fobjc-arc -framework AppKit -framework ApplicationServices -arch <target-arch>`, ad-hoc signs with `codesign --force --sign -`, and writes `libgodot_runtime_macos_inject.dylib` into `OUT_DIR`. The Rust binary embeds it with `include_bytes!`. End users never need `clang` at runtime; build machines already need the macOS toolchain.
- At launch the backend writes the dylib bytes into the per-session temp dir (mode `0700`), and adds:
  - `DYLD_INSERT_LIBRARIES=<session_dir>/libgodot_runtime_macos_inject.dylib`
  - `GODOT_RUNTIME_MCP_INJECT_READY=<session_dir>/inject_ready`
- **Injection handshake (mandatory):** the dylib constructor installs all interpositions and then writes `pid=<getpid()>\n` atomically to the marker path. After spawning Godot, the backend waits (≤5 s) for the marker to exist and contain the child PID. If the child exits early or the marker is missing/mismatched, the backend kills the process group and returns `McpError::DisplayBackend` with a message pointing at the official `Godot.app` requirement. It must **never** continue without the marker — that would silently open a visible, focus-stealing window.
- `is_alive` tracks that the backend has not been stopped (there is no compositor process); `stderr_tail` is empty; `stop` is a no-op marker.

### 3.3 `src/display/macos_native.rs`

Implements `DisplayBackend`:

- `start(spec)` writes the embedded dylib to the session dir, creates the marker path, and returns `DisplayLaunchContext`:
  - `godot_args`: `--rendering-driver metal` for `Metal`, or `--rendering-driver opengl3 --rendering-method gl_compatibility` for `Opengl3`.
  - `env_vars`: dylib injection + marker path.
  - `backend_name: "macos-native"`, `effective_renderer` matching the chosen renderer.
  - `env_remove`: host display vars (harmless on macOS).
- `spawn_godot(cmd, ctx)` calls `spawn_godot_with_context` and then performs the marker handshake described above, terminating the group on failure.
- Shared session command spec (`build_godot_command_spec`) is unchanged: `--path`, `--script`, `--resolution`, `--single-window`, `--audio-driver Dummy`, `--accessibility-driver dummy`, `--max-fps`, optional `--language`.

### 3.4 Session environment and lifecycle

- **Isolated `user://`:** Godot on macOS ignores `XDG_*` and uses `$HOME/Library/Application Support` and `$HOME/Library/Caches`. When `isolated_user_dir` is true, the session creates `session_dir/xdg/home/{Library/Application Support/Godot,Library/Caches/Godot}` and sets `HOME` to `session_dir/xdg/home` for the Godot child. XDG variables are still set for compatibility. Otherwise the user's `HOME` is inherited.
- **Process isolation:** `ManagedChild::spawn_isolated` already uses `setsid()` and `-pgid` termination, which work on macOS. `PR_SET_PDEATHSIG` stays Linux-only.
- **Parent-death safety:** `GODOT_RUNTIME_MCP_PARENT_PID=<supervisor pid>` is passed to Godot on all platforms. `bridge/mcp_bridge.gd` checks `OS.is_process_running(parent_pid)` about once per second in `_process` and calls `quit(0)` if the supervisor is gone (in addition to TCP-disconnect cleanup). This covers supervisor `SIGKILL` on macOS and Linux.

### 3.5 Bridge behaviour on macOS

- Input tools already use `Input.parse_input_event`; the spike proved click, hover, key and text input work while the window is hidden. Blocked `Input.warp_mouse` does not break synthetic input because events carry their own positions.
- Fake key/main notifications keep `DisplayServer.window_is_focused()` true, matching Linux from MCP's point of view.
- **Retina/scale safety:** Godot reports window/viewport sizes in pixels, but screenshot crop math must not assume `image_size == viewport_visible_rect`. In `_handle_screenshot`, compute `scale_x = img.get_width() / viewport_size.x` and `scale_y = img.get_height() / viewport_size.y`, scale the control screen rect by that factor before applying `padding_px` (in image pixels) and clipping. On scale-1 CI this is a 1.0 multiplier.
- Bridge transport is loopback TCP (no Unix socket path-length issue) and the bridge script is embedded via `include_str!` as on Linux.

### 3.6 Discovery, `probe`, `doctor`, `init`, `setup`

- Godot discovery on macOS (`src/config.rs`) adds `/Applications/Godot.app/Contents/MacOS/Godot`, `/Applications/Godot_mono.app/Contents/MacOS/Godot`, `~/Applications/Godot*.app/Contents/MacOS/Godot`, plus existing env/PATH candidates. Explicit `--godot` / `GODOT_RUNTIME_MCP_GODOT` values pointing at a `.app` bundle directory resolve to `Contents/MacOS/Godot`.
- `probe.rs` macos branch: try `(macos-native, metal)`, then `(macos-native, opengl3)` when the first fails or `--all`; no gpu-index retries.
- `doctor` on macOS reports macOS version, arch, GUI session state (`launchctl managername` == `Aqua`), and the macOS backend instead of weston/Xvfb/lavapipe rows; Linux remediation hints remain Linux-only. JSON adds an optional `macos` block (`os_version`, `arch`, `gui_session`, `backend`). `healthy` requires resolved Godot, no config error, and (unless `--skip-probe`) a passing probe.
- `init` and `setup.rs` already contain some `target_os = "macos"` branches; tests for macOS config paths must pass on the macOS CI job. `setup --all` must not fail due to Linux-only assets.

### 3.7 Distribution

- `release.yml` adds `aarch64-apple-darwin` built natively on `macos-15` (arm64) and packaged as `godot-runtime-mcp-aarch64-apple-darwin.tar.gz`; SHA256SUMS includes it. No Intel asset.
- `install.sh` already maps `Darwin:arm64` to that asset name; `Darwin:x86_64` must not claim a supported prebuilt (fall back to source or print unsupported). Document official Godot.app prerequisite and Gatekeeper handling if needed.
- README platform matrix, quickstart prerequisites, `skills/godot-runtime-mcp/SKILL.md`, and `AGENTS.md` updated to describe macOS support and the official Godot.app requirement.

## 4. CI and verification

**Principle:** a skipped integration test is not evidence. On macOS CI, every live test must either run and pass or fail the job.

- New `macos` job in `ci.yml`, matrix `macos-15` and `macos-26` (arm64):
  1. Rust toolchain (stable, clippy + rustfmt not required on mac; clippy is).
  2. Download and cache pinned official Godot `4.8-stable` macOS build (checksum verified), expose `GODOT_RUNTIME_MCP_GODOT=<...>/Godot.app/Contents/MacOS/Godot`.
  3. Ensure `ffmpeg` is available (install via Homebrew if preinstalled check fails) so `godot_record_video` is exercised.
  4. `cargo clippy --all-targets -- -D warnings`, `cargo test --lib`.
  5. `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1 cargo test --test integration_session --test integration_mcp --test integration_cli -- --test-threads=1`.
  6. Upload session logs/screenshots/probe output as artifacts on failure.
- **Skip-gate refactor:** add shared integration test helpers:
  - `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1` turns every skip branch into a panic with the skip reason.
  - Platform display availability: Linux = `weston` or `Xvfb` in PATH; macOS = Aqua GUI session (`launchctl managername` == `Aqua`). Replace all `binary_in_path("weston") || binary_in_path("Xvfb")` gates in `integration_mcp.rs`, `integration_session.rs`, `integration_cli.rs`; gate Linux-only weston/Xvfb e2e tests with `#[cfg(target_os = "linux")]`.
  - CLI tests assert macOS probe --all produces `macos-native`/`metal` and `macos-native`/`opengl3` results.
- **macOS-specific integration tests (`tests/integration_macos.rs`, `cfg(target_os = "macos")`):**
  1. **Zero-disruption test:** open TextEdit as victim; record frontmost bundle id (`lsappinfo front`), cursor position, and visible Godot windows count via a tiny CoreGraphics helper compiled by the test; launch a session via `serve`/MCP, capture screenshot, click/hover/type/resize; assert frontmost app unchanged throughout (polled), cursor unchanged, and zero on-screen Godot windows with non-zero alpha. Stop TextEdit.
  2. **Renderer test:** `MacosNative` + `Metal` end-to-end launch/screenshot; and `Opengl3` fallback launch.
  3. **Isolation test:** with `isolated_user_dir: true`, assert `HOME` redirection causes `user://` under session dir (check by reading `OS.get_user_data_dir` via bridge or observable user data path) and that the user's real Application Support path is not written.
  4. **Orphan test:** `serve` with live session is killed with `SIGKILL`; Godot PID exits within a few seconds (parent-PID watchdog / socket close).
  5. **Injection failure test:** simulate missing injection (e.g. backend unit test spawning a dummy script that ignores `DYLD_INSERT_LIBRARIES`); launch returns an error and the process group is dead — no visible fallback.
- Existing `integration_mcp.rs` suite runs unchanged on macOS CI and becomes the full 22-tool parity gate (including video, hover tooltips, metrics, inspect_3d, resize, logs, wait_until).

## 5. Risks and limitations

- **Dependence on official Godot.app entitlements.** A locally signed/repackaged Godot may block `DYLD_INSERT_LIBRARIES`; the handshake turns this into a clear launch error instead of a visible window.
- **Public AppKit swizzles may change across macOS releases.** CI on `macos-15` and `macos-26` is the regression guard; a future macOS may require updating the dylib.
- **CI runners are VMs with a paravirtual GPU.** The window/focus/cursor semantics use a real Aqua WindowServer and are directly asserted; GPU-specific differences on physical M-series hardware are low risk but not covered by hardware CI.
- **Retina scale** is not reproducible on scale-1 CI displays; crop math is made ratio-based and must stay correct for both 1x and 2x.
- **Hidden window still renders.** It is a real alpha-0, non-activating window; GPU cost is inherent to rendering frames without `--headless`.
- **Vulkan/MoltenVK is unsupported on macOS** (broken on macOS 26 in spike). `metal` and `opengl3` are the supported renderers.
