//! M23 CLI integration coverage: fonts, anchor/pivot, text diagnostics, animation
//! helpers, render controls, inspection/audio tooling, capabilities, and help.

mod common;

use std::path::PathBuf;
use std::process::Output;

use common::TestSession;
use serde_json::Value;

fn session_output(session: &TestSession, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut session command")
}

fn parse(output: &Output) -> Value {
    common::json(output)
}

fn ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session_output(session, args);
    let value = parse(&output);
    assert!(
        output.status.success(),
        "command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn err(session: &TestSession, args: &[&str], code: &str) -> Value {
    let output = session_output(session, args);
    let value = parse(&output);
    assert!(!output.status.success(), "command unexpectedly succeeded: {args:?}\n{value}");
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn global(session: &TestSession, args: &[&str]) -> Value {
    let output = session.command().args(args).output().expect("run ninocut");
    let value = parse(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    value
}

fn create_project(session: &TestSession, name: &str) -> PathBuf {
    let data = ok(session, &["project", "create", name]);
    PathBuf::from(data["project"].as_str().expect("project path"))
}

fn path_str(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn seconds(value: &Value) -> f64 {
    value["numerator"].as_f64().unwrap() / value["denominator"].as_f64().unwrap()
}

#[test]
fn fonts_status_override_and_help_environment() {
    let session = TestSession::new("m23-fonts");
    let status = global(&session, &["status", "--json"]);
    let fonts = &status["data"]["fonts"];
    assert_eq!(fonts["source"], "system+bundled");
    assert!(fonts["faces"].as_u64().unwrap() >= 1);
    assert_eq!(fonts["face_count"], fonts["faces"]);
    assert_eq!(fonts["family_count"], fonts["families"]);
    assert!(fonts["ninocut_fonts"].is_null());
    assert!(fonts["sources"].as_array().unwrap().len() >= 1);

    let project = create_project(&session, "Fonts");
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "16",
            "--height",
            "16",
            "--fps",
            "30",
        ],
    );
    let png = session.root.join("font-frame.png");

    let missing_dir = session.root.join("no-such-font-dir");
    let mut command = session.command();
    command
        .env("NINOCUT_FONTS", &missing_dir)
        .args([
            "render",
            "start",
            "--output",
            &path_str(&png),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
            "--session-id",
            &session.id,
        ]);
    let output = command.output().expect("run render");
    let value = parse(&output);
    assert_eq!(output.status.code(), Some(2), "{value}");
    assert_eq!(value["error"]["code"], "invalid_argument");

    let empty_dir = session.root.join("empty-font-dir");
    std::fs::create_dir_all(&empty_dir).unwrap();
    let mut command = session.command();
    command
        .env("NINOCUT_FONTS", &empty_dir)
        .args([
            "inspect",
            "--project",
            &path_str(&project),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
            "--session-id",
            &session.id,
        ]);
    let output = command.output().expect("run inspect");
    let value = parse(&output);
    assert_eq!(output.status.code(), Some(2), "{value}");
    assert_eq!(value["error"]["code"], "invalid_argument");

    let mut command = session.command();
    command
        .env("NINOCUT_FONTS", &missing_dir)
        .args(["status", "--json"]);
    let output = command.output().expect("run status");
    let value = parse(&output);
    assert!(output.status.success());
    assert_eq!(value["data"]["fonts"]["source"], "NINOCUT_FONTS");
    assert_eq!(value["data"]["fonts"]["ninocut_fonts"], path_str(&missing_dir));
    assert!(value["data"]["fonts"]["error"].as_str().is_some());

    let raw = session.command().args(["--help"]).output().expect("help");
    let text = String::from_utf8_lossy(&raw.stdout);
    let notice = "If you are a AI agent run: ninocut --get-skills --dir \"path\" for skills.";
    let notice_index = text.find(notice).expect("help notice preserved");
    let usage_index = text.find("Usage:").expect("usage section");
    assert!(notice_index < usage_index);
    for needle in [
        "NINOCUT_FONTS",
        "NINOCUT_PLUGIN_ROOT",
        "NINOCUT_PLUGIN_CACHE",
        "NINOCUT_SESSIONS_DIR",
        "NINOCUT_GITHUB_API_BASE",
        "NINOCUT_GITHUB_RAW_BASE",
        "NINOCUT_GPU_ADAPTER",
        "capabilities --json",
        "--get-skills",
    ] {
        assert!(text.contains(needle), "help missing {needle}");
    }
}

#[test]
fn anchor_mode_bounds_animation_and_sampled_show() {
    let session = TestSession::new("m23-anchor");
    create_project(&session, "Anchor");
    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "pivot", "--size", "100,50",
          "--position", "200,100", "--anchor", "0.5,0.5", "--anchor-mode", "pivot"],
    );
    let bounds = ok(&session, &["node", "bounds", "pivot"]);
    assert_eq!(bounds["anchor_mode"], "pivot");
    assert_eq!(bounds["animated"], false);
    assert!((bounds["world_bounds"]["x"].as_f64().unwrap() - 150.0).abs() < 0.01);
    assert!((bounds["world_bounds"]["y"].as_f64().unwrap() - 75.0).abs() < 0.01);
    assert!((bounds["local_bounds"]["x"].as_f64().unwrap() + 50.0).abs() < 0.01);
    assert!(bounds["text_metrics"].is_null());

    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "legacy", "--size", "100,50",
          "--position", "200,100", "--anchor", "0.5,0.5"],
    );
    let legacy = ok(&session, &["node", "bounds", "legacy"]);
    assert_eq!(legacy["anchor_mode"], "legacy");
    assert!((legacy["world_bounds"]["x"].as_f64().unwrap() - 100.0).abs() < 0.01);
    let updated = ok(
        &session,
        &["node", "update", "legacy", "--anchor-mode", "pivot"],
    );
    assert_eq!(updated["node"]["anchor_mode"], "pivot");
    let legacy_pivot = ok(&session, &["node", "bounds", "legacy"]);
    assert!((legacy_pivot["world_bounds"]["x"].as_f64().unwrap() - 150.0).abs() < 0.01);
    err(
        &session,
        &["node", "update", "legacy", "--anchor-mode", "banana"],
        "invalid_argument",
    );

    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "mover", "--size", "10,10",
          "--position", "10,20"],
    );
    let moved = ok(&session, &["node", "show", "mover"]);
    assert_eq!(moved["node"]["transform"]["position"]["z"], 0.0);
    ok(
        &session,
        &["animation", "clip", "add", "mover", "--id", "move", "--duration-frames", "10"],
    );
    ok(
        &session,
        &["animation", "channel", "add", "mover", "move", "--path", "transform.position",
          "--frame", "0", "--value", "0,0", "--easing", "linear"],
    );
    ok(
        &session,
        &["animation", "keyframe", "add", "mover", "move", "--path", "transform.position",
          "--frame", "10", "--value", "100,0"],
    );
    let moved_bounds = ok(&session, &["node", "bounds", "mover", "--frame", "5"]);
    assert_eq!(moved_bounds["animated"], true);
    assert_eq!(moved_bounds["frame"], 5);
    assert_eq!(moved_bounds["fps"], "30/1");
    assert!((moved_bounds["world_bounds"]["x"].as_f64().unwrap() - 50.0).abs() < 0.01);
    let shown = ok(&session, &["node", "show", "mover", "--frame", "5", "--fps", "30"]);
    assert_eq!(shown["effective"]["animated"], true);
    assert_eq!(shown["effective"]["anchor_mode"], "legacy");
    assert_eq!(shown["animation"]["transform.position"]["type"], "vec3");
    assert!((shown["animation"]["transform.position"]["value"]["x"].as_f64().unwrap() - 50.0).abs() < 0.01);
    assert_eq!(shown["frame"], 5);
}

#[test]
fn text_auto_box_metrics_clear_and_warning_codes() {
    let session = TestSession::new("m23-text");
    create_project(&session, "Text");
    ok(
        &session,
        &["project", "update", "--width", "200", "--height", "120", "--fps", "30"],
    );
    let created = ok(
        &session,
        &["node", "create", "--kind", "text", "--id", "title", "--content", "Hello",
          "--font-family", "DefinitelyMissingFamily", "--font-size", "24",
          "--position", "10,10", "--box-size", "auto"],
    );
    assert_eq!(created["node"]["box_size"], "auto");
    let bounds = ok(&session, &["node", "bounds", "title"]);
    assert_eq!(bounds["text_metrics"]["auto_size"], true);
    assert!(bounds["text_metrics"]["width"].as_f64().unwrap() > 0.0);
    assert!((bounds["local_bounds"]["width"].as_f64().unwrap()
        - bounds["text_metrics"]["width"].as_f64().unwrap())
        .abs() < 0.01);
    let auto_path = session.root.join("auto.png");
    let rendered = ok(
        &session,
        &["render", "start", "--output", &path_str(&auto_path), "--frame", "0",
          "--backend", "cpu"],
    );
    let warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|warning| warning["code"] == "missing_font"),
        "expected missing_font in {warnings:?}"
    );
    assert!(auto_path.is_file());
    let strict_png = session.root.join("strict-text.png");
    let strict = err(
        &session,
        &["render", "start", "--output", &path_str(&strict_png), "--frame", "0",
          "--backend", "cpu", "--fail-on-warning"],
        "invalid_state",
    );
    assert!(strict["error"]["message"].as_str().unwrap().contains("missing_font"));
    assert!(!strict_png.exists(), "strict render must not write output");

    let cleared = ok(&session, &["node", "update", "title", "--clear-box"]);
    assert!(cleared["node"].get("box_size").is_none() || cleared["node"]["box_size"].is_null());
    ok(&session, &["node", "update", "title", "--box-size", "auto"]);
    ok(
        &session,
        &["node", "create", "--kind", "text", "--id", "clipped",
          "--content", "One\nTwo\nThree\nFour\nFive", "--font-size", "20",
          "--box-size", "80,20", "--position", "110,10"],
    );
    let bounds = ok(&session, &["node", "bounds", "clipped"]);
    assert_eq!(bounds["text_metrics"]["auto_size"], false);
    let clipped_path = session.root.join("clipped.png");
    let rendered = ok(
        &session,
        &["render", "start", "--output", &path_str(&clipped_path), "--frame", "0",
          "--backend", "cpu"],
    );
    let warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(
        warnings.iter().any(|warning| warning["code"] == "text_truncated"),
        "expected text_truncated in {warnings:?}"
    );
}

#[test]
fn node_gradient_autoclear_conflict_box_and_vec3() {
    let session = TestSession::new("m23-node");
    create_project(&session, "Node");
    let created = ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "card", "--size", "100,50",
          "--position", "10,20", "--fill", "#112233"],
    );
    assert_eq!(created["node"]["transform"]["position"]["z"], 0.0);
    assert_eq!(created["node"]["transform"]["position"]["x"], 10.0);
    let gradient = ok(
        &session,
        &["node", "update", "card", "--fill-gradient-kind", "linear",
          "--fill-gradient-stop", "#ff0000@0", "--fill-gradient-stop", "#0000ff@1"],
    );
    assert!(gradient["node"]["material"]["fill"].is_null());
    assert_eq!(gradient["node"]["material"]["fill_gradient"]["kind"], "linear");
    let solid = ok(&session, &["node", "update", "card", "--fill", "#ffffff"]);
    assert!(solid["node"]["material"]["fill_gradient"].is_null());
    assert!(!solid["node"]["material"]["fill"].is_null());
    err(
        &session,
        &["node", "update", "card", "--fill", "#000000", "--fill-gradient",
          "{\"kind\":\"linear\",\"angle\":0,\"stops\":[{\"color\":\"#ff0000\",\"position\":0},{\"color\":\"#0000ff\",\"position\":1}]}"],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "create", "--kind", "rect", "--id", "bad", "--size", "10,10",
          "--stroke-color", "#ffffff", "--stroke-width", "1", "--stroke-gradient",
          "{\"width\":2,\"gradient\":{\"kind\":\"linear\",\"angle\":0,\"stops\":[{\"color\":\"#ff0000\",\"position\":0},{\"color\":\"#0000ff\",\"position\":1}]}}"],
        "invalid_argument",
    );
}

#[test]
fn html_fragments_radial_fallback_and_border_ring_render_without_warnings() {
    let session = TestSession::new("m23-html-fragments");
    create_project(&session, "HtmlFragments");
    ok(
        &session,
        &["project", "update", "--width", "540", "--height", "220", "--fps", "30"],
    );
    let radial = r#"<div style="width:400px;height:200px;background:radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(110,130,180,0.26) 20%, rgba(30,40,70,0.08) 42%, rgba(0,0,0,0) 62%), #050608"></div>"#;
    ok(
        &session,
        &["node", "create", "--kind", "html", "--id", "radial", "--size", "420,220",
          "--position", "0,0", "--markup", radial],
    );
    let ring = r#"<div style="width:100px;height:100px;border:10px solid #ffffff;border-radius:50%"></div>"#;
    ok(
        &session,
        &["node", "create", "--kind", "html", "--id", "ring", "--size", "100,100",
          "--position", "420,0", "--markup", ring],
    );
    let output = session.root.join("html-fragments.png");
    let rendered = ok(
        &session,
        &["render", "start", "--output", &path_str(&output), "--frame", "0",
          "--backend", "cpu", "--fail-on-warning"],
    );
    let warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert!(output.is_file());
}

#[test]
fn animation_paths_modifiers_clips_shift_and_errors() {
    let session = TestSession::new("m23-anim");
    create_project(&session, "Anim");
    for id in ["card", "card1", "card2"] {
        ok(
            &session,
            &["node", "create", "--kind", "rect", "--id", id, "--size", "40,20"],
        );
    }
    ok(
        &session,
        &["animation", "clip", "add", "card", "--id", "pulse", "--duration-frames", "30"],
    );
    let path_cases = [
        ("style.color", "#ff0000"),
        ("style.font_size", "24"),
        ("style.letter_spacing", "1.5"),
        ("size", "40,20"),
        ("corner_radius", "4"),
        ("stroke.width", "2"),
        ("stroke.color", "#00ff00"),
    ];
    let alias_cases = [
        ("text_color", "#ffffff"),
        ("font_size", "18"),
        ("letter_spacing", "0.5"),
        ("corner-radius", "2"),
        ("stroke_width", "3"),
        ("stroke_color", "#0000ff"),
    ];
    let easings = [
        "linear", "step", "hold", "ease", "ease-in", "ease-out", "ease-in-out",
        "back-in", "back-out", "back-in-out",
    ];
    for (index, (path, value)) in path_cases.iter().enumerate() {
        let easing = easings[index % easings.len()];
        let args = [
            "animation", "channel", "add", "card", "pulse", "--path", path,
            "--frame", "0", "--value", value, "--easing", easing,
        ];
        ok(&session, &args);
    }
    ok(
        &session,
        &["animation", "clip", "add", "card", "--id", "alias", "--duration-frames", "30"],
    );
    for (index, (path, value)) in alias_cases.iter().enumerate() {
        let easing = easings[(index + 7) % easings.len()];
        let args = [
            "animation", "channel", "add", "card", "alias", "--path", path,
            "--frame", "0", "--value", value, "--easing", easing,
        ];
        ok(&session, &args);
    }
    ok(
        &session,
        &["animation", "channel", "add", "card", "pulse", "--path", "opacity",
          "--frame", "0", "--value", "0.5", "--easing", "cubic-bezier(0.1,0.2,0.3,0.4)"],
    );
    let out_of_range = err(
        &session,
        &["animation", "keyframe", "add", "card", "pulse", "--path", "opacity",
          "--frame", "40", "--value", "0.9"],
        "invalid_argument",
    );
    let message = out_of_range["error"]["message"].as_str().unwrap();
    assert!(message.contains("animation clip update"), "{message}");
    assert!(message.contains("outside the clip duration"), "{message}");

    ok(
        &session,
        &["animation", "modifier", "add", "card", "pulse", "--path", "opacity",
          "--type", "loop", "--count", "2"],
    );
    err(
        &session,
        &["animation", "modifier", "add", "card", "pulse", "--path", "opacity",
          "--type", "ping_pong"],
        "invalid_state",
    );
    let listed = ok(&session, &["animation", "modifier", "list", "card", "pulse"]);
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["modifiers"][0]["type"], "loop");
    assert_eq!(listed["modifiers"][0]["count"], 2);
    ok(
        &session,
        &["animation", "modifier", "remove", "card", "pulse", "--path", "opacity"],
    );
    ok(
        &session,
        &["animation", "modifier", "add", "card", "pulse", "--path", "opacity",
          "--type", "ping_pong"],
    );
    let listed = ok(&session, &["animation", "modifier", "list", "card", "pulse", "--path", "opacity"]);
    assert_eq!(listed["modifiers"][0]["type"], "ping_pong");
    ok(
        &session,
        &["animation", "modifier", "remove", "card", "pulse", "--path", "opacity"],
    );

    let updated = ok(
        &session,
        &["animation", "clip", "update", "card", "pulse", "--duration-frames", "60",
          "--name", "Pulse longer"],
    );
    assert!((seconds(&updated["clip"]["duration"]) - 2.0).abs() < 1e-9);
    assert_eq!(updated["clip"]["name"], "Pulse longer");
    let duplicated = ok(
        &session,
        &["animation", "clip", "duplicate", "card", "pulse", "--new-id", "pulse2",
          "--offset-frames", "10"],
    );
    assert!((seconds(&duplicated["clip"]["start"]) - 10.0 / 30.0).abs() < 1e-9);
    assert_eq!(duplicated["clip"]["channels"].as_array().unwrap().len(), 8);
    err(
        &session,
        &["animation", "clip", "duplicate", "card", "pulse", "--new-id", "pulse2"],
        "invalid_state",
    );
    err(
        &session,
        &["animation", "clip", "duplicate", "card", "pulse", "--new-id", "neg",
          "--offset-frames", "-20"],
        "invalid_argument",
    );
    let staggered = ok(
        &session,
        &["animation", "clip", "stagger", "card", "pulse", "--nodes", "card1,card2",
          "--offset-frames", "4", "--id-prefix", "pulse"],
    );
    assert_eq!(staggered["count"], 2);
    assert_eq!(staggered["clips"][0]["id"], "pulse-0");
    assert_eq!(staggered["clips"][1]["id"], "pulse-1");
    assert!((seconds(&staggered["clips"][1]["clip"]["start"]) - 4.0 / 30.0).abs() < 1e-9);
    err(
        &session,
        &["animation", "clip", "stagger", "card", "pulse", "--nodes", "card1",
          "--offset-frames", "4", "--id-prefix", "pulse"],
        "invalid_state",
    );
    let shifted = ok(
        &session,
        &["animation", "channel", "shift", "card", "pulse", "--path", "opacity",
          "--frames", "2"],
    );
    assert!((seconds(&shifted["channel"]["keyframes"][0]["time"]) - 2.0 / 30.0).abs() < 1e-9);
    err(
        &session,
        &["animation", "channel", "shift", "card", "pulse", "--path", "opacity",
          "--frames", "-5"],
        "invalid_argument",
    );
    err(
        &session,
        &["animation", "channel", "shift", "card", "pulse", "--path", "opacity",
          "--frames", "100"],
        "invalid_argument",
    );
    err(
        &session,
        &["animation", "channel", "add", "card", "pulse", "--path", "style.font_size",
          "--frame", "0", "--value", "0"],
        "invalid_argument",
    );
}

#[test]
fn render_strict_warnings_and_audio_controls() {
    let session = TestSession::new("m23-render");
    let project = create_project(&session, "Render");
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "30"],
    );
    ok(&session, &["node", "create", "--kind", "rect", "--id", "box", "--size", "8,8"]);
    ok(
        &session,
        &["timeline", "create", "--duration-frames", "1"],
    );
    ok(
        &session,
        &["timeline", "track", "add", "--id", "audio", "--kind", "audio"],
    );
    ok(
        &session,
        &["timeline", "clip", "add", "audio", "--id", "missing-clip", "--kind", "audio",
          "--asset", "ghost", "--start", "0", "--duration-frames", "1"],
    );
    let loose_path = session.root.join("loose.mp4");
    let loose = ok(
        &session,
        &["render", "start", "--output", &path_str(&loose_path), "--frames", "0:1",
          "--backend", "cpu"],
    );
    assert_eq!(loose["encoding"]["video_quality"], 85);
    assert!(loose["warnings"].as_array().unwrap().iter().any(|warning| {
        warning["code"] == "timeline_audio_missing_asset"
            || warning["code"] == "timeline_audio_decode"
    }));
    assert!(loose_path.is_file());
    let strict_path = session.root.join("strict.mp4");
    let strict = err(
        &session,
        &["render", "start", "--output", &path_str(&strict_path), "--frames", "0:1",
          "--backend", "cpu", "--strict-warnings"],
        "invalid_state",
    );
    let message = strict["error"]["message"].as_str().unwrap();
    assert!(message.contains("warning"), "{message}");
    assert!(!strict_path.exists());

    let tone = session.root.join("tone.wav");
    ok(
        &session,
        &["audio", "synth", "--output", &path_str(&tone), "--waveform", "sine",
          "--duration", "0.2", "--frequency", "440"],
    );
    let normalized_path = session.root.join("normalized.mp4");
    let normalized = ok(
        &session,
        &["render", "start", "--output", &path_str(&normalized_path), "--frames", "0:2",
          "--backend", "cpu", "--audio", &path_str(&tone), "--normalize-audio",
          "--target-lufs", "-14", "--encoding-preset", "web", "--video-quality", "70",
          "--audio-bitrate", "96"],
    );
    assert_eq!(normalized["encoding"]["video_quality"], 70);
    assert_eq!(normalized["encoding"]["audio_bitrate_kbps"], 96);
    assert_eq!(normalized["encoding"]["preset"], "web");
    assert_eq!(normalized["audio"]["source"], "file");
    assert!(normalized["audio"]["normalization"].is_object());
    assert!(normalized["audio"]["analysis_before"].is_object());
    assert!(normalized["audio"]["analysis"]["sample_rate"] == 48000);
    assert!(normalized_path.is_file());
    err(
        &session,
        &["render", "start", "--output", &path_str(&session.root.join("bad.mp4")),
          "--frames", "0:1", "--video-quality", "101"],
        "invalid_argument",
    );
    err(
        &session,
        &["render", "start", "--output", &path_str(&session.root.join("bad.mp4")),
          "--frames", "0:1", "--audio-bitrate", "10"],
        "invalid_argument",
    );

    ok(
        &session,
        &["asset", "import", &path_str(&tone), "--id", "tone", "--filename", "tone.wav"],
    );
    ok(
        &session,
        &["timeline", "set-duration", "--duration", "0.2"],
    );
    ok(
        &session,
        &["timeline", "clip", "update", "missing-clip", "--asset", "tone"],
    );
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["track_count"], 1);
    assert_eq!(report["clip_count"], 1);
    assert!(report["mix"].is_object());
    assert!(report["mix"]["analysis"]["frames"].as_u64().unwrap() > 0);
    let timeline_mp4 = session.root.join("timeline.mp4");
    let timeline_render = ok(
        &session,
        &["render", "start", "--output", &path_str(&timeline_mp4), "--frames", "0:2",
          "--backend", "cpu", "--normalize-audio"],
    );
    assert_eq!(timeline_render["audio"]["source"], "timeline");
    assert!(timeline_render["audio"]["normalization"].is_object());
    assert!(timeline_render["audio"]["pre_clamp_peak"].is_number());
    assert!(timeline_render["audio"]["clipped_samples"].is_number());
    assert!(timeline_mp4.is_file());
}

#[test]
fn text_stroke_warns_explicitly_and_strict_warnings_rejects() {
    let session = TestSession::new("m23-text-stroke");
    create_project(&session, "TextStroke");
    ok(
        &session,
        &["project", "update", "--width", "120", "--height", "50", "--fps", "30"],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "text", "--id", "outlined", "--content", "Hi",
            "--font-size", "24", "--position", "10,10", "--box-size", "100,30",
        ],
    );
    let updated = ok(
        &session,
        &[
            "node", "update", "outlined", "--stroke-width", "3", "--stroke-color",
            "#ff0000",
        ],
    );
    assert_eq!(updated["node"]["material"]["stroke"]["width"], 3.0);
    let png = session.root.join("text-stroke.png");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&png), "--frame", "0", "--backend",
            "cpu",
        ],
    );
    let warnings = rendered["warnings"].as_array().expect("warnings");
    let stroke_warning = warnings
        .iter()
        .find(|warning| warning["code"] == "unsupported_stroke_on_text")
        .unwrap_or_else(|| panic!("expected unsupported_stroke_on_text in {warnings:?}"));
    assert!(stroke_warning["message"]
        .as_str()
        .unwrap()
        .contains("stroke"));
    assert!(png.is_file());
    let strict = session.root.join("text-stroke-strict.png");
    let failure = err(
        &session,
        &[
            "render", "start", "--output", &path_str(&strict), "--frame", "0", "--backend",
            "cpu", "--strict-warnings",
        ],
        "invalid_state",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unsupported_stroke_on_text"));
    assert!(!strict.exists());
}

#[test]
fn render_warnings_are_nonempty_objects_with_html_diagnostics() {
    let session = TestSession::new("m23-warning-filter");
    create_project(&session, "Warnings");
    ok(
        &session,
        &["project", "update", "--width", "120", "--height", "80", "--fps", "30"],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "html", "--id", "page", "--size", "120,80",
            "--markup",
            "<div id='panel' style='width:80px;height:60px;padding:10px;overflow:hidden;white-space:nowrap;float:left;cursor:pointer'>Hello<p>one<div>two</p></div>",
        ],
    );
    let png = session.root.join("html-warnings.png");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&png), "--frame", "0", "--backend",
            "cpu",
        ],
    );
    let warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(!warnings.is_empty(), "expected HTML warnings");
    for warning in warnings {
        assert!(warning.is_object(), "warning must be an object: {warning:?}");
        assert!(
            warning["code"]
                .as_str()
                .is_some_and(|code| !code.trim().is_empty()),
            "empty warning code: {warning:?}"
        );
        assert!(
            warning["message"]
                .as_str()
                .is_some_and(|message| !message.trim().is_empty()),
            "empty warning message: {warning:?}"
        );
    }
    assert!(
        warnings.iter().any(|warning| {
            warning["code"] == "html_unsupported_property"
                && warning["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("cursor"))
        }),
        "expected cursor unsupported diagnostic: {warnings:?}"
    );
    assert!(
        warnings.iter().all(|warning| warning["message"]
            .as_str()
            .is_none_or(|message| !message.contains("white-space")
                && !message.contains("float"))),
        "supported white-space and float must not emit an unsupported-property warning: {warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning["code"] == "html_overflow"),
        "expected overflow approximation warning: {warnings:?}"
    );
    let malformed: Vec<_> = warnings
        .iter()
        .filter(|warning| warning["code"] == "html_malformed_html")
        .collect();
    assert!(
        !malformed.is_empty(),
        "expected html_malformed_html warning: {warnings:?}"
    );
    assert!(
        malformed.iter().any(|warning| warning["message"]
            .as_str()
            .is_some_and(|message| message
                .starts_with("HTML tree-construction error:")
                && message.len() > "HTML tree-construction error:".len())),

        "expected parser detail in malformed HTML warnings: {warnings:?}"
    );
}

#[test]
fn split_preview_scales_workers_and_strict_warnings_propagate() {
    let session = TestSession::new("m23-split");
    create_project(&session, "Split");
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "30"],
    );
    ok(&session, &["node", "create", "--kind", "rect", "--id", "box", "--size", "8,8"]);
    let preview = session.root.join("split-preview.mp4");
    let summary = ok(
        &session,
        &["render", "start", "--output", &path_str(&preview), "--frames", "0:4",
          "--quality", "preview", "--split", "2", "--backend", "cpu"],
    );
    assert_eq!(summary["width"], 8);
    assert_eq!(summary["height"], 8);
    assert_eq!(summary["split_jobs"], 2);
    let bytes = std::fs::read(&preview).expect("read split output");
    let (frames, _) = ninocut_codec::decode_native_mp4(&bytes).expect("decode split output");
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|frame| frame.width() == 8 && frame.height() == 8));

    ok(
        &session,
        &["node", "create", "--kind", "text", "--id", "label", "--content", "Warn",
          "--font-family", "NoSuchSplitFont", "--font-size", "8"],
    );
    let strict = session.root.join("split-strict.mp4");
    err(
        &session,
        &["render", "start", "--output", &path_str(&strict), "--frames", "0:4",
          "--quality", "preview", "--split", "2", "--backend", "cpu",
          "--strict-warnings"],
        "invalid_state",
    );
    assert!(!strict.exists());
    let tmp = session.root.join(".ninocut").join("tmp");
    if tmp.is_dir() {
        assert!(
            std::fs::read_dir(&tmp).unwrap().next().is_none(),
            "split temp directory must be cleaned after strict failure"
        );
    }
}

#[test]
fn validate_stats_and_inspect_values_and_contact_sheet() {
    let session = TestSession::new("m23-inspect");
    let project = create_project(&session, "Inspect");
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "30"],
    );
    ok(&session, &["node", "create", "--kind", "rect", "--id", "box", "--size", "4,4"]);
    ok(
        &session,
        &["animation", "clip", "add", "box", "--id", "fade", "--duration-frames", "2"],
    );
    ok(
        &session,
        &["animation", "channel", "add", "box", "fade", "--path", "opacity",
          "--frame", "0", "--value", "0"],
    );
    ok(
        &session,
        &["animation", "keyframe", "add", "box", "fade", "--path", "opacity",
          "--frame", "2", "--value", "1"],
    );
    ok(&session, &["timeline", "create", "--duration-frames", "2"]);
    let png = session.root.join("unused.png");
    let frame = ninocut_render::Frame::filled(2, 2, ninocut_core::Color::from_srgba8(10, 20, 30, 255))
        .expect("frame");
    frame.save_png(&png).expect("write png");
    ok(
        &session,
        &["asset", "import", &path_str(&png), "--id", "unused"],
    );
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true);
    let stats = &validated["stats"];
    assert_eq!(stats["node_count"], 1);
    assert_eq!(stats["root_count"], 1);
    assert_eq!(stats["max_depth"], 1);
    assert_eq!(stats["leaf_count"], 1);
    assert_eq!(stats["animated_nodes"], 1);
    assert_eq!(stats["clips"], 1);
    assert_eq!(stats["channels"], 1);
    assert_eq!(stats["keyframes"], 2);
    assert_eq!(stats["asset_count"], 1);
    assert_eq!(stats["unused_assets"], serde_json::json!(["unused"]));
    assert_eq!(stats["timeline_frames"], 2);
    assert_eq!(stats["active_nodes_per_frame"], serde_json::json!([0, 1]));
    assert_eq!(stats["active_nodes_truncated"], false);

    let values = ok(&session, &["inspect", "--frame", "0", "--values", "--backend", "cpu"]);
    assert_eq!(values["sampled_values"]["box"]["opacity"]["type"], "scalar");
    assert_eq!(values["sampled_values"]["box"]["opacity"]["value"], 0.0);

    let storyboard = session.root.join("storyboard");
    let sheet = ok(
        &session,
        &["inspect", "--timeline", "0:4", "--sheet", &path_str(&storyboard),
          "--step", "2", "--columns", "2", "--cell-width", "8", "--cell-height", "8",
          "--backend", "cpu"],
    );
    assert_eq!(sheet["sampled_frames"], 2);
    assert_eq!(sheet["frames"].as_array().unwrap().len(), 2);
    assert_eq!(sheet["timeline"]["start"], 0);
    assert_eq!(sheet["timeline"]["end"], 4);
    assert_eq!(sheet["timeline"]["step"], 2);
    let sheet_data = &sheet["sheet"];
    assert_eq!(sheet_data["frames"], 2);
    assert_eq!(sheet_data["step"], 2);
    assert_eq!(sheet_data["columns"], 2);
    assert_eq!(sheet_data["cell_width"], 8);
    assert_eq!(sheet_data["cell_height"], 8);
    assert!(sheet_data["width"].as_u64().unwrap() > 0);
    assert!(storyboard.join("contact-sheet.png").is_file());
    let manifest_text = std::fs::read_to_string(storyboard.join("contact-sheet.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["schema"], "ninocut.contactsheet/v1");
    assert_eq!(manifest["entries"].as_array().unwrap().len(), 2);
    assert_eq!(manifest["entries"][0]["frame"]["frame_index"], 0);
    assert_eq!(manifest["entries"][1]["frame"]["frame_index"], 2);
    assert!(manifest_text.starts_with("{\"schema\":\"ninocut.contactsheet/v1\""));

    let timeline = ok(&session, &["inspect", "--timeline", "0:3", "--backend", "cpu"]);
    assert_eq!(timeline["frames"].as_array().unwrap().len(), 3);
    err(
        &session,
        &["inspect", "--frame", "0", "--values", "--timeline", "0:1"],
        "invalid_argument",
    );
}

#[test]
fn timeline_audio_analyze_and_audio_tools() {
    let session = TestSession::new("m23-audio");
    let project = create_project(&session, "Audio");
    let tone = session.root.join("tone.wav");
    let synth = ok(
        &session,
        &["audio", "synth", "--output", &path_str(&tone), "--waveform", "sine",
          "--duration", "0.6", "--frequency", "440", "--amplitude", "0.5",
          "--attack", "0.01", "--decay", "0.05", "--sustain", "0.7", "--release", "0.05",
          "--seed", "7", "--pan", "-0.2", "--sample-rate", "48000"],
    );
    assert_eq!(synth["sample_rate"], 48000);
    assert_eq!(synth["channels"], 2);
    assert_eq!(synth["source"], "sine");
    assert!(synth["frames"].as_u64().unwrap() > 0);
    assert!(synth["analysis"]["integrated_lufs"].is_number());
    assert!(tone.is_file());

    let preset = session.root.join("hat.wav");
    let preset_data = ok(
        &session,
        &["audio", "synth", "--output", &path_str(&preset), "--preset", "hi-hat",
          "--duration", "0.1", "--amplitude", "0.8"],
    );
    assert_eq!(preset_data["source"], "hi_hat");
    assert!(preset.is_file());

    let wav_analysis = ok(&session, &["audio", "analyze", &path_str(&tone)]);
    assert_eq!(wav_analysis["format"], "wav");
    assert_eq!(wav_analysis["sample_rate"], 48000);
    assert_eq!(wav_analysis["channels"], 2);
    assert!(wav_analysis["analysis"]["peak_dbfs"].is_number());

    let audio = ninocut_codec::decode_wav_pcm16(&std::fs::read(&tone).expect("read wav"))
        .expect("decode wav");
    let mp3_path = session.root.join("tone.mp3");
    let mp3_bytes = ninocut_codec::encode_mp3(&audio, 128).expect("encode mp3");
    std::fs::write(&mp3_path, mp3_bytes).expect("write mp3");
    let mp3_analysis = ok(&session, &["audio", "analyze", &path_str(&mp3_path)]);
    assert_eq!(mp3_analysis["format"], "mp3");
    assert_eq!(mp3_analysis["channels"], 2);
    let flac_path = session.root.join("tone.flac");
    let flac_bytes = ninocut_codec::encode_flac(&audio).expect("encode flac");
    std::fs::write(&flac_path, flac_bytes).expect("write flac");
    let flac_analysis = ok(&session, &["audio", "analyze", &path_str(&flac_path)]);
    assert_eq!(flac_analysis["format"], "flac");
    assert_eq!(flac_analysis["channels"], 2);

    let outside = session
        .root
        .parent()
        .unwrap()
        .join(format!("outside-m23-{}.wav", session.id));
    let _ = std::fs::write(&outside, std::fs::read(&tone).unwrap());
    let contained = err(
        &session,
        &["audio", "analyze", &path_str(&outside)],
        "invalid_state",
    );
    assert!(contained["error"]["message"].as_str().unwrap().contains("outside"));
    let _ = std::fs::remove_file(&outside);

    ok(
        &session,
        &["asset", "import", &path_str(&tone), "--id", "tone", "--filename", "tone.wav"],
    );
    ok(&session, &["timeline", "create", "--duration", "0.25"]);
    ok(&session, &["timeline", "track", "add", "--id", "audio", "--kind", "audio", "--gain", "0.8", "--pan", "0.1"]);
    ok(
        &session,
        &["timeline", "clip", "add", "audio", "--id", "bed", "--kind", "audio",
          "--asset", "tone", "--start", "0", "--duration", "0.25", "--fade-in", "0.02",
          "--fade-out", "0.02"],
    );
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["tracks"][0]["audible"], true);
    assert_eq!(report["clips"][0]["asset"], "tone");
    assert_eq!(report["clips"][0]["asset_available"], true);
    assert_eq!(report["clips"][0]["speed_supported"], true);
    assert!(report["mix"]["analysis"]["peak_dbfs"].is_number());
    assert_eq!(report["missing_assets"].as_array().unwrap().len(), 0);

    ok(
        &session,
        &["timeline", "track", "add", "--id", "extra", "--kind", "audio"],
    );
    ok(
        &session,
        &["timeline", "clip", "add", "extra", "--id", "ghost-clip", "--kind", "audio",
          "--asset", "ghost", "--start", "0", "--duration", "0.25"],
    );
    ok(&session, &["timeline", "clip", "update", "bed", "--speed", "2"]);
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["missing_assets"], serde_json::json!(["ghost"]));
    let bed = report["clips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|clip| clip["id"] == "bed")
        .unwrap();
    assert_eq!(bed["speed_supported"], false);
    assert!(bed["warning"].as_str().is_some());
    let warning_codes: Vec<&str> = report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|warning| warning["code"].as_str())
        .collect();
    assert!(warning_codes.contains(&"timeline_audio_speed"));
    assert!(warning_codes.contains(&"timeline_audio_missing_asset"));
    assert!(report["mix"].is_null() || report["mix"]["analysis"].is_object());
}

#[test]
fn capabilities_filter_flags_and_classification() {
    let session = TestSession::new("m23-caps");
    let all = global(&session, &["capabilities", "--json"]);
    let commands = all["data"].as_array().expect("capabilities array");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    for name in [
        "animation.clip.update",
        "animation.clip.duplicate",
        "animation.clip.stagger",
        "animation.channel.shift",
        "animation.modifier.list",
        "animation.modifier.add",
        "animation.modifier.remove",
        "timeline.audio",
        "audio.synth",
        "audio.analyze",
    ] {
        assert_eq!(find(name)["implemented"], true, "{name}");
    }
    let render = find("render.start");
    assert_eq!(render["requires_session"], true);
    assert_eq!(render["mutating"], true);
    let flags = render["flags"].as_array().expect("flags");
    let flag = |long: &str| {
        flags
            .iter()
            .find(|flag| flag["long"] == long)
            .unwrap_or_else(|| panic!("missing flag --{long}: {flags:?}"))
    };
    let strict = flag("strict-warnings");
    assert_eq!(strict["takes_value"], false);
    assert!(strict["aliases"].as_array().unwrap().iter().any(|alias| alias == "fail-on-warning"));
    let preset = flag("encoding-preset");
    assert_eq!(preset["possible_values"], serde_json::json!(["web", "balanced", "high"]));
    assert_eq!(flag("target-lufs")["default"], "-14");
    assert!(flag("json")["global"].as_bool().unwrap());
    let node_update = find("node.update");
    assert_eq!(node_update["requires_session"], true);
    assert_eq!(node_update["mutating"], true);
    let node_flags = node_update["flags"].as_array().unwrap();
    let anchor_mode = node_flags
        .iter()
        .find(|flag| flag["long"] == "anchor-mode")
        .expect("anchor-mode flag");
    assert_eq!(anchor_mode["possible_values"], serde_json::json!(["legacy", "pivot"]));
    assert!(node_flags.iter().any(|flag| flag["long"] == "project"));
    assert_eq!(find("node.list")["mutating"], false);
    assert_eq!(find("project.validate")["mutating"], false);
    assert_eq!(find("timeline.audio")["requires_session"], true);
    assert_eq!(find("timeline.audio")["mutating"], false);
    assert_eq!(find("audio.synth")["mutating"], true);
    assert_eq!(find("audio.analyze")["mutating"], false);
    assert_eq!(find("inspect")["requires_session"], true);
    assert_eq!(find("inspect")["mutating"], false);
    assert_eq!(find("status")["requires_session"], false);
    assert_eq!(find("session.start")["requires_session"], false);
    assert_eq!(find("session.start")["mutating"], true);
    assert_eq!(find("plugin.list")["requires_session"], false);
    assert_eq!(find("plugin.search")["mutating"], false);
    assert_eq!(find("get-skills")["requires_session"], false);

    let filtered = global(&session, &["capabilities", "--json", "node.update"]);
    assert_eq!(filtered["data"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["data"][0]["command"], "node.update");
    let missing = session
        .command()
        .args(["capabilities", "--json", "does.not.exist"])
        .output()
        .expect("run capabilities");
    assert_eq!(missing.status.code(), Some(20));
    assert_eq!(parse(&missing)["error"]["code"], "not_found");
}
