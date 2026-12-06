use std::path::PathBuf;
use std::process::Command;

use godot_runtime_mcp::{load_config, resolve_godot_executable, setup::known_agents};
use serde_json::Value;
use tempfile::TempDir;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_godot-runtime-mcp")
}

fn binary_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(name).is_file())
}

fn host_godot_executable() -> Option<PathBuf> {
    resolve_godot_executable(
        None,
        std::env::var("GODOT_RUNTIME_MCP_GODOT").ok().as_deref(),
        None,
    )
    .ok()
}

#[test]
fn test_cli_doctor_json_and_probe() {
    let xdg_tmp = TempDir::new().unwrap();
    let cfg_path = xdg_tmp.path().join("godot-runtime-mcp").join("config.toml");

    // Always test doctor --json --skip-probe regardless of host Godot availability.
    let skip_out = Command::new(bin_path())
        .args(["doctor", "--json", "--skip-probe", "--config"])
        .arg(&cfg_path)
        .env("XDG_CONFIG_HOME", xdg_tmp.path())
        .output()
        .expect("doctor --skip-probe should execute");
    assert!(
        skip_out.status.success(),
        "doctor --skip-probe failed: {}",
        String::from_utf8_lossy(&skip_out.stderr)
    );
    let skip_json: Value =
        serde_json::from_slice(&skip_out.stdout).expect("doctor --skip-probe stdout must be JSON");
    assert_eq!(skip_json["probe_skipped"], Value::Bool(true));

    let Some(godot_exe) = host_godot_executable() else {
        eprintln!("skipping live doctor/probe CLI check: no Godot 4 executable found");
        return;
    };
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live doctor/probe CLI check: neither weston nor Xvfb found in PATH");
        return;
    }

    let doc_out = Command::new(bin_path())
        .args(["doctor", "--json", "--config"])
        .arg(&cfg_path)
        .arg("--godot")
        .arg(&godot_exe)
        .env("XDG_CONFIG_HOME", xdg_tmp.path())
        .output()
        .expect("doctor --json should execute");
    assert!(
        doc_out.status.success(),
        "doctor --json failed: {}",
        String::from_utf8_lossy(&doc_out.stderr)
    );

    let doc_json: Value =
        serde_json::from_slice(&doc_out.stdout).expect("doctor --json stdout must be valid JSON");
    assert_eq!(doc_json["healthy"], Value::Bool(true));
    assert_eq!(
        doc_json["probe"]["recommended"]["success"],
        Value::Bool(true),
        "expected passing recommended probe in doctor JSON: {doc_json:#}"
    );

    let probe_out = Command::new(bin_path())
        .arg("probe")
        .arg("--godot")
        .arg(&godot_exe)
        .env("XDG_CONFIG_HOME", xdg_tmp.path())
        .output()
        .expect("probe should execute");
    assert!(
        probe_out.status.success(),
        "probe failed: stdout={}\nstderr={}",
        String::from_utf8_lossy(&probe_out.stdout),
        String::from_utf8_lossy(&probe_out.stderr)
    );
    let probe_stdout = String::from_utf8_lossy(&probe_out.stdout);
    assert!(
        probe_stdout.contains("PASS"),
        "expected PASS in probe output:\n{probe_stdout}"
    );
    assert!(
        probe_stdout.contains("Recommended:"),
        "expected Recommended line in probe output:\n{probe_stdout}"
    );
}

#[test]
fn test_cli_probe_all_json_runs_matrix() {
    let Some(godot_exe) = host_godot_executable() else {
        eprintln!("skipping live probe --all check: no Godot 4 executable found");
        return;
    };
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live probe --all check: neither weston nor Xvfb found in PATH");
        return;
    }

    let xdg_tmp = TempDir::new().unwrap();
    let out = Command::new(bin_path())
        .args(["probe", "--all", "--json", "--godot"])
        .arg(&godot_exe)
        .env("XDG_CONFIG_HOME", xdg_tmp.path())
        .output()
        .expect("probe --all --json should execute");
    assert!(
        out.status.success(),
        "probe --all --json failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value =
        serde_json::from_slice(&out.stdout).expect("probe --all --json must emit valid JSON");
    let results = report["results"].as_array().expect("results array");
    assert!(
        results.len() >= 4,
        "expected full matrix results (>= 4), got {}",
        results.len()
    );
    assert!(
        results.iter().any(|r| r["success"] == Value::Bool(true)),
        "expected at least one successful candidate in matrix: {report:#}"
    );
}

#[test]
fn test_cli_setup_list_dry_run_install_and_uninstall_isolated_home() {
    let fake_home = TempDir::new().unwrap();
    let xdg_cfg = fake_home.path().join(".config");
    let claude_path = fake_home.path().join(".claude.json");
    let initial_claude = serde_json::json!({
        "mcpServers": {
            "sibling": { "command": "/usr/bin/sibling", "args": [] }
        }
    });
    let initial_claude_str = serde_json::to_string_pretty(&initial_claude).unwrap();
    std::fs::write(&claude_path, &initial_claude_str).unwrap();

    // --list prints all 17 agent IDs
    let list_out = Command::new(bin_path())
        .args(["setup", "--list"])
        .env("HOME", fake_home.path())
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("setup --list should run");
    assert!(list_out.status.success());
    let list_stdout = String::from_utf8_lossy(&list_out.stdout);
    for agent in known_agents() {
        assert!(
            list_stdout.contains(agent.id),
            "setup --list missing agent '{}'",
            agent.id
        );
    }

    // --dry-run does not modify .claude.json or create codex/opencode files
    let dry_out = Command::new(bin_path())
        .args([
            "setup",
            "--agents",
            "claude,codex,opencode",
            "--dry-run",
            "--binary",
            "/tmp/fake-godot-runtime-mcp",
        ])
        .env("HOME", fake_home.path())
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("setup --dry-run should run");
    assert!(
        dry_out.status.success(),
        "setup --dry-run failed: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&claude_path).unwrap(),
        initial_claude_str
    );
    assert!(!fake_home.path().join(".claude.json.bak").exists());
    assert!(!fake_home.path().join(".codex/config.toml").exists());
    assert!(!fake_home
        .path()
        .join(".config/opencode/opencode.json")
        .exists());

    // Real install across claude, codex, opencode
    let install_out = Command::new(bin_path())
        .args([
            "setup",
            "--agents",
            "claude,codex,opencode",
            "--binary",
            "/tmp/fake-godot-runtime-mcp",
        ])
        .env("HOME", fake_home.path())
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .output()
        .expect("setup install should run");
    assert!(
        install_out.status.success(),
        "setup install failed: {}",
        String::from_utf8_lossy(&install_out.stderr)
    );
    assert!(fake_home.path().join(".claude.json.bak").exists());
    let claude_after: Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(
        claude_after["mcpServers"]["sibling"]["command"],
        "/usr/bin/sibling"
    );
    assert_eq!(
        claude_after["mcpServers"]["godot-runtime-mcp"]["command"],
        "/tmp/fake-godot-runtime-mcp"
    );
    let opencode_after: Value = serde_json::from_str(
        &std::fs::read_to_string(fake_home.path().join(".config/opencode/opencode.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(opencode_after["mcp"]["godot-runtime-mcp"]["type"], "local");
    assert_eq!(
        opencode_after["mcp"]["godot-runtime-mcp"]["enabled"],
        Value::Bool(true)
    );
    let codex_after: toml::Table =
        std::fs::read_to_string(fake_home.path().join(".codex/config.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(
        codex_after["mcp_servers"]["godot-runtime-mcp"]["command"].as_str(),
        Some("/tmp/fake-godot-runtime-mcp")
    );

    // Uninstall preserves sibling
    let uninstall_out = Command::new(bin_path())
        .args([
            "setup",
            "--agents",
            "claude,codex,opencode",
            "--uninstall",
            "--binary",
            "/tmp/fake-godot-runtime-mcp",
        ])
        .env("HOME", fake_home.path())
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .output()
        .expect("setup uninstall should run");
    assert!(uninstall_out.status.success());
    let claude_uninstalled: Value =
        serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert!(claude_uninstalled["mcpServers"]
        .get("godot-runtime-mcp")
        .is_none());
    assert_eq!(
        claude_uninstalled["mcpServers"]["sibling"]["command"],
        "/usr/bin/sibling"
    );
}

#[test]
fn test_cli_init_non_interactive_skip_setup_writes_temp_config() {
    let Some(godot_exe) = host_godot_executable() else {
        eprintln!("skipping live init check: no Godot 4 executable found");
        return;
    };
    if !binary_in_path("weston") && !binary_in_path("Xvfb") {
        eprintln!("skipping live init check: neither weston nor Xvfb found in PATH");
        return;
    }

    let fake_home = TempDir::new().unwrap();
    let cfg_path = fake_home.path().join("custom").join("config.toml");

    let out = Command::new(bin_path())
        .args(["init", "--non-interactive", "--skip-setup", "--godot"])
        .arg(&godot_exe)
        .arg("--config")
        .arg(&cfg_path)
        .env("HOME", fake_home.path())
        .env("XDG_CONFIG_HOME", fake_home.path().join(".config"))
        .output()
        .expect("init should run");
    assert!(
        out.status.success(),
        "init failed: stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        cfg_path.exists(),
        "expected config.toml at {}",
        cfg_path.display()
    );

    let loaded = load_config(Some(&cfg_path))
        .expect("saved config must parse")
        .expect("saved config must exist");
    assert_eq!(
        loaded.godot.executable.as_deref(),
        Some(godot_exe.as_path())
    );
    assert_ne!(
        loaded.display.preferred_backend,
        godot_runtime_mcp::BackendKind::Auto
    );
    assert_ne!(
        loaded.display.preferred_renderer,
        godot_runtime_mcp::RendererMode::Auto
    );
}
