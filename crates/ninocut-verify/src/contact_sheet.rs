//! Contact sheets: grids of scaled frames with machine-readable metadata.

use serde::{Deserialize, Serialize};

use ninocut_core::FrameIndex;

use crate::error::VerifyError;
use crate::frame::{FrameImage, FrameMetadata};

/// Schema identifier for contact-sheet manifests.
pub const SCHEMA: &str = "ninocut.contactsheet/v1";

/// How frames are resampled into cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RescaleMode {
    /// Fast nearest-neighbor sampling.
    Nearest,
    /// Smoother bilinear sampling.
    #[default]
    Bilinear,
}

/// Grid geometry and colors.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ContactSheetSpec {
    /// Number of cells per row.
    pub columns: u32,
    /// Cell width in pixels.
    pub cell_width: u32,
    /// Cell height in pixels.
    pub cell_height: u32,
    /// Spacing between cells and around the border.
    pub gutter: u32,
    /// Canvas background color.
    pub background: [u8; 4],
    /// Cell background color.
    pub cell_background: [u8; 4],
    /// Resampling mode.
    pub rescale: RescaleMode,
}

impl Default for ContactSheetSpec {
    fn default() -> Self {
        Self {
            columns: 4,
            cell_width: 320,
            cell_height: 180,
            gutter: 8,
            background: [24, 24, 24, 255],
            cell_background: [0, 0, 0, 255],
            rescale: RescaleMode::Bilinear,
        }
    }
}

impl ContactSheetSpec {
    fn validate(&self) -> Result<(), VerifyError> {
        if self.columns == 0 {
            return Err(VerifyError::invalid_argument(
                "contact sheet needs at least one column",
            ));
        }
        if self.cell_width == 0 || self.cell_height == 0 {
            return Err(VerifyError::invalid_argument(
                "contact sheet cells must be at least one pixel",
            ));
        }
        Ok(())
    }
}

/// Cell coordinates of one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellPosition {
    /// Zero-based column.
    pub column: u32,
    /// Zero-based row.
    pub row: u32,
    /// Left edge of the cell in canvas pixels.
    pub x: u32,
    /// Top edge of the cell in canvas pixels.
    pub y: u32,
}

/// One frame placed on a contact sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactSheetEntry {
    /// Cell geometry.
    pub cell: CellPosition,
    /// Frame label, typically a file name or frame number.
    pub label: String,
    /// Metadata of the original frame.
    pub frame: FrameMetadata,
}

/// Built contact sheet and the manifest describing it.
#[derive(Debug, Clone, PartialEq)]
pub struct ContactSheet {
    /// Grid geometry used for the build.
    pub spec: ContactSheetSpec,
    /// Canvas image.
    pub image: FrameImage,
    /// Entries in insertion order.
    pub entries: Vec<ContactSheetEntry>,
}

impl ContactSheet {
    /// Width of the canvas in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.image.width()
    }

    /// Height of the canvas in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.image.height()
    }

    /// Save the canvas as a PNG.
    pub fn save_png(&self, path: impl AsRef<std::path::Path>) -> Result<(), VerifyError> {
        self.image.save_png(path)
    }

    /// Machine-readable manifest (schema, geometry, entries) without pixels.
    pub fn to_json(&self) -> Result<String, VerifyError> {
        let manifest = ContactSheetManifest {
            schema: SCHEMA.to_string(),
            width: self.image.width(),
            height: self.image.height(),
            spec: self.spec,
            entries: self.entries.clone(),
        };
        serde_json::to_string(&manifest).map_err(VerifyError::json)
    }
}

/// Serializable contact-sheet description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactSheetManifest {
    /// Schema identifier, always [`SCHEMA`].
    pub schema: String,
    /// Canvas width.
    pub width: u32,
    /// Canvas height.
    pub height: u32,
    /// Grid geometry.
    pub spec: ContactSheetSpec,
    /// Placed frames.
    pub entries: Vec<ContactSheetEntry>,
}

/// Incremental contact-sheet builder. Frames are scaled on insertion, so the
/// builder never retains full-resolution source frames.
#[derive(Debug, Clone)]
pub struct ContactSheetBuilder {
    spec: ContactSheetSpec,
    cells: Vec<ScaledCell>,
    entries: Vec<ContactSheetEntry>,
}

#[derive(Debug, Clone)]
struct ScaledCell {
    image: FrameImage,
    x: u32,
    y: u32,
}

impl ContactSheetBuilder {
    /// Validate geometry and create an empty builder.
    pub fn new(spec: ContactSheetSpec) -> Result<Self, VerifyError> {
        spec.validate()?;
        Ok(Self {
            spec,
            cells: Vec::new(),
            entries: Vec::new(),
        })
    }

    /// Grid geometry.
    #[must_use]
    pub fn spec(&self) -> ContactSheetSpec {
        self.spec
    }

    /// Number of frames added so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no frame has been added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Add a frame and compute its cell position, metadata, and scaled pixels.
    pub fn push(
        &mut self,
        frame: &FrameImage,
        frame_index: FrameIndex,
        label: impl Into<String>,
    ) -> Result<&ContactSheetEntry, VerifyError> {
        let index = u32::try_from(self.entries.len())
            .map_err(|_| VerifyError::invalid_argument("too many contact-sheet frames"))?;
        let column = index % self.spec.columns;
        let row = index / self.spec.columns;
        let x = self
            .spec
            .gutter
            .checked_add(
                column
                    .checked_mul(self.spec.cell_width + self.spec.gutter)
                    .ok_or_else(|| {
                        VerifyError::invalid_argument("contact-sheet width overflows")
                    })?,
            )
            .ok_or_else(|| VerifyError::invalid_argument("contact-sheet width overflows"))?;
        let y = self
            .spec
            .gutter
            .checked_add(
                row
                    .checked_mul(self.spec.cell_height + self.spec.gutter)
                    .ok_or_else(|| VerifyError::invalid_argument("contact-sheet height overflows"))?,
            )
            .ok_or_else(|| VerifyError::invalid_argument("contact-sheet height overflows"))?;

        let (target_width, target_height) = fit_inside(
            frame.width(),
            frame.height(),
            self.spec.cell_width,
            self.spec.cell_height,
        );
        let scaled = match self.spec.rescale {
            RescaleMode::Nearest => frame.resized_nearest(target_width, target_height)?,
            RescaleMode::Bilinear => frame.resized_bilinear(target_width, target_height)?,
        };
        let cell_x = x + (self.spec.cell_width - target_width) / 2;
        let cell_y = y + (self.spec.cell_height - target_height) / 2;

        self.cells.push(ScaledCell {
            image: scaled,
            x: cell_x,
            y: cell_y,
        });
        self.entries.push(ContactSheetEntry {
            cell: CellPosition {
                column,
                row,
                x,
                y,
            },
            label: label.into(),
            frame: frame.metadata(frame_index)?,
        });
        self.entries
            .last()
            .ok_or_else(|| VerifyError::invalid_argument("entry disappeared"))
    }

    /// Compose the canvas. Requires at least one frame.
    pub fn build(self) -> Result<ContactSheet, VerifyError> {
        if self.entries.is_empty() {
            return Err(VerifyError::invalid_argument(
                "contact sheet needs at least one frame",
            ));
        }
        let count = u32::try_from(self.entries.len())
            .map_err(|_| VerifyError::invalid_argument("too many contact-sheet frames"))?;
        let rows = count.div_ceil(self.spec.columns);
        let width = self
            .spec
            .columns
            .checked_mul(self.spec.cell_width)
            .and_then(|value| {
                value.checked_add(self.spec.gutter * (self.spec.columns + 1))
            })
            .ok_or_else(|| VerifyError::invalid_argument("contact-sheet width overflows"))?;
        let height = rows
            .checked_mul(self.spec.cell_height)
            .and_then(|value| value.checked_add(self.spec.gutter * (rows + 1)))
            .ok_or_else(|| VerifyError::invalid_argument("contact-sheet height overflows"))?;

        let mut canvas = FrameImage::filled(width, height, self.spec.background)?;
        for entry in &self.entries {
            let cell = FrameImage::filled(
                self.spec.cell_width,
                self.spec.cell_height,
                self.spec.cell_background,
            )?;
            canvas.blit(&cell, i64::from(entry.cell.x), i64::from(entry.cell.y));
        }
        for cell in &self.cells {
            canvas.blit(&cell.image, i64::from(cell.x), i64::from(cell.y));
        }
        Ok(ContactSheet {
            spec: self.spec,
            image: canvas,
            entries: self.entries,
        })
    }
}

fn fit_inside(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let scale = (f64::from(max_width) / f64::from(width))
        .min(f64::from(max_height) / f64::from(height));
    let width = (f64::from(width) * scale).round().max(1.0) as u32;
    let height = (f64::from(height) * scale).round().max(1.0) as u32;
    (width.min(max_width), height.min(max_height))
}

#[cfg(test)]
mod tests {
    use super::{ContactSheetBuilder, ContactSheetSpec, RescaleMode, SCHEMA};
    use crate::frame::test_support::{checkerboard, ramp};

    fn spec() -> ContactSheetSpec {
        ContactSheetSpec {
            columns: 2,
            cell_width: 40,
            cell_height: 30,
            gutter: 5,
            background: [10, 10, 10, 255],
            cell_background: [0, 0, 0, 255],
            rescale: RescaleMode::Bilinear,
        }
    }

    #[test]
    fn grid_dimensions_and_cells_are_computed() {
        let mut builder = ContactSheetBuilder::new(spec()).unwrap();
        for index in 0..5 {
            builder
                .push(&ramp(80, 60), index, format!("frame-{index}"))
                .unwrap();
        }
        assert_eq!(builder.len(), 5);
        let sheet = builder.build().unwrap();
        assert_eq!(sheet.width(), 2 * 40 + 3 * 5);
        assert_eq!(sheet.height(), 3 * 30 + 4 * 5);
        assert_eq!(sheet.entries[0].cell.column, 0);
        assert_eq!(sheet.entries[0].cell.row, 0);
        assert_eq!(sheet.entries[0].cell.x, 5);
        assert_eq!(sheet.entries[0].cell.y, 5);
        assert_eq!(sheet.entries[1].cell.column, 1);
        assert_eq!(sheet.entries[2].cell.row, 1);
        assert_eq!(sheet.entries[3].cell.x, 5 + 40 + 5);
        assert_eq!(sheet.entries[4].cell.column, 0);
        assert_eq!(sheet.entries[4].cell.row, 2);
        assert_eq!(sheet.entries[0].frame.frame_index, 0);
        assert_eq!(sheet.entries[4].label, "frame-4");
    }

    #[test]
    fn frames_are_letterboxed_inside_cells() {
        let mut builder = ContactSheetBuilder::new(spec()).unwrap();
        builder.push(&checkerboard(80, 80, 4), 0, "square").unwrap();
        let sheet = builder.build().unwrap();
        let entry = &sheet.entries[0];
        let cell_center = (
            entry.cell.x + sheet.spec.cell_width / 2,
            entry.cell.y + sheet.spec.cell_height / 2,
        );
        assert!(sheet.image.pixel(cell_center.0, cell_center.1).is_some());
        let corner = sheet.image.pixel(entry.cell.x, entry.cell.y).unwrap();
        assert_eq!(corner, sheet.spec.cell_background);
    }

    #[test]
    fn manifest_is_machine_readable_and_schema_tagged() {
        let mut builder = ContactSheetBuilder::new(spec()).unwrap();
        builder.push(&ramp(16, 16), 7, "a").unwrap();
        let sheet = builder.build().unwrap();
        let json = sheet.to_json().unwrap();
        assert!(json.starts_with("{\"schema\":\"ninocut.contactsheet/v1\""));
        let manifest: super::ContactSheetManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(manifest.schema, SCHEMA);
        assert_eq!(manifest.width, sheet.width());
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0].frame.frame_index, 7);
    }

    #[test]
    fn empty_sheets_are_rejected() {
        let builder = ContactSheetBuilder::new(spec()).unwrap();
        assert!(builder.is_empty());
        assert!(builder.build().is_err());
        let mut invalid = spec();
        invalid.columns = 0;
        assert!(ContactSheetBuilder::new(invalid).is_err());
    }

    #[test]
    fn contact_sheet_saves_and_reloads_as_png() {
        let mut builder = ContactSheetBuilder::new(spec()).unwrap();
        builder.push(&ramp(20, 20), 0, "a").unwrap();
        builder.push(&checkerboard(20, 20, 4), 1, "b").unwrap();
        let sheet = builder.build().unwrap();
        let path = std::env::temp_dir().join(format!(
            "ninocut-contact-sheet-{}.png",
            std::process::id()
        ));
        sheet.save_png(&path).unwrap();
        let reloaded = crate::frame::FrameImage::load_png(&path).unwrap();
        assert_eq!(reloaded, sheet.image);
        std::fs::remove_file(&path).ok();
    }
}