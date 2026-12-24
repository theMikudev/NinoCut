//! M34 adjustment layers: scene compositing, CPU/GPU parity, HTML metadata.

use std::cell::RefCell;

use ninocut_core::{BlendMode, Color, FrameRate, NodeId, PrecompId, Rect, Vec2, Vec3};
use ninocut_engine::{
    dirty_rect_for_nodes, node_world_bounds, scene_has_enabled_plugin_effects, scene_to_html,
    AssetMap, EngineError, HtmlFrameExportOptions, HtmlParity, HtmlStates, RenderOptions,
    SceneRenderer,
};
use ninocut_render::{
    Backend, Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderResult,
};
use ninocut_scene::{
    Effect, Mask, MaskId, MaskShape, Node, NodeKind, PluginEffect, PrecompDefinition, Scene,
};
use serde_json::Value;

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

fn export_cpu(scene: &Scene) -> ninocut_engine::HtmlFrameExport {
    SceneRenderer::new(Backend::Cpu)
        .unwrap()
        .export_html_frame(
            scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("frame HTML export")
}

fn node_parity<'a>(
    export: &'a ninocut_engine::HtmlFrameExport,
    node: &str,
) -> &'a ninocut_engine::HtmlNodeParity {
    export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == node)
        .unwrap_or_else(|| panic!("missing node parity for {node}"))
}

fn feature_parity(entry: &ninocut_engine::HtmlNodeParity, feature: &str) -> HtmlParity {
    entry
        .features
        .iter()
        .find(|entry| entry.feature == feature)
        .unwrap_or_else(|| panic!("missing feature parity {feature} in {}", entry.node))
        .parity
}

fn decode_base64(input: &str) -> Vec<u8> {
    let value = |byte: u8| -> u8 {
        match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    };
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index + 3 < bytes.len() {
        let a = value(bytes[index]);
        let b = value(bytes[index + 1]);
        let c = bytes[index + 2];
        let d = bytes[index + 3];
        out.push((a << 2) | (b >> 4));
        if c != b'=' {
            out.push((b << 4) | (value(c) >> 2));
        }
        if d != b'=' {
            out.push((value(c) << 6) | value(d));
        }
        index += 4;
    }
    out
}

fn data_uri_frame(html: &str, node_ref: &str) -> Frame {
    let marker = format!("data-node-ref=\"{node_ref}\"");
    let start = html
        .find(&marker)
        .unwrap_or_else(|| panic!("missing raster tile for {node_ref}"));
    let rest = &html[start..];
    let prefix = "src=\"data:image/png;base64,";
    let data_start = rest.find(prefix).expect("data URI") + prefix.len();
    let data_end = rest[data_start..].find('"').expect("data URI end");
    let bytes = decode_base64(&rest[data_start..data_start + data_end]);
    Frame::from_png_bytes(&bytes).expect("embedded PNG decodes")
}

fn brightness_effect(brightness: f32) -> Effect {
    Effect::ColorAdjust {
        brightness,
        contrast: 1.0,
        saturation: 1.0,
    }
}

fn saturation_effect(saturation: f32) -> Effect {
    Effect::ColorAdjust {
        brightness: 1.0,
        contrast: 1.0,
        saturation,
    }
}

#[test]
fn html_export_and_evaluation_report_adjustment_limitations() {
    let mut scene = black_scene(16, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.effects.push(brightness_effect(0.5));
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
    let grade_parity = node_parity(&export, "grade");
    assert_eq!(grade_parity.parity, HtmlParity::RasterFallback);
    assert_eq!(
        feature_parity(grade_parity, "adjustment"),
        HtmlParity::RasterFallback
    );
    assert_eq!(
        feature_parity(grade_parity, "effect.color_adjust"),
        HtmlParity::RasterFallback
    );
    assert!(!export
        .report
        .warnings
        .iter()
        .any(|warning| warning.code == "adjustment_html_export_unsupported"));
    assert_eq!(export.report.parity.unsupported, 0);
    assert_eq!(export.report.parity.raster_fallback, 2);
    assert!(export.html.contains("\"adjustment\":true"));
    assert!(export.html.contains("data-adjustment-scope=\"true\""));
    let tile = data_uri_frame(&export.html, "grade");
    let reference = render_cpu(&scene);
    assert_eq!((tile.width(), tile.height()), (16, 8));
    assert_eq!(tile.pixels(), reference.frame.pixels());
    assert_ne!(tile.pixel(8, 4), Some([255, 0, 0, 255]));
}

#[test]
fn html_export_adjustment_uses_bounded_scope_tile_and_noop_leading_adjustment() {
    let mut scene = black_scene(32, 16);
    scene
        .add_node(rect("lower", 0.0, 0.0, 32.0, 16.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.effects.push(brightness_effect(0.5));
    scene.add_node(grade).unwrap();

    let export = export_cpu(&scene);
    assert!(!export.html.contains("<script"));
    assert!(!export.html.contains("http://") && !export.html.contains("https://"));
    assert_eq!(
        export
            .html
            .matches("data-adjustment-scope=\"true\"")
            .count(),
        1
    );
    assert!(export.html.contains("data-node-ref=\"grade\""));
    assert!(!export.html.contains("data-node-ref=\"lower\""));
    let lower = node_parity(&export, "lower");
    assert_eq!(lower.parity, HtmlParity::RasterFallback);
    assert_eq!(
        feature_parity(lower, "adjustment_scope"),
        HtmlParity::RasterFallback
    );
    let reference = render_cpu(&scene);
    let tile = data_uri_frame(&export.html, "grade");
    assert_eq!((tile.width(), tile.height()), (32, 16));
    assert_eq!(tile.pixels(), reference.frame.pixels());
    let second = export_cpu(&scene);
    assert_eq!(export.html, second.html, "export must be deterministic");

    // A leading adjustment before any lower painted sibling is a no-op.
    let mut leading = black_scene(16, 8);
    let mut grade = adjustment("grade");
    grade.effects.push(brightness_effect(0.5));
    leading.add_node(grade).unwrap();
    leading
        .add_node(rect("upper", 0.0, 0.0, 16.0, 8.0, rgba(0, 255, 0, 255)))
        .unwrap();
    let leading_export = export_cpu(&leading);
    assert!(!leading_export
        .html
        .contains("data-adjustment-scope=\"true\""));
    let grade_parity = node_parity(&leading_export, "grade");
    assert_eq!(grade_parity.parity, HtmlParity::Exact);
    assert_eq!(
        feature_parity(grade_parity, "adjustment"),
        HtmlParity::Exact
    );
    assert_eq!(leading_export.report.parity.unsupported, 0);
    assert!(!leading_export
        .report
        .warnings
        .iter()
        .any(|warning| warning.code == "adjustment_html_export_unsupported"));
}

fn ordered_adjustment_scene(first: Effect, second: Effect) -> Scene {
    let mut scene = black_scene(16, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut first_node = adjustment("first");
    first_node.effects.push(first);
    scene.add_node(first_node).unwrap();
    let mut second_node = adjustment("second");
    second_node.effects.push(second);
    scene.add_node(second_node).unwrap();
    scene
}

#[test]
fn html_export_multiple_adjustments_chain_in_order_and_match_renderer() {
    let first = ordered_adjustment_scene(brightness_effect(2.0), saturation_effect(0.0));
    let second = ordered_adjustment_scene(saturation_effect(0.0), brightness_effect(2.0));
    let first_export = export_cpu(&first);
    let second_export = export_cpu(&second);
    assert_ne!(first_export.html, second_export.html);
    for (scene, export) in [(&first, &first_export), (&second, &second_export)] {
        assert_eq!(
            export
                .html
                .matches("data-adjustment-scope=\"true\"")
                .count(),
            1
        );
        assert!(export.html.contains("data-node-ref=\"second\""));
        assert!(!export.html.contains("data-node-ref=\"first\""));
        for node in ["lower", "first", "second"] {
            let entry = node_parity(export, node);
            assert_eq!(entry.parity, HtmlParity::RasterFallback, "{node}");
        }
        assert_eq!(
            feature_parity(node_parity(export, "first"), "adjustment"),
            HtmlParity::RasterFallback
        );
        assert_eq!(
            feature_parity(node_parity(export, "second"), "adjustment"),
            HtmlParity::RasterFallback
        );
        assert_eq!(export.report.parity.unsupported, 0);
        assert!(export
            .report
            .warnings
            .iter()
            .all(|warning| warning.code != "adjustment_html_export_unsupported"));
        let tile = data_uri_frame(&export.html, "second");
        let reference = render_cpu(scene);
        assert_eq!((tile.width(), tile.height()), (16, 8));
        assert_eq!(tile.pixels(), reference.frame.pixels());
    }
    assert_ne!(
        data_uri_frame(&first_export.html, "second").pixels(),
        data_uri_frame(&second_export.html, "second").pixels()
    );
}

#[test]
fn html_export_adjustment_inside_group_and_precomp_bakes_adjusted_pixels() {
    let group_id = node_id("group");
    let mut scene = black_scene(32, 16);
    scene.add_node(Node::group(group_id.clone())).unwrap();
    let mut lower = rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255));
    lower.parent = Some(group_id.clone());
    scene.add_node(lower).unwrap();
    let mut grade = adjustment("grade");
    grade.parent = Some(group_id.clone());
    grade.effects.push(brightness_effect(0.5));
    scene.add_node(grade).unwrap();
    let mut upper = rect("upper", 16.0, 0.0, 16.0, 8.0, rgba(0, 255, 0, 255));
    upper.parent = Some(group_id.clone());
    scene.add_node(upper).unwrap();
    scene
        .add_node(rect(
            "outside",
            0.0,
            8.0,
            32.0,
            8.0,
            rgba(0, 0, 255, 255),
        ))
        .unwrap();

    let export = export_cpu(&scene);
    assert_eq!(
        export
            .html
            .matches("data-adjustment-scope=\"true\"")
            .count(),
        1
    );
    assert_eq!(node_parity(&export, "group").parity, HtmlParity::Exact);
    assert_eq!(
        feature_parity(node_parity(&export, "lower"), "adjustment_scope"),
        HtmlParity::RasterFallback
    );
    assert_eq!(
        feature_parity(node_parity(&export, "grade"), "adjustment"),
        HtmlParity::RasterFallback
    );
    assert_eq!(node_parity(&export, "upper").parity, HtmlParity::Exact);
    assert_eq!(
        feature_parity(node_parity(&export, "upper"), "fill"),
        HtmlParity::Exact
    );
    assert_eq!(node_parity(&export, "outside").parity, HtmlParity::Exact);
    assert_eq!(export.report.parity.unsupported, 0);
    assert!(export
        .report
        .warnings
        .iter()
        .all(|warning| warning.code != "adjustment_html_export_unsupported"));
    let reference = render_cpu(&scene);
    let tile = data_uri_frame(&export.html, "grade");
    assert_eq!((tile.width(), tile.height()), (16, 8));
    assert_eq!(tile.pixel(4, 4), reference.frame.pixel(4, 4));
    assert_ne!(tile.pixel(4, 4), Some([255, 0, 0, 255]));
    assert_eq!(reference.frame.pixel(20, 4), Some([0, 255, 0, 255]));

    // Adjustment layers inside a precomp definition are baked into the
    // precomp instance's existing per-node raster fallback tile.
    let mut definition = PrecompDefinition::new(16.0, 8.0, Color::TRANSPARENT).unwrap();
    definition
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut inner_grade = adjustment("grade");
    inner_grade.effects.push(brightness_effect(0.5));
    definition.add_node(inner_grade).unwrap();
    let precomp_id = PrecompId::new("graded").unwrap();
    let mut precomp_scene = black_scene(16, 8);
    precomp_scene
        .add_precomp(precomp_id.clone(), definition)
        .unwrap();
    precomp_scene
        .add_node(Node::new(node_id("hero"), NodeKind::precomp(precomp_id)))
        .unwrap();
    let precomp_export = export_cpu(&precomp_scene);
    let precomp_reference = render_cpu(&precomp_scene);
    let precomp_tile = data_uri_frame(&precomp_export.html, "hero");
    assert_eq!((precomp_tile.width(), precomp_tile.height()), (16, 8));
    assert_eq!(precomp_tile.pixel(8, 4), precomp_reference.frame.pixel(8, 4));
    assert_ne!(precomp_tile.pixel(8, 4), Some([255, 0, 0, 255]));
    let hero = node_parity(&precomp_export, "hero");
    assert_eq!(hero.parity, HtmlParity::RasterFallback);
    assert_eq!(feature_parity(hero, "precomp"), HtmlParity::RasterFallback);
    assert_eq!(precomp_export.report.parity.unsupported, 0);
    assert!(precomp_export
        .report
        .warnings
        .iter()
        .all(|warning| warning.code != "adjustment_html_export_unsupported"));
}

#[test]
fn html_export_root_multiply_adjustment_scope_bakes_backdrop_and_matches_renderer() {
    let mut scene = Scene::new(16.0, 8.0, rgba(128, 128, 128, 255)).unwrap();
    scene
        .add_node(rect("lower", 0.0, 0.0, 8.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut grade = adjustment("grade");
    grade.blend_mode = BlendMode::Multiply;
    grade.effects.push(brightness_effect(0.5));
    scene.add_node(grade).unwrap();

    let export = export_cpu(&scene);
    let reference = render_cpu(&scene);
    let tile = data_uri_frame(&export.html, "grade");
    assert_eq!((tile.width(), tile.height()), (16, 8));
    assert_eq!(
        tile.pixels(),
        reference.frame.pixels(),
        "root Multiply adjustment scope tile must include the scene backdrop and match the renderer"
    );
    assert!(
        export.html.contains("data-backdrop-baked=\"true\""),
        "scope tile markup must declare the baked backdrop"
    );
    assert!(
        export.html.contains("background-color:transparent;"),
        "root background must be transparent to avoid double compositing the baked scene backdrop"
    );
    assert!(export.html.contains("\"backdrop_baked\":true"));
    let grade_parity = node_parity(&export, "grade");
    assert_eq!(grade_parity.parity, HtmlParity::RasterFallback);
    assert_eq!(
        feature_parity(grade_parity, "adjustment"),
        HtmlParity::RasterFallback
    );
    assert!(
        grade_parity
            .features
            .iter()
            .any(|feature| feature.feature == "adjustment"
                && feature.detail.contains("scene background")),
        "adjustment parity detail must document the baked backdrop: {:?}",
        grade_parity.features
    );

    // Nested group scopes stay isolated over a transparent backdrop, matching
    // the renderer's offscreen group isolation instead of multiplying the scene
    // background twice.
    let group_id = node_id("group");
    let mut nested = Scene::new(32.0, 16.0, rgba(128, 128, 128, 255)).unwrap();
    nested.add_node(Node::group(group_id.clone())).unwrap();
    let mut lower = rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255));
    lower.parent = Some(group_id.clone());
    nested.add_node(lower).unwrap();
    let mut nested_grade = adjustment("grade");
    nested_grade.parent = Some(group_id);
    nested_grade.blend_mode = BlendMode::Multiply;
    nested_grade.effects.push(brightness_effect(0.5));
    nested.add_node(nested_grade).unwrap();
    let nested_export = export_cpu(&nested);
    let nested_reference = render_cpu(&nested);
    let nested_tile = data_uri_frame(&nested_export.html, "grade");
    assert_eq!((nested_tile.width(), nested_tile.height()), (16, 8));
    for y in 0..8 {
        for x in 0..16 {
            assert_eq!(
                nested_tile.pixel(x, y),
                nested_reference.frame.pixel(x, y),
                "nested Multiply adjustment scope tile must match isolated group rendering at ({x},{y})"
            );
        }
    }
    let nested_background = nested_reference.frame.pixel(20, 4).expect("background pixel");
    assert!(
        nested_background[0].abs_diff(128) <= 1
            && nested_background[1].abs_diff(128) <= 1
            && nested_background[2].abs_diff(128) <= 1
            && nested_background[3] == 255,
        "unexpected nested scene background pixel: {nested_background:?}"
    );
    assert!(!nested_export.html.contains("data-backdrop-baked=\"true\""));
    assert!(nested_export.html.contains("background-color:rgba(128, 128, 128, 1);"));
}

#[test]
fn html_export_rejects_malformed_adjustment_scene_typed() {
    let mut scene = black_scene(16, 8);
    scene
        .add_node(rect("lower", 0.0, 0.0, 16.0, 8.0, rgba(255, 0, 0, 255)))
        .unwrap();
    let mut value: Value = serde_json::from_str(&scene.to_json().unwrap()).unwrap();
    value["nodes"]["lower"]["adjustment"] = Value::Bool(true);
    let malformed: Scene = serde_json::from_value(value).unwrap();
    let error = SceneRenderer::new(Backend::Cpu)
        .unwrap()
        .export_html_frame(
            &malformed,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect_err("rect adjustment layer must be rejected by validation");
    assert!(
        matches!(error, EngineError::Scene(ninocut_scene::SceneError::InvalidNode { .. })),
        "unexpected error: {error:?}"
    );
}
