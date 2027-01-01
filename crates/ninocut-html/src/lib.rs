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
//! * Visibility: inherited `visibility` (initial `visible`; supported values
//!   `visible` and `hidden`, case-insensitive). Hidden boxes keep identical
//!   layout geometry and skip their own background, border, shadow, outline,
//!   decoration, and text paint; descendants can override back to `visible`
//!   in either direction. `collapse` and CSS-wide keywords report
//!   `unsupported_value`; malformed or multiple-token values report
//!   `invalid_value`, falling back to the previous declaration or
//!   inherited/initial value.
//! * Stacking: non-inherited `z-index` (initial `auto`) accepts `auto`
//!   (case-insensitive) or a signed decimal integer within the `i32` range.
//!   Floats, exponents, percentages, units, malformed or multiple-token
//!   values, and out-of-range integers report `invalid_value`; CSS-wide
//!   keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) and
//!   functions report `unsupported_value`. Unsupported values fall back to
//!   the previous declaration or initial `auto`, and supported values never
//!   report `unsupported_property`. The property is not inherited, is
//!   exposed as `ComputedStyle::z_index`, participates in the existing
//!   cascade, `!important`, `var()`, and forced states, and does not change
//!   layout geometry. `auto` creates no stacking context and keeps legacy
//!   paint order; an integer applies to positioned boxes (`relative`,
//!   `absolute`, `fixed`) and direct flex/grid items, creates a stacking
//!   context whose subtree paints atomically, and orders participating boxes
//!   at the nearest stacking context (negative ascending below flow, zero and
//!   positive ascending above flow, stable paint-order ties). Unpositioned
//!   non-flex/grid boxes keep legacy paint order even with an integer value.
//!   Limits: table cells/columns, extra stacking contexts from
//!   opacity/transform/isolation/will-change/other properties beyond the
//!   engine's existing opacity paint-group boundary, and nested participant
//!   hoisting in HTML materialization (direct siblings only) are outside v1.
//! * Flexbox: row/column and reverse directions, wrap, justify-content,
//!   align-items/self, align-content, gap, grow/shrink, flex-basis. Item
//!   intrinsic heights are estimated for auto sizing.
//! * CSS Grid: fixed/percent/fr/auto tracks, \`repeat(<n>, ...)\`, row/column
//!   gaps, explicit line and \`span\` placement, and \`grid-auto-flow\` v1:
//!   non-inherited (initial \`row\`, computed \`GridAutoFlow::Row\`/\`Column\`/
//!   \`RowDense\`/\`ColumnDense\`, exposed as \`ComputedStyle::grid_auto_flow\`;
//!   serde names are kebab-case \`row\`/\`column\`/\`row-dense\`/\`column-dense\`,
//!   while \`as_str\` returns the CSS keyword sequence). Case-insensitive one
//!   or two whitespace-separated keywords in any order (\`row\`, \`column\`,
//!   \`dense\`; lone \`dense\` means \`row dense\`). Empty, malformed, non-keyword,
//!   duplicate-direction, duplicate-dense, and more-than-two-keyword values
//!   report \`invalid_value\`; CSS-wide keywords, functions, and unknown
//!   identifiers report \`unsupported_value\`; both fall back to the previous
//!   declaration or initial \`row\`, and supported values never report
//!   `unsupported_property`. Row flow takes columns from
//!   `grid-template-columns` (one `auto` column when empty) and grows
//!   implicit rows; column flow is symmetric (rows from
//!   `grid-template-rows`, one `auto` row when empty, implicit columns)
//!   with fixed/percent/fr/auto sizing, gaps, spans, intrinsic auto sizing,
//!   and nested grids/flex. Implicit tracks use the cyclic
//!   `grid-auto-rows`/`grid-auto-columns` patterns (initial `auto`). Placement uses order-modified document
//!   order: both-definite items first (overlap reports \`layout_fallback\`
//!   \`"explicit grid placement overlaps; the item is auto-placed"\` and the
//!   item is auto-placed), then partially definite items respecting the
//!   definite axis (no-fit fallback \`"grid placement does not fit the definite
//!   row; the item is auto-placed"\` in row flow and \`"grid placement does not
//!   fit the definite column; the item is auto-placed"\` in column flow), then
//!   fully automatic items. Sparse packing advances a monotonic row-major or
//!   column-major cursor without revisiting holes; dense packing resets the
//!   cursor for each item and fills the earliest available slot/hole.
//!   Deterministic limits: \`MAX_GRID_TRACKS\` = 10,000 tracks per axis;
//!   oversized templates and implicit growth clamp with \`layout_fallback\`
//!   \`"grid has N columns; limiting to 10000"\` or \`"grid has N rows; limiting
//!   to 10000"\`, and placement beyond 10,000 rows/columns aborts with
//!   \`"grid auto-placement aborted after 10000 rows"\` or \`"grid auto-placement
//!   aborted after 10000 columns"\` (remaining items are skipped). Row sparse
//!   output stays pixel-identical to the previous default.
//! * CSS grid-auto tracks v1: non-inherited `grid-auto-rows` and
//!   `grid-auto-columns` (initial `auto`, exposed as cyclic
//!   `ComputedStyle::grid_auto_rows`/`grid_auto_columns` `Vec<TrackSize>`
//!   patterns; missing serialized fields default to a single `auto`, and an
//!   empty legacy pattern behaves as `auto`). Each accepts one or more
//!   whitespace-separated track sizes: case-insensitive `auto`,
//!   `min-content`, and `max-content` (mapped to `TrackSize::Auto`),
//!   non-negative `fr`, fixed `px`/`em`/`rem`/`%`/`0`, and
//!   `calc()`/`min()`/`max()`/`clamp()` using the grid-template math
//!   subset. Empty, malformed, comma-separated, `none`, `repeat()`,
//!   `minmax()`, unknown identifiers, and CSS-wide keywords report
//!   `invalid_value` (`"expected a track size"` or `"expected one track
//!   size"`); negative `fr` reports `invalid_value` (`"fr values must not be
//!   negative"`); more than 10,000 pattern entries report `invalid_value`
//!   (`"accepts at most 10000 track sizes"`). Non-length units/numbers report
//!   `unsupported_value` (`"unsupported track size"`), as do unsupported
//!   math units/functions; all errors fall back to the previous declaration
//!   or initial `auto`, and supported values never report
//!   `unsupported_property`. Duplicate declarations, `!important`,
//!   specificity, `var()`, and forced states use the existing cascade.
//!   Explicit template tracks keep template sizes; implicit tracks in the
//!   auto-flow direction use the pattern cyclically starting at zero-based
//!   offset 0 for the first track after the explicit template
//!   (`pattern[offset % len]`). Row flow grows implicit rows with
//!   `grid-auto-rows`; column flow grows implicit columns with
//!   `grid-auto-columns`. An empty fixed-axis template uses pattern entry 0
//!   for its single track (extra entries do not create tracks), while an
//!   empty growing-axis template starts its cyclic pattern at entry 0. Fixed
//!   tracks resolve columns against content width and rows against
//!   definite/available height like template tracks; `fr` tracks share free
//!   definite space across all explicit plus implicit fr tracks; `auto`
//!   tracks use existing intrinsic item/span/gap sizing. Spans, gaps, dense
//!   and sparse flows, order-modified placement, nested grids/flex,
//!   float/clear and out-of-flow rules, forced states, materialization,
//!   semantic export flattened positions, and CPU/GPU parity follow the
//!   existing grid implementation; non-grid containers ignore the properties
//!   in layout. Grid content alignment (`justify-content`/`align-content`) and
//!   grid item alignment (`justify-items`/`justify-self`/`place-items`/
//!   `place-self` plus grid `align-items`/`align-self`) follow the separate
//!   bullets below.
//!   Deterministic limits: `MAX_GRID_TRACKS` = 10,000 tracks per axis with
//!   the existing clamp/abort `layout_fallback` diagnostics; semantic export
//!   emits flattened transforms/order only and no grid-template/grid-auto CSS
//!   or new grid parity feature.
//! * CSS grid content alignment v1: non-inherited `justify-content` and
//!   `align-content` (flex parser extended consistently; the `place-content`
//!   shorthand expands to these longhands as documented in the next bullet). `justify-content`
//!   accepts case-insensitive single keywords `normal`/`flex-start`/`start`/
//!   `left` (computed `JustifyContent::FlexStart`), `flex-end`/`end`/`right`
//!   (`FlexEnd`), `center`, `space-between`, `space-around`, `space-evenly`,
//!   and `stretch` (`JustifyContent::Stretch`); `align-content` accepts
//!   `normal`/`flex-start`/`start` (`AlignContent::FlexStart`),
//!   `flex-end`/`end` (`FlexEnd`), `center`, `space-between`, `space-around`,
//!   `space-evenly` (`AlignContent::SpaceEvenly`), and `stretch`. Empty,
//!   multi-token, comma, non-keyword, length, function, and calc values report
//!   `invalid_value` (`"expected a justify-content keyword"`/
//!   `"expected an align-content keyword"`); single unknown keywords and
//!   CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`)
//!   report `unsupported_value` (`"justify-content: {value}"`/
//!   `"align-content: {value}"`); both fall back to the previous declaration
//!   or initial `flex-start`, and supported values never report
//!   `unsupported_property`. Duplicate declarations, `!important`, specificity,
//!   `var()`, and forced states use the existing cascade. Flex keeps its
//!   behavior: `JustifyContent::Stretch` behaves as start, `align-content:
//!   space-evenly` distributes extra multi-line cross free space equally
//!   around and between lines, and single-line flex ignores `align-content`.
//!   Grid layout aligns column tracks inside the content box for
//!   `justify-content` and row tracks for `align-content` using leftover
//!   space = content box size - used track sizes - base gaps (base gaps are
//!   unchanged): `start`/`normal`/`stretch` for `justify-content` leave tracks
//!   at the start (no auto-column stretching), `end` at the end, `center`
//!   centered, `space-between` (more than one track) equal between-track
//!   spacing, `space-around` equal between-track spacing with half-size outer
//!   margins, and `space-evenly` equal outer and between-track spacing;
//!   negative or non-finite leftover space clamps to zero, so overflowing
//!   grids fall back to start for every keyword, matching flex. Column
//!   alignment applies across all `grid-auto-flow` modes, explicit and
//!   implicit tracks, fixed/percent/fr/auto tracks, spans, nested grids, and
//!   order-modified placement; alignment spacing is included in spanned cell
//!   sizes used for intrinsic hints. `align-content` is a no-op for auto
//!   content height without a positive `min-height` clamp; it aligns explicit
//!   and implicit rows when the content height is definite (explicit
//!   `height`, definite percentage/math height, parent cell/box size hint) or
//!   extended by `min-height`. `align-content: stretch` distributes free block
//!   space equally across `auto` row tracks before alignment; with no `auto`
//!   row track it falls back to start. Percentage/fr row sizing still resolves
//!   only against definite available height (`min-height` does not make
//!   them definite). The container background/border/content box is never
//!   shifted and default output stays pixel-identical; alignment is a layout
//!   no-op outside flex/grid containers (computed values are still exposed).
//!   Forced states, materialization, semantic HTML frame export flattened
//!   transforms/order, and CPU/GPU parity use the resulting positions/sizes
//!   with no new grid warning or grid parity feature; semantic export emits
//!   no `justify-content`/`align-content` CSS. Limits: auto-column
//!   stretching for `justify-content: stretch` is not modeled.
//! * **CSS `place-content` shorthand v1:** supported shorthand that expands
//!   to non-inherited `align-content` (first keyword) and `justify-content`
//!   (optional second keyword) without adding a computed style field;
//!   `is_supported_property("place-content")` is true while
//!   `PropertyId::from_name("place-content")` is none. Accepts one or two
//!   case-insensitive whitespace-separated keywords: one keyword must be
//!   valid for both longhands and sets both to the same computed value
//!   (`normal`, `flex-start`, `start`, `flex-end`, `end`, `center`,
//!   `space-between`, `space-around`, `space-evenly`, `stretch`; `normal`
//!   maps to `FlexStart` on both, matching the longhand parsers). Two
//!   keywords set `align-content` then `justify-content`; `align-content`
//!   accepts the same set without `left`/`right`, while `justify-content`
//!   also accepts `left`/`right`. Empty values (including empty
//!   custom-property fallbacks) and more than two keywords emit
//!   `html_invalid_value` (`"expected one or two keywords"`); non-keyword
//!   tokens, comma-separated or multi-token groups emit `html_invalid_value`
//!   (`"expected a place-content keyword"`); unsupported single keywords
//!   (including single `left`/`right`) and CSS-wide keywords
//!   (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit
//!   `html_unsupported_value` (`"place-content: {value}"`). Any error applies
//!   neither longhand, emits one shorthand diagnostic, and falls back to the
//!   previous declarations or initial `flex-start`; supported values never
//!   emit `html_unsupported_property`. Duplicate declarations, `!important`,
//!   specificity, `var()`, inline styles, and forced states use the existing
//!   cascade, including shorthand-versus-longhand order. Grid and multi-line
//!   flex layout behavior is exactly the existing `align-content`/
//!   `justify-content` behavior (including grid stretch, `space-*`,
//!   definite/auto height, all auto-flow modes, flex wrap, and single-line
//!   flex ignoring `align-content`); non-flex/non-grid containers parse and
//!   expose computed values but ignore them in layout, and default output
//!   stays pixel-identical. Forced states, materialization, semantic HTML
//!   frame export flattened transforms, and CPU/GPU parity follow the
//!   resulting positions with no new place-content warning or parity
//!   feature; semantic export emits no `place-content`/`justify-content`/
//!   `align-content` CSS. Limits: no CSS-wide keyword support, no
//!   safe/unsafe/baseline content keywords, and auto-column stretching for
//!   `justify-content: stretch` remains unmodeled.
//! * **CSS grid item alignment v1:** non-inherited `justify-items` (initial
//!   `stretch`; `ComputedStyle::justify_items`,
//!   `JustifyItems::{Stretch, FlexStart, FlexEnd, Center}`) and
//!   `justify-self` (initial `auto`; `ComputedStyle::justify_self`,
//!   `JustifySelf::{Auto, Stretch, FlexStart, FlexEnd, Center}`); existing
//!   `align-items`/`align-self` (initial `stretch`/`auto`) gain
//!   case-insensitive `normal` (mapped to `Stretch`) and apply to grid items
//!   as well as flex (flex behavior unchanged). `justify-items` accepts
//!   case-insensitive single keywords
//!   `normal`/`stretch`/`flex-start`/`start`/`left`/`flex-end`/`end`/`right`/`center`;
//!   `justify-self` also accepts `auto`; `align-items`/`align-self` accept
//!   `normal`/`stretch`/`flex-start`/`start`/`flex-end`/`end`/`center`
//!   (`left`/`right` are rejected). `place-items` and `place-self` shorthands
//!   accept one or two whitespace-separated keywords: first is the align
//!   value (`align-items`/`align-self`), second is the justify value
//!   (`justify-items`/`justify-self`); one keyword sets both to the same
//!   value (a single `left`/`right` is rejected by the align component
//!   parser). Empty longhand, multi-token longhand, comma, non-keyword,
//!   length, function, and `calc()` values emit `html_invalid_value`
//!   (`"expected a justify-items keyword"`/`"expected a justify-self keyword"`/`"expected an align-items keyword"`/`"expected an align-self keyword"`;
//!   empty or more than two shorthand keywords emit
//!   `"expected one or two keywords"`); single unknown keywords and CSS-wide
//!   keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit
//!   `html_unsupported_value` (`"{property}: {value}"`); all errors fall back
//!   to the previous declaration(s) or initial values, shorthand errors apply
//!   neither longhand and emit one diagnostic for the shorthand, and
//!   supported values never emit `html_unsupported_property`. Duplicate
//!   declarations, `!important`, specificity, `var()`, inline styles, and
//!   forced states use the existing cascade; missing serialized
//!   `justify_items`/`justify_self` fields default to initial values. Grid
//!   layout aligns direct in-flow items on both axes: inline uses
//!   `justify-self` unless `auto`, then container `justify-items`; block uses
//!   `align-self` unless `auto`, then container `align-items`. `stretch`
//!   (default/`normal`) keeps the existing stretch-to-cell behavior when the
//!   corresponding size is auto (pixel-identical default output) and leaves a
//!   definite size (including `%`/`calc()`) unmodified at the cell start;
//!   `flex-start`/`start` (and `left` for justify-*) starts the margin box at
//!   the cell start without stretching — auto inline width uses fit-content
//!   `max(min-content, min(max-content, available content width))` clamped by
//!   min/max width (so text wraps at the fit-content width) and auto block
//!   height uses content height; `flex-end`/`end` (`right` for justify-*)
//!   flushes the margin box to the cell end; `center` centers the margin box;
//!   margins, padding, and borders are included in margin-box placement and
//!   relative/absolute descendants and static positions shift with the
//!   aligned subtree. Spanned items use the full spanned track sum plus gaps
//!   and content-alignment spacing; explicit/implicit tracks, all
//!   auto-flow/order/dense modes, nested grids/flex, forced states,
//!   materialization, semantic HTML frame export transforms, and CPU/GPU
//!   parity use the resulting geometry with no new grid diagnostics or parity
//!   feature, and semantic export emits no item alignment CSS. Non-grid
//!   containers and out-of-flow children ignore item alignment (computed
//!   values still exposed). Alignment applies after intrinsic auto-track
//!   sizing; auto rows still size from the item's intrinsic content height at
//!   container content width (a non-stretch item that wraps narrower inside a
//!   fixed column may not expand an auto row), and auto-width non-stretch
//!   hints resolve percentages against the cell width. Limits:
//!   baseline/`first baseline`/`last baseline`, `self-start`/`self-end`,
//!   safe/unsafe and `space-*` item keywords, full grid auto-margin
//!   resolution (inline auto margins keep existing layout distribution with
//!   border width omitted; block auto margins are not resolved), grid row
//!   stretching with auto container height, subgrid, and auto-column
//!   stretching for `justify-content: stretch` are not modeled.
//! * **CSS `grid-template-areas` and `grid-area` v1:** non-inherited
//!   `grid-template-areas` (initial `none`; exposed as
//!   `ComputedStyle::grid_template_areas: GridTemplateAreas`, whose `areas`
//!   maps case-sensitive names to zero-based `GridArea { row_start,
//!   column_start, row_end, column_end }` rectangles with exclusive end
//!   tracks; missing serialized fields default to the empty `none` value).
//!   Accepts case-insensitive `none` or one or more whitespace-separated
//!   quoted row strings. Each row string is tokenized with longest-match
//!   cell tokens: a sequence of name code points (ASCII letters/digits/`-`/
//!   `_` or non-ASCII) is a named cell, a sequence of one or more `.` is one
//!   null cell, whitespace is ignored, and any other character is a trash
//!   token. In v1 each named cell must be a valid CSS identifier
//!   (letters/`_`/non-ASCII start, optional `-` followed by `-` or ident
//!   start, then letters/digits/`-`/`_`/non-ASCII), so template names such
//!   as `1st` are rejected instead of accepted with escapes
//!   (`html_invalid_value`, `grid-template-areas cell "1st" is not a valid
//!   CSS identifier`). All rows must contain at least one cell and the same
//!   number of cells, and every named area's cells within and across rows
//!   must form one filled contiguous rectangle. Empty/malformed values,
//!   non-string tokens, invalid cell identifiers, trash tokens, empty rows,
//!   ragged rows, non-rectangular/disconnected areas, and template limit
//!   violations emit `html_invalid_value` with messages `expected none or
//!   one or more quoted strings`, `grid-template-areas row {n} contains an
//!   invalid cell token` (one-based row), `grid-template-areas rows must
//!   contain at least one cell`, `grid-template-areas rows must have the same
//!   number of cells`, `grid-template-areas area "{name}" is not a single
//!   filled rectangle`, `grid-template-areas accepts at most 1000 rows`,
//!   `grid-template-areas accepts at most 1000 columns`, `grid-template-areas
//!   accepts at most 1000 named areas`, or `grid-template-areas area names
//!   must be at most 128 characters` (adjacent unseparated strings such as
//!   `"a""b"` also emit `expected none or one or more quoted strings`). CSS-wide keywords
//!   (`inherit`/`initial`/`unset`/`revert`/`revert-layer`, alone or as value
//!   tokens) and functions emit `html_unsupported_value`
//!   (`"{property}: {value} CSS-wide keyword is outside the supported
//!   subset"`/`"{property}: {name}() is outside the supported subset"`).
//!   Every error falls back to the previous declaration or initial `none`,
//!   supported values never emit `html_unsupported_property`, and duplicate
//!   declarations, `!important`, specificity, `var()`, inline styles, and
//!   forced states use the existing cascade. Limits: at most 1,000 rows,
//!   1,000 columns, 1,000 distinct named areas, and 128 Unicode scalar values
//!   per area name.
//!   `grid-area` is a supported shorthand (`is_supported_property("grid-area")`
//!   is true; `PropertyId::from_name("grid-area")` is none) that expands to
//!   `grid-row-start`, `grid-column-start`, `grid-row-end`, and
//!   `grid-column-end` without adding a computed style field. Each side is a
//!   `<grid-line>` (`auto`, positive one-based `<line>`, `span <count>` with
//!   `count >= 1`, or a case-sensitive `<custom-ident>` area name stored as
//!   `GridPlacement::NamedArea(String)`); one to four sides are separated by
//!   `/` with optional surrounding whitespace. Omitted sides follow CSS
//!   rules: omitted column-start becomes row-start when row-start is a
//!   custom-ident else `auto`; omitted row-end becomes row-start when
//!   row-start is a custom-ident else `auto`; omitted column-end becomes
//!   column-start when column-start is a custom-ident else `auto`. A single
//!   named area therefore sets all four longhands to that name, while a
//!   single non-ident value sets only row-start and leaves the others `auto`.
//!   Existing `grid-row`/`grid-column` shorthands also accept custom-ident
//!   area names, and an omitted end side copies a custom-ident start
//!   (spanning that named area on the axis) instead of defaulting to `auto`.
//!   Empty sides or more than four sides emit `html_invalid_value`
//!   (`expected one to four grid lines separated by /`); placement errors
//!   use the longhand messages (`grid lines are one-based`, `supported grid
//!   placements are auto, <line>, span <count> and <custom-ident>`, `expected
//!   a grid placement`); negative lines emit `html_unsupported_value`
//!   (`negative grid lines are not supported`) and CSS-wide keywords emit
//!   `html_unsupported_value` (`"{property}: {value} CSS-wide keyword is
//!   outside the supported subset"`). Any shorthand error applies none of the four longhands and
//!   emits one diagnostic for `grid-area`, falling back to previous
//!   declarations or initial `auto`; supported values never emit
//!   `html_unsupported_property`. Placement resolves a start `NamedArea` to
//!   the area's start track and an end `NamedArea` to the area's exclusive
//!   end track: named start with auto end spans 1 track; named start with
//!   `span N` spans N tracks; named start with named end (same or different
//!   area) spans from the start area's start through the end area's end
//!   (at least 1 track); named start with numeric end spans from the named
//!   area's start to that line (at least 1 track); numeric start with named end spans from the numeric
//!   start to the named area's end (at least 1 track); span start with named
//!   end keeps its span; auto start with a definite end falls back to auto
//!   placement with span 1 (matching existing line-placement simplification);
//!   unknown or differently cased area names behave as auto placement with
//!   span 1 and no diagnostic. Explicit named-area overlaps keep the existing
//!   `html_layout_fallback` `explicit grid placement overlaps; the item is
//!   auto-placed` fallback. The template defines explicit tracks up to
//!   `max(area_rows, grid-template-rows.len())` rows and
//!   `max(area_columns, grid-template-columns.len())` columns (subject to the
//!   existing `MAX_GRID_TRACKS` = 10,000 clamp/abort diagnostics); area-only
//!   explicit tracks beyond the template track lists take sizes from cyclic
//!   `grid-auto-rows`/`grid-auto-columns` starting at pattern index 0 for the
//!   first area-only track, and later implicit tracks continue the pattern.
//!   Named areas compose with row/column/dense/sparse `grid-auto-flow`,
//!   order-modified sequencing, spans, gaps, implicit tracks, track sizing
//!   and clamping, intrinsic auto sizing, content alignment,
//!   `justify-items`/`justify-self`/`place-*` item alignment, nested
//!   grids/flex, forced states, materialization, semantic HTML frame export
//!   flattened positions, and CPU/GPU parity. Non-grid containers parse and
//!   expose computed values but ignore `grid-template-areas`/`grid-area` in
//!   layout, and default/`none` output stays pixel-identical. Semantic export
//!   emits no `grid-template-areas`/`grid-area`/grid placement CSS and no new
//!   grid parity feature. Limits: no `grid-template`/`grid` shorthands, named
//!   grid lines or implicit `foo-start`/`foo-end` line names, `span <name>`,
//!   `<integer> && <custom-ident>`, negative lines, escaped template cell
//!   names, or subgrid; template names spelling CSS-wide keywords, `auto`, or
//!   `span` cannot be referenced because placement keywords take precedence.
//! * CSS `order` v1: non-inherited \`order\` (initial \`0\`) accepts a single
//!   signed decimal integer within the \`i32\` range (\`0\`, \`-1\`, \`+2\`;
//!   \`-2147483648..=2147483647\`). Empty, malformed, floating-point, exponent,
//!   unit, percentage, multiple-token, and out-of-range values report
//!   \`invalid_value\`; CSS-wide keywords
//!   (\`inherit\`/\`initial\`/\`unset\`/\`revert\`/\`revert-layer\`), functions, and
//!   unknown identifiers report \`unsupported_value\`; both fall back to the
//!   previous declaration or initial \`0\`, and supported values never report
//!   \`unsupported_property\`. Duplicate declarations, \`!important\`,
//!   specificity, \`var()\`, and forced states use the existing cascade, and the
//!   value is exposed as \`ComputedStyle::order\`. It applies only to in-flow
//!   direct children of normal-flow \`Display::Flex\` and \`Display::Grid\`
//!   containers; non-flex/grid and out-of-flow (\`absolute\`/\`fixed\`) boxes
//!   ignore it, and absent \`order\`/explicit \`order: 0\` output stays
//!   pixel-identical. Flex layout stably sorts items by \`(order, DOM index)\`
//!   before \`flex-direction\` reversal, so positions, wrapping, alignment,
//!   gap, intrinsic sizing, paint order, and materialization use the
//!   order-modified sequence; grid auto placement uses the order-modified
//!   document order for every \`grid-auto-flow\` v1 flow and packing mode while
//!   explicitly placed items keep their grid area, and paint/materialization
//!   follow the same order-modified sequence. \`z-index\`
//!   stacking precedence is unchanged, with ties keeping deterministic
//!   order-modified sequence order. Materialized direct child groups and
//!   appended paint order use the order-modified sequence (nested containers
//!   independently), with no extra warning or order parity feature. HTML frame
//!   semantic export emits computed non-zero \`order\` CSS on flattened
//!   elements (omitting \`0\`) and traverses children in order-modified
//!   sequence. Limits: direct in-flow flex/grid children only; subgrid is
//!   outside v1.
//! * Typography: font family/size/weight/style, line height, inherited
//!   `letter-spacing`/`word-spacing`/`text-indent`, text alignment and transform;
//!   shapes come from the measurer, no font files are loaded here. Font sizes
//!   must be finite, positive, and at most `MAX_FONT_SIZE` (4096px, matching
//!   `ninocut-text`'s native `MAX_FONT_SIZE`; the configured root font size is
//!   validated against the same range). Authored `font-size` and `font`
//!   shorthand sizes outside that range, including non-finite `calc()` results
//!   and non-finite unit resolution, report `invalid_value` and fall back to the
//!   previous declaration or inherited/initial size. `letter-spacing` accepts
//!   signed `px`/`em`/`rem` and `calc()` (viewport units resolve at computed time;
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
//!   `SceneTextStyle.letter_spacing`. `word-spacing` accepts the same syntax,
//!   typing, diagnostics, calc context, and inherited computed pixels;
//!   initial/normal compute to `0px`, and spacing is added only to laid-out
//!   U+0020 word-separator spaces (not spaces generated by tab expansion in
//!   preserved/pre-wrap/pre-line/break-spaces whitespace, non-space break
//!   opportunities, or non-U+0020 characters such as NBSP). Collapsed
//!   whitespace produces a single U+0020 separator that receives spacing;
//!   leading/trailing collapsed whitespace is trimmed. Word spacing applies
//!   across wrapping, alignment, white-space modes, inline
//!   inheritance/override, `overflow-wrap`/`word-break`, UTF-8 scalar
//!   breaks, forced states, and flex/grid/inline-block intrinsic sizing.
//!   `text-indent` accepts the same signed px/em/rem and absolute-unit
//!   `calc()` syntax and typed diagnostics, inheriting as computed pixels
//!   with initial/`normal` = `0px`. It applies as a start-edge margin to
//!   the first formatted line of each inline formatting run of a block
//!   container in normal flow: the first line starts at the content left
//!   edge plus `text-indent` and wraps within `max(0, width - text-indent)`,
//!   while lines after a soft wrap or hard break use the full content
//!   width; negative values shift left and widen the first line. Inline
//!   element overrides do not change the enclosing block's first-line indent,
//!   while inline-block/flex/grid items apply their own inherited or
//!   overridden computed value. Alignment resolves within the indented
//!   first-line box. `text-align: justify` distributes the positive
//!   leftover width of each non-final soft-wrapped line of an inline
//!   formatting run equally across its justifiable collapsed U+0020
//!   word-separator gaps (positive `space_width` between text pieces whose
//!   `white-space` collapses spaces, after the first `text-indent`-adjusted
//!   line box). The final line, lines ended by `<br>` or preserved newlines,
//!   single-word or non-wrapping lines, overflowing lines, and lines with
//!   non-positive leftover stay left-aligned. Preserved whitespace
//!   (`pre`/`pre-wrap`/`break-spaces`), spaces generated by tab expansion,
//!   inline padding/margin/borders, and atomic inline boxes are not
//!   justifiable. Justification changes only glyph and fragment placement
//!   (and emitted line geometry); it never changes intrinsic sizes.
//!   `vertical-align` is non-inherited with initial `baseline`; it accepts
//!   `baseline`, `middle`, `top`, `bottom`, `text-top`, `text-bottom`, `sub`,
//!   `super`, and signed `px`/`em`/`rem`/percentage offsets or `calc()`/`min()`/
//!   `max()`/`clamp()` expressions. Percentages resolve during layout against
//!   the declaring element's own computed line-height in pixels. Malformed,
//!   multiple-token, and unitless non-zero values report `invalid_value`;
//!   unsupported keywords (including CSS-wide `inherit`/`initial`/`unset`),
//!   units, and functions report `unsupported_value`, falling back to the
//!   previous declaration or `baseline`. Offsets accumulate across inline
//!   ancestors and the nearest non-baseline keyword wins. Inline layout applies
//!   deterministic keyword constants (`sub` shifts down 0.2em, `super` shifts
//!   up 0.4em, `middle` aligns the box midpoint to the line baseline plus 0.25em
//!   of the parent font size, and `text-top`/`text-bottom` use 0.8em/0.2em
//!   parent content-area edges) and expands line boxes in a two-pass shift so
//!   text, inline-element fragments, and inline-block atomics move and expand
//!   together; `baseline` rendering stays pixel-identical. Non-baseline values
//!   are baked into materialized placement and emit
//!   `html_materialized_vertical_align_unsupported`, and add approximate
//!   `html.vertical_align` HTML frame semantic parity. Table-cell alignment,
//!   writing modes, and RTL alignment are outside v1.
//! * CSS `text-overflow` v1: non-inherited `text-overflow` (initial `clip`)
//!   accepts case-insensitive single keyword `clip` or `ellipsis`; malformed
//!   and multiple-token non-keyword values report `invalid_value`, while
//!   two-keyword values, CSS-wide keywords, functions, and unknown keywords
//!   report `unsupported_value`, both falling back to the previous declaration
//!   or initial `clip`, and supported values never report
//!   `unsupported_property`. Layout geometry and intrinsics are unchanged and
//!   default/`clip` output stays pixel-identical. Single-line ellipsis applies
//!   to block containers with `overflow: hidden` and `white-space: nowrap`/
//!   `pre` whose inline content is single-line LTR text/inline runs; blocks
//!   with `<br>`, multi-line text, nested blocks, inline-block/flex/grid or
//!   replaced children, or out-of-flow descendants are skipped (clip-like).
//!   `plan_text_overflow` deterministically fits laid-out fragments with the
//!   0.01px layout tolerance, keeps the longest UTF-8 scalar-boundary prefix
//!   plus a U+2026 ellipsis at the first overflowing fragment, drops later
//!   fragments, and falls back to a clip-like prefix when the ellipsis does not
//!   fit; non-finite positions/content edges leave fragments unchanged.
//!   Materialized HTML text nodes bake the truncated text and emit
//!   `html_materialized_text_overflow_unsupported` once per truncated run;
//!   HTML frame semantic export emits computed non-default `text-overflow`
//!   CSS, trims line text/width to baked truncation, keeps full text where v1
//!   does not apply, and adds approximate `html.text_overflow` parity.
//!   Multi-line, RTL/bidi, two-value, and `fade` are outside v1.
//! * CSS `float` and `clear` v1: non-inherited `float` (initial `none`)
//!   accepts case-insensitive `none`/`left`/`right`; non-inherited `clear`
//!   (initial `none`) accepts `none`/`left`/`right`/`both`. Empty, malformed,
//!   and multiple-token non-keyword values report `invalid_value`; two-keyword
//!   values, CSS-wide keywords, functions, and unknown keywords (including
//!   `inline-start`/`inline-end`) report `unsupported_value`; both fall back
//!   to the previous declaration or initial value, and supported values never
//!   report `unsupported_property`. Duplicate declarations, `!important`,
//!   specificity, `var()`, and forced states use the existing cascade. Layout
//!   v1 applies floats only to block-level non-table/non-replaced boxes
//!   (`Display::Block`) in normal block formatting contexts of
//!   `Display::Block` containers: floats are out of flow; auto width uses
//!   deterministic shrink-to-fit `min(max-content, available width)` bounded
//!   below by min-content (clamped by min/max width; definite widths, margins,
//!   borders, and padding use normal box sizing); the margin box is placed
//!   against the left/right containing-block content edge at the current block
//!   position, stacking same-side floats side by side when they fit or dropping
//!   below the tallest overlapping previous float, and left/right floats may
//!   coexist without overlap. Floats do not expand the parent's auto height;
//!   floats declared in a nested block are scoped to that layout flow (they
//!   affect lines and clear within it, not following siblings outside), and
//!   floats inside a floated box use an isolated float context. Following
//!   in-flow inline line boxes in the same container are narrowed and shifted
//!   to avoid active floats overlapping their vertical band, advancing below
//!   the float when no horizontal space remains; `<br>` starts another
//!   float-avoiding line. `clear: left`/`right`/`both` moves in-flow
//!   block-level boxes (and floats with `clear`) below the bottom edge of
//!   matching active preceding floats in the same context. `float`/`clear`
//!   on flex/grid items or containers, inline formatting contexts, out-of-flow
//!   (`position: absolute/fixed`) boxes, and table/replaced elements is
//!   ignored with `layout_fallback` diagnostics and keeps normal flow
//!   (block-level `clear` on unsupported boxes is ignored). Deterministic
//!   limits: 64 floats per layout flow, 256 active floats across nested flows,
//!   1,000,000 px maximum outer width/height, and 128 placement attempts per
//!   float; over-limit or non-finite floats emit `layout_fallback` and fall
//!   back to normal flow. Default `none` rendering stays pixel-identical.
//!   Materialized HTML nodes use the computed layout boxes for floated and
//!   cleared elements; HTML frame semantic export emits computed non-default
//!   `float`/`clear` CSS on flattened elements and adds approximate
//!   `html.float`/`html.clear` parity. Browser float/clear interactions
//!   beyond this subset (inline formatting contexts, flex/grid, nested
//!   formatting contexts, BFC height expansion, margin collapsing,
//!   `inline-start`/`inline-end`, two-keyword values) are outside v1.
//! * CSS `list-style` and list markers v1: inherited `list-style-type`
//!   (initial `disc`; `none`/`disc`/`circle`/`square`/`decimal`/
//!   `decimal-leading-zero`/`lower-alpha`/`upper-alpha`/`lower-latin`/
//!   `upper-latin`/`lower-roman`/`upper-roman`, with Latin aliases normalized
//!   to alpha), inherited `list-style-position` (initial `outside`;
//!   `inside`/`outside`), and the `list-style` shorthand (omitted components
//!   reset to initial; duplicate/conflicting components are invalid). Empty,
//!   malformed, and multiple-token non-keyword values report `invalid_value`;
//!   CSS-wide keywords, functions, and unknown keywords report
//!   `unsupported_value`; both fall back and supported values never report
//!   `unsupported_property`. UA defaults give `ul` disc/circle/square by
//!   nested `ul` depth and `ol` decimal, overridden by author cascade.
//!   Deterministic per-parent counters start at 1 and honor `ol start` and
//!   direct-`ol` `li value`; `ol reversed` warns and numbers forward. Marker
//!   text uses U+2022/U+25E6/U+25AA bullets or `"{n}."`,
//!   `"{:02}."`/`"-{:02}."` (negative leading zero), alphabetic
//!   (a..z, aa..; out-of-range falls back to decimal), and Roman
//!   (`1..=3999`, fallback decimal). Only block `li` direct children of a
//!   normal block container generate markers; unsupported contexts
//!   (non-block `li`, flex/grid or replaced/table contexts, out-of-flow
//!   boxes), non-integer/out-of-range list attributes, and deterministic
//!   limits (32 nested list levels, 10,000 direct items per parent,
//!   `|counter| <= 1,000,000`) emit `layout_fallback` and skip the affected
//!   marker. `display: none` items are skipped from markers/values/counters.
//!   `outside` places the right edge at `principal_left - 0.5*font_size`
//!   (`principal_left` is the `li` border-box left) with baseline at the
//!   first text descendant baseline or `content_y + ascent`, without
//!   changing layout geometry; `inside` prepends a marker piece that
//!   participates in wrapping and propagates into the first eligible block
//!   child (no nested list containers) or standalone line. Markers use the
//!   `li` computed text style with left alignment and zero indent.
//!   Appended/forced-state rendering paints markers with color, opacity,
//!   clipping, and visibility via the shared text renderer; materialization
//!   creates `{group_id}:marker` text nodes with fixed text boxes and
//!   computed position/style; HTML frame semantic export emits non-default
//!   `list-style-type`/`list-style-position` CSS plus separate absolutely
//!   positioned `div[data-part="html-marker"]` elements and approximate
//!   `html.list_style`/`html.text` parity. Non-list output stays
//!   pixel-identical; browser `::marker`, reversed lists, custom counter
//!   styles, and broader counters/formatting contexts are outside v1.
//! * CSS `calc()` v1 and math functions: case-insensitive `calc()`, `min()`,
//!   `max()`, and `clamp()` with nested parentheses and nested
//!   `calc()`/math functions, unary `+`/`-`, binary `+`, `-`, `*`, `/`
//!   (standard precedence; binary `+`/`-` require whitespace around them),
//!   decimal and exponent numbers. Operands accept `px`, `%`, `em`, `rem`,
//!   `vw`, `vh` and unitless numbers where valid; `vw`/`vh` resolve against
//!   the compile viewport, `em`/`rem` against the computed font context, and
//!   length+percentage expressions defer to layout (`Dimension::Calc`).
//!   `min()`/`max()` take one or more comma-separated arguments and
//!   `clamp()` takes exactly three (minimum, value, maximum); all arguments
//!   must be lengths or all numbers (mixing number and length types is
//!   rejected). Collapsible expressions (single arguments, equal-slope or
//!   dominating arguments, and linear `px`+`%` forms) collapse to
//!   `Dimension::Px`/`Dimension::Percent`/`Dimension::Calc`; remaining
//!   layout-dependent length expressions stay deferred as `Dimension::Math`
//!   and evaluate deterministically against the layout base.
//!   Supported properties: `width`, `height`, `min-width`, `max-width`,
//!   `min-height`, `max-height`, `margin`/`padding` longhands and shorthands,
//!   `top`/`right`/`bottom`/`left` longhands and the `inset` shorthand
//!   (one to four CSS side values expand to top/right/bottom/left and accept
//!   the same `auto`, length, percentage, `calc()`, and math-function
//!   values), `font-size`, `line-height` (length or
//!   number), border radius longhands and shorthand, `gap`/`row-gap`/
//!   `column-gap`, `flex-basis` and the basis part of `flex`, `translate()`/
//!   `translateX()`/`translateY()` length arguments, border width longhands/
//!   shorthands (absolute units only), `letter-spacing`, `word-spacing`, and
//!   `text-indent` (signed absolute lengths; percentages rejected, including
//!   inside `calc()` and math functions),
//!   `grid-template-columns`/`grid-template-rows` and
//!   `grid-auto-columns`/`grid-auto-rows` track sizes,
//!   `background-position`, `background-size`, `background-origin`,
//!   `background-clip`, and `font` shorthand size/line-height.
//!   `var()` substitutes before value parsing, so cascade variables and
//!   fallbacks work inside `calc()` and math functions. Wrong argument counts
//!   or types, unsupported functions/units, malformed expressions, division by
//!   zero, and non-finite/overflowing results emit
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
//!   full browser float/clear layout beyond the documented float/clear v1
//!   subset (see above), \`position: sticky\`, pseudo-elements, and
//!   \`:not\`/\`:is\`/\`:has\` are unsupported and diagnosed.
//!   Outside math functions (\`calc()\`, \`min()\`, \`max()\`, \`clamp()\`),
//!   plain \`vw\`/\`vh\` remain unsupported, as do trigonometry, \`env()\`,
//!   \`attr()\`, other units (\`ch\`, \`ex\`, \`vmin\`, \`vmax\`, \`cm\`,
//!   \`mm\`, \`in\`, \`pt\`), and math functions in
//!   colors, shadows, gradients, opacity, \`flex-grow\`/\`flex-shrink\`, or
//!   other non-listed properties. \`currentColor\` resolves against the element's final cascaded
//!   \`color\` for every supported color property.
//! * Margin collapsing is not implemented. Percentage padding and margins
//!   resolve against the containing block width; percentage heights only
//!   resolve when the containing block height is definite.
//! * Relative percentage insets resolve against the nearest block-container
//!   ancestor's content box; vertical percentages behave as \`auto\` when that
//!   containing block height is indefinite.
//! * Percentage \`line-height\` computes to a pixel length against the element's
//!   font size; unitless \`line-height\` remains an inherited multiplier.
//! * \`letter-spacing\`, \`word-spacing\`, and \`text-indent\` percentages (even
//!   inside \`calc()\`), unsupported units/keywords/functions, and CSS-wide
//!   \`inherit\`/\`initial\`/\`unset\` are unsupported and fall back with typed
//!   diagnostics. \`letter-spacing\` applies to every measured Unicode
//!   scalar/glyph advance including the final one and is included in line
//!   width, so counter-kerned or ligature/multi-glyph cluster shaping and
//!   trailing spacing can differ from browsers. \`word-spacing\` applies only
//!   to laid-out U+0020 word-separator spaces; spaces generated by 8-column
//!   tab expansion use the base space advance without word spacing, and tab
//!   stops use that base advance. Trailing preserved spaces include their
//!   spacing in line width. Extremely negative spacing can collapse or invert
//!   advances, and space measurement for word spacing/tab stops uses a
//!   deterministic finite half-font-size fallback when the measured space
//!   advance is non-positive or non-finite. Each tab expands to at most eight
//!   base space advances; non-finite space/tab width overflow uses a finite
//!   deterministic stop instead of unbounded expansion. `text-indent` is
//!   always applied from the left/start edge (no RTL indentation), percentage
//!   indents are unsupported, out-of-flow descendants split inline runs in the
//!   layout engine so an inline run after an out-of-flow child restarts
//!   first-line indentation, and intrinsic width/height estimates add the
//!   indent for inline-only content and adjust first-line soft-wrap counts
//!   rather than simulating full multi-child inline flow. Justification applies
//!   only to lines soft-wrapped inside the same inline formatting run; explicit
//!   `<br>` and preserved newlines break runs and those lines are not
//!   justified, preserved U+0020 spaces inside preserved white-space chunks do
//!   not receive justification expansion, and justified lines never redistribute
//!   leading or trailing collapsed whitespace.
//! * Each text node is a single box whose fragments span lines; inline element
//!   boxes are represented by one union box plus per-line fragments.
//! * Grid auto-flow v1 implements only the documented row/column sparse/dense
//!   subset with its deterministic 10,000-track limits and warning/fallback
//!   diagnostics; subgrid and other grid auto-flow features are not modeled.
//!   Grid item alignment v1 is documented in the CSS grid item alignment bullet
//!   above; `justify-content: stretch` still does not stretch auto columns.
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
        if !self.root_font_size.is_finite()
            || self.root_font_size <= 0.0
            || self.root_font_size > css::values::MAX_FONT_SIZE
        {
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
pub use css::calc::{MathExpr, MathFunction};
pub use css::values::{
    is_supported_property, parse_declared_value, PropertyId, PropertyValue, ValueContext,
    MAX_FONT_SIZE,
};
pub use css::{Declaration, Keyframe, KeyframeDeclaration, Keyframes, Rule, Stylesheet};
pub use diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity, SourceLocation};
pub use dom::{Attribute, Dom, DomNode, DomPath, NodeId, NodeKind, SceneId};
pub use error::{CompileError, ValueError, ValueErrorKind};
pub use layout::{
    BoxId, BoxKind, DeterministicTextMeasurer, LayoutBox, LayoutTree, ListMarker, TextLine,
    TextMeasurer, TextMetrics, TextRun,
};
pub use state::{ForcedStates, InteractionState, ResolvedStates, StateSet};
pub use style::{
    AlignContent, AlignItems, AlignSelf, AnimationDirection, AnimationFillMode, AnimationSpec,
    BackgroundBox, BackgroundClip, BackgroundEdge, BackgroundImage, BackgroundOrigin,
    BackgroundPosition, BackgroundPositionComponent, BackgroundRepeat, BackgroundRepeatAxis,
    BackgroundSize, BorderStyle, BoxShadow, BoxSizing, Clear, ComputedStyle, Corners,
    Dimension, Display,
    Easing, Edges, FlexDirection, FlexWrap, Float, FontStyle, GradientStop, GridArea, GridAutoFlow,
    GridLine, GridPlacement, GridTemplateAreas, IterationCount, JustifyContent, JustifyItems,
    JustifySelf, LineHeight,
    LinearGradient, ListStylePosition, ListStyleType, OutlineStyle,
    Overflow, OverflowWrap, Position, RadialGradient, RadialShape, Radius, Size, TextAlign,
    TextDecoration, TextDecorationLine, TextDecorationStyle, TextDecorationThickness, TextOverflow,
    TextShadow, TextTransform, TextStyle, TextUnderlineOffset, TrackSize, TransformOp, TransitionSpec,
    VerticalAlign, Visibility, WhiteSpace, WordBreak, ZIndex,
};
