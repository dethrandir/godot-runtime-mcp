use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use crate::error::{McpError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoFormat {
    Mp4,
    Webm,
}

impl VideoFormat {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp4" => Ok(Self::Mp4),
            "webm" => Ok(Self::Webm),
            other => Err(McpError::Config(format!(
                "invalid video format '{other}'; expected mp4 or webm"
            ))),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            VideoFormat::Mp4 => "mp4",
            VideoFormat::Webm => "webm",
        }
    }

    pub fn as_str(self) -> &'static str {
        self.extension()
    }
}

struct RawFileGuard<'a>(&'a Path);

impl Drop for RawFileGuard<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

pub fn build_ffmpeg_args(
    raw_path: &Path,
    width: u32,
    height: u32,
    fps: f64,
    output_path: &Path,
    format: VideoFormat,
) -> Vec<String> {
    let safe_fps = if fps.is_finite() && fps > 0.0 {
        fps
    } else {
        24.0
    };
    let fps_str = format!("{safe_fps:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string();

    let mut args = vec![
        "-y".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pixel_format".to_string(),
        "rgb24".to_string(),
        "-video_size".to_string(),
        format!("{width}x{height}"),
        "-framerate".to_string(),
        fps_str,
        "-i".to_string(),
        raw_path.to_string_lossy().into_owned(),
        "-vf".to_string(),
        "pad=ceil(iw/2)*2:ceil(ih/2)*2".to_string(),
    ];

    match format {
        VideoFormat::Mp4 => {
            args.extend([
                "-c:v".to_string(),
                "libx264".to_string(),
                "-preset".to_string(),
                "veryfast".to_string(),
                "-crf".to_string(),
                "23".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
                "-movflags".to_string(),
                "+faststart".to_string(),
            ]);
        }
        VideoFormat::Webm => {
            args.extend([
                "-c:v".to_string(),
                "libvpx-vp9".to_string(),
                "-b:v".to_string(),
                "0".to_string(),
                "-crf".to_string(),
                "32".to_string(),
                "-pix_fmt".to_string(),
                "yuv420p".to_string(),
                "-deadline".to_string(),
                "realtime".to_string(),
            ]);
        }
    }

    args.push(output_path.to_string_lossy().into_owned());
    args
}

pub async fn encode_raw_rgb_video(
    raw_path: &Path,
    width: u32,
    height: u32,
    fps: f64,
    output_path: &Path,
    format: VideoFormat,
) -> Result<u64> {
    let _raw_guard = RawFileGuard(raw_path);
    let ffmpeg_bin = find_ffmpeg()?;
    encode_with_binary(
        &ffmpeg_bin,
        raw_path,
        width,
        height,
        fps,
        output_path,
        format,
    )
    .await
}

pub(crate) async fn encode_with_binary(
    ffmpeg_bin: &Path,
    raw_path: &Path,
    width: u32,
    height: u32,
    fps: f64,
    output_path: &Path,
    format: VideoFormat,
) -> Result<u64> {
    let _raw_guard = RawFileGuard(raw_path);

    if width == 0 || height == 0 {
        return Err(McpError::Config(format!(
            "cannot encode video with zero dimensions: {width}x{height}"
        )));
    }

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    let args = build_ffmpeg_args(raw_path, width, height, fps, output_path, format);
    let output = Command::new(ffmpeg_bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                McpError::Config(format!(
                    "ffmpeg binary '{}' not found; install ffmpeg to record video: {err}",
                    ffmpeg_bin.display()
                ))
            } else {
                McpError::Io(err)
            }
        })?;

    if !output.status.success() {
        let tail = format_stderr_tail(&output.stderr, 800);
        return Err(McpError::Io(std::io::Error::other(format!(
            "ffmpeg exited with {}: {tail}",
            output.status
        ))));
    }

    let meta = tokio::fs::metadata(output_path).await?;
    Ok(meta.len())
}

fn find_ffmpeg() -> Result<PathBuf> {
    if let Some(override_bin) = std::env::var_os("GODOT_RUNTIME_MCP_FFMPEG") {
        let candidate = PathBuf::from(override_bin);
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
        return Err(McpError::Config(format!(
            "GODOT_RUNTIME_MCP_FFMPEG '{}' is not an executable file",
            candidate.display()
        )));
    }

    let exe_name = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&exe_name);
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
    }

    Err(McpError::Config(
        "ffmpeg executable not found in PATH; install ffmpeg to use godot_record_video".into(),
    ))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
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

fn format_stderr_tail(stderr: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(stderr);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(no stderr output)".to_string();
    }
    let char_count = trimmed.chars().count();
    if char_count <= max_chars {
        trimmed.to_string()
    } else {
        let tail: String = trimmed.chars().skip(char_count - max_chars).collect();
        format!("...{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_build_ffmpeg_args_mp4_includes_even_padding_and_faststart() {
        let args = build_ffmpeg_args(
            Path::new("/tmp/rec-1.rgb"),
            1281,
            721,
            24.0,
            Path::new("/tmp/clip-1.mp4"),
            VideoFormat::Mp4,
        );
        let pairs: Vec<(&str, &str)> = args
            .windows(2)
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        assert!(pairs.contains(&("-f", "rawvideo")), "args: {args:?}");
        assert!(
            pairs.contains(&("-pixel_format", "rgb24")),
            "args: {args:?}"
        );
        assert!(
            pairs.contains(&("-video_size", "1281x721")),
            "args: {args:?}"
        );
        assert!(
            pairs.contains(&("-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2")),
            "args: {args:?}"
        );
        assert!(pairs.contains(&("-c:v", "libx264")), "args: {args:?}");
        assert!(pairs.contains(&("-pix_fmt", "yuv420p")), "args: {args:?}");
        assert!(
            pairs.contains(&("-movflags", "+faststart")),
            "args: {args:?}"
        );
    }

    #[test]
    fn test_build_ffmpeg_args_webm_uses_vp9() {
        let args = build_ffmpeg_args(
            Path::new("/tmp/rec-2.rgb"),
            1281,
            721,
            15.0,
            Path::new("/tmp/clip-2.webm"),
            VideoFormat::Webm,
        );
        let pairs: Vec<(&str, &str)> = args
            .windows(2)
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        assert!(pairs.contains(&("-c:v", "libvpx-vp9")), "args: {args:?}");
        assert!(
            pairs.contains(&("-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2")),
            "args: {args:?}"
        );
    }

    #[tokio::test]
    async fn test_encode_cleans_up_raw_file_even_on_missing_binary() {
        let dir = TempDir::new().expect("create temp dir");
        let raw_path = dir.path().join("rec-missing.rgb");
        let out_path = dir.path().join("clip-missing.mp4");
        std::fs::write(&raw_path, vec![0_u8; 4 * 4 * 3]).expect("write raw rgb");
        assert!(raw_path.exists());

        let res = encode_with_binary(
            Path::new("/nonexistent/ffmpeg"),
            &raw_path,
            4,
            4,
            15.0,
            &out_path,
            VideoFormat::Mp4,
        )
        .await;
        assert!(res.is_err(), "expected error for missing ffmpeg binary");
        assert!(
            !raw_path.exists(),
            "temp raw RGB24 file must be deleted even when ffmpeg binary is missing"
        );
    }

    #[tokio::test]
    async fn test_encode_cleans_up_raw_file_on_nonzero_exit() {
        let dir = TempDir::new().expect("create temp dir");
        let raw_path = dir.path().join("rec-bad.rgb");
        let out_path = dir.path().join("clip-bad.mp4");
        std::fs::write(&raw_path, vec![0_u8; 4 * 4 * 3]).expect("write raw rgb");
        assert!(raw_path.exists());

        let res = encode_with_binary(
            Path::new("false"),
            &raw_path,
            4,
            4,
            15.0,
            &out_path,
            VideoFormat::Mp4,
        )
        .await;
        assert!(res.is_err(), "expected error on non-zero exit");
        assert!(
            !raw_path.exists(),
            "temp raw RGB24 file must be deleted on non-zero ffmpeg exit"
        );
    }
}
