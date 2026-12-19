//! Issue #23 regression coverage: native gradient stop alpha and continuity.

use ninocut_core::{Color, FrameRate, NodeId, Vec2, Vec3};
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Gradient, GradientStop, Node, NodeKind, RadialShape, Scene};

const SIZE: u32 = 96;
const NODE_POS: f32 = 16.0;
const NODE_SIZE: f32 = 64.0;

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

fn scene_with(node: Node, background: Color) -> Scene {
    let mut scene = Scene::new(SIZE as f32, SIZE as f32, background).unwrap();
    scene.add_node(node).unwrap();
    scene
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

fn native_rect(gradient: Gradient) -> Node {
    let mut node = Node::rect(id("shape"), Vec2::new(NODE_SIZE, NODE_SIZE));
    node.transform.position = Vec3::new(NODE_POS, NODE_POS, 0.0);
    node.material.fill_gradient = Some(gradient);
    node
}

fn native_ellipse(gradient: Gradient) -> Node {
    let mut node = Node::new(
        id("shape"),
        NodeKind::ellipse(Vec2::new(NODE_SIZE * 0.5, NODE_SIZE * 0.5)),
    );
    node.transform.position = Vec3::new(NODE_POS, NODE_POS, 0.0);
    node.material.fill_gradient = Some(gradient);
    node
}

fn dump_row(frame: &Frame, y: u32, label: &str) {
    let mut text = String::new();
    for x in 0..frame.width() {
        let px = frame.pixel(x, y).unwrap();
        text.push_str(&format!("{x}:{px:?} "));
    }
    eprintln!("{label} y={y}: {text}");
}

#[test]
fn probe_native_gradient_alpha_and_continuity() {
    // Linear fade 90deg blue -> transparent blue.
    let linear_fade = scene_with(
        native_rect(Gradient::linear(90.0, stops(blue(), blue_transparent()))),
        Color::TRANSPARENT,
    );
    let frame = render_cpu(&linear_fade);
    dump_row(&frame, 48, "linear-fade");
    let left = frame.pixel(17, 48).unwrap();
    let mid = frame.pixel(48, 48).unwrap();
    let right = frame.pixel(78, 48).unwrap();
    eprintln!("linear fade left={left:?} mid={mid:?} right={right:?}");

    // Radial fade circle and ellipse.
    for shape in [RadialShape::Circle, RadialShape::Ellipse] {
        let radial = scene_with(
            native_ellipse(Gradient::radial(
                shape,
                Vec2::new(32.0, 32.0),
                stops(blue(), blue_transparent()),
            )),
            Color::TRANSPARENT,
        );
        let frame = render_cpu(&radial);
        dump_row(&frame, 48, &format!("radial-fade-{shape:?}"));
        let center = frame.pixel(48, 48).unwrap();
        let right = frame.pixel(78, 48).unwrap();
        eprintln!("radial {shape:?} center={center:?} right={right:?}");
    }

    // Opaque gradients continuity.
    for angle in [0.0f32, 90.0, 45.0] {
        let scene = scene_with(
            native_rect(Gradient::linear(angle, stops(blue(), black()))),
            black(),
        );
        let frame = render_cpu(&scene);
        eprintln!(
            "linear angle {angle}: row48 extra={:?}",
            (40..=56).map(|x| frame.pixel(x, 48).unwrap()).collect::<Vec<_>>()
        );
        eprintln!(
            "linear angle {angle}: col48 extra={:?}",
            (40..=56).map(|y| frame.pixel(48, y).unwrap()).collect::<Vec<_>>()
        );
    }
    for shape in [RadialShape::Circle, RadialShape::Ellipse] {
        let scene = scene_with(
            native_ellipse(Gradient::radial(
                shape,
                Vec2::new(32.0, 32.0),
                stops(blue(), black()),
            )),
            black(),
        );
        let frame = render_cpu(&scene);
        eprintln!(
            "radial {shape:?}: row48 extra={:?}",
            (40..=56).map(|x| frame.pixel(x, 48).unwrap()).collect::<Vec<_>>()
        );
        eprintln!(
            "radial {shape:?}: col48 extra={:?}",
            (40..=56).map(|y| frame.pixel(48, y).unwrap()).collect::<Vec<_>>()
        );
    }

    // GPU parity probe.
    if let Some(gpu) = render_gpu(&linear_fade) {
        let cpu = render_cpu(&linear_fade);
        let mut worst = 0u8;
        for y in 0..cpu.height() {
            for x in 0..cpu.width() {
                let a = gpu.pixel(x, y).unwrap();
                let b = cpu.pixel(x, y).unwrap();
                for c in 0..4 {
                    worst = worst.max(a[c].abs_diff(b[c]));
                }
            }
        }
        eprintln!("gpu/cpu linear fade worst diff = {worst}");
    }
}
