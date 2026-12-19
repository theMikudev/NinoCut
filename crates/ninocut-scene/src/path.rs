//! Vector path geometry with deterministic polyline/cubic flattening.

use std::fmt;

use ninocut_core::{NodeId, Rect, Vec2};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::SceneError;

/// Maximum number of commands in one path node.
pub const MAX_PATH_COMMANDS: usize = 4096;
/// Fixed number of line segments used to flatten each cubic Bezier segment.
pub const PATH_CUBIC_SEGMENTS: usize = 16;

/// One path command, serialized with a `cmd` tag.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum PathCommand {
    MoveTo { to: Vec2 },
    LineTo { to: Vec2 },
    CubicTo {
        control1: Vec2,
        control2: Vec2,
        to: Vec2,
    },
    Close,
}

/// Fill rule for a vector path node.
///
/// Serialization is canonical `non_zero`/`even_odd`. Deserialization also
/// accepts `nonzero`, `non-zero`, `evenodd`, and `even-odd`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathFillRule {
    #[default]
    NonZero,
    EvenOdd,
}

impl PathFillRule {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NonZero => "non_zero",
            Self::EvenOdd => "even_odd",
        }
    }
}

impl Serialize for PathFillRule {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PathFillRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PathFillRuleVisitor;

        impl Visitor<'_> for PathFillRuleVisitor {
            type Value = PathFillRule;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "non_zero, nonzero, non-zero, even_odd, evenodd, or even-odd",
                )
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                match value {
                    "non_zero" | "nonzero" | "non-zero" => Ok(PathFillRule::NonZero),
                    "even_odd" | "evenodd" | "even-odd" => Ok(PathFillRule::EvenOdd),
                    other => Err(E::unknown_variant(
                        other,
                        &["non_zero", "even_odd"],
                    )),
                }
            }
        }

        deserializer.deserialize_str(PathFillRuleVisitor)
    }
}

/// One flattened contour in node-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PathContour {
    /// Polyline points; the closing edge is implicit when `closed` is true.
    pub points: Vec<Vec2>,
    /// Whether the stroke joins the last point back to the first point.
    pub closed: bool,
}

/// Deterministically flattened vector path.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlattenedPath {
    pub contours: Vec<PathContour>,
}

impl FlattenedPath {
    /// Tight axis-aligned bounds of all flattened points, if any.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let mut points = self
            .contours
            .iter()
            .flat_map(|contour| contour.points.iter())
            .filter(|point| point.x.is_finite() && point.y.is_finite());
        let first = points.next()?;
        let mut left = first.x;
        let mut right = first.x;
        let mut top = first.y;
        let mut bottom = first.y;
        for point in points {
            left = left.min(point.x);
            right = right.max(point.x);
            top = top.min(point.y);
            bottom = bottom.max(point.y);
        }
        Some(Rect::new(left, top, right - left, bottom - top))
    }
}

/// Interior parameter values where one cubic axis derivative vanishes.
fn cubic_axis_extrema(p0: f32, p1: f32, p2: f32, p3: f32) -> Vec<f32> {
    let a = p3 - 3.0 * p2 + 3.0 * p1 - p0;
    let b = 2.0 * (p0 - 2.0 * p1 + p2);
    let c = p1 - p0;
    let mut roots = Vec::with_capacity(2);
    let mut push_root = |t: f32| {
        if t.is_finite() && t > 1.0e-4 && t < 1.0 - 1.0e-4 {
            roots.push(t);
        }
    };
    if a.abs() <= 1.0e-9 {
        if b.abs() > 1.0e-9 {
            push_root(-c / b);
        }
    } else {
        let discriminant = b * b - 4.0 * a * c;
        if discriminant >= 0.0 {
            let root = discriminant.sqrt();
            push_root((-b + root) / (2.0 * a));
            push_root((-b - root) / (2.0 * a));
        }
    }
    roots
}

fn flush_contour(
    points: &mut Vec<Vec2>,
    contour_closed: &mut bool,
    path_closed: bool,
    contours: &mut Vec<PathContour>,
) {
    if points.len() >= 2 {
        contours.push(PathContour {
            points: std::mem::take(points),
            closed: *contour_closed || path_closed,
        });
    } else {
        points.clear();
    }
    *contour_closed = false;
}

/// Flatten path commands into polylines in node-local coordinates.
///
/// Each cubic segment is sampled at `PATH_CUBIC_SEGMENTS` equal parameter
/// steps plus any interior x/y extrema so the flattened geometry and its
/// bounds include the exact cubic turning points. An explicit `close` closes
/// its own subpath; `closed` also closes every open subpath for stroking.
/// Degenerate single-point subpaths are dropped. Non-finite input is ignored
/// defensively (validation rejects it before rendering).
#[must_use]
pub fn flatten_path(commands: &[PathCommand], closed: bool) -> FlattenedPath {
    let mut contours = Vec::new();
    let mut points: Vec<Vec2> = Vec::new();
    let mut contour_closed = false;
    let mut current: Option<Vec2> = None;
    let mut active = false;

    for command in commands {
        match *command {
            PathCommand::MoveTo { to } => {
                flush_contour(&mut points, &mut contour_closed, closed, &mut contours);
                points.push(to);
                current = Some(to);
                active = true;
            }
            PathCommand::LineTo { to } => {
                if active {
                    if let Some(previous) = current {
                        if previous.x.is_finite()
                            && previous.y.is_finite()
                            && to.x.is_finite()
                            && to.y.is_finite()
                        {
                            points.push(to);
                            current = Some(to);
                        }
                    }
                }
            }
            PathCommand::CubicTo {
                control1,
                control2,
                to,
            } => {
                if active {
                    if let Some(start) = current {
                        if start.x.is_finite()
                            && start.y.is_finite()
                            && control1.x.is_finite()
                            && control1.y.is_finite()
                            && control2.x.is_finite()
                            && control2.y.is_finite()
                            && to.x.is_finite()
                            && to.y.is_finite()
                        {
                            let mut steps: Vec<f32> = (1..=PATH_CUBIC_SEGMENTS)
                                .map(|step| step as f32 / PATH_CUBIC_SEGMENTS as f32)
                                .collect();
                            steps.extend(cubic_axis_extrema(
                                start.x,
                                control1.x,
                                control2.x,
                                to.x,
                            ));
                            steps.extend(cubic_axis_extrema(
                                start.y,
                                control1.y,
                                control2.y,
                                to.y,
                            ));
                            steps.sort_by(|left, right| {
                                left.partial_cmp(right)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            });
                            let mut previous = 0.0f32;
                            for t in steps {
                                if t - previous <= 1.0e-4 {
                                    continue;
                                }
                                previous = t;
                                let mt = 1.0 - t;
                                let a = mt * mt * mt;
                                let b = 3.0 * mt * mt * t;
                                let c = 3.0 * mt * t * t;
                                let d = t * t * t;
                                points.push(Vec2::new(
                                    a * start.x + b * control1.x + c * control2.x + d * to.x,
                                    a * start.y + b * control1.y + c * control2.y + d * to.y,
                                ));
                            }
                            current = Some(to);
                        }
                    }
                }
            }
            PathCommand::Close => {
                if active {
                    contour_closed = true;
                    flush_contour(&mut points, &mut contour_closed, closed, &mut contours);
                    current = None;
                    active = false;
                }
            }
        }
    }
    flush_contour(&mut points, &mut contour_closed, closed, &mut contours);
    FlattenedPath { contours }
}

pub(crate) fn validate_path(commands: &[PathCommand], id: &NodeId) -> Result<(), SceneError> {
    if commands.is_empty() {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: "path requires at least one command".to_owned(),
        });
    }
    if commands.len() > MAX_PATH_COMMANDS {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("path has more than {MAX_PATH_COMMANDS} commands"),
        });
    }
    if !matches!(commands.first(), Some(PathCommand::MoveTo { .. })) {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: "path must start with a move_to command".to_owned(),
        });
    }
    let mut active = false;
    let mut has_drawing = false;
    let finite = |point: Vec2| point.x.is_finite() && point.y.is_finite();
    for command in commands {
        match *command {
            PathCommand::MoveTo { to } => {
                if !finite(to) {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "path coordinates must be finite".to_owned(),
                    });
                }
                active = true;
            }
            PathCommand::LineTo { to } => {
                if !finite(to) {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "path coordinates must be finite".to_owned(),
                    });
                }
                if !active {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "line_to requires an active move_to subpath".to_owned(),
                    });
                }
                has_drawing = true;
            }
            PathCommand::CubicTo {
                control1,
                control2,
                to,
            } => {
                if !finite(control1) || !finite(control2) || !finite(to) {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "path coordinates must be finite".to_owned(),
                    });
                }
                if !active {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "cubic_to requires an active move_to subpath".to_owned(),
                    });
                }
                has_drawing = true;
            }
            PathCommand::Close => {
                if !active {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "close requires an active move_to subpath".to_owned(),
                    });
                }
                active = false;
            }
        }
    }
    if !has_drawing {
        return Err(SceneError::InvalidNode {
            id: id.clone(),
            reason: "path requires at least one line_to or cubic_to command".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ninocut_core::{NodeId, Vec2};

    use super::{flatten_path, validate_path, PathCommand, PathFillRule, PATH_CUBIC_SEGMENTS};

    fn id() -> NodeId {
        NodeId::new("path").unwrap()
    }

    #[test]
    fn polygons_flatten_into_closed_and_open_contours() {
        let commands = vec![
            PathCommand::MoveTo { to: Vec2::new(0.0, 0.0) },
            PathCommand::LineTo { to: Vec2::new(10.0, 0.0) },
            PathCommand::LineTo { to: Vec2::new(10.0, 5.0) },
            PathCommand::Close,
        ];
        validate_path(&commands, &id()).unwrap();
        let flat = flatten_path(&commands, false);
        assert_eq!(flat.contours.len(), 1);
        assert!(flat.contours[0].closed);
        assert_eq!(flat.contours[0].points.len(), 3);
        let bounds = flat.bounds().unwrap();
        assert_eq!(bounds.width, 10.0);
        assert_eq!(bounds.height, 5.0);

        let open = flatten_path(&commands[..3], false);
        assert!(!open.contours[0].closed);
        let forced_closed = flatten_path(&commands[..3], true);
        assert!(forced_closed.contours[0].closed);
    }

    #[test]
    fn cubics_flatten_to_fixed_segments() {
        let commands = vec![
            PathCommand::MoveTo { to: Vec2::ZERO },
            PathCommand::CubicTo {
                control1: Vec2::new(0.0, 10.0),
                control2: Vec2::new(10.0, 10.0),
                to: Vec2::new(10.0, 0.0),
            },
        ];
        validate_path(&commands, &id()).unwrap();
        let flat = flatten_path(&commands, false);
        assert_eq!(flat.contours[0].points.len(), 1 + PATH_CUBIC_SEGMENTS);
        let bounds = flat.bounds().unwrap();
        assert!((bounds.height - 7.5).abs() < 0.01, "height {}", bounds.height);
    }

    #[test]
    fn open_cubic_repro_is_a_single_smooth_arch_with_tight_curve_bounds() {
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
        validate_path(&commands, &id()).unwrap();
        let flat = flatten_path(&commands, false);
        assert_eq!(flat.contours.len(), 1);
        assert!(!flat.contours[0].closed);
        let points = &flat.contours[0].points;
        assert_eq!(points.len(), 1 + PATH_CUBIC_SEGMENTS);
        assert_eq!(points[0], Vec2::new(10.0, 180.0));
        assert!((points[points.len() - 1].x - 290.0).abs() < 1.0e-3);
        assert!((points[points.len() - 1].y - 180.0).abs() < 1.0e-3);
        for pair in points.windows(2) {
            assert!(
                pair[1].x > pair[0].x,
                "flattened cubic must progress monotonically in x: {pair:?}"
            );
        }
        // Control points at y=20 are not on the cubic; the true tight curve
        // bounds peak at y=60 (t=0.5, sampled exactly) and span y=60..180.
        let min_y = points
            .iter()
            .map(|point| point.y)
            .fold(f32::INFINITY, f32::min);
        assert!((min_y - 60.0).abs() < 1.0e-3, "min y was {min_y}");
        assert!(points.iter().all(|point| point.y >= 59.99));
        let bounds = flat.bounds().unwrap();
        assert!((bounds.x - 10.0).abs() < 1.0e-3);
        assert!((bounds.y - 60.0).abs() < 1.0e-3);
        assert!((bounds.width - 280.0).abs() < 1.0e-3);
        assert!((bounds.height - 120.0).abs() < 1.0e-3);
    }

    #[test]
    fn cubic_flattening_includes_exact_interior_extrema_for_bounds() {
        let commands = vec![
            PathCommand::MoveTo {
                to: Vec2::new(0.0, 0.0),
            },
            PathCommand::CubicTo {
                control1: Vec2::new(0.0, 30.0),
                control2: Vec2::new(100.0, 10.0),
                to: Vec2::new(100.0, 0.0),
            },
        ];
        let flat = flatten_path(&commands, false);
        let points = &flat.contours[0].points;
        // The y extremum is at t=(5-sqrt(7))/6 ~= 0.3924, between the fixed
        // 1/16 parameter samples.
        let t = (5.0 - 7.0f64.sqrt()) / 6.0;
        let expected_height = (90.0 * t - 150.0 * t * t + 60.0 * t * t * t) as f32;
        let bounds = flat.bounds().unwrap();
        assert!((bounds.x - 0.0).abs() < 1.0e-3);
        assert!((bounds.y - 0.0).abs() < 1.0e-3);
        assert!((bounds.width - 100.0).abs() < 1.0e-3);
        assert!(
            (bounds.height - expected_height).abs() < 1.0e-3,
            "bounds height {} != exact extremum {expected_height}",
            bounds.height
        );
        let point_max_y = points
            .iter()
            .map(|point| point.y)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (point_max_y - expected_height).abs() < 1.0e-3,
            "extremum point was not included in flattened geometry: {point_max_y}"
        );
        assert_eq!(points.len(), 1 + PATH_CUBIC_SEGMENTS + 1);
    }

    #[test]
    fn fill_rule_aliases_parse_and_serialize_canonically() {
        for alias in ["non_zero", "nonzero", "non-zero"] {
            let parsed: PathFillRule =
                serde_json::from_str(&format!("\"{alias}\"")).unwrap();
            assert_eq!(parsed, PathFillRule::NonZero);
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                "\"non_zero\""
            );
        }
        for alias in ["even_odd", "evenodd", "even-odd"] {
            let parsed: PathFillRule =
                serde_json::from_str(&format!("\"{alias}\"")).unwrap();
            assert_eq!(parsed, PathFillRule::EvenOdd);
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                "\"even_odd\""
            );
        }
        assert!(serde_json::from_str::<PathFillRule>("\"winding\"").is_err());
        assert!(serde_json::from_str::<PathFillRule>("1").is_err());
        assert_eq!(PathFillRule::default(), PathFillRule::NonZero);
    }

    #[test]
    fn validation_rejects_malformed_paths() {
        assert!(validate_path(&[], &id()).is_err());
        let bad_start = vec![PathCommand::LineTo { to: Vec2::ZERO }];
        assert!(validate_path(&bad_start, &id()).is_err());
        let nan = vec![
            PathCommand::MoveTo { to: Vec2::ZERO },
            PathCommand::LineTo {
                to: Vec2::new(f32::NAN, 0.0),
            },
        ];
        assert!(validate_path(&nan, &id()).is_err());
        let only_move = vec![PathCommand::MoveTo { to: Vec2::ZERO }];
        assert!(validate_path(&only_move, &id()).is_err());
        let line_after_close = vec![
            PathCommand::MoveTo { to: Vec2::ZERO },
            PathCommand::LineTo { to: Vec2::new(1.0, 1.0) },
            PathCommand::Close,
            PathCommand::LineTo { to: Vec2::new(2.0, 2.0) },
        ];
        assert!(validate_path(&line_after_close, &id()).is_err());
    }
}
