#[cfg(windows)]
use async_trait::async_trait;

#[cfg(windows)]
use crate::display::{DisplayBackend, DisplayLaunchContext, DisplaySpec, GodotCommandSpec};
#[cfg(windows)]
use crate::error::{McpError, Result};
#[cfg(windows)]
use crate::session::process::ManagedChild;

#[cfg(windows)]
#[derive(Debug, Default)]
pub struct Win32DesktopBackend;

#[cfg(windows)]
impl Win32DesktopBackend {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
#[async_trait]
impl DisplayBackend for Win32DesktopBackend {
    async fn start(&mut self, _spec: &DisplaySpec) -> Result<DisplayLaunchContext> {
        Err(McpError::UnsupportedInV1(
            "Win32DesktopBackend is not supported in v1".into(),
        ))
    }

    async fn spawn_godot(
        &self,
        _cmd: &GodotCommandSpec,
        _ctx: &DisplayLaunchContext,
    ) -> Result<ManagedChild> {
        Err(McpError::UnsupportedInV1(
            "Win32DesktopBackend is not supported in v1".into(),
        ))
    }

    fn is_alive(&mut self) -> bool {
        false
    }

    fn stderr_tail(&self) -> String {
        String::new()
    }

    async fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}
