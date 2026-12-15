//! Hidden daemon mode and the real render executor.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ninocut_daemon::{
    DaemonConfig, DaemonServer, JobExecutor, JobReporter, RenderJob,
};
use ninocut_engine::RenderOptions;
use ninocut_video::{ExportProfile, Ffmpeg, VideoEncoder};

use crate::{load_input, parse_frame_range, resolve_frame_rate, select_renderer, LoadedInput};

pub fn maybe_run() -> Option<ExitCode> {
    let mut args = std::env::args_os();
    let _program = args.next();
    if args.next().as_deref() != Some(OsStr::new("__daemon")) {
        return None;
    }
    let rest: Vec<String> = args
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    Some(run_daemon(&rest))
}

fn run_daemon(args: &[String]) -> ExitCode {
    let mut endpoint = None;
    let mut token = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--endpoint" if index + 1 < args.len() => {
                endpoint = Some(PathBuf::from(&args[index + 1]));
                index += 2;
            }
            "--token" if index + 1 < args.len() => {
                token = Some(args[index + 1].clone());
                index += 2;
            }
            _ => {
                eprintln!("ninocut daemon: unknown argument `{}`", args[index]);
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(endpoint) = endpoint else {
        eprintln!("ninocut daemon: --endpoint is required");
        return ExitCode::FAILURE;
    };
    let Some(token) = token else {
        eprintln!("ninocut daemon: --token is required");
        return ExitCode::FAILURE;
    };
    let bind = match "127.0.0.1:0".parse() {
        Ok(bind) => bind,
        Err(error) => {
            eprintln!("ninocut daemon: invalid bind address: {error}");
            return ExitCode::FAILURE;
        }
    };
    let server = DaemonServer::new(
        DaemonConfig {
            bind,
            endpoint_file: Some(endpoint),
            token,
        },
        Arc::new(RenderExecutor),
    );
    match server.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ninocut daemon: {error}");
            ExitCode::FAILURE
        }
    }
}

struct RenderExecutor;

impl JobExecutor for RenderExecutor {
    fn execute(&self, job: RenderJob, reporter: JobReporter) -> Result<(), String> {
        let input = load_input(Path::new(&job.project)).map_err(|error| error.message)?;
        let LoadedInput {
            scene,
            assets,
            fps: project_fps,
            ..
        } = input;
        let fps_value = job.settings.get("fps").and_then(|value| value.as_str());
        let frame_rate =
            resolve_frame_rate(fps_value, project_fps).map_err(|error| error.message)?;
        let (start, end) = match job.settings.get("frames").and_then(|value| value.as_str()) {
            Some(range) => parse_frame_range(range).map_err(|error| error.message)?,
            None => (0, 1),
        };
        if end <= start {
            return Err("frame range must not be empty".to_string());
        }
        let width = job
            .settings
            .get("width")
            .and_then(|value| value.as_u64())
            .map(|value| value as u32)
            .unwrap_or_else(|| scene.width().round().max(1.0) as u32);
        let height = job
            .settings
            .get("height")
            .and_then(|value| value.as_u64())
            .map(|value| value as u32)
            .unwrap_or_else(|| scene.height().round().max(1.0) as u32);
        let backend = job
            .settings
            .get("backend")
            .and_then(|value| value.as_str())
            .unwrap_or("auto");
        let renderer = select_renderer(backend).map_err(|error| error.message)?;
        let options = RenderOptions {
            width: Some(width),
            height: Some(height),
            backend: renderer.backend(),
        };
        let output = PathBuf::from(&job.output);
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("create output directory: {error}"))?;
            }
        }
        let extension = output
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();
        let total = end - start;

        if extension == "png" {
            if total != 1 {
                return Err("PNG output requires exactly one frame".to_string());
            }
            let rendered = renderer
                .render(&scene, &assets, start, frame_rate, options)
                .map_err(|error| error.to_string())?;
            rendered
                .frame
                .save_png(&output)
                .map_err(|error| error.to_string())?;
        } else if extension == "mp4" {
            let ffmpeg = Ffmpeg::find().map_err(|error| error.to_string())?;
            let profile = ExportProfile::new(width, height, frame_rate);
            let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &output)
                .map_err(|error| error.to_string())?;
            for (offset, frame_index) in (start..end).enumerate() {
                if reporter.is_cancelled() {
                    return Ok(());
                }
                reporter.set_progress((offset as f32) / total.max(1) as f32);
                let rendered = renderer
                    .render(&scene, &assets, frame_index, frame_rate, options)
                    .map_err(|error| error.to_string())?;
                encoder
                    .write_frame(&rendered.frame)
                    .map_err(|error| error.to_string())?;
            }
            encoder.finish().map_err(|error| error.to_string())?;
        } else {
            return Err(format!("unsupported output extension `{extension}`"));
        }
        reporter.set_progress(1.0);
        Ok(())
    }
}