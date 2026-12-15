---
name: ninocut-html-scenes
description: Author native NinoCut scenes from HTML/CSS and understand the supported subset and warnings.
---

# NinoCut HTML/CSS Scenes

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
transform/opacity apply to the whole document. Each element gets a stable scene
id (`html:<id>` or `html:dom:<path>`).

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
shadows are approximations.
JavaScript can mutate text, color, opacity, display, and visibility, but cannot
create elements or change layout.

To turn every HTML box into an addressable native scene node (group +
background rect + text nodes with `html:<id>` IDs), run:

```pwsh
ninocut project materialize-html --project project.json --json
```

To force a deterministic interaction style without a mouse:

```pwsh
ninocut project state --node html-card --element card --state hover --project project.json --json
ninocut project state --node html-card --element card --state hover --clear --project project.json --json
```

Forced states affect static HTML rendering, capture, and inspect; they are not
applied by `project materialize-html`. Forcing a child state does not bubble to
ancestors.

To run deterministic JavaScript against the materialized nodes:

```pwsh
ninocut project run-script scene.js --project project.json --frame 0 --json
```

Scripts can mutate `textContent`, `style.color`, `style.opacity`, `style.display`,
and `style.visibility`; other DOM mutations are rejected with a typed error.

Workflow: update the node, render with `--backend cpu`, read `warnings`, fix or
accept documented approximations, then compare with a reference PNG via
`inspect`. Never treat missing backgrounds/borders/gradients/transforms as done;
the render warnings name any approximation that remains.