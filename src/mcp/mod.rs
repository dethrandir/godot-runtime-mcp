pub mod tools;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::config::AppConfig;
use crate::error::{McpError, Result};
use crate::session::SessionManager;

pub use tools::{dispatch_tool, tool_definitions, ToolCallOutput};

const PROTOCOL_2024_11_05: &str = "2024-11-05";
const PROTOCOL_2025_03_26: &str = "2025-03-26";

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_INVALID_PARAMS: i64 = -32602;

pub async fn run_stdio_server(config: Option<AppConfig>) -> Result<()> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    run_stdio_server_with_io(stdin, stdout, config).await
}

pub async fn run_stdio_server_with_io<R, W>(
    stdin: R,
    stdout: W,
    config: Option<AppConfig>,
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let manager = SessionManager::new(config.clone());
    let mut reader = BufReader::new(stdin);
    let mut writer = stdout;

    let shutdown = wait_for_shutdown_signal();
    tokio::pin!(shutdown);

    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = tokio::select! {
            res = reader.read_line(&mut line) => match res {
                Ok(n) => n,
                Err(err) => {
                    eprintln!("godot-runtime-mcp: stdin read error: {err}");
                    break;
                }
            },
            _ = &mut shutdown => {
                eprintln!("godot-runtime-mcp: shutdown signal received");
                break;
            }
        };

        if bytes_read == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let response_opt = tokio::select! {
            resp = handle_rpc_line(&manager, config.as_ref(), trimmed) => resp,
            _ = &mut shutdown => {
                eprintln!("godot-runtime-mcp: shutdown signal received during request");
                break;
            }
        };

        if let Some(resp) = response_opt {
            let serialized = serde_json::to_string(&resp)
                .map_err(|e| McpError::Io(std::io::Error::other(e.to_string())))?;
            writer.write_all(serialized.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }

    manager.shutdown_all().await;
    Ok(())
}

async fn handle_rpc_line(
    manager: &SessionManager,
    config: Option<&AppConfig>,
    line: &str,
) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("Parse error: {err}"),
            ));
        }
    };

    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: JSON-RPC message must be an object",
        ));
    };

    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);

    if let Some(version) = obj.get("jsonrpc") {
        if version.as_str() != Some("2.0") {
            return has_id.then(|| {
                jsonrpc_error(
                    id,
                    JSONRPC_INVALID_REQUEST,
                    "Invalid Request: jsonrpc must be \"2.0\"",
                )
            });
        }
    }

    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return has_id.then(|| {
            jsonrpc_error(
                id,
                JSONRPC_INVALID_REQUEST,
                "Invalid Request: missing string method",
            )
        });
    };

    if !has_id || (method.starts_with("notifications/") && id.is_null()) {
        // Notifications never receive a JSON-RPC response.
        return None;
    }

    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    let resp = match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str);
            let negotiated = match requested {
                Some(PROTOCOL_2024_11_05) => PROTOCOL_2024_11_05,
                Some(PROTOCOL_2025_03_26) => PROTOCOL_2025_03_26,
                _ => PROTOCOL_2025_03_26,
            };
            jsonrpc_result(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {}
                    },
                    "serverInfo": {
                        "name": "godot-runtime-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            )
        }
        "ping" => jsonrpc_result(id, json!({})),
        "tools/list" => jsonrpc_result(
            id,
            json!({
                "tools": tools::tool_definitions(),
            }),
        ),
        "tools/call" => {
            let Some(params_obj) = params.as_object() else {
                return Some(jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "Invalid params: tools/call params must be an object",
                ));
            };
            let Some(tool_name) = params_obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "Invalid params: tools/call requires non-empty string name",
                ));
            };

            let arguments = match params_obj.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return Some(jsonrpc_error(
                        id,
                        JSONRPC_INVALID_PARAMS,
                        "Invalid params: tools/call arguments must be an object",
                    ));
                }
            };

            let output =
                tools::dispatch_tool_with_config(manager, config, tool_name, arguments).await;
            jsonrpc_result(
                id,
                json!({
                    "content": output.content,
                    "isError": output.is_error,
                }),
            )
        }
        other => jsonrpc_error(
            id,
            JSONRPC_METHOD_NOT_FOUND,
            format!("Method not found: {other}"),
        ),
    };

    Some(resp)
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

#[cfg(unix)]
async fn wait_for_shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let sigterm = signal(SignalKind::terminate());
    match sigterm {
        Ok(mut term) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        }
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn test_stdio_loop_ignores_notifications_and_handles_eof() {
        let (mut client_tx, server_rx) = tokio::io::duplex(4096);
        let (server_tx, mut client_rx) = tokio::io::duplex(4096);

        let server = tokio::spawn(async move {
            run_stdio_server_with_io(server_rx, server_tx, None)
                .await
                .unwrap();
        });

        client_tx
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
                  {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
            )
            .await
            .unwrap();
        client_tx.shutdown().await.unwrap();
        drop(client_tx);

        let mut reader = BufReader::new(&mut client_rx);
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.unwrap();
        assert!(n > 0);
        let val: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(val["id"], 1);
        assert_eq!(val["result"], json!({}));

        line.clear();
        let eof = reader.read_line(&mut line).await.unwrap();
        assert_eq!(eof, 0);

        server.await.unwrap();
    }
}
