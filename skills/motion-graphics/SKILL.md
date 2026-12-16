---
name: ninocut-motion-graphics
description: Build deterministic 2D motion-graphics scenes in NinoCut with native transforms, animation data, and visual checks.
---

# NinoCut Motion Graphics

Use native scene nodes for motion graphics: groups, rects, ellipses, vector
paths, images, and text, with solid or linear/radial gradient fills and
strokes, node masks, and blur/shadow/glow/color-adjust effects. Keep object
IDs and mask IDs stable.

## Current authoring reality

Scene animation is stored in `ninocut.scene/v1` under `animations` using the
`ninocut-anim` keyframe schema and is fully CLI-authorable with the
`animation clip|channel|keyframe` commands and `node update` /
`node effect` / `node mask` commands. A frame's appearance is evaluated at an
exact rational time, so the same scene and frame always produce the same
pixels on the same build/backend. Masks, gradient stops, and effect
parameters can be animated with `GenericScalar`, `GenericColor`,
`GenericBool`, and `GenericTransform` channels using the names documented in
ADR 0013 (for example `mask.focus.opacity`, `gradient.stop.0.color`,
`effect.0.intensity`).

## Workflow

1. Start a folder-owned session in an existing folder and pass `--session-id <ID>`
   to every command:
   ```pwsh
   ninocut session start --folder .\work --json
   ```
   Build the base layout from rects/text/groups/paths/text with stable IDs,
   explicit sizes, and documented z-order (earlier siblings paint below later
   ones).
2. Add animation with explicit commands (time flags accept `NUM/DEN` or
   frames at the project rate; use linear, step, or cubic-bezier easing):
   ```pwsh
   ninocut animation clip add card --id fade --duration-frames 30 --session-id <ID> --json
   ninocut animation channel add card fade --path opacity --frame 0 --value 0 --session-id <ID> --json
   ninocut animation keyframe add card fade --path opacity --frame 30 --value 1 --session-id <ID> --json
   ninocut node effect add card --type blur --radius 4 --session-id <ID> --json
   ```
   Use `node create`/`node update` for static transforms, fill/stroke,
   corner radii, text styles, and HTML markup; `project add-preset` remains
   available for the native presets. Use checkpoint snapshots before risky
   changes.
3. Preview individual frames:
   Start a session in an existing folder (`session start --folder DIR`) and
   pass `--session-id <ID>` to each command:
   ```pwsh
   ninocut capture --session-id <ID> --project scene.json --frame 0 --output .\frames --backend cpu --json
   ninocut inspect --session-id <ID> --project scene.json --timeline 0:120 --backend cpu --json
   ```
4. Render a range to MP4 and compare key frames against references:
   ```pwsh
   ninocut render start --session-id <ID> --output draft.mp4 --frames 0:120 --fps 30 --quality preview --json
   ninocut inspect --session-id <ID> --frame 30 --reference expected-030.png --backend cpu --json
   ```

## Quality rules

- Prefer `backend=cpu` for reference comparisons; GPU rendering is a separate
  environment.
- Read warnings: unsupported effects/strokes/nodes are not silently rendered.
- Do not promise motion that the current animation schema cannot express.
- Keep the composition within the scene canvas; use inspection bounds to catch
  out-of-frame elements.