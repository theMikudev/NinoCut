//! Issue #21 gap [7] regression coverage: italic/oblique scene text style,
//! family style-suffix aliases, and CPU/GPU parity for slanted text faces.

use ninocut_core::{Color, FrameRate, NodeId, Vec2, Vec3};
use ninocut_engine::{AssetMap, RenderOptions, SceneRenderer};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{
    FontStyle as SceneFontStyle, Node, NodeKind, Scene, TextAlign, TextStyle, TextBoxSize,
};
use ninocut_text::{FontBook, FontStyle as TextFontStyle};

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("frame rate")
}

fn black() -> Color {
    Color::BLACK
}

/// Find a system family that has both an upright and a slanted face.
fn system_family_with_slanted_face(book: &FontBook) -> Option<String> {
    let faces = book.faces();
    let slanted = faces
        .iter()
        .find(|face| face.style != TextFontStyle::Normal)?;
    let family = slanted.family.clone();
    faces
        .iter()
        .any(|face| face.family == family && face.style == TextFontStyle::Normal)
        .then_some(family)
}

fn system_book() -> FontBook {
    FontBook::new_system()
}

fn make_scene(family: &str, rendered_family: &str, style: SceneFontStyle) -> (Scene, NodeId) {
    let mut scene = Scene::new(360.0, 96.0, black()).expect("scene");
    let id = node_id("text");
    let mut node = Node::new(
        id.clone(),
        NodeKind::Text {
            content: "Italic test".to_owned(),
            style: TextStyle {
                font_family: rendered_family.to_owned(),
                font_size: 56.0,
                font_style: style,
                color: Color::WHITE,
                align: TextAlign::Left,
                line_height: 1.2,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(340.0, 88.0))),
        },
    );
    node.transform.position = Vec3::new(10.0, 4.0, 0.0);
    node.name = family.to_owned();
    scene.add_node(node).expect("text node");
    (scene, id)
}

fn assert_frames_close(cpu: &Frame, gpu: &Frame, tolerance: u8, label: &str) {
    assert_eq!(cpu.width(), gpu.width(), "{label} width");
    assert_eq!(cpu.height(), gpu.height(), "{label} height");
    for y in 0..cpu.height() {
        for x in 0..cpu.width() {
            let expected = cpu.pixel(x, y).expect("cpu pixel");
            let actual = gpu.pixel(x, y).expect("gpu pixel");
            for channel in 0..4 {
                assert!(
                    actual[channel].abs_diff(expected[channel]) <= tolerance,
                    "{label} CPU/GPU mismatch at ({x},{y}) channel {channel}: {expected:?} vs {actual:?}"
                );
            }
        }
    }
}

#[test]
fn scene_text_italic_cpu_gpu_parity_and_alias_resolution() {
    let cpu_book = system_book();
    let Some(family) = system_family_with_slanted_face(&cpu_book) else {
        eprintln!("skipping italic scene render test: no system family has normal and slanted faces");
        return;
    };
    let cpu = SceneRenderer::with_font_book(Backend::Cpu, cpu_book).expect("CPU renderer");

    let (normal_scene, id) = make_scene(&family, &family, SceneFontStyle::Normal);
    let (italic_scene, _) = make_scene(&family, &family, SceneFontStyle::Italic);
    let (oblique_scene, _) = make_scene(&family, &family, SceneFontStyle::Oblique);
    let italic_alias_family = format!("{family} Italic");
    let oblique_alias_family = format!("{family} Oblique");
    let (italic_alias_scene, _) = make_scene(&family, &italic_alias_family, SceneFontStyle::Normal);
    let (oblique_alias_scene, _) = make_scene(&family, &oblique_alias_family, SceneFontStyle::Normal);

    let normal = cpu
        .render(&normal_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("normal render");
    let italic = cpu
        .render(&italic_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("italic render");
    let oblique = cpu
        .render(&oblique_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("oblique render");
    let italic_alias = cpu
        .render(&italic_alias_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("italic alias render");
    let oblique_alias = cpu
        .render(&oblique_alias_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("oblique alias render");

    for (label, rendered) in [
        ("normal", &normal),
        ("italic", &italic),
        ("oblique", &oblique),
        ("italic alias", &italic_alias),
        ("oblique alias", &oblique_alias),
    ] {
        assert!(
            !rendered.warnings.iter().any(|warning| {
                warning.code == "missing_font"
                    || warning.code == "text_error"
                    || warning.node.as_ref() == Some(&id) && warning.code == "missing_font"
            }),
            "{label} emitted text warnings: {:?}",
            rendered.warnings
        );
    }
    assert_ne!(
        normal.frame.pixels(),
        italic.frame.pixels(),
        "italic must rasterize differently from normal for slanted system family {family:?}"
    );
    assert_eq!(
        italic.frame.pixels(),
        italic_alias.frame.pixels(),
        "family Italic suffix alias must match explicit italic render"
    );
    assert_eq!(
        oblique.frame.pixels(),
        oblique_alias.frame.pixels(),
        "family Oblique suffix alias must match explicit oblique render"
    );

    let cpu_italic_metrics = cpu
        .evaluate_node_at_frame(&italic_scene, &id, None)
        .expect("evaluate CPU italic")
        .expect("italic node")
        .text_metrics
        .expect("italic text metrics");
    let cpu_normal_metrics = cpu
        .evaluate_node_at_frame(&normal_scene, &id, None)
        .expect("evaluate CPU normal")
        .expect("normal node")
        .text_metrics
        .expect("normal text metrics");
    assert!(
        !cpu_italic_metrics.warnings.iter().any(|warning| matches!(
            warning,
            ninocut_text::TextWarning::MissingFont { .. }
        )),
        "explicit italic family must not warn missing_font: {:?}",
        cpu_italic_metrics.warnings
    );
    assert!(cpu_normal_metrics.measured_width > 0.0);
    assert!(cpu_italic_metrics.measured_width > 0.0);

    let gpu_book = system_book();
    let Some(gpu_family) = system_family_with_slanted_face(&gpu_book) else {
        eprintln!("skipping GPU italic parity: slanted system family unavailable in second book");
        return;
    };
    assert_eq!(gpu_family, family, "system font book must be deterministic");
    let gpu = match SceneRenderer::with_font_book(Backend::Gpu, gpu_book) {
        Ok(renderer) => renderer,
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping italic GPU parity test: {error}");
            return;
        }
    };
    let gpu_italic = gpu
        .render(&italic_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("gpu italic render");
    let gpu_normal = gpu
        .render(&normal_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("gpu normal render");
    assert_eq!(gpu_italic.backend, Backend::Gpu, "{:?}", gpu_italic.warnings);
    assert_eq!(gpu_normal.backend, Backend::Gpu, "{:?}", gpu_normal.warnings);
    assert!(
        !gpu_italic
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "GPU italic render fell back to CPU: {:?}",
        gpu_italic.warnings
    );
    assert!(
        gpu_italic.warnings.is_empty(),
        "GPU italic render emitted warnings: {:?}",
        gpu_italic.warnings
    );
    assert_ne!(
        gpu_normal.frame.pixels(),
        gpu_italic.frame.pixels(),
        "GPU italic must rasterize differently from normal"
    );
    assert_frames_close(&italic.frame, &gpu_italic.frame, 8, "italic");
    assert_frames_close(&normal.frame, &gpu_normal.frame, 8, "normal");
    let gpu_italic_metrics = gpu
        .evaluate_node_at_frame(&italic_scene, &id, None)
        .expect("evaluate GPU italic")
        .expect("italic node")
        .text_metrics
        .expect("GPU italic text metrics");
    assert_eq!(
        cpu_italic_metrics, gpu_italic_metrics,
        "CPU and GPU italic text metrics must match"
    );
}
