//! `royexplorer.exe --mcp`: a Model Context Protocol server on stdin and stdout, so an AI tool can
//! read and drive RoyExplorer. It adds no behavior of its own: each tool is one command of the
//! integration API (`api.rs`, `docs/integration.md`), with the arguments as the request's fields,
//! so the API's rules (nothing that changes files) hold here too.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::{api, api_host};

pub(crate) const ARG: &str = "--mcp";

const PROTOCOL: &str = "2024-11-05";

/// One tool: its API command, what it does and its arguments (`name: type`, `?` when optional).
/// A field: name, JSON type, required.
type Field = (&'static str, &'static str, bool);

const TOOLS: [(&str, &str, &[Field]); 8] = [
    (
        "state",
        "The folders, tabs and selected items RoyExplorer shows right now.",
        &[("selection", "boolean", false)],
    ),
    ("commands", "The commands `run` can start.", &[]),
    (
        "open",
        "Open a folder, or a file's folder with it selected, in RoyExplorer.",
        &[
            ("path", "string", true),
            ("new_tab", "boolean", false),
            ("select", "array", false),
        ],
    ),
    (
        "run",
        "Run a command that doesn't change files (ids from `commands`).",
        &[("id", "string", true)],
    ),
    (
        "search",
        "Search the whole computer's index (needs RoyExplorer running with its index on).",
        &[("query", "string", true), ("limit", "integer", false)],
    ),
    (
        "list",
        "List a local folder: folders first, then files, with sizes and modified times.",
        &[("path", "string", true), ("limit", "integer", false)],
    ),
    (
        "stat",
        "Size, dates and kind of one local file or folder.",
        &[("path", "string", true)],
    ),
    (
        "wait",
        "Wait until something in a local folder changes, in a subfolder too (up to timeout_ms, 30 s by default, 60 s at most); says whether it did and what.",
        &[("path", "string", true), ("timeout_ms", "integer", false)],
    ),
];

fn tools_json() -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|(name, about, fields)| {
            let properties: serde_json::Map<String, Value> = fields
                .iter()
                .map(|(field, kind, _)| {
                    let schema = if *kind == "array" {
                        json!({ "type": "array", "items": { "type": "string" } })
                    } else {
                        json!({ "type": kind })
                    };
                    ((*field).to_owned(), schema)
                })
                .collect();
            let required: Vec<&str> = fields.iter().filter(|f| f.2).map(|f| f.0).collect();
            json!({
                "name": name,
                "description": about,
                "inputSchema": { "type": "object", "properties": properties, "required": required },
                "annotations": { "readOnlyHint": true },
            })
        })
        .collect();
    json!({ "tools": tools })
}

/// The tool's API request, answered as the API answers it.
fn call(params: &Value) -> Value {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut request = match params.get("arguments") {
        Some(Value::Object(arguments)) => arguments.clone(),
        _ => serde_json::Map::new(),
    };
    request.insert("v".into(), json!(api::VERSION));
    request.insert("cmd".into(), json!(name));
    let (text, is_error) = if TOOLS.iter().any(|t| t.0 == name) {
        let reply = api_host::api_cli_reply(&Value::Object(request).to_string());
        (
            String::from_utf8_lossy(&reply).into_owned(),
            api::is_error(&reply),
        )
    } else {
        (format!("unknown tool \"{name}\""), true)
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

/// The reply to one JSON-RPC message, `None` for a notification.
pub(crate) fn handle(message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match message.get("method").and_then(Value::as_str) {
        Some("initialize") => json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "royexplorer", "version": env!("CARGO_PKG_VERSION") },
        }),
        Some("ping") => json!({}),
        Some("tools/list") => tools_json(),
        Some("tools/call") => call(&params),
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Reads one message per line until stdin closes.
pub(crate) fn run() -> std::process::ExitCode {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            let _ = writeln!(
                out,
                "{}",
                json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } })
            );
            let _ = out.flush();
            continue;
        };
        if let Some(reply) = handle(&message) {
            let _ = writeln!(out, "{reply}");
            let _ = out.flush();
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rpc(method: &str, params: Value) -> Value {
        handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).unwrap()
    }

    #[test]
    fn it_introduces_itself_and_lists_read_only_tools() {
        let hello = rpc("initialize", json!({ "protocolVersion": "2025-03-26" }));
        assert_eq!(hello["result"]["serverInfo"]["name"], "royexplorer");
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        let tools = rpc("tools/list", Value::Null);
        let tools = tools["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), TOOLS.len());
        assert!(
            tools
                .iter()
                .all(|t| t["annotations"]["readOnlyHint"] == true)
        );
    }

    #[test]
    fn notifications_get_no_reply() {
        assert!(
            handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none()
        );
    }

    #[test]
    fn list_and_stat_answer_from_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("b-folder")).unwrap();
        std::fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let listed = rpc(
            "tools/call",
            json!({ "name": "list", "arguments": { "path": path } }),
        );
        assert_eq!(listed["result"]["isError"], false);
        let body: Value =
            serde_json::from_str(listed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["items"][0]["name"], "b-folder");
        assert_eq!(body["items"][1]["name"], "a.txt");
        assert_eq!(body["items"][1]["size"], 5);
        let file = dir.path().join("a.txt").to_string_lossy().into_owned();
        let stat = rpc(
            "tools/call",
            json!({ "name": "stat", "arguments": { "path": file } }),
        );
        let body: Value =
            serde_json::from_str(stat["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            (body["size"].clone(), body["is_dir"].clone()),
            (json!(5), json!(false))
        );
    }

    #[test]
    fn mistakes_come_back_as_tool_errors() {
        let missing = rpc(
            "tools/call",
            json!({ "name": "stat", "arguments": { "path": "C:\\no\\such\\thing" } }),
        );
        assert_eq!(missing["result"]["isError"], true);
        let unknown = rpc("tools/call", json!({ "name": "delete", "arguments": {} }));
        assert_eq!(unknown["result"]["isError"], true);
    }

    #[test]
    fn wait_reports_a_change_and_a_quiet_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        let quiet = rpc(
            "tools/call",
            json!({ "name": "wait", "arguments": { "path": path, "timeout_ms": 200 } }),
        );
        let text = |r: &Value| -> Value {
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(text(&quiet)["changed"], false);

        let target = dir.path().join("new.txt");
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::write(target, b"x").unwrap();
        });
        let changed = rpc(
            "tools/call",
            json!({ "name": "wait", "arguments": { "path": path, "timeout_ms": 10000 } }),
        );
        writer.join().unwrap();
        assert_eq!(text(&changed)["changed"], true);
    }
}
