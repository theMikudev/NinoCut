//! Shaping, line breaking, measurement, and diagnostics.
//!
//! The internal [`shape`] function drives `cosmic-text`, then freezes the
//! result into owned geometry and positioned glyphs so rendering and
//! measurement always see exactly the same layout. No wall clock, random
//! source, or pointer address influences the result.

use cosmic_text::{
    Align, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, Style as CosmicStyle,
    Weight, Wrap,
};
use ninocut_core::Rect;
use serde::Serialize;

use crate::family::{
    effective_style, effective_weight, parse_family_list, parse_family_suffixes,
};
use crate::font::GenericFamily;
use crate::style::{FontStyle, FontWeight, TextAlign, TextStyle};
use crate::TextResult;

/// A diagnostic produced while shaping text.
///
/// Warnings are stable, serializable, and ordered: missing-font warnings come
/// first, then missing glyphs in reading order, then truncation, then canvas
/// clipping when a canvas height is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TextWarning {
    /// The requested family is not in the font book, so fallback fonts were
    /// used. `fallback` names the first family that actually produced a glyph,
    /// when one exists.
    MissingFont {
        /// The requested family as written in the style (the first entry of a
        /// fallback list).
        family: String,
        /// The first family that shaped a glyph, if any.
        fallback: Option<String>,
    },
    /// A character had no glyph in the requested font or any fallback font, so
    /// the font's `.notdef` glyph was used.
    MissingGlyph {
        /// The character as a UTF-8 string (safe for JSON).
        character: String,
        /// The Unicode scalar value.
        codepoint: u32,
        /// Zero-based paragraph index (a paragraph is separated by a newline).
        paragraph: usize,
        /// The effective font family selected for shaping.
        family: String,
    },
    /// The text produced more lines than `max_lines`; only the first
    /// `max_lines` lines are present in the layout.
    Truncated {
        /// Number of laid-out lines that were dropped.
        hidden_lines: usize,
    },
    /// Laid-out lines extend outside the render canvas (for example a fixed
    /// text box that is too small). `hidden_lines` counts lines that are not
    /// fully contained vertically in the canvas.
    Clipped {
        /// Number of lines that extend outside the canvas height.
        hidden_lines: usize,
    },
}

/// Geometry of one laid-out line.
///
/// `x` and `width` describe the line's advance box in the layout coordinate
/// system. `x` is relative to the layout box (`style.max_width` when set),
/// which can be wider than [`TextLayout::width`]. `y` is the top of the line
/// box, and `baseline` is the absolute baseline offset from the top of the
/// whole layout.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineBox {
    /// Zero-based paragraph index (paragraphs are separated by newlines).
    pub paragraph: usize,
    /// Left edge of the line's advance box.
    pub x: f32,
    /// Top edge of the line box.
    pub y: f32,
    /// Advance width of the line, including letter spacing.
    pub width: f32,
    /// Height allocated to the line (the configured line height).
    pub height: f32,
    /// Absolute baseline offset from the top of the layout.
    pub baseline: f32,
    /// Byte offset of the first shaped cluster within the paragraph.
    pub text_start: usize,
    /// Byte offset just past the last shaped cluster within the paragraph.
    pub text_end: usize,
    /// Number of shaped glyphs in the line.
    pub glyphs: usize,
    /// Alignment used for this layout.
    pub align: TextAlign,
}

/// Deterministic measurement and line-box result for a text/style pair.
///
/// `width` is the natural content width (the widest visible line), clamped to
/// `style.max_width` when one is set. Line boxes are positioned inside the
/// layout box, which is `style.max_width` when set and `width` otherwise.
/// `height` is the sum of visible line heights. An empty input string produces an empty layout with zero width and
/// height; it does not synthesize a line. A trailing newline does produce a
/// final empty line box, matching explicit line breaks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextLayout {
    /// Content width in pixels.
    pub width: f32,
    /// Content height in pixels.
    pub height: f32,
    /// One box per visible line, in visual order.
    pub lines: Vec<LineBox>,
    /// Shaping and truncation diagnostics.
    pub warnings: Vec<TextWarning>,
    /// Whether `max_lines` dropped laid-out lines.
    pub truncated: bool,
}

impl TextLayout {
    /// Number of visible lines.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Whether the layout contains no lines.
    ///
    /// This happens for an empty input string and for a font book with no
    /// usable fonts, which is reported through [`TextLayout::warnings`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The content rectangle starting at `(0, 0)`.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        Rect::from_size(self.width, self.height)
    }

    /// Whether any diagnostics were produced.
    #[must_use]
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Number of laid-out lines that are not fully contained vertically in a
    /// canvas of `canvas_height` pixels. Lines above the canvas also count.
    #[must_use]
    pub fn clipped_line_count(&self, canvas_height: f32) -> usize {
        if !canvas_height.is_finite() || canvas_height <= 0.0 {
            return self.lines.len();
        }
        const EPSILON: f32 = 1.0e-3;
        self.lines
            .iter()
            .filter(|line| line.y < -EPSILON || line.y + line.height > canvas_height + EPSILON)
            .count()
    }
}

/// A glyph positioned on the integer pixel grid, plus the subpixel cache key
/// that selects the quantized rasterization offset.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PositionedGlyph {
    pub cache_key: CacheKey,
    pub x: i32,
    pub y: i32,
}

/// The owned glyphs for one visible line, parallel to [`TextLayout::lines`].
#[derive(Debug, Clone)]
pub(crate) struct ShapedLine {
    pub glyphs: Vec<PositionedGlyph>,
}

/// Public measurement plus private glyph geometry, produced by one shape pass.
#[derive(Debug, Clone)]
pub(crate) struct ShapedText {
    pub layout: TextLayout,
    pub lines: Vec<ShapedLine>,
}

struct RawLine {
    paragraph: usize,
    top: f32,
    height: f32,
    baseline: f32,
    advance: f32,
    text_start: usize,
    text_end: usize,
    min_x: Option<f32>,
    glyphs: Vec<PositionedGlyph>,
}

struct MissingGlyph {
    character: char,
    codepoint: u32,
    paragraph: usize,
}

/// Shape and lay out `text`, returning owned geometry and diagnostics.
pub(crate) fn shape(system: &mut FontSystem, text: &str, style: &TextStyle) -> TextResult<ShapedText> {
    shape_with_word_spacing(system, text, style, 0.0, &[])
}

/// Shape and lay out `text` with post-shaping word spacing applied after
/// each eligible U+0020 space. Byte offsets in `word_spacing_skip_offsets` are
/// excluded from word spacing (used for tab-generated spaces).
pub(crate) fn shape_with_word_spacing(
    system: &mut FontSystem,
    text: &str,
    style: &TextStyle,
    word_spacing: f32,
    word_spacing_skip_offsets: &[usize],
) -> TextResult<ShapedText> {
    style.validate()?;
    if !word_spacing.is_finite() {
        return Err(crate::TextError::invalid_style(
            "word_spacing",
            "word spacing must be finite",
        ));
    }
    if text.is_empty() {
        return Ok(ShapedText {
            layout: TextLayout {
                width: 0.0,
                height: 0.0,
                lines: Vec::new(),
                warnings: Vec::new(),
                truncated: false,
            },
            lines: Vec::new(),
        });
    }

    let family_entries = parse_family_list(&style.family);
    let requested_label = family_entries[0].label.clone();

    // cosmic-text panics while shaping when the database has no font at all.
    // An empty book is a valid startup state before bundled fonts are loaded,
    // so report it as a diagnostic and produce an empty layout instead.
    if system.db().faces().next().is_none() {
        return Ok(ShapedText {
            layout: TextLayout {
                width: 0.0,
                height: 0.0,
                lines: Vec::new(),
                warnings: vec![TextWarning::MissingFont {
                    family: requested_label,
                    fallback: None,
                }],
                truncated: false,
            },
            lines: Vec::new(),
        });
    }

    let mut resolved: Option<ResolvedFamily> = None;
    let mut chosen_index: Option<usize> = None;
    let mut suffix_weight: Option<FontWeight> = None;
    let mut suffix_style: Option<FontStyle> = None;
    for (index, entry) in family_entries.iter().enumerate() {
        if let Some(generic) = entry.generic {
            resolved = Some(ResolvedFamily::Generic(generic));
            chosen_index = Some(index);
            break;
        }
        if let Some(resolved_name) = resolved_family_name(system, &entry.label) {
            resolved = Some(ResolvedFamily::Named(resolved_name));
            chosen_index = Some(index);
            break;
        }
        if let Some((base, style_suffix, weight_suffix)) = parse_family_suffixes(&entry.label) {
            let alias_resolved = if let Some(generic) = GenericFamily::parse(&base) {
                Some(ResolvedFamily::Generic(generic))
            } else {
                resolved_family_name(system, &base).map(ResolvedFamily::Named)
            };
            if let Some(alias_resolved) = alias_resolved {
                resolved = Some(alias_resolved);
                suffix_style = style_suffix;
                suffix_weight = weight_suffix;
                chosen_index = Some(index);
                break;
            }
        }
    }
    let family_missing = chosen_index != Some(0);
    let effective_label = match &resolved {
        Some(ResolvedFamily::Generic(generic)) => generic.as_str().to_string(),
        Some(ResolvedFamily::Named(name)) => name.clone(),
        None => requested_label.clone(),
    };
    let weight = effective_weight(style.weight, suffix_weight);
    let style_slant = effective_style(style.style, suffix_style);
    let family = match &resolved {
        Some(ResolvedFamily::Generic(generic)) => generic_family_value(*generic),
        Some(ResolvedFamily::Named(name)) => Family::Name(name.as_str()),
        None => Family::Name(requested_label.as_str()),
    };

    let mut attrs = Attrs::new()
        .family(family)
        .weight(Weight(weight.0))
        .style(cosmic_style(style_slant));
    if style.letter_spacing != 0.0 {
        // cosmic-text stores letter spacing in EM, so convert the pixel value.
        attrs = attrs.letter_spacing(style.letter_spacing / style.size);
    }

    let metrics = Metrics::new(style.size, style.size * style.line_height);
    let mut buffer = Buffer::new(system, metrics);
    buffer.set_size(system, style.max_width, None);
    buffer.set_wrap(system, Wrap::WordOrGlyph);
    buffer.set_text(
        system,
        text,
        &attrs,
        Shaping::Advanced,
        Some(cosmic_align(style.align)),
    );
    buffer.shape_until_scroll(system, false);

    let mut raw_lines = Vec::new();
    let mut missing_glyphs = Vec::new();
    for run in buffer.layout_runs() {
        let mut glyphs = Vec::with_capacity(run.glyphs.len());
        let mut text_start = usize::MAX;
        let mut text_end = 0usize;
        let mut min_x: Option<f32> = None;
        let mut word_shift = 0.0f32;
        let mut pending_word_shift = 0.0f32;
        let mut last_cluster: Option<(usize, usize)> = None;

        for glyph in run.glyphs {
            if glyph.glyph_id == 0 {
                if let Some(character) = run
                    .text
                    .get(glyph.start..glyph.end)
                    .and_then(|cluster| cluster.chars().next())
                {
                    let codepoint = u32::from(character);
                    if !missing_glyphs.iter().any(|missing: &MissingGlyph| {
                        missing.codepoint == codepoint && missing.paragraph == run.line_i
                    }) {
                        missing_glyphs.push(MissingGlyph {
                            character,
                            codepoint,
                            paragraph: run.line_i,
                        });
                    }
                }
            }

            let cluster = (glyph.start, glyph.end);
            if last_cluster != Some(cluster) {
                let next_word_shift = word_shift + pending_word_shift;
                word_shift = if next_word_shift.is_finite() {
                    next_word_shift
                } else {
                    0.0
                };
                pending_word_shift = 0.0;
                last_cluster = Some(cluster);
                if word_spacing != 0.0 {
                    let text = run.text.get(glyph.start..glyph.end).unwrap_or("");
                    let mut spaces = text.bytes().filter(|byte| *byte == b' ').count();
                    if spaces > 0 && !word_spacing_skip_offsets.is_empty() {
                        let skipped = word_spacing_skip_offsets
                            .iter()
                            .filter(|offset| **offset >= glyph.start && **offset < glyph.end)
                            .count();
                        spaces = spaces.saturating_sub(skipped);
                    }
                    let shift = spaces as f32 * word_spacing;
                    pending_word_shift = if shift.is_finite() { shift } else { 0.0 };
                }
            }

            text_start = text_start.min(glyph.start);
            text_end = text_end.max(glyph.end);
            let x = glyph.x + word_shift;
            min_x = Some(min_x.map_or(x, |value: f32| value.min(x)));

            let physical = glyph.physical((word_shift, run.line_y), 1.0);
            glyphs.push(PositionedGlyph {
                cache_key: physical.cache_key,
                x: physical.x,
                y: physical.y,
            });
        }
        let final_word_shift = word_shift + pending_word_shift;
        word_shift = if final_word_shift.is_finite() {
            final_word_shift
        } else {
            0.0
        };

        if glyphs.is_empty() {
            text_start = 0;
            text_end = 0;
        }

        let advance = if run.line_w.is_finite() {
            (run.line_w + word_shift).max(0.0)
        } else {
            0.0
        };
        raw_lines.push(RawLine {
            paragraph: run.line_i,
            top: run.line_top,
            height: run.line_height,
            baseline: run.line_y,
            advance,
            text_start,
            text_end,
            min_x,
            glyphs,
        });
    }

    let hidden_lines = style
        .max_lines
        .map_or(0, |max| raw_lines.len().saturating_sub(max));
    let visible_lines = style
        .max_lines
        .map_or(raw_lines.len(), |max| raw_lines.len().min(max));
    let natural_width = raw_lines
        .iter()
        .take(visible_lines)
        .map(|line| line.advance)
        .fold(0.0f32, f32::max);
    let container_width = style.max_width.unwrap_or(natural_width);

    let mut warnings = Vec::new();
    if family_missing {
        warnings.push(TextWarning::MissingFont {
            family: requested_label,
            fallback: first_glyph_family(system, &raw_lines),
        });
    }
    for missing in &missing_glyphs {
        warnings.push(TextWarning::MissingGlyph {
            character: missing.character.to_string(),
            codepoint: missing.codepoint,
            paragraph: missing.paragraph,
            family: effective_label.clone(),
        });
    }
    if hidden_lines > 0 {
        warnings.push(TextWarning::Truncated { hidden_lines });
    }

    let mut lines = Vec::with_capacity(visible_lines);
    let mut shaped_lines = Vec::with_capacity(visible_lines);
    let mut height = 0.0f32;
    for line in raw_lines.into_iter().take(visible_lines) {
        let x = line.min_x.unwrap_or_else(|| {
            aligned_x(style.align, container_width, line.advance)
        });
        lines.push(LineBox {
            paragraph: line.paragraph,
            x,
            y: line.top,
            width: line.advance,
            height: line.height,
            baseline: line.baseline,
            text_start: line.text_start,
            text_end: line.text_end,
            glyphs: line.glyphs.len(),
            align: style.align,
        });
        height += line.height;
        shaped_lines.push(ShapedLine {
            glyphs: line.glyphs,
        });
    }

    let width = if let Some(max_width) = style.max_width {
        natural_width.min(max_width)
    } else {
        natural_width
    };

    Ok(ShapedText {
        layout: TextLayout {
            width,
            height,
            lines,
            warnings,
            truncated: hidden_lines > 0,
        },
        lines: shaped_lines,
    })
}

enum ResolvedFamily {
    Generic(GenericFamily),
    Named(String),
}

fn generic_family_value<'a>(generic: GenericFamily) -> Family<'a> {
    match generic {
        GenericFamily::Serif => Family::Serif,
        GenericFamily::SansSerif => Family::SansSerif,
        GenericFamily::Monospace => Family::Monospace,
        GenericFamily::Cursive => Family::Cursive,
        GenericFamily::Fantasy => Family::Fantasy,
    }
}

fn resolved_family_name(system: &FontSystem, family: &str) -> Option<String> {
    system
        .db()
        .faces()
        .flat_map(|face| face.families.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case(family))
        .map(|(name, _)| name.clone())
}

fn first_glyph_family(system: &FontSystem, lines: &[RawLine]) -> Option<String> {
    for line in lines {
        for glyph in &line.glyphs {
            if let Some(face) = system.db().face(glyph.cache_key.font_id) {
                if let Some((name, _)) = face.families.first() {
                    return Some(name.clone());
                }
            }
        }
    }
    None
}

fn cosmic_style(style: FontStyle) -> CosmicStyle {
    match style {
        FontStyle::Normal => CosmicStyle::Normal,
        FontStyle::Italic => CosmicStyle::Italic,
        FontStyle::Oblique => CosmicStyle::Oblique,
    }
}

fn cosmic_align(align: TextAlign) -> Align {
    match align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
        TextAlign::Justify => Align::Justified,
    }
}

fn aligned_x(align: TextAlign, container: f32, advance: f32) -> f32 {
    match align {
        TextAlign::Left | TextAlign::Justify => 0.0,
        TextAlign::Center => (container - advance) * 0.5,
        TextAlign::Right => container - advance,
    }
}