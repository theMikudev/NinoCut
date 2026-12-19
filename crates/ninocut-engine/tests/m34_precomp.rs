//! M34 precomposition engine tests: nested rendering, isolation, timing,
//! effects/masks, caching/dirty bounds, evaluation, HTML fallback, and GPU parity.

use std::cell::RefCell;

use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{
    BlendMode, Color, FrameRate, NodeId, PrecompId, Time, Vec2, Vec3,
};
use ninocut_engine::{
    dirty_rect_for_nodes, node_world_bounds, render::PrecompEvaluation, scene_to_html, AssetMap,
    HtmlFrameExportOptions, HtmlParity, HtmlStates, RenderOptions, SceneRenderer,
};
use ninocut_render::{
    Backend, Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderResult,
};
use ninocut_scene::{
    Effect, Mask, MaskId, MaskShape, Node, NodeKind, PluginEffect, PrecompDefinition, Scene,
    TimeRemap, TimeRemapKeyframe,
};
use serde_json::json;

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn pid(value: &str) -> PrecompId {
    PrecompId::new(value).expect("precomp id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("frame rate")
}

fn time(numerator: i64, denominator: i64) -> Time {
    Time::new(numerator, denominator).expect("time")
}

fn black() -> Color {
    Color::BLACK
}

fn red() -> Color {
    Color::from_srgba8(255, 0, 0, 255)
}

fn green() -> Color {
    Color::from_srgba8(0, 255, 0, 255)
}

fn blue() -> Color {
    Color::from_srgba8(0, 0, 255, 255)
}

fn fill_node(node_id: &str, size: Vec2, fill: Color) -> Node {
    let mut node = Node::rect(id(node_id), size);
    node.material.fill = Some(fill);
    node
}

fn instance(node_id: &str, precomp: &str) -> Node {
    Node::new(id(node_id), NodeKind::precomp(pid(precomp)))
}

fn bad_renderer() -> SceneRenderer {
    SceneRenderer::new(Backend::Cpu).expect("cpu renderer")
}

fn render(scene: &Scene, frame: u64) -> Frame {
    bad_renderer()
        .render(scene, &AssetMap::new(), frame, rate(), RenderOptions::default())
        .expect("render")
        .frame
}

fn channel(path: PropertyPath, duration: Time) -> AnimationClip {
    let channel = AnimationChannel::new(
        path,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::scalar(0.0)),
            Keyframe::new(duration, AnimValue::scalar(1.0)),
        ],
    )
    .expect("opacity channel");
    let mut clip =
        AnimationClip::new(ClipId::new("fade").expect("clip id"), "Fade", duration).expect("clip");
    clip.add_channel(channel).expect("channel");
    clip
}

fn nested_scene() -> Scene {
    // inner: 8x8 definition with a full red dot.
    let mut inner = PrecompDefinition::new(8.0, 8.0, Color::TRANSPARENT).expect("inner");
    inner
        .add_node(fill_node("dot", Vec2::new(8.0, 8.0), red()))
        .expect("dot");

    // outer: 16x16 definition with inner at (2,2), a blue pixel at (0,0), and
    // a green rect overflowing the canvas from (12,12) to (20,20).
    let mut outer = PrecompDefinition::new(16.0, 16.0, Color::TRANSPARENT).expect("outer");
    let mut nested = instance("nested", "inner");
    nested.transform.position = Vec3::new(2.0, 2.0, 0.0);
    outer.add_node(nested).expect("nested");
    let mut origin = fill_node("origin", Vec2::new(2.0, 2.0), blue());
    origin.transform.position = Vec3::new(0.0, 0.0, 0.0);
    outer.add_node(origin).expect("origin");
    let mut overflow = fill_node("overflow", Vec2::new(8.0, 8.0), green());
    overflow.transform.position = Vec3::new(12.0, 12.0, 0.0);
    outer.add_node(overflow).expect("overflow");

    let mut scene = Scene::new(64.0, 64.0, black()).expect("scene");
    scene.add_precomp(pid("inner"), inner).expect("inner def");
    scene.add_precomp(pid("outer"), outer).expect("outer def");
    let mut hero = instance("hero", "outer");
    hero.transform.position = Vec3::new(10.0, 10.0, 0.0);
    hero.transform.scale = Vec3::new(2.0, 2.0, 1.0);
    scene.add_node(hero).expect("hero");
    scene
}

#[test]
fn nested_precomps_render_transformed_content_and_clip_overflow() {
    let scene = nested_scene();
    let frame = render(&scene, 0);
    // Blue origin 2x2 at definition (0,0), scaled 2 + position 10: 10..14.
    assert_eq!(frame.pixel(11, 11), Some([0, 0, 255, 255]));
    // Nested red dot 8x8 at definition (2,2), scaled 2 + position 10: 14..30.
    assert_eq!(frame.pixel(20, 20), Some([255, 0, 0, 255]));
    assert_eq!(frame.pixel(15, 15), Some([255, 0, 0, 255]));
    // Green overflow starts at definition (12,12) -> target 34..42 but is clipped.
    assert_eq!(frame.pixel(38, 38), Some([0, 255, 0, 255]));
    assert_eq!(frame.pixel(41, 41), Some([0, 255, 0, 255]));
    assert_eq!(frame.pixel(43, 43), Some([0, 0, 0, 255]));
    assert_eq!(frame.pixel(60, 60), Some([0, 0, 0, 255]));
    // Definition background is transparent by default (outside definitions stays black).
    assert_eq!(frame.pixel(9, 9), Some([0, 0, 0, 255]));
}

#[test]
fn precomp_definition_background_and_instance_transform_opacity_work() {
    let mut definition =
        PrecompDefinition::new(16.0, 16.0, Color::from_srgba8(0, 0, 255, 255)).expect("def");
    definition
        .add_node(fill_node("tile", Vec2::new(8.0, 8.0), red()))
        .expect("tile");
    let mut scene = Scene::new(64.0, 64.0, black()).expect("scene");
    scene.add_precomp(pid("card"), definition).expect("def");
    let mut hero = instance("hero", "card");
    hero.transform.position = Vec3::new(10.0, 10.0, 0.0);
    hero.opacity = 0.5;
    scene.add_node(hero).expect("hero");
    let frame = render(&scene, 0);
    // Red tile over blue background, whole composite at 0.5 opacity over black.
    let tile = frame.pixel(12, 12).expect("pixel");
    assert!((i16::from(tile[0]) - 188).abs() <= 2, "tile {tile:?}");
    assert!(tile[1] <= 2, "tile {tile:?}");
    assert!(tile[2] <= 2, "tile {tile:?}");
    let background = frame.pixel(22, 12).expect("pixel");
    assert!(background[0] <= 2, "background {background:?}");
    assert!(background[1] <= 2, "background {background:?}");
    assert!((i16::from(background[2]) - 188).abs() <= 2, "background {background:?}");
    // Clip keeps definition bounds: outside 10..26 stays black.
    assert_eq!(frame.pixel(30, 12), Some([0, 0, 0, 255]));
}

#[test]
fn instance_masks_effects_and_blend_modes_apply_to_composite() {
    let mut definition = PrecompDefinition::new(32.0, 32.0, Color::TRANSPARENT).expect("def");
    definition
        .add_node(fill_node("tile", Vec2::new(32.0, 32.0), red()))
        .expect("tile");

    let mut masked_scene = Scene::new(64.0, 64.0, black()).expect("scene");
    masked_scene
        .add_precomp(pid("card"), definition.clone())
        .expect("def");
    let mut masked = instance("hero", "card");
    masked.masks.push(Mask::new(
        MaskId::new("left").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 32.0,
            corner_radius: 0.0,
        },
    ));
    masked_scene.add_node(masked).expect("hero");
    let masked_frame = render(&masked_scene, 0);
    assert_eq!(masked_frame.pixel(8, 8), Some([255, 0, 0, 255]));
    assert_eq!(masked_frame.pixel(24, 8), Some([0, 0, 0, 255]));

    let mut effect_scene = Scene::new(64.0, 64.0, black()).expect("scene");
    effect_scene
        .add_precomp(pid("card"), definition.clone())
        .expect("def");
    let mut adjusted = instance("hero", "card");
    adjusted.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    effect_scene.add_node(adjusted).expect("hero");
    let adjusted_frame = render(&effect_scene, 0);
    let pixel = adjusted_frame.pixel(8, 8).expect("pixel");
    assert!(pixel[0] > 100 && pixel[0] < 200, "effect pixel {pixel:?}");

    let mut blend_scene = Scene::new(64.0, 64.0, black()).expect("scene");
    let mut base = fill_node("base", Vec2::new(32.0, 32.0), blue());
    base.transform.position = Vec3::new(0.0, 0.0, 0.0);
    blend_scene.add_node(base).expect("base");
    blend_scene
        .add_precomp(pid("card"), definition)
        .expect("def");
    let mut added = instance("hero", "card");
    added.blend_mode = BlendMode::Add;
    blend_scene.add_node(added).expect("hero");
    let blend_frame = render(&blend_scene, 0);
    // Add red over blue (linear) -> magenta.
    let pixel = blend_frame.pixel(8, 8).expect("pixel");
    assert!(pixel[0] > 200 && pixel[2] > 200 && pixel[1] < 10, "blend pixel {pixel:?}");
}

#[test]
fn precomp_time_offset_scale_and_remap_sample_definition_animations() {
    let mut definition = PrecompDefinition::new(16.0, 16.0, Color::TRANSPARENT).expect("def");
    definition
        .add_node(fill_node("tile", Vec2::new(16.0, 16.0), red()))
        .expect("tile");
    definition
        .attach_animation(&id("tile"), channel(PropertyPath::Opacity, time(1, 1)))
        .expect("animation");

    let rate_one = FrameRate::new(1, 1).expect("rate");
    let renderer = bad_renderer();
    let render_at = |scene: &Scene, frame: u64| {
        renderer
            .render(scene, &AssetMap::new(), frame, rate_one, RenderOptions::default())
            .expect("render")
            .frame
    };

    let mut scaled_scene = Scene::new(32.0, 32.0, black()).expect("scene");
    scaled_scene
        .add_precomp(pid("badge"), definition.clone())
        .expect("def");
    let mut scaled = instance("hero", "badge");
    if let NodeKind::Precomp {
        time_offset,
        time_scale,
        ..
    } = &mut scaled.kind
    {
        *time_offset = time(1, 1);
        *time_scale = time(1, 2);
    }
    scaled_scene.add_node(scaled).expect("hero");
    // frame 1 -> global 1s -> local (1-1)*1/2 = 0 -> opacity 0.
    assert_eq!(render_at(&scaled_scene, 1).pixel(4, 4), Some([0, 0, 0, 255]));
    // frame 2 -> global 2s -> local 1/2 -> opacity 1/2 -> sRGB ~188.
    let half = render_at(&scaled_scene, 2).pixel(4, 4).expect("pixel");
    assert!((i16::from(half[0]) - 188).abs() <= 2, "half {half:?}");
    // frame 3 -> global 3s -> local 1 -> opacity 1.
    assert_eq!(render_at(&scaled_scene, 3).pixel(4, 4), Some([255, 0, 0, 255]));

    let mut remap_scene = Scene::new(32.0, 32.0, black()).expect("scene");
    remap_scene
        .add_precomp(pid("badge"), definition)
        .expect("def");
    let mut remapped = instance("hero", "badge");
    if let NodeKind::Precomp { time_remap, .. } = &mut remapped.kind {
        *time_remap = Some(TimeRemap {
            keyframes: vec![
                TimeRemapKeyframe {
                    at: time(0, 1),
                    value: time(0, 1),
                },
                TimeRemapKeyframe {
                    at: time(2, 1),
                    value: time(1, 1),
                },
            ],
        });
    }
    remap_scene.add_node(remapped).expect("hero");
    // frame 1 -> raw local 1 -> remap midpoint 1/2 -> opacity 1/2.
    let half = render_at(&remap_scene, 1).pixel(4, 4).expect("pixel");
    assert!((i16::from(half[0]) - 188).abs() <= 2, "remap half {half:?}");
    // frame 3 -> raw local 3 clamps to last value 1 -> opacity 1.
    assert_eq!(render_at(&remap_scene, 3).pixel(4, 4), Some([255, 0, 0, 255]));
}

#[test]
fn precomp_cache_keys_dirty_bounds_and_determinism_stay_correct() {
    let scene = nested_scene();
    let renderer = SceneRenderer::with_cache_budget(Backend::Cpu, 0).expect("renderer");
    assert_eq!(renderer.backend(), Backend::Cpu);
    let first = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let second = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    assert_eq!(first.frame.pixels(), second.frame.pixels());

    // World bounds of the transformed 16x16 instance at (10,10) scale 2.
    let bounds = node_world_bounds(&scene, &id("hero"), 64, 64)
        .expect("bounds")
        .expect("some");
    assert_eq!(bounds.x, 10.0);
    assert_eq!(bounds.y, 10.0);
    assert_eq!(bounds.width, 32.0);
    assert_eq!(bounds.height, 32.0);
    // Dirty bounds include the 0.5 px analytic coverage fringe on each side
    // before the scale-2 instance transform: 9..43 -> 34x34.
    let dirty = dirty_rect_for_nodes(&scene, &[id("hero")], 64, 64)
        .expect("dirty")
        .expect("some");
    assert_eq!(dirty.x, 9.0);
    assert_eq!(dirty.y, 9.0);
    assert_eq!(dirty.width, 34.0);
    assert_eq!(dirty.height, 34.0);

    // Change the nested definition color; cache key changes and dirty render matches full render.
    let mut changed = scene.clone();
    changed
        .update_precomp(&pid("inner"), |definition| {
            definition.nodes.get_mut(&id("dot")).expect("dot").material.fill = Some(blue());
            Ok(())
        })
        .expect("update");
    assert_ne!(
        scene.content_hash_hex().expect("hash"),
        changed.content_hash_hex().expect("hash")
    );
    let renderer_cached = SceneRenderer::new(Backend::Cpu).expect("renderer");
    let before = renderer_cached
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let after_full = renderer_cached
        .render(&changed, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let states = HtmlStates::new();
    let after_dirty = renderer_cached
        .render_dirty(
            &changed,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
            &before.frame,
            dirty,
        )
        .expect("dirty render");
    assert_eq!(after_dirty.frame.pixels(), after_full.frame.pixels());
    assert_eq!(after_dirty.frame.pixel(20, 20), Some([0, 0, 255, 255]));
    assert_eq!(after_dirty.frame.pixel(11, 11), Some([0, 0, 255, 255]));
}

#[test]
fn evaluate_reports_precomp_info_and_html_export_uses_raster_fallback() {
    let scene = nested_scene();
    let renderer = bad_renderer();
    let evaluated = renderer
        .evaluate_node_at_frame(&scene, &id("hero"), Some((0, FrameRate::new(2, 1).expect("rate"))))
        .expect("evaluate")
        .expect("node");
    assert_eq!(evaluated.local_bounds.width, 16.0);
    assert_eq!(evaluated.local_bounds.height, 16.0);
    assert_eq!(
        evaluated.precomp,
        Some(PrecompEvaluation {
            precomp: pid("outer"),
            width: 16.0,
            height: 16.0,
            local_time: Some(Time::ZERO),
        })
    );
    assert!(evaluated.world_bounds.is_some());

    let states = HtmlStates::new();
    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("html frame export");
    assert!(export.html.contains("data-node-id=\"hero\""));
    assert!(export.report.node_parity.iter().any(|node| {
        node.node == "hero" && node.kind == "precomp" && node.parity == HtmlParity::RasterFallback
    }));
    let static_html = scene_to_html(&scene).expect("static html export");
    assert!(static_html.contains("data-unsupported=\"precomp\""));
}


struct BlueTintHost {
    calls: RefCell<Vec<(NodeId, usize)>>,
}

impl PluginEffectHost for BlueTintHost {
    fn apply(
        &self,
        _effect: &LayerPluginEffect,
        context: &PluginEffectContext,
        frame: &Frame,
    ) -> RenderResult<Frame> {
        self.calls
            .borrow_mut()
            .push((context.node.clone(), context.effect_index));
        let mut output = frame.clone();
        for pixel in output.pixels_mut().chunks_exact_mut(4) {
            if pixel[3] > 0 {
                pixel[0] = 0;
                pixel[1] = 0;
                pixel[2] = 255;
            }
        }
        Ok(output)
    }
}

#[test]
fn plugin_effects_on_instance_and_definition_groups_use_scoped_host_keys() {
    let mut definition = PrecompDefinition::new(16.0, 16.0, Color::TRANSPARENT).expect("def");
    let mut group = Node::group(id("stage"));
    group.plugin_effects.push(PluginEffect {
        plugin: "test.blue".to_owned(),
        params: json!({}),
        enabled: true,
        padding: 0.0,
    });
    definition.add_node(group).expect("group");
    let mut dot = fill_node("dot", Vec2::new(16.0, 16.0), red());
    dot.parent = Some(id("stage"));
    definition.add_node(dot).expect("dot");
    let mut scene = Scene::new(64.0, 64.0, black()).expect("scene");
    scene.add_precomp(pid("card"), definition).expect("def");
    let mut hero = instance("hero", "card");
    hero.plugin_effects.push(PluginEffect {
        plugin: "test.blue".to_owned(),
        params: json!({}),
        enabled: true,
        padding: 0.0,
    });
    scene.add_node(hero).expect("hero");
    assert!(ninocut_engine::scene_has_enabled_plugin_effects(&scene));
    let host = BlueTintHost {
        calls: RefCell::new(Vec::new()),
    };
    let rendered = bad_renderer()
        .render_with_plugins(
            &scene,
            &AssetMap::new(),
            0,
            rate(),
            RenderOptions::default(),
            Some(&host),
        )
        .expect("render with plugin host");
    assert_eq!(rendered.frame.pixel(8, 8), Some([0, 0, 255, 255]));
    let calls = host.calls.borrow();
    assert!(calls.contains(&(id("hero"), 0)), "host calls {calls:?}");
    assert!(
        calls.contains(&(id("hero:stage"), 0)),
        "definition group plugin effect must use scoped node id: {calls:?}"
    );
}

fn assert_frames_close(cpu: &Frame, gpu: &Frame, tolerance: u8) {
    assert_eq!(cpu.width(), gpu.width());
    assert_eq!(cpu.height(), gpu.height());
    for y in 0..cpu.height() {
        for x in 0..cpu.width() {
            let expected = cpu.pixel(x, y).expect("cpu pixel");
            let actual = gpu.pixel(x, y).expect("gpu pixel");
            for channel in 0..4 {
                let difference = expected[channel].abs_diff(actual[channel]);
                assert!(
                    difference <= tolerance,
                    "GPU/CPU difference {difference} > {tolerance} at ({x},{y}): cpu {expected:?} gpu {actual:?}"
                );
            }
        }
    }
}

#[test]
fn gpu_precomp_matches_cpu_reference() {
    let cpu = SceneRenderer::new(Backend::Cpu).expect("cpu");
    let gpu = match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => renderer,
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU precomp parity test: {error}");
            return;
        }
    };

    // Scaled nested scene: solid interior pixels and clipped overflow must
    // match exactly across backends (edge antialias coverage may differ on the
    // existing GPU SDF path for scaled shapes).
    let scene = nested_scene();
    let cpu_scaled = cpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("cpu render");
    let gpu_scaled = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("gpu render");
    assert_eq!(gpu_scaled.backend, Backend::Gpu);
    assert!(
        !gpu_scaled
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "GPU fallback warning: {:?}",
        gpu_scaled.warnings
    );
    for (x, y) in [(11, 11), (20, 20), (38, 38), (43, 43), (60, 60)] {
        assert_eq!(
            cpu_scaled.frame.pixel(x, y),
            gpu_scaled.frame.pixel(x, y),
            "scaled pixel ({x},{y})"
        );
    }

    // Scale-1 parity scene with definition background, nested content,
    // instance opacity, ColorAdjust effect, and mask.
    let mut definition =
        PrecompDefinition::new(24.0, 24.0, Color::from_srgba8(0, 0, 255, 255)).expect("def");
    definition
        .add_node(fill_node("tile", Vec2::new(12.0, 12.0), red()))
        .expect("tile");
    let mut scene = Scene::new(64.0, 64.0, black()).expect("scene");
    scene.add_precomp(pid("card"), definition).expect("def");
    let mut hero = instance("hero", "card");
    hero.transform.position = Vec3::new(8.0, 8.0, 0.0);
    hero.opacity = 0.5;
    hero.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    hero.masks.push(Mask::new(
        MaskId::new("left").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 12.0,
            height: 24.0,
            corner_radius: 0.0,
        },
    ));
    scene.add_node(hero).expect("hero");
    let cpu_frame = cpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("cpu render");
    let gpu_frame = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("gpu render");
    assert_eq!(gpu_frame.backend, Backend::Gpu);
    assert!(
        !gpu_frame
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "GPU fallback warning: {:?}",
        gpu_frame.warnings
    );
    assert_frames_close(&cpu_frame.frame, &gpu_frame.frame, 8);
}
