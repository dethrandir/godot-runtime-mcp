pub mod linux_weston;
pub mod linux_xvfb;
#[cfg(target_os = "macos")]
pub mod macos_native;
pub mod windows_desktop;

use std::path::{Path, PathBuf};
use std::process::Stdio;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
#[cfg(any(target_os = "linux", all(test, unix)))]
use tokio::io::AsyncReadExt;

use crate::config::{BackendKind, RendererMode};
use crate::error::{McpError, Result};
use crate::session::process::ManagedChild;

pub const HOST_DISPLAY_ENV_VARS: [&str; 3] = ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"];
#[cfg(target_os = "linux")]
const MAX_STDERR_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone)]
pub struct DisplaySpec {
    pub width: u32,
    pub height: u32,
    pub renderer: RendererMode,
    pub gpu_index: Option<u32>,
    pub session_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct DisplayLaunchContext {
    pub env_vars: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub godot_args: Vec<String>,
    pub backend_name: String,
    pub effective_renderer: String,
}

#[derive(Debug, Clone)]
pub struct GodotCommandSpec {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env_vars: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub cwd: Option<PathBuf>,
}

#[async_trait]
pub trait DisplayBackend: Send + Sync {
    async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext>;
    async fn spawn_godot(
        &self,
        cmd: &GodotCommandSpec,
        ctx: &DisplayLaunchContext,
    ) -> Result<ManagedChild>;
    fn is_alive(&mut self) -> bool;
    fn stderr_tail(&self) -> String;
    async fn stop(&mut self) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendAttempt {
    pub backend: BackendKind,
    pub renderer: RendererMode,
}

const LINUX_FALLBACK_TIERS: [BackendAttempt; 4] = [
    BackendAttempt {
        backend: BackendKind::LinuxWestonGl,
        renderer: RendererMode::Vulkan,
    },
    BackendAttempt {
        backend: BackendKind::LinuxWestonGl,
        renderer: RendererMode::Opengl3,
    },
    BackendAttempt {
        backend: BackendKind::LinuxXvfb,
        renderer: RendererMode::SoftwareGl,
    },
    BackendAttempt {
        backend: BackendKind::LinuxXvfb,
        renderer: RendererMode::SoftwareVulkan,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetPlatform {
    Linux,
    Macos,
    Windows,
    Other,
}

pub fn current_platform() -> TargetPlatform {
    if cfg!(target_os = "linux") {
        TargetPlatform::Linux
    } else if cfg!(target_os = "macos") {
        TargetPlatform::Macos
    } else if cfg!(windows) {
        TargetPlatform::Windows
    } else {
        TargetPlatform::Other
    }
}

pub fn plan_backend_attempts(
    preferred_backend: BackendKind,
    requested_renderer: RendererMode,
) -> Result<Vec<BackendAttempt>> {
    plan_backend_attempts_with_preferred(preferred_backend, RendererMode::Auto, requested_renderer)
}

pub fn plan_backend_attempts_with_preferred(
    preferred_backend: BackendKind,
    preferred_renderer: RendererMode,
    requested_renderer: RendererMode,
) -> Result<Vec<BackendAttempt>> {
    plan_attempts_for_platform(
        current_platform(),
        preferred_backend,
        preferred_renderer,
        requested_renderer,
    )
}

pub fn plan_attempts_for_platform(
    platform: TargetPlatform,
    preferred_backend: BackendKind,
    preferred_renderer: RendererMode,
    requested_renderer: RendererMode,
) -> Result<Vec<BackendAttempt>> {
    use BackendKind::{LinuxWestonGl, LinuxXvfb, MacosNative, Win32Desktop};
    use RendererMode::{Auto, Metal, Opengl3, SoftwareGl, SoftwareVulkan, Vulkan};

    let automatic = requested_renderer == Auto;
    let renderer = if automatic {
        preferred_renderer
    } else {
        requested_renderer
    };

    match platform {
        TargetPlatform::Macos => {
            if !matches!(preferred_backend, BackendKind::Auto | MacosNative) {
                return Err(McpError::Config(format!(
                    "display backend '{preferred_backend}' is not supported on macOS; use 'auto' or 'macos-native'"
                )));
            }
            let attempt = |renderer| BackendAttempt {
                backend: MacosNative,
                renderer,
            };
            if automatic {
                return Ok(if renderer == Opengl3 {
                    vec![attempt(Opengl3), attempt(Metal)]
                } else {
                    vec![attempt(Metal), attempt(Opengl3)]
                });
            }
            if matches!(renderer, Metal | Opengl3) {
                return Ok(vec![attempt(renderer)]);
            }
            Err(McpError::Config(format!(
                "renderer '{renderer}' is not supported on macOS; use 'auto', 'metal', or 'opengl3'"
            )))
        }
        TargetPlatform::Linux => {
            if preferred_backend == MacosNative {
                return Err(McpError::Config("macos-native requires macOS".into()));
            }
            if renderer == Metal {
                return Err(McpError::Config("the metal renderer requires macOS".into()));
            }
            if preferred_backend == Win32Desktop {
                return Ok(vec![BackendAttempt {
                    backend: Win32Desktop,
                    renderer,
                }]);
            }
            let backend = if preferred_backend == LinuxXvfb
                || matches!(renderer, SoftwareGl | SoftwareVulkan)
            {
                LinuxXvfb
            } else {
                LinuxWestonGl
            };
            let renderer = match (backend, renderer) {
                (LinuxXvfb, Auto) => SoftwareGl,
                (_, Auto) => Vulkan,
                (_, renderer) => renderer,
            };
            let first = BackendAttempt { backend, renderer };
            let mut attempts = vec![first];
            if automatic {
                attempts.extend(
                    LINUX_FALLBACK_TIERS
                        .into_iter()
                        .filter(|tier| *tier != first),
                );
            }
            Ok(attempts)
        }
        TargetPlatform::Windows => {
            let backend = match preferred_backend {
                BackendKind::Auto => Win32Desktop,
                other => other,
            };
            Ok(vec![BackendAttempt { backend, renderer }])
        }
        TargetPlatform::Other => Err(McpError::Config(
            "no supported display backend for this platform".into(),
        )),
    }
}

pub fn create_backend(kind: BackendKind) -> Result<Box<dyn DisplayBackend>> {
    match kind {
        BackendKind::Auto => Err(McpError::DisplayBackend(
            "BackendKind::Auto must be resolved via plan_backend_attempts before calling create_backend"
                .into(),
        )),
        BackendKind::LinuxWestonGl => {
            #[cfg(target_os = "linux")]
            {
                Ok(Box::new(linux_weston::LinuxWestonGlBackend::new()))
            }
            #[cfg(not(target_os = "linux"))]
            {
                Err(McpError::UnsupportedInV1(
                    "linux-weston-gl display backend is only supported on Linux".into(),
                ))
            }
        }
        BackendKind::LinuxXvfb => {
            #[cfg(target_os = "linux")]
            {
                Ok(Box::new(linux_xvfb::LinuxXvfbBackend::new()))
            }
            #[cfg(not(target_os = "linux"))]
            {
                Err(McpError::UnsupportedInV1(
                    "linux-xvfb display backend is only supported on Linux".into(),
                ))
            }
        }
        BackendKind::MacosNative => {
            #[cfg(target_os = "macos")]
            {
                Ok(Box::new(macos_native::MacosNativeBackend::new()))
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err(McpError::UnsupportedInV1(
                    "macos-native display backend is only supported on macOS".into(),
                ))
            }
        }
        BackendKind::Win32Desktop => {
            #[cfg(windows)]
            {
                Ok(Box::new(windows_desktop::Win32DesktopBackend::new()))
            }
            #[cfg(not(windows))]
            {
                Err(McpError::UnsupportedInV1(
                    "win32-desktop display backend is only supported on Windows".into(),
                ))
            }
        }
    }
}

pub fn find_lavapipe_icd() -> Option<PathBuf> {
    let dirs = [
        Path::new("/usr/share/vulkan/icd.d"),
        Path::new("/etc/vulkan/icd.d"),
    ];
    find_lavapipe_icd_in(&dirs)
}

pub(crate) fn find_lavapipe_icd_in(dirs: &[&Path]) -> Option<PathBuf> {
    let arch_filename = format!("lvp_icd.{}.json", std::env::consts::ARCH);
    for dir in dirs {
        let exact = dir.join(&arch_filename);
        if exact.is_file() {
            return Some(exact);
        }
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut matches: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("lvp_icd") && n.ends_with(".json"))
                        .unwrap_or(false)
            })
            .collect();
        matches.sort();
        if let Some(first) = matches.into_iter().next() {
            return Some(first);
        }
    }
    None
}

pub(crate) fn host_display_env_remove() -> Vec<String> {
    HOST_DISPLAY_ENV_VARS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

pub fn parse_inject_marker(contents: &str) -> Option<u32> {
    let line = contents
        .strip_suffix("\r\n")
        .or_else(|| contents.strip_suffix('\n'))?;
    let digits = line.strip_prefix("pid=")?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&pid| pid > 0)
}

pub fn spawn_godot_with_context(
    cmd: &GodotCommandSpec,
    ctx: &DisplayLaunchContext,
) -> Result<ManagedChild> {
    let mut command = tokio::process::Command::new(&cmd.executable);
    if let Some(cwd) = &cmd.cwd {
        command.current_dir(cwd);
    }

    command.args(&ctx.godot_args);
    command.args(&cmd.args);

    for var in &ctx.env_remove {
        command.env_remove(var);
    }
    for var in &cmd.env_remove {
        command.env_remove(var);
    }
    for (key, val) in &ctx.env_vars {
        command.env(key, val);
    }
    for (key, val) in &cmd.env_vars {
        command.env(key, val);
    }

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    ManagedChild::spawn_isolated(command)
}

#[cfg(target_os = "linux")]
#[derive(Debug, Default, Clone)]
pub(crate) struct StderrBuffer {
    inner: Arc<Mutex<Vec<u8>>>,
}

#[cfg(target_os = "linux")]
impl StderrBuffer {
    pub(crate) fn push_bytes(&self, chunk: &[u8]) {
        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        buf.extend_from_slice(chunk);
        if buf.len() > MAX_STDERR_BYTES {
            let excess = buf.len() - MAX_STDERR_BYTES;
            buf.drain(..excess);
        }
    }

    pub(crate) fn tail_string(&self) -> String {
        let buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&buf).into_owned()
    }

    pub(crate) fn clear(&self) {
        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        buf.clear();
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn spawn_stderr_reader(
    mut stderr: tokio::process::ChildStderr,
    buffer: StderrBuffer,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buffer.push_bytes(&chunk[..n]),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_parse_inject_marker() {
        assert_eq!(parse_inject_marker("pid=4242\n"), Some(4242));
        assert_eq!(parse_inject_marker("pid=1\r\n"), Some(1));
        for invalid in [
            "",
            "pid=abc",
            "pid=0\n",
            "pid=+1\n",
            "pid=1",
            "pid=12\npid=13\n",
            "other=1",
        ] {
            assert_eq!(parse_inject_marker(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn test_macos_renderer_planning() {
        use BackendKind::{Auto, MacosNative};
        use RendererMode::{Metal, Opengl3, SoftwareGl, SoftwareVulkan, Vulkan};

        let plan = |backend, preferred, requested| {
            plan_attempts_for_platform(TargetPlatform::Macos, backend, preferred, requested)
        };
        let attempts = |renderers: &[RendererMode]| {
            renderers
                .iter()
                .map(|&renderer| BackendAttempt {
                    backend: MacosNative,
                    renderer,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            plan(Auto, RendererMode::Auto, RendererMode::Auto).unwrap(),
            attempts(&[Metal, Opengl3])
        );
        assert_eq!(
            plan(MacosNative, Opengl3, RendererMode::Auto).unwrap(),
            attempts(&[Opengl3, Metal])
        );
        for renderer in [Metal, Opengl3] {
            assert_eq!(
                plan(Auto, Opengl3, renderer).unwrap(),
                attempts(&[renderer])
            );
        }
        for renderer in [Vulkan, SoftwareVulkan, SoftwareGl] {
            assert!(
                matches!(plan(Auto, Metal, renderer), Err(McpError::Config(msg))
                if msg.contains("macOS") && msg.contains("'auto', 'metal', or 'opengl3'"))
            );
        }
        assert!(matches!(
            plan(BackendKind::LinuxWestonGl, Metal, Metal),
            Err(McpError::Config(msg)) if msg.contains("macos-native")
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_auto_cascades_in_priority_order() {
        let attempts = plan_backend_attempts(BackendKind::Auto, RendererMode::Auto).unwrap();
        assert_eq!(
            attempts,
            vec![
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Vulkan,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Opengl3,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareGl,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareVulkan,
                },
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_explicit_vulkan_does_not_downgrade() {
        let attempts =
            plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::Vulkan).unwrap();
        assert_eq!(
            attempts,
            vec![BackendAttempt {
                backend: BackendKind::LinuxWestonGl,
                renderer: RendererMode::Vulkan,
            }]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_with_preferred_init_weston_vulkan_still_cascades() {
        let attempts = plan_backend_attempts_with_preferred(
            BackendKind::LinuxWestonGl,
            RendererMode::Vulkan,
            RendererMode::Auto,
        )
        .unwrap();
        assert_eq!(
            attempts,
            vec![
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Vulkan,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Opengl3,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareGl,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareVulkan,
                },
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_with_preferred_init_xvfb_software_gl_tries_preferred_first_with_fallbacks() {
        let attempts = plan_backend_attempts_with_preferred(
            BackendKind::LinuxXvfb,
            RendererMode::SoftwareGl,
            RendererMode::Auto,
        )
        .unwrap();
        assert_eq!(
            attempts,
            vec![
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareGl,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Vulkan,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Opengl3,
                },
                BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareVulkan,
                },
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_with_preferred_explicit_vulkan_does_not_downgrade() {
        let attempts = plan_backend_attempts_with_preferred(
            BackendKind::LinuxWestonGl,
            RendererMode::Opengl3,
            RendererMode::Vulkan,
        )
        .unwrap();
        assert_eq!(
            attempts,
            vec![BackendAttempt {
                backend: BackendKind::LinuxWestonGl,
                renderer: RendererMode::Vulkan,
            }]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_plan_software_renderer_switches_to_xvfb() {
        assert_eq!(
            plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::SoftwareVulkan)
                .unwrap(),
            vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareVulkan,
            }]
        );
        assert_eq!(
            plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::SoftwareGl).unwrap(),
            vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareGl,
            }]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_env_remove_always_strips_host_display_vars() {
        let weston_ctx = linux_weston::build_launch_context(
            Path::new("/tmp/xdg-runtime"),
            "godot-mcp-test",
            RendererMode::Vulkan,
            None,
        )
        .unwrap();
        let xvfb_ctx =
            linux_xvfb::build_launch_context(":99", RendererMode::SoftwareGl, None, None).unwrap();

        for ctx in [&weston_ctx, &xvfb_ctx] {
            for var in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
                assert!(
                    ctx.env_remove.iter().any(|v| v == var),
                    "expected {var} in env_remove for {}, got {:?}",
                    ctx.backend_name,
                    ctx.env_remove
                );
            }
        }
    }

    #[test]
    fn test_find_lavapipe_icd_in_prefers_arch_match() {
        let dir = TempDir::new().unwrap();
        let other = dir.path().join("lvp_icd.otherarch.json");
        let exact = dir
            .path()
            .join(format!("lvp_icd.{}.json", std::env::consts::ARCH));
        std::fs::write(&other, b"{}").unwrap();
        std::fs::write(&exact, b"{}").unwrap();

        let found = find_lavapipe_icd_in(&[dir.path()]).unwrap();
        assert_eq!(found, exact);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_spawn_godot_with_context_orders_args_and_env() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let script = dir.path().join("fake-godot.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$1\" \"$2\" \"$3\" \"$4\" \"$WAYLAND_DISPLAY\" \"$OVERRIDE_ME\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctx = DisplayLaunchContext {
            env_vars: vec![
                ("WAYLAND_DISPLAY".to_string(), "godot-mcp-test".to_string()),
                ("OVERRIDE_ME".to_string(), "from_ctx".to_string()),
            ],
            env_remove: host_display_env_remove(),
            godot_args: vec!["--display-driver".to_string(), "wayland".to_string()],
            backend_name: "linux-weston-gl".to_string(),
            effective_renderer: "vulkan".to_string(),
        };

        let spec = GodotCommandSpec {
            executable: script,
            args: vec!["--path".to_string(), "/tmp/proj".to_string()],
            env_vars: vec![("OVERRIDE_ME".to_string(), "from_cmd".to_string())],
            env_remove: Vec::new(),
            cwd: None,
        };

        let mut child = spawn_godot_with_context(&spec, &ctx).unwrap();
        let mut stdout = child.take_stdout().unwrap();
        let status = child.wait().await.unwrap();
        assert!(status.success());

        let mut output = String::new();
        stdout.read_to_string(&mut output).await.unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(
            lines,
            vec![
                "--display-driver",
                "wayland",
                "--path",
                "/tmp/proj",
                "godot-mcp-test",
                "from_cmd"
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_create_backend_rejects_auto_and_win32_on_linux() {
        assert!(matches!(
            create_backend(BackendKind::Auto),
            Err(McpError::DisplayBackend(_))
        ));
        assert!(matches!(
            create_backend(BackendKind::Win32Desktop),
            Err(McpError::UnsupportedInV1(_))
        ));
        assert!(create_backend(BackendKind::LinuxWestonGl).is_ok());
        assert!(create_backend(BackendKind::LinuxXvfb).is_ok());
    }
}
