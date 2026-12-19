//! Issue #21 regression coverage: group masks must clip composed children on
//! CPU, GPU, and partial dirty-region renders (including nested group masks).

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2, Vec3};
use ninocut_engine::{AssetMap, HtmlStates, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Mask, MaskId, MaskShape, Node, Scene};

const WIDTH: u32 = 700;
const HEIGHT: u32 = 1600;
const GROUP_X: f32 = 24.0;
const GROUP_Y: f32 = 40.0;
const MASK_WIDTH: f32 = 652.0;
const MASK_HEIGHT: f32 = 1468.0;
const MASK_RADIUS: f32 = 82.0;

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn fill(red: u8, green: u8, blue: u8) -> Color {
    Color::from_srgba8(red, green, blue, 255)
}

fn transparent_scene() -> Scene {
    Scene::new(WIDTH as f32, HEIGHT as f32, Color::TRANSPARENT).unwrap()
}

fn rect(name: &str, x: f32, y: f32, width: f32, height: f32, color: Color) -> Node {
    let mut node = Node::rect(id(name), Vec2::new(width, height));
    node.transform.position = Vec3::new(x, y, 0.0);
    node.material.fill = Some(color);
    node
}

fn mask(name: &str, width: f32, height: f32, radius: f32) -> Mask {
    Mask::new(
        MaskId::new(name).unwrap(),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
            corner_radius: radius,
        },
    )
}

fn group_scene() -> Scene {
    let mut scene = transparent_scene();
    let group_id = id("feed");
    let mut group = Node::group(group_id.clone());
    group.transform.position = Vec3::new(GROUP_X, GROUP_Y, 0.0);
    group
        .masks
        .push(mask("m_feed", MASK_WIDTH, MASK_HEIGHT, MASK_RADIUS));
    scene.add_node(group).unwrap();

    // Children deliberately overflow the rounded mask on the right and bottom
    // (up to local y=1560, beyond the 1468 px screen mask).
    let mut child = rect("pin", 0.0, 0.0, 700.0, 1560.0, fill(255, 0, 0));
    child.parent = Some(group_id);
    scene.add_node(child).unwrap();
    scene
}

fn nested_group_scene() -> Scene {
    let mut scene = transparent_scene();
    let outer_id = id("outer");
    let mut outer = Node::group(outer_id.clone());
    outer.transform.position = Vec3::new(GROUP_X, GROUP_Y, 0.0);
    outer
        .masks
        .push(mask("m_outer", MASK_WIDTH, MASK_HEIGHT, MASK_RADIUS));
    scene.add_node(outer).unwrap();

    // Inner mask A clips green content while staying inside the outer mask.
    let inner_a_id = id("inner_a");
    let mut inner_a = Node::group(inner_a_id.clone());
    inner_a.transform.position = Vec3::new(100.0, 400.0, 0.0);
    inner_a.masks.push(mask("m_inner_a", 300.0, 300.0, 40.0));
    inner_a.parent = Some(outer_id.clone());
    scene.add_node(inner_a).unwrap();
    let mut green = rect("green", 0.0, 0.0, 700.0, 1000.0, fill(0, 255, 0));
    green.parent = Some(inner_a_id);
    scene.add_node(green).unwrap();

    // Inner mask B extends below the outer mask; the outer mask must still
    // clip the composed inner group content.
    let inner_b_id = id("inner_b");
    let mut inner_b = Node::group(inner_b_id.clone());
    inner_b.transform.position = Vec3::new(100.0, 1200.0, 0.0);
    inner_b.masks.push(mask("m_inner_b", 400.0, 300.0, 20.0));
    inner_b.parent = Some(outer_id);
    scene.add_node(inner_b).unwrap();
    let mut blue = rect("blue", 0.0, 0.0, 500.0, 400.0, fill(0, 0, 255));
    blue.parent = Some(inner_b_id);
    scene.add_node(blue).unwrap();
    scene
}

fn assert_pixel_near(
    frame: &Frame,
    x: u32,
    y: u32,
    expected: [u8; 4],
    tolerance: u8,
    label: &str,
) {
    let actual = frame.pixel(x, y).expect("pixel inside frame");
    for channel in 0..4 {
        let diff = actual[channel].abs_diff(expected[channel]);
        assert!(
            diff <= tolerance,
            "{label}: pixel ({x},{y}) expected {expected:?}, got {actual:?}"
        );
    }
}

fn assert_frames_close(left: &Frame, right: &Frame, tolerance: u8, label: &str) {
    assert_eq!(left.width(), right.width(), "{label}: width");
    assert_eq!(left.height(), right.height(), "{label}: height");
    for (index, (actual, expected)) in left
        .pixels()
        .chunks_exact(4)
        .zip(right.pixels().chunks_exact(4))
        .enumerate()
    {
        for channel in 0..4 {
            let diff = actual[channel].abs_diff(expected[channel]);
            assert!(
                diff <= tolerance,
                "{label}: channel {channel} differs by {diff} at pixel {} ({actual:?} vs {expected:?})",
                index
            );
        }
    }
}

fn assert_group_mask_pixels(frame: &Frame, label: &str) {
    let opaque_red = [255, 0, 0, 255];
    let transparent = [0, 0, 0, 0];
    // Center and points safely inside the rounded mask.
    assert_pixel_near(frame, 350, 740, opaque_red, 8, label);
    assert_pixel_near(frame, 124, 140, opaque_red, 8, label);
    assert_pixel_near(frame, 672, 740, opaque_red, 8, label);
    assert_pixel_near(frame, 350, 1505, opaque_red, 8, label);
    // Children extend here, but the group mask clips them.
    assert_pixel_near(frame, 350, 1540, transparent, 8, label);
    assert_pixel_near(frame, 684, 740, transparent, 8, label);
    assert_pixel_near(frame, 350, 1510, transparent, 8, label);
    assert_pixel_near(frame, 678, 740, transparent, 8, label);
    // Outside the rounded corner (local 5.5,5.5 vs radius 82).
    assert_pixel_near(frame, 29, 45, transparent, 8, label);
}

fn gpu_renderer() -> Option<SceneRenderer> {
    match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU parity: {error}");
            None
        }
    }
}

#[test]
fn group_mask_clips_children_on_cpu_gpu_and_dirty_regions() {
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let scene = group_scene();
    let full = cpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(
        full.warnings.is_empty(),
        "CPU group mask render emitted warnings: {:?}",
        full.warnings
    );
    assert_group_mask_pixels(&full.frame, "CPU full");

    for dirty in [
        // Bottom band: mask edge y=1508 and overflowing child below it.
        Rect::new(0.0, 1400.0, 700.0, 200.0),
        // Right band: mask edge x=676 and overflowing child to the right.
        Rect::new(650.0, 40.0, 50.0, 1468.0),
    ] {
        let partial = cpu
            .render_dirty(
                &scene,
                &AssetMap::new(),
                &HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &full.frame,
                dirty,
            )
            .unwrap();
        assert!(
            partial.warnings.is_empty(),
            "CPU dirty group mask render emitted warnings: {:?}",
            partial.warnings
        );
        assert_eq!(
            partial.frame.pixels(),
            full.frame.pixels(),
            "CPU dirty render {dirty:?} must match the full masked frame"
        );
        assert_group_mask_pixels(&partial.frame, "CPU dirty");
    }

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_full = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_full.backend, Backend::Gpu);
    assert!(
        gpu_full.warnings.is_empty(),
        "GPU group mask render emitted warnings: {:?}",
        gpu_full.warnings
    );
    assert_group_mask_pixels(&gpu_full.frame, "GPU full");
    assert_frames_close(&gpu_full.frame, &full.frame, 8, "group mask CPU/GPU parity");

    for dirty in [
        Rect::new(0.0, 1400.0, 700.0, 200.0),
        Rect::new(650.0, 40.0, 50.0, 1468.0),
    ] {
        let partial = gpu
            .render_dirty(
                &scene,
                &AssetMap::new(),
                &HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &gpu_full.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(partial.backend, Backend::Gpu);
        assert!(
            partial.warnings.is_empty(),
            "GPU dirty group mask render emitted warnings: {:?}",
            partial.warnings
        );
        assert_frames_close(
            &partial.frame,
            &gpu_full.frame,
            8,
            "GPU dirty render matches full masked frame",
        );
        assert_group_mask_pixels(&partial.frame, "GPU dirty");
    }
}

#[test]
fn nested_group_masks_intersect_children_on_cpu_and_gpu() {
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let scene = nested_group_scene();
    let full = cpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(
        full.warnings.is_empty(),
        "CPU nested group mask render emitted warnings: {:?}",
        full.warnings
    );

    let assert_nested = |frame: &Frame, label: &str| {
        let green = [0, 255, 0, 255];
        let blue = [0, 0, 255, 255];
        let transparent = [0, 0, 0, 0];
        // Inside both outer and inner_a masks.
        assert_pixel_near(frame, 274, 590, green, 8, label);
        // Inside outer mask and painted by green child, but outside inner_a mask.
        assert_pixel_near(frame, 500, 600, transparent, 8, label);
        // Inside both outer and inner_b masks.
        assert_pixel_near(frame, 300, 1300, blue, 8, label);
        // Inside outer and painted by blue child, but outside inner_b mask.
        assert_pixel_near(frame, 600, 1300, transparent, 8, label);
        // Inside inner_b mask and painted, but below the outer mask bottom.
        assert_pixel_near(frame, 300, 1520, transparent, 8, label);
        // Outside the outer rounded corner.
        assert_pixel_near(frame, 29, 45, transparent, 8, label);
    };
    assert_nested(&full.frame, "CPU nested full");

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_full = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_full.backend, Backend::Gpu);
    assert!(
        gpu_full.warnings.is_empty(),
        "GPU nested group mask render emitted warnings: {:?}",
        gpu_full.warnings
    );
    assert_nested(&gpu_full.frame, "GPU nested full");
    assert_frames_close(
        &gpu_full.frame,
        &full.frame,
        8,
        "nested group masks CPU/GPU parity",
    );
}
