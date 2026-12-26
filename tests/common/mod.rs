#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

pub fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_godot-runtime-mcp")
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

pub fn binary_in_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        let binary = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        std::env::split_paths(&path).any(|dir| is_executable(&dir.join(&binary)))
    })
}

pub fn host_godot_executable() -> Option<PathBuf> {
    godot_runtime_mcp::resolve_godot_executable(
        None,
        std::env::var("GODOT_RUNTIME_MCP_GODOT").ok().as_deref(),
        None,
    )
    .ok()
}

pub fn require_or_skip(reason: &str) -> bool {
    assert_ne!(
        std::env::var("GODOT_RUNTIME_MCP_REQUIRE_INTEGRATION").as_deref(),
        Ok("1"),
        "integration prerequisite missing: {reason}"
    );
    eprintln!("skipping: {reason}");
    false
}

pub fn display_available() -> bool {
    if cfg!(target_os = "linux") {
        binary_in_path("weston") || binary_in_path("Xvfb")
    } else if cfg!(target_os = "macos") {
        Command::new("launchctl")
            .arg("managername")
            .output()
            .is_ok_and(|output| {
                output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "Aqua"
            })
    } else {
        false
    }
}

pub fn require_live_environment(test: &str) -> bool {
    if host_godot_executable().is_none() {
        return require_or_skip(&format!("{test}: Godot 4 executable missing"));
    }
    if !display_available() {
        return require_or_skip(&format!(
            "{test}: requires Weston/Xvfb on Linux or an Aqua GUI session on macOS"
        ));
    }
    true
}

pub fn require_ffmpeg(test: &str) -> bool {
    let available = match std::env::var_os("GODOT_RUNTIME_MCP_FFMPEG") {
        Some(path) => is_executable(Path::new(&path)),
        None => binary_in_path("ffmpeg"),
    };
    available || require_or_skip(&format!("{test}: FFmpeg executable missing"))
}

pub fn fixture_project_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sample_ui")
}

pub fn assert_valid_non_black_png(path: &Path, expected_dims: Option<(u32, u32)>) -> (u32, u32) {
    let file = std::fs::File::open(path).expect("screenshot PNG should exist");
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("valid PNG frame");

    if let Some((ew, eh)) = expected_dims {
        assert_eq!(
            (info.width, info.height),
            (ew, eh),
            "unexpected PNG dimensions for {}",
            path.display()
        );
    } else {
        assert!(info.width > 0 && info.height > 0);
    }

    let bytes = &buf[..info.buffer_size()];
    let bpp = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        other => panic!("unexpected PNG color type: {other:?}"),
    };
    let has_non_black = bytes.chunks_exact(bpp).any(|px| match bpp {
        1 | 2 => px[0] > 0,
        3 | 4 => px[0] > 0 || px[1] > 0 || px[2] > 0,
        _ => false,
    });
    assert!(has_non_black, "PNG {} was completely black", path.display());
    (info.width, info.height)
}

pub fn serve_command(home: &Path) -> Command {
    let mut command = Command::new(bin_path());
    command
        .arg("serve")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("APPDATA", home);
    command
}

pub fn test_serve_config_path(home: &Path) -> PathBuf {
    let config_dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.to_owned()
    };
    config_dir.join("godot-runtime-mcp/config.toml")
}

pub struct McpTestClient {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<String>,
    _config_dir: TempDir,
}

impl McpTestClient {
    pub fn spawn() -> Self {
        let config_dir = TempDir::new().expect("create temp config dir");
        let mut child = serve_command(config_dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn godot-runtime-mcp serve");

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout: ChildStdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            child,
            stdin: Some(stdin),
            rx,
            _config_dir: config_dir,
        }
    }

    pub fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{line}").expect("write line to stdin");
        stdin.flush().expect("flush stdin");
    }

    pub fn send_json(&mut self, msg: &Value) {
        let serialized = serde_json::to_string(msg).expect("serialize JSON-RPC message");
        self.send_raw(&serialized);
    }

    pub fn recv_json(&self, timeout: Duration) -> Value {
        let line = self
            .rx
            .recv_timeout(timeout)
            .expect("expected JSON-RPC response on stdout before timeout");
        serde_json::from_str(&line).unwrap_or_else(|e| {
            panic!("stdout line was not valid JSON-RPC ({e}): {line:?}");
        })
    }

    #[cfg(target_os = "macos")]
    pub fn kill_supervisor(&mut self) {
        self.child.kill().expect("send SIGKILL to serve");
        self.child.wait().expect("reap serve");
    }

    pub fn drop_stdin(&mut self) {
        drop(self.stdin.take());
    }

    pub fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait().expect("try_wait child") {
                Some(status) => return status,
                None => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        panic!("serve process did not exit within {timeout:?}");
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

impl Drop for McpTestClient {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
pub fn assert_pid_dead(pid: u32, timeout: Duration) {
    let raw_pid = pid as i32;
    assert!(raw_pid > 0, "expected positive pid");
    let deadline = Instant::now() + timeout;
    loop {
        // Safety: signal 0 probes process existence without sending a signal.
        let pid_rc = unsafe { libc::kill(raw_pid, 0) };
        let pid_err = std::io::Error::last_os_error().raw_os_error();
        // Safety: signal 0 probes process group existence without sending a signal.
        let pgid_rc = unsafe { libc::kill(-raw_pid, 0) };
        let pgid_err = std::io::Error::last_os_error().raw_os_error();

        if pid_rc == -1
            && pid_err == Some(libc::ESRCH)
            && pgid_rc == -1
            && pgid_err == Some(libc::ESRCH)
        {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "Godot process/group {raw_pid} still alive (pid_rc={pid_rc}, pid_err={pid_err:?}, pgid_rc={pgid_rc}, pgid_err={pgid_err:?})"
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
