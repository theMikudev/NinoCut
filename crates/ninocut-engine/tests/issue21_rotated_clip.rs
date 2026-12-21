//! Issue #21: rotated image fit cover/contain/none and video nodes clip
//! exactly in node-local space on CPU/GPU, without `clip_approximated`, and
//! keep dirty-render/cache parity.

use ninocut_core::{AssetId, Color, FrameRate, NodeId, Rect, Vec2, Vec3};
use ninocut_engine::{AssetMap, HtmlStates, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{AnchorMode, CornerRadii, ImageFit, Node, NodeKind, Scene};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 160;
const CENTER_X: f32 = 80.0;
const CENTER_Y: f32 = 80.0;
const COVER_X: f32 = -48.0;
const CONTAIN_X: f32 = -16.0;
const NONE_X: f32 = 16.0;
const VIDEO_X: f32 = 48.0;
const NODE_SIZE: f32 = 16.0;

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn split_frame(width: u32, height: u32) -> Frame {
    let mut frame = Frame::new(width, height).unwrap();
    for y in 0..height {
        for x in 0..width {
            let pixel = if x < width / 2 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            frame.set_pixel(x, y, pixel);
        }
    }
    frame
}

fn image_child(name: &str, parent: &NodeId, asset: &AssetId, fit: ImageFit, x: f32) -> Node {
    let mut node = Node::new(
        id(name),
        NodeKind::Image {
            asset: asset.clone(),
            size: Vec2::new(NODE_SIZE, NODE_SIZE),
            fit,
            corner_radii: CornerRadii::uniform(0.0),
        },
    );
    node.parent = Some(parent.clone());
    node.anchor_mode = AnchorMode::Pivot;
    node.transform.anchor = Vec2::new(0.5, 0.5);
    node.transform.position = Vec3::new(x, 0.0, 0.0);
    node
}

fn video_child(name: &str, parent: &NodeId, asset: &AssetId, x: f32) -> Node {
    let mut node = Node::new(
        id(name),
        NodeKind::video(asset.clone(), Vec2::new(NODE_SIZE, NODE_SIZE)),
    );
    node.parent = Some(parent.clone());
    node.anchor_mode = AnchorMode::Pivot;
    node.transform.anchor = Vec2::new(0.5, 0.5);
    node.transform.position = Vec3::new(x, 0.0, 0.0);
    node
}

fn rotated_scene(angle_deg: f32, scale: Vec2) -> (Scene, AssetMap) {
    let mut scene = Scene::new(WIDTH as f32, HEIGHT as f32, Color::TRANSPARENT).unwrap();
    let group_id = id("rig");
    let mut group = Node::group(group_id.clone());
    group.anchor_mode = AnchorMode::Pivot;
    group.transform.anchor = Vec2::new(0.5, 0.5);
    group.transform.position = Vec3::new(CENTER_X, CENTER_Y, 0.0);
    group.transform.rotation = Vec3::new(0.0, 0.0, angle_deg);
    group.transform.scale = Vec3::new(scale.x, scale.y, 1.0);
    scene.add_node(group).unwrap();

    let wide = AssetId::new("wide.png").unwrap();
    let wide_none = AssetId::new("wide-none.png").unwrap();
    let clip = AssetId::new("clip.mp4").unwrap();
    scene
        .add_node(image_child("cover", &group_id, &wide, ImageFit::Cover, COVER_X))
        .unwrap();
    scene
        .add_node(image_child(
            "contain",
            &group_id,
            &wide,
            ImageFit::Contain,
            CONTAIN_X,
        ))
        .unwrap();
    scene
        .add_node(image_child(
            "none",
            &group_id,
            &wide_none,
            ImageFit::None,
            NONE_X,
        ))
        .unwrap();
    scene
        .add_node(video_child("video", &group_id, &clip, VIDEO_X))
        .unwrap();

    let mut assets = AssetMap::new();
    assets.insert_image(wide, split_frame(8, 4));
    assets.insert_image(wide_none, split_frame(32, 16));
    assets.insert_video_frame(clip, split_frame(8, 4));
    (scene, assets)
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

fn target_point(center_x: f32, angle_deg: f32, scale: Vec2, local: Vec2) -> Vec2 {
    let angle = angle_deg.to_radians();
    let (sin, cos) = angle.sin_cos();
    let scaled_x = (center_x + local.x) * scale.x;
    let scaled_y = local.y * scale.y;
    Vec2::new(
        CENTER_X + cos * scaled_x - sin * scaled_y,
        CENTER_Y + sin * scaled_x + cos * scaled_y,
    )
}

fn point_pixel(point: Vec2) -> (u32, u32) {
    (
        point.x.floor().max(0.0) as u32,
        point.y.floor().max(0.0) as u32,
    )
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

fn assert_alpha_near(frame: &Frame, x: u32, y: u32, expected: u8, tolerance: u8, label: &str) {
    let pixel = frame.pixel(x, y).expect("pixel inside frame");
    assert!(
        pixel[3].abs_diff(expected) <= tolerance,
        "{label}: pixel ({x},{y}) expected alpha {expected}, got {pixel:?}"
    );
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
                "{label}: channel {channel} differs by {diff} at pixel {index} ({actual:?} vs {expected:?})"
            );
        }
    }
}

#[test]
fn rotated_group_image_fits_and_video_clip_locally_without_clip_approximated() {
    let angle = 30.0;
    let scale = Vec2::new(1.2, 0.8);
    let (scene, assets) = rotated_scene(angle, scale);
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let full = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(
        !full
            .warnings
            .iter()
            .any(|warning| warning.code == "clip_approximated"),
        "rotated image/video nodes must not emit clip_approximated: {:?}",
        full.warnings
    );
    assert!(
        full.warnings.is_empty(),
        "rotated image/video nodes must not emit warnings: {:?}",
        full.warnings
    );

    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let check_nodes = |frame: &Frame, label: &str| {
        for (node, center_x, cover_geometry) in [
            ("cover", COVER_X, true),
            ("none", NONE_X, true),
            ("video", VIDEO_X, true),
            ("contain", CONTAIN_X, false),
        ] {
            let inside_left = point_pixel(target_point(
                center_x,
                angle,
                scale,
                Vec2::new(-4.0, 0.0),
            ));
            assert_pixel_near(
                frame,
                inside_left.0,
                inside_left.1,
                red,
                8,
                &format!("{label} {node} left inside"),
            );
            let inside_right = point_pixel(target_point(
                center_x,
                angle,
                scale,
                Vec2::new(4.0, 0.0),
            ));
            assert_pixel_near(
                frame,
                inside_right.0,
                inside_right.1,
                green,
                8,
                &format!("{label} {node} right inside"),
            );
            for side in [-1.0f32, 1.0] {
                let clipped = point_pixel(target_point(
                    center_x,
                    angle,
                    scale,
                    Vec2::new(side * 10.5, 0.0),
                ));
                assert_alpha_near(
                    frame,
                    clipped.0,
                    clipped.1,
                    0,
                    8,
                    &format!("{label} {node} outside rotated node box"),
                );
            }
            if cover_geometry {
                let opaque = point_pixel(target_point(
                    center_x,
                    angle,
                    scale,
                    Vec2::new(0.0, -5.0),
                ));
                assert_alpha_near(
                    frame,
                    opaque.0,
                    opaque.1,
                    255,
                    8,
                    &format!("{label} {node} inside fitted cover"),
                );
            } else {
                // Contain letterboxes the 8x4 source inside the 16x16 box.
                let letterbox = point_pixel(target_point(
                    center_x,
                    angle,
                    scale,
                    Vec2::new(0.0, 7.0),
                ));
                assert_alpha_near(
                    frame,
                    letterbox.0,
                    letterbox.1,
                    0,
                    8,
                    &format!("{label} {node} contain letterbox stays transparent"),
                );
            }
        }
    };
    check_nodes(&full.frame, "CPU");

    // Dirty/partial renders must match the full frame exactly on CPU.
    for dirty in [
        Rect::new(12.0, 12.0, 136.0, 136.0),
        Rect::new(24.0, 32.0, 112.0, 96.0),
    ] {
        let partial = cpu
            .render_dirty(
                &scene,
                &assets,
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
            "CPU dirty rotated clip render emitted warnings: {:?}",
            partial.warnings
        );
        assert_eq!(
            partial.frame.pixels(),
            full.frame.pixels(),
            "CPU dirty render {dirty:?} must match full frame"
        );
    }

    // Scene hashing and the frame cache are unaffected by the clip path.
    let hash = scene.content_hash_hex().unwrap();
    let cached = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(cached.frame.pixels(), full.frame.pixels());
    assert_eq!(scene.content_hash_hex().unwrap(), hash);

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_full = gpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_full.backend, Backend::Gpu, "{:?}", gpu_full.warnings);
    assert!(
        gpu_full.warnings.is_empty(),
        "GPU rotated image/video clip render emitted warnings: {:?}",
        gpu_full.warnings
    );
    assert_frames_close(
        &gpu_full.frame,
        &full.frame,
        8,
        "rotated image/video clip CPU/GPU parity",
    );
    check_nodes(&gpu_full.frame, "GPU");

    for dirty in [
        Rect::new(12.0, 12.0, 136.0, 136.0),
        Rect::new(24.0, 32.0, 112.0, 96.0),
    ] {
        let partial = gpu
            .render_dirty(
                &scene,
                &assets,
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
            "GPU dirty rotated clip render emitted warnings: {:?}",
            partial.warnings
        );
        assert_frames_close(
            &partial.frame,
            &gpu_full.frame,
            8,
            "GPU dirty rotated clip render must match full frame",
        );
    }
}

#[test]
fn non_rotated_image_fits_and_video_keep_box_clipping_on_cpu_and_gpu() {
    let (scene, assets) = rotated_scene(0.0, Vec2::new(1.0, 1.0));
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let full = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(full.warnings.is_empty(), "{:?}", full.warnings);

    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    for (center_x, name, cover_geometry) in [
        (CENTER_X + COVER_X, "cover", true),
        (CENTER_X + CONTAIN_X, "contain", false),
        (CENTER_X + NONE_X, "none", true),
        (CENTER_X + VIDEO_X, "video", true),
    ] {
        let cx = center_x.floor() as u32;
        let cy = CENTER_Y.floor() as u32;
        // The cover/none/video fitted layers are 32x16 around the 16x16 box;
        // local x = -10.5 lies inside the layer but outside the node box.
        let outside_x = (center_x - 10.5).floor() as u32;
        assert_alpha_near(
            &full.frame,
            outside_x,
            cy,
            0,
            8,
            &format!("CPU non-rotated {name} clip edge outside node box"),
        );
        if cover_geometry {
            assert_pixel_near(
                &full.frame,
                (center_x - 4.0).floor() as u32,
                cy,
                red,
                8,
                &format!("CPU non-rotated {name} left inside"),
            );
            assert_pixel_near(
                &full.frame,
                (center_x + 4.0).floor() as u32,
                cy,
                green,
                8,
                &format!("CPU non-rotated {name} right inside"),
            );
            assert_alpha_near(
                &full.frame,
                cx,
                (CENTER_Y - 5.0).floor() as u32,
                255,
                8,
                &format!("CPU non-rotated {name} inside fitted cover"),
            );
        } else {
            assert_pixel_near(
                &full.frame,
                (center_x - 4.0).floor() as u32,
                cy,
                red,
                8,
                "CPU non-rotated contain left inside",
            );
            assert_pixel_near(
                &full.frame,
                (center_x + 4.0).floor() as u32,
                cy,
                green,
                8,
                "CPU non-rotated contain right inside",
            );
            assert_alpha_near(
                &full.frame,
                cx,
                (CENTER_Y + 7.0).floor() as u32,
                0,
                8,
                "CPU non-rotated contain letterbox stays transparent",
            );
        }
    }

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_full = gpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_full.backend, Backend::Gpu, "{:?}", gpu_full.warnings);
    assert!(gpu_full.warnings.is_empty(), "{:?}", gpu_full.warnings);
    assert_frames_close(
        &gpu_full.frame,
        &full.frame,
        8,
        "non-rotated image/video clip CPU/GPU parity",
    );
}
