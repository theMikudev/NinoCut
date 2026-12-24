//! Scene-to-display-list conversion and rendering.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

use ninocut_anim::{AnimValue, AnimationSample, PropertyPath};
use ninocut_core::{
    BlendMode, Color, FrameIndex, FrameRate, NodeId, PrecompId, Rect, Time, Transform, Vec2, Vec4,
};
use ninocut_render::display::{
    Affine, CornerRadii as RenderCornerRadii, DisplayList, FillRule as RenderFillRule,
    Gradient as RenderGradient, GradientGeometry, GradientShape,
    GradientStop as RenderGradientStop, Layer, LayerEffect, LayerMask, LayerMatte,
    LayerPluginEffect, MaskCombine, MaskShape as RenderMaskShape,
    MatteMode as RenderMatteMode, Paint as RenderPaint, PathContour as RenderPathContour,
    PathShape as RenderPathShape, RadialShape as RenderRadialShape, RoundedRectClip, StrokeShape,
};
use ninocut_render::{
    blur_reach_pixels, quantize_shadow_offset, Backend, Frame, LinearFrame, PixelRect,
    PluginEffectHost, RenderError, Renderer, ANALYTIC_COVERAGE_AA_REACH, MAX_BLUR_RADIUS,
};
use ninocut_scene::{
    flatten_path, precomp_local_time, scope_node_id, AnchorMode, CornerRadii, Effect,
    Gradient as SceneGradient, GradientKind as SceneGradientKind, ImageFit, Mask, MaskMode,
    MotionBlurSettings, Node, NodeKind, PathFillRule, PluginEffect, PrecompDefinition,
    RadialShape as SceneRadialShape, Scene, TextBoxSize, TrackMatteMode,
    MAX_MOTION_BLUR_SAMPLES, MAX_SHUTTER_ANGLE_DEGREES, MIN_MOTION_BLUR_SAMPLES,
};
use ninocut_text::{
    FontBook, FontStyle, FontWeight, PreparedText, TextAlign as TextCrateAlign, TextError,
    TextRenderer, TextStyle as TextCrateStyle, TextWarning, MAX_FONT_SIZE,
};
use serde::Serialize;

use crate::assets::AssetMap;
use crate::cache::{FrameCache, DEFAULT_MAX_BYTES};
use crate::html_bridge::{self, HtmlCache, HtmlStates};
use crate::{EngineError, EngineResult};

/// Default frame-cache budget in bytes (256 MiB).
///
/// Override it for a renderer with [`SceneRenderer::set_cache_budget`] or by
/// setting the `NINOCUT_FRAME_CACHE_BYTES` environment variable before the
/// renderer is constructed. A value of `0` disables frame caching.
pub const DEFAULT_FRAME_CACHE_BYTES: usize = DEFAULT_MAX_BYTES;

/// Per-render overrides for native temporal motion blur.
///
/// Precedence is CLI/render override > scene `motion_blur` > defaults
/// (disabled, 180 degrees, 8 samples). `None` fields inherit the scene value.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MotionBlurOverride {
    pub enabled: Option<bool>,
    pub shutter_angle_degrees: Option<f32>,
    pub samples: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub backend: Backend,
    /// Optional motion blur overrides; `None` uses the scene setting.
    pub motion_blur: Option<MotionBlurOverride>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            backend: Backend::Cpu,
            motion_blur: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderWarning {
    pub node: Option<NodeId>,
    pub code: String,
    pub message: String,
}

impl RenderWarning {
    /// True when this warning carries no usable code or message text.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.code.trim().is_empty() || self.message.trim().is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct RenderedFrame {
    pub frame: Frame,
    pub warnings: Vec<RenderWarning>,
    pub backend: Backend,
}

/// Measured text metrics for a scene text node after animation.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextNodeMetrics {
    /// Whether the node uses a measured auto-size box.
    pub auto_size: bool,
    /// Effective local bounds width (fixed box width or measured canvas width).
    pub width: f32,
    /// Effective local bounds height (fixed box height or measured canvas height).
    pub height: f32,
    /// Shape/layout content width before ceil-to-canvas rounding.
    pub measured_width: f32,
    /// Shape/layout content height before ceil-to-canvas rounding.
    pub measured_height: f32,
    /// Number of visible laid-out lines.
    pub lines: usize,
    /// Whether `max_lines` dropped laid-out lines.
    pub truncated: bool,
    /// Shaping, truncation, and clipping diagnostics.
    pub warnings: Vec<TextWarning>,
}

/// Resolved precomposition instance metadata at an evaluated frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrecompEvaluation {
    /// Referenced precomposition definition id.
    pub precomp: PrecompId,
    /// Definition canvas width in precomp-local pixels.
    pub width: f32,
    /// Definition canvas height in precomp-local pixels.
    pub height: f32,
    /// Mapped definition-local time at the requested frame, if a frame was given.
    pub local_time: Option<Time>,
}

/// Effective node state and bounds evaluated at a frame.
///
/// Returned by [`SceneRenderer::evaluate_node_at_frame`]. `node` is the
/// mutable clone after applying the sampled animation, text bounds are
/// measured with the renderer's font book, and the world/visible bounds cover
/// the node's subtree in scene coordinates (without the render-target scale).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EvaluatedNode {
    /// The queried node id.
    pub id: NodeId,
    /// Whether the node has attached animation clips.
    pub animated: bool,
    /// Effective anchor semantics of the node.
    pub anchor_mode: AnchorMode,
    /// True when the node is an adjustment layer; omitted from JSON when false.
    #[serde(skip_serializing_if = "is_false")]
    pub adjustment: bool,
    /// Effective node after sampling animation.
    pub node: Node,
    /// Node-local bounds with measured text dimensions and anchor applied.
    pub local_bounds: Rect,
    /// Axis-aligned world bounds of the node subtree, ignoring visibility.
    pub world_bounds: Option<Rect>,
    /// Axis-aligned world bounds of the visible part of the subtree.
    pub visible_world_bounds: Option<Rect>,
    /// Whether the node and all ancestors are visible with positive opacity.
    pub effective_visible: bool,
    /// Product of ancestor and node opacity, clamped to `0..=1`.
    pub effective_opacity: f32,
    /// Measured text metrics for a text node.
    pub text_metrics: Option<TextNodeMetrics>,
    /// Precomposition reference and mapped local time for a precomp instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precomp: Option<PrecompEvaluation>,
}

/// Machine-readable frame-cache memory report for agents, status output, and
/// conformance evidence.
///
/// `bytes` counts RGBA8 frame payload bytes currently retained; `entries` is
/// the number of cached frames. `within_budget` is the invariant the cache
/// enforces after every insertion and budget change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameCacheReport {
    pub budget_bytes: usize,
    pub bytes: usize,
    pub entries: usize,
}

impl FrameCacheReport {
    #[must_use]
    pub const fn within_budget(&self) -> bool {
        self.bytes <= self.budget_bytes
    }
}

pub struct SceneRenderer {
    renderer: Renderer,
    text: Mutex<TextRenderer>,
    html: Mutex<HtmlCache>,
    cache: Mutex<FrameCache>,
    gpu3d: Mutex<Option<ninocut_3d::GpuSceneRenderer>>,
}

/// Reusable cache for repeated [`SceneRenderer::evaluate_scene_at_frame_cached`]
/// calls over the same scene at different frames.
///
/// Entries are keyed per node and store the last measured text content, style,
/// box size, metrics, and intrinsic bounds. Unchanged text nodes skip shaping;
/// animated text properties miss and are re-measured. The cache never changes
/// the evaluated result of an uncached call.
#[derive(Default)]
pub struct SceneEvaluationCache {
    text: BTreeMap<NodeId, CachedSceneText>,
}

struct CachedSceneText {
    content: String,
    style: ninocut_scene::TextStyle,
    box_size: Option<TextBoxSize>,
    metrics: TextNodeMetrics,
    intrinsic: Rect,
}

impl SceneRenderer {
    pub fn new(backend: Backend) -> EngineResult<Self> {
        Ok(Self {
            renderer: Renderer::new(backend)?,
            text: Mutex::new(TextRenderer::with_system_fonts()),
            html: Mutex::new(HtmlCache::default()),
            cache: Mutex::new(FrameCache::with_max_bytes(frame_cache_budget_from_env())),
            gpu3d: Mutex::new(None),
        })
    }

    pub fn auto() -> EngineResult<Self> {
        Ok(Self {
            renderer: Renderer::auto()?,
            text: Mutex::new(TextRenderer::with_system_fonts()),
            html: Mutex::new(HtmlCache::default()),
            cache: Mutex::new(FrameCache::with_max_bytes(frame_cache_budget_from_env())),
            gpu3d: Mutex::new(None),
        })
    }

    /// Create a renderer with an explicit bundled font set. Use
    /// `FontBook::empty()` plus `load_dir` in the installed engine so system
    /// fonts never affect reference renders.
    /// Create an auto-selected renderer with an explicit font set.
    pub fn auto_with_font_book(fonts: FontBook) -> EngineResult<Self> {
        Ok(Self {
            renderer: Renderer::auto()?,
            text: Mutex::new(TextRenderer::new(fonts)),
            html: Mutex::new(HtmlCache::default()),
            cache: Mutex::new(FrameCache::with_max_bytes(frame_cache_budget_from_env())),
            gpu3d: Mutex::new(None),
        })
    }

    pub fn with_font_book(backend: Backend, fonts: FontBook) -> EngineResult<Self> {
        Ok(Self {
            renderer: Renderer::new(backend)?,
            text: Mutex::new(TextRenderer::new(fonts)),
            html: Mutex::new(HtmlCache::default()),
            cache: Mutex::new(FrameCache::with_max_bytes(frame_cache_budget_from_env())),
            gpu3d: Mutex::new(None),
        })
    }

    /// Create a renderer with an explicit frame-cache budget in bytes.
    ///
    /// The budget bounds retained RGBA8 frame payload bytes; least-recently-used
    /// entries are evicted first. A budget of `0` disables caching.
    pub fn with_cache_budget(backend: Backend, max_bytes: usize) -> EngineResult<Self> {
        Ok(Self {
            renderer: Renderer::new(backend)?,
            text: Mutex::new(TextRenderer::with_system_fonts()),
            html: Mutex::new(HtmlCache::default()),
            cache: Mutex::new(FrameCache::with_max_bytes(max_bytes)),
            gpu3d: Mutex::new(None),
        })
    }

    #[must_use]
    pub fn backend(&self) -> Backend {
        self.renderer.backend()
    }

    #[must_use]
    pub fn adapter_name(&self) -> Option<&str> {
        self.renderer.adapter_name()
    }

    pub fn render(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states(
            scene,
            assets,
            &HtmlStates::new(),
            &[],
            frame_index,
            frame_rate,
            options,
        )
    }

    /// Render a scene with an optional per-node plugin effect host.
    ///
    /// Existing render methods pass `None`; scenes with enabled plugin effects
    /// then fail with a typed error instead of skipping the effects.
    pub fn render_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states_with_plugins(
            scene,
            assets,
            &HtmlStates::new(),
            &[],
            frame_index,
            frame_rate,
            options,
            plugins,
        )
    }

    /// Render a scene while forcing CSS interaction states for HTML nodes.
    ///
    /// [`HtmlStates`] maps an HTML node id to the `:hover`, `:focus`, and
    /// `:active` states the HTML compiler must treat as true. An empty map is
    /// identical to [`Self::render`]. The states participate in both the HTML
    /// compile cache key and the frame cache key, so clearing the map returns
    /// the default pixels.
    pub fn render_with_states(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        states: &HtmlStates,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states(
            scene,
            assets,
            states,
            &[],
            frame_index,
            frame_rate,
            options,
        )
    }

    /// Render with forced HTML interaction states and an optional plugin host.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_states_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        states: &HtmlStates,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states_with_plugins(
            scene,
            assets,
            states,
            &[],
            frame_index,
            frame_rate,
            options,
            plugins,
        )
    }

    /// Render a scene with decoded timeline/media frames composited on top.
    pub fn render_with_overlays(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states(
            scene,
            assets,
            &HtmlStates::new(),
            overlays,
            frame_index,
            frame_rate,
            options,
        )
    }

    /// Render a scene with timeline overlays and forced HTML interaction
    /// states.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_overlays_and_states(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
    ) -> EngineResult<RenderedFrame> {
        self.render_with_overlays_and_states_with_plugins(
            scene,
            assets,
            html_states,
            overlays,
            frame_index,
            frame_rate,
            options,
            None,
        )
    }

    /// Render with timeline overlays, forced HTML states, and an optional
    /// per-node plugin effect host.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_overlays_and_states_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<RenderedFrame> {
        let setup = self.render_setup(
            scene,
            assets,
            html_states,
            overlays,
            frame_index,
            frame_rate,
            options,
        )?;
        let cache_enabled = !scene_has_enabled_plugin_effects(scene);
        if cache_enabled {
            if let Some(cached) = lock_cache(&self.cache).get(&setup.cache_key) {
                return Ok((*cached).clone());
            }
        }
        if setup.motion_blur.is_active() {
            let rendered = self.render_motion_blur_frame(
                scene,
                assets,
                html_states,
                overlays,
                frame_index,
                frame_rate,
                &setup,
                plugins,
            )?;
            if cache_enabled {
                lock_cache(&self.cache).insert(setup.cache_key, rendered.clone());
            }
            return Ok(rendered);
        }
        let (display, warnings) = self.build_display(
            scene,
            assets,
            html_states,
            overlays,
            frame_index,
            frame_rate,
            setup.width,
            setup.height,
        )?;
        self.finish_full_render(display, setup.cache_key, warnings, plugins, cache_enabled)
    }

    /// Export the complete frame at `options.frame` as an inert, standalone
    /// HTML document.
    ///
    /// Uses the same evaluated animations, HTML compilation, media assets,
    /// fonts, timeline overlays, and renderer backend as [`Self::render`].
    /// Objects become addressable elements with metadata comments; features
    /// that browsers cannot reproduce byte-for-byte use NinoCut-rendered
    /// per-node raster tiles and are reported as `raster_fallback`. Never
    /// embeds a whole-frame image.
    pub fn export_html_frame(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        options: crate::html_frame_export::HtmlFrameExportOptions,
    ) -> EngineResult<crate::html_frame_export::HtmlFrameExport> {
        self.export_html_frame_with_plugins(scene, assets, html_states, overlays, options, None)
    }

    /// Export HTML with an optional per-node plugin effect host. Scenes with
    /// enabled plugin effects fail with a typed error when no host is given.
    #[allow(clippy::too_many_arguments)]
    pub fn export_html_frame_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        options: crate::html_frame_export::HtmlFrameExportOptions,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<crate::html_frame_export::HtmlFrameExport> {
        crate::html_frame_export::export_html_frame_with_timeline(
            self,
            scene,
            assets,
            html_states,
            overlays,
            options,
            None,
            plugins,
        )
    }

    /// Export the complete frame as HTML and attach project timeline metadata
    /// (clip fades/gains, track gain/pan/solo, transition windows) to the
    /// document and timeline overlay comments.
    #[allow(clippy::too_many_arguments)]
    pub fn export_html_frame_with_timeline(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        options: crate::html_frame_export::HtmlFrameExportOptions,
        timeline: Option<&crate::html_frame_timeline::HtmlTimelineMetadata>,
    ) -> EngineResult<crate::html_frame_export::HtmlFrameExport> {
        self.export_html_frame_with_timeline_with_plugins(
            scene, assets, html_states, overlays, options, timeline, None,
        )
    }

    /// Timeline-metadata HTML export with an optional per-node plugin host.
    #[allow(clippy::too_many_arguments)]
    pub fn export_html_frame_with_timeline_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        options: crate::html_frame_export::HtmlFrameExportOptions,
        timeline: Option<&crate::html_frame_timeline::HtmlTimelineMetadata>,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<crate::html_frame_export::HtmlFrameExport> {
        crate::html_frame_export::export_html_frame_with_timeline(
            self,
            scene,
            assets,
            html_states,
            overlays,
            options,
            timeline,
            plugins,
        )
    }

    pub(crate) fn text_renderer(&self) -> &Mutex<TextRenderer> {
        &self.text
    }

    /// Evaluate one node at a frame, including measured text bounds, pivot
    /// bounds, effective visibility/opacity, and sampled animation.
    ///
    /// `frame: None` uses the node exactly as stored without sampling clips.
    /// `frame: Some((frame_index, frame_rate))` samples attached scene
    /// animations at that frame. Returns `Ok(None)` when the node does not
    /// exist in the scene.
    pub fn evaluate_node_at_frame(
        &self,
        scene: &Scene,
        id: &NodeId,
        frame: Option<(u64, FrameRate)>,
    ) -> EngineResult<Option<EvaluatedNode>> {
        scene.validate()?;
        if scene.node(id).is_none() {
            return Ok(None);
        }
        let time = match frame {
            Some((frame_index, frame_rate)) => {
                if frame_rate.numerator == 0 || frame_rate.denominator == 0 {
                    return Err(EngineError::invalid("frame rate must be positive"));
                }
                Some(Time::from_frames(frame_index, frame_rate))
            }
            None => None,
        };
        let mut text = lock_text(&self.text);
        let mut ancestor_chain = Vec::new();
        let mut current = scene.node(id).and_then(|node| node.parent.clone());
        let mut visited = std::collections::BTreeSet::new();
        while let Some(parent_id) = current {
            if !visited.insert(parent_id.clone()) {
                return Err(EngineError::invalid("scene hierarchy contains a cycle"));
            }
            let Some(parent_node) = scene.node(&parent_id) else {
                return Ok(None);
            };
            ancestor_chain.push(parent_id);
            current = parent_node.parent.clone();
        }
        let mut parent_affine = Affine::IDENTITY;
        let mut parent_opacity = 1.0f32;
        let mut parent_visible = true;
        for ancestor_id in ancestor_chain.iter().rev() {
            let Some(single) =
                evaluate_single_node(scene, ancestor_id, time, &mut text, None)?
            else {
                return Ok(None);
            };
            let local_affine = local_affine_for_node(&single.node, single.local_bounds);
            parent_affine = parent_affine.compose(local_affine);
            let opacity = if single.node.opacity.is_finite() {
                single.node.opacity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            parent_opacity = (parent_opacity * opacity).clamp(0.0, 1.0);
            parent_visible = parent_visible && single.node.visible && parent_opacity > 0.0;
        }
        let Some(tree) = evaluate_node_tree(
            scene,
            id,
            time,
            &mut text,
            parent_affine,
            parent_opacity,
            parent_visible,
        )?
        else {
            return Ok(None);
        };
        let animated = !scene.animations_for(id).is_empty();
        let anchor_mode = tree.single.node.anchor_mode;
        let precomp = match &tree.single.node.kind {
            NodeKind::Precomp {
                precomp: source,
                time_offset,
                time_scale,
                time_remap,
            } => scene.precomp(source).map(|definition| PrecompEvaluation {
                precomp: source.clone(),
                width: definition.width,
                height: definition.height,
                local_time: time.and_then(|time| {
                    precomp_local_time(time, *time_offset, *time_scale, time_remap.as_ref())
                }),
            }),
            _ => None,
        };
        Ok(Some(EvaluatedNode {
            id: id.clone(),
            animated,
            anchor_mode,
            adjustment: tree.single.node.adjustment,
            node: tree.single.node,
            local_bounds: tree.single.local_bounds,
            world_bounds: tree.world_bounds,
            visible_world_bounds: tree.visible_world_bounds,
            effective_visible: tree.effective_visible,
            effective_opacity: tree.effective_opacity,
            text_metrics: tree.single.text_metrics,
            precomp,
        }))
    }

    /// Evaluate every scene node at one frame in a single pass.
    ///
    /// The returned map is keyed by node id in stable id order. Each entry is
    /// equivalent to calling [`Self::evaluate_node_at_frame`] for that node at
    /// the same frame, including sampled animation, measured text metrics,
    /// effective visibility/opacity, subtree bounds, and precomp metadata, but
    /// the scene is validated and text is measured only once per node per call.
    /// `frame: None` evaluates stored node state without sampling clips.
    pub fn evaluate_scene_at_frame(
        &self,
        scene: &Scene,
        frame: Option<(u64, FrameRate)>,
    ) -> EngineResult<BTreeMap<NodeId, EvaluatedNode>> {
        scene.validate()?;
        self.evaluate_scene_at_frame_inner(scene, frame, None)
    }

    /// Evaluate every scene node at one frame using a reusable text-measure
    /// cache, validating the scene first.
    ///
    /// The result is identical to [`Self::evaluate_scene_at_frame`]. Repeated
    /// calls for different frames of an unchanged scene reuse measured text
    /// metrics while the text content, style, and box size are unchanged.
    pub fn evaluate_scene_at_frame_cached(
        &self,
        scene: &Scene,
        frame: Option<(u64, FrameRate)>,
        cache: &mut SceneEvaluationCache,
    ) -> EngineResult<BTreeMap<NodeId, EvaluatedNode>> {
        scene.validate()?;
        self.evaluate_scene_at_frame_inner(scene, frame, Some(cache))
    }

    /// Like [`Self::evaluate_scene_at_frame_cached`] but skips scene
    /// validation. The caller must have validated the same scene with
    /// `scene.validate()` before calling, so repeated sampled-frame QA runs
    /// validate once instead of once per sample.
    pub fn evaluate_scene_at_frame_cached_validated(
        &self,
        scene: &Scene,
        frame: Option<(u64, FrameRate)>,
        cache: &mut SceneEvaluationCache,
    ) -> EngineResult<BTreeMap<NodeId, EvaluatedNode>> {
        self.evaluate_scene_at_frame_inner(scene, frame, Some(cache))
    }

    fn evaluate_scene_at_frame_inner(
        &self,
        scene: &Scene,
        frame: Option<(u64, FrameRate)>,
        mut cache: Option<&mut SceneEvaluationCache>,
    ) -> EngineResult<BTreeMap<NodeId, EvaluatedNode>> {
        let time = match frame {
            Some((frame_index, frame_rate)) => {
                if frame_rate.numerator == 0 || frame_rate.denominator == 0 {
                    return Err(EngineError::invalid("frame rate must be positive"));
                }
                Some(Time::from_frames(frame_index, frame_rate))
            }
            None => None,
        };
        let mut text = lock_text(&self.text);
        let ids: Vec<NodeId> = scene.nodes().map(|node| node.id.clone()).collect();
        let mut singles: BTreeMap<NodeId, EvaluatedSingle> = BTreeMap::new();
        for id in &ids {
            if let Some(single) =
                evaluate_single_node(scene, id, time, &mut text, cache.as_deref_mut())?
            {
                singles.insert(id.clone(), single);
            }
        }
        let order = scene.preorder();
        let mut world_state: BTreeMap<NodeId, (Affine, f32, bool)> = BTreeMap::new();
        let mut own_world: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        for id in &order {
            let Some(single) = singles.get(id) else {
                continue;
            };
            let Some(source) = scene.node(id) else {
                continue;
            };
            let (parent_affine, parent_opacity, parent_visible) = source
                .parent
                .as_ref()
                .and_then(|parent| world_state.get(parent).copied())
                .unwrap_or((Affine::IDENTITY, 1.0, true));
            let local_affine = local_affine_for_node(&single.node, single.local_bounds);
            let world = parent_affine.compose(local_affine);
            let node_opacity = if single.node.opacity.is_finite() {
                single.node.opacity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let effective_opacity = (parent_opacity * node_opacity).clamp(0.0, 1.0);
            let effective_visible =
                parent_visible && single.node.visible && effective_opacity > 0.0;
            let own = if single.local_bounds.is_empty() {
                None
            } else {
                Some(world.transform_rect(single.local_bounds))
            };
            world_state.insert(id.clone(), (world, effective_opacity, effective_visible));
            own_world.insert(id.clone(), own);
        }
        let mut world_bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        let mut visible_world_bounds: BTreeMap<NodeId, Option<Rect>> = BTreeMap::new();
        for id in order.iter().rev() {
            if !singles.contains_key(id) {
                continue;
            }
            let Some((_, _, effective_visible)) = world_state.get(id).copied() else {
                continue;
            };
            let own = own_world.get(id).copied().flatten();
            let mut subtree_world = own;
            let mut subtree_visible = if effective_visible { own } else { None };
            for child in scene.children(id).unwrap_or(&[]) {
                subtree_world = union_optional_rect(
                    subtree_world,
                    world_bounds.get(child).copied().flatten(),
                );
                subtree_visible = union_optional_rect(
                    subtree_visible,
                    visible_world_bounds.get(child).copied().flatten(),
                );
            }
            world_bounds.insert(id.clone(), subtree_world);
            visible_world_bounds.insert(id.clone(), subtree_visible);
        }
        let mut result = BTreeMap::new();
        for (id, single) in singles {
            let Some((_, effective_opacity, effective_visible)) = world_state.get(&id).copied()
            else {
                continue;
            };
            let precomp = match &single.node.kind {
                NodeKind::Precomp {
                    precomp: source,
                    time_offset,
                    time_scale,
                    time_remap,
                } => scene.precomp(source).map(|definition| PrecompEvaluation {
                    precomp: source.clone(),
                    width: definition.width,
                    height: definition.height,
                    local_time: time.and_then(|time| {
                        precomp_local_time(time, *time_offset, *time_scale, time_remap.as_ref())
                    }),
                }),
                _ => None,
            };
            let animated = !scene.animations_for(&id).is_empty();
            let anchor_mode = single.node.anchor_mode;
            let evaluated_world_bounds = world_bounds.get(&id).copied().flatten();
            let evaluated_visible_world_bounds =
                visible_world_bounds.get(&id).copied().flatten();
            result.insert(
                id.clone(),
                EvaluatedNode {
                    id,
                    animated,
                    anchor_mode,
                    adjustment: single.node.adjustment,
                    node: single.node,
                    local_bounds: single.local_bounds,
                    world_bounds: evaluated_world_bounds,
                    visible_world_bounds: evaluated_visible_world_bounds,
                    effective_visible,
                    effective_opacity,
                    text_metrics: single.text_metrics,
                    precomp,
                },
            );
        }
        Ok(result)
    }

    /// Re-render only the pixels inside `dirty` and merge them into
    /// `previous`.
    ///
    /// This builds the same display list and cache identity as
    /// [`Self::render_with_states`], renders only the dirty region on the CPU
    /// reference path, and returns a full-size frame: pixels outside `dirty`
    /// are copied byte-for-byte from `previous`, pixels inside come from the
    /// region render. Display lists may use effects (blur, shadow, glow,
    /// color adjust), masks, clips, groups, gradients, paths, and blends; the
    /// CPU region rasterizer still derives each layer's bounded scratch region
    /// from the full display list so the result inside `dirty` is
    /// byte-identical to a full [`Self::render`], provided `previous` is the
    /// full frame of the same scene state and `dirty` covers every changed
    /// pixel including effect reach.
    ///
    /// A dirty rectangle that cannot be clamped to the target, or a backend
    /// that reports [`RenderError::RegionUnsupported`], falls back to a
    /// complete render and reports a machine-readable [`RenderWarning`] with
    /// code `partial_render_fallback`. An empty or non-positive dirty
    /// rectangle is a no-op that returns `previous` unchanged.
    ///
    /// Callers can compute a conservative dirty union with
    /// [`dirty_rect_for_nodes`] and [`node_world_bounds`]. Partial results
    /// are never inserted into the frame cache because their pixels outside
    /// the region come from the caller; the full-render fallback does populate
    /// the cache.
    #[allow(clippy::too_many_arguments)]
    pub fn render_dirty(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        states: &HtmlStates,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
        previous: &Frame,
        dirty: Rect,
    ) -> EngineResult<RenderedFrame> {
        self.render_dirty_with_plugins(
            scene, assets, states, frame_index, frame_rate, options, previous, dirty, None,
        )
    }

    /// Dirty-region render with an optional per-node plugin effect host.
    ///
    /// Existing render_dirty passes None and fails with a typed error for
    /// scenes with enabled plugin effects. Node plugin effect padding is
    /// included in dirty_rect_for_nodes bounds.
    #[allow(clippy::too_many_arguments)]
    pub fn render_dirty_with_plugins(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        states: &HtmlStates,
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
        previous: &Frame,
        dirty: Rect,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<RenderedFrame> {
        let setup = self.render_setup(
            scene,
            assets,
            states,
            &[],
            frame_index,
            frame_rate,
            options,
        )?;

        if setup.motion_blur.is_active() {
            let mut rendered = self.render_with_states_with_plugins(
                scene,
                assets,
                states,
                frame_index,
                frame_rate,
                options,
                plugins,
            )?;
            rendered.warnings.push(partial_render_fallback(
                "motion blur requires full-frame temporal accumulation over subframes",
            ));
            return Ok(rendered);
        }

        let cache_enabled = !scene_has_enabled_plugin_effects(scene);
        if previous.width() != setup.width || previous.height() != setup.height {
            let mut rendered = self.render_with_states_with_plugins(
                scene,
                assets,
                states,
                frame_index,
                frame_rate,
                options,
                plugins,
            )?;
            rendered.warnings.push(partial_render_fallback(format!(
                "previous frame is {}x{} but the render target is {}x{}",
                previous.width(),
                previous.height(),
                setup.width,
                setup.height
            )));
            return Ok(rendered);
        }

        let finite = dirty.x.is_finite()
            && dirty.y.is_finite()
            && dirty.width.is_finite()
            && dirty.height.is_finite();
        if finite && (dirty.width <= 0.0 || dirty.height <= 0.0) {
            return Ok(RenderedFrame {
                frame: previous.clone(),
                warnings: Vec::new(),
                backend: self.renderer.backend(),
            });
        }

        let (display, mut warnings) = self.build_display(
            scene,
            assets,
            states,
            &[],
            frame_index,
            frame_rate,
            setup.width,
            setup.height,
        )?;

        if !finite {
            warnings.push(partial_render_fallback(
                "dirty rectangle coordinates are not finite",
            ));
            return self.finish_full_render(
                display,
                setup.cache_key,
                warnings,
                plugins,
                cache_enabled,
            );
        }

        let region = match PixelRect::from_rect(dirty, setup.width, setup.height) {
            Ok(region) => region,
            Err(error) => {
                warnings.push(partial_render_fallback(error.to_string()));
                return self.finish_full_render(
                    display,
                    setup.cache_key,
                    warnings,
                    plugins,
                    cache_enabled,
                );
            }
        };
        if region.is_full(setup.width, setup.height) {
            return self.finish_full_render(
                display,
                setup.cache_key,
                warnings,
                plugins,
                cache_enabled,
            );
        }

        match self
            .renderer
            .render_region_outcome_with_plugins(&display, dirty, plugins)
        {
            Ok(outcome) => {
                push_backend_warnings(&mut warnings, outcome.warnings);
                let mut frame = previous.clone();
                frame.blit_from(&outcome.frame, region.x, region.y)?;
                Ok(RenderedFrame {
                    frame,
                    warnings,
                    backend: outcome.backend,
                })
            }
            Err(RenderError::RegionUnsupported(reason)) => {
                warnings.push(partial_render_fallback(reason));
                self.finish_full_render(
                    display,
                    setup.cache_key,
                    warnings,
                    plugins,
                    cache_enabled,
                )
            }
            Err(error) => Err(error.into()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_setup(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        options: RenderOptions,
    ) -> EngineResult<RenderSetup> {
        scene.validate()?;
        if frame_rate.numerator == 0 || frame_rate.denominator == 0 {
            return Err(EngineError::invalid("frame rate must be positive"));
        }
        let width = options
            .width
            .unwrap_or_else(|| scene.width().round().max(1.0) as u32);
        let height = options
            .height
            .unwrap_or_else(|| scene.height().round().max(1.0) as u32);
        if width == 0 || height == 0 {
            return Err(EngineError::invalid("render size must be positive"));
        }
        let motion_blur = resolve_motion_blur(scene, options.motion_blur)?;
        let cache_key = render_cache_key(
            scene,
            assets,
            html_states,
            overlays,
            frame_index,
            frame_rate,
            width,
            height,
            self.renderer.backend(),
            motion_blur,
        )?;
        Ok(RenderSetup {
            width,
            height,
            cache_key,
            motion_blur,
        })
    }

    /// Build the display list shared by full and partial renders.
    #[allow(clippy::too_many_arguments)]
    fn build_display(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        width: u32,
        height: u32,
    ) -> EngineResult<(DisplayList, Vec<RenderWarning>)> {
        let time = Time::from_frames(frame_index, frame_rate);
        self.build_display_at_time(
            scene,
            assets,
            html_states,
            overlays,
            frame_index,
            width,
            height,
            time,
            time,
            None,
        )
    }

    /// Build the display list evaluated at `time`. Nodes with
    /// `motion_blur: Some(false)` keep their own animation sampled at
    /// `center_time` (the output frame-center time).
    #[allow(clippy::too_many_arguments)]
    fn build_display_at_time(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        width: u32,
        height: u32,
        time: Time,
        center_time: Time,
        mut text_raster_cache: Option<&mut Vec<CachedTextRaster>>,
    ) -> EngineResult<(DisplayList, Vec<RenderWarning>)> {
        let samples = evaluate_scene_samples_at(scene, time, center_time)?;
        let mut display = DisplayList::new(width, height)
            .with_background(scene.background())
            .with_frame_index(frame_index);
        let root_affine = Affine {
            m11: width as f32 / scene.width(),
            m22: height as f32 / scene.height(),
            ..Affine::IDENTITY
        };
        let mut warnings = Vec::new();
        let root_scope_start = display.layers.len();
        let graph = NodeGraph::Scene {
            scene,
            samples: &samples,
        };
        for root in scene.roots() {
            visit(
                scene,
                assets,
                &graph,
                root,
                root,
                root_affine,
                1.0,
                true,
                time,
                center_time,
                &self.text,
                &self.html,
                html_states,
                &self.gpu3d,
                self.renderer.backend() == Backend::Gpu,
                root_scope_start,
                &mut display,
                &mut warnings,
                text_raster_cache.as_deref_mut(),
            )?;
        }

        for overlay in overlays {
            if overlay.opacity <= 0.0 {
                continue;
            }
            let image_width = overlay.frame.width() as f32;
            let image_height = overlay.frame.height() as f32;
            if image_width <= 0.0 || image_height <= 0.0 {
                continue;
            }
            let scale = (width as f32 / image_width).max(height as f32 / image_height);
            let drawn_width = image_width * scale;
            let drawn_height = image_height * scale;
            let bounds = Rect::new(
                (width as f32 - drawn_width) * 0.5,
                (height as f32 - drawn_height) * 0.5,
                drawn_width,
                drawn_height,
            );
            let full_target = Rect::new(0.0, 0.0, width as f32, height as f32);
            let mut bounds = bounds;
            let mut overlay_opacity = overlay.opacity.clamp(0.0, 1.0);
            let mut clip_rect = full_target;
            if let Some(transition) = &overlay.transition {
                let visible = transition.visible.clamp(0.0, 1.0);
                match transition.kind {
                    ninocut_anim::TransitionKind::Wipe => {
                        clip_rect = Rect::new(0.0, 0.0, width as f32 * visible, height as f32);
                    }
                    ninocut_anim::TransitionKind::Slide => {
                        bounds.x += (1.0 - visible) * width as f32;
                    }
                    ninocut_anim::TransitionKind::DipToColor => {
                        overlay_opacity = (overlay_opacity * visible).clamp(0.0, 1.0);
                        let dip_id = NodeId::new(format!("{}:dip", overlay.id))
                            .unwrap_or_else(|_| overlay.id.clone());
                        display.push(Layer::rounded(
                            dip_id,
                            full_target,
                            Color::BLACK,
                            0.0,
                        ));
                    }
                    _ => {}
                }
            }
            let layer = Layer::image(
                overlay.id.clone(),
                bounds,
                std::sync::Arc::clone(&overlay.frame),
            )
            .with_opacity(overlay_opacity)
            .with_clip(clip_rect);
            display.push(layer);
        }

        Ok((display, warnings))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_motion_blur_frame(
        &self,
        scene: &Scene,
        assets: &AssetMap,
        html_states: &HtmlStates,
        overlays: &[crate::timeline::TimelineOverlay],
        frame_index: FrameIndex,
        frame_rate: FrameRate,
        setup: &RenderSetup,
        plugins: Option<&dyn PluginEffectHost>,
    ) -> EngineResult<RenderedFrame> {
        let center_time = Time::from_frames(frame_index, frame_rate);
        let subframe_times =
            motion_blur_subframe_times(frame_index, frame_rate, setup.motion_blur)?;
        let subframe_count = subframe_times.len();
        if subframe_count == 0 {
            return Err(EngineError::invalid(
                "motion blur produced no subframe times",
            ));
        }
        let mut accumulated: Option<Vec<[f32; 4]>> = None;
        let mut warnings = Vec::new();
        let mut backend = self.renderer.backend();
        // Static text nodes keep the same shaped raster during every subframe
        // of one output frame; reuse it instead of re-shaping/rasterizing.
        let mut text_raster_cache: Vec<CachedTextRaster> = Vec::new();
        for time in subframe_times {
            let (display, frame_warnings) = self.build_display_at_time(
                scene,
                assets,
                html_states,
                overlays,
                frame_index,
                setup.width,
                setup.height,
                time,
                center_time,
                Some(&mut text_raster_cache),
            )?;
            merge_render_warnings(&mut warnings, frame_warnings);
            let outcome = self
                .renderer
                .render_linear_outcome_with_plugins(&display, plugins)?;
            if outcome.backend != self.renderer.backend() {
                backend = outcome.backend;
            }
            for backend_warning in outcome.warnings {
                if backend_warning.code.trim().is_empty()
                    || backend_warning.message.trim().is_empty()
                {
                    continue;
                }
                merge_render_warning(
                    &mut warnings,
                    RenderWarning {
                        node: None,
                        code: backend_warning.code,
                        message: backend_warning.message,
                    },
                );
            }
            let pixels = outcome.frame.pixels();
            match accumulated.as_mut() {
                Some(sum) => {
                    for (destination, source) in sum.iter_mut().zip(pixels) {
                        destination[0] += source[0];
                        destination[1] += source[1];
                        destination[2] += source[2];
                        destination[3] += source[3];
                    }
                }
                None => accumulated = Some(pixels.to_vec()),
            }
        }
        let mut pixels = accumulated.ok_or_else(|| {
            EngineError::invalid("motion blur produced no accumulated subframes")
        })?;
        let sample_count = subframe_count as f32;
        for pixel in &mut pixels {
            pixel[0] /= sample_count;
            pixel[1] /= sample_count;
            pixel[2] /= sample_count;
            pixel[3] /= sample_count;
        }
        let linear = LinearFrame::from_premultiplied(setup.width, setup.height, pixels)?;
        let frame = linear.to_srgb_frame()?;
        Ok(RenderedFrame {
            frame,
            warnings,
            backend,
        })
    }

    fn finish_full_render(
        &self,
        display: DisplayList,
        cache_key: String,
        mut warnings: Vec<RenderWarning>,
        plugins: Option<&dyn PluginEffectHost>,
        cache_enabled: bool,
    ) -> EngineResult<RenderedFrame> {
        let outcome = self
            .renderer
            .render_outcome_with_plugins(&display, plugins)?;
        // Backend warnings (for example a GPU-to-CPU fallback) are reported
        // through the same machine-readable channel as scene warnings.
        push_backend_warnings(&mut warnings, outcome.warnings);
        let rendered = RenderedFrame {
            frame: outcome.frame,
            warnings,
            backend: outcome.backend,
        };
        if cache_enabled {
            lock_cache(&self.cache).insert(cache_key, rendered.clone());
        }
        Ok(rendered)
    }

    pub fn clear_cache(&self) {
        lock_cache(&self.cache).clear();
    }

    /// Change the frame-cache byte budget immediately, evicting oldest entries
    /// until the cache fits. `0` disables caching.
    pub fn set_cache_budget(&self, max_bytes: usize) {
        lock_cache(&self.cache).set_max_bytes(max_bytes);
    }

    #[must_use]
    pub fn cache_budget(&self) -> usize {
        lock_cache(&self.cache).max_bytes()
    }

    #[must_use]
    pub fn cache_bytes(&self) -> usize {
        lock_cache(&self.cache).bytes()
    }

    #[must_use]
    pub fn cache_entries(&self) -> usize {
        lock_cache(&self.cache).len()
    }

    /// Memory budget report for agents: budget, retained bytes, and entries.
    #[must_use]
    pub fn cache_report(&self) -> FrameCacheReport {
        let cache = lock_cache(&self.cache);
        FrameCacheReport {
            budget_bytes: cache.max_bytes(),
            bytes: cache.bytes(),
            entries: cache.len(),
        }
    }
}

fn evaluate_scene_samples_at(
    scene: &Scene,
    time: Time,
    center_time: Time,
) -> EngineResult<BTreeMap<NodeId, AnimationSample>> {
    let mut samples = scene.evaluate_scene_animations(time)?;
    if time != center_time {
        for node in scene.nodes() {
            if node.motion_blur == Some(false) {
                let held = scene.evaluate_node_animations(&node.id, center_time)?;
                if held.is_empty() {
                    samples.remove(&node.id);
                } else {
                    samples.insert(node.id.clone(), held);
                }
            }
        }
    }
    Ok(samples)
}

fn evaluate_precomp_samples_at(
    definition: &PrecompDefinition,
    time: Time,
    center_time: Time,
) -> EngineResult<BTreeMap<NodeId, AnimationSample>> {
    let mut samples = definition.evaluate_animations(time)?;
    if time != center_time {
        for node in definition.nodes() {
            if node.motion_blur == Some(false) {
                let held = definition.evaluate_node_animations(&node.id, center_time)?;
                if held.is_empty() {
                    samples.remove(&node.id);
                } else {
                    samples.insert(node.id.clone(), held);
                }
            }
        }
    }
    Ok(samples)
}

struct RenderSetup {
    width: u32,
    height: u32,
    cache_key: String,
    motion_blur: MotionBlurSettings,
}

const fn is_false(value: &bool) -> bool {
    !*value
}

/// True when any node has at least one enabled plugin effect.
///
/// Scenes with editable plugin effects bypass the engine frame cache so
/// stateful plugin hosts are invoked once per sequential frame and their
/// deterministic state progression is never skipped by a cache hit.
#[must_use]
pub fn scene_has_enabled_plugin_effects(scene: &Scene) -> bool {
    let node_has_plugin = |node: &Node| node.plugin_effects.iter().any(|effect| effect.enabled);
    scene.nodes().any(node_has_plugin)
        || scene
            .precomps()
            .any(|(_, definition)| definition.nodes().any(node_has_plugin))
}

/// Resolve effective motion blur settings with precedence render/CLI override >
/// scene `motion_blur` > defaults (disabled, 180 degrees, 8 samples).
pub fn resolve_motion_blur(
    scene: &Scene,
    overrides: Option<MotionBlurOverride>,
) -> EngineResult<MotionBlurSettings> {
    let mut settings = scene.effective_motion_blur();
    if let Some(overrides) = overrides {
        if let Some(enabled) = overrides.enabled {
            settings.enabled = enabled;
        }
        if let Some(shutter_angle_degrees) = overrides.shutter_angle_degrees {
            if !shutter_angle_degrees.is_finite()
                || !(0.0..=MAX_SHUTTER_ANGLE_DEGREES).contains(&shutter_angle_degrees)
            {
                return Err(EngineError::invalid(format!(
                    "shutter angle must be finite and within 0..=360 degrees, got {shutter_angle_degrees}"
                )));
            }
            settings.shutter_angle_degrees = shutter_angle_degrees;
        }
        if let Some(samples) = overrides.samples {
            if !(MIN_MOTION_BLUR_SAMPLES..=MAX_MOTION_BLUR_SAMPLES).contains(&samples) {
                return Err(EngineError::invalid(format!(
                    "motion blur samples must be within 1..=32, got {samples}"
                )));
            }
            settings.samples = samples;
        }
    }
    settings.validate()?;
    Ok(settings)
}

/// World-space axis-aligned bounds of one node's painted content, in target
/// pixels, using the scene's static node transforms.
///
/// The result includes the scene-to-target scale that the renderer applies.
/// Animated transforms are not sampled; callers tracking animation should
/// union the bounds at the relevant times. [`None`] means the node does not
/// exist, is invisible, or has no visible subtree. Node effects expand the
/// content bounds by their exact target-pixel kernel reach (blur/glow/color
/// adjust and the quantized shadow offset union); enabled plugin effects
/// expand the bounds by their padding reach; masks and clips only remove
/// painted pixels and never expand bounds. For a node with a track matte the
/// result is the union of the target and direct matte layer bounds. HTML nodes
/// without materialized children and unsized 3D meshes return the whole target
/// rectangle because their painted extent is not known without rasterizing.
///
/// This is a conservative helper for [`SceneRenderer::render_dirty`]: the
/// dirty rectangle should be the union of the bounds before and after a
/// mutation. Adjustment layers return the whole target rectangle because
/// they can alter any lower sibling in their composition scope even though
/// they have no content bounds of their own.
pub fn node_world_bounds(
    scene: &Scene,
    node: &NodeId,
    width: u32,
    height: u32,
) -> EngineResult<Option<Rect>> {
    node_world_bounds_impl(scene, node, width, height, false)
}

fn node_world_bounds_impl(
    scene: &Scene,
    node: &NodeId,
    width: u32,
    height: u32,
    include_coverage_fringe: bool,
) -> EngineResult<Option<Rect>> {
    if width == 0 || height == 0 {
        return Err(EngineError::invalid("render size must be positive"));
    }
    if !(scene.width() > 0.0) || !(scene.height() > 0.0) {
        return Err(EngineError::invalid("scene size must be positive"));
    }
    if scene.node(node).is_none() {
        return Ok(None);
    }
    if !node_chain_is_visible(scene, node) {
        return Ok(None);
    }
    let root_affine = Affine {
        m11: width as f32 / scene.width(),
        m22: height as f32 / scene.height(),
        ..Affine::IDENTITY
    };
    let Some(parent_affine) = ancestor_affine(scene, node, root_affine) else {
        return Ok(None);
    };
    let mut bounds = node_bounds(
        scene,
        node,
        parent_affine,
        width,
        height,
        include_coverage_fringe,
    );
    if let Some(track_matte) = scene
        .node(node)
        .and_then(|found| found.track_matte.as_ref())
    {
        let matte_affine = ancestor_affine(scene, &track_matte.layer, root_affine)
            .unwrap_or(parent_affine);
        if let Some(matte_bounds) = node_bounds(
            scene,
            &track_matte.layer,
            matte_affine,
            width,
            height,
            include_coverage_fringe,
        ) {
            bounds = Some(match bounds {
                Some(current) => current.union(matte_bounds),
                None => matte_bounds,
            });
        }
    }
    Ok(bounds)
}

/// Union of [`node_world_bounds`] for several nodes, clamped to the integer
/// target-pixel range whose centers can be painted, including the analytic
/// coverage antialiasing fringe.
///
/// Callers compute the changed area by unioning the result for the scene
/// before and after a mutation. Nodes missing from the scene are skipped.
/// Effect kernel reach (blur/glow/shadow spread) is included by
/// [`node_world_bounds`]; masks, clips, and groups are pointwise or
/// bounded-content operations and never add pixels outside node content.
/// Track mattes are closed transitively over the undirected scene dependency
/// graph: dirtying a target includes its matte bounds, and dirtying a matte
/// includes dependent target bounds.
pub fn dirty_rect_for_nodes(
    scene: &Scene,
    nodes: &[NodeId],
    width: u32,
    height: u32,
) -> EngineResult<Option<Rect>> {
    if width == 0 || height == 0 {
        return Err(EngineError::invalid("render size must be positive"));
    }
    let mut affected: BTreeSet<NodeId> = nodes.iter().cloned().collect();
    loop {
        let mut added = false;
        for node in scene.nodes() {
            let Some(track_matte) = &node.track_matte else {
                continue;
            };
            if affected.contains(&node.id) && affected.insert(track_matte.layer.clone()) {
                added = true;
            }
            if affected.contains(&track_matte.layer) && affected.insert(node.id.clone()) {
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut union: Option<Rect> = None;
    for node in &affected {
        if let Some(bounds) = node_world_bounds_impl(scene, node, width, height, true)? {
            union = Some(match union {
                Some(current) => current.union(bounds),
                None => bounds,
            });
        }
    }
    Ok(union.and_then(|bounds| clamp_bounds_to_pixels(bounds, width, height)))
}

fn clamp_bounds_to_pixels(bounds: Rect, width: u32, height: u32) -> Option<Rect> {
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
    {
        return Some(Rect::new(0.0, 0.0, width as f32, height as f32));
    }
    let max_x = width as f32;
    let max_y = height as f32;
    let left = ((bounds.left() - 0.5).floor() + 1.0).clamp(0.0, max_x);
    let top = ((bounds.top() - 0.5).floor() + 1.0).clamp(0.0, max_y);
    let right = (bounds.right() - 0.5).ceil().clamp(0.0, max_x);
    let bottom = (bounds.bottom() - 0.5).ceil().clamp(0.0, max_y);
    if left >= right || top >= bottom {
        None
    } else {
        Some(Rect::new(left, top, right - left, bottom - top))
    }
}

fn node_chain_is_visible(scene: &Scene, node: &NodeId) -> bool {
    let mut current = Some(node.clone());
    while let Some(id) = current {
        let Some(found) = scene.node(&id) else {
            return false;
        };
        if !found.visible || !found.opacity.is_finite() || found.opacity <= 0.0 {
            return false;
        }
        current = found.parent.clone();
    }
    true
}

fn ancestor_affine(scene: &Scene, node: &NodeId, root_affine: Affine) -> Option<Affine> {
    let mut chain = Vec::new();
    let mut current = scene.node(node)?.parent.clone();
    while let Some(id) = current {
        let ancestor = scene.node(&id)?;
        chain.push(ancestor);
        current = ancestor.parent.clone();
    }
    let mut affine = root_affine;
    for ancestor in chain.into_iter().rev() {
        let bounds = scene.node_local_bounds(ancestor);
        affine = affine.compose(local_affine_for_node(ancestor, bounds));
    }
    Some(affine)
}

fn node_bounds(
    scene: &Scene,
    node: &NodeId,
    parent_affine: Affine,
    width: u32,
    height: u32,
    include_coverage_fringe: bool,
) -> Option<Rect> {
    let found = scene.node(node)?;
    if !found.visible || !found.opacity.is_finite() || found.opacity <= 0.0 {
        return None;
    }
    let local_bounds =
        conservative_text_local_bounds(found).unwrap_or_else(|| scene.node_local_bounds(found));
    let world = parent_affine.compose(local_affine_for_node(found, local_bounds));
    let full = Rect::new(0.0, 0.0, width as f32, height as f32);
    let base = if found.adjustment {
        // An adjustment layer can alter any lower sibling layer in scope, so
        // conservative effect bounds are the whole target rectangle.
        full
    } else {
        match &found.kind {
            NodeKind::Group => {
                child_bounds(scene, node, world, width, height, include_coverage_fringe)?
            }
            NodeKind::Precomp { .. } => {
                let own_bounds = if include_coverage_fringe
                    && local_bounds.width > 0.0
                    && local_bounds.height > 0.0
                {
                    expand_bounds(local_bounds, ANALYTIC_COVERAGE_AA_REACH)
                } else {
                    local_bounds
                };
                let own = world.transform_rect(own_bounds);
                match child_bounds(scene, node, world, width, height, include_coverage_fringe) {
                    Some(children) => own.union(children),
                    None => own,
                }
            }
            NodeKind::Html { .. } => {
                if scene.children(node).map_or(true, |children| children.is_empty()) {
                    full
                } else {
                    child_bounds(scene, node, world, width, height, include_coverage_fringe)?
                }
            }
            NodeKind::Mesh3D { size: None, .. } => full,
            _ => {
                let painted_bounds = if include_coverage_fringe
                    && local_bounds.width > 0.0
                    && local_bounds.height > 0.0
                {
                    expand_bounds(local_bounds, ANALYTIC_COVERAGE_AA_REACH)
                } else {
                    local_bounds
                };
                world.transform_rect(painted_bounds)
            }
        }
    };
    let base = expand_bounds_for_effects(base, &found.effects);
    Some(expand_bounds_for_plugin_effects(base, &found.plugin_effects))
}

fn expand_bounds_for_plugin_effects(mut bounds: Rect, effects: &[PluginEffect]) -> Rect {
    for effect in effects {
        if effect.enabled && effect.padding.is_finite() && effect.padding > 0.0 {
            bounds = expand_bounds(bounds, effect.padding.min(1024.0));
        }
    }
    bounds
}

fn expand_bounds_for_effects(mut bounds: Rect, effects: &[Effect]) -> Rect {
    for effect in effects {
        match *effect {
            Effect::Blur { radius } => {
                bounds = expand_bounds(bounds, blur_reach_pixels(radius) as f32);
            }
            Effect::Glow { radius, .. } => {
                bounds = expand_bounds(bounds, blur_reach_pixels(radius) as f32);
            }
            Effect::Shadow { offset, blur, .. } => {
                let expanded = expand_bounds(bounds, blur_reach_pixels(blur) as f32);
                let shifted = Rect::new(
                    expanded.x + quantize_shadow_offset(offset.x) as f32,
                    expanded.y + quantize_shadow_offset(offset.y) as f32,
                    expanded.width,
                    expanded.height,
                );
                bounds = expanded.union(shifted);
            }
            Effect::ColorAdjust { .. } => {}
        }
    }
    bounds
}

fn expand_bounds(bounds: Rect, reach: f32) -> Rect {
    Rect::new(
        bounds.x - reach,
        bounds.y - reach,
        bounds.width + reach * 2.0,
        bounds.height + reach * 2.0,
    )
}

/// Conservative font-independent local bounds for auto-size text, used only
/// by the static dirty-rectangle helper. Exact measured bounds are available
/// from [`SceneRenderer::evaluate_node_at_frame`].
fn conservative_text_local_bounds(node: &Node) -> Option<Rect> {
    let NodeKind::Text {
        content,
        style,
        box_size,
    } = &node.kind
    else {
        return None;
    };
    if matches!(box_size, Some(TextBoxSize::Fixed(_))) {
        return None;
    }
    let line_count = content.lines().count().max(1) as f32;
    let longest = content
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0) as f32;
    let font_size = style.font_size.max(0.0);
    let (width, height) = match style.max_width {
        Some(max_width) => {
            let width = max_width.ceil().max(1.0);
            let estimated_lines = content.chars().count().max(1) as f32;
            (width, font_size * style.line_height.max(0.0) * estimated_lines)
        }
        None => {
            let width = font_size * longest.max(1.0)
                + style.letter_spacing.abs() * (longest + 1.0);
            let height = font_size * style.line_height.max(0.0) * line_count;
            (width, height)
        }
    };
    Some(local_bounds_with_intrinsic(
        node,
        Rect::new(0.0, 0.0, width, height),
    ))
}

fn child_bounds(
    scene: &Scene,
    node: &NodeId,
    parent_affine: Affine,
    width: u32,
    height: u32,
    include_coverage_fringe: bool,
) -> Option<Rect> {
    let mut union: Option<Rect> = None;
    for child in scene.children(node).unwrap_or(&[]) {
        if let Some(bounds) = node_bounds(
            scene,
            child,
            parent_affine,
            width,
            height,
            include_coverage_fringe,
        ) {
            union = Some(match union {
                Some(current) => current.union(bounds),
                None => bounds,
            });
        }
    }
    union
}

/// Read `NINOCUT_FRAME_CACHE_BYTES` for the default constructors. Missing,
/// non-numeric, and negative values fall back to [`DEFAULT_FRAME_CACHE_BYTES`].
fn frame_cache_budget_from_env() -> usize {
    parse_frame_cache_budget(std::env::var("NINOCUT_FRAME_CACHE_BYTES").ok().as_deref())
}

fn parse_frame_cache_budget(value: Option<&str>) -> usize {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_FRAME_CACHE_BYTES, |value| {
            usize::try_from(value).unwrap_or(usize::MAX)
        })
}

#[allow(clippy::too_many_arguments)]
fn render_cache_key(
    scene: &Scene,
    assets: &AssetMap,
    html_states: &HtmlStates,
    overlays: &[crate::timeline::TimelineOverlay],
    frame_index: FrameIndex,
    frame_rate: FrameRate,
    width: u32,
    height: u32,
    backend: Backend,
    motion_blur: MotionBlurSettings,
) -> EngineResult<String> {
    let scene_hash = scene.content_hash_hex()?;
    let asset_hash = assets.content_hash_hex();
    let numerator = frame_rate.numerator;
    let denominator = frame_rate.denominator;
    let mut key = format!(
        "{scene_hash}:{asset_hash}:{frame_index}:{numerator}/{denominator}:{width}x{height}:{backend:?}"
    );
    // Forced interaction states change the compiled HTML, so they are part of
    // the frame cache key. Length-prefixed element ids keep the encoding
    // unambiguous for arbitrary attribute values.
    for (node, forced) in html_states {
        key.push('|');
        key.push_str(node.as_str());
        key.push('=');
        for (element, states) in forced.iter() {
            let length = element.len().to_string();
            key.push_str(&length);
            key.push(':');
            key.push_str(element);
            for state in states.iter() {
                key.push_str(state.as_str());
                key.push('+');
            }
            key.push(',');
        }
    }
    for overlay in overlays {
        let hash = overlay.frame.content_hash();
        let _ = std::fmt::Write::write_fmt(
            &mut key,
            format_args!(
                ":{}:{}:{:08x}",
                overlay.id.as_str(),
                overlay.opacity.to_bits(),
                u32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]])
            ),
        );
    }
    // Inactive motion blur bypasses subframe rendering and keeps historical
    // cache keys unchanged. Active settings include shutter angle and the
    // subframe count so toggling CLI overrides can never serve a stale frame.
    if motion_blur.is_active() {
        let _ = std::fmt::Write::write_fmt(
            &mut key,
            format_args!(
                ":motion_blur:{}:{}",
                motion_blur.shutter_angle_degrees.to_bits(),
                motion_blur.subframe_count()
            ),
        );
    }
    Ok(key)
}

const MOTION_BLUR_SHUTTER_SCALE: i128 = 1_000_000;

/// Exact rational subframe evaluation times for one output frame.
///
/// Active settings produce `samples` strictly increasing open-interval times
/// `center + ((i + 0.5) / N - 0.5) * (shutter / 360) * frame_duration`, with
/// shutter degrees converted to rational microdegrees and all arithmetic done
/// in integers before reducing to `Time`. Inactive settings return the frame
/// center once. Times are not clamped at frame 0 or the nominal end.
fn motion_blur_subframe_times(
    frame_index: FrameIndex,
    frame_rate: FrameRate,
    settings: MotionBlurSettings,
) -> EngineResult<Vec<Time>> {
    let center = Time::from_frames(frame_index, frame_rate);
    let subframes = settings.subframe_count();
    if !settings.is_active() || subframes <= 1 {
        return Ok(vec![center]);
    }
    let shutter_microdegrees =
        (f64::from(settings.shutter_angle_degrees) * MOTION_BLUR_SHUTTER_SCALE as f64).round()
            as i128;
    let samples = i128::from(subframes);
    let scale = MOTION_BLUR_SHUTTER_SCALE;
    let frame = i128::from(frame_index);
    let fps_num = i128::from(frame_rate.numerator);
    let fps_den = i128::from(frame_rate.denominator);
    let overflow = || {
        EngineError::invalid(format!(
            "motion blur subframe time overflow for frame {frame_index}"
        ))
    };
    let denominator = 720i128
        .checked_mul(scale)
        .and_then(|value| value.checked_mul(samples))
        .and_then(|value| value.checked_mul(fps_num))
        .ok_or_else(|| overflow())?;
    let base = frame
        .checked_mul(720)
        .and_then(|value| value.checked_mul(scale))
        .and_then(|value| value.checked_mul(samples))
        .and_then(|value| value.checked_mul(fps_den))
        .ok_or_else(|| overflow())?;
    let mut times = Vec::with_capacity(subframes as usize);
    for index in 0..samples {
        let centered = (2 * index + 1) - samples;
        let offset = shutter_microdegrees
            .checked_mul(centered)
            .and_then(|value| value.checked_mul(fps_den))
            .ok_or_else(|| overflow())?;
        let numerator = base.checked_add(offset).ok_or_else(|| overflow())?;
        let time = rational_time(numerator, denominator).ok_or_else(|| overflow())?;
        times.push(time);
    }
    Ok(times)
}

fn gcd_u128(mut left: u128, mut right: u128) -> u128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    if left == 0 {
        1
    } else {
        left
    }
}

fn rational_time(numerator: i128, denominator: i128) -> Option<Time> {
    if denominator <= 0 {
        return None;
    }
    let negative = numerator < 0;
    let raw_num = numerator.unsigned_abs();
    let raw_den = u128::try_from(denominator).ok()?;
    let divisor = gcd_u128(raw_num, raw_den);
    let reduced_num = raw_num / divisor;
    let reduced_den = raw_den / divisor;
    let num = i64::try_from(reduced_num).ok()?;
    let num = if negative { num.checked_neg()? } else { num };
    let den = i64::try_from(reduced_den).ok()?;
    Time::new(num, den).ok()
}

#[derive(Clone, Copy)]
enum NodeGraph<'a> {
    Scene {
        scene: &'a Scene,
        samples: &'a BTreeMap<NodeId, AnimationSample>,
    },
    Precomp {
        definition: &'a PrecompDefinition,
        samples: &'a BTreeMap<NodeId, AnimationSample>,
    },
}

impl<'a> NodeGraph<'a> {
    fn node(self, id: &NodeId) -> Option<&'a Node> {
        match self {
            Self::Scene { scene, .. } => scene.node(id),
            Self::Precomp { definition, .. } => definition.node(id),
        }
    }

    fn children(self, id: &NodeId) -> &'a [NodeId] {
        match self {
            Self::Scene { scene, .. } => scene.children(id).unwrap_or(&[]),
            Self::Precomp { definition, .. } => definition.children(id).unwrap_or(&[]),
        }
    }

    fn sample(self, id: &NodeId) -> Option<&'a AnimationSample> {
        match self {
            Self::Scene { samples, .. } | Self::Precomp { samples, .. } => samples.get(id),
        }
    }

    fn canvas_size(self) -> (f32, f32) {
        match self {
            Self::Scene { scene, .. } => (scene.width(), scene.height()),
            Self::Precomp { definition, .. } => (definition.width, definition.height),
        }
    }

    fn is_precomp(self) -> bool {
        matches!(self, Self::Precomp { .. })
    }
}

struct CachedTextRaster {
    content: String,
    style: ninocut_scene::TextStyle,
    box_size: Option<TextBoxSize>,
    intrinsic: Rect,
    paintable: bool,
    frame: std::sync::Arc<Frame>,
    warnings: Vec<TextWarning>,
}

#[allow(clippy::too_many_arguments)]
fn visit(
    scene: &Scene,
    assets: &AssetMap,
    graph: &NodeGraph<'_>,
    node_id: &NodeId,
    display_id: &NodeId,
    parent_affine: Affine,
    parent_opacity: f32,
    parent_visible: bool,
    time: Time,
    center_time: Time,
    text_renderer: &Mutex<TextRenderer>,
    html_cache: &Mutex<HtmlCache>,
    html_states: &HtmlStates,
    gpu3d: &Mutex<Option<ninocut_3d::GpuSceneRenderer>>,
    use_gpu_3d: bool,
    scope_start: usize,
    display: &mut DisplayList,
    warnings: &mut Vec<RenderWarning>,
    mut text_raster_cache: Option<&mut Vec<CachedTextRaster>>,
) -> EngineResult<()> {
    let Some(source) = graph.node(node_id) else {
        return Ok(());
    };
    let mut node = source.clone();
    if let Some(sample) = graph.sample(node_id) {
        apply_animation_sample(&mut node, sample);
    }
    let material = node.material.clone();
    let masks = node.masks.clone();
    let animated_effects = node.effects.clone();
    let plugin_effects = layer_plugin_effects(&node);
    let id = display_id;

    let effective_visible = parent_visible && node.visible;
    let effective_opacity =
        (parent_opacity * node.opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    if !effective_visible || effective_opacity <= 0.0 {
        return Ok(());
    }
    // Adjustment layers apply their own opacity to the adjusted lower
    // backdrop; parent opacity is already baked into the lower sibling layers.
    let own_opacity = if node.opacity.is_finite() {
        node.opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if own_opacity <= 0.0 {
        return Ok(());
    }

    let layer_matte = node
        .track_matte
        .as_ref()
        .map(|track_matte| -> EngineResult<LayerMatte> {
            let target_width = display.target.width;
            let target_height = display.target.height;
            let frame_index = display.frame_index;
            let mut matte_display = DisplayList::new(target_width, target_height)
                .with_frame_index(frame_index);
            let mut matte_warnings = Vec::new();
            let matte_display_id = if graph.is_precomp() {
                scope_node_id(id, &track_matte.layer)
            } else {
                track_matte.layer.clone()
            };
            let matte_scope_start = matte_display.layers.len();
            visit(
                scene,
                assets,
                graph,
                &track_matte.layer,
                &matte_display_id,
                parent_affine,
                1.0,
                true,
                time,
                center_time,
                text_renderer,
                html_cache,
                html_states,
                gpu3d,
                use_gpu_3d,
                matte_scope_start,
                &mut matte_display,
                &mut matte_warnings,
                text_raster_cache.as_deref_mut(),
            )?;
            Ok(LayerMatte::new(
                render_matte_mode(track_matte.mode),
                matte_display.layers,
            ))
        })
        .transpose()?;



    let cached_text_index = match (&node.kind, text_raster_cache.as_deref()) {
        (
            NodeKind::Text {
                content,
                style,
                box_size,
            },
            Some(cache),
        ) => cache.iter().position(|entry| {
            entry.content == *content && entry.style == *style && entry.box_size == *box_size
        }),
        _ => None,
    };
    let mut prepared_text: Option<MeasuredSceneText> = None;
    let local_bounds = if matches!(&node.kind, NodeKind::Text { .. }) {
        if let (Some(index), Some(cache)) = (cached_text_index, text_raster_cache.as_deref()) {
            local_bounds_with_intrinsic(&node, cache[index].intrinsic)
        } else {
            let mut text = lock_text(text_renderer);
            match measure_scene_text(&node, &mut text) {
                Ok(measured) => {
                    let bounds = measured.local_bounds;
                    prepared_text = Some(measured);
                    bounds
                }
                Err(error) => {
                    warning(
                        warnings,
                        id,
                        "text_error",
                        &format!("text layout failed: {error}"),
                    );
                    node.local_bounds()
                }
            }
        }
    } else {
        match &node.kind {
            NodeKind::Precomp { precomp, .. } => match scene.precomp(precomp) {
                Some(definition) => node.local_bounds_for_intrinsic(Rect::new(
                    0.0,
                    0.0,
                    definition.width,
                    definition.height,
                )),
                None => node.local_bounds(),
            },
            _ => node.local_bounds(),
        }
    };
    let content_width = local_bounds.width;
    let content_height = local_bounds.height;
    let local_affine = local_affine_for_node(&node, local_bounds);
    let world = parent_affine.compose(local_affine);
    let layer_masks = build_layer_masks(&masks, &world);
    if node.adjustment {
        // Validation restricts adjustment layers to childless group nodes.
        // Wrap every layer accumulated below this sibling in the same
        // composition scope; an empty backdrop is a no-op. Later siblings
        // paint on top of the adjusted group, and later adjustments wrap it
        // again in paint order.
        if display.layers.len() <= scope_start {
            return Ok(());
        }
        warn_unsupported_stroke(&material, id, warnings);
        let effects = layer_effects(&animated_effects, id, warnings);
        let inner = display.layers.split_off(scope_start);
        display.push(
            Layer::group(id.clone(), inner)
                .with_opacity(own_opacity)
                .with_blend(node.blend_mode)
                .with_effects(effects)
                .with_plugin_effects(plugin_effects)
                .with_masks(layer_masks),
        );
        return Ok(());
    }
    let has_children = !graph.children(node_id).is_empty();
    let is_precomp = matches!(&node.kind, NodeKind::Precomp { .. });
    let wrapper_plugin_effects = if has_children
        && matches!(&node.kind, NodeKind::Group | NodeKind::Html { .. })
    {
        plugin_effects.clone()
    } else {
        Vec::new()
    };
    let subtree_matte = has_children && layer_matte.is_some();
    let direct_matte = if has_children {
        None
    } else {
        layer_matte.clone()
    };
    // Any non-precomp node with children composites its own content and its
    // children as one isolated group so that the node's opacity, blend mode,
    // masks, plugin effects, and track matte apply once to the flattened
    // subtree. Precomp keeps its own definition isolation group and only wraps
    // a subtree matte (the historical behavior for precomp instances with
    // children).
    let wrap_subtree = has_children && (!is_precomp || subtree_matte);
    let content_opacity = if wrap_subtree && !is_precomp {
        1.0
    } else {
        effective_opacity
    };
    let content_blend = if wrap_subtree && !is_precomp {
        BlendMode::Normal
    } else {
        node.blend_mode
    };
    let child_parent_opacity = if wrap_subtree && !is_precomp {
        1.0
    } else {
        effective_opacity
    };
    let node_masks: &[LayerMask] = if wrap_subtree { &[] } else { &layer_masks };
    let mask_start = wrap_subtree.then(|| display.layers.len());

    match &node.kind {
        NodeKind::Group => {
            warn_unsupported_stroke(&material, id, warnings);
            warn_container_effects(&animated_effects, id, warnings);
        }
        NodeKind::Precomp {
            precomp,
            time_offset,
            time_scale,
            time_remap,
        } => {
            if let Some(definition) = scene.precomp(precomp) {
                let child_time =
                    precomp_local_time(time, *time_offset, *time_scale, time_remap.as_ref())
                        .ok_or_else(|| {
                            EngineError::invalid(format!(
                                "precomp instance `{id}` time mapping overflowed or has invalid denominators"
                            ))
                        })?;
                let child_center_time = if center_time == time {
                    child_time
                } else {
                    precomp_local_time(
                        center_time,
                        *time_offset,
                        *time_scale,
                        time_remap.as_ref(),
                    )
                    .unwrap_or(child_time)
                };
                let content_affine = world.compose(Affine {
                    m11: 1.0,
                    m12: 0.0,
                    m21: 0.0,
                    m22: 1.0,
                    tx: local_bounds.x,
                    ty: local_bounds.y,
                });
                let start = display.layers.len();
                if definition.background.a > 0.0
                    && definition.width > 0.0
                    && definition.height > 0.0
                {
                    display.push(
                        Layer::rounded(
                            id.clone(),
                            Rect::new(0.0, 0.0, definition.width, definition.height),
                            definition.background,
                            0.0,
                        )
                        .with_affine(content_affine),
                    );
                }
                let definition_samples = if definition.animations.is_empty() {
                    BTreeMap::new()
                } else {
                    evaluate_precomp_samples_at(definition, child_time, child_center_time)?
                };
                let child_graph = NodeGraph::Precomp {
                    definition,
                    samples: &definition_samples,
                };
                let precomp_root_scope_start = display.layers.len();
                for root in definition.roots() {
                    let root_display = scope_node_id(id, root);
                    visit(
                        scene,
                        assets,
                        &child_graph,
                        root,
                        &root_display,
                        content_affine,
                        1.0,
                        true,
                        child_time,
                        child_center_time,
                        text_renderer,
                        html_cache,
                        html_states,
                        gpu3d,
                        use_gpu_3d,
                        precomp_root_scope_start,
                        display,
                        warnings,
                        text_raster_cache.as_deref_mut(),
                    )?;
                }
                if display.layers.len() > start {
                    if content_affine.m12.abs() > 1.0e-4 || content_affine.m21.abs() > 1.0e-4 {
                        warning(
                            warnings,
                            id,
                            "clip_approximated",
                            "precomp isolation clip is axis-aligned and approximate for rotated instances",
                        );
                    }
                    let effects = layer_effects(&animated_effects, id, warnings);
                    let inner = display.layers.split_off(start);
                    let mut group = Layer::group(id.clone(), inner)
                        .with_opacity(effective_opacity)
                        .with_blend(node.blend_mode)
                        .with_clip(world.transform_rect(local_bounds))
                        .with_effects(effects)
                        .with_plugin_effects(plugin_effects.clone())
                        .with_masks(node_masks.to_vec());
                    if let Some(matte) = if has_children { None } else { layer_matte.clone() } {
                        group = group.with_matte(matte);
                    }
                    display.push(group);
                }
            } else {
                warning(
                    warnings,
                    id,
                    "missing_precomp",
                    &format!("precomposition `{precomp}` is missing; instance was not painted"),
                );
            }
        }
        NodeKind::Rect { corner_radii, .. } => {
            let radius = uniform_radius(*corner_radii, id, warnings);
            let effects = layer_effects(&animated_effects, id, warnings);
            push_shape(
                display,
                id,
                local_bounds,
                world,
                content_opacity,
                content_blend,
                &material,
                StrokeShape::RoundedRect { radius },
                effects,
                plugin_effects.clone(),
                node_masks,
                direct_matte.clone(),
                warnings,
            );
        }
        NodeKind::Ellipse { .. } => {
            let effects = layer_effects(&animated_effects, id, warnings);
            push_shape(
                display,
                id,
                local_bounds,
                world,
                content_opacity,
                content_blend,
                &material,
                StrokeShape::Ellipse,
                effects,
                plugin_effects.clone(),
                node_masks,
                direct_matte.clone(),
                warnings,
            );
        }
        NodeKind::Path {
            commands,
            closed,
            fill_rule,
        } => {
            let effects = layer_effects(&animated_effects, id, warnings);
            let flattened = flatten_path(commands, *closed);
            let intrinsic = node.intrinsic_bounds();
            let shift_x = local_bounds.x - intrinsic.x;
            let shift_y = local_bounds.y - intrinsic.y;
            let contours: Vec<RenderPathContour> = flattened
                .contours
                .iter()
                .map(|contour| RenderPathContour {
                    points: contour
                        .points
                        .iter()
                        .map(|point| {
                            ninocut_core::Vec2::new(point.x + shift_x, point.y + shift_y)
                        })
                        .collect(),
                    closed: contour.closed,
                })
                .collect();
            let render_shape = RenderPathShape {
                contours,
                fill_rule: match fill_rule {
                    PathFillRule::NonZero => RenderFillRule::NonZero,
                    PathFillRule::EvenOdd => RenderFillRule::EvenOdd,
                },
            };
            let mut layers = Vec::new();
            if let Some(gradient) = &material.fill_gradient {
                layers.push(Layer::path_fill(
                    id.clone(),
                    local_bounds,
                    render_shape.clone(),
                    RenderPaint::Gradient(scene_gradient_to_render(gradient)),
                ));
            } else if let Some(fill) = material.fill {
                layers.push(Layer::path_fill(
                    id.clone(),
                    local_bounds,
                    render_shape.clone(),
                    RenderPaint::Solid(fill),
                ));
            }
            if let Some(stroke) = &material.stroke_gradient {
                if stroke.width.is_finite() && stroke.width > 0.0 {
                    layers.push(Layer::path_stroke(
                        id.clone(),
                        local_bounds,
                        render_shape.clone(),
                        stroke.width,
                        RenderPaint::Gradient(scene_gradient_to_render(&stroke.gradient)),
                    ));
                }
            } else if let Some(stroke) = material.stroke {
                if stroke.width.is_finite() && stroke.width > 0.0 && stroke.color.a > 0.0 {
                    layers.push(Layer::path_stroke(
                        id.clone(),
                        local_bounds,
                        render_shape.clone(),
                        stroke.width,
                        RenderPaint::Solid(stroke.color),
                    ));
                }
            }
            if layers.is_empty() {
                warning(
                    warnings,
                    id,
                    "no_fill",
                    "path has no fill or stroke material",
                );
            } else {
                push_layers(
                    display,
                    id,
                    world,
                    content_opacity,
                    content_blend,
                    effects,
                    plugin_effects.clone(),
                    node_masks,
                    direct_matte.clone(),
                    layers,
                );
            }
        }
        NodeKind::Image {
            asset,
            fit,
            corner_radii,
            ..
        } => match assets.image_at(asset, time) {
            Some(image) => {
                warn_unsupported_stroke(&material, id, warnings);
                let layer_bounds = fitted_bounds(local_bounds, image.width(), image.height(), *fit);
                let rounded = !corner_radii.is_zero();
                // Native rounded corners and non-fill fit crops clip the image
                // in node-local coordinates, so the clip follows arbitrary
                // affine rotations/scales exactly on CPU and GPU instead of an
                // axis-aligned target-space approximation. Non-fill fit crops
                // use a plain rect clip (zero radii) to the node box.
                let clipped = rounded || *fit != ImageFit::Fill;
                let layer = if clipped {
                    Layer::rounded_image(
                        id.clone(),
                        layer_bounds,
                        std::sync::Arc::clone(image),
                        RoundedRectClip {
                            bounds: local_bounds,
                            corner_radii: if rounded {
                                RenderCornerRadii {
                                    top_left: corner_radii.top_left,
                                    top_right: corner_radii.top_right,
                                    bottom_right: corner_radii.bottom_right,
                                    bottom_left: corner_radii.bottom_left,
                                }
                            } else {
                                RenderCornerRadii::uniform(0.0)
                            },
                        },
                    )
                } else {
                    Layer::image(id.clone(), layer_bounds, std::sync::Arc::clone(image))
                };
                let effects = layer_effects(&animated_effects, id, warnings);
                push_layers(
                    display,
                    id,
                    world,
                    content_opacity,
                    content_blend,
                    effects,
                    plugin_effects.clone(),
                    node_masks,
                    direct_matte.clone(),
                    vec![layer],
                );
            }
            None => warning(
                warnings,
                id,
                "missing_asset",
                "image asset is not available in the asset map",
            ),
        },
        NodeKind::Text {
            content,
            style,
            box_size,
        } => {
            warn_unsupported_stroke_on_text(&material, id, warnings);
            if let Some(index) = cached_text_index {
                if let Some(cache) = text_raster_cache.as_deref() {
                    let entry = &cache[index];
                    if entry.paintable && local_bounds.width > 0.0 && local_bounds.height > 0.0 {
                        push_text_warnings(warnings, id, &entry.warnings);
                        let frame = std::sync::Arc::clone(&entry.frame);
                        let layer = Layer::image(id.clone(), local_bounds, frame);
                        let effects = layer_effects(&animated_effects, id, warnings);
                        push_layers(
                            display,
                            id,
                            world,
                            content_opacity,
                            content_blend,
                            effects,
                            plugin_effects.clone(),
                            node_masks,
                            direct_matte.clone(),
                            vec![layer],
                        );
                    }
                }
            } else if let Some(measured) = prepared_text {
                if measured.paintable
                    && local_bounds.width > 0.0
                    && local_bounds.height > 0.0
                {
                    let MeasuredSceneText {
                        metrics,
                        local_bounds: _,
                        canvas_width,
                        canvas_height,
                        paintable,
                        style: text_style,
                        prepared,
                    } = measured;
                    let mut text = lock_text(text_renderer);
                    match text.render_prepared(
                        prepared,
                        &text_style,
                        canvas_width,
                        canvas_height,
                    ) {
                        Ok(rendered) => {
                            let rendered_warnings = rendered.warnings().to_vec();
                            push_text_warnings(warnings, id, &rendered_warnings);
                            let frame = std::sync::Arc::new(rendered.frame);
                            if let Some(cache) = text_raster_cache.as_deref_mut() {
                                cache.push(CachedTextRaster {
                                    content: content.clone(),
                                    style: style.clone(),
                                    box_size: *box_size,
                                    intrinsic: Rect::new(
                                        0.0,
                                        0.0,
                                        metrics.width,
                                        metrics.height,
                                    ),
                                    paintable,
                                    frame: std::sync::Arc::clone(&frame),
                                    warnings: rendered_warnings,
                                });
                            }
                            let layer = Layer::image(id.clone(), local_bounds, frame);
                            let effects = layer_effects(&animated_effects, id, warnings);
                            push_layers(
                                display,
                                id,
                                world,
                                content_opacity,
                                content_blend,
                                effects,
                                plugin_effects.clone(),
                                node_masks,
                                direct_matte.clone(),
                                vec![layer],
                            );
                        }
                        Err(error) => warning(
                            warnings,
                            id,
                            "text_error",
                            &format!("text rasterization failed: {error}"),
                        ),
                    }
                }
            }
        }
        NodeKind::Video { asset, .. } => {
            warn_unsupported_stroke(&material, id, warnings);
            // Video nodes carry no fit field, so they follow the same default
            // as image nodes: cover the node box and clip to it. The CLI
            // decodes the source frame for the playhead into the asset map
            // before rendering; the engine itself never touches media files.
            let fit = ImageFit::Cover;
            match assets.video_frame(asset) {
                Some(frame) => {
                    let layer_bounds =
                        fitted_bounds(local_bounds, frame.width(), frame.height(), fit);
                    // Cover-fit video is clipped to the node box in node-local
                    // coordinates, matching the exact rotation/scale-aware
                    // rounded-image clip path with zero radii.
                    let layer = Layer::rounded_image(
                        id.clone(),
                        layer_bounds,
                        std::sync::Arc::clone(frame),
                        RoundedRectClip {
                            bounds: local_bounds,
                            corner_radii: RenderCornerRadii::uniform(0.0),
                        },
                    );
                    let effects = layer_effects(&animated_effects, id, warnings);
                    push_layers(
                        display,
                        id,
                        world,
                        content_opacity,
                        content_blend,
                        effects,
                        plugin_effects.clone(),
                        node_masks,
                        direct_matte.clone(),
                        vec![layer],
                    );
                }
                None => warning(
                    warnings,
                    id,
                    "missing_video_asset",
                    "video frame is not available in the asset map; decode the current source frame before rendering",
                ),
            }
        }
        NodeKind::Html { markup, .. } => {
            warn_unsupported_stroke(&material, id, warnings);
            if !has_children {
                let effects = layer_effects(&animated_effects, id, warnings);
                let start = display.layers.len();
                // Paint the static HTML document at full opacity so effects,
                // masks, matte, opacity, and blend mode apply once to the
                // flattened HTML result through the outer group.
                html_bridge::append_html(
                    id,
                    markup,
                    html_states.get(id),
                    local_bounds,
                    world,
                    1.0,
                    html_cache,
                    text_renderer,
                    display,
                    warnings,
                );
                if display.layers.len() > start {
                    let inner = display.layers.split_off(start);
                    let mut group = Layer::group(id.clone(), inner)
                        .with_opacity(effective_opacity)
                        .with_blend(node.blend_mode)
                        .with_effects(effects)
                        .with_plugin_effects(plugin_effects.clone())
                        .with_masks(node_masks.to_vec());
                    if let Some(matte) = direct_matte.clone() {
                        group = group.with_matte(matte);
                    }
                    display.push(group);
                }
            } else {
                warn_container_effects(&animated_effects, id, warnings);
            }
        }
        NodeKind::Mesh3D { asset, size } => match assets.model(asset) {
            Some(model) => {
                warn_unsupported_stroke(&material, id, warnings);
                let (canvas_width, canvas_height) = graph.canvas_size();
                let (render_width, render_height, render_bounds) = if size.is_some()
                    && content_width > 0.0
                    && content_height > 0.0
                {
                    (
                        content_width.round().max(1.0) as u32,
                        content_height.round().max(1.0) as u32,
                        local_bounds,
                    )
                } else {
                    (
                        canvas_width.round().max(1.0) as u32,
                        canvas_height.round().max(1.0) as u32,
                        Rect::new(0.0, 0.0, canvas_width, canvas_height),
                    )
                };
                let camera_node = model.nodes.iter().position(|node| node.camera.is_some());
                let camera = camera_node
                    .and_then(|node| ninocut_3d::ViewCamera::from_scene(model, node).ok())
                    .or_else(|| {
                        ninocut_3d::ViewCamera::perspective(
                            ninocut_3d::Vec3::new(0.0, 0.0, 3.0),
                            ninocut_3d::Vec3::ZERO,
                            ninocut_3d::Vec3::new(0.0, 1.0, 0.0),
                            std::f32::consts::FRAC_PI_3,
                            0.1,
                            100.0,
                        )
                        .ok()
                    });
                match camera {
                    Some(camera) => {
                        let options = ninocut_3d::RenderOptions::new(render_width, render_height)
                            .with_background(Color::TRANSPARENT);
                        let playback = (!model.animations.is_empty()).then(|| {
                            ninocut_3d::AnimationPlayback::new(0, time).with_looping(true)
                        });
                        let rendered = if use_gpu_3d {
                            let mut slot = lock_gpu3d(gpu3d);
                            if slot.is_none() {
                                match ninocut_3d::GpuSceneRenderer::new() {
                                    Ok(gpu) => *slot = Some(gpu),
                                    Err(error) => warning(
                                        warnings,
                                        id,
                                        "gpu_3d_unavailable",
                                        &format!("GPU 3D renderer unavailable: {error}"),
                                    ),
                                }
                            }
                            match slot.as_ref() {
                                Some(gpu) => match gpu.render(
                                    model,
                                    &camera,
                                    &options,
                                    playback.as_ref(),
                                ) {
                                    Ok(output) => Ok(output),
                                    Err(error) => {
                                        warning(
                                            warnings,
                                            id,
                                            "gpu_3d_fallback",
                                            &format!("GPU 3D render failed; using CPU: {error}"),
                                        );
                                        ninocut_3d::render_animated_scene(
                                            model,
                                            &camera,
                                            &options,
                                            playback.as_ref(),
                                        )
                                    }
                                },
                                None => ninocut_3d::render_animated_scene(
                                    model,
                                    &camera,
                                    &options,
                                    playback.as_ref(),
                                ),
                            }
                        } else {
                            ninocut_3d::render_animated_scene(
                                model,
                                &camera,
                                &options,
                                playback.as_ref(),
                            )
                        };
                        match rendered {
                            Ok(output) => {
                                let report_warnings = output.report.warnings.clone();
                                let layer = Layer::image(
                                    id.clone(),
                                    render_bounds,
                                    std::sync::Arc::new(output.into_frame()),
                                );
                                for item in report_warnings {
                                    push_render_warning_dedup(
                                        warnings,
                                        id,
                                        &item.code,
                                        &item.message,
                                    );
                                }
                                let effects = layer_effects(&animated_effects, id, warnings);
                                push_layers(
                                    display,
                                    id,
                                    world,
                                    content_opacity,
                                    content_blend,
                                    effects,
                                    plugin_effects.clone(),
                                    node_masks,
                                    direct_matte.clone(),
                                    vec![layer],
                                );
                            }
                            Err(error) => warning(
                                warnings,
                                id,
                                "3d_render_error",
                                &format!("3D render failed: {error}"),
                            ),
                        }
                    }
                    None => warning(
                        warnings,
                        id,
                        "3d_camera_error",
                        "3D asset has no usable camera and the fallback failed",
                    ),
                }
            }
            None => warning(
                warnings,
                id,
                "missing_3d_asset",
                "3D model asset is not available in the asset map",
            ),
        },
    }

    let child_scope_start = display.layers.len();
    for child in graph.children(node_id) {
        let child_display = if graph.is_precomp() {
            scope_node_id(id, child)
        } else {
            child.clone()
        };
        visit(
            scene,
            assets,
            graph,
            child,
            &child_display,
            world,
            child_parent_opacity,
            effective_visible,
            time,
            center_time,
            text_renderer,
            html_cache,
            html_states,
            gpu3d,
            use_gpu_3d,
            child_scope_start,
            display,
            warnings,
            text_raster_cache.as_deref_mut(),
        )?;
    }

    if let Some(start) = mask_start {
        if display.layers.len() > start {
            let inner = display.layers.split_off(start);
            let mut group = if is_precomp {
                Layer::group(id.clone(), inner)
                    .with_opacity(1.0)
                    .with_plugin_effects(wrapper_plugin_effects)
                    .with_masks(layer_masks)
            } else {
                Layer::group(id.clone(), inner)
                    .with_opacity(effective_opacity)
                    .with_blend(node.blend_mode)
                    .with_plugin_effects(wrapper_plugin_effects)
                    .with_masks(layer_masks)
            };
            if let Some(matte) = layer_matte {
                group = group.with_matte(matte);
            }
            display.push(group);
        }
    }
    Ok(())
}

fn render_matte_mode(mode: TrackMatteMode) -> RenderMatteMode {
    match mode {
        TrackMatteMode::Alpha => RenderMatteMode::Alpha,
        TrackMatteMode::Luma => RenderMatteMode::Luma,
        TrackMatteMode::AlphaInverted => RenderMatteMode::AlphaInverted,
        TrackMatteMode::LumaInverted => RenderMatteMode::LumaInverted,
    }
}

fn render_affine_is_finite(affine: &Affine) -> bool {
    affine.m11.is_finite()
        && affine.m12.is_finite()
        && affine.m21.is_finite()
        && affine.m22.is_finite()
        && affine.tx.is_finite()
        && affine.ty.is_finite()
}

fn build_layer_masks(masks: &[Mask], world: &Affine) -> Vec<LayerMask> {
    let mut result = Vec::new();
    for mask in masks {
        if !mask.enabled {
            continue;
        }
        let shape_affine = Affine::from_transform(mask.shape.bounds(), mask.transform);
        let affine = (*world).compose(shape_affine);
        if !render_affine_is_finite(&affine) {
            continue;
        }
        let shape = match &mask.shape {
            ninocut_scene::MaskShape::Rect {
                x,
                y,
                width,
                height,
                corner_radius,
            } => RenderMaskShape::Rect {
                x: *x,
                y: *y,
                width: *width,
                height: *height,
                corner_radius: *corner_radius,
            },
            ninocut_scene::MaskShape::Ellipse { center, radii } => {
                RenderMaskShape::Ellipse {
                    center: *center,
                    radii: *radii,
                }
            }
            ninocut_scene::MaskShape::Polygon { points } => {
                RenderMaskShape::Polygon {
                    points: points.clone(),
                }
            }
        };
        result.push(LayerMask {
            shape,
            affine,
            feather: mask.feather,
            invert: mask.invert,
            opacity: mask.opacity,
            mode: match mask.mode {
                MaskMode::Add => MaskCombine::Add,
                MaskMode::Subtract => MaskCombine::Subtract,
                MaskMode::Intersect => MaskCombine::Intersect,
            },
        });
    }
    result
}

fn scene_gradient_to_render(gradient: &SceneGradient) -> RenderGradient {
    let geometry = match gradient.kind {
        SceneGradientKind::Linear { angle_deg } => GradientGeometry::Linear { angle_deg },
        SceneGradientKind::Radial { shape, center } => GradientGeometry::Radial {
            shape: match shape {
                SceneRadialShape::Circle => RenderRadialShape::Circle,
                SceneRadialShape::Ellipse => RenderRadialShape::Ellipse,
            },
            center,
        },
    };
    let stops = gradient
        .stops
        .iter()
        .map(|stop| RenderGradientStop {
            color: stop.color,
            position: stop.position,
        })
        .collect();
    RenderGradient::new(geometry, stops)
}

fn sanitize_animated_color(color: Color) -> Color {
    if color.r.is_finite() && color.g.is_finite() && color.b.is_finite() && color.a.is_finite() {
        Color::new(
            color.r.clamp(0.0, 1.0),
            color.g.clamp(0.0, 1.0),
            color.b.clamp(0.0, 1.0),
            color.a.clamp(0.0, 1.0),
        )
    } else {
        Color::TRANSPARENT
    }
}

/// Apply one sampled animation to a node clone in place.
///
/// This is the deterministic evaluation shared by rendering and HTML frame
/// export. It applies transform/opacity/visibility, material and mask generic
/// channels, the M23 typed paths (`style.color`, `style.font_size`,
/// `style.letter_spacing`, `size`, `corner_radius`, `stroke.width`,
/// `stroke.color`), and node plugin effect parameters addressed by
/// `plugin_effect.<index>.<param>` generic channels. Scalar, bool, color,
/// vec2, vec3, and vec4 plugin parameters are animatable; complex parameters
/// (curve, gradient, lut, matrix, path) and enum option names remain static.
/// Values are sanitized/clamped so animated nodes stay valid for layout and
/// rendering.
pub fn apply_animation_sample(node: &mut Node, sample: &AnimationSample) {
    if let Some(AnimValue::Transform { value }) = sample.get(&PropertyPath::Transform) {
        node.transform = *value;
    }
    if let Some(AnimValue::Vec3 { value }) = sample.get(&PropertyPath::Position) {
        node.transform.position = *value;
    }
    if let Some(AnimValue::Vec3 { value }) = sample.get(&PropertyPath::Rotation) {
        node.transform.rotation = *value;
    }
    if let Some(AnimValue::Vec3 { value }) = sample.get(&PropertyPath::Scale) {
        node.transform.scale = *value;
    }
    if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::Opacity) {
        node.opacity = *value;
    }
    if let Some(AnimValue::Bool { value }) = sample.get(&PropertyPath::Visible) {
        node.visible = *value;
    }
    if let Some(AnimValue::Color { value }) = sample.get(&PropertyPath::FillColor) {
        let color = sanitize_animated_color(*value);
        if node.material.fill_gradient.is_none() {
            node.material.fill = Some(color);
        }
        if let NodeKind::Text { style, .. } = &mut node.kind {
            style.color = color;
        }
    }
    if let Some(AnimValue::Color { value }) = sample.get(&PropertyPath::StyleColor) {
        let color = sanitize_animated_color(*value);
        if let NodeKind::Text { style, .. } = &mut node.kind {
            style.color = color;
        }
    }
    if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::FontSize) {
        if value.is_finite() {
            if let NodeKind::Text { style, .. } = &mut node.kind {
                style.font_size = value.clamp(0.01, MAX_FONT_SIZE);
            }
        }
    }
    if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::LetterSpacing) {
        if value.is_finite() {
            if let NodeKind::Text { style, .. } = &mut node.kind {
                style.letter_spacing = *value;
            }
        }
    }
    if let Some(AnimValue::Vec2 { value }) = sample.get(&PropertyPath::Size) {
        if value.x.is_finite() && value.y.is_finite() {
            apply_node_size(node, Vec2::new(value.x.max(0.0), value.y.max(0.0)));
        }
    }
    if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::CornerRadius) {
        if value.is_finite() {
            match &mut node.kind {
                NodeKind::Rect { corner_radii, .. }
                | NodeKind::Image { corner_radii, .. } => {
                    *corner_radii = CornerRadii::uniform(value.max(0.0));
                }
                _ => {}
            }
        }
    }
    if let Some(AnimValue::Scalar { value }) = sample.get(&PropertyPath::StrokeWidth) {
        apply_stroke_width_value(&mut node.material, *value);
    }
    if let Some(AnimValue::Color { value }) = sample.get(&PropertyPath::StrokeColor) {
        apply_stroke_color_value(&mut node.material, sanitize_animated_color(*value));
    }
    for (path, value) in sample.iter() {
        match path {
            PropertyPath::GenericScalar(name) => {
                if let AnimValue::Scalar { value } = value {
                    if apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Scalar(*value),
                        &mut node.plugin_effects,
                    ) {
                        continue;
                    }
                    if name.as_str() == "stroke.width" || name.as_str() == "stroke_width" {
                        apply_stroke_width_value(&mut node.material, *value);
                    } else {
                        apply_generic_scalar(
                            name,
                            *value,
                            &mut node.material,
                            &mut node.masks,
                            &mut node.effects,
                        );
                    }
                }
            }
            PropertyPath::GenericColor(name) => {
                if let AnimValue::Color { value } = value {
                    if apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Color(*value),
                        &mut node.plugin_effects,
                    ) {
                        continue;
                    }
                    let color = sanitize_animated_color(*value);
                    if name.as_str() == "stroke.color" {
                        apply_stroke_color_value(&mut node.material, color);
                    } else if name.as_str() == "style.color" {
                        if let NodeKind::Text { style, .. } = &mut node.kind {
                            style.color = color;
                        }
                    } else {
                        apply_generic_color(name, color, &mut node.material, &mut node.effects);
                    }
                }
            }
            PropertyPath::GenericBool(name) => {
                if let AnimValue::Bool { value } = value {
                    if apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Bool(*value),
                        &mut node.plugin_effects,
                    ) {
                        continue;
                    }
                    apply_generic_bool(name, *value, &mut node.masks);
                }
            }
            PropertyPath::GenericVec2(name) => {
                if let AnimValue::Vec2 { value } = value {
                    apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Vec2(*value),
                        &mut node.plugin_effects,
                    );
                }
            }
            PropertyPath::GenericVec3(name) => {
                if let AnimValue::Vec3 { value } = value {
                    apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Vec3(*value),
                        &mut node.plugin_effects,
                    );
                }
            }
            PropertyPath::GenericVec4(name) => {
                if let AnimValue::Vec4 { value } = value {
                    apply_plugin_effect_channel(
                        name,
                        PluginEffectAnimValue::Vec4(*value),
                        &mut node.plugin_effects,
                    );
                }
            }
            PropertyPath::GenericTransform(name) => {
                if let AnimValue::Transform { value } = value {
                    if let Some(mask_id) = name
                        .strip_prefix("mask.")
                        .and_then(|rest| rest.strip_suffix(".transform"))
                    {
                        if let Some(mask) =
                            node.masks.iter_mut().find(|mask| mask.id.as_str() == mask_id)
                        {
                            mask.transform = *value;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

enum PluginEffectAnimValue {
    Scalar(f32),
    Bool(bool),
    Color(Color),
    Vec2(Vec2),
    Vec3(ninocut_core::Vec3),
    Vec4(Vec4),
}

fn valid_plugin_effect_param(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn plugin_effect_scalar_json(value: f32) -> Option<serde_json::Value> {
    if !value.is_finite() {
        return None;
    }
    let number = f64::from(value);
    if number.fract() == 0.0 && number >= i64::MIN as f64 && number <= i64::MAX as f64 {
        Some(serde_json::Value::Number(serde_json::Number::from(
            number as i64,
        )))
    } else {
        serde_json::Number::from_f64(number).map(serde_json::Value::Number)
    }
}

fn plugin_effect_param_json(value: PluginEffectAnimValue) -> Option<serde_json::Value> {
    match value {
        PluginEffectAnimValue::Scalar(value) => plugin_effect_scalar_json(value),
        PluginEffectAnimValue::Bool(value) => Some(serde_json::Value::Bool(value)),
        PluginEffectAnimValue::Color(color)
            if color.r.is_finite()
                && color.g.is_finite()
                && color.b.is_finite()
                && color.a.is_finite() =>
        {
            Some(serde_json::json!([
                f64::from(color.r.clamp(0.0, 1.0)),
                f64::from(color.g.clamp(0.0, 1.0)),
                f64::from(color.b.clamp(0.0, 1.0)),
                f64::from(color.a.clamp(0.0, 1.0)),
            ]))
        }
        PluginEffectAnimValue::Vec2(value) if value.x.is_finite() && value.y.is_finite() => {
            Some(serde_json::json!([f64::from(value.x), f64::from(value.y)]))
        }
        PluginEffectAnimValue::Vec3(value)
            if value.x.is_finite() && value.y.is_finite() && value.z.is_finite() =>
        {
            Some(serde_json::json!([
                f64::from(value.x),
                f64::from(value.y),
                f64::from(value.z),
            ]))
        }
        PluginEffectAnimValue::Vec4(value)
            if value.x.is_finite()
                && value.y.is_finite()
                && value.z.is_finite()
                && value.w.is_finite() =>
        {
            Some(serde_json::json!([
                f64::from(value.x),
                f64::from(value.y),
                f64::from(value.z),
                f64::from(value.w),
            ]))
        }
        _ => None,
    }
}

/// Apply a `plugin_effect.<index>.<param>` channel to a node plugin effect
/// parameter. Returns `false` only when the channel name is not in the plugin
/// effect namespace, allowing existing generic handlers to run.
fn apply_plugin_effect_channel(
    name: &str,
    value: PluginEffectAnimValue,
    effects: &mut [PluginEffect],
) -> bool {
    let Some(rest) = name.strip_prefix("plugin_effect.") else {
        return false;
    };
    let Some((index, param)) = rest.split_once('.') else {
        return true;
    };
    let Ok(index) = index.parse::<usize>() else {
        return true;
    };
    if !valid_plugin_effect_param(param) {
        return true;
    }
    let Some(effect) = effects.get_mut(index) else {
        return true;
    };
    let Some(object) = effect.params.as_object_mut() else {
        return true;
    };
    let Some(slot) = object.get_mut(param) else {
        return true;
    };
    if let Some(encoded) = plugin_effect_param_json(value) {
        *slot = encoded;
    }
    true
}

fn apply_node_size(node: &mut Node, size: Vec2) {
    match &mut node.kind {
        NodeKind::Rect { size: current, .. }
        | NodeKind::Image { size: current, .. }
        | NodeKind::Video { size: current, .. }
        | NodeKind::Html { size: current, .. } => *current = size,
        NodeKind::Ellipse { radii } => {
            *radii = Vec2::new(size.x * 0.5, size.y * 0.5);
        }
        NodeKind::Text { box_size, .. } => {
            if let Some(TextBoxSize::Fixed(current)) = box_size {
                *current = size;
            }
        }
        _ => {}
    }
}

fn apply_stroke_width_value(material: &mut ninocut_scene::Material, value: f32) {
    if !value.is_finite() {
        return;
    }
    let width = value.max(0.0);
    if let Some(stroke) = &mut material.stroke {
        stroke.width = width;
    }
    if let Some(stroke) = &mut material.stroke_gradient {
        stroke.width = width;
    }
}

fn apply_stroke_color_value(material: &mut ninocut_scene::Material, color: Color) {
    if let Some(stroke) = &mut material.stroke {
        stroke.color = color;
    }
}

fn split_mask_channel(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("mask.")?;
    rest.rsplit_once('.')
}

fn split_effect_channel(name: &str) -> Option<(usize, &str)> {
    let rest = name.strip_prefix("effect.")?;
    let (index, field) = rest.split_once('.')?;
    let index = index.parse::<usize>().ok()?;
    Some((index, field))
}

fn split_gradient_stop_channel<'a>(
    name: &'a str,
    prefix: &str,
) -> Option<(usize, &'a str)> {
    let rest = name.strip_prefix(prefix)?;
    let (index, field) = rest.split_once('.')?;
    let index = index.parse::<usize>().ok()?;
    Some((index, field))
}

fn apply_generic_scalar(
    name: &str,
    value: f32,
    material: &mut ninocut_scene::Material,
    masks: &mut Vec<Mask>,
    effects: &mut Vec<Effect>,
) {
    if !value.is_finite() {
        return;
    }
    if let Some((mask_id, field)) = split_mask_channel(name) {
        if let Some(mask) = masks.iter_mut().find(|mask| mask.id.as_str() == mask_id) {
            match field {
                "opacity" => mask.opacity = value.clamp(0.0, 1.0),
                "feather" => mask.feather = value.max(0.0),
                "invert" => mask.invert = value >= 0.5,
                "enabled" => mask.enabled = value >= 0.5,
                _ => {}
            }
        }
        return;
    }
    if let Some((index, field)) = split_effect_channel(name) {
        if let Some(effect) = effects.get_mut(index) {
            match (effect, field) {
                (Effect::Blur { radius }, "radius") => *radius = value.max(0.0),
                (Effect::Shadow { blur, .. }, "blur") => *blur = value.max(0.0),
                (Effect::Shadow { offset, .. }, "offset_x") => offset.x = value,
                (Effect::Shadow { offset, .. }, "offset_y") => offset.y = value,
                (Effect::Glow { radius, .. }, "radius") => *radius = value.max(0.0),
                (Effect::Glow { intensity, .. }, "intensity") => {
                    *intensity = value.max(0.0)
                }
                (Effect::ColorAdjust { brightness, .. }, "brightness") => {
                    *brightness = value.max(0.0)
                }
                (Effect::ColorAdjust { contrast, .. }, "contrast") => {
                    *contrast = value.max(0.0)
                }
                (Effect::ColorAdjust { saturation, .. }, "saturation") => {
                    *saturation = value.max(0.0)
                }
                _ => {}
            }
        }
        return;
    }
    if name == "gradient.angle" {
        if let Some(gradient) = &mut material.fill_gradient {
            if let SceneGradientKind::Linear { angle_deg } = &mut gradient.kind {
                *angle_deg = value;
            }
        }
        return;
    }
    if name == "stroke.gradient.angle" {
        if let Some(stroke) = &mut material.stroke_gradient {
            if let SceneGradientKind::Linear { angle_deg } = &mut stroke.gradient.kind {
                *angle_deg = value;
            }
        }
        return;
    }
    if let Some((index, field)) = split_gradient_stop_channel(name, "gradient.stop.") {
        if field == "position" {
            if let Some(gradient) = &mut material.fill_gradient {
                if let Some(stop) = gradient.stops.get_mut(index) {
                    stop.position = Some(value.clamp(0.0, 1.0));
                }
            }
        }
        return;
    }
    if let Some((index, field)) =
        split_gradient_stop_channel(name, "stroke.gradient.stop.")
    {
        if field == "position" {
            if let Some(stroke) = &mut material.stroke_gradient {
                if let Some(stop) = stroke.gradient.stops.get_mut(index) {
                    stop.position = Some(value.clamp(0.0, 1.0));
                }
            }
        }
    }
}

fn apply_generic_color(
    name: &str,
    value: Color,
    material: &mut ninocut_scene::Material,
    effects: &mut Vec<Effect>,
) {
    if let Some((index, field)) = split_effect_channel(name) {
        if field == "color" {
            if let Some(effect) = effects.get_mut(index) {
                match effect {
                    Effect::Shadow { color, .. } | Effect::Glow { color, .. } => *color = value,
                    _ => {}
                }
            }
        }
        return;
    }
    if let Some((index, field)) = split_gradient_stop_channel(name, "gradient.stop.") {
        if field == "color" {
            if let Some(gradient) = &mut material.fill_gradient {
                if let Some(stop) = gradient.stops.get_mut(index) {
                    stop.color = value;
                }
            }
        }
        return;
    }
    if let Some((index, field)) = split_gradient_stop_channel(name, "stroke.gradient.stop.") {
        if field == "color" {
            if let Some(stroke) = &mut material.stroke_gradient {
                if let Some(stop) = stroke.gradient.stops.get_mut(index) {
                    stop.color = value;
                }
            }
        }
    }
}

fn apply_generic_bool(name: &str, value: bool, masks: &mut [Mask]) {
    if let Some((mask_id, field)) = split_mask_channel(name) {
        if let Some(mask) = masks.iter_mut().find(|mask| mask.id.as_str() == mask_id) {
            match field {
                "invert" => mask.invert = value,
                "enabled" => mask.enabled = value,
                _ => {}
            }
        }
    }
}

fn uniform_radius(
    radii: CornerRadii,
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) -> f32 {
    let values = [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ];
    let minimum = values.iter().copied().fold(f32::INFINITY, f32::min);
    let maximum = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if (maximum - minimum).abs() <= 1.0e-4 {
        minimum.max(0.0)
    } else {
        warning(
            warnings,
            id,
            "approximated_corner_radii",
            "non-uniform corner radii are rendered with the minimum radius",
        );
        minimum.max(0.0)
    }
}

/// Map scene effects onto deterministic renderer effects, reporting radii
/// that the rasterizers clamp.
fn layer_effects(
    effects: &[Effect],
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) -> Vec<LayerEffect> {
    let mut mapped = Vec::with_capacity(effects.len());
    for effect in effects {
        match *effect {
            Effect::Blur { radius } => {
                warn_clamped_radius(radius, "blur", id, warnings);
                mapped.push(LayerEffect::Blur { radius });
            }
            Effect::Shadow {
                color,
                offset,
                blur,
            } => {
                warn_clamped_radius(blur, "shadow blur", id, warnings);
                mapped.push(LayerEffect::Shadow {
                    color,
                    offset,
                    blur,
                });
            }
            Effect::ColorAdjust {
                brightness,
                contrast,
                saturation,
            } => mapped.push(LayerEffect::ColorAdjust {
                brightness,
                contrast,
                saturation,
            }),
            Effect::Glow {
                color,
                radius,
                intensity,
            } => {
                warn_clamped_radius(radius, "glow", id, warnings);
                mapped.push(LayerEffect::Glow {
                    color,
                    radius,
                    intensity,
                });
            }
        }
    }
    mapped
}

fn warn_clamped_radius(
    radius: f32,
    label: &str,
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) {
    if radius.is_finite() && radius > MAX_BLUR_RADIUS {
        warning(
            warnings,
            id,
            "effect_radius_clamped",
            &format!(
                "{label} radius {radius} is clamped to the supported maximum of {MAX_BLUR_RADIUS} target pixels"
            ),
        );
    }
}

fn warn_unsupported_stroke(
    material: &ninocut_scene::Material,
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) {
    if material.stroke.is_some() || material.stroke_gradient.is_some() {
        warning(
            warnings,
            id,
            "unsupported_stroke",
            "strokes are only rendered for rect, ellipse, and path nodes; this stroke is skipped",
        );
    }
}

fn warn_unsupported_stroke_on_text(
    material: &ninocut_scene::Material,
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) {
    if material.stroke.is_some() || material.stroke_gradient.is_some() {
        warning(
            warnings,
            id,
            "unsupported_stroke_on_text",
            "text nodes do not render material.stroke or material.stroke_gradient; the stroke is skipped",
        );
    }
}

fn warn_container_effects(
    effects: &[Effect],
    id: &NodeId,
    warnings: &mut Vec<RenderWarning>,
) {
    if !effects.is_empty() {
        warning(
            warnings,
            id,
            "unsupported_effect_on_group",
            "effects on group or materialized HTML nodes are not rendered; apply them to the node's content",
        );
    }
}

/// Map enabled node plugin effects to renderer layer plugin effects in
/// declaration order. Disabled effects are skipped.
fn layer_plugin_effects(node: &Node) -> Vec<LayerPluginEffect> {
    node.plugin_effects
        .iter()
        .filter(|effect| effect.enabled)
        .map(|effect| LayerPluginEffect {
            plugin: effect.plugin.clone(),
            params: effect.params.clone(),
            padding: effect.padding,
        })
        .collect()
}

/// Push a node's paint layers. A single paint layer without effects is emitted
/// directly. Multiple paint layers (fill plus stroke) and nodes with effects
/// are wrapped in a paint group so that opacity, blend mode, and effects see
/// the combined content instead of each layer separately.
#[allow(clippy::too_many_arguments)]
fn push_layers(
    display: &mut DisplayList,
    id: &NodeId,
    world: Affine,
    opacity: f32,
    blend: BlendMode,
    effects: Vec<LayerEffect>,
    plugin_effects: Vec<LayerPluginEffect>,
    masks: &[LayerMask],
    matte: Option<LayerMatte>,
    layers: Vec<Layer>,
) {
    if layers.is_empty() {
        return;
    }
    if effects.is_empty() && plugin_effects.is_empty() && layers.len() == 1 {
        if let Some(mut layer) = layers.into_iter().next() {
            layer = layer
                .with_affine(world)
                .with_opacity(opacity)
                .with_blend(blend)
                .with_masks(masks.to_vec());
            if let Some(matte) = matte {
                layer = layer.with_matte(matte);
            }
            display.push(layer);
        }
        return;
    }
    // Multiple paint layers (fill + stroke) and effect layers are grouped so
    // that opacity, blend mode, and effects apply to the combined node content
    // exactly once.
    let inner = layers
        .into_iter()
        .map(|layer| layer.with_affine(world))
        .collect();
    let mut group = Layer::group(id.clone(), inner)
        .with_opacity(opacity)
        .with_blend(blend)
        .with_effects(effects)
        .with_plugin_effects(plugin_effects)
        .with_masks(masks.to_vec());
    if let Some(matte) = matte {
        group = group.with_matte(matte);
    }
    display.push(group);
}

#[allow(clippy::too_many_arguments)]
fn push_shape(
    display: &mut DisplayList,
    id: &NodeId,
    bounds: Rect,
    world: Affine,
    opacity: f32,
    blend: BlendMode,
    material: &ninocut_scene::Material,
    shape: StrokeShape,
    effects: Vec<LayerEffect>,
    plugin_effects: Vec<LayerPluginEffect>,
    masks: &[LayerMask],
    matte: Option<LayerMatte>,
    warnings: &mut Vec<RenderWarning>,
) {
    if !(bounds.width > 0.0) || !(bounds.height > 0.0) {
        warning(
            warnings,
            id,
            "degenerate_shape",
            "shape has a zero or negative content size and was not drawn",
        );
        return;
    }
    let mut layers = Vec::new();
    if let Some(gradient) = &material.fill_gradient {
        let gradient = match shape {
            StrokeShape::RoundedRect { radius } => {
                scene_gradient_to_render(gradient).with_radius(radius)
            }
            StrokeShape::Ellipse => {
                scene_gradient_to_render(gradient).with_shape(GradientShape::Ellipse)
            }
        };
        layers.push(Layer::gradient(id.clone(), bounds, gradient));
    } else if let Some(fill) = material.fill {
        layers.push(match shape {
            StrokeShape::RoundedRect { radius } => {
                Layer::rounded(id.clone(), bounds, fill, radius)
            }
            StrokeShape::Ellipse => Layer::ellipse(id.clone(), bounds, fill),
        });
    }
    if let Some(stroke_gradient) = &material.stroke_gradient {
        if !stroke_gradient.width.is_finite() || stroke_gradient.width < 0.0 {
            warning(
                warnings,
                id,
                "invalid_stroke",
                "stroke width must be finite and non-negative; the stroke is skipped",
            );
        } else if stroke_gradient.width > 0.0 {
            layers.push(Layer::gradient_stroke(
                id.clone(),
                bounds,
                scene_gradient_to_render(&stroke_gradient.gradient),
                stroke_gradient.width,
                shape,
            ));
        }
    } else if let Some(stroke) = stroke_layer(id, bounds, material.stroke, shape, warnings) {
        layers.push(stroke);
    }
    if layers.is_empty() {
        warning(
            warnings,
            id,
            "no_fill",
            "shape has no fill or stroke material",
        );
        return;
    }
    push_layers(
        display,
        id,
        world,
        opacity,
        blend,
        effects,
        plugin_effects,
        masks,
        matte,
        layers,
    );
}

fn stroke_layer(
    id: &NodeId,
    bounds: Rect,
    stroke: Option<ninocut_scene::Stroke>,
    shape: StrokeShape,
    warnings: &mut Vec<RenderWarning>,
) -> Option<Layer> {
    let stroke = stroke?;
    if !stroke.width.is_finite() || stroke.width < 0.0 {
        warning(
            warnings,
            id,
            "invalid_stroke",
            "stroke width must be finite and non-negative; the stroke is skipped",
        );
        return None;
    }
    if stroke.width == 0.0 || stroke.color.a <= 0.0 {
        return None;
    }
    Some(Layer::stroke(
        id.clone(),
        bounds,
        stroke.color,
        stroke.width,
        shape,
    ))
}

pub(crate) fn fitted_bounds(bounds: Rect, image_width: u32, image_height: u32, fit: ImageFit) -> Rect {
    if image_width == 0 || image_height == 0 {
        return bounds;
    }
    let image_width = image_width as f32;
    let image_height = image_height as f32;
    let (width, height) = match fit {
        ImageFit::Fill => return bounds,
        ImageFit::Contain => {
            let scale = (bounds.width / image_width).min(bounds.height / image_height);
            (image_width * scale, image_height * scale)
        }
        ImageFit::Cover => {
            let scale = (bounds.width / image_width).max(bounds.height / image_height);
            (image_width * scale, image_height * scale)
        }
        ImageFit::None => (image_width, image_height),
    };
    Rect::new(
        bounds.x + (bounds.width - width) * 0.5,
        bounds.y + (bounds.height - height) * 0.5,
        width,
        height,
    )
}

fn lock_gpu3d(
    slot: &Mutex<Option<ninocut_3d::GpuSceneRenderer>>,
) -> MutexGuard<'_, Option<ninocut_3d::GpuSceneRenderer>> {
    slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_cache(cache: &Mutex<FrameCache>) -> MutexGuard<'_, FrameCache> {
    match cache.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(crate) fn lock_text(text: &Mutex<TextRenderer>) -> MutexGuard<'_, TextRenderer> {
    match text.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub(crate) struct MeasuredSceneText {
    pub metrics: TextNodeMetrics,
    pub local_bounds: Rect,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub paintable: bool,
    pub style: TextCrateStyle,
    pub prepared: PreparedText,
}

pub(crate) fn local_bounds_with_intrinsic(node: &Node, intrinsic: Rect) -> Rect {
    let anchor = node.transform.anchor;
    let (origin_x, origin_y) = match node.anchor_mode {
        AnchorMode::Legacy => (intrinsic.x, intrinsic.y),
        AnchorMode::Pivot => (0.0, 0.0),
    };
    Rect::new(
        origin_x - anchor.x * intrinsic.width,
        origin_y - anchor.y * intrinsic.height,
        intrinsic.width,
        intrinsic.height,
    )
}

/// Local-to-parent affine. Pivot mode maps the pivot-local origin to
/// `transform.position`; `Affine::from_transform` includes `bounds.x` for
/// pivot bounds whose anchor point is the local origin, so subtract the local
/// bounds origin to recover translation at the pivot.
pub(crate) fn local_affine_for_parts(
    local_bounds: Rect,
    transform: Transform,
    anchor_mode: AnchorMode,
) -> Affine {
    let mut affine = Affine::from_transform(local_bounds, transform);
    if anchor_mode.is_pivot() {
        affine.tx -= local_bounds.x;
        affine.ty -= local_bounds.y;
    }
    affine
}

pub(crate) fn local_affine_for_node(node: &Node, local_bounds: Rect) -> Affine {
    local_affine_for_parts(local_bounds, node.transform, node.anchor_mode)
}

pub(crate) fn measure_scene_text(
    node: &Node,
    renderer: &mut TextRenderer,
) -> Result<MeasuredSceneText, TextError> {
    let (content, style, box_size) = match &node.kind {
        NodeKind::Text {
            content,
            style,
            box_size,
        } => (content.as_str(), style, *box_size),
        _ => {
            return Err(TextError::Layout {
                message: "measure_scene_text requires a text node".to_string(),
            });
        }
    };
    let mut crate_style = scene_text_style(style);
    let fixed_size = match box_size {
        Some(TextBoxSize::Fixed(size)) => Some(size),
        Some(TextBoxSize::Auto) | None => None,
    };
    if let Some(size) = fixed_size {
        if crate_style.max_width.is_none() {
            crate_style.max_width = Some(size.x.max(1.0));
        }
    }
    let prepared = renderer.prepare(content, &crate_style)?;
    let layout = prepared.layout();
    let auto_size = fixed_size.is_none();
    let (bounds_width, bounds_height, canvas_width, canvas_height) =
        if let Some(size) = fixed_size {
            let width = fixed_canvas_dimension(size.x);
            let height = fixed_canvas_dimension(size.y);
            (size.x, size.y, width, height)
        } else if content.is_empty() {
            (0.0, 0.0, 1, 1)
        } else {
            let box_width = crate_style.max_width.unwrap_or(layout.width);
            let width = measured_dimension(box_width);
            let height = measured_dimension(layout.height);
            (
                width,
                height,
                canvas_dimension(width),
                canvas_dimension(height),
            )
        };
    let mut warnings = layout.warnings.clone();
    let clipped = layout.clipped_line_count(canvas_height as f32);
    if clipped > 0 {
        warnings.push(TextWarning::Clipped {
            hidden_lines: clipped,
        });
    }
    let metrics = TextNodeMetrics {
        auto_size,
        width: bounds_width,
        height: bounds_height,
        measured_width: layout.width,
        measured_height: layout.height,
        lines: layout.lines.len(),
        truncated: layout.truncated,
        warnings,
    };
    let local_bounds = local_bounds_with_intrinsic(
        node,
        Rect::new(0.0, 0.0, bounds_width, bounds_height),
    );
    let paintable = !content.trim().is_empty() && bounds_width > 0.0 && bounds_height > 0.0;
    Ok(MeasuredSceneText {
        metrics,
        local_bounds,
        canvas_width,
        canvas_height,
        paintable,
        style: crate_style,
        prepared,
    })
}

fn fixed_canvas_dimension(value: f32) -> u32 {
    if !value.is_finite() || value <= 0.0 {
        1
    } else {
        canvas_dimension(value.round().max(1.0))
    }
}

fn measured_dimension(value: f32) -> f32 {
    if value.is_finite() {
        value.ceil().max(1.0)
    } else {
        1.0
    }
}

fn canvas_dimension(value: f32) -> u32 {
    if !value.is_finite() || value < 1.0 {
        1
    } else if value >= u32::MAX as f32 {
        u32::MAX
    } else {
        value as u32
    }
}

pub(crate) fn push_text_warnings(
    warnings: &mut Vec<RenderWarning>,
    node: &NodeId,
    text_warnings: &[TextWarning],
) {
    for text_warning in text_warnings {
        let (code, message) = match text_warning {
            TextWarning::MissingFont { family, fallback } => (
                "missing_font",
                match fallback {
                    Some(fallback) => format!(
                        "requested font family '{family}' was not found; using fallback font family '{fallback}'"
                    ),
                    None => format!(
                        "requested font family '{family}' was not found and no fallback font is available"
                    ),
                },
            ),
            TextWarning::MissingGlyph {
                character,
                codepoint,
                paragraph,
                family,
            } => (
                "missing_glyph",
                format!(
                    "character '{character}' (codepoint {codepoint}, U+{codepoint:04X}) in paragraph {paragraph} has no glyph in font family '{family}'"
                ),
            ),
            TextWarning::Truncated { hidden_lines } => (
                "text_truncated",
                format!("text was truncated by max_lines; {hidden_lines} line(s) were hidden"),
            ),
            TextWarning::Clipped { hidden_lines } => (
                "text_truncated",
                format!(
                    "text was clipped by the text box or canvas; {hidden_lines} line(s) were hidden"
                ),
            ),
        };
        push_render_warning_dedup(warnings, node, code, &message);
    }
}

fn push_render_warning_dedup(
    warnings: &mut Vec<RenderWarning>,
    node: &NodeId,
    code: &str,
    message: &str,
) {
    if code.trim().is_empty() || message.trim().is_empty() {
        return;
    }
    if warnings.iter().any(|existing| {
        existing.node.as_ref() == Some(node)
            && existing.code == code
            && existing.message == message
    }) {
        return;
    }
    warnings.push(RenderWarning {
        node: Some(node.clone()),
        code: code.to_string(),
        message: message.to_string(),
    });
}

struct EvaluatedSingle {
    node: Node,
    local_bounds: Rect,
    text_metrics: Option<TextNodeMetrics>,
}

struct EvaluatedNodeTree {
    single: EvaluatedSingle,
    world_bounds: Option<Rect>,
    visible_world_bounds: Option<Rect>,
    effective_visible: bool,
    effective_opacity: f32,
}

fn evaluate_single_node(
    scene: &Scene,
    id: &NodeId,
    time: Option<Time>,
    text: &mut TextRenderer,
    mut cache: Option<&mut SceneEvaluationCache>,
) -> EngineResult<Option<EvaluatedSingle>> {
    let Some(source) = scene.node(id) else {
        return Ok(None);
    };
    let mut node = source.clone();
    if let Some(time) = time {
        if !scene.animations_for(id).is_empty() {
            let sample = scene.evaluate_node_animations(id, time)?;
            apply_animation_sample(&mut node, &sample);
        }
    }
    let (local_bounds, text_metrics) = match &node.kind {
        NodeKind::Text {
            content,
            style,
            box_size,
        } => {
            let cached = cache.as_deref().and_then(|cache| {
                cache.text.get(id).and_then(|entry| {
                    (entry.content == *content
                        && entry.style == *style
                        && entry.box_size == *box_size)
                        .then(|| (entry.metrics.clone(), entry.intrinsic))
                })
            });
            if let Some((metrics, intrinsic)) = cached {
                (local_bounds_with_intrinsic(&node, intrinsic), Some(metrics))
            } else {
                let measured = measure_scene_text(&node, text).map_err(|error| {
                    EngineError::invalid(format!("text layout failed: {error}"))
                })?;
                if let Some(cache) = cache.as_deref_mut() {
                    let intrinsic = Rect::new(0.0, 0.0, measured.metrics.width, measured.metrics.height);
                    cache.text.insert(
                        id.clone(),
                        CachedSceneText {
                            content: content.clone(),
                            style: style.clone(),
                            box_size: *box_size,
                            metrics: measured.metrics.clone(),
                            intrinsic,
                        },
                    );
                }
                (measured.local_bounds, Some(measured.metrics))
            }
        }
        _ => (scene.node_local_bounds(&node), None),
    };
    Ok(Some(EvaluatedSingle {
        node,
        local_bounds,
        text_metrics,
    }))
}

#[allow(clippy::too_many_arguments)]
fn evaluate_node_tree(
    scene: &Scene,
    id: &NodeId,
    time: Option<Time>,
    text: &mut TextRenderer,
    parent_affine: Affine,
    parent_opacity: f32,
    parent_visible: bool,
) -> EngineResult<Option<EvaluatedNodeTree>> {
    let Some(single) = evaluate_single_node(scene, id, time, text, None)? else {
        return Ok(None);
    };
    let node = single.node.clone();
    let local_bounds = single.local_bounds;
    let local_affine = local_affine_for_node(&node, local_bounds);
    let world = parent_affine.compose(local_affine);
    let node_opacity = if node.opacity.is_finite() {
        node.opacity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let effective_opacity = (parent_opacity * node_opacity).clamp(0.0, 1.0);
    let effective_visible = parent_visible && node.visible && effective_opacity > 0.0;
    let own_world = if local_bounds.is_empty() {
        None
    } else {
        Some(world.transform_rect(local_bounds))
    };
    let mut world_bounds = own_world;
    let mut visible_world_bounds = if effective_visible { own_world } else { None };
    for child in scene.children(id).unwrap_or(&[]) {
        if let Some(child_tree) = evaluate_node_tree(
            scene,
            child,
            time,
            text,
            world,
            effective_opacity,
            effective_visible,
        )? {
            world_bounds = union_optional_rect(world_bounds, child_tree.world_bounds);
            visible_world_bounds =
                union_optional_rect(visible_world_bounds, child_tree.visible_world_bounds);
        }
    }
    Ok(Some(EvaluatedNodeTree {
        single,
        world_bounds,
        visible_world_bounds,
        effective_visible,
        effective_opacity,
    }))
}

fn union_optional_rect(left: Option<Rect>, right: Option<Rect>) -> Option<Rect> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.union(right)),
        (Some(rect), None) | (None, Some(rect)) => Some(rect),
        (None, None) => None,
    }
}

fn scene_text_style(style: &ninocut_scene::TextStyle) -> TextCrateStyle {
    TextCrateStyle {
        family: style.font_family.clone(),
        size: style.font_size,
        weight: FontWeight::new(style.font_weight),
        style: match style.font_style {
            ninocut_scene::FontStyle::Normal => FontStyle::Normal,
            ninocut_scene::FontStyle::Italic => FontStyle::Italic,
            ninocut_scene::FontStyle::Oblique => FontStyle::Oblique,
        },
        color: style.color,
        line_height: style.line_height,
        letter_spacing: style.letter_spacing,
        align: match style.align {
            ninocut_scene::TextAlign::Left => TextCrateAlign::Left,
            ninocut_scene::TextAlign::Center => TextCrateAlign::Center,
            ninocut_scene::TextAlign::Right => TextCrateAlign::Right,
            ninocut_scene::TextAlign::Justify => TextCrateAlign::Justify,
        },
        max_width: style.max_width,
        max_lines: None,
    }
}

fn merge_render_warning(warnings: &mut Vec<RenderWarning>, warning: RenderWarning) {
    if warning.is_blank() {
        return;
    }
    if warnings.iter().any(|existing| {
        existing.node == warning.node
            && existing.code == warning.code
            && existing.message == warning.message
    }) {
        return;
    }
    warnings.push(warning);
}

fn merge_render_warnings(warnings: &mut Vec<RenderWarning>, incoming: Vec<RenderWarning>) {
    for warning in incoming {
        merge_render_warning(warnings, warning);
    }
}

fn push_backend_warnings(
    warnings: &mut Vec<RenderWarning>,
    backend_warnings: Vec<ninocut_render::RenderWarning>,
) {
    for backend_warning in backend_warnings {
        if backend_warning.code.trim().is_empty() || backend_warning.message.trim().is_empty() {
            continue;
        }
        warnings.push(RenderWarning {
            node: None,
            code: backend_warning.code,
            message: backend_warning.message,
        });
    }
}

fn partial_render_fallback(reason: impl Into<String>) -> RenderWarning {
    RenderWarning {
        node: None,
        code: "partial_render_fallback".to_string(),
        message: format!(
            "partial re-render was not possible, so the full frame was rendered: {}",
            reason.into()
        ),
    }
}

fn warning(
    warnings: &mut Vec<RenderWarning>,
    node: &NodeId,
    code: &str,
    message: &str,
) {
    if code.trim().is_empty() || message.trim().is_empty() {
        return;
    }
    warnings.push(RenderWarning {
        node: Some(node.clone()),
        code: code.to_string(),
        message: message.to_string(),
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ninocut_anim::{
        AnimValue, AnimationChannel, AnimationClip, AnimationSample, ClipId, Keyframe,
        PropertyPath,
    };
    use ninocut_core::{
        AssetId, Color, FrameRate, NodeId, Rect, Time, Vec2, Vec3, Vec4,
    };
    use ninocut_render::{
        Backend, Frame, LayerPluginEffect, PluginEffectContext, PluginEffectHost, RenderError,
        RenderResult,
    };
    use ninocut_scene::{Node, NodeKind, PluginEffect, Scene};

    use super::{
        apply_animation_sample, dirty_rect_for_nodes, node_world_bounds, parse_frame_cache_budget,
        push_backend_warnings, push_render_warning_dedup, scene_has_enabled_plugin_effects,
        warning, RenderOptions, SceneEvaluationCache, SceneRenderer, DEFAULT_FRAME_CACHE_BYTES,
    };
    use crate::assets::{AnimatedImage, AssetMap};

    fn rate() -> FrameRate {
        FrameRate::new(30, 1).unwrap()
    }

    fn renderer() -> SceneRenderer {
        SceneRenderer::new(Backend::Cpu).unwrap()
    }

    fn red() -> Color {
        Color::from_srgba8(255, 0, 0, 255)
    }

    fn black() -> Color {
        Color::from_srgba8(0, 0, 0, 255)
    }

    #[test]
    fn cached_scene_evaluation_matches_uncached_across_animated_frames() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("label").unwrap();
        let mut node = Node::new(id.clone(), NodeKind::text("cached text"));
        node.transform.position = Vec3::new(4.0, 4.0, 0.0);
        scene.add_node(node).unwrap();
        let mut clip =
            AnimationClip::new(ClipId::new("move").unwrap(), "move", Time::new(1, 1).unwrap())
                .unwrap();
        let channel = AnimationChannel::new(
            PropertyPath::Position,
            vec![
                Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(4.0, 4.0, 0.0))),
                Keyframe::new(
                    Time::new(1, 1).unwrap(),
                    AnimValue::vec3(Vec3::new(20.0, 12.0, 0.0)),
                ),
            ],
        )
        .unwrap();
        clip.add_channel(channel).unwrap();
        scene.attach_animation(&id, clip).unwrap();

        let renderer = renderer();
        let mut cache = SceneEvaluationCache::default();
        for frame in [0_u64, 5, 10] {
            let plain = renderer
                .evaluate_scene_at_frame(&scene, Some((frame, rate())))
                .unwrap();
            let cached = renderer
                .evaluate_scene_at_frame_cached(&scene, Some((frame, rate())), &mut cache)
                .unwrap();
            assert_eq!(plain, cached, "frame {frame}");
            let validated = renderer
                .evaluate_scene_at_frame_cached_validated(
                    &scene,
                    Some((frame, rate())),
                    &mut cache,
                )
                .unwrap();
            assert_eq!(plain, validated, "validated frame {frame}");
        }
    }

    #[test]
    fn renders_rect_nodes_with_scene_coordinates() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("rect").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(20.0, 20.0));
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(15, 15), Some([255, 0, 0, 255]));
        assert_eq!(rendered.frame.pixel(50, 50), Some([0, 0, 0, 255]));
    }

    #[test]
    fn composes_parent_group_transforms() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let group_id = NodeId::new("group").unwrap();
        let child_id = NodeId::new("child").unwrap();
        let mut group = Node::group(group_id.clone());
        group.transform.position = Vec3::new(20.0, 10.0, 0.0);
        let mut child = Node::rect(child_id.clone(), Vec2::new(20.0, 20.0));
        child.transform.position = Vec3::new(5.0, 5.0, 0.0);
        child.material.fill = Some(red());
        scene.add_node(group).unwrap();
        scene.add_node(child).unwrap();
        scene.reparent(&child_id, Some(&group_id), None).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(30, 20), Some([255, 0, 0, 255]));
        assert_eq!(rendered.frame.pixel(5, 5), Some([0, 0, 0, 255]));
    }

    #[test]
    fn evaluates_opacity_animation_per_frame() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("fade").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(64.0, 64.0));
        node.material.fill = Some(red());
        scene.add_node(node).unwrap();

        let mut clip = AnimationClip::new(
            ClipId::new("fade").unwrap(),
            "fade",
            Time::new(1, 1).unwrap(),
        )
        .unwrap();
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::new(Time::ZERO, AnimValue::scalar(1.0)),
                Keyframe::new(Time::new(1, 1).unwrap(), AnimValue::scalar(0.0)),
            ],
        )
        .unwrap();
        clip.add_channel(channel).unwrap();
        scene.attach_animation(&id, clip).unwrap();

        let renderer = renderer();
        let start = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(start.frame.pixel(32, 32), Some([255, 0, 0, 255]));

        let end = renderer
            .render(&scene, &AssetMap::new(), 30, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(end.frame.pixel(32, 32), Some([0, 0, 0, 255]));
    }

    #[test]
    fn static_node_opacity_composites_over_the_background() {
        let mut scene = Scene::new(8.0, 8.0, Color::BLACK).unwrap();
        let mut node = Node::rect(NodeId::new("dim").unwrap(), Vec2::new(8.0, 8.0));
        node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
        node.opacity = 0.25;
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let pixel = rendered.frame.pixel(4, 4).unwrap();
        assert!(
            (120..150).contains(&pixel[1]),
            "expected a dimmed green, got {pixel:?}"
        );
    }
    #[test]
    fn resolves_image_assets() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let node_id = NodeId::new("image").unwrap();
        let asset_id = AssetId::new("asset").unwrap();
        let node = Node::new(
            node_id,
            NodeKind::Image {
                asset: asset_id.clone(),
                size: Vec2::new(20.0, 20.0),
                fit: ninocut_scene::ImageFit::Fill,
                corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
            },
        );
        scene.add_node(node).unwrap();

        let mut assets = AssetMap::new();
        assets.insert_image(asset_id, Frame::filled(2, 2, Color::from_srgba8(0, 255, 0, 255)).unwrap());

        let rendered = renderer()
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(5, 5), Some([0, 255, 0, 255]));
        assert!(rendered.warnings.is_empty());
    }

    fn animated_image_scene(asset: &AssetId) -> Scene {
        let mut scene = Scene::new(16.0, 16.0, black()).unwrap();
        let node = Node::new(
            NodeId::new("animated").unwrap(),
            NodeKind::Image {
                asset: asset.clone(),
                size: Vec2::new(16.0, 16.0),
                fit: ninocut_scene::ImageFit::Fill,
                corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
            },
        );
        scene.add_node(node).unwrap();
        scene
    }

    fn red_blue_animation(delays_ms: Vec<u32>, loop_count: u32) -> AnimatedImage {
        AnimatedImage::new(
            vec![
                Frame::filled(2, 2, Color::from_srgba8(255, 0, 0, 255)).unwrap(),
                Frame::filled(2, 2, Color::from_srgba8(0, 0, 255, 255)).unwrap(),
            ],
            delays_ms,
            loop_count,
        )
        .unwrap()
    }

    #[test]
    fn renders_animated_image_frames_at_the_playhead_with_loops_and_cache_invalidation() {
        let asset = AssetId::new("animation").unwrap();
        let scene = animated_image_scene(&asset);
        let mut assets = AssetMap::new();
        let _ = assets
            .insert_animated_image(asset.clone(), red_blue_animation(vec![100, 100], 0))
            .unwrap();
        let renderer = renderer();

        let first = renderer
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(first.frame.pixel(8, 8), Some([255, 0, 0, 255]));
        assert!(first.warnings.is_empty());

        let before_boundary = renderer
            .render(&scene, &assets, 2, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            before_boundary.frame.pixel(8, 8),
            Some([255, 0, 0, 255]),
            "frame 2 at 30 fps is 66.7 ms"
        );

        let second = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            second.frame.pixel(8, 8),
            Some([0, 0, 255, 255]),
            "frame 3 at 30 fps is 100 ms"
        );

        let wrapped = renderer
            .render(&scene, &assets, 6, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            wrapped.frame.pixel(8, 8),
            Some([255, 0, 0, 255]),
            "infinite animation wraps at 200 ms"
        );

        let deterministic = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(deterministic.frame, second.frame);
        renderer.clear_cache();
        let uncached = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(uncached.frame, second.frame);

        // Changing a later animation frame must invalidate cached frames.
        let mut green_second = red_blue_animation(vec![100, 100], 0);
        green_second.frames[1] =
            std::sync::Arc::new(Frame::filled(2, 2, Color::from_srgba8(0, 255, 0, 255)).unwrap());
        let _ = assets
            .insert_animated_image(asset.clone(), green_second)
            .unwrap();
        let invalidated = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            invalidated.frame.pixel(8, 8),
            Some([0, 255, 0, 255]),
            "animation content change must invalidate the render cache"
        );

        // Changing delays must also invalidate cached frames even when the
        // rendered frame index is unchanged.
        let _ = assets
            .insert_animated_image(asset.clone(), red_blue_animation(vec![200, 200], 0))
            .unwrap();
        let retimed = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            retimed.frame.pixel(8, 8),
            Some([255, 0, 0, 255]),
            "delay metadata change must invalidate the render cache"
        );
    }

    #[test]
    fn finite_animated_images_hold_the_last_frame_after_their_cycles() {
        let asset = AssetId::new("finite").unwrap();
        let scene = animated_image_scene(&asset);
        let mut assets = AssetMap::new();
        let _ = assets
            .insert_animated_image(asset, red_blue_animation(vec![100, 100], 1))
            .unwrap();
        let renderer = renderer();

        let first = renderer
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(first.frame.pixel(8, 8), Some([255, 0, 0, 255]));
        let second = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(second.frame.pixel(8, 8), Some([0, 0, 255, 255]));
        let held = renderer
            .render(&scene, &assets, 12, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            held.frame.pixel(8, 8),
            Some([0, 0, 255, 255]),
            "finite animation holds its last frame at 400 ms"
        );
    }

    #[test]
    fn animated_images_render_with_transforms_effects_and_masks() {
        let asset = AssetId::new("animated-masked").unwrap();
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let mut node = Node::new(
            NodeId::new("animated").unwrap(),
            NodeKind::Image {
                asset: asset.clone(),
                size: Vec2::new(16.0, 16.0),
                fit: ninocut_scene::ImageFit::Fill,
                corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
            },
        );
        node.transform.position = Vec3::new(8.0, 8.0, 0.0);
        node.transform.scale = Vec3::new(1.0, 1.0, 1.0);
        node.opacity = 0.5;
        node.effects = vec![ninocut_scene::Effect::ColorAdjust {
            brightness: 0.85,
            contrast: 1.0,
            saturation: 1.0,
        }];
        node.masks.push(ninocut_scene::Mask::new(
            ninocut_scene::MaskId::new("mask").unwrap(),
            ninocut_scene::MaskShape::Ellipse {
                center: Vec2::new(8.0, 8.0),
                radii: Vec2::new(8.0, 8.0),
            },
        ));
        scene.add_node(node).unwrap();

        let mut assets = AssetMap::new();
        let _ = assets
            .insert_animated_image(asset, red_blue_animation(vec![100, 100], 0))
            .unwrap();
        let renderer = renderer();
        let red_frame = renderer
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        let blue_frame = renderer
            .render(&scene, &assets, 3, rate(), RenderOptions::default())
            .unwrap();
        assert!(red_frame.warnings.is_empty(), "{:?}", red_frame.warnings);
        assert!(blue_frame.warnings.is_empty(), "{:?}", blue_frame.warnings);
        let red_center = red_frame.frame.pixel(16, 16).unwrap();
        let blue_center = blue_frame.frame.pixel(16, 16).unwrap();
        assert!(red_center[0] > red_center[2]);
        assert!(blue_center[2] > blue_center[0]);
        assert_eq!(
            red_frame.frame.pixel(8, 8),
            Some([0, 0, 0, 255]),
            "animated image pixels remain clipped by the ellipse mask"
        );
    }

    #[test]
    fn timeline_image_clips_select_the_animated_frame_at_source_time() {
        use ninocut_anim::{
            ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind,
        };

        use crate::timeline::{sample_timeline, TimelineOverlay};

        let asset = AssetId::new("img").unwrap();
        let mut assets = AssetMap::new();
        let _ = assets
            .insert_animated_image(asset.clone(), red_blue_animation(vec![100, 100], 0))
            .unwrap();
        let mut timeline = Timeline::new(rate(), Time::new(1, 1).unwrap()).unwrap();
        let mut track = Track::new(TrackId::new("video").unwrap(), "Video", TrackKind::Video);
        track.clips.push(
            TimelineClip::new(
                ClipId::new("clip").unwrap(),
                "Clip",
                ClipKind::Image,
                Time::ZERO,
                Time::new(1, 1).unwrap(),
            )
            .with_asset(asset.clone()),
        );
        timeline.add_track(track).unwrap();

        let renderer = renderer();
        let scene = Scene::new(8.0, 8.0, black()).unwrap();
        for (frame_index, expected) in [
            (0u64, [255, 0, 0, 255]),
            (3, [0, 0, 255, 255]),
            (6, [255, 0, 0, 255]),
        ] {
            let time = Time::from_frames(frame_index, rate());
            let samples = sample_timeline(&timeline, time).unwrap();
            assert_eq!(samples.len(), 1);
            let frame = assets
                .image_at(&asset, samples[0].source_time)
                .expect("timeline image frame")
                .clone();
            let overlay = TimelineOverlay {
                id: NodeId::new("timeline:clip").unwrap(),
                frame,
                opacity: 1.0,
                transition: None,
            };
            let rendered = renderer
                .render_with_overlays(
                    &scene,
                    &assets,
                    &[overlay],
                    frame_index,
                    rate(),
                    RenderOptions::default(),
                )
                .unwrap();
            let pixel = rendered.frame.pixel(4, 4).unwrap();
            assert_eq!(
                [pixel[0], pixel[1], pixel[2], 255],
                expected,
                "frame {frame_index} timeline source_time overlay"
            );
        }
    }

    #[test]
    fn renders_scene_video_frames_from_the_asset_map() {
        let mut scene = Scene::new(16.0, 16.0, black()).unwrap();
        let asset = AssetId::new("clip").unwrap();
        let mut node = Node::new(
            NodeId::new("video").unwrap(),
            NodeKind::video(asset.clone(), Vec2::new(16.0, 16.0)),
        );
        node.transform.position = Vec3::ZERO;
        scene.add_node(node).unwrap();

        let mut assets = AssetMap::new();
        assets.insert_video_frame(
            asset,
            Frame::filled(2, 2, Color::from_srgba8(0, 0, 255, 255)).unwrap(),
        );

        let rendered = renderer()
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(8, 8), Some([0, 0, 255, 255]));
        assert!(
            !rendered.warnings.iter().any(|warning| {
                warning.code == "missing_video_asset" || warning.code == "unsupported_video"
            }),
            "{:?}",
            rendered.warnings
        );
    }

    #[test]
    fn reports_missing_scene_video_frames_instead_of_dropping_them() {
        let mut scene = Scene::new(16.0, 16.0, black()).unwrap();
        scene
            .add_node(Node::new(
                NodeId::new("video").unwrap(),
                NodeKind::video(AssetId::new("missing").unwrap(), Vec2::new(16.0, 16.0)),
            ))
            .unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(8, 8), Some([0, 0, 0, 255]));
        assert!(
            rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "missing_video_asset"),
            "{:?}",
            rendered.warnings
        );
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "unsupported_node"));
    }

    #[test]
    fn text_nodes_are_rendered_not_silently_dropped() {
        let mut scene = Scene::new(80.0, 40.0, black()).unwrap();
        let id = NodeId::new("text").unwrap();
        let mut node = Node::new(id, NodeKind::text("hello agents"));
        node.transform.position = Vec3::new(4.0, 4.0, 0.0);
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "unsupported_node"));
    }

    #[test]
    fn renders_html_text_with_real_shaping() {
        let mut scene = Scene::new(220.0, 100.0, black()).unwrap();
        let id = NodeId::new("html-text").unwrap();
        let markup = r#"<div style="color:#ffffff;font-size:28px;width:180px">NinoCut</div>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(220.0, 100.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        if rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "text_error" || warning.code == "html_text_error")
        {
            eprintln!("system fonts unavailable, skipping HTML text test");
            return;
        }
        let mut lit = 0usize;
        for y in 0..rendered.frame.height() {
            for x in 0..rendered.frame.width() {
                if rendered.frame.pixel(x, y) != Some([0, 0, 0, 255]) {
                    lit += 1;
                }
            }
        }
        assert!(lit > 0, "HTML text produced no visible pixels");
    }

    #[test]
    fn composites_timeline_overlays_above_the_scene() {
        use std::sync::Arc;
        use ninocut_render::Frame;

        use crate::timeline::TimelineOverlay;

        let scene = Scene::new(8.0, 8.0, Color::BLACK).unwrap();
        let frame = Arc::new(
            Frame::from_rgba8(2, 2, vec![0, 0, 255, 255].repeat(4)).unwrap(),
        );
        let overlay = TimelineOverlay {
            id: NodeId::new("timeline:intro").unwrap(),
            frame,
            opacity: 1.0,
            transition: None,
        };
        let rendered = renderer()
            .render_with_overlays(
                &scene,
                &AssetMap::new(),
                &[overlay],
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        let pixel = rendered.frame.pixel(4, 4).unwrap();
        assert!(pixel[2] > 240, "overlay blue was {}", pixel[2]);
    }
    #[test]
    fn scene_mutations_invalidate_the_render_cache() {
        let mut scene = Scene::new(8.0, 8.0, Color::BLACK).unwrap();
        let id = NodeId::new("box").unwrap();
        let mut rect = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
        rect.material.fill = Some(Color::WHITE);
        scene.add_node(rect).unwrap();
        let renderer = renderer();
        let first = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(first.frame.pixel(4, 4).unwrap()[3] > 0);

        scene
            .update_node(&id, |node| {
                node.opacity = 0.0;
                Ok(())
            })
            .unwrap();
        let second = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            second.frame.pixel(4, 4).unwrap()[0] < 8,
            "scene mutation did not invalidate the cached frame"
        );
        assert_eq!(renderer.cache_entries(), 2);
    }

    #[test]
    fn composites_an_imported_glb_mesh_node() {
        fn push_f32(blob: &mut Vec<u8>, values: &[f32]) {
            for value in values {
                blob.extend_from_slice(&value.to_le_bytes());
            }
        }
        fn align4(blob: &mut Vec<u8>) {
            while blob.len() % 4 != 0 {
                blob.push(0);
            }
        }
        let mut bin = Vec::new();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let positions_end = bin.len();
        push_f32(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let normals_end = bin.len();
        bin.extend_from_slice(&[0u8, 0, 1, 0, 2, 0]);
        align4(&mut bin);
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2,"material":0}}]}}],"materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1.0,0.2,0.1,1.0],"metallicFactor":0.0,"roughnessFactor":0.8}}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0.0,0.0,0.0],"max":[1.0,1.0,0.0]}},{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":{positions_end},"byteLength":36}},{{"buffer":0,"byteOffset":{normals_end},"byteLength":6}}],"buffers":[{{"byteLength":{}}}]}}"#,
            bin.len()
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);

        let model = ninocut_3d::import_bytes(&glb, None).unwrap();
        let mut assets = AssetMap::new();
        let asset = ninocut_core::AssetId::new("triangle").unwrap();
        assets.insert_model(asset.clone(), model);
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        let id = NodeId::new("mesh").unwrap();
        scene
            .add_node(Node::new(
                id,
                NodeKind::mesh_sized(asset, Vec2::new(16.0, 16.0)),
            ))
            .unwrap();
        let rendered = renderer()
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            rendered
                .frame
                .pixels()
                .chunks_exact(4)
                .any(|pixel| pixel[0] > 20),
            "imported GLB mesh did not render"
        );
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "3d_render_error"));
    }
    #[test]
    fn imported_glb_animation_plays_on_the_shared_timeline() {
        fn push_f32(blob: &mut Vec<u8>, values: &[f32]) {
            for value in values {
                blob.extend_from_slice(&value.to_le_bytes());
            }
        }
        fn align4(blob: &mut Vec<u8>) {
            while blob.len() % 4 != 0 {
                blob.push(0);
            }
        }
        let mut bin = Vec::new();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let positions_end = bin.len();
        push_f32(&mut bin, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
        let normals_end = bin.len();
        bin.extend_from_slice(&[0u8, 0, 1, 0, 2, 0]);
        align4(&mut bin);
        let indices_end = bin.len();
        push_f32(&mut bin, &[0.0, 1.0]);
        let times_end = bin.len();
        push_f32(&mut bin, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        align4(&mut bin);
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2,"material":0}}]}}],"materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1.0,0.2,0.1,1.0],"metallicFactor":0.0,"roughnessFactor":0.8}}}}],"animations":[{{"samplers":[{{"input":3,"output":4,"interpolation":"LINEAR"}}],"channels":[{{"sampler":0,"target":{{"node":0,"path":"translation"}}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0.0,0.0,0.0],"max":[1.0,1.0,0.0]}},{{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}},{{"bufferView":3,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]}},{{"bufferView":4,"componentType":5126,"count":2,"type":"VEC3"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":{positions_end},"byteLength":36}},{{"buffer":0,"byteOffset":{normals_end},"byteLength":6}},{{"buffer":0,"byteOffset":{indices_end},"byteLength":8}},{{"buffer":0,"byteOffset":{times_end},"byteLength":24}}],"buffers":[{{"byteLength":{}}}]}}"#,
            bin.len()
        );
        let mut json_bytes = json.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        let model = ninocut_3d::import_bytes(&glb, None).unwrap();
        assert_eq!(model.animations.len(), 1);
        let mut assets = AssetMap::new();
        let asset = ninocut_core::AssetId::new("animated").unwrap();
        assets.insert_model(asset.clone(), model);
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        scene
            .add_node(Node::new(
                NodeId::new("mesh").unwrap(),
                NodeKind::mesh_sized(asset, Vec2::new(16.0, 16.0)),
            ))
            .unwrap();
        let renderer = renderer();
        let first = renderer
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        let later = renderer
            .render(&scene, &assets, 15, rate(), RenderOptions::default())
            .unwrap();
        let diff = first
            .frame
            .pixels()
            .iter()
            .zip(later.frame.pixels())
            .filter(|(left, right)| left != right)
            .count();
        assert!(
            diff > 0,
            "glTF animation did not move the mesh on the shared timeline"
        );
        assert!(!later
            .warnings
            .iter()
            .any(|warning| warning.code == "3d_render_error"));
    }
    #[test]
    fn wipe_transition_clips_the_overlay_horizontally() {
        use std::sync::Arc;
        use ninocut_render::Frame;

        use crate::timeline::{TimelineOverlay, TimelineOverlayTransition};

        let scene = Scene::new(8.0, 8.0, Color::BLACK).unwrap();
        let frame = Arc::new(Frame::from_rgba8(2, 2, vec![0, 0, 255, 255].repeat(4)).unwrap());
        let overlay = TimelineOverlay {
            id: NodeId::new("timeline:wipe").unwrap(),
            frame,
            opacity: 1.0,
            transition: Some(TimelineOverlayTransition {
                kind: ninocut_anim::TransitionKind::Wipe,
                visible: 0.5,
            }),
        };
        let rendered = renderer()
            .render_with_overlays(
                &scene,
                &AssetMap::new(),
                &[overlay],
                0,
                rate(),
                RenderOptions { width: Some(16), height: Some(16), backend: Backend::Cpu, motion_blur: None },
            )
            .unwrap();
        let left = rendered.frame.pixel(2, 8).unwrap();
        let right = rendered.frame.pixel(13, 8).unwrap();
        assert!(left[2] > 240, "wipe left half was {left:?}");
        assert!(right[2] < 16, "wipe right half leaked {right:?}");
    }
    #[test]
    fn gpu_backend_routes_mesh3d_through_the_gpu_renderer() {
        if !ninocut_3d::gpu_available() {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 3D GPU adapter");
            }
            eprintln!("GPU unavailable, skipping 3D GPU engine test");
            return;
        }
        let model = ninocut_3d::geometry::plane(2.0, 2.0, 1).unwrap();
        let mut assets = AssetMap::new();
        let asset = ninocut_core::AssetId::new("plane").unwrap();
        assets.insert_model(asset.clone(), model);
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        scene
            .add_node(Node::new(
                NodeId::new("mesh").unwrap(),
                NodeKind::mesh_sized(asset, Vec2::new(16.0, 16.0)),
            ))
            .unwrap();
        let renderer = SceneRenderer::new(Backend::Gpu).unwrap();
        let rendered = renderer
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_3d_unavailable"),
            "GPU 3D was unexpectedly unavailable: {:?}",
            rendered.warnings
        );
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_3d_fallback"),
            "GPU 3D fell back unexpectedly: {:?}",
            rendered.warnings
        );
        assert!(
            rendered
                .frame
                .pixels()
                .chunks_exact(4)
                .any(|pixel| pixel[0] > 10 || pixel[1] > 10 || pixel[2] > 10),
            "GPU 3D produced an empty frame"
        );
    }
    #[test]
    fn reports_missing_mesh_assets_instead_of_dropping_3d_nodes() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("mesh").unwrap();
        scene
            .add_node(Node::new(
                id,
                NodeKind::mesh_sized(
                    ninocut_core::AssetId::new("missing").unwrap(),
                    Vec2::new(64.0, 64.0),
                ),
            ))
            .unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "missing_3d_asset"));
    }
    #[test]
    fn materializes_html_elements_into_scene_nodes() {
        use std::sync::Mutex;
        use ninocut_text::TextRenderer;

        let mut scene = Scene::new(100.0, 100.0, black()).unwrap();
        let id = NodeId::new("html-materialized").unwrap();
        let markup =
            "<div id='card' style='width:40px;height:40px;background-color:#ff0000'></div>";
        let node = Node::new(id.clone(), NodeKind::html(markup, Vec2::new(100.0, 100.0)));
        scene.add_node(node).unwrap();
        let text = Mutex::new(TextRenderer::with_system_fonts());
        let created = crate::materialize_html(&mut scene, &id, &text).unwrap();
        assert!(!created.is_empty());
        assert!(scene
            .node(&NodeId::new("html:card").unwrap())
            .is_some());

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let pixel = rendered.frame.pixel(10, 10).unwrap();
        assert!(pixel[0] > 240, "red was {}", pixel[0]);
    }
    #[test]
    fn forced_hover_states_change_pixels_and_clear_back_to_default() {
        let mut scene = Scene::new(80.0, 40.0, black()).unwrap();
        let id = NodeId::new("html-hover").unwrap();
        let markup = r#"<style>
            #card { width: 60px; height: 30px; background-color: #0000ff; }
            #card:hover { background-color: #ff0000; }
        </style><div id="card"></div>"#;
        let node = Node::new(id.clone(), NodeKind::html(markup, Vec2::new(80.0, 40.0)));
        scene.add_node(node).unwrap();

        let renderer = renderer();
        let default = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(default.frame.pixel(10, 10), Some([0, 0, 255, 255]));

        let mut forced = crate::ForcedStates::new();
        forced.insert(
            "card",
            crate::StateSet::single(ninocut_html::InteractionState::Hover),
        );
        let mut states = crate::HtmlStates::new();
        states.insert(id.clone(), forced);
        let hovered = renderer
            .render_with_states(
                &scene,
                &AssetMap::new(),
                &states,
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        assert_eq!(hovered.frame.pixel(10, 10), Some([255, 0, 0, 255]));
        assert_ne!(
            hovered.frame.pixels(),
            default.frame.pixels(),
            "forcing :hover must change the rendered pixels"
        );

        let cleared = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(
            cleared.frame.pixels(),
            default.frame.pixels(),
            "clearing forced states must return the default frame"
        );
    }

    #[test]
    fn renders_html_background_boxes() {
        let mut scene = Scene::new(200.0, 100.0, black()).unwrap();
        let id = NodeId::new("html").unwrap();
        let markup = r#"<div style="width:100px;height:50px;background-color:#ff0000"></div>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(200.0, 100.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_compile_error"),
            "HTML compilation failed: {:?}",
            rendered.warnings
        );
        let pixel = rendered.frame.pixel(10, 10).unwrap();
        assert!(pixel[0] > 240, "red was {}", pixel[0]);
        assert!(pixel[1] < 15, "green was {}", pixel[1]);
    }
    #[test]
    fn renders_html_linear_gradient_backgrounds() {
        let mut scene = Scene::new(120.0, 60.0, black()).unwrap();
        let id = NodeId::new("html-linear-gradient").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:120px;height:60px;background-image:linear-gradient(90deg,#ff0000 0%,#0000ff 100%)"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(120.0, 60.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered.warnings.iter().any(|warning| {
                warning.code == "html_compile_error"
                    || warning.code == "html_background_image"
            }),
            "gradient background did not paint: {:?}",
            rendered.warnings
        );
        let left = rendered.frame.pixel(4, 30).unwrap();
        let right = rendered.frame.pixel(115, 30).unwrap();
        assert!(
            left[0] > 200 && left[2] < 100,
            "left pixel was {left:?}"
        );
        assert!(
            right[2] > 200 && right[0] < 100,
            "right pixel was {right:?}"
        );
    }

    #[test]
    fn renders_html_css_translations() {
        let mut scene = Scene::new(40.0, 40.0, black()).unwrap();
        let id = NodeId::new("html-transform").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:20px;height:20px;background:#ff0000;transform:translateX(20px)"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(40.0, 40.0)));
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_transform"),
            "CSS transform was reported as unsupported"
        );
        let left = rendered.frame.pixel(4, 4).unwrap();
        let shifted = rendered.frame.pixel(28, 4).unwrap();
        assert!(left[0] < 16, "untransformed area was {left:?}");
        assert!(shifted[0] > 200, "translated box was {shifted:?}");
    }
    #[test]
    fn renders_uniform_solid_html_borders() {
        let mut scene = Scene::new(30.0, 30.0, black()).unwrap();
        let id = NodeId::new("html-border").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:30px;height:30px;background:#000000;border:4px solid #ff0000"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(30.0, 30.0)));
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_border"),
            "uniform border was reported unsupported: {:?}",
            rendered.warnings
        );
        let edge = rendered.frame.pixel(1, 15).unwrap();
        let corner = rendered.frame.pixel(1, 1).unwrap();
        let center = rendered.frame.pixel(15, 15).unwrap();
        assert!(edge[0] > 200, "border edge was {edge:?}");
        assert!(corner[0] > 100, "border corner was {corner:?}");
        assert!(center[0] < 16, "border leaked into the center: {center:?}");
    }
    #[test]
    fn renders_html_radial_gradient_shorthand_with_color_fallback() {
        let mut scene = Scene::new(420.0, 220.0, black()).unwrap();
        let id = NodeId::new("html-radial-fallback").unwrap();
        let markup = r#"<div style="width:400px;height:200px;background:radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(110,130,180,0.26) 20%, rgba(30,40,70,0.08) 42%, rgba(0,0,0,0) 62%), #050608"></div>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(420.0, 220.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            rendered.warnings.is_empty(),
            "unexpected render warnings: {:?}",
            rendered.warnings
        );
        let near_center = rendered.frame.pixel(12, 92).unwrap();
        assert!(
            near_center[0] > 100 && near_center[2] > near_center[0],
            "radial gradient center was {near_center:?}"
        );
        let fallback = rendered.frame.pixel(380, 190).unwrap();
        assert!(
            fallback[0].abs_diff(5) <= 2
                && fallback[1].abs_diff(6) <= 2
                && fallback[2].abs_diff(8) <= 2,
            "final color fallback was {fallback:?}"
        );
    }

    #[test]
    fn renders_html_border_radius_ring_without_malformed_html() {
        let mut scene = Scene::new(100.0, 100.0, black()).unwrap();
        let id = NodeId::new("html-ring").unwrap();
        let markup = r#"<div style="width:100px;height:100px;border:10px solid #ffffff;border-radius:50%"></div>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(100.0, 100.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            rendered.warnings.is_empty(),
            "unexpected render warnings: {:?}",
            rendered.warnings
        );
        // Body margin is 8px, so the 120x120 border box starts at (8, 8)
        // with its circle center at (68, 68); the top of the 10px ring spans
        // y=8..18 and the clipped viewport still shows the top/left arc.
        let ring = rendered.frame.pixel(68, 13).unwrap();
        assert!(
            ring[0] > 200 && ring[1] > 200 && ring[2] > 200,
            "ring border pixel was {ring:?}"
        );
        let center = rendered.frame.pixel(68, 68).unwrap();
        assert!(center[0] < 16, "ring center was not transparent: {center:?}");
        let corner = rendered.frame.pixel(5, 5).unwrap();
        assert!(corner[0] < 16, "ring leaked into the corner: {corner:?}");
    }

    #[test]
    fn renders_html_radial_gradient_backgrounds() {
        let mut scene = Scene::new(80.0, 80.0, black()).unwrap();
        let id = NodeId::new("html-radial-gradient").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:80px;height:80px;background-image:radial-gradient(circle,#ff0000,#0000ff)"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(80.0, 80.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let center = rendered.frame.pixel(40, 40).unwrap();
        let corner = rendered.frame.pixel(1, 1).unwrap();
        assert!(
            center[0] > 200 && center[2] < 100,
            "radial center was {center:?}"
        );
        assert!(
            corner[2] > 180 && corner[0] < 100,
            "radial corner was {corner:?}"
        );
    }

    #[test]
    fn html_background_color_paints_below_the_gradient() {
        let mut scene = Scene::new(60.0, 60.0, black()).unwrap();
        let id = NodeId::new("html-paint-order").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:60px;height:60px;background-color:#00ff00;background-image:linear-gradient(90deg,transparent,transparent)"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(60.0, 60.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let pixel = rendered.frame.pixel(30, 30).unwrap();
        assert!(
            pixel[1] > 240 && pixel[0] < 20 && pixel[2] < 20,
            "background color was covered by a transparent image: {pixel:?}"
        );
    }

    #[test]
    fn gradients_honor_border_radius_and_opacity() {
        let mut scene = Scene::new(80.0, 80.0, black()).unwrap();
        let id = NodeId::new("html-rounded-gradient").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:80px;height:80px;border-radius:40px;opacity:0.5;background-image:linear-gradient(90deg,#ff0000,#0000ff)"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(80.0, 80.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let corner = rendered.frame.pixel(1, 1).unwrap();
        assert_eq!(
            corner,
            [0, 0, 0, 255],
            "rounded gradient leaked into the corner"
        );
        let center = rendered.frame.pixel(40, 40).unwrap();
        assert!(
            center[0] < 200,
            "opacity did not darken the gradient over black: {center:?}"
        );
    }

    #[test]
    fn renders_html_box_shadows_behind_the_box() {
        let mut scene = Scene::new(80.0, 40.0, black()).unwrap();
        let id = NodeId::new("html-box-shadow").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:24px;height:24px;background-color:#ffffff;box-shadow:20px 0 0 #ff0000"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(80.0, 40.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_box_shadow"),
            "box shadow was not painted: {:?}",
            rendered.warnings
        );
        let box_pixel = rendered.frame.pixel(10, 10).unwrap();
        assert!(
            box_pixel[0] > 240 && box_pixel[1] > 240,
            "box was covered by its shadow: {box_pixel:?}"
        );
        let shadow_pixel = rendered.frame.pixel(30, 10).unwrap();
        assert!(
            shadow_pixel[0] > 240 && shadow_pixel[1] < 20,
            "shadow pixel was {shadow_pixel:?}"
        );
    }

    #[test]
    fn box_shadow_spread_and_blur_extend_beyond_the_box() {
        let mut scene = Scene::new(80.0, 60.0, black()).unwrap();
        let id = NodeId::new("html-box-shadow-spread").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:20px;height:20px;background-color:#ffffff;box-shadow:0 0 0 6px #ff0000"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(80.0, 60.0)));
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let spread = rendered.frame.pixel(23, 10).unwrap();
        assert!(
            spread[0] > 220 && spread[1] < 30,
            "spread did not extend the shadow: {spread:?}"
        );

        let mut blurred = Scene::new(80.0, 60.0, black()).unwrap();
        let id = NodeId::new("html-box-shadow-blur").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:20px;height:20px;background-color:#ffffff;box-shadow:0 0 8px #ff0000"></div></body>"#;
        blurred
            .add_node(Node::new(
                id,
                NodeKind::html(markup, Vec2::new(80.0, 60.0)),
            ))
            .unwrap();
        let rendered = renderer()
            .render(&blurred, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let soft = rendered.frame.pixel(24, 10).unwrap();
        assert!(
            soft[0] > 0 && soft[0] < 255,
            "blur did not produce a soft shadow: {soft:?}"
        );
    }

    #[test]
    fn inset_box_shadows_paint_inside_the_box_without_warning() {
        let mut scene = Scene::new(60.0, 60.0, black()).unwrap();
        let id = NodeId::new("html-inset-shadow").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:40px;height:40px;background-color:#ffffff;box-shadow:inset 0 0 0 8px #ff0000"></div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(60.0, 60.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_box_shadow_inset"),
            "rectangular inset shadows must not warn: {:?}",
            rendered.warnings
        );
        let edge = rendered.frame.pixel(2, 20).unwrap();
        assert!(
            edge[0] > 240 && edge[1] < 20,
            "inset shadow band was not painted: {edge:?}"
        );
        let center = rendered.frame.pixel(20, 20).unwrap();
        assert!(
            center[0] > 240 && center[1] > 240 && center[2] > 240,
            "inset shadow covered the hole: {center:?}"
        );
    }

    #[test]
    fn renders_html_text_shadows_below_the_glyphs() {
        let mut scene = Scene::new(240.0, 100.0, black()).unwrap();
        let id = NodeId::new("html-text-shadow").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:220px;font-size:48px;color:#ffffff;text-shadow:6px 6px 0 #ff0000">N</div></body>"#;
        let node = Node::new(id, NodeKind::html(markup, Vec2::new(240.0, 100.0)));
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        if rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_text_error")
        {
            eprintln!("system fonts unavailable, skipping HTML text shadow test");
            return;
        }
        let mut white = 0usize;
        let mut shadow = 0usize;
        for y in 0..rendered.frame.height() {
            for x in 0..rendered.frame.width() {
                let Some(pixel) = rendered.frame.pixel(x, y) else {
                    continue;
                };
                if pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240 {
                    white += 1;
                }
                if pixel[0] > 150 && pixel[1] < 80 && pixel[2] < 80 {
                    shadow += 1;
                }
            }
        }
        assert!(white > 0, "text shadow test produced no glyphs");
        assert!(shadow > 0, "text shadow produced no red pixels");
    }

    #[test]
    fn materialized_html_reports_unpaintable_paint_data() {
        use std::sync::Mutex;

        use ninocut_text::TextRenderer;

        let mut scene = Scene::new(100.0, 100.0, black()).unwrap();
        let id = NodeId::new("html-materialized-paint").unwrap();
        let markup = r#"<div id='card' style='width:60px;height:40px;background-color:#ff0000;background-image:linear-gradient(90deg,#ff0000,#0000ff);box-shadow:0 2px 4px #000000;text-shadow:1px 1px 2px #000000'>Card</div>"#;
        let node = Node::new(id.clone(), NodeKind::html(markup, Vec2::new(100.0, 100.0)));
        scene.add_node(node).unwrap();
        let text = Mutex::new(TextRenderer::with_system_fonts());
        let (created, warnings) = crate::materialize_html_report(&mut scene, &id, &text).unwrap();
        assert!(!created.is_empty());
        let codes: Vec<&str> = warnings.iter().map(|warning| warning.code.as_str()).collect();
        assert!(
            codes.contains(&"html_materialized_background_image_unsupported"),
            "missing gradient warning: {codes:?}"
        );
        assert!(
            codes.contains(&"html_materialized_box_shadow_unsupported"),
            "missing box-shadow warning: {codes:?}"
        );
        assert!(
            codes.contains(&"html_materialized_text_shadow_unsupported"),
            "missing text-shadow warning: {codes:?}"
        );
        for warning in &warnings {
            assert!(
                warning.message.contains("background-image")
                    || warning.message.contains("box-shadow")
                    || warning.message.contains("text-shadow"),
                "warning must name the field: {warning:?}"
            );
        }
    }
    #[test]
    fn renders_text_nodes_with_system_fonts() {
        let mut scene = Scene::new(240.0, 80.0, black()).unwrap();
        let id = NodeId::new("title").unwrap();
        let mut node = Node::new(
            id,
            NodeKind::Text {
                content: "NinoCut".to_string(),
                style: ninocut_scene::TextStyle {
                    font_size: 32.0,
                    color: Color::WHITE,
                    ..Default::default()
                },
                box_size: Some(ninocut_scene::TextBoxSize::Fixed(Vec2::new(200.0, 60.0))),
            },
        );
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        if rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "text_error")
        {
            eprintln!("system fonts unavailable, skipping text render test");
            return;
        }
        assert!(
            !rendered.warnings.iter().any(|warning| warning.code == "text_error"),
            "text rendering failed: {:?}",
            rendered.warnings
        );
        let mut lit = 0usize;
        for y in 0..rendered.frame.height() {
            for x in 0..rendered.frame.width() {
                if rendered.frame.pixel(x, y) != Some([0, 0, 0, 255]) {
                    lit += 1;
                }
            }
        }
        assert!(lit > 0, "text produced no visible pixels");
    }
    #[test]
    fn renders_ellipse_nodes_without_unsupported_warnings() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("dot").unwrap();
        let mut node = Node::new(
            id,
            NodeKind::Ellipse {
                radii: Vec2::new(20.0, 20.0),
            },
        );
        node.transform.position = Vec3::new(12.0, 12.0, 0.0);
        node.material.fill = Some(red());
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(32, 32), Some([255, 0, 0, 255]));
        assert_eq!(rendered.frame.pixel(13, 13), Some([0, 0, 0, 255]));
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_node"),
            "{:?}",
            rendered.warnings
        );
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
    }

    #[test]
    fn renders_rect_strokes_without_unsupported_stroke_warnings() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("frame").unwrap();
        let mut node = Node::rect(id, Vec2::new(20.0, 20.0));
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        node.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 3.0,
        });
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(20, 20), Some([255, 0, 0, 255]));
        let stroke = rendered.frame.pixel(11, 20).unwrap();
        assert!(
            stroke[0] > 240 && stroke[1] > 240 && stroke[2] > 240,
            "stroke pixel was {stroke:?}"
        );
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_stroke"),
            "{:?}",
            rendered.warnings
        );
    }

    #[test]
    fn text_stroke_emits_explicit_warning_and_is_skipped() {
        let mut scene = Scene::new(80.0, 40.0, black()).unwrap();
        let id = NodeId::new("label").unwrap();
        let mut text = Node::new(
            id.clone(),
            NodeKind::Text {
                content: "Hi".to_owned(),
                style: ninocut_scene::TextStyle {
                    font_family: "sans-serif".to_owned(),
                    font_size: 20.0,
                    color: Color::WHITE,
                    ..ninocut_scene::TextStyle::default()
                },
                box_size: Some(ninocut_scene::TextBoxSize::Fixed(Vec2::new(70.0, 30.0))),
            },
        );
        text.material.stroke = Some(ninocut_scene::Stroke {
            color: red(),
            width: 4.0,
        });
        scene.add_node(text).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let warning = rendered
            .warnings
            .iter()
            .find(|warning| warning.node.as_ref() == Some(&id))
            .unwrap_or_else(|| panic!("expected text stroke warning, got {:?}", rendered.warnings));
        assert_eq!(warning.code, "unsupported_stroke_on_text");
        assert!(warning.message.contains("stroke"));
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "unsupported_stroke"));
    }

    #[test]
    fn rounded_rect_strokes_follow_the_corner_radius() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("pill").unwrap();
        let mut node = Node::new(
            id,
            NodeKind::Rect {
                size: Vec2::new(20.0, 20.0),
                corner_radii: ninocut_scene::CornerRadii::uniform(8.0),
            },
        );
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        node.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 2.0,
        });
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        // The rounded corner is clipped away, the straight edge carries the
        // white stroke, and the center stays red.
        assert_eq!(rendered.frame.pixel(11, 11), Some([0, 0, 0, 255]));
        let stroke = rendered.frame.pixel(20, 11).unwrap();
        assert!(stroke[0] > 240 && stroke[1] > 240, "stroke pixel {stroke:?}");
        assert_eq!(rendered.frame.pixel(20, 20), Some([255, 0, 0, 255]));
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_stroke"),
            "{:?}",
            rendered.warnings
        );
    }

    #[test]
    fn renders_ellipse_strokes_without_unsupported_warnings() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("ring").unwrap();
        let mut node = Node::new(
            id,
            NodeKind::Ellipse {
                radii: Vec2::new(18.0, 18.0),
            },
        );
        node.transform.position = Vec3::new(14.0, 14.0, 0.0);
        node.material.fill = Some(red());
        node.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 3.0,
        });
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(32, 32), Some([255, 0, 0, 255]));
        let stroke = rendered.frame.pixel(15, 32).unwrap();
        assert!(stroke[0] > 240, "stroke pixel was {stroke:?}");
        assert_eq!(rendered.frame.pixel(13, 32), Some([0, 0, 0, 255]));
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_stroke"),
            "{:?}",
            rendered.warnings
        );
    }

    fn effect_scene(effect: Option<ninocut_scene::Effect>) -> Scene {
        let mut scene = Scene::new(64.0, 64.0, Color::WHITE).unwrap();
        let id = NodeId::new("card").unwrap();
        let mut node = Node::rect(id, Vec2::new(20.0, 20.0));
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        if let Some(effect) = effect {
            node.effects.push(effect);
        }
        scene.add_node(node).unwrap();
        scene
    }

    #[test]
    fn renders_blur_and_shadow_effects_without_unsupported_warnings() {
        let render = |effect: Option<ninocut_scene::Effect>| {
            renderer()
                .render(
                    &effect_scene(effect),
                    &AssetMap::new(),
                    0,
                    rate(),
                    RenderOptions::default(),
                )
                .unwrap()
        };
        let plain = render(None);
        let blurred = render(Some(ninocut_scene::Effect::Blur { radius: 6.0 }));
        assert_ne!(plain.frame.content_hash(), blurred.frame.content_hash());
        assert!(
            !blurred
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_effect"),
            "{:?}",
            blurred.warnings
        );

        let shadowed = render(Some(ninocut_scene::Effect::Shadow {
            color: Color::from_srgba8(0, 0, 0, 230),
            offset: Vec2::new(8.0, 8.0),
            blur: 2.0,
        }));
        assert_ne!(plain.frame.content_hash(), shadowed.frame.content_hash());
        assert!(
            !shadowed
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_effect"),
            "{:?}",
            shadowed.warnings
        );
        // The shadow falls outside the shape, over the white background.
        let shadow = shadowed.frame.pixel(36, 36).unwrap();
        assert!(
            shadow[0] < 250,
            "expected a visible shadow, got {shadow:?}"
        );
    }

    #[test]
    fn renders_effects_behind_strokes_as_one_group() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("badge").unwrap();
        let mut node = Node::new(
            id,
            NodeKind::Ellipse {
                radii: Vec2::new(16.0, 16.0),
            },
        );
        node.transform.position = Vec3::new(16.0, 16.0, 0.0);
        node.material.fill = Some(red());
        node.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 2.0,
        });
        node.effects
            .push(ninocut_scene::Effect::Blur { radius: 4.0 });
        scene.add_node(node).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        // Blur spreads the composed fill + stroke beyond the shape outline.
        assert!(rendered.frame.pixel(15, 32).unwrap()[3] > 0);
        assert!(rendered.frame.pixel(31, 32).unwrap()[3] > 0);
    }

    #[test]
    fn degenerate_shapes_and_absurd_radii_report_warnings_without_panicking() {
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let flat = NodeId::new("flat").unwrap();
        let mut node = Node::new(
            flat,
            NodeKind::Ellipse {
                radii: Vec2::ZERO,
            },
        );
        node.material.fill = Some(red());
        scene.add_node(node).unwrap();

        let big = NodeId::new("big-blur").unwrap();
        let mut node = Node::rect(big, Vec2::new(8.0, 8.0));
        node.material.fill = Some(red());
        node.effects
            .push(ninocut_scene::Effect::Blur { radius: 1000.0 });
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "degenerate_shape"),
            "{:?}",
            rendered.warnings
        );
        assert!(
            rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "effect_radius_clamped"),
            "{:?}",
            rendered.warnings
        );
    }

    #[test]
    fn zero_width_strokes_and_huge_stroke_widths_render_without_panicking() {
        for width in [0.0, 1.0e9] {
            let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
            let id = NodeId::new("box").unwrap();
            let mut node = Node::rect(id, Vec2::new(12.0, 12.0));
            node.transform.position = Vec3::new(4.0, 4.0, 0.0);
            node.material.fill = Some(red());
            node.material.stroke = Some(ninocut_scene::Stroke {
                color: Color::WHITE,
                width,
            });
            scene.add_node(node).unwrap();
            let rendered = renderer()
                .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .unwrap();
            assert!(!rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "invalid_stroke"));
            assert!(rendered.frame.pixel(10, 10).unwrap()[3] > 0);
        }
    }

    #[test]
    fn non_finite_transforms_are_typed_errors() {
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("bad").unwrap();
        let mut node = Node::rect(id, Vec2::new(8.0, 8.0));
        node.material.fill = Some(red());
        node.transform.position = Vec3::new(f32::NAN, 0.0, 0.0);
        let result = scene.add_node(node);
        assert!(
            matches!(result, Err(ninocut_scene::SceneError::InvalidNode { .. })),
            "non-finite transforms must surface as typed scene errors"
        );
    }

    #[test]
    fn gpu_backend_renders_stroked_shapes_without_a_fallback_warning() {
        let renderer = match SceneRenderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let id = NodeId::new("frame").unwrap();
        let mut node = Node::rect(id, Vec2::new(20.0, 20.0));
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        node.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 3.0,
        });
        scene.add_node(node).unwrap();
        let rendered = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.backend, Backend::Gpu);
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        let stroke = rendered.frame.pixel(11, 20).unwrap();
        assert!(stroke[0] > 200 && stroke[1] > 200, "stroke pixel {stroke:?}");
    }

    #[test]
    fn gpu_backend_renders_effects_without_a_fallback_warning() {
        let renderer = match SceneRenderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let scene = effect_scene(Some(ninocut_scene::Effect::Blur { radius: 4.0 }));
        let rendered = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
        assert!(
            rendered.warnings.is_empty(),
            "effects must render on the GPU without fallback: {:?}",
            rendered.warnings
        );
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "unsupported_effect"));
    }

    #[test]
    fn gpu_backend_renders_html_gradients_without_a_fallback_warning() {
        let renderer = match SceneRenderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let mut scene = Scene::new(80.0, 40.0, black()).unwrap();
        let id = NodeId::new("html-gradient-gpu").unwrap();
        let markup = r#"<body style="margin:0"><div style="width:80px;height:40px;background-image:linear-gradient(90deg,#ff0000,#0000ff)"></div></body>"#;
        scene
            .add_node(Node::new(
                id,
                NodeKind::html(markup, Vec2::new(80.0, 40.0)),
            ))
            .unwrap();
        let rendered = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"),
            "gradients must render on the GPU without fallback: {:?}",
            rendered.warnings
        );
        let left = rendered.frame.pixel(4, 20).unwrap();
        let right = rendered.frame.pixel(74, 20).unwrap();
        assert!(
            left[0] > right[0],
            "gradient did not paint on the GPU: left {left:?}, right {right:?}"
        );
        assert!(
            right[2] > left[2],
            "gradient direction was wrong: left {left:?}, right {right:?}"
        );
    }
    #[test]
    fn effects_on_group_nodes_are_reported_not_silently_ignored() {
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("group").unwrap();
        let mut group = Node::group(id);
        group
            .effects
            .push(ninocut_scene::Effect::Blur { radius: 2.0 });
        scene.add_node(group).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(
            rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_effect_on_group"),
            "{:?}",
            rendered.warnings
        );
    }

    #[test]
    fn scales_scene_to_requested_output_size() {
        let mut scene = Scene::new(64.0, 32.0, black()).unwrap();
        let id = NodeId::new("rect").unwrap();
        let mut node = Node::rect(id, Vec2::new(10.0, 10.0));
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        node.material.fill = Some(red());
        scene.add_node(node).unwrap();

        let rendered = renderer()
            .render(
                &scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions {
                    width: Some(128),
                    height: Some(64),
                    backend: Backend::Cpu,
                    motion_blur: None,
                },
            )
            .unwrap();
        assert_eq!(rendered.frame.width(), 128);
        assert_eq!(rendered.frame.height(), 64);
        assert_eq!(rendered.frame.pixel(30, 25), Some([255, 0, 0, 255]));
    }

    fn rect_scene(id: &NodeId, position: Vec3, size: Vec2, fill: Color) -> Scene {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let mut node = Node::rect(id.clone(), size);
        node.transform.position = position;
        node.material.fill = Some(fill);
        scene.add_node(node).unwrap();
        scene
    }

    fn pixel_inside_dirty(x: u32, y: u32, dirty: ninocut_core::Rect) -> bool {
        let center_x = x as f32 + 0.5;
        let center_y = y as f32 + 0.5;
        center_x >= dirty.x
            && center_x < dirty.x + dirty.width
            && center_y >= dirty.y
            && center_y < dirty.y + dirty.height
    }

    #[test]
    fn node_world_bounds_compose_parent_transforms() {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let group_id = NodeId::new("group").unwrap();
        let child_id = NodeId::new("child").unwrap();
        let mut group = Node::group(group_id.clone());
        group.transform.position = Vec3::new(20.0, 10.0, 0.0);
        let mut child = Node::rect(child_id.clone(), Vec2::new(20.0, 12.0));
        child.transform.position = Vec3::new(5.0, 6.0, 0.0);
        child.material.fill = Some(red());
        scene.add_node(group).unwrap();
        scene.add_node(child).unwrap();
        scene.reparent(&child_id, Some(&group_id), None).unwrap();

        let bounds = node_world_bounds(&scene, &child_id, 64, 64)
            .unwrap()
            .expect("child has bounds");
        assert_eq!(bounds, ninocut_core::Rect::new(25.0, 16.0, 20.0, 12.0));
        let dirty = dirty_rect_for_nodes(&scene, &[child_id.clone()], 64, 64)
            .unwrap()
            .expect("child is dirty");
        assert_eq!(dirty, ninocut_core::Rect::new(25.0, 16.0, 20.0, 12.0));

        let mut scaled = Scene::new(64.0, 64.0, black()).unwrap();
        let mut scaled_group = Node::group(group_id.clone());
        scaled_group.transform.position = Vec3::new(20.0, 10.0, 0.0);
        let mut scaled_child = Node::rect(child_id.clone(), Vec2::new(20.0, 12.0));
        scaled_child.transform.position = Vec3::new(5.0, 6.0, 0.0);
        scaled.add_node(scaled_group).unwrap();
        scaled.add_node(scaled_child).unwrap();
        scaled.reparent(&child_id, Some(&group_id), None).unwrap();
        let scaled_bounds = node_world_bounds(&scaled, &group_id, 128, 96)
            .unwrap()
            .expect("group has bounds");
        // The group itself has no content; its bounds are the child union.
        assert_eq!(
            scaled_bounds,
            ninocut_core::Rect::new(50.0, 24.0, 40.0, 18.0)
        );
    }

    #[test]
    fn partial_render_matches_full_for_a_moved_and_resized_rect() {
        let id = NodeId::new("mover").unwrap();
        let before = rect_scene(
            &id,
            Vec3::new(8.0, 10.0, 0.0),
            Vec2::new(18.0, 14.0),
            red(),
        );
        let after = rect_scene(
            &id,
            Vec3::new(17.0, 15.0, 0.0),
            Vec2::new(26.0, 21.0),
            red(),
        );
        let renderer = renderer();
        let first = renderer
            .render(&before, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let second = renderer
            .render(&after, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();

        let old_dirty = dirty_rect_for_nodes(&before, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        let new_dirty = dirty_rect_for_nodes(&after, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        let dirty = old_dirty.union(new_dirty);

        let entries_before = renderer.cache_entries();
        let partial = renderer
            .render_dirty(
                &after,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &first.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(partial.frame.pixels(), second.frame.pixels());
        assert!(
            !partial
                .warnings
                .iter()
                .any(|warning| warning.code == "partial_render_fallback"),
            "{:?}",
            partial.warnings
        );
        assert_eq!(
            renderer.cache_entries(),
            entries_before,
            "partial results must not populate the full-frame cache"
        );

        for y in 0..first.frame.height() {
            for x in 0..first.frame.width() {
                if !pixel_inside_dirty(x, y, dirty) {
                    assert_eq!(
                        partial.frame.pixel(x, y),
                        first.frame.pixel(x, y),
                        "pixel {x},{y} outside the dirty region changed"
                    );
                }
            }
        }
    }

    #[test]
    fn partial_render_matches_full_for_text_and_color_changes() {
        let color_id = NodeId::new("color").unwrap();
        let before = rect_scene(
            &color_id,
            Vec3::new(10.0, 10.0, 0.0),
            Vec2::new(24.0, 20.0),
            red(),
        );
        let after = rect_scene(
            &color_id,
            Vec3::new(10.0, 10.0, 0.0),
            Vec2::new(24.0, 20.0),
            Color::from_srgba8(20, 220, 90, 255),
        );
        let renderer = renderer();
        let first = renderer
            .render(&before, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let second = renderer
            .render(&after, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let dirty = dirty_rect_for_nodes(&after, &[color_id], 64, 64)
            .unwrap()
            .unwrap();
        let partial = renderer
            .render_dirty(
                &after,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &first.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(partial.frame.pixels(), second.frame.pixels());

        let label = NodeId::new("label").unwrap();
        let text_before = text_scene(&label, "A");
        let text_after = text_scene(&label, "NinoCut");
        let first_text = renderer
            .render(
                &text_before,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        if first_text
            .warnings
            .iter()
            .any(|warning| warning.code == "text_error")
        {
            eprintln!("system fonts unavailable, skipping text dirty test");
            return;
        }
        let second_text = renderer
            .render(
                &text_after,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        let old_dirty = dirty_rect_for_nodes(&text_before, &[label.clone()], 96, 40)
            .unwrap()
            .unwrap();
        let new_dirty = dirty_rect_for_nodes(&text_after, &[label], 96, 40)
            .unwrap()
            .unwrap();
        let text_dirty = old_dirty.union(new_dirty);
        let partial_text = renderer
            .render_dirty(
                &text_after,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &first_text.frame,
                text_dirty,
            )
            .unwrap();
        assert_eq!(partial_text.frame.pixels(), second_text.frame.pixels());
        for y in 0..first_text.frame.height() {
            for x in 0..first_text.frame.width() {
                if !pixel_inside_dirty(x, y, text_dirty) {
                    assert_eq!(
                        partial_text.frame.pixel(x, y),
                        first_text.frame.pixel(x, y),
                        "text pixel {x},{y} outside the dirty region changed"
                    );
                }
            }
        }
    }

    #[test]
    fn partial_render_matches_full_for_a_scaled_target() {
        let id = NodeId::new("scaled").unwrap();
        let before = rect_scene(
            &id,
            Vec3::new(6.0, 7.0, 0.0),
            Vec2::new(14.0, 10.0),
            red(),
        );
        let after = rect_scene(
            &id,
            Vec3::new(12.0, 11.0, 0.0),
            Vec2::new(20.0, 16.0),
            red(),
        );
        let options = RenderOptions {
            width: Some(128),
            height: Some(90),
            backend: Backend::Cpu,
            motion_blur: None,
        };
        let renderer = renderer();
        let first = renderer
            .render(&before, &AssetMap::new(), 0, rate(), options)
            .unwrap();
        let second = renderer
            .render(&after, &AssetMap::new(), 0, rate(), options)
            .unwrap();
        let old_dirty = dirty_rect_for_nodes(&before, &[id.clone()], 128, 90)
            .unwrap()
            .unwrap();
        let new_dirty = dirty_rect_for_nodes(&after, &[id.clone()], 128, 90)
            .unwrap()
            .unwrap();
        let dirty = old_dirty.union(new_dirty);
        let partial = renderer
            .render_dirty(
                &after,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                options,
                &first.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(partial.frame.pixels(), second.frame.pixels());
        for y in 0..first.frame.height() {
            for x in 0..first.frame.width() {
                if !pixel_inside_dirty(x, y, dirty) {
                    assert_eq!(
                        partial.frame.pixel(x, y),
                        first.frame.pixel(x, y),
                        "scaled pixel {x},{y} outside the dirty region changed"
                    );
                }
            }
        }
    }

    #[test]
    fn partial_render_matches_full_for_blur_effects_without_fallback() {
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("soft").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(12.0, 12.0));
        node.transform.position = Vec3::new(8.0, 8.0, 0.0);
        node.material.fill = Some(red());
        node.effects = vec![ninocut_scene::Effect::Blur { radius: 4.0 }];
        scene.add_node(node).unwrap();

        let renderer = renderer();
        let full = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        renderer.clear_cache();
        let partial = renderer
            .render_dirty(
                &scene,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &full.frame,
                ninocut_core::Rect::new(6.0, 6.0, 16.0, 16.0),
            )
            .unwrap();
        assert_eq!(partial.frame.pixels(), full.frame.pixels());
        assert!(
            !partial
                .warnings
                .iter()
                .any(|warning| warning.code == "partial_render_fallback"),
            "{:?}",
            partial.warnings
        );
    }

    fn effect_dirty_scene(
        id: &NodeId,
        position: Vec3,
        rotation_deg: f32,
        effects: Vec<ninocut_scene::Effect>,
        fill: Color,
    ) -> Scene {
        let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(16.0, 12.0));
        node.transform.position = position;
        node.transform.rotation = Vec3::new(0.0, 0.0, rotation_deg);
        node.material.fill = Some(fill);
        node.effects = effects;
        scene.add_node(node).unwrap();
        scene
    }

    #[test]
    fn dirty_rect_includes_effect_reach_and_masks_do_not_expand_it() {
        let id = NodeId::new("spread").unwrap();
        let base = ninocut_core::Rect::new(20.0, 20.0, 16.0, 12.0);

        let blur_scene = effect_dirty_scene(
            &id,
            Vec3::new(20.0, 20.0, 0.0),
            0.0,
            vec![ninocut_scene::Effect::Blur { radius: 4.0 }],
            red(),
        );
        let reach = ninocut_render::blur_reach_pixels(4.0) as f32;
        let dirty = dirty_rect_for_nodes(&blur_scene, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        assert_eq!(
            dirty,
            ninocut_core::Rect::new(
                base.x - reach,
                base.y - reach,
                base.width + reach * 2.0,
                base.height + reach * 2.0
            )
        );
        assert!(dirty.width < 64.0 && dirty.height < 64.0);

        let glow_scene = effect_dirty_scene(
            &id,
            Vec3::new(20.0, 20.0, 0.0),
            0.0,
            vec![ninocut_scene::Effect::Glow {
                color: Color::from_srgba8(0, 255, 180, 255),
                radius: 5.0,
                intensity: 0.8,
            }],
            red(),
        );
        let glow_reach = ninocut_render::blur_reach_pixels(5.0) as f32;
        let glow_dirty = dirty_rect_for_nodes(&glow_scene, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        assert_eq!(
            glow_dirty,
            ninocut_core::Rect::new(
                base.x - glow_reach,
                base.y - glow_reach,
                base.width + glow_reach * 2.0,
                base.height + glow_reach * 2.0
            )
        );

        let shadow_scene = effect_dirty_scene(
            &id,
            Vec3::new(20.0, 20.0, 0.0),
            0.0,
            vec![ninocut_scene::Effect::Shadow {
                color: Color::new(0.0, 0.0, 0.0, 0.6),
                offset: Vec2::new(5.0, -3.0),
                blur: 4.0,
            }],
            red(),
        );
        let shadow_reach = ninocut_render::blur_reach_pixels(4.0) as f32;
        let expanded = ninocut_core::Rect::new(
            base.x - shadow_reach,
            base.y - shadow_reach,
            base.width + shadow_reach * 2.0,
            base.height + shadow_reach * 2.0,
        );
        let shifted = ninocut_core::Rect::new(
            expanded.x
                + ninocut_render::quantize_shadow_offset(5.0) as f32,
            expanded.y
                + ninocut_render::quantize_shadow_offset(-3.0) as f32,
            expanded.width,
            expanded.height,
        );
        let shadow_dirty = dirty_rect_for_nodes(&shadow_scene, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        assert_eq!(shadow_dirty, expanded.union(shifted));

        let adjust_scene = effect_dirty_scene(
            &id,
            Vec3::new(20.0, 20.0, 0.0),
            0.0,
            vec![ninocut_scene::Effect::ColorAdjust {
                brightness: 1.1,
                contrast: 0.9,
                saturation: 0.5,
            }],
            red(),
        );
        let adjust_dirty = dirty_rect_for_nodes(&adjust_scene, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        assert_eq!(adjust_dirty, base);

        let mut masked_scene = effect_dirty_scene(
            &id,
            Vec3::new(20.0, 20.0, 0.0),
            0.0,
            vec![ninocut_scene::Effect::Blur { radius: 4.0 }],
            red(),
        );
        masked_scene
            .update_node(&id, |node| {
                node.masks.push(ninocut_scene::Mask::new(
                    ninocut_scene::MaskId::new("mask").unwrap(),
                    ninocut_scene::MaskShape::Ellipse {
                        center: Vec2::new(8.0, 6.0),
                        radii: Vec2::new(6.0, 4.0),
                    },
                ));
                Ok(())
            })
            .unwrap();
        let masked_dirty = dirty_rect_for_nodes(&masked_scene, &[id], 64, 64)
            .unwrap()
            .unwrap();
        assert_eq!(masked_dirty, dirty);
    }

    #[test]
    fn partial_render_matches_full_for_single_effects_with_moves_and_rotation() {
        let cases = [
            vec![ninocut_scene::Effect::Blur { radius: 4.0 }],
            vec![ninocut_scene::Effect::Glow {
                color: Color::from_srgba8(255, 40, 90, 255),
                radius: 4.0,
                intensity: 1.1,
            }],
            vec![ninocut_scene::Effect::Shadow {
                color: Color::new(0.0, 0.0, 0.0, 0.65),
                offset: Vec2::new(5.0, 4.0),
                blur: 3.0,
            }],
            vec![ninocut_scene::Effect::ColorAdjust {
                brightness: 1.15,
                contrast: 1.1,
                saturation: 0.4,
            }],
        ];
        let renderer = renderer();
        for (index, effects) in cases.into_iter().enumerate() {
            let id = NodeId::new("effect-node").unwrap();
            let before = effect_dirty_scene(
                &id,
                Vec3::new(20.0, 20.0, 0.0),
                18.0,
                effects.clone(),
                red(),
            );
            let after = effect_dirty_scene(
                &id,
                Vec3::new(25.0, 22.0, 0.0),
                18.0,
                effects,
                Color::from_srgba8(30, 200, 120, 255),
            );
            let first = renderer
                .render(&before, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .unwrap();
            let second = renderer
                .render(&after, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .unwrap();
            let old_dirty = dirty_rect_for_nodes(&before, &[id.clone()], 64, 64)
                .unwrap()
                .unwrap();
            let new_dirty = dirty_rect_for_nodes(&after, &[id.clone()], 64, 64)
                .unwrap()
                .unwrap();
            let dirty = old_dirty.union(new_dirty);
            assert!(dirty.width < 64.0 || dirty.height < 64.0);
            let entries_before = renderer.cache_entries();
            let partial = renderer
                .render_dirty(
                    &after,
                    &AssetMap::new(),
                    &crate::HtmlStates::new(),
                    0,
                    rate(),
                    RenderOptions::default(),
                    &first.frame,
                    dirty,
                )
                .unwrap();
            assert_eq!(
                partial.frame.pixels(),
                second.frame.pixels(),
                "case {index} differed from full render"
            );
            assert!(
                !partial
                    .warnings
                    .iter()
                    .any(|warning| warning.code == "partial_render_fallback"),
                "case {index}: {:?}",
                partial.warnings
            );
            assert_eq!(
                renderer.cache_entries(),
                entries_before,
                "case {index}: partial result must not populate the full-frame cache"
            );
            for y in 0..first.frame.height() {
                for x in 0..first.frame.width() {
                    if !pixel_inside_dirty(x, y, dirty) {
                        assert_eq!(
                            partial.frame.pixel(x, y),
                            first.frame.pixel(x, y),
                            "case {index}: pixel {x},{y} outside dirty changed"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn partial_render_matches_full_for_effect_chains_at_target_edges() {
        let id = NodeId::new("edge-effects").unwrap();
        let effects = vec![
            ninocut_scene::Effect::Shadow {
                color: Color::new(0.0, 0.0, 0.0, 0.55),
                offset: Vec2::new(7.0, 5.0),
                blur: 3.0,
            },
            ninocut_scene::Effect::Glow {
                color: Color::from_srgba8(0, 220, 255, 255),
                radius: 4.0,
                intensity: 0.7,
            },
            ninocut_scene::Effect::Blur { radius: 3.0 },
            ninocut_scene::Effect::ColorAdjust {
                brightness: 1.05,
                contrast: 0.95,
                saturation: 1.3,
            },
        ];
        let before = {
            let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
            let mut node = Node::rect(id.clone(), Vec2::new(18.0, 14.0));
            node.transform.position = Vec3::new(52.0, 54.0, 0.0);
            node.transform.rotation = Vec3::new(0.0, 0.0, 28.0);
            node.transform.anchor = Vec2::new(0.5, 0.5);
            node.material.fill = Some(red());
            node.effects = effects.clone();
            scene.add_node(node).unwrap();
            scene
        };
        let after = {
            let mut scene = Scene::new(64.0, 64.0, black()).unwrap();
            let mut node = Node::rect(id.clone(), Vec2::new(20.0, 12.0));
            node.transform.position = Vec3::new(56.0, 58.0, 0.0);
            node.transform.rotation = Vec3::new(0.0, 0.0, 28.0);
            node.transform.anchor = Vec2::new(0.5, 0.5);
            node.material.fill = Some(Color::from_srgba8(255, 210, 40, 255));
            node.effects = effects;
            scene.add_node(node).unwrap();
            scene
        };
        let renderer = renderer();
        let first = renderer
            .render(&before, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let second = renderer
            .render(&after, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let old_dirty = dirty_rect_for_nodes(&before, &[id.clone()], 64, 64)
            .unwrap()
            .unwrap();
        let new_dirty = dirty_rect_for_nodes(&after, &[id], 64, 64)
            .unwrap()
            .unwrap();
        let dirty = old_dirty.union(new_dirty);
        assert!(dirty.width < 64.0 || dirty.height < 64.0);
        let entries_before = renderer.cache_entries();
        let partial = renderer
            .render_dirty(
                &after,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &first.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(partial.frame.pixels(), second.frame.pixels());
        assert!(
            !partial
                .warnings
                .iter()
                .any(|warning| warning.code == "partial_render_fallback"),
            "{:?}",
            partial.warnings
        );
        assert_eq!(renderer.cache_entries(), entries_before);
        for y in 0..first.frame.height() {
            for x in 0..first.frame.width() {
                if !pixel_inside_dirty(x, y, dirty) {
                    assert_eq!(
                        partial.frame.pixel(x, y),
                        first.frame.pixel(x, y),
                        "pixel {x},{y} outside dirty changed"
                    );
                }
            }
        }
    }

    fn text_scene(id: &NodeId, content: &str) -> Scene {
        let mut scene = Scene::new(96.0, 40.0, black()).unwrap();
        let mut node = Node::new(id.clone(), NodeKind::text(content));
        node.transform.position = Vec3::new(6.0, 6.0, 0.0);
        scene.add_node(node).unwrap();
        scene
    }

    #[test]
    fn frame_cache_budget_parser_keeps_the_default_and_accepts_bytes() {
        assert_eq!(
            parse_frame_cache_budget(None),
            DEFAULT_FRAME_CACHE_BYTES
        );
        assert_eq!(parse_frame_cache_budget(Some(" 1048576 ")), 1_048_576);
        assert_eq!(parse_frame_cache_budget(Some("0")), 0);
        assert_eq!(
            parse_frame_cache_budget(Some("-1")),
            DEFAULT_FRAME_CACHE_BYTES
        );
        assert_eq!(
            parse_frame_cache_budget(Some("nope")),
            DEFAULT_FRAME_CACHE_BYTES
        );
    }

    #[test]
    fn native_gradients_render_on_rects_and_ellipses() {
        use ninocut_scene::{Gradient, GradientStop};

        let stops = || {
            vec![
                GradientStop {
                    color: red(),
                    position: Some(0.0),
                },
                GradientStop {
                    color: Color::from_srgba8(0, 0, 255, 255),
                    position: Some(1.0),
                },
            ]
        };
        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("gradient-rect").unwrap();
        let mut rect = Node::rect(id.clone(), Vec2::new(32.0, 16.0));
        rect.material.fill_gradient = Some(Gradient::linear(90.0, stops()));
        scene.add_node(rect).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let left = rendered.frame.pixel(2, 8).unwrap();
        let right = rendered.frame.pixel(29, 8).unwrap();
        assert!(left[0] > 200 && left[2] < 80, "left was {left:?}");
        assert!(right[2] > 200 && right[0] < 80, "right was {right:?}");
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);

        let mut ellipse_scene = Scene::new(32.0, 32.0, black()).unwrap();
        let ellipse_id = NodeId::new("gradient-ellipse").unwrap();
        let mut ellipse = Node::new(
            ellipse_id,
            NodeKind::Ellipse {
                radii: Vec2::new(16.0, 16.0),
            },
        );
        ellipse.material.fill_gradient = Some(Gradient::linear(90.0, stops()));
        ellipse_scene.add_node(ellipse).unwrap();
        let rounded = renderer()
            .render(
                &ellipse_scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        assert_eq!(rounded.frame.pixel(0, 0), Some([0, 0, 0, 255]));
        let center = rounded.frame.pixel(16, 16).unwrap();
        assert!(center[0] > 100 && center[2] > 100, "center was {center:?}");
    }

    #[test]
    fn node_masks_clip_scene_content() {
        use ninocut_scene::{Mask, MaskId, MaskShape};

        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("masked").unwrap();
        let mut rect = Node::rect(id.clone(), Vec2::new(32.0, 32.0));
        rect.material.fill = Some(red());
        rect.masks.push(Mask::new(
            MaskId::new("right-half").unwrap(),
            MaskShape::Rect {
                x: 16.0,
                y: 0.0,
                width: 16.0,
                height: 32.0,
                corner_radius: 0.0,
            },
        ));
        scene.add_node(rect).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(8, 16), Some([0, 0, 0, 255]));
        assert_eq!(rendered.frame.pixel(24, 16), Some([255, 0, 0, 255]));
    }

    #[test]
    fn path_nodes_render_fill_and_centered_stroke() {
        use ninocut_scene::{NodeKind, PathCommand, PathFillRule};

        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("path").unwrap();
        let mut path = Node::new(
            id.clone(),
            NodeKind::Path {
                commands: vec![
                    PathCommand::MoveTo {
                        to: Vec2::new(0.0, 0.0),
                    },
                    PathCommand::LineTo {
                        to: Vec2::new(32.0, 0.0),
                    },
                    PathCommand::LineTo {
                        to: Vec2::new(16.0, 32.0),
                    },
                    PathCommand::Close,
                ],
                closed: true,
                fill_rule: PathFillRule::NonZero,
            },
        );
        path.material.fill = Some(red());
        scene.add_node(path).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let inside = rendered.frame.pixel(16, 8).unwrap();
        assert!(inside[0] > 200, "inside was {inside:?}");
        assert_eq!(rendered.frame.pixel(2, 30), Some([0, 0, 0, 255]));
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_stroke"),
            "{:?}",
            rendered.warnings
        );
    }

    fn gpu_render_or_skip(
        scene: &Scene,
        assets: &AssetMap,
    ) -> Option<super::RenderedFrame> {
        let renderer = match SceneRenderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU parity check: {error}");
                return None;
            }
        };
        let rendered = renderer
            .render(scene, assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"),
            "2D GPU render must not fall back to CPU: {:?}",
            rendered.warnings
        );
        Some(rendered)
    }

    fn assert_frames_match(left: &Frame, right: &Frame, tolerance: i16, label: &str) {
        assert_eq!((left.width(), left.height()), (right.width(), right.height()));
        for y in 0..left.height() {
            for x in 0..left.width() {
                let a = left.pixel(x, y).unwrap();
                let b = right.pixel(x, y).unwrap();
                for channel in 0..4 {
                    let diff = (i16::from(a[channel]) - i16::from(b[channel])).abs();
                    assert!(
                        diff <= tolerance,
                        "{label} pixel ({x},{y}) channel {channel}: cpu={a:?} gpu={b:?} diff={diff}"
                    );
                }
            }
        }
    }

    #[test]
    fn open_cubic_path_renders_single_smooth_arch_on_cpu_and_gpu() {
        use ninocut_scene::{flatten_path, PathCommand, PathFillRule};

        let commands = vec![
            PathCommand::MoveTo {
                to: Vec2::new(10.0, 180.0),
            },
            PathCommand::CubicTo {
                control1: Vec2::new(10.0, 20.0),
                control2: Vec2::new(270.0, 20.0),
                to: Vec2::new(290.0, 180.0),
            },
        ];
        let mut scene = Scene::new(300.0, 240.0, black()).unwrap();
        let id = NodeId::new("cubic").unwrap();
        let mut path = Node::new(
            id.clone(),
            NodeKind::Path {
                commands: commands.clone(),
                closed: false,
                fill_rule: PathFillRule::NonZero,
            },
        );
        path.transform.position = Vec3::new(0.0, 0.0, 0.0);
        path.transform.anchor = Vec2::new(0.0, 0.0);
        path.material.stroke = Some(ninocut_scene::Stroke {
            color: Color::WHITE,
            width: 6.0,
        });
        scene.add_node(path).unwrap();
        let bounds = scene.node(&id).unwrap().local_bounds();
        assert!((bounds.x - 10.0).abs() < 1.0e-3, "bounds {bounds:?}");
        assert!((bounds.y - 60.0).abs() < 1.0e-3, "bounds {bounds:?}");
        assert!((bounds.width - 280.0).abs() < 1.0e-3, "bounds {bounds:?}");
        assert!((bounds.height - 120.0).abs() < 1.0e-3, "bounds {bounds:?}");

        let flattened = flatten_path(&commands, false);
        let points = &flattened.contours[0].points;
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        assert_eq!(rendered.backend, Backend::Cpu);
        let frame = &rendered.frame;
        // Every painted pixel must lie within the stroke half-width plus
        // antialiasing of the single open cubic contour; a branching or
        // doubled stroke would paint pixels far from this curve.
        let mut painted = 0usize;
        for y in 0..frame.height() {
            for x in 0..frame.width() {
                let pixel = frame.pixel(x, y).unwrap();
                if pixel[0] > 0 {
                    painted += 1;
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let mut nearest = f32::INFINITY;
                    for pair in points.windows(2) {
                        let a = pair[0];
                        let b = pair[1];
                        let dx = b.x - a.x;
                        let dy = b.y - a.y;
                        let length_squared = dx * dx + dy * dy;
                        let t = if length_squared > 1.0e-12 {
                            (((px - a.x) * dx + (py - a.y) * dy) / length_squared)
                                .clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let distance = ((px - (a.x + dx * t)).powi(2)
                            + (py - (a.y + dy * t)).powi(2))
                        .sqrt();
                        nearest = nearest.min(distance);
                    }
                    assert!(
                        nearest <= 4.0,
                        "stray stroke pixel ({x},{y}) {pixel:?} at distance {nearest} from the curve"
                    );
                }
            }
        }
        assert!(painted > 100, "arch stroke painted too few pixels: {painted}");
        // Core samples along the arch (start, t=0.25, peak, t=0.75, end).
        for (x, y) in [
            (10u32, 179u32),
            (51, 90),
            (142, 60),
            (237, 90),
            (289, 179),
        ] {
            let pixel = frame.pixel(x, y).unwrap();
            assert!(pixel[0] > 200, "arch sample ({x},{y}) was {pixel:?}");
        }
        // Interior below the arch and the control-point hull area stay empty.
        for (x, y) in [
            (150u32, 120u32),
            (100, 100),
            (150, 20),
            (10, 40),
            (290, 40),
            (150, 200),
        ] {
            assert_eq!(
                frame.pixel(x, y),
                Some([0, 0, 0, 255]),
                "unexpected paint at ({x},{y})"
            );
        }

        if let Some(gpu) = gpu_render_or_skip(&scene, &AssetMap::new()) {
            assert_frames_match(&rendered.frame, &gpu.frame, 8, "open cubic path");
        }
    }

    #[test]
    fn ellipse_mask_on_pivot_image_node_uses_node_local_pixels() {
        use ninocut_scene::{
            AnchorMode, ImageFit, Mask, MaskId, MaskShape,
        };

        let asset = AssetId::new("avatar").unwrap();
        let build_scene = |center: Vec2, asset: AssetId| {
            let mut scene = Scene::new(96.0, 96.0, black()).unwrap();
            let id = NodeId::new("avimg").unwrap();
            let mut node = Node::new(
                id.clone(),
                NodeKind::Image {
                    asset,
                    size: Vec2::new(66.0, 66.0),
                    fit: ImageFit::Fill,
                    corner_radii: ninocut_scene::CornerRadii::uniform(0.0),
                },
            );
            node.transform.position = Vec3::new(48.0, 48.0, 0.0);
            node.transform.anchor = Vec2::new(0.5, 0.5);
            node.anchor_mode = AnchorMode::Pivot;
            let mut mask = Mask::new(
                MaskId::new("circ").unwrap(),
                MaskShape::Ellipse {
                    center,
                    radii: Vec2::new(31.0, 31.0),
                },
            );
            mask.feather = 1.5;
            node.masks.push(mask);
            scene.add_node(node).unwrap();
            (scene, id)
        };
        let (scene, id) = build_scene(Vec2::new(0.0, 0.0), asset.clone());
        let (offset_scene, _) = build_scene(Vec2::new(32.0, 32.0), asset.clone());
        let mut assets = AssetMap::new();
        let _ = assets.insert_image(
            asset,
            Frame::filled(66, 66, Color::WHITE).unwrap(),
        );
        let bounds = scene.node(&id).unwrap().local_bounds();
        assert_eq!(bounds, Rect::new(-33.0, -33.0, 66.0, 66.0));
        let rendered = renderer()
            .render(&scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        let frame = &rendered.frame;
        assert!(
            frame.pixel(48, 48).unwrap()[0] > 250,
            "center must be visible: {:?}",
            frame.pixel(48, 48)
        );
        assert!(
            frame.pixel(48, 19).unwrap()[0] > 200,
            "inside near the top must be visible: {:?}",
            frame.pixel(48, 19)
        );
        for (x, y) in [(16u32, 16u32), (16, 79), (79, 16), (79, 79)] {
            assert_eq!(
                frame.pixel(x, y),
                Some([0, 0, 0, 255]),
                "corner ({x},{y}) must be clipped by the ellipse mask"
            );
        }
        if let Some(gpu) = gpu_render_or_skip(&scene, &assets) {
            assert_frames_match(&rendered.frame, &gpu.frame, 8, "ellipse mask image node");
        }

        // Node-local coordinates are pivot-local: center 32,32 only overlaps
        // the positive quadrant of the [-33,33] local box, reproducing the
        // rectangular fragment seen when intrinsic 0..66 coordinates are used
        // on a pivot node.
        let offset = renderer()
            .render(&offset_scene, &assets, 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(offset.frame.pixel(48, 48), Some([0, 0, 0, 255]));
        assert_eq!(offset.frame.pixel(30, 30), Some([0, 0, 0, 255]));
        assert!(
            offset.frame.pixel(70, 70).unwrap()[0] > 250,
            "positive local quadrant remains visible: {:?}",
            offset.frame.pixel(70, 70)
        );
    }

    #[test]
    fn glow_and_color_adjust_effects_render() {
        use ninocut_scene::Effect;

        let mut scene = Scene::new(32.0, 32.0, black()).unwrap();
        let id = NodeId::new("adjusted").unwrap();
        let mut rect = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
        rect.transform.position = Vec3::new(4.0, 4.0, 0.0);
        rect.material.fill = Some(red());
        rect.effects.push(Effect::ColorAdjust {
            brightness: 1.0,
            contrast: 1.0,
            saturation: 0.0,
        });
        scene.add_node(rect).unwrap();
        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let pixel = rendered.frame.pixel(8, 8).unwrap();
        assert!(
            pixel[0] == pixel[1] && pixel[1] == pixel[2],
            "not grayscale: {pixel:?}"
        );

        let mut glow_scene = Scene::new(32.0, 32.0, black()).unwrap();
        let glow_id = NodeId::new("glow").unwrap();
        let mut dot = Node::new(
            glow_id,
            NodeKind::Ellipse {
                radii: Vec2::new(4.0, 4.0),
            },
        );
        dot.transform.position = Vec3::new(12.0, 12.0, 0.0);
        dot.material.fill = Some(Color::WHITE);
        dot.effects.push(Effect::Glow {
            color: Color::from_srgba8(255, 0, 0, 255),
            radius: 6.0,
            intensity: 1.0,
        });
        glow_scene.add_node(dot).unwrap();
        let glow = renderer()
            .render(
                &glow_scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        assert_eq!(glow.frame.pixel(16, 16), Some([255, 255, 255, 255]));
        let halo = glow.frame.pixel(6, 16).unwrap();
        assert!(halo[0] > 30, "halo was {halo:?}");
    }

    #[test]
    fn slide_and_dip_to_color_overlay_transitions_render() {
        use std::sync::Arc;
        use ninocut_anim::TransitionKind;
        use ninocut_render::Frame;

        let scene = Scene::new(16.0, 16.0, black()).unwrap();
        let frame = Arc::new(
            Frame::from_rgba8(2, 2, vec![0, 0, 255, 255].repeat(4)).unwrap(),
        );
        let slide = crate::timeline::TimelineOverlay {
            id: NodeId::new("timeline:slide").unwrap(),
            frame: Arc::clone(&frame),
            opacity: 1.0,
            transition: Some(crate::timeline::TimelineOverlayTransition {
                kind: TransitionKind::Slide,
                visible: 0.5,
            }),
        };
        let rendered = renderer()
            .render_with_overlays(
                &scene,
                &AssetMap::new(),
                &[slide],
                0,
                rate(),
                RenderOptions { width: Some(16), height: Some(16), backend: Backend::Cpu, motion_blur: None },
            )
            .unwrap();
        assert_eq!(rendered.frame.pixel(4, 8), Some([0, 0, 0, 255]));
        let right = rendered.frame.pixel(12, 8).unwrap();
        assert!(right[2] > 240, "slide right was {right:?}");

        let dip = crate::timeline::TimelineOverlay {
            id: NodeId::new("timeline:dip").unwrap(),
            frame,
            opacity: 1.0,
            transition: Some(crate::timeline::TimelineOverlayTransition {
                kind: TransitionKind::DipToColor,
                visible: 0.5,
            }),
        };
        let rendered = renderer()
            .render_with_overlays(
                &scene,
                &AssetMap::new(),
                &[dip],
                0,
                rate(),
                RenderOptions { width: Some(16), height: Some(16), backend: Backend::Cpu, motion_blur: None },
            )
            .unwrap();
        let dipped = rendered.frame.pixel(8, 8).unwrap();
        assert_eq!(dipped[3], 255);
        assert!(dipped[2] > 100 && dipped[2] < 240, "dipped was {dipped:?}");
    }

    #[test]
    fn generic_channels_animate_masks_gradients_and_effects() {
        use ninocut_scene::{Effect, Gradient, GradientStop, Mask, MaskId, MaskShape};

        let mut scene = Scene::new(16.0, 16.0, black()).unwrap();
        let id = NodeId::new("animated").unwrap();
        let mut rect = Node::rect(id.clone(), Vec2::new(16.0, 16.0));
        rect.material.fill_gradient = Some(Gradient::linear(
            0.0,
            vec![
                GradientStop {
                    color: red(),
                    position: Some(0.0),
                },
                GradientStop {
                    color: Color::from_srgba8(0, 0, 255, 255),
                    position: Some(1.0),
                },
            ],
        ));
        rect.effects.push(Effect::ColorAdjust {
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        rect.masks.push(Mask::new(
            MaskId::new("mask").unwrap(),
            MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 16.0,
                height: 16.0,
                corner_radius: 0.0,
            },
        ));
        scene.add_node(rect).unwrap();
        let mut clip = AnimationClip::new(
            ClipId::new("animate").unwrap(),
            "Animate",
            Time::new(1, 1).unwrap(),
        )
        .unwrap();
        clip.add_channel(
            AnimationChannel::new(
                PropertyPath::GenericColor("gradient.stop.0.color".to_owned()),
                vec![
                    Keyframe::new(
                        Time::ZERO,
                        AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
                    ),
                    Keyframe::new(
                        Time::new(1, 1).unwrap(),
                        AnimValue::color(Color::from_srgba8(0, 0, 255, 255)),
                    ),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        clip.add_channel(
            AnimationChannel::new(
                PropertyPath::GenericScalar("mask.mask.opacity".to_owned()),
                vec![
                    Keyframe::new(Time::ZERO, AnimValue::scalar(0.0)),
                    Keyframe::new(Time::new(1, 1).unwrap(), AnimValue::scalar(1.0)),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        scene.attach_animation(&id, clip).unwrap();

        let renderer = renderer();
        let first = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(first.frame.pixel(8, 8), Some([0, 0, 0, 255]));
        let later = renderer
            .render(&scene, &AssetMap::new(), 15, rate(), RenderOptions::default())
            .unwrap();
        let pixel = later.frame.pixel(8, 8).unwrap();
        assert!(pixel[0] < 80 && pixel[2] > 60, "later was {pixel:?}");
        assert_ne!(first.frame.pixels(), later.frame.pixels());
    }

    #[test]
    fn text_warning_mapping_reports_truncation_and_clipping_details() {
        let id = NodeId::new("text").unwrap();
        let mut warnings = Vec::new();
        super::push_text_warnings(
            &mut warnings,
            &id,
            &[
                ninocut_text::TextWarning::Truncated { hidden_lines: 3 },
                ninocut_text::TextWarning::Clipped { hidden_lines: 2 },
                ninocut_text::TextWarning::Clipped { hidden_lines: 2 },
            ],
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert_eq!(warnings[0].code, "text_truncated");
        assert!(warnings[0].message.contains('3'));
        assert!(warnings[0].message.contains("max_lines"));
        assert_eq!(warnings[1].code, "text_truncated");
        assert!(warnings[1].message.contains('2'));
        assert!(warnings[1].message.contains("clipped"));
        assert_eq!(warnings[0].node.as_ref(), Some(&id));
    }

    struct NodeEffectHost {
        calls: RefCell<Vec<(NodeId, usize, u64)>>,
    }

    impl PluginEffectHost for NodeEffectHost {
        fn apply(
            &self,
            _effect: &LayerPluginEffect,
            context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.calls.borrow_mut().push((
                context.node.clone(),
                context.effect_index,
                context.frame_index,
            ));
            let mut output = frame.clone();
            for pixel in output.pixels_mut().chunks_exact_mut(4) {
                if pixel[3] > 0 {
                    pixel[0] = 0;
                }
            }
            Ok(output)
        }
    }

    fn scene_with_plugin_effect(enabled: bool) -> (Scene, NodeId) {
        let mut scene = Scene::new(8.0, 8.0, black()).unwrap();
        let id = NodeId::new("box").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
        node.material.fill = Some(red());
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.tint".to_owned(),
            params: serde_json::json!({"mask": 255}),
            enabled,
            padding: 0.0,
        });
        scene.add_node(node).unwrap();
        (scene, id)
    }

    #[test]
    fn node_plugin_effects_require_host_in_existing_render_methods() {
        let (scene, _) = scene_with_plugin_effect(true);
        assert!(scene_has_enabled_plugin_effects(&scene));
        let error = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap_err();
        match error {
            crate::EngineError::Render(RenderError::Invalid(message)) => {
                assert!(message.contains("plugin host"), "{message}");
            }
            other => panic!("expected render invalid error, got {other:?}"),
        }
    }

    #[test]
    fn node_plugin_effects_render_with_host_and_skip_disabled_effects() {
        let (scene, id) = scene_with_plugin_effect(true);
        let host = NodeEffectHost {
            calls: RefCell::new(Vec::new()),
        };
        let rendered = renderer()
            .render_with_plugins(
                &scene,
                &AssetMap::new(),
                5,
                rate(),
                RenderOptions::default(),
                Some(&host),
            )
            .unwrap();
        assert_eq!(rendered.frame.pixel(4, 4), Some([0, 0, 0, 255]));
        assert_eq!(host.calls.borrow().as_slice(), &[(id.clone(), 0, 5)]);

        let (disabled_scene, _) = scene_with_plugin_effect(false);
        assert!(!scene_has_enabled_plugin_effects(&disabled_scene));
        let unchanged = renderer()
            .render(
                &disabled_scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        assert_eq!(unchanged.frame.pixel(4, 4), Some([255, 0, 0, 255]));
    }

    #[test]
    fn gpu_backend_renders_node_plugin_effects_without_fallback_warning() {
        let renderer = match SceneRenderer::new(Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(error) => {
                if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                    panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
                }
                eprintln!("GPU unavailable, skipping GPU test: {error}");
                return;
            }
        };
        let (scene, id) = scene_with_plugin_effect(true);
        let host = NodeEffectHost {
            calls: RefCell::new(Vec::new()),
        };
        let rendered = renderer
            .render_with_plugins(
                &scene,
                &AssetMap::new(),
                5,
                rate(),
                RenderOptions::default(),
                Some(&host),
            )
            .unwrap();
        assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
        assert!(
            !rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"),
            "plugin effects must render on the GPU without fallback: {:?}",
            rendered.warnings
        );
        assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
        assert_eq!(rendered.frame.pixel(4, 4), Some([0, 0, 0, 255]));
        assert_eq!(
            host.calls.borrow().as_slice(),
            &[(id, 0usize, 5u64)]
        );

        let (disabled_scene, _) = scene_with_plugin_effect(false);
        let unchanged = renderer
            .render(
                &disabled_scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
            )
            .unwrap();
        assert_eq!(
            unchanged.backend,
            Backend::Gpu,
            "{:?}",
            unchanged.warnings
        );
        assert!(
            !unchanged
                .warnings
                .iter()
                .any(|warning| warning.code == "gpu_cpu_fallback"),
            "{:?}",
            unchanged.warnings
        );
        assert_eq!(unchanged.frame.pixel(4, 4), Some([255, 0, 0, 255]));
    }

    #[test]
    fn dirty_rect_for_nodes_includes_enabled_plugin_padding_reach() {
        let mut scene = Scene::new(20.0, 20.0, black()).unwrap();
        let id = NodeId::new("box").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(4.0, 4.0));
        node.transform.position = Vec3::new(5.0, 5.0, 0.0);
        node.material.fill = Some(red());
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.tint".to_owned(),
            params: serde_json::json!({}),
            enabled: true,
            padding: 3.0,
        });
        scene.add_node(node).unwrap();
        let bounds = dirty_rect_for_nodes(&scene, &[id], 20, 20)
            .unwrap()
            .expect("dirty bounds");
        assert_eq!(bounds, ninocut_core::Rect::new(2.0, 2.0, 10.0, 10.0));
    }

    #[test]
    fn animation_sample_updates_node_plugin_effect_params() {
        let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.first".to_owned(),
            params: serde_json::json!({
                "intensity": 0.0,
                "count": 1,
                "enabled": true,
                "tint": [0.0, 0.0, 0.0, 1.0],
                "offset": [0.0, 0.0],
                "bias": [0.0, 0.0, 0.0],
                "quad": [0.0, 0.0, 0.0, 0.0],
                "nested": [1, 2]
            }),
            enabled: true,
            padding: 0.0,
        });
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.second".to_owned(),
            params: serde_json::json!({"intensity": 0.25, "quad": [0.0, 0.0, 0.0, 0.0]}),
            enabled: true,
            padding: 0.0,
        });

        let mut sample = AnimationSample::default();
        sample.insert(
            PropertyPath::GenericScalar("plugin_effect.0.intensity".to_owned()),
            AnimValue::scalar(0.75),
        );
        sample.insert(
            PropertyPath::GenericScalar("plugin_effect.0.count".to_owned()),
            AnimValue::scalar(3.0),
        );
        sample.insert(
            PropertyPath::GenericBool("plugin_effect.0.enabled".to_owned()),
            AnimValue::boolean(false),
        );
        sample.insert(
            PropertyPath::GenericColor("plugin_effect.0.tint".to_owned()),
            AnimValue::color(Color::new(1.5, -0.5, 0.5, 0.25)),
        );
        sample.insert(
            PropertyPath::GenericVec2("plugin_effect.0.offset".to_owned()),
            AnimValue::vec2(Vec2::new(3.0, 4.0)),
        );
        sample.insert(
            PropertyPath::GenericVec3("plugin_effect.0.bias".to_owned()),
            AnimValue::vec3(Vec3::new(1.0, 2.0, 3.0)),
        );
        sample.insert(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
            AnimValue::vec4(Vec4::new(1.5, -2.0, 3.25, 4.0)),
        );
        sample.insert(
            PropertyPath::GenericScalar("plugin_effect.1.intensity".to_owned()),
            AnimValue::scalar(0.5),
        );
        sample.insert(
            PropertyPath::GenericVec4("plugin_effect.1.quad".to_owned()),
            AnimValue::vec4(Vec4::new(-1.0, 0.5, 2.0, 0.25)),
        );

        apply_animation_sample(&mut node, &sample);

        assert_eq!(
            node.plugin_effects[0].params,
            serde_json::json!({
                "intensity": 0.75,
                "count": 3,
                "enabled": false,
                "tint": [1.0, 0.0, 0.5, 0.25],
                "offset": [3.0, 4.0],
                "bias": [1.0, 2.0, 3.0],
                "quad": [1.5, -2.0, 3.25, 4.0],
                "nested": [1, 2]
            })
        );
        assert_eq!(
            node.plugin_effects[1].params,
            serde_json::json!({
                "intensity": 0.5,
                "quad": [-1.0, 0.5, 2.0, 0.25]
            })
        );
    }

    #[test]
    fn animation_sample_ignores_missing_or_out_of_range_plugin_effect_params() {
        let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.first".to_owned(),
            params: serde_json::json!({"intensity": 0.1, "quad": [0.0, 0.0, 0.0, 0.0]}),
            enabled: true,
            padding: 0.0,
        });

        let mut sample = AnimationSample::default();
        for name in [
            "plugin_effect.0.missing",
            "plugin_effect.4.intensity",
            "plugin_effect.0.sub.value",
            "plugin_effect.0..bad",
            "plugin_effect.not-an-index.intensity",
            "plugin_effect.0",
            "plugin_effect.0.",
        ] {
            sample.insert(
                PropertyPath::GenericScalar(name.to_owned()),
                AnimValue::scalar(0.9),
            );
        }
        for name in [
            "plugin_effect.0.missing",
            "plugin_effect.4.quad",
            "plugin_effect.0.sub.value",
            "plugin_effect.0..bad",
            "plugin_effect.not-an-index.quad",
            "plugin_effect.0",
            "plugin_effect.0.",
        ] {
            sample.insert(
                PropertyPath::GenericVec4(name.to_owned()),
                AnimValue::vec4(Vec4::new(1.0, 2.0, 3.0, 4.0)),
            );
        }
        sample.insert(
            PropertyPath::GenericScalar("plugin_effect.0.intensity".to_owned()),
            AnimValue::boolean(true),
        );
        sample.insert(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
            AnimValue::scalar(0.9),
        );

        apply_animation_sample(&mut node, &sample);

        assert_eq!(
            node.plugin_effects[0].params,
            serde_json::json!({"intensity": 0.1, "quad": [0.0, 0.0, 0.0, 0.0]})
        );
    }

    #[test]
    fn animation_sample_ignores_non_finite_plugin_effect_values() {
        let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.first".to_owned(),
            params: serde_json::json!({
                "intensity": 0.25,
                "enabled": true,
                "tint": [0.25, 0.5, 0.75, 1.0],
                "offset": [1.0, 2.0],
                "bias": [1.0, 2.0, 3.0],
                "quad": [1.0, 2.0, 3.0, 4.0]
            }),
            enabled: true,
            padding: 0.0,
        });
        let original = node.plugin_effects[0].params.clone();

        let mut sample = AnimationSample::default();
        sample.insert(
            PropertyPath::GenericScalar("plugin_effect.0.intensity".to_owned()),
            AnimValue::scalar(f32::NAN),
        );
        sample.insert(
            PropertyPath::GenericColor("plugin_effect.0.tint".to_owned()),
            AnimValue::color(Color::new(f32::INFINITY, 0.5, 0.5, 1.0)),
        );
        sample.insert(
            PropertyPath::GenericVec2("plugin_effect.0.offset".to_owned()),
            AnimValue::vec2(Vec2::new(1.0, f32::NAN)),
        );
        sample.insert(
            PropertyPath::GenericVec3("plugin_effect.0.bias".to_owned()),
            AnimValue::vec3(Vec3::new(1.0, f32::NEG_INFINITY, 3.0)),
        );
        sample.insert(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
            AnimValue::vec4(Vec4::new(1.0, 2.0, f32::NAN, 4.0)),
        );

        apply_animation_sample(&mut node, &sample);

        assert_eq!(node.plugin_effects[0].params, original);
    }

    struct ParamsHost {
        params: RefCell<Vec<serde_json::Value>>,
    }

    impl PluginEffectHost for ParamsHost {
        fn apply(
            &self,
            effect: &LayerPluginEffect,
            _context: &PluginEffectContext,
            frame: &Frame,
        ) -> RenderResult<Frame> {
            self.params.borrow_mut().push(effect.params.clone());
            Ok(frame.clone())
        }
    }

    #[test]
    fn render_passes_animated_vec4_plugin_effect_params_to_host() {
        let mut scene = Scene::new(8.0, 8.0, black()).unwrap();
        let id = NodeId::new("box").unwrap();
        let mut node = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
        node.material.fill = Some(red());
        node.plugin_effects.push(PluginEffect {
            plugin: "com.example.vec4".to_owned(),
            params: serde_json::json!({"quad": [0.0, 0.0, 0.0, 0.0], "keep": true}),
            enabled: true,
            padding: 0.0,
        });
        scene.add_node(node).unwrap();
        let mut clip = AnimationClip::new(
            ClipId::new("anim").unwrap(),
            "Animate",
            Time::new(1, 1).unwrap(),
        )
        .unwrap();
        clip.add_channel(
            AnimationChannel::new(
                PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
                vec![
                    Keyframe::new(Time::ZERO, AnimValue::vec4(Vec4::ZERO)),
                    Keyframe::new(
                        Time::new(1, 1).unwrap(),
                        AnimValue::vec4(Vec4::new(1.0, 0.5, -0.25, 4.0)),
                    ),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        scene.attach_animation(&id, clip).unwrap();

        let host = ParamsHost {
            params: RefCell::new(Vec::new()),
        };
        let renderer = renderer();
        let first = renderer
            .render_with_plugins(
                &scene,
                &AssetMap::new(),
                0,
                rate(),
                RenderOptions::default(),
                Some(&host),
            )
            .unwrap();
        let middle = renderer
            .render_with_plugins(
                &scene,
                &AssetMap::new(),
                15,
                rate(),
                RenderOptions::default(),
                Some(&host),
            )
            .unwrap();
        assert_eq!(first.frame.pixel(4, 4), Some([255, 0, 0, 255]));
        assert_eq!(middle.frame.pixel(4, 4), Some([255, 0, 0, 255]));

        let params = host.params.borrow();
        assert_eq!(params.len(), 2);
        assert_eq!(
            params[0],
            serde_json::json!({"quad": [0.0, 0.0, 0.0, 0.0], "keep": true})
        );
        assert_eq!(
            params[1],
            serde_json::json!({"quad": [0.5, 0.25, -0.125, 2.0], "keep": true})
        );
    }

    #[test]
    fn track_matte_clips_target_keeps_matte_sibling_and_supports_nested_modes() {
        use ninocut_scene::{TrackMatte, TrackMatteMode};

        let mut scene = Scene::new(32.0, 40.0, black()).unwrap();
        let matte_id = NodeId::new("matte").unwrap();
        let mut matte = Node::rect(matte_id.clone(), Vec2::new(16.0, 40.0));
        matte.material.fill = Some(Color::WHITE);
        matte.transform.position = Vec3::new(0.0, -4.0, 0.0);
        scene.add_node(matte).unwrap();
        let target_id = NodeId::new("target").unwrap();
        let mut target = Node::rect(target_id.clone(), Vec2::new(24.0, 32.0));
        target.material.fill = Some(red());
        target.track_matte = Some(TrackMatte::new(matte_id));
        scene.add_node(target).unwrap();
        scene.validate().unwrap();

        let rendered = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(rendered.frame.pixel(8, 16), Some([255, 0, 0, 255]));
        assert_eq!(rendered.frame.pixel(20, 16), Some([0, 0, 0, 255]));
        // The matte layer is a normal sibling and stays visible outside the target.
        assert_eq!(rendered.frame.pixel(8, 34), Some([255, 255, 255, 255]));

        // Nested same-scope sibling reference inside a transformed group.
        let mut nested = Scene::new(32.0, 16.0, black()).unwrap();
        let group_id = NodeId::new("scope").unwrap();
        let mut group = Node::group(group_id.clone());
        group.transform.position = Vec3::new(4.0, 0.0, 0.0);
        nested.add_node(group).unwrap();
        let nested_matte_id = NodeId::new("scope-matte").unwrap();
        let mut nested_matte = Node::rect(nested_matte_id.clone(), Vec2::new(6.0, 16.0));
        nested_matte.material.fill = Some(Color::WHITE);
        nested_matte.parent = Some(group_id.clone());
        nested.add_node(nested_matte).unwrap();
        let nested_target_id = NodeId::new("scope-target").unwrap();
        let mut nested_target = Node::rect(nested_target_id.clone(), Vec2::new(12.0, 16.0));
        nested_target.material.fill = Some(red());
        nested_target.parent = Some(group_id);
        nested_target.track_matte = Some(TrackMatte::with_mode(
            nested_matte_id,
            TrackMatteMode::LumaInverted,
        ));
        nested.add_node(nested_target).unwrap();
        nested.validate().unwrap();

        let frame = renderer()
            .render(&nested, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(frame.frame.pixel(6, 8), Some([255, 255, 255, 255]));
        assert_eq!(frame.frame.pixel(12, 8), Some([255, 0, 0, 255]));
        assert_eq!(frame.frame.pixel(2, 8), Some([0, 0, 0, 255]));
        assert_eq!(frame.frame.pixel(20, 8), Some([0, 0, 0, 255]));
    }

    #[test]
    fn track_matte_composes_with_masks_effects_opacity_and_invalidates_cache() {
        use ninocut_scene::{
            Effect, Mask, MaskId, MaskShape, TrackMatte, TrackMatteMode,
        };

        let mut scene = Scene::new(16.0, 16.0, Color::TRANSPARENT).unwrap();
        let matte_id = NodeId::new("matte").unwrap();
        let mut matte = Node::rect(matte_id.clone(), Vec2::new(16.0, 16.0));
        matte.material.fill = Some(Color::WHITE);
        matte.opacity = 0.5;
        matte.masks.push(Mask::new(
            MaskId::new("left").unwrap(),
            MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: 16.0,
                corner_radius: 0.0,
            },
        ));
        scene.add_node(matte).unwrap();
        let target_id = NodeId::new("target").unwrap();
        let mut target = Node::rect(target_id.clone(), Vec2::new(16.0, 16.0));
        target.material.fill = Some(red());
        target.opacity = 0.5;
        target.track_matte = Some(TrackMatte::new(matte_id.clone()));
        scene.add_node(target).unwrap();
        scene.validate().unwrap();

        let renderer = renderer();
        let first = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        // The matte sibling itself is visible on the left (white at opacity 0.5),
        // and the matted target (coverage 0.5 for a 0.5 opacity matte, then
        // target opacity 0.5 -> alpha 0.25) composites over it:
        // 0.25 + 0.5 * 0.75 = 0.625 -> ~159.
        let left_alpha = first.frame.pixel(4, 8).unwrap()[3];
        assert!(
            (155..=163).contains(&left_alpha),
            "masked/opacity matte alpha {left_alpha}"
        );
        assert_eq!(first.frame.pixel(12, 8).unwrap()[3], 0);

        scene
            .update_node(&target_id, |node| {
                node.track_matte = Some(TrackMatte::with_mode(
                    matte_id.clone(),
                    TrackMatteMode::AlphaInverted,
                ));
                Ok(())
            })
            .unwrap();
        let second = renderer
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        let inverted_left_alpha = second.frame.pixel(4, 8).unwrap()[3];
        assert!(
            (155..=163).contains(&inverted_left_alpha),
            "semi-transparent inverted matte alpha {inverted_left_alpha}"
        );
        let right_alpha = second.frame.pixel(12, 8).unwrap()[3];
        assert!(
            (124..=130).contains(&right_alpha),
            "inverted target opacity alpha {right_alpha}"
        );
        assert_ne!(first.frame.pixels(), second.frame.pixels());

        // Native effects on the matte layer are rendered before coverage extraction.
        let mut blurred = Scene::new(32.0, 32.0, black()).unwrap();
        let blur_matte_id = NodeId::new("blur-matte").unwrap();
        let mut blur_matte = Node::rect(blur_matte_id.clone(), Vec2::new(8.0, 32.0));
        blur_matte.material.fill = Some(Color::WHITE);
        blur_matte.transform.position = Vec3::new(12.0, 0.0, 0.0);
        blur_matte.effects.push(Effect::Blur { radius: 3.0 });
        blurred.add_node(blur_matte).unwrap();
        let blur_target_id = NodeId::new("blur-target").unwrap();
        let mut blur_target = Node::rect(blur_target_id.clone(), Vec2::new(32.0, 32.0));
        blur_target.material.fill = Some(red());
        blur_target.track_matte = Some(TrackMatte::new(blur_matte_id));
        blurred.add_node(blur_target).unwrap();
        let frame = renderer
            .render(&blurred, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert!(frame.frame.pixel(10, 16).unwrap()[0] > 0);
        assert_eq!(frame.frame.pixel(2, 16), Some([0, 0, 0, 255]));
        assert_eq!(frame.frame.pixel(16, 16), Some([255, 0, 0, 255]));
    }

    #[test]
    fn track_matte_hidden_chains_dirty_bounds_and_partial_renders_are_deterministic() {
        use ninocut_scene::{TrackMatte, TrackMatteMode};

        let mut scene = Scene::new(8.0, 8.0, Color::TRANSPARENT).unwrap();
        let matte_id = NodeId::new("matte").unwrap();
        let mut matte = Node::rect(matte_id.clone(), Vec2::new(8.0, 8.0));
        matte.material.fill = Some(Color::WHITE);
        matte.visible = false;
        scene.add_node(matte).unwrap();
        let target_id = NodeId::new("target").unwrap();
        let mut target = Node::rect(target_id.clone(), Vec2::new(8.0, 8.0));
        target.material.fill = Some(red());
        target.track_matte = Some(TrackMatte::new(matte_id.clone()));
        scene.add_node(target).unwrap();
        scene.validate().unwrap();
        let hidden_alpha = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(hidden_alpha.frame.pixel(4, 4).unwrap()[3], 0);
        scene
            .update_node(&target_id, |node| {
                node.track_matte = Some(TrackMatte::with_mode(
                    matte_id.clone(),
                    TrackMatteMode::AlphaInverted,
                ));
                Ok(())
            })
            .unwrap();
        let inverted = renderer()
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(inverted.frame.pixel(4, 4), Some([255, 0, 0, 255]));

        // Acyclic chains are valid: B is matted by C, and A is matted by B.
        let mut chain = Scene::new(8.0, 8.0, black()).unwrap();
        let c_id = NodeId::new("c").unwrap();
        let mut c = Node::rect(c_id.clone(), Vec2::new(4.0, 8.0));
        c.material.fill = Some(Color::WHITE);
        chain.add_node(c).unwrap();
        let b_id = NodeId::new("b").unwrap();
        let mut b = Node::rect(b_id.clone(), Vec2::new(8.0, 8.0));
        b.material.fill = Some(red());
        b.track_matte = Some(TrackMatte::new(c_id));
        chain.add_node(b).unwrap();
        let a_id = NodeId::new("a").unwrap();
        let mut a = Node::rect(a_id.clone(), Vec2::new(8.0, 8.0));
        a.material.fill = Some(Color::from_srgba8(0, 0, 255, 255));
        a.track_matte = Some(TrackMatte::new(b_id));
        chain.add_node(a).unwrap();
        chain.validate().unwrap();
        let chain_frame = renderer()
            .render(&chain, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(chain_frame.frame.pixel(2, 4), Some([0, 0, 255, 255]));
        assert_eq!(chain_frame.frame.pixel(6, 4), Some([0, 0, 0, 255]));
        assert_eq!(
            chain_frame.frame.pixels(),
            renderer()
                .render(&chain, &AssetMap::new(), 0, rate(), RenderOptions::default())
                .unwrap()
                .frame
                .pixels()
        );

        // Dirty and bounds calculations union target and matte layers in both directions.
        let mut bounds_scene = Scene::new(100.0, 100.0, black()).unwrap();
        let shape_matte_id = NodeId::new("shape-matte").unwrap();
        let mut shape_matte = Node::rect(shape_matte_id.clone(), Vec2::new(20.0, 10.0));
        shape_matte.material.fill = Some(Color::WHITE);
        shape_matte.transform.position = Vec3::new(20.0, 20.0, 0.0);
        bounds_scene.add_node(shape_matte).unwrap();
        let shape_target_id = NodeId::new("shape-target").unwrap();
        let mut shape_target = Node::rect(shape_target_id.clone(), Vec2::new(20.0, 20.0));
        shape_target.material.fill = Some(red());
        shape_target.transform.position = Vec3::new(10.0, 10.0, 0.0);
        shape_target.track_matte = Some(TrackMatte::new(shape_matte_id.clone()));
        bounds_scene.add_node(shape_target).unwrap();
        bounds_scene.validate().unwrap();

        let target_bounds = node_world_bounds(&bounds_scene, &shape_target_id, 100, 100)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                target_bounds.x,
                target_bounds.y,
                target_bounds.width,
                target_bounds.height
            ),
            (10.0, 10.0, 30.0, 20.0)
        );
        let target_dirty = dirty_rect_for_nodes(&bounds_scene, &[shape_target_id.clone()], 100, 100)
            .unwrap()
            .unwrap();
        let matte_dirty = dirty_rect_for_nodes(&bounds_scene, &[shape_matte_id.clone()], 100, 100)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                target_dirty.x,
                target_dirty.y,
                target_dirty.width,
                target_dirty.height
            ),
            (10.0, 10.0, 30.0, 20.0)
        );
        assert_eq!(
            (
                matte_dirty.x,
                matte_dirty.y,
                matte_dirty.width,
                matte_dirty.height
            ),
            (10.0, 10.0, 30.0, 20.0)
        );

        let renderer = renderer();
        let first = renderer
            .render(&bounds_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(first.frame.pixel(35, 25), Some([255, 255, 255, 255]));
        assert_eq!(first.frame.pixel(25, 25), Some([255, 0, 0, 255]));
        bounds_scene
            .update_node(&shape_matte_id, |node| {
                node.transform.position = Vec3::new(10.0, 10.0, 0.0);
                Ok(())
            })
            .unwrap();
        bounds_scene.validate().unwrap();
        let new_bounds = dirty_rect_for_nodes(&bounds_scene, &[shape_matte_id.clone()], 100, 100)
            .unwrap()
            .unwrap();
        let dirty = Rect::new(
            target_dirty.x.min(new_bounds.x),
            target_dirty.y.min(new_bounds.y),
            target_dirty.right().max(new_bounds.right()) - target_dirty.x.min(new_bounds.x),
            target_dirty.bottom().max(new_bounds.bottom()) - target_dirty.y.min(new_bounds.y),
        );
        let full = renderer
            .render(&bounds_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .unwrap();
        assert_eq!(full.frame.pixel(35, 25), Some([0, 0, 0, 255]));
        assert_eq!(full.frame.pixel(15, 15), Some([255, 0, 0, 255]));
        let dirty_frame = renderer
            .render_dirty(
                &bounds_scene,
                &AssetMap::new(),
                &crate::HtmlStates::new(),
                0,
                rate(),
                RenderOptions::default(),
                &first.frame,
                dirty,
            )
            .unwrap();
        assert_eq!(dirty_frame.frame.pixels(), full.frame.pixels());
        assert_eq!(dirty_frame.backend, Backend::Cpu);
    }

    #[test]
    fn blank_warnings_are_filtered_and_valid_dedup_order_is_preserved() {
        let id = NodeId::new("node").unwrap();
        let mut warnings = Vec::new();
        warning(&mut warnings, &id, "", "missing code");
        warning(&mut warnings, &id, "empty_message", "   ");
        push_render_warning_dedup(&mut warnings, &id, "first", "one");
        push_render_warning_dedup(&mut warnings, &id, "first", "one");
        push_render_warning_dedup(&mut warnings, &id, "second", "two");
        push_backend_warnings(
            &mut warnings,
            vec![
                ninocut_render::RenderWarning::new("", "blank backend code"),
                ninocut_render::RenderWarning::new("blank_backend_message", "  "),
                ninocut_render::RenderWarning::new("backend", "real backend"),
            ],
        );
        assert_eq!(
            warnings
                .iter()
                .map(|warning| warning.code.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second", "backend"]
        );
        assert!(warnings.iter().all(|warning| !warning.is_blank()));
    }

    #[test]
    fn effect_generic_channels_apply_all_documented_fields() {
        use ninocut_scene::Effect;

        let mut node = Node::rect(NodeId::new("fx").unwrap(), Vec2::ONE);
        node.effects.push(Effect::Blur { radius: 0.0 });
        node.effects.push(Effect::Shadow {
            color: Color::BLACK,
            offset: Vec2::ZERO,
            blur: 0.0,
        });
        node.effects.push(Effect::ColorAdjust {
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        node.effects.push(Effect::Glow {
            color: Color::BLACK,
            radius: 0.0,
            intensity: 0.0,
        });
        let mut sample = AnimationSample::default();
        let scalar = |name: &str, value: f32| {
            (PropertyPath::GenericScalar(name.to_owned()), AnimValue::scalar(value))
        };
        for (path, value) in [
            scalar("effect.0.radius", 4.0),
            scalar("effect.1.blur", 3.0),
            scalar("effect.1.offset_x", 2.0),
            scalar("effect.1.offset_y", -5.0),
            scalar("effect.2.brightness", 1.1),
            scalar("effect.2.contrast", 1.2),
            scalar("effect.2.saturation", 1.3),
            scalar("effect.3.radius", 6.0),
            scalar("effect.3.intensity", 0.7),
        ] {
            sample.insert(path, value);
        }
        sample.insert(
            PropertyPath::GenericColor("effect.3.color".to_owned()),
            AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
        );
        sample.insert(
            PropertyPath::GenericColor("effect.1.color".to_owned()),
            AnimValue::color(Color::from_srgba8(255, 0, 0, 255)),
        );
        apply_animation_sample(&mut node, &sample);
        match node.effects[0] {
            Effect::Blur { radius } => assert!((radius - 4.0).abs() < 1e-4),
            other => panic!("unexpected effect {other:?}"),
        }
        match node.effects[1] {
            Effect::Shadow { color, offset, blur } => {
                assert_eq!(color.to_srgba8(), [255, 0, 0, 255]);
                assert_eq!(offset, Vec2::new(2.0, -5.0));
                assert!((blur - 3.0).abs() < 1e-4);
            }
            other => panic!("unexpected effect {other:?}"),
        }
        match node.effects[2] {
            Effect::ColorAdjust {
                brightness,
                contrast,
                saturation,
            } => {
                assert!((brightness - 1.1).abs() < 1e-4);
                assert!((contrast - 1.2).abs() < 1e-4);
                assert!((saturation - 1.3).abs() < 1e-4);
            }
            other => panic!("unexpected effect {other:?}"),
        }
        match node.effects[3] {
            Effect::Glow { color, radius, intensity } => {
                assert_eq!(color.to_srgba8(), [0, 255, 0, 255]);
                assert!((radius - 6.0).abs() < 1e-4);
                assert!((intensity - 0.7).abs() < 1e-4);
            }
            other => panic!("unexpected effect {other:?}"),
        }
    }
}

#[cfg(test)]
mod motion_blur_unit_tests {
    use super::{
        motion_blur_subframe_times, render_cache_key, resolve_motion_blur, MotionBlurOverride,
        RenderOptions,
    };
    use ninocut_core::{Color, FrameRate, Time};
    use crate::assets::AssetMap;
    use crate::html_bridge::HtmlStates;
    use ninocut_render::Backend;
    use ninocut_scene::{MotionBlurSettings, Scene};

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    #[test]
    fn subframe_times_are_exact_symmetric_rationals_and_exclude_shutter_endpoints() {
        let rate = FrameRate::new(2, 1).unwrap();
        let active = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 180.0,
            samples: 2,
        };
        assert_eq!(
            motion_blur_subframe_times(1, rate, active).unwrap(),
            vec![time(7, 16), time(9, 16)]
        );

        let single = MotionBlurSettings {
            samples: 1,
            ..active
        };
        assert_eq!(
            motion_blur_subframe_times(1, rate, single).unwrap(),
            vec![time(1, 2)]
        );

        let full_shutter = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 360.0,
            samples: 4,
        };
        assert_eq!(
            motion_blur_subframe_times(0, FrameRate::new(1, 1).unwrap(), full_shutter).unwrap(),
            vec![time(-3, 8), time(-1, 8), time(1, 8), time(3, 8)]
        );

        let ntsc = FrameRate::new(30000, 1001).unwrap();
        assert_eq!(
            motion_blur_subframe_times(1, ntsc, active).unwrap(),
            vec![time(7007, 240000), time(9009, 240000)]
        );

        // Zero shutter and disabled settings return exactly the frame center.
        for inactive in [
            MotionBlurSettings {
                enabled: false,
                ..full_shutter
            },
            MotionBlurSettings {
                shutter_angle_degrees: 0.0,
                samples: 8,
                ..active
            },
        ] {
            assert_eq!(
                motion_blur_subframe_times(3, rate, inactive).unwrap(),
                vec![time(3, 2)]
            );
        }
    }

    #[test]
    fn cache_key_includes_active_settings_and_stays_legacy_when_inactive() {
        let scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        let assets = AssetMap::new();
        let states = HtmlStates::new();
        let rate = FrameRate::new(30, 1).unwrap();
        let default_settings = MotionBlurSettings::default();
        let legacy_key = render_cache_key(
            &scene,
            &assets,
            &states,
            &[],
            0,
            rate,
            16,
            16,
            Backend::Cpu,
            default_settings,
        )
        .unwrap();
        assert!(!legacy_key.contains("motion_blur"));
        for inactive in [
            MotionBlurSettings {
                enabled: false,
                shutter_angle_degrees: 90.0,
                samples: 4,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 0.0,
                samples: 4,
            },
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 180.0,
                samples: 1,
            },
        ] {
            let key = render_cache_key(
                &scene,
                &assets,
                &states,
                &[],
                0,
                rate,
                16,
                16,
                Backend::Cpu,
                inactive,
            )
            .unwrap();
            assert_eq!(key, legacy_key);
        }

        let active = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 180.0,
            samples: 4,
        };
        let active_key = render_cache_key(
            &scene,
            &assets,
            &states,
            &[],
            0,
            rate,
            16,
            16,
            Backend::Cpu,
            active,
        )
        .unwrap();
        assert!(active_key.contains(":motion_blur:"));
        assert_ne!(active_key, legacy_key);
        let more_samples = MotionBlurSettings {
            samples: 8,
            ..active
        };
        let more_key = render_cache_key(
            &scene,
            &assets,
            &states,
            &[],
            0,
            rate,
            16,
            16,
            Backend::Cpu,
            more_samples,
        )
        .unwrap();
        assert_ne!(active_key, more_key);
        let wider = MotionBlurSettings {
            shutter_angle_degrees: 360.0,
            ..active
        };
        let wider_key = render_cache_key(
            &scene,
            &assets,
            &states,
            &[],
            0,
            rate,
            16,
            16,
            Backend::Cpu,
            wider,
        )
        .unwrap();
        assert_ne!(active_key, wider_key);
    }

    #[test]
    fn resolver_validates_override_bounds_and_precedence() {
        let mut scene = Scene::new(16.0, 16.0, Color::BLACK).unwrap();
        let scene_settings = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 90.0,
            samples: 4,
        };
        scene.set_motion_blur(Some(scene_settings)).unwrap();
        assert_eq!(
            resolve_motion_blur(&scene, None).unwrap(),
            scene_settings
        );
        assert_eq!(
            resolve_motion_blur(
                &scene,
                Some(MotionBlurOverride {
                    enabled: None,
                    shutter_angle_degrees: Some(240.0),
                    samples: Some(6),
                })
            )
            .unwrap(),
            MotionBlurSettings {
                enabled: true,
                shutter_angle_degrees: 240.0,
                samples: 6,
            }
        );
        assert_eq!(
            resolve_motion_blur(
                &scene,
                Some(MotionBlurOverride {
                    enabled: Some(false),
                    shutter_angle_degrees: None,
                    samples: None,
                })
            )
            .unwrap(),
            MotionBlurSettings {
                enabled: false,
                ..scene_settings
            }
        );
        for overrides in [
            MotionBlurOverride {
                enabled: Some(true),
                shutter_angle_degrees: Some(-0.1),
                samples: None,
            },
            MotionBlurOverride {
                enabled: Some(true),
                shutter_angle_degrees: Some(f32::NAN),
                samples: None,
            },
            MotionBlurOverride {
                enabled: Some(true),
                shutter_angle_degrees: Some(360.1),
                samples: None,
            },
            MotionBlurOverride {
                enabled: Some(true),
                shutter_angle_degrees: None,
                samples: Some(0),
            },
            MotionBlurOverride {
                enabled: Some(true),
                shutter_angle_degrees: None,
                samples: Some(33),
            },
        ] {
            assert!(resolve_motion_blur(&scene, Some(overrides)).is_err());
        }
        // Default RenderOptions still disables motion blur for legacy scenes.
        let defaults = RenderOptions::default();
        assert!(defaults.motion_blur.is_none());
        assert_eq!(
            resolve_motion_blur(&Scene::new(16.0, 16.0, Color::BLACK).unwrap(), None).unwrap(),
            MotionBlurSettings::default()
        );
    }
}
