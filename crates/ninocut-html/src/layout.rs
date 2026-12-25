//! Deterministic block, inline, flex, grid, and absolute layout.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ninocut_core::Rect;
use serde::{Deserialize, Serialize};

use crate::diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity};
use crate::dom::{Dom, NodeId, SceneId};
use crate::style::{
    AlignItems, AlignSelf, BoxSizing, ComputedStyle, Dimension, Display, FlexWrap, GridAutoFlow,
    GridPlacement, JustifyContent, OverflowWrap, Position, TextAlign, TextDecoration,
    TextTransform, TextStyle, TrackSize, WhiteSpace, WordBreak,
};

/// Index into [\`LayoutTree::boxes\`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BoxId(usize);

impl BoxId {
    pub(crate) const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Arena index of this box.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Whether a layout box belongs to an element or a text node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoxKind {
    /// Element box.
    Element,
    /// Text run box.
    Text,
}

/// Measured text extent for one piece of text.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextMetrics {
    /// Advance width in pixels.
    pub width: f32,
    /// Ascent plus descent in pixels.
    pub height: f32,
    /// Distance from the baseline to the top.
    pub ascent: f32,
    /// Distance from the baseline to the bottom.
    pub descent: f32,
}

/// Pluggable text measurement used by inline layout.
pub trait TextMeasurer {
    /// Measure one line of text without wrapping.
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics;
}

/// Deterministic test measurer: every Unicode scalar is a fixed fraction of
/// the font size wide. It is not a font shaper; production text uses a real
/// shaper behind the same trait.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeterministicTextMeasurer {
    /// Advance width per character as a multiple of the font size.
    pub advance_ratio: f32,
}

impl Default for DeterministicTextMeasurer {
    fn default() -> Self {
        Self {
            advance_ratio: 0.5,
        }
    }
}

impl DeterministicTextMeasurer {
    /// Construct a measurer with an explicit advance ratio.
    #[must_use]
    pub fn new(advance_ratio: f32) -> Self {
        Self { advance_ratio }
    }
}

impl TextMeasurer for DeterministicTextMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        let characters = text.chars().count();
        // Match the native shaper's all-glyph semantics: letter-spacing is
        // added to every Unicode scalar's advance, including the final scalar
        // of a line and each space between words.
        let width = characters as f32 * (style.font_size * self.advance_ratio + style.letter_spacing);
        TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

/// One laid-out line fragment of a text run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLine {
    /// Text on this fragment.
    pub text: String,
    /// Content rectangle in page coordinates.
    pub rect: Rect,
}

/// A text run box payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    /// Normalized source text, before line breaking.
    pub text: String,
    /// Laid-out line fragments.
    pub lines: Vec<TextLine>,
    /// Style used for measurement and rendering.
    pub style: TextStyle,
    /// Decorations propagated to this text run for painting, outermost first.
    #[serde(default)]
    pub decorations: Vec<TextDecoration>,
}

/// One node of the layout tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutBox {
    /// DOM node this box belongs to.
    pub dom: NodeId,
    /// Element or text box.
    pub kind: BoxKind,
    /// Stable scene id for element boxes.
    pub scene_id: Option<SceneId>,
    /// Content box in page coordinates.
    pub content: Rect,
    /// Used padding.
    pub padding: crate::style::Edges<f32>,
    /// Used border widths.
    pub border: crate::style::Edges<f32>,
    /// Used margins.
    pub margin: crate::style::Edges<f32>,
    /// Child boxes in DOM order.
    pub children: Vec<BoxId>,
    /// Text payload for text boxes.
    pub text: Option<TextRun>,
    /// Border-box fragments for inline elements that span lines.
    pub fragments: Vec<Rect>,
}

impl LayoutBox {
    /// Border box in page coordinates.
    #[must_use]
    pub fn border_box(&self) -> Rect {
        Rect::new(
            self.content.x - self.padding.left - self.border.left,
            self.content.y - self.padding.top - self.border.top,
            self.content.width + self.padding.horizontal_f32() + self.border.horizontal_f32(),
            self.content.height + self.padding.vertical_f32() + self.border.vertical_f32(),
        )
    }

    /// Padding box in page coordinates.
    #[must_use]
    pub fn padding_box(&self) -> Rect {
        Rect::new(
            self.content.x - self.padding.left,
            self.content.y - self.padding.top,
            self.content.width + self.padding.horizontal_f32(),
            self.content.height + self.padding.vertical_f32(),
        )
    }

    /// Margin box in page coordinates.
    #[must_use]
    pub fn margin_box(&self) -> Rect {
        let border = self.border_box();
        Rect::new(
            border.x - self.margin.left,
            border.y - self.margin.top,
            border.width + self.margin.horizontal_f32(),
            border.height + self.margin.vertical_f32(),
        )
    }

    /// Bounds used for inspection: content box, or union of inline fragments.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        if self.fragments.is_empty() {
            self.content
        } else {
            self.fragments
                .iter()
                .copied()
                .reduce(Rect::union)
                .unwrap_or(self.content)
        }
    }
}

/// Result of laying out a document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutTree {
    /// Viewport size used for the initial containing block.
    pub viewport: crate::style::Size,
    /// Boxes in DOM preorder.
    pub boxes: Vec<LayoutBox>,
    /// Root element box.
    pub root: Option<BoxId>,
    /// Box lookup indexed by DOM node index.
    pub box_for_node: Vec<Option<BoxId>>,
}

impl LayoutTree {
    /// Box by id.
    #[must_use]
    pub fn get(&self, id: BoxId) -> Option<&LayoutBox> {
        self.boxes.get(id.index())
    }

    /// Box for a DOM node.
    #[must_use]
    pub fn for_node(&self, node: NodeId) -> Option<&LayoutBox> {
        self.box_for_node
            .get(node.index())
            .copied()
            .flatten()
            .and_then(|id| self.get(id))
    }

    /// Boxes in preorder.
    pub fn iter(&self) -> impl Iterator<Item = (BoxId, &LayoutBox)> {
        self.boxes
            .iter()
            .enumerate()
            .map(|(index, layout_box)| (BoxId::new(index), layout_box))
    }

    /// Whether the tree has no boxes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
}

fn resolve(dimension: Dimension, base: f32) -> Option<f32> {
    match dimension {
        Dimension::Px(value) => Some(value),
        Dimension::Percent(fraction) => Some(base * fraction),
        Dimension::Calc { px, percent } => {
            let value = f64::from(px) + f64::from(base) * f64::from(percent);
            if value.is_nan() {
                None
            } else if value > f64::from(f32::MAX) {
                Some(f32::MAX)
            } else if value < f64::from(f32::MIN) {
                Some(f32::MIN)
            } else {
                Some(value as f32)
            }
        }
        Dimension::Auto | Dimension::None => None,
    }
}

/// Resolve an inset against an optional containing-block base. Percentage
/// vertical insets need a definite base; otherwise they behave as auto.
fn resolve_inset(dimension: Dimension, base: Option<f32>) -> Option<f32> {
    match dimension {
        Dimension::Px(value) => Some(value),
        Dimension::Percent(fraction) => base.map(|base| base * fraction),
        Dimension::Calc { px, percent } => {
            if percent == 0.0 {
                Some(px)
            } else {
                base.map(|base| {
                    let value = f64::from(px) + f64::from(base) * f64::from(percent);
                    if value.is_nan() {
                        0.0
                    } else if value > f64::from(f32::MAX) {
                        f32::MAX
                    } else if value < f64::from(f32::MIN) {
                        f32::MIN
                    } else {
                        value as f32
                    }
                })
            }
        }
        Dimension::Auto | Dimension::None => None,
    }
}

fn clamp_dimension(value: f32, min: Dimension, max: Dimension, base: f32) -> f32 {
    let min = resolve(min, base).unwrap_or(0.0).max(0.0);
    let max = resolve(max, base).unwrap_or(f32::INFINITY).max(min);
    value.max(min).min(max)
}

fn used_margins(style: &ComputedStyle, base: f32) -> crate::style::Edges<f32> {
    style.margin.map(|dimension| resolve(dimension, base).unwrap_or(0.0))
}

fn used_padding(style: &ComputedStyle, base: f32) -> crate::style::Edges<f32> {
    style
        .padding
        .map(|dimension| resolve(dimension, base).unwrap_or(0.0).max(0.0))
}

fn border_widths(style: &ComputedStyle) -> crate::style::Edges<f32> {
    style.effective_border_width()
}

fn extras(_style: &ComputedStyle, padding: crate::style::Edges<f32>, border: crate::style::Edges<f32>) -> (f32, f32) {
    (
        padding.horizontal_f32() + border.horizontal_f32(),
        padding.vertical_f32() + border.vertical_f32(),
    )
}

fn content_from_specified(style: &ComputedStyle, specified: f32, extra: f32) -> f32 {
    if matches!(style.box_sizing, BoxSizing::BorderBox) {
        (specified - extra).max(0.0)
    } else {
        specified.max(0.0)
    }
}

fn transform_text(text: &str, transform: TextTransform) -> String {
    match transform {
        TextTransform::None => text.to_owned(),
        TextTransform::Uppercase => text.to_uppercase(),
        TextTransform::Lowercase => text.to_lowercase(),
        TextTransform::Capitalize => {
            let mut out = String::with_capacity(text.len());
            let mut at_start = true;
            for character in text.chars() {
                if character.is_whitespace() {
                    at_start = true;
                    out.push(character);
                } else if at_start {
                    out.extend(character.to_uppercase());
                    at_start = false;
                } else {
                    out.push(character);
                }
            }
            out
        }
    }
}

fn tokenize_words(text: &str) -> (Vec<String>, bool, bool) {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut leading = false;
    let mut trailing = false;
    let mut started = false;
    for character in text.chars() {
        if character.is_whitespace() {
            if current.is_empty() {
                if !started {
                    leading = true;
                } else {
                    trailing = true;
                }
            } else {
                words.push(std::mem::take(&mut current));
                trailing = true;
                started = true;
            }
        } else {
            if current.is_empty() {
                trailing = false;
            }
            current.push(character);
            started = true;
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    (words, leading, trailing)
}

fn normalize_line_endings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\r' {
            if characters.peek() == Some(&'\n') {
                characters.next();
            }
            out.push('\n');
        } else {
            out.push(character);
        }
    }
    out
}

/// Whether CSS `overflow-wrap: break-word/anywhere` or `word-break: break-all`
/// can introduce character-boundary breaks inside an otherwise unbreakable word.
fn text_breaks_enabled(style: &TextStyle) -> bool {
    style.overflow_wrap != OverflowWrap::Normal || style.word_break == WordBreak::BreakAll
}

/// Whether `word-break: break-all` lets words fill the remaining space on a
/// non-empty line instead of moving intact to the next line.
fn word_break_fills_line(style: &TextStyle) -> bool {
    style.word_break == WordBreak::BreakAll
}

/// Whether breaks introduced by the word-breaking properties reduce min-content
/// intrinsic widths. `overflow-wrap: anywhere` and `word-break: break-all` do;
/// `overflow-wrap: break-word` does not.
fn breaks_everywhere_for_intrinsic(style: &TextStyle) -> bool {
    style.overflow_wrap == OverflowWrap::Anywhere
        || style.word_break == WordBreak::BreakAll
}

fn first_scalar_len(text: &str) -> usize {
    text.chars().next().map_or(0, char::len_utf8)
}

/// Find the longest UTF-8 scalar-boundary prefix of `text` whose measured width
/// fits in `max_width` (with the layout 0.01px tolerance). Returns `None` when
/// not even the first scalar fits, including negative budgets.
fn fitting_prefix(
    text: &str,
    max_width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
) -> Option<(usize, f32)> {
    let (len, metrics) = fitting_prefix_metrics(text, max_width, style, measurer)?;
    Some((len, metrics.width.max(0.0)))
}

/// Longest UTF-8 scalar-boundary prefix whose measured width fits in
/// `max_width`, together with that prefix's full metrics.
///
/// The search gallops scalar boundaries from the start of the text and stops
/// as soon as a prefix exceeds the budget, so splitting a long unbroken token
/// across many lines never measures or scans the whole remaining suffix on
/// every split. Measurements are reused by the caller when it creates the
/// prefix piece.
fn fitting_prefix_metrics(
    text: &str,
    max_width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
) -> Option<(usize, TextMetrics)> {
    if text.is_empty() || !max_width.is_finite() || max_width < 0.0 {
        return None;
    }
    let first_len = first_scalar_len(text);
    let first_metrics = measurer.measure(&text[..first_len], style);
    let first_width = first_metrics.width.max(0.0);
    if !first_width.is_finite() || first_width > max_width + 0.01 {
        return None;
    }
    if first_len >= text.len() {
        return Some((first_len, first_metrics));
    }
    let mut boundaries: Vec<usize> = Vec::with_capacity(8);
    boundaries.push(first_len);
    let mut best_index = 0usize;
    let mut best_metrics = first_metrics;
    let mut chars = text[first_len..].char_indices();
    let mut exhausted = false;
    let mut target = 2usize;
    loop {
        while boundaries.len() < target && !exhausted {
            match chars.next() {
                Some((offset, character)) => {
                    boundaries.push(first_len + offset + character.len_utf8());
                }
                None => exhausted = true,
            }
        }
        let candidate_index = boundaries.len() - 1;
        if candidate_index <= best_index {
            return Some((boundaries[best_index], best_metrics));
        }
        let candidate_len = boundaries[candidate_index];
        let metrics = measurer.measure(&text[..candidate_len], style);
        let width = metrics.width.max(0.0);
        if width.is_finite() && width <= max_width + 0.01 {
            best_index = candidate_index;
            best_metrics = metrics;
            if exhausted {
                return Some((candidate_len, best_metrics));
            }
            target = target.saturating_mul(2).max(boundaries.len() + 1);
            continue;
        }
        let mut low = best_index;
        let mut high = candidate_index;
        while low + 1 < high {
            let mid = low + (high - low) / 2;
            let len = boundaries[mid];
            let metrics = measurer.measure(&text[..len], style);
            let width = metrics.width.max(0.0);
            if width.is_finite() && width <= max_width + 0.01 {
                low = mid;
                best_index = mid;
                best_metrics = metrics;
            } else {
                high = mid;
            }
        }
        return Some((boundaries[best_index], best_metrics));
    }
}

/// Widest single Unicode scalar (non-whitespace) for min-content sizing when
/// breaks are allowed between any two characters.
fn widest_scalar_width(text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> f32 {
    let mut width = 0.0f32;
    for character in text.chars() {
        if character.is_whitespace() || character == '\n' {
            continue;
        }
        let mut buffer = [0u8; 4];
        let encoded = character.encode_utf8(&mut buffer);
        width = width.max(measurer.measure(encoded, style).width.max(0.0));
    }
    width
}

/// Place a word starting on an empty current line, breaking it at UTF-8 scalar
/// boundaries whenever it is wider than `width` and breaks are enabled. `lines`
/// already counts the current line; the function advances it for every wrap and
/// leaves `line_width` set to the width of the final fragment.
fn place_breakable_word_from_empty(
    word: &str,
    width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    line_width: &mut f32,
    lines: &mut usize,
) {
    let mut rest = word;
    loop {
        if rest.is_empty() {
            *line_width = 0.0;
            return;
        }
        let rest_width = measurer.measure(rest, style).width.max(0.0);
        if rest_width <= width + 0.01 {
            *line_width = rest_width;
            return;
        }
        let (len, prefix_width) = match fitting_prefix(rest, width, style, measurer) {
            Some((len, prefix_width)) if len > 0 && len < rest.len() => (len, prefix_width),
            _ => {
                let first = first_scalar_len(rest);
                let first_width = measurer.measure(&rest[..first], style).width.max(0.0);
                (first, first_width)
            }
        };
        rest = &rest[len..];
        if rest.is_empty() {
            *line_width = prefix_width;
            return;
        }
        *lines += 1;
        *line_width = 0.0;
    }
}

fn place_word_breakable(
    word: &str,
    width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    line_width: &mut f32,
    lines: &mut usize,
) {
    let word_width = measurer.measure(word, style).width.max(0.0);
    let space = measure_space(measurer, style);
    if *line_width > 0.0 {
        if *line_width + space + word_width <= width + 0.01 {
            *line_width += space + word_width;
            return;
        }
        if word_break_fills_line(style) {
            let occupied = *line_width + space;
            let budget = width - occupied;
            if let Some((len, _)) = fitting_prefix(word, budget, style, measurer) {
                if len >= word.len() {
                    *line_width = occupied + word_width;
                    return;
                }
                if len > 0 {
                    *lines += 1;
                    *line_width = 0.0;
                    place_breakable_word_from_empty(
                        &word[len..],
                        width,
                        style,
                        measurer,
                        line_width,
                        lines,
                    );
                    return;
                }
            }
        }
        *lines += 1;
        *line_width = 0.0;
    }
    if word_width <= width + 0.01 || !text_breaks_enabled(style) {
        *line_width = word_width;
        return;
    }
    place_breakable_word_from_empty(word, width, style, measurer, line_width, lines);
}

fn collapsed_soft_lines_breakable(
    text: &str,
    width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
) -> usize {
    let (words, _, _) = tokenize_words(text);
    if words.is_empty() {
        return 0;
    }
    let mut line_width = 0.0f32;
    let mut lines = 1usize;
    for word in words {
        place_word_breakable(&word, width, style, measurer, &mut line_width, &mut lines);
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn place_preserved_chunk_breakable(
    chunk: &str,
    is_ws: bool,
    break_spaces: bool,
    width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    line_width: &mut f32,
    lines: &mut usize,
    has_content: &mut bool,
) {
    let space_width = measure_space(measurer, style);
    let expanded = expand_tabs(chunk, *line_width, space_width, style, measurer);
    let mut chunk_width = measurer.measure(&expanded, style).width.max(0.0);
    if is_ws && !break_spaces {
        *line_width += chunk_width;
        *has_content = true;
        return;
    }
    if is_ws {
        if *line_width > 0.0 && *line_width + chunk_width > width + 0.01 {
            *lines += 1;
            *line_width = 0.0;
            *has_content = false;
            let expanded = expand_tabs(chunk, 0.0, space_width, style, measurer);
            chunk_width = measurer.measure(&expanded, style).width.max(0.0);
        }
        *line_width += chunk_width;
        return;
    }
    let can_wrap = break_spaces
        || *has_content
        || (text_breaks_enabled(style) && *line_width > 0.0);
    if can_wrap && *line_width > 0.0 && *line_width + chunk_width > width + 0.01 {
        if word_break_fills_line(style) {
            let budget = width - *line_width;
            if let Some((len, prefix_width)) = fitting_prefix(chunk, budget, style, measurer) {
                if len < chunk.len() {
                    let _ = prefix_width;
                    *lines += 1;
                    *line_width = 0.0;
                    *has_content = false;
                    place_breakable_word_from_empty(
                        &chunk[len..],
                        width,
                        style,
                        measurer,
                        line_width,
                        lines,
                    );
                    *has_content = true;
                    return;
                }
            }
        }
        *lines += 1;
        *line_width = 0.0;
        *has_content = false;
        let expanded = expand_tabs(chunk, 0.0, space_width, style, measurer);
        chunk_width = measurer.measure(&expanded, style).width.max(0.0);
    }
    if *line_width == 0.0 && chunk_width > width + 0.01 && text_breaks_enabled(style) {
        place_breakable_word_from_empty(chunk, width, style, measurer, line_width, lines);
        *has_content = true;
        return;
    }
    *line_width += chunk_width;
    *has_content = true;
}

fn preserved_soft_lines_breakable(
    text: &str,
    width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    break_spaces: bool,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut chunks: Vec<(String, bool)> = Vec::new();
    if break_spaces {
        let mut current = String::new();
        for character in text.chars() {
            if character == ' ' || character == '\t' {
                if !current.is_empty() {
                    chunks.push((std::mem::take(&mut current), false));
                }
                chunks.push((character.to_string(), true));
            } else {
                current.push(character);
            }
        }
        if !current.is_empty() {
            chunks.push((current, false));
        }
    } else {
        let mut current = String::new();
        let mut current_ws = false;
        for character in text.chars() {
            let is_ws = character == ' ' || character == '\t';
            if !current.is_empty() && is_ws != current_ws {
                chunks.push((std::mem::take(&mut current), current_ws));
            }
            if current.is_empty() {
                current_ws = is_ws;
            }
            current.push(character);
        }
        if !current.is_empty() {
            chunks.push((current, current_ws));
        }
    }
    let mut lines = 1usize;
    let mut line_width = 0.0f32;
    let mut has_content = false;
    for (chunk, is_ws) in chunks {
        place_preserved_chunk_breakable(
            &chunk,
            is_ws,
            break_spaces,
            width,
            style,
            measurer,
            &mut line_width,
            &mut lines,
            &mut has_content,
        );
    }
    lines
}

const TAB_STOP_COLUMNS: usize = 8;

fn measure_space(measurer: &dyn TextMeasurer, style: &TextStyle) -> f32 {
    let width = measurer.measure(" ", style).width;
    if width.is_finite() && width > 0.0 {
        width
    } else {
        style.font_size.max(1.0) * 0.5
    }
}

/// Expand tabs to the next multiple of eight space advances from `start_width`.
fn expand_tabs<'a>(
    text: &'a str,
    start_width: f32,
    space_width: f32,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
) -> Cow<'a, str> {
    if !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let space_width = if space_width.is_finite() && space_width > 0.0 {
        space_width
    } else {
        style.font_size.max(1.0) * 0.5
    };
    let tab_width = space_width * TAB_STOP_COLUMNS as f32;
    let mut column = if start_width.is_finite() && start_width > 0.0 {
        start_width
    } else {
        0.0
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('\t') {
        let span = &rest[..index];
        if !span.is_empty() {
            out.push_str(span);
            column += measurer.measure(span, style).width.max(0.0);
        }
        let remainder = column.rem_euclid(tab_width);
        let advance = if remainder <= 0.01 {
            tab_width
        } else {
            tab_width - remainder
        };
        let count = ((advance / space_width).round() as usize).max(1);
        for _ in 0..count {
            out.push(' ');
        }
        column += count as f32 * space_width;
        rest = &rest[index + 1..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn measure_preformatted_line(text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> f32 {
    let space_width = measure_space(measurer, style);
    let expanded = expand_tabs(text, 0.0, space_width, style, measurer);
    measurer.measure(&expanded, style).width.max(0.0)
}

fn collapsed_line_width(text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> f32 {
    let (words, _, _) = tokenize_words(text);
    if words.is_empty() {
        return 0.0;
    }
    let line = words.join(" ");
    measurer.measure(&line, style).width.max(0.0)
}

fn longest_word_width(text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> f32 {
    let (words, _, _) = tokenize_words(text);
    let mut width = 0.0f32;
    for word in words {
        width = width.max(measurer.measure(&word, style).width.max(0.0));
    }
    width
}

fn collapsed_soft_lines(text: &str, width: f32, style: &TextStyle, measurer: &dyn TextMeasurer) -> usize {
    let (words, _, _) = tokenize_words(text);
    if words.is_empty() {
        return 0;
    }
    let space = measure_space(measurer, style);
    let mut line_width = 0.0f32;
    let mut lines = 1usize;
    for word in words {
        let word_width = measurer.measure(&word, style).width.max(0.0);
        if line_width > 0.0 && line_width + space + word_width > width + 0.01 {
            lines += 1;
            line_width = word_width;
        } else {
            line_width += word_width + if line_width > 0.0 { space } else { 0.0 };
        }
    }
    lines
}

fn preserved_soft_lines(text: &str, width: f32, style: &TextStyle, measurer: &dyn TextMeasurer) -> usize {
    if text.is_empty() {
        return 0;
    }
    let space_width = measure_space(measurer, style);
    let mut chunks: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut current_ws = false;
    for character in text.chars() {
        let is_ws = character == ' ' || character == '\t';
        if !current.is_empty() && is_ws != current_ws {
            chunks.push((std::mem::take(&mut current), current_ws));
        }
        if current.is_empty() {
            current_ws = is_ws;
        }
        current.push(character);
    }
    if !current.is_empty() {
        chunks.push((current, current_ws));
    }
    let mut lines = 1usize;
    let mut line_width = 0.0f32;
    let mut has_content = false;
    for (chunk, is_ws) in chunks {
        let expanded = expand_tabs(&chunk, line_width, space_width, style, measurer);
        let mut chunk_width = measurer.measure(&expanded, style).width.max(0.0);
        if !is_ws && has_content && line_width + chunk_width > width + 0.01 {
            lines += 1;
            line_width = 0.0;
            has_content = false;
            let expanded = expand_tabs(&chunk, 0.0, space_width, style, measurer);
            chunk_width = measurer.measure(&expanded, style).width.max(0.0);
        }
        line_width += chunk_width;
        has_content = true;
    }
    lines
}

fn text_max_content_width(run: &TextRun, measurer: &dyn TextMeasurer) -> f32 {
    let style = &run.style;
    match style.white_space {
        WhiteSpace::Normal => {
            let (words, _, _) = tokenize_words(&run.text);
            if words.is_empty() {
                return 0.0;
            }
            let text = words.join(" ");
            measurer.measure(&text, style).width
        }
        WhiteSpace::NoWrap => {
            let text = transform_text(&run.text, style.text_transform);
            collapsed_line_width(&text, style, measurer)
        }
        WhiteSpace::PreLine => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            let mut width = 0.0f32;
            for line in text.split('\n') {
                width = width.max(collapsed_line_width(line, style, measurer));
            }
            width
        }
        WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            let mut width = 0.0f32;
            for line in text.split('\n') {
                width = width.max(measure_preformatted_line(line, style, measurer));
            }
            width
        }
    }
}

fn text_intrinsic_width(run: &TextRun, measurer: &dyn TextMeasurer) -> f32 {
    let style = &run.style;
    match style.white_space {
        WhiteSpace::Normal => {
            if breaks_everywhere_for_intrinsic(style) {
                let text = transform_text(&run.text, style.text_transform);
                return widest_scalar_width(&text, style, measurer);
            }
            let (words, _, _) = tokenize_words(&run.text);
            let mut width = 0.0f32;
            for word in words {
                width = width.max(measurer.measure(&word, style).width);
            }
            width
        }
        WhiteSpace::NoWrap => text_max_content_width(run, measurer),
        WhiteSpace::Pre => text_max_content_width(run, measurer),
        WhiteSpace::PreWrap | WhiteSpace::PreLine | WhiteSpace::BreakSpaces => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            if breaks_everywhere_for_intrinsic(style) {
                widest_scalar_width(&text, style, measurer)
            } else {
                longest_word_width(&text, style, measurer)
            }
        }
    }
}

fn text_intrinsic_height(run: &TextRun, width: f32, measurer: &dyn TextMeasurer) -> f32 {
    let style = &run.style;
    let line_factor = style.line_height.max(metrics_height(style));
    let breaking = text_breaks_enabled(style);
    match style.white_space {
        WhiteSpace::Normal => {
            if breaking {
                let text = transform_text(&run.text, style.text_transform);
                let lines = collapsed_soft_lines_breakable(&text, width, style, measurer).max(1);
                return lines as f32 * line_factor;
            }
            let (words, _, _) = tokenize_words(&run.text);
            let space = measurer.measure(" ", style).width;
            let mut line_width = 0.0f32;
            let mut lines: f32 = 1.0;
            for word in words {
                let metrics = measurer.measure(&word, style);
                if line_width > 0.0 && line_width + space + metrics.width > width {
                    lines += 1.0;
                    line_width = metrics.width;
                } else {
                    line_width += metrics.width + if line_width > 0.0 { space } else { 0.0 };
                }
            }
            lines * line_factor
        }
        WhiteSpace::NoWrap => line_factor,
        WhiteSpace::Pre => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            if text.is_empty() {
                return line_factor;
            }
            let newlines = text.chars().filter(|character| *character == '\n').count();
            let final_line = usize::from(!text.ends_with('\n'));
            (newlines + final_line).max(1) as f32 * line_factor
        }
        WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            let segments: Vec<&str> = text.split('\n').collect();
            let break_spaces = style.white_space == WhiteSpace::BreakSpaces;
            let mut lines = 0usize;
            for (index, segment) in segments.iter().enumerate() {
                let is_last = index + 1 == segments.len();
                let count = |segment: &str| {
                    if breaking || break_spaces {
                        preserved_soft_lines_breakable(segment, width, style, measurer, break_spaces)
                    } else {
                        preserved_soft_lines(segment, width, style, measurer)
                    }
                };
                if is_last {
                    if !segment.is_empty() {
                        lines += count(segment).max(1);
                    }
                } else if segment.is_empty() {
                    lines += 1;
                } else {
                    lines += count(segment).max(1);
                }
            }
            lines.max(1) as f32 * line_factor
        }
        WhiteSpace::PreLine => {
            let text = transform_text(&normalize_line_endings(&run.text), style.text_transform);
            let segments: Vec<&str> = text.split('\n').collect();
            let mut lines = 0usize;
            for (index, segment) in segments.iter().enumerate() {
                let is_last = index + 1 == segments.len();
                let soft = if breaking {
                    collapsed_soft_lines_breakable(segment, width, style, measurer)
                } else {
                    collapsed_soft_lines(segment, width, style, measurer)
                };
                if !is_last {
                    lines += 1 + soft.saturating_sub(1);
                } else if soft > 0 {
                    lines += soft;
                }
            }
            if lines == 0 {
                line_factor
            } else {
                lines as f32 * line_factor
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PieceKind {
    Text,
    Space,
    Atomic,
    Break,
}

#[derive(Clone)]
struct Piece {
    kind: PieceKind,
    owner: BoxId,
    ancestors: Vec<BoxId>,
    text: String,
    width: f32,
    space_width: f32,
    space_before: bool,
    height: f32,
    metrics: TextMetrics,
    white_space: WhiteSpace,
    overflow_wrap: OverflowWrap,
    word_break: WordBreak,
    /// True for intra-word fragments that must concatenate without a synthetic
    /// word separator when they share a line.
    join_without_space: bool,
    is_whitespace: bool,
    tab_style: Option<TextStyle>,
    /// Whether `text` contains a tab. Cached when the piece is created so
    /// splitting a long token never rescans the remaining suffix.
    contains_tab: bool,
    /// True for a split suffix whose metrics are measured lazily only if it
    /// is placed; intermediate suffixes skipped by line breaking never measure
    /// the whole remaining token.
    metrics_pending: bool,
    atomic_origin: Option<(f32, f32)>,
    atomic_outer: Rect,
}

const MAX_GRID_TRACKS: usize = 10_000;

#[derive(Clone, Copy, Default)]
struct SizeHint {
    width: Option<f32>,
    height: Option<f32>,
}

struct Engine<'a> {
    dom: &'a Dom,
    styles: &'a [Option<ComputedStyle>],
    measurer: &'a dyn TextMeasurer,
    viewport: crate::style::Size,
    boxes: Vec<LayoutBox>,
    box_for_node: Vec<Option<BoxId>>,
    root: Option<BoxId>,
    inline_boxes: BTreeSet<BoxId>,
    absolute_queue: Vec<BoxId>,
    static_positions: BTreeMap<BoxId, (f32, f32)>,
    definite_heights: Vec<bool>,
    diagnostics: Diagnostics,
}

impl<'a> Engine<'a> {
    fn style_of(&self, id: BoxId) -> ComputedStyle {
        self.boxes
            .get(id.index())
            .and_then(|layout_box| self.styles.get(layout_box.dom.index()))
            .and_then(Option::as_ref)
            .cloned()
            .unwrap_or_default()
    }

    fn element_path(&self, id: BoxId) -> String {
        self.boxes
            .get(id.index())
            .and_then(|layout_box| self.dom.node(layout_box.dom))
            .map(|node| node.path.as_str().to_owned())
            .unwrap_or_default()
    }

    fn fallback(&mut self, id: BoxId, message: impl Into<String>) {
        let path = self.element_path(id);
        self.diagnostics.push(
            Diagnostic::new(
                Severity::Warning,
                DiagnosticCode::LayoutFallback,
                message,
            )
            .with_element(path),
        );
    }

    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.measurer.measure(text, style)
    }

    fn set_content(&mut self, id: BoxId, content: Rect) {
        if let Some(layout_box) = self.boxes.get_mut(id.index()) {
            layout_box.content = content;
        }
    }

    fn layout_root(&mut self) {
        let Some(root) = self.root else {
            return;
        };
        self.layout_box(
            root,
            0.0,
            0.0,
            self.viewport.width,
            Some(self.viewport.height),
            SizeHint::default(),
            true,
            0,
        );
    }

    fn layout_box(
        &mut self,
        id: BoxId,
        x: f32,
        y: f32,
        available_width: f32,
        available_height: Option<f32>,
        hint: SizeHint,
        fill_width: bool,
        depth: usize,
    ) {
        if depth > 256 {
            self.fallback(id, "layout depth exceeded 256; subtree is laid out at zero size");
            return;
        }
        let style = self.style_of(id);
        let padding = used_padding(&style, available_width);
        let border = border_widths(&style);
        let mut margin = used_margins(&style, available_width);
        let (padding_h, padding_v) = extras(&style, padding, border);
        let mut width_auto = false;
        let mut content_width = if let Some(hint_width) = hint.width {
            hint_width.max(0.0)
        } else if let Some(specified) = resolve(style.width, available_width) {
            content_from_specified(&style, specified, padding_h)
        } else if fill_width {
            width_auto = true;
            (available_width - padding_h).max(0.0)
        } else {
            width_auto = true;
            self.intrinsic_width(id, available_width, depth)
        };
        if width_auto {
            content_width = (content_width - margin.horizontal_f32()).max(0.0);
        }
        content_width = clamp_dimension(
            content_width,
            style.min_width,
            style.max_width,
            available_width,
        );
        if !width_auto {
            if resolve(style.margin.left, available_width).is_none()
                && resolve(style.margin.right, available_width).is_none()
                && style.margin.left.is_auto()
                && style.margin.right.is_auto()
            {
                let outer = content_width + padding_h;
                let leftover = (available_width - outer).max(0.0);
                margin.left = leftover / 2.0;
                margin.right = leftover / 2.0;
            } else if style.margin.left.is_auto() {
                let outer = content_width + padding_h + margin.right;
                margin.left = (available_width - outer).max(0.0);
            } else if style.margin.right.is_auto() {
                let outer = content_width + padding_h + margin.left;
                margin.right = (available_width - outer).max(0.0);
            }
        }

        let height_specified = resolve(style.height, available_height.unwrap_or(0.0));
        let mut content_height = if let Some(hint_height) = hint.height {
            hint_height.max(0.0)
        } else if let Some(specified) = height_specified {
            content_from_specified(&style, specified, padding_v)
        } else {
            0.0
        };
        let content_x = x + margin.left + border.left + padding.left;
        let content_y = y + margin.top + border.top + padding.top;
        self.set_content(
            id,
            Rect::new(content_x, content_y, content_width, content_height),
        );
        if let Some(layout_box) = self.boxes.get_mut(id.index()) {
            layout_box.margin = margin;
            layout_box.padding = padding;
            layout_box.border = border;
        }

        let definite_height = height_specified.is_some() || hint.height.is_some();
        // Track whether this box's height is definite for percentage vertical
        // insets of relatively positioned descendants. A percentage height is
        // only definite when the available containing-block height is known.
        let used_height_definite = hint.height.is_some()
            || match style.height {
                Dimension::Px(_) => true,
                Dimension::Percent(_) => available_height.is_some(),
                Dimension::Calc { percent, .. } => percent == 0.0 || available_height.is_some(),
                Dimension::Auto | Dimension::None => false,
            };
        if let Some(entry) = self.definite_heights.get_mut(id.index()) {
            *entry = used_height_definite;
        }
        let inner_available_height = if definite_height {
            Some(content_height)
        } else {
            None
        };
        let used_height = if !definite_height {
            let flow = self.layout_contents(
                id,
                content_x,
                content_y,
                content_width,
                inner_available_height,
                depth + 1,
            );
            content_height = flow;
            content_height
        } else {
            self.layout_contents(
                id,
                content_x,
                content_y,
                content_width,
                inner_available_height,
                depth + 1,
            );
            content_height
        };
        let used_height = clamp_dimension(
            used_height,
            style.min_height,
            style.max_height,
            available_height.unwrap_or(used_height),
        );
        self.set_content(
            id,
            Rect::new(content_x, content_y, content_width, used_height),
        );
    }

    fn layout_contents(
        &mut self,
        id: BoxId,
        content_x: f32,
        content_y: f32,
        content_width: f32,
        available_height: Option<f32>,
        depth: usize,
    ) -> f32 {
        let style = self.style_of(id);
        match style.display {
            Display::Flex => self.layout_flex(
                id,
                &style,
                content_x,
                content_y,
                content_width,
                available_height,
                depth,
            ),
            Display::Grid => self.layout_grid(
                id,
                &style,
                content_x,
                content_y,
                content_width,
                available_height,
                depth,
            ),
            _ => self.layout_flow(id, content_x, content_y, content_width, available_height, depth),
        }
    }

    fn layout_flow(
        &mut self,
        id: BoxId,
        content_x: f32,
        content_y: f32,
        content_width: f32,
        available_height: Option<f32>,
        depth: usize,
    ) -> f32 {
        let children = self.boxes.get(id.index()).map(|layout_box| layout_box.children.clone()).unwrap_or_default();
        let mut cursor = 0.0f32;
        let mut inline_run: Vec<BoxId> = Vec::new();
        for child in children {
            let child_style = self.style_of(child);
            if child_style.position.is_out_of_flow() {
                if !inline_run.is_empty() {
                    cursor += self.layout_inline_run(
                        &inline_run,
                        content_x,
                        content_y + cursor,
                        content_width,
                        depth + 1,
                    );
                    inline_run.clear();
                }
                self.static_positions
                    .insert(child, (content_x, content_y + cursor));
                self.absolute_queue.push(child);
                continue;
            }
            let is_inline = matches!(child_style.display, Display::Inline | Display::InlineBlock)
                || self
                    .boxes
                    .get(child.index())
                    .is_some_and(|layout_box| matches!(layout_box.kind, BoxKind::Text));
            if is_inline {
                inline_run.push(child);
                continue;
            }
            if !inline_run.is_empty() {
                cursor += self.layout_inline_run(&inline_run, content_x, content_y + cursor, content_width, depth + 1);
                inline_run.clear();
            }
            let child_y = content_y + cursor;
            self.layout_box(
                child,
                content_x,
                child_y,
                content_width,
                available_height,
                SizeHint::default(),
                true,
                depth + 1,
            );
            if let Some(layout_box) = self.boxes.get(child.index()) {
                cursor += layout_box.margin.top
                    + layout_box.border_box().height
                    + layout_box.margin.bottom;
            }
        }
        if !inline_run.is_empty() {
            cursor += self.layout_inline_run(&inline_run, content_x, content_y + cursor, content_width, depth + 1);
        }
        cursor
    }

    fn layout_flex(
        &mut self,
        id: BoxId,
        style: &ComputedStyle,
        content_x: f32,
        content_y: f32,
        content_width: f32,
        available_height: Option<f32>,
        depth: usize,
    ) -> f32 {
        let children = self.boxes[id.index()].children.clone();
        let mut items = Vec::new();
        for child in children {
            let text_contents = self
                .boxes
                .get(child.index())
                .filter(|layout_box| matches!(layout_box.kind, BoxKind::Text))
                .and_then(|layout_box| layout_box.text.as_ref())
                .map(|run| run.text.trim().to_owned());
            if let Some(text) = text_contents {
                if !text.is_empty() {
                    self.fallback(
                        child,
                        "text directly inside a flex or grid container is ignored; wrap it in an element",
                    );
                }
                continue;
            }
            let child_style = self.style_of(child);
            if child_style.position.is_out_of_flow() {
                self.static_positions.insert(child, (content_x, content_y));
                self.absolute_queue.push(child);
                continue;
            }
            items.push(child);
        }
        if items.is_empty() {
            return 0.0;
        }
        let row = style.flex_direction.is_row();
        let reverse = style.flex_direction.is_reverse();
        let gap_main = if row {
            resolve(style.column_gap, content_width).unwrap_or(0.0)
        } else {
            resolve(style.row_gap, content_width).unwrap_or(0.0)
        };
        let gap_cross = if row {
            resolve(style.row_gap, content_width).unwrap_or(0.0)
        } else {
            resolve(style.column_gap, content_width).unwrap_or(0.0)
        };
        if !row && !matches!(style.flex_wrap, FlexWrap::NoWrap) {
            self.fallback(id, "column flex containers do not wrap; wrapping was ignored");
        }
        let mut bases = Vec::new();
        for item in &items {
            let item_style = self.style_of(*item);
            let margins = used_margins(&item_style, content_width);
            let base = if row {
                if let Some(basis) = resolve(item_style.flex_basis, content_width) {
                    basis
                } else if let Some(width) = resolve(item_style.width, content_width) {
                    content_from_specified(
                        &item_style,
                        width,
                        used_padding(&item_style, content_width).horizontal_f32()
                            + border_widths(&item_style).horizontal_f32(),
                    )
                } else {
                    self.max_content_width(*item, content_width, depth + 1)
                }
            } else if let Some(basis) = resolve(item_style.flex_basis, available_height.unwrap_or(0.0))
            {
                basis
            } else if let Some(height) = resolve(item_style.height, available_height.unwrap_or(0.0)) {
                content_from_specified(
                    &item_style,
                    height,
                    used_padding(&item_style, content_width).vertical_f32()
                        + border_widths(&item_style).vertical_f32(),
                )
            } else {
                self.intrinsic_height(*item, content_width, depth + 1)
            };
            let item_padding = used_padding(&item_style, content_width);
            let item_border = border_widths(&item_style);
            let outer = if row {
                base + margins.horizontal_f32()
                    + item_padding.horizontal_f32()
                    + item_border.horizontal_f32()
            } else {
                base + margins.vertical_f32()
                    + item_padding.vertical_f32()
                    + item_border.vertical_f32()
            };
            bases.push((*item, base, outer));
        }
        let main_size = if row {
            content_width
        } else {
            available_height.unwrap_or_else(|| {
                bases.iter().map(|(_, _, outer)| *outer).sum::<f32>()
                    + gap_main * bases.len().saturating_sub(1) as f32
            })
        };

        let mut lines: Vec<Vec<usize>> = Vec::new();
        if row && !matches!(style.flex_wrap, FlexWrap::NoWrap) {
            let mut current: Vec<usize> = Vec::new();
            let mut used = 0.0;
            for (index, (_, _, outer)) in bases.iter().enumerate() {
                let extra = if current.is_empty() {
                    *outer
                } else {
                    gap_main + *outer
                };
                if !current.is_empty() && used + extra > main_size + 0.01 {
                    lines.push(std::mem::take(&mut current));
                    used = *outer;
                    current.push(index);
                } else {
                    used += extra;
                    current.push(index);
                }
            }
            if !current.is_empty() {
                lines.push(current);
            }
        } else {
            lines.push((0..bases.len()).collect());
        }
        if matches!(style.flex_wrap, FlexWrap::WrapReverse) {
            lines.reverse();
        }

        // Distribute free main-axis space within every line.
        for line in &lines {
            let mut total_outer = 0.0f32;
            for (position, index) in line.iter().enumerate() {
                if let Some((_, _, outer)) = bases.get(*index) {
                    total_outer += *outer;
                    if position > 0 {
                        total_outer += gap_main;
                    }
                }
            }
            let free = main_size - total_outer;
            if free > 0.0 {
                let total_grow: f32 = line
                    .iter()
                    .filter_map(|index| bases.get(*index))
                    .map(|(item, _, _)| self.style_of(*item).flex_grow)
                    .sum();
                if total_grow > 0.0 {
                    for index in line {
                        if let Some((item, base, outer)) = bases.get_mut(*index) {
                            let grow = self.style_of(*item).flex_grow;
                            let addition = free * grow / total_grow;
                            *base += addition;
                            *outer += addition;
                        }
                    }
                }
            } else if free < 0.0 {
                let total_shrink: f32 = line
                    .iter()
                    .filter_map(|index| bases.get(*index))
                    .map(|(item, base, _)| self.style_of(*item).flex_shrink * base.max(0.0))
                    .sum();
                if total_shrink > 0.0 {
                    for index in line {
                        if let Some((item, base, outer)) = bases.get_mut(*index) {
                            let shrink = self.style_of(*item).flex_shrink;
                            let reduction = (-free) * shrink * base.max(0.0) / total_shrink;
                            let new_base = (*base - reduction).max(0.0);
                            *outer -= *base - new_base;
                            *base = new_base;
                        }
                    }
                }
            }
        }

        let mut line_sizes: Vec<f32> = Vec::new();
        for line in &lines {
            let mut cross = 0.0f32;
            for index in line {
                let Some((item, base_main, _)) = bases.get(*index) else {
                    continue;
                };
                let item_style = self.style_of(*item);
                let item_width = if row {
                    *base_main
                } else if let Some(width) = resolve(item_style.width, content_width) {
                    content_from_specified(
                        &item_style,
                        width,
                        used_padding(&item_style, content_width).horizontal_f32()
                            + border_widths(&item_style).horizontal_f32(),
                    )
                } else {
                    (content_width
                        - used_margins(&item_style, content_width).horizontal_f32())
                    .max(0.0)
                };
                let height = if let Some(height) = resolve(item_style.height, available_height.unwrap_or(0.0))
                {
                    content_from_specified(
                        &item_style,
                        height,
                        used_padding(&item_style, content_width).vertical_f32()
                            + border_widths(&item_style).vertical_f32(),
                    )
                } else {
                    self.intrinsic_height(*item, item_width.max(1.0), depth + 1)
                };
                let margins = used_margins(&item_style, content_width);
                let item_padding = used_padding(&item_style, content_width);
                let item_border = border_widths(&item_style);
                cross = cross.max(
                    height + margins.vertical_f32()
                        + item_padding.vertical_f32()
                        + item_border.vertical_f32(),
                );
            }
            line_sizes.push(cross);
        }

        let mut cursor_y = content_y;
        if !row {
            let used: f32 = bases.iter().map(|(_, _, outer)| *outer).sum::<f32>()
                + gap_main * bases.len().saturating_sub(1) as f32;
            let free = main_size - used;
            if free > 0.0 {
                let total_grow: f32 = bases
                    .iter()
                    .map(|(item, _, _)| self.style_of(*item).flex_grow)
                    .sum();
                if total_grow > 0.0 {
                    for (item, base, outer) in bases.iter_mut() {
                        let grow = self.style_of(*item).flex_grow;
                        let addition = free * grow / total_grow;
                        *base += addition;
                        *outer += addition;
                    }
                }
            } else if free < 0.0 {
                let total_shrink: f32 = bases
                    .iter()
                    .map(|(item, base, _)| self.style_of(*item).flex_shrink * base.max(0.0))
                    .sum();
                if total_shrink > 0.0 {
                    for (item, base, outer) in bases.iter_mut() {
                        let shrink = self.style_of(*item).flex_shrink;
                        let reduction = (-free) * shrink * base.max(0.0) / total_shrink;
                        let new_base = (*base - reduction).max(0.0);
                        *outer -= *base - new_base;
                        *base = new_base;
                    }
                }
            }
            let free = (main_size - bases.iter().map(|(_, _, outer)| *outer).sum::<f32>()
                - gap_main * bases.len().saturating_sub(1) as f32)
                .max(0.0);
            let (mut offset, between) = match style.justify_content {
                JustifyContent::FlexStart => (0.0, 0.0),
                JustifyContent::FlexEnd => (free, 0.0),
                JustifyContent::Center => (free / 2.0, 0.0),
                JustifyContent::SpaceBetween if bases.len() > 1 => {
                    (0.0, free / (bases.len() - 1) as f32)
                }
                JustifyContent::SpaceAround => {
                    let between = free / bases.len() as f32;
                    (between / 2.0, between)
                }
                JustifyContent::SpaceEvenly => {
                    let between = free / (bases.len() + 1) as f32;
                    (between, between)
                }
                JustifyContent::SpaceBetween => (0.0, 0.0),
            };
            let order: Vec<usize> = if reverse {
                (0..bases.len()).rev().collect()
            } else {
                (0..bases.len()).collect()
            };
            let order_len = order.len();
            for (position, index) in order.into_iter().enumerate() {
                let Some((item, base_main, _)) = bases.get(index) else {
                    continue;
                };
                let item_style = self.style_of(*item);
                let margins = used_margins(&item_style, content_width);
                let height = *base_main;
                let hint_width = if resolve(item_style.width, content_width).is_none() {
                    Some(
                        (content_width
                            - margins.horizontal_f32()
                            - used_padding(&item_style, content_width).horizontal_f32()
                            - border_widths(&item_style).horizontal_f32())
                        .max(0.0),
                    )
                } else {
                    None
                };
                self.layout_box(
                    *item,
                    content_x,
                    cursor_y + offset,
                    content_width,
                    available_height,
                    SizeHint {
                        width: hint_width,
                        height: Some(height),
                    },
                    false,
                    depth + 1,
                );
                if let Some(layout_box) = self.boxes.get(item.index()) {
                    cursor_y += layout_box.margin_box().height + between;
                    if position + 1 < order_len {
                        cursor_y += gap_main;
                    }
                }
                offset = 0.0;
            }
            return (cursor_y - content_y).max(0.0);
        }

        let total_cross: f32 = line_sizes.iter().sum::<f32>()
            + gap_cross * lines.len().saturating_sub(1) as f32;
        let extra_cross = available_height
            .map(|height| (height - total_cross).max(0.0))
            .unwrap_or(0.0);
        let (cross_start, cross_extra) = if lines.len() > 1 {
            match style.align_content {
                crate::style::AlignContent::FlexStart | crate::style::AlignContent::Stretch => {
                    (0.0, 0.0)
                }
                crate::style::AlignContent::FlexEnd => (extra_cross, 0.0),
                crate::style::AlignContent::Center => (extra_cross / 2.0, 0.0),
                crate::style::AlignContent::SpaceBetween => {
                    (0.0, extra_cross / (lines.len() - 1) as f32)
                }
                crate::style::AlignContent::SpaceAround => {
                    let between = extra_cross / lines.len() as f32;
                    (between / 2.0, between)
                }
            }
        } else {
            (0.0, 0.0)
        };
        let mut cursor_y = content_y + cross_start;
        let mut used_height = 0.0f32;
        for (line_index, line) in lines.iter().enumerate() {
            let line_cross = line_sizes.get(line_index).copied().unwrap_or(0.0);
            let mut outer_total = 0.0;
            for (position, index) in line.iter().enumerate() {
                if let Some((_, _, outer)) = bases.get(*index) {
                    outer_total += *outer;
                    if position > 0 {
                        outer_total += gap_main;
                    }
                }
            }
            let free = (main_size - outer_total).max(0.0);
            let (offset, between) = match style.justify_content {
                JustifyContent::FlexStart => (0.0, 0.0),
                JustifyContent::FlexEnd => (free, 0.0),
                JustifyContent::Center => (free / 2.0, 0.0),
                JustifyContent::SpaceBetween if line.len() > 1 => {
                    (0.0, free / (line.len() - 1) as f32)
                }
                JustifyContent::SpaceAround => {
                    let between = free / line.len() as f32;
                    (between / 2.0, between)
                }
                JustifyContent::SpaceEvenly => {
                    let between = free / (line.len() + 1) as f32;
                    (between, between)
                }
                JustifyContent::SpaceBetween => (0.0, 0.0),
            };
            let mut cursor_x = content_x + offset;
            let indices: Vec<usize> = if reverse {
                line.iter().rev().copied().collect()
            } else {
                line.clone()
            };
            for (position, index) in indices.iter().enumerate() {
                let Some((item, base_main, _)) = bases.get(*index) else {
                    continue;
                };
                let item_style = self.style_of(*item);
                let margins = used_margins(&item_style, content_width);
                let align = match item_style.align_self {
                    AlignSelf::Auto => style.align_items,
                    AlignSelf::Stretch => AlignItems::Stretch,
                    AlignSelf::FlexStart => AlignItems::FlexStart,
                    AlignSelf::FlexEnd => AlignItems::FlexEnd,
                    AlignSelf::Center => AlignItems::Center,
                };
                let item_height = if let Some(height) = resolve(item_style.height, available_height.unwrap_or(0.0)) {
                    content_from_specified(
                        &item_style,
                        height,
                        used_padding(&item_style, content_width).vertical_f32()
                            + border_widths(&item_style).vertical_f32(),
                    )
                } else {
                    self.intrinsic_height(*item, base_main.max(1.0), depth + 1)
                };
                let stretch = matches!(align, AlignItems::Stretch)
                    && resolve(item_style.height, available_height.unwrap_or(0.0)).is_none();
                let extra_v = used_padding(&item_style, content_width).vertical_f32()
                    + border_widths(&item_style).vertical_f32();
                let hint_height = if stretch {
                    Some((line_cross - margins.vertical_f32() - extra_v).max(0.0))
                } else {
                    Some(item_height)
                };
                let cross_offset = if stretch {
                    0.0
                } else {
                    let space = (line_cross - item_height - margins.vertical_f32()).max(0.0);
                    match align {
                        AlignItems::FlexStart | AlignItems::Stretch => 0.0,
                        AlignItems::FlexEnd => space,
                        AlignItems::Center => space / 2.0,
                    }
                };
                self.layout_box(
                    *item,
                    cursor_x,
                    cursor_y + cross_offset,
                    content_width,
                    available_height,
                    SizeHint {
                        width: Some(*base_main),
                        height: hint_height,
                    },
                    false,
                    depth + 1,
                );
                if let Some(layout_box) = self.boxes.get(item.index()) {
                    cursor_x += layout_box.margin_box().width
                        + if position + 1 < indices.len() { gap_main + between } else { 0.0 };
                } else {
                    cursor_x += *base_main;
                }
            }
            cursor_y += line_cross;
            used_height += line_cross;
            if line_index + 1 < lines.len() {
                cursor_y += gap_cross + cross_extra;
                used_height += gap_cross + cross_extra;
            }
        }
        used_height
    }

    fn layout_grid(
        &mut self,
        id: BoxId,
        style: &ComputedStyle,
        content_x: f32,
        content_y: f32,
        content_width: f32,
        available_height: Option<f32>,
        depth: usize,
    ) -> f32 {
        if matches!(style.grid_auto_flow, GridAutoFlow::Column) {
            self.fallback(id, "grid-auto-flow: column is not implemented; row flow is used");
        }
        let children = self.boxes[id.index()].children.clone();
        let mut items = Vec::new();
        for child in children {
            let text_contents = self
                .boxes
                .get(child.index())
                .filter(|layout_box| matches!(layout_box.kind, BoxKind::Text))
                .and_then(|layout_box| layout_box.text.as_ref())
                .map(|run| run.text.trim().to_owned());
            if let Some(text) = text_contents {
                if !text.is_empty() {
                    self.fallback(
                        child,
                        "text directly inside a flex or grid container is ignored; wrap it in an element",
                    );
                }
                continue;
            }
            let child_style = self.style_of(child);
            if child_style.position.is_out_of_flow() {
                self.static_positions.insert(child, (content_x, content_y));
                self.absolute_queue.push(child);
                continue;
            }
            items.push(child);
        }
        let mut columns = style.grid_template_columns.clone();
        if columns.is_empty() {
            columns.push(TrackSize::Auto);
        }
        let column_count = columns.len().max(1);
        let gap_x = resolve(style.column_gap, content_width).unwrap_or(0.0);
        let gap_y = resolve(style.row_gap, content_width).unwrap_or(0.0);
        let mut placed: Vec<(BoxId, usize, usize, usize, usize)> = Vec::new();
        let mut occupied: std::collections::BTreeSet<(usize, usize)> = std::collections::BTreeSet::new();
        let mut pending: Vec<BoxId> = Vec::new();
        for item in items {
            let item_style = self.style_of(item);
            let column = resolve_placement(item_style.grid_column.start, item_style.grid_column.end, column_count);
            let row = resolve_placement(
                item_style.grid_row.start,
                item_style.grid_row.end,
                MAX_GRID_TRACKS,
            );
            if let (Some(column_start), Some(row_start)) = (column.0, row.0) {
                let span = column.1.min(column_count.saturating_sub(column_start).max(1));
                let row_span = row.1.max(1).min(MAX_GRID_TRACKS);
                let mut collision = false;
                for row_index in row_start..row_start + row_span {
                    for column_index in column_start..column_start + span {
                        if occupied.contains(&(row_index, column_index)) {
                            collision = true;
                        }
                    }
                }
                if collision {
                    self.fallback(item, "explicit grid placement overlaps; the item is auto-placed");
                    pending.push(item);
                    continue;
                }
                for row_index in row_start..row_start + row_span {
                    for column_index in column_start..column_start + span {
                        occupied.insert((row_index, column_index));
                    }
                }
                placed.push((item, column_start, span, row_start, row_span));
            } else {
                pending.push(item);
            }
        }
        for item in pending {
            let item_style = self.style_of(item);
            let column = resolve_placement(item_style.grid_column.start, item_style.grid_column.end, column_count);
            let row = resolve_placement(
                item_style.grid_row.start,
                item_style.grid_row.end,
                MAX_GRID_TRACKS,
            );
            let span = column.1.min(column_count).max(1);
            let row_span = row.1.max(1).min(MAX_GRID_TRACKS);
            let mut row = 0usize;
            loop {
                let mut found = None;
                for column_start in 0..=column_count.saturating_sub(span) {
                    let mut free = true;
                    for row_index in row..row + row_span {
                        for column_index in column_start..column_start + span {
                            if occupied.contains(&(row_index, column_index)) {
                                free = false;
                            }
                        }
                    }
                    if free {
                        found = Some(column_start);
                        break;
                    }
                }
                if let Some(column_start) = found {
                    for row_index in row..row + row_span {
                        for column_index in column_start..column_start + span {
                            occupied.insert((row_index, column_index));
                        }
                    }
                    placed.push((item, column_start, span, row, row_span));
                    break;
                }
                row = row.saturating_add(1);
                if row > 10_000 {
                    self.fallback(item, "grid auto-placement aborted after 10000 rows");
                    break;
                }
            }
        }

        let mut row_count = placed
            .iter()
            .map(|(_, _, _, row, span)| row + span)
            .max()
            .unwrap_or(1)
            .max(style.grid_template_rows.len().max(1));
        if row_count > MAX_GRID_TRACKS {
            self.fallback(
                id,
                format!("grid has {row_count} rows; limiting to {MAX_GRID_TRACKS}"),
            );
            row_count = MAX_GRID_TRACKS;
        }
        let mut column_widths = vec![0.0f32; column_count];
        let mut fraction_columns = Vec::new();
        for (index, track) in columns.iter().enumerate() {
            match track {
                TrackSize::Fixed(dimension) => {
                    if let Some(value) = resolve(*dimension, content_width) {
                        column_widths[index] = value.max(0.0);
                    }
                }
                TrackSize::Fraction(_) => fraction_columns.push(index),
                TrackSize::Auto => {
                    let mut width = 0.0f32;
                    for (item, column, span, _, _) in &placed {
                        if *column == index && *span == 1 {
                            let item_style = self.style_of(*item);
                            let margins = used_margins(&item_style, content_width);
                            let padding = used_padding(&item_style, content_width);
                            let border = border_widths(&item_style);
                            width = width.max(
                                self.max_content_width(*item, content_width, depth + 1)
                                    + margins.horizontal_f32()
                                    + padding.horizontal_f32()
                                    + border.horizontal_f32(),
                            );
                        }
                    }
                    column_widths[index] = width;
                }
            }
        }
        if !fraction_columns.is_empty() {
            let used: f32 = column_widths.iter().sum::<f32>()
                + gap_x * column_count.saturating_sub(1) as f32;
            let free = (content_width - used).max(0.0);
            let total_fr: f32 = fraction_columns
                .iter()
                .filter_map(|index| match columns.get(*index) {
                    Some(TrackSize::Fraction(fr)) => Some(*fr),
                    _ => None,
                })
                .sum();
            if total_fr > 0.0 {
                for index in fraction_columns {
                    if let Some(TrackSize::Fraction(fr)) = columns.get(index) {
                        column_widths[index] = free * fr / total_fr;
                    }
                }
            }
        }

        let mut rows = style.grid_template_rows.clone();
        while rows.len() < row_count {
            rows.push(TrackSize::Auto);
        }
        let definite_height = available_height;
        let mut row_heights = vec![0.0f32; row_count];
        let mut fraction_rows = Vec::new();
        for (index, track) in rows.iter().enumerate() {
            match track {
                TrackSize::Fixed(dimension) => {
                    if let Some(value) = resolve(*dimension, definite_height.unwrap_or(0.0)) {
                        row_heights[index] = value.max(0.0);
                    }
                }
                TrackSize::Fraction(_) => {
                    if definite_height.is_some() {
                        fraction_rows.push(index);
                    }
                }
                TrackSize::Auto => {
                    let mut height = 0.0f32;
                    for (item, _, _, row, span) in &placed {
                        if *row == index && *span == 1 {
                            let item_style = self.style_of(*item);
                            let margins = used_margins(&item_style, content_width);
                            let padding = used_padding(&item_style, content_width);
                            let border = border_widths(&item_style);
                            height = height.max(
                                self.intrinsic_height(*item, content_width, depth + 1)
                                    + margins.vertical_f32()
                                    + padding.vertical_f32()
                                    + border.vertical_f32(),
                            );
                        }
                    }
                    row_heights[index] = height;
                }
            }
        }
        if !fraction_rows.is_empty() {
            let used: f32 = row_heights.iter().sum::<f32>()
                + gap_y * row_count.saturating_sub(1) as f32;
            let free = (definite_height.unwrap_or(0.0) - used).max(0.0);
            let total_fr: f32 = fraction_rows
                .iter()
                .filter_map(|index| match rows.get(*index) {
                    Some(TrackSize::Fraction(fr)) => Some(*fr),
                    _ => None,
                })
                .sum();
            if total_fr > 0.0 {
                for index in fraction_rows {
                    if let Some(TrackSize::Fraction(fr)) = rows.get(index) {
                        row_heights[index] = free * fr / total_fr;
                    }
                }
            }
        }

        let mut column_offsets = vec![0.0f32; column_count];
        let mut cursor = 0.0f32;
        for index in 0..column_count {
            column_offsets[index] = cursor;
            cursor += column_widths[index] + gap_x;
        }
        let mut row_offsets = vec![0.0f32; row_count];
        cursor = 0.0;
        for index in 0..row_count {
            row_offsets[index] = cursor;
            cursor += row_heights[index] + gap_y;
        }

        for (item, column, span, row, row_span) in placed {
            let item_style = self.style_of(item);
            let margins = used_margins(&item_style, content_width);
            let padding = used_padding(&item_style, content_width);
            let border = border_widths(&item_style);
            let cell_x = content_x + column_offsets.get(column).copied().unwrap_or(0.0);
            let cell_y = content_y + row_offsets.get(row).copied().unwrap_or(0.0);
            let cell_width: f32 = (0..span)
                .filter_map(|offset| column_widths.get(column + offset))
                .copied()
                .sum::<f32>()
                + gap_x * span.saturating_sub(1) as f32;
            let cell_height: f32 = (0..row_span)
                .filter_map(|offset| row_heights.get(row + offset))
                .copied()
                .sum::<f32>()
                + gap_y * row_span.saturating_sub(1) as f32;
            let extra_h = padding.horizontal_f32() + border.horizontal_f32();
            let extra_v = padding.vertical_f32() + border.vertical_f32();
            let hint_width = if resolve(item_style.width, content_width).is_none() {
                Some((cell_width - margins.horizontal_f32() - extra_h).max(0.0))
            } else {
                None
            };
            let hint_height = if resolve(item_style.height, available_height.unwrap_or(0.0)).is_none() {
                Some((cell_height - margins.vertical_f32() - extra_v).max(0.0))
            } else {
                None
            };
            self.layout_box(
                item,
                cell_x,
                cell_y,
                cell_width.max(1.0),
                available_height,
                SizeHint {
                    width: hint_width,
                    height: hint_height,
                },
                false,
                depth + 1,
            );
        }

        row_heights.iter().sum::<f32>()
            + gap_y * row_count.saturating_sub(1) as f32
    }

    fn absolute_containing_block(&self, id: BoxId) -> Rect {
        let style = self.style_of(id);
        if matches!(style.position, Position::Fixed) {
            return Rect::from_size(self.viewport.width, self.viewport.height);
        }
        let Some(layout_box) = self.boxes.get(id.index()) else {
            return Rect::from_size(self.viewport.width, self.viewport.height);
        };
        for ancestor in self.dom.ancestors(layout_box.dom) {
            if !self.dom.is_element(ancestor) {
                continue;
            }
            let ancestor_style = self
                .styles
                .get(ancestor.index())
                .and_then(Option::as_ref)
                .cloned()
                .unwrap_or_default();
            if ancestor_style.position.is_positioned() {
                if let Some(ancestor_box) = self
                    .box_for_node
                    .get(ancestor.index())
                    .copied()
                    .flatten()
                    .and_then(|box_id| self.boxes.get(box_id.index()))
                {
                    return ancestor_box.padding_box();
                }
            }
        }
        Rect::from_size(self.viewport.width, self.viewport.height)
    }

    fn process_absolute(&mut self, depth: usize) {
        let mut index = 0usize;
        while index < self.absolute_queue.len() {
            let id = self.absolute_queue[index];
            index += 1;
            let style = self.style_of(id);
            let containing = self.absolute_containing_block(id);
            let padding = used_padding(&style, containing.width);
            let border = border_widths(&style);
            let margin = used_margins(&style, containing.width);
            let extra_h = padding.horizontal_f32() + border.horizontal_f32();
            let extra_v = padding.vertical_f32() + border.vertical_f32();
            let left = resolve(style.inset_left, containing.width);
            let right = resolve(style.inset_right, containing.width);
            let top = resolve(style.inset_top, containing.height);
            let bottom = resolve(style.inset_bottom, containing.height);
            let specified_width = resolve(style.width, containing.width);
            let specified_height = resolve(style.height, containing.height);
            let content_width = if let Some(width) = specified_width {
                content_from_specified(&style, width, extra_h)
            } else if let (Some(left), Some(right)) = (left, right) {
                (containing.width - left - right - extra_h - margin.horizontal_f32()).max(0.0)
            } else {
                let available = (containing.width - margin.horizontal_f32()).max(0.0);
                self.max_content_width(id, available, depth + 1)
                    .min(available)
            };
            let content_height = if let Some(height) = specified_height {
                content_from_specified(&style, height, extra_v)
            } else if let (Some(top), Some(bottom)) = (top, bottom) {
                (containing.height - top - bottom - extra_v - margin.vertical_f32()).max(0.0)
            } else {
                -1.0
            };
            let outer_width = content_width + extra_h + margin.horizontal_f32();
            let x = if let Some(left) = left {
                containing.x + left
            } else if let Some(right) = right {
                containing.x + containing.width - right - outer_width
            } else {
                self.static_positions.get(&id).map(|position| position.0).unwrap_or(containing.x)
            };
            let y = if let Some(top) = top {
                containing.y + top
            } else if let (Some(bottom), true) = (bottom, content_height >= 0.0) {
                containing.y + containing.height
                    - bottom
                    - content_height
                    - extra_v
                    - margin.vertical_f32()
            } else {
                self.static_positions.get(&id).map(|position| position.1).unwrap_or(containing.y)
            };
            self.layout_box(
                id,
                x,
                y,
                containing.width,
                Some(containing.height),
                SizeHint {
                    width: Some(content_width),
                    height: if content_height >= 0.0 {
                        Some(content_height)
                    } else {
                        None
                    },
                },
                false,
                depth + 1,
            );
        }
    }

    /// Containing block for a relatively positioned box: the content box of
    /// the nearest block-container ancestor, or the viewport for the root.
    /// Height is only definite when that ancestor has a definite height.
    fn relative_containing_block(&self, id: BoxId) -> (f32, Option<f32>) {
        let Some(layout_box) = self.boxes.get(id.index()) else {
            return (self.viewport.width, Some(self.viewport.height));
        };
        for ancestor in self.dom.ancestors(layout_box.dom) {
            if !self.dom.is_element(ancestor) {
                continue;
            }
            let Some(ancestor_box_id) = self
                .box_for_node
                .get(ancestor.index())
                .copied()
                .flatten()
            else {
                continue;
            };
            let Some(ancestor_box) = self.boxes.get(ancestor_box_id.index()) else {
                continue;
            };
            let ancestor_style = self
                .styles
                .get(ancestor.index())
                .and_then(Option::as_ref);
            if ancestor_style.is_some_and(|style| {
                matches!(style.display, Display::Inline | Display::None)
            }) {
                continue;
            }
            let height = if self
                .definite_heights
                .get(ancestor_box_id.index())
                .copied()
                .unwrap_or(false)
            {
                Some(ancestor_box.content.height)
            } else {
                None
            };
            return (ancestor_box.content.width, height);
        }
        (self.viewport.width, Some(self.viewport.height))
    }

    fn apply_relative_offsets(&mut self) {
        for index in 0..self.boxes.len() {
            let id = BoxId::new(index);
            let style = self.style_of(id);
            if !matches!(style.position, Position::Relative) {
                continue;
            }
            let (block_width, block_height) = self.relative_containing_block(id);
            let right = resolve_inset(style.inset_right, Some(block_width));
            let left = resolve_inset(style.inset_left, Some(block_width));
            let bottom = resolve_inset(style.inset_bottom, block_height);
            let top = resolve_inset(style.inset_top, block_height);
            let dx = left.unwrap_or_else(|| right.map_or(0.0, |value| -value));
            let dy = top.unwrap_or_else(|| bottom.map_or(0.0, |value| -value));
            if dx != 0.0 || dy != 0.0 {
                self.shift_subtree(id, dx, dy);
            }
        }
    }


    fn collect_inline(
        &mut self,
        id: BoxId,
        ancestors: &mut Vec<BoxId>,
        pieces: &mut Vec<Piece>,
        pending_space: &mut bool,
        available_width: f32,
        depth: usize,
    ) {
        if depth > 128 {
            self.fallback(id, "inline nesting exceeded 128 levels");
            return;
        }
        let is_text = self
            .boxes
            .get(id.index())
            .is_some_and(|layout_box| matches!(layout_box.kind, BoxKind::Text));
        if is_text {
            let Some(run) = self
                .boxes
                .get(id.index())
                .and_then(|layout_box| layout_box.text.clone())
            else {
                return;
            };
            let text = transform_text(&run.text, run.style.text_transform);
            match run.style.white_space {
                WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => {
                    let break_spaces = run.style.white_space == WhiteSpace::BreakSpaces;
                    let space_width = measure_space(self.measurer, &run.style);
                    let normalized = normalize_line_endings(&text);
                    let mut chunk = String::new();
                    let mut chunk_whitespace = false;
                    for character in normalized.chars() {
                        if character == '\n' {
                            if !chunk.is_empty() {
                                let finished = std::mem::take(&mut chunk);
                                self.push_preserved_chunk(
                                    id,
                                    ancestors,
                                    pieces,
                                    finished,
                                    chunk_whitespace,
                                    &run.style,
                                    space_width,
                                );
                            }
                            self.push_break_piece(
                                id,
                                ancestors,
                                pieces,
                                run.style.white_space,
                                run.style.line_height.max(1.0),
                            );
                            *pending_space = false;
                            continue;
                        }
                        let is_whitespace = character == ' ' || character == '\t';
                        if break_spaces {
                            if is_whitespace {
                                if !chunk.is_empty() {
                                    let finished = std::mem::take(&mut chunk);
                                    self.push_preserved_chunk(
                                        id,
                                        ancestors,
                                        pieces,
                                        finished,
                                        false,
                                        &run.style,
                                        space_width,
                                    );
                                }
                                self.push_preserved_chunk(
                                    id,
                                    ancestors,
                                    pieces,
                                    character.to_string(),
                                    true,
                                    &run.style,
                                    space_width,
                                );
                            } else {
                                chunk_whitespace = false;
                                chunk.push(character);
                            }
                            continue;
                        }
                        if !chunk.is_empty() && is_whitespace != chunk_whitespace {
                            let finished = std::mem::take(&mut chunk);
                            self.push_preserved_chunk(
                                id,
                                ancestors,
                                pieces,
                                finished,
                                chunk_whitespace,
                                &run.style,
                                space_width,
                            );
                        }
                        if chunk.is_empty() {
                            chunk_whitespace = is_whitespace;
                        }
                        chunk.push(character);
                    }
                    if !chunk.is_empty() {
                        self.push_preserved_chunk(
                            id,
                            ancestors,
                            pieces,
                            chunk,
                            chunk_whitespace,
                            &run.style,
                            space_width,
                        );
                    }
                    return;
                }
                WhiteSpace::PreLine => {
                    let normalized = normalize_line_endings(&text);
                    let space_metrics = self.measure(" ", &run.style);
                    let mut space_pending = *pending_space;
                    for (segment_index, segment) in normalized.split('\n').enumerate() {
                        if segment_index > 0 {
                            self.push_break_piece(
                                id,
                                ancestors,
                                pieces,
                                run.style.white_space,
                                run.style.line_height.max(1.0),
                            );
                            space_pending = false;
                        }
                        let (words, leading, trailing) = tokenize_words(segment);
                        if words.is_empty() {
                            if leading || trailing || !segment.is_empty() {
                                space_pending = true;
                            }
                            continue;
                        }
                        for (index, word) in words.into_iter().enumerate() {
                            let metrics = self.measure(&word, &run.style);
                            let space_before = space_pending || index > 0;
                            let mut width = metrics.width;
                            if space_before {
                                width += space_metrics.width;
                            }
                            pieces.push(Piece {
                                kind: PieceKind::Text,
                                owner: id,
                                ancestors: ancestors.clone(),
                                text: word,
                                width,
                                space_width: space_metrics.width,
                                space_before,
                                height: metrics.height.max(run.style.line_height),
                                metrics,
                                white_space: run.style.white_space,
                                overflow_wrap: run.style.overflow_wrap,
                                word_break: run.style.word_break,
                                join_without_space: false,
                                is_whitespace: false,
                                tab_style: None,
                                contains_tab: false,
                                metrics_pending: false,
                                atomic_origin: None,
                                atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
                            });
                        }
                        space_pending = trailing;
                    }
                    *pending_space = space_pending;
                    return;
                }
                WhiteSpace::Normal | WhiteSpace::NoWrap => {
                    let (words, leading, trailing) = tokenize_words(&text);
                    if words.is_empty() {
                        if leading || trailing || !run.text.is_empty() {
                            *pending_space = true;
                        }
                        return;
                    }
                    let space_metrics = self.measure(" ", &run.style);
                    for (index, word) in words.into_iter().enumerate() {
                        let metrics = self.measure(&word, &run.style);
                        let space_before = *pending_space || index > 0;
                        let mut width = metrics.width;
                        if space_before {
                            width += space_metrics.width;
                        }
                        pieces.push(Piece {
                            kind: PieceKind::Text,
                            owner: id,
                            ancestors: ancestors.clone(),
                            text: word,
                            width,
                            space_width: space_metrics.width,
                            space_before,
                            height: metrics.height.max(run.style.line_height),
                            metrics,
                            white_space: run.style.white_space,
                            overflow_wrap: run.style.overflow_wrap,
                            word_break: run.style.word_break,
                            join_without_space: false,
                            is_whitespace: false,
                            tab_style: None,
                            contains_tab: false,
                            metrics_pending: false,
                            atomic_origin: None,
                            atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
                        });
                    }
                    *pending_space = trailing;
                    return;
                }
            }
        }

        let style = self.style_of(id);
        if matches!(style.display, Display::None) {
            return;
        }
        if style.position.is_out_of_flow() {
            // Absolute descendants of inline elements leave the inline run and
            // are laid out in the final absolute pass.
            self.static_positions.entry(id).or_insert((0.0, 0.0));
            self.absolute_queue.push(id);
            return;
        }
        if self
            .dom
            .node(self.boxes[id.index()].dom)
            .and_then(|node| node.local_name())
            .is_some_and(|name| name.eq_ignore_ascii_case("br"))
        {
            pieces.push(Piece {
                kind: PieceKind::Break,
                owner: id,
                ancestors: ancestors.clone(),
                text: String::new(),
                width: 0.0,
                space_width: 0.0,
                space_before: false,
                height: 0.0,
                metrics: TextMetrics {
                    width: 0.0,
                    height: 0.0,
                    ascent: 0.0,
                    descent: 0.0,
                },
                white_space: WhiteSpace::Normal,
                overflow_wrap: OverflowWrap::Normal,
                word_break: WordBreak::Normal,
                join_without_space: false,
                is_whitespace: true,
                tab_style: None,
                contains_tab: false,
                metrics_pending: false,
                atomic_origin: None,
                atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
            });
            *pending_space = false;
            return;
        }
        if matches!(style.display, Display::Inline) {
            let padding = used_padding(&style, available_width);
            let border = border_widths(&style);
            let margin = used_margins(&style, available_width);
            if let Some(layout_box) = self.boxes.get_mut(id.index()) {
                layout_box.padding = padding;
                layout_box.border = border;
                layout_box.margin = margin;
            }
            let extra_left = margin.left + border.left + padding.left;
            let extra_right = margin.right + border.right + padding.right;
            let line_height = style.line_height.to_px(style.font_size).max(1.0);
            self.inline_boxes.insert(id);
            if extra_left > 0.0 {
                pieces.push(Piece {
                    kind: PieceKind::Space,
                    owner: id,
                    ancestors: ancestors.clone(),
                    text: String::new(),
                        width: extra_left,
                    space_width: 0.0,
                    space_before: *pending_space,
                    height: line_height,
                    metrics: TextMetrics {
                        width: 0.0,
                        height: 0.0,
                        ascent: 0.0,
                        descent: 0.0,
                    },
                    white_space: style.white_space,
                    overflow_wrap: style.overflow_wrap,
                    word_break: style.word_break,
                    join_without_space: false,
                    is_whitespace: false,
                    tab_style: None,
                    contains_tab: false,
                    metrics_pending: false,
                    atomic_origin: None,
                    atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
                });
            }
            let before = pieces.len();
            ancestors.push(id);
            let children = self.boxes[id.index()].children.clone();
            for child in children {
                self.collect_inline(
                    child,
                    ancestors,
                    pieces,
                    pending_space,
                    available_width,
                    depth + 1,
                );
            }
            ancestors.pop();
            if pieces.len() == before && extra_right <= 0.0 && extra_left <= 0.0 {
                pieces.push(Piece {
                    kind: PieceKind::Space,
                    owner: id,
                    ancestors: ancestors.clone(),
                    text: String::new(),
                        width: 0.0,
                    space_width: 0.0,
                    space_before: *pending_space,
                    height: line_height,
                    metrics: TextMetrics {
                        width: 0.0,
                        height: 0.0,
                        ascent: 0.0,
                        descent: 0.0,
                    },
                    white_space: style.white_space,
                    overflow_wrap: style.overflow_wrap,
                    word_break: style.word_break,
                    join_without_space: false,
                    is_whitespace: false,
                    tab_style: None,
                    contains_tab: false,
                    metrics_pending: false,
                    atomic_origin: None,
                    atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
                });
            }
            if extra_right > 0.0 {
                pieces.push(Piece {
                    kind: PieceKind::Space,
                    owner: id,
                    ancestors: ancestors.clone(),
                    text: String::new(),
                        width: extra_right,
                    space_width: 0.0,
                    space_before: false,
                    height: line_height,
                    metrics: TextMetrics {
                        width: 0.0,
                        height: 0.0,
                        ascent: 0.0,
                        descent: 0.0,
                    },
                    white_space: style.white_space,
                    overflow_wrap: style.overflow_wrap,
                    word_break: style.word_break,
                    join_without_space: false,
                    is_whitespace: false,
                    tab_style: None,
                    contains_tab: false,
                    metrics_pending: false,
                    atomic_origin: None,
                    atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
                });
            }
            return;
        }

        // Inline-block, flex, grid, image: atomic inline-level box.
        self.layout_box(
            id,
            0.0,
            0.0,
            available_width,
            None,
            SizeHint::default(),
            false,
            depth + 1,
        );
        let layout_box = match self.boxes.get(id.index()) {
            Some(layout_box) => layout_box,
            None => return,
        };
        let outer = layout_box.margin_box();
        let width = outer.width.max(0.0);
        let height = outer.height.max(0.0);
        pieces.push(Piece {
            kind: PieceKind::Atomic,
            owner: id,
            ancestors: ancestors.clone(),
            text: String::new(),
            width,
            space_width: 0.0,
            space_before: *pending_space,
            height: height.max(1.0),
            metrics: TextMetrics {
                width: 0.0,
                height: 0.0,
                ascent: 0.0,
                descent: 0.0,
            },
            white_space: style.white_space,
            overflow_wrap: style.overflow_wrap,
            word_break: style.word_break,
            join_without_space: false,
            is_whitespace: false,
            tab_style: None,
            contains_tab: false,
            metrics_pending: false,
            atomic_origin: Some((outer.x, outer.y)),
            atomic_outer: outer,
        });
        *pending_space = false;
    }

    #[allow(clippy::too_many_arguments)]
    fn push_preserved_chunk(
        &self,
        id: BoxId,
        ancestors: &[BoxId],
        pieces: &mut Vec<Piece>,
        text: String,
        is_whitespace: bool,
        style: &TextStyle,
        space_width: f32,
    ) {
        let metrics = self.measure(&text, style);
        let contains_tab = text.contains('\t');
        pieces.push(Piece {
            kind: PieceKind::Text,
            owner: id,
            ancestors: ancestors.to_vec(),
            text,
            width: metrics.width,
            space_width,
            space_before: false,
            height: metrics.height.max(style.line_height),
            metrics,
            white_space: style.white_space,
            overflow_wrap: style.overflow_wrap,
            word_break: style.word_break,
            join_without_space: false,
            is_whitespace,
            tab_style: Some(style.clone()),
            contains_tab,
            metrics_pending: false,
            atomic_origin: None,
            atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
        });
    }

    fn push_break_piece(
        &self,
        id: BoxId,
        ancestors: &[BoxId],
        pieces: &mut Vec<Piece>,
        white_space: WhiteSpace,
        height: f32,
    ) {
        pieces.push(Piece {
            kind: PieceKind::Break,
            owner: id,
            ancestors: ancestors.to_vec(),
            text: String::new(),
            width: 0.0,
            space_width: 0.0,
            space_before: false,
            height,
            metrics: TextMetrics {
                width: 0.0,
                height: 0.0,
                ascent: 0.0,
                descent: 0.0,
            },
            white_space,
            overflow_wrap: OverflowWrap::Normal,
            word_break: WordBreak::Normal,
            join_without_space: false,
            is_whitespace: true,
            tab_style: None,
            contains_tab: false,
            metrics_pending: false,
            atomic_origin: None,
            atomic_outer: Rect::new(0.0, 0.0, 0.0, 0.0),
        });
    }

    fn resolve_tab_text(
        &self,
        text: &str,
        start_width: f32,
        space_width: f32,
        style: &TextStyle,
    ) -> (String, TextMetrics, f32) {
        let expanded = expand_tabs(text, start_width, space_width, style, self.measurer).into_owned();
        let metrics = self.measure(&expanded, style);
        let width = metrics.width.max(0.0);
        (expanded, metrics, width)
    }

    fn piece_text_style(&self, piece: &Piece) -> Option<&TextStyle> {
        self.boxes
            .get(piece.owner.index())
            .and_then(|layout_box| layout_box.text.as_ref())
            .map(|run| &run.style)
    }

    fn apply_piece_text_metrics(piece: &mut Piece, metrics: TextMetrics, style: &TextStyle) {
        piece.metrics = metrics;
        piece.width = metrics.width.max(0.0);
        piece.height = piece.height.max(metrics.height).max(style.line_height);
        piece.metrics_pending = false;
    }

    fn split_text_piece(
        &self,
        piece: Piece,
        cut: usize,
        style: &TextStyle,
        prefix_metrics: TextMetrics,
    ) -> (Piece, Piece) {
        let base_height = piece.height;
        let suffix_text = piece.text[cut..].to_owned();
        let mut prefix = piece;
        prefix.text.truncate(cut);
        prefix.metrics = prefix_metrics;
        prefix.width = prefix_metrics.width.max(0.0)
            + if prefix.space_before {
                prefix.space_width
            } else {
                0.0
            };
        prefix.height = base_height
            .max(prefix_metrics.height)
            .max(style.line_height);
        prefix.metrics_pending = false;
        prefix.contains_tab = false;
        let suffix = Piece {
            kind: prefix.kind,
            owner: prefix.owner,
            ancestors: prefix.ancestors.clone(),
            text: suffix_text,
            width: 0.0,
            space_width: prefix.space_width,
            space_before: false,
            height: base_height,
            metrics: TextMetrics {
                width: 0.0,
                height: 0.0,
                ascent: 0.0,
                descent: 0.0,
            },
            white_space: prefix.white_space,
            overflow_wrap: prefix.overflow_wrap,
            word_break: prefix.word_break,
            join_without_space: true,
            is_whitespace: false,
            tab_style: prefix.tab_style.clone(),
            contains_tab: false,
            metrics_pending: true,
            atomic_origin: prefix.atomic_origin,
            atomic_outer: prefix.atomic_outer,
        };
        (prefix, suffix)
    }

    fn layout_inline_run(
        &mut self,
        run: &[BoxId],
        x: f32,
        y: f32,
        available_width: f32,
        depth: usize,
    ) -> f32 {
        let align = run
            .first()
            .and_then(|id| self.boxes.get(id.index()))
            .and_then(|layout_box| self.dom.parent(layout_box.dom))
            .and_then(|parent| self.styles.get(parent.index()))
            .and_then(Option::as_ref)
            .map(|style| style.text_align)
            .unwrap_or(TextAlign::Left);
        let base_line_height = run
            .first()
            .and_then(|id| self.boxes.get(id.index()))
            .and_then(|_| run.first())
            .and_then(|id| self.styles.get(self.boxes[id.index()].dom.index()))
            .and_then(Option::as_ref)
            .map(|style| style.line_height.to_px(style.font_size))
            .unwrap_or(16.0);
        self.inline_boxes.clear();
        let mut pieces = Vec::new();
        let mut pending_space = false;
        let mut ancestors = Vec::new();
        for child in run {
            self.collect_inline(
                *child,
                &mut ancestors,
                &mut pieces,
                &mut pending_space,
                available_width,
                depth,
            );
        }
        let mut line: Vec<Piece> = Vec::new();
        let mut line_width = 0.0f32;
        let mut total_height = 0.0f32;
        let mut line_top = y;
        let mut line_height = base_line_height.max(1.0);
        let mut line_has_content = false;
        let mut pieces: VecDeque<Piece> = pieces.into();
        while let Some(mut piece) = pieces.pop_front() {
            if matches!(piece.kind, PieceKind::Break) {
                let height = line_height.max(base_line_height).max(piece.height);
                if !line.is_empty() {
                    self.place_inline_line(&mut line, x, line_top, available_width, align, height);
                    line.clear();
                }
                total_height += height;
                line_top += height;
                line_height = base_line_height.max(1.0);
                line_width = 0.0;
                line_has_content = false;
                continue;
            }
            // A split suffix carries its text but defers shaping until it is
            // either fully placed or actually broken. Intermediate suffixes
            // skipped while splitting a long token are never measured whole.
            let can_split_piece = matches!(piece.kind, PieceKind::Text)
                && matches!(
                    piece.white_space,
                    WhiteSpace::Normal
                        | WhiteSpace::PreLine
                        | WhiteSpace::PreWrap
                        | WhiteSpace::BreakSpaces
                )
                && !piece.is_whitespace
                && piece.text.chars().nth(1).is_some()
                && !piece.contains_tab;
            let mut pending_overflow: Option<bool> = None;
            let mut pending_fit_computed = false;
            let mut pending_fit: Option<(usize, TextMetrics)> = None;
            if piece.metrics_pending {
                let style = self.piece_text_style(&piece);
                let splittable = can_split_piece && style.is_some_and(text_breaks_enabled);
                if !splittable {
                    if let Some(style) = style {
                        let metrics = self.measure(&piece.text, style);
                        Self::apply_piece_text_metrics(&mut piece, metrics, style);
                    } else {
                        piece.metrics_pending = false;
                    }
                } else if let Some(style) = style {
                    let leading_trim = if line.is_empty() && piece.space_before {
                        piece.space_width
                    } else {
                        0.0
                    };
                    let budget = available_width - line_width + leading_trim;
                    let fitted = fitting_prefix_metrics(&piece.text, budget, style, self.measurer);
                    pending_fit = fitted;
                    pending_fit_computed = true;
                    match fitted {
                        Some((len, metrics)) if len == piece.text.len() => {
                            Self::apply_piece_text_metrics(&mut piece, metrics, style);
                        }
                        _ => pending_overflow = Some(true),
                    }
                }
            }
            let mut resolved_tab: Option<(String, TextMetrics, f32)> = None;
            let mut advance = piece.width;
            if piece.contains_tab {
                if let Some(style) = piece.tab_style.as_ref() {
                    let resolved =
                        self.resolve_tab_text(&piece.text, line_width, piece.space_width, style);
                    advance = resolved.2;
                    resolved_tab = Some(resolved);
                }
            }
            if line.is_empty() && piece.space_before {
                advance -= piece.space_width;
            }
            let overflow = match pending_overflow {
                Some(overflow) => overflow,
                None => line_width + advance > available_width + 0.01,
            };
            let should_wrap = if line.is_empty() {
                false
            } else {
                match piece.white_space {
                    WhiteSpace::NoWrap | WhiteSpace::Pre => false,
                    WhiteSpace::Normal | WhiteSpace::PreLine => overflow,
                    WhiteSpace::PreWrap => {
                        if piece.is_whitespace {
                            false
                        } else {
                            line_has_content && overflow
                        }
                    }
                    WhiteSpace::BreakSpaces => overflow,
                }
            };
            // Intra-word line breaking for overflow-wrap/word-break. Pieces that
            // fit unchanged never reach the splitting branches, preserving the
            // default layout exactly when the properties have default values.
            if can_split_piece {
                if let Some(style) = self.piece_text_style(&piece) {
                    if text_breaks_enabled(style) {
                        if should_wrap && word_break_fills_line(style) {
                            let occupied = line_width
                                + if piece.space_before {
                                    piece.space_width
                                } else {
                                    0.0
                                };
                            let budget = available_width - occupied;
                            let fit = if pending_fit_computed {
                                pending_fit
                            } else {
                                fitting_prefix_metrics(&piece.text, budget, style, self.measurer)
                            };
                            if let Some((cut, prefix_metrics)) = fit {
                                if cut > 0 && cut < piece.text.len() {
                                    let (prefix, suffix) =
                                        self.split_text_piece(piece, cut, style, prefix_metrics);
                                    pieces.push_front(suffix);
                                    pieces.push_front(prefix);
                                    continue;
                                }
                            }
                        } else if line.is_empty() && overflow && !should_wrap {
                            let fit = if pending_fit_computed {
                                pending_fit
                            } else {
                                fitting_prefix_metrics(
                                    &piece.text,
                                    available_width,
                                    style,
                                    self.measurer,
                                )
                            };
                            let cut = match fit {
                                Some((cut, prefix_metrics))
                                    if cut > 0 && cut < piece.text.len() =>
                                {
                                    Some((cut, prefix_metrics))
                                }
                                _ => {
                                    let first = first_scalar_len(&piece.text);
                                    if first > 0 && first < piece.text.len() {
                                        Some((first, self.measure(&piece.text[..first], style)))
                                    } else {
                                        None
                                    }
                                }
                            };
                            if let Some((cut, prefix_metrics)) = cut {
                                let (prefix, suffix) =
                                    self.split_text_piece(piece, cut, style, prefix_metrics);
                                pieces.push_front(suffix);
                                pieces.push_front(prefix);
                                continue;
                            }
                        }
                    }
                }
            }

            if should_wrap {
                let height = line_height.max(base_line_height);
                self.place_inline_line(&mut line, x, line_top, available_width, align, height);
                total_height += height;
                line_top += height;
                line.clear();
                line_width = 0.0;
                line_height = base_line_height.max(1.0);
                line_has_content = false;
                pieces.push_front(piece);
                continue;
            }
            let mut placed_piece = piece;
            if placed_piece.metrics_pending {
                if let Some((text, metrics, width)) = resolved_tab.take() {
                    placed_piece.text = text;
                    placed_piece.metrics = metrics;
                    placed_piece.width = width;
                    placed_piece.height = placed_piece.height.max(metrics.height);
                    placed_piece.metrics_pending = false;
                    advance = width;
                } else if let Some(style) = self.piece_text_style(&placed_piece) {
                    let metrics = self.measure(&placed_piece.text, style);
                    Self::apply_piece_text_metrics(&mut placed_piece, metrics, style);
                    advance = placed_piece.width;
                }
            }
            if let Some((text, metrics, width)) = resolved_tab {
                placed_piece.text = text;
                placed_piece.metrics = metrics;
                placed_piece.width = width;
                placed_piece.height = placed_piece.height.max(metrics.height);
            }
            line_height = line_height.max(placed_piece.height);
            line_width += advance;
            // Preserved pre-wrap whitespace occupies the line and creates a
            // break opportunity before a following word that would overflow.
            if !placed_piece.is_whitespace
                || placed_piece.white_space == WhiteSpace::PreWrap
            {
                line_has_content = true;
            }
            line.push(placed_piece);
        }
        if !line.is_empty() {
            let height = line_height.max(base_line_height);
            self.place_inline_line(&mut line, x, line_top, available_width, align, height);
            total_height += height;
        }
        self.finalize_inline_boxes();
        total_height
    }

    fn place_inline_line(
        &mut self,
        line: &mut Vec<Piece>,
        x: f32,
        line_top: f32,
        available_width: f32,
        align: TextAlign,
        line_height: f32,
    ) {
        let mut line_width = 0.0;
        for (index, piece) in line.iter().enumerate() {
            let mut advance = piece.width;
            if index == 0 && piece.space_before {
                advance -= piece.space_width;
            }
            line_width += advance;
        }
        let offset = match align {
            TextAlign::Center => ((available_width - line_width) / 2.0).max(0.0),
            TextAlign::Right => (available_width - line_width).max(0.0),
            TextAlign::Left | TextAlign::Justify => 0.0,
        };
        let mut cursor = x + offset;
        for (index, piece) in line.iter().enumerate() {
            if index > 0 && piece.space_before {
                cursor += piece.space_width;
            }
            match piece.kind {
                PieceKind::Text => {
                    let rect = Rect::new(
                        cursor,
                        line_top + (line_height - piece.metrics.height) / 2.0,
                        piece.metrics.width,
                        piece.metrics.height,
                    );
                    let separator = if piece.join_without_space {
                        ""
                    } else {
                        match piece.white_space {
                            WhiteSpace::Normal | WhiteSpace::NoWrap => " ",
                            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => "",
                            WhiteSpace::PreLine => {
                                if piece.space_before {
                                    " "
                                } else {
                                    ""
                                }
                            }
                        }
                    };
                    self.push_text_fragment(piece.owner, &piece.text, rect, separator);
                    for ancestor in &piece.ancestors {
                        self.push_fragment(*ancestor, Rect::new(cursor, line_top, piece.metrics.width, line_height));
                    }
                    cursor += piece.metrics.width;
                }
                PieceKind::Space => {
                    let rect = Rect::new(cursor, line_top, piece.width, line_height);
                    self.push_fragment(piece.owner, rect);
                    for ancestor in &piece.ancestors {
                        self.push_fragment(*ancestor, rect);
                    }
                    cursor += piece.width;
                }
                PieceKind::Atomic => {
                    let outer = piece.atomic_outer;
                    let target_y = line_top + line_height - outer.height;
                    if let Some((origin_x, origin_y)) = piece.atomic_origin {
                        let dx = cursor - origin_x;
                        let dy = target_y - origin_y;
                        self.shift_subtree(piece.owner, dx, dy);
                    }
                    let placed = Rect::new(cursor, target_y, outer.width, outer.height);
                    for ancestor in &piece.ancestors {
                        self.push_fragment(*ancestor, placed);
                    }
                    cursor += outer.width;
                }
                PieceKind::Break => {}
            }
        }
    }

    fn push_text_fragment(&mut self, id: BoxId, text: &str, rect: Rect, separator: &str) {
        let Some(layout_box) = self.boxes.get_mut(id.index()) else {
            return;
        };
        let Some(run) = layout_box.text.as_mut() else {
            return;
        };
        let same_line = run.lines.last().is_some_and(|line| {
            (line.rect.y - rect.y).abs() < 0.01 && (line.rect.height - rect.height).abs() < 0.01
        });
        let had_lines = !run.lines.is_empty();
        if same_line {
            if let Some(line) = run.lines.last_mut() {
                if !line.text.is_empty() {
                    line.text.push_str(separator);
                }
                line.text.push_str(text);
                line.rect = line.rect.union(rect);
            }
        } else {
            run.lines.push(TextLine {
                text: text.to_owned(),
                rect,
            });
        }
        layout_box.content = if had_lines {
            layout_box.content.union(rect)
        } else {
            rect
        };
    }

    fn push_fragment(&mut self, id: BoxId, rect: Rect) {
        if let Some(layout_box) = self.boxes.get_mut(id.index()) {
            layout_box.fragments.push(rect);
        }
    }

    fn finalize_inline_boxes(&mut self) {
        let ids: Vec<BoxId> = self.inline_boxes.iter().copied().collect();
        for id in ids {
            let fragments = self
                .boxes
                .get(id.index())
                .map(|layout_box| layout_box.fragments.clone())
                .unwrap_or_default();
            if fragments.is_empty() {
                continue;
            }
            let union = fragments.iter().copied().reduce(Rect::union).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
            let padding = self.boxes.get(id.index()).map(|layout_box| layout_box.padding).unwrap_or_default();
            let border = self.boxes.get(id.index()).map(|layout_box| layout_box.border).unwrap_or_default();
            let content = Rect::new(
                union.x + border.left + padding.left,
                union.y + border.top + padding.top,
                (union.width - border.horizontal_f32() - padding.horizontal_f32()).max(0.0),
                (union.height - border.vertical_f32() - padding.vertical_f32()).max(0.0),
            );
            if let Some(layout_box) = self.boxes.get_mut(id.index()) {
                layout_box.content = content;
            }
        }
    }

    fn shift_subtree(&mut self, id: BoxId, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            if let Some(layout_box) = self.boxes.get_mut(current.index()) {
                layout_box.content.x += dx;
                layout_box.content.y += dy;
                for fragment in &mut layout_box.fragments {
                    fragment.x += dx;
                    fragment.y += dy;
                }
                if let Some(run) = layout_box.text.as_mut() {
                    for line in &mut run.lines {
                        line.rect.x += dx;
                        line.rect.y += dy;
                    }
                }
                for child in &layout_box.children {
                    stack.push(*child);
                }
            }
        }
    }

    /// Intrinsic max-content width used for flex base sizes, grid auto tracks,
    /// and shrink-to-fit absolute boxes. Unlike [`Self::intrinsic_width`], text
    /// contributes its full unbroken line width instead of only the longest
    /// word, so flex items with auto widths do not collapse to one word.
    fn max_content_width(&mut self, id: BoxId, available_width: f32, depth: usize) -> f32 {
        if depth > 64 {
            return 0.0;
        }
        let layout_box = match self.boxes.get(id.index()) {
            Some(layout_box) => layout_box,
            None => return 0.0,
        };
        if matches!(layout_box.kind, BoxKind::Text) {
            let Some(run) = layout_box.text.as_ref() else {
                return 0.0;
            };
            return text_max_content_width(run, self.measurer);
        }
        let style = self.style_of(id);
        let padding = used_padding(&style, available_width);
        let border = border_widths(&style);
        let extra = padding.horizontal_f32() + border.horizontal_f32();
        if let Some(specified) = resolve(style.width, available_width) {
            return content_from_specified(&style, specified, extra);
        }
        let children = layout_box.children.clone();
        let outer_width = |engine: &mut Self, child: BoxId| {
            let child_style = engine.style_of(child);
            let margins = used_margins(&child_style, available_width);
            let child_padding = used_padding(&child_style, available_width);
            let child_border = border_widths(&child_style);
            engine.max_content_width(child, available_width, depth + 1)
                + margins.horizontal_f32()
                + child_padding.horizontal_f32()
                + child_border.horizontal_f32()
        };
        match style.display {
            Display::Flex => {
                let gap = resolve(style.column_gap, available_width).unwrap_or(0.0);
                if style.flex_direction.is_row() {
                    let mut total = 0.0f32;
                    let mut count = 0usize;
                    for child in children {
                        let child_style = self.style_of(child);
                        if child_style.position.is_out_of_flow() {
                            continue;
                        }
                        total += outer_width(self, child);
                        count += 1;
                    }
                    if count > 1 {
                        total += gap * (count - 1) as f32;
                    }
                    total
                } else {
                    let mut widest = 0.0f32;
                    for child in children {
                        if self.style_of(child).position.is_out_of_flow() {
                            continue;
                        }
                        widest = widest.max(outer_width(self, child));
                    }
                    widest
                }
            }
            Display::Grid => {
                let mut widest = 0.0f32;
                for child in children {
                    if self.style_of(child).position.is_out_of_flow() {
                        continue;
                    }
                    widest = widest.max(outer_width(self, child));
                }
                widest
            }
            _ => {
                let mut has_inline = false;
                let mut has_block = false;
                for child in &children {
                    let child_style = self.style_of(*child);
                    if child_style.position.is_out_of_flow() {
                        continue;
                    }
                    let is_text = self
                        .boxes
                        .get(child.index())
                        .is_some_and(|layout_box| matches!(layout_box.kind, BoxKind::Text));
                    if is_text || matches!(child_style.display, Display::Inline | Display::InlineBlock) {
                        has_inline = true;
                    } else {
                        has_block = true;
                    }
                }
                if has_inline && !has_block {
                    let mut total = 0.0f32;
                    for child in children {
                        let child_style = self.style_of(child);
                        if child_style.position.is_out_of_flow() {
                            continue;
                        }
                        total += outer_width(self, child);
                    }
                    total
                } else {
                    let mut widest = 0.0f32;
                    for child in children {
                        if self.style_of(child).position.is_out_of_flow() {
                            continue;
                        }
                        widest = widest.max(outer_width(self, child));
                    }
                    widest
                }
            }
        }
    }

    fn intrinsic_width(&mut self, id: BoxId, available_width: f32, depth: usize) -> f32 {
        if depth > 64 {
            return 0.0;
        }
        let layout_box = match self.boxes.get(id.index()) {
            Some(layout_box) => layout_box,
            None => return 0.0,
        };
        if matches!(layout_box.kind, BoxKind::Text) {
            let Some(run) = layout_box.text.as_ref() else {
                return 0.0;
            };
            return text_intrinsic_width(run, self.measurer);
        }
        let style = self.style_of(id);
        let padding = used_padding(&style, available_width);
        let border = border_widths(&style);
        let extra = padding.horizontal_f32() + border.horizontal_f32();
        if let Some(specified) = resolve(style.width, available_width) {
            return content_from_specified(&style, specified, extra);
        }
        let children = layout_box.children.clone();
        let mut content = 0.0f32;
        match style.display {
            Display::Flex => {
                let gap = resolve(style.column_gap, available_width).unwrap_or(0.0);
                if style.flex_direction.is_row() {
                    for child in &children {
                        content += self.intrinsic_width(*child, available_width, depth + 1);
                    }
                    content += gap * children.len().saturating_sub(1) as f32;
                } else {
                    for child in &children {
                        content = content.max(self.intrinsic_width(*child, available_width, depth + 1));
                    }
                }
            }
            Display::Grid => {
                for child in &children {
                    content = content.max(self.intrinsic_width(*child, available_width, depth + 1));
                }
            }
            Display::Inline | Display::InlineBlock => {
                for child in &children {
                    content += self.intrinsic_width(*child, available_width, depth + 1);
                }
            }
            _ => {
                for child in &children {
                    content = content.max(self.intrinsic_width(*child, available_width, depth + 1));
                }
            }
        }
        content
    }

    fn intrinsic_height(&mut self, id: BoxId, width: f32, depth: usize) -> f32 {
        if depth > 64 {
            return 0.0;
        }
        let layout_box = match self.boxes.get(id.index()) {
            Some(layout_box) => layout_box,
            None => return 0.0,
        };
        if matches!(layout_box.kind, BoxKind::Text) {
            let Some(run) = layout_box.text.as_ref() else {
                return 0.0;
            };
            return text_intrinsic_height(run, width, self.measurer);
        }
        let style = self.style_of(id);
        let padding = used_padding(&style, width);
        let border = border_widths(&style);
        let extra = padding.vertical_f32() + border.vertical_f32();
        if let Some(specified) = resolve(style.height, 0.0) {
            return content_from_specified(&style, specified, extra);
        }
        let children = layout_box.children.clone();
        let mut content = 0.0f32;
        match style.display {
            Display::Flex => {
                let gap = resolve(style.row_gap, width).unwrap_or(0.0);
                if style.flex_direction.is_row() {
                    for child in &children {
                        content = content.max(self.intrinsic_height(*child, width, depth + 1));
                    }
                } else {
                    for child in &children {
                        content += self.intrinsic_height(*child, width, depth + 1);
                    }
                    content += gap * children.len().saturating_sub(1) as f32;
                }
            }
            Display::Grid => {
                let gap = resolve(style.row_gap, width).unwrap_or(0.0);
                let rows = if style.grid_template_rows.is_empty() {
                    1
                } else {
                    style.grid_template_rows.len()
                };
                let mut row_height = 0.0f32;
                for child in &children {
                    row_height = row_height.max(self.intrinsic_height(*child, width, depth + 1));
                }
                content = row_height * rows as f32 + gap * rows.saturating_sub(1) as f32;
            }
            _ => {
                for child in &children {
                    let child_style = self.style_of(*child);
                    content += self.intrinsic_height(*child, width, depth + 1)
                        + resolve(child_style.margin.top, width).unwrap_or(0.0)
                        + resolve(child_style.margin.bottom, width).unwrap_or(0.0);
                }
            }
        }
        content
    }
}

fn metrics_height(style: &TextStyle) -> f32 {
    style.font_size * 1.2
}

fn resolve_placement(
    start: GridPlacement,
    end: GridPlacement,
    count: usize,
) -> (Option<usize>, usize) {
    let start_index = match start {
        GridPlacement::Line(line) if line > 0 => {
            Some((line as usize - 1).min(count.saturating_sub(1)))
        }
        GridPlacement::Span(span) => return (None, (span as usize).max(1)),
        _ => None,
    };
    let span = match end {
        GridPlacement::Span(span) => (span as usize).max(1),
        GridPlacement::Line(line) if line > 0 => {
            let end_index = line as usize - 1;
            start_index.map_or(1, |start| end_index.saturating_sub(start).max(1))
        }
        _ => 1,
    };
    (start_index, span)
}

fn push_box(
    boxes: &mut Vec<LayoutBox>,
    box_for_node: &mut [Option<BoxId>],
    layout_box: LayoutBox,
) -> BoxId {
    let id = BoxId::new(boxes.len());
    if let Some(slot) = box_for_node.get_mut(layout_box.dom.index()) {
        *slot = Some(id);
    }
    boxes.push(layout_box);
    id
}

const MAX_EFFECTIVE_TEXT_DECORATIONS: usize = 16;

fn own_text_decoration(style: &ComputedStyle) -> Option<TextDecoration> {
    if style.text_decoration_line.is_none() {
        None
    } else {
        Some(style.text_decoration())
    }
}

fn child_text_decorations(
    inherited: &[TextDecoration],
    style: &ComputedStyle,
) -> (Vec<TextDecoration>, bool) {
    // Text decorations paint through in-flow block and inline boxes, but do
    // not propagate into out-of-flow boxes or atomic/independent formatting
    // contexts. Their own decoration still applies to their own text.
    let mut decorations = if style.position.is_out_of_flow()
        || matches!(style.display, Display::InlineBlock | Display::Flex | Display::Grid)
    {
        Vec::new()
    } else {
        inherited.to_vec()
    };
    let mut truncated = false;
    if let Some(own) = own_text_decoration(style) {
        if decorations.len() < MAX_EFFECTIVE_TEXT_DECORATIONS {
            decorations.push(own);
        } else {
            truncated = true;
        }
    }
    (decorations, truncated)
}

#[allow(clippy::too_many_arguments)]
fn build_children(
    dom: &Dom,
    styles: &[Option<ComputedStyle>],
    node: NodeId,
    parent_box: BoxId,
    parent_style: &ComputedStyle,
    active_decorations: &[TextDecoration],
    boxes: &mut Vec<LayoutBox>,
    box_for_node: &mut [Option<BoxId>],
    diagnostics: &mut Diagnostics,
    depth: usize,
) {
    if depth > 256 {
        let path = dom
            .node(node)
            .map(|node| node.path.as_str().to_owned())
            .unwrap_or_default();
        diagnostics.push(
            Diagnostic::new(
                Severity::Warning,
                DiagnosticCode::LayoutFallback,
                "DOM nesting exceeded 256 levels; the subtree was not laid out",
            )
            .with_element(path),
        );
        return;
    }
    for child in dom.children(node).iter().copied() {
        let Some(child_node) = dom.node(child) else {
            continue;
        };
        match &child_node.kind {
            crate::dom::NodeKind::Element { .. } => {
                let style = styles
                    .get(child.index())
                    .and_then(Option::as_ref)
                    .cloned()
                    .unwrap_or_default();
                if matches!(style.display, Display::None) {
                    continue;
                }
                let layout_box = LayoutBox {
                    dom: child,
                    kind: BoxKind::Element,
                    scene_id: dom.scene_id(child).cloned(),
                    content: Rect::new(0.0, 0.0, 0.0, 0.0),
                    padding: crate::style::Edges::all(0.0),
                    border: crate::style::Edges::all(0.0),
                    margin: crate::style::Edges::all(0.0),
                    children: Vec::new(),
                    text: None,
                    fragments: Vec::new(),
                };
                let child_box = push_box(boxes, box_for_node, layout_box);
                if let Some(parent) = boxes.get_mut(parent_box.index()) {
                    parent.children.push(child_box);
                }
                let (child_decorations, truncated) =
                    child_text_decorations(active_decorations, &style);
                if truncated {
                    let path = child_node.path.as_str().to_owned();
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::LayoutFallback,
                            format!(
                                "text-decoration propagation exceeded {MAX_EFFECTIVE_TEXT_DECORATIONS} active decorations; deeper decorations were skipped"
                            ),
                        )
                        .with_element(path),
                    );
                }
                build_children(
                    dom,
                    styles,
                    child,
                    child_box,
                    &style,
                    &child_decorations,
                    boxes,
                    box_for_node,
                    diagnostics,
                    depth + 1,
                );
            }
            crate::dom::NodeKind::Text { contents } => {
                if contents.is_empty() {
                    continue;
                }
                let layout_box = LayoutBox {
                    dom: child,
                    kind: BoxKind::Text,
                    scene_id: None,
                    content: Rect::new(0.0, 0.0, 0.0, 0.0),
                    padding: crate::style::Edges::all(0.0),
                    border: crate::style::Edges::all(0.0),
                    margin: crate::style::Edges::all(0.0),
                    children: Vec::new(),
                    text: Some(TextRun {
                        text: contents.clone(),
                        lines: Vec::new(),
                        style: parent_style.text_style(),
                        decorations: active_decorations.to_vec(),
                    }),
                    fragments: Vec::new(),
                };
                let child_box = push_box(boxes, box_for_node, layout_box);
                if let Some(parent) = boxes.get_mut(parent_box.index()) {
                    parent.children.push(child_box);
                }
            }
            _ => {}
        }
    }
}

fn build_box_tree(
    dom: &Dom,
    styles: &[Option<ComputedStyle>],
    diagnostics: &mut Diagnostics,
) -> (Vec<LayoutBox>, Vec<Option<BoxId>>, Option<BoxId>) {
    let mut boxes = Vec::new();
    let mut box_for_node: Vec<Option<BoxId>> = vec![None; dom.nodes().len()];
    let Some(root_node) = dom.elements().find(|id| {
        dom.node(*id)
            .and_then(|node| node.local_name())
            .is_some_and(|name| name.eq_ignore_ascii_case("html"))
    }) else {
        return (boxes, box_for_node, None);
    };
    let Some(root_style) = styles.get(root_node.index()).and_then(Option::as_ref).cloned() else {
        return (boxes, box_for_node, None);
    };
    if matches!(root_style.display, Display::None) {
        return (boxes, box_for_node, None);
    }
    let layout_box = LayoutBox {
        dom: root_node,
        kind: BoxKind::Element,
        scene_id: dom.scene_id(root_node).cloned(),
        content: Rect::new(0.0, 0.0, 0.0, 0.0),
        padding: crate::style::Edges::all(0.0),
        border: crate::style::Edges::all(0.0),
        margin: crate::style::Edges::all(0.0),
        children: Vec::new(),
        text: None,
        fragments: Vec::new(),
    };
    let root = push_box(&mut boxes, &mut box_for_node, layout_box);
    let root_decorations = own_text_decoration(&root_style).into_iter().collect::<Vec<_>>();
    build_children(
        dom,
        styles,
        root_node,
        root,
        &root_style,
        &root_decorations,
        &mut boxes,
        &mut box_for_node,
        diagnostics,
        0,
    );
    (boxes, box_for_node, Some(root))
}

/// Lay out a document with a caller-provided text measurer.
pub(crate) fn layout_document(
    dom: &Dom,
    styles: &[Option<ComputedStyle>],
    measurer: &dyn TextMeasurer,
    viewport: crate::style::Size,
    diagnostics: &mut Diagnostics,
) -> LayoutTree {
    let (boxes, box_for_node, root) = build_box_tree(dom, styles, diagnostics);
    let definite_heights = vec![false; boxes.len()];
    let mut engine = Engine {
        dom,
        styles,
        measurer,
        viewport,
        boxes,
        box_for_node,
        root,
        inline_boxes: BTreeSet::new(),
        absolute_queue: Vec::new(),
        static_positions: BTreeMap::new(),
        definite_heights,
        diagnostics: Diagnostics::default(),
    };
    engine.layout_root();
    engine.process_absolute(0);
    engine.apply_relative_offsets();
    for diagnostic in engine.diagnostics.iter() {
        diagnostics.push(diagnostic.clone());
    }
    LayoutTree {
        viewport,
        boxes: engine.boxes,
        root,
        box_for_node: engine.box_for_node,
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve_placement, DeterministicTextMeasurer, TextMeasurer};
    use crate::style::GridPlacement;

    #[test]
    fn deterministic_measurer_scales_with_font_size() {
        let measurer = DeterministicTextMeasurer::default();
        let style = crate::style::TextStyle {
            font_family: vec!["sans-serif".to_owned()],
            font_size: 20.0,
            font_weight: 400,
            font_style: crate::style::FontStyle::Normal,
            line_height: 24.0,
            letter_spacing: 0.0,
            color: ninocut_core::Color::BLACK,
            text_align: crate::style::TextAlign::Left,
            text_transform: crate::style::TextTransform::None,
            white_space: crate::style::WhiteSpace::Normal,
            overflow_wrap: crate::style::OverflowWrap::Normal,
            word_break: crate::style::WordBreak::Normal,
        };
        let metrics = measurer.measure("abcd", &style);
        assert_eq!(metrics.width, 40.0);
        assert_eq!(metrics.height, 24.0);
    }

    #[test]
    fn grid_placement_spans() {
        assert_eq!(
            resolve_placement(GridPlacement::Line(2), GridPlacement::Auto, 4),
            (Some(1), 1)
        );
        assert_eq!(
            resolve_placement(GridPlacement::Auto, GridPlacement::Span(2), 4),
            (None, 2)
        );
        assert_eq!(
            resolve_placement(GridPlacement::Line(1), GridPlacement::Line(3), 4),
            (Some(0), 2)
        );
    }
}

