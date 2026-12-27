# AGENTS.md

Rust (edition 2021) MCP stdio server + CLI that runs Godot 4 scenes in an isolated Weston/Xvfb display on Linux or a non-activating window on macOS. Lib crate `godot_runtime_mcp` (`src/lib.rs`), binary `src/main.rs`.

## Verify (mirrors CI, run in this order)
- `cargo fmt --check` -> `cargo clippy --all-targets -- -D warnings` -> `cargo test --lib`
- Linux CI runs `--lib` tests. macOS CI runs live tests on arm64 macOS 15 and 26 with `GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION=1`. Set `GODOT_RUNTIME_MCP_GODOT` to a real Godot binary and provide Weston/Xvfb on Linux or an Aqua login session with the official Godot.app 4.8-stable on macOS.
- Windows CI is only `cargo check --all-targets`; keep unix-only code behind `cfg(unix)` (`libc` is a unix-only dep, `src/display/windows_desktop.rs` is a stub).

## Layout
- `src/mcp/` — MCP server and tool definitions (`tools.rs`); `src/session/` — Godot process, logs, session lifecycle; `src/display/` — Weston, Xvfb, macOS and Windows backends; `src/bridge/` — host-side bridge protocol.
- `build.rs` compiles and signs `macos/macos_inject.m` on macOS. The embedded library handles window activation and the supervisor watchdog.
- `bridge/mcp_bridge.gd` is the in-game GDScript, embedded via `include_str!` in `src/session/mod.rs` (`BRIDGE_GD`) and written into each session dir. Editing it requires a Rust rebuild; bridge protocol changes must be kept in sync with `src/bridge/protocol.rs`.
- `src/setup.rs` (largest file) configures 17 coding agents' MCP configs; `tests/fixtures/sample_ui` is the Godot project used by integration tests.
- `skills/godot-runtime-mcp/SKILL.md` is the user-facing agent skill; update it and README (tool count is stated as 22) when adding/changing tools.

## Gotchas
- Never launch Weston with `--shell=kiosk` (segfaults on warm restart, Weston 14.0.2); current flags: `--backend=headless --renderer=gl --idle-time=0 --no-config`.
- Host `DISPLAY`/`WAYLAND_DISPLAY`/`WAYLAND_SOCKET` are deliberately scrubbed for the Godot child; don't leak them.
- `godot_record_video` needs FFmpeg (`GODOT_RUNTIME_MCP_FFMPEG` or PATH) — optional.
- Design specs/plans live in `docs/superpowers/{specs,plans}`.
