//! Font discovery and loading.
//!
//! # Font bundling contract
//!
//! A released NinoCut installation is self-contained and offline. The
//! installer places redistributable font files (OFL, Apache-2.0, or another
//! license that allows redistribution) under `<install>\fonts\`, records each
//! file in the installation manifest, and copies the matching license texts to
//! `<install>\licenses\fonts\`. The engine starts with
//! [`FontBook::empty`], calls [`FontBook::load_dir`] on that directory once at
//! startup, and maps generic families with [`FontBook::set_generic_family`]
//! (for example `sans-serif` -> `"Inter"`). No system font is required in the
//! finished installation, and uninstall removes only manifest-listed files.
//!
//! [`FontBook::new_system`] is the development and reference-render path. It
//! discovers the fonts installed on the machine. That is convenient for tests
//! and previews, but it is not a stable rendering input because every machine
//! has a different font set. Production renders should pin bundled fonts.
//!
//! The crate never downloads fonts and never reads the wall clock or a random
//! source while loading or selecting fonts.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use cosmic_text::{fontdb, FontSystem};
use serde::Serialize;

use crate::style::{FontStyle, FontWeight};
use crate::{TextError, TextResult};

/// A CSS generic family that can be mapped to a bundled font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenericFamily {
    /// `serif`
    Serif,
    /// `sans-serif`
    SansSerif,
    /// `monospace`
    Monospace,
    /// `cursive`
    Cursive,
    /// `fantasy`
    Fantasy,
}

impl GenericFamily {
    /// Parse a CSS generic family name. Returns `None` for a named family.
    ///
    /// The comparison is ASCII case-insensitive, and an empty string selects
    /// `sans-serif` just like [`crate::TextStyle::family`].
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "sans-serif" | "sans serif" | "system-ui" => Some(Self::SansSerif),
            "serif" => Some(Self::Serif),
            "monospace" | "mono" => Some(Self::Monospace),
            "cursive" => Some(Self::Cursive),
            "fantasy" => Some(Self::Fantasy),
            _ => None,
        }
    }

    /// The canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Serif => "serif",
            Self::SansSerif => "sans-serif",
            Self::Monospace => "monospace",
            Self::Cursive => "cursive",
            Self::Fantasy => "fantasy",
        }
    }
}

/// Style metadata for one face known to a [`FontBook`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FontFaceInfo {
    /// Primary family name of the face.
    pub family: String,
    /// Slant style reported by the font metadata.
    pub style: FontStyle,
    /// CSS numeric weight reported by the font metadata.
    pub weight: FontWeight,
    /// PostScript name of the face.
    pub post_script_name: String,
    /// Whether the face is monospaced.
    pub monospaced: bool,
}

/// Faces loaded from one font source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadedFaces {
    /// Number of OpenType faces loaded (a collection can contain several).
    pub faces: usize,
    /// Unique family names contributed by the loaded faces, sorted.
    pub families: Vec<String>,
}

/// Result of loading every font file in a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FontLoadReport {
    /// Number of font files that were loaded.
    pub files: usize,
    /// Number of OpenType faces loaded across those files.
    pub faces: usize,
    /// Unique family names across all loaded files, sorted.
    pub families: Vec<String>,
}

/// The fonts available to a [`crate::TextRenderer`].
///
/// The book owns the font database and the fallback configuration used by
/// shaping. Create it once per process and share the renderer.
#[derive(Debug)]
pub struct FontBook {
    system: FontSystem,
}

impl FontBook {
    /// Create a book backed by the fonts installed on this machine.
    ///
    /// This is the development and reference-render fallback. It performs no
    /// network access. Generic families are mapped to the first available
    /// candidate (on Windows usually `Segoe UI`, `Times New Roman`, and
    /// `Consolas`) so development layouts do not depend on the default fontdb
    /// names, which are not installed everywhere.
    #[must_use]
    pub fn new_system() -> Self {
        let mut book = Self {
            system: FontSystem::new(),
        };
        book.configure_system_generics();
        book
    }

    /// Create an empty book for bundled fonts.
    ///
    /// Load fonts with [`Self::load_bytes`], [`Self::load_file`], or
    /// [`Self::load_dir`], then map generic families with
    /// [`Self::set_generic_family`].
    ///
    /// Unlike `FontSystem::new_with_fonts`, this does not discover system
    /// fonts. A bundled-only book therefore cannot accidentally fall back to
    /// fonts outside the installation. The locale is fixed to `en-US` so the
    /// fallback lists do not depend on the machine's locale.
    #[must_use]
    pub fn empty() -> Self {
        let database = fontdb::Database::new();
        Self {
            system: FontSystem::new_with_locale_and_db("en-US".to_string(), database),
        }
    }

    /// Number of OpenType faces currently known to the book.
    #[must_use]
    pub fn face_count(&self) -> usize {
        self.system.db().faces().count()
    }

    /// Whether any font faces are available.
    #[must_use]
    pub fn has_fonts(&self) -> bool {
        self.face_count() > 0
    }

    /// Whether a named or generic family can be resolved by the database.
    ///
    /// Generic families resolve when at least one face is present. Named
    /// families are matched case-insensitively against every localized family
    /// name in the database.
    #[must_use]
    pub fn has_family(&self, family: &str) -> bool {
        let family = family.trim();
        if GenericFamily::parse(family).is_some() {
            return self.has_fonts();
        }
        self.resolved_family_name(family).is_some()
    }

    /// All family names in the book, de-duplicated and sorted.
    ///
    /// The order is lexicographic, never insertion or hash order, so callers
    /// can emit deterministic reports and diagnostics.
    #[must_use]
    pub fn families(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for face in self.system.db().faces() {
            for (name, _) in &face.families {
                names.insert(name.clone());
            }
        }
        names.into_iter().collect()
    }

    /// Style metadata for every face in the book, deterministically sorted.
    ///
    /// Faces are sorted by family, style, weight, PostScript name, and
    /// monospaced flag so CLI reports and diagnostics never depend on database
    /// insertion or hash order.
    #[must_use]
    pub fn faces(&self) -> Vec<FontFaceInfo> {
        let mut faces: Vec<FontFaceInfo> = self
            .system
            .db()
            .faces()
            .map(|face| FontFaceInfo {
                family: face
                    .families
                    .first()
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| face.post_script_name.clone()),
                style: match face.style {
                    fontdb::Style::Normal => FontStyle::Normal,
                    fontdb::Style::Italic => FontStyle::Italic,
                    fontdb::Style::Oblique => FontStyle::Oblique,
                },
                weight: FontWeight::new(face.weight.0),
                post_script_name: face.post_script_name.clone(),
                monospaced: face.monospaced,
            })
            .collect();
        faces.sort_by(|left, right| {
            (
                left.family.to_ascii_lowercase(),
                left.family.as_str(),
                left.style.as_str(),
                left.weight.0,
                left.post_script_name.as_str(),
                left.monospaced,
            )
                .cmp(&(
                    right.family.to_ascii_lowercase(),
                    right.family.as_str(),
                    right.style.as_str(),
                    right.weight.0,
                    right.post_script_name.as_str(),
                    right.monospaced,
                ))
        });
        faces
    }

    fn resolved_family_name(&self, family: &str) -> Option<String> {
        self.system
            .db()
            .faces()
            .flat_map(|face| face.families.iter())
            .find(|(name, _)| name.eq_ignore_ascii_case(family))
            .map(|(name, _)| name.clone())
    }

    /// Load font bytes, such as a bundled `.ttf`, `.otf`, `.ttc`, or `.otc`.
    ///
    /// `label` identifies the source in errors and diagnostics. The bytes are
    /// copied into the font database; the caller can drop its buffer.
    pub fn load_bytes(&mut self, label: &str, data: Vec<u8>) -> TextResult<LoadedFaces> {
        let source = fontdb::Source::Binary(Arc::new(data));
        let ids = self.system.db_mut().load_font_source(source);
        if ids.is_empty() {
            return Err(TextError::invalid_font(
                label,
                "no OpenType face could be parsed",
            ));
        }
        let mut families = BTreeSet::new();
        for id in &ids {
            if let Some(face) = self.system.db().face(*id) {
                for (name, _) in &face.families {
                    families.insert(name.clone());
                }
            }
        }
        Ok(LoadedFaces {
            faces: ids.len(),
            families: families.into_iter().collect(),
        })
    }

    /// Read and load one font file.
    pub fn load_file(&mut self, path: &Path) -> TextResult<LoadedFaces> {
        let data = std::fs::read(path).map_err(|error| {
            TextError::io(format!("reading font file {}", path.display()), error)
        })?;
        let label = path.display().to_string();
        self.load_bytes(&label, data)
    }

    /// Load every font file in a directory in deterministic file-name order.
    ///
    /// Supported extensions are `ttf`, `otf`, `ttc`, and `otc`
    /// (case-insensitive). The first invalid font aborts the load with a typed
    /// error so a broken installation is never silently rendered with a partial
    /// font set.
    pub fn load_dir(&mut self, directory: &Path) -> TextResult<FontLoadReport> {
        let entries = std::fs::read_dir(directory).map_err(|error| {
            TextError::io(
                format!("reading font directory {}", directory.display()),
                error,
            )
        })?;
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| {
                TextError::io(
                    format!("reading font directory {}", directory.display()),
                    error,
                )
            })?;
            let path = entry.path();
            if path.is_file() && is_font_file(&path) {
                paths.push(path);
            }
        }
        paths.sort();

        let mut files = 0usize;
        let mut faces = 0usize;
        let mut families = BTreeSet::new();
        for path in paths {
            let loaded = self.load_file(&path)?;
            files += 1;
            faces += loaded.faces;
            families.extend(loaded.families);
        }
        Ok(FontLoadReport {
            files,
            faces,
            families: families.into_iter().collect(),
        })
    }

    /// Map a CSS generic family to a concrete family name.
    ///
    /// Returns whether the named family is currently present. The mapping is
    /// installed even when it is absent, so a later [`Self::load_file`] can
    /// satisfy it before the first layout.
    pub fn set_generic_family(&mut self, generic: GenericFamily, family: &str) -> bool {
        let family = family.trim();
        let resolved = self.resolved_family_name(family);
        let present = resolved.is_some();
        let target = resolved.unwrap_or_else(|| family.to_string());
        let database = self.system.db_mut();
        match generic {
            GenericFamily::Serif => database.set_serif_family(target),
            GenericFamily::SansSerif => database.set_sans_serif_family(target),
            GenericFamily::Monospace => database.set_monospace_family(target),
            GenericFamily::Cursive => database.set_cursive_family(target),
            GenericFamily::Fantasy => database.set_fantasy_family(target),
        }
        present
    }

    /// Mutable access to the underlying font system for advanced integrations.
    pub(crate) fn system_mut(&mut self) -> &mut FontSystem {
        &mut self.system
    }

    fn configure_system_generics(&mut self) {
        if !self.has_fonts() {
            return;
        }
        if let Some(family) = self.first_available(&[
            "Segoe UI",
            "Open Sans",
            "Noto Sans",
            "DejaVu Sans",
            "Arial",
            "Liberation Sans",
        ]) {
            self.system.db_mut().set_sans_serif_family(family);
        }
        if let Some(family) = self.first_available(&[
            "Times New Roman",
            "Georgia",
            "Noto Serif",
            "DejaVu Serif",
            "Liberation Serif",
        ]) {
            self.system.db_mut().set_serif_family(family);
        }
        if let Some(family) = self.first_available(&[
            "Consolas",
            "Cascadia Mono",
            "Courier New",
            "Noto Sans Mono",
            "DejaVu Sans Mono",
            "Liberation Mono",
        ]) {
            self.system.db_mut().set_monospace_family(family);
        }
    }

    fn first_available(&self, candidates: &[&str]) -> Option<String> {
        candidates
            .iter()
            .find(|candidate| self.has_family(candidate))
            .map(|candidate| (*candidate).to_string())
    }
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ttf")
                || extension.eq_ignore_ascii_case("otf")
                || extension.eq_ignore_ascii_case("ttc")
                || extension.eq_ignore_ascii_case("otc")
        })
}
