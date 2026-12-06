pub mod linux_weston;
pub mod linux_xvfb;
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
    fn spawn_godot(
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

#[cfg(target_os = "linux")]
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

pub fn plan_backend_attempts(
    preferred_backend: BackendKind,
    requested_renderer: RendererMode,
) -> Vec<BackendAttempt> {
    plan_backend_attempts_with_preferred(preferred_backend, RendererMode::Auto, requested_renderer)
}

pub fn plan_backend_attempts_with_preferred(
    preferred_backend: BackendKind,
    preferred_renderer: RendererMode,
    requested_renderer: RendererMode,
) -> Vec<BackendAttempt> {
    #[cfg(target_os = "linux")]
    {
        if requested_renderer == RendererMode::Auto {
            if preferred_backend == BackendKind::Win32Desktop {
                let renderer = if preferred_renderer == RendererMode::Auto {
                    RendererMode::Auto
                } else {
                    preferred_renderer
                };
                return vec![BackendAttempt {
                    backend: BackendKind::Win32Desktop,
                    renderer,
                }];
            }

            let first = match (preferred_backend, preferred_renderer) {
                (_, RendererMode::SoftwareGl) => BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareGl,
                },
                (_, RendererMode::SoftwareVulkan) => BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareVulkan,
                },
                (BackendKind::LinuxXvfb, RendererMode::Auto) => BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer: RendererMode::SoftwareGl,
                },
                (
                    BackendKind::LinuxXvfb,
                    renderer @ (RendererMode::Vulkan | RendererMode::Opengl3),
                ) => BackendAttempt {
                    backend: BackendKind::LinuxXvfb,
                    renderer,
                },
                (BackendKind::Auto | BackendKind::LinuxWestonGl, RendererMode::Auto) => {
                    BackendAttempt {
                        backend: BackendKind::LinuxWestonGl,
                        renderer: RendererMode::Vulkan,
                    }
                }
                (
                    BackendKind::Auto | BackendKind::LinuxWestonGl,
                    renderer @ (RendererMode::Vulkan | RendererMode::Opengl3),
                ) => BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer,
                },
                (BackendKind::Win32Desktop, _) => unreachable!(),
            };

            let mut attempts = vec![first];
            for tier in LINUX_FALLBACK_TIERS {
                if !attempts.contains(&tier) {
                    attempts.push(tier);
                }
            }
            return attempts;
        }

        match (preferred_backend, requested_renderer) {
            (BackendKind::Win32Desktop, _) => vec![BackendAttempt {
                backend: BackendKind::Win32Desktop,
                renderer: requested_renderer,
            }],
            (
                BackendKind::Auto | BackendKind::LinuxWestonGl | BackendKind::LinuxXvfb,
                RendererMode::SoftwareGl,
            ) => vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareGl,
            }],
            (
                BackendKind::Auto | BackendKind::LinuxWestonGl | BackendKind::LinuxXvfb,
                RendererMode::SoftwareVulkan,
            ) => vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareVulkan,
            }],
            (BackendKind::Auto | BackendKind::LinuxWestonGl, RendererMode::Vulkan) => {
                vec![BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Vulkan,
                }]
            }
            (BackendKind::Auto | BackendKind::LinuxWestonGl, RendererMode::Opengl3) => {
                vec![BackendAttempt {
                    backend: BackendKind::LinuxWestonGl,
                    renderer: RendererMode::Opengl3,
                }]
            }
            (BackendKind::LinuxXvfb, RendererMode::Vulkan) => vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::Vulkan,
            }],
            (BackendKind::LinuxXvfb, RendererMode::Opengl3) => vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::Opengl3,
            }],
            (_, RendererMode::Auto) => unreachable!(),
        }
    }

    #[cfg(windows)]
    {
        let backend = match preferred_backend {
            BackendKind::Auto => BackendKind::Win32Desktop,
            other => other,
        };
        let renderer = if requested_renderer == RendererMode::Auto {
            preferred_renderer
        } else {
            requested_renderer
        };
        vec![BackendAttempt { backend, renderer }]
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let renderer = if requested_renderer == RendererMode::Auto {
            preferred_renderer
        } else {
            requested_renderer
        };
        vec![BackendAttempt {
            backend: preferred_backend,
            renderer,
        }]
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
    fn test_plan_auto_cascades_in_priority_order() {
        let attempts = plan_backend_attempts(BackendKind::Auto, RendererMode::Auto);
        #[cfg(target_os = "linux")]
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

    #[test]
    fn test_plan_explicit_vulkan_does_not_downgrade() {
        let attempts = plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::Vulkan);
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
        );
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
        );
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
        );
        assert_eq!(
            attempts,
            vec![BackendAttempt {
                backend: BackendKind::LinuxWestonGl,
                renderer: RendererMode::Vulkan,
            }]
        );
    }

    #[test]
    fn test_plan_software_renderer_switches_to_xvfb() {
        assert_eq!(
            plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::SoftwareVulkan),
            vec![BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareVulkan,
            }]
        );
        assert_eq!(
            plan_backend_attempts(BackendKind::LinuxWestonGl, RendererMode::SoftwareGl),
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
