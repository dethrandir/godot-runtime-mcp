use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use tokio::time::{sleep, Instant};

use crate::config::{BackendKind, RendererMode};
use crate::display::{
    host_display_env_remove, parse_inject_marker, spawn_godot_with_context, DisplayBackend,
    DisplayLaunchContext, DisplaySpec, GodotCommandSpec,
};
use crate::error::{McpError, Result};
use crate::session::process::ManagedChild;

static INJECT_DYLIB: &[u8] = include_bytes!(env!("GODOT_RUNTIME_MCP_INJECT_DYLIB"));
const DYLIB_NAME: &str = "libgodot_runtime_macos_inject.dylib";
const READY_MARKER: &str = "inject_ready";

pub struct MacosNativeBackend {
    session_dir: Option<PathBuf>,
    inject_ready_timeout: Duration,
}

impl Default for MacosNativeBackend {
    fn default() -> Self {
        Self {
            session_dir: None,
            inject_ready_timeout: Duration::from_secs(5),
        }
    }
}

impl MacosNativeBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl DisplayBackend for MacosNativeBackend {
    async fn start(&mut self, spec: &DisplaySpec) -> Result<DisplayLaunchContext> {
        self.stop().await?;
        let (driver, method) = match spec.renderer {
            RendererMode::Auto | RendererMode::Metal => ("metal", "forward_plus"),
            RendererMode::Opengl3 => ("opengl3", "gl_compatibility"),
            other => {
                return Err(McpError::DisplayBackend(format!(
                "renderer '{other}' is not supported on macOS; use 'auto', 'metal', or 'opengl3'"
            )))
            }
        };

        let dylib = spec.session_dir.join(DYLIB_NAME);
        let marker = spec.session_dir.join(READY_MARKER);
        remove_if_present(&marker)?;
        self.session_dir = Some(spec.session_dir.clone());
        use std::io::Write;
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o700)
            .open(&dylib)?
            .write_all(INJECT_DYLIB)?;
        std::fs::set_permissions(&dylib, std::fs::Permissions::from_mode(0o700))?;

        Ok(DisplayLaunchContext {
            env_vars: vec![
                (
                    "DYLD_INSERT_LIBRARIES".into(),
                    dylib.to_string_lossy().into_owned(),
                ),
                (
                    "GODOT_RUNTIME_MCP_INJECT_READY".into(),
                    marker.to_string_lossy().into_owned(),
                ),
            ],
            env_remove: host_display_env_remove(),
            godot_args: ["--rendering-driver", driver, "--rendering-method", method]
                .map(str::to_owned)
                .to_vec(),
            backend_name: BackendKind::MacosNative.as_str().into(),
            effective_renderer: driver.into(),
        })
    }

    async fn spawn_godot(
        &self,
        cmd: &GodotCommandSpec,
        ctx: &DisplayLaunchContext,
    ) -> Result<ManagedChild> {
        // First invoke the same executable in Godot's headless version mode.
        // A binary that strips DYLD_INSERT_LIBRARIES fails here before a GUI launch.
        let mut preflight_cmd = cmd.clone();
        preflight_cmd.args = vec!["--headless".into(), "--version".into()];
        let mut preflight_ctx = ctx.clone();
        preflight_ctx.godot_args.clear();
        let mut preflight = self
            .spawn_with_ready_marker(&preflight_cmd, &preflight_ctx)
            .await?;
        let status = tokio::time::timeout(self.inject_ready_timeout, preflight.wait()).await;
        if !matches!(status, Ok(Ok(status)) if status.success()) {
            let _ = preflight.terminate_group(Duration::from_secs(1)).await;
            return Err(McpError::DisplayBackend(format!(
                "macOS injection preflight (--headless --version) failed: {status:?}. Use the official Godot.app 4.8-stable."
            )));
        }

        self.spawn_with_ready_marker(cmd, ctx).await
    }

    fn is_alive(&mut self) -> bool {
        self.session_dir.is_some()
    }

    fn stderr_tail(&self) -> String {
        String::new()
    }

    async fn stop(&mut self) -> Result<()> {
        if let Some(dir) = self.session_dir.take() {
            let marker = remove_if_present(&dir.join(READY_MARKER));
            let dylib = remove_if_present(&dir.join(DYLIB_NAME));
            marker.and(dylib)?;
        }
        Ok(())
    }
}

impl MacosNativeBackend {
    async fn spawn_with_ready_marker(
        &self,
        cmd: &GodotCommandSpec,
        ctx: &DisplayLaunchContext,
    ) -> Result<ManagedChild> {
        let marker = self
            .session_dir
            .as_ref()
            .ok_or_else(|| McpError::DisplayBackend("macos-native backend is stopped".into()))?
            .join(READY_MARKER);
        remove_if_present(&marker)?;

        let mut child = spawn_godot_with_context(cmd, ctx)?;
        let pid = child.id();
        let deadline = Instant::now() + self.inject_ready_timeout;
        let reason = loop {
            // Observe exit before reading the marker. A child may publish it
            // and exit between polls, for example after a renderer failure.
            let status = child.try_wait();
            match std::fs::read_to_string(&marker) {
                Ok(contents) if pid.is_some() && parse_inject_marker(&contents) == pid => {
                    return Ok(child)
                }
                Ok(contents) => break format!("unexpected marker contents: {contents:?}"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => break format!("cannot read marker: {error}"),
            }
            match status {
                Ok(Some(status)) => break format!("Godot exited with {status}"),
                Err(error) => break format!("cannot check Godot process: {error}"),
                Ok(None) => {}
            }
            if Instant::now() >= deadline {
                break "timed out waiting for the ready marker".into();
            }
            sleep(Duration::from_millis(25)).await;
        };

        let _ = child.terminate_group(Duration::from_secs(1)).await;
        Err(McpError::DisplayBackend(format!(
            "macOS injection handshake failed for PID {pid:?} at {}: {reason}. Use the official Godot.app 4.8-stable with its original entitlements.",
            marker.display()
        )))
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_macos_backend_requires_fresh_ready_marker() {
        let temp = tempfile::tempdir().unwrap();
        let mut backend = MacosNativeBackend {
            inject_ready_timeout: Duration::from_millis(150),
            ..MacosNativeBackend::new()
        };
        let context = backend
            .start(&DisplaySpec {
                width: 800,
                height: 600,
                renderer: RendererMode::Metal,
                gpu_index: None,
                session_dir: temp.path().to_owned(),
            })
            .await
            .unwrap();

        assert_eq!(
            context.godot_args,
            [
                "--rendering-driver",
                "metal",
                "--rendering-method",
                "forward_plus"
            ]
        );
        assert!(temp.path().join(DYLIB_NAME).is_file());
        let marker = temp.path().join(READY_MARKER);
        assert!(context.env_vars.contains(&(
            "GODOT_RUNTIME_MCP_INJECT_READY".into(),
            marker.to_string_lossy().into_owned()
        )));
        std::fs::write(&marker, "pid=42\n").unwrap();

        let command = GodotCommandSpec {
            executable: "/bin/sh".into(),
            args: vec![],
            env_vars: Vec::new(),
            env_remove: Vec::new(),
            cwd: Some(temp.path().to_owned()),
        };
        // Hosted runners can load DYLD_INSERT_LIBRARIES even in the system
        // shell. Disable it explicitly to simulate a missing handshake.
        let mut context = context;
        context
            .env_vars
            .retain(|(name, _)| name != "DYLD_INSERT_LIBRARIES");
        context.env_remove.push("DYLD_INSERT_LIBRARIES".into());
        context.godot_args = vec!["-c".into(), "echo $$ > child_pid; exec /bin/sleep 5".into()];
        let error = backend
            .spawn_with_ready_marker(&command, &context)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("timed out waiting for the ready marker"),
            "{error}"
        );
        let pgid: i32 = std::fs::read_to_string(temp.path().join("child_pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        backend.stop().await.unwrap();
        assert!(!temp.path().join(DYLIB_NAME).exists());
    }
}
