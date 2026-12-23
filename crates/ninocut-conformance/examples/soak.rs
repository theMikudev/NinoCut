//! Long-running CPU render soak with periodic machine-readable evidence.
//!
//! Example:
//! `cargo run -p ninocut-conformance --example soak -- --seconds 7200 \
//!   --report docs/soak-report.json`

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ninocut_anim::{ClipId, fade_in};
use ninocut_core::{Color, FrameRate, NodeId, Time, Vec2};
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::Backend;
use ninocut_scene::{Node, NodeKind, Scene};
use serde_json::{json, Value};

struct Args {
    seconds: u64,
    report: PathBuf,
    width: Option<u32>,
    height: Option<u32>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        seconds: 7200,
        report: PathBuf::from("docs/soak-report.json"),
        width: None,
        height: None,
    };
    let mut values = std::env::args().skip(1);
    while let Some(flag) = values.next() {
        match flag.as_str() {
            "--seconds" => {
                args.seconds = values
                    .next()
                    .ok_or("--seconds needs a value")?
                    .parse()
                    .map_err(|error| format!("invalid --seconds: {error}"))?;
            }
            "--report" => {
                args.report = PathBuf::from(values.next().ok_or("--report needs a path")?);
            }
            "--width" => {
                args.width = Some(
                    values
                        .next()
                        .ok_or("--width needs a value")?
                        .parse()
                        .map_err(|error| format!("invalid --width: {error}"))?,
                );
            }
            "--height" => {
                args.height = Some(
                    values
                        .next()
                        .ok_or("--height needs a value")?
                        .parse()
                        .map_err(|error| format!("invalid --height: {error}"))?,
                );
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(args)
}

fn scenes() -> Result<Vec<(String, Scene)>, String> {
    let rate = FrameRate::new(30, 1).map_err(|error| error.to_string())?;
    let mut animated = Scene::new(320.0, 180.0, Color::from_srgba8(12, 16, 24, 255))
        .map_err(|error| error.to_string())?;
    let box_id = NodeId::new("box").map_err(|error| error.to_string())?;
    let mut rect = Node::rect(box_id.clone(), Vec2::new(180.0, 100.0));
    rect.material.fill = Some(Color::from_srgba8(40, 200, 120, 255));
    rect.transform.position = ninocut_core::Vec3::new(20.0, 30.0, 0.0);
    animated.add_node(rect).map_err(|error| error.to_string())?;
    let clip = fade_in(
        ClipId::new("fade").map_err(|error| error.to_string())?,
        Time::ZERO,
        Time::new(4, 1).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    animated
        .attach_animation(&box_id, clip)
        .map_err(|error| error.to_string())?;
    let dot_id = NodeId::new("dot").map_err(|error| error.to_string())?;
    let mut dot = Node::new(dot_id, NodeKind::ellipse(Vec2::new(50.0, 50.0)));
    dot.material.fill = Some(Color::from_srgba8(240, 80, 40, 220));
    dot.transform.position = ninocut_core::Vec3::new(220.0, 80.0, 0.0);
    animated.add_node(dot).map_err(|error| error.to_string())?;
    let _ = rate;

    let mut html = Scene::new(320.0, 180.0, Color::from_srgba8(8, 8, 8, 255))
        .map_err(|error| error.to_string())?;
    let html_id = NodeId::new("html").map_err(|error| error.to_string())?;
    let markup = r#"<body style="margin:0"><div style="width:320px;height:180px;background-image:linear-gradient(90deg,#ff0040,#0040ff);box-shadow:0 0 18px #00ffaa;border-radius:18px;transform:translateX(4px)"></div></body>"#;
    html.add_node(Node::new(
        html_id,
        NodeKind::html(markup, Vec2::new(320.0, 180.0)),
    ))
    .map_err(|error| error.to_string())?;

    let mut mosaic = Scene::new(320.0, 180.0, Color::from_srgba8(4, 4, 4, 255))
        .map_err(|error| error.to_string())?;
    for index in 0..24 {
        let id = NodeId::new(format!("cell-{index}")).map_err(|error| error.to_string())?;
        let mut rect = Node::rect(id, Vec2::new(40.0, 30.0));
        rect.material.fill = Some(Color::from_srgba8(
            (index * 9) as u8,
            (index * 17) as u8,
            (index * 29) as u8,
            255,
        ));
        rect.transform.position = ninocut_core::Vec3::new(
            ((index % 8) * 40) as f32,
            ((index / 8) * 30) as f32,
            0.0,
        );
        mosaic.add_node(rect).map_err(|error| error.to_string())?;
    }
    Ok(vec![
        ("animated".to_string(), animated),
        ("html".to_string(), html),
        ("mosaic".to_string(), mosaic),
    ])
}

fn write_report(path: &PathBuf, report: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec_pretty(report).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

fn rss_bytes() -> u64 {
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    system
        .process(sysinfo::Pid::from_u32(std::process::id()))
        .map_or(0, |process| process.memory())
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("soak: {error}");
            std::process::exit(2);
        }
    };
    let rate = match FrameRate::new(30, 1) {
        Ok(rate) => rate,
        Err(error) => {
            eprintln!("soak: {error}");
            std::process::exit(2);
        }
    };
    let scenes = match scenes() {
        Ok(scenes) => scenes,
        Err(error) => {
            eprintln!("soak: {error}");
            std::process::exit(2);
        }
    };
    let renderer = match SceneRenderer::with_cache_budget(Backend::Cpu, 32 * 1024 * 1024) {
        Ok(renderer) => renderer,
        Err(error) => {
            eprintln!("soak: {error}");
            std::process::exit(2);
        }
    };
    let assets = AssetMap::new();
    let options = RenderOptions {
        width: args.width,
        height: args.height,
        backend: Backend::Cpu,
        motion_blur: None,
    };
    let expected = renderer
        .render(&scenes[0].1, &assets, 0, rate, options)
        .expect("initial render");
    let expected_hash = expected.frame.content_hash();
    let started = Instant::now();
    let started_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let deadline = started + Duration::from_secs(args.seconds);
    let mut iterations = 0u64;
    let mut frames = 0u64;
    let mut errors = 0u64;
    let mut mismatches = 0u64;
    let mut max_rss = rss_bytes();
    let mut next_report = started + Duration::from_secs(60);
    let mut max_cache_bytes = 0usize;
    let mut max_cache_entries = 0usize;
    let mut last_report = 0u64;

    while Instant::now() < deadline {
        let (name, scene) = &scenes[(iterations as usize) % scenes.len()];
        let frame_index = (iterations / scenes.len() as u64) % 120;
        match renderer.render(scene, &assets, frame_index, rate, options) {
            Ok(rendered) => {
                frames += 1;
                let report = renderer.cache_report();
                max_cache_bytes = max_cache_bytes.max(report.bytes);
                max_cache_entries = max_cache_entries.max(report.entries);
                if !report.within_budget() {
                    errors += 1;
                }
                if iterations % 1000 == 0 {
                    let check = renderer
                        .render(&scenes[0].1, &assets, 0, rate, options)
                        .expect("determinism check");
                    if check.frame.content_hash() != expected_hash {
                        mismatches += 1;
                    }
                    max_rss = max_rss.max(rss_bytes());
                }
                let _ = (&name, rendered.frame.width());
            }
            Err(error) => {
                errors += 1;
                eprintln!("soak render error at {iterations}: {error}");
            }
        }
        iterations += 1;
        if Instant::now() >= next_report || iterations % 30_000 == 0 {
            let elapsed = started.elapsed().as_secs();
            let report = renderer.cache_report();
            let value = json!({
                "schema": "ninocut.soak/v1",
                "completed": false,
                "started_unix": started_unix,
                "elapsed_seconds": elapsed,
                "requested_seconds": args.seconds,
                "iterations": iterations,
                "frames": frames,
                "errors": errors,
                "determinism_mismatches": mismatches,
                "backend": "cpu",
        "source_commit": std::env::var("NINOCUT_SOURCE_COMMIT").ok(),
        "build_id": std::env::var("NINOCUT_BUILD_ID").ok(),
                "source_commit": std::env::var("NINOCUT_SOURCE_COMMIT").ok(),
                "build_id": std::env::var("NINOCUT_BUILD_ID").ok(),
                "width": args.width,
                "height": args.height,
                "cache": {
                    "budget_bytes": report.budget_bytes,
                    "bytes": report.bytes,
                    "entries": report.entries,
                    "max_bytes": max_cache_bytes,
                    "max_entries": max_cache_entries
                },
                "max_rss_bytes": max_rss,
                "last_report_iteration": last_report
            });
            if let Err(error) = write_report(&args.report, &value) {
                eprintln!("soak: cannot write report: {error}");
            }
            eprintln!(
                "soak: {}s, {} iterations, {} frames, cache {}/{} bytes, errors {}, mismatches {}",
                elapsed, iterations, frames, report.bytes, report.budget_bytes, errors, mismatches
            );
            last_report = iterations;
            next_report = Instant::now() + Duration::from_secs(60);
        }
    }

    let elapsed = started.elapsed().as_secs();
    let report = renderer.cache_report();
    let value = json!({
        "schema": "ninocut.soak/v1",
        "completed": true,
        "started_unix": started_unix,
        "elapsed_seconds": elapsed,
        "requested_seconds": args.seconds,
        "iterations": iterations,
        "frames": frames,
        "errors": errors,
        "determinism_mismatches": mismatches,
        "backend": "cpu",
        "source_commit": std::env::var("NINOCUT_SOURCE_COMMIT").ok(),
        "build_id": std::env::var("NINOCUT_BUILD_ID").ok(),
        "width": args.width,
        "height": args.height,
        "cache": {
            "budget_bytes": report.budget_bytes,
            "bytes": report.bytes,
            "entries": report.entries,
            "max_bytes": max_cache_bytes,
            "max_entries": max_cache_entries
        },
        "max_rss_bytes": max_rss
    });
    if let Err(error) = write_report(&args.report, &value) {
        eprintln!("soak: cannot write report: {error}");
        std::process::exit(1);
    }
    println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
}