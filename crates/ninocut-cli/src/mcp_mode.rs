//! Optional MCP stdio bridge that exposes the CLI as one generic tool.

use std::process::Command;

use ninocut_mcp::{Server, ToolError, ToolExecutor, ToolSpec};
use serde_json::{json, Value};

const TOOL_USAGE: &str = "Array of ninocut CLI arguments without the program name, for example [\"render\",\"start\",\"project.json\",\"--output\",\"out.mp4\",\"--frames\",\"0:60\",\"--json\"]. The bridge appends --json.";

struct CliExecutor;

impl ToolExecutor for CliExecutor {
    fn call(&self, name: &str, arguments: &Value) -> Result<Value, ToolError> {
        if name != "ninocut" {
            return Err(ToolError::new(format!("unknown tool `{name}`")));
        }
        let values = arguments
            .get("args")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::new("`args` must be an array of strings"))?;
        let mut args = Vec::with_capacity(values.len() + 1);
        for value in values {
            let argument = value
                .as_str()
                .ok_or_else(|| ToolError::new("every `args` entry must be a string"))?;
            args.push(argument.to_string());
        }
        let Some(command) = args.first() else {
            return Err(ToolError::new("`args` must start with a command"));
        };
        if !matches!(
            command.as_str(),
            "render"
                | "capture"
                | "inspect"
                | "project"
                | "plugin"
                | "checkpoint"
                | "resources"
                | "version"
                | "status"
                | "capabilities"
                | "logs"
        ) || args.iter().any(|argument| argument == "mcp" || argument == "__daemon")
        {
            return Err(ToolError::new(format!(
                "command `{command}` is not exposed over MCP"
            )));
        }
        if !args.iter().any(|argument| argument == "--json") {
            args.push("--json".to_string());
        }
        let executable = std::env::current_exe()
            .map_err(|error| ToolError::new(format!("locate ninocut: {error}")))?;
        let output = Command::new(executable)
            .args(&args)
            .output()
            .map_err(|error| ToolError::new(format!("run ninocut: {error}")))?;
        let stdout = String::from_utf8(output.stdout)
            .map_err(|error| ToolError::new(format!("CLI stdout is not UTF-8: {error}")))?;
        let envelope: Value = serde_json::from_str(stdout.trim()).map_err(|error| {
            ToolError::new(format!(
                "CLI did not return a JSON envelope: {error}; stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            ))
        })?;
        if !output.status.success() || envelope.get("ok") != Some(&Value::Bool(true)) {
            let message = envelope
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("ninocut command failed");
            return Err(ToolError::new(message));
        }
        Ok(envelope)
    }
}

pub fn run() -> Result<(), crate::ErrorInfo> {
    let tools = vec![ToolSpec::new(
        "ninocut",
        format!("Run a headless NinoCut CLI command and return its JSON envelope. {TOOL_USAGE}"),
        json!({
            "type": "object",
            "required": ["args"],
            "properties": {
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1
                }
            },
            "additionalProperties": false
        }),
    )];
    let server = Server::new(CliExecutor, tools);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    server
        .run(stdin.lock(), stdout.lock())
        .map_err(|error| crate::ErrorInfo::io("MCP stdio loop", error))
}