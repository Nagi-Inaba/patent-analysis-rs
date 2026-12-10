use std::io::{self, BufRead, Write};

use patent_analysis_core::canonical_v2::parse_mcp_message;
use serde_json::{Value, json};

use crate::{contracts, tools::Tools};

const LATEST_VERSION: &str = "2025-11-25";
const HANDSHAKE_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", LATEST_VERSION];
const NEWLINE: &[u8] = b"\r\n";

fn read_frame(input: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<bool> {
    bytes.clear();
    let mut oversized = false;
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            return Ok(oversized || !bytes.is_empty());
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let used = end.map_or(chunk.len(), |position| position + 1);
        if !oversized {
            oversized = bytes.len() + used > contracts::MAX_STDIO_MESSAGE_BYTES;
            if oversized {
                bytes.clear();
            } else {
                bytes.extend_from_slice(&chunk[..used]);
            }
        }
        input.consume(used);
        if end.is_some() {
            return Ok(true);
        }
    }
}

fn protocol_error(id: &Value, code: i32) -> Value {
    let message = match code {
        -32700 => "Parse error",
        -32600 => "Invalid Request",
        -32601 => "Method not found",
        -32602 => "Invalid params",
        -32603 => "Internal error",
        _ => "Protocol error",
    };
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn response(id: &Value, result: Result<Value, i32>) -> Value {
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(code) => protocol_error(id, code),
    }
}

fn encoded(id: &Value, value: &Value) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > contracts::MAX_RESPONSE_BYTES {
        bytes = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": id,
            "error": {"code": -32603, "message": "Response is too large"},
        }))
        .map_err(io::Error::other)?;
    }
    bytes.extend(NEWLINE);
    Ok(bytes)
}

fn optional_string(value: &Value, field: &str) -> bool {
    value
        .get(field)
        .is_none_or(|value| value.is_string() || value.is_null())
}

struct Session {
    tools: Tools,
    initialized: bool,
}

impl Session {
    fn initialize(&mut self, params: &Value) -> Result<Value, i32> {
        let offered = params["protocolVersion"].as_str().ok_or(-32602)?;
        let client = &params["clientInfo"];
        if !params["capabilities"].is_object()
            || !client["name"].is_string()
            || !client["version"].is_string()
        {
            return Err(-32602);
        }
        let protocol = if HANDSHAKE_VERSIONS.contains(&offered) {
            offered
        } else {
            LATEST_VERSION
        };
        self.initialized = true;
        Ok(json!({
            "capabilities": {"experimental": {}, "tools": {"listChanged": false}},
            "protocolVersion": protocol,
            "serverInfo": {"name": "patent-analysis-cli", "version": env!("CARGO_PKG_VERSION")},
        }))
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, i32> {
        match method {
            "ping" => Ok(json!({})),
            "initialize" => self.initialize(params),
            "tools/list" if self.initialized && optional_string(params, "cursor") => {
                Ok(json!({"tools": crate::tools::descriptors()}))
            }
            "tools/call" if self.initialized => {
                let name = params["name"].as_str().ok_or(-32602)?;
                let empty = json!({});
                let arguments = match &params["arguments"] {
                    Value::Null => &empty,
                    value @ Value::Object(_) => value,
                    _ => return Err(-32602),
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.tools.call(name, arguments)
                }))
                .unwrap_or_else(|_| contracts::failure(contracts::ToolError::Internal));
                Ok(result)
            }
            "tools/list" | "tools/call" => Err(-32602),
            _ => Err(-32601),
        }
    }
}

pub fn serve(mut input: impl BufRead, mut output: impl Write, tools: Tools) -> io::Result<()> {
    let mut session = Session {
        tools,
        initialized: false,
    };
    let mut bytes = Vec::new();
    while read_frame(&mut input, &mut bytes)? {
        // The frozen stdio adapter drops rejected frames and retains synchronization.
        let Ok(message) = parse_mcp_message(&bytes) else {
            continue;
        };
        let params = &message["params"];
        let id = &message["id"];
        if message["jsonrpc"] != "2.0" || id.is_null() || !(params.is_object() || params.is_null())
        {
            continue;
        }
        let Some(method) = message["method"].as_str() else {
            continue;
        };
        let value = response(id, session.request(method, params));
        output.write_all(&encoded(id, &value)?)?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_frames_are_drained_to_the_next_newline() {
        let raw = [
            vec![b' '; contracts::MAX_STDIO_MESSAGE_BYTES + 1],
            b"\n{}\n".to_vec(),
        ]
        .concat();
        let mut input = io::BufReader::new(raw.as_slice());
        let mut frame = Vec::new();
        assert!(read_frame(&mut input, &mut frame).unwrap());
        assert!(frame.is_empty());
        assert!(read_frame(&mut input, &mut frame).unwrap());
        assert_eq!(frame, b"{}\n");
        assert!(!read_frame(&mut input, &mut frame).unwrap());
    }

    #[test]
    fn wire_response_fallback_keeps_the_id_and_uses_the_fixed_error() {
        let id = json!("long-id");
        let value = response(
            &id,
            Ok(json!({"field": "x".repeat(contracts::MAX_RESPONSE_BYTES)})),
        );
        let raw = encoded(&id, &value).unwrap();
        assert_eq!(raw, b"{\"jsonrpc\":\"2.0\",\"id\":\"long-id\",\"error\":{\"code\":-32603,\"message\":\"Response is too large\"}}\r\n");
        assert_eq!(
            protocol_error(&id, -32000)["error"],
            json!({"code": -32000, "message": "Protocol error"})
        );
    }
}
