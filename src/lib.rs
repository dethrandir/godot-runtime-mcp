pub mod bridge;
pub mod config;
pub mod display;
pub mod error;
pub mod mcp;
pub mod probe;
pub mod session;
pub mod setup;
pub mod video;

pub use config::{
    default_config_path, discover_godot_executables, load_config, resolve_godot_executable,
    save_config, AppConfig, BackendKind, DiscoveredGodot, DisplayConfig, GodotConfig, RendererMode,
    Resolution, SessionConfig,
};
pub use error::{McpError, Result};
