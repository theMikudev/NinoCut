//! Hidden daemon mode and the real render executor.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ninocut_daemon::{
    DaemonConfig, DaemonServer, JobExecutor, JobReporter, RenderJob,
};
use ninocut_engine::RenderOptions;

use crate::{load_input, parse_frame_range, resolve_frame_rate, select_renderer, LoadedInput};

/// Environment variable carrying the daemon bearer token to the hidden child process.
pub(crate) const DAEMON_TOKEN_ENV: &str = "NINOCUT_DAEMON_TOKEN";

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
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--endpoint" if index + 1 < args.len() => {
                endpoint = Some(PathBuf::from(&args[index + 1]));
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
    let Some(token) = std::env::var(DAEMON_TOKEN_ENV)
        .ok()
        .filter(|value| !value.is_empty())
    else {
        eprintln!("ninocut daemon: {DAEMON_TOKEN_ENV} is required");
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

trait RenderControl {
    fn is_cancelled(&self) -> bool;
    fn set_progress(&self, progress: f32);
}

impl RenderControl for JobReporter {
    fn is_cancelled(&self) -> bool {
        JobReporter::is_cancelled(self)
    }

    fn set_progress(&self, progress: f32) {
        JobReporter::set_progress(self, progress);
    }
}

struct RenderExecutor;

impl JobExecutor for RenderExecutor {
    fn execute(&self, job: RenderJob, reporter: JobReporter) -> Result<(), String> {
        self.execute_render(job, &reporter)
    }
}

impl RenderExecutor {
    fn execute_render(&self, job: RenderJob, control: &dyn RenderControl) -> Result<(), String> {
        if control.is_cancelled() {
            return Ok(());
        }
        let input = load_input(Path::new(&job.project)).map_err(|error| error.message)?;
        let LoadedInput {
            scene,
            assets,
            fps: project_fps,
            ..
        } = input;
        if control.is_cancelled() {
            return Ok(());
        }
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
            motion_blur: None,
        };
        let output = PathBuf::from(&job.output);
        let extension = output
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("mp4")
            .to_ascii_lowercase();
        let total = end - start;
        if control.is_cancelled() {
            return Ok(());
        }

        if extension == "png" {
            if total != 1 {
                return Err("PNG output requires exactly one frame".to_string());
            }
            if control.is_cancelled() {
                return Ok(());
            }
            let rendered = renderer
                .render(&scene, &assets, start, frame_rate, options)
                .map_err(|error| error.to_string())?;
            if control.is_cancelled() {
                return Ok(());
            }
            ensure_output_parent(&output)?;
            if control.is_cancelled() {
                return Ok(());
            }
            rendered
                .frame
                .save_png(&output)
                .map_err(|error| error.to_string())?;
        } else if extension == "mp4" {
            let mut frames = Vec::new();
            for (offset, frame_index) in (start..end).enumerate() {
                if control.is_cancelled() {
                    return Ok(());
                }
                control.set_progress((offset as f32) / total.max(1) as f32);
                let rendered = renderer
                    .render(&scene, &assets, frame_index, frame_rate, options)
                    .map_err(|error| error.to_string())?;
                if control.is_cancelled() {
                    return Ok(());
                }
                frames.push(rendered.frame);
            }
            if control.is_cancelled() {
                return Ok(());
            }
            ensure_output_parent(&output)?;
            if control.is_cancelled() {
                return Ok(());
            }
            crate::encode_native_mp4(&frames, frame_rate, "final", None, &output)
                .map_err(|error| error.message)?;
        } else {
            return Err(format!("unsupported output extension `{extension}`"));
        }
        if control.is_cancelled() {
            return Ok(());
        }
        control.set_progress(1.0);
        Ok(())
    }
}

fn ensure_output_parent(output: &Path) -> Result<(), String> {
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create output directory: {error}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::{RenderControl, RenderExecutor};
    use ninocut_core::Color;
    use ninocut_daemon::RenderJob;
    use ninocut_scene::Scene;

    struct ScriptedControl {
        checks: AtomicUsize,
        cancel_after: usize,
        cancel_on_progress: AtomicBool,
        cancelled: AtomicBool,
        progress: Mutex<Vec<f32>>,
    }

    impl ScriptedControl {
        fn new(cancel_after: usize) -> Self {
            Self {
                checks: AtomicUsize::new(0),
                cancel_after,
                cancel_on_progress: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                progress: Mutex::new(Vec::new()),
            }
        }
    }

    impl RenderControl for ScriptedControl {
        fn is_cancelled(&self) -> bool {
            let checks = self.checks.fetch_add(1, Ordering::SeqCst) + 1;
            checks >= self.cancel_after || self.cancelled.load(Ordering::SeqCst)
        }

        fn set_progress(&self, progress: f32) {
            self.progress.lock().expect("progress lock").push(progress);
            if self.cancel_on_progress.load(Ordering::SeqCst) && progress >= 0.25 {
                self.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    fn scene_file(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-daemon-mode-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("temp root");
        let scene = Scene::new(16.0, 16.0, Color::BLACK).expect("scene");
        let scene_path = root.join("scene.json");
        std::fs::write(
            &scene_path,
            scene.to_json_pretty().expect("serialize scene"),
        )
        .expect("write scene");
        scene_path
    }

    fn job(scene_path: &std::path::Path, output: &std::path::Path, frames: &str) -> RenderJob {
        RenderJob {
            project: scene_path.to_string_lossy().to_string(),
            output: output.to_string_lossy().to_string(),
            settings: serde_json::json!({
                "frames": frames,
                "width": 16,
                "height": 16,
                "backend": "cpu",
            }),
        }
    }

    #[test]
    fn png_render_cancelled_after_frame_does_not_write_output() {
        let scene_path = scene_file("png-cancel");
        let root = scene_path.parent().expect("scene root");
        let output = root.join("cancelled.png");
        // Checks: 1 before load, 2 after load, 3 before extension branch,
        // 4 before render, 5 after render (before parent creation/write).
        let control = ScriptedControl::new(5);
        let result = RenderExecutor.execute_render(
            job(&scene_path, &output, "0:1"),
            &control,
        );
        assert!(result.is_ok(), "cancelled PNG render: {result:?}");
        assert!(!output.exists(), "cancelled PNG output must not be written");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn png_render_cancelled_before_start_skips_work() {
        let scene_path = scene_file("png-pre-cancel");
        let root = scene_path.parent().expect("scene root");
        let output = root.join("pre-cancelled.png");
        let control = ScriptedControl::new(1);
        let result = RenderExecutor.execute_render(
            job(&scene_path, &output, "0:1"),
            &control,
        );
        assert!(result.is_ok(), "pre-cancelled PNG render: {result:?}");
        assert!(!output.exists(), "pre-cancelled PNG output must not be written");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mp4_render_stops_between_frames_without_writing_output() {
        let scene_path = scene_file("mp4-cancel");
        let root = scene_path.parent().expect("scene root");
        let output = root.join("cancelled.mp4");
        let control = ScriptedControl::new(usize::MAX);
        control.cancel_on_progress.store(true, Ordering::SeqCst);
        let result = RenderExecutor.execute_render(
            job(&scene_path, &output, "0:4"),
            &control,
        );
        assert!(result.is_ok(), "cancelled MP4 render: {result:?}");
        assert!(!output.exists(), "cancelled MP4 output must not be written");
        let progress = control.progress.lock().expect("progress lock").clone();
        assert_eq!(progress, vec![0.0, 0.25]);
        let _ = std::fs::remove_dir_all(root);
    }
}
