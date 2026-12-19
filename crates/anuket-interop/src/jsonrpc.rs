//! Minimal JSON-RPC 2.0 helpers over newline-delimited JSON streams.
//!
//! MCP stdio transport frames messages as one JSON object per line (no
//! embedded newlines); the same framing keeps ACP stdio simple and testable.

use anyhow::Context;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// Build a JSON-RPC request.
pub fn request(id: Value, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// Build a JSON-RPC notification (no id, no response expected).
pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Build a successful JSON-RPC response.
pub fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Build an error JSON-RPC response.
pub fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

/// Method name of an incoming request or notification.
pub fn method_of(message: &Value) -> Option<&str> {
    message.get("method").and_then(Value::as_str)
}

/// Id of an incoming request or response.
pub fn id_of(message: &Value) -> Option<&Value> {
    message.get("id")
}

/// Whether a message is a response (has an id, no method, and a result or error).
pub fn is_response(message: &Value) -> bool {
    message.get("id").is_some()
        && message.get("method").is_none()
        && (message.get("result").is_some() || message.get("error").is_some())
}

/// Stable string key for a JSON-RPC id (used to route responses).
pub fn id_key(id: &Value) -> String {
    match id {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Extract `(code, message)` from an error response.
pub fn error_parts(response: &Value) -> Option<(i64, String)> {
    let error = response.get("error")?;
    let code = error
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(INTERNAL_ERROR);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown JSON-RPC error")
        .to_string();
    Some((code, message))
}

/// Read one JSON message line. Returns `Ok(None)` on EOF; blank lines are
/// skipped.
pub async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> anyhow::Result<Option<Value>> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .await
            .context("read JSON-RPC line")?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value =
            serde_json::from_str(trimmed).context("parse JSON-RPC message as JSON")?;
        return Ok(Some(value));
    }
}

/// Serialize a message as one newline-delimited JSON line and flush.
pub async fn write_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    message: &Value,
) -> anyhow::Result<()> {
    let mut line = serde_json::to_string(message)?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .context("write JSON-RPC line")?;
    writer.flush().await.context("flush JSON-RPC line")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_inspects_messages() {
        let req = request(json!(7), "tools/list", json!({}));
        assert_eq!(method_of(&req), Some("tools/list"));
        assert_eq!(id_of(&req), Some(&json!(7)));
        assert!(!is_response(&req));

        let note = notification("session/cancel", json!({"sessionId": "s"}));
        assert!(id_of(&note).is_none());

        let ok = success(json!("a"), json!({"done": true}));
        assert!(is_response(&ok));
        assert_eq!(id_key(id_of(&ok).unwrap()), "a");

        let err = error(json!(1), METHOD_NOT_FOUND, "nope");
        let (code, message) = error_parts(&err).unwrap();
        assert_eq!(code, METHOD_NOT_FOUND);
        assert_eq!(message, "nope");
        assert!(error_parts(&ok).is_none());
    }

    #[tokio::test]
    async fn round_trips_newline_delimited_messages() {
        let (mut client, server) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            let mut server = server;
            write_message(&mut server, &request(json!(1), "initialize", json!({})))
                .await
                .unwrap();
            write_message(&mut server, &success(json!(1), json!({"ok": true})))
                .await
                .unwrap();
        });
        let mut reader = tokio::io::BufReader::new(&mut client);
        let first = read_message(&mut reader).await.unwrap().unwrap();
        assert_eq!(method_of(&first), Some("initialize"));
        let second = read_message(&mut reader).await.unwrap().unwrap();
        assert!(is_response(&second));
        assert!(read_message(&mut reader).await.unwrap().is_none());
        writer.await.unwrap();
    }
}
