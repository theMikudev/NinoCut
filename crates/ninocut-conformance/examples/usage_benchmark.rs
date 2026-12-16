//! Automated usage benchmark for NinoCut CLI processes.
//!
//! Example:
//! `cargo run -q --release -p ninocut-conformance --example usage_benchmark -- --exe target/release/ninocut.exe --version v1.0.0 --json-out docs/usage-benchmark.json --svg-out docs/usage-benchmark.svg --counts 10,50,100 --warmup-seconds 3 --sample-seconds 4`

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_conformance::usage_benchmark::{
    aggregate_measurement, format_mib, render_usage_svg, CountResult, MeasurementSample,
    RunnerInfo, UsageBenchmarkReport, UsageMeasurement,
};
use ninocut_core::{Color, NodeId, Time, Vec2, Vec3};
use ninocut_scene::{Node, NodeKind, Scene};

const USAGE: &str = "usage: usage_benchmark --exe <PATH> [--version <TAG>] [--json-out <PATH>] [--svg-out <PATH>] [--counts <N,N,...>] [--warmup-seconds <N>] [--sample-seconds <N>]";
const IDLE_READY_TIMEOUT: Duration = Duration::from_secs(60);
const ACTIVE_READY_TIMEOUT: Duration = Duration::from_secs(120);
const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
const DAEMON_TOKEN: &str = "bench-token";
const CAPTURE_RANGE: &str = "0:1000000";

struct Args {
    exe: PathBuf,
    version: String,
    json_out: PathBuf,
    svg_out: PathBuf,
    counts: Vec<u32>,
    warmup_seconds: u64,
    sample_seconds: u64,
}

fn parse_args<I: IntoIterator<Item = String>>(raw_args: I) -> Result<Args, String> {
    let mut exe = None;
    let mut version = "v0.0.0".to_string();
    let mut json_out = PathBuf::from("docs/usage-benchmark.json");
    let mut svg_out = PathBuf::from("docs/usage-benchmark.svg");
    let mut counts = vec![10, 50, 100];
    let mut warmup_seconds = 3u64;
    let mut sample_seconds = 4u64;

    let mut values = raw_args.into_iter();
    while let Some(flag) = values.next() {
        match flag.as_str() {
            "--exe" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--exe needs a path".to_string())?;
                exe = Some(PathBuf::from(value));
            }
            "--version" => {
                version = values
                    .next()
                    .ok_or_else(|| "--version needs a release tag".to_string())?;
            }
            "--json-out" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--json-out needs a path".to_string())?;
                json_out = PathBuf::from(value);
            }
            "--svg-out" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--svg-out needs a path".to_string())?;
                svg_out = PathBuf::from(value);
            }
            "--counts" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--counts needs a comma-separated list".to_string())?;
                counts = parse_counts(&value)?;
            }
            "--warmup-seconds" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--warmup-seconds needs a value".to_string())?;
                warmup_seconds = value
                    .parse::<u64>()
                    .map_err(|error| format!("invalid --warmup-seconds: {error}"))?;
            }
            "--sample-seconds" => {
                let value = values
                    .next()
                    .ok_or_else(|| "--sample-seconds needs a value".to_string())?;
                sample_seconds = value
                    .parse::<u64>()
                    .map_err(|error| format!("invalid --sample-seconds: {error}"))?;
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }

    if sample_seconds == 0 {
        return Err("--sample-seconds must be greater than zero".to_string());
    }
    let exe = exe.ok_or_else(|| "--exe is required".to_string())?;
    Ok(Args {
        exe,
        version,
        json_out,
        svg_out,
        counts,
        warmup_seconds,
        sample_seconds,
    })
}

fn parse_counts(raw: &str) -> Result<Vec<u32>, String> {
    let mut counts = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return Err("--counts contains an empty entry".to_string());
        }
        let value = trimmed
            .parse::<u32>()
            .map_err(|error| format!("invalid count {trimmed}: {error}"))?;
        if value == 0 {
            return Err("--counts values must be greater than zero".to_string());
        }
        if counts.contains(&value) {
            return Err(format!("--counts contains duplicate value {value}"));
        }
        counts.push(value);
    }
    if counts.is_empty() {
        return Err("--counts needs at least one value".to_string());
    }
    Ok(counts)
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args
        .iter()
        .any(|argument| argument == "--help" || argument == "-h")
    {
        eprintln!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(raw_args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("usage-benchmark: {error}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !args.exe.is_file() {
        eprintln!(
            "usage-benchmark: executable not found: {}",
            args.exe.display()
        );
        return ExitCode::from(2);
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("usage-benchmark: {error}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &Args) -> Result<(), String> {
    let root = TempRoot::create()?;
    let scene_path = root.path().join("scene.json");
    fs::write(&scene_path, build_scene()?)
        .map_err(|error| format!("write {}: {error}", scene_path.display()))?;
    let sessions_dir = root.path().join(".sessions");
    let session_id = "usage-benchmark";
    let start_session = Command::new(&args.exe)
        .args([
            "session",
            "start",
            "--folder",
            root.path()
                .to_str()
                .ok_or_else(|| "temp root path is not UTF-8".to_string())?,
            "--id",
            session_id,
            "--json",
        ])
        .env("NINOCUT_SESSIONS_DIR", &sessions_dir)
        .output()
        .map_err(|error| format!("start benchmark session: {error}"))?;
    if !start_session.status.success() {
        return Err(format!(
            "start benchmark session failed: {}",
            String::from_utf8_lossy(&start_session.stdout)
        ));
    }
    let (runner, logical_cpus) = collect_runner_info()?;
    eprintln!(
        "usage-benchmark: runner {} {} with {} logical CPUs and {} MiB RAM",
        runner.os,
        runner.arch,
        runner.cpu_threads,
        format_mib(runner.total_ram_bytes)
    );

    let mut results = Vec::with_capacity(args.counts.len());
    for &count in &args.counts {
        eprintln!("usage-benchmark: {count} instances: idle round");
        let idle = measure_idle(
            args,
            root.path(),
            count,
            logical_cpus,
        )?;
        eprintln!("usage-benchmark: {count} instances: active round");
        let active = measure_active(
            args,
            root.path(),
            &sessions_dir,
            session_id,
            &scene_path,
            count,
            logical_cpus,
        )?;
        results.push(CountResult {
            instances: count,
            idle,
            active,
        });
    }

    let generated_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let report = UsageBenchmarkReport::new(
        args.version.clone(),
        resolve_source_commit(),
        generated_unix,
        runner,
        args.counts.clone(),
        results,
    );
    let mut json = serde_json::to_string_pretty(&report)
        .map_err(|error| format!("serialize report JSON: {error}"))?;
    json.push('\n');
    write_output(&args.json_out, &json)?;
    let svg = render_usage_svg(&report);
    write_output(&args.svg_out, &svg)?;
    for line in report.summary_lines() {
        eprintln!("{line}");
    }
    let stop_session = Command::new(&args.exe)
        .args(["session", "stop", "--id", session_id, "--json"])
        .env("NINOCUT_SESSIONS_DIR", &sessions_dir)
        .output()
        .map_err(|error| format!("stop benchmark session: {error}"))?;
    if !stop_session.status.success() {
        return Err(format!(
            "stop benchmark session failed: {}",
            String::from_utf8_lossy(&stop_session.stdout)
        ));
    }
    eprintln!(
        "usage-benchmark: wrote {} and {}",
        args.json_out.display(),
        args.svg_out.display()
    );
    Ok(())
}

fn write_output(path: &Path, contents: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create directory {}: {error}", parent.display()))?;
        }
    }
    fs::write(path, contents).map_err(|error| format!("write {}: {error}", path.display()))
}

fn resolve_source_commit() -> Option<String> {
    for key in ["GITHUB_SHA", "NINOCUT_SOURCE_COMMIT"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn collect_runner_info() -> Result<(RunnerInfo, u32), String> {
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    system.refresh_cpu_usage();
    let logical_cpus = system.cpus().len().max(1) as u32;
    Ok((
        RunnerInfo {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_threads: logical_cpus,
            total_ram_bytes: system.total_memory(),
        },
        logical_cpus,
    ))
}

fn build_scene() -> Result<String, String> {
    let mut scene = Scene::new(320.0, 180.0, Color::from_srgba8(10, 14, 22, 255))
        .map_err(|error| format!("build scene: {error}"))?;
    let duration = Time::new(4, 1).map_err(|error| format!("scene duration: {error}"))?;

    let panel_id = NodeId::new("panel").map_err(|error| format!("scene node id: {error}"))?;
    let mut panel = Node::rect(panel_id.clone(), Vec2::new(140.0, 80.0));
    panel.material.fill = Some(Color::from_srgba8(63, 185, 80, 255));
    panel.transform.position = Vec3::new(20.0, 40.0, 0.0);
    scene
        .add_node(panel)
        .map_err(|error| format!("add scene node: {error}"))?;
    let panel_from = Vec3::new(20.0, 40.0, 0.0);
    let panel_to = Vec3::new(150.0, 60.0, 0.0);
    let panel_clip = motion_clip("panel-move", panel_from, panel_to, duration)?;
    scene
        .attach_animation(&panel_id, panel_clip)
        .map_err(|error| format!("attach panel animation: {error}"))?;

    let orb_id = NodeId::new("orb").map_err(|error| format!("scene node id: {error}"))?;
    let mut orb = Node::new(orb_id.clone(), NodeKind::ellipse(Vec2::new(60.0, 60.0)));
    orb.material.fill = Some(Color::from_srgba8(247, 129, 102, 235));
    orb.transform.position = Vec3::new(230.0, 70.0, 0.0);
    scene
        .add_node(orb)
        .map_err(|error| format!("add scene node: {error}"))?;
    let orb_from = Vec3::new(230.0, 70.0, 0.0);
    let orb_to = Vec3::new(120.0, 100.0, 0.0);
    let orb_clip = motion_clip("orb-move", orb_from, orb_to, duration)?;
    scene
        .attach_animation(&orb_id, orb_clip)
        .map_err(|error| format!("attach orb animation: {error}"))?;

    let accent_id = NodeId::new("accent").map_err(|error| format!("scene node id: {error}"))?;
    let mut accent = Node::rect(accent_id, Vec2::new(40.0, 30.0));
    accent.material.fill = Some(Color::from_srgba8(88, 166, 255, 220));
    accent.transform.position = Vec3::new(260.0, 20.0, 0.0);
    scene
        .add_node(accent)
        .map_err(|error| format!("add scene node: {error}"))?;

    scene
        .to_json_pretty()
        .map_err(|error| format!("serialize scene: {error}"))
}

fn motion_clip(
    id: &str,
    from: Vec3,
    to: Vec3,
    duration: Time,
) -> Result<AnimationClip, String> {
    let clip_id = ClipId::new(id).map_err(|error| format!("clip id: {error}"))?;
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(from)),
            Keyframe::new(duration, AnimValue::vec3(to)),
        ],
    )
    .map_err(|error| format!("animation channel: {error}"))?;
    let mut clip = AnimationClip::new(clip_id, id, duration)
        .map_err(|error| format!("animation clip: {error}"))?;
    clip.add_channel(channel)
        .map_err(|error| format!("add animation channel: {error}"))?;
    Ok(clip)
}

struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    fn create() -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ninocut-usage-benchmark-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path)
            .map_err(|error| format!("create temp root {}: {error}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        remove_dir_all_with_retry(&self.path);
    }
}

struct RoundGuard {
    children: Vec<Child>,
    remove_dirs: Vec<PathBuf>,
}

impl RoundGuard {
    fn new(remove_dir: PathBuf) -> Self {
        Self {
            children: Vec::new(),
            remove_dirs: vec![remove_dir],
        }
    }

    fn spawn(&mut self, command: &mut Command, label: &str) -> Result<(), String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command
            .spawn()
            .map_err(|error| format!("spawn {label}: {error}"))?;
        self.children.push(child);
        Ok(())
    }

    fn pids(&self) -> Vec<u32> {
        self.children.iter().map(Child::id).collect()
    }
}

impl Drop for RoundGuard {
    fn drop(&mut self) {
        for child in &mut self.children {
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                }
            }
        }
        for child in &mut self.children {
            let _ = child.wait();
        }
        for dir in &self.remove_dirs {
            remove_dir_all_with_retry(dir);
        }
    }
}

fn remove_dir_all_with_retry(path: &Path) {
    for attempt in 0..5 {
        if !path.exists() {
            return;
        }
        match fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(_) if attempt < 4 => thread::sleep(Duration::from_millis(100)),
            Err(_) => return,
        }
    }
}

fn measure_idle(
    args: &Args,
    root: &Path,
    count: u32,
    logical_cpus: u32,
) -> Result<UsageMeasurement, String> {
    let round_dir = root.join(format!("idle-{count}"));
    fs::create_dir_all(&round_dir)
        .map_err(|error| format!("create {}: {error}", round_dir.display()))?;
    let mut guard = RoundGuard::new(round_dir.clone());
    let endpoints: Vec<PathBuf> = (0..count)
        .map(|index| round_dir.join(format!("endpoint-{index}.json")))
        .collect();
    for (index, endpoint) in endpoints.iter().enumerate() {
        let mut command = Command::new(&args.exe);
        command
            .arg("__daemon")
            .arg("--endpoint")
            .arg(endpoint)
            .arg("--token")
            .arg(DAEMON_TOKEN);
        guard.spawn(&mut command, &format!("idle instance {}", index + 1))?;
    }
    wait_for_ready(
        &mut guard,
        IDLE_READY_TIMEOUT,
        "idle daemon",
        || endpoints.iter().all(|path| endpoint_ready(path)),
    )?;
    warmup_and_check(&mut guard, args.warmup_seconds, "idle warmup")?;
    let measurement = sample_round(&mut guard, count, args.sample_seconds, logical_cpus)?;
    Ok(measurement)
}

fn measure_active(
    args: &Args,
    root: &Path,
    sessions_dir: &Path,
    session_id: &str,
    scene_path: &Path,
    count: u32,
    logical_cpus: u32,
) -> Result<UsageMeasurement, String> {
    let round_dir = root.join(format!("active-{count}"));
    fs::create_dir_all(&round_dir)
        .map_err(|error| format!("create {}: {error}", round_dir.display()))?;
    let mut guard = RoundGuard::new(round_dir.clone());
    let mut outputs = Vec::with_capacity(count as usize);
    for index in 0..count {
        let output_dir = round_dir.join(format!("out-{index}"));
        fs::create_dir_all(&output_dir)
            .map_err(|error| format!("create {}: {error}", output_dir.display()))?;
        let mut command = Command::new(&args.exe);
        command
            .env("NINOCUT_SESSIONS_DIR", sessions_dir)
            .arg("capture")
            .arg("--session-id")
            .arg(session_id)
            .arg("--project")
            .arg(scene_path)
            .arg("--range")
            .arg(CAPTURE_RANGE)
            .arg("--output")
            .arg(&output_dir)
            .arg("--backend")
            .arg("cpu")
            .arg("--fps")
            .arg("30")
            .arg("--json");
        guard.spawn(&mut command, &format!("active instance {}", index + 1))?;
        outputs.push(output_dir);
    }
    wait_for_ready(
        &mut guard,
        ACTIVE_READY_TIMEOUT,
        "active capture",
        || outputs.iter().all(|dir| dir_has_png(dir)),
    )?;
    warmup_and_check(&mut guard, args.warmup_seconds, "active warmup")?;
    let measurement = sample_round(&mut guard, count, args.sample_seconds, logical_cpus)?;
    Ok(measurement)
}

fn endpoint_ready(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && metadata.len() > 0,
        Err(_) => false,
    }
}

fn dir_has_png(directory: &Path) -> bool {
    match fs::read_dir(directory) {
        Ok(entries) => entries.flatten().any(|entry| {
            let path = entry.path();
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension.eq_ignore_ascii_case("png"))
                    .unwrap_or(false)
        }),
        Err(_) => false,
    }
}

fn exited_child(guard: &mut RoundGuard) -> Result<Option<(usize, std::process::ExitStatus)>, String> {
    for (index, child) in guard.children.iter_mut().enumerate() {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some((index, status))),
            Ok(None) => {}
            Err(error) => {
                return Err(format!("poll instance {}: {error}", index + 1));
            }
        }
    }
    Ok(None)
}

fn check_children_alive(guard: &mut RoundGuard, stage: &str) -> Result<(), String> {
    if let Some((index, status)) = exited_child(guard)? {
        return Err(format!(
            "benchmark instance {} exited during {stage} ({status})",
            index + 1
        ));
    }
    Ok(())
}

fn wait_for_ready(
    guard: &mut RoundGuard,
    timeout: Duration,
    label: &str,
    ready: impl Fn() -> bool,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if let Some((index, status)) = exited_child(guard)? {
            return Err(format!(
                "{label} instance {} exited before becoming ready ({status})",
                index + 1
            ));
        }
        if ready() {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "timed out after {}s waiting for all {label} instances to become ready",
                timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn warmup_and_check(guard: &mut RoundGuard, warmup_seconds: u64, stage: &str) -> Result<(), String> {
    if warmup_seconds > 0 {
        thread::sleep(Duration::from_secs(warmup_seconds));
    }
    check_children_alive(guard, stage)
}

fn sample_round(
    guard: &mut RoundGuard,
    instances: u32,
    sample_seconds: u64,
    logical_cpus: u32,
) -> Result<UsageMeasurement, String> {
    let pids = guard.pids();
    let sample_count = sample_seconds.saturating_mul(2).max(1);
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    system.refresh_memory();
    system.refresh_cpu_usage();

    let mut samples = Vec::with_capacity(sample_count as usize);
    for _ in 0..sample_count {
        thread::sleep(SAMPLE_INTERVAL);
        system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
        system.refresh_memory();
        system.refresh_cpu_usage();
        let mut alive = 0u32;
        let mut rss_total = 0u64;
        let mut process_cpu_sum = 0.0f64;
        for pid in &pids {
            if let Some(process) = system.process(sysinfo::Pid::from_u32(*pid)) {
                if !process.exists() {
                    continue;
                }
                alive += 1;
                rss_total = rss_total.saturating_add(process.memory());
                let cpu_usage = f64::from(process.cpu_usage());
                if cpu_usage.is_finite() && cpu_usage > 0.0 {
                    process_cpu_sum += cpu_usage;
                }
            }
        }
        samples.push(MeasurementSample {
            rss_total_bytes: rss_total,
            cpu_process_percent_sum: process_cpu_sum,
            cpu_system_percent: f64::from(system.global_cpu_usage()),
            alive,
        });
    }

    let gpu_memory_bytes = probe_gpu_memory_bytes();
    let measurement = aggregate_measurement(instances, logical_cpus, gpu_memory_bytes, &samples);
    if measurement.alive < instances {
        if let Some((index, status)) = exited_child(guard)? {
            return Err(format!(
                "benchmark instance {} exited during sampling ({status})",
                index + 1
            ));
        }
        return Err(format!(
            "only {} of {} benchmark instances were alive during sampling",
            measurement.alive, instances
        ));
    }
    Ok(measurement)
}

fn probe_gpu_memory_bytes() -> Option<u64> {
    if let Some(bytes) = probe_nvidia_smi() {
        return Some(bytes);
    }
    probe_windows_gpu_memory()
}

fn probe_nvidia_smi() -> Option<u64> {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.used",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut total_mib = 0.0f64;
    let mut saw_value = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = trimmed.parse::<f64>().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        total_mib += value;
        saw_value = true;
    }
    if !saw_value {
        return None;
    }
    let bytes = (total_mib * 1024.0 * 1024.0).round();
    if bytes.is_finite() && bytes >= 0.0 && bytes <= u64::MAX as f64 {
        Some(bytes as u64)
    } else {
        None
    }
}

#[cfg(windows)]
fn probe_windows_gpu_memory() -> Option<u64> {
    let script = "$items = Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUAdapterMemory -ErrorAction Stop; $sum = ($items | Measure-Object -Property DedicatedUsage -Sum).Sum; if ($null -ne $sum) { [string][uint64]$sum }";
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse::<u64>().ok()
}

#[cfg(not(windows))]
fn probe_windows_gpu_memory() -> Option<u64> {
    None
}
