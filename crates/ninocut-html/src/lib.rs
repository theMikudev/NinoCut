#![forbid(unsafe_code)]

//! HTML/CSS compiler foundation for NinoCut.
//!
//! The crate parses an HTML document into a deterministic arena DOM, applies a
//! documented CSS subset (cascade, inheritance, custom properties), computes
//! styles, lays out a deterministic box tree, and extracts transitions and
//! keyframes as intermediate animation specs. Turning boxes into scene objects
//! is the caller's job; nothing here renders pixels.
//!
//! # Stable ids
//!
//! Every element receives a [\`SceneId\`]. \`data-ninocut-id\` takes precedence
//! over \`id\`; the value is mapped to the scene-id character set
//! (letters, digits, \`.\`, \`_\`, \`:\`, \`-\`), runs of separators collapse, leading
//! and trailing separators are trimmed, and the result is limited to 96
//! characters. The final id is \`html:<sanitized>\`. Elements without an
//! explicit id receive \`html:dom:<element-index-path>\` (for example
//! \`html:dom:0.1.2\`), which is deterministic for a document but changes when
//! preceding siblings are inserted. Duplicate explicit ids get \`-2\`, \`-3\`, ...
//! and a \`duplicate_id\` diagnostic.
//!
//! # Supported CSS subset
//!
//! * Selectors: type, universal, \`.class\`, \`#id\`, attribute selectors, descendant
//!   and child combinators, adjacent and general sibling combinators, \`:root\`,
//!   \`:first-child\`, \`:last-child\`, \`:only-child\`, \`:empty\`, \`:nth-child()\`.
//!   Interaction pseudo-classes (`:hover`, `:focus`, `:active`) match only
//!   when the caller forces them through [`ForcedStates`]; by default they
//!   never match.
//! * Layout: block flow (without margin collapsing), inline flow with a
//!   pluggable [\`TextMeasurer\`], border-box and content-box sizing, min/max
//!   sizes, auto horizontal margins, relative/absolute/fixed positioning.
//! * Flexbox: row/column and reverse directions, wrap, justify-content,
//!   align-items/self, align-content, gap, grow/shrink, flex-basis. Item
//!   intrinsic heights are estimated for auto sizing.
//! * CSS Grid: fixed/percent/fr/auto tracks, \`repeat(<n>, ...)\`, row/column
//!   gaps, explicit line and \`span\` placement, row-flow auto placement.
//! * Typography: font family/size/weight/style, line height, inherited
//!   `letter-spacing`, text alignment and transform; shapes come from the
//!   measurer, no font files are loaded here. `letter-spacing` accepts signed
//!   `px`/`em`/`rem` and `calc()` (viewport units resolve at computed time;
//!   percentages, including inside `calc()`, are invalid) and inherits as
//!   computed pixels; `normal` and unset compute to `0px`. Malformed,
//!   percentage, unitless non-zero, and multiple-token values report
//!   `invalid_value`; unsupported units, keywords (including CSS-wide
//!   `inherit`/`initial`/`unset`), and non-`calc()` functions report
//!   `unsupported_value`. Spacing is added to every measured glyph/scalar
//!   advance including spaces and the final glyph/scalar of a line and is
//!   included in line width, matching the native shaper's all-glyph semantics
//!   (each glyph of a multi-glyph cluster is advanced; browsers may differ in
//!   shaping, kerning, or trailing spacing). Callers map
//!   `ComputedStyle::letter_spacing`/`TextStyle::letter_spacing` to native
//!   `SceneTextStyle.letter_spacing`. `text-align: justify` currently lays
//!   out like `left`. `word-spacing` and `text-indent` remain unsupported.
//! * CSS `calc()` v1: case-insensitive `calc()` with nested parentheses/nested
//!   `calc()`, unary `+`/`-`, binary `+`, `-`, `*`, `/` (standard
//!   precedence; binary `+`/`-` require whitespace around them), decimal and
//!   exponent numbers. Operands accept `px`, `%`, `em`, `rem`, `vw`, `vh`
//!   and unitless numbers where valid; `vw`/`vh` resolve against the compile
//!   viewport, `em`/`rem` against the computed font context, and
//!   length+percentage expressions defer to layout (`Dimension::Calc`).
//!   Supported properties: `width`, `height`, `min-width`, `max-width`,
//!   `min-height`, `max-height`, `margin`/`padding` longhands and shorthands,
//!   `top`/`right`/`bottom`/`left`, `font-size`, `line-height` (length or
//!   number), border radius longhands and shorthand, `gap`/`row-gap`/
//!   `column-gap`, `flex-basis` and the basis part of `flex`, `translate()`/
//!   `translateX()`/`translateY()` length arguments, border width longhands/
//!   shorthands (absolute units only), `letter-spacing` (signed absolute
//!   lengths; percentages rejected, including inside `calc()`),
//!   `grid-template-columns`/`grid-template-rows` track sizes,
//!   `background-position`, `background-size`, `background-origin`,
//!   `background-clip`, and `font` shorthand size/line-height.
//!   `var()` substitutes before value parsing, so cascade variables and
//!   fallbacks work inside `calc()`. Unsupported functions/units, malformed
//!   expressions, division by zero, and non-finite/overflowing results emit
//!   `invalid_value`/`unsupported_value` diagnostics (with selector/source
//!   location) and fall back to the previous declaration or initial value.
//!   Selector matching and `var()` expansion are deterministically bounded and
//!   report `complexity_limit` when a budget is exceeded.
//! * Painting data: colors, linear/radial gradients with non-inherited
//!   `background-position`/`background-size`/`background-repeat` (one keyword or
//!   the two-value `space`/`round` axis form), `background-origin`, and
//!   `background-clip` (border-box/padding-box/content-box), box/text shadows,
//!   transforms, border radius, opacity, overflow, background color.
//! * Animation: transition longhands and shorthand, animation longhands and
//!   shorthand, and \`@keyframes\` with offsets and per-frame easing.
//!
//! # Documented limitations
//!
//! * \`@media\`, \`@import\`, \`@supports\`, \`@font-face\` and other at-rules are
//!   reported as \`unsupported_at_rule\` and skipped.
//! * \`url()\` images, multiple background image layers (the \`background\`
//!   shorthand supports one gradient layer with optional position/size/repeat
//!   and origin/clip box keywords plus a final background-color fallback
//!   layer), \`background-clip: text\`, \`background-origin: text\`, tables,
//!   floats, \`position: sticky\`, pseudo-elements, and \`:not\`/\`:is\`/\`:has\`
//!   are unsupported and diagnosed.
//!   Outside \`calc()\`, plain \`vw\`/\`vh\` remain unsupported, as do
//!   \`min()\`/\`max()\`/\`clamp()\`, trigonometry, \`env()\`, \`attr()\`,
//!   other units (\`ch\`, \`ex\`, \`vmin\`, \`vmax\`, \`cm\`, \`mm\`, \`in\`,
//!   \`pt\`), the \`inset\` shorthand, and \`calc()\` in colors, shadows,
//!   gradients, opacity, \`flex-grow\`/\`flex-shrink\`, or other non-listed
//!   properties. \`currentColor\` resolves against the element's final cascaded
//!   \`color\` for every supported color property.
//! * Margin collapsing is not implemented. Percentage padding and margins
//!   resolve against the containing block width; percentage heights only
//!   resolve when the containing block height is definite.
//! * Relative percentage insets resolve against the nearest block-container
//!   ancestor's content box; vertical percentages behave as \`auto\` when that
//!   containing block height is indefinite.
//! * Percentage \`line-height\` computes to a pixel length against the element's
//!   font size; unitless \`line-height\` remains an inherited multiplier.
//! * \`letter-spacing\` percentages (even inside \`calc()\`), unsupported
//!   units/keywords/functions, and CSS-wide \`inherit\`/\`initial\`/\`unset\` are
//!   unsupported and fall back with typed diagnostics. Spacing applies to
//!   every measured Unicode scalar/glyph advance including the final one and
//!   is included in line width, so counter-kerned or ligature/multi-glyph
//!   cluster shaping and trailing spacing can differ from browsers; extremely
//!   negative spacing can collapse advances, and word spacing/tab stops use a
//!   deterministic half-font-size fallback when the measured space advance is
//!   non-positive. \`word-spacing\` and \`text-indent\` remain unsupported.
//! * Each text node is a single box whose fragments span lines; inline element
//!   boxes are represented by one union box plus per-line fragments.
//! * Grid \`auto-flow: column\` falls back to row flow with a diagnostic.
//! * No rendering, font loading, shaping, or bidi are part of this crate.
//!   Line breaking is simplified to whitespace/explicit breaks plus
//!   `overflow-wrap`/`word-break` character-boundary breaking (no full
//!   UAX #14 or CJK per-character rules; `word-break: keep-all` matches
//!   `normal`).
//!
//! # Determinism
//!
//! Traversals use document order and \`Vec\`s; maps that affect output are
//! \`BTreeMap\`s. No clock, randomness, environment, or network access is used.

pub mod animation;
pub mod css;
pub mod diagnostics;
pub mod dom;
pub mod error;
pub mod html;
pub mod layout;
pub mod state;
pub mod style;

/// Options for one compilation.
#[derive(Debug, Clone, PartialEq)]
pub struct CompileOptions {
    /// Viewport used as the initial containing block.
    pub viewport: Size,
    /// Root font size in pixels before author styles are applied.
    pub root_font_size: f32,
    /// Whether \`<style>\` elements in the document are compiled automatically.
    pub include_document_styles: bool,
    /// Maximum number of DOM nodes; exceeding it returns a resource error.
    pub max_elements: usize,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            viewport: Size::new(800.0, 600.0),
            root_font_size: 16.0,
            include_document_styles: true,
            max_elements: 100_000,
        }
    }
}

impl CompileOptions {
    /// Validate option invariants without touching any document.
    pub fn validate(&self) -> Result<(), CompileError> {
        if !self.viewport.width.is_finite()
            || !self.viewport.height.is_finite()
            || self.viewport.width <= 0.0
            || self.viewport.height <= 0.0
        {
            return Err(CompileError::InvalidViewport {
                width: self.viewport.width,
                height: self.viewport.height,
            });
        }
        if !self.root_font_size.is_finite() || self.root_font_size <= 0.0 {
            return Err(CompileError::InvalidRootFontSize {
                size: self.root_font_size,
            });
        }
        if self.max_elements == 0 {
            return Err(CompileError::InvalidOption {
                name: "max_elements",
                message: "must be greater than zero".to_owned(),
            });
        }
        Ok(())
    }
}

/// Result of compiling a document.
#[derive(Debug, Clone, PartialEq)]
pub struct Compilation {
    /// Parsed DOM with stable scene ids.
    pub dom: Dom,
    /// Stylesheets in cascade order: document \`<style>\` blocks first, then the
    /// stylesheets supplied by the caller.
    pub stylesheets: Vec<Stylesheet>,
    /// Computed styles indexed by DOM node index; text nodes are \`None\`.
    pub styles: Vec<Option<ComputedStyle>>,
    /// Laid-out box tree.
    pub layout: LayoutTree,
    /// Extracted transitions, animations, and keyframes.
    pub animations: AnimationSet,
    /// All recoverable diagnostics in insertion order.
    pub diagnostics: Diagnostics,
}

impl Compilation {
    /// Computed style for a DOM node.
    #[must_use]
    pub fn style(&self, node: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(node.index()).and_then(Option::as_ref)
    }

    /// Layout box for a DOM node.
    #[must_use]
    pub fn layout_box(&self, node: NodeId) -> Option<&layout::LayoutBox> {
        self.layout.for_node(node)
    }

    /// Stable scene id for a DOM node.
    #[must_use]
    pub fn scene_id(&self, node: NodeId) -> Option<&SceneId> {
        self.dom.scene_id(node)
    }

    /// Element with a given scene id.
    #[must_use]
    pub fn element_by_scene_id(&self, scene_id: &str) -> Option<NodeId> {
        self.dom.element_by_scene_id(scene_id)
    }
}

/// Compile with the deterministic test text measurer.
pub fn compile(
    html: &str,
    stylesheets: &[&str],
    options: &CompileOptions,
) -> Result<Compilation, CompileError> {
    compile_with_measurer(html, stylesheets, options, &DeterministicTextMeasurer::default())
}

/// Compile a document with a caller-provided [\`TextMeasurer\`].
pub fn compile_with_measurer(
    html_source: &str,
    stylesheets: &[&str],
    options: &CompileOptions,
    measurer: &dyn TextMeasurer,
) -> Result<Compilation, CompileError> {
    compile_with_measurer_and_states(
        html_source,
        stylesheets,
        options,
        measurer,
        &state::ForcedStates::default(),
    )
}

/// Compile with forced CSS interaction states and the deterministic test
/// measurer.
///
/// ForcedStates names elements whose :hover, :focus, or :active pseudo-classes
/// match during the cascade. An element id that does not exist is rejected
/// with CompileError::UnknownElementId. Compiling with an empty map is
/// identical to compile().
pub fn compile_with_states(
    html: &str,
    stylesheets: &[&str],
    options: &CompileOptions,
    states: &state::ForcedStates,
) -> Result<Compilation, CompileError> {
    compile_with_measurer_and_states(
        html,
        stylesheets,
        options,
        &DeterministicTextMeasurer::default(),
        states,
    )
}

/// Compile a document with a caller-provided TextMeasurer and forced CSS
/// interaction states.
pub fn compile_with_measurer_and_states(
    html_source: &str,
    stylesheets: &[&str],
    options: &CompileOptions,
    measurer: &dyn TextMeasurer,
    states: &state::ForcedStates,
) -> Result<Compilation, CompileError> {
    options.validate()?;
    let mut diagnostics = Diagnostics::default();
    let dom = html::parse_html(html_source, options.max_elements, &mut diagnostics)?;
    let forced_states = states.resolve(&dom)?;

    let mut parsed_sheets: Vec<Stylesheet> = Vec::new();
    if options.include_document_styles {
        let embedded = html::embedded_styles(&dom);
        for (index, css) in embedded.iter().enumerate() {
            parsed_sheets.push(css::parse_stylesheet(css, index, &mut diagnostics));
        }
    }
    for (offset, css) in stylesheets.iter().enumerate() {
        let index = parsed_sheets.len().saturating_add(offset);
        parsed_sheets.push(css::parse_stylesheet(css, index, &mut diagnostics));
    }

    // Source order is global across every stylesheet in cascade order.
    let mut source_order = 0u32;
    for stylesheet in &mut parsed_sheets {
        for rule in &mut stylesheet.rules {
            rule.source_order = source_order;
            source_order = source_order.saturating_add(1);
        }
        for keyframes in &mut stylesheet.keyframes {
            keyframes.source_order = source_order;
            source_order = source_order.saturating_add(1);
        }
    }

    let styles = css::cascade::compute_styles(
        &dom,
        &parsed_sheets,
        options.root_font_size,
        options.viewport,
        &forced_states,
        &mut diagnostics,
    );
    let layout = layout::layout_document(
        &dom,
        &styles,
        measurer,
        options.viewport,
        &mut diagnostics,
    );
    let animations = animation::extract(&dom, &styles, &parsed_sheets);

    Ok(Compilation {
        dom,
        stylesheets: parsed_sheets,
        styles,
        layout,
        animations,
        diagnostics,
    })
}

/// Builder-style entry point for repeated compilations with the same options
/// and external stylesheets.
#[derive(Debug, Clone)]
pub struct Compiler {
    options: CompileOptions,
    stylesheets: Vec<String>,
}

impl Compiler {
    /// Create a compiler with options and no external stylesheets.
    #[must_use]
    pub fn new(options: CompileOptions) -> Self {
        Self {
            options,
            stylesheets: Vec::new(),
        }
    }

    /// Append one external stylesheet after previously added stylesheets.
    pub fn add_stylesheet(&mut self, css: impl Into<String>) {
        self.stylesheets.push(css.into());
    }

    /// Append external stylesheets in order.
    pub fn add_stylesheets<I>(&mut self, stylesheets: I)
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        for stylesheet in stylesheets {
            self.add_stylesheet(stylesheet);
        }
    }

    /// Compile with the deterministic test measurer.
    pub fn compile(&self, html: &str) -> Result<Compilation, CompileError> {
        self.compile_with_measurer(html, &DeterministicTextMeasurer::default())
    }

    /// Compile with a custom text measurer.
    pub fn compile_with_measurer(
        &self,
        html: &str,
        measurer: &dyn TextMeasurer,
    ) -> Result<Compilation, CompileError> {
        let refs: Vec<&str> = self.stylesheets.iter().map(String::as_str).collect();
        compile_with_measurer(html, &refs, &self.options, measurer)
    }

    /// Compile with forced CSS interaction states.
    pub fn compile_with_states(
        &self,
        html: &str,
        states: &state::ForcedStates,
    ) -> Result<Compilation, CompileError> {
        self.compile_with_measurer_and_states(html, &DeterministicTextMeasurer::default(), states)
    }

    /// Compile with a custom text measurer and forced CSS interaction states.
    pub fn compile_with_measurer_and_states(
        &self,
        html: &str,
        measurer: &dyn TextMeasurer,
        states: &state::ForcedStates,
    ) -> Result<Compilation, CompileError> {
        let refs: Vec<&str> = self.stylesheets.iter().map(String::as_str).collect();
        compile_with_measurer_and_states(html, &refs, &self.options, measurer, states)
    }
}

pub use animation::{AnimationSet, ElementAnimations};
pub use css::selector::{
    AttributeOperator, AttributeSelector, Combinator, CompoundSelector, PseudoClass, Selector,
    SelectorPart, Specificity,
};
pub use css::values::{
    is_supported_property, parse_declared_value, PropertyId, PropertyValue, ValueContext,
};
pub use css::{Declaration, Keyframe, KeyframeDeclaration, Keyframes, Rule, Stylesheet};
pub use diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity, SourceLocation};
pub use dom::{Attribute, Dom, DomNode, DomPath, NodeId, NodeKind, SceneId};
pub use error::{CompileError, ValueError, ValueErrorKind};
pub use layout::{
    BoxId, BoxKind, DeterministicTextMeasurer, LayoutBox, LayoutTree, TextLine, TextMeasurer,
    TextMetrics, TextRun,
};
pub use state::{ForcedStates, InteractionState, ResolvedStates, StateSet};
pub use style::{
    AlignContent, AlignItems, AlignSelf, AnimationDirection, AnimationFillMode, AnimationSpec,
    BackgroundBox, BackgroundClip, BackgroundEdge, BackgroundImage, BackgroundOrigin,
    BackgroundPosition, BackgroundPositionComponent, BackgroundRepeat, BackgroundRepeatAxis,
    BackgroundSize, BorderStyle, BoxShadow, BoxSizing, ComputedStyle, Corners,
    Dimension, Display,
    Easing, Edges, FlexDirection, FlexWrap, FontStyle, GradientStop, GridAutoFlow, GridLine,
    GridPlacement, IterationCount, JustifyContent, LineHeight, LinearGradient, OutlineStyle,
    Overflow, OverflowWrap, Position, RadialGradient, RadialShape, Radius, Size, TextAlign,
    TextDecoration, TextDecorationLine, TextDecorationStyle, TextDecorationThickness, TextShadow,
    TextTransform, TextStyle, TextUnderlineOffset, TrackSize, TransformOp, TransitionSpec,
    WhiteSpace, WordBreak,
};
