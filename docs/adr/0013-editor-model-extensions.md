# ADR 0013: Normal-editor scene and timeline model extensions

- Status: accepted (post-1.0 editor engine work)
- Date: 2026-12-16
- Source: editor-engine feature request (engine primitives for a complete
  normal-editor feature set)

## Context

NinoCut's scene and timeline models already cover groups, rects, ellipses,
images, text, video, HTML, glTF meshes, solid fills/strokes, blur/shadow
effects, keyframe animation, transitions, and timeline tracks. A normal editor
also needs node masks, native gradient paints, vector path/polygon geometry,
richer post effects, clip fades, track gain/pan/solo, additional transitions,
and a way to animate the new parameters.

The additions must stay additive under `ninocut.scene/v1`,
`ninocut.project/v1`, and the animation/timeline JSON shapes. Existing scene
and project documents must deserialize unchanged, and serializing an unchanged
old document must keep producing the same bytes (and therefore the same scene
content hash). All rendering stays deterministic, headless, and CPU-reference
based; unsupported GPU features continue to route through the documented
`gpu_cpu_fallback` path.

## Decision

### 1. Node masks

Add an optional `masks` array to every node. It is omitted when empty, so old
node JSON is byte-identical.

```json
"masks": [
  {
    "id": "focus",
    "name": "Focus",
    "enabled": true,
    "shape": { "type": "ellipse", "center": { "x": 50, "y": 50 }, "radii": { "x": 40, "y": 25 } },
    "transform": { "position": { "x": 0, "y": 0, "z": 0 }, "rotation": { "x": 0, "y": 0, "z": 0 }, "scale": { "x": 1, "y": 1, "z": 1 }, "anchor": { "x": 0, "y": 0 } },
    "feather": 4.0,
    "invert": false,
    "opacity": 1.0,
    "mode": "add"
  }
]
```

- `id` is a validated stable identifier (same alphabet as node IDs) and must
  be unique within the node (maximum 64 masks per node).
- `shape` is an internally tagged union:
  - `{"type":"rect","x":0,"y":0,"width":100,"height":50,"corner_radius":0}`
  - `{"type":"ellipse","center":{"x":50,"y":25},"radii":{"x":50,"y":25}}`
  - `{"type":"polygon","points":[{"x":0,"y":0},{"x":100,"y":0},{"x":50,"y":80}]}`
    (3..=4096 finite points, closed implicitly).
- Shapes are in node-local pixels, the same coordinate space as
  `Node::local_bounds()`. `mask.transform` is applied to the mask shape using
  the existing anchor-bounds transform rule (anchor is normalized against the
  mask shape bounding box; rotation.z and scale.x/y apply; position translates).
- `feather` is a non-negative distance in mask-shape local pixels. Coverage is
  `clamp(0.5 - d / feather, 0, 1)` for `feather > 0` and
  `clamp(0.5 - d, 0, 1)` for `feather == 0`, where `d` is the signed distance
  (negative inside). `invert` replaces coverage with `1 - coverage`, then
  coverage is multiplied by `opacity` (0..=1). Disabled masks are skipped.
- Enabled masks combine in declaration order. The first enabled mask
  initializes the node mask alpha; each later mask combines as:
  - `add` (default): `a = a + m * (1 - a)`
  - `subtract`: `a = a * (1 - m)`
  - `intersect`: `a = a * m`
  With no enabled masks the node mask is 1.0.
- Rendering: masks multiply the node's composed alpha in node-local geometry,
  before node effects are applied. Leaf nodes attach masks directly to their
  paint layer/group, preserving blend/opacity semantics. Nodes that also have
  children (for example masked groups) paint their own content and subtree into
  an isolated paint group, apply the mask, and composite that group normally;
  this is documented isolation semantics.
- Animation: `mask.<id>.opacity` (scalar), `mask.<id>.feather` (scalar),
  `mask.<id>.invert` (bool), `mask.<id>.enabled` (bool) and
  `mask.<id>.transform` (transform) use the generic animation channel names
  below.
- GPU: `Layer` masks require CPU fallback and report `gpu_cpu_fallback` on a
  GPU-selected renderer, like paint groups.

### 2. Native gradients

Solid `material.fill` and `material.stroke` keep their exact existing JSON
and Rust types. Add optional `fill_gradient` and `stroke_gradient` fields to
the material (omitted when absent, so old material JSON is unchanged):

```json
"material": {
  "fill_gradient": {
    "kind": "linear",
    "angle_deg": 90.0,
    "stops": [
      { "color": { "r": 1, "g": 0, "b": 0, "a": 1 }, "position": 0.0 },
      { "color": { "r": 0, "g": 0, "b": 1, "a": 1 }, "position": 1.0 }
    ]
  },
  "stroke": { "color": { "r": 1, "g": 1, "b": 1, "a": 1 }, "width": 4.0 }
}
```

- `kind` is `"linear"` with `angle_deg` (CSS convention: 0deg points up,
  90deg points right) or `"radial"` with `shape` (`"circle"` or
  `"ellipse"`) and `center` in node-local pixels relative to the content
  box top-left (farthest-corner sizing, identical to the existing HTML gradient
  implementation).
- `stops` has 2..=256 stops. Each stop has a linear working-space straight
  alpha color and an optional position in 0..=1; absent positions are
  auto-distributed exactly like CSS gradients. Specified positions must be
  non-decreasing and finite. Interpolation is premultiplied linear and matches
  the existing HTML gradient renderer.
- `stroke_gradient` is `{ "width": 4.0, "gradient": <gradient> }`. Both
  gradients render for rect, ellipse, and path nodes: fills follow the shape
  outline; strokes use the existing inside-stroke model for rect/ellipse and
  the centered round stroke model for paths.
- A material may not set both `fill` and `fill_gradient`, or both `stroke`
  and `stroke_gradient`; validation rejects the ambiguity.
- Animation names: `gradient.angle` (scalar, linear fill gradient),
  `gradient.stop.<i>.color` (color), `gradient.stop.<i>.position`
  (scalar), and the same three names prefixed with `stroke.` for the stroke
  gradient. `FillColor` continues to animate solid fills and is ignored when
  a fill gradient is present.
- GPU: gradient layers (existing and new) fall back to the CPU reference with
  `gpu_cpu_fallback`.

### 3. Vector path node

Add `NodeKind::Path` serialized as `"kind":"path"`:

```json
{
  "kind": "path",
  "commands": [
    { "cmd": "move_to", "to": { "x": 0, "y": 0 } },
    { "cmd": "line_to", "to": { "x": 120, "y": 0 } },
    { "cmd": "cubic_to", "control1": { "x": 160, "y": 0 }, "control2": { "x": 160, "y": 80 }, "to": { "x": 120, "y": 80 } },
    { "cmd": "close" }
  ],
  "closed": false,
  "fill_rule": "non_zero"
}
```

- Commands are `move_to`, `line_to`, `cubic_to` (two controls and end), and
  `close`. Commands are limited to 4096 entries; the first command must be
  `move_to`, drawing commands require an active subpath, all coordinates must
  be finite, and at least one drawing command is required. Polygon and star
  shapes are authored as move/line sequences (optionally with `close`).
- Cubic segments are flattened deterministically with a fixed 16 segments per
  curve. Exposed helpers `flatten_path` and `FlattenedPath::bounds` are the
  single source of truth for rendering and bounds.
- Geometry coordinates are node-local pixels with their own intrinsic bounding
  box. `Node::intrinsic_bounds()` returns that box and `Node::local_bounds()`
  applies the node anchor exactly like other kinds (the box is shifted by the
  anchor). `world_bounds`/`scene_bounds` work unchanged.
- Fills always close contours for point-in-polygon coverage (nonzero winding by
  default, or even-odd via `fill_rule`); open subpaths are only open for
  stroking when `closed` is false. The `closed` flag closes every open subpath
  for stroking, and an explicit `close` closes its own subpath. Fills use
  anti-aliased signed-distance coverage based on the nearest edge. Strokes are
  centered on the outline with half-width on each side and round caps/joins
  (nearest-segment distance); stroke width 0 draws no stroke. Solid and
  gradient materials both render.
- Path nodes are non-interactive pure geometry: they reference no assets and
  cannot access the network, files, or scripts. `scene_to_html` emits an inert
  marker element with `data-unsupported="path"` and a diagnostic comment.
- GPU: path layers require CPU fallback with `gpu_cpu_fallback`.

### 4. Richer effects

Add two `Effect` variants:

```json
{ "type": "color_adjust", "brightness": 1.0, "contrast": 1.0, "saturation": 1.0 }
{ "type": "glow", "color": { "r": 1, "g": 0.8, "b": 0.2, "a": 0.8 }, "radius": 6.0, "intensity": 1.0 }
```

- `color_adjust` parameters are finite and non-negative, neutral at 1.0. The
  CPU implementation operates on the node's offscreen straight-alpha content in
  linear working space, in this order: multiply RGB by `brightness`; apply
  contrast around 0.5 `(c - 0.5) * contrast + 0.5`; apply saturation around
  Rec.709 luma `0.2126 r + 0.7152 g + 0.0722 b`
  `luma + (c - luma) * saturation`; clamp RGB to 0..=1; alpha unchanged.
- `glow` blurs the content alpha with the existing three-pass box kernel
  (`radius` uses the same mapping/clamp as blur/shadow, max
  `MAX_BLUR_RADIUS` = 128 target pixels), tints it with `color` scaled by
  `intensity` (finite, non-negative), and composites the halo behind the
  content. Validation rejects invalid colors, negative/non-finite radius, and
  negative/non-finite intensity. Engine maps clamped radii to a warning.
- Effect order stays declaration order; a glow inserts behind current content
  (like shadow) and color_adjust replaces current content (like blur).
  Both effects run through target-sized offscreen buffers, so bounds expansion
  is conservative (whole target in dirty-bounds helpers) and region rendering
  rejects them with `RegionUnsupported` exactly like blur/shadow.
- Animation names: `effect.<index>.radius` (blur/glow), `effect.<index>.blur`
  (shadow), `effect.<index>.intensity` (glow), `effect.<index>.color`
  (glow/shadow), `effect.<index>.offset_x`/`.offset_y` (shadow), and
  `effect.<index>.brightness`/`.contrast`/`.saturation` (color_adjust), with
  `<index>` the zero-based effect list position.
- GPU: new effects fall back to the CPU reference with `gpu_cpu_fallback`.

### 5. Timeline and audio editing primitives

Additive fields (all omitted from JSON when at their defaults, so existing
timeline/project serialization is unchanged):

- `TimelineClip.fade_in` and `TimelineClip.fade_out`: non-negative rational
  durations, default zero, with `fade_in + fade_out <= duration` (exact
  rational arithmetic). Fades form a linear clip-local envelope: `local /
  fade_in` during fade-in and `(duration - local) / fade_out` during fade-out,
  clamped to 0..=1. The envelope multiplies clip audio gain and visual clip
  opacity sampled by `sample_timeline`. `TimelineClip::fade_gain_at(time)`
  and `fade_gain_at_local_seconds(local_seconds)` expose the same deterministic
  formula.
- `Track.gain` (linear gain, default 1.0, finite non-negative), `Track.pan`
  (balance -1..=1, default 0, finite; center keeps both channels at 1.0, pan
  right scales left by `1 - pan`, pan left scales right by `1 + pan`), and
  `Track.solo` (default false). If any non-muted track of a media kind has
  `solo`, only solo tracks of that kind are sampled/mixed; muted tracks are
  always skipped.
- `TransitionKind` gains `slide` and `dip_to_color`:
  - `slide` translates the overlay horizontally by `(1 - progress) * target
    width` to the right (entering from off-screen right, exiting off-screen
    right as progress falls) and does not multiply opacity.
  - `dip_to_color` fades the clip opacity with progress over an opaque black
    backdrop for the transition duration (no color field is added to
    `Transition`, preserving its existing JSON).
  Existing fade, cross_dissolve, and wipe behavior is unchanged.
- Audio mixing: add `mix_timeline_audio` in `ninocut-engine::timeline` with
  the existing `TIMELINE_AUDIO_SAMPLE_RATE = 48_000` and stereo layout. It
  takes a caller-supplied PCM16 source lookup (the engine stays codec-free),
  validates source format (mono/stereo PCM16, whole frames), resamples
  deterministically with the same linear interpolation as the existing CLI
  pipeline, applies clip gain, track gain, track pan, and per-sample fade
  envelope, sums clips in deterministic track/clip order with per-sample
  clamping to -1..=1, and returns `TimelineAudioMix` (f32 stereo samples,
  `mixed_clips`, warnings) plus a deterministic PCM16 conversion helper.
  Existing speed != 1.0 clips are skipped with a `timeline_audio_speed`
  warning, matching the current mixing behavior. `TimelineClipSample` adds
  `clip_gain`, `track_gain`, `fade_gain`, and `effective_gain`.
- `transition_in`/`transition_out` validation and non-overlap track rules are
  unchanged; new fields are validated in `Timeline::validate`.

### 6. Property animation, schema, and compatibility

- Add `PropertyPath::GenericBool(String)` (tag `generic_bool`, value kind
  bool) additively; existing property paths and JSON are unchanged.
- The renderer now applies documented generic channel names to the node state
  sampled for the frame: `mask.<id>.*`, `effect.<index>.*`,
  `gradient.*`, and `stroke.gradient.*` as listed above, plus
  `GenericBool` for boolean mask flags. Unknown generic names remain inert so
  existing scenes keep their behavior. Values are clamped/validated at apply
  time for deterministic safety (opacity 0..=1, feather/radius/intensity/gains
  non-negative, gradient stop positions 0..=1).
- All new fields are additive under the current schema identifiers
  (`ninocut.scene/v1`, `ninocut.project/v1`, snapshot/checkpoint embedded
  scene). No migration is required: old documents decode with defaults, and
  re-serializing old documents omits empty/absent new fields, preserving their
  canonical JSON and content hashes. New documents require a pre-change reader
  to ignore unknown fields or reject the new kinds/effects; versioned schema
  bumps remain reserved for renames, removals, or semantic changes.
- Unknown object fields continue to be ignored on deserialization, as before;
  `scene.metadata` remains the lossless escape hatch for arbitrary agent data.
- Schemas for scene, project, and checkpoint are updated together so their
  embedded scene definitions stay identical; schema tests construct fixtures
  using every new variant.

## Consequences

- AI agents gain a single deterministic JSON surface for masks, gradients,
  vector geometry, glow/color grading, clip fades, track gain/pan/solo, and two
  new transitions without breaking existing projects or content hashes.
- New rendering features are reference-implemented on CPU; GPU-selected
  renderers report `gpu_cpu_fallback` and produce identical pixels through the
  CPU path. (Existing solid fills/rect/ellipse/image/stroke/text still run on
  the GPU.)
- Native gradient/mask/path data is not round-tripped by `scene_to_html`;
  the export stays inert and emits diagnostics instead of executing content.
- CLI commands that edit these fields are intentionally not added in this
  engine change; the model, schema, validation, sampling, mixing, and render
  paths are complete in the engine crates for the CLI layer to consume.
- `mix_timeline_audio` requires callers to decode assets to PCM16 buffers
  first; the engine remains free of codec/filesystem dependencies in its
  timeline module.
