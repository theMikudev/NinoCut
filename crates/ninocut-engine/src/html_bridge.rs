//! Bridge from the HTML/CSS layout tree to native display-list layers.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use ninocut_core::{Color, NodeId, Rect, Vec2, Vec3};
use ninocut_html::layout::{
    plan_text_overflow, BoxId, BoxKind, LayoutBox, TextLine, TextMeasurer, TextMetrics,
    TextOverflowFragment, TEXT_OVERFLOW_ELLIPSIS,
};
use ninocut_scene::{
    CornerRadii, FontStyle as SceneFontStyle, Node, NodeKind, Scene,
    TextAlign as SceneTextAlign, TextStyle as SceneTextStyle, TextBoxSize,
};
use ninocut_html::style::{
    BackgroundBox, BackgroundClip, BackgroundEdge, BackgroundImage, BackgroundOrigin,
    BackgroundPosition, BackgroundPositionComponent, BackgroundRepeat, BackgroundRepeatAxis,
    BackgroundSize, BorderStyle, ComputedStyle, Display, GradientStop as HtmlGradientStop,
    OutlineStyle, Overflow, RadialShape as HtmlRadialShape, TextAlign as HtmlTextAlign,
    TextDecoration, TextOverflow, TextStyle as HtmlTextStyle, TransformOp, VerticalAlign,
    Visibility, WhiteSpace,
};
use ninocut_html::{Compilation, CompileOptions, ForcedStates};
use ninocut_render::display::{
    Affine, DisplayList, Gradient, GradientGeometry, GradientStop, Layer, LayerEffect, LayerMask,
    MaskCombine, MaskShape as RenderMaskShape, RadialShape, StrokeShape,
};
use ninocut_text::{FontStyle, FontWeight, TextAlign, TextRenderer, TextStyle};

use crate::render::{push_text_warnings, RenderWarning};

/// Forced CSS interaction states for HTML nodes, keyed by HTML scene node id.
///
/// An empty map renders exactly like the default scene: every interaction
/// pseudo-class never matches. The map is part of the HTML compile cache key
/// and the frame cache key, so a hover compile can never be reused for a
/// default render, and clearing the map returns to the default pixels.
pub type HtmlStates = BTreeMap<NodeId, ForcedStates>;

#[derive(Default)]
pub(crate) struct HtmlCache {
    entries: BTreeMap<NodeId, CacheEntry>,
}

struct CacheEntry {
    markup: String,
    width: u32,
    height: u32,
    states: ForcedStates,
    compilation: Arc<Compilation>,
}

impl HtmlCache {
    fn compilation(
        &mut self,
        node: &NodeId,
        markup: &str,
        width: u32,
        height: u32,
        states: &ForcedStates,
        text: &Mutex<TextRenderer>,
    ) -> Result<Arc<Compilation>, String> {
        if let Some(entry) = self.entries.get(node) {
            if entry.markup == markup
                && entry.width == width
                && entry.height == height
                && entry.states == *states
            {
                return Ok(Arc::clone(&entry.compilation));
            }
        }
        let compilation = compile_html_document(markup, width, height, states, text)?;
        self.entries.insert(
            node.clone(),
            CacheEntry {
                markup: markup.to_string(),
                width,
                height,
                states: states.clone(),
                compilation: Arc::clone(&compilation),
            },
        );
        Ok(compilation)
    }
}

/// Compile an HTML fragment with the engine's text measurer and forced states.
fn compile_html_document(
    markup: &str,
    width: u32,
    height: u32,
    states: &ForcedStates,
    text: &Mutex<TextRenderer>,
) -> Result<Arc<Compilation>, String> {
    let options = CompileOptions {
        viewport: ninocut_html::style::Size::new(width as f32, height as f32),
        ..CompileOptions::default()
    };
    let measurer = HtmlMeasurer { text };
    ninocut_html::compile_with_measurer_and_states(markup, &[], &options, &measurer, states)
        .map(Arc::new)
        .map_err(|error| error.to_string())
}

/// Compile an HTML node for the frame exporter. Uses the same viewport,
/// text measurer, and forced states as [`append_html`].
pub(crate) fn compile_for_export(
    markup: &str,
    width: u32,
    height: u32,
    states: &ForcedStates,
    text: &Mutex<TextRenderer>,
) -> Result<Arc<Compilation>, String> {
    compile_html_document(markup, width, height, states, text)
}

struct HtmlMeasurer<'a> {
    text: &'a Mutex<TextRenderer>,
}

/// Resolve the effective word spacing passed to native shaping.
///
/// When a negative word spacing would collapse the base space advance to a
/// non-positive value, use the same deterministic half-font-size fallback as
/// HTML layout/tab-stop measurement instead of inverting glyph advances.
fn effective_word_spacing(
    renderer: &mut TextRenderer,
    native: &TextStyle,
    word_spacing: f32,
) -> f32 {
    let word_spacing = finite_or_zero(word_spacing);
    if word_spacing >= 0.0 {
        return word_spacing;
    }
    let target = native.size.max(1.0) * 0.5;
    let mut base = native.clone();
    base.max_width = None;
    base.align = TextAlign::Left;
    let base_space = renderer
        .layout(" ", &base)
        .ok()
        .map(|layout| layout.width)
        .filter(|width| width.is_finite() && *width > 0.0)
        .unwrap_or(target);
    let combined = base_space + word_spacing;
    if combined.is_finite() && combined > 0.0 {
        word_spacing
    } else {
        target - base_space
    }
}

impl TextMeasurer for HtmlMeasurer<'_> {
    fn measure(&self, text: &str, style: &HtmlTextStyle) -> TextMetrics {
        let word_spacing = finite_or_zero(style.word_spacing);
        let mut native = native_style(style, None);
        native.max_width = None;
        let mut renderer = lock_text(self.text);
        let effective_word_spacing = if word_spacing != 0.0 {
            effective_word_spacing(&mut renderer, &native, word_spacing)
        } else {
            0.0
        };
        let measured = if word_spacing != 0.0 {
            renderer.layout_with_word_spacing(text, &native, effective_word_spacing, &[])
        } else {
            renderer.layout(text, &native)
        };
        match measured {
            Ok(layout) => {
                let height = layout.height.max(1.0);
                let ascent = layout
                    .lines
                    .first()
                    .map_or(style.font_size * 0.8, |line| line.baseline);
                TextMetrics {
                    width: layout.width,
                    height,
                    ascent,
                    descent: (height - ascent).max(0.0),
                }
            }
            Err(_) => {
                let spaces = text.bytes().filter(|byte| *byte == b' ').count();
                TextMetrics {
                    width: text.chars().count() as f32
                        * (style.font_size * 0.6 + finite_or_zero(style.letter_spacing))
                        + spaces as f32 * effective_word_spacing,
                    height: (style.font_size * 1.2).max(1.0),
                    ascent: style.font_size * 0.8,
                    descent: style.font_size * 0.2,
                }
            }
        }
    }
}

/// Ellipsis placement within one laid-out text line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TextOverflowEllipsisPlacement {
    /// Ellipsis left edge in layout page coordinates.
    pub x: f32,
    /// Measured ellipsis advance width.
    pub width: f32,
}

/// Single-line truncation state for one text box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextOverflowLinePlan {
    /// Leading bytes kept from the line text.
    pub kept_bytes: usize,
    /// Measured advance width of the kept prefix.
    pub kept_width: f32,
    /// Ellipsis painted after the kept prefix, when one fits.
    pub ellipsis: Option<TextOverflowEllipsisPlacement>,
}

/// Per-block single-line ellipsis plan keyed by text box.
#[derive(Debug, Clone, Default)]
pub(crate) struct BlockTextOverflowPlan {
    lines: BTreeMap<BoxId, TextOverflowLinePlan>,
    content: Option<Rect>,
}

impl BlockTextOverflowPlan {
    /// Truncation entry for a text box inside this block's inline context.
    #[must_use]
    pub(crate) fn line(&self, box_id: BoxId) -> Option<&TextOverflowLinePlan> {
        self.lines.get(&box_id)
    }

    /// Content box of the block container in layout page coordinates.
    #[must_use]
    pub(crate) fn content(&self) -> Option<Rect> {
        self.content
    }

    /// Whether the plan has no text truncation entries.
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Whether single-line `text-overflow` v1 handling applies to a computed
/// style: block boxes only, with `overflow: hidden` and non-wrapping
/// `white-space: nowrap`/`pre`.
#[must_use]
pub(crate) fn overflow_block_applies(style: &ComputedStyle) -> bool {
    style.display == Display::Block
        && style.overflow == Overflow::Hidden
        && matches!(style.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre)
}

struct InlineTextFragment<'a> {
    box_id: BoxId,
    line: &'a TextLine,
    style: &'a HtmlTextStyle,
}

fn collect_inline_text<'a>(
    compilation: &'a Compilation,
    box_id: BoxId,
    out: &mut Vec<InlineTextFragment<'a>>,
) -> bool {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return true;
    };
    for child_id in &layout_box.children {
        let Some(child) = compilation.layout.get(*child_id) else {
            continue;
        };
        if child.kind == BoxKind::Text {
            let Some(run) = &child.text else {
                continue;
            };
            if run.lines.len() > 1 {
                // Multi-line ellipsis is outside v1.
                return false;
            }
            let Some(line) = run.lines.first() else {
                continue;
            };
            if line.text.trim().is_empty() {
                continue;
            }
            if !line.rect.x.is_finite() {
                return false;
            }
            out.push(InlineTextFragment {
                box_id: *child_id,
                line,
                style: &run.style,
            });
            continue;
        }
        let Some(style) = compilation.style(child.dom) else {
            continue;
        };
        if style.display == Display::None {
            continue;
        }
        if style.position.is_out_of_flow() {
            return false;
        }
        let is_break = compilation
            .dom
            .node(child.dom)
            .and_then(|node| node.local_name())
            .is_some_and(|name| name.eq_ignore_ascii_case("br"));
        if is_break {
            return false;
        }
        let is_replaced = compilation
            .dom
            .node(child.dom)
            .and_then(|node| node.local_name())
            .is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "img"
                        | "svg"
                        | "canvas"
                        | "video"
                        | "audio"
                        | "iframe"
                        | "input"
                        | "button"
                        | "select"
                        | "textarea"
                        | "object"
                        | "embed"
                        | "picture"
                )
            });
        if is_replaced {
            return false;
        }
        match style.display {
            Display::Inline => {
                if !collect_inline_text(compilation, *child_id, out) {
                    return false;
                }
            }
            // Inline-block, nested blocks, flex/grid containers, and other
            // formatting contexts/atomic inlines are outside v1.
            _ => return false,
        }
    }
    true
}

/// Build the single-line ellipsis plan for one block box using the shared
/// engine text renderer. Returns an empty plan when v1 does not apply, for
/// `text-overflow: clip`, for multi-line content, or when the block contains
/// inline-block/out-of-flow/other formatting-context content.
pub(crate) fn block_text_overflow_plan(
    compilation: &Compilation,
    block_id: BoxId,
    text: &Mutex<TextRenderer>,
) -> BlockTextOverflowPlan {
    let empty = BlockTextOverflowPlan::default();
    let Some(layout_box) = compilation.layout.get(block_id) else {
        return empty;
    };
    if layout_box.kind != BoxKind::Element {
        return empty;
    }
    let Some(style) = compilation.style(layout_box.dom) else {
        return empty;
    };
    if !overflow_block_applies(style) || style.text_overflow != TextOverflow::Ellipsis {
        return empty;
    }
    let mut collected = Vec::new();
    if !collect_inline_text(compilation, block_id, &mut collected) || collected.is_empty() {
        return empty;
    }
    collected.sort_by(|a, b| a.line.rect.x.total_cmp(&b.line.rect.x));
    let fragments: Vec<TextOverflowFragment<'_>> = collected
        .iter()
        .map(|fragment| TextOverflowFragment {
            text: &fragment.line.text,
            x: fragment.line.rect.x,
            style: fragment.style,
        })
        .collect();
    let measurer = HtmlMeasurer { text };
    let plan = plan_text_overflow(&fragments, layout_box.content, &measurer);
    let mut lines = BTreeMap::new();
    for (index, fragment) in collected.iter().enumerate() {
        let kept_bytes = plan
            .kept_bytes
            .get(index)
            .copied()
            .unwrap_or(fragment.line.text.len())
            .min(fragment.line.text.len());
        let kept_width = if kept_bytes == 0 {
            0.0
        } else {
            let width = measurer
                .measure(&fragment.line.text[..kept_bytes], fragment.style)
                .width;
            if width.is_finite() {
                width.max(0.0)
            } else {
                0.0
            }
        };
        let ellipsis = plan
            .ellipsis
            .filter(|entry| entry.fragment_index == index)
            .map(|entry| TextOverflowEllipsisPlacement {
                x: entry.x,
                width: entry.width,
            });
        lines.insert(
            fragment.box_id,
            TextOverflowLinePlan {
                kept_bytes,
                kept_width,
                ellipsis,
            },
        );
    }
    BlockTextOverflowPlan {
        lines,
        content: Some(layout_box.content),
    }
}

/// Single-line ellipsis plan owned by one block container when v1 applies.
#[must_use]
pub(crate) fn own_text_overflow_plan(
    compilation: &Compilation,
    block_id: BoxId,
    layout_box: &LayoutBox,
    style: Option<&ComputedStyle>,
    text: &Mutex<TextRenderer>,
) -> Option<BlockTextOverflowPlan> {
    if layout_box.kind != BoxKind::Element {
        return None;
    }
    let style = style?;
    if !overflow_block_applies(style) || style.text_overflow != TextOverflow::Ellipsis {
        return None;
    }
    let plan = block_text_overflow_plan(compilation, block_id, text);
    (!plan.is_empty()).then_some(plan)
}

/// Whether a box inherits the enclosing block's ellipsis plan.
#[must_use]
pub(crate) fn inherits_text_overflow_plan(
    layout_box: &LayoutBox,
    style: Option<&ComputedStyle>,
) -> bool {
    layout_box.kind == BoxKind::Text
        || (layout_box.kind == BoxKind::Element
            && style.is_some_and(|style| {
                style.display == Display::Inline && !style.position.is_out_of_flow()
            }))
}

/// Longest valid UTF-8 prefix of text no longer than kept_bytes.
#[must_use]
pub(crate) fn text_overflow_kept_prefix(text: &str, kept_bytes: usize) -> &str {
    let mut kept = kept_bytes.min(text.len());
    while !text.is_char_boundary(kept) {
        kept -= 1;
    }
    &text[..kept]
}

/// Materialize an HTML node into scene nodes and return render warnings for
/// styling that the native scene graph cannot represent.
///
/// Gradients, box shadows, and text shadows are painted by the static HTML
/// paint path (`append_html`). Materialized boxes and text become plain
/// rect/text nodes, which have no gradient or shadow fields, so this report
/// names every dropped field with a typed warning instead of ignoring it.
pub fn materialize_html_report(
    scene: &mut Scene,
    html_node: &NodeId,
    text: &Mutex<TextRenderer>,
) -> crate::EngineResult<(Vec<NodeId>, Vec<RenderWarning>)> {
    let node = scene
        .node(html_node)
        .ok_or_else(|| crate::EngineError::invalid(format!("missing HTML node {html_node}")))?;
    let (markup, size) = match &node.kind {
        NodeKind::Html { markup, size } => (markup.clone(), *size),
        _ => {
            return Err(crate::EngineError::invalid(format!(
                "node {html_node} is not an HTML node"
            )));
        }
    };
    if size.x <= 0.0 || size.y <= 0.0 {
        return Err(crate::EngineError::invalid(
            "HTML node needs a positive viewport",
        ));
    }
    let existing = scene.children(html_node).unwrap_or(&[]);
    if !existing.is_empty() {
        return Ok((existing.to_vec(), Vec::new()));
    }

    let options = CompileOptions {
        viewport: ninocut_html::style::Size::new(size.x, size.y),
        ..CompileOptions::default()
    };
    let measurer = HtmlMeasurer { text };
    let compilation = ninocut_html::compile_with_measurer(&markup, &[], &options, &measurer)
        .map_err(|error| crate::EngineError::invalid(format!("HTML compilation failed: {error}")))?;
    let Some(root) = compilation.layout.root else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut created = Vec::new();
    let mut warnings = Vec::new();
    materialize_box(
        &compilation,
        root,
        scene,
        html_node,
        text,
        Vec2::ZERO,
        None,
        &mut created,
        &mut warnings,
    )?;
    Ok((created, warnings))
}

fn push_materialize_warning(warnings: &mut Vec<RenderWarning>, code: &str, field: &str) {
    warnings.push(RenderWarning {
        node: None,
        code: code.to_string(),
        message: format!(
            "{field} is parsed but materialized HTML scene nodes cannot paint it; render the HTML node statically instead"
        ),
    });
}
pub fn materialize_html_system(
    scene: &mut Scene,
    html_node: &NodeId,
) -> crate::EngineResult<Vec<NodeId>> {
    let text = Mutex::new(TextRenderer::with_system_fonts());
    materialize_html(scene, html_node, &text)
}

/// Materialize an HTML node into addressable scene nodes.
///
/// Use materialize_html_report to receive the typed warnings for styling that
/// native scene nodes cannot represent.
pub fn materialize_html(
    scene: &mut Scene,
    html_node: &NodeId,
    text: &Mutex<TextRenderer>,
) -> crate::EngineResult<Vec<NodeId>> {
    materialize_html_report(scene, html_node, text).map(|(created, _)| created)
}

/// Whether an element id names an element in an HTML node's markup.
///
/// The key is the DOM `id` attribute or the `html:` scene id, exactly like
/// forced-state resolution during compilation. Validation uses the
/// deterministic text measurer, so no fonts or system state are involved.
pub fn html_node_has_element(
    scene: &Scene,
    html_node: &NodeId,
    element: &str,
) -> crate::EngineResult<bool> {
    if element.trim().is_empty() {
        return Err(crate::EngineError::invalid("element id must not be empty"));
    }
    let node = scene
        .node(html_node)
        .ok_or_else(|| crate::EngineError::invalid(format!("missing HTML node {html_node}")))?;
    let (markup, size) = match &node.kind {
        NodeKind::Html { markup, size } => (markup.as_str(), *size),
        _ => {
            return Err(crate::EngineError::invalid(format!(
                "node {html_node} is not an HTML node"
            )));
        }
    };
    if size.x <= 0.0 || size.y <= 0.0 {
        return Err(crate::EngineError::invalid(
            "HTML node needs a positive viewport",
        ));
    }
    let options = CompileOptions {
        viewport: ninocut_html::style::Size::new(size.x, size.y),
        ..CompileOptions::default()
    };
    let compilation = ninocut_html::compile_with_measurer(
        markup,
        &[],
        &options,
        &ninocut_html::DeterministicTextMeasurer::default(),
    )
    .map_err(|error| crate::EngineError::invalid(format!("HTML compilation failed: {error}")))?;
    Ok(!compilation.dom.elements_by_state_key(element).is_empty())
}

fn materialize_box(
    compilation: &Compilation,
    box_id: BoxId,
    scene: &mut Scene,
    parent: &NodeId,
    text: &Mutex<TextRenderer>,
    parent_origin: Vec2,
    ellipsis: Option<&BlockTextOverflowPlan>,
    created: &mut Vec<NodeId>,
    warnings: &mut Vec<RenderWarning>,
) -> crate::EngineResult<()> {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return Ok(());
    };
    if layout_box.kind == BoxKind::Text {
        let parent_style = text_parent_style(compilation, layout_box);
        if parent_style.is_some_and(|style| !matches!(style.visibility, Visibility::Visible)) {
            return Ok(());
        }
        if let Some(style) = parent_style {
            if !style.text_shadows.is_empty() {
                push_materialize_warning(
                    warnings,
                    "html_materialized_text_shadow_unsupported",
                    "text-shadow",
                );
            }
        }
        if let Some(run) = &layout_box.text {
            let mut word_spacing_warned = false;
            let mut text_indent_warned = false;
            let mut justify_warned = false;
            let mut overflow_warned = false;
            let overflow_line = ellipsis.and_then(|plan| plan.line(box_id));
            let effective_text_indent = effective_block_text_indent(compilation, layout_box.dom);
            for (line_index, line) in run.lines.iter().enumerate() {
                if line.text.trim().is_empty() {
                    continue;
                }
                if !word_spacing_warned && finite_or_zero(run.style.word_spacing) != 0.0 {
                    push_materialize_warning(
                        warnings,
                        "html_materialized_word_spacing_unsupported",
                        "word-spacing",
                    );
                    word_spacing_warned = true;
                }
                if !text_indent_warned && effective_text_indent != 0.0 {
                    push_materialize_warning(
                        warnings,
                        "html_materialized_text_indent_unsupported",
                        "text-indent",
                    );
                    text_indent_warned = true;
                }
                if !justify_warned
                    && line.justify_extra_space.is_finite()
                    && line.justify_extra_space > 0.0
                {
                    push_materialize_warning(
                        warnings,
                        "html_materialized_justify_unsupported",
                        "text-align: justify",
                    );
                    justify_warned = true;
                }
                let truncated = line_index == 0
                    && overflow_line.is_some_and(|entry| entry.kept_bytes < line.text.len());
                let mut content = line.text.clone();
                let mut line_width = line.rect.width.max(1.0);
                let mut decoration_line = line.clone();
                if truncated {
                    let entry = overflow_line.expect("truncation entry checked");
                    let prefix = text_overflow_kept_prefix(&line.text, entry.kept_bytes);
                    let mut truncated_text = String::from(prefix);
                    if entry.ellipsis.is_some() {
                        truncated_text.push_str(TEXT_OVERFLOW_ELLIPSIS);
                    }
                    if !overflow_warned {
                        push_materialize_warning(
                            warnings,
                            "html_materialized_text_overflow_unsupported",
                            "text-overflow: ellipsis",
                        );
                        overflow_warned = true;
                    }
                    if truncated_text.is_empty() {
                        continue;
                    }
                    let measurer = HtmlMeasurer { text };
                    let measured = measurer.measure(&truncated_text, &run.style).width;
                    let fallback = entry.kept_width.max(0.0)
                        + entry.ellipsis.map_or(0.0, |ellipsis| ellipsis.width.max(0.0));
                    let width = if measured.is_finite() && measured > 0.0 {
                        measured
                    } else {
                        fallback
                    };
                    line_width = if width.is_finite() && width > 0.0 {
                        width
                    } else {
                        1.0
                    };
                    content = truncated_text;
                    decoration_line.rect.width = line_width;
                }
                let base = format!("{}:text-{line_index}", parent.as_str());
                let id = unique_id(scene, &base)?;
                let mut node = Node::new(
                    id.clone(),
                    NodeKind::Text {
                        content,
                        style: scene_text_style(&run.style, line_width),
                        box_size: Some(TextBoxSize::Fixed(Vec2::new(
                            line_width,
                            line.rect.height.max(1.0),
                        ))),
                    },
                );
                node.transform.position = Vec3::new(
                    line.rect.x - parent_origin.x,
                    line.rect.y - parent_origin.y,
                    0.0,
                );
                scene.add_node(node)?;
                scene.reparent(&id, Some(parent), None)?;
                created.push(id);
                if !run.decorations.is_empty() {
                    let ascent = layout_line_ascent(text, line, &run.style);
                    let rects = text_decoration_rects(
                        &decoration_line,
                        &run.style,
                        &run.decorations,
                        ascent,
                    );
                    for (decoration_index, decoration) in rects.into_iter().enumerate() {
                        let decoration_id = unique_id(
                            scene,
                            &format!(
                                "{}:text-{line_index}-deco-{decoration_index}",
                                parent.as_str()
                            ),
                        )?;
                        let mut decoration_node = Node::rect(
                            decoration_id.clone(),
                            Vec2::new(decoration.width, decoration.height),
                        );
                        decoration_node.material.fill = Some(decoration.color);
                        decoration_node.transform.position = Vec3::new(
                            decoration.x - parent_origin.x,
                            decoration.y - parent_origin.y,
                            0.0,
                        );
                        scene.add_node(decoration_node)?;
                        scene.reparent(&decoration_id, Some(parent), None)?;
                        created.push(decoration_id);
                    }
                }
            }
        }
        return Ok(());
    }

    let style = compilation.style(layout_box.dom);
    let own_plan = own_text_overflow_plan(compilation, box_id, layout_box, style, text);
    let active_plan = own_plan.as_ref().or_else(|| {
        inherits_text_overflow_plan(layout_box, style)
            .then_some(ellipsis)
            .flatten()
    });
    let paints_own = style.map_or(true, |style| matches!(style.visibility, Visibility::Visible));
    if style.is_some_and(|style| !matches!(style.vertical_align, VerticalAlign::Baseline))
        && !warnings
            .iter()
            .any(|warning| warning.code == "html_materialized_vertical_align_unsupported")
    {
        push_materialize_warning(
            warnings,
            "html_materialized_vertical_align_unsupported",
            "vertical-align",
        );
    }
    let border = layout_box.border_box();
    let base = layout_box
        .scene_id
        .as_ref()
        .map_or_else(|| format!("html:dom:{}", box_id.index()), |id| id.as_str().to_string());
    let group_id = unique_id(scene, &base)?;
    let mut group = Node::group(group_id.clone());
    group.name = base;
    group.transform.position = Vec3::new(
        border.x - parent_origin.x,
        border.y - parent_origin.y,
        0.0,
    );
    if let Some(style) = style {
        group.opacity = style.opacity;
        if paints_own {
            if !matches!(style.background_image, BackgroundImage::None) {
                push_materialize_warning(
                    warnings,
                    "html_materialized_background_image_unsupported",
                    "background-image",
                );
            }
            if !style.box_shadows.is_empty() {
                push_materialize_warning(
                    warnings,
                    "html_materialized_box_shadow_unsupported",
                    "box-shadow (outer and inset)",
                );
            }
        }
    }
    scene.add_node(group)?;
    scene.reparent(&group_id, Some(parent), None)?;
    created.push(group_id.clone());

    if paints_own {
        if let Some(style) = style {
            if style.background_color.a > 0.0 {
                let clip_rect = background_box_rect(layout_box, style.background_clip.as_box());
                if clip_rect.width > 0.0 && clip_rect.height > 0.0 {
                    let background_id = unique_id(scene, &format!("{group_id}:bg"))?;
                    let mut background = Node::rect(
                        background_id.clone(),
                        Vec2::new(clip_rect.width, clip_rect.height),
                    );
                    background.transform.position = Vec3::new(
                        clip_rect.x - border.x,
                        clip_rect.y - border.y,
                        0.0,
                    );
                    background.material.fill = Some(style.background_color);
                    if let NodeKind::Rect { corner_radii, .. } = &mut background.kind {
                        let radius = if style.background_clip == BackgroundClip::BorderBox {
                            html_radius(style, border)
                        } else {
                            0.0
                        };
                        *corner_radii = CornerRadii::uniform(radius);
                    }
                    scene.add_node(background)?;
                    scene.reparent(&background_id, Some(&group_id), None)?;
                    created.push(background_id);
                }
            }
            materialize_border(scene, &group_id, layout_box, style, created, warnings)?;
        }
        if let (Some(style), Some(marker)) = (style, layout_box.marker.as_ref()) {
            if !marker.text.is_empty() {
                let marker_width = marker.rect.width.max(1.0);
                let marker_style = marker_text_style(style);
                let marker_id = unique_id(scene, &format!("{group_id}:marker"))?;
                let mut node = Node::new(
                    marker_id.clone(),
                    NodeKind::Text {
                        content: marker.text.clone(),
                        style: scene_text_style(&marker_style, marker_width),
                        box_size: Some(TextBoxSize::Fixed(Vec2::new(
                            marker_width,
                            marker.rect.height.max(1.0),
                        ))),
                    },
                );
                node.transform.position = Vec3::new(
                    marker.rect.x - border.x,
                    marker.rect.y - border.y,
                    0.0,
                );
                scene.add_node(node)?;
                scene.reparent(&marker_id, Some(&group_id), None)?;
                created.push(marker_id);
            }
        }
    }

    // Deterministic native node order: negative integer z-index participants
    // first (ascending), then flow content in order-modified document order,
    // then zero and positive integer participants (ascending), matching
    // static paint order among direct siblings. Ties keep the order-modified
    // child sequence.
    let ordered = ordered_layout_children(compilation, layout_box);
    let mut children: Vec<(usize, BoxId)> = ordered.iter().copied().enumerate().collect();
    children.sort_by_key(|(index, child)| materialize_z_order_key(compilation, *child, *index));
    for (_, child) in children {
        materialize_box(
            compilation,
            child,
            scene,
            &group_id,
            text,
            Vec2::new(border.x, border.y),
            active_plan,
            created,
            warnings,
        )?;
    }
    if paints_own {
        if let Some(style) = style {
            materialize_outline(scene, &group_id, layout_box, style, created, warnings)?;
        }
    }
    Ok(())
}

fn materialize_z_order_key(compilation: &Compilation, box_id: BoxId, index: usize) -> (u8, i32, usize) {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return (1, 0, index);
    };
    match effective_z_index(compilation, layout_box) {
        Some(z) if z < 0 => (0, z, index),
        Some(z) => (2, z, index),
        None => (1, 0, index),
    }
}

fn materialize_outline(
    scene: &mut Scene,
    group_id: &NodeId,
    layout_box: &LayoutBox,
    style: &ComputedStyle,
    created: &mut Vec<NodeId>,
    warnings: &mut Vec<RenderWarning>,
) -> crate::EngineResult<()> {
    let border = layout_box.border_box();
    let Some(geometry) = outline_geometry(style, border) else {
        return Ok(());
    };
    match geometry.style {
        OutlineStyle::None => {}
        OutlineStyle::Solid => {
            let outline_id = unique_id(scene, &format!("{group_id}:outline"))?;
            let mut node = Node::rect(
                outline_id.clone(),
                Vec2::new(geometry.outer.width, geometry.outer.height),
            );
            node.transform.position = Vec3::new(
                geometry.outer.x - border.x,
                geometry.outer.y - border.y,
                0.0,
            );
            if let NodeKind::Rect { corner_radii, .. } = &mut node.kind {
                *corner_radii = CornerRadii::uniform(geometry.radius);
            }
            node.material.fill = None;
            node.material.stroke = Some(ninocut_scene::Stroke {
                color: geometry.color,
                width: geometry.width,
            });
            scene.add_node(node)?;
            scene.reparent(&outline_id, Some(group_id), None)?;
            created.push(outline_id);
        }
        OutlineStyle::Dashed | OutlineStyle::Dotted => {
            if geometry.radius > 0.0 {
                push_materialize_warning(
                    warnings,
                    "html_materialized_outline_unsupported",
                    "border-radius on dashed/dotted outlines",
                );
                return Ok(());
            }
            let (pieces, pattern_scaled) = outline_pieces(&geometry);
            if pattern_scaled {
                warnings.push(RenderWarning {
                    node: None,
                    code: "html_outline".to_string(),
                    message: "dashed/dotted outline pattern exceeds 256 segments on a side and is scaled to at most 256 segments per side in materialized nodes".to_string(),
                });
            }
            let base_x = geometry.outer.x - border.x;
            let base_y = geometry.outer.y - border.y;
            for (index, piece) in pieces.iter().enumerate() {
                let outline_id = unique_id(scene, &format!("{group_id}:outline-{index}"))?;
                let mut node = Node::rect(outline_id.clone(), Vec2::new(piece.width, piece.height));
                node.transform.position = Vec3::new(base_x + piece.x, base_y + piece.y, 0.0);
                node.material.fill = Some(piece.color);
                scene.add_node(node)?;
                scene.reparent(&outline_id, Some(group_id), None)?;
                created.push(outline_id);
            }
        }
    }
    Ok(())
}

fn materialize_border(
    scene: &mut Scene,
    group_id: &NodeId,
    layout_box: &LayoutBox,
    style: &ComputedStyle,
    created: &mut Vec<NodeId>,
    warnings: &mut Vec<RenderWarning>,
) -> crate::EngineResult<()> {
    let border = layout_box.border_box();
    match plan_border(style, border) {
        BorderPlan::None => {}
        BorderPlan::UniformSolid {
            width,
            color,
            radius,
        } => {
            let border_id = unique_id(scene, &format!("{group_id}:border"))?;
            let mut node = Node::rect(border_id.clone(), Vec2::new(border.width, border.height));
            if let NodeKind::Rect { corner_radii, .. } = &mut node.kind {
                *corner_radii = CornerRadii::uniform(radius);
            }
            node.material.fill = None;
            node.material.stroke = Some(ninocut_scene::Stroke { color, width });
            scene.add_node(node)?;
            scene.reparent(&border_id, Some(group_id), None)?;
            created.push(border_id);
        }
        BorderPlan::Pieces {
            pieces,
            radius,
            pattern_scaled,
            ..
        } => {
            if radius > 0.0 {
                push_materialize_warning(
                    warnings,
                    "html_materialized_border_unsupported",
                    "border-radius on dashed/dotted or per-side borders",
                );
                return Ok(());
            }
            if pattern_scaled {
                warnings.push(RenderWarning {
                    node: None,
                    code: "html_border".to_string(),
                    message: "dashed/dotted border pattern exceeds 256 segments on a side and is scaled to at most 256 segments per side in materialized nodes".to_string(),
                });
            }
            for (index, piece) in pieces.iter().enumerate() {
                let border_id = unique_id(scene, &format!("{group_id}:border-{index}"))?;
                let mut node = Node::rect(border_id.clone(), Vec2::new(piece.width, piece.height));
                node.transform.position = Vec3::new(piece.x, piece.y, 0.0);
                node.material.fill = Some(piece.color);
                scene.add_node(node)?;
                scene.reparent(&border_id, Some(group_id), None)?;
                created.push(border_id);
            }
        }
    }
    Ok(())
}

fn unique_id(scene: &Scene, base: &str) -> crate::EngineResult<NodeId> {
    for suffix in 0..1000 {
        let candidate = if suffix == 0 {
            base.to_string()
        } else {
            format!("{base}:{suffix}")
        };
        if let Ok(id) = NodeId::new(candidate) {
            if scene.node(&id).is_none() {
                return Ok(id);
            }
        }
    }
    Err(crate::EngineError::invalid("could not allocate a stable HTML node id"))
}

/// Computed text style used by generated list markers.
///
/// Marker glyphs are laid out in their own marker rectangle at its left edge;
/// the list item's text alignment and text indent do not move marker text.
fn marker_text_style(style: &ComputedStyle) -> HtmlTextStyle {
    let mut text = style.text_style();
    text.text_align = HtmlTextAlign::Left;
    text.text_indent = 0.0;
    text
}

fn scene_text_style(style: &HtmlTextStyle, width: f32) -> SceneTextStyle {
    SceneTextStyle {
        font_family: style
            .font_family
            .first()
            .cloned()
            .unwrap_or_else(|| "sans-serif".to_string()),
        font_size: style.font_size,
        font_weight: style.font_weight,
        font_style: match style.font_style {
            ninocut_html::style::FontStyle::Normal => SceneFontStyle::Normal,
            ninocut_html::style::FontStyle::Italic => SceneFontStyle::Italic,
            ninocut_html::style::FontStyle::Oblique => SceneFontStyle::Oblique,
        },
        color: style.color,
        line_height: (style.line_height / style.font_size).max(0.01),
        // Native scene text passes this pixel value to cosmic-text, which adds
        // it to every shaped glyph advance, including the final glyph and each
        // glyph in a multi-glyph cluster. HTML layout measures through
        // `HtmlMeasurer` with the same native style, so materialized text keeps
        // the compiled HTML line widths.
        letter_spacing: finite_or_zero(style.letter_spacing),
        align: match style.text_align {
            HtmlTextAlign::Left => SceneTextAlign::Left,
            HtmlTextAlign::Center => SceneTextAlign::Center,
            HtmlTextAlign::Right => SceneTextAlign::Right,
            HtmlTextAlign::Justify => SceneTextAlign::Justify,
        },
        max_width: Some(width.max(1.0)),
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_html(
    node: &NodeId,
    markup: &str,
    forced_states: Option<&ForcedStates>,
    local_bounds: Rect,
    world: Affine,
    opacity: f32,
    cache: &Mutex<HtmlCache>,
    text_renderer: &Mutex<TextRenderer>,
    display: &mut DisplayList,
    warnings: &mut Vec<RenderWarning>,
) {
    if local_bounds.width <= 0.0 || local_bounds.height <= 0.0 {
        push_warning(
            warnings,
            node,
            "html_empty_box",
            "HTML node has no positive content box",
        );
        return;
    }
    let width = local_bounds.width.round().max(1.0) as u32;
    let height = local_bounds.height.round().max(1.0) as u32;
    let empty_states = ForcedStates::default();
    let forced_states = forced_states.unwrap_or(&empty_states);
    let compilation = {
        let mut cache = lock_cache(cache);
        match cache.compilation(node, markup, width, height, forced_states, text_renderer) {
            Ok(compilation) => compilation,
            Err(error) => {
                push_warning(
                    warnings,
                    node,
                    "html_compile_error",
                    &format!("HTML/CSS compilation failed: {error}"),
                );
                return;
            }
        }
    };

    for diagnostic in compilation.diagnostics.iter() {
        push_warning(
            warnings,
            node,
            &format!("html_{}", diagnostic.code.as_str()),
            &diagnostic.message,
        );
    }

    let Some(root) = compilation.layout.root else {
        return;
    };
    let clip = world.transform_rect(local_bounds);
    if world.m12.abs() > 1.0e-4 || world.m21.abs() > 1.0e-4 {
        push_warning(
            warnings,
            node,
            "html_clip_approximated",
            "HTML overflow clipping is approximated for rotated nodes",
        );
    }
    if !opacity.is_finite() || opacity <= 0.0 {
        return;
    }
    let start = display.layers.len();
    paint_box(
        &compilation,
        root,
        Vec2::new(local_bounds.x, local_bounds.y),
        world,
        clip,
        node,
        text_renderer,
        &mut display.layers,
        warnings,
    );
    if opacity < 1.0 && display.layers.len() > start {
        let inner = display.layers.split_off(start);
        display.push(Layer::group(node.clone(), inner).with_opacity(opacity));
    }
}

pub(crate) fn css_transform_affine(
    style: Option<&ninocut_html::style::ComputedStyle>,
    layout_box: &LayoutBox,
    origin: Vec2,
) -> Affine {
    let Some(style) = style else {
        return Affine::IDENTITY;
    };
    if style.transform.is_empty() {
        return Affine::IDENTITY;
    }
    let border = layout_box.border_box();
    let center = Vec2::new(origin.x + border.x + border.width * 0.5, origin.y + border.y + border.height * 0.5);
    let mut matrix = Affine::IDENTITY;
    for operation in &style.transform {
        let local = match operation {
            TransformOp::Translate { x, y } => {
                let dx = x.resolve(border.width).unwrap_or(0.0);
                let dy = y.resolve(border.height).unwrap_or(0.0);
                Affine {
                    tx: dx,
                    ty: dy,
                    ..Affine::IDENTITY
                }
            }
            TransformOp::TranslateX(x) => Affine { tx: x.resolve(border.width).unwrap_or(0.0), ..Affine::IDENTITY },
            TransformOp::TranslateY(y) => Affine { ty: y.resolve(border.height).unwrap_or(0.0), ..Affine::IDENTITY },
            TransformOp::Scale { x, y } => Affine { m11: *x, m22: *y, ..Affine::IDENTITY },
            TransformOp::ScaleX(x) => Affine { m11: *x, ..Affine::IDENTITY },
            TransformOp::ScaleY(y) => Affine { m22: *y, ..Affine::IDENTITY },
            TransformOp::Rotate(degrees) => {
                // CSS angles are clockwise in y-down screen coordinates, and
                // Affine stores the column-vector matrix [m11 m21; m12 m22].
                let radians = degrees.to_radians();
                let (sin, cos) = radians.sin_cos();
                Affine { m11: cos, m12: sin, m21: -sin, m22: cos, ..Affine::IDENTITY }
            }
            TransformOp::Skew { x, y } => Affine {
                // skewX shears x by y (m21); skewY shears y by x (m12).
                m12: y.to_radians().tan(),
                m21: x.to_radians().tan(),
                ..Affine::IDENTITY
            },
        };
        matrix = matrix.compose(local);
    }
    let to_center = Affine { tx: center.x, ty: center.y, ..Affine::IDENTITY };
    let from_center = Affine { tx: -center.x, ty: -center.y, ..Affine::IDENTITY };
    to_center.compose(matrix).compose(from_center)
}
#[allow(clippy::too_many_arguments)]
fn paint_box_background(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
            paint_box_shadows(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                display,
                warnings,
            );
            if style.background_color.a > 0.0 {
                let border = layout_box.border_box();
                let clip_rect = background_box_rect(layout_box, style.background_clip.as_box());
                if clip_rect.width > 0.0 && clip_rect.height > 0.0 {
                    let radius = if style.background_clip == BackgroundClip::BorderBox {
                        html_radius(style, border)
                    } else {
                        0.0
                    };
                    let layer_id = layer_id(layout_box, html_node, "bg");
                    let layer = Layer::rounded(
                        layer_id,
                        Rect::new(
                            origin.x + clip_rect.x,
                            origin.y + clip_rect.y,
                            clip_rect.width,
                            clip_rect.height,
                        ),
                        style.background_color,
                        radius,
                    )
                    .with_affine(world)
                    .with_clip(clip);
                    display.push(layer);
                }
            }
            // CSS paints the background image over the background color.
            paint_background_gradient(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                display,
                warnings,
            );
            paint_inset_box_shadows(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                display,
                warnings,
            );
            paint_border(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                display,
                warnings,
            );
}

#[allow(clippy::too_many_arguments)]
fn paint_box_text(
    compilation: &Compilation,
    box_id: BoxId,
    layout_box: &LayoutBox,
    ellipsis_plan: Option<&BlockTextOverflowPlan>,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    if let Some(text) = &layout_box.text {
            let word_spacing = finite_or_zero(text.style.word_spacing);
            let overflow_line = ellipsis_plan.and_then(|plan| plan.line(box_id));
            for (line_index, line) in text.lines.iter().enumerate() {
                if line.text.trim().is_empty() {
                    continue;
                }
                if line_index == 0
                    && overflow_line.is_some_and(|entry| entry.kept_bytes < line.text.len())
                {
                    if let Some(entry) = overflow_line {
                        paint_truncated_text_line(
                            compilation,
                            layout_box,
                            text,
                            line,
                            line_index,
                            entry,
                            ellipsis_plan.and_then(|plan| plan.content()),
                            origin,
                            world,
                            clip,
                            html_node,
                            text_renderer,
                            display,
                            warnings,
                        );
                    }
                    continue;
                }
                let justify_extra = finite_or_zero(line.justify_extra_space);
                let justify_extra = if justify_extra > 0.0 {
                    justify_extra
                } else {
                    0.0
                };
                let has_line_spacing = word_spacing != 0.0 || justify_extra > 0.0;
                let mut native = native_style(
                    &text.style,
                    if has_line_spacing {
                        None
                    } else {
                        Some(line.rect.width.max(1.0))
                    },
                );
                if has_line_spacing {
                    native.align = TextAlign::Left;
                }
                let effective_word_spacing = if has_line_spacing {
                    let mut renderer = lock_text(text_renderer);
                    let style_spacing = if word_spacing == 0.0 {
                        0.0
                    } else {
                        effective_word_spacing(&mut renderer, &native, word_spacing)
                    };
                    let combined = style_spacing + justify_extra;
                    if combined.is_finite() {
                        combined
                    } else {
                        style_spacing
                    }
                } else {
                    0.0
                };
                let width = line.rect.width.ceil().max(1.0) as u32;
                let height = line.rect.height.ceil().max(1.0) as u32;
                if let Some(computed) = text_parent_style(compilation, layout_box) {
                    // Text shadows paint below the glyphs; the first CSS shadow is
                    // on top, so push them back to front.
                    for (shadow_index, shadow) in computed.text_shadows.iter().enumerate().rev() {
                        if shadow.color.a <= 0.0
                            || !shadow.offset_x.is_finite()
                            || !shadow.offset_y.is_finite()
                            || !shadow.blur.is_finite()
                        {
                            continue;
                        }
                        let mut shadow_style = native.clone();
                        shadow_style.color = shadow.color;
                        let mut renderer = lock_text(text_renderer);
                        let shadow_rendered = if has_line_spacing {
                            renderer.render_with_word_spacing(
                                &line.text,
                                &shadow_style,
                                effective_word_spacing,
                                &line.tab_generated_space_offsets,
                                width,
                                height,
                            )
                        } else {
                            renderer.render(&line.text, &shadow_style, width, height)
                        };
                        match shadow_rendered {
                            Ok(rendered) => {
                                let frame = Arc::new(rendered.frame);
                                let mut layer = Layer::image(
                                    layer_id(
                                        layout_box,
                                        html_node,
                                        &format!("text-{line_index}-shadow-{shadow_index}"),
                                    ),
                                    Rect::new(
                                        origin.x + line.rect.x + shadow.offset_x,
                                        origin.y + line.rect.y + shadow.offset_y,
                                        frame.width() as f32,
                                        frame.height() as f32,
                                    ),
                                    frame,
                                )
                                .with_affine(world)
                                .with_clip(clip);
                                if shadow.blur > 0.0 {
                                    if shadow.blur > ninocut_render::MAX_BLUR_RADIUS {
                                        push_warning(
                                            warnings,
                                            html_node,
                                            "html_blur_clamped",
                                            "text-shadow blur exceeds the supported maximum and is clamped",
                                        );
                                    }
                                    layer = layer.with_effect(LayerEffect::Blur {
                                        radius: shadow.blur,
                                    });
                                }
                                // Text shadows paint below glyphs and inside the
                                // same clip and element opacity group as the text.
                                display.push(layer);
                            }
                            Err(error) => push_warning(
                                warnings,
                                html_node,
                                "html_text_shadow_error",
                                &format!("HTML text shadow rasterization failed: {error}"),
                            ),
                        }
                    }
                }
                let mut renderer = lock_text(text_renderer);
                let rendered = if has_line_spacing {
                    renderer.render_with_word_spacing(
                        &line.text,
                        &native,
                        effective_word_spacing,
                        &line.tab_generated_space_offsets,
                        width,
                        height,
                    )
                } else {
                    renderer.render(&line.text, &native, width, height)
                };
                match rendered {
                    Ok(rendered) => {
                        push_text_warnings(warnings, html_node, rendered.warnings());
                        let ascent = rendered
                            .layout
                            .lines
                            .first()
                            .map_or(line.rect.height * 0.8, |laid_out| laid_out.baseline);
                        let frame = Arc::new(rendered.frame);
                        let layer = Layer::image(
                            layer_id(layout_box, html_node, &format!("text-{line_index}")),
                            Rect::new(
                                origin.x + line.rect.x,
                                origin.y + line.rect.y,
                                frame.width() as f32,
                                frame.height() as f32,
                            ),
                            frame,
                        )
                        .with_affine(world)
                        .with_clip(clip);
                        display.push(layer);
                        if !text.decorations.is_empty() {
                            let rects =
                                text_decoration_rects(line, &text.style, &text.decorations, ascent);
                            for (decoration_index, decoration) in rects.into_iter().enumerate() {
                                let layer = Layer::rounded(
                                    layer_id(
                                        layout_box,
                                        html_node,
                                        &format!("text-{line_index}-deco-{decoration_index}"),
                                    ),
                                    Rect::new(
                                        origin.x + decoration.x,
                                        origin.y + decoration.y,
                                        decoration.width,
                                        decoration.height,
                                    ),
                                    decoration.color,
                                    0.0,
                                )
                                .with_affine(world)
                                .with_clip(clip);
                                display.push(layer);
                            }
                        }
                    }
                    Err(error) => push_warning(
                        warnings,
                        html_node,
                        "html_text_error",
                        &format!("HTML text rasterization failed: {error}"),
                    ),
                }
            }
    }
}

/// Paint the generated CSS list marker attached to a supported `li` box.
///
/// The marker inherits the list item's computed text style (font, weight,
/// color, letter spacing) and paints inside the list item's transform,
/// opacity group, and HTML clip like its text.
#[allow(clippy::too_many_arguments)]
fn paint_box_marker(
    compilation: &Compilation,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    let Some(marker) = layout_box.marker.as_ref() else {
        return;
    };
    if marker.text.is_empty() {
        return;
    }
    let Some(style) = text_parent_style(compilation, layout_box) else {
        return;
    };
    let text_style = marker_text_style(style);
    let marker_width = marker.rect.width.max(1.0);
    let native = native_style(&text_style, Some(marker_width));
    let width = marker.rect.width.ceil().max(1.0) as u32;
    let height = marker.rect.height.ceil().max(1.0) as u32;
    let mut renderer = lock_text(text_renderer);
    match renderer.render(&marker.text, &native, width, height) {
        Ok(rendered) => {
            push_text_warnings(warnings, html_node, rendered.warnings());
            let frame = Arc::new(rendered.frame);
            let layer = Layer::image(
                layer_id(layout_box, html_node, "marker"),
                Rect::new(
                    origin.x + marker.rect.x,
                    origin.y + marker.rect.y,
                    frame.width() as f32,
                    frame.height() as f32,
                ),
                frame,
            )
            .with_affine(world)
            .with_clip(clip);
            display.push(layer);
        }
        Err(error) => push_warning(
            warnings,
            html_node,
            "html_text_error",
            &format!("HTML list marker rasterization failed: {error}"),
        ),
    }
}

struct TruncatedTextPiece<'a> {
    text: &'a str,
    x: f32,
    width: f32,
    tab_offsets: Vec<usize>,
    suffix: &'static str,
}

/// Paint the kept prefix and U+2026 ellipsis of one truncated single-line
/// text fragment with the fragment's style, shadows, and decorations clipped
/// at the block content box right edge.
#[allow(clippy::too_many_arguments)]
fn paint_truncated_text_line(
    compilation: &Compilation,
    layout_box: &LayoutBox,
    text: &ninocut_html::layout::TextRun,
    line: &TextLine,
    line_index: usize,
    entry: &TextOverflowLinePlan,
    block_content: Option<Rect>,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    let prefix = text_overflow_kept_prefix(&line.text, entry.kept_bytes);
    let mut pieces: Vec<TruncatedTextPiece<'_>> = Vec::new();
    if !prefix.is_empty() {
        let width = if entry.kept_width.is_finite() {
            entry.kept_width.max(0.0)
        } else {
            0.0
        };
        let tab_offsets = line
            .tab_generated_space_offsets
            .iter()
            .copied()
            .filter(|offset| *offset < prefix.len())
            .collect();
        pieces.push(TruncatedTextPiece {
            text: prefix,
            x: line.rect.x,
            width,
            tab_offsets,
            suffix: "prefix",
        });
    }
    if let Some(ellipsis) = entry.ellipsis {
        let width = if ellipsis.width.is_finite() {
            ellipsis.width.max(0.0)
        } else {
            0.0
        };
        let x = if ellipsis.x.is_finite() {
            ellipsis.x
        } else {
            line.rect.x
        };
        pieces.push(TruncatedTextPiece {
            text: TEXT_OVERFLOW_ELLIPSIS,
            x,
            width,
            tab_offsets: Vec::new(),
            suffix: "ellipsis",
        });
    }
    if pieces.is_empty() {
        return;
    }

    let mut line_clip = clip;
    if let Some(content) = block_content {
        let block_rect = Rect::new(
            origin.x + content.x,
            origin.y + content.y,
            content.width.max(0.0),
            content.height.max(0.0),
        );
        let screen = world.transform_rect(block_rect);
        let content_right = screen.x + screen.width;
        let clip_right = line_clip.x + line_clip.width;
        if content_right.is_finite() && clip_right.is_finite() && content_right < clip_right {
            line_clip.width = (content_right - line_clip.x).max(0.0);
        }
        if !(line_clip.width.is_finite() && line_clip.width > 0.0) {
            return;
        }
    }

    let word_spacing = finite_or_zero(text.style.word_spacing);
    let justify_extra = finite_or_zero(line.justify_extra_space);
    let justify_extra = if justify_extra > 0.0 {
        justify_extra
    } else {
        0.0
    };
    let has_line_spacing = word_spacing != 0.0 || justify_extra > 0.0;
    let mut base_native = native_style(&text.style, None);
    if has_line_spacing {
        base_native.align = TextAlign::Left;
    }
    let effective_word_spacing = if has_line_spacing {
        let mut renderer = lock_text(text_renderer);
        let style_spacing = if word_spacing == 0.0 {
            0.0
        } else {
            effective_word_spacing(&mut renderer, &base_native, word_spacing)
        };
        let combined = style_spacing + justify_extra;
        if combined.is_finite() {
            combined
        } else {
            style_spacing
        }
    } else {
        0.0
    };
    let height = line.rect.height.ceil().max(1.0) as u32;
    let resolve_native = |piece: &TruncatedTextPiece<'_>, color: Option<Color>| {
        let mut native = native_style(
            &text.style,
            if has_line_spacing {
                None
            } else {
                Some(piece.width.max(1.0))
            },
        );
        native.align = TextAlign::Left;
        if let Some(color) = color {
            native.color = color;
        }
        (native, piece.width.ceil().max(1.0) as u32)
    };

    if let Some(computed) = text_parent_style(compilation, layout_box) {
        for (shadow_index, shadow) in computed.text_shadows.iter().enumerate().rev() {
            if shadow.color.a <= 0.0
                || !shadow.offset_x.is_finite()
                || !shadow.offset_y.is_finite()
                || !shadow.blur.is_finite()
            {
                continue;
            }
            for piece in &pieces {
                let (shadow_style, width) = resolve_native(piece, Some(shadow.color));
                let mut renderer = lock_text(text_renderer);
                let shadow_rendered = if has_line_spacing {
                    renderer.render_with_word_spacing(
                        piece.text,
                        &shadow_style,
                        effective_word_spacing,
                        &piece.tab_offsets,
                        width,
                        height,
                    )
                } else {
                    renderer.render(piece.text, &shadow_style, width, height)
                };
                match shadow_rendered {
                    Ok(rendered) => {
                        let frame = Arc::new(rendered.frame);
                        let suffix = format!(
                            "text-{line_index}-shadow-{shadow_index}-{}",
                            piece.suffix
                        );
                        let mut layer = Layer::image(
                            layer_id(layout_box, html_node, &suffix),
                            Rect::new(
                                origin.x + piece.x + shadow.offset_x,
                                origin.y + line.rect.y + shadow.offset_y,
                                frame.width() as f32,
                                frame.height() as f32,
                            ),
                            frame,
                        )
                        .with_affine(world)
                        .with_clip(line_clip);
                        if shadow.blur > 0.0 {
                            if shadow.blur > ninocut_render::MAX_BLUR_RADIUS {
                                push_warning(
                                    warnings,
                                    html_node,
                                    "html_blur_clamped",
                                    "text-shadow blur exceeds the supported maximum and is clamped",
                                );
                            }
                            layer = layer.with_effect(LayerEffect::Blur {
                                radius: shadow.blur,
                            });
                        }
                        display.push(layer);
                    }
                    Err(error) => push_warning(
                        warnings,
                        html_node,
                        "html_text_shadow_error",
                        &format!("HTML text shadow rasterization failed: {error}"),
                    ),
                }
            }
        }
    }

    let mut ascent: Option<f32> = None;
    for piece in &pieces {
        let (native, width) = resolve_native(piece, None);
        let mut renderer = lock_text(text_renderer);
        let rendered = if has_line_spacing {
            renderer.render_with_word_spacing(
                piece.text,
                &native,
                effective_word_spacing,
                &piece.tab_offsets,
                width,
                height,
            )
        } else {
            renderer.render(piece.text, &native, width, height)
        };
        match rendered {
            Ok(rendered) => {
                push_text_warnings(warnings, html_node, rendered.warnings());
                if ascent.is_none() {
                    ascent = rendered
                        .layout
                        .lines
                        .first()
                        .map(|laid_out| laid_out.baseline);
                }
                let frame = Arc::new(rendered.frame);
                let suffix = format!("text-{line_index}-{}", piece.suffix);
                let layer = Layer::image(
                    layer_id(layout_box, html_node, &suffix),
                    Rect::new(
                        origin.x + piece.x,
                        origin.y + line.rect.y,
                        frame.width() as f32,
                        frame.height() as f32,
                    ),
                    frame,
                )
                .with_affine(world)
                .with_clip(line_clip);
                display.push(layer);
            }
            Err(error) => push_warning(
                warnings,
                html_node,
                "html_text_error",
                &format!("HTML text rasterization failed: {error}"),
            ),
        }
    }

    if !text.decorations.is_empty() {
        let deco_end = pieces
            .iter()
            .map(|piece| piece.x + piece.width)
            .fold(line.rect.x, f32::max);
        let deco_width = (deco_end - line.rect.x).max(0.0);
        let deco_line = TextLine {
            text: String::new(),
            rect: Rect::new(line.rect.x, line.rect.y, deco_width, line.rect.height),
            tab_generated_space_offsets: Vec::new(),
            justify_extra_space: 0.0,
        };
        let ascent =
            ascent.unwrap_or_else(|| layout_line_ascent(text_renderer, line, &text.style));
        let rects = text_decoration_rects(&deco_line, &text.style, &text.decorations, ascent);
        for (decoration_index, decoration) in rects.into_iter().enumerate() {
            let layer = Layer::rounded(
                layer_id(
                    layout_box,
                    html_node,
                    &format!("text-{line_index}-deco-{decoration_index}"),
                ),
                Rect::new(
                    origin.x + decoration.x,
                    origin.y + decoration.y,
                    decoration.width,
                    decoration.height,
                ),
                decoration.color,
                0.0,
            )
            .with_affine(world)
            .with_clip(line_clip);
            display.push(layer);
        }
    }
}

#[derive(Default)]
struct ZBucket {
    negative: Vec<ZEntry>,
    non_negative: Vec<ZEntry>,
    next_order: usize,
}

struct ZEntry {
    z: i32,
    order: usize,
    layers: Vec<Layer>,
}

impl ZBucket {
    fn push(&mut self, z: i32, layers: Vec<Layer>) {
        let order = self.next_order;
        self.next_order += 1;
        let entry = ZEntry { z, order, layers };
        if z < 0 {
            self.negative.push(entry);
        } else {
            self.non_negative.push(entry);
        }
    }

    fn emit_negative(&mut self, out: &mut Vec<Layer>) {
        self.negative.sort_by_key(|entry| (entry.z, entry.order));
        for entry in self.negative.drain(..) {
            out.extend(entry.layers);
        }
    }

    fn emit_non_negative(&mut self, out: &mut Vec<Layer>) {
        self.non_negative.sort_by_key(|entry| (entry.z, entry.order));
        for entry in self.non_negative.drain(..) {
            out.extend(entry.layers);
        }
    }
}

/// Effective CSS `z-index` stacking level for a layout box.
///
/// Per CSS, `z-index` only applies to positioned elements (`relative`,
/// `absolute`, `fixed`) and flex/grid items; unpositioned boxes keep legacy
/// paint order even when an integer is authored.
pub(crate) fn effective_z_index(compilation: &Compilation, layout_box: &LayoutBox) -> Option<i32> {
    if layout_box.kind != BoxKind::Element {
        return None;
    }
    let style = compilation.style(layout_box.dom)?;
    let value = style.z_index.integer()?;
    if style.position.is_positioned() {
        return Some(value);
    }
    let is_item = compilation
        .dom
        .parent(layout_box.dom)
        .and_then(|parent| compilation.style(parent))
        .is_some_and(|parent| matches!(parent.display, Display::Flex | Display::Grid));
    is_item.then_some(value)
}

/// Whether a direct child box participates in its flex/grid parent's
/// `order`-modified sequence (in-flow element item only).
fn is_order_item(compilation: &Compilation, box_id: BoxId) -> bool {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return false;
    };
    if layout_box.kind != BoxKind::Element {
        return false;
    }
    compilation
        .style(layout_box.dom)
        .is_some_and(|style| !style.position.is_out_of_flow())
}

/// Direct children of a layout box in order-modified sequence.
///
/// For a `Display::Flex` or `Display::Grid` container, its direct in-flow
/// element children are stably sorted by `(order, DOM index)` and written
/// back into the same child slots. Non-flex/grid containers and ineligible
/// children (text and out-of-flow boxes) keep their original layout order and
/// slots, so `order` is a no-op there.
pub(crate) fn ordered_layout_children<'a>(
    compilation: &Compilation,
    layout_box: &'a LayoutBox,
) -> Cow<'a, [BoxId]> {
    let children = layout_box.children.as_slice();
    let is_container = layout_box.kind == BoxKind::Element
        && compilation
            .style(layout_box.dom)
            .is_some_and(|style| matches!(style.display, Display::Flex | Display::Grid));
    if !is_container || children.len() < 2 {
        return Cow::Borrowed(children);
    }
    let mut eligible: Vec<(usize, i32, usize)> = Vec::new();
    for (index, child) in children.iter().copied().enumerate() {
        if !is_order_item(compilation, child) {
            continue;
        }
        let Some(child_box) = compilation.layout.get(child) else {
            continue;
        };
        let Some(style) = compilation.style(child_box.dom) else {
            continue;
        };
        eligible.push((index, style.order, child_box.dom.index()));
    }
    if eligible.len() < 2 || eligible.iter().all(|(_, order, _)| *order == 0) {
        return Cow::Borrowed(children);
    }
    let mut sorted = eligible.clone();
    sorted.sort_by_key(|(_, order, dom_index)| (*order, *dom_index));
    let mut out = children.to_vec();
    for (slot, source) in eligible.iter().zip(sorted.iter()) {
        out[slot.0] = children[source.0];
    }
    Cow::Owned(out)
}

/// Paint the root HTML box as its own stacking context.
#[allow(clippy::too_many_arguments)]
fn paint_box(
    compilation: &Compilation,
    box_id: BoxId,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    layers: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return;
    };
    let painted = paint_context_box(
        compilation,
        box_id,
        layout_box,
        None,
        origin,
        world,
        clip,
        html_node,
        text_renderer,
        warnings,
    );
    layers.extend(painted);
}

/// Paint one box as a stacking context root (the HTML root, an integer
/// `z-index` participant, or an opacity paint group boundary).
#[allow(clippy::too_many_arguments)]
fn paint_context_box(
    compilation: &Compilation,
    box_id: BoxId,
    layout_box: &LayoutBox,
    ellipsis: Option<&BlockTextOverflowPlan>,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    warnings: &mut Vec<RenderWarning>,
) -> Vec<Layer> {
    let style = compilation.style(layout_box.dom);
    let own_plan = own_text_overflow_plan(compilation, box_id, layout_box, style, text_renderer);
    let active_plan = own_plan.as_ref().or_else(|| {
        inherits_text_overflow_plan(layout_box, style)
            .then_some(ellipsis)
            .flatten()
    });
    let visibility = text_parent_style(compilation, layout_box)
        .map_or(Visibility::Visible, |style| style.visibility);
    let paints_own = matches!(visibility, Visibility::Visible);
    let box_opacity = style.map_or(1.0, |style| {
        if style.opacity.is_finite() {
            style.opacity.clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    if box_opacity <= 0.0 {
        return Vec::new();
    }
    let world = world.compose(css_transform_affine(style, layout_box, origin));

    let mut base = Vec::new();
    if let Some(style) = style {
        if paints_own {
            paint_box_background(
                style,
                layout_box,
                origin,
                world,
                clip,
                html_node,
                &mut base,
                warnings,
            );
        }
        if style.overflow != Overflow::Visible {
            push_warning(
                warnings,
                html_node,
                "html_overflow",
                "CSS overflow clipping is approximated by the HTML node box",
            );
        }
    }

    let mut flow = Vec::new();
    if paints_own {
        paint_box_text(
            compilation,
            box_id,
            layout_box,
            active_plan,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            &mut flow,
            warnings,
        );
        paint_box_marker(
            compilation,
            layout_box,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            &mut flow,
            warnings,
        );
    }
    let mut bucket = ZBucket::default();
    let ordered = ordered_layout_children(compilation, layout_box);
    for child in ordered.iter().copied() {
        paint_box_member(
            compilation,
            child,
            active_plan,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            &mut flow,
            warnings,
            &mut bucket,
        );
    }
    let mut outline = Vec::new();
    if paints_own {
        if let Some(style) = style {
            paint_outline(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                &mut outline,
                warnings,
            );
        }
    }

    let mut out = base;
    bucket.emit_negative(&mut out);
    out.extend(flow);
    bucket.emit_non_negative(&mut out);
    out.extend(outline);

    if box_opacity < 1.0 && !out.is_empty() {
        out = vec![
            Layer::group(layer_id(layout_box, html_node, "opacity"), out)
                .with_opacity(box_opacity),
        ];
    }
    out
}

/// Paint a child member of the current stacking context. Integer
/// `z-index` participants are captured into the context's ordering buckets;
/// other boxes paint in flow order while forwarding their participating
/// descendants to the same context.
#[allow(clippy::too_many_arguments)]
fn paint_box_member(
    compilation: &Compilation,
    box_id: BoxId,
    ellipsis: Option<&BlockTextOverflowPlan>,
    origin: Vec2,
    world: Affine,
    clip: Rect,
    html_node: &NodeId,
    text_renderer: &Mutex<TextRenderer>,
    flow: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
    bucket: &mut ZBucket,
) {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return;
    };
    let style = compilation.style(layout_box.dom);
    let own_plan = own_text_overflow_plan(compilation, box_id, layout_box, style, text_renderer);
    let active_plan = own_plan.as_ref().or_else(|| {
        inherits_text_overflow_plan(layout_box, style)
            .then_some(ellipsis)
            .flatten()
    });
    if layout_box.kind == BoxKind::Element {
        if let Some(z) = effective_z_index(compilation, layout_box) {
            let layers = paint_context_box(
                compilation,
                box_id,
                layout_box,
                active_plan,
                origin,
                world,
                clip,
                html_node,
                text_renderer,
                warnings,
            );
            if !layers.is_empty() {
                bucket.push(z, layers);
            }
            return;
        }
    }
    let visibility = text_parent_style(compilation, layout_box)
        .map_or(Visibility::Visible, |style| style.visibility);
    let paints_own = matches!(visibility, Visibility::Visible);
    let box_opacity = style.map_or(1.0, |style| {
        if style.opacity.is_finite() {
            style.opacity.clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    if box_opacity <= 0.0 {
        return;
    }
    // Existing opacity groups isolate their descendants; keep z-index
    // ordering inside the group so the group's flattened opacity is preserved.
    if box_opacity < 1.0 {
        let local = paint_context_box(
            compilation,
            box_id,
            layout_box,
            active_plan,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            warnings,
        );
        flow.extend(local);
        return;
    }
    let world = world.compose(css_transform_affine(style, layout_box, origin));
    if let Some(style) = style {
        if paints_own {
            paint_box_background(
                style,
                layout_box,
                origin,
                world,
                clip,
                html_node,
                flow,
                warnings,
            );
        }
        if style.overflow != Overflow::Visible {
            push_warning(
                warnings,
                html_node,
                "html_overflow",
                "CSS overflow clipping is approximated by the HTML node box",
            );
        }
    }
    if paints_own {
        paint_box_text(
            compilation,
            box_id,
            layout_box,
            active_plan,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            flow,
            warnings,
        );
        paint_box_marker(
            compilation,
            layout_box,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            flow,
            warnings,
        );
    }
    let ordered = ordered_layout_children(compilation, layout_box);
    for child in ordered.iter().copied() {
        paint_box_member(
            compilation,
            child,
            active_plan,
            origin,
            world,
            clip,
            html_node,
            text_renderer,
            flow,
            warnings,
            bucket,
        );
    }
    if paints_own {
        if let Some(style) = style {
            paint_outline(
                style,
                layout_box,
                origin,
                world,
                1.0,
                clip,
                html_node,
                flow,
                warnings,
            );
        }
    }
}

const MAX_BORDER_SEGMENTS_PER_SIDE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
struct BorderSide {
    width: f32,
    style: BorderStyle,
    color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BorderPiece {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: Color,
}

enum BorderPlan {
    None,
    UniformSolid {
        width: f32,
        color: Color,
        radius: f32,
    },
    Pieces {
        pieces: Vec<BorderPiece>,
        radius: f32,
        pattern_scaled: bool,
    },
}

fn border_sides(style: &ComputedStyle) -> [BorderSide; 4] {
    let widths = style.effective_border_width();
    let clamp = |width: f32| if width.is_finite() { width.max(0.0) } else { 0.0 };
    [
        BorderSide {
            width: clamp(widths.top),
            style: style.border_style.top,
            color: style.border_color.top,
        },
        BorderSide {
            width: clamp(widths.right),
            style: style.border_style.right,
            color: style.border_color.right,
        },
        BorderSide {
            width: clamp(widths.bottom),
            style: style.border_style.bottom,
            color: style.border_color.bottom,
        },
        BorderSide {
            width: clamp(widths.left),
            style: style.border_style.left,
            color: style.border_color.left,
        },
    ]
}

fn plan_border(style: &ComputedStyle, border: Rect) -> BorderPlan {
    let sides = border_sides(style);
    let painted = |side: &BorderSide| {
        side.width > 0.0 && side.style.is_visible() && side.color.a > 0.0
    };
    if !sides.iter().any(painted) {
        return BorderPlan::None;
    }
    let radius = html_radius(style, border);
    let uniform = sides.iter().all(|side| {
        (side.width - sides[0].width).abs() < 1.0e-4
            && side.style == BorderStyle::Solid
            && side.color == sides[0].color
    }) && sides[0].width > 0.0
        && sides[0].style == BorderStyle::Solid
        && sides[0].color.a > 0.0;
    if uniform {
        return BorderPlan::UniformSolid {
            width: sides[0].width,
            color: sides[0].color,
            radius,
        };
    }
    let mut pieces = Vec::new();
    let mut pattern_scaled = false;
    push_border_pieces(
        &sides,
        border.width.max(0.0),
        border.height.max(0.0),
        &mut pieces,
        &mut pattern_scaled,
    );
    if pieces.is_empty() {
        BorderPlan::None
    } else {
        BorderPlan::Pieces {
            pieces,
            radius,
            pattern_scaled,
        }
    }
}

fn push_border_pieces(
    sides: &[BorderSide; 4],
    outer_width: f32,
    outer_height: f32,
    pieces: &mut Vec<BorderPiece>,
    pattern_scaled: &mut bool,
) {
    let [top, right, bottom, left] = sides;
    let inner_height = (outer_height - top.width - bottom.width).max(0.0);
    // Top and bottom bands own the corners; left and right bands span the
    // height between them so differing sides never overlap or double alpha.
    push_side_pieces(
        top,
        0.0,
        0.0,
        outer_width,
        true,
        pieces,
        pattern_scaled,
    );
    push_side_pieces(
        right,
        (outer_width - right.width).max(0.0),
        top.width,
        inner_height,
        false,
        pieces,
        pattern_scaled,
    );
    push_side_pieces(
        bottom,
        0.0,
        (outer_height - bottom.width).max(0.0),
        outer_width,
        true,
        pieces,
        pattern_scaled,
    );
    push_side_pieces(
        left,
        0.0,
        top.width,
        inner_height,
        false,
        pieces,
        pattern_scaled,
    );
}

#[allow(clippy::too_many_arguments)]
fn push_side_pieces(
    side: &BorderSide,
    x: f32,
    y: f32,
    length: f32,
    horizontal: bool,
    pieces: &mut Vec<BorderPiece>,
    pattern_scaled: &mut bool,
) {
    if !(side.width > 0.0)
        || !(length > 0.0)
        || !length.is_finite()
        || !side.style.is_visible()
        || !(side.color.a > 0.0)
    {
        return;
    }
    let push = |pieces: &mut Vec<BorderPiece>, offset: f32, segment: f32| {
        if horizontal {
            pieces.push(BorderPiece {
                x: x + offset,
                y,
                width: segment,
                height: side.width,
                color: side.color,
            });
        } else {
            pieces.push(BorderPiece {
                x,
                y: y + offset,
                width: side.width,
                height: segment,
                color: side.color,
            });
        }
    };
    match side.style {
        BorderStyle::None => {}
        BorderStyle::Solid => push(pieces, 0.0, length),
        BorderStyle::Dashed | BorderStyle::Dotted => {
            // Dashed: dash = 3w, gap = w (period 4w).
            // Dotted: square dots of side w, gap = w (period 2w).
            let (nominal_period, duty) = if side.style == BorderStyle::Dashed {
                (side.width * 4.0, 0.75)
            } else {
                (side.width * 2.0, 0.5)
            };
            if !(nominal_period > 0.0) || !nominal_period.is_finite() {
                return;
            }
            let nominal_count = (length / nominal_period).ceil();
            let period = if !nominal_count.is_finite()
                || nominal_count > MAX_BORDER_SEGMENTS_PER_SIDE as f32
            {
                *pattern_scaled = true;
                length / MAX_BORDER_SEGMENTS_PER_SIDE as f32
            } else {
                nominal_period
            };
            if !(period > 0.0) || !period.is_finite() {
                return;
            }
            let count = ((length / period).ceil() as usize).min(MAX_BORDER_SEGMENTS_PER_SIDE);
            for index in 0..count {
                let offset = index as f32 * period;
                if offset >= length {
                    break;
                }
                let segment = (period * duty).min(length - offset);
                if segment > 0.0 {
                    push(pieces, offset, segment);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OutlineGeometry {
    pub outer: Rect,
    pub width: f32,
    pub offset: f32,
    pub color: Color,
    pub style: OutlineStyle,
    pub radius: f32,
}

pub(crate) fn outline_geometry(style: &ComputedStyle, border: Rect) -> Option<OutlineGeometry> {
    if !style.outline_style.is_visible() {
        return None;
    }
    let width = if style.outline_width.is_finite() {
        style.outline_width.max(0.0)
    } else {
        0.0
    };
    if !(width > 0.0) || !(style.outline_color.a > 0.0) {
        return None;
    }
    let offset = finite_or_zero(style.outline_offset);
    let outer_delta = offset + width;
    let outer_width = border.width + outer_delta * 2.0;
    let outer_height = border.height + outer_delta * 2.0;
    if !outer_width.is_finite()
        || !outer_height.is_finite()
        || !(outer_width > 0.0)
        || !(outer_height > 0.0)
    {
        return None;
    }
    let outer = Rect::new(
        border.x - outer_delta,
        border.y - outer_delta,
        outer_width,
        outer_height,
    );
    let base_radius = html_radius(style, border);
    let radius = if base_radius > 0.0 {
        let inner_radius = (base_radius + offset).max(0.0);
        (inner_radius + width)
            .max(0.0)
            .min(outer_width.min(outer_height) * 0.5)
    } else {
        0.0
    };
    Some(OutlineGeometry {
        outer,
        width,
        offset,
        color: style.outline_color,
        style: style.outline_style,
        radius,
    })
}

fn outline_border_style(style: OutlineStyle) -> BorderStyle {
    match style {
        OutlineStyle::None => BorderStyle::None,
        OutlineStyle::Solid => BorderStyle::Solid,
        OutlineStyle::Dashed => BorderStyle::Dashed,
        OutlineStyle::Dotted => BorderStyle::Dotted,
    }
}

fn outline_pieces(geometry: &OutlineGeometry) -> (Vec<BorderPiece>, bool) {
    let side = BorderSide {
        width: geometry.width,
        style: outline_border_style(geometry.style),
        color: geometry.color,
    };
    let sides = [side; 4];
    let mut pieces = Vec::new();
    let mut pattern_scaled = false;
    push_border_pieces(
        &sides,
        geometry.outer.width,
        geometry.outer.height,
        &mut pieces,
        &mut pattern_scaled,
    );
    (pieces, pattern_scaled)
}

#[allow(clippy::too_many_arguments)]
fn paint_outline(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    opacity: f32,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    let border = layout_box.border_box();
    let Some(geometry) = outline_geometry(style, border) else {
        return;
    };
    match geometry.style {
        OutlineStyle::None => {}
        OutlineStyle::Solid => {
            let layer = Layer::stroke(
                layer_id(layout_box, html_node, "outline"),
                Rect::new(
                    origin.x + geometry.outer.x,
                    origin.y + geometry.outer.y,
                    geometry.outer.width,
                    geometry.outer.height,
                ),
                geometry.color,
                geometry.width,
                StrokeShape::RoundedRect {
                    radius: geometry.radius,
                },
            )
            .with_affine(world)
            .with_opacity(opacity)
            .with_clip(clip);
            display.push(layer);
        }
        OutlineStyle::Dashed | OutlineStyle::Dotted => {
            let (pieces, pattern_scaled) = outline_pieces(&geometry);
            let mut approximations = Vec::new();
            if geometry.radius > 0.0 {
                approximations.push(
                    "dashed/dotted outline pattern with border-radius is clipped to the rounded outer rectangle instead of following the corner curve",
                );
            }
            if pattern_scaled {
                approximations.push(
                    "dashed/dotted outline pattern exceeds 256 segments on a side and is scaled to at most 256 segments per side",
                );
            }
            if !approximations.is_empty() {
                push_warning(
                    warnings,
                    html_node,
                    "html_outline",
                    &approximations.join("; "),
                );
            }
            let layers: Vec<Layer> = pieces
                .iter()
                .enumerate()
                .map(|(index, piece)| {
                    Layer::rounded(
                        layer_id(layout_box, html_node, &format!("outline-{index}")),
                        Rect::new(
                            origin.x + geometry.outer.x + piece.x,
                            origin.y + geometry.outer.y + piece.y,
                            piece.width,
                            piece.height,
                        ),
                        piece.color,
                        0.0,
                    )
                    .with_affine(world)
                    .with_opacity(opacity)
                    .with_clip(clip)
                })
                .collect();
            if geometry.radius > 0.0 {
                let mask = LayerMask {
                    shape: RenderMaskShape::Rect {
                        x: origin.x + geometry.outer.x,
                        y: origin.y + geometry.outer.y,
                        width: geometry.outer.width,
                        height: geometry.outer.height,
                        corner_radius: geometry.radius,
                    },
                    affine: world,
                    feather: 0.0,
                    invert: false,
                    opacity: 1.0,
                    mode: MaskCombine::Intersect,
                };
                display.push(
                    Layer::group(layer_id(layout_box, html_node, "outline"), layers)
                        .with_masks(vec![mask]),
                );
            } else {
                for layer in layers {
                    display.push(layer);
                }
            }
        }
    }
}

fn paint_border(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    opacity: f32,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    let border = layout_box.border_box();
    match plan_border(style, border) {
        BorderPlan::None => {}
        BorderPlan::UniformSolid {
            width,
            color,
            radius,
        } => {
            // Keep the original single inside-stroke layer for uniform solid
            // borders so existing solid geometry stays pixel-identical.
            let layer = Layer::stroke(
                layer_id(layout_box, html_node, "border"),
                Rect::new(
                    origin.x + border.x,
                    origin.y + border.y,
                    border.width,
                    border.height,
                ),
                color,
                width,
                StrokeShape::RoundedRect { radius },
            )
            .with_affine(world)
            .with_opacity(opacity)
            .with_clip(clip);
            display.push(layer);
        }
        BorderPlan::Pieces {
            pieces,
            radius,
            pattern_scaled,
        } => {
            let widths = style.effective_border_width();
            let has_pattern = [
                (style.border_style.top, widths.top),
                (style.border_style.right, widths.right),
                (style.border_style.bottom, widths.bottom),
                (style.border_style.left, widths.left),
            ]
            .iter()
            .any(|(border_style, width)| {
                *width > 0.0 && matches!(border_style, BorderStyle::Dashed | BorderStyle::Dotted)
            });
            let mut approximations = Vec::new();
            if radius > 0.0 {
                if has_pattern {
                    approximations.push(
                        "dashed/dotted border pattern with border-radius is clipped to the rounded outer rectangle instead of following the corner curve",
                    );
                } else {
                    approximations.push(
                        "per-side solid borders with border-radius are clipped to the rounded outer rectangle; inner corner radii are not rounded",
                    );
                }
            }
            if pattern_scaled {
                approximations.push(
                    "dashed/dotted border pattern exceeds 256 segments on a side and is scaled to at most 256 segments per side",
                );
            }
            if !approximations.is_empty() {
                push_warning(
                    warnings,
                    html_node,
                    "html_border",
                    &approximations.join("; "),
                );
            }
            let layers: Vec<Layer> = pieces
                .iter()
                .enumerate()
                .map(|(index, piece)| {
                    Layer::rounded(
                        layer_id(layout_box, html_node, &format!("border-{index}")),
                        Rect::new(
                            origin.x + border.x + piece.x,
                            origin.y + border.y + piece.y,
                            piece.width,
                            piece.height,
                        ),
                        piece.color,
                        0.0,
                    )
                    .with_affine(world)
                    .with_opacity(opacity)
                    .with_clip(clip)
                })
                .collect();
            if radius > 0.0 {
                let mask = LayerMask {
                    shape: RenderMaskShape::Rect {
                        x: origin.x + border.x,
                        y: origin.y + border.y,
                        width: border.width,
                        height: border.height,
                        corner_radius: radius,
                    },
                    affine: world,
                    feather: 0.0,
                    invert: false,
                    opacity: 1.0,
                    mode: MaskCombine::Intersect,
                };
                display.push(
                    Layer::group(layer_id(layout_box, html_node, "border"), layers)
                        .with_masks(vec![mask]),
                );
            } else {
                for layer in layers {
                    display.push(layer);
                }
            }
        }
    }
}
#[allow(clippy::too_many_arguments)]
fn paint_box_shadows(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    opacity: f32,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    if style.box_shadows.is_empty() {
        return;
    }
    let border = layout_box.border_box();
    let base_radius = html_radius(style, border);
    // CSS paints the first shadow on top; pushing in reverse puts later
    // shadows at the bottom while all of them stay below the box content.
    // Inset shadows are painted separately above the background.
    for (index, shadow) in style.box_shadows.iter().enumerate().rev() {
        if shadow.inset || !(shadow.color.a > 0.0) {
            continue;
        }
        let offset_x = finite_or_zero(shadow.offset_x);
        let offset_y = finite_or_zero(shadow.offset_y);
        let spread = finite_or_zero(shadow.spread);
        let width = border.width + spread * 2.0;
        let height = border.height + spread * 2.0;
        if !(width > 0.0) || !(height > 0.0) {
            continue;
        }
        let radius = (base_radius + spread)
            .max(0.0)
            .min(width.min(height) * 0.5);
        let mut layer = Layer::rounded(
            layer_id(layout_box, html_node, &format!("shadow-{index}")),
            Rect::new(
                origin.x + border.x + offset_x - spread,
                origin.y + border.y + offset_y - spread,
                width,
                height,
            ),
            shadow.color,
            radius,
        )
        .with_affine(world)
        .with_opacity(opacity)
        .with_clip(clip);
        let blur = finite_or_zero(shadow.blur).max(0.0);
        if blur > 0.0 {
            if blur > ninocut_render::MAX_BLUR_RADIUS {
                push_warning(
                    warnings,
                    html_node,
                    "html_blur_clamped",
                    "box-shadow blur exceeds the supported maximum and is clamped",
                );
            }
            layer = layer.with_effect(LayerEffect::Blur { radius: blur });
        }
        display.push(layer);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_inset_box_shadows(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    opacity: f32,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    if !style.box_shadows.iter().any(|shadow| shadow.inset) {
        return;
    }
    let border = layout_box.border_box();
    if !(border.width > 0.0) || !(border.height > 0.0) {
        return;
    }
    let base_radius = html_radius(style, border);
    let rounded_corners = has_any_border_radius(style, border);
    let mut warned_rounded = false;
    // CSS paints the first shadow on top. Iterate in reverse so earlier
    // inset shadows are pushed last and end up above later ones. Inset
    // shadows paint above the background and below the border and content.
    for (index, shadow) in style.box_shadows.iter().enumerate().rev() {
        if !shadow.inset || !(shadow.color.a > 0.0) {
            continue;
        }
        let offset_x = finite_or_zero(shadow.offset_x);
        let offset_y = finite_or_zero(shadow.offset_y);
        let spread = finite_or_zero(shadow.spread);
        let blur = finite_or_zero(shadow.blur).max(0.0);
        let hole_x = origin.x + border.x + spread + offset_x;
        let hole_y = origin.y + border.y + spread + offset_y;
        let hole_width = border.width - spread * 2.0;
        let hole_height = border.height - spread * 2.0;
        if !hole_x.is_finite()
            || !hole_y.is_finite()
            || !hole_width.is_finite()
            || !hole_height.is_finite()
        {
            continue;
        }
        if rounded_corners && !warned_rounded {
            warned_rounded = true;
            push_warning(
                warnings,
                html_node,
                "html_box_shadow_inset",
                "inset box-shadow rounded corners are approximated with a uniform circular radius derived from the top-left border-radius; elliptical or non-uniform corner radii and exact inner corner curves are not modeled",
            );
        }
        let outer = Rect::new(
            origin.x + border.x,
            origin.y + border.y,
            border.width,
            border.height,
        );
        let hole_radius = (base_radius - spread).max(0.0);
        let has_hole = hole_width > 0.0 && hole_height > 0.0;
        if blur <= 0.0 {
            let mut layer = Layer::rounded(
                layer_id(layout_box, html_node, &format!("shadow-inset-{index}")),
                outer,
                shadow.color,
                base_radius,
            )
            .with_affine(world)
            .with_opacity(opacity)
            .with_clip(clip);
            if has_hole {
                layer = layer.with_mask(LayerMask {
                    shape: RenderMaskShape::Rect {
                        x: hole_x,
                        y: hole_y,
                        width: hole_width,
                        height: hole_height,
                        corner_radius: hole_radius,
                    },
                    affine: world,
                    feather: 0.0,
                    invert: true,
                    opacity: 1.0,
                    mode: MaskCombine::Intersect,
                });
            }
            display.push(layer);
            continue;
        }
        if blur > ninocut_render::MAX_BLUR_RADIUS {
            push_warning(
                warnings,
                html_node,
                "html_blur_clamped",
                "inset box-shadow blur exceeds the supported maximum and is clamped",
            );
        }
        // Blur a solid field extended past the border box by the kernel reach
        // so the outer edge cannot fade the shadow inside the box; the
        // rounded outer clip mask is applied after the blur.
        let reach = ninocut_render::blur_reach_pixels(blur) as f32;
        let padding = reach + 1.0;
        let mut paint = Layer::solid(
            layer_id(
                layout_box,
                html_node,
                &format!("shadow-inset-{index}-paint"),
            ),
            Rect::new(
                outer.x - padding,
                outer.y - padding,
                outer.width + padding * 2.0,
                outer.height + padding * 2.0,
            ),
            shadow.color,
        )
        .with_affine(world)
        .with_clip(clip)
        .with_effect(LayerEffect::Blur { radius: blur });
        if has_hole {
            paint = paint.with_mask(LayerMask {
                shape: RenderMaskShape::Rect {
                    x: hole_x,
                    y: hole_y,
                    width: hole_width,
                    height: hole_height,
                    corner_radius: hole_radius,
                },
                affine: world,
                feather: 0.0,
                invert: true,
                opacity: 1.0,
                mode: MaskCombine::Intersect,
            });
        }
        let clip_mask = LayerMask {
            shape: RenderMaskShape::Rect {
                x: outer.x,
                y: outer.y,
                width: outer.width,
                height: outer.height,
                corner_radius: base_radius,
            },
            affine: world,
            feather: 0.0,
            invert: false,
            opacity: 1.0,
            mode: MaskCombine::Intersect,
        };
        display.push(
            Layer::group(
                layer_id(layout_box, html_node, &format!("shadow-inset-{index}")),
                vec![paint],
            )
            .with_opacity(opacity)
            .with_clip(clip)
            .with_mask(clip_mask),
        );
    }
}

fn has_any_border_radius(style: &ComputedStyle, border: Rect) -> bool {
    let corners = [
        &style.border_radius.top_left,
        &style.border_radius.top_right,
        &style.border_radius.bottom_right,
        &style.border_radius.bottom_left,
    ];
    corners.iter().any(|corner| {
        corner.x.resolve_or_zero(border.width).max(0.0) > 0.0
            || corner.y.resolve_or_zero(border.height).max(0.0) > 0.0
    })
}

const MAX_BACKGROUND_REPEAT_TILES: usize = 256;

pub(crate) fn resolve_background_size(size: &BackgroundSize, area: Vec2) -> Option<Vec2> {
    if !area.x.is_finite() || !area.y.is_finite() || !(area.x > 0.0) || !(area.y > 0.0) {
        return None;
    }
    let resolved = match size {
        BackgroundSize::Auto => area,
        BackgroundSize::Cover | BackgroundSize::Contain => {
            // A gradient's intrinsic size is the background positioning area;
            // cover/contain preserve that aspect ratio, resolving to the area.
            let intrinsic = area;
            let scale_x = area.x / intrinsic.x;
            let scale_y = area.y / intrinsic.y;
            let scale = if matches!(size, BackgroundSize::Cover) {
                scale_x.max(scale_y)
            } else {
                scale_x.min(scale_y)
            };
            Vec2::new(intrinsic.x * scale, intrinsic.y * scale)
        }
        BackgroundSize::Explicit { width, height } => {
            let width = match width {
                Some(dimension) => Some(dimension.resolve(area.x)?),
                None => None,
            };
            let height = match height {
                Some(dimension) => Some(dimension.resolve(area.y)?),
                None => None,
            };
            match (width, height) {
                (Some(width), Some(height)) => Vec2::new(width, height),
                (Some(width), None) => Vec2::new(width, width * area.y / area.x),
                (None, Some(height)) => Vec2::new(height * area.x / area.y, height),
                (None, None) => area,
            }
        }
    };
    if !resolved.x.is_finite()
        || !resolved.y.is_finite()
        || !(resolved.x > 0.0)
        || !(resolved.y > 0.0)
    {
        return None;
    }
    Some(resolved)
}

fn resolve_background_position_axis(
    component: &BackgroundPositionComponent,
    area: f32,
    image: f32,
) -> Option<f32> {
    let value = match component {
        BackgroundPositionComponent::Relative(dimension) => dimension.resolve(area - image)?,
        BackgroundPositionComponent::Edge { edge, offset } => {
            let offset = offset.resolve(area)?;
            match edge {
                BackgroundEdge::Left | BackgroundEdge::Top => offset,
                BackgroundEdge::Right | BackgroundEdge::Bottom => area - image - offset,
            }
        }
    };
    value.is_finite().then_some(value)
}

pub(crate) fn resolve_background_position(
    position: &BackgroundPosition,
    area: Vec2,
    image: Vec2,
) -> Option<Vec2> {
    let x = resolve_background_position_axis(&position.x, area.x, image.x)?;
    let y = resolve_background_position_axis(&position.y, area.y, image.y)?;
    Some(Vec2::new(x, y))
}

fn background_gradient(style: &ComputedStyle, image_size: Vec2) -> Option<Gradient> {
    match &style.background_image {
        BackgroundImage::None => None,
        BackgroundImage::LinearGradient(linear) => Some(Gradient::new(
            GradientGeometry::Linear {
                angle_deg: linear.angle_deg,
            },
            gradient_stops(&linear.stops),
        )),
        BackgroundImage::RadialGradient(radial) => Some(Gradient::new(
            GradientGeometry::Radial {
                shape: match radial.shape {
                    HtmlRadialShape::Circle => RadialShape::Circle,
                    HtmlRadialShape::Ellipse => RadialShape::Ellipse,
                },
                center: Vec2::new(
                    radial.center_x.resolve_or_zero(image_size.x),
                    radial.center_y.resolve_or_zero(image_size.y),
                ),
            },
            gradient_stops(&radial.stops),
        )),
    }
}

/// Local box rect for a background origin/clip selection.
pub(crate) fn background_box_rect(
    layout_box: &LayoutBox,
    box_kind: BackgroundBox,
) -> Rect {
    match box_kind {
        BackgroundBox::BorderBox => layout_box.border_box(),
        BackgroundBox::PaddingBox => layout_box.padding_box(),
        BackgroundBox::ContentBox => layout_box.content,
    }
}

/// One axis of a resolved background tile grid.
///
/// Tile `i` starts at `start + i * step` and has extent `size`. `count` is an
/// `f64` because a tiny tile can produce an astronomically large repeat count;
/// the caller caps materialization at `MAX_BACKGROUND_REPEAT_TILES`.
#[derive(Debug, Clone, Copy)]
enum BackgroundAxisPlan {
    /// No tile on this axis.
    Empty,
    /// One tile at `start`.
    Single { start: f32, size: f32 },
    /// A repeating series of `count` tiles.
    Series {
        start: f32,
        size: f32,
        step: f32,
        count: f64,
    },
}

impl BackgroundAxisPlan {
    fn count(self) -> f64 {
        match self {
            Self::Empty => 0.0,
            Self::Single { .. } => 1.0,
            Self::Series { count, .. } => count,
        }
    }
}

/// Minimum resolved tile extent; smaller tiles are treated as empty.
const MIN_BACKGROUND_TILE_SIZE: f32 = 1.0e-4;

/// Snap a quotient within f32 rounding noise of an integer so exact tile
/// boundaries do not gain or lose a sliver tile.
fn snap_near_integer(value: f64) -> f64 {
    let nearest = value.round();
    let tolerance = (value.abs() * 1.0e-7).clamp(1.0e-5, 1.0e-3);
    if (value - nearest).abs() <= tolerance {
        nearest
    } else {
        value
    }
}

fn background_single_plan(
    image_start: f32,
    image_size: f32,
    paint_start: f32,
    paint_end: f32,
) -> BackgroundAxisPlan {
    let start = f64::from(image_start);
    let end = start + f64::from(image_size);
    if end > f64::from(paint_start) && start < f64::from(paint_end) {
        BackgroundAxisPlan::Single {
            start: image_start,
            size: image_size,
        }
    } else {
        BackgroundAxisPlan::Empty
    }
}

/// Turn an origin-relative tile grid into the series intersecting the
/// painting (clip) box, preserving the grid phase in f64.
fn background_series_plan(
    base_start: f64,
    tile_size: f64,
    step: f64,
    paint_start: f64,
    paint_end: f64,
) -> BackgroundAxisPlan {
    if !base_start.is_finite()
        || !tile_size.is_finite()
        || !step.is_finite()
        || !(tile_size > 0.0)
        || !(step > 0.0)
        || !paint_start.is_finite()
        || !paint_end.is_finite()
        || !(paint_end > paint_start)
    {
        return BackgroundAxisPlan::Empty;
    }
    let q_start = (paint_start - base_start - tile_size) / step;
    let q_end = (paint_end - base_start) / step;
    if !q_start.is_finite() || !q_end.is_finite() {
        return BackgroundAxisPlan::Empty;
    }
    let first = snap_near_integer(q_start).floor() + 1.0;
    let last = snap_near_integer(q_end).ceil() - 1.0;
    if !first.is_finite() || !last.is_finite() || last < first {
        return BackgroundAxisPlan::Empty;
    }
    let start = (base_start + first * step) as f32;
    let tile_size = tile_size as f32;
    let step = step as f32;
    if !start.is_finite()
        || !tile_size.is_finite()
        || !step.is_finite()
        || !(tile_size > 0.0)
        || !(step > 0.0)
    {
        return BackgroundAxisPlan::Empty;
    }
    BackgroundAxisPlan::Series {
        start,
        size: tile_size,
        step,
        count: last - first + 1.0,
    }
}

/// Resolve one repeat axis into a tile grid.
///
/// `repeat` tiles are anchored at the image position and cover the painting
/// (clip) box, wrapping the tile phase near the clip box for large finite
/// background positions. `space` and `round` fit tiles to the positioning
/// (origin) box: `space` keeps the image size, pins the first and last tile
/// to the origin box edges and distributes the leftover space evenly between
/// tiles (N-1 gaps, fractional gaps stay fractional) when at least two tiles
/// fit, otherwise paints one image at its background position; `round`
/// rescales the tile to `area / N` with `N = round(area / image)` (nearest
/// integer, ties away from zero) and a minimum of one tile. Both `space` and
/// `round` extend the origin-box pattern across a larger painting (clip) box.
#[allow(clippy::too_many_arguments)]
fn background_axis_plan(
    axis: BackgroundRepeatAxis,
    image_start: f32,
    image_size: f32,
    area_start: f32,
    area_size: f32,
    paint_start: f32,
    paint_end: f32,
) -> BackgroundAxisPlan {
    if !image_start.is_finite()
        || !image_size.is_finite()
        || !(image_size > MIN_BACKGROUND_TILE_SIZE)
        || !area_start.is_finite()
        || !area_size.is_finite()
        || !(area_size > 0.0)
        || !paint_start.is_finite()
        || !paint_end.is_finite()
        || !(paint_end > paint_start)
    {
        return BackgroundAxisPlan::Empty;
    }
    match axis {
        BackgroundRepeatAxis::NoRepeat => {
            background_single_plan(image_start, image_size, paint_start, paint_end)
        }
        BackgroundRepeatAxis::Repeat => {
            let size = f64::from(image_size);
            let paint_start = f64::from(paint_start);
            let paint_end = f64::from(paint_end);
            let delta = paint_start - f64::from(image_start);
            if !delta.is_finite() {
                return BackgroundAxisPlan::Empty;
            }
            let mut phase = delta.rem_euclid(size);
            if !phase.is_finite() {
                return BackgroundAxisPlan::Empty;
            }
            if phase >= size || phase < 0.0 {
                phase = 0.0;
            }
            let start = paint_start - phase;
            let quotient = (paint_end - start) / size;
            if !quotient.is_finite() {
                return BackgroundAxisPlan::Empty;
            }
            let count = snap_near_integer(quotient).ceil();
            if !count.is_finite() || !(count > 0.0) {
                return BackgroundAxisPlan::Empty;
            }
            let start = start as f32;
            if !start.is_finite() {
                return BackgroundAxisPlan::Empty;
            }
            BackgroundAxisPlan::Series {
                start,
                size: image_size,
                step: image_size,
                count,
            }
        }
        BackgroundRepeatAxis::Space => {
            let image_size_f64 = f64::from(image_size);
            let area_size_f64 = f64::from(area_size);
            let fit = (area_size_f64 / image_size_f64).floor();
            if fit < 2.0 {
                return background_single_plan(image_start, image_size, paint_start, paint_end);
            }
            let count = fit.min(1.0e9);
            let gap = if count > 1.0 {
                ((area_size_f64 - count * image_size_f64) / (count - 1.0)).max(0.0)
            } else {
                0.0
            };
            let step = (image_size_f64 + gap) as f32;
            if !step.is_finite() || !(step > 0.0) {
                return BackgroundAxisPlan::Empty;
            }
            background_series_plan(
                f64::from(area_start),
                image_size_f64,
                f64::from(step),
                f64::from(paint_start),
                f64::from(paint_end),
            )
        }
        BackgroundRepeatAxis::Round => {
            let fit = (f64::from(area_size) / f64::from(image_size))
                .round()
                .max(1.0)
                .min(1.0e9);
            let size = (f64::from(area_size) / fit) as f32;
            if !size.is_finite() || !(size > MIN_BACKGROUND_TILE_SIZE) {
                return BackgroundAxisPlan::Empty;
            }
            background_series_plan(
                f64::from(area_start),
                f64::from(size),
                f64::from(size),
                f64::from(paint_start),
                f64::from(paint_end),
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_background_gradient(
    style: &ComputedStyle,
    layout_box: &LayoutBox,
    origin: Vec2,
    world: Affine,
    opacity: f32,
    clip: Rect,
    html_node: &NodeId,
    display: &mut Vec<Layer>,
    warnings: &mut Vec<RenderWarning>,
) {
    if matches!(style.background_image, BackgroundImage::None) {
        return;
    }
    let border = layout_box.border_box();
    let padding = layout_box.padding_box();
    let default_properties = style.background_position == BackgroundPosition::default()
        && style.background_size == BackgroundSize::Auto
        && style.background_repeat == BackgroundRepeat::repeat()
        && style.background_origin == BackgroundOrigin::PaddingBox
        && style.background_clip == BackgroundClip::BorderBox;
    let same_box = (padding.x - border.x).abs() <= 1.0e-4
        && (padding.y - border.y).abs() <= 1.0e-4
        && (padding.width - border.width).abs() <= 1.0e-4
        && (padding.height - border.height).abs() <= 1.0e-4;
    if default_properties && same_box {
        let Some(gradient) = background_gradient(style, Vec2::new(border.width, border.height))
        else {
            return;
        };
        let gradient = gradient.with_radius(html_radius(style, border));
        display.push(
            Layer::gradient(
                layer_id(layout_box, html_node, "bg-image"),
                Rect::new(
                    origin.x + border.x,
                    origin.y + border.y,
                    border.width,
                    border.height,
                ),
                gradient,
            )
            .with_affine(world)
            .with_opacity(opacity)
            .with_clip(clip),
        );
        return;
    }
    let origin_rect = background_box_rect(layout_box, style.background_origin.as_box());
    let clip_rect = background_box_rect(layout_box, style.background_clip.as_box());
    if !(origin_rect.width > 0.0)
        || !(origin_rect.height > 0.0)
        || !(clip_rect.width > 0.0)
        || !(clip_rect.height > 0.0)
        || !(border.width > 0.0)
        || !(border.height > 0.0)
    {
        return;
    }
    let area = Vec2::new(origin_rect.width, origin_rect.height);
    let Some(image_size) = resolve_background_size(&style.background_size, area) else {
        return;
    };
    let Some(offset) = resolve_background_position(&style.background_position, area, image_size)
    else {
        return;
    };
    let Some(base_gradient) = background_gradient(style, image_size) else {
        return;
    };
    let area_x = origin.x + origin_rect.x;
    let area_y = origin.y + origin_rect.y;
    let image_x = area_x + offset.x;
    let image_y = area_y + offset.y;
    let paint_left = origin.x + clip_rect.x;
    let paint_top = origin.y + clip_rect.y;
    let paint_right = paint_left + clip_rect.width;
    let paint_bottom = paint_top + clip_rect.height;
    let x_plan = background_axis_plan(
        style.background_repeat.x,
        image_x,
        image_size.x,
        area_x,
        origin_rect.width,
        paint_left,
        paint_right,
    );
    let y_plan = background_axis_plan(
        style.background_repeat.y,
        image_y,
        image_size.y,
        area_y,
        origin_rect.height,
        paint_top,
        paint_bottom,
    );
    let x_count = x_plan.count();
    let y_count = y_plan.count();
    if !(x_count > 0.0) || !(y_count > 0.0) {
        return;
    }
    let total_tiles = x_count * y_count;
    let capped = !total_tiles.is_finite() || total_tiles > MAX_BACKGROUND_REPEAT_TILES as f64;
    if capped {
        push_warning(
            warnings,
            html_node,
            "html_background_repeat_capped",
            "background-repeat requires more than 256 tiles for the background image; only the first 256 repeat tiles are painted",
        );
    }
    let (x_start, x_step, tile_width) = match x_plan {
        BackgroundAxisPlan::Empty => return,
        BackgroundAxisPlan::Single { start, size } => (start, 0.0, size),
        BackgroundAxisPlan::Series { start, size, step, .. } => (start, step, size),
    };
    let (y_start, y_step, tile_height) = match y_plan {
        BackgroundAxisPlan::Empty => return,
        BackgroundAxisPlan::Single { start, size } => (start, 0.0, size),
        BackgroundAxisPlan::Series { start, size, step, .. } => (start, step, size),
    };
    let x_total = x_count.min(MAX_BACKGROUND_REPEAT_TILES as f64) as usize;
    let y_total = y_count.min(MAX_BACKGROUND_REPEAT_TILES as f64) as usize;
    let mut layers = Vec::new();
    'outer: for y_index in 0..y_total {
        for x_index in 0..x_total {
            if layers.len() >= MAX_BACKGROUND_REPEAT_TILES {
                break 'outer;
            }
            let tile_x = f64::from(x_start) + (x_index as f64) * f64::from(x_step);
            let tile_y = f64::from(y_start) + (y_index as f64) * f64::from(y_step);
            if !tile_x.is_finite() || !tile_y.is_finite() {
                continue;
            }
            let tile_x = tile_x as f32;
            let tile_y = tile_y as f32;
            if !tile_x.is_finite() || !tile_y.is_finite() {
                continue;
            }
            let index = layers.len();
            // Round tiles are rescaled by the repeat algorithm, so the gradient
            // image itself scales with the tile.
            let gradient = if (tile_width - image_size.x).abs() <= 1.0e-4
                && (tile_height - image_size.y).abs() <= 1.0e-4
            {
                base_gradient.clone()
            } else {
                background_gradient(style, Vec2::new(tile_width, tile_height))
                    .unwrap_or_else(|| base_gradient.clone())
            };
            layers.push(
                Layer::gradient(
                    layer_id(layout_box, html_node, &format!("bg-image-tile-{index}")),
                    Rect::new(tile_x, tile_y, tile_width, tile_height),
                    gradient,
                )
                .with_affine(world)
                .with_clip(clip),
            );
        }
    }
    if layers.is_empty() {
        return;
    }
    let mask_radius = if style.background_clip == BackgroundClip::BorderBox {
        html_radius(style, border)
    } else {
        0.0
    };
    let mask = LayerMask {
        shape: RenderMaskShape::Rect {
            x: origin.x + clip_rect.x,
            y: origin.y + clip_rect.y,
            width: clip_rect.width,
            height: clip_rect.height,
            corner_radius: mask_radius,
        },
        affine: world,
        feather: 0.0,
        invert: false,
        opacity: 1.0,
        mode: MaskCombine::Intersect,
    };
    display.push(
        Layer::group(layer_id(layout_box, html_node, "bg-image"), layers)
            .with_opacity(opacity)
            .with_clip(clip)
            .with_mask(mask),
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TextDecorationRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: Color,
}

/// Deterministic solid text-decoration rectangles for one laid-out text line.
///
/// `ascent` is the baseline distance from the top of `line.rect`. Underline
/// top is `baseline + offset`; overline top is the line top (`baseline -
/// ascent`); line-through is centered vertically in `line.rect`; every band
/// spans the text line width and is `thickness` tall. Auto thickness and
/// auto underline offset are `max(1px, font-size / 16)`.
pub(crate) fn text_decoration_rects(
    line: &ninocut_html::layout::TextLine,
    style: &HtmlTextStyle,
    decorations: &[TextDecoration],
    ascent: f32,
) -> Vec<TextDecorationRect> {
    let rect = line.rect;
    if !(rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > 0.0
        && rect.height >= 0.0)
    {
        return Vec::new();
    }
    let font_size = if style.font_size.is_finite() && style.font_size > 0.0 {
        style.font_size
    } else {
        16.0
    };
    let height = rect.height.max(0.0);
    let resolved_ascent = if ascent.is_finite() {
        ascent.clamp(0.0, height)
    } else {
        height * 0.8
    };
    let baseline = rect.y + resolved_ascent;
    let middle = rect.y + height * 0.5;
    let mut out = Vec::new();
    for decoration in decorations {
        if decoration.line.is_none() || !(decoration.color.a > 0.0) {
            continue;
        }
        let thickness = decoration.thickness.to_px(font_size);
        if !(thickness.is_finite() && thickness > 0.0) {
            continue;
        }
        let offset = decoration.underline_offset.to_px(font_size);
        let mut push = |y: f32| {
            if y.is_finite() {
                out.push(TextDecorationRect {
                    x: rect.x,
                    y,
                    width: rect.width,
                    height: thickness,
                    color: decoration.color,
                });
            }
        };
        if decoration.line.underline {
            push(baseline + offset);
        }
        if decoration.line.overline {
            push(baseline - resolved_ascent);
        }
        if decoration.line.line_through {
            push(middle - thickness * 0.5);
        }
    }
    out
}

fn layout_line_ascent(
    text: &Mutex<TextRenderer>,
    line: &ninocut_html::layout::TextLine,
    style: &HtmlTextStyle,
) -> f32 {
    let word_spacing = finite_or_zero(style.word_spacing);
    let justify_extra = finite_or_zero(line.justify_extra_space);
    let justify_extra = if justify_extra > 0.0 {
        justify_extra
    } else {
        0.0
    };
    let has_line_spacing = word_spacing != 0.0 || justify_extra > 0.0;
    let mut native = native_style(
        style,
        if has_line_spacing {
            None
        } else {
            Some(line.rect.width.max(1.0))
        },
    );
    if has_line_spacing {
        native.align = TextAlign::Left;
    }
    let mut renderer = lock_text(text);
    let effective_word_spacing = if has_line_spacing {
        let style_spacing = if word_spacing == 0.0 {
            0.0
        } else {
            effective_word_spacing(&mut renderer, &native, word_spacing)
        };
        let combined = style_spacing + justify_extra;
        if combined.is_finite() {
            combined
        } else {
            style_spacing
        }
    } else {
        0.0
    };
    let measured = if has_line_spacing {
        renderer.layout_with_word_spacing(
            &line.text,
            &native,
            effective_word_spacing,
            &line.tab_generated_space_offsets,
        )
    } else {
        renderer.layout(&line.text, &native)
    };
    measured
        .ok()
        .and_then(|layout| layout.lines.first().map(|laid_out| laid_out.baseline))
        .unwrap_or(line.rect.height * 0.8)
}

/// Computed `text-indent` of the block container that established the inline
/// formatting context for `dom`. Matches layout: inline elements pass their
/// computed value through to descendants, but only the nearest non-inline
/// ancestor's computed value applies to its first formatted line.
pub(crate) fn effective_block_text_indent(
    compilation: &Compilation,
    dom: ninocut_html::NodeId,
) -> f32 {
    let mut current = Some(dom);
    while let Some(node) = current {
        if let Some(style) = compilation.style(node) {
            if !matches!(style.display, Display::Inline) {
                return finite_or_zero(style.text_indent);
            }
        }
        current = compilation.dom.parent(node);
    }
    0.0
}

fn text_parent_style<'a>(
    compilation: &'a Compilation,
    layout_box: &LayoutBox,
) -> Option<&'a ComputedStyle> {
    compilation.style(layout_box.dom).or_else(|| {
        compilation
            .dom
            .parent(layout_box.dom)
            .and_then(|parent| compilation.style(parent))
    })
}

fn gradient_stops(stops: &[HtmlGradientStop]) -> Vec<GradientStop> {
    stops
        .iter()
        .map(|stop| GradientStop {
            color: stop.color,
            position: stop.position,
        })
        .collect()
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}
fn native_style(style: &HtmlTextStyle, max_width: Option<f32>) -> TextStyle {
    let line_height_px = style.line_height;
    TextStyle {
        family: style
            .font_family
            .first()
            .cloned()
            .unwrap_or_else(|| "sans-serif".to_string()),
        size: style.font_size,
        weight: FontWeight::new(style.font_weight),
        style: match style.font_style {
            ninocut_html::style::FontStyle::Normal => FontStyle::Normal,
            ninocut_html::style::FontStyle::Italic => FontStyle::Italic,
            ninocut_html::style::FontStyle::Oblique => FontStyle::Oblique,
        },
        color: style.color,
        line_height: (line_height_px / style.font_size).max(0.01),
        // Native shaping adds letter_spacing to every shaped glyph advance,
        // including the final glyph of a line; HTML layout and wrapping use
        // that same native measurement so the two paths stay deterministic.
        letter_spacing: finite_or_zero(style.letter_spacing),
        align: match style.text_align {
            HtmlTextAlign::Left => TextAlign::Left,
            HtmlTextAlign::Center => TextAlign::Center,
            HtmlTextAlign::Right => TextAlign::Right,
            HtmlTextAlign::Justify => TextAlign::Justify,
        },
        max_width,
        max_lines: None,
    }
}

pub(crate) fn html_radius(style: &ninocut_html::style::ComputedStyle, border: Rect) -> f32 {
    let x = style
        .border_radius
        .top_left
        .x
        .resolve_or_zero(border.width)
        .max(0.0);
    let y = style
        .border_radius
        .top_left
        .y
        .resolve_or_zero(border.height)
        .max(0.0);
    let radius = x.min(y).max(0.0);
    radius.min(border.width.min(border.height) * 0.5)
}

fn layer_id(layout_box: &ninocut_html::layout::LayoutBox, fallback: &NodeId, suffix: &str) -> NodeId {
    let base = layout_box
        .scene_id
        .as_ref()
        .map_or_else(|| fallback.to_string(), |id| id.as_str().to_string());
    NodeId::new(format!("{base}:{suffix}"))
        .unwrap_or_else(|_| fallback.clone())
}

fn push_warning(
    warnings: &mut Vec<RenderWarning>,
    node: &NodeId,
    code: &str,
    message: &str,
) {
    if code.trim().is_empty() || message.trim().is_empty() {
        return;
    }
    warnings.push(RenderWarning {
        node: Some(node.clone()),
        code: code.to_string(),
        message: message.to_string(),
    });
}

fn lock_text(text: &Mutex<TextRenderer>) -> MutexGuard<'_, TextRenderer> {
    match text.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn lock_cache(cache: &Mutex<HtmlCache>) -> MutexGuard<'_, HtmlCache> {
    match cache.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::Vec2;
    use ninocut_html::{CompileOptions, Size};

    use super::css_transform_affine;

    fn affine_for(css: &str, origin: Vec2) -> (ninocut_render::display::Affine, Vec2) {
        let markup = format!(
            "<div id=\"box\" style=\"position:absolute;left:30px;top:20px;width:100px;height:40px;{css}\"></div>"
        );
        let options = CompileOptions {
            viewport: Size::new(200.0, 160.0),
            ..CompileOptions::default()
        };
        let compilation = ninocut_html::compile(
            &markup,
            &["html, body { margin: 0; }"],
            &options,
        )
        .expect("compile");
        let node = compilation
            .element_by_scene_id("html:box")
            .expect("box element");
        let style = compilation.style(node).expect("box style");
        let layout_box = compilation.layout_box(node).expect("box layout");
        let affine = css_transform_affine(Some(style), layout_box, origin);
        (affine, origin)
    }

    fn assert_point(actual: Vec2, expected: Vec2) {
        assert!(
            (actual.x - expected.x).abs() < 0.05 && (actual.y - expected.y).abs() < 0.05,
            "expected ({}, {}), got ({}, {})",
            expected.x,
            expected.y,
            actual.x,
            actual.y
        );
    }

    #[test]
    fn html_measurer_keeps_non_positive_measured_width_unfloored() {
        let mut fonts = ninocut_text::FontBook::empty();
        fonts
            .load_bytes(
                "NotoSans-Regular.ttf",
                include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
            )
            .expect("bundled font loads");
        let text = std::sync::Mutex::new(ninocut_text::TextRenderer::new(fonts));
        let style = ninocut_html::style::TextStyle {
            font_family: vec!["Noto Sans".to_owned()],
            font_size: 24.0,
            font_weight: 400,
            font_style: ninocut_html::style::FontStyle::Normal,
            line_height: 32.0,
            letter_spacing: -100.0,
            word_spacing: 0.0,
            text_indent: 0.0,
            color: ninocut_core::Color::WHITE,
            text_align: ninocut_html::style::TextAlign::Left,
            text_transform: ninocut_html::style::TextTransform::None,
            white_space: ninocut_html::style::WhiteSpace::Normal,
            overflow_wrap: ninocut_html::style::OverflowWrap::Normal,
            word_break: ninocut_html::style::WordBreak::Normal,
        };
        let measurer = super::HtmlMeasurer { text: &text };
        let metrics = ninocut_html::TextMeasurer::measure(&measurer, " ", &style);
        assert_eq!(metrics.width, 0.0);
        assert!(metrics.height >= 1.0);
    }

    #[test]
    fn rotate_is_clockwise_in_y_down_screen_coordinates() {
        // Box border box sits at (30, 20, 100, 40); with origin (10, 5) its
        // center is (90, 45). The top-right corner (130, 20) in layout space
        // becomes (140, 25) in layer space, relative (50, -20) to the center.
        let origin = Vec2::new(10.0, 5.0);
        let (affine, origin) = affine_for("transform: rotate(90deg);", origin);
        let top_right = Vec2::new(origin.x + 130.0, origin.y + 20.0);
        let center = Vec2::new(origin.x + 80.0, origin.y + 40.0);
        let relative = Vec2::new(top_right.x - center.x, top_right.y - center.y);
        assert_eq!(relative, Vec2::new(50.0, -20.0));
        // Clockwise 90 degrees maps (dx, dy) -> (-dy, dx) -> (20, 50).
        assert_point(affine.transform_point(top_right), Vec2::new(110.0, 95.0));
    }

    #[test]
    fn skew_x_shears_x_and_skew_y_shears_y() {
        let origin = Vec2::new(10.0, 5.0);
        let top_right = Vec2::new(origin.x + 130.0, origin.y + 20.0);
        let (skew_x, _) = affine_for("transform: skewX(45deg);", origin);
        // Relative (50, -20): x' = 50 + tan(45) * -20 = 30, y' = -20.
        assert_point(skew_x.transform_point(top_right), Vec2::new(120.0, 25.0));
        let (skew_y, _) = affine_for("transform: skewY(45deg);", origin);
        // Relative (50, -20): x' = 50, y' = -20 + tan(45) * 50 = 30.
        assert_point(skew_y.transform_point(top_right), Vec2::new(140.0, 75.0));
    }

    #[test]
    fn transform_list_composes_left_to_right_around_the_center() {
        let origin = Vec2::new(10.0, 5.0);
        let top_right = Vec2::new(origin.x + 130.0, origin.y + 20.0);
        let (affine, _) = affine_for("transform: translate(10px, 0px) rotate(90deg);", origin);
        // Rotate first: (50, -20) -> (20, 50); then translate x by 10.
        assert_point(affine.transform_point(top_right), Vec2::new(120.0, 95.0));
    }
}

