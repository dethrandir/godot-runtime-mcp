use serde_json::{json, Value};

pub type Result<T> = std::result::Result<T, McpError>;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("Godot executable not found: {0}")]
    GodotNotFound(String),

    #[error("display backend error: {0}")]
    DisplayBackend(String),

    #[error("unsupported in v1: {0}")]
    UnsupportedInV1(String),

    #[error("bridge authentication error: {0}")]
    BridgeAuth(String),

    #[error("bridge disconnected: {0}")]
    BridgeDisconnected(String),

    #[error("bridge RPC error ({code}): {message}")]
    BridgeRpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },

    #[error("operation timed out: {0}")]
    Timeout(String),

    #[error("session not found: {0}")]
    SessionNotFound(String),

    #[error("ambiguous session: {0}")]
    AmbiguousSession(String),

    #[error("process crashed: {0}")]
    ProcessCrashed(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl McpError {
    pub fn error_code(&self) -> &'static str {
        match self {
            McpError::Config(_) => "config_error",
            McpError::GodotNotFound(_) => "godot_not_found",
            McpError::DisplayBackend(_) => "display_backend_error",
            McpError::UnsupportedInV1(_) => "unsupported_in_v1",
            McpError::BridgeAuth(_) => "bridge_auth_error",
            McpError::BridgeDisconnected(_) => "bridge_disconnected",
            McpError::BridgeRpc { .. } => "bridge_rpc_error",
            McpError::Timeout(_) => "timeout",
            McpError::SessionNotFound(_) => "session_not_found",
            McpError::AmbiguousSession(_) => "ambiguous_session",
            McpError::ProcessCrashed(_) => "process_crashed",
            McpError::Io(_) => "io_error",
        }
    }

    pub fn to_error_json(&self) -> Value {
        match self {
            McpError::BridgeRpc {
                code,
                message,
                data,
            } => json!({
                "error": self.error_code(),
                "rpc_code": code,
                "message": message,
                "data": data,
            }),
            _ => json!({
                "error": self.error_code(),
                "message": self.to_string(),
            }),
        }
    }
}
