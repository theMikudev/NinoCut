//! Issue #21: exact node-local rectangular/rounded clipping for rotated and
//! scaled image layers (used by image fits and video frames) on CPU and GPU.

use std::sync::Arc;

use ninocut_core::{NodeId, Rect, Vec2};
use ninocut_render::display::Affine;
use ninocut_render::{
    Backend, CornerRadii, DisplayList, Frame, Layer, Renderer, RoundedRectClip,
};

const CANVAS: u32 = 80;
const CENTER: f32 = 40.0;

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn split_frame(width: u32, height: u32) -> Arc<Frame> {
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
    Arc::new(frame)
}

fn gpu_renderer() -> Option<Renderer> {
    match Renderer::new(Backend::Gpu) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU parity check: {error}");
            None
        }
    }
}

fn assert_gpu_close(gpu: &Frame, cpu: &Frame, tolerance: u8, label: &str) {
    assert_eq!(gpu.width(), cpu.width(), "{label}: width");
    assert_eq!(gpu.height(), cpu.height(), "{label}: height");
    for y in 0..cpu.height() {
        for x in 0..cpu.width() {
            let actual = gpu.pixel(x, y).unwrap();
            let expected = cpu.pixel(x, y).unwrap();
            for channel in 0..4 {
                let diff = actual[channel].abs_diff(expected[channel]);
                assert!(
                    diff <= tolerance,
                    "{label}: pixel ({x},{y}) channel {channel} differs by {diff}: GPU {actual:?} vs CPU {expected:?}"
                );
            }
        }
    }
}

fn assert_alpha_near(frame: &Frame, x: u32, y: u32, expected: u8, tolerance: u8, label: &str) {
    let pixel = frame.pixel(x, y).unwrap();
    assert!(
        pixel[3].abs_diff(expected) <= tolerance,
        "{label}: pixel ({x},{y}) expected alpha {expected}, got {pixel:?}"
    );
}

fn assert_color_near(frame: &Frame, x: u32, y: u32, expected: [u8; 4], label: &str) {
    let pixel = frame.pixel(x, y).unwrap();
    for channel in 0..4 {
        assert!(
            pixel[channel].abs_diff(expected[channel]) <= 8,
            "{label}: pixel ({x},{y}) expected {expected:?}, got {pixel:?}"
        );
    }
}

fn rotated_affine() -> Affine {
    let angle = 25.0f32.to_radians();
    let (sin, cos) = angle.sin_cos();
    let scale_x = 1.2f32;
    let scale_y = 0.85f32;
    Affine {
        m11: cos * scale_x,
        m12: sin * scale_x,
        m21: -sin * scale_y,
        m22: cos * scale_y,
        tx: CENTER,
        ty: CENTER,
    }
}

fn axis_aligned_affine() -> Affine {
    Affine {
        tx: CENTER,
        ty: CENTER,
        ..Affine::IDENTITY
    }
}

fn clipped_display(name: &str, bounds: Rect, frame: Arc<Frame>, affine: Affine) -> DisplayList {
    let node_box = Rect::new(-8.0, -8.0, 16.0, 16.0);
    let layer = Layer::rounded_image(
        id(name),
        bounds,
        frame,
        RoundedRectClip {
            bounds: node_box,
            corner_radii: CornerRadii::uniform(0.0),
        },
    )
    .with_affine(affine);
    DisplayList::new(CANVAS, CANVAS).with_layer(layer)
}

fn pixel_at_local(affine: Affine, local: Vec2) -> (u32, u32) {
    let point = affine.transform_point(local);
    (point.x.floor() as u32, point.y.floor() as u32)
}

fn assert_display_pixels(frame: &Frame, affine: Affine, cover_like: bool, label: &str) {
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let left = pixel_at_local(affine, Vec2::new(-4.0, 0.0));
    assert_color_near(frame, left.0, left.1, red, &format!("{label} left inside"));
    let right = pixel_at_local(affine, Vec2::new(4.0, 0.0));
    assert_color_near(frame, right.0, right.1, green, &format!("{label} right inside"));
    for side in [-1.0f32, 1.0] {
        let clipped = pixel_at_local(affine, Vec2::new(side * 10.5, 0.0));
        assert_alpha_near(
            frame,
            clipped.0,
            clipped.1,
            0,
            8,
            &format!("{label} outside node box clip"),
        );
    }
    if cover_like {
        let opaque = pixel_at_local(affine, Vec2::new(0.0, -5.0));
        assert_alpha_near(
            frame,
            opaque.0,
            opaque.1,
            255,
            8,
            &format!("{label} inside fitted layer"),
        );
    } else {
        let letterbox = pixel_at_local(affine, Vec2::new(0.0, 7.5));
        assert_alpha_near(
            frame,
            letterbox.0,
            letterbox.1,
            0,
            8,
            &format!("{label} contain letterbox transparent"),
        );
    }
}

struct Case {
    name: &'static str,
    bounds: Rect,
    frame: Arc<Frame>,
    cover_like: bool,
}

fn fit_cases() -> Vec<Case> {
    vec![
        Case {
            name: "cover",
            bounds: Rect::new(-16.0, -8.0, 32.0, 16.0),
            frame: split_frame(8, 4),
            cover_like: true,
        },
        Case {
            name: "contain",
            bounds: Rect::new(-8.0, -4.0, 16.0, 8.0),
            frame: split_frame(8, 4),
            cover_like: false,
        },
        Case {
            name: "none",
            bounds: Rect::new(-16.0, -8.0, 32.0, 16.0),
            frame: split_frame(32, 16),
            cover_like: true,
        },
    ]
}

#[test]
fn rotated_rect_clipped_image_matches_cpu_gpu_and_regions_for_fits() {
    let cpu_renderer = Renderer::new(Backend::Cpu).unwrap();
    let gpu_renderer = gpu_renderer();
    let affine = rotated_affine();
    let region = Rect::new(16.0, 16.0, 48.0, 48.0);

    for case in fit_cases() {
        let display = clipped_display(case.name, case.bounds, case.frame, affine);
        let cpu = cpu_renderer.render(&display).unwrap();
        assert_display_pixels(
            &cpu,
            affine,
            case.cover_like,
            &format!("CPU rotated {}", case.name),
        );

        let cpu_region = cpu_renderer.render_region(&display, region).unwrap();
        assert_eq!(cpu_region.width(), 48);
        assert_eq!(cpu_region.height(), 48);
        for y in 0..48 {
            for x in 0..48 {
                assert_eq!(
                    cpu_region.pixel(x, y),
                    cpu.pixel(x + 16, y + 16),
                    "CPU region pixel ({x},{y}) must match full render crop for {}",
                    case.name
                );
            }
        }

        let Some(gpu_renderer) = gpu_renderer.as_ref() else {
            continue;
        };
        let outcome = gpu_renderer.render_outcome(&display).unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_display_pixels(
            &outcome.frame,
            affine,
            case.cover_like,
            &format!("GPU rotated {}", case.name),
        );
        assert_gpu_close(
            &outcome.frame,
            &cpu,
            8,
            &format!("rotated rect clip CPU/GPU parity for {}", case.name),
        );

        let gpu_region = gpu_renderer.render_region_outcome(&display, region).unwrap();
        assert_eq!(gpu_region.backend, Backend::Gpu, "{:?}", gpu_region.warnings);
        assert!(gpu_region.warnings.is_empty(), "{:?}", gpu_region.warnings);
        for y in 0..48 {
            for x in 0..48 {
                let region_pixel = gpu_region.frame.pixel(x, y).unwrap();
                let full_pixel = outcome.frame.pixel(x + 16, y + 16).unwrap();
                for channel in 0..4 {
                    let diff = region_pixel[channel].abs_diff(full_pixel[channel]);
                    assert!(
                        diff <= 8,
                        "GPU region pixel ({x},{y}) channel {channel} differs by {diff} for {}: {region_pixel:?} vs {full_pixel:?}",
                        case.name
                    );
                }
            }
        }
    }
}

#[test]
fn non_rotated_rect_clipped_image_keeps_edges_on_cpu_and_gpu() {
    let cpu_renderer = Renderer::new(Backend::Cpu).unwrap();
    let gpu_renderer = gpu_renderer();
    let affine = axis_aligned_affine();

    for case in fit_cases() {
        let display = clipped_display(case.name, case.bounds, case.frame, affine);
        let cpu = cpu_renderer.render(&display).unwrap();
        // Non-rotated local clip equals the old axis-aligned box clip for
        // integer-aligned edges.
        assert_color_near(
            &cpu,
            36,
            40,
            [255, 0, 0, 255],
            &format!("CPU non-rotated {} left inside", case.name),
        );
        assert_color_near(
            &cpu,
            44,
            40,
            [0, 255, 0, 255],
            &format!("CPU non-rotated {} right inside", case.name),
        );
        assert_alpha_near(
            &cpu,
            29,
            40,
            0,
            8,
            &format!("CPU non-rotated {} clip edge", case.name),
        );
        if case.cover_like {
            assert_alpha_near(
                &cpu,
                40,
                35,
                255,
                8,
                &format!("CPU non-rotated {} fitted cover", case.name),
            );
        } else {
            assert_alpha_near(&cpu, 40, 47, 0, 8, "CPU non-rotated contain letterbox");
        }

        let Some(gpu_renderer) = gpu_renderer.as_ref() else {
            continue;
        };
        let outcome = gpu_renderer.render_outcome(&display).unwrap();
        assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_gpu_close(
            &outcome.frame,
            &cpu,
            8,
            &format!("non-rotated rect clip CPU/GPU parity for {}", case.name),
        );
    }
}
