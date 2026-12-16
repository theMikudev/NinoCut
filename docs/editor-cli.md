# AI Editor CLI

NinoCut exposes the complete currently implemented project, scene, asset,
animation, timeline, and HTML interaction-state model through explicit JSON
CLI commands. Every command accepts the global `--json` flag and emits exactly
one `ninocut.cli/v1` envelope on stdout. `capabilities --json` is the
authoritative command list.

This document describes ADR 0015 as amended for M21. New fields are additive
within the v1 CLI envelope.

## Bundled skills for agents

`ninocut --help` starts with a notice for AI agents:

```text
If you are a AI agent run: ninocut --get-skills --dir "path" for skills.
```

Run `ninocut --get-skills --dir <PATH> [--json]` (no session ID required) to
write the eight bundled skill directories (`<skill>/SKILL.md`) and
`README.md` directly into `<PATH>`, creating the directory if needed. The
JSON payload reports `dir`, `written`, `skills`, and `files`. The
operation is also listed as `get-skills` in `capabilities --json`.

## Sessions and containment

M20/ADR 0016 makes sessions folder-owned and strict: every editor, project,
asset, animation, timeline, render, capture, inspect, checkpoint, and
`project export-html` command requires an active session ID.

```pwsh
ninocut session start --folder .\existing-folder --label edit --json
ninocut project create "Demo" --session-id <ID> --json
```

- `--session-id ID` (returned by `session start`, or `session list`) is
  required on every command below. There is no implicit/current session and no
  legacy no-ID fallback.
- Success payloads include `project` and `session`. Commands without
  `--project` use the session's open project; an explicit `--project FILE`
  must stay inside the session folder.
- Only one live session and one project are allowed per canonical folder;
  state and snapshots live under `<folder>/.ninocut/`.
- Asset import source files, `--markup-file`, `--metadata-file`,
  `--commands-file`, and output files (`project export-html --output`, render
  outputs) must stay inside the active session folder.
- Project writes go through the atomic `Project::save` (temp sibling + fsync +
  rename) and send the session watcher a project-changed notification. Asset
  copies use a temporary file + rename.
- Run `session stop --id <ID>` to flush and end the session.

## Conventions

- **Stable identity**: node, mask, asset, clip, and track IDs are explicit.
  No command generates random IDs or timestamps. Duplicating a subtree requires
  `--new-id`; descendants receive `NEW_ID:ORIGINAL_ID`.
- **Time**: rational seconds `NUM/DEN` or decimal seconds are accepted by
  time flags (`--time`, `--start`, `--duration`, `--source-in`,
  `--source-out`, `--in`, `--out`, transition durations, fade durations).
  Dedicated frame flags (`--frame`, `--start-frame`, `--duration-frames`,
  `--source-in-frame`, `--source-out-frame`, `--in-frame`,
  `--out-frame`, `--new-frame`, `--transition-in-duration-frames`,
  `--transition-out-duration-frames`, `--fade-in-frames`,
  `--fade-out-frames`) convert using the project frame rate, or the timeline
  frame rate for timeline commands.
- **Colors**: `#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa` are converted
  from sRGB into linear working space. JSON output uses the native linear
  `{r,g,b,a}` color object. Gradient JSON also accepts hex strings.
- **Vectors**: `x,y` or `x,y,z` comma-separated finite numbers. JSON point
  values accept `{"x":..,"y":..}`, `[x,y]`, or `"x,y"`.
- **Values**: animation values are typed by the property path: scalar number,
  boolean `true|false`, hex color (or color JSON), `x,y,z` for vec3, and a
  JSON object with optional `position`, `rotation`, `scale`, and `anchor`
  for `transform`.
- **Easing**: `linear`, `step`, or `cubic-bezier:x1,y1,x2,y2`.
- **Bool flags**: use an explicit value, for example `--visible false`,
  `--muted true`, `--locked false`, `--solo true`.
- **Errors**: entity lookup failures return `not_found` (exit 20);
  malformed flags/values return `invalid_argument` (exit 2); conflicting,
  duplicate, missing-session, or out-of-session state returns `invalid_state`
  (exit 30); filesystem errors return `io` (exit 40).

## Node commands

`node create --kind <group|rect|ellipse|image|text|video|html|mesh3d|path>
--id ID [--parent ID] [properties]`

`node update ID [properties]` — transactional; requires at least one flag.
Structural changes use `reparent`, `reorder`, and `duplicate`.

### Common node properties

`--name`, `--position x,y,z`, `--rotation x,y,z`, `--scale x,y,z`,
`--anchor x,y`, `--visible BOOL`, `--opacity 0..1`,
`--blend-mode normal|multiply|screen|add|overlay`.

Material:

- Solid fill: `--fill #hex`, `--clear-fill`.
- Solid stroke: `--stroke-color #hex`, `--stroke-width PX`,
  `--clear-stroke`.
- Gradient fill: `--fill-gradient JSON` or structured
  `--fill-gradient-kind linear|radial`, `--fill-gradient-angle DEG`,
  `--fill-gradient-shape circle|ellipse`, `--fill-gradient-center x,y`,
  and repeatable `--fill-gradient-stop #color[@position]`;
  `--clear-fill-gradient`.
- Gradient stroke: `--stroke-gradient JSON` or structured
  `--stroke-gradient-kind`, `--stroke-gradient-angle`,
  `--stroke-gradient-shape`, `--stroke-gradient-center`,
  `--stroke-gradient-width PX`, and repeatable
  `--stroke-gradient-stop #color[@position]`; `--clear-stroke-gradient`.
- Fill JSON form: `{"kind":"linear","angle":90,"stops":[{"color":"#ff0000","position":0},{"color":"#0000ff","position":1}]}`
  or `{"kind":"radial","shape":"ellipse","center":[10,20],"stops":[...]}`
  (native linear `{r,g,b,a}` colors and `angle_deg` are also accepted).
- Stroke JSON form: `{"width":4,"gradient":{...gradient JSON...}}`.
- Validation rejects both `fill` and `fill_gradient`, and both `stroke` and
  `stroke_gradient`. Pass the corresponding clear flag in the same update to
  swap solid and gradient paint. Gradients require `2..=256` stops with
  non-decreasing positions in `0..=1`.

Kind properties:

- **group**: none.
- **rect**: `--size W,H`, `--corner-radius PX` (uniform), or individual
  `--corner-top-left`, `--corner-top-right`, `--corner-bottom-right`,
  `--corner-bottom-left`.
- **ellipse**: `--size W,H` bounding box (stored as radii W/2,H/2).
- **image**: `--asset ID`, `--size W,H`,
  `--fit contain|cover|fill|none`.
- **text**: `--content TEXT` (alias `--text`), `--font-family`,
  `--font-size`, `--font-weight 1..1000`, `--text-color #hex`,
  `--line-height`, `--letter-spacing`, `--text-align
  left|center|right|justify`, `--max-width` / `--clear-max-width`,
  `--box-size W,H` / `--clear-box`.
- **video**: `--asset ID`, `--size W,H`, `--source-in`/`--source-in-frame`,
  `--source-out`/`--source-out-frame` / `--clear-source-out`,
  `--speed`, `--volume`, `--looped BOOL`.
- **html**: `--markup HTML` or `--markup-file FILE`, `--size W,H`.
  Files are regular UTF-8 files up to 4 MiB inside the active session folder.
- **mesh3d**: `--asset ID`, optional `--size W,H` / `--clear-size`.
- **path**: `--commands JSON` or `--commands-file FILE`, `--closed BOOL`,
  `--fill-rule nonzero|even_odd` (serialized as `non_zero`/`even_odd`). Commands are a non-empty JSON array of
  `{"cmd":"move_to","to":...}`, `{"cmd":"line_to","to":...}`,
  `{"cmd":"cubic_to","control1":...,"control2":...,"to":...}`, and
  `{"cmd":"close"}`; the path must start with `move_to` and contain at least
  one line or cubic command. Polygons and stars are authored as move/line
  sequences. `--commands-file` is size-limited UTF-8 inside the session
  folder. Local/world bounds follow the deterministically flattened path.

### Node masks

`node mask add NODE --id MASK_ID (--shape rect|ellipse|polygon | --shape-json JSON)
[--name NAME] [--enabled BOOL] [--mode add|subtract|intersect] [--feather PX]
[--invert BOOL] [--opacity 0..1] [transform flags]`

- Rect coordinates: `--x`, `--y`, `--width`, `--height`,
  `--corner-radius`.
- Ellipse coordinates: `--center x,y`, `--radii x,y`.
- Polygon coordinates: `--points "[[x,y],...]"` (JSON array of objects/arrays)
  or `--points "x,y;x,y;x,y"`; validated as 3..=4096 finite points.
- `--shape-json` accepts a full shape object such as
  `{"type":"rect","x":0,"y":0,"width":10,"height":10,"corner_radius":2}`,
  `{"type":"ellipse","center":{"x":50,"y":25},"radii":{"x":20,"y":10}}`, or
  `{"type":"polygon","points":[{"x":0,"y":0},...]}`.
- Mask transform flags: `--position x,y,z`, `--rotation x,y,z`,
  `--scale x,y,z`, `--anchor x,y`.
- `node mask update NODE --id MASK_ID [fields]` updates mask metadata,
  transforms, or shape fields (same shape type can be partially updated;
  `--shape`/shape JSON can replace a shape).
- `node mask remove NODE --id MASK_ID` removes one mask and returns it.
- `node mask list NODE` returns `{project, session, node, masks, count}`.
- Duplicate mask IDs return `invalid_state`; unknown nodes/masks return
  `not_found`; malformed coordinates, point counts, opacity, feather, or mode
  return `invalid_argument`.
- `node show` exposes top-level `masks` plus the full `node.masks`, and
  `node bounds` reports `mask_count`.

### Node effects

`node effect add NODE --type <blur|shadow|color_adjust|glow> [fields]`

- `blur`: `--radius PX`.
- `shadow`: `--color #hex --offset x,y --blur PX`.
- `color_adjust`: at least one of `--brightness`, `--contrast`,
  `--saturation` (defaults 1.0; non-negative).
- `glow`: `--color #hex --radius PX [--intensity FACTOR]` (intensity defaults
  1.0; non-negative).

`node effect update NODE --index N [fields]` updates only fields valid for
the existing effect type and preserves unspecified fields.
`node effect remove NODE --index N`, `node effect list NODE`.
Effects are ordered by index and serialized through the native scene model.

### Other node commands

- `node list` — deterministic pre-order with full node objects (includes
  masks, material gradients, path commands, and effects).
- `node show ID` — full node, top-level `masks`, and `bounds`
  (`local_bounds`, `world_bounds`, `visible_world_bounds`,
  `effective_visible`, `effective_opacity`, `ancestors`, `mask_count`).
- `node bounds ID` — bounds/effective properties only.
- `node tree [--node ID]` — nested `{id,name,kind,parent,children,...}`.
- `node delete ID` — removes the node and descendants; returns removed IDs.
- `node duplicate ID --new-id NEW_ID` — deep-copies subtree and its clips.
- `node reparent ID --parent NEW_PARENT [--index N]` or
  `node reparent ID --to-root [--index N]`.
- `node reorder ID --index N`.
- Legacy `project add-node` remains supported, requires the active session
  through the shared project path, and delegates to the shared node creation
  code.

## Project commands

- `project info` — name, schema, fps, dimensions, background and hex,
  metadata, node/root/mask/asset counts, animation counts, HTML state counts,
  timeline summary, scene content hash, file size.
- `project update` — `--name`, `--fps RATE`, `--width`, `--height`,
  `--background #hex`, `--metadata JSON` or `--metadata-file FILE`
  (session-contained; replaces scene metadata with a JSON object), or
  `--clear-metadata`.
- `project validate` — returns `ok: true` once the session and project file
  resolve; payload is `{project, session, valid, errors, warnings,
  diagnostics}`. Diagnostic objects contain `severity`, `code`, `message`,
  and optional `asset`, `path`, `node`, `track`, or `clip`. Codes include
  `invalid_json`, `unsupported_schema`, `invalid_project`,
  `invalid_scene`, `invalid_timeline`, `invalid_asset_path`,
  `missing_asset_file`, `asset_not_file`,
  `unsupported_asset_extension`, `invalid_asset_content`,
  `missing_asset_mapping`, `shared_asset_path`, and `unused_asset`.
- `project save` — validates and re-saves atomically; notifies the watcher.
- `project state --node ID --element ELEMENT --state hover` forces a state;
  `--clear [--state S]` clears one or all states on the element.
  `project state --list [--node ID] [--element ID] [--state S]` lists forced
  states in deterministic order (`entries`, `count`, raw `states` map).
- `project export-html` — exports the complete current frame as inert
  standalone HTML through the real renderer pipeline:
  `project export-html --output FILE [--project FILE] [--frame N] [--fps RATE]
  [--backend auto|cpu|gpu]`. `--frame` defaults to 0, `--fps` to the project
  frame rate, `--backend` to `auto`. Output stays inside the session folder.
  The payload reports `schema: "ninocut.htmlframe/v1"`, `frame`, `fps`,
  rational `time`, dimensions, backend, node/overlay counts, scene hash,
  bytes, parity counts, and warnings. Browser byte-parity is not claimed; read
  per-node parity classes and warnings. The HTML contains no scripts or remote
  URLs.
- `project open`, `project close`, and `project create` follow ADR 0016's
  strict folder/session rules; a session folder holds one project.

## Asset commands

Supported asset extensions: `png`, `glb`, `gltf`, `mp4`, `webm`,
`avi`, `wav`.

- `asset list` — entries with `id`, `path`, `absolute_path`, `kind`,
  `exists`, `size_bytes`, `sha256`, and `references`.
- `asset import SOURCE --id ID [--filename NAME] [--overwrite]` — SOURCE
  must be inside the active session folder. Copies bytes into
  `<project>/assets/<name>` with a temporary file and rename. Default name is
  a sanitized source basename with lowercase extension. Identical existing
  bytes are reused idempotently; different bytes require `--overwrite`.
  Path separators, `..`, hidden names, unsupported extensions, and replacing
  a different mapping for the same ID without `--overwrite` are rejected.
- `asset remove ID [--delete-file] [--force]` — refuses to remove a
  referenced asset without `--force`. `--delete-file` deletes only files
  inside `assets/` that are not shared by another asset ID.
- `asset relink ID --path assets/file.ext` — points an existing ID at an
  existing project-relative file with a supported extension.
- `asset info ID` — entry details and top-level `references`.
- Every asset mutation saves the project atomically and notifies the session
  watcher.

## Animation commands

Clips are attached to scene nodes. Channels require at least one keyframe in
the model, so `animation channel add` creates the channel with its first
keyframe. Keyframes stay sorted by exact rational time and duplicate times are
rejected.

- `animation clip add NODE --id CLIP [--name NAME]
  [--start TIME|--start-frame N] (--duration TIME|--duration-frames N)`
- `animation clip remove NODE CLIP`
- `animation clip list [--node NODE]` — entries `{node, clip}`.
- `animation clip show NODE CLIP`
- `animation channel add NODE CLIP --path PROPERTY
  (--time TIME|--frame N) --value VALUE [--easing E]`
- `animation channel remove NODE CLIP --path PROPERTY`
- `animation channel list NODE CLIP`
- `animation keyframe add NODE CLIP --path PROPERTY
  (--time TIME|--frame N) --value VALUE [--easing E]`
- `animation keyframe update NODE CLIP --path PROPERTY
  (--time TIME|--frame N) [--new-time T|--new-frame N] [--value V]
  [--easing E]`
- `animation keyframe remove NODE CLIP --path PROPERTY
  (--time TIME|--frame N)` — refuses to remove the last keyframe; remove the
  channel instead.
- `animation keyframe list NODE CLIP [--path PROPERTY]`

Property paths: `transform.position`, `transform.rotation`,
`transform.scale`, `opacity`, `visible`, `fill_color`, `transform`,
`generic.scalar:<name>`, `generic.color:<name>`,
`generic.transform:<name>`, and `generic.bool:<name>` (aliases with
underscore/colon letters are accepted, for example `generic_bool:NAME`).
Channel JSON adds `path_text` alongside the native `path` object. Clip/preset
commands remain unchanged.

Documented M19 generic channel names (ADR 0013):

- Masks: `mask.<id>.opacity` and `mask.<id>.feather` (scalar),
  `mask.<id>.invert` and `mask.<id>.enabled` (bool, including
  `generic.bool:`), `mask.<id>.transform` (transform).
- Gradients: `gradient.angle` (scalar, linear fill),
  `gradient.stop.<i>.color` (color), `gradient.stop.<i>.position`
  (scalar), and the same names prefixed with `stroke.gradient.` for stroke
  gradients.
- Effects: `effect.<index>.radius` (blur/glow),
  `effect.<index>.blur` (shadow), `effect.<index>.intensity` (glow),
  `effect.<index>.color` (glow/shadow),
  `effect.<index>.offset_x`/`.offset_y` (shadow), and
  `effect.<index>.brightness`/`.contrast`/`.saturation` (color_adjust).

Unknown generic names remain inert in the engine; scalar/bool values are
validated by type and clamping rules at evaluation time.

## Timeline commands

`timeline info` returns `{exists, timeline, summary}`; `timeline` is null
when absent. `summary` contains frame rate, duration, duration frames, in/out
points, track/clip/marker counts. Full `timeline` includes track
`gain`/`pan`/`solo`, clip `fade_in`/`fade_out`, and all transition kinds.

- `timeline create (--duration TIME|--duration-frames N) [--fps RATE]`
- `timeline set-duration (--duration T|--duration-frames N)` — creates a
  timeline from the project frame rate when none exists.
- `timeline set-in-out [--in T|--in-frame N] [--out T|--out-frame N]
  [--clear-in] [--clear-out]`
- `timeline track add --id ID --kind video|audio|text|group [--name]
  [--muted BOOL] [--locked BOOL] [--gain FACTOR] [--pan -1..1] [--solo BOOL]`
- `timeline track update TRACK [--name] [--muted BOOL] [--locked BOOL]
  [--gain FACTOR] [--pan -1..1] [--solo BOOL]`
- `timeline track remove TRACK`
- `timeline track list`
- `timeline clip add TRACK --id ID --kind video|audio|text|group|image
  [--name] [--asset ID] [--start T|--start-frame N]
  (--duration T|--duration-frames N) [--source-in T|--source-in-frame N]
  [--source-out T|--source-out-frame N] [--speed] [--gain]
  [--fade-in T|--fade-in-frames N] [--fade-out T|--fade-out-frames N]
  [--transition-in-kind K --transition-in-duration T|--transition-in-duration-frames N]
  [--transition-out-kind K --transition-out-duration T|--transition-out-duration-frames N]`
- `timeline clip update CLIP [--track TRACK] [--name] [--kind K]
  [--asset ID|--clear-asset] [--start/--start-frame]
  [--duration/--duration-frames] [--source-in/--source-in-frame]
  [--source-out/--source-out-frame|--clear-source-out] [--speed] [--gain]
  [--fade-in/--fade-in-frames|--clear-fade-in]
  [--fade-out/--fade-out-frames|--clear-fade-out]
  [--transition-in-kind/--transition-in-duration/--transition-in-duration-frames|--clear-transition-in]
  [--transition-out-kind/--transition-out-duration/--transition-out-duration-frames|--clear-transition-out]`
- `timeline clip remove CLIP`
- `timeline clip list [--track TRACK]`
- `timeline transition set CLIP --edge in|out
  --kind cross_dissolve|fade|wipe|slide|dip_to_color
  (--duration T|--duration-frames N)`
- `timeline transition clear CLIP --edge in|out`
- `timeline marker add (--time T|--frame N) [--name NAME]`
- `timeline marker update (--time T|--frame N)
  [--new-time T|--new-frame N] [--name NAME]`
- `timeline marker remove (--time T|--frame N)`
- `timeline marker list`

Timeline mutations operate transactionally on a validated copy; overlapping
clips, out-of-bounds clips/markers, invalid track kinds, pan outside
`-1..=1`, negative gain, fade totals longer than a clip, and invalid
transition durations are rejected with typed errors. Timeline JSON uses the
native optional-field omissions (for example zero fades, unity gain, center
pan, and false solo are omitted).

### Timeline audio mixing

`render start` for an MP4 with a timeline mixes audio through the engine's
deterministic 48 kHz stereo `mix_timeline_audio`:

- Audio clips apply their existing `gain` and linear `fade_in`/`fade_out`
  envelopes.
- Audio tracks apply `gain` and stereo `pan` (linear balance, -1 left,
  +1 right); muted tracks are skipped; when any non-muted audio track is
  soloed, only soloed audio tracks are mixed.
- Clips are summed/clamped deterministically; speed changes other than 1.0
  are skipped with a `timeline_audio_speed` warning. The rendered WAV is
  muxed into native MP4 output.

## History and inspection

Checkpoints remain the only history persistence format:
`checkpoint create --label NAME --session-id <ID>`,
`checkpoint list`, `checkpoint restore <ID>`, and
`checkpoint compare <A> <B>`. They store scene snapshots in the existing
checkpoint schema; no separate project snapshot/history format is introduced.
Use `project info`, `project validate`, `node show`, `node bounds`,
`node tree`, `node mask list`, `node effect list`, `asset info`,
`animation clip show`, `timeline info`, and `project export-html` for
inspection. Checkpoint commands require the active session ID like every other
project command.

## Extension points

The engine model is authoritative. Future engine primitives add their typed
fields to `ninocut-scene`/`ninocut-anim`/`ninocut-engine` first, then
extend `crates/ninocut-cli/src/editor_cli.rs` and the matching module under
`crates/ninocut-cli/src/editor/` with explicit flags/branches. Shared
session/project resolution, time/value/gradient/path parsers, transactional
node update, transactional timeline mutation, atomic persist + watcher
notify, and JSON/human output plumbing keep new commands consistent with
validation, containment, and deterministic output. The CLI runs parsing and
dispatch on a dedicated 16 MiB-stack thread so the growing command surface
stays safe on Windows debug main-thread stacks.
