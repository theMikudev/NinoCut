---
name: ninocut-html-scenes
description: Author native NinoCut scenes from HTML/CSS, understand the supported subset and warnings, and export the current frame as inert HTML with parity metadata.
---

# NinoCut HTML/CSS Scenes

Every project/render/inspect command requires an active session id returned by
`ninocut session start --folder <existing-dir> --json`; pass `--session-id <ID>`
and keep project/media/output paths inside that folder.

HTML/CSS is an authoring bridge to native layers, not a browser. Unsupported
properties appear in render warnings.

Add a `kind: "html"` node to the scene:

```json
{
  "id": "card",
  "transform": {
    "position": { "x": 40.0, "y": 40.0, "z": 0.0 },
    "rotation": { "x": 0.0, "y": 0.0, "z": 0.0 },
    "scale": { "x": 1.0, "y": 1.0, "z": 1.0 },
    "anchor": { "x": 0.0, "y": 0.0 }
  },
  "visible": true,
  "opacity": 1.0,
  "blend_mode": "normal",
  "material": {},
  "effects": [],
  "kind": "html",
  "markup": "<div style='width:320px;height:180px;background:#101820;color:#7ee7b0;font-size:32px;padding:24px'>NinoCut</div>",
  "size": { "x": 320.0, "y": 180.0 }
}
```

`size` is the viewport; layout starts at the node's local origin. The node
transform and opacity apply to the whole document. Each element gets a stable
scene id (`html:<id>` or `html:dom:<path>`).

Supported: HTML parsing; type/class/id/attribute selectors, combinators, basic
pseudo-classes; cascade, specificity, inheritance, `!important`, variables;
block/inline/flex/grid/absolute layout; colors, backgrounds, typography, radius,
opacity, overflow; linear/radial backgrounds, box/text shadows, and CSS
transforms painted around the element center. Text is shaped and rasterized
natively.

Unsupported/unpainted: `@media`, `@import`, `@font-face`, `calc()`, tables,
floats, pseudo-elements, URL images, inset box shadows, dashed/dotted borders,
and borders whose four sides differ, full bidi and line-breaking rules. Uniform
solid borders are painted; nested descendant transforms and inherited text
shadows are approximations. Extracted CSS transitions and keyframes are not
sampled by the renderer; HTML nodes paint their static compiled state.

To turn every HTML box into an addressable native scene node (group +
background rect + text nodes with `html:<id>` IDs), run:

```pwsh
ninocut project materialize-html --session-id <ID> --project project.json --json
```

To force a deterministic interaction style without a mouse:

```pwsh
ninocut project state --session-id <ID> --node html-card --element card --state hover --project project.json --json
ninocut project state --session-id <ID> --node html-card --element card --state hover --clear --project project.json --json
```

Forced states affect static HTML rendering, capture, inspect, and
`project export-html`; they are not applied by `project materialize-html`.
Forcing a child state does not bubble to ancestors.

The embedded JavaScript runtime was removed in M13. `project run-script` is a
typed `not_implemented` stub; use HTML/CSS, native presets, and explicit
interaction states instead.

## Export the current frame as HTML

`project export-html` exports the complete frame at the requested playhead
through the real renderer pipeline (animations, decoded images/videos, HTML
states, fonts, timeline overlays, and the selected backend):

```pwsh
ninocut project export-html --session-id <ID> --project project.json --frame 45 --fps 30 --backend cpu --output .\frame-045.html --json
```

`--frame` defaults to 0; `--fps` defaults to the project fps (30/1 for a bare
scene); `--backend` defaults to `auto`. Use this when an agent needs to read
the current frame's objects, styles, positions, and animation plan rather than
pixels.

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
  fit, video timing, HTML forced states, model/timeline details).

Read the JSON payload's `parity` counts and the per-node `parity.features`.
Classes are `exact`, `approximate`, `raster_fallback`, and `unsupported`:

- **exact:** a feature expected to match at 1:1 CSS pixels, such as an opaque
  pixel-aligned unrounded rectangle or a 1:1 opaque PNG. It is not a browser
  screenshot guarantee.
- **approximate:** semantic DOM/CSS whose browser antialiasing, sRGB
  compositing, text shaping, gradients, or shadows can differ from NinoCut.
- **raster_fallback:** incompatible node content (native text, video, Mesh3D,
  effects, non-normal blend modes, timeline overlays, or HTML with native
  effects/blend) is rendered by NinoCut into a **per-node** PNG tile cropped to
  that node's pixels. The object wrapper, metadata, and comments remain; the
  whole frame is never one image.
- **unsupported:** missing media/3D assets or HTML compile errors painted
  nothing; read `warnings`.

Limits: browser byte-for-byte parity is not verified by offline tests. Native
effects, blend modes, and semi-transparent fallback tiles still depend on
browser compositing; non-normal blend modes use CSS `mix-blend-mode` as an
approximation. For pixel claims, render with `capture --backend cpu` and
compare using `inspect`. For a static scene sketch without frame evaluation,
the legacy engine API `ninocut_engine::scene_to_html` remains available.

Workflow: update the node, render with `--backend cpu`, read `warnings`, fix or
accept documented approximations, export/inspect the frame, and compare with a
reference PNG via `inspect`. Never treat missing backgrounds/borders/gradients
as done; render warnings and export parity metadata name every approximation.
