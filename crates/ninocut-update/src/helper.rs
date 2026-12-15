//! The `ninocut-updater` helper: argument contract and injectable entry point.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ninocut_install::{InstallLayout, Version};

use crate::apply::{EngineLaunch, UpdateReport, Updater};
use crate::error::UpdateError;
use crate::process::{ProcessBoundary, SystemProcessBoundary};

/// Name of the updater helper binary.
pub const UPDATER_BINARY: &str = ninocut_install::UPDATER_FILE;
/// Default time to wait for the parent engine.
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Default time for the staged engine health check.
pub const DEFAULT_HEALTH_TIMEOUT: Duration = Duration::from_secs(30);
/// Default number of versions kept after an update.
pub const DEFAULT_KEEP_VERSIONS: usize = 2;

/// A fully constructed helper invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperCommand {
    /// Path to `ninocut-updater.exe`.
    pub program: PathBuf,
    /// Arguments, already split; no shell quoting is involved.
    pub args: Vec<String>,
}

impl HelperCommand {
    /// Build a `std::process::Command` for the helper.
    #[must_use]
    pub fn to_command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args);
        command
    }
}

/// Build the helper command for `request` and a parent engine process.
#[must_use]
pub fn build_helper_command(
    layout: &InstallLayout,
    request: &crate::apply::UpdateRequest,
    parent_pid: u32,
) -> HelperCommand {
    let mut args = vec![
        "--root".to_owned(),
        layout.root().to_string_lossy().into_owned(),
        "--version".to_owned(),
        request.version.to_string(),
        "--source".to_owned(),
        request.source.to_string_lossy().into_owned(),
        "--parent-pid".to_owned(),
        parent_pid.to_string(),
        "--keep-versions".to_owned(),
        request.keep_versions.to_string(),
        "--wait-timeout-ms".to_owned(),
        request.wait_timeout.as_millis().to_string(),
        "--health-timeout-ms".to_owned(),
        request.health_timeout.as_millis().to_string(),
    ];
    for argument in &request.launch.args {
        args.push("--launch-arg".to_owned());
        args.push(argument.clone());
    }
    HelperCommand {
        program: layout.updater_path(),
        args,
    }
}

/// Parsed helper arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdaterInvocation {
    /// Installation root.
    pub root: PathBuf,
    /// Version to activate.
    pub version: Version,
    /// Payload directory.
    pub source: PathBuf,
    /// Parent engine that must exit first.
    pub parent_pid: Option<u32>,
    /// Relaunch arguments.
    pub launch_args: Vec<String>,
    /// Versions to keep after success.
    pub keep_versions: usize,
    /// Parent wait timeout.
    pub wait_timeout: Duration,
    /// Health-check timeout.
    pub health_timeout: Duration,
}

impl UpdaterInvocation {
    /// Convert into an update request.
    #[must_use]
    pub fn to_request(&self) -> crate::apply::UpdateRequest {
        let mut request = crate::apply::UpdateRequest::new(self.version.clone(), &self.source);
        request.launch = EngineLaunch {
            args: self.launch_args.clone(),
        };
        request.parent_pid = self.parent_pid;
        request.keep_versions = self.keep_versions;
        request.wait_timeout = self.wait_timeout;
        request.health_timeout = self.health_timeout;
        request
    }
}

/// Parse helper arguments (without the program name).
pub fn parse_invocation(args: &[String]) -> Result<UpdaterInvocation, UpdateError> {
    let mut root: Option<PathBuf> = None;
    let mut version: Option<Version> = None;
    let mut source: Option<PathBuf> = None;
    let mut parent_pid: Option<u32> = None;
    let mut launch_args = Vec::new();
    let mut keep_versions = DEFAULT_KEEP_VERSIONS;
    let mut wait_timeout = DEFAULT_WAIT_TIMEOUT;
    let mut health_timeout = DEFAULT_HEALTH_TIMEOUT;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args.get(index + 1).ok_or_else(|| {
            UpdateError::invalid(format!("helper argument {flag:?} requires a value"))
        })?;
        match flag {
            "--root" => {
                if root.replace(PathBuf::from(value)).is_some() {
                    return Err(UpdateError::invalid("--root was given more than once"));
                }
            }
            "--version" => {
                let parsed = value.parse().map_err(|error| {
                    UpdateError::invalid(format!("invalid --version {value:?}: {error}"))
                })?;
                if version.replace(parsed).is_some() {
                    return Err(UpdateError::invalid("--version was given more than once"));
                }
            }
            "--source" => {
                if source.replace(PathBuf::from(value)).is_some() {
                    return Err(UpdateError::invalid("--source was given more than once"));
                }
            }
            "--parent-pid" => {
                let pid = value.parse::<u32>().map_err(|error| {
                    UpdateError::invalid(format!("invalid --parent-pid {value:?}: {error}"))
                })?;
                if parent_pid.replace(pid).is_some() {
                    return Err(UpdateError::invalid("--parent-pid was given more than once"));
                }
            }
            "--launch-arg" => launch_args.push(value.clone()),
            "--keep-versions" => {
                keep_versions = value.parse::<usize>().map_err(|error| {
                    UpdateError::invalid(format!("invalid --keep-versions {value:?}: {error}"))
                })?;
                if keep_versions == 0 {
                    return Err(UpdateError::invalid("--keep-versions must be at least 1"));
                }
            }
            "--wait-timeout-ms" => {
                let millis = value.parse::<u64>().map_err(|error| {
                    UpdateError::invalid(format!("invalid --wait-timeout-ms {value:?}: {error}"))
                })?;
                wait_timeout = Duration::from_millis(millis);
            }
            "--health-timeout-ms" => {
                let millis = value.parse::<u64>().map_err(|error| {
                    UpdateError::invalid(format!("invalid --health-timeout-ms {value:?}: {error}"))
                })?;
                health_timeout = Duration::from_millis(millis);
            }
            other => {
                return Err(UpdateError::invalid(format!(
                    "unknown updater argument {other:?}"
                )));
            }
        }
        index += 2;
    }

    Ok(UpdaterInvocation {
        root: root.ok_or_else(|| UpdateError::invalid("missing required --root"))?,
        version: version.ok_or_else(|| UpdateError::invalid("missing required --version"))?,
        source: source.ok_or_else(|| UpdateError::invalid("missing required --source"))?,
        parent_pid,
        launch_args,
        keep_versions,
        wait_timeout,
        health_timeout,
    })
}

/// Run a helper invocation against an injected process boundary.
pub fn run_helper(
    args: &[String],
    boundary: &dyn ProcessBoundary,
) -> Result<UpdateReport, UpdateError> {
    let invocation = parse_invocation(args)?;
    let layout = InstallLayout::for_root(&invocation.root);
    let updater = Updater::new(layout, boundary);
    updater.apply(&invocation.to_request())
}

/// Helper entry point. Returns a process exit code.
pub fn main_entry(args: impl IntoIterator<Item = OsString>) -> i32 {
    let args: Vec<String> = match args
        .into_iter()
        .map(|argument| argument.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    {
        Some(args) => args,
        None => {
            print_error(&UpdateError::invalid(
                "updater arguments must be valid UTF-8",
            ));
            return i32::from(ninocut_core::ErrorCode::InvalidArgument.exit_code());
        }
    };

    if args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        println!("{USAGE}");
        return 0;
    }

    let boundary = SystemProcessBoundary::new();
    match run_helper(&args, &boundary) {
        Ok(report) => {
            let document = serde_json::json!({
                "schema": "ninocut.updater/v1",
                "ok": report.outcome.is_success(),
                "outcome": report.outcome.as_str(),
                "from": report.from.as_ref().map(ToString::to_string),
                "to": report.to.to_string(),
                "engine_pid": report.engine_pid,
                "removed_versions": report.removed_versions,
                "cleanup_errors": report.cleanup_errors,
                "manifest_updated": report.manifest_updated,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&document).unwrap_or_default()
            );
            if report.outcome.is_success() { 0 } else { 1 }
        }
        Err(error) => {
            print_error(&error);
            i32::from(error.code().exit_code())
        }
    }
}

fn print_error(error: &UpdateError) {
    let document = serde_json::json!({
        "schema": "ninocut.updater/v1",
        "ok": false,
        "error": {
            "code": error.code().as_str(),
            "message": error.to_string(),
        },
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&document).unwrap_or_default()
    );
}

const USAGE: &str = "\
ninocut-updater - apply a staged NinoCut update after the engine exits

Usage:
  ninocut-updater --root <path> --version <version> --source <payload> [options]

Options:
  --parent-pid <pid>          Wait for this engine process to exit
  --launch-arg <arg>          Argument for the relaunched engine (repeatable)
  --keep-versions <n>         Versions to keep, including the new one (default 2)
  --wait-timeout-ms <n>       Parent wait timeout (default 60000)
  --health-timeout-ms <n>     Staged engine health-check timeout (default 30000)
  -h, --help                  Show this help
";

/// Validate a helper program path without executing it.
#[must_use]
pub fn is_helper_path(layout: &InstallLayout, path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(UPDATER_BINARY))
        && path
            .parent()
            .is_some_and(|parent| ninocut_install::paths_equal(parent, &layout.bin_dir()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ninocut_install::{InstallLayout, Version};

    use super::{build_helper_command, parse_invocation};
    use crate::apply::{EngineLaunch, UpdateRequest};

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    #[test]
    fn builds_and_parses_a_roundtrip_command() {
        let layout =
            InstallLayout::for_root(Path::new(r"C:\Users\Test User\AppData\Local\NinoCut"));
        let mut request = UpdateRequest::new(
            version("0.2.0"),
            Path::new(r"C:\Downloads\NinoCut update payload"),
        );
        request.launch = EngineLaunch::with_args(["start", "--project", "My Film"]);
        request.keep_versions = 3;
        let command = build_helper_command(&layout, &request, 4321);
        assert_eq!(command.program, layout.updater_path());
        assert_eq!(command.args[0], "--root");
        assert!(command.args.iter().any(|arg| arg == "My Film"));

        let invocation = parse_invocation(&command.args).unwrap();
        assert_eq!(invocation.root, layout.root());
        assert_eq!(invocation.version, version("0.2.0"));
        assert_eq!(invocation.source, request.source);
        assert_eq!(invocation.parent_pid, Some(4321));
        assert_eq!(invocation.launch_args, request.launch.args);
        assert_eq!(invocation.keep_versions, 3);
        assert_eq!(invocation.wait_timeout, request.wait_timeout);
        assert_eq!(invocation.health_timeout, request.health_timeout);
        assert_eq!(invocation.to_request().version, request.version);
    }

    #[test]
    fn applies_defaults_and_rejects_malformed_arguments() {
        let args = vec![
            "--root".to_owned(),
            r"C:\NinoCut".to_owned(),
            "--version".to_owned(),
            "1.0.0".to_owned(),
            "--source".to_owned(),
            r"C:\payload".to_owned(),
        ];
        let invocation = parse_invocation(&args).unwrap();
        assert_eq!(invocation.parent_pid, None);
        assert_eq!(invocation.keep_versions, 2);
        assert!(invocation.launch_args.is_empty());

        for bad in [
            vec!["--root".to_owned()],
            vec!["--unknown".to_owned(), "x".to_owned()],
            vec![
                "--root".to_owned(),
                "x".to_owned(),
                "--version".to_owned(),
                "not-a-version".to_owned(),
                "--source".to_owned(),
                "y".to_owned(),
            ],
            vec![
                "--root".to_owned(),
                "x".to_owned(),
                "--version".to_owned(),
                "1.0.0".to_owned(),
                "--source".to_owned(),
                "y".to_owned(),
                "--keep-versions".to_owned(),
                "0".to_owned(),
            ],
        ] {
            assert!(
                parse_invocation(&bad).is_err(),
                "{bad:?} should be rejected"
            );
        }
    }
}