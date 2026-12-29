//! Current-frame HTML export with semantic DOM and per-node raster fallback.
//!
//! The exporter evaluates the requested frame through the same renderer inputs
//! as raster output: rational time, scene animations, HTML forced states,
//! decoded assets, fonts, timeline overlays, and the selected backend. Each
//! scene node (and timeline overlay) becomes its own addressable element with
//! deterministic JSON metadata comments. Shapes, images, and HTML nodes use
//! semantic DOM/CSS; text, video, Mesh3D, and native effects/non-normal blends
//! use per-node PNG tiles rendered by NinoCut. A whole-frame image is never
//! embedded.
//!
//! See `docs/adr/0014-html-frame-export-parity.md` for the parity contract.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use ninocut_anim::{AnimationChannel, AnimationSample, PropertyPath};
use ninocut_core::{
    BlendMode, Color, FrameIndex, FrameRate, NodeId, Rect, Time, Transform, Vec2, Vec3,
};
use ninocut_render::display::Affine;
use ninocut_render::{
    resolve_gradient_stops, Backend, Frame, GradientStop as RenderGradientStop, PluginEffectHost,
};
use ninocut_scene::{
    flatten_path, precomp_local_time, AnchorMode, Effect, Gradient, GradientKind, ImageFit, Mask,
    Material, Node, NodeKind, PathCommand, PathFillRule, RadialShape as SceneRadialShape, Scene,
    TextBoxSize,
};
use ninocut_text::TextRenderer;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::assets::AssetMap;
use crate::html_bridge::{self, HtmlStates};
use crate::html_export::{css_color, escape_html, number, px};
use crate::html_frame_timeline::{transition_kind_name, HtmlTimelineMetadata};
use crate::render::{
    apply_animation_sample, fitted_bounds, local_affine_for_node, local_affine_for_parts,
    lock_text, measure_scene_text, resolve_motion_blur, RenderOptions, RenderWarning, SceneRenderer,
    TextNodeMetrics,
};
use crate::timeline::{TimelineOverlay, TimelineOverlayTransition};
use crate::{EngineError, EngineResult};

pub const HTML_FRAME_SCHEMA: &str = "ninocut.htmlframe/v1";
pub const HTML_NODE_SCHEMA: &str = "ninocut.html-node/v1";
const PAGE_BACKGROUND: &str = "#0d0d0f";

/// Options for one current-frame HTML export.
#[derive(Debug, Clone, Copy)]
pub struct HtmlFrameExportOptions {
    pub frame: FrameIndex,
    pub frame_rate: FrameRate,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl HtmlFrameExportOptions {
    #[must_use]
    pub const fn new(frame: FrameIndex, frame_rate: FrameRate) -> Self {
        Self {
            frame,
            frame_rate,
            width: None,
            height: None,
        }
    }
}

/// How faithfully one feature is represented in the HTML document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HtmlParity {
    /// Primitive geometry/color expected to match at 1:1 CSS pixels. This is
    /// not a browser screenshot byte-parity guarantee.
    Exact,
    /// Semantic DOM/CSS whose browser rasterization or color math can differ.
    Approximate,
    /// NinoCut rendered the node into its own cropped PNG tile.
    RasterFallback,
    /// The renderer painted nothing because required input is unavailable or an
    /// error was reported.
    Unsupported,
}

impl HtmlParity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Approximate => "approximate",
            Self::RasterFallback => "raster_fallback",
            Self::Unsupported => "unsupported",
        }
    }

    const fn rank(self) -> u8 {
        match self {
            Self::Exact => 0,
            Self::Approximate => 1,
            Self::RasterFallback => 2,
            Self::Unsupported => 3,
        }
    }
}

/// One named parity decision inside a node.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlFeatureParity {
    pub feature: String,
    pub parity: HtmlParity,
    pub detail: String,
}

/// Per-object parity detail.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlNodeParity {
    pub node: String,
    pub kind: String,
    pub parity: HtmlParity,
    pub features: Vec<HtmlFeatureParity>,
}

/// Counts of exported objects (scene nodes plus timeline overlays) by overall
/// parity class.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct HtmlParityCounts {
    pub exact: usize,
    pub approximate: usize,
    pub raster_fallback: usize,
    pub unsupported: usize,
}

impl HtmlParityCounts {
    fn record(&mut self, parity: HtmlParity) {
        match parity {
            HtmlParity::Exact => self.exact += 1,
            HtmlParity::Approximate => self.approximate += 1,
            HtmlParity::RasterFallback => self.raster_fallback += 1,
            HtmlParity::Unsupported => self.unsupported += 1,
        }
    }
}

/// Machine-readable report returned with the HTML document.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlFrameExportReport {
    pub schema: String,
    pub frame: FrameIndex,
    pub fps: FrameRate,
    pub time: Time,
    pub width: u32,
    pub height: u32,
    pub backend: String,
    pub scene_hash: String,
    pub nodes: usize,
    pub overlays: usize,
    pub parity: HtmlParityCounts,
    pub node_parity: Vec<HtmlNodeParity>,
    pub warnings: Vec<RenderWarning>,
    /// Project timeline state when exported through
    /// `SceneRenderer::export_html_frame_with_timeline`.
    pub timeline: Option<HtmlTimelineMetadata>,
}

/// Result of a current-frame HTML export.
#[derive(Debug, Clone)]
pub struct HtmlFrameExport {
    pub html: String,
    pub report: HtmlFrameExportReport,
}

#[derive(Debug, Clone)]
struct Evaluated {
    node: Node,
    local_bounds: Rect,
    local_affine: Affine,
    world: Affine,
    effective_opacity: f32,
    effective_visible: bool,
    rendered: bool,
    text_metrics: Option<TextNodeMetrics>,
}

#[derive(Debug, Clone)]
struct Ancestor {
    id: NodeId,
    transform: Transform,
    anchor_mode: AnchorMode,
    opacity: f32,
    visible: bool,
    local_bounds: Rect,
    masks: Vec<Mask>,
}

struct Tile {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    data_uri: String,
}

struct BakedScope<'a> {
    carrier: &'a NodeId,
    block_ids: &'a [String],
    tile: &'a Tile,
    backdrop_baked: bool,
}

struct FrameExporter<'a> {
    renderer: &'a SceneRenderer,
    scene: &'a Scene,
    assets: &'a AssetMap,
    html_states: &'a HtmlStates,
    frame: FrameIndex,
    frame_rate: FrameRate,
    time: Time,
    width: u32,
    height: u32,
    samples: BTreeMap<NodeId, AnimationSample>,
    warnings: Vec<RenderWarning>,
    body: String,
    paint_index: usize,
    overlays: usize,
    node_parity: Vec<HtmlNodeParity>,
    counts: HtmlParityCounts,
    timeline: Option<&'a HtmlTimelineMetadata>,
    plugins: Option<&'a dyn PluginEffectHost>,
    motion_blur_active: bool,
    root_backdrop_baked: bool,
}

pub(crate) fn export_html_frame_with_timeline(
    renderer: &SceneRenderer,
    scene: &Scene,
    assets: &AssetMap,
    html_states: &HtmlStates,
    overlays: &[TimelineOverlay],
    options: HtmlFrameExportOptions,
    timeline: Option<&HtmlTimelineMetadata>,
    plugins: Option<&dyn PluginEffectHost>,
) -> EngineResult<HtmlFrameExport> {
    if options.frame_rate.numerator == 0 || options.frame_rate.denominator == 0 {
        return Err(EngineError::invalid("frame rate must be positive"));
    }
    scene.validate()?;
    let width = options
        .width
        .unwrap_or_else(|| scene.width().round().max(1.0) as u32);
    let height = options
        .height
        .unwrap_or_else(|| scene.height().round().max(1.0) as u32);
    if width == 0 || height == 0 {
        return Err(EngineError::invalid("render size must be positive"));
    }
    if !(scene.width() > 0.0) || !(scene.height() > 0.0) {
        return Err(EngineError::invalid("scene size must be positive"));
    }
    let motion_blur = resolve_motion_blur(scene, None)?;
    let motion_blur_active = motion_blur.is_active();

    let reference = renderer.render_with_overlays_and_states_with_plugins(
        scene,
        assets,
        html_states,
        overlays,
        options.frame,
        options.frame_rate,
        RenderOptions {
            width: Some(width),
            height: Some(height),
            backend: renderer.backend(),
            motion_blur: None,
        },
        plugins,
    )?;
    let actual_backend = reference.backend;
    let time = Time::from_frames(options.frame, options.frame_rate);
    let samples = scene.evaluate_scene_animations(time)?;
    let root_affine = Affine {
        m11: width as f32 / scene.width(),
        m22: height as f32 / scene.height(),
        ..Affine::IDENTITY
    };
    let scene_hash = scene.content_hash_hex()?;

    let mut warnings = reference.warnings;
    if motion_blur_active {
        warnings.push(RenderWarning {
            node: None,
            code: "motion_blur_html_export_unsupported".to_owned(),
            message: format!(
                "scene motion blur is active ({} sample(s), shutter angle {} degrees), but current-frame HTML export does not apply temporal subframe accumulation to semantic DOM or per-node/scope raster tiles; exported elements reflect the unblurred frame-center state and per-node parity marks motion_blur unsupported. Render raster output with the same backend for pixel-accurate motion blur.",
                motion_blur.samples, motion_blur.shutter_angle_degrees
            ),
        });
    }

    let mut exporter = FrameExporter {
        renderer,
        scene,
        assets,
        html_states,
        frame: options.frame,
        frame_rate: options.frame_rate,
        time,
        width,
        height,
        samples,
        warnings,
        body: String::new(),
        paint_index: 0,
        overlays: overlays.len(),
        node_parity: Vec::new(),
        counts: HtmlParityCounts::default(),
        timeline,
        plugins,
        motion_blur_active,
        root_backdrop_baked: false,
    };

    let mut ancestors = Vec::new();
    let mut path = Vec::new();
    exporter.write_children(
        scene.roots(),
        root_affine,
        1.0,
        true,
        &mut ancestors,
        &mut path,
    )?;
    for overlay in overlays {
        exporter.write_overlay(overlay)?;
    }

    let counts = exporter.counts;
    let nodes = scene.node_count();
    let overlays_count = exporter.overlays;
    let warnings = exporter.warnings.clone();
    let body = std::mem::take(&mut exporter.body);
    let timeline_value = match timeline {
        Some(metadata) => to_json(metadata)?,
        None => Value::Null,
    };
    let doc_meta = json!({
        "schema": HTML_FRAME_SCHEMA,
        "frame": options.frame,
        "fps": {"numerator": options.frame_rate.numerator, "denominator": options.frame_rate.denominator},
        "time": {"numerator": time.numerator, "denominator": time.denominator},
        "width": width,
        "height": height,
        "backend": backend_name(actual_backend),
        "scene_hash": scene_hash.clone(),
        "nodes": nodes,
        "overlays": overlays_count,
        "parity": counts,
        "warnings": warnings.clone(),
        "timeline": timeline_value,
        "limitations": [
            "Browser rendering is not verified byte-identical to NinoCut raster output.",
            "Per-node raster fallback tiles cover only that node; adjustment layers rasterize their affected lower-sibling block into a shared scope tile (possibly covering the full affected bounds), trading DOM editability for pixel fidelity in that block. Browser compositing of semi-transparent tiles in sRGB can differ from NinoCut linear-light compositing.",
            "Non-normal blend modes on per-node raster fallback tiles use CSS mix-blend-mode as an approximation; adjustment scope tiles bake internal blends in NinoCut and composite normally. When a root-level scope contains a non-normal blend, the scope tile includes the scene background as the actual renderer backdrop and the root container background is emitted transparent to avoid double compositing; nested groups keep isolated transparent backdrops like the rasterizer.",
            "Path nodes use semantic SVG and are approximate; masks, native gradients on non-path shapes, new effects, and non-normal blends use per-node NinoCut tiles.",
            "HTML node text, gradients, shadows, and opacity use browser primitives and may differ from NinoCut paint.",
            "Active scene motion blur is not applied in exported semantic DOM or per-node/scope raster tiles; exported elements reflect the frame-center state, report warning code motion_blur_html_export_unsupported on the frame report, and every rendered scene node carries motion_blur unsupported parity."
        ]
    });
    let doc_comment = json_in_comment(&doc_meta)?;
    let root_background = if exporter.root_backdrop_baked {
        "transparent".to_owned()
    } else {
        css_color(scene.background())
    };
    let root_style = format!(
        "position:relative;width:{}px;height:{}px;overflow:hidden;isolation:isolate;background-color:{};",
        width,
        height,
        root_background
    );
    let mut html = String::with_capacity(body.len() + 1024);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    let _ = writeln!(html, "<title>NinoCut frame {} HTML export</title>", options.frame);
    let _ = writeln!(
        html,
        "<meta name=\"ninocut-scene-hash\" content=\"{}\">",
        escape_html(&scene_hash)
    );
    let _ = writeln!(html, "<!-- ninocut:frame {doc_comment} -->");
    html.push_str("</head>\n<body style=\"margin:0;padding:0;background-color:");
    html.push_str(PAGE_BACKGROUND);
    html.push_str(";\">\n<div id=\"ninocut-scene\" class=\"ninocut-frame\"");
    let _ = write!(
        html,
        " data-ninocut-export=\"frame\" data-schema=\"{}\" data-frame=\"{}\" data-fps=\"{}/{}\" data-time=\"{}/{}\" data-width=\"{}\" data-height=\"{}\" data-backend=\"{}\" data-scene-hash=\"{}\" data-nodes=\"{}\" data-overlays=\"{}\" data-timeline=\"{}\" data-parity-exact=\"{}\" data-parity-approximate=\"{}\" data-parity-raster-fallback=\"{}\" data-parity-unsupported=\"{}\"",
        HTML_FRAME_SCHEMA,
        options.frame,
        options.frame_rate.numerator,
        options.frame_rate.denominator,
        time.numerator,
        time.denominator,
        width,
        height,
        backend_name(actual_backend),
        escape_html(&scene_hash),
        nodes,
        overlays_count,
        timeline.is_some(),
        counts.exact,
        counts.approximate,
        counts.raster_fallback,
        counts.unsupported
    );
    let _ = writeln!(html, " style=\"{}\">", escape_html(&root_style));
    html.push_str(&body);
    html.push_str("</div>\n</body>\n</html>\n");

    let report = HtmlFrameExportReport {
        schema: HTML_FRAME_SCHEMA.to_owned(),
        frame: options.frame,
        fps: options.frame_rate,
        time,
        width,
        height,
        backend: backend_name(actual_backend).to_owned(),
        scene_hash,
        nodes,
        overlays: overlays_count,
        parity: counts,
        node_parity: exporter.node_parity,
        warnings,
        timeline: timeline.cloned(),
    };
    Ok(HtmlFrameExport { html, report })
}

impl FrameExporter<'_> {
    fn write_children(
        &mut self,
        ids: &[NodeId],
        parent_affine: Affine,
        parent_opacity: f32,
        parent_visible: bool,
        ancestors: &mut Vec<Ancestor>,
        path: &mut Vec<String>,
    ) -> EngineResult<()> {
        if let Some((block_end, needs_backdrop)) =
            self.adjustment_scope_block_end(ids, parent_affine, parent_opacity, parent_visible)?
        {
            let block_ids = &ids[..=block_end];
            let backdrop_baked =
                needs_backdrop && ancestors.is_empty() && self.scene.background().a > 0.0;
            if let Some(tile) = self.render_scope_tile(block_ids, ancestors, backdrop_baked)? {
                let carrier = ids[block_end].clone();
                let scope_ids: Vec<String> = block_ids
                    .iter()
                    .map(|id| id.as_str().to_owned())
                    .collect();
                let scope = BakedScope {
                    carrier: &carrier,
                    block_ids: &scope_ids,
                    tile: &tile,
                    backdrop_baked,
                };
                for (index, id) in block_ids.iter().enumerate() {
                    self.write_baked_node(
                        id,
                        parent_affine,
                        parent_opacity,
                        parent_visible,
                        ancestors,
                        path,
                        &scope,
                        index + 1 == block_ids.len(),
                    )?;
                }
                for id in &ids[block_end + 1..] {
                    self.write_node(
                        id,
                        parent_affine,
                        parent_opacity,
                        parent_visible,
                        ancestors,
                        path,
                    )?;
                }
                return Ok(());
            }
        }
        for id in ids {
            self.write_node(id, parent_affine, parent_opacity, parent_visible, ancestors, path)?;
        }
        Ok(())
    }

    fn adjustment_scope_block_end(
        &self,
        ids: &[NodeId],
        parent_affine: Affine,
        parent_opacity: f32,
        parent_visible: bool,
    ) -> EngineResult<Option<(usize, bool)>> {
        let mut seen_lower_paint = false;
        let mut last_effective = None;
        let mut non_normal_blend = vec![false; ids.len()];
        for (index, id) in ids.iter().enumerate() {
            let Some(node) = self.scene.node(id) else {
                continue;
            };
            let eval = evaluate_node(
                node,
                self.scene,
                self.samples.get(id),
                parent_affine,
                parent_opacity,
                parent_visible,
                self.renderer.text_renderer(),
            )?;
            if !eval.rendered {
                continue;
            }
            if eval.node.adjustment {
                if seen_lower_paint {
                    last_effective = Some(index);
                    non_normal_blend[index] = eval.node.blend_mode != BlendMode::Normal;
                }
            } else {
                seen_lower_paint = true;
                non_normal_blend[index] = eval.node.blend_mode != BlendMode::Normal;
            }
        }
        Ok(last_effective.map(|end| {
            let needs_backdrop = non_normal_blend[..=end].iter().any(|flag| *flag);
            (end, needs_backdrop)
        }))
    }

    fn render_scope_tile(
        &mut self,
        block_ids: &[NodeId],
        ancestors: &[Ancestor],
        bake_backdrop: bool,
    ) -> EngineResult<Option<Tile>> {
        let background = if bake_backdrop {
            self.scene.background()
        } else {
            Color::TRANSPARENT
        };
        let mut temp = Scene::new(self.scene.width(), self.scene.height(), background)?;
        let precomps = self
            .scene
            .precomps()
            .map(|(id, definition)| (id.clone(), definition.clone()))
            .collect();
        temp.set_precomps(precomps)?;
        let mut parent: Option<NodeId> = None;
        for ancestor in ancestors {
            let mut group = Node::group(ancestor.id.clone());
            group.parent = parent.clone();
            group.transform = ancestor_group_transform(
                ancestor.transform,
                ancestor.local_bounds,
                ancestor.anchor_mode,
            );
            group.opacity = ancestor.opacity;
            group.visible = ancestor.visible;
            group.masks = ancestor.masks.clone();
            temp.add_node(group)?;
            parent = Some(ancestor.id.clone());
        }
        for child_id in block_ids {
            self.copy_subtree_from_scene(&mut temp, child_id, &parent)?;
        }
        let rendered = self.renderer.render_with_plugins(
            &temp,
            self.assets,
            self.frame,
            self.frame_rate,
            RenderOptions {
                width: Some(self.width),
                height: Some(self.height),
                backend: self.renderer.backend(),
                motion_blur: None,
            },
            self.plugins,
        )?;
        self.merge_warnings(rendered.warnings);
        let tile = encode_tile(&rendered.frame)?;
        if tile.is_some() && bake_backdrop {
            self.root_backdrop_baked = true;
        }
        Ok(tile)
    }

    fn copy_subtree_from_scene(
        &self,
        temp: &mut Scene,
        id: &NodeId,
        parent: &Option<NodeId>,
    ) -> EngineResult<()> {
        let Some(mut node) = self.scene.node(id).cloned() else {
            return Ok(());
        };
        if let Some(sample) = self.samples.get(id) {
            apply_animation_sample(&mut node, sample);
        }
        let children = std::mem::take(&mut node.children);
        let node_id = node.id.clone();
        node.parent = parent.clone();
        temp.add_node(node)?;
        let child_parent = Some(node_id);
        for child_id in &children {
            self.copy_subtree_from_scene(temp, child_id, &child_parent)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn write_baked_node(
        &mut self,
        id: &NodeId,
        parent_affine: Affine,
        parent_opacity: f32,
        parent_visible: bool,
        ancestors: &mut Vec<Ancestor>,
        path: &mut Vec<String>,
        scope: &BakedScope<'_>,
        emit_scope_tile: bool,
    ) -> EngineResult<()> {
        let Some(node) = self.scene.node(id).cloned() else {
            return Ok(());
        };
        let sample = self.samples.get(id).cloned();
        let eval = evaluate_node(
            &node,
            self.scene,
            sample.as_ref(),
            parent_affine,
            parent_opacity,
            parent_visible,
            self.renderer.text_renderer(),
        )?;
        let paint_index = self.paint_index;
        self.paint_index += 1;
        path.push(node.id.as_str().to_owned());

        let mut parity = Vec::new();
        let mut extra = Map::new();
        let mut inner = String::new();
        let representation;
        if !eval.rendered {
            representation = "hidden";
            add_feature(
                &mut parity,
                "visibility",
                HtmlParity::Exact,
                "not painted: the node or an ancestor is hidden or effective opacity is zero; the element stays in the document with display:none",
            );
        } else if let Some((feature, detail)) =
            baked_missing_feature(self.scene, self.assets, self.time, &eval.node)
        {
            representation = "unsupported";
            add_feature(&mut parity, feature, HtmlParity::Unsupported, &detail);
            add_effect_features(&mut parity, &eval.node, &eval);
            add_mask_features(&mut parity, &eval, ancestors);
        } else if eval.node.adjustment {
            representation = "raster_fallback";
            add_effect_features(&mut parity, &eval.node, &eval);
            add_mask_features(&mut parity, &eval, ancestors);
            let detail = if emit_scope_tile && scope.backdrop_baked {
                "adjustment layer wraps lower siblings in its composition scope and is baked by NinoCut into the shared scope PNG tile carried by this node together with the scene background as its actual root backdrop; native/plugin effects, masks, own opacity, and blend are included and this wrapper is metadata-only"
            } else if emit_scope_tile {
                "adjustment layer wraps lower siblings in its composition scope and is baked by NinoCut into the shared scope PNG tile carried by this node; native/plugin effects, masks, own opacity, and blend are included and this wrapper is metadata-only"
            } else if scope.backdrop_baked {
                "adjustment layer is baked by NinoCut into the shared adjustment-scope PNG tile for this sibling block, which includes the scene background as the root backdrop; native/plugin effects, masks, own opacity, and blend are included and this wrapper is metadata-only"
            } else {
                "adjustment layer is baked by NinoCut into the shared adjustment-scope PNG tile for this sibling block; native/plugin effects, masks, own opacity, and blend are included and this wrapper is metadata-only"
            };
            add_feature(
                &mut parity,
                "adjustment",
                HtmlParity::RasterFallback,
                detail,
            );
            let mut adjustment_raster = json!({
                "baked_into_scope_tile": true,
                "carrier": emit_scope_tile,
                "scope_carrier": scope.carrier.as_str(),
                "block_nodes": scope.block_ids,
                "backdrop_baked": scope.backdrop_baked,
            });
            if emit_scope_tile {
                adjustment_raster["tile"] = json!({
                    "left": scope.tile.left,
                    "top": scope.tile.top,
                    "width": scope.tile.width,
                    "height": scope.tile.height
                });
            }
            extra.insert("adjustment_raster".to_owned(), adjustment_raster);
        } else {
            representation = "raster_fallback";
            add_effect_features(&mut parity, &eval.node, &eval);
            add_mask_features(&mut parity, &eval, ancestors);
            add_feature(
                &mut parity,
                "adjustment_scope",
                HtmlParity::RasterFallback,
                "node is composited by NinoCut inside the shared adjustment-scope PNG tile for its sibling block; this DOM wrapper carries metadata only and its visuals are not separately editable",
            );
        }

        if eval.rendered {
            for (key, value) in self.baked_kind_extra(&node, &eval)? {
                extra.insert(key, value);
            }
            if emit_scope_tile {
                inner = scope_tile_markup(scope);
            }
        }

        if eval.rendered {
            self.add_motion_blur_feature(&mut parity);
        }
        self.open_node_element(
            &node,
            &eval,
            ancestors,
            path,
            paint_index,
            representation,
            &parity,
            extra,
            &inner,
        )?;
        let ancestor = Ancestor {
            id: node.id.clone(),
            transform: eval.node.transform,
            anchor_mode: eval.node.anchor_mode,
            opacity: eval.node.opacity,
            visible: eval.node.visible,
            local_bounds: eval.local_bounds,
            masks: eval.node.masks.clone(),
        };
        ancestors.push(ancestor);
        for child_id in &node.children {
            self.write_baked_node(
                child_id,
                eval.world,
                eval.effective_opacity,
                eval.effective_visible,
                ancestors,
                path,
                scope,
                false,
            )?;
        }
        ancestors.pop();
        self.close_node_element();
        path.pop();
        Ok(())
    }

    fn baked_kind_extra(&self, node: &Node, eval: &Evaluated) -> EngineResult<Map<String, Value>> {
        let mut extra = Map::new();
        match &node.kind {
            NodeKind::Image {
                asset,
                fit,
                corner_radii,
                ..
            } => {
                let image = self.assets.image_at(asset, self.time);
                let mut meta = Map::new();
                meta.insert("asset".to_owned(), json!(asset.as_str()));
                meta.insert("fit".to_owned(), json!(image_fit_name(*fit)));
                if !corner_radii.is_zero() {
                    meta.insert(
                        "corner_radii".to_owned(),
                        json!({
                            "top_left": corner_radii.top_left,
                            "top_right": corner_radii.top_right,
                            "bottom_right": corner_radii.bottom_right,
                            "bottom_left": corner_radii.bottom_left,
                        }),
                    );
                }
                if let Some(frame) = image {
                    meta.insert("intrinsic".to_owned(), json!([frame.width(), frame.height()]));
                }
                extra.insert("image".to_owned(), Value::Object(meta));
            }
            NodeKind::Text {
                content,
                style,
                box_size,
            } => {
                let mut meta = Map::new();
                meta.insert("content".to_owned(), json!(content));
                meta.insert("style".to_owned(), to_json(style)?);
                match box_size {
                    Some(TextBoxSize::Fixed(size)) => {
                        meta.insert("box_size".to_owned(), json!([size.x, size.y]));
                    }
                    Some(TextBoxSize::Auto) | None => {
                        meta.insert("box_size".to_owned(), json!("auto"));
                    }
                }
                if let Some(metrics) = &eval.text_metrics {
                    meta.insert("metrics".to_owned(), to_json(metrics)?);
                }
                extra.insert("text".to_owned(), Value::Object(meta));
            }
            NodeKind::Video {
                asset,
                size,
                source_in,
                source_out,
                speed,
                volume,
                looped,
            } => {
                let decoded = self.assets.video_frame(asset);
                let mut meta = Map::new();
                meta.insert("asset".to_owned(), json!(asset.as_str()));
                meta.insert("size".to_owned(), json!([size.x, size.y]));
                meta.insert("source_in".to_owned(), time_json(*source_in));
                meta.insert(
                    "source_out".to_owned(),
                    source_out.map_or(Value::Null, time_json),
                );
                meta.insert("speed".to_owned(), json!(speed));
                meta.insert("volume".to_owned(), json!(volume));
                meta.insert("looped".to_owned(), json!(looped));
                meta.insert(
                    "timing_rule".to_owned(),
                    json!("source_time = source_in + render_time * speed; source_out caps the playable range; looped wraps inside the range and non-looped clamps to its last frame"),
                );
                meta.insert(
                    "decoded_frame".to_owned(),
                    decoded.map_or(Value::Null, |frame| {
                        json!({"width": frame.width(), "height": frame.height()})
                    }),
                );
                if let Some(frame) = decoded {
                    extra.insert(
                        "video_frame_hash".to_owned(),
                        json!(frame_hash_hex(&frame)),
                    );
                }
                extra.insert("video".to_owned(), Value::Object(meta));
            }
            NodeKind::Html { size, .. } => {
                let mut meta = Map::new();
                meta.insert("viewport".to_owned(), json!([size.x, size.y]));
                if let Some(forced) = self.html_states.get(&node.id) {
                    meta.insert("forced_states".to_owned(), to_json(forced)?);
                }
                if !node.children.is_empty() {
                    meta.insert("mode".to_owned(), json!("container_children_only"));
                    meta.insert(
                        "note".to_owned(),
                        json!("NinoCut renders the node's scene children and ignores this node's own markup"),
                    );
                } else {
                    meta.insert("mode".to_owned(), json!("raster_fallback"));
                    meta.insert(
                        "note".to_owned(),
                        json!("rendered inside a shared adjustment-scope PNG tile"),
                    );
                }
                extra.insert("html".to_owned(), Value::Object(meta));
            }
            NodeKind::Mesh3D { asset, size } => {
                let model = self.assets.model(asset);
                let mut meta = Map::new();
                meta.insert("asset".to_owned(), json!(asset.as_str()));
                meta.insert(
                    "size".to_owned(),
                    size.map_or(Value::Null, |size| json!([size.x, size.y])),
                );
                meta.insert("available".to_owned(), json!(model.is_some()));
                if let Some(model) = model {
                    let animations: Vec<Value> = model
                        .animations
                        .iter()
                        .map(|animation| {
                            json!({
                                "name": animation.name,
                                "channels": animation.channels.len()
                            })
                        })
                        .collect();
                    let camera_node = model.nodes.iter().position(|node| node.camera.is_some());
                    meta.insert("animations".to_owned(), Value::Array(animations));
                    meta.insert(
                        "playback".to_owned(),
                        json!({
                            "starts_at": {"numerator": 0, "denominator": 1},
                            "loops": true,
                            "time": time_json(self.time),
                            "camera_node": camera_node
                        }),
                    );
                }
                extra.insert("mesh3d".to_owned(), Value::Object(meta));
            }
            NodeKind::Precomp {
                precomp,
                time_offset,
                time_scale,
                time_remap,
            } => {
                let definition = self.scene.precomp(precomp);
                let mut meta = Map::new();
                meta.insert("precomp".to_owned(), json!(precomp.as_str()));
                meta.insert("available".to_owned(), json!(definition.is_some()));
                meta.insert("time_offset".to_owned(), time_json(*time_offset));
                meta.insert("time_scale".to_owned(), time_json(*time_scale));
                meta.insert(
                    "local_time".to_owned(),
                    precomp_local_time(self.time, *time_offset, *time_scale, time_remap.as_ref())
                        .map_or(Value::Null, time_json),
                );
                if let Some(definition) = definition {
                    meta.insert("width".to_owned(), json!(definition.width));
                    meta.insert("height".to_owned(), json!(definition.height));
                    meta.insert("nodes".to_owned(), json!(definition.node_count()));
                }
                extra.insert("precomp".to_owned(), Value::Object(meta));
            }
            NodeKind::Path {
                commands,
                closed,
                fill_rule,
            } => {
                let flattened = flatten_path(commands, *closed);
                let mut meta = Map::new();
                meta.insert("commands".to_owned(), to_json(commands)?);
                meta.insert("closed".to_owned(), json!(closed));
                meta.insert("fill_rule".to_owned(), to_json(fill_rule)?);
                meta.insert(
                    "intrinsic_bounds".to_owned(),
                    rect_json(node.intrinsic_bounds()),
                );
                meta.insert("bounds".to_owned(), rect_json(eval.local_bounds));
                meta.insert(
                    "flattened_bounds".to_owned(),
                    flattened.bounds().map_or(Value::Null, rect_json),
                );
                meta.insert(
                    "contours".to_owned(),
                    Value::Array(
                        flattened
                            .contours
                            .iter()
                            .map(|contour| {
                                json!({
                                    "closed": contour.closed,
                                    "points": contour.points.len()
                                })
                            })
                            .collect(),
                    ),
                );
                extra.insert("path".to_owned(), Value::Object(meta));
            }
            NodeKind::Group | NodeKind::Rect { .. } | NodeKind::Ellipse { .. } => {}
        }
        Ok(extra)
    }

    #[allow(clippy::too_many_arguments)]
    fn write_node(
        &mut self,
        id: &NodeId,
        parent_affine: Affine,
        parent_opacity: f32,
        parent_visible: bool,
        ancestors: &mut Vec<Ancestor>,
        path: &mut Vec<String>,
    ) -> EngineResult<()> {
        let Some(node) = self.scene.node(id).cloned() else {
            return Ok(());
        };
        let sample = self.samples.get(id).cloned();
        let eval = evaluate_node(
            &node,
            self.scene,
            sample.as_ref(),
            parent_affine,
            parent_opacity,
            parent_visible,
            self.renderer.text_renderer(),
        )?;
        let paint_index = self.paint_index;
        self.paint_index += 1;
        path.push(node.id.as_str().to_owned());

        let mut parity = Vec::new();
        let mut inner = String::new();
        let representation: &str;
        let mut extra = Map::new();
        let mut skip_children = false;

        if !eval.rendered {
            representation = "hidden";
            add_feature(
                &mut parity,
                "visibility",
                HtmlParity::Exact,
                "not painted: the node or an ancestor is hidden or effective opacity is zero; the element stays in the document with display:none",
            );
        } else {
            match &eval.node.kind {
                NodeKind::Group => {
                    if eval.node.adjustment {
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "adjustment",
                            HtmlParity::Exact,
                            "adjustment layer has no painted lower sibling content in its scope at this frame; it is a no-op and paints nothing",
                        );
                    } else if eval
                        .node
                        .plugin_effects
                        .iter()
                        .any(|effect| effect.enabled)
                        || eval.node.blend_mode != BlendMode::Normal
                    {
                        representation = "raster_fallback";
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        add_feature(
                            &mut parity,
                            "hierarchy",
                            HtmlParity::RasterFallback,
                            "group plugin effects or a non-normal composite blend mode are evaluated by NinoCut over the composed subtree inside a per-group PNG tile; descendant elements are baked into the tile",
                        );
                        if self.fallback_body(&eval.node, &eval, ancestors, &mut inner)? {
                            skip_children = true;
                        }
                    } else {
                        representation = "group";
                        add_feature(
                            &mut parity,
                            "hierarchy",
                            HtmlParity::Exact,
                            "group has no own paint; children are emitted in scene paint order",
                        );
                        if eval.node.opacity < 1.0 {
                            add_feature(
                                &mut parity,
                                "opacity",
                                HtmlParity::Approximate,
                                "composite group opacity flattens children before compositing in NinoCut; per-child browser opacity can differ for overlapping content",
                            );
                        }
                        add_mask_features(&mut parity, &eval, ancestors);
                    }
                }
                NodeKind::Rect { corner_radii, .. } => {
                    if base_fallback_required(&eval, &eval.node, ancestors)
                        || has_material_gradient(&eval.node.material)
                    {
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        add_material_gradient_features(&mut parity, &eval.node.material);
                        add_feature(
                            &mut parity,
                            "shape",
                            HtmlParity::RasterFallback,
                            "rect with native effects, masks, native gradients, or non-normal blend is rendered into a per-node PNG tile",
                        );
                        representation = "raster_fallback";
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else if eval.local_bounds.width <= 0.0 || eval.local_bounds.height <= 0.0 {
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "shape",
                            HtmlParity::Exact,
                            "degenerate rect paints nothing",
                        );
                    } else {
                        representation = "semantic";
                        let radius = [
                            corner_radii.top_left,
                            corner_radii.top_right,
                            corner_radii.bottom_right,
                            corner_radii.bottom_left,
                        ]
                        .into_iter()
                        .fold(f32::INFINITY, f32::min)
                        .max(0.0);
                        emit_shape(
                            &eval.node,
                            &eval,
                            radius,
                            false,
                            &mut inner,
                            &mut parity,
                        )?;
                    }
                }
                NodeKind::Ellipse { .. } => {
                    if base_fallback_required(&eval, &eval.node, ancestors)
                        || has_material_gradient(&eval.node.material)
                    {
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        add_material_gradient_features(&mut parity, &eval.node.material);
                        add_feature(
                            &mut parity,
                            "shape",
                            HtmlParity::RasterFallback,
                            "ellipse with native effects, masks, native gradients, or non-normal blend is rendered into a per-node PNG tile",
                        );
                        representation = "raster_fallback";
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else if eval.local_bounds.width <= 0.0 || eval.local_bounds.height <= 0.0 {
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "shape",
                            HtmlParity::Exact,
                            "degenerate ellipse paints nothing",
                        );
                    } else {
                        representation = "semantic";
                        emit_shape(&eval.node, &eval, 0.0, true, &mut inner, &mut parity)?;
                    }
                }
                NodeKind::Image {
                    asset,
                    fit,
                    corner_radii,
                    ..
                } => {
                    let image = self.assets.image_at(asset, self.time).cloned();
                    let mut meta = Map::new();
                    meta.insert("asset".to_owned(), json!(asset.as_str()));
                    meta.insert("fit".to_owned(), json!(image_fit_name(*fit)));
                    if !corner_radii.is_zero() {
                        meta.insert(
                            "corner_radii".to_owned(),
                            json!({
                                "top_left": corner_radii.top_left,
                                "top_right": corner_radii.top_right,
                                "bottom_right": corner_radii.bottom_right,
                                "bottom_left": corner_radii.bottom_left,
                            }),
                        );
                    }
                    if let Some(frame) = &image {
                        meta.insert(
                            "intrinsic".to_owned(),
                            json!([frame.width(), frame.height()]),
                        );
                    }
                    extra.insert("image".to_owned(), Value::Object(meta));
                    if base_fallback_required(&eval, &eval.node, ancestors) {
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        if image.is_none() {
                            add_feature(
                                &mut parity,
                                "image",
                                HtmlParity::Unsupported,
                                "image asset is missing from the render asset map; nothing was painted",
                            );
                            representation = "unsupported";
                        } else {
                            add_feature(
                                &mut parity,
                                "image",
                                HtmlParity::RasterFallback,
                                "image with native effects, masks, or non-normal blend is rendered into a per-node PNG tile",
                            );
                            representation = "raster_fallback";
                            self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                        }
                    } else if let Some(frame) = image {
                        if eval.local_bounds.width <= 0.0 || eval.local_bounds.height <= 0.0 {
                            representation = "empty";
                            add_feature(
                                &mut parity,
                                "image",
                                HtmlParity::Exact,
                                "zero-size image box paints nothing",
                            );
                        } else {
                            representation = "semantic";
                            let fitted = fitted_bounds(
                                eval.local_bounds,
                                frame.width(),
                                frame.height(),
                                *fit,
                            );
                            let data_uri = frame_data_uri(&frame)?;
                            let mut css = Css::new();
                            css.push("position", "absolute");
                            css.push("left", "0");
                            css.push("top", "0");
                            css.push("width", &px(eval.local_bounds.width));
                            css.push("height", &px(eval.local_bounds.height));
                            css.push("overflow", "hidden");
                            if let Some(radius) = image_corner_radius_css(*corner_radii) {
                                css.push("border-radius", &radius);
                            }
                            css.push("transform-origin", "0 0");
                            css.push(
                                "transform",
                                &matrix_at(eval.world, eval.local_bounds.x, eval.local_bounds.y),
                            );
                            css.push("opacity", &number(eval.effective_opacity));
                            let relative_x = fitted.x - eval.local_bounds.x;
                            let relative_y = fitted.y - eval.local_bounds.y;
                            let _ = write!(
                                inner,
                                "<div data-part=\"paint\" data-kind=\"image\" style=\"{}\"><img data-part=\"image\" data-asset-id=\"{}\" data-image-fit=\"{}\" data-source-width=\"{}\" data-source-height=\"{}\" alt=\"\" src=\"{}\" style=\"position:absolute;left:{};top:{};width:{};height:{};display:block;\"></div>",
                                escape_html(&css.finish()),
                                escape_html(asset.as_str()),
                                image_fit_name(*fit),
                                frame.width(),
                                frame.height(),
                                data_uri,
                                px(relative_x),
                                px(relative_y),
                                px(fitted.width),
                                px(fitted.height)
                            );
                            let exact = image_can_be_exact(&frame, &eval, fitted);
                            add_feature(
                                &mut parity,
                                "image",
                                if exact { HtmlParity::Exact } else { HtmlParity::Approximate },
                                if exact {
                                    "opaque image placed 1:1 on integer target pixels with no transform scaling"
                                } else {
                                    "embedded original PNG drawn with CSS sizing; browser resampling, sRGB compositing, opacity, or transform scaling can differ from NinoCut linear-space bilinear sampling"
                                },
                            );
                            if eval.effective_opacity < 1.0 {
                                add_feature(
                                    &mut parity,
                                    "opacity",
                                    HtmlParity::Approximate,
                                    "CSS opacity composites in sRGB; NinoCut composites in linear light",
                                );
                            }
                        }
                    } else {
                        representation = "unsupported";
                        add_feature(
                            &mut parity,
                            "image",
                            HtmlParity::Unsupported,
                            "image asset is missing from the render asset map; nothing was painted",
                        );
                    }
                }
                NodeKind::Text {
                    content,
                    style,
                    box_size,
                } => {
                    let mut meta = Map::new();
                    meta.insert("content".to_owned(), json!(content));
                    meta.insert("style".to_owned(), to_json(style)?);
                    match box_size {
                        Some(TextBoxSize::Fixed(size)) => {
                            meta.insert("box_size".to_owned(), json!([size.x, size.y]));
                        }
                        Some(TextBoxSize::Auto) | None => {
                            meta.insert("box_size".to_owned(), json!("auto"));
                        }
                    }
                    if let Some(metrics) = &eval.text_metrics {
                        meta.insert("metrics".to_owned(), to_json(metrics)?);
                    }
                    extra.insert("text".to_owned(), Value::Object(meta));
                    let paints = !content.trim().is_empty()
                        && eval.local_bounds.width > 0.0
                        && eval.local_bounds.height > 0.0;
                    if !paints {
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "text",
                            HtmlParity::Exact,
                            "empty text or zero-size text box paints nothing",
                        );
                    } else {
                        representation = "raster_fallback";
                        add_feature(
                            &mut parity,
                            "text",
                            HtmlParity::RasterFallback,
                            "native text is shaped by cosmic-text and rasterized by swash into a per-node PNG tile; hidden semantic text is kept in the element",
                        );
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                        let _ = write!(
                            inner,
                            "<span data-part=\"semantic-text\" hidden>{}</span>",
                            escape_html(content)
                        );
                    }
                }
                NodeKind::Video {
                    asset,
                    size,
                    source_in,
                    source_out,
                    speed,
                    volume,
                    looped,
                } => {
                    let decoded = self.assets.video_frame(asset);
                    let mut meta = Map::new();
                    meta.insert("asset".to_owned(), json!(asset.as_str()));
                    meta.insert("size".to_owned(), json!([size.x, size.y]));
                    meta.insert("source_in".to_owned(), time_json(*source_in));
                    meta.insert(
                        "source_out".to_owned(),
                        source_out.map_or(Value::Null, time_json),
                    );
                    meta.insert("speed".to_owned(), json!(speed));
                    meta.insert("volume".to_owned(), json!(volume));
                    meta.insert("looped".to_owned(), json!(looped));
                    meta.insert(
                        "timing_rule".to_owned(),
                        json!("source_time = source_in + render_time * speed; source_out caps the playable range; looped wraps inside the range and non-looped clamps to its last frame"),
                    );
                    meta.insert(
                        "decoded_frame".to_owned(),
                        decoded.map_or(Value::Null, |frame| {
                            json!({"width": frame.width(), "height": frame.height()})
                        }),
                    );
                    extra.insert("video".to_owned(), Value::Object(meta));
                    if let Some(frame) = decoded {
                        representation = "raster_fallback";
                        add_feature(
                            &mut parity,
                            "video",
                            HtmlParity::RasterFallback,
                            "the decoded source frame for this playhead is cover-fitted and embedded as a per-node PNG tile",
                        );
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                        extra.insert(
                            "video_frame_hash".to_owned(),
                            json!(frame_hash_hex(&frame)),
                        );
                    } else {
                        representation = "unsupported";
                        add_feature(
                            &mut parity,
                            "video",
                            HtmlParity::Unsupported,
                            "no decoded video frame is available for this playhead; nothing was painted",
                        );
                    }
                }
                NodeKind::Html { markup, size } => {
                    let mut meta = Map::new();
                    meta.insert("viewport".to_owned(), json!([size.x, size.y]));
                    if let Some(forced) = self.html_states.get(&node.id) {
                        meta.insert("forced_states".to_owned(), to_json(forced)?);
                    }
                    if !node.children.is_empty() {
                        meta.insert("mode".to_owned(), json!("container_children_only"));
                        meta.insert(
                            "note".to_owned(),
                            json!("NinoCut renders the node's scene children and ignores this node's own markup"),
                        );
                        extra.insert("html".to_owned(), Value::Object(meta.clone()));
                        if eval
                            .node
                            .plugin_effects
                            .iter()
                            .any(|effect| effect.enabled)
                            || eval.node.blend_mode != BlendMode::Normal
                        {
                            meta.insert("mode".to_owned(), json!("raster_fallback"));
                            extra.insert("html".to_owned(), Value::Object(meta));
                            representation = "raster_fallback";
                            add_feature(
                                &mut parity,
                                "html",
                                HtmlParity::RasterFallback,
                                "HTML container plugin effects or a non-normal composite blend mode are evaluated over the scene children inside a per-node PNG tile",
                            );
                            add_effect_features(&mut parity, &eval.node, &eval);
                            add_mask_features(&mut parity, &eval, ancestors);
                            if self.fallback_body(&eval.node, &eval, ancestors, &mut inner)? {
                                skip_children = true;
                            }
                        } else {
                            representation = "html_container";
                            add_feature(
                                &mut parity,
                                "html",
                                HtmlParity::Exact,
                                "scene children render; the HTML node's own markup is ignored by the renderer",
                            );
                            if eval.node.opacity < 1.0 {
                                add_feature(
                                    &mut parity,
                                    "opacity",
                                    HtmlParity::Approximate,
                                    "HTML container opacity flattens scene children before compositing in NinoCut; per-child browser opacity can differ for overlapping content",
                                );
                            }
                            add_mask_features(&mut parity, &eval, ancestors);
                        }
                    } else if base_fallback_required(&eval, &eval.node, ancestors) {
                        meta.insert("mode".to_owned(), json!("raster_fallback"));
                        extra.insert("html".to_owned(), Value::Object(meta));
                        representation = "raster_fallback";
                        add_feature(
                            &mut parity,
                            "html",
                            HtmlParity::RasterFallback,
                            "HTML node with native effects, masks, or non-normal blend is rendered into a per-node PNG tile",
                        );
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else if eval.local_bounds.width <= 0.0 || eval.local_bounds.height <= 0.0 {
                        meta.insert("mode".to_owned(), json!("empty"));
                        extra.insert("html".to_owned(), Value::Object(meta));
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "html",
                            HtmlParity::Exact,
                            "zero-size HTML node paints nothing",
                        );
                    } else {
                        let compile_width = eval.local_bounds.width.round().max(1.0) as u32;
                        let compile_height = eval.local_bounds.height.round().max(1.0) as u32;
                        let empty_states = crate::ForcedStates::default();
                        let states = self.html_states.get(&node.id).unwrap_or(&empty_states);
                        let compiled = html_bridge::compile_for_export(
                            markup,
                            compile_width,
                            compile_height,
                            states,
                            self.renderer.text_renderer(),
                        );
                        match compiled {
                            Ok(compilation) => {
                                let semantic =
                                    crate::html_frame_semantic::render_semantic_html(
                                        &compilation,
                                        eval.local_bounds,
                                        eval.effective_opacity,
                                        self.renderer.text_renderer(),
                                    )?;
                                let mut css = Css::new();
                                css.push("position", "absolute");
                                css.push("left", "0");
                                css.push("top", "0");
                                css.push("width", &px(eval.local_bounds.width));
                                css.push("height", &px(eval.local_bounds.height));
                                css.push("overflow", "hidden");
                                css.push("transform-origin", "0 0");
                                css.push(
                                    "transform",
                                    &matrix_at(eval.world, eval.local_bounds.x, eval.local_bounds.y),
                                );
                                let _ = write!(
                                    inner,
                                    "<div data-part=\"html-viewport\" style=\"{}\">{}</div>",
                                    escape_html(&css.finish()),
                                    semantic.html
                                );
                                parity.extend(semantic.features);
                                add_feature(
                                    &mut parity,
                                    "html_dom",
                                    HtmlParity::Approximate,
                                    "HTML elements are real DOM positioned from NinoCut compiler layout boxes; browser text, filters, gradients, and opacity can differ from NinoCut paint",
                                );
                                meta.insert("mode".to_owned(), json!("semantic"));
                                meta.insert(
                                    "compile_viewport".to_owned(),
                                    json!([compile_width, compile_height]),
                                );
                                if !compilation.animations.elements.is_empty() {
                                    meta.insert(
                                        "css_animations".to_owned(),
                                        json!({
                                            "evaluated": false,
                                            "note": "NinoCut renders HTML nodes in their static compiled state; extracted CSS animations and transitions are not sampled by the renderer",
                                            "elements": to_json(&compilation.animations.elements)?
                                        }),
                                    );
                                }
                                extra.insert("html".to_owned(), Value::Object(meta));
                                representation = "html_semantic";
                            }
                            Err(error) => {
                                meta.insert("mode".to_owned(), json!("compile_error"));
                                meta.insert("error".to_owned(), json!(error));
                                extra.insert("html".to_owned(), Value::Object(meta));
                                representation = "unsupported";
                                add_feature(
                                    &mut parity,
                                    "html",
                                    HtmlParity::Unsupported,
                                    "HTML compilation failed; nothing was painted for this node",
                                );
                            }
                        }
                    }
                }
                NodeKind::Mesh3D { asset, size } => {
                    let model = self.assets.model(asset);
                    let mut meta = Map::new();
                    meta.insert("asset".to_owned(), json!(asset.as_str()));
                    meta.insert(
                        "size".to_owned(),
                        size.map_or(Value::Null, |size| json!([size.x, size.y])),
                    );
                    meta.insert("available".to_owned(), json!(model.is_some()));
                    if let Some(model) = model {
                        let animations: Vec<Value> = model
                            .animations
                            .iter()
                            .map(|animation| {
                                json!({
                                    "name": animation.name,
                                    "channels": animation.channels.len()
                                })
                            })
                            .collect();
                        let camera_node = model
                            .nodes
                            .iter()
                            .position(|node| node.camera.is_some());
                        meta.insert("animations".to_owned(), Value::Array(animations));
                        meta.insert(
                            "playback".to_owned(),
                            json!({
                                "starts_at": {"numerator": 0, "denominator": 1},
                                "loops": true,
                                "time": time_json(self.time),
                                "camera_node": camera_node
                            }),
                        );
                    }
                    extra.insert("mesh3d".to_owned(), Value::Object(meta));
                    if model.is_some() {
                        representation = "raster_fallback";
                        add_feature(
                            &mut parity,
                            "mesh3d",
                            HtmlParity::RasterFallback,
                            "NinoCut's 3D render of the model at this playhead is embedded as a per-node PNG tile; no per-triangle DOM geometry is emitted",
                        );
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else {
                        representation = "unsupported";
                        add_feature(
                            &mut parity,
                            "mesh3d",
                            HtmlParity::Unsupported,
                            "3D model asset is missing from the render asset map; nothing was painted",
                        );
                    }
                }
                NodeKind::Precomp {
                    precomp,
                    time_offset,
                    time_scale,
                    time_remap,
                } => {
                    let definition = self.scene.precomp(precomp);
                    let mut meta = Map::new();
                    meta.insert("precomp".to_owned(), json!(precomp.as_str()));
                    meta.insert("available".to_owned(), json!(definition.is_some()));
                    meta.insert("time_offset".to_owned(), time_json(*time_offset));
                    meta.insert("time_scale".to_owned(), time_json(*time_scale));
                    meta.insert(
                        "local_time".to_owned(),
                        precomp_local_time(
                            self.time,
                            *time_offset,
                            *time_scale,
                            time_remap.as_ref(),
                        )
                        .map_or(Value::Null, time_json),
                    );
                    if let Some(definition) = definition {
                        meta.insert("width".to_owned(), json!(definition.width));
                        meta.insert("height".to_owned(), json!(definition.height));
                        meta.insert("nodes".to_owned(), json!(definition.node_count()));
                    }
                    extra.insert("precomp".to_owned(), Value::Object(meta));
                    if definition.is_some() {
                        representation = "raster_fallback";
                        add_feature(
                            &mut parity,
                            "precomp",
                            HtmlParity::RasterFallback,
                            "precomp instance content, transform, opacity, blend, effects, masks, and local-time animation are rendered by NinoCut into a per-node PNG tile; inner precomp nodes are not expanded into DOM elements",
                        );
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else {
                        representation = "unsupported";
                        add_feature(
                            &mut parity,
                            "precomp",
                            HtmlParity::Unsupported,
                            "precomp definition is missing from the scene; nothing was painted",
                        );
                    }
                }
                NodeKind::Path {
                    commands,
                    closed,
                    fill_rule,
                } => {
                    let flattened = flatten_path(commands, *closed);
                    let mut meta = Map::new();
                    meta.insert("commands".to_owned(), to_json(commands)?);
                    meta.insert("closed".to_owned(), json!(closed));
                    meta.insert("fill_rule".to_owned(), to_json(fill_rule)?);
                    meta.insert(
                        "intrinsic_bounds".to_owned(),
                        rect_json(node.intrinsic_bounds()),
                    );
                    meta.insert("bounds".to_owned(), rect_json(eval.local_bounds));
                    meta.insert(
                        "flattened_bounds".to_owned(),
                        flattened.bounds().map_or(Value::Null, rect_json),
                    );
                    meta.insert(
                        "contours".to_owned(),
                        Value::Array(
                            flattened
                                .contours
                                .iter()
                                .map(|contour| {
                                    json!({
                                        "closed": contour.closed,
                                        "points": contour.points.len()
                                    })
                                })
                                .collect(),
                        ),
                    );
                    extra.insert("path".to_owned(), Value::Object(meta));
                    let has_fill = eval.node.material.fill_gradient.is_some()
                        || eval.node.material.fill.is_some_and(|fill| fill.a > 0.0);
                    let has_stroke = eval.node.material.stroke_gradient.as_ref().is_some_and(|stroke| {
                        stroke.width.is_finite() && stroke.width > 0.0
                    }) || eval.node.material.stroke.is_some_and(|stroke| {
                        stroke.width.is_finite()
                            && stroke.width > 0.0
                            && stroke.color.a > 0.0
                    });
                    if !has_fill && !has_stroke {
                        representation = "empty";
                        add_feature(
                            &mut parity,
                            "shape",
                            HtmlParity::Exact,
                            "path has no visible fill or stroke material; nothing is painted",
                        );
                    } else if base_fallback_required(&eval, &eval.node, ancestors)
                        || eval.local_bounds.width <= 0.0
                        || eval.local_bounds.height <= 0.0
                    {
                        add_effect_features(&mut parity, &eval.node, &eval);
                        add_mask_features(&mut parity, &eval, ancestors);
                        add_feature(
                            &mut parity,
                            "path",
                            HtmlParity::RasterFallback,
                            "vector path with native effects, masks, non-normal blend, or zero-area bounds is rendered into a per-node PNG tile",
                        );
                        representation = "raster_fallback";
                        self.fallback_body(&eval.node, &eval, ancestors, &mut inner)?;
                    } else {
                        representation = "semantic_svg";
                        emit_path_svg(&eval.node, &eval, paint_index, &mut inner, &mut parity)?;
                    }
                }
            }
        }

        if eval.rendered {
            self.add_motion_blur_feature(&mut parity);
        }
        self.open_node_element(
            &node,
            &eval,
            ancestors,
            path,
            paint_index,
            representation,
            &parity,
            extra,
            &inner,
        )?;
        if !skip_children {
            let ancestor = Ancestor {
                id: node.id.clone(),
                transform: eval.node.transform,
                anchor_mode: eval.node.anchor_mode,
                opacity: eval.node.opacity,
                visible: eval.node.visible,
                local_bounds: eval.local_bounds,
                masks: eval.node.masks.clone(),
            };
            ancestors.push(ancestor);
            self.write_children(
                &node.children,
                eval.world,
                eval.effective_opacity,
                eval.effective_visible,
                ancestors,
                path,
            )?;
            ancestors.pop();
        }
        self.close_node_element();
        path.pop();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn open_node_element(
        &mut self,
        node: &Node,
        eval: &Evaluated,
        ancestors: &[Ancestor],
        path: &[String],
        paint_index: usize,
        representation: &str,
        parity: &[HtmlFeatureParity],
        extra: Map<String, Value>,
        inner: &str,
    ) -> EngineResult<()> {
        let overall = parity_overall(parity);
        self.counts.record(overall);
        self.node_parity.push(HtmlNodeParity {
            node: node.id.to_string(),
            kind: node_kind_name(&node.kind).to_owned(),
            parity: overall,
            features: parity.to_vec(),
        });

        let mut meta = Map::new();
        meta.insert("schema".to_owned(), json!(HTML_NODE_SCHEMA));
        meta.insert("id".to_owned(), json!(node.id.as_str()));
        meta.insert("name".to_owned(), json!(node.name));
        meta.insert("kind".to_owned(), json!(node_kind_name(&node.kind)));
        meta.insert(
            "parent".to_owned(),
            node.parent
                .as_ref()
                .map_or(Value::Null, |parent| json!(parent.as_str())),
        );
        meta.insert("path".to_owned(), json!(path));
        meta.insert("paint_index".to_owned(), json!(paint_index));
        meta.insert("rendered".to_owned(), json!(eval.rendered));
        meta.insert(
            "visible".to_owned(),
            json!({
                "authored": node.visible,
                "sampled": eval.node.visible,
                "effective": eval.effective_visible
            }),
        );
        meta.insert(
            "opacity".to_owned(),
            json!({
                "authored": node.opacity,
                "sampled": eval.node.opacity,
                "effective": eval.effective_opacity
            }),
        );
        meta.insert(
            "anchor_mode".to_owned(),
            to_json(&eval.node.anchor_mode)?,
        );
        meta.insert("transform".to_owned(), transform_json(eval.node.transform));
        meta.insert(
            "local_bounds".to_owned(),
            json!([
                eval.local_bounds.x,
                eval.local_bounds.y,
                eval.local_bounds.width,
                eval.local_bounds.height
            ]),
        );
        meta.insert("local_matrix".to_owned(), affine_json(eval.local_affine));
        meta.insert("world_matrix".to_owned(), affine_json(eval.world));
        meta.insert("blend_mode".to_owned(), json!(blend_name(node.blend_mode)));
        meta.insert("effects".to_owned(), to_json(&eval.node.effects)?);
        meta.insert(
            "material".to_owned(),
            json!({
                "fill": eval.node.material.fill.map_or(Value::Null, color_json),
                "stroke": eval.node.material.stroke.map_or(Value::Null, |stroke| json!({
                    "color": color_json(stroke.color),
                    "width": stroke.width
                })),
                "fill_gradient": match &eval.node.material.fill_gradient {
                    Some(gradient) => gradient_metadata(gradient),
                    None => Value::Null,
                },
                "stroke_gradient": match &eval.node.material.stroke_gradient {
                    Some(stroke) => json!({
                        "width": stroke.width,
                        "gradient": gradient_metadata(&stroke.gradient)
                    }),
                    None => Value::Null,
                }
            }),
        );
        if eval.node.adjustment {
            meta.insert("adjustment".to_owned(), json!(true));
        }
        meta.insert("masks".to_owned(), to_json(&eval.node.masks)?);
        let enabled_masks = eval.node.masks.iter().filter(|mask| mask.enabled).count();
        meta.insert("enabled_masks".to_owned(), json!(enabled_masks));
        meta.insert(
            "ancestor_masks_active".to_owned(),
            json!(ancestor_masks_active(ancestors)),
        );
        meta.insert("representation".to_owned(), json!(representation));
        meta.insert(
            "parity".to_owned(),
            json!({
                "level": overall,
                "features": parity
            }),
        );
        meta.insert(
            "warnings".to_owned(),
            Value::Array(self.warnings_for(&node.id)),
        );
        meta.insert(
            "animation".to_owned(),
            animation_metadata(
                self.scene,
                node,
                self.time,
                self.frame_rate,
                self.samples.get(&node.id),
            )?,
        );
        for (key, value) in extra {
            meta.insert(key, value);
        }
        let comment = json_in_comment(&Value::Object(meta))?;

        let mut wrapper_style = String::from(
            "position:absolute;left:0;top:0;width:0;height:0;overflow:visible;",
        );
        if !eval.rendered {
            wrapper_style.push_str("display:none;");
        }
        let mut wrapper = String::new();
        let _ = write!(
            wrapper,
            "<div class=\"ninocut-node\" data-node-id=\"{}\" data-node-kind=\"{}\" data-node-name=\"{}\"",
            escape_html(node.id.as_str()),
            node_kind_name(&node.kind),
            escape_html(&node.name)
        );
        if let Some(parent) = &node.parent {
            let _ = write!(
                wrapper,
                " data-parent-id=\"{}\"",
                escape_html(parent.as_str())
            );
        }
        let animated = !self.scene.animations_for(&node.id).is_empty();
        let _ = write!(
            wrapper,
            " data-paint-index=\"{}\" data-rendered=\"{}\" data-animated=\"{}\" data-masks=\"{}\" data-representation=\"{}\" data-parity=\"{}\" style=\"{}\"",
            paint_index,
            eval.rendered,
            animated,
            enabled_masks,
            representation,
            overall.as_str(),
            escape_html(&wrapper_style)
        );
        let _ = writeln!(self.body, "<!-- ninocut:node {comment} -->");
        // Children are nested inside the wrapper, after this node's own paint.
        // The wrapper is a zero-size, untransformed anchor, so descendants use
        // target-space matrices without inheriting transforms or opacity.
        let _ = write!(self.body, "{wrapper}>{inner}");
        Ok(())
    }

    fn close_node_element(&mut self) {
        let _ = writeln!(self.body, "</div>");
    }
}

impl FrameExporter<'_> {
    fn write_overlay(&mut self, overlay: &TimelineOverlay) -> EngineResult<()> {
        let id = overlay.id.clone();
        let paint_index = self.paint_index;
        self.paint_index += 1;
        let rendered = overlay.opacity > 0.0
            && overlay.frame.width() > 0
            && overlay.frame.height() > 0;
        let mut parity = Vec::new();
        let mut inner = String::new();
        let representation;
        if rendered {
            representation = "raster_fallback";
            add_feature(
                &mut parity,
                "timeline_overlay",
                HtmlParity::RasterFallback,
                "timeline overlay is cover-fitted, clipped, and faded by NinoCut into a per-node PNG tile",
            );
            if let Some(transition) = &overlay.transition {
                let detail = format!(
                    "{} transition (sampled visible/progress {}) is baked into this per-node tile; future timeline frames are not exported",
                    transition_kind_name(transition.kind),
                    number(transition.visible.clamp(0.0, 1.0))
                );
                add_feature(
                    &mut parity,
                    "timeline_transition",
                    HtmlParity::Approximate,
                    &detail,
                );
            } else {
                add_feature(
                    &mut parity,
                    "timeline_transition",
                    HtmlParity::Exact,
                    "no transition is active on this overlay",
                );
            }
            let _ = self.render_overlay_tile(overlay, &mut inner)?;
        } else {
            representation = "hidden";
            add_feature(
                &mut parity,
                "visibility",
                HtmlParity::Exact,
                "overlay has zero opacity or an empty frame; nothing was painted",
            );
        }
        let overall = parity_overall(&parity);
        self.counts.record(overall);
        self.node_parity.push(HtmlNodeParity {
            node: id.to_string(),
            kind: "timeline-overlay".to_owned(),
            parity: overall,
            features: parity.clone(),
        });
        let clip_id = id
            .as_str()
            .strip_prefix("timeline:")
            .unwrap_or(id.as_str());
        let transition = overlay
            .transition
            .as_ref()
            .map_or(Value::Null, transition_json);
        let timeline_meta = match self.timeline {
            Some(timeline) => {
                let clip_metadata = timeline.active_video_clip(clip_id);
                let clip_value = match clip_metadata {
                    Some(clip) => to_json(clip)?,
                    None => Value::Null,
                };
                let track_value = match clip_metadata.and_then(|clip| timeline.track(&clip.track)) {
                    Some(track) => to_json(track)?,
                    None => Value::Null,
                };
                json!({
                    "clip": clip_id,
                    "sampled_current_only": true,
                    "available": clip_metadata.is_some(),
                    "metadata": clip_value,
                    "track": track_value
                })
            }
            None => json!({
                "clip": clip_id,
                "sampled_current_only": true,
                "available": false,
                "note": "no project timeline metadata was attached to this export"
            }),
        };
        let meta = json!({
            "schema": HTML_NODE_SCHEMA,
            "id": id.as_str(),
            "kind": "timeline-overlay",
            "path": [id.as_str()],
            "paint_index": paint_index,
            "rendered": rendered,
            "opacity": overlay.opacity,
            "frame": {
                "width": overlay.frame.width(),
                "height": overlay.frame.height(),
                "hash": frame_hash_hex(&overlay.frame)
            },
            "transition": transition,
            "representation": representation,
            "parity": {"level": overall, "features": parity},
            "warnings": self.warnings_for(&id),
            "animation": {
                "animated": false,
                "note": "timeline clips are sampled overlay sources, not scene animation channels; this export records the current overlay frame, clip/track gain/fade state, and transition state only"
            },
            "timeline": timeline_meta
        });
        let comment = json_in_comment(&meta)?;
        let mut style = String::from(
            "position:absolute;left:0;top:0;width:0;height:0;overflow:visible;",
        );
        if !rendered {
            style.push_str("display:none;");
        }
        let _ = writeln!(self.body, "<!-- ninocut:node {comment} -->");
        let _ = write!(
            self.body,
            "<div class=\"ninocut-node\" data-node-id=\"{}\" data-node-kind=\"timeline-overlay\" data-timeline-clip=\"{}\" data-paint-index=\"{}\" data-rendered=\"{}\" data-representation=\"{}\" data-parity=\"{}\" style=\"{}\"",
            escape_html(id.as_str()),
            escape_html(clip_id),
            paint_index,
            rendered,
            representation,
            overall.as_str(),
            escape_html(&style)
        );
        let _ = writeln!(self.body, ">{inner}</div>");
        Ok(())
    }
}

fn transition_json(transition: &TimelineOverlayTransition) -> Value {
    let kind = transition_kind_name(transition.kind);
    let effect = match transition.kind {
        ninocut_anim::TransitionKind::Wipe => "clip x to target_width * visible",
        ninocut_anim::TransitionKind::Slide => "translate overlay x by (1 - visible) * target_width; opacity unchanged",
        ninocut_anim::TransitionKind::DipToColor => "opaque black backdrop; overlay opacity multiplied by visible",
        ninocut_anim::TransitionKind::CrossDissolve | ninocut_anim::TransitionKind::Fade => {
            "overlay opacity multiplied by visible"
        }
    };
    json!({
        "kind": kind,
        "visible": transition.visible,
        "progress": transition.visible,
        "effect": effect
    })
}

impl FrameExporter<'_> {
    fn add_motion_blur_feature(&self, parity: &mut Vec<HtmlFeatureParity>) {
        if !self.motion_blur_active {
            return;
        }
        add_feature(
            parity,
            "motion_blur",
            HtmlParity::Unsupported,
            "scene motion blur is active in the raster reference render, but this HTML element is exported from the frame-center state without temporal subframe accumulation; exported output does not reproduce motion-blurred raster pixels",
        );
    }

    fn warnings_for(&self, id: &NodeId) -> Vec<Value> {
        self.warnings
            .iter()
            .filter(|warning| warning.node.as_ref() == Some(id) && !warning.is_blank())
            .map(|warning| json!({"code": warning.code, "message": warning.message}))
            .collect()
    }

    fn merge_warnings(&mut self, extra: Vec<RenderWarning>) {
        for warning in extra {
            if warning.is_blank() {
                continue;
            }
            if !self.warnings.iter().any(|existing| {
                existing.node == warning.node
                    && existing.code == warning.code
                    && existing.message == warning.message
            }) {
                self.warnings.push(warning);
            }
        }
    }

    fn fallback_body(
        &mut self,
        node: &Node,
        eval: &Evaluated,
        ancestors: &[Ancestor],
        body: &mut String,
    ) -> EngineResult<bool> {
        let Some(tile) = self.render_node_tile(node, eval, ancestors)? else {
            return Ok(false);
        };
        let blend = match node.blend_mode {
            BlendMode::Normal => "",
            BlendMode::Multiply => "mix-blend-mode:multiply;",
            BlendMode::Screen => "mix-blend-mode:screen;",
            BlendMode::Overlay => "mix-blend-mode:overlay;",
            BlendMode::Add => "mix-blend-mode:plus-lighter;",
        };
        let _ = write!(
            body,
            "<img data-part=\"raster\" data-raster-source=\"ninocut\" data-node-ref=\"{}\" data-tile-width=\"{}\" data-tile-height=\"{}\" alt=\"\" src=\"{}\" width=\"{}\" height=\"{}\" style=\"position:absolute;left:{};top:{};width:{}px;height:{}px;display:block;{}\">",
            escape_html(node.id.as_str()),
            tile.width,
            tile.height,
            tile.data_uri,
            tile.width,
            tile.height,
            px(tile.left as f32),
            px(tile.top as f32),
            tile.width,
            tile.height,
            blend
        );
        Ok(true)
    }

    fn render_node_tile(
        &mut self,
        node: &Node,
        eval: &Evaluated,
        ancestors: &[Ancestor],
    ) -> EngineResult<Option<Tile>> {
        let mut temp = Scene::new(self.scene.width(), self.scene.height(), Color::TRANSPARENT)?;
        let precomps = self
            .scene
            .precomps()
            .map(|(id, definition)| (id.clone(), definition.clone()))
            .collect();
        temp.set_precomps(precomps)?;
        let mut parent: Option<NodeId> = None;
        let _ = node;
        for ancestor in ancestors {
            let mut group = Node::group(ancestor.id.clone());
            group.parent = parent.clone();
            group.transform = ancestor_group_transform(
                ancestor.transform,
                ancestor.local_bounds,
                ancestor.anchor_mode,
            );
            group.opacity = ancestor.opacity;
            group.visible = ancestor.visible;
            group.masks = ancestor.masks.clone();
            temp.add_node(group)?;
            parent = Some(ancestor.id.clone());
        }
        let mut leaf = eval.node.clone();
        let subtree_children = if matches!(&eval.node.kind, NodeKind::Group | NodeKind::Html { .. })
            && !eval.node.children.is_empty()
        {
            std::mem::take(&mut leaf.children)
        } else {
            leaf.children.clear();
            Vec::new()
        };
        let root_id = leaf.id.clone();
        leaf.parent = parent;
        temp.add_node(leaf)?;
        if !subtree_children.is_empty() {
            self.copy_children_from_scene(&mut temp, &subtree_children, &root_id)?;
        }
        let rendered = self.renderer.render_with_plugins(
            &temp,
            self.assets,
            self.frame,
            self.frame_rate,
            RenderOptions {
                width: Some(self.width),
                height: Some(self.height),
                backend: self.renderer.backend(),
                motion_blur: None,
            },
            self.plugins,
        )?;
        self.merge_warnings(rendered.warnings);
        encode_tile(&rendered.frame)
    }

    fn copy_children_from_scene(
        &self,
        temp: &mut Scene,
        children: &[NodeId],
        parent: &NodeId,
    ) -> EngineResult<()> {
        for child_id in children {
            let Some(mut child) = self.scene.node(child_id).cloned() else {
                continue;
            };
            if let Some(sample) = self.samples.get(child_id) {
                apply_animation_sample(&mut child, sample);
            }
            let grandchildren = std::mem::take(&mut child.children);
            child.parent = Some(parent.clone());
            temp.add_node(child)?;
            self.copy_children_from_scene(temp, &grandchildren, child_id)?;
        }
        Ok(())
    }

    fn render_overlay_tile(
        &mut self,
        overlay: &TimelineOverlay,
        body: &mut String,
    ) -> EngineResult<Option<Tile>> {
        let temp = Scene::new(self.scene.width(), self.scene.height(), Color::TRANSPARENT)?;
        let empty_assets = AssetMap::new();
        let rendered = self.renderer.render_with_overlays(
            &temp,
            &empty_assets,
            std::slice::from_ref(overlay),
            self.frame,
            self.frame_rate,
            RenderOptions {
                width: Some(self.width),
                height: Some(self.height),
                backend: self.renderer.backend(),
                motion_blur: None,
            },
        )?;
        self.merge_warnings(rendered.warnings);
        let Some(tile) = encode_tile(&rendered.frame)? else {
            return Ok(None);
        };
        let _ = write!(
            body,
            "<img data-part=\"raster\" data-raster-source=\"ninocut\" data-node-ref=\"{}\" data-tile-width=\"{}\" data-tile-height=\"{}\" alt=\"\" src=\"{}\" width=\"{}\" height=\"{}\" style=\"position:absolute;left:{};top:{};width:{}px;height:{}px;display:block;\">",
            escape_html(overlay.id.as_str()),
            tile.width,
            tile.height,
            tile.data_uri,
            tile.width,
            tile.height,
            px(tile.left as f32),
            px(tile.top as f32),
            tile.width,
            tile.height
        );
        Ok(Some(tile))
    }
}

// ---------------------------------------------------------------------------
// Evaluation, semantic shape helpers, and metadata
// ---------------------------------------------------------------------------

fn evaluate_node(
    node: &Node,
    scene: &Scene,
    sample: Option<&AnimationSample>,
    parent_affine: Affine,
    parent_opacity: f32,
    parent_visible: bool,
    text_renderer: &Mutex<TextRenderer>,
) -> EngineResult<Evaluated> {
    let mut effective = node.clone();
    if let Some(sample) = sample {
        apply_animation_sample(&mut effective, sample);
    }
    let (local_bounds, text_metrics) = match &effective.kind {
        NodeKind::Text { .. } => {
            let mut text = lock_text(text_renderer);
            let measured = measure_scene_text(&effective, &mut text).map_err(|error| {
                EngineError::invalid(format!("text layout failed: {error}"))
            })?;
            (measured.local_bounds, Some(measured.metrics))
        }
        _ => (scene.node_local_bounds(&effective), None),
    };
    let effective_visible = parent_visible && effective.visible;
    let effective_opacity =
        (parent_opacity * effective.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let local_affine = local_affine_for_node(&effective, local_bounds);
    let world = parent_affine.compose(local_affine);
    Ok(Evaluated {
        node: effective,
        local_bounds,
        local_affine,
        world,
        effective_opacity,
        effective_visible,
        rendered: effective_visible && effective_opacity > 0.0,
        text_metrics,
    })
}

fn has_enabled_masks(masks: &[Mask]) -> bool {
    masks.iter().any(|mask| mask.enabled)
}

fn ancestor_masks_active(ancestors: &[Ancestor]) -> bool {
    ancestors.iter().any(|ancestor| has_enabled_masks(&ancestor.masks))
}

fn has_material_gradient(material: &Material) -> bool {
    material.fill_gradient.is_some() || material.stroke_gradient.is_some()
}

fn base_fallback_required(eval: &Evaluated, node: &Node, ancestors: &[Ancestor]) -> bool {
    ancestor_masks_active(ancestors)
        || has_enabled_masks(&eval.node.masks)
        || !eval.node.effects.is_empty()
        || eval
            .node
            .plugin_effects
            .iter()
            .any(|effect| effect.enabled)
        || node.blend_mode != BlendMode::Normal
}

fn baked_missing_feature(
    scene: &Scene,
    assets: &AssetMap,
    time: Time,
    node: &Node,
) -> Option<(&'static str, String)> {
    match &node.kind {
        NodeKind::Image { asset, .. } if assets.image_at(asset, time).is_none() => Some((
            "image",
            "image asset is missing from the render asset map; nothing was painted".to_owned(),
        )),
        NodeKind::Video { asset, .. } if assets.video_frame(asset).is_none() => Some((
            "video",
            "no decoded video frame is available for this playhead; nothing was painted".to_owned(),
        )),
        NodeKind::Mesh3D { asset, .. } if assets.model(asset).is_none() => Some((
            "mesh3d",
            "3D model asset is missing from the render asset map; nothing was painted".to_owned(),
        )),
        NodeKind::Precomp { precomp, .. } if scene.precomp(precomp).is_none() => Some((
            "precomp",
            "precomp definition is missing from the scene; nothing was painted".to_owned(),
        )),
        _ => None,
    }
}

fn scope_tile_markup(scope: &BakedScope<'_>) -> String {
    let mut markup = String::new();
    let backdrop = if scope.backdrop_baked {
        " data-backdrop-baked=\"true\""
    } else {
        ""
    };
    let _ = write!(
        markup,
        "<img data-part=\"raster\" data-raster-source=\"ninocut\" data-adjustment-scope=\"true\" data-scope-carrier=\"{}\" data-baked-nodes=\"{}\" data-node-ref=\"{}\" data-tile-width=\"{}\" data-tile-height=\"{}\"{} alt=\"\" src=\"{}\" width=\"{}\" height=\"{}\" style=\"position:absolute;left:{};top:{};width:{}px;height:{}px;display:block;\">",
        escape_html(scope.carrier.as_str()),
        escape_html(&scope.block_ids.join(",")),
        escape_html(scope.carrier.as_str()),
        scope.tile.width,
        scope.tile.height,
        backdrop,
        scope.tile.data_uri,
        scope.tile.width,
        scope.tile.height,
        px(scope.tile.left as f32),
        px(scope.tile.top as f32),
        scope.tile.width,
        scope.tile.height
    );
    markup
}

fn ancestor_group_transform(
    transform: Transform,
    local_bounds: Rect,
    anchor_mode: AnchorMode,
) -> Transform {
    let local = local_affine_for_parts(local_bounds, transform, anchor_mode);
    Transform {
        position: Vec3::new(local.tx, local.ty, 0.0),
        rotation: Vec3::new(0.0, 0.0, transform.rotation.z),
        scale: Vec3::new(transform.scale.x, transform.scale.y, 1.0),
        anchor: Vec2::ZERO,
    }
}

fn emit_shape(
    node: &Node,
    eval: &Evaluated,
    radius: f32,
    ellipse: bool,
    inner: &mut String,
    parity: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    let mut css = Css::new();
    css.push("position", "absolute");
    css.push("left", "0");
    css.push("top", "0");
    css.push("width", &px(eval.local_bounds.width));
    css.push("height", &px(eval.local_bounds.height));
    css.push("box-sizing", "border-box");
    css.push("transform-origin", "0 0");
    css.push(
        "transform",
        &matrix_at(eval.world, eval.local_bounds.x, eval.local_bounds.y),
    );
    css.push("opacity", &number(eval.effective_opacity));
    if ellipse {
        css.push("border-radius", "50%");
    } else if radius > 0.0 {
        css.push("border-radius", &px(radius));
    }
    let _ = node;
    let fill = eval.node.material.fill.filter(|fill| fill.a > 0.0);
    if let Some(fill) = fill {
        css.push("background-color", &css_color(fill));
    }
    let stroke = eval.node.material.stroke.filter(|stroke| {
        stroke.width.is_finite() && stroke.width > 0.0 && stroke.color.a > 0.0
    });
    if let Some(stroke) = stroke {
        css.push(
            "border",
            &format!("{}px solid {}", number(stroke.width), css_color(stroke.color)),
        );
    }

    if fill.is_none() && stroke.is_none() {
        add_feature(
            parity,
            "shape",
            HtmlParity::Exact,
            "shape has no fill or visible stroke; nothing is painted",
        );
    }
    if let Some(fill) = fill {
        if ellipse {
            add_feature(
                parity,
                "fill",
                HtmlParity::Approximate,
                "ellipse fill uses CSS border-radius antialiasing; NinoCut uses analytic ellipse coverage",
            );
        } else if radius == 0.0
            && fill.a >= 1.0
            && axis_aligned_pixel_bounds(eval.world, eval.local_bounds)
        {
            add_feature(
                parity,
                "fill",
                HtmlParity::Exact,
                "opaque axis-aligned unrounded rectangle on integer target pixels at 1:1 scale",
            );
        } else {
            add_feature(
                parity,
                "fill",
                HtmlParity::Approximate,
                "CSS fill antialiasing, rounded corners, transparency, rotation, or scaling can differ from NinoCut analytic coverage and linear compositing",
            );
        }
    }
    if stroke.is_some() {
        add_feature(
            parity,
            "stroke",
            HtmlParity::Approximate,
            "CSS inside border approximates NinoCut's analytic inside-stroke antialiasing, especially on rounded corners",
        );
    }
    if eval.effective_opacity < 1.0 {
        add_feature(
            parity,
            "opacity",
            HtmlParity::Approximate,
            "CSS opacity composites in sRGB; NinoCut composites in linear light",
        );
    }
    let tag_kind = if ellipse { "ellipse" } else { "rect" };
    let _ = write!(
        inner,
        "<div data-part=\"paint\" data-kind=\"{}\" style=\"{}\"></div>",
        tag_kind,
        escape_html(&css.finish())
    );
    Ok(())
}

fn add_effect_features(parity: &mut Vec<HtmlFeatureParity>, node: &Node, eval: &Evaluated) {
    let enabled_plugins: Vec<&str> = eval
        .node
        .plugin_effects
        .iter()
        .filter(|effect| effect.enabled)
        .map(|effect| effect.plugin.as_str())
        .collect();
    if !enabled_plugins.is_empty() {
        let detail = format!(
            "node plugin effects ({}) are evaluated by the NinoCut CPU plugin host at target resolution inside a per-node PNG tile",
            enabled_plugins.join(", ")
        );
        add_feature(parity, "effects", HtmlParity::RasterFallback, &detail);
        for plugin in &enabled_plugins {
            add_feature(
                parity,
                "effect.plugin",
                HtmlParity::RasterFallback,
                &format!(
                    "plugin effect `{plugin}` is evaluated by the NinoCut CPU plugin host inside the per-node tile"
                ),
            );
        }
    }
    if !eval.node.effects.is_empty() {
        let names: Vec<&str> = eval
            .node
            .effects
            .iter()
            .map(|effect| match effect {
                Effect::Blur { .. } => "blur",
                Effect::Shadow { .. } => "shadow",
                Effect::ColorAdjust { .. } => "color_adjust",
                Effect::Glow { .. } => "glow",
            })
            .collect();
        let detail = format!(
            "native NinoCut effects ({}) are evaluated at target resolution inside a per-node PNG tile",
            names.join(", ")
        );
        add_feature(parity, "effects", HtmlParity::RasterFallback, &detail);
        for effect in &eval.node.effects {
            let (feature, detail) = match effect {
                Effect::Blur { .. } => (
                    "effect.blur",
                    "blur uses NinoCut's target-sized three-pass box blur inside the per-node tile",
                ),
                Effect::Shadow { .. } => (
                    "effect.shadow",
                    "shadow is blurred, integer-offset, and composited behind node content inside the per-node tile",
                ),
                Effect::ColorAdjust { .. } => (
                    "effect.color_adjust",
                    "color_adjust (brightness, contrast, saturation) is applied in linear working space inside the per-node tile",
                ),
                Effect::Glow { .. } => (
                    "effect.glow",
                    "glow blurs and tints the alpha halo behind node content inside the per-node tile",
                ),
            };
            add_feature(parity, feature, HtmlParity::RasterFallback, detail);
        }
    }
    if node.blend_mode != BlendMode::Normal {
        add_feature(
            parity,
            "blend_mode",
            HtmlParity::Approximate,
            "per-node raster fallback tile uses CSS mix-blend-mode; browser sRGB blending is not identical to NinoCut linear-light blending",
        );
    }
}

fn add_mask_features(
    parity: &mut Vec<HtmlFeatureParity>,
    eval: &Evaluated,
    ancestors: &[Ancestor],
) {
    let enabled = eval.node.masks.iter().filter(|mask| mask.enabled).count();
    if enabled > 0 {
        let detail = format!(
            "{enabled} enabled mask(s) are applied by NinoCut at target resolution inside each affected per-node PNG tile; shape, transform, feather, invert, opacity, and add/subtract/intersect modes remain exact in the tile"
        );
        add_feature(parity, "masks", HtmlParity::RasterFallback, &detail);
    }
    let ancestor_enabled = ancestors
        .iter()
        .any(|ancestor| has_enabled_masks(&ancestor.masks));
    if ancestor_enabled {
        add_feature(
            parity,
            "masks_ancestor",
            HtmlParity::RasterFallback,
            "an enabled ancestor mask is baked into this node's per-node PNG tile; no CSS mask approximation is emitted",
        );
    }
}

fn add_material_gradient_features(parity: &mut Vec<HtmlFeatureParity>, material: &Material) {
    if material.fill_gradient.is_some() {
        add_feature(
            parity,
            "fill_gradient",
            HtmlParity::RasterFallback,
            "native gradient fill is rendered by NinoCut (premultiplied linear interpolation) into a per-node PNG tile instead of a browser CSS gradient",
        );
    }
    if material.stroke_gradient.is_some() {
        add_feature(
            parity,
            "stroke_gradient",
            HtmlParity::RasterFallback,
            "native gradient stroke is rendered by NinoCut into a per-node PNG tile instead of a browser gradient approximation",
        );
    }
}

fn svg_gradient_def(id: &str, gradient: &Gradient, width: f32, height: f32) -> String {
    let converted: Vec<RenderGradientStop> = gradient
        .stops
        .iter()
        .map(|stop| RenderGradientStop {
            color: stop.color,
            position: stop.position,
        })
        .collect();
    let resolved = resolve_gradient_stops(&converted);
    let mut stops = String::new();
    for stop in &resolved {
        let [red, green, blue, _] = stop.color.to_srgba8();
        let _ = write!(
            stops,
            "<stop offset=\"{}%\" stop-color=\"rgb({}, {}, {})\" stop-opacity=\"{}\"/>",
            number(stop.position.unwrap_or(0.0) * 100.0),
            red,
            green,
            blue,
            number(stop.color.a.clamp(0.0, 1.0))
        );
    }
    match gradient.kind {
        GradientKind::Linear { angle_deg } => {
            let radians = angle_deg.to_radians();
            let (sin, cos) = radians.sin_cos();
            let direction_x = sin;
            let direction_y = -cos;
            let length = (width * sin.abs() + height * cos.abs()).max(1.0e-6);
            let center_x = width * 0.5;
            let center_y = height * 0.5;
            let x1 = center_x - direction_x * length * 0.5;
            let y1 = center_y - direction_y * length * 0.5;
            let x2 = center_x + direction_x * length * 0.5;
            let y2 = center_y + direction_y * length * 0.5;
            format!(
                "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" color-interpolation=\"linearRGB\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{stops}</linearGradient>",
                number(x1),
                number(y1),
                number(x2),
                number(y2)
            )
        }
        GradientKind::Radial { shape, center } => {
            let half_width = width.abs() * 0.5;
            let half_height = height.abs() * 0.5;
            let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)];
            let mut farthest_squared = 0.0f32;
            let mut ratio_squared = 0.0f32;
            for (corner_x, corner_y) in corners {
                let dx = corner_x - center.x;
                let dy = corner_y - center.y;
                farthest_squared = farthest_squared.max(dx * dx + dy * dy);
                if half_width > 1.0e-6 && half_height > 1.0e-6 {
                    let nx = dx / half_width;
                    let ny = dy / half_height;
                    ratio_squared = ratio_squared.max(nx * nx + ny * ny);
                }
            }
            let (radius_x, radius_y) = match shape {
                SceneRadialShape::Circle => {
                    let radius = farthest_squared.sqrt().max(1.0e-6);
                    (radius, radius)
                }
                SceneRadialShape::Ellipse => {
                    let scale = ratio_squared.sqrt().max(1.0e-6);
                    (
                        (scale * half_width).max(1.0e-6),
                        (scale * half_height).max(1.0e-6),
                    )
                }
            };
            format!(
                "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" color-interpolation=\"linearRGB\" cx=\"0\" cy=\"0\" r=\"1\" gradientTransform=\"translate({} {}) scale({} {})\">{stops}</radialGradient>",
                number(center.x),
                number(center.y),
                number(radius_x),
                number(radius_y)
            )
        }
    }
}

fn svg_path_data(commands: &[PathCommand], offset_x: f32, offset_y: f32) -> String {
    let mut data = String::new();
    for command in commands {
        match *command {
            PathCommand::MoveTo { to } => {
                let _ = write!(
                    data,
                    "M {} {} ",
                    number(to.x - offset_x),
                    number(to.y - offset_y)
                );
            }
            PathCommand::LineTo { to } => {
                let _ = write!(
                    data,
                    "L {} {} ",
                    number(to.x - offset_x),
                    number(to.y - offset_y)
                );
            }
            PathCommand::CubicTo {
                control1,
                control2,
                to,
            } => {
                let _ = write!(
                    data,
                    "C {} {} {} {} {} {} ",
                    number(control1.x - offset_x),
                    number(control1.y - offset_y),
                    number(control2.x - offset_x),
                    number(control2.y - offset_y),
                    number(to.x - offset_x),
                    number(to.y - offset_y)
                );
            }
            PathCommand::Close => data.push_str("Z "),
        }
    }
    data.trim_end().to_owned()
}

fn emit_path_svg(
    node: &Node,
    eval: &Evaluated,
    paint_index: usize,
    inner: &mut String,
    parity: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    let NodeKind::Path {
        commands,
        closed,
        fill_rule,
    } = &node.kind
    else {
        return Err(EngineError::invalid("emit_path_svg requires a path node"));
    };
    let intrinsic = node.intrinsic_bounds();
    let width = eval.local_bounds.width;
    let height = eval.local_bounds.height;
    let fill_gradient = eval.node.material.fill_gradient.as_ref();
    let stroke_gradient = eval.node.material.stroke_gradient.as_ref();
    let fill_id = format!("ng{paint_index}f");
    let stroke_id = format!("ng{paint_index}s");
    let mut defs = String::new();
    if let Some(gradient) = fill_gradient {
        defs.push_str(&svg_gradient_def(&fill_id, gradient, width, height));
    }
    if let Some(stroke) = stroke_gradient {
        defs.push_str(&svg_gradient_def(&stroke_id, &stroke.gradient, width, height));
    }
    let fill_value = if fill_gradient.is_some() {
        Some(format!("url(#{fill_id})"))
    } else {
        eval.node.material
            .fill
            .filter(|fill| fill.a > 0.0)
            .map(css_color)
    };
    let stroke_info = if let Some(stroke) = stroke_gradient {
        if stroke.width.is_finite() && stroke.width > 0.0 {
            Some((format!("url(#{stroke_id})"), stroke.width))
        } else {
            None
        }
    } else {
        eval.node.material.stroke.and_then(|stroke| {
            (stroke.width.is_finite() && stroke.width > 0.0 && stroke.color.a > 0.0)
                .then_some((css_color(stroke.color), stroke.width))
        })
    };
    add_feature(
        parity,
        "path",
        HtmlParity::Approximate,
        "semantic SVG <path> mirrors NinoCut vector commands and fill rule; browser cubic flattening, antialiasing, and gradient interpolation can differ",
    );
    if fill_value.is_some() {
        add_feature(
            parity,
            "fill",
            HtmlParity::Approximate,
            "SVG vector fill approximates NinoCut's analytic edge-distance coverage and linear compositing",
        );
    }
    if let Some(gradient) = fill_gradient {
        let _ = gradient;
        add_feature(
            parity,
            "gradient",
            HtmlParity::Approximate,
            "SVG gradient mirrors native linear/radial geometry; browser interpolation may differ from NinoCut premultiplied linear stops",
        );
    }
    if stroke_info.is_some() {
        add_feature(
            parity,
            "stroke",
            HtmlParity::Approximate,
            "SVG round centered stroke approximates NinoCut's nearest-segment stroke coverage",
        );
    }
    if stroke_gradient.is_some() && stroke_info.is_some() {
        add_feature(
            parity,
            "gradient",
            HtmlParity::Approximate,
            "SVG gradient mirrors native linear/radial geometry; browser interpolation may differ from NinoCut premultiplied linear stops",
        );
    }
    if fill_value.is_none() && stroke_info.is_none() {
        add_feature(
            parity,
            "shape",
            HtmlParity::Exact,
            "path has no visible fill or stroke; nothing is painted",
        );
    }
    if eval.effective_opacity < 1.0 {
        add_feature(
            parity,
            "opacity",
            HtmlParity::Approximate,
            "CSS/SVG opacity composites in sRGB; NinoCut composites in linear light",
        );
    }

    let mut css = Css::new();
    css.push("position", "absolute");
    css.push("left", "0");
    css.push("top", "0");
    css.push("overflow", "visible");
    css.push("transform-origin", "0 0");
    css.push("transform", &matrix_at(eval.world, eval.local_bounds.x, eval.local_bounds.y));
    css.push("opacity", &number(eval.effective_opacity));
    let data = svg_path_data(commands, intrinsic.x, intrinsic.y);
    let fill_rule_value = match fill_rule {
        PathFillRule::NonZero => "nonzero",
        PathFillRule::EvenOdd => "evenodd",
    };
    let fill_attribute = fill_value.as_deref().unwrap_or("none");
    let (stroke_attribute, stroke_width_attribute) = match &stroke_info {
        Some((value, width)) => (value.as_str(), format!(" stroke-width=\"{}\"", number(*width))),
        None => ("none", String::new()),
    };
    let closed_attr = if *closed { "true" } else { "false" };
    let defs_markup = if defs.is_empty() {
        String::new()
    } else {
        format!("<defs>{defs}</defs>")
    };
    let _ = write!(
        inner,
        "<svg data-part=\"paint\" data-kind=\"path\" data-path-closed=\"{closed_attr}\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" style=\"{}\" fill-rule=\"{fill_rule_value}\"><title>NinoCut vector path</title>{defs_markup}<path d=\"{}\" fill=\"{}\" fill-rule=\"{fill_rule_value}\" stroke=\"{}\"{stroke_width_attribute} stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>",
        number(width),
        number(height),
        number(width),
        number(height),
        escape_html(&css.finish()),
        escape_html(&data),
        escape_html(fill_attribute),
        escape_html(stroke_attribute)
    );
    Ok(())
}

fn image_can_be_exact(frame: &Frame, eval: &Evaluated, fitted: Rect) -> bool {
    if eval.effective_opacity < 1.0 {
        return false;
    }
    if (fitted.width - frame.width() as f32).abs() > 1.0e-4
        || (fitted.height - frame.height() as f32).abs() > 1.0e-4
    {
        return false;
    }
    if (eval.world.m11 - 1.0).abs() > 1.0e-4
        || (eval.world.m22 - 1.0).abs() > 1.0e-4
        || eval.world.m12.abs() > 1.0e-4
        || eval.world.m21.abs() > 1.0e-4
    {
        return false;
    }
    let origin = eval.world.transform_point(Vec2::new(
        eval.local_bounds.x + fitted.x,
        eval.local_bounds.y + fitted.y,
    ));
    if !near_integer(origin.x) || !near_integer(origin.y) {
        return false;
    }
    frame.pixels().chunks_exact(4).all(|pixel| pixel.get(3) == Some(&255))
}

fn axis_aligned_pixel_bounds(world: Affine, bounds: Rect) -> bool {
    if world.m12.abs() > 1.0e-4 || world.m21.abs() > 1.0e-4 {
        return false;
    }
    if world.m11 <= 0.0 || world.m22 <= 0.0 {
        return false;
    }
    let top_left = world.transform_point(Vec2::new(bounds.x, bounds.y));
    let bottom_right = world.transform_point(Vec2::new(bounds.x + bounds.width, bounds.y + bounds.height));
    near_integer(top_left.x)
        && near_integer(top_left.y)
        && near_integer(bottom_right.x)
        && near_integer(bottom_right.y)
}

fn near_integer(value: f32) -> bool {
    (value - value.round()).abs() <= 1.0e-4
}

// ---------------------------------------------------------------------------
// Animation metadata
// ---------------------------------------------------------------------------

fn animation_metadata(
    scene: &Scene,
    node: &Node,
    time: Time,
    frame_rate: FrameRate,
    merged: Option<&AnimationSample>,
) -> EngineResult<Value> {
    let clips = scene.animations_for(&node.id);
    if clips.is_empty() {
        return Ok(json!({"animated": false}));
    }
    let mut active_locals: Vec<Option<Time>> = Vec::with_capacity(clips.len());
    for clip in clips {
        let local = clip.local_time(time).map_err(EngineError::Anim)?;
        active_locals.push(local);
    }
    let mut effective_source: BTreeMap<PropertyPath, usize> = BTreeMap::new();
    for (clip_index, clip) in clips.iter().enumerate() {
        if active_locals[clip_index].is_some() {
            for channel in &clip.channels {
                effective_source.insert(channel.path.clone(), clip_index);
            }
        }
    }
    let mut clip_values = Vec::with_capacity(clips.len());
    for (clip_index, clip) in clips.iter().enumerate() {
        let local = active_locals[clip_index];
        let end = clip.end().map_err(EngineError::Anim)?;
        let mut channels = Vec::with_capacity(clip.channels.len());
        for channel in &clip.channels {
            let current = match local {
                Some(local_time) => Some(
                    channel
                        .evaluate_at_time(local_time)
                        .map_err(EngineError::Anim)?,
                ),
                None => None,
            };
            let segment = match local {
                Some(local_time) => channel_segment(channel, local_time, frame_rate)?,
                None => Value::Null,
            };
            let keyframes = channel_keyframes(channel, frame_rate)?;
            let current_json = match current {
                Some(value) => to_json(&value)?,
                None => Value::Null,
            };
            channels.push(json!({
                "property": channel.path.to_string(),
                "property_path": to_json(&channel.path)?,
                "active": local.is_some(),
                "effective": effective_source.get(&channel.path) == Some(&clip_index),
                "current": current_json,
                "segment": segment,
                "keyframes": keyframes
            }));
        }
        clip_values.push(json!({
            "id": clip.id.as_str(),
            "name": clip.name,
            "start": time_json(clip.start),
            "duration": time_json(clip.duration),
            "end": time_json(end),
            "active": local.is_some(),
            "local_time": local.map_or(Value::Null, time_json),
            "channels": channels
        }));
    }
    let mut sampled = Vec::new();
    if let Some(sample) = merged {
        for (path, value) in sample.iter() {
            sampled.push(json!({
                "property": path.to_string(),
                "property_path": to_json(path)?,
                "value": to_json(value)?
            }));
        }
    }
    Ok(json!({
        "animated": true,
        "clips": clip_values,
        "sampled": sampled
    }))
}

fn channel_keyframes(channel: &AnimationChannel, frame_rate: FrameRate) -> EngineResult<Vec<Value>> {
    let mut keyframes = Vec::with_capacity(channel.keyframes.len());
    for (index, keyframe) in channel.keyframes.iter().enumerate() {
        let has_next = channel.keyframes.get(index + 1).is_some();
        let easing_to_next = if has_next {
            to_json(&keyframe.easing)?
        } else {
            Value::Null
        };
        keyframes.push(json!({
            "index": index,
            "time": time_json(keyframe.time),
            "frame": keyframe.time.frame_at(frame_rate),
            "value": to_json(&keyframe.value)?,
            "easing_to_next": easing_to_next,
            "has_next": has_next
        }));
    }
    Ok(keyframes)
}

fn channel_segment(
    channel: &AnimationChannel,
    local_time: Time,
    frame_rate: FrameRate,
) -> EngineResult<Value> {
    let keyframes = &channel.keyframes;
    let Some(first) = keyframes.first() else {
        return Ok(Value::Null);
    };
    if cmp_time(local_time, first.time) == std::cmp::Ordering::Less {
        return Ok(json!({
            "state": "before_first",
            "next_index": 0,
            "next": keyframe_json(0, first, frame_rate)?
        }));
    }
    let Some(last) = keyframes.last() else {
        return Ok(Value::Null);
    };
    let next_index = keyframes
        .iter()
        .position(|keyframe| cmp_time(keyframe.time, local_time) == std::cmp::Ordering::Greater);
    let Some(next_index) = next_index else {
        return Ok(json!({
            "state": "after_last",
            "last_index": keyframes.len() - 1,
            "last": keyframe_json(keyframes.len() - 1, last, frame_rate)?,
            "current": to_json(&channel.evaluate_at_time(local_time).map_err(EngineError::Anim)?)?
        }));
    };
    if next_index == 0 {
        return Ok(json!({
            "state": "before_first",
            "next_index": 0,
            "next": keyframe_json(0, first, frame_rate)?
        }));
    }
    let from_index = next_index - 1;
    let from = &keyframes[from_index];
    let to = &keyframes[next_index];
    let at_keyframe = cmp_time(from.time, local_time) == std::cmp::Ordering::Equal;
    let linear = if at_keyframe {
        0.0
    } else {
        let span = to
            .time
            .checked_sub(from.time)
            .ok_or_else(|| EngineError::invalid("animation keyframe span overflows"))?;
        let delta = local_time
            .checked_sub(from.time)
            .ok_or_else(|| EngineError::invalid("animation local time delta overflows"))?;
        (delta.as_seconds() / span.as_seconds()).clamp(0.0, 1.0) as f32
    };
    let eased = from.easing.progress(linear);
    let current = channel
        .evaluate_at_time(local_time)
        .map_err(EngineError::Anim)?;
    Ok(json!({
        "state": if at_keyframe { "at_keyframe" } else { "in_segment" },
        "at_keyframe": if at_keyframe { Some(from_index) } else { None },
        "from_index": from_index,
        "to_index": next_index,
        "from": keyframe_json(from_index, from, frame_rate)?,
        "to": keyframe_json(next_index, to, frame_rate)?,
        "easing": to_json(&from.easing)?,
        "linear_progress": linear,
        "eased_progress": eased,
        "current": to_json(&current)?
    }))
}

fn keyframe_json(index: usize, keyframe: &ninocut_anim::Keyframe, frame_rate: FrameRate) -> EngineResult<Value> {
    Ok(json!({
        "index": index,
        "time": time_json(keyframe.time),
        "frame": keyframe.time.frame_at(frame_rate),
        "value": to_json(&keyframe.value)?,
        "easing": to_json(&keyframe.easing)?
    }))
}

fn cmp_time(left: Time, right: Time) -> std::cmp::Ordering {
    let left_scaled = i128::from(left.numerator) * i128::from(right.denominator);
    let right_scaled = i128::from(right.numerator) * i128::from(left.denominator);
    left_scaled.cmp(&right_scaled)
}

// ---------------------------------------------------------------------------
// Serialization helpers
// ---------------------------------------------------------------------------

fn add_feature(features: &mut Vec<HtmlFeatureParity>, feature: &str, parity: HtmlParity, detail: &str) {
    if features.iter().any(|entry| entry.feature == feature) {
        return;
    }
    features.push(HtmlFeatureParity {
        feature: feature.to_owned(),
        parity,
        detail: detail.to_owned(),
    });
}

fn parity_overall(features: &[HtmlFeatureParity]) -> HtmlParity {
    features
        .iter()
        .map(|feature| feature.parity)
        .max_by_key(|parity| parity.rank())
        .unwrap_or(HtmlParity::Exact)
}

fn node_kind_name(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Group => "group",
        NodeKind::Rect { .. } => "rect",
        NodeKind::Ellipse { .. } => "ellipse",
        NodeKind::Image { .. } => "image",
        NodeKind::Text { .. } => "text",
        NodeKind::Video { .. } => "video",
        NodeKind::Html { .. } => "html",
        NodeKind::Mesh3D { .. } => "mesh3d",
        NodeKind::Path { .. } => "path",
        NodeKind::Precomp { .. } => "precomp",
    }
}

fn image_corner_radius_css(radii: ninocut_scene::CornerRadii) -> Option<String> {
    let values = [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ];
    if values.iter().all(|value| *value == 0.0) {
        return None;
    }
    if values.iter().all(|value| *value == values[0]) {
        return Some(px(values[0]));
    }
    Some(
        values
            .iter()
            .map(|value| px(*value))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn image_fit_name(fit: ImageFit) -> &'static str {
    match fit {
        ImageFit::Contain => "contain",
        ImageFit::Cover => "cover",
        ImageFit::Fill => "fill",
        ImageFit::None => "none",
    }
}

fn blend_name(blend: BlendMode) -> &'static str {
    match blend {
        BlendMode::Normal => "normal",
        BlendMode::Multiply => "multiply",
        BlendMode::Screen => "screen",
        BlendMode::Add => "add",
        BlendMode::Overlay => "overlay",
    }
}

fn backend_name(backend: Backend) -> &'static str {
    match backend {
        Backend::Cpu => "cpu",
        Backend::Gpu => "gpu",
    }
}

fn time_json(time: Time) -> Value {
    json!({"numerator": time.numerator, "denominator": time.denominator})
}

fn transform_json(transform: Transform) -> Value {
    json!({
        "position": {"x": transform.position.x, "y": transform.position.y, "z": transform.position.z},
        "rotation": {"x": transform.rotation.x, "y": transform.rotation.y, "z": transform.rotation.z},
        "scale": {"x": transform.scale.x, "y": transform.scale.y, "z": transform.scale.z},
        "anchor": {"x": transform.anchor.x, "y": transform.anchor.y}
    })
}

fn affine_json(affine: Affine) -> Value {
    json!([
        affine.m11,
        affine.m12,
        affine.m21,
        affine.m22,
        affine.tx,
        affine.ty
    ])
}

fn color_json(color: Color) -> Value {
    json!({
        "linear": [color.r, color.g, color.b, color.a],
        "srgb8": color.to_srgba8(),
        "css": css_color(color)
    })
}

fn rect_json(rect: Rect) -> Value {
    json!([rect.x, rect.y, rect.width, rect.height])
}

fn gradient_metadata(gradient: &Gradient) -> Value {
    let converted: Vec<RenderGradientStop> = gradient
        .stops
        .iter()
        .map(|stop| RenderGradientStop {
            color: stop.color,
            position: stop.position,
        })
        .collect();
    let resolved = resolve_gradient_stops(&converted);
    let kind = match gradient.kind {
        GradientKind::Linear { angle_deg } => json!({
            "type": "linear",
            "angle_deg": angle_deg
        }),
        GradientKind::Radial { shape, center } => json!({
            "type": "radial",
            "shape": match shape {
                SceneRadialShape::Circle => "circle",
                SceneRadialShape::Ellipse => "ellipse",
            },
            "center": {"x": center.x, "y": center.y}
        }),
    };
    let stops: Vec<Value> = gradient
        .stops
        .iter()
        .map(|stop| {
            json!({
                "color": color_json(stop.color),
                "position": stop.position
            })
        })
        .collect();
    let resolved_stops: Vec<Value> = resolved
        .iter()
        .map(|stop| {
            json!({
                "color": color_json(stop.color),
                "position": stop.position.unwrap_or(0.0)
            })
        })
        .collect();
    json!({
        "kind": kind,
        "stops": stops,
        "resolved_stops": resolved_stops
    })
}

fn to_json<T: Serialize>(value: &T) -> EngineResult<Value> {
    serde_json::to_value(value)
        .map_err(|error| EngineError::invalid(format!("serialize HTML export metadata: {error}")))
}

fn json_in_comment(value: &Value) -> EngineResult<String> {
    let raw = serde_json::to_string(value)
        .map_err(|error| EngineError::invalid(format!("serialize HTML export comment: {error}")))?;
    let mut escaped = String::with_capacity(raw.len());
    for character in raw.chars() {
        match character {
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            _ => escaped.push(character),
        }
    }
    while escaped.contains("--") {
        escaped = escaped.replace("--", "-\\u002d");
    }
    Ok(escaped)
}

fn frame_hash_hex(frame: &Frame) -> String {
    let hash = frame.content_hash();
    let mut hex = String::with_capacity(hash.len() * 2);
    for byte in hash {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn frame_data_uri(frame: &Frame) -> EngineResult<String> {
    let png = frame.encode_png().map_err(EngineError::Render)?;
    Ok(format!("data:image/png;base64,{}", base64_encode(&png)))
}

fn encode_tile(frame: &Frame) -> EngineResult<Option<Tile>> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let pixels = frame.pixels();
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..height {
        for x in 0..width {
            let index = ((y as usize * width as usize) + x as usize) * 4 + 3;
            if pixels.get(index).copied().unwrap_or(0) != 0 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !found {
        return Ok(None);
    }
    let crop_width = max_x - min_x + 1;
    let crop_height = max_y - min_y + 1;
    let row_bytes = crop_width as usize * 4;
    let mut cropped = Vec::with_capacity(row_bytes * crop_height as usize);
    for y in min_y..=max_y {
        let start = ((y as usize * width as usize) + min_x as usize) * 4;
        cropped.extend_from_slice(&pixels[start..start + row_bytes]);
    }
    let cropped = Frame::from_rgba8(crop_width, crop_height, cropped)
        .map_err(EngineError::Render)?;
    let png = cropped.encode_png().map_err(EngineError::Render)?;
    Ok(Some(Tile {
        left: min_x,
        top: min_y,
        width: crop_width,
        height: crop_height,
        data_uri: format!("data:image/png;base64,{}", base64_encode(&png)),
    }))
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        out.push(TABLE[(first >> 2) as usize] as char);
        if chunk.len() == 1 {
            out.push(TABLE[((first & 0b11) << 4) as usize] as char);
            out.push_str("==");
            continue;
        }
        let second = chunk[1];
        out.push(TABLE[(((first & 0b11) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() == 2 {
            out.push(TABLE[((second & 0b1111) << 2) as usize] as char);
            out.push('=');
            continue;
        }
        let third = chunk[2];
        out.push(TABLE[(((second & 0b1111) << 2) | (third >> 6)) as usize] as char);
        out.push(TABLE[(third & 0b11_1111) as usize] as char);
    }
    out
}

fn matrix_at(affine: Affine, x: f32, y: f32) -> String {
    let tx = affine.m11 * x + affine.m21 * y + affine.tx;
    let ty = affine.m12 * x + affine.m22 * y + affine.ty;
    format!(
        "matrix({},{},{},{},{},{})",
        number(affine.m11),
        number(affine.m12),
        number(affine.m21),
        number(affine.m22),
        number(tx),
        number(ty)
    )
}

struct Css(String);

impl Css {
    fn new() -> Self {
        Self(String::new())
    }

    fn push(&mut self, property: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        self.0.push_str(property);
        self.0.push(':');
        self.0.push_str(value);
        self.0.push(';');
    }

    fn finish(self) -> String {
        self.0
    }
}
