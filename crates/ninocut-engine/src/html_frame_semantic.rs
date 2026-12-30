//! Semantic DOM reconstruction for HTML scene nodes in HTML frame export.
//!
//! The exporter uses the NinoCut HTML compiler's own layout boxes and computed
//! paint data, not browser layout. Every compiler box becomes a fixed,
//! absolutely positioned HTML element in document preorder. Scene-authored
//! attributes, event handlers, scripts, and URLs are never copied.

use std::fmt::Write as _;
use std::sync::Mutex;

use ninocut_core::{Rect, Vec2};
use ninocut_html::layout::{BoxId, BoxKind};
use ninocut_html::style::{
    BackgroundClip, BackgroundEdge, BackgroundImage, BackgroundPosition,
    BackgroundPositionComponent, BackgroundSize, BorderStyle, Clear, Dimension, Float,
    FontStyle as HtmlFontStyle,
    GradientStop as HtmlGradientStop, LinearGradient, ListStylePosition, ListStyleType, OutlineStyle, OverflowWrap, RadialGradient,
    RadialShape as HtmlRadialShape, TextAlign as HtmlTextAlign, TextDecoration,
    TextDecorationLine, TextOverflow, TextStyle as HtmlTextStyle, VerticalAlign, Visibility,
    WordBreak, ZIndex,
};
use ninocut_html::Compilation;
use ninocut_render::display::Affine;
use ninocut_render::{resolve_gradient_stops, GradientStop as RenderGradientStop};
use ninocut_text::TextRenderer;

use crate::html_bridge;
use crate::html_export::{css_color, css_string, escape_html, number, px};
use crate::html_frame_export::{HtmlFeatureParity, HtmlParity};
use crate::EngineResult;

/// HTML generated for one semantic HTML node.
pub(crate) struct HtmlSemanticResult {
    pub html: String,
    pub features: Vec<HtmlFeatureParity>,
}

/// Reconstruct the painted boxes of a compiled HTML node as inert DOM.
pub(crate) fn render_semantic_html(
    compilation: &Compilation,
    _local_bounds: Rect,
    node_opacity: f32,
    text_renderer: &Mutex<TextRenderer>,
) -> EngineResult<HtmlSemanticResult> {
    let Some(root) = compilation.layout.root else {
        return Ok(HtmlSemanticResult {
            html: String::new(),
            features: Vec::new(),
        });
    };
    let mut out = String::new();
    let mut features = Vec::new();
    walk_boxes(
        compilation,
        root,
        text_renderer,
        None,
        Affine::IDENTITY,
        node_opacity,
        None,
        &mut out,
        &mut features,
    )?;
    Ok(HtmlSemanticResult {
        html: out,
        features,
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_boxes(
    compilation: &Compilation,
    box_id: BoxId,
    text_renderer: &Mutex<TextRenderer>,
    ellipsis: Option<&html_bridge::BlockTextOverflowPlan>,
    parent_world: Affine,
    parent_opacity: f32,
    parent_html_id: Option<&str>,
    out: &mut String,
    features: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return Ok(());
    };
    let style = compilation.style(layout_box.dom);
    let own_plan = html_bridge::own_text_overflow_plan(
        compilation,
        box_id,
        layout_box,
        style,
        text_renderer,
    );
    let active_plan = own_plan.as_ref().or_else(|| {
        html_bridge::inherits_text_overflow_plan(layout_box, style)
            .then_some(ellipsis)
            .flatten()
    });
    if style.is_some_and(|style| !matches!(style.vertical_align, VerticalAlign::Baseline)) {
        add_feature(
            features,
            "html.vertical_align",
            HtmlParity::Approximate,
            "vertical-align is applied during NinoCut inline layout and baked into flattened text-line and element box placement (box and line geometry is emitted absolutely positioned, and line boxes expand deterministically with NinoCut's 0.8em/0.2em parent content-area and 0.25em x-height constants for super/sub/middle/text-top/text-bottom); browser baseline metrics, font ascent/descent, percentage bases for nested offsets, and inline/atomic box baselines may differ",
        );
    }
    let box_opacity =
        (parent_opacity * style.map_or(1.0, |style| style.opacity)).clamp(0.0, 1.0);
    if box_opacity <= 0.0 {
        return Ok(());
    }
    let world = parent_world.compose(html_bridge::css_transform_affine(
        style,
        layout_box,
        Vec2::ZERO,
    ));

    let mut child_parent_id = parent_html_id.map(str::to_owned);

    if let Some(text) = &layout_box.text {
        let parent_style = style.or_else(|| {
            compilation
                .dom
                .parent(layout_box.dom)
                .and_then(|parent| compilation.style(parent))
        });
        let shadows = parent_style.map(|style| style.text_shadows.as_slice()).unwrap_or(&[]);
        let visibility = parent_style.map_or(Visibility::Visible, |style| style.visibility);
        for (line_index, line) in text.lines.iter().enumerate() {
            if line.text.trim().is_empty() {
                continue;
            }
            let overflow_line = if line_index == 0 {
                active_plan
                    .and_then(|plan| plan.line(box_id))
                    .filter(|entry| entry.kept_bytes < line.text.len())
            } else {
                None
            };
            emit_text_line(
                compilation,
                layout_box,
                line,
                &text.style,
                &text.decorations,
                shadows,
                overflow_line,
                visibility,
                world,
                box_opacity,
                parent_html_id,
                out,
                features,
            )?;
        }
    }

    if layout_box.kind == BoxKind::Element {
        if let Some(style) = style {
            let border = layout_box.border_box();
            if border.width > 0.0 && border.height > 0.0 {
                emit_element(
                    compilation,
                    layout_box,
                    style,
                    border,
                    world,
                    box_opacity,
                    parent_html_id,
                    out,
                    features,
                )?;
            }
            if let Some(scene_id) = compilation.dom.scene_id(layout_box.dom) {
                child_parent_id = Some(scene_id.as_str().to_owned());
            }
            if let Some(marker) = layout_box.marker.as_ref() {
                emit_marker(
                    compilation,
                    layout_box,
                    marker,
                    style,
                    world,
                    box_opacity,
                    child_parent_id.as_deref(),
                    out,
                    features,
                )?;
            }
        }
    }

    let ordered = html_bridge::ordered_layout_children(compilation, layout_box);
    for child in ordered.iter().copied() {
        walk_boxes(
            compilation,
            child,
            text_renderer,
            active_plan,
            world,
            box_opacity,
            child_parent_id.as_deref(),
            out,
            features,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn emit_element(
    compilation: &Compilation,
    layout_box: &ninocut_html::layout::LayoutBox,
    style: &ninocut_html::style::ComputedStyle,
    border: Rect,
    world: Affine,
    opacity: f32,
    parent_html_id: Option<&str>,
    out: &mut String,
    features: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    let dom_node = compilation.dom.node(layout_box.dom);
    let source_tag = dom_node.and_then(|node| node.local_name()).unwrap_or("div");
    let tag = safe_tag(source_tag);
    let scene_id = layout_box
        .scene_id
        .as_ref()
        .or_else(|| dom_node.and_then(|node| node.scene_id.as_ref()))
        .map(|id| id.as_str());
    let dom_path = compilation.dom.path(layout_box.dom).map(|path| path.as_str());

    let mut css = Css::new();
    css.push("position", "absolute");
    css.push("left", "0");
    css.push("top", "0");
    css.push("width", &px(border.width));
    css.push("height", &px(border.height));
    css.push("margin", "0");
    css.push("padding", "0");
    css.push("box-sizing", "border-box");
    css.push("display", "block");
    css.push("overflow", "visible");
    css.push("transform-origin", "0 0");
    css.push("transform", &matrix_at(world, border.x, border.y));
    css.push("opacity", &number(opacity));
    css.push("visibility", visibility_css(style.visibility));
    if let ZIndex::Integer(value) = style.z_index {
        css.push("z-index", &value.to_string());
    }
    if style.order != 0 {
        css.push("order", &style.order.to_string());
    }
    if style.float != Float::None {
        css.push("float", style.float.as_str());
        add_feature(
            features,
            "html.float",
            HtmlParity::Approximate,
            "float is emitted from computed CSS on flattened elements; NinoCut layout v1 applies floats only to block-level non-table/non-replaced boxes in Display::Block normal block formatting contexts (shrink-to-fit auto width, left/right placement against the containing block content edges, same-side stacking, float-avoiding following inline line boxes), while flattened elements are absolutely positioned from NinoCut layout boxes and browser float interactions in flex/grid/inline formatting contexts, nested formatting contexts, margin collapsing, and BFC height expansion may differ",
        );
    }
    if style.clear != Clear::None {
        css.push("clear", style.clear.as_str());
        add_feature(
            features,
            "html.clear",
            HtmlParity::Approximate,
            "clear is emitted from computed CSS on flattened elements; NinoCut layout v1 moves block-level boxes (and floats with clear) below matching preceding floats in the same supported normal block formatting context, while flattened elements are absolutely positioned from NinoCut layout boxes and browser clearance, BFC, and margin-collapsing details may differ",
        );
    }
    css.push("white-space", style.white_space.as_str());
    if style.list_style_type != ListStyleType::default() {
        css.push("list-style-type", style.list_style_type.as_str());
        add_feature(features, "html.list_style", HtmlParity::Approximate, LIST_STYLE_DETAIL);
    }
    if style.list_style_position != ListStylePosition::default() {
        css.push("list-style-position", style.list_style_position.as_str());
        add_feature(features, "html.list_style", HtmlParity::Approximate, LIST_STYLE_DETAIL);
    }
    if style.text_overflow != TextOverflow::Clip {
        css.push(
            "text-overflow",
            match style.text_overflow {
                TextOverflow::Clip => "clip",
                TextOverflow::Ellipsis => "ellipsis",
            },
        );
        add_feature(
            features,
            "html.text_overflow",
            HtmlParity::Approximate,
            "text-overflow is emitted from computed CSS on flattened elements; NinoCut single-line v1 truncation applies only to block containers with overflow: hidden, white-space: nowrap/pre, and single-line inline text (kept prefix plus U+2026 is baked into flattened text-line elements), while browser font metrics, shaping/kerning, clipping, and multi-value text-overflow may differ; blocks where v1 does not apply keep their full text",
        );
    }
    if style.overflow_wrap != OverflowWrap::Normal {
        css.push("overflow-wrap", style.overflow_wrap.as_str());
    }
    if style.word_break != WordBreak::Normal {
        css.push("word-break", style.word_break.as_str());
    }
    if opacity < 1.0 {
        add_feature(
            features,
            "html.opacity",
            HtmlParity::Approximate,
            "HTML element opacity is composited by the browser in sRGB; NinoCut composites in linear light",
        );
    }
    if !style.transform.is_empty() {
        add_feature(
            features,
            "html.transform",
            HtmlParity::Approximate,
            "HTML transforms are emitted as NinoCut's composed affine matrix; browser antialiasing may differ",
        );
    }

    let has_background_color = style.background_color.a > 0.0;
    let has_background_image = !matches!(style.background_image, BackgroundImage::None);
    if has_background_color {
        css.push("background-color", &css_color(style.background_color));
        add_feature(
            features,
            "html.background",
            HtmlParity::Approximate,
            "HTML backgrounds use browser sRGB/antialiasing; NinoCut paints rounded rectangles in linear light",
        );
    }
    let origin_box = html_bridge::background_box_rect(layout_box, style.background_origin.as_box());
    let background_area = Vec2::new(origin_box.width, origin_box.height);
    let background_image_size =
        html_bridge::resolve_background_size(&style.background_size, background_area)
            .unwrap_or(background_area);
    match &style.background_image {
        BackgroundImage::None => {}
        BackgroundImage::LinearGradient(linear) => {
            css.push("background-image", &linear_gradient_css(linear));
            add_feature(
                features,
                "html.gradient",
                HtmlParity::Approximate,
                "HTML gradients use CSS stop interpolation; NinoCut interpolates stops premultiplied in linear light",
            );
        }
        BackgroundImage::RadialGradient(radial) => {
            css.push(
                "background-image",
                &radial_gradient_css(radial, background_image_size),
            );
            add_feature(
                features,
                "html.gradient",
                HtmlParity::Approximate,
                "HTML gradients use CSS stop interpolation; NinoCut interpolates stops premultiplied in linear light",
            );
        }
    }
    if has_background_image {
        css.push("background-origin", style.background_origin.as_str());
        css.push("background-clip", style.background_clip.as_str());
        css.push(
            "background-position",
            &background_position_css(
                &style.background_position,
                background_area,
                background_image_size,
            ),
        );
        css.push("background-size", &background_size_css(&style.background_size));
        css.push("background-repeat", &style.background_repeat.as_css());
        add_feature(
            features,
            "html.background_placement",
            HtmlParity::Approximate,
            "background-position, background-size, background-repeat (one or two values including space/round), background-origin, and background-clip are emitted from computed style, and background-clip clips the background color layer as well; emitted elements carry no padding or border of their own, so a browser resolves origin/clip boxes against the element border box while NinoCut uses the compiled padding/content box, gradient background-size uses the background-origin box as intrinsic size (cover/contain resolve to that area), space/round gaps and rescaled tiles can round differently in a browser, and NinoCut caps repeating background tiles at 256 per element with html_background_repeat_capped",
        );
    } else if has_background_color && style.background_clip != BackgroundClip::BorderBox {
        css.push("background-clip", style.background_clip.as_str());
        add_feature(
            features,
            "html.background_placement",
            HtmlParity::Approximate,
            "background-clip is emitted for the background color layer from computed style; border-box clipping follows border-radius in both outputs, padding-box/content-box clipping is square in NinoCut, and emitted elements carry no padding or border of their own, so a browser resolves clip boxes against the element border box while NinoCut clips the compiled padding/content box",
        );
    }

    let radius = html_bridge::html_radius(style, border);
    let widths = style.effective_border_width();
    let border_sides = [
        (
            "top",
            widths.top,
            style.border_style.top,
            style.border_color.top,
        ),
        (
            "right",
            widths.right,
            style.border_style.right,
            style.border_color.right,
        ),
        (
            "bottom",
            widths.bottom,
            style.border_style.bottom,
            style.border_color.bottom,
        ),
        (
            "left",
            widths.left,
            style.border_style.left,
            style.border_color.left,
        ),
    ];
    let mut has_border = false;
    let mut has_pattern = false;
    for (side_name, width, border_style, color) in border_sides {
        if !(width > 0.0) || !width.is_finite() {
            continue;
        }
        let keyword = match border_style {
            BorderStyle::None => continue,
            BorderStyle::Solid => "solid",
            BorderStyle::Dashed => "dashed",
            BorderStyle::Dotted => "dotted",
        };
        if matches!(border_style, BorderStyle::Dashed | BorderStyle::Dotted) {
            has_pattern = true;
        }
        css.push(
            &format!("border-{side_name}"),
            &format!("{}px {} {}", number(width), keyword, css_color(color)),
        );
        has_border = true;
    }
    if has_border {
        let detail = if has_pattern {
            if radius > 0.0 {
                "per-side CSS borders are emitted; browser dash/dot lengths differ from NinoCut's deterministic pattern (dashed dash=3w/gap=w, dotted square dots=w/gap=w), and browser curves patterns around border-radius while NinoCut clips straight side patterns to the rounded outer rect"
            } else {
                "per-side CSS borders are emitted; browser dash/dot lengths differ from NinoCut's deterministic pattern (dashed dash=3w/gap=w, dotted square dots=w/gap=w)"
            }
        } else if uniform_border_width(style).is_some() {
            "uniform solid borders are emitted as CSS borders; inside-stroke antialiasing may differ"
        } else if radius > 0.0 {
            "per-side CSS solid borders are emitted; inside-stroke antialiasing and rounded inner corners may differ"
        } else {
            "per-side CSS solid borders are emitted; box geometry, widths, and colors match with browser antialiasing differences"
        };
        add_feature(features, "html.border", HtmlParity::Approximate, detail);
        if has_pattern {
            add_feature(
                features,
                "html.border_pattern",
                HtmlParity::Approximate,
                "browser dash/dot segment lengths differ from NinoCut's deterministic pattern; border box, side widths, styles, and colors match",
            );
        }
    }
    if radius > 0.0 {
        css.push("border-radius", &px(radius));
        add_feature(
            features,
            "html.border_radius",
            HtmlParity::Approximate,
            "NinoCut paints corner antialiasing with analytic coverage; browser corners may differ",
        );
    }

    let mut shadows = Vec::new();
    for shadow in &style.box_shadows {
        if !(shadow.color.a > 0.0)
            || !shadow.offset_x.is_finite()
            || !shadow.offset_y.is_finite()
            || !shadow.blur.is_finite()
            || !shadow.spread.is_finite()
        {
            continue;
        }
        let blur = shadow.blur.max(0.0).min(ninocut_render::MAX_BLUR_RADIUS);
        if shadow.inset {
            shadows.push(format!(
                "inset {}px {}px {}px {}px {}",
                number(shadow.offset_x),
                number(shadow.offset_y),
                number(blur),
                number(shadow.spread),
                css_color(shadow.color)
            ));
            add_feature(
                features,
                "html.box_shadow_inset",
                HtmlParity::Approximate,
                "inset box shadows are emitted as CSS inset shadows; browsers clip to the padding edge while NinoCut clips to the border box, NinoCut uses three box-blur passes and clamps radius at 128px, and rounded corners use a uniform circular radius approximation",
            );
            continue;
        }
        let width = border.width + shadow.spread * 2.0;
        let height = border.height + shadow.spread * 2.0;
        if !(width > 0.0) || !(height > 0.0) {
            continue;
        }
        shadows.push(format!(
            "{}px {}px {}px {}px {}",
            number(shadow.offset_x),
            number(shadow.offset_y),
            number(blur),
            number(shadow.spread),
            css_color(shadow.color)
        ));
        add_feature(
            features,
            "html.box_shadow",
            HtmlParity::Approximate,
            "outer box shadows use CSS blur; NinoCut uses three box-blur passes and clamps radius at 128px",
        );
    }
    if !shadows.is_empty() {
        css.push("box-shadow", &shadows.join(", "));
    }

    if let Some(outline) = html_bridge::outline_geometry(style, border) {
        let keyword = match outline.style {
            OutlineStyle::None => "none",
            OutlineStyle::Solid => "solid",
            OutlineStyle::Dashed => "dashed",
            OutlineStyle::Dotted => "dotted",
        };
        css.push("outline-color", &css_color(outline.color));
        css.push("outline-style", keyword);
        css.push("outline-width", &px(outline.width));
        css.push("outline-offset", &px(outline.offset));
        let has_outline_pattern = matches!(outline.style, OutlineStyle::Dashed | OutlineStyle::Dotted);
        let outline_detail = if outline.radius > 0.0 {
            if has_outline_pattern {
                "outlines are emitted as CSS outline-* properties; NinoCut approximates the ring with a uniform circular outer radius max(top-left border-radius + offset, 0) + outline-width (clamped to half the outer box), paints dashed/dotted patterns deterministically and clips them to the rounded outer rect, and paints the outline above element content and descendants; browser outline curves, antialiasing, and dash/dot lengths may differ"
            } else {
                "rounded outlines are emitted as CSS outline-* properties; NinoCut approximates the ring with a uniform circular outer radius max(top-left border-radius + offset, 0) + outline-width (clamped to half the outer box, square when border-radius is 0) and paints it above element content and descendants; browser outline corner curves and antialiasing may differ"
            }
        } else if has_outline_pattern {
            "outlines are emitted as CSS outline-* properties; NinoCut paints dashed/dotted patterns deterministically (dashed dash=3w/gap=w, dotted square dots=w/gap=w) above element content and descendants; browser antialiasing and dash/dot lengths may differ"
        } else {
            "outlines are emitted as CSS outline-* properties; NinoCut paints the outline above element content and descendants outside layout; browser outline antialiasing and paint order over siblings may differ"
        };
        add_feature(features, "html.outline", HtmlParity::Approximate, outline_detail);
        if has_outline_pattern {
            let pattern_detail = if outline.radius > 0.0 {
                "browser dash/dot segment lengths differ from NinoCut's deterministic pattern (dashed dash=3w/gap=w, dotted square dots=w/gap=w), and NinoCut clips straight side patterns to the rounded outer rect instead of following the corner curve"
            } else {
                "browser dash/dot segment lengths differ from NinoCut's deterministic pattern (dashed dash=3w/gap=w, dotted square dots=w/gap=w)"
            };
            add_feature(
                features,
                "html.outline_pattern",
                HtmlParity::Approximate,
                pattern_detail,
            );
        }
    }

    let _ = write!(
        out,
        "<{tag} data-part=\"html-element\" data-source-tag=\"{}\"",
        escape_html(source_tag)
    );
    if let Some(scene_id) = scene_id {
        let _ = write!(out, " data-ninocut-id=\"{}\"", escape_html(scene_id));
    }
    if let Some(parent) = parent_html_id {
        let _ = write!(out, " data-parent-ninocut-id=\"{}\"", escape_html(parent));
    }
    if let Some(path) = dom_path {
        let _ = write!(out, " data-dom-path=\"{}\"", escape_html(path));
    }
    let _ = writeln!(out, " style=\"{}\"></{tag}>", escape_html(&css.finish()));
    Ok(())
}

const LIST_STYLE_DETAIL: &str = "list-style-type and list-style-position are emitted from computed style on flattened elements, while generated list markers (bullet glyphs U+2022/U+25E6/U+25AA or deterministic decimal, alphabetic, and Roman counters including ol start and li value attributes plus UA nested ul disc/circle/square defaults) are baked into separate absolutely positioned flattened marker text elements; browser ::marker typography, marker gutter placement, reversed/counter styling, and UA list defaults may differ";

#[allow(clippy::too_many_arguments)]
fn emit_marker(
    compilation: &Compilation,
    layout_box: &ninocut_html::layout::LayoutBox,
    marker: &ninocut_html::layout::ListMarker,
    style: &ninocut_html::style::ComputedStyle,
    world: Affine,
    opacity: f32,
    parent_html_id: Option<&str>,
    out: &mut String,
    features: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    if marker.text.is_empty() {
        return Ok(());
    }
    let text_style = style.text_style();
    let width = marker.rect.width.max(1.0);
    let height = marker.rect.height.max(1.0);
    let mut css = Css::new();
    css.push("position", "absolute");
    css.push("left", "0");
    css.push("top", "0");
    css.push("width", &px(width));
    css.push("height", &px(height));
    css.push("margin", "0");
    css.push("padding", "0");
    css.push("box-sizing", "border-box");
    css.push("display", "block");
    css.push("overflow", "visible");
    css.push("transform-origin", "0 0");
    css.push("transform", &matrix_at(world, marker.rect.x, marker.rect.y));
    css.push("opacity", &number(opacity));
    css.push("visibility", visibility_css(style.visibility));
    let family = text_style
        .font_family
        .first()
        .map(String::as_str)
        .unwrap_or("sans-serif");
    css.push("font-family", &css_string(family));
    css.push("font-size", &px(text_style.font_size));
    css.push("font-weight", &text_style.font_weight.to_string());
    css.push(
        "font-style",
        match text_style.font_style {
            HtmlFontStyle::Normal => "normal",
            HtmlFontStyle::Italic => "italic",
            HtmlFontStyle::Oblique => "oblique",
        },
    );
    css.push("line-height", &px(text_style.line_height.max(0.01)));
    css.push("letter-spacing", &px(text_style.letter_spacing));
    css.push("word-spacing", &px(text_style.word_spacing));
    css.push("color", &css_color(text_style.color));
    css.push("text-align", "left");
    css.push("text-indent", "0px");
    css.push("white-space", "pre");
    add_feature(features, "html.list_style", HtmlParity::Approximate, LIST_STYLE_DETAIL);
    add_feature(
        features,
        "html.text",
        HtmlParity::Approximate,
        "HTML text is real DOM text positioned from NinoCut layout; browser shaping and glyph rasterization differ from swash",
    );
    let _ = write!(out, "<div data-part=\"html-marker\" data-source-tag=\"marker\" data-list-style-position=\"{}\"", position_css(marker.position));
    if let Some(parent) = parent_html_id {
        let _ = write!(out, " data-parent-ninocut-id=\"{}\"", escape_html(parent));
    }
    if let Some(path) = compilation.dom.path(layout_box.dom) {
        let _ = write!(out, " data-dom-path=\"{}\"", escape_html(path.as_str()));
    }
    let _ = writeln!(
        out,
        " style=\"{}\">{}</div>",
        escape_html(&css.finish()),
        escape_html(&marker.text)
    );
    Ok(())
}

fn position_css(position: ListStylePosition) -> &'static str {
    match position {
        ListStylePosition::Inside => "inside",
        ListStylePosition::Outside => "outside",
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_text_line(
    compilation: &Compilation,
    layout_box: &ninocut_html::layout::LayoutBox,
    line: &ninocut_html::layout::TextLine,
    style: &HtmlTextStyle,
    decorations: &[TextDecoration],
    shadows: &[ninocut_html::style::TextShadow],
    overflow: Option<&html_bridge::TextOverflowLinePlan>,
    visibility: Visibility,
    world: Affine,
    opacity: f32,
    parent_html_id: Option<&str>,
    out: &mut String,
    features: &mut Vec<HtmlFeatureParity>,
) -> EngineResult<()> {
    let (display_text, line_width) = if let Some(entry) = overflow {
        let prefix = html_bridge::text_overflow_kept_prefix(&line.text, entry.kept_bytes);
        let mut text = prefix.to_owned();
        if entry.ellipsis.is_some() {
            text.push_str(ninocut_html::layout::TEXT_OVERFLOW_ELLIPSIS);
        }
        if text.is_empty() {
            return Ok(());
        }
        let width = entry.kept_width.max(0.0)
            + entry
                .ellipsis
                .map_or(0.0, |ellipsis| ellipsis.width.max(0.0));
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            1.0
        };
        (text, width)
    } else {
        (line.text.clone(), line.rect.width.max(1.0))
    };
    let mut css = Css::new();
    css.push("position", "absolute");
    css.push("left", "0");
    css.push("top", "0");
    css.push("width", &px(line_width));
    css.push("height", &px(line.rect.height.max(1.0)));
    css.push("margin", "0");
    css.push("padding", "0");
    css.push("box-sizing", "border-box");
    css.push("display", "block");
    css.push("overflow", "visible");
    css.push("transform-origin", "0 0");
    css.push("transform", &matrix_at(world, line.rect.x, line.rect.y));
    css.push("opacity", &number(opacity));
    css.push("visibility", visibility_css(visibility));
    let family = style
        .font_family
        .first()
        .map(String::as_str)
        .unwrap_or("sans-serif");
    css.push("font-family", &css_string(family));
    css.push("font-size", &px(style.font_size));
    css.push("font-weight", &style.font_weight.to_string());
    css.push(
        "font-style",
        match style.font_style {
            HtmlFontStyle::Normal => "normal",
            HtmlFontStyle::Italic => "italic",
            HtmlFontStyle::Oblique => "oblique",
        },
    );
    css.push("line-height", &px(style.line_height.max(0.01)));
    css.push("letter-spacing", &px(style.letter_spacing));
    if style.letter_spacing != 0.0 {
        add_feature(
            features,
            "html.letter_spacing",
            HtmlParity::Approximate,
            "letter-spacing is emitted from computed style on flattened text lines; NinoCut adds the spacing to every shaped glyph advance (including the final glyph) and uses it for layout and wrapping, while browser shaping, kerning, and trailing spacing may differ",
        );
    }
    css.push("word-spacing", &px(style.word_spacing));
    if style.word_spacing != 0.0 {
        add_feature(
            features,
            "html.word_spacing",
            HtmlParity::Approximate,
            "word-spacing is emitted from computed style on flattened text lines; NinoCut adds the spacing after each U+0020 word-separator space (excluding tab-generated spaces) and uses it for layout and wrapping, while browser shaping, kerning, and word-separator handling may differ",
        );
    }
    css.push("color", &css_color(style.color));
    css.push("text-indent", "0px");
    if html_bridge::effective_block_text_indent(compilation, layout_box.dom) != 0.0 {
        add_feature(
            features,
            "html.text_indent",
            HtmlParity::Approximate,
            "text-indent applies to the first formatted line of each inline formatting run of a block container (inline span overrides do not change the enclosing block's first-line indent, while inline-block, flex, and grid items apply their own inherited or overridden computed value); the indent is baked into flattened text-line placement and first-line wrapping width, and lines emit text-indent:0px so browsers do not indent them again, while browser mixed-content anonymous-block, out-of-flow, RTL, and intrinsic sizing semantics may differ",
        );
    }
    css.push("text-align", text_align_css(style.text_align));
    if style.text_align == HtmlTextAlign::Justify {
        add_feature(
            features,
            "html.text_align_justify",
            HtmlParity::Approximate,
            "text-align: justify is emitted from computed style on flattened text lines; NinoCut expands collapsed U+0020 word-separator gaps by the positive leftover width on non-final soft-wrapped lines (excluding lines ended by hard breaks or preserved newlines, the final line, preserved whitespace, and tab-generated spaces) and carries fragment offsets in flattened line placement, while flattened white-space: pre single-line elements are not re-justified by browsers and shaping or spacing may differ",
        );
    }
    css.push("white-space", "pre");
    if style.overflow_wrap != OverflowWrap::Normal {
        css.push("overflow-wrap", style.overflow_wrap.as_str());
    }
    if style.word_break != WordBreak::Normal {
        css.push("word-break", style.word_break.as_str());
    }
    if let Some(innermost) = decorations.last() {
        let mut lines = TextDecorationLine::NONE;
        for decoration in decorations {
            lines = lines.union(decoration.line);
        }
        let mut keywords = Vec::new();
        if lines.underline {
            keywords.push("underline");
        }
        if lines.overline {
            keywords.push("overline");
        }
        if lines.line_through {
            keywords.push("line-through");
        }
        let line_keyword = if keywords.is_empty() {
            "none".to_owned()
        } else {
            keywords.join(" ")
        };
        css.push("text-decoration-line", &line_keyword);
        css.push("text-decoration-style", innermost.style.as_str());
        css.push("text-decoration-color", &css_color(innermost.color));
        css.push(
            "text-decoration-thickness",
            &match innermost.thickness {
                ninocut_html::style::TextDecorationThickness::Auto => "auto".to_owned(),
                ninocut_html::style::TextDecorationThickness::Px(value) => px(value),
            },
        );
        css.push(
            "text-underline-offset",
            &match innermost.underline_offset {
                ninocut_html::style::TextUnderlineOffset::Auto => "auto".to_owned(),
                ninocut_html::style::TextUnderlineOffset::Px(value) => px(value),
            },
        );
        add_feature(
            features,
            "html.text_decoration",
            HtmlParity::Approximate,
            "text decorations are emitted as CSS text-decoration properties on flattened text-line elements and NinoCut paints deterministic solid rectangles in linear light; browser underline placement, automatic thickness/offset metrics, and multiple propagated decorations with different colors, styles, or thicknesses differ (line keywords are unioned and style, color, thickness, and underline offset come from the innermost decoration)",
        );
    }

    let mut shadow_css = Vec::new();
    for shadow in shadows {
        if shadow.color.a <= 0.0
            || !shadow.offset_x.is_finite()
            || !shadow.offset_y.is_finite()
            || !shadow.blur.is_finite()
        {
            continue;
        }
        let blur = shadow.blur.max(0.0).min(ninocut_render::MAX_BLUR_RADIUS);
        shadow_css.push(format!(
            "{}px {}px {}px {}",
            number(shadow.offset_x),
            number(shadow.offset_y),
            number(blur),
            css_color(shadow.color)
        ));
        add_feature(
            features,
            "html.text_shadow",
            HtmlParity::Approximate,
            "text shadows use CSS blur; NinoCut uses three box-blur passes and clamps radius at 128px",
        );
    }
    if !shadow_css.is_empty() {
        css.push("text-shadow", &shadow_css.join(", "));
    }

    add_feature(
        features,
        "html.text",
        HtmlParity::Approximate,
        "HTML text is real DOM text positioned from NinoCut layout; browser shaping and glyph rasterization differ from swash",
    );
    add_feature(
        features,
        "html.box",
        HtmlParity::Approximate,
        "HTML boxes are reconstructed from NinoCut compiler layout; browser antialiasing may differ",
    );

    let parent_scene_id = compilation.dom.scene_id(layout_box.dom).map(|id| id.as_str()).or(parent_html_id);
    let _ = write!(out, "<div data-part=\"html-text\" data-source-tag=\"text\"");
    if let Some(parent) = parent_scene_id {
        let _ = write!(out, " data-parent-ninocut-id=\"{}\"", escape_html(parent));
    }
    if let Some(path) = compilation.dom.path(layout_box.dom) {
        let _ = write!(out, " data-dom-path=\"{}\"", escape_html(path.as_str()));
    }
    let _ = writeln!(
        out,
        " style=\"{}\">{}</div>",
        escape_html(&css.finish()),
        escape_html(&display_text)
    );
    Ok(())
}

fn safe_tag(source: &str) -> &'static str {
    match source.to_ascii_lowercase().as_str() {
        "span" => "span",
        "p" => "p",
        "h1" => "h1",
        "h2" => "h2",
        "h3" => "h3",
        "h4" => "h4",
        "h5" => "h5",
        "h6" => "h6",
        "ul" => "ul",
        "ol" => "ol",
        "li" => "li",
        "section" => "section",
        "article" => "article",
        "header" => "header",
        "footer" => "footer",
        "main" => "main",
        "nav" => "nav",
        "aside" => "aside",
        "figure" => "figure",
        "figcaption" => "figcaption",
        "blockquote" => "blockquote",
        "pre" => "pre",
        "code" => "code",
        "strong" => "strong",
        "em" => "em",
        "b" => "b",
        "i" => "i",
        "u" => "u",
        "s" => "s",
        "small" => "small",
        "sub" => "sub",
        "sup" => "sup",
        "hr" => "hr",
        _ => "div",
    }
}

fn uniform_border_width(style: &ninocut_html::style::ComputedStyle) -> Option<f32> {
    let widths = style.effective_border_width();
    let uniform = (widths.top - widths.right).abs() < 1.0e-4
        && (widths.top - widths.bottom).abs() < 1.0e-4
        && (widths.top - widths.left).abs() < 1.0e-4;
    let solid = style.border_style.top == BorderStyle::Solid
        && style.border_style.right == BorderStyle::Solid
        && style.border_style.bottom == BorderStyle::Solid
        && style.border_style.left == BorderStyle::Solid;
    let same_color = style.border_color.top == style.border_color.right
        && style.border_color.top == style.border_color.bottom
        && style.border_color.top == style.border_color.left;
    (uniform && solid && same_color && widths.top > 0.0).then_some(widths.top)
}

fn gradient_stops_css(stops: &[HtmlGradientStop]) -> String {
    let converted: Vec<RenderGradientStop> = stops
        .iter()
        .map(|stop| RenderGradientStop {
            color: stop.color,
            position: stop.position,
        })
        .collect();
    let resolved = resolve_gradient_stops(&converted);
    resolved
        .iter()
        .map(|stop| {
            format!(
                "{} {}%",
                css_color(stop.color),
                number(stop.position.unwrap_or(0.0) * 100.0)
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn linear_gradient_css(gradient: &LinearGradient) -> String {
    format!(
        "linear-gradient({}deg, {})",
        number(gradient.angle_deg),
        gradient_stops_css(&gradient.stops)
    )
}

fn radial_gradient_css(gradient: &RadialGradient, image_size: Vec2) -> String {
    let shape = match gradient.shape {
        HtmlRadialShape::Circle => "circle",
        HtmlRadialShape::Ellipse => "ellipse",
    };
    let center_x = gradient.center_x.resolve_or_zero(image_size.x);
    let center_y = gradient.center_y.resolve_or_zero(image_size.y);
    format!(
        "radial-gradient({shape} farthest-corner at {}px {}px, {})",
        number(center_x),
        number(center_y),
        gradient_stops_css(&gradient.stops)
    )
}

fn dimension_css(dimension: &Dimension) -> Option<String> {
    match dimension {
        Dimension::Px(value) if value.is_finite() => Some(format!("{}px", number(*value))),
        Dimension::Percent(fraction) if fraction.is_finite() => {
            Some(format!("{}%", number(fraction * 100.0)))
        }
        Dimension::Calc { px, percent } if px.is_finite() && percent.is_finite() => {
            if *percent == 0.0 {
                Some(format!("{}px", number(*px)))
            } else if *px == 0.0 {
                Some(format!("{}%", number(percent * 100.0)))
            } else {
                Some(format!(
                    "calc({}px + {}%)",
                    number(*px),
                    number(percent * 100.0)
                ))
            }
        }
        Dimension::Math(function) => Some(function.to_css()),
        _ => None,
    }
}

fn edge_css(edge: BackgroundEdge) -> &'static str {
    match edge {
        BackgroundEdge::Left => "left",
        BackgroundEdge::Right => "right",
        BackgroundEdge::Top => "top",
        BackgroundEdge::Bottom => "bottom",
    }
}

fn background_position_axis_css(component: &BackgroundPositionComponent) -> String {
    match component {
        BackgroundPositionComponent::Relative(dimension) => {
            dimension_css(dimension).unwrap_or_else(|| "0%".to_owned())
        }
        BackgroundPositionComponent::Edge { edge, offset } => format!(
            "{} {}",
            edge_css(*edge),
            dimension_css(offset).unwrap_or_else(|| "0px".to_owned())
        ),
    }
}

fn background_position_css(
    position: &BackgroundPosition,
    area: Vec2,
    image: Vec2,
) -> String {
    let x_edge = matches!(
        &position.x,
        BackgroundPositionComponent::Edge { .. }
    );
    let y_edge = matches!(
        &position.y,
        BackgroundPositionComponent::Edge { .. }
    );
    if !x_edge && !y_edge {
        return format!("{} {}", background_position_axis_css(&position.x), background_position_axis_css(&position.y));
    }
    if x_edge && y_edge {
        return format!("{} {}", background_position_axis_css(&position.x), background_position_axis_css(&position.y));
    }
    match html_bridge::resolve_background_position(position, area, image) {
        Some(offset) => format!("{}px {}px", number(offset.x), number(offset.y)),
        None => format!(
            "{} {}",
            background_position_axis_css(&position.x),
            background_position_axis_css(&position.y)
        ),
    }
}

fn background_size_component_css(value: Option<&Dimension>) -> String {
    match value {
        Some(dimension) => dimension_css(dimension).unwrap_or_else(|| "auto".to_owned()),
        None => "auto".to_owned(),
    }
}

fn background_size_css(size: &BackgroundSize) -> String {
    match size {
        BackgroundSize::Auto => "auto".to_owned(),
        BackgroundSize::Cover => "cover".to_owned(),
        BackgroundSize::Contain => "contain".to_owned(),
        BackgroundSize::Explicit { width, height } => format!(
            "{} {}",
            background_size_component_css(width.as_ref()),
            background_size_component_css(height.as_ref())
        ),
    }
}

fn visibility_css(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Visible => "visible",
        Visibility::Hidden => "hidden",
    }
}

fn text_align_css(align: HtmlTextAlign) -> &'static str {
    match align {
        HtmlTextAlign::Left => "left",
        HtmlTextAlign::Center => "center",
        HtmlTextAlign::Right => "right",
        HtmlTextAlign::Justify => "justify",
    }
}

fn matrix_at(affine: Affine, x: f32, y: f32) -> String {
    let tx = affine.m11 * x + affine.m21 * y + affine.tx;
    let ty = affine.m12 * x + affine.m22 * y + affine.ty;
    format!(
        "matrix({},{},{},{},{},{})",
        number(affine.m11),
        number(affine.m12),
        number(affine.m21),
        number(affine.m22),
        number(tx),
        number(ty)
    )
}

fn add_feature(
    features: &mut Vec<HtmlFeatureParity>,
    feature: &str,
    parity: HtmlParity,
    detail: &str,
) {
    if features.iter().any(|entry| entry.feature == feature) {
        return;
    }
    features.push(HtmlFeatureParity {
        feature: feature.to_owned(),
        parity,
        detail: detail.to_owned(),
    });
}

struct Css(String);

impl Css {
    fn new() -> Self {
        Self(String::new())
    }

    fn push(&mut self, property: &str, value: &str) {
        if value.is_empty() {
            return;
        }
        self.0.push_str(property);
        self.0.push(':');
        self.0.push_str(value);
        self.0.push(';');
    }

    fn finish(self) -> String {
        self.0
    }
}
