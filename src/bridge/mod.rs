pub mod protocol;

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::error::{McpError, Result};
use protocol::{
    is_disconnect_io_error, read_bounded_line, JsonRpcHelloEnvelope, JsonRpcRequest,
    JsonRpcResponse,
};
pub use protocol::{BridgeHello, MAX_BRIDGE_FRAME_BYTES, MAX_HELLO_FRAME_BYTES};

const MAX_PENDING_HELLO_PEERS: usize = 64;

#[derive(Debug)]
pub struct BridgeListener {
    listener: TcpListener,
    port: u16,
    token: String,
}

impl BridgeListener {
    pub async fn bind() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let token = generate_token();
        Ok(Self {
            listener,
            port,
            token,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub async fn accept_hello(self, timeout: Duration) -> Result<(BridgeClient, BridgeHello)> {
        let deadline = Instant::now() + timeout;
        let mut join_set = JoinSet::new();
        let mut last_rejection: Option<McpError> = None;

        loop {
            if Instant::now() >= deadline {
                break;
            }

            tokio::select! {
                accept_res = tokio::time::timeout_at(deadline, self.listener.accept()), if join_set.len() < MAX_PENDING_HELLO_PEERS => {
                    match accept_res {
                        Ok(Ok((stream, _addr))) => {
                            let expected = self.token.clone();
                            join_set.spawn(async move {
                                validate_hello_peer(stream, &expected, deadline).await
                            });
                        }
                        Ok(Err(err)) => {
                            join_set.abort_all();
                            return Err(McpError::Io(err));
                        }
                        Err(_elapsed) => break,
                    }
                }
                Some(join_res) = join_set.join_next(), if !join_set.is_empty() => {
                    match join_res {
                        Ok(Ok(accepted)) => {
                            join_set.abort_all();
                            return Ok(accepted);
                        }
                        Ok(Err(err)) => {
                            last_rejection = Some(err);
                        }
                        Err(_join_err) => {}
                    }
                }
                _ = tokio::time::sleep_until(deadline), if join_set.len() >= MAX_PENDING_HELLO_PEERS => {
                    break;
                }
            }
        }

        join_set.abort_all();
        let detail = match last_rejection {
            Some(err) => {
                format!("timed out waiting for valid bridge/hello (last peer error: {err})")
            }
            None => "timed out waiting for bridge/hello".to_string(),
        };
        Err(McpError::Timeout(detail))
    }
}

#[derive(Debug)]
struct BridgeClientInner {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
    read_buf: Vec<u8>,
    broken: bool,
}

#[derive(Debug, Clone)]
pub struct BridgeClient {
    inner: Arc<Mutex<BridgeClientInner>>,
}

impl BridgeClient {
    pub fn from_stream(stream: TcpStream) -> Self {
        let _ = stream.set_nodelay(true);
        let (read_half, write_half) = stream.into_split();
        Self::from_parts(BufReader::new(read_half), write_half)
    }

    pub(crate) fn from_parts(reader: BufReader<OwnedReadHalf>, writer: OwnedWriteHalf) -> Self {
        Self {
            inner: Arc::new(Mutex::new(BridgeClientInner {
                reader,
                writer,
                next_id: 1,
                read_buf: Vec::new(),
                broken: false,
            })),
        }
    }

    pub async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        let mut inner = tokio::time::timeout_at(deadline, self.inner.lock())
            .await
            .map_err(|_| {
                McpError::Timeout(format!(
                    "timed out waiting for bridge lock to call '{method}'"
                ))
            })?;

        if inner.broken {
            return Err(McpError::BridgeDisconnected(
                "bridge connection is closed or desynchronized".to_string(),
            ));
        }

        let req_id = inner.next_id;
        inner.next_id += 1;

        let req = JsonRpcRequest {
            jsonrpc: "2.0",
            id: req_id,
            method,
            params,
        };
        let mut wire = serde_json::to_vec(&req).map_err(|err| McpError::BridgeRpc {
            code: -32603,
            message: format!("failed to serialize bridge request '{method}': {err}"),
            data: None,
        })?;
        wire.push(b'\n');

        let write_result = tokio::time::timeout_at(deadline, async {
            inner.writer.write_all(&wire).await?;
            inner.writer.flush().await
        })
        .await;

        match write_result {
            Ok(Ok(())) => {}
            Ok(Err(err)) if is_disconnect_io_error(&err) => {
                inner.broken = true;
                return Err(McpError::BridgeDisconnected(err.to_string()));
            }
            Ok(Err(err)) => {
                inner.broken = true;
                return Err(McpError::Io(err));
            }
            Err(_elapsed) => {
                inner.broken = true;
                return Err(McpError::Timeout(format!(
                    "timed out sending bridge request '{method}'"
                )));
            }
        }

        loop {
            // Destructure disjoint fields so read_bounded_line can borrow reader + read_buf together.
            let line = {
                let inner_ref = &mut *inner;
                tokio::time::timeout_at(
                    deadline,
                    read_bounded_line(
                        &mut inner_ref.reader,
                        &mut inner_ref.read_buf,
                        MAX_BRIDGE_FRAME_BYTES,
                    ),
                )
                .await
            };

            let line_bytes = match line {
                Ok(Ok(Some(bytes))) => bytes,
                Ok(Ok(None)) => {
                    inner.broken = true;
                    return Err(McpError::BridgeDisconnected(
                        "bridge closed connection".to_string(),
                    ));
                }
                Ok(Err(err)) => {
                    inner.broken = true;
                    return Err(err);
                }
                Err(_elapsed) => {
                    return Err(McpError::Timeout(format!(
                        "timed out waiting for bridge response to '{method}'"
                    )));
                }
            };

            let resp: JsonRpcResponse =
                serde_json::from_slice(&line_bytes).map_err(|err| McpError::BridgeRpc {
                    code: -32700,
                    message: format!("invalid JSON-RPC response from bridge: {err}"),
                    data: None,
                })?;

            match resp.id.as_ref().and_then(Value::as_u64) {
                Some(id) if id == req_id => {
                    if let Some(err) = resp.error {
                        return Err(McpError::BridgeRpc {
                            code: err.code,
                            message: err.message,
                            data: err.data,
                        });
                    }
                    return Ok(resp.result.unwrap_or(Value::Null));
                }
                Some(id) if id < req_id => {
                    // Late response from a previously timed-out call; discard and continue reading.
                    continue;
                }
                _ => {
                    if let Some(err) = resp.error {
                        return Err(McpError::BridgeRpc {
                            code: err.code,
                            message: err.message,
                            data: err.data,
                        });
                    }
                    // Unsolicited notification or unknown frame; ignore unless ID jumped ahead.
                    if let Some(id) = resp.id.as_ref().and_then(Value::as_u64) {
                        if id > req_id {
                            inner.broken = true;
                            return Err(McpError::BridgeRpc {
                                code: -32600,
                                message: format!(
                                    "unexpected future response id {id} while waiting for {req_id}"
                                ),
                                data: None,
                            });
                        }
                    }
                }
            }
        }
    }
}

async fn validate_hello_peer(
    stream: TcpStream,
    expected_token: &str,
    deadline: Instant,
) -> Result<(BridgeClient, BridgeHello)> {
    let _ = stream.set_nodelay(true);
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line_buf = Vec::new();

    let line_bytes = tokio::time::timeout_at(
        deadline,
        read_bounded_line(&mut reader, &mut line_buf, MAX_HELLO_FRAME_BYTES),
    )
    .await
    .map_err(|_| McpError::Timeout("timed out reading bridge/hello".to_string()))??
    .ok_or_else(|| McpError::BridgeDisconnected("peer closed before bridge/hello".to_string()))?;

    let envelope: JsonRpcHelloEnvelope =
        serde_json::from_slice(&line_bytes).map_err(|err| McpError::BridgeAuth(err.to_string()))?;

    if let Some(ref version) = envelope.jsonrpc {
        if version != "2.0" {
            return Err(McpError::BridgeAuth(format!(
                "unsupported jsonrpc version: {version}"
            )));
        }
    }

    if envelope.method != "bridge/hello" {
        return Err(McpError::BridgeAuth(format!(
            "unexpected initial method '{}', expected 'bridge/hello'",
            envelope.method
        )));
    }

    if !constant_time_eq(envelope.params.token.as_bytes(), expected_token.as_bytes()) {
        return Err(McpError::BridgeAuth(
            "invalid bridge authentication token".to_string(),
        ));
    }

    Ok((
        BridgeClient::from_parts(reader, write_half),
        envelope.params,
    ))
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut token = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(&mut token, "{byte:02x}");
    }
    token
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn test_bridge_rejects_wrong_token_and_garbage_then_accepts_valid_hello() {
        let listener = BridgeListener::bind().await.unwrap();
        let port = listener.port();
        let valid_token = listener.token().to_string();
        assert_eq!(valid_token.len(), 64);

        let client_task = tokio::spawn(async move {
            // Client 0: stalled silent peer that connects and sends nothing
            let _c0_stalled = TcpStream::connect(("127.0.0.1", port)).await.unwrap();

            // Client 1: garbage bytes
            let mut c1 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            c1.write_all(b"NOT JSON\n").await.unwrap();
            drop(c1);

            // Client 2: valid JSON-RPC bridge/hello with wrong token
            let mut c2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let bad_hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": "0".repeat(64),
                    "godot_version": "4.7.0",
                    "display_driver": "wayland",
                    "rendering_driver": "vulkan",
                    "gpu_device": "MockGPU",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn",
                    "bootstrap_warnings": []
                }
            });
            let mut line = serde_json::to_vec(&bad_hello).unwrap();
            line.push(b'\n');
            c2.write_all(&line).await.unwrap();
            drop(c2);

            // Client 3: valid hello
            let mut c3 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let good_hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": valid_token,
                    "godot_version": "4.7.0",
                    "display_driver": "wayland",
                    "rendering_driver": "vulkan",
                    "gpu_device": "MockGPU",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn",
                    "bootstrap_warnings": ["warn1"]
                }
            });
            let mut line = serde_json::to_vec(&good_hello).unwrap();
            line.push(b'\n');
            c3.write_all(&line).await.unwrap();
            c3
        });

        let (_client, hello) = listener.accept_hello(Duration::from_secs(3)).await.unwrap();
        assert_eq!(hello.scene, "res://Main.tscn");
        assert_eq!(hello.bootstrap_warnings, vec!["warn1"]);
        let _c3 = client_task.await.unwrap();
    }

    #[tokio::test]
    async fn test_bridge_roundtrip_and_large_frame() {
        let listener = BridgeListener::bind().await.unwrap();
        let port = listener.port();
        let token = listener.token().to_string();

        let peer = tokio::spawn(async move {
            let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);

            let hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": token,
                    "godot_version": "4.7.0",
                    "display_driver": "x11",
                    "rendering_driver": "opengl3",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn"
                }
            });
            let mut hello_line = serde_json::to_vec(&hello).unwrap();
            hello_line.push(b'\n');
            write_half.write_all(&hello_line).await.unwrap();

            // Request 1: >2 MiB response payload
            let mut req_line = String::new();
            reader.read_line(&mut req_line).await.unwrap();
            let req_val: Value = serde_json::from_str(&req_line).unwrap();
            let id = req_val["id"].as_u64().unwrap();
            let big_text = "x".repeat(2 * 1024 * 1024 + 123);
            let resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "payload": big_text }
            });
            let mut resp_line = serde_json::to_vec(&resp).unwrap();
            resp_line.push(b'\n');
            write_half.write_all(&resp_line).await.unwrap();
            write_half.flush().await.unwrap();

            // Request 2: >32 MiB oversized frame
            req_line.clear();
            reader.read_line(&mut req_line).await.unwrap();
            let req_val2: Value = serde_json::from_str(&req_line).unwrap();
            let id2 = req_val2["id"].as_u64().unwrap();
            let prefix = format!(r#"{{"jsonrpc":"2.0","id":{id2},"result":{{"blob":""#);
            write_half.write_all(prefix.as_bytes()).await.unwrap();
            let chunk = vec![b'a'; 1024 * 1024];
            for _ in 0..33 {
                if write_half.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            let _ = write_half.write_all(b"\"}}\n").await;
        });

        let (client, _hello) = listener.accept_hello(Duration::from_secs(3)).await.unwrap();

        let result = client
            .call("get_ui_tree", serde_json::json!({}), Duration::from_secs(5))
            .await
            .unwrap();
        let payload = result["payload"].as_str().unwrap();
        assert_eq!(payload.len(), 2 * 1024 * 1024 + 123);

        let err = client
            .call("get_ui_tree", serde_json::json!({}), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            matches!(err, McpError::BridgeRpc { .. } | McpError::Io(_)),
            "unexpected error for >32 MiB frame: {err:?}"
        );

        // Subsequent call on poisoned stream fails cleanly instead of reading partial oversized frame.
        let err_after = client
            .call("ping", serde_json::json!({}), Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(matches!(err_after, McpError::BridgeDisconnected(_)));

        peer.await.unwrap();
    }

    #[tokio::test]
    async fn test_bridge_call_timeout_and_disconnect() {
        // 1. Stalled peer -> Timeout
        let listener1 = BridgeListener::bind().await.unwrap();
        let port1 = listener1.port();
        let token1 = listener1.token().to_string();

        let _stalled_peer = tokio::spawn(async move {
            let mut stream = TcpStream::connect(("127.0.0.1", port1)).await.unwrap();
            let hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": token1,
                    "godot_version": "4.7.0",
                    "display_driver": "x11",
                    "rendering_driver": "opengl3",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn"
                }
            });
            let mut line = serde_json::to_vec(&hello).unwrap();
            line.push(b'\n');
            stream.write_all(&line).await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let (client1, _) = listener1
            .accept_hello(Duration::from_secs(2))
            .await
            .unwrap();
        let err1 = client1
            .call("ping", serde_json::json!({}), Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(
            matches!(err1, McpError::Timeout(_)),
            "expected Timeout, got {err1:?}"
        );

        // 2. Dropped peer -> BridgeDisconnected
        let listener2 = BridgeListener::bind().await.unwrap();
        let port2 = listener2.port();
        let token2 = listener2.token().to_string();

        let peer2 = tokio::spawn(async move {
            let stream = TcpStream::connect(("127.0.0.1", port2)).await.unwrap();
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": token2,
                    "godot_version": "4.7.0",
                    "display_driver": "x11",
                    "rendering_driver": "opengl3",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn"
                }
            });
            let mut line = serde_json::to_vec(&hello).unwrap();
            line.push(b'\n');
            write_half.write_all(&line).await.unwrap();

            // Wait for request, then drop without replying
            let mut req = String::new();
            let _ = reader.read_line(&mut req).await;
            drop(reader);
            drop(write_half);
        });

        let (client2, _) = listener2
            .accept_hello(Duration::from_secs(2))
            .await
            .unwrap();
        let err2 = client2
            .call("ping", serde_json::json!({}), Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(
            matches!(err2, McpError::BridgeDisconnected(_)),
            "expected BridgeDisconnected, got {err2:?}"
        );
        peer2.await.unwrap();
    }

    #[tokio::test]
    async fn test_bridge_rpc_error_and_late_response_recovery() {
        let listener = BridgeListener::bind().await.unwrap();
        let port = listener.port();
        let token = listener.token().to_string();

        let peer = tokio::spawn(async move {
            let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);

            let hello = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bridge/hello",
                "params": {
                    "token": token,
                    "godot_version": "4.7.0",
                    "display_driver": "x11",
                    "rendering_driver": "opengl3",
                    "viewport_size": [1280, 720],
                    "window_size": [1280, 720],
                    "scene": "res://Main.tscn"
                }
            });
            let mut line = serde_json::to_vec(&hello).unwrap();
            line.push(b'\n');
            write_half.write_all(&line).await.unwrap();

            // Req 1: delay longer than client's first timeout, then send late reply for id 1
            let mut req1 = String::new();
            reader.read_line(&mut req1).await.unwrap();
            let id1 = serde_json::from_str::<Value>(&req1).unwrap()["id"]
                .as_u64()
                .unwrap();
            tokio::time::sleep(Duration::from_millis(120)).await;
            let mut late_resp = serde_json::to_vec(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": id1,
                "result": { "stale": true }
            }))
            .unwrap();
            late_resp.push(b'\n');
            write_half.write_all(&late_resp).await.unwrap();

            // Req 2: return structured JSON-RPC error
            let mut req2 = String::new();
            reader.read_line(&mut req2).await.unwrap();
            let id2 = serde_json::from_str::<Value>(&req2).unwrap()["id"]
                .as_u64()
                .unwrap();
            let mut err_resp = serde_json::to_vec(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": id2,
                "error": {
                    "code": -32001,
                    "message": "occluded",
                    "data": { "blocker": "/root/Modal" }
                }
            }))
            .unwrap();
            err_resp.push(b'\n');
            write_half.write_all(&err_resp).await.unwrap();
        });

        let (client, _) = listener.accept_hello(Duration::from_secs(2)).await.unwrap();
        let err1 = client
            .call("slow", serde_json::json!({}), Duration::from_millis(40))
            .await
            .unwrap_err();
        assert!(matches!(err1, McpError::Timeout(_)));

        // Wait briefly so late reply arrives before Req 2 reads
        tokio::time::sleep(Duration::from_millis(120)).await;
        let err2 = client
            .call("click", serde_json::json!({}), Duration::from_secs(2))
            .await
            .unwrap_err();
        match err2 {
            McpError::BridgeRpc {
                code,
                message,
                data,
            } => {
                assert_eq!(code, -32001);
                assert_eq!(message, "occluded");
                assert_eq!(data.unwrap()["blocker"], "/root/Modal");
            }
            other => panic!("expected BridgeRpc, got {other:?}"),
        }

        peer.await.unwrap();
    }
}
