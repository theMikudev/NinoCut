//! NinoCut CLI entry point.

#![recursion_limit = "512"]

mod cli;
mod daemon_mode;
mod editor;
mod editor_cli;
mod events;
mod evidence;
mod feedback;
mod github_install;
mod otio_import;
mod output;
mod plugin_host;
mod process_launch;
mod resource_runtime;
mod session;
mod session_watcher;
mod workflow;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use cli::{
    AiCommand, CheckpointCommand, Cli, CodecCommand, Command, FontCommand, MotionBlurArgs,
    PluginCommand, ProjectCommand, RenderCommand, SessionCommand, TextCommand,
};
use ninocut_core::{
    default_install_root, BuildInfo, ErrorCode, ErrorInfo, FrameRate, NodeId, PRODUCT_NAME,
    VERSION,
};
use ninocut_daemon::{ClientMessage, Request, Response};
use ninocut_engine::{
    analyze_audio, html_node_has_element, master_audio, normalize_to_lufs, resolve_motion_blur,
    AssetMap, AudioAnalysis, EngineError, HtmlFrameExportOptions, HtmlStates,
    HtmlTimelineMetadata, InteractionState, MasteringConfig, MasteringReport, MotionBlurOverride,
    NormalizeReport, Project, RenderOptions, RenderWarning, SceneRenderer, TimelineAudioBuffer,
    PROJECT_SCHEMA,
};
use ninocut_install::{
    InstallError, InstallLayout, InstallManifest, InstallRequest, Installer, UninstallOptions,
    Version,
};
use ninocut_update::{plan_from_layout, SystemProcessBoundary, UpdateRequest, Updater};
use ninocut_plugins::{
    EffectFrameContext, EffectNamedInput, EffectNamedInputData, EffectParams, InputRole,
    InstalledPlugin, MarketplaceClient, MarketplaceConfig, MarketplaceError, NcxInspectReport,
    NcxPackage, OutputDimensions, PluginError, PluginManifest, PluginRegistry,
};
use ninocut_render::Backend;
use ninocut_scene::{NodeKind, Scene, SceneSnapshot};
use ninocut_verify::{compare, FrameImage, VerifyError};
use output::Output;
use plugin_host::{CliPluginHost, PluginFuelSummary};

fn main() -> ExitCode {
    if let Some(code) = session_watcher::maybe_run() {
        return code;
    }
    // The Windows main thread reserves a 1 MiB stack in debug builds. The
    // clap builder for the complete command surface plus dispatch frames can
    // exceed that, so run the CLI on a dedicated thread with a deterministic
    // larger stack, matching the inference worker's Windows approach.
    match std::thread::Builder::new()
        .name("ninocut-main".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_cli)
    {
        Ok(handle) => match handle.join() {
            Ok(code) => code,
            Err(payload) => std::panic::resume_unwind(payload),
        },
        Err(_) => run_cli(),
    }
}

fn run_cli() -> ExitCode {
    if let Some(code) = daemon_mode::maybe_run() {
        return code;
    }
    let mut raw_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(code) = run_hidden_mode(&raw_args) {
        return code;
    }
    raw_args = preprocess_setup_arguments(raw_args);
    let json_requested = raw_args.iter().any(|arg| arg == "--json");

    let cli = match Cli::try_parse_from(&raw_args) {
        Ok(cli) => cli,
        Err(error) => {
            match error.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    let _ = error.print();
                    return ExitCode::SUCCESS;
                }
                _ if json_requested => {
                    let error_info =
                        ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string());
                    Output::new(true).failure("cli", &error_info);
                }
                _ => {
                    let _ = error.print();
                }
            }
            return ExitCode::from(error.exit_code() as u8);
        }
    };

    let output = Output::new(cli.json);
    if cli.get_skills {
        if cli.command.is_some() {
            let error = ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--get-skills cannot be combined with a subcommand",
            );
            output.failure("get-skills", &error);
            return ExitCode::from(error.code.exit_code());
        }
        let Some(directory) = cli.dir.as_deref() else {
            let error = ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--get-skills requires --dir <PATH>",
            );
            output.failure("get-skills", &error);
            return ExitCode::from(error.code.exit_code());
        };
        return match write_skills_to_dir(directory) {
            Ok(report) => {
                if output.is_json() {
                    match output.success("get-skills", &report) {
                        Ok(()) => ExitCode::SUCCESS,
                        Err(error) => {
                            output.failure("get-skills", &error);
                            ExitCode::from(error.code.exit_code())
                        }
                    }
                } else {
                    println!(
                        "wrote {} skill files into {}",
                        report.written, report.dir
                    );
                    ExitCode::SUCCESS
                }
            }
            Err(error) => {
                output.failure("get-skills", &error);
                ExitCode::from(error.code.exit_code())
            }
        };
    }
    if cli.dir.is_some() {
        let error = ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--dir requires --get-skills",
        );
        output.failure("cli", &error);
        return ExitCode::from(error.code.exit_code());
    }
    let Some(command) = cli.command else {
        let error = ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "a subcommand is required (or use --get-skills --dir \"path\" for skills)",
        );
        output.failure("cli", &error);
        return ExitCode::from(error.code.exit_code());
    };
    let command_name = command.path().to_string();
    match dispatch(command, cli.session_id.as_deref(), output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            output.failure(&command_name, &error);
            ExitCode::from(error.code.exit_code())
        }
    }
}

/// Run internal helper modes used by the installer and updater before
/// normal CLI parsing.
fn run_hidden_mode(raw_args: &[std::ffi::OsString]) -> Option<ExitCode> {
    let mode = raw_args.get(1).and_then(|value| value.to_str())?;
    match mode {
        "__export-assets" => {
            let directory = raw_args.get(2).map(PathBuf::from).unwrap_or_default();
            if directory.as_os_str().is_empty() {
                eprintln!("ninocut: __export-assets requires a directory");
                return Some(ExitCode::from(
                    ErrorCode::InvalidArgument.exit_code() as u8,
                ));
            }
            match write_bundled_assets_to_dir(&directory) {
                Ok(written) => {
                    println!(
                        "{}",
                        serde_json::json!({ "ok": true, "data": { "written": written } })
                    );
                    Some(ExitCode::SUCCESS)
                }
                Err(error) => {
                    println!(
                        "{}",
                        serde_json::json!({ "ok": false, "error": error })
                    );
                    Some(ExitCode::from(error.code.exit_code() as u8))
                }
            }
        }
        "__updater" => {
            let mut cleanup_source = false;
            let mut args: Vec<std::ffi::OsString> = Vec::new();
            for argument in raw_args.iter().skip(2) {
                if argument.to_str() == Some("--cleanup-source") {
                    cleanup_source = true;
                } else {
                    args.push(argument.clone());
                }
            }
            let source = args
                .iter()
                .position(|argument| argument.to_str() == Some("--source"))
                .and_then(|index| args.get(index + 1))
                .map(PathBuf::from);
            let code = ninocut_update::helper::main_entry(args);
            if code == 0 && cleanup_source {
                if let Some(source) = source {
                    let _ = std::fs::remove_dir_all(source);
                }
            }
            Some(ExitCode::from(code as u8))
        }
        _ => None,
    }
}

/// The setup executable is the same engine binary under the release installer
/// name. With no arguments or with install flags it defaults to `install`.
fn preprocess_setup_arguments(mut raw_args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let Some(program) = raw_args.first() else {
        return raw_args;
    };
    let stem = Path::new(program)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    if !stem.eq_ignore_ascii_case("NinoCut-Setup") && !stem.eq_ignore_ascii_case("ninocut-setup") {
        return raw_args;
    }
    if raw_args.len() == 1 {
        raw_args.push("install".into());
        return raw_args;
    }
    let install_flags = [
        "--path",
        "--no-path",
        "--json",
        "--from",
        "--github",
        "--tag",
        "--asset",
        "--github-token",
        "--official-plugins",
        "--no-official-plugins",
    ];
    if raw_args
        .get(1)
        .and_then(|value| value.to_str())
        .is_some_and(|first| install_flags.contains(&first))
    {
        raw_args.insert(1, "install".into());
    }
    raw_args
}

fn dispatch(
    command: Command,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        Command::Version => {
            let build = BuildInfo::current();
            if output.is_json() {
                output.success("version", &build)
            } else {
                println!(
                    "{} {} ({}/{}, {})",
                    build.product, build.version, build.os, build.arch, build.profile
                );
                println!("cli: {}", build.cli);
                Ok(())
            }
        }
        Command::Status => {
            let status = Status::current();
            if output.is_json() {
                output.success("status", &status)
            } else {
                status.print();
                Ok(())
            }
        }
        Command::Capabilities { command: filter } => {
            let capabilities = capabilities();
            let capabilities = match filter {
                Some(filter) => {
                    let filter = filter.trim();
                    let filter = filter.replace(' ', ".");
                    let selected: Vec<Capability> = capabilities
                        .into_iter()
                        .filter(|capability| capability.command == filter)
                        .collect();
                    if selected.is_empty() {
                        return Err(ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!(
                                "unknown capability `{filter}`; run `ninocut capabilities --json` for the full list"
                            ),
                        ));
                    }
                    selected
                }
                None => capabilities,
            };
            if output.is_json() {
                output.success("capabilities", &capabilities)
            } else {
                for capability in &capabilities {
                    let state = if capability.implemented {
                        "implemented"
                    } else {
                        "planned"
                    };
                    println!(
                        "{:<22} {:<12} {}",
                        capability.command, state, capability.summary
                    );
                }
                Ok(())
            }
        }
        Command::Start => dispatch_daemon_start(output),
        Command::Stop => dispatch_daemon_stop(output),
        Command::Resources {
            config,
            frames,
            min_task_bytes,
            probe,
        } => dispatch_resources(
            config,
            frames.as_deref(),
            min_task_bytes,
            probe,
            session_id,
            output,
        ),
        Command::Logs { tail } => dispatch_daemon_logs(tail, output),
        Command::Plugin { command } => dispatch_plugin(command, output),
        Command::Ai { command } => dispatch_ai(command, session_id, output),
        Command::Codec { command } => dispatch_codec(command, session_id, output),
        Command::Font { command } => dispatch_font(command, output),
        Command::Text { command } => dispatch_text(command, output),
        Command::Project { command } => dispatch_project(command, session_id, output),
        Command::Image { command } => editor::image::dispatch(command, session_id, output),
        Command::Node { command } => editor::dispatch_node(command, session_id, output),
        Command::Precomp { command } => editor::dispatch_precomp(command, session_id, output),
        Command::Asset { command } => editor::dispatch_asset(command, session_id, output),
        Command::Animation { command } => editor::dispatch_animation(command, session_id, output),
        Command::Timeline { command } => editor::dispatch_timeline(command, session_id, output),
        Command::Audio { command } => editor::dispatch_audio(command, session_id, output),
        Command::Session { command } => dispatch_session(command, session_id, output),
        Command::Checkpoint { command } => dispatch_checkpoint(command, session_id, output),
        Command::Render { command } => dispatch_render(command, session_id, output),
        Command::Workflow { command } => workflow::dispatch(command, session_id, output),
        Command::Install {
            path,
            from,
            github,
            tag,
            asset,
            github_token,
            no_path,
            official_plugins,
            no_official_plugins,
        } => dispatch_install(
            path,
            from,
            github,
            tag,
            asset,
            github_token,
            no_path,
            official_plugins,
            no_official_plugins,
            output,
        ),
        Command::Uninstall {
            path,
            keep_user_data,
        } => dispatch_uninstall(path, keep_user_data, output),
        Command::Update {
            check,
            path,
            version,
            from,
            github,
        } => dispatch_update(check, path, version, from, github, output),
        Command::Capture {
            project,
            frame,
            range,
            output: output_dir,
            fps,
            backend,
            motion_blur,
            width,
            height,
            effect_fuel_limit,
        } => dispatch_capture(
            project,
            frame,
            range,
            output_dir,
            fps.as_deref(),
            &backend,
            motion_blur,
            width,
            height,
            effect_fuel_limit,
            session_id,
            output,
        ),
        Command::Events {
            follow,
            project,
            inspect,
            evidence,
            interval_ms,
            max_events,
            since,
        } => events::dispatch(
            follow,
            project,
            inspect,
            evidence,
            interval_ms,
            max_events,
            since,
            session_id,
            output,
        ),
        Command::Inspect {
            project,
            frame,
            timeline,
            reference,
            output: report_path,
            evidence: evidence_dir,
            fps,
            backend,
            motion_blur,
            values,
            feedback,
            sheet,
            step,
            columns,
            cell_width,
            cell_height,
            effect_fuel_limit,
        } => dispatch_inspect(
            project,
            frame,
            timeline,
            reference,
            report_path,
            evidence_dir,
            fps.as_deref(),
            &backend,
            motion_blur,
            values,
            feedback,
            sheet,
            step,
            columns,
            cell_width,
            cell_height,
            effect_fuel_limit,
            session_id,
            output,
        ),
    }
}

#[derive(Debug, Serialize)]
struct Status {
    product: &'static str,
    version: &'static str,
    engine: EngineStatus,
    installation: InstallationStatus,
    fonts: FontStatus,
}

#[derive(Debug, Clone, Serialize)]
struct FontStatus {
    source: String,
    faces: usize,
    face_count: usize,
    families: usize,
    family_count: usize,
    family_names: Vec<String>,
    ninocut_fonts: Option<String>,
    user_fonts: String,
    user_fonts_count: usize,
    user_font_faces: usize,
    user_font_family_count: usize,
    user_font_families: Vec<String>,
    sources: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct EngineStatus {
    state: &'static str,
    reason: &'static str,
}

#[derive(Debug, Serialize)]
struct InstallationStatus {
    root: String,
    exists: bool,
}

impl Status {
    fn current() -> Self {
        let root = default_install_root();
        let exists = root.is_dir();
        Self {
            product: PRODUCT_NAME,
            version: VERSION,
            engine: EngineStatus {
                state: "ready",
                reason: "the local engine is available; render, capture, and inspect are implemented",
            },
            installation: InstallationStatus {
                root: root.display().to_string(),
                exists,
            },
            fonts: font_status(),
        }
    }

    fn print(&self) {
        println!("{} {}", self.product, self.version);
        println!(
            "engine:       {} - {}",
            self.engine.state, self.engine.reason
        );
        let suffix = if self.installation.exists {
            "exists"
        } else {
            "not created"
        };
        println!(
            "install root: {} ({})",
            self.installation.root, suffix
        );
        match &self.fonts.error {
            Some(error) => println!(
                "fonts:        {} - error: {error}",
                self.fonts.source
            ),
            None => println!(
                "fonts:        {} - {} face(s), {} family(ies) from {}",
                self.fonts.source,
                self.fonts.faces,
                self.fonts.families,
                if self.fonts.sources.is_empty() {
                    "none".to_string()
                } else {
                    self.fonts.sources.join(", ")
                }
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct CapabilityArg {
    name: String,
    long: Option<String>,
    short: Option<String>,
    value_name: Option<String>,
    takes_value: bool,
    required: bool,
    positional: bool,
    global: bool,
    default: Option<String>,
    possible_values: Vec<String>,
    help: Option<String>,
    aliases: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
struct Capability {
    command: String,
    summary: String,
    implemented: bool,
    requires_session: bool,
    mutating: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    mutating_flags: Vec<String>,
    flags: Vec<CapabilityArg>,
}

fn capability_path_requires_session(path: &str) -> bool {
    if matches!(
        path,
        "version"
            | "status"
            | "capabilities"
            | "install"
            | "uninstall"
            | "update"
            | "start"
            | "stop"
            | "logs"
            | "resources"
            | "events"
            | "get-skills"
            | "workflow.validate"
    ) {
        return false;
    }
    if matches!(
        path,
        "ui"
            | "help"
            | "codec.capabilities"
            | "codec.hardware"
            | "audio.instruments"
            | "font.list"
            | "font.import"
            | "font.remove"
            | "text.measure"
    ) {
        return false;
    }
    if path == "ai" || path == "ai.providers" || path.starts_with("ai.models") {
        return false;
    }
    if path == "session" || path.starts_with("session.") {
        return false;
    }
    if path == "plugin" || path.starts_with("plugin.") {
        return false;
    }
    true
}

fn capability_path_is_mutating(path: &str) -> bool {
    if matches!(
        path,
        "version"
            | "status"
            | "capabilities"
            | "resources"
            | "logs"
            | "render.status"
            | "inspect"
            | "events"
            | "ai.providers"
            | "timeline.audio"
            | "codec.probe"
            | "codec.capabilities"
            | "codec.hardware"
            | "animation.evaluate"
            | "font.list"
            | "text.measure"
            | "audio.analyze"
            | "audio.instruments"
            | "checkpoint.compare"
            | "workflow.validate"
            | "workflow.status"
            | "project.qa"
            | "project.template.validate"
            | "project.template.show"
    ) {
        return false;
    }
    if matches!(path, "font.import" | "font.remove") {
        return true;
    }
    if let Some(last) = path.rsplit('.').next() {
        if matches!(
            last,
            "list"
                | "show"
                | "bounds"
                | "tree"
                | "query"
                | "info"
                | "context"
                | "inspect"
                | "validate"
                | "probe"
                | "capabilities"
                | "analyze"
                | "search"
                | "versions"
                | "providers"
                | "presets"
                | "compare"
        ) {
            return false;
        }
    }
    if matches!(
        path,
        "project"
            | "image"
            | "node"
            | "node.mask"
            | "node.effect"
            | "asset"
            | "animation"
            | "animation.clip"
            | "animation.channel"
            | "animation.keyframe"
            | "animation.modifier"
            | "timeline"
            | "timeline.track"
            | "timeline.clip"
            | "timeline.transition"
            | "timeline.marker"
            | "render"
            | "codec"
            | "audio"
            | "ai"
            | "ai.models"
            | "session"
            | "plugin"
            | "checkpoint"
            | "capture"
    ) {
        return false;
    }
    true
}

fn capability_arg(arg: &clap::Arg) -> CapabilityArg {
    let takes_value = arg.get_action().takes_values();
    let value_name = if takes_value {
        arg.get_value_names()
            .and_then(|names| names.first())
            .map(ToString::to_string)
    } else {
        None
    };
    let default = arg
        .get_default_values()
        .first()
        .map(|value| value.to_string_lossy().into_owned());
    let mut aliases: Vec<String> = arg
        .get_visible_aliases()
        .map(|aliases| aliases.iter().map(ToString::to_string).collect())
        .unwrap_or_default();
    if let Some(hidden) = arg.get_aliases() {
        for alias in hidden {
            let alias = alias.to_string();
            if !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
    }
    aliases.sort();
    CapabilityArg {
        name: arg.get_id().as_str().to_string(),
        long: arg.get_long().map(str::to_string),
        short: arg.get_short().map(|value| value.to_string()),
        value_name,
        takes_value,
        required: arg.is_required_set(),
        positional: arg.is_positional(),
        global: arg.is_global_set(),
        default,
        possible_values: arg
            .get_possible_values()
            .into_iter()
            .map(|value| value.get_name().to_string())
            .collect(),
        help: arg.get_help().map(ToString::to_string),
        aliases,
    }
}

fn capabilities() -> Vec<Capability> {
    const IMPLEMENTED: &[&str] = &[
        "version",
        "status",
        "capabilities",
        "events",
        "plugin.list",
        "plugin.search",
        "plugin.install",
        "plugin.inspect",
        "plugin.remove",
        "plugin.enable",
        "plugin.disable",
        "plugin.marketplace-refresh",
        "plugin.marketplace-info",
        "plugin.marketplace-versions",
        "plugin.marketplace-install",
        "plugin.install-official",
        "plugin.marketplace-update",
        "render.start",
        "capture",
        "inspect",
        "font.list",
        "font.import",
        "font.remove",
        "text.measure",
        "install",
        "uninstall",
        "project.create",
        "project.add-node",
        "project.add-preset",
        "project.import-otio",
        "project.materialize-html",
        "project.export-html",
        "codec.probe",
        "codec.capabilities",
        "codec.hardware",
        "codec.vp8",
        "codec.av1",
        "codec.hevc",
        "codec.prores",
        "codec.dnx",
        "codec.mxf",
        "codec.apv",
        "codec.theora",
        "codec.heaac",
        "codec.h264",
        "codec.webm",
        "codec.mp4",
        "codec.avi",
        "codec.frames",
        "codec.apng",
        "codec.gif",
        "codec.webp",
        "codec.mp3",
        "codec.flac",
        "codec.alac",
        "codec.jpeg",
        "codec.ogg",
        "codec.convert",
        "ai.providers",
        "ai.models.list",
        "ai.models.presets",
        "ai.models.install-preset",
        "ai.models.install",
        "ai.models.resolve",
        "ai.tts",
        "ai.stt",
        "project.state",
        "project.open",
        "project.close",
        "project.info",
        "project.context",
        "project.collect",
        "project.doctor",
        "project.qa",
        "project.memory.show",
        "project.memory.set",
        "project.update",
        "project.validate",
        "project.save",
        "project.patch.apply",
        "project.template.validate",
        "project.template.show",
        "project.template.apply",
        "project.template.vary",
        "workflow.validate",
        "workflow.run",
        "workflow.status",
        "workflow.resume",
        "image.create",
        "image.export",
        "node.create",
        "node.list",
        "node.show",
        "node.bounds",
        "node.tree",
        "node.update",
        "node.delete",
        "node.duplicate",
        "node.reparent",
        "node.reorder",
        "node.import",
        "node.query",
        "node.effect.add",
        "node.effect.update",
        "node.effect.remove",
        "node.effect.list",
        "node.plugin-effect.add",
        "node.plugin-effect.update",
        "node.plugin-effect.remove",
        "node.plugin-effect.list",
        "node.mask.add",
        "node.mask.update",
        "node.mask.remove",
        "node.mask.list",
        "precomp.create",
        "precomp.update",
        "precomp.remove",
        "precomp.list",
        "precomp.show",
        "asset.list",
        "asset.import",
        "asset.remove",
        "asset.relink",
        "asset.info",
        "animation.clip.add",
        "animation.clip.remove",
        "animation.clip.list",
        "animation.clip.show",
        "animation.clip.update",
        "animation.clip.duplicate",
        "animation.clip.stagger",
        "animation.clip.import",
        "animation.evaluate",
        "animation.channel.add",
        "animation.channel.remove",
        "animation.channel.list",
        "animation.channel.shift",
        "animation.channel.set-keyframes",
        "animation.keyframe.add",
        "animation.keyframe.update",
        "animation.keyframe.remove",
        "animation.keyframe.list",
        "animation.modifier.list",
        "animation.modifier.add",
        "animation.modifier.remove",
        "timeline.info",
        "timeline.create",
        "timeline.set-duration",
        "timeline.set-in-out",
        "timeline.audio",
        "timeline.track.add",
        "timeline.track.update",
        "timeline.track.remove",
        "timeline.track.list",
        "timeline.clip.add",
        "timeline.clip.update",
        "timeline.clip.remove",
        "timeline.clip.list",
        "timeline.transition.set",
        "timeline.transition.clear",
        "timeline.marker.add",
        "timeline.marker.update",
        "timeline.marker.remove",
        "timeline.marker.list",
        "session.start",
        "session.list",
        "session.show",
        "session.update",
        "session.stop",
        "checkpoint.create",
        "checkpoint.list",
        "checkpoint.restore",
        "checkpoint.compare",
        "update",
        "start",
        "stop",
        "logs",
        "resources",
        "render.stop",
        "render.status",
        "audio.synth",
        "audio.analyze",
        "audio.compose",
        "audio.instruments",
        "audio.master",
        "audio.effect",
        "audio.react",
    ];

    fn walk(
        command: &clap::Command,
        prefix: &str,
        globals: &[CapabilityArg],
        capabilities: &mut Vec<Capability>,
    ) {
        for subcommand in command.get_subcommands() {
            let path = if prefix.is_empty() {
                subcommand.get_name().to_string()
            } else {
                format!("{prefix}.{}", subcommand.get_name())
            };
            let mut flags: Vec<CapabilityArg> = subcommand
                .get_arguments()
                .map(capability_arg)
                .collect();
            for global in globals {
                let duplicate = flags.iter().any(|flag| {
                    (flag.long.is_some() && flag.long == global.long)
                        || (flag.long.is_none() && flag.name == global.name)
                });
                if !duplicate {
                    flags.push(global.clone());
                }
            }
            let mutating_flags = if path == "project.doctor" {
                vec!["apply-safe".to_owned()]
            } else if path == "project.template.vary" {
                vec!["out-dir".to_owned()]
            } else {
                Vec::new()
            };
            capabilities.push(Capability {
                implemented: IMPLEMENTED.contains(&path.as_str()),
                requires_session: capability_path_requires_session(&path),
                mutating: capability_path_is_mutating(&path),
                mutating_flags,
                flags,
                command: path.clone(),
                summary: subcommand
                    .get_about()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            });
            walk(subcommand, &path, globals, capabilities);
        }
    }

    let root = Cli::command();
    let root_flags: Vec<CapabilityArg> = root.get_arguments().map(capability_arg).collect();
    let globals: Vec<CapabilityArg> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .map(capability_arg)
        .collect();
    let mut capabilities = Vec::new();
    walk(&root, "", &globals, &mut capabilities);
    for capability in &mut capabilities {
        let defaults: &[(&str, &str)] = match capability.command.as_str() {
            "render.start" => &[("target-lufs", "-14")],
            "codec.mp3" => &[("bitrate", "192"), ("quality", "4")],
            _ => &[],
        };
        for (long, value) in defaults {
            for flag in &mut capability.flags {
                if flag.long.as_deref() == Some(*long) {
                    flag.default = Some((*value).to_string());
                }
            }
        }
    }
    capabilities.push(Capability {
        implemented: true,
        requires_session: false,
        mutating: true,
        mutating_flags: Vec::new(),
        flags: root_flags,
        command: "get-skills".to_string(),
        summary: "Write bundled agent skills into --dir and exit".to_string(),
    });
    capabilities
}

struct LoadedInput {
    scene: Scene,
    assets: AssetMap,
    /// Forced HTML interaction states from the project, empty for scenes.
    html_states: HtmlStates,
    fps: Option<FrameRate>,
    timeline: Option<ninocut_anim::Timeline>,
    asset_paths: BTreeMap<ninocut_core::AssetId, PathBuf>,
}

const MAX_NATIVE_MEDIA_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Default)]
struct NativeAssetCache {
    bytes: Option<Result<Vec<u8>, String>>,
    probe: Option<Result<ninocut_codec::MediaInfo, String>>,
    frames: Option<Result<Vec<ninocut_render::Frame>, String>>,
    audio: Option<Result<Option<ninocut_codec::AudioBuffer>, String>>,
}

/// Per-render native media decoding state: project asset paths, cached source
/// bytes, native probes, decoded video frames, decoded audio, and the optional
/// timeline. Scene video nodes, timeline video clips, and timeline audio
/// mixing share this cache so each asset's source file is read once and decoded
/// at most once per render command.
struct MediaContext {
    timeline: Option<ninocut_anim::Timeline>,
    asset_paths: BTreeMap<ninocut_core::AssetId, PathBuf>,
    cache: BTreeMap<ninocut_core::AssetId, NativeAssetCache>,
}

fn read_native_media_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("read {}: {error}", path.display()))?;
    if metadata.len() > MAX_NATIVE_MEDIA_BYTES {
        return Err(format!(
            "media file {} exceeds the 2 GiB native decode limit",
            path.display()
        ));
    }
    std::fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))
}

fn read_cached_native_media_bytes<'a>(
    cache: &'a mut Option<Result<Vec<u8>, String>>,
    path: &Path,
) -> &'a Result<Vec<u8>, String> {
    cache.get_or_insert_with(|| read_native_media_bytes(path))
}

fn decode_native_frames(
    format: ninocut_codec::ContainerFormat,
    bytes: &[u8],
) -> Result<Vec<ninocut_render::Frame>, String> {
    let codec_frames = match format {
        ninocut_codec::ContainerFormat::Mp4 => {
            ninocut_codec::decode_native_mp4(&bytes)
                .map_err(|error| error.to_string())?
                .0
        }
        ninocut_codec::ContainerFormat::MpegTs => {
            ninocut_codec::decode_mpegts(&bytes)
                .map_err(|error| error.to_string())?
                .0
        }
        ninocut_codec::ContainerFormat::Flv => {
            ninocut_codec::decode_flv(&bytes)
                .map_err(|error| error.to_string())?
                .0
        }
        ninocut_codec::ContainerFormat::Avi => {
            ninocut_codec::decode_mjpeg_avi(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Webm => {
            ninocut_codec::decode_native_webm(&bytes)
                .map_err(|error| error.to_string())?
                .0
        }
        ninocut_codec::ContainerFormat::Matroska => {
            ninocut_codec::decode_native_mkv(&bytes)
                .map_err(|error| error.to_string())?
                .0
        }
        ninocut_codec::ContainerFormat::Png => {
            vec![ninocut_codec::decode_png(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Bmp => {
            vec![ninocut_codec::decode_bmp(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Dds => {
            vec![ninocut_codec::decode_dds(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Ktx2 => {
            vec![ninocut_codec::decode_ktx2(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Tga => {
            vec![ninocut_codec::decode_tga(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Ico => {
            vec![ninocut_codec::decode_ico(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Cur => {
            vec![ninocut_codec::decode_cur(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Xbm => {
            vec![ninocut_codec::decode_xbm(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Xpm => {
            vec![ninocut_codec::decode_xpm(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Pcx => {
            vec![ninocut_codec::decode_pcx(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Pict => {
            vec![ninocut_codec::decode_pict(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::SunRaster => {
            vec![ninocut_codec::decode_sunraster(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::SgiRgb => {
            vec![ninocut_codec::decode_sgi_rgb(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Xwd => {
            vec![ninocut_codec::decode_xwd(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Dpx => {
            vec![ninocut_codec::decode_dpx(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Cineon => {
            vec![ninocut_codec::decode_cineon(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Emf => {
            vec![ninocut_codec::decode_emf(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Wmf => {
            vec![ninocut_codec::decode_wmf(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Tiff => {
            vec![ninocut_codec::decode_tiff(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Exr => {
            vec![ninocut_codec::decode_exr_rgba8(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Hdr => {
            vec![ninocut_codec::decode_hdr_rgba8(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Icns => {
            vec![ninocut_codec::decode_icns(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Avif => {
            vec![ninocut_codec::decode_avif(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Heif => {
            vec![ninocut_codec::decode_heif(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Qoi => {
            vec![ninocut_codec::decode_qoi(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Jxl => {
            vec![ninocut_codec::decode_jxl(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Jpeg2000 => {
            vec![ninocut_codec::decode_jpeg2000(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Netpbm => {
            vec![ninocut_codec::decode_netpbm(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Psd => {
            vec![ninocut_codec::decode_psd(&bytes).map_err(|error| error.to_string())?]
        }
        ninocut_codec::ContainerFormat::Gif => {
            ninocut_codec::decode_gif(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Webp => {
            ninocut_codec::decode_webp_frames(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::IvfVp8 => {
            ninocut_codec::decode_vp8_ivf(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::IvfAv1 => {
            ninocut_codec::decode_av1_ivf(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::H264 => {
            ninocut_codec::decode_h264_annexb(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Hevc => {
            ninocut_codec::decode_hevc_annexb(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::ProRes => {
            ninocut_codec::decode_prores_mov(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Dnx => {
            ninocut_codec::decode_dnx_mov(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Mxf => {
            ninocut_codec::decode_mxf(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Apv => {
            ninocut_codec::decode_apv(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::Mpeg1Video | ninocut_codec::ContainerFormat::Mpeg2Video => {
            ninocut_codec::decode_mpeg_video(&bytes).map_err(|error| error.to_string())?
        }
        ninocut_codec::ContainerFormat::OggTheora => {
            ninocut_codec::decode_theora_ogv(&bytes).map_err(|error| error.to_string())?
        }
        _ => {
            return Err(
                "unsupported video container; native decoding supports MP4, MPEG-TS, FLV, AVI, WebM/Matroska, IVF VP8/AV1, H.264 Annex-B, HEVC Annex-B, ProRes MOV, DNx MOV, MXF, APV, MPEG-1/MPEG-2 video, Ogg Theora, PNG, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT, Sun Raster, SGI RGB, TIFF, OpenEXR, HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm, PSD, GIF, and WebP"
                    .to_string(),
            );
        }
    };
    let mut frames = Vec::with_capacity(codec_frames.len());
    for frame in codec_frames {
        let width = frame.width();
        let height = frame.height();
        let converted = ninocut_render::Frame::from_rgba8(width, height, frame.into_rgba())
            .map_err(|error| format!("decoded video frame: {error}"))?;
        frames.push(converted);
    }
    Ok(frames)
}

fn audio_buffer_to_extended(audio: &ninocut_codec::AudioBuffer) -> ninocut_codec::FlacAudio {
    ninocut_codec::FlacAudio {
        sample_rate: audio.sample_rate(),
        channels: audio.channels(),
        bits_per_sample: 16,
        samples_interleaved_i32: audio
            .samples()
            .iter()
            .map(|sample| i32::from(*sample))
            .collect(),
    }
}

pub(crate) fn extended_audio_to_buffer(
    audio: &ninocut_codec::FlacAudio,
) -> Result<ninocut_codec::AudioBuffer, ninocut_codec::CodecError> {
    let samples: Vec<i16> = match audio.bits_per_sample {
        8 => audio
            .samples_interleaved_i32
            .iter()
            .map(|sample| (*sample << 8) as i16)
            .collect(),
        16 => audio
            .samples_interleaved_i32
            .iter()
            .map(|sample| *sample as i16)
            .collect(),
        24 => audio
            .samples_interleaved_i32
            .iter()
            .map(|sample| (*sample >> 8) as i16)
            .collect(),
        32 => audio
            .samples_interleaved_i32
            .iter()
            .map(|sample| (*sample >> 16) as i16)
            .collect(),
        other => {
            return Err(ninocut_codec::CodecError::Unsupported(format!(
                "audio bit depth {other} is not 8, 16, 24, or 32"
            )));
        }
    };
    ninocut_codec::AudioBuffer::new(audio.sample_rate, audio.channels, samples)
}

fn alac_audio_to_extended(audio: &ninocut_codec::AlacAudio) -> ninocut_codec::FlacAudio {
    ninocut_codec::FlacAudio {
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        bits_per_sample: audio.bits_per_sample,
        samples_interleaved_i32: audio.samples_interleaved_i32.clone(),
    }
}

fn extended_audio_to_alac(audio: &ninocut_codec::FlacAudio) -> ninocut_codec::AlacAudio {
    ninocut_codec::AlacAudio {
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        bits_per_sample: audio.bits_per_sample,
        samples_interleaved_i32: audio.samples_interleaved_i32.clone(),
    }
}

pub(crate) fn extended_audio_sample_scale(
    bits_per_sample: u8,
) -> Result<f32, ninocut_codec::CodecError> {
    match bits_per_sample {
        8 => Ok(128.0f32),
        16 => Ok(32768.0f32),
        24 => Ok(8_388_608.0f32),
        32 => Ok(2_147_483_648.0f32),
        other => Err(ninocut_codec::CodecError::Unsupported(format!(
            "audio bit depth {other} is not 8, 16, 24, or 32"
        ))),
    }
}

pub(crate) fn extended_audio_to_f32(
    audio: &ninocut_codec::FlacAudio,
) -> Result<Vec<f32>, ninocut_codec::CodecError> {
    let scale = extended_audio_sample_scale(audio.bits_per_sample)?;
    Ok(audio
        .samples_interleaved_i32
        .iter()
        .map(|sample| *sample as f32 / scale)
        .collect())
}

fn decode_ogg_first_stream(
    bytes: &[u8],
) -> Result<ninocut_codec::AudioBuffer, ninocut_codec::CodecError> {
    let serials = ninocut_codec::ogg_stream_serials(bytes)?;
    let Some(serial) = serials.first() else {
        return Err(ninocut_codec::CodecError::Decode(
            "Ogg stream contains no logical streams".to_string(),
        ));
    };
    ninocut_codec::decode_ogg_stream(bytes, *serial)
}

/// Decode any supported audio file/stream into extended interleaved PCM.
pub(crate) fn decode_audio_supported(
    container: ninocut_codec::ContainerFormat,
    bytes: &[u8],
) -> Result<(ninocut_codec::FlacAudio, &'static str), ErrorInfo> {
    use ninocut_codec::ContainerFormat;
    let pcm = |audio: ninocut_codec::AudioBuffer, label: &'static str| {
        (audio_buffer_to_extended(&audio), label)
    };
    match container {
        ContainerFormat::Wav => {
            let audio = ninocut_codec::decode_wav_pcm_extended(bytes).map_err(codec_error)?;
            Ok((audio, "wav"))
        }
        ContainerFormat::Aiff => {
            let audio = ninocut_codec::decode_aiff_pcm_extended(bytes).map_err(codec_error)?;
            Ok((audio, "aiff"))
        }
        ContainerFormat::Aifc => {
            let audio = ninocut_codec::decode_aiff_pcm_extended(bytes).map_err(codec_error)?;
            Ok((audio, "aifc"))
        }
        ContainerFormat::Caf => {
            let audio = ninocut_codec::decode_caf_pcm_extended(bytes).map_err(codec_error)?;
            Ok((audio, "caf"))
        }
        ContainerFormat::Mp3 => {
            let audio = ninocut_codec::decode_mp3(bytes).map_err(codec_error)?;
            Ok(pcm(audio, "mp3"))
        }
        ContainerFormat::Flac => {
            let audio = ninocut_codec::decode_flac_extended(bytes).map_err(codec_error)?;
            Ok((audio, "flac"))
        }
        ContainerFormat::Ogg => {
            if detect_ogg_codec(bytes) == Some("flac") {
                let serials = ninocut_codec::ogg_stream_serials(bytes).map_err(codec_error)?;
                let serial = serials.first().copied().ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "Ogg stream contains no logical streams",
                    )
                })?;
                let audio =
                    ninocut_codec::decode_ogg_flac_stream_extended(bytes, serial).map_err(codec_error)?;
                Ok((audio, "ogg-flac"))
            } else {
                let audio = decode_ogg_first_stream(bytes).map_err(codec_error)?;
                Ok(pcm(audio, "ogg"))
            }
        }
        ContainerFormat::AacAdts => {
            let audio = ninocut_codec::decode_heaac_adts(bytes).map_err(codec_error)?;
            Ok(pcm(audio, "aac-adts"))
        }
        ContainerFormat::Ac3 => {
            let audio = ninocut_codec::decode_ac3(bytes).map_err(codec_error)?;
            Ok(pcm(audio, "ac3"))
        }
        ContainerFormat::Eac3 => {
            let audio = ninocut_codec::decode_eac3(bytes).map_err(codec_error)?;
            Ok(pcm(audio, "eac3"))
        }
        ContainerFormat::WavPack => {
            let audio = ninocut_codec::decode_wavpack(bytes).map_err(codec_error)?;
            Ok(pcm(audio, "wavpack"))
        }
        ContainerFormat::Mp4 => {
            let info = ninocut_codec::probe_media(bytes).map_err(codec_error)?;
            if info.audio_codec.as_deref() == Some("flac") {
                let audio = ninocut_codec::decode_flac_m4a_extended(bytes).map_err(codec_error)?;
                Ok((audio, "flac-mp4"))
            } else if info.audio_codec.as_deref() == Some("alac") {
                let audio = ninocut_codec::decode_alac_m4a_extended(bytes).map_err(codec_error)?;
                Ok((alac_audio_to_extended(&audio), "alac-mp4"))
            } else if info.audio_codec.as_deref() == Some("opus") {
                let audio = ninocut_codec::decode_opus_m4a(bytes).map_err(codec_error)?;
                Ok(pcm(audio, "opus-mp4"))
            } else {
                let audio = ninocut_codec::decode_m4a(bytes).map_err(codec_error)?;
                Ok(pcm(audio, "mp4"))
            }
        }
        ContainerFormat::Avi => {
            let audio = ninocut_codec::decode_mjpeg_avi_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "AVI file has no audio stream")
            })?;
            Ok(pcm(audio, "avi"))
        }
        ContainerFormat::MpegTs => {
            let audio = ninocut_codec::decode_mpegts_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "MPEG-TS file has no audio stream",
                )
            })?;
            Ok(pcm(audio, "mpegts"))
        }
        ContainerFormat::Flv => {
            let audio = ninocut_codec::decode_flv_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "FLV file has no audio stream")
            })?;
            Ok(pcm(audio, "flv"))
        }
        ContainerFormat::Webm => {
            let (_, audio) = ninocut_codec::decode_native_webm(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "WebM file has no audio stream")
            })?;
            Ok(pcm(audio, "webm"))
        }
        ContainerFormat::Matroska => {
            let (_, audio) = ninocut_codec::decode_native_mkv(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "Matroska file has no audio stream",
                )
            })?;
            Ok(pcm(audio, "matroska"))
        }
        ContainerFormat::ProRes => {
            let (_, audio) =
                ninocut_codec::decode_prores_mov_with_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "ProRes MOV file has no audio stream",
                )
            })?;
            Ok(pcm(audio, "prores"))
        }
        ContainerFormat::Dnx => {
            let (_, audio) =
                ninocut_codec::decode_dnx_mov_with_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "DNx MOV file has no audio stream",
                )
            })?;
            Ok(pcm(audio, "dnx"))
        }
        ContainerFormat::Mxf => {
            let (_, audio) = ninocut_codec::decode_mxf_with_audio(bytes).map_err(codec_error)?;
            let audio = audio.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "MXF file has no audio stream",
                )
            })?;
            Ok(pcm(audio, "mxf"))
        }
        ContainerFormat::Apv => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "APV input is video-only and has no audio stream",
        )),
        ContainerFormat::Mpeg1Video | ContainerFormat::Mpeg2Video => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "MPEG video input is video-only and has no audio stream",
        )),
        ContainerFormat::OggTheora => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "Ogg Theora input is video-only and has no audio stream",
        )),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unsupported audio container {:?}; supported audio inputs are WAV/RF64, AIFF/AIFC, CAF, MP3, FLAC, Ogg Opus/Vorbis/FLAC, HE-AAC ADTS, AC-3, E-AC-3, WavPack, MP4, MPEG-TS, FLV, AVI, WebM, Matroska, ProRes MOV, DNx MOV, and MXF audio streams (APV and MPEG video are video-only)",
                other
            ),
        )),
    }
}

fn decode_native_audio(
    format: ninocut_codec::ContainerFormat,
    bytes: &[u8],
    probe: Option<&ninocut_codec::MediaInfo>,
) -> Result<Option<ninocut_codec::AudioBuffer>, String> {
    match format {
        ninocut_codec::ContainerFormat::Wav => {
            let audio = ninocut_codec::decode_wav_pcm_extended(&bytes)
                .map_err(|error| error.to_string())?;
            extended_audio_to_buffer(&audio)
                .map(Some)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Aiff | ninocut_codec::ContainerFormat::Aifc => {
            let audio = ninocut_codec::decode_aiff_pcm_extended(&bytes)
                .map_err(|error| error.to_string())?;
            extended_audio_to_buffer(&audio)
                .map(Some)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Caf => {
            let audio = ninocut_codec::decode_caf_pcm_extended(&bytes)
                .map_err(|error| error.to_string())?;
            extended_audio_to_buffer(&audio)
                .map(Some)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Mp4 => {
            let audio_codec = match probe {
                Some(info) => info.audio_codec.clone(),
                None => {
                    let info =
                        ninocut_codec::probe_media(bytes).map_err(|error| error.to_string())?;
                    info.audio_codec
                }
            };
            if audio_codec.as_deref() == Some("flac") {
                let audio = ninocut_codec::decode_flac_m4a_extended(&bytes)
                    .map_err(|error| error.to_string())?;
                extended_audio_to_buffer(&audio)
                    .map(Some)
                    .map_err(|error| error.to_string())
            } else if audio_codec.as_deref() == Some("alac") {
                let audio = ninocut_codec::decode_alac_m4a_extended(&bytes)
                    .map_err(|error| error.to_string())?;
                let extended = alac_audio_to_extended(&audio);
                extended_audio_to_buffer(&extended)
                    .map(Some)
                    .map_err(|error| error.to_string())
            } else if audio_codec.as_deref() == Some("opus") {
                ninocut_codec::decode_opus_m4a(&bytes)
                    .map(Some)
                    .map_err(|error| error.to_string())
            } else {
                ninocut_codec::decode_m4a(&bytes)
                    .map(Some)
                    .map_err(|error| error.to_string())
            }
        }
        ninocut_codec::ContainerFormat::MpegTs => ninocut_codec::decode_mpegts_audio(&bytes)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::Flv => ninocut_codec::decode_flv_audio(&bytes)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::Avi => {
            ninocut_codec::decode_mjpeg_avi_audio(&bytes).map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Webm => {
            ninocut_codec::decode_native_webm(&bytes)
                .map(|(_, audio)| audio)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Matroska => {
            ninocut_codec::decode_native_mkv(&bytes)
                .map(|(_, audio)| audio)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::ProRes => {
            ninocut_codec::decode_prores_mov_with_audio(&bytes)
                .map(|(_, audio)| audio)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Dnx => {
            ninocut_codec::decode_dnx_mov_with_audio(&bytes)
                .map(|(_, audio)| audio)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Mxf => {
            ninocut_codec::decode_mxf_with_audio(&bytes)
                .map(|(_, audio)| audio)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Apv => Ok(None),
        ninocut_codec::ContainerFormat::Mpeg1Video | ninocut_codec::ContainerFormat::Mpeg2Video => {
            Ok(None)
        }
        ninocut_codec::ContainerFormat::Mp3 => ninocut_codec::decode_mp3(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::Flac => {
            let audio = ninocut_codec::decode_flac_extended(&bytes)
                .map_err(|error| error.to_string())?;
            extended_audio_to_buffer(&audio)
                .map(Some)
                .map_err(|error| error.to_string())
        }
        ninocut_codec::ContainerFormat::Ogg => {
            if detect_ogg_codec(&bytes) == Some("flac") {
                let serials = ninocut_codec::ogg_stream_serials(&bytes)
                    .map_err(|error| error.to_string())?;
                let serial = serials.first().copied().ok_or_else(|| {
                    "Ogg stream contains no logical streams".to_string()
                })?;
                let audio = ninocut_codec::decode_ogg_flac_stream_extended(&bytes, serial)
                    .map_err(|error| error.to_string())?;
                extended_audio_to_buffer(&audio)
                    .map(Some)
                    .map_err(|error| error.to_string())
            } else {
                decode_ogg_first_stream(&bytes)
                    .map(Some)
                    .map_err(|error| error.to_string())
            }
        }
        ninocut_codec::ContainerFormat::AacAdts => ninocut_codec::decode_heaac_adts(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::Ac3 => ninocut_codec::decode_ac3(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::Eac3 => ninocut_codec::decode_eac3(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        ninocut_codec::ContainerFormat::WavPack => ninocut_codec::decode_wavpack(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        _ => Err(
            "unsupported audio container; native decoding supports WAV/RF64, AIFF/AIFC, CAF, MP3, FLAC, Ogg Opus/Vorbis/FLAC, HE-AAC ADTS, AC-3, E-AC-3, WavPack, MP4, MPEG-TS, FLV, AVI, WebM, Matroska, ProRes MOV, DNx MOV, and MXF"
                .to_string(),
        ),
    }
}

impl MediaContext {
    fn from_input(input: &LoadedInput) -> Self {
        Self {
            timeline: input.timeline.clone(),
            asset_paths: input.asset_paths.clone(),
            cache: BTreeMap::new(),
        }
    }

    fn probe_asset(
        &mut self,
        asset: &ninocut_core::AssetId,
        path: &Path,
    ) -> (Result<ninocut_codec::MediaInfo, String>, bool) {
        let entry = self.cache.entry(asset.clone()).or_default();
        let mut fresh = false;
        if entry.probe.is_none() {
            let probe = {
                let bytes = read_cached_native_media_bytes(&mut entry.bytes, path);
                match bytes {
                    Ok(bytes) => ninocut_codec::probe_media(bytes).map_err(|error| error.to_string()),
                    Err(message) => Err(message.clone()),
                }
            };
            entry.probe = Some(probe);
            fresh = true;
        }
        let result = match entry.probe.as_ref() {
            Some(Ok(info)) => Ok(info.clone()),
            Some(Err(message)) => Err(message.clone()),
            None => Err("media probe result was not cached".to_string()),
        };
        (result, fresh)
    }

    fn frame_at(
        &mut self,
        asset: &ninocut_core::AssetId,
        path: &Path,
        index: u64,
    ) -> Result<ninocut_render::Frame, String> {
        let entry = self.cache.entry(asset.clone()).or_default();
        if entry.frames.is_none() {
            let probed_format = match entry.probe.as_ref() {
                Some(Ok(info)) => Some(info.container),
                _ => None,
            };
            let format_result = match probed_format {
                Some(format) => Ok(format),
                None => ninocut_codec::probe_path(path).map_err(|error| error.to_string()),
            };
            let result = match format_result {
                Ok(format) => {
                    let bytes = read_cached_native_media_bytes(&mut entry.bytes, path);
                    match bytes {
                        Ok(bytes) => decode_native_frames(format, bytes),
                        Err(message) => Err(message.clone()),
                    }
                }
                Err(message) => Err(message),
            };
            entry.frames = Some(result);
        }
        match entry.frames.as_ref() {
            Some(Ok(frames)) => {
                let index = usize::try_from(index)
                    .map_err(|_| format!("video frame index {index} is out of range"))?;
                frames.get(index).cloned().ok_or_else(|| {
                    format!(
                        "video frame {index} is outside the decoded {}-frame video",
                        frames.len()
                    )
                })
            }
            Some(Err(message)) => Err(message.clone()),
            None => Err("decoded video frames were not cached".to_string()),
        }
    }

    fn audio_for(
        &mut self,
        asset: &ninocut_core::AssetId,
        path: &Path,
    ) -> Result<Option<ninocut_codec::AudioBuffer>, String> {
        let entry = self.cache.entry(asset.clone()).or_default();
        if entry.audio.is_none() {
            let probed = match entry.probe.as_ref() {
                Some(Ok(info)) => Some(info),
                _ => None,
            };
            let format_result = match probed {
                Some(info) => Ok(info.container),
                None => ninocut_codec::probe_path(path).map_err(|error| error.to_string()),
            };
            let result = match format_result {
                Ok(format) => {
                    let bytes = read_cached_native_media_bytes(&mut entry.bytes, path);
                    match bytes {
                        Ok(bytes) => decode_native_audio(format, bytes, probed),
                        Err(message) => Err(message.clone()),
                    }
                }
                Err(message) => Err(message),
            };
            entry.audio = Some(result);
        }
        match entry.audio.as_ref() {
            Some(result) => result.clone(),
            None => Err("decoded audio was not cached".to_string()),
        }
    }

    fn overlays(
        &mut self,
        frame_index: u64,
        frame_rate: FrameRate,
        assets: &AssetMap,
    ) -> Result<(Vec<ninocut_engine::TimelineOverlay>, Vec<RenderWarning>), ErrorInfo> {
        let time = ninocut_core::Time::from_frames(frame_index, frame_rate);
        let samples = match self.timeline.as_ref() {
            Some(timeline) => {
                ninocut_engine::sample_timeline(timeline, time).map_err(engine_error)?
            }
            None => Vec::new(),
        };
        let mut overlays = Vec::new();
        let mut warnings = Vec::new();
        for sample in samples {
            if sample.opacity <= 0.0 {
                continue;
            }
            let Some(asset) = sample.asset.clone() else {
                warnings.push(RenderWarning {
                    node: None,
                    code: "timeline_clip_without_asset".to_string(),
                    message: format!("clip `{}` has no asset reference", sample.clip),
                });
                continue;
            };
            let frame = match sample.kind {
                ninocut_anim::ClipKind::Image => {
                    assets.image_at(&asset, sample.source_time).cloned()
                }
                ninocut_anim::ClipKind::Video => {
                    match self.decode_video_frame(&asset, sample.source_time, frame_rate) {
                        Ok(frame) => frame.map(std::sync::Arc::new),
                        Err(error) => {
                            warnings.push(RenderWarning {
                                node: None,
                                code: "timeline_video_decode".to_string(),
                                message: format!("clip `{}`: {error:?}", sample.clip),
                            });
                            None
                        }
                    }
                }
                _ => None,
            };
            let Some(frame) = frame else {
                warnings.push(RenderWarning {
                    node: None,
                    code: "timeline_missing_asset".to_string(),
                    message: format!(
                        "clip `{}` asset `{asset}` is not available in the asset map",
                        sample.clip
                    ),
                });
                continue;
            };
            let id = match NodeId::new(format!("timeline:{}", sample.clip)) {
                Ok(id) => id,
                Err(error) => {
                    warnings.push(RenderWarning {
                        node: None,
                        code: "timeline_invalid_clip_id".to_string(),
                        message: format!("clip `{}` cannot be an overlay id: {error}", sample.clip),
                    });
                    continue;
                }
            };
            let transition = sample
                .transition
                .zip(sample.transition_progress)
                .map(|(kind, visible)| ninocut_engine::timeline::TimelineOverlayTransition {
                    kind,
                    visible,
                });
            overlays.push(ninocut_engine::TimelineOverlay {
                id,
                frame,
                opacity: sample.opacity,
                transition,
            });
        }
        Ok((overlays, warnings))
    }

    fn decode_video_frame(
        &mut self,
        asset: &ninocut_core::AssetId,
        source_time: ninocut_core::Time,
        fallback_frame_rate: FrameRate,
    ) -> Result<Option<ninocut_render::Frame>, ErrorInfo> {
        let Some(path) = self.asset_paths.get(asset).cloned() else {
            return Ok(None);
        };
        let (probe, _) = self.probe_asset(asset, &path);
        let Ok(info) = probe else {
            return Ok(None);
        };
        if info.width.is_none() || info.height.is_none() {
            return Ok(None);
        }
        let rate = match info
            .frame_rate
            .and_then(|(numerator, denominator)| FrameRate::new(numerator, denominator).ok())
        {
            Some(rate) => rate,
            None => fallback_frame_rate,
        };
        let index = source_time.frame_at(rate).max(0) as u64;
        self.frame_at(asset, &path, index)
            .map(Some)
            .map_err(|message| ErrorInfo::new(ErrorCode::Internal, message))
    }

    /// Decode the source frame for every scene video node and insert it into a
    /// copy of the project asset map used by this render call. Returns `None`
    /// when the scene has no video nodes, so image-only scenes keep rendering
    /// against the shared asset map without a clone.
    ///
    /// Scene video timing has no per-node start: source time is
    /// `source_in + (render_time * speed)` counted from render frame 0.
    /// `source_out` bounds the playable range when present; otherwise the
    /// probed frame count bounds it. Looped nodes wrap inside that range and
    /// non-looped nodes clamp to its last frame.
    fn scene_video_assets(
        &mut self,
        input: &LoadedInput,
        frame_index: u64,
        frame_rate: FrameRate,
        warnings: &mut Vec<RenderWarning>,
    ) -> Result<Option<AssetMap>, ErrorInfo> {
        if !input
            .scene
            .nodes()
            .any(|node| matches!(node.kind, NodeKind::Video { .. }))
        {
            return Ok(None);
        }

        let mut assets = input.assets.clone();
        let elapsed = ninocut_core::Time::from_frames(frame_index, frame_rate);
        let mut assigned: BTreeMap<ninocut_core::AssetId, u64> = BTreeMap::new();

        for node in input.scene.nodes() {
            let NodeKind::Video {
                asset,
                source_in,
                source_out,
                speed,
                looped,
                ..
            } = &node.kind
            else {
                continue;
            };
            // A node whose asset is not declared in the project stays a
            // missing-video warning from the engine; there is no path to decode.
            let Some(path) = self.asset_paths.get(asset).cloned() else {
                continue;
            };
            let (probe, fresh) = self.probe_asset(asset, &path);
            let info = match probe {
                Ok(info) if info.width.is_some() && info.height.is_some() => info,
                Ok(_) => {
                    if fresh {
                        warnings.push(RenderWarning {
                            node: Some(node.id.clone()),
                            code: "scene_video_probe".to_string(),
                            message: format!(
                                "video asset `{asset}` could not be probed: media has no video stream"
                            ),
                        });
                    }
                    continue;
                }
                Err(message) => {
                    if fresh {
                        warnings.push(RenderWarning {
                            node: Some(node.id.clone()),
                            code: "scene_video_probe".to_string(),
                            message: format!(
                                "video asset `{asset}` could not be probed: {message}"
                            ),
                        });
                    }
                    continue;
                }
            };
            let rate = info
                .frame_rate
                .and_then(|(numerator, denominator)| FrameRate::new(numerator, denominator).ok())
                .unwrap_or(frame_rate);

            let seconds = elapsed.as_seconds() * f64::from(*speed);
            if !seconds.is_finite() {
                warnings.push(RenderWarning {
                    node: Some(node.id.clone()),
                    code: "scene_video_source_time".to_string(),
                    message: format!("video asset `{asset}` source time is not finite"),
                });
                continue;
            }
            let offset = match ninocut_core::Time::new(
                (seconds * 1_000_000.0).round() as i64,
                1_000_000,
            ) {
                Ok(offset) => offset,
                Err(error) => {
                    warnings.push(RenderWarning {
                        node: Some(node.id.clone()),
                        code: "scene_video_source_time".to_string(),
                        message: format!("video asset `{asset}` source time: {error}"),
                    });
                    continue;
                }
            };
            let Some(source_time) = source_in.checked_add(offset) else {
                warnings.push(RenderWarning {
                    node: Some(node.id.clone()),
                    code: "scene_video_source_time".to_string(),
                    message: format!("video asset `{asset}` source time overflows"),
                });
                continue;
            };

            let start_frame = source_in.frame_at(rate).max(0) as u64;
            let mut index = source_time.frame_at(rate).max(0) as u64;
            let mut end_frame = source_out
                .map(|time| time.frame_at(rate))
                .filter(|end| *end > 0)
                .map(|end| end as u64);
            if end_frame.is_none() {
                end_frame = info.frame_count;
            }
            if let Some(end) = end_frame {
                if *looped && end > start_frame {
                    index = start_frame + (index.saturating_sub(start_frame) % (end - start_frame));
                } else if end > 0 {
                    index = index.min(end - 1);
                }
            }

            if let Some(previous) = assigned.insert(asset.clone(), index) {
                if previous != index
                    && !warnings
                        .iter()
                        .any(|warning| warning.code == "scene_video_asset_conflict")
                {
                    warnings.push(RenderWarning {
                        node: None,
                        code: "scene_video_asset_conflict".to_string(),
                        message: format!(
                            "video asset `{asset}` is used by scene nodes at different source frames; the asset map holds one frame per asset, so the last node wins"
                        ),
                    });
                }
            }

            let decoded = self.frame_at(asset, &path, index);
            match decoded {
                Ok(frame) => {
                    assets.insert_video_frame(asset.clone(), frame);
                }
                Err(error) => warnings.push(RenderWarning {
                    node: Some(node.id.clone()),
                    code: "scene_video_decode".to_string(),
                    message: format!(
                        "video asset `{asset}` frame {index} at {rate:?} could not be decoded: {error}"
                    ),
                }),
            }
        }

        Ok(Some(assets))
    }
}

fn session_required(session_id: Option<&str>) -> Result<&str, ErrorInfo> {
    session_id.map(str::trim).filter(|id| !id.is_empty()).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            "the active session cannot be identified: this command requires an active session ID; pass --session-id <ID> returned by `ninocut session start --folder DIR` or `ninocut session list`",
        )
    })
}

fn resolve_project_path(
    project: Option<PathBuf>,
    session_id: Option<&str>,
) -> Result<PathBuf, ErrorInfo> {
    let id = session_required(session_id)?;
    let record = session::load(id)?;
    let project = match project {
        Some(project) => project,
        None => record.project.ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "session `{id}` has no open project; run `ninocut project open <path> --session-id {id}` or pass --project"
                ),
            )
        })?,
    };
    resolve_project_file(session::ensure_within(&record.folder, &project)?, &record.folder)
}

fn resolve_project_file(path: PathBuf, folder: &Path) -> Result<PathBuf, ErrorInfo> {
    let file = if path.is_dir() {
        path.join("project.json")
    } else {
        path
    };
    let file = session::ensure_within(folder, &file)?;
    if !file.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("project file does not exist: {}", file.display()),
        ));
    }
    Ok(file)
}

fn load_input(path: &Path) -> Result<LoadedInput, ErrorInfo> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| ErrorInfo::io("read project or scene", error))?;
    load_input_json(path, &raw)
}

fn load_input_json(path: &Path, raw: &str) -> Result<LoadedInput, ErrorInfo> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid JSON document: {error}"),
        )
    })?;
    let schema = value
        .get("schema")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if schema == PROJECT_SCHEMA {
        let project = Project::from_json(raw).map_err(engine_error)?;
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let (assets, _asset_warnings) = project.load_assets(directory);
        let asset_paths = project
            .assets
            .iter()
            .map(|(asset, relative)| (asset.clone(), directory.join(relative)))
            .collect();
        Ok(LoadedInput {
            scene: project.scene,
            assets,
            html_states: project.html_states,
            fps: Some(project.fps),
            timeline: project.timeline,
            asset_paths,
        })
    } else {
        let scene = Scene::from_json(raw).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid scene document: {error}"),
            )
        })?;
        Ok(LoadedInput {
            scene,
            assets: AssetMap::new(),
            html_states: HtmlStates::new(),
            fps: None,
            timeline: None,
            asset_paths: BTreeMap::new(),
        })
    }
}

fn resolve_frame_rate(
    value: Option<&str>,
    project_fps: Option<FrameRate>,
) -> Result<FrameRate, ErrorInfo> {
    match value {
        Some(value) => parse_frame_rate(value),
        None => project_fps.map_or_else(
            || {
                FrameRate::new(30, 1).map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("default fps: {error}"))
                })
            },
            Ok,
        ),
    }
}

fn active_session(session_id: Option<&str>) -> Result<session::SessionRecord, ErrorInfo> {
    let id = session_required(session_id)?;
    session::load(id)
}

fn attach_session(payload: &mut serde_json::Value, session_id: Option<&str>) {
    if let Some(id) = session_id {
        payload["session"] = serde_json::Value::String(id.to_string());
    }
}

fn ai_error(error: ninocut_audio_ai::AiError) -> ErrorInfo {
    let code = match error.code() {
        "invalid_config" => ErrorCode::InvalidArgument,
        "not_found" => ErrorCode::NotFound,
        "http" | "io" => ErrorCode::Io,
        "unsupported" => ErrorCode::NotImplemented,
        _ => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, error.to_string())
}

fn ai_config_path(config: Option<PathBuf>) -> PathBuf {
    config.unwrap_or_else(ninocut_audio_ai::default_config_path)
}

fn session_output_path(
    output_path: PathBuf,
    session_id: Option<&str>,
) -> Result<PathBuf, ErrorInfo> {
    let record = active_session(session_id)?;
    session::ensure_within(&record.folder, &output_path)
}

fn write_output_atomically(path: &Path, bytes: &[u8], kind: &str) -> Result<(), ErrorInfo> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Io,
                format!("create {kind} output directory: {error}"),
            )
        })?;
    }
    crate::session::write_atomic_exact(path, bytes).map_err(|error| {
        ErrorInfo::new(ErrorCode::Io, format!("write {kind} output: {error}"))
    })
}

fn ai_models_dir(dir: Option<PathBuf>) -> PathBuf {
    dir.or_else(|| std::env::var_os("NINOCUT_MODELS_DIR").map(PathBuf::from))
        .unwrap_or_else(|| default_install_root().join("models"))
}

fn dispatch_ai_models(
    command: cli::AiModelsCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        cli::AiModelsCommand::List { dir } => {
            let root = ai_models_dir(dir);
            let models = ninocut_audio_ai::list_models(&root).map_err(ai_error)?;
            let count = models.len();
            let payload = serde_json::json!({
                "root": root.display().to_string(),
                "models": models,
                "count": count,
            });
            if output.is_json() {
                output.success("ai.models.list", &payload)
            } else if models.is_empty() {
                println!("no models installed in {}", root.display());
                Ok(())
            } else {
                for model in &models {
                    println!(
                        "{:<24} {:?} runtime={} {} file(s) -> {}",
                        model.name,
                        model.kind,
                        model.runtime.as_deref().unwrap_or("-"),
                        model.files,
                        model.dir
                    );
                }
                Ok(())
            }
        }
        cli::AiModelsCommand::Presets => {
            let presets = ninocut_audio_ai::curated_presets();
            let count = presets.len();
            let payload = serde_json::json!({
                "presets": presets,
                "count": count,
            });
            if output.is_json() {
                output.success("ai.models.presets", &payload)
            } else {
                for preset in &presets {
                    println!(
                        "{:<24} {:?} {} ({})",
                        preset.id, preset.kind, preset.repo, preset.runtime
                    );
                }
                Ok(())
            }
        }
        cli::AiModelsCommand::InstallPreset {
            preset,
            dir,
            endpoint,
        } => {
            let preset = ninocut_audio_ai::find_preset(&preset).map_err(ai_error)?;
            let manifest = ninocut_audio_ai::resolve_preset_manifest(&preset, endpoint.as_deref())
                .map_err(ai_error)?;
            let root = ai_models_dir(dir);
            let installed =
                ninocut_audio_ai::install_model(&root, &manifest).map_err(ai_error)?;
            let payload = serde_json::json!({
                "preset": preset.id,
                "repo": preset.repo,
                "runtime": preset.runtime,
                "root": root.display().to_string(),
                "model": installed,
            });
            if output.is_json() {
                output.success("ai.models.install-preset", &payload)
            } else {
                println!(
                    "installed preset {} ({}) at {}",
                    payload["preset"],
                    installed.name,
                    root.join(&installed.name).display()
                );
                Ok(())
            }
        }
        cli::AiModelsCommand::Install { manifest, dir } => {
            let root = ai_models_dir(dir);
            let raw = std::fs::read_to_string(&manifest)
                .map_err(|error| ErrorInfo::io("read model manifest", error))?;
            let manifest: ninocut_audio_ai::ModelManifest =
                serde_json::from_str(&raw).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid model manifest: {error}"),
                    )
                })?;
            let installed =
                ninocut_audio_ai::install_model(&root, &manifest).map_err(ai_error)?;
            let payload = serde_json::json!({
                "root": root.display().to_string(),
                "model": installed,
            });
            if output.is_json() {
                output.success("ai.models.install", &payload)
            } else {
                println!(
                    "installed model {} at {}",
                    installed.name,
                    root.join(&installed.name).display()
                );
                Ok(())
            }
        }
        cli::AiModelsCommand::Resolve {
            repo,
            kind,
            file,
            output: output_path,
            endpoint,
        } => {
            let session_id = session_required(session_id)?;
            let kind = match kind.to_ascii_lowercase().as_str() {
                "tts" => ninocut_audio_ai::ProviderKind::Tts,
                "stt" => ninocut_audio_ai::ProviderKind::Stt,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("--kind must be tts or stt, got '{other}'"),
                    ));
                }
            };
            let manifest = ninocut_audio_ai::resolve_huggingface_manifest(
                &repo,
                &file,
                kind,
                endpoint.as_deref(),
            )
            .map_err(ai_error)?;
            let destination = session_output_path(output_path, Some(session_id))?;
            let bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize model manifest: {error}"))
            })?;
            write_output_atomically(&destination, &bytes, "json")?;
            let mut payload = serde_json::json!({
                "repo": repo,
                "name": manifest.name,
                "kind": kind,
                "files": manifest.files.len(),
                "output": destination.display().to_string(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("ai.models.resolve", &payload)
            } else {
                println!(
                    "resolved {} file(s) into {}",
                    manifest.files.len(),
                    destination.display()
                );
                Ok(())
            }
        }
    }
}

fn dispatch_ai(
    command: AiCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AiCommand::Providers { config } => {
            let path = ai_config_path(config);
            let config = ninocut_audio_ai::load_config(&path).map_err(ai_error)?;
            let providers: Vec<ninocut_audio_ai::ProviderSummary> = config
                .providers
                .iter()
                .map(ninocut_audio_ai::Provider::summary)
                .collect();
            let count = providers.len();
            let payload = serde_json::json!({
                "config": path.display().to_string(),
                "providers": providers,
                "count": count,
            });
            if output.is_json() {
                output.success("ai.providers", &payload)
            } else if providers.is_empty() {
                println!("no AI providers configured in {}", path.display());
                Ok(())
            } else {
                for provider in &providers {
                    println!(
                        "{:<24} {:?} {} -> {}",
                        provider.id, provider.kind, provider.model, provider.endpoint
                    );
                }
                Ok(())
            }
        }
        AiCommand::Models { command } => dispatch_ai_models(command, session_id, output),
        AiCommand::Tts {
            provider,
            text,
            output: output_path,
            language,
            voice,
            config,
        } => {
            let session_id = session_required(session_id)?;
            let path = ai_config_path(config);
            let config = ninocut_audio_ai::load_config(&path).map_err(ai_error)?;
            let provider = config
                .provider(&provider, ninocut_audio_ai::ProviderKind::Tts)
                .map_err(ai_error)?;
            let request = ninocut_audio_ai::TtsRequest {
                text: &text,
                language: language.as_deref(),
                voice: voice.as_deref(),
            };
            let audio = ninocut_audio_ai::synthesize(provider, &request).map_err(ai_error)?;
            let destination = session_output_path(output_path, Some(session_id))?;
            write_output_atomically(&destination, &audio, "wav")?;
            let mut payload = serde_json::json!({
                "provider": provider.id,
                "model": provider.model,
                "output": destination.display().to_string(),
                "bytes": audio.len(),
                "content_type": if audio.starts_with(b"RIFF") { "audio/wav" } else { "audio/*" },
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("ai.tts", &payload)
            } else {
                println!(
                    "wrote {} bytes of audio to {}",
                    audio.len(),
                    destination.display()
                );
                Ok(())
            }
        }
        AiCommand::Stt {
            provider,
            audio,
            output: output_path,
            config,
        } => {
            let session_id = session_required(session_id)?;
            let record = active_session(Some(session_id))?;
            let audio = session::ensure_within(&record.folder, &audio)?;
            let path = ai_config_path(config);
            let config = ninocut_audio_ai::load_config(&path).map_err(ai_error)?;
            let provider = config
                .provider(&provider, ninocut_audio_ai::ProviderKind::Stt)
                .map_err(ai_error)?;
            let metadata = std::fs::metadata(&audio)
                .map_err(|error| ErrorInfo::io("inspect STT audio", error))?;
            if metadata.len() > 256 * 1024 * 1024 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "STT audio exceeds 256 MiB",
                ));
            }
            let audio_bytes = std::fs::read(&audio)
                .map_err(|error| ErrorInfo::io("read STT audio", error))?;
            let text = ninocut_audio_ai::transcribe(provider, &audio_bytes).map_err(ai_error)?;
            let destination = session_output_path(output_path, Some(session_id))?;
            write_output_atomically(&destination, text.as_bytes(), "txt")?;
            let mut payload = serde_json::json!({
                "provider": provider.id,
                "model": provider.model,
                "output": destination.display().to_string(),
                "characters": text.chars().count(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("ai.stt", &payload)
            } else {
                println!("transcribed {} characters to {}", text.chars().count(), destination.display());
                Ok(())
            }
        }
    }
}

fn codec_error(error: ninocut_codec::CodecError) -> ErrorInfo {
    let code = match error.code() {
        "io" => ErrorCode::Io,
        "unsupported" => ErrorCode::NotImplemented,
        _ => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, error.to_string())
}

const MAX_CODEC_INPUT_BYTES: u64 = 256 * 1024 * 1024;

fn path_extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn read_codec_input(path: &Path, label: &str) -> Result<Vec<u8>, ErrorInfo> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("{label} does not exist: {}", path.display()),
            )
        } else {
            ErrorInfo::io(&format!("read {label} metadata"), error)
        }
    })?;
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} is not a regular file: {}", path.display()),
        ));
    }
    if metadata.len() > MAX_CODEC_INPUT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} {} exceeds the 256 MiB codec input limit",
                path.display()
            ),
        ));
    }
    std::fs::read(path).map_err(|error| ErrorInfo::io(&format!("read {label}"), error))
}

fn audio_sample_frames(audio: &ninocut_codec::AudioBuffer) -> u64 {
    let channels = usize::from(audio.channels()).max(1);
    (audio.samples().len() / channels) as u64
}

fn codec_hardware_payload() -> serde_json::Value {
    let probe = ninocut_codec::probe_hardware();
    let backends: Vec<serde_json::Value> = probe
        .backends
        .iter()
        .map(|backend| {
            serde_json::json!({
                "id": backend.id,
                "name": backend.name,
                "platform": backend.platform,
                "codecs": backend.codecs.iter().map(|codec| codec.as_str()).collect::<Vec<_>>(),
                "available": backend.available,
                "probe_detail": backend.probe_detail,
            })
        })
        .collect();
    serde_json::json!({
        "available": probe.available,
        "supported": probe.supported,
        "reason": probe.reason,
        "backends": backends,
        "extension_point": "Implement ninocut_codec::hardware::HardwareBackend and register it in the compile-time backend registry in crates/ninocut-codec/src/hardware.rs; hardware probes are deterministic and side-effect-free, and software codecs provide the fallback.",
        "software_codecs": probe.software_codecs,
    })
}

fn codec_capabilities_payload() -> serde_json::Value {
    let hardware = codec_hardware_payload();
    serde_json::json!({
        "formats": [
            {
                "name": "png",
                "container_format": "png",
                "kind": "image",
                "extensions": ["png"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust PNG stills and numbered frame sequences (frame-000000.png) via the png crate. RGBA8 encode_png/decode_png normalize every PNG (1/2/4/8/16-bit grayscale/RGB/GA/RGBA/indexed with tRNS expansion, Adam7 deinterlace) to RGBA8; 16-bit samples take the high byte. Bounded 16-bit APIs: Png16Frame/decode_png16/encode_png16 preserve straight-alpha 16-bit sRGB-encoded RGBA samples exactly (16-bit grayscale/GA/RGB/RGBA inputs, interlaced or not; 1/2/4/8-bit and indexed inputs return typed unsupported); decode_png_hdr/encode_png_hdr convert between 16-bit PNG and linear HdrFrame with the standard sRGB EOTF/OETF, clamping linear RGB to [0,1] (NaN/negative -> 0, >=1/+inf -> max; highlights clip, no tone mapping) and clamping alpha linearly without premultiplication; embedded iCCP/sRGB/gAMA/cHRM profiles are parsed/validated but not applied. Png16Frame/encode_png16 always write deterministic 16-bit RGBA (color type 6); codec probe reports image_bits_per_channel and image_color_type; codec convert .png supports --bit-depth 8|16 (16 preserves 16-bit PNG inputs exactly, upsamples 8-bit sRGB inputs by v*257, and clamps+OETF-converts EXR/HDR linear inputs; default 8); codec frames and engine PNG assets normalize 16-bit PNG assets to RGBA8. Malformed/truncated PNG returns typed decode; unsupported bit depths/color layouts and resource limits return typed unsupported. Not a render output extension; APNG 16-bit animation is not supported (APNG remains RGBA8).",
                "limits": {"pixel_format": "RGBA8; RGBA16 sRGB-encoded via 16-bit APIs", "bit_depths": "1/2/4/8/16 normalize to RGBA8; 16-bit APIs decode only 16-bit grayscale/GA/RGB/RGBA; encode 8 or 16", "max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_intermediate_bytes": 67108864, "max_rgba16_pixels": 33554432, "max_hdr_working_pixels": 16777216}
            },
            {
                "name": "apng",
                "container_format": "png",
                "kind": "image",
                "extensions": ["apng", "png"],
                "encode": true,
                "decode": true,
                "notes": "Animated PNG via codec apng; APNG frame decode is exposed by the codec library.",
                "limits": {"delay": "16-bit numerator/denominator"}
            },
            {
                "name": "gif",
                "container_format": "gif",
                "kind": "image",
                "extensions": ["gif"],
                "encode": true,
                "decode": true,
                "notes": "Animated GIF encode with deterministic local-palette quantization, 1-bit alpha threshold at 128, rational frame delays, and infinite loop unless --once; decode composites all frames to RGBA8 with timing and loop metadata; multi-frame GIF engine assets animate at the render playhead/source time.",
                "limits": {"max_frames": 4096, "max_pixels_per_frame": 16777216, "max_bytes": 268435456, "max_side": 65535}
            },
            {
                "name": "webp",
                "container_format": "webp",
                "kind": "image",
                "extensions": ["webp"],
                "encode": true,
                "decode": true,
                "notes": "Lossless still (VP8L), deterministic lossy still (quality 1..=100, lossless alpha), and lossless/lossy animated WebP encode; decode returns all animated frames with millisecond delays and loop count; multi-frame WebP engine assets animate at the render playhead/source time.",
                "limits": {"max_side": 16384, "max_pixels": 16777216, "max_bytes": 268435456, "max_frames": 4096, "max_frame_delay_ms": 16777215}
            },
            {
                "name": "jpeg",
                "container_format": "jpeg",
                "kind": "image",
                "extensions": ["jpg", "jpeg"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust baseline JPEG still encode (quality 1..=100, CLI default 85, alpha dropped) and decode of L8/RGB24/CMYK/YCCK (Adobe APP14)/L12/L16 lossless grayscale normalized to opaque RGBA8; malformed input is typed decode, limits are typed unsupported.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "bmp",
                "container_format": "bmp",
                "kind": "image",
                "extensions": ["bmp"],
                "encode": true,
                "decode": true,
                "notes": "Uncompressed BMP decode: 8-bit palette (BITMAPCOREHEADER RGB palette or BITMAPINFOHEADER BGRA palette entries, always opaque), 16-bit 555/565, 24-bit BGR, and 32-bit BGRA/BGRX with bottom-up or top-down rows and 4-byte row padding; BI_BITFIELDS/V4/V5 masks are honored including an optional alpha mask (zero/absent alpha mask means opaque; BI_RGB 32-bit ignores the fourth byte). Encode writes a deterministic uncompressed 32-bit BGRA BITMAPV4HEADER BI_BITFIELDS BMP preserving RGBA alpha exactly. Supported by codec probe/convert/frames, engine still-image assets, and effect image inputs; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "dds",
                "container_format": "dds",
                "kind": "image",
                "extensions": ["dds"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust DDS decode: strict 4-byte 'DDS ' magic, 124-byte header (dwSize 124, required CAPS/HEIGHT/WIDTH/PIXELFORMAT flags, pitch/linear size consistency, reserved fields zero), 32-byte pixel format, caps validation, strict block bounds/grids, and top-level mip only (first mip level; trailing mip levels ignored). Legacy uncompressed DDPF_RGB 8/16/24/32-bit with contiguous non-overlapping masks (A8R8G8B8, X8R8G8B8, A8B8G8R8, X8B8G8R8, R8G8B8, B8G8R8, R5G6B5, A1R5G5B5, X1R5G5B5, A4R4G4B4, X4R4G4B4, generic contiguous masks), 8-bit L8 (opaque gray), 8-bit A8 ([0,0,0,a]; A mask 0xFF or all-zero masks where the low byte is alpha); FourCC DXT1/BC1 (4 bpp including 1-bit transparent mode), DXT3/BC2 (explicit 4-bit alpha), DXT5/BC3 (interpolated alpha), ATI1/BC4U (BC4 UNORM 4 bpp, one 8-byte block to [r,0,0,255]), ATI2/BC5U (BC5 UNORM R/G, B=0, A=255); DX10 header with R8G8B8A8_UNORM/SRGB, B8G8R8A8_UNORM/SRGB, B8G8R8X8_UNORM/SRGB, BC1/BC2/BC3_UNORM/SRGB, BC4_UNORM (80), BC5_UNORM (83), BC6H_UF16 (95), BC6H_SF16 (96), BC7_UNORM (98), BC7_UNORM_SRGB (99), resourceDimension TEXTURE2D, arraySize 1, and OPAQUE alpha mode (forces output alpha 255 for uncompressed and BC1/BC2/BC3/BC7 block formats; BC4/BC5/BC6H are already opaque). DX10 BC7 decodes all eight BPTC modes (reserved all-zero mode decodes transparent black) to straight-alpha RGBA8. DX10 BC6H decodes all fourteen endpoint modes (two-subset partitions and one-subset modes, UF16/SF16 delta reconstruction and inverse transforms) and converts half-float RGB to opaque RGBA8 through bounded linear-to-sRGB conversion (values <= 0/NaN clip to 0, values >= 1/infinity clip to 255; reserved modes decode opaque black). Cubemaps, volume textures, texture arrays, DX10 1D/3D resources, premultiplied-alpha DX10 textures, signed BC4S/BC4_SNORM/BC5_SNORM, unsupported FourCC/DXGI formats (YUV/luminance-alpha), and premultiplied alpha return typed unsupported errors; odd block dimensions crop partial blocks; malformed/truncated or short block payloads return typed decode errors. Encode writes deterministic uncompressed A8R8G8B8 (R 0x00FF0000, G 0x0000FF00, B 0x000000FF, A 0xFF000000) with 32-bit BGRA pixels, DDSD_PITCH=width*4, mip count 1, and DDSCAPS_TEXTURE, preserving straight alpha exactly (no block-compressed encode). Probe reports video_bits_per_pixel, video_pixel_format, and image_compression labels (raw, bc1, bc2, bc3, bc4, bc5, bc6h, or bc7). Bounded to 256 MiB input/output, 16,384 side, and 64 Mi pixels. Supported by codec probe/convert/frames, engine still-image assets (dds), and effect image inputs; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "ktx2",
                "container_format": "ktx2",
                "kind": "image",
                "extensions": ["ktx2"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust KTX2 (Khronos Texture 2.0) decode: strict 12-byte 'KTX 20' identifier (0xAB 0x4B 0x54 0x58 0x20 0x32 0x30 0xBB 0x0D 0x0A 0x1A 0x0A), 80-byte header, level index (24 bytes per level, overflow/bounds/alignment lcm(texel size,4)/non-overlap checks, levelCount >= 1 for block formats), bounded DFD parsing, KVD entry validation, and top-level mip output only (level 0 decoded; trailing mip entries validated for expected per-level dimensions, exact uncompressed or block-compressed block-multiple sizes, alignment, bounds, and non-overlap, then ignored). Supports only supercompressionScheme 0 2D single-face non-array non-3D textures (pixelDepth 0, layerCount 0, faceCount 1) with typeSize 1. Uncompressed vkFormat: R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB (37/43), B8G8R8A8_UNORM/SRGB (44/50) with RGBSDA DFD, 1x1x1x1 texel blocks, and 8-bit samples. Block-compressed vkFormat: BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134), BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141), BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146), ETC2_R8G8B8_UNORM/SRGB (147/148), and ETC2_R8G8B8A8_UNORM/SRGB (151/152) with BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 DFD color models, 4x4x1 texel blocks, 8/16-byte block planes, 64-bit samples for BC1A/BC3/BC4/BC5 and ETC2 (one COLOR channel-2 sample for ETC2_R8G8B8, or a LINEAR-qualified ALPHA channel-15 sample at bit offset 0 followed by a COLOR channel-2 sample at bit offset 64 for ETC2_R8G8B8A8, range 0..=UINT32_MAX) and one 128-bit channel-0 sample for BC6H/BC7, per-level compressed size ceil(level_width/4)*ceil(level_height/4)*block_bytes with level dimensions max(1, base >> level), and partial-block cropping for non-multiple-of-4 dimensions. DFD alpha must be straight; SRGB formats require SRGB transfer and LINEAR-qualified alpha samples where the DFD carries an alpha sample (the single BC6H/BC7 block sample is channel 0 with no qualifier), UNORM formats accept LINEAR/UNSPECIFIED transfer; BC1_RGB special value is opaque black, BC1_RGBA is 1-bit transparent, BC3 interpolates alpha, BC4 outputs R only ([r,0,0,255]), BC5 outputs R/G ([r,g,0,255]), BC7 decodes all eight modes to straight-alpha RGBA8 (reserved all-zero mode transparent black), and BC6H decodes all fourteen endpoint modes to opaque RGBA8 via bounded half-float linear-to-sRGB conversion (values <= 0/NaN clip to 0, values >= 1/infinity clip to 255; reserved modes opaque black); ETC2_R8G8B8 decodes ETC1 individual/differential plus ETC2 T/H/planar blocks to opaque RGBA8 and ETC2_R8G8B8A8 decodes an EAC alpha block followed by the same ETC2 color block to straight-alpha RGBA8; SRGB bytes (including BC7_UNORM_SRGB and ETC2 ETC2_R8G8B8_SRGB/ETC2_R8G8B8A8_SRGB) are returned as-is in RGBA8. BasisLZ/Zstandard/ZLIB/vendor supercompression, VK_FORMAT_UNDEFINED, unsupported vkFormat values (including BC4_SNORM/BC5_SNORM 140/142, BC2, ETC2_R8G8B8A1 punchthrough 149/150, EAC_R11 153/154, EAC_R11G11 155/156, ASTC), premultiplied-alpha DFD flags, 1D/3D/array/cubemap textures, and resource limit violations return typed unsupported errors; malformed/truncated/DFD/level-index errors return typed decode errors. Encode writes deterministic minimal uncompressed VK_FORMAT_R8G8B8A8_UNORM (37) KTX2 with typeSize 1, levelCount 1, no KVD/SGD, 92-byte basic DFD (RGBSDA, BT709 primaries, LINEAR transfer, straight alpha, 4 samples), and level 0 only, preserving straight alpha exactly (no block-compressed encode). Probe reports width/height, video_codec ktx2, image_vk_format, image_type_size, image_mip_levels (max(1, levelCount)), video_bits_per_pixel, video_pixel_format (for example R8G8B8A8_UNORM, BC6H_UFLOAT, BC7_SRGB, or ETC2_R8G8B8_UNORM), and image_compression (raw, bc1, bc3, bc4, bc5, bc6h, bc7, etc2, or etc2a). Bounded to 256 MiB input/output, 16,384 side, and 64 Mi pixels. Supported by codec probe/convert/frames, engine still-image assets (ktx2), and effect image inputs; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "tga",
                "container_format": "tga",
                "kind": "image",
                "extensions": ["tga"],
                "encode": true,
                "decode": true,
                "notes": "TGA decode: uncompressed and RLE true-color (24-bit BGR, 32-bit BGRA), 8-bit grayscale, and 8-bit color-mapped (24/32-bit palette entries, color map origin honored) with all four left/right top/bottom origins normalized to top-left RGBA8; 24-bit true-color and 8-bit grayscale are opaque, 32-bit true-color uses the alpha byte when the descriptor alpha bit count is non-zero and is opaque otherwise, 32-bit palette entries preserve alpha. Encode writes a deterministic uncompressed top-left TGA: non-opaque frames become 32-bit BGRA with 8 alpha bits preserving alpha exactly, opaque frames become 24-bit BGR; library encode_tga_rle writes deterministic RLE true-color with the same alpha/depth rule. Supported by codec probe/convert/frames, engine still-image assets, and effect image inputs; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "ico",
                "container_format": "ico",
                "kind": "image",
                "extensions": ["ico"],
                "encode": true,
                "decode": true,
                "notes": "ICO (type 1) decode: multi-entry files whose entries contain embedded PNG streams or uncompressed BITMAPINFOHEADER DIBs (1/4/8-bit palette, 24-bit BGR, 32-bit BGRA with optional AND mask); every directory entry is structurally validated, then one entry is selected deterministically by largest pixel area, highest actual bit depth (PNG counts as 32-bit RGBA8, DIB uses biBitCount), then lowest directory index. 32-bit DIBs with any non-zero alpha byte use the alpha channel; all-zero alpha falls back to the AND mask when present, otherwise opaque; non-32-bit DIBs combine palette/BGR color with AND-mask transparency. Encode writes a deterministic single-entry PNG-compressed 32-bit RGBA8 ICO for frames with both sides 1..=256, preserving alpha exactly. Unsupported DIB depths/compression/header sizes and unknown container types return typed unsupported errors; CUR (type 2) shares this parser and has its own cur capability entry. Supported by codec probe/convert/frames, engine still-image assets, and effect image inputs; not a render output extension or animated format.",
                "limits": {"max_side": 256, "max_entries": 256, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "cur",
                "container_format": "cur",
                "kind": "image",
                "extensions": ["cur"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust CUR (Windows cursor, ICONDIR type 2) decode/encode sharing the ICO parser: multi-entry embedded PNG or uncompressed BITMAPINFOHEADER DIB payloads (1/4/8/24/32-bit, optional AND mask), directory entry hotspot x/y validated inside each entry image and ignored for entry selection/rendering (not exposed in probe), deterministic selection largest pixel area then highest depth (PNG=32) then lowest index; encode writes a deterministic single-entry PNG-compressed RGBA8 cursor for sides 1..=256 with hotspot x,y validated inside the image (CLI --hotspot x,y, default 0,0). Malformed/truncated input and out-of-range hotspots return typed decode/invalid_argument errors; unknown container types, unsupported DIBs, and limits return typed unsupported. Probe reports container/format/video_codec cur. Supported by codec probe/convert/frames, engine still-image assets (.cur, kind image_cur), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 256, "max_entries": 256, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "xbm",
                "container_format": "xbm",
                "kind": "image",
                "extensions": ["xbm"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust XBM (X BitMap) strict 7-bit ASCII C text decode/encode: #define <name>_width W / <name>_height H decimal defines, optional bounds-validated <name>_x_hot/<name>_y_hot (ignored for rendering), static [unsigned] char <name>_bits[] initializer with hex/octal/decimal 0..=255 byte literals, C comments/whitespace, exact ceil(width/8)*height byte count. Rows are MSB-first padded to whole bytes (padding bits ignored); bit 1 decodes to opaque black [0,0,0,255], bit 0 to transparent [0,0,0,0] (straight RGBA8). Deterministic encode writes a ninocut unsigned-char XBM with bit 1 for alpha >= 128 and bit 0 for alpha < 128 (RGB discarded). Malformed/truncated/non-ASCII/trailing input returns typed decode; limits return typed unsupported. Probe reports container/format/video_codec xbm, image_bits_per_channel 1, image_color_type blackandwhite_alpha, image_channels 1. Bounded to 256 MiB input/output, 16,384 side, 64 Mi pixels. Supported by codec probe/convert/frames, engine still-image assets (.xbm, kind image_xbm), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "xpm",
                "container_format": "xpm",
                "kind": "image",
                "extensions": ["xpm"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust XPM3 (X PixMap) strict 7-bit ASCII C string-array decode/encode: optional comments, static [const] char *name[] = { ... }; array, printable-ASCII string escapes (escapes/octal/hex), W H N C header with 1..=65,536 colors and 1..=4 character pixel symbols, exactly N color lines (keys c/m/s/g/g4; rendered color priority c, m, g, g4; s ignored) with #RGB (nibble*17), #RRGGBB opaque, #RRGGBBAA straight alpha, and None/background transparent black, exactly H rows of W*C symbol bytes; XPMEXT, other named colors, and other hex lengths return typed unsupported. Deterministic encode writes a ninocut XPM3 with unique colors in first-appearance order, minimal symbol width over a 92-character printable ASCII alphabet, #rrggbb for opaque and #rrggbbaa for non-opaque colors (lossless RGBA8 roundtrip). Malformed/truncated/trailing/undefined-symbol input returns typed decode; limits/palette cap return typed unsupported. Probe reports container/format/video_codec xpm, image_bits_per_channel 8, image_color_type rgba, image_channels 4. Bounded to 256 MiB input/output, 16,384 side, 64 Mi pixels, 65,536 colors. Supported by codec probe/convert/frames, engine still-image assets (.xpm, kind image_xpm), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_colors": 65536, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "pcx",
                "container_format": "pcx",
                "kind": "image",
                "extensions": ["pcx"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust ZSoft PCX still-image decode/encode: strict 128-byte header (manufacturer 0x0A, versions 0/2/3/4/5, encoding 0 raw or 1 byte-run RLE, bits_per_pixel 1/2/4/8, planes 1..=4, inclusive xmin/ymin/xmax/ymax bounds with nonzero origins, bytes_per_line >= ceil(width*bpp/8), hres/vres/palette_info/screen/reserved fields ignored) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working scanline data. Decode to straight-alpha RGBA8: 1/2/4-bit 1..=4-plane 16-color indexed (bpp*planes <= 4, 16-entry header RGB palette, plane 0 = least significant index bits, MSB-first packed rows with ignored padding), 8-bit 1-plane 256-color indexed (exact trailing 0x0C marker + 768-byte VGA palette), 8-bit 3-plane RGB (opaque alpha 255), and 8-bit 4-plane straight RGBA. RLE control bytes 0xC0|count encode 1..=63 repeats (0xC0 zero count malformed), other bytes are literals, and runs are strict per plane row with no overrun/cross-plane runs; raw encoding 0 reads exact row bytes. Missing/invalid/truncated VGA palettes, truncated scanlines, run overruns, and trailing bytes return typed decode; bpp>8, planes>4, unsupported layouts (8-bit 2 planes or low-bitplane >4 index bits), and limits return typed unsupported. Deterministic encode writes PCX v5 24-bit RGB RLE (3 planes, 8 bpp, even-rounded bytes_per_line with zero padding, escaped bytes >=0xC0 and runs of 2..=63, alpha dropped opaque). Probe reports container/format/video_codec pcx, width/height, frame_count 1, image_bits_per_channel 1/2/4/8, image_channels 1 indexed/3 rgb/4 rgba, image_color_type indexed/rgb/rgba, and image_compression raw/rle. Supported by codec probe/convert/frames, engine still-image assets (.pcx, kind image_pcx), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "pict",
                "container_format": "pict",
                "kind": "image",
                "extensions": ["pict", "pct"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Apple QuickDraw PICT v1/v2 still-image decode/encode: accepts 512-byte-padded, 4-byte PICT-prefixed, and trimmed streams with big-endian picture frame and version stanza (v2 0011 02FF 0C00 HeaderOp 0xFFFE/0xFFFF 24-byte payload; v1 11 01 plus padded form), word-aligned v2 / byte-aligned v1 opcodes (NOP, Clip, Version, HeaderOp, Short/LongComment, EndOfPicture, BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn) with strict trailing-byte/truncation validation. BitMap 1-bit (0 white, 1 black), indexed PixMap 1/2/4/8-bit with value- or position-keyed ColorTable (RGB16 high byte, missing entries black), and DirectBits 16/24/32-bit (packTypes 0/1/2/3/4: raw RGB555, raw XRGB/ARGB, raw 24-bit RGB, PackBits16 RGB555, planar PackBits RGB/ARGB straight alpha) rasterized onto a white opaque RGBA8 canvas with picFrame clipping, region masks (QuickDraw inversion decode), Clip/embedded region masking, srcRect cropping, and dstRect placement. PackBits rows use 1-byte prefix when rowBytes <= 250 else 2-byte, control unit bytes or 16-bit pixels for packType 3, and reject malformed/overrun/trailing packets. Reserved rowBytes bit 0x4000, rowBytes too small, invalid regions/color tables/RLE, missing EndOfPicture, trailing bytes, and malformed headers return typed decode; unsupported opcodes (text/font, vector polygons, patterns, compressed pictures, JPEG/QuickTime), pixmap pixel layouts, and limits return typed unsupported. Deterministic encode writes a 512-byte-padded PICT v2 with 72 dpi extended HeaderOp and one DirectBitsRect 32-bit PixMap packType 4 planar PackBits RGB (alpha dropped opaque), rowBytes max(4*width,8) limited to 14 bits (width <= 4095), word padding and EndOfPicture, picture size patched when <= 65535. Bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working data. Probe reports container/format/video_codec pict, width/height, frame_count 1, image_bits_per_channel, image_channels, image_color_type (rgb/rgba/indexed/grayscale), and image_compression (raw/packbits). Supported by codec probe/convert/frames, engine still-image assets (.pict/.pct, kind image_pict), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "sunraster",
                "container_format": "sunraster",
                "kind": "image",
                "extensions": ["ras", "sun"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Sun Raster (.ras/.sun) still-image decode/encode: big-endian 32-byte header (magic 0x59a66a95, width, height, depth 1/8/24/32, image length, type, maptype, maplength) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working scanline data. Types: 0 RT_OLD and 1 RT_STANDARD raw BGR (32-bit leading pad ignored), 2 RT_BYTE_ENCODED strict byte-run RLE across the continuous padded row stream (0x80 0x00 = literal 0x80; 0x80 count value repeats value count+1 times for count 1..=255; runs may cross row boundaries; no overrun/trailing), 3 RT_FORMAT_RGB raw RGB order (24/32-bit); types 4 TIFF, 5 IFF, 0xFFFF experimental, other types return typed unsupported. Maptype 0 none (depth 1 MSB-first 0=black/1=white, depth 8 grayscale, depth 24/32 truecolor), 1 equal-RGB three-plane colormap (depth 1 exact 2 entries/maplength 6, depth 8 1..=256 entries, out-of-range index decode, truecolor colormap unsupported), 2 raw/unknown unsupported, other maptypes decode. Rows padded to 16-bit boundaries; padding ignored. Depth 32 has a leading unused pad byte and outputs opaque alpha 255 (no transparency). Raw types require exact byte count and header length 0 or exact; RLE requires nonzero exact length; truncated/malformed/trailing inputs return typed decode. Deterministic encode writes RT_STANDARD (type 1) 24-bit BGR raw, maptype 0, exact header length, zero odd-width row padding, alpha dropped opaque. Probe reports container/format/video_codec sunraster, width/height, frame_count 1, image_bits_per_channel 1/8, image_channels 1/3/4, image_color_type blackandwhite/grayscale/indexed/rgb/rgba, image_compression raw/rle, video_bits_per_pixel 1/8/24/32. Supported by codec probe/convert/frames, engine still-image assets (.ras/.sun, kind image_sunraster), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_colors": 256, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "sgi",
                "container_format": "sgi",
                "kind": "image",
                "extensions": ["sgi", "rgb", "bw", "rgba"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust SGI RGB (.sgi/.rgb/.bw/.rgba) still-image decode/encode: strict big-endian 512-byte header (magic 474, storage 0 verbatim or 1 RLE, bpc 1 only with bpc=2 16-bit typed unsupported, dimension 1/2/3 where dimension 1 requires ysize=1 and zsize=1 and dimension 2 requires zsize=1, positive xsize/ysize <=16,384, zsize 1..=4, colormap 0 normal only with IDs 1..=3 typed unsupported; pixmin/pixmax/dummy/imagename ignored safely) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/planar working data. Planar channel data is stored bottom-to-top (SGI lower-left origin, no row padding): zsize 1 grayscale opaque, zsize 2 on dimension 3 grayscale+straight alpha, zsize 3 opaque RGB, zsize 4 straight RGBA; output straight-alpha RGBA8. Verbatim data must be exact width*height*zsize bytes with no truncation/trailing. RLE uses ysize*zsize big-endian STARTTAB/LENGTHTAB tables with absolute file offsets after the 512-byte header; row ranges must have nonzero length, start after the tables, stay inside the file, and no bytes may trail the furthest row end; arbitrary/shared/non-monotonic rows are accepted per spec; strict per-row packets (0x00 terminator, 0x80|count literal 1..=127, count 1..=127 run value; 0x80 zero-count rejected) must decode exactly width bytes with no early terminator, overrun, truncation, or trailing bytes. Deterministic encode writes storage 0 bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top with zeroed dummy/imagename/colormap and pixmin 0/pixmax 255, dropping alpha opaque; encode targets .sgi/.rgb while .bw/.rgba are decode/asset extensions. Malformed/truncated/trailing/overflow/table/packet errors and invalid dimension/channel combinations are typed decode; bpc=2, zsize>4, colormap IDs 1..=3, and limits are typed unsupported. Probe reports container/format/video_codec sgi, width/height, frame_count 1, image_bits_per_channel 8, image_channels 1/2/3/4, image_color_type grayscale/grayscale_alpha/rgb/rgba, image_compression raw/rle, video_bits_per_pixel 8/16/24/32. Supported by codec probe/convert/frames, engine still-image assets (.sgi/.rgb/.bw/.rgba, kind image_sgi), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "xwd",
                "container_format": "xwd",
                "kind": "image",
                "extensions": ["xwd"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust X Window Dump (.xwd) version 7 still-image decode/encode: strict always-big-endian 100-byte XWDFileHeader (byte_order at offset 28 selects only pixel data word/bit order: 0 LSBFirst, 1 MSBFirst; any other value is a typed decode error), big-endian 12-byte XWDColor entries, header_size >= 100 within input (window name bytes ignored), header_size + ncolors*12 color table + exact image data length with no truncation/overrun/trailing. Bounds 16,384 side, 64 Mi pixels, 256 MiB input/output/working image data. Supports ZPixmap (2) 1/8/16/24/32-bit truecolor masks (contiguous nonzero non-overlapping masks within depth, scaled to 8 bits; optional TrueColor XWDColor table up to 65,536 entries validated flags 0x07/pad 0 and ignored), 1/8-bit indexed PseudoColor/StaticColor color tables (<= 256 entries, big-endian XWDColor, high byte of 16-bit RGB, unique in-range pixels, flags 0x07, pad 0, colormap_entries bounded), grayscale StaticGray/GrayScale (optional table <= 256 entries or 1/8/16-bit ramp), XYBitmap (0) 1-bit single plane, and XYPixmap (1) 1-bit MSB-first planes for depth 1..=32 interpreted as truecolor/indexed/grayscale (bits_per_pixel 1 or depth) using Xlib xoffset + bitmap_unit (8/16/32, <= bitmap_pad) + bitmap_bit_order + byte_order unit normalization; bytes_per_line >= XCreateImage rounded stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored), bitmap_unit/pad in 8/16/32, xoffset <= window_width, bits_per_rgb 1..=16, colormap_entries <= 65,536. DirectColor, unknown formats/visuals, unsupported bits_per_pixel, indexed/grayscale tables > 256 entries, TrueColor tables > 65,536 entries, grayscale color tables >8-bit pixels, and limits return typed unsupported; malformed/truncated/trailing/bad mask/palette/stride/unit/order/header return typed decode. Output straight-alpha RGBA8 opaque alpha 255 (XWD has no alpha). Deterministic encode writes big-endian XWD v7 header with byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 with standard masks 0x00FF0000/0x0000FF00/0x000000FF, bits_per_rgb 8, bitmap_unit/pad 32, bytes_per_line width*4, window name NinoCut, B/G/R/0 pixels, alpha dropped opaque. Probe reports container/format/video_codec xwd, width/height, frame_count 1, image_bits_per_channel (max mask width for truecolor, index bits for indexed, 1/8/16 for grayscale), image_channels 3 rgb/1 indexed or grayscale, image_color_type rgb/indexed/grayscale/blackandwhite, image_compression raw, video_bits_per_pixel. Supported by codec probe/convert/frames, engine still-image assets (.xwd, kind image_xwd), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_colors": 256, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "dpx",
                "container_format": "dpx",
                "kind": "image",
                "extensions": ["dpx"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust DPX (.dpx) still-image decode/encode: big-endian magic SDPX or little-endian XPDS selects header/data endianness; 768-byte file header and 640-byte image header at offset 768 parsed strictly with V1.0/V2.0 version check, generic header size >= 1408 and generic+industry+user sizes bounds-checked inside input, image data offset >= header end and inside input, encryption key 0/0xFFFFFFFF only (other keys typed unsupported); filename/timestamp/creator/project/copyright/reserved/ditto/file-size/transfer/colorimetric/data-sign/reference fields ignored without UTF-8 or float assumptions. Single element only (number_elements 1; 0 decode, >1 typed unsupported), orientation 0 only (1..=7 typed unsupported, >7 decode), bounds 16,384 side, 64 Mi pixels, 256 MiB input/output/image data. Descriptors: 6 Luma (grayscale opaque), 50 RGB (opaque), 51 RGBA straight alpha, 52 ABGR mapped to straight RGBA; others typed unsupported. Bit sizes 8/10/16: 8/16-bit require packing 0 packed contiguous rows (16-bit sample endianness follows header endianness); 10-bit supports packing 0 packed LSB-first across 32-bit words with per-row word alignment/ignored trailing bits, packing 1 filled Method A (3 samples per 32-bit word at bits 31..22,21..12,11..2; bits 1..0 ignored), packing 2 filled Method B (bits 29..20,19..10,9..0; bits 31..30 ignored); 10/16-bit samples scaled to 8 bits with round-to-nearest ((v*255+511)/1023 and (v*255+32767)/65535), output straight RGBA8 opaque alpha 255 when descriptor has no alpha. Encoding 0 raw only (RLE 1 typed unsupported; other encodings unsupported). Element 0 data_offset must be 0/0xFFFFFFFF or equal file image offset; end-of-line padding after each row and end-of-image padding after last row validated as exact input span and ignored (0xFFFFFFFF treated as 0); truncated/overlong/trailing bytes and offset mismatches typed decode. Deterministic encode writes big-endian SDPX V2.0 single-element 10-bit RGB packing 1 Filled Method A encoding 0 raw at image offset 2048, generic header size 1664, industry size 384, user size 0, ditto key 1, encryption key 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, orientation 0, descriptor 50 with high data 1023, pixels (R<<22)|(G<<12)|(B<<2) big-endian with bits 1..0 zero, dropping alpha opaque and roundtripping 8-bit RGBA exactly. Probe reports container/format/video_codec dpx, width/height, frame_count 1, image_bits_per_channel 8/10/16, image_channels 1/3/4, image_color_type grayscale/rgb/rgba, image_compression raw, video_bits_per_pixel bit_size*channels. No Cineon/log transfer conversion, multi-element/subimages, RLE, YCbCr, planar layouts, or animation. Supported by codec probe/convert/frames, engine still-image assets (.dpx, kind image_dpx), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "cineon",
                "container_format": "cineon",
                "kind": "image",
                "extensions": ["cin"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Cineon (.cin) still-image decode/encode: strict big-endian 1024-byte generic header (magic 0x802A5FD7, image-data offset, generic >=1024, generic+industry+user header lengths bounds-checked within input, image offset >= header end and inside input; version/file size/text/reserved/channel metric and descriptor/printing-density vs Rec709 transfer hints/chromaticity/gamma/origination/industry/user payloads parsed or skipped safely without UTF-8 or float assumptions), orientation 0 only (1..=7 typed unsupported, >7 decode), exactly 3 channels (RGB; 0/>8 decode, 1/2/4..=8 unsupported), all channel descriptors agree on 10-bit pixel size (any other bit size typed unsupported) and dimensions (mismatch decode); pixel interleave 0, packing 5 (32-bit left-justified words), data sign 0 and positive image sense 0 only (others typed unsupported). Bounds 16,384 side, 64 Mi pixels, 256 MiB input/output/working image data. Each big-endian 32-bit word packs R bits 31..22, G bits 21..12, B bits 11..2 with bits 1..0 ignored padding; RGB rows are width*4 bytes, end-of-line padding (byte 684) after every row and end-of-image padding (byte 688) after the last row validated as the exact padded input span and ignored (0xFFFFFFFF means 0); truncation, overrun, offset mismatch and trailing bytes typed decode. 10-bit samples scale to opaque RGBA8 via round-to-nearest (v*255+511)/1023 with no log-to-linear transfer conversion. Deterministic encode writes big-endian V4.5 at image offset 2048 with generic 1024/industry 1024/user 0, file size, orientation 0, three 10-bit RGB channels (metric 0, descriptors 1/2/3, reference high data 1023/quantity 2.048), interleave 0, packing 5, sign/sense 0, zeroed metadata and padding, words (R<<22)|(G<<12)|(B<<2) round-to-nearest from (v*1023+127)/255 dropping alpha opaque, exact 8-bit roundtrip. Probe reports container/format/video_codec cineon, width/height, frame_count 1, image_bits_per_channel 10, image_channels 3, image_color_type rgb, image_compression raw, video_bits_per_pixel 30. No alpha, multi-image/animation, other bit depths/channels, non-pixel interleave, other packing/sign/sense, or log conversion. Supported by codec probe/convert/frames, engine still-image assets (.cin, kind image_cineon), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "emf",
                "container_format": "emf",
                "kind": "image",
                "extensions": ["emf"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Windows Enhanced Metafile (.emf) raster decode/encode: strict little-endian record stream bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working. First record EMR_HEADER size 88/100/108+ multiple of 4, signature 0x464D4520, version 0x10000, nBytes/nRecords exact, reserved 0, positive bounds/frame, description/pixel-format ranges within header and non-overlapping; 4-byte aligned records >=8 bytes, mandatory last EMR_EOF with SizeLast exact and no trailing bytes; canvas from rclBounds origin/dims. Raster subset composited onto opaque white RGBA8: EMR_BITBLT 76, EMR_STRETCHBLT 77, EMR_SETDIBITSTODEVICE 80, EMR_STRETCHDIBITS 81, EMR_ALPHABLEND 114 (AC_SRC_OVER AlphaFormat 0/1), SRCCOPY and identity transform only, bounded BmiSrc/BitsSrc matching exact DIB layout/bytes, DIB 1/4/8/16/24/32-bit (BI_RGB/BI_BITFIELDS), mirroring, clipping, nearest-neighbor. Other records/ROPs/usage/blend modes/alpha formats/transforms/RLE/compressed DIBs and streams with no raster records return typed Unsupported naming the record. Deterministic encode writes 108-byte Extension2 header + one EMR_STRETCHDIBITS with 40-byte BITMAPINFOHEADER + bottom-up 32-bit BI_RGB BGRA bits (alpha dropped opaque, exact 8-bit RGB roundtrip) + 20-byte EMR_EOF. Probe reports container/format/video_codec emf, width/height, frame_count 1, image_bits_per_channel 8, image_channels 4, image_color_type rgba, image_compression metafile, video_bits_per_pixel 32. Supported by codec probe/convert/frames, engine still-image assets (.emf, kind image_emf), capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "wmf",
                "container_format": "wmf",
                "kind": "image",
                "extensions": ["wmf"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Windows Metafile (.wmf) raster decode/encode: strict little-endian stream bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working. Optional 22-byte placeable header (key 0x9AC6CDD7, reserved 0, XOR checksum over first 10 words, positive bbox); 18-byte standard header (type 1/2, header size 9 words, version 0x0300; 0x0100 typed Unsupported, exact 32-bit size word count matching remaining bytes, MaxRecord >=3 words within record area); records 16-bit word size >=3 words with low-byte function, mandatory exact META_EOF 0x0000 size 3 words last with no trailing bytes. Raster subset composited onto opaque white RGBA8: META_DIBBITBLT 0x40 (bitmap high byte 9; without-bitmap variant Unsupported), META_DIBSTRETCHBLT 0x41 (high byte 11; without-bitmap variant Unsupported), META_SETDIBTODEV 0x33, META_STRETCHDIB 0x43; SRCCOPY and DIB_RGB_COLORS only; packed DIB header/masks/palette/pixels consume payload with <=1 zero pad; 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS; mirroring, nearest-neighbor, clipping; canvas from placeable bbox or max positive destination extents. Other records/ROPs/usage/without-bitmap/compressed DIBs and streams with no raster records return typed Unsupported naming the function. Deterministic encode writes 22-byte placeable (0,0,w,h, Inch 1440, checksum) + 18-byte standard header + one META_STRETCHDIB (0x0F43, SRCCOPY, 40-byte BITMAPINFOHEADER + bottom-up 32-bit BI_RGB BGRA bits, alpha dropped opaque) + 6-byte META_EOF. Probe reports container/format/video_codec wmf, width/height, frame_count 1, image_bits_per_channel 8, image_channels 4, image_color_type rgba, image_compression metafile, video_bits_per_pixel 32. Supported by codec probe/convert/frames, engine still-image assets (.wmf, kind image_wmf), capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 268435456}
            },
            {
                "name": "tiff",
                "container_format": "tiff",
                "kind": "image",
                "extensions": ["tif", "tiff"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust TIFF/BigTIFF first-page decode: 8-bit grayscale (BlackIsZero/WhiteIsZero expanded to opaque gray RGBA), RGB (opaque alpha 255), and RGBA (straight alpha preserved), chunky samples, uncompressed/Deflate (8 and 0x80B2)/LZW. Missing-page second IFDs are ignored deterministically (first page only). Encode writes a deterministic single-page little-endian uncompressed baseline RGBA8 strip preserving alpha exactly. Malformed/truncated input returns typed decode errors; unsupported compression (for example PackBits, JPEG, Fax, ZSTD, WebP), planar storage, non-8-bit/unsupported color types, or resource limits return typed unsupported errors. Supported by codec probe/convert/frames, engine still-image assets (tif/tiff), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "exr",
                "container_format": "exr",
                "kind": "image",
                "extensions": ["exr"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust OpenEXR single-part decode for scanline and single-resolution tiled images with half (F16) or float (F32) R/G/B channels plus optional A, or a single luminance Y channel, decoded to linear HDR RGBA f32 (grayscale expands to R=G=B, missing alpha is 1.0). Supported compressions: uncompressed, RLE, ZIP1, ZIP16, PIZ. RGBA8 conversion (decode_exr_rgba8/hdr_to_frame and CLI/asset paths) clamps linear RGB to [0,1] (NaN/negative to 0, >=1/+inf to 255), applies the standard sRGB OETF, rounds to nearest 8-bit, and clamps alpha linearly to [0,1] without sRGB transfer or premultiplication; highlights above linear 1.0 clip. Encode writes a deterministic single-part uncompressed scanline EXR with 32-bit float RGBA channels; encode_exr_rgba8 linearizes sRGB RGBA8 with the sRGB EOTF and stores alpha as a/255. Unsupported compression (B44/B44A/DWA/PXR24/HTJ2K), U32 channels, subsampling, mip/rip multi-resolution tiled images, multipart/multi-layer, deep data, and unsupported channel layouts return typed unsupported errors; malformed/truncated input returns typed decode errors. Supported by codec probe/convert/frames, engine still-image assets (exr), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_hdr_decode_pixels": 16777216}
            },
            {
                "name": "hdr",
                "container_format": "hdr",
                "kind": "image",
                "extensions": ["hdr", "pic"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Radiance HDR RGBE/XYZE decoder: accepts #?RADIANCE or #?RGBE headers, FORMAT=32-bit_rle_rgbe or 32-bit_rle_xyze, and signed X/Y resolution tokens in either axis order (standard -Y H +X W normalized top-left; other sign/order combinations normalized). Decodes new-style RLE scanlines (2 2 hi lo marker, 8..=32767 width) and old-style/raw scanlines (1 1 1 count repeats previous pixel); EXPOSURE/COLORCORR metadata is ignored. RGBE decodes to linear f32 RGBA with alpha 1.0 via component*2^(e-136); XYZE decodes via the documented D65 XYZ-to-linear-sRGB matrix. RGBA8 conversion clamps linear RGB [0,1], applies the standard sRGB OETF, rounds to nearest, and sets alpha 255. Encode writes deterministic #?RADIANCE FORMAT=32-bit_rle_rgbe -Y H +X W with new-style RLE for widths 8..=32767 and raw RGBE otherwise; encode_hdr encodes linear HdrFrame values directly (NaN/negative to 0, +inf clamped) and discards alpha; encode_hdr_rgba8 linearizes sRGB RGB8 with the sRGB EOTF and discards alpha. Malformed/truncated headers, scanlines, RLE streams, and trailing data return typed decode errors; unsupported FORMAT values and resource limits return typed unsupported errors. Supported by codec probe/convert/frames, engine still-image assets (hdr), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_hdr_working_bytes": 268435456, "max_hdr_working_pixels": 16777216}
            },
            {
                "name": "icns",
                "container_format": "icns",
                "kind": "image",
                "extensions": ["icns"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Apple ICNS decoder: big-endian icns magic and total length, bounded entries (<=256) with strict size/truncation checks. Supports PNG-bearing entries icp4 (16), icp5 (32), icp6 (64), ic07 (128), ic08 (256), ic09 (512), ic10 (1024), ic11 (32), ic12 (64), ic13 (256), ic14 (512), plus PNG or legacy data in ic04/ic05 (ARGB marker + 4 RLE channels), is32/il32/ih32/it32 (3 RLE channels; it32 ignores a 4-byte header), and legacy 24-bit RGB RLE in icp4/icp5; raw 8-bit masks s8mk/l8mk/h8mk/t8mk supply alpha for matching legacy RGB entries. Deterministic selection: largest area, highest bit depth (PNG and legacy ARGB = 32, legacy RGB = 24), lowest index; masks are not selectable. JPEG 2000 payloads and unsupported entry types (including TOC /icnV/name metadata) return typed unsupported errors; malformed/truncated containers, entries, PNG headers, masks, RLE streams, and trailing data return typed decode errors. Encode writes deterministic single-entry PNG-bearing ICNS for square RGBA8 frames with sides 16, 32, 64, 128, 256, 512, or 1024 mapped to icp4/icp5/icp6/ic07/ic08/ic09/ic10, preserving alpha via PNG RGBA8. Supported by codec probe/convert/frames, engine still-image assets (icns), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_entries": 256, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "encode_sides": [16, 32, 64, 128, 256, 512, 1024]}
            },
            {
                "name": "avif",
                "container_format": "avif",
                "kind": "image",
                "extensions": ["avif"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust AVIF still-image codec with own bounded ISO BMFF parser/muxer (ftyp, meta/hdlr/pitm/iloc/iinf/iprp/ipco/ipma, mdat): decodes one primary av01 item (8-bit 4:2:0 limited/full-range per colr nclx BT.709/BT.601; default BT.709 limited) through rav1d and an optional monochrome full-range alpha auxiliary item (auxC urn:mpeg:mpegB:cicp:systems:auxiliary:alpha) through rav1d I400; encode writes deterministic single-still ftyp(avif/mif1/miaf)/meta/mdat with av1C fields derived from rav1e still_picture/reduced sequence headers, BT.709 limited 4:2:0 color, and full-range monochrome alpha when any pixel is non-opaque (quality 1..=100, CLI default 80). Malformed/truncated input and invalid boxes return typed decode errors; animated avis sequences/tracks, HEIF/HEIC brands (handled by the separate heif codec entry), 10/12-bit, HDR transfer/primaries, 4:2:2/4:4:4, monochrome primary images, grid/overlay/derived items, essential unknown properties, external data references, and idat construction return typed unsupported errors. Supported by codec probe/convert/frames, engine still-image assets (avif), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "heif",
                "container_format": "heif",
                "kind": "image",
                "extensions": ["heic", "heif"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust HEIF/HEIC still-image codec with own bounded ISO BMFF parser/muxer (ftyp brands heic/heix/hevc/hevx/mif1/msf1, meta/hdlr/pict/pitm/iloc v0-2/iinf/infe v2-3/iprp/ipco/ipma, mdat): decodes one primary hvc1/hev1 item with hvcC/ispe/optional pixi/optional colr nclx (BT.709/BT.601 limited/full range, default BT.709 limited; SDR transfer/primaries only) by reconstructing Annex-B from hvcC parameter sets plus item extents and decoding the single still picture through the existing pure-Rust HEVC Main 8-bit 4:2:0 path; encode writes deterministic opaque single-still ftyp(heic/mif1)/meta/mdat via the existing HEVC encoder and build_hvcc (BT.709 limited 4:2:0, pixi 8/8/8, quality 1..=100, CLI default 80). Alpha auxiliary items (monochrome HEVC unsupported), non-opaque RGBA alpha on encode, HEIF sequences/moov tracks/avis, grid/overlay/derived items, 10-bit/HDR/multilayer profiles, other chroma formats, ICC/prof/rICC colour, unknown essential properties, external data references, and idat construction return typed unsupported errors; malformed/truncated input returns typed decode errors. Probe reports container/format heif, video_codec heif, image_bits_per_channel 8, video_pixel_format yuv420p; assets report image_heic/.heic or image_heif/.heif. Supported by codec probe/convert/frames, engine still-image assets, and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "qoi",
                "container_format": "qoi",
                "kind": "image",
                "extensions": ["qoi"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust QOI (Quite OK Image) still-image decode/encode: strict 14-byte 'qoif' header (big-endian width/height, 3 or 4 channels, colorspace 0 sRGB or 1 linear), INDEX/DIFF/LUMA/RUN/RGB/RGBA chunks, exact 8-byte end marker, and no trailing bytes; output straight-alpha RGBA8 (colorspace is reported by probe and pixel values are not converted). Deterministic standard encoder writes colorspace 0 (sRGB), channels 3 when every alpha byte is 255 and channels 4 otherwise, using the 64-entry running index plus RUN/INDEX/DIFF/LUMA/RGB/RGBA choices, and losslessly roundtrips every RGBA8 input. Malformed/truncated/run-overflow/trailing/end-marker input returns typed decode; resource limits return typed unsupported. Probe reports width/height, image_bits_per_channel 8, image_color_type rgb/rgba, image_channels 3|4, and image_colorspace srgb|linear. Bounded to 256 MiB input/output, 16,384 side, and 64 Mi pixels. Supported by codec probe/convert/frames, engine still-image assets (.qoi, kind image_qoi), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "jxl",
                "container_format": "jxl",
                "kind": "image",
                "extensions": ["jxl"],
                "encode": false,
                "decode": true,
                "notes": "Pure-Rust JPEG XL (.jxl) still-image decode-only v1 via jxl-oxide 0.12.6 built without rayon, threads, C, or FFI: accepts bare codestreams (ff 0a) and JXL box containers, decodes keyframe 0 to straight-alpha RGBA8 with orientation applied and color requested as sRGB (grayscale expands opaque; embedded ICC/enum color conversions use jxl-oxide's built-in path). The first alpha extra channel is preserved; associated (premultiplied) alpha is un-premultiplied to straight alpha, and extra channels other than the first alpha (including spot colors) are ignored. CMYK inputs (Black extra channel), unsupported color/ICC encodings, and resource limits return typed unsupported; malformed/truncated/bad-box input returns typed decode. Animated JPEG XL decodes the first displayed keyframe only and ignores later frames/timing; probe reports frame_count when single-frame (animated inputs omit it), orientation-applied width/height, image_bits_per_channel (source header depth normalized to RGBA8), image_color_type rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha, image_channels, and image_colorspace rgb/gray/xyb/unknown (cmyk for Black). No encoder: .jxl is not a codec convert target or render output extension. Supported by codec probe/convert/frames, engine still-image assets (.jxl, kind image_jxl), and editor asset lists.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 536870912}
            },
            {
                "name": "jpeg2000",
                "container_format": "jpeg2000",
                "kind": "image",
                "extensions": ["jp2", "j2k", "j2c", "jph"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust JPEG 2000 (JP2/J2K/JPH) still-image decode and deterministic lossless encode via oxideav-jpeg2000 0.0.22 (default-features=false, zero-dependency): decodes frame 0 of raw Annex A codestreams (SOC+SIZ ff 4f ff 51) and JP2/JPH files (12-byte 'jP  ' signature box) to straight-alpha RGBA8, normalizing 1-16-bit samples with rounding/clamping; gray/RGB expand opaque, Ya/RGBA preserve straight alpha, JP2 palettes expand through their color table, premultiplied opacity is un-premultiplied, and YCbCr uses the signalled H.273 matrix/range or sYCC BT.601 full range. Reversible 5-3 and irreversible 9-7 (lossy) codestreams, tiles, progressions, COC/QCC/RGN/PPM/PPT/PLT/TLM, and T.814 HTJ2K/JPH decoding are supported when accepted by the decoder. Strict decoding rejects trailing bytes after EOC and ihdr/SIZ geometry or component-count mismatches as typed decode; truncated/malformed input is typed decode; signed samples, mixed component precisions, >16-bit depth, component sets without a contract layout, unsupported coding tools, and resource limits are typed unsupported. Encode writes deterministic lossless RGBA8 with EncodeOptions::default() (reversible 5-3, MCT/RCT auto-enabled, 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP): .jp2 uses the JP2 container with sRGB colour and opacity cdef, .j2k/.j2c writes a bare Annex A codestream, and .jph is decode-only because the encoder never signals HTJ2K. Probe parses headers only (no sample decode) and reports container/format/video_codec jpeg2000, has_video true, frame_count 1, image_bits_per_channel, image_color_type (grayscale/grayscale_alpha/rgb/rgba/yuva/indexed/yuv), image_channels, and image_colorspace (gray/rgb/ycbcr/unspecified). Bounded to 256 MiB input/output, 16,384 side, 64 Mi pixels, and 512 Mi decoder working set. Supported by codec probe/convert/frames, engine still-image assets (.jp2/.j2k/.j2c/.jph, kind image_jpeg2000), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456, "max_working_bytes": 536870912}
            },
            {
                "name": "netpbm",
                "container_format": "netpbm",
                "kind": "image",
                "extensions": ["pnm", "ppm", "pgm", "pbm", "pam"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Netpbm (PNM/PAM) still-image decode: ASCII P1/P2/P3 and binary P4/P5/P6 PBM/PGM/PPM plus P7 PAM; MAXVAL 1..=255 scaled to 0..=255 with deterministic integer rounding (MAXVAL >255/16-bit typed unsupported); header whitespace/comments, binary single-whitespace delimiter, P4 MSB-first padded rows (padding bits ignored), PAM BLACKANDWHITE/GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA tuple types (PBM/PAM black-and-white 1=black, PAM alpha straight scaled without premultiply), output straight-alpha RGBA8. Deterministic encode writes binary PPM P6 RGB8 MAXVAL 255 and drops alpha (opaque output). Strict malformed/truncated/trailing/unknown-magic/bad-maxval/sample errors return typed decode; unsupported MAXVAL/tuple/resource limits return typed unsupported. Probe label/container/video_codec is netpbm; probe reports width/height, image_bits_per_channel 8, image_color_type blackandwhite/grayscale/rgb/blackandwhite_alpha/grayscale_alpha/rgba, and image_channels source depth. Bounded to 256 MiB input/output, 16,384 side, and 64 Mi pixels. Supported by codec probe/convert/frames, engine still-image assets (.pnm/.ppm/.pgm/.pbm/.pam, kind image_netpbm), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "psd",
                "container_format": "psd",
                "kind": "image",
                "extensions": ["psd"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Adobe Photoshop PSD v1 composite still-image decode/encode: strict 26-byte 8BPS header (version 1 only, PSB version 2 typed unsupported, zeroed reserved bytes, 1..=56 channels, positive dimensions, depth 8 or 16, color modes RGB/Grayscale/CMYK; bitmap/indexed/duotone/Lab/multichannel typed unsupported), bounds-validated skipped color mode data/image resources/layer and mask sections (flattened composite only, layers never decoded or edited), compression 0 Raw and 1 RLE/PackBits with per-row per-channel 2-byte row-length table and strict exact row/consumed/trailing validation (ZIP and other compressions typed unsupported), channel-planar samples with deterministic 16-bit high-byte normalization. Decodes to straight-alpha RGBA8: RGB 3 channels opaque RGB, RGB exactly 4 channels alpha; grayscale 1 channel opaque, exactly 2 channels alpha; CMYK 4 channels opaque, exactly 5 channels alpha with naive CMYK-to-RGB (255-c)*(255-k)/255 rounded to nearest; extra channels beyond base+1 are validated/bounded and ignored opaque. Deterministic encoder writes minimal PSD v1 RGB8 (header, empty color mode/resources/layer sections, Raw compression, planar channels) with 3 channels when every alpha byte is 255 and 4 channels with straight alpha otherwise, losslessly roundtripping RGBA8. Malformed/truncated/overflowing/RLE-overflow/trailing input returns typed decode; limits and unsupported features return typed unsupported. Probe reports container/format/video_codec psd, width/height, image_bits_per_channel 8|16, source image_channels, image_color_type rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha, image_color_mode rgb/grayscale/cmyk, and image_compression raw/rle. Bounded to 256 MiB input/output, 16,384 side, and 64 Mi pixels (PSD format allows 30,000 side, NinoCut enforces 16,384). Supported by codec probe/convert/frames, engine still-image assets (.psd, kind image_psd), and capabilities; not a render output extension or animated format.",
                "limits": {"max_side": 16384, "max_pixels": 67108864, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "mjpeg-avi",
                "container_format": "avi",
                "kind": "video",
                "extensions": ["avi"],
                "encode": true,
                "decode": true,
                "notes": "Motion-JPEG AVI with optional PCM16 audio via codec avi and codec frames.",
                "limits": {"video": "MJPEG", "audio": "PCM16 optional", "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "mjpeg-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Motion-JPEG MP4 with optional PCM16 audio via codec mp4 and codec frames.",
                "limits": {"video": "MJPEG", "audio": "PCM16 optional", "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "h264-aac-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Native H.264 MP4 with AAC-LC audio via codec h264 and render .mp4 output; AAC bitrate 16..=192 kbps.",
                "limits": {"video_quality": "1..=100", "audio_bitrate_kbps": "16..=192", "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "h264-pcm-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Native H.264 MP4 with PCM16 (sowt) audio via codec h264 --audio-codec pcm.",
                "limits": {"video_quality": "1..=100", "audio": "PCM16", "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "h264-heaac-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Native H.264 (Constrained Baseline) MP4 with HE-AAC v1 (AAC-LC core + explicit hierarchical SBR AudioSpecificConfig in mp4a/esds) audio via codec h264 --audio-codec heaac [--audio-bitrate] or render --audio-codec heaac; mono/stereo, SBR output rates 16-96 kHz subject to the oxideav SBR band tables (unsupported configurations return typed unsupported), bitrate 8..=192 kbps; audio track has no gapless edit list (decoded PCM includes encoder priming/flush frames); deterministic.",
                "limits": {"video_quality": "1..=100", "audio_bitrate_kbps": "8..=192", "channels": "mono/stereo", "sample_rates": "SBR 16000..=96000", "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "h264-annexb",
                "container_format": "h264",
                "kind": "video",
                "extensions": ["h264"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust H.264 Constrained Baseline 8-bit 4:2:0 Annex-B encode/decode with SPS/PPS prepended, VUI timing for rational fps, and odd dimensions carried in SEI NINOCUT-H264DIM1; deterministic. Supported via codec h264 with .h264 output, codec frames, codec probe, and silent scene Video/timeline .h264 assets; .h264 outputs reject audio flags.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_nals": 2000000, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "quality": "1..=100", "pixel_format": "RGBA8"}
            },
            {
                "name": "vp9-webm",
                "container_format": "webm",
                "kind": "video",
                "extensions": ["webm"],
                "encode": true,
                "decode": true,
                "notes": "Native VP9 WebM without audio via codec webm and render .webm output.",
                "limits": {"video_quality": "1..=100"}
            },
            {
                "name": "vp9-opus-webm",
                "container_format": "webm",
                "kind": "video",
                "extensions": ["webm"],
                "encode": true,
                "decode": true,
                "notes": "Native VP9 + Opus WebM; Opus encode requires 48 kHz mono/stereo PCM and maps audio quality 1..=100 to 24..96 kbps (mono) or 32..160 kbps (stereo). Render maps --audio-bitrate to the nearest Opus quality.",
                "limits": {"video_quality": "1..=100", "audio_quality": "1..=100", "audio_sample_rate": 48000}
            },
            {
                "name": "av1-webm",
                "container_format": "webm",
                "kind": "video",
                "extensions": ["webm"],
                "encode": true,
                "decode": true,
                "notes": "Native AV1 WebM without audio via codec webm --video-codec av1, codec av1 <png-dir> <out.webm>, and render .webm --video-codec av1; V_AV1 track with required av1C CodecPrivate derived from the encoded sequence header (marker/version/profile/level/tier/bit-depth/subsampling and optional configOBUs validated). Encode/decode is 8-bit 4:2:0 Main profile 0 non-monochrome (rav1e/rav1d), opaque, exact rational fps, odd dimensions cropped, deterministic; decoder accepts in-band or configOBUs sequence headers. 10/12-bit, other profiles/chroma layouts, monochrome, HDR, multi-track, subtitles, BlockAdditions/lacing/encryption return typed unsupported errors.",
                "limits": {"video_quality": "1..=100", "max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_input_bytes": 536870912, "max_output_bytes": 536870912, "max_elements": 4000000, "max_decoded_bytes": 8589934592u64}
            },
            {
                "name": "av1-opus-webm",
                "container_format": "webm",
                "kind": "video",
                "extensions": ["webm"],
                "encode": true,
                "decode": true,
                "notes": "Native AV1 (V_AV1 track with av1C CodecPrivate) + Opus WebM via codec webm --video-codec av1 --audio or render .webm --video-codec av1 with audio; Opus encode requires 48 kHz mono/stereo PCM and maps audio quality 1..=100 to 24..96 kbps (mono) or 32..160 kbps (stereo). Render maps --audio-bitrate to the nearest Opus quality; same AV1 8-bit 4:2:0 Main profile 0 limits and deterministic mux/demux as av1-webm.",
                "limits": {"video_quality": "1..=100", "audio_quality": "1..=100", "audio_sample_rate": 48000, "channels": "mono/stereo", "max_input_bytes": 536870912, "max_output_bytes": 536870912}
            },
            {
                "name": "matroska",
                "container_format": "matroska",
                "kind": "video",
                "extensions": ["mkv"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust deterministic Matroska (DocType matroska) mux/demux: video V_MPEG4/ISO/AVC (H.264 Constrained Baseline 8-bit 4:2:0 avcC CodecPrivate), V_MPEGH/ISO/HEVC (HEVC Main 8-bit 4:2:0 hvcC CodecPrivate), V_AV1 (8-bit 4:2:0 Main av1C CodecPrivate validated like WebM), or V_VP9; optional audio A_AAC (AAC-LC or HE-AAC v1 AudioSpecificConfig CodecPrivate), A_OPUS (48 kHz mono/stereo OpusHead, CodecDelay, SeekPreRoll, final DiscardPadding), or A_FLAC (raw 34-byte STREAMINFO CodecPrivate; decoder also accepts STREAMINFO metadata-block/fLaC/dfLa-style CodecPrivate; PCM16 mono/stereo 8-96 kHz wrapper profile). Info TimecodeScale=1ms, Duration, Tracks, Clusters with SimpleBlock/BlockGroup, one frame per block, no lacing/SeekHead/Cues emitted. Encode via codec mkv <png-dir> <out.mkv> --video-codec h264|hevc|av1|vp9 [--audio WAV --audio-codec aac|heaac|opus|flac] or codec h264|hevc|av1 with .mkv output; decode via codec frames/--audio, codec probe (format matroska; video_codec h264/hevc/av1/vp9; audio_codec aac/heaac/opus/flac), codec convert audio extraction, scene/timeline .mkv assets (kind video_mkv), and render .mkv --video-codec h264|hevc|av1|vp9 --audio-codec aac|heaac|opus|flac. Demux validates CodecPrivate avcC/hvcC/av1C/OpusHead/AudioSpecificConfig/STREAMINFO, CRC-32 values in parsed parents, block flags/reserved bits, bounded element/byte/frame/packet/CodecPrivate limits, and returns typed errors for lacing, invisible/discardable blocks, ContentEncodings/encrypted blocks, BlockAdditions/CodecState/Slices/SilentTracks, multiple video/audio tracks, subtitles/other track types, unknown codecs (DTS etc), malformed/truncated EBML; HE-AAC v2/PS unsupported.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_input_bytes": 536870912, "max_output_bytes": 536870912, "max_elements": 4000000, "max_audio_packets": 1000000, "max_codec_private_bytes": 65536, "max_decoded_bytes": 8589934592u64, "max_audio_samples": 64000000, "video_codecs": ["h264", "hevc", "av1", "vp9"], "audio_codecs": ["aac", "heaac", "opus", "flac"]}
            },
            {
                "name": "av1-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Native AV1 (8-bit 4:2:0 Main profile 0, non-monochrome, rav1e/rav1d via isolated FFI adapter) in ISO BMFF MP4 with an av01 sample entry, required av1C derived from the encoded sequence header (marker/version/profile/level/tier/bit-depth/subsampling/configOBUs validated), one raw OBU access unit per sample, and deterministic BT.709 limited colr nclx metadata. Encode via codec av1 <png-dir> <out.mp4> (optional AAC-LC 16..=192 kbps, HE-AAC v1 8..=192 kbps, or PCM16 sowt audio) or render .mp4 --video-codec av1; decode via codec frames (with audio extraction) and scene/timeline .mp4 assets, probe reports video_codec av1. External av01 tracks decode with validated av1C/colr metadata, stco/co64/stsc/stsz/stts sample tables, OBU frame-boundary checks, and av1C configOBUs prepended to the first sample when it lacks an in-band sequence header. 10/12-bit, other profiles/chroma layouts, monochrome, HDR/full-range colr, encrypted/encv/sinf tracks, fragmented (mvex) MP4, subtitles, and multi-track AV1 are unsupported; no edit lists are written for AV1 video; audio-only Opus-in-MP4 uses the separate opus-mp4 codec path and is not muxed with AV1 video.",
                "limits": {"video_quality": "1..=100", "max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_encoded_bytes": 536870912, "max_bitstream_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "audio": "AAC-LC 16..=192 kbps, HE-AAC v1 8..=192 kbps, PCM16 sowt optional"}
            },
            {
                "name": "pcm16-wav",
                "container_format": "wav",
                "kind": "audio",
                "extensions": ["wav"],
                "encode": true,
                "decode": true,
                "notes": "Canonical PCM16 RIFF/WAVE audio for codec convert .wav output, audio analyze/synth/compose/master, and render --audio; decode supports RIFF/WAVE PCM 8/16/24/32-bit, IEEE float32/64 (tag 3), WAVE_FORMAT_EXTENSIBLE (PCM/float subformat GUID, validated channel mask), and RF64/ds64 with a leading ds64 chunk. Float decode into extended PCM rejects non-finite samples, clamps to [-1,1], scales by 2^31, rounds half away from zero, and returns 32-bit PCM. Library encode_wav_float/float32/float64 writes canonical tag-3 float WAV; CLI codec convert .wav output stays canonical PCM16.",
                "limits": {"bit_depth": "PCM 8/16/24/32; IEEE float 32/64 decode; float32/64 encode via API", "mode": "PCM/IEEE float", "extended_bit_depth": "8/16/24/32 via codec flac and codec convert .wav decode", "channels": "1..=8", "max_pcm_samples": 64000000, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "aiff",
                "container_format": "aiff",
                "kind": "audio",
                "extensions": ["aiff", "aif"],
                "encode": true,
                "decode": true,
                "notes": "Native big-endian signed PCM AIFF at 8/16/24/32-bit, 1-8 channels, 8-192 kHz with exact 80-bit IEEE extended sample-rate encoding/decoding; decode reads AIFF and AIFC (NONE/sowt) PCM, encode writes AIFF. Supported for probe, codec convert source/target, audio analyze/master/effect input decoding, and audio timeline/asset imports; codec flac/he-aac/ogg/mp3 commands still accept WAV input only.",
                "limits": {"bit_depth": "8/16/24/32", "channels": "1..=8", "sample_rate": "8000..=192000", "max_pcm_samples": 64000000, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "aifc",
                "container_format": "aifc",
                "kind": "audio",
                "extensions": ["aifc"],
                "encode": true,
                "decode": true,
                "notes": "Native AIFC version 1 PCM with FVER and compression types NONE (big-endian) and sowt (little-endian) at 8/16/24/32-bit, 1-8 channels, 8-192 kHz; other AIFC compression types including fl32/fl64 return typed unsupported errors. Decode reads NONE/sowt; library encode_aifc_pcm_extended writes NONE or sowt; CLI codec convert .aifc output writes NONE preserving the decoded PCM bit depth (lossy inputs decode to 16-bit).",
                "limits": {"bit_depth": "8/16/24/32", "channels": "1..=8", "sample_rate": "8000..=192000", "max_pcm_samples": 64000000, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "caf",
                "container_format": "caf",
                "kind": "audio",
                "extensions": ["caf"],
                "encode": true,
                "decode": true,
                "notes": "Native CAF version 1 lpcm: decode reads signed integer 8/16/24/32-bit and IEEE float32/64 big/little endian with a 32-byte desc chunk, 1-8 channels, and a data chunk (edit count ignored); bytesPerPacket/framesPerPacket and sample rate validated; other format IDs, unknown lpcm flags, malformed chunk sizes, and truncation return typed errors. Encode writes canonical little-endian CAF integer lpcm 8/16/24/32-bit preserving samples (API also float32/float64 via encode_caf_float); CLI codec convert .caf writes integer lpcm preserving decoded bit depth (float sources become 32-bit PCM). Supported for probe, codec convert source/target, audio analyze/master/effect input decoding, and timeline/asset imports.",
                "limits": {"bit_depth": "integer 8/16/24/32; float 32/64 decode; float 32/64 encode via API", "channels": "1..=8", "sample_rate": "1..=4294967295 integral Hz", "max_pcm_samples": 64000000, "max_input_bytes": 268435456, "max_output_bytes": 268435456}
            },
            {
                "name": "mp3",
                "container_format": "mp3",
                "kind": "audio",
                "extensions": ["mp3"],
                "encode": true,
                "decode": true,
                "notes": "CBR MP3 encode (32..=320 kbps requested, snapped to legal bitrate; MPEG-2/2.5 caps at 160 kbps) and VBR (LAME quality 0..=9) with LAME/Info or Xing delay/padding tags; decode skips ID3v2 and trims LAME tags gaplessly.",
                "limits": {"bitrate_kbps": "32..=320", "vbr_quality": "0..=9", "channels": "mono/stereo", "sample_rates": "8000..=48000 MPEG Layer III", "max_bytes": 268435456, "max_pcm_samples": 64000000}
            },
            {
                "name": "ac3",
                "container_format": "ac3",
                "kind": "audio",
                "extensions": ["ac3"],
                "encode": false,
                "decode": true,
                "notes": "Decode-only raw AC-3 (Dolby Digital) v1 via pure-Rust filmcraft-ac3 0.9.0: 0x0B77 syncframes with bsid 8..=10 (48/44.1/32 kHz and half/quarter-rate bsid 9/10 variants at 24/22.05/16 kHz and 12/11.025/8 kHz), all AC-3 channel layouts mono through 5.1 (WAV/SMPTE order L R C LFE Ls Rs) without downmix, deterministic dither seeded per syncframe. Every syncframe header/length is validated; malformed/truncated/wrong-family/format-change input returns typed decode errors, reserved/unsupported bsid or limits return typed unsupported. No CRC verification, dynamic-range/dialnorm compression, or encoder; .ac3 is not a codec convert target.",
                "limits": {"max_coded_bytes": 268435456, "max_pcm_samples": 64000000, "max_frames": 1000000, "channels": "1..=6 (mono through 5.1)", "sample_rates": [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000], "bitrate_kbps": "32..=640 (scaled for bsid 9/10)", "bsid": "8..=10"}
            },
            {
                "name": "eac3",
                "container_format": "eac3",
                "kind": "audio",
                "extensions": ["ec3"],
                "encode": false,
                "decode": true,
                "notes": "Decode-only raw E-AC-3 (Dolby Digital Plus) v1 via pure-Rust filmcraft-ac3 0.9.0: 0x0B77 syncframes with bsid 11..=16, 48/44.1/32 kHz plus reduced 24/22.05/16 kHz, 1/2/3/6 blocks per syncframe, all channel layouts mono through 5.1 (WAV/SMPTE order L R C LFE Ls Rs) without downmix, spectral extension, and frame-based exponent strategies; deterministic. Only independent primary substream 0 is decoded: dependent substreams and further independent programs are validated and skipped, so 7.1 E-AC-3 decodes as its 5.1 core. Adaptive hybrid transform, enhanced coupling, and reserved stream type 3 return typed unsupported; malformed/truncated/wrong-family/format-change input returns typed decode. No CRC verification, dynamic-range/dialnorm compression, or encoder; .ec3 is not a codec convert target.",
                "limits": {"max_coded_bytes": 268435456, "max_pcm_samples": 64000000, "max_frames": 1000000, "channels": "1..=6 (mono through 5.1)", "sample_rates": [16000, 22050, 24000, 32000, 44100, 48000], "blocks": [1, 2, 3, 6], "bsid": "11..=16"}
            },
            {
                "name": "wavpack",
                "container_format": "wavpack",
                "kind": "audio",
                "extensions": ["wv"],
                "encode": false,
                "decode": true,
                "notes": "Decode-only raw WavPack (.wv) lossless v1 via pure-Rust wavicle 0.1.0: wvpk blocks version 0x402..=0x410, mono/stereo, integer 16/24/32-bit PCM and 32-bit float; deterministic PCM16 output. Every block header, sub-block, block stream contiguity, declared total sample count, CRC-32, and decoded sample magnitude is validated. Hybrid/lossy streams, DSD, correction-file (.wvc) signals, >2 channels, pre-4.0 versions, 8-bit integer/non-32-bit float formats, malformed/truncated/overrun/no-audio-block/trailing-data input, and limits return typed errors; no encoder and .wv is not a codec convert target.",
                "limits": {"max_coded_bytes": 268435456, "max_pcm_samples": 64000000, "max_blocks": 1000000, "channels": "mono/stereo", "block_versions": "0x402..=0x410", "bit_depth": "16/24/32-bit integer PCM, 32-bit float"}
            },
            {
                "name": "flac",
                "container_format": "flac",
                "kind": "audio",
                "extensions": ["flac"],
                "encode": true,
                "decode": true,
                "notes": "Lossless deterministic FLAC preserving samples exactly; legacy PCM16 mono/stereo 8-96 kHz plus extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended APIs (8-24-bit at <=96 kHz uses flacenc, 32-bit and >96 kHz use pure-Rust rusty_flac).",
                "limits": {"bit_depth": "8/16/24/32", "sample_rate": "8000..=192000", "channels": "1..=8", "legacy_bit_depth": 16, "legacy_sample_rate": "8000..=96000", "legacy_channels": "mono/stereo", "max_bytes": 268435456, "max_pcm_samples": 32000000}
            },
            {
                "name": "ogg-opus",
                "container_format": "ogg",
                "kind": "audio",
                "extensions": ["ogg", "opus"],
                "encode": true,
                "decode": true,
                "notes": "Deterministic pure-Rust Ogg page muxer/parser with Opus encode at 48 kHz 1-8 channels (mapping family 0 mono/stereo, family 1 multichannel) in 20 ms CELT-only frames, OpusHead/OpusTags, pre-skip/EOS trim, and bounded multistream-aware decode; CLI quality 1..=100 default 80 (library 0..=100).",
                "limits": {"max_bytes": 268435456, "max_pages": 2000000, "max_packets": 1000000, "max_packet_bytes": 67108864, "max_pcm_samples": 64000000, "max_duration_seconds": 3600, "sample_rate": 48000, "channels": "1..=8", "quality": "0..=100 (CLI 1..=100)"}
            },
            {
                "name": "ogg-vorbis",
                "container_format": "ogg",
                "kind": "audio",
                "extensions": ["ogg"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Vorbis encode (mono/stereo, 8-192 kHz, quality 0..=100, CLI 1..=100 default 80; >2-channel encode is not exposed by the encoder crate) and Symphonia decode (1-8 channels at source rate, gapless, bounded); Ogg multi-logical-stream API exposes per-stream decode and CLI codec ogg selects streams with --stream INDEX or --serial U32 (default first stream).",
                "limits": {"max_bytes": 268435456, "max_pages": 2000000, "max_packets": 1000000, "max_packet_bytes": 67108864, "max_pcm_samples": 64000000, "max_duration_seconds": 3600, "channels": "mono/stereo encode; 1..=8 decode", "quality": "0..=100 (CLI 1..=100)"}
            },
            {
                "name": "ogg-flac",
                "container_format": "ogg",
                "kind": "audio",
                "extensions": ["ogg", "oga"],
                "encode": true,
                "decode": true,
                "notes": "Deterministic pure-Rust Ogg FLAC mapping version 1.0: 51-byte identification header (0x7F FLAC major=1 minor=0 header-packet count fLaC STREAMINFO) alone on the 79-byte BOS page, VORBIS_COMMENT metadata packet with vendor NinoCut, one native FLAC frame per Ogg packet, cumulative sample granule positions, EOS on the last page, deterministic serial. Reuses existing FLAC profiles: 8/16/24/32-bit PCM, 1-8 channels, 8-192 kHz via extended APIs (encode_ogg_flac/decode_ogg_flac are the legacy PCM16 mono/stereo 8-96 kHz wrapper). Decode validates mapping header/version, metadata block types/lengths (first metadata packet must be VORBIS_COMMENT; PADDING/APPLICATION and bounded unknown metadata are skipped), STREAMINFO consistency/totals, one complete frame per packet with CRC-8/CRC-16, granule/EOS consistency, page sequence/CRC via the Ogg parser, and all Ogg/FLAC byte/page/packet/sample/duration limits; no cover-art/application semantics beyond validation/skipping; bounded in-memory API only. CLI codec ogg --codec flac accepts WAV input and writes .ogg/.oga; codec ogg decode auto-detects FLAC and writes WAV preserving PCM bit depth.",
                "limits": {"bit_depth": "8/16/24/32", "sample_rate": "8000..=192000", "channels": "1..=8", "legacy_bit_depth": 16, "legacy_sample_rate": "8000..=96000", "legacy_channels": "mono/stereo", "max_bytes": 268435456, "max_pages": 2000000, "max_packets": 1000000, "max_packet_bytes": 67108864, "max_pcm_samples": 32000000, "max_ogg_pcm_samples": 64000000, "max_duration_seconds": 3600}
            },
            {
                "name": "flac-mp4",
                "container_format": "mp4",
                "kind": "audio",
                "extensions": ["m4a", "mp4"],
                "encode": true,
                "decode": true,
                "notes": "Deterministic pure-Rust FLAC-in-ISO-BMFF mapping 0.0.4 (fLaC sample entry + mandatory version-0 dfLa FullBox carrying STREAMINFO metadata block, first metadata block STREAMINFO 34 bytes, last-metadata-block flag set) for audio-only .m4a (M4A/isom/mp42 ftyp) and .mp4 (isom/isom/mp41 ftyp) files. One FLAC frame per MP4 sample in mdat with one sample per chunk (stsc/stco), stts durations equal to frame block sizes, no stss (all FLAC samples are sync samples), mdhd timescale = native sample rate, mvhd timescale 1000; sample entry channelcount/samplesize match STREAMINFO and samplerate is 16.16 (halved repeatedly to <=65535 Hz for high rates, 65535 Hz fallback, STREAMINFO authoritative). Reuses native FLAC profiles: 8/16/24/32-bit PCM, 1-8 channels, 8-192 kHz via extended APIs (encode_flac_m4a/decode_flac_m4a are the legacy PCM16 mono/stereo 8-96 kHz wrapper). Decode accepts standard dfLa metadata blocks in order after STREAMINFO (bounded and preserved, optional leading fLaC marker tolerated), validates STREAMINFO/entry consistency, exactly one complete FLAC frame per sample with sync/CRC-8/CRC-16/frame sequencing, STREAMINFO totals, and decodes via the existing bounded FLAC decoder; malformed/truncated files return typed Decode errors, unsupported dfLa versions/FLAC profiles/encrypted or other sample entries and limits return Unsupported. Audio-only muxing: no video track is written (external MP4 files with a FLAC audio track alongside supported video are decoded when the audio fits the PCM16 wrapper); no gapless edit lists or cover-art/application semantics beyond metadata bounds validation; bounded in-memory API only. CLI codec convert WAV -> .m4a/.mp4 with --codec flac (plain .m4a stays HE-AAC v1), codec flac WAV <-> .flac/.m4a/.mp4 (decode preserves PCM bit depth to WAV), codec probe reports container mp4, audio_codec flac, audio_bits_per_sample, audio analyze/master/effect and timeline/asset input accept FLAC-in-MP4/M4A (asset kind audio_m4a for .m4a).",
                "limits": {"bit_depth": "8/16/24/32", "sample_rate": "8000..=192000", "channels": "1..=8", "legacy_bit_depth": 16, "legacy_sample_rate": "8000..=96000", "legacy_channels": "mono/stereo", "max_bytes": 268435456, "max_pcm_samples": 32000000, "max_samples": 1000000, "max_metadata_blocks": 4096}
            },
            {
                "name": "alac-mp4",
                "container_format": "mp4",
                "kind": "audio",
                "extensions": ["m4a", "mp4"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust ALAC (Apple Lossless) in ISO BMFF: standard alac sample entry carrying an alac magic-cookie child atom (36-byte FullBox wrapping the 24-byte ALACSpecificConfig) for audio-only .m4a (M4A/isom/mp42 ftyp) and .mp4 (isom/isom/mp41 ftyp) files. One ALAC frame per MP4 sample in mdat with one sample per chunk (stsc/stco), stts durations equal to frame block sizes, mdhd timescale = native sample rate, mvhd timescale 1000; sample entry channelcount/samplesize match the cookie and samplerate is 16.16 (0 above 65535 Hz, cookie authoritative). Encoder emits deterministic ALAC elements (SCE mono / CPE stereo, order-31 first-order predictor with Rice/escape residuals, per-frame compressed-or-verbatim choice, valid END tag) and validates all magic-cookie fields (compatibleVersion=0, 16/24-bit, mono/stereo, 8000..=192000 Hz, pb/mb/kb, maxRun, maxFrameBytes, avgBitRate). Decoder accepts standard ALAC frames including adaptive LPC predictors (order 0..=31 and prediction_type 15), Rice history/escape, zero runs, stereo decorrelation, 16/24-bit extra bits, and rejects malformed/truncated frames, unsupported cookies, encrypted or non-alac sample entries, and resource limits with typed errors. Audio-only muxing: no video track, no gapless edit lists, no cover art, no multi-track or fragmented MP4; bounded in-memory API only. Legacy encode_alac_m4a/decode_alac_m4a are the PCM16 mono/stereo 8-96000 Hz wrapper; extended APIs cover 16/24-bit mono/stereo 8-192000 Hz. CLI codec convert WAV -> .m4a/.mp4 with --codec alac (plain .m4a stays HE-AAC v1), codec alac WAV <-> .m4a/.mp4 (decode preserves PCM bit depth to WAV), codec probe reports container mp4, audio_codec alac, audio_bits_per_sample, audio analyze/master/effect and timeline/asset input accept ALAC-in-MP4/M4A (asset kind audio_m4a for .m4a).",
                "limits": {"bit_depth": "16/24", "sample_rate": "8000..=192000", "channels": "mono/stereo", "legacy_bit_depth": 16, "legacy_sample_rate": "8000..=96000", "legacy_channels": "mono/stereo", "max_bytes": 268435456, "max_pcm_samples": 32000000, "max_samples": 1000000, "max_frame_length": 65536}
            },
            {
                "name": "opus-mp4",
                "container_format": "mp4",
                "kind": "audio",
                "extensions": ["m4a", "mp4"],
                "encode": true,
                "decode": true,
                "notes": "Deterministic pure-Rust Opus-in-ISO-BMFF v1: audio-only .m4a (M4A /isom/mp42 ftyp) or .mp4 (isom/isom/mp41 ftyp), soun track, Opus sample entry carrying exactly one version-0 dOps OpusSpecificBox (big-endian pre-skip/input rate/output gain), one 20 ms Opus packet per MP4 sample in mdat with one sample per chunk (stsc/stco), 48000 Hz media timescale, stts 960-sample durations with a trimmed final sample duration so mdhd/stts duration equals pre-skip plus exact input frames, no edit list; reuses native Opus encode 48 kHz PCM16 1-8 channels (mapping family 0 mono/stereo, family 1 multichannel) and bounded decode with pre-skip/trailing trim. Decode validates Opus sample entry samplesize=16, 48000 entry/media timescale, dOps version/channel count/output gain 0/mapping family 0 or 1 layout, channelcount=dOps channels, mdhd duration=stts sum, nonempty samples, sample/byte limits, and existing Opus packet decoder; rejects encrypted/fragmented MP4 and unsupported profiles with typed errors. Encoder quality 0..=100 (CLI 1..=100 default 80); audio-only mux (no video track, no multi-track, no edit lists, no cover art). CLI codec convert --codec opus writes .m4a/.mp4 (plain .m4a stays HE-AAC v1), codec probe reports container mp4, audio_codec opus, audio_sample_rate 48000, audio_channels, audio_sample_frames and no bits_per_sample, and audio analyze/master/effect and timeline/asset input decode Opus-in-MP4/M4A (asset kind audio_m4a for .m4a).",
                "limits": {"sample_rate": "48000", "channels": "1..=8", "max_bytes": 268435456, "max_pcm_samples": 64000000, "max_samples": 1000000, "quality": "0..=100 (CLI 1..=100)"}
            },
            {
                "name": "vp8-ivf",
                "container_format": "ivf-vp8",
                "kind": "video",
                "extensions": ["ivf"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust VP8 IVF encode/decode (vp8-encoder/vp8-decoder), BT.709 limited 8-bit 4:2:0 opaque, exact rational fps, visible crop; deterministic. Supported as render .ivf default output (--video-codec vp8) and as scene Video/timeline .ivf assets.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_encoded_bytes": 536870912, "max_decoded_bytes": 8589934592u64, "quality": "1..=100"}
            },
            {
                "name": "av1-ivf",
                "container_format": "ivf-av1",
                "kind": "video",
                "extensions": ["ivf"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust rav1e AV1 IVF encode (single-threaded low-latency constant quantizer, 8-bit 4:2:0) and rav1d pure-Rust decode via isolated FFI adapter; opaque, exact rational fps; deterministic. Supported as render .ivf output with --video-codec av1 and as scene Video/timeline .ivf assets.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_encoded_bytes": 536870912, "max_decoded_bytes": 8589934592u64, "quality": "1..=100"}
            },
            {
                "name": "hevc-annexb",
                "container_format": "hevc",
                "kind": "video",
                "extensions": ["hevc", "h265"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust HEVC Main-profile 8-bit 4:2:0 Annex-B encode/decode; odd dimensions carried in SEI NINOCUT-HEVCDIM1; keyint 60; deterministic. Supported as silent render .hevc output and as scene Video/timeline .hevc assets.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_nals": 2000000, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "quality": "1..=100"}
            },
            {
                "name": "hevc-mp4",
                "container_format": "mp4",
                "kind": "video",
                "extensions": ["mp4"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust HEVC Main-profile 8-bit 4:2:0 in ISO BMFF MP4 with hvc1 sample entry and out-of-band hvcC VPS/SPS/PPS; 4-byte length-prefixed NAL samples in mdat; odd dimensions carried in SEI NINOCUT-HEVCDIM1; keyint 60; deterministic. Encode via codec hevc <png-dir> <out.mp4> (optional AAC-LC, HE-AAC v1, or PCM16 audio) or render .mp4 --video-codec hevc; probe reports video_codec hevc and decode via codec frames / decode_native_mp4 reconstructs VPS/SPS/PPS and sample Annex-B; hev1 tracks with in-band parameter sets are accepted for probe/decode.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_nals": 2000000, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "quality": "1..=100"}
            },
            {
                "name": "mpegts",
                "container_format": "mpegts",
                "kind": "video",
                "extensions": ["ts"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust ISO/IEC 13818-1 MPEG-TS (188-byte packets) mux/demux: PAT/PMT (H.264 stream type 0x1B, HEVC 0x24, AAC ADTS 0x0F), PCR in video adaptation fields, PES PTS timestamps, one video access unit per PES and one ADTS frame per audio PES, per-PID continuity counters; deterministic. Encode via codec h264/hevc <png-dir> <out.ts> with optional AAC-LC or HE-AAC v1 ADTS audio (--audio-codec aac|heaac, --audio-bitrate; pcm rejected for .ts). Decode via codec frames <in.ts> [--audio WAV], decode_mpegts/decode_mpegts_audio, codec probe, codec convert audio extraction, and .ts scene/timeline video assets (asset kind video_mpegts). Demux validates sync 0x47, packet framing, adaptation fields, continuity counters, PAT/PMT CRC32, PES lengths/timestamps and bounds; malformed or truncated inputs return typed decode/unsupported errors.",
                "limits": {"max_input_bytes": 268435456, "max_output_bytes": 1073741824, "max_packets": 6000000, "max_pes_bytes": 67108864, "max_payload_bytes": 268435456, "max_audio_frames": 1000000, "video_codecs": ["h264", "hevc"], "audio_codecs": ["aac", "heaac"]}
            },
            {
                "name": "flv",
                "container_format": "flv",
                "kind": "video",
                "extensions": ["flv"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Flash Video (FLV version 1) mux/demux: strict header (signature FLV, version 1, audio/video flags, data offset 9, PreviousTagSize0 0), audio/video/script tags with 24-bit sizes, 24-bit plus extended 32-bit timestamps, stream id 0 and exact PreviousTagSize validation; optional deterministic AMF0 onMetaData script metadata (duration, width, height, framerate, videocodecid, videodatarate, audiosamplerate, audiosamplesize, stereo, audiocodecid, audiodatarate, filesize); AVC/H.264 codec id 7 with AVCPacketType 0 avcC sequence header, one 4-byte length-prefixed AVCC access unit per video tag (AVCPacketType 1), and AVCPacketType 2 end-of-sequence; AAC codec id 10 with AACPacketType 0 AudioSpecificConfig and raw AAC-LC or HE-AAC v1 access units (AACPacketType 1). Encode via codec h264 <png-dir> <out.flv> with optional AAC-LC or HE-AAC v1 audio (--audio-codec aac|heaac, --audio-bitrate; pcm rejected for .flv). Decode via codec frames <in.flv> [--audio WAV], decode_flv/decode_flv_audio, codec probe, codec convert audio extraction, and .flv scene/timeline video assets (asset kind video_flv). Demux rejects malformed/truncated tags, PreviousTagSize mismatches, unsupported codecs/tags/packet types, non-zero AVC composition time, encrypted metadata, non-AVCC/AAC codecs and bounds violations with typed errors. Honest limits: H.264 Constrained Baseline 8-bit only, AAC-LC (1-6 channels) or HE-AAC v1 (mono/stereo), no VP6/VP8/VP9/AV1/Sorenson, no MP3/Nellymoser/Speex, no script editing beyond deterministic onMetaData write/read-skip, no subtitles/encryption, and not a render output.",
                "limits": {"max_input_bytes": 536870912, "max_output_bytes": 268435456, "max_tags": 1000000, "max_tag_bytes": 16777215, "max_video_frames": 100000, "max_audio_frames": 1000000, "max_timestamp_ms": 604800000, "video_codecs": ["h264"], "audio_codecs": ["aac", "heaac"]}
            },
            {
                "name": "prores-mov",
                "container_format": "prores",
                "kind": "video",
                "extensions": ["mov"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust ProRes in a bounded QuickTime MOV: one ProRes video track plus optional PCM16 little-endian audio track (soun handler; sowt version 0 up to 65535 Hz or lpcm version 2 up to 192000 Hz; 1-8 channels at 8000..=192000 Hz; interleaved PCM16 with fixed stsz sample size 2*channels bytes, stts/stsc/stco sample tables, no edit lists). Profiles proxy/lt/standard/422/422hq/4444/4444xq; 4:2:2 10-bit opaque for 422 profiles, 4:4:4 10-bit with alpha for 4444/4444XQ; deterministic. Supported as render .mov output using the 422hq profile (optional --audio PCM16 WAV with --audio-codec pcm/auto; other audio codecs rejected), codec prores --audio, codec frames --audio PCM extraction, codec convert audio extraction, audio analyze, timeline audio, and scene Video/timeline .mov assets. Probe reports has_audio, audio_codec pcm, audio_sample_rate, audio_channels, audio_bits_per_sample 16, audio_sample_frames, audio_duration_ms, and duration_ms max(video,audio). Honest limits: PCM16 little-endian only (no AAC/ALAC/other compressed or encrypted audio), at most one video and one audio track, no edit lists, and audio beyond 100000 frames is supported while video stays capped at 100000 frames.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_bytes": 1073741824, "max_audio_bytes": 268435456, "max_audio_frames": 64000000, "audio_sample_rates": "8000..=192000", "audio_channels": "1..=8", "audio_codecs": ["pcm"], "max_decoded_bytes": 8589934592u64, "max_boxes": 100000, "max_entries": 1000000, "profiles": ["proxy", "lt", "standard", "422", "422hq", "4444", "4444xq"]}
            },
            {
                "name": "dnx-mov",
                "container_format": "dnx",
                "kind": "video",
                "extensions": ["mov"],
                "encode": true,
                "decode": true,
                "notes": "Avid DNxHD/DNxHR (VC-3 / SMPTE ST 2019-1) in a bounded QuickTime MOV via filmcraft-dnx 0.9.0 (default-features=false, single-threaded deterministic): encode profiles lb/sq/hq (8-bit 4:2:2), hqx (10-bit 4:2:2), and 444 (10-bit 4:4:4 RGB) written with AVdn sample entries plus optional PCM16 little-endian audio (soun handler; sowt version 0 up to 65535 Hz or lpcm version 2 up to 192000 Hz; 1-8 channels at 8000..=192000 Hz; interleaved PCM16 with fixed stsz sample size 2*channels bytes, stts/stsc/stco sample tables, no edit lists). Decode accepts AVdn and AVdh sample entries and all filmcraft-dnx DNxHD CIDs 1235..=1260 and DNxHR CIDs 1270..=1274: 8/10/12-bit 4:2:0/4:2:2/4:4:4, YCbCr and RGB, field-coded interlaced samples (full height lines*2), and alpha, converted to straight-alpha RGBA8 with BT.709, BT.2020 NCL/CL matrices (out-of-band defaults to BT.709). Probe reports container_format dnx, video_codec dnxhd for DNxHD CIDs 1235..=1260, dnxhr for DNxHR CIDs 1270..=1274 (dnx fallback), width/height/frame_rate/frame_count/duration_ms, and has_audio/audio_codec pcm/audio metadata. Encode via codec dnx --profile lb|sq|hq|hqx|444 (default hq, optional --audio PCM16 WAV with --audio-codec pcm/auto; other audio codecs and --audio-bitrate rejected); decode via codec frames, codec probe, codec convert audio extraction, audio analyze/timeline audio, and scene/timeline .mov video assets. 4:2:2 profiles require an even width; 444 accepts any width; CBR samples are validated for exact size, VBR/interlaced encode is not supported, and alpha is ignored on encode (opaque). Honest limits: PCM16 little-endian audio only, at most one video and one audio track, no edit lists, no field-coded encode.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_bytes": 1073741824, "max_audio_bytes": 268435456, "max_audio_frames": 64000000, "audio_sample_rates": "8000..=192000", "audio_channels": "1..=8", "audio_codecs": ["pcm"], "max_decoded_bytes": 8589934592u64, "max_boxes": 100000, "max_entries": 1000000, "profiles": ["lb", "sq", "hq", "hqx", "444"]}
            },
            {
                "name": "mxf",
                "container_format": "mxf",
                "kind": "video",
                "extensions": ["mxf"],
                "encode": true,
                "decode": true,
                "codecs": ["vc3", "dnxhd", "dnxhr", "pcm"],
                "notes": "SMPTE ST 377-1 MXF via filmcraft-mxf 0.9.0 (default-features=false, single-threaded deterministic): OP1a (frame-wrapped) encode of one VC-3 (DNxHD/DNxHR; SMPTE ST 2019-1) picture track with optional Broadcast Wave PCM16 audio (1-8 channels, 8000..=192000 Hz, <=64000000 sample frames, <=256 MiB PCM), and OP-Atom (single-essence clip-wrapped VC-3 picture, no audio). Encode profiles lb/sq/hq (8-bit 4:2:2), hqx (10-bit 4:2:2), 444 (10-bit 4:4:4 RGB); deterministic package IDs/timecode/metadata (content-derived seed, zeroed modification timestamp). Decode accepts frame-wrapped OP1a and clip-wrapped OP-Atom VC-3 picture tracks (DNxHD CIDs 1235..=1260, DNxHR CIDs 1270..=1274; 8/10/12-bit 4:2:0/4:2:2/4:4:4, RGB/YCbCr, interlaced, alpha) to straight-alpha RGBA8 in presentation order, and PCM (wave) or AES3 (ST 331)/ST 301 sound tracks to interleaved PCM16 (AudioBuffer conventions). Probe reports container_format mxf, video_codec dnxhd for DNxHD CIDs 1235..=1260 or dnxhr for DNxHR CIDs 1270..=1274, width/height, rational frame_rate, frame_count, duration_ms max(video,audio), has_video/has_audio, and video/audio metadata. Unsupported picture/sound essence (non-VC-3 video, non-PCM sound, multiple picture or sound tracks with essence) returns typed unsupported; malformed/truncated/cyclic/overlapping index or sample data returns typed decode. Honest limits: PCM16 Broadcast Wave audio only, no OP-Atom audio, no multi-track editorial OP1a muxing, no AS-11/encryption/extra KLV payload support, and .mxf is not a render output extension.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_bytes": 1073741824, "max_audio_bytes": 268435456, "max_audio_frames": 64000000, "audio_sample_rates": "8000..=192000", "audio_channels": "1..=8", "audio_codecs": ["pcm"], "max_decoded_bytes": 8589934592u64, "patterns": ["op1a", "op-atom"], "profiles": ["lb", "sq", "hq", "hqx", "444"], "codecs": ["vc3", "dnxhd", "dnxhr", "pcm16"]}
            },
            {
                "name": "apv",
                "container_format": "apv",
                "kind": "video",
                "extensions": ["apv"],
                "encode": true,
                "decode": true,
                "codecs": ["apv"],
                "notes": "Raw APV (Advanced Professional Video, RFC 9924) via filmcraft-apv 0.9.0 (default-features=false, single-threaded deterministic): 32-bit big-endian au_size-prefixed Access Units starting with the 'aPv1' signature per Appendix A, or a single direct 'aPv1' Access Unit. Encode via codec apv <png-dir> <out.apv> --profile 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 (default 422-10; profile aliases such as APV 444-10, p422-10, and numeric profile_idc accepted) with optional --qp fixed quantizer via Encoder::encode_raw_au; 4:2:2 profiles require an even width, 4444 profiles carry straight alpha, non-alpha profiles ignore alpha, and 400-10 encodes monochrome luma. --fps and audio flags are rejected with invalid_argument. Decode validates bounded Access Unit/PBU structure, profile/chroma/depth conformance, dimensions, frame count and decoded RGBA budget, then converts to straight-alpha RGBA8 with BT.709/BT.2020 (matrix 9) limited/full-range handling. Probe reports container_format apv, video_codec apv, width/height, frame_rate null, frame_count (Access Unit count), has_video true, has_audio false. Supported via codec probe/frames/capabilities, scene/timeline .apv assets (asset kind video_apv), and native reference video decode; codec convert rejects APV as video-only. Honest limits: one frame per Access Unit, no container muxing, no audio, no frame rate metadata, no interlaced/field-coded encode, malformed/truncated/trailing input returns typed decode, unsupported profile/dimensions/limits return typed unsupported, and .apv is not a render output extension.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_bytes": 1073741824, "max_pbus_per_au": 4096, "max_decoded_bytes": 8589934592u64, "profiles": ["422-10", "422-12", "444-10", "444-12", "4444-10", "4444-12", "400-10"]}
            },
            {
                "name": "mpeg2-video",
                "container_format": "mpeg2video",
                "kind": "video",
                "extensions": ["m2v", "mpv"],
                "encode": false,
                "decode": true,
                "codecs": ["mpeg2video"],
                "notes": "Raw MPEG-2 video (ITU-T H.262 | ISO/IEC 13818-2) elementary stream decode-only v1 via filmcraft-mpeg2v 0.9.0 (default-features=false, single-threaded deterministic): start-code validated sequence headers with sequence/display extensions (not extension-based detection), 4:2:0 and 4:2:2 chroma, progressive and interlaced frame/field pictures, field-pair weaving, B-frame display order, repeat_first_field metadata without frame duplication, and quantiser matrix extensions. Decode converts all pictures in display order to opaque straight RGBA8 using limited-range integer BT.601/BT.709 conversion (MPEG-2 matrix_coefficients 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at >=720 lines and BT.601 below; MPEG-1 always BT.601), nearest-neighbour 4:2:0/4:2:2 chroma upsampling, and coded-size cropping for odd dimensions. Probe reports container_format mpeg2video, video_codec mpeg2video, width/height, rational frame_rate (including frame_rate_extension), frame_count (coded access units), duration_ms, has_video true, has_audio false. Supported via codec probe/frames (no audio), scene/timeline .m2v/.mpv video assets (asset kind video_mpeg2), and native reference video decode; codec convert and audio analyze reject it as video-only. Honest limits: decode-only (no encoder), raw video-only elementary stream, no container muxing, no audio, 4:4:4 chroma unsupported (typed unsupported), malformed/truncated/corrupt input typed decode, dimensions/frame-count/RGBA budget limits typed unsupported, and .m2v/.mpv is not a render output extension.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "decode_only": true}
            },
            {
                "name": "mpeg1-video",
                "container_format": "mpeg1video",
                "kind": "video",
                "extensions": ["m1v", "mpv"],
                "encode": false,
                "decode": true,
                "codecs": ["mpeg1video"],
                "notes": "Raw MPEG-1 video (ISO/IEC 11172-2) elementary stream decode-only v1 via filmcraft-mpeg2v 0.9.0 (default-features=false, single-threaded deterministic): start-code validated sequence headers without sequence extension, 4:2:0 chroma, I/P/B/D pictures in display order, and MPEG-1 pel-aspect/frame-rate signalling. Decode converts all pictures in display order to opaque straight RGBA8 using limited-range integer BT.601 conversion, nearest-neighbour 4:2:0 chroma upsampling, and coded-size cropping for odd dimensions. Probe reports container_format mpeg1video, video_codec mpeg1video, width/height, rational frame_rate, frame_count (coded access units), duration_ms, has_video true, has_audio false. An MPEG-2 elementary stream detected by a sequence extension is reported as mpeg2video instead. Supported via codec probe/frames (no audio), scene/timeline .m1v/.mpv video assets (asset kind video_mpeg1), and native reference video decode; codec convert and audio analyze reject it as video-only. Honest limits: decode-only (no encoder), raw video-only elementary stream, no container muxing, no audio, malformed/truncated/corrupt input typed decode, dimensions/frame-count/RGBA budget limits typed unsupported, and .m1v/.mpv is not a render output extension.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_pixels_per_frame": 67108864, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "decode_only": true}
            },
            {
                "name": "ogg-theora",
                "container_format": "ogg-theora",
                "kind": "video",
                "extensions": ["ogv"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust Ogg Theora .ogv encode/decode with bounded Ogg muxer/demuxer, fixed serial, 8-bit 4:2:0 opaque encode and 4:2:0 decode only; keyint 30; deterministic. Supported as silent render .ogv output and as scene Video/timeline .ogv assets.",
                "limits": {"max_frames": 100000, "max_side": 16384, "max_bytes": 1073741824, "max_decoded_bytes": 8589934592u64, "max_pages": 2000000, "max_packets": 100064, "quality": "1..=100"}
            },
            {
                "name": "heaac-adts",
                "container_format": "aac-adts",
                "kind": "audio",
                "extensions": ["aac"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust HE-AAC v1 (AAC-LC core + implicit SBR) ADTS encode/decode, mono/stereo, SBR output rates 16-96 kHz, target bitrate 8..=192 kbps (CLI default 96); decode returns all SBR frames without gapless trim; deterministic. Not an engine asset extension.",
                "limits": {"max_coded_bytes": 268435456, "max_pcm_samples": 64000000, "max_frames": 1000000, "channels": "mono/stereo", "sample_rates": "SBR 16000..=96000", "bitrate_kbps": "8..=192"}
            },
            {
                "name": "heaac-m4a",
                "container_format": "mp4",
                "kind": "audio",
                "extensions": ["m4a"],
                "encode": true,
                "decode": true,
                "notes": "Pure-Rust HE-AAC v1 (AAC-LC core + explicit hierarchical SBR AudioSpecificConfig AOT 5 in mp4a/esds) audio-only ISO BMFF M4A encode/decode, mono/stereo, SBR output rates 16-96 kHz subject to the oxideav SBR band tables (unsupported configurations return typed unsupported), target bitrate 8..=192 kbps (CLI default 96); audio track has no gapless edit list (decoded PCM includes encoder priming/flush frames); deterministic. Probe reports audio_profile heaac_v1/aac_lc; decode of mp4a tracks uses oxideav-aac raw data block decoding and also accepts AAC-LC; HE-AAC v2/PS encoding is not implemented.",
                "limits": {"max_coded_bytes": 268435456, "max_pcm_samples": 64000000, "max_frames": 1000000, "channels": "mono/stereo", "sample_rates": "SBR 16000..=96000", "bitrate_kbps": "8..=192"}
            }
        ],
        "render_outputs": ["png", "mp4", "webm", "mkv", "gif", "webp", "jpg", "jpeg", "mov", "ogv", "ivf", "hevc"],
        "limits": {
            "cli_media_bytes": 2_147_483_648u64,
            "codec_input_bytes": 268435456,
            "max_gif_frames": 4096,
            "max_webp_animation_frames": 4096,
            "max_video_frames": 100000,
            "max_video_side": 16384,
            "max_decoded_video_bytes": 8_589_345_792u64,
            "max_audio_pcm_samples": 64000000,
            "max_flac_pcm_samples": 32000000,
            "max_ogg_duration_seconds": 3600
        },
        "hardware_acceleration": hardware,
        "notes": [
            "All codec primitives are pure Rust (rav1d AV1 decode isolated FFI adapter only), deterministic, offline-first, and bounded; malformed input returns typed errors.",
            "Render output format is selected by extension: .png (one frame), .jpg/.jpeg (JPEG still, one frame), .mp4 (H.264 by default, HEVC with --video-codec hevc, or AV1 with --video-codec av1; AAC-LC, HE-AAC v1 with --audio-codec heaac, or no audio), .webm (VP9 by default or AV1 with --video-codec av1, with optional Opus audio), .mkv (Matroska; H.264 by default or HEVC/AV1/VP9 with --video-codec h264|hevc|av1|vp9, with optional AAC-LC/HE-AAC v1/Opus/FLAC audio via --audio-codec), .mov (ProRes 422 HQ with optional PCM16 WAV audio via --audio and --audio-codec auto/pcm; other audio codecs and --audio-bitrate rejected), .ogv (silent Ogg Theora), .ivf (silent VP8 by default or AV1 with --video-codec av1), .hevc (silent HEVC Annex-B), .gif (animated, silent, loop forever), .webp (lossless still, one frame).",
            "Multi-frame GIF/WebP image assets store all frames/timing and animate deterministically in image nodes and timeline image clips; Ogg Opus/Vorbis/FLAC audio is accepted in timeline mixing, audio analyze, and asset imports; audio analyze also accepts extended FLAC, HE-AAC ADTS/M4A/MP4, and ProRes MOV PCM16 audio.",
            "ProRes MOV (.mov) carries optional PCM16 little-endian audio (sowt version 0 or lpcm version 2 above 65535 Hz; 1-8 channels, 8000..=192000 Hz, <=64000000 sample frames, <=256 MiB PCM) on one soun track with no edit lists; codec prores --audio, codec frames --audio, codec convert audio extraction, audio analyze, timeline audio, and render .mov --audio use it. Compressed/encrypted audio entries, multiple audio tracks, multiple video tracks, and non-ProRes video tracks are rejected with typed errors; existing silent ProRes MOV outputs remain silent when no audio is supplied.",
            "DNx MOV (.mov, container_format dnx) is written by codec dnx <png-dir> <out.mov> --profile lb|sq|hq|hqx|444 (default hq) with optional PCM16 WAV audio (--audio-codec pcm/auto; other codecs and --audio-bitrate rejected) using AVdn sample entries; decoding accepts AVdn/AVdh DNxHD/DNxHR CIDs 1235..=1260 and 1270..=1274 (8/10/12-bit 4:2:0/4:2:2/4:4:4, RGB/YCbCr, interlaced, alpha) via codec frames, codec probe, codec convert audio extraction, audio analyze/timeline audio, scene/timeline .mov video assets, and native reference video decode. Probe video_codec is dnxhd for DNxHD CIDs 1235..=1260, dnxhr for DNxHR CIDs 1270..=1274, or dnx otherwise. Render .mov output remains ProRes 422 HQ; DNx encode is available through codec dnx.",
            "MXF (.mxf, container_format mxf) is written by codec mxf <png-dir> <out.mxf> --profile lb|sq|hq|hqx|444 (default hq) --fps RATE with optional PCM16 WAV audio (--audio-codec pcm/auto; other codecs and --audio-bitrate rejected) as frame-wrapped OP1a, or --op-atom for a single-essence clip-wrapped VC-3 picture file (no audio); package IDs/timecode/metadata are deterministic. Decoding accepts OP1a and OP-Atom frame/clip-wrapped VC-3 (DNxHD/DNxHR) picture tracks and PCM wave/AES3 (ST 331) sound tracks (1-8 channels, 8000..=192000 Hz, <=64000000 sample frames, <=256 MiB PCM) via codec frames (video PNGs and --audio WAV), codec probe (format mxf, video_codec dnxhd/dnxhr), codec convert audio extraction, audio analyze/timeline audio, scene/timeline .mxf video assets (asset kind video_mxf), and native reference video decode. Unsupported picture/sound essence returns typed unsupported; malformed/truncated/cyclic/overlapping KLV/index/sample data returns typed decode; MXF is not a render output extension.",
            "APV (.apv, container_format apv) is raw Advanced Professional Video (RFC 9924) via filmcraft-apv 0.9.0 (default-features=false, single-threaded deterministic): codec apv <png-dir> <out.apv> --profile 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 (default 422-10; aliases accepted) with optional --qp fixed quantizer emits the selected profile deterministically through encode_raw_au as 32-bit big-endian au_size-prefixed Access Units; --fps and audio flags are rejected with invalid_argument. Decoding accepts au_size-prefixed sequences or a single direct 'aPv1' Access Unit, validates bounded PBU/AU structure, profile conformance, dimensions, frame count and decoded RGBA budget, and outputs straight-alpha RGBA8 with BT.709/BT.2020 limited/full-range handling via codec frames, codec probe (format apv, video_codec apv, frame_rate null), scene/timeline .apv video assets (asset kind video_apv), and native reference video decode; codec convert rejects APV as video-only. Honest limits: one frame per Access Unit, no container muxing, no audio, no frame rate metadata, no interlaced encode, malformed/truncated/trailing input returns typed decode, unsupported profile/dimensions/limits return typed unsupported, and APV is not a render output extension.",
            "Raw MPEG-2 video (.m2v/.mpv, container_format mpeg2video) and MPEG-1 video (.m1v/.mpv, container_format mpeg1video) are decode-only v1 elementary streams via filmcraft-mpeg2v 0.9.0 (default-features=false, single-threaded deterministic), detected by start-code validation of sequence headers (MPEG-2 iff a sequence extension follows; not by file extension), supporting 4:2:0 and 4:2:2 chroma, progressive/interlaced frame and field pictures, B-frame display order, odd dimensions, and rational frame rates; decoding emits straight opaque RGBA8 with limited-range integer BT.601/BT.709 conversion (MPEG-2 matrix_coefficients 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at >=720 lines and BT.601 below; MPEG-1 always BT.601), nearest-neighbour chroma upsampling, no frame duplication for repeat_first_field, and coded-size cropping. codec probe reports format/container mpeg2video or mpeg1video and video_codec mpeg2video/mpeg1video with width/height/frame_rate/frame_count/duration_ms; codec frames writes deterministic PNGs (no audio); scene/timeline .m2v/.mpv/.m1v assets use asset kind video_mpeg2/video_mpeg1 and native reference video decode works without FFmpeg; codec convert, audio analyze, and codec frames --audio reject them as video-only. Bounded to 1 GiB input, 16,384 side, 64M pixels/frame, 100,000 frames, and 8 GiB decoded RGBA; 4:4:4 chroma, oversized dimensions/frame counts, and the RGBA budget return typed unsupported, malformed/truncated/corrupt slices return typed decode, there is no MPEG encoder or container muxing, and raw MPEG video is not a render output extension.",
            "HE-AAC v1 M4A/MP4 uses an explicit hierarchical SBR AudioSpecificConfig (AOT 5) in mp4a/esds and carries decoded encoder priming/flush frames without an edit-list trim; HE-AAC v2/PS and Vorbis >2-channel encoding remain unsupported.",
            "Raw AC-3 (.ac3, bsid 8..=10) and E-AC-3 (.ec3, bsid 11..=16) are decode-only v1 inputs: probe reports container/format ac3/eac3 and audio_codec ac3/eac3; codec convert decodes them to WAV/FLAC/AIFF/AIFC/CAF/MP3/Ogg/HE-AAC/M4A targets through the raw audio path (target encoder constraints apply) but rejects .ac3/.ec3 outputs with a typed decode-only error; audio analyze/master/effect and timeline/editor asset imports accept them (asset kinds audio_ac3/audio_eac3); codec frames rejects them as audio-only. E-AC-3 decodes only independent primary substream 0 (dependent substreams and further programs are skipped, so 7.1 decodes as 5.1); adaptive hybrid transform and enhanced coupling are unsupported.",
            "Raw WavPack (.wv, block version 0x402..=0x410) is decode-only lossless v1: probe reports container/format wavpack and audio_codec wavpack; codec convert decodes mono/stereo 16/24/32-bit PCM and 32-bit float streams to WAV/FLAC/AIFF/AIFC/CAF/MP3/Ogg/HE-AAC/M4A targets through the raw audio path (target encoder constraints apply) but rejects .wv outputs with a typed decode-only error; audio analyze/master/effect and timeline/editor asset imports accept it (asset kind audio_wavpack); codec frames rejects it as audio-only. Hybrid/lossy streams, DSD, .wvc/correction data, >2 channels, pre-4.0 block versions, 8-bit/non-32-bit float formats, malformed/truncated/overrun/no-audio-block/trailing-data input, and limits return typed unsupported/decode errors; no encoder.",
            "CAF (.caf) provides lpcm integer/float audio; WAV decode accepts IEEE float tag 3, WAVE_FORMAT_EXTENSIBLE (PCM/float GUID, validated channel mask), and RF64/ds64 bounded to 256 MiB; CLI codec convert .wav remains PCM16 and .caf preserves decoded integer PCM bit depth.",
            "Raw H.264 Annex-B (.h264) is written by codec h264 when the output extension is .h264 with audio flags rejected, decoded by codec frames, labeled h264 by codec probe, and accepted as scene/timeline video assets; its SPS VUI timing reports rational fps when present and odd dimensions use SEI NINOCUT-H264DIM1.",
            "MPEG-TS (.ts) is written by codec h264/hevc with a .ts output (optional --audio WAV and --audio-codec aac|heaac for ADTS AAC-LC/HE-AAC v1; pcm is rejected for .ts), decoded by codec frames (video to PNG, --audio WAV extracts audio) and codec probe (format mpegts), accepted as an audio source by codec convert, and accepted as scene/timeline .ts video assets (asset kind video_mpegts); 188-byte transport packets only (BDAV .m2ts 192-byte packets remain unsupported).",
            "FLV (.flv) is written by codec h264 with a .flv output (optional --audio WAV and --audio-codec aac|heaac for raw AAC-LC/HE-AAC v1; pcm is rejected for .flv), writes deterministic onMetaData script metadata, decoded by codec frames (video to PNG, --audio WAV extracts audio) and codec probe (format flv), accepted as an audio source by codec convert, and accepted as scene/timeline .flv video assets (asset kind video_flv); H.264 Constrained Baseline 8-bit and AAC-LC/HE-AAC v1 only (no VP6/VP8/VP9/AV1/Sorenson/MP3/Nellymoser/Speex), no script-tag editing beyond deterministic onMetaData write/read-skip, no subtitles/encryption, and FLV is not a render output.",
            "Matroska (.mkv) is written by codec mkv --video-codec h264|hevc|av1|vp9 with optional --audio WAV --audio-codec aac|heaac|opus|flac (also codec h264/hevc/av1 with .mkv output), decoded by codec frames/--audio, codec probe (format matroska; video_codec h264/hevc/av1/vp9; audio_codec aac/heaac/opus/flac), codec convert audio extraction, scene/timeline .mkv video assets (asset kind video_mkv), and render .mkv --video-codec h264|hevc|av1|vp9 --audio-codec aac|heaac|opus|flac; lacing, subtitles/other tracks, ContentEncodings/encryption, multiple video/audio tracks, unknown codecs (DTS etc), and unsupported codec profiles return typed errors; AAC-LC MKV has no gapless edit-list trim; FLAC uses the PCM16 mono/stereo 8-96 kHz wrapper profile; no SeekHead/Cues/Tags are written.",
            "TGA (.tga) is decoded from uncompressed/RLE true-color, grayscale, and color-mapped streams with all four origins; encoding writes deterministic uncompressed top-left 24-bit BGR for opaque frames or 32-bit BGRA preserving alpha for non-opaque frames. ICO (.ico) and CUR (.cur, type 2 with hotspot x/y validated inside entry bounds and ignored for selection/rendering; CLI --hotspot x,y default 0,0) select one embedded PNG or uncompressed BMP DIB entry deterministically (largest area, highest bit depth, lowest index) and encode a single PNG-compressed RGBA8 entry with sides 1..=256 (CUR stores the validated hotspot in the directory entry). XBM (.xbm) decodes strict C text bitmaps (width/height/hotspot defines, hex/octal/decimal bytes, MSB-first padded rows; 1 = opaque black, 0 = transparent) and encodes bit 1 for alpha >= 128; XPM (.xpm) decodes strict XPM3 string arrays (#RGB/#RRGGBB/#RRGGBBAA/None/background, 1-4 char symbols, c/m/s/g/g4 keys) and encodes deterministic lossless #rrggbb/#rrggbbaa XPM3 with at most 65,536 colors. PCX (.pcx) decodes ZSoft PCX versions 0/2/3/4/5 with inclusive xmin/ymin/xmax/ymax bounds, encoding 0 raw or 1 strict per-plane-row byte-run RLE (0xC0 count/escape, counts 1..=63), bits_per_pixel 1/2/4/8, and planes 1..=4 to straight-alpha RGBA8: 1/2/4-bit indexed 16-color (bpp*planes <= 4, header RGB palette, plane 0 = least significant index bit, MSB-first rows with ignored padding), 8-bit 1-plane 256-color indexed (exact trailing 0x0C + 768-byte VGA palette), 8-bit 3-plane RGB (opaque), and 8-bit 4-plane straight RGBA; malformed headers, truncated/overrun RLE, missing/bad/truncated/extra VGA palettes, and trailing bytes are typed decode, while bpp>8/planes>4, unsupported layouts (8-bit 2 planes or low-bitplane >4 index bits), and limits are typed unsupported. Deterministic encode writes PCX v5 24-bit RGB RLE (3 planes, 8 bpp, even-rounded bytes_per_line zero padding, escaped >=0xC0/runs, alpha dropped opaque). Probe reports container/format/video_codec pcx, image_bits_per_channel, image_channels (1 indexed/3 rgb/4 rgba), image_color_type (indexed/rgb/rgba), and image_compression (raw/rle); bounds 16,384 side, 64 Mi pixels, 256 MiB input/output/working scanline data; engine assets report image_pcx. PICT (.pict/.pct) decodes Apple QuickDraw v1/v2 streams from 512-byte-padded, 4-byte PICT-prefixed, or trimmed records with big-endian picture frames, version stanzas (v2 0xFFFE/0xFFFF HeaderOp, v1 11 01 and padded form), NOP/Clip/Version/HeaderOp/Short+LongComment/EndOfPicture and BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn opcodes: 1-bit BitMap, indexed 1/2/4/8-bit PixMaps with value/position ColorTables, and DirectBits 16/24/32-bit packTypes 0-4 (raw RGB555, XRGB/ARGB, 24-bit RGB, PackBits16, planar PackBits RGB/ARGB) rasterized onto a white RGBA8 canvas with region/clip masks, srcRect crop, and dstRect placement, rejecting malformed PackBits/regions/rowBytes/trailing data as typed decode and unsupported opcodes/layouts as typed unsupported; deterministic encode writes 512-byte-padded PICT v2 with 72 dpi HeaderOp and DirectBitsRect packType 4 planar PackBits RGB dropping alpha opaque (width limited to 4095 by 14-bit rowBytes); probe reports container/format/video_codec pict with image_bits_per_channel/channels/color_type/compression; engine assets report image_pict.",
            "PNG supports RGBA8 stills/sequences and bounded 16-bit APIs (Png16Frame/decode_png16/encode_png16 raw straight-alpha sRGB-encoded RGBA16; decode_png_hdr/encode_png_hdr linear HdrFrame via sRGB EOTF/OETF with linear RGB clamped to [0,1], highlights clip, linear alpha without premultiplication; embedded iCCP/sRGB/gAMA/cHRM profiles ignored). 16-bit PNG decode accepts 16-bit grayscale/grayscale_alpha/rgb/rgba (interlaced or not) and rejects 1/2/4/8-bit/indexed typed unsupported; encode_png16 writes deterministic 16-bit RGBA. codec probe adds image_bits_per_channel/image_color_type; codec convert .png --bit-depth 8|16 preserves 16-bit PNG inputs, upsamples 8-bit sRGB by v*257, and clamp+OETF-converts EXR/HDR; codec frames and engine PNG assets normalize 16-bit PNG to RGBA8 (high byte); bounds 16,384 side, 64 Mi pixels, 256 MiB input/output, 64 MiB png intermediate buffers, RGBA16 <=33,554,432 px, linear HdrFrame <=16,777,216 px; APNG remains RGBA8.",
            "DDS (.dds) decodes legacy uncompressed bitmask formats (A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8, 24-bit RGB, 16-bit R5G6B5/A1R5G5B5/A4R4G4B4, generic contiguous masks, L8, A8 with A mask 0xFF or all-zero masks), DXT1/BC1, DXT3/BC2, DXT5/BC3, ATI1/BC4U (BC4 UNORM R only), ATI2/BC5U, and DX10 formats (R8G8B8A8/B8G8R8A8/B8G8R8X8 UNORM/SRGB, BC1/BC2/BC3 UNORM/SRGB, BC4_UNORM 80, BC5_UNORM 83, BC6H_UF16 95, BC6H_SF16 96, BC7_UNORM 98, BC7_UNORM_SRGB 99; DX10 OPAQUE forces output alpha 255 for uncompressed and BC1/BC2/BC3/BC7 blocks), decoding only the top-level mip with strict block bounds and odd-dimension crop; cubemaps, volume/array textures, signed BC4S/BC4_SNORM/BC5_SNORM, unsupported FourCC/DXGI formats (BC4_SNORM/BC5_SNORM/YUV/luminance-alpha), and premultiplied alpha are typed unsupported; encode writes deterministic uncompressed A8R8G8B8 32-bit BGRA preserving straight alpha; probe reports video_bits_per_pixel, video_pixel_format, and image_compression (raw/bc1/bc2/bc3/bc4/bc5/bc6h/bc7).",
            "KTX2 (.ktx2) decodes supercompressionScheme 0 2D single-face 8-bit uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB vkFormat values (9/16/23/29/30/36/37/43/44/50) and block-compressed BC1_RGB/BC1_RGBA/BC3/BC4/BC5/BC6H/BC7 UNORM/SRGB (131/132/133/134/137/138/139/141/143/144/145/146) and ETC2_R8G8B8/ETC2_R8G8B8A8 ETC2 UNORM/SRGB (147/148/151/152, ETC1 individual/differential plus ETC2 T/H/planar and EAC alpha, straight alpha) with typeSize 1, validated header/level index/KVD/DFD basic block (RGBSDA, BC1A/BC3/BC4/BC5/BC6H/BC7, or ETC2 color model, 1x1x1x1 or 4x4x1 blocks, 8/64/128-bit samples, level dimensions max(1, base >> level) with exact uncompressed texel sizes or block-aligned compressed sizes ceil(w/4)*ceil(h/4)*block_bytes), straight alpha, and level 0 output only (trailing mips validated then ignored); partial blocks crop odd/non-multiple-of-4 dimensions; SRGB formats require DFD transfer SRGB and linear alpha samples where an alpha sample exists; BasisLZ/Zstandard/ZLIB and other supercompression, VK_FORMAT_UNDEFINED, unsupported vkFormat values (including BC2/BC4_SNORM/BC5_SNORM/ETC2_R8G8B8A1 punchthrough 149/150/EAC_R11 153/154/EAC_R11G11 155/156/ASTC), premultiplied alpha, 1D/3D/array/cubemap textures are typed unsupported; encode writes deterministic uncompressed VK_FORMAT_R8G8B8A8_UNORM (37) with a minimal 92-byte basic DFD, no KVD/SGD, and top mip only; probe reports image_vk_format, image_type_size, image_mip_levels, video_bits_per_pixel, video_pixel_format (for example R8G8B8A8_UNORM, BC6H_UFLOAT, BC7_SRGB, or ETC2_R8G8B8_UNORM), and image_compression (raw/bc1/bc3/bc4/bc5/bc6h/bc7/etc2/etc2a).",
            "Radiance HDR (.hdr/.pic) decodes RGBE/XYZE headers, new-style RLE and old-style/raw scanlines, and all signed X/Y resolution orders to linear f32 RGBA/RGBA8; encode writes deterministic RGBE RLE/raw. ICNS (.icns) decodes modern PNG entries and legacy ARGB/RGB RLE entries with masks using largest-area/highest-depth/lowest-index selection and encodes deterministic single-entry PNG-bearing icons for square sides 16..=1024.",
            "AVIF (.avif) decodes single-still av01 primary items with optional monochrome alpha auxiliary items using the pure-Rust rav1d adapter and 8-bit 4:2:0 BT.709/BT.601 limited/full colr handling (default BT.709 limited); encode writes deterministic still AVIF files from RGBA8 with rav1e still-picture AV1 (color plus optional full-range alpha) and a minimal ISO BMFF muxer. Animated avis sequences/tracks, 10/12-bit, HDR transfer/primaries, other chroma layouts, monochrome primary images, derived/overlay/grid items, and external/idat item storage return typed unsupported errors; HEIF/HEIC brands are handled by the separate heif codec entry; files stay bounded to 16,384 side, 64 Mi pixels, and 256 MiB input/output.",
            "HEIF/HEIC (.heic/.heif) decodes single-still hvc1/hev1 primary items (8-bit 4:2:0 Main HEVC, hvcC + item extents, ispe, optional pixi/colr nclx BT.709/BT.601 limited/full default BT.709 limited) through the pure-Rust HEVC decoder; encode writes deterministic opaque heic/mif1 HEIF files from RGBA8 via the existing HEVC encoder and build_hvcc (BT.709 limited, quality 1..=100 default 80). Non-opaque alpha and alpha auxiliary items (no monochrome HEVC), HEIF sequences/moov/avis, grid/overlay/derived items, 10-bit/HDR/multilayer, other chroma formats, ICC/prof/rICC colour, unknown essential properties, external/idat storage return typed unsupported; probe reports container/format heif, video_codec heif, image_bits_per_channel 8, video_pixel_format yuv420p; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output; not a render output or animated format.",
            "Sun Raster (.ras/.sun) decodes big-endian 32-byte headers (magic 0x59a66a95, width/height/depth 1/8/24/32/length/type/maptype/maplength, 16-bit padded rows) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/working scanline data: types 0 RT_OLD/1 RT_STANDARD raw BGR, 2 RT_BYTE_ENCODED continuous byte-run RLE (0x80 0x00 literal 0x80, 0x80 count value repeats count+1 bytes, runs may cross rows, strict no overrun/trailing), and 3 RT_FORMAT_RGB raw RGB (24/32-bit), while TIFF/IFF/experimental/unknown types return typed unsupported; maptype 0 none (depth 1 MSB-first 0 black/1 white, depth 8 grayscale, depth 24/32 truecolor), maptype 1 equal-RGB R/G/B planes (depth 1 exact 2 entries, depth 8 1..=256 entries indexed, out-of-range index decode, truecolor colormap unsupported), maptype 2 raw/unknown unsupported, other maptypes decode. Depth 32 uses a leading ignored pad byte and opaque alpha 255; malformed/truncated/overrun/trailing input is typed decode. Deterministic encode writes RT_STANDARD type 1 24-bit BGR raw with exact length and zero odd-width padding dropping alpha. Probe reports container/format/video_codec sunraster, bits, channels, color type blackandwhite/grayscale/indexed/rgb/rgba, compression raw/rle, video_bits_per_pixel; engine assets report image_sunraster.",
            "SGI RGB (.sgi/.rgb/.bw/.rgba) decodes strict 512-byte big-endian headers (magic 474, storage 0/1, bpc 1 only with bpc=2 16-bit typed unsupported, dimension 1/2/3 validated against zsize 1..=4, colormap 0 only) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/planar working data: planar channel data stored bottom-to-top (SGI lower-left origin, no row padding) decodes to straight RGBA8 as grayscale opaque (zsize 1), grayscale+straight alpha (zsize 2 on dimension 3), RGB opaque (zsize 3), or straight RGBA (zsize 4); verbatim requires exact width*height*zsize bytes; RLE uses big-endian STARTTAB/LENGTHTAB absolute file offsets validated after the header with nonzero ranges inside the file, trailing bytes rejected, and arbitrary/shared/non-monotonic row order accepted per spec; per-row RLE packets are strict (0x00 terminator, high-bit literals 1..=127, low-bit runs 1..=127, 0x80 rejected, exact width, no truncation/overrun/trailing). Deterministic encode writes storage 0 bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top with pixmin 0/pixmax 255 and zeroed dummy/imagename/colormap, dropping alpha opaque, for .sgi/.rgb targets; .bw/.rgba are decode/asset extensions. Probe reports container/format/video_codec sgi, image_bits_per_channel 8, image_channels 1/2/3/4, image_color_type grayscale/grayscale_alpha/rgb/rgba, image_compression raw/rle, video_bits_per_pixel 8/16/24/32; engine assets report image_sgi.",
            "XWD (.xwd) decodes version 7 headers that are always big-endian (network byte order); byte_order at offset 28 selects only pixel data word/bit order (LSBFirst 0, MSBFirst 1; other values typed decode errors), header_size >= 100 within input (window name bytes ignored), bound to 16,384 side, 64 Mi pixels, 256 MiB input/output/working image data, always-big-endian XWDColor tables and exact data length no truncation/trailing. Supports ZPixmap 1/8/16/24/32-bit TrueColor mask extraction (contiguous nonzero non-overlapping masks within depth scaled to 8 bits; optional TrueColor XWDColor table up to 65,536 entries validated flags 0x07/pad 0 and ignored), 1/8-bit PseudoColor/StaticColor indexed XWDColor tables (<= 256 entries, big-endian, high-byte RGB, unique in-range pixels, flags 0x07, pad 0, colormap_entries bounded), grayscale StaticGray/GrayScale without or with a color table, XYBitmap 1-bit single plane, and XYPixmap 1-bit MSB-first planes for depth 1..=32 using Xlib xoffset/bitmap_unit (8/16/32, <= bitmap_pad)/bitmap_bit_order/byte_order unit normalization; bytes_per_line >= XCreateImage rounded stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored), bitmap_unit/pad 8/16/32, xoffset <= window_width, bits_per_rgb 1..=16, strict exact data length no truncation/trailing. DirectColor, unsupported formats/bpp/visuals, indexed/grayscale tables > 256 entries, TrueColor tables > 65,536 entries, >8-bit gray color tables typed unsupported; malformed/truncated/trailing/mask/palette/stride/unit/order errors typed decode. Output opaque RGBA8 alpha 255 (no XWD alpha); deterministic encode writes big-endian header with byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks, bytes_per_line width*4, window name NinoCut, dropping alpha opaque. Probe reports container/format/video_codec xwd, bits/channels/color_type/compression raw/video_bits_per_pixel; engine assets report image_xwd.",
            "DPX (.dpx) decodes big-endian SDPX / little-endian XPDS headers (768-byte file header, 640-byte image header at 768; V1.0/V2.0 version, generic size >= 1408, generic+industry+user bounds and image offset >= header end within input, encryption key 0/0xFFFFFFFF only, metadata/transfer/colorimetric/data-sign/reference fields ignored) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/image data. Single element (0 decode, >1 unsupported), orientation 0 only (1..=7 unsupported, >7 decode), descriptors 6 Luma, 50 RGB, 51 RGBA straight alpha, 52 ABGR mapped to RGBA; bit sizes 8/10/16; 8/16-bit packing 0 contiguous rows with header-endian samples; 10-bit packing 0 packed LSB-first 32-bit words per-row aligned, packing 1 filled Method A (3 samples/word bits 31..22/21..12/11..2, pad bits 1..0), packing 2 filled Method B (bits 29..20/19..10/9..0, pad bits 31..30); 10/16-bit round-to-nearest scaling to RGBA8 opaque alpha when absent; encoding 0 raw only (RLE 1 unsupported); element data_offset 0/0xFFFFFFFF or equal file offset; eol/eoa padding validated in exact span and ignored (0xFFFFFFFF = 0), no truncation/trailing. Deterministic encode writes big-endian SDPX V2.0 single-element 10-bit RGB packing 1 Filled Method A raw at offset 2048, generic 1664/industry 384/user 0, ditto key 1, encryption 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, words (R<<22)|(G<<12)|(B<<2) big-endian dropping alpha, exact 8-bit roundtrip. Probe reports container/format/video_codec dpx, bits/channels/color_type/compression raw/video_bits_per_pixel; engine assets report image_dpx.",
            "Cineon (.cin) decodes strict big-endian 1024-byte generic headers (magic 0x802A5FD7, image offset >= header end and within input, generic >=1024, generic+industry+user header lengths bounds-checked, metadata/channel metric-descriptor/transfer hints/chromaticity/gamma/origination/industry/user ignored safely) bounded to 16,384 side, 64 Mi pixels, 256 MiB input/output/image data: orientation 0 only, 3-channel RGB, 10-bit only, interleave 0, packing 5 (32-bit left-justified words), unsigned positive sense; three 10-bit samples per big-endian 32-bit word (R bits 31..22, G bits 21..12, B bits 11..2, bits 1..0 ignored), row payload width*4 bytes plus end-of-line padding (byte 684) and end-of-image padding (byte 688) validated in the exact input span and ignored (0xFFFFFFFF=0), no truncation/trailing; round-to-nearest (v*255+511)/1023 to opaque RGBA8 without log conversion. Deterministic encode writes big-endian V4.5 at offset 2048 (generic 1024/industry 1024/user 0, zeroed metadata, orientation 0, channels 3 metric 0 descriptors 1/2/3 bit size 10, interleave 0/packing 5/sign 0/sense 0, high data 1023/quantity 2.048), words (R<<22)|(G<<12)|(B<<2) from (v*1023+127)/255 dropping alpha, exact 8-bit roundtrip. Probe reports container/format/video_codec cineon, bits 10/channels 3/color_type rgb/compression raw/video_bits_per_pixel 30; engine assets report image_cineon.",
            "EMF (.emf) decodes strict little-endian EMF streams: EMR_HEADER first (88/100/108+ bytes, multiple of 4, signature 0x464D4520, version 0x10000, exact nBytes/nRecords, reserved 0, positive bounds/frame, bounded non-overlapping description/pixel-format ranges), 4-byte aligned records >=8 bytes, mandatory last EMR_EOF with exact SizeLast and no trailing bytes, canvas from rclBounds origin/dimensions; raster subset composited onto opaque white RGBA8 alpha 255: EMR_BITBLT/EMR_STRETCHBLT/EMR_SETDIBITSTODEVICE/EMR_STRETCHDIBITS/EMR_ALPHABLEND (AC_SRC_OVER AlphaFormat 0/1), SRCCOPY and identity transform only, bounded BmiSrc/BitsSrc with exact DIB byte counts, 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, mirroring/nearest-neighbor/clipping; all other records and no-raster streams typed unsupported naming the record. Deterministic encode writes 108-byte Extension2 header + EMR_STRETCHDIBITS with 40-byte BITMAPINFOHEADER bottom-up 32-bit BI_RGB BGRA (alpha dropped opaque, exact 8-bit RGB roundtrip) + 20-byte EMR_EOF. Probe reports container/format/video_codec emf, bits 8/channels 4/color_type rgba/compression metafile/video_bits_per_pixel 32; engine assets report image_emf.",
            "WMF (.wmf) decodes strict little-endian WMF streams: optional validated 22-byte placeable header (key 0x9AC6CDD7, reserved 0, XOR checksum, positive bbox), 18-byte standard header (type 1/2, header size 9 words, version 0x0300 with 0x0100 unsupported, exact 32-bit word count matching remaining bytes, MaxRecord >=3 words within record area), 16-bit word-sized records >=3 words, mandatory exact META_EOF 0x0000 last with no trailing bytes; raster subset composited onto opaque white RGBA8 alpha 255: META_DIBBITBLT (with bitmap high byte 9), META_DIBSTRETCHBLT (high byte 11), META_SETDIBTODEV, META_STRETCHDIB, SRCCOPY and DIB_RGB_COLORS only, packed DIB consuming payload with <=1 zero pad, 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, mirroring/nearest-neighbor/clipping; canvas from placeable bbox or max positive destination extents; without-bitmap blits, other records, other ROPs/usage/compressed DIBs and no-raster streams typed unsupported naming the function. Deterministic encode writes 22-byte placeable + 18-byte standard header + META_STRETCHDIB (0x0F43, SRCCOPY, 40-byte BITMAPINFOHEADER bottom-up 32-bit BI_RGB BGRA, alpha dropped opaque, exact 8-bit RGB roundtrip) + 6-byte META_EOF. Probe reports container/format/video_codec wmf, bits 8/channels 4/color_type rgba/compression metafile/video_bits_per_pixel 32; engine assets report image_wmf.",
            "QOI (.qoi) decodes strict qoif headers and INDEX/DIFF/LUMA/RUN/RGB/RGBA chunks with exact end-marker/trailing checks to straight-alpha RGBA8; deterministic standard encode writes colorspace 0 sRGB, channels 3 for opaque frames or 4 with lossless alpha, and losslessly roundtrips RGBA8. Probe reports container/format/video_codec qoi, image_channels 3|4, image_colorspace srgb|linear; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output; engine assets report image_qoi.",
            "JPEG XL (.jxl) decode-only v1 accepts raw codestream and JXL box containers, decodes keyframe 0 to straight-alpha RGBA8 with orientation applied, sRGB color request, grayscale expansion, associated-alpha un-premultiplication, and first-alpha-only handling; CMYK, unsupported color encodings, and limits are typed unsupported, malformed/truncated/bad-box input typed decode; animated inputs decode only the first keyframe. Probe reports container/format/video_codec jxl, width/height, image_bits_per_channel, image_color_type, image_channels, image_colorspace, and frame_count for stills; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output, 512 MiB working allocations; engine assets report image_jxl; not a convert target or render output.",
            "JPEG 2000 (.jp2/.j2k/.j2c/.jph) decodes frame 0 of raw Annex A codestreams (SOC+SIZ) and JP2/JPH files (reversible 5-3, lossy 9-7, and HTJ2K/JPH when accepted by oxideav-jpeg2000 0.0.22) to straight-alpha RGBA8, preserving gray/RGB/RGBA/Ya/palette/YUV layouts, normalizing 1-16-bit samples, and rejecting malformed/truncated/trailing/ihdr-SIZ-mismatched streams typed decode and unsupported layouts/tools/limits typed unsupported. Deterministic lossless encode writes RGBA8 with reversible 5-3 + RCT, 3 decomposition levels, 1 layer, LRCP: .jp2 uses the JP2 container, .j2k/.j2c writes bare Annex A; .jph is decode-only. Probe parses headers only and reports container/format/video_codec jpeg2000, has_video true, frame_count 1, image_bits_per_channel, image_color_type, image_channels, image_colorspace; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output, 512 MiB working; engine assets report image_jpeg2000; not a render output or animated format.",
            "Netpbm (.pnm/.ppm/.pgm/.pbm/.pam) decodes P1/P2/P3 ASCII and P4/P5/P6 binary PBM/PGM/PPM plus P7 PAM (MAXVAL 1..=255 scaled to RGBA8; >255/16-bit typed unsupported; PAM BLACKANDWHITE/GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA; straight alpha) and encodes deterministic binary PPM P6 RGB8 MAXVAL 255 dropping alpha. Probe reports container/format/video_codec netpbm, source depth in image_channels, and image_color_type; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output; engine assets report image_netpbm.",
            "PSD (.psd) decodes PSD v1 composite images (8BPS signature, version 1, zeroed reserved bytes, 1..=56 channels, 8/16-bit depth, RGB/Grayscale/CMYK modes; PSB version 2, bitmap/indexed/duotone/Lab/multichannel typed unsupported) with skipped bounds-checked color mode data/image resources/layer and mask sections (flattened composite only), Raw (0) and PackBits RLE (1) channel-planar image data with strict row-length/overflow/trailing validation (ZIP/other typed unsupported), 16-bit high-byte normalization, exact-alpha channel convention (RGB 4, grayscale 2, CMYK 5; extra channels ignored opaque), naive CMYK-to-RGB conversion, and straight-alpha RGBA8 output; deterministic encode writes minimal PSD v1 RGB8/RGBA8 with empty helper sections and Raw planar channels, losslessly roundtripping RGBA8. Probe reports container/format/video_codec psd, image_bits_per_channel 8|16, source image_channels, image_color_type, image_color_mode, and image_compression raw|rle; bounds 16,384 side, 64 Mi pixels, 256 MiB input/output; engine assets report image_psd.",
            "Codec filesystem inputs and outputs are contained in the active session folder; outputs are written atomically. Hardware acceleration is optional: Windows registers Media Foundation hardware-only H.264/HEVC decode/encode with safe byte-identical software fallback on any failure, Linux uses the unavailable placeholder, and AV1/VP9/audio hardware codecs remain software; probe_hardware reports backends honestly and software codecs remain deterministic fallbacks."
        ]
    })
}

fn dispatch_codec_capabilities(output: Output) -> Result<(), ErrorInfo> {
    let payload = codec_capabilities_payload();
    if output.is_json() {
        output.success("codec.capabilities", &payload)
    } else {
        println!("{:<18} {:<6} {:<8} {:<7} {:<7} {}", "format", "kind", "container", "encode", "decode", "extensions");
        if let Some(formats) = payload["formats"].as_array() {
            for format in formats {
                let extensions = format["extensions"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                println!(
                    "{:<18} {:<6} {:<8} {:<7} {:<7} {}",
                    format["name"].as_str().unwrap_or("?"),
                    format["kind"].as_str().unwrap_or("?"),
                    format["container_format"].as_str().unwrap_or("?"),
                    if format["encode"].as_bool() == Some(true) { "yes" } else { "no" },
                    if format["decode"].as_bool() == Some(true) { "yes" } else { "no" },
                    extensions
                );
            }
        }
        if let Some(outputs) = payload["render_outputs"].as_array() {
            println!(
                "render outputs: {}",
                outputs
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if let Some(notes) = payload["notes"].as_array() {
            for note in notes {
                if let Some(note) = note.as_str() {
                    println!("note: {note}");
                }
            }
        }
        Ok(())
    }
}

fn dispatch_codec_hardware(output: Output) -> Result<(), ErrorInfo> {
    let payload = codec_hardware_payload();
    if output.is_json() {
        output.success("codec.hardware", &payload)
    } else {
        println!(
            "hardware codec acceleration: {} (supported={})",
            if payload["available"].as_bool() == Some(true) { "available" } else { "unavailable" },
            if payload["supported"].as_bool() == Some(true) { "true" } else { "false" }
        );
        println!("reason: {}", payload["reason"].as_str().unwrap_or(""));
        if let Some(backends) = payload["backends"].as_array() {
            for backend in backends {
                println!(
                    "backend {}: platform={} available={} codecs={} ({})",
                    backend["id"].as_str().unwrap_or("?"),
                    backend["platform"].as_str().unwrap_or("?"),
                    backend["available"].as_bool() == Some(true),
                    backend["codecs"]
                        .as_array()
                        .map(|items| items
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","))
                        .unwrap_or_default(),
                    backend["probe_detail"].as_str().unwrap_or("")
                );
            }
        }
        println!(
            "software codecs: {}",
            payload["software_codecs"]
                .as_array()
                .map(|items| items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default()
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewVideoKind {
    Vp8,
    Prores,
    Dnx,
    Mxf,
    Theora,
}

impl NewVideoKind {
    const fn codec_label(self) -> &'static str {
        match self {
            Self::Vp8 => "vp8",
            Self::Prores => "prores",
            Self::Dnx => "dnx",
            Self::Mxf => "mxf",
            Self::Theora => "theora",
        }
    }

    const fn output_extension(self) -> &'static str {
        match self {
            Self::Vp8 => "ivf",
            Self::Prores | Self::Dnx => "mov",
            Self::Mxf => "mxf",
            Self::Theora => "ogv",
        }
    }

    const fn output_kind(self) -> &'static str {
        match self {
            Self::Vp8 => "ivf",
            Self::Prores | Self::Dnx => "mov",
            Self::Mxf => "mxf",
            Self::Theora => "ogv",
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_codec_new_video(
    kind: NewVideoKind,
    input: PathBuf,
    output_path: PathBuf,
    fps: &str,
    quality: Option<u8>,
    profile: Option<&str>,
    audio: Option<PathBuf>,
    audio_codec: Option<&str>,
    audio_bitrate: Option<u32>,
    mxf_op_atom: bool,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let extension = path_extension_lower(&destination);
    let expected = kind.output_extension();
    if extension != expected {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec {} output {} must use the .{expected} extension",
                kind.codec_label(),
                destination.display()
            ),
        ));
    }
    let rate = parse_frame_rate(fps)?;
    if let Some(quality) = quality {
        validate_quality_flag(quality, "--quality")?;
    }
    let audio = audio
        .map(|path| session::ensure_within(&record.folder, &path))
        .transpose()?;
    if !matches!(kind, NewVideoKind::Prores | NewVideoKind::Dnx | NewVideoKind::Mxf)
        && (audio.is_some() || audio_codec.is_some() || audio_bitrate.is_some())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("codec {} does not support audio flags", kind.codec_label()),
        ));
    }
    if kind == NewVideoKind::Mxf
        && mxf_op_atom
        && (audio.is_some() || audio_codec.is_some() || audio_bitrate.is_some())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--op-atom MXF is single-essence picture only and does not support --audio, --audio-codec, or --audio-bitrate; use the default OP1a output for PCM audio",
        ));
    }
    if audio.is_none() && (audio_codec.is_some() || audio_bitrate.is_some()) {
        let audio_flags_output = if kind == NewVideoKind::Mxf {
            "for MXF output"
        } else {
            "for ProRes/DNx MOV output"
        };
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--audio-codec and --audio-bitrate require --audio {audio_flags_output}"),
        ));
    }
    if let Some(codec) = audio_codec {
        let normalized = codec.trim().to_ascii_lowercase();
        if !matches!(normalized.as_str(), "" | "auto" | "pcm") {
            let audio_container = if kind == NewVideoKind::Mxf { "MXF" } else { "MOV" };
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "--audio-codec must be pcm for {audio_container} output, got '{codec}'"
                ),
            ));
        }
    }
    if audio_bitrate.is_some() {
        let audio_container = if kind == NewVideoKind::Mxf { "MXF" } else { "MOV" };
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--audio-bitrate is not supported for {audio_container} PCM audio"),
        ));
    }
    let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
    let resolved_prores_profile = match kind {
        NewVideoKind::Prores => {
            let name = profile.unwrap_or("422hq");
            Some(ninocut_codec::ProResProfile::from_name(name).map_err(codec_error)?)
        }
        _ => None,
    };
    let resolved_dnx_profile = match kind {
        NewVideoKind::Dnx | NewVideoKind::Mxf => {
            let name = profile.unwrap_or("hq");
            Some(ninocut_codec::DnxProfile::from_name(name).map_err(codec_error)?)
        }
        _ => None,
    };
    let audio_read_context = if kind == NewVideoKind::Mxf {
        "read MXF audio"
    } else {
        "read MOV audio"
    };
    let audio_buffer = audio
        .as_ref()
        .map(|path| {
            let raw = std::fs::read(path)
                .map_err(|error| ErrorInfo::io(audio_read_context, error))?;
            ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
        })
        .transpose()?;
    let bytes = match kind {
        NewVideoKind::Vp8 => {
            let quality = quality.unwrap_or(80);
            ninocut_codec::encode_vp8_ivf(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
            )
            .map_err(codec_error)?
        }
        NewVideoKind::Prores => {
            let resolved = resolved_prores_profile.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing ProRes profile")
            })?;
            ninocut_codec::encode_prores_mov_with_audio(
                &frames,
                rate.numerator,
                rate.denominator,
                resolved,
                audio_buffer.as_ref(),
            )
            .map_err(codec_error)?
        }
        NewVideoKind::Dnx => {
            let resolved = resolved_dnx_profile.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing DNx profile")
            })?;
            ninocut_codec::encode_dnx_mov_with_audio(
                &frames,
                rate.numerator,
                rate.denominator,
                resolved,
                audio_buffer.as_ref(),
            )
            .map_err(codec_error)?
        }
        NewVideoKind::Mxf => {
            let resolved = resolved_dnx_profile.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing DNx profile")
            })?;
            let pattern = if mxf_op_atom {
                ninocut_codec::MxfPattern::OpAtom
            } else {
                ninocut_codec::MxfPattern::Op1a
            };
            ninocut_codec::encode_mxf_with_pattern(
                &frames,
                rate.numerator,
                rate.denominator,
                resolved,
                audio_buffer.as_ref(),
                pattern,
            )
            .map_err(codec_error)?
        }
        NewVideoKind::Theora => {
            let quality = quality.unwrap_or(80);
            ninocut_codec::encode_theora_ogv(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
            )
            .map_err(codec_error)?
        }
    };
    write_output_atomically(&destination, &bytes, kind.output_kind())?;
    let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
    let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "frames": frames.len(),
        "width": width,
        "height": height,
        "fps": format!("{}/{}", rate.numerator, rate.denominator),
        "codec": kind.codec_label(),
        "bytes": bytes.len(),
    });
    if matches!(kind, NewVideoKind::Prores | NewVideoKind::Dnx | NewVideoKind::Mxf) {
        payload["audio"] = serde_json::json!(audio_buffer.is_some());
        payload["audio_codec"] = if audio_buffer.is_some() {
            serde_json::json!("pcm")
        } else {
            serde_json::Value::Null
        };
    }
    if kind == NewVideoKind::Mxf {
        payload["pattern"] = serde_json::json!(if mxf_op_atom { "op-atom" } else { "op1a" });
    }
    if let Some(quality) = quality {
        payload["quality"] = serde_json::json!(quality);
    }
    if let Some(profile) = profile {
        payload["profile"] = serde_json::json!(profile.to_ascii_lowercase());
    }
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success(&format!("codec.{}", kind.codec_label()), &payload)
    } else {
        println!(
            "wrote {} {} frame(s) to {} ({}x{}, {} bytes)",
            kind.codec_label().to_ascii_uppercase(),
            frames.len(),
            destination.display(),
            width,
            height,
            bytes.len()
        );
        Ok(())
    }
}


#[allow(clippy::too_many_arguments)]
fn dispatch_codec_apv(
    input: PathBuf,
    output_path: PathBuf,
    profile: &str,
    qp: Option<u8>,
    fps: Option<&str>,
    audio: Option<PathBuf>,
    audio_codec: Option<&str>,
    audio_bitrate: Option<u32>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    if path_extension_lower(&destination) != "apv" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec apv output {} must use the .apv extension",
                destination.display()
            ),
        ));
    }
    if let Some(rate) = fps {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--fps is not supported for APV output (got '{rate}'); raw APV carries no frame rate metadata"
            ),
        ));
    }
    if audio.is_some() || audio_codec.is_some() || audio_bitrate.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "codec apv does not support audio flags; raw APV is video-only",
        ));
    }
    let resolved_profile = ninocut_codec::ApvProfile::from_name(profile).map_err(codec_error)?;
    if let Some(qp) = qp {
        let max_qp = 51u8 + (resolved_profile.bit_depth() - 8) * 6;
        if qp > max_qp {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "--qp must be 0..={max_qp} for APV profile '{}' ({}-bit), got {qp}",
                    resolved_profile.name(),
                    resolved_profile.bit_depth()
                ),
            ));
        }
    }
    let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
    let bytes = ninocut_codec::encode_apv(&frames, resolved_profile, qp).map_err(codec_error)?;
    write_output_atomically(&destination, &bytes, "apv")?;
    let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
    let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "frames": frames.len(),
        "width": width,
        "height": height,
        "codec": "apv",
        "profile": resolved_profile.name(),
        "bytes": bytes.len(),
    });
    if let Some(qp) = qp {
        payload["qp"] = serde_json::json!(qp);
    }
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success("codec.apv", &payload)
    } else {
        println!(
            "wrote APV {} frame(s) to {} ({}x{}, {} bytes, profile {})",
            frames.len(),
            destination.display(),
            width,
            height,
            bytes.len(),
            resolved_profile.name()
        );
        Ok(())
    }
}

fn dispatch_codec_av1(
    input: PathBuf,
    output_path: PathBuf,
    fps: &str,
    quality: u8,
    audio: Option<PathBuf>,
    audio_codec: Option<&str>,
    audio_bitrate: Option<u32>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let extension = path_extension_lower(&destination);
    if extension != "ivf" && extension != "webm" && extension != "mp4" && extension != "mkv" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec av1 output {} must use the .ivf, .webm, .mp4, or .mkv extension",
                destination.display()
            ),
        ));
    }
    let rate = parse_frame_rate(fps)?;
    validate_quality_flag(quality, "--quality")?;
    let audio = audio
        .map(|path| session::ensure_within(&record.folder, &path))
        .transpose()?;
    if audio.is_none() && audio_bitrate.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio-bitrate requires --audio".to_string(),
        ));
    }
    if extension != "mp4"
        && extension != "mkv"
        && (audio.is_some() || audio_codec.is_some() || audio_bitrate.is_some())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "audio flags are not supported for .{extension} output; AV1 {} output is silent (use .mp4 or .mkv to mux audio)",
                if extension == "webm" { "WebM" } else { "IVF" }
            ),
        ));
    }
    let audio_codec = audio_codec.unwrap_or("aac").to_ascii_lowercase();
    if extension == "mp4" && audio.is_some() {
        match audio_codec.as_str() {
            "aac" => {
                if let Some(kbps) = audio_bitrate {
                    if !(16..=192).contains(&kbps) {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                            ),
                        ));
                    }
                }
            }
            "heaac" => {
                if let Some(kbps) = audio_bitrate {
                    if !(8..=192).contains(&kbps) {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                            ),
                        ));
                    }
                }
            }
            "pcm" => {
                if audio_bitrate.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-bitrate is not supported for pcm audio".to_string(),
                    ));
                }
            }
            "opus" | "flac" => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-codec {audio_codec} is only supported for .mkv output"),
                ));
            }
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-codec must be aac, heaac, pcm, opus, or flac, got '{other}'"),
                ));
            }
        }
    }
    let audio_buffer = audio
        .as_ref()
        .map(|path| {
            let raw = std::fs::read(path)
                .map_err(|error| ErrorInfo::io("read AV1 MP4 audio", error))?;
            ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
        })
        .transpose()?;
    if extension == "mkv" {
        if let Some(buffer) = audio_buffer.as_ref() {
            let codec = parse_mkv_audio_codec(&audio_codec)?;
            let _ = mkv_audio_config(buffer, codec, quality, None, audio_bitrate)?;
        }
    }
    let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
    let bytes = match extension.as_str() {
        "ivf" => ninocut_codec::encode_av1_ivf(
            &frames,
            rate.numerator,
            rate.denominator,
            quality,
        )
        .map_err(codec_error)?,
        "webm" => ninocut_codec::encode_av1_webm(
            &frames,
            rate.numerator,
            rate.denominator,
            quality,
        )
        .map_err(codec_error)?,
        "mkv" => match audio_buffer.as_ref() {
            Some(buffer) => {
                let codec = parse_mkv_audio_codec(&audio_codec)?;
                let audio_config =
                    mkv_audio_config(buffer, codec, quality, None, audio_bitrate)?;
                ninocut_codec::encode_mkv(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    ninocut_codec::MkvVideoCodec::Av1,
                    quality,
                    Some(audio_config),
                )
                .map_err(codec_error)?
            }
            None => ninocut_codec::encode_mkv(
                &frames,
                rate.numerator,
                rate.denominator,
                ninocut_codec::MkvVideoCodec::Av1,
                quality,
                None,
            )
            .map_err(codec_error)?,
        },
        "mp4" => match (audio_buffer.as_ref(), audio_codec.as_str()) {
            (None, _) => ninocut_codec::encode_av1_mp4(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
                None,
            )
            .map_err(codec_error)?,
            (Some(buffer), "aac") => match audio_bitrate {
                Some(kbps) => ninocut_codec::encode_av1_aac_mp4_with_bitrate(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    kbps * 1_000,
                )
                .map_err(codec_error)?,
                None => ninocut_codec::encode_av1_aac_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                )
                .map_err(codec_error)?,
            },
            (Some(buffer), "heaac") => {
                let kbps = audio_bitrate.unwrap_or(96);
                ninocut_codec::encode_av1_heaac_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    kbps,
                )
                .map_err(codec_error)?
            }
            (Some(buffer), "pcm") => ninocut_codec::encode_av1_mp4(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
                Some(buffer),
            )
            .map_err(codec_error)?,
            (Some(_), other) => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-codec must be aac, heaac, or pcm, got '{other}'"),
                ));
            }
        },
        _ => unreachable!("codec av1 extension already validated"),
    };
    let output_kind = match extension.as_str() {
        "mp4" => "mp4",
        "webm" => "webm",
        "mkv" => "mkv",
        _ => "ivf",
    };
    write_output_atomically(&destination, &bytes, output_kind)?;
    let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
    let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "frames": frames.len(),
        "width": width,
        "height": height,
        "fps": format!("{}/{}", rate.numerator, rate.denominator),
        "quality": quality,
        "codec": "av1",
        "bytes": bytes.len(),
    });
    if extension == "mp4" || extension == "mkv" {
        payload["container"] = serde_json::json!(if extension == "mkv" {
            "matroska"
        } else {
            "mp4"
        });
        payload["audio"] = serde_json::json!(audio.is_some());
        payload["audio_codec"] = serde_json::json!(if audio.is_some() {
            Some(audio_codec.as_str())
        } else {
            None
        });
        if let Some(kbps) = audio_bitrate {
            payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
        }
        if audio.is_some() {
            match audio_codec.as_str() {
                "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                _ => {}
            }
        }
    }
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success("codec.av1", &payload)
    } else {
        println!(
            "wrote {} AV1 frame(s) to {} ({}x{}, {} bytes)",
            frames.len(),
            destination.display(),
            width,
            height,
            bytes.len()
        );
        Ok(())
    }
}

fn dispatch_codec_hevc(
    input: PathBuf,
    output_path: PathBuf,
    fps: &str,
    quality: u8,
    audio: Option<PathBuf>,
    audio_codec: &str,
    audio_bitrate: Option<u32>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let extension = path_extension_lower(&destination);
    if extension != "hevc" && extension != "mp4" && extension != "ts" && extension != "mkv" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec hevc output {} must use the .hevc, .mp4, .mkv, or .ts extension",
                destination.display()
            ),
        ));
    }
    let rate = parse_frame_rate(fps)?;
    validate_quality_flag(quality, "--quality")?;
    let audio = audio
        .map(|path| session::ensure_within(&record.folder, &path))
        .transpose()?;
    let audio_codec = audio_codec.to_ascii_lowercase();
    if extension != "mkv" && matches!(audio_codec.as_str(), "opus" | "flac") {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--audio-codec {audio_codec} is only supported for .mkv output"),
        ));
    }
    if audio.is_none() && audio_bitrate.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio-bitrate requires --audio".to_string(),
        ));
    }
    if extension == "hevc" && audio.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio is not supported for .hevc output; HEVC Annex-B is silent (use .mp4, .mkv, or .ts to mux audio)",
        ));
    }
    if extension == "ts" && audio_codec == "pcm" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio-codec pcm is not supported for .ts output; use aac or heaac",
        ));
    }
    if (extension == "mp4" || extension == "ts") && audio.is_some() {
        match audio_codec.as_str() {
            "aac" => {
                if let Some(kbps) = audio_bitrate {
                    if !(16..=192).contains(&kbps) {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                            ),
                        ));
                    }
                }
            }
            "heaac" => {
                if let Some(kbps) = audio_bitrate {
                    if !(8..=192).contains(&kbps) {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                            ),
                        ));
                    }
                }
            }
            "pcm" => {
                if audio_bitrate.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-bitrate is not supported for pcm audio".to_string(),
                    ));
                }
            }
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-codec must be aac, heaac, or pcm, got '{other}'"),
                ));
            }
        }
    }
    let audio_buffer = audio
        .as_ref()
        .map(|path| {
            let raw = std::fs::read(path)
                .map_err(|error| ErrorInfo::io("read HEVC MP4 audio", error))?;
            ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
        })
        .transpose()?;
    if extension == "mkv" {
        if let Some(buffer) = audio_buffer.as_ref() {
            let codec = parse_mkv_audio_codec(&audio_codec)?;
            let _ = mkv_audio_config(buffer, codec, quality, None, audio_bitrate)?;
        }
    }
    let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
    let bytes = if extension == "hevc" {
        ninocut_codec::encode_hevc_annexb(
            &frames,
            rate.numerator,
            rate.denominator,
            quality,
        )
        .map_err(codec_error)?
    } else if extension == "ts" {
        let audio_input = match audio_buffer.as_ref() {
            Some(buffer) => Some(ninocut_codec::MpegTsAudio {
                audio: buffer,
                codec: match audio_codec.as_str() {
                    "heaac" => ninocut_codec::MpegTsAudioCodec::HeAacV1,
                    "aac" => ninocut_codec::MpegTsAudioCodec::AacLc,
                    other => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-codec must be aac or heaac for .ts output, got '{other}'"
                            ),
                        ));
                    }
                },
                bitrate_kbps: audio_bitrate,
            }),
            None => None,
        };
        ninocut_codec::encode_hevc_mpegts(
            &frames,
            rate.numerator,
            rate.denominator,
            quality,
            audio_input,
        )
        .map_err(codec_error)?
    } else if extension == "mkv" {
        match audio_buffer.as_ref() {
            Some(buffer) => {
                let codec = parse_mkv_audio_codec(&audio_codec)?;
                let audio_config =
                    mkv_audio_config(buffer, codec, quality, None, audio_bitrate)?;
                ninocut_codec::encode_mkv(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    ninocut_codec::MkvVideoCodec::Hevc,
                    quality,
                    Some(audio_config),
                )
                .map_err(codec_error)?
            }
            None => ninocut_codec::encode_mkv(
                &frames,
                rate.numerator,
                rate.denominator,
                ninocut_codec::MkvVideoCodec::Hevc,
                quality,
                None,
            )
            .map_err(codec_error)?,
        }
    } else {
        match (audio_buffer.as_ref(), audio_codec.as_str()) {
            (None, _) => ninocut_codec::encode_hevc_mp4(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
                None,
            )
            .map_err(codec_error)?,
            (Some(buffer), "aac") => match audio_bitrate {
                Some(kbps) => ninocut_codec::encode_hevc_aac_mp4_with_bitrate(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    kbps * 1_000,
                )
                .map_err(codec_error)?,
                None => ninocut_codec::encode_hevc_aac_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                )
                .map_err(codec_error)?,
            },
            (Some(buffer), "heaac") => {
                let kbps = audio_bitrate.unwrap_or(96);
                ninocut_codec::encode_hevc_heaac_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    kbps,
                )
                .map_err(codec_error)?
            }
            (Some(buffer), "pcm") => ninocut_codec::encode_hevc_mp4(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
                Some(buffer),
            )
            .map_err(codec_error)?,
            (Some(_), other) => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-codec must be aac, heaac, or pcm, got '{other}'"),
                ));
            }
        }
    };
    write_output_atomically(&destination, &bytes, &extension)?;
    let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
    let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "frames": frames.len(),
        "width": width,
        "height": height,
        "fps": format!("{}/{}", rate.numerator, rate.denominator),
        "quality": quality,
        "codec": "hevc",
        "bytes": bytes.len(),
    });
    if extension == "mp4" || extension == "ts" || extension == "mkv" {
        payload["container"] = serde_json::json!(if extension == "ts" {
            "mpegts"
        } else if extension == "mkv" {
            "matroska"
        } else {
            "mp4"
        });
        payload["audio"] = serde_json::json!(audio.is_some());
        payload["audio_codec"] = serde_json::json!(if audio.is_some() {
            Some(audio_codec.as_str())
        } else {
            None
        });
        if let Some(kbps) = audio_bitrate {
            payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
        }
        if audio.is_some() {
            match audio_codec.as_str() {
                "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                _ => {}
            }
        }
    }
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success("codec.hevc", &payload)
    } else {
        println!(
            "wrote {} HEVC frame(s) to {} ({}x{}, {} bytes)",
            frames.len(),
            destination.display(),
            width,
            height,
            bytes.len()
        );
        Ok(())
    }
}

fn dispatch_codec_heaac(
    input: PathBuf,
    output_path: PathBuf,
    bitrate: u32,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let input_extension = path_extension_lower(&input);
    let output_extension = path_extension_lower(&destination);
    match (input_extension.as_str(), output_extension.as_str()) {
        ("wav", container @ ("aac" | "m4a")) => {
            if !(8..=192).contains(&bitrate) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--bitrate must be between 8 and 192 kbps, got {bitrate}"),
                ));
            }
            let raw = read_codec_input(&input, "WAV input")?;
            let extended = ninocut_codec::decode_wav_pcm_extended(&raw).map_err(codec_error)?;
            let audio = extended_audio_to_buffer(&extended).map_err(codec_error)?;
            let frames = audio_sample_frames(&audio);
            let (encoded, format_label) = if container == "m4a" {
                (
                    ninocut_codec::encode_heaac_m4a(&audio, bitrate).map_err(codec_error)?,
                    "M4A",
                )
            } else {
                (
                    ninocut_codec::encode_heaac_adts(&audio, bitrate).map_err(codec_error)?,
                    "ADTS",
                )
            };
            write_output_atomically(&destination, &encoded, container)?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "encode",
                "codec": "aac",
                "profile": "heaac_v1",
                "sample_rate": audio.sample_rate(),
                "channels": audio.channels(),
                "frames": frames,
                "bitrate_kbps": bitrate,
                "bytes": encoded.len(),
            });
            if container == "m4a" {
                payload["container"] = serde_json::json!("m4a");
            }
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.heaac", &payload)
            } else {
                println!(
                    "encode HE-AAC v1 {format_label} audio {} -> {} ({} Hz, {} ch, {} frames, {} kbps, {} bytes)",
                    input.display(),
                    destination.display(),
                    audio.sample_rate(),
                    audio.channels(),
                    frames,
                    bitrate,
                    encoded.len()
                );
                Ok(())
            }
        }
        ("aac" | "m4a" | "mp4", "wav") => {
            let (audio, profile, container) = if input_extension == "aac" {
                let raw = read_codec_input(&input, "HE-AAC ADTS input")?;
                (
                    ninocut_codec::decode_heaac_adts(&raw).map_err(codec_error)?,
                    "heaac_v1".to_string(),
                    "aac-adts",
                )
            } else {
                let label = if input_extension == "m4a" {
                    "HE-AAC M4A input"
                } else {
                    "HE-AAC MP4 input"
                };
                let raw = read_codec_input(&input, label)?;
                let audio = ninocut_codec::decode_m4a(&raw).map_err(codec_error)?;
                let profile = ninocut_codec::probe_media(&raw)
                    .ok()
                    .and_then(|info| info.audio_profile)
                    .unwrap_or_else(|| "aac_lc".to_string());
                let container = if input_extension == "m4a" { "m4a" } else { "mp4" };
                (audio, profile, container)
            };
            let frames = audio_sample_frames(&audio);
            let profile_label = match profile.as_str() {
                "heaac_v1" => "HE-AAC v1",
                "heaac_v2" => "HE-AAC v2",
                _ => "AAC",
            };
            let encoded = ninocut_codec::encode_wav_pcm16(&audio).map_err(codec_error)?;
            write_output_atomically(&destination, &encoded, "wav")?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "decode",
                "codec": "aac",
                "profile": profile,
                "sample_rate": audio.sample_rate(),
                "channels": audio.channels(),
                "frames": frames,
                "bytes": encoded.len(),
            });
            if container != "aac-adts" {
                payload["container"] = serde_json::json!(container);
            }
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.heaac", &payload)
            } else {
                println!(
                    "decode {profile_label} audio {} -> {} ({} Hz, {} ch, {} frames, {} bytes)",
                    input.display(),
                    destination.display(),
                    audio.sample_rate(),
                    audio.channels(),
                    frames,
                    encoded.len()
                );
                Ok(())
            }
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec heaac supports WAV input -> .aac/.m4a output or .aac/.m4a/.mp4 input -> .wav output, got {} -> {}",
                input.display(),
                destination.display()
            ),
        )),
    }
}

fn parse_mkv_video_codec(value: &str) -> Result<ninocut_codec::MkvVideoCodec, ErrorInfo> {
    match value.to_ascii_lowercase().as_str() {
        "h264" => Ok(ninocut_codec::MkvVideoCodec::H264),
        "hevc" => Ok(ninocut_codec::MkvVideoCodec::Hevc),
        "av1" => Ok(ninocut_codec::MkvVideoCodec::Av1),
        "vp9" => Ok(ninocut_codec::MkvVideoCodec::Vp9),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--video-codec must be h264, hevc, av1, or vp9 for Matroska output, got '{other}'"),
        )),
    }
}

fn parse_mkv_audio_codec(value: &str) -> Result<ninocut_codec::MkvAudioCodec, ErrorInfo> {
    match value.to_ascii_lowercase().as_str() {
        "aac" => Ok(ninocut_codec::MkvAudioCodec::AacLc),
        "heaac" => Ok(ninocut_codec::MkvAudioCodec::HeAacV1),
        "opus" => Ok(ninocut_codec::MkvAudioCodec::Opus),
        "flac" => Ok(ninocut_codec::MkvAudioCodec::Flac),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--audio-codec must be aac, heaac, opus, or flac for Matroska output, got '{other}'"),
        )),
    }
}

fn mkv_audio_config<'a>(
    audio: &'a ninocut_codec::AudioBuffer,
    codec: ninocut_codec::MkvAudioCodec,
    video_quality: u8,
    audio_quality: Option<u8>,
    audio_bitrate: Option<u32>,
) -> Result<ninocut_codec::MkvAudioConfig<'a>, ErrorInfo> {
    if let Some(quality) = audio_quality {
        validate_quality_flag(quality, "--audio-quality")?;
    }
    match codec {
        ninocut_codec::MkvAudioCodec::AacLc => {
            if let Some(kbps) = audio_bitrate {
                if !(16..=192).contains(&kbps) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                        ),
                    ));
                }
            }
            let quality = audio_quality.unwrap_or(video_quality);
            validate_quality_flag(quality, "--audio-quality")?;
            Ok(ninocut_codec::MkvAudioConfig {
                audio,
                codec,
                quality,
                bitrate_kbps: audio_bitrate,
            })
        }
        ninocut_codec::MkvAudioCodec::HeAacV1 => {
            if let Some(kbps) = audio_bitrate {
                if !(8..=192).contains(&kbps) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                        ),
                    ));
                }
            }
            Ok(ninocut_codec::MkvAudioConfig {
                audio,
                codec,
                quality: audio_quality.unwrap_or(80),
                bitrate_kbps: audio_bitrate,
            })
        }
        ninocut_codec::MkvAudioCodec::Opus => {
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate is not supported for opus audio; use --audio-quality"
                        .to_string(),
                ));
            }
            Ok(ninocut_codec::MkvAudioConfig {
                audio,
                codec,
                quality: audio_quality.unwrap_or(80),
                bitrate_kbps: None,
            })
        }
        ninocut_codec::MkvAudioCodec::Flac => {
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate is not supported for flac audio".to_string(),
                ));
            }
            Ok(ninocut_codec::MkvAudioConfig {
                audio,
                codec,
                quality: 80,
                bitrate_kbps: None,
            })
        }
    }
}

const fn mkv_video_codec_label(codec: ninocut_codec::MkvVideoCodec) -> &'static str {
    match codec {
        ninocut_codec::MkvVideoCodec::H264 => "h264",
        ninocut_codec::MkvVideoCodec::Hevc => "hevc",
        ninocut_codec::MkvVideoCodec::Av1 => "av1",
        ninocut_codec::MkvVideoCodec::Vp9 => "vp9",
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_codec_mkv(
    input: PathBuf,
    output_path: PathBuf,
    fps: &str,
    quality: u8,
    video_codec: &str,
    audio: Option<PathBuf>,
    audio_codec: Option<&str>,
    audio_bitrate: Option<u32>,
    audio_quality: Option<u8>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let extension = path_extension_lower(&destination);
    if extension != "mkv" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec mkv output {} must use the .mkv extension",
                destination.display()
            ),
        ));
    }
    let rate = parse_frame_rate(fps)?;
    validate_quality_flag(quality, "--quality")?;
    let video_codec = parse_mkv_video_codec(video_codec)?;
    let audio = audio
        .map(|path| session::ensure_within(&record.folder, &path))
        .transpose()?;
    if audio.is_none()
        && (audio_codec.is_some() || audio_bitrate.is_some() || audio_quality.is_some())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio-codec, --audio-bitrate, and --audio-quality require --audio".to_string(),
        ));
    }
    let audio_codec_name = audio_codec.unwrap_or("aac").to_ascii_lowercase();
    let audio_codec_enum = if audio.is_some() {
        Some(parse_mkv_audio_codec(&audio_codec_name)?)
    } else {
        None
    };
    let audio_buffer = audio
        .as_ref()
        .map(|path| {
            let raw = std::fs::read(path)
                .map_err(|error| ErrorInfo::io("read Matroska audio", error))?;
            ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
        })
        .transpose()?;
    let audio_config = match (audio_buffer.as_ref(), audio_codec_enum) {
        (Some(buffer), Some(codec)) => Some(mkv_audio_config(
            buffer,
            codec,
            quality,
            audio_quality,
            audio_bitrate,
        )?),
        _ => None,
    };
    let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
    let bytes = ninocut_codec::encode_mkv(
        &frames,
        rate.numerator,
        rate.denominator,
        video_codec,
        quality,
        audio_config,
    )
    .map_err(codec_error)?;
    write_output_atomically(&destination, &bytes, "mkv")?;
    let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
    let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
    let video_label = mkv_video_codec_label(video_codec);
    let audio_profile = match audio_codec_enum {
        Some(ninocut_codec::MkvAudioCodec::AacLc) => Some("aac_lc"),
        Some(ninocut_codec::MkvAudioCodec::HeAacV1) => Some("heaac_v1"),
        _ => None,
    };
    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "frames": frames.len(),
        "width": width,
        "height": height,
        "fps": format!("{}/{}", rate.numerator, rate.denominator),
        "quality": quality,
        "codec": video_label,
        "video_codec": video_label,
        "container": "matroska",
        "audio": audio.is_some(),
        "audio_codec": if audio.is_some() { Some(audio_codec_name.as_str()) } else { None },
        "bytes": bytes.len(),
    });
    if let Some(profile) = audio_profile {
        payload["audio_profile"] = serde_json::json!(profile);
    }
    if let Some(kbps) = audio_bitrate {
        payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
    }
    if let Some(audio_quality) = audio_quality {
        payload["audio_quality"] = serde_json::json!(audio_quality);
    }
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success("codec.mkv", &payload)
    } else {
        println!(
            "wrote {} {} frame(s) to {} ({} bytes)",
            frames.len(),
            video_label.to_ascii_uppercase(),
            destination.display(),
            bytes.len()
        );
        Ok(())
    }
}

fn dispatch_codec(
    command: CodecCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    if matches!(&command, CodecCommand::Capabilities) {
        return dispatch_codec_capabilities(output);
    }
    if matches!(&command, CodecCommand::Hardware) {
        return dispatch_codec_hardware(output);
    }
    let session_id_value = session_required(session_id)?;
    let record = active_session(session_id)?;
    match command {
        CodecCommand::Capabilities => dispatch_codec_capabilities(output),
        CodecCommand::Hardware => dispatch_codec_hardware(output),
        CodecCommand::Vp8 {
            input,
            output: output_path,
            fps,
            quality,
        } => dispatch_codec_new_video(
            NewVideoKind::Vp8,
            input,
            output_path,
            &fps,
            Some(quality),
            None,
            None,
            None,
            None,
            false,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Av1 {
            input,
            output: output_path,
            fps,
            quality,
            audio,
            audio_codec,
            audio_bitrate,
        } => dispatch_codec_av1(
            input,
            output_path,
            &fps,
            quality,
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Hevc {
            input,
            output: output_path,
            fps,
            quality,
            audio,
            audio_codec,
            audio_bitrate,
        } => dispatch_codec_hevc(
            input,
            output_path,
            &fps,
            quality,
            audio,
            &audio_codec,
            audio_bitrate,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Prores {
            input,
            output: output_path,
            fps,
            profile,
            audio,
            audio_codec,
            audio_bitrate,
        } => dispatch_codec_new_video(
            NewVideoKind::Prores,
            input,
            output_path,
            &fps,
            None,
            Some(&profile),
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            false,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Dnx {
            input,
            output: output_path,
            fps,
            profile,
            audio,
            audio_codec,
            audio_bitrate,
        } => dispatch_codec_new_video(
            NewVideoKind::Dnx,
            input,
            output_path,
            &fps,
            None,
            Some(&profile),
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            false,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Mxf {
            input,
            output: output_path,
            fps,
            profile,
            audio,
            audio_codec,
            audio_bitrate,
            op1a,
            op_atom,
        } => dispatch_codec_new_video(
            NewVideoKind::Mxf,
            input,
            output_path,
            &fps,
            None,
            Some(&profile),
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            op_atom && !op1a,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Apv {
            input,
            output: output_path,
            profile,
            qp,
            fps,
            audio,
            audio_codec,
            audio_bitrate,
        } => dispatch_codec_apv(
            input,
            output_path,
            &profile,
            qp,
            fps.as_deref(),
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Theora {
            input,
            output: output_path,
            fps,
            quality,
        } => dispatch_codec_new_video(
            NewVideoKind::Theora,
            input,
            output_path,
            &fps,
            Some(quality),
            None,
            None,
            None,
            None,
            false,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Heaac {
            input,
            output: output_path,
            bitrate,
        } => dispatch_codec_heaac(
            input,
            output_path,
            bitrate,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Probe { path } => {
            let path = session::ensure_within(&record.folder, &path)?;
            let (format, info) = match ninocut_codec::probe_media_path(&path) {
                Ok(info) => {
                    let format = info.container;
                    let info = if format == ninocut_codec::ContainerFormat::PngSequence {
                        None
                    } else {
                        Some(media_info_json(&info))
                    };
                    (format, info)
                }
                Err(_) => {
                    let format = ninocut_codec::probe_path(&path).map_err(codec_error)?;
                    (format, None)
                }
            };
            let label = container_label(format);
            let mut payload = serde_json::json!({
                "path": path.display().to_string(),
                "format": label,
                "info": info,
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.probe", &payload)
            } else {
                println!("{}: {label}", path.display());
                if let Some(info) = payload.get("info").filter(|value| value.is_object()) {
                    print_media_info_human(info);
                }
                Ok(())
            }
        }
        CodecCommand::Frames {
            input,
            output: output_path,
            audio: audio_output,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let audio_output = audio_output
                .map(|path| session::ensure_within(&record.folder, &path))
                .transpose()?;
            let metadata = std::fs::metadata(&input)
                .map_err(|error| ErrorInfo::io("inspect media", error))?;
            if metadata.len() > MAX_NATIVE_MEDIA_BYTES {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "media file exceeds the 2 GiB native decode limit",
                ));
            }
            let bytes = std::fs::read(&input)
                .map_err(|error| ErrorInfo::io("read media", error))?;
            let format = ninocut_codec::probe_path(&input).map_err(codec_error)?;
            let (frames, decoded_audio) = match format {
                ninocut_codec::ContainerFormat::Avi => {
                    let frames = ninocut_codec::decode_mjpeg_avi(&bytes).map_err(codec_error)?;
                    let audio = if audio_output.is_some() {
                        ninocut_codec::decode_mjpeg_avi_audio(&bytes).map_err(codec_error)?
                    } else {
                        None
                    };
                    (frames, audio)
                }
                ninocut_codec::ContainerFormat::Mp4 => {
                    ninocut_codec::decode_native_mp4(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::MpegTs => {
                    ninocut_codec::decode_mpegts(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Flv => {
                    ninocut_codec::decode_flv(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Webm => {
                    ninocut_codec::decode_native_webm(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Matroska => {
                    ninocut_codec::decode_native_mkv(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Gif => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: animated GIF has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_gif(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::Webp => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: WebP image has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_webp_frames(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::Jpeg => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: JPEG image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_jpeg(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Png => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: PNG image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_png(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Bmp => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: BMP image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_bmp(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Tga => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: TGA image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_tga(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Ico => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: ICO image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_ico(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Cur => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: CUR image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_cur(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Xbm => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: XBM image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_xbm(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Xpm => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: XPM image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_xpm(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Pcx => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: PCX image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_pcx(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Pict => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: PICT image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_pict(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::SunRaster => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: Sun Raster image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_sunraster(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::SgiRgb => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: SGI RGB image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_sgi_rgb(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Xwd => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: XWD image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_xwd(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Dpx => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: DPX image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_dpx(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Cineon => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: Cineon image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_cineon(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Emf => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: EMF image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_emf(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Wmf => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: WMF image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_wmf(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Dds => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: DDS image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_dds(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Ktx2 => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: KTX2 image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_ktx2(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Tiff => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: TIFF image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_tiff(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Exr => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: OpenEXR image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_exr_rgba8(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Hdr => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: HDR image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_hdr_rgba8(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Icns => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: ICNS image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_icns(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Avif => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: AVIF image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_avif(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Heif => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: HEIF/HEIC image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_heif(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Qoi => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: QOI image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_qoi(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Jxl => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: JPEG XL image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_jxl(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Jpeg2000 => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: JPEG 2000 image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_jpeg2000(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Netpbm => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: Netpbm image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_netpbm(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::Psd => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: PSD image has no audio stream; omit --audio",
                        ));
                    }
                    let frame = ninocut_codec::decode_psd(&bytes).map_err(codec_error)?;
                    (vec![frame], None)
                }
                ninocut_codec::ContainerFormat::IvfVp8 => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: VP8 IVF has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_vp8_ivf(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::IvfAv1 => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: AV1 IVF has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_av1_ivf(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::H264 => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: H.264 Annex-B has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_h264_annexb(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::Hevc => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: HEVC Annex-B has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_hevc_annexb(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::ProRes => {
                    ninocut_codec::decode_prores_mov_with_audio(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Dnx => {
                    ninocut_codec::decode_dnx_mov_with_audio(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Mxf => {
                    ninocut_codec::decode_mxf_with_audio(&bytes).map_err(codec_error)?
                }
                ninocut_codec::ContainerFormat::Apv => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: APV has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_apv(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::Mpeg1Video
                | ninocut_codec::ContainerFormat::Mpeg2Video => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: MPEG video has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_mpeg_video(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::OggTheora => {
                    if audio_output.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "codec frames: Ogg Theora has no audio stream; omit --audio",
                        ));
                    }
                    let frames = ninocut_codec::decode_theora_ogv(&bytes).map_err(codec_error)?;
                    (frames, None)
                }
                ninocut_codec::ContainerFormat::Ogg => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec frames: Ogg input is audio-only and has no video frames; use codec ogg to decode it to WAV",
                    ));
                }
                ninocut_codec::ContainerFormat::Ac3 => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec frames: AC-3 input is audio-only and has no video frames; use codec convert to WAV to decode it",
                    ));
                }
                ninocut_codec::ContainerFormat::Eac3 => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec frames: E-AC-3 input is audio-only and has no video frames; use codec convert to WAV to decode it",
                    ));
                }
                ninocut_codec::ContainerFormat::WavPack => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec frames: WavPack input is audio-only and has no video frames; use codec convert to WAV to decode it",
                    ));
                }
                _ => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec frames accepts AVI, MP4, MPEG-TS, FLV, WebM/Matroska, IVF VP8/AV1, H.264 Annex-B, HEVC Annex-B, ProRes MOV, DNx MOV, MXF, APV, MPEG-1/MPEG-2 video, Ogg Theora, animated GIF/WebP, PNG, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT, Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm, or PSD"
                    ));
                }
            };
            let destination = session::ensure_within(&record.folder, &output_path)?;
            ninocut_codec::write_png_sequence(&frames, &destination).map_err(codec_error)?;
            let audio_path = if let Some(audio_output) = audio_output {
                let destination = session_output_path(audio_output, Some(session_id_value))?;
                let audio = decoded_audio.ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        "media file has no PCM16 audio stream".to_string(),
                    )
                })?;
                let wav = ninocut_codec::encode_wav_pcm16(&audio).map_err(codec_error)?;
                write_output_atomically(&destination, &wav, "wav")?;
                Some(destination.display().to_string())
            } else {
                None
            };
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "format": container_label(format),
                "frames": frames.len(),
                "width": frames.first().map(ninocut_codec::Frame::width),
                "height": frames.first().map(ninocut_codec::Frame::height),
                "audio": audio_path,
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.frames", &payload)
            } else {
                println!(
                    "decoded {} frame(s) to {}",
                    frames.len(),
                    destination.display()
                );
                Ok(())
            }
        }
        CodecCommand::H264 {
            input,
            output: output_path,
            fps,
            quality,
            audio,
            audio_codec,
            audio_bitrate,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            let extension = path_extension_lower(&destination);
            let rate = parse_frame_rate(&fps)?;
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            if extension == "h264" {
                if audio.is_some() || audio_codec.is_some() || audio_bitrate.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "codec h264 .h264 raw Annex-B output has no audio; omit --audio, --audio-codec, and --audio-bitrate".to_string(),
                    ));
                }
                let bytes = ninocut_codec::encode_h264_annexb(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                )
                .map_err(codec_error)?;
                write_output_atomically(&destination, &bytes, "h264")?;
                let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
                let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "frames": frames.len(),
                    "width": width,
                    "height": height,
                    "fps": format!("{}/{}", rate.numerator, rate.denominator),
                    "quality": quality,
                    "audio": false,
                    "audio_codec": serde_json::Value::Null,
                    "codec": "h264",
                    "container": "h264",
                    "bytes": bytes.len(),
                });
                attach_session(&mut payload, Some(session_id_value));
                if output.is_json() {
                    return output.success("codec.h264", &payload);
                }
                println!(
                    "wrote {} H.264 Annex-B frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                return Ok(());
            }
            if extension == "ts" {
                let audio = audio
                    .map(|path| session::ensure_within(&record.folder, &path))
                    .transpose()?;
                if audio.is_none() && audio_bitrate.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-bitrate requires --audio".to_string(),
                    ));
                }
                let audio_codec = audio_codec
                    .unwrap_or_else(|| "aac".to_string())
                    .to_ascii_lowercase();
                match audio_codec.as_str() {
                    "aac" => {
                        if audio.is_some() {
                            if let Some(kbps) = audio_bitrate {
                                if !(16..=192).contains(&kbps) {
                                    return Err(ErrorInfo::new(
                                        ErrorCode::InvalidArgument,
                                        format!(
                                            "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    "heaac" => {
                        if audio.is_some() {
                            if let Some(kbps) = audio_bitrate {
                                if !(8..=192).contains(&kbps) {
                                    return Err(ErrorInfo::new(
                                        ErrorCode::InvalidArgument,
                                        format!(
                                            "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    "pcm" => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "--audio-codec pcm is not supported for .ts output; use aac or heaac",
                        ));
                    }
                    other => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-codec must be aac or heaac for .ts output, got '{other}'"
                            ),
                        ));
                    }
                }
                let audio_buffer = audio
                    .as_ref()
                    .map(|path| {
                        let raw = std::fs::read(path)
                            .map_err(|error| ErrorInfo::io("read H.264 MPEG-TS audio", error))?;
                        ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                    })
                    .transpose()?;
                let audio_input = audio_buffer.as_ref().map(|buffer| {
                    ninocut_codec::MpegTsAudio {
                        audio: buffer,
                        codec: if audio_codec == "heaac" {
                            ninocut_codec::MpegTsAudioCodec::HeAacV1
                        } else {
                            ninocut_codec::MpegTsAudioCodec::AacLc
                        },
                        bitrate_kbps: audio_bitrate,
                    }
                });
                let bytes = ninocut_codec::encode_h264_mpegts(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    audio_input,
                )
                .map_err(codec_error)?;
                write_output_atomically(&destination, &bytes, "ts")?;
                let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
                let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "frames": frames.len(),
                    "width": width,
                    "height": height,
                    "fps": format!("{}/{}", rate.numerator, rate.denominator),
                    "quality": quality,
                    "audio": audio.is_some(),
                    "audio_codec": if audio.is_some() {
                        Some(audio_codec.as_str())
                    } else {
                        None
                    },
                    "codec": "h264",
                    "container": "mpegts",
                    "bytes": bytes.len(),
                });
                if let Some(kbps) = audio_bitrate {
                    payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
                }
                if audio.is_some() {
                    match audio_codec.as_str() {
                        "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                        "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                        _ => {}
                    }
                }
                attach_session(&mut payload, Some(session_id_value));
                if output.is_json() {
                    return output.success("codec.h264", &payload);
                }
                println!(
                    "wrote {} H.264 MPEG-TS frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                return Ok(());
            }
            if extension == "flv" {
                let audio = audio
                    .map(|path| session::ensure_within(&record.folder, &path))
                    .transpose()?;
                if audio.is_none() && audio_bitrate.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-bitrate requires --audio".to_string(),
                    ));
                }
                let audio_codec = audio_codec
                    .unwrap_or_else(|| "aac".to_string())
                    .to_ascii_lowercase();
                match audio_codec.as_str() {
                    "aac" => {
                        if audio.is_some() {
                            if let Some(kbps) = audio_bitrate {
                                if !(16..=192).contains(&kbps) {
                                    return Err(ErrorInfo::new(
                                        ErrorCode::InvalidArgument,
                                        format!(
                                            "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    "heaac" => {
                        if audio.is_some() {
                            if let Some(kbps) = audio_bitrate {
                                if !(8..=192).contains(&kbps) {
                                    return Err(ErrorInfo::new(
                                        ErrorCode::InvalidArgument,
                                        format!(
                                            "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    "pcm" => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "--audio-codec pcm is not supported for .flv output; use aac or heaac",
                        ));
                    }
                    other => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "--audio-codec must be aac or heaac for .flv output, got '{other}'"
                            ),
                        ));
                    }
                }
                let audio_buffer = audio
                    .as_ref()
                    .map(|path| {
                        let raw = std::fs::read(path)
                            .map_err(|error| ErrorInfo::io("read H.264 FLV audio", error))?;
                        ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                    })
                    .transpose()?;
                let audio_input = audio_buffer.as_ref().map(|buffer| {
                    ninocut_codec::FlvAudio {
                        audio: buffer,
                        codec: if audio_codec == "heaac" {
                            ninocut_codec::FlvAudioCodec::HeAacV1
                        } else {
                            ninocut_codec::FlvAudioCodec::AacLc
                        },
                        bitrate_kbps: audio_bitrate,
                    }
                });
                let bytes = ninocut_codec::encode_h264_flv(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    audio_input,
                )
                .map_err(codec_error)?;
                write_output_atomically(&destination, &bytes, "flv")?;
                let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
                let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "frames": frames.len(),
                    "width": width,
                    "height": height,
                    "fps": format!("{}/{}", rate.numerator, rate.denominator),
                    "quality": quality,
                    "audio": audio.is_some(),
                    "audio_codec": if audio.is_some() {
                        Some(audio_codec.as_str())
                    } else {
                        None
                    },
                    "codec": "h264",
                    "container": "flv",
                    "bytes": bytes.len(),
                });
                if let Some(kbps) = audio_bitrate {
                    payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
                }
                if audio.is_some() {
                    match audio_codec.as_str() {
                        "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                        "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                        _ => {}
                    }
                }
                attach_session(&mut payload, Some(session_id_value));
                if output.is_json() {
                    return output.success("codec.h264", &payload);
                }
                println!(
                    "wrote {} H.264 FLV frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                return Ok(());
            }
            if extension == "mkv" {
                let audio = audio
                    .map(|path| session::ensure_within(&record.folder, &path))
                    .transpose()?;
                if audio.is_none() && (audio_codec.is_some() || audio_bitrate.is_some()) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-codec and --audio-bitrate require --audio for .mkv output"
                            .to_string(),
                    ));
                }
                let audio_codec = audio_codec
                    .unwrap_or_else(|| "aac".to_string())
                    .to_ascii_lowercase();
                let audio_buffer = audio
                    .as_ref()
                    .map(|path| {
                        let raw = std::fs::read(path)
                            .map_err(|error| ErrorInfo::io("read H.264 Matroska audio", error))?;
                        ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                    })
                    .transpose()?;
                let audio_config = match audio_buffer.as_ref() {
                    Some(buffer) => {
                        let codec = parse_mkv_audio_codec(&audio_codec)?;
                        Some(mkv_audio_config(
                            buffer,
                            codec,
                            quality,
                            None,
                            audio_bitrate,
                        )?)
                    }
                    None => None,
                };
                let bytes = ninocut_codec::encode_mkv(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    ninocut_codec::MkvVideoCodec::H264,
                    quality,
                    audio_config,
                )
                .map_err(codec_error)?;
                write_output_atomically(&destination, &bytes, "mkv")?;
                let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
                let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "frames": frames.len(),
                    "width": width,
                    "height": height,
                    "fps": format!("{}/{}", rate.numerator, rate.denominator),
                    "quality": quality,
                    "audio": audio.is_some(),
                    "audio_codec": if audio.is_some() {
                        Some(audio_codec.as_str())
                    } else {
                        None
                    },
                    "codec": "h264",
                    "container": "matroska",
                    "bytes": bytes.len(),
                });
                if let Some(kbps) = audio_bitrate {
                    payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
                }
                if audio.is_some() {
                    match audio_codec.as_str() {
                        "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                        "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                        _ => {}
                    }
                }
                attach_session(&mut payload, Some(session_id_value));
                if output.is_json() {
                    return output.success("codec.h264", &payload);
                }
                println!(
                    "wrote {} H.264 Matroska frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                return Ok(());
            }
            let audio = audio
                .map(|path| session::ensure_within(&record.folder, &path))
                .transpose()?;
            let audio_buffer = audio
                .as_ref()
                .map(|path| {
                    let raw = std::fs::read(path)
                        .map_err(|error| ErrorInfo::io("read H.264 MP4 audio", error))?;
                    ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                })
                .transpose()?;
            let audio_codec = audio_codec
                .unwrap_or_else(|| "aac".to_string())
                .to_ascii_lowercase();
            if audio.is_none() && audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate requires --audio".to_string(),
                ));
            }
            if audio.is_some() {
                match audio_codec.as_str() {
                    "aac" => {
                        if let Some(kbps) = audio_bitrate {
                            if !(16..=192).contains(&kbps) {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    format!(
                                        "--audio-bitrate for AAC-LC must be between 16 and 192 kbps, got {kbps}"
                                    ),
                                ));
                            }
                        }
                    }
                    "heaac" => {
                        if let Some(kbps) = audio_bitrate {
                            if !(8..=192).contains(&kbps) {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    format!(
                                        "--audio-bitrate for HE-AAC must be between 8 and 192 kbps, got {kbps}"
                                    ),
                                ));
                            }
                        }
                    }
                    "pcm" => {
                        if audio_bitrate.is_some() {
                            return Err(ErrorInfo::new(
                                ErrorCode::InvalidArgument,
                                "--audio-bitrate is not supported for pcm audio".to_string(),
                            ));
                        }
                    }
                    other => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!("--audio-codec must be aac, heaac, or pcm, got '{other}'"),
                        ));
                    }
                }
            }
            let bytes = match (audio_buffer.as_ref(), audio_codec.as_str()) {
                (None, _) => ninocut_codec::encode_h264_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    None,
                )
                .map_err(codec_error)?,
                (Some(buffer), "aac") => match audio_bitrate {
                    Some(kbps) => ninocut_codec::encode_h264_aac_mp4_with_bitrate(
                        &frames,
                        rate.numerator,
                        rate.denominator,
                        quality,
                        buffer,
                        kbps * 1_000,
                    )
                    .map_err(codec_error)?,
                    None => ninocut_codec::encode_h264_aac_mp4(
                        &frames,
                        rate.numerator,
                        rate.denominator,
                        quality,
                        buffer,
                    )
                    .map_err(codec_error)?,
                },
                (Some(buffer), "heaac") => {
                    let kbps = audio_bitrate.unwrap_or(96);
                    ninocut_codec::encode_h264_heaac_mp4(
                        &frames,
                        rate.numerator,
                        rate.denominator,
                        quality,
                        buffer,
                        kbps,
                    )
                    .map_err(codec_error)?
                }
                (Some(buffer), "pcm") => ninocut_codec::encode_h264_mp4(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    Some(buffer),
                )
                .map_err(codec_error)?,
                (Some(_), other) => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("--audio-codec must be aac, heaac, or pcm, got '{other}'"),
                    ));
                }
            };
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create H.264 MP4 output directory", error))?;
            }
            let temporary = destination.with_extension("h264.mp4.tmp");
            std::fs::write(&temporary, &bytes)
                .map_err(|error| ErrorInfo::io("write H.264 MP4", error))?;
            std::fs::rename(&temporary, &destination)
                .map_err(|error| ErrorInfo::io("finish H.264 MP4", error))?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "quality": quality,
                "audio": audio.is_some(),
                "audio_codec": if audio.is_some() { Some(audio_codec.as_str()) } else { None },
                "codec": "h264",
                "bytes": bytes.len(),
            });
            if let Some(kbps) = audio_bitrate {
                payload["audio_bitrate_kbps"] = serde_json::json!(kbps);
            }
            if audio.is_some() {
                match audio_codec.as_str() {
                    "aac" => payload["audio_profile"] = serde_json::json!("aac_lc"),
                    "heaac" => payload["audio_profile"] = serde_json::json!("heaac_v1"),
                    _ => {}
                }
            }
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.h264", &payload)
            } else {
                println!(
                    "wrote {} H.264 frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                Ok(())
            }
        }
        CodecCommand::Webm {
            input,
            output: output_path,
            fps,
            quality,
            video_codec,
            audio,
            audio_quality,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let rate = parse_frame_rate(&fps)?;
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            let audio = audio
                .map(|path| session::ensure_within(&record.folder, &path))
                .transpose()?;
            let audio_buffer = audio
                .as_ref()
                .map(|path| {
                    let raw = std::fs::read(path)
                        .map_err(|error| ErrorInfo::io("read WebM audio", error))?;
                    ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                })
                .transpose()?;
            let bytes = match (video_codec.as_str(), audio_buffer.as_ref()) {
                ("av1", Some(buffer)) => ninocut_codec::encode_av1_opus_webm(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    audio_quality,
                )
                .map_err(codec_error)?,
                ("av1", None) => ninocut_codec::encode_av1_webm(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                )
                .map_err(codec_error)?,
                ("vp9", Some(buffer)) => ninocut_codec::encode_vp9_opus_webm(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    buffer,
                    audio_quality,
                )
                .map_err(codec_error)?,
                _ => ninocut_codec::encode_vp9_webm(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                )
                .map_err(codec_error)?,
            };
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create WebM output directory", error))?;
            }
            let temporary = destination.with_extension("webm.tmp");
            std::fs::write(&temporary, &bytes)
                .map_err(|error| ErrorInfo::io("write WebM", error))?;
            std::fs::rename(&temporary, &destination)
                .map_err(|error| ErrorInfo::io("finish WebM", error))?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "quality": quality,
                "audio": audio.is_some(),
                "audio_codec": if audio.is_some() { Some("opus") } else { None },
                "audio_quality": if audio.is_some() { Some(audio_quality) } else { None },
                "codec": video_codec,
                "bytes": bytes.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.webm", &payload)
            } else {
                println!(
                    "wrote {} {} frame(s) to {} ({} bytes)",
                    frames.len(),
                    video_codec.to_ascii_uppercase(),
                    destination.display(),
                    bytes.len()
                );
                Ok(())
            }
        }
        CodecCommand::Mkv {
            input,
            output: output_path,
            fps,
            quality,
            video_codec,
            audio,
            audio_codec,
            audio_bitrate,
            audio_quality,
        } => dispatch_codec_mkv(
            input,
            output_path,
            &fps,
            quality,
            &video_codec,
            audio,
            audio_codec.as_deref(),
            audio_bitrate,
            audio_quality,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Mp4 {
            input,
            output: output_path,
            fps,
            quality,
            audio,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let rate = parse_frame_rate(&fps)?;
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            let audio = audio
                .map(|path| session::ensure_within(&record.folder, &path))
                .transpose()?;
            let audio_buffer = audio
                .as_ref()
                .map(|path| {
                    let raw = std::fs::read(path)
                        .map_err(|error| ErrorInfo::io("read MP4 audio", error))?;
                    ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                })
                .transpose()?;
            let bytes = ninocut_codec::encode_mjpeg_mp4(
                &frames,
                rate.numerator,
                rate.denominator,
                quality,
                audio_buffer.as_ref(),
            )
            .map_err(codec_error)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create MP4 output directory", error))?;
            }
            let temporary = destination.with_extension("mp4.tmp");
            std::fs::write(&temporary, &bytes)
                .map_err(|error| ErrorInfo::io("write MP4", error))?;
            std::fs::rename(&temporary, &destination)
                .map_err(|error| ErrorInfo::io("finish MP4", error))?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "quality": quality,
                "audio": audio.is_some(),
                "bytes": bytes.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.mp4", &payload)
            } else {
                println!(
                    "wrote {} frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                Ok(())
            }
        }
        CodecCommand::Avi {
            input,
            output: output_path,
            fps,
            quality,
            audio,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let rate = parse_frame_rate(&fps)?;
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            let audio = audio
                .map(|path| session::ensure_within(&record.folder, &path))
                .transpose()?;
            let audio_buffer = audio
                .as_ref()
                .map(|path| {
                    let raw = std::fs::read(path)
                        .map_err(|error| ErrorInfo::io("read AVI audio", error))?;
                    ninocut_codec::decode_wav_pcm16(&raw).map_err(codec_error)
                })
                .transpose()?;
            let bytes = match audio_buffer.as_ref() {
                Some(audio) => ninocut_codec::encode_mjpeg_avi_with_audio(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                    audio,
                ),
                None => ninocut_codec::encode_mjpeg_avi(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    quality,
                ),
            }
            .map_err(codec_error)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create AVI output directory", error))?;
            }
            let temporary = destination.with_extension("avi.tmp");
            std::fs::write(&temporary, &bytes)
                .map_err(|error| ErrorInfo::io("write AVI", error))?;
            std::fs::rename(&temporary, &destination)
                .map_err(|error| ErrorInfo::io("finish AVI", error))?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "quality": quality,
                "audio": audio.is_some(),
                "bytes": bytes.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.avi", &payload)
            } else {
                println!(
                    "wrote {} frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                Ok(())
            }
        }
        CodecCommand::Apng {
            input,
            output: output_path,
            fps,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let rate = parse_frame_rate(&fps)?;
            if rate.numerator > u32::from(u16::MAX) || rate.denominator > u32::from(u16::MAX) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "APNG frame delay exceeds 16-bit numerator/denominator",
                ));
            }
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            let bytes = ninocut_codec::encode_apng(
                &frames,
                rate.denominator as u16,
                rate.numerator as u16,
            )
            .map_err(codec_error)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create APNG output directory", error))?;
            }
            let temporary = destination.with_extension("apng.tmp");
            std::fs::write(&temporary, &bytes)
                .map_err(|error| ErrorInfo::io("write APNG", error))?;
            std::fs::rename(&temporary, &destination)
                .map_err(|error| ErrorInfo::io("finish APNG", error))?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "bytes": bytes.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.apng", &payload)
            } else {
                println!(
                    "wrote {} frame(s) to {} ({} bytes)",
                    frames.len(),
                    destination.display(),
                    bytes.len()
                );
                Ok(())
            }
        }
        CodecCommand::Gif {
            input,
            output: output_path,
            fps,
            once,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if path_extension_lower(&destination) != "gif" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec gif output {} must use the .gif extension",
                        destination.display()
                    ),
                ));
            }
            let rate = parse_frame_rate(&fps)?;
            let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
            let loop_forever = !once;
            let bytes = ninocut_codec::encode_gif(
                &frames,
                rate.numerator,
                rate.denominator,
                loop_forever,
            )
            .map_err(codec_error)?;
            write_output_atomically(&destination, &bytes, "gif")?;
            let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
            let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "frames": frames.len(),
                "width": width,
                "height": height,
                "fps": format!("{}/{}", rate.numerator, rate.denominator),
                "loop_forever": loop_forever,
                "bytes": bytes.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.gif", &payload)
            } else {
                println!(
                    "wrote {} animated GIF frame(s) to {} ({}x{}, {} bytes, loop={})",
                    frames.len(),
                    destination.display(),
                    width,
                    height,
                    bytes.len(),
                    if loop_forever { "forever" } else { "once" }
                );
                Ok(())
            }
        }
        CodecCommand::Jpeg {
            input,
            output: output_path,
            quality,
        } => dispatch_codec_jpeg(
            input,
            output_path,
            quality,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Ogg {
            input,
            output: output_path,
            quality,
            codec,
            stream,
            serial,
        } => dispatch_codec_ogg(
            input,
            output_path,
            quality,
            &codec,
            stream,
            serial,
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Convert {
            input,
            output: output_path,
            quality,
            bitrate,
            codec,
            bit_depth,
            hotspot,
        } => dispatch_codec_convert(
            input,
            output_path,
            quality,
            bitrate,
            codec.as_deref(),
            bit_depth.as_deref(),
            hotspot.as_deref(),
            &record,
            session_id_value,
            output,
        ),
        CodecCommand::Webp {
            input,
            output: output_path,
            fps,
            quality,
            lossy,
            once,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            let input_extension = path_extension_lower(&input);
            let output_extension = path_extension_lower(&destination);
            validate_quality_flag(quality, "--quality")?;
            let rate = parse_frame_rate(&fps)?;
            let input_is_directory = std::fs::metadata(&input)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("WebP input does not exist: {}", input.display()),
                        )
                    } else {
                        ErrorInfo::io("inspect WebP input", error)
                    }
                })?
                .is_dir();
            if input_is_directory {
                if output_extension != "webp" {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "codec webp PNG sequence input requires a .webp output, got {}",
                            destination.display()
                        ),
                    ));
                }
                let frames = ninocut_codec::read_png_sequence(&input).map_err(codec_error)?;
                let loop_forever = !once;
                let lossless = !lossy;
                let encoded = ninocut_codec::encode_webp_animation(
                    &frames,
                    rate.numerator,
                    rate.denominator,
                    loop_forever,
                    quality,
                    lossless,
                )
                .map_err(codec_error)?;
                write_output_atomically(&destination, &encoded, "webp")?;
                let width = frames.first().map(ninocut_codec::Frame::width).unwrap_or(0);
                let height = frames.first().map(ninocut_codec::Frame::height).unwrap_or(0);
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "direction": "encode",
                    "animated": true,
                    "frames": frames.len(),
                    "width": width,
                    "height": height,
                    "fps": format!("{}/{}", rate.numerator, rate.denominator),
                    "quality": quality,
                    "lossless": lossless,
                    "loop_forever": loop_forever,
                    "bytes": encoded.len(),
                });
                attach_session(&mut payload, Some(session_id_value));
                if output.is_json() {
                    output.success("codec.webp", &payload)
                } else {
                    println!(
                        "encode animated WebP {} -> {} ({} frame(s), {}x{}, {} bytes)",
                        input.display(),
                        destination.display(),
                        frames.len(),
                        width,
                        height,
                        encoded.len()
                    );
                    Ok(())
                }
            } else {
                match (input_extension.as_str(), output_extension.as_str()) {
                    ("png", "webp") => {
                        let raw = read_codec_input(&input, "PNG input")?;
                        let frame = ninocut_codec::decode_png(&raw).map_err(codec_error)?;
                        let width = frame.width();
                        let height = frame.height();
                        let lossless = !lossy;
                        let encoded = if lossy {
                            ninocut_codec::encode_webp_lossy(&frame, quality)
                                .map_err(codec_error)?
                        } else {
                            ninocut_codec::encode_webp(&frame).map_err(codec_error)?
                        };
                        write_output_atomically(&destination, &encoded, "webp")?;
                        let mut payload = serde_json::json!({
                            "input": input.display().to_string(),
                            "output": destination.display().to_string(),
                            "direction": "encode",
                            "animated": false,
                            "frames": 1,
                            "width": width,
                            "height": height,
                            "quality": quality,
                            "lossless": lossless,
                            "bytes": encoded.len(),
                        });
                        attach_session(&mut payload, Some(session_id_value));
                        if output.is_json() {
                            output.success("codec.webp", &payload)
                        } else {
                            println!(
                                "encode {} WebP image {} -> {} ({}x{}, {} bytes)",
                                if lossy { "lossy" } else { "lossless" },
                                input.display(),
                                destination.display(),
                                width,
                                height,
                                encoded.len()
                            );
                            Ok(())
                        }
                    }
                    ("webp", "png") => {
                        let raw = read_codec_input(&input, "WebP input")?;
                        let frame = match ninocut_codec::decode_webp(&raw) {
                            Ok(frame) => frame,
                            Err(primary) => match ninocut_codec::decode_webp_frames(&raw) {
                                Ok(mut frames) if !frames.is_empty() => frames.remove(0),
                                _ => return Err(codec_error(primary)),
                            },
                        };
                        let width = frame.width();
                        let height = frame.height();
                        let encoded = ninocut_codec::encode_png(&frame).map_err(codec_error)?;
                        write_output_atomically(&destination, &encoded, "png")?;
                        let mut payload = serde_json::json!({
                            "input": input.display().to_string(),
                            "output": destination.display().to_string(),
                            "direction": "decode",
                            "frames": 1,
                            "width": width,
                            "height": height,
                            "bytes": encoded.len(),
                        });
                        attach_session(&mut payload, Some(session_id_value));
                        if output.is_json() {
                            output.success("codec.webp", &payload)
                        } else {
                            println!(
                                "decode WebP first frame {} -> {} ({}x{}, {} bytes)",
                                input.display(),
                                destination.display(),
                                width,
                                height,
                                encoded.len()
                            );
                            Ok(())
                        }
                    }
                    _ => Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "codec webp supports PNG/PNG-sequence input -> .webp output or WebP input -> .png output, got {} -> {}",
                            input.display(),
                            destination.display()
                        ),
                    )),
                }
            }
        }
        CodecCommand::Mp3 {
            input,
            output: output_path,
            mode,
            bitrate,
            quality,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            let input_extension = path_extension_lower(&input);
            let output_extension = path_extension_lower(&destination);
            match (input_extension.as_str(), output_extension.as_str()) {
                ("wav", "mp3") => {
                    let mode = mode.to_ascii_lowercase();
                    match mode.as_str() {
                        "cbr" => {
                            if quality.is_some() {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    "--quality is incompatible with --mode cbr; use --mode vbr or omit --quality",
                                ));
                            }
                            let bitrate = bitrate.unwrap_or(192);
                            if !(32..=320).contains(&bitrate) {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    format!("--bitrate must be between 32 and 320 kbps, got {bitrate}"),
                                ));
                            }
                            let raw = read_codec_input(&input, "WAV input")?;
                            let extended = ninocut_codec::decode_wav_pcm_extended(&raw)
                                .map_err(codec_error)?;
                            let audio = extended_audio_to_buffer(&extended).map_err(codec_error)?;
                            let encoded =
                                ninocut_codec::encode_mp3(&audio, bitrate).map_err(codec_error)?;
                            write_output_atomically(&destination, &encoded, "mp3")?;
                            let mut payload = serde_json::json!({
                                "input": input.display().to_string(),
                                "output": destination.display().to_string(),
                                "direction": "encode",
                                "mode": "cbr",
                                "bitrate_kbps": bitrate,
                                "sample_rate": audio.sample_rate(),
                                "channels": audio.channels(),
                                "frames": audio_sample_frames(&audio),
                                "bytes": encoded.len(),
                            });
                            attach_session(&mut payload, Some(session_id_value));
                            if output.is_json() {
                                output.success("codec.mp3", &payload)
                            } else {
                                println!(
                                    "encode CBR MP3 {} -> {} ({} Hz, {} ch, {} frames, {} kbps, {} bytes)",
                                    input.display(),
                                    destination.display(),
                                    audio.sample_rate(),
                                    audio.channels(),
                                    audio_sample_frames(&audio),
                                    bitrate,
                                    encoded.len()
                                );
                                Ok(())
                            }
                        }
                        "vbr" => {
                            if bitrate.is_some() {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    "--bitrate is incompatible with --mode vbr; use --mode cbr or omit --bitrate",
                                ));
                            }
                            let quality = quality.unwrap_or(4);
                            if quality > 9 {
                                return Err(ErrorInfo::new(
                                    ErrorCode::InvalidArgument,
                                    format!("--quality must be between 0 and 9, got {quality}"),
                                ));
                            }
                            let raw = read_codec_input(&input, "WAV input")?;
                            let extended = ninocut_codec::decode_wav_pcm_extended(&raw)
                                .map_err(codec_error)?;
                            let audio = extended_audio_to_buffer(&extended).map_err(codec_error)?;
                            let encoded =
                                ninocut_codec::encode_mp3_vbr(&audio, quality).map_err(codec_error)?;
                            write_output_atomically(&destination, &encoded, "mp3")?;
                            let mut payload = serde_json::json!({
                                "input": input.display().to_string(),
                                "output": destination.display().to_string(),
                                "direction": "encode",
                                "mode": "vbr",
                                "quality": quality,
                                "sample_rate": audio.sample_rate(),
                                "channels": audio.channels(),
                                "frames": audio_sample_frames(&audio),
                                "bytes": encoded.len(),
                            });
                            attach_session(&mut payload, Some(session_id_value));
                            if output.is_json() {
                                output.success("codec.mp3", &payload)
                            } else {
                                println!(
                                    "encode VBR MP3 {} -> {} ({} Hz, {} ch, {} frames, quality={}, {} bytes)",
                                    input.display(),
                                    destination.display(),
                                    audio.sample_rate(),
                                    audio.channels(),
                                    audio_sample_frames(&audio),
                                    quality,
                                    encoded.len()
                                );
                                Ok(())
                            }
                        }
                        _ => Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!("--mode must be cbr or vbr, got '{mode}'"),
                        )),
                    }
                }
                ("mp3", "wav") => {
                    let raw = read_codec_input(&input, "MP3 input")?;
                    let audio = ninocut_codec::decode_mp3(&raw).map_err(codec_error)?;
                    let encoded = ninocut_codec::encode_wav_pcm16(&audio).map_err(codec_error)?;
                    write_output_atomically(&destination, &encoded, "wav")?;
                    let mut payload = serde_json::json!({
                        "input": input.display().to_string(),
                        "output": destination.display().to_string(),
                        "direction": "decode",
                        "sample_rate": audio.sample_rate(),
                        "channels": audio.channels(),
                        "frames": audio_sample_frames(&audio),
                        "bytes": encoded.len(),
                    });
                    attach_session(&mut payload, Some(session_id_value));
                    if output.is_json() {
                        output.success("codec.mp3", &payload)
                    } else {
                        println!(
                            "decode MP3 {} -> {} ({} Hz, {} ch, {} frames, {} bytes)",
                            input.display(),
                            destination.display(),
                            audio.sample_rate(),
                            audio.channels(),
                            audio_sample_frames(&audio),
                            encoded.len()
                        );
                        Ok(())
                    }
                }
                _ => Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec mp3 supports WAV input -> .mp3 output or MP3 input -> .wav output, got {} -> {}",
                        input.display(),
                        destination.display()
                    ),
                )),
            }
        }
        CodecCommand::Flac {
            input,
            output: output_path,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            let input_extension = path_extension_lower(&input);
            let output_extension = path_extension_lower(&destination);
            let (direction, audio, encoded, output_kind) =
                match (input_extension.as_str(), output_extension.as_str()) {
                    ("wav", "flac" | "m4a" | "mp4") => {
                        let raw = read_codec_input(&input, "WAV input")?;
                        let audio = ninocut_codec::decode_wav_pcm_extended(&raw)
                            .map_err(codec_error)?;
                        let legacy_profile = audio.bits_per_sample == 16
                            && (1..=2).contains(&audio.channels)
                            && (8_000..=96_000).contains(&audio.sample_rate);
                        let encoded = match output_extension.as_str() {
                            "flac" if legacy_profile => {
                                let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
                                ninocut_codec::encode_flac(&buffer).map_err(codec_error)?
                            }
                            "flac" => {
                                ninocut_codec::encode_flac_extended(&audio).map_err(codec_error)?
                            }
                            "m4a" => ninocut_codec::encode_flac_m4a_extended(&audio)
                                .map_err(codec_error)?,
                            _ => ninocut_codec::encode_flac_mp4_extended(&audio)
                                .map_err(codec_error)?,
                        };
                        ("encode", audio, encoded, output_extension.as_str())
                    }
                    ("flac" | "m4a" | "mp4", "wav") => {
                        let raw = read_codec_input(&input, "FLAC input")?;
                        let audio = if input_extension == "flac" {
                            ninocut_codec::decode_flac_extended(&raw).map_err(codec_error)?
                        } else {
                            ninocut_codec::decode_flac_m4a_extended(&raw).map_err(codec_error)?
                        };
                        let encoded = ninocut_codec::encode_wav_pcm_extended(&audio)
                            .map_err(codec_error)?;
                        ("decode", audio, encoded, "wav")
                    }
                    _ => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "codec flac supports WAV input -> .flac/.m4a/.mp4 output or FLAC/FLAC-in-MP4/M4A input -> .wav output, got {} -> {}",
                                input.display(),
                                destination.display()
                            ),
                        ));
                    }
                };
            write_output_atomically(&destination, &encoded, output_kind)?;
            let channels = usize::from(audio.channels).max(1);
            let frames = audio.samples_interleaved_i32.len() / channels;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": direction,
                "sample_rate": audio.sample_rate,
                "channels": audio.channels,
                "bits_per_sample": audio.bits_per_sample,
                "frames": frames,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.flac", &payload)
            } else {
                println!(
                    "{} FLAC {} -> {} ({} Hz, {} ch, {}-bit, {} frames, {} bytes)",
                    direction,
                    input.display(),
                    destination.display(),
                    audio.sample_rate,
                    audio.channels,
                    audio.bits_per_sample,
                    frames,
                    encoded.len()
                );
                Ok(())
            }
        }
        CodecCommand::Alac {
            input,
            output: output_path,
        } => {
            let input = session::ensure_within(&record.folder, &input)?;
            let destination = session::ensure_within(&record.folder, &output_path)?;
            let input_extension = path_extension_lower(&input);
            let output_extension = path_extension_lower(&destination);
            let (direction, audio, encoded, output_kind) =
                match (input_extension.as_str(), output_extension.as_str()) {
                    ("wav", "m4a" | "mp4") => {
                        let raw = read_codec_input(&input, "WAV input")?;
                        let extended = ninocut_codec::decode_wav_pcm_extended(&raw)
                            .map_err(codec_error)?;
                        let alac = extended_audio_to_alac(&extended);
                        let encoded = match output_extension.as_str() {
                            "m4a" => ninocut_codec::encode_alac_m4a_extended(&alac)
                                .map_err(codec_error)?,
                            _ => ninocut_codec::encode_alac_mp4_extended(&alac)
                                .map_err(codec_error)?,
                        };
                        ("encode", extended, encoded, output_extension.as_str())
                    }
                    ("m4a" | "mp4", "wav") => {
                        let raw = read_codec_input(&input, "ALAC input")?;
                        let alac = ninocut_codec::decode_alac_m4a_extended(&raw)
                            .map_err(codec_error)?;
                        let audio = alac_audio_to_extended(&alac);
                        let encoded = ninocut_codec::encode_wav_pcm_extended(&audio)
                            .map_err(codec_error)?;
                        ("decode", audio, encoded, "wav")
                    }
                    _ => {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "codec alac supports WAV input -> .m4a/.mp4 output or ALAC-in-MP4/M4A input -> .wav output, got {} -> {}",
                                input.display(),
                                destination.display()
                            ),
                        ));
                    }
                };
            write_output_atomically(&destination, &encoded, output_kind)?;
            let channels = usize::from(audio.channels).max(1);
            let frames = audio.samples_interleaved_i32.len() / channels;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": direction,
                "sample_rate": audio.sample_rate,
                "channels": audio.channels,
                "bits_per_sample": audio.bits_per_sample,
                "frames": frames,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id_value));
            if output.is_json() {
                output.success("codec.alac", &payload)
            } else {
                println!(
                    "{} ALAC {} -> {} ({} Hz, {} ch, {}-bit, {} frames, {} bytes)",
                    direction,
                    input.display(),
                    destination.display(),
                    audio.sample_rate,
                    audio.channels,
                    audio.bits_per_sample,
                    frames,
                    encoded.len()
                );
                Ok(())
            }
        }
    }
}

fn container_label(format: ninocut_codec::ContainerFormat) -> &'static str {
    match format {
        ninocut_codec::ContainerFormat::Png => "png",
        ninocut_codec::ContainerFormat::PngSequence => "png-sequence",
        ninocut_codec::ContainerFormat::Gif => "gif",
        ninocut_codec::ContainerFormat::Webp => "webp",
        ninocut_codec::ContainerFormat::Jpeg => "jpeg",
        ninocut_codec::ContainerFormat::Wav => "wav",
        ninocut_codec::ContainerFormat::Aiff => "aiff",
        ninocut_codec::ContainerFormat::Aifc => "aifc",
        ninocut_codec::ContainerFormat::Caf => "caf",
        ninocut_codec::ContainerFormat::Bmp => "bmp",
        ninocut_codec::ContainerFormat::Dds => "dds",
        ninocut_codec::ContainerFormat::Ktx2 => "ktx2",
        ninocut_codec::ContainerFormat::Tga => "tga",
        ninocut_codec::ContainerFormat::Ico => "ico",
        ninocut_codec::ContainerFormat::Cur => "cur",
        ninocut_codec::ContainerFormat::Xbm => "xbm",
        ninocut_codec::ContainerFormat::Xpm => "xpm",
        ninocut_codec::ContainerFormat::Pcx => "pcx",
        ninocut_codec::ContainerFormat::Pict => "pict",
        ninocut_codec::ContainerFormat::SunRaster => "sunraster",
        ninocut_codec::ContainerFormat::SgiRgb => "sgi",
        ninocut_codec::ContainerFormat::Xwd => "xwd",
        ninocut_codec::ContainerFormat::Dpx => "dpx",
        ninocut_codec::ContainerFormat::Cineon => "cineon",
        ninocut_codec::ContainerFormat::Emf => "emf",
        ninocut_codec::ContainerFormat::Wmf => "wmf",
        ninocut_codec::ContainerFormat::Tiff => "tiff",
        ninocut_codec::ContainerFormat::Exr => "exr",
        ninocut_codec::ContainerFormat::Hdr => "hdr",
        ninocut_codec::ContainerFormat::Icns => "icns",
        ninocut_codec::ContainerFormat::Avif => "avif",
        ninocut_codec::ContainerFormat::Heif => "heif",
        ninocut_codec::ContainerFormat::Qoi => "qoi",
        ninocut_codec::ContainerFormat::Jxl => "jxl",
        ninocut_codec::ContainerFormat::Jpeg2000 => "jpeg2000",
        ninocut_codec::ContainerFormat::Netpbm => "netpbm",
        ninocut_codec::ContainerFormat::Psd => "psd",
        ninocut_codec::ContainerFormat::Avi => "avi",
        ninocut_codec::ContainerFormat::Mp4 => "mp4",
        ninocut_codec::ContainerFormat::MpegTs => "mpegts",
        ninocut_codec::ContainerFormat::Flv => "flv",
        ninocut_codec::ContainerFormat::Mp3 => "mp3",
        ninocut_codec::ContainerFormat::AacAdts => "aac-adts",
        ninocut_codec::ContainerFormat::Ac3 => "ac3",
        ninocut_codec::ContainerFormat::Eac3 => "eac3",
        ninocut_codec::ContainerFormat::WavPack => "wavpack",
        ninocut_codec::ContainerFormat::Flac => "flac",
        ninocut_codec::ContainerFormat::Webm => "webm",
        ninocut_codec::ContainerFormat::Matroska => "matroska",
        ninocut_codec::ContainerFormat::Ogg => "ogg",
        ninocut_codec::ContainerFormat::IvfVp8 => "ivf-vp8",
        ninocut_codec::ContainerFormat::IvfAv1 => "ivf-av1",
        ninocut_codec::ContainerFormat::H264 => "h264",
        ninocut_codec::ContainerFormat::Hevc => "hevc",
        ninocut_codec::ContainerFormat::ProRes => "prores",
        ninocut_codec::ContainerFormat::Dnx => "dnx",
        ninocut_codec::ContainerFormat::Mxf => "mxf",
        ninocut_codec::ContainerFormat::Apv => "apv",
        ninocut_codec::ContainerFormat::Mpeg1Video => "mpeg1video",
        ninocut_codec::ContainerFormat::Mpeg2Video => "mpeg2video",
        ninocut_codec::ContainerFormat::OggTheora => "ogg-theora",
        ninocut_codec::ContainerFormat::Unknown => "unknown",
    }
}

fn media_info_json(info: &ninocut_codec::MediaInfo) -> serde_json::Value {
    serde_json::json!({
        "container": container_label(info.container),
        "width": info.width,
        "height": info.height,
        "frame_rate": info
            .frame_rate
            .map(|(numerator, denominator)| serde_json::json!([numerator, denominator])),
        "frame_count": info.frame_count,
        "duration_ms": info.duration_ms,
        "has_video": info.has_video,
        "has_audio": info.has_audio,
        "image_bits_per_channel": info.image_bits_per_channel,
        "image_color_type": info.image_color_type.as_deref(),
        "image_color_mode": info.image_color_mode.as_deref(),
        "image_compression": info.image_compression.as_deref(),
        "image_channels": info.image_channels,
        "image_colorspace": info.image_colorspace.as_deref(),
        "image_vk_format": info.image_vk_format,
        "image_type_size": info.image_type_size,
        "image_mip_levels": info.image_mip_levels,
        "audio_sample_rate": info.audio_sample_rate,
        "audio_channels": info.audio_channels,
        "audio_bits_per_sample": info.audio_bits_per_sample,
        "audio_sample_frames": info.audio_sample_frames,
        "audio_duration_ms": info.audio_duration_ms,
        "video_codec": info.video_codec.as_deref(),
        "video_bits_per_pixel": info.video_bits_per_pixel,
        "video_pixel_format": info.video_pixel_format.as_deref(),
        "audio_codec": info.audio_codec.as_deref(),
        "audio_profile": info.audio_profile.as_deref(),
        "stream_count": info.stream_count,
    })
}

fn print_media_info_human(info: &serde_json::Value) {
    let container = info["container"].as_str().unwrap_or("unknown");
    let mut details = vec![format!("container={container}")];
    if let (Some(width), Some(height)) = (info["width"].as_u64(), info["height"].as_u64()) {
        details.push(format!("size={width}x{height}"));
    }
    if let Some(rate) = info["frame_rate"].as_array() {
        if rate.len() == 2 {
            details.push(format!(
                "fps={}/{}",
                rate[0].as_u64().unwrap_or(0),
                rate[1].as_u64().unwrap_or(0)
            ));
        }
    }
    if let Some(count) = info["frame_count"].as_u64() {
        details.push(format!("frames={count}"));
    }
    if let Some(duration) = info["duration_ms"].as_u64() {
        details.push(format!("duration_ms={duration}"));
    }
    if let Some(codec) = info["video_codec"].as_str() {
        details.push(format!("video_codec={codec}"));
    }
    if let Some(bits) = info["image_bits_per_channel"].as_u64() {
        details.push(format!("image_bits_per_channel={bits}"));
    }
    if let Some(color) = info["image_color_type"].as_str() {
        details.push(format!("image_color_type={color}"));
    }
    if let Some(color_mode) = info["image_color_mode"].as_str() {
        details.push(format!("image_color_mode={color_mode}"));
    }
    if let Some(compression) = info["image_compression"].as_str() {
        details.push(format!("image_compression={compression}"));
    }
    if let Some(channels) = info["image_channels"].as_u64() {
        details.push(format!("image_channels={channels}"));
    }
    if let Some(colorspace) = info["image_colorspace"].as_str() {
        details.push(format!("image_colorspace={colorspace}"));
    }
    if let Some(vk_format) = info["image_vk_format"].as_u64() {
        details.push(format!("image_vk_format={vk_format}"));
    }
    if let Some(type_size) = info["image_type_size"].as_u64() {
        details.push(format!("image_type_size={type_size}"));
    }
    if let Some(mip_levels) = info["image_mip_levels"].as_u64() {
        details.push(format!("image_mip_levels={mip_levels}"));
    }
    if let Some(bits) = info["video_bits_per_pixel"].as_u64() {
        details.push(format!("video_bits_per_pixel={bits}"));
    }
    if let Some(pixel_format) = info["video_pixel_format"].as_str() {
        details.push(format!("video_pixel_format={pixel_format}"));

    }
    if let Some(codec) = info["audio_codec"].as_str() {
        details.push(format!("audio_codec={codec}"));
    }
    if let Some(profile) = info["audio_profile"].as_str() {
        details.push(format!("audio_profile={profile}"));
    }
    if let Some(rate) = info["audio_sample_rate"].as_u64() {
        details.push(format!("audio_sample_rate={rate}"));
    }
    if let Some(channels) = info["audio_channels"].as_u64() {
        details.push(format!("audio_channels={channels}"));
    }
    if let Some(bits) = info["audio_bits_per_sample"].as_u64() {
        details.push(format!("audio_bits_per_sample={bits}"));
    }
    if let Some(frames) = info["audio_sample_frames"].as_u64() {
        details.push(format!("audio_sample_frames={frames}"));
    }
    if let Some(duration) = info["audio_duration_ms"].as_u64() {
        details.push(format!("audio_duration_ms={duration}"));
    }
    println!("  info: {}", details.join(" "));
}

fn detect_ogg_codec(bytes: &[u8]) -> Option<&'static str> {
    if let Ok(info) = ninocut_codec::probe_media(bytes) {
        match info.audio_codec.as_deref() {
            Some("opus") => return Some("opus"),
            Some("vorbis") => return Some("vorbis"),
            Some("flac") => return Some("flac"),
            _ => {}
        }
    }
    if bytes.len() < 27 || &bytes[0..4] != b"OggS" {
        return None;
    }
    let segments = usize::from(bytes[26]);
    let table_end = 27usize.checked_add(segments)?;
    if table_end > bytes.len() {
        return None;
    }
    let payload = &bytes[table_end..];
    if payload.starts_with(b"OpusHead") {
        Some("opus")
    } else if payload.len() >= 7 && payload[0] == 1 && &payload[1..7] == b"vorbis" {
        Some("vorbis")
    } else if payload.len() >= 5 && payload[0] == 0x7f && &payload[1..5] == b"FLAC" {
        Some("flac")
    } else {
        None
    }
}

fn validate_quality_flag(value: u8, flag: &str) -> Result<(), ErrorInfo> {
    if !(1..=100).contains(&value) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{flag} must be between 1 and 100, got {value}"),
        ));
    }
    Ok(())
}

fn dispatch_codec_jpeg(
    input: PathBuf,
    output_path: PathBuf,
    quality: u8,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let input_extension = path_extension_lower(&input);
    let output_extension = path_extension_lower(&destination);
    match (input_extension.as_str(), output_extension.as_str()) {
        ("png", "jpg" | "jpeg") => {
            validate_quality_flag(quality, "--quality")?;
            let raw = read_codec_input(&input, "PNG input")?;
            let frame = ninocut_codec::decode_png(&raw).map_err(codec_error)?;
            let width = frame.width();
            let height = frame.height();
            let encoded = ninocut_codec::encode_jpeg(&frame, quality).map_err(codec_error)?;
            write_output_atomically(&destination, &encoded, "jpeg")?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "encode",
                "width": width,
                "height": height,
                "quality": quality,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.jpeg", &payload)
            } else {
                println!(
                    "encode JPEG image {} -> {} ({}x{}, quality={}, {} bytes)",
                    input.display(),
                    destination.display(),
                    width,
                    height,
                    quality,
                    encoded.len()
                );
                Ok(())
            }
        }
        ("jpg" | "jpeg", "png") => {
            let raw = read_codec_input(&input, "JPEG input")?;
            let frame = ninocut_codec::decode_jpeg(&raw).map_err(codec_error)?;
            let width = frame.width();
            let height = frame.height();
            let encoded = ninocut_codec::encode_png(&frame).map_err(codec_error)?;
            write_output_atomically(&destination, &encoded, "png")?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "decode",
                "width": width,
                "height": height,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.jpeg", &payload)
            } else {
                println!(
                    "decode JPEG image {} -> {} ({}x{}, {} bytes)",
                    input.display(),
                    destination.display(),
                    width,
                    height,
                    encoded.len()
                );
                Ok(())
            }
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec jpeg supports PNG input -> .jpg/.jpeg output or JPEG (.jpg/.jpeg) input -> .png output, got {} -> {}",
                input.display(),
                destination.display()
            ),
        )),
    }
}

fn detect_ogg_stream_codec(bytes: &[u8], serial: u32) -> Option<&'static str> {
    let mut offset = 0usize;
    while offset + 27 <= bytes.len() {
        if &bytes[offset..offset + 4] != b"OggS" {
            return None;
        }
        let header_type = bytes[offset + 5];
        let page_serial = u32::from_le_bytes([
            bytes[offset + 14],
            bytes[offset + 15],
            bytes[offset + 16],
            bytes[offset + 17],
        ]);
        let segments = usize::from(bytes[offset + 26]);
        let table_end = offset
            .checked_add(27)
            .and_then(|value| value.checked_add(segments))?;
        if table_end > bytes.len() {
            return None;
        }
        let mut payload_len = 0usize;
        for segment in 0..segments {
            payload_len = payload_len.checked_add(usize::from(bytes[offset + 27 + segment]))?;
        }
        let page_end = table_end.checked_add(payload_len)?;
        if page_end > bytes.len() {
            return None;
        }
        if page_serial == serial && header_type & 0x02 != 0 {
            let payload = &bytes[table_end..page_end];
            if payload.starts_with(b"OpusHead") {
                return Some("opus");
            }
            if payload.len() >= 7 && payload[0] == 1 && &payload[1..7] == b"vorbis" {
                return Some("vorbis");
            }
            if payload.len() >= 5 && payload[0] == 0x7f && &payload[1..5] == b"FLAC" {
                return Some("flac");
            }
            return None;
        }
        offset = page_end;
    }
    None
}

fn dispatch_codec_ogg(
    input: PathBuf,
    output_path: PathBuf,
    quality: u8,
    codec: &str,
    stream: Option<u32>,
    serial: Option<u32>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    if stream.is_some() && serial.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--stream and --serial are mutually exclusive",
        ));
    }
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let input_extension = path_extension_lower(&input);
    let output_extension = path_extension_lower(&destination);
    let requested_codec = codec.to_ascii_lowercase();
    match (input_extension.as_str(), output_extension.as_str()) {
        ("wav", "ogg" | "opus" | "oga") => {
            if stream.is_some() || serial.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec ogg --stream/--serial are only supported when decoding Ogg to WAV",
                ));
            }
            if requested_codec == "vorbis" && output_extension != "ogg" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec ogg --codec vorbis output must use the .ogg extension",
                ));
            }
            if requested_codec == "flac" && output_extension == "opus" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec ogg --codec flac output must use the .ogg or .oga extension",
                ));
            }
            if requested_codec == "opus" && output_extension == "oga" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec ogg --codec opus output must use the .ogg or .opus extension",
                ));
            }
            validate_quality_flag(quality, "--quality")?;
            let raw = read_codec_input(&input, "WAV input")?;
            let extended = ninocut_codec::decode_wav_pcm_extended(&raw).map_err(codec_error)?;
            if requested_codec == "flac" {
                let encoded = ninocut_codec::encode_ogg_flac_extended(&extended)
                    .map_err(codec_error)?;
                let channels_usize = usize::from(extended.channels).max(1);
                let frames = extended.samples_interleaved_i32.len() / channels_usize;
                write_output_atomically(&destination, &encoded, "ogg")?;
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "direction": "encode",
                    "codec": "flac",
                    "sample_rate": extended.sample_rate,
                    "channels": extended.channels,
                    "bits_per_sample": extended.bits_per_sample,
                    "frames": frames,
                    "quality": quality,
                    "bytes": encoded.len(),
                });
                attach_session(&mut payload, Some(session_id));
                if output.is_json() {
                    return output.success("codec.ogg", &payload);
                }
                println!(
                    "encode Ogg FLAC audio {} -> {} ({} Hz, {} ch, {}-bit, {} frames, {} bytes)",
                    input.display(),
                    destination.display(),
                    extended.sample_rate,
                    extended.channels,
                    extended.bits_per_sample,
                    frames,
                    encoded.len()
                );
                return Ok(());
            }
            if requested_codec != "vorbis" && requested_codec != "opus" {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--codec must be opus, vorbis, or flac, got '{codec}'"),
                ));
            }
            let audio = extended_audio_to_buffer(&extended).map_err(codec_error)?;
            let frames = audio_sample_frames(&audio);
            let (encoded, codec_label) = if requested_codec == "vorbis" {
                (
                    ninocut_codec::encode_ogg_vorbis(&audio, quality).map_err(codec_error)?,
                    "vorbis",
                )
            } else {
                (
                    ninocut_codec::encode_ogg_opus(&audio, quality).map_err(codec_error)?,
                    "opus",
                )
            };
            write_output_atomically(&destination, &encoded, "ogg")?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "encode",
                "codec": codec_label,
                "sample_rate": audio.sample_rate(),
                "channels": audio.channels(),
                "frames": frames,
                "quality": quality,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.ogg", &payload)
            } else {
                println!(
                    "encode Ogg {} audio {} -> {} ({} Hz, {} ch, {} frames, quality={}, {} bytes)",
                    if codec_label == "vorbis" { "Vorbis" } else { "Opus" },
                    input.display(),
                    destination.display(),
                    audio.sample_rate(),
                    audio.channels(),
                    frames,
                    quality,
                    encoded.len()
                );
                Ok(())
            }
        }
        ("ogg" | "opus" | "oga", "wav") => {
            let raw = read_codec_input(&input, "Ogg input")?;
            let serials = ninocut_codec::ogg_stream_serials(&raw).map_err(codec_error)?;
            let (selected_index, selected_serial) = match (stream, serial) {
                (Some(index), None) => {
                    let position = usize::try_from(index).map_err(|_| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("Ogg stream index {index} is out of range"),
                        )
                    })?;
                    let selected = serials.get(position).copied().ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!(
                                "Ogg stream index {index} is out of range; file has {} logical stream(s)",
                                serials.len()
                            ),
                        )
                    })?;
                    (position, selected)
                }
                (None, Some(wanted)) => {
                    let position = serials.iter().position(|value| *value == wanted).ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!(
                                "Ogg stream serial {wanted} was not found; available serials: {}",
                                serials
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        )
                    })?;
                    (position, wanted)
                }
                (None, None) => {
                    let selected = serials.first().copied().ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            "Ogg file contains no logical streams",
                        )
                    })?;
                    (0, selected)
                }
                (Some(_), Some(_)) => unreachable!("mutual exclusion checked above"),
            };
            let codec_label = detect_ogg_stream_codec(&raw, selected_serial)
                .or_else(|| detect_ogg_codec(&raw))
                .unwrap_or("unknown");
            if codec_label == "flac" {
                let audio = ninocut_codec::decode_ogg_flac_stream_extended(&raw, selected_serial)
                    .map_err(codec_error)?;
                let channels_usize = usize::from(audio.channels).max(1);
                let frames = audio.samples_interleaved_i32.len() / channels_usize;
                let encoded = ninocut_codec::encode_wav_pcm_extended(&audio)
                    .map_err(codec_error)?;
                write_output_atomically(&destination, &encoded, "wav")?;
                let mut payload = serde_json::json!({
                    "input": input.display().to_string(),
                    "output": destination.display().to_string(),
                    "direction": "decode",
                    "codec": "flac",
                    "serial": selected_serial,
                    "stream_index": selected_index,
                    "stream_count": serials.len(),
                    "sample_rate": audio.sample_rate,
                    "channels": audio.channels,
                    "bits_per_sample": audio.bits_per_sample,
                    "frames": frames,
                    "bytes": encoded.len(),
                });
                attach_session(&mut payload, Some(session_id));
                if output.is_json() {
                    return output.success("codec.ogg", &payload);
                }
                println!(
                    "decode Ogg FLAC audio {} -> {} (stream {} serial {}, {} Hz, {} ch, {}-bit, {} frames, {} bytes)",
                    input.display(),
                    destination.display(),
                    selected_index,
                    selected_serial,
                    audio.sample_rate,
                    audio.channels,
                    audio.bits_per_sample,
                    frames,
                    encoded.len()
                );
                return Ok(());
            }
            let audio =
                ninocut_codec::decode_ogg_stream(&raw, selected_serial).map_err(codec_error)?;
            let frames = audio_sample_frames(&audio);
            let encoded = ninocut_codec::encode_wav_pcm16(&audio).map_err(codec_error)?;
            write_output_atomically(&destination, &encoded, "wav")?;
            let mut payload = serde_json::json!({
                "input": input.display().to_string(),
                "output": destination.display().to_string(),
                "direction": "decode",
                "codec": codec_label,
                "serial": selected_serial,
                "stream_index": selected_index,
                "stream_count": serials.len(),
                "sample_rate": audio.sample_rate(),
                "channels": audio.channels(),
                "frames": frames,
                "bytes": encoded.len(),
            });
            attach_session(&mut payload, Some(session_id));
            if output.is_json() {
                output.success("codec.ogg", &payload)
            } else {
                println!(
                    "decode Ogg {} audio {} -> {} (stream {} serial {}, {} Hz, {} ch, {} frames, {} bytes)",
                    codec_label,
                    input.display(),
                    destination.display(),
                    selected_index,
                    selected_serial,
                    audio.sample_rate(),
                    audio.channels(),
                    frames,
                    encoded.len()
                );
                Ok(())
            }
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec ogg supports WAV input -> .ogg/.opus/.oga output or Ogg (.ogg/.opus/.oga) input -> .wav output, got {} -> {}",
                input.display(),
                destination.display()
            ),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConvertTarget {
    ImagePng,
    ImageJpeg,
    ImageWebp,
    ImageBmp,
    ImageDds,
    ImageKtx2,
    ImageTga,
    ImageIco,
    ImageCur,
    ImageXbm,
    ImageXpm,
    ImagePcx,
    ImagePict,
    ImageSunRaster,
    ImageSgiRgb,
    ImageXwd,
    ImageDpx,
    ImageCineon,
    ImageEmf,
    ImageWmf,
    ImageTiff,
    ImageExr,
    ImageHdr,
    ImageIcns,
    ImageAvif,
    ImageHeif,
    ImageQoi,
    ImageJpeg2000,
    ImageNetpbm,
    ImagePsd,
    AudioWav,
    AudioAiff,
    AudioAifc,
    AudioCaf,
    AudioMp3,
    AudioFlac,
    AudioOgg,
    AudioHeAac,
    AudioHeAacM4a,
    AudioM4aFlac,
    AudioMp4Flac,
    AudioM4aAlac,
    AudioMp4Alac,
    AudioM4aOpus,
    AudioMp4Opus,
}

impl ConvertTarget {
    const fn kind(self) -> &'static str {
        match self {
            Self::ImagePng
            | Self::ImageJpeg
            | Self::ImageWebp
            | Self::ImageBmp
            | Self::ImageDds
            | Self::ImageKtx2
            | Self::ImageTga
            | Self::ImageIco
            | Self::ImageCur
            | Self::ImageXbm
            | Self::ImageXpm
            | Self::ImagePcx
            | Self::ImagePict
            | Self::ImageSunRaster
            | Self::ImageSgiRgb
            | Self::ImageXwd
            | Self::ImageDpx
            | Self::ImageCineon
            | Self::ImageEmf
            | Self::ImageWmf
            | Self::ImageTiff
            | Self::ImageExr
            | Self::ImageHdr
            | Self::ImageIcns
            | Self::ImageAvif
            | Self::ImageHeif
            | Self::ImageQoi
            | Self::ImageJpeg2000
            | Self::ImageNetpbm
            | Self::ImagePsd => "image",
            Self::AudioWav
            | Self::AudioAiff
            | Self::AudioAifc
            | Self::AudioCaf
            | Self::AudioMp3
            | Self::AudioFlac
            | Self::AudioOgg
            | Self::AudioHeAac
            | Self::AudioHeAacM4a
            | Self::AudioM4aFlac
            | Self::AudioMp4Flac
            | Self::AudioM4aAlac
            | Self::AudioMp4Alac
            | Self::AudioM4aOpus
            | Self::AudioMp4Opus => "audio",
        }
    }

    fn output_format(self, ogg_codec: &str) -> &'static str {
        match self {
            Self::ImagePng => "png",
            Self::ImageJpeg => "jpeg",
            Self::ImageWebp => "webp",
            Self::ImageBmp => "bmp",
            Self::ImageDds => "dds",
            Self::ImageKtx2 => "ktx2",
            Self::ImageTga => "tga",
            Self::ImageIco => "ico",
            Self::ImageCur => "cur",
            Self::ImageXbm => "xbm",
            Self::ImageXpm => "xpm",
            Self::ImagePcx => "pcx",
            Self::ImagePict => "pict",
            Self::ImageSunRaster => "sunraster",
            Self::ImageSgiRgb => "sgi",
            Self::ImageXwd => "xwd",
            Self::ImageDpx => "dpx",
            Self::ImageCineon => "cineon",
            Self::ImageEmf => "emf",
            Self::ImageWmf => "wmf",
            Self::ImageTiff => "tiff",
            Self::ImageExr => "exr",
            Self::ImageHdr => "hdr",
            Self::ImageIcns => "icns",
            Self::ImageAvif => "avif",
            Self::ImageHeif => "heif",
            Self::ImageQoi => "qoi",
            Self::ImageJpeg2000 => "jpeg2000",
            Self::ImageNetpbm => "netpbm",
            Self::ImagePsd => "psd",
            Self::AudioWav => "wav",
            Self::AudioAiff => "aiff",
            Self::AudioAifc => "aifc",
            Self::AudioCaf => "caf",
            Self::AudioMp3 => "mp3",
            Self::AudioFlac => "flac",
            Self::AudioOgg => {
                if ogg_codec == "vorbis" {
                    "ogg-vorbis"
                } else if ogg_codec == "flac" {
                    "ogg-flac"
                } else {
                    "ogg-opus"
                }
            }
            Self::AudioHeAac => "aac-he",
            Self::AudioHeAacM4a => "m4a",
            Self::AudioM4aFlac => "flac-m4a",
            Self::AudioMp4Flac => "flac-mp4",
            Self::AudioM4aAlac => "alac-m4a",
            Self::AudioMp4Alac => "alac-mp4",
            Self::AudioM4aOpus => "opus-m4a",
            Self::AudioMp4Opus => "opus-mp4",
        }
    }

    const fn temp_kind(self) -> &'static str {
        match self {
            Self::ImagePng => "png",
            Self::ImageJpeg => "jpeg",
            Self::ImageWebp => "webp",
            Self::ImageBmp => "bmp",
            Self::ImageDds => "dds",
            Self::ImageKtx2 => "ktx2",
            Self::ImageTga => "tga",
            Self::ImageIco => "ico",
            Self::ImageCur => "cur",
            Self::ImageXbm => "xbm",
            Self::ImageXpm => "xpm",
            Self::ImagePcx => "pcx",
            Self::ImagePict => "pict",
            Self::ImageSunRaster => "ras",
            Self::ImageSgiRgb => "sgi",
            Self::ImageXwd => "xwd",
            Self::ImageDpx => "dpx",
            Self::ImageCineon => "cin",
            Self::ImageEmf => "emf",
            Self::ImageWmf => "wmf",
            Self::ImageTiff => "tiff",
            Self::ImageExr => "exr",
            Self::ImageHdr => "hdr",
            Self::ImageIcns => "icns",
            Self::ImageAvif => "avif",
            Self::ImageHeif => "heic",
            Self::ImageQoi => "qoi",
            Self::ImageJpeg2000 => "jp2",
            Self::ImageNetpbm => "ppm",
            Self::ImagePsd => "psd",
            Self::AudioWav => "wav",
            Self::AudioAiff => "aiff",
            Self::AudioAifc => "aifc",
            Self::AudioCaf => "caf",
            Self::AudioMp3 => "mp3",
            Self::AudioFlac => "flac",
            Self::AudioOgg => "ogg",
            Self::AudioHeAac => "aac",
            Self::AudioHeAacM4a => "m4a",
            Self::AudioM4aFlac => "m4a",
            Self::AudioMp4Flac => "mp4",
            Self::AudioM4aAlac => "m4a",
            Self::AudioMp4Alac => "mp4",
            Self::AudioM4aOpus => "m4a",
            Self::AudioMp4Opus => "mp4",
        }
    }
}

fn rgba8_frame_to_png16(
    frame: &ninocut_codec::Frame,
) -> Result<ninocut_codec::Png16Frame, ErrorInfo> {
    let pixels: Vec<u16> = frame
        .rgba()
        .iter()
        .map(|value| u16::from(*value) * 257)
        .collect();
    ninocut_codec::Png16Frame::new(frame.width(), frame.height(), pixels).map_err(codec_error)
}

fn decode_convert_image(
    container: ninocut_codec::ContainerFormat,
    bytes: &[u8],
) -> Result<ninocut_codec::Frame, ErrorInfo> {
    match container {
        ninocut_codec::ContainerFormat::Png => ninocut_codec::decode_png(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Bmp => ninocut_codec::decode_bmp(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Dds => ninocut_codec::decode_dds(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Ktx2 => {
            ninocut_codec::decode_ktx2(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Tga => ninocut_codec::decode_tga(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Ico => ninocut_codec::decode_ico(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Cur => ninocut_codec::decode_cur(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Xbm => ninocut_codec::decode_xbm(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Xpm => ninocut_codec::decode_xpm(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Pcx => ninocut_codec::decode_pcx(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Pict => ninocut_codec::decode_pict(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::SunRaster => {
            ninocut_codec::decode_sunraster(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::SgiRgb => {
            ninocut_codec::decode_sgi_rgb(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Xwd => ninocut_codec::decode_xwd(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Dpx => ninocut_codec::decode_dpx(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Cineon => {
            ninocut_codec::decode_cineon(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Emf => ninocut_codec::decode_emf(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Wmf => ninocut_codec::decode_wmf(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Tiff => ninocut_codec::decode_tiff(bytes).map_err(codec_error),
        ninocut_codec::ContainerFormat::Exr => {
            ninocut_codec::decode_exr_rgba8(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Hdr => {
            ninocut_codec::decode_hdr_rgba8(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Icns => {
            ninocut_codec::decode_icns(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Avif => {
            ninocut_codec::decode_avif(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Heif => {
            ninocut_codec::decode_heif(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Qoi => {
            ninocut_codec::decode_qoi(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Jxl => {
            ninocut_codec::decode_jxl(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Jpeg2000 => {
            ninocut_codec::decode_jpeg2000(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Netpbm => {
            ninocut_codec::decode_netpbm(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Psd => {
            ninocut_codec::decode_psd(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Jpeg => {
            ninocut_codec::decode_jpeg(bytes).map_err(codec_error)
        }
        ninocut_codec::ContainerFormat::Gif => {
            let frames = ninocut_codec::decode_gif(bytes).map_err(codec_error)?;
            frames.into_iter().next().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec convert: GIF input contains no frames",
                )
            })
        }
        ninocut_codec::ContainerFormat::Webp => match ninocut_codec::decode_webp(bytes) {
            Ok(frame) => Ok(frame),
            Err(primary) => match ninocut_codec::decode_webp_frames(bytes) {
                Ok(mut frames) if !frames.is_empty() => Ok(frames.remove(0)),
                _ => Err(codec_error(primary)),
            },
        },
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "codec convert: input is not a supported image format",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_hotspot_flag(value: &str) -> Result<(u16, u16), ErrorInfo> {
    let mut parts = value.split(',');
    let x_text = parts.next().unwrap_or_default();
    let y_text = parts.next().unwrap_or_default();
    if parts.next().is_some() || x_text.is_empty() || y_text.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--hotspot must be two decimal coordinates x,y, got '{value}'"),
        ));
    }
    let parse = |text: &str, axis: &str| -> Result<u16, ErrorInfo> {
        if !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--hotspot {axis} coordinate must be a non-negative decimal integer, got '{text}'"),
            ));
        }
        text.parse::<u16>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--hotspot {axis} coordinate is out of range: '{text}'"),
            )
        })
    };
    Ok((parse(x_text, "x")?, parse(y_text, "y")?))
}

fn dispatch_codec_convert(
    input: PathBuf,
    output_path: PathBuf,
    quality: Option<u8>,
    bitrate: Option<u32>,
    codec: Option<&str>,
    bit_depth: Option<&str>,
    hotspot: Option<&str>,
    record: &session::SessionRecord,
    session_id: &str,
    output: Output,
) -> Result<(), ErrorInfo> {
    let input = session::ensure_within(&record.folder, &input)?;
    let destination = session::ensure_within(&record.folder, &output_path)?;
    let output_extension = path_extension_lower(&destination);
    let requested_codec = codec.map(|value| value.to_ascii_lowercase());
    let target = match output_extension.as_str() {
        "png" => ConvertTarget::ImagePng,
        "jpg" | "jpeg" => ConvertTarget::ImageJpeg,
        "webp" => ConvertTarget::ImageWebp,
        "bmp" => ConvertTarget::ImageBmp,
        "dds" => ConvertTarget::ImageDds,
        "ktx2" => ConvertTarget::ImageKtx2,
        "tga" => ConvertTarget::ImageTga,
        "ico" => ConvertTarget::ImageIco,
        "cur" => ConvertTarget::ImageCur,
        "xbm" => ConvertTarget::ImageXbm,
        "xpm" => ConvertTarget::ImageXpm,
        "pcx" => ConvertTarget::ImagePcx,
        "pict" | "pct" => ConvertTarget::ImagePict,
        "ras" | "sun" => ConvertTarget::ImageSunRaster,
        "sgi" | "rgb" => ConvertTarget::ImageSgiRgb,
        "xwd" => ConvertTarget::ImageXwd,
        "dpx" => ConvertTarget::ImageDpx,
        "cin" => ConvertTarget::ImageCineon,
        "emf" => ConvertTarget::ImageEmf,
        "wmf" => ConvertTarget::ImageWmf,
        "tif" | "tiff" => ConvertTarget::ImageTiff,
        "exr" => ConvertTarget::ImageExr,
        "hdr" | "pic" => ConvertTarget::ImageHdr,
        "icns" => ConvertTarget::ImageIcns,
        "avif" => ConvertTarget::ImageAvif,
        "heic" | "heif" => ConvertTarget::ImageHeif,
        "qoi" => ConvertTarget::ImageQoi,
        "jp2" | "j2k" | "j2c" => ConvertTarget::ImageJpeg2000,
        "ppm" | "pnm" => ConvertTarget::ImageNetpbm,
        "psd" => ConvertTarget::ImagePsd,
        "wav" => ConvertTarget::AudioWav,
        "aiff" | "aif" => ConvertTarget::AudioAiff,
        "aifc" => ConvertTarget::AudioAifc,
        "caf" => ConvertTarget::AudioCaf,
        "mp3" => ConvertTarget::AudioMp3,
        "flac" => ConvertTarget::AudioFlac,
        "ogg" | "oga" | "opus" => ConvertTarget::AudioOgg,
        "aac" => ConvertTarget::AudioHeAac,
        "m4a" => match requested_codec.as_deref() {
            None => ConvertTarget::AudioHeAacM4a,
            Some("flac") => ConvertTarget::AudioM4aFlac,
            Some("alac") => ConvertTarget::AudioM4aAlac,
            Some("opus") => ConvertTarget::AudioM4aOpus,
            Some(other) => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--codec {other} is not valid for .m4a output; use --codec flac for FLAC-in-M4A, --codec alac for ALAC-in-M4A, --codec opus for Opus-in-M4A, or omit --codec for HE-AAC v1"
                    ),
                ));
            }
        },
        "mp4" => match requested_codec.as_deref() {
            Some("flac") => ConvertTarget::AudioMp4Flac,
            Some("alac") => ConvertTarget::AudioMp4Alac,
            Some("opus") => ConvertTarget::AudioMp4Opus,
            Some(other) => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--codec {other} is not valid for .mp4 output; FLAC-in-MP4 requires --codec flac, ALAC-in-MP4 requires --codec alac, Opus-in-MP4 requires --codec opus"
                    ),
                ));
            }
            None => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "codec convert .mp4 output requires --codec flac, --codec alac, or --codec opus (audio-only FLAC/ALAC/Opus-in-MP4; video MP4 encoding uses codec h264, codec hevc, or codec av1)",
                ));
            }
        },
        "jxl" => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} uses .jxl, which is decode-only in JPEG XL v1 (no encoder); choose a supported image target such as .png",
                    destination.display()
                ),
            ));
        }
        "jph" => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} uses .jph, which is decode-only in JPEG 2000 v1 (HTJ2K encode is not supported; use .jp2, .j2k, or .j2c)",
                    destination.display()
                ),
            ));
        }
        "ac3" | "ec3" => {
            let (extension, label) = if output_extension == "ac3" {
                (".ac3", "AC-3")
            } else {
                (".ec3", "E-AC-3")
            };
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} uses {extension}, which is decode-only in raw {label} v1 (no encoder); choose a supported audio target such as .wav",
                    destination.display()
                ),
            ));
        }
        "wv" => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} uses .wv, which is decode-only in raw WavPack v1 (no encoder); choose a supported audio target such as .wav",
                    destination.display()
                ),
            ));
        }
        "gif" => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} uses .gif, which is not a single-frame target; use codec gif for an animated GIF sequence",
                    destination.display()
                ),
            ));
        }
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert output {} has unsupported extension `{other}`; image targets are .png/.jpg/.jpeg/.webp/.bmp/.dds/.ktx2/.tga/.ico/.cur/.xbm/.xpm/.pcx/.pict/.pct/.ras/.sun/.sgi/.rgb/.xwd/.dpx/.cin/.emf/.wmf/.tif/.tiff/.exr/.hdr/.pic/.icns/.avif/.heic/.heif/.qoi/.jp2/.j2k/.j2c/.ppm/.pnm/.psd and audio targets are .wav/.aiff/.aif/.aifc/.caf/.mp3/.flac/.ogg/.oga/.opus/.aac/.m4a/.mp4 (FLAC-in-MP4 .m4a/.mp4 require --codec flac; ALAC-in-MP4 requires --codec alac; Opus-in-MP4 requires --codec opus)",
                    destination.display()
                ),
            ));
        }
    };
    let effective_png_bit_depth: u8 = if target == ConvertTarget::ImagePng {
        match bit_depth {
            None | Some("8") => 8,
            Some("16") => 16,
            Some(other) => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--bit-depth must be 8 or 16, got '{other}'"),
                ));
            }
        }
    } else {
        if let Some(other) = bit_depth {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "--bit-depth applies only to .png targets in codec convert, not {} output (got {other})",
                    target.output_format("opus")
                ),
            ));
        }
        8
    };
    let quality_target = matches!(
        target,
        ConvertTarget::ImageJpeg
            | ConvertTarget::ImageAvif
            | ConvertTarget::ImageHeif
            | ConvertTarget::AudioOgg
            | ConvertTarget::AudioM4aOpus
            | ConvertTarget::AudioMp4Opus
    );
    if quality.is_some() && !quality_target {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--quality applies only to JPEG, AVIF, HEIF/HEIC, Ogg, and Opus-in-MP4 targets in codec convert, not {} output",
                target.output_format("opus")
            ),
        ));
    }
    let bitrate_target = matches!(
        target,
        ConvertTarget::AudioMp3 | ConvertTarget::AudioHeAac | ConvertTarget::AudioHeAacM4a
    );
    if bitrate.is_some() && !bitrate_target {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--bitrate applies only to MP3 and HE-AAC .aac/.m4a targets in codec convert, not {} output",
                target.output_format("opus")
            ),
        ));
    }
    let supports_codec_flag = matches!(
        target,
        ConvertTarget::AudioOgg
            | ConvertTarget::AudioM4aFlac
            | ConvertTarget::AudioMp4Flac
            | ConvertTarget::AudioM4aAlac
            | ConvertTarget::AudioMp4Alac
            | ConvertTarget::AudioM4aOpus
            | ConvertTarget::AudioMp4Opus
    );
    if requested_codec.is_some() && !supports_codec_flag {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--codec applies only to Ogg (opus/vorbis/flac) and FLAC/ALAC/Opus-in-MP4 (.m4a/.mp4 with flac, alac, or opus) targets in codec convert, not {} output",
                target.output_format("opus")
            ),
        ));
    }
    let ogg_codec = if target == ConvertTarget::AudioOgg {
        requested_codec
            .clone()
            .unwrap_or_else(|| "opus".to_string())
    } else {
        "opus".to_string()
    };
    if target == ConvertTarget::AudioOgg
        && ogg_codec != "opus"
        && ogg_codec != "vorbis"
        && ogg_codec != "flac"
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("--codec must be opus, vorbis, or flac, got '{ogg_codec}'"),
        ));
    }
    if target == ConvertTarget::AudioOgg && ogg_codec == "vorbis" && output_extension != "ogg" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "codec convert --codec vorbis output must use the .ogg extension",
        ));
    }
    if target == ConvertTarget::AudioOgg && ogg_codec == "flac" && output_extension == "opus" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "codec convert --codec flac output must use the .ogg or .oga extension",
        ));
    }
    if target == ConvertTarget::AudioOgg && ogg_codec == "opus" && output_extension == "oga" {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "codec convert --codec opus output must use the .ogg or .opus extension",
        ));
    }
    let target_format = target.output_format(&ogg_codec);
    let effective_quality = match target {
        ConvertTarget::ImageJpeg => {
            let value = quality.unwrap_or(85);
            validate_quality_flag(value, "--quality")?;
            Some(value)
        }
        ConvertTarget::ImageAvif => {
            let value = quality.unwrap_or(80);
            validate_quality_flag(value, "--quality")?;
            Some(value)
        }
        ConvertTarget::ImageHeif => {
            let value = quality.unwrap_or(80);
            validate_quality_flag(value, "--quality")?;
            Some(value)
        }
        ConvertTarget::AudioOgg
        | ConvertTarget::AudioM4aOpus
        | ConvertTarget::AudioMp4Opus => {
            let value = quality.unwrap_or(80);
            validate_quality_flag(value, "--quality")?;
            Some(value)
        }
        _ => None,
    };
    let effective_bitrate = match target {
        ConvertTarget::AudioMp3 => {
            let value = bitrate.unwrap_or(192);
            if !(32..=320).contains(&value) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--bitrate must be between 32 and 320 kbps, got {value}"),
                ));
            }
            Some(value)
        }
        ConvertTarget::AudioHeAac | ConvertTarget::AudioHeAacM4a => {
            let value = bitrate.unwrap_or(96);
            if !(8..=192).contains(&value) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--bitrate must be between 8 and 192 kbps, got {value}"),
                ));
            }
            Some(value)
        }
        _ => None,
    };

    if hotspot.is_some() && target != ConvertTarget::ImageCur {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "--hotspot applies only to .cur targets in codec convert, not {} output",
                target.output_format("opus")
            ),
        ));
    }
    let effective_hotspot = if target == ConvertTarget::ImageCur {
        match hotspot {
            Some(value) => parse_hotspot_flag(value)?,
            None => (0, 0),
        }
    } else {
        (0, 0)
    };
    let input_bytes = read_codec_input(&input, "codec convert input")?;
    let container = ninocut_codec::probe_path(&input).map_err(codec_error)?;
    let (input_kind, input_format) = match container {
        ninocut_codec::ContainerFormat::Png => ("image", "png"),
        ninocut_codec::ContainerFormat::Jpeg => ("image", "jpeg"),
        ninocut_codec::ContainerFormat::Gif => ("image", "gif"),
        ninocut_codec::ContainerFormat::Webp => ("image", "webp"),
        ninocut_codec::ContainerFormat::Bmp => ("image", "bmp"),
        ninocut_codec::ContainerFormat::Dds => ("image", "dds"),
        ninocut_codec::ContainerFormat::Ktx2 => ("image", "ktx2"),
        ninocut_codec::ContainerFormat::Tga => ("image", "tga"),
        ninocut_codec::ContainerFormat::Ico => ("image", "ico"),
        ninocut_codec::ContainerFormat::Cur => ("image", "cur"),
        ninocut_codec::ContainerFormat::Xbm => ("image", "xbm"),
        ninocut_codec::ContainerFormat::Xpm => ("image", "xpm"),
        ninocut_codec::ContainerFormat::Pcx => ("image", "pcx"),
        ninocut_codec::ContainerFormat::Pict => ("image", "pict"),
        ninocut_codec::ContainerFormat::SunRaster => ("image", "sunraster"),
        ninocut_codec::ContainerFormat::SgiRgb => ("image", "sgi"),
        ninocut_codec::ContainerFormat::Xwd => ("image", "xwd"),
        ninocut_codec::ContainerFormat::Dpx => ("image", "dpx"),
        ninocut_codec::ContainerFormat::Cineon => ("image", "cineon"),
        ninocut_codec::ContainerFormat::Emf => ("image", "emf"),
        ninocut_codec::ContainerFormat::Wmf => ("image", "wmf"),
        ninocut_codec::ContainerFormat::Tiff => ("image", "tiff"),
        ninocut_codec::ContainerFormat::Exr => ("image", "exr"),
        ninocut_codec::ContainerFormat::Hdr => ("image", "hdr"),
        ninocut_codec::ContainerFormat::Icns => ("image", "icns"),
        ninocut_codec::ContainerFormat::Avif => ("image", "avif"),
        ninocut_codec::ContainerFormat::Heif => ("image", "heif"),
        ninocut_codec::ContainerFormat::Qoi => ("image", "qoi"),
        ninocut_codec::ContainerFormat::Jxl => ("image", "jxl"),
        ninocut_codec::ContainerFormat::Jpeg2000 => ("image", "jpeg2000"),
        ninocut_codec::ContainerFormat::Netpbm => ("image", "netpbm"),
        ninocut_codec::ContainerFormat::Psd => ("image", "psd"),
        ninocut_codec::ContainerFormat::Wav => ("audio", "wav"),
        ninocut_codec::ContainerFormat::Aiff => ("audio", "aiff"),
        ninocut_codec::ContainerFormat::Aifc => ("audio", "aifc"),
        ninocut_codec::ContainerFormat::Caf => ("audio", "caf"),
        ninocut_codec::ContainerFormat::Mp3 => ("audio", "mp3"),
        ninocut_codec::ContainerFormat::Flac => ("audio", "flac"),
        ninocut_codec::ContainerFormat::AacAdts => ("audio", "aac-he"),
        ninocut_codec::ContainerFormat::Ac3 => ("audio", "ac3"),
        ninocut_codec::ContainerFormat::Eac3 => ("audio", "eac3"),
        ninocut_codec::ContainerFormat::WavPack => ("audio", "wavpack"),
        ninocut_codec::ContainerFormat::Mp4 => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is an MP4/M4A file without an audio track",
                        input.display()
                    ),
                ));
            }
            if info.audio_codec.as_deref() == Some("flac") {
                if path_extension_lower(&input) == "m4a" {
                    ("audio", "flac-m4a")
                } else {
                    ("audio", "flac-mp4")
                }
            } else if info.audio_codec.as_deref() == Some("alac") {
                if path_extension_lower(&input) == "m4a" {
                    ("audio", "alac-m4a")
                } else {
                    ("audio", "alac-mp4")
                }
            } else if info.audio_codec.as_deref() == Some("opus") {
                if path_extension_lower(&input) == "m4a" {
                    ("audio", "opus-m4a")
                } else {
                    ("audio", "opus-mp4")
                }
            } else {
                ("audio", "mp4")
            }
        }
        ninocut_codec::ContainerFormat::MpegTs => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is an MPEG-TS file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", "mpegts")
        }
        ninocut_codec::ContainerFormat::Flv => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is an FLV file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", "flv")
        }
        ninocut_codec::ContainerFormat::Webm | ninocut_codec::ContainerFormat::Matroska => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            let label = if container == ninocut_codec::ContainerFormat::Matroska {
                "matroska"
            } else {
                "webm"
            };
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is a {label} file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", label)
        }
        ninocut_codec::ContainerFormat::ProRes => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is a ProRes MOV file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", "prores")
        }
        ninocut_codec::ContainerFormat::Dnx => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is a DNx MOV file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", "dnx")
        }
        ninocut_codec::ContainerFormat::Mxf => {
            let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
            if !info.has_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "codec convert input {} is an MXF file without an audio track",
                        input.display()
                    ),
                ));
            }
            ("audio", "mxf")
        }
        ninocut_codec::ContainerFormat::Apv => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert input {} is an APV file (video-only, no audio track)",
                    input.display()
                ),
            ));
        }
        ninocut_codec::ContainerFormat::Mpeg1Video
        | ninocut_codec::ContainerFormat::Mpeg2Video => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert input {} is an MPEG video file (video-only, no audio track)",
                    input.display()
                ),
            ));
        }
        ninocut_codec::ContainerFormat::Ogg => {
            let format = match detect_ogg_codec(&input_bytes) {
                Some("opus") => "ogg-opus",
                Some("vorbis") => "ogg-vorbis",
                Some("flac") => "ogg-flac",
                _ => "ogg",
            };
            ("audio", format)
        }
        _ => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "codec convert input {} has an unknown or unsupported format; supported image inputs are PNG, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF (.emf), WMF (.wmf), TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, HEIC/HEIF, QOI, JPEG XL, JPEG 2000, Netpbm (PBM/PGM/PPM/PAM/PNM), PSD, WebP, GIF (first frame) and audio inputs are WAV/RF64, AIFF/AIFC, CAF, MP3, FLAC, Ogg Opus/Vorbis/FLAC, HE-AAC ADTS, AC-3, E-AC-3, WavPack, M4A/MP4 audio tracks, MPEG-TS audio tracks, FLV audio tracks, WebM/Matroska audio tracks, ProRes MOV audio tracks, DNx MOV audio tracks, and MXF audio tracks (APV and MPEG video are video-only)",
                    input.display()
                ),
            ));
        }
    };
    let target_kind = target.kind();
    if input_kind != target_kind {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "codec convert cannot convert {input_kind} input `{input_format}` to {target_kind} output `{target_format}`: image/audio kind mismatch",
            ),
        ));
    }

    let mut payload = serde_json::json!({
        "input": input.display().to_string(),
        "output": destination.display().to_string(),
        "kind": target_kind,
        "input_format": input_format,
        "output_format": target_format,
    });
    let encoded: Vec<u8> = match target {
        ConvertTarget::ImagePng => {
            if effective_png_bit_depth == 16 {
                let (width, height, encoded) = match container {
                    ninocut_codec::ContainerFormat::Png => {
                        let info = ninocut_codec::probe_media(&input_bytes).map_err(codec_error)?;
                        if info.image_bits_per_channel == Some(16) {
                            let png16 =
                                ninocut_codec::decode_png16(&input_bytes).map_err(codec_error)?;
                            let width = png16.width();
                            let height = png16.height();
                            let encoded =
                                ninocut_codec::encode_png16(&png16).map_err(codec_error)?;
                            (width, height, encoded)
                        } else {
                            let frame = decode_convert_image(container, &input_bytes)?;
                            let width = frame.width();
                            let height = frame.height();
                            let png16 = rgba8_frame_to_png16(&frame)?;
                            let encoded =
                                ninocut_codec::encode_png16(&png16).map_err(codec_error)?;
                            (width, height, encoded)
                        }
                    }
                    ninocut_codec::ContainerFormat::Exr => {
                        let hdr = ninocut_codec::decode_exr(&input_bytes).map_err(codec_error)?;
                        let width = hdr.width();
                        let height = hdr.height();
                        let encoded =
                            ninocut_codec::encode_png_hdr(&hdr).map_err(codec_error)?;
                        (width, height, encoded)
                    }
                    ninocut_codec::ContainerFormat::Hdr => {
                        let hdr = ninocut_codec::decode_hdr(&input_bytes).map_err(codec_error)?;
                        let width = hdr.width();
                        let height = hdr.height();
                        let encoded =
                            ninocut_codec::encode_png_hdr(&hdr).map_err(codec_error)?;
                        (width, height, encoded)
                    }
                    _ => {
                        let frame = decode_convert_image(container, &input_bytes)?;
                        let width = frame.width();
                        let height = frame.height();
                        let png16 = rgba8_frame_to_png16(&frame)?;
                        let encoded =
                            ninocut_codec::encode_png16(&png16).map_err(codec_error)?;
                        (width, height, encoded)
                    }
                };
                payload["width"] = serde_json::json!(width);
                payload["height"] = serde_json::json!(height);
                payload["bits_per_channel"] = serde_json::json!(16);
                encoded
            } else {
                let frame = decode_convert_image(container, &input_bytes)?;
                payload["width"] = serde_json::json!(frame.width());
                payload["height"] = serde_json::json!(frame.height());
                payload["bits_per_channel"] = serde_json::json!(8);
                ninocut_codec::encode_png(&frame).map_err(codec_error)?
            }
        }
        ConvertTarget::ImageJpeg => {
            let frame = decode_convert_image(container, &input_bytes)?;
            let quality = effective_quality.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing JPEG quality for conversion")
            })?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            payload["quality"] = serde_json::json!(quality);
            ninocut_codec::encode_jpeg(&frame, quality).map_err(codec_error)?
        }
        ConvertTarget::ImageWebp => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_webp(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageBmp => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_bmp(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageDds => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_dds(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageKtx2 => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_ktx2(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageTga => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_tga(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageIco => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_ico(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageCur => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            payload["hotspot"] = serde_json::json!([effective_hotspot.0, effective_hotspot.1]);
            ninocut_codec::encode_cur(&frame, effective_hotspot.0, effective_hotspot.1)
                .map_err(codec_error)?
        }
        ConvertTarget::ImageXbm => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_xbm(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageXpm => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_xpm(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImagePcx => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_pcx(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImagePict => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_pict(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageSunRaster => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_sunraster(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageSgiRgb => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_sgi_rgb(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageXwd => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_xwd(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageDpx => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_dpx(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageCineon => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_cineon(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageEmf => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_emf(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageWmf => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_wmf(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageTiff => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_tiff(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageExr => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_exr_rgba8(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageHdr => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_hdr_rgba8(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageIcns => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_icns(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageAvif => {
            let frame = decode_convert_image(container, &input_bytes)?;
            let quality = effective_quality.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing AVIF quality for conversion")
            })?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            payload["quality"] = serde_json::json!(quality);
            ninocut_codec::encode_avif(&frame, quality).map_err(codec_error)?
        }
        ConvertTarget::ImageHeif => {
            let frame = decode_convert_image(container, &input_bytes)?;
            let quality = effective_quality.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing HEIF/HEIC quality for conversion")
            })?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            payload["quality"] = serde_json::json!(quality);
            ninocut_codec::encode_heif(&frame, quality).map_err(codec_error)?
        }
        ConvertTarget::ImageQoi => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_qoi(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImageJpeg2000 => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            if matches!(output_extension.as_str(), "j2k" | "j2c") {
                ninocut_codec::encode_jpeg2000_j2k(&frame).map_err(codec_error)?
            } else {
                ninocut_codec::encode_jpeg2000(&frame).map_err(codec_error)?
            }
        }
        ConvertTarget::ImageNetpbm => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_netpbm(&frame).map_err(codec_error)?
        }
        ConvertTarget::ImagePsd => {
            let frame = decode_convert_image(container, &input_bytes)?;
            payload["width"] = serde_json::json!(frame.width());
            payload["height"] = serde_json::json!(frame.height());
            ninocut_codec::encode_psd(&frame).map_err(codec_error)?
        }
        ConvertTarget::AudioAiff => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            ninocut_codec::encode_aiff_pcm_extended(&audio).map_err(codec_error)?
        }
        ConvertTarget::AudioAifc => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            payload["compression"] = serde_json::json!("NONE");
            ninocut_codec::encode_aifc_pcm_extended(
                &audio,
                ninocut_codec::AiffCompression::None,
            )
            .map_err(codec_error)?
        }
        ConvertTarget::AudioCaf => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            ninocut_codec::encode_caf_pcm_extended(&audio).map_err(codec_error)?
        }
        ConvertTarget::AudioWav => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(16);
            let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
            ninocut_codec::encode_wav_pcm16(&buffer).map_err(codec_error)?
        }
        ConvertTarget::AudioMp3 => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            let bitrate = effective_bitrate.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing MP3 bitrate for conversion")
            })?;
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bitrate_kbps"] = serde_json::json!(bitrate);
            let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
            ninocut_codec::encode_mp3(&buffer, bitrate).map_err(codec_error)?
        }
        ConvertTarget::AudioFlac => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            payload["frames"] = serde_json::json!(frames);
            let legacy_profile = audio.bits_per_sample == 16
                && (1..=2).contains(&audio.channels)
                && (8_000..=96_000).contains(&audio.sample_rate);
            if legacy_profile {
                let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
                ninocut_codec::encode_flac(&buffer).map_err(codec_error)?
            } else {
                ninocut_codec::encode_flac_extended(&audio).map_err(codec_error)?
            }
        }
        ConvertTarget::AudioM4aFlac | ConvertTarget::AudioMp4Flac => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            payload["codec"] = serde_json::json!("flac");
            if target == ConvertTarget::AudioM4aFlac {
                ninocut_codec::encode_flac_m4a_extended(&audio).map_err(codec_error)?
            } else {
                ninocut_codec::encode_flac_mp4_extended(&audio).map_err(codec_error)?
            }
        }
        ConvertTarget::AudioM4aAlac | ConvertTarget::AudioMp4Alac => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
            payload["codec"] = serde_json::json!("alac");
            let alac = extended_audio_to_alac(&audio);
            if target == ConvertTarget::AudioM4aAlac {
                ninocut_codec::encode_alac_m4a_extended(&alac).map_err(codec_error)?
            } else {
                ninocut_codec::encode_alac_mp4_extended(&alac).map_err(codec_error)?
            }
        }
        ConvertTarget::AudioM4aOpus | ConvertTarget::AudioMp4Opus => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            let quality = effective_quality.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing Opus quality for conversion")
            })?;
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["quality"] = serde_json::json!(quality);
            payload["codec"] = serde_json::json!("opus");
            payload["bits_per_sample"] = serde_json::json!(16);
            let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
            if target == ConvertTarget::AudioM4aOpus {
                ninocut_codec::encode_opus_m4a(&buffer, quality).map_err(codec_error)?
            } else {
                ninocut_codec::encode_opus_mp4(&buffer, quality).map_err(codec_error)?
            }
        }
        ConvertTarget::AudioOgg => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            let quality = effective_quality.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing Ogg quality for conversion")
            })?;
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["quality"] = serde_json::json!(quality);
            payload["codec"] = serde_json::json!(ogg_codec);
            if ogg_codec == "flac" {
                payload["bits_per_sample"] = serde_json::json!(audio.bits_per_sample);
                ninocut_codec::encode_ogg_flac_extended(&audio).map_err(codec_error)?
            } else {
                payload["bits_per_sample"] = serde_json::json!(16);
                let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
                if ogg_codec == "vorbis" {
                    ninocut_codec::encode_ogg_vorbis(&buffer, quality).map_err(codec_error)?
                } else {
                    ninocut_codec::encode_ogg_opus(&buffer, quality).map_err(codec_error)?
                }
            }
        }
        ConvertTarget::AudioHeAac | ConvertTarget::AudioHeAacM4a => {
            let (audio, _) = decode_audio_supported(container, &input_bytes)?;
            let frames = audio.samples_interleaved_i32.len() / usize::from(audio.channels).max(1);
            let bitrate = effective_bitrate.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "missing HE-AAC bitrate for conversion")
            })?;
            payload["sample_rate"] = serde_json::json!(audio.sample_rate);
            payload["channels"] = serde_json::json!(audio.channels);
            payload["frames"] = serde_json::json!(frames);
            payload["bitrate_kbps"] = serde_json::json!(bitrate);
            payload["profile"] = serde_json::json!("heaac_v1");
            let buffer = extended_audio_to_buffer(&audio).map_err(codec_error)?;
            if target == ConvertTarget::AudioHeAacM4a {
                ninocut_codec::encode_heaac_m4a(&buffer, bitrate).map_err(codec_error)?
            } else {
                ninocut_codec::encode_heaac_adts(&buffer, bitrate).map_err(codec_error)?
            }
        }
    };
    payload["bytes"] = serde_json::json!(encoded.len());
    write_output_atomically(&destination, &encoded, target.temp_kind())?;
    attach_session(&mut payload, Some(session_id));
    if output.is_json() {
        output.success("codec.convert", &payload)
    } else {
        if target_kind == "image" {
            println!(
                "converted image {} ({}) -> {} ({}, {}x{}, {} bytes)",
                input.display(),
                input_format,
                destination.display(),
                target_format,
                payload["width"].as_u64().unwrap_or(0),
                payload["height"].as_u64().unwrap_or(0),
                encoded.len()
            );
        } else {
            println!(
                "converted audio {} ({}) -> {} ({}, {} Hz, {} ch, {} frames, {} bytes)",
                input.display(),
                input_format,
                destination.display(),
                target_format,
                payload["sample_rate"].as_u64().unwrap_or(0),
                payload["channels"].as_u64().unwrap_or(0),
                payload["frames"].as_u64().unwrap_or(0),
                encoded.len()
            );
        }
        Ok(())
    }
}

fn new_project_session(session_id: Option<&str>) -> Result<session::SessionRecord, ErrorInfo> {
    let record = active_session(session_id)?;
    if let Some(existing) = record.project.as_ref().or(record.project_file.as_ref()) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "project folder {} already has a project at {}; only one project per folder is allowed; reopen it with project open or use a different folder",
                record.folder.display(),
                existing.display()
            ),
        ));
    }
    Ok(record)
}

fn dispatch_project(
    command: ProjectCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        ProjectCommand::Create { name, path } => {
            let record = new_project_session(session_id)?;
            let base = match path {
                Some(path) => session::ensure_within(&record.folder, &path)?,
                None => record.folder.clone(),
            };
            let directory = base.join(sanitize_project_name(&name));
            session::ensure_within(&record.folder, &directory)?;
            let project_file = directory.join("project.json");
            if project_file.exists() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("project already exists: {}", project_file.display()),
                ));
            }
            std::fs::create_dir_all(directory.join("assets"))
                .map_err(|error| ErrorInfo::io("create project assets", error))?;
            std::fs::create_dir_all(directory.join("renders"))
                .map_err(|error| ErrorInfo::io("create project renders", error))?;
            std::fs::create_dir_all(directory.join("checkpoints"))
                .map_err(|error| ErrorInfo::io("create project checkpoints", error))?;
            let project = Project::new(name.clone(), 1920.0, 1080.0).map_err(engine_error)?;
            project.save(&project_file).map_err(engine_error)?;
            session::set_project(&record.id, Some(&project_file))?;
            let mut payload = serde_json::json!({
                "root": directory.display().to_string(),
                "project": project_file.display().to_string(),
                "name": project.name,
                "width": project.scene.width(),
                "height": project.scene.height(),
                "fps": format!("{}/{}", project.fps.numerator, project.fps.denominator),
                "opened": true,
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.create", &payload)
            } else {
                println!(
                    "created project '{}' at {} (opened)",
                    project.name,
                    project_file.display()
                );
                Ok(())
            }
        }
        ProjectCommand::RunScript { .. } => Err(ErrorInfo::new(
            ErrorCode::NotImplemented,
            "project run-script: the JavaScript runtime was removed; use HTML/CSS and native animation presets",
        )),
        ProjectCommand::AddNode {
            kind,
            id,
            position,
            size,
            fill,
            text,
            project,
        } => editor::node::legacy_add_node(
            kind, id, position, size, fill, text, project, session_id, output,
        ),
        ProjectCommand::AddPreset {
            preset,
            node,
            start,
            duration,
            from,
            to,
            scale,
            project,
        } => {
            let session_id_value = session_required(session_id)?;
            let project_file = resolve_project_path(project, session_id)?;
            let mut project = Project::load(&project_file).map_err(engine_error)?;
            let node_id = NodeId::new(node.clone()).map_err(|error| {
                ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid node id: {error}"))
            })?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node {node} does not exist"),
                ));
            }
            if start < 0 || duration <= 0 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "start must be non-negative and duration must be positive",
                ));
            }
            let start = ninocut_core::Time::from_frames(start as u64, project.fps);
            let duration = ninocut_core::Time::from_frames(duration as u64, project.fps);
            let clip_id = ninocut_anim::ClipId::new(format!("preset:{node}:{preset}")).map_err(
                |error| {
                    ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid preset clip id: {error}"))
                },
            )?;
            let clip = match preset.as_str() {
                "fade-in" => ninocut_anim::fade_in(clip_id.clone(), start, duration),
                "fade-out" => ninocut_anim::fade_out(clip_id.clone(), start, duration),
                "slide-in" => {
                    let from = parse_vec3(from.as_deref().unwrap_or("-100,0,0"))?;
                    let to = parse_vec3(to.as_deref().unwrap_or("0,0,0"))?;
                    ninocut_anim::slide_in(clip_id.clone(), start, duration, from, to)
                }
                "pop-in" => ninocut_anim::pop_in(
                    clip_id.clone(),
                    start,
                    duration,
                    scale.unwrap_or(0.8),
                ),
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("unknown preset {other}; use fade-in, fade-out, slide-in, or pop-in"),
                    ));
                }
            }
            .map_err(|error| {
                ErrorInfo::new(ErrorCode::InvalidArgument, format!("build preset: {error}"))
            })?;
            let clip_name = clip.name.clone();
            let channel_count = clip.channels.len();
            project
                .scene
                .attach_animation(&node_id, clip)
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::InvalidState, format!("attach preset: {error}"))
                })?;
            project.save(&project_file).map_err(engine_error)?;
            session::notify_project_changed(session_id_value)?;
            let mut payload = serde_json::json!({
                "project": project_file.display().to_string(),
                "node": node_id.to_string(),
                "preset": preset,
                "clip": clip_id.to_string(),
                "name": clip_name,
                "channels": channel_count,
                "start": { "numerator": start.numerator, "denominator": start.denominator },
                "duration": { "numerator": duration.numerator, "denominator": duration.denominator },
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.add-preset", &payload)
            } else {
                println!(
                    "attached {} preset '{}' to {} ({} channel(s))",
                    preset, clip_id, node_id, channel_count
                );
                Ok(())
            }
        }
        ProjectCommand::ImportOtio { file, project } => {
            let session_id_value = session_required(session_id)?;
            let record = active_session(session_id)?;
            let file = session::ensure_within(&record.folder, &file)?;
            let project_file = resolve_project_path(project, session_id)?;
            let imported = otio_import::import_into_project(&project_file, &file)
                .map_err(|message| ErrorInfo::new(ErrorCode::InvalidArgument, message))?;
            session::notify_project_changed(session_id_value)?;
            let mut payload = serde_json::json!({
                "project": project_file.display().to_string(),
                "source": file.display().to_string(),
                "fps": format!(
                    "{}/{}",
                    imported.timeline.frame_rate.numerator,
                    imported.timeline.frame_rate.denominator
                ),
                "duration": {
                    "numerator": imported.timeline.duration.numerator,
                    "denominator": imported.timeline.duration.denominator,
                },
                "tracks": imported.timeline.tracks.len(),
                "clips": imported
                    .timeline
                    .tracks
                    .iter()
                    .map(|track| track.clips.len())
                    .sum::<usize>(),
                "assets": imported.assets.len(),
                "copied_media": imported.copied_media,
                "missing_media": imported.missing_media,
                "warnings": imported.warnings,
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.import-otio", &payload)
            } else {
                println!(
                    "imported {} track(s) and {} clip(s) from {} into {} ({} asset(s), {} warning(s))",
                    payload["tracks"],
                    payload["clips"],
                    file.display(),
                    project_file.display(),
                    payload["assets"],
                    imported.warnings.len()
                );
                Ok(())
            }
        }
        ProjectCommand::ExportHtml {
            output: output_path,
            project,
            frame,
            fps,
            backend,
            effect_fuel_limit,
        } => {
            if let Some(limit) = effect_fuel_limit {
                plugin_host::validate_effect_fuel_limit_arg(limit)?;
            }
            let record = active_session(session_id)?;
            let project_file = resolve_project_path(project, session_id)?;
            let input = load_input(&project_file)?;
            let frame_rate = resolve_frame_rate(fps.as_deref(), input.fps)?;
            let renderer = select_renderer(&backend)?;
            let mut warnings = Vec::new();
            let mut media = MediaContext::from_input(&input);
            let (overlays, overlay_warnings) =
                media.overlays(frame, frame_rate, &input.assets)?;
            append_warnings(&mut warnings, overlay_warnings);
            let scene_video_assets =
                media.scene_video_assets(&input, frame, frame_rate, &mut warnings)?;
            let assets = match &scene_video_assets {
                Some(assets) => assets,
                None => &input.assets,
            };
            let time = ninocut_core::Time::from_frames(frame, frame_rate);
            let timeline_metadata = match input.timeline.as_ref() {
                Some(timeline) => Some(
                    HtmlTimelineMetadata::from_timeline(timeline, time).map_err(engine_error)?,
                ),
                None => None,
            };
            let plugin_host =
                load_cli_plugin_host(&input.scene, frame_rate, 1, effect_fuel_limit)?;
            let export = renderer
                .export_html_frame_with_timeline_with_plugins(
                    &input.scene,
                    assets,
                    &input.html_states,
                    &overlays,
                    HtmlFrameExportOptions::new(frame, frame_rate),
                    timeline_metadata.as_ref(),
                    plugin_host_ref(plugin_host.as_ref()),
                )
                .map_err(engine_error)?;
            let html = export.html;
            let report = export.report;
            append_warnings(&mut warnings, report.warnings.clone());
            let destination = session::ensure_within(&record.folder, &output_path)?;
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| ErrorInfo::io("create HTML output directory", error))?;
            }
            session::write_atomic_exact(&destination, html.as_bytes())
                .map_err(|error| ErrorInfo::io("write HTML export", error))?;
            let mut payload = serde_json::json!({
                "schema": report.schema,
                "project": project_file.display().to_string(),
                "output": destination.display().to_string(),
                "frame": report.frame,
                "fps": format!("{}/{}", report.fps.numerator, report.fps.denominator),
                "time": {
                    "numerator": report.time.numerator,
                    "denominator": report.time.denominator,
                },
                "width": report.width,
                "height": report.height,
                "backend": report.backend,
                "nodes": report.nodes,
                "overlays": report.overlays,
                "scene_hash": report.scene_hash,
                "bytes": html.len(),
                "parity": report.parity,
                "warnings": warnings,
                "timeline": report.timeline,
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.export-html", &payload)
            } else {
                println!(
                    "exported frame {} ({} node(s), {} overlay(s), parity exact={} approximate={} raster_fallback={} unsupported={}) to {} ({} bytes)",
                    report.frame,
                    report.nodes,
                    report.overlays,
                    report.parity.exact,
                    report.parity.approximate,
                    report.parity.raster_fallback,
                    report.parity.unsupported,
                    destination.display(),
                    html.len()
                );
                Ok(())
            }
        }
        ProjectCommand::MaterializeHtml { project } => {
            let session_id_value = session_required(session_id)?;
            let project_file = resolve_project_path(project, session_id)?;
            let raw = std::fs::read_to_string(&project_file)
                .map_err(|error| ErrorInfo::io("read project or scene", error))?;
            let value: serde_json::Value = serde_json::from_str(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid project JSON: {error}"),
                )
            })?;
            let schema = value
                .get("schema")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let (html_nodes, created_nodes) = if schema == PROJECT_SCHEMA {
                let mut project = Project::from_json(&raw).map_err(engine_error)?;
                let counts = materialize_scene(&mut project.scene)?;
                project.save(&project_file).map_err(engine_error)?;
                counts
            } else {
                let mut scene = Scene::from_json(&raw).map_err(scene_error)?;
                let counts = materialize_scene(&mut scene)?;
                session::write_atomic(&project_file, scene.to_json_pretty().map_err(scene_error)?.as_bytes())?;
                counts
            };
            session::notify_project_changed(session_id_value)?;
            let mut payload = serde_json::json!({
                "project": project_file.display().to_string(),
                "html_nodes": html_nodes,
                "created_nodes": created_nodes,
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.materialize-html", &payload)
            } else {
                println!(
                    "materialized {} HTML node(s) into {} native node(s) in {}",
                    html_nodes,
                    created_nodes,
                    project_file.display()
                );
                Ok(())
            }
        }
        ProjectCommand::State {
            node,
            element,
            state,
            clear,
            list,
            project,
        } => editor::project::state(
            node, element, state, clear, list, project, session_id, output,
        ),
        ProjectCommand::Info { project } => {
            editor::project::info(project, session_id, output)
        }
        ProjectCommand::Context { node, project } => {
            editor::context::context(node, project, session_id, output)
        }
        ProjectCommand::Collect { output: output_path, project } => {
            editor::collect::collect(output_path, project, session_id, output)
        }
        ProjectCommand::Doctor { apply_safe, project } => {
            editor::doctor::doctor(apply_safe, project, session_id, output)
        }
        ProjectCommand::Qa {
            frame_range,
            step,
            min_text_hold_frames,
            max_issues,
            crowd_threshold,
            project,
        } => editor::qa::qa(
            editor::qa::QaRequest {
                frame_range,
                step,
                min_text_hold_frames,
                max_issues,
                crowd_threshold,
            },
            project,
            session_id,
            output,
        ),
        ProjectCommand::Memory { command } => {
            editor::memory::dispatch(command, session_id, output)
        }
        ProjectCommand::Update { edit, project } => {
            editor::project::update(edit, project, session_id, output)
        }
        ProjectCommand::Validate { project, stats } => {
            editor::project::validate(project, stats, session_id, output)
        }
        ProjectCommand::Save { project } => {
            editor::project::save(project, session_id, output)
        }
        ProjectCommand::Patch { command } => {
            editor::patch::dispatch(command, session_id, output)
        }
        ProjectCommand::Template { command } => {
            editor::template::dispatch(command, session_id, output)
        }
        ProjectCommand::Open { project } => {
            let record = active_session(session_id)?;
            let project_file = resolve_project_file(project, &record.folder)?;
            if let Some(existing) = record.project_file.as_ref() {
                let existing_canonical = std::fs::canonicalize(existing).unwrap_or_else(|_| existing.clone());
                let new_canonical = std::fs::canonicalize(&project_file).unwrap_or_else(|_| project_file.clone());
                if existing_canonical != new_canonical {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "project folder {} already has a project at {}; only one project per folder is allowed",
                            record.folder.display(),
                            existing.display()
                        ),
                    ));
                }
            }
            let project = Project::load(&project_file).map_err(engine_error)?;
            session::set_project(&record.id, Some(&project_file))?;
            let mut payload = serde_json::json!({
                "project": project_file.display().to_string(),
                "name": project.name,
                "width": project.scene.width(),
                "height": project.scene.height(),
                "fps": format!("{}/{}", project.fps.numerator, project.fps.denominator),
                "nodes": project.scene.node_count(),
                "assets": project.assets.len(),
                "opened": true,
            });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.open", &payload)
            } else {
                println!(
                    "opened project '{}' at {} ({} node(s), {} asset(s))",
                    project.name,
                    project_file.display(),
                    project.scene.node_count(),
                    project.assets.len()
                );
                Ok(())
            }
        }
        ProjectCommand::Close => {
            let record = active_session(session_id)?;
            let closed = record.project.is_some();
            session::set_project(&record.id, None)?;
            let mut payload = serde_json::json!({ "closed": closed });
            attach_session(&mut payload, session_id);
            if output.is_json() {
                output.success("project.close", &payload)
            } else {
                println!("project session {} {}", record.id, if closed { "closed" } else { "was not open" });
                Ok(())
            }
        }
    }
}

fn require_session_id(id: Option<&str>) -> Result<&str, ErrorInfo> {
    session_required(id)
}

fn dispatch_session(
    command: SessionCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        SessionCommand::Start {
            folder,
            id,
            label,
            no_limit,
            limit_ram,
            min_ram,
            sample_seconds,
        } => {
            let min_ram_bytes = match min_ram.as_deref() {
                Some(value) => resource_runtime::parse_byte_size(value)?,
                None => resource_runtime::default_min_ram_bytes(),
            };
            let resource_limit = if no_limit {
                ninocut_resource::AdaptiveConfig {
                    mode: ninocut_resource::LimitMode::Unlimited,
                    min_ram_bytes,
                    fixed_ram_bytes: None,
                    sample_interval_seconds: sample_seconds,
                }
            } else if let Some(value) = limit_ram.as_deref() {
                ninocut_resource::AdaptiveConfig {
                    mode: ninocut_resource::LimitMode::Fixed,
                    min_ram_bytes,
                    fixed_ram_bytes: Some(resource_runtime::parse_byte_size(value)?),
                    sample_interval_seconds: sample_seconds,
                }
            } else {
                ninocut_resource::AdaptiveConfig {
                    mode: ninocut_resource::LimitMode::Auto,
                    min_ram_bytes,
                    fixed_ram_bytes: None,
                    sample_interval_seconds: sample_seconds,
                }
            };
            let record = session::start_with_limit(
                folder.as_deref(),
                id.as_deref(),
                label.as_deref(),
                resource_limit,
            )?;
            let summary = record.summary();
            if output.is_json() {
                output.success("session.start", &summary)
            } else {
                println!("started session {} in {}", summary.id, summary.folder);
                println!("label: {}", summary.label.as_deref().unwrap_or("none"));
                println!("project: {}", summary.project.as_deref().unwrap_or("none"));
                println!(
                    "status: {} watcher pid: {}",
                    summary.status,
                    summary.watcher_pid.map_or_else(|| "none".to_string(), |pid| pid.to_string())
                );
                println!(
                    "resource limit: {} (sample interval {}s)",
                    summary.resource_limit.mode.as_str(),
                    summary.resource_limit.sample_interval_seconds
                );
                Ok(())
            }
        }
        SessionCommand::List => {
            let (records, unavailable) = session::list_with_unavailable()?;

            let sessions: Vec<session::SessionSummary> = records
                .iter()
                .map(session::SessionRecord::summary)
                .collect();
            let count = sessions.len();
            let skipped = unavailable.len();
            let payload = serde_json::json!({
                "sessions": sessions,
                "count": count,
                "skipped": skipped,
                "unavailable": unavailable,
            });
            if output.is_json() {
                output.success("session.list", &payload)
            } else {
                for item in &unavailable {
                    eprintln!(
                        "warning: skipping unavailable session {}: {}",
                        item.id, item.message
                    );
                }
                if sessions.is_empty() {
                    println!("no live sessions");
                } else {
                    for item in &sessions {
                        println!(
                            "{}  label={}  status={}  watcher={}  project={}  folder={}",
                            item.id,
                            item.label.as_deref().unwrap_or("none"),
                            item.status,
                            item.watcher_pid.map_or_else(|| "none".to_string(), |pid| pid.to_string()),
                            item.project.as_deref().unwrap_or("no project"),
                            item.folder
                        );
                    }
                }
                Ok(())
            }
        }
        SessionCommand::Show { id } => {
            let id = require_session_id(id.as_deref().or(session_id))?;
            let summary = session::load(id)?.summary();
            if output.is_json() {
                output.success("session.show", &summary)
            } else {
                println!("session:  {}", summary.id);
                println!("label:    {}", summary.label.as_deref().unwrap_or("none"));
                println!("folder:   {}", summary.folder);
                println!("project:  {}", summary.project.as_deref().unwrap_or("none"));
                println!("status:   {}", summary.status);
                println!(
                    "watcher:  {}",
                    summary.watcher_pid.map_or_else(|| "none".to_string(), |pid| pid.to_string())
                );
                println!(
                    "saved:    unix={} seq={} hash={}",
                    summary.last_saved_unix,
                    summary.seq,
                    summary.hash.as_deref().unwrap_or("none")
                );
                println!("created:  {}", summary.created_unix);
                println!("updated:  {}", summary.updated_unix);
                println!(
                    "resources: {} (min {} MiB, sample {}s)",
                    summary.resource_limit.mode.as_str(),
                    summary.resource_limit.min_ram_bytes / (1024 * 1024),
                    summary.resource_limit.sample_interval_seconds
                );
                if let Some(fixed) = summary.resource_limit.fixed_ram_bytes {
                    println!("fixed RAM: {} MiB", fixed / (1024 * 1024));
                }
                Ok(())
            }
        }
        SessionCommand::Update { id, label } => {
            let id = require_session_id(id.as_deref().or(session_id))?;
            let summary = session::update_label(id, Some(&label))?.summary();
            if output.is_json() {
                output.success("session.update", &summary)
            } else {
                println!("updated session {} label to {}", summary.id, label);
                Ok(())
            }
        }
        SessionCommand::Stop { id } => {
            let id = require_session_id(id.as_deref().or(session_id))?;
            let record = session::stop(id)?;
            let summary = record.summary();
            let mut payload = serde_json::to_value(&summary).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize session stop: {error}"))
            })?;
            payload["stopped"] = serde_json::Value::Bool(true);
            payload["session"] = serde_json::Value::String(record.id.clone());
            if output.is_json() {
                output.success("session.stop", &payload)
            } else {
                println!(
                    "stopped session {} (folder kept at {})",
                    record.id,
                    record.folder.display()
                );
                Ok(())
            }
        }
    }
}

fn materialize_scene(scene: &mut Scene) -> Result<(usize, usize), ErrorInfo> {
    let ids: Vec<NodeId> = scene.nodes().map(|node| node.id.clone()).collect();
    let mut html_nodes = 0usize;
    let mut created_nodes = 0usize;
    for id in ids {
        let is_html = scene
            .node(&id)
            .is_some_and(|node| matches!(&node.kind, NodeKind::Html { .. }));
        if !is_html {
            continue;
        }
        html_nodes += 1;
        let created = ninocut_engine::materialize_html_system(scene, &id).map_err(engine_error)?;
        created_nodes += created.len();
    }
    Ok((html_nodes, created_nodes))
}

fn parse_vec2(value: &str, label: &str) -> Result<ninocut_core::Vec2, ErrorInfo> {
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    if parts.len() != 2 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be x,y"),
        ));
    }
    let mut numbers = [0.0f32; 2];
    for (index, part) in parts.iter().enumerate() {
        numbers[index] = part.parse::<f32>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be x,y with finite numbers"),
            )
        })?;
        if !numbers[index].is_finite() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be x,y with finite numbers"),
            ));
        }
    }
    Ok(ninocut_core::Vec2::new(numbers[0], numbers[1]))
}

fn parse_color(value: &str) -> Result<ninocut_core::Color, ErrorInfo> {
    let hex = value.trim().strip_prefix('#').ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "fill color must be #rrggbb or #rgb",
        )
    })?;
    let expand = |part: &str| -> Result<u8, ErrorInfo> {
        u8::from_str_radix(part, 16).map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "fill color must be #rrggbb or #rgb",
            )
        })
    };
    let (red, green, blue) = match hex.len() {
        6 => (
            expand(&hex[0..2])?,
            expand(&hex[2..4])?,
            expand(&hex[4..6])?,
        ),
        3 => {
            let red = expand(&hex[0..1])?;
            let green = expand(&hex[1..2])?;
            let blue = expand(&hex[2..3])?;
            (red * 17, green * 17, blue * 17)
        }
        _ => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "fill color must be #rrggbb or #rgb",
            ));
        }
    };
    Ok(ninocut_core::Color::from_srgba8(red, green, blue, 255))
}
fn parse_vec3(value: &str) -> Result<ninocut_core::Vec3, ErrorInfo> {
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    if parts.len() != 2 && parts.len() != 3 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("`{value}` must be x,y,z or x,y (z defaults to 0)"),
        ));
    }
    let mut numbers = [0.0f32; 3];
    for (index, part) in parts.iter().enumerate() {
        numbers[index] = part.parse::<f32>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("`{value}` must be x,y,z or x,y with finite numbers"),
            )
        })?;
        if !numbers[index].is_finite() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("`{value}` must be x,y,z or x,y with finite numbers"),
            ));
        }
    }
    Ok(ninocut_core::Vec3::new(numbers[0], numbers[1], numbers[2]))
}
fn parse_vec4(value: &str) -> Result<ninocut_core::Vec4, ErrorInfo> {
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("`{value}` must be x,y,z,w"),
        ));
    }
    let mut numbers = [0.0f32; 4];
    for (index, part) in parts.iter().enumerate() {
        numbers[index] = part.parse::<f32>().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("`{value}` must be x,y,z,w with finite numbers"),
            )
        })?;
        if !numbers[index].is_finite() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("`{value}` must be x,y,z,w with finite numbers"),
            ));
        }
    }
    Ok(ninocut_core::Vec4::new(
        numbers[0], numbers[1], numbers[2], numbers[3],
    ))
}
fn sanitize_project_name(name: &str) -> String {
    let mut output = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
            output.push(character);
        } else if !output.is_empty() && !output.ends_with('-') {
            output.push('-');
        }
    }
    let trimmed = output.trim_matches('-');
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed.to_string()
    }
}
#[derive(Debug, Deserialize)]
pub(crate) struct DaemonEndpoint {
    port: u16,
    token: String,
}

pub(crate) fn daemon_endpoint_path() -> PathBuf {
    std::env::var_os("NINOCUT_DAEMON_ENDPOINT")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("run").join("daemon.json"))
}

pub(crate) fn read_daemon_endpoint() -> Result<DaemonEndpoint, ErrorInfo> {
    let path = daemon_endpoint_path();
    if !path.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "the NinoCut engine daemon is not running; use `ninocut start`",
        ));
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|error| ErrorInfo::io("read daemon endpoint", error))?;
    serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid daemon endpoint: {error}"),
        )
    })
}

fn daemon_request(request: Request) -> Result<serde_json::Value, ErrorInfo> {
    daemon_request_with_timeout(request, Duration::from_secs(10))
}

pub(crate) fn daemon_request_with_timeout(
    request: Request,
    read_timeout: Duration,
) -> Result<serde_json::Value, ErrorInfo> {
    let endpoint = read_daemon_endpoint()?;
    let address = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("cannot connect to the engine daemon: {error}"),
        )
    })?;
    stream
        .set_read_timeout(Some(read_timeout))
        .map_err(|error| ErrorInfo::io("configure daemon socket", error))?;
    let message = ClientMessage {
        token: endpoint.token,
        request,
    };
    let mut line = serde_json::to_vec(&message).map_err(|error| {
        ErrorInfo::new(ErrorCode::Internal, format!("serialize daemon request: {error}"))
    })?;
    line.push(b'\n');
    stream
        .write_all(&line)
        .map_err(|error| ErrorInfo::io("write daemon request", error))?;
    stream
        .flush()
        .map_err(|error| ErrorInfo::io("flush daemon request", error))?;

    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader
        .read_line(&mut response_line)
        .map_err(|error| ErrorInfo::io("read daemon response", error))?;
    if response_line.trim().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            "the engine daemon closed the connection without a response",
        ));
    }
    let response: Response = serde_json::from_str(&response_line).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("invalid daemon response: {error}"),
        )
    })?;
    if !response.ok {
        let code = match response.error_code.as_deref() {
            Some("invalid_argument") => ErrorCode::InvalidArgument,
            Some("not_found") => ErrorCode::NotFound,
            Some("io") => ErrorCode::Io,
            Some("not_implemented") => ErrorCode::NotImplemented,
            Some("internal") => ErrorCode::Internal,
            _ => ErrorCode::InvalidState,
        };
        return Err(ErrorInfo::new(
            code,
            response
                .error
                .unwrap_or_else(|| "daemon request failed".to_string()),
        ));
    }
    Ok(response.data.unwrap_or(serde_json::Value::Null))
}

fn daemon_command(
    name: &'static str,
    request: Request,
    output: Output,
) -> Result<(), ErrorInfo> {
    let data = daemon_request(request)?;
    if output.is_json() {
        output.success(name, &data)
    } else {
        let serialized = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
        println!("{serialized}");
        Ok(())
    }
}

fn daemon_started_message(status: &serde_json::Value) -> Result<String, ErrorInfo> {
    let pid = status
        .get("pid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                "daemon status did not include a valid pid",
            )
        })?;
    Ok(format!("NinoCut engine daemon started (pid {pid})"))
}

fn dispatch_daemon_start(output: Output) -> Result<(), ErrorInfo> {
    let endpoint = daemon_endpoint_path();
    if endpoint.is_file() {
        if let Ok(data) = daemon_request(Request::Status) {
            return if output.is_json() {
                output.success("start", &data)
            } else {
                println!("NinoCut engine daemon is already running");
                Ok(())
            };
        }
        let _ = std::fs::remove_file(&endpoint);
    }

    let token = make_daemon_token()?;
    spawn_daemon(&endpoint, &token)?;
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(50));
        if endpoint.is_file()
            && daemon_request_with_timeout(Request::Ping, Duration::from_secs(1)).is_ok()
        {
            let status = daemon_request(Request::Status)?;
            return if output.is_json() {
                output.success("start", &status)
            } else {
                println!("{}", daemon_started_message(&status)?);
                Ok(())
            };
        }
    }
    Err(ErrorInfo::new(
        ErrorCode::InvalidState,
        "the engine daemon did not publish its endpoint; check the installation and session logs",
    ))
}

fn dispatch_daemon_stop(output: Output) -> Result<(), ErrorInfo> {
    let endpoint = daemon_endpoint_path();
    if !endpoint.is_file() {
        let payload = serde_json::json!({"stopped": false, "reason": "not running"});
        return if output.is_json() {
            output.success("stop", &payload)
        } else {
            println!("engine daemon is not running");
            Ok(())
        };
    }
    let _ = daemon_request(Request::Shutdown)?;
    for _ in 0..100 {
        if !endpoint.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let payload = serde_json::json!({
        "stopped": true,
        "endpoint_removed": !endpoint.exists(),
    });
    if output.is_json() {
        output.success("stop", &payload)
    } else {
        println!("engine daemon stopped");
        Ok(())
    }
}

fn dispatch_daemon_logs(tail: usize, output: Output) -> Result<(), ErrorInfo> {
    let data = daemon_request(Request::Logs { tail: Some(tail) })?;
    if output.is_json() {
        output.success("logs", &data)
    } else if let Some(entries) = data.as_array() {
        for entry in entries {
            println!(
                "[{}] {} {}",
                entry["timestamp"].as_u64().unwrap_or(0),
                entry["level"].as_str().unwrap_or("info"),
                entry["message"].as_str().unwrap_or("")
            );
        }
        Ok(())
    } else {
        println!("{data}");
        Ok(())
    }
}

fn make_daemon_token() -> Result<String, ErrorInfo> {
    let mut bytes = [0u8; 24];
    if getrandom::fill(&mut bytes).is_err() {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            "could not generate a daemon token",
        ));
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn daemon_spawn_arguments(endpoint: &Path) -> Vec<String> {
    vec![
        "__daemon".to_string(),
        "--endpoint".to_string(),
        endpoint.display().to_string(),
    ]
}

fn spawn_daemon(endpoint: &Path, token: &str) -> Result<(), ErrorInfo> {
    let executable = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate current executable", error))?;
    let arguments = daemon_spawn_arguments(endpoint);
    process_launch::spawn_detached_with_env(
        &executable,
        &arguments,
        &[(daemon_mode::DAEMON_TOKEN_ENV, token)],
    )
    .map_err(|error| ErrorInfo::io("start engine daemon", error))?;
    Ok(())
}
fn dispatch_resources(
    config: Option<PathBuf>,
    frames: Option<&str>,
    min_task_bytes: u64,
    probe: bool,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let config = match config {
        Some(path) => ninocut_resource::GovernorConfig::load(&path).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("load resource config: {error}"),
            )
        })?,
        None => ninocut_resource::GovernorConfig::default(),
    };
    config.validate().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid resource config: {error}"),
        )
    })?;
    let mut snapshot = ninocut_resource::ResourceSnapshot::from_budget(&config.budget);
    let mut probe_report = None;
    if probe {
        let mut system = sysinfo::System::new();
        system.refresh_memory();
        system.refresh_cpu_usage();
        let available = system.available_memory();
        snapshot.available_ram_bytes = available;
        snapshot.cpu_load_percent = system.global_cpu_usage().round().clamp(0.0, 100.0) as u8;
        probe_report = Some(serde_json::json!({
            "total_ram_bytes": system.total_memory(),
            "available_ram_bytes": available,
            "cpu_load_percent": snapshot.cpu_load_percent,
        }));
    }
    let plan = frames
        .map(|range| {
            let (start, end) = parse_frame_range(range)?;
            let range = ninocut_resource::FrameRange::new(start, end).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid frame range: {error}"),
                )
            })?;
            let plan = ninocut_resource::SplitPlan::plan(
                &config.budget,
                &snapshot,
                range,
                min_task_bytes,
            )
            .map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("split plan: {error}"),
                )
            })?;
            let manifest = plan.merge_manifest();
            manifest.verify_complete(plan.total_frames()).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("merge manifest verification: {error}"),
                )
            })?;
            Ok::<_, ErrorInfo>(serde_json::json!({
                "range": { "start": start, "end": end },
                "total_frames": plan.total_frames(),
                "chunks": plan.chunks.iter().map(|chunk| serde_json::json!({
                    "index": chunk.index,
                    "device": chunk.device_id,
                    "device_name": chunk.device_name,
                    "start": chunk.frame_start,
                    "end": chunk.frame_end,
                    "frames": chunk.frame_end.saturating_sub(chunk.frame_start),
                })).collect::<Vec<_>>(),
                "merge": manifest,
            }))
        })
        .transpose()?;
    let adaptive_config = match session_id {
        Some(id) => Some(session::load(id)?.resource_limit),
        None => None,
    };
    let adaptive = if probe || adaptive_config.is_some() {
        let effective = adaptive_config.clone().unwrap_or_default();
        let session_scan = session::list_with_unavailable();
        if !output.is_json() {
            if let Ok((_, unavailable)) = &session_scan {
                session::report_unavailable(unavailable);
            }
        }
        let active_sessions = session_scan
            .map(|(records, _)| u32::try_from(records.len()).unwrap_or(u32::MAX))
            .unwrap_or(1)
            .max(1);
        let measurement = resource_runtime::measure_now(active_sessions)?;
        Some(effective.evaluate(&measurement))
    } else {
        None
    };
    let payload = serde_json::json!({
        "config": config,
        "snapshot": snapshot,
        "plan": plan,
        "min_task_bytes": min_task_bytes,
        "probe": probe_report,
        "adaptive_config": adaptive_config,
        "adaptive": adaptive,
    });
    if output.is_json() {
        output.success("resources", &payload)
    } else {
        println!(
            "resource budget: {} CPU thread(s), {} MiB RAM, {} MiB GPU, {} device(s)",
            config.budget.cpu_threads,
            config.budget.ram_bytes / (1024 * 1024),
            config.budget.gpu_bytes / (1024 * 1024),
            config.budget.devices.len()
        );
        if let Some(plan) = &plan {
            println!(
                "split plan: {} frame(s) in {} chunk(s)",
                plan["total_frames"], plan["chunks"].as_array().map_or(0, Vec::len)
            );
        }
        if let Some(adaptive) = &adaptive {
            println!(
                "adaptive limit: {} (effective RAM {:?} bytes, pressure {}, throttle {}%)",
                adaptive.mode.as_str(),
                adaptive.effective_ram_bytes,
                adaptive.pressure.as_str(),
                adaptive.throttle_percent
            );
        }
        Ok(())
    }
}
fn dispatch_plugin(command: PluginCommand, output: Output) -> Result<(), ErrorInfo> {
    match command {
        PluginCommand::Inspect { path } => {
            let package = NcxPackage::from_path(&path).map_err(plugin_error)?;
            let report = package.inspect();
            if output.is_json() {
                output.success("plugin.inspect", &report)
            } else {
                print_ncx_inspect(&report);
                Ok(())
            }
        }
        PluginCommand::List => {
            let registry = PluginRegistry::read_only(plugin_root());
            let plugins = registry.list_metadata().map_err(plugin_error)?;
            if output.is_json() {
                output.success("plugin.list", &plugins)
            } else {
                print_plugins(&plugins);
                Ok(())
            }
        }
        PluginCommand::Search { query, cache } => {
            let client = marketplace_client(cache, None)?;
            let index = client.index_path();
            let plugins = client.search_local(&query).map_err(marketplace_error)?;
            let plugins_json: Vec<serde_json::Value> = plugins
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "name": entry.name,
                        "repository": entry.repository,
                        "official": entry.official,
                        "suite": entry.suite,
                    })
                })
                .collect();
            let payload = serde_json::json!({
                "query": query,
                "index": index.display().to_string(),
                "plugins": plugins_json,
            });
            if output.is_json() {
                output.success("plugin.search", &payload)
            } else if plugins.is_empty() {
                println!("No marketplace plugins matched `{query}`.");
                Ok(())
            } else {
                for entry in &plugins {
                    println!("{:<32} {}", entry.name, entry.repository);
                }
                Ok(())
            }
        }
        PluginCommand::Install { path, version } => {
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!(
                            "no local plugin directory or .ncx package at `{}`; use `plugin marketplace-install` for marketplace plugins",
                            path.display()
                        ),
                    ));
                }
                Err(error) => return Err(ErrorInfo::io("inspect local plugin source", error)),
            };
            if metadata.file_type().is_symlink() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "local plugin source `{}` must not be a symbolic link",
                        path.display()
                    ),
                ));
            }
            if metadata.is_dir() {
                let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
                let installed = registry
                    .install_local(&path, version.as_deref())
                    .map_err(plugin_error)?;
                if output.is_json() {
                    output.success("plugin.install", &installed)
                } else {
                    println!(
                        "installed {} {} from {}",
                        installed.record.id,
                        installed.record.version,
                        path.display()
                    );
                    Ok(())
                }
            } else if metadata.is_file() {
                let is_ncx = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ncx"));
                if !is_ncx {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "local plugin file `{}` must use the .ncx extension",
                            path.display()
                        ),
                    ));
                }
                if version.is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--version cannot override the package version declared in an .ncx package",
                    ));
                }
                let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
                let package = NcxPackage::from_path(&path).map_err(plugin_error)?;
                let existing = match registry.get(package.id()) {
                    Ok(_) => true,
                    Err(PluginError::NotFound(_)) => false,
                    Err(error) => return Err(plugin_error(error)),
                };
                let installed = if existing {
                    registry.update_ncx(&path).map_err(plugin_error)?
                } else {
                    registry.install_ncx(&path).map_err(plugin_error)?
                };
                if output.is_json() {
                    output.success("plugin.install", &installed)
                } else if existing {
                    println!(
                        "updated {} {} from {}",
                        installed.record.id,
                        installed.record.version,
                        path.display()
                    );
                    Ok(())
                } else {
                    println!(
                        "installed {} {} from {}",
                        installed.record.id,
                        installed.record.version,
                        path.display()
                    );
                    Ok(())
                }
            } else {
                Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "local plugin source `{}` is neither a directory nor an .ncx package file",
                        path.display()
                    ),
                ))
            }
        }
        PluginCommand::Remove { plugin } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            registry.remove(&plugin).map_err(plugin_error)?;
            let payload = serde_json::json!({ "removed": plugin });
            if output.is_json() {
                output.success("plugin.remove", &payload)
            } else {
                println!("removed {plugin}");
                Ok(())
            }
        }
        PluginCommand::Enable { plugin } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let installed = registry.set_enabled(&plugin, true).map_err(plugin_error)?;
            if output.is_json() {
                output.success("plugin.enable", &installed)
            } else {
                println!(
                    "enabled {} {}",
                    installed.record.id, installed.record.version
                );
                Ok(())
            }
        }
        PluginCommand::Disable { plugin } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let installed = registry.set_enabled(&plugin, false).map_err(plugin_error)?;
            if output.is_json() {
                output.success("plugin.disable", &installed)
            } else {
                println!(
                    "disabled {} {}",
                    installed.record.id, installed.record.version
                );
                Ok(())
            }
        }
        PluginCommand::MarketplaceRefresh { cache, repository } => {
            let client = marketplace_client(cache, repository)?;
            let report = client.refresh().map_err(marketplace_error)?;
            if output.is_json() {
                output.success("plugin.marketplace-refresh", &report)
            } else if report.unchanged {
                println!(
                    "marketplace index unchanged: {} plugin(s), sha {}",
                    report.plugins, report.sha
                );
                Ok(())
            } else {
                println!(
                    "refreshed marketplace index: {} plugin(s), sha {} -> {}",
                    report.plugins,
                    report.sha,
                    report.index.display()
                );
                Ok(())
            }
        }
        PluginCommand::MarketplaceInfo { target, cache } => {
            let client = marketplace_client(cache, None)?;
            let info = client.info(&target).map_err(marketplace_error)?;
            if output.is_json() {
                output.success("plugin.marketplace-info", &info)
            } else if let Some(manifest) = &info.manifest {
                println!(
                    "{} ({})\n  repository: {}\n  kind: {}\n  official: {}\n  id: {}\n  effect: {}",
                    manifest.name,
                    info.name,
                    info.repository,
                    info.kind,
                    info.official,
                    manifest.id,
                    manifest.effect.name
                );
                Ok(())
            } else if let Some(suite) = &info.suite_metadata {
                println!(
                    "{} ({})\n  repository: {}\n  kind: {}\n  official: {}\n  plugins: {}",
                    suite.name,
                    info.name,
                    info.repository,
                    info.kind,
                    info.official,
                    suite
                        .plugins
                        .iter()
                        .map(|plugin| plugin.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                Ok(())
            } else {
                println!("{} ({})", info.name, info.repository);
                Ok(())
            }
        }
        PluginCommand::MarketplaceVersions { target, cache } => {
            let client = marketplace_client(cache, None)?;
            let report = client.versions(&target).map_err(marketplace_error)?;
            if output.is_json() {
                output.success("plugin.marketplace-versions", &report)
            } else {
                println!("{} ({})", report.name, report.repository);
                for release in &report.versions {
                    let latest = if release.latest { " latest" } else { "" };
                    let prerelease = if release.prerelease { " prerelease" } else { "" };
                    println!(
                        "  {}{}{} (version {}, {} bytes)",
                        release.tag,
                        latest,
                        prerelease,
                        release.version,
                        release.size.unwrap_or(0)
                    );
                }
                Ok(())
            }
        }
        PluginCommand::MarketplaceInstall {
            target,
            version,
            plugin,
            cache,
        } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let client = marketplace_client(cache, None)?;
            let installed = client
                .install_with_plugin(
                    &registry,
                    &target,
                    marketplace_version_request(&version),
                    plugin.as_deref(),
                )
                .map_err(marketplace_error)?;
            if output.is_json() {
                output.success("plugin.marketplace-install", &installed)
            } else {
                println!(
                    "installed {} {} ({}) from {}",
                    installed.record.id,
                    installed.record.version,
                    installed.record.tag.as_deref().unwrap_or("local"),
                    installed
                        .record
                        .repository
                        .as_deref()
                        .unwrap_or("unknown")
                );
                Ok(())
            }
        }
        PluginCommand::MarketplaceUpdate {
            plugin,
            version,
            cache,
        } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let client = marketplace_client(cache, None)?;
            let installed = client
                .update(&registry, &plugin, marketplace_version_request(&version))
                .map_err(marketplace_error)?;
            if output.is_json() {
                output.success("plugin.marketplace-update", &installed)
            } else {
                println!(
                    "updated {} to {} ({})",
                    installed.record.id,
                    installed.record.version,
                    installed.record.tag.as_deref().unwrap_or("local")
                );
                Ok(())
            }
        }
        PluginCommand::InstallOfficial {
            version,
            cache,
            dry_run,
        } => {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let client = marketplace_client(cache, None)?;
            let report = client
                .install_official_suite(
                    &registry,
                    marketplace_version_request(&version),
                    dry_run,
                )
                .map_err(marketplace_error)?;
            if output.is_json() {
                if report.counts.failed > 0 {
                    return Err(official_suite_error(&report));
                }
                output.success("plugin.install-official", &report)
            } else {
                print_official_suite_summary(&report, "official plugin suite");
                if report.counts.failed > 0 {
                    return Err(official_suite_error(&report));
                }
                Ok(())
            }
        }
        PluginCommand::MarketplacePublish { .. } => Err(ErrorInfo::new(
            ErrorCode::NotImplemented,
            "plugin marketplace-publish is not implemented; plugin repositories are discovered through the NinoCut-marketplace GitHub topic",
        )),
    }
}

const OFFICIAL_PLUGINS_COMMAND: &str = "ninocut plugin install-official --json";

fn official_suite_error(report: &ninocut_plugins::OfficialSuiteReport) -> ErrorInfo {
    let failures = if report.failures.is_empty() {
        "no failure detail".to_string()
    } else {
        report.failures.join("; ")
    };
    ErrorInfo::new(
        ErrorCode::InvalidState,
        format!(
            "official plugin suite install failed for {} plugin(s) (installed {}, updated {}, skipped {}): {failures}",
            report.counts.failed,
            report.counts.installed,
            report.counts.updated,
            report.counts.skipped
        ),
    )
}

fn print_official_suite_summary(report: &ninocut_plugins::OfficialSuiteReport, prefix: &str) {
    let status = if report.counts.failed > 0 {
        "failed"
    } else if report.dry_run {
        "dry_run"
    } else {
        "ok"
    };
    let total_mib = report.total_bytes as f64 / (1024.0 * 1024.0);
    let downloaded_mib = report.downloaded_bytes as f64 / (1024.0 * 1024.0);
    println!(
        "{prefix}: {} ({}) release {} status {}",
        report.target, report.repository, report.release_tag, status
    );
    println!(
        "  official: {}; available: {}; missing: {}; local: {}; matching installed: {}",
        report.official_plugins,
        report.available_plugins,
        report.missing_plugins,
        report.local_plugins,
        report.local_matching_installed
    );
    println!(
        "  size: {:.2} MiB ({} bytes); downloaded: {:.2} MiB ({} bytes)",
        total_mib, report.total_bytes, downloaded_mib, report.downloaded_bytes
    );
    println!(
        "  counts: installed={} updated={} skipped={} failed={} missing={} planned={}",
        report.counts.installed,
        report.counts.updated,
        report.counts.skipped,
        report.counts.failed,
        report.counts.missing,
        report.counts.planned
    );
    for plugin in &report.plugins {
        match &plugin.error {
            Some(error) => println!("  {}: {} ({error})", plugin.id, plugin.status),
            None => println!("  {}: {}", plugin.id, plugin.status),
        }
    }
    for failure in &report.failures {
        println!("  failure: {failure}");
        println!("  hint: rerun `{OFFICIAL_PLUGINS_COMMAND}` to retry failed plugins");
    }
}

fn plugin_cache_dir(cache: Option<PathBuf>) -> PathBuf {
    cache
        .or_else(|| {
            std::env::var_os("NINOCUT_PLUGIN_CACHE")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| default_install_root().join("cache").join("marketplace"))
}

fn marketplace_client(
    cache: Option<PathBuf>,
    repository: Option<String>,
) -> Result<MarketplaceClient, ErrorInfo> {
    let mut config = MarketplaceConfig::from_env(plugin_cache_dir(cache));
    if let Some(repository) = repository {
        config = config.with_repository(repository).map_err(marketplace_error)?;
    }
    // Inject the current UTC time once at the CLI boundary so lazy marketplace
    // schedule checks are deterministic and never read wall-clock time deep in
    // marketplace client logic.
    let now_unix = i64::try_from(unix_secs()).unwrap_or(i64::MAX);
    Ok(MarketplaceClient::new(config).with_now_unix(now_unix))
}

fn marketplace_version_request(version: &str) -> Option<&str> {
    ninocut_plugins::normalize_version_request(Some(version))
}

fn marketplace_error(error: MarketplaceError) -> ErrorInfo {
    let code = match &error {
        MarketplaceError::NotFound(_) => ErrorCode::NotFound,
        MarketplaceError::AlreadyInstalled(_) => ErrorCode::InvalidState,
        MarketplaceError::Io(_)
        | MarketplaceError::Network(_)
        | MarketplaceError::Http { .. } => ErrorCode::Io,
        _ => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, error.to_string())
}
const MAX_EFFECT_DATA_INPUT_BYTES: usize = 16 * 1024 * 1024;

enum PostEffectParams {
    Compiled(EffectParams),
    LegacyHex(Vec<u8>),
}

impl PostEffectParams {
    fn bytes_at(&self, frame_index: u64) -> Vec<u8> {
        match self {
            Self::Compiled(params) => params.bytes_at(frame_index),
            Self::LegacyHex(bytes) => bytes.clone(),
        }
    }
}

struct LoadedEffectInput {
    name: String,
    data: LoadedEffectInputData,
}

enum LoadedEffectInputData {
    Rgba8 {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    RawBytes(Vec<u8>),
}

fn parse_hex_effect_params(trimmed: &str) -> Result<Vec<u8>, ErrorInfo> {
    if trimmed.len() % 2 != 0 || !trimmed.is_ascii() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "effect params must be a JSON object or an even number of hexadecimal characters",
        ));
    }
    let mut params = Vec::with_capacity(trimmed.len() / 2);
    for index in (0..trimmed.len()).step_by(2) {
        params.push(
            u8::from_str_radix(&trimmed[index..index + 2], 16).map_err(|_| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "effect params must be a JSON object or hexadecimal",
                )
            })?,
        );
    }
    Ok(params)
}

fn compile_effect_params(
    manifest: &PluginManifest,
    raw: &str,
    preset: &str,
) -> Result<PostEffectParams, ErrorInfo> {
    let preset = if preset.is_empty() { None } else { Some(preset) };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('{') || trimmed.starts_with('[') {
        let params = manifest
            .compile_params(trimmed, preset)
            .map_err(|error| ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()))?;
        Ok(PostEffectParams::Compiled(params))
    } else {
        if let Some(preset) = preset {
            manifest
                .compile_params("", Some(preset))
                .map_err(|error| ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()))?;
        }
        let bytes = parse_hex_effect_params(trimmed)?;
        Ok(PostEffectParams::LegacyHex(bytes))
    }
}

fn read_effect_data_input(path: &Path, name: &str) -> Result<Vec<u8>, ErrorInfo> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| ErrorInfo::io(&format!("read effect input '{name}'"), error))?;
    if metadata.len() > MAX_EFFECT_DATA_INPUT_BYTES as u64 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "effect data input '{name}' is {} bytes, above the {MAX_EFFECT_DATA_INPUT_BYTES} byte limit",
                metadata.len()
            ),
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| ErrorInfo::io(&format!("read effect input '{name}'"), error))?;
    if bytes.len() > MAX_EFFECT_DATA_INPUT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "effect data input '{name}' is {} bytes, above the {MAX_EFFECT_DATA_INPUT_BYTES} byte limit",
                bytes.len()
            ),
        ));
    }
    Ok(bytes)
}

fn effect_image_decode_error(name: &str, error: ninocut_codec::CodecError) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("decode effect input '{name}': {error}"),
    )
}

fn read_effect_image_input(
    path: &Path,
    name: &str,
) -> Result<(u32, u32, Vec<u8>), ErrorInfo> {
    let bytes = std::fs::read(path)
        .map_err(|error| ErrorInfo::io(&format!("read effect input '{name}'"), error))?;
    let format = ninocut_codec::probe_path(path).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("probe effect input '{name}': {error}"),
        )
    })?;
    let frame = match format {
        ninocut_codec::ContainerFormat::Png => ninocut_codec::decode_png(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Bmp => ninocut_codec::decode_bmp(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Tga => ninocut_codec::decode_tga(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Ico => ninocut_codec::decode_ico(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Dds => ninocut_codec::decode_dds(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Ktx2 => ninocut_codec::decode_ktx2(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Jpeg => ninocut_codec::decode_jpeg(&bytes)
            .map_err(|error| effect_image_decode_error(name, error))?,
        ninocut_codec::ContainerFormat::Gif => {
            let mut frames = ninocut_codec::decode_gif(&bytes)
                .map_err(|error| effect_image_decode_error(name, error))?;
            if frames.is_empty() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("effect input '{name}' is an empty GIF"),
                ));
            }
            frames.remove(0)
        }
        ninocut_codec::ContainerFormat::Webp => match ninocut_codec::decode_webp(&bytes) {
            Ok(frame) => frame,
            Err(primary) => match ninocut_codec::decode_webp_frames(&bytes) {
                Ok(mut frames) if !frames.is_empty() => frames.remove(0),
                _ => return Err(effect_image_decode_error(name, primary)),
            },
        },
        _ => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("effect input '{name}' must be a PNG, JPEG, BMP, DDS, KTX2, TGA, ICO, GIF, or WebP image"),
            ));
        }
    };
    let width = frame.width();
    let height = frame.height();
    let rgba = frame.into_rgba();
    let limits = ninocut_plugins::EffectLimits::default();
    if width == 0 || height == 0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("effect input '{name}' dimensions must be positive"),
        ));
    }
    if width > limits.max_dimension || height > limits.max_dimension {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "effect input '{name}' {width}x{height} exceeds the {} pixel limit",
                limits.max_dimension
            ),
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("effect input '{name}' dimensions overflow a byte count"),
            )
        })?;
    if rgba.len() != expected {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "effect input '{name}' has {} bytes, expected {expected} for {width}x{height} RGBA8",
                rgba.len()
            ),
        ));
    }
    if expected > limits.max_input_bytes {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "effect input '{name}' of {expected} bytes exceeds the {} byte input limit",
                limits.max_input_bytes
            ),
        ));
    }
    Ok((width, height, rgba))
}

fn load_effect_extra_inputs(
    manifest: &PluginManifest,
    extra_inputs: &[String],
) -> Result<Vec<LoadedEffectInput>, ErrorInfo> {
    let mut supplied: BTreeMap<String, PathBuf> = BTreeMap::new();
    for argument in extra_inputs {
        let Some((name, path)) = argument.split_once('=') else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--effect-input must be NAME=PATH, got '{argument}'"),
            ));
        };
        let name = name.trim();
        if name.is_empty() || path.is_empty() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--effect-input must be NAME=PATH, got '{argument}'"),
            ));
        }
        if !manifest
            .effect
            .inputs
            .iter()
            .any(|input| input.name == name)
        {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("unknown effect input '{name}'"),
            ));
        }
        if supplied
            .insert(name.to_string(), PathBuf::from(path))
            .is_some()
        {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("duplicate effect input '{name}'"),
            ));
        }
    }
    let mut loaded = Vec::new();
    for spec in &manifest.effect.inputs {
        let Some(path) = supplied.get(&spec.name) else {
            if spec.required
                && !matches!(
                    spec.role,
                    InputRole::PreviousFrame | InputRole::NextFrame
                )
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("missing required effect input '{}'", spec.name),
                ));
            }
            continue;
        };
        let data = if spec.role == InputRole::Data {
            LoadedEffectInputData::RawBytes(read_effect_data_input(path, &spec.name)?)
        } else {
            let (width, height, rgba) = read_effect_image_input(path, &spec.name)?;
            LoadedEffectInputData::Rgba8 {
                width,
                height,
                rgba,
            }
        };
        loaded.push(LoadedEffectInput {
            name: spec.name.clone(),
            data,
        });
    }
    Ok(loaded)
}

fn effect_output_frame(
    source: &ninocut_render::Frame,
    output: ninocut_plugins::EffectOutput,
    allow_custom_dimensions: bool,
) -> Result<ninocut_render::Frame, ErrorInfo> {
    if !allow_custom_dimensions
        && (output.width != source.width() || output.height != source.height())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "effect changed the frame dimensions from {}x{} to {}x{}; custom output requires a v3 manifest with effect.output.dimensions = \"custom\"",
                source.width(),
                source.height(),
                output.width,
                output.height
            ),
        ));
    }
    if output.format != ninocut_plugins::OUTPUT_FORMAT_RGBA8
        && output.format != ninocut_plugins::OUTPUT_FORMAT_RGBA32F
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!("effect produced unsupported output format {}", output.format),
        ));
    }
    ninocut_render::Frame::from_rgba8(output.width, output.height, output.rgba)
        .map_err(render_error)
}

fn audio_effect_host_error(context: &str, error: ninocut_plugins::HostError) -> ErrorInfo {
    let code = match &error {
        ninocut_plugins::HostError::WrongMedia { .. }
        | ninocut_plugins::HostError::InvalidInput(_) => ErrorCode::InvalidArgument,
        _ => ErrorCode::InvalidState,
    };
    ErrorInfo::new(code, format!("{context}: {error}"))
}

pub(crate) struct AudioEffect {
    effect: ninocut_plugins::WasmEffect,
    params: Vec<u8>,
    limits: ninocut_plugins::EffectLimits,
    fuel: plugin_host::ResolvedFuelLimits,
}

impl AudioEffect {
    pub(crate) fn load(
        plugin: &str,
        params_arg: &str,
        preset: &str,
        effect_fuel_limit: Option<u64>,
    ) -> Result<Self, ErrorInfo> {
        let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
        let installed = registry.get(plugin).map_err(plugin_error)?;
        let manifest = installed.manifest.clone();
        if manifest.effect.media != ninocut_plugins::EffectMedia::Audio {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "plugin `{plugin}` is a {} effect, not an audio effect; audio effects require ninocut.plugin/v3 with effect.media = \"audio\"",
                    manifest.effect.media.as_str()
                ),
            ));
        }
        let preset = if preset.is_empty() { None } else { Some(preset) };
        let params = manifest
            .compile_params(params_arg.trim(), preset)
            .map_err(|error| ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()))?;
        let params_bytes = params.bytes_at(0);
        let fuel =
            plugin_host::resolve_effect_limits(manifest.effect.fuel_limit, effect_fuel_limit)?;
        let host = ninocut_plugins::WasmHost::new(fuel.limits.clone()).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!("audio effect host: {error}"),
            )
        })?;
        let limits = host.limits().clone();
        let effect = host
            .load(&installed)
            .map_err(|error| audio_effect_host_error("load audio effect", error))?;
        if effect.media() != ninocut_plugins::EffectMedia::Audio {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("plugin `{plugin}` did not load as an audio effect"),
            ));
        }
        Ok(Self {
            effect,
            params: params_bytes,
            limits,
            fuel,
        })
    }

    pub(crate) fn plugin_id(&self) -> &str {
        self.effect.plugin_id()
    }

    pub(crate) fn limits(&self) -> &ninocut_plugins::EffectLimits {
        &self.limits
    }

    pub(crate) fn fuel_summary(
        &self,
        interleaved_samples: Option<usize>,
        basis: &'static str,
    ) -> plugin_host::AudioEffectFuelSummary {
        plugin_host::AudioEffectFuelSummary::new(
            &self.fuel,
            self.effect.plugin_id(),
            interleaved_samples,
            basis,
        )
    }

    pub(crate) fn apply(
        &mut self,
        sample_rate: u32,
        channels: u32,
        interleaved: &[f32],
    ) -> Result<ninocut_plugins::AudioEffectOutput, ErrorInfo> {
        if !(8_000..=192_000).contains(&sample_rate) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("audio effect sample rate must be 8000..=192000 Hz, got {sample_rate}"),
            ));
        }
        if channels == 0 || channels > 8 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("audio effect supports 1..=8 channels, got {channels}"),
            ));
        }
        if interleaved.is_empty() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "audio effect input must contain at least one frame",
            ));
        }
        let channels_usize = channels as usize;
        if interleaved.len() % channels_usize != 0 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "audio effect input has {} samples, which is not a multiple of {channels} channels",
                    interleaved.len()
                ),
            ));
        }
        if interleaved.len() > self.limits.max_audio_samples {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "audio input has {} samples, above the {} sample limit",
                    interleaved.len(),
                    self.limits.max_audio_samples
                ),
            ));
        }
        let bytes = interleaved.len().checked_mul(4).ok_or_else(|| {
            ErrorInfo::new(ErrorCode::InvalidArgument, "audio input byte size overflow")
        })?;
        if bytes > self.limits.max_input_bytes || bytes > self.limits.max_output_bytes {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "audio input of {bytes} bytes exceeds the audio effect buffer limit (input {}, output {})",
                    self.limits.max_input_bytes, self.limits.max_output_bytes
                ),
            ));
        }
        let Self { effect, params, .. } = self;
        let input = ninocut_plugins::AudioEffectInput {
            sample_rate,
            channels,
            interleaved,
            params: params.as_slice(),
        };
        effect
            .run_audio(&input)
            .map_err(|error| audio_effect_host_error("audio effect failed", error))
    }
}

struct PostEffect {
    manifest: PluginManifest,
    effect: ninocut_plugins::WasmEffect,
    params: PostEffectParams,
    extra_inputs: Vec<LoadedEffectInput>,
    allow_custom_dimensions: bool,
    fuel: plugin_host::ResolvedFuelLimits,
}

impl PostEffect {
    fn load(
        plugin: &str,
        params_arg: &str,
        preset: &str,
        extra_inputs: &[String],
        effect_fuel_limit: Option<u64>,
    ) -> Result<Self, ErrorInfo> {
        let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
        let installed = registry.get(plugin).map_err(plugin_error)?;
        let manifest = installed.manifest.clone();
        let params = compile_effect_params(&manifest, params_arg, preset)?;
        let loaded_inputs = load_effect_extra_inputs(&manifest, extra_inputs)?;
        let allow_custom_dimensions = manifest.is_abi_v2()
            && manifest
                .effect
                .output
                .as_ref()
                .is_some_and(|output| output.dimensions == OutputDimensions::Custom);
        let fuel =
            plugin_host::resolve_effect_limits(manifest.effect.fuel_limit, effect_fuel_limit)?;
        let host = ninocut_plugins::WasmHost::new(fuel.limits.clone()).map_err(|error| {
            ErrorInfo::new(ErrorCode::InvalidState, format!("effect host: {error}"))
        })?;
        let effect = host.load(&installed).map_err(|error| {
            ErrorInfo::new(ErrorCode::InvalidState, format!("load effect: {error}"))
        })?;
        Ok(Self {
            manifest,
            effect,
            params,
            extra_inputs: loaded_inputs,
            allow_custom_dimensions,
            fuel,
        })
    }

    fn fuel_summary(
        &self,
        source_width: u32,
        source_height: u32,
    ) -> plugin_host::PostEffectFuelSummary {
        plugin_host::PostEffectFuelSummary::new(
            &self.fuel,
            &self.manifest.id,
            source_width,
            source_height,
        )
    }

    fn apply(
        &mut self,
        frame: &ninocut_render::Frame,
        frame_index: u64,
        frame_rate: FrameRate,
        duration_frames: u64,
        previous: Option<&ninocut_render::Frame>,
        next: Option<&ninocut_render::Frame>,
    ) -> Result<ninocut_render::Frame, ErrorInfo> {
        let params_bytes = self.params.bytes_at(frame_index);
        let allow_custom_dimensions = self.allow_custom_dimensions;
        let abi_v2 = self.manifest.is_abi_v2();
        if abi_v2
            != (self.effect.abi_version() == ninocut_plugins::EFFECT_ABI_VERSION_V2)
        {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                "effect manifest schema does not match the loaded ABI version",
            ));
        }
        if abi_v2 {
            let context = EffectFrameContext {
                frame_index,
                fps_num: frame_rate.numerator,
                fps_den: frame_rate.denominator,
                duration_frames,
            };
            let mut named_inputs: Vec<EffectNamedInput<'_>> =
                Vec::with_capacity(self.manifest.effect.inputs.len());
            for spec in &self.manifest.effect.inputs {
                let name = spec.name.as_str();
                if let Some(loaded) = self
                    .extra_inputs
                    .iter()
                    .find(|input| input.name == spec.name)
                {
                    match &loaded.data {
                        LoadedEffectInputData::Rgba8 {
                            width,
                            height,
                            rgba,
                        } => named_inputs.push(EffectNamedInput {
                            name,
                            data: EffectNamedInputData::Rgba8 {
                                width: *width,
                                height: *height,
                                rgba: rgba.as_slice(),
                            },
                        }),
                        LoadedEffectInputData::RawBytes(bytes) => named_inputs.push(EffectNamedInput {
                            name,
                            data: EffectNamedInputData::RawBytes(bytes.as_slice()),
                        }),
                    }
                    continue;
                }
                let neighbor = match spec.role {
                    InputRole::PreviousFrame => previous,
                    InputRole::NextFrame => next,
                    _ => None,
                };
                if let Some(neighbor) = neighbor {
                    named_inputs.push(EffectNamedInput {
                        name,
                        data: EffectNamedInputData::Rgba8 {
                            width: neighbor.width(),
                            height: neighbor.height(),
                            rgba: neighbor.pixels(),
                        },
                    });
                }
            }
            let input = ninocut_plugins::EffectInputV2 {
                width: frame.width(),
                height: frame.height(),
                rgba: frame.pixels(),
                params: &params_bytes,
                context,
                inputs: &named_inputs,
            };
            let output = self.effect.run_v2(&input).map_err(|error| {
                ErrorInfo::new(ErrorCode::InvalidState, format!("effect failed: {error}"))
            })?;
            effect_output_frame(frame, output, allow_custom_dimensions)
        } else {
            let input = ninocut_plugins::EffectInput {
                width: frame.width(),
                height: frame.height(),
                rgba: frame.pixels(),
                params: &params_bytes,
            };
            let output = self.effect.run(&input).map_err(|error| {
                ErrorInfo::new(ErrorCode::InvalidState, format!("effect failed: {error}"))
            })?;
            effect_output_frame(frame, output, allow_custom_dimensions)
        }
    }
}

/// Applies an effect sequentially over raw source-sized frames. Temporal
/// neighbor inputs always come from the raw `frames` slice (source
/// dimensions); only returned output frames may use custom dimensions. All
/// output frames must share identical dimensions.
fn apply_post_effect_frames(
    effect: Option<&mut PostEffect>,
    frames: Vec<ninocut_render::Frame>,
    start: u64,
    frame_rate: FrameRate,
    duration_frames: u64,
) -> Result<Vec<ninocut_render::Frame>, ErrorInfo> {
    let Some(effect) = effect else {
        return Ok(frames);
    };
    let mut output = Vec::with_capacity(frames.len());
    let mut output_dimensions: Option<(u32, u32)> = None;
    for index in 0..frames.len() {
        let previous = if index > 0 {
            Some(&frames[index - 1])
        } else {
            None
        };
        let next = if index + 1 < frames.len() {
            Some(&frames[index + 1])
        } else {
            None
        };
        let frame_index = start.saturating_add(index as u64);
        let applied = effect.apply(
            &frames[index],
            frame_index,
            frame_rate,
            duration_frames,
            previous,
            next,
        )?;
        if let Some((width, height)) = output_dimensions {
            if applied.width() != width || applied.height() != height {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "effect produced varying output dimensions at frame {frame_index}: {}x{}, expected {width}x{height}; all final frames must share identical dimensions",
                        applied.width(),
                        applied.height()
                    ),
                ));
            }
        } else {
            output_dimensions = Some((applied.width(), applied.height()));
        }
        output.push(applied);
    }
    Ok(output)
}

#[derive(Debug, Clone, Serialize)]
struct MotionBlurSummary {
    enabled: bool,
    active: bool,
    shutter_angle_degrees: f32,
    samples: u32,
    subframes_per_frame: u32,
}

impl MotionBlurSummary {
    fn from_settings(settings: &ninocut_scene::MotionBlurSettings) -> Self {
        Self {
            enabled: settings.enabled,
            active: settings.is_active(),
            shutter_angle_degrees: settings.shutter_angle_degrees,
            samples: settings.samples,
            subframes_per_frame: settings.subframe_count(),
        }
    }
}

fn validate_motion_blur_args(args: &MotionBlurArgs) -> Result<(), ErrorInfo> {
    if args.motion_blur && args.no_motion_blur {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--motion-blur and --no-motion-blur cannot be combined",
        ));
    }
    if let Some(degrees) = args.shutter_angle {
        if !degrees.is_finite() || !(0.0..=360.0).contains(&degrees) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--shutter-angle must be finite and within 0..=360 degrees, got {degrees}"),
            ));
        }
    }
    if let Some(samples) = args.motion_blur_samples {
        if !(1..=ninocut_scene::MAX_MOTION_BLUR_SAMPLES).contains(&samples) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "--motion-blur-samples must be within 1..={}, got {samples}",
                    ninocut_scene::MAX_MOTION_BLUR_SAMPLES
                ),
            ));
        }
    }
    Ok(())
}

fn motion_blur_override_from_args(args: &MotionBlurArgs) -> MotionBlurOverride {
    MotionBlurOverride {
        enabled: if args.motion_blur {
            Some(true)
        } else if args.no_motion_blur {
            Some(false)
        } else {
            None
        },
        shutter_angle_degrees: args.shutter_angle,
        samples: args.motion_blur_samples,
    }
}

fn resolve_cli_motion_blur(
    scene: &ninocut_scene::Scene,
    args: &MotionBlurArgs,
) -> Result<(MotionBlurOverride, ninocut_scene::MotionBlurSettings), ErrorInfo> {
    validate_motion_blur_args(args)?;
    let overrides = motion_blur_override_from_args(args);
    let effective = resolve_motion_blur(scene, Some(overrides))
        .map_err(|error| ErrorInfo::new(ErrorCode::InvalidArgument, format!("motion blur: {error}")))?;
    Ok((overrides, effective))
}

#[derive(Debug, Serialize)]
struct RenderSummary {
    output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    clip: Option<String>,
    frames: u64,
    width: u32,
    height: u32,
    fps: String,
    backend: String,
    motion_blur: MotionBlurSummary,
    format: String,
    video_codec: String,
    audio_codec: Option<String>,
    dry_run: bool,
    warnings: Vec<RenderWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_jobs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_chunks: Option<Vec<SplitChunkSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_workers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_devices: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limiter: Option<resource_runtime::LimiterReport>,
    encoding: EncodingSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<RenderAudioSummary>,
}

#[derive(Debug, Clone, Serialize)]
struct EncodingSummary {
    video_quality: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_bitrate_kbps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_quality: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_bitrate_effective_kbps: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_bitrate_mapping: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct RenderAudioPluginSummary {
    plugin_id: String,
    frames: u32,
    channels: u32,
    sample_rate: u32,
    fuel_used: u64,
}

#[derive(Debug, Serialize)]
struct RenderAudioSummary {
    source: String,
    analysis: AudioAnalysis,
    #[serde(skip_serializing_if = "Option::is_none")]
    analysis_before: Option<AudioAnalysis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin: Option<RenderAudioPluginSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    normalization: Option<NormalizeReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mastering: Option<MasteringReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pre_clamp_peak: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clipped_samples: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderOutputFormat {
    Png,
    Jpeg,
    Mp4,
    Gif,
    Webm,
    Mkv,
    Webp,
    Mov,
    Ogv,
    Ivf,
    Hevc,
}

impl RenderOutputFormat {
    fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "mp4" => Some(Self::Mp4),
            "gif" => Some(Self::Gif),
            "webm" => Some(Self::Webm),
            "mkv" => Some(Self::Mkv),
            "webp" => Some(Self::Webp),
            "mov" => Some(Self::Mov),
            "ogv" => Some(Self::Ogv),
            "ivf" => Some(Self::Ivf),
            "hevc" => Some(Self::Hevc),
            _ => None,
        }
    }

    const fn format_name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
            Self::Webm => "webm",
            Self::Mkv => "mkv",
            Self::Webp => "webp",
            Self::Mov => "mov",
            Self::Ogv => "ogv",
            Self::Ivf => "ivf",
            Self::Hevc => "hevc",
        }
    }

    const fn default_video_codec(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Mp4 => "h264",
            Self::Gif => "gif",
            Self::Webm => "vp9",
            Self::Mkv => "h264",
            Self::Webp => "webp",
            Self::Mov => "prores",
            Self::Ogv => "theora",
            Self::Ivf => "vp8",
            Self::Hevc => "hevc",
        }
    }

    const fn supports_audio(self) -> bool {
        matches!(self, Self::Mp4 | Self::Webm | Self::Mkv | Self::Mov)
    }
}

#[derive(Debug, Clone, Serialize)]
struct RenderRangeSummary {
    start: u64,
    end: u64,
}

#[derive(Debug, Clone, Serialize)]
struct RenderAudioPlan {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    explicit_audio: Option<String>,
    timeline_audio: bool,
    codec: Option<String>,
    normalize_audio: bool,
    mastering: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_lufs: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bitrate_kbps: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
struct RenderFontsSummary {
    source: String,
    faces: usize,
    families: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    ninocut_fonts: Option<String>,
    user_fonts: String,
    user_fonts_count: usize,
    user_font_faces: usize,
}

#[derive(Debug, Serialize)]
struct RenderDryRunSummary {
    dry_run: bool,
    output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    clip: Option<String>,
    format: String,
    video_codec: String,
    audio_codec: Option<String>,
    width: u32,
    height: u32,
    fps: String,
    frames: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame: Option<u64>,
    range: RenderRangeSummary,
    quality: String,
    mastering: bool,
    encoding: EncodingSummary,
    audio_plan: RenderAudioPlan,
    fonts: RenderFontsSummary,
    backend: String,
    motion_blur: MotionBlurSummary,
    warnings: Vec<RenderWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_jobs: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_chunks: Option<Vec<SplitChunkSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect_plugin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect_inputs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_effect_plugin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_effect_preset: Option<String>,
    plugin_fuel: PluginFuelSummary,
}

struct RenderPlan {
    session_record: session::SessionRecord,
    project_file: PathBuf,
    input: LoadedInput,
    frame_rate: FrameRate,
    output_path: PathBuf,
    format: RenderOutputFormat,
    video_codec: &'static str,
    audio_codec: &'static str,
    quality: String,
    width: u32,
    height: u32,
    start: u64,
    end: u64,
    clip: Option<String>,
    preset_quality: u8,
    effective_video_quality: u8,
    effective_audio_bitrate_kbps: Option<u16>,
    video_quality_override: Option<u8>,
    encoding_summary: EncodingSummary,
    audio: Option<PathBuf>,
    backend: String,
    split: Option<u32>,
    strict_warnings: bool,
    normalize_audio: bool,
    mastering: bool,
    target_lufs: f32,
    effect_plugin: Option<String>,
    effect_params: String,
    effect_preset: String,
    effect_inputs: Vec<String>,
    audio_effect_plugin: Option<String>,
    audio_effect_params: String,
    audio_effect_preset: String,
    effect_fuel_limit: Option<u64>,
    motion_blur: MotionBlurOverride,
    effective_motion_blur: ninocut_scene::MotionBlurSettings,
}

fn dispatch_render(
    command: RenderCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        RenderCommand::Start {
            project,
            output: output_path,
            audio,
            clip,
            quality,
            effect_plugin,
            effect_params,
            effect_preset,
            effect_inputs,
            frame,
            frames,
            width,
            height,
            fps,
            backend,
            motion_blur,
            split,
            strict_warnings,
            video_quality,
            video_codec,
            audio_codec,
            audio_bitrate,
            encoding_preset,
            normalize_audio,
            mastering,
            audio_effect_plugin,
            audio_effect_params,
            audio_effect_preset,
            effect_fuel_limit,
            target_lufs,
            dry_run,
        } => render_start(
            project,
            output_path,
            audio,
            quality,
            clip,
            effect_plugin,
            effect_params,
            effect_preset,
            effect_inputs,
            frame,
            frames,
            width,
            height,
            fps.as_deref(),
            &backend,
            motion_blur,
            split,
            strict_warnings,
            video_quality,
            &video_codec,
            &audio_codec,
            audio_bitrate,
            encoding_preset,
            normalize_audio,
            mastering,
            audio_effect_plugin,
            audio_effect_params,
            audio_effect_preset,
            effect_fuel_limit,
            target_lufs,
            dry_run,
            session_id,
            output,
        ),
        RenderCommand::Stop => {
            active_session(session_id)?;
            daemon_command("render.stop", Request::RenderStop, output)
        }
        RenderCommand::Status => {
            active_session(session_id)?;
            daemon_command("render.status", Request::RenderStatus, output)
        }
    }
}

/// Owns a temporary mixed timeline WAV and removes it on drop, including
/// error paths.
struct TemporaryAudio {
    path: Option<PathBuf>,
}

impl TemporaryAudio {
    fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    fn as_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

impl Drop for TemporaryAudio {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Resolve and validate every render option shared by real rendering and
/// `--dry-run` without creating output directories, mixing audio, or rendering
/// frames.
#[allow(clippy::too_many_arguments)]
fn resolve_render_plan(
    project: Option<PathBuf>,
    output_path: Option<PathBuf>,
    audio: Option<PathBuf>,
    quality: Option<String>,
    clip: Option<String>,
    frame: Option<u64>,
    frames: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<&str>,
    backend: &str,
    motion_blur: &MotionBlurArgs,
    split: Option<u32>,
    strict_warnings: bool,
    video_quality: Option<u8>,
    video_codec: &str,
    audio_codec: &str,
    audio_bitrate: Option<u16>,
    encoding_preset: Option<String>,
    normalize_audio: bool,
    mastering: bool,
    target_lufs: Option<f32>,
    effect_plugin: Option<&str>,
    effect_params: String,
    effect_preset: String,
    effect_inputs: Vec<String>,
    audio_effect_plugin: Option<&str>,
    audio_effect_params: String,
    audio_effect_preset: String,
    effect_fuel_limit: Option<u64>,
    session_id: Option<&str>,
) -> Result<RenderPlan, ErrorInfo> {
    validate_motion_blur_args(motion_blur)?;
    if let Some(limit) = effect_fuel_limit {
        plugin_host::validate_effect_fuel_limit_arg(limit)?;
    }
    if let Some(value) = video_quality {
        if !(1..=100).contains(&value) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--video-quality must be between 1 and 100, got {value}"),
            ));
        }
    }
    let preset_values = match encoding_preset.as_deref() {
        Some(preset) => match preset.trim().to_ascii_lowercase().as_str() {
            "web" => Some((55u8, 96u16)),
            "balanced" => Some((70u8, 128u16)),
            "high" => Some((85u8, 168u16)),
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown encoding preset `{other}`; use web, balanced, or high"),
                ));
            }
        },
        None => None,
    };
    let preset_name = encoding_preset.map(|preset| preset.trim().to_ascii_lowercase());
    if target_lufs.is_some() && !normalize_audio && !mastering {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--target-lufs requires --normalize-audio or --mastering",
        ));
    }
    if audio_effect_plugin.is_none()
        && (!audio_effect_params.trim().is_empty() || !audio_effect_preset.is_empty())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--audio-effect-params/--audio-effect-preset require --audio-effect-plugin",
        ));
    }
    let target_lufs_value = target_lufs.unwrap_or(-14.0);
    if (normalize_audio || mastering)
        && (!target_lufs_value.is_finite() || !(-70.0..=-5.0).contains(&target_lufs_value))
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "target_lufs must be finite and within -70..=-5 LUFS",
        ));
    }
    let project_file = resolve_project_path(project, session_id)?;
    let session_record = active_session(session_id)?;
    let audio = audio
        .map(|path| session::ensure_within(&session_record.folder, &path))
        .transpose()?;
    let mut input = load_input(&project_file)?;
    let motion_blur_override = motion_blur_override_from_args(motion_blur);
    let effective_motion_blur = resolve_motion_blur(&input.scene, Some(motion_blur_override))
        .map_err(|error| ErrorInfo::new(ErrorCode::InvalidArgument, format!("motion blur: {error}")))?;
    let frame_rate = resolve_frame_rate(fps, input.fps)?;
    let quality = quality
        .unwrap_or_else(|| "final".to_string())
        .to_ascii_lowercase();
    let scale = quality_scale(&quality)?;
    let preset_quality = native_quality(&quality)?;
    let effective_video_quality = video_quality
        .or_else(|| preset_values.map(|(quality, _)| quality))
        .unwrap_or(preset_quality);
    let effective_audio_bitrate_kbps =
        audio_bitrate.or_else(|| preset_values.map(|(_, bitrate)| bitrate));
    let encoding_summary = EncodingSummary {
        video_quality: effective_video_quality,
        audio_bitrate_kbps: effective_audio_bitrate_kbps,
        preset: preset_name,
        audio_quality: None,
        audio_bitrate_effective_kbps: None,
        audio_bitrate_mapping: None,
    };
    let scene_width = input.scene.width();
    let scene_height = input.scene.height();
    let base_width = (scene_width * scale).round().max(1.0) as u32;
    let base_height = (scene_height * scale).round().max(1.0) as u32;
    let (width, height) = match (width, height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (
            width,
            (width as f32 / scene_width * scene_height).round().max(1.0) as u32,
        ),
        (None, Some(height)) => (
            (height as f32 / scene_height * scene_width).round().max(1.0) as u32,
            height,
        ),
        (None, None) => (base_width, base_height),
    };
    if width == 0 || height == 0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "output dimensions must be positive",
        ));
    }

    let output_path = output_path.unwrap_or_else(|| project_file.with_extension("mp4"));
    let output_path = session::ensure_within(&session_record.folder, &output_path)?;
    let extension = output_path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("mp4")
        .to_ascii_lowercase();
    let format = RenderOutputFormat::from_extension(&extension).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unsupported output extension `{extension}`; use .png, .jpg, .jpeg, .mp4, .mkv, .gif, .webm, .webp, .mov, .ogv, .ivf, or .hevc"
            ),
        )
    })?;
    let requested_video_codec = video_codec.trim().to_ascii_lowercase();
    let resolved_video_codec = match requested_video_codec.as_str() {
        "" | "auto" => format.default_video_codec(),
        "vp8" => {
            if format != RenderOutputFormat::Ivf {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--video-codec `{requested_video_codec}` is only supported for .ivf output; .{} uses {}",
                        format.format_name(),
                        format.default_video_codec()
                    ),
                ));
            }
            "vp8"
        }
        "h264" => match format {
            RenderOutputFormat::Mp4 | RenderOutputFormat::Mkv => "h264",
            _ => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--video-codec `{requested_video_codec}` is only supported for .mp4 and .mkv output; .{} uses {}",
                        format.format_name(),
                        format.default_video_codec()
                    ),
                ));
            }
        },
        "av1" => match format {
            RenderOutputFormat::Ivf
            | RenderOutputFormat::Webm
            | RenderOutputFormat::Mp4
            | RenderOutputFormat::Mkv => "av1",
            _ => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--video-codec `{requested_video_codec}` is only supported for .ivf, .webm, .mp4, and .mkv output; .{} uses {}",
                        format.format_name(),
                        format.default_video_codec()
                    ),
                ));
            }
        },
        "hevc" => match format {
            RenderOutputFormat::Mp4 | RenderOutputFormat::Mkv => "hevc",
            _ => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--video-codec `{requested_video_codec}` is only supported for .mp4 and .mkv output; .{} uses {}",
                        format.format_name(),
                        format.default_video_codec()
                    ),
                ));
            }
        },
        "vp9" => match format {
            RenderOutputFormat::Webm | RenderOutputFormat::Mkv => "vp9",
            _ => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--video-codec `{requested_video_codec}` is only supported for .webm and .mkv output; .{} uses {}",
                        format.format_name(),
                        format.default_video_codec()
                    ),
                ));
            }
        },
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "unknown --video-codec `{other}`; use auto, vp8, av1, hevc, h264, or vp9 (vp8 only for .ivf output; av1 for .ivf/.webm/.mp4/.mkv; hevc and h264 for .mp4/.mkv; vp9 for .webm/.mkv)"
                ),
            ));
        }
    };
    let requested_audio_codec = audio_codec.trim().to_ascii_lowercase();
    let resolved_audio_codec = match requested_audio_codec.as_str() {
        "" | "auto" => {
            if format == RenderOutputFormat::Mov {
                "pcm"
            } else {
                "aac"
            }
        }
        "aac" => "aac",
        "heaac" => "heaac",
        "pcm" => "pcm",
        "opus" => "opus",
        "flac" => "flac",
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("unknown --audio-codec `{other}`; use auto, aac, heaac, pcm, opus, or flac"),
            ));
        }
    };
    if !matches!(requested_audio_codec.as_str(), "" | "auto") {
        match format {
            RenderOutputFormat::Mp4 => {
                if matches!(resolved_audio_codec, "opus" | "flac") {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "--audio-codec `{requested_audio_codec}` is only supported for .mkv output; .mp4 uses aac or heaac"
                        ),
                    ));
                }
                if resolved_audio_codec == "pcm" {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-codec `pcm` is only supported for .mov output; .mp4 uses aac or heaac",
                    ));
                }
            }
            RenderOutputFormat::Mkv => {
                if resolved_audio_codec == "pcm" {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--audio-codec `pcm` is only supported for .mov output; .mkv uses aac, heaac, opus, or flac",
                    ));
                }
            }
            RenderOutputFormat::Mov => {
                if resolved_audio_codec != "pcm" {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "--audio-codec `{requested_audio_codec}` is not supported for .mov output; ProRes MOV muxes PCM16 audio only (omit --audio-codec or use pcm)"
                        ),
                    ));
                }
            }
            _ => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "--audio-codec `{requested_audio_codec}` is only supported for .mp4, .mkv, and .mov output; .{} uses its fixed audio codec",
                        format.format_name()
                    ),
                ));
            }
        }
    }
    if let Some(value) = audio_bitrate {
        if format == RenderOutputFormat::Mov {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--audio-bitrate is not supported for MOV PCM audio".to_string(),
            ));
        }
        if format == RenderOutputFormat::Mkv && resolved_audio_codec == "flac" {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--audio-bitrate is not supported for FLAC output; FLAC is lossless".to_string(),
            ));
        }
        let minimum = if matches!(format, RenderOutputFormat::Mp4 | RenderOutputFormat::Mkv)
            && resolved_audio_codec == "heaac"
        {
            8
        } else {
            16
        };
        if !(minimum..=192).contains(&value) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--audio-bitrate must be between {minimum} and 192 kbps, got {value}"),
            ));
        }
    }

    let (start, end) = if let Some(clip_id) = clip.as_deref() {
        let Some(timeline) = input.timeline.as_ref() else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                "--clip requires a project with a timeline",
            ));
        };
        let id = ninocut_anim::ClipId::new(clip_id).map_err(|error| {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid clip id: {error}"))
        })?;
        let Some((track, found)) = timeline.clip(&id) else {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!("timeline clip `{clip_id}` does not exist"),
            ));
        };
        let track_id = track.id.clone();
        let clip_start = found.start.frame_at(frame_rate).max(0) as u64;
        let clip_frames = frame_rate.frames_in(found.duration);
        let (relative_start, relative_end) = if let Some(frames) = frames.as_deref() {
            parse_frame_range(frames)?
        } else if let Some(frame) = frame {
            (frame, frame.saturating_add(1))
        } else {
            (0, clip_frames)
        };
        if relative_end <= relative_start {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "frame range must not be empty",
            ));
        }
        let start = clip_start.saturating_add(relative_start);
        let end = clip_start
            .saturating_add(relative_end)
            .min(clip_start.saturating_add(clip_frames));
        if end <= start {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "the requested frames lie outside the clip",
            ));
        }
        let mut filtered = timeline.clone();
        filtered.tracks.retain(|item| item.id == track_id);
        if let Some(item) = filtered.tracks.first_mut() {
            item.clips = vec![found.clone()];
        }
        input.timeline = Some(filtered);
        (start, end)
    } else if let Some(frames) = frames.as_deref() {
        parse_frame_range(frames)?
    } else {
        let start = frame.unwrap_or(0);
        (start, start.saturating_add(1))
    };
    if end <= start {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "frame range must not be empty",
        ));
    }
    match format {
        RenderOutputFormat::Png => {
            if end - start != 1 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "PNG output requires exactly one frame; use a video output (.mp4, .webm, or .gif) for a range",
                ));
            }
            if audio.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "audio muxing requires an .mp4, .webm, .mkv, or .mov output",
                ));
            }
            if normalize_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--normalize-audio is not supported for PNG output; PNG is a silent still image",
                ));
            }
            if mastering {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--mastering is not supported for PNG output; PNG is a silent still image",
                ));
            }
            if audio_effect_plugin.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-effect-plugin is not supported for PNG output; PNG is a silent still image",
                ));
            }
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate is not supported for PNG output; PNG is a silent still image",
                ));
            }
            if target_lufs.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--target-lufs is not supported for PNG output; PNG is a silent still image",
                ));
            }
        }
        RenderOutputFormat::Jpeg => {
            if end - start != 1 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "JPEG output requires exactly one frame; use a video output (.mp4, .webm, or .gif) for a range",
                ));
            }
            if audio.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
            if normalize_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--normalize-audio is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
            if mastering {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--mastering is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
            if audio_effect_plugin.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-effect-plugin is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
            if target_lufs.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--target-lufs is not supported for JPEG output; JPEG is a silent still image",
                ));
            }
        }
        RenderOutputFormat::Webp => {
            if end - start != 1 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "WebP output requires exactly one frame; use a video output (.mp4, .webm, or .gif) for a range",
                ));
            }
            if audio.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio is not supported for WebP output; WebP is a still image",
                ));
            }
            if normalize_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--normalize-audio is not supported for WebP output",
                ));
            }
            if mastering {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--mastering is not supported for WebP output",
                ));
            }
            if audio_effect_plugin.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-effect-plugin is not supported for WebP output",
                ));
            }
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--audio-bitrate is not supported for WebP output",
                ));
            }
            if target_lufs.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--target-lufs is not supported for WebP output",
                ));
            }
        }
        RenderOutputFormat::Gif
        | RenderOutputFormat::Ogv
        | RenderOutputFormat::Ivf
        | RenderOutputFormat::Hevc => {
            let (label, silent) = match format {
                RenderOutputFormat::Gif => ("GIF", "GIF is silent"),
                RenderOutputFormat::Ogv => ("OGV", "Ogg Theora is silent"),
                RenderOutputFormat::Ivf => ("IVF", "IVF is silent"),
                RenderOutputFormat::Hevc => ("HEVC", "HEVC is silent"),
                _ => unreachable!("silent format match"),
            };
            if audio.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio is not supported for {label} output; {silent}"),
                ));
            }
            if normalize_audio {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--normalize-audio is not supported for {label} output; {silent}"),
                ));
            }
            if mastering {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--mastering is not supported for {label} output; {silent}"),
                ));
            }
            if audio_effect_plugin.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-effect-plugin is not supported for {label} output; {silent}"),
                ));
            }
            if audio_bitrate.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--audio-bitrate is not supported for {label} output; {silent}"),
                ));
            }
            if target_lufs.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("--target-lufs is not supported for {label} output; {silent}"),
                ));
            }
        }
        RenderOutputFormat::Mp4
        | RenderOutputFormat::Webm
        | RenderOutputFormat::Mkv
        | RenderOutputFormat::Mov => {
            if let Some(plugin) = audio_effect_plugin {
                if audio.is_none() && !timeline_has_audio(input.timeline.as_ref()) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "--audio-effect-plugin `{plugin}` requires audio to be present (an --audio WAV or audible timeline audio clips)"
                        ),
                    ));
                }
            }
            if mastering && audio.is_none() && !timeline_has_audio(input.timeline.as_ref()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--mastering requires audio to be present (an --audio WAV or audible timeline audio clips)",
                ));
            }
        }
    }

    if let Some(jobs) = split {
        if !(2..=MAX_SPLIT_JOBS).contains(&jobs) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--split must be between 2 and {MAX_SPLIT_JOBS}"),
            ));
        }
        if clip.is_some() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--split does not support --clip; workers render the whole project",
            ));
        }
        if width == 0 || height == 0 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "output dimensions must be positive",
            ));
        }
        if end - start < u64::from(jobs) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--split {jobs} needs at least {jobs} frames in the range"),
            ));
        }
    }

    Ok(RenderPlan {
        session_record,
        project_file,
        input,
        frame_rate,
        output_path,
        format,
        video_codec: resolved_video_codec,
        audio_codec: resolved_audio_codec,
        quality,
        width,
        height,
        start,
        end,
        clip,
        preset_quality,
        effective_video_quality,
        effective_audio_bitrate_kbps,
        video_quality_override: video_quality,
        encoding_summary,
        audio,
        backend: backend.to_string(),
        split,
        strict_warnings,
        normalize_audio,
        mastering,
        target_lufs: target_lufs_value,
        effect_plugin: effect_plugin.map(str::to_string),
        effect_params,
        effect_preset,
        effect_inputs,
        audio_effect_plugin: audio_effect_plugin.map(str::to_string),
        audio_effect_params,
        audio_effect_preset,
        effect_fuel_limit,
        motion_blur: motion_blur_override,
        effective_motion_blur,
    })
}

fn render_codec_error(context: &str, error: ninocut_codec::CodecError) -> ErrorInfo {
    match error {
        ninocut_codec::CodecError::Unsupported(message) => {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("{context}: {message}"))
        }
        ninocut_codec::CodecError::Encode(message) => {
            ErrorInfo::new(ErrorCode::Internal, format!("{context}: {message}"))
        }
        other => ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{context}: {other}"),
        ),
    }
}

fn render_frame_to_codec(
    frame: &ninocut_render::Frame,
    index: usize,
    context: &str,
) -> Result<ninocut_codec::Frame, ErrorInfo> {
    ninocut_codec::Frame::new(frame.width(), frame.height(), frame.pixels().to_vec()).map_err(
        |error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{context} frame {index} cannot be encoded: {error}"),
            )
        },
    )
}

fn render_frames_to_codec(
    frames: &[ninocut_render::Frame],
    context: &str,
) -> Result<Vec<ninocut_codec::Frame>, ErrorInfo> {
    frames
        .iter()
        .enumerate()
        .map(|(index, frame)| render_frame_to_codec(frame, index, context))
        .collect()
}

fn encode_render_gif_frames(
    frames: &[ninocut_render::Frame],
    frame_rate: FrameRate,
) -> Result<Vec<u8>, ErrorInfo> {
    let codec_frames = render_frames_to_codec(frames, "native GIF export")?;
    ninocut_codec::encode_gif(
        &codec_frames,
        frame_rate.numerator,
        frame_rate.denominator,
        true,
    )
    .map_err(|error| render_codec_error("native GIF export", error))
}

fn encode_render_webm(
    frames: &[ninocut_render::Frame],
    frame_rate: FrameRate,
    video_codec: &str,
    video_quality: u8,
    mux_audio: Option<&Path>,
    effective_audio_bitrate_kbps: Option<u16>,
    encoding_summary: &mut EncodingSummary,
) -> Result<Vec<u8>, ErrorInfo> {
    let codec_frames = render_frames_to_codec(frames, "native WebM export")?;
    match mux_audio {
        Some(mux_path) => {
            let raw = std::fs::read(mux_path)
                .map_err(|error| ErrorInfo::io("read WebM audio soundtrack", error))?;
            let audio_buffer = ninocut_codec::decode_wav_pcm16(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "WebM audio soundtrack {} must be a PCM16 WAV file: {error}",
                        mux_path.display()
                    ),
                )
            })?;
            let channels = audio_buffer.channels();
            let audio_quality = match effective_audio_bitrate_kbps {
                Some(kbps) => map_audio_bitrate_to_opus_quality(kbps, channels),
                None => 80,
            };
            let effective_kbps = opus_effective_bitrate_kbps(audio_quality, channels);
            encoding_summary.audio_quality = Some(audio_quality);
            encoding_summary.audio_bitrate_effective_kbps = Some(effective_kbps);
            encoding_summary.audio_bitrate_mapping = Some(opus_mapping_note(
                audio_quality,
                effective_kbps,
                channels,
                effective_audio_bitrate_kbps,
            ));
            if video_codec == "av1" {
                ninocut_codec::encode_av1_opus_webm(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    video_quality,
                    &audio_buffer,
                    audio_quality,
                )
            } else {
                ninocut_codec::encode_vp9_opus_webm(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    video_quality,
                    &audio_buffer,
                    audio_quality,
                )
            }
            .map_err(|error| render_codec_error("native WebM export", error))
        }
        None => {
            if video_codec == "av1" {
                ninocut_codec::encode_av1_webm(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    video_quality,
                )
            } else {
                ninocut_codec::encode_vp9_webm(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    video_quality,
                )
            }
            .map_err(|error| render_codec_error("native WebM export", error))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_render_mkv(
    frames: &[ninocut_render::Frame],
    frame_rate: FrameRate,
    video_codec: &str,
    audio_codec: &str,
    video_quality: u8,
    effective_audio_bitrate_kbps: Option<u16>,
    mux_audio: Option<&Path>,
    encoding_summary: &mut EncodingSummary,
) -> Result<Vec<u8>, ErrorInfo> {
    let codec_frames = render_frames_to_codec(frames, "native MKV export")?;
    let video_codec = match video_codec.to_ascii_lowercase().as_str() {
        "h264" => ninocut_codec::MkvVideoCodec::H264,
        "hevc" => ninocut_codec::MkvVideoCodec::Hevc,
        "av1" => ninocut_codec::MkvVideoCodec::Av1,
        "vp9" => ninocut_codec::MkvVideoCodec::Vp9,
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("unsupported native MKV video codec '{other}'"),
            ));
        }
    };
    let audio_buffer = match mux_audio {
        Some(mux_path) => {
            let raw = std::fs::read(mux_path)
                .map_err(|error| ErrorInfo::io("read MKV audio soundtrack", error))?;
            Some(ninocut_codec::decode_wav_pcm16(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "MKV audio soundtrack {} must be a PCM16 WAV file: {error}",
                        mux_path.display()
                    ),
                )
            })?)
        }
        None => None,
    };
    let audio_config = match audio_buffer.as_ref() {
        Some(buffer) => {
            let codec = match audio_codec.to_ascii_lowercase().as_str() {
                "aac" => ninocut_codec::MkvAudioCodec::AacLc,
                "heaac" => ninocut_codec::MkvAudioCodec::HeAacV1,
                "opus" => ninocut_codec::MkvAudioCodec::Opus,
                "flac" => ninocut_codec::MkvAudioCodec::Flac,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("unsupported native MKV audio codec '{other}'"),
                    ));
                }
            };
            let channels = buffer.channels();
            let (audio_quality, audio_bitrate_kbps) = match codec {
                ninocut_codec::MkvAudioCodec::Opus => {
                    let audio_quality = match effective_audio_bitrate_kbps {
                        Some(kbps) => map_audio_bitrate_to_opus_quality(kbps, channels),
                        None => 80,
                    };
                    let effective_kbps = opus_effective_bitrate_kbps(audio_quality, channels);
                    encoding_summary.audio_quality = Some(audio_quality);
                    encoding_summary.audio_bitrate_effective_kbps = Some(effective_kbps);
                    encoding_summary.audio_bitrate_mapping = Some(opus_mapping_note(
                        audio_quality,
                        effective_kbps,
                        channels,
                        effective_audio_bitrate_kbps,
                    ));
                    (audio_quality, None)
                }
                ninocut_codec::MkvAudioCodec::AacLc => (
                    video_quality,
                    effective_audio_bitrate_kbps.map(u32::from),
                ),
                ninocut_codec::MkvAudioCodec::HeAacV1 => (
                    80,
                    Some(
                        effective_audio_bitrate_kbps
                            .map(u32::from)
                            .unwrap_or(96),
                    ),
                ),
                ninocut_codec::MkvAudioCodec::Flac => (80, None),
            };
            Some(ninocut_codec::MkvAudioConfig {
                audio: buffer,
                codec,
                quality: audio_quality,
                bitrate_kbps: audio_bitrate_kbps,
            })
        }
        None => None,
    };
    ninocut_codec::encode_mkv(
        &codec_frames,
        frame_rate.numerator,
        frame_rate.denominator,
        video_codec,
        video_quality,
        audio_config,
    )
    .map_err(|error| render_codec_error("native MKV export", error))
}

fn encode_render_mov(
    frames: &[ninocut_render::Frame],
    frame_rate: FrameRate,
    mux_audio: Option<&Path>,
) -> Result<Vec<u8>, ErrorInfo> {
    let codec_frames = render_frames_to_codec(frames, "native MOV export")?;
    let audio_buffer = match mux_audio {
        Some(mux_path) => {
            let raw = std::fs::read(mux_path)
                .map_err(|error| ErrorInfo::io("read MOV audio soundtrack", error))?;
            Some(ninocut_codec::decode_wav_pcm16(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "MOV audio soundtrack {} must be a PCM16 WAV file: {error}",
                        mux_path.display()
                    ),
                )
            })?)
        }
        None => None,
    };
    ninocut_codec::encode_prores_mov_with_audio(
        &codec_frames,
        frame_rate.numerator,
        frame_rate.denominator,
        ninocut_codec::ProResProfile::Hq,
        audio_buffer.as_ref(),
    )
    .map_err(|error| render_codec_error("native MOV export", error))
}

fn map_audio_bitrate_to_opus_quality(kbps: u16, channels: u16) -> u8 {
    let bitrate = u32::from(kbps) * 1000;
    let (base, span) = if channels <= 1 {
        (24_000u32, 72_000u32)
    } else {
        (32_000u32, 128_000u32)
    };
    let scaled = f64::from(bitrate.saturating_sub(base)) * 100.0 / f64::from(span);
    scaled.round().clamp(0.0, 100.0) as u8
}

fn opus_effective_bitrate_kbps(quality: u8, channels: u16) -> u16 {
    let quality = u32::from(quality.min(100));
    let bitrate = if channels <= 1 {
        24_000 + (72_000 * quality) / 100
    } else {
        32_000 + (128_000 * quality) / 100
    };
    ((bitrate + 500) / 1000) as u16
}

fn opus_mapping_note(
    quality: u8,
    effective_kbps: u16,
    channels: u16,
    requested_kbps: Option<u16>,
) -> String {
    match requested_kbps {
        Some(kbps) => format!(
            "requested {kbps} kbps mapped to Opus quality {quality} (~{effective_kbps} kbps for {channels} channel(s); Opus maps mono 24..96 kbps and stereo 32..160 kbps)"
        ),
        None => format!(
            "default Opus quality {quality} (~{effective_kbps} kbps for {channels} channel(s); Opus maps mono 24..96 kbps and stereo 32..160 kbps)"
        ),
    }
}

fn validate_explicit_audio_for_dry_run(
    path: &Path,
    format: RenderOutputFormat,
    audio_codec: &str,
) -> Result<(u16, u32, usize), ErrorInfo> {
    let bytes = std::fs::read(path)
        .map_err(|error| ErrorInfo::io("read external audio soundtrack", error))?;
    let audio = ninocut_codec::decode_wav_pcm16(&bytes).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "audio soundtrack {} must be a PCM16 WAV file: {error}",
                path.display()
            ),
        )
    })?;
    let channels = audio.channels();
    if channels == 0 || channels > 2 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("audio analysis supports mono or stereo audio, got {channels} channels"),
        ));
    }
    if format == RenderOutputFormat::Webm && audio.sample_rate() != 48_000 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "WebM Opus encoding requires a 48000 Hz audio sample rate, got {} Hz",
                audio.sample_rate()
            ),
        ));
    }
    if format == RenderOutputFormat::Mov
        && !(8_000..=192_000).contains(&audio.sample_rate())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "MOV PCM audio requires a sample rate between 8000 and 192000 Hz, got {} Hz",
                audio.sample_rate()
            ),
        ));
    }
    if format == RenderOutputFormat::Mkv && audio_codec == "opus" && audio.sample_rate() != 48_000
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "MKV Opus encoding requires a 48000 Hz audio sample rate, got {} Hz",
                audio.sample_rate()
            ),
        ));
    }
    if format == RenderOutputFormat::Mkv
        && audio_codec == "flac"
        && !(8_000..=96_000).contains(&audio.sample_rate())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "MKV FLAC encoding requires an 8000..96000 Hz audio sample rate, got {} Hz",
                audio.sample_rate()
            ),
        ));
    }
    let frames = audio.samples().len() / usize::from(channels);
    Ok((channels, audio.sample_rate(), frames))
}

fn timeline_has_audio(timeline: Option<&ninocut_anim::Timeline>) -> bool {
    timeline.is_some_and(|timeline| {
        timeline.tracks.iter().any(|track| {
            track.kind == ninocut_anim::TrackKind::Audio
                && !track.muted
                && track
                    .clips
                    .iter()
                    .any(|clip| clip.kind == ninocut_anim::ClipKind::Audio)
        })
    })
}

fn render_dry_run(plan: &RenderPlan, output: Output) -> Result<(), ErrorInfo> {
    let renderer = select_renderer(&plan.backend)?;
    let (_, status) = load_fonts_result()?;
    let node_plugin_host = load_cli_plugin_host(
        &plan.input.scene,
        plan.frame_rate,
        plan.end - plan.start,
        plan.effect_fuel_limit,
    )?;
    let node_fuel = match node_plugin_host.as_ref() {
        Some(host) => host.node_fuel_estimates(&plan.input.scene, plan.width, plan.height)?,
        None => Vec::new(),
    };
    let post_effect = match plan.effect_plugin.as_deref() {
        Some(plugin) => Some(PostEffect::load(
            plugin,
            &plan.effect_params,
            &plan.effect_preset,
            &plan.effect_inputs,
            plan.effect_fuel_limit,
        )?),
        None => None,
    };
    let audio_effect = match plan.audio_effect_plugin.as_deref() {
        Some(plugin) => Some(AudioEffect::load(
            plugin,
            &plan.audio_effect_params,
            &plan.audio_effect_preset,
            plan.effect_fuel_limit,
        )?),
        None => None,
    };
    let effective_audio_codec = match plan.format {
        RenderOutputFormat::Webm => "opus",
        RenderOutputFormat::Mov => "pcm",
        _ => plan.audio_codec,
    };
    let explicit_audio_info = match plan.audio.as_ref() {
        Some(path) => Some(validate_explicit_audio_for_dry_run(
            path,
            plan.format,
            effective_audio_codec,
        )?),
        None => None,
    };
    if plan.audio_effect_plugin.is_some() {
        if let Some((channels, sample_rate, frames)) = explicit_audio_info {
            if !(8_000..=192_000).contains(&sample_rate) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio effect input requires a sample rate in 8000..=192000 Hz, got {sample_rate} Hz"
                    ),
                ));
            }
            let max_audio_samples = audio_effect
                .as_ref()
                .map(|effect| effect.limits().max_audio_samples)
                .unwrap_or_else(|| ninocut_plugins::EffectLimits::default().max_audio_samples);
            let samples = frames.saturating_mul(usize::from(channels));
            if samples == 0 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "audio effect input must contain at least one frame",
                ));
            }
            if samples > max_audio_samples {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "audio input has {samples} samples, above the {max_audio_samples} sample limit"
                    ),
                ));
            }
        }
    }
    let timeline_audio = timeline_has_audio(plan.input.timeline.as_ref());
    let supports_audio = plan.format.supports_audio();
    let audio_source = if !supports_audio {
        "none"
    } else if plan.audio.is_some() {
        "file"
    } else if timeline_audio {
        "timeline"
    } else {
        "none"
    };
    let audio_codec = if audio_source == "none" {
        None
    } else {
        match plan.format {
            RenderOutputFormat::Mp4 | RenderOutputFormat::Mkv => {
                Some(plan.audio_codec.to_string())
            }
            RenderOutputFormat::Webm => Some("opus".to_string()),
            RenderOutputFormat::Mov => Some("pcm".to_string()),
            _ => None,
        }
    };
    let mut encoding = plan.encoding_summary.clone();
    if plan.format == RenderOutputFormat::Webm
        || (plan.format == RenderOutputFormat::Mkv && plan.audio_codec == "opus")
    {
        if let Some((channels, _sample_rate, _frames)) = explicit_audio_info {
            let audio_quality = match plan.effective_audio_bitrate_kbps {
                Some(kbps) => map_audio_bitrate_to_opus_quality(kbps, channels),
                None => 80,
            };
            let effective = opus_effective_bitrate_kbps(audio_quality, channels);
            encoding.audio_quality = Some(audio_quality);
            encoding.audio_bitrate_effective_kbps = Some(effective);
            encoding.audio_bitrate_mapping = Some(opus_mapping_note(
                audio_quality,
                effective,
                channels,
                plan.effective_audio_bitrate_kbps,
            ));
        }
    }
    let audio_plan = RenderAudioPlan {
        source: audio_source.to_string(),
        explicit_audio: plan.audio.as_ref().map(|path| path.display().to_string()),
        timeline_audio,
        codec: audio_codec.clone(),
        normalize_audio: plan.normalize_audio,
        mastering: plan.mastering,
        plugin: plan.audio_effect_plugin.clone(),
        plugin_preset: (!plan.audio_effect_preset.is_empty())
            .then(|| plan.audio_effect_preset.clone()),
        target_lufs: (plan.normalize_audio || plan.mastering).then_some(plan.target_lufs),
        bitrate_kbps: if audio_source == "none" {
            None
        } else {
            plan.effective_audio_bitrate_kbps
        },
    };
    let fonts = RenderFontsSummary {
        source: status.source,
        faces: status.faces,
        families: status.families,
        ninocut_fonts: status.ninocut_fonts,
        user_fonts: status.user_fonts,
        user_fonts_count: status.user_fonts_count,
        user_font_faces: status.user_font_faces,
    };
    let frame = if plan.end == plan.start.saturating_add(1) {
        Some(plan.start)
    } else {
        None
    };
    let split_chunks = plan
        .split
        .map(|jobs| plan_split_chunks(plan.start, plan.end, jobs));
    let audio_fuel_samples = explicit_audio_info
        .map(|(channels, _sample_rate, frames)| frames.saturating_mul(usize::from(channels)));
    let audio_fuel_basis = if audio_fuel_samples.is_some() {
        "explicit_wav_samples"
    } else if timeline_audio {
        "timeline_audio_not_mixed"
    } else {
        "no_audio_source"
    };
    let plugin_fuel = PluginFuelSummary {
        post_effect: post_effect
            .as_ref()
            .map(|effect| effect.fuel_summary(plan.width, plan.height)),
        audio_effect: audio_effect.as_ref().map(|effect| {
            effect.fuel_summary(audio_fuel_samples, audio_fuel_basis)
        }),
        node_effects: node_fuel,
        note: plugin_host::PLUGIN_FUEL_NOTE,
    };
    let summary = RenderDryRunSummary {
        dry_run: true,
        output: plan.output_path.display().to_string(),
        clip: plan.clip.clone(),
        format: plan.format.format_name().to_string(),
        video_codec: plan.video_codec.to_string(),
        audio_codec,
        width: plan.width,
        height: plan.height,
        fps: format!(
            "{}/{}",
            plan.frame_rate.numerator, plan.frame_rate.denominator
        ),
        frames: plan.end - plan.start,
        frame,
        range: RenderRangeSummary {
            start: plan.start,
            end: plan.end,
        },
        quality: plan.quality.clone(),
        mastering: plan.mastering,
        encoding,
        audio_plan,
        fonts,
        backend: format!("{:?}", renderer.backend()).to_ascii_lowercase(),
        motion_blur: MotionBlurSummary::from_settings(&plan.effective_motion_blur),
        warnings: Vec::new(),
        split_jobs: plan.split,
        split_chunks,
        effect_plugin: plan.effect_plugin.clone(),
        effect_preset: (!plan.effect_preset.is_empty()).then(|| plan.effect_preset.clone()),
        effect_inputs: (!plan.effect_inputs.is_empty()).then(|| plan.effect_inputs.clone()),
        audio_effect_plugin: plan.audio_effect_plugin.clone(),
        audio_effect_preset: (!plan.audio_effect_preset.is_empty())
            .then(|| plan.audio_effect_preset.clone()),
        plugin_fuel,
    };
    if output.is_json() {
        output.success("render.start", &summary)
    } else {
        println!(
            "render plan (dry-run): {} frame(s) range {}:{} -> {} [{} {}/{}]",
            summary.frames,
            summary.range.start,
            summary.range.end,
            summary.output,
            summary.format,
            summary.video_codec,
            summary.audio_codec.as_deref().unwrap_or("silent")
        );
        println!(
            "size: {}x{} @ {}, quality={}, backend={}",
            summary.width, summary.height, summary.fps, summary.quality, summary.backend
        );
        println!(
            "audio: source={} timeline_audio={} explicit={} normalize={} target_lufs={:?} bitrate_kbps={:?} plugin={}",
            summary.audio_plan.source,
            summary.audio_plan.timeline_audio,
            summary.audio_plan.explicit_audio.as_deref().unwrap_or("none"),
            summary.audio_plan.normalize_audio,
            summary.audio_plan.target_lufs,
            summary.audio_plan.bitrate_kbps,
            summary.audio_plan.plugin.as_deref().unwrap_or("none")
        );
        println!(
            "fonts: {} ({} face(s), {} family(ies))",
            summary.fonts.source, summary.fonts.faces, summary.fonts.families
        );
        if let Some(jobs) = summary.split_jobs {
            let chunks = summary.split_chunks.as_ref().map_or(0, Vec::len);
            println!("split: {jobs} job(s), {chunks} chunk(s)");
        }
        if let Some(post) = &summary.plugin_fuel.post_effect {
            println!(
                "plugin fuel[post-effect {}]: source {}x{} -> estimated per-call {} (base {}, per_pixel {}, max_fuel {}, source {})",
                post.plugin,
                post.source_width,
                post.source_height,
                post.estimated_per_call_fuel,
                post.base_fuel,
                post.fuel_per_pixel,
                post.max_fuel,
                post.fuel_limit_source
            );
        }
        if let Some(audio) = &summary.plugin_fuel.audio_effect {
            match audio.estimated_per_call_fuel {
                Some(estimate) => println!(
                    "plugin fuel[audio-effect {}]: {} interleaved sample(s) -> estimated per-call {} (base {}, per_sample {}, max_fuel {}, source {})",
                    audio.plugin,
                    audio.interleaved_samples.unwrap_or(0),
                    estimate,
                    audio.base_fuel,
                    audio.fuel_per_audio_sample,
                    audio.max_fuel,
                    audio.fuel_limit_source
                ),
                None => println!(
                    "plugin fuel[audio-effect {}]: unknown at dry-run ({})",
                    audio.plugin, audio.basis
                ),
            }
        }
        for node in &summary.plugin_fuel.node_effects {
            match (node.region_width, node.region_height, node.estimated_per_call_fuel) {
                (Some(width), Some(height), Some(estimate)) => println!(
                    "plugin fuel[node {} #{} {}]: static {}x{} region -> estimated per-call {} ({}; base {}, per_pixel {}, max_fuel {}, source {})",
                    node.node,
                    node.effect_index,
                    node.plugin,
                    width,
                    height,
                    estimate,
                    node.basis,
                    node.base_fuel,
                    node.fuel_per_pixel,
                    node.max_fuel,
                    node.fuel_limit_source
                ),
                _ => println!(
                    "plugin fuel[node {} #{} {}]: unknown at dry-run ({})",
                    node.node, node.effect_index, node.plugin, node.basis
                ),
            }
        }
        for warning in &summary.warnings {
            let node = warning
                .node
                .as_ref()
                .map_or_else(|| "scene".to_string(), ToString::to_string);
            println!("warning [{}] {}: {}", warning.code, node, warning.message);
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn render_start(
    project: Option<PathBuf>,
    output_path: Option<PathBuf>,
    audio: Option<PathBuf>,
    quality: Option<String>,
    clip: Option<String>,
    effect_plugin: Option<String>,
    effect_params: String,
    effect_preset: String,
    effect_inputs: Vec<String>,
    frame: Option<u64>,
    frames: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<&str>,
    backend: &str,
    motion_blur: MotionBlurArgs,
    split: Option<u32>,
    strict_warnings: bool,
    video_quality: Option<u8>,
    video_codec: &str,
    audio_codec: &str,
    audio_bitrate: Option<u16>,
    encoding_preset: Option<String>,
    normalize_audio: bool,
    mastering: bool,
    audio_effect_plugin: Option<String>,
    audio_effect_params: String,
    audio_effect_preset: String,
    effect_fuel_limit: Option<u64>,
    target_lufs: Option<f32>,
    dry_run: bool,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let plan = resolve_render_plan(
        project,
        output_path,
        audio,
        quality,
        clip,
        frame,
        frames,
        width,
        height,
        fps,
        backend,
        &motion_blur,
        split,
        strict_warnings,
        video_quality,
        video_codec,
        audio_codec,
        audio_bitrate,
        encoding_preset,
        normalize_audio,
        mastering,
        target_lufs,
        effect_plugin.as_deref(),
        effect_params,
        effect_preset,
        effect_inputs,
        audio_effect_plugin.as_deref(),
        audio_effect_params,
        audio_effect_preset,
        effect_fuel_limit,
        session_id,
    )?;
    if dry_run {
        return render_dry_run(&plan, output);
    }
    let RenderPlan {
        session_record,
        project_file,
        input,
        frame_rate,
        output_path,
        format,
        video_codec,
        audio_codec,
        width,
        height,
        start,
        end,
        clip,
        preset_quality,
        effective_video_quality,
        effective_audio_bitrate_kbps,
        video_quality_override,
        mut encoding_summary,
        audio,
        backend,
        split,
        strict_warnings,
        normalize_audio,
        mastering,
        target_lufs,
        effect_plugin,
        effect_params,
        effect_preset,
        effect_inputs,
        audio_effect_plugin,
        audio_effect_params,
        audio_effect_preset,
        effect_fuel_limit,
        motion_blur: motion_blur_override,
        effective_motion_blur,
        ..
    } = plan;
    let renderer = select_renderer(&backend)?;
    let mut limiter = resource_runtime::SampledLimiter::for_record(Some(&session_record))?
        .map(|limiter| limiter.with_quiet_session_scan(output.is_json()));
    if let Some(limiter) = limiter.as_mut() {
        limiter.start(&renderer)?;
    }
    let options = RenderOptions {
        width: Some(width),
        height: Some(height),
        backend: renderer.backend(),
        motion_blur: Some(motion_blur_override),
    };
    let mut warnings = Vec::new();
    let frame_count = end - start;
    let mut media = MediaContext::from_input(&input);
    let mut post_effect = effect_plugin
        .as_deref()
        .map(|plugin| {
            PostEffect::load(
                plugin,
                &effect_params,
                &effect_preset,
                &effect_inputs,
                effect_fuel_limit,
            )
        })
        .transpose()?;
    let plugin_host =
        load_cli_plugin_host(&input.scene, frame_rate, frame_count, effect_fuel_limit)?;
    let plugins = plugin_host_ref(plugin_host.as_ref());
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ErrorInfo::io("create output directory", error))?;
        }
    }
    let mut split_report: Option<SplitReport> = None;
    let mut audio_summary: Option<RenderAudioSummary> = None;
    let mut output_dimensions = (width, height);

    match format {
        RenderOutputFormat::Png => {
            let rendered = render_timeline_frame(
                &renderer,
                &input,
                &mut media,
                start,
                frame_rate,
                options,
                &mut warnings,
                plugins,
            )?;
            if strict_warnings {
                strict_warnings_error(&warnings)?;
            }
            let frame = match post_effect.as_mut() {
                Some(effect) => {
                    effect.apply(&rendered.frame, start, frame_rate, frame_count, None, None)?
                }
                None => rendered.frame,
            };
            output_dimensions = (frame.width(), frame.height());
            frame.save_png(&output_path).map_err(render_error)?;
        }
        RenderOutputFormat::Jpeg => {
            let rendered = render_timeline_frame(
                &renderer,
                &input,
                &mut media,
                start,
                frame_rate,
                options,
                &mut warnings,
                plugins,
            )?;
            if strict_warnings {
                strict_warnings_error(&warnings)?;
            }
            let frame = match post_effect.as_mut() {
                Some(effect) => {
                    effect.apply(&rendered.frame, start, frame_rate, frame_count, None, None)?
                }
                None => rendered.frame,
            };
            output_dimensions = (frame.width(), frame.height());
            let codec_frame = render_frame_to_codec(&frame, 0, "native JPEG export")?;
            let bytes = ninocut_codec::encode_jpeg(&codec_frame, effective_video_quality)
                .map_err(|error| render_codec_error("native JPEG export", error))?;
            write_output_atomically(&output_path, &bytes, "jpeg")?;
        }
        RenderOutputFormat::Webp => {
            let rendered = render_timeline_frame(
                &renderer,
                &input,
                &mut media,
                start,
                frame_rate,
                options,
                &mut warnings,
                plugins,
            )?;
            if strict_warnings {
                strict_warnings_error(&warnings)?;
            }
            let frame = match post_effect.as_mut() {
                Some(effect) => {
                    effect.apply(&rendered.frame, start, frame_rate, frame_count, None, None)?
                }
                None => rendered.frame,
            };
            output_dimensions = (frame.width(), frame.height());
            let codec_frame = render_frame_to_codec(&frame, 0, "native WebP export")?;
            let bytes = ninocut_codec::encode_webp(&codec_frame)
                .map_err(|error| render_codec_error("native WebP export", error))?;
            write_output_atomically(&output_path, &bytes, "webp")?;
        }
        RenderOutputFormat::Gif => {
            let frames = if let Some(jobs) = split {
                let (report, frames) = render_split_frames(
                    SplitRenderRequest {
                        jobs,
                        session_id: session_required(session_id)?,
                        project: &project_file,
                        start,
                        end,
                        backend: &backend,
                        motion_blur: motion_blur_override,
                        work_root: &session_record.folder,
                        width,
                        height,
                        strict_warnings,
                        effect_fuel_limit,
                    },
                    frame_rate,
                    &mut warnings,
                )?;
                split_report = Some(report);
                frames
            } else {
                let mut frames = Vec::new();
                for frame_index in start..end {
                    let frame_started = std::time::Instant::now();
                    let rendered = render_timeline_frame(
                        &renderer,
                        &input,
                        &mut media,
                        frame_index,
                        frame_rate,
                        options,
                        &mut warnings,
                        plugins,
                    )?;
                    frames.push(rendered.frame);
                    if let Some(limiter) = limiter.as_mut() {
                        limiter.throttle_after_frame(&renderer, frame_started.elapsed())?;
                    }
                }
                if strict_warnings {
                    strict_warnings_error(&warnings)?;
                }
                frames
            };
            let frames = apply_post_effect_frames(
                post_effect.as_mut(),
                frames,
                start,
                frame_rate,
                frame_count,
            )?;
            if let Some(frame) = frames.first() {
                output_dimensions = (frame.width(), frame.height());
            }
            let bytes = encode_render_gif_frames(&frames, frame_rate)?;
            write_output_atomically(&output_path, &bytes, "gif")?;
        }
        RenderOutputFormat::Webm | RenderOutputFormat::Mkv | RenderOutputFormat::Mov => {
            let mut prepared_audio = prepare_render_audio(
                &input,
                &mut media,
                audio.as_deref(),
                start,
                end,
                frame_rate,
                normalize_audio,
                mastering,
                target_lufs,
                audio_effect_plugin.as_deref(),
                &audio_effect_params,
                &audio_effect_preset,
                effect_fuel_limit,
                &mut warnings,
            )?;
            let mux_audio = prepared_audio.mux_path.clone();
            let frames = if let Some(jobs) = split {
                let (report, frames) = render_split_frames(
                    SplitRenderRequest {
                        jobs,
                        session_id: session_required(session_id)?,
                        project: &project_file,
                        start,
                        end,
                        backend: &backend,
                        motion_blur: motion_blur_override,
                        work_root: &session_record.folder,
                        width,
                        height,
                        strict_warnings,
                        effect_fuel_limit,
                    },
                    frame_rate,
                    &mut warnings,
                )?;
                split_report = Some(report);
                frames
            } else {
                let mut frames = Vec::new();
                for frame_index in start..end {
                    let frame_started = std::time::Instant::now();
                    let rendered = render_timeline_frame(
                        &renderer,
                        &input,
                        &mut media,
                        frame_index,
                        frame_rate,
                        options,
                        &mut warnings,
                        plugins,
                    )?;
                    frames.push(rendered.frame);
                    if let Some(limiter) = limiter.as_mut() {
                        limiter.throttle_after_frame(&renderer, frame_started.elapsed())?;
                    }
                }
                if strict_warnings {
                    strict_warnings_error(&warnings)?;
                }
                frames
            };
            let frames = apply_post_effect_frames(
                post_effect.as_mut(),
                frames,
                start,
                frame_rate,
                frame_count,
            )?;
            if let Some(frame) = frames.first() {
                output_dimensions = (frame.width(), frame.height());
            }
            let bytes = if format == RenderOutputFormat::Mkv {
                encode_render_mkv(
                    &frames,
                    frame_rate,
                    video_codec,
                    audio_codec,
                    effective_video_quality,
                    effective_audio_bitrate_kbps,
                    mux_audio.as_deref(),
                    &mut encoding_summary,
                )?
            } else if format == RenderOutputFormat::Mov {
                encode_render_mov(&frames, frame_rate, mux_audio.as_deref())?
            } else {
                encode_render_webm(
                    &frames,
                    frame_rate,
                    video_codec,
                    effective_video_quality,
                    mux_audio.as_deref(),
                    effective_audio_bitrate_kbps,
                    &mut encoding_summary,
                )?
            };
            write_output_atomically(
                &output_path,
                &bytes,
                if format == RenderOutputFormat::Mkv {
                    "mkv"
                } else if format == RenderOutputFormat::Mov {
                    "mov"
                } else {
                    "webm"
                },
            )?;
            audio_summary = prepared_audio.summary.take();
        }
        RenderOutputFormat::Ogv
        | RenderOutputFormat::Ivf
        | RenderOutputFormat::Hevc => {
            let frames = if let Some(jobs) = split {
                let (report, frames) = render_split_frames(
                    SplitRenderRequest {
                        jobs,
                        session_id: session_required(session_id)?,
                        project: &project_file,
                        start,
                        end,
                        backend: &backend,
                        motion_blur: motion_blur_override,
                        work_root: &session_record.folder,
                        width,
                        height,
                        strict_warnings,
                        effect_fuel_limit,
                    },
                    frame_rate,
                    &mut warnings,
                )?;
                split_report = Some(report);
                frames
            } else {
                let mut frames = Vec::new();
                for frame_index in start..end {
                    let frame_started = std::time::Instant::now();
                    let rendered = render_timeline_frame(
                        &renderer,
                        &input,
                        &mut media,
                        frame_index,
                        frame_rate,
                        options,
                        &mut warnings,
                        plugins,
                    )?;
                    frames.push(rendered.frame);
                    if let Some(limiter) = limiter.as_mut() {
                        limiter.throttle_after_frame(&renderer, frame_started.elapsed())?;
                    }
                }
                if strict_warnings {
                    strict_warnings_error(&warnings)?;
                }
                frames
            };
            let frames = apply_post_effect_frames(
                post_effect.as_mut(),
                frames,
                start,
                frame_rate,
                frame_count,
            )?;
            if let Some(frame) = frames.first() {
                output_dimensions = (frame.width(), frame.height());
            }
            let context = match format {
                RenderOutputFormat::Ogv => "native Ogg Theora export",
                RenderOutputFormat::Ivf => "native IVF export",
                RenderOutputFormat::Hevc => "native HEVC export",
                _ => unreachable!("video export format mismatch"),
            };
            let codec_frames = render_frames_to_codec(&frames, context)?;
            let bytes = match format {
                RenderOutputFormat::Ogv => ninocut_codec::encode_theora_ogv(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    effective_video_quality,
                ),
                RenderOutputFormat::Ivf if video_codec == "av1" => ninocut_codec::encode_av1_ivf(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    effective_video_quality,
                ),
                RenderOutputFormat::Ivf => ninocut_codec::encode_vp8_ivf(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    effective_video_quality,
                ),
                RenderOutputFormat::Hevc => ninocut_codec::encode_hevc_annexb(
                    &codec_frames,
                    frame_rate.numerator,
                    frame_rate.denominator,
                    effective_video_quality,
                ),
                _ => unreachable!("video encoder format mismatch"),
            }
            .map_err(|error| render_codec_error(context, error))?;
            let kind = match format {
                RenderOutputFormat::Ogv => "ogv",
                RenderOutputFormat::Ivf => "ivf",
                RenderOutputFormat::Hevc => "hevc",
                _ => unreachable!("video output kind mismatch"),
            };
            write_output_atomically(&output_path, &bytes, kind)?;
        }
        RenderOutputFormat::Mp4 => {
            let mut prepared_audio = prepare_render_audio(
                &input,
                &mut media,
                audio.as_deref(),
                start,
                end,
                frame_rate,
                normalize_audio,
                mastering,
                target_lufs,
                audio_effect_plugin.as_deref(),
                &audio_effect_params,
                &audio_effect_preset,
                effect_fuel_limit,
                &mut warnings,
            )?;
            let mux_audio = prepared_audio.mux_path.clone();
            let audio_bitrate_bps = match effective_audio_bitrate_kbps {
                Some(kbps) => Some(u32::from(kbps) * 1000),
                None if video_quality_override.is_some() => Some(
                    32_000u32
                        .saturating_add(u32::from(preset_quality).saturating_mul(1_600))
                        .clamp(16_000, 192_000),
                ),
                None => None,
            };
            let frames = if let Some(jobs) = split {
                let (report, frames) = render_split_frames(
                    SplitRenderRequest {
                        jobs,
                        session_id: session_required(session_id)?,
                        project: &project_file,
                        start,
                        end,
                        backend: &backend,
                        motion_blur: motion_blur_override,
                        work_root: &session_record.folder,
                        width,
                        height,
                        strict_warnings,
                        effect_fuel_limit,
                    },
                    frame_rate,
                    &mut warnings,
                )?;
                split_report = Some(report);
                frames
            } else {
                let mut frames = Vec::new();
                for frame_index in start..end {
                    let frame_started = std::time::Instant::now();
                    let rendered = render_timeline_frame(
                        &renderer,
                        &input,
                        &mut media,
                        frame_index,
                        frame_rate,
                        options,
                        &mut warnings,
                        plugins,
                    )?;
                    frames.push(rendered.frame);
                    if let Some(limiter) = limiter.as_mut() {
                        limiter.throttle_after_frame(&renderer, frame_started.elapsed())?;
                    }
                }
                if strict_warnings {
                    strict_warnings_error(&warnings)?;
                }
                frames
            };
            let frames = apply_post_effect_frames(
                post_effect.as_mut(),
                frames,
                start,
                frame_rate,
                frame_count,
            )?;
            if let Some(frame) = frames.first() {
                output_dimensions = (frame.width(), frame.height());
            }
            encode_native_mp4_with_codec(
                &frames,
                frame_rate,
                effective_video_quality,
                audio_bitrate_bps,
                video_codec,
                audio_codec,
                mux_audio.as_deref(),
                &output_path,
            )?;
            audio_summary = prepared_audio.summary.take();
        }
    }

    warnings.retain(|warning| !warning.is_blank());
    let audio_codec = match format {
        RenderOutputFormat::Mp4 | RenderOutputFormat::Mkv if audio_summary.is_some() => {
            Some(audio_codec.to_string())
        }
        RenderOutputFormat::Webm if audio_summary.is_some() => Some("opus".to_string()),
        RenderOutputFormat::Mov if audio_summary.is_some() => Some("pcm".to_string()),
        _ => None,
    };
    let summary = RenderSummary {
        output: output_path.display().to_string(),
        clip,
        frames: frame_count,
        width: output_dimensions.0,
        height: output_dimensions.1,
        fps: format!(
            "{}/{}",
            frame_rate.numerator, frame_rate.denominator
        ),
        backend: format!("{:?}", renderer.backend()).to_ascii_lowercase(),
        motion_blur: MotionBlurSummary::from_settings(&effective_motion_blur),
        format: format.format_name().to_string(),
        video_codec: video_codec.to_string(),
        audio_codec,
        dry_run: false,
        warnings,
        split_jobs: split_report.as_ref().map(|report| report.jobs),
        split_chunks: split_report.as_ref().map(|report| report.chunks.clone()),
        split_workers: split_report.as_ref().map(|report| report.workers),
        split_devices: split_report
            .as_ref()
            .map(|report| report.devices.clone()),
        limiter: limiter.as_ref().map(resource_runtime::SampledLimiter::report),
        encoding: encoding_summary,
        audio: audio_summary,
    };
    if output.is_json() {
        output.success("render.start", &summary)
    } else {
        println!(
            "rendered {} frame(s) to {} [{} {}/{}] ({}x{} @ {}/{} via {})",
            summary.frames,
            summary.output,
            summary.format,
            summary.video_codec,
            summary.audio_codec.as_deref().unwrap_or("silent"),
            summary.width,
            summary.height,
            frame_rate.numerator,
            frame_rate.denominator,
            summary.backend
        );
        if let Some(report) = &split_report {
            println!(
                "split: {} worker process(es) rendered {} chunk(s)",
                report.workers, report.jobs
            );
        }
        for warning in &summary.warnings {
            let node = warning
                .node
                .as_ref()
                .map_or_else(|| "scene".to_string(), ToString::to_string);
            println!("warning [{}] {}: {}", warning.code, node, warning.message);
        }
        Ok(())
    }
}
/// Upper bound on split worker processes per render.
const MAX_SPLIT_JOBS: u32 = 32;

#[derive(Debug, Clone, Serialize)]
struct SplitChunkSummary {
    index: u32,
    start: u64,
    end: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<String>,
}

#[derive(Debug, Serialize)]
struct SplitReport {
    jobs: u32,
    workers: u32,
    devices: Vec<String>,
    chunks: Vec<SplitChunkSummary>,
}

struct SplitRenderRequest<'a> {
    jobs: u32,
    session_id: &'a str,
    project: &'a Path,
    start: u64,
    end: u64,
    backend: &'a str,
    motion_blur: MotionBlurOverride,
    work_root: &'a Path,
    width: u32,
    height: u32,
    strict_warnings: bool,
    effect_fuel_limit: Option<u64>,
}

/// Equal contiguous chunks in merge order. The first `remainder` chunks get
/// one extra frame so the chunks cover the range exactly once.
fn plan_split_chunks(start: u64, end: u64, jobs: u32) -> Vec<SplitChunkSummary> {
    let total = end.saturating_sub(start);
    let jobs = u64::from(jobs).max(1);
    let base = total / jobs;
    let remainder = total % jobs;
    let mut chunks = Vec::with_capacity(jobs as usize);
    let mut cursor = start;
    for index in 0..jobs {
        let count = base + u64::from(index < remainder);
        let chunk_end = cursor.saturating_add(count);
        chunks.push(SplitChunkSummary {
            index: index as u32,
            start: cursor,
            end: chunk_end,
            device: None,
        });
        cursor = chunk_end;
    }
    chunks
}

fn frame_file_name(index: u64) -> String {
    format!("frame-{index:06}.png")
}

/// Unique per-render work tree, removed when this value is dropped.
struct SplitTempTree {
    root: PathBuf,
}

impl SplitTempTree {
    fn create(folder: &Path) -> Result<Self, ErrorInfo> {
        static NONCE: AtomicU64 = AtomicU64::new(0);
        let base = folder.join(session::SESSION_DIR).join("tmp");
        std::fs::create_dir_all(&base)
            .map_err(|error| ErrorInfo::io("create split work directory", error))?;
        for _ in 0..16 {
            let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
            let root = base.join(format!("ninocut-split-{}-{nonce}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => return Ok(Self { root }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(ErrorInfo::io("create split work directory", error)),
            }
        }
        Err(ErrorInfo::new(
            ErrorCode::Io,
            "could not create a unique split work directory",
        ))
    }

    fn chunk_dir(&self, index: u32) -> PathBuf {
        self.root.join(format!("chunk-{index:03}"))
    }
}

impl Drop for SplitTempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Running workers that are killed and reaped if the render returns early.
struct SplitWorkers {
    pending: Vec<(SplitChunkSummary, PathBuf, std::process::Child)>,
}

impl SplitWorkers {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    fn push(&mut self, chunk: SplitChunkSummary, directory: PathBuf, child: std::process::Child) {
        self.pending.push((chunk, directory, child));
    }

    fn take_next(&mut self) -> Option<(SplitChunkSummary, PathBuf, std::process::Child)> {
        if self.pending.is_empty() {
            None
        } else {
            Some(self.pending.remove(0))
        }
    }

    fn kill_all(&mut self) {
        for (_, _, mut child) in self.pending.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for SplitWorkers {
    fn drop(&mut self) {
        self.kill_all();
    }
}

fn render_split_frames(
    request: SplitRenderRequest<'_>,
    frame_rate: FrameRate,
    warnings: &mut Vec<RenderWarning>,
) -> Result<(SplitReport, Vec<ninocut_render::Frame>), ErrorInfo> {
    let mut chunks = plan_split_chunks(request.start, request.end, request.jobs);
    let devices: Vec<String> = std::env::var("NINOCUT_GPU_DEVICES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|device| !device.is_empty())
        .map(str::to_string)
        .collect();
    let use_devices = !devices.is_empty()
        && (request.backend.eq_ignore_ascii_case("gpu")
            || request.backend.eq_ignore_ascii_case("auto"));
    if use_devices {
        for chunk in &mut chunks {
            chunk.device = Some(devices[chunk.index as usize % devices.len()].clone());
        }
    }
    let temp = SplitTempTree::create(request.work_root)?;
    let mut workers = SplitWorkers::new();
    let executable = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate the ninocut executable", error))?;

    for chunk in &chunks {
        let directory = temp.chunk_dir(chunk.index);
        let mut command = ProcessCommand::new(&executable);
        command
            .arg("capture")
            .arg("--session-id")
            .arg(request.session_id)
            .arg("--project")
            .arg(request.project)
            .arg("--range")
            .arg(format!("{}:{}", chunk.start, chunk.end))
            .arg("--output")
            .arg(&directory)
            .arg("--fps")
            .arg(format!(
                "{}/{}",
                frame_rate.numerator, frame_rate.denominator
            ))
            .arg("--backend")
            .arg(request.backend)
            .arg("--width")
            .arg(request.width.to_string())
            .arg("--height")
            .arg(request.height.to_string());
        if let Some(enabled) = request.motion_blur.enabled {
            command.arg(if enabled {
                "--motion-blur"
            } else {
                "--no-motion-blur"
            });
        }
        if let Some(shutter_angle) = request.motion_blur.shutter_angle_degrees {
            command.arg("--shutter-angle").arg(shutter_angle.to_string());
        }
        if let Some(samples) = request.motion_blur.samples {
            command
                .arg("--motion-blur-samples")
                .arg(samples.to_string());
        }
        if let Some(limit) = request.effect_fuel_limit {
            command.arg("--effect-fuel-limit").arg(limit.to_string());
        }
        command
            .arg("--json")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(device) = &chunk.device {
            command.env("NINOCUT_GPU_ADAPTER", device);
        }
        let child = command
            .spawn()
            .map_err(|error| ErrorInfo::io("start split worker", error))?;
        workers.push(chunk.clone(), directory, child);
    }

    while let Some((chunk, directory, child)) = workers.take_next() {
        let output = child
            .wait_with_output()
            .map_err(|error| ErrorInfo::io("wait for split worker", error))?;
        if !output.status.success() {
            return Err(split_worker_error(&chunk, &output));
        }
        verify_split_worker_summary(&chunk, &output, warnings)?;
        verify_split_chunk_files(&directory, &chunk)?;
    }

    if request.strict_warnings {
        strict_warnings_error(warnings)?;
    }

    let mut frames = Vec::new();
    for chunk in &chunks {
        let directory = temp.chunk_dir(chunk.index);
        for frame_index in chunk.start..chunk.end {
            let path = directory.join(frame_file_name(frame_index));
            let frame = load_split_frame(&path)?;
            frames.push(frame);
        }
    }
    let workers = u32::try_from(chunks.len()).unwrap_or(u32::MAX);
    Ok((
        SplitReport {
            jobs: request.jobs,
            workers,
            devices,
            chunks,
        },
        frames,
    ))
}

fn load_split_frame(path: &Path) -> Result<ninocut_render::Frame, ErrorInfo> {
    ninocut_render::Frame::load_png(path).map_err(|error| match error {
        ninocut_render::RenderError::Io(error) => {
            ErrorInfo::io("read split worker frame", error)
        }
        other => ErrorInfo::new(
            ErrorCode::Internal,
            format!("decode split worker frame {}: {other}", path.display()),
        ),
    })
}

fn split_worker_error(chunk: &SplitChunkSummary, output: &std::process::Output) -> ErrorInfo {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    let detail = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    if let Ok(envelope) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
        if let Some(error) = envelope.get("error") {
            let code = error
                .get("code")
                .and_then(serde_json::Value::as_str)
                .map_or(ErrorCode::Internal, worker_error_code);
            let message = error
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("the worker reported an error");
            return ErrorInfo::new(
                code,
                format!(
                    "split worker for frames {}:{} failed: {message}{detail}",
                    chunk.start, chunk.end
                ),
            );
        }
    }
    ErrorInfo::new(
        ErrorCode::Internal,
        format!(
            "split worker for frames {}:{} exited with {}{detail}",
            chunk.start, chunk.end, output.status
        ),
    )
}

fn worker_error_code(code: &str) -> ErrorCode {
    match code {
        "invalid_argument" => ErrorCode::InvalidArgument,
        "not_found" => ErrorCode::NotFound,
        "invalid_state" => ErrorCode::InvalidState,
        "not_implemented" => ErrorCode::NotImplemented,
        "io" => ErrorCode::Io,
        _ => ErrorCode::Internal,
    }
}

fn verify_split_worker_summary(
    chunk: &SplitChunkSummary,
    output: &std::process::Output,
    warnings: &mut Vec<RenderWarning>,
) -> Result<(), ErrorInfo> {
    let envelope: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!(
                    "split worker for frames {}:{} did not return a JSON summary: {error}",
                    chunk.start, chunk.end
                ),
            )
        })?;
    if envelope.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(split_worker_error(chunk, output));
    }
    let expected = chunk.end - chunk.start;
    let reported = envelope
        .pointer("/data/count")
        .and_then(serde_json::Value::as_u64);
    if reported != Some(expected) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidState,
            format!(
                "split worker for frames {}:{} reported {} frame(s), expected {expected}",
                chunk.start,
                chunk.end,
                reported.map_or_else(|| "no".to_string(), |count| count.to_string())
            ),
        ));
    }
    let mut worker_warnings = Vec::new();
    if let Some(items) = envelope
        .pointer("/data/warnings")
        .and_then(serde_json::Value::as_array)
    {
        for item in items {
            let Some(code) = item.get("code").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(message) = item.get("message").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if code.trim().is_empty() || message.trim().is_empty() {
                continue;
            }
            let node = item
                .get("node")
                .and_then(serde_json::Value::as_str)
                .and_then(|name| NodeId::new(name).ok());
            worker_warnings.push(RenderWarning {
                node,
                code: code.to_string(),
                message: message.to_string(),
            });
        }
    }
    append_warnings(warnings, worker_warnings);
    Ok(())
}

fn verify_split_chunk_files(
    directory: &Path,
    chunk: &SplitChunkSummary,
) -> Result<(), ErrorInfo> {
    let context = format!(
        "read split output for frames {}:{}",
        chunk.start, chunk.end
    );
    let entries = std::fs::read_dir(directory).map_err(|error| ErrorInfo::io(&context, error))?;
    let mut actual = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|error| ErrorInfo::io(&context, error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| ErrorInfo::io(&context, error))?;
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|_| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "split worker for frames {}:{} produced a non-UTF-8 file name",
                    chunk.start, chunk.end
                ),
            )
        })?;
        actual.insert(name);
    }
    let expected: BTreeSet<String> = (chunk.start..chunk.end).map(frame_file_name).collect();
    if actual == expected {
        return Ok(());
    }
    let missing_count = expected.difference(&actual).count();
    let extra_count = actual.difference(&expected).count();
    let mut details = Vec::new();
    if missing_count > 0 {
        let names: Vec<&str> = expected
            .difference(&actual)
            .take(4)
            .map(String::as_str)
            .collect();
        details.push(format!(
            "missing {missing_count} frame(s) ({})",
            names.join(", ")
        ));
    }
    if extra_count > 0 {
        let names: Vec<&str> = actual
            .difference(&expected)
            .take(4)
            .map(String::as_str)
            .collect();
        details.push(format!(
            "unexpected {extra_count} file(s) ({})",
            names.join(", ")
        ));
    }
    Err(ErrorInfo::new(
        ErrorCode::InvalidState,
        format!(
            "split worker for frames {}:{} produced {} file(s), expected {}; {}",
            chunk.start,
            chunk.end,
            actual.len(),
            expected.len(),
            details.join("; ")
        ),
    ))
}

#[derive(Debug, Serialize)]
struct CaptureSummary {
    output_dir: String,
    count: u64,
    files: Vec<String>,
    width: u32,
    height: u32,
    backend: String,
    motion_blur: MotionBlurSummary,
    warnings: Vec<RenderWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limiter: Option<resource_runtime::LimiterReport>,
}

fn dispatch_capture(
    project: Option<PathBuf>,
    frame: Option<u64>,
    range: Option<String>,
    output_directory: Option<PathBuf>,
    fps: Option<&str>,
    backend: &str,
    motion_blur: MotionBlurArgs,
    width: Option<u32>,
    height: Option<u32>,
    effect_fuel_limit: Option<u64>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    validate_motion_blur_args(&motion_blur)?;
    if let Some(limit) = effect_fuel_limit {
        plugin_host::validate_effect_fuel_limit_arg(limit)?;
    }
    let session_record = active_session(session_id)?;
    let project = resolve_project_path(project, session_id)?;
    let input = load_input(&project)?;
    let (motion_blur_override, effective_motion_blur) =
        resolve_cli_motion_blur(&input.scene, &motion_blur)?;
    let frame_rate = resolve_frame_rate(fps, input.fps)?;
    let scene = &input.scene;
    let (start, end) = match range.as_deref() {
        Some(range) => parse_frame_range(range)?,
        None => {
            let start = frame.unwrap_or(0);
            (start, start.saturating_add(1))
        }
    };
    if end <= start {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "frame range must not be empty",
        ));
    }

    let renderer = select_renderer(backend)?;
    let mut limiter = resource_runtime::SampledLimiter::for_record(Some(&session_record))?
        .map(|limiter| limiter.with_quiet_session_scan(output.is_json()));
    if let Some(limiter) = limiter.as_mut() {
        limiter.start(&renderer)?;
    }
    let output_directory = output_directory.unwrap_or_else(|| {
        project
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("captures")
    });
    let output_directory = session::ensure_within(&session_record.folder, &output_directory)?;
    std::fs::create_dir_all(&output_directory)
        .map_err(|error| ErrorInfo::io("create capture directory", error))?;

    let scene_width = scene.width().round().max(1.0) as u32;
    let scene_height = scene.height().round().max(1.0) as u32;
    let (width, height) = match (width, height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (
            width,
            (width as f32 / scene_width as f32 * scene_height as f32)
                .round()
                .max(1.0) as u32,
        ),
        (None, Some(height)) => (
            (height as f32 / scene_height as f32 * scene_width as f32)
                .round()
                .max(1.0) as u32,
            height,
        ),
        (None, None) => (scene_width, scene_height),
    };
    if width == 0 || height == 0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "output dimensions must be positive",
        ));
    }
    let options = RenderOptions {
        width: Some(width),
        height: Some(height),
        backend: renderer.backend(),
        motion_blur: Some(motion_blur_override),
    };
    let plugin_host =
        load_cli_plugin_host(scene, frame_rate, end - start, effect_fuel_limit)?;
    let plugins = plugin_host_ref(plugin_host.as_ref());
    let mut files = Vec::new();
    let mut warnings = Vec::new();
    let mut media = MediaContext::from_input(&input);

    for frame_index in start..end {
        let frame_started = std::time::Instant::now();
        let rendered = render_timeline_frame(
            &renderer,
            &input,
            &mut media,
            frame_index,
            frame_rate,
            options,
            &mut warnings,
            plugins,
        )?;
        let path = output_directory.join(frame_file_name(frame_index));
        rendered.frame.save_png(&path).map_err(render_error)?;
        files.push(path.display().to_string());
        if let Some(limiter) = limiter.as_mut() {
            limiter.throttle_after_frame(&renderer, frame_started.elapsed())?;
        }
    }

    warnings.retain(|warning| !warning.is_blank());
    let summary = CaptureSummary {
        output_dir: output_directory.display().to_string(),
        count: end - start,
        files,
        width,
        height,
        backend: format!("{:?}", renderer.backend()).to_ascii_lowercase(),
        motion_blur: MotionBlurSummary::from_settings(&effective_motion_blur),
        warnings,
        limiter: limiter.as_ref().map(resource_runtime::SampledLimiter::report),
    };
    if output.is_json() {
        output.success("capture", &summary)
    } else {
        println!(
            "captured {} frame(s) to {} ({}x{} via {})",
            summary.count, summary.output_dir, summary.width, summary.height, summary.backend
        );
        for warning in &summary.warnings {
            let node = warning
                .node
                .as_ref()
                .map_or_else(|| "scene".to_string(), ToString::to_string);
            println!("warning [{}] {}: {}", warning.code, node, warning.message);
        }
        Ok(())
    }
}

struct PreparedRenderAudio {
    mux_path: Option<PathBuf>,
    temporary: Option<TemporaryAudio>,
    summary: Option<RenderAudioSummary>,
}

fn pcm16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect()
}

fn f32_to_pcm16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|sample| {
            if !sample.is_finite() {
                return 0;
            }
            (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
        })
        .collect()
}

fn write_temp_audio_wav(audio: &ninocut_codec::AudioBuffer) -> Result<TemporaryAudio, ErrorInfo> {
    static AUDIO_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let wav = ninocut_codec::encode_wav_pcm16(audio).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("encode temporary audio WAV: {error}"),
        )
    })?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("system clock: {error}")))?
        .as_nanos();
    let counter = AUDIO_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ninocut-render-audio-{}-{unique}-{counter}.wav",
        std::process::id()
    ));
    std::fs::write(&path, wav).map_err(|error| ErrorInfo::io("write temporary audio WAV", error))?;
    Ok(TemporaryAudio::new(Some(path)))
}

fn apply_render_audio_effect(
    effect: Option<&mut AudioEffect>,
    samples: Vec<f32>,
    sample_rate: u32,
    channels: u16,
) -> Result<(Vec<f32>, Option<RenderAudioPluginSummary>), ErrorInfo> {
    let Some(effect) = effect else {
        return Ok((samples, None));
    };
    let output = effect.apply(sample_rate, u32::from(channels), &samples)?;
    let expected_frames = samples.len() / usize::from(channels).max(1);
    if output.sample_rate != sample_rate
        || output.channels != u32::from(channels)
        || output.frames as usize != expected_frames
        || output.interleaved.len() != samples.len()
    {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            "audio effect plugin returned an inconsistent output shape",
        ));
    }
    let summary = RenderAudioPluginSummary {
        plugin_id: effect.plugin_id().to_string(),
        frames: output.frames,
        channels: output.channels,
        sample_rate: output.sample_rate,
        fuel_used: output.fuel_used,
    };
    Ok((output.interleaved, Some(summary)))
}

fn render_audio_plugin_missing() -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        "--audio-effect-plugin requires audible render audio (an --audio WAV or timeline audio clips)",
    )
}

fn prepare_render_audio(
    input: &LoadedInput,
    media: &mut MediaContext,
    external_audio: Option<&Path>,
    start: u64,
    end: u64,
    frame_rate: FrameRate,
    normalize_audio: bool,
    mastering: bool,
    target_lufs: f32,
    audio_effect_plugin: Option<&str>,
    audio_effect_params: &str,
    audio_effect_preset: &str,
    effect_fuel_limit: Option<u64>,
    warnings: &mut Vec<RenderWarning>,
) -> Result<PreparedRenderAudio, ErrorInfo> {
    let mut audio_effect = match audio_effect_plugin {
        Some(plugin) => Some(AudioEffect::load(
            plugin,
            audio_effect_params,
            audio_effect_preset,
            effect_fuel_limit,
        )?),
        None => None,
    };
    let audio_effect_required = audio_effect.is_some();
    if let Some(path) = external_audio {
        let bytes = std::fs::read(path)
            .map_err(|error| ErrorInfo::io("read external audio soundtrack", error))?;
        let audio = ninocut_codec::decode_wav_pcm16(&bytes).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "MP4 audio soundtrack {} must be a PCM16 WAV file: {error}",
                    path.display()
                ),
            )
        })?;
        let channels = audio.channels();
        if channels == 0 || channels > 2 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "audio analysis supports mono or stereo audio, got {channels} channels"
                ),
            ));
        }
        let sample_rate = audio.sample_rate();
        let decoded_f32 = pcm16_to_f32(audio.samples());
        let (original_f32, plugin_summary) = apply_render_audio_effect(
            audio_effect.as_mut(),
            decoded_f32,
            sample_rate,
            channels,
        )?;
        let mut analysis_before = None;
        let mut normalization = None;
        let mut mastering_report = None;
        let analysis;
        let mux_path;
        let temporary;
        if mastering {
            let before = analyze_audio(&original_f32, sample_rate, channels).map_err(engine_error)?;
            let mut working = original_f32.clone();
            let mut config = MasteringConfig::default();
            config.target_lufs = Some(target_lufs);
            let report = master_audio(&mut working, sample_rate, channels, &config)
                .map_err(engine_error)?;
            let mastered_pcm = f32_to_pcm16(&working);
            let mastered_audio =
                ninocut_codec::AudioBuffer::new(sample_rate, channels, mastered_pcm).map_err(
                    |error| {
                        ErrorInfo::new(
                            ErrorCode::Internal,
                            format!("mastered audio buffer: {error}"),
                        )
                    },
                )?;
            let temp = write_temp_audio_wav(&mastered_audio)?;
            let final_f32 = pcm16_to_f32(mastered_audio.samples());
            analysis = analyze_audio(&final_f32, sample_rate, channels).map_err(engine_error)?;
            analysis_before = Some(before);
            mastering_report = Some(report);
            mux_path = temp.as_path().map(Path::to_path_buf);
            temporary = Some(temp);
        } else if normalize_audio {
            let before = analyze_audio(&original_f32, sample_rate, channels).map_err(engine_error)?;
            let mut working = original_f32.clone();
            let report = normalize_to_lufs(&mut working, sample_rate, channels, target_lufs, -1.0)
                .map_err(engine_error)?;
            let normalized_pcm = f32_to_pcm16(&working);
            let normalized_audio =
                ninocut_codec::AudioBuffer::new(sample_rate, channels, normalized_pcm).map_err(
                    |error| {
                        ErrorInfo::new(
                            ErrorCode::Internal,
                            format!("normalized audio buffer: {error}"),
                        )
                    },
                )?;
            let temp = write_temp_audio_wav(&normalized_audio)?;
            let final_f32 = pcm16_to_f32(normalized_audio.samples());
            analysis = analyze_audio(&final_f32, sample_rate, channels).map_err(engine_error)?;
            analysis_before = Some(before);
            normalization = Some(report);
            mux_path = temp.as_path().map(Path::to_path_buf);
            temporary = Some(temp);
        } else if plugin_summary.is_some() {
            let processed_pcm = f32_to_pcm16(&original_f32);
            let processed_audio =
                ninocut_codec::AudioBuffer::new(sample_rate, channels, processed_pcm).map_err(
                    |error| {
                        ErrorInfo::new(
                            ErrorCode::Internal,
                            format!("audio effect buffer: {error}"),
                        )
                    },
                )?;
            let temp = write_temp_audio_wav(&processed_audio)?;
            let final_f32 = pcm16_to_f32(processed_audio.samples());
            analysis = analyze_audio(&final_f32, sample_rate, channels).map_err(engine_error)?;
            mux_path = temp.as_path().map(Path::to_path_buf);
            temporary = Some(temp);
        } else {
            analysis = analyze_audio(&original_f32, sample_rate, channels).map_err(engine_error)?;
            mux_path = Some(path.to_path_buf());
            temporary = None;
        }
        if analysis.clipping {
            warnings.push(RenderWarning {
                node: None,
                code: "audio_clipping".to_string(),
                message: format!(
                    "audio clipping detected in {} sample(s)",
                    analysis.clipped_samples
                ),
            });
        }
        let summary = RenderAudioSummary {
            source: "file".to_string(),
            analysis,
            analysis_before,
            plugin: plugin_summary,
            normalization,
            mastering: mastering_report,
            pre_clamp_peak: None,
            clipped_samples: None,
        };
        return Ok(PreparedRenderAudio {
            mux_path,
            temporary,
            summary: Some(summary),
        });
    }

    let Some(timeline) = input.timeline.as_ref() else {
        if audio_effect_required {
            return Err(render_audio_plugin_missing());
        }
        return Ok(PreparedRenderAudio {
            mux_path: None,
            temporary: None,
            summary: None,
        });
    };
    let start_time = ninocut_core::Time::from_frames(start, frame_rate);
    let end_time = ninocut_core::Time::from_frames(end, frame_rate);
    if end_time.as_seconds() <= start_time.as_seconds() {
        if audio_effect_required {
            return Err(render_audio_plugin_missing());
        }
        return Ok(PreparedRenderAudio {
            mux_path: None,
            temporary: None,
            summary: None,
        });
    }
    let mut source_warnings: Vec<RenderWarning> = Vec::new();
    let mix = {
        let asset_paths = &input.asset_paths;
        ninocut_engine::mix_timeline_audio(timeline, start_time, end_time, |asset| {
            let Some(path) = asset_paths.get(asset) else {
                return None;
            };
            let (probe, _) = media.probe_asset(asset, path);
            let info = match probe {
                Ok(info) => info,
                Err(message) => {
                    source_warnings.push(RenderWarning {
                        node: None,
                        code: "timeline_audio_decode".to_string(),
                        message: format!("audio asset `{asset}`: {message}"),
                    });
                    return None;
                }
            };
            if !info.has_audio {
                source_warnings.push(RenderWarning {
                    node: None,
                    code: "timeline_audio_stream".to_string(),
                    message: format!("audio asset `{asset}` has no audio stream"),
                });
                return None;
            }
            match media.audio_for(asset, path) {
                Ok(Some(audio)) => Some(TimelineAudioBuffer::new(
                    audio.sample_rate(),
                    audio.channels(),
                    audio.samples().to_vec(),
                )),
                Ok(None) => {
                    source_warnings.push(RenderWarning {
                        node: None,
                        code: "timeline_audio_stream".to_string(),
                        message: format!("audio asset `{asset}` has no audio stream"),
                    });
                    None
                }
                Err(message) => {
                    source_warnings.push(RenderWarning {
                        node: None,
                        code: "timeline_audio_decode".to_string(),
                        message: format!("audio asset `{asset}`: {message}"),
                    });
                    None
                }
            }
        })
        .map_err(engine_error)?
    };
    append_warnings(warnings, source_warnings);
    let Some(mix) = mix else {
        if audio_effect_required {
            return Err(render_audio_plugin_missing());
        }
        return Ok(PreparedRenderAudio {
            mux_path: None,
            temporary: None,
            summary: None,
        });
    };
    let mixed_clips = mix.mixed_clips;
    let sample_rate = mix.sample_rate;
    let channels = mix.channels;
    let pre_clamp_peak = mix.pre_clamp_peak;
    let clipped_samples = mix.clipped_samples;
    let pre_pcm = mix.to_pcm16();
    let pre_f32 = pcm16_to_f32(&pre_pcm);
    append_warnings(warnings, mix.warnings);
    if mixed_clips == 0 {
        if audio_effect_required {
            return Err(render_audio_plugin_missing());
        }
        return Ok(PreparedRenderAudio {
            mux_path: None,
            temporary: None,
            summary: None,
        });
    }
    let (source_f32, plugin_summary) = apply_render_audio_effect(
        audio_effect.as_mut(),
        pre_f32,
        sample_rate,
        channels,
    )?;
    let mut analysis_before = None;
    let mut normalization = None;
    let mut mastering_report = None;
    let final_pcm = if mastering {
        let before = analyze_audio(&source_f32, sample_rate, channels).map_err(engine_error)?;
        let mut working = source_f32.clone();
        let mut config = MasteringConfig::default();
        config.target_lufs = Some(target_lufs);
        let report = master_audio(&mut working, sample_rate, channels, &config)
            .map_err(engine_error)?;
        analysis_before = Some(before);
        mastering_report = Some(report);
        f32_to_pcm16(&working)
    } else if normalize_audio {
        let before = analyze_audio(&source_f32, sample_rate, channels).map_err(engine_error)?;
        let mut working = source_f32.clone();
        let report = normalize_to_lufs(&mut working, sample_rate, channels, target_lufs, -1.0)
            .map_err(engine_error)?;
        analysis_before = Some(before);
        normalization = Some(report);
        f32_to_pcm16(&working)
    } else if plugin_summary.is_some() {
        f32_to_pcm16(&source_f32)
    } else {
        pre_pcm
    };
    let final_audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, final_pcm)
        .map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("timeline audio buffer: {error}"),
            )
        })?;
    let temp = write_temp_audio_wav(&final_audio)?;
    let final_f32 = pcm16_to_f32(final_audio.samples());
    let analysis = analyze_audio(&final_f32, sample_rate, channels).map_err(engine_error)?;
    if analysis.clipping || clipped_samples > 0 {
        let count = analysis.clipped_samples.max(clipped_samples);
        warnings.push(RenderWarning {
            node: None,
            code: "audio_clipping".to_string(),
            message: format!(
                "audio clipping detected in {count} sample(s) (pre-clamp peak {pre_clamp_peak:.4})"
            ),
        });
    }
    let summary = RenderAudioSummary {
        source: "timeline".to_string(),
        analysis,
        analysis_before,
        plugin: plugin_summary,
        normalization,
        mastering: mastering_report,
        pre_clamp_peak: Some(pre_clamp_peak),
        clipped_samples: Some(clipped_samples),
    };
    let mux_path = temp.as_path().map(Path::to_path_buf);
    Ok(PreparedRenderAudio {
        mux_path,
        temporary: Some(temp),
        summary: Some(summary),
    })
}

fn strict_warnings_error(warnings: &[RenderWarning]) -> Result<(), ErrorInfo> {
    let mut count = 0usize;
    let mut codes: Vec<String> = Vec::new();
    for warning in warnings.iter().filter(|warning| !warning.is_blank()) {
        count += 1;
        if !codes.contains(&warning.code) {
            codes.push(warning.code.clone());
        }
    }
    if count == 0 {
        return Ok(());
    }
    let shown: Vec<String> = codes.into_iter().take(5).collect();
    Err(ErrorInfo::new(
        ErrorCode::InvalidState,
        format!(
            "render produced {count} warning(s) with --strict-warnings ({}); no output was written",
            shown.join(", ")
        ),
    ))
}

fn render_timeline_frame(
    renderer: &SceneRenderer,
    input: &LoadedInput,
    media: &mut MediaContext,
    frame_index: u64,
    frame_rate: FrameRate,
    options: RenderOptions,
    warnings: &mut Vec<RenderWarning>,
    plugins: Option<&dyn ninocut_render::PluginEffectHost>,
) -> Result<ninocut_engine::RenderedFrame, ErrorInfo> {
    let (overlays, extra) = media.overlays(frame_index, frame_rate, &input.assets)?;
    append_warnings(warnings, extra);
    // Scene video nodes need the source frame for this playhead inside the
    // engine asset map. Only scenes with video nodes clone the map.
    let scene_video_assets = media.scene_video_assets(input, frame_index, frame_rate, warnings)?;
    let assets = match &scene_video_assets {
        Some(assets) => assets,
        None => &input.assets,
    };
    let rendered = renderer
        .render_with_overlays_and_states_with_plugins(
            &input.scene,
            assets,
            &input.html_states,
            &overlays,
            frame_index,
            frame_rate,
            options,
            plugins,
        )
        .map_err(engine_error)?;
    append_warnings(warnings, rendered.warnings.clone());
    Ok(rendered)
}
#[derive(Debug, Serialize)]
struct FontImportReport {
    source: String,
    destination: String,
    filename: String,
    replaced: bool,
    faces: usize,
    families: Vec<String>,
    family_count: usize,
    bytes: usize,
    user_fonts: String,
}

#[derive(Debug, Serialize)]
struct FontRemoveReport {
    filename: String,
    removed: bool,
    path: String,
}

fn dispatch_font(command: FontCommand, output: Output) -> Result<(), ErrorInfo> {
    match command {
        FontCommand::List { contains } => {
            let (book, status) = load_fonts_result()?;
            let mut families = book.families();
            let mut faces = book.faces();
            if let Some(needle) = contains.as_deref().map(str::to_lowercase) {
                families.retain(|family| family.to_lowercase().contains(&needle));
                faces.retain(|face| face.family.to_lowercase().contains(&needle));
            }
            families.sort();
            let faces_json = serde_json::to_value(&faces).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize font faces: {error}"),
                )
            })?;
            let payload = serde_json::json!({
                "source": &status.source,
                "face_count": status.face_count,
                "family_count": status.family_count,
                "families": &families,
                "faces": &faces_json,
                "contains": &contains,
                "ninocut_fonts": &status.ninocut_fonts,
                "user_fonts": &status.user_fonts,
                "user_fonts_count": status.user_fonts_count,
                "user_font_faces": status.user_font_faces,
                "user_font_family_count": status.user_font_family_count,
                "user_font_families": &status.user_font_families,
                "sources": &status.sources,
            });
            if output.is_json() {
                output.success("font.list", &payload)
            } else {
                println!(
                    "fonts: {} - {} face(s), {} family(ies){}",
                    status.source,
                    status.face_count,
                    status.family_count,
                    contains
                        .as_deref()
                        .map(|value| format!("; contains '{value}' matches {}", families.len()))
                        .unwrap_or_default()
                );
                if !families.is_empty() {
                    println!("{}", families.join(", "));
                }
                Ok(())
            }
        }
        FontCommand::Import {
            source,
            name,
            replace,
        } => {
            let report = import_user_font(&source, name.as_deref(), replace)?;
            if output.is_json() {
                output.success("font.import", &report)
            } else {
                println!(
                    "imported font {} -> {} ({} face(s), {} family(ies), {} bytes{})",
                    report.filename,
                    report.destination,
                    report.faces,
                    report.family_count,
                    report.bytes,
                    if report.replaced { ", replaced" } else { "" }
                );
                Ok(())
            }
        }
        FontCommand::Remove { name } => {
            let report = remove_user_font(&name)?;
            if output.is_json() {
                output.success("font.remove", &report)
            } else {
                println!("removed font {} from {}", report.filename, report.path);
                Ok(())
            }
        }
    }
}

enum TextBoxArg {
    Auto,
    Fixed(ninocut_core::Vec2),
}

fn parse_text_box_arg(value: &str) -> Result<TextBoxArg, ErrorInfo> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Ok(TextBoxArg::Auto);
    }
    let size = crate::parse_vec2(trimmed, "box size")?;
    if !(size.x > 0.0 && size.y > 0.0) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "box size must be auto or W,H with positive finite numbers",
        ));
    }
    Ok(TextBoxArg::Fixed(size))
}

fn dispatch_text(command: TextCommand, output: Output) -> Result<(), ErrorInfo> {
    match command {
        TextCommand::Measure {
            content,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            letter_spacing,
            align,
            max_width,
            box_size,
            anchor,
            anchor_mode,
        } => {
            let align = match align.as_str() {
                "left" => ninocut_text::TextAlign::Left,
                "center" => ninocut_text::TextAlign::Center,
                "right" => ninocut_text::TextAlign::Right,
                "justify" => ninocut_text::TextAlign::Justify,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "unknown text alignment `{other}`; use left, center, right, or justify"
                        ),
                    ));
                }
            };
            let box_arg = parse_text_box_arg(&box_size)?;
            let anchor = crate::parse_vec2(&anchor, "anchor")?;
            let anchor_mode = anchor_mode.as_str();
            if !matches!(anchor_mode, "legacy" | "pivot") {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown anchor mode `{anchor_mode}`; use legacy or pivot"),
                ));
            }
            let font_style = match font_style.as_str() {
                "normal" => ninocut_text::FontStyle::Normal,
                "italic" => ninocut_text::FontStyle::Italic,
                "oblique" => ninocut_text::FontStyle::Oblique,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "unknown font style `{other}`; use normal, italic, or oblique"
                        ),
                    ));
                }
            };
            let mut style = ninocut_text::TextStyle::new(font_family.clone(), font_size);
            style.weight = ninocut_text::FontWeight::new(font_weight);
            style.style = font_style;
            style.line_height = line_height;
            style.letter_spacing = letter_spacing;
            style.align = align;
            style.max_width = max_width;
            if let TextBoxArg::Fixed(size) = &box_arg {
                if style.max_width.is_none() {
                    style.max_width = Some(size.x);
                }
            }
            style.validate().map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("text measure: {error}"),
                )
            })?;
            let (book, _status) = load_fonts_result()?;
            let mut renderer = ninocut_text::TextRenderer::new(book);
            let layout = renderer.layout(&content, &style).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("text measure: {error}"),
                )
            })?;
            let (box_mode, box_width, box_height) = match &box_arg {
                TextBoxArg::Fixed(size) => ("fixed", size.x, size.y),
                TextBoxArg::Auto => {
                    if content.is_empty() {
                        ("auto", 0.0, 0.0)
                    } else {
                        let ceil_min_one = |value: f32| {
                            if value.is_finite() {
                                value.ceil().max(1.0)
                            } else {
                                1.0
                            }
                        };
                        let measured_width = style.max_width.unwrap_or(layout.width);
                        ("auto", ceil_min_one(measured_width), ceil_min_one(layout.height))
                    }
                }
            };
            let clipped_line_count = match &box_arg {
                TextBoxArg::Fixed(_) => layout.clipped_line_count(box_height as f32),
                TextBoxArg::Auto => 0,
            };
            let mut warnings = layout.warnings.clone();
            if clipped_line_count > 0 {
                warnings.push(ninocut_text::TextWarning::Clipped {
                    hidden_lines: clipped_line_count,
                });
            }
            let warnings_json = serde_json::to_value(&warnings).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize text warnings: {error}"),
                )
            })?;
            let layout_warnings_json =
                serde_json::to_value(&layout.warnings).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialize layout warnings: {error}"),
                    )
                })?;
            let lines_json = serde_json::to_value(&layout.lines).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize text lines: {error}"),
                )
            })?;
            let (local_x, local_y) = match anchor_mode {
                "legacy" => (
                    -2.0 * anchor.x * box_width,
                    -2.0 * anchor.y * box_height,
                ),
                "pivot" => (-anchor.x * box_width, -anchor.y * box_height),
                _ => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("unknown anchor mode `{anchor_mode}`; use legacy or pivot"),
                    ));
                }
            };
            let local_bounds = ninocut_core::Rect::new(local_x, local_y, box_width, box_height);
            let payload = serde_json::json!({
                "content": content,
                "font_family": font_family,
                "font_style": font_style.as_str(),
                "box": {
                    "mode": box_mode,
                    "width": box_width,
                    "height": box_height,
                    "measured_width": layout.width,
                    "measured_height": layout.height,
                },
                "layout": {
                    "width": layout.width,
                    "height": layout.height,
                    "line_count": layout.line_count(),
                    "lines": &lines_json,
                    "warnings": &layout_warnings_json,
                },
                "warnings": &warnings_json,
                "clipped_line_count": clipped_line_count,
                "clipped": clipped_line_count > 0,
                "anchor_mode": anchor_mode,
                "anchor": [anchor.x, anchor.y],
                "local_bounds": &local_bounds,
            });
            if output.is_json() {
                output.success("text.measure", &payload)
            } else {
                println!(
                    "text: {} line(s), layout {:.2}x{:.2}, {} box {:.2}x{:.2}, clipped={} line(s), warnings={}, local_bounds=({:.2},{:.2},{:.2},{:.2})",
                    layout.line_count(),
                    layout.width,
                    layout.height,
                    box_mode,
                    box_width,
                    box_height,
                    clipped_line_count,
                    warnings_json.as_array().map_or(0, Vec::len),
                    local_x,
                    local_y,
                    box_width,
                    box_height
                );
                Ok(())
            }
        }
    }
}

fn fonts_override_dir() -> Option<PathBuf> {
    std::env::var_os("NINOCUT_FONTS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn user_fonts_dir() -> PathBuf {
    std::env::var_os("NINOCUT_USER_FONTS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("config").join("fonts"))
}

const MAX_USER_FONT_BYTES: u64 = 64 * 1024 * 1024;
const SUPPORTED_FONT_EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc"];
const SUPPORTED_FONT_FORMAT_LIST: &str = ".ttf, .otf, .ttc, and .otc";
static FONT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn supported_font_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| SUPPORTED_FONT_EXTENSIONS.contains(&extension.as_str()))
}

fn is_supported_font_path(path: &Path) -> bool {
    supported_font_extension(path).is_some()
}

fn validate_font_extension(file_name: &str, label: &str) -> Result<String, ErrorInfo> {
    let extension = Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let Some(extension) = extension else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} `{file_name}` has no file extension; supported font formats are {SUPPORTED_FONT_FORMAT_LIST}"
            ),
        ));
    };
    if !SUPPORTED_FONT_EXTENSIONS.contains(&extension.as_str()) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{label} `{file_name}` has unsupported font format extension `.{extension}`; supported font formats are {SUPPORTED_FONT_FORMAT_LIST}"
            ),
        ));
    }
    Ok(extension)
}

fn validate_safe_font_basename(value: &str, label: &str) -> Result<String, ErrorInfo> {
    let name = value.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
        || name
            .chars()
            .any(|character| matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid {label} `{value}`: use a safe basename with no path separators, traversal, or reserved characters"
            ),
        ));
    }
    Ok(name.to_owned())
}

fn validate_user_font_filename(value: &str, label: &str) -> Result<String, ErrorInfo> {
    let name = validate_safe_font_basename(value, label)?;
    validate_font_extension(&name, label)?;
    Ok(name)
}

fn sanitize_source_font_filename(source: &Path) -> Result<String, ErrorInfo> {
    let raw = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("font source has no portable file name: {}", source.display()),
            )
        })?;
    let extension = validate_font_extension(raw, "font source")?;
    let stem = Path::new(raw)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("font");
    let mut sanitized = String::new();
    for character in stem.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
            sanitized.push(character);
        } else {
            sanitized.push('-');
        }
    }
    let sanitized =
        sanitized.trim_matches(|character| character == '.' || character == '-' || character == '_');
    let stem = if sanitized.is_empty() { "font" } else { sanitized };
    let candidate = format!("{stem}.{extension}");
    validate_user_font_filename(&candidate, "font file name")
}

fn sha256_font_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[derive(Debug, Clone)]
struct UserFontsSummary {
    path: String,
    files: usize,
    faces: usize,
    families: Vec<String>,
}

impl UserFontsSummary {
    fn empty(path: String) -> Self {
        Self {
            path,
            files: 0,
            faces: 0,
            families: Vec::new(),
        }
    }
}

fn write_user_font_atomically(destination: &Path, bytes: &[u8]) -> Result<(), ErrorInfo> {
    let parent = destination.parent().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "user font destination has no parent directory",
        )
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| ErrorInfo::io("create user fonts directory", error))?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("font");
    for _ in 0..16 {
        let counter = FONT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(".{name}.tmp-{}-{counter}", std::process::id()));
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(ErrorInfo::io("create temporary user font file", error)),
        };
        let written = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temporary, destination)
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(ErrorInfo::io("write user font file", error));
        }
        return Ok(());
    }
    Err(ErrorInfo::new(
        ErrorCode::Io,
        "could not allocate a temporary user font file",
    ))
}

fn import_user_font(
    source: &Path,
    name: Option<&str>,
    replace: bool,
) -> Result<FontImportReport, ErrorInfo> {
    let metadata = std::fs::symlink_metadata(source).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("font source does not exist: {}", source.display()),
            )
        } else {
            ErrorInfo::io("read font source metadata", error)
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "font source must not be a symbolic link: {}; pass the real font file path",
                source.display()
            ),
        ));
    }
    if !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("font source is not a regular file: {}", source.display()),
        ));
    }
    let source_name = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("font source has no portable file name: {}", source.display()),
            )
        })?;
    validate_font_extension(source_name, "font source")?;
    if metadata.len() > MAX_USER_FONT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "font source {} exceeds the 64 MiB user font size limit",
                source.display()
            ),
        ));
    }
    let bytes = std::fs::read(source).map_err(|error| ErrorInfo::io("read font source", error))?;
    if bytes.len() as u64 > MAX_USER_FONT_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "font source {} exceeds the 64 MiB user font size limit",
                source.display()
            ),
        ));
    }
    let mut probe = ninocut_text::FontBook::empty();
    let loaded = probe
        .load_bytes(&source.display().to_string(), bytes.clone())
        .map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "font source {} is not a valid font: {error}",
                    source.display()
                ),
            )
        })?;
    if loaded.faces == 0 || loaded.families.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "font source {} contains no usable faces or family names",
                source.display()
            ),
        ));
    }
    let filename = match name {
        Some(value) => validate_user_font_filename(value, "font name")?,
        None => sanitize_source_font_filename(source)?,
    };
    let user_dir = user_fonts_dir();
    let destination = user_dir.join(&filename);
    let destination_metadata = match std::fs::symlink_metadata(&destination) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(ErrorInfo::io("inspect user font destination", error)),
    };
    let mut replaced = false;
    if let Some(metadata) = destination_metadata {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "user font destination is not a regular file: {}",
                    destination.display()
                ),
            ));
        }
        if !replace {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "user font `{filename}` already exists at {}; pass --replace to overwrite it",
                    destination.display()
                ),
            ));
        }
        replaced = true;
    }
    let byte_count = bytes.len();
    write_user_font_atomically(&destination, &bytes)?;
    let family_count = loaded.families.len();
    Ok(FontImportReport {
        source: source.display().to_string(),
        destination: destination.display().to_string(),
        filename,
        replaced,
        faces: loaded.faces,
        families: loaded.families,
        family_count,
        bytes: byte_count,
        user_fonts: user_dir.display().to_string(),
    })
}

fn resolve_remove_font_filename(user_dir: &Path, name: &str) -> Result<String, ErrorInfo> {
    let base = validate_safe_font_basename(name, "font name")?;
    let has_extension = Path::new(&base).extension().is_some();
    if has_extension {
        validate_font_extension(&base, "font name")?;
        return Ok(base);
    }
    let entries = std::fs::read_dir(user_dir).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "user font `{base}` was not found in {}",
                    user_dir.display()
                ),
            )
        } else {
            ErrorInfo::io("read user fonts directory", error)
        }
    })?;
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ErrorInfo::io("read user fonts directory", error))?;
        let path = entry.path();
        if !path.is_file() || !is_supported_font_path(&path) {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        if stem.eq_ignore_ascii_case(&base) {
            matches.push(file_name.to_owned());
        }
    }
    matches.sort();
    match matches.len() {
        0 => Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!(
                "user font `{base}` was not found in {}",
                user_dir.display()
            ),
        )),
        1 => Ok(matches.remove(0)),
        _ => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "user font name `{base}` is ambiguous; matches {}; include the extension",
                matches.join(", ")
            ),
        )),
    }
}

fn remove_user_font(name: &str) -> Result<FontRemoveReport, ErrorInfo> {
    let user_dir = user_fonts_dir();
    let filename = resolve_remove_font_filename(&user_dir, name)?;
    let path = user_dir.join(&filename);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "user font `{filename}` was not found in {}",
                    user_dir.display()
                ),
            ));
        }
        Err(error) => return Err(ErrorInfo::io("inspect user font file", error)),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("user font is not a regular file: {}", path.display()),
        ));
    }
    std::fs::remove_file(&path).map_err(|error| ErrorInfo::io("remove user font file", error))?;
    Ok(FontRemoveReport {
        filename,
        removed: true,
        path: path.display().to_string(),
    })
}

fn load_font_dir_dedup(
    book: &mut ninocut_text::FontBook,
    directory: &Path,
    loaded_by_hash: &mut std::collections::HashMap<String, ninocut_text::LoadedFaces>,
) -> Result<ninocut_text::FontLoadReport, String> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        format!(
            "reading font directory {}: {error}",
            directory.display()
        )
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "reading font directory {}: {error}",
                directory.display()
            )
        })?;
        let path = entry.path();
        if path.is_file() && is_supported_font_path(&path) {
            paths.push(path);
        }
    }
    paths.sort();
    let mut files = 0usize;
    let mut faces = 0usize;
    let mut families = BTreeSet::new();
    for path in paths {
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("reading font file {}: {error}", path.display()))?;
        let digest = sha256_font_bytes(&bytes);
        let loaded = if let Some(cached) = loaded_by_hash.get(&digest) {
            cached.clone()
        } else {
            let label = path.display().to_string();
            let loaded = book
                .load_bytes(&label, bytes)
                .map_err(|error| error.to_string())?;
            loaded_by_hash.insert(digest, loaded.clone());
            loaded
        };
        files += 1;
        faces += loaded.faces;
        families.extend(loaded.families);
    }
    Ok(ninocut_text::FontLoadReport {
        files,
        faces,
        families: families.into_iter().collect(),
    })
}

fn load_embedded_fallback_dedup(
    book: &mut ninocut_text::FontBook,
    loaded_by_hash: &mut std::collections::HashMap<String, ninocut_text::LoadedFaces>,
) -> Result<(), ErrorInfo> {
    let bytes = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec();
    let digest = sha256_font_bytes(&bytes);
    if loaded_by_hash.contains_key(&digest) {
        return Ok(());
    }
    let loaded = book
        .load_bytes(EMBEDDED_FONT_LABEL, bytes)
        .map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("embedded Noto Sans fallback font could not be loaded: {error}"),
            )
        })?;
    loaded_by_hash.insert(digest, loaded);
    Ok(())
}

const EMBEDDED_FONT_LABEL: &str = "embedded:NotoSans-Regular.ttf";

fn load_embedded_fallback(book: &mut ninocut_text::FontBook) -> Result<(), ErrorInfo> {
    book.load_bytes(
        EMBEDDED_FONT_LABEL,
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
    )
    .map(|_| ())
    .map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("embedded Noto Sans fallback font could not be loaded: {error}"),
        )
    })
}

fn font_status_from_book(
    book: &ninocut_text::FontBook,
    source: &str,
    override_display: Option<String>,
    user_fonts: &UserFontsSummary,
    sources: Vec<String>,
) -> FontStatus {
    let faces = book.face_count();
    let family_names = book.families();
    let families = family_names.len();
    FontStatus {
        source: source.to_string(),
        faces,
        face_count: faces,
        families,
        family_count: families,
        family_names,
        ninocut_fonts: override_display,
        user_fonts: user_fonts.path.clone(),
        user_fonts_count: user_fonts.files,
        user_font_faces: user_fonts.faces,
        user_font_family_count: user_fonts.families.len(),
        user_font_families: user_fonts.families.clone(),
        sources,
        error: None,
    }
}

fn load_fonts_result() -> Result<(ninocut_text::FontBook, FontStatus), ErrorInfo> {
    let user_dir = user_fonts_dir();
    let user_display = user_dir.display().to_string();
    if let Some(directory) = fonts_override_dir() {
        let display = directory.display().to_string();
        if !directory.is_dir() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS must point to an existing font directory: {}",
                    directory.display()
                ),
            ));
        }
        let mut book = ninocut_text::FontBook::empty();
        let report = book.load_dir(&directory).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS directory {} could not be loaded: {error}",
                    directory.display()
                ),
            )
        })?;
        if report.faces == 0 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS directory {} contains no font files or faces",
                    directory.display()
                ),
            ));
        }
        load_embedded_fallback(&mut book)?;
        let user_fonts = UserFontsSummary::empty(user_display);
        let status = font_status_from_book(
            &book,
            "NINOCUT_FONTS",
            Some(display.clone()),
            &user_fonts,
            vec![display, EMBEDDED_FONT_LABEL.to_string()],
        );
        return Ok((book, status));
    }

    let mut book = ninocut_text::FontBook::new_system();
    let mut sources = vec!["system".to_string()];
    let mut loaded_by_hash = std::collections::HashMap::new();
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let mut candidates = Vec::new();
    if let Some(directory) = executable_dir {
        candidates.push(directory.join("fonts"));
        if let Some(root) = directory.parent() {
            candidates.push(
                root.join("app")
                    .join(env!("CARGO_PKG_VERSION"))
                    .join("fonts"),
            );
        }
    }
    if let Ok(directory) = std::env::current_dir() {
        candidates.push(directory.join("assets").join("fonts"));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("fonts"),
    );
    for directory in candidates {
        if !directory.is_dir() {
            continue;
        }
        match load_font_dir_dedup(&mut book, &directory, &mut loaded_by_hash) {
            Ok(report) if report.faces > 0 => {
                sources.push(directory.display().to_string());
            }
            _ => {}
        }
    }
    load_embedded_fallback_dedup(&mut book, &mut loaded_by_hash)?;
    sources.push(EMBEDDED_FONT_LABEL.to_string());
    let mut user_fonts = UserFontsSummary::empty(user_display);
    match std::fs::symlink_metadata(&user_dir) {
        Ok(metadata) if metadata.is_dir() => {
            let report = load_font_dir_dedup(&mut book, &user_dir, &mut loaded_by_hash)
                .map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "user fonts directory {} could not be loaded: {error}",
                            user_dir.display()
                        ),
                    )
                })?;
            user_fonts.files = report.files;
            user_fonts.faces = report.faces;
            user_fonts.families = report.families;
            if report.files > 0 {
                sources.push(user_dir.display().to_string());
            }
        }
        Ok(_) => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "user fonts path is not a directory: {}",
                    user_dir.display()
                ),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("inspect user fonts directory", error)),
    }
    let status = font_status_from_book(
        &book,
        "system+bundled",
        None,
        &user_fonts,
        sources,
    );
    Ok((book, status))
}

fn lightweight_font_status_result() -> Result<FontStatus, ErrorInfo> {
    let user_dir = user_fonts_dir();
    let user_display = user_dir.display().to_string();
    if let Some(directory) = fonts_override_dir() {
        let display = directory.display().to_string();
        if !directory.is_dir() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS must point to an existing font directory: {}",
                    directory.display()
                ),
            ));
        }
        let entries = std::fs::read_dir(&directory).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS directory {} could not be loaded: reading font directory {}: {error}",
                    directory.display(),
                    directory.display()
                ),
            )
        })?;
        let mut has_font_file = false;
        for entry in entries {
            let entry = entry.map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "NINOCUT_FONTS directory {} could not be loaded: reading font directory {}: {error}",
                        directory.display(),
                        directory.display()
                    ),
                )
            })?;
            let path = entry.path();
            if path.is_file() {
                let extension = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(extension.as_str(), "ttf" | "otf" | "ttc" | "otc") {
                    has_font_file = true;
                    break;
                }
            }
        }
        if !has_font_file {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "NINOCUT_FONTS directory {} contains no font files or faces",
                    directory.display()
                ),
            ));
        }
        return Ok(FontStatus {
            source: "NINOCUT_FONTS".to_string(),
            faces: 0,
            face_count: 0,
            families: 0,
            family_count: 0,
            family_names: Vec::new(),
            ninocut_fonts: Some(display),
            user_fonts: user_display,
            user_fonts_count: 0,
            user_font_faces: 0,
            user_font_family_count: 0,
            user_font_families: Vec::new(),
            sources: Vec::new(),
            error: None,
        });
    }
    match std::fs::symlink_metadata(&user_dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("user fonts path is not a directory: {}", user_dir.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(ErrorInfo::io("inspect user fonts directory", error)),
    }
    Ok(FontStatus {
        source: "system+bundled".to_string(),
        faces: 0,
        face_count: 0,
        families: 0,
        family_count: 0,
        family_names: Vec::new(),
        ninocut_fonts: None,
        user_fonts: user_display,
        user_fonts_count: 0,
        user_font_faces: 0,
        user_font_family_count: 0,
        user_font_families: Vec::new(),
        sources: Vec::new(),
        error: None,
    })
}

fn font_status() -> FontStatus {
    match load_fonts_result() {
        Ok((_, status)) => status,
        Err(error) => {
            let override_dir = fonts_override_dir();
            let source = if override_dir.is_some() {
                "NINOCUT_FONTS"
            } else {
                "system+bundled"
            };
            FontStatus {
                source: source.to_string(),
                faces: 0,
                face_count: 0,
                families: 0,
                family_count: 0,
                family_names: Vec::new(),
                ninocut_fonts: override_dir.map(|path| path.display().to_string()),
                user_fonts: user_fonts_dir().display().to_string(),
                user_fonts_count: 0,
                user_font_faces: 0,
                user_font_family_count: 0,
                user_font_families: Vec::new(),
                sources: Vec::new(),
                error: Some(error.message),
            }
        }
    }
}

fn bundled_font_book() -> Result<ninocut_text::FontBook, ErrorInfo> {
    Ok(load_fonts_result()?.0)
}

fn select_renderer(backend: &str) -> Result<SceneRenderer, ErrorInfo> {
    let fonts = bundled_font_book()?;
    match backend.trim().to_ascii_lowercase().as_str() {
        "auto" => SceneRenderer::auto_with_font_book(fonts),
        "cpu" => SceneRenderer::with_font_book(Backend::Cpu, fonts),
        "gpu" => SceneRenderer::with_font_book(Backend::Gpu, fonts),
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("unknown render backend `{other}`; use auto, cpu, or gpu"),
            ));
        }
    }
    .map_err(engine_error)
}


#[derive(Debug, Serialize, Deserialize)]
struct CheckpointDocument {
    schema: String,
    id: String,
    label: String,
    created: u64,
    snapshot: SceneSnapshot,
}

const CHECKPOINT_SCHEMA: &str = "ninocut.checkpoint/v1";
pub(crate) const MAX_CHECKPOINT_JSON_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_CHECKPOINT_FILES: usize = 500;
pub(crate) const MAX_CHECKPOINT_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

pub(crate) struct CheckpointListing {
    pub(crate) entries: Vec<serde_json::Value>,
    pub(crate) total_count: usize,
    pub(crate) truncated: bool,
}

struct CheckpointTarget {
    project_file: PathBuf,
    project: Option<Project>,
    scene: Scene,
}

fn dispatch_checkpoint(
    command: CheckpointCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let target = load_checkpoint_target(session_id)?;
    let directory = target
        .project_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("checkpoints");
    match command {
        CheckpointCommand::Create { label } => {
            std::fs::create_dir_all(&directory)
                .map_err(|error| ErrorInfo::io("create checkpoint directory", error))?;
            let snapshot = target.scene.snapshot().map_err(scene_error)?;
            let created = unix_secs();
            let label = label.unwrap_or_else(|| "checkpoint".to_string());
            let id = allocate_checkpoint_id(&directory, created);
            let document = CheckpointDocument {
                schema: CHECKPOINT_SCHEMA.to_string(),
                id: id.clone(),
                label: label.clone(),
                created,
                snapshot,
            };
            let raw = serde_json::to_string_pretty(&document).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize checkpoint: {error}"))
            })?;
            let path = directory.join(format!("{id}.json"));
            std::fs::write(&path, raw)
                .map_err(|error| ErrorInfo::io("write checkpoint", error))?;
            let payload = serde_json::json!({
                "id": id,
                "label": label,
                "created": created,
                "path": path.display().to_string(),
                "scene_hash": document.snapshot.scene().content_hash_hex().map_err(scene_error)?,
                "nodes": document.snapshot.scene().node_count(),
            });
            if output.is_json() {
                output.success("checkpoint.create", &payload)
            } else {
                println!("created checkpoint {} ({}) at {}", id, label, path.display());
                Ok(())
            }
        }
        CheckpointCommand::List => {
            let listing = list_checkpoints(&directory)?;
            let checkpoints = listing.entries;
            if output.is_json() {
                output.success("checkpoint.list", &checkpoints)
            } else if checkpoints.is_empty() {
                println!("no checkpoints in {}", directory.display());
                Ok(())
            } else {
                for checkpoint in &checkpoints {
                    println!(
                        "{:<28} {:<20} nodes={} hash={}",
                        checkpoint["id"].as_str().unwrap_or("?"),
                        checkpoint["label"].as_str().unwrap_or("?"),
                        checkpoint["nodes"].as_u64().unwrap_or(0),
                        checkpoint["scene_hash"].as_str().unwrap_or("?")
                    );
                }
                Ok(())
            }
        }
        CheckpointCommand::Restore { id } => {
            let document = find_checkpoint(&directory, &id)?;
            let scene = document.snapshot.restore().map_err(scene_error)?;
            if let Some(mut project) = target.project {
                project.scene = scene;
                project.save(&target.project_file).map_err(engine_error)?;
            } else {
                let raw = scene.to_json_pretty().map_err(scene_error)?;
                session::write_atomic(&target.project_file, raw.as_bytes())?;
            }
            session::notify_project_changed(session_required(session_id)?)?;
            let payload = serde_json::json!({
                "id": id,
                "label": document.label,
                "restored": true,
                "nodes": document.snapshot.scene().node_count(),
                "project": target.project_file.display().to_string(),
            });
            if output.is_json() {
                output.success("checkpoint.restore", &payload)
            } else {
                println!("restored checkpoint {}", id);
                Ok(())
            }
        }
        CheckpointCommand::Compare { a, b } => {
            let left = find_checkpoint(&directory, &a)?;
            let right = find_checkpoint(&directory, &b)?;
            let left_hash = left.snapshot.scene().content_hash_hex().map_err(scene_error)?;
            let right_hash = right.snapshot.scene().content_hash_hex().map_err(scene_error)?;
            let payload = serde_json::json!({
                "a": {"id": a, "label": left.label, "hash": left_hash, "nodes": left.snapshot.scene().node_count()},
                "b": {"id": b, "label": right.label, "hash": right_hash, "nodes": right.snapshot.scene().node_count()},
                "equal": left_hash == right_hash,
            });
            if output.is_json() {
                output.success("checkpoint.compare", &payload)
            } else {
                println!(
                    "checkpoints {} and {} are {}",
                    a,
                    b,
                    if left_hash == right_hash {
                        "identical"
                    } else {
                        "different"
                    }
                );
                Ok(())
            }
        }
    }
}

fn load_checkpoint_target(session_id: Option<&str>) -> Result<CheckpointTarget, ErrorInfo> {
    let project_file = resolve_project_path(None, session_id)?;
    let raw = std::fs::read_to_string(&project_file)
        .map_err(|error| ErrorInfo::io("read project or scene", error))?;
    let value: serde_json::Value = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid project JSON: {error}"),
        )
    })?;
    let schema = value
        .get("schema")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if schema == PROJECT_SCHEMA {
        let project = Project::from_json(&raw).map_err(engine_error)?;
        let scene = project.scene.clone();
        Ok(CheckpointTarget {
            project_file,
            project: Some(project),
            scene,
        })
    } else {
        let scene = Scene::from_json(&raw).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid scene: {error}"),
            )
        })?;
        Ok(CheckpointTarget {
            project_file,
            project: None,
            scene,
        })
    }
}

fn list_checkpoints(directory: &Path) -> Result<CheckpointListing, ErrorInfo> {
    let mut checkpoints = Vec::new();
    if !directory.is_dir() {
        return Ok(CheckpointListing {
            entries: checkpoints,
            total_count: 0,
            truncated: false,
        });
    }
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(directory)
        .map_err(|error| ErrorInfo::io("read checkpoint directory", error))?
    {
        let entry = entry.map_err(|error| ErrorInfo::io("read checkpoint entry", error))?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    let total_count = paths.len();
    let mut truncated = false;
    let mut remaining_budget = MAX_CHECKPOINT_TOTAL_BYTES;
    for path in paths {
        if checkpoints.len() >= MAX_CHECKPOINT_FILES {
            truncated = true;
            break;
        }
        let metadata = std::fs::metadata(&path)
            .map_err(|error| ErrorInfo::io("read checkpoint metadata", error))?;
        if metadata.len() > MAX_CHECKPOINT_JSON_BYTES {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "checkpoint file is larger than {MAX_CHECKPOINT_JSON_BYTES} bytes: {}",
                    path.display()
                ),
            ));
        }
        if metadata.len() > remaining_budget {
            truncated = true;
            break;
        }
        remaining_budget -= metadata.len();
        let document = read_checkpoint(&path)?;
        checkpoints.push(serde_json::json!({
            "id": document.id,
            "label": document.label,
            "created": document.created,
            "scene_hash": document.snapshot.scene().content_hash_hex().map_err(scene_error)?,
            "nodes": document.snapshot.scene().node_count(),
            "path": path.display().to_string(),
        }));
    }
    checkpoints.sort_by(|left, right| {
        right["created"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&left["created"].as_u64().unwrap_or(0))
            .then_with(|| {
                left["id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(right["id"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                left["path"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(right["path"].as_str().unwrap_or(""))
            })
    });
    Ok(CheckpointListing {
        entries: checkpoints,
        total_count,
        truncated,
    })
}

fn scene_hash_after_validation(scene: &Scene) -> Result<String, ErrorInfo> {
    let bytes = serde_json::to_vec(scene).map_err(|error| {
        scene_error(ninocut_scene::SceneError::Serialization {
            message: error.to_string(),
        })
    })?;
    Ok(ninocut_scene::ContentHash::of(&bytes).to_hex())
}

pub(crate) struct CheckpointSummaryListing {
    pub(crate) count: usize,
    pub(crate) total_count: usize,
    pub(crate) truncated: bool,
    pub(crate) latest: Option<serde_json::Value>,
}

/// Scan checkpoints with the same caps and validation as `list_checkpoints`,
/// but compute the scene content hash only for the latest entry.
pub(crate) fn summarize_checkpoints(
    directory: &Path,
) -> Result<CheckpointSummaryListing, ErrorInfo> {
    if !directory.is_dir() {
        return Ok(CheckpointSummaryListing {
            count: 0,
            total_count: 0,
            truncated: false,
            latest: None,
        });
    }
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(directory)
        .map_err(|error| ErrorInfo::io("read checkpoint directory", error))?
    {
        let entry = entry.map_err(|error| ErrorInfo::io("read checkpoint entry", error))?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        paths.push(path);
    }
    paths.sort();
    let total_count = paths.len();
    let mut truncated = false;
    let mut remaining_budget = MAX_CHECKPOINT_TOTAL_BYTES;
    let mut count = 0usize;
    let mut best_key: Option<(std::cmp::Reverse<u64>, String, String)> = None;
    let mut best_document: Option<CheckpointDocument> = None;
    for path in paths {
        if count >= MAX_CHECKPOINT_FILES {
            truncated = true;
            break;
        }
        let metadata = std::fs::metadata(&path)
            .map_err(|error| ErrorInfo::io("read checkpoint metadata", error))?;
        if metadata.len() > MAX_CHECKPOINT_JSON_BYTES {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "checkpoint file is larger than {MAX_CHECKPOINT_JSON_BYTES} bytes: {}",
                    path.display()
                ),
            ));
        }
        if metadata.len() > remaining_budget {
            truncated = true;
            break;
        }
        remaining_budget -= metadata.len();
        let document = read_checkpoint(&path)?;
        document.snapshot.scene().validate().map_err(scene_error)?;
        count += 1;
        let key = (
            std::cmp::Reverse(document.created),
            document.id.clone(),
            path.display().to_string(),
        );
        let is_better = match &best_key {
            Some(existing) => key < *existing,
            None => true,
        };
        if is_better {
            best_key = Some(key);
            best_document = Some(document);
        }
    }
    // Hash the retained latest scene without re-reading or re-validating it;
    // every checkpoint was already validated once in the pass above.
    let latest = if let Some(document) = best_document {
        let scene = document.snapshot.scene();
        let scene_hash = scene_hash_after_validation(scene)?;
        Some(serde_json::json!({
            "id": document.id,
            "label": document.label,
            "scene_hash": scene_hash,
            "nodes": scene.node_count(),
        }))
    } else {
        None
    };
    Ok(CheckpointSummaryListing {
        count,
        total_count,
        truncated,
        latest,
    })
}

fn find_checkpoint(directory: &Path, id: &str) -> Result<CheckpointDocument, ErrorInfo> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "invalid checkpoint id",
        ));
    }
    let path = directory.join(format!("{id}.json"));
    if !path.is_file() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("checkpoint `{id}` does not exist"),
        ));
    }
    read_checkpoint(&path)
}

fn read_checkpoint(path: &Path) -> Result<CheckpointDocument, ErrorInfo> {
    let bytes = editor::common::read_bounded_file_bytes(
        path,
        "checkpoint file",
        MAX_CHECKPOINT_JSON_BYTES,
    )?;
    let raw = String::from_utf8(bytes).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("checkpoint is not valid UTF-8: {}", path.display()),
        )
    })?;
    let document: CheckpointDocument = serde_json::from_str(&raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid checkpoint {}: {error}", path.display()),
        )
    })?;
    if document.schema != CHECKPOINT_SCHEMA {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unsupported checkpoint schema `{}`", document.schema),
        ));
    }
    Ok(document)
}

fn allocate_checkpoint_id(directory: &Path, created: u64) -> String {
    let base = format!("checkpoint-{created}");
    if !directory.join(format!("{base}.json")).exists() {
        return base;
    }
    for suffix in 2..1000 {
        let candidate = format!("{base}-{suffix}");
        if !directory.join(format!("{candidate}.json")).exists() {
            return candidate;
        }
    }
    format!("{base}-{}", unix_secs())
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}
const BUNDLED_ASSETS: &[(&str, &[u8])] = &[
    (
        "fonts/NotoSans-Regular.ttf",
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    ),
    ("fonts/OFL.txt", include_bytes!("../../../assets/fonts/OFL.txt")),
    (
        "fonts/README.md",
        include_bytes!("../../../assets/fonts/README.md"),
    ),
    (
        "schemas/scene.schema.json",
        include_bytes!("../../../schemas/scene.schema.json"),
    ),
    (
        "schemas/project.schema.json",
        include_bytes!("../../../schemas/project.schema.json"),
    ),
    (
        "schemas/checkpoint.schema.json",
        include_bytes!("../../../schemas/checkpoint.schema.json"),
    ),
    (
        "schemas/plugin-manifest.schema.json",
        include_bytes!("../../../schemas/plugin-manifest.schema.json"),
    ),
    (
        "schemas/plugin-suite.schema.json",
        include_bytes!("../../../schemas/plugin-suite.schema.json"),
    ),
    (
        "schemas/plugin-marketplace-index.schema.json",
        include_bytes!("../../../schemas/plugin-marketplace-index.schema.json"),
    ),
    (
        "schemas/inspection-report.schema.json",
        include_bytes!("../../../schemas/inspection-report.schema.json"),
    ),
    (
        "schemas/feedback.schema.json",
        include_bytes!("../../../schemas/feedback.schema.json"),
    ),
    (
        "schemas/html-frame-export.schema.json",
        include_bytes!("../../../schemas/html-frame-export.schema.json"),
    ),
    (
        "schemas/cli-envelope.schema.json",
        include_bytes!("../../../schemas/cli-envelope.schema.json"),
    ),
    (
        "skills/video-creation/SKILL.md",
        include_bytes!("../../../skills/video-creation/SKILL.md"),
    ),
    (
        "skills/rendering/SKILL.md",
        include_bytes!("../../../skills/rendering/SKILL.md"),
    ),
    (
        "skills/html-scenes/SKILL.md",
        include_bytes!("../../../skills/html-scenes/SKILL.md"),
    ),
    (
        "skills/motion-graphics/SKILL.md",
        include_bytes!("../../../skills/motion-graphics/SKILL.md"),
    ),
    (
        "skills/3d-scenes/SKILL.md",
        include_bytes!("../../../skills/3d-scenes/SKILL.md"),
    ),
    (
        "skills/visual-inspection/SKILL.md",
        include_bytes!("../../../skills/visual-inspection/SKILL.md"),
    ),
    (
        "skills/plugin-usage/SKILL.md",
        include_bytes!("../../../skills/plugin-usage/SKILL.md"),
    ),
    (
        "skills/editor-cli/SKILL.md",
        include_bytes!("../../../skills/editor-cli/SKILL.md"),
    ),
];

#[derive(Debug, Serialize)]
struct SkillExtractionReport {
    dir: String,
    written: usize,
    skills: Vec<String>,
    files: Vec<String>,
}

fn write_skills_to_dir(directory: &Path) -> Result<SkillExtractionReport, ErrorInfo> {
    if directory.as_os_str().is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--get-skills requires a non-empty --dir <PATH>",
        ));
    }
    std::fs::create_dir_all(directory)
        .map_err(|error| ErrorInfo::io("create skills directory", error))?;
    let mut written = 0usize;
    let mut files = Vec::new();
    let mut skills = BTreeSet::new();
    for (relative, bytes) in BUNDLED_ASSETS {
        let Some(skill_relative) = relative.strip_prefix("skills/") else {
            continue;
        };
        let destination = directory.join(skill_relative);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ErrorInfo::io("create skill directory", error))?;
        }
        std::fs::write(&destination, bytes)
            .map_err(|error| ErrorInfo::io("write skill file", error))?;
        if let Some((skill, _)) = skill_relative.split_once('/') {
            skills.insert(skill.to_string());
        }
        files.push(skill_relative.to_string());
        written += 1;
    }
    let readme = include_bytes!("../../../skills/README.md");
    std::fs::write(directory.join("README.md"), readme)
        .map_err(|error| ErrorInfo::io("write skills README", error))?;
    files.push("README.md".to_string());
    written += 1;
    let plugins_root = plugin_root();
    if plugins_root.join(ninocut_plugins::PLUGINS_DIR).is_dir() {
        let registry = PluginRegistry::new(plugins_root).map_err(plugin_error)?;
        for plugin in registry.list().map_err(plugin_error)? {
            if !plugin.enabled() {
                continue;
            }
            let safe_id: String = plugin
                .record
                .id
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                        character
                    } else {
                        '_'
                    }
                })
                .collect();
            for (skill_path, skill_text) in plugin.read_skills().map_err(plugin_error)? {
                let (skill_name, skill_relative) = if skill_path == "SKILL.md" {
                    (
                        format!("plugin-{safe_id}"),
                        format!("skills/plugin-{safe_id}/SKILL.md"),
                    )
                } else if let Some(slug) = skill_path
                    .strip_prefix("skills/")
                    .and_then(|rest| rest.strip_suffix("/SKILL.md"))
                {
                    (
                        format!("plugin-{safe_id}-{slug}"),
                        format!("skills/plugin-{safe_id}-{slug}/SKILL.md"),
                    )
                } else {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "installed plugin '{}' declares unsupported skill path '{skill_path}'",
                            plugin.record.id
                        ),
                    ));
                };
                let destination = directory.join(&skill_relative);
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| ErrorInfo::io("create plugin skill directory", error))?;
                }
                std::fs::write(&destination, skill_text.as_bytes())
                    .map_err(|error| ErrorInfo::io("write plugin skill file", error))?;
                skills.insert(skill_name);
                files.push(skill_relative);
                written += 1;
            }
        }
    }
    let resolved = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
    Ok(SkillExtractionReport {
        dir: resolved.display().to_string(),
        written,
        skills: skills.into_iter().collect(),
        files,
    })
}

fn write_bundled_assets(layout: &InstallLayout, version: &Version) -> Result<usize, ErrorInfo> {
    let mut written = 0usize;
    let directory = layout.version_dir(version);
    for (relative, bytes) in BUNDLED_ASSETS {
        let destination = directory.join(relative);
        ninocut_install::paths::write_bytes_atomic_within(layout.root(), &destination, bytes)
            .map_err(install_error)?;
        written += 1;
    }
    Ok(written)
}

fn write_bundled_assets_to_dir(root: &Path) -> Result<usize, ErrorInfo> {
    let mut written = 0usize;
    for (relative, bytes) in BUNDLED_ASSETS {
        let destination = root.join(relative);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ErrorInfo::io("create bundled asset directory", error))?;
        }
        std::fs::write(&destination, bytes)
            .map_err(|error| ErrorInfo::io("write bundled asset", error))?;
        written += 1;
    }
    Ok(written)
}
fn dispatch_install(
    path: Option<PathBuf>,
    from: Option<PathBuf>,
    github: Option<String>,
    tag: String,
    asset: String,
    github_token: Option<String>,
    no_path: bool,
    official_plugins: bool,
    no_official_plugins: bool,
    output: Output,
) -> Result<(), ErrorInfo> {
    if let Some(repository) = github {
        let destination = path.unwrap_or_else(default_install_root);
        let request = github_install::GitHubInstallRequest {
            repository,
            tag,
            asset,
            token: github_token,
            path: destination.clone(),
            no_path,
            official_plugins,
        };
        let data = github_install::install(&request).map_err(|message| {
            ErrorInfo::new(ErrorCode::Io, format!("GitHub install failed: {message}"))
        })?;
        if output.is_json() {
            output.success("install", &data)
        } else {
            println!(
                "installed NinoCut from {} into {}",
                data["tag"].as_str().unwrap_or("GitHub"),
                data["data"]["root"].as_str().unwrap_or("the selected path")
            );
            if !official_plugins && !no_official_plugins {
                println!("note: official NinoCut-MainFX effect plugins are NOT bundled with NinoCut.");
                println!("install them with: {OFFICIAL_PLUGINS_COMMAND}");
            }
            Ok(())
        }
    } else {
        install_from_local(
            path,
            from,
            no_path,
            official_plugins,
            no_official_plugins,
            output,
        )
    }
}

fn install_from_local(
    path: Option<PathBuf>,
    from: Option<PathBuf>,
    no_path: bool,
    official_plugins: bool,
    no_official_plugins: bool,
    output: Output,
) -> Result<(), ErrorInfo> {
    let layout = match path {
        Some(path) => InstallLayout::for_root(path),
        None => InstallLayout::default_location().map_err(install_error)?,
    };
    let executable = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate current executable", error))?;
    let version = Version::parse(VERSION).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("invalid build version `{VERSION}`: {error}"),
        )
    })?;
    let mut request = match from {
        Some(payload) => InstallRequest::from_payload(version, payload),
        None => InstallRequest::from_running_exe(version, executable),
    };
    if no_path {
        request = request.without_path_registration();
    }

    let report = Installer::new_system(layout)
        .install(&request)
        .map_err(install_error)?;
    let asset_layout = InstallLayout::for_root(report.root.clone());
    let embedded_assets = write_bundled_assets(&asset_layout, &report.version)?;
    // Keep a separate updater helper next to the engine so self-updates never
    // replace the running executable in place. The helper is the same binary
    // entered through the hidden __updater mode.
    let current_exe = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate current executable", error))?;
    let updater_path = asset_layout.updater_path();
    if !ninocut_install::paths_equal(&current_exe, &updater_path) {
        ninocut_install::paths::copy_file_atomic_within(
            asset_layout.root(),
            &current_exe,
            &updater_path,
        )
        .map_err(install_error)?;
    }
    let manifest =
        InstallManifest::scan(&asset_layout, &report.version).map_err(install_error)?;
    manifest
        .write_atomic(&asset_layout)
        .map_err(install_error)?;
    // Report the final manifest, including bundled assets, not the smaller
    // pre-bundle installer payload count.
    let managed_files = manifest.files.len();
    let mut payload = serde_json::json!({
        "root": report.root.display().to_string(),
        "version": report.version.to_string(),
        "previous_version": report.previous_version.as_ref().map(ToString::to_string),
        "existing_installation": report.existing_installation,
        "already_installed": report.already_installed,
        "managed_files": managed_files,
        "files_copied": report.files_copied,
        "files_unchanged": report.files_unchanged,
        "path_entry": report.path_entry,
        "path_registered": report.path_registered,
        "path_changed": report.path_changed,
        "verified": report.verified,
        "embedded_assets": embedded_assets,
        "official_plugins_command": OFFICIAL_PLUGINS_COMMAND,
    });
    if output.is_json() {
        if official_plugins {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let client = marketplace_client(None, None)?;
            let suite_report = client
                .install_official_suite(&registry, None, false)
                .map_err(marketplace_error)?;
            if suite_report.counts.failed > 0 {
                return Err(official_suite_error(&suite_report));
            }
            payload["official_suite"] = serde_json::to_value(&suite_report).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("encode official suite report: {error}"),
                )
            })?;
        }
        return output.success("install", &payload);
    }
    println!(
        "installed NinoCut {} at {} ({} managed files, {} written, PATH {})",
        report.version,
        report.root.display(),
        managed_files,
        report.files_copied,
        if report.path_registered {
            "registered"
        } else {
            "not registered"
        }
    );
    if report.already_installed {
        println!("the requested version was already installed; files were left unchanged");
    }
    if !report.verified {
        println!("warning: post-install manifest verification failed");
    }
    if official_plugins {
        let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
        let client = marketplace_client(None, None)?;
        let suite_report = client
            .install_official_suite(&registry, None, false)
            .map_err(marketplace_error)?;
        print_official_suite_summary(&suite_report, "official plugin suite");
        if suite_report.counts.failed > 0 {
            return Err(official_suite_error(&suite_report));
        }
        return Ok(());
    }
    if no_official_plugins {
        return Ok(());
    }
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let setup = (|| -> Result<(PluginRegistry, MarketplaceClient), ErrorInfo> {
            let registry = PluginRegistry::new(plugin_root()).map_err(plugin_error)?;
            let client = marketplace_client(None, None)?;
            Ok((registry, client))
        })();
        let (registry, client) = match setup {
            Ok(value) => value,
            Err(error) => {
                println!(
                    "warning: could not prepare the official plugin suite: {}",
                    error.message
                );
                println!("install official effect plugins later with: {OFFICIAL_PLUGINS_COMMAND}");
                return Ok(());
            }
        };
        let plan = match client.install_official_suite(&registry, None, true) {
            Ok(report) => report,
            Err(error) => {
                println!("warning: could not plan the official plugin suite: {error}");
                println!("install official effect plugins later with: {OFFICIAL_PLUGINS_COMMAND}");
                return Ok(());
            }
        };
        println!(
            "official NinoCut-MainFX effect plugins: {} official, {} available (release {}, {:.2} MiB total)",
            plan.official_plugins,
            plan.available_plugins,
            plan.release_tag,
            plan.total_bytes as f64 / (1024.0 * 1024.0)
        );
        println!(
            "local installed plugins: {} ({} matching the official suite)",
            plan.local_plugins, plan.local_matching_installed
        );
        print!("Install official NinoCut-MainFX effect suite now? [y/N]: ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|error| ErrorInfo::io("read installer prompt", error))?;
        let answer = answer.trim();
        if answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes") {
            match client.install_official_suite(&registry, None, false) {
                Ok(suite_report) => {
                    print_official_suite_summary(&suite_report, "official plugin suite");
                    if suite_report.counts.failed > 0 {
                        println!(
                            "warning: some official effect plugins failed to install; rerun `{OFFICIAL_PLUGINS_COMMAND}` to retry."
                        );
                    }
                }
                Err(error) => {
                    println!("warning: official plugin suite install failed: {error}");
                    println!("install official effect plugins later with: {OFFICIAL_PLUGINS_COMMAND}");
                }
            }
        } else {
            println!(
                "skipped official effect plugins; install them later with: {OFFICIAL_PLUGINS_COMMAND}"
            );
        }
        Ok(())
    } else {
        println!("note: official NinoCut-MainFX effect plugins are NOT bundled with NinoCut.");
        println!(
            "install them with: {OFFICIAL_PLUGINS_COMMAND} (run `ninocut plugin install-official --dry-run` to see counts and size)"
        );
        Ok(())
    }
}

fn dispatch_uninstall(
    path: Option<PathBuf>,
    keep_user_data: bool,
    output: Output,
) -> Result<(), ErrorInfo> {
    let layout = match path {
        Some(path) => InstallLayout::for_root(path),
        None => InstallLayout::default_location().map_err(install_error)?,
    };
    let report = Installer::new_system(layout)
        .uninstall(&UninstallOptions { keep_user_data })
        .map_err(install_error)?;

    let stopped: Vec<String> = report
        .stopped_processes
        .iter()
        .map(|process| process.name.clone())
        .collect();
    let failures: Vec<String> = report
        .failures
        .iter()
        .map(|failure| format!("{}: {}", failure.path, failure.message))
        .collect();
    let payload = serde_json::json!({
        "root": report.root.display().to_string(),
        "version": report.version.to_string(),
        "kept_user_data": report.kept_user_data,
        "stopped_processes": stopped,
        "stop_errors": report.stop_errors,
        "path_entry_present": report.path_entry_present,
        "path_entry_removed": report.path_entry_removed,
        "removed_files": report.removed_files.len(),
        "missing_files": report.missing_files.len(),
        "preserved_files": report.preserved_files.len(),
        "failures": failures,
        "manifest_removed": report.manifest_removed,
        "root_removed": report.root_removed,
        "residue_clean": report.residue.is_clean(),
    });
    if output.is_json() {
        output.success("uninstall", &payload)
    } else {
        println!(
            "uninstalled NinoCut {} from {}{}",
            report.version,
            report.root.display(),
            if report.kept_user_data {
                " (user data preserved)"
            } else {
                ""
            }
        );
        println!(
            "removed {} managed file(s); {} failure(s); residue {}",
            report.removed_files.len(),
            report.failures.len(),
            if report.residue.is_clean() {
                "clean"
            } else {
                "present"
            }
        );
        for failure in &report.failures {
            println!("warning: {}: {}", failure.path, failure.message);
        }
        Ok(())
    }
}

fn install_error(error: InstallError) -> ErrorInfo {
    match error {
        InstallError::Io { context, source } => {
            ErrorInfo::new(ErrorCode::Io, format!("{context}: {source}"))
        }
        InstallError::NotFound { what } => {
            ErrorInfo::new(ErrorCode::NotFound, format!("{what} was not found"))
        }
        _ => ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()),
    }
}
fn dispatch_update(
    check: bool,
    path: Option<PathBuf>,
    version: Option<String>,
    from: Option<PathBuf>,
    github: String,
    output: Output,
) -> Result<(), ErrorInfo> {
    let layout = match path {
        Some(path) => InstallLayout::for_root(path),
        None => InstallLayout::default_location().map_err(install_error)?,
    };

    if let Some(source) = from {
        let target_text = version.unwrap_or_else(|| VERSION.to_string());
        let target = parse_version(&target_text)?;
        if check {
            return output_update_check(&layout, &target, None, None, output);
        }
        if running_from_installed_engine(&layout)? {
            schedule_installed_update(&layout, &target, source, false)?;
            return output_update_scheduled(&layout, &target, None, None, None, None, output);
        }
        let boundary = SystemProcessBoundary::new();
        let updater = Updater::new(layout, &boundary);
        let report = updater
            .apply(&UpdateRequest::new(target, source))
            .map_err(update_error)?;
        return output_update_report(&report, output);
    }

    let token = std::env::var("GITHUB_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let (tag, target) = match version {
        Some(text) => {
            let target = parse_version(&text)?;
            (format!("v{target}"), target)
        }
        None => {
            let tag = github_install::latest_release_tag(&github, token.as_deref())
                .map_err(|message| {
                    ErrorInfo::new(ErrorCode::Io, format!("GitHub update check failed: {message}"))
                })?;
            let text = tag.trim_start_matches('v').to_string();
            let target = parse_version(&text)?;
            (tag, target)
        }
    };

    if check {
        return output_update_check(&layout, &target, Some(&github), Some(&tag), output);
    }

    #[cfg(not(windows))]
    {
        let _ = (&github, &tag, &target, &token);
        return Err(ErrorInfo::new(
            ErrorCode::NotImplemented,
            "automatic GitHub updates are supported for Windows executables; update Linux installations with the .deb package",
        ));
    }

    #[cfg(windows)]
    {
        let preferred = vec![
            "NinoCut-Portable.exe".to_string(),
            "NinoCut-Setup.exe".to_string(),
            "ninocut.exe".to_string(),
        ];
        let downloaded = github_install::fetch_release_asset(
            &github,
            &tag,
            &preferred,
            token.as_deref(),
        )
        .map_err(|message| {
            ErrorInfo::new(ErrorCode::Io, format!("GitHub update download failed: {message}"))
        })?;

        let temp_root = unique_update_temp_path();
        let payload_root = temp_root.clone();
        let payload_bin = payload_root.join("bin");
        let payload_app = payload_root.join("app").join(target.directory_name());
        let cleanup = |keep: bool| {
            if !keep {
                let _ = std::fs::remove_dir_all(&temp_root);
            }
        };
        let prepared = (|| -> Result<PathBuf, ErrorInfo> {
            std::fs::create_dir_all(&payload_bin)
                .map_err(|error| ErrorInfo::io("create update payload bin directory", error))?;
            std::fs::create_dir_all(&payload_app)
                .map_err(|error| ErrorInfo::io("create update payload app directory", error))?;
            let engine = payload_bin.join(ninocut_install::ENGINE_FILE);
            std::fs::write(&engine, &downloaded.bytes)
                .map_err(|error| ErrorInfo::io("write update engine", error))?;
            let export = ProcessCommand::new(&engine)
                .arg("__export-assets")
                .arg(&payload_app)
                .stdin(Stdio::null())
                .output()
                .map_err(|error| ErrorInfo::io("extract update assets", error))?;
            if !export.status.success() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "downloaded update could not export its assets: {}",
                        String::from_utf8_lossy(&export.stderr).trim()
                    ),
                ));
            }
            Ok(engine)
        })();
        if let Err(error) = prepared {
            cleanup(false);
            return Err(error);
        }
        if running_from_installed_engine(&layout)? {
            if let Err(error) = schedule_installed_update(&layout, &target, payload_root, true) {
                cleanup(false);
                return Err(error);
            }
            return output_update_scheduled(
                &layout,
                &target,
                Some(&github),
                Some(&downloaded.tag),
                Some(&downloaded.asset),
                Some(&downloaded.sha256),
                output,
            );
        }

        let request = UpdateRequest::new(target.clone(), payload_root);
        let boundary = SystemProcessBoundary::new();
        let updater = Updater::new(layout, &boundary);
        let report = match updater.apply(&request) {
            Ok(report) => report,
            Err(error) => {
                cleanup(false);
                return Err(update_error(error));
            }
        };
        cleanup(false);
        let mut payload = update_report_json(&report);
        if let Some(object) = payload.as_object_mut() {
            object.insert("repository".to_string(), serde_json::json!(github));
            object.insert("tag".to_string(), serde_json::json!(downloaded.tag));
            object.insert("asset".to_string(), serde_json::json!(downloaded.asset));
            object.insert("sha256".to_string(), serde_json::json!(downloaded.sha256));
        }
        return output_update_payload(&report, &payload, output);
    }
}

fn running_from_installed_engine(layout: &InstallLayout) -> Result<bool, ErrorInfo> {
    let current = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate current executable", error))?;
    let engine_path = layout.engine_path();
    Ok(
        match (
            std::fs::canonicalize(&current),
            std::fs::canonicalize(&engine_path),
        ) {
            (Ok(current), Ok(engine)) => current == engine,
            _ => ninocut_install::paths_equal(&current, &engine_path),
        },
    )
}

fn schedule_installed_update(
    layout: &InstallLayout,
    target: &Version,
    source: PathBuf,
    cleanup_source: bool,
) -> Result<(), ErrorInfo> {
    let current = std::env::current_exe()
        .map_err(|error| ErrorInfo::io("locate current executable", error))?;
    let helper_path = layout.updater_path();
    if let Some(parent) = helper_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ErrorInfo::io("create updater helper directory", error))?;
    }
    std::fs::copy(&current, &helper_path)
        .map_err(|error| ErrorInfo::io("write updater helper", error))?;
    let request = UpdateRequest::new(target.clone(), source);
    let command = ninocut_update::build_helper_command(layout, &request, std::process::id());
    let mut arguments = vec!["__updater".to_string()];
    arguments.extend(command.args);
    if cleanup_source {
        arguments.push("--cleanup-source".to_string());
    }
    process_launch::spawn_detached(&helper_path, &arguments)
        .map_err(|error| ErrorInfo::io("start updater helper", error))
}

#[allow(clippy::too_many_arguments)]
fn output_update_scheduled(
    layout: &InstallLayout,
    target: &Version,
    repository: Option<&str>,
    tag: Option<&str>,
    asset: Option<&str>,
    sha256: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let current = plan_from_layout(layout, target)
        .ok()
        .and_then(|plan| plan.current.as_ref().map(ToString::to_string));
    let mut payload = serde_json::json!({
        "outcome": "scheduled",
        "from": current,
        "to": target.to_string(),
        "engine_pid": serde_json::Value::Null,
        "removed_versions": Vec::<String>::new(),
        "cleanup_errors": Vec::<String>::new(),
        "manifest_updated": false,
        "restart_required": true,
    });
    if let Some(object) = payload.as_object_mut() {
        if let Some(repository) = repository {
            object.insert("repository".to_string(), serde_json::json!(repository));
        }
        if let Some(tag) = tag {
            object.insert("tag".to_string(), serde_json::json!(tag));
        }
        if let Some(asset) = asset {
            object.insert("asset".to_string(), serde_json::json!(asset));
        }
        if let Some(sha256) = sha256 {
            object.insert("sha256".to_string(), serde_json::json!(sha256));
        }
    }
    if output.is_json() {
        output.success("update", &payload)
    } else {
        println!(
            "update scheduled: {} -> {} (helper process started; it applies after this process exits)",
            payload["from"].as_str().unwrap_or("not installed"),
            target
        );
        Ok(())
    }
}

fn parse_version(text: &str) -> Result<Version, ErrorInfo> {
    text.parse::<Version>().map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid target version `{text}`: {error}"),
        )
    })
}

fn unique_update_temp_path() -> PathBuf {
    static UPDATE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let nonce = UPDATE_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "ninocut-update-{}-{unique}-{nonce}",
        std::process::id()
    ))
}

fn update_report_json(report: &ninocut_update::UpdateReport) -> serde_json::Value {
    serde_json::json!({
        "outcome": report.outcome.as_str(),
        "from": report.from.as_ref().map(ToString::to_string),
        "to": report.to.to_string(),
        "engine_pid": report.engine_pid,
        "removed_versions": report.removed_versions,
        "cleanup_errors": report.cleanup_errors,
        "manifest_updated": report.manifest_updated,
    })
}

fn output_update_report(
    report: &ninocut_update::UpdateReport,
    output: Output,
) -> Result<(), ErrorInfo> {
    let payload = update_report_json(report);
    output_update_payload(report, &payload, output)
}

fn output_update_payload(
    report: &ninocut_update::UpdateReport,
    payload: &serde_json::Value,
    output: Output,
) -> Result<(), ErrorInfo> {
    if output.is_json() {
        output.success("update", payload)
    } else {
        println!(
            "update {}: {} -> {}",
            report.outcome.as_str(),
            report
                .from
                .as_ref()
                .map_or_else(|| "not installed".to_string(), ToString::to_string),
            report.to
        );
        if !report.cleanup_errors.is_empty() {
            for error in &report.cleanup_errors {
                println!("cleanup warning: {error}");
            }
        }
        Ok(())
    }
}

fn output_update_check(
    layout: &InstallLayout,
    target: &Version,
    repository: Option<&str>,
    tag: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let plan = plan_from_layout(layout, target).map_err(update_error)?;
    let mut payload = serde_json::json!({
        "root": layout.root().display().to_string(),
        "current": plan.current.as_ref().map(ToString::to_string),
        "target": plan.target.to_string(),
        "action": plan.action.as_str(),
        "requires_changes": plan.requires_changes(),
    });
    if let Some(object) = payload.as_object_mut() {
        if let Some(repository) = repository {
            object.insert("feed".to_string(), serde_json::json!("github"));
            object.insert("repository".to_string(), serde_json::json!(repository));
        }
        if let Some(tag) = tag {
            object.insert("tag".to_string(), serde_json::json!(tag));
        }
    }
    if output.is_json() {
        output.success("update", &payload)
    } else {
        println!(
            "update check: {} -> {} ({})",
            plan.current
                .as_ref()
                .map_or_else(|| "not installed".to_string(), ToString::to_string),
            plan.target,
            plan.action.as_str()
        );
        Ok(())
    }
}

fn update_error(error: ninocut_update::UpdateError) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidState, format!("update failed: {error}"))
}
fn dispatch_inspect(
    project: Option<PathBuf>,
    frame: Option<u64>,
    timeline: Option<String>,
    reference: Option<PathBuf>,
    report_path: Option<PathBuf>,
    evidence_dir: Option<PathBuf>,
    fps: Option<&str>,
    backend: &str,
    motion_blur: MotionBlurArgs,
    values: bool,
    feedback: bool,
    sheet_dir: Option<PathBuf>,
    step: Option<u64>,
    columns: u32,
    cell_width: u32,
    cell_height: u32,
    effect_fuel_limit: Option<u64>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    validate_motion_blur_args(&motion_blur)?;
    if let Some(limit) = effect_fuel_limit {
        plugin_host::validate_effect_fuel_limit_arg(limit)?;
    }
    let record = active_session(session_id)?;
    let project = resolve_project_path(project, session_id)?;
    let reference = reference
        .map(|path| session::ensure_within(&record.folder, &path))
        .transpose()?;
    let report_path = report_path
        .map(|path| session_output_path(path, session_id))
        .transpose()?;
    let evidence_dir = evidence_dir
        .map(|path| session_output_path(path, session_id))
        .transpose()?;
    let sheet_dir = sheet_dir
        .map(|path| session_output_path(path, session_id))
        .transpose()?;
    if values && timeline.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--values requires --frame and cannot be combined with --timeline",
        ));
    }
    if values && frame.is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--values requires --frame",
        ));
    }
    if feedback && timeline.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--feedback requires --frame and cannot be combined with --timeline",
        ));
    }
    if feedback && frame.is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--feedback requires --frame",
        ));
    }
    if sheet_dir.is_some() && timeline.is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--sheet requires --timeline",
        ));
    }
    if let Some(step) = step {
        if step == 0 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--step must be at least 1",
            ));
        }
    }
    if sheet_dir.is_some() && (columns == 0 || cell_width == 0 || cell_height == 0) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "contact sheet --columns, --cell-width, and --cell-height must be positive",
        ));
    }
    let input = load_input(&project)?;
    let (motion_blur_override, effective_motion_blur) =
        resolve_cli_motion_blur(&input.scene, &motion_blur)?;
    let motion_blur_summary = MotionBlurSummary::from_settings(&effective_motion_blur);
    let frame_rate = resolve_frame_rate(fps, input.fps)?;
    let renderer = select_renderer(backend)?;
    let width = input.scene.width().round().max(1.0) as u32;
    let height = input.scene.height().round().max(1.0) as u32;
    let options = RenderOptions {
        width: Some(width),
        height: Some(height),
        backend: renderer.backend(),
        motion_blur: Some(motion_blur_override),
    };
    let mut warnings = Vec::new();
    let mut media = MediaContext::from_input(&input);
    let inspect_duration_frames = match timeline.as_deref() {
        Some(range) => {
            let (start, end) = parse_frame_range(range)?;
            end.saturating_sub(start)
        }
        None => 1,
    };
    let plugin_host = load_cli_plugin_host(
        &input.scene,
        frame_rate,
        inspect_duration_frames,
        effect_fuel_limit,
    )?;
    let plugins = plugin_host_ref(plugin_host.as_ref());
    let technical = if evidence_dir.is_some() {
        Some(evidence::scene_issues(
            &input.scene,
            &input.assets,
            width,
            height,
        ))
    } else {
        None
    };

    let (report, human) = if let Some(range) = timeline {
        if reference.is_some() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "reference comparison requires --frame; it cannot be combined with --timeline",
            ));
        }
        let (start, end) = parse_frame_range(&range)?;
        let effective_step = if let Some(directory) = sheet_dir.as_deref() {
            let _ = directory;
            match step {
                Some(step) => Some(step),
                None => {
                    let length = end.saturating_sub(start);
                    Some(((length.saturating_add(23)) / 24).max(1))
                }
            }
        } else {
            None
        };
        let mut frame_indices = Vec::new();
        match effective_step {
            Some(step) => {
                let mut index = start;
                while index < end {
                    frame_indices.push(index);
                    index = index.saturating_add(step);
                }
            }
            None => frame_indices.extend(start..end),
        }
        let mut builder = match sheet_dir.as_deref() {
            Some(_) => Some(
                ninocut_verify::ContactSheetBuilder::new(ninocut_verify::ContactSheetSpec {
                    columns,
                    cell_width,
                    cell_height,
                    ..Default::default()
                })
                .map_err(verify_error)?,
            ),
            None => None,
        };
        let mut frames = Vec::new();
        let mut evidence_frames = Vec::new();
        for frame_index in frame_indices {
            let rendered = render_timeline_frame(
                &renderer,
                &input,
                &mut media,
                frame_index,
                frame_rate,
                options,
                &mut warnings,
                plugins,
            )?;
            let image = FrameImage::from_rgba8(
                rendered.frame.width(),
                rendered.frame.height(),
                rendered.frame.pixels().to_vec(),
            )
            .map_err(verify_error)?;
            let metadata = image.metadata(frame_index).map_err(verify_error)?;
            frames.push(serde_json::to_value(metadata).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize metadata: {error}"))
            })?);
            if let Some(builder) = builder.as_mut() {
                builder
                    .push(&image, frame_index, format!("frame-{frame_index:06}"))
                    .map_err(verify_error)?;
            }
            if let Some(directory) = evidence_dir.as_deref() {
                let directory = evidence::frame_directory(directory, frame_index);
                let safe_directory = session::create_dir_all_within(&record.folder, &directory)?;
                let issues = technical.as_deref().unwrap_or(&[]);
                let written =
                    evidence::write_frame(&safe_directory, &image, issues, None, frame_index)
                        .map_err(verify_error)?;
                evidence_frames.push(evidence::report_json(&directory, &written));
            }
        }
        warnings.retain(|warning| !warning.is_blank());
        let count = frames.len();
        let mut report = serde_json::json!({
            "schema": "ninocut.inspect/v1",
            "project": project.display().to_string(),
            "width": width,
            "height": height,
            "timeline": { "start": start, "end": end },
            "frames": frames,
            "motion_blur": motion_blur_summary.clone(),
            "warnings": warnings,
        });
        let mut human = format!("inspected {count} frame(s) from {start}:{end}");
        if let Some(directory) = sheet_dir.as_deref() {
            let builder = builder.ok_or_else(|| {
                ErrorInfo::new(ErrorCode::Internal, "contact sheet builder is missing")
            })?;
            let sheet = builder.build().map_err(verify_error)?;
            std::fs::create_dir_all(directory)
                .map_err(|error| ErrorInfo::io("create contact sheet directory", error))?;
            let image_path = directory.join("contact-sheet.png");
            let manifest_path = directory.join("contact-sheet.json");
            let image_temp = directory.join("contact-sheet.png.tmp");
            if let Err(error) = sheet.save_png(&image_temp) {
                let _ = std::fs::remove_file(&image_temp);
                return Err(verify_error(error));
            }
            if let Err(error) = std::fs::rename(&image_temp, &image_path) {
                let _ = std::fs::remove_file(&image_temp);
                return Err(ErrorInfo::io("finish contact sheet image", error));
            }
            let manifest = sheet.to_json().map_err(verify_error)?;
            let manifest_temp = directory.join("contact-sheet.json.tmp");
            if let Err(error) = std::fs::write(&manifest_temp, manifest.as_bytes()) {
                let _ = std::fs::remove_file(&manifest_temp);
                return Err(ErrorInfo::io("write contact sheet manifest", error));
            }
            if let Err(error) = std::fs::rename(&manifest_temp, &manifest_path) {
                let _ = std::fs::remove_file(&manifest_temp);
                return Err(ErrorInfo::io("finish contact sheet manifest", error));
            }
            let step = effective_step.unwrap_or(1);
            report["timeline"] = serde_json::json!({
                "start": start,
                "end": end,
                "step": step,
            });
            report["sampled_frames"] = serde_json::json!(count);
            report["sheet"] = serde_json::json!({
                "directory": directory.display().to_string(),
                "image": image_path.display().to_string(),
                "manifest": manifest_path.display().to_string(),
                "frames": count,
                "step": step,
                "columns": sheet.spec.columns,
                "cell_width": sheet.spec.cell_width,
                "cell_height": sheet.spec.cell_height,
                "width": sheet.width(),
                "height": sheet.height(),
            });
            human.push_str(&format!(", sheet {}", image_path.display()));
        }
        if let Some(directory) = evidence_dir.as_deref() {
            report["evidence"] = serde_json::json!({
                "directory": directory.display().to_string(),
                "frames": evidence_frames,
            });
            human.push_str(&format!(", evidence {}", directory.display()));
        }
        (report, human)
    } else {
        let frame_index = frame.unwrap_or(0);
        let rendered = render_timeline_frame(
            &renderer,
            &input,
            &mut media,
            frame_index,
            frame_rate,
            options,
            &mut warnings,
            plugins,
        )?;
        let image = FrameImage::from_rgba8(
            rendered.frame.width(),
            rendered.frame.height(),
            rendered.frame.pixels().to_vec(),
        )
        .map_err(verify_error)?;
        let metadata = image.metadata(frame_index).map_err(verify_error)?;
        warnings.retain(|warning| !warning.is_blank());
        let feedback_payload = if feedback {
            let payload = feedback::build_feedback(&feedback::FeedbackInput {
                scene: &input.scene,
                renderer: &renderer,
                frame_index,
                frame_rate,
                width,
                height,
                image: &image,
                warnings: &warnings,
                evidence_dir: evidence_dir.as_deref(),
                session_folder: &record.folder,
            })?;
            Some(serde_json::to_value(&payload).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize visual feedback: {error}"),
                )
            })?)
        } else {
            None
        };
        let mut report = serde_json::json!({
            "schema": "ninocut.inspect/v1",
            "project": project.display().to_string(),
            "width": width,
            "height": height,
            "frame": frame_index,
            "metadata": metadata,
            "motion_blur": motion_blur_summary.clone(),
            "warnings": warnings,
        });
        if let Some(payload) = feedback_payload {
            report["feedback"] = payload;
        }
        let mut human = format!(
            "inspected frame {frame_index} ({}x{}, mean luma {:.2}, alpha mean {:.1})",
            image.width(),
            image.height(),
            image.mean_luma(),
            image.alpha_stats().mean
        );
        let mut reference_comparison = None;
        if let Some(reference) = reference {
            let reference_image = load_reference(&reference, frame_index, frame_rate)?;
            let comparison = compare(&image, &reference_image).map_err(verify_error)?;
            human.push_str(&format!(", SSIM {:.5}", comparison.ssim));
            report["reference"] = serde_json::json!({
                "path": reference.display().to_string(),
                "comparison": &comparison,
            });
            reference_comparison = Some((reference_image, comparison));
        }
        if let Some(directory) = evidence_dir.as_deref() {
            let safe_directory = session::create_dir_all_within(&record.folder, directory)?;
            let issues = technical.as_deref().unwrap_or(&[]);
            let pair = reference_comparison
                .as_ref()
                .map(|(reference, comparison)| (reference, comparison));
            let written =
                evidence::write_frame(&safe_directory, &image, issues, pair, frame_index)
                    .map_err(verify_error)?;
            report["evidence"] = evidence::report_json(directory, &written);
            human.push_str(&format!(", evidence {}", written.manifest.display()));
        }
        if values {
            let time = ninocut_core::Time::from_frames(frame_index, frame_rate);
            let samples = input
                .scene
                .evaluate_scene_animations(time)
                .map_err(scene_error)?;
            let mut sampled_values = serde_json::Map::new();
            for (node_id, sample) in samples {
                let mut channels = serde_json::Map::new();
                for (path, value) in sample.iter() {
                    channels.insert(
                        path.to_string(),
                        serde_json::to_value(value).map_err(|error| {
                            ErrorInfo::new(
                                ErrorCode::Internal,
                                format!("serialize sampled animation value: {error}"),
                            )
                        })?,
                    );
                }
                sampled_values.insert(
                    node_id.to_string(),
                    serde_json::Value::Object(channels),
                );
            }
            report["sampled_values"] = serde_json::Value::Object(sampled_values);
        }
        (report, human)
    };

    if let Some(report_path) = report_path {
        let target = if report_path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            report_path
        } else {
            std::fs::create_dir_all(&report_path)
                .map_err(|error| ErrorInfo::io("create report directory", error))?;
            let name = report
                .get("frame")
                .and_then(serde_json::Value::as_u64)
                .map_or_else(
                    || "inspection-timeline.json".to_string(),
                    |frame| format!("inspection-{frame:06}.json"),
                );
            report_path.join(name)
        };
        let serialized = serde_json::to_string_pretty(&report).map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, format!("serialize report: {error}"))
        })?;
        std::fs::write(&target, serialized)
            .map_err(|error| ErrorInfo::io("write inspection report", error))?;
    }

    if output.is_json() {
        output.success("inspect", &report)
    } else {
        println!("{human}");
        if let Some(mean) = report
            .get("metadata")
            .and_then(|metadata| metadata.get("alpha"))
            .and_then(|alpha| alpha.get("mean"))
            .and_then(serde_json::Value::as_f64)
        {
            println!("alpha mean: {mean:.3}");
        }
        if let Some(warnings) = report.get("warnings").and_then(serde_json::Value::as_array) {
            println!("warnings: {}", warnings.len());
        }
        if let Some(feedback) = report.get("feedback") {
            for line in feedback::human_lines(feedback) {
                println!("{line}");
            }
        }
        Ok(())
    }
}

fn reference_video_error(path: &Path, message: impl std::fmt::Display) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("reference video {}: {message}", path.display()),
    )
}

fn load_reference(
    path: &Path,
    frame_index: u64,
    frame_rate: FrameRate,
) -> Result<FrameImage, ErrorInfo> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "png" {
        return FrameImage::load_png(path).map_err(verify_error);
    }
    if matches!(
        extension.as_str(),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "ogv" | "ivf" | "h264" | "hevc" | "h265"
            | "ts" | "flv" | "mxf" | "apv" | "m2v" | "mpv" | "m1v"
    ) {
        let bytes = std::fs::read(path).map_err(|error| ErrorInfo::io("read reference video", error))?;
        let info = ninocut_codec::probe_media(&bytes)
            .map_err(|error| reference_video_error(path, error))?;
        let frames = match info.container {
            ninocut_codec::ContainerFormat::Mp4 => ninocut_codec::decode_native_mp4(&bytes)
                .map_err(|error| reference_video_error(path, error))?
                .0,
            ninocut_codec::ContainerFormat::MpegTs => ninocut_codec::decode_mpegts(&bytes)
                .map_err(|error| reference_video_error(path, error))?
                .0,
            ninocut_codec::ContainerFormat::Flv => ninocut_codec::decode_flv(&bytes)
                .map_err(|error| reference_video_error(path, error))?
                .0,
            ninocut_codec::ContainerFormat::Avi => ninocut_codec::decode_mjpeg_avi(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Webm => ninocut_codec::decode_native_webm(&bytes)
                .map_err(|error| reference_video_error(path, error))?
                .0,
            ninocut_codec::ContainerFormat::Matroska => ninocut_codec::decode_native_mkv(&bytes)
                .map_err(|error| reference_video_error(path, error))?
                .0,
            ninocut_codec::ContainerFormat::ProRes => ninocut_codec::decode_prores_mov(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Dnx => ninocut_codec::decode_dnx_mov(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Mxf => ninocut_codec::decode_mxf(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Apv => ninocut_codec::decode_apv(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Mpeg1Video
            | ninocut_codec::ContainerFormat::Mpeg2Video => {
                ninocut_codec::decode_mpeg_video(&bytes)
                    .map_err(|error| reference_video_error(path, error))?
            }
            ninocut_codec::ContainerFormat::OggTheora => ninocut_codec::decode_theora_ogv(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::IvfVp8 => ninocut_codec::decode_vp8_ivf(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::IvfAv1 => ninocut_codec::decode_av1_ivf(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::H264 => ninocut_codec::decode_h264_annexb(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            ninocut_codec::ContainerFormat::Hevc => ninocut_codec::decode_hevc_annexb(&bytes)
                .map_err(|error| reference_video_error(path, error))?,
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "reference video {} uses unsupported container `{other:?}`; native references support MP4, MPEG-TS, FLV, MJPEG AVI, VP9/AV1 WebM, Matroska (H.264/HEVC/AV1/VP9), ProRes MOV, DNx MOV, MXF, APV, MPEG-1/MPEG-2 video, Ogg Theora, VP8/AV1 IVF, and HEVC Annex-B",
                        path.display()
                    ),
                ));
            }
        };
        // Native frames are indexed at the video's native frame rate, which is
        // the same mapping as seeking to `frame_index / rate` and taking the
        // containing native frame. The requested render rate is the fallback
        // when the container does not report its own rate.
        let native_rate = info
            .frame_rate
            .and_then(|(numerator, denominator)| FrameRate::new(numerator, denominator).ok());
        let source_rate = native_rate.unwrap_or(frame_rate);
        let source_time = source_rate.duration_for_frames(frame_index);
        let index = source_time
            .frame_at(native_rate.unwrap_or(source_rate))
            .max(0) as u64;
        let index = usize::try_from(index)
            .map_err(|_| reference_video_error(path, "frame index is out of range"))?;
        let frame = frames.get(index).ok_or_else(|| {
            reference_video_error(
                path,
                format!(
                    "frame {frame_index} is outside the {}-frame video",
                    frames.len()
                ),
            )
        })?;
        return FrameImage::from_rgba8(frame.width(), frame.height(), frame.rgba().to_vec())
            .map_err(verify_error);
    }
    Err(ErrorInfo::new(
        ErrorCode::InvalidArgument,
        "reference must be a PNG or a supported video file",
    ))
}

fn verify_error(error: VerifyError) -> ErrorInfo {
    match error {
        VerifyError::Io { context, message } => {
            ErrorInfo::new(ErrorCode::Io, format!("{context}: {message}"))
        }
        _ => ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()),
    }
}

fn parse_frame_rate(value: &str) -> Result<FrameRate, ErrorInfo> {
    let value = value.trim();
    let (numerator, denominator) = match value.split_once('/') {
        Some((numerator, denominator)) => {
            let numerator = numerator.parse::<u32>().map_err(|_| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "invalid frame rate numerator")
            })?;
            let denominator = denominator.parse::<u32>().map_err(|_| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "invalid frame rate denominator")
            })?;
            (numerator, denominator)
        }
        None => (
            value.parse::<u32>().map_err(|_| {
                ErrorInfo::new(ErrorCode::InvalidArgument, "invalid frame rate")
            })?,
            1,
        ),
    };
    FrameRate::new(numerator, denominator).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid frame rate: {error}"),
        )
    })
}

fn parse_frame_range(value: &str) -> Result<(u64, u64), ErrorInfo> {
    let (start, end) = value.split_once(':').ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "frame range must use START:END",
        )
    })?;
    let start = start
        .parse::<u64>()
        .map_err(|_| ErrorInfo::new(ErrorCode::InvalidArgument, "invalid frame range start"))?;
    let end = end
        .parse::<u64>()
        .map_err(|_| ErrorInfo::new(ErrorCode::InvalidArgument, "invalid frame range end"))?;
    if end <= start {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "frame range end must be greater than start",
        ));
    }
    Ok((start, end))
}

fn quality_scale(quality: &str) -> Result<f32, ErrorInfo> {
    match quality.to_ascii_lowercase().as_str() {
        "final" => Ok(1.0),
        "preview" => Ok(0.5),
        "draft" => Ok(0.25),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown quality preset `{other}`; use final, preview, or draft"),
        )),
    }
}

/// Map a render quality preset to the native H.264/AAC quality (1-100).
fn native_quality(quality: &str) -> Result<u8, ErrorInfo> {
    match quality.to_ascii_lowercase().as_str() {
        "final" => Ok(85),
        "preview" => Ok(60),
        "draft" => Ok(40),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown quality preset `{other}`; use final, preview, or draft"),
        )),
    }
}

/// Encode rendered RGBA8 frames into an H.264 MP4 (AAC-LC audio when a PCM16
/// WAV soundtrack is supplied) using the native pure-Rust codecs, then publish
/// the result atomically.
pub(crate) fn encode_native_mp4(
    frames: &[ninocut_render::Frame],
    rate: FrameRate,
    quality: &str,
    audio_wav: Option<&Path>,
    output: &Path,
) -> Result<(), ErrorInfo> {
    let quality = native_quality(quality)?;
    encode_native_mp4_with_options(frames, rate, quality, None, audio_wav, output)
}

fn encode_native_mp4_with_options(
    frames: &[ninocut_render::Frame],
    rate: FrameRate,
    video_quality: u8,
    audio_bitrate_bps: Option<u32>,
    audio_wav: Option<&Path>,
    output: &Path,
) -> Result<(), ErrorInfo> {
    encode_native_mp4_with_codec(
        frames,
        rate,
        video_quality,
        audio_bitrate_bps,
        "h264",
        "aac",
        audio_wav,
        output,
    )
}

#[allow(clippy::too_many_arguments)]
fn encode_native_mp4_with_codec(
    frames: &[ninocut_render::Frame],
    rate: FrameRate,
    video_quality: u8,
    audio_bitrate_bps: Option<u32>,
    video_codec: &str,
    audio_codec: &str,
    audio_wav: Option<&Path>,
    output: &Path,
) -> Result<(), ErrorInfo> {
    if frames.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::Internal,
            "native MP4 export requires at least one frame",
        ));
    }
    if !(1..=100).contains(&video_quality) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "{} quality must be between 1 and 100, got {video_quality}",
                if video_codec.eq_ignore_ascii_case("hevc") {
                    "HEVC"
                } else if video_codec.eq_ignore_ascii_case("av1") {
                    "AV1"
                } else {
                    "H.264"
                }
            ),
        ));
    }
    let video_codec = video_codec.to_ascii_lowercase();
    if !matches!(video_codec.as_str(), "h264" | "hevc" | "av1") {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unsupported native MP4 video codec '{}'", video_codec),
        ));
    }
    let audio_codec = audio_codec.to_ascii_lowercase();
    if !matches!(audio_codec.as_str(), "aac" | "heaac") {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unsupported native MP4 audio codec '{}'", audio_codec),
        ));
    }
    if let Some(bitrate_bps) = audio_bitrate_bps {
        let (minimum_bps, label) = if audio_codec == "heaac" {
            (8_000u32, "HE-AAC")
        } else {
            (16_000u32, "AAC")
        };
        if !(minimum_bps..=192_000).contains(&bitrate_bps) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "{label} bitrate must be between {} and 192 kbps, got {} kbps",
                    minimum_bps / 1000,
                    bitrate_bps / 1000
                ),
            ));
        }
    }
    let codec_frames = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| {
            ninocut_codec::Frame::new(frame.width(), frame.height(), frame.pixels().to_vec())
                .map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("frame {index} cannot be encoded as MP4: {error}"),
                    )
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let audio = audio_wav
        .map(|path| {
            let bytes = std::fs::read(path)
                .map_err(|error| ErrorInfo::io("read MP4 audio soundtrack", error))?;
            ninocut_codec::decode_wav_pcm16(&bytes).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "MP4 audio soundtrack {} must be a PCM16 WAV file: {error}",
                        path.display()
                    ),
                )
            })
        })
        .transpose()?;
    let bytes = match video_codec.as_str() {
        "av1" => match audio.as_ref() {
            Some(audio) if audio_codec == "heaac" => {
                let bitrate_kbps = audio_bitrate_bps.map_or(96, |bitrate_bps| bitrate_bps / 1000);
                ninocut_codec::encode_av1_heaac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_kbps,
                )
            }
            Some(audio) => match audio_bitrate_bps {
                Some(bitrate_bps) => ninocut_codec::encode_av1_aac_mp4_with_bitrate(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_bps,
                ),
                None => ninocut_codec::encode_av1_aac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                ),
            },
            None => ninocut_codec::encode_av1_mp4(
                &codec_frames,
                rate.numerator,
                rate.denominator,
                video_quality,
                None,
            ),
        },
        "hevc" => match audio.as_ref() {
            Some(audio) if audio_codec == "heaac" => {
                let bitrate_kbps = audio_bitrate_bps.map_or(96, |bitrate_bps| bitrate_bps / 1000);
                ninocut_codec::encode_hevc_heaac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_kbps,
                )
            }
            Some(audio) => match audio_bitrate_bps {
                Some(bitrate_bps) => ninocut_codec::encode_hevc_aac_mp4_with_bitrate(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_bps,
                ),
                None => ninocut_codec::encode_hevc_aac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                ),
            },
            None => ninocut_codec::encode_hevc_mp4(
                &codec_frames,
                rate.numerator,
                rate.denominator,
                video_quality,
                None,
            ),
        },
        _ => match audio.as_ref() {
            Some(audio) if audio_codec == "heaac" => {
                let bitrate_kbps = audio_bitrate_bps.map_or(96, |bitrate_bps| bitrate_bps / 1000);
                ninocut_codec::encode_h264_heaac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_kbps,
                )
            }
            Some(audio) => match audio_bitrate_bps {
                Some(bitrate_bps) => ninocut_codec::encode_h264_aac_mp4_with_bitrate(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                    bitrate_bps,
                ),
                None => ninocut_codec::encode_h264_aac_mp4(
                    &codec_frames,
                    rate.numerator,
                    rate.denominator,
                    video_quality,
                    audio,
                ),
            },
            None => ninocut_codec::encode_h264_mp4(
                &codec_frames,
                rate.numerator,
                rate.denominator,
                video_quality,
                None,
            ),
        },
    }
    .map_err(|error| match error {
        ninocut_codec::CodecError::Unsupported(message) => ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("native MP4 export: {message}"),
        ),
        ninocut_codec::CodecError::Encode(message) => ErrorInfo::new(
            ErrorCode::Internal,
            format!("native MP4 export: {message}"),
        ),
        other => ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("native MP4 export: {other}"),
        ),
    })?;
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ErrorInfo::io("create MP4 output directory", error))?;
        }
    }
    let temporary = output.with_extension("mp4.tmp");
    std::fs::write(&temporary, &bytes)
        .map_err(|error| ErrorInfo::io("write MP4 output", error))?;
    if let Err(error) = std::fs::rename(&temporary, output) {
        let _ = std::fs::remove_file(&temporary);
        return Err(ErrorInfo::io("finish MP4 output", error));
    }
    Ok(())
}

fn append_warnings(target: &mut Vec<RenderWarning>, source: Vec<RenderWarning>) {
    for warning in source {
        if warning.is_blank() {
            continue;
        }
        if !target
            .iter()
            .any(|existing| existing.code == warning.code && existing.node == warning.node)
        {
            target.push(warning);
        }
    }
}

fn scene_error(error: ninocut_scene::SceneError) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, format!("scene error: {error}"))
}

fn engine_error(error: EngineError) -> ErrorInfo {
    match error {
        EngineError::Io(error) => ErrorInfo::io("render", error),
        _ => ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()),
    }
}

fn render_error(error: ninocut_render::RenderError) -> ErrorInfo {
    match error {
        ninocut_render::RenderError::Io(error) => ErrorInfo::io("write rendered frame", error),
        _ => ErrorInfo::new(ErrorCode::Internal, error.to_string()),
    }
}

fn plugin_root() -> PathBuf {
    std::env::var_os("NINOCUT_PLUGIN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_install_root().join("plugins"))
}

fn load_cli_plugin_host(
    scene: &Scene,
    frame_rate: FrameRate,
    duration_frames: u64,
    effect_fuel_limit: Option<u64>,
) -> Result<Option<CliPluginHost>, ErrorInfo> {
    if !ninocut_engine::scene_has_enabled_plugin_effects(scene) {
        return Ok(None);
    }
    CliPluginHost::load(
        scene,
        frame_rate,
        duration_frames,
        plugin_root(),
        effect_fuel_limit,
    )
    .map(Some)
}

fn plugin_host_ref(host: Option<&CliPluginHost>) -> Option<&dyn ninocut_render::PluginEffectHost> {
    host.map(|host| host as &dyn ninocut_render::PluginEffectHost)
}

fn plugin_error(error: PluginError) -> ErrorInfo {
    let code = match &error {
        PluginError::NotFound(_) => ErrorCode::NotFound,
        PluginError::AlreadyInstalled(_) => ErrorCode::InvalidState,
        PluginError::Io(_) => ErrorCode::Io,
        PluginError::Invalid(_)
        | PluginError::Checksum(_)
        | PluginError::UnsafePath(_)
        | PluginError::UnsafePackage(_)
        | PluginError::PackageLimit(_)
        | PluginError::IncompatiblePackage(_) => ErrorCode::InvalidArgument,
    };
    ErrorInfo::new(code, error.to_string())
}

fn print_ncx_inspect(report: &NcxInspectReport) {
    println!(
        "package: {} {} ({})",
        report.format, report.version, report.tag
    );
    println!("id: {}", report.id);
    println!("name: {} ({})", report.name, report.plugin_schema);
    println!(
        "effect: {} (media {})",
        report.effect.name,
        report.effect.media.as_str()
    );
    println!("package blake3: {}", report.package.blake3);
    println!("package sha256: {}", report.package.sha256);
    println!(
        "effect.wasm: {} bytes, blake3 {}",
        report.wasm.size, report.wasm.blake3
    );
    println!(
        "skills: {}; assets: {}; files: {}",
        report.skills.len(),
        report.assets.len(),
        report.files.len()
    );
}

fn print_plugins(plugins: &[InstalledPlugin]) {
    if plugins.is_empty() {
        println!("No plugins found.");
        return;
    }
    for plugin in plugins {
        let state = if plugin.record.enabled {
            "enabled"
        } else {
            "disabled"
        };
        println!(
            "{:<28} {:<12} {:<9} {}",
            plugin.record.id,
            plugin.record.version,
            state,
            plugin.manifest.effect.name
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        daemon_spawn_arguments, daemon_started_message, decode_native_audio,
        read_cached_native_media_bytes, summarize_checkpoints, write_output_atomically,
        CheckpointDocument, CHECKPOINT_SCHEMA,
    };
    use ninocut_core::Color;
    use ninocut_scene::Scene;
    use std::path::Path;

    fn temp_root(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after 1970")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-cli-main-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create temp root");
        root
    }

    #[test]
    fn daemon_spawn_arguments_do_not_include_the_token() {
        let endpoint = Path::new("/tmp/ninocut-daemon.json");
        let token = "secret-token-must-not-be-an-argument";
        let arguments = daemon_spawn_arguments(endpoint);
        assert_eq!(arguments[0], "__daemon");
        assert!(arguments.iter().any(|argument| argument == "--endpoint"));
        assert!(arguments.iter().all(|argument| argument != "--token"));
        assert!(arguments.iter().all(|argument| !argument.contains(token)));
        assert_eq!(super::daemon_mode::DAEMON_TOKEN_ENV, "NINOCUT_DAEMON_TOKEN");
    }

    #[test]
    fn daemon_started_message_uses_the_daemon_status_pid() {
        let status = serde_json::json!({"pid": 4242u32, "version": "0.0.0"});
        assert_eq!(
            daemon_started_message(&status).expect("format daemon start"),
            "NinoCut engine daemon started (pid 4242)"
        );
        let missing = serde_json::json!({"version": "0.0.0"});
        assert!(daemon_started_message(&missing).is_err());
    }

    #[test]
    fn checkpoint_summary_selects_latest_without_changing_sort_or_caps() {
        let root = temp_root("checkpoint-summary");
        let write_doc = |id: &str, label: &str, created: u64, width: f32| {
            let scene = Scene::new(width, 36.0, Color::BLACK).expect("scene");
            let document = CheckpointDocument {
                schema: CHECKPOINT_SCHEMA.to_string(),
                id: id.to_string(),
                label: label.to_string(),
                created,
                snapshot: scene.snapshot().expect("snapshot"),
            };
            let raw = serde_json::to_string_pretty(&document).expect("serialize checkpoint");
            std::fs::write(root.join(format!("{id}.json")), raw).expect("write checkpoint");
            (document, scene)
        };
        let (_old_doc, _old_scene) = write_doc("old", "Old", 10, 64.0);
        let (_newer_b, _newer_b_scene) = write_doc("newer-b", "Newer B", 20, 80.0);
        let (_newer_a, newer_a_scene) = write_doc("newer-a", "Newer A", 20, 96.0);

        let summary = summarize_checkpoints(&root).expect("summarize checkpoints");
        assert_eq!(summary.count, 3);
        assert_eq!(summary.total_count, 3);
        assert!(!summary.truncated);
        let latest = summary.latest.expect("latest checkpoint");
        assert_eq!(latest["id"], "newer-a");
        assert_eq!(latest["label"], "Newer A");
        assert_eq!(
            latest["scene_hash"],
            newer_a_scene.content_hash_hex().expect("scene hash")
        );
        assert_eq!(latest["nodes"], 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn write_output_atomically_replaces_output_without_temp_residue() {
        let root = temp_root("atomic-output");
        let output = root.join("out.json");
        write_output_atomically(&output, b"new bytes", "json").expect("atomic write");
        assert_eq!(std::fs::read(&output).unwrap(), b"new bytes");
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temporary output files remained");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn write_output_atomically_does_not_follow_precreated_temp_symlinks() {
        let root = temp_root("atomic-symlink");
        let output = root.join("out.json");
        let victim = root.join("victim.txt");
        std::fs::write(&victim, b"victim untouched").unwrap();
        let legacy_temp = output.with_extension("json.tmp");
        std::os::unix::fs::symlink(&victim, &legacy_temp).unwrap();
        write_output_atomically(&output, b"new bytes", "json").expect("atomic write");
        assert_eq!(std::fs::read(&output).unwrap(), b"new bytes");
        assert_eq!(std::fs::read(&victim).unwrap(), b"victim untouched");
        assert!(std::fs::symlink_metadata(&legacy_temp)
            .unwrap()
            .file_type()
            .is_symlink());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn native_media_source_cache_reuses_bytes_and_caches_errors() {
        let root = temp_root("native-cache");
        let path = root.join("tone.wav");
        let samples: Vec<i16> = (0..800).map(|index| ((index * 7) % 256) as i16).collect();
        let audio = ninocut_codec::AudioBuffer::new(8_000, 1, samples).expect("audio");
        let bytes = ninocut_codec::encode_wav_pcm16(&audio).expect("encode WAV");
        std::fs::write(&path, &bytes).expect("write WAV");

        let mut cache: Option<Result<Vec<u8>, String>> = None;
        let first = read_cached_native_media_bytes(&mut cache, &path)
            .as_ref()
            .map(|bytes| bytes.to_vec())
            .expect("first read");
        assert_eq!(first, bytes);
        std::fs::write(&path, b"changed").expect("overwrite WAV");
        let second = read_cached_native_media_bytes(&mut cache, &path)
            .as_ref()
            .map(|bytes| bytes.to_vec())
            .expect("cached read");
        assert_eq!(second, bytes);
        std::fs::remove_file(&path).expect("remove WAV");
        let third = read_cached_native_media_bytes(&mut cache, &path)
            .as_ref()
            .map(|bytes| bytes.to_vec())
            .expect("cached read after removal");
        assert_eq!(third, bytes);

        let missing = root.join("missing.wav");
        let mut missing_cache: Option<Result<Vec<u8>, String>> = None;
        let first_error = read_cached_native_media_bytes(&mut missing_cache, &missing)
            .as_ref()
            .err()
            .expect("missing file")
            .to_string();
        std::fs::write(&missing, &bytes).expect("create missing file");
        let second_error = read_cached_native_media_bytes(&mut missing_cache, &missing)
            .as_ref()
            .err()
            .expect("cached missing file error")
            .to_string();
        assert_eq!(first_error, second_error);
        assert!(first_error.contains("missing.wav"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn decode_native_audio_reuses_cached_probe_info() {
        let samples: Vec<i16> = (0..800).map(|index| ((index * 3) % 200) as i16).collect();
        let audio = ninocut_codec::AudioBuffer::new(8_000, 1, samples.clone()).expect("audio");
        let bytes = ninocut_codec::encode_wav_pcm16(&audio).expect("encode WAV");
        let info = ninocut_codec::probe_media(&bytes).expect("probe WAV");
        let decoded = decode_native_audio(info.container, &bytes, Some(&info))
            .expect("decode WAV")
            .expect("WAV audio");
        assert_eq!(decoded.sample_rate(), 8_000);
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.samples(), samples.as_slice());
    }
}
