//! M34 adjustment layers: scene compositing, CPU/GPU parity, HTML metadata.

use std::cell::RefCell;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2, Vec3};
use ninocut_engine::{
    dirty_rect_for_nodes, node_world_bounds, scene_has_enabled_plugin_effects, scene_to_html,
    AssetMap, HtmlFrameExportOptions, HtmlParity, HtmlStates, RenderOptions, SceneRenderer,
};
use ninocut_render::{
    Backend, Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderResult,
};
use ninocut_scene::{Effect, Mask, MaskId, MaskShape, Node, PluginEffect, Scene};

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("valid test node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("valid frame rate")
}

fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Color {
    Color::from_srgba8(red, green, blue, alpha)
}

fn black_scene(width: u32, height: u32) -> Scene {
    Scene::new(width as f32, height as f32, rgba(0, 0, 0, 255)).expect("valid scene")
}

fn rect(node: &str, x: f32, y: f32, width: f32, height: f32, color: Color) -> Node {
    let mut item = Node::rect(node_id(node), Vec2::new(width, height));
    item.transform.position = Vec3::new(x, y, 0.0);
    item.material.fill = Some(color);
    item
}

fn adjustment(node: &str) -> Node {
    Node::adjustment_group(node_id(node))
}

fn render_cpu(scene: &Scene) -> ninocut_engine::RenderedFrame {
    SceneRenderer::new(Backend::Cpu)
        .expect("CPU renderer")
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
}

fn pixel(scene: &Scene, x: u32, y: u32) -> [u8; 4] {
    render_cpu(scene)
        .frame
        .pixel(x, y)
        .expect("pixel inside frame")
}

fn assert_red_near(pixel: [u8; 4], expected_red: u8, label: &str) {
    assert_eq!(pixel[1], 0, "{label}: {pixel:?}");
    assert_eq!(pixel[2], 0, "{label}: {pixel:?}");
    assert_eq!(pixel[3], 255, "{label}: {pixel:?}");
    assert!(
        (i16::from(pixel[0]) - i16::from(expected_red)).abs() <= 8,
        "{label}: expected red near {expected_red}, got {pixel:?}"
    );
}

#[test]
fn adjustment_applies_only_to_lower_siblings_in_same_scope() {
    let mut scene = black_scene(32, 16);
    scene
        .add_node(rect("outside", 0.0, 0.0, 32.0, 4.0, rgba(255, 255, 0, 255)))
        .expect("outside");
    let group_id = node_id("group");
    scene.add_node(Node::group(group_id.clone())).expect("group");

    let mut lower = rect("lower", 0.0, 4.0, 32.0, 4.0, rgba(255, 0, 0, 255));
    lower.parent = Some(group_id.clone());
    scene.add_node(lower).expect("lower");

    let mut grade = adjustment("grade");
    grade.parent = Some(group_id.clone());
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    scene.add_node(grade).expect("grade");

    let mut upper = rect("upper", 0.0, 8.0, 32.0, 4.0, rgba(0, 255, 0, 255));
    upper.parent = Some(group_id);
    scene.add_node(upper).expect("upper");

    scene
        .add_node(rect(
            "root-upper",
            0.0,
            12.0,
            32.0,
            4.0,
            rgba(255, 0, 255, 255),
        ))
        .expect("root upper");

    let rendered = render_cpu(&scene);
    assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
    assert_eq!(rendered.frame.pixel(10, 2), Some([255, 255, 0, 255]));
    assert_red_near(rendered.frame.pixel(10, 6).unwrap(), 188, "lower");
    assert_eq!(rendered.frame.pixel(10, 10), Some([0, 255, 0, 255]));
    assert_eq!(rendered.frame.pixel(10, 14), Some([255, 0, 255, 255]));
}

#[test]
fn adjustment_chains_bottom_to_top_and_is_order_sensitive() {
    let mut single = black_scene(16, 8);
    single
        .add_node(rect("rect", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let base_hash = single.content_hash().unwrap();

    let mut half = single.clone();
    let mut grade = adjustment("half");
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    half.add_node(grade).unwrap();
    let half_hash = half.content_hash().unwrap();
    assert_ne!(half_hash, base_hash);
    assert_red_near(pixel(&half, 8, 4), 188, "single brightness 0.5");

    let mut chained = half.clone();
    let mut second = adjustment("second");
    second.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    chained.add_node(second).unwrap();
    assert_ne!(chained.content_hash().unwrap(), half_hash);
    assert_red_near(pixel(&chained, 8, 4), 137, "two chained halvings");

    // The adjustment stack applies in sibling paint order: a later adjustment
    // wraps the result of the previous one.
    let mut order_a = single.clone();
    let mut amplify = adjustment("amplify");
    amplify.effects.push(Effect::ColorAdjust {
        brightness: 2.0,
        contrast: 1.0,
        saturation: 1.0,
    });
    order_a.add_node(amplify).unwrap();
    let mut desaturate = adjustment("desaturate");
    desaturate.effects.push(Effect::ColorAdjust {
        brightness: 1.0,
        contrast: 1.0,
        saturation: 0.0,
    });
    order_a.add_node(desaturate).unwrap();

    let mut order_b = single.clone();
    let mut desaturate_first = adjustment("desaturate");
    desaturate_first.effects.push(Effect::ColorAdjust {
        brightness: 1.0,
        contrast: 1.0,
        saturation: 0.0,
    });
    order_b.add_node(desaturate_first).unwrap();
    let mut amplify_second = adjustment("amplify");
    amplify_second.effects.push(Effect::ColorAdjust {
        brightness: 2.0,
        contrast: 1.0,
        saturation: 1.0,
    });
    order_b.add_node(amplify_second).unwrap();

    let pixel_a = pixel(&order_a, 8, 4);
    let pixel_b = pixel(&order_b, 8, 4);
    assert_ne!(pixel_a, pixel_b);
    assert!(pixel_a[0] > 118 && pixel_a[0] < 138, "order A: {pixel_a:?}");
    assert!(pixel_b[0] > 164 && pixel_b[0] < 184, "order B: {pixel_b:?}");
    assert_eq!(pixel_a[1], pixel_a[2]);
    assert_eq!(pixel_b[1], pixel_b[2]);

    // Deterministic across repeated renders.
    let first = render_cpu(&order_a);
    let second = render_cpu(&order_a);
    assert_eq!(first.frame.pixels(), second.frame.pixels());
}

#[test]
fn adjustment_noop_invisible_zero_opacity_and_own_opacity() {
    let blank = black_scene(16, 8);
    let blank_pixel = pixel(&blank, 8, 4);

    let mut only_grade = black_scene(16, 8);
    let mut grade = adjustment("grade");
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    only_grade.add_node(grade.clone()).unwrap();
    assert_eq!(pixel(&only_grade, 8, 4), blank_pixel);

    let mut lower_only = black_scene(16, 8);
    lower_only
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let plain = pixel(&lower_only, 8, 4);
    assert_eq!(plain, [255, 0, 0, 255]);

    // Adjustment authored before any lower sibling has an empty backdrop.
    let mut empty_first = black_scene(16, 8);
    empty_first
        .add_node(grade.clone())
        .expect("leading adjustment");
    empty_first
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    assert_eq!(pixel(&empty_first, 8, 4), plain);

    let mut hidden = lower_only.clone();
    let mut hidden_grade = grade.clone();
    hidden_grade.visible = false;
    hidden.add_node(hidden_grade).unwrap();
    assert_eq!(pixel(&hidden, 8, 4), plain);

    let mut transparent = lower_only.clone();
    let mut zero_grade = grade.clone();
    zero_grade.opacity = 0.0;
    transparent.add_node(zero_grade).unwrap();
    assert_eq!(pixel(&transparent, 8, 4), plain);

    let mut half_opacity = lower_only.clone();
    let mut opacity_grade = adjustment("half-opacity");
    opacity_grade.opacity = 0.5;
    half_opacity.add_node(opacity_grade).unwrap();
    assert_red_near(pixel(&half_opacity, 8, 4), 188, "adjustment opacity 0.5");
}

#[test]
fn adjustment_masks_use_world_affine_and_clip_adjusted_backdrop() {
    let mut scene = black_scene(32, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 32.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    grade.masks.push(Mask::new(
        MaskId::new("left").unwrap(),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 8.0,
            corner_radius: 0.0,
        },
    ));
    scene.add_node(grade).unwrap();

    assert_red_near(pixel(&scene, 8, 4), 188, "inside mask");
    assert_eq!(pixel(&scene, 24, 4), [0, 0, 0, 255]);

    // The adjustment transform contributes to the mask world affine.
    let mut shifted = scene.clone();
    shifted
        .update_node(&node_id("grade"), |node| {
            node.transform.position = Vec3::new(16.0, 0.0, 0.0);
            Ok(())
        })
        .unwrap();
    assert_eq!(pixel(&shifted, 8, 4), [0, 0, 0, 255]);
    assert_red_near(pixel(&shifted, 24, 4), 188, "shifted inside mask");
}

struct TintHost {
    calls: RefCell<Vec<(NodeId, usize, u64)>>,
}

impl PluginEffectHost for TintHost {
    fn apply(
        &self,
        _effect: &LayerPluginEffect,
        context: &PluginEffectContext,
        frame: &Frame,
    ) -> RenderResult<Frame> {
        self.calls.borrow_mut().push((
            context.node.clone(),
            context.effect_index,
            context.frame_index,
        ));
        let mut output = frame.clone();
        for pixel in output.pixels_mut().chunks_exact_mut(4) {
            if pixel[3] > 0 {
                pixel[0] = 0;
            }
        }
        Ok(output)
    }
}

#[test]
fn adjustment_plugin_effects_apply_to_lower_backdrop_with_host() {
    let mut scene = black_scene(32, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 32.0, 4.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let grade_id = node_id("grade");
    let mut grade = adjustment(grade_id.as_str());
    grade.plugin_effects.push(PluginEffect {
        plugin: "com.example.tint".to_owned(),
        params: serde_json::json!({}),
        enabled: true,
        padding: 0.0,
    });
    scene.add_node(grade).unwrap();
    scene
        .add_node(rect("upper", 0.0, 4.0, 32.0, 4.0, rgba(0, 255, 0, 255)))
        .unwrap();

    assert!(scene_has_enabled_plugin_effects(&scene));
    let renderer = SceneRenderer::new(Backend::Cpu).unwrap();
    assert!(
        renderer
            .render(
                &scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default()
            )
            .is_err(),
        "enabled adjustment plugin effects require a plugin host"
    );

    let host = TintHost {
        calls: RefCell::new(Vec::new()),
    };
    let rendered = renderer
        .render_with_plugins(
            &scene,
            &AssetMap::new(),
            7,
            rate(),
            RenderOptions::default(),
            Some(&host),
        )
        .unwrap();
    assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
    assert_eq!(rendered.frame.pixel(16, 2), Some([0, 0, 0, 255]));
    assert_eq!(rendered.frame.pixel(16, 6), Some([0, 255, 0, 255]));
    assert_eq!(host.calls.borrow().as_slice(), &[(grade_id, 0usize, 7u64)]);

    // Disabled plugin effects leave the adjustment as a no-op pass-through.
    let mut disabled = scene.clone();
    disabled
        .update_node(&node_id("grade"), |node| {
            node.plugin_effects[0].enabled = false;
            Ok(())
        })
        .unwrap();
    assert!(!scene_has_enabled_plugin_effects(&disabled));
    let plain = render_cpu(&disabled);
    assert_eq!(plain.frame.pixel(16, 2), Some([255, 0, 0, 255]));
    assert_eq!(plain.frame.pixel(16, 6), Some([0, 255, 0, 255]));
}

#[test]
fn adjustment_dirty_bounds_cover_full_target_and_region_render_matches() {
    let mut scene = black_scene(32, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 32.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let grade_id = node_id("grade");
    let mut grade = adjustment("grade");
    grade.effects.push(Effect::Blur { radius: 2.0 });
    scene.add_node(grade).unwrap();

    let full = render_cpu(&scene).frame;
    let bounds = node_world_bounds(&scene, &grade_id, 32, 8)
        .unwrap()
        .expect("adjustment has conservative bounds");
    assert!(bounds.x <= 0.0 && bounds.y <= 0.0, "{bounds:?}");
    assert!(bounds.width >= 32.0, "{bounds:?}");
    assert!(bounds.height >= 8.0, "{bounds:?}");
    let dirty = dirty_rect_for_nodes(&scene, &[grade_id], 32, 8)
        .unwrap()
        .expect("adjustment dirty rect");
    assert_eq!(dirty, Rect::new(0.0, 0.0, 32.0, 8.0));

    let renderer = SceneRenderer::new(Backend::Cpu).unwrap();
    let partial = renderer
        .render_dirty(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            0,
            rate(),
            RenderOptions::default(),
            &full,
            dirty,
        )
        .unwrap();
    assert_eq!(partial.frame.pixels(), full.pixels());
}

#[test]
fn gpu_adjustment_matches_cpu_or_skips() {
    let gpu = match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => renderer,
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU test: {error}");
            return;
        }
    };
    let mut scene = black_scene(32, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 32.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    scene.add_node(grade).unwrap();
    scene
        .add_node(rect("upper", 0.0, 0.0, 8.0, 8.0, rgba(0, 255, 0, 255)))
        .unwrap();

    let cpu = render_cpu(&scene);
    let rendered = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .unwrap();
    assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "{:?}",
        rendered.warnings
    );
    for (x, y) in [(16, 4), (4, 4)] {
        let left = cpu.frame.pixel(x, y).unwrap();
        let right = rendered.frame.pixel(x, y).unwrap();
        for channel in 0..4 {
            assert!(
                (i16::from(left[channel]) - i16::from(right[channel])).abs() <= 8,
                "pixel ({x},{y}) CPU {left:?} GPU {right:?}"
            );
        }
    }
}

#[test]
fn html_export_and_evaluation_report_adjustment_limitations() {
    let mut scene = black_scene(16, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    scene.add_node(grade).unwrap();

    let html = scene_to_html(&scene).expect("static HTML export");
    assert!(html.contains("data-adjustment=\"true\""));
    assert!(html.contains("adjustment layer"));
    assert_eq!(html, scene_to_html(&scene).unwrap());

    let renderer = SceneRenderer::new(Backend::Cpu).unwrap();
    let evaluated = renderer
        .evaluate_node_at_frame(&scene, &node_id("grade"), None)
        .unwrap()
        .expect("evaluated adjustment");
    assert!(evaluated.adjustment);
    let evaluated_json = serde_json::to_value(&evaluated).unwrap();
    assert_eq!(evaluated_json["adjustment"], serde_json::json!(true));
    let plain_eval = renderer
        .evaluate_node_at_frame(&scene, &node_id("lower"), None)
        .unwrap()
        .expect("evaluated lower");
    assert!(!plain_eval.adjustment);
    assert!(serde_json::to_value(&plain_eval)
        .unwrap()
        .get("adjustment")
        .is_none());

    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("frame HTML export");
    let grade_parity = export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "grade")
        .expect("grade parity");
    assert_eq!(grade_parity.parity, HtmlParity::Unsupported);
    let adjustment_feature = grade_parity
        .features
        .iter()
        .find(|entry| entry.feature == "adjustment")
        .expect("adjustment feature parity");
    assert_eq!(adjustment_feature.parity, HtmlParity::Unsupported);
    assert!(export
        .report
        .warnings
        .iter()
        .any(|warning| warning.code == "adjustment_html_export_unsupported"));
    assert!(export.html.contains("\"adjustment\":true"));
}
