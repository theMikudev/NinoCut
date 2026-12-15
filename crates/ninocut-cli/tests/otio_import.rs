use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{Color, NodeId, Time};
use ninocut_engine::Project;
use ninocut_otio::items::{Clip, Stack, StackChild, Timeline as OtioTimeline, Track, TrackChild};
use ninocut_otio::media::{ExternalReference, MediaReference};
use ninocut_otio::time::{RationalTime, TimeRange};
use ninocut_render::Frame;
use ninocut_scene::{Node, NodeKind};
use std::process::Command;

fn rt(value: f64, rate: f64) -> RationalTime {
    RationalTime::new(value, rate).unwrap()
}

fn range(start: f64, duration: f64, rate: f64) -> TimeRange {
    TimeRange::new(rt(start, rate), rt(duration, rate)).unwrap()
}

#[test]
fn project_import_otio_copies_media_and_sets_the_timeline() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-otio-{}-{unique}",
        std::process::id()
    ));
    let media = root.join("media");
    std::fs::create_dir_all(&media).unwrap();
    Frame::filled(2, 2, Color::from_srgba8(30, 200, 40, 255))
        .unwrap()
        .save_png(&media.join("frame.png"))
        .unwrap();

    let mut project = Project::new("OTIO", 16.0, 16.0).unwrap();
    let id = NodeId::new("title").unwrap();
    let mut text = Node::new(id, NodeKind::text("Imported"));
    text.transform.position = ninocut_core::Vec3::new(2.0, 2.0, 0.0);
    project.scene.add_node(text).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let clip = Clip::new("shot")
        .with_source_range(range(0.0, 1.0, 30.0))
        .with_media_reference(MediaReference::External(ExternalReference::new("media/frame.png")));
    let video = Track::video("V1").with_children(vec![TrackChild::Clip(clip)]);
    let stack = Stack::new("tracks").with_children(vec![StackChild::Track(video)]);
    let otio = OtioTimeline::new("import")
        .with_global_start_time(rt(0.0, 30.0))
        .with_tracks(stack);
    let otio_path = root.join("timeline.otio");
    std::fs::write(&otio_path, serde_json::to_string_pretty(&otio).unwrap()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "import-otio",
            otio_path.to_str().unwrap(),
            "--project",
            project_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("import otio");
    assert!(
        output.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["data"]["tracks"], 1);
    assert_eq!(response["data"]["clips"], 1);
    assert_eq!(response["data"]["assets"], 1);
    assert_eq!(response["data"]["copied_media"], 1);

    let loaded = Project::load(&project_path).unwrap();
    let timeline = loaded.timeline.expect("timeline was imported");
    assert_eq!(timeline.tracks.len(), 1);
    assert_eq!(timeline.tracks[0].clips[0].start, Time::ZERO);
    assert!(root.join("assets").join("frame.png").is_file());

    let frame_path = root.join("frame.png");
    let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            frame_path.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render imported timeline");
    assert!(
        render.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&render.stderr)
    );
    let frame = Frame::load_png(&frame_path).unwrap();
    let pixel = frame.pixel(8, 8).unwrap();
    assert!(pixel[1] > 150, "imported image clip was not composited: {pixel:?}");

    let _ = std::fs::remove_dir_all(root);
}