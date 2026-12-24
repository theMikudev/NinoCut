//! M38 native motion blur engine coverage: defaults/bypass parity, hand-checked
//! linear temporal accumulation for motion and opacity, per-node opt-out,
//! precomposition propagation, cache invalidation, dirty-render fallback,
//! deterministic shutter/sample changes, and CPU/GPU parity.

use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{Color, FrameRate, NodeId, PrecompId, Rect, Time, Vec2, Vec3};
use ninocut_engine::{
    resolve_motion_blur, AssetMap, HtmlFrameExportOptions, HtmlParity, HtmlStates,
    MotionBlurOverride, RenderOptions, SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{MotionBlurSettings, Node, NodeKind, PrecompDefinition, Scene};

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn pid(value: &str) -> PrecompId {
    PrecompId::new(value).expect("precomp id")
}

fn rate() -> FrameRate {
    FrameRate::new(2, 1).expect("2 fps")
}

fn red() -> Color {
    Color::from_srgba8(255, 0, 0, 255)
}

fn green() -> Color {
    Color::from_srgba8(0, 255, 0, 255)
}

fn black() -> Color {
    Color::BLACK
}

fn settings(enabled: bool, shutter_angle_degrees: f32, samples: u32) -> MotionBlurSettings {
    MotionBlurSettings {
        enabled,
        shutter_angle_degrees,
        samples,
    }
}

fn position_channel(start_x: f32, end_x: f32, y: f32, end_time: Time) -> AnimationClip {
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(start_x, y, 0.0))),
            Keyframe::new(end_time, AnimValue::vec3(Vec3::new(end_x, y, 0.0))),
        ],
    )
    .expect("position channel");
    let mut clip = AnimationClip::new(ClipId::new("move").expect("clip id"), "move", end_time)
        .expect("clip");
    clip.add_channel(channel).expect("channel");
    clip
}

fn add_moving_rect(scene: &mut Scene, node_id: &str, color: Color, y: f32, motion_blur: Option<bool>) {
    let mut node = Node::rect(id(node_id), Vec2::new(4.0, 4.0));
    node.transform.position = Vec3::new(0.0, y, 0.0);
    node.material.fill = Some(color);
    node.motion_blur = motion_blur;
    scene.add_node(node).expect("add node");
    let end_time = Time::new(1, 1).expect("1s");
    let clip = position_channel(0.0, 12.0, y, end_time);
    scene.attach_animation(&id(node_id), clip).expect("animation");
}

fn moving_scene(motion_blur: Option<MotionBlurSettings>) -> Scene {
    let mut scene = Scene::new(16.0, 4.0, black()).expect("scene");
    add_moving_rect(&mut scene, "mover", red(), 0.0, None);
    scene.set_motion_blur(motion_blur).expect("motion blur");
    scene
}

fn opacity_scene() -> Scene {
    let mut scene = Scene::new(4.0, 4.0, black()).expect("scene");
    let mut node = Node::rect(id("fade"), Vec2::new(4.0, 4.0));
    node.material.fill = Some(red());
    scene.add_node(node).expect("add node");
    let duration = Time::new(1, 1).expect("1s");
    let channel = AnimationChannel::new(
        PropertyPath::Opacity,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::scalar(0.0)),
            Keyframe::new(Time::new(1, 2).expect("half"), AnimValue::scalar(1.0)),
            Keyframe::new(duration, AnimValue::scalar(0.0)),
        ],
    )
    .expect("opacity channel");
    let mut clip = AnimationClip::new(ClipId::new("fade").expect("clip id"), "fade", duration)
        .expect("clip");
    clip.add_channel(channel).expect("channel");
    scene.attach_animation(&id("fade"), clip).expect("animation");
    scene
}

fn options(motion_blur: Option<MotionBlurOverride>) -> RenderOptions {
    RenderOptions {
        width: None,
        height: None,
        backend: Backend::Cpu,
        motion_blur,
    }
}

fn render_cpu(scene: &Scene, frame: u64, options: RenderOptions) -> ninocut_engine::RenderedFrame {
    SceneRenderer::new(Backend::Cpu)
        .expect("cpu renderer")
        .render(scene, &AssetMap::new(), frame, rate(), options)
        .expect("render")
}

fn frame(scene: &Scene, frame_index: u64, options: RenderOptions) -> Frame {
    render_cpu(scene, frame_index, options).frame
}

fn assert_pixel_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8, label: &str) {
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "{label} channel {channel}: actual {actual:?}, expected {expected:?} (tolerance {tolerance})"
        );
    }
}

fn assert_frames_near(left: &Frame, right: &Frame, tolerance: u8, label: &str) {
    assert_eq!(left.width(), right.width(), "{label} width");
    assert_eq!(left.height(), right.height(), "{label} height");
    for y in 0..left.height() {
        for x in 0..left.width() {
            let a = left.pixel(x, y).expect("pixel a");
            let b = right.pixel(x, y).expect("pixel b");
            assert_pixel_near(a, b, tolerance, &format!("{label} pixel ({x},{y})"));
        }
    }
}

#[test]
fn disabled_and_non_active_motion_blur_is_byte_identical() {
    let base_scene = moving_scene(None);
    let base = frame(&base_scene, 1, options(None));

    for scene in [
        moving_scene(Some(settings(false, 180.0, 8))),
        moving_scene(Some(settings(true, 180.0, 1))),
        moving_scene(Some(settings(true, 0.0, 8))),
    ] {
        let rendered = frame(&scene, 1, options(None));
        assert_eq!(rendered.pixels(), base.pixels());
    }

    // CLI/render overrides that leave motion blur inactive also bypass.
    for override_value in [
        MotionBlurOverride {
            enabled: Some(false),
            shutter_angle_degrees: None,
            samples: None,
        },
        MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: None,
            samples: Some(1),
        },
        MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: Some(0.0),
            samples: Some(8),
        },
    ] {
        let rendered = frame(&base_scene, 1, options(Some(override_value)));
        assert_eq!(rendered.pixels(), base.pixels());
    }

    // Scene enabled -> render override disabled is byte-identical to disabled.
    let enabled = moving_scene(Some(settings(true, 180.0, 4)));
    let disabled_override = frame(
        &enabled,
        1,
        options(Some(MotionBlurOverride {
            enabled: Some(false),
            shutter_angle_degrees: None,
            samples: None,
        })),
    );
    assert_eq!(disabled_override.pixels(), base.pixels());
}

#[test]
fn moving_rect_motion_blur_matches_hand_checked_linear_average() {
    let sharp = frame(&moving_scene(None), 1, options(None));
    // Frame 1 at 2 fps centers at t=0.5s -> rect x=[6,10]. Sharp edges have no
    // coverage at pixels 5 and 10.
    assert_eq!(sharp.pixel(5, 1), Some([0, 0, 0, 255]));
    assert_eq!(sharp.pixel(6, 1), Some([255, 0, 0, 255]));
    assert_eq!(sharp.pixel(9, 1), Some([255, 0, 0, 255]));
    assert_eq!(sharp.pixel(10, 1), Some([0, 0, 0, 255]));

    let blurred = frame(
        &moving_scene(Some(settings(true, 180.0, 2))),
        1,
        options(None),
    );
    // Shutter 180 at N=2 samples times 7/16s and 9/16s -> x=[5.25,9.25] and
    // x=[6.75,10.75]; equal-weight linear coverage per pixel at row 1:
    // 5:0.375, 6:0.625, 7:1.0, 8:1.0, 9:0.625, 10:0.375.
    let expected = [
        (5u32, 0.375f32),
        (6, 0.625),
        (7, 1.0),
        (8, 1.0),
        (9, 0.625),
        (10, 0.375),
    ];
    for (x, coverage) in expected {
        let expected_srgb = Color::new(coverage, 0.0, 0.0, 1.0).to_srgba8();
        let actual = blurred.pixel(x, 1).expect("blurred pixel");
        assert_pixel_near(actual, expected_srgb, 3, &format!("blurred x={x}"));
        if x == 5 || x == 10 {
            assert!(actual[0] > 0 && actual[0] < 255, "intermediate trail pixel {actual:?}");
        }
    }
    assert_eq!(blurred.pixel(4, 1), Some([0, 0, 0, 255]));
    assert_eq!(blurred.pixel(11, 1), Some([0, 0, 0, 255]));
    assert_ne!(blurred.pixels(), sharp.pixels());
}

#[test]
fn animated_opacity_motion_blur_averages_linear_alpha() {
    let sharp = frame(&opacity_scene(), 1, options(None));
    assert_eq!(sharp.pixel(2, 2), Some([255, 0, 0, 255]));

    let blurred = frame(
        &opacity_scene(),
        1,
        options(Some(MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: Some(180.0),
            samples: Some(2),
        })),
    );
    // Triangle opacity 0->1 at 0.5s->0 is 0.875 at both 7/16s and 9/16s.
    let expected = Color::new(0.875, 0.0, 0.0, 1.0).to_srgba8();
    let actual = blurred.pixel(2, 2).expect("blurred pixel");
    assert_pixel_near(actual, expected, 2, "opacity average");
    assert!(actual[0] < 250, "opacity blur must differ from sharp peak: {actual:?}");
}

#[test]
fn shutter_angle_and_samples_change_trail_deterministically() {
    let scene_180_2 = moving_scene(Some(settings(true, 180.0, 2)));
    let scene_180_4 = moving_scene(Some(settings(true, 180.0, 4)));
    let scene_360_4 = moving_scene(Some(settings(true, 360.0, 4)));

    let a = frame(&scene_180_2, 1, options(None));
    let b = frame(&scene_180_4, 1, options(None));
    let c = frame(&scene_360_4, 1, options(None));
    assert_ne!(a.pixels(), b.pixels());
    assert_ne!(b.pixels(), c.pixels());

    // Full 360-degree shutter reaches pixel 3 and 12; 180-degree does not.
    assert_eq!(b.pixel(3, 1), Some([0, 0, 0, 255]));
    assert_eq!(b.pixel(12, 1), Some([0, 0, 0, 255]));
    assert!(c.pixel(3, 1).expect("pixel")[0] > 0);
    assert!(c.pixel(12, 1).expect("pixel")[0] > 0);

    // Repeated renders, fresh renderer and cleared cache are deterministic.
    let renderer = SceneRenderer::new(Backend::Cpu).expect("cpu");
    let first = renderer
        .render(&scene_180_4, &AssetMap::new(), 1, rate(), options(None))
        .expect("render")
        .frame;
    renderer.clear_cache();
    let second = renderer
        .render(&scene_180_4, &AssetMap::new(), 1, rate(), options(None))
        .expect("render")
        .frame;
    assert_eq!(first.pixels(), second.pixels());
    assert_eq!(first.pixels(), b.pixels());
}

#[test]
fn per_node_opt_out_holds_node_animation_at_frame_center() {
    let mut scene = Scene::new(16.0, 8.0, black()).expect("scene");
    add_moving_rect(&mut scene, "moving", red(), 0.0, None);
    add_moving_rect(&mut scene, "held", green(), 4.0, Some(false));
    scene
        .set_motion_blur(Some(settings(true, 180.0, 2)))
        .expect("motion blur");

    let blurred = frame(&scene, 1, options(None));
    let sharp_scene = {
        let mut copy = scene.clone();
        copy.set_motion_blur(None).expect("clear");
        copy
    };
    let sharp = frame(&sharp_scene, 1, options(None));

    // Moving row accumulates trail.
    assert_ne!(blurred.pixel(5, 1), sharp.pixel(5, 1));
    assert!(blurred.pixel(5, 1).expect("pixel")[0] > 0);
    // Held row stays at center x=[6,10]: sharp green block, no trail at 5/10.
    assert_eq!(blurred.pixel(5, 5), Some([0, 0, 0, 255]));
    assert_eq!(blurred.pixel(10, 5), Some([0, 0, 0, 255]));
    assert_eq!(blurred.pixel(6, 5), Some([0, 255, 0, 255]));
    for x in 0..16 {
        assert_eq!(
            blurred.pixel(x, 5),
            sharp.pixel(x, 5),
            "held node pixel x={x} must match frame-center evaluation"
        );
    }

    // node.motion_blur = true inherits scene disabled (never enables blur).
    let mut scene_true = Scene::new(16.0, 4.0, black()).expect("scene");
    add_moving_rect(&mut scene_true, "mover", red(), 0.0, Some(true));
    let with_true = frame(&scene_true, 1, options(None));
    let plain = frame(&moving_scene(None), 1, options(None));
    assert_eq!(with_true.pixels(), plain.pixels());
}

#[test]
fn precomp_motion_blur_and_inner_node_opt_out() {
    fn precomp_scene(held: bool) -> Scene {
        let mut definition =
            PrecompDefinition::new(16.0, 4.0, Color::TRANSPARENT).expect("definition");
        let mut node = Node::rect(id("inner"), Vec2::new(4.0, 4.0));
        node.material.fill = Some(red());
        if held {
            node.motion_blur = Some(false);
        }
        definition.add_node(node).expect("inner");
        let end_time = Time::new(1, 1).expect("1s");
        definition
            .attach_animation(&id("inner"), position_channel(0.0, 12.0, 0.0, end_time))
            .expect("animation");
        let mut scene = Scene::new(16.0, 4.0, black()).expect("scene");
        scene.add_precomp(pid("card"), definition).expect("precomp");
        let hero = Node::new(id("hero"), NodeKind::precomp(pid("card")));
        scene.add_node(hero).expect("hero");
        scene
    }

    let sharp_scene = precomp_scene(false);
    let sharp = frame(&sharp_scene, 1, options(None));
    let blurred = frame(
        &precomp_scene(false),
        1,
        options(Some(MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: Some(180.0),
            samples: Some(2),
        })),
    );
    assert_ne!(blurred.pixel(5, 1), sharp.pixel(5, 1));
    assert!(blurred.pixel(5, 1).expect("pixel")[0] > 0);

    let held = frame(
        &precomp_scene(true),
        1,
        options(Some(MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: Some(180.0),
            samples: Some(2),
        })),
    );
    assert_eq!(held.pixels(), sharp.pixels());
}

#[test]
fn cache_invalidation_and_dirty_render_with_motion_blur() {
    let scene = moving_scene(None);
    let renderer = SceneRenderer::new(Backend::Cpu).expect("cpu");
    let sharp = renderer
        .render(&scene, &AssetMap::new(), 1, rate(), options(None))
        .expect("sharp")
        .frame;
    let blur2 = options(Some(MotionBlurOverride {
        enabled: Some(true),
        shutter_angle_degrees: Some(180.0),
        samples: Some(2),
    }));
    let blurred = renderer
        .render(&scene, &AssetMap::new(), 1, rate(), blur2)
        .expect("blurred")
        .frame;
    assert_ne!(blurred.pixels(), sharp.pixels());

    // Same scene with a different effective override must not serve stale frames.
    let sharp_again = renderer
        .render(&scene, &AssetMap::new(), 1, rate(), options(None))
        .expect("sharp again")
        .frame;
    assert_eq!(sharp_again.pixels(), sharp.pixels());
    let blur4 = options(Some(MotionBlurOverride {
        enabled: Some(true),
        shutter_angle_degrees: Some(180.0),
        samples: Some(4),
    }));
    let blurred4 = renderer
        .render(&scene, &AssetMap::new(), 1, rate(), blur4)
        .expect("blur4")
        .frame;
    assert_ne!(blurred4.pixels(), blurred.pixels());
    let sharp_final = renderer
        .render(
            &scene,
            &AssetMap::new(),
            1,
            rate(),
            options(Some(MotionBlurOverride {
                enabled: Some(false),
                shutter_angle_degrees: None,
                samples: None,
            })),
        )
        .expect("sharp final")
        .frame;
    assert_eq!(sharp_final.pixels(), sharp.pixels());

    // Dirty render cannot reuse the non-blurred previous frame while blur is active.
    let blur_scene = moving_scene(Some(settings(true, 180.0, 2)));
    let dirty_renderer = SceneRenderer::new(Backend::Cpu).expect("cpu");
    let full_blurred = dirty_renderer
        .render(&blur_scene, &AssetMap::new(), 1, rate(), options(None))
        .expect("full blurred")
        .frame;
    let dirty = dirty_renderer
        .render_dirty(
            &blur_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            1,
            rate(),
            options(None),
            &sharp,
            Rect::new(0.0, 0.0, 4.0, 4.0),
        )
        .expect("dirty");
    assert_eq!(dirty.frame.pixels(), full_blurred.pixels());
    assert!(
        dirty
            .warnings
            .iter()
            .any(|warning| warning.code == "partial_render_fallback"
                && warning.message.contains("motion blur")),
        "dirty motion blur must report partial_render_fallback: {:?}",
        dirty.warnings
    );

    // Resolver precedence: override > scene > default.
    let disable = resolve_motion_blur(
        &blur_scene,
        Some(MotionBlurOverride {
            enabled: Some(false),
            shutter_angle_degrees: Some(240.0),
            samples: Some(6),
        }),
    )
    .expect("resolve");
    assert_eq!(disable, settings(false, 240.0, 6));
    let inherit = resolve_motion_blur(&blur_scene, None).expect("resolve");
    assert_eq!(inherit, settings(true, 180.0, 2));
    let defaults = resolve_motion_blur(&moving_scene(None), None).expect("resolve");
    assert_eq!(defaults, MotionBlurSettings::default());
    assert!(resolve_motion_blur(
        &moving_scene(None),
        Some(MotionBlurOverride {
            enabled: Some(true),
            shutter_angle_degrees: Some(361.0),
            samples: None,
        })
    )
    .is_err());
}

#[test]
fn static_scene_with_motion_blur_is_unaffected_on_cpu() {
    let mut scene = Scene::new(8.0, 8.0, black()).expect("scene");
    let mut node = Node::rect(id("box"), Vec2::new(4.0, 4.0));
    node.transform.position = Vec3::new(2.0, 2.0, 0.0);
    node.material.fill = Some(green());
    scene.add_node(node).expect("node");
    let sharp = frame(&scene, 3, options(None));
    scene
        .set_motion_blur(Some(settings(true, 360.0, 8)))
        .expect("motion blur");
    let blurred = frame(&scene, 3, options(None));
    assert_eq!(blurred.pixels(), sharp.pixels());
}

#[test]
fn html_frame_export_reports_motion_blur_warning_and_unsupported_parity() {
    let renderer = SceneRenderer::new(Backend::Cpu).expect("cpu renderer");
    let scene = moving_scene(Some(settings(true, 180.0, 4)));
    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(1, rate()),
        )
        .expect("export with motion blur");
    assert!(
        export.report.warnings.iter().any(|warning| {
            warning.code == "motion_blur_html_export_unsupported"
                && warning.message.contains("motion blur")
        }),
        "active scene motion blur must emit an honest warning: {:?}",
        export.report.warnings
    );
    let mover = export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "mover")
        .expect("mover parity");
    assert_eq!(mover.parity, HtmlParity::Unsupported);
    assert!(mover
        .features
        .iter()
        .any(|feature| feature.feature == "motion_blur"
            && feature.parity == HtmlParity::Unsupported));
    assert!(export.html.contains("motion_blur_html_export_unsupported"));
    assert!(export.html.contains("\"feature\":\"motion_blur\""));
    assert_eq!(export.report.parity.unsupported, 1);

    // Without active motion blur the same scene keeps its exact semantic rect
    // parity and emits no motion blur warning.
    let sharp_scene = moving_scene(None);
    let sharp = renderer
        .export_html_frame(
            &sharp_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(1, rate()),
        )
        .expect("export without motion blur");
    assert!(!sharp
        .report
        .warnings
        .iter()
        .any(|warning| warning.code == "motion_blur_html_export_unsupported"));
    let sharp_mover = sharp
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "mover")
        .expect("sharp mover parity");
    assert_eq!(sharp_mover.parity, HtmlParity::Exact);
    assert!(sharp_mover
        .features
        .iter()
        .all(|feature| feature.feature != "motion_blur"));
}

#[test]
fn gpu_motion_blur_matches_cpu_within_existing_tolerance() {
    let scene = moving_scene(Some(settings(true, 180.0, 4)));
    let cpu = SceneRenderer::new(Backend::Cpu).expect("cpu");
    let cpu_frame = cpu
        .render(&scene, &AssetMap::new(), 1, rate(), options(None))
        .expect("cpu render")
        .frame;

    let gpu_renderer = match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => renderer,
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping M38 motion blur parity check: {error}");
            return;
        }
    };
    let rendered = gpu_renderer
        .render(&scene, &AssetMap::new(), 1, rate(), options(None))
        .expect("gpu render");
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "GPU motion blur must not silently fall back: {:?}",
        rendered.warnings
    );
    assert_eq!(rendered.backend, Backend::Gpu);
    assert_frames_near(&rendered.frame, &cpu_frame, 10, "motion blur CPU/GPU");

    // GPU disabled path also matches CPU within tolerance.
    let disabled_override = Some(MotionBlurOverride {
        enabled: Some(false),
        shutter_angle_degrees: None,
        samples: None,
    });
    let gpu_sharp = gpu_renderer
        .render(&scene, &AssetMap::new(), 1, rate(), options(disabled_override))
        .expect("gpu sharp");
    let cpu_sharp = frame(&scene, 1, options(disabled_override));
    assert_frames_near(&gpu_sharp.frame, &cpu_sharp, 10, "motion blur disabled CPU/GPU");
}
