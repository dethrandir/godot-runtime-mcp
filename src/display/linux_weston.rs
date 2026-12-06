#[cfg(target_os = "linux")]
use std::fs::OpenOptions;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::Stdio;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use async_trait::async_trait;

#[cfg(target_os = "linux")]
use crate::config::RendererMode;
#[cfg(target_os = "linux")]
use crate::display::{
    host_display_env_remove, spawn_godot_with_context, spawn_stderr_reader, DisplayBackend,
    DisplayLaunchContext, DisplaySpec, GodotCommandSpec, StderrBuffer, HOST_DISPLAY_ENV_VARS,
};
#[cfg(target_os = "linux")]
use crate::error::{McpError, Result};
#[cfg(target_os = "linux")]
use crate::session::process::ManagedChild;

#[cfg(target_os = "linux")]
const WESTON_READY_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const WESTON_STOP_GRACE: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub struct LinuxWestonGlBackend {
    child: Option<ManagedChild>,
    stderr: StderrBuffer,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
    socket_path: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
impl LinuxWestonGlBackend {
    pub fn new() -> Self {
        Self::default()
    }

    async fn start_attempt(
        &mut self,
        spec: &DisplaySpec,
        runtime_dir: &Path,
        socket_name: &str,
        socket_path: &Path,
        effective_renderer: RendererMode,
        use_kiosk: bool,
    ) -> std::result::Result<DisplayLaunchContext, WestonAttemptFailure> {
        let mut cmd = tokio::process::Command::new("weston");
        cmd.arg("--backend=headless")
            .arg("--renderer=gl")
            .arg("--idle-time=0")
            .arg("--no-config");
        if use_kiosk {
            cmd.arg("--shell=kiosk");
        }
        cmd.arg(format!("--width={}", spec.width))
            .arg(format!("--height={}", spec.height))
            .arg(format!("--socket={socket_name}"));

        for var in HOST_DISPLAY_ENV_VARS {
            cmd.env_remove(var);
        }
        cmd.env("XDG_RUNTIME_DIR", runtime_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = ManagedChild::spawn_isolated(cmd).map_err(|e| {
            WestonAttemptFailure::Fatal(McpError::DisplayBackend(format!(
                "failed to spawn weston: {e}"
            )))
        })?;

        let stderr_task = child
            .take_stderr()
            .map(|stderr| spawn_stderr_reader(stderr, self.stderr.clone()));

        let deadline = tokio::time::Instant::now() + WESTON_READY_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if let Some(task) = stderr_task {
                        let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
                    }
                    let tail = self.stderr.tail_string();
                    if should_retry_without_kiosk(use_kiosk, &tail) {
                        return Err(WestonAttemptFailure::RetryWithoutKiosk);
                    }
                    return Err(WestonAttemptFailure::Fatal(McpError::DisplayBackend(
                        format!("weston exited early ({status}): {tail}"),
                    )));
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = child.terminate_group(WESTON_STOP_GRACE).await;
                    if let Some(task) = stderr_task {
                        task.abort();
                    }
                    return Err(WestonAttemptFailure::Fatal(e));
                }
            }

            if socket_path.exists() && UnixStream::connect(socket_path).is_ok() {
                self.child = Some(child);
                self.stderr_task = stderr_task;
                self.socket_path = Some(socket_path.to_path_buf());
                return build_launch_context(
                    runtime_dir,
                    socket_name,
                    effective_renderer,
                    spec.gpu_index,
                )
                .map_err(WestonAttemptFailure::Fatal);
            }

            if tokio::time::Instant::now() >= deadline {
                let _ = child.terminate_group(WESTON_STOP_GRACE).await;
                if let Some(task) = stderr_task {
                    let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
                }
                let tail = self.stderr.tail_string();
                return Err(WestonAttemptFailure::Fatal(McpError::DisplayBackend(
                    format!(
                        "weston did not create ready socket {} within {}s: {tail}",
                        socket_path.display(),
                        WESTON_READY_TIMEOUT.as_secs()
                    ),
                )));
            }

            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
enum WestonAttemptFailure {
    RetryWithoutKiosk,
    Fatal(McpError),
}

#[cfg(target_os = "linux")]
impl Drop for LinuxWestonGlBackend {
    fn drop(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
        if let Some(path) = self.socket_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(target_os = "linux")]
#[async_trait]
impl DisplayBackend for LinuxWestonGlBackend {
    async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext> {
        self.stop().await?;
        self.stderr.clear();

        let effective_renderer = match spec.renderer {
            RendererMode::Auto | RendererMode::Vulkan => RendererMode::Vulkan,
            RendererMode::Opengl3 => RendererMode::Opengl3,
            RendererMode::SoftwareGl | RendererMode::SoftwareVulkan => {
                return Err(McpError::DisplayBackend(format!(
                    "linux-weston-gl backend does not support software renderer {}",
                    spec.renderer
                )));
            }
        };

        let runtime_dir = resolve_runtime_dir(&spec.session_dir)?;
        let socket_name = format!(
            "godot-mcp-{}-{:08x}",
            std::process::id(),
            rand::random::<u32>()
        );
        let socket_path = runtime_dir.join(&socket_name);

        // Use Weston's default desktop-shell rather than --shell=kiosk: Weston 14.0.2's
        // kiosk-shell.so segfaults (SIGSEGV) when a second Wayland client connects after
        // the first exits, which breaks warm-compositor hard_restart reloads.
        match self
            .start_attempt(
                spec,
                &runtime_dir,
                &socket_name,
                &socket_path,
                effective_renderer,
                false,
            )
            .await
        {
            Ok(ctx) => Ok(ctx),
            Err(WestonAttemptFailure::RetryWithoutKiosk) => {
                let _ = std::fs::remove_file(&socket_path);
                self.stderr.clear();
                self.start_attempt(
                    spec,
                    &runtime_dir,
                    &socket_name,
                    &socket_path,
                    effective_renderer,
                    false,
                )
                .await
                .map_err(|err| match err {
                    WestonAttemptFailure::Fatal(e) => e,
                    WestonAttemptFailure::RetryWithoutKiosk => {
                        McpError::DisplayBackend("weston kiosk fallback failed".into())
                    }
                })
            }
            Err(WestonAttemptFailure::Fatal(e)) => Err(e),
        }
    }

    fn spawn_godot(
        &self,
        cmd: &GodotCommandSpec,
        ctx: &DisplayLaunchContext,
    ) -> Result<ManagedChild> {
        spawn_godot_with_context(cmd, ctx)
    }

    fn is_alive(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    fn stderr_tail(&self) -> String {
        self.stderr.tail_string()
    }

    async fn stop(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            child.terminate_group(WESTON_STOP_GRACE).await?;
        }
        if let Some(task) = self.stderr_task.take() {
            let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
        }
        if let Some(path) = self.socket_path.take() {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn build_launch_context(
    runtime_dir: &Path,
    socket_name: &str,
    renderer: RendererMode,
    gpu_index: Option<u32>,
) -> Result<DisplayLaunchContext> {
    let effective_renderer = match renderer {
        RendererMode::Auto | RendererMode::Vulkan => RendererMode::Vulkan,
        RendererMode::Opengl3 => RendererMode::Opengl3,
        RendererMode::SoftwareGl | RendererMode::SoftwareVulkan => {
            return Err(McpError::DisplayBackend(format!(
                "linux-weston-gl backend does not support software renderer {renderer}"
            )));
        }
    };

    let mut godot_args = vec!["--display-driver".to_string(), "wayland".to_string()];
    match effective_renderer {
        RendererMode::Vulkan => {
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("vulkan".to_string());
            if let Some(idx) = gpu_index {
                godot_args.push("--gpu-index".to_string());
                godot_args.push(idx.to_string());
            }
        }
        RendererMode::Opengl3 => {
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("opengl3".to_string());
            godot_args.push("--rendering-method".to_string());
            godot_args.push("gl_compatibility".to_string());
        }
        _ => unreachable!(),
    }

    Ok(DisplayLaunchContext {
        env_vars: vec![
            (
                "XDG_RUNTIME_DIR".to_string(),
                runtime_dir.to_string_lossy().into_owned(),
            ),
            ("WAYLAND_DISPLAY".to_string(), socket_name.to_string()),
        ],
        env_remove: host_display_env_remove(),
        godot_args,
        backend_name: "linux-weston-gl".to_string(),
        effective_renderer: effective_renderer.as_str().to_string(),
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn should_retry_without_kiosk(use_kiosk: bool, stderr: &str) -> bool {
    if !use_kiosk {
        return false;
    }
    let lower = stderr.to_ascii_lowercase();
    lower.contains("--shell") || lower.contains("kiosk")
}

#[cfg(target_os = "linux")]
fn resolve_runtime_dir(session_dir: &Path) -> Result<PathBuf> {
    let existing = std::env::var_os("XDG_RUNTIME_DIR");
    resolve_runtime_dir_with(existing.as_deref(), session_dir)
}

#[cfg(target_os = "linux")]
pub(crate) fn resolve_runtime_dir_with(
    existing_xdg_runtime_dir: Option<&std::ffi::OsStr>,
    session_dir: &Path,
) -> Result<PathBuf> {
    if let Some(existing) = existing_xdg_runtime_dir {
        if !existing.is_empty() {
            let candidate = PathBuf::from(existing);
            if is_writable_dir(&candidate) {
                return Ok(candidate);
            }
        }
    }

    let fallback = session_dir.join("xdg-runtime");
    std::fs::create_dir_all(&fallback)?;
    std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o700))?;
    Ok(fallback)
}

#[cfg(target_os = "linux")]
fn is_writable_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(
        ".godot-mcp-probe-{}-{:08x}",
        std::process::id(),
        rand::random::<u32>()
    ));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn binary_in_path(name: &str) -> bool {
        let Some(path_var) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path_var).any(|dir| dir.join(name).is_file())
    }

    #[test]
    fn test_resolve_runtime_dir_fallback_creates_0700_dir() {
        let dir = TempDir::new().unwrap();
        let missing = dir.path().join("does-not-exist");
        let resolved = resolve_runtime_dir_with(Some(missing.as_os_str()), dir.path()).unwrap();
        assert_eq!(resolved, dir.path().join("xdg-runtime"));
        let mode = std::fs::metadata(&resolved).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn test_should_retry_without_kiosk() {
        assert!(should_retry_without_kiosk(
            true,
            "fatal: failed to load kiosk shell"
        ));
        assert!(should_retry_without_kiosk(
            true,
            "unknown option: --shell=kiosk"
        ));
        assert!(!should_retry_without_kiosk(
            false,
            "fatal: failed to load kiosk shell"
        ));
        assert!(!should_retry_without_kiosk(
            true,
            "failed to initialize headless backend"
        ));
    }

    #[test]
    fn test_weston_build_launch_context_args() {
        let vk_ctx = build_launch_context(
            Path::new("/tmp/rt"),
            "sock-1",
            RendererMode::Vulkan,
            Some(1),
        )
        .unwrap();
        assert_eq!(
            vk_ctx.godot_args,
            vec![
                "--display-driver",
                "wayland",
                "--rendering-driver",
                "vulkan",
                "--gpu-index",
                "1",
            ]
        );
        assert_eq!(vk_ctx.effective_renderer, "vulkan");

        let gl_ctx =
            build_launch_context(Path::new("/tmp/rt"), "sock-1", RendererMode::Opengl3, None)
                .unwrap();
        assert_eq!(
            gl_ctx.godot_args,
            vec![
                "--display-driver",
                "wayland",
                "--rendering-driver",
                "opengl3",
                "--rendering-method",
                "gl_compatibility",
            ]
        );
        assert_eq!(gl_ctx.effective_renderer, "opengl3");

        assert!(build_launch_context(
            Path::new("/tmp/rt"),
            "sock-1",
            RendererMode::SoftwareGl,
            None
        )
        .is_err());
    }

    #[tokio::test]
    async fn test_weston_live_smoke_start_and_stop() {
        if !binary_in_path("weston") {
            eprintln!("skipping weston smoke test: `weston` not found in PATH");
            return;
        }

        let dir = TempDir::new().unwrap();
        let mut backend = LinuxWestonGlBackend::new();
        let spec = DisplaySpec {
            width: 320,
            height: 240,
            renderer: RendererMode::Vulkan,
            gpu_index: None,
            session_dir: dir.path().to_path_buf(),
        };

        let ctx = backend
            .start(&spec)
            .await
            .expect("weston backend should start");
        assert_eq!(ctx.backend_name, "linux-weston-gl");
        assert!(backend.is_alive(), "weston backend should be alive");

        backend.stop().await.expect("weston stop should succeed");
        assert!(
            !backend.is_alive(),
            "weston backend should not be alive after stop"
        );
    }
}
