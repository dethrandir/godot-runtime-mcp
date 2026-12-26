pub mod logs;
pub mod process;

use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::bridge::{BridgeClient, BridgeHello, BridgeListener};
use crate::config::{resolve_godot_executable, AppConfig, BackendKind, RendererMode, Resolution};
use crate::display::{
    create_backend, host_display_env_remove, plan_backend_attempts_with_preferred, BackendAttempt,
    DisplayBackend, DisplayLaunchContext, DisplaySpec, GodotCommandSpec,
};
use crate::error::{McpError, Result};

pub use logs::{LogBuffer, LogEntry, LogLevel, LogQueryResult, LogStream};
pub use process::ManagedChild;

pub const BRIDGE_GD: &str = include_str!("../../bridge/mcp_bridge.gd");

const DEFAULT_LAUNCH_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_MAX_FPS: u32 = 60;
const GRACEFUL_QUIT_RPC_TIMEOUT: Duration = Duration::from_millis(1_500);
const GRACEFUL_EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
const FORCE_KILL_GRACE: Duration = Duration::from_millis(500);
const LOG_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const CRASH_LOG_TAIL_LINES: usize = 40;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchOptions {
    pub project_path: PathBuf,
    pub scene: Option<String>,
    pub godot_executable: Option<PathBuf>,
    pub resolution: Resolution,
    pub locale: Option<String>,
    pub renderer: RendererMode,
    pub gpu_index: Option<u32>,
    pub isolated_user_dir: bool,
    pub auto_import: bool,
    pub extra_args: Vec<String>,
    pub launch_timeout_ms: u64,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            project_path: PathBuf::new(),
            scene: None,
            godot_executable: None,
            resolution: Resolution::default(),
            locale: None,
            renderer: RendererMode::Auto,
            gpu_index: None,
            isolated_user_dir: true,
            auto_import: false,
            extra_args: Vec::new(),
            launch_timeout_ms: DEFAULT_LAUNCH_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub pid: u32,
    pub project_path: PathBuf,
    pub scene: String,
    pub backend: String,
    pub renderer: String,
    pub fallback_used: bool,
    pub fallback_reason: Option<String>,
    pub gpu_device: Option<String>,
    pub godot_version: String,
    pub window_size: [u32; 2],
    pub viewport_size: [u32; 2],
    pub artifacts_dir: PathBuf,
    pub session_mutated: bool,
    pub bootstrap_warnings: Vec<String>,
    pub uptime_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StopResult {
    pub stopped_sessions: Vec<String>,
    pub exit_codes: BTreeMap<String, Option<i32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LaunchAttempt {
    backend: BackendKind,
    renderer: RendererMode,
    gpu_index: Option<u32>,
}

struct SessionTempDir {
    path: PathBuf,
}

impl SessionTempDir {
    fn create(prefix: &str) -> Result<Self> {
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let candidate = base.join(format!("{prefix}{:08x}", rand::random::<u32>()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(McpError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique session temp directory",
        )))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SessionTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct ManagedSession {
    session_id: String,
    project_path: PathBuf,
    requested_scene: Option<String>,
    godot_executable: PathBuf,
    resolution: Resolution,
    locale: Option<String>,
    isolated_user_dir: bool,
    extra_args: Vec<String>,
    max_fps: u32,
    launch_timeout: Duration,
    command_timeout: Duration,
    artifacts_dir: PathBuf,
    bridge_script_path: PathBuf,
    display_spec: DisplaySpec,
    launch_ctx: DisplayLaunchContext,
    // Drop order matters: terminate Godot before the display backend, and remove
    // session_dir last after all child processes have exited.
    godot_child: Option<ManagedChild>,
    backend: Box<dyn DisplayBackend>,
    session_dir: SessionTempDir,
    client: BridgeClient,
    logs: LogBuffer,
    stdout_task: Option<JoinHandle<()>>,
    stderr_task: Option<JoinHandle<()>>,
    launch_warnings: Vec<String>,
    hello: BridgeHello,
    fallback_used: bool,
    fallback_reason: Option<String>,
    session_mutated: bool,
    started_at: Instant,
}

impl Drop for ManagedSession {
    fn drop(&mut self) {
        if let Some(task) = self.stdout_task.take() {
            task.abort();
        }
        if let Some(task) = self.stderr_task.take() {
            task.abort();
        }
    }
}

impl ManagedSession {
    fn to_info(&self) -> SessionInfo {
        let mut bootstrap_warnings = self.launch_warnings.clone();
        bootstrap_warnings.extend(self.hello.bootstrap_warnings.iter().cloned());

        SessionInfo {
            session_id: self.session_id.clone(),
            pid: self.godot_child.as_ref().and_then(|c| c.id()).unwrap_or(0),
            project_path: self.project_path.clone(),
            scene: self.hello.scene.clone(),
            backend: self.launch_ctx.backend_name.clone(),
            renderer: self.launch_ctx.effective_renderer.clone(),
            fallback_used: self.fallback_used,
            fallback_reason: self.fallback_reason.clone(),
            gpu_device: self.hello.gpu_device.clone(),
            godot_version: self.hello.godot_version.clone(),
            window_size: self.hello.window_size,
            viewport_size: self.hello.viewport_size,
            artifacts_dir: self.artifacts_dir.clone(),
            session_mutated: self.session_mutated,
            bootstrap_warnings,
            uptime_ms: self.started_at.elapsed().as_millis() as u64,
        }
    }

    async fn drain_log_tasks(&mut self) {
        if let Some(task) = self.stdout_task.take() {
            if tokio::time::timeout(LOG_DRAIN_TIMEOUT, task).await.is_err() {
                // Task is already moved; timeout drops the JoinHandle without detaching panic.
            }
        }
        if let Some(task) = self.stderr_task.take() {
            let _ = tokio::time::timeout(LOG_DRAIN_TIMEOUT, task).await;
        }
    }

    fn format_crash_diagnostics(&self, context: &str) -> String {
        format_diagnostics_block(
            context,
            &self.launch_ctx.backend_name,
            &self.launch_ctx.effective_renderer,
            &self.logs,
            &self.backend.stderr_tail(),
        )
    }

    async fn shutdown(&mut self) -> Option<i32> {
        let _ = self
            .client
            .call("quit", json!({}), GRACEFUL_QUIT_RPC_TIMEOUT)
            .await;

        let mut exit_code = None;
        if let Some(mut child) = self.godot_child.take() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code();
                    let _ = child.terminate_group(Duration::from_millis(100)).await;
                }
                _ => match tokio::time::timeout(GRACEFUL_EXIT_WAIT_TIMEOUT, child.wait()).await {
                    Ok(Ok(status)) => {
                        exit_code = status.code();
                        let _ = child.terminate_group(Duration::from_millis(100)).await;
                    }
                    _ => {
                        if let Ok(code) = child.terminate_group(FORCE_KILL_GRACE).await {
                            exit_code = code;
                        }
                    }
                },
            }
        }

        self.drain_log_tasks().await;
        let _ = self.backend.stop().await;
        exit_code
    }
}

pub struct SessionManager {
    config: Option<AppConfig>,
    sessions: StdMutex<HashMap<String, Arc<AsyncMutex<ManagedSession>>>>,
}

impl std::fmt::Debug for SessionManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.sessions.lock().map(|m| m.len()).unwrap_or_default();
        f.debug_struct("SessionManager")
            .field("has_config", &self.config.is_some())
            .field("active_sessions", &count)
            .finish()
    }
}

impl SessionManager {
    pub fn new(config: Option<AppConfig>) -> Self {
        Self {
            config,
            sessions: StdMutex::new(HashMap::new()),
        }
    }

    pub async fn launch(&self, opts: LaunchOptions) -> Result<SessionInfo> {
        let project_path = validate_project_path(&opts.project_path)?;
        let env_godot = std::env::var("GODOT_RUNTIME_MCP_GODOT").ok();
        let godot_executable = resolve_godot_executable(
            opts.godot_executable.as_deref(),
            env_godot.as_deref(),
            self.config.as_ref(),
        )?;

        let session_id = format!("sess-{:08x}", rand::random::<u32>());
        let session_dir = SessionTempDir::create(&format!("godot-runtime-mcp-{session_id}-"))?;

        let bridge_script_path = session_dir.path().join("mcp_bridge.gd");
        std::fs::write(&bridge_script_path, BRIDGE_GD)?;

        let artifacts_dir = session_dir.path().join("artifacts");
        std::fs::create_dir_all(&artifacts_dir)?;

        let xdg_dirs = if opts.isolated_user_dir {
            Some(prepare_isolated_user_dirs(session_dir.path())?)
        } else {
            None
        };

        let mut launch_warnings = Vec::new();
        let launch_timeout_ms = resolve_launch_timeout_ms(&opts, self.config.as_ref());
        ensure_import_cache(
            &project_path,
            &godot_executable,
            opts.auto_import,
            Duration::from_millis(launch_timeout_ms.max(DEFAULT_LAUNCH_TIMEOUT_MS)),
            xdg_dirs.as_ref().and_then(|dirs| dirs.home.as_deref()),
            &mut launch_warnings,
        )
        .await?;

        let preferred_backend = self
            .config
            .as_ref()
            .map(|c| c.display.preferred_backend)
            .unwrap_or(BackendKind::Auto);
        let preferred_renderer = self
            .config
            .as_ref()
            .map(|c| c.display.preferred_renderer)
            .unwrap_or(RendererMode::Auto);
        let configured_gpu_index = opts
            .gpu_index
            .or_else(|| self.config.as_ref().and_then(|c| c.display.gpu_index));
        let max_fps = self
            .config
            .as_ref()
            .map(|c| c.display.max_fps)
            .unwrap_or(DEFAULT_MAX_FPS);
        let command_timeout = Duration::from_millis(
            self.config
                .as_ref()
                .map(|c| c.session.command_timeout_ms)
                .unwrap_or(DEFAULT_COMMAND_TIMEOUT_MS),
        );

        let attempts = expand_launch_attempts(
            plan_backend_attempts_with_preferred(
                preferred_backend,
                preferred_renderer,
                opts.renderer,
            )?,
            configured_gpu_index,
        );
        let allow_cascade = opts.renderer == RendererMode::Auto;
        let total_budget = Duration::from_millis(launch_timeout_ms);
        let total_deadline = tokio::time::Instant::now() + total_budget;

        let mut last_failure: Option<(McpError, String)> = None;
        let total_attempts = attempts.len();

        for (idx, attempt) in attempts.iter().copied().enumerate() {
            let now = tokio::time::Instant::now();
            if now >= total_deadline {
                break;
            }
            let remaining = total_deadline.saturating_duration_since(now);
            let remaining_attempts = (total_attempts - idx) as u32;
            let per_attempt_floor = Duration::from_millis(10_000);
            let attempt_timeout =
                remaining.min(per_attempt_floor.max(remaining / remaining_attempts.max(1)));

            let display_spec = DisplaySpec {
                width: opts.resolution.width,
                height: opts.resolution.height,
                renderer: attempt.renderer,
                gpu_index: attempt.gpu_index,
                session_dir: session_dir.path().to_path_buf(),
            };

            let mut backend = match create_backend(attempt.backend) {
                Ok(b) => b,
                Err(err) => {
                    let reason = format!(
                        "{} ({}) unavailable: {err}",
                        attempt.backend, attempt.renderer
                    );
                    if allow_cascade && idx + 1 < total_attempts {
                        last_failure = Some((err, reason));
                        continue;
                    }
                    return Err(err);
                }
            };

            let launch_ctx = match backend.start(&display_spec).await {
                Ok(ctx) => ctx,
                Err(err) => {
                    let _ = backend.stop().await;
                    let reason = format!(
                        "{} ({}) failed to start display backend: {err}",
                        attempt.backend, attempt.renderer
                    );
                    if allow_cascade && idx + 1 < total_attempts {
                        last_failure = Some((err, reason));
                        continue;
                    }
                    return Err(err);
                }
            };

            let listener = match BridgeListener::bind().await {
                Ok(l) => l,
                Err(err) => {
                    let _ = backend.stop().await;
                    return Err(err);
                }
            };

            let cmd_spec = build_godot_command_spec(
                &godot_executable,
                &project_path,
                &bridge_script_path,
                opts.resolution,
                max_fps,
                opts.locale.as_deref(),
                &opts.extra_args,
                listener.port(),
                listener.token(),
                opts.scene.as_deref(),
                xdg_dirs.as_ref(),
            );

            let mut godot_child = match backend.spawn_godot(&cmd_spec, &launch_ctx).await {
                Ok(child) => child,
                Err(err) => {
                    let _ = backend.stop().await;
                    return Err(err);
                }
            };

            let logs = LogBuffer::default();
            let mut stdout_task = godot_child
                .take_stdout()
                .map(|out| logs.spawn_pipe_reader(out, LogStream::Stdout));
            let mut stderr_task = godot_child
                .take_stderr()
                .map(|err| logs.spawn_pipe_reader(err, LogStream::Stderr));

            match await_hello_or_exit(
                listener,
                &mut godot_child,
                &mut backend,
                &logs,
                &mut stdout_task,
                &mut stderr_task,
                &launch_ctx,
                attempt_timeout,
            )
            .await
            {
                Ok((client, hello)) => {
                    let fallback_used = idx > 0;
                    let fallback_reason = if fallback_used {
                        last_failure.as_ref().map(|(_, r)| r.clone())
                    } else {
                        None
                    };

                    let managed = ManagedSession {
                        session_id: session_id.clone(),
                        project_path,
                        requested_scene: opts.scene,
                        godot_executable,
                        resolution: opts.resolution,
                        locale: opts.locale,
                        isolated_user_dir: opts.isolated_user_dir,
                        extra_args: opts.extra_args,
                        max_fps,
                        launch_timeout: total_budget,
                        command_timeout,
                        session_dir,
                        artifacts_dir,
                        bridge_script_path,
                        display_spec,
                        launch_ctx,
                        backend,
                        godot_child: Some(godot_child),
                        client,
                        logs,
                        stdout_task,
                        stderr_task,
                        launch_warnings,
                        hello,
                        fallback_used,
                        fallback_reason,
                        session_mutated: false,
                        started_at: Instant::now(),
                    };

                    let info = managed.to_info();
                    self.insert_session(session_id, managed);
                    return Ok(info);
                }
                Err(LaunchAttemptFailure::DisplayOrWsi { err, reason }) => {
                    let can_retry_same_renderer_gpu =
                        configured_gpu_index.is_none() && next_is_same_backend_gpu(&attempts, idx);
                    if (allow_cascade || can_retry_same_renderer_gpu) && idx + 1 < total_attempts {
                        last_failure = Some((err, reason));
                        continue;
                    }
                    return Err(err);
                }
                Err(LaunchAttemptFailure::ProjectOrEngineCrash(err)) => {
                    return Err(err);
                }
            }
        }

        if let Some((err, _)) = last_failure {
            Err(err)
        } else {
            Err(McpError::Timeout(format!(
                "timed out launching Godot session within {launch_timeout_ms}ms"
            )))
        }
    }

    pub async fn list_sessions(&self) -> Vec<SessionInfo> {
        let handles: Vec<(String, Arc<AsyncMutex<ManagedSession>>)> = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            let mut items: Vec<_> = map
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect();
            items.sort_by(|a, b| a.0.cmp(&b.0));
            items
        };

        let mut out = Vec::with_capacity(handles.len());
        for (_, arc) in handles {
            let session = arc.lock().await;
            out.push(session.to_info());
        }
        out
    }

    pub async fn reload(
        &self,
        session_id: Option<&str>,
        scene: Option<String>,
        hard_restart: bool,
    ) -> Result<SessionInfo> {
        let (id, arc) = self.resolve_session_handle(session_id)?;
        let mut guard = arc.lock().await;
        let session = &mut *guard;

        if !hard_restart {
            let params = match &scene {
                Some(s) => json!({ "scene": s }),
                None => json!({}),
            };

            let res = match session
                .client
                .call("reload_scene", params, session.command_timeout)
                .await
            {
                Ok(v) => v,
                Err(err @ McpError::BridgeRpc { .. }) => return Err(err),
                Err(err) => {
                    if let Some(crash_err) = check_or_handle_mid_session_failure(session, err).await
                    {
                        drop(guard);
                        self.remove_session_if_same(&id, &arc);
                        return Err(crash_err);
                    }
                    unreachable!();
                }
            };

            if let Some(s) = res.get("scene").and_then(Value::as_str) {
                session.hello.scene = s.to_string();
            } else if let Some(s) = &scene {
                session.hello.scene = s.clone();
            }
            if let Some([w, h]) = parse_u32_pair(res.get("window_size")) {
                session.hello.window_size = [w, h];
            }
            if let Some([w, h]) = parse_u32_pair(res.get("viewport_size")) {
                session.hello.viewport_size = [w, h];
            }
            if let Some(s) = scene {
                session.requested_scene = Some(s);
            }
            return Ok(session.to_info());
        }

        // Hard restart on the warm virtual display backend, resetting session_mutated = false.
        let _ = session
            .client
            .call("quit", json!({}), GRACEFUL_QUIT_RPC_TIMEOUT)
            .await;

        if let Some(mut child) = session.godot_child.take() {
            match tokio::time::timeout(GRACEFUL_EXIT_WAIT_TIMEOUT, child.wait()).await {
                Ok(Ok(_)) => {
                    let _ = child.terminate_group(Duration::from_millis(100)).await;
                }
                _ => {
                    let _ = child.terminate_group(FORCE_KILL_GRACE).await;
                }
            }
        }
        session.drain_log_tasks().await;

        match hard_restart_session(session, scene).await {
            Ok(info) => Ok(info),
            Err(err) => {
                let _ = session.backend.stop().await;
                drop(guard);
                self.remove_session_if_same(&id, &arc);
                Err(err)
            }
        }
    }

    pub async fn resize(
        &self,
        session_id: Option<&str>,
        width: u32,
        height: u32,
        settle_frames: u32,
    ) -> Result<Value> {
        let (id, arc) = self.resolve_session_handle(session_id)?;
        let mut guard = arc.lock().await;
        let session = &mut *guard;

        if let Some(status) = session
            .godot_child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
        {
            session.drain_log_tasks().await;
            let diag =
                session.format_crash_diagnostics(&format!("Godot exited unexpectedly ({status})"));
            let _ = session.backend.stop().await;
            drop(guard);
            self.remove_session_if_same(&id, &arc);
            return Err(McpError::ProcessCrashed(diag));
        }

        let params = json!({
            "width": width,
            "height": height,
            "settle_frames": settle_frames,
        });

        let mut res = match session
            .client
            .call("resize", params, session.command_timeout)
            .await
        {
            Ok(v) => v,
            Err(err @ McpError::BridgeRpc { .. }) => return Err(err),
            Err(err) => {
                if let Some(crash_err) = check_or_handle_mid_session_failure(session, err).await {
                    drop(guard);
                    self.remove_session_if_same(&id, &arc);
                    return Err(crash_err);
                }
                unreachable!();
            }
        };

        if let Some([actual_w, actual_h]) = parse_u32_pair(res.get("window_size")) {
            session.hello.window_size = [actual_w, actual_h];
            session.resolution = Resolution {
                width: actual_w,
                height: actual_h,
            };
        }
        if let Some([w, h]) = parse_u32_pair(res.get("viewport_size")) {
            session.hello.viewport_size = [w, h];
        }
        attach_evidence_class("resize", false, &mut res);
        Ok(res)
    }

    pub async fn stop(&self, session_id: Option<&str>, all: bool) -> Result<StopResult> {
        let targets = if all {
            self.drain_all_handles()
        } else {
            let (id, _) = self.resolve_session_handle(session_id)?;
            let removed = self.remove_session(&id);
            match removed {
                Some(arc) => vec![(id, arc)],
                None => return Err(McpError::SessionNotFound(id)),
            }
        };

        let mut stopped_sessions = Vec::with_capacity(targets.len());
        let mut exit_codes = BTreeMap::new();

        for (id, arc) in targets {
            let mut session = arc.lock().await;
            let exit_code = session.shutdown().await;
            stopped_sessions.push(id.clone());
            exit_codes.insert(id, exit_code);
        }

        Ok(StopResult {
            stopped_sessions,
            exit_codes,
        })
    }

    pub async fn call_bridge(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        mutates_state: bool,
    ) -> Result<(Value, bool)> {
        self.call_bridge_with_timeout(session_id, method, params, mutates_state, None)
            .await
    }

    pub async fn call_bridge_with_timeout(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        mutates_state: bool,
        timeout_override: Option<Duration>,
    ) -> Result<(Value, bool)> {
        let (id, arc) = self.resolve_session_handle(session_id)?;
        let mut guard = arc.lock().await;
        let session = &mut *guard;

        if let Some(status) = session
            .godot_child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
        {
            session.drain_log_tasks().await;
            let diag =
                session.format_crash_diagnostics(&format!("Godot exited unexpectedly ({status})"));
            let _ = session.backend.stop().await;
            drop(guard);
            self.remove_session_if_same(&id, &arc);
            return Err(McpError::ProcessCrashed(diag));
        }

        let rpc_timeout = timeout_override
            .map(|t| t.max(session.command_timeout))
            .unwrap_or(session.command_timeout);

        match session.client.call(method, params, rpc_timeout).await {
            Ok(mut result) => {
                if mutates_state {
                    session.session_mutated = true;
                }
                attach_evidence_class(method, mutates_state, &mut result);
                Ok((result, session.session_mutated))
            }
            Err(err @ McpError::BridgeRpc { .. }) => Err(err),
            Err(err) => {
                if let Some(crash_err) = check_or_handle_mid_session_failure(session, err).await {
                    drop(guard);
                    self.remove_session_if_same(&id, &arc);
                    return Err(crash_err);
                }
                unreachable!();
            }
        }
    }

    pub async fn get_logs(
        &self,
        session_id: Option<&str>,
        since_cursor: Option<u64>,
        level: &str,
        limit: usize,
    ) -> Result<LogQueryResult> {
        let (_, arc) = self.resolve_session_handle(session_id)?;
        let session = arc.lock().await;
        Ok(session.logs.read_since(since_cursor, level, limit))
    }

    pub async fn session_artifacts_dir(&self, session_id: Option<&str>) -> Result<PathBuf> {
        let (_, arc) = self.resolve_session_handle(session_id)?;
        let session = arc.lock().await;
        Ok(session.artifacts_dir.clone())
    }

    pub async fn shutdown_all(&self) {
        let _ = self.stop(None, true).await;
    }

    fn insert_session(&self, id: String, session: ManagedSession) {
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        map.insert(id, Arc::new(AsyncMutex::new(session)));
    }

    fn remove_session(&self, id: &str) -> Option<Arc<AsyncMutex<ManagedSession>>> {
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(id)
    }

    fn remove_session_if_same(&self, id: &str, expected: &Arc<AsyncMutex<ManagedSession>>) {
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = map.get(id) {
            if Arc::ptr_eq(current, expected) {
                map.remove(id);
            }
        }
    }

    fn drain_all_handles(&self) -> Vec<(String, Arc<AsyncMutex<ManagedSession>>)> {
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut items: Vec<_> = map.drain().collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }

    fn resolve_session_handle(
        &self,
        session_id: Option<&str>,
    ) -> Result<(String, Arc<AsyncMutex<ManagedSession>>)> {
        let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        resolve_session_in_map(&map, session_id)
    }
}

fn resolve_session_in_map<T>(
    map: &HashMap<String, Arc<T>>,
    session_id: Option<&str>,
) -> Result<(String, Arc<T>)> {
    if let Some(id) = session_id {
        return map
            .get(id)
            .map(|arc| (id.to_string(), Arc::clone(arc)))
            .ok_or_else(|| McpError::SessionNotFound(format!("no active session '{id}'")));
    }

    match map.len() {
        0 => Err(McpError::SessionNotFound("no active Godot sessions".into())),
        1 => {
            let (id, arc) = map.iter().next().expect("checked len == 1");
            Ok((id.clone(), Arc::clone(arc)))
        }
        _ => {
            let mut ids: Vec<&str> = map.keys().map(String::as_str).collect();
            ids.sort_unstable();
            Err(McpError::AmbiguousSession(format!(
                "multiple active sessions ({}); specify session_id",
                ids.join(", ")
            )))
        }
    }
}

enum LaunchAttemptFailure {
    DisplayOrWsi { err: McpError, reason: String },
    ProjectOrEngineCrash(McpError),
}

async fn hard_restart_session(
    session: &mut ManagedSession,
    scene: Option<String>,
) -> Result<SessionInfo> {
    if !session.backend.is_alive() {
        let new_ctx = session.backend.start(&session.display_spec).await?;
        session.launch_ctx = new_ctx;
    }

    if let Some(s) = scene {
        session.requested_scene = Some(s);
    }
    let target_scene = session
        .requested_scene
        .clone()
        .unwrap_or_else(|| session.hello.scene.clone());

    let xdg_dirs = if session.isolated_user_dir {
        Some(prepare_isolated_user_dirs(session.session_dir.path())?)
    } else {
        None
    };

    let listener = BridgeListener::bind().await?;
    let cmd_spec = build_godot_command_spec(
        &session.godot_executable,
        &session.project_path,
        &session.bridge_script_path,
        session.resolution,
        session.max_fps,
        session.locale.as_deref(),
        &session.extra_args,
        listener.port(),
        listener.token(),
        Some(target_scene.as_str()),
        xdg_dirs.as_ref(),
    );

    let mut godot_child = session
        .backend
        .spawn_godot(&cmd_spec, &session.launch_ctx)
        .await?;
    let mut stdout_task = godot_child
        .take_stdout()
        .map(|out| session.logs.spawn_pipe_reader(out, LogStream::Stdout));
    let mut stderr_task = godot_child
        .take_stderr()
        .map(|err| session.logs.spawn_pipe_reader(err, LogStream::Stderr));

    match await_hello_or_exit(
        listener,
        &mut godot_child,
        &mut session.backend,
        &session.logs,
        &mut stdout_task,
        &mut stderr_task,
        &session.launch_ctx,
        session.launch_timeout,
    )
    .await
    {
        Ok((client, hello)) => {
            session.godot_child = Some(godot_child);
            session.stdout_task = stdout_task;
            session.stderr_task = stderr_task;
            session.client = client;
            session.hello = hello;
            session.session_mutated = false;
            session.started_at = Instant::now();
            Ok(session.to_info())
        }
        Err(
            LaunchAttemptFailure::DisplayOrWsi { err, .. }
            | LaunchAttemptFailure::ProjectOrEngineCrash(err),
        ) => Err(err),
    }
}

fn attach_evidence_class(method: &str, mutates_state: bool, result: &mut Value) {
    let evidence_class = if mutates_state || method == "call" {
        "state_mutated"
    } else if matches!(
        method,
        "click" | "hover" | "type" | "key" | "scroll" | "drag"
    ) {
        "gui_input"
    } else if method == "inspect_3d" {
        "inspection_camera"
    } else {
        "observed"
    };
    if let Some(obj) = result.as_object_mut() {
        obj.entry("evidence_class")
            .or_insert_with(|| Value::String(evidence_class.to_string()));
    }
}

fn macos_renderer_matches(expected: &str, actual: &str) -> bool {
    matches!(
        (expected, actual),
        ("metal", "metal") | ("opengl3", "opengl3" | "opengl3_angle")
    )
}

#[allow(clippy::too_many_arguments)]
async fn await_hello_or_exit(
    listener: BridgeListener,
    godot_child: &mut ManagedChild,
    backend: &mut Box<dyn DisplayBackend>,
    logs: &LogBuffer,
    stdout_task: &mut Option<JoinHandle<()>>,
    stderr_task: &mut Option<JoinHandle<()>>,
    launch_ctx: &DisplayLaunchContext,
    timeout: Duration,
) -> std::result::Result<(BridgeClient, BridgeHello), LaunchAttemptFailure> {
    tokio::select! {
        hello_res = listener.accept_hello(timeout) => {
            match hello_res {
                Ok((client, hello)) => {
                    if launch_ctx.backend_name == BackendKind::MacosNative.as_str()
                        && !macos_renderer_matches(&launch_ctx.effective_renderer, &hello.rendering_driver)
                    {
                        let reason = format!(
                            "macOS requested '{}' but Godot started with renderer '{}'",
                            launch_ctx.effective_renderer, hello.rendering_driver,
                        );
                        drop(client);
                        let _ = godot_child.terminate_group(FORCE_KILL_GRACE).await;
                        drain_task(stdout_task).await;
                        drain_task(stderr_task).await;
                        let _ = backend.stop().await;
                        return Err(LaunchAttemptFailure::DisplayOrWsi {
                            err: McpError::DisplayBackend(reason.clone()),
                            reason,
                        });
                    }
                    Ok((client, hello))
                }
                Err(err) => {
                    let _ = godot_child.terminate_group(FORCE_KILL_GRACE).await;
                    drain_task(stdout_task).await;
                    drain_task(stderr_task).await;
                    let compositor_alive = backend.is_alive();
                    let compositor_stderr = backend.stderr_tail();
                    let _ = backend.stop().await;

                    let diag = format_diagnostics_block(
                        &format!("failed waiting for bridge/hello: {err}"),
                        &launch_ctx.backend_name,
                        &launch_ctx.effective_renderer,
                        logs,
                        &compositor_stderr,
                    );

                    if matches!(err, McpError::BridgeAuth(_)) {
                        Err(LaunchAttemptFailure::ProjectOrEngineCrash(
                            McpError::BridgeAuth(diag),
                        ))
                    } else if has_project_or_script_error(logs) {
                        Err(LaunchAttemptFailure::ProjectOrEngineCrash(
                            McpError::ProcessCrashed(diag),
                        ))
                    } else if !compositor_alive || is_wsi_or_display_failure(logs, &compositor_stderr)
                    {
                        Err(LaunchAttemptFailure::DisplayOrWsi {
                            reason: format!(
                                "{} ({}) display/WSI failure: {err}",
                                launch_ctx.backend_name, launch_ctx.effective_renderer
                            ),
                            err: McpError::DisplayBackend(diag),
                        })
                    } else {
                        Err(LaunchAttemptFailure::DisplayOrWsi {
                            reason: format!(
                                "{} ({}) timed out before bridge/hello: {err}",
                                launch_ctx.backend_name, launch_ctx.effective_renderer
                            ),
                            err: match err {
                                McpError::Timeout(_) => McpError::Timeout(diag),
                                _ => McpError::ProcessCrashed(diag),
                            },
                        })
                    }
                }
            }
        }
        wait_res = godot_child.wait() => {
            let _ = godot_child.terminate_group(Duration::from_millis(100)).await;
            drain_task(stdout_task).await;
            drain_task(stderr_task).await;
            let compositor_alive = backend.is_alive();
            let compositor_stderr = backend.stderr_tail();
            let _ = backend.stop().await;

            let status_desc = match wait_res {
                Ok(status) => status.to_string(),
                Err(err) => format!("wait error: {err}"),
            };

            let diag = format_diagnostics_block(
                &format!("Godot exited during startup ({status_desc})"),
                &launch_ctx.backend_name,
                &launch_ctx.effective_renderer,
                logs,
                &compositor_stderr,
            );

            if (!compositor_alive || is_wsi_or_display_failure(logs, &compositor_stderr))
                && !has_project_or_script_error(logs)
            {
                Err(LaunchAttemptFailure::DisplayOrWsi {
                    reason: format!(
                        "{} ({}) hit WSI/display failure ({status_desc})",
                        launch_ctx.backend_name, launch_ctx.effective_renderer
                    ),
                    err: McpError::DisplayBackend(diag),
                })
            } else {
                Err(LaunchAttemptFailure::ProjectOrEngineCrash(
                    McpError::ProcessCrashed(diag),
                ))
            }
        }
    }
}

async fn check_or_handle_mid_session_failure(
    session: &mut ManagedSession,
    err: McpError,
) -> Option<McpError> {
    let exit_desc = if let Some(child) = session.godot_child.as_mut() {
        match child.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => {
                let _ = child.terminate_group(FORCE_KILL_GRACE).await;
                None
            }
        }
    } else {
        None
    };

    session.drain_log_tasks().await;
    let context = match exit_desc {
        Some(ref status) => {
            format!("Godot exited mid-session ({status}) during bridge call: {err}")
        }
        None => format!("bridge call failed: {err}"),
    };
    let diag = session.format_crash_diagnostics(&context);
    let _ = session.backend.stop().await;

    Some(match err {
        McpError::Timeout(_) if exit_desc.is_none() => McpError::Timeout(diag),
        McpError::BridgeDisconnected(_) if exit_desc.is_none() => {
            McpError::BridgeDisconnected(diag)
        }
        _ => McpError::ProcessCrashed(diag),
    })
}

async fn drain_task(task_opt: &mut Option<JoinHandle<()>>) {
    if let Some(task) = task_opt.take() {
        let _ = tokio::time::timeout(LOG_DRAIN_TIMEOUT, task).await;
    }
}

fn validate_project_path(project_path: &Path) -> Result<PathBuf> {
    if !project_path.is_dir() {
        return Err(McpError::Config(format!(
            "project_path is not a directory: {}",
            project_path.display()
        )));
    }
    let project_godot = project_path.join("project.godot");
    if !project_godot.exists() {
        return Err(McpError::Config(format!(
            "missing project.godot in project_path: {}",
            project_path.display()
        )));
    }
    Ok(std::fs::canonicalize(project_path).unwrap_or_else(|_| project_path.to_path_buf()))
}

fn resolve_launch_timeout_ms(opts: &LaunchOptions, config: Option<&AppConfig>) -> u64 {
    if opts.launch_timeout_ms > 0 {
        opts.launch_timeout_ms
    } else {
        config
            .map(|c| c.session.launch_timeout_ms)
            .unwrap_or(DEFAULT_LAUNCH_TIMEOUT_MS)
    }
}

async fn ensure_import_cache(
    project_path: &Path,
    godot_executable: &Path,
    auto_import: bool,
    timeout: Duration,
    isolated_home: Option<&Path>,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let dot_godot = project_path.join(".godot");
    if dot_godot.exists() {
        return Ok(());
    }

    if !auto_import {
        warnings.push(format!(
            "Project '{}' is missing .godot/ import cache; run '{} --headless --path {} --editor --import' or pass auto_import: true if resources fail to load.",
            project_path.display(),
            godot_executable.display(),
            project_path.display()
        ));
        return Ok(());
    }

    let lock_path = import_lock_path(project_path);
    let lock_file = tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        file.lock_exclusive()?;
        Ok(file)
    })
    .await
    .map_err(|e| McpError::Io(std::io::Error::other(e.to_string())))??;

    // Another concurrent launcher may have finished importing while we waited on the lock.
    if dot_godot.exists() {
        let _ = lock_file.unlock();
        return Ok(());
    }

    let mut cmd = tokio::process::Command::new(godot_executable);
    cmd.arg("--headless")
        .arg("--path")
        .arg(project_path)
        .arg("--editor")
        .arg("--import")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in host_display_env_remove() {
        cmd.env_remove(var);
    }

    if let Some(home) = isolated_home {
        cmd.env("HOME", home);
    }

    let mut child = ManagedChild::spawn_isolated(cmd)?;
    let logs = LogBuffer::default();
    let mut stdout_task = child
        .take_stdout()
        .map(|out| logs.spawn_pipe_reader(out, LogStream::Stdout));
    let mut stderr_task = child
        .take_stderr()
        .map(|err| logs.spawn_pipe_reader(err, LogStream::Stderr));

    let wait_outcome = tokio::time::timeout(timeout, child.wait()).await;
    let res = match wait_outcome {
        Ok(Ok(status)) => {
            let _ = child.terminate_group(Duration::from_millis(100)).await;
            drain_task(&mut stdout_task).await;
            drain_task(&mut stderr_task).await;
            if status.success() {
                Ok(())
            } else {
                Err(McpError::ProcessCrashed(format!(
                    "Godot auto-import failed ({status}):\n{}",
                    format_tail_lines(&logs.tail(CRASH_LOG_TAIL_LINES))
                )))
            }
        }
        Ok(Err(err)) => {
            let _ = child.terminate_group(FORCE_KILL_GRACE).await;
            drain_task(&mut stdout_task).await;
            drain_task(&mut stderr_task).await;
            Err(err)
        }
        Err(_) => {
            let _ = child.terminate_group(FORCE_KILL_GRACE).await;
            drain_task(&mut stdout_task).await;
            drain_task(&mut stderr_task).await;
            Err(McpError::Timeout(format!(
                "Godot auto-import timed out after {}ms:\n{}",
                timeout.as_millis(),
                format_tail_lines(&logs.tail(CRASH_LOG_TAIL_LINES))
            )))
        }
    };

    let _ = lock_file.unlock();
    res
}

fn import_lock_path(project_path: &Path) -> PathBuf {
    let hash = fnv1a_64(project_path.to_string_lossy().as_bytes());
    std::env::temp_dir().join(format!("godot-runtime-mcp-import-{hash:016x}.lock"))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct IsolatedUserDirs {
    data: PathBuf,
    config: PathBuf,
    cache: PathBuf,
    home: Option<PathBuf>,
}

fn prepare_isolated_user_dirs(session_dir: &Path) -> Result<IsolatedUserDirs> {
    let base = session_dir.join("xdg");
    let data = base.join("data");
    let config = base.join("config");
    let cache = base.join("cache");
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&config)?;
    std::fs::create_dir_all(&cache)?;
    #[cfg(target_os = "macos")]
    let home = {
        let dir = base.join("home");
        std::fs::create_dir_all(dir.join("Library/Application Support/Godot"))?;
        std::fs::create_dir_all(dir.join("Library/Caches/Godot"))?;
        Some(dir)
    };
    #[cfg(not(target_os = "macos"))]
    let home = None;
    Ok(IsolatedUserDirs {
        data,
        config,
        cache,
        home,
    })
}

fn expand_launch_attempts(
    base: Vec<BackendAttempt>,
    configured_gpu_index: Option<u32>,
) -> Vec<LaunchAttempt> {
    let mut out = Vec::new();
    for attempt in base {
        if configured_gpu_index.is_none()
            && attempt.backend == BackendKind::LinuxWestonGl
            && attempt.renderer == RendererMode::Vulkan
        {
            out.push(LaunchAttempt {
                backend: attempt.backend,
                renderer: attempt.renderer,
                gpu_index: None,
            });
            out.push(LaunchAttempt {
                backend: attempt.backend,
                renderer: attempt.renderer,
                gpu_index: Some(0),
            });
        } else {
            out.push(LaunchAttempt {
                backend: attempt.backend,
                renderer: attempt.renderer,
                gpu_index: configured_gpu_index,
            });
        }
    }
    out
}

fn next_is_same_backend_gpu(attempts: &[LaunchAttempt], idx: usize) -> bool {
    let Some(cur) = attempts.get(idx) else {
        return false;
    };
    let Some(next) = attempts.get(idx + 1) else {
        return false;
    };
    cur.backend == next.backend && cur.renderer == next.renderer && cur.gpu_index != next.gpu_index
}

#[allow(clippy::too_many_arguments)]
fn build_godot_command_spec(
    godot_executable: &Path,
    project_path: &Path,
    bridge_script_path: &Path,
    resolution: Resolution,
    max_fps: u32,
    locale: Option<&str>,
    extra_args: &[String],
    port: u16,
    token: &str,
    scene: Option<&str>,
    xdg_dirs: Option<&IsolatedUserDirs>,
) -> GodotCommandSpec {
    let mut args = vec![
        "--path".to_string(),
        project_path.to_string_lossy().into_owned(),
        "--script".to_string(),
        bridge_script_path.to_string_lossy().into_owned(),
        "--resolution".to_string(),
        resolution.to_string(),
        "--single-window".to_string(),
        "--audio-driver".to_string(),
        "Dummy".to_string(),
        "--accessibility-driver".to_string(),
        "dummy".to_string(),
        "--max-fps".to_string(),
        max_fps.to_string(),
    ];

    if let Some(loc) = locale.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--language".to_string());
        args.push(loc.to_string());
    }
    args.extend(extra_args.iter().cloned());

    let mut env_vars = vec![
        ("GODOT_RUNTIME_MCP_PORT".to_string(), port.to_string()),
        ("GODOT_RUNTIME_MCP_TOKEN".to_string(), token.to_string()),
        (
            "GODOT_RUNTIME_MCP_PARENT_PID".into(),
            std::process::id().to_string(),
        ),
    ];
    if let Some(sc) = scene.map(str::trim).filter(|s| !s.is_empty()) {
        env_vars.push(("GODOT_RUNTIME_MCP_SCENE".to_string(), sc.to_string()));
    }
    if let Some(dirs) = xdg_dirs {
        let data_s = dirs.data.to_string_lossy().into_owned();
        let config_s = dirs.config.to_string_lossy().into_owned();
        let cache_s = dirs.cache.to_string_lossy().into_owned();
        env_vars.push(("XDG_DATA_HOME".to_string(), data_s.clone()));
        env_vars.push(("XDG_CONFIG_HOME".to_string(), config_s));
        env_vars.push(("XDG_CACHE_HOME".to_string(), cache_s));
        if let Some(home) = &dirs.home {
            env_vars.push(("HOME".into(), home.to_string_lossy().into_owned()));
        }
        #[cfg(windows)]
        {
            env_vars.push(("APPDATA".to_string(), data_s.clone()));
            env_vars.push(("LOCALAPPDATA".to_string(), data_s));
        }
    }

    GodotCommandSpec {
        executable: godot_executable.to_path_buf(),
        args,
        env_vars,
        env_remove: Vec::new(),
        cwd: Some(project_path.to_path_buf()),
    }
}

fn is_wsi_or_display_failure(logs: &LogBuffer, compositor_stderr: &str) -> bool {
    let entries = logs.tail(CRASH_LOG_TAIL_LINES);
    let mut combined = String::new();
    for entry in &entries {
        combined.push_str(&entry.text);
        combined.push('\n');
    }
    is_wsi_or_display_text(&combined, compositor_stderr)
}

fn is_wsi_or_display_text(godot_logs: &str, compositor_stderr: &str) -> bool {
    let lower = godot_logs.to_ascii_lowercase();
    let comp_lower = compositor_stderr.to_ascii_lowercase();

    let wsi_markers = [
        "vk_error_surface_lost_khr",
        "couldn't get vulkan surface",
        "failed to create vulkan",
        "failed to initialize vulkan",
        "error creating vulkan",
        "unable to create vulkan",
        "failed to create egl",
        "failed to initialize egl",
        "could not initialize metal",
        "failed to initialize metal",
        "metal is not supported",
        "failed to create wayland",
        "could not connect to wayland",
        "couldn't connect to wayland",
        "can't open display",
        "unable to open display",
        "couldn't open display",
        "unable to initialize displayserver",
        "failed to initialize displayserver",
    ];
    if wsi_markers.iter().any(|m| lower.contains(m)) {
        return true;
    }

    comp_lower.contains("fatal:") || comp_lower.contains("failed to initialize")
}

fn has_project_or_script_error(logs: &LogBuffer) -> bool {
    let entries = logs.tail(CRASH_LOG_TAIL_LINES);
    let mut combined = String::new();
    for entry in &entries {
        combined.push_str(&entry.text);
        combined.push('\n');
    }
    has_project_or_script_text(&combined)
}

fn has_project_or_script_text(godot_logs: &str) -> bool {
    let lower = godot_logs.to_ascii_lowercase();
    let markers = [
        "script error",
        "parse error",
        "cannot load",
        "failed to load scene",
        "failed to instantiate scene",
        "no scene specified",
        "cannot open file",
    ];
    markers.iter().any(|m| lower.contains(m))
}

fn format_tail_lines(entries: &[LogEntry]) -> String {
    if entries.is_empty() {
        return "<no output>".to_string();
    }
    entries
        .iter()
        .map(|e| format!("[{:?}] {}", e.stream, e.text))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_diagnostics_block(
    context: &str,
    backend: &str,
    renderer: &str,
    logs: &LogBuffer,
    compositor_stderr: &str,
) -> String {
    let godot_tail = format_tail_lines(&logs.tail(CRASH_LOG_TAIL_LINES));
    let comp_tail_lines: Vec<&str> = compositor_stderr.lines().collect();
    let comp_skip = comp_tail_lines.len().saturating_sub(CRASH_LOG_TAIL_LINES);
    let comp_tail = if comp_tail_lines.is_empty() {
        "<empty>".to_string()
    } else {
        comp_tail_lines[comp_skip..].join("\n")
    };

    format!(
        "{context} [backend={backend}, renderer={renderer}]\n--- Godot logs (last {CRASH_LOG_TAIL_LINES} lines) ---\n{godot_tail}\n--- Display compositor stderr ---\n{comp_tail}"
    )
}

fn parse_u32_pair(val: Option<&Value>) -> Option<[u32; 2]> {
    let arr = val?.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    let w = arr[0].as_u64()? as u32;
    let h = arr[1].as_u64()? as u32;
    Some([w, h])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_macos_hello_rejects_implicit_renderer_downgrades() {
        assert!(macos_renderer_matches("metal", "metal"));
        assert!(macos_renderer_matches("opengl3", "opengl3"));
        assert!(macos_renderer_matches("opengl3", "opengl3_angle"));
        assert!(!macos_renderer_matches("metal", "vulkan"));
        assert!(!macos_renderer_matches("metal", "opengl3"));
        assert!(!macos_renderer_matches("opengl3", "metal"));
        assert!(!macos_renderer_matches("vulkan", "vulkan"));
    }

    #[test]
    fn test_godot_command_sets_parent_pid_and_optional_home() {
        let spec = |dirs: Option<&IsolatedUserDirs>| {
            build_godot_command_spec(
                Path::new("godot"),
                Path::new("/project"),
                Path::new("/bridge.gd"),
                Resolution::default(),
                60,
                None,
                &[],
                1234,
                "token",
                None,
                dirs,
            )
        };
        let plain = spec(None);
        assert!(plain.env_vars.contains(&(
            "GODOT_RUNTIME_MCP_PARENT_PID".into(),
            std::process::id().to_string()
        )));
        let mut dirs = IsolatedUserDirs {
            data: "/data".into(),
            config: "/config".into(),
            cache: "/cache".into(),
            home: None,
        };
        let env = spec(Some(&dirs)).env_vars;
        assert!(!env.iter().any(|(key, _)| key == "HOME"));
        for (key, value) in [
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CONFIG_HOME", "/config"),
            ("XDG_CACHE_HOME", "/cache"),
        ] {
            assert!(env.contains(&(key.into(), value.into())));
        }
        dirs.home = Some("/session/home".into());
        assert!(spec(Some(&dirs))
            .env_vars
            .contains(&("HOME".into(), "/session/home".into())));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_prepare_isolated_user_dirs_creates_macos_library_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = prepare_isolated_user_dirs(dir.path())
            .unwrap()
            .home
            .unwrap();
        assert_eq!(home, dir.path().join("xdg/home"));
        assert!(home.join("Library/Application Support/Godot").is_dir());
        assert!(home.join("Library/Caches/Godot").is_dir());
    }

    #[test]
    fn test_resolve_session_in_map_handles_empty_single_and_multiple() {
        let mut map: HashMap<String, Arc<u8>> = HashMap::new();
        assert!(matches!(
            resolve_session_in_map(&map, None),
            Err(McpError::SessionNotFound(_))
        ));
        assert!(matches!(
            resolve_session_in_map(&map, Some("s1")),
            Err(McpError::SessionNotFound(_))
        ));

        map.insert("s1".into(), Arc::new(1));
        let (id, _) = resolve_session_in_map(&map, None).unwrap();
        assert_eq!(id, "s1");

        map.insert("s2".into(), Arc::new(2));
        match resolve_session_in_map(&map, None) {
            Err(McpError::AmbiguousSession(msg)) => {
                assert!(msg.contains("s1") && msg.contains("s2"));
            }
            other => panic!("expected AmbiguousSession, got {other:?}"),
        }

        let (id2, _) = resolve_session_in_map(&map, Some("s2")).unwrap();
        assert_eq!(id2, "s2");
    }

    #[test]
    fn test_wsi_vs_project_crash_classification() {
        assert!(is_wsi_or_display_text(
            "ERROR: VK_ERROR_SURFACE_LOST_KHR while creating swapchain",
            ""
        ));
        assert!(is_wsi_or_display_text(
            "ERROR: Couldn't get Vulkan surface",
            ""
        ));
        assert!(!is_wsi_or_display_text(
            "ERROR: Failed to load scene resource: res://scenes/does_not_exist.tscn",
            ""
        ));
        assert!(!is_wsi_or_display_text(
            "SCRIPT ERROR: Invalid call on DisplayServer in user script",
            ""
        ));
        assert!(has_project_or_script_text(
            "ERROR: Failed to load scene resource: res://scenes/does_not_exist.tscn"
        ));
        assert!(has_project_or_script_text(
            "SCRIPT ERROR: Parse Error: Unexpected token"
        ));
    }

    #[test]
    fn test_attach_evidence_class_tags_results() {
        let mut click_val = json!({ "resolved_node_path": "/root/Main/Btn" });
        attach_evidence_class("click", false, &mut click_val);
        assert_eq!(click_val["evidence_class"], "gui_input");

        let mut hover_val = json!({ "resolved_node_path": "/root/Main/Btn" });
        attach_evidence_class("hover", false, &mut hover_val);
        assert_eq!(hover_val["evidence_class"], "gui_input");

        let mut tree_val = json!({ "tree": {} });
        attach_evidence_class("get_ui_tree", false, &mut tree_val);
        assert_eq!(tree_val["evidence_class"], "observed");

        let mut call_val = json!({ "result": null });
        attach_evidence_class("call", true, &mut call_val);
        assert_eq!(call_val["evidence_class"], "state_mutated");

        let mut inspect_val = json!({ "path": "/tmp/inspect.png" });
        attach_evidence_class("inspect_3d", false, &mut inspect_val);
        assert_eq!(inspect_val["evidence_class"], "inspection_camera");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_expand_launch_attempts_adds_gpu_zero_only_when_unset() {
        let base = plan_backend_attempts_with_preferred(
            BackendKind::Auto,
            RendererMode::Auto,
            RendererMode::Auto,
        );
        let base = base.unwrap();
        let expanded = expand_launch_attempts(base.clone(), None);
        assert_eq!(expanded[0].gpu_index, None);
        assert_eq!(expanded[1].backend, BackendKind::LinuxWestonGl);
        assert_eq!(expanded[1].renderer, RendererMode::Vulkan);
        assert_eq!(expanded[1].gpu_index, Some(0));

        let pinned = expand_launch_attempts(base, Some(1));
        assert!(pinned.iter().all(|a| a.gpu_index == Some(1)));
    }

    #[test]
    fn test_validate_project_path_requires_project_godot() {
        let dir = TempDir::new().unwrap();
        assert!(matches!(
            validate_project_path(dir.path()),
            Err(McpError::Config(_))
        ));
        std::fs::write(dir.path().join("project.godot"), b"config_version=5\n").unwrap();
        assert!(validate_project_path(dir.path()).is_ok());
    }

    #[test]
    fn test_import_lock_path_is_deterministic() {
        let p = Path::new("/tmp/some/godot/project");
        assert_eq!(import_lock_path(p), import_lock_path(p));
        assert_ne!(
            import_lock_path(p),
            import_lock_path(Path::new("/tmp/other/project"))
        );
    }
}
