# Windows Runtime Support Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run the existing 22 MCP tools against real Godot 4 on Windows x64 without showing a window, taking focus, or moving the physical cursor on the user's input desktop.

**Architecture:** `win32-desktop` creates a desktop in the supervisor's window station and launches Godot directly onto it. A creation-time Job Object owns the process tree. Godot's existing TCP bridge remains the source of input events and frame captures. The first task measures which renderer and desktop configuration work on the supported host and CI before any backend is exposed to users.

**Tech Stack:** Rust 2021, a Windows-only `windows-sys` dependency, Win32 Desktop and process APIs, Job Objects, Godot 4.8-stable, GitHub Actions.

**Spec:** The Windows backend section in [Godot Runtime MCP Design](../specs/2026-12-06-godot-runtime-mcp-design.md#windows-backend-v1-stub-v11-implementation) defines the feature. This plan selects Windows 11 x64 for the supported user configuration and treats Windows Server CI as a separate verification environment.

## Global Constraints

- Support Windows 11 x64 in an interactive desktop session with the official Godot 4.8-stable x64 distribution. Keep the existing Windows MSVC build target. Add support claims for other Windows versions or architectures only after equivalent verification.
- Never call `SwitchDesktop` in the runtime. Desktop creation or attachment failure ends the launch before Godot can start on the user's input desktop. Services and Session 0 return an actionable error.
- Preserve the existing MCP tools, JSON fields and bridge protocol. Read PNGs and video frames from the Godot viewport. The feature needs no Windows desktop capture, display mirroring, or external runtime helper.
- Accept a renderer only after the bridge reports the expected driver. Explicit modes get one attempt. Automatic fallback stays inside the isolated desktop backend and retries only display or renderer failures.
- Keep Windows dependencies and native code under `cfg(windows)`. Keep the Linux and macOS renderer and process behavior covered by their existing suites.
- Windows CI must keep compile coverage even when the live runner is unavailable. Require a separate live job that treats missing prerequisites as failures before documenting or releasing Windows runtime support.

## Review Focus

- Desktop setup failure must leave the active desktop and process list unchanged. Task 2 checks failure before process creation.
- Early supervisor death and descendant processes must be covered by the job. Tasks 2 and 5 terminate the supervisor and observe retained process handles.
- Concurrent sessions must keep their desktop, inherited handles and environment separate. Task 2 launches two fixture processes with disjoint inputs.
- Godot can select a different renderer internally. Task 3 checks the actual driver, explicit request failures and automatic fallback.
- Rendering and resize can depend on whether the isolated desktop is active and on the host's screen or GPU. Tasks 1 and 5 verify real frames, resizing and a foreground application throughout the session.

## File Map

| Files | Responsibility |
| --- | --- |
| `src/display/windows_desktop.rs`, `src/display/mod.rs` | Private desktop lifetime, platform selection and renderer arguments |
| `src/session/process.rs`, new `src/session/process/windows.rs`, `Cargo.toml` | Windows process, Job Object, standard handles, command line and environment |
| `src/config.rs`, `src/mcp/tools.rs`, `src/session/mod.rs` | Renderer configuration and bridge validation, Godot executable resolution, isolated user directories |
| `src/probe.rs`, `src/main.rs` | Renderer smoke matrix and Windows diagnostics |
| `tests/common/mod.rs`, new `tests/integration_windows.rs`, new `tests/fixtures/windows/`, `.github/workflows/ci.yml` | Strict Windows integration coverage and live runner |
| `README.md`, `skills/godot-runtime-mcp/SKILL.md`, `install.ps1`, `.github/workflows/release.yml` | Document the proven support boundary and verify the existing Windows artifact |

### Task 1: Prove the Isolated Desktop and Renderer Matrix

- [ ] **Build a disposable Windows probe.** Keep the probe in a temporary directory or a spike branch. Run it on Windows 11 x64 while a recognizable application is foreground. Create a randomly named desktop in the current interactive station with `CreateDesktopW`. Launch the official Godot executable using `CreateProcessW` and an explicit station and desktop in `STARTUPINFOEXW.StartupInfo.lpDesktop`. Keep the real input desktop active. Use the repository's colored probe scene and bridge to read a 640×360 PNG, then resize to 1280×720 and capture again. Record what happens for a requested size greater than the host screen, such as 1600×900 on a 1024×768 desktop.
- [ ] **Record renderer and isolation evidence.** Try `d3d12` and `vulkan` with Forward+, then `opengl3` and `opengl3_angle` with Compatibility. For each candidate record the requested and reported drivers, adapter name, viewport and PNG sizes, and whether input and screenshot succeed without switching to the private desktop. Check the active desktop name, foreground HWND, cursor position and top-level windows belonging to the test PID while launching, clicking, resizing and stopping. Include a fixture call to `Input.warp_mouse` to measure physical cursor isolation. A black PNG or a render that works only after switching desktops fails the candidate.
- [ ] **Reproduce on the Windows CI host.** Test `windows-latest` with the same asset and fixture. Treat WARP or another software adapter as a candidate only if the exact Godot command, required files and adapter are verified. If hosted CI cannot provide both a working renderer and a usable interactive input desktop, use a Windows 11 x64 runner with an interactive login for the required live job. Record the tested configuration and setup commands. Stop before shipping if no suitable live runner exists. Avoid downloading renderer DLLs during runtime or requiring users to replace files next to Godot.
- [ ] **Record the gates in the plan.** Save the project, runner image, OS build, Godot version, adapter, actual driver, dimensions and pass/fail evidence. Use the proven subset in Task 3. Prefer `d3d12 → vulkan → opengl3 → opengl3_angle` among passing hardware candidates, followed by a software candidate only when proven. If a separate desktop cannot uphold the isolation checks, document the failing condition and revisit the backend design before proceeding. Commit the results as documentation.

### Task 2: Implement Windows Desktop and Process Ownership

**Interfaces:** Add Windows-only `ManagedChild::spawn_windows(cmd: &GodotCommandSpec, ctx: &DisplayLaunchContext, desktop: Option<&OsStr>) -> Result<ManagedChild>`. Preserve the observable semantics of `id`, `try_wait`, `wait`, `take_stdout`, `take_stderr`, and `terminate_group`. `Win32DesktopBackend` holds the desktop handle through the last child exit and exposes the existing `DisplayBackend` methods.

- [ ] **Write Windows process tests.** A fixture must report its desktop name, PID, arguments and selected environment keys, then write usable stdout and stderr. Round-trip empty arguments, embedded quotes, trailing backslashes and paths containing spaces and non-ASCII characters. Start two children with different environment and handles. Verify each child's desktop and pipe output, with no cross-session leakage. Inject a desktop creation failure and verify zero child launches. Retain process handles while testing descendant cleanup on normal stop, early leader exit, cancellation and forced supervisor exit.
- [ ] **Implement desktop creation and process launch.** Require the interactive station established in Task 1, use a unique desktop name, retain the desktop with an RAII guard and close it with `CloseDesktop`. Use `CreateProcessW` with the full executable path in `lpApplicationName`, writable UTF-16 command line, explicit cwd, and a double-NUL-terminated Unicode environment block. Merge inherited environment and contextual removals/overrides case-insensitively and preserve Windows drive entries. Use validated Windows argument quoting. Keep logs on pipes with bounded async readers and use `NUL` for stdin. Use a child-handle allowlist via `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` and close the parent's copies of child handles after spawn so readers see EOF.
- [ ] **Implement Job Object ownership.** Create a private non-inheritable job, set `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and assign it at creation through `PROC_THREAD_ATTRIBUTE_JOB_LIST`. Keep job and process handles in the supervisor, never allow breakaway, and propagate job assignment failure. Wait using process handles without blocking the Tokio executor. On shutdown, retain the existing bridge quit grace period, then terminate the job and bound the wait for process and pipe cleanup. Route Windows headless auto-import through the same process manager with `desktop: None` so a supervisor crash also cleans up that process tree.
- [ ] **Verify and commit.** Run the focused Windows tests and `cargo check --all-targets --target x86_64-pc-windows-msvc`. Run the existing Linux verification commands in their documented order. Commit launcher and lifetime changes together.

### Task 3: Plan Windows Renderer Attempts and Isolate Godot Data

**Interfaces:** Extend `plan_attempts_for_platform`, `RendererMode`, `parse_renderer_mode`, the MCP launch schema and the existing bridge hello validation. Reuse a single Windows renderer table for planning and probing. Keep `BackendKind::Win32Desktop` serialized as `win32-desktop`.

- [ ] **Write planner and handshake tests before implementation.** Assert Windows Auto yields exactly the Task 1 sequence and promotes a proven config preference to the first attempt. Explicit modes produce one attempt. Unsupported backend/renderer pairs fail before creating a desktop. A bridge reporting the wrong engine driver produces a display failure that Auto can retry and an explicit request returns directly. A missing scene still returns a project error without retry. Verify that Linux and macOS reject Windows-only modes explicitly.
- [ ] **Add the supported modes and launch context.** Add `d3d12` and `opengl3_angle` to the public renderer set only if independently proven. Preserve the public meaning of `opengl3` as native OpenGL. Use each candidate's exact driver and rendering method from Task 1, keep dummy audio, and reject the existing Linux software modes on Windows unless Task 1 proves an equivalent with the same API meaning. Confirm the actual driver from the bridge hello before publishing session metadata. Classify Windows renderer setup failures using the diagnostics observed in the spike.
- [ ] **Extend per-session user directories.** Use separate session paths for Windows `APPDATA` and `LOCALAPPDATA` and pass both through auto-import, initial launch and hard reload when isolation is enabled. Let a non-isolated session inherit both values. Add tests for two simultaneous sessions, write a `user://` sentinel to each, and verify the sentinel stays within its own session directory. Keep the Linux XDG and macOS HOME behavior.
- [ ] **Verify and commit.** Run planner, config and bridge validation tests. On Windows run the supported renderer smoke against each explicit candidate and verify that Auto reports the accepted renderer. Run the documented cross-platform verification and commit.

### Task 4: Add Windows Discovery, Doctor and Probe

- [ ] **Write discovery and report tests.** Use temporary Godot directories with paths containing spaces and Unicode. Verify explicit `--godot`, `GODOT_RUNTIME_MCP_GODOT`, configured binary and discovery precedence. Cover ordinary `.exe`, the distribution's console executable if supported, and an invalid override with no fallback. Keep existing override behavior on Linux and macOS.
- [ ] **Implement Windows discovery and diagnostics.** Check Windows PATH, including the distribution's versioned executable names, and existing Steam discovery where available. Validate executables through the existing bounded version probe. In `src/main.rs`, add an optional Windows report with architecture, backend, interactive session and desktop availability. For `doctor --skip-probe`, health requires a resolved Godot executable, valid config and desktop availability. For a live doctor, also require a successful smoke run. Report driver and desktop initialization errors separately and omit Linux-only dependency hints on Windows.
- [ ] **Implement the Windows probe matrix.** Use the Task 3 table for `probe --all`, report each result and select the first successful candidate. Plain `probe` stops at the first pass. Capture and validate a non-black PNG at the requested size and always clean the session after each attempt. Verify that `init` saves the actual recommended backend and renderer.
- [ ] **Verify and commit.** Run Windows CLI tests for default and all-renderer probes, `doctor --json`, isolated setup and `init --skip-setup`. Run the documented verification sequence and commit.

### Task 5: Gate Windows Live Behavior and Release Readiness

- [ ] **Create `tests/integration_windows.rs` and build the desktop fixture.** Use `OpenInputDesktop` and `GetUserObjectInformationW` to identify the input desktop, `GetForegroundWindow` and `GetCursorPos` for foreground and cursor observations, and desktop-specific enumeration to identify windows by PID. Run a separate foreground fixture to establish the baseline. Check that the active desktop and foreground HWND stay the same, no Godot window appears there, and the physical cursor remains fixed while a real launch, click, text input, cursor warp, resize, capture and stop run. Compare PNG dimensions and crop rectangles against viewport bounds after resize and verify a non-black screenshot.
- [ ] **Test lifecycle and the full tool suite.** Use the shared MCP client and failure-on-missing-prerequisite logic in `tests/common/mod.rs`. Exercise hard reload, two simultaneous sessions, project crash, malformed config, supervisor termination with descendants, and no residual windows, job members or processes after cleanup. Retain process handles across death checks. Continue running CLI, MCP and session tests on Linux and macOS. Keep Linux-specific compositor assertions behind their platform check.
- [ ] **Add the required Windows Actions job.** Pin the Task 1 runner and the official `Godot_v4.8-stable_win64.exe.zip` asset. Verify it against the published `SHA512-SUMS.txt` entry before extraction. Run Clippy, library tests, and `cargo test --no-fail-fast --test integration_cli --test integration_mcp --test integration_session --test integration_windows -- --test-threads=1` with `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1` and FFmpeg available. Collect Godot logs, renderer/adapter, desktop and process diagnostics on failure. Confirm that a missing required prerequisite exits nonzero. Require a green run on the supported Windows host before advertising support.
- [ ] **Verify packaging and update the docs.** Test the existing `x86_64-pc-windows-msvc` ZIP and `install.ps1` path on the proven Windows host, including checksum and a successful `doctor` using the installed executable. Update the platform matrix, supported renderer list and requirements in the README and skill. Update contributor verification instructions with the Windows live gate. Commit documentation and any necessary packaging adjustments after the gate passes.

## Native API References

- [CreateDesktopW](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-createdesktopw) and [STARTUPINFOW](https://learn.microsoft.com/windows/win32/api/processthreadsapi/ns-processthreadsapi-startupinfow)
- [Job Objects](https://learn.microsoft.com/windows/win32/procthread/job-objects)
- [Godot rendering driver reporting](https://docs.godotengine.org/en/4.4/classes/class_renderingserver.html#class-renderingserver-method-get-current-rendering-driver-name)
- [Godot 4.8-stable distribution](https://github.com/godotengine/godot/releases/tag/4.8-stable)
