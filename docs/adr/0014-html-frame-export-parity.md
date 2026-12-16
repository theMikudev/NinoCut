# ADR 0014: HTML frame export and parity reporting

- Status: implemented (M18). `SceneRenderer::export_html_frame`, `project export-html --frame/--fps/--backend`, per-node parity reporting, JSON metadata comments, `schemas/html-frame-export.schema.json`, tests, docs, and `skills/html-scenes` are in place. Browser screenshot byte-parity is not claimed or verified.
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
   bounds. A whole-frame bitmap is never embedded.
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
