use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_3d::{
    import_bytes, import_path, AlphaMode, AnimationOutput, AnimationProperty, CameraProjection,
    ImageFormat, LightKind, LocalTransform, Mat4, PrimitiveMode, Vec3,
};
use serde_json::{json, Value};

fn align(blob: &mut Vec<u8>, alignment: usize) {
    while blob.len() % alignment != 0 {
        blob.push(0);
    }
}

fn push_vec3(blob: &mut Vec<u8>, values: &[[f32; 3]]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for value in values {
        for component in value {
            blob.extend_from_slice(&component.to_le_bytes());
        }
    }
    offset
}

fn push_vec2(blob: &mut Vec<u8>, values: &[[f32; 2]]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for value in values {
        for component in value {
            blob.extend_from_slice(&component.to_le_bytes());
        }
    }
    offset
}

fn push_vec4(blob: &mut Vec<u8>, values: &[[f32; 4]]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for value in values {
        for component in value {
            blob.extend_from_slice(&component.to_le_bytes());
        }
    }
    offset
}

fn push_u8x4(blob: &mut Vec<u8>, values: &[[u8; 4]]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for value in values {
        blob.extend_from_slice(value);
    }
    offset
}

fn push_u16(blob: &mut Vec<u8>, values: &[u16]) -> usize {
    align(blob, 2);
    let offset = blob.len();
    for value in values {
        blob.extend_from_slice(&value.to_le_bytes());
    }
    offset
}

fn push_f32(blob: &mut Vec<u8>, values: &[f32]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for value in values {
        blob.extend_from_slice(&value.to_le_bytes());
    }
    offset
}

fn push_mat4(blob: &mut Vec<u8>, values: &[[[f32; 4]; 4]]) -> usize {
    align(blob, 4);
    let offset = blob.len();
    for matrix in values {
        for column in matrix {
            for component in column {
                blob.extend_from_slice(&component.to_le_bytes());
            }
        }
    }
    offset
}

fn data_uri(bytes: &[u8]) -> String {
    format!(
        "data:application/octet-stream;base64,{}",
        base64::encode(bytes)
    )
}

struct TriangleFixture {
    bytes: Vec<u8>,
}

fn triangle_fixture() -> TriangleFixture {
    let mut blob = Vec::new();
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let normals = [[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
    let uvs = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]];
    let indices = [0u16, 1, 2];

    let positions_offset = push_vec3(&mut blob, &positions);
    let normals_offset = push_vec3(&mut blob, &normals);
    let uvs_offset = push_vec2(&mut blob, &uvs);
    let indices_offset = push_u16(&mut blob, &indices);
    align(&mut blob, 4);

    assert_eq!(positions_offset, 0);
    assert_eq!(normals_offset, 36);
    assert_eq!(uvs_offset, 72);
    assert_eq!(indices_offset, 96);
    assert_eq!(blob.len(), 104);

    TriangleFixture { bytes: blob }
}

fn triangle_json(buffer_uri: Option<String>) -> Value {
    let mut buffer = json!({ "byteLength": 104 });
    if let Some(uri) = buffer_uri {
        buffer["uri"] = Value::String(uri);
    }

    json!({
        "asset": {
            "version": "2.0",
            "generator": "ninocut-3d-test"
        },
        "scene": 0,
        "scenes": [
            { "name": "Main", "nodes": [2, 1] }
        ],
        "nodes": [
            {
                "name": "Triangle",
                "mesh": 0,
                "translation": [1.0, 2.0, 3.0]
            },
            {
                "name": "CameraNode",
                "camera": 0,
                "translation": [0.0, 0.0, 5.0]
            },
            {
                "name": "Root",
                "matrix": [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 0.0, 0.0, 1.0],
                "children": [0]
            }
        ],
        "meshes": [
            {
                "name": "TriMesh",
                "primitives": [
                    {
                        "attributes": {
                            "POSITION": 0,
                            "NORMAL": 1,
                            "TEXCOORD_0": 2
                        },
                        "indices": 3,
                        "material": 0
                    }
                ]
            }
        ],
        "materials": [
            {
                "name": "Red",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.8, 0.1, 0.1, 1.0],
                    "metallicFactor": 0.2,
                    "roughnessFactor": 0.7
                },
                "emissiveFactor": [0.01, 0.02, 0.03],
                "alphaMode": "MASK",
                "alphaCutoff": 0.5,
                "doubleSided": true
            }
        ],
        "cameras": [
            {
                "name": "Cam",
                "type": "perspective",
                "perspective": {
                    "aspectRatio": 1.777,
                    "yfov": std::f32::consts::FRAC_PI_4,
                    "znear": 0.1,
                    "zfar": 100.0
                }
            }
        ],
        "buffers": [buffer],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 72, "byteLength": 24 },
            { "buffer": 0, "byteOffset": 96, "byteLength": 6 }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [1.0, 1.0, 0.0]
            },
            {
                "bufferView": 1,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3"
            },
            {
                "bufferView": 2,
                "componentType": 5126,
                "count": 3,
                "type": "VEC2"
            },
            {
                "bufferView": 3,
                "componentType": 5123,
                "count": 3,
                "type": "SCALAR",
                "min": [0],
                "max": [2]
            }
        ]
    })
}

fn build_glb(json_bytes: &[u8], bin: &[u8]) -> Vec<u8> {
    let mut json_chunk = json_bytes.to_vec();
    while json_chunk.len() % 4 != 0 {
        json_chunk.push(b' ');
    }
    let mut bin_chunk = bin.to_vec();
    while bin_chunk.len() % 4 != 0 {
        bin_chunk.push(0);
    }

    let total = 12 + 8 + json_chunk.len() + 8 + bin_chunk.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_chunk.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_chunk);
    glb.extend_from_slice(&(bin_chunk.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin_chunk);
    assert_eq!(glb.len(), total);
    glb
}

#[test]
fn imports_minimal_triangle_asset() {
    let fixture = triangle_fixture();
    let json = triangle_json(Some(data_uri(&fixture.bytes)));
    let bytes = serde_json::to_vec(&json).unwrap();

    let scene = import_bytes(&bytes, None).expect("minimal triangle asset imports");

    assert_eq!(scene.asset.version, "2.0");
    assert_eq!(scene.asset.generator.as_deref(), Some("ninocut-3d-test"));
    assert_eq!(scene.default_scene, Some(0));
    assert_eq!(scene.scenes.len(), 1);
    assert_eq!(scene.scenes[0].name.as_deref(), Some("Main"));
    assert_eq!(scene.scenes[0].nodes, vec![2, 1]);
    assert_eq!(scene.nodes.len(), 3);
    assert_eq!(scene.nodes[0].parent, Some(2));
    assert_eq!(scene.nodes[2].children, vec![0]);
    assert!(matches!(
        scene.nodes[2].local_transform,
        LocalTransform::Matrix { .. }
    ));
    assert!(matches!(
        scene.nodes[0].local_transform,
        LocalTransform::Trs(_)
    ));

    let world = scene.node_world_transform(0).unwrap();
    assert_eq!(world.transform_point(Vec3::ZERO), Vec3::new(11.0, 2.0, 3.0));

    assert_eq!(scene.meshes.len(), 1);
    let primitive = &scene.meshes[0].primitives[0];
    assert_eq!(primitive.positions.len(), 3);
    assert_eq!(primitive.positions[1], Vec3::new(1.0, 0.0, 0.0));
    assert_eq!(primitive.normals[0], Vec3::new(0.0, 0.0, 1.0));
    assert_eq!(primitive.tex_coords.len(), 1);
    assert_eq!(primitive.tex_coords[0][2].to_array(), [0.0, 1.0]);
    assert_eq!(primitive.indices, vec![0, 1, 2]);
    assert!(primitive.indexed);
    assert_eq!(primitive.mode, PrimitiveMode::Triangles);
    assert_eq!(primitive.material, Some(0));
    assert_eq!(primitive.bounds.min, Vec3::ZERO);
    assert_eq!(primitive.bounds.max, Vec3::new(1.0, 1.0, 0.0));

    assert_eq!(scene.materials.len(), 1);
    let material = &scene.materials[0];
    assert_eq!(material.name.as_deref(), Some("Red"));
    assert_eq!(material.base_color_factor, [0.8, 0.1, 0.1, 1.0]);
    assert_eq!(material.metallic_factor, 0.2);
    assert_eq!(material.roughness_factor, 0.7);
    assert_eq!(material.emissive_factor, Vec3::new(0.01, 0.02, 0.03));
    assert_eq!(material.alpha_mode, AlphaMode::Mask);
    assert_eq!(material.alpha_cutoff, Some(0.5));
    assert!(material.double_sided);
    assert!(material.base_color_texture.is_none());

    assert_eq!(scene.cameras.len(), 1);
    assert_eq!(scene.nodes[1].camera, Some(0));
    match scene.cameras[0].projection {
        CameraProjection::Perspective {
            aspect_ratio,
            yfov,
            zfar,
            znear,
        } => {
            assert_eq!(aspect_ratio, Some(1.777));
            assert!((yfov - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
            assert_eq!(zfar, Some(100.0));
            assert_eq!(znear, 0.1);
        }
        other => panic!("expected perspective camera, got {other:?}"),
    }

    let summary = scene.summary();
    assert_eq!(summary.node_count, 3);
    assert_eq!(summary.mesh_count, 1);
    assert_eq!(summary.primitive_count, 1);
    assert_eq!(summary.material_count, 1);
    assert_eq!(summary.camera_count, 1);
    assert_eq!(summary.animation_count, 0);
    assert_eq!(summary.default_scene, Some(0));
    assert_eq!(summary.root_node_count, 2);
    assert_eq!(summary.missing_resources.len(), 0);
    let bounds = summary.bounds.expect("model bounds");
    assert_eq!(bounds.min, Vec3::new(11.0, 2.0, 3.0));
    assert_eq!(bounds.max, Vec3::new(12.0, 3.0, 3.0));

    let summary_json = serde_json::to_value(&summary).unwrap();
    assert_eq!(summary_json["node_count"], 3);
    assert_eq!(summary_json["bounds"]["min"]["x"], 11.0);
}

#[test]
fn imports_orthographic_camera() {
    let fixture = triangle_fixture();
    let mut json = triangle_json(Some(data_uri(&fixture.bytes)));
    json["cameras"] = json!([
        {
            "name": "Perspective",
            "type": "perspective",
            "perspective": { "yfov": 0.8, "znear": 0.1, "zfar": 50.0 }
        },
        {
            "name": "Ortho",
            "type": "orthographic",
            "orthographic": { "xmag": 2.0, "ymag": 1.0, "zfar": 50.0, "znear": 0.1 }
        }
    ]);

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("camera asset imports");
    assert_eq!(scene.cameras.len(), 2);
    assert_eq!(scene.cameras[1].name.as_deref(), Some("Ortho"));
    match scene.cameras[1].projection {
        CameraProjection::Orthographic {
            xmag,
            ymag,
            zfar,
            znear,
        } => {
            assert_eq!(xmag, 2.0);
            assert_eq!(ymag, 1.0);
            assert_eq!(zfar, 50.0);
            assert_eq!(znear, 0.1);
        }
        other => panic!("expected orthographic camera, got {other:?}"),
    }
}

#[test]
fn imports_glb_container() {
    let fixture = triangle_fixture();
    let json = triangle_json(None);
    let glb = build_glb(&serde_json::to_vec(&json).unwrap(), &fixture.bytes);

    let scene = import_bytes(&glb, None).expect("GLB imports");
    assert_eq!(scene.meshes[0].primitives[0].indices, vec![0, 1, 2]);
    assert_eq!(scene.buffers.len(), 1);
    assert_eq!(scene.buffers[0].byte_length, 104);
    assert!(scene.buffers[0].uri.is_none());
}

#[test]
fn rejects_malformed_documents_and_glb_containers() {
    let malformed = import_bytes(b"{ \"asset\": ", None).unwrap_err();
    assert_eq!(
        malformed.code(),
        ninocut_3d::ImportErrorCode::MalformedDocument
    );

    let truncated = import_bytes(b"glTF", None).unwrap_err();
    assert_eq!(
        truncated.code(),
        ninocut_3d::ImportErrorCode::MalformedGlb
    );

    let mut zero_length = Vec::new();
    zero_length.extend_from_slice(b"glTF");
    zero_length.extend_from_slice(&2u32.to_le_bytes());
    zero_length.extend_from_slice(&0u32.to_le_bytes());
    let zero_length_error = import_bytes(&zero_length, None).unwrap_err();
    assert_eq!(
        zero_length_error.code(),
        ninocut_3d::ImportErrorCode::MalformedGlb
    );

    let fixture = triangle_fixture();
    let json = triangle_json(None);
    let glb = build_glb(&serde_json::to_vec(&json).unwrap(), &fixture.bytes);
    let truncated_glb = import_bytes(&glb[..12], None).unwrap_err();
    assert_eq!(
        truncated_glb.code(),
        ninocut_3d::ImportErrorCode::MalformedGlb
    );
}

#[test]
fn rejects_missing_and_escaping_external_buffers() {
    let json = triangle_json(Some("missing.bin".to_string()));
    let bytes = serde_json::to_vec(&json).unwrap();
    let missing = import_bytes(&bytes, Some(Path::new("."))).unwrap_err();
    assert_eq!(missing.code(), ninocut_3d::ImportErrorCode::MissingBuffer);
    assert!(missing.message.contains("missing.bin"));

    let json = triangle_json(Some("../outside.bin".to_string()));
    let bytes = serde_json::to_vec(&json).unwrap();
    let escaping = import_bytes(&bytes, Some(Path::new("."))).unwrap_err();
    assert_eq!(
        escaping.code(),
        ninocut_3d::ImportErrorCode::InvalidBuffer
    );
}

#[test]
fn rejects_invalid_accessors_and_unsupported_extensions() {
    let fixture = triangle_fixture();
    let mut json = triangle_json(Some(data_uri(&fixture.bytes)));
    json["accessors"][0]["byteOffset"] = json!(400);
    let bytes = serde_json::to_vec(&json).unwrap();
    let invalid = import_bytes(&bytes, None).unwrap_err();
    assert_eq!(
        invalid.code(),
        ninocut_3d::ImportErrorCode::InvalidAccessor
    );
    assert_eq!(invalid.context.as_ref().and_then(|ctx| ctx.accessor), Some(0));

    let mut json = triangle_json(Some(data_uri(&fixture.bytes)));
    json["extensionsRequired"] = json!(["EXT_meshopt_compression"]);
    let bytes = serde_json::to_vec(&json).unwrap();
    let unsupported = import_bytes(&bytes, None).unwrap_err();
    assert_eq!(
        unsupported.code(),
        ninocut_3d::ImportErrorCode::UnsupportedExtension
    );
}

fn unique_temp_dir() -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "ninocut-3d-test-{}-{counter}",
        std::process::id()
    ))
}

#[test]
fn import_path_resolves_external_buffers_relative_to_the_asset() {
    let directory = unique_temp_dir();
    std::fs::create_dir_all(&directory).unwrap();

    let fixture = triangle_fixture();
    std::fs::write(directory.join("tri.bin"), &fixture.bytes).unwrap();
    let json = triangle_json(Some("tri.bin".to_string()));
    let gltf_path = directory.join("tri.gltf");
    std::fs::write(&gltf_path, serde_json::to_vec(&json).unwrap()).unwrap();

    let scene = import_path(&gltf_path).expect("external buffer imports");
    assert_eq!(scene.meshes[0].primitives[0].indices, vec![0, 1, 2]);
    assert_eq!(
        scene.buffers[0].uri.as_deref(),
        Some("tri.bin")
    );

    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn import_path_reports_missing_files() {
    let path = unique_temp_dir().join("missing.gltf");
    let error = import_path(&path).unwrap_err();
    assert_eq!(error.code(), ninocut_3d::ImportErrorCode::NotFound);
}

fn skin_animation_blob() -> Vec<u8> {
    let mut blob = Vec::new();
    let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let joints = [[0u8, 1, 0, 0], [0, 1, 0, 0], [0, 1, 0, 0]];
    let weights = [
        [1.0f32, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ];
    let indices = [0u16, 1, 2];
    let identity = [
        [1.0f32, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let inverse_bind = [identity, identity];
    let times = [0.0f32, 0.5, 1.0];
    let translations = [[0.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0]];
    let rotations = [
        [0.0f32, 0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0, 1.0],
    ];

    assert_eq!(push_vec3(&mut blob, &positions), 0);
    assert_eq!(push_u8x4(&mut blob, &joints), 36);
    assert_eq!(push_vec4(&mut blob, &weights), 48);
    assert_eq!(push_u16(&mut blob, &indices), 96);
    align(&mut blob, 4);
    assert_eq!(push_mat4(&mut blob, &inverse_bind), 104);
    assert_eq!(push_f32(&mut blob, &times), 232);
    assert_eq!(push_vec3(&mut blob, &translations), 244);
    assert_eq!(push_vec4(&mut blob, &rotations), 280);
    align(&mut blob, 4);
    assert_eq!(blob.len(), 328);
    blob
}

#[test]
fn imports_skin_animation_and_punctual_light() {
    let blob = skin_animation_blob();
    let json = json!({
        "asset": { "version": "2.0" },
        "extensionsUsed": ["KHR_lights_punctual"],
        "extensionsRequired": ["KHR_lights_punctual"],
        "extensions": {
            "KHR_lights_punctual": {
                "lights": [
                    {
                        "name": "Key",
                        "type": "point",
                        "color": [1.0, 0.5, 0.25],
                        "intensity": 10.0,
                        "range": 5.0
                    },
                    {
                        "name": "Sun",
                        "type": "directional",
                        "color": [1.0, 1.0, 1.0],
                        "intensity": 2.0
                    },
                    {
                        "name": "Cone",
                        "type": "spot",
                        "color": [0.25, 0.5, 1.0],
                        "intensity": 5.0,
                        "spot": {
                            "innerConeAngle": 0.1,
                            "outerConeAngle": 0.5
                        }
                    }
                ]
            }
        },
        "scene": 0,
        "scenes": [ { "nodes": [0] } ],
        "nodes": [
            {
                "name": "Skinned",
                "mesh": 0,
                "skin": 0,
                "children": [1]
            },
            {
                "name": "JointA",
                "children": [2]
            },
            {
                "name": "JointB",
                "translation": [0.0, 1.0, 0.0],
                "extensions": { "KHR_lights_punctual": { "light": 0 } }
            }
        ],
        "meshes": [
            {
                "primitives": [
                    {
                        "attributes": {
                            "POSITION": 0,
                            "JOINTS_0": 1,
                            "WEIGHTS_0": 2
                        },
                        "indices": 3
                    }
                ]
            }
        ],
        "skins": [
            {
                "name": "Rig",
                "joints": [1, 2],
                "skeleton": 1,
                "inverseBindMatrices": 4
            }
        ],
        "animations": [
            {
                "name": "Idle",
                "channels": [
                    { "sampler": 0, "target": { "node": 1, "path": "translation" } },
                    { "sampler": 1, "target": { "node": 2, "path": "rotation" } }
                ],
                "samplers": [
                    { "input": 5, "output": 6, "interpolation": "LINEAR" },
                    { "input": 5, "output": 7, "interpolation": "LINEAR" }
                ]
            }
        ],
        "buffers": [
            { "byteLength": 328, "uri": data_uri(&blob) }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 12 },
            { "buffer": 0, "byteOffset": 48, "byteLength": 48 },
            { "buffer": 0, "byteOffset": 96, "byteLength": 6 },
            { "buffer": 0, "byteOffset": 104, "byteLength": 128 },
            { "buffer": 0, "byteOffset": 232, "byteLength": 12 },
            { "buffer": 0, "byteOffset": 244, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 280, "byteLength": 48 }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [1.0, 1.0, 0.0]
            },
            {
                "bufferView": 1,
                "componentType": 5121,
                "count": 3,
                "type": "VEC4"
            },
            {
                "bufferView": 2,
                "componentType": 5126,
                "count": 3,
                "type": "VEC4"
            },
            {
                "bufferView": 3,
                "componentType": 5123,
                "count": 3,
                "type": "SCALAR"
            },
            {
                "bufferView": 4,
                "componentType": 5126,
                "count": 2,
                "type": "MAT4"
            },
            {
                "bufferView": 5,
                "componentType": 5126,
                "count": 3,
                "type": "SCALAR",
                "min": [0.0],
                "max": [1.0]
            },
            {
                "bufferView": 6,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3"
            },
            {
                "bufferView": 7,
                "componentType": 5126,
                "count": 3,
                "type": "VEC4"
            }
        ]
    });

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("skin asset imports");

    assert_eq!(scene.nodes[0].skin, Some(0));
    assert_eq!(scene.nodes[1].parent, Some(0));
    assert_eq!(scene.nodes[2].parent, Some(1));
    assert_eq!(scene.nodes[0].children, vec![1]);

    let primitive = &scene.meshes[0].primitives[0];
    assert_eq!(primitive.joints_0.as_ref().unwrap()[0], [0, 1, 0, 0]);
    assert_eq!(primitive.weights_0.as_ref().unwrap()[0], [1.0, 0.0, 0.0, 0.0]);

    assert_eq!(scene.skins.len(), 1);
    let skin = &scene.skins[0];
    assert_eq!(skin.name.as_deref(), Some("Rig"));
    assert_eq!(skin.joints, vec![1, 2]);
    assert_eq!(skin.skeleton, Some(1));
    assert_eq!(skin.inverse_bind_matrices.len(), 2);
    assert_eq!(skin.inverse_bind_matrices[0], Mat4::identity());

    assert_eq!(scene.animations.len(), 1);
    let animation = &scene.animations[0];
    assert_eq!(animation.name.as_deref(), Some("Idle"));
    assert_eq!(animation.channels.len(), 2);
    assert_eq!(animation.channels[0].node, 1);
    assert_eq!(animation.channels[0].property, AnimationProperty::Translation);
    assert_eq!(animation.channels[1].node, 2);
    assert_eq!(animation.channels[1].property, AnimationProperty::Rotation);
    assert_eq!(animation.samplers.len(), 2);
    assert_eq!(animation.samplers[0].input, vec![0.0, 0.5, 1.0]);
    match &animation.samplers[0].output {
        AnimationOutput::Translations { values } => {
            assert_eq!(values.len(), 3);
            assert_eq!(values[0], Vec3::ZERO);
            assert_eq!(values[1], Vec3::new(0.0, 1.0, 0.0));
            assert_eq!(values[2], Vec3::new(0.0, 2.0, 0.0));
        }
        other => panic!("expected translations, got {other:?}"),
    }
    match &animation.samplers[1].output {
        AnimationOutput::Rotations { values } => {
            assert_eq!(values.len(), 3);
            assert_eq!(values[0].to_array(), [0.0, 0.0, 0.0, 1.0]);
        }
        other => panic!("expected rotations, got {other:?}"),
    }

    assert_eq!(scene.lights.len(), 3);
    assert_eq!(scene.nodes[2].light, Some(0));
    assert_eq!(scene.lights[0].name.as_deref(), Some("Key"));
    assert_eq!(scene.lights[0].kind, LightKind::Point);
    assert_eq!(scene.lights[0].color, Vec3::new(1.0, 0.5, 0.25));
    assert_eq!(scene.lights[0].intensity, 10.0);
    assert_eq!(scene.lights[0].range, Some(5.0));
    assert_eq!(scene.lights[1].kind, LightKind::Directional);
    match scene.lights[2].kind {
        LightKind::Spot {
            inner_cone_angle,
            outer_cone_angle,
        } => {
            assert!((inner_cone_angle - 0.1).abs() < 1e-6);
            assert!((outer_cone_angle - 0.5).abs() < 1e-6);
        }
        other => panic!("expected spot light, got {other:?}"),
    }

    let summary = scene.summary();
    assert_eq!(summary.skin_count, 1);
    assert_eq!(summary.animation_count, 1);
    assert_eq!(summary.light_count, 3);
    assert_eq!(summary.camera_count, 0);
}

#[test]
fn imports_cubic_spline_animation_values() {
    let mut blob = Vec::new();
    let times = [0.0f32, 0.5, 1.0];
    let output = [
        [0.0f32, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 3.0, 0.0],
        [0.0, 0.0, 0.0],
    ];
    assert_eq!(push_f32(&mut blob, &times), 0);
    assert_eq!(push_vec3(&mut blob, &output), 12);
    assert_eq!(blob.len(), 120);

    let json = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [ { "nodes": [0] } ],
        "nodes": [ { "name": "Animated" } ],
        "animations": [
            {
                "samplers": [
                    {
                        "input": 0,
                        "output": 1,
                        "interpolation": "CUBICSPLINE"
                    }
                ],
                "channels": [
                    {
                        "sampler": 0,
                        "target": { "node": 0, "path": "translation" }
                    }
                ]
            }
        ],
        "buffers": [
            { "byteLength": 120, "uri": data_uri(&blob) }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 12 },
            { "buffer": 0, "byteOffset": 12, "byteLength": 108 }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "SCALAR",
                "min": [0.0],
                "max": [1.0]
            },
            {
                "bufferView": 1,
                "componentType": 5126,
                "count": 9,
                "type": "VEC3"
            }
        ]
    });

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("cubic asset imports");
    let sampler = &scene.animations[0].samplers[0];
    assert_eq!(sampler.interpolation, ninocut_3d::AnimationInterpolation::CubicSpline);
    assert_eq!(sampler.input, vec![0.0, 0.5, 1.0]);
    match &sampler.output {
        AnimationOutput::Translations { values } => {
            assert_eq!(values.len(), 9);
            assert_eq!(values[1], Vec3::new(0.0, 1.0, 0.0));
            assert_eq!(values[7], Vec3::new(0.0, 3.0, 0.0));
        }
        other => panic!("expected translations, got {other:?}"),
    }
}

#[test]
fn imports_embedded_image_bytes_and_sampler_metadata() {
    let image_bytes = [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
    let json = json!({
        "asset": { "version": "2.0" },
        "buffers": [
            { "byteLength": 12, "uri": data_uri(&image_bytes) }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 12 }
        ],
        "images": [
            { "name": "Pixel", "bufferView": 0, "mimeType": "image/png" }
        ],
        "textures": [
            { "source": 0, "sampler": 0 }
        ],
        "samplers": [
            { "magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33648 }
        ]
    });

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("image asset imports");
    assert_eq!(scene.images.len(), 1);
    assert_eq!(scene.images[0].name.as_deref(), Some("Pixel"));
    assert_eq!(scene.images[0].mime_type.as_deref(), Some("image/png"));
    assert_eq!(scene.images[0].format, ImageFormat::Png);
    assert_eq!(scene.images[0].bytes.as_deref(), Some(image_bytes.as_slice()));
    assert_eq!(scene.textures.len(), 1);
    assert_eq!(scene.textures[0].source, Some(0));
    assert_eq!(scene.textures[0].sampler, Some(0));
    assert_eq!(scene.samplers.len(), 1);
    assert!(scene.samplers[0].mag_filter.is_some());
    assert!(scene.samplers[0].min_filter.is_some());
}

#[test]
fn records_missing_external_images_without_failing() {
    let fixture = triangle_fixture();
    let mut json = triangle_json(Some(data_uri(&fixture.bytes)));
    json["images"] = json!([{ "uri": "missing.png" }]);
    json["textures"] = json!([{ "source": 0, "sampler": 0 }]);
    json["samplers"] = json!([{ "magFilter": 9729, "wrapS": 33071, "wrapT": 33648 }]);
    json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] =
        json!({ "index": 0, "texCoord": 0 });

    let scene = import_bytes(&serde_json::to_vec(&json).unwrap(), None).expect("import succeeds");
    assert_eq!(scene.images.len(), 1);
    assert!(scene.images[0].bytes.is_none());
    assert_eq!(scene.images[0].format, ImageFormat::Png);
    assert_eq!(
        scene.materials[0]
            .base_color_texture
            .as_ref()
            .map(|texture| texture.texture),
        Some(0)
    );
    assert_eq!(scene.samplers[0].mag_filter, Some(ninocut_3d::MagFilter::Linear));
    let summary = scene.summary();
    assert_eq!(summary.missing_resources.len(), 1);
    assert_eq!(summary.missing_resources[0].code, "missing_external_resource");
}