---
name: ninocut-editor-cli
description: Author and inspect NinoCut projects through the AI-agent-first JSON CLI node, asset, animation, timeline, effect, mask, gradient, path, and project commands under strict folder-owned sessions.
---

# NinoCut Editor CLI

Use explicit JSON commands instead of hand-editing `project.json`. Every
command supports `--json` and emits one `ninocut.cli/v1` envelope; use
`capabilities --json` for the authoritative command list.

## Sessions are mandatory and folder-owned

Every project/editor/asset/animation/timeline/render/export command requires
an active session ID returned by `session start`. There is no implicit
session. Start in an existing folder; state and snapshots live under
`<folder>/.ninocut/`.

```pwsh
ninocut session start --folder .\work --label edit-1 --json
ninocut project create "Demo" --session-id <ID> --json
ninocut project info --session-id <ID> --json
ninocut project update --session-id <ID> --name "Demo 2" --width 1080 --height 1920 --fps 30 --background "#101820" --json
ninocut project validate --session-id <ID> --json
```

Paths passed as project, asset source, `--markup-file`, `--metadata-file`,
`--commands-file`, or output must stay inside the session folder. Project
writes are atomic and notify the session watcher. Stop with
`session stop --id <ID> --json`.

## Assets, nodes, masks, and gradients

```pwsh
ninocut asset import .\logo.png --id logo --session-id <ID> --json
ninocut asset list --session-id <ID> --json
ninocut node create --kind group --id root --session-id <ID> --json
ninocut node create --kind rect --id card --parent root --size 320,180 --position 80,60 --fill "#1d3557" --corner-radius 16 --session-id <ID> --json
ninocut node create --kind image --id logo --parent root --asset logo --size 120,120 --fit contain --session-id <ID> --json
ninocut node create --kind text --id title --parent root --content "Hello" --font-size 48 --font-weight 700 --text-color "#ffffff" --position 80,280 --session-id <ID> --json
ninocut node mask add card --id focus --shape ellipse --center 160,90 --radii 140,70 --feather 8 --mode add --session-id <ID> --json
ninocut node mask update card --id focus --invert true --session-id <ID> --json
ninocut node mask list card --session-id <ID> --json
ninocut node update card --clear-fill --fill-gradient-kind linear --fill-gradient-angle 90 --fill-gradient-stop "#ff0000@0" --fill-gradient-stop "#0000ff@1" --session-id <ID> --json
ninocut node update card --stroke-gradient-kind radial --stroke-gradient-center 20,20 --stroke-gradient-width 4 --stroke-gradient-stop "#00ff00@0" --stroke-gradient-stop "#000000@1" --session-id <ID> --json
```

- Masks support `rect`, `ellipse`, and `polygon` via flags or
  `--shape-json`; fields include enabled, mode add/subtract/intersect,
  feather, invert, opacity, and mask transform flags.
- Gradients support JSON (`--fill-gradient JSON`,
  `--stroke-gradient JSON`) or structured flags with kind, angle or radial
  shape/center, width for strokes, and repeatable `--*-gradient-stop
  #color[@position]`. Solid and gradient paint on the same slot are mutually
  exclusive; clear the other with `--clear-fill`/`--clear-fill-gradient` or
  `--clear-stroke`/`--clear-stroke-gradient`.
- `node show ID` and `node bounds ID` expose bounds/effective properties,
  masks and `mask_count`. Use `node update`, `node tree`, `node delete`,
  `node duplicate --new-id ID2`, `node reparent`, and `node reorder`.

## Vector paths

```pwsh
ninocut node create --kind path --id tri --commands '[{"cmd":"move_to","to":{"x":0,"y":0}},{"cmd":"line_to","to":{"x":40,"y":0}},{"cmd":"line_to","to":{"x":20,"y":30}},{"cmd":"close"}]' --closed true --fill-rule even_odd --fill "#ffffff" --session-id <ID> --json
ninocut node update tri --commands-file commands.json --closed false --session-id <ID> --json
```

Commands are `move_to`, `line_to`, `cubic_to` (`control1`,`control2`,`to`),
and `close`; polygons/stars are move/line sequences. `--commands-file` must
be UTF-8 inside the session folder.

## Effects and HTML states

- `node effect add card --type blur --radius 4 --session-id <ID> --json`
- `node effect add card --type shadow --color "#000000" --offset 2,3 --blur 6 --session-id <ID> --json`
- `node effect add card --type color_adjust --brightness 1.1 --contrast 1.05 --saturation 1.2 --session-id <ID> --json`
- `node effect add card --type glow --color "#66ccff" --radius 10 --intensity 1.5 --session-id <ID> --json`
- `node effect update ID --index N ...`, `node effect remove`, `node effect list`.
- `node create --kind html --id hero --markup-file scene.html --size 320,180 --session-id <ID> --json`
- `project state --node hero --element card --state hover --session-id <ID> --json`
- `project state --list --node hero --session-id <ID> --json`

## Animation and timeline

```pwsh
ninocut animation clip add card --id pulse --duration-frames 30 --session-id <ID> --json
ninocut animation channel add card pulse --path generic.bool:mask.focus.enabled --frame 0 --value true --easing step --session-id <ID> --json
ninocut animation channel add card pulse --path generic.scalar:mask.focus.opacity --frame 0 --value 0 --session-id <ID> --json
ninocut animation keyframe add card pulse --path generic.scalar:mask.focus.opacity --frame 15 --value 1 --session-id <ID> --json
ninocut animation keyframe list card pulse --session-id <ID> --json

ninocut timeline set-duration --duration 2 --session-id <ID> --json
ninocut timeline track add --id audio.main --kind audio --gain 0.8 --pan -0.2 --session-id <ID> --json
ninocut timeline clip add audio.main --id intro --kind audio --asset voice --start 0 --duration 2 --gain 0.9 --fade-in 0.1 --fade-out 0.2 --transition-in-kind slide --transition-in-duration 0.1 --session-id <ID> --json
ninocut timeline transition set intro --edge out --kind dip_to_color --duration 0.2 --session-id <ID> --json
ninocut timeline marker add --frame 15 --name "hook" --session-id <ID> --json
ninocut timeline info --session-id <ID> --json
```

Time flags accept rational seconds (`1/2`) or decimals; frame flags
(`--frame`, `--start-frame`, `--duration-frames`, `--fade-in-frames`, etc.)
convert with the project or timeline frame rate. Generic animation paths are
`generic.scalar:<name>`, `generic.color:<name>`,
`generic.transform:<name>`, and `generic.bool:<name>`; documented M19 names
cover `mask.<id>.*`, `gradient.*`, `stroke.gradient.*`, and
`effect.<index>.*` (see `docs/editor-cli.md`). Timeline transitions support
`cross_dissolve`, `fade`, `wipe`, `slide`, and `dip_to_color`. Timeline MP4
rendering mixes audio with clip/track gain, track pan and solo, and clip fades.

## Export, validation, and rules

- `project export-html --output frame.html --frame 0 --fps 30 --backend cpu --session-id <ID> --json`
  exports the current frame as inert standalone HTML with parity metadata and
  per-node raster fallback; output must stay inside the session folder.
- Run `project validate --session-id <ID> --json` after edits; fix every
  `severity: "error"` diagnostic. Warnings such as `unused_asset` are
  informational.
- Use `checkpoint create|list|restore|compare` with `--session-id` as the only
  history mechanism; checkpoints store scene snapshots.
