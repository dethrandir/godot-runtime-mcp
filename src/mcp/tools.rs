use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::config::{AppConfig, RendererMode, Resolution};
use crate::error::McpError;
use crate::session::{LaunchOptions, SessionInfo, SessionManager};
use crate::video::{encode_raw_rgb_video, VideoFormat};

static SHOT_COUNTER: AtomicU64 = AtomicU64::new(1);

const DEFAULT_MAX_DEPTH: i64 = 12;
const DEFAULT_PADDING_PX: i64 = 8;
const DEFAULT_SETTLE_FRAMES: i64 = 1;
const DEFAULT_LOG_LIMIT: usize = 200;
const DEFAULT_SCROLL_STEPS: i64 = 3;
const DEFAULT_DRAG_STEPS: i64 = 8;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 600_000;
const WAIT_RPC_BUFFER_MS: u64 = 5_000;
const MAX_HOVER_DWELL_MS: i64 = 5_000;
const DEFAULT_HOVER_SETTLE_FRAMES: i64 = 2;
const HOVER_RPC_BUFFER_MS: u64 = 10_000;
const DEFAULT_PROPERTY_TOLERANCE: f64 = 0.0001;
const MIN_RESIZE_DIM: u32 = 64;
const MAX_RESIZE_WIDTH: u32 = 7680;
const MAX_RESIZE_HEIGHT: u32 = 4320;
const DEFAULT_RESIZE_SETTLE_FRAMES: u32 = 2;
const DEFAULT_METRICS_FRAMES: i64 = 30;
const MAX_METRICS_FRAMES: i64 = 300;
const DEFAULT_SCENE_MAX_NODES: i64 = 250;
const DEFAULT_INSPECT_YAW_DEG: f64 = 35.0;
const DEFAULT_INSPECT_PITCH_DEG: f64 = 25.0;
const DEFAULT_INSPECT_FOV: f64 = 50.0;
const DEFAULT_INSPECT_NEAR: f64 = 0.05;
const DEFAULT_INSPECT_FAR: f64 = 4000.0;
const DEFAULT_VIDEO_DURATION_MS: i64 = 2_000;
const MIN_VIDEO_DURATION_MS: i64 = 100;
const MAX_VIDEO_DURATION_MS: i64 = 30_000;
const MIN_VIDEO_FRAMES: i64 = 2;
const MAX_VIDEO_FRAMES: i64 = 600;
const DEFAULT_VIDEO_FPS: i64 = 24;
const MIN_VIDEO_FPS: i64 = 1;
const MAX_VIDEO_FPS: i64 = 60;
const VIDEO_RPC_BUFFER_MS: u64 = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallOutput {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl ToolCallOutput {
    pub fn ok_json(val: Value) -> Self {
        let text = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
        Self {
            content: vec![json!({
                "type": "text",
                "text": text,
            })],
            is_error: false,
        }
    }

    pub fn ok_with_image(val: Value, image_b64: String, mime_type: &str) -> Self {
        let text = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
        Self {
            content: vec![
                json!({
                    "type": "text",
                    "text": text,
                }),
                json!({
                    "type": "image",
                    "data": image_b64,
                    "mimeType": mime_type,
                }),
            ],
            is_error: false,
        }
    }

    pub fn from_mcp_error(err: &McpError) -> Self {
        Self::err_json(err.to_error_json())
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::err_json(json!({
            "error": "invalid_params",
            "message": message.into(),
        }))
    }

    pub fn unknown_tool(name: &str) -> Self {
        Self::err_json(json!({
            "error": "unknown_tool",
            "message": format!("unknown tool '{name}'"),
        }))
    }

    fn err_json(payload: Value) -> Self {
        let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
        Self {
            content: vec![json!({
                "type": "text",
                "text": text,
            })],
            is_error: true,
        }
    }
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "godot_launch",
            "description": "Launch a Godot 4 project inside an isolated virtual display session (zero focus steal).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_path": {
                        "type": "string",
                        "description": "Path to the Godot 4 project directory containing project.godot."
                    },
                    "scene": {
                        "type": "string",
                        "description": "Optional scene path (e.g. res://scenes/main.tscn) to override main_scene."
                    },
                    "godot_executable": {
                        "type": "string",
                        "description": "Optional explicit Godot 4 executable path override for this session."
                    },
                    "resolution": {
                        "type": "string",
                        "description": "Window resolution in WxH format (default \"1280x720\")."
                    },
                    "locale": {
                        "type": "string",
                        "description": "Optional locale/language code passed via --language."
                    },
                    "renderer": {
                        "type": "string",
                        "enum": ["auto", "metal", "vulkan", "opengl3", "software_vulkan", "software_gl"],
                        "description": "Renderer mode (default \"auto\"). macOS supports auto, metal, and opengl3."
                    },
                    "gpu_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional GPU index passed via --gpu-index."
                    },
                    "isolated_user_dir": {
                        "type": "boolean",
                        "description": "Isolate user:// inside the session temp directory (default true)."
                    },
                    "auto_import": {
                        "type": "boolean",
                        "description": "Run locked headless --editor --import if .godot/ cache is missing (default false)."
                    },
                    "extra_args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional extra CLI arguments appended to the Godot command."
                    },
                    "launch_timeout_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Total launch timeout budget in milliseconds (default 30000)."
                    }
                },
                "required": ["project_path"]
            }
        }),
        json!({
            "name": "godot_list_sessions",
            "description": "List all active Godot runtime sessions with status, scene, resolution, uptime, and mutation flag.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "godot_reload",
            "description": "Reload the current scene (or switch scenes) in an active session, optionally restarting Godot on the warm display.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID (optional when only one session is active)."
                    },
                    "scene": {
                        "type": "string",
                        "description": "Optional scene path (res://...) to switch to."
                    },
                    "hard_restart": {
                        "type": "boolean",
                        "description": "Restart the Godot process on the warm virtual display and reset session_mutated (default false)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_resize",
            "description": "Resize the active Godot session window and root viewport live without restarting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID (optional when only one session is active)."
                    },
                    "resolution": {
                        "type": "string",
                        "description": "Target window resolution in WxH format (e.g. \"800x600\")."
                    },
                    "width": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 7680,
                        "description": "Target window width in pixels (must be paired with height)."
                    },
                    "height": {
                        "type": "integer",
                        "minimum": 64,
                        "maximum": 4320,
                        "description": "Target window height in pixels (must be paired with width)."
                    },
                    "settle_frames": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Process frames to wait after resizing before reading sizes (default 2)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_stop",
            "description": "Gracefully stop one or all active Godot runtime sessions and clean up their virtual displays.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID (optional when only one session is active)."
                    },
                    "all": {
                        "type": "boolean",
                        "description": "Stop all active sessions (default false)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_get_ui_tree",
            "description": "Inspect the runtime Godot Control UI tree with logical/screen rects, text, focus, and visibility.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "root_path": {
                        "type": "string",
                        "description": "Root node path to walk (default \"/root\")."
                    },
                    "only_visible": {
                        "type": "boolean",
                        "description": "Include only visible controls (default true)."
                    },
                    "interactive_only": {
                        "type": "boolean",
                        "description": "Include only interactive controls (default false)."
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum tree traversal depth (default 12)."
                    },
                    "text_filter": {
                        "type": "string",
                        "description": "Case-insensitive substring filter on Control text (flattens matching descendants)."
                    },
                    "name_filter": {
                        "type": "string",
                        "description": "Case-insensitive substring filter on Control node name (flattens matching descendants)."
                    },
                    "max_nodes": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum number of Control nodes to return (sets truncated: true when exceeded)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_get_scene_tree",
            "description": "Inspect the runtime Godot scene tree (including 3D Node3D transforms, VisualInstance3D world AABBs, and Camera3D metadata).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "root_path": {
                        "type": "string",
                        "description": "Root node path to walk (default \"/root\")."
                    },
                    "node_type": {
                        "type": "string",
                        "description": "Optional Godot class filter (matches node.is_class(node_type), flattening matching descendants)."
                    },
                    "name_filter": {
                        "type": "string",
                        "description": "Case-insensitive substring filter on node name (flattens matching descendants)."
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum tree traversal depth (default 12)."
                    },
                    "max_nodes": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum number of nodes to return (default 250; sets truncated: true when exceeded)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_audit_layout",
            "description": "Run deterministic layout checks (out_of_viewport, sibling_overlap, zero_size_visible, text_overflow) on visible Controls.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "root_path": {
                        "type": "string",
                        "description": "Root node path to audit (default \"/root\")."
                    },
                    "checks": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["out_of_viewport", "sibling_overlap", "zero_size_visible", "text_overflow"]
                        },
                        "description": "Optional subset of checks to run (defaults to all)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_screenshot",
            "description": "Capture a frame-accurate PNG screenshot (full viewport or cropped to a Control node) and optionally return it inline.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": {
                        "type": "string",
                        "description": "Optional Control node path (or %UniqueName) to crop around."
                    },
                    "padding_px": {
                        "type": "integer",
                        "description": "Padding around cropped node_path in pixels (default 8)."
                    },
                    "output_path": {
                        "type": "string",
                        "description": "Optional output PNG path; defaults to a unique file inside the session artifacts_dir."
                    },
                    "inline_image": {
                        "type": "boolean",
                        "description": "Attach PNG as an MCP image content block (default true)."
                    },
                    "settle_frames": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Number of process frames to wait before capture (default 1)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_inspect_3d",
            "description": "Capture a read-only 3D inspection view from a temporary orbit Camera3D and unconditionally restore the original camera and UI visibility.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": {
                        "type": "string",
                        "description": "Target Node3D path (or %UniqueName) to frame from its world-space AABB."
                    },
                    "target": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "Explicit [x, y, z] world-space target point."
                    },
                    "distance": {
                        "type": "number",
                        "exclusiveMinimum": 0,
                        "description": "Orbit distance from target (> 0; defaults to auto-fit from AABB or 3.0)."
                    },
                    "yaw_deg": {
                        "type": "number",
                        "description": "Horizontal orbit angle in degrees (default 35.0)."
                    },
                    "pitch_deg": {
                        "type": "number",
                        "minimum": -89.9,
                        "maximum": 89.9,
                        "description": "Vertical elevation angle in degrees (-89.9..=89.9, default 25.0)."
                    },
                    "fov": {
                        "type": "number",
                        "exclusiveMinimum": 1,
                        "exclusiveMaximum": 179,
                        "description": "Camera vertical field of view in degrees (1.0 < fov < 179.0, default 50.0)."
                    },
                    "near": {
                        "type": "number",
                        "exclusiveMinimum": 0,
                        "description": "Near clip plane distance (> 0, default 0.05)."
                    },
                    "far": {
                        "type": "number",
                        "exclusiveMinimum": 0,
                        "description": "Far clip plane distance (> near, default 4000.0)."
                    },
                    "hide_ui": {
                        "type": "boolean",
                        "description": "Temporarily hide CanvasLayer/Control UI while capturing and restore afterwards (default false)."
                    },
                    "settle_frames": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Number of process frames to wait before capture (default 1)."
                    },
                    "output_path": {
                        "type": "string",
                        "description": "Optional output PNG path; defaults to a unique file inside the session artifacts_dir."
                    },
                    "inline_image": {
                        "type": "boolean",
                        "description": "Attach PNG as an MCP image content block (default true)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_record_video",
            "description": "Record a motion clip (MP4 or WebM) from the running Godot viewport using FFmpeg.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "duration_ms": {
                        "type": "integer",
                        "minimum": 100,
                        "maximum": 30000,
                        "description": "Clip duration in milliseconds (100..=30000; ignored if frames is provided, default 2000)."
                    },
                    "frames": {
                        "type": "integer",
                        "minimum": 2,
                        "maximum": 600,
                        "description": "Explicit frame count to capture (2..=600; overrides duration_ms)."
                    },
                    "fps": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 60,
                        "description": "Target capture and playback frame rate (1..=60, default 24)."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["mp4", "webm"],
                        "description": "Output video format (\"mp4\" or \"webm\", default \"mp4\")."
                    },
                    "output_path": {
                        "type": "string",
                        "description": "Optional output video path; defaults to a unique file inside the session artifacts_dir."
                    }
                }
            }
        }),
        json!({
            "name": "godot_get_logs",
            "description": "Read incremental stdout/stderr logs from a running Godot session using sequence cursors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "since_cursor": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional sequence cursor; if omitted, continues from previous godot_get_logs call."
                    },
                    "level": {
                        "type": "string",
                        "enum": ["all", "warnings", "errors"],
                        "description": "Minimum log severity filter (default \"all\")."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Maximum number of log entries to return (default 200)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_get_metrics",
            "description": "Sample live frame-time, FPS, and rendering/memory performance telemetry over N frames.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": {
                        "type": "string",
                        "description": "Target session ID (optional when only one session is active)."
                    },
                    "frames": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 300,
                        "description": "Number of process frames to sample (1..=300, default 30)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_click",
            "description": "Click a Control selected by node_path/%UniqueName/text or explicit coordinates via Godot's Input pipeline.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "text": { "type": "string" },
                    "text_match": {
                        "type": "string",
                        "enum": ["exact", "contains"],
                        "description": "Text matching mode when selecting by text (default \"exact\")."
                    },
                    "match_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based disambiguation index when multiple visible controls match text."
                    },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "coordinate_space": {
                        "type": "string",
                        "enum": ["screen", "logical"],
                        "description": "Coordinate space for x/y (default \"screen\")."
                    },
                    "button": {
                        "type": "string",
                        "enum": ["left", "right", "middle"],
                        "description": "Mouse button (default \"left\")."
                    },
                    "double_click": {
                        "type": "boolean",
                        "description": "Dispatch a double click (default false)."
                    },
                    "modifiers": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["ctrl", "shift", "alt", "meta"]
                        }
                    },
                    "warp_mouse": {
                        "type": "boolean",
                        "description": "Warp virtual mouse cursor to target point before clicking (default true)."
                    },
                    "force": {
                        "type": "boolean",
                        "description": "Bypass visibility/disabled/occlusion actionability checks (default false)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_hover",
            "description": "Move/hover the mouse pointer over a Control (including disabled Controls for tooltip testing), an explicit point, or park at (0, 0).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "text": { "type": "string" },
                    "text_match": {
                        "type": "string",
                        "enum": ["exact", "contains"],
                        "description": "Text matching mode when selecting by text (default \"exact\")."
                    },
                    "match_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based disambiguation index when multiple visible controls match text."
                    },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "coordinate_space": {
                        "type": "string",
                        "enum": ["screen", "logical"],
                        "description": "Coordinate space for x/y (default \"screen\")."
                    },
                    "park": {
                        "type": "boolean",
                        "description": "Park pointer at (0, 0) away from UI controls (default false)."
                    },
                    "dwell_ms": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 5000,
                        "description": "Duration in milliseconds to dwell after moving pointer (0..=5000, default 0)."
                    },
                    "settle_frames": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Number of process frames to wait after moving pointer (default 2)."
                    },
                    "force": {
                        "type": "boolean",
                        "description": "Bypass visibility and zero-size actionability checks (default false)."
                    }
                }
            }
        }),
        json!({
            "name": "godot_type",
            "description": "Type text into the focused Control (optionally clicking node_path first to focus).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "text": { "type": "string" },
                    "node_path": { "type": "string" },
                    "clear_first": {
                        "type": "boolean",
                        "description": "Select all with Command+A on macOS or Ctrl+A on other platforms, then press Backspace (default false)."
                    },
                    "submit": {
                        "type": "boolean",
                        "description": "Send Enter after typing (default false)."
                    }
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "godot_key",
            "description": "Send a key press/release event with optional modifiers and repeat count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "key": { "type": "string" },
                    "modifiers": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["ctrl", "shift", "alt", "meta"]
                        }
                    },
                    "repeat": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Number of times to press the key (default 1)."
                    }
                },
                "required": ["key"]
            }
        }),
        json!({
            "name": "godot_scroll",
            "description": "Send mouse wheel scroll events at a node_path or coordinate.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "direction": {
                        "type": "string",
                        "enum": ["up", "down", "left", "right"]
                    },
                    "steps": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Number of wheel ticks (default 3)."
                    },
                    "coordinate_space": {
                        "type": "string",
                        "enum": ["screen", "logical"],
                        "description": "Coordinate space for x/y (default \"screen\")."
                    }
                },
                "required": ["direction"]
            }
        }),
        json!({
            "name": "godot_drag",
            "description": "Drag the mouse pointer from one node_path or coordinate to another.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "from": {
                        "type": "object",
                        "properties": {
                            "node_path": { "type": "string" },
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "coordinate_space": {
                                "type": "string",
                                "enum": ["screen", "logical"]
                            }
                        }
                    },
                    "to": {
                        "type": "object",
                        "properties": {
                            "node_path": { "type": "string" },
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "coordinate_space": {
                                "type": "string",
                                "enum": ["screen", "logical"]
                            }
                        }
                    },
                    "button": {
                        "type": "string",
                        "enum": ["left", "right", "middle"],
                        "description": "Mouse button held during drag (default \"left\")."
                    },
                    "steps": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Interpolation steps (default 8)."
                    },
                    "coordinate_space": {
                        "type": "string",
                        "enum": ["screen", "logical"],
                        "description": "Default coordinate space for endpoints (default \"screen\")."
                    }
                },
                "required": ["from", "to"]
            }
        }),
        json!({
            "name": "godot_wait_until",
            "description": "Wait deterministically until a UI/scene condition is satisfied or timeout_ms elapses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "condition": {
                        "type": "string",
                        "enum": [
                            "node_exists",
                            "node_visible",
                            "node_hidden",
                            "text_contains",
                            "layout_stable",
                            "frames",
                            "property_equals"
                        ]
                    },
                    "node_path": { "type": "string" },
                    "text": { "type": "string" },
                    "property": {
                        "type": "string",
                        "description": "Property path (including dotted sub-properties) for condition \"property_equals\"."
                    },
                    "value": {
                        "description": "Expected JSON value for condition \"property_equals\"."
                    },
                    "tolerance": {
                        "type": "number",
                        "minimum": 0,
                        "description": "Numeric comparison tolerance for condition \"property_equals\" (default 0.0001)."
                    },
                    "frames": {
                        "type": "integer",
                        "minimum": 1
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 600000,
                        "description": "Timeout in milliseconds (default 5000, max 600000)."
                    }
                },
                "required": ["condition"]
            }
        }),
        json!({
            "name": "godot_get_property",
            "description": "Read a property (including dotted sub-properties like \"modulate.a\") on a runtime Node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "property": { "type": "string" }
                },
                "required": ["node_path", "property"]
            }
        }),
        json!({
            "name": "godot_call",
            "description": "Invoke a method on a runtime Node (marks session_mutated: true and evidence_class: \"state_mutated\").",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "node_path": { "type": "string" },
                    "method": { "type": "string" },
                    "args": {
                        "type": "array",
                        "description": "Arguments passed to callv (default [])."
                    }
                },
                "required": ["node_path", "method"]
            }
        }),
    ]
}

pub async fn dispatch_tool(manager: &SessionManager, name: &str, args: Value) -> ToolCallOutput {
    dispatch_tool_with_config(manager, None, name, args).await
}

pub(crate) async fn dispatch_tool_with_config(
    manager: &SessionManager,
    config: Option<&AppConfig>,
    name: &str,
    args: Value,
) -> ToolCallOutput {
    let map = match require_object_args(args) {
        Ok(m) => m,
        Err(out) => return out,
    };

    match name {
        "godot_launch" => handle_launch(manager, config, map).await,
        "godot_list_sessions" => handle_list_sessions(manager).await,
        "godot_reload" => handle_reload(manager, map).await,
        "godot_resize" => handle_resize(manager, map).await,
        "godot_stop" => handle_stop(manager, map).await,
        "godot_get_ui_tree" => handle_get_ui_tree(manager, map).await,
        "godot_get_scene_tree" => handle_get_scene_tree(manager, map).await,
        "godot_audit_layout" => handle_audit_layout(manager, map).await,
        "godot_screenshot" => handle_screenshot(manager, map).await,
        "godot_inspect_3d" => handle_inspect_3d(manager, map).await,
        "godot_record_video" => handle_record_video(manager, map).await,
        "godot_get_logs" => handle_get_logs(manager, map).await,
        "godot_get_metrics" => handle_get_metrics(manager, map).await,
        "godot_click" => handle_click(manager, map).await,
        "godot_hover" => handle_hover(manager, map).await,
        "godot_type" => handle_type(manager, map).await,
        "godot_key" => handle_key(manager, map).await,
        "godot_scroll" => handle_scroll(manager, map).await,
        "godot_drag" => handle_drag(manager, map).await,
        "godot_wait_until" => handle_wait_until(manager, map).await,
        "godot_get_property" => handle_get_property(manager, map).await,
        "godot_call" => handle_call(manager, map).await,
        _ => ToolCallOutput::unknown_tool(name),
    }
}

async fn handle_launch(
    manager: &SessionManager,
    config: Option<&AppConfig>,
    map: Map<String, Value>,
) -> ToolCallOutput {
    let opts = match parse_launch_options(config, map) {
        Ok(o) => o,
        Err(out) => return out,
    };

    match manager.launch(opts).await {
        Ok(info) => session_info_output(&info),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

fn parse_launch_options(
    config: Option<&AppConfig>,
    map: Map<String, Value>,
) -> std::result::Result<LaunchOptions, ToolCallOutput> {
    let project_path = require_non_empty_str(&map, "project_path").map(PathBuf::from)?;
    let scene = optional_non_empty_str(&map, "scene")?;
    let godot_executable = optional_non_empty_str(&map, "godot_executable")?.map(PathBuf::from);
    let default_resolution = config
        .map(|c| c.display.default_resolution)
        .unwrap_or_default();
    let resolution = match optional_non_empty_str(&map, "resolution")? {
        Some(raw) => Resolution::parse(&raw).map_err(|err| ToolCallOutput::from_mcp_error(&err))?,
        None => default_resolution,
    };
    let locale = optional_non_empty_str(&map, "locale")?;
    let renderer = match optional_non_empty_str(&map, "renderer")? {
        Some(raw) => parse_renderer_mode(&raw)?,
        None => RendererMode::Auto,
    };
    let gpu_index = match optional_u64(&map, "gpu_index")? {
        Some(n) => Some(
            u32::try_from(n)
                .map_err(|_| ToolCallOutput::invalid_params("gpu_index exceeds u32 range"))?,
        ),
        None => None,
    };
    let default_isolated = config.map(|c| c.session.isolated_user_dir).unwrap_or(true);
    let isolated_user_dir = optional_bool(&map, "isolated_user_dir", default_isolated)?;
    let auto_import = optional_bool(&map, "auto_import", false)?;
    let extra_args = optional_string_array(&map, "extra_args")?.unwrap_or_default();
    let default_timeout = config
        .map(|c| c.session.launch_timeout_ms)
        .unwrap_or(30_000);
    let launch_timeout_ms = match optional_u64(&map, "launch_timeout_ms")? {
        Some(0) => {
            return Err(ToolCallOutput::invalid_params(
                "launch_timeout_ms must be >= 1",
            ));
        }
        Some(v) => v,
        None => default_timeout,
    };

    Ok(LaunchOptions {
        project_path,
        scene,
        godot_executable,
        resolution,
        locale,
        renderer,
        gpu_index,
        isolated_user_dir,
        auto_import,
        extra_args,
        launch_timeout_ms,
    })
}

async fn handle_list_sessions(manager: &SessionManager) -> ToolCallOutput {
    let sessions = manager.list_sessions().await;
    let items: Vec<Value> = sessions
        .into_iter()
        .map(|info| {
            let resolution = format!("{}x{}", info.window_size[0], info.window_size[1]);
            let mut v = serde_json::to_value(&info).unwrap_or_else(|_| json!({}));
            if let Some(obj) = v.as_object_mut() {
                obj.insert("status".to_string(), json!("running"));
                obj.insert("resolution".to_string(), json!(resolution));
            }
            v
        })
        .collect();

    ToolCallOutput::ok_json(json!({
        "evidence_class": "observed",
        "sessions": items,
    }))
}

async fn handle_reload(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let scene = match optional_non_empty_str(&map, "scene") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let hard_restart = match optional_bool(&map, "hard_restart", false) {
        Ok(v) => v,
        Err(out) => return out,
    };

    match manager
        .reload(session_id.as_deref(), scene, hard_restart)
        .await
    {
        Ok(info) => session_info_output(&info),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

fn validate_resize_dimensions(
    width: u32,
    height: u32,
) -> std::result::Result<(u32, u32), ToolCallOutput> {
    if !(MIN_RESIZE_DIM..=MAX_RESIZE_WIDTH).contains(&width) {
        return Err(ToolCallOutput::invalid_params(format!(
            "width must be between {MIN_RESIZE_DIM} and {MAX_RESIZE_WIDTH}, got {width}"
        )));
    }
    if !(MIN_RESIZE_DIM..=MAX_RESIZE_HEIGHT).contains(&height) {
        return Err(ToolCallOutput::invalid_params(format!(
            "height must be between {MIN_RESIZE_DIM} and {MAX_RESIZE_HEIGHT}, got {height}"
        )));
    }
    Ok((width, height))
}

async fn handle_resize(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let resolution = match optional_non_empty_str(&map, "resolution") {
        Ok(Some(raw)) => match Resolution::parse(&raw) {
            Ok(r) => Some(r),
            Err(err) => return ToolCallOutput::invalid_params(err.to_string()),
        },
        Ok(None) => None,
        Err(out) => return out,
    };
    let width = match optional_i64(&map, "width") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let height = match optional_i64(&map, "height") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let settle_frames = match optional_i64(&map, "settle_frames") {
        Ok(Some(v)) if v < 0 => {
            return ToolCallOutput::invalid_params("settle_frames must be >= 0");
        }
        Ok(Some(v)) => match u32::try_from(v) {
            Ok(n) => n,
            Err(_) => return ToolCallOutput::invalid_params("settle_frames exceeds u32 range"),
        },
        Ok(None) => DEFAULT_RESIZE_SETTLE_FRAMES,
        Err(out) => return out,
    };

    let numeric_pair = match (width, height) {
        (Some(w), Some(h)) => {
            let Ok(w_u32) = u32::try_from(w) else {
                return ToolCallOutput::invalid_params(format!(
                    "width must be between {MIN_RESIZE_DIM} and {MAX_RESIZE_WIDTH}, got {w}"
                ));
            };
            let Ok(h_u32) = u32::try_from(h) else {
                return ToolCallOutput::invalid_params(format!(
                    "height must be between {MIN_RESIZE_DIM} and {MAX_RESIZE_HEIGHT}, got {h}"
                ));
            };
            match validate_resize_dimensions(w_u32, h_u32) {
                Ok(pair) => Some(pair),
                Err(out) => return out,
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            return ToolCallOutput::invalid_params(
                "both width and height are required when specifying numeric dimensions",
            );
        }
        (None, None) => None,
    };

    let (target_w, target_h) = match (resolution, numeric_pair) {
        (Some(res), Some((w, h))) => {
            if let Err(out) = validate_resize_dimensions(res.width, res.height) {
                return out;
            }
            if res.width != w || res.height != h {
                return ToolCallOutput::invalid_params(format!(
                    "ambiguous resize arguments: resolution '{res}' does not match width={w}, height={h}"
                ));
            }
            (w, h)
        }
        (Some(res), None) => match validate_resize_dimensions(res.width, res.height) {
            Ok(pair) => pair,
            Err(out) => return out,
        },
        (None, Some(pair)) => pair,
        (None, None) => {
            return ToolCallOutput::invalid_params(
                "either resolution or both width and height are required",
            );
        }
    };

    match manager
        .resize(session_id.as_deref(), target_w, target_h, settle_frames)
        .await
    {
        Ok(val) => ToolCallOutput::ok_json(val),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_stop(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let all = match optional_bool(&map, "all", false) {
        Ok(v) => v,
        Err(out) => return out,
    };

    match manager.stop(session_id.as_deref(), all).await {
        Ok(res) => {
            let mut val = serde_json::to_value(&res).unwrap_or_else(|_| json!({}));
            attach_observed_evidence(&mut val);
            ToolCallOutput::ok_json(val)
        }
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_get_ui_tree(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let root_path = match optional_non_empty_str(&map, "root_path") {
        Ok(v) => v.unwrap_or_else(|| "/root".to_string()),
        Err(out) => return out,
    };
    let only_visible = match optional_bool(&map, "only_visible", true) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let interactive_only = match optional_bool(&map, "interactive_only", false) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let max_depth = match optional_i64(&map, "max_depth") {
        Ok(Some(d)) if d < 1 => {
            return ToolCallOutput::invalid_params("max_depth must be >= 1");
        }
        Ok(Some(d)) => d,
        Ok(None) => DEFAULT_MAX_DEPTH,
        Err(out) => return out,
    };
    let text_filter = match optional_non_empty_str(&map, "text_filter") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let name_filter = match optional_non_empty_str(&map, "name_filter") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let max_nodes = match optional_i64(&map, "max_nodes") {
        Ok(Some(n)) if n < 1 => {
            return ToolCallOutput::invalid_params("max_nodes must be >= 1");
        }
        Ok(Some(n)) => Some(n),
        Ok(None) => None,
        Err(out) => return out,
    };

    let mut params = json!({
        "root_path": root_path,
        "only_visible": only_visible,
        "interactive_only": interactive_only,
        "max_depth": max_depth,
    });
    if let Some(tf) = text_filter {
        params["text_filter"] = json!(tf);
    }
    if let Some(nf) = name_filter {
        params["name_filter"] = json!(nf);
    }
    if let Some(mn) = max_nodes {
        params["max_nodes"] = json!(mn);
    }
    call_bridge_json(manager, session_id.as_deref(), "get_ui_tree", params, false).await
}

async fn handle_get_scene_tree(
    manager: &SessionManager,
    map: Map<String, Value>,
) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let root_path = match optional_non_empty_str(&map, "root_path") {
        Ok(v) => v.unwrap_or_else(|| "/root".to_string()),
        Err(out) => return out,
    };
    let node_type = match optional_non_empty_str(&map, "node_type") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let name_filter = match optional_non_empty_str(&map, "name_filter") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let max_depth = match optional_i64(&map, "max_depth") {
        Ok(Some(d)) if d < 1 => {
            return ToolCallOutput::invalid_params("max_depth must be >= 1");
        }
        Ok(Some(d)) => d,
        Ok(None) => DEFAULT_MAX_DEPTH,
        Err(out) => return out,
    };
    let max_nodes = match optional_i64(&map, "max_nodes") {
        Ok(Some(n)) if n < 1 => {
            return ToolCallOutput::invalid_params("max_nodes must be >= 1");
        }
        Ok(Some(n)) => n,
        Ok(None) => DEFAULT_SCENE_MAX_NODES,
        Err(out) => return out,
    };

    let mut params = json!({
        "root_path": root_path,
        "max_depth": max_depth,
        "max_nodes": max_nodes,
    });
    if let Some(nt) = node_type {
        params["node_type"] = json!(nt);
    }
    if let Some(nf) = name_filter {
        params["name_filter"] = json!(nf);
    }
    call_bridge_json(
        manager,
        session_id.as_deref(),
        "get_scene_tree",
        params,
        false,
    )
    .await
}

async fn handle_audit_layout(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let root_path = match optional_non_empty_str(&map, "root_path") {
        Ok(v) => v.unwrap_or_else(|| "/root".to_string()),
        Err(out) => return out,
    };
    let checks = match optional_string_array(&map, "checks") {
        Ok(Some(list)) => {
            for chk in &list {
                if !matches!(
                    chk.as_str(),
                    "out_of_viewport" | "sibling_overlap" | "zero_size_visible" | "text_overflow"
                ) {
                    return ToolCallOutput::invalid_params(format!(
                        "invalid audit check '{chk}'; expected out_of_viewport, sibling_overlap, zero_size_visible, or text_overflow"
                    ));
                }
            }
            Some(list)
        }
        Ok(None) => None,
        Err(out) => return out,
    };

    let mut params = json!({ "root_path": root_path });
    if let Some(chks) = checks {
        params["checks"] = json!(chks);
    }
    call_bridge_json(
        manager,
        session_id.as_deref(),
        "audit_layout",
        params,
        false,
    )
    .await
}

fn resolve_requested_or_seq_path(
    requested_output: Option<String>,
    artifacts_dir: &std::path::Path,
    prefix: &str,
    seq: u64,
    ext: &str,
) -> std::result::Result<PathBuf, ToolCallOutput> {
    match requested_output {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                Ok(p)
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(p))
                    .map_err(|e| ToolCallOutput::from_mcp_error(&McpError::Io(e)))
            }
        }
        None => Ok(artifacts_dir.join(format!("{prefix}-{seq}.{ext}"))),
    }
}

async fn resolve_png_output_path(
    manager: &SessionManager,
    session_id: Option<&str>,
    requested_output: Option<String>,
    prefix: &str,
) -> std::result::Result<PathBuf, ToolCallOutput> {
    match requested_output {
        Some(raw) => {
            resolve_requested_or_seq_path(Some(raw), std::path::Path::new(""), prefix, 0, "png")
        }
        None => {
            let artifacts_dir = manager
                .session_artifacts_dir(session_id)
                .await
                .map_err(|err| ToolCallOutput::from_mcp_error(&err))?;
            let seq = SHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
            resolve_requested_or_seq_path(None, &artifacts_dir, prefix, seq, "png")
        }
    }
}

async fn finish_image_tool_output(
    mut result: Value,
    session_mutated: bool,
    default_evidence_class: &str,
    fallback_output_path: PathBuf,
    inline_image: bool,
) -> ToolCallOutput {
    if let Some(obj) = result.as_object_mut() {
        obj.insert("session_mutated".to_string(), json!(session_mutated));
        obj.entry("evidence_class".to_string())
            .or_insert_with(|| json!(default_evidence_class));
    }

    if !inline_image {
        return ToolCallOutput::ok_json(result);
    }

    let saved_path = result
        .get("path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or(fallback_output_path);

    let png_bytes = match tokio::fs::read(&saved_path).await {
        Ok(bytes) => bytes,
        Err(err) => return ToolCallOutput::from_mcp_error(&McpError::Io(err)),
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    ToolCallOutput::ok_with_image(result, encoded, "image/png")
}

async fn handle_screenshot(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let node_path = match optional_non_empty_str(&map, "node_path") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let padding_px = match optional_i64(&map, "padding_px") {
        Ok(Some(v)) => v,
        Ok(None) => DEFAULT_PADDING_PX,
        Err(out) => return out,
    };
    let inline_image = match optional_bool(&map, "inline_image", true) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let settle_frames = match optional_i64(&map, "settle_frames") {
        Ok(Some(v)) if v < 0 => {
            return ToolCallOutput::invalid_params("settle_frames must be >= 0");
        }
        Ok(Some(v)) => v,
        Ok(None) => DEFAULT_SETTLE_FRAMES,
        Err(out) => return out,
    };
    let requested_output = match optional_non_empty_str(&map, "output_path") {
        Ok(v) => v,
        Err(out) => return out,
    };

    let output_path =
        match resolve_png_output_path(manager, session_id.as_deref(), requested_output, "shot")
            .await
        {
            Ok(p) => p,
            Err(out) => return out,
        };

    let mut params = json!({
        "output_path": output_path.to_string_lossy(),
        "padding_px": padding_px,
        "settle_frames": settle_frames,
    });
    if let Some(np) = node_path {
        params["node_path"] = json!(np);
    }

    let (result, session_mutated) = match manager
        .call_bridge(session_id.as_deref(), "screenshot", params, false)
        .await
    {
        Ok(r) => r,
        Err(err) => return ToolCallOutput::from_mcp_error(&err),
    };

    finish_image_tool_output(
        result,
        session_mutated,
        "observed",
        output_path,
        inline_image,
    )
    .await
}

async fn handle_inspect_3d(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let node_path = match optional_non_empty_str(&map, "node_path") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let target = match optional_vec3(&map, "target") {
        Ok(v) => v,
        Err(out) => return out,
    };
    if node_path.is_none() && target.is_none() {
        return ToolCallOutput::invalid_params("either node_path or target is required");
    }

    let distance = match optional_finite_f64(&map, "distance") {
        Ok(Some(d)) if d <= 0.0 => {
            return ToolCallOutput::invalid_params("distance must be > 0.0");
        }
        Ok(v) => v,
        Err(out) => return out,
    };
    let yaw_deg = match optional_finite_f64(&map, "yaw_deg") {
        Ok(v) => v.unwrap_or(DEFAULT_INSPECT_YAW_DEG),
        Err(out) => return out,
    };
    let pitch_deg = match optional_finite_f64(&map, "pitch_deg") {
        Ok(Some(p)) if !(-89.9..=89.9).contains(&p) => {
            return ToolCallOutput::invalid_params("pitch_deg must be between -89.9 and 89.9");
        }
        Ok(Some(p)) => p,
        Ok(None) => DEFAULT_INSPECT_PITCH_DEG,
        Err(out) => return out,
    };
    let fov = match optional_finite_f64(&map, "fov") {
        Ok(Some(f)) if f <= 1.0 || f >= 179.0 => {
            return ToolCallOutput::invalid_params("fov must be strictly between 1.0 and 179.0");
        }
        Ok(Some(f)) => f,
        Ok(None) => DEFAULT_INSPECT_FOV,
        Err(out) => return out,
    };
    let near = match optional_finite_f64(&map, "near") {
        Ok(Some(n)) if n <= 0.0 => {
            return ToolCallOutput::invalid_params("near must be > 0.0");
        }
        Ok(Some(n)) => n,
        Ok(None) => DEFAULT_INSPECT_NEAR,
        Err(out) => return out,
    };
    let far = match optional_finite_f64(&map, "far") {
        Ok(Some(f)) if f <= near => {
            return ToolCallOutput::invalid_params("far must be > near");
        }
        Ok(Some(f)) => f,
        Ok(None) => {
            if DEFAULT_INSPECT_FAR <= near {
                return ToolCallOutput::invalid_params("far must be > near");
            }
            DEFAULT_INSPECT_FAR
        }
        Err(out) => return out,
    };
    let hide_ui = match optional_bool(&map, "hide_ui", false) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let settle_frames = match optional_i64(&map, "settle_frames") {
        Ok(Some(v)) if v < 0 => {
            return ToolCallOutput::invalid_params("settle_frames must be >= 0");
        }
        Ok(Some(v)) => v,
        Ok(None) => DEFAULT_SETTLE_FRAMES,
        Err(out) => return out,
    };
    let inline_image = match optional_bool(&map, "inline_image", true) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let requested_output = match optional_non_empty_str(&map, "output_path") {
        Ok(v) => v,
        Err(out) => return out,
    };

    let output_path =
        match resolve_png_output_path(manager, session_id.as_deref(), requested_output, "inspect")
            .await
        {
            Ok(p) => p,
            Err(out) => return out,
        };

    let mut params = json!({
        "output_path": output_path.to_string_lossy(),
        "yaw_deg": yaw_deg,
        "pitch_deg": pitch_deg,
        "fov": fov,
        "near": near,
        "far": far,
        "hide_ui": hide_ui,
        "settle_frames": settle_frames,
    });
    if let Some(np) = node_path {
        params["node_path"] = json!(np);
    }
    if let Some(t) = target {
        params["target"] = json!(t);
    }
    if let Some(d) = distance {
        params["distance"] = json!(d);
    }

    let (result, session_mutated) = match manager
        .call_bridge(session_id.as_deref(), "inspect_3d", params, false)
        .await
    {
        Ok(r) => r,
        Err(err) => return ToolCallOutput::from_mcp_error(&err),
    };

    finish_image_tool_output(
        result,
        session_mutated,
        "inspection_camera",
        output_path,
        inline_image,
    )
    .await
}

async fn handle_record_video(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let duration_ms = match optional_i64(&map, "duration_ms") {
        Ok(Some(d)) if !(MIN_VIDEO_DURATION_MS..=MAX_VIDEO_DURATION_MS).contains(&d) => {
            return ToolCallOutput::invalid_params(format!(
                "duration_ms must be between {MIN_VIDEO_DURATION_MS} and {MAX_VIDEO_DURATION_MS}"
            ));
        }
        Ok(v) => v,
        Err(out) => return out,
    };
    let frames_arg = match optional_i64(&map, "frames") {
        Ok(Some(f)) if !(MIN_VIDEO_FRAMES..=MAX_VIDEO_FRAMES).contains(&f) => {
            return ToolCallOutput::invalid_params(format!(
                "frames must be between {MIN_VIDEO_FRAMES} and {MAX_VIDEO_FRAMES}"
            ));
        }
        Ok(v) => v,
        Err(out) => return out,
    };
    let fps = match optional_i64(&map, "fps") {
        Ok(Some(v)) if !(MIN_VIDEO_FPS..=MAX_VIDEO_FPS).contains(&v) => {
            return ToolCallOutput::invalid_params(format!(
                "fps must be between {MIN_VIDEO_FPS} and {MAX_VIDEO_FPS}"
            ));
        }
        Ok(Some(v)) => v,
        Ok(None) => DEFAULT_VIDEO_FPS,
        Err(out) => return out,
    };
    let format = match map.get("format") {
        None | Some(Value::Null) => VideoFormat::Mp4,
        Some(Value::String(s)) => match VideoFormat::parse(s) {
            Ok(fmt) => fmt,
            Err(err) => return ToolCallOutput::invalid_params(err.to_string()),
        },
        Some(_) => return ToolCallOutput::invalid_params("format must be a string"),
    };
    let requested_output = match optional_non_empty_str(&map, "output_path") {
        Ok(v) => v,
        Err(out) => return out,
    };

    let frame_count: u64 = match frames_arg {
        Some(f) => f as u64,
        None => {
            let dur = duration_ms.unwrap_or(DEFAULT_VIDEO_DURATION_MS);
            ((dur as f64 / 1000.0) * fps as f64)
                .round()
                .clamp(MIN_VIDEO_FRAMES as f64, MAX_VIDEO_FRAMES as f64) as u64
        }
    };

    let artifacts_dir = match manager.session_artifacts_dir(session_id.as_deref()).await {
        Ok(dir) => dir,
        Err(err) => return ToolCallOutput::from_mcp_error(&err),
    };
    let seq = SHOT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let raw_path = artifacts_dir.join(format!("rec-{seq}.rgb"));
    let output_path = match resolve_requested_or_seq_path(
        requested_output,
        &artifacts_dir,
        "clip",
        seq,
        format.extension(),
    ) {
        Ok(p) => p,
        Err(out) => return out,
    };

    let rpc_timeout = Duration::from_millis(
        ((frame_count * 1000 / (fps as u64).max(1)) + VIDEO_RPC_BUFFER_MS).max(VIDEO_RPC_BUFFER_MS),
    );
    let params = json!({
        "raw_path": raw_path.to_string_lossy(),
        "frame_count": frame_count,
        "target_fps": fps,
    });

    let (result, session_mutated) = match manager
        .call_bridge_with_timeout(
            session_id.as_deref(),
            "record_frames",
            params,
            false,
            Some(rpc_timeout),
        )
        .await
    {
        Ok(r) => r,
        Err(err) => {
            let _ = tokio::fs::remove_file(&raw_path).await;
            return ToolCallOutput::from_mcp_error(&err);
        }
    };

    let width = result
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let height = result
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    if width == 0 || height == 0 {
        let _ = tokio::fs::remove_file(&raw_path).await;
        return ToolCallOutput::from_mcp_error(&McpError::Config(format!(
            "bridge returned invalid recorded video dimensions: {width}x{height}"
        )));
    }

    let frames_captured = result
        .get("frames_captured")
        .and_then(Value::as_u64)
        .unwrap_or(frame_count);
    let actual_fps = result
        .get("actual_fps")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let elapsed_ms = result
        .get("elapsed_ms")
        .cloned()
        .unwrap_or_else(|| json!(0));

    let bytes = match encode_raw_rgb_video(
        &raw_path,
        width,
        height,
        fps as f64,
        &output_path,
        format,
    )
    .await
    {
        Ok(b) => b,
        Err(err) => return ToolCallOutput::from_mcp_error(&err),
    };

    ToolCallOutput::ok_json(json!({
        "path": output_path.to_string_lossy(),
        "format": format.as_str(),
        "resolution": [width, height],
        "frames_captured": frames_captured,
        "target_fps": fps,
        "actual_fps": actual_fps,
        "elapsed_ms": elapsed_ms,
        "bytes": bytes,
        "session_mutated": session_mutated,
        "evidence_class": "observed",
    }))
}

async fn handle_get_logs(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let since_cursor = match optional_u64(&map, "since_cursor") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let level = match optional_non_empty_str(&map, "level") {
        Ok(Some(raw)) => {
            let lower = raw.to_ascii_lowercase();
            if !matches!(
                lower.as_str(),
                "all" | "warnings" | "warning" | "errors" | "error" | "info"
            ) {
                return ToolCallOutput::invalid_params(format!(
                    "invalid log level '{raw}'; expected all, warnings, or errors"
                ));
            }
            lower
        }
        Ok(None) => "all".to_string(),
        Err(out) => return out,
    };
    let limit = match optional_u64(&map, "limit") {
        Ok(Some(n)) => match usize::try_from(n) {
            Ok(v) => v,
            Err(_) => return ToolCallOutput::invalid_params("limit exceeds usize range"),
        },
        Ok(None) => DEFAULT_LOG_LIMIT,
        Err(out) => return out,
    };

    match manager
        .get_logs(session_id.as_deref(), since_cursor, &level, limit)
        .await
    {
        Ok(res) => {
            let mut val = serde_json::to_value(&res).unwrap_or_else(|_| json!({}));
            attach_observed_evidence(&mut val);
            ToolCallOutput::ok_json(val)
        }
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_click(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    if let Err(out) = validate_optional_number(&map, "x").and(validate_optional_number(&map, "y")) {
        return out;
    }
    let mut bridge_params = map;
    bridge_params.remove("session_id");
    call_bridge_json(
        manager,
        session_id.as_deref(),
        "click",
        Value::Object(bridge_params),
        false,
    )
    .await
}

async fn handle_hover(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    if let Err(out) = validate_optional_number(&map, "x").and(validate_optional_number(&map, "y")) {
        return out;
    }
    let park = match optional_bool(&map, "park", false) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let force = match optional_bool(&map, "force", false) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let dwell_ms = match optional_i64(&map, "dwell_ms") {
        Ok(Some(d)) if !(0..=MAX_HOVER_DWELL_MS).contains(&d) => {
            return ToolCallOutput::invalid_params(format!(
                "dwell_ms must be between 0 and {MAX_HOVER_DWELL_MS}"
            ));
        }
        Ok(Some(d)) => d,
        Ok(None) => 0,
        Err(out) => return out,
    };
    let settle_frames = match optional_i64(&map, "settle_frames") {
        Ok(Some(f)) if f < 0 => {
            return ToolCallOutput::invalid_params("settle_frames must be >= 0");
        }
        Ok(Some(f)) => f,
        Ok(None) => DEFAULT_HOVER_SETTLE_FRAMES,
        Err(out) => return out,
    };

    let mut bridge_params = map;
    bridge_params.remove("session_id");
    bridge_params.insert("park".to_string(), json!(park));
    bridge_params.insert("force".to_string(), json!(force));
    bridge_params.insert("dwell_ms".to_string(), json!(dwell_ms));
    bridge_params.insert("settle_frames".to_string(), json!(settle_frames));

    let rpc_timeout = Duration::from_millis((dwell_ms as u64).saturating_add(HOVER_RPC_BUFFER_MS));
    match manager
        .call_bridge_with_timeout(
            session_id.as_deref(),
            "hover",
            Value::Object(bridge_params),
            false,
            Some(rpc_timeout),
        )
        .await
    {
        Ok((result, _)) => ToolCallOutput::ok_json(result),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_type(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let text = match require_str(&map, "text") {
        Ok(t) => t,
        Err(out) => return out,
    };
    let node_path = match optional_non_empty_str(&map, "node_path") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let clear_first = match optional_bool(&map, "clear_first", false) {
        Ok(v) => v,
        Err(out) => return out,
    };
    let submit = match optional_bool(&map, "submit", false) {
        Ok(v) => v,
        Err(out) => return out,
    };

    let mut params = json!({
        "text": text,
        "clear_first": clear_first,
        "submit": submit,
    });
    if let Some(np) = node_path {
        params["node_path"] = json!(np);
    }

    call_bridge_json(manager, session_id.as_deref(), "type", params, false).await
}

async fn handle_key(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let key = match require_non_empty_str(&map, "key") {
        Ok(k) => k,
        Err(out) => return out,
    };
    let modifiers = match optional_string_array(&map, "modifiers") {
        Ok(Some(m)) => m,
        Ok(None) => Vec::new(),
        Err(out) => return out,
    };
    let repeat = match optional_i64(&map, "repeat") {
        Ok(Some(r)) if r < 1 => return ToolCallOutput::invalid_params("repeat must be >= 1"),
        Ok(Some(r)) => r,
        Ok(None) => 1,
        Err(out) => return out,
    };

    let params = json!({
        "key": key,
        "modifiers": modifiers,
        "repeat": repeat,
    });
    call_bridge_json(manager, session_id.as_deref(), "key", params, false).await
}

async fn handle_scroll(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let direction = match require_non_empty_str(&map, "direction") {
        Ok(d) => d,
        Err(out) => return out,
    };
    if let Err(out) = validate_optional_number(&map, "x").and(validate_optional_number(&map, "y")) {
        return out;
    }
    let steps = match optional_i64(&map, "steps") {
        Ok(Some(s)) if s < 1 => return ToolCallOutput::invalid_params("steps must be >= 1"),
        Ok(Some(s)) => s,
        Ok(None) => DEFAULT_SCROLL_STEPS,
        Err(out) => return out,
    };

    let mut bridge_params = map;
    bridge_params.remove("session_id");
    bridge_params.insert("direction".to_string(), json!(direction));
    bridge_params.insert("steps".to_string(), json!(steps));

    call_bridge_json(
        manager,
        session_id.as_deref(),
        "scroll",
        Value::Object(bridge_params),
        false,
    )
    .await
}

async fn handle_drag(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    for endpoint_key in ["from", "to"] {
        let Some(Value::Object(ep)) = map.get(endpoint_key) else {
            return ToolCallOutput::invalid_params(format!(
                "{endpoint_key} must be an object with node_path or x+y"
            ));
        };
        if let Err(out) = validate_optional_number(ep, "x").and(validate_optional_number(ep, "y")) {
            return out;
        }
    }
    let steps = match optional_i64(&map, "steps") {
        Ok(Some(s)) if s < 1 => return ToolCallOutput::invalid_params("steps must be >= 1"),
        Ok(Some(s)) => s,
        Ok(None) => DEFAULT_DRAG_STEPS,
        Err(out) => return out,
    };

    let mut bridge_params = map;
    bridge_params.remove("session_id");
    bridge_params.insert("steps".to_string(), json!(steps));

    call_bridge_json(
        manager,
        session_id.as_deref(),
        "drag",
        Value::Object(bridge_params),
        false,
    )
    .await
}

async fn handle_wait_until(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let condition = match require_non_empty_str(&map, "condition") {
        Ok(c) => c,
        Err(out) => return out,
    };
    let tolerance = match map.get("tolerance") {
        None | Some(Value::Null) => DEFAULT_PROPERTY_TOLERANCE,
        Some(Value::Number(n)) => {
            let Some(v) = n.as_f64() else {
                return ToolCallOutput::invalid_params("tolerance must be a finite number");
            };
            if !v.is_finite() || v < 0.0 {
                return ToolCallOutput::invalid_params("tolerance must be >= 0");
            }
            v
        }
        Some(_) => return ToolCallOutput::invalid_params("tolerance must be a number"),
    };
    if condition == "property_equals" {
        if let Err(out) = require_non_empty_str(&map, "node_path") {
            return out;
        }
        if let Err(out) = require_non_empty_str(&map, "property") {
            return out;
        }
    }
    let timeout_ms = match optional_i64(&map, "timeout_ms") {
        Ok(Some(t)) if t < 1 => {
            return ToolCallOutput::invalid_params("timeout_ms must be >= 1");
        }
        Ok(Some(t)) if (t as u64) > MAX_WAIT_TIMEOUT_MS => {
            return ToolCallOutput::invalid_params(format!(
                "timeout_ms must be <= {MAX_WAIT_TIMEOUT_MS}"
            ));
        }
        Ok(Some(t)) => t as u64,
        Ok(None) => DEFAULT_WAIT_TIMEOUT_MS,
        Err(out) => return out,
    };

    let mut bridge_params = map;
    bridge_params.remove("session_id");
    bridge_params.insert("condition".to_string(), json!(condition));
    bridge_params.insert("timeout_ms".to_string(), json!(timeout_ms));
    bridge_params.insert("tolerance".to_string(), json!(tolerance));

    let rpc_timeout = Duration::from_millis(timeout_ms.saturating_add(WAIT_RPC_BUFFER_MS));
    match manager
        .call_bridge_with_timeout(
            session_id.as_deref(),
            "wait_until",
            Value::Object(bridge_params),
            false,
            Some(rpc_timeout),
        )
        .await
    {
        Ok((result, _)) => ToolCallOutput::ok_json(result),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_get_property(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let node_path = match require_non_empty_str(&map, "node_path") {
        Ok(p) => p,
        Err(out) => return out,
    };
    let property = match require_non_empty_str(&map, "property") {
        Ok(p) => p,
        Err(out) => return out,
    };

    let params = json!({
        "node_path": node_path,
        "property": property,
    });
    call_bridge_json(
        manager,
        session_id.as_deref(),
        "get_property",
        params,
        false,
    )
    .await
}

async fn handle_call(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let node_path = match require_non_empty_str(&map, "node_path") {
        Ok(p) => p,
        Err(out) => return out,
    };
    let method = match require_non_empty_str(&map, "method") {
        Ok(m) => m,
        Err(out) => return out,
    };
    let args = match map.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr.clone(),
        Some(_) => return ToolCallOutput::invalid_params("args must be a JSON array"),
    };

    let params = json!({
        "node_path": node_path,
        "method": method,
        "args": args,
    });

    match manager
        .call_bridge(session_id.as_deref(), "call", params, true)
        .await
    {
        Ok((mut result, session_mutated)) => {
            if let Some(obj) = result.as_object_mut() {
                obj.insert("evidence_class".to_string(), json!("state_mutated"));
                obj.insert("session_mutated".to_string(), json!(session_mutated));
            }
            ToolCallOutput::ok_json(result)
        }
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn handle_get_metrics(manager: &SessionManager, map: Map<String, Value>) -> ToolCallOutput {
    let session_id = match optional_non_empty_str(&map, "session_id") {
        Ok(v) => v,
        Err(out) => return out,
    };
    let frames = match optional_i64(&map, "frames") {
        Ok(Some(f)) if !(1..=MAX_METRICS_FRAMES).contains(&f) => {
            return ToolCallOutput::invalid_params(format!(
                "frames must be between 1 and {MAX_METRICS_FRAMES}"
            ));
        }
        Ok(Some(f)) => f,
        Ok(None) => DEFAULT_METRICS_FRAMES,
        Err(out) => return out,
    };

    let rpc_timeout = Duration::from_millis(((frames as u64) * 100 + 5_000).max(10_000));
    let params = json!({
        "frames": frames,
    });

    match manager
        .call_bridge_with_timeout(
            session_id.as_deref(),
            "get_metrics",
            params,
            false,
            Some(rpc_timeout),
        )
        .await
    {
        Ok((result, _)) => ToolCallOutput::ok_json(result),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

async fn call_bridge_json(
    manager: &SessionManager,
    session_id: Option<&str>,
    method: &str,
    params: Value,
    mutates_state: bool,
) -> ToolCallOutput {
    match manager
        .call_bridge(session_id, method, params, mutates_state)
        .await
    {
        Ok((result, _)) => ToolCallOutput::ok_json(result),
        Err(err) => ToolCallOutput::from_mcp_error(&err),
    }
}

fn session_info_output(info: &SessionInfo) -> ToolCallOutput {
    let mut val = serde_json::to_value(info).unwrap_or_else(|_| json!({}));
    attach_observed_evidence(&mut val);
    ToolCallOutput::ok_json(val)
}

fn attach_observed_evidence(val: &mut Value) {
    if let Some(obj) = val.as_object_mut() {
        obj.entry("evidence_class".to_string())
            .or_insert_with(|| json!("observed"));
    }
}

fn require_object_args(args: Value) -> std::result::Result<Map<String, Value>, ToolCallOutput> {
    match args {
        Value::Null => Ok(Map::new()),
        Value::Object(m) => Ok(m),
        _ => Err(ToolCallOutput::invalid_params(
            "tool arguments must be a JSON object",
        )),
    }
}

fn require_str(map: &Map<String, Value>, key: &str) -> std::result::Result<String, ToolCallOutput> {
    match map.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a string"
        ))),
        None => Err(ToolCallOutput::invalid_params(format!("{key} is required"))),
    }
}

fn require_non_empty_str(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<String, ToolCallOutput> {
    let s = require_str(map, key)?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a non-empty string"
        )));
    }
    Ok(trimmed.to_string())
}

fn optional_non_empty_str(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<String>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a string"
        ))),
    }
}

fn optional_bool(
    map: &Map<String, Value>,
    key: &str,
    default: bool,
) -> std::result::Result<bool, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a boolean"
        ))),
    }
}

fn optional_u64(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<u64>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
            ToolCallOutput::invalid_params(format!("{key} must be an integer >= 0"))
        }),
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be an integer"
        ))),
    }
}

fn optional_i64(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<i64>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| ToolCallOutput::invalid_params(format!("{key} must be an integer"))),
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be an integer"
        ))),
    }
}

fn validate_optional_number(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<(), ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) | Some(Value::Number(_)) => Ok(()),
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a number"
        ))),
    }
}

fn optional_finite_f64(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<f64>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(v) if v.is_finite() => Ok(Some(v)),
            _ => Err(ToolCallOutput::invalid_params(format!(
                "{key} must be a finite number"
            ))),
        },
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a number"
        ))),
    }
}

fn optional_vec3(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<[f64; 3]>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            if arr.len() != 3 {
                return Err(ToolCallOutput::invalid_params(format!(
                    "{key} must be a 3-element array [x, y, z]"
                )));
            }
            let mut out = [0.0_f64; 3];
            for (idx, item) in arr.iter().enumerate() {
                match item.as_f64() {
                    Some(v) if v.is_finite() => out[idx] = v,
                    _ => {
                        return Err(ToolCallOutput::invalid_params(format!(
                            "{key}[{idx}] must be a finite number"
                        )));
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be a 3-element array [x, y, z]"
        ))),
    }
}

fn optional_string_array(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<Vec<String>>, ToolCallOutput> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => {
                        return Err(ToolCallOutput::invalid_params(format!(
                            "{key} items must be strings"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(ToolCallOutput::invalid_params(format!(
            "{key} must be an array of strings"
        ))),
    }
}

fn parse_renderer_mode(raw: &str) -> std::result::Result<RendererMode, ToolCallOutput> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(RendererMode::Auto),
        "metal" => Ok(RendererMode::Metal),
        "vulkan" => Ok(RendererMode::Vulkan),
        "opengl3" => Ok(RendererMode::Opengl3),
        "software_vulkan" => Ok(RendererMode::SoftwareVulkan),
        "software_gl" => Ok(RendererMode::SoftwareGl),
        other => Err(ToolCallOutput::invalid_params(format!(
            "invalid renderer '{other}'; expected auto, metal, vulkan, opengl3, software_vulkan, or software_gl"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn test_parse_metal_renderer() {
        assert_eq!(parse_renderer_mode("metal").unwrap(), RendererMode::Metal);
        assert!(
            parse_renderer_mode("invalid").unwrap_err().content[0]["text"]
                .as_str()
                .unwrap()
                .contains("metal")
        );
    }

    #[test]
    fn test_tool_definitions_contain_all_22_tools_with_schemas() {
        let defs = tool_definitions();
        assert_eq!(defs.len(), 22);

        let expected: BTreeSet<&str> = [
            "godot_launch",
            "godot_list_sessions",
            "godot_reload",
            "godot_resize",
            "godot_stop",
            "godot_get_ui_tree",
            "godot_get_scene_tree",
            "godot_audit_layout",
            "godot_screenshot",
            "godot_inspect_3d",
            "godot_record_video",
            "godot_get_logs",
            "godot_get_metrics",
            "godot_click",
            "godot_hover",
            "godot_type",
            "godot_key",
            "godot_scroll",
            "godot_drag",
            "godot_wait_until",
            "godot_get_property",
            "godot_call",
        ]
        .into_iter()
        .collect();

        let actual: BTreeSet<&str> = defs
            .iter()
            .map(|t| {
                assert_eq!(t["inputSchema"]["type"], "object");
                assert!(!t["description"].as_str().unwrap_or("").is_empty());
                t["name"].as_str().unwrap()
            })
            .collect();

        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn test_dispatch_tool_validation_and_unknown_tool() {
        let manager = SessionManager::new(None);

        let unknown = dispatch_tool(&manager, "nope", json!({})).await;
        assert!(unknown.is_error);
        let payload: Value =
            serde_json::from_str(unknown.content[0]["text"].as_str().unwrap()).expect("valid json");
        assert_eq!(payload["error"], "unknown_tool");

        let bad_args = dispatch_tool(&manager, "godot_list_sessions", json!(123)).await;
        assert!(bad_args.is_error);

        let empty_list = dispatch_tool(&manager, "godot_list_sessions", json!({})).await;
        assert!(!empty_list.is_error);
        let list_payload: Value =
            serde_json::from_str(empty_list.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(list_payload["evidence_class"], "observed");
        assert_eq!(list_payload["sessions"], json!([]));

        let bad_call = dispatch_tool(
            &manager,
            "godot_call",
            json!({ "node_path": "/root/A", "method": "foo", "args": "not-array" }),
        )
        .await;
        assert!(bad_call.is_error);

        let wait_too_small = dispatch_tool(
            &manager,
            "godot_wait_until",
            json!({ "condition": "frames", "timeout_ms": 0 }),
        )
        .await;
        assert!(wait_too_small.is_error);

        let wait_too_large = dispatch_tool(
            &manager,
            "godot_wait_until",
            json!({ "condition": "frames", "timeout_ms": 600_001 }),
        )
        .await;
        assert!(wait_too_large.is_error);
        let wait_err: Value =
            serde_json::from_str(wait_too_large.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(wait_err["error"], "invalid_params");

        for bad_hover in [
            json!({ "node_path": "%ActionButton", "dwell_ms": -1 }),
            json!({ "node_path": "%ActionButton", "dwell_ms": 5001 }),
            json!({ "node_path": "%ActionButton", "settle_frames": -1 }),
        ] {
            let out = dispatch_tool(&manager, "godot_hover", bad_hover).await;
            assert!(out.is_error);
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(err["error"], "invalid_params");
        }

        let bad_max_nodes =
            dispatch_tool(&manager, "godot_get_ui_tree", json!({ "max_nodes": 0 })).await;
        assert!(bad_max_nodes.is_error);
        let max_nodes_err: Value =
            serde_json::from_str(bad_max_nodes.content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(max_nodes_err["error"], "invalid_params");

        for bad_prop_wait in [
            json!({ "condition": "property_equals", "property": "text", "value": "x" }),
            json!({ "condition": "property_equals", "node_path": "/root/Main", "value": "x" }),
            json!({
                "condition": "property_equals",
                "node_path": "/root/Main",
                "property": "modulate.a",
                "value": 1.0,
                "tolerance": -0.1
            }),
        ] {
            let out = dispatch_tool(&manager, "godot_wait_until", bad_prop_wait).await;
            assert!(out.is_error);
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(err["error"], "invalid_params");
        }

        for bad_resize in [
            json!({}),
            json!({ "width": 800 }),
            json!({ "height": 600 }),
            json!({ "width": 32, "height": 600 }),
            json!({ "width": 9000, "height": 600 }),
            json!({ "width": 800, "height": 32 }),
            json!({ "width": 800, "height": 5000 }),
            json!({ "resolution": "32x600" }),
            json!({ "resolution": "9000x5000" }),
            json!({ "resolution": "bad" }),
            json!({ "resolution": "800x600", "settle_frames": -1 }),
            json!({ "resolution": "800x600", "width": 1280, "height": 720 }),
        ] {
            let out = dispatch_tool(&manager, "godot_resize", bad_resize.clone()).await;
            assert!(out.is_error, "expected invalid_params for {bad_resize}");
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                err["error"], "invalid_params",
                "expected invalid_params error code for {bad_resize}, got {err}"
            );
        }

        for bad_metrics in [
            json!({ "frames": 0 }),
            json!({ "frames": 301 }),
            json!({ "frames": -5 }),
            json!({ "frames": 10.5 }),
            json!({ "frames": "ten" }),
        ] {
            let out = dispatch_tool(&manager, "godot_get_metrics", bad_metrics.clone()).await;
            assert!(out.is_error, "expected invalid_params for {bad_metrics}");
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                err["error"], "invalid_params",
                "expected invalid_params error code for {bad_metrics}, got {err}"
            );
        }

        for bad_scene_tree in [json!({ "max_depth": 0 }), json!({ "max_nodes": 0 })] {
            let out = dispatch_tool(&manager, "godot_get_scene_tree", bad_scene_tree.clone()).await;
            assert!(out.is_error, "expected invalid_params for {bad_scene_tree}");
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                err["error"], "invalid_params",
                "expected invalid_params error code for {bad_scene_tree}, got {err}"
            );
        }

        for bad_inspect in [
            json!({}),
            json!({ "target": [1.0, 2.0] }),
            json!({ "target": [1.0, "bad", 3.0] }),
            json!({ "target": [0.0, 0.0, 0.0], "distance": 0.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "distance": -1.5 }),
            json!({ "target": [0.0, 0.0, 0.0], "fov": 1.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "fov": 179.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "near": 0.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "near": -0.1 }),
            json!({ "target": [0.0, 0.0, 0.0], "near": 5.0, "far": 5.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "near": 5.0, "far": 2.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "pitch_deg": 90.0 }),
            json!({ "target": [0.0, 0.0, 0.0], "pitch_deg": -90.0 }),
        ] {
            let out = dispatch_tool(&manager, "godot_inspect_3d", bad_inspect.clone()).await;
            assert!(out.is_error, "expected invalid_params for {bad_inspect}");
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                err["error"], "invalid_params",
                "expected invalid_params error code for {bad_inspect}, got {err}"
            );
        }

        for bad_video in [
            json!({ "duration_ms": 50 }),
            json!({ "duration_ms": 30_001 }),
            json!({ "frames": 1 }),
            json!({ "frames": 601 }),
            json!({ "fps": 0 }),
            json!({ "fps": 61 }),
            json!({ "format": "avi" }),
        ] {
            let out = dispatch_tool(&manager, "godot_record_video", bad_video.clone()).await;
            assert!(out.is_error, "expected invalid_params for {bad_video}");
            let err: Value =
                serde_json::from_str(out.content[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                err["error"], "invalid_params",
                "expected invalid_params error code for {bad_video}, got {err}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_launch_omitted_or_auto_renderer_keeps_auto_and_respects_config_preference_with_cascade()
    {
        use crate::config::{BackendKind, DisplayConfig};
        use crate::display::{plan_backend_attempts_with_preferred, BackendAttempt};

        let weston_cfg = AppConfig {
            display: DisplayConfig {
                preferred_backend: BackendKind::LinuxWestonGl,
                preferred_renderer: RendererMode::Vulkan,
                ..DisplayConfig::default()
            },
            ..AppConfig::default()
        };

        let omitted_map = serde_json::from_value(json!({
            "project_path": "/tmp/proj"
        }))
        .unwrap();
        let omitted_opts = parse_launch_options(Some(&weston_cfg), omitted_map).unwrap();
        assert_eq!(omitted_opts.renderer, RendererMode::Auto);

        let auto_map = serde_json::from_value(json!({
            "project_path": "/tmp/proj",
            "renderer": "auto"
        }))
        .unwrap();
        let auto_opts = parse_launch_options(Some(&weston_cfg), auto_map).unwrap();
        assert_eq!(auto_opts.renderer, RendererMode::Auto);

        assert_eq!(
            plan_backend_attempts_with_preferred(
                weston_cfg.display.preferred_backend,
                weston_cfg.display.preferred_renderer,
                omitted_opts.renderer,
            )
            .unwrap(),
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

        let xvfb_cfg = AppConfig {
            display: DisplayConfig {
                preferred_backend: BackendKind::LinuxXvfb,
                preferred_renderer: RendererMode::SoftwareGl,
                ..DisplayConfig::default()
            },
            ..AppConfig::default()
        };
        let xvfb_map = serde_json::from_value(json!({
            "project_path": "/tmp/proj"
        }))
        .unwrap();
        let xvfb_opts = parse_launch_options(Some(&xvfb_cfg), xvfb_map).unwrap();
        assert_eq!(xvfb_opts.renderer, RendererMode::Auto);
        let xvfb_attempts = plan_backend_attempts_with_preferred(
            xvfb_cfg.display.preferred_backend,
            xvfb_cfg.display.preferred_renderer,
            xvfb_opts.renderer,
        )
        .unwrap();
        assert_eq!(
            xvfb_attempts[0],
            BackendAttempt {
                backend: BackendKind::LinuxXvfb,
                renderer: RendererMode::SoftwareGl,
            }
        );
        assert!(xvfb_attempts.len() > 1);

        let explicit_map = serde_json::from_value(json!({
            "project_path": "/tmp/proj",
            "renderer": "vulkan"
        }))
        .unwrap();
        let explicit_opts = parse_launch_options(Some(&weston_cfg), explicit_map).unwrap();
        assert_eq!(explicit_opts.renderer, RendererMode::Vulkan);
        assert_eq!(
            plan_backend_attempts_with_preferred(
                weston_cfg.display.preferred_backend,
                weston_cfg.display.preferred_renderer,
                explicit_opts.renderer,
            )
            .unwrap(),
            vec![BackendAttempt {
                backend: BackendKind::LinuxWestonGl,
                renderer: RendererMode::Vulkan,
            }]
        );
    }
}
