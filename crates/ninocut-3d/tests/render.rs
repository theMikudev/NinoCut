use std::f32::consts::FRAC_PI_3;

use ninocut_3d::{
    Aabb, AlphaMode, Image, ImageFormat, ImageSource, Light, LightKind, Lighting,
    LocalTransform, MagFilter, Material, Mat4, Mesh, Node, Primitive, PrimitiveMode, Quat,
    RenderErrorCode, RenderOptions, Sampler, Scene, Scene3D, Skin, Texture, TextureRef, Trs,
    Vec2, Vec3, ViewCamera, WrappingMode, import_bytes, render_scene,
};
use ninocut_core::Color;
use ninocut_render::Frame;

const SIZE: u32 = 64;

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

fn orthographic_camera() -> ViewCamera {
    ViewCamera::orthographic(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        Vec3::new(0.0, 1.0, 0.0),
        1.0,
        1.0,
        0.1,
        100.0,
    )
    .expect("valid orthographic camera")
}

fn unlit_white() -> Lighting {
    Lighting {
        ambient: Color::WHITE,
        use_scene_lights: false,
        key_light: None,
        intensity_scale: 1.0,
    }
}

fn dark_ambient() -> Lighting {
    Lighting {
        ambient: Color::new(0.0, 0.0, 0.0, 1.0),
        use_scene_lights: true,
        key_light: None,
        intensity_scale: 1.0,
    }
}

fn options(lighting: Lighting) -> RenderOptions {
    RenderOptions::new(SIZE, SIZE)
        .with_background(Color::BLACK)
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
    uv: Option<Vec<Vec2>>,
) -> Primitive {
    let count = positions.len();
    let bounds = Aabb::from_points(positions.iter().copied());
    Primitive {
        positions,
        normals: vec![Vec3::new(0.0, 0.0, 1.0); count],
        tex_coords: uv.map(|uv| vec![uv]).unwrap_or_default(),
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
        Some(vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(0.0, 1.0),
        ]),
    );
    let mut scene = Scene3D {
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
    };
    scene.asset.version = "2.0".to_string();
    scene
}

fn render(scene: &Scene3D, camera: &ViewCamera, options: &RenderOptions) -> ninocut_3d::RenderOutput {
    render_scene(scene, camera, options).expect("render succeeds")
}

fn center(frame: &Frame) -> [u8; 4] {
    frame.pixel(SIZE / 2, SIZE / 2).expect("center pixel")
}

fn pixel_at(frame: &Frame, camera: &ViewCamera, point: Vec3) -> [u8; 4] {
    let projected = camera
        .project_to_screen(SIZE, SIZE, point)
        .expect("point is visible");
    frame
        .pixel(projected.x as u32, projected.y as u32)
        .expect("projected pixel")
}

fn assert_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8) {
    for channel in 0..4 {
        let difference = i32::from(actual[channel]) - i32::from(expected[channel]);
        assert!(
            difference.unsigned_abs() <= u32::from(tolerance),
            "pixel {actual:?} differs from {expected:?} in channel {channel}"
        );
    }
}

fn add_directional_light(scene: &mut Scene3D, rotation: Quat) {
    scene.lights = vec![Light {
        name: None,
        color: Vec3::new(1.0, 1.0, 1.0),
        intensity: 1.0,
        range: None,
        kind: LightKind::Directional,
    }];
    let mut node = empty_node(
        LocalTransform::Trs(Trs {
            translation: Vec3::ZERO,
            rotation,
            scale: Vec3::ONE,
        }),
        None,
    );
    node.light = Some(0);
    let index = scene.nodes.len();
    scene.nodes.push(node);
    scene.scenes[0].nodes.push(index);
}

#[test]
fn renders_indexed_triangle_into_the_expected_pixels() {
    let scene = triangle_scene(white_material());
    let camera = perspective_camera();
    let output = render(&scene, &camera, &options(unlit_white()));

    assert_eq!(center(&output.frame), [255, 255, 255, 255]);
    assert_eq!(output.frame.pixel(1, 1), Some([0, 0, 0, 255]));
    assert_eq!(output.report.triangles_submitted, 1);
    assert_eq!(output.report.triangles_rasterized, 1);
    assert!(output.report.fragments_written > 100);
    assert_eq!(output.report.mesh_instances, 1);
    assert_eq!(output.frame.width(), SIZE);
    assert_eq!(output.frame.height(), SIZE);
}

#[test]
fn non_indexed_primitives_use_sequential_indices() {
    let mut scene = triangle_scene(white_material());
    let primitive = &mut scene.meshes[0].primitives[0];
    primitive.indexed = false;
    primitive.indices = vec![0, 1, 2];
    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&output.frame), [255, 255, 255, 255]);
}

#[test]
fn depth_buffer_keeps_the_nearer_triangle() {
    let near_primitive = triangle_primitive(
        vec![
            Vec3::new(-0.5, -0.5, 0.0),
            Vec3::new(0.5, -0.5, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
        ],
        vec![0, 1, 2],
        Some(1),
        None,
    );
    let far_primitive = triangle_primitive(
        vec![
            Vec3::new(-1.0, -1.0, 0.0),
            Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        ],
        vec![0, 1, 2],
        Some(0),
        None,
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

    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    let pixel = center(&output.frame);
    assert!(pixel[2] > 200, "near blue triangle should win: {pixel:?}");
    assert!(pixel[0] < 50, "far red triangle must be hidden: {pixel:?}");
}

#[test]
fn orthographic_camera_renders_without_perspective_shrink() {
    let scene = triangle_scene(white_material());
    let camera = orthographic_camera();
    let output = render(&scene, &camera, &options(unlit_white()));
    assert_eq!(center(&output.frame), [255, 255, 255, 255]);

    // The same world-space x extent projects to the same pixel width at two
    // depths under an orthographic camera.
    let near = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(0.5, 0.0, 1.0))
        .expect("near point");
    let far = camera
        .project_to_screen(SIZE, SIZE, Vec3::new(0.5, 0.0, -1.0))
        .expect("far point");
    assert!((near.x - far.x).abs() < 1.0e-4);
}

#[test]
fn parent_transforms_move_child_meshes() {
    let primitive = triangle_primitive(
        vec![
            Vec3::new(-0.2, -0.2, 0.0),
            Vec3::new(0.2, -0.2, 0.0),
            Vec3::new(0.0, 0.2, 0.0),
        ],
        vec![0, 1, 2],
        Some(0),
        None,
    );
    let mut parent = empty_node(LocalTransform::default(), None);
    parent.children = vec![1];
    parent.local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.6, 0.0, 0.0),
        ..Trs::identity()
    });
    let child = empty_node(LocalTransform::default(), Some(0));

    let scene = Scene3D {
        nodes: vec![parent, child],
        meshes: vec![Mesh {
            name: None,
            primitives: vec![primitive],
            weights: None,
        }],
        materials: vec![white_material()],
        scenes: vec![Scene {
            name: None,
            nodes: vec![0],
        }],
        default_scene: Some(0),
        ..Scene3D::default()
    };

    let camera = perspective_camera();
    let output = render(&scene, &camera, &options(unlit_white()));
    assert_eq!(
        pixel_at(&output.frame, &camera, Vec3::new(0.6, -0.05, 0.0)),
        [255, 255, 255, 255]
    );
    assert_eq!(
        pixel_at(&output.frame, &camera, Vec3::new(0.0, 0.0, 0.0)),
        [0, 0, 0, 255]
    );
}

#[test]
fn hidden_nodes_and_their_subtrees_are_skipped() {
    let scene = triangle_scene(white_material());
    let hidden = options(unlit_white()).hide_node(0);
    let output = render(&scene, &perspective_camera(), &hidden);
    assert_eq!(center(&output.frame), [0, 0, 0, 255]);
    assert_eq!(output.report.mesh_instances, 0);
}

#[test]
fn back_face_culling_can_be_disabled() {
    let mut scene = triangle_scene(white_material());
    scene.meshes[0].primitives[0].indices = vec![0, 2, 1];

    let culled = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&culled.frame), [0, 0, 0, 255]);
    assert!(culled.report.triangles_culled > 0);

    let visible = render(
        &scene,
        &perspective_camera(),
        &options(unlit_white()).with_cull(ninocut_3d::CullMode::None),
    );
    assert_eq!(center(&visible.frame), [255, 255, 255, 255]);
}

#[test]
fn double_sided_materials_draw_back_faces() {
    let mut scene = triangle_scene(white_material());
    scene.materials[0].double_sided = true;
    scene.meshes[0].primitives[0].indices = vec![0, 2, 1];
    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&output.frame), [255, 255, 255, 255]);
}

#[test]
fn material_color_and_alpha_modes_are_applied() {
    let mut scene = triangle_scene(red_material());
    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&output.frame), [255, 0, 0, 255]);

    scene.materials[0].base_color_factor = [1.0, 0.0, 0.0, 0.5];
    scene.materials[0].alpha_mode = AlphaMode::Blend;
    let mut blend_options = options(unlit_white());
    blend_options.background = Color::new(0.5, 0.5, 0.5, 1.0);
    let blended = render(&scene, &perspective_camera(), &blend_options);
    let expected = Color::new(0.75, 0.25, 0.25, 1.0).to_srgba8();
    assert_near(center(&blended.frame), expected, 1);

    scene.materials[0].alpha_mode = AlphaMode::Mask;
    scene.materials[0].alpha_cutoff = Some(0.75);
    let masked = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&masked.frame), [0, 0, 0, 255]);

    scene.materials[0].alpha_cutoff = Some(0.25);
    let kept = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&kept.frame), [255, 0, 0, 255]);
}

#[test]
fn directional_lights_light_surfaces_facing_them() {
    let mut scene = triangle_scene(red_material());
    add_directional_light(&mut scene, Quat::IDENTITY);
    let lit = render(&scene, &perspective_camera(), &options(dark_ambient()));
    assert_eq!(center(&lit.frame), [255, 0, 0, 255]);
    assert_eq!(lit.report.directional_lights, 1);

    // Rotate the light node 180 degrees around Y: it now travels +Z, parallel
    // to and away from the +Z surface normal.
    let mut away = triangle_scene(red_material());
    add_directional_light(&mut away, Quat::new(0.0, 1.0, 0.0, 0.0));
    let unlit = render(&away, &perspective_camera(), &options(dark_ambient()));
    assert_eq!(center(&unlit.frame), [0, 0, 0, 255]);
}

#[test]
fn emissive_materials_are_visible_without_lights() {
    let mut material = red_material();
    material.base_color_factor = [0.0, 0.0, 0.0, 1.0];
    material.emissive_factor = Vec3::new(0.0, 1.0, 0.0);
    let scene = triangle_scene(material);
    let output = render(&scene, &perspective_camera(), &options(dark_ambient()));
    let pixel = center(&output.frame);
    assert!(pixel[1] > 250, "emissive green should show: {pixel:?}");
}

#[test]
fn near_and_far_planes_clip_geometry() {
    let mut behind = triangle_scene(white_material());
    behind.nodes[0].local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.0, 0.0, 10.0),
        ..Trs::identity()
    });
    let behind_output = render(&behind, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&behind_output.frame), [0, 0, 0, 255]);
    assert_eq!(behind_output.report.fragments_written, 0);

    let mut beyond = triangle_scene(white_material());
    beyond.nodes[0].local_transform = LocalTransform::Trs(Trs {
        translation: Vec3::new(0.0, 0.0, -150.0),
        ..Trs::identity()
    });
    let beyond_output = render(&beyond, &perspective_camera(), &options(unlit_white()));
    assert_eq!(beyond_output.report.fragments_written, 0);

    let mut crossing = triangle_scene(white_material());
    crossing.meshes[0].primitives[0].positions = vec![
        Vec3::new(-1.0, -1.0, 3.5),
        Vec3::new(1.0, -1.0, -1.0),
        Vec3::new(0.0, 1.0, -1.0),
    ];
    crossing.meshes[0].primitives[0].bounds =
        Aabb::from_points(crossing.meshes[0].primitives[0].positions.iter().copied());
    let crossing_output = render(&crossing, &perspective_camera(), &options(unlit_white()));
    assert!(crossing_output.report.triangles_clipped >= 1);
    assert!(
        crossing_output
            .frame
            .pixels()
            .chunks_exact(4)
            .any(|pixel| pixel[0] > 200),
        "a triangle crossing the near plane must still render"
    );
}

#[test]
fn skinning_evaluates_joint_and_inverse_bind_matrices() {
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
    let output = render(&scene, &camera, &options(unlit_white()));
    assert_eq!(
        pixel_at(&output.frame, &camera, Vec3::new(1.0, -0.05, 0.0)),
        [255, 255, 255, 255],
        "skinned triangle is shifted by the joint transform"
    );
    assert_eq!(
        pixel_at(&output.frame, &camera, Vec3::new(0.0, 0.0, 0.0)),
        [0, 0, 0, 255]
    );
    assert!(output.report.warnings.is_empty(), "{:?}", output.report.warnings);
}

fn red_blue_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer
            .write_image_data(&[
                255, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 255, 255,
            ])
            .expect("png data");
    }
    bytes
}

#[test]
fn base_color_textures_are_sampled_by_uv() {
    let mut scene = triangle_scene(white_material());
    scene.images = vec![Image {
        name: None,
        mime_type: Some("image/png".to_string()),
        format: ImageFormat::Png,
        bytes: Some(red_blue_png()),
        source: ImageSource::BufferView { buffer_view: 0 },
    }];
    scene.samplers = vec![Sampler {
        name: None,
        mag_filter: Some(MagFilter::Nearest),
        min_filter: None,
        wrap_s: WrappingMode::ClampToEdge,
        wrap_t: WrappingMode::ClampToEdge,
    }];
    scene.textures = vec![Texture {
        name: None,
        sampler: Some(0),
        source: Some(0),
    }];
    scene.materials[0].base_color_texture = Some(TextureRef {
        texture: 0,
        tex_coord: 0,
        scale: None,
        strength: None,
    });
    scene.meshes[0].primitives[0].tex_coords = vec![vec![
        Vec2::new(0.0, 0.5),
        Vec2::new(1.0, 0.5),
        Vec2::new(0.0, 0.5),
    ]];

    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    let left = output.frame.pixel(27, 35).expect("left pixel");
    let right = output.frame.pixel(36, 35).expect("right pixel");
    assert!(left[0] > 200 && left[2] < 60, "left should be red: {left:?}");
    assert!(right[2] > 200 && right[0] < 60, "right should be blue: {right:?}");
    assert!(
        output.report.warnings.is_empty(),
        "{:?}",
        output.report.warnings
    );
}

#[test]
fn identical_inputs_produce_identical_frames_and_reports() {
    let mut scene = triangle_scene(white_material());
    add_directional_light(&mut scene, Quat::IDENTITY);
    let camera = perspective_camera();
    let options = options(Lighting::default());

    let first = render(&scene, &camera, &options);
    let second = render(&scene, &camera, &options);
    assert_eq!(first.frame, second.frame);
    assert_eq!(first.frame.content_hash(), second.frame.content_hash());
    assert_eq!(first.report, second.report);
}

#[test]
fn rejects_invalid_cameras_with_typed_errors() {
    let scene = triangle_scene(white_material());
    let invalid = ViewCamera {
        eye: Vec3::ZERO,
        target: Vec3::ZERO,
        up: Vec3::new(0.0, 1.0, 0.0),
        projection: ninocut_3d::Projection::perspective(
            FRAC_PI_3,
            0.1,
            100.0,
            None,
        )
        .expect("valid projection"),
    };
    let error = render_scene(&scene, &invalid, &options(unlit_white())).unwrap_err();
    assert_eq!(error.code(), RenderErrorCode::InvalidCamera);
    assert!(error.message.contains("differ"));
}

fn data_uri(bytes: &[u8]) -> String {
    format!(
        "data:application/octet-stream;base64,{}",
        base64::encode(bytes)
    )
}

#[test]
fn imported_gltf_scene_renders_end_to_end() {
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
        "buffers": [ { "byteLength": 42, "uri": data_uri(&blob) } ],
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

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("glTF imports");
    let output = render(&scene, &perspective_camera(), &options(unlit_white()));
    assert_eq!(center(&output.frame), [255, 0, 0, 255]);
    assert_eq!(output.report.triangles_submitted, 1);
}