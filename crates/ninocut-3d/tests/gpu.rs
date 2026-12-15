use std::f32::consts::FRAC_PI_3;

use ninocut_3d::{
    Aabb, AlphaMode, Animation, AnimationChannel, AnimationInterpolation, AnimationOutput,
    AnimationPlayback, AnimationProperty, AnimationSampler, GpuSceneOptions, GpuSceneRenderer, Image,
    ImageFormat, ImageSource, Light, LightKind, Lighting, LocalTransform, Mat4, Material, Mesh, Node,
    Primitive, PrimitiveMode, Quat, RenderErrorCode, RenderOptions, Scene, Scene3D, Skin, Texture,
    TextureRef, Trs, Vec2, Vec3, ViewCamera, import_bytes,
};
use ninocut_core::{Color, Time};
use ninocut_render::Frame;

const SIZE: u32 = 64;

fn gpu_renderer() -> Option<GpuSceneRenderer> {
    match GpuSceneRenderer::new() {
        Ok(renderer) => {
            eprintln!("GPU 3D adapter: {:?}", renderer.adapter_info());
            Some(renderer)
        }
        Err(error) => {
            eprintln!("GPU 3D unavailable, skipping GPU test: {error}");
            None
        }
    }
}

fn perspective_camera() -> ViewCamera {
    ViewCamera::perspective(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        FRAC_PI_3,
        0.1,
        100.0,
    )
    .expect("valid perspective camera")
}

fn unlit_white() -> Lighting {
    Lighting {
        ambient: Color::WHITE,
        use_scene_lights: false,
        key_light: None,
        intensity_scale: 1.0,
    }
}

fn options(lighting: Lighting) -> RenderOptions {
    RenderOptions::new(SIZE, SIZE)
        .with_background(Color::TRANSPARENT)
        .with_lighting(lighting)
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

fn red_material() -> Material {
    Material {
        base_color_factor: [1.0, 0.0, 0.0, 1.0],
        metallic_factor: 0.0,
        roughness_factor: 1.0,
        ..Material::default()
    }
}

fn white_material() -> Material {
    Material {
        metallic_factor: 0.0,
        roughness_factor: 1.0,
        ..Material::default()
    }
}

fn triangle_primitive(
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    material: Option<usize>,
) -> Primitive {
    let count = positions.len();
    let bounds = Aabb::from_points(positions.iter().copied());
    Primitive {
        positions,
        normals: vec![Vec3::new(0.0, 0.0, 1.0); count],
        tex_coords: vec![vec![Vec2::ZERO; count]],
        joints_0: None,
        weights_0: None,
        indices,
        indexed: true,
        mode: PrimitiveMode::Triangles,
        material,
        bounds,
        morph_target_count: 0,
    }
}

fn triangle_scene(material: Material) -> Scene3D {
    let primitive = triangle_primitive(
        vec![
            Vec3::new(-0.5, -0.5, 0.0),
            Vec3::new(0.5, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
        ],
        vec![0, 1, 2],
        Some(0),
    );
    Scene3D {
        nodes: vec![empty_node(LocalTransform::default(), Some(0))],
        meshes: vec![Mesh {
            name: None,
            primitives: vec![primitive],
            weights: None,
        }],
        materials: vec![material],
        scenes: vec![Scene {
            name: None,
            nodes: vec![0],
        }],
        default_scene: Some(0),
        ..Scene3D::default()
    }
}

fn center(frame: &Frame) -> [u8; 4] {
    frame.pixel(SIZE / 2, SIZE / 2).expect("center pixel")
}

#[test]
fn gpu_renders_a_triangle_with_dimensions_and_straight_alpha() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let scene = triangle_scene(white_material());
    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");

    assert_eq!(output.frame.width(), SIZE);
    assert_eq!(output.frame.height(), SIZE);
    assert_eq!(center(&output.frame), [255, 255, 255, 255]);
    assert_eq!(output.frame.pixel(1, 1), Some([0, 0, 0, 0]));
    assert_eq!(output.report.mesh_instances, 1);
    assert_eq!(output.report.primitives_drawn, 1);
    assert!(output.report.triangles_submitted >= 1);

    let covered = output
        .frame
        .pixels()
        .chunks_exact(4)
        .filter(|pixel| pixel[3] > 0)
        .count();
    assert!(covered > 100, "only {covered} pixels received geometry");
}

#[test]
fn gpu_renders_identical_inputs_to_identical_bytes() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let scene = triangle_scene(white_material());
    let camera = perspective_camera();
    let options = options(unlit_white());

    let first = renderer
        .render(&scene, &camera, &options, None)
        .expect("first GPU render");
    let second = renderer
        .render(&scene, &camera, &options, None)
        .expect("second GPU render");
    assert_eq!(first.frame, second.frame);
    assert_eq!(first.frame.content_hash(), second.frame.content_hash());
}

#[test]
fn gpu_applies_node_translation() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = triangle_scene(white_material());
    scene.nodes[0].local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.6, 0.0, 0.0),
        ..Trs::identity()
    });
    let camera = perspective_camera();
    let output = renderer
        .render(&scene, &camera, &options(unlit_white()), None)
        .expect("GPU render succeeds");

    assert_eq!(
        center(&output.frame),
        [0, 0, 0, 0],
        "the translated triangle must leave the center empty"
    );
    let projected = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(0.6, -0.05, 0.0))
        .expect("translated point is visible");
    let pixel = output
        .frame
        .pixel(projected.x as u32, projected.y as u32)
        .expect("projected pixel");
    assert!(
        pixel[3] > 200,
        "translated triangle should cover the projected point: {pixel:?}"
    );
}

#[test]
fn gpu_blend_output_keeps_straight_alpha() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut material = red_material();
    material.base_color_factor = [1.0, 0.0, 0.0, 0.5];
    material.alpha_mode = AlphaMode::Blend;
    let scene = triangle_scene(material);
    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");

    let pixel = center(&output.frame);
    let alpha = i32::from(pixel[3]);
    assert!(
        (alpha - 128).abs() <= 3,
        "blended alpha should be about 128, got {pixel:?}"
    );
    assert!(
        pixel[0] > 250,
        "straight-alpha readback should preserve red, got {pixel:?}"
    );
    assert!(pixel[1] < 5 && pixel[2] < 5, "pixel was {pixel:?}");
}

#[test]
fn gpu_depth_buffer_keeps_the_near_triangle() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let far_primitive = triangle_primitive(
        vec![
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
        vec![0, 1, 2],
        Some(0),
    );
    let near_primitive = triangle_primitive(
        vec![
            Vec3::new(-0.5, -0.5, 0.0),
            Vec3::new(0.5, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
        ],
        vec![0, 1, 2],
        Some(1),
    );
    let mut far_node = empty_node(LocalTransform::default(), Some(0));
    far_node.local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.0, 0.0, -1.0),
        ..Trs::identity()
    });
    let near_node = empty_node(LocalTransform::default(), Some(1));
    let mut scene = Scene3D {
        nodes: vec![far_node, near_node],
        meshes: vec![
            Mesh {
                name: None,
                primitives: vec![far_primitive],
                weights: None,
            },
            Mesh {
                name: None,
                primitives: vec![near_primitive],
                weights: None,
            },
        ],
        materials: vec![red_material(), white_material()],
        scenes: vec![Scene {
            name: None,
            nodes: vec![0, 1],
        }],
        default_scene: Some(0),
        ..Scene3D::default()
    };
    scene.materials[1].base_color_factor = [0.0, 0.0, 1.0, 1.0];

    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");
    let pixel = center(&output.frame);
    assert!(pixel[2] > 200, "near blue triangle should win: {pixel:?}");
    assert!(pixel[0] < 50, "far red triangle must be hidden: {pixel:?}");
}

#[test]
fn gpu_reports_textures_as_a_skipped_feature() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = triangle_scene(white_material());
    scene.images = vec![Image {
        name: None,
        mime_type: Some("image/png".to_string()),
        format: ImageFormat::Png,
        bytes: None,
        source: ImageSource::BufferView { buffer_view: 0 },
    }];
    scene.textures = vec![Texture {
        name: None,
        sampler: None,
        source: Some(0),
    }];
    scene.materials[0].base_color_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: None,
        strength: None,
    });

    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_textures_ignored"),
        "expected a texture warning: {:?}",
        output.report.warnings
    );
}

#[test]
fn forced_disable_returns_a_typed_unavailable_error() {
    match GpuSceneRenderer::new_with(GpuSceneOptions::disabled()) {
        Ok(_) => panic!("forcing GPU 3D off must not create a renderer"),
        Err(error) => {
            assert_eq!(error.code(), RenderErrorCode::GpuUnavailable);
            assert!(error.message.contains("disabled"), "{error}");
        }
    }
}

#[test]
fn gpu_renders_an_imported_gltf_triangle() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let positions = [
        [-0.5f32, -0.5, 0.0],
        [0.5, -0.5, 0.0],
        [0.0, 0.5, 0.0],
    ];
    let mut blob = Vec::new();
    for position in positions {
        for component in position {
            blob.extend_from_slice(&component.to_le_bytes());
        }
    }
    for index in [0u16, 1, 2] {
        blob.extend_from_slice(&index.to_le_bytes());
    }
    let data_uri = format!(
        "data:application/octet-stream;base64,{}",
        base64::encode(&blob)
    );
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [ { "nodes": [0] } ],
        "nodes": [ { "name": "Triangle", "mesh": 0 } ],
        "meshes": [
            {
                "primitives": [
                    { "attributes": { "POSITION": 0 }, "indices": 1, "material": 0 }
                ]
            }
        ],
        "materials": [
            {
                "pbrMetallicRoughness": {
                    "baseColorFactor": [1.0, 0.0, 0.0, 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 1.0
                }
            }
        ],
        "buffers": [ { "byteLength": 42, "uri": data_uri } ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 6 }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [-0.5, -0.5, 0.0],
                "max": [0.5, 0.5, 0.0]
            },
            {
                "bufferView": 1,
                "componentType": 5123,
                "count": 3,
                "type": "SCALAR",
                "min": [0],
                "max": [2]
            }
        ]
    });

    let scene = import_bytes(&serde_json::to_vec(&json).expect("JSON bytes"), None)
        .expect("glTF imports");
    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");
    let pixel = center(&output.frame);
    assert!(pixel[0] > 200, "imported red triangle: {pixel:?}");
    assert!(pixel[1] < 60 && pixel[2] < 60, "imported red triangle: {pixel:?}");
    assert_eq!(pixel[3], 255);
}
#[test]
fn gpu_applies_animation_playback() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = triangle_scene(white_material());
    scene.animations = vec![Animation {
        name: None,
        channels: vec![AnimationChannel {
            node: 0,
            property: AnimationProperty::Translation,
            sampler: 0,
        }],
        samplers: vec![AnimationSampler {
            input: vec![0.0, 1.0],
            output: AnimationOutput::Translations {
                values: vec![Vec3::ZERO, Vec3::new(1.2, 0.0, 0.0)],
            },
            interpolation: AnimationInterpolation::Linear,
        }],
    }];
    let camera = perspective_camera();
    let options = options(unlit_white());

    let base = renderer
        .render(&scene, &camera, &options, None)
        .expect("base GPU render succeeds");
    assert_eq!(center(&base.frame), [255, 255, 255, 255]);

    let playback = AnimationPlayback::new(0, Time::new(1, 2).expect("0.5 seconds"));
    let animated = renderer
        .render(&scene, &camera, &options, Some(&playback))
        .expect("animated GPU render succeeds");
    assert_eq!(
        center(&animated.frame),
        [0, 0, 0, 0],
        "the sampled translation must move the triangle out of the center"
    );
    let projected = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(0.6, -0.05, 0.0))
        .expect("animated point is visible");
    let pixel = animated
        .frame
        .pixel(projected.x as u32, projected.y as u32)
        .expect("projected pixel");
    assert!(
        pixel[3] > 200,
        "animated triangle should cover the projected point: {pixel:?}"
    );
}

#[test]
fn gpu_applies_linear_blend_skinning() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = triangle_scene(white_material());
    scene.nodes[0].skin = Some(0);
    scene.nodes[0].children = vec![1];
    let joint = empty_node(
        LocalTransform::Trs(Trs {
            translation: Vec3::new(1.0, 0.0, 0.0),
            ..Trs::identity()
        }),
        None,
    );
    scene.nodes.push(joint);
    scene.skins = vec![Skin {
        name: None,
        joints: vec![1],
        inverse_bind_matrices: vec![Mat4::identity()],
        skeleton: Some(1),
    }];
    let primitive = &mut scene.meshes[0].primitives[0];
    primitive.joints_0 = Some(vec![[0, 0, 0, 0]; 3]);
    primitive.weights_0 = Some(vec![[1.0, 0.0, 0.0, 0.0]; 3]);

    let camera = perspective_camera();
    let output = renderer
        .render(&scene, &camera, &options(unlit_white()), None)
        .expect("skinned GPU render succeeds");
    assert_eq!(
        center(&output.frame),
        [0, 0, 0, 0],
        "the skinned triangle is shifted by the joint transform"
    );
    let projected = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(1.0, -0.05, 0.0))
        .expect("skinned point is visible");
    let pixel = output
        .frame
        .pixel(projected.x as u32, projected.y as u32)
        .expect("projected pixel");
    assert!(
        pixel[3] > 200,
        "skinned triangle should cover the projected point: {pixel:?}"
    );
}

#[test]
fn gpu_directional_lights_follow_scene_transforms() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = triangle_scene(red_material());
    scene.lights = vec![Light {
        name: None,
        color: Vec3::ONE,
        intensity: 1.0,
        range: None,
        kind: LightKind::Directional,
    }];
    let mut light_node = empty_node(
        LocalTransform::Trs(Trs {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }),
        None,
    );
    light_node.light = Some(0);
    let light_index = scene.nodes.len();
    scene.nodes.push(light_node);
    scene.scenes[0].nodes.push(light_index);

    let dark = Lighting {
        ambient: Color::TRANSPARENT,
        use_scene_lights: true,
        key_light: None,
        intensity_scale: 1.0,
    };
    let camera = perspective_camera();
    let lit = renderer
        .render(&scene, &camera, &options(dark), None)
        .expect("lit GPU render succeeds");
    let pixel = center(&lit.frame);
    assert!(pixel[0] > 200, "directional light should light red: {pixel:?}");

    // Rotate the light 180 degrees around Y so it travels +Z, parallel to and
    // away from the +Z surface normal.
    scene.nodes[light_index].local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::ZERO,
        rotation: Quat::new(0.0, 1.0, 0.0, 0.0),
        scale: Vec3::ONE,
    });
    let unlit = renderer
        .render(&scene, &camera, &options(dark), None)
        .expect("unlit GPU render succeeds");
    let pixel = center(&unlit.frame);
    assert!(pixel[0] < 5 && pixel[1] < 5 && pixel[2] < 5, "pixel was {pixel:?}");
    assert_eq!(pixel[3], 255);
}

#[test]
fn gpu_adapter_probe_reports_the_renderer_identity_when_available() {
    if !ninocut_3d::gpu_available() {
        eprintln!("GPU unavailable, skipping adapter probe test");
        return;
    }
    let info = ninocut_3d::gpu_adapter_info().expect("available adapter has info");
    eprintln!("probed GPU adapter: {info:?}");
    assert!(!info.name.is_empty());
    assert!(!info.backend.is_empty());
}

#[test]
fn gpu_alpha_mask_cutoff_discards_low_alpha() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut material = red_material();
    material.base_color_factor = [1.0, 0.0, 0.0, 0.5];
    material.alpha_mode = AlphaMode::Mask;
    material.alpha_cutoff = Some(0.75);
    let mut scene = triangle_scene(material);
    let camera = perspective_camera();
    let options = options(unlit_white());

    let discarded = renderer
        .render(&scene, &camera, &options, None)
        .expect("mask GPU render succeeds");
    assert_eq!(
        center(&discarded.frame),
        [0, 0, 0, 0],
        "alpha below the cutoff must be discarded"
    );

    scene.materials[0].alpha_cutoff = Some(0.25);
    let kept = renderer
        .render(&scene, &camera, &options, None)
        .expect("mask GPU render succeeds");
    let pixel = center(&kept.frame);
    assert!(pixel[0] > 200 && pixel[3] == 255, "pixel was {pixel:?}");
}
