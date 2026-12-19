//! Issue #16 regression coverage: rounded rect pause bars inside a scaled
//! pivot group render once with no ghost copy on CPU and GPU.

use ninocut_core::{Color, FrameRate, NodeId, Vec2, Vec3};
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{AnchorMode, CornerRadii, Effect, Node, NodeKind, Scene};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
const BAR_WIDTH: f32 = 15.0;
const BAR_HEIGHT: f32 = 46.0;
const CORNER_RADIUS: f32 = 3.0;
const BAR_OFFSET: f32 = 17.0;

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn black() -> Color {
    Color::from_srgba8(0, 0, 0, 255)
}

fn white() -> Color {
    Color::from_srgba8(255, 255, 255, 255)
}

fn rate() -> FrameRate {
    FrameRate::new(60, 1).unwrap()
}

fn scene_with_scale(scale: f32, with_color_adjust: bool) -> Scene {
    let mut scene = Scene::new(WIDTH as f32, HEIGHT as f32, black()).unwrap();
    let group_id = id("zoom");
    let mut group = Node::group(group_id.clone());
    group.transform.position = Vec3::new(160.0, 120.0, 0.0);
    group.transform.scale = Vec3::new(scale, scale, 1.0);
    group.transform.anchor = Vec2::new(0.5, 0.5);
    group.anchor_mode = AnchorMode::Pivot;
    scene.add_node(group).unwrap();
    for (name, dx) in [("barL", -BAR_OFFSET), ("barR", BAR_OFFSET)] {
        let bar_id = id(name);
        let mut bar = Node::rect(bar_id.clone(), Vec2::new(BAR_WIDTH, BAR_HEIGHT));
        bar.kind = NodeKind::Rect {
            size: Vec2::new(BAR_WIDTH, BAR_HEIGHT),
            corner_radii: CornerRadii::uniform(CORNER_RADIUS),
        };
        bar.transform.position = Vec3::new(dx, 0.0, 0.0);
        bar.transform.anchor = Vec2::new(0.5, 0.5);
        bar.anchor_mode = AnchorMode::Pivot;
        bar.material.fill = Some(white());
        if with_color_adjust {
            // Zero-reach native effects use a bounded scratch region with a
            // one-column tail; the tail must not sample the scaled AA fringe.
            bar.effects.push(Effect::ColorAdjust {
                brightness: 1.0,
                contrast: 1.0,
                saturation: 1.0,
            });
        }
        scene.add_node(bar).unwrap();
        scene.reparent(&bar_id, Some(&group_id), None).unwrap();
    }
    scene
}

fn expected_bar_rects(scale: f32) -> [(f32, f32, f32, f32); 2] {
    let half_width = BAR_WIDTH * 0.5 * scale;
    let half_height = BAR_HEIGHT * 0.5 * scale;
    [-(BAR_OFFSET * scale), BAR_OFFSET * scale].map(|dx| {
        (
            160.0 + dx - half_width,
            120.0 - half_height,
            160.0 + dx + half_width,
            120.0 + half_height,
        )
    })
}

fn assert_no_ghost(frame: &Frame, scale: f32, label: &str) {
    assert_eq!(frame.width(), WIDTH, "{label}");
    assert_eq!(frame.height(), HEIGHT, "{label}");
    let background = [0u8, 0, 0, 255];
    let bars = expected_bar_rects(scale);
    let margin = 0.5 * scale + 1.5;
    let mut non_black = 0u64;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let px = frame.pixel(x, y).unwrap();
            let cx = x as f32 + 0.5;
            let cy = y as f32 + 0.5;
            let inside_expected = bars.iter().any(|(left, top, right, bottom)| {
                cx >= *left - margin
                    && cx <= *right + margin
                    && cy >= *top - margin
                    && cy <= *bottom + margin
            });
            if !inside_expected {
                assert_eq!(
                    px, background,
                    "{label}: stray pixel at ({x},{y}) outside expected bars (scale {scale})"
                );
            }
            if px != background {
                non_black += 1;
            }
        }
    }
    let expected_area = 2.0
        * (BAR_WIDTH * BAR_HEIGHT
            - (4.0 - std::f32::consts::PI) * CORNER_RADIUS * CORNER_RADIUS)
        * scale
        * scale;
    let count = non_black as f64;
    assert!(
        count >= expected_area as f64 * 0.9 && count <= expected_area as f64 * 1.25,
        "{label}: non-background pixel count {count} outside expected area {expected_area} (scale {scale})"
    );
    for (index, (left, top, right, bottom)) in bars.iter().enumerate() {
        let center = frame
            .pixel(((left + right) * 0.5).floor() as u32, ((top + bottom) * 0.5).floor() as u32)
            .unwrap();
        assert_eq!(
            center,
            [255, 255, 255, 255],
            "{label}: bar {index} center not white (scale {scale})"
        );
        let corner = frame
            .pixel(left.floor() as u32, top.floor() as u32)
            .unwrap();
        assert_eq!(
            corner, background,
            "{label}: rounded corner pixel painted (scale {scale})"
        );
    }
    let mut runs = 0usize;
    let mut in_run = false;
    for x in 0..WIDTH {
        let painted = frame.pixel(x, 120).unwrap() != background;
        if painted && !in_run {
            runs += 1;
        }
        in_run = painted;
    }
    assert_eq!(runs, 2, "{label}: expected two painted runs on center row (scale {scale})");
}

fn assert_close(gpu: &Frame, cpu: &Frame, tolerance: u8, label: &str) {
    let mut worst = 0u8;
    let mut worst_at = None;
    let mut over = 0usize;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let actual = gpu.pixel(x, y).unwrap();
            let expected = cpu.pixel(x, y).unwrap();
            let mut pixel_over = false;
            for channel in 0..4 {
                let diff = actual[channel].abs_diff(expected[channel]);
                if diff > worst {
                    worst = diff;
                    worst_at = Some((x, y, actual, expected, channel));
                }
                if diff > tolerance {
                    pixel_over = true;
                }
            }
            if pixel_over {
                over += 1;
            }
        }
    }
    assert!(
        worst <= tolerance,
        "{label}: GPU/CPU worst channel difference {worst} exceeds {tolerance} at {worst_at:?}; {over} pixels over tolerance"
    );
}

#[test]
fn scaled_group_pause_bars_have_no_ghost_on_cpu_and_gpu() {
    let gpu = match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU parity: {error}");
            None
        }
    };
    let cpu_renderer = SceneRenderer::new(Backend::Cpu).unwrap();
    for scale in [2.28f32, 2.94] {
        for with_color_adjust in [false, true] {
            let effect = if with_color_adjust { " with color_adjust" } else { "" };
            let label = format!("scale {scale}{effect}");
            let scene = scene_with_scale(scale, with_color_adjust);
            let rendered = cpu_renderer
                .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .unwrap();
            assert_no_ghost(&rendered.frame, scale, &format!("CPU {label}"));
            if let Some(gpu) = &gpu {
                let gpu_rendered = gpu
                    .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
                    .unwrap();
                assert_eq!(gpu_rendered.backend, Backend::Gpu);
                assert!(
                    gpu_rendered.warnings.is_empty(),
                    "GPU scene rendered with warnings: {:?}",
                    gpu_rendered.warnings
                );
                assert_no_ghost(&gpu_rendered.frame, scale, &format!("GPU {label}"));
                assert_close(&gpu_rendered.frame, &rendered.frame, 8, &label);
            }
        }
    }
}
