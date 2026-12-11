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
    fn mcp_runs_registered_analyses_without_issuing_nonrenderable_handles() {
        let folder = std::env::temp_dir().join(format!("analysis-mcp-{}", std::process::id()));
        let input = folder.join("input");
        let output = folder.join("output");
        std::fs::create_dir(&folder).unwrap();
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                std::fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let _fixture = Fixture(folder);
        std::fs::create_dir(&input).unwrap();
        std::fs::create_dir(&output).unwrap();
        std::fs::write(
            input.join("data.csv"),
            b"Company,Code,Family,Country,Id,Text\nA,A01,f1,JP,1,laser pump\nB,B02,f1,US,2,laser optics\n",
        )
        .unwrap();
        let roots = crate::StartupArguments::parse([
            "--input-root".into(),
            format!("data={}", input.display()).into(),
            "--output-root".into(),
            format!("svg={}", output.display()).into(),
        ])
        .unwrap()
        .open()
        .unwrap();
        let request = |id: u32, method: &str, params: Value| {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string() + "\n"
        };
        let mut requests = request(
            1,
            "initialize",
            json!({
                "protocolVersion": LATEST_VERSION,"capabilities":{},"clientInfo":{"name":"test","version":"1"}
            }),
        );
        requests.push_str(&request(2, "tools/list", json!({})));
        let cases = [
            (
                "rta.v1",
                json!({"applicant":"Company","classification":"Code"}),
                json!({"applicant_role":"applicant","classification_role":"classification"}),
                "cells",
            ),
            (
                "portfolio-diversity.v1",
                json!({"category":"Code"}),
                json!({"category_role":"category"}),
                "metrics",
            ),
            (
                "family-footprint.v1",
                json!({"applicant":"Company","family":"Family","country":"Country"}),
                json!({"applicant_role":"applicant","family_role":"family","country_role":"country"}),
                "matrix",
            ),
            (
                "text-keywords.v1",
                json!({"text":"Text"}),
                json!({"text_roles":["text"],"min_df":1,"max_df_ratio":1}),
                "overall",
            ),
            (
                "text-cooccurrence.v1",
                json!({"text":"Text"}),
                json!({"text_roles":["text"],"min_df":1,"min_cooccurrence":1}),
                "edges",
            ),
            (
                "representative-patents.v1",
                json!({"text":"Text","id":"Id"}),
                json!({"text_roles":["text"],"id_role":"id","target_id":"1"}),
                "representatives",
            ),
            (
                "whitespace.v1",
                json!({"row":"Code","col":"Country"}),
                json!({"row_role":"row","col_role":"col"}),
                "opportunities",
            ),
        ];
        for (index, (id, bindings, parameters, _)) in cases.iter().enumerate() {
            let spec = json!({
                "analysis_contract_version":"2.0.0","analysis_id":id,"resolution":{"bindings":bindings},
                "normalization":{"profiles":[]},"population":{"filters":[],"selection_sets":[],"family_mode":"records"},
                "parameters":parameters
            });
            requests.push_str(&request(3 + index as u32, "tools/call", json!({
                "name":"patent_analysis.analyze","arguments":{"input_root_id":"data","path":"data.csv","spec":spec}
            })));
        }
        let mut responses = Vec::new();
        serve(requests.as_bytes(), &mut responses, Tools::new(roots)).unwrap();
        let decoded: Vec<Value> = String::from_utf8(responses)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(decoded.len(), cases.len() + 2);
        assert_eq!(decoded[1]["result"]["tools"], crate::tools::descriptors());
        assert_eq!(decoded[1]["result"]["tools"].as_array().unwrap().len(), 6);
        for (response, (id, _, _, key)) in decoded[2..].iter().zip(cases) {
            let response = &response["result"]["structuredContent"];
            assert_eq!(response["ok"], true, "{response}");
            let analysis = &response["content"];
            assert_eq!(analysis["analysis_id"], id);
            assert!(!analysis["data"][key].as_array().unwrap().is_empty());
            assert!(analysis.get("render_handle").is_none());
        }
    }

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
