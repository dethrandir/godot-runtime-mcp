use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::task::JoinHandle;

pub const DEFAULT_LOG_CAPACITY: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub stream: LogStream,
    pub level: LogLevel,
    pub timestamp_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogQueryResult {
    pub next_cursor: u64,
    pub entries: Vec<LogEntry>,
    pub truncated: bool,
}

#[derive(Debug)]
struct LogBufferInner {
    capacity: usize,
    entries: VecDeque<LogEntry>,
    next_seq: u64,
    dropped_before_seq: u64,
    last_read_cursor: u64,
}

#[derive(Debug, Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<LogBufferInner>>,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }
}

impl LogBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(LogBufferInner {
                capacity,
                entries: VecDeque::with_capacity(capacity.min(DEFAULT_LOG_CAPACITY)),
                next_seq: 0,
                dropped_before_seq: 0,
                last_read_cursor: 0,
            })),
        }
    }

    pub fn push_line(&self, stream: LogStream, text: impl Into<String>) {
        let text = text.into();
        let level = classify_level(&text);
        let timestamp_ms = current_timestamp_ms();

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let seq = inner.next_seq;
        inner.next_seq += 1;

        if inner.capacity == 0 {
            inner.dropped_before_seq = inner.next_seq;
            return;
        }

        if inner.entries.len() == inner.capacity {
            if let Some(evicted) = inner.entries.pop_front() {
                inner.dropped_before_seq = evicted.seq + 1;
            }
        }

        inner.entries.push_back(LogEntry {
            seq,
            stream,
            level,
            timestamp_ms,
            text,
        });
    }

    pub fn spawn_pipe_reader<R>(&self, reader: R, stream: LogStream) -> JoinHandle<()>
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let buffer = self.clone();
        tokio::spawn(async move {
            let mut buf_reader = BufReader::new(reader);
            let mut raw_line = Vec::with_capacity(256);

            loop {
                raw_line.clear();
                match buf_reader.read_until(b'\n', &mut raw_line).await {
                    Ok(0) => break,
                    Ok(_) => {
                        if raw_line.last() == Some(&b'\n') {
                            raw_line.pop();
                        }
                        if raw_line.last() == Some(&b'\r') {
                            raw_line.pop();
                        }
                        let text = String::from_utf8_lossy(&raw_line).into_owned();
                        buffer.push_line(stream, text);
                    }
                    Err(_) => break,
                }
            }
        })
    }

    pub fn read_since(
        &self,
        since_cursor: Option<u64>,
        level_filter: &str,
        limit: usize,
    ) -> LogQueryResult {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cursor = since_cursor.unwrap_or(inner.last_read_cursor);
        let truncated = cursor < inner.dropped_before_seq;

        let mut entries = Vec::new();
        let mut hit_limit = false;

        if limit > 0 {
            for entry in &inner.entries {
                if entry.seq < cursor {
                    continue;
                }
                if !matches_level_filter(entry.level, level_filter) {
                    continue;
                }
                if entries.len() >= limit {
                    hit_limit = true;
                    break;
                }
                entries.push(entry.clone());
            }
        }

        let next_cursor = if limit == 0 {
            cursor.max(inner.dropped_before_seq).min(inner.next_seq)
        } else if hit_limit {
            entries.last().map_or(inner.next_seq, |e| e.seq + 1)
        } else {
            inner.next_seq
        };

        inner.last_read_cursor = next_cursor;

        LogQueryResult {
            next_cursor,
            entries,
            truncated,
        }
    }

    pub fn tail(&self, n: usize) -> Vec<LogEntry> {
        if n == 0 {
            return Vec::new();
        }
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let skip = inner.entries.len().saturating_sub(n);
        inner.entries.iter().skip(skip).cloned().collect()
    }
}

fn classify_level(text: &str) -> LogLevel {
    let trimmed = text.trim_start();
    if trimmed.starts_with("ERROR:")
        || trimmed.starts_with("SCRIPT ERROR:")
        || trimmed.starts_with("USER ERROR:")
        || trimmed.starts_with("SHADER ERROR:")
        || trimmed.starts_with("PARSE ERROR:")
        || trimmed.starts_with("FATAL:")
    {
        LogLevel::Error
    } else if trimmed.starts_with("WARNING:") || trimmed.starts_with("USER WARNING:") {
        LogLevel::Warning
    } else {
        LogLevel::Info
    }
}

fn matches_level_filter(level: LogLevel, filter: &str) -> bool {
    match filter.trim().to_ascii_lowercase().as_str() {
        "errors" | "error" => matches!(level, LogLevel::Error),
        "warnings" | "warning" => matches!(level, LogLevel::Warning | LogLevel::Error),
        "info" => matches!(level, LogLevel::Info),
        _ => true,
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn test_log_buffer_cursor_and_truncation() {
        let buf = LogBuffer::new(3);
        for i in 0..5 {
            buf.push_line(LogStream::Stdout, format!("line {i}"));
        }

        let res = buf.read_since(Some(0), "all", 10);
        assert!(res.truncated);
        assert_eq!(res.next_cursor, 5);
        assert_eq!(res.entries.len(), 3);
        assert_eq!(res.entries[0].seq, 2);
        assert_eq!(res.entries[0].text, "line 2");
        assert_eq!(res.entries[2].seq, 4);
        assert_eq!(res.entries[2].text, "line 4");

        let res2 = buf.read_since(None, "all", 10);
        assert!(!res2.truncated);
        assert_eq!(res2.next_cursor, 5);
        assert!(res2.entries.is_empty());
    }

    #[test]
    fn test_log_buffer_severity_classification() {
        let buf = LogBuffer::new(16);
        buf.push_line(LogStream::Stderr, "ERROR: boom");
        buf.push_line(LogStream::Stderr, "SCRIPT ERROR: nil");
        buf.push_line(LogStream::Stderr, "WARNING: slow");
        buf.push_line(LogStream::Stdout, "hello");

        let res = buf.read_since(Some(0), "all", 10);
        assert_eq!(res.entries.len(), 4);
        assert_eq!(res.entries[0].level, LogLevel::Error);
        assert_eq!(res.entries[1].level, LogLevel::Error);
        assert_eq!(res.entries[2].level, LogLevel::Warning);
        assert_eq!(res.entries[3].level, LogLevel::Info);
    }

    #[tokio::test]
    async fn test_log_pipe_reader_handles_non_utf8_bytes() {
        let buf = LogBuffer::new(16);
        let (mut writer, reader) = tokio::io::duplex(1024);
        let handle = buf.spawn_pipe_reader(reader, LogStream::Stdout);

        writer
            .write_all(b"ok\r\n\xff\xfe bad utf8\n")
            .await
            .unwrap();
        writer.shutdown().await.unwrap();
        drop(writer);
        handle.await.unwrap();

        let res = buf.read_since(Some(0), "all", 10);
        assert_eq!(res.entries.len(), 2);
        assert_eq!(res.entries[0].text, "ok");
        assert!(res.entries[1].text.contains("bad utf8"));
    }

    #[test]
    fn test_log_buffer_level_filter_pagination_and_tail() {
        let buf = LogBuffer::new(10);
        buf.push_line(LogStream::Stdout, "boot");
        buf.push_line(LogStream::Stderr, "WARNING: care");
        buf.push_line(LogStream::Stderr, "ERROR: fail1");
        buf.push_line(LogStream::Stdout, "tick");
        buf.push_line(LogStream::Stderr, "ERROR: fail2");

        let warn_plus = buf.read_since(Some(0), "warnings", 10);
        assert_eq!(warn_plus.entries.len(), 3);
        assert_eq!(warn_plus.next_cursor, 5);

        let page1 = buf.read_since(Some(0), "errors", 1);
        assert_eq!(page1.entries.len(), 1);
        assert_eq!(page1.entries[0].text, "ERROR: fail1");
        assert_eq!(page1.next_cursor, 3);

        let page2 = buf.read_since(None, "errors", 1);
        assert_eq!(page2.entries.len(), 1);
        assert_eq!(page2.entries[0].text, "ERROR: fail2");
        assert_eq!(page2.next_cursor, 5);

        let last_two = buf.tail(2);
        assert_eq!(last_two.len(), 2);
        assert_eq!(last_two[0].text, "tick");
        assert_eq!(last_two[1].text, "ERROR: fail2");
    }
}
