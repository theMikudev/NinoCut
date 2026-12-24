# ADR 0014: HTML frame export and parity reporting

- Status: implemented (M18), amended for M19 engine features. `SceneRenderer::export_html_frame`, `SceneRenderer::export_html_frame_with_timeline`, `project export-html --frame/--fps/--backend`, per-node parity reporting, JSON metadata comments, `schemas/html-frame-export.schema.json`, tests, docs, and `skills/html-scenes` are in place. Browser screenshot byte-parity is not claimed or verified.
- Date: 2026-12-16
- Source: user requirement

## Context

Agents can render a frame to PNG and inspect pixel statistics or reference
comparisons, but they cannot read a complete, addressable HTML representation
of the current frame. The existing `project export-html` /
`ninocut_engine::scene_to_html` path emits a static scene sketch: it ignores
the requested frame, animations, media assets, timeline overlays, forced HTML
states, fonts, strokes, effects, blend modes, and unsupported node kinds.

The requested replacement exports the complete current frame as an inert,
standalone HTML document. Every object must remain an individually addressable
HTML element, never one whole-frame screenshot. The document must be useful to
an AI: animated elements carry machine-readable comments with the sampled
values at the exported frame and all keyframes/easing needed to predict later
frames.

NinoCut and browsers do not share pixel algorithms. NinoCut composites in linear
light, uses analytic signed-distance antialiasing, integer three-pass box blur
effects, cosmic-text/swash glyph rasterization, linear-space bilinear image
sampling, and its own glTF software/GPU rasterizer. CSS/SVG text, filters,
gradients, blur, and blend modes therefore cannot be guaranteed byte-identical
to a rendered NinoCut frame.

## Decision

1. Export the current frame through the real renderer/project pipeline. The
   engine entry point is `SceneRenderer::export_html_frame`; the CLI keeps
   `project export-html` and extends it with `--frame` (default 0),
   `--fps`, and `--backend`. The legacy `scene_to_html` Rust API remains
   available for compatibility but is no longer the CLI path.
2. Use a **hybrid per-node raster fallback**. Every scene object and timeline
   overlay gets its own wrapper element with stable `data-node-id` and
   metadata. Shapes, images, and HTML nodes use semantic DOM/CSS built from the
   evaluated scene and the NinoCut HTML compiler layout. Native text nodes,
   video nodes, Mesh3D nodes, and nodes that rely on native effects or
   non-normal blend modes instead contain a per-node PNG tile rendered by
   NinoCut at the target playhead and cropped to that node's opaque pixel
   bounds. Adjustment layers (M34) instead rasterize their affected
   lower-sibling block through the last effective adjustment in that sibling
   scope into one shared scope PNG tile carried by the last adjustment; the
   block's node wrappers stay addressable as metadata-only entries with
   `raster_fallback` parity (`adjustment` and `adjustment_scope`), trading DOM
   editability for pixel fidelity in that block. A whole-frame bitmap is never
   embedded unless one affected scope tile covers the target.
3. Never present approximate output as exact. Each node/feature is classified
   as `exact`, `approximate`, `raster_fallback`, or `unsupported` in
   the node's metadata comment and in the machine-readable export report. The
   CLI JSON payload includes parity counts. Parity classification is a stable,
   extensible list of named features so later mask/gradient/path/effect work can
   refine it without changing the document schema.
4. Emit deterministic metadata comments. A document-level
   `ninocut:frame` comment carries the schema, frame, rational time, fps,
   target size, scene hash, backend, parity counts, and warnings. Each node
   comment carries its evaluated state, geometry/matrices, kind-specific data,
   parity features, and for every attached animation clip all channels,
   keyframes, rational times/frames, values, and easing (including cubic-bezier
   parameters), plus the sampled segment/progress and the merged final values.
   JSON in comments escapes `<`, `>`, `&`, and `--` so comments are valid,
   inject no markup, and survive parsing.
5. Keep the document inert and offline. No scripts, event handlers, remote
   URLs, or raw scene HTML are emitted. Images and per-node tiles are embedded
   as PNG data URIs. HTML nodes are reconstructed from the compiler's laid-out
   boxes, stable `html:*` scene IDs, computed paint data, and escaped text;
   original attributes are not copied.
6. Keep the parity claim honest. `exact` means the feature uses a primitive
   whose geometry and color are expected to match at 1:1 CSS pixels (for
   example an opaque, axis-aligned, integer-pixel unrounded fill); it is not a
   browser byte-parity guarantee. Browser screenshot parity is not verified by
   the offline test suite. Tests verify determinism, metadata/evaluation
   consistency, inertness, element/raster structure, escaping, and parity
   reporting.

## Consequences

- `project export-html` changes from a static scene sketch to a current-frame
  export. This is the requested semantic change; the CLI schema remains
  `ninocut.cli/v1` and the payload is extended additively (frame, fps, time,
  width, height, backend, parity, warnings are added to existing fields).
- Text, 3D, video, native effects, and non-normal blends trade editable CSS
  paint for per-node NinoCut raster tiles, while their wrapper elements,
  attributes, and comments remain addressable and predictive.
- Browser text shaping, linear-light compositing, box-blur semantics, HTML
  gradients/shadows, and fallback-tile alpha compositing remain documented
  approximations. A future browser parity gate would need a pinned browser and
  is not claimed here.
- Export requires the same media decoding, fonts, HTML states, and overlays as
  rendering, so the CLI reuses `MediaContext`, the selected renderer, and the
  project font book. No new runtime dependency is required.

## Amendment: M19 engine model integration

M19 (ADR 0013) added node masks, native material gradients, `path` nodes,
`color_adjust` and `glow` effects, clip fades, track gain/pan/solo,
`slide`/`dip_to_color` transitions, and `GenericBool` animation channels.
The HTML export integrates them without changing the hybrid boundary:

- **Path nodes** are semantic inline SVG `<path>` elements reconstructed from
  the node's commands (cubic segments kept as SVG cubic commands, shifted to
  path-local coordinates), with native solid/gradient fills and round centered
  strokes. They report `semantic_svg` and `approximate` parity for `path`,
  `fill`, `stroke`, and `gradient`; browser cubic flattening, antialiasing,
  and gradient interpolation can differ from NinoCut. Paths with native
  effects, enabled masks (own or ancestor), non-normal blends, or zero-area
  bounds use the existing per-node raster fallback. Empty-material paths are
  classified `empty`/`exact`.
- **Native gradients on rect/ellipse nodes** using `fill_gradient` or
  `stroke_gradient` use per-node raster fallback and feature names
  `fill_gradient` / `stroke_gradient` with
  `raster_fallback` parity rather than browser CSS gradient approximations.
  Evaluated gradient kind, angle/shape/center, stops, and resolved stop
  positions are recorded in node metadata.
- **Masks** always use per-node raster fallback (`masks` feature) when any
  enabled mask affects the node. A masked node with children applies its mask
  to its own content tile and forces each descendant into its own per-node tile
  with `masks_ancestor`; the temporary scene preserves the ancestor group and
  mask chain, so every object remains individually addressable and no whole-
  frame image is created. Disabled masks are recorded in metadata but do not
  force fallback. Animated mask flags (`GenericBool`), opacity/feather
  (`GenericScalar`), and transforms (`GenericTransform`) are reflected in the
  evaluated node metadata.
- **Effects:** `color_adjust` and `glow` join blur/shadow in per-node raster
  fallback. Feature names include the general `effects` plus
  `effect.blur`, `effect.shadow`, `effect.color_adjust`, and `effect.glow`.
  Non-normal blend modes remain `raster_fallback` with an `approximate`
  `blend_mode` feature using CSS `mix-blend-mode`.
- **Animation metadata** includes `GenericBool` and all generic scalar/color/
  transform channels (including mask flags, gradient stop edits, and effect
  parameters) with all keyframes, values, easing, segments, and merged sampled
  values matching `evaluate_node_animations`.
- **Timeline metadata:** `SceneRenderer::export_html_frame_with_timeline`
  accepts an optional `HtmlTimelineMetadata` snapshot (built by
  `HtmlTimelineMetadata::from_timeline`). The CLI constructs it from the
  project timeline and attaches it to the document comment, the report
  (`timeline: Option<HtmlTimelineMetadata>`), and the JSON payload. It records
  tracks (mute, locked, solo, gain, pan, mute/solo inclusion), active video and
  audio clips (start/duration/end, source time, clip gain, track gain, fade-in/
  fade-out durations, sampled fade gain, effective gain, sampled opacity), and
  transition specifications/state. Overlay node comments embed the matching
  clip and track metadata. `slide` translates the rendered overlay tile right
  by `(1 - visible) * target_width` without opacity multiplication;
  `dip_to_color` renders the opaque black backdrop and `opacity * visible`
  overlay into the overlay's per-node tile. Both keep overall
  `raster_fallback` parity with an `approximate` `timeline_transition`
  feature because future timeline frames are not exported.
- **Schema/CLI:** the `ninocut.htmlframe/v1` payload schema adds optional
  `timeline` (object or null). Existing payload fields and node/comment schema
  identifiers are unchanged; no new command or required field is introduced.

## Amendment: audit parity fixes for backdrop blends, motion blur, and QA

- **Root adjustment scope backdrops:** an adjustment scope tile must be rendered
  against the same backdrop as the rasterizer. When a root-level scope contains
  a non-normal composite blend (including a Multiply/Screen/Add/Overlay
  adjustment or lower sibling), the shared scope tile is rendered with the
  scene background as its actual backdrop and marked
  `data-backdrop-baked="true"` plus `backdrop_baked: true` metadata; the root
  container background is emitted transparent so the backdrop is composited
  once. Nested group scopes stay isolated over transparent backdrops exactly
  like the renderer's offscreen group isolation. This preserves pixel parity
  between the scope tile and the NinoCut renderer instead of blending against
  transparent.
- **Active scene motion blur:** HTML frame export currently emits frame-center
  semantic DOM and per-node/scope tiles without temporal subframe accumulation.
  When scene motion blur is active (enabled, shutter > 0, samples > 1), the
  frame report emits warning `motion_blur_html_export_unsupported`, every
  rendered scene node carries `motion_blur: unsupported` parity, and the
  document limitations state the mismatch; raster rendering remains the
  pixel-accurate path. Export never claims exact parity for motion-blurred
  frames.
- **QA honesty:** `project qa` skips confident contrast checks and emits info
  issue `low_contrast_not_evaluated` when an adjustment layer can affect the
  text or its backdrop in any composition scope; ellipse/rounded-rect
  backgrounds must actually contain the text geometry (conservative skip when
  rotated/uncertain); and `text_hold` probes the pre-range frame so visible
  intervals that started before the checked range are skipped instead of being
  misreported as short holds.
