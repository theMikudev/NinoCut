//! Issue #21 gap 8: native rounded-corner image clipping on CPU and GPU.
//!
//! Covers uniform and per-corner radii, rotation-aware clipping through the
//! layer affine, ImageFit-style cover bounds, zero-radius default behavior,
//! and partial region parity.

use std::sync::Arc;

use ninocut_core::{Color, NodeId, Rect, Vec2};
use ninocut_render::display::Affine;
use ninocut_render::{
    Backend, CornerRadii, DisplayList, Frame, Layer, Renderer, RoundedRectClip,
};

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn solid_frame(width: u32, height: u32, color: [u8; 4]) -> Arc<Frame> {
    Arc::new(Frame::filled(width, height, Color::from_srgba8(color[0], color[1], color[2], color[3])).unwrap())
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

fn assert_red_near(frame: &Frame, x: u32, y: u32, label: &str) {
    let pixel = frame.pixel(x, y).unwrap();
    assert!(
        pixel[0] > 240 && pixel[1] < 16 && pixel[2] < 16 && pixel[3] > 240,
        "{label}: expected opaque red at ({x},{y}), got {pixel:?}"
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

fn rounded_square_display() -> DisplayList {
    DisplayList::new(40, 40).with_layer(Layer::rounded_image(
        id("rounded"),
        Rect::new(4.0, 4.0, 32.0, 32.0),
        solid_frame(2, 2, [255, 0, 0, 255]),
        RoundedRectClip {
            bounds: Rect::new(4.0, 4.0, 32.0, 32.0),
            corner_radii: CornerRadii::uniform(8.0),
        },
    ))
}

fn assert_rounded_square(frame: &Frame, label: &str) {
    assert_alpha_near(frame, 20, 20, 255, 8, label);
    assert_red_near(frame, 20, 20, label);
    assert_red_near(frame, 20, 5, label);
    assert_alpha_near(frame, 4, 4, 0, 8, label);
    assert_alpha_near(frame, 5, 5, 0, 8, label);
    assert_alpha_near(frame, 35, 35, 0, 8, label);
}

#[test]
fn rounded_image_clips_corners_on_cpu_and_gpu_and_zero_default_is_rectangular() {
    let display = rounded_square_display();
    let cpu_renderer = Renderer::new(Backend::Cpu).unwrap();
    let cpu = cpu_renderer.render(&display).unwrap();
    assert_rounded_square(&cpu, "CPU uniform radius");

    // Unclipped Layer::image keeps the original rectangular default.
    let rectangular = DisplayList::new(40, 40).with_layer(Layer::image(
        id("plain"),
        Rect::new(4.0, 4.0, 32.0, 32.0),
        solid_frame(2, 2, [255, 0, 0, 255]),
    ));
    let plain_cpu = cpu_renderer.render(&rectangular).unwrap();
    assert_alpha_near(&plain_cpu, 4, 4, 255, 8, "CPU zero-radius default");
    assert_red_near(&plain_cpu, 4, 4, "CPU zero-radius default");

    let Some(gpu_renderer) = gpu_renderer() else {
        return;
    };
    let outcome = gpu_renderer.render_outcome(&display).unwrap();
    assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_rounded_square(&outcome.frame, "GPU uniform radius");
    assert_gpu_close(&outcome.frame, &cpu, 8, "uniform rounded image");

    let plain = gpu_renderer.render_outcome(&rectangular).unwrap();
    assert_eq!(plain.backend, Backend::Gpu, "{:?}", plain.warnings);
    assert_alpha_near(&plain.frame, 4, 4, 255, 8, "GPU zero-radius default");
    assert_red_near(&plain.frame, 4, 4, "GPU zero-radius default");
    assert_gpu_close(&plain.frame, &plain_cpu, 8, "zero-radius default");
}

fn rotated_rounded_display() -> (DisplayList, Vec2, Vec2) {
    let bounds = Rect::new(-16.0, -16.0, 32.0, 32.0);
    let angle = 25.0f32.to_radians();
    let (sin, cos) = angle.sin_cos();
    let affine = Affine {
        m11: cos,
        m12: sin,
        m21: -sin,
        m22: cos,
        tx: 40.0,
        ty: 40.0,
    };
    let layer = Layer::rounded_image(
        id("rotated"),
        bounds,
        solid_frame(2, 2, [0, 255, 0, 255]),
        RoundedRectClip {
            bounds,
            corner_radii: CornerRadii::uniform(10.0),
        },
    )
    .with_affine(affine);
    let local_corner = affine.transform_point(Vec2::new(-15.0, -15.0));
    let local_edge = affine.transform_point(Vec2::new(0.0, -15.0));
    (DisplayList::new(80, 80).with_layer(layer), local_corner, local_edge)
}

#[test]
fn rotated_rounded_image_clips_in_local_space_on_cpu_gpu_and_regions() {
    let (display, corner, edge) = rotated_rounded_display();
    let cpu_renderer = Renderer::new(Backend::Cpu).unwrap();
    let cpu = cpu_renderer.render(&display).unwrap();
    assert_alpha_near(&cpu, 40, 40, 255, 8, "CPU rotated center");
    assert_alpha_near(
        &cpu,
        corner.x.floor() as u32,
        corner.y.floor() as u32,
        0,
        8,
        "CPU rotated corner",
    );
    assert_alpha_near(
        &cpu,
        edge.x.floor() as u32,
        edge.y.floor() as u32,
        255,
        24,
        "CPU rotated edge",
    );

    let region = Rect::new(16.0, 16.0, 48.0, 48.0);
    let cpu_region = cpu_renderer.render_region(&display, region).unwrap();
    assert_eq!(cpu_region.width(), 48);
    assert_eq!(cpu_region.height(), 48);
    for y in 0..48 {
        for x in 0..48 {
            assert_eq!(
                cpu_region.pixel(x, y),
                cpu.pixel(x + 16, y + 16),
                "CPU region pixel ({x},{y}) must match full render crop"
            );
        }
    }

    let Some(gpu_renderer) = gpu_renderer() else {
        return;
    };
    let outcome = gpu_renderer.render_outcome(&display).unwrap();
    assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_alpha_near(&outcome.frame, 40, 40, 255, 8, "GPU rotated center");
    assert_alpha_near(
        &outcome.frame,
        corner.x.floor() as u32,
        corner.y.floor() as u32,
        0,
        8,
        "GPU rotated corner",
    );
    assert_alpha_near(
        &outcome.frame,
        edge.x.floor() as u32,
        edge.y.floor() as u32,
        255,
        24,
        "GPU rotated edge",
    );
    assert_gpu_close(&outcome.frame, &cpu, 8, "rotated rounded image");

    let gpu_region_outcome = gpu_renderer.render_region_outcome(&display, region).unwrap();
    assert_eq!(gpu_region_outcome.backend, Backend::Gpu, "{:?}", gpu_region_outcome.warnings);
    assert!(gpu_region_outcome.warnings.is_empty(), "{:?}", gpu_region_outcome.warnings);
    for y in 0..48 {
        for x in 0..48 {
            let region_pixel = gpu_region_outcome.frame.pixel(x, y).unwrap();
            let full_pixel = outcome.frame.pixel(x + 16, y + 16).unwrap();
            for channel in 0..4 {
                let diff = region_pixel[channel].abs_diff(full_pixel[channel]);
                assert!(
                    diff <= 8,
                    "GPU region pixel ({x},{y}) channel {channel} differs by {diff} from full crop: {region_pixel:?} vs {full_pixel:?}"
                );
            }
        }
    }
}

#[test]
fn rounded_image_cover_crop_and_all_four_corner_radii_on_cpu_and_gpu() {
    // 4x2 source image split vertically: left red, right green.
    let mut wide = Frame::new(4, 2).unwrap();
    for y in 0..2 {
        for x in 0..4 {
            let pixel = if x < 2 { [255, 0, 0, 255] } else { [0, 255, 0, 255] };
            wide.set_pixel(x, y, pixel);
        }
    }
    // Cover-fit bounds (32x16) centered over the node box (16x16 at 8,8).
    let cover_display = DisplayList::new(32, 32).with_layer(Layer::rounded_image(
        id("cover"),
        Rect::new(0.0, 8.0, 32.0, 16.0),
        Arc::new(wide),
        RoundedRectClip {
            bounds: Rect::new(8.0, 8.0, 16.0, 16.0),
            corner_radii: CornerRadii::uniform(4.0),
        },
    ));
    let cpu_renderer = Renderer::new(Backend::Cpu).unwrap();
    let cover_cpu = cpu_renderer.render(&cover_display).unwrap();
    assert_color_near(&cover_cpu, 10, 16, [255, 0, 0, 255], "CPU cover left");
    assert_color_near(&cover_cpu, 22, 16, [0, 255, 0, 255], "CPU cover right");
    assert_alpha_near(&cover_cpu, 8, 8, 0, 8, "CPU cover rounded corner");
    assert_alpha_near(&cover_cpu, 16, 8, 255, 24, "CPU cover top edge");

    // All four radii are independent: TL=4, TR=12, BR=4, BL=12.
    let radii = CornerRadii {
        top_left: 4.0,
        top_right: 12.0,
        bottom_right: 4.0,
        bottom_left: 12.0,
    };
    let bounds = Rect::new(4.0, 4.0, 40.0, 24.0);
    let asymmetric_display = DisplayList::new(48, 32).with_layer(Layer::rounded_image(
        id("asymmetric"),
        bounds,
        solid_frame(2, 2, [0, 0, 255, 255]),
        RoundedRectClip {
            bounds,
            corner_radii: radii,
        },
    ));
    let asymmetric_cpu = cpu_renderer.render(&asymmetric_display).unwrap();
    let blue = [0, 0, 255, 255];
    assert_color_near(&asymmetric_cpu, 6, 6, blue, "CPU TL small radius inside");
    assert_alpha_near(&asymmetric_cpu, 4, 4, 0, 8, "CPU TL outside");
    assert_color_near(&asymmetric_cpu, 34, 5, blue, "CPU TR large radius inside");
    assert_alpha_near(&asymmetric_cpu, 43, 4, 0, 8, "CPU TR outside");
    assert_color_near(&asymmetric_cpu, 5, 17, blue, "CPU BL large radius inside");
    assert_alpha_near(&asymmetric_cpu, 4, 27, 0, 8, "CPU BL outside");
    assert_color_near(&asymmetric_cpu, 41, 25, blue, "CPU BR small radius inside");
    assert_alpha_near(&asymmetric_cpu, 43, 27, 0, 8, "CPU BR outside");

    let Some(gpu_renderer) = gpu_renderer() else {
        return;
    };
    let cover_gpu = gpu_renderer.render_outcome(&cover_display).unwrap();
    assert_eq!(cover_gpu.backend, Backend::Gpu, "{:?}", cover_gpu.warnings);
    assert!(cover_gpu.warnings.is_empty(), "{:?}", cover_gpu.warnings);
    assert_color_near(&cover_gpu.frame, 10, 16, [255, 0, 0, 255], "GPU cover left");
    assert_color_near(&cover_gpu.frame, 22, 16, [0, 255, 0, 255], "GPU cover right");
    assert_alpha_near(&cover_gpu.frame, 8, 8, 0, 8, "GPU cover rounded corner");
    assert_alpha_near(&cover_gpu.frame, 16, 8, 255, 24, "GPU cover top edge");
    assert_gpu_close(&cover_gpu.frame, &cover_cpu, 8, "cover crop rounded image");

    let asymmetric_gpu = gpu_renderer.render_outcome(&asymmetric_display).unwrap();
    assert_eq!(asymmetric_gpu.backend, Backend::Gpu, "{:?}", asymmetric_gpu.warnings);
    assert!(asymmetric_gpu.warnings.is_empty(), "{:?}", asymmetric_gpu.warnings);
    assert_gpu_close(&asymmetric_gpu.frame, &asymmetric_cpu, 8, "all-four-radii rounded image");
}
