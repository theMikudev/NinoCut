---
name: ninocut-html-scenes
description: Author native NinoCut scenes from HTML/CSS, understand the supported subset and warnings, control HTML node anchors/text/size and bulk animation imports, use full M26 codecs, user fonts, font list, text measure and animation evaluate, inspect render formats (PNG/JPEG/MP4/WebM/GIF/WebP), all-format split/mastering, and export the current frame as inert HTML with parity metadata.
---

# NinoCut HTML/CSS Scenes

Every project/render/inspect command requires an active folder-owned session
from `ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` and keep project/media/output paths inside that folder.
There is no implicit session. Use `--json` and discover flags with
`capabilities --json [COMMAND]` (for example `capabilities --json
project.export-html`); `capabilities --json` entries include flag metadata
including `aliases`. `font list`, `text measure`, and `codec capabilities
--json` are global non-mutating commands, and `docs/codecs.md` documents
codec/render/asset support.

HTML/CSS is an authoring bridge to native layers, not a browser. Unsupported
properties appear in render/export warnings and parity metadata.

## Creating and updating HTML nodes

Create an `html` node with explicit CLI flags (inline markup or a size-limited
UTF-8 `--markup-file` of up to 4 MiB inside the session folder):

```pwsh
ninocut node create --kind html --id card --markup "<div id='card' style='width:320px;height:180px;background:#101820;color:#7ee7b0;font-size:32px;padding:24px'>NinoCut</div>" --size 320,180 --position 960,540 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut node create --kind html --id html-card --markup-file scene.html --size 320,180 --session-id <ID> --json
ninocut node update html-card --markup-file scene.html --size 640,360 --session-id <ID> --json
```

- `--size W,H` is the viewport; layout starts at the node's local origin. The
  node transform, opacity, masks, effects, and blend mode apply to the whole
  flattened document in one isolated group (overlapping boxes do not accumulate
  per-layer alpha). CSS `opacity < 1` on an element similarly flattens that
  element's decorations, text, and descendants before applying opacity once;
  single-box/text opacity is unchanged. Each element gets a stable scene id
  (`html:<id>` or `html:dom:<path>`). Built-in `node effect add/update` is allowed on
  unmaterialized HTML nodes but rejected typed `invalid_argument` once the
  HTML node has child scene nodes (`project materialize-html`); apply effects
  before materializing or to child nodes. Non-adjustment group nodes also
  reject effect add/update typed (adjustment-layer groups with `--adjustment`
  are allowed; legacy loaded docs emit `unsupported_effect_on_group`).
- For new layouts use `--anchor-mode pivot` (position is the pivot; rotation/
  scale happen around it; `--anchor 0.5,0.5` centers the viewport on position).
  The default legacy mode keeps the historical double-anchor offset. See the
  `editor-cli` skill for the exact legacy vs pivot bounds formulas.
- The HTML viewport size is animatable with the typed animation path `size`
  (vec2 `W,H`), and `opacity`, `visible`, and `transform.position/rotation/scale`
  follow the normal property rules (HTML nodes do not paint scene fill/stroke
  material). Use
  `node show card --frame N` / `node bounds card --frame N` to see sampled
  values and animated bounds.
- Fonts use the CLI font stack: system fonts + bundled dirs + embedded Noto
  fallback + persistent user font directory (`NINOCUT_USER_FONTS` or
  install-root `config/fonts`), or `NINOCUT_FONTS=<dir>` override (excludes
  user fonts). `font import FILE [--name NAME] [--replace]` and `font remove
  NAME` are global mutating commands; `status --json` `fonts` reports
  `source` (`system+bundled` or `NINOCUT_FONTS`), `faces`/`face_count`,
  `families`/`family_count`, `family_names`, `ninocut_fonts`, `user_fonts`,
  `user_fonts_count`, `user_font_faces`, `user_font_family_count`,
  `user_font_families`, `sources`, and optional `error`. Invalid explicit
  `NINOCUT_FONTS` directories fail render/inspect typed `invalid_argument`
  while `status` reports the error.
  Pin `NINOCUT_FONTS` for deterministic typography and run `font list
  --contains TEXT` (global) to see families and `faces` style metadata
  (`family`, `style`, `weight`, `post_script_name`, `monospaced`) available to
  HTML and text nodes. CSS `font-style: italic|oblique`, the `font` shorthand,
  and `<em>`/`<i>` map to native/scene text `font_style`; `materialize-html`
  and HTML frame/export metadata preserve it. Face selection uses the closest
  available face; an upright selected face gets cosmic-text's synthetic
  14-degree fake-italic skew for italic/oblique requests. `font list`/`text measure`
  report the same style metadata. Read render warnings; distinct text codes are `missing_font`,
  `missing_glyph`, `text_truncated` (font fallback/wrapping respects
  `max_width`; `box_size` absent/auto measures; fixed boxes clip and can emit
  `text_truncated`). For native text nodes, `text measure` (global) previews
  layout, box, `local_bounds`, and these warnings without rasterizing; it does
  not perform HTML/CSS layout. Use `render start --strict-warnings` for
  deliverables.
- Namespaced/unsupported CSS and HTML parse/layout issues appear in compile/
  render warnings. JS was removed in M13; `project run-script` is a typed
  `not_implemented` stub. Use HTML/CSS, native presets, and forced interaction
  states instead.

Supported subset: HTML parsing; type/class/id/attribute selectors,
combinators, basic pseudo-classes; cascade, specificity, inheritance,
`!important`, variables; block/inline/flex/grid/absolute/relative layout; colors,
backgrounds, typography (including inherited `letter-spacing`/`word-spacing`/`text-indent`, `text-align: justify`, and non-inherited `vertical-align`), inherited `visibility` v1, non-inherited `z-index` v1, non-inherited `order` v1, non-inherited `text-overflow` v1, non-inherited `float`/`clear` v1, inherited `list-style-type`/`list-style-position` and the `list-style` shorthand v1, text decoration,
radius, borders, outline, opacity,
overflow; linear/radial backgrounds, outer/inset box shadows, text shadows, and
CSS transforms painted around the element center. Text is shaped and rasterized
natively. CSS font sizes are finite, positive values up to `MAX_FONT_SIZE`
(4096px, matching native text `MAX_FONT_SIZE`); out-of-range or non-finite
authored `font-size`/`font` shorthand sizes emit `html_invalid_value` and
fall back, and the configured root font size must be in the same range.

CSS fidelity details: transforms use CSS axes in y-down screen coordinates
(`rotate()` is clockwise, `skewX()` shears x by y, `skewY()` shears y by x) and
compose left-to-right around the element center. Relative `left`/`right`
percentages resolve against the containing block content width; `top`/`bottom`
percentages resolve against its content height only when that height is
definite (otherwise they behave as `auto`, i.e. no vertical offset). Percentage
`line-height` (including in the `font` shorthand) computes to a pixel length
against the element font-size and inherits as that length, while unitless
`line-height` inherits as a multiplier. `currentColor` resolves against the
element's final cascaded `color`, independent of declaration or specificity
order, including `color: currentColor` resolving to the inherited color.

HTML fragments are parsed without requiring `<!doctype html>`; valid markup
fragments emit no `html_malformed_html` diagnostic (genuinely malformed markup
still reports it).

Backgrounds: the `background` shorthand accepts colors, one
`linear-gradient()`/`radial-gradient()` image, optional position, optional
`/ size`, a repeat keyword, and a comma-separated final background-color
fallback layer (for example
`background: radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(0,0,0,0) 62%), #050608`
or `background: linear-gradient(...) center / cover no-repeat #101820`).
CSS paints the fallback color below the gradient. `rgba()` alpha accepts unit
numbers `0..1` or percentages. Radial gradient `at x y` percentages resolve
against the resolved gradient image box (default: background positioning area)
and sizing is farthest-corner.

**CSS background placement:** non-inherited longhands `background-position`
(initial `0% 0%`; keywords `left`/`center`/`right`/`top`/`bottom`, lengths,
percentages, `calc()`, 1/2-value syntax and 3/4-value edge-offset syntax such as
`right 10px bottom 20px`), `background-size` (initial `auto auto`; `auto`,
`cover`, `contain`, one/two non-negative lengths/percentages/`calc()` or
`auto`), `background-repeat` (initial `repeat`; one keyword
`repeat`/`repeat-x`/`repeat-y`/`no-repeat`/`space`/`round`, or the two-value
`horizontal vertical` form with `repeat`/`space`/`round`/`no-repeat` per axis;
`repeat-x`/`repeat-y` are the legacy shorthands for `repeat no-repeat`/
`no-repeat repeat`), `background-origin` (initial `padding-box`;
`border-box`/`padding-box`/`content-box`), and `background-clip` (initial
`border-box`; `border-box`/`padding-box`/`content-box`). The shorthand resets
all placement longhands to their initial values unless specified, accepts
`position [/ size]`, one or two repeat values, and one or two box keywords
(first sets `background-origin`, second sets `background-clip`, a single keyword
sets both) in any token order alongside the single gradient image and final
color layer, and still rejects `url()` images, other image functions, and
multiple image layers (`html_unsupported_value`). `background-clip: text` and
`background-origin: text` are `html_unsupported_value`; invalid positions,
negative sizes, invalid repeat/box keyword combinations, and malformed
shorthands report `html_invalid_value`.
The background positioning area is the `background-origin` box (default
padding box) and tiles are clipped to the `background-clip` box (default border
box, following border-radius with a uniform circular radius; padding/content
clips are square). Gradients have no browser intrinsic dimensions: this subset
models the positioning area as the gradient's intrinsic size, so `auto auto`,
`cover`, and `contain` resolve to the positioning-area size and one explicit
dimension with `auto` preserves the positioning-area aspect ratio. Position
percentages use the CSS formula `(positioning_area - image_size) * percent + px`;
edge offsets resolve percentages against the positioning area. Per-axis tile
placement is exact and deterministic: `repeat` tiles from the image position
across the clip box and wraps the tile phase near the clip box for large finite
background positions; `space` keeps the image size, fits `floor(area/image)`
tiles, pins the first and last tile to the origin-box edges and spreads the
leftover space evenly across the N-1 gaps (gaps remain fractional, so a gap can
straddle a pixel edge) when at least two tiles fit; with fewer than two tiles
fitting (including an image larger than the origin box), `space` paints a
single image at its computed `background-position`. `round` rescales the tile
to `area / N` with `N = round(area/image)` (nearest integer, ties away from
zero, minimum one), so a ratio rounding to one yields one full-area tile. Both
`space` and `round` compute the tile grid from the origin box and extend that
pattern (same tile size or rescaling and phase) across a larger clip box.
Background color and gradient tiles are clipped to the `background-clip` box
with the same border-box radius vs square padding/content rule. At most 256
tiles per element are painted in deterministic row-major order from the
top-left of the clip box; larger tile counts emit
`html_background_repeat_capped` and paint only those first 256 tiles (use a
larger `background-size`). `round`/`space` counts are clamped so a sub-pixel
tile cannot explode the grid. Default placement on an element without padding
or border keeps the single full-area gradient fast path pixel-identical to
earlier releases, and explicitly writing the default origin/clip/repeat is
pixel-identical to omitting them. Placement and background color clipping apply
to appended rendering, forced states, and HTML frame semantic export (emits
`background-image`, `background-origin`, `background-clip`,
`background-position`, `background-size`, `background-repeat` as one or two
values, emits `background-clip` for non-default clips on color-only elements,
and reports approximate `html.background_placement` parity; browsers may
resolve gradient intrinsic sizing, space gaps, or round rescaling differently,
and NinoCut caps tiles). Materialized HTML clips the background color rect to
the computed `background-clip` box, emits
`html_materialized_background_image_unsupported`, and does not paint gradients
or gradient placement properties.

**Box sizing / padding:** `box-sizing` is supported and defaults to CSS
`content-box`: `width:332px; padding:24px` creates a 380px outer border box
and overflows a 332px viewport (the padding/border are added outside). Set
`box-sizing: border-box` to include padding and border in the declared
width/height so wrappers stay inside their viewport. `--size W,H` on the
HTML node is the viewport; content-box overflow can clip right/bottom content.

**Flex and layout limits:** flex row/column, wrap, grow/shrink, gaps,
alignment, justify-content, and max-content flex base sizing are implemented.
Text directly inside a `display:flex` or `display:grid` container is
ignored with `html_layout_fallback` (`"text directly inside a flex or grid
container is ignored; wrap it in an element"`) - always wrap flex/grid text in
an element such as `<div>`/`<span>`. `overflow:hidden` clipping is
approximated by clipping layers to the HTML node box and emits `html_overflow`;
clipped text may additionally emit `text_truncated` (`"text was clipped by
the text box or canvas; N line(s) were hidden"`). `html_malformed_html`
diagnostics include the HTML parser's offending token/insertion mode (or
tokenizer state) when available; html5ever's `RcDom` sink does not expose
source line/column/offset spans, so those are not reported for malformed HTML
(CSS diagnostics do carry selector, line, and column).

**White-space and text flow:** `white-space` is inherited and supports
`normal` (default; collapse spaces/tabs/newlines into single spaces and wrap
at spaces/soft breaks), `nowrap` (collapse whitespace but never wrap
automatically; explicit `<br>` and block boundaries still break lines; long
text overflows its box unchanged and clipping follows `overflow`), `pre`
(preserve spaces/tabs and explicit newlines; no automatic wrapping),
`pre-wrap` (preserve spaces/tabs and explicit newlines; wrap at preserved
break opportunities, keeping trailing spaces on the previous line),
`pre-line` (collapse spaces/tabs, preserve explicit newlines, allow
wrapping), and `break-spaces` (preserve spaces including trailing spaces and
explicit newlines; each preserved space is a wrap opportunity and space is
never trimmed; approximated per-space wrapping rather than full browser
break-spaces typography). Tabs expand deterministically to the next multiple
of eight base space advances from the start of the line and are emitted as
spaces; each tab advances at most eight base spaces, and non-finite or
overflowing space-width measurements use a finite deterministic fallback
instead of unbounded expansion.
The `<pre>` element defaults to UA `white-space: pre`; an author rule with an
explicit `white-space` overrides it, and descendants inherit the computed
value. `overflow-wrap` (inherited; legacy alias `word-wrap` accepted) supports
`normal`, `break-word`, and `anywhere`; `word-break` (inherited) supports
`normal`, `break-all`, and `keep-all`. `normal` keeps long unbroken words
overflowing; `break-word`/`anywhere` break a word only when it cannot fit on
a line by itself; `break-all` allows breaks between any characters and fills
the remaining line; `keep-all` behaves like `normal` here because no CJK/UAX
#14 intra-word opportunities exist to suppress. `anywhere` and `break-all`
reduce min-content widths to the widest scalar, `break-word` keeps longest-word
min-content. All breaks use UTF-8 scalar boundaries (no splitting inside a
code point). These properties and modes apply to layout line boxes/heights,
flex/grid/inline-block intrinsic sizing, appended HTML rendering, forced
states, materialized text nodes, and HTML frame semantic export. Malformed or
non-keyword values report `html_invalid_value`; unsupported keywords report
`html_unsupported_value`; supported values never emit
`html_unsupported_property`. Limits: line breaking remains space/newline and
explicit word-breaking based (no full UAX #14, CJK per-character, or bidi
rules), final shaping/kerning is an approximation of browser text layout, and
preserved whitespace at a pre-wrap line end may remain/hang rather than being
trimmed as in a full browser text engine.

**CSS letter-spacing v1:** inherited `letter-spacing` (initial `normal` =
`0px`; case-insensitive `normal` also computes to `0px`). Author values are
signed `px`/`em`/`rem` lengths or `calc()`; `em`/`rem` resolve against
the declaring element's computed font context and inherit as computed pixels,
while `vw`/`vh` inside `calc()` resolve against the HTML node viewport.
Percentages, including inside `calc()`, are invalid (`html_invalid_value`);
negative and zero values are allowed. Malformed, percentage, unitless non-zero,
and multiple-token values report `html_invalid_value`; unsupported units
(`pt`, `ch`, plain `vw`/`vh`, etc.), keywords other than `normal`
(including CSS-wide `inherit`/`initial`/`unset`, which the cascade does not
implement), and non-`calc()` functions report `html_unsupported_value`; both
kinds of failure fall back to the previous declaration or inherited/initial
value, and supported values never emit `html_unsupported_property`. Spacing
adds to every shaped glyph advance in native measurement (including spaces,
tabs, the final glyph of a line, and each glyph of a multi-glyph cluster);
`DeterministicTextMeasurer` adds it to every Unicode scalar including the
final scalar. Trailing spacing is included in line width, matching native
`SceneTextStyle.letter_spacing` shaping; browsers may omit trailing spacing or
differ in shaping/kerning. It participates in wrapping, white-space modes,
8-space tab stops (based on the spaced space advance), `text-align`
(`left`/`center`/`right`/`justify`), `overflow-wrap`/`word-break`,
inline nesting/inheritance/override, UTF-8 scalar boundary breaks,
flex/grid/inline-block intrinsic sizing, and forced states. Materialization maps computed spacing to native
`SceneTextStyle.letter_spacing` on `html:<id>:text-<line>` nodes; HTML frame
semantic export emits computed `letter-spacing` on each flattened text line
and reports approximate `html.letter_spacing` parity when non-zero. Default,
unset, `normal`, and `0px` rendering is pixel-identical. Extremely negative
values can collapse or invert advances; space measurement for word spacing and
tab stops uses a deterministic finite half-font-size fallback when the measured
space advance is non-positive or non-finite, and tab expansion is capped at
eight base spaces per tab.

**CSS word-spacing v1:** inherited `word-spacing` with the same parsing,
inheritance, `calc()` context, and typed diagnostics as `letter-spacing`
(initial/explicit `normal` = `0px`; signed `px`/`em`/`rem` and absolute-unit
`calc()`; negative/zero allowed; percentages including inside `calc()` and
malformed/duplicate values emit `html_invalid_value`; unsupported
units/keywords including CSS-wide `inherit`/`initial`/`unset` and non-`calc()`
functions emit `html_unsupported_value`; fallback to previous
declaration/inherited/initial; supported values never emit
`html_unsupported_property`). Spacing is added to each laid-out U+0020
word-separator space across collapsed spaces, literal preserved spaces
(`pre`/`pre-wrap`/`pre-line`/`break-spaces`), wrapped lines, nested inline
inheritance/override, `text-align` (`left`/`center`/`right`/`justify`),
`overflow-wrap`/`word-break`, UTF-8 scalar boundary breaks,
forced states, and flex/grid/inline-block intrinsic sizing. Spaces generated
by 8-column tab expansion in preserved whitespace are excluded and tab stops
use the base space advance without word spacing; non-space break
opportunities, `<br>`/hard breaks, and non-U+0020 characters such as NBSP are
not spaced (collapsed whitespace produces a U+0020 separator that receives
spacing; leading/trailing collapsed whitespace is trimmed). Trailing preserved
spaces include their spacing in line width. Appended rendering applies the
spacing; default, unset, `normal`, and `0px` rendering is pixel-identical.
Materialized text nodes cannot represent word spacing in native
`SceneTextStyle`, so non-zero computed word-spacing is omitted from
materialized text with `html_materialized_word_spacing_unsupported`; HTML
frame semantic export emits computed `word-spacing` on each flattened text
line and reports approximate `html.word_spacing` parity when non-zero.
Extremely negative values use the same deterministic fallback as
letter-spacing.

**CSS text-indent v1:** inherited `text-indent` with the same parsing,
inheritance, `calc()` context, and typed diagnostics as `letter-spacing` and
`word-spacing` (initial/explicit `normal` = `0px`; signed
`px`/`em`/`rem` and absolute-unit `calc()`; negative/zero allowed;
percentages including inside `calc()` and malformed/duplicate values emit
`html_invalid_value`; unsupported units/keywords including CSS-wide
`inherit`/`initial`/`unset` and non-`calc()` functions emit
`html_unsupported_value`; fallback to previous declaration/inherited/initial;
supported values never emit `html_unsupported_property`). It applies as a
start-edge margin to the first formatted line of each inline formatting run of
a block container in normal flow: the first line starts at the content left
edge plus `text-indent` and wraps within `max(0, width - text-indent)`, while
lines after a soft wrap or hard break use the full content width; negative
values shift left and widen the first line. Inline element overrides do not
change the enclosing block's first-line indent, while inline-block/flex/grid
items apply their own inherited or overridden computed value. It participates
in wrapping, white-space modes (`normal`/`pre`/`pre-wrap`/`pre-line`/
`break-spaces`), `text-align` (`left`/`center`/`right`/`justify`),
`overflow-wrap`/`word-break`, UTF-8 scalar boundary breaks, forced states,
and flex/grid/inline-block intrinsic width/height
sizing. Appended rendering applies the indent; default, unset, `normal`, and
`0px` rendering is pixel-identical. Limits: the indent is always applied from
the left/start edge (no RTL indentation), percentage indents are unsupported,
out-of-flow descendants split inline runs so an inline run after an out-of-flow
child restarts first-line indentation, and intrinsic width/height estimates add
the indent for inline-only content and adjust first-line soft-wrap counts
rather than simulating full multi-child inline flow. Materialized text nodes
bake the indent into text-line placement and line-wrapping geometry, but native
`SceneTextStyle` has no text-indent field, so non-zero effective
block-container text-indent emits `html_materialized_text_indent_unsupported`;
HTML frame semantic export emits `text-indent:0px` on each flattened text
line (the indent is already baked into line placement and wrapping width) and reports
approximate `html.text_indent` parity when non-zero.

**CSS text-align justify v1:** applies to block containers whose computed
`text-align` is `justify`; non-final soft-wrapped lines of an inline
formatting run distribute positive leftover width equally across justifiable
collapsed U+0020 word-separator gaps. Eligible gaps are collapsed spaces
between text pieces (`normal`/`nowrap`/`pre-line`); preserved whitespace
(`pre`/`pre-wrap`/`break-spaces`), tab-expanded spaces, inline
padding/margin/borders, and atomic inline boxes are not eligible. The final
line of a run, lines ended by `<br>` or preserved newlines, single-word or
non-wrapping lines, overflowing lines, and lines with non-positive leftover
stay left-aligned. Justification resolves inside the `text-indent`-adjusted
first-line box, works with `letter-spacing`/`word-spacing`, wrapping,
`overflow-wrap`/`word-break`, inline runs/nested fragments, `text-transform`,
forced states, and flex/grid/inline-block intrinsic sizing without changing
intrinsic sizes; left/center/right output stays pixel-identical. Appended HTML
rendering paints per-fragment justified offsets deterministically, including
text shadows and text-decoration propagation. Materialized text nodes keep
baked fragment placement but cannot paint justified internal spacing in native
`SceneTextStyle`, emitting `html_materialized_justify_unsupported` when a line
carries justification expansion. HTML frame semantic export emits
`text-align: justify` on flattened lines and approximate
`html.text_align_justify` parity when computed `text-align` is justify.

**CSS text-overflow v1:** non-inherited `text-overflow` (initial `clip`) accepts case-insensitive single keyword `clip` or `ellipsis`. Empty, malformed, and multiple-token non-keyword values emit `html_invalid_value`; two-keyword values, CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and unknown keywords emit `html_unsupported_value`; both fall back to the previous declaration or initial `clip`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. Layout geometry and intrinsic sizes are unchanged; default/`clip` rendering stays pixel-identical (the existing `overflow: hidden` clipping approximation and `html_overflow` warning still apply). Ellipsis applies only to single-line LTR inline content (text pieces and inline runs) inside `Display::Block` containers with computed `overflow: hidden` and `white-space: nowrap` or `pre`; the block is skipped (ellipsis behaves as clip) when it contains `<br>`, multi-line text, nested blocks or other formatting contexts (`inline-block`, flex, grid, or replaced elements such as `img`/`svg`/`canvas`/`video`/`audio`/`iframe`/`input`/`button`/`select`/`textarea`/`object`/`embed`/`picture`), or an out-of-flow descendant; `display: none` descendants are ignored. `overflow: visible` (or other non-`hidden` values) and wrapping `white-space` values are no-ops; `white-space: pre` applies when content stays on one line. Fitting is deterministic over laid-out fragments ordered left to right: each fragment is measured with the shared text renderer, whole fragments are kept while their right edge fits the block content box (0.01px layout tolerance), and at the first overflowing fragment the longest UTF-8 scalar-boundary prefix whose width plus the fragment's U+2026 width fits between the fragment's left edge and the content right edge is kept while later fragments keep zero bytes. The ellipsis uses the first truncated fragment's style and sits at `fragment.x + prefix_width`; if the ellipsis itself does not fit, no ellipsis is painted and the longest fitting prefix is kept instead (clip-like fallback). Non-finite fragment positions or content edges leave every fragment unchanged. Appended and forced-state rendering paint the kept prefix and U+2026 glyph with the fragment's style, color, shadows, and decorations clipped at the block content-box right edge while preserving background/border paint; overflowing single-line center/right alignment starts at the content left edge in layout, so ellipsis placement matches across left/center/right alignment. Limits: no RTL/bidi, multi-line ellipsis, two-value `text-overflow`, `fade`, or per-side/longhand forms. Materialized HTML text nodes bake the kept prefix plus U+2026 (re-measured width, same placement/style) and emit `html_materialized_text_overflow_unsupported` once per truncated text run (skipping an empty truncated result); render the HTML node statically for exact clipping. HTML frame semantic export emits computed non-default `text-overflow` CSS on flattened elements, trims flattened line text/width to match baked truncation, keeps full text where v1 does not apply, and adds approximate `html.text_overflow` parity when computed `text-overflow` is `ellipsis`.

**CSS vertical-align v1:** non-inherited `vertical-align` (initial `baseline`) accepts keywords `baseline`, `middle`, `top`, `bottom`, `text-top`, `text-bottom`, `sub`, `super`, plus a single signed `px`/`em`/`rem`/`%` offset or `calc()`/`min()`/`max()`/`clamp()` expression; percentages resolve during layout against the element's own computed line-height in pixels, and negative offsets are allowed. Empty/malformed/multiple-token/unitless non-zero values emit `html_invalid_value`; unknown keywords (including CSS-wide `inherit`/`initial`/`unset`), unsupported units, and non-math functions emit `html_unsupported_value`; both fall back to the previous declaration or `baseline`. Offsets accumulate across inline ancestors and the nearest non-baseline keyword wins. Inline layout applies deterministic constants (`sub` +0.2em down, `super` -0.4em up, `middle` midpoint at baseline + 0.25em of parent font size, `text-top`/`text-bottom` at 0.8em/0.2em parent content-area edges, `top`/`bottom` at expanded line edges ignoring offsets) and expands line boxes so shifted text, inline fragments, decorators/shadows, and inline-block margin boxes stay together. It composes with `line-height`, wrapping, `<br>`, `text-indent`, `text-align` (including justify), white-space modes, text decorations/shadows, nested inline runs, forced states, and inline-block/flex/grid intrinsic sizing; default/unset/`baseline` output stays pixel-identical. Limits: no table-cell alignment, writing modes, or RTL alignment; intrinsic-height estimates use one expanded line per text factor rather than full multi-child inline-flow simulation. Materialized HTML nodes bake shifted placement and expanded line boxes but native nodes carry no vertical-align semantics, so any element with non-baseline computed `vertical-align` emits `html_materialized_vertical_align_unsupported` (render the HTML node statically for exact painting); HTML frame semantic export adds approximate `html.vertical_align` parity.

**CSS visibility v1:** inherited `visibility` (initial `visible`) accepts `visible` and `hidden` case-insensitively. Empty, malformed, multiple-token, and non-identifier values emit `html_invalid_value`; `collapse` and CSS-wide keywords (`inherit`/`initial`/`unset`) emit `html_unsupported_value`; both fall back to the previous declaration or inherited/initial value, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. `visibility: hidden` boxes keep identical layout geometry (content, padding, border, margin, and line-box positions stay the same as `visible`) but skip painting their own background, gradient, borders, outer/inset shadows, outline, text, text decorations, and text shadows. `visibility: visible` on a descendant overrides inherited `hidden` and paints at its laid-out position; nested overrides work in both directions, and descendants inheriting `hidden` stay unpainted. Hidden boxes still apply their opacity group and transform to visible descendants and preserve paint order; unlike `display: none`, layout space is kept. Materialized HTML nodes create hidden element groups but skip hidden own backgrounds, borders, outlines, and hidden text nodes, while visible descendants materialize at their laid-out positions; hidden own background-image/box-shadow and hidden text-shadow materialization warnings are suppressed. HTML frame semantic export emits computed `visibility: visible`/`hidden` on every flattened element and text line (including visible descendant overrides) and adds no approximate visibility parity feature. Limits: `collapse` is unsupported; there is no table-collapse or grouped visibility animation.

**CSS z-index v1:** non-inherited `z-index` (initial `auto`) accepts case-insensitive `auto` or a signed decimal integer within the `i32` range. Floats, exponents, percentages, units, malformed or multiple-token values, and out-of-range integers emit `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) and functions emit `html_unsupported_value`; both fall back to the previous declaration or initial `auto`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. `z-index` never changes layout geometry; absent `z-index` or all `auto` stays pixel-identical. `auto` creates no stacking context and keeps legacy paint order. An integer applies to positioned boxes (`relative`/`absolute`/`fixed`) and direct flex/grid items, creates a stacking context whose subtree paints atomically, and orders participating boxes at the nearest stacking context: negative values ascending below flow content, then flow content, then zero/positive ascending above flow, with ties keeping document/paint order. Unpositioned non-flex/grid boxes with an integer value are a paint-order no-op (the computed value is still exposed and emitted semantically). Existing opacity `< 1` paint groups act as local ordering boundaries; a participating opacity box still orders as a whole at its parent context, while its descendants stay inside its group. Materialization deterministically reorders direct child element groups by the same negative/flow/non-negative key with stable ties; native scene nodes carry no z-index semantics and nested participant descendants are not hoisted out of their parent group, so render statically for full nested-context ordering. HTML frame semantic export emits computed `z-index` declarations for integer elements and omits `auto`, without adding a z-index parity feature. Limits: no table cells/columns; no `isolation`, `will-change`, or extra stacking contexts from transform, filter, contain, or other properties beyond the existing opacity paint-group boundary; no nested hoisting in materialized native nodes.

**CSS grid-auto-flow v1:** non-inherited `grid-auto-flow` (initial `row`, computed `GridAutoFlow::Row`/`Column`/`RowDense`/`ColumnDense`, exposed as `ComputedStyle::grid_auto_flow`; serde names are kebab-case `row`/`column`/`row-dense`/`column-dense`, while `as_str` returns the CSS keyword sequence). Case-insensitive one- or two-keyword values in any order accept `row`, `column`, and `dense`; a lone `dense` means `row dense`. Empty, malformed, non-keyword, duplicate-direction, duplicate-dense, and more-than-two-keyword values emit `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and unknown identifiers emit `html_unsupported_value`; both fall back to the previous declaration or initial `row`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. Row flow takes columns from `grid-template-columns` (one `auto` column when empty) and grows implicit rows; column flow is symmetric with rows from `grid-template-rows` (one `auto` row when empty) and implicit columns, with fixed/percent/fr/auto track sizing, gaps, spans, intrinsic auto sizing, and nested grids/flex; implicit tracks use the cyclic `grid-auto-rows`/`grid-auto-columns` patterns (initial `auto`). Auto-placement uses order-modified document order: both-definite items are placed first and an overlap emits `html_layout_fallback` `"explicit grid placement overlaps; the item is auto-placed"` and falls back to auto-placement; partially definite items follow, respecting the definite axis (a definite-row no-fit emits `html_layout_fallback` `"grid placement does not fit the definite row; the item is auto-placed"` in row flow; a definite-column no-fit emits `"grid placement does not fit the definite column; the item is auto-placed"` in column flow); fully automatic items are placed last. Sparse packing advances a monotonic row-major or column-major cursor without revisiting holes; dense packing resets the cursor to the start for each item and fills the earliest available slot/hole. Deterministic limits: `MAX_GRID_TRACKS` = 10,000 tracks per axis; oversized templates or implicit growth clamp with `html_layout_fallback` `"grid has N columns; limiting to 10000"` or `"grid has N rows; limiting to 10000"`, and placement beyond 10,000 rows/columns aborts with `html_layout_fallback` `"grid auto-placement aborted after 10000 rows"` or `"grid auto-placement aborted after 10000 columns"` (remaining items are skipped). Default row-sparse output stays pixel-identical. Limits: subgrid and other grid auto-flow features beyond this subset are not modeled.

**CSS grid-auto-rows/grid-auto-columns v1:** non-inherited `grid-auto-rows` and `grid-auto-columns` (initial `auto`, exposed as cyclic `Vec<TrackSize>` patterns in `ComputedStyle::grid_auto_rows`/`grid_auto_columns`; missing serialized fields default to a single `auto`, and an empty legacy pattern behaves as `auto`). Each value is one or more whitespace-separated track sizes: case-insensitive `auto`, `min-content`, and `max-content` (all map to `TrackSize::Auto`), non-negative `fr` values (`0fr`, `0.5fr`, `2fr`), fixed `px`/`em`/`rem`/`%` dimensions or unitless `0`, and `calc()`/`min()`/`max()`/`clamp()` expressions using the same math subset as `grid-template-columns`/`grid-template-rows`. Empty, whitespace-only, comma-separated/multiple-token groups, `none`, `repeat()`, `minmax()`, unknown identifiers, and CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`, matching grid-template track parsing) report `html_invalid_value` (`"expected a track size"` or `"expected one track size"`); negative `fr` reports `html_invalid_value` (`"fr values must not be negative"`); a pattern longer than 10,000 entries reports `html_invalid_value` (`"accepts at most 10000 track sizes"`). Non-length dimensions/units (such as `10vw`) and unitless non-zero numbers report `html_unsupported_value` (`"unsupported track size"`), and unsupported units/functions inside math expressions report `html_unsupported_value` following the calc diagnostics. All errors fall back to the previous declaration or initial `auto`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. Layout keeps explicit template track sizes and uses a pattern entry for each implicit track in the auto-flow direction: the first track after the explicit template (zero-based implicit index 0) uses pattern entry 0, and subsequent implicit tracks cycle `pattern[implicit_index % len]`. Row flow grows implicit rows using `grid-auto-rows`; column flow grows implicit columns using `grid-auto-columns`. An empty fixed-axis template uses pattern entry 0 for its single track (row flow with empty `grid-template-columns` uses `grid-auto-columns[0]` for its single column; column flow with empty `grid-template-rows` uses `grid-auto-rows[0]` for its single row); extra pattern entries do not create fixed-axis tracks, and definite placements on the fixed axis clamp/fall back using existing grid placement behavior. Empty templates in the growing axis start their cyclic pattern at entry 0 (row flow with empty `grid-template-rows` cycles `grid-auto-rows` across all rows; column flow with empty `grid-template-columns` cycles `grid-auto-columns`). Fixed tracks resolve columns against container content width and rows against definite/available height like template tracks (negative fixed sizes clamp to 0); `fr` tracks share free definite space across all explicit plus implicit fr tracks on the axis; `auto` tracks use existing intrinsic sizing (single-span item content/margins/padding/border and multi-span deficit distribution across spanned auto tracks including gaps). Placement, order-modified sequencing, dense/sparse packing, spans, gaps, nested grids/flex, float/clear ignoring, out-of-flow children, and CPU/GPU parity follow the existing grid implementation; `grid-auto-*` is a layout no-op outside grid containers (the computed value is still exposed). Grid content alignment is documented in the CSS grid content alignment v1 note below. Materialized nodes and HTML frame semantic export use the resulting flattened layout positions/sizes and order-modified sequence with no new grid warning or grid parity feature; semantic export does not emit `grid-template-*`, `grid-auto-flow`, `grid-auto-rows`, or `grid-auto-columns` CSS. Limits: 10,000 pattern entries per property at parse time and `MAX_GRID_TRACKS` = 10,000 tracks per axis during layout with the existing `html_layout_fallback` clamp/abort diagnostics; subgrid, `repeat()`/`minmax()` in auto-track patterns, and non-grid use are not modeled.

**CSS grid content alignment v1:** non-inherited `justify-content` and `align-content` (initial `flex-start`; parser extended consistently for flex and grid; exposed as `ComputedStyle::justify_content`/`align_content`). `justify-content` accepts case-insensitive single keywords `normal`/`flex-start`/`start`/`left` (computed `JustifyContent::FlexStart`), `flex-end`/`end`/`right` (`FlexEnd`), `center`, `space-between`, `space-around`, `space-evenly`, and `stretch` (`JustifyContent::Stretch`); `align-content` accepts `normal`/`flex-start`/`start` (`AlignContent::FlexStart`), `flex-end`/`end` (`FlexEnd`), `center`, `space-between`, `space-around`, `space-evenly` (`AlignContent::SpaceEvenly`), and `stretch`. Empty, multi-token, comma, non-keyword, length, function, and `calc()` values emit `html_invalid_value` (`"expected a justify-content keyword"`/`"expected an align-content keyword"`); single unknown keywords and CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit `html_unsupported_value` (`"justify-content: {value}"`/`"align-content: {value}"`); both fall back to the previous declaration or initial `flex-start`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. Flex keeps its behavior: `JustifyContent::Stretch` behaves as start, `align-content: space-evenly` distributes extra multi-line cross free space equally around and between lines, and single-line flex ignores `align-content`. Grid layout aligns column tracks inside the content box for `justify-content` and row tracks for `align-content` using leftover space = content box size - used track sizes - base gaps (base `row-gap`/`column-gap` values are never changed): `start`/`normal`/`stretch` for `justify-content` leave tracks at the start (no auto-column stretching), `end` at the end, `center` centered, `space-between` (more than one track) equal between-track spacing, `space-around` equal between-track spacing with half-size outer margins, and `space-evenly` equal outer and between-track spacing; negative or non-finite leftover space clamps to zero, so overflowing grids fall back to start for every keyword, matching flex. Column alignment applies across all `grid-auto-flow` modes, explicit and implicit tracks, fixed/percent/fr/auto tracks, spans, nested grids, and order-modified placement; added alignment spacing is included in spanned cell sizes used for intrinsic hints. `align-content` is a no-op for auto content height without a positive `min-height` clamp; it aligns explicit and implicit rows when the content height is definite (explicit `height`, definite percentage/math height, parent cell/box size hint) or extended by `min-height`. `align-content: stretch` distributes free block space equally across `auto` row tracks before alignment; with no `auto` row track it falls back to start. Percentage/fr row sizing still resolves only against definite available height (`min-height` does not make them definite). The container background/border/content box is never shifted and default output stays pixel-identical; alignment is a layout no-op outside flex/grid containers (computed values are still exposed). Forced states, materialization, semantic HTML frame export flattened transforms/order, and CPU/GPU parity use the resulting positions/sizes with no new grid warning or grid parity feature; semantic export emits no `justify-content`/`align-content` CSS. Limits: auto-column stretching for `justify-content: stretch` is not modeled.

**CSS `place-content` shorthand v1:** supported shorthand that expands to non-inherited `align-content` (first keyword) and `justify-content` (optional second keyword) without adding a computed style field (`is_supported_property("place-content")` is true; `PropertyId::from_name("place-content")` is none). Accepts one or two case-insensitive whitespace-separated keywords: one keyword must be valid for both longhands and sets both to the same computed value (`normal`, `flex-start`, `start`, `flex-end`, `end`, `center`, `space-between`, `space-around`, `space-evenly`, `stretch`; `normal` maps to `FlexStart` on both, matching the longhand parsers). Two keywords set `align-content` then `justify-content`: `align-content` accepts `normal`/`flex-start`/`start`/`flex-end`/`end`/`center`/`space-between`/`space-around`/`space-evenly`/`stretch` (no `left`/`right`), while `justify-content` also accepts `left`/`right`. Empty values (including empty custom-property fallbacks) and more than two keywords emit `html_invalid_value` (`"expected one or two keywords"`); non-keyword tokens, comma-separated or multi-token groups emit `html_invalid_value` (`"expected a place-content keyword"`); unsupported single keywords (including single `left`/`right`) and CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit `html_unsupported_value` (`"place-content: {value}"`). Failed shorthands apply neither longhand, emit one shorthand diagnostic, and fall back to the previous declarations or initial `flex-start`; supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, inline styles, and forced states use the existing cascade, including shorthand-versus-longhand order. Layout behavior is exactly the existing grid and multi-line flex content alignment (grid stretch/`space-*`/definite or auto height/column flow, flex wrap/`space-*`/single-line ignoring `align-content`); non-flex/non-grid containers parse and expose computed values but ignore layout, and default output stays pixel-identical. Forced states, materialization, semantic HTML frame export flattened transforms, and CPU/GPU parity follow the resulting positions with no new warning or parity feature; semantic export emits no `place-content`/`justify-content`/`align-content` CSS. Limits: no CSS-wide keyword support, no safe/unsafe/baseline content keywords, and auto-column stretching for `justify-content: stretch` remains unmodeled.

**CSS grid item alignment v1:** non-inherited `justify-items` (initial `stretch`; `ComputedStyle::justify_items`, `JustifyItems::{Stretch, FlexStart, FlexEnd, Center}`) and `justify-self` (initial `auto`; `ComputedStyle::justify_self`, `JustifySelf::{Auto, Stretch, FlexStart, FlexEnd, Center}`); existing `align-items`/`align-self` (initial `stretch`/`auto`) gain case-insensitive `normal` (mapped to `Stretch`) and apply to grid items as well as flex (flex behavior unchanged). `justify-items` accepts case-insensitive single keywords `normal`/`stretch`/`flex-start`/`start`/`left`/`flex-end`/`end`/`right`/`center`; `justify-self` also accepts `auto`; `align-items`/`align-self` accept `normal`/`stretch`/`flex-start`/`start`/`flex-end`/`end`/`center` (`left`/`right` are rejected). `place-items` and `place-self` shorthands accept one or two whitespace-separated keywords: first is the align value (`align-items`/`align-self`), second is the justify value (`justify-items`/`justify-self`); one keyword sets both to the same value (a single `left`/`right` is rejected by the align component parser). Empty longhand, multi-token longhand, comma, non-keyword, length, function, and `calc()` values emit `html_invalid_value` (`"expected a justify-items keyword"`/`"expected a justify-self keyword"`/`"expected an align-items keyword"`/`"expected an align-self keyword"`; empty or more than two shorthand keywords emit `"expected one or two keywords"`); single unknown keywords and CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit `html_unsupported_value` (`"{property}: {value}"`); all errors fall back to the previous declaration(s) or initial values, shorthand errors apply neither longhand and emit one diagnostic for the shorthand, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, inline styles, and forced states use the existing cascade; missing serialized `justify_items`/`justify_self` fields default to initial values. Grid layout aligns direct in-flow items on both axes: inline uses `justify-self` unless `auto`, then container `justify-items`; block uses `align-self` unless `auto`, then container `align-items`. `stretch` (default/`normal`) keeps the existing stretch-to-cell behavior when the corresponding size is auto (pixel-identical default output) and leaves a definite size (including `%`/`calc()`) unmodified at the cell start; `flex-start`/`start` (and `left` for justify-*) starts the margin box at the cell start without stretching — auto inline width uses fit-content `max(min-content, min(max-content, available content width))` clamped by min/max width (so text wraps at the fit-content width) and auto block height uses content height; `flex-end`/`end` (`right` for justify-*) flushes the margin box to the cell end; `center` centers the margin box; margins, padding, and borders are included in margin-box placement and relative/absolute descendants and static positions shift with the aligned subtree. Spanned items use the full spanned track sum plus gaps and content-alignment spacing; explicit/implicit tracks, all auto-flow/order/dense modes, nested grids/flex, forced states, materialization, semantic HTML frame export transforms, and CPU/GPU parity use the resulting geometry with no new grid diagnostics or parity feature, and semantic export emits no item alignment CSS. Non-grid containers and out-of-flow children ignore item alignment (computed values still exposed). Alignment applies after intrinsic auto-track sizing; auto rows still size from the item's intrinsic content height at container content width (a non-stretch item that wraps narrower inside a fixed column may not expand an auto row), and auto-width non-stretch hints resolve percentages against the cell width. Limits: baseline/`first baseline`/`last baseline`, `self-start`/`self-end`, safe/unsafe and `space-*` item keywords, full grid auto-margin resolution (inline auto margins keep existing layout distribution with border width omitted; block auto margins are not resolved), grid row stretching with auto container height, subgrid, and auto-column stretching for `justify-content: stretch` are not modeled.
**CSS grid-template-areas and grid-area v1:** non-inherited `grid-template-areas` (initial `none`, exposed as `ComputedStyle::grid_template_areas: GridTemplateAreas`; `areas` maps case-sensitive names to zero-based `GridArea { row_start, column_start, row_end, column_end }` rectangles with exclusive end tracks; missing serialized `grid_template_areas`/`areas` default to empty `none`). Accepts case-insensitive `none` or one or more whitespace-separated quoted row strings. Each row string tokenizes cells with longest-match ident/dots/whitespace/trash rules: runs of ASCII letters/digits/`-`/`_`/non-ASCII are named cells, one or more `.` are one null cell, ASCII whitespace is ignored, and other characters are invalid trash tokens. In v1 each named cell must be a valid CSS identifier (letters/`_`/non-ASCII start, or `-` followed by `-`/ident start, then letters/digits/`-`/`_`/non-ASCII), so template names such as `1st` are rejected (`html_invalid_value` `grid-template-areas cell "1st" is not a valid CSS identifier`) and escaped template cell names are not supported. Rows must contain at least one cell, all rows must have the same cell count, and every area's named cells must form one filled contiguous rectangle across rows and columns. Empty/malformed values, non-string tokens, adjacent unseparated strings (e.g. `"a""b"`), invalid cells (one-based row message `grid-template-areas row {n} contains an invalid cell token`), empty rows (`grid-template-areas rows must contain at least one cell`), ragged rows (`grid-template-areas rows must have the same number of cells`), and disconnected/L-shaped/holed areas (`grid-template-areas area "{name}" is not a single filled rectangle`) emit `html_invalid_value`; syntax errors emit `expected none or one or more quoted strings`. CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`, alone or as value tokens) and functions emit `html_unsupported_value` (`"{property}: {value} CSS-wide keyword is outside the supported subset"`, `"{property}: {name}() is outside the supported subset"`). All errors fall back to the previous declaration or initial `none`; supported values never emit `html_unsupported_property`. Limits: at most 1,000 rows (`grid-template-areas accepts at most 1000 rows`), 1,000 columns (`grid-template-areas accepts at most 1000 columns`), 1,000 distinct named areas (`grid-template-areas accepts at most 1000 named areas`), and 128 Unicode scalar values per area name (`grid-template-areas area names must be at most 128 characters`). `grid-area` is a supported shorthand (`is_supported_property("grid-area")` is true; `PropertyId::from_name("grid-area")` is none) expanding to `grid-row-start`, `grid-column-start`, `grid-row-end`, and `grid-column-end` without a computed style field. Each side is a `<grid-line>` (`auto`, positive one-based `<line>`, `span <count>` with `count >= 1`, or a case-sensitive `<custom-ident>` area name stored as `GridPlacement::NamedArea(String)`), with one to four `/`-separated sides. Omitted sides follow CSS: column-start omitted becomes row-start when row-start is a custom-ident else `auto`; row-end omitted becomes row-start when row-start is a custom-ident else `auto`; column-end omitted becomes column-start when column-start is a custom-ident else `auto`. A single named area sets all four longhands to that name, while a single non-ident value sets only row-start and leaves the others `auto`. Existing `grid-row`/`grid-column` shorthands also accept custom-ident area names, and their omitted end copies a custom-ident start instead of defaulting to `auto`. Empty sides or more than four sides emit `html_invalid_value` (`expected one to four grid lines separated by /`); placement errors use `grid lines are one-based` (zero), `supported grid placements are auto, <line>, span <count> and <custom-ident>` (non-integer values, functions, stray `span`), and `expected a grid placement` (malformed multi-token or invalid `span` forms), while negative lines emit `html_unsupported_value` (`negative grid lines are not supported`) and CSS-wide keywords emit `html_unsupported_value` (`"{property}: {value} CSS-wide keyword is outside the supported subset"`). Any shorthand error applies none of the four longhands, emits one diagnostic for `grid-area`, and falls back to previous declarations or initial `auto`; supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, inline styles, and forced states use the existing cascade. Template areas define explicit tracks up to `max(area_rows, grid-template-rows.len())` rows and `max(area_columns, grid-template-columns.len())` columns (subject to the existing 10,000-track clamp/abort diagnostics); area-only explicit tracks beyond the template track list take sizes from cyclic `grid-auto-rows`/`grid-auto-columns` starting at pattern index 0 for the first area-only track, and later implicit tracks continue that pattern. Named placement resolves a start `NamedArea` to the area's start track and an end `NamedArea` to the area's exclusive end track: named start with auto end spans 1 track; named start with `span N` spans N tracks; named start with named end (same or different area) spans from the start area's start through the end area's end (minimum 1 track); named start with numeric end spans from the named area's start to that line (minimum 1 track); numeric start with named end spans from the numeric start to the named area's end (minimum 1 track); span start with named end keeps its span; auto start with a named end falls back to auto placement with span 1; unknown or differently cased area names behave as auto placement with span 1 and emit no diagnostic. Named areas compose with row/column/dense/sparse `grid-auto-flow`, order-modified sequencing, spans, gaps, implicit tracks, track sizing/clamping, intrinsic auto sizing, content alignment, `justify-items`/`justify-self`/`place-*` alignment, nested grids/flex, forced states, materialization, semantic HTML frame export flattened positions, and CPU/GPU parity. Explicit named-area overlaps keep `html_layout_fallback` `"explicit grid placement overlaps; the item is auto-placed"`. Non-grid containers parse and expose computed values but ignore `grid-template-areas`/`grid-area` in layout, and default/`none` output stays pixel-identical. Semantic export emits no `grid-template-areas`/`grid-area`/grid placement CSS and no new grid parity feature. Limits: no `grid-template`/`grid` shorthands, named grid lines, implicit `foo-start`/`foo-end` line names, `span <name>`, `<integer> && <custom-ident>`, negative lines, escaped template cell names, or subgrid; template names spelling CSS-wide keywords, `auto`, or `span` cannot be referenced because placement keywords take precedence.

**CSS order v1:** non-inherited `order` (initial `0`) accepts a single signed decimal integer within the `i32` range (`0`, `-1`, `+2`; `-2147483648..=2147483647`). Empty, malformed, floating-point, exponent, unit, percentage, multiple-token, and out-of-range values emit `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and unknown identifiers emit `html_unsupported_value`; both fall back to the previous declaration or initial `0`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade, and the value is exposed as `ComputedStyle::order`. `order` applies only to in-flow direct children of normal-flow `display: flex` and `display: grid` containers; unpositioned non-flex/grid boxes and out-of-flow (`position: absolute`/`fixed`) children ignore it, and absent `order`/explicit `order: 0` output stays pixel-identical. Flex layout stably sorts items by `(order, DOM index)` before `flex-direction` reversal (so `row-reverse`/`column-reverse` reverse the order-modified sequence), and positions, wrapping (`flex-wrap`), `justify-content`/`align-items`/`align-content`, gap, intrinsic sizing, paint order, and materialization all use that order-modified sequence. Grid auto-placement uses the order-modified document order for every implemented `grid-auto-flow` flow and packing mode (`row`, `column`, `row dense`, `column dense`); explicitly placed items keep their grid area, and paint/materialization follow the order-modified sequence. `z-index` stacking precedence is unchanged (negative ascending below flow, then flow, then non-negative ascending), with equal stacking ties keeping deterministic order-modified sequence order. Nested flex/grid containers apply `order` independently to their own direct children. Appended and forced-state rendering lay out and paint in the order-modified sequence. Materialized HTML scene nodes reorder direct child element groups of flex/grid containers by the same order-modified sequence (nested containers keep their own child groups; z-index buckets still take precedence), matching the rendered layout without an extra materialization warning or order parity feature. HTML frame semantic export emits computed non-zero `order` CSS on flattened elements and omits `0`, traversing children in order-modified sequence, without adding an order parity feature. Limits: direct in-flow flex/grid children only; subgrid is outside v1.

**CSS float and clear v1:** non-inherited `float` (initial `none`) accepts case-insensitive `none`/`left`/`right`; non-inherited `clear` (initial `none`) accepts `none`/`left`/`right`/`both`. Empty, malformed, and multiple-token non-keyword values emit `html_invalid_value`; two-keyword values, CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and unknown keywords (including `inline-start`/`inline-end`) emit `html_unsupported_value`; both fall back to the previous declaration or initial value, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. Layout v1 applies floats only to block-level, non-table, non-replaced boxes with computed `display: block` inside normal block formatting contexts of `display: block` containers: floats are taken out of flow; auto width uses deterministic shrink-to-fit `min(max-content, available width)` bounded below by min-content and clamped by min/max width (definite widths, margins, borders, and padding use normal box sizing); the margin box is positioned inside the containing block content box against the left or right content edge at the current block position; same-side floats stack side by side after active same-side floats while they fit, otherwise drop below the bottom edge of the tallest overlapping previous float; left and right floats may coexist without overlap when they fit. Floats do not expand the containing block's auto height. Floats declared in a nested block are scoped to that block's layout flow (they affect lines and clear within it, not following siblings outside it), while ancestor floats remain active for descendant block flows; floats inside a floated box are laid out in an isolated float context. Following in-flow inline line boxes in the same container are narrowed and shifted to avoid active floats overlapping their vertical band, advancing below the float when no horizontal space remains; `<br>` starts another float-avoiding line. `clear: left`/`right`/`both` moves in-flow block-level boxes (and floats with `clear`) below the bottom edge of matching active preceding floats in the same context; `clear` only affects supported block-level boxes in the same block formatting context. `float`/`clear` in flex/grid items or containers, inline formatting contexts, out-of-flow (`position: absolute`/`fixed`) boxes, and table/replaced elements (`table`/`thead`/`tbody`/`tfoot`/`tr`/`td`/`th`/`caption`/`colgroup`/`col`, `img`, `input`, `button`, `select`, `textarea`, `canvas`, `video`, `audio`, `iframe`, `svg`, `embed`, `object`, `picture`) are ignored, keep normal flow (block-level `clear` is ignored), and emit `html_layout_fallback` diagnostics naming the property and reason. Deterministic limits: 64 floats per layout flow, 256 active floats across nested flows, 1,000,000 px maximum outer width or height, 128 placement attempts per float; over-limit or non-finite floats emit `html_layout_fallback` and are laid out in normal flow. Appended and forced-state rendering paint floated boxes at their laid-out positions and float-avoiding lines in their narrowed boxes; materialized HTML nodes use the computed layout boxes for element groups, backgrounds, borders, and text lines (no float/clear materialization warning). HTML frame semantic export emits computed non-default `float`/`clear` CSS on flattened elements and adds approximate `html.float`/`html.clear` parity. Limits: browser float/clear interactions beyond this subset (inline formatting contexts, flex/grid, nested formatting contexts, BFC height expansion, margin collapsing, `inline-start`/`inline-end`, two-keyword values) are not modeled.

**CSS list-style and list markers v1:** inherited `list-style-type` (initial `disc`) accepts case-insensitive `none`/`disc`/`circle`/`square`/`decimal`/`decimal-leading-zero`/`lower-alpha`/`upper-alpha`/`lower-latin`/`upper-latin`/`lower-roman`/`upper-roman` (Latin aliases normalize to alpha) and inherited `list-style-position` (initial `outside`) accepts `inside`/`outside`; the inherited-longhand `list-style` shorthand accepts up to three whitespace-separated components and resets omitted components to their initials. Empty, malformed, and multiple-token non-keyword values emit `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, unknown keywords emit `html_unsupported_value`; duplicate/conflicting shorthand components emit `html_invalid_value`; all fall back to the previous declaration or initial value, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()`, and forced states use the existing cascade. UA defaults give `ul` `disc`/`circle`/`square` by nested `ul` depth and `ol` `decimal`, overridden by author cascade. Layout v1 generates markers only for `li` with computed `display: block` that are direct children of a normal block container (`display: block`) and supports at most 32 nested list-container levels, 10,000 direct items per parent, and `|counter| <= 1,000,000`; each parent has a deterministic counter starting at 1, `ol start` sets it, `li value` applies only to direct `ol` children, and `ol reversed` warns `html_layout_fallback` and numbers forward. Non-integer or out-of-range attributes, out-of-flow `li`, non-block `li`, flex/grid containers, and table/replaced-element contexts warn `html_layout_fallback` and skip the affected marker; `display: none` items are skipped from markers/values/counters but still count toward the item limit. Marker text is U+2022/U+25E6/U+25AA for `disc`/`circle`/`square`, `"{n}."` for decimal/leading-zero (`"{:02}."`, negative `"-{:02}."`), alphabetical (`a..z`, `aa..`; positive only or decimal fallback), and Roman (`1..=3999`, otherwise decimal fallback); `none` emits no marker. Outside markers place their right edge at `principal_left - 0.5*font_size` (`principal_left` is the `li` border-box left) with the baseline aligned to the first text descendant baseline or `content_y + ascent`, and do not change layout geometry; inside markers are prepended as a marker piece that affects wrapping and propagates into the first eligible block child (without nested list containers) or a standalone marker line when no inline run exists. Marker text uses the `li` computed text style (font family/size/weight/style, color, line height, letter/word spacing) with left alignment and zero text indent. Appended and forced-state rendering paint markers with that style, color, opacity, clipping, and visibility; materialization emits non-empty markers as `{group_id}:marker` text nodes with fixed text boxes and computed position/style; HTML frame semantic export emits computed non-default `list-style-type`/`list-style-position` CSS on flattened elements and separate absolutely positioned `<div data-part="html-marker" data-source-tag="marker" data-list-style-position="inside|outside" data-parent-ninocut-id="..." data-dom-path="..." style="...">` text elements (including `visibility:hidden` for hidden markers) and adds approximate `html.list_style`/`html.text` parity. Default/`none` output and non-list documents stay pixel-identical. Limits: browser `::marker` typography, reversed lists, custom counter styles, and broader counters/formatting contexts are not modeled.

**CSS borders v1:** `border`, `border-top/right/bottom/left`,
`border-width/style/color` shorthands and all per-side longhands are
supported with `solid`, `dashed`, `dotted`, `none`, and `hidden`
(`hidden` behaves as `none`; borders are not inherited; initial width is
`medium` = 3px, initial style `none`, initial color `currentColor`).
Unsupported styles `double`, `groove`, `ridge`, `inset`, and `outset`
emit `html_unsupported_value`; invalid/negative widths emit
`html_invalid_value` and fall back. Differing per-side widths, styles, and
colors are painted and included in layout/`box-sizing`. Geometry: top and
bottom bands span the full border-box width (they own the rectangular
corners), left and right bands span between them. Pattern phase starts at
each side's start edge: dashed uses dash = 3w, gap = w (period 4w); dotted
uses square dots w x w with gap = w (period 2w); the last segment is clipped
to the side length. At most 256 segments are emitted per side; longer
dashed/dotted sides scale their period to side_length/256 while preserving
the duty ratio and emit `html_border`. Uniform solid borders (including
uniform `border-radius`) paint as an exact inside stroke. Dashed/dotted or
per-side borders with `border-radius > 0` clip the straight side bands and
patterns to the rounded outer rectangle (patterns do not follow the corner
arc; inner corner radii are not rounded) and emit `html_border`. Borders
apply to appended rendering, forced states, materialization, and HTML frame
semantic export (per-side `border-*` CSS with approximate `html.border` and
`html.border_pattern` parity).

**CSS outline v1:** non-inherited longhands `outline-color`,
`outline-style`, `outline-width`, `outline-offset` and the `outline`
shorthand (color/style/width in any order; omitted longhands reset to initial:
width `medium` = 3px, style `none`, color `currentColor` resolved against
the element's final cascaded `color`; `outline-offset` is not part of the
shorthand and keeps its value). `outline-style` supports `none`, `solid`,
`dashed`, `dotted`, and `hidden` (behaves as `none`); `auto` and
`double`/`groove`/`ridge`/`inset`/`outset` emit
`html_unsupported_value`; `outline-color: invert` emits
`html_unsupported_value` and falls back (initial is `currentColor`);
widths accept `thin` = 1px, `medium` = 3px, `thick` = 5px and
non-negative `px`/`em`/`rem`/absolute `calc()` lengths; offsets accept
negative `px`/`em`/`rem`/absolute `calc()` lengths (no percentages).
Negative widths, percentages, duplicates, and malformed values emit
`html_invalid_value` and fall back. Outlines never affect layout,
box-sizing, or layout bounds. They paint last above the element's borders,
backgrounds, inset shadows, text, and descendants (inside the element's
opacity group), clipped to the HTML node viewport. Geometry: the band lies
outside the border box expanded by `outline-offset` and is `outline-width`
thick (`outer = border box expanded by offset + width`, `inner = border box
expanded by offset`); negative offsets inset the band, and non-positive outer
dimensions paint nothing. Solid outlines use an exact inside stroke (square
when border-radius is 0; otherwise a uniform circular outer radius
`clamp(max(top-left border-radius + offset, 0) + width, 0, half the outer min
side)`); dashed/dotted outlines reuse the border patterns (dash = 3w/gap = w,
square dots w x w/gap = w, same 256-segment cap/period scaling) with
`html_outline` for the cap and for clipping patterns to the rounded outer
rect when border-radius > 0 (patterns do not follow the corner arc). Outlines
apply to appended rendering, forced states, semantic export (`outline-color`,
`outline-style`, `outline-width`, `outline-offset` with approximate
`html.outline`/`html.outline_pattern` parity), and materialization (uniform
solid outlines become a native stroke rect `html:<id>:outline`; zero-radius
dashed/dotted outlines become `outline-<n>` fill rects; rounded dashed/dotted
outlines are skipped with `html_materialized_outline_unsupported`).

**CSS text-decoration v1:** non-inherited longhands
`text-decoration-line` (`none`, or one or more of `underline`, `overline`,
`line-through`; `none` cannot combine with other lines, duplicates are
invalid, `blink` emits `html_unsupported_value`), `text-decoration-color`
(initial `currentColor`, resolved against the element's final cascaded
`color`; explicit `currentColor` resolves the same way), `text-decoration-style`
(`solid` only; `dashed`/`dotted`/`double`/`wavy` emit
`html_unsupported_value` and fall back), `text-decoration-thickness`
(initial `auto` -> used thickness `max(1px, font-size / 16)`; non-negative
`px`/`em`/`rem`/percentage (of font size)/`calc()`; `from-font` emits
`html_unsupported_value`; negative values emit `html_invalid_value`), and
`text-underline-offset` (initial `auto` -> used offset
`max(1px, font-size / 16)`; signed `px`/`em`/`rem`/percentage (of font
size)/`calc()`, negative allowed), plus the `text-decoration` shorthand
(line/style/color/thickness tokens in any order; omitted longhands reset to
line `none`, style `solid`, color `currentColor`, thickness `auto`;
`text-underline-offset` is not part of the shorthand and keeps its value;
duplicates/invalid syntax emit `html_invalid_value`, unsupported tokens such
as `dashed`/`from-font`/`blink` emit `html_unsupported_value`, and a failed
declaration leaves prior values intact). None of these longhands inherit
computed values. Painting: an element's decoration propagates visually to
in-flow block/inline descendant text (including inline descendants), while its
own decoration applies to its own text; propagation stops at out-of-flow and
`inline-block`/flex/grid descendants. Active decorations paint
outermost-to-innermost, capped at 16 per text run (deeper decorations skipped
with `html_layout_fallback`). Each laid-out text line of affected text
content paints solid rectangles spanning the line's text width
(`line.rect.x`/`width`) and `thickness` tall: underline top = baseline +
underline-offset, overline top = line top (baseline - ascent), line-through
centered vertically in the line box; font baseline/ascent come from text
layout, color/alpha composite in linear light consistent with text, and
decorations clip to the HTML node viewport inside the element opacity group.
Decorations never affect layout, box sizing, or layout bounds; default
rendering with no decoration is pixel-identical. Applies to appended rendering,
forced states, HTML frame semantic export (emits `text-decoration-line`
unioned, `text-decoration-style`, `text-decoration-color`,
`text-decoration-thickness`, and `text-underline-offset` on each text line
with approximate `html.text_decoration` parity; multiple propagated
decorations flatten to the innermost style/color/thickness/offset), and
materialization (paints decoration rects as
`html:<id>:text-<line>-deco-<n>` native fill rects above the text node in the
element group; CPU/GPU parity, no warning).

**CSS inset box-shadow v1:** `box-shadow` accepts comma-separated shadow
lists with offsets `offset-x`/`offset-y` (negative allowed), optional
non-negative blur radius (negative blur emits `html_invalid_value` and falls
back), optional spread radius (negative allowed), optional color (defaults to
`currentColor`; `var()` and `currentColor` resolve through the cascade), and
the `inset` flag before or after the lengths/color. Inset shadows paint above
the background color/image and below borders and content, clipped to the
border box; opaque borders are painted afterwards and therefore cover the
shadow inside the border (browsers clip inset shadows to the padding edge, so
semi-transparent or absent borders can differ). The painted region is the
border box minus an inner hole: the hole is the border box inset by spread on
every side and shifted by `(offset-x, offset-y)`, so positive spread expands
the shadow inward, negative spread expands the hole (and can remove the shadow
entirely), and a positive x/y offset leaves shadow on the left/top edges.
Blur uses the same deterministic three-pass box blur as outer shadows
(`LayerEffect::Blur`, sigma = radius / 2, quantized to integer box passes),
clamped at 128 target pixels with `html_blur_clamped`; blurred inset shadows
blur a solid field extended by the kernel reach and apply the rounded border
box clip after blurring so the outer edge does not fade. Multiple shadows keep
CSS order (first shadow on top) and composite alpha in linear working space;
mixed lists split outer and inset painting phases independently. Rounded
corners use a uniform circular radius derived from the top-left
`border-radius` (clamped to half the smaller border-box side) for both the
outer clip and inner hole radius `max(0, radius - spread)`; elliptical or
non-uniform corner radii and exact inner corner curves are approximated and
emit `html_box_shadow_inset` once per element when any inset shadow paints
with a nonzero corner radius. Rectangular corners are exact apart from the
shared deterministic blur kernel. Each inset shadow adds one raster layer
(zero blur) or one clip group plus one blurred layer/effect (blur > 0); no
per-pixel geometry is generated and blur is capped at 128. Inset shadows
apply to appended HTML rendering and forced states; HTML frame semantic export
emits `inset` entries in source `box-shadow` order and reports approximate
`html.box_shadow_inset` parity (browsers use the padding edge, browser blur,
and browser rounded corners), and materialized HTML nodes do not paint
outer/inset box-shadow (they emit `html_materialized_box_shadow_unsupported`;
render the HTML node statically).

**Text stroke:** native text nodes do not render `material.stroke` or
`material.stroke_gradient`. Setting a stroke is accepted by the editor but
paints without it and emits deterministic `unsupported_stroke_on_text` on CPU
and GPU (fails `--strict-warnings`); build outlined lettering from path
contours with `stroke.width`/`stroke.color` if needed.

**CSS `calc()` v1 and math functions:** case-insensitive `calc()`, `min()`,
`max()`, and `clamp()` with nested math functions/parentheses, unary `+`/`-`,
binary `+`/`-`/`*`/`/` (standard precedence; binary `+`/`-` need whitespace around
them), decimal/exponent numbers, and operands `px`, `%`, `em`, `rem`, `vw`, `vh`
(plus unitless numbers where valid). `min()`/`max()` take one or more
comma-separated arguments and `clamp()` takes exactly three (minimum, value,
maximum); arguments must be all lengths or all numbers (mixing types is rejected). `vw`/`vh` use the HTML
node viewport, `em`/`rem` use computed font context; length+percentage results
defer to layout (`Dimension::Calc`). Collapsible math expressions (single
arguments, equal-slope or dominating arguments, linear `px`+`%` forms) collapse to
`Px`/`Percent`/`Calc`; remaining layout-dependent length expressions stay deferred as
`Dimension::Math` and evaluate deterministically against the layout base.
Supported properties: `width`, `height`,
`min-width`, `max-width`, `min-height`, `max-height`, `margin`/`padding`
longhands and shorthand, `top`/`right`/`bottom`/`left` longhands
and `inset` shorthand, `font-size`,
`line-height` (length/number), border-radius longhands/shorthand,
`gap`/`row-gap`/`column-gap`, `flex-basis` and the basis part of `flex`,
`translate()`/`translateX()`/`translateY()` lengths, border-width
longhands/shorthands (absolute units), `outline-width`/`outline-offset`
(absolute lengths; negative offsets allowed, negative widths rejected),
`letter-spacing`/`word-spacing`/`text-indent` (signed absolute lengths;
percentages rejected, including inside `calc()` and math functions),
`vertical-align` (signed lengths/percentages; percentage components resolve
against the element's own computed line-height during layout),
`text-decoration-thickness`/`text-underline-offset`
(resolved against font size at cascade; negative offsets allowed, negative
thickness rejected), `grid-template-columns`/`grid-template-rows` and `grid-auto-columns`/`grid-auto-rows` tracks,
`background-position`/`background-size`, and `font` shorthand
size/line-height. `inset` follows CSS one-to-four-value expansion to
`top`/`right`/`bottom`/`left` like margin/padding (1 value all sides,
2 vertical/horizontal, 3 top/horizontal/bottom, 4 top/right/bottom/left),
accepts `auto` and the same length/percentage/`calc()`/math values as the
longhands, and diagnoses/falls back on too many components, malformed or
unitless non-zero values, and CSS-wide keywords. `var()`
substitution happens before parsing, so cascade variables/fallbacks work inside
`calc()` and math functions. Values apply across layout/intrinsic
flex/grid/inline-block sizing,
rendering, forced states, materialization, and HTML frame semantic export;
definitely negative values are rejected and mixed values clamp where layout
clamps. Wrong argument counts/types, unsupported functions/units, malformed
expressions, division by zero, and non-finite/overflow results emit contextual
`html_invalid_value` or `html_unsupported_value` diagnostics
(selector/location/element) and fall back.
Limits: no `env()`, `attr()`, trig/advanced math, other units (`ch`, `ex`,
`vmin`, `vmax`, `cm`, `mm`, `in`, `pt`), plain `vw`/`vh` outside math
functions, or `calc()`/math functions in
colors/shadows/gradients/opacity/`flex-grow`/`flex-shrink`, nor properties
outside that list; line breaking still has no full UAX #14, CJK per-character,
or bidi rules. Nesting is bounded (64 calc/math-function/parenthesis levels, 64 leading unary
signs, 72 CSS component/block levels) with typed `html_malformed_css`/
`html_invalid_value` diagnostics and fallback for deeper input.
Selectors and `var()` are also bounded deterministically: each rule selector
prelude is limited to 4096 bytes, each complex selector to 64 compound parts
and 128 simple selectors; matching uses a 2048-step per-element/per-selector
iterative worklist budget. Over-limit selectors are skipped, and
matching-budget exhaustion treats the selector as
non-matching for that element, emitting `html_complexity_limit` with selector,
stylesheet/location and element where available. `var()` substitution is
capped at 16 levels, 16384 work steps, 4096 expanded components and 64 KiB
expanded payload per declaration; exceeding a cap emits
`html_complexity_limit` with selector, stylesheet/location and element where
available and falls back to the previous declaration or initial value
(undefined custom properties stay `html_undefined_custom_property`; malformed
`var()` syntax reports `html_invalid_value`). `:nth-child()` An+B arithmetic
is widened so extreme `i32` values cannot overflow or panic.

Unsupported/unpainted: `@media`, `@import`, `@font-face`, tables,
full browser float/clear layout beyond the float/clear v1 subset,
pseudo-elements, URL images, multiple background image layers (more
than one gradient; the shorthand supports one gradient plus the final color
layer only), `background-clip: text`, `background-origin: text`,
`double`/`groove`/`ridge`/`inset`/`outset` border styles,
`auto`/double-style outline styles and `outline-color: invert`, full bidi and
line-breaking rules. A background color outside the final shorthand layer is
invalid CSS and is diagnosed. Nested descendant transforms and inherited text
shadows are approximations.
Extracted CSS transitions and keyframes are not sampled by the renderer; HTML
nodes paint their static compiled state. `html` nodes are static compiled
layers (not full browsers); forced interaction states are the supported way to
change compiled state.


## Materialize and force interaction states

Turn every HTML box into an addressable native scene node (group + background
rect + border node(s) + outline node(s) + text nodes with `html:<id>` IDs).
Uniform solid borders materialize as one `html:<id>:border` rect with a native
inside stroke (including uniform border-radius); per-side/dashed/dotted
borders with zero radius materialize as `html:<id>:border-<n>` fill rects in
deterministic top, right, bottom, left order (same 256-segment cap). Rounded
per-side or dashed/dotted materialized borders are skipped with
`html_materialized_border_unsupported` (render the HTML node statically).
Outlines materialize after the element's children so they stay on top: a
uniform solid outline becomes one `html:<id>:outline` rect with a native
inside stroke (including the rounded outer outline radius when border-radius
is nonzero); a zero-radius dashed/dotted outline becomes
`html:<id>:outline-<n>` fill rects in deterministic top, right, bottom, left
order (same 256-segment cap); a rounded dashed/dotted outline is skipped with
`html_materialized_outline_unsupported` (render the HTML node statically).
Text decorations materialize as `html:<id>:text-<line>-deco-<n>` fill rects
above each text-line node in the element group (deterministic
underline/overline/line-through order; no warning). The background color
materializes as `html:<id>:bg` at the computed `background-clip` box
(rounded only for `border-box`, square for `padding-box`/`content-box`).
Gradients (with any background-position/size/repeat placement), text shadows,
and box shadows (outer and inset) are not painted by materialized scene nodes
and emit
`html_materialized_background_image_unsupported`,
`html_materialized_text_shadow_unsupported`, or
`html_materialized_box_shadow_unsupported` respectively; render the HTML node
statically for those paints.
Materialized text nodes cannot represent non-zero CSS `word-spacing` in
native `SceneTextStyle`; the spacing is omitted and emits
`html_materialized_word_spacing_unsupported`. Non-zero CSS `text-indent` on
the enclosing block container is baked into materialized text-line placement
and wrapping geometry, but native `SceneTextStyle` has no text-indent field, so
materialized text also emits `html_materialized_text_indent_unsupported`.
Justified lines keep their baked text-node placement and expanded line box,
but native `SceneTextStyle` has no per-line justification expansion, so any
line with justified collapsed-space expansion emits
`html_materialized_justify_unsupported`. Non-baseline CSS `vertical-align` is
baked into materialized text-line and element placement, but native scene
nodes carry no vertical-align semantics, so any element with a non-baseline
computed value emits `html_materialized_vertical_align_unsupported`. Single-line CSS `text-overflow: ellipsis` truncation is baked into materialized text nodes as the kept prefix plus U+2026 with a re-measured width and the same placement/style; native `SceneTextStyle` has no text-overflow field, so each truncated text run emits `html_materialized_text_overflow_unsupported`. Hidden CSS `visibility` element boxes still materialize their element group and any `visibility: visible` descendants at their laid-out positions, but skip their own background/border/outline nodes and hidden text nodes; hidden own background-image/box-shadow and hidden text-shadow warnings are suppressed. HTML frame semantic export emits computed `visibility` (`visible`/`hidden`, including descendant overrides) on every flattened element and text line without a visibility parity feature. Materialized HTML scene nodes reorder direct child element groups by CSS `z-index` (negative ascending, then flow, then zero/positive ascending, stable ties), but nested `z-index` participants inside non-stacking ancestors are not hoisted to their nearest stacking context in materialized native nodes; appended/static HTML rendering applies the full nearest-stacking-context order. Semantic export emits computed `z-index` declarations for integer elements and omits `auto`, without a z-index parity feature. Materialized HTML scene nodes also reorder direct child element groups of flex/grid containers by the order-modified `(order, DOM index)` sequence (nested containers independently; z-index buckets keep precedence), and semantic export emits computed non-zero `order` declarations (omitting `0`) while traversing children in the same order-modified sequence, without an order parity feature. Semantic export emits computed non-default `text-overflow` CSS on flattened elements, trims flattened line text/width to match baked truncation, keeps full text where v1 does not apply, and adds approximate `html.text_overflow` parity when computed `text-overflow` is `ellipsis`. Materialized float/clear boxes use the computed layout boxes (floated elements appear at their laid-out positions, cleared boxes at cleared positions, and float-avoiding text line boxes keep narrowed placement) without an extra materialization warning. Semantic export emits computed non-default `float`/`clear` CSS on flattened elements and adds approximate `html.float`/`html.clear` parity. List markers materialize as `{group_id}:marker` fixed-box text nodes when non-empty, without an extra materialization warning; semantic export emits computed non-default `list-style-type`/`list-style-position` CSS and separate absolutely positioned `div[data-part="html-marker"]` marker text elements (also for hidden visibility with `visibility:hidden`) and adds approximate `html.list_style`/`html.text` parity.
After materialization the `html`
node is a container: its own markup is ignored, and its node opacity/blend
compose the materialized child subtree as one isolated group, with each
materialized element group also flattening its own opacity/blend once:

```pwsh
ninocut project materialize-html --session-id <ID> --json
```

Force a deterministic interaction style without a mouse:

```pwsh
ninocut project state --session-id <ID> --node html-card --element card --state hover --json
ninocut project state --session-id <ID> --node html-card --element card --state hover --clear --json
ninocut project state --session-id <ID> --list --node html-card --json
```

Forced states affect static HTML rendering, capture, inspect, and
`project export-html`; they are not applied by `project materialize-html`.
Forcing a child state does not bubble to ancestors. States are `hover`,
`focus`, or `active`.

## Export the current frame as HTML

`project export-html` exports the complete frame at the requested playhead
through the real renderer pipeline (animations, decoded images/videos, HTML
states, fonts, timeline overlays, and the selected backend):

```pwsh
ninocut project export-html --session-id <ID> --frame 45 --fps 30 --backend cpu --output .\frame-045.html --json
```

`--frame` defaults to 0; `--fps` defaults to the project fps (30/1 for a bare
scene); `--backend` defaults to `auto`. Use this when an agent needs to read
the current frame's objects, styles, positions, and animation plan rather than
pixels. The response reports `schema: "ninocut.htmlframe/v1"`, frame, fps,
rational time, dimensions, backend, node/overlay counts, scene hash, bytes,
parity counts, and warnings.

The document is standalone and inert: no scripts, event handlers, remote URLs,
or raw scene HTML. Images are embedded PNG data URIs. Each scene node and
timeline overlay is one addressable element with `data-node-id`,
`data-node-kind`, `data-parent-id`, `data-paint-index`,
`data-representation`, `data-parity`, and related attributes. HTML nodes are
reconstructed from NinoCut's compiled layout boxes as real DOM elements with
`data-ninocut-id="html:..."` and `data-source-tag`.

Each node has a `<!-- ninocut:node {json} -->` metadata comment and the
document has a `<!-- ninocut:frame {json} -->` comment. Comments use safe JSON
(escaping `<`, `>`, `&`, and `--`) and contain:

- current sampled values at the exported frame, evaluated transforms, world
  matrix, effective opacity, fill/stroke, effects, assets, and warnings;
- every attached animation clip with start/duration/end, active local time, and
  per-channel keyframes (frame, rational time, value, easing to next keyframe,
  including cubic-bezier control points), current segment, linear/eased
  progress, and merged sampled values;
- per-node parity features and kind-specific data (text content/style, image
  fit, video timing, HTML forced states, model details, path commands,
  evaluated masks, gradient kind/stops/resolved stops, and timeline clip/track
  metadata);
- timeline metadata when the project has a timeline: `tracks` (mute, locked,
  solo, gain, pan, mute/solo inclusion), `active_video_clips` and
  `active_audio_clips` (start/duration/end, source time, clip gain, track gain,
  fade-in/fade-out, sampled fade gain, effective gain, sampled opacity, and
  transition-in/out specs with active window/progress).

M19 engine features are integrated as follows:

- **Path nodes:** semantic inline `<svg><path>` with the node's commands,
  fill rule (`nonzero`/`evenodd`), native gradient defs, and round centered
  strokes; report `semantic_svg` with `approximate` parity for
  `path`/`fill`/`stroke`/`gradient`. Paths with native effects, enabled masks
  (own or ancestor), non-normal blends, or zero-area bounds use per-node tiles.
- **Masks:** any enabled mask forces per-node raster fallback (`masks`); a
  masked node with children applies the mask to its own tile and each
  descendant tile separately (`masks_ancestor` for descendants). Disabled
  masks are recorded but do not force fallback. Mask ids/shapes/transform/
  feather/invert/opacity/mode are in `masks` metadata.
- **Native gradients on rect/ellipse nodes:** per-node raster fallback with
  `fill_gradient`/`stroke_gradient` features (evaluated kind/stops are in
  `material`), because browser gradients do not interpolate premultiplied
  linear stops like NinoCut.
- **Effects:** `color_adjust` and `glow` join blur/shadow in per-node tiles;
  these are HTML/CSS parse effects (`html_parse`), not official plugin effects.
  Feature names include `effects`, `effect.blur`, `effect.shadow`,
  `effect.color_adjust`, and `effect.glow`. Non-normal blends stay
  `raster_fallback` with `blend_mode: approximate` and CSS `mix-blend-mode`.
- **Adjustment layers (M34):** when a sibling scope contains an effective
  adjustment over lower painted siblings, NinoCut rasterizes the affected
  lower-sibling block through the last effective adjustment into one embedded
  PNG scope tile (`data-adjustment-scope="true"`, `data-node-ref` /
  `data-scope-carrier` naming the last adjustment, `data-baked-nodes`
  listing the baked block). Adjustment nodes keep `adjustment: true` metadata
  and feature `adjustment: raster_fallback`; affected siblings keep
  addressable metadata-only wrappers with feature
  `adjustment_scope: raster_fallback`. Later siblings after the last
  effective adjustment stay normal, nested groups rasterize their own child
  scope, and precomps already bake definitions into precomp tiles. Native and
  plugin effects, masks, own opacity, and blend on adjustments are inside the
  tile. Root-level scopes containing a non-normal blend bake the scene
  background as the actual renderer backdrop (`data-backdrop-baked="true"`,
  metadata `backdrop_baked: true`) and emit the root container background
  transparent; nested group scopes stay isolated over transparent backdrops
  like the renderer. Leading, hidden, or zero-opacity adjustments with an
  empty lower backdrop are exact no-ops with no tile or warning. Scope tiles
  trade DOM editability of baked nodes for pixel fidelity and are cropped to
  affected alpha bounds (full frame when the backdrop is baked).
- **Motion blur:** active scene motion blur is not applied by HTML frame
  export (semantic DOM and per-node/scope tiles use the frame-center state).
  The report emits warning `motion_blur_html_export_unsupported`, rendered
  scene nodes carry feature `motion_blur: unsupported`, and limitations state
  the mismatch; render raster output for pixel-accurate motion blur.
- **Generic animation channels:** `GenericBool` (for example
  `mask.<id>.enabled` / `.invert`) and generic scalar/color/transform channels
  (mask/effect/gradient parameters) appear in animation comments with
  keyframes, easing, current segment, and merged sampled values. CLI typed
  `effect.<index>.<field>` paths map to
  `generic.scalar:effect.<index>.<field>` /
  `generic.color:effect.<index>.color` and evaluate identically in render and
  HTML export.
- **M23 animation/model coverage:** typed paths (`style.color`,
  `style.font_size`, `style.letter_spacing`, `size`, `corner_radius`,
  `stroke.width`, `stroke.color`), anchor/pivot modes, measured auto-size text
  bounds, and channel modifiers are evaluated before export; comment metadata
  reports the effective sampled values and animation data emitted by the
  engine. HTML frame export applies the same deterministic animation evaluation
  as the renderer. `node query --kind html ...` (with `--frame/--fps`) can
  inspect HTML nodes' bounds/effective state; bulk `node import`,
  `animation clip import`, and `animation channel set-keyframes` accept full
  validated JSON (complete Node/AnimationClip/Keyframe serialization) in one
  atomic save.
- **M24-M26 asset/render coverage:** accepted asset extensions include
  `png`, `gif`, `webp`, `jpg`, `jpeg`, `avif`, `heic`, `heif`, `qoi`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`, `glb`, `gltf`, `mp4`, `webm`,
  `avi`, `wav`, `mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`; PNG/JPEG/HEIC/HEIF/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm/PSD and single-frame
  GIF/WebP are still, multi-frame GIF/WebP store all frames/timing and animate
  deterministically on image nodes and timeline image clips (HTML frame export
  selects the timed frame; HTML markup URL images remain unsupported). Render
  outputs include `.mp4` (H.264/AAC or PCM, HEVC with `--video-codec hevc`,
  or AV1 with `--video-codec av1` plus AAC-LC/HE-AAC), `.png` (one frame), `.jpg`/
  `.jpeg` (one JPEG still frame, silent), `.webm` (VP9/Opus default or AV1 with `--video-codec av1`, or silent),
  `.gif` (animated, silent), `.webp` (single-frame lossless); extension
  selects format and unsupported combinations fail typed. `--split N` (2-32)
  works for all formats (single-frame PNG/JPEG/WebP fail typed frame-count
  error); `--mastering` enables dynamic multiband + true-peak mastering for
  MP4/WebM with audio (silent formats reject audio/normalize/mastering/
  target-lufs flags; `--normalize-audio` without `--mastering` stays linear
  gain + ceiling; `--target-lufs` requires one of them). `render start
  --dry-run` validates format/audio-mastering plan/encoding/fonts and returns a
  `dry_run: true` plan with `warnings` empty on a valid plan (invalid
  combinations fail typed) without writing files/directories; summaries include
  `format`, `video_codec`, `audio_codec`, and `audio.mastering` when enabled.
  GPU backend supports full 2D (gradients/paths/masks/effects/blends/clips/
  groups) without `gpu_cpu_fallback` (explicit fallback only on adapter
  limits/validation; RGBA16F intermediates, ~6-8 code values from CPU on fixed
  adapter) and partial dirty rendering supports effects/masks/clips/groups.
  Codec helpers: `codec capabilities` and `codec hardware` (global; hardware
  available:false), `codec vp8|av1|hevc|prores|dnx|mxf|theora`, `codec heaac`,
  `codec jpeg`, `codec ogg` (Opus/Vorbis/FLAC encode+decode), `codec mp3`
  (CBR/VBR+gapless), `codec flac` (extended 8/16/24/32-bit), `codec alac`
  (16/24-bit mono/stereo 8-192k; `.m4a`/`.mp4` ALAC-in-MP4/M4A), `codec webp`
  (lossy/animated), `codec convert` (WAV/RF64/AIFF/AIFC/CAF/MP3/AC-3/E-AC-3/raw WavPack `.wv` via pure-Rust `wavicle` 0.1.0 decode-only v1 with `.ac3`/`.ec3`/`.wv` targets rejected typed/FLAC/Ogg Opus+Vorbis+FLAC/HE-AAC/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4 via `--codec opus` for `.m4a`/`.mp4`),
  `codec gif`, `codec probe` (format + `info` labels including ivf-vp8,
  ivf-av1, hevc, prores, dnx, mxf, ogg-theora, aac-adts, ac3, eac3, wavpack), `codec frames` (all new
  containers + all animated GIF/WebP frames; `--audio WAV` only containers
  with audio; silent MXF rejects `--audio` typed `not_found`; raw AC-3/E-AC-3 and raw WavPack rejected typed audio-only). `font list`/`text measure`/`audio instruments` are global
  non-mutating; `font import`/`font remove` global mutating; `audio compose`
  and `audio master` are session-scoped mutating. `animation evaluate`
  samples one node/clip without rendering. See `docs/codecs.md`.
- **Timeline transitions:** `slide` shifts the overlay tile by
  `(1 - visible) * target_width` without opacity multiplication;
  `dip_to_color` includes the opaque black backdrop and `opacity * visible` in
  the overlay tile. Overlay comments carry the active transition kind,
  visible/progress value, effect description, and matching clip/track metadata.

Read the JSON payload's `parity` counts and the per-node
`parity.features`. Classes are `exact`, `approximate`, `raster_fallback`, and
`unsupported`:

- **exact:** a feature expected to match at 1:1 CSS pixels, such as an opaque
  pixel-aligned unrounded rectangle or a 1:1 opaque PNG. It is not a browser
  screenshot guarantee.
- **approximate:** semantic DOM/CSS whose browser antialiasing, sRGB
  compositing, text shaping, gradients, or shadows can differ from NinoCut.
- **raster_fallback:** incompatible node content (native text, video, Mesh3D,
  effects including `color_adjust`/`glow`, enabled masks, rect/ellipse native
  gradients, non-normal blend modes, timeline overlays, or HTML with native
  effects/blend/masks) is rendered by NinoCut into a **per-node** PNG tile
  cropped to that node's pixels. Adjustment layers use one **shared scope**
  PNG tile per affected sibling block (up to the last effective adjustment)
  cropped to its alpha bounds, and that block's node wrappers/metadata remain
  metadata-only. The object wrapper, metadata, and comments remain; the whole
  frame is never one image unless a single affected scope/tile covers it.
- **unsupported:** missing media/3D assets, HTML compile errors, and active
  scene motion blur (`motion_blur` feature on rendered scene nodes) are not
  reproduced; read `warnings`. Adjustment layers are no longer unsupported.

Limits: browser byte-for-byte parity is not verified by offline tests. Native
effects, blend modes, and semi-transparent fallback tiles still depend on
browser compositing; non-normal blend modes use CSS `mix-blend-mode` as an
approximation. For pixel claims, render with `capture --backend cpu` and
compare using `inspect` (SSIM/PSNR/pHash, `--reference`). Use `inspect
--timeline START:END --sheet DIR` for a storyboard contact sheet rather than
custom scripts. For a static scene sketch without frame evaluation, the legacy
engine API `ninocut_engine::scene_to_html` remains available.

Workflow: update the node, run `render start --dry-run` when changing
format/audio/font/encoding setup, render with `--backend cpu`, read `warnings`,
fix or accept documented approximations, export/inspect the frame (or use
`node query`/`inspect --frame --values`/`--sheet`), and compare with a
reference PNG via `inspect`. Never treat missing backgrounds/borders/gradients
as done; render warnings and export parity metadata name every approximation.
Use `render start --strict-warnings` (alias `--fail-on-warning`) for strict
deliverables; it fails typed and removes incomplete output when warnings remain.
