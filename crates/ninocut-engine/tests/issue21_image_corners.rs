//! Issue #21 gap 8 integration coverage: scene image `corner_radii` clips
//! natively on CPU/GPU/dirty renders, is rotation-aware inside rotated groups
//! without `clip_approximated`, and keeps zero-radius behavior unchanged.

use ninocut_core::{AssetId, Color, FrameRate, NodeId, Rect, Vec2, Vec3};
use ninocut_engine::{AssetMap, HtmlStates, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{AnchorMode, CornerRadii, ImageFit, Node, NodeKind, Scene};

const WIDTH: u32 = 120;
const HEIGHT: u32 = 120;

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn transparent_scene() -> Scene {
    Scene::new(WIDTH as f32, HEIGHT as f32, Color::TRANSPARENT).unwrap()
}

fn split_frame() -> Frame {
    let mut frame = Frame::new(4, 2).unwrap();
    for y in 0..2 {
        for x in 0..4 {
            let pixel = if x < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            frame.set_pixel(x, y, pixel);
        }
    }
    frame
}

fn image_node(
    name: &str,
    asset: &AssetId,
    size: Vec2,
    fit: ImageFit,
    corner_radii: CornerRadii,
) -> Node {
    let mut node = Node::new(
        id(name),
        NodeKind::Image {
            asset: asset.clone(),
            size,
            fit,
            corner_radii,
        },
    );
    node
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

fn assert_pixel_near(frame: &Frame, x: u32, y: u32, expected: [u8; 4], tolerance: u8, label: &str) {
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

fn rotated_group_scene(corner_radii: CornerRadii) -> (Scene, AssetId) {
    let mut scene = transparent_scene();
    let group_id = id("cards");
    let mut group = Node::group(group_id.clone());
    group.anchor_mode = AnchorMode::Pivot;
    group.transform.anchor = Vec2::new(0.5, 0.5);
    group.transform.position = Vec3::new(60.0, 60.0, 0.0);
    group.transform.rotation = Vec3::new(0.0, 0.0, 22.0);
    scene.add_node(group).unwrap();

    let asset = AssetId::new("photo.png").unwrap();
    let mut image = image_node("card_img", &asset, Vec2::new(32.0, 32.0), ImageFit::Cover, corner_radii);
    image.parent = Some(group_id);
    image.anchor_mode = AnchorMode::Pivot;
    image.transform.anchor = Vec2::new(0.5, 0.5);
    image.transform.position = Vec3::ZERO;
    scene.add_node(image).unwrap();
    (scene, asset)
}

fn rotated_point(local: Vec2) -> Vec2 {
    let angle = 22.0f32.to_radians();
    let (sin, cos) = angle.sin_cos();
    Vec2::new(
        cos * local.x - sin * local.y + 60.0,
        sin * local.x + cos * local.y + 60.0,
    )
}

#[test]
fn rotated_group_rounded_image_clips_natively_without_clip_approximated() {
    let (scene, asset) = rotated_group_scene(CornerRadii::uniform(10.0));
    let mut assets = AssetMap::new();
    assets.insert_image(asset.clone(), split_frame());
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let full = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(
        full.warnings.is_empty(),
        "rounded image in rotated group must not emit warnings: {:?}",
        full.warnings
    );
    let corner = rotated_point(Vec2::new(-15.0, -15.0));
    assert_alpha_near(&full.frame, 60, 60, 255, 8, "CPU rotated center");
    assert_alpha_near(
        &full.frame,
        corner.x.floor() as u32,
        corner.y.floor() as u32,
        0,
        8,
        "CPU rotated rounded corner",
    );

    for dirty in [
        Rect::new(24.0, 24.0, 72.0, 72.0),
        Rect::new(36.0, 18.0, 48.0, 28.0),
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
            "CPU dirty rounded image render emitted warnings: {:?}",
            partial.warnings
        );
        assert_eq!(
            partial.frame.pixels(),
            full.frame.pixels(),
            "CPU dirty render {dirty:?} must match full rounded image frame"
        );
    }

    // Zero-radius rotated cover images use the same exact node-local rect
    // clip and no longer emit clip_approximated; content inside the fitted
    // cover image but outside the rotated node box stays transparent.
    let (unrounded_scene, _) = rotated_group_scene(CornerRadii::uniform(0.0));
    let unrounded = cpu
        .render(&unrounded_scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(
        !unrounded
            .warnings
            .iter()
            .any(|warning| warning.code == "clip_approximated"),
        "zero-radius rotated cover image must not emit clip_approximated: {:?}",
        unrounded.warnings
    );
    assert!(
        unrounded.warnings.is_empty(),
        "zero-radius rotated cover image must not emit warnings: {:?}",
        unrounded.warnings
    );
    let outside_clip = rotated_point(Vec2::new(-20.0, 0.0));
    assert_alpha_near(&unrounded.frame, 60, 60, 255, 8, "CPU rotated center");
    assert_alpha_near(
        &unrounded.frame,
        outside_clip.x.floor() as u32,
        outside_clip.y.floor() as u32,
        0,
        8,
        "CPU rotated cover clip edge outside node box",
    );

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_full = gpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_full.backend, Backend::Gpu);
    assert!(
        gpu_full.warnings.is_empty(),
        "GPU rounded image in rotated group must not emit warnings: {:?}",
        gpu_full.warnings
    );
    assert_alpha_near(&gpu_full.frame, 60, 60, 255, 8, "GPU rotated center");
    assert_alpha_near(
        &gpu_full.frame,
        corner.x.floor() as u32,
        corner.y.floor() as u32,
        0,
        8,
        "GPU rotated rounded corner",
    );
    assert_frames_close(&gpu_full.frame, &full.frame, 8, "rotated rounded image CPU/GPU");

    for dirty in [
        Rect::new(24.0, 24.0, 72.0, 72.0),
        Rect::new(36.0, 18.0, 48.0, 28.0),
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
            "GPU dirty rounded image render emitted warnings: {:?}",
            partial.warnings
        );
        assert_frames_close(
            &partial.frame,
            &gpu_full.frame,
            8,
            "GPU dirty rounded image render must match full frame",
        );
    }
}

#[test]
fn image_fit_fill_cover_contain_with_corner_radii_and_cache_invalidation() {
    let mut scene = transparent_scene();
    let asset = AssetId::new("wide.png").unwrap();
    let radii = CornerRadii::uniform(5.0);

    let mut fill = image_node("fill", &asset, Vec2::new(20.0, 20.0), ImageFit::Fill, radii);
    fill.transform.position = Vec3::new(0.0, 0.0, 0.0);
    scene.add_node(fill).unwrap();

    let mut cover = image_node("cover", &asset, Vec2::new(16.0, 16.0), ImageFit::Cover, CornerRadii::uniform(4.0));
    cover.transform.position = Vec3::new(30.0, 0.0, 0.0);
    scene.add_node(cover).unwrap();

    let mut contain = image_node(
        "contain",
        &asset,
        Vec2::new(16.0, 16.0),
        ImageFit::Contain,
        CornerRadii::uniform(8.0),
    );
    contain.transform.position = Vec3::new(60.0, 0.0, 0.0);
    scene.add_node(contain).unwrap();

    let mut assets = AssetMap::new();
    assets.insert_image(asset, split_frame());
    let cpu = SceneRenderer::new(Backend::Cpu).unwrap();
    let full = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert!(full.warnings.is_empty(), "{:?}", full.warnings);

    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    // Fill: source split maps left/right halves across the 20x20 box.
    assert_pixel_near(&full.frame, 4, 10, red, 8, "fill left");
    assert_pixel_near(&full.frame, 15, 10, green, 8, "fill right");
    assert_alpha_near(&full.frame, 0, 0, 0, 8, "fill rounded corner");
    // Cover: 4x2 source scaled to 32x16 over a 16x16 box, then clipped and rounded.
    assert_pixel_near(&full.frame, 32, 8, red, 8, "cover left");
    assert_pixel_near(&full.frame, 43, 8, green, 8, "cover right");
    assert_alpha_near(&full.frame, 30, 0, 0, 8, "cover rounded corner");
    // Contain: 16x8 image centered vertically; radius-8 box clips the image corner.
    let contain_corner = full.frame.pixel(60, 4).unwrap();
    assert!(
        contain_corner[3] > 10 && contain_corner[3] < 120,
        "contain rounded corner must clip the image edge partially: {contain_corner:?}"
    );
    assert_pixel_near(&full.frame, 64, 8, red, 8, "contain left");
    assert_pixel_near(&full.frame, 72, 8, green, 8, "contain right");

    // Scene content hash includes corner_radii, so changing radii invalidates
    // the engine frame cache and changes the rendered corner pixels.
    let rounded_scene = scene.clone();
    let hash_before = scene.content_hash_hex().unwrap();
    let cached = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(cached.frame.pixels(), full.frame.pixels());
    let fill_id = id("fill");
    scene
        .update_node(&fill_id, |node| {
            if let NodeKind::Image { corner_radii, .. } = &mut node.kind {
                *corner_radii = CornerRadii::uniform(0.0);
            }
            Ok(())
        })
        .unwrap();
    let hash_after = scene.content_hash_hex().unwrap();
    assert_ne!(hash_before, hash_after, "corner_radii must affect scene hash");
    let updated = cpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_alpha_near(&updated.frame, 0, 0, 255, 8, "zero-radius corner after cache change");

    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let gpu_rounded = gpu
        .render(&rounded_scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_rounded.backend, Backend::Gpu, "{:?}", gpu_rounded.warnings);
    assert!(gpu_rounded.warnings.is_empty(), "{:?}", gpu_rounded.warnings);
    assert_frames_close(&gpu_rounded.frame, &full.frame, 8, "image fit rounded CPU/GPU");
    let gpu_updated = gpu
        .render(&scene, &assets, 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(gpu_updated.backend, Backend::Gpu, "{:?}", gpu_updated.warnings);
    assert!(gpu_updated.warnings.is_empty(), "{:?}", gpu_updated.warnings);
    assert_frames_close(&gpu_updated.frame, &updated.frame, 8, "zero-radius cache update CPU/GPU");
}
