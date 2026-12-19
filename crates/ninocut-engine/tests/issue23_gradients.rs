//! Issue #23 regression coverage: native fill gradients honor stop alpha and
//! stay continuous across the center on CPU and GPU.

use ninocut_core::{Color, FrameRate, NodeId, Vec2, Vec3};
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{
    Gradient, GradientStop, Node, NodeKind, RadialShape, Scene,
};

fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn blue() -> Color {
    Color::from_srgba8(0x2e, 0x6b, 0xff, 255)
}

fn blue_transparent() -> Color {
    Color::from_srgba8(0x2e, 0x6b, 0xff, 0)
}

fn black() -> Color {
    Color::from_srgba8(0, 0, 0, 255)
}

fn stops(inner: Color, outer: Color) -> Vec<GradientStop> {
    vec![
        GradientStop {
            color: inner,
            position: Some(0.0),
        },
        GradientStop {
            color: outer,
            position: Some(1.0),
        },
    ]
}

fn render_cpu(scene: &Scene) -> Frame {
    SceneRenderer::new(Backend::Cpu)
        .expect("CPU renderer")
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
        .frame
}

fn render_gpu(scene: &Scene) -> Option<Frame> {
    match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => Some(
            renderer
                .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .expect("GPU render")
                .frame,
        ),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU assertions: {error}");
            None
        }
    }
}

fn assert_gpu_close(cpu: &Frame, gpu: Option<&Frame>, label: &str) {
    let Some(gpu) = gpu else {
        return;
    };
    assert_eq!(gpu.width(), cpu.width(), "{label}");
    assert_eq!(gpu.height(), cpu.height(), "{label}");
    for y in 0..cpu.height() {
        for x in 0..cpu.width() {
            let expected = cpu.pixel(x, y).unwrap();
            let actual = gpu.pixel(x, y).unwrap();
            for channel in 0..4 {
                // Straight RGB in fully transparent pixels is not observable;
                // the GPU full-canvas shader may retain a faint AA fringe
                // color where the CPU 8-bit alpha rounds to zero.
                if channel < 3 && actual[3] == 0 && expected[3] == 0 {
                    continue;
                }
                assert!(
                    actual[channel].abs_diff(expected[channel]) <= 6,
                    "{label} GPU/CPU mismatch at ({x},{y}) channel {channel}: {actual:?} vs {expected:?}"
                );
            }
        }
    }
}

fn linear_rect_node(gradient: Gradient) -> Node {
    let mut node = Node::rect(id("shape"), Vec2::new(64.0, 64.0));
    node.transform.position = Vec3::new(16.0, 16.0, 0.0);
    node.material.fill_gradient = Some(gradient);
    node
}

fn ellipse_node(size: Vec2, position: Vec2, gradient: Gradient) -> Node {
    let mut node = Node::new(
        id("shape"),
        NodeKind::ellipse(Vec2::new(size.x * 0.5, size.y * 0.5)),
    );
    node.transform.position = Vec3::new(position.x, position.y, 0.0);
    node.material.fill_gradient = Some(gradient);
    node
}

fn scene_with(node: Node, width: f32, height: f32, background: Color) -> Scene {
    let mut scene = Scene::new(width, height, background).unwrap();
    scene.add_node(node).unwrap();
    scene
}

fn expected_fade_alpha(parameter: f32) -> i32 {
    (((1.0 - parameter.clamp(0.0, 1.0)) * 255.0).round()) as i32
}

#[test]
fn native_fill_gradient_stop_alpha_fades_cpu_and_gpu() {
    let blue_rgb = [46u8, 107, 255];

    // Linear 90deg fade from opaque blue to transparent blue.
    let linear_scene = scene_with(
        linear_rect_node(Gradient::linear(
            90.0,
            stops(blue(), blue_transparent()),
        )),
        96.0,
        96.0,
        Color::TRANSPARENT,
    );
    let linear = render_cpu(&linear_scene);
    assert!(linear.pixel(15, 48).unwrap()[3] == 0);
    assert_eq!(linear.pixel(80, 48).unwrap()[3], 0);
    let center = linear.pixel(48, 48).unwrap();
    assert!((120..=135).contains(&center[3]), "linear center alpha {center:?}");
    for (channel, expected) in blue_rgb.iter().enumerate() {
        assert!(
            center[channel].abs_diff(*expected) <= 2,
            "linear fade straight RGB changed: {center:?}"
        );
    }
    for target_x in [18u32, 32, 48, 64, 77] {
        let local_x = target_x as f32 + 0.5 - 16.0;
        let parameter = local_x / 64.0;
        let expected = expected_fade_alpha(parameter);
        let pixel = linear.pixel(target_x, 48).unwrap();
        assert!(
            (i32::from(pixel[3]) - expected).abs() <= 3,
            "linear alpha at x={target_x}: got {} expected {expected}",
            pixel[3]
        );
        for (channel, expected) in blue_rgb.iter().enumerate() {
            assert!(
                pixel[channel].abs_diff(*expected) <= 2,
                "linear fade straight RGB changed at x={target_x}: {pixel:?}"
            );
        }
    }
    assert!(linear.pixel(79, 48).unwrap()[3] <= 10);
    let gpu_linear = render_gpu(&linear_scene);
    assert_gpu_close(&linear, gpu_linear.as_ref(), "linear alpha fade");

    // Radial ellipse fade: center opaque, outer ellipse edge follows the
    // farthest-corner gradient parameter, outside transparent.
    let radial_scene = scene_with(
        ellipse_node(
            Vec2::new(64.0, 64.0),
            Vec2::new(16.0, 16.0),
            Gradient::radial(
                RadialShape::Ellipse,
                Vec2::new(32.0, 32.0),
                stops(blue(), blue_transparent()),
            ),
        ),
        96.0,
        96.0,
        Color::TRANSPARENT,
    );
    let radial = render_cpu(&radial_scene);
    let radial_center = radial.pixel(48, 48).unwrap();
    assert!(
        radial_center[3] >= 245,
        "radial center alpha {radial_center:?}"
    );
    assert_eq!(radial.pixel(15, 48).unwrap()[3], 0);
    let radius = (32.0f32 * 32.0 + 32.0 * 32.0).sqrt();
    for target_x in [17u32, 24, 32, 48, 64, 72, 78] {
        let local_x = target_x as f32 + 0.5 - 16.0;
        let local_y = 48.5 - 16.0;
        let dx = local_x - 32.0;
        let dy = local_y - 32.0;
        let parameter = (dx * dx + dy * dy).sqrt() / radius;
        let expected = expected_fade_alpha(parameter);
        let pixel = radial.pixel(target_x, 48).unwrap();
        assert!(
            (i32::from(pixel[3]) - expected).abs() <= 5,
            "radial alpha at x={target_x}: got {} expected {expected}",
            pixel[3]
        );
        for (channel, expected) in blue_rgb.iter().enumerate() {
            assert!(
                pixel[channel].abs_diff(*expected) <= 3,
                "radial fade straight RGB changed at x={target_x}: {pixel:?}"
            );
        }
    }
    let gpu_radial = render_gpu(&radial_scene);
    assert_gpu_close(&radial, gpu_radial.as_ref(), "radial alpha fade");

    // Radial gradient on a rect: bounding-box corners reach the transparent
    // outer stop.
    let radial_rect_scene = scene_with(
        linear_rect_node(Gradient::radial(
            RadialShape::Circle,
            Vec2::new(32.0, 32.0),
            stops(blue(), blue_transparent()),
        )),
        96.0,
        96.0,
        Color::TRANSPARENT,
    );
    let radial_rect = render_cpu(&radial_rect_scene);
    assert!(radial_rect.pixel(48, 48).unwrap()[3] >= 245);
    for (x, y) in [(16, 16), (79, 16), (16, 79), (79, 79)] {
        let corner = radial_rect.pixel(x, y).unwrap();
        assert!(
            corner[3] <= 10,
            "radial rect corner alpha should approach 0: ({x},{y}) {corner:?}"
        );
    }
    let gpu_radial_rect = render_gpu(&radial_rect_scene);
    assert_gpu_close(&radial_rect, gpu_radial_rect.as_ref(), "radial rect alpha fade");
}

#[test]
fn native_opaque_fill_gradients_stay_continuous_cpu_and_gpu() {
    for angle in [0.0f32, 90.0, 45.0] {
        let scene = scene_with(
            linear_rect_node(Gradient::linear(angle, stops(blue(), black()))),
            96.0,
            96.0,
            black(),
        );
        let frame = render_cpu(&scene);
        let row: Vec<[u8; 4]> = (16..80).map(|x| frame.pixel(x, 48).unwrap()).collect();
        let col: Vec<[u8; 4]> = (16..80).map(|y| frame.pixel(48, y).unwrap()).collect();
        for line in [&row, &col] {
            for pair in line[20..44].windows(2) {
                assert!(
                    pair[0][2].abs_diff(pair[1][2]) <= 5,
                    "linear angle {angle} center seam jump: {pair:?}"
                );
            }
        }
        let center_row_left = frame.pixel(47, 48).unwrap();
        let center_row_right = frame.pixel(48, 48).unwrap();
        let center_col_top = frame.pixel(48, 47).unwrap();
        let center_col_bottom = frame.pixel(48, 48).unwrap();
        assert!(
            center_row_left[2].abs_diff(center_row_right[2]) <= 4,
            "linear angle {angle} center row seam: {center_row_left:?} {center_row_right:?}"
        );
        assert!(
            center_col_top[2].abs_diff(center_col_bottom[2]) <= 4,
            "linear angle {angle} center column seam: {center_col_top:?} {center_col_bottom:?}"
        );
        assert!(
            (175..=200).contains(&center_row_right[2]),
            "linear angle {angle} midpoint {center_row_right:?}"
        );
        // Both halves carry a gradient along the gradient direction
        // (no half-flat shape).
        let axis = if angle == 0.0 { &col } else { &row };
        let left_range = axis[1..31]
            .iter()
            .map(|pixel| pixel[2])
            .max()
            .unwrap()
            - axis[1..31].iter().map(|pixel| pixel[2]).min().unwrap();
        let right_range = axis[33..63]
            .iter()
            .map(|pixel| pixel[2])
            .max()
            .unwrap()
            - axis[33..63].iter().map(|pixel| pixel[2]).min().unwrap();
        assert!(
            left_range > 20 && right_range > 20,
            "linear angle {angle} half-flat: left {left_range}, right {right_range}"
        );
        if angle == 90.0 {
            assert!(row[0][2] > 240 && row[63][2] < 80);
            let top = frame.pixel(32, 20).unwrap();
            let bottom = frame.pixel(32, 76).unwrap();
            assert!(top[2].abs_diff(bottom[2]) <= 1);
        } else if angle == 0.0 {
            assert!(col[0][2] < 80 && col[63][2] > 240);
            let left = frame.pixel(20, 32).unwrap();
            let right = frame.pixel(76, 32).unwrap();
            assert!(left[2].abs_diff(right[2]) <= 1);
        } else {
            for pair in row.windows(2) {
                assert!(i32::from(pair[0][2]) + 1 >= i32::from(pair[1][2]));
            }
            for pair in col.windows(2) {
                assert!(i32::from(pair[0][2]) <= i32::from(pair[1][2]) + 1);
            }
        }
        let gpu = render_gpu(&scene);
        assert_gpu_close(&frame, gpu.as_ref(), &format!("opaque linear {angle}"));
    }

    for shape in [RadialShape::Circle, RadialShape::Ellipse] {
        let scene = scene_with(
            ellipse_node(
                Vec2::new(80.0, 48.0),
                Vec2::new(12.0, 16.0),
                Gradient::radial(
                    shape,
                    Vec2::new(40.0, 24.0),
                    stops(blue(), black()),
                ),
            ),
            104.0,
            80.0,
            black(),
        );
        let frame = render_cpu(&scene);
        for y in 0..80 {
            for x in 0..104 {
                let pixel = frame.pixel(x, y).unwrap();
                let mirror_x = frame.pixel(103 - x, y).unwrap();
                let mirror_y = frame.pixel(x, 79 - y).unwrap();
                assert!(
                    pixel[2].abs_diff(mirror_x[2]) <= 2
                        && pixel[3].abs_diff(mirror_x[3]) <= 2,
                    "radial {shape:?} x symmetry at ({x},{y}): {pixel:?} vs {mirror_x:?}"
                );
                assert!(
                    pixel[2].abs_diff(mirror_y[2]) <= 2
                        && pixel[3].abs_diff(mirror_y[3]) <= 2,
                    "radial {shape:?} y symmetry at ({x},{y}): {pixel:?} vs {mirror_y:?}"
                );
            }
        }
        let row: Vec<[u8; 4]> = (12..92).map(|x| frame.pixel(x, 40).unwrap()).collect();
        for pair in row.windows(2) {
            assert!(
                pair[0][2].abs_diff(pair[1][2]) <= 10,
                "radial {shape:?} row seam jump: {pair:?}"
            );
        }
        let left_center = frame.pixel(51, 40).unwrap();
        let right_center = frame.pixel(52, 40).unwrap();
        assert!(
            left_center[2].abs_diff(right_center[2]) <= 3,
            "radial {shape:?} center seam: {left_center:?} {right_center:?}"
        );
        assert!(
            left_center[2] >= 235 && right_center[2] >= 235,
            "radial {shape:?} center not bright: {left_center:?} {right_center:?}"
        );
        for x in 12..51 {
            let outer = frame.pixel(x, 40).unwrap();
            let inner = frame.pixel(x + 1, 40).unwrap();
            assert!(
                outer[2] <= inner[2] + 1,
                "radial {shape:?} not monotone inward at x={x}: {outer:?} {inner:?}"
            );
        }
        for x in 52..91 {
            let inner = frame.pixel(x, 40).unwrap();
            let outer = frame.pixel(x + 1, 40).unwrap();
            assert!(
                outer[2] <= inner[2] + 1,
                "radial {shape:?} not monotone outward at x={x}: {inner:?} {outer:?}"
            );
        }
        let distinct: std::collections::BTreeSet<u8> = row
            .iter()
            .filter(|pixel| pixel[3] > 0)
            .map(|pixel| pixel[2])
            .collect();
        assert!(
            distinct.len() >= 12,
            "radial {shape:?} half-flat: only {} distinct blues",
            distinct.len()
        );
        let outer = frame.pixel(13, 40).unwrap();
        assert!(
            outer[2] < 200,
            "radial {shape:?} outer edge did not darken: {outer:?}"
        );
        let gpu = render_gpu(&scene);
        assert_gpu_close(&frame, gpu.as_ref(), &format!("opaque radial {shape:?}"));
    }
}
