//! Command-line interface for the self-contained plugin builder.

use std::io::Write;
use std::path::PathBuf;

use serde::Serialize;

use crate::builder::{build, BuildOutcome, BuildRequest};
use crate::error::{BuildError, Diagnostic};

const USAGE: &str = "Self-contained NinoCut effect plugin builder and DSL compiler.

Usage:
  Build.exe [--dir PATH] [--out PATH] [--check] [--json]
  build [--dir PATH] [--out PATH] [--check] [--json]

Options:
  --dir PATH   Plugin project directory (default: current directory)
  --out PATH   Output .wasm path (default: <dir>/plugin.wasm)
  --check      Validate metadata, README, and effect.ncut without writing output
  --json       Emit one deterministic JSON result object on stdout
  --help       Show this help
  --version    Show the builder version";

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliArgs {
    dir: Option<PathBuf>,
    out: Option<PathBuf>,
    check: bool,
    json: bool,
    help: bool,
    version: bool,
}

#[derive(Debug, Serialize)]
struct JsonSuccess<'a> {
    ok: bool,
    mode: &'static str,
    dir: String,
    output: Option<String>,
    plugin_id: &'a str,
    plugin_name: &'a str,
    effect_name: &'a str,
    statements: usize,
    locals: usize,
    params: usize,
    schema: &'a str,
    media: &'a str,
    state_bytes: u32,
    skills: usize,
    wasm_bytes: usize,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Serialize)]
struct JsonFailure {
    ok: bool,
    error: Diagnostic,
    diagnostics: Vec<Diagnostic>,
}

/// Runs the CLI with arguments after the executable name and returns an exit code.
pub fn run(args: &[String]) -> i32 {
    let json_requested = args.iter().any(|arg| arg == "--json");
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(error) => return report_failure(&error, json_requested, 2),
    };
    if parsed.help {
        return print_stdout(&format!(
            "ninocut-plugin-builder {}\n{USAGE}",
            env!("CARGO_PKG_VERSION")
        ));
    }
    if parsed.version {
        return print_stdout(&format!(
            "ninocut-plugin-builder {}",
            env!("CARGO_PKG_VERSION")
        ));
    }
    let request = BuildRequest {
        dir: parsed.dir.unwrap_or_else(|| PathBuf::from(".")),
        out: parsed.out,
        check: parsed.check,
    };
    match build(&request) {
        Ok(outcome) => report_success(&outcome, parsed.json),
        Err(error) => report_failure(&error, parsed.json, 1),
    }
}

fn parse_args(args: &[String]) -> Result<CliArgs, BuildError> {
    let mut parsed = CliArgs {
        dir: None,
        out: None,
        check: false,
        json: false,
        help: false,
        version: false,
    };
    let mut index = 0usize;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "--dir" => {
                index = index.saturating_add(1);
                let value = args.get(index).ok_or_else(|| {
                    BuildError::new("cli_error", "`--dir` requires a path argument")
                })?;
                if value.is_empty() {
                    return Err(BuildError::new(
                        "cli_error",
                        "`--dir` requires a non-empty path",
                    ));
                }
                parsed.dir = Some(PathBuf::from(value));
            }
            "--out" => {
                index = index.saturating_add(1);
                let value = args.get(index).ok_or_else(|| {
                    BuildError::new("cli_error", "`--out` requires a path argument")
                })?;
                if value.is_empty() {
                    return Err(BuildError::new(
                        "cli_error",
                        "`--out` requires a non-empty path",
                    ));
                }
                parsed.out = Some(PathBuf::from(value));
            }
            "--check" => parsed.check = true,
            "--json" => parsed.json = true,
            "--help" | "-h" => parsed.help = true,
            "--version" | "-V" => parsed.version = true,
            other => {
                if let Some(value) = other.strip_prefix("--dir=") {
                    if value.is_empty() {
                        return Err(BuildError::new(
                            "cli_error",
                            "`--dir=` requires a non-empty path",
                        ));
                    }
                    parsed.dir = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--out=") {
                    if value.is_empty() {
                        return Err(BuildError::new(
                            "cli_error",
                            "`--out=` requires a non-empty path",
                        ));
                    }
                    parsed.out = Some(PathBuf::from(value));
                } else {
                    return Err(BuildError::new(
                        "cli_error",
                        format!("unexpected argument `{other}`; run with --help for usage"),
                    ));
                }
            }
        }
        index = index.saturating_add(1);
    }
    Ok(parsed)
}

fn report_success(outcome: &BuildOutcome, json: bool) -> i32 {
    if json {
        let success = JsonSuccess {
            ok: true,
            mode: if outcome.check { "check" } else { "build" },
            dir: outcome.directory.display().to_string(),
            output: outcome.output.as_ref().map(|path| path.display().to_string()),
            plugin_id: &outcome.metadata.id,
            plugin_name: &outcome.metadata.name,
            effect_name: &outcome.metadata.effect_name,
            statements: outcome.statements,
            locals: outcome.locals,
            params: outcome.metadata.params.len(),
            schema: &outcome.metadata.schema,
            media: outcome.metadata.media.as_str(),
            state_bytes: outcome.metadata.state_bytes,
            skills: outcome.metadata.skills.len(),
            wasm_bytes: outcome.wasm.len(),
            diagnostics: Vec::new(),
        };
        return match serde_json::to_string(&success) {
            Ok(text) => print_stdout(&text),
            Err(error) => {
                let fallback = BuildError::new(
                    "io_error",
                    format!("cannot serialize result JSON: {error}"),
                );
                report_failure(&fallback, false, 1)
            }
        };
    }
    if outcome.check {
        print_stdout(&format!(
            "valid plugin `{}`: {} statements, {} locals, {} parameters, README `{}`",
            outcome.metadata.id,
            outcome.statements,
            outcome.locals,
            outcome.metadata.params.len(),
            outcome.readme_name
        ))
    } else {
        let target = outcome
            .output
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<none>".to_string());
        print_stdout(&format!(
            "built `{}` -> `{}` ({} bytes)",
            outcome.metadata.id,
            target,
            outcome.wasm.len()
        ))
    }
}

fn report_failure(error: &BuildError, json: bool, exit_code: i32) -> i32 {
    if json {
        let diagnostic = error.diagnostic();
        let failure = JsonFailure {
            ok: false,
            error: diagnostic.clone(),
            diagnostics: vec![diagnostic],
        };
        match serde_json::to_string(&failure) {
            Ok(text) => {
                let _ = print_stdout(&text);
            }
            Err(_) => {
                let _ = print_stdout(&format!(
                    "{{\"ok\":false,\"error\":{{\"code\":\"{}\",\"message\":\"{}\"}},\"diagnostics\":[]}}",
                    error.code,
                    error.message.replace('\\', "\\\\").replace('"', "\\\"")
                ));
            }
        }
    } else {
        let _ = writeln!(std::io::stderr(), "{error}");
    }
    exit_code
}

fn print_stdout(text: &str) -> i32 {
    let mut stdout = std::io::stdout().lock();
    match writeln!(stdout, "{text}") {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_args;

    #[test]
    fn parses_all_flags_and_equals_forms() {
        let args: Vec<String> = [
            "--dir",
            "project",
            "--out=dist/plugin.wasm",
            "--check",
            "--json",
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
        let parsed = parse_args(&args).unwrap();
        assert_eq!(parsed.dir.unwrap().to_string_lossy(), "project");
        assert_eq!(parsed.out.unwrap().to_string_lossy(), "dist/plugin.wasm");
        assert!(parsed.check);
        assert!(parsed.json);
        assert!(!parsed.help);
        assert!(!parsed.version);
    }

    #[test]
    fn rejects_unknown_or_incomplete_arguments() {
        let unknown = vec!["--wat".to_string()];
        assert_eq!(parse_args(&unknown).unwrap_err().code, "cli_error");
        let missing = vec!["--dir".to_string()];
        assert_eq!(parse_args(&missing).unwrap_err().code, "cli_error");
        let positional = vec!["project".to_string()];
        assert_eq!(parse_args(&positional).unwrap_err().code, "cli_error");
    }
}
