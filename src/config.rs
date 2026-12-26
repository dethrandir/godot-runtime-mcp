use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::{McpError, Result};

const MAX_RESOLUTION_DIM: u32 = 16_384;
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    #[default]
    Auto,
    LinuxWestonGl,
    LinuxXvfb,
    MacosNative,
    Win32Desktop,
}

impl BackendKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BackendKind::Auto => "auto",
            BackendKind::LinuxWestonGl => "linux-weston-gl",
            BackendKind::LinuxXvfb => "linux-xvfb",
            BackendKind::MacosNative => "macos-native",
            BackendKind::Win32Desktop => "win32-desktop",
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RendererMode {
    #[default]
    Auto,
    Vulkan,
    Opengl3,
    Metal,
    SoftwareVulkan,
    SoftwareGl,
}

impl RendererMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RendererMode::Auto => "auto",
            RendererMode::Vulkan => "vulkan",
            RendererMode::Opengl3 => "opengl3",
            RendererMode::Metal => "metal",
            RendererMode::SoftwareVulkan => "software_vulkan",
            RendererMode::SoftwareGl => "software_gl",
        }
    }
}

impl fmt::Display for RendererMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Default for Resolution {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
        }
    }
}

impl Resolution {
    pub fn parse(s: &str) -> Result<Self> {
        let trimmed = s.trim();
        let (w_str, h_str) = trimmed
            .split_once(['x', 'X'])
            .ok_or_else(|| McpError::Config(format!("invalid resolution {s:?}: expected WxH")))?;

        let width: u32 = w_str
            .parse()
            .map_err(|_| McpError::Config(format!("invalid resolution width in {s:?}")))?;
        let height: u32 = h_str
            .parse()
            .map_err(|_| McpError::Config(format!("invalid resolution height in {s:?}")))?;

        if width == 0 || height == 0 || width > MAX_RESOLUTION_DIM || height > MAX_RESOLUTION_DIM {
            return Err(McpError::Config(format!(
                "invalid resolution {s:?}: dimensions must be between 1 and {MAX_RESOLUTION_DIM}"
            )));
        }

        Ok(Self { width, height })
    }
}

impl fmt::Display for Resolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

impl Serialize for Resolution {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Resolution {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Resolution::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub godot: GodotConfig,
    #[serde(default)]
    pub display: DisplayConfig,
    #[serde(default)]
    pub session: SessionConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GodotConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayConfig {
    #[serde(default)]
    pub preferred_backend: BackendKind,
    #[serde(default)]
    pub preferred_renderer: RendererMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_index: Option<u32>,
    #[serde(default)]
    pub default_resolution: Resolution,
    #[serde(default = "default_max_fps")]
    pub max_fps: u32,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            preferred_backend: BackendKind::Auto,
            preferred_renderer: RendererMode::Auto,
            gpu_index: None,
            default_resolution: Resolution::default(),
            max_fps: default_max_fps(),
        }
    }
}

fn default_max_fps() -> u32 {
    60
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfig {
    #[serde(default = "default_isolated_user_dir")]
    pub isolated_user_dir: bool,
    #[serde(default = "default_launch_timeout_ms")]
    pub launch_timeout_ms: u64,
    #[serde(default = "default_command_timeout_ms")]
    pub command_timeout_ms: u64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            isolated_user_dir: default_isolated_user_dir(),
            launch_timeout_ms: default_launch_timeout_ms(),
            command_timeout_ms: default_command_timeout_ms(),
        }
    }
}

fn default_isolated_user_dir() -> bool {
    true
}

fn default_launch_timeout_ms() -> u64 {
    30_000
}

fn default_command_timeout_ms() -> u64 {
    10_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredGodot {
    pub path: PathBuf,
    pub version: Option<String>,
    pub source: String,
}

pub fn default_config_path() -> Result<PathBuf> {
    let base = dirs::config_dir().ok_or_else(|| {
        McpError::Config("could not determine user configuration directory".into())
    })?;
    Ok(base.join("godot-runtime-mcp").join("config.toml"))
}

pub fn load_config(path: Option<&Path>) -> Result<Option<AppConfig>> {
    let target = match path {
        Some(p) => p.to_path_buf(),
        None => default_config_path()?,
    };

    if !target.exists() {
        return Ok(None);
    }

    let raw = std::fs::read_to_string(&target)?;
    let cfg: AppConfig = toml::from_str(&raw).map_err(|e| {
        McpError::Config(format!(
            "failed to parse config at {}: {e}",
            target.display()
        ))
    })?;
    Ok(Some(cfg))
}

pub fn save_config(path: Option<&Path>, cfg: &AppConfig) -> Result<PathBuf> {
    let target = match path {
        Some(p) => p.to_path_buf(),
        None => default_config_path()?,
    };

    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let serialized = toml::to_string_pretty(cfg)
        .map_err(|e| McpError::Config(format!("failed to serialize config: {e}")))?;
    std::fs::write(&target, serialized)?;
    Ok(target)
}

const MACOS_APP_EXECUTABLE: &str = "Contents/MacOS/Godot";

fn normalize_godot_override(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        && path.is_dir()
    {
        let executable = path.join(MACOS_APP_EXECUTABLE);
        if executable.is_file() {
            return executable;
        }
    }
    path.to_owned()
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn discover_macos_app_bundles_in(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut apps: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !name.starts_with("godot") || !name.ends_with(".app") {
                    return None;
                }
                let executable = entry.path().join(MACOS_APP_EXECUTABLE);
                is_candidate_executable(&executable).then_some(executable)
            })
            .collect();
        apps.sort();
        candidates.extend(apps);
    }
    candidates
}

pub fn discover_godot_executables() -> Vec<DiscoveredGodot> {
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();

    for env_key in ["GODOT_RUNTIME_MCP_GODOT", "GODOT"] {
        if let Some(val) = std::env::var_os(env_key) {
            let s = val.to_string_lossy();
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                let p = normalize_godot_override(Path::new(trimmed));
                let resolved = if p.components().count() == 1 && !p.is_file() {
                    find_in_path(trimmed).unwrap_or(p)
                } else {
                    p
                };
                candidates.push((resolved, format!("env:{env_key}")));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join("Applications"));
        }
        candidates.extend(
            discover_macos_app_bundles_in(&roots)
                .into_iter()
                .map(|path| (path, "macos-app".into())),
        );
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        let bin_names = if cfg!(windows) {
            vec![
                "godot.exe",
                "godot4.exe",
                "godot-mono.exe",
                "godot",
                "godot4",
                "godot-mono",
            ]
        } else {
            vec!["godot", "godot4", "godot-mono"]
        };

        for dir in std::env::split_paths(&path_var) {
            for name in &bin_names {
                candidates.push((dir.join(name), "PATH".to_string()));
            }
        }
    }

    for steam_dir in steam_godot_dirs() {
        let preferred = steam_dir.join("godot.x11.opt.tools.64");
        candidates.push((preferred, "steam".to_string()));

        if let Ok(entries) = std::fs::read_dir(&steam_dir) {
            let mut matched: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.to_ascii_lowercase().starts_with("godot"))
                        .unwrap_or(false)
                })
                .collect();
            matched.sort();
            for p in matched {
                candidates.push((p, "steam".to_string()));
            }
        }
    }

    for flatpak_bin in flatpak_godot_paths() {
        candidates.push((flatpak_bin, "flatpak".to_string()));
    }

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut discovered = Vec::new();

    for (path, source) in candidates {
        if !is_candidate_executable(&path) {
            continue;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical) {
            continue;
        }
        let version = probe_godot_version(&path, VERSION_PROBE_TIMEOUT);
        discovered.push(DiscoveredGodot {
            path,
            version,
            source,
        });
    }

    discovered
}

pub fn resolve_godot_executable(
    override_path: Option<&Path>,
    env_override: Option<&str>,
    config: Option<&AppConfig>,
) -> Result<PathBuf> {
    if let Some(path) = override_path {
        let path = normalize_godot_override(path);
        if path.is_file() {
            return Ok(path);
        }
        if path.components().count() == 1 {
            if let Some(name) = path.to_str() {
                if let Some(found) = find_in_path(name) {
                    return Ok(found);
                }
            }
        }
        return Err(McpError::GodotNotFound(format!(
            "explicit Godot executable override not found: {}",
            path.display()
        )));
    }

    if let Some(env_val) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        let env_path = normalize_godot_override(Path::new(env_val));
        if env_path.is_file() {
            return Ok(env_path);
        }
        if env_path.components().count() == 1 {
            if let Some(found) = find_in_path(env_val) {
                return Ok(found);
            }
        }
        return Err(McpError::GodotNotFound(format!(
            "Godot executable from environment override not found: {env_val}"
        )));
    }

    if let Some(cfg) = config {
        if let Some(exe) = &cfg.godot.executable {
            let exe = normalize_godot_override(exe);
            if exe.is_file() {
                return Ok(exe);
            }
            return Err(McpError::GodotNotFound(format!(
                "configured Godot executable not found: {}",
                exe.display()
            )));
        }
    }

    discover_godot_executables()
        .into_iter()
        .next()
        .map(|d| d.path)
        .ok_or_else(|| {
            McpError::GodotNotFound(
                if cfg!(target_os = "macos") {
                    "no Godot 4 executable found; install the official 4.8-stable Godot.app in /Applications or pass --godot"
                } else {
                    "no Godot 4 executable found in overrides, config, PATH, Steam, or Flatpak"
                }.into(),
            )
        })
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_candidate_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn steam_godot_dirs() -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut bases = Vec::new();
    if let Some(local_data) = dirs::data_local_dir() {
        bases.push(local_data);
    }
    if let Some(home) = dirs::home_dir() {
        let fallback_local = home.join(".local").join("share");
        if !bases.contains(&fallback_local) {
            bases.push(fallback_local);
        }
    }
    for base in bases {
        let candidate = base
            .join("Steam")
            .join("steamapps")
            .join("common")
            .join("Godot Engine");
        if candidate.is_dir() {
            dirs_out.push(candidate);
        }
    }
    dirs_out
}

fn flatpak_godot_paths() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from(
        "/var/lib/flatpak/exports/bin/org.godotengine.Godot",
    )];
    if let Some(local_data) = dirs::data_local_dir() {
        paths.push(
            local_data
                .join("flatpak")
                .join("exports")
                .join("bin")
                .join("org.godotengine.Godot"),
        );
    }
    if let Some(home) = dirs::home_dir() {
        let fallback = home
            .join(".local")
            .join("share")
            .join("flatpak")
            .join("exports")
            .join("bin")
            .join("org.godotengine.Godot");
        if !paths.contains(&fallback) {
            paths.push(fallback);
        }
    }
    paths
}

fn is_candidate_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }

    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_lower = ext.to_ascii_lowercase();
        if matches!(
            ext_lower.as_str(),
            "md" | "txt"
                | "png"
                | "svg"
                | "pck"
                | "json"
                | "toml"
                | "pdf"
                | "html"
                | "xml"
                | "lock"
                | "log"
        ) {
            return false;
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }

    true
}

fn probe_godot_version(path: &Path, timeout: Duration) -> Option<String> {
    let mut child = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };

    if !status.success() {
        return None;
    }

    let mut stdout = child.stdout.take()?;
    let mut buf = Vec::new();
    stdout.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn test_macos_app_bundle_discovery_and_override() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let make_app = |name: &str| {
            let app = temp.path().join(name);
            let exe = app.join(MACOS_APP_EXECUTABLE);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, b"#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
            (app, exe)
        };
        let (app, executable) = make_app("Godot.app");
        let (_, versioned) = make_app("Godot_4.8.app");
        let (_, mono) = make_app("Godot_mono.app");
        make_app("Other.app");

        assert_eq!(normalize_godot_override(&app), executable);
        assert_eq!(normalize_godot_override(&executable), executable);
        let missing = temp.path().join("Missing.app");
        assert_eq!(normalize_godot_override(&missing), missing);
        assert_eq!(
            discover_macos_app_bundles_in(&[temp.path().to_owned()]),
            vec![executable.clone(), versioned, mono]
        );
        assert_eq!(
            resolve_godot_executable(Some(&app), None, None).unwrap(),
            executable
        );
        assert_eq!(
            resolve_godot_executable(None, app.to_str(), None).unwrap(),
            executable
        );
        let mut config = AppConfig::default();
        config.godot.executable = Some(app);
        assert_eq!(
            resolve_godot_executable(None, None, Some(&config)).unwrap(),
            executable
        );
    }

    #[test]
    fn test_resolution_parse_valid() {
        assert_eq!(
            Resolution::parse("1280x720").unwrap(),
            Resolution {
                width: 1280,
                height: 720,
            }
        );
        assert_eq!(
            Resolution::parse("1920X1080").unwrap(),
            Resolution {
                width: 1920,
                height: 1080,
            }
        );
    }

    #[test]
    fn test_resolution_parse_invalid() {
        for raw in ["0x720", "1280x0", "abc", "1280", "20000x20000"] {
            let err = Resolution::parse(raw).unwrap_err();
            assert!(
                matches!(err, McpError::Config(_)),
                "expected McpError::Config for {raw:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn test_config_toml_roundtrip() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("nested").join("config.toml");

        let cfg = AppConfig {
            godot: GodotConfig {
                executable: Some(PathBuf::from("/opt/godot/godot4")),
            },
            display: DisplayConfig {
                preferred_backend: BackendKind::LinuxWestonGl,
                preferred_renderer: RendererMode::Vulkan,
                gpu_index: Some(1),
                default_resolution: Resolution {
                    width: 1600,
                    height: 900,
                },
                max_fps: 120,
            },
            session: SessionConfig {
                isolated_user_dir: false,
                launch_timeout_ms: 45_000,
                command_timeout_ms: 15_000,
            },
        };

        let saved_path = save_config(Some(&cfg_path), &cfg).unwrap();
        assert_eq!(saved_path, cfg_path);

        let loaded = load_config(Some(&cfg_path))
            .unwrap()
            .expect("config should exist");
        assert_eq!(loaded.godot.executable, cfg.godot.executable);
        assert_eq!(
            loaded.display.preferred_backend,
            cfg.display.preferred_backend
        );
        assert_eq!(
            loaded.display.preferred_renderer,
            cfg.display.preferred_renderer
        );
        assert_eq!(loaded.display.gpu_index, cfg.display.gpu_index);
        assert_eq!(
            loaded.display.default_resolution,
            cfg.display.default_resolution
        );
        assert_eq!(loaded.display.max_fps, cfg.display.max_fps);
        assert_eq!(
            loaded.session.isolated_user_dir,
            cfg.session.isolated_user_dir
        );
        assert_eq!(
            loaded.session.launch_timeout_ms,
            cfg.session.launch_timeout_ms
        );
        assert_eq!(
            loaded.session.command_timeout_ms,
            cfg.session.command_timeout_ms
        );
    }

    #[test]
    fn test_load_missing_config_returns_none() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("does_not_exist.toml");
        let loaded = load_config(Some(&missing)).unwrap();
        assert!(loaded.is_none());
    }

    #[test]
    fn test_resolve_godot_executable_precedence() {
        let dir = TempDir::new().unwrap();
        let override_exe = dir.path().join("godot-override");
        let env_exe = dir.path().join("godot-env");
        let cfg_exe = dir.path().join("godot-cfg");
        std::fs::write(&override_exe, b"#!/bin/sh\n").unwrap();
        std::fs::write(&env_exe, b"#!/bin/sh\n").unwrap();
        std::fs::write(&cfg_exe, b"#!/bin/sh\n").unwrap();

        let cfg = AppConfig {
            godot: GodotConfig {
                executable: Some(cfg_exe.clone()),
            },
            ..AppConfig::default()
        };
        let env_str = env_exe.to_str().unwrap();

        // Override path beats env var and config.
        let resolved =
            resolve_godot_executable(Some(&override_exe), Some(env_str), Some(&cfg)).unwrap();
        assert_eq!(resolved, override_exe);

        // Env var beats config.
        let resolved = resolve_godot_executable(None, Some(env_str), Some(&cfg)).unwrap();
        assert_eq!(resolved, env_exe);

        // Config beats discovery.
        let resolved = resolve_godot_executable(None, None, Some(&cfg)).unwrap();
        assert_eq!(resolved, cfg_exe);

        // Non-existent explicit override returns Err(McpError::GodotNotFound(_)) without fallback.
        let missing = dir.path().join("missing-godot");
        let err = resolve_godot_executable(Some(&missing), Some(env_str), Some(&cfg)).unwrap_err();
        assert!(
            matches!(err, McpError::GodotNotFound(_)),
            "expected GodotNotFound, got {err:?}"
        );
    }
}
