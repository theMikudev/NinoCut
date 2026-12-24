//! AI evidence packs: per-issue crops, a full frame, metrics, and a manifest.
//!
//! A pack is built entirely in memory. [`EvidencePack::build`] never touches the
//! filesystem; callers either consume the PNG byte buffers directly or use
//! [`EvidencePack::write_to`], which writes the manifest and every referenced
//! image into a directory with a temporary file plus rename.
//!
//! Determinism is a hard requirement: the input issues are sorted with the same
//! ordering used by technical reports, crop bounds are rounded and clamped with
//! integer arithmetic, and names are derived only from the issue index and the
//! sanitized object ID. Identical inputs always produce byte-identical packs.
//!
//! Crop policy:
//!
//! - Issue bounds are expanded by a fixed pixel padding (eight pixels by
//!   default), then clamped to the frame.
//! - Bounds that are missing, non-finite, or collapse to an empty pixel region
//!   use the whole frame as a documented fallback. The manifest records this
//!   with `bounds_source: "full_frame_fallback"`.
//! - At most [`MAX_CROPS`] crops are produced. Any remaining issues are listed
//!   in the manifest under `skipped` with reason `crop_limit`; they are never
//!   silently dropped.
//! - File names never contain path separators or `..`; object IDs are reduced
//!   to an ASCII slug. Directory traversal cannot be expressed through the
//!   generated names, and [`EvidencePack::write_to`] validates every name again.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_core::{FrameIndex, Rect};
use serde::{Deserialize, Serialize};

use crate::checks::{sort_issues, IssueCode, Severity, TechnicalIssue};
use crate::error::VerifyError;
use crate::frame::{FrameImage, PerceptualHash};
use crate::metrics::{difference_map, perceptual_hash, DifferenceStats, VisualComparison};

/// Versioned schema identifier written into every evidence manifest.
pub const SCHEMA: &str = "ninocut.evidence/v1";

/// Hard upper bound on per-issue crops in one pack.
pub const MAX_CROPS: u32 = 64;

/// Default pixel padding around issue bounds.
pub const DEFAULT_CROP_PADDING: u32 = 8;

/// File name of the manifest inside an evidence directory.
pub const MANIFEST_FILE: &str = "evidence.json";

/// File name of the full-frame image inside an evidence directory.
pub const FULL_FRAME_FILE: &str = "frame.png";

/// File name of the difference map inside an evidence directory.
pub const DIFFERENCE_MAP_FILE: &str = "difference.png";

/// Longest sanitized ID slug used in a crop file name.
const MAX_SLUG_LEN: usize = 48;

static EVIDENCE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Options controlling one evidence pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvidenceOptions {
    /// Zero-based frame index stored in the manifest.
    pub frame_index: FrameIndex,
    /// Padding in pixels added around issue bounds before clamping.
    pub padding: u32,
    /// Requested crop count. Clamped to [`MAX_CROPS`]; zero disables crops.
    pub max_crops: u32,
}

impl Default for EvidenceOptions {
    fn default() -> Self {
        Self {
            frame_index: 0,
            padding: DEFAULT_CROP_PADDING,
            max_crops: MAX_CROPS,
        }
    }
}

/// Why an issue did not receive a crop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSkipReason {
    /// The per-pack crop cap was reached.
    CropLimit,
}

impl EvidenceSkipReason {
    /// Stable lower-case name used in JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CropLimit => "crop_limit",
        }
    }
}

/// How the pixel region of a crop was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CropBoundsSource {
    /// The issue had usable bounds; padding was applied and clamped.
    IssueBounds,
    /// The issue had no usable bounds and the whole frame was used.
    FullFrameFallback,
}

/// Integer pixel region selected for one crop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRegion {
    /// Left edge in frame pixels.
    pub x: u32,
    /// Top edge in frame pixels.
    pub y: u32,
    /// Region width in pixels. Always at least one when the frame is non-empty.
    pub width: u32,
    /// Region height in pixels. Always at least one when the frame is non-empty.
    pub height: u32,
    /// True when the whole frame was used as a fallback.
    pub fallback: bool,
}

impl CropRegion {
    fn full_frame(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
            fallback: true,
        }
    }

    /// Region as serialized bounds.
    #[must_use]
    pub fn bounds(self) -> EvidenceBounds {
        EvidenceBounds {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }

    /// Source recorded in the manifest.
    #[must_use]
    pub fn source(self) -> CropBoundsSource {
        if self.fallback {
            CropBoundsSource::FullFrameFallback
        } else {
            CropBoundsSource::IssueBounds
        }
    }
}

/// Integer pixel bounds stored in an evidence manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceBounds {
    /// Left edge in frame pixels.
    pub x: u32,
    /// Top edge in frame pixels.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl EvidenceBounds {
    /// Right edge, exclusive.
    #[must_use]
    pub fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    /// Bottom edge, exclusive.
    #[must_use]
    pub fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }
}

/// Compute the padded, clamped crop region for one issue.
///
/// A missing, non-finite, or empty region falls back to the whole frame. The
/// frame dimensions are expected to come from a real [`FrameImage`]; zero
/// dimensions produce a zero-size fallback region.
#[must_use]
pub fn crop_region(
    frame_width: u32,
    frame_height: u32,
    bounds: Option<Rect>,
    padding: u32,
) -> CropRegion {
    if frame_width == 0 || frame_height == 0 {
        return CropRegion::full_frame(frame_width, frame_height);
    }
    let Some(bounds) = bounds else {
        return CropRegion::full_frame(frame_width, frame_height);
    };
    let finite = bounds.x.is_finite()
        && bounds.y.is_finite()
        && bounds.width.is_finite()
        && bounds.height.is_finite();
    if !finite || bounds.is_empty() {
        return CropRegion::full_frame(frame_width, frame_height);
    }

    let pad = padding as f32;
    let width = frame_width as f32;
    let height = frame_height as f32;
    let left = (bounds.left().floor() - pad).clamp(0.0, width);
    let top = (bounds.top().floor() - pad).clamp(0.0, height);
    let right = (bounds.right().ceil() + pad).clamp(0.0, width);
    let bottom = (bounds.bottom().ceil() + pad).clamp(0.0, height);

    let x = left as u32;
    let y = top as u32;
    let region_width = (right as u32).saturating_sub(x);
    let region_height = (bottom as u32).saturating_sub(y);
    if region_width == 0 || region_height == 0 {
        return CropRegion::full_frame(frame_width, frame_height);
    }
    CropRegion {
        x,
        y,
        width: region_width,
        height: region_height,
        fallback: false,
    }
}

/// One issue that received a crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceCrop {
    /// Zero-based index in the deterministic issue order.
    pub index: u32,
    /// Stable diagnostic code.
    pub code: IssueCode,
    /// Severity assigned by the check.
    pub severity: Severity,
    /// Stable scene object ID, when the issue names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// Related objects, for example the second object in an overlap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_object_ids: Vec<String>,
    /// Human-readable explanation.
    pub message: String,
    /// Crop file name, relative to the manifest directory.
    pub file: String,
    /// Relative link to the crop, identical to `file`.
    pub relative_path: String,
    /// Integer pixel bounds inside the frame.
    pub bounds: EvidenceBounds,
    /// How the region was chosen.
    pub bounds_source: CropBoundsSource,
}

/// One issue that did not receive a crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceSkipped {
    /// Zero-based index in the deterministic issue order.
    pub index: u32,
    /// Stable diagnostic code.
    pub code: IssueCode,
    /// Severity assigned by the check.
    pub severity: Severity,
    /// Stable scene object ID, when the issue names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// Human-readable explanation.
    pub message: String,
    /// Why the issue was skipped.
    pub reason: EvidenceSkipReason,
}

/// Relative links to every pack-level artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceLinks {
    /// Manifest file name, always [`MANIFEST_FILE`].
    pub manifest: String,
    /// Full-frame PNG file name.
    pub full_frame: String,
    /// Difference map PNG file name, when a reference was compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difference_map: Option<String>,
}

/// Frame and comparison metrics recorded in the manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceMetrics {
    /// 64-bit perceptual hash of the rendered frame, as 16 hex characters.
    pub phash: PerceptualHash,
    /// Mean Rec. 709 luma in the 0..255 range.
    pub mean_luma: f64,
    /// Perceptual hash of the reference frame, when compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_phash: Option<PerceptualHash>,
    /// Hamming distance between candidate and reference hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phash_distance: Option<u32>,
    /// Global SSIM in the -1..1 range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssim: Option<f64>,
    /// Mean SSIM over non-overlapping windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windowed_ssim: Option<f64>,
    /// PSNR over RGB in dB; absent when the frames are identical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psnr_db: Option<f64>,
    /// Per-pixel difference summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difference: Option<DifferenceStats>,
}

/// Counts for the complete issue list and the produced crops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSummary {
    /// Total issues considered.
    pub issues: u32,
    /// Error-severity issues.
    pub errors: u32,
    /// Warning-severity issues.
    pub warnings: u32,
    /// Info-severity issues.
    pub infos: u32,
    /// Crops written.
    pub crops: u32,
    /// Issues skipped because of the crop cap.
    pub skipped: u32,
    /// Crop cap that was in force for this pack.
    pub max_crops: u32,
}

/// Machine-readable description of one evidence pack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceManifest {
    /// Schema identifier, always [`SCHEMA`].
    pub schema: String,
    /// Zero-based frame index.
    pub frame_index: FrameIndex,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Frame and comparison metrics.
    pub metrics: EvidenceMetrics,
    /// Relative links to pack-level artifacts.
    pub links: EvidenceLinks,
    /// Issues that received a crop, in deterministic order.
    pub crops: Vec<EvidenceCrop>,
    /// Issues that did not receive a crop.
    pub skipped: Vec<EvidenceSkipped>,
    /// Summary counts.
    pub summary: EvidenceSummary,
}

impl EvidenceManifest {
    /// Serialize to pretty-printed JSON.
    pub fn to_json_pretty(&self) -> Result<String, VerifyError> {
        serde_json::to_string_pretty(self).map_err(VerifyError::json)
    }

    /// Serialize to single-line JSON.
    pub fn to_json(&self) -> Result<String, VerifyError> {
        serde_json::to_string(self).map_err(VerifyError::json)
    }

    /// Parse a manifest and validate its schema identifier.
    pub fn from_json(text: &str) -> Result<Self, VerifyError> {
        let manifest: Self = serde_json::from_str(text).map_err(VerifyError::json)?;
        if manifest.schema != SCHEMA {
            return Err(VerifyError::invalid_argument(format!(
                "unsupported evidence schema `{}`; expected `{SCHEMA}`",
                manifest.schema
            )));
        }
        Ok(manifest)
    }
}

/// A built evidence pack: PNG bytes plus the manifest that describes them.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidencePack {
    manifest: EvidenceManifest,
    full_frame_png: Vec<u8>,
    difference_map_png: Option<Vec<u8>>,
    crop_png: Vec<Vec<u8>>,
}

impl EvidencePack {
    /// Build a pack from a rendered frame, technical issues, and an optional
    /// reference comparison.
    ///
    /// Issues are sorted deterministically before numbering. When a reference
    /// and comparison are supplied, a difference map is generated and its
    /// dimensions must match the rendered frame.
    pub fn build(
        frame: &FrameImage,
        issues: &[TechnicalIssue],
        comparison: Option<(&FrameImage, &VisualComparison)>,
        options: EvidenceOptions,
    ) -> Result<Self, VerifyError> {
        let mut ordered = issues.to_vec();
        sort_issues(&mut ordered);

        let full_frame_png = encode_png(frame)?;
        let phash = perceptual_hash(frame)?;
        let metrics = match comparison {
            Some((reference, comparison)) => {
                let difference = difference_map(frame, reference)?;
                let difference_map_png = encode_png(&difference)?;
                let metrics = EvidenceMetrics {
                    phash,
                    mean_luma: frame.mean_luma(),
                    reference_phash: Some(comparison.reference_phash),
                    phash_distance: Some(comparison.phash_distance),
                    ssim: Some(comparison.ssim),
                    windowed_ssim: Some(comparison.windowed_ssim),
                    psnr_db: comparison.psnr_db,
                    difference: Some(comparison.difference.clone()),
                };
                (Some(difference_map_png), metrics)
            }
            None => (
                None,
                EvidenceMetrics {
                    phash,
                    mean_luma: frame.mean_luma(),
                    reference_phash: None,
                    phash_distance: None,
                    ssim: None,
                    windowed_ssim: None,
                    psnr_db: None,
                    difference: None,
                },
            ),
        };
        let (difference_map_png, metrics) = metrics;

        let max_crops = options.max_crops.min(MAX_CROPS);
        let mut crops = Vec::new();
        let mut crop_png = Vec::new();
        let mut skipped = Vec::new();
        for (offset, issue) in ordered.iter().enumerate() {
            let index = count(offset);
            if count(crop_png.len()) >= max_crops {
                skipped.push(EvidenceSkipped {
                    index,
                    code: issue.code,
                    severity: issue.severity,
                    object_id: issue.object_id.clone(),
                    message: issue.message.clone(),
                    reason: EvidenceSkipReason::CropLimit,
                });
                continue;
            }
            let region = crop_region(frame.width(), frame.height(), issue.bounds, options.padding);
            let cropped = crop_frame(frame, region)?;
            let file = crop_file_name(index, issue.object_id.as_deref());
            crops.push(EvidenceCrop {
                index,
                code: issue.code,
                severity: issue.severity,
                object_id: issue.object_id.clone(),
                related_object_ids: issue.related_object_ids.clone(),
                message: issue.message.clone(),
                relative_path: file.clone(),
                file,
                bounds: region.bounds(),
                bounds_source: region.source(),
            });
            crop_png.push(encode_png(&cropped)?);
        }

        let mut errors = 0u32;
        let mut warnings = 0u32;
        let mut infos = 0u32;
        for issue in &ordered {
            match issue.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Info => infos += 1,
            }
        }
        let summary = EvidenceSummary {
            issues: count(ordered.len()),
            errors,
            warnings,
            infos,
            crops: count(crops.len()),
            skipped: count(skipped.len()),
            max_crops,
        };
        let manifest = EvidenceManifest {
            schema: SCHEMA.to_string(),
            frame_index: options.frame_index,
            width: frame.width(),
            height: frame.height(),
            metrics,
            links: EvidenceLinks {
                manifest: MANIFEST_FILE.to_string(),
                full_frame: FULL_FRAME_FILE.to_string(),
                difference_map: difference_map_png
                    .as_ref()
                    .map(|_| DIFFERENCE_MAP_FILE.to_string()),
            },
            crops,
            skipped,
            summary,
        };
        Ok(Self {
            manifest,
            full_frame_png,
            difference_map_png,
            crop_png,
        })
    }

    /// Manifest describing this pack.
    #[must_use]
    pub fn manifest(&self) -> &EvidenceManifest {
        &self.manifest
    }

    /// Full-frame PNG bytes.
    #[must_use]
    pub fn full_frame_png(&self) -> &[u8] {
        &self.full_frame_png
    }

    /// Difference map PNG bytes, when a reference was compared.
    #[must_use]
    pub fn difference_map_png(&self) -> Option<&[u8]> {
        self.difference_map_png.as_deref()
    }

    /// PNG bytes for the crop at `index`, in manifest order.
    #[must_use]
    pub fn crop_png(&self, index: usize) -> Option<&[u8]> {
        self.crop_png.get(index).map(Vec::as_slice)
    }

    /// Number of crops in this pack.
    #[must_use]
    pub fn crop_count(&self) -> usize {
        self.crop_png.len()
    }

    /// Serialize the manifest to pretty JSON.
    pub fn manifest_json(&self) -> Result<String, VerifyError> {
        self.manifest.to_json_pretty()
    }

    /// Write the manifest and every image into `directory`.
    ///
    /// Missing directories are created. Each file is written to a temporary
    /// sibling and then renamed into place; on Windows an existing target is
    /// removed first because rename cannot replace it. Every file name is
    /// validated against path traversal before use. Returns the manifest path.
    pub fn write_to(&self, directory: impl AsRef<Path>) -> Result<PathBuf, VerifyError> {
        let directory = directory.as_ref();
        ensure_directory_no_symlink(directory)?;

        let manifest_json = self.manifest.to_json_pretty()?;
        write_atomic(
            directory,
            &self.manifest.links.manifest,
            manifest_json.as_bytes(),
        )?;
        write_atomic(
            directory,
            &self.manifest.links.full_frame,
            &self.full_frame_png,
        )?;
        if let (Some(name), Some(bytes)) = (
            self.manifest.links.difference_map.as_deref(),
            self.difference_map_png.as_deref(),
        ) {
            write_atomic(directory, name, bytes)?;
        }
        for (crop, bytes) in self.manifest.crops.iter().zip(&self.crop_png) {
            write_atomic(directory, &crop.file, bytes)?;
        }
        Ok(directory.join(&self.manifest.links.manifest))
    }
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn encode_png(image: &FrameImage) -> Result<Vec<u8>, VerifyError> {
    let mut bytes = Vec::new();
    image.write_png(&mut bytes)?;
    Ok(bytes)
}

fn crop_frame(frame: &FrameImage, region: CropRegion) -> Result<FrameImage, VerifyError> {
    let mut output = FrameImage::new(region.width, region.height)?;
    for y in 0..region.height {
        for x in 0..region.width {
            if let Some(pixel) = frame.pixel(region.x.saturating_add(x), region.y.saturating_add(y))
            {
                output.set_pixel(x, y, pixel)?;
            }
        }
    }
    Ok(output)
}

/// Reduce an arbitrary object ID to a safe ASCII slug for a file name.
///
/// Only ASCII letters, digits, and underscores survive; every other run of
/// characters becomes a single hyphen. Dots are removed, so an ID can never
/// introduce `..`. Empty or fully stripped IDs become `unidentified`.
#[must_use]
pub fn sanitize_id(value: &str) -> String {
    let mut slug = String::with_capacity(value.len());
    let mut pending_dash = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            slug.push(character);
            pending_dash = false;
        } else if !pending_dash {
            slug.push('-');
            pending_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        return "unidentified".to_string();
    }
    trimmed.chars().take(MAX_SLUG_LEN).collect()
}

fn crop_file_name(index: u32, object_id: Option<&str>) -> String {
    let slug = object_id.map_or_else(|| "frame".to_string(), sanitize_id);
    format!("issue-{index}-{slug}.png")
}

/// True when `name` is a single, ordinary path component safe to join.
///
/// Rejects empty names, `.`, `..`, absolute paths, drive prefixes, path
/// separators, NUL bytes, and anything with more than one component.
#[must_use]
pub fn is_safe_file_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.contains(|character: char| matches!(character, '/' | '\\' | ':' | '\0')) {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn ensure_directory_no_symlink(directory: &Path) -> Result<(), VerifyError> {
    let mut current = PathBuf::new();
    for component in directory.components() {
        current.push(component.as_os_str());
        if matches!(component, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        loop {
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(VerifyError::invalid_argument(format!(
                        "evidence directory {} contains symlink component {}; symlinks are rejected",
                        directory.display(),
                        current.display()
                    )));
                }
                Ok(metadata) if !metadata.is_dir() => {
                    return Err(VerifyError::invalid_argument(format!(
                        "evidence path is not a directory: {}",
                        current.display()
                    )));
                }
                Ok(_) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match std::fs::create_dir(&current) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                            continue;
                        }
                        Err(error) => {
                            return Err(VerifyError::io(
                                format!("create evidence directory {}", current.display()),
                                error,
                            ))
                        }
                    }
                }
                Err(error) => {
                    return Err(VerifyError::io(
                        format!("inspect evidence directory {}", current.display()),
                        error,
                    ))
                }
            }
        }
    }
    Ok(())
}

fn write_atomic(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), VerifyError> {
    if !is_safe_file_name(name) {
        return Err(VerifyError::invalid_argument(format!(
            "unsafe evidence file name `{name}`"
        )));
    }
    let target = directory.join(name);
    let mut last_error = None;
    for _ in 0..32 {
        let counter = EVIDENCE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".{name}.tmp-{}-{counter}",
            std::process::id()
        ));
        let mut file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => {
                return Err(VerifyError::io(
                    format!("create {}", temporary.display()),
                    error,
                ))
            }
        };
        let written = (|| -> std::io::Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            file.seek(SeekFrom::Start(0))?;
            let mut readback = Vec::with_capacity(bytes.len());
            file.read_to_end(&mut readback)?;
            if readback.as_slice() != bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "temporary evidence file readback did not match written bytes",
                ));
            }
            drop(file);
            std::fs::rename(&temporary, &target)
        })();
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(VerifyError::io(
                format!("write {}", temporary.display()),
                error,
            ));
        }
        return Ok(());
    }
    Err(VerifyError::io(
        format!("create {}", target.display()),
        last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| "temporary file name collision".to_string()),
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        crop_region, is_safe_file_name, sanitize_id, CropBoundsSource, EvidenceBounds,
        EvidenceManifest, EvidenceOptions, EvidencePack, MAX_CROPS, SCHEMA,
    };
    use crate::checks::{IssueCode, Severity, TechnicalIssue};
    use crate::frame::test_support::ramp;
    use crate::frame::FrameImage;
    use crate::metrics::compare;
    use ninocut_core::Rect;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("ninocut-evidence-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        directory
    }

    fn issue(code: IssueCode, object_id: Option<&str>, bounds: Option<Rect>) -> TechnicalIssue {
        let mut issue = TechnicalIssue::new(code, Severity::Error, format!("{code:?} test"));
        if let Some(object_id) = object_id {
            issue = issue.with_object(object_id);
        }
        match bounds {
            Some(bounds) => issue.with_bounds(bounds),
            None => issue,
        }
    }

    #[test]
    fn crop_regions_clamp_to_the_frame() {
        let region = crop_region(32, 32, Some(Rect::new(-10.0, -10.0, 20.0, 20.0)), 8);
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (0, 0, 18, 18)
        );
        assert!(!region.fallback);
        assert_eq!(region.source(), CropBoundsSource::IssueBounds);

        let region = crop_region(32, 32, Some(Rect::new(20.0, 20.0, 40.0, 40.0)), 8);
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (12, 12, 20, 20)
        );
        assert!(!region.fallback);

        let region = crop_region(32, 32, Some(Rect::new(20.0, 20.0, -10.0, -10.0)), 0);
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (10, 10, 10, 10)
        );
        assert!(!region.fallback);
    }

    #[test]
    fn unusable_bounds_fall_back_to_the_whole_frame() {
        for bounds in [
            None,
            Some(Rect::new(10.0, 10.0, 0.0, 0.0)),
            Some(Rect::new(5000.0, 5000.0, 10.0, 10.0)),
            Some(Rect::new(-500.0, -500.0, 10.0, 10.0)),
            Some(Rect::new(f32::NAN, 0.0, 10.0, 10.0)),
            Some(Rect::new(f32::INFINITY, 0.0, 10.0, 10.0)),
        ] {
            let region = crop_region(32, 32, bounds, 8);
            assert_eq!(
                (region.x, region.y, region.width, region.height),
                (0, 0, 32, 32)
            );
            assert!(region.fallback);
            assert_eq!(region.source(), CropBoundsSource::FullFrameFallback);
        }
    }

    #[test]
    fn pack_contains_crops_fallback_and_metrics() {
        let frame = ramp(32, 32);
        let issues = vec![
            issue(
                IssueCode::OutOfBounds,
                Some("hero/title"),
                Some(Rect::new(-10.0, -10.0, 20.0, 20.0)),
            ),
            issue(IssueCode::Layout, Some("no-bounds"), None),
        ];
        let pack = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        let manifest = pack.manifest();
        assert_eq!(manifest.schema, SCHEMA);
        assert_eq!(manifest.frame_index, 0);
        assert_eq!(manifest.width, 32);
        assert_eq!(manifest.height, 32);
        assert_eq!(manifest.crops.len(), 2);
        assert_eq!(pack.crop_count(), 2);
        assert!(manifest.skipped.is_empty());

        assert_eq!(manifest.crops[0].file, "issue-0-hero-title.png");
        assert_eq!(manifest.crops[0].object_id.as_deref(), Some("hero/title"));
        assert_eq!(manifest.crops[0].code, IssueCode::OutOfBounds);
        assert_eq!(manifest.crops[0].severity, Severity::Error);
        assert_eq!(
            manifest.crops[0].bounds,
            EvidenceBounds {
                x: 0,
                y: 0,
                width: 18,
                height: 18
            }
        );
        assert_eq!(
            manifest.crops[0].bounds_source,
            CropBoundsSource::IssueBounds
        );

        assert_eq!(manifest.crops[1].file, "issue-1-no-bounds.png");
        assert_eq!(
            manifest.crops[1].bounds_source,
            CropBoundsSource::FullFrameFallback
        );
        assert_eq!(
            manifest.crops[1].bounds,
            EvidenceBounds {
                x: 0,
                y: 0,
                width: 32,
                height: 32
            }
        );

        assert_eq!(manifest.summary.issues, 2);
        assert_eq!(manifest.summary.errors, 2);
        assert_eq!(manifest.summary.crops, 2);
        assert_eq!(manifest.summary.skipped, 0);
        assert_eq!(manifest.summary.max_crops, MAX_CROPS);

        let first = FrameImage::from_png_bytes(pack.crop_png(0).unwrap()).unwrap();
        assert_eq!((first.width(), first.height()), (18, 18));
        let second = FrameImage::from_png_bytes(pack.crop_png(1).unwrap()).unwrap();
        assert_eq!((second.width(), second.height()), (32, 32));
        let full = FrameImage::from_png_bytes(pack.full_frame_png()).unwrap();
        assert_eq!((full.width(), full.height()), (32, 32));
        assert!(pack.difference_map_png().is_none());
    }

    #[test]
    fn comparison_produces_a_difference_map() {
        let frame = ramp(16, 16);
        let reference = ramp(16, 16);
        let comparison = compare(&frame, &reference).unwrap();
        let pack = EvidencePack::build(
            &frame,
            &[],
            Some((&reference, &comparison)),
            EvidenceOptions::default(),
        )
        .unwrap();
        assert!(pack.difference_map_png().is_some());
        assert_eq!(
            pack.manifest().links.difference_map.as_deref(),
            Some("difference.png")
        );
        assert_eq!(pack.manifest().metrics.ssim, Some(1.0));
        let difference =
            FrameImage::from_png_bytes(pack.difference_map_png().unwrap()).unwrap();
        assert_eq!((difference.width(), difference.height()), (16, 16));

        let mismatched = ramp(8, 8);
        assert!(EvidencePack::build(
            &frame,
            &[],
            Some((&mismatched, &comparison)),
            EvidenceOptions::default()
        )
        .is_err());
    }

    #[test]
    fn crop_cap_reports_skipped_issues() {
        let frame = ramp(16, 16);
        let issues: Vec<_> = (0..70)
            .map(|index| {
                issue(
                    IssueCode::Overlap,
                    Some(&format!("object-{index}")),
                    Some(Rect::new(1.0, 1.0, 4.0, 4.0)),
                )
            })
            .collect();
        let pack = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        let manifest = pack.manifest();
        assert_eq!(manifest.crops.len(), MAX_CROPS as usize);
        assert_eq!(manifest.skipped.len(), 70 - MAX_CROPS as usize);
        assert_eq!(manifest.summary.issues, 70);
        assert_eq!(manifest.summary.crops, MAX_CROPS);
        assert_eq!(manifest.summary.skipped, 6);
        assert_eq!(manifest.skipped[0].reason.as_str(), "crop_limit");
        assert_eq!(manifest.skipped[0].index, MAX_CROPS);
        assert!(pack.crop_count() <= MAX_CROPS as usize);
    }

    #[test]
    fn names_are_deterministic_and_sanitized() {
        let frame = ramp(8, 8);
        let issues = vec![
            issue(
                IssueCode::Overlap,
                Some("../../etc/passwd"),
                Some(Rect::new(0.0, 0.0, 4.0, 4.0)),
            ),
            issue(IssueCode::Layout, None, None),
        ];
        let first = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        let second = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        assert_eq!(first.manifest(), second.manifest());
        assert_eq!(first.crop_png(0), second.crop_png(0));
        assert_eq!(sanitize_id("hero/title"), "hero-title");
        assert_eq!(sanitize_id(".."), "unidentified");
        assert!(!sanitize_id("../../etc/passwd").contains(".."));
        assert!(!sanitize_id("../../etc/passwd").contains('/'));
        assert_eq!(first.manifest().crops[0].file, "issue-0-frame.png");
        assert_eq!(first.manifest().crops[1].file, "issue-1-etc-passwd.png");
        assert!(first
            .manifest()
            .crops
            .iter()
            .all(|crop| is_safe_file_name(&crop.file)));
    }

    #[test]
    fn traversal_names_are_rejected() {
        for name in [
            "",
            ".",
            "..",
            "../evil.png",
            "nested/evil.png",
            "nested\\evil.png",
            "C:\\evil.png",
            "C:evil.png",
        ] {
            assert!(!is_safe_file_name(name), "accepted unsafe name {name:?}");
        }
        for name in ["frame.png", "issue-0-hero-title.png", "evidence.json"] {
            assert!(is_safe_file_name(name), "rejected safe name {name:?}");
        }
    }

    #[test]
    fn manifests_round_trip_through_json() {
        let frame = ramp(16, 16);
        let issues = vec![issue(
            IssueCode::MissingAsset,
            Some("asset"),
            Some(Rect::new(2.0, 2.0, 6.0, 6.0)),
        )];
        let pack = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        let json = pack.manifest_json().unwrap();
        assert!(json.contains("\"schema\": \"ninocut.evidence/v1\""));
        let parsed = EvidenceManifest::from_json(&json).unwrap();
        assert_eq!(&parsed, pack.manifest());
        assert!(EvidenceManifest::from_json(
            &json.replace("ninocut.evidence/v1", "ninocut.evidence/v2")
        )
        .is_err());
    }

    #[test]
    fn packs_are_written_atomically_and_decode() {
        let frame = ramp(16, 16);
        let issues = vec![issue(
            IssueCode::OutOfBounds,
            Some("outside"),
            Some(Rect::new(100.0, 100.0, 4.0, 4.0)),
        )];
        let pack = EvidencePack::build(&frame, &issues, None, EvidenceOptions::default()).unwrap();
        let directory = temp_dir("write");
        let manifest_path = pack.write_to(&directory).unwrap();
        assert!(manifest_path.is_file());
        assert_eq!(manifest_path, directory.join("evidence.json"));
        assert!(directory.join("frame.png").is_file());

        let crop_path = directory.join(&pack.manifest().crops[0].file);
        assert!(crop_path.is_file());
        let decoded = FrameImage::load_png(&crop_path).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (16, 16));

        let leftovers: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files remained");

        let parsed =
            EvidenceManifest::from_json(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
        assert_eq!(&parsed, pack.manifest());

        pack.write_to(&directory).unwrap();
        assert!(manifest_path.is_file());
        let _ = std::fs::remove_dir_all(&directory);
    }
}