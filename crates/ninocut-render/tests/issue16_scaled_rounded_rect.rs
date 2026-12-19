//! Regression coverage for issue #16: rounded rectangles inside scaled
//! groups must render exactly once with no shifted ghost copy on CPU or GPU.

use std::f32::consts::PI;

use ninocut_core::{Color, NodeId, Rect, Transform, Vec2, Vec3};
use ninocut_render::display::Affine;
use ninocut_render::{
    Backend, CpuRenderer, DisplayList, Frame, Layer, LayerEffect, Renderer,
};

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

fn scaled_display(scale: f32, with_color_adjust: bool) -> DisplayList {
    let group_bounds = Rect::new(0.0, 0.0, 0.0, 0.0);
    let group_affine = Affine::from_transform(
        group_bounds,
        Transform {
            position: Vec3::new(160.0, 120.0, 0.0),
            rotation: Vec3::ZERO,
            scale: Vec3::new(scale, scale, 1.0),
            anchor: Vec2::new(0.5, 0.5),
        },
    );
    let bounds = Rect::new(
        -BAR_WIDTH * 0.5,
        -BAR_HEIGHT * 0.5,
        BAR_WIDTH,
        BAR_HEIGHT,
    );
    let mut list = DisplayList::new(WIDTH, HEIGHT).with_background(black());
    for (name, dx) in [("bar-l", -BAR_OFFSET), ("bar-r", BAR_OFFSET)] {
        let mut child_affine = Affine::from_transform(
            bounds,
            Transform {
                position: Vec3::new(dx, 0.0, 0.0),
                rotation: Vec3::ZERO,
                scale: Vec3::new(1.0, 1.0, 1.0),
                anchor: Vec2::new(0.5, 0.5),
            },
        );
        // Pivot mode maps the pivot-local origin to transform.position.
        child_affine.tx -= bounds.x;
        child_affine.ty -= bounds.y;
        let world = group_affine.compose(child_affine);
        let mut layer = Layer::rounded(id(name), bounds, white(), CORNER_RADIUS).with_affine(world);
        if with_color_adjust {
            // Zero-reach native effects use a bounded scratch region with a
            // one-column tail; the tail must not sample the scaled AA fringe.
            layer = layer.with_effect(LayerEffect::ColorAdjust {
                brightness: 1.0,
                contrast: 1.0,
                saturation: 1.0,
            });
        }
        list = list.with_layer(layer);
    }
    list
}

fn expected_bar_rects(scale: f32) -> [Rect; 2] {
    let half_width = BAR_WIDTH * 0.5 * scale;
    let half_height = BAR_HEIGHT * 0.5 * scale;
    [-(BAR_OFFSET * scale), BAR_OFFSET * scale].map(|dx| {
        Rect::new(
            160.0 + dx - half_width,
            120.0 - half_height,
            half_width * 2.0,
            half_height * 2.0,
        )
    })
}

fn assert_no_ghost(frame: &Frame, scale: f32, label: &str) {
    assert_eq!(frame.width(), WIDTH, "{label}");
    assert_eq!(frame.height(), HEIGHT, "{label}");
    let background = [0u8, 0, 0, 255];
    let bars = expected_bar_rects(scale);
    // Analytic coverage is evaluated in local space, so the antialiased fringe
    // extends at most 0.5 local units = 0.5 * scale target pixels beyond the
    // geometric edge.
    let margin = 0.5 * scale + 1.5;
    let mut non_black = 0u64;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let px = frame.pixel(x, y).unwrap();
            let cx = x as f32 + 0.5;
            let cy = y as f32 + 0.5;
            let inside_expected = bars.iter().any(|bar| {
                cx >= bar.x - margin
                    && cx <= bar.right() + margin
                    && cy >= bar.y - margin
                    && cy <= bar.bottom() + margin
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
    // Each rounded rect has area (w*h - (4 - pi) * r^2) * scale^2. The
    // antialiased fringe adds a small amount; a duplicated ghost bar would add
    // roughly another whole bar and exceed the upper bound.
    let expected_area = 2.0
        * (BAR_WIDTH * BAR_HEIGHT - (4.0 - PI) * CORNER_RADIUS * CORNER_RADIUS)
        * scale
        * scale;
    let count = non_black as f64;
    assert!(
        count >= expected_area as f64 * 0.9 && count <= expected_area as f64 * 1.25,
        "{label}: non-background pixel count {count} is outside expected rounded-rect area {expected_area} (scale {scale})"
    );
    for (index, bar) in bars.iter().enumerate() {
        let center_x = bar.x + bar.width * 0.5;
        let center_y = bar.y + bar.height * 0.5;
        let center = frame
            .pixel(center_x.floor() as u32, center_y.floor() as u32)
            .unwrap();
        assert_eq!(
            center,
            [255, 255, 255, 255],
            "{label}: bar {index} center is not opaque white (scale {scale})"
        );
        // The square corner outside the rounded arc must stay background.
        let corner = frame
            .pixel(bar.x.floor() as u32, bar.y.floor() as u32)
            .unwrap();
        assert_eq!(
            corner, background,
            "{label}: rounded corner pixel is painted (scale {scale})"
        );
    }
    // The horizontal center row must contain exactly two bright runs (one per
    // bar), with no third/ghost run to the right or left.
    let row_y = 120u32;
    let mut runs = 0usize;
    let mut in_run = false;
    for x in 0..WIDTH {
        let painted = frame.pixel(x, row_y).unwrap() != background;
        if painted && !in_run {
            runs += 1;
        }
        in_run = painted;
    }
    assert_eq!(runs, 2, "{label}: expected exactly two painted runs on center row (scale {scale})");
}

fn assert_gpu_within_tolerance(gpu: &Frame, cpu: &Frame, tolerance: u8, label: &str) {
    let mut worst = 0u8;
    let mut first = None;
    let mut over = 0usize;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let actual = gpu.pixel(x, y).unwrap();
            let expected = cpu.pixel(x, y).unwrap();
            let mut pixel_over = false;
            for channel in 0..4 {
                let diff = actual[channel].abs_diff(expected[channel]);
                worst = worst.max(diff);
                if diff > tolerance {
                    pixel_over = true;
                    if first.is_none() {
                        first = Some((x, y, actual, expected, diff));
                    }
                }
            }
            if pixel_over {
                over += 1;
            }
        }
    }
    assert!(
        first.is_none(),
        "{label}: GPU/CPU difference {worst} exceeds tolerance {tolerance}: first {first:?}; {over} pixels over tolerance"
    );
}

#[test]
fn scaled_rounded_rects_do_not_ghost_on_cpu_and_gpu() {
    let gpu = match Renderer::new(Backend::Gpu) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU parity check: {error}");
            None
        }
    };
    for scale in [2.28f32, 2.94] {
        for with_color_adjust in [false, true] {
            let effect = if with_color_adjust { " with color_adjust" } else { "" };
            let label = format!("scale {scale}{effect}");
            let display = scaled_display(scale, with_color_adjust);
            let cpu = CpuRenderer::render(&display).unwrap();
            assert_no_ghost(&cpu, scale, &format!("CPU {label}"));
            if let Some(gpu) = &gpu {
                let outcome = gpu.render_outcome(&display).unwrap();
                assert_eq!(outcome.backend, Backend::Gpu, "{:?}", outcome.warnings);
                assert!(
                    outcome.warnings.is_empty(),
                    "GPU rounded rect rendered with warnings: {:?}",
                    outcome.warnings
                );
                assert_no_ghost(&outcome.frame, scale, &format!("GPU {label}"));
                assert_gpu_within_tolerance(&outcome.frame, &cpu, 8, &label);
            }
        }
    }
}
