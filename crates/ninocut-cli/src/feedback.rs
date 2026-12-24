//! Deterministic per-frame visual feedback for ninocut inspect --feedback.
//!
//! The feedback is a geometric and text-metric heuristic layer: it evaluates
//! each scene node at the requested frame with the same renderer used for the
//! frame, reports world/visible/clipped bounds in target pixels, detects likely
//! layout defects, suggests concrete follow-up actions, and optionally links
//! crops produced through the ninocut-verify evidence pack machinery.
//!
//! It deliberately does not perform OCR, semantic object recognition, or
//! temporal analysis, and it never mutates the project or scene.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, Rect};
use ninocut_engine::{EngineError, RenderWarning, SceneRenderer, TextNodeMetrics};
use ninocut_scene::{Node, NodeKind, Scene, TextBoxSize};
use ninocut_text::TextWarning;
use ninocut_verify::{
    crop_region, CropBoundsSource, EvidenceOptions, EvidencePack, FrameImage, IssueCode, Severity,
    TechnicalIssue, VerifyError, DEFAULT_CROP_PADDING, MAX_EVIDENCE_CROPS,
};
use serde::Serialize;
use serde_json::json;

/// Schema identifier of the feedback payload.
pub const SCHEMA: &str = "ninocut.inspect.feedback/v1";
/// Frame-relative safe-area inset fraction per side.
pub const SAFE_AREA_MARGIN_FRACTION: f64 = 0.05;
/// Maximum scene nodes evaluated for one feedback payload.
pub const MAX_OBJECTS: usize = 256;
/// Maximum reported issues.
pub const MAX_ISSUES: usize = 256;
/// Maximum reported overlap pairs.
pub const MAX_OVERLAPS: usize = 64;
/// Maximum evidence crops produced for feedback issues.
pub const MAX_CROPS: u32 = MAX_EVIDENCE_CROPS;
/// Pixel padding around issue bounds for evidence crops.
pub const CROP_PADDING: u32 = DEFAULT_CROP_PADDING;
/// Maximum inline preview thumbnail width in pixels.
pub const MAX_THUMBNAIL_WIDTH: u32 = 96;
/// Maximum inline preview thumbnail height in pixels.
pub const MAX_THUMBNAIL_HEIGHT: u32 = 54;
/// Maximum encoded PNG bytes embedded in the inline preview thumbnail.
pub const MAX_THUMBNAIL_BYTES: usize = 24 * 1024;

const EPSILON: f32 = 1.0e-3;

/// Inputs for one feedback evaluation.
pub struct FeedbackInput<'a> {
    pub scene: &'a Scene,
    pub renderer: &'a SceneRenderer,
    pub frame_index: u64,
    pub frame_rate: FrameRate,
    pub width: u32,
    pub height: u32,
    pub image: &'a FrameImage,
    pub warnings: &'a [RenderWarning],
    pub evidence_dir: Option<&'a Path>,
    /// Canonical session folder used to validate nested evidence directories.
    pub session_folder: &'a Path,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackPayload {
    pub schema: &'static str,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frame_rate: FrameRateInfo,
    pub preview: Preview,
    pub safe_area: SafeArea,
    pub artifacts: Artifacts,
    pub objects: Vec<FeedbackObject>,
    pub issues: Vec<FeedbackIssue>,
    pub overlaps: Vec<OverlapEntry>,
    pub summary: Summary,
    pub limits: Limits,
    pub heuristics: Heuristics,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameRateInfo {
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub artifact_path: Option<String>,
    pub artifact_relative_path: Option<String>,
    pub thumbnail: Option<Thumbnail>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Thumbnail {
    pub mime: &'static str,
    pub encoding: &'static str,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_bytes: usize,
    pub data_base64: Option<String>,
    pub omitted_reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SafeArea {
    pub margin_fraction: f64,
    pub margin_x: f32,
    pub margin_y: f32,
    pub bounds: Rect,
    pub applies_to: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Artifacts {
    pub evidence_directory: Option<String>,
    pub evidence_manifest: Option<String>,
    pub preview_frame: Option<String>,
    pub feedback_crops_directory: Option<String>,
    pub feedback_crops_manifest: Option<String>,
    pub crop_padding: u32,
    pub max_crops: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackObject {
    pub node: String,
    pub name: String,
    pub kind: &'static str,
    pub parent: Option<String>,
    pub tags: Vec<String>,
    pub container: bool,
    pub visible: bool,
    pub effective_visible: bool,
    pub opacity: f32,
    pub effective_opacity: f32,
    pub world_bounds: Option<Rect>,
    pub visible_bounds: Option<Rect>,
    pub clipped_bounds: Option<Rect>,
    pub offscreen: bool,
    pub clipped: bool,
    pub text: Option<FeedbackText>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackText {
    pub auto_size: bool,
    pub measured_width: f32,
    pub measured_height: f32,
    pub lines: usize,
    pub truncated: bool,
    pub clipped_lines: usize,
    pub empty: bool,
    pub warning_codes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FeedbackIssue {
    pub index: usize,
    pub code: &'static str,
    pub severity: &'static str,
    pub node: String,
    pub nodes: Vec<String>,
    pub frame: u64,
    pub bounds: Rect,
    pub message: String,
    pub suggested_actions: Vec<&'static str>,
    pub evidence_crop: EvidenceCropInfo,
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvidenceCropInfo {
    pub bounds: CropBoundsInt,
    pub padding: u32,
    pub bounds_source: &'static str,
    pub written: bool,
    pub omitted_reason: Option<&'static str>,
    pub file: Option<String>,
    pub relative_path: Option<String>,
    pub artifact_path: Option<String>,
    pub pack_directory: Option<String>,
    pub pack_manifest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CropBoundsInt {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct OverlapEntry {
    pub issue_index: usize,
    pub nodes: Vec<String>,
    pub priority: &'static str,
    pub bounds: Rect,
    pub severity: &'static str,
    pub message: String,
    pub suggested_actions: Vec<&'static str>,
    pub evidence_crop: EvidenceCropInfo,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub objects: usize,
    pub objects_total: usize,
    pub objects_omitted: usize,
    pub visible_objects: usize,
    pub issues: usize,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub issues_omitted: usize,
    pub overlaps: usize,
    pub overlaps_omitted: usize,
    pub crops_written: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Limits {
    pub max_objects: usize,
    pub max_issues: usize,
    pub max_overlaps: usize,
    pub max_crops: u32,
    pub crop_padding: u32,
    pub max_thumbnail_width: u32,
    pub max_thumbnail_height: u32,
    pub max_thumbnail_bytes: usize,
    pub safe_area_margin_fraction: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Heuristics {
    pub safe_area: &'static str,
    pub overlaps: &'static str,
    pub text_overflow: &'static str,
    pub bounds: &'static str,
    pub temporal: &'static str,
    pub semantics: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FeedbackSeverity {
    Error,
    Warning,
    Info,
}

impl FeedbackSeverity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

struct PendingIssue {
    code: &'static str,
    severity: FeedbackSeverity,
    node: String,
    nodes: Vec<String>,
    bounds: Rect,
    message: String,
    suggested_actions: Vec<&'static str>,
    details: serde_json::Value,
}

struct OverlapCandidate {
    priority_rank: u8,
    priority: &'static str,
    left: String,
    right: String,
    left_kind: &'static str,
    right_kind: &'static str,
    bounds: Rect,
}

#[derive(Clone)]
struct CropAssignment {
    file: String,
    relative_path: String,
    artifact_path: String,
    pack_directory: String,
    pack_manifest: String,
    bounds: CropBoundsInt,
    bounds_source: &'static str,
}

type CropKey = (IssueCode, String, Vec<String>, String);

/// Build the per-frame feedback payload and optionally write feedback crops.
pub fn build_feedback(input: &FeedbackInput<'_>) -> Result<FeedbackPayload, ErrorInfo> {
    let scene = input.scene;
    let frame_rect = Rect::new(0.0, 0.0, input.width as f32, input.height as f32);
    let zero_rect = Rect::new(0.0, 0.0, 0.0, 0.0);
    let scale_x = input.width as f32 / scene.width();
    let scale_y = input.height as f32 / scene.height();

    let margin_x = (f64::from(input.width) * SAFE_AREA_MARGIN_FRACTION) as f32;
    let margin_y = (f64::from(input.height) * SAFE_AREA_MARGIN_FRACTION) as f32;
    let safe_bounds = Rect::new(
        margin_x,
        margin_y,
        (input.width as f32 - margin_x * 2.0).max(0.0),
        (input.height as f32 - margin_y * 2.0).max(0.0),
    );

    let ancestors = build_ancestor_sets(scene);
    let matte_pairs = build_matte_pairs(scene);
    let objects_total = scene.node_count();
    let evaluated_scene = input
        .renderer
        .evaluate_scene_at_frame(scene, Some((input.frame_index, input.frame_rate)))
        .map_err(feedback_engine_error)?;

    let mut objects = Vec::new();
    let mut pending: Vec<PendingIssue> = Vec::new();

    for node in scene.nodes().take(MAX_OBJECTS) {
        let evaluated = evaluated_scene.get(&node.id).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidState,
                format!(
                    "scene node '{}' could not be evaluated at frame {}",
                    node.id, input.frame_index
                ),
            )
        })?;
        let evaluated_node = &evaluated.node;
        let id = node.id.as_str().to_string();
        let has_children = scene
            .children(&node.id)
            .map_or(false, |children| !children.is_empty());
        let container = matches!(&evaluated_node.kind, NodeKind::Group)
            || evaluated_node.adjustment
            || matches!(&evaluated_node.kind, NodeKind::Precomp { .. })
            || (matches!(&evaluated_node.kind, NodeKind::Html { .. }) && has_children);
        let painted = !matches!(&evaluated_node.kind, NodeKind::Group)
            && !evaluated_node.adjustment
            && !(matches!(&evaluated_node.kind, NodeKind::Html { .. }) && has_children);
        let is_text = matches!(&evaluated_node.kind, NodeKind::Text { .. });
        let content_empty = match &evaluated_node.kind {
            NodeKind::Text { content, .. } => content.trim().is_empty(),
            _ => false,
        };

        let mut world_bounds = evaluated
            .world_bounds
            .map(|rect| round_rect(scale_rect(rect, scale_x, scale_y)))
            .filter(|rect| rect_has_area(*rect));
        let mut visible_bounds = evaluated
            .visible_world_bounds
            .map(|rect| round_rect(scale_rect(rect, scale_x, scale_y)))
            .filter(|rect| rect_has_area(*rect));
        if evaluated.effective_visible
            && matches!(&evaluated_node.kind, NodeKind::Mesh3D { size: None, .. })
            && visible_bounds.is_none()
        {
            visible_bounds = Some(frame_rect);
            if world_bounds.is_none() {
                world_bounds = Some(frame_rect);
            }
        }
        let clipped_bounds = if evaluated.effective_visible {
            visible_bounds
                .and_then(|bounds| intersection(bounds, frame_rect))
                .map(round_rect)
        } else {
            None
        };
        let text = match (&evaluated_node.kind, evaluated.text_metrics.as_ref()) {
            (NodeKind::Text { content, .. }, Some(metrics)) => {
                Some(build_text_metrics(content, metrics))
            }
            _ => None,
        };
        let offscreen = evaluated.effective_visible
            && painted
            && !content_empty
            && visible_bounds.is_some()
            && clipped_bounds.is_none();
        let clipped = evaluated.effective_visible
            && painted
            && visible_bounds.is_some_and(|bounds| exceeds_frame(bounds, frame_rect))
            && clipped_bounds.is_some();

        objects.push(FeedbackObject {
            node: id.clone(),
            name: evaluated_node.name.clone(),
            kind: evaluated_node.kind.kind_name(),
            parent: evaluated_node
                .parent
                .as_ref()
                .map(|parent| parent.as_str().to_string()),
            tags: evaluated_node.tags.clone(),
            container,
            visible: evaluated_node.visible,
            effective_visible: evaluated.effective_visible,
            opacity: clean(evaluated_node.opacity),
            effective_opacity: clean(evaluated.effective_opacity),
            world_bounds,
            visible_bounds,
            clipped_bounds,
            offscreen,
            clipped,
            text,
        });

        let base_bounds = visible_bounds.or(world_bounds).unwrap_or(zero_rect);

        // Visibility / opacity diagnostics apply to every node.
        if !evaluated_node.visible {
            pending.push(PendingIssue {
                code: "invisible_or_zero_alpha",
                severity: FeedbackSeverity::Info,
                node: id.clone(),
                nodes: vec![id.clone()],
                bounds: round_rect(base_bounds),
                message: format!("node '{}' is hidden by visible=false", id),
                suggested_actions: vec!["set_visible_true"],
                details: json!({ "reason": "visibility_flag" }),
            });
        } else if !evaluated.effective_visible {
            let own_opacity_zero =
                !evaluated_node.opacity.is_finite() || evaluated_node.opacity <= 0.0;
            if own_opacity_zero {
                pending.push(PendingIssue {
                    code: "invisible_or_zero_alpha",
                    severity: FeedbackSeverity::Warning,
                    node: id.clone(),
                    nodes: vec![id.clone()],
                    bounds: round_rect(base_bounds),
                    message: format!(
                        "node '{}' is visible but has zero opacity and paints no pixels",
                        id
                    ),
                    suggested_actions: vec!["adjust_opacity"],
                    details: json!({
                        "reason": "zero_opacity",
                        "opacity": clean(evaluated_node.opacity),
                        "effective_opacity": clean(evaluated.effective_opacity),
                    }),
                });
            } else if ancestor_hidden(scene, evaluated_node) {
                pending.push(PendingIssue {
                    code: "invisible_or_zero_alpha",
                    severity: FeedbackSeverity::Warning,
                    node: id.clone(),
                    nodes: vec![id.clone()],
                    bounds: round_rect(base_bounds),
                    message: format!(
                        "node '{}' is effectively invisible because an ancestor has visible=false",
                        id
                    ),
                    suggested_actions: vec!["set_visible_true"],
                    details: json!({ "reason": "ancestor_visibility_flag" }),
                });
            } else {
                pending.push(PendingIssue {
                    code: "invisible_or_zero_alpha",
                    severity: FeedbackSeverity::Warning,
                    node: id.clone(),
                    nodes: vec![id.clone()],
                    bounds: round_rect(base_bounds),
                    message: format!(
                        "node '{}' is effectively invisible because an ancestor or own opacity is zero",
                        id
                    ),
                    suggested_actions: vec!["adjust_opacity"],
                    details: json!({
                        "reason": "effective_zero_opacity",
                        "opacity": clean(evaluated_node.opacity),
                        "effective_opacity": clean(evaluated.effective_opacity),
                    }),
                });
            }
        }

        if !evaluated.effective_visible {
            continue;
        }

        if content_empty {
            pending.push(PendingIssue {
                code: "missing_content",
                severity: FeedbackSeverity::Warning,
                node: id.clone(),
                nodes: vec![id.clone()],
                bounds: round_rect(base_bounds),
                message: format!("text node '{}' has empty content and paints no glyphs", id),
                suggested_actions: vec!["add_content", "set_visible_false"],
                details: json!({ "empty": true }),
            });
        }

        if painted && !content_empty {
            let has_area = visible_bounds.or(world_bounds).is_some();
            if !has_area {
                pending.push(PendingIssue {
                    code: "zero_size",
                    severity: FeedbackSeverity::Warning,
                    node: id.clone(),
                    nodes: vec![id.clone()],
                    bounds: round_rect(base_bounds),
                    message: format!(
                        "visible node '{}' ({}) has zero-size bounds and paints nothing",
                        id,
                        evaluated_node.kind.kind_name()
                    ),
                    suggested_actions: vec!["resize_node", "set_positive_size"],
                    details: json!({ "kind": evaluated_node.kind.kind_name() }),
                });
            }
        }

        // Text overflow / clipping against the fixed text box.
        if is_text && !content_empty {
            if let (
                NodeKind::Text {
                    content,
                    box_size,
                    ..
                },
                Some(metrics),
            ) = (&evaluated_node.kind, evaluated.text_metrics.as_ref())
            {
                let fixed_size = match box_size {
                    Some(TextBoxSize::Fixed(size)) => Some((size.x, size.y)),
                    _ => None,
                };
                let clipped_lines = clipped_line_count(metrics);
                let mut horizontal = false;
                let mut vertical = false;
                if let Some((box_width, box_height)) = fixed_size {
                    if box_width > EPSILON && box_height > EPSILON {
                        horizontal = metrics.measured_width > box_width + 0.01;
                        vertical = metrics.measured_height > box_height + 0.01
                            || clipped_lines > 0
                            || metrics.truncated;
                    }
                } else if metrics.truncated {
                    vertical = true;
                }
                if horizontal || vertical {
                    let mut actions: Vec<&'static str> = vec!["reduce_font_size"];
                    if horizontal {
                        actions.push("increase_container_width");
                    }
                    if vertical {
                        actions.push("increase_container_height");
                    }
                    actions.push("reduce_letter_spacing");
                    let overflow_bounds = clipped_bounds
                        .or(visible_bounds)
                        .or(world_bounds)
                        .unwrap_or(zero_rect);
                    let box_description = match fixed_size {
                        Some((box_width, box_height)) => {
                            format!("fixed {}x{} text box", clean(box_width), clean(box_height))
                        }
                        None => "auto-size text box".to_string(),
                    };
                    let hidden_note = if clipped_lines > 0 {
                        format!("; {} line(s) extend outside the box height", clipped_lines)
                    } else {
                        String::new()
                    };
                    pending.push(PendingIssue {
                        code: "text_overflow",
                        severity: FeedbackSeverity::Warning,
                        node: id.clone(),
                        nodes: vec![id.clone()],
                        bounds: round_rect(overflow_bounds),
                        message: format!(
                            "text node '{}' overflows its {} (content '{}' measured {}x{} px across {} line(s){})",
                            id,
                            box_description,
                            abbreviate_text(content),
                            clean(metrics.measured_width),
                            clean(metrics.measured_height),
                            metrics.lines,
                            hidden_note,
                        ),
                        suggested_actions: actions,
                        details: json!({
                            "auto_size": metrics.auto_size,
                            "horizontal": horizontal,
                            "vertical": vertical,
                            "truncated": metrics.truncated,
                            "measured_width": clean(metrics.measured_width),
                            "measured_height": clean(metrics.measured_height),
                            "box_width": fixed_size.map(|size| clean(size.0)),
                            "box_height": fixed_size.map(|size| clean(size.1)),
                            "lines": metrics.lines,
                            "hidden_lines": clipped_lines,
                        }),
                    });
                }
            }
        }

        // Frame clipping and offscreen diagnostics for painted content.
        if painted && !content_empty {
            if let Some(bounds) = visible_bounds {
                if let Some(visible_part) = intersection(bounds, frame_rect) {
                    if exceeds_frame(bounds, frame_rect) {
                        pending.push(PendingIssue {
                            code: "clipped_offscreen",
                            severity: FeedbackSeverity::Warning,
                            node: id.clone(),
                            nodes: vec![id.clone()],
                            bounds: round_rect(visible_part),
                            message: format!(
                                "node '{}' ({}) extends beyond the {}x{} frame and is clipped (bounds {}x{} at {}, {})",
                                id,
                                evaluated_node.kind.kind_name(),
                                input.width,
                                input.height,
                                clean(bounds.width),
                                clean(bounds.height),
                                clean(bounds.x),
                                clean(bounds.y),
                            ),
                            suggested_actions: vec!["adjust_position", "resize_node"],
                            details: json!({
                                "unclipped_bounds": rect_json(bounds),
                                "clipped_bounds": rect_json(visible_part),
                            }),
                        });
                    }
                } else if clipped_bounds.is_none() {
                    pending.push(PendingIssue {
                        code: "offscreen",
                        severity: FeedbackSeverity::Error,
                        node: id.clone(),
                        nodes: vec![id.clone()],
                        bounds: round_rect(bounds),
                        message: format!(
                            "node '{}' ({}) lies completely outside the {}x{} frame and paints no visible pixels (bounds {}x{} at {}, {})",
                            id,
                            evaluated_node.kind.kind_name(),
                            input.width,
                            input.height,
                            clean(bounds.width),
                            clean(bounds.height),
                            clean(bounds.x),
                            clean(bounds.y),
                        ),
                        suggested_actions: vec!["adjust_position", "resize_node"],
                        details: json!({ "unclipped_bounds": rect_json(bounds) }),
                    });
                }
            }
        }

        // Frame-relative safe area for visible text and logo-tagged nodes.
        if !content_empty
            && (is_text || has_logo_tag(&evaluated_node.tags))
            && rect_has_area(safe_bounds)
        {
            if let Some(bounds) = visible_bounds {
                if let Some(visible_part) = intersection(bounds, frame_rect) {
                    if !inside_rect(bounds, safe_bounds) {
                        let mut actions: Vec<&'static str> =
                            vec!["move_inside_safe_area", "adjust_position"];
                        if is_text {
                            actions.push("reduce_font_size");
                        }
                        pending.push(PendingIssue {
                            code: "out_of_safe_area",
                            severity: FeedbackSeverity::Warning,
                            node: id.clone(),
                            nodes: vec![id.clone()],
                            bounds: round_rect(visible_part),
                            message: format!(
                                "node '{}' ({}) extends outside the 5% frame safe area (safe bounds {}x{} at {}, {})",
                                id,
                                evaluated_node.kind.kind_name(),
                                clean(safe_bounds.width),
                                clean(safe_bounds.height),
                                clean(safe_bounds.x),
                                clean(safe_bounds.y),
                            ),
                            suggested_actions: actions,
                            details: json!({
                                "safe_area": rect_json(safe_bounds),
                                "node_bounds": rect_json(bounds),
                            }),
                        });
                    }
                }
            }
        }
    }

    // Geometric overlap pairs among visible painted leaf elements.
    let candidates: Vec<&FeedbackObject> = objects
        .iter()
        .filter(|object| {
            object.effective_visible
                && !object.container
                && object.kind != "precomp"
                && object.kind != "group"
                && object.clipped_bounds.is_some()
        })
        .collect();
    let mut overlap_candidates: Vec<OverlapCandidate> = Vec::new();
    for (index, left) in candidates.iter().enumerate() {
        for right in candidates.iter().skip(index + 1) {
            if left.node >= right.node {
                continue;
            }
            if ancestors
                .get(&left.node)
                .is_some_and(|set| set.contains(&right.node))
                || ancestors
                    .get(&right.node)
                    .is_some_and(|set| set.contains(&left.node))
            {
                continue;
            }
            if is_matte_pair(&matte_pairs, &left.node, &right.node) {
                continue;
            }
            let Some(left_bounds) = left.clipped_bounds else {
                continue;
            };
            let Some(right_bounds) = right.clipped_bounds else {
                continue;
            };
            let Some(overlap) = intersection(left_bounds, right_bounds) else {
                continue;
            };
            if !rect_has_area(overlap) {
                continue;
            }
            let left_text = left.kind == "text";
            let right_text = right.kind == "text";
            let (priority_rank, priority) = if left_text && right_text {
                (0u8, "text_text")
            } else if left_text || right_text {
                (1u8, "text_content")
            } else {
                (2u8, "content_content")
            };
            overlap_candidates.push(OverlapCandidate {
                priority_rank,
                priority,
                left: left.node.clone(),
                right: right.node.clone(),
                left_kind: left.kind,
                right_kind: right.kind,
                bounds: round_rect(overlap),
            });
        }
    }
    overlap_candidates.sort_by(|left, right| {
        left.priority_rank
            .cmp(&right.priority_rank)
            .then_with(|| left.left.cmp(&right.left))
            .then_with(|| left.right.cmp(&right.right))
    });
    let total_overlaps = overlap_candidates.len();
    for overlap in overlap_candidates.into_iter().take(MAX_OVERLAPS) {
        let mut actions: Vec<&'static str> = vec!["adjust_position"];
        if overlap.left_kind == "text" || overlap.right_kind == "text" {
            actions.push("reduce_font_size");
        }
        actions.push("resize_node");
        pending.push(PendingIssue {
            code: "overlap",
            severity: FeedbackSeverity::Warning,
            node: overlap.left.clone(),
            nodes: vec![overlap.left.clone(), overlap.right.clone()],
            bounds: overlap.bounds,
            message: format!(
                "node '{}' ({}) geometrically overlaps node '{}' ({}) in a {}x{} px region at ({}, {}); overlap detection is geometric only and may be intentional",
                overlap.left,
                overlap.left_kind,
                overlap.right,
                overlap.right_kind,
                clean(overlap.bounds.width),
                clean(overlap.bounds.height),
                clean(overlap.bounds.x),
                clean(overlap.bounds.y),
            ),
            suggested_actions: actions,
            details: json!({
                "priority": overlap.priority,
                "left_kind": overlap.left_kind,
                "right_kind": overlap.right_kind,
                "intersection": rect_json(overlap.bounds),
            }),
        });
    }

    // Surface missing asset render warnings as machine-readable issues.
    for warning in input.warnings {
        if !matches!(
            warning.code.as_str(),
            "missing_asset" | "missing_video_asset"
        ) {
            continue;
        }
        let Some(node_id) = warning.node.as_ref() else {
            continue;
        };
        let node = node_id.as_str().to_string();
        let bounds = objects
            .iter()
            .find(|object| object.node == node)
            .and_then(|object| {
                object
                    .clipped_bounds
                    .or(object.visible_bounds)
                    .or(object.world_bounds)
            })
            .unwrap_or(zero_rect);
        pending.push(PendingIssue {
            code: "missing_asset",
            severity: FeedbackSeverity::Error,
            node: node.clone(),
            nodes: vec![node],
            bounds: round_rect(bounds),
            message: warning.message.clone(),
            suggested_actions: vec!["relink_asset", "replace_asset"],
            details: json!({ "warning_code": warning.code.clone() }),
        });
    }

    pending.sort_by(|left, right| {
        left.severity
            .cmp(&right.severity)
            .then_with(|| left.node.cmp(&right.node))
            .then_with(|| left.code.cmp(right.code))
            .then_with(|| left.nodes.cmp(&right.nodes))
            .then_with(|| cmp_rect(left.bounds, right.bounds))
            .then_with(|| left.message.cmp(&right.message))
    });
    let mut deduped: Vec<PendingIssue> = Vec::new();
    for issue in pending {
        let duplicate = deduped.iter().any(|existing| {
            existing.code == issue.code
                && existing.severity == issue.severity
                && existing.node == issue.node
                && existing.nodes == issue.nodes
                && existing.bounds == issue.bounds
                && existing.message == issue.message
        });
        if !duplicate {
            deduped.push(issue);
        }
    }
    let issues_omitted = deduped.len().saturating_sub(MAX_ISSUES);
    deduped.truncate(MAX_ISSUES);

    let evidence_root = input.evidence_dir.map(PathBuf::from);
    let evidence_directory = evidence_root
        .as_ref()
        .map(|directory| directory.display().to_string());
    let evidence_manifest = evidence_root
        .as_ref()
        .map(|directory| directory.join("evidence.json").display().to_string());
    let preview_frame = evidence_root
        .as_ref()
        .map(|directory| directory.join("frame.png").display().to_string());
    let artifact_relative_path = evidence_root.as_ref().map(|_| "frame.png".to_string());

    let thumbnail = if evidence_root.is_some() {
        None
    } else {
        Some(build_thumbnail(input.image)?)
    };
    let preview = Preview {
        artifact_path: preview_frame.clone(),
        artifact_relative_path,
        thumbnail,
    };

    let mut artifacts = Artifacts {
        evidence_directory,
        evidence_manifest,
        preview_frame,
        feedback_crops_directory: None,
        feedback_crops_manifest: None,
        crop_padding: CROP_PADDING,
        max_crops: MAX_CROPS,
    };

    let mut issues: Vec<FeedbackIssue> = deduped
        .into_iter()
        .enumerate()
        .map(|(index, issue)| {
            let region = crop_region(
                input.image.width(),
                input.image.height(),
                Some(issue.bounds),
                CROP_PADDING,
            );
            let bounds = CropBoundsInt {
                x: region.x,
                y: region.y,
                width: region.width,
                height: region.height,
            };
            let omitted_reason = if evidence_root.is_some() {
                None
            } else {
                Some("no_evidence_directory")
            };
            FeedbackIssue {
                index,
                code: issue.code,
                severity: issue.severity.as_str(),
                node: issue.node,
                nodes: issue.nodes,
                frame: input.frame_index,
                bounds: issue.bounds,
                message: issue.message,
                suggested_actions: issue.suggested_actions,
                evidence_crop: EvidenceCropInfo {
                    bounds,
                    padding: CROP_PADDING,
                    bounds_source: crop_source_str(region.source()),
                    written: false,
                    omitted_reason,
                    file: None,
                    relative_path: None,
                    artifact_path: None,
                    pack_directory: None,
                    pack_manifest: None,
                },
                details: issue.details,
            }
        })
        .collect();

    if let Some(root) = evidence_root.as_ref() {
        if !issues.is_empty() {
            let technical: Vec<TechnicalIssue> = issues
                .iter()
                .map(|issue| {
                    let mut technical = TechnicalIssue::new(
                        technical_code(issue.code),
                        verifier_severity(issue.severity),
                        issue.message.clone(),
                    )
                    .with_object(issue.node.clone())
                    .with_bounds(issue.bounds);
                    for related in issue.nodes.iter().skip(1) {
                        technical = technical.with_related(related.clone());
                    }
                    technical
                })
                .collect();
            let options = EvidenceOptions {
                frame_index: input.frame_index,
                padding: CROP_PADDING,
                max_crops: MAX_CROPS,
            };
            let pack = EvidencePack::build(input.image, &technical, None, options)
                .map_err(feedback_verify_error)?;
            let feedback_directory = crate::session::create_dir_all_within(
                input.session_folder,
                &root.join("feedback"),
            )?;
            let manifest_path = pack
                .write_to(&feedback_directory)
                .map_err(feedback_verify_error)?;
            let feedback_directory_text = feedback_directory.display().to_string();
            let manifest_text = manifest_path.display().to_string();
            let manifest = pack.manifest();
            let mut assignments: BTreeMap<CropKey, CropAssignment> = BTreeMap::new();
            for crop in &manifest.crops {
                let key = (
                    crop.code,
                    crop.object_id.clone().unwrap_or_default(),
                    crop.related_object_ids.clone(),
                    crop.message.clone(),
                );
                assignments.insert(
                    key,
                    CropAssignment {
                        file: crop.file.clone(),
                        relative_path: format!("feedback/{}", crop.file),
                        artifact_path: feedback_directory
                            .join(&crop.file)
                            .display()
                            .to_string(),
                        pack_directory: feedback_directory_text.clone(),
                        pack_manifest: manifest_text.clone(),
                        bounds: CropBoundsInt {
                            x: crop.bounds.x,
                            y: crop.bounds.y,
                            width: crop.bounds.width,
                            height: crop.bounds.height,
                        },
                        bounds_source: crop_source_str(crop.bounds_source),
                    },
                );
            }
            for issue in &mut issues {
                let key = (
                    technical_code(issue.code),
                    issue.node.clone(),
                    issue.nodes.iter().skip(1).cloned().collect(),
                    issue.message.clone(),
                );
                if let Some(assigned) = assignments.get(&key) {
                    issue.evidence_crop.written = true;
                    issue.evidence_crop.omitted_reason = None;
                    issue.evidence_crop.file = Some(assigned.file.clone());
                    issue.evidence_crop.relative_path = Some(assigned.relative_path.clone());
                    issue.evidence_crop.artifact_path = Some(assigned.artifact_path.clone());
                    issue.evidence_crop.pack_directory = Some(assigned.pack_directory.clone());
                    issue.evidence_crop.pack_manifest = Some(assigned.pack_manifest.clone());
                    issue.evidence_crop.bounds = assigned.bounds;
                    issue.evidence_crop.bounds_source = assigned.bounds_source;
                } else {
                    issue.evidence_crop.omitted_reason = Some("crop_limit");
                }
            }
            artifacts.feedback_crops_directory = Some(feedback_directory_text);
            artifacts.feedback_crops_manifest = Some(manifest_text);
        }
    }

    for (index, issue) in issues.iter_mut().enumerate() {
        issue.index = index;
    }

    let kind_by_node: BTreeMap<&str, &'static str> = objects
        .iter()
        .map(|object| (object.node.as_str(), object.kind))
        .collect();
    let overlaps: Vec<OverlapEntry> = issues
        .iter()
        .filter(|issue| issue.code == "overlap")
        .map(|issue| {
            let priority = overlap_priority_for_issue(issue, &kind_by_node);
            OverlapEntry {
                issue_index: issue.index,
                nodes: issue.nodes.clone(),
                priority,
                bounds: issue.bounds,
                severity: issue.severity,
                message: issue.message.clone(),
                suggested_actions: issue.suggested_actions.clone(),
                evidence_crop: issue.evidence_crop.clone(),
            }
        })
        .collect();

    let objects_omitted = objects_total.saturating_sub(objects.len());
    let visible_objects = objects
        .iter()
        .filter(|object| object.effective_visible)
        .count();
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == "error")
        .count();
    let warnings = issues
        .iter()
        .filter(|issue| issue.severity == "warning")
        .count();
    let infos = issues
        .iter()
        .filter(|issue| issue.severity == "info")
        .count();
    let crops_written = issues
        .iter()
        .filter(|issue| issue.evidence_crop.written)
        .count();
    let overlaps_omitted = total_overlaps.saturating_sub(overlaps.len());
    let truncated = objects_omitted > 0 || issues_omitted > 0 || overlaps_omitted > 0;

    let summary = Summary {
        objects: objects.len(),
        objects_total,
        objects_omitted,
        visible_objects,
        issues: issues.len(),
        errors,
        warnings,
        infos,
        issues_omitted,
        overlaps: overlaps.len(),
        overlaps_omitted,
        crops_written,
        truncated,
    };

    Ok(FeedbackPayload {
        schema: SCHEMA,
        frame: input.frame_index,
        width: input.width,
        height: input.height,
        fps: input.frame_rate.fps(),
        frame_rate: FrameRateInfo {
            numerator: input.frame_rate.numerator,
            denominator: input.frame_rate.denominator,
        },
        preview,
        safe_area: SafeArea {
            margin_fraction: SAFE_AREA_MARGIN_FRACTION,
            margin_x: clean(margin_x),
            margin_y: clean(margin_y),
            bounds: round_rect(safe_bounds),
            applies_to: vec![
                "visible text nodes",
                "visible nodes with a logo tag segment",
            ],
        },
        artifacts,
        objects,
        issues,
        overlaps,
        summary,
        limits: Limits {
            max_objects: MAX_OBJECTS,
            max_issues: MAX_ISSUES,
            max_overlaps: MAX_OVERLAPS,
            max_crops: MAX_CROPS,
            crop_padding: CROP_PADDING,
            max_thumbnail_width: MAX_THUMBNAIL_WIDTH,
            max_thumbnail_height: MAX_THUMBNAIL_HEIGHT,
            max_thumbnail_bytes: MAX_THUMBNAIL_BYTES,
            safe_area_margin_fraction: SAFE_AREA_MARGIN_FRACTION,
        },
        heuristics: Heuristics {
            safe_area: "frame-relative 5% inset on each side, checked for visible text nodes and nodes with a logo tag segment",
            overlaps: "effectively visible painted leaf nodes only; groups, adjustment layers, html/precomp containers, ancestor-descendant pairs, and track-matte target/matte pairs are excluded; overlaps are geometric and may be intentional",
            text_overflow: "rendered text metrics compared with fixed text box dimensions; auto-size text grows to fit and is only checked against frame bounds",
            bounds: "axis-aligned target-pixel bounds from frame-evaluated animated node geometry and measured text layout; effect kernel reach and mask boundaries are not included",
            temporal: "single static frame only; no temporal QA",
            semantics: "deterministic geometric and text-metric heuristics only; no OCR, asset recognition, LLM, or semantic intent detection",
        },
    })
}

/// Human-readable lines for the non-JSON output mode.
pub fn human_lines(feedback: &serde_json::Value) -> Vec<String> {
    let mut lines = Vec::new();
    let summary = &feedback["summary"];
    lines.push(format!(
        "feedback: {} error(s), {} warning(s), {} info(s), {} object(s), {} overlap(s)",
        summary["errors"].as_u64().unwrap_or(0),
        summary["warnings"].as_u64().unwrap_or(0),
        summary["infos"].as_u64().unwrap_or(0),
        summary["objects"].as_u64().unwrap_or(0),
        summary["overlaps"].as_u64().unwrap_or(0),
    ));
    if let Some(issues) = feedback["issues"].as_array() {
        for issue in issues.iter().take(20) {
            let severity = issue["severity"].as_str().unwrap_or("info");
            let code = issue["code"].as_str().unwrap_or("issue");
            let nodes = issue["nodes"]
                .as_array()
                .map(|nodes| {
                    nodes
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            let actions = issue["suggested_actions"]
                .as_array()
                .map(|actions| {
                    actions
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            lines.push(format!("  [{severity}] {code} {nodes} -> {actions}"));
        }
        if issues.len() > 20 {
            lines.push(format!("  ... {} more issue(s)", issues.len() - 20));
        }
    }
    lines
}

fn feedback_engine_error(error: EngineError) -> ErrorInfo {
    match error {
        EngineError::Io(error) => ErrorInfo::io("visual feedback evaluation", error),
        _ => ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("visual feedback evaluation failed: {error}"),
        ),
    }
}

fn feedback_verify_error(error: VerifyError) -> ErrorInfo {
    match error {
        VerifyError::Io { context, message } => {
            ErrorInfo::new(ErrorCode::Io, format!("{context}: {message}"))
        }
        _ => ErrorInfo::new(ErrorCode::InvalidArgument, error.to_string()),
    }
}

fn verifier_severity(severity: &str) -> Severity {
    match severity {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        _ => Severity::Info,
    }
}

fn technical_code(code: &str) -> IssueCode {
    match code {
        "overlap" => IssueCode::Overlap,
        "offscreen" | "clipped_offscreen" | "out_of_safe_area" => IssueCode::OutOfBounds,
        "invisible_or_zero_alpha" => IssueCode::InvisibleObject,
        "missing_asset" => IssueCode::MissingAsset,
        _ => IssueCode::Layout,
    }
}

fn crop_source_str(source: CropBoundsSource) -> &'static str {
    match source {
        CropBoundsSource::IssueBounds => "issue_bounds",
        CropBoundsSource::FullFrameFallback => "full_frame_fallback",
    }
}

fn overlap_priority_for_issue(
    issue: &FeedbackIssue,
    kind_by_node: &BTreeMap<&str, &'static str>,
) -> &'static str {
    let left = issue
        .nodes
        .first()
        .and_then(|node| kind_by_node.get(node.as_str()).copied())
        .unwrap_or_default();
    let right = issue
        .nodes
        .get(1)
        .and_then(|node| kind_by_node.get(node.as_str()).copied())
        .unwrap_or_default();
    if left == "text" && right == "text" {
        "text_text"
    } else if left == "text" || right == "text" {
        "text_content"
    } else {
        "content_content"
    }
}

pub(crate) fn build_ancestor_sets(scene: &Scene) -> BTreeMap<String, BTreeSet<String>> {
    let mut ancestors = BTreeMap::new();
    for node in scene.nodes() {
        let mut set = BTreeSet::new();
        let mut current = node.parent.clone();
        let mut steps = 0usize;
        while let Some(parent) = current {
            if !set.insert(parent.as_str().to_string()) {
                break;
            }
            steps += 1;
            if steps > 4096 {
                break;
            }
            current = scene.node(&parent).and_then(|parent| parent.parent.clone());
        }
        ancestors.insert(node.id.as_str().to_string(), set);
    }
    ancestors
}

pub(crate) type MattePairs = BTreeMap<String, BTreeSet<String>>;

pub(crate) fn build_matte_pairs(scene: &Scene) -> MattePairs {
    let mut pairs: MattePairs = BTreeMap::new();
    for node in scene.nodes() {
        if let Some(matte) = &node.track_matte {
            let left = node.id.as_str();
            let right = matte.layer.as_str();
            let (first, second) = if left <= right {
                (left, right)
            } else {
                (right, left)
            };
            pairs
                .entry(first.to_string())
                .or_default()
                .insert(second.to_string());
        }
    }
    pairs
}

/// Look up a normalized track-matte pair without allocating temporary id
/// strings in hot overlap loops.
pub(crate) fn is_matte_pair(pairs: &MattePairs, left: &str, right: &str) -> bool {
    let (first, second) = if left <= right {
        (left, right)
    } else {
        (right, left)
    };
    pairs
        .get(first)
        .is_some_and(|targets| targets.contains(second))
}

fn ancestor_hidden(scene: &Scene, node: &Node) -> bool {
    let mut current = node.parent.clone();
    let mut visited = BTreeSet::new();
    while let Some(id) = current {
        if !visited.insert(id.clone()) {
            break;
        }
        let Some(parent) = scene.node(&id) else {
            break;
        };
        if !parent.visible {
            return true;
        }
        current = parent.parent.clone();
    }
    false
}

pub(crate) fn has_logo_tag(tags: &[String]) -> bool {
    tags.iter()
        .any(|tag| tag.split('.').any(|segment| segment == "logo"))
}

fn build_text_metrics(content: &str, metrics: &TextNodeMetrics) -> FeedbackText {
    let mut warning_codes: Vec<String> = Vec::new();
    let mut clipped_lines = 0usize;
    for warning in &metrics.warnings {
        let code = match warning {
            TextWarning::MissingFont { .. } => "missing_font",
            TextWarning::MissingGlyph { .. } => "missing_glyph",
            TextWarning::Truncated { .. } => "truncated",
            TextWarning::Clipped { hidden_lines } => {
                clipped_lines = clipped_lines.saturating_add(*hidden_lines);
                "clipped"
            }
        };
        if !warning_codes.iter().any(|existing| existing == code) {
            warning_codes.push(code.to_string());
        }
    }
    FeedbackText {
        auto_size: metrics.auto_size,
        measured_width: clean(metrics.measured_width),
        measured_height: clean(metrics.measured_height),
        lines: metrics.lines,
        truncated: metrics.truncated,
        clipped_lines,
        empty: content.trim().is_empty(),
        warning_codes,
    }
}

fn clipped_line_count(metrics: &TextNodeMetrics) -> usize {
    metrics
        .warnings
        .iter()
        .filter_map(|warning| match warning {
            TextWarning::Clipped { hidden_lines } => Some(*hidden_lines),
            _ => None,
        })
        .sum()
}

fn abbreviate_text(content: &str) -> String {
    let mut abbreviated: String = content.chars().take(24).collect();
    if content.chars().count() > 24 {
        abbreviated.push_str("...");
    }
    abbreviated.replace('\n', "\\n")
}

fn build_thumbnail(image: &FrameImage) -> Result<Thumbnail, ErrorInfo> {
    let (width, height) = thumbnail_dimensions(image.width(), image.height());
    let resized = image
        .resized_nearest(width, height)
        .map_err(feedback_verify_error)?;
    let mut png = Vec::new();
    resized.write_png(&mut png).map_err(feedback_verify_error)?;
    let bytes = png.len();
    let data_base64 = if bytes <= MAX_THUMBNAIL_BYTES {
        Some(base64_encode(&png))
    } else {
        None
    };
    let omitted_reason = if data_base64.is_none() {
        Some("size_limit")
    } else {
        None
    };
    Ok(Thumbnail {
        mime: "image/png",
        encoding: "base64",
        width,
        height,
        bytes,
        max_width: MAX_THUMBNAIL_WIDTH,
        max_height: MAX_THUMBNAIL_HEIGHT,
        max_bytes: MAX_THUMBNAIL_BYTES,
        data_base64,
        omitted_reason,
    })
}

fn thumbnail_dimensions(width: u32, height: u32) -> (u32, u32) {
    if width <= MAX_THUMBNAIL_WIDTH && height <= MAX_THUMBNAIL_HEIGHT {
        return (width.max(1), height.max(1));
    }
    let scale = (f64::from(MAX_THUMBNAIL_WIDTH) / f64::from(width))
        .min(f64::from(MAX_THUMBNAIL_HEIGHT) / f64::from(height));
    let scaled_width = (f64::from(width) * scale)
        .round()
        .max(1.0)
        .min(f64::from(MAX_THUMBNAIL_WIDTH)) as u32;
    let scaled_height = (f64::from(height) * scale)
        .round()
        .max(1.0)
        .min(f64::from(MAX_THUMBNAIL_HEIGHT)) as u32;
    (scaled_width, scaled_height)
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(chunk.get(1).copied().unwrap_or(0));
        let third = u32::from(chunk.get(2).copied().unwrap_or(0));
        let combined = (first << 16) | (second << 8) | third;
        output.push(ALPHABET[((combined >> 18) & 0x3f) as usize] as char);
        output.push(ALPHABET[((combined >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            output.push(ALPHABET[((combined >> 6) & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(ALPHABET[(combined & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn scale_rect(rect: Rect, scale_x: f32, scale_y: f32) -> Rect {
    Rect::new(
        rect.x * scale_x,
        rect.y * scale_y,
        rect.width * scale_x,
        rect.height * scale_y,
    )
}

pub(crate) fn clean(value: f32) -> f32 {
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

pub(crate) fn round_rect(rect: Rect) -> Rect {
    Rect::new(
        clean(rect.x),
        clean(rect.y),
        clean(rect.width),
        clean(rect.height),
    )
}

pub(crate) fn rect_has_area(rect: Rect) -> bool {
    rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > EPSILON
        && rect.height > EPSILON
}

pub(crate) fn intersection(left: Rect, right: Rect) -> Option<Rect> {
    let x0 = left.left().max(right.left());
    let y0 = left.top().max(right.top());
    let x1 = left.right().min(right.right());
    let y1 = left.bottom().min(right.bottom());
    if x1 - x0 > EPSILON && y1 - y0 > EPSILON {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

pub(crate) fn exceeds_frame(bounds: Rect, frame: Rect) -> bool {
    bounds.left() < frame.left() - EPSILON
        || bounds.top() < frame.top() - EPSILON
        || bounds.right() > frame.right() + EPSILON
        || bounds.bottom() > frame.bottom() + EPSILON
}

pub(crate) fn inside_rect(bounds: Rect, container: Rect) -> bool {
    let epsilon = 0.01;
    bounds.left() >= container.left() - epsilon
        && bounds.top() >= container.top() - epsilon
        && bounds.right() <= container.right() + epsilon
        && bounds.bottom() <= container.bottom() + epsilon
}

fn cmp_rect(left: Rect, right: Rect) -> std::cmp::Ordering {
    left.x
        .total_cmp(&right.x)
        .then_with(|| left.y.total_cmp(&right.y))
        .then_with(|| left.width.total_cmp(&right.width))
        .then_with(|| left.height.total_cmp(&right.height))
}

pub(crate) fn rect_json(rect: Rect) -> serde_json::Value {
    json!({
        "x": clean(rect.x),
        "y": clean(rect.y),
        "width": clean(rect.width),
        "height": clean(rect.height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ninocut_core::{NodeId, Vec2};
    use ninocut_scene::{Node, Scene, TrackMatte};

    #[test]
    fn matte_pair_lookup_is_order_independent() {
        let mut scene = Scene::new(16.0, 16.0, ninocut_core::Color::BLACK).unwrap();
        let left = NodeId::new("left").unwrap();
        let right = NodeId::new("right").unwrap();
        let mut node = Node::rect(left.clone(), Vec2::new(4.0, 4.0));
        node.track_matte = Some(TrackMatte::new(right.clone()));
        scene.add_node(node).unwrap();
        scene
            .add_node(Node::rect(right.clone(), Vec2::new(4.0, 4.0)))
            .unwrap();
        let pairs = build_matte_pairs(&scene);
        assert!(is_matte_pair(&pairs, "left", "right"));
        assert!(is_matte_pair(&pairs, "right", "left"));
        assert!(!is_matte_pair(&pairs, "left", "other"));
    }
}
