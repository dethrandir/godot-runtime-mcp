use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use godot_runtime_mcp::config::{
    default_config_path, discover_godot_executables, load_config, resolve_godot_executable,
    save_config, DiscoveredGodot,
};
use godot_runtime_mcp::display::find_lavapipe_icd;
use godot_runtime_mcp::probe::{run_smoke_probe, ProbeReport};
use godot_runtime_mcp::setup::{
    apply_agent_setup, detect_agents, find_agent, is_agent_detected, known_agents,
    render_mcp_snippet, resolve_agent_config_path, AgentTarget, SetupActionStatus,
};

#[derive(Debug, Parser)]
#[command(
    name = "godot-runtime-mcp",
    version,
    about = "Zero-focus-steal Godot 4 runtime automation MCP server and CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Discover Godot, probe display backends, and write default config.toml
    Init(InitArgs),
    /// Install or remove MCP server entries across supported coding agents
    Setup(SetupArgs),
    /// Inspect Godot executable, virtual display backends, and Vulkan/OpenGL readiness
    Doctor(DoctorArgs),
    /// Run the embedded smoke probe across backend/renderer combinations
    Probe(ProbeArgs),
    /// Start the MCP server over stdio
    Serve,
}

#[derive(Debug, Args)]
struct InitArgs {
    /// Skip interactive confirmation prompts
    #[arg(long)]
    non_interactive: bool,

    /// Explicit path to the Godot 4 executable
    #[arg(long, value_name = "PATH")]
    godot: Option<PathBuf>,

    /// Skip configuring detected coding agents after saving config.toml
    #[arg(long)]
    skip_setup: bool,

    /// Write configuration to a custom path instead of the default config.toml
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct SetupArgs {
    /// Comma-separated list of agent IDs to configure (e.g. claude,codex,cursor)
    #[arg(long, value_name = "CSV", conflicts_with = "all")]
    agents: Option<String>,

    /// Configure all supported coding agents
    #[arg(long)]
    all: bool,

    /// Preview config changes without writing or modifying any files
    #[arg(long)]
    dry_run: bool,

    /// Remove the godot-runtime-mcp entry while preserving sibling MCP servers
    #[arg(long)]
    uninstall: bool,

    /// Explicit path to the godot-runtime-mcp binary recorded in agent configs
    #[arg(long, value_name = "PATH")]
    binary: Option<PathBuf>,

    /// List all supported agents, config paths, and detection status
    #[arg(long)]
    list: bool,
}

#[derive(Debug, Args)]
struct DoctorArgs {
    /// Emit diagnostic output as JSON
    #[arg(long)]
    json: bool,

    /// Skip running the live smoke probe
    #[arg(long)]
    skip_probe: bool,

    /// Explicit path to config.toml to inspect
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Explicit path to the Godot 4 executable
    #[arg(long, value_name = "PATH")]
    godot: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ProbeArgs {
    /// Test all backend/renderer combinations instead of stopping at the first passing candidate
    #[arg(long)]
    all: bool,

    /// Explicit path to the Godot 4 executable
    #[arg(long, value_name = "PATH")]
    godot: Option<PathBuf>,

    /// Emit probe results as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ToolAvailability {
    available: bool,
    path: Option<PathBuf>,
    version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct BackendChecks {
    weston: ToolAvailability,
    xvfb: ToolAvailability,
    lavapipe_icd: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
struct DoctorGodotReport {
    resolved: Option<PathBuf>,
    version: Option<String>,
    error: Option<String>,
    discovered: Vec<DiscoveredGodot>,
}

#[derive(Debug, Clone, Serialize)]
struct MacosDoctorInfo {
    os_version: Option<String>,
    arch: &'static str,
    gui_session: Option<String>,
    backend: &'static str,
}

fn detect_macos_info() -> Option<MacosDoctorInfo> {
    if !cfg!(target_os = "macos") {
        return None;
    }

    let first_line = |program: &str, arg: &str| {
        let output = Command::new(program).arg(arg).output().ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
    };
    Some(MacosDoctorInfo {
        os_version: first_line("sw_vers", "-productVersion"),
        arch: std::env::consts::ARCH,
        gui_session: first_line("launchctl", "managername"),
        backend: "macos-native",
    })
}

#[derive(Debug, Clone, Serialize)]
struct DoctorReport {
    healthy: bool,
    config_path: Option<PathBuf>,
    config_exists: bool,
    config_error: Option<String>,
    godot: DoctorGodotReport,
    backends: BackendChecks,
    #[serde(skip_serializing_if = "Option::is_none")]
    macos: Option<MacosDoctorInfo>,
    probe: Option<ProbeReport>,
    probe_skipped: bool,
    hints: Vec<String>,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match cli.command {
        Commands::Init(args) => {
            if let Err(err) = run_init(args).await {
                eprintln!("godot-runtime-mcp init: {err}");
                std::process::exit(1);
            }
        }
        Commands::Setup(args) => {
            if let Err(err) = run_setup(args) {
                eprintln!("godot-runtime-mcp setup: {err}");
                std::process::exit(1);
            }
        }
        Commands::Doctor(args) => {
            if let Err(err) = run_doctor(args).await {
                eprintln!("godot-runtime-mcp doctor: {err}");
                std::process::exit(1);
            }
        }
        Commands::Probe(args) => {
            if let Err(err) = run_probe(args).await {
                eprintln!("godot-runtime-mcp probe: {err}");
                std::process::exit(1);
            }
        }
        Commands::Serve => {
            let config = match load_config(None) {
                Ok(cfg) => cfg,
                Err(err) => {
                    eprintln!("godot-runtime-mcp serve: {err}");
                    std::process::exit(1);
                }
            };
            if let Err(err) = godot_runtime_mcp::mcp::run_stdio_server(config).await {
                eprintln!("godot-runtime-mcp serve: {err}");
                std::process::exit(1);
            }
        }
    }
}

async fn run_init(args: InitArgs) -> Result<(), String> {
    let existing_cfg = load_config(args.config.as_deref()).map_err(|e| e.to_string())?;
    let env_godot = std::env::var("GODOT_RUNTIME_MCP_GODOT").ok();
    let godot_exe = resolve_godot_executable(
        args.godot.as_deref(),
        env_godot.as_deref(),
        existing_cfg.as_ref(),
    )
    .map_err(|e| format!("{e}. Pass `--godot /path/to/godot4` or set GODOT_RUNTIME_MCP_GODOT."))?;

    println!("Found Godot executable: {}", godot_exe.display());
    if let Some(ver) = probe_binary_version(&godot_exe, "--version") {
        println!("Godot version: {ver}");
    }

    let backends = check_backend_tools();
    let macos = detect_macos_info();
    print_backend_summary(&backends, macos.as_ref());
    let hints = build_remediation_hints(Some(&godot_exe), &backends, None, macos.as_ref());
    if !hints.is_empty() {
        println!("\nInstall hints:");
        for hint in &hints {
            println!("  - {hint}");
        }
    }

    println!("\nRunning smoke probe...");
    let probe_report = run_smoke_probe(&godot_exe, false).await;
    print_probe_table(&probe_report);

    let mut cfg = existing_cfg.unwrap_or_default();
    cfg.godot.executable = Some(godot_exe);
    if let Some(rec) = &probe_report.recommended {
        cfg.display.preferred_backend = rec.backend;
        cfg.display.preferred_renderer = rec.renderer;
        cfg.display.gpu_index = rec.gpu_index;
    }

    let saved_path = save_config(args.config.as_deref(), &cfg).map_err(|e| e.to_string())?;
    println!("\nSaved config to {}", saved_path.display());

    let self_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("godot-runtime-mcp"));
    println!("\nMCP client snippet:\n{}", render_mcp_snippet(&self_bin));

    if !args.skip_setup {
        if let Some(home) = dirs::home_dir() {
            let detected = detect_agents(&home);
            if detected.is_empty() {
                println!(
                    "\nNo supported coding agent config directories detected under {}. Run `godot-runtime-mcp setup --agents <csv>` later to configure an agent.",
                    home.display()
                );
            } else {
                let names: Vec<&str> = detected.iter().map(|a| a.display_name).collect();
                let should_apply = if args.non_interactive {
                    true
                } else {
                    prompt_yes_no(&format!(
                        "\nConfigure detected coding agents ({})? [Y/n] ",
                        names.join(", ")
                    ))
                };
                if should_apply {
                    for target in detected {
                        let cfg_path = resolve_agent_config_path(target, &home);
                        match apply_agent_setup(target, &cfg_path, &self_bin, false, false) {
                            Ok(report) => print_setup_report(&report),
                            Err(err) => eprintln!(
                                "Warning: skipped {} ({}): {err}",
                                target.display_name,
                                cfg_path.display()
                            ),
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

fn run_setup(args: SetupArgs) -> Result<(), String> {
    let home_dir = dirs::home_dir();

    if args.list {
        println!(
            "{:<16} {:<16} {:<10} {:<22} PATH",
            "ID", "AGENT", "STATUS", "FORMAT"
        );
        for target in known_agents() {
            let detected = home_dir
                .as_deref()
                .map(|h| is_agent_detected(target, h))
                .unwrap_or(false);
            let status = if detected { "detected" } else { "-" };
            let fmt = match target.format {
                godot_runtime_mcp::setup::ConfigFormat::Json => "json",
                godot_runtime_mcp::setup::ConfigFormat::Toml => "toml",
            };
            let display_path = home_dir
                .as_deref()
                .map(|h| resolve_agent_config_path(target, h).display().to_string())
                .unwrap_or_else(|| format!("~/{}", target.config_rel_path));
            println!(
                "{:<16} {:<16} {:<10} {:<22} {}",
                target.id,
                target.display_name,
                status,
                format!("{fmt}:{}", target.root_key),
                display_path
            );
        }
        return Ok(());
    }

    let home = home_dir.ok_or_else(|| "could not determine home directory".to_string())?;
    let binary_path = match &args.binary {
        Some(path) => path.clone(),
        None => std::env::current_exe()
            .map_err(|e| format!("failed to locate current executable: {e}"))?,
    };

    let targets = resolve_setup_targets(&args, &home)?;
    if targets.is_empty() {
        println!(
            "No supported coding agents were auto-detected under {}. Use `--agents <csv>`, `--all`, or `--list`.",
            home.display()
        );
        return Ok(());
    }

    for target in targets {
        let cfg_path = resolve_agent_config_path(target, &home);
        let report = apply_agent_setup(
            target,
            &cfg_path,
            &binary_path,
            args.dry_run,
            args.uninstall,
        )
        .map_err(|e| e.to_string())?;
        print_setup_report(&report);
        if args.dry_run && !report.diff_preview.is_empty() {
            println!("{}", report.diff_preview);
        }
    }

    Ok(())
}

fn resolve_setup_targets(
    args: &SetupArgs,
    home: &Path,
) -> Result<Vec<&'static AgentTarget>, String> {
    if args.all {
        return Ok(known_agents().iter().collect());
    }

    if let Some(csv) = &args.agents {
        let mut selected = Vec::new();
        for raw_id in csv.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let target = find_agent(raw_id).ok_or_else(|| {
                let valid: Vec<&str> = known_agents().iter().map(|a| a.id).collect();
                format!(
                    "unknown agent '{raw_id}'; supported agents: {}",
                    valid.join(", ")
                )
            })?;
            if !selected.iter().any(|t: &&AgentTarget| t.id == target.id) {
                selected.push(target);
            }
        }
        if selected.is_empty() {
            return Err("--agents must specify at least one agent ID".to_string());
        }
        return Ok(selected);
    }

    Ok(detect_agents(home))
}

async fn run_doctor(args: DoctorArgs) -> Result<(), String> {
    let config_path = match args.config.as_deref() {
        Some(p) => Some(p.to_path_buf()),
        None => default_config_path().ok(),
    };
    let config_exists = config_path.as_ref().map(|p| p.exists()).unwrap_or(false);

    let (loaded_cfg, config_error) = match load_config(args.config.as_deref()) {
        Ok(cfg) => (cfg, None),
        Err(err) => (None, Some(err.to_string())),
    };

    let discovered = discover_godot_executables();
    let env_godot = std::env::var("GODOT_RUNTIME_MCP_GODOT").ok();
    let (resolved_godot, godot_version, godot_error) = match resolve_godot_executable(
        args.godot.as_deref(),
        env_godot.as_deref(),
        loaded_cfg.as_ref(),
    ) {
        Ok(path) => {
            let ver = discovered
                .iter()
                .find(|d| d.path == path)
                .and_then(|d| d.version.clone())
                .or_else(|| probe_binary_version(&path, "--version"));
            (Some(path), ver, None)
        }
        Err(err) => (None, None, Some(err.to_string())),
    };

    let backends = check_backend_tools();
    let probe = if args.skip_probe {
        None
    } else if let Some(godot_exe) = &resolved_godot {
        Some(run_smoke_probe(godot_exe, false).await)
    } else {
        None
    };

    let macos = detect_macos_info();
    let hints = build_remediation_hints(
        resolved_godot.as_deref(),
        &backends,
        probe.as_ref(),
        macos.as_ref(),
    );
    let has_any_backend = macos.as_ref().map_or(
        backends.weston.available || backends.xvfb.available,
        |info| info.gui_session.as_deref() == Some("Aqua"),
    );
    let healthy = resolved_godot.is_some()
        && config_error.is_none()
        && (macos.is_none() || has_any_backend)
        && if args.skip_probe {
            has_any_backend
        } else {
            probe
                .as_ref()
                .and_then(|r| r.recommended.as_ref())
                .is_some()
        };

    let report = DoctorReport {
        healthy,
        config_path,
        config_exists,
        config_error,
        godot: DoctorGodotReport {
            resolved: resolved_godot,
            version: godot_version,
            error: godot_error,
            discovered,
        },
        backends,
        macos,
        probe,
        probe_skipped: args.skip_probe,
        hints,
    };

    if args.json {
        let serialized = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize doctor report: {e}"))?;
        println!("{serialized}");
    } else {
        print_doctor_human(&report);
    }

    Ok(())
}

async fn run_probe(args: ProbeArgs) -> Result<(), String> {
    let cfg = load_config(None).ok().flatten();
    let env_godot = std::env::var("GODOT_RUNTIME_MCP_GODOT").ok();
    let godot_exe =
        resolve_godot_executable(args.godot.as_deref(), env_godot.as_deref(), cfg.as_ref())
            .map_err(|e| e.to_string())?;

    let report = run_smoke_probe(&godot_exe, args.all).await;

    if args.json {
        let serialized = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize probe report: {e}"))?;
        println!("{serialized}");
    } else {
        println!("Godot executable: {}", godot_exe.display());
        print_probe_table(&report);
    }

    if report.recommended.is_none() {
        return Err("no backend/renderer candidate passed the smoke probe".to_string());
    }
    Ok(())
}

fn check_backend_tools() -> BackendChecks {
    let weston_path = find_in_path("weston");
    let weston_version = weston_path
        .as_deref()
        .and_then(|p| probe_binary_version(p, "--version"));

    let xvfb_path = find_in_path("Xvfb");
    let lavapipe_icd = find_lavapipe_icd();

    BackendChecks {
        weston: ToolAvailability {
            available: weston_path.is_some(),
            path: weston_path,
            version: weston_version,
        },
        xvfb: ToolAvailability {
            available: xvfb_path.is_some(),
            path: xvfb_path,
            version: None,
        },
        lavapipe_icd,
    }
}

fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn probe_binary_version(path: &Path, flag: &str) -> Option<String> {
    let out = Command::new(path)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToString::to_string)
}

fn build_remediation_hints(
    godot_exe: Option<&Path>,
    backends: &BackendChecks,
    probe: Option<&ProbeReport>,
    macos: Option<&MacosDoctorInfo>,
) -> Vec<String> {
    let mut hints = Vec::new();
    if let Some(macos) = macos {
        if macos.gui_session.as_deref() != Some("Aqua") {
            hints.push("Run godot-runtime-mcp from an Aqua GUI login session.".into());
        }
        if !godot_exe.is_some_and(|path| {
            path.ends_with("Contents/MacOS/Godot")
                && path
                    .ancestors()
                    .nth(3)
                    .and_then(Path::extension)
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        }) {
            hints.push("Install the official Godot.app 4.8-stable in /Applications or pass its path with --godot.".into());
        }
    } else if godot_exe.is_none() {
        hints.push(
            "Install Godot 4 or pass `--godot /path/to/godot4` (or set GODOT_RUNTIME_MCP_GODOT)."
                .to_string(),
        );
    }

    if cfg!(target_os = "linux")
        && (!backends.weston.available
            || !backends.xvfb.available
            || backends.lavapipe_icd.is_none())
    {
        let mut missing = Vec::new();
        if !backends.weston.available {
            missing.push("weston");
        }
        if !backends.xvfb.available {
            missing.push("Xvfb");
        }
        if backends.lavapipe_icd.is_none() {
            missing.push("lavapipe");
        }
        hints.push(format!(
            "Missing Linux display/software-rendering dependencies ({}):\n    Fedora/RHEL: sudo dnf install weston xorg-x11-server-Xvfb mesa-vulkan-drivers\n    Debian/Ubuntu: sudo apt install weston xvfb mesa-vulkan-drivers\n    Arch: sudo pacman -S weston xorg-server-xvfb vulkan-icd-loader vulkan-swrast",
            missing.join(", ")
        ));
    }

    if let Some(rep) = probe {
        if rep.recommended.is_none() {
            hints.push(
                "All smoke probe candidates failed. Run `godot-runtime-mcp probe --all` to inspect per-backend errors."
                    .to_string(),
            );
        }
    }

    hints
}

fn print_backend_summary(backends: &BackendChecks, macos: Option<&MacosDoctorInfo>) {
    if let Some(info) = macos {
        println!(
            "macOS {} ({})",
            info.os_version.as_deref().unwrap_or("unknown"),
            info.arch
        );
        println!(
            "GUI session: {}",
            info.gui_session.as_deref().unwrap_or("unknown")
        );
        println!("Display backend: {}", info.backend);
        return;
    }

    match (&backends.weston.path, &backends.weston.version) {
        (Some(p), Some(v)) => println!("weston: {} ({v})", p.display()),
        (Some(p), None) => println!("weston: {}", p.display()),
        (None, _) => println!("weston: not found"),
    }
    match &backends.xvfb.path {
        Some(p) => println!("Xvfb: {}", p.display()),
        None => println!("Xvfb: not found"),
    }
    match &backends.lavapipe_icd {
        Some(p) => println!("Lavapipe ICD: {}", p.display()),
        None => println!("Lavapipe ICD: not found"),
    }
}

fn print_probe_table(report: &ProbeReport) {
    println!(
        "{:<16} {:<16} {:<6} {:<6} {:<9} DETAIL",
        "BACKEND", "RENDERER", "GPU", "STATUS", "TIME(ms)"
    );
    for r in &report.results {
        let gpu = r
            .gpu_index
            .map(|i| i.to_string())
            .unwrap_or_else(|| "auto".to_string());
        let status = if r.success { "PASS" } else { "FAIL" };
        let detail = if r.success {
            r.gpu_device.as_deref().unwrap_or("ok").to_string()
        } else {
            r.error
                .as_deref()
                .and_then(|e| e.lines().next())
                .unwrap_or("failed")
                .to_string()
        };
        println!(
            "{:<16} {:<16} {:<6} {:<6} {:<9} {}",
            r.backend.as_str(),
            r.renderer.as_str(),
            gpu,
            status,
            r.elapsed_ms,
            detail
        );
    }

    if let Some(rec) = &report.recommended {
        let gpu = rec
            .gpu_index
            .map(|i| format!(", gpu_index={i}"))
            .unwrap_or_default();
        println!(
            "\nRecommended: backend={}, renderer={}{} ({}ms)",
            rec.backend, rec.renderer, gpu, rec.elapsed_ms
        );
    } else {
        println!("\nRecommended: none (all probed candidates failed)");
    }
}

fn print_doctor_human(report: &DoctorReport) {
    println!(
        "Status: {}",
        if report.healthy {
            "HEALTHY"
        } else {
            "ISSUES FOUND"
        }
    );
    match &report.config_path {
        Some(p) => println!(
            "Config: {} ({})",
            p.display(),
            if report.config_exists {
                "present"
            } else {
                "not created"
            }
        ),
        None => println!("Config: unavailable"),
    }
    if let Some(err) = &report.config_error {
        println!("Config error: {err}");
    }

    match &report.godot.resolved {
        Some(p) => println!(
            "Godot: {} ({})",
            p.display(),
            report.godot.version.as_deref().unwrap_or("unknown version")
        ),
        None => println!(
            "Godot: not found ({})",
            report.godot.error.as_deref().unwrap_or("missing")
        ),
    }

    print_backend_summary(&report.backends, report.macos.as_ref());

    if report.probe_skipped {
        println!("Smoke probe: skipped (--skip-probe)");
    } else if let Some(probe) = &report.probe {
        println!("\nSmoke probe:");
        print_probe_table(probe);
    }

    if !report.hints.is_empty() {
        println!("\nRemediation hints:");
        for hint in &report.hints {
            println!("  - {hint}");
        }
    }
}

fn print_setup_report(report: &godot_runtime_mcp::setup::SetupActionReport) {
    let status = match report.status {
        SetupActionStatus::Created => "created",
        SetupActionStatus::Updated => "updated",
        SetupActionStatus::Unchanged => "unchanged",
        SetupActionStatus::Removed => "removed",
        SetupActionStatus::NotPresent => "not present",
    };
    let mode = if report.dry_run { " (dry-run)" } else { "" };
    let bak = report
        .backup_path
        .as_ref()
        .map(|p| format!(" [backup: {}]", p.display()))
        .unwrap_or_default();
    println!(
        "{:<12} {:<10} {}{}{}",
        report.agent_id,
        status,
        report.config_path.display(),
        mode,
        bak
    );
}

fn prompt_yes_no(prompt: &str) -> bool {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut input = String::new();
    if io::stdin().read_line(&mut input).is_err() {
        return false;
    }
    let trimmed = input.trim().to_ascii_lowercase();
    trimmed.is_empty() || trimmed == "y" || trimmed == "yes"
}
