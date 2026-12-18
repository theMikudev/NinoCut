use std::f32::consts::FRAC_PI_3;

use ninocut_3d::{
    Aabb, AlphaMode, Animation, AnimationChannel, AnimationInterpolation, AnimationOutput,
    AnimationPlayback, AnimationProperty, AnimationSampler, DirectionalLight, GpuSceneOptions,
    GpuSceneRenderer, Image, ImageFormat, ImageSource, Light, LightKind, Lighting, LocalTransform,
    MagFilter, Mat4, Material, Mesh, Node, Primitive, PrimitiveMode, Quat, RenderErrorCode,
    RenderOptions, RenderOutput, Sampler, Scene, Scene3D, Skin, Texture, TextureRef, Trs, Vec2,
    Vec3, ViewCamera, WrappingMode, import_bytes, plane, render_animated_scene, render_scene,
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
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 3D GPU adapter: {error}");
            }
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
fn gpu_matches_cpu_when_texture_data_is_unavailable() {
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

    let cpu = render_scene(&scene, &perspective_camera(), &options(unlit_white()))
        .expect("CPU render succeeds");
    let output = renderer
        .render(&scene, &perspective_camera(), &options(unlit_white()), None)
        .expect("GPU render succeeds");
    assert_eq!(cpu.report.warnings, output.report.warnings);
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|warning| warning.code == "texture_decode_failed"),
        "expected a texture decode warning: {:?}",
        output.report.warnings
    );
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|warning| warning.code == "texture_unavailable"),
        "expected a texture unavailable warning: {:?}",
        output.report.warnings
    );
    assert_frames_within("unavailable texture fallback", &cpu.frame, &output.frame, 2);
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
        if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
            panic!("NINOCUT_REQUIRE_GPU=1 requires a 3D GPU adapter");
        }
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
    assert_eq!(
        discarded.report.fragments_written, 0,
        "GPU fragments_written is an explicitly unavailable counter"
    );
    assert_eq!(
        discarded.report.triangles_rasterized, 0,
        "fully discarded triangles must not be reported rasterized"
    );
    assert_eq!(discarded.report.triangles_culled, 1);
    let discarded_cpu = render_scene(&scene, &camera, &options)
        .expect("CPU reference render succeeds");
    assert_eq!(
        discarded.report.triangles_culled,
        discarded_cpu.report.triangles_culled
    );

    scene.materials[0].alpha_cutoff = Some(0.25);
    let kept = renderer
        .render(&scene, &camera, &options, None)
        .expect("mask GPU render succeeds");
    let pixel = center(&kept.frame);
    assert!(pixel[0] > 200 && pixel[3] == 255, "pixel was {pixel:?}");
    assert_eq!(
        kept.report.fragments_written, 0,
        "GPU fragments_written is an explicitly unavailable counter"
    );
    assert_eq!(kept.report.triangles_rasterized, 1);
    assert_eq!(kept.report.triangles_culled, 0);
    let kept_cpu = render_scene(&scene, &camera, &options)
        .expect("CPU reference render succeeds");
    assert_eq!(
        kept.report.triangles_culled,
        kept_cpu.report.triangles_culled
    );
}
fn assert_frames_within(label: &str, cpu: &Frame, gpu: &Frame, tolerance: u8) {
    assert_eq!(cpu.width(), gpu.width(), "{label}: width mismatch");
    assert_eq!(cpu.height(), gpu.height(), "{label}: height mismatch");
    let cpu_pixels = cpu.pixels();
    let gpu_pixels = gpu.pixels();
    let mut worst = 0u32;
    let mut worst_pixel = 0usize;
    for (index, (cpu_pixel, gpu_pixel)) in cpu_pixels
        .chunks_exact(4)
        .zip(gpu_pixels.chunks_exact(4))
        .enumerate()
    {
        for channel in 0..4 {
            let difference =
                (i32::from(cpu_pixel[channel]) - i32::from(gpu_pixel[channel])).unsigned_abs();
            if difference > worst {
                worst = difference;
                worst_pixel = index;
            }
        }
    }
    assert!(
        worst <= u32::from(tolerance),
        "{label}: max channel difference {worst} at pixel {worst_pixel} (cpu {:?}, gpu {:?}), tolerance {tolerance}",
        cpu_pixels.get(worst_pixel * 4..worst_pixel * 4 + 4),
        gpu_pixels.get(worst_pixel * 4..worst_pixel * 4 + 4),
    );
}

fn assert_cpu_gpu_match(
    renderer: &GpuSceneRenderer,
    label: &str,
    scene: &Scene3D,
    camera: &ViewCamera,
    options: &RenderOptions,
    playback: Option<&AnimationPlayback>,
    tolerance: u8,
) -> (RenderOutput, RenderOutput) {
    let cpu = render_animated_scene(scene, camera, options, playback)
        .expect("CPU reference render succeeds");
    let gpu = renderer
        .render(scene, camera, options, playback)
        .expect("GPU render succeeds");
    assert_frames_within(label, &cpu.frame, &gpu.frame, tolerance);
    assert_eq!(
        cpu.report.warnings, gpu.report.warnings,
        "{label}: reports warnings differ"
    );
    assert_eq!(cpu.report.width, gpu.report.width, "{label}: report width");
    assert_eq!(cpu.report.height, gpu.report.height, "{label}: report height");
    assert_eq!(
        cpu.report.nodes_visited, gpu.report.nodes_visited,
        "{label}: nodes"
    );
    assert_eq!(
        cpu.report.mesh_instances, gpu.report.mesh_instances,
        "{label}: mesh instances"
    );
    assert_eq!(
        cpu.report.primitives_drawn, gpu.report.primitives_drawn,
        "{label}: primitives"
    );
    assert_eq!(
        cpu.report.triangles_submitted, gpu.report.triangles_submitted,
        "{label}: submitted triangles"
    );
    assert_eq!(
        cpu.report.triangles_degenerate, gpu.report.triangles_degenerate,
        "{label}: degenerate triangles"
    );
    assert_eq!(
        cpu.report.triangles_clipped, gpu.report.triangles_clipped,
        "{label}: clipped triangles"
    );
    assert_eq!(
        cpu.report.triangles_culled, gpu.report.triangles_culled,
        "{label}: culled triangles"
    );
    assert_eq!(
        cpu.report.directional_lights, gpu.report.directional_lights,
        "{label}: directional lights"
    );
    assert_eq!(
        cpu.report.point_lights, gpu.report.point_lights,
        "{label}: point lights"
    );
    assert_eq!(
        cpu.report.spot_lights, gpu.report.spot_lights,
        "{label}: spot lights"
    );
    assert_eq!(
        cpu.report.ignored_lights, gpu.report.ignored_lights,
        "{label}: ignored lights"
    );
    let repeat = renderer
        .render(scene, camera, options, playback)
        .expect("second GPU render succeeds");
    assert_eq!(
        gpu.frame, repeat.frame,
        "{label}: repeated GPU renders must be byte-identical"
    );
    (cpu, gpu)
}

fn rgba_png(width: u32, height: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        let mut data = Vec::with_capacity(pixels.len() * 4);
        for pixel in pixels {
            data.extend_from_slice(pixel);
        }
        writer.write_image_data(&data).expect("png data");
    }
    bytes
}

fn constant_png(width: u32, height: u32, texel: [u8; 4]) -> Vec<u8> {
    rgba_png(width, height, &vec![texel; (width * height) as usize])
}

fn attach_png(
    scene: &mut Scene3D,
    png: Vec<u8>,
    wrap_s: WrappingMode,
    wrap_t: WrappingMode,
    mag_filter: MagFilter,
) -> TextureRef {
    let image_index = scene.images.len();
    scene.images.push(Image {
        name: None,
        mime_type: Some("image/png".to_string()),
        format: ImageFormat::Png,
        bytes: Some(png),
        source: ImageSource::BufferView { buffer_view: 0 },
    });
    let sampler_index = scene.samplers.len();
    scene.samplers.push(Sampler {
        name: None,
        mag_filter: Some(mag_filter),
        min_filter: None,
        wrap_s,
        wrap_t,
    });
    let texture_index = scene.textures.len();
    scene.textures.push(Texture {
        name: None,
        sampler: Some(sampler_index),
        source: Some(image_index),
    });
    TextureRef {
        texture: texture_index,
        tex_coord: 0,
        scale: None,
        strength: None,
    }
}

fn plane_scene_with_material() -> Scene3D {
    let mut scene = plane(2.0, 2.0, 1).expect("plane geometry");
    if let Some(material) = scene.materials.get_mut(0) {
        material.base_color_factor = [1.0, 1.0, 1.0, 1.0];
        material.metallic_factor = 0.0;
        material.roughness_factor = 1.0;
    }
    scene
}

fn light_node(translation: Vec3, rotation: Quat, light: usize) -> Node {
    let mut node = empty_node(
        LocalTransform::Trs(Trs {
            translation,
            rotation,
            scale: Vec3::ONE,
        }),
        None,
    );
    node.light = Some(light);
    node
}

#[test]
fn gpu_matches_cpu_for_directional_point_and_spot_lights_with_all_textures() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = plane_scene_with_material();
    scene.materials[0].metallic_factor = 1.0;
    scene.materials[0].emissive_factor = Vec3::new(1.0, 1.0, 1.0);

    let base_pixels = [
        [255, 64, 32, 255],
        [32, 255, 64, 255],
        [32, 64, 255, 255],
        [255, 255, 64, 255],
    ];
    let base = attach_png(
        &mut scene,
        rgba_png(2, 2, &base_pixels),
        WrappingMode::ClampToEdge,
        WrappingMode::ClampToEdge,
        MagFilter::Linear,
    );
    scene.materials[0].base_color_texture = Some(base);

    let mr = attach_png(
        &mut scene,
        constant_png(1, 1, [0, 128, 200, 255]),
        WrappingMode::Repeat,
        WrappingMode::Repeat,
        MagFilter::Nearest,
    );
    scene.materials[0].metallic_roughness_texture = Some(mr);

    let mut normal = attach_png(
        &mut scene,
        constant_png(1, 1, [150, 160, 255, 255]),
        WrappingMode::MirroredRepeat,
        WrappingMode::MirroredRepeat,
        MagFilter::Linear,
    );
    normal.scale = Some(0.8);
    scene.materials[0].normal_texture = Some(normal);

    let mut occlusion = attach_png(
        &mut scene,
        constant_png(1, 1, [192, 192, 192, 255]),
        WrappingMode::ClampToEdge,
        WrappingMode::ClampToEdge,
        MagFilter::Nearest,
    );
    occlusion.strength = Some(0.75);
    scene.materials[0].occlusion_texture = Some(occlusion);

    let emissive = attach_png(
        &mut scene,
        constant_png(1, 1, [48, 64, 32, 255]),
        WrappingMode::Repeat,
        WrappingMode::Repeat,
        MagFilter::Linear,
    );
    scene.materials[0].emissive_texture = Some(emissive);

    scene.lights = vec![
        Light {
            name: None,
            color: Vec3::new(1.0, 0.95, 0.9),
            intensity: 1.5,
            range: None,
            kind: LightKind::Directional,
        },
        Light {
            name: None,
            color: Vec3::new(0.4, 0.7, 1.0),
            intensity: 2.5,
            range: Some(5.0),
            kind: LightKind::Point,
        },
        Light {
            name: None,
            color: Vec3::new(1.0, 0.5, 0.2),
            intensity: 8.0,
            range: Some(7.0),
            kind: LightKind::Spot {
                inner_cone_angle: 0.25,
                outer_cone_angle: 0.65,
            },
        },
    ];
    let directional = scene.nodes.len();
    scene
        .nodes
        .push(light_node(Vec3::new(0.0, 0.0, 2.0), Quat::IDENTITY, 0));
    let point = scene.nodes.len();
    scene
        .nodes
        .push(light_node(Vec3::new(0.8, 0.6, 1.8), Quat::IDENTITY, 1));
    let spot = scene.nodes.len();
    scene
        .nodes
        .push(light_node(Vec3::new(-0.8, 0.4, 1.8), Quat::IDENTITY, 2));
    scene.scenes[0].nodes.extend([directional, point, spot]);

    let lighting = Lighting {
        ambient: Color::new(0.07, 0.08, 0.09, 1.0),
        use_scene_lights: true,
        key_light: None,
        intensity_scale: 1.0,
    };
    let options = RenderOptions::new(SIZE, SIZE)
        .with_background(Color::new(0.02, 0.03, 0.04, 1.0))
        .with_lighting(lighting);
    let (cpu, gpu) = assert_cpu_gpu_match(
        &renderer,
        "textures and all light kinds",
        &scene,
        &perspective_camera(),
        &options,
        None,
        2,
    );
    assert_eq!(cpu.report.directional_lights, 1);
    assert_eq!(cpu.report.point_lights, 1);
    assert_eq!(cpu.report.spot_lights, 1);
    assert_eq!(gpu.report.directional_lights, 1);
    assert_eq!(gpu.report.point_lights, 1);
    assert_eq!(gpu.report.spot_lights, 1);
    assert!(cpu.report.warnings.is_empty(), "{:?}", cpu.report.warnings);
    let background = cpu.frame.pixel(0, 0).expect("background pixel");
    assert!(
        cpu.frame
            .pixels()
            .chunks_exact(4)
            .any(|pixel| pixel != background.as_slice()),
        "textured lit scene should not be a flat clear color"
    );
}

#[test]
fn gpu_matches_cpu_for_point_and_spot_light_attenuation() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let mut scene = plane_scene_with_material();
    scene.lights = vec![
        Light {
            name: None,
            color: Vec3::new(1.0, 1.0, 1.0),
            intensity: 3.0,
            range: Some(3.5),
            kind: LightKind::Point,
        },
        Light {
            name: None,
            color: Vec3::new(1.0, 0.7, 0.5),
            intensity: 10.0,
            range: Some(6.0),
            kind: LightKind::Spot {
                inner_cone_angle: 0.12,
                outer_cone_angle: 0.5,
            },
        },
    ];
    let point = scene.nodes.len();
    scene
        .nodes
        .push(light_node(Vec3::new(0.5, 0.4, 1.5), Quat::IDENTITY, 0));
    let spot = scene.nodes.len();
    scene
        .nodes
        .push(light_node(Vec3::new(-0.4, 0.0, 2.0), Quat::IDENTITY, 1));
    scene.scenes[0].nodes.extend([point, spot]);
    let lighting = Lighting {
        ambient: Color::BLACK,
        use_scene_lights: true,
        key_light: Some(DirectionalLight::new(
            Vec3::new(0.0, 0.0, -1.0),
            Color::WHITE,
            100.0,
        )),
        intensity_scale: 1.0,
    };
    let options = RenderOptions::new(SIZE, SIZE)
        .with_background(Color::BLACK)
        .with_lighting(lighting);
    let (cpu, gpu) = assert_cpu_gpu_match(
        &renderer,
        "point and spot attenuation",
        &scene,
        &perspective_camera(),
        &options,
        None,
        2,
    );
    // Scene lights exist, so the fallback key light must not be added.
    assert_eq!(cpu.report.point_lights, 1);
    assert_eq!(cpu.report.spot_lights, 1);
    assert_eq!(cpu.report.directional_lights, 0);
    assert_eq!(gpu.report.point_lights, 1);
    assert_eq!(gpu.report.spot_lights, 1);
    assert_eq!(gpu.report.directional_lights, 0);
    assert!(
        cpu.frame
            .pixels()
            .chunks_exact(4)
            .any(|pixel| pixel[0] > 5 || pixel[1] > 5 || pixel[2] > 5),
        "point and spot lights should illuminate the plane"
    );
}

#[test]
fn gpu_matches_cpu_for_depth_ordering_alpha_blend_and_mask() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let camera = perspective_camera();
    let lighting = unlit_white();

    // Equal depths keep the first drawn fragment on both backends.
    let primitive = triangle_primitive(
        vec![
            Vec3::new(-0.5, -0.5, 0.0),
            Vec3::new(0.5, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
        ],
        vec![0, 1, 2],
        Some(0),
    );
    let mut first = triangle_scene(red_material());
    first.materials[0].base_color_factor = [0.0, 0.0, 1.0, 1.0];
    first.meshes[0].primitives[0] = primitive.clone();
    first.materials.push(red_material());
    let second_primitive = Primitive {
        material: Some(1),
        ..primitive
    };
    first.meshes.push(Mesh {
        name: None,
        primitives: vec![second_primitive],
        weights: None,
    });
    first.nodes.push(empty_node(LocalTransform::default(), Some(1)));
    first.scenes[0].nodes.push(1);
    let tie_options = options(lighting);
    let (tie_cpu, tie_gpu) = assert_cpu_gpu_match(
        &renderer,
        "equal depth tie",
        &first,
        &camera,
        &tie_options,
        None,
        2,
    );
    assert!(
        center(&tie_cpu.frame)[2] > 200,
        "first blue triangle wins on CPU"
    );
    assert!(
        center(&tie_gpu.frame)[2] > 200,
        "first blue triangle wins on GPU"
    );

    // Semi-transparent red over an opaque background.
    let mut blend_material = red_material();
    blend_material.base_color_factor = [1.0, 0.0, 0.0, 0.5];
    blend_material.alpha_mode = AlphaMode::Blend;
    let blend_scene = triangle_scene(blend_material);
    let blend_options = RenderOptions::new(SIZE, SIZE)
        .with_background(Color::new(0.1, 0.2, 0.8, 1.0))
        .with_lighting(lighting);
    assert_cpu_gpu_match(
        &renderer,
        "blend over opaque background",
        &blend_scene,
        &camera,
        &blend_options,
        None,
        3,
    );
    let transparent_options = options(lighting);
    assert_cpu_gpu_match(
        &renderer,
        "blend over transparent background",
        &blend_scene,
        &camera,
        &transparent_options,
        None,
        3,
    );

    // Mask cutoff discards low alpha and keeps high alpha.
    let mut mask_scene = triangle_scene(red_material());
    mask_scene.materials[0].base_color_factor = [1.0, 0.0, 0.0, 0.5];
    mask_scene.materials[0].alpha_mode = AlphaMode::Mask;
    mask_scene.materials[0].alpha_cutoff = Some(0.75);
    let (discarded_cpu, _) = assert_cpu_gpu_match(
        &renderer,
        "alpha mask discard",
        &mask_scene,
        &camera,
        &transparent_options,
        None,
        2,
    );
    assert_eq!(center(&discarded_cpu.frame), [0, 0, 0, 0]);
    mask_scene.materials[0].alpha_cutoff = Some(0.25);
    let (kept_cpu, _) = assert_cpu_gpu_match(
        &renderer,
        "alpha mask keep",
        &mask_scene,
        &camera,
        &transparent_options,
        None,
        2,
    );
    assert!(center(&kept_cpu.frame)[0] > 200);
}

#[test]
fn gpu_matches_cpu_for_background_orthographic_camera_and_near_clipping() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let lighting = unlit_white();
    let scene = triangle_scene(white_material());
    let camera = ViewCamera::orthographic(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.5,
        1.5,
        0.5,
        5.0,
    )
    .expect("orthographic camera");
    let ortho_options = RenderOptions::new(SIZE, SIZE)
        .with_background(Color::new(0.25, 0.5, 0.75, 0.5))
        .with_lighting(lighting);
    let (cpu, _) = assert_cpu_gpu_match(
        &renderer,
        "orthographic camera and translucent background",
        &scene,
        &camera,
        &ortho_options,
        None,
        2,
    );
    let corner = cpu.frame.pixel(1, 1).expect("corner pixel");
    assert!(
        corner[0] > 100 && corner[3] > 100,
        "background pixel {corner:?}"
    );

    // A triangle crossing the perspective near plane must be clipped the same way.
    let clipped_primitive = triangle_primitive(
        vec![
            Vec3::new(-0.8, -0.7, 2.2),
            Vec3::new(0.8, -0.7, 2.8),
            Vec3::new(0.0, 0.7, 2.4),
        ],
        vec![0, 1, 2],
        Some(0),
    );
    let mut clipped_scene = triangle_scene(white_material());
    clipped_scene.meshes[0].primitives[0] = clipped_primitive;
    let clip_options = options(lighting);
    assert_cpu_gpu_match(
        &renderer,
        "near plane clipping",
        &clipped_scene,
        &perspective_camera(),
        &clip_options,
        None,
        2,
    );
}

#[test]
fn gpu_reports_deterministic_visibility_counters_and_depth_occlusion() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let camera = perspective_camera();
    let render_options = options(unlit_white());
    let scene = triangle_scene(white_material());
    let first = renderer
        .render(&scene, &camera, &render_options, None)
        .expect("GPU render succeeds");
    let second = renderer
        .render(&scene, &camera, &render_options, None)
        .expect("GPU render succeeds");
    assert_eq!(
        first.report.triangles_rasterized,
        second.report.triangles_rasterized
    );
    assert_eq!(first.report.triangles_clipped, second.report.triangles_clipped);
    assert_eq!(first.report.triangles_culled, second.report.triangles_culled);
    assert_eq!(
        first.report.fragments_written, 0,
        "GPU fragments_written is an explicitly unavailable counter"
    );
    assert_eq!(first.report.triangles_clipped, 0);
    assert_eq!(first.report.triangles_culled, 0);
    assert_eq!(first.report.triangles_rasterized, 1);
    let cpu_first = render_scene(&scene, &camera, &render_options)
        .expect("CPU reference render succeeds");
    assert_eq!(
        first.report.triangles_culled,
        cpu_first.report.triangles_culled
    );

    // A farther triangle fully covered by the nearer one must not be reported
    // rasterized: occlusion queries observe the same depth test as color.
    let mut occluded_scene = triangle_scene(white_material());
    let mut far = occluded_scene.nodes[0].clone();
    far.local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.0, 0.0, -2.0),
        ..Trs::identity()
    });
    occluded_scene.nodes.push(far);
    occluded_scene.scenes[0].nodes.push(1);
    let occluded = renderer
        .render(&occluded_scene, &camera, &render_options, None)
        .expect("occluded GPU render succeeds");
    assert_eq!(occluded.report.triangles_rasterized, 1);
    assert_eq!(occluded.report.triangles_submitted, 2);
    assert_eq!(occluded.report.triangles_culled, 1);
    assert_eq!(occluded.report.fragments_written, 0);
    let cpu_occluded = render_scene(&occluded_scene, &camera, &render_options)
        .expect("CPU reference render succeeds");
    assert_eq!(
        occluded.report.triangles_culled,
        cpu_occluded.report.triangles_culled
    );

    // A triangle crossing the perspective near plane must report the same
    // clipped count as the CPU reference while still drawing its visible part.
    let clipped_primitive = triangle_primitive(
        vec![
            Vec3::new(-0.8, -0.7, 2.5),
            Vec3::new(0.8, -0.7, 2.5),
            Vec3::new(0.0, 0.7, 2.95),
        ],
        vec![0, 1, 2],
        Some(0),
    );
    let mut clipped_scene = triangle_scene(white_material());
    clipped_scene.meshes[0].primitives[0] = clipped_primitive;
    let cpu_clipped = render_scene(&clipped_scene, &camera, &render_options)
        .expect("CPU reference render succeeds");
    let gpu_clipped = renderer
        .render(&clipped_scene, &camera, &render_options, None)
        .expect("clipped GPU render succeeds");
    assert!(
        cpu_clipped.report.triangles_clipped >= 1,
        "the test triangle must cross the near plane"
    );
    assert_eq!(
        gpu_clipped.report.triangles_clipped,
        cpu_clipped.report.triangles_clipped
    );
    assert_eq!(
        gpu_clipped.report.triangles_culled,
        cpu_clipped.report.triangles_culled
    );
    assert_eq!(gpu_clipped.report.triangles_rasterized, 1);
    assert_eq!(gpu_clipped.report.triangles_culled, 0);
    assert_eq!(gpu_clipped.report.fragments_written, 0);

    // A fully clipped triangle and a back-facing triangle are both culled on
    // the GPU path with the same count as the CPU reference.
    let mut beyond_scene = triangle_scene(white_material());
    beyond_scene.nodes[0].local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.0, 0.0, -150.0),
        ..Trs::identity()
    });
    let cpu_beyond = render_scene(&beyond_scene, &camera, &render_options)
        .expect("CPU reference render succeeds");
    let gpu_beyond = renderer
        .render(&beyond_scene, &camera, &render_options, None)
        .expect("fully clipped GPU render succeeds");
    assert_eq!(cpu_beyond.report.triangles_culled, 1);
    assert_eq!(gpu_beyond.report.triangles_culled, 1);
    assert_eq!(gpu_beyond.report.triangles_rasterized, 0);
    assert_eq!(gpu_beyond.report.fragments_written, 0);

    let mut backface_scene = triangle_scene(white_material());
    backface_scene.meshes[0].primitives[0].indices = vec![0, 2, 1];
    let cpu_backface = render_scene(&backface_scene, &camera, &render_options)
        .expect("CPU reference render succeeds");
    let gpu_backface = renderer
        .render(&backface_scene, &camera, &render_options, None)
        .expect("back-face GPU render succeeds");
    assert_eq!(cpu_backface.report.triangles_culled, 1);
    assert_eq!(gpu_backface.report.triangles_culled, 1);
    assert_eq!(gpu_backface.report.triangles_rasterized, 0);
    assert_eq!(gpu_backface.report.fragments_written, 0);
}

#[test]
fn gpu_required_adapter_smoke_renders_deterministically() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    eprintln!(
        "GPU 3D required-adapter smoke adapter: {:?}",
        renderer.adapter_info()
    );
    let scene = triangle_scene(white_material());
    let camera = perspective_camera();
    let render_options = options(unlit_white());
    let first = renderer
        .render(&scene, &camera, &render_options, None)
        .expect("GPU render succeeds");
    let second = renderer
        .render(&scene, &camera, &render_options, None)
        .expect("GPU render succeeds");
    assert_eq!(first.frame, second.frame);
    assert_eq!(first.report, second.report);
    assert_eq!(first.report.triangles_rasterized, 1);
    assert_eq!(first.report.fragments_written, 0);
    assert_eq!(first.report.triangles_clipped, 0);
    assert_eq!(first.report.triangles_culled, 0);
    eprintln!("GPU 3D required-adapter smoke test executed");
}

#[test]
fn gpu_matches_cpu_for_node_hierarchy_skinning_and_animation() {
    let Some(renderer) = gpu_renderer() else {
        return;
    };
    let camera = perspective_camera();
    let render_options = options(unlit_white());
    let mut scene = triangle_scene(white_material());
    let mut parent = empty_node(
        LocalTransform::Trs(Trs {
            translation: Vec3::new(0.3, 0.0, 0.0),
            rotation: Quat::new(0.0, 0.0, 0.0, 1.0),
            scale: Vec3::new(1.0, 1.0, 1.0),
        }),
        None,
    );
    parent.children = vec![0];
    scene.nodes[0].parent = Some(1);
    scene.nodes.push(parent);
    scene.scenes[0].nodes = vec![1];
    assert_cpu_gpu_match(
        &renderer,
        "parent transform",
        &scene,
        &camera,
        &render_options,
        None,
        2,
    );

    let mut skinned = triangle_scene(white_material());
    skinned.nodes[0].skin = Some(0);
    skinned.nodes[0].children = vec![1];
    let joint = empty_node(
        LocalTransform::Trs(Trs {
            translation: Vec3::new(1.0, 0.0, 0.0),
            ..Trs::identity()
        }),
        None,
    );
    skinned.nodes.push(joint);
    skinned.skins = vec![Skin {
        name: None,
        joints: vec![1],
        inverse_bind_matrices: vec![Mat4::identity()],
        skeleton: Some(1),
    }];
    let primitive = &mut skinned.meshes[0].primitives[0];
    primitive.joints_0 = Some(vec![[0, 0, 0, 0]; 3]);
    primitive.weights_0 = Some(vec![[1.0, 0.0, 0.0, 0.0]; 3]);
    assert_cpu_gpu_match(
        &renderer,
        "linear blend skinning",
        &skinned,
        &camera,
        &render_options,
        None,
        2,
    );

    let mut animated = triangle_scene(white_material());
    animated.animations = vec![Animation {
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
    let playback = AnimationPlayback::new(0, Time::new(1, 2).expect("0.5 seconds"));
    assert_cpu_gpu_match(
        &renderer,
        "animation playback",
        &animated,
        &camera,
        &render_options,
        Some(&playback),
        2,
    );
}