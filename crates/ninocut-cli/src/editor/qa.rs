//! Read-only deterministic motion-design quality checks for `project qa`.
//!
//! The checks are bounded geometric, text-metric, and analytic heuristics over
//! a deterministic sampled frame range. They never render pixels, never write
//! files, and never mutate the project or session. Every issue aggregates the
//! sampled frames where it was detected into an explicit frame range and is
//! emitted with a concrete fix suggestion.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ninocut_core::{BlendMode, Color, ErrorCode, ErrorInfo, FrameRate, NodeId, Rect};
use ninocut_engine::{EngineError, EvaluatedNode, Project, SceneEvaluationCache};
use ninocut_scene::{Node, NodeKind, Scene};
use serde::Serialize;
use serde_json::{json, Value};

use crate::editor::common::{engine_error, read_project_json_string, ProjectArg};
use crate::feedback::{
    build_ancestor_sets, build_matte_pairs, clean, exceeds_frame, has_logo_tag, inside_rect,
    intersection, is_matte_pair, rect_has_area, rect_json, round_rect,
    SAFE_AREA_MARGIN_FRACTION,
};
use crate::output::Output;

/// Schema identifier of the motion QA payload.
pub const SCHEMA: &str = "ninocut.motion.qa/v1";
/// Default minimum readable text hold in frames.
pub const DEFAULT_MIN_TEXT_HOLD_FRAMES: u64 = 45;
/// Default maximum number of returned issues.
pub const DEFAULT_MAX_ISSUES: usize = 256;
/// Maximum accepted `--max-issues` value.
pub const MAX_ISSUES_LIMIT: usize = 1000;
/// Default crowd threshold (strictly more moving elements trigger an issue).
pub const DEFAULT_CROWD_THRESHOLD: usize = 8;
/// Maximum number of sampled frames for one QA run.
pub const MAX_SAMPLED_FRAMES: usize = 300;
/// Conservative analytic full-frame flash threshold between adjacent samples.
pub const FLASH_DELTA_THRESHOLD: f64 = 0.35;
/// Conservative translation acceleration threshold in px/s^2.
pub const JUDDER_ACCELERATION_THRESHOLD: f64 = 2000.0;
/// Conservative WCAG contrast ratio threshold for solid text/background cases.
pub const CONTRAST_MIN_RATIO: f64 = 3.0;
/// Movement tolerance in pixels between consecutive sampled frames for crowd.
pub const CROWD_MOVE_EPSILON_PX: f32 = 0.5;
/// Maximum node ids listed in one crowd issue.
pub const MAX_ISSUE_NODES: usize = 64;

const TRANSFORM_EPSILON: f32 = 0.01;
const CONTRAST_UNSUPPORTED_NOTE: &str =
    "gradients, images, video, HTML, meshes, partial or translucent backgrounds, masks, effects, and blends are not evaluated";

/// Inputs for one motion QA run.
pub struct QaRequest {
    pub frame_range: Option<String>,
    pub step: Option<u64>,
    pub min_text_hold_frames: Option<u64>,
    pub max_issues: Option<usize>,
    pub crowd_threshold: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QaPayload {
    pub schema: &'static str,
    pub project: String,
    pub session: Option<String>,
    pub width: f32,
    pub height: f32,
    pub fps: f64,
    pub frame_rate: FrameRateInfo,
    pub frame_range: FrameRange,
    pub step: u64,
    pub sampled_frames: Vec<u64>,
    pub safe_area: SafeAreaInfo,
    pub checks: Vec<CheckInfo>,
    pub issues: Vec<QaIssue>,
    pub summary: QaSummary,
    pub limits: QaLimits,
    pub heuristics: Heuristics,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct FrameRateInfo {
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SafeAreaInfo {
    pub margin_fraction: f64,
    pub margin_x: f32,
    pub margin_y: f32,
    pub bounds: Rect,
    pub applies_to: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckInfo {
    pub code: &'static str,
    pub status: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct QaIssue {
    pub index: usize,
    pub code: &'static str,
    pub severity: &'static str,
    pub node: Option<String>,
    pub nodes: Vec<String>,
    pub frame_range: FrameRange,
    pub message: String,
    pub fix: Value,
    pub suggested_action: String,
    pub details: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct QaSummary {
    pub issues_total: usize,
    pub issues_returned: usize,
    pub issues_omitted: usize,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub by_code: BTreeMap<String, usize>,
    pub sampled_frames: usize,
    pub checks_run: usize,
    pub checks_not_applicable: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QaLimits {
    pub max_sampled_frames: usize,
    pub max_issues: usize,
    pub max_issues_limit: usize,
    pub min_text_hold_frames: u64,
    pub crowd_threshold: usize,
    pub safe_area_margin_fraction: f64,
    pub flash_delta_threshold: f64,
    pub judder_acceleration_threshold_px_per_s2: f64,
    pub contrast_min_ratio: f64,
    pub not_applicable: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Heuristics {
    pub offscreen: &'static str,
    pub safe_area: &'static str,
    pub overlap: &'static str,
    pub text_hold: &'static str,
    pub crowd: &'static str,
    pub judder: &'static str,
    pub flash: &'static str,
    pub contrast: &'static str,
    pub pin_validation: &'static str,
    pub sampling: &'static str,
    pub bounds: &'static str,
    pub semantics: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AggKey {
    code: &'static str,
    severity: Severity,
    node: Option<String>,
    key_nodes: Vec<String>,
}

struct Accumulator {
    code: &'static str,
    severity: Severity,
    node: Option<String>,
    nodes: BTreeSet<String>,
    start: u64,
    end: u64,
    occurrences: u64,
    details: Value,
}

#[derive(Debug, Clone, Copy)]
struct NodeMeta {
    is_text: bool,
    empty_text: bool,
    painted: bool,
    has_logo: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct NodeBounds {
    world_bounds: Option<Rect>,
    visible_bounds: Option<Rect>,
    clipped_bounds: Option<Rect>,
}

#[derive(Debug, Clone, Copy)]
struct CrowdSample {
    on_screen: bool,
    bounds: Option<Rect>,
    transform: ninocut_core::Transform,
}

#[derive(Debug, Clone, Copy)]
struct MotionSample {
    frame: u64,
    time: f64,
    center: (f64, f64),
}

#[derive(Debug, Clone, Copy)]
struct ColorSample {
    frame: u64,
    rgb: [f64; 3],
    luma: f64,
}

struct ContrastCase {
    ratio: f64,
    foreground: Color,
    background: Color,
    composited: [f64; 3],
}

enum ContrastOutcome {
    Case(ContrastCase),
    NotEvaluated(String),
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextHoldState {
    Hidden,
    VisibleFrom(u64),
    VisibleBeforeRange,
}

enum BackgroundState {
    Scene,
    Covered(Color),
    Complex,
}

fn invalid_argument(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
}

fn qa_engine_error(error: EngineError) -> ErrorInfo {
    match error {
        EngineError::Io(error) => ErrorInfo::io("motion QA evaluation", error),
        _ => invalid_argument(format!("motion QA evaluation failed: {error}")),
    }
}

fn clean_f64(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

fn color_json(color: Color) -> Value {
    json!({
        "r": clean(color.r),
        "g": clean(color.g),
        "b": clean(color.b),
        "a": clean(color.a),
    })
}

fn parse_frame_range(value: &str) -> Result<(u64, u64), ErrorInfo> {
    let (start, end) = value.split_once(':').ok_or_else(|| {
        invalid_argument(format!(
            "invalid frame range `{value}`: frame range must use START:END"
        ))
    })?;
    let start = start
        .parse::<u64>()
        .map_err(|_| invalid_argument(format!("invalid frame range start in `{value}`")))?;
    let end = end
        .parse::<u64>()
        .map_err(|_| invalid_argument(format!("invalid frame range end in `{value}`")))?;
    if end <= start {
        return Err(invalid_argument(format!(
            "frame range end must be greater than start (got `{value}`)"
        )));
    }
    Ok((start, end))
}

fn ceil_div_u64(value: u64, divisor: u64) -> u64 {
    value / divisor + u64::from(value % divisor != 0)
}

fn sample_count(length: u64, step: u64) -> u64 {
    if length == 0 || step == 0 {
        return 0;
    }
    ceil_div_u64(length, step)
}

fn sample_frames(start: u64, end: u64, step: u64) -> Vec<u64> {
    let mut frames = Vec::new();
    let mut frame = start;
    while frame < end {
        frames.push(frame);
        match frame.checked_add(step) {
            Some(next) if next > frame => frame = next,
            _ => break,
        }
    }
    frames
}

fn project_duration_frames(project: &Project) -> u64 {
    if let Some(timeline) = &project.timeline {
        return timeline.duration_frames();
    }
    let mut max_frames = 0u64;
    for id in project.scene.preorder() {
        for clip in project.scene.animations_for(&id) {
            if let Ok(end) = clip.end() {
                max_frames = max_frames.max(project.fps.frames_in(end));
            }
        }
    }
    for (_precomp_id, definition) in project.scene.precomps() {
        for id in definition.preorder() {
            for clip in definition.animations_for(&id) {
                if let Ok(end) = clip.end() {
                    max_frames = max_frames.max(project.fps.frames_in(end));
                }
            }
        }
    }
    max_frames
}

fn frame_seconds(frame: u64, fps: FrameRate) -> f64 {
    frame as f64 * f64::from(fps.denominator) / f64::from(fps.numerator)
}

fn node_meta(scene: &Scene, node: &Node) -> NodeMeta {
    let has_children = scene
        .children(&node.id)
        .map_or(false, |children| !children.is_empty());
    let is_text = matches!(&node.kind, NodeKind::Text { .. });
    let empty_text = match &node.kind {
        NodeKind::Text { content, .. } => content.trim().is_empty(),
        _ => false,
    };
    let painted = !matches!(&node.kind, NodeKind::Group)
        && !node.adjustment
        && !matches!(&node.kind, NodeKind::Precomp { .. })
        && !(matches!(&node.kind, NodeKind::Html { .. }) && has_children);
    NodeMeta {
        is_text,
        empty_text,
        painted,
        has_logo: has_logo_tag(&node.tags),
    }
}

fn node_bounds(evaluated: &EvaluatedNode, frame_rect: Rect) -> NodeBounds {
    let mut world_bounds = evaluated
        .world_bounds
        .filter(|rect| rect_has_area(*rect));
    let mut visible_bounds = if evaluated.effective_visible {
        evaluated
            .visible_world_bounds
            .filter(|rect| rect_has_area(*rect))
    } else {
        None
    };
    if evaluated.effective_visible
        && matches!(&evaluated.node.kind, NodeKind::Mesh3D { size: None, .. })
        && visible_bounds.is_none()
    {
        visible_bounds = Some(frame_rect);
        if world_bounds.is_none() {
            world_bounds = Some(frame_rect);
        }
    }
    let clipped_bounds = visible_bounds.and_then(|bounds| intersection(bounds, frame_rect));
    NodeBounds {
        world_bounds,
        visible_bounds,
        clipped_bounds,
    }
}

fn node_has_unsupported_contrast_features(node: &Node) -> bool {
    !node.effects.is_empty()
        || !node.plugin_effects.is_empty()
        || !node.masks.is_empty()
        || node.blend_mode != BlendMode::Normal
        || node.adjustment
}

fn solid_background_color(node: &Node, effective_opacity: f32) -> Option<Color> {
    if !matches!(&node.kind, NodeKind::Rect { .. } | NodeKind::Ellipse { .. }) {
        return None;
    }
    if node_has_unsupported_contrast_features(node) {
        return None;
    }
    if node.material.fill_gradient.is_some()
        || node.material.stroke_gradient.is_some()
        || node.material.stroke.is_some()
    {
        return None;
    }
    let fill = node.material.fill?;
    if !fill.r.is_finite()
        || !fill.g.is_finite()
        || !fill.b.is_finite()
        || !fill.a.is_finite()
    {
        return None;
    }
    if effective_opacity < 0.999 || fill.a < 0.999 {
        return None;
    }
    Some(fill.with_alpha(1.0))
}

fn relative_luminance(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0].clamp(0.0, 1.0)
        + 0.7152 * rgb[1].clamp(0.0, 1.0)
        + 0.0722 * rgb[2].clamp(0.0, 1.0)
}

fn composite_rgb(foreground: Color, background: Color, alpha: f64) -> [f64; 3] {
    let alpha = alpha.clamp(0.0, 1.0);
    let fg = [
        f64::from(foreground.r.clamp(0.0, 1.0)),
        f64::from(foreground.g.clamp(0.0, 1.0)),
        f64::from(foreground.b.clamp(0.0, 1.0)),
    ];
    let bg = [
        f64::from(background.r.clamp(0.0, 1.0)),
        f64::from(background.g.clamp(0.0, 1.0)),
        f64::from(background.b.clamp(0.0, 1.0)),
    ];
    [
        (fg[0] * alpha + bg[0] * (1.0 - alpha)).clamp(0.0, 1.0),
        (fg[1] * alpha + bg[1] * (1.0 - alpha)).clamp(0.0, 1.0),
        (fg[2] * alpha + bg[2] * (1.0 - alpha)).clamp(0.0, 1.0),
    ]
}

fn contrast_case_for_text(
    scene: &Scene,
    order: &[NodeId],
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    metas: &BTreeMap<NodeId, NodeMeta>,
    bounds_map: &BTreeMap<NodeId, NodeBounds>,
    text_id: &NodeId,
) -> Option<ContrastCase> {
    let text_evaluated = evaluated.get(text_id)?;
    if !text_evaluated.effective_visible {
        return None;
    }
    let meta = metas.get(text_id)?;
    if !meta.is_text || meta.empty_text {
        return None;
    }
    let text_bounds = bounds_map.get(text_id)?.visible_bounds?;
    let frame_rect = Rect::new(0.0, 0.0, scene.width(), scene.height());
    if !rect_has_area(text_bounds) || intersection(text_bounds, frame_rect).is_none() {
        return None;
    }
    if node_has_unsupported_contrast_features(&text_evaluated.node) {
        return None;
    }
    let mut ancestor = text_evaluated.node.parent.clone();
    let mut guard = 0usize;
    while let Some(parent_id) = ancestor {
        guard += 1;
        if guard > 4096 {
            return None;
        }
        let parent = scene.node(&parent_id)?;
        if node_has_unsupported_contrast_features(parent) {
            return None;
        }
        if matches!(
            &parent.kind,
            NodeKind::Html { .. }
                | NodeKind::Image { .. }
                | NodeKind::Video { .. }
                | NodeKind::Mesh3D { .. }
                | NodeKind::Precomp { .. }
        ) {
            return None;
        }
        ancestor = parent.parent.clone();
    }
    let text_color = match &text_evaluated.node.kind {
        NodeKind::Text { style, .. } => style.color,
        _ => return None,
    };
    if !text_color.r.is_finite()
        || !text_color.g.is_finite()
        || !text_color.b.is_finite()
        || !text_color.a.is_finite()
        || text_color.a <= 0.01
    {
        return None;
    }
    let text_order = order.iter().position(|id| id == text_id)?;
    for other_id in order.iter().skip(text_order + 1) {
        if other_id == text_id {
            continue;
        }
        let Some(other_meta) = metas.get(other_id) else {
            continue;
        };
        if !other_meta.painted || other_meta.empty_text {
            continue;
        }
        let Some(other_evaluated) = evaluated.get(other_id) else {
            continue;
        };
        if !other_evaluated.effective_visible {
            continue;
        }
        let Some(other_bounds) = bounds_map
            .get(other_id)
            .and_then(|bounds| bounds.visible_bounds)
        else {
            continue;
        };
        if intersection(other_bounds, text_bounds).is_some() {
            return None;
        }
    }
    let mut background_state = BackgroundState::Scene;
    for other_id in order.iter().take(text_order) {
        if other_id == text_id {
            continue;
        }
        let Some(other_meta) = metas.get(other_id) else {
            continue;
        };
        if !other_meta.painted || other_meta.empty_text {
            continue;
        }
        let Some(other_evaluated) = evaluated.get(other_id) else {
            continue;
        };
        if !other_evaluated.effective_visible {
            continue;
        }
        let Some(other_bounds) = bounds_map
            .get(other_id)
            .and_then(|bounds| bounds.visible_bounds)
        else {
            continue;
        };
        if intersection(other_bounds, text_bounds).is_none() {
            continue;
        }
        match solid_background_cover(
            scene,
            evaluated,
            other_id,
            other_evaluated,
            text_bounds,
            other_bounds,
        ) {
            Some(color) => background_state = BackgroundState::Covered(color),
            None => background_state = BackgroundState::Complex,
        }
    }
    let background = match background_state {
        BackgroundState::Scene => scene.background(),
        BackgroundState::Covered(color) => color,
        BackgroundState::Complex => return None,
    };
    if !background.r.is_finite()
        || !background.g.is_finite()
        || !background.b.is_finite()
        || !background.a.is_finite()
        || background.a < 0.999
    {
        return None;
    }
    let alpha = f64::from(text_color.a.clamp(0.0, 1.0))
        * f64::from(text_evaluated.effective_opacity.clamp(0.0, 1.0));
    let composited = composite_rgb(text_color, background, alpha);
    let fg_lum = relative_luminance(composited);
    let bg_rgb = [
        f64::from(background.r.clamp(0.0, 1.0)),
        f64::from(background.g.clamp(0.0, 1.0)),
        f64::from(background.b.clamp(0.0, 1.0)),
    ];
    let bg_lum = relative_luminance(bg_rgb);
    let lighter = fg_lum.max(bg_lum);
    let darker = fg_lum.min(bg_lum);
    let ratio = (lighter + 0.05) / (darker + 0.05);
    Some(ContrastCase {
        ratio,
        foreground: text_color,
        background,
        composited,
    })
}

fn contrast_for_text(
    scene: &Scene,
    order: &[NodeId],
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    metas: &BTreeMap<NodeId, NodeMeta>,
    bounds_map: &BTreeMap<NodeId, NodeBounds>,
    text_id: &NodeId,
) -> ContrastOutcome {
    if let Some(adjustment) = adjustment_affecting_text(scene, evaluated, text_id) {
        return ContrastOutcome::NotEvaluated(format!(
            "adjustment layer '{adjustment}' can alter the text or its backdrop within the composition scope; adjustment effects and blends are not modeled by the analytic contrast heuristic"
        ));
    }
    match contrast_case_for_text(scene, order, evaluated, metas, bounds_map, text_id) {
        Some(case) => ContrastOutcome::Case(case),
        None => ContrastOutcome::Skipped,
    }
}

fn adjustment_affecting_text(
    scene: &Scene,
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    text_id: &NodeId,
) -> Option<String> {
    let mut scope_parent = scene.node(text_id)?.parent.clone();
    let mut guard = 0usize;
    loop {
        guard += 1;
        if guard > 4096 {
            return None;
        }
        let siblings: &[NodeId] = match &scope_parent {
            Some(parent) => scene.children(parent).unwrap_or(&[]),
            None => scene.roots(),
        };
        let mut earlier_rendered = false;
        for sibling_id in siblings {
            let Some(sibling) = evaluated.get(sibling_id) else {
                continue;
            };
            let rendered = sibling.effective_visible;
            if sibling.node.adjustment {
                if rendered && earlier_rendered {
                    return Some(sibling_id.as_str().to_owned());
                }
            } else if rendered {
                earlier_rendered = true;
            }
        }
        scope_parent = match &scope_parent {
            Some(parent) => scene.node(parent).and_then(|node| node.parent.clone()),
            None => break,
        };
    }
    None
}

fn solid_background_cover(
    scene: &Scene,
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    background_id: &NodeId,
    background: &EvaluatedNode,
    text_bounds: Rect,
    shape_bounds: Rect,
) -> Option<Color> {
    let color = solid_background_color(&background.node, background.effective_opacity)?;
    if !node_chain_axis_aligned(scene, evaluated, background_id) {
        return None;
    }
    match &background.node.kind {
        NodeKind::Rect { corner_radii, .. } => {
            let radii = [
                corner_radii.top_left,
                corner_radii.top_right,
                corner_radii.bottom_right,
                corner_radii.bottom_left,
            ];
            if radii.iter().any(|radius| !radius.is_finite() || *radius < 0.0) {
                return None;
            }
            let radius = radii.into_iter().fold(f32::INFINITY, f32::min);
            if radius <= 0.0 {
                inside_rect(text_bounds, shape_bounds).then_some(color)
            } else if text_rect_inside_rounded_rect(text_bounds, shape_bounds, radius) {
                Some(color)
            } else {
                None
            }
        }
        NodeKind::Ellipse { .. } => {
            text_rect_inside_ellipse(text_bounds, shape_bounds).then_some(color)
        }
        _ => None,
    }
}

fn node_chain_axis_aligned(
    scene: &Scene,
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    id: &NodeId,
) -> bool {
    let mut current = Some(id.clone());
    let mut guard = 0usize;
    while let Some(current_id) = current {
        guard += 1;
        if guard > 4096 {
            return false;
        }
        let Some(evaluated_node) = evaluated.get(&current_id) else {
            return false;
        };
        let transform = evaluated_node.node.transform;
        if !transform.position.x.is_finite()
            || !transform.position.y.is_finite()
            || !transform.scale.x.is_finite()
            || !transform.scale.y.is_finite()
            || transform.scale.x <= 0.0
            || transform.scale.y <= 0.0
            || !transform.rotation.x.is_finite()
            || !transform.rotation.y.is_finite()
            || !transform.rotation.z.is_finite()
            || transform.rotation.x.abs() > 1.0e-4
            || transform.rotation.y.abs() > 1.0e-4
            || transform.rotation.z.abs() > 1.0e-4
        {
            return false;
        }
        current = scene
            .node(&current_id)
            .and_then(|node| node.parent.clone());
    }
    true
}

fn text_rect_corners(rect: Rect) -> [(f32, f32); 4] {
    [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.right(), rect.bottom()),
        (rect.left(), rect.bottom()),
    ]
}

fn point_in_ellipse(bounds: Rect, x: f32, y: f32) -> bool {
    let rx = bounds.width * 0.5;
    let ry = bounds.height * 0.5;
    if !(rx > 0.0) || !(ry > 0.0) {
        return false;
    }
    let nx = (x - (bounds.x + rx)) / rx;
    let ny = (y - (bounds.y + ry)) / ry;
    nx * nx + ny * ny <= 1.0 - 1.0e-4
}

fn point_in_rounded_rect(bounds: Rect, radius: f32, x: f32, y: f32) -> bool {
    let half_width = bounds.width * 0.5;
    let half_height = bounds.height * 0.5;
    if !(half_width > 0.0) || !(half_height > 0.0) {
        return false;
    }
    let radius = radius.clamp(0.0, half_width.min(half_height));
    let center_x = bounds.x + half_width;
    let center_y = bounds.y + half_height;
    let qx = (x - center_x).abs() - (half_width - radius);
    let qy = (y - center_y).abs() - (half_height - radius);
    let outside_x = qx.max(0.0);
    let outside_y = qy.max(0.0);
    let distance =
        (outside_x * outside_x + outside_y * outside_y).sqrt() + qx.max(qy).min(0.0) - radius;
    distance <= -1.0e-4
}

fn text_rect_inside_ellipse(text_bounds: Rect, shape_bounds: Rect) -> bool {
    if !rect_has_area(text_bounds) || !rect_has_area(shape_bounds) {
        return false;
    }
    text_rect_corners(text_bounds)
        .into_iter()
        .all(|(x, y)| point_in_ellipse(shape_bounds, x, y))
}

fn text_rect_inside_rounded_rect(text_bounds: Rect, shape_bounds: Rect, radius: f32) -> bool {
    if !rect_has_area(text_bounds) || !rect_has_area(shape_bounds) {
        return false;
    }
    text_rect_corners(text_bounds)
        .into_iter()
        .all(|(x, y)| point_in_rounded_rect(shape_bounds, radius, x, y))
}

fn proxy_color(node: &Node) -> Option<Color> {
    let color = match &node.kind {
        NodeKind::Text { style, .. } => style.color,
        NodeKind::Rect { .. } | NodeKind::Ellipse { .. } | NodeKind::Path { .. } => {
            if node.material.fill_gradient.is_some() {
                return None;
            }
            node.material.fill?
        }
        _ => return None,
    };
    if color.r.is_finite()
        && color.g.is_finite()
        && color.b.is_finite()
        && color.a.is_finite()
    {
        Some(color)
    } else {
        None
    }
}

fn frame_color_proxy(
    scene: &Scene,
    order: &[NodeId],
    evaluated: &BTreeMap<NodeId, EvaluatedNode>,
    metas: &BTreeMap<NodeId, NodeMeta>,
    bounds_map: &BTreeMap<NodeId, NodeBounds>,
) -> [f64; 3] {
    let background = scene.background();
    let mut mean = [
        (f64::from(background.r.clamp(0.0, 1.0))
            * f64::from(background.a.clamp(0.0, 1.0)))
        .clamp(0.0, 1.0),
        (f64::from(background.g.clamp(0.0, 1.0))
            * f64::from(background.a.clamp(0.0, 1.0)))
        .clamp(0.0, 1.0),
        (f64::from(background.b.clamp(0.0, 1.0))
            * f64::from(background.a.clamp(0.0, 1.0)))
        .clamp(0.0, 1.0),
    ];
    let frame_area = (f64::from(scene.width()) * f64::from(scene.height())).max(1.0);
    for id in order {
        let Some(evaluated_node) = evaluated.get(id) else {
            continue;
        };
        let Some(meta) = metas.get(id) else {
            continue;
        };
        if !meta.painted || meta.empty_text || !evaluated_node.effective_visible {
            continue;
        }
        let Some(color) = proxy_color(&evaluated_node.node) else {
            continue;
        };
        let Some(bounds) = bounds_map.get(id).and_then(|bounds| bounds.clipped_bounds) else {
            continue;
        };
        if !rect_has_area(bounds) {
            continue;
        }
        let coverage =
            ((f64::from(bounds.width) * f64::from(bounds.height)) / frame_area).clamp(0.0, 1.0);
        let alpha = (coverage
            * f64::from(evaluated_node.effective_opacity.clamp(0.0, 1.0))
            * f64::from(color.a.clamp(0.0, 1.0)))
        .clamp(0.0, 1.0);
        if alpha <= 0.0 {
            continue;
        }
        let rgb = [
            f64::from(color.r.clamp(0.0, 1.0)),
            f64::from(color.g.clamp(0.0, 1.0)),
            f64::from(color.b.clamp(0.0, 1.0)),
        ];
        for channel in 0..3 {
            mean[channel] = (mean[channel] * (1.0 - alpha) + rgb[channel] * alpha).clamp(0.0, 1.0);
        }
    }
    mean
}

fn color_change_metric(left: &ColorSample, right: &ColorSample) -> f64 {
    let channel_delta = (left.rgb[0] - right.rgb[0])
        .abs()
        .max((left.rgb[1] - right.rgb[1]).abs())
        .max((left.rgb[2] - right.rgb[2]).abs());
    (left.luma - right.luma).abs().max(channel_delta)
}

fn transform_changed(left: ninocut_core::Transform, right: ninocut_core::Transform) -> bool {
    let changed = |a: f32, b: f32| (a - b).abs() > TRANSFORM_EPSILON;
    changed(left.position.x, right.position.x)
        || changed(left.position.y, right.position.y)
        || changed(left.position.z, right.position.z)
        || changed(left.rotation.x, right.rotation.x)
        || changed(left.rotation.y, right.rotation.y)
        || changed(left.rotation.z, right.rotation.z)
        || changed(left.scale.x, right.scale.x)
        || changed(left.scale.y, right.scale.y)
        || changed(left.scale.z, right.scale.z)
        || changed(left.anchor.x, right.anchor.x)
        || changed(left.anchor.y, right.anchor.y)
}

fn rect_changed(left: Rect, right: Rect, tolerance: f32) -> bool {
    (left.x - right.x).abs() > tolerance
        || (left.y - right.y).abs() > tolerance
        || (left.width - right.width).abs() > tolerance
        || (left.height - right.height).abs() > tolerance
}

fn record_event<'a>(
    map: &'a mut BTreeMap<AggKey, Accumulator>,
    code: &'static str,
    severity: Severity,
    node: Option<String>,
    key_nodes: &[String],
    nodes: &[String],
    start: u64,
    end: u64,
    details: Value,
) -> &'a mut Accumulator {
    let key = AggKey {
        code,
        severity,
        node: node.clone(),
        key_nodes: key_nodes.to_vec(),
    };
    match map.entry(key) {
        Entry::Vacant(slot) => {
            let mut node_set = BTreeSet::new();
            for id in nodes {
                node_set.insert(id.clone());
            }
            slot.insert(Accumulator {
                code,
                severity,
                node,
                nodes: node_set,
                start,
                end,
                occurrences: 1,
                details,
            })
        }
        Entry::Occupied(slot) => {
            let accumulator = slot.into_mut();
            accumulator.start = accumulator.start.min(start);
            accumulator.end = accumulator.end.max(end);
            accumulator.occurrences += 1;
            for id in nodes {
                accumulator.nodes.insert(id.clone());
            }
            accumulator
        }
    }
}

fn checks() -> Vec<CheckInfo> {
    vec![
        CheckInfo {
            code: "offscreen",
            status: "checked",
            description: "Painted leaf nodes completely outside the frame at a sampled frame (error).",
        },
        CheckInfo {
            code: "clipped_offscreen",
            status: "checked",
            description: "Painted leaf nodes extending beyond the frame edge at a sampled frame (warning).",
        },
        CheckInfo {
            code: "out_of_safe_area",
            status: "checked",
            description: "Effectively visible non-empty text and logo-tagged nodes outside the 5% frame-safe inset.",
        },
        CheckInfo {
            code: "overlap",
            status: "checked",
            description: "Geometric overlaps between painted leaf nodes, excluding ancestors and track-matte pairs.",
        },
        CheckInfo {
            code: "text_hold",
            status: "checked",
            description: "Text visible intervals that end inside the checked range and are shorter than min_text_hold_frames.",
        },
        CheckInfo {
            code: "crowd",
            status: "checked",
            description: "More than crowd_threshold visible painted leaf elements changing between two consecutive samples.",
        },
        CheckInfo {
            code: "judder",
            status: "checked",
            description: "Conservative translation acceleration discontinuity (>= 2000 px/s^2) across three consecutive samples.",
        },
        CheckInfo {
            code: "flash",
            status: "checked",
            description: "Analytic transient full-frame luminance/color proxy reversal (>= 0.35 change between adjacent samples).",
        },
        CheckInfo {
            code: "low_contrast",
            status: "checked",
            description: "Analytic solid-color text/background contrast ratio below 3.0 where the background is unambiguous.",
        },
        CheckInfo {
            code: "pin_validation",
            status: "not_applicable",
            description: "No corner-pin/perspective warp node, effect, or model exists in NinoCut; pin validation is not performed.",
        },
    ]
}

fn heuristics() -> Heuristics {
    Heuristics {
        offscreen: "axis-aligned visible node bounds from frame-evaluated animated geometry and measured text metrics vs the scene frame; effect reach, strokes, masks, and glyph overhang beyond measured text bounds are not included",
        safe_area: "frame-relative 5% inset on each side, checked for effectively visible non-empty text nodes and nodes with a logo tag segment that intersect the frame",
        overlap: "geometrically intersecting clipped bounds of effectively visible painted leaf nodes; groups, adjustment layers, precomp nodes, HTML containers, ancestor-descendant pairs, and track-matte pairs are excluded; geometric only and may be intentional",
        text_hold: "visible intervals measured from sampled frames where an effectively visible non-empty text node intersects the frame; intervals that started before the checked range are detected with a pre-range visibility probe and skipped as open-start, and only intervals both started inside the range and closed by an observed invisible sample inside the range are reported; holds still open at the range end and transitions between samples are not reported; estimated duration is first_invisible_sample_frame - first_visible_sample_frame",
        crowd: "count of distinct effectively visible painted leaf elements intersecting the frame whose sampled local transform changes or whose world bounds change by more than 0.5 px between two consecutive sampled frames; reported when strictly greater than crowd_threshold; inherited ancestor motion counts each visible leaf, while opacity/color-only changes and containers do not count",
        judder: "conservative translation acceleration heuristic on the world-bounds center of effectively visible painted leaves across three consecutive sampled frames; reports acceleration magnitude >= 2000 px/s^2; rotation/scale/opacity discontinuities, optical judder, frame-rate pulldown, and sub-sample motion are not modeled",
        flash: "analytic full-frame linear RGB/luminance proxy composited from the scene background plus solid-color painted node bounds area, effective opacity, and color in paint order; reports transient reversals with >= 0.35 max(luminance, channel) change between adjacent samples and direction reversal; not pixel-accurate; gradients, images, video, HTML, meshes, text glyph coverage, masks, and effects are not included",
        contrast: "analytic WCAG relative-luminance contrast ratio for clear solid-color text over an opaque solid scene background or an opaque solid-color rect/ellipse/rounded rect that actually covers the text with no later overlapping paint and no masks, effects, plugin effects, or non-normal blends; reports ratios below 3.0; ellipse and rounded-rect containment checks real geometry and conservatively skips rotated/uncertain shapes; adjustment layers that can affect the text or its backdrop in any composition scope skip the confident check and emit info issue low_contrast_not_evaluated; gradients, images, video, HTML, meshes, partial or translucent backgrounds, masks, effects, and blends are not evaluated",
        pin_validation: "not applicable: NinoCut has no corner-pin/perspective warp node, effect, or model, so no pin validation is performed and no fake pin issues are emitted",
        sampling: "deterministic sampled frames in START:END (end exclusive) at step; the default step is the smallest step that samples at most 300 frames; an explicit step that would exceed 300 samples fails invalid_argument; issues aggregate only the sampled frames",
        bounds: "axis-aligned scene-pixel bounds from SceneRenderer::evaluate_scene_at_frame (animation-sampled geometry and measured text layout); no pixels are rendered, no thumbnails are produced, and no files are written",
        semantics: "deterministic geometric, text-metric, and analytic heuristics only; no OCR, pixel analysis, semantic intent detection, LLM, or pixel-accurate flash/contrast measurement",
    }
}

fn print_human(payload: &QaPayload) {
    println!(
        "motion QA: {} issue(s) returned ({} total; {} error(s), {} warning(s), {} info(s)) across {} sampled frame(s) in {}:{} step {}",
        payload.summary.issues_returned,
        payload.summary.issues_total,
        payload.summary.errors,
        payload.summary.warnings,
        payload.summary.infos,
        payload.summary.sampled_frames,
        payload.frame_range.start,
        payload.frame_range.end,
        payload.step,
    );
    if payload.issues.is_empty() {
        println!("  no issues found");
    }
    for issue in &payload.issues {
        let nodes = if issue.nodes.is_empty() {
            "<frame>".to_string()
        } else {
            issue.nodes.join(",")
        };
        println!(
            "  [{}] {} {} frames {}:{} -> {}",
            issue.severity,
            issue.code,
            nodes,
            issue.frame_range.start,
            issue.frame_range.end,
            issue.suggested_action
        );
    }
    if payload.summary.issues_omitted > 0 {
        println!(
            "  ... {} issue(s) omitted (max_issues={})",
            payload.summary.issues_omitted, payload.limits.max_issues
        );
    }
    for check in &payload.checks {
        if check.status == "not_applicable" {
            println!("  not applicable: {} ({})", check.code, check.description);
        }
    }
}

/// Run the read-only motion QA checks and emit JSON or human-readable output.
pub fn qa(
    request: QaRequest,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    // Validate scalar options and frame range syntax before reading the project.
    let parsed_range = match request.frame_range.as_deref() {
        Some(value) => Some(parse_frame_range(value)?),
        None => None,
    };
    let min_text_hold_frames = request
        .min_text_hold_frames
        .unwrap_or(DEFAULT_MIN_TEXT_HOLD_FRAMES);
    if min_text_hold_frames == 0 {
        return Err(invalid_argument(
            "--min-text-hold-frames must be at least 1",
        ));
    }
    let max_issues = request.max_issues.unwrap_or(DEFAULT_MAX_ISSUES);
    if max_issues == 0 || max_issues > MAX_ISSUES_LIMIT {
        return Err(invalid_argument(format!(
            "--max-issues must be between 1 and {MAX_ISSUES_LIMIT} (got {max_issues})"
        )));
    }
    let crowd_threshold = request.crowd_threshold.unwrap_or(DEFAULT_CROWD_THRESHOLD);
    if crowd_threshold == 0 {
        return Err(invalid_argument("--crowd-threshold must be at least 1"));
    }
    if request.step == Some(0) {
        return Err(invalid_argument("--step must be at least 1"));
    }

    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let raw = read_project_json_string(&project_file)?;
    let project = Project::from_json(&raw).map_err(engine_error)?;
    let scene = &project.scene;
    let duration_frames = project_duration_frames(&project);
    let max_end = duration_frames.max(1);
    let (range_start, range_end) = match parsed_range {
        Some((start, end)) => {
            if end > max_end {
                return Err(invalid_argument(format!(
                    "frame range {start}:{end} exceeds the project duration of {duration_frames} frame(s) (end exclusive; maximum end {max_end})"
                )));
            }
            if start >= end {
                return Err(invalid_argument(
                    "frame range end must be greater than start",
                ));
            }
            (start, end)
        }
        None => (0, max_end),
    };
    let length = range_end - range_start;
    let range_step = match request.step {
        Some(step) => {
            let count = sample_count(length, step);
            if count > MAX_SAMPLED_FRAMES as u64 {
                return Err(invalid_argument(format!(
                    "--step {step} would sample {count} frames in range {range_start}:{range_end}, exceeding the maximum of {MAX_SAMPLED_FRAMES} sampled frames; increase --step or narrow --frame-range"
                )));
            }
            step
        }
        None => ceil_div_u64(length, MAX_SAMPLED_FRAMES as u64).max(1),
    };
    let frames = sample_frames(range_start, range_end, range_step);

    let renderer = crate::select_renderer("cpu")?;
    scene
        .validate()
        .map_err(|error| qa_engine_error(EngineError::from(error)))?;
    let mut evaluation_cache = SceneEvaluationCache::default();
    let frame_rect = Rect::new(0.0, 0.0, scene.width(), scene.height());
    let margin_x = (f64::from(scene.width()) * SAFE_AREA_MARGIN_FRACTION) as f32;
    let margin_y = (f64::from(scene.height()) * SAFE_AREA_MARGIN_FRACTION) as f32;
    let safe_bounds = Rect::new(
        margin_x,
        margin_y,
        (scene.width() - margin_x * 2.0).max(0.0),
        (scene.height() - margin_y * 2.0).max(0.0),
    );
    let ancestors = build_ancestor_sets(scene);
    let matte_pairs = build_matte_pairs(scene);
    let order = scene.preorder();
    let metas: BTreeMap<NodeId, NodeMeta> = scene
        .nodes()
        .map(|node| (node.id.clone(), node_meta(scene, node)))
        .collect();

    let mut accumulators: BTreeMap<AggKey, Accumulator> = BTreeMap::new();
    let mut text_runs: BTreeMap<NodeId, TextHoldState> = BTreeMap::new();
    let mut crowd_previous: Option<(u64, BTreeMap<NodeId, CrowdSample>)> = None;
    let mut judder_history: BTreeMap<NodeId, VecDeque<MotionSample>> = BTreeMap::new();
    let mut flash_previous_two: Option<ColorSample> = None;
    let mut flash_previous_one: Option<ColorSample> = None;
    if range_start > 0 {
        let probe_frame = range_start - 1;
        let probe_evaluated = renderer
            .evaluate_scene_at_frame_cached_validated(
                scene,
                Some((probe_frame, project.fps)),
                &mut evaluation_cache,
            )
            .map_err(qa_engine_error)?;
        let probe_bounds: BTreeMap<NodeId, NodeBounds> = order
            .iter()
            .filter_map(|id| {
                probe_evaluated
                    .get(id)
                    .map(|node| (id.clone(), node_bounds(node, frame_rect)))
            })
            .collect();
        for id in &order {
            let Some(meta) = metas.get(id) else {
                continue;
            };
            if !meta.is_text || meta.empty_text {
                continue;
            }
            let Some(evaluated_node) = probe_evaluated.get(id) else {
                continue;
            };
            let visible = evaluated_node.effective_visible
                && probe_bounds
                    .get(id)
                    .and_then(|bounds| bounds.clipped_bounds)
                    .is_some();
            if visible {
                text_runs.insert(id.clone(), TextHoldState::VisibleBeforeRange);
            }
        }
    }

    for &frame in &frames {
        let evaluated = renderer
            .evaluate_scene_at_frame_cached_validated(
                scene,
                Some((frame, project.fps)),
                &mut evaluation_cache,
            )
            .map_err(qa_engine_error)?;
        let bounds_map: BTreeMap<NodeId, NodeBounds> = order
            .iter()
            .filter_map(|id| {
                evaluated
                    .get(id)
                    .map(|node| (id.clone(), node_bounds(node, frame_rect)))
            })
            .collect();

        // Per-node geometry, safe-area, text-hold, and contrast checks.
        for id in &order {
            let Some(evaluated_node) = evaluated.get(id) else {
                continue;
            };
            let Some(meta) = metas.get(id) else {
                continue;
            };
            let bounds = bounds_map.get(id).copied().unwrap_or_default();
            let id_text = id.as_str().to_string();
            let single = [id_text.clone()];

            if meta.painted && !meta.empty_text && evaluated_node.effective_visible {
                if let Some(visible_bounds) = bounds.visible_bounds {
                    if bounds.clipped_bounds.is_none() {
                        let details = json!({
                            "kind": evaluated_node.node.kind.kind_name(),
                            "unclipped_bounds": rect_json(round_rect(visible_bounds)),
                            "last_sampled_frame": frame,
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "offscreen",
                            Severity::Error,
                            Some(id_text.clone()),
                            &single,
                            &single,
                            frame,
                            frame.saturating_add(1),
                            details,
                        );
                        accumulator.details["last_sampled_frame"] = json!(frame);
                        accumulator.details["unclipped_bounds"] =
                            rect_json(round_rect(visible_bounds));
                    } else if exceeds_frame(visible_bounds, frame_rect) {
                        let clipped = bounds.clipped_bounds.unwrap_or(visible_bounds);
                        let details = json!({
                            "kind": evaluated_node.node.kind.kind_name(),
                            "unclipped_bounds": rect_json(round_rect(visible_bounds)),
                            "clipped_bounds": rect_json(round_rect(clipped)),
                            "last_sampled_frame": frame,
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "clipped_offscreen",
                            Severity::Warning,
                            Some(id_text.clone()),
                            &single,
                            &single,
                            frame,
                            frame.saturating_add(1),
                            details,
                        );
                        accumulator.details["last_sampled_frame"] = json!(frame);
                        accumulator.details["clipped_bounds"] = rect_json(round_rect(clipped));
                    }
                }
            }

            if evaluated_node.effective_visible
                && !meta.empty_text
                && (meta.is_text || meta.has_logo)
                && rect_has_area(safe_bounds)
            {
                if let Some(visible_bounds) = bounds.visible_bounds {
                    if intersection(visible_bounds, frame_rect).is_some()
                        && !inside_rect(visible_bounds, safe_bounds)
                    {
                        let visible_part = bounds.clipped_bounds.unwrap_or(visible_bounds);
                        let details = json!({
                            "kind": evaluated_node.node.kind.kind_name(),
                            "safe_area": rect_json(round_rect(safe_bounds)),
                            "node_bounds": rect_json(round_rect(visible_bounds)),
                            "clipped_bounds": rect_json(round_rect(visible_part)),
                            "last_sampled_frame": frame,
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "out_of_safe_area",
                            Severity::Warning,
                            Some(id_text.clone()),
                            &single,
                            &single,
                            frame,
                            frame.saturating_add(1),
                            details,
                        );
                        accumulator.details["last_sampled_frame"] = json!(frame);
                        accumulator.details["clipped_bounds"] =
                            rect_json(round_rect(visible_part));
                    }
                }
            }

            if meta.is_text {
                let visible = !meta.empty_text
                    && evaluated_node.effective_visible
                    && bounds.clipped_bounds.is_some();
                let state = text_runs
                    .entry(id.clone())
                    .or_insert(TextHoldState::Hidden);
                if visible {
                    if *state == TextHoldState::Hidden {
                        *state = TextHoldState::VisibleFrom(frame);
                    }
                } else {
                    let previous = std::mem::replace(state, TextHoldState::Hidden);
                    if let TextHoldState::VisibleFrom(start_frame) = previous {
                        if start_frame < frame {
                            let duration = frame - start_frame;
                            if duration < min_text_hold_frames {
                                let details = json!({
                                    "estimated_duration_frames": duration,
                                    "min_estimated_duration_frames": duration,
                                    "min_text_hold_frames": min_text_hold_frames,
                                    "first_visible_frame": start_frame,
                                    "first_invisible_sample_frame": frame,
                                    "last_invisible_sample_frame": frame,
                                    "short_intervals": 1,
                                });
                                let accumulator = record_event(
                                    &mut accumulators,
                                    "text_hold",
                                    Severity::Warning,
                                    Some(id_text.clone()),
                                    &single,
                                    &single,
                                    start_frame,
                                    frame,
                                    details,
                                );
                                let existing_min = accumulator
                                    .details
                                    .get("min_estimated_duration_frames")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(duration);
                                if duration < existing_min {
                                    accumulator.details["min_estimated_duration_frames"] =
                                        json!(duration);
                                    accumulator.details["estimated_duration_frames"] =
                                        json!(duration);
                                    accumulator.details["first_visible_frame"] =
                                        json!(start_frame);
                                    accumulator.details["first_invisible_sample_frame"] =
                                        json!(frame);
                                }
                                accumulator.details["last_invisible_sample_frame"] =
                                    json!(frame);
                                accumulator.details["short_intervals"] =
                                    json!(accumulator.occurrences);
                            }
                        }
                    }
                }
            }

            if meta.is_text
                && !meta.empty_text
                && evaluated_node.effective_visible
                && bounds.clipped_bounds.is_some()
            {
                match contrast_for_text(
                    scene,
                    &order,
                    &evaluated,
                    &metas,
                    &bounds_map,
                    id,
                ) {
                    ContrastOutcome::Case(case) => {
                        if case.ratio < CONTRAST_MIN_RATIO {
                            let details = json!({
                                "contrast_ratio": clean_f64(case.ratio),
                                "min_contrast_ratio": clean_f64(case.ratio),
                                "threshold": CONTRAST_MIN_RATIO,
                                "foreground": color_json(case.foreground),
                                "background": color_json(case.background),
                                "composited_foreground_rgb": [
                                    clean_f64(case.composited[0]),
                                    clean_f64(case.composited[1]),
                                    clean_f64(case.composited[2]),
                                ],
                                "last_sampled_frame": frame,
                            });
                            let accumulator = record_event(
                                &mut accumulators,
                                "low_contrast",
                                Severity::Warning,
                                Some(id_text.clone()),
                                &single,
                                &single,
                                frame,
                                frame.saturating_add(1),
                                details,
                            );
                            let existing_min = accumulator
                                .details
                                .get("min_contrast_ratio")
                                .and_then(Value::as_f64)
                                .unwrap_or(case.ratio);
                            if case.ratio < existing_min {
                                accumulator.details["min_contrast_ratio"] =
                                    json!(clean_f64(case.ratio));
                                accumulator.details["contrast_ratio"] =
                                    json!(clean_f64(case.ratio));
                                accumulator.details["foreground"] =
                                    color_json(case.foreground);
                                accumulator.details["background"] =
                                    color_json(case.background);
                                accumulator.details["composited_foreground_rgb"] = json!([
                                    clean_f64(case.composited[0]),
                                    clean_f64(case.composited[1]),
                                    clean_f64(case.composited[2]),
                                ]);
                            }
                            accumulator.details["last_sampled_frame"] = json!(frame);
                        }
                    }
                    ContrastOutcome::NotEvaluated(reason) => {
                        let details = json!({
                            "reason": reason.clone(),
                            "last_sampled_frame": frame,
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "low_contrast_not_evaluated",
                            Severity::Info,
                            Some(id_text.clone()),
                            &single,
                            &single,
                            frame,
                            frame.saturating_add(1),
                            details,
                        );
                        accumulator.details["reason"] = json!(reason);
                        accumulator.details["last_sampled_frame"] = json!(frame);
                    }
                    ContrastOutcome::Skipped => {}
                }
            }
        }

        // Overlap pairs among visible painted leaf nodes.
        struct OverlapCandidate {
            id_text: String,
            kind: &'static str,
            is_text: bool,
            bounds: Rect,
        }
        let mut candidates: Vec<OverlapCandidate> = Vec::new();
        for id in &order {
            let Some(evaluated_node) = evaluated.get(id) else {
                continue;
            };
            let Some(meta) = metas.get(id) else {
                continue;
            };
            if !meta.painted || meta.empty_text || !evaluated_node.effective_visible {
                continue;
            }
            let Some(clipped) = bounds_map.get(id).and_then(|bounds| bounds.clipped_bounds) else {
                continue;
            };
            if !rect_has_area(clipped) {
                continue;
            }
            candidates.push(OverlapCandidate {
                id_text: id.as_str().to_string(),
                kind: evaluated_node.node.kind.kind_name(),
                is_text: meta.is_text,
                bounds: clipped,
            });
        }
        candidates.sort_by(|left, right| left.id_text.cmp(&right.id_text));
        for (index, left) in candidates.iter().enumerate() {
            for right in candidates.iter().skip(index + 1) {
                if left.id_text >= right.id_text {
                    continue;
                }
                if ancestors
                    .get(&left.id_text)
                    .is_some_and(|set| set.contains(&right.id_text))
                    || ancestors
                        .get(&right.id_text)
                        .is_some_and(|set| set.contains(&left.id_text))
                {
                    continue;
                }
                if is_matte_pair(&matte_pairs, &left.id_text, &right.id_text) {
                    continue;
                }
                let Some(overlap) = intersection(left.bounds, right.bounds) else {
                    continue;
                };
                if !rect_has_area(overlap) {
                    continue;
                }
                let (priority, left_kind, right_kind) = if left.is_text && right.is_text {
                    ("text_text", "text", "text")
                } else if left.is_text || right.is_text {
                    ("text_content", left.kind, right.kind)
                } else {
                    ("content_content", left.kind, right.kind)
                };
                let pair = vec![left.id_text.clone(), right.id_text.clone()];
                let details = json!({
                    "priority": priority,
                    "left_kind": left_kind,
                    "right_kind": right_kind,
                    "intersection": rect_json(round_rect(overlap)),
                    "last_sampled_frame": frame,
                });
                let accumulator = record_event(
                    &mut accumulators,
                    "overlap",
                    Severity::Warning,
                    Some(left.id_text.clone()),
                    &pair,
                    &pair,
                    frame,
                    frame.saturating_add(1),
                    details,
                );
                accumulator.details["last_sampled_frame"] = json!(frame);
                accumulator.details["intersection"] = rect_json(round_rect(overlap));
            }
        }

        // Crowd density between consecutive samples.
        let mut crowd_current: BTreeMap<NodeId, CrowdSample> = BTreeMap::new();
        for id in &order {
            let Some(evaluated_node) = evaluated.get(id) else {
                continue;
            };
            let Some(meta) = metas.get(id) else {
                continue;
            };
            if !meta.painted || meta.empty_text {
                continue;
            }
            let bounds = bounds_map.get(id).copied().unwrap_or_default();
            let on_screen = evaluated_node.effective_visible && bounds.clipped_bounds.is_some();
            crowd_current.insert(
                id.clone(),
                CrowdSample {
                    on_screen,
                    bounds: bounds.world_bounds.or(bounds.visible_bounds),
                    transform: evaluated_node.node.transform,
                },
            );
        }
        if let Some((previous_frame, previous)) = &crowd_previous {
            let mut moving: Vec<String> = Vec::new();
            for (id, current) in &crowd_current {
                let Some(previous_sample) = previous.get(id) else {
                    continue;
                };
                if !previous_sample.on_screen || !current.on_screen {
                    continue;
                }
                let transform_moved =
                    transform_changed(previous_sample.transform, current.transform);
                let bounds_moved = match (previous_sample.bounds, current.bounds) {
                    (Some(left), Some(right)) => {
                        rect_changed(left, right, CROWD_MOVE_EPSILON_PX)
                    }
                    _ => false,
                };
                if transform_moved || bounds_moved {
                    moving.push(id.as_str().to_string());
                }
            }
            if moving.len() > crowd_threshold {
                let moving_count = moving.len();
                let details = json!({
                    "crowd_threshold": crowd_threshold,
                    "max_moving_elements": moving_count,
                    "transitions": 1,
                    "first_transition": [*previous_frame, frame],
                    "last_transition": [*previous_frame, frame],
                    "peak_transition": [*previous_frame, frame],
                });
                let accumulator = record_event(
                    &mut accumulators,
                    "crowd",
                    Severity::Warning,
                    None,
                    &[],
                    &moving,
                    *previous_frame,
                    frame.saturating_add(1),
                    details,
                );
                let existing_max = accumulator
                    .details
                    .get("max_moving_elements")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                if moving_count >= existing_max {
                    accumulator.details["max_moving_elements"] = json!(moving_count);
                    accumulator.details["peak_transition"] =
                        json!([*previous_frame, frame]);
                }
                accumulator.details["transitions"] = json!(accumulator.occurrences);
                accumulator.details["last_transition"] = json!([*previous_frame, frame]);
            }
        }
        crowd_previous = Some((frame, crowd_current));

        // Judder / motion discontinuity across three consecutive samples.
        let mut seen_judder: BTreeSet<NodeId> = BTreeSet::new();
        for id in &order {
            let Some(evaluated_node) = evaluated.get(id) else {
                continue;
            };
            let Some(meta) = metas.get(id) else {
                continue;
            };
            if !meta.painted || meta.empty_text || !evaluated_node.effective_visible {
                continue;
            }
            let bounds = bounds_map.get(id).copied().unwrap_or_default();
            if bounds.clipped_bounds.is_none() {
                continue;
            }
            let Some(world_bounds) = bounds.world_bounds else {
                continue;
            };
            seen_judder.insert(id.clone());
            let center = (
                f64::from(world_bounds.x) + f64::from(world_bounds.width) * 0.5,
                f64::from(world_bounds.y) + f64::from(world_bounds.height) * 0.5,
            );
            let time = frame_seconds(frame, project.fps);
            let state = judder_history.entry(id.clone()).or_default();
            if state.len() == 2 {
                let a = state[0];
                let b = state[1];
                let dt_ab = b.time - a.time;
                let dt_bs = time - b.time;
                if dt_ab > 0.0 && dt_bs > 0.0 {
                    let velocity_ab = (
                        (b.center.0 - a.center.0) / dt_ab,
                        (b.center.1 - a.center.1) / dt_ab,
                    );
                    let velocity_bs = (
                        (center.0 - b.center.0) / dt_bs,
                        (center.1 - b.center.1) / dt_bs,
                    );
                    let mid_dt = (dt_ab + dt_bs) * 0.5;
                    let acceleration = ((velocity_bs.0 - velocity_ab.0).powi(2)
                        + (velocity_bs.1 - velocity_ab.1).powi(2))
                    .sqrt()
                        / mid_dt;
                    if acceleration.is_finite()
                        && acceleration >= JUDDER_ACCELERATION_THRESHOLD
                    {
                        let id_text = id.as_str().to_string();
                        let single = [id_text.clone()];
                        let details = json!({
                            "kind": evaluated_node.node.kind.kind_name(),
                            "max_acceleration_px_per_s2": clean_f64(acceleration),
                            "acceleration_px_per_s2": clean_f64(acceleration),
                            "threshold_px_per_s2": JUDDER_ACCELERATION_THRESHOLD,
                            "sample_frames": [a.frame, b.frame, frame],
                            "velocity_before_px_per_s": [
                                clean_f64(velocity_ab.0),
                                clean_f64(velocity_ab.1),
                            ],
                            "velocity_after_px_per_s": [
                                clean_f64(velocity_bs.0),
                                clean_f64(velocity_bs.1),
                            ],
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "judder",
                            Severity::Warning,
                            Some(id_text),
                            &single,
                            &single,
                            a.frame,
                            frame.saturating_add(1),
                            details,
                        );
                        let existing_max = accumulator
                            .details
                            .get("max_acceleration_px_per_s2")
                            .and_then(Value::as_f64)
                            .unwrap_or(acceleration);
                        if acceleration >= existing_max {
                            accumulator.details["max_acceleration_px_per_s2"] =
                                json!(clean_f64(acceleration));
                            accumulator.details["acceleration_px_per_s2"] =
                                json!(clean_f64(acceleration));
                            accumulator.details["sample_frames"] =
                                json!([a.frame, b.frame, frame]);
                            accumulator.details["velocity_before_px_per_s"] = json!([
                                clean_f64(velocity_ab.0),
                                clean_f64(velocity_ab.1),
                            ]);
                            accumulator.details["velocity_after_px_per_s"] = json!([
                                clean_f64(velocity_bs.0),
                                clean_f64(velocity_bs.1),
                            ]);
                            accumulator.details["kind"] =
                                json!(evaluated_node.node.kind.kind_name());
                        }
                    }
                }
            }
            state.push_back(MotionSample {
                frame,
                time,
                center,
            });
            while state.len() > 2 {
                state.pop_front();
            }
        }
        judder_history.retain(|id, _| seen_judder.contains(id));

        // Analytic full-frame flash heuristic.
        let rgb = frame_color_proxy(scene, &order, &evaluated, &metas, &bounds_map);
        let luma = relative_luminance(rgb);
        let current_sample = ColorSample {
            frame,
            rgb,
            luma,
        };
        if let (Some(before), Some(peak)) = (flash_previous_two, flash_previous_one) {
            let delta_before = color_change_metric(&before, &peak);
            let delta_after = color_change_metric(&peak, &current_sample);
            if delta_before >= FLASH_DELTA_THRESHOLD && delta_after >= FLASH_DELTA_THRESHOLD {
                let first = [
                    peak.rgb[0] - before.rgb[0],
                    peak.rgb[1] - before.rgb[1],
                    peak.rgb[2] - before.rgb[2],
                ];
                let second = [
                    current_sample.rgb[0] - peak.rgb[0],
                    current_sample.rgb[1] - peak.rgb[1],
                    current_sample.rgb[2] - peak.rgb[2],
                ];
                let first_norm =
                    (first[0] * first[0] + first[1] * first[1] + first[2] * first[2]).sqrt();
                let second_norm = (second[0] * second[0]
                    + second[1] * second[1]
                    + second[2] * second[2])
                    .sqrt();
                if first_norm > 1.0e-6 && second_norm > 1.0e-6 {
                    let dot = first[0] * second[0]
                        + first[1] * second[1]
                        + first[2] * second[2];
                    let cosine = dot / (first_norm * second_norm);
                    if cosine <= -0.5 {
                        let luma_before = peak.luma - before.luma;
                        let kind = if luma_before > 0.05 {
                            "bright"
                        } else if luma_before < -0.05 {
                            "dark"
                        } else {
                            "color"
                        };
                        let max_delta = delta_before.max(delta_after);
                        let details = json!({
                            "threshold": FLASH_DELTA_THRESHOLD,
                            "max_delta": clean_f64(max_delta),
                            "delta_before": clean_f64(delta_before),
                            "delta_after": clean_f64(delta_after),
                            "peak_frame": peak.frame,
                            "previous_sample_frame": before.frame,
                            "next_sample_frame": current_sample.frame,
                            "kind": kind,
                            "luma_before": clean_f64(before.luma),
                            "luma_peak": clean_f64(peak.luma),
                            "luma_after": clean_f64(current_sample.luma),
                            "rgb_before": [
                                clean_f64(before.rgb[0]),
                                clean_f64(before.rgb[1]),
                                clean_f64(before.rgb[2]),
                            ],
                            "rgb_peak": [
                                clean_f64(peak.rgb[0]),
                                clean_f64(peak.rgb[1]),
                                clean_f64(peak.rgb[2]),
                            ],
                            "rgb_after": [
                                clean_f64(current_sample.rgb[0]),
                                clean_f64(current_sample.rgb[1]),
                                clean_f64(current_sample.rgb[2]),
                            ],
                            "detections": 1,
                        });
                        let accumulator = record_event(
                            &mut accumulators,
                            "flash",
                            Severity::Warning,
                            None,
                            &[],
                            &[],
                            peak.frame,
                            peak.frame.saturating_add(1),
                            details,
                        );
                        let existing_max = accumulator
                            .details
                            .get("max_delta")
                            .and_then(Value::as_f64)
                            .unwrap_or(max_delta);
                        if max_delta >= existing_max {
                            accumulator.details["max_delta"] = json!(clean_f64(max_delta));
                            accumulator.details["delta_before"] = json!(clean_f64(delta_before));
                            accumulator.details["delta_after"] = json!(clean_f64(delta_after));
                            accumulator.details["peak_frame"] = json!(peak.frame);
                            accumulator.details["previous_sample_frame"] = json!(before.frame);
                            accumulator.details["next_sample_frame"] =
                                json!(current_sample.frame);
                            accumulator.details["kind"] = json!(kind);
                            accumulator.details["luma_before"] = json!(clean_f64(before.luma));
                            accumulator.details["luma_peak"] = json!(clean_f64(peak.luma));
                            accumulator.details["luma_after"] =
                                json!(clean_f64(current_sample.luma));
                            accumulator.details["rgb_before"] = json!([
                                clean_f64(before.rgb[0]),
                                clean_f64(before.rgb[1]),
                                clean_f64(before.rgb[2]),
                            ]);
                            accumulator.details["rgb_peak"] = json!([
                                clean_f64(peak.rgb[0]),
                                clean_f64(peak.rgb[1]),
                                clean_f64(peak.rgb[2]),
                            ]);
                            accumulator.details["rgb_after"] = json!([
                                clean_f64(current_sample.rgb[0]),
                                clean_f64(current_sample.rgb[1]),
                                clean_f64(current_sample.rgb[2]),
                            ]);
                        }
                        accumulator.details["detections"] = json!(accumulator.occurrences);
                    }
                }
            }
        }
        flash_previous_two = flash_previous_one;
        flash_previous_one = Some(current_sample);
    }

    let width = clean(scene.width());
    let height = clean(scene.height());
    let mut drafts: Vec<QaIssue> = Vec::new();
    for (_key, mut accumulator) in accumulators {
        let occurrences = accumulator.occurrences;
        accumulator.details["occurrences"] = json!(occurrences);
        let nodes_total = accumulator.nodes.len();
        let mut nodes: Vec<String> = accumulator.nodes.into_iter().collect();
        if nodes.len() > MAX_ISSUE_NODES {
            nodes.truncate(MAX_ISSUE_NODES);
        }
        let node = accumulator.node.clone();
        let node_label = node.as_deref().unwrap_or("<frame>");
        let range = FrameRange {
            start: accumulator.start,
            end: accumulator.end,
        };
        let details = accumulator.details;
        let (message, fix, suggested_action) = match accumulator.code {
            "offscreen" => {
                let kind = details["kind"].as_str().unwrap_or("node");
                let bounds = details["unclipped_bounds"].clone();
                (
                    format!(
                        "node '{node_label}' ({kind}) lies completely outside the {}x{} frame during checked frames {}:{} and paints no visible pixels (bounds {}x{} at {}, {})",
                        width,
                        height,
                        range.start,
                        range.end,
                        bounds["width"].as_f64().unwrap_or(0.0),
                        bounds["height"].as_f64().unwrap_or(0.0),
                        bounds["x"].as_f64().unwrap_or(0.0),
                        bounds["y"].as_f64().unwrap_or(0.0),
                    ),
                    json!({
                        "action": "move_inside_frame",
                        "target_frame": rect_json(frame_rect),
                    }),
                    format!(
                        "Move or resize node '{node_label}' so its visible bounds intersect the frame; verify with `ninocut inspect` or `ninocut node bounds`."
                    ),
                )
            }
            "clipped_offscreen" => {
                let kind = details["kind"].as_str().unwrap_or("node");
                (
                    format!(
                        "node '{node_label}' ({kind}) extends beyond the {}x{} frame and is clipped during checked frames {}:{}",
                        width, height, range.start, range.end
                    ),
                    json!({
                        "action": "move_or_resize_inside_frame",
                        "target_frame": rect_json(frame_rect),
                    }),
                    format!(
                        "Move or resize node '{node_label}' so its visible bounds fit inside the frame, or confirm the intentional bleed."
                    ),
                )
            }
            "out_of_safe_area" => {
                let kind = details["kind"].as_str().unwrap_or("node");
                (
                    format!(
                        "node '{node_label}' ({kind}) extends outside the 5% frame safe area during checked frames {}:{} (safe bounds {}x{} at {}, {})",
                        range.start,
                        range.end,
                        details["safe_area"]["width"].as_f64().unwrap_or(0.0),
                        details["safe_area"]["height"].as_f64().unwrap_or(0.0),
                        details["safe_area"]["x"].as_f64().unwrap_or(0.0),
                        details["safe_area"]["y"].as_f64().unwrap_or(0.0),
                    ),
                    json!({
                        "action": "move_inside_safe_area",
                        "margin_fraction": SAFE_AREA_MARGIN_FRACTION,
                        "safe_area": details["safe_area"].clone(),
                    }),
                    format!(
                        "Move node '{node_label}' inside the 5% safe area or reduce its size; keep text and logo elements inside the safe inset."
                    ),
                )
            }
            "overlap" => {
                let left = node_label.to_string();
                let right = nodes.get(1).cloned().unwrap_or_default();
                let left_kind = details["left_kind"].as_str().unwrap_or("node");
                let right_kind = details["right_kind"].as_str().unwrap_or("node");
                let priority = details["priority"].as_str().unwrap_or("content_content");
                (
                    format!(
                        "nodes '{left}' ({left_kind}) and '{right}' ({right_kind}) geometrically overlap during checked frames {}:{} ({priority}); overlap detection is geometric only and may be intentional",
                        range.start, range.end
                    ),
                    json!({
                        "action": "adjust_position_or_size",
                        "nodes": [left.clone(), right.clone()],
                        "priority": priority,
                    }),
                    format!(
                        "Separate nodes '{left}' and '{right}' or mask/reparent them if the overlap is unintended; geometric overlap is advisory and may be intentional."
                    ),
                )
            }
            "low_contrast" => {
                let ratio = details["min_contrast_ratio"]
                    .as_f64()
                    .unwrap_or(details["contrast_ratio"].as_f64().unwrap_or(0.0));
                (
                    format!(
                        "text node '{node_label}' has an analytic solid-color contrast ratio of {ratio} against its background during checked frames {}:{} (below conservative threshold {CONTRAST_MIN_RATIO}; {CONTRAST_UNSUPPORTED_NOTE})",
                        range.start, range.end
                    ),
                    json!({
                        "action": "adjust_text_or_background_contrast",
                        "min_contrast_ratio": CONTRAST_MIN_RATIO,
                    }),
                    format!(
                        "Raise the contrast of text node '{node_label}' (lighter text on dark backgrounds or darker text on light backgrounds) to at least {CONTRAST_MIN_RATIO}:1."
                    ),
                )
            }
            "low_contrast_not_evaluated" => {
                let reason = details["reason"]
                    .as_str()
                    .unwrap_or("the heuristic could not confidently determine the text backdrop");
                (
                    format!(
                        "text node '{node_label}' contrast was not evaluated during checked frames {}:{} because {reason}; no confident low_contrast or no-issue conclusion is emitted for this text",
                        range.start, range.end
                    ),
                    json!({
                        "action": "review_contrast_manually",
                        "reason": reason,
                    }),
                    format!(
                        "Review the contrast of text node '{node_label}' after baking or accounting for the adjustment/compositing effect, or render the frame and inspect it visually."
                    ),
                )
            }
            "text_hold" => {
                let duration = details["min_estimated_duration_frames"]
                    .as_u64()
                    .unwrap_or(0);
                let intervals = details["short_intervals"].as_u64().unwrap_or(1);
                (
                    format!(
                        "text node '{node_label}' has a visibly short hold estimate of {duration} frame(s) across {intervals} closed interval(s) during checked frames {}:{} (minimum readable hold is {min_text_hold_frames} frames; open holds and sub-step transitions are not reported)",
                        range.start, range.end
                    ),
                    json!({
                        "action": "extend_text_hold",
                        "duration_frames": min_text_hold_frames,
                        "shortfall_frames": min_text_hold_frames.saturating_sub(duration),
                    }),
                    format!(
                        "Keep text node '{node_label}' visible for at least {min_text_hold_frames} frames, or extend its clip/keyframes and rerun project qa."
                    ),
                )
            }
            "crowd" => {
                let max_moving = details["max_moving_elements"].as_u64().unwrap_or(0);
                let transitions = details["transitions"].as_u64().unwrap_or(1);
                (
                    format!(
                        "up to {max_moving} effectively visible painted elements changed between consecutive sampled frames ({transitions} transition(s)) during checked frames {}:{}; this exceeds the crowd threshold of {crowd_threshold}",
                        range.start, range.end
                    ),
                    json!({
                        "action": "reduce_simultaneous_motion",
                        "crowd_threshold": crowd_threshold,
                    }),
                    "Reduce the number of simultaneously moving visible elements, stagger their timing, or raise --crowd-threshold if the dense motion is intentional."
                        .to_string(),
                )
            }
            "judder" => {
                let kind = details["kind"].as_str().unwrap_or("node");
                let acceleration = details["max_acceleration_px_per_s2"]
                    .as_f64()
                    .unwrap_or(0.0);
                let sample_frames = details["sample_frames"].clone();
                (
                    format!(
                        "node '{node_label}' ({kind}) shows an analytic motion discontinuity with acceleration {acceleration} px/s^2 >= {JUDDER_ACCELERATION_THRESHOLD} px/s^2 across sampled frames {} during checked frames {}:{}",
                        sample_frames, range.start, range.end
                    ),
                    json!({
                        "action": "smooth_motion_or_add_easing",
                        "max_acceleration_px_per_s2": JUDDER_ACCELERATION_THRESHOLD,
                    }),
                    format!(
                        "Smooth node '{node_label}' motion with easing or intermediate keyframes so per-frame translation acceleration stays below {JUDDER_ACCELERATION_THRESHOLD} px/s^2."
                    ),
                )
            }
            "flash" => {
                let detections = details["detections"].as_u64().unwrap_or(1);
                let max_delta = details["max_delta"].as_f64().unwrap_or(0.0);
                let peak_frame = details["peak_frame"].as_u64().unwrap_or(range.start);
                let kind = details["kind"].as_str().unwrap_or("bright");
                (
                    format!(
                        "analytic full-frame flash heuristic detected {detections} transient {kind} change(s) >= {FLASH_DELTA_THRESHOLD} between adjacent samples during checked frames {}:{} (peak change {max_delta} at frame {peak_frame}; not pixel-accurate)",
                        range.start, range.end
                    ),
                    json!({
                        "action": "spread_or_reduce_flash",
                        "max_adjacent_sample_change": FLASH_DELTA_THRESHOLD,
                    }),
                    format!(
                        "Reduce the full-frame luminance/color jump around frame {peak_frame} or spread it over more frames so adjacent sampled changes stay below {FLASH_DELTA_THRESHOLD}."
                    ),
                )
            }
            other => (
                format!("issue '{other}' detected during checked frames {}:{}", range.start, range.end),
                json!({ "action": "review" }),
                "Review the reported issue and rerun project qa.".to_string(),
            ),
        };
        let mut details = details;
        if accumulator.code == "crowd" {
            details["nodes_total"] = json!(nodes_total);
            details["nodes_truncated"] = json!(nodes_total > nodes.len());
        }
        drafts.push(QaIssue {
            index: 0,
            code: accumulator.code,
            severity: accumulator.severity.as_str(),
            node,
            nodes,
            frame_range: range,
            message,
            fix,
            suggested_action,
            details,
        });
    }

    drafts.sort_by(|left, right| {
        severity_rank(left.severity)
            .cmp(&severity_rank(right.severity))
            .then_with(|| left.code.cmp(right.code))
            .then_with(|| left.node.cmp(&right.node))
            .then_with(|| left.nodes.cmp(&right.nodes))
            .then_with(|| left.frame_range.start.cmp(&right.frame_range.start))
            .then_with(|| left.frame_range.end.cmp(&right.frame_range.end))
            .then_with(|| left.message.cmp(&right.message))
    });
    drafts.dedup_by(|left, right| {
        left.code == right.code
            && left.severity == right.severity
            && left.node == right.node
            && left.nodes == right.nodes
            && left.frame_range == right.frame_range
            && left.message == right.message
    });

    let issues_total = drafts.len();
    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut infos = 0usize;
    let mut by_code: BTreeMap<String, usize> = BTreeMap::new();
    for issue in &drafts {
        match issue.severity {
            "error" => errors += 1,
            "warning" => warnings += 1,
            _ => infos += 1,
        }
        *by_code.entry(issue.code.to_string()).or_insert(0) += 1;
    }
    let issues_omitted = issues_total.saturating_sub(max_issues);
    drafts.truncate(max_issues);
    for (index, issue) in drafts.iter_mut().enumerate() {
        issue.index = index;
    }
    let issues_returned = drafts.len();
    let check_list = checks();
    let checks_run = check_list
        .iter()
        .filter(|check| check.status == "checked")
        .count();
    let checks_not_applicable = check_list.len().saturating_sub(checks_run);
    let sampled_frame_count = frames.len();
    let payload = QaPayload {
        schema: SCHEMA,
        project: project_file.display().to_string(),
        session: session_id.map(str::to_string),
        width,
        height,
        fps: f64::from(project.fps.numerator) / f64::from(project.fps.denominator),
        frame_rate: FrameRateInfo {
            numerator: project.fps.numerator,
            denominator: project.fps.denominator,
        },
        frame_range: FrameRange {
            start: range_start,
            end: range_end,
        },
        step: range_step,
        sampled_frames: frames,
        safe_area: SafeAreaInfo {
            margin_fraction: SAFE_AREA_MARGIN_FRACTION,
            margin_x: clean(margin_x),
            margin_y: clean(margin_y),
            bounds: round_rect(safe_bounds),
            applies_to: vec!["visible_text", "logo_tagged_nodes"],
        },
        checks: check_list,
        issues: drafts,
        summary: QaSummary {
            issues_total,
            issues_returned,
            issues_omitted,
            errors,
            warnings,
            infos,
            by_code,
            sampled_frames: sampled_frame_count,
            checks_run,
            checks_not_applicable,
            truncated: issues_omitted > 0,
        },
        limits: QaLimits {
            max_sampled_frames: MAX_SAMPLED_FRAMES,
            max_issues,
            max_issues_limit: MAX_ISSUES_LIMIT,
            min_text_hold_frames,
            crowd_threshold,
            safe_area_margin_fraction: SAFE_AREA_MARGIN_FRACTION,
            flash_delta_threshold: FLASH_DELTA_THRESHOLD,
            judder_acceleration_threshold_px_per_s2: JUDDER_ACCELERATION_THRESHOLD,
            contrast_min_ratio: CONTRAST_MIN_RATIO,
            not_applicable: vec!["pin_validation"],
        },
        heuristics: heuristics(),
    };
    let payload = payload;
    if output.is_json() {
        let value = serde_json::to_value(&payload)
            .map_err(|error| ErrorInfo::io("encode motion QA payload", error))?;
        ninocut_schemas::validate_document("motion-qa", &value).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("motion QA schema violation: {error}"),
            )
        })?;
        output.success("project.qa", &payload)
    } else {
        print_human(&payload);
        Ok(())
    }
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    }
}