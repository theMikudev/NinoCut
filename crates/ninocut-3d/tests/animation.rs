use std::f32::consts::FRAC_PI_8;
use std::f32::consts::FRAC_PI_4;

use ninocut_3d::{
    Aabb, Animation, AnimationChannel, AnimationErrorCode, AnimationInterpolation, AnimationOutput,
    AnimationPlayback, AnimationProperty, AnimationSampler, Lighting, LocalTransform, Material,
    Mesh, Node, Primitive, PrimitiveMode, Quat, Scene, Scene3D, Vec3, ViewCamera,
    animation_duration, apply_animation, render_animated_frame,
};
use ninocut_core::{Color, FrameRate, Time};

fn time(numerator: i64, denominator: i64) -> Time {
    Time::new(numerator, denominator).expect("valid rational time")
}

fn empty_node(transform: LocalTransform, mesh: Option<usize>) -> Node {
    Node {
        name: None,
        parent: None,
        children: Vec::new(),
        local_transform: transform,
        mesh,
        skin: None,
        camera: None,
        light: None,
        weights: None,
    }
}

fn two_node_scene() -> Scene3D {
    let mut root = empty_node(LocalTransform::default(), None);
    root.children = vec![1];
    let mut child = empty_node(LocalTransform::default(), None);
    child.parent = Some(0);
    Scene3D {
        nodes: vec![root, child],
        scenes: vec![Scene {
            name: None,
            nodes: vec![0],
        }],
        default_scene: Some(0),
        ..Scene3D::default()
    }
}

fn rotation_sampler(interpolation: AnimationInterpolation) -> AnimationSampler {
    AnimationSampler {
        input: vec![0.0, 1.0],
        output: AnimationOutput::Rotations {
            values: vec![
                Quat::IDENTITY,
                Quat::new(0.0, 0.0, FRAC_PI_4.sin(), FRAC_PI_4.cos()),
            ],
        },
        interpolation,
    }
}

fn rotation_animation(interpolation: AnimationInterpolation) -> Animation {
    Animation {
        name: Some("rotate".to_string()),
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Rotation,
            sampler: 0,
        }],
        samplers: vec![rotation_sampler(interpolation)],
    }
}

fn translation_animation(interpolation: AnimationInterpolation) -> Animation {
    Animation {
        name: Some("translate".to_string()),
        channels: vec![AnimationChannel {
            node: 1,
            property: AnimationProperty::Translation,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Translations {
                values: vec![Vec3::ZERO, Vec3::new(4.0, 0.0, 0.0)],
            },
            interpolation,
        }],
    }
}

fn local_rotation(scene: &Scene3D, node: usize) -> Quat {
    scene.nodes[node]
        .local_transform
        .to_trs()
        .expect("TRS transform")
        .rotation
}

fn rotation_difference(a: Quat, b: Quat) -> f32 {
    let dot = a.dot(b).abs().clamp(-1.0, 1.0);
    2.0 * dot.acos()
}

#[test]
fn linear_rotation_is_sampled_at_rational_times() {
    let mut scene = two_node_scene();
    scene.animations = vec![rotation_animation(AnimationInterpolation::Linear)];

    let start = apply_animation(&scene, 0, time(0, 1)).expect("sample start");
    assert!(rotation_difference(local_rotation(&start, 0), Quat::IDENTITY) < 1.0e-5);

    let middle = apply_animation(&scene, 0, time(1, 2)).expect("sample middle");
    let expected = Quat::new(0.0, 0.0, FRAC_PI_8.sin(), FRAC_PI_8.cos());
    assert!(
        rotation_difference(local_rotation(&middle, 0), expected) < 1.0e-4,
        "halfway rotation should be 45 degrees"
    );

    let end = apply_animation(&scene, 0, time(1, 1)).expect("sample end");
    assert!(
        rotation_difference(
            local_rotation(&end, 0),
            Quat::new(0.0, 0.0, FRAC_PI_4.sin(), FRAC_PI_4.cos())
        ) < 1.0e-5
    );

    let before = apply_animation(&scene, 0, time(-1, 1)).expect("clamp before");
    assert!(rotation_difference(local_rotation(&before, 0), Quat::IDENTITY) < 1.0e-5);
    let after = apply_animation(&scene, 0, time(4, 1)).expect("clamp after");
    assert!(rotation_difference(local_rotation(&after, 0), local_rotation(&end, 0)) < 1.0e-5);
}

#[test]
fn step_interpolation_holds_the_previous_keyframe() {
    let mut scene = two_node_scene();
    scene.animations = vec![rotation_animation(AnimationInterpolation::Step)];
    let middle = apply_animation(&scene, 0, time(1, 2)).expect("sample middle");
    assert!(rotation_difference(local_rotation(&middle, 0), Quat::IDENTITY) < 1.0e-6);
    let end = apply_animation(&scene, 0, time(1, 1)).expect("sample end");
    assert!(rotation_difference(local_rotation(&end, 0), Quat::IDENTITY) > 0.1);
}

#[test]
fn cubic_spline_uses_tangents_and_values() {
    let mut scene = two_node_scene();
    scene.animations = vec![Animation {
        name: Some("cubic".to_string()),
        channels: vec![AnimationChannel {
            node: 1,
            property: AnimationProperty::Translation,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Translations {
                values: vec![
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Vec3::new(0.0, 0.0, 2.0),
                    Vec3::new(0.0, 0.0, 2.0),
                    Vec3::new(2.0, 0.0, 0.0),
                    Vec3::ZERO,
                ],
            },
            interpolation: AnimationInterpolation::CubicSpline,
        }],
    }];

    let middle = apply_animation(&scene, 0, time(1, 2)).expect("sample middle");
    let translation = middle.nodes[1].local_transform.to_trs().expect("TRS").translation;
    assert!((translation.x - 1.0).abs() < 1.0e-5, "got {translation:?}");
    assert!(translation.y.abs() < 1.0e-6);
    assert!(translation.z.abs() < 1.0e-5, "in/out tangents cancel: {translation:?}");

    let start = apply_animation(&scene, 0, time(0, 1)).expect("sample start");
    assert!(start.nodes[1]
        .local_transform
        .to_trs()
        .expect("TRS")
        .translation
        .to_array()
        .iter()
        .all(|value| value.abs() < 1.0e-6));
}

#[test]
fn morph_weights_are_sampled_linearly() {
    let mut scene = two_node_scene();
    scene.nodes[0].weights = Some(vec![0.0]);
    scene.animations = vec![Animation {
        name: Some("weights".to_string()),
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Weights,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Weights {
                values: vec![0.0, 1.0],
                values_per_keyframe: 1,
            },
            interpolation: AnimationInterpolation::Linear,
        }],
    }];
    let sampled = apply_animation(&scene, 0, time(1, 4)).expect("sample weights");
    assert_eq!(sampled.nodes[0].weights.as_deref(), Some(&[0.25f32][..]));
}

#[test]
fn looping_is_explicit_and_wraps_the_time() {
    let mut scene = two_node_scene();
    scene.animations = vec![translation_animation(AnimationInterpolation::Linear)];
    let half = apply_animation(&scene, 0, time(1, 2)).expect("sample half");
    let looped = ninocut_3d::apply_playback(
        &scene,
        &AnimationPlayback::new(0, time(3, 2)).with_looping(true),
    )
    .expect("sample looped");
    let half_translation = half.nodes[1]
        .local_transform
        .to_trs()
        .expect("TRS")
        .translation;
    let looped_translation = looped.nodes[1]
        .local_transform
        .to_trs()
        .expect("TRS")
        .translation;
    assert!((half_translation.x - 2.0).abs() < 1.0e-5);
    assert!((looped_translation.x - half_translation.x).abs() < 1.0e-5);

    let unlooped = apply_animation(&scene, 0, time(3, 2)).expect("sample unlooped");
    assert!((unlooped.nodes[1]
        .local_transform
        .to_trs()
        .expect("TRS")
        .translation
        .x
        - 4.0)
        .abs()
        < 1.0e-5);
}

#[test]
fn frame_based_playback_uses_a_rational_frame_rate() {
    let mut scene = two_node_scene();
    scene.animations = vec![translation_animation(AnimationInterpolation::Linear)];
    let rate = FrameRate::new(2, 1).expect("frame rate");
    let playback = AnimationPlayback::from_frame(0, 1, rate);
    let sampled = ninocut_3d::apply_playback(&scene, &playback).expect("sample frame");
    assert_eq!(sampled.nodes[1].local_transform.to_trs().expect("TRS").translation.x, 2.0);
}

#[test]
fn two_node_hierarchy_composes_animated_transforms() {
    let mut scene = two_node_scene();
    scene.nodes[1].local_transform = LocalTransform::Trs(ninocut_3d::Trs {
        translation: Vec3::new(1.0, 0.0, 0.0),
        ..ninocut_3d::Trs::identity()
    });
    scene.animations = vec![Animation {
        name: Some("two bones".to_string()),
        channels: vec![
            AnimationChannel {
                node: 0,
                property: AnimationProperty::Rotation,
                sampler: 0,
            },
            AnimationChannel {
                node: 1,
                property: AnimationProperty::Translation,
                sampler: 1,
            },
        ],
        samplers: vec![
            rotation_sampler(AnimationInterpolation::Linear),
            AnimationSampler {
                input: vec![0.0, 1.0],
                output: AnimationOutput::Translations {
                    values: vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 0.0)],
                },
                interpolation: AnimationInterpolation::Linear,
            },
        ],
    }];

    let sampled = apply_animation(&scene, 0, time(1, 2)).expect("sample hierarchy");
    let world = sampled.node_world_transform(1).expect("world transform");
    let origin = world.transform_point(Vec3::ZERO);
    // The root turns 45 degrees; the child contributes (1, 0.5) before rotation.
    assert!((origin.x - 0.353_553_4).abs() < 1.0e-4, "got {origin:?}");
    assert!((origin.y - 1.060_660_2).abs() < 1.0e-4, "got {origin:?}");
    let expected_length = (1.0f32 * 1.0 + 0.5 * 0.5).sqrt();
    let distance = (origin.x * origin.x + origin.y * origin.y).sqrt();
    assert!((distance - expected_length).abs() < 1.0e-4, "got {origin:?}");
}

#[test]
fn cubic_morph_weights_follow_the_triplet_layout() {
    let mut scene = two_node_scene();
    scene.nodes[0].weights = Some(vec![0.0]);
    scene.animations = vec![Animation {
        name: Some("cubic weights".to_string()),
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Weights,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Weights {
                values: vec![0.0, 0.0, 1.0, 0.0, 2.0, 0.0],
                values_per_keyframe: 3,
            },
            interpolation: AnimationInterpolation::CubicSpline,
        }],
    }];
    let sampled = apply_animation(&scene, 0, time(1, 2)).expect("sample cubic weights");
    let weights = sampled.nodes[0].weights.as_deref().expect("weights");
    assert!((weights[0] - 1.125).abs() < 1.0e-5, "got {weights:?}");
}

#[test]
fn repeated_evaluation_is_identical_and_source_is_untouched() {
    let mut scene = two_node_scene();
    scene.animations = vec![rotation_animation(AnimationInterpolation::Linear)];
    let time = time(1, 3);
    let first = apply_animation(&scene, 0, time).expect("first");
    let second = apply_animation(&scene, 0, time).expect("second");
    let first_matrix = first.nodes[0].local_transform.to_matrix().to_cols_array();
    let second_matrix = second.nodes[0].local_transform.to_matrix().to_cols_array();
    assert_eq!(first_matrix, second_matrix);
    assert!(
        scene.nodes[0].local_transform.to_trs().expect("TRS").rotation
            == Quat::IDENTITY
    );
}

#[test]
fn out_of_range_animation_is_a_typed_error() {
    let scene = two_node_scene();
    let error = apply_animation(&scene, 3, Time::ZERO).expect_err("missing animation");
    assert_eq!(error.code(), AnimationErrorCode::AnimationOutOfRange);
    assert!(error.to_string().contains("out of range"));
}

#[test]
fn invalid_keyframe_times_are_rejected() {
    let mut scene = two_node_scene();
    scene.animations = vec![Animation {
        name: None,
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Translation,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![1.0, 0.5],
            output: AnimationOutput::Translations {
                values: vec![Vec3::ZERO, Vec3::ONE],
            },
            interpolation: AnimationInterpolation::Linear,
        }],
    }];
    let error = animation_duration(&scene.animations[0]).expect_err("unsorted keys");
    assert_eq!(error.code(), AnimationErrorCode::InvalidSampler);
}

fn triangle_scene() -> Scene3D {
    let positions = vec![
        Vec3::new(-0.5, -0.5, 0.0),
        Vec3::new(0.5, -0.5, 0.0),
        Vec3::new(0.0, 0.5, 0.0),
    ];
    let primitive = Primitive {
        bounds: Aabb::from_points(positions.iter().copied()),
        positions,
        normals: vec![Vec3::new(0.0, 0.0, 1.0); 3],
        tex_coords: Vec::new(),
        joints_0: None,
        weights_0: None,
        indices: vec![0, 1, 2],
        indexed: true,
        mode: PrimitiveMode::Triangles,
        material: Some(0),
        morph_target_count: 0,
    };
    Scene3D {
        nodes: vec![empty_node(LocalTransform::default(), Some(0))],
        meshes: vec![Mesh {
            name: None,
            primitives: vec![primitive],
            weights: None,
        }],
        materials: vec![Material {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            metallic_factor: 0.0,
            roughness_factor: 1.0,
            ..Material::default()
        }],
        scenes: vec![Scene {
            name: None,
            nodes: vec![0],
        }],
        default_scene: Some(0),
        ..Scene3D::default()
    }
}

#[test]
fn rendered_frames_change_with_animation_time() {
    let mut scene = triangle_scene();
    scene.animations = vec![Animation {
        name: Some("triangle".to_string()),
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Translation,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Translations {
                values: vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0)],
            },
            interpolation: AnimationInterpolation::Linear,
        }],
    }];
    let camera = ViewCamera::perspective(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        0.1,
        100.0,
    )
    .expect("camera");
    let lighting = Lighting {
        ambient: Color::WHITE,
        use_scene_lights: false,
        key_light: None,
        intensity_scale: 1.0,
    };
    let options = ninocut_3d::RenderOptions::new(64, 64)
        .with_background(Color::BLACK)
        .with_lighting(lighting);
    let start = render_animated_frame(
        &scene,
        &camera,
        &options,
        Some(&AnimationPlayback::new(0, Time::ZERO)),
    )
    .expect("render start");
    let end = render_animated_frame(
        &scene,
        &camera,
        &options,
        Some(&AnimationPlayback::new(0, time(1, 1))),
    )
    .expect("render end");
    assert_ne!(start.pixel(32, 40), end.pixel(32, 40));
    assert!(start.pixel(32, 40).expect("center")[0] > 200);
}