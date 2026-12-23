//! Deterministic golden-frame corpus over the public engine API.
//!
//! Seven scenes cover solid and rounded rectangles, ellipses, inside strokes,
//! post effects, HTML/CSS gradients, bundled text, an imported GLB triangle,
//! and a timeline overlay. Each case is rendered twice with the CPU backend at
//! fixed frames and compared byte for byte; expected BLAKE3 hashes live in
//! `corpus/golden_frames.json`.
//!
//! Regenerate intentionally with:
//!
//! ```text
//! NINOCUT_CONFORMANCE_UPDATE=1 cargo test -p ninocut-conformance --test golden_frames
//! ```
//!
//! The environment variable is read by the test only. No build script, CLI
//! command, or runtime path depends on it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ninocut_anim::{ClipId, TransitionKind};
use ninocut_core::{AssetId, Color, FrameIndex, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::{
    AssetMap, RenderOptions, SceneRenderer, TimelineOverlay, TimelineOverlayTransition,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{
    CornerRadii, Effect, FontStyle, Node, NodeKind, Scene, Stroke, TextAlign, TextStyle,
    TextBoxSize,
};
use ninocut_text::{FontBook, GenericFamily};
use serde::{Deserialize, Serialize};

use crate::{ConformanceError, ConformanceResult};

/// Corpus document schema.
pub const GOLDEN_CORPUS_SCHEMA: &str = "ninocut.conformance.golden/v1";

/// Environment variable that regenerates the corpus from the tests.
pub const UPDATE_ENV: &str = "NINOCUT_CONFORMANCE_UPDATE";

/// One prepared scene plus everything needed to render it.
///
/// `sizes` are output resolutions; `frames` are fixed frame indices. The same
/// scene is rendered at every size/frame pair.
pub struct PreparedScene {
    pub id: String,
    pub scene: Scene,
    pub assets: AssetMap,
    pub overlays: Vec<TimelineOverlay>,
    pub sizes: Vec<(u32, u32)>,
    pub frames: Vec<FrameIndex>,
}

/// One corpus case before rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseSpec {
    /// Stable case id such as `shape-mosaic@64x64:f15`.
    pub id: String,
    /// Scene id the case renders.
    pub scene: String,
    pub width: u32,
    pub height: u32,
    pub frame: FrameIndex,
}

/// One checked-in golden hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenFrameCase {
    pub id: String,
    pub scene: String,
    pub width: u32,
    pub height: u32,
    pub frame: FrameIndex,
    /// BLAKE3 over width, height, and RGBA8 pixels, matching
    /// `ninocut_render::Frame::content_hash`.
    pub blake3: String,
}

/// Checked-in corpus document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoldenCorpus {
    pub schema: String,
    pub renderer: String,
    /// Rational frame rate such as `30/1`.
    pub frame_rate: String,
    pub cases: Vec<GoldenFrameCase>,
}

/// Fixed conformance frame rate.
pub fn frame_rate() -> ConformanceResult<FrameRate> {
    FrameRate::new(30, 1).map_err(|error| ConformanceError::Invalid(error.to_string()))
}

fn seconds(numerator: i64, denominator: i64) -> ConformanceResult<Time> {
    Time::new(numerator, denominator).map_err(|error| ConformanceError::Invalid(error.to_string()))
}

fn node_id(value: &str) -> ConformanceResult<NodeId> {
    NodeId::new(value)
        .map_err(|error| ConformanceError::Invalid(format!("invalid node id `{value}`: {error}")))
}

fn asset_id(value: &str) -> ConformanceResult<AssetId> {
    AssetId::new(value)
        .map_err(|error| ConformanceError::Invalid(format!("invalid asset id `{value}`: {error}")))
}

fn clip_id(value: &str) -> ConformanceResult<ClipId> {
    ClipId::new(value)
        .map_err(|error| ConformanceError::Invalid(format!("invalid clip id `{value}`: {error}")))
}

fn srgb(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_srgba8(r, g, b, a)
}

/// Directory that holds the bundled OFL Noto Sans face.
pub fn bundled_font_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("fonts")
}

/// Load the bundled font set, or return `None` when the face is absent.
///
/// The text scene is skipped in that case. Other scenes do not use text.
pub fn golden_font_book() -> ConformanceResult<Option<FontBook>> {
    let path = bundled_font_dir().join("NotoSans-Regular.ttf");
    if !path.is_file() {
        return Ok(None);
    }
    let mut book = FontBook::empty();
    let _faces = book.load_file(&path)?;
    let _ = book.set_generic_family(GenericFamily::SansSerif, "Noto Sans");
    Ok(Some(book))
}

/// CPU reference renderer pinned to the bundled font set and the default frame
/// cache budget, regardless of ambient environment variables.
pub fn golden_renderer() -> ConformanceResult<SceneRenderer> {
    let renderer = match golden_font_book()? {
        Some(book) => SceneRenderer::with_font_book(Backend::Cpu, book)?,
        None => SceneRenderer::new(Backend::Cpu)?,
    };
    renderer.set_cache_budget(ninocut_engine::render::DEFAULT_FRAME_CACHE_BYTES);
    Ok(renderer)
}

/// Build every prepared scene. The text scene is present only when the bundled
/// font exists.
pub fn prepared_scenes() -> ConformanceResult<Vec<PreparedScene>> {
    let has_font = golden_font_book()?.is_some();
    let mut scenes = vec![
        shape_mosaic()?,
        strokes()?,
        effects()?,
        html_gradient()?,
        glb_triangle()?,
        timeline_overlay()?,
    ];
    if has_font {
        scenes.insert(4, text()?);
    }
    Ok(scenes)
}

/// Expand every prepared scene into its resolution/frame cases.
#[must_use]
pub fn case_specs(prepared: &[PreparedScene]) -> Vec<CaseSpec> {
    let mut specs = Vec::new();
    for scene in prepared {
        for &(width, height) in &scene.sizes {
            for &frame in &scene.frames {
                specs.push(CaseSpec {
                    id: format!("{}@{width}x{height}:f{frame}", scene.id),
                    scene: scene.id.clone(),
                    width,
                    height,
                    frame,
                });
            }
        }
    }
    specs
}

fn with_options(width: u32, height: u32) -> RenderOptions {
    RenderOptions {
        width: Some(width),
        height: Some(height),
        backend: Backend::Cpu,
        motion_blur: None,
    }
}

/// Render one case. Fatal warnings are treated as failures so a missing font,
/// asset, or failed HTML compile cannot silently become golden evidence. The
/// recoverable `html_malformed_html` diagnostic is allowed; it does not change
/// pixels.
pub fn render_case(
    prepared: &PreparedScene,
    spec: &CaseSpec,
    frame_rate: FrameRate,
    renderer: &SceneRenderer,
) -> ConformanceResult<Frame> {
    if spec.scene != prepared.id {
        return Err(ConformanceError::Invalid(format!(
            "case `{}` expects scene `{}`, got `{}`",
            spec.id, spec.scene, prepared.id
        )));
    }
    if spec.width == 0 || spec.height == 0 {
        return Err(ConformanceError::Invalid(format!(
            "case `{}` has an empty render target",
            spec.id
        )));
    }
    let rendered = renderer.render_with_overlays(
        &prepared.scene,
        &prepared.assets,
        &prepared.overlays,
        spec.frame,
        frame_rate,
        with_options(spec.width, spec.height),
    )?;
    // `html_malformed_html` is a recoverable HTML5 tree-construction diagnostic
    // for genuinely malformed markup. It does not change the painted pixels, so
    // it is allowed here. The text golden scene's
    // fixed 112x46 box intentionally clips its third wrapped line, so its
    // fixed-box clipping warning (`text_truncated`) is expected and does not
    // change the painted pixels. Every other warning (missing asset, failed
    // HTML compile, missing font/glyph, unsupported gradient) would make the
    // golden intent ambiguous.
    let fatal: Vec<String> = rendered
        .warnings
        .iter()
        .filter(|warning| {
            warning.code != "html_malformed_html"
                && !(warning.code == "text_truncated"
                    && warning
                        .node
                        .as_ref()
                        .is_some_and(|node| node.as_str() == "text-label"))
        })
        .map(|warning| format!("{}: {}", warning.code, warning.message))
        .collect();
    if !fatal.is_empty() {
        return Err(ConformanceError::RenderWarnings {
            case: spec.id.clone(),
            warnings: fatal,
        });
    }
    Ok(rendered.frame)
}

/// BLAKE3 over the same domain as `Frame::content_hash`.
#[must_use]
pub fn hash_frame(frame: &Frame) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&frame.width().to_le_bytes());
    hasher.update(&frame.height().to_le_bytes());
    hasher.update(frame.pixels());
    hasher.finalize().to_hex().to_string()
}

/// Path of the checked-in corpus.
#[must_use]
pub fn corpus_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("corpus")
        .join("golden_frames.json")
}

/// Whether the test-only regeneration path was requested.
#[must_use]
pub fn update_requested() -> bool {
    std::env::var(UPDATE_ENV)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

/// Render every case and build the corpus document.
pub fn generate_corpus() -> ConformanceResult<GoldenCorpus> {
    let prepared = prepared_scenes()?;
    let renderer = golden_renderer()?;
    let rate = frame_rate()?;
    let mut cases = Vec::new();
    for spec in case_specs(&prepared) {
        let scene = prepared
            .iter()
            .find(|scene| scene.id == spec.scene)
            .ok_or_else(|| {
                ConformanceError::Invalid(format!(
                    "case `{}` references missing scene `{}`",
                    spec.id, spec.scene
                ))
            })?;
        let frame = render_case(scene, &spec, rate, &renderer)?;
        cases.push(GoldenFrameCase {
            id: spec.id,
            scene: spec.scene,
            width: spec.width,
            height: spec.height,
            frame: spec.frame,
            blake3: hash_frame(&frame),
        });
    }
    cases.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(GoldenCorpus {
        schema: GOLDEN_CORPUS_SCHEMA.to_string(),
        renderer: "cpu".to_string(),
        frame_rate: format!("{}/{}", rate.numerator, rate.denominator),
        cases,
    })
}

/// Read a corpus file.
pub fn read_corpus_file(path: &Path) -> ConformanceResult<GoldenCorpus> {
    let raw = std::fs::read_to_string(path)?;
    let corpus: GoldenCorpus = serde_json::from_str(&raw)?;
    Ok(corpus)
}

/// Write a corpus file with deterministic pretty JSON and a trailing newline.
pub fn write_corpus_file(corpus: &GoldenCorpus, path: &Path) -> ConformanceResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut raw = serde_json::to_string_pretty(corpus)?;
    raw.push('\n');
    std::fs::write(path, raw)?;
    Ok(())
}

/// Look up a case by its id.
#[must_use]
pub fn case_map(corpus: &GoldenCorpus) -> BTreeMap<&str, &GoldenFrameCase> {
    corpus
        .cases
        .iter()
        .map(|case| (case.id.as_str(), case))
        .collect()
}

// ---------------------------------------------------------------------------
// Scene definitions
// ---------------------------------------------------------------------------

fn shape_mosaic() -> ConformanceResult<PreparedScene> {
    let mut scene = Scene::new(64.0, 64.0, srgb(9, 12, 22, 255))?;

    let mut base = Node::new(
        node_id("mosaic-base")?,
        NodeKind::Rect {
            size: Vec2::new(60.0, 60.0),
            corner_radii: CornerRadii::uniform(12.0),
        },
    );
    base.material.fill = Some(srgb(22, 30, 52, 255));
    base.transform.position = Vec3::new(2.0, 2.0, 0.0);
    scene.add_node(base)?;

    let mut card = Node::new(
        node_id("mosaic-card")?,
        NodeKind::Rect {
            size: Vec2::new(24.0, 34.0),
            corner_radii: CornerRadii::uniform(8.0),
        },
    );
    card.material.fill = Some(srgb(42, 196, 176, 235));
    card.transform.position = Vec3::new(8.0, 8.0, 0.0);
    card.effects = vec![Effect::Shadow {
        color: srgb(0, 0, 0, 180),
        offset: Vec2::new(3.0, 4.0),
        blur: 3.0,
    }];
    scene.add_node(card)?;

    let mut dot = Node::new(
        node_id("mosaic-dot")?,
        NodeKind::Ellipse {
            radii: Vec2::new(11.0, 11.0),
        },
    );
    dot.material.fill = Some(srgb(255, 132, 78, 255));
    dot.transform.position = Vec3::new(36.0, 10.0, 0.0);
    scene.add_node(dot)?;

    let bar_id = node_id("mosaic-bar")?;
    let mut bar = Node::new(
        bar_id.clone(),
        NodeKind::Rect {
            size: Vec2::new(42.0, 6.0),
            corner_radii: CornerRadii::uniform(3.0),
        },
    );
    bar.material.fill = Some(srgb(255, 214, 102, 255));
    bar.transform.position = Vec3::new(11.0, 48.0, 0.0);
    scene.add_node(bar)?;

    let clip = ninocut_anim::slide_in(
        clip_id("mosaic-slide")?,
        Time::ZERO,
        seconds(1, 1)?,
        Vec3::new(-16.0, 0.0, 0.0),
        Vec3::ZERO,
    )?;
    scene.attach_animation(&bar_id, clip)?;

    Ok(PreparedScene {
        id: "shape-mosaic".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: Vec::new(),
        sizes: vec![(64, 64), (128, 128)],
        frames: vec![0, 15, 30],
    })
}

fn strokes() -> ConformanceResult<PreparedScene> {
    let mut scene = Scene::new(64.0, 64.0, srgb(5, 7, 13, 255))?;

    let mut ring = Node::new(
        node_id("stroke-ring")?,
        NodeKind::Ellipse {
            radii: Vec2::new(13.5, 13.5),
        },
    );
    ring.transform.position = Vec3::new(6.0, 7.0, 0.0);
    ring.material.fill = Some(srgb(18, 24, 42, 255));
    ring.material.stroke = Some(Stroke {
        color: srgb(236, 242, 255, 255),
        width: 3.0,
    });
    scene.add_node(ring)?;

    let mut pill = Node::new(
        node_id("stroke-pill")?,
        NodeKind::Rect {
            size: Vec2::new(24.0, 42.0),
            corner_radii: CornerRadii::uniform(12.0),
        },
    );
    pill.transform.position = Vec3::new(34.0, 7.0, 0.0);
    pill.material.fill = None;
    pill.material.stroke = Some(Stroke {
        color: srgb(92, 200, 255, 255),
        width: 4.0,
    });
    scene.add_node(pill)?;

    let mut underline = Node::new(
        node_id("stroke-underline")?,
        NodeKind::Rect {
            size: Vec2::new(52.0, 8.0),
            corner_radii: CornerRadii::uniform(4.0),
        },
    );
    underline.transform.position = Vec3::new(6.0, 52.0, 0.0);
    underline.material.fill = None;
    underline.material.stroke = Some(Stroke {
        color: srgb(255, 181, 71, 255),
        width: 2.0,
    });
    scene.add_node(underline)?;

    Ok(PreparedScene {
        id: "strokes".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: Vec::new(),
        sizes: vec![(64, 64)],
        frames: vec![0],
    })
}

fn effects() -> ConformanceResult<PreparedScene> {
    let mut scene = Scene::new(64.0, 64.0, srgb(10, 10, 14, 255))?;

    let mut blurred = Node::new(
        node_id("effect-card")?,
        NodeKind::Rect {
            size: Vec2::new(38.0, 34.0),
            corner_radii: CornerRadii::uniform(10.0),
        },
    );
    blurred.material.fill = Some(srgb(230, 70, 90, 255));
    blurred.transform.position = Vec3::new(10.0, 12.0, 0.0);
    blurred.effects = vec![
        Effect::Shadow {
            color: srgb(0, 0, 0, 170),
            offset: Vec2::new(5.0, 4.0),
            blur: 5.0,
        },
        Effect::Blur { radius: 3.0 },
    ];
    scene.add_node(blurred)?;

    let mut glow = Node::new(
        node_id("effect-glow")?,
        NodeKind::Ellipse {
            radii: Vec2::new(9.0, 9.0),
        },
    );
    glow.material.fill = Some(srgb(255, 226, 128, 210));
    glow.transform.position = Vec3::new(42.0, 38.0, 0.0);
    scene.add_node(glow)?;

    Ok(PreparedScene {
        id: "effects".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: Vec::new(),
        sizes: vec![(64, 64)],
        frames: vec![0],
    })
}

fn html_gradient() -> ConformanceResult<PreparedScene> {
    const MARKUP: &str = concat!(
        "<div style=\"width:54px;height:54px;margin-left:5px;margin-top:5px;",
        "border-radius:14px;",
        "background-image:linear-gradient(135deg,#ff3b30 0%,#5856d6 55%,#34c759 100%);",
        "box-shadow:0 3px 6px #000000\"></div>"
    );
    let mut scene = Scene::new(64.0, 64.0, srgb(8, 10, 16, 255))?;
    let node = Node::new(
        node_id("html-gradient-card")?,
        NodeKind::html(MARKUP, Vec2::new(64.0, 64.0)),
    );
    scene.add_node(node)?;
    Ok(PreparedScene {
        id: "html-gradient".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: Vec::new(),
        sizes: vec![(64, 64)],
        frames: vec![0],
    })
}

fn text() -> ConformanceResult<PreparedScene> {
    let mut scene = Scene::new(128.0, 64.0, srgb(15, 19, 33, 255))?;

    let mut backdrop = Node::new(
        node_id("text-backdrop")?,
        NodeKind::Rect {
            size: Vec2::new(120.0, 52.0),
            corner_radii: CornerRadii::uniform(8.0),
        },
    );
    backdrop.material.fill = Some(srgb(24, 30, 50, 255));
    backdrop.transform.position = Vec3::new(4.0, 6.0, 0.0);
    scene.add_node(backdrop)?;

    let style = TextStyle {
        font_family: "Noto Sans".to_string(),
        font_size: 15.0,
        font_weight: 400,
        font_style: FontStyle::Normal,
        color: srgb(238, 242, 255, 255),
        line_height: 1.3,
        letter_spacing: 0.25,
        align: TextAlign::Left,
        max_width: Some(112.0),
    };
    let mut label = Node::new(
        node_id("text-label")?,
        NodeKind::Text {
            content: "NinoCut conformance\nframe 0123".to_string(),
            style,
            box_size: Some(TextBoxSize::Fixed(Vec2::new(112.0, 46.0))),
        },
    );
    label.transform.position = Vec3::new(8.0, 9.0, 0.0);
    scene.add_node(label)?;

    Ok(PreparedScene {
        id: "text".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: Vec::new(),
        sizes: vec![(128, 64)],
        frames: vec![0],
    })
}

/// Minimal GLB with one triangle, one material, and one perspective camera.
///
/// The JSON and binary chunks are built in memory; the corpus is therefore
/// self-contained and does not depend on an external fixture file.
pub fn glb_fixture_bytes() -> ConformanceResult<Vec<u8>> {
    let positions: [[f32; 3]; 3] = [[-1.0, -0.8, 0.0], [1.0, -0.8, 0.0], [0.0, 0.9, 0.0]];
    let normals: [[f32; 3]; 3] = [[0.0, 0.0, 1.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
    let mut bin = Vec::with_capacity(72);
    for vertex in &positions {
        for component in vertex {
            bin.extend_from_slice(&component.to_le_bytes());
        }
    }
    for vertex in &normals {
        for component in vertex {
            bin.extend_from_slice(&component.to_le_bytes());
        }
    }

    let json = serde_json::json!({
        "asset": { "version": "2.0", "generator": "ninocut-conformance" },
        "scene": 0,
        "scenes": [ { "name": "Conformance", "nodes": [0, 1] } ],
        "nodes": [
            { "name": "Triangle", "mesh": 0 },
            { "name": "Camera", "camera": 0, "translation": [0.0, 0.0, 3.2] }
        ],
        "meshes": [
            {
                "name": "TriangleMesh",
                "primitives": [
                    {
                        "attributes": { "POSITION": 0, "NORMAL": 1 },
                        "material": 0
                    }
                ]
            }
        ],
        "materials": [
            {
                "name": "Clay",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.92, 0.42, 0.18, 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.75
                }
            }
        ],
        "buffers": [ { "byteLength": 72 } ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 36 }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [-1.0, -0.8, 0.0],
                "max": [1.0, 0.9, 0.0]
            },
            {
                "bufferView": 1,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3"
            }
        ],
        "cameras": [
            {
                "name": "MainCamera",
                "type": "perspective",
                "perspective": { "yfov": 0.7853982, "znear": 0.1, "zfar": 100.0 }
            }
        ]
    });
    let mut json_chunk = serde_json::to_vec(&json)?;
    while json_chunk.len() % 4 != 0 {
        json_chunk.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let total = 12 + 8 + json_chunk.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_chunk.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_chunk);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    Ok(glb)
}

fn glb_triangle() -> ConformanceResult<PreparedScene> {
    let model = ninocut_3d::import_bytes(&glb_fixture_bytes()?, None)?;
    let asset = asset_id("triangle")?;
    let mut assets = AssetMap::new();
    let _ = assets.insert_model(asset.clone(), model);

    let mut scene = Scene::new(64.0, 64.0, srgb(12, 16, 26, 255))?;
    let mut mesh = Node::new(
        node_id("glb-triangle")?,
        NodeKind::mesh_sized(asset, Vec2::new(64.0, 64.0)),
    );
    mesh.transform.position = Vec3::ZERO;
    scene.add_node(mesh)?;

    Ok(PreparedScene {
        id: "glb-triangle".to_string(),
        scene,
        assets,
        overlays: Vec::new(),
        sizes: vec![(64, 64)],
        frames: vec![0],
    })
}

fn timeline_overlay() -> ConformanceResult<PreparedScene> {
    let mut scene = Scene::new(64.0, 64.0, srgb(7, 9, 15, 255))?;

    let mut card = Node::new(
        node_id("overlay-card")?,
        NodeKind::Rect {
            size: Vec2::new(52.0, 36.0),
            corner_radii: CornerRadii::uniform(9.0),
        },
    );
    card.material.fill = Some(srgb(30, 40, 66, 255));
    card.transform.position = Vec3::new(6.0, 14.0, 0.0);
    scene.add_node(card)?;

    let mut dot = Node::new(
        node_id("overlay-dot")?,
        NodeKind::Ellipse {
            radii: Vec2::new(8.0, 8.0),
        },
    );
    dot.material.fill = Some(srgb(255, 96, 128, 255));
    dot.transform.position = Vec3::new(10.0, 10.0, 0.0);
    scene.add_node(dot)?;

    let mut frame = Frame::new(24, 24)?;
    for y in 0..24u32 {
        for x in 0..24u32 {
            let band = ((x / 4) + (y / 4)) % 2;
            let red = if band == 0 { 235 } else { 36 };
            let green = 80 + (x * 6) as u8;
            let blue = 255 - (y * 7) as u8;
            frame.set_pixel(x, y, [red, green, blue, 255]);
        }
    }

    let overlay = TimelineOverlay {
        id: node_id("media-overlay")?,
        frame: Arc::new(frame),
        opacity: 0.82,
        transition: Some(TimelineOverlayTransition {
            kind: TransitionKind::Wipe,
            visible: 0.7,
        }),
    };

    Ok(PreparedScene {
        id: "timeline-overlay".to_string(),
        scene,
        assets: AssetMap::new(),
        overlays: vec![overlay],
        sizes: vec![(64, 64)],
        frames: vec![0],
    })
}