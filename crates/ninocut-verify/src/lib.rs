//! Technical inspection, image metrics, contact sheets, and JSON reports.
//!
//! The crate is deliberately independent of `ninocut-scene`: the CLI adapts
//! the live scene into [`checks::SceneView`] so the verifier never depends on
//! renderer or scene internals. All measurements are deterministic for
//! identical inputs and never read the clock or unseeded randomness.

pub mod checks;
pub mod contact_sheet;
pub mod error;
pub mod evidence;
pub mod frame;
pub mod metrics;
pub mod report;

pub use checks::{
    check_frame_alpha, check_scene, sort_issues, AlphaExpectation, AssetView, IssueCode,
    SceneObjectView, SceneView, Severity, TechnicalIssue, TransformView,
};
pub use contact_sheet::{
    CellPosition, ContactSheet, ContactSheetBuilder, ContactSheetEntry, ContactSheetManifest,
    ContactSheetSpec, RescaleMode,
};
pub use error::VerifyError;
pub use evidence::{
    crop_region, is_safe_file_name, sanitize_id, CropBoundsSource, CropRegion, EvidenceBounds,
    EvidenceCrop, EvidenceLinks, EvidenceManifest, EvidenceMetrics, EvidenceOptions, EvidencePack,
    EvidenceSkipReason, EvidenceSkipped, EvidenceSummary, DEFAULT_CROP_PADDING,
};
pub use frame::{AlphaStats, FrameImage, FrameMetadata, PerceptualHash};
pub use metrics::{
    compare, difference_map, difference_stats, luma_plane, perceptual_hash, psnr_rgb, ssim_global,
    ssim_windowed, DifferenceStats, VisualComparison,
};
pub use report::{InspectionReport, SceneSummary, TechnicalSection};
/// Report schema identifier (`ninocut.inspect/v1`).
pub const REPORT_SCHEMA: &str = report::SCHEMA;
/// Contact-sheet manifest schema identifier (`ninocut.contactsheet/v1`).
pub const CONTACT_SHEET_SCHEMA: &str = contact_sheet::SCHEMA;
/// Evidence-pack manifest schema identifier (`ninocut.evidence/v1`).
pub const EVIDENCE_SCHEMA: &str = evidence::SCHEMA;
/// Hard upper bound on per-issue crops in one evidence pack.
pub const MAX_EVIDENCE_CROPS: u32 = evidence::MAX_CROPS;