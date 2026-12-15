//! Technical scene checks over an adapter view of the real scene graph.
//!
//! `ninocut-scene` owns the authoritative scene representation. This module
//! deliberately depends only on a small view struct so the CLI can build it
//! from the live scene without introducing a crate cycle.

use std::collections::BTreeMap;

use ninocut_core::{Rect, Transform, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::frame::FrameImage;

/// Severity of a technical issue. Ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Contextual information, not a defect.
    Info,
    /// Likely unintended, but not blocking.
    Warning,
    /// Blocks a trustworthy render.
    Error,
}

impl Severity {
    /// True for errors, which should fail a verification gate.
    #[must_use]
    pub fn is_blocking(self) -> bool {
        self == Self::Error
    }

    /// Stable lower-case name used in JSON and on the CLI.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Stable diagnostic codes for machine consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    /// Two visible objects on the same layer share pixels.
    Overlap,
    /// An object leaves the render viewport.
    OutOfBounds,
    /// An object references an asset that is not available.
    MissingAsset,
    /// An object cannot contribute pixels.
    InvisibleObject,
    /// A transform contains NaN, infinity, or a degenerate scale.
    InvalidTransform,
    /// Bounds are degenerate or the viewport is unusable.
    Layout,
    /// Opacity is out of range or an alpha expectation is violated.
    Alpha,
    /// A frame contains no visible pixels.
    EmptyFrame,
    /// Two objects share the same stable ID.
    DuplicateId,
}

/// One machine-readable technical finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TechnicalIssue {
    /// Stable diagnostic code.
    pub code: IssueCode,
    /// Severity assigned by the check that produced the issue.
    pub severity: Severity,
    /// Stable scene object ID affected by the issue, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// Other objects involved, for example the second object in an overlap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_object_ids: Vec<String>,
    /// Human-readable explanation.
    pub message: String,
    /// Bounding box in viewport pixels, if the issue has a spatial extent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
}

impl TechnicalIssue {
    /// Create an issue without an object reference.
    #[must_use]
    pub fn new(code: IssueCode, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code,
            severity,
            object_id: None,
            related_object_ids: Vec::new(),
            message: message.into(),
            bounds: None,
        }
    }

    /// Attach the affected object ID.
    #[must_use]
    pub fn with_object(mut self, object_id: impl Into<String>) -> Self {
        self.object_id = Some(object_id.into());
        self
    }

    /// Attach a related object ID.
    #[must_use]
    pub fn with_related(mut self, object_id: impl Into<String>) -> Self {
        self.related_object_ids.push(object_id.into());
        self
    }

    /// Attach a bounding box.
    #[must_use]
    pub fn with_bounds(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }
}

/// Transform values as seen by the checks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TransformView {
    /// Translation.
    pub position: Vec3,
    /// Euler rotation in degrees.
    pub rotation: Vec3,
    /// Scale per axis.
    pub scale: Vec3,
    /// Normalized anchor point.
    pub anchor: Vec2,
}

impl Default for TransformView {
    fn default() -> Self {
        let identity = Transform::identity();
        Self {
            position: identity.position,
            rotation: identity.rotation,
            scale: identity.scale,
            anchor: identity.anchor,
        }
    }
}

/// Asset referenced by a scene object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssetView {
    /// Stable asset ID.
    pub id: String,
    /// Whether the asset was resolved from the installation or project.
    #[serde(default = "default_true")]
    pub available: bool,
    /// Optional asset kind, for example `image`, `video`, `font`, `gltf`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// Scene object as seen by the checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneObjectView {
    /// Stable object ID.
    pub id: String,
    /// Optional author-facing name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional kind name such as `group`, `rect`, `image`, or `text`.
    ///
    /// Groups organize other nodes and never contribute pixels, so a group
    /// with empty bounds is not reported as a zero-area object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Layout bounds in viewport pixels before rotation.
    pub bounds: Rect,
    /// Visibility flag from the scene graph.
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Object opacity in the 0..1 range.
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    /// Transform values.
    #[serde(default)]
    pub transform: TransformView,
    /// Referenced assets.
    #[serde(default)]
    pub assets: Vec<AssetView>,
    /// Compositing layer; only objects on the same layer trigger overlap reports.
    #[serde(default)]
    pub layer: i32,
}

impl SceneObjectView {
    /// Create a fully visible, fully opaque object.
    #[must_use]
    pub fn new(id: impl Into<String>, bounds: Rect) -> Self {
        Self {
            id: id.into(),
            name: None,
            kind: None,
            bounds,
            visible: true,
            opacity: 1.0,
            transform: TransformView::default(),
            assets: Vec::new(),
            layer: 0,
        }
    }

    /// Set the object kind name used by checks.
    #[must_use]
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// Set the compositing layer.
    #[must_use]
    pub fn with_layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    /// Set the opacity.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Set the visibility flag.
    #[must_use]
    pub fn with_visibility(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Add an asset reference.
    #[must_use]
    pub fn with_asset(mut self, asset: AssetView) -> Self {
        self.assets.push(asset);
        self
    }

    fn contributes_pixels(&self) -> bool {
        self.visible
            && self.opacity > 0.0
            && self.opacity.is_finite()
            && self.kind.as_deref() != Some("group")
    }
}

/// Minimal scene snapshot consumed by [`check_scene`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneView {
    /// Output viewport in pixels.
    pub viewport: Rect,
    /// Objects in deterministic order. Checks never depend on input order.
    pub objects: Vec<SceneObjectView>,
}

impl SceneView {
    /// Create an empty scene snapshot.
    #[must_use]
    pub fn new(viewport: Rect) -> Self {
        Self {
            viewport,
            objects: Vec::new(),
        }
    }

    /// Add one object.
    #[must_use]
    pub fn with_object(mut self, object: SceneObjectView) -> Self {
        self.objects.push(object);
        self
    }
}

/// Expected alpha distribution of a rendered frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaExpectation {
    /// No expectation beyond a non-empty frame.
    #[default]
    Any,
    /// Every pixel must be fully opaque.
    Opaque,
    /// Every pixel must be fully transparent.
    Transparent,
    /// The frame must contain partial alpha.
    Partial,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f32 {
    1.0
}

fn finite_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
}

fn finite_transform(transform: &TransformView) -> bool {
    transform.position.to_array().iter().all(|value| value.is_finite())
        && transform.rotation.to_array().iter().all(|value| value.is_finite())
        && transform.scale.to_array().iter().all(|value| value.is_finite())
        && transform.anchor.to_array().iter().all(|value| value.is_finite())
}

fn overlap_rect(left: Rect, right: Rect) -> Option<Rect> {
    let x0 = left.left().max(right.left());
    let y0 = left.top().max(right.top());
    let x1 = left.right().min(right.right());
    let y1 = left.bottom().min(right.bottom());
    if x1 > x0 && y1 > y0 {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

fn fully_outside(bounds: Rect, viewport: Rect) -> bool {
    bounds.right() <= viewport.left()
        || bounds.left() >= viewport.right()
        || bounds.bottom() <= viewport.top()
        || bounds.top() >= viewport.bottom()
}

fn exceeds(bounds: Rect, viewport: Rect) -> bool {
    bounds.left() < viewport.left()
        || bounds.top() < viewport.top()
        || bounds.right() > viewport.right()
        || bounds.bottom() > viewport.bottom()
}

/// Run every technical scene check and return issues in deterministic order.
///
/// The returned vector is sorted by severity (errors first), then object ID,
/// then diagnostic code, then message. Identical inputs always produce
/// identical output.
#[must_use]
pub fn check_scene(scene: &SceneView) -> Vec<TechnicalIssue> {
    let mut issues = Vec::new();
    if !finite_rect(scene.viewport) || scene.viewport.width <= 0.0 || scene.viewport.height <= 0.0 {
        issues.push(TechnicalIssue::new(
            IssueCode::Layout,
            Severity::Error,
            "viewport must have finite, positive dimensions",
        ));
    }

    let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
    for object in &scene.objects {
        *seen.entry(object.id.as_str()).or_insert(0) += 1;
    }
    for (id, count) in &seen {
        if *count > 1 {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::DuplicateId,
                    Severity::Error,
                    format!("stable object ID `{id}` occurs {count} times"),
                )
                .with_object(*id),
            );
        }
    }

    for object in &scene.objects {
        if !finite_transform(&object.transform) {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::InvalidTransform,
                    Severity::Error,
                    "transform contains NaN or infinity",
                )
                .with_object(&object.id)
                .with_bounds(object.bounds),
            );
        } else {
            if object.transform.scale.x == 0.0 || object.transform.scale.y == 0.0 {
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::InvalidTransform,
                        Severity::Error,
                        "scale collapses an axis to zero",
                    )
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
                );
            }
            if !(0.0..=1.0).contains(&object.transform.anchor.x)
                || !(0.0..=1.0).contains(&object.transform.anchor.y)
            {
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::InvalidTransform,
                        Severity::Warning,
                        "anchor lies outside the normalized 0..1 range",
                    )
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
                );
            }
        }

        if !object.opacity.is_finite() {
            issues.push(
                TechnicalIssue::new(IssueCode::Alpha, Severity::Error, "opacity is not finite")
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
            );
        } else if !(0.0..=1.0).contains(&object.opacity) {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::Alpha,
                    Severity::Error,
                    format!("opacity {} is outside the 0..1 range", object.opacity),
                )
                .with_object(&object.id)
                .with_bounds(object.bounds),
            );
        }

        if !object.visible {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::InvisibleObject,
                    Severity::Info,
                    "object is hidden by its visibility flag",
                )
                .with_object(&object.id)
                .with_bounds(object.bounds),
            );
        } else if object.opacity <= 0.0 {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::InvisibleObject,
                    Severity::Warning,
                    "object is visible but has zero opacity",
                )
                .with_object(&object.id)
                .with_bounds(object.bounds),
            );
        }

        if !finite_rect(object.bounds) {
            issues.push(
                TechnicalIssue::new(
                    IssueCode::Layout,
                    Severity::Error,
                    "bounds contain NaN or infinity",
                )
                .with_object(&object.id),
            );
        } else {
            if object.bounds.width < 0.0 || object.bounds.height < 0.0 {
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::Layout,
                        Severity::Warning,
                        "bounds have negative width or height",
                    )
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
                );
            }
            if object.bounds.is_empty() && object.contributes_pixels() {
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::Layout,
                        Severity::Warning,
                        "visible object has zero-area bounds",
                    )
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
                );
            }
            if object.contributes_pixels() && finite_rect(scene.viewport) {
                if fully_outside(object.bounds, scene.viewport) {
                    issues.push(
                        TechnicalIssue::new(
                            IssueCode::OutOfBounds,
                            Severity::Error,
                            "object is completely outside the viewport",
                        )
                        .with_object(&object.id)
                        .with_bounds(object.bounds),
                    );
                } else if exceeds(object.bounds, scene.viewport) {
                    issues.push(
                        TechnicalIssue::new(
                            IssueCode::OutOfBounds,
                            Severity::Warning,
                            "object extends beyond the viewport and will be clipped",
                        )
                        .with_object(&object.id)
                        .with_bounds(object.bounds),
                    );
                }
            }
        }

        for asset in &object.assets {
            if !asset.available {
                let kind = asset.kind.as_deref().unwrap_or("asset");
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::MissingAsset,
                        Severity::Error,
                        format!("{kind} `{}` could not be resolved", asset.id),
                    )
                    .with_object(&object.id)
                    .with_bounds(object.bounds),
                );
            }
        }
    }

    let mut ordered: Vec<&SceneObjectView> = scene
        .objects
        .iter()
        .filter(|object| object.contributes_pixels())
        .filter(|object| finite_rect(object.bounds) && !object.bounds.is_empty())
        .collect();
    ordered.sort_by(|left, right| left.id.cmp(&right.id));
    for (index, left) in ordered.iter().enumerate() {
        for right in ordered.iter().skip(index + 1) {
            if left.layer != right.layer {
                continue;
            }
            if let Some(overlap) = overlap_rect(left.bounds, right.bounds) {
                issues.push(
                    TechnicalIssue::new(
                        IssueCode::Overlap,
                        Severity::Warning,
                        format!(
                            "`{}` overlaps `{}` on layer {}",
                            left.id, right.id, left.layer
                        ),
                    )
                    .with_object(&left.id)
                    .with_related(&right.id)
                    .with_bounds(overlap),
                );
            }
        }
    }

    sort_issues(&mut issues);
    issues
}

/// Check the alpha distribution of a rendered frame against an expectation.
#[must_use]
pub fn check_frame_alpha(frame: &FrameImage, expectation: AlphaExpectation) -> Vec<TechnicalIssue> {
    let stats = frame.alpha_stats();
    let mut issues = Vec::new();
    match expectation {
        AlphaExpectation::Any => {
            if stats.is_fully_transparent() {
                issues.push(TechnicalIssue::new(
                    IssueCode::EmptyFrame,
                    Severity::Warning,
                    "frame is fully transparent",
                ));
            }
        }
        AlphaExpectation::Opaque => {
            if !stats.is_fully_opaque() {
                issues.push(TechnicalIssue::new(
                    IssueCode::Alpha,
                    Severity::Warning,
                    format!(
                        "expected an opaque frame but found alpha {}..{} (mean {:.1})",
                        stats.min, stats.max, stats.mean
                    ),
                ));
            }
        }
        AlphaExpectation::Transparent => {
            if !stats.is_fully_transparent() {
                issues.push(TechnicalIssue::new(
                    IssueCode::Alpha,
                    Severity::Warning,
                    format!(
                        "expected a transparent frame but found {} opaque and {} partial pixels",
                        stats.opaque_pixels, stats.partial_pixels
                    ),
                ));
            }
        }
        AlphaExpectation::Partial => {
            if stats.is_fully_transparent() || stats.is_fully_opaque() {
                issues.push(TechnicalIssue::new(
                    IssueCode::Alpha,
                    Severity::Warning,
                    "expected partial transparency but the frame has uniform alpha",
                ));
            }
        }
    }
    sort_issues(&mut issues);
    issues
}

/// Deterministic ordering used in every technical report.
pub fn sort_issues(issues: &mut [TechnicalIssue]) {
    issues.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then_with(|| left.object_id.cmp(&right.object_id))
            .then_with(|| left.code.cmp(&right.code))
            .then_with(|| left.message.cmp(&right.message))
            .then_with(|| left.related_object_ids.cmp(&right.related_object_ids))
    });
}

#[cfg(test)]
mod tests {
    use super::{
        check_frame_alpha, check_scene, AlphaExpectation, AssetView, IssueCode, SceneObjectView,
        SceneView, Severity, TechnicalIssue, TransformView,
    };
    use crate::frame::FrameImage;
    use ninocut_core::Rect;

    fn viewport() -> Rect {
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
    }

    fn issue_codes(issues: &[TechnicalIssue]) -> Vec<IssueCode> {
        issues.iter().map(|issue| issue.code).collect()
    }

    #[test]
    fn known_bad_scene_produces_every_diagnostic() {
        let mut duplicate = SceneObjectView::new("a", Rect::new(700.0, 700.0, 10.0, 10.0));
        duplicate.name = Some("duplicate".to_string());

        let scene = SceneView::new(viewport())
            .with_object(SceneObjectView::new("a", Rect::new(10.0, 10.0, 100.0, 100.0)))
            .with_object(SceneObjectView::new("b", Rect::new(50.0, 50.0, 100.0, 100.0)))
            .with_object(SceneObjectView::new(
                "c",
                Rect::new(-50.0, 20.0, 100.0, 100.0),
            ))
            .with_object(SceneObjectView::new(
                "d",
                Rect::new(2000.0, 0.0, 50.0, 50.0),
            ))
            .with_object(
                SceneObjectView::new("e", Rect::new(300.0, 300.0, 10.0, 10.0))
                    .with_visibility(false)
                    .with_asset(AssetView {
                        id: "clip.mp4".to_string(),
                        available: false,
                        kind: Some("video".to_string()),
                    }),
            )
            .with_object(SceneObjectView::new(
                "f",
                Rect::new(400.0, 400.0, 10.0, 10.0),
            ))
            .with_object(SceneObjectView::new(
                "g",
                Rect::new(500.0, 500.0, 10.0, 10.0),
            ))
            .with_object(duplicate);

        let mut scene = scene;
        let f = scene
            .objects
            .iter_mut()
            .find(|object| object.id == "f")
            .expect("object f");
        f.transform = TransformView {
            scale: ninocut_core::Vec3::new(0.0, 1.0, 1.0),
            ..TransformView::default()
        };
        let g = scene
            .objects
            .iter_mut()
            .find(|object| object.id == "g")
            .expect("object g");
        g.opacity = 2.0;

        let issues = check_scene(&scene);
        let codes = issue_codes(&issues);
        for expected in [
            IssueCode::DuplicateId,
            IssueCode::Overlap,
            IssueCode::OutOfBounds,
            IssueCode::MissingAsset,
            IssueCode::InvisibleObject,
            IssueCode::InvalidTransform,
            IssueCode::Alpha,
        ] {
            assert!(codes.contains(&expected), "missing {expected:?} in {codes:?}");
        }
        let duplicate = issues
            .iter()
            .find(|issue| issue.code == IssueCode::DuplicateId)
            .expect("duplicate issue");
        assert_eq!(duplicate.object_id.as_deref(), Some("a"));
        assert_eq!(duplicate.severity, Severity::Error);
        let missing = issues
            .iter()
            .find(|issue| issue.code == IssueCode::MissingAsset)
            .expect("missing asset issue");
        assert_eq!(missing.object_id.as_deref(), Some("e"));
        assert_eq!(missing.severity, Severity::Error);
        let out_of_bounds: Vec<_> = issues
            .iter()
            .filter(|issue| issue.code == IssueCode::OutOfBounds)
            .collect();
        assert!(out_of_bounds.iter().any(|issue| issue
            .object_id
            .as_deref()
            == Some("d")
            && issue.severity == Severity::Error));
        assert!(out_of_bounds.iter().any(|issue| issue
            .object_id
            .as_deref()
            == Some("c")
            && issue.severity == Severity::Warning));
        let overlap = issues
            .iter()
            .find(|issue| issue.code == IssueCode::Overlap)
            .expect("overlap issue");
        assert_eq!(overlap.object_id.as_deref(), Some("a"));
        assert_eq!(overlap.related_object_ids, vec!["b".to_string()]);
        assert!(overlap.bounds.is_some());
        assert!(issues.iter().all(|issue| issue.object_id.is_some()));
    }

    #[test]
    fn issue_order_is_severity_then_object() {
        let scene = SceneView::new(viewport())
            .with_object(SceneObjectView::new("z", Rect::new(0.0, 0.0, 10.0, 10.0)))
            .with_object(SceneObjectView::new("y", Rect::new(2000.0, 0.0, 10.0, 10.0)));
        let issues = check_scene(&scene);
        assert!(issues.windows(2).all(|pair| {
            pair[0].severity > pair[1].severity
                || (pair[0].severity == pair[1].severity
                    && pair[0].object_id <= pair[1].object_id)
        }));
        assert_eq!(issues.first().map(|issue| issue.severity), Some(Severity::Error));
        assert_eq!(issues.first().and_then(|issue| issue.object_id.as_deref()), Some("y"));
    }

    #[test]
    fn overlap_ignores_different_layers_and_hidden_objects() {
        let scene = SceneView::new(viewport())
            .with_object(
                SceneObjectView::new("a", Rect::new(0.0, 0.0, 100.0, 100.0))
                    .with_layer(1),
            )
            .with_object(
                SceneObjectView::new("b", Rect::new(10.0, 10.0, 100.0, 100.0))
                    .with_layer(2),
            )
            .with_object(
                SceneObjectView::new("c", Rect::new(20.0, 20.0, 10.0, 10.0))
                    .with_visibility(false),
            );
        let issues = check_scene(&scene);
        assert!(!issues.iter().any(|issue| issue.code == IssueCode::Overlap));
    }

    #[test]
    fn degenerate_scene_reports_layout_problems() {
        let scene = SceneView::new(Rect::new(0.0, 0.0, 0.0, 0.0)).with_object(
            SceneObjectView::new("empty", Rect::new(10.0, 10.0, 0.0, 0.0)),
        );
        let issues = check_scene(&scene);
        let codes = issue_codes(&issues);
        assert!(codes.contains(&IssueCode::Layout));
        let viewport_issue = issues
            .iter()
            .find(|issue| issue.code == IssueCode::Layout && issue.object_id.is_none())
            .expect("viewport issue");
        assert_eq!(viewport_issue.severity, Severity::Error);
    }

    #[test]
    fn frame_alpha_expectations_are_reported() {
        let opaque = FrameImage::filled(2, 2, [1, 2, 3, 255]).unwrap();
        let transparent = FrameImage::new(2, 2).unwrap();
        let partial = FrameImage::filled(2, 2, [1, 2, 3, 128]).unwrap();

        assert!(check_frame_alpha(&opaque, AlphaExpectation::Any).is_empty());
        assert_eq!(
            check_frame_alpha(&transparent, AlphaExpectation::Any)[0].code,
            IssueCode::EmptyFrame
        );
        assert!(check_frame_alpha(&opaque, AlphaExpectation::Opaque).is_empty());
        assert_eq!(
            check_frame_alpha(&partial, AlphaExpectation::Opaque)[0].code,
            IssueCode::Alpha
        );
        assert!(check_frame_alpha(&transparent, AlphaExpectation::Transparent).is_empty());
        assert!(check_frame_alpha(&partial, AlphaExpectation::Partial).is_empty());
        assert_eq!(
            check_frame_alpha(&opaque, AlphaExpectation::Partial)[0].code,
            IssueCode::Alpha
        );
    }

    #[test]
    fn issues_round_trip_through_json() {
        let issue = TechnicalIssue::new(IssueCode::Overlap, Severity::Warning, "overlap")
            .with_object("a")
            .with_related("b")
            .with_bounds(Rect::new(1.0, 2.0, 3.0, 4.0));
        let json = serde_json::to_string(&issue).unwrap();
        assert!(json.contains("\"code\":\"overlap\""));
        assert!(json.contains("\"severity\":\"warning\""));
        assert_eq!(serde_json::from_str::<TechnicalIssue>(&json).unwrap(), issue);
    }
}