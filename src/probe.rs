use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{
    AppConfig, BackendKind, DisplayConfig, GodotConfig, RendererMode, Resolution, SessionConfig,
};
use crate::error::{McpError, Result};
use crate::session::{LaunchOptions, SessionManager};

const PROBE_WIDTH: u32 = 640;
const PROBE_HEIGHT: u32 = 360;
const PROBE_LAUNCH_TIMEOUT_MS: u64 = 15_000;
const PROBE_COMMAND_TIMEOUT_MS: u64 = 10_000;

#[cfg(any(target_os = "macos", test))]
const MACOS_PROBE_CANDIDATES: [(BackendKind, RendererMode); 2] = [
    (BackendKind::MacosNative, RendererMode::Metal),
    (BackendKind::MacosNative, RendererMode::Opengl3),
];

pub const PROBE_PROJECT_GODOT: &str = r#"config_version=5

[application]

config/name="GodotRuntimeMcpProbe"
run/main_scene="res://probe.tscn"

[display]

window/size/viewport_width=640
window/size/viewport_height=360
"#;

pub const PROBE_SCENE_TSCN: &str = r#"[gd_scene format=3]

[node name="ProbeRoot" type="Control"]
layout_mode = 3
anchors_preset = 15
anchor_right = 1.0
anchor_bottom = 1.0
grow_horizontal = 2
grow_vertical = 2

[node name="Background" type="ColorRect" parent="."]
layout_mode = 1
anchors_preset = 15
anchor_right = 1.0
anchor_bottom = 1.0
grow_horizontal = 2
grow_vertical = 2
color = Color(0.2, 0.5, 0.8, 1)

[node name="ProbeLabel" type="Label" parent="."]
layout_mode = 0
offset_left = 24.0
offset_top = 24.0
offset_right = 200.0
offset_bottom = 60.0
text = "probe"
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeCandidateResult {
    pub backend: BackendKind,
    pub renderer: RendererMode,
    pub gpu_index: Option<u32>,
    pub success: bool,
    pub elapsed_ms: u64,
    pub gpu_device: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeReport {
    pub recommended: Option<ProbeCandidateResult>,
    pub results: Vec<ProbeCandidateResult>,
}

struct ProbeTempDir {
    path: PathBuf,
}

impl ProbeTempDir {
    fn create() -> Result<Self> {
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let candidate = base.join(format!(
                "godot-runtime-mcp-probe-{:08x}",
                rand::random::<u32>()
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(McpError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique probe temp directory",
        )))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ProbeTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn materialize_probe_fixture(dir: &Path) -> Result<PathBuf> {
    let project_dir = dir.join("project");
    std::fs::create_dir_all(&project_dir)?;
    std::fs::write(project_dir.join("project.godot"), PROBE_PROJECT_GODOT)?;
    std::fs::write(project_dir.join("probe.tscn"), PROBE_SCENE_TSCN)?;
    Ok(project_dir)
}

pub async fn run_smoke_probe(godot_executable: &Path, test_all: bool) -> ProbeReport {
    let temp_dir = match ProbeTempDir::create() {
        Ok(d) => d,
        Err(err) => {
            return ProbeReport {
                recommended: None,
                results: vec![ProbeCandidateResult {
                    backend: BackendKind::Auto,
                    renderer: RendererMode::Auto,
                    gpu_index: None,
                    success: false,
                    elapsed_ms: 0,
                    gpu_device: None,
                    error: Some(format!("failed to create probe temp dir: {err}")),
                }],
            };
        }
    };

    let project_dir = match materialize_probe_fixture(temp_dir.path()) {
        Ok(p) => p,
        Err(err) => {
            return ProbeReport {
                recommended: None,
                results: vec![ProbeCandidateResult {
                    backend: BackendKind::Auto,
                    renderer: RendererMode::Auto,
                    gpu_index: None,
                    success: false,
                    elapsed_ms: 0,
                    gpu_device: None,
                    error: Some(format!("failed to write probe fixture: {err}")),
                }],
            };
        }
    };

    let mut results = Vec::new();
    let mut shot_seq = 0usize;

    #[cfg(target_os = "linux")]
    {
        let (res, is_wsi) = run_candidate(
            godot_executable,
            &project_dir,
            temp_dir.path(),
            &mut shot_seq,
            BackendKind::LinuxWestonGl,
            RendererMode::Vulkan,
            None,
        )
        .await;
        let first_passed = res.success;
        results.push(res);

        if first_passed && !test_all {
            return finalize_report(results);
        }

        if !first_passed && is_wsi {
            let (res0, is_wsi0) = run_candidate(
                godot_executable,
                &project_dir,
                temp_dir.path(),
                &mut shot_seq,
                BackendKind::LinuxWestonGl,
                RendererMode::Vulkan,
                Some(0),
            )
            .await;
            let passed0 = res0.success;
            results.push(res0);
            if passed0 && !test_all {
                return finalize_report(results);
            }

            if !passed0 && is_wsi0 || test_all {
                let (res1, _) = run_candidate(
                    godot_executable,
                    &project_dir,
                    temp_dir.path(),
                    &mut shot_seq,
                    BackendKind::LinuxWestonGl,
                    RendererMode::Vulkan,
                    Some(1),
                )
                .await;
                let passed1 = res1.success;
                results.push(res1);
                if passed1 && !test_all {
                    return finalize_report(results);
                }
            }
        }

        let remaining = [
            (BackendKind::LinuxWestonGl, RendererMode::Opengl3),
            (BackendKind::LinuxXvfb, RendererMode::SoftwareGl),
            (BackendKind::LinuxXvfb, RendererMode::SoftwareVulkan),
        ];

        for (backend, renderer) in remaining {
            let (res, _) = run_candidate(
                godot_executable,
                &project_dir,
                temp_dir.path(),
                &mut shot_seq,
                backend,
                renderer,
                None,
            )
            .await;
            let passed = res.success;
            results.push(res);
            if passed && !test_all {
                break;
            }
        }
    }

    #[cfg(windows)]
    {
        for renderer in [RendererMode::Vulkan, RendererMode::Opengl3] {
            let (res, _) = run_candidate(
                godot_executable,
                &project_dir,
                temp_dir.path(),
                &mut shot_seq,
                BackendKind::Win32Desktop,
                renderer,
                None,
            )
            .await;
            let passed = res.success;
            results.push(res);
            if passed && !test_all {
                break;
            }
        }
    }

    #[cfg(target_os = "macos")]
    for (backend, renderer) in MACOS_PROBE_CANDIDATES {
        let (result, _) = run_candidate(
            godot_executable,
            &project_dir,
            temp_dir.path(),
            &mut shot_seq,
            backend,
            renderer,
            None,
        )
        .await;
        let passed = result.success;
        results.push(result);
        if passed && !test_all {
            break;
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let (res, _) = run_candidate(
            godot_executable,
            &project_dir,
            temp_dir.path(),
            &mut shot_seq,
            BackendKind::Auto,
            RendererMode::Auto,
            None,
        )
        .await;
        results.push(res);
    }

    finalize_report(results)
}

fn finalize_report(results: Vec<ProbeCandidateResult>) -> ProbeReport {
    let recommended = results.iter().find(|r| r.success).cloned();
    ProbeReport {
        recommended,
        results,
    }
}

async fn run_candidate(
    godot_executable: &Path,
    project_dir: &Path,
    work_dir: &Path,
    shot_seq: &mut usize,
    backend: BackendKind,
    renderer: RendererMode,
    gpu_index: Option<u32>,
) -> (ProbeCandidateResult, bool) {
    *shot_seq += 1;
    let shot_path = work_dir.join(format!("probe-shot-{}.png", *shot_seq));
    let resolution = Resolution {
        width: PROBE_WIDTH,
        height: PROBE_HEIGHT,
    };

    let cfg = AppConfig {
        godot: GodotConfig {
            executable: Some(godot_executable.to_path_buf()),
        },
        display: DisplayConfig {
            preferred_backend: backend,
            preferred_renderer: renderer,
            gpu_index,
            default_resolution: resolution,
            max_fps: 60,
        },
        session: SessionConfig {
            isolated_user_dir: true,
            launch_timeout_ms: PROBE_LAUNCH_TIMEOUT_MS,
            command_timeout_ms: PROBE_COMMAND_TIMEOUT_MS,
        },
    };

    let manager = SessionManager::new(Some(cfg));
    let started = Instant::now();

    let launch_res = manager
        .launch(LaunchOptions {
            project_path: project_dir.to_path_buf(),
            scene: None,
            godot_executable: Some(godot_executable.to_path_buf()),
            resolution,
            locale: None,
            renderer,
            gpu_index,
            isolated_user_dir: true,
            auto_import: false,
            extra_args: Vec::new(),
            launch_timeout_ms: PROBE_LAUNCH_TIMEOUT_MS,
        })
        .await;

    let info = match launch_res {
        Ok(info) => info,
        Err(err) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let is_wsi = is_wsi_or_surface_error(&err);
            return (
                ProbeCandidateResult {
                    backend,
                    renderer,
                    gpu_index,
                    success: false,
                    elapsed_ms,
                    gpu_device: None,
                    error: Some(err.to_string()),
                },
                is_wsi,
            );
        }
    };

    let effective_gpu_index = if gpu_index.is_none() && info.fallback_used {
        Some(0)
    } else {
        gpu_index
    };

    let shot_res = manager
        .call_bridge(
            Some(&info.session_id),
            "screenshot",
            json!({
                "output_path": shot_path.to_string_lossy(),
                "padding_px": 0,
                "settle_frames": 2,
            }),
            false,
        )
        .await;

    let _ = manager.stop(Some(&info.session_id), false).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if let Err(err) = shot_res {
        return (
            ProbeCandidateResult {
                backend,
                renderer,
                gpu_index: effective_gpu_index,
                success: false,
                elapsed_ms,
                gpu_device: info.gpu_device,
                error: Some(format!("screenshot RPC failed: {err}")),
            },
            false,
        );
    }

    match verify_probe_png(&shot_path, PROBE_WIDTH, PROBE_HEIGHT) {
        Ok(()) => (
            ProbeCandidateResult {
                backend,
                renderer,
                gpu_index: effective_gpu_index,
                success: true,
                elapsed_ms,
                gpu_device: info.gpu_device,
                error: None,
            },
            false,
        ),
        Err(reason) => (
            ProbeCandidateResult {
                backend,
                renderer,
                gpu_index: effective_gpu_index,
                success: false,
                elapsed_ms,
                gpu_device: info.gpu_device,
                error: Some(reason),
            },
            false,
        ),
    }
}

fn is_wsi_or_surface_error(err: &McpError) -> bool {
    match err {
        McpError::DisplayBackend(msg) => {
            let lower = msg.to_ascii_lowercase();
            // If weston or Xvfb itself could not be spawned or crashed at startup,
            // retrying different gpu_index values will not help.
            !(lower.contains("failed to spawn weston")
                || lower.contains("weston exited early")
                || lower.contains("timed out waiting for weston")
                || lower.contains("weston did not create ready socket")
                || lower.contains("failed to spawn xvfb")
                || lower.contains("xvfb exited early"))
        }
        _ => false,
    }
}

pub(crate) fn verify_probe_png(
    path: &Path,
    expected_width: u32,
    expected_height: u32,
) -> std::result::Result<(), String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("failed to open screenshot {}: {e}", path.display()))?;
    let decoder = png::Decoder::new(file);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("failed to decode PNG header {}: {e}", path.display()))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("failed to decode PNG frame {}: {e}", path.display()))?;

    if info.width != expected_width || info.height != expected_height {
        return Err(format!(
            "unexpected screenshot dimensions {}x{} (expected {}x{})",
            info.width, info.height, expected_width, expected_height
        ));
    }

    let bytes = &buf[..info.buffer_size()];
    let samples_per_pixel = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        other => return Err(format!("unsupported PNG color type: {other:?}")),
    };
    let bytes_per_sample = if info.bit_depth == png::BitDepth::Sixteen {
        2
    } else {
        1
    };
    let pixel_stride = samples_per_pixel * bytes_per_sample;
    let color_bytes_len = match info.color_type {
        png::ColorType::Rgba => 3 * bytes_per_sample,
        png::ColorType::GrayscaleAlpha => bytes_per_sample,
        _ => pixel_stride,
    };

    let has_non_black = bytes
        .chunks_exact(pixel_stride)
        .any(|px| px[..color_bytes_len].iter().any(|&b| b > 0));

    if !has_non_black {
        return Err(format!(
            "screenshot {} rendered completely black pixels",
            path.display()
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_test_png(path: &Path, width: u32, height: u32, rgba: [u8; 4]) {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            data.extend_from_slice(&rgba);
        }
        writer.write_image_data(&data).unwrap();
    }

    #[test]
    fn test_macos_probe_candidate_order_is_metal_then_opengl3() {
        assert_eq!(
            MACOS_PROBE_CANDIDATES,
            [
                (BackendKind::MacosNative, RendererMode::Metal),
                (BackendKind::MacosNative, RendererMode::Opengl3),
            ]
        );
    }

    #[test]
    fn test_materialize_probe_fixture_writes_valid_godot_project() {
        let dir = TempDir::new().unwrap();
        let proj = materialize_probe_fixture(dir.path()).unwrap();
        let project_godot = std::fs::read_to_string(proj.join("project.godot")).unwrap();
        let scene = std::fs::read_to_string(proj.join("probe.tscn")).unwrap();
        assert!(project_godot.contains("run/main_scene=\"res://probe.tscn\""));
        assert!(scene.contains("ColorRect"));
        assert!(scene.contains("Label"));
        assert!(scene.contains("Color(0.2, 0.5, 0.8, 1)"));
    }

    #[test]
    fn test_verify_probe_png_accepts_non_black_and_rejects_black_or_wrong_size() {
        let dir = TempDir::new().unwrap();

        let good = dir.path().join("good.png");
        write_test_png(&good, 640, 360, [51, 128, 204, 255]);
        assert!(verify_probe_png(&good, 640, 360).is_ok());

        let black = dir.path().join("black.png");
        write_test_png(&black, 640, 360, [0, 0, 0, 255]);
        let err = verify_probe_png(&black, 640, 360).unwrap_err();
        assert!(err.contains("completely black"), "unexpected error: {err}");

        let wrong_size = dir.path().join("wrong.png");
        write_test_png(&wrong_size, 320, 240, [51, 128, 204, 255]);
        let err = verify_probe_png(&wrong_size, 640, 360).unwrap_err();
        assert!(err.contains("dimensions"), "unexpected error: {err}");
    }

    #[test]
    fn test_is_wsi_or_surface_error_distinguishes_missing_compositor() {
        assert!(!is_wsi_or_surface_error(&McpError::DisplayBackend(
            "failed to spawn weston: No such file or directory".into()
        )));
        assert!(!is_wsi_or_surface_error(&McpError::DisplayBackend(
            "weston did not create ready socket /tmp/godot-mcp-123 within 5s: ".into()
        )));
        assert!(is_wsi_or_surface_error(&McpError::DisplayBackend(
            "Godot exited during startup: VK_ERROR_SURFACE_LOST_KHR".into()
        )));
        assert!(!is_wsi_or_surface_error(&McpError::Timeout(
            "timed out".into()
        )));
    }
}
