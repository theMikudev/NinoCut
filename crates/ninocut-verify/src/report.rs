//! Machine-readable inspection reports combining technical and visual results.

use ninocut_core::Rect;
use serde::{Deserialize, Serialize};

use crate::checks::{check_scene, SceneView, Severity, TechnicalIssue};
use crate::error::VerifyError;
use crate::frame::FrameMetadata;
use crate::metrics::VisualComparison;

/// Versioned schema identifier written into every report.
pub const SCHEMA: &str = "ninocut.inspect/v1";

/// JSON Schema document describing report layout. Published alongside the CLI.
pub const SCHEMA_DOCUMENT: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "ninocut.inspect/v1",
  "title": "NinoCut inspection report",
  "type": "object",
  "required": ["schema", "technical"],
  "properties": {
    "schema": { "const": "ninocut.inspect/v1" },
    "frame": { "type": ["object", "null"] },
    "scene": {
      "type": ["object", "null"],
      "required": ["viewport", "object_count", "visible_count"],
      "properties": {
        "viewport": { "$ref": "#/$defs/rect" },
        "object_count": { "type": "integer", "minimum": 0 },
        "visible_count": { "type": "integer", "minimum": 0 }
      }
    },
    "technical": {
      "type": "object",
      "required": ["issues", "errors", "warnings", "infos"],
      "properties": {
        "issues": { "type": "array", "items": { "$ref": "#/$defs/issue" } },
        "errors": { "type": "integer", "minimum": 0 },
        "warnings": { "type": "integer", "minimum": 0 },
        "infos": { "type": "integer", "minimum": 0 }
      }
    },
    "visual": { "type": ["object", "null"] }
  },
  "$defs": {
    "rect": {
      "type": "object",
      "required": ["x", "y", "width", "height"],
      "properties": {
        "x": { "type": "number" },
        "y": { "type": "number" },
        "width": { "type": "number" },
        "height": { "type": "number" }
      }
    },
    "issue": {
      "type": "object",
      "required": ["code", "severity", "message"],
      "properties": {
        "code": { "type": "string" },
        "severity": { "enum": ["info", "warning", "error"] },
        "object_id": { "type": ["string", "null"] },
        "related_object_ids": { "type": "array", "items": { "type": "string" } },
        "message": { "type": "string" },
        "bounds": { "$ref": "#/$defs/rect" }
      }
    }
  }
}"##;

/// Counts and sorted issues for the technical part of a report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TechnicalSection {
    /// Issues sorted by severity (errors first), object ID, and code.
    pub issues: Vec<TechnicalIssue>,
    /// Number of error-severity issues.
    pub errors: u32,
    /// Number of warning-severity issues.
    pub warnings: u32,
    /// Number of info-severity issues.
    pub infos: u32,
}

impl TechnicalSection {
    /// Sort issues deterministically and recompute counts.
    #[must_use]
    pub fn new(mut issues: Vec<TechnicalIssue>) -> Self {
        crate::checks::sort_issues(&mut issues);
        let mut errors = 0u32;
        let mut warnings = 0u32;
        let mut infos = 0u32;
        for issue in &issues {
            match issue.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Info => infos += 1,
            }
        }
        Self {
            issues,
            errors,
            warnings,
            infos,
        }
    }

    /// True when at least one issue has error severity.
    #[must_use]
    pub fn is_blocking(&self) -> bool {
        self.errors > 0
    }

    /// Highest severity present, if any.
    #[must_use]
    pub fn highest_severity(&self) -> Option<Severity> {
        self.issues.first().map(|issue| issue.severity)
    }
}

impl<'de> Deserialize<'de> for TechnicalSection {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            issues: Vec<TechnicalIssue>,
        }
        let raw = Raw::deserialize(deserializer)?;
        Ok(Self::new(raw.issues))
    }
}

/// Summary of the scene snapshot used for technical checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSummary {
    /// Viewport in pixels.
    pub viewport: Rect,
    /// Total object count.
    pub object_count: u32,
    /// Object count with `visible = true` and positive opacity.
    pub visible_count: u32,
}

impl SceneSummary {
    /// Summarize a scene view.
    #[must_use]
    pub fn from_view(view: &SceneView) -> Self {
        let object_count = u32::try_from(view.objects.len()).unwrap_or(u32::MAX);
        let visible_count = u32::try_from(
            view.objects
                .iter()
                .filter(|object| object.visible && object.opacity > 0.0)
                .count(),
        )
        .unwrap_or(u32::MAX);
        Self {
            viewport: view.viewport,
            object_count,
            visible_count,
        }
    }
}

/// Combined technical and visual inspection evidence for one render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectionReport {
    /// Versioned schema identifier; always [`SCHEMA`].
    pub schema: String,
    /// Metadata of the inspected frame, when one was rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<FrameMetadata>,
    /// Summary of the scene snapshot used for the checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneSummary>,
    /// Technical issues with counts.
    pub technical: TechnicalSection,
    /// Visual comparison against a reference frame, when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<VisualComparison>,
}

impl Default for InspectionReport {
    fn default() -> Self {
        Self::new()
    }
}

impl InspectionReport {
    /// Empty report with the current schema identifier.
    #[must_use]
    pub fn new() -> Self {
        Self {
            schema: SCHEMA.to_string(),
            frame: None,
            scene: None,
            technical: TechnicalSection::new(Vec::new()),
            visual: None,
        }
    }

    /// Build a report from a scene view, running all technical checks.
    #[must_use]
    pub fn from_scene(view: &SceneView) -> Self {
        Self::new()
            .with_scene(SceneSummary::from_view(view))
            .with_issues(check_scene(view))
    }

    /// Attach sorted issues.
    #[must_use]
    pub fn with_issues(mut self, issues: Vec<TechnicalIssue>) -> Self {
        self.technical = TechnicalSection::new(issues);
        self
    }

    /// Attach frame metadata.
    #[must_use]
    pub fn with_frame(mut self, frame: FrameMetadata) -> Self {
        self.frame = Some(frame);
        self
    }

    /// Attach the scene summary.
    #[must_use]
    pub fn with_scene(mut self, scene: SceneSummary) -> Self {
        self.scene = Some(scene);
        self
    }

    /// Attach a visual comparison.
    #[must_use]
    pub fn with_visual(mut self, visual: VisualComparison) -> Self {
        self.visual = Some(visual);
        self
    }

    /// True when no error-severity issue is present.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        !self.technical.is_blocking()
    }

    /// Highest technical severity present.
    #[must_use]
    pub fn highest_severity(&self) -> Option<Severity> {
        self.technical.highest_severity()
    }

    /// Serialize to single-line JSON.
    pub fn to_json(&self) -> Result<String, VerifyError> {
        serde_json::to_string(self).map_err(VerifyError::json)
    }

    /// Serialize to pretty-printed JSON for human inspection.
    pub fn to_json_pretty(&self) -> Result<String, VerifyError> {
        serde_json::to_string_pretty(self).map_err(VerifyError::json)
    }

    /// Parse a report and validate its schema identifier.
    pub fn from_json(text: &str) -> Result<Self, VerifyError> {
        let report: Self = serde_json::from_str(text).map_err(VerifyError::json)?;
        if report.schema != SCHEMA {
            return Err(VerifyError::invalid_argument(format!(
                "unsupported inspection schema `{}`; expected `{SCHEMA}`",
                report.schema
            )));
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::{InspectionReport, SCHEMA, SCHEMA_DOCUMENT};
    use crate::checks::{AssetView, IssueCode, SceneObjectView, SceneView, Severity, TechnicalIssue};
    use crate::frame::test_support::ramp;
    use crate::metrics::compare;
    use ninocut_core::Rect;

    #[test]
    fn empty_report_uses_the_current_schema() {
        let report = InspectionReport::new();
        assert_eq!(report.schema, SCHEMA);
        assert!(report.is_ok());
        assert_eq!(report.technical.errors, 0);
        let json = report.to_json().unwrap();
        assert!(json.starts_with("{\"schema\":\"ninocut.inspect/v1\""));
        assert_eq!(InspectionReport::from_json(&json).unwrap(), report);
    }

    #[test]
    fn schema_document_is_valid_json_and_names_the_schema() {
        let document: serde_json::Value = serde_json::from_str(SCHEMA_DOCUMENT).unwrap();
        assert_eq!(document["$id"], SCHEMA);
        assert_eq!(document["properties"]["schema"]["const"], SCHEMA);
    }

    #[test]
    fn report_sorts_issues_and_counts_severities() {
        let report = InspectionReport::new().with_issues(vec![
            TechnicalIssue::new(IssueCode::Overlap, Severity::Warning, "w")
                .with_object("b"),
            TechnicalIssue::new(IssueCode::MissingAsset, Severity::Error, "e")
                .with_object("c"),
            TechnicalIssue::new(IssueCode::InvisibleObject, Severity::Info, "i")
                .with_object("a"),
        ]);
        assert_eq!(report.technical.errors, 1);
        assert_eq!(report.technical.warnings, 1);
        assert_eq!(report.technical.infos, 1);
        assert_eq!(report.highest_severity(), Some(Severity::Error));
        assert!(report.technical.is_blocking());
        let severities: Vec<_> = report
            .technical
            .issues
            .iter()
            .map(|issue| issue.severity)
            .collect();
        assert_eq!(
            severities,
            vec![Severity::Error, Severity::Warning, Severity::Info]
        );
        let json = report.to_json().unwrap();
        let parsed = InspectionReport::from_json(&json).unwrap();
        assert_eq!(parsed, report);
        assert_eq!(parsed.technical.errors, 1);
    }

    #[test]
    fn deserialization_recomputes_counts() {
        let json = r#"{
            "schema": "ninocut.inspect/v1",
            "technical": {
                "issues": [{
                    "code": "overlap",
                    "severity": "warning",
                    "message": "x"
                }],
                "errors": 99,
                "warnings": 99,
                "infos": 99
            }
        }"#;
        let report = InspectionReport::from_json(json).unwrap();
        assert_eq!(report.technical.errors, 0);
        assert_eq!(report.technical.warnings, 1);
        assert_eq!(report.technical.infos, 0);
    }

    #[test]
    fn wrong_schema_is_rejected() {
        let json = r#"{"schema":"ninocut.inspect/v2","technical":{"issues":[]}}"#;
        let error = InspectionReport::from_json(json).unwrap_err();
        assert!(error.to_string().contains("unsupported inspection schema"));
        let error = InspectionReport::from_json("{").unwrap_err();
        assert!(error.to_string().contains("JSON failure"));
    }

    #[test]
    fn scene_report_includes_summary_and_issues() {
        let view = SceneView::new(Rect::new(0.0, 0.0, 640.0, 480.0)).with_object(
            SceneObjectView::new("missing", Rect::new(0.0, 0.0, 10.0, 10.0)).with_asset(
                AssetView {
                    id: "texture.png".to_string(),
                    available: false,
                    kind: None,
                },
            ),
        );
        let report = InspectionReport::from_scene(&view);
        assert_eq!(report.scene.as_ref().unwrap().object_count, 1);
        assert_eq!(report.scene.as_ref().unwrap().visible_count, 1);
        assert!(!report.is_ok());
        assert_eq!(
            report.technical.issues[0].code,
            IssueCode::MissingAsset
        );
    }

    #[test]
    fn visual_report_omits_infinite_psnr() {
        let frame = ramp(16, 16);
        let comparison = compare(&frame, &frame).unwrap();
        let report = InspectionReport::new()
            .with_frame(frame.metadata(0).unwrap())
            .with_visual(comparison);
        let json = report.to_json().unwrap();
        assert!(!json.contains("psnr_db"));
        assert!(json.contains("\"ssim\":1.0"));
        assert_eq!(InspectionReport::from_json(&json).unwrap(), report);
    }
}