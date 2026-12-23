use std::collections::BTreeMap;

use ninocut_anim::{pop_in, ClipId};
use ninocut_core::{Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::render::DEFAULT_FRAME_CACHE_BYTES;
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::Backend;
use ninocut_scene::{Node, NodeKind, Scene};

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn options(width: u32, height: u32) -> RenderOptions {
    RenderOptions {
        width: Some(width),
        height: Some(height),
        backend: Backend::Cpu,
        motion_blur: None,
    }
}

#[test]
fn ten_thousand_cache_insertions_stay_bounded() {
    const BUDGET: usize = 4 * 1024;
    let renderer = SceneRenderer::with_cache_budget(Backend::Cpu, BUDGET).unwrap();
    let mut scene = Scene::new(8.0, 8.0, Color::BLACK).unwrap();
    let assets = AssetMap::new();
    let opts = options(8, 8);

    for index in 0..10_000usize {
        let red = (index % 256) as u8;
        let green = ((index / 256) % 256) as u8;
        let blue = ((index / 65_536) % 256) as u8;
        scene
            .set_background(Color::from_srgba8(red, green, blue, 255))
            .unwrap();
        let rendered = renderer
            .render(&scene, &assets, 0, rate(), opts)
            .unwrap_or_else(|error| panic!("render {index} failed: {error}"));
        assert_eq!((rendered.frame.width(), rendered.frame.height()), (8, 8));

        let report = renderer.cache_report();
        assert!(
            report.within_budget(),
            "cache exceeded its budget at insertion {index}: {report:?}"
        );
        assert_eq!(report.budget_bytes, BUDGET);
        assert!(
            report.entries <= BUDGET / 256,
            "entry count escaped the derived bound at insertion {index}: {report:?}"
        );
    }

    let final_report = renderer.cache_report();
    assert_eq!(final_report.entries, BUDGET / 256);
    assert_eq!(final_report.bytes, BUDGET);
    assert_eq!(renderer.cache_bytes(), BUDGET);
    assert_eq!(renderer.cache_entries(), BUDGET / 256);
}

#[test]
fn long_render_loop_stays_within_budget_and_repeats_exactly() {
    const BUDGET: usize = 32 * 1024;
    const FRAME_BYTES: usize = 32 * 32 * 4;
    let renderer = SceneRenderer::with_cache_budget(Backend::Cpu, BUDGET).unwrap();
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(8, 10, 18, 255)).unwrap();
    let id = NodeId::new("soak-rect").unwrap();
    let mut node = Node::new(id.clone(), NodeKind::rect(Vec2::new(20.0, 20.0)));
    node.material.fill = Some(Color::from_srgba8(80, 200, 180, 255));
    node.transform.position = Vec3::new(6.0, 6.0, 0.0);
    scene.add_node(node).unwrap();
    let clip = pop_in(
        ClipId::new("soak-pop").unwrap(),
        Time::ZERO,
        Time::new(40, 1).unwrap(),
        0.4,
    )
    .unwrap();
    scene.attach_animation(&id, clip).unwrap();

    let assets = AssetMap::new();
    let opts = options(32, 32);
    let mut selected = BTreeMap::new();

    for frame in 0..1_000u64 {
        let rendered = renderer
            .render(&scene, &assets, frame, rate(), opts)
            .unwrap_or_else(|error| panic!("frame {frame} failed: {error}"));
        let report = renderer.cache_report();
        assert!(
            report.within_budget(),
            "cache exceeded its budget at frame {frame}: {report:?}"
        );
        assert!(
            report.entries <= BUDGET / FRAME_BYTES,
            "entry count escaped the derived bound at frame {frame}: {report:?}"
        );
        if matches!(frame, 0 | 500 | 999) {
            selected.insert(frame, rendered.frame.content_hash());
        }
    }

    let final_report = renderer.cache_report();
    assert_eq!(final_report.budget_bytes, BUDGET);
    assert_eq!(final_report.bytes, BUDGET);
    assert_eq!(final_report.entries, BUDGET / FRAME_BYTES);
    assert_eq!(renderer.cache_entries(), BUDGET / FRAME_BYTES);

    renderer.clear_cache();
    for (frame, expected) in selected {
        let rendered = renderer
            .render(&scene, &assets, frame, rate(), opts)
            .unwrap_or_else(|error| panic!("repeat frame {frame} failed: {error}"));
        assert_eq!(
            rendered.frame.content_hash(),
            expected,
            "frame {frame} changed after eviction and re-render"
        );
    }
}

#[test]
fn cache_report_tracks_budget_changes() {
    let renderer = SceneRenderer::with_cache_budget(Backend::Cpu, 12_345).unwrap();
    let mut report = renderer.cache_report();
    assert_eq!(report.budget_bytes, 12_345);
    assert_eq!(report.bytes, 0);
    assert_eq!(report.entries, 0);
    assert!(report.within_budget());

    let mut scene = Scene::new(16.0, 16.0, Color::WHITE).unwrap();
    scene
        .set_background(Color::from_srgba8(1, 2, 3, 255))
        .unwrap();
    let assets = AssetMap::new();
    let opts = options(16, 16);
    renderer.render(&scene, &assets, 0, rate(), opts).unwrap();
    report = renderer.cache_report();
    assert_eq!(report.entries, 1);
    assert_eq!(report.bytes, 16 * 16 * 4);

    renderer.set_cache_budget(512);
    report = renderer.cache_report();
    assert_eq!(report.budget_bytes, 512);
    assert_eq!(report.entries, 0);
    assert_eq!(report.bytes, 0);

    renderer.render(&scene, &assets, 0, rate(), opts).unwrap();
    report = renderer.cache_report();
    assert_eq!(report.entries, 0, "a frame larger than the budget must not cache");

    renderer.set_cache_budget(DEFAULT_FRAME_CACHE_BYTES);
    renderer.render(&scene, &assets, 0, rate(), opts).unwrap();
    report = renderer.cache_report();
    assert_eq!(report.budget_bytes, DEFAULT_FRAME_CACHE_BYTES);
    assert_eq!(report.entries, 1);
    assert_eq!(report.bytes, 16 * 16 * 4);
    assert!(report.within_budget());
}