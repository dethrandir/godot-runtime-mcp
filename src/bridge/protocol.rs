use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use crate::error::{McpError, Result};

pub const MAX_HELLO_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_BRIDGE_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeHello {
    pub token: String,
    pub godot_version: String,
    pub display_driver: String,
    pub rendering_driver: String,
    #[serde(default)]
    pub gpu_device: Option<String>,
    pub viewport_size: [u32; 2],
    pub window_size: [u32; 2],
    pub scene: String,
    #[serde(default)]
    pub bootstrap_warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct JsonRpcRequest<'a> {
    pub jsonrpc: &'static str,
    pub id: u64,
    pub method: &'a str,
    pub params: Value,
}

#[derive(Debug, Deserialize)]
pub(crate) struct JsonRpcHelloEnvelope {
    #[serde(default)]
    pub jsonrpc: Option<String>,
    pub method: String,
    pub params: BridgeHello,
}

#[derive(Debug, Deserialize)]
pub(crate) struct JsonRpcErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct JsonRpcResponse {
    #[serde(default)]
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<JsonRpcErrorObject>,
}

pub(crate) fn is_disconnect_io_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// Reads a single `\n`-terminated NDJSON frame into `buf` without allowing
/// unbounded allocation beyond `max_bytes`.
pub(crate) async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    loop {
        let available = match reader.fill_buf().await {
            Ok(avail) => avail,
            Err(err) if is_disconnect_io_error(&err) => {
                return Err(McpError::BridgeDisconnected(err.to_string()));
            }
            Err(err) => return Err(McpError::Io(err)),
        };

        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(McpError::BridgeDisconnected(
                "bridge closed connection mid-frame".to_string(),
            ));
        }

        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take_len = newline_pos + 1;
            if buf.len() + take_len > max_bytes {
                return Err(McpError::BridgeRpc {
                    code: -32000,
                    message: format!("bridge frame exceeded maximum size of {max_bytes} bytes"),
                    data: None,
                });
            }
            buf.extend_from_slice(&available[..take_len]);
            reader.consume(take_len);
            return Ok(Some(std::mem::take(buf)));
        }

        if buf.len() + available.len() > max_bytes {
            return Err(McpError::BridgeRpc {
                code: -32000,
                message: format!("bridge frame exceeded maximum size of {max_bytes} bytes"),
                data: None,
            });
        }

        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}
