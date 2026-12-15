//! glTF 2.0 and GLB importer.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::mem;
use std::path::{Component, Path};

use gltf::accessor::{DataType, Dimensions, Item};
use gltf::json::validation::Error as ValidationError;
use gltf::{Gltf, Semantic};
use ninocut_core::{Vec2, Vec3};

use crate::error::{ImportContext, ImportError, ImportErrorCode};
use crate::math::{Aabb, LocalTransform, Mat4, Quat, Trs};
use crate::model::{
    AlphaMode, Animation, AnimationChannel, AnimationInterpolation, AnimationOutput,
    AnimationProperty, AnimationSampler, AssetInfo, BufferInfo, Camera, CameraProjection,
    Diagnostic, DiagnosticSeverity, Image, ImageFormat, ImageSource, Light, LightKind, MagFilter,
    Material, Mesh, MinFilter, Node, Primitive, PrimitiveMode, Sampler, Scene, Scene3D, Skin,
    Texture, TextureRef, WrappingMode,
};

/// Import a glTF 2.0 or GLB 2.0 file from disk.
///
/// External buffers and images are resolved relative to the asset's directory.
pub fn import_path(path: impl AsRef<Path>) -> Result<Scene3D, ImportError> {
    let path = path.as_ref();
    let bytes = fs::read(path).map_err(|error| ImportError::io(path, &error))?;
    import_bytes(&bytes, path.parent())
}

/// Import glTF 2.0 JSON or a GLB 2.0 container from memory.
///
/// `base_dir` is used only for external relative URIs. When it is `None`,
/// external URIs are reported instead of read.
pub fn import_bytes(bytes: &[u8], base_dir: Option<&Path>) -> Result<Scene3D, ImportError> {
    if bytes.starts_with(b"glTF") {
        validate_glb_container(bytes)?;
    }

    let Gltf { document, blob } = Gltf::from_slice(bytes).map_err(map_gltf_error)?;
    build_scene(&document, blob, base_dir)
}

fn build_scene(
    document: &gltf::Document,
    blob: Option<Vec<u8>>,
    base_dir: Option<&Path>,
) -> Result<Scene3D, ImportError> {
    let root = document.as_json();
    let mut diagnostics = Vec::new();

    for extension in &root.extensions_required {
        if extension != "KHR_lights_punctual" {
            return Err(ImportError::new(
                ImportErrorCode::UnsupportedExtension,
                format!("required glTF extension `{extension}` is not supported"),
            ));
        }
    }

    let (buffer_bytes, buffers) = load_buffers(root, blob, base_dir)?;
    let images = load_images(root, &buffer_bytes, base_dir, &mut diagnostics)?;
    let textures = load_textures(root);
    let samplers = load_samplers(document);
    let materials = load_materials(document);
    let cameras = load_cameras(root)?;
    let lights = load_lights(document);
    let meshes = load_meshes(document, &buffer_bytes, &mut diagnostics)?;
    let nodes = load_nodes(document, root)?;

    let invalid_light = nodes
        .iter()
        .enumerate()
        .find_map(|(node_index, node)| {
            node.light
                .filter(|light| *light >= lights.len())
                .map(|light| (node_index, light))
        });
    if let Some((node_index, light)) = invalid_light {
        return Err(ImportError::new(
            ImportErrorCode::InvalidDocument,
            format!("node {node_index} references missing light {light}"),
        )
        .with_context(ImportContext::new().node(node_index)));
    }
    let (scenes, default_scene) = load_scenes(document, nodes.len())?;
    let skins = load_skins(document, &buffer_bytes)?;
    let animations = load_animations(document, &buffer_bytes)?;

    for extension in &root.extensions_used {
        if extension != "KHR_lights_punctual" {
            diagnostics.push(Diagnostic {
                severity: DiagnosticSeverity::Warning,
                code: "unsupported_extension_ignored".to_string(),
                message: format!(
                    "glTF extension `{extension}` is present but is not interpreted by this importer"
                ),
                context: None,
            });
        }
    }

    Ok(Scene3D {
        asset: AssetInfo {
            version: root.asset.version.clone(),
            generator: root.asset.generator.clone(),
            copyright: root.asset.copyright.clone(),
        },
        scenes,
        default_scene,
        nodes,
        meshes,
        materials,
        images,
        textures,
        samplers,
        cameras,
        lights,
        skins,
        animations,
        buffers,
        extensions_used: root.extensions_used.clone(),
        extensions_required: root.extensions_required.clone(),
        diagnostics,
    })
}

// ---------------------------------------------------------------------------
// Buffers and external resources
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum ResourceError {
    Missing(String),
    Io(String),
    Invalid(String),
}

impl fmt::Display for ResourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(message) | Self::Io(message) | Self::Invalid(message) => {
                formatter.write_str(message)
            }
        }
    }
}

struct LoadedResource {
    bytes: Vec<u8>,
    mime_type: Option<String>,
}

fn load_buffers(
    root: &gltf::json::Root,
    mut blob: Option<Vec<u8>>,
    base_dir: Option<&Path>,
) -> Result<(Vec<Vec<u8>>, Vec<BufferInfo>), ImportError> {
    let mut byte_buffers = Vec::with_capacity(root.buffers.len());
    let mut infos = Vec::with_capacity(root.buffers.len());

    for (index, buffer) in root.buffers.iter().enumerate() {
        let context = ImportContext::new().buffer(index);
        let byte_length = usize::try_from(buffer.byte_length.0).map_err(|_| {
            ImportError::new(
                ImportErrorCode::InvalidBuffer,
                format!("buffer {index} byte length exceeds this platform"),
            )
            .with_context(context.clone())
        })?;

        let mut data = match &buffer.uri {
            Some(uri) => load_resource(uri, base_dir)
                .map(|resource| resource.bytes)
                .map_err(|error| {
                    let code = match error {
                        ResourceError::Missing(_) => ImportErrorCode::MissingBuffer,
                        ResourceError::Io(_) | ResourceError::Invalid(_) => {
                            ImportErrorCode::InvalidBuffer
                        }
                    };
                    ImportError::new(
                        code,
                        format!("buffer {index} (`{uri}`) could not be loaded: {error}"),
                    )
                    .with_context(context.clone())
                })?,
            None => blob.take().ok_or_else(|| {
                ImportError::new(
                    ImportErrorCode::MissingBuffer,
                    format!("buffer {index} has no URI and the GLB file has no BIN chunk"),
                )
                .with_context(context.clone())
            })?,
        };

        if data.len() < byte_length {
            return Err(ImportError::new(
                ImportErrorCode::InvalidBuffer,
                format!(
                    "buffer {index} declares {byte_length} bytes but only {} were loaded",
                    data.len()
                ),
            )
            .with_context(context));
        }
        while data.len() % 4 != 0 {
            data.push(0);
        }

        byte_buffers.push(data);
        infos.push(BufferInfo {
            name: buffer.name.clone(),
            byte_length,
            uri: buffer.uri.clone(),
        });
    }

    Ok((byte_buffers, infos))
}

fn load_resource(uri: &str, base_dir: Option<&Path>) -> Result<LoadedResource, ResourceError> {
    if uri.starts_with("data:") {
        return decode_data_uri(uri);
    }
    if uri.contains(':') {
        return Err(ResourceError::Invalid(format!(
            "unsupported URI scheme in `{uri}`"
        )));
    }

    let decoded = percent_decode(uri)?;
    if decoded.contains('\0') {
        return Err(ResourceError::Invalid(
            "external URI contains a NUL byte".to_string(),
        ));
    }

    let relative = Path::new(&decoded);
    if relative.as_os_str().is_empty() {
        return Err(ResourceError::Invalid(
            "external URI is empty".to_string(),
        ));
    }
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(ResourceError::Invalid(format!(
            "external URI `{uri}` escapes the asset directory"
        )));
    }

    let Some(base_dir) = base_dir else {
        return Err(ResourceError::Missing(format!(
            "external URI `{uri}` needs an asset directory"
        )));
    };
    let full_path = base_dir.join(relative);
    match fs::read(&full_path) {
        Ok(bytes) => Ok(LoadedResource {
            bytes,
            mime_type: mime_from_extension(uri),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ResourceError::Missing(
            format!("file {} does not exist", full_path.display()),
        )),
        Err(error) => Err(ResourceError::Io(format!(
            "cannot read {}: {error}",
            full_path.display()
        ))),
    }
}

fn decode_data_uri(uri: &str) -> Result<LoadedResource, ResourceError> {
    let data = uri
        .strip_prefix("data:")
        .ok_or_else(|| ResourceError::Invalid("not a data URI".to_string()))?;
    let (header, payload) = data
        .split_once(',')
        .ok_or_else(|| ResourceError::Invalid("data URI has no payload separator".to_string()))?;

    let mut parameters = header.split(';');
    let mime_type = parameters
        .next()
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut is_base64 = false;
    for parameter in parameters {
        if parameter.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        }
    }
    if !is_base64 {
        return Err(ResourceError::Invalid(
            "only base64 data URIs are supported".to_string(),
        ));
    }

    let bytes = base64::decode(payload)
        .map_err(|error| ResourceError::Invalid(format!("invalid base64 payload: {error}")))?;
    Ok(LoadedResource { bytes, mime_type })
}

fn percent_decode(input: &str) -> Result<String, ResourceError> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] == b'%' {
            let first = bytes
                .get(index + 1)
                .copied()
                .and_then(hex_value)
                .ok_or_else(|| ResourceError::Invalid("invalid percent escape in URI".to_string()))?;
            let second = bytes
                .get(index + 2)
                .copied()
                .and_then(hex_value)
                .ok_or_else(|| ResourceError::Invalid("invalid percent escape in URI".to_string()))?;
            output.push(first * 16 + second);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }

    String::from_utf8(output)
        .map_err(|_| ResourceError::Invalid("URI is not valid UTF-8".to_string()))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn mime_from_extension(uri: &str) -> Option<String> {
    let extension = Path::new(uri).extension()?.to_str()?.to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ktx2" => "image/ktx2",
        _ => return None,
    };
    Some(mime.to_string())
}

// ---------------------------------------------------------------------------
// Images, textures, and samplers
// ---------------------------------------------------------------------------

fn load_images(
    root: &gltf::json::Root,
    buffers: &[Vec<u8>],
    base_dir: Option<&Path>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<Image>, ImportError> {
    let mut images = Vec::with_capacity(root.images.len());

    for (index, image) in root.images.iter().enumerate() {
        let context = ImportContext::new().image(index);
        let mut mime_type = image.mime_type.as_ref().map(|mime| mime.0.clone());
        let bytes;
        let source;

        if let Some(view_index) = image.buffer_view.as_ref().map(|view| view.value()) {
            let view = root.buffer_views.get(view_index).ok_or_else(|| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} references missing buffer view {view_index}"),
                )
                .with_context(context.clone().buffer_view(view_index))
            })?;
            if mime_type.is_none() {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} uses a buffer view but has no mimeType"),
                )
                .with_context(context.clone().buffer_view(view_index)));
            }

            let buffer_index = view.buffer.value();
            let data = buffers.get(buffer_index).ok_or_else(|| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} references missing buffer {buffer_index}"),
                )
                .with_context(context.clone().buffer(buffer_index).buffer_view(view_index))
            })?;
            let start = usize::try_from(view.byte_offset.unwrap_or_default().0).map_err(|_| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} buffer view offset exceeds this platform"),
                )
                .with_context(context.clone().buffer_view(view_index))
            })?;
            let length = usize::try_from(view.byte_length.0).map_err(|_| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} buffer view length exceeds this platform"),
                )
                .with_context(context.clone().buffer_view(view_index))
            })?;
            let end = start.checked_add(length).ok_or_else(|| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!("image {index} buffer view range overflows"),
                )
                .with_context(context.clone().buffer_view(view_index))
            })?;
            let slice = data.get(start..end).ok_or_else(|| {
                ImportError::new(
                    ImportErrorCode::InvalidImage,
                    format!(
                        "image {index} buffer view {view_index} is outside buffer {buffer_index}"
                    ),
                )
                .with_context(context.clone().buffer(buffer_index).buffer_view(view_index))
            })?;
            bytes = Some(slice.to_vec());
            source = ImageSource::BufferView {
                buffer_view: view_index,
            };
        } else if let Some(uri) = &image.uri {
            source = ImageSource::Uri(uri.clone());
            match load_resource(uri, base_dir) {
                Ok(resource) => {
                    if mime_type.is_none() {
                        mime_type = resource.mime_type;
                    }
                    bytes = Some(resource.bytes);
                }
                Err(error) => {
                    if uri.starts_with("data:") {
                        return Err(ImportError::new(
                            ImportErrorCode::InvalidImage,
                            format!("image {index} data URI is invalid: {error}"),
                        )
                        .with_context(context));
                    }
                    if mime_type.is_none() {
                        mime_type = mime_from_extension(uri);
                    }
                    diagnostics.push(Diagnostic {
                        severity: DiagnosticSeverity::Warning,
                        code: "missing_external_resource".to_string(),
                        message: format!(
                            "image {index} could not load external resource `{uri}`: {error}"
                        ),
                        context: Some(context.clone()),
                    });
                    bytes = None;
                }
            }
        } else {
            return Err(ImportError::new(
                ImportErrorCode::InvalidImage,
                format!("image {index} has neither a URI nor a buffer view"),
            )
            .with_context(context));
        }

        let format = ImageFormat::detect(mime_type.as_deref(), bytes.as_deref());
        images.push(Image {
            name: image.name.clone(),
            mime_type,
            format,
            bytes,
            source,
        });
    }

    Ok(images)
}

fn load_textures(root: &gltf::json::Root) -> Vec<Texture> {
    root.textures
        .iter()
        .map(|texture| Texture {
            name: texture.name.clone(),
            sampler: texture.sampler.as_ref().map(|index| index.value()),
            source: {
                let index = texture.source.value();
                if index == u32::MAX as usize {
                    None
                } else {
                    Some(index)
                }
            },
        })
        .collect()
}

fn load_samplers(document: &gltf::Document) -> Vec<Sampler> {
    document
        .samplers()
        .map(|sampler| Sampler {
            name: sampler.name().map(str::to_string),
            mag_filter: sampler.mag_filter().map(|filter| match filter {
                gltf::texture::MagFilter::Nearest => MagFilter::Nearest,
                gltf::texture::MagFilter::Linear => MagFilter::Linear,
            }),
            min_filter: sampler.min_filter().map(|filter| match filter {
                gltf::texture::MinFilter::Nearest => MinFilter::Nearest,
                gltf::texture::MinFilter::Linear => MinFilter::Linear,
                gltf::texture::MinFilter::NearestMipmapNearest => {
                    MinFilter::NearestMipmapNearest
                }
                gltf::texture::MinFilter::LinearMipmapNearest => MinFilter::LinearMipmapNearest,
                gltf::texture::MinFilter::NearestMipmapLinear => MinFilter::NearestMipmapLinear,
                gltf::texture::MinFilter::LinearMipmapLinear => MinFilter::LinearMipmapLinear,
            }),
            wrap_s: map_wrapping(sampler.wrap_s()),
            wrap_t: map_wrapping(sampler.wrap_t()),
        })
        .collect()
}

fn map_wrapping(mode: gltf::texture::WrappingMode) -> WrappingMode {
    match mode {
        gltf::texture::WrappingMode::ClampToEdge => WrappingMode::ClampToEdge,
        gltf::texture::WrappingMode::MirroredRepeat => WrappingMode::MirroredRepeat,
        gltf::texture::WrappingMode::Repeat => WrappingMode::Repeat,
    }
}

// ---------------------------------------------------------------------------
// Materials
// ---------------------------------------------------------------------------

fn load_materials(document: &gltf::Document) -> Vec<Material> {
    document
        .materials()
        .map(|material| {
            let pbr = material.pbr_metallic_roughness();
            Material {
                name: material.name().map(str::to_string),
                base_color_factor: pbr.base_color_factor(),
                metallic_factor: pbr.metallic_factor(),
                roughness_factor: pbr.roughness_factor(),
                emissive_factor: Vec3::new(
                    material.emissive_factor()[0],
                    material.emissive_factor()[1],
                    material.emissive_factor()[2],
                ),
                alpha_mode: match material.alpha_mode() {
                    gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
                    gltf::material::AlphaMode::Mask => AlphaMode::Mask,
                    gltf::material::AlphaMode::Blend => AlphaMode::Blend,
                },
                alpha_cutoff: material.alpha_cutoff(),
                double_sided: material.double_sided(),
                base_color_texture: pbr.base_color_texture().map(texture_ref),
                metallic_roughness_texture: pbr.metallic_roughness_texture().map(texture_ref),
                normal_texture: material.normal_texture().map(|normal| TextureRef {
                    texture: normal.texture().index(),
                    tex_coord: normal.tex_coord(),
                    scale: Some(normal.scale()),
                    strength: None,
                }),
                occlusion_texture: material.occlusion_texture().map(|occlusion| TextureRef {
                    texture: occlusion.texture().index(),
                    tex_coord: occlusion.tex_coord(),
                    scale: None,
                    strength: Some(occlusion.strength()),
                }),
                emissive_texture: material.emissive_texture().map(texture_ref),
            }
        })
        .collect()
}

fn texture_ref(info: gltf::texture::Info<'_>) -> TextureRef {
    TextureRef {
        texture: info.texture().index(),
        tex_coord: info.tex_coord(),
        scale: None,
        strength: None,
    }
}

// ---------------------------------------------------------------------------
// Cameras and lights
// ---------------------------------------------------------------------------

fn load_cameras(root: &gltf::json::Root) -> Result<Vec<Camera>, ImportError> {
    let mut cameras = Vec::with_capacity(root.cameras.len());

    for (index, camera) in root.cameras.iter().enumerate() {
        let context = ImportContext::new().camera(index);
        let projection = match camera.type_.as_ref() {
            gltf::json::validation::Checked::Valid(gltf::json::camera::Type::Perspective) => {
                let perspective = camera.perspective.as_ref().ok_or_else(|| {
                    ImportError::new(
                        ImportErrorCode::InvalidCamera,
                        format!("camera {index} is perspective but has no perspective object"),
                    )
                    .with_context(context.clone())
                })?;
                CameraProjection::Perspective {
                    aspect_ratio: perspective.aspect_ratio,
                    yfov: perspective.yfov,
                    zfar: perspective.zfar,
                    znear: perspective.znear,
                }
            }
            gltf::json::validation::Checked::Valid(gltf::json::camera::Type::Orthographic) => {
                let orthographic = camera.orthographic.as_ref().ok_or_else(|| {
                    ImportError::new(
                        ImportErrorCode::InvalidCamera,
                        format!(
                            "camera {index} is orthographic but has no orthographic object"
                        ),
                    )
                    .with_context(context.clone())
                })?;
                CameraProjection::Orthographic {
                    xmag: orthographic.xmag,
                    ymag: orthographic.ymag,
                    zfar: orthographic.zfar,
                    znear: orthographic.znear,
                }
            }
            _ => {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidCamera,
                    format!("camera {index} has an unknown projection type"),
                )
                .with_context(context));
            }
        };

        cameras.push(Camera {
            name: camera.name.clone(),
            projection,
        });
    }

    Ok(cameras)
}

fn load_lights(document: &gltf::Document) -> Vec<Light> {
    let Some(lights) = document.lights() else {
        return Vec::new();
    };

    lights
        .map(|light| {
            let kind = match light.kind() {
                gltf::khr_lights_punctual::Kind::Directional => LightKind::Directional,
                gltf::khr_lights_punctual::Kind::Point => LightKind::Point,
                gltf::khr_lights_punctual::Kind::Spot {
                    inner_cone_angle,
                    outer_cone_angle,
                } => LightKind::Spot {
                    inner_cone_angle,
                    outer_cone_angle,
                },
            };
            let color = light.color();
            Light {
                name: light.name().map(str::to_string),
                color: Vec3::new(color[0], color[1], color[2]),
                intensity: light.intensity(),
                range: light.range(),
                kind,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Meshes and accessors
// ---------------------------------------------------------------------------

fn load_meshes(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<Mesh>, ImportError> {
    let mut meshes = Vec::with_capacity(document.meshes().count());

    for mesh in document.meshes() {
        let mut primitives = Vec::with_capacity(mesh.primitives().count());
        for primitive in mesh.primitives() {
            primitives.push(load_primitive(
                mesh.index(),
                &primitive,
                buffers,
                diagnostics,
            )?);
        }
        meshes.push(Mesh {
            name: mesh.name().map(str::to_string),
            primitives,
            weights: mesh.weights().map(<[f32]>::to_vec),
        });
    }

    Ok(meshes)
}

fn load_primitive(
    mesh_index: usize,
    primitive: &gltf::mesh::Primitive<'_>,
    buffers: &[Vec<u8>],
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Primitive, ImportError> {
    let context = ImportContext::new()
        .mesh(mesh_index)
        .primitive(primitive.index());

    let positions_accessor = primitive
        .get(&Semantic::Positions)
        .ok_or_else(|| invalid_accessor(&context, "primitive has no POSITION accessor"))?;
    let positions_context = context.clone().accessor(positions_accessor.index());
    expect_accessor(
        &positions_accessor,
        DataType::F32,
        Dimensions::Vec3,
        &positions_context,
    )?;
    let raw_positions: Vec<[f32; 3]> =
        read_accessor(positions_accessor, buffers, &positions_context)?;
    if raw_positions.is_empty() {
        return Err(invalid_accessor(
            &positions_context,
            "POSITION accessor has zero vertices",
        ));
    }
    let positions: Vec<Vec3> = raw_positions
        .iter()
        .map(|value| Vec3::new(value[0], value[1], value[2]))
        .collect();
    if positions.iter().any(|position| !vec3_is_finite(*position)) {
        return Err(invalid_accessor(
            &positions_context,
            "POSITION contains a non-finite value",
        ));
    }

    let normals = match primitive.get(&Semantic::Normals) {
        Some(accessor) => {
            let accessor_context = context.clone().accessor(accessor.index());
            expect_accessor(&accessor, DataType::F32, Dimensions::Vec3, &accessor_context)?;
            let raw: Vec<[f32; 3]> = read_accessor(accessor, buffers, &accessor_context)?;
            if raw.len() != positions.len() {
                return Err(invalid_accessor(
                    &accessor_context,
                    format!(
                        "NORMAL has {} values but POSITION has {}",
                        raw.len(),
                        positions.len()
                    ),
                ));
            }
            let values: Vec<Vec3> = raw
                .iter()
                .map(|value| Vec3::new(value[0], value[1], value[2]))
                .collect();
            if values.iter().any(|normal| !vec3_is_finite(*normal)) {
                return Err(invalid_accessor(
                    &accessor_context,
                    "NORMAL contains a non-finite value",
                ));
            }
            values
        }
        None => Vec::new(),
    };

    let mut tex_coord_sets: BTreeMap<u32, Vec<Vec2>> = BTreeMap::new();
    let mut joints_0 = None;
    let mut weights_0 = None;
    let mut ignored_attributes = Vec::new();

    for (semantic, accessor) in primitive.attributes() {
        match semantic {
            Semantic::Positions | Semantic::Normals => {}
            Semantic::TexCoords(set) => {
                let accessor_context = context.clone().accessor(accessor.index());
                let values = read_tex_coords(accessor, buffers, &accessor_context)?;
                if values.len() != positions.len() {
                    return Err(invalid_accessor(
                        &accessor_context,
                        format!(
                            "TEXCOORD_{set} has {} values but POSITION has {}",
                            values.len(),
                            positions.len()
                        ),
                    ));
                }
                tex_coord_sets.insert(set, values);
            }
            Semantic::Joints(set) if set == 0 => {
                let accessor_context = context.clone().accessor(accessor.index());
                let values = read_joints_0(accessor, buffers, &accessor_context)?;
                if values.len() != positions.len() {
                    return Err(invalid_accessor(
                        &accessor_context,
                        format!(
                            "JOINTS_0 has {} values but POSITION has {}",
                            values.len(),
                            positions.len()
                        ),
                    ));
                }
                joints_0 = Some(values);
            }
            Semantic::Weights(set) if set == 0 => {
                let accessor_context = context.clone().accessor(accessor.index());
                let values = read_weights_0(accessor, buffers, &accessor_context)?;
                if values.len() != positions.len() {
                    return Err(invalid_accessor(
                        &accessor_context,
                        format!(
                            "WEIGHTS_0 has {} values but POSITION has {}",
                            values.len(),
                            positions.len()
                        ),
                    ));
                }
                weights_0 = Some(values);
            }
            other => ignored_attributes.push(other.to_string()),
        }
    }

    if !ignored_attributes.is_empty() {
        diagnostics.push(Diagnostic {
            severity: DiagnosticSeverity::Warning,
            code: "unsupported_attribute".to_string(),
            message: format!(
                "mesh {mesh_index} primitive {} attributes were not imported: {}",
                primitive.index(),
                ignored_attributes.join(", ")
            ),
            context: Some(context.clone()),
        });
    }

    let morph_target_count = primitive.morph_targets().count();
    if morph_target_count > 0 {
        diagnostics.push(Diagnostic {
            severity: DiagnosticSeverity::Warning,
            code: "morph_targets_not_imported".to_string(),
            message: format!(
                "mesh {mesh_index} primitive {} has {morph_target_count} morph targets; morph target geometry is not imported",
                primitive.index()
            ),
            context: Some(context.clone()),
        });
    }

    let (indices, indexed) = match primitive.indices() {
        Some(accessor) => {
            let accessor_context = context.clone().accessor(accessor.index());
            let indices = read_indices(accessor, buffers, &accessor_context)?;
            if let Some(bad) = indices
                .iter()
                .find(|index| **index as usize >= positions.len())
            {
                return Err(invalid_accessor(
                    &accessor_context,
                    format!(
                        "index {bad} is out of range for {} vertices",
                        positions.len()
                    ),
                ));
            }
            (indices, true)
        }
        None => {
            let mut indices = Vec::with_capacity(positions.len());
            for index in 0..positions.len() {
                indices.push(u32::try_from(index).map_err(|_| {
                    invalid_accessor(&context, "vertex count exceeds u32 index space")
                })?);
            }
            (indices, false)
        }
    };

    let mode = match primitive.mode() {
        gltf::mesh::Mode::Points => PrimitiveMode::Points,
        gltf::mesh::Mode::Lines => PrimitiveMode::Lines,
        gltf::mesh::Mode::LineLoop => PrimitiveMode::LineLoop,
        gltf::mesh::Mode::LineStrip => PrimitiveMode::LineStrip,
        gltf::mesh::Mode::Triangles => PrimitiveMode::Triangles,
        gltf::mesh::Mode::TriangleStrip => PrimitiveMode::TriangleStrip,
        gltf::mesh::Mode::TriangleFan => PrimitiveMode::TriangleFan,
    };

    let max_tex_coord_set = tex_coord_sets.keys().next_back().copied();
    let mut tex_coords = Vec::new();
    if let Some(max_set) = max_tex_coord_set {
        for set in 0..=max_set {
            tex_coords.push(tex_coord_sets.remove(&set).unwrap_or_default());
        }
    }

    Ok(Primitive {
        bounds: Aabb::from_points(positions.iter().copied()),
        positions,
        normals,
        tex_coords,
        joints_0,
        weights_0,
        indices,
        indexed,
        mode,
        material: primitive.material().index(),
        morph_target_count,
    })
}

fn read_tex_coords(
    accessor: gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
) -> Result<Vec<Vec2>, ImportError> {
    expect_dimensions(&accessor, Dimensions::Vec2, context)?;
    let values: Vec<Vec2> = match accessor.data_type() {
        DataType::F32 => read_accessor::<[f32; 2]>(accessor, buffers, context)?
            .into_iter()
            .map(|value| Vec2::new(value[0], value[1]))
            .collect(),
        DataType::U8 => {
            let scale = if accessor.normalized() { 255.0 } else { 1.0 };
            read_accessor::<[u8; 2]>(accessor, buffers, context)?
                .into_iter()
                .map(|value| {
                    Vec2::new(
                        f32::from(value[0]) / scale,
                        f32::from(value[1]) / scale,
                    )
                })
                .collect()
        }
        DataType::U16 => {
            let scale = if accessor.normalized() { 65535.0 } else { 1.0 };
            read_accessor::<[u16; 2]>(accessor, buffers, context)?
                .into_iter()
                .map(|value| {
                    Vec2::new(
                        f32::from(value[0]) / scale,
                        f32::from(value[1]) / scale,
                    )
                })
                .collect()
        }
        _ => {
            return Err(invalid_accessor(
                context,
                format!(
                    "TEXCOORD accessor {} has unsupported component type {:?}",
                    accessor.index(),
                    accessor.data_type()
                ),
            ));
        }
    };
    if values
        .iter()
        .any(|value| !value.x.is_finite() || !value.y.is_finite())
    {
        return Err(invalid_accessor(
            context,
            "TEXCOORD contains a non-finite value",
        ));
    }
    Ok(values)
}

fn read_joints_0(
    accessor: gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
) -> Result<Vec<[u16; 4]>, ImportError> {
    expect_dimensions(&accessor, Dimensions::Vec4, context)?;
    match accessor.data_type() {
        DataType::U8 => Ok(read_accessor::<[u8; 4]>(accessor, buffers, context)?
            .into_iter()
            .map(|value| [
                u16::from(value[0]),
                u16::from(value[1]),
                u16::from(value[2]),
                u16::from(value[3]),
            ])
            .collect()),
        DataType::U16 => read_accessor::<[u16; 4]>(accessor, buffers, context),
        _ => Err(invalid_accessor(
            context,
            format!(
                "JOINTS_0 accessor {} must use UNSIGNED_BYTE or UNSIGNED_SHORT",
                accessor.index()
            ),
        )),
    }
}

fn read_weights_0(
    accessor: gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
) -> Result<Vec<[f32; 4]>, ImportError> {
    expect_dimensions(&accessor, Dimensions::Vec4, context)?;
    match accessor.data_type() {
        DataType::F32 => {
            let values = read_accessor::<[f32; 4]>(accessor, buffers, context)?;
            if values
                .iter()
                .any(|value| value.iter().any(|component| !component.is_finite()))
            {
                return Err(invalid_accessor(
                    context,
                    "WEIGHTS_0 contains a non-finite value",
                ));
            }
            Ok(values)
        }
        DataType::U8 => {
            let scale = if accessor.normalized() { 255.0 } else { 1.0 };
            Ok(read_accessor::<[u8; 4]>(accessor, buffers, context)?
                .into_iter()
                .map(|value| {
                    [
                        f32::from(value[0]) / scale,
                        f32::from(value[1]) / scale,
                        f32::from(value[2]) / scale,
                        f32::from(value[3]) / scale,
                    ]
                })
                .collect())
        }
        DataType::U16 => {
            let scale = if accessor.normalized() { 65535.0 } else { 1.0 };
            Ok(read_accessor::<[u16; 4]>(accessor, buffers, context)?
                .into_iter()
                .map(|value| {
                    [
                        f32::from(value[0]) / scale,
                        f32::from(value[1]) / scale,
                        f32::from(value[2]) / scale,
                        f32::from(value[3]) / scale,
                    ]
                })
                .collect())
        }
        _ => Err(invalid_accessor(
            context,
            format!(
                "WEIGHTS_0 accessor {} must use FLOAT, UNSIGNED_BYTE, or UNSIGNED_SHORT",
                accessor.index()
            ),
        )),
    }
}

fn read_indices(
    accessor: gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
) -> Result<Vec<u32>, ImportError> {
    expect_dimensions(&accessor, Dimensions::Scalar, context)?;
    match accessor.data_type() {
        DataType::U8 => Ok(read_accessor::<u8>(accessor, buffers, context)?
            .into_iter()
            .map(u32::from)
            .collect()),
        DataType::U16 => Ok(read_accessor::<u16>(accessor, buffers, context)?
            .into_iter()
            .map(u32::from)
            .collect()),
        DataType::U32 => read_accessor::<u32>(accessor, buffers, context),
        _ => Err(invalid_accessor(
            context,
            format!(
                "index accessor {} must use UNSIGNED_BYTE, UNSIGNED_SHORT, or UNSIGNED_INT",
                accessor.index()
            ),
        )),
    }
}

fn expect_accessor(
    accessor: &gltf::Accessor<'_>,
    data_type: DataType,
    dimensions: Dimensions,
    context: &ImportContext,
) -> Result<(), ImportError> {
    if accessor.data_type() != data_type || accessor.dimensions() != dimensions {
        return Err(invalid_accessor(
            context,
            format!(
                "accessor {} has type {:?}/{:?}, expected {:?}/{:?}",
                accessor.index(),
                accessor.data_type(),
                accessor.dimensions(),
                data_type,
                dimensions
            ),
        ));
    }
    Ok(())
}

fn expect_dimensions(
    accessor: &gltf::Accessor<'_>,
    dimensions: Dimensions,
    context: &ImportContext,
) -> Result<(), ImportError> {
    if accessor.dimensions() != dimensions {
        return Err(invalid_accessor(
            context,
            format!(
                "accessor {} has dimensions {:?}, expected {:?}",
                accessor.index(),
                accessor.dimensions(),
                dimensions
            ),
        ));
    }
    Ok(())
}

fn read_accessor<'a, 's, T: Item>(
    accessor: gltf::Accessor<'a>,
    buffers: &'s [Vec<u8>],
    context: &ImportContext,
) -> Result<Vec<T>, ImportError> {
    let accessor_index = accessor.index();
    let expected_count = accessor.count();
    validate_accessor_layout::<T>(&accessor, buffers, context)?;

    let iterator = gltf::accessor::Iter::<T>::new(accessor, |buffer| {
        buffers.get(buffer.index()).map(Vec::as_slice)
    })
    .ok_or_else(|| {
        invalid_accessor(
            context,
            format!("accessor {accessor_index} has no readable buffer data"),
        )
    })?;

    let values: Vec<T> = iterator.collect();
    if values.len() != expected_count {
        return Err(invalid_accessor(
            context,
            format!(
                "accessor {accessor_index} yielded {} values but declares {expected_count}",
                values.len()
            ),
        ));
    }
    Ok(values)
}

fn validate_accessor_layout<T: Item>(
    accessor: &gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
) -> Result<(), ImportError> {
    if mem::size_of::<T>() != accessor.size() {
        return Err(invalid_accessor(
            context,
            format!(
                "accessor {} element size {} does not match expected size {}",
                accessor.index(),
                accessor.size(),
                mem::size_of::<T>()
            ),
        ));
    }
    if accessor.count() == 0 {
        return Err(invalid_accessor(
            context,
            format!("accessor {} has zero elements", accessor.index()),
        ));
    }

    if let Some(view) = accessor.view() {
        validate_view_slice(
            buffers,
            view,
            accessor.offset(),
            mem::size_of::<T>(),
            accessor.data_type().size(),
            accessor.count(),
            context,
            "accessor",
        )?;
    } else if accessor.sparse().is_none() {
        return Err(invalid_accessor(
            context,
            format!(
                "accessor {} has neither a buffer view nor sparse values",
                accessor.index()
            ),
        ));
    }

    if let Some(sparse) = accessor.sparse() {
        let sparse_count = sparse.count();
        if sparse_count == 0 || sparse_count > accessor.count() {
            return Err(invalid_accessor(
                context,
                format!(
                    "accessor {} has invalid sparse count {sparse_count}",
                    accessor.index()
                ),
            ));
        }

        let indices = sparse.indices();
        let index_size = indices.index_type().size();
        validate_view_slice(
            buffers,
            indices.view(),
            indices.offset(),
            index_size,
            index_size,
            sparse_count,
            context,
            "sparse indices",
        )?;

        let values = sparse.values();
        validate_view_slice(
            buffers,
            values.view(),
            values.offset(),
            mem::size_of::<T>(),
            accessor.data_type().size(),
            sparse_count,
            context,
            "sparse values",
        )?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_view_slice(
    buffers: &[Vec<u8>],
    view: gltf::buffer::View<'_>,
    offset: usize,
    element_size: usize,
    component_size: usize,
    count: usize,
    context: &ImportContext,
    label: &str,
) -> Result<(), ImportError> {
    let view_index = view.index();
    if component_size == 0 || element_size == 0 || count == 0 {
        return Err(invalid_accessor(
            context,
            format!("{label} has an empty layout"),
        ));
    }

    let absolute_offset = view
        .offset()
        .checked_add(offset)
        .ok_or_else(|| invalid_accessor(context, format!("{label} offset overflows")))?;
    if absolute_offset % component_size != 0 {
        return Err(invalid_accessor(
            context,
            format!(
                "{label} offset {absolute_offset} is not aligned to {component_size} bytes"
            ),
        ));
    }

    let stride = view.stride().unwrap_or(element_size);
    if stride < element_size || stride % component_size != 0 {
        return Err(invalid_accessor(
            context,
            format!("{label} has invalid stride {stride}"),
        ));
    }

    let relative_end = stride
        .checked_mul(count - 1)
        .and_then(|value| value.checked_add(element_size))
        .and_then(|value| value.checked_add(offset))
        .ok_or_else(|| invalid_accessor(context, format!("{label} range overflows")))?;
    if relative_end > view.length() {
        return Err(invalid_accessor(
            context,
            format!(
                "{label} needs {relative_end} bytes but buffer view {view_index} has {}",
                view.length()
            ),
        ));
    }

    let buffer_end = view
        .offset()
        .checked_add(relative_end)
        .ok_or_else(|| invalid_accessor(context, format!("{label} buffer offset overflows")))?;
    let buffer = buffers.get(view.buffer().index()).ok_or_else(|| {
        invalid_accessor(
            context,
            format!("{label} references missing buffer {}", view.buffer().index()),
        )
    })?;
    if buffer_end > buffer.len() {
        return Err(invalid_accessor(
            context,
            format!(
                "{label} ends at byte {buffer_end} but buffer {} has {} bytes",
                view.buffer().index(),
                buffer.len()
            ),
        ));
    }

    Ok(())
}

fn invalid_accessor(context: &ImportContext, message: impl Into<String>) -> ImportError {
    ImportError::new(ImportErrorCode::InvalidAccessor, message).with_context(context.clone())
}

fn vec3_is_finite(value: Vec3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}

// ---------------------------------------------------------------------------
// Nodes and scenes
// ---------------------------------------------------------------------------

fn load_nodes(
    document: &gltf::Document,
    root: &gltf::json::Root,
) -> Result<Vec<Node>, ImportError> {
    let mut nodes = Vec::with_capacity(document.nodes().count());

    for node in document.nodes() {
        let local_transform = match node.transform() {
            gltf::scene::Transform::Matrix { matrix } => LocalTransform::Matrix {
                cols: matrix,
            },
            gltf::scene::Transform::Decomposed {
                translation,
                rotation,
                scale,
            } => LocalTransform::Trs(Trs {
                translation: Vec3::new(translation[0], translation[1], translation[2]),
                rotation: Quat::from_array(rotation),
                scale: Vec3::new(scale[0], scale[1], scale[2]),
            }),
        };

        let light = root
            .nodes
            .get(node.index())
            .and_then(|json| json.extensions.as_ref())
            .and_then(|extensions| extensions.khr_lights_punctual.as_ref())
            .map(|extension| extension.light.value());

        nodes.push(Node {
            name: node.name().map(str::to_string),
            parent: None,
            children: node.children().map(|child| child.index()).collect(),
            local_transform,
            mesh: node.mesh().map(|mesh| mesh.index()),
            skin: node.skin().map(|skin| skin.index()),
            camera: node.camera().map(|camera| camera.index()),
            light,
            weights: node.weights().map(<[f32]>::to_vec),
        });
    }

    for parent in 0..nodes.len() {
        let children = nodes[parent].children.clone();
        for (position, child) in children.iter().copied().enumerate() {
            if child >= nodes.len() {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidHierarchy,
                    format!("node {parent} references missing child node {child}"),
                )
                .with_context(ImportContext::new().node(parent)));
            }
            if children[..position].contains(&child) {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidHierarchy,
                    format!("node {parent} lists child node {child} more than once"),
                )
                .with_context(ImportContext::new().node(parent)));
            }
            match nodes[child].parent {
                Some(existing) if existing != parent => {
                    return Err(ImportError::new(
                        ImportErrorCode::InvalidHierarchy,
                        format!(
                            "node {child} has parents {existing} and {parent}; glTF requires one parent"
                        ),
                    )
                    .with_context(ImportContext::new().node(child)));
                }
                Some(_) => {}
                None => nodes[child].parent = Some(parent),
            }
        }
    }

    validate_hierarchy(&nodes)?;
    Ok(nodes)
}

fn validate_hierarchy(nodes: &[Node]) -> Result<(), ImportError> {
    let mut states = vec![0u8; nodes.len()];

    for start in 0..nodes.len() {
        if states[start] != 0 {
            continue;
        }

        let mut path = Vec::new();
        let mut current = Some(start);
        while let Some(index) = current {
            if index >= nodes.len() {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidHierarchy,
                    format!("hierarchy references missing node {index}"),
                )
                .with_context(ImportContext::new().node(index)));
            }
            match states[index] {
                0 => {
                    states[index] = 1;
                    path.push(index);
                    current = nodes[index].parent;
                }
                1 => {
                    return Err(ImportError::new(
                        ImportErrorCode::InvalidHierarchy,
                        format!("node {index} is part of a hierarchy cycle"),
                    )
                    .with_context(ImportContext::new().node(index)));
                }
                _ => break,
            }
        }

        for index in path {
            states[index] = 2;
        }
    }

    Ok(())
}

fn load_scenes(
    document: &gltf::Document,
    node_count: usize,
) -> Result<(Vec<Scene>, Option<usize>), ImportError> {
    let mut scenes = Vec::with_capacity(document.scenes().count());
    for scene in document.scenes() {
        let nodes: Vec<usize> = scene.nodes().map(|node| node.index()).collect();
        if let Some(missing) = nodes.iter().find(|index| **index >= node_count) {
            return Err(ImportError::new(
                ImportErrorCode::InvalidScene,
                format!("scene {} references missing node {missing}", scene.index()),
            )
            .with_context(ImportContext::new().scene(scene.index())));
        }
        scenes.push(Scene {
            name: scene.name().map(str::to_string),
            nodes,
        });
    }

    let default_scene = document.as_json().scene.as_ref().map(|index| index.value());
    if let Some(index) = default_scene.filter(|index| *index >= scenes.len()) {
        return Err(ImportError::new(
            ImportErrorCode::InvalidScene,
            format!("default scene index {index} is out of range"),
        )
        .with_context(ImportContext::new().scene(index)));
    }

    Ok((scenes, default_scene))
}

// ---------------------------------------------------------------------------
// Skins
// ---------------------------------------------------------------------------

fn load_skins(document: &gltf::Document, buffers: &[Vec<u8>]) -> Result<Vec<Skin>, ImportError> {
    let mut skins = Vec::with_capacity(document.skins().count());

    for skin in document.skins() {
        let context = ImportContext::new().skin(skin.index());
        let joints: Vec<usize> = skin.joints().map(|joint| joint.index()).collect();
        if joints.is_empty() {
            return Err(ImportError::new(
                ImportErrorCode::InvalidSkin,
                format!("skin {} has no joints", skin.index()),
            )
            .with_context(context));
        }

        let inverse_bind_matrices = match skin.inverse_bind_matrices() {
            Some(accessor) => {
                let accessor_context = context.clone().accessor(accessor.index());
                expect_accessor(&accessor, DataType::F32, Dimensions::Mat4, &accessor_context)?;
                let matrices: Vec<[[f32; 4]; 4]> =
                    read_accessor(accessor, buffers, &accessor_context)?;
                if matrices.len() != joints.len() {
                    return Err(ImportError::new(
                        ImportErrorCode::InvalidSkin,
                        format!(
                            "skin {} has {} joints but {} inverse bind matrices",
                            skin.index(),
                            joints.len(),
                            matrices.len()
                        ),
                    )
                    .with_context(context));
                }
                matrices
                    .into_iter()
                    .map(Mat4::from_cols_array_2d)
                    .collect()
            }
            None => vec![Mat4::identity(); joints.len()],
        };

        skins.push(Skin {
            name: skin.name().map(str::to_string),
            joints,
            inverse_bind_matrices,
            skeleton: skin.skeleton().map(|node| node.index()),
        });
    }

    Ok(skins)
}

// ---------------------------------------------------------------------------
// Animations
// ---------------------------------------------------------------------------

fn load_animations(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
) -> Result<Vec<Animation>, ImportError> {
    let mut animations = Vec::with_capacity(document.animations().count());

    for animation in document.animations() {
        let sampler_count = animation.samplers().count();
        let mut channels = Vec::with_capacity(animation.channels().count());
        let mut sampler_properties = vec![None; sampler_count];

        for (channel_index, channel) in animation.channels().enumerate() {
            let context = ImportContext::new()
                .animation(animation.index())
                .channel(channel_index);
            let sampler_index = channel.sampler().index();
            if sampler_index >= sampler_count {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidAnimation,
                    format!(
                        "animation {} channel {channel_index} references missing sampler {sampler_index}",
                        animation.index()
                    ),
                )
                .with_context(context));
            }

            let property = map_animation_property(channel.target().property());
            match sampler_properties[sampler_index] {
                Some(existing) if existing != property => {
                    return Err(ImportError::new(
                        ImportErrorCode::InvalidAnimation,
                        format!(
                            "animation {} sampler {sampler_index} is targeted by incompatible properties {existing:?} and {property:?}",
                            animation.index()
                        ),
                    )
                    .with_context(context));
                }
                Some(_) => {}
                None => sampler_properties[sampler_index] = Some(property),
            }

            channels.push(AnimationChannel {
                node: channel.target().node().index(),
                property,
                sampler: sampler_index,
            });
        }

        let mut samplers = Vec::with_capacity(sampler_count);
        for (sampler_index, sampler) in animation.samplers().enumerate() {
            let context = ImportContext::new()
                .animation(animation.index())
                .sampler(sampler_index);
            let input_accessor = sampler.input();
            let input_context = context.clone().accessor(input_accessor.index());
            expect_accessor(
                &input_accessor,
                DataType::F32,
                Dimensions::Scalar,
                &input_context,
            )?;
            let raw_times: Vec<f32> = read_accessor(input_accessor, buffers, &input_context)?;
            if raw_times.is_empty() {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidAnimation,
                    format!(
                        "animation {} sampler {sampler_index} has no keyframe times",
                        animation.index()
                    ),
                )
                .with_context(context));
            }
            if raw_times.iter().any(|time| !time.is_finite()) {
                return Err(ImportError::new(
                    ImportErrorCode::InvalidAnimation,
                    format!(
                        "animation {} sampler {sampler_index} has a non-finite keyframe time",
                        animation.index()
                    ),
                )
                .with_context(context));
            }
            let times: Vec<f64> = raw_times.iter().map(|time| f64::from(*time)).collect();

            let interpolation = map_interpolation(sampler.interpolation());
            let output_accessor = sampler.output();
            let output_context = context.clone().accessor(output_accessor.index());
            let property = sampler_properties[sampler_index];

            let output = match property {
                Some(AnimationProperty::Translation) => {
                    expect_accessor(
                        &output_accessor,
                        DataType::F32,
                        Dimensions::Vec3,
                        &output_context,
                    )?;
                    let values: Vec<Vec3> =
                        read_accessor::<[f32; 3]>(output_accessor, buffers, &output_context)?
                            .into_iter()
                            .map(|value| Vec3::new(value[0], value[1], value[2]))
                            .collect();
                    if values.iter().any(|value| !vec3_is_finite(*value)) {
                        return Err(invalid_animation_output(&output_context));
                    }
                    AnimationOutput::Translations { values }
                }
                Some(AnimationProperty::Rotation) => {
                    expect_accessor(
                        &output_accessor,
                        DataType::F32,
                        Dimensions::Vec4,
                        &output_context,
                    )?;
                    let values: Vec<Quat> =
                        read_accessor::<[f32; 4]>(output_accessor, buffers, &output_context)?
                            .into_iter()
                            .map(Quat::from_array)
                            .collect();
                    if values.iter().any(|value| {
                        !value.x.is_finite()
                            || !value.y.is_finite()
                            || !value.z.is_finite()
                            || !value.w.is_finite()
                    }) {
                        return Err(invalid_animation_output(&output_context));
                    }
                    AnimationOutput::Rotations { values }
                }
                Some(AnimationProperty::Scale) => {
                    expect_accessor(
                        &output_accessor,
                        DataType::F32,
                        Dimensions::Vec3,
                        &output_context,
                    )?;
                    let values: Vec<Vec3> =
                        read_accessor::<[f32; 3]>(output_accessor, buffers, &output_context)?
                            .into_iter()
                            .map(|value| Vec3::new(value[0], value[1], value[2]))
                            .collect();
                    if values.iter().any(|value| !vec3_is_finite(*value)) {
                        return Err(invalid_animation_output(&output_context));
                    }
                    AnimationOutput::Scales { values }
                }
                Some(AnimationProperty::Weights) => {
                    expect_accessor(
                        &output_accessor,
                        DataType::F32,
                        Dimensions::Scalar,
                        &output_context,
                    )?;
                    let values: Vec<f32> =
                        read_accessor(output_accessor, buffers, &output_context)?;
                    if values.iter().any(|value| !value.is_finite()) {
                        return Err(invalid_animation_output(&output_context));
                    }
                    let values_per_keyframe =
                        weights_per_keyframe(values.len(), times.len(), &output_context)?;
                    AnimationOutput::Weights {
                        values,
                        values_per_keyframe,
                    }
                }
                None => {
                    infer_animation_output(output_accessor, buffers, &output_context, times.len())?
                }
            };

            let expected_values = match interpolation {
                AnimationInterpolation::Linear | AnimationInterpolation::Step => times.len(),
                AnimationInterpolation::CubicSpline => times
                    .len()
                    .checked_mul(3)
                    .ok_or_else(|| invalid_animation_output(&output_context))?,
            };

            match &output {
                AnimationOutput::Weights {
                    values,
                    values_per_keyframe,
                } => {
                    if interpolation == AnimationInterpolation::CubicSpline
                        && values_per_keyframe % 3 != 0
                    {
                        return Err(ImportError::new(
                            ImportErrorCode::InvalidAnimation,
                            format!(
                                "animation {} sampler {sampler_index} has {values_per_keyframe} cubic weight values per keyframe, which is not a multiple of 3",
                                animation.index()
                            ),
                        )
                        .with_context(context));
                    }
                    if values.len() % times.len() != 0 {
                        return Err(ImportError::new(
                            ImportErrorCode::InvalidAnimation,
                            format!(
                                "animation {} sampler {sampler_index} weight count {} is not a multiple of {} keyframes",
                                animation.index(),
                                values.len(),
                                times.len()
                            ),
                        )
                        .with_context(context));
                    }
                }
                _ => {
                    if output.value_count() != expected_values {
                        return Err(ImportError::new(
                            ImportErrorCode::InvalidAnimation,
                            format!(
                                "animation {} sampler {sampler_index} has {} output values but {} were expected for {:?} interpolation",
                                animation.index(),
                                output.value_count(),
                                expected_values,
                                interpolation
                            ),
                        )
                        .with_context(context));
                    }
                }
            }

            samplers.push(AnimationSampler {
                input: times,
                output,
                interpolation,
            });
        }

        animations.push(Animation {
            name: animation.name().map(str::to_string),
            channels,
            samplers,
        });
    }

    Ok(animations)
}

fn weights_per_keyframe(
    value_count: usize,
    keyframe_count: usize,
    context: &ImportContext,
) -> Result<usize, ImportError> {
    if keyframe_count == 0 || value_count % keyframe_count != 0 {
        return Err(ImportError::new(
            ImportErrorCode::InvalidAnimation,
            format!(
                "weight value count {value_count} is not a multiple of {keyframe_count} keyframes"
            ),
        )
        .with_context(context.clone()));
    }
    Ok(value_count / keyframe_count)
}

fn infer_animation_output(
    accessor: gltf::Accessor<'_>,
    buffers: &[Vec<u8>],
    context: &ImportContext,
    keyframe_count: usize,
) -> Result<AnimationOutput, ImportError> {
    match accessor.dimensions() {
        Dimensions::Scalar => {
            let values: Vec<f32> = read_accessor(accessor, buffers, context)?;
            if values.iter().any(|value| !value.is_finite()) {
                return Err(invalid_animation_output(context));
            }
            Ok(AnimationOutput::Weights {
                values_per_keyframe: weights_per_keyframe(values.len(), keyframe_count, context)?,
                values,
            })
        }
        Dimensions::Vec3 => {
            let values: Vec<Vec3> =
                read_accessor::<[f32; 3]>(accessor, buffers, context)?
                    .into_iter()
                    .map(|value| Vec3::new(value[0], value[1], value[2]))
                    .collect();
            if values.iter().any(|value| !vec3_is_finite(*value)) {
                return Err(invalid_animation_output(context));
            }
            Ok(AnimationOutput::Translations { values })
        }
        Dimensions::Vec4 => {
            let values: Vec<Quat> =
                read_accessor::<[f32; 4]>(accessor, buffers, context)?
                    .into_iter()
                    .map(Quat::from_array)
                    .collect();
            if values.iter().any(|value| {
                !value.x.is_finite()
                    || !value.y.is_finite()
                    || !value.z.is_finite()
                    || !value.w.is_finite()
            }) {
                return Err(invalid_animation_output(context));
            }
            Ok(AnimationOutput::Rotations { values })
        }
        _ => Err(invalid_animation_output(context)),
    }
}

fn invalid_animation_output(context: &ImportContext) -> ImportError {
    ImportError::new(
        ImportErrorCode::InvalidAnimation,
        "animation output contains non-finite values or has an unsupported type",
    )
    .with_context(context.clone())
}

fn map_animation_property(property: gltf::animation::Property) -> AnimationProperty {
    match property {
        gltf::animation::Property::Translation => AnimationProperty::Translation,
        gltf::animation::Property::Rotation => AnimationProperty::Rotation,
        gltf::animation::Property::Scale => AnimationProperty::Scale,
        gltf::animation::Property::MorphTargetWeights => AnimationProperty::Weights,
    }
}

fn map_interpolation(interpolation: gltf::animation::Interpolation) -> AnimationInterpolation {
    match interpolation {
        gltf::animation::Interpolation::Linear => AnimationInterpolation::Linear,
        gltf::animation::Interpolation::Step => AnimationInterpolation::Step,
        gltf::animation::Interpolation::CubicSpline => AnimationInterpolation::CubicSpline,
    }
}

// ---------------------------------------------------------------------------
// GLB container and error mapping
// ---------------------------------------------------------------------------

fn validate_glb_container(bytes: &[u8]) -> Result<(), ImportError> {
    if bytes.len() < 12 {
        return Err(malformed_glb("header is shorter than 12 bytes"));
    }
    if &bytes[0..4] != b"glTF" {
        return Ok(());
    }

    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 2 {
        return Err(malformed_glb(format!(
            "unsupported GLB version {version}; only version 2 is supported"
        )));
    }

    let declared_length =
        u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if declared_length < 12 {
        return Err(malformed_glb(format!(
            "declared GLB length {declared_length} is smaller than the header"
        )));
    }
    if declared_length > bytes.len() {
        return Err(malformed_glb(format!(
            "declared GLB length {declared_length} exceeds {} available bytes",
            bytes.len()
        )));
    }

    let body = &bytes[..declared_length];
    let mut offset = 12usize;
    let (json_type, json_length, next) = read_glb_chunk(body, offset)?;
    if &json_type != b"JSON" {
        return Err(malformed_glb("first GLB chunk is not a JSON chunk"));
    }
    if json_length == 0 {
        return Err(malformed_glb("GLB JSON chunk is empty"));
    }
    offset = next;

    if offset < body.len() {
        let (bin_type, _bin_length, next) = read_glb_chunk(body, offset)?;
        if &bin_type != b"BIN\0" {
            return Err(malformed_glb("second GLB chunk is not a BIN chunk"));
        }
        offset = next;
    }

    if offset != body.len() {
        return Err(malformed_glb("GLB contains trailing data after its chunks"));
    }

    Ok(())
}

fn read_glb_chunk(
    body: &[u8],
    offset: usize,
) -> Result<([u8; 4], usize, usize), ImportError> {
    let header = body
        .get(offset..offset + 8)
        .ok_or_else(|| malformed_glb("chunk header is truncated"))?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let chunk_type = [header[4], header[5], header[6], header[7]];
    let start = offset
        .checked_add(8)
        .ok_or_else(|| malformed_glb("chunk offset overflows"))?;
    let end = start
        .checked_add(length)
        .ok_or_else(|| malformed_glb("chunk length overflows"))?;
    if end > body.len() {
        return Err(malformed_glb(format!(
            "chunk declares {length} bytes but only {} remain",
            body.len().saturating_sub(start)
        )));
    }
    Ok((chunk_type, length, end))
}

fn malformed_glb(message: impl Into<String>) -> ImportError {
    ImportError::new(
        ImportErrorCode::MalformedGlb,
        format!("malformed GLB: {}", message.into()),
    )
}

fn map_gltf_error(error: gltf::Error) -> ImportError {
    match &error {
        gltf::Error::Validation(errors) => {
            let unsupported = errors
                .iter()
                .any(|(_, validation)| *validation == ValidationError::Unsupported);
            let code = if unsupported {
                ImportErrorCode::UnsupportedExtension
            } else {
                ImportErrorCode::InvalidDocument
            };
            let mut message = String::from("glTF validation failed");
            for (path, validation) in errors.iter().take(8) {
                message.push_str(&format!("; {path}: {validation}"));
            }
            ImportError::new(code, message)
        }
        gltf::Error::Deserialize(error) => ImportError::new(
            ImportErrorCode::MalformedDocument,
            format!("invalid glTF JSON: {error}"),
        ),
        gltf::Error::Binary(error) => {
            ImportError::new(ImportErrorCode::MalformedGlb, format!("malformed GLB: {error}"))
        }
        gltf::Error::Io(error) => ImportError::new(
            ImportErrorCode::Io,
            format!("cannot read glTF data: {error}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::percent_decode;

    #[test]
    fn percent_decoding_is_strict() {
        assert_eq!(
            percent_decode("folder/model.bin").unwrap(),
            "folder/model.bin"
        );
        assert_eq!(
            percent_decode("space%20name.bin").unwrap(),
            "space name.bin"
        );
        assert!(percent_decode("bad%2").is_err());
        assert!(percent_decode("bad%zz").is_err());
    }
}