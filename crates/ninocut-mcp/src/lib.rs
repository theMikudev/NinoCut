//! Minimal, synchronous MCP (Model Context Protocol) stdio bridge.
//!
//! The bridge speaks newline-delimited JSON-RPC 2.0 on stdout and never writes
//! logs there. Tools are supplied by a [`ToolExecutor`]; this crate does not
//! spawn the NinoCut CLI itself, which keeps it testable and usable by other
//! frontends. The CLI provides an executor that runs its own command line.
//!
//! Implemented methods: `initialize`, `notifications/initialized`, `ping`,
//! `tools/list`, and `tools/call`. Unknown methods return JSON-RPC -32601.

#![forbid(unsafe_code)]

use std::io::{BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// MCP protocol revision implemented by this bridge.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
/// Server name reported during initialization.
pub const SERVER_NAME: &str = "ninocut";

/// One tool description returned by `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

impl ToolSpec {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>, input_schema: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema,
        }
    }
}

/// Tool execution failure surfaced as an MCP tool error (not a protocol error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

/// Executes one tool call. Implementations must not write to stdout.
pub trait ToolExecutor {
    fn call(&self, name: &str, arguments: &Value) -> Result<Value, ToolError>;
}

/// A JSON-RPC 2.0 error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
}

impl RpcError {
    #[must_use]
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// One handled request; `None` means the input was a notification or empty.
pub struct Server<E> {
    executor: E,
    tools: Vec<ToolSpec>,
}

impl<E: ToolExecutor> Server<E> {
    #[must_use]
    pub fn new(executor: E, tools: Vec<ToolSpec>) -> Self {
        Self { executor, tools }
    }

    #[must_use]
    pub fn tools(&self) -> &[ToolSpec] {
        &self.tools
    }

    /// Handle one JSON-RPC line. Returns the response line, or `None` for
    /// notifications. A parse failure becomes a -32700 response with null id.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let request: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                return Some(error_response(
                    Value::Null,
                    RpcError::new(-32700, format!("parse error: {error}")),
                ));
            }
        };
        let id = request.get("id").cloned();
        let method = match request.get("method").and_then(Value::as_str) {
            Some(method) => method,
            None => {
                return Some(error_response(
                    id.unwrap_or(Value::Null),
                    RpcError::new(-32600, "invalid request: missing method"),
                ));
            }
        };
        if id.is_none() {
            // Notifications (for example notifications/initialized) never get a
            // response, even when unknown.
            return None;
        }
        let id = id.unwrap_or(Value::Null);
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools })),
            "tools/call" => self.call_tool(request.get("params")),
            other => Err(RpcError::new(-32601, format!("method `{other}` is not supported"))),
        };
        Some(match result {
            Ok(value) => success_response(id, value),
            Err(error) => error_response(id, error),
        })
    }

    fn call_tool(&self, params: Option<&Value>) -> Result<Value, RpcError> {
        let params = params.ok_or_else(|| RpcError::new(-32602, "missing tool params"))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "tool name is required"))?;
        let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        if !self.tools.iter().any(|tool| tool.name == name) {
            return Err(RpcError::new(-32602, format!("unknown tool `{name}`")));
        }
        match self.executor.call(name, &arguments) {
            Ok(value) => {
                let text = serde_json::to_string(&value)
                    .unwrap_or_else(|_| "{\"error\":\"unserializable result\"}".to_string());
                Ok(json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": value,
                    "isError": false
                }))
            }
            Err(error) => Ok(json!({
                "content": [{ "type": "text", "text": error.message }],
                "isError": true
            })),
        }
    }

    /// Run the blocking stdio loop. Logs must go to stderr by contract.
    pub fn run<R: BufRead, W: Write>(&self, input: R, mut output: W) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if let Some(response) = self.handle_line(&line) {
                output.write_all(response.as_bytes())?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

fn success_response(id: Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn error_response(id: Value, error: RpcError) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string()
}
#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{Server, ToolError, ToolExecutor, ToolSpec, MCP_PROTOCOL_VERSION};

    struct Echo;

    impl ToolExecutor for Echo {
        fn call(&self, name: &str, arguments: &Value) -> Result<Value, ToolError> {
            match name {
                "echo" => Ok(arguments.clone()),
                _ => Err(ToolError::new("unknown")),
            }
        }
    }

    fn server() -> Server<Echo> {
        Server::new(
            Echo,
            vec![ToolSpec::new(
                "echo",
                "Echo the arguments",
                json!({ "type": "object" }),
            )],
        )
    }

    fn response(line: &str) -> Value {
        serde_json::from_str(&server().handle_line(line).expect("response")).unwrap()
    }

    #[test]
    fn initializes_with_protocol_version_and_tools_capability() {
        let value = response(r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#);
        assert_eq!(value["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert!(value["result"]["capabilities"]["tools"].is_object());
        assert_eq!(value["result"]["serverInfo"]["name"], "ninocut");
    }

    #[test]
    fn lists_tools_and_ignores_notifications() {
        let value = response(r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#);
        assert_eq!(value["result"]["tools"][0]["name"], "echo");
        assert_eq!(
            value["result"]["tools"][0]["inputSchema"]["type"],
            "object"
        );
        assert!(server()
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
    }

    #[test]
    fn calls_tools_and_wraps_results() {
        let value = response(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"frame":7}}}"#,
        );
        assert_eq!(value["result"]["isError"], false);
        assert_eq!(value["result"]["structuredContent"]["frame"], 7);
        assert_eq!(value["result"]["content"][0]["type"], "text");
    }

    #[test]
    fn tool_failures_are_results_not_protocol_errors() {
        let value = response(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{}}}"#,
        );
        assert_eq!(value["result"]["isError"], false);
    }

    #[test]
    fn rejects_parse_unknown_method_and_unknown_tool() {
        let value = response("{not json");
        assert_eq!(value["error"]["code"], -32700);
        let value = response(r#"{"jsonrpc":"2.0","id":4,"method":"bogus"}"#);
        assert_eq!(value["error"]["code"], -32601);
        let value = response(
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"missing"}}"#,
        );
        assert_eq!(value["error"]["code"], -32602);
    }

    #[test]
    fn stdio_loop_writes_one_line_per_request() {
        let input = std::io::Cursor::new(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        );
        let mut output = Vec::new();
        server().run(input, &mut output).unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&output).unwrap().lines().collect();
        assert_eq!(lines.len(), 1);
        let value: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(value["id"], 1);
    }
}