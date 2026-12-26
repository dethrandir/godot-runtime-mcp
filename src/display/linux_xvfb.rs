#[cfg(target_os = "linux")]
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Stdio;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use async_trait::async_trait;
#[cfg(target_os = "linux")]
use tokio::io::AsyncReadExt;
#[cfg(target_os = "linux")]
use tokio::net::unix::pipe::Receiver as PipeReceiver;

#[cfg(target_os = "linux")]
use crate::config::RendererMode;
#[cfg(target_os = "linux")]
use crate::display::{
    find_lavapipe_icd, host_display_env_remove, spawn_godot_with_context, spawn_stderr_reader,
    DisplayBackend, DisplayLaunchContext, DisplaySpec, GodotCommandSpec, StderrBuffer,
    HOST_DISPLAY_ENV_VARS,
};
#[cfg(target_os = "linux")]
use crate::error::{McpError, Result};
#[cfg(target_os = "linux")]
use crate::session::process::ManagedChild;

#[cfg(target_os = "linux")]
const XVFB_READY_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const XVFB_STOP_GRACE: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub struct LinuxXvfbBackend {
    child: Option<ManagedChild>,
    stderr: StderrBuffer,
    stderr_task: Option<tokio::task::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl LinuxXvfbBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxXvfbBackend {
    fn drop(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

#[cfg(target_os = "linux")]
#[async_trait]
impl DisplayBackend for LinuxXvfbBackend {
    async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext> {
        self.stop().await?;
        self.stderr.clear();

        let effective_renderer = match spec.renderer {
            RendererMode::Auto => RendererMode::SoftwareGl,
            other => other,
        };

        let lavapipe_icd = if effective_renderer == RendererMode::SoftwareVulkan {
            Some(find_lavapipe_icd().ok_or_else(|| {
                McpError::DisplayBackend(
                    "SoftwareVulkan requested on Xvfb, but no Lavapipe ICD (lvp_icd.*.json) was found in /usr/share/vulkan/icd.d or /etc/vulkan/icd.d"
                        .into(),
                )
            })?)
        } else {
            None
        };

        let (read_fd, write_fd) = create_cloexec_pipe()?;
        set_nonblocking(read_fd.as_raw_fd())?;
        let raw_write_fd = write_fd.as_raw_fd();

        let mut cmd = tokio::process::Command::new("Xvfb");
        cmd.arg("-displayfd")
            .arg(raw_write_fd.to_string())
            .arg("-screen")
            .arg("0")
            .arg(format!("{}x{}x24", spec.width, spec.height))
            .arg("-nolisten")
            .arg("tcp");

        for var in HOST_DISPLAY_ENV_VARS {
            cmd.env_remove(var);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        // Safety: pre_exec runs in the forked child before execve; only fcntl is called.
        unsafe {
            cmd.pre_exec(move || {
                let flags = libc::fcntl(raw_write_fd, libc::F_GETFD);
                if flags == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::fcntl(raw_write_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }

        let mut child = ManagedChild::spawn_isolated(cmd)
            .map_err(|e| McpError::DisplayBackend(format!("failed to spawn Xvfb: {e}")))?;
        // Close parent's write end immediately so read_fd receives EOF if Xvfb exits early.
        drop(write_fd);

        let stderr_task = child
            .take_stderr()
            .map(|stderr| spawn_stderr_reader(stderr, self.stderr.clone()));

        let display_result =
            tokio::time::timeout(XVFB_READY_TIMEOUT, read_display_number(read_fd)).await;

        let display_str = match display_result {
            Ok(Ok(display)) => display,
            Ok(Err(e)) => {
                let _ = child.terminate_group(XVFB_STOP_GRACE).await;
                if let Some(task) = stderr_task {
                    let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
                }
                return Err(McpError::DisplayBackend(format!(
                    "Xvfb failed to report display number ({e}): {}",
                    self.stderr.tail_string()
                )));
            }
            Err(_) => {
                let _ = child.terminate_group(XVFB_STOP_GRACE).await;
                if let Some(task) = stderr_task {
                    let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
                }
                return Err(McpError::DisplayBackend(format!(
                    "Xvfb did not report display number within {}s: {}",
                    XVFB_READY_TIMEOUT.as_secs(),
                    self.stderr.tail_string()
                )));
            }
        };

        let ctx = build_launch_context(
            &display_str,
            effective_renderer,
            spec.gpu_index,
            lavapipe_icd,
        )?;

        self.child = Some(child);
        self.stderr_task = stderr_task;
        Ok(ctx)
    }

    async fn spawn_godot(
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
            child.terminate_group(XVFB_STOP_GRACE).await?;
        }
        if let Some(task) = self.stderr_task.take() {
            let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn build_launch_context(
    display: &str,
    renderer: RendererMode,
    gpu_index: Option<u32>,
    lavapipe_icd: Option<PathBuf>,
) -> Result<DisplayLaunchContext> {
    let effective_renderer = match renderer {
        RendererMode::Auto => RendererMode::SoftwareGl,
        other => other,
    };

    let mut env_vars = vec![("DISPLAY".to_string(), display.to_string())];
    let mut godot_args = vec!["--display-driver".to_string(), "x11".to_string()];

    match effective_renderer {
        RendererMode::SoftwareGl => {
            env_vars.push(("LIBGL_ALWAYS_SOFTWARE".to_string(), "1".to_string()));
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("opengl3".to_string());
            godot_args.push("--rendering-method".to_string());
            godot_args.push("gl_compatibility".to_string());
        }
        RendererMode::Opengl3 => {
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("opengl3".to_string());
            godot_args.push("--rendering-method".to_string());
            godot_args.push("gl_compatibility".to_string());
        }
        RendererMode::SoftwareVulkan => {
            if let Some(icd) = lavapipe_icd {
                env_vars.push((
                    "VK_ICD_FILENAMES".to_string(),
                    icd.to_string_lossy().into_owned(),
                ));
            }
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("vulkan".to_string());
        }
        RendererMode::Vulkan => {
            godot_args.push("--rendering-driver".to_string());
            godot_args.push("vulkan".to_string());
            if let Some(idx) = gpu_index {
                godot_args.push("--gpu-index".to_string());
                godot_args.push(idx.to_string());
            }
        }
        RendererMode::Auto => unreachable!(),
        RendererMode::Metal => {
            return Err(McpError::DisplayBackend(
                "the metal renderer requires macOS".into(),
            ))
        }
    }

    Ok(DisplayLaunchContext {
        env_vars,
        env_remove: host_display_env_remove(),
        godot_args,
        backend_name: "linux-xvfb".to_string(),
        effective_renderer: effective_renderer.as_str().to_string(),
    })
}

#[cfg(target_os = "linux")]
fn create_cloexec_pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // Safety: fds is a valid 2-element array of c_int.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // Safety: pipe2 just created both valid, open file descriptors.
    let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    Ok((read_fd, write_fd))
}

#[cfg(target_os = "linux")]
fn set_nonblocking(fd: libc::c_int) -> Result<()> {
    // Safety: fd is an open descriptor owned by the caller.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        if libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
async fn read_display_number(read_fd: OwnedFd) -> Result<String> {
    let mut rx = PipeReceiver::from_owned_fd(read_fd)?;
    let mut collected = Vec::new();
    let mut buf = [0u8; 64];

    loop {
        let n = rx.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        collected.extend_from_slice(&buf[..n]);
        if collected.contains(&b'\n') {
            break;
        }
    }

    let raw = String::from_utf8_lossy(&collected);
    let trimmed = raw.trim();
    let num: u32 = trimmed.parse().map_err(|_| {
        McpError::DisplayBackend(format!("invalid Xvfb displayfd output: {trimmed:?}"))
    })?;
    Ok(format!(":{num}"))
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
    fn test_xvfb_build_launch_context_variants() {
        let gl_ctx = build_launch_context(":42", RendererMode::SoftwareGl, None, None).unwrap();
        assert!(gl_ctx
            .env_vars
            .contains(&("DISPLAY".to_string(), ":42".to_string())));
        assert!(gl_ctx
            .env_vars
            .contains(&("LIBGL_ALWAYS_SOFTWARE".to_string(), "1".to_string())));
        assert_eq!(
            gl_ctx.godot_args,
            vec![
                "--display-driver",
                "x11",
                "--rendering-driver",
                "opengl3",
                "--rendering-method",
                "gl_compatibility",
            ]
        );

        let vk_ctx = build_launch_context(
            ":43",
            RendererMode::SoftwareVulkan,
            None,
            Some(PathBuf::from("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json")),
        )
        .unwrap();
        assert!(vk_ctx
            .env_vars
            .contains(&("DISPLAY".to_string(), ":43".to_string())));
        assert!(vk_ctx.env_vars.contains(&(
            "VK_ICD_FILENAMES".to_string(),
            "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json".to_string()
        )));
        assert_eq!(
            vk_ctx.godot_args,
            vec!["--display-driver", "x11", "--rendering-driver", "vulkan"]
        );
    }

    #[tokio::test]
    async fn test_xvfb_live_smoke_start_and_stop() {
        if !binary_in_path("Xvfb") {
            eprintln!("skipping Xvfb smoke test: `Xvfb` not found in PATH");
            return;
        }

        let dir = TempDir::new().unwrap();
        let mut backend = LinuxXvfbBackend::new();
        let spec = DisplaySpec {
            width: 320,
            height: 240,
            renderer: RendererMode::SoftwareGl,
            gpu_index: None,
            session_dir: dir.path().to_path_buf(),
        };

        let ctx = backend
            .start(&spec)
            .await
            .expect("Xvfb backend should start");
        assert_eq!(ctx.backend_name, "linux-xvfb");
        assert!(
            ctx.env_vars
                .iter()
                .any(|(k, v)| k == "DISPLAY" && v.starts_with(':')),
            "expected DISPLAY=:N in env_vars, got {:?}",
            ctx.env_vars
        );
        assert!(backend.is_alive(), "Xvfb backend should be alive");

        backend.stop().await.expect("Xvfb stop should succeed");
        assert!(
            !backend.is_alive(),
            "Xvfb backend should not be alive after stop"
        );
    }
}
