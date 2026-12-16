# ADR 0015: AI-agent-first editor CLI

- Status: accepted (amended for M21)
- Date: 2026-12-16
- Source: user requirement

## Context

The engine already models scene nodes, materials, effects, assets, animation
clips/channels/keyframes, timelines/tracks/clips/transitions/markers, forced
HTML states, project validation, and checkpoints. Agents could only reach a
small subset through the CLI (`project add-node`, `project add-preset`,
`project state`, HTML export/materialization, OTIO import). Everything else
required hand-editing `project.json`, which bypasses validation, atomic
persistence, and session containment.

The target audience is AI agents, not human operators. Agents need explicit,
deterministic arguments, stable IDs, rational/frame time input, a single JSON
envelope, typed errors, machine-readable diagnostics, and a discoverable
capability list. M19/ADR 0013 subsequently extended the engine model with node
masks, native gradients, vector path nodes, glow/color-adjust effects, clip
fades, track gain/pan/solo, slide/dip transitions, GenericBool/generic
channels, and the deterministic timeline audio mixer; M20/ADR 0016 made
sessions folder-owned and strict. This CLI layer must expose all of those
fields and require an active session without losing the legacy-compatible
command surface.

## Decision

### Command surface

Keep the existing `--json` envelope (`ninocut.cli/v1`) and legacy commands.
Add four top-level command groups and extend `project`:

- `node`: create, list, show, bounds, tree, update, delete, duplicate,
  reparent, reorder, `node effect add|update|remove|list` for
  `Blur`/`Shadow`/`ColorAdjust`/`Glow`, and
  `node mask add|update|remove|list` for rect/ellipse/polygon masks with
  transforms, feather, invert, opacity, and combine modes. Material fill/stroke,
  native linear/radial gradient fills/strokes (JSON or structured flags with
  stops/angle/radial shape/center), vector `path` nodes (commands JSON/file,
  closed, fill rule), and text style changes are explicit update flags
  (including clear flags).
- `project`: add `info`, `update`, `validate`, and `save`; extend
  `project state` with `--list` while keeping force/clear behavior. Legacy
  `project add-node` delegates to the shared node creation path.
- `asset`: list, import, remove, relink, info. Imports copy bytes into
  `<project>/assets/<sanitized-name>` using a temporary file and rename,
  reject path traversal/unsupported extensions, are idempotent for identical
  bytes, and refuse to overwrite different bytes unless `--overwrite` is
  explicit. Supported existing asset extensions are `png`, `glb`, `gltf`,
  `mp4`, `webm`, `avi`, and `wav`.
- `animation`: clip add/remove/list/show, channel add/remove/list, and
  keyframe add/update/remove/list over `PropertyPath` and `AnimValue`.
  Channels are created atomically with their first keyframe because the model
  rejects empty channels. Keyframes remain sorted and unique in time.
- `timeline`: info, create, set-duration, set-in-out, track
  add/update/remove/list (including gain/pan/solo), clip
  add/update/remove/list (including fade_in/fade_out), transition set/clear
  (cross_dissolve/fade/wipe/slide/dip_to_color), and marker
  add/update/remove/list. Mutations are transactional against
  `Timeline::validate`; clip updates can also move a clip to another track.
  The CLI MP4 timeline audio path delegates to
  `ninocut-engine::mix_timeline_audio`, honoring clip/track gain, track pan and
  solo, and clip fade envelopes.

Command names are stable public interfaces. Handler implementations live in
new modules under `crates/ninocut-cli/src/editor/`; `cli.rs` and `main.rs`
only register the new subcommands and dispatch into the module.

### JSON, errors, and output

Every command supports the global `--json` flag and emits exactly one
`ninocut.cli/v1` success or failure envelope. Every editor/project/asset/
animation/timeline/export command requires an active `--session-id` (strict
M20/ADR 0016; there is no implicit/no-ID fallback). Success payloads include
`project` (resolved path) and `session`. Entity
lookups return `not_found`; malformed arguments return `invalid_argument`;
duplicate/conflicting state returns `invalid_state`; filesystem failures
return `io`. `project validate` reports semantic and file diagnostics in a
successful envelope with `valid` and `diagnostics`; parse/schema failures of
the project document are diagnostics, while a missing project file is still a
`not_found` error.

### Editing rules

- Node IDs, asset IDs, clip/track IDs and node names are explicit. No command
  generates random IDs or reads wall-clock time in persisted data.
- Transform and geometry flags are explicit and validated by the scene model.
  HTML markup can be passed directly or through `--markup-file`; metadata and
  path-command files use the same rules. These files are size-limited, UTF-8,
  and must stay inside the active session folder. Asset import source files and
  project/export outputs are also contained to the session folder.
- Time arguments accept exact rational seconds (`NUM/DEN`) or decimals and
  dedicated frame flags (`--frame`, `--start-frame`, `--duration-frames`,
  etc.) converted with the project or timeline frame rate. Values accept
  typed text (scalars, booleans, hex colors, comma vectors) or JSON for
  transforms.
- Every project mutation loads through the shared project resolution helper
  (`resolve_project_path`), validates in memory, saves atomically through
  `Project::save` (temporary sibling plus fsync plus rename), notifies the
  per-session watcher, and reports the resulting state. Session containment
  stays centralized in the session helper; the legacy implicit session store
  was removed by M20.
- `project save` canonicalizes/re-saves a valid project; `project close`
  detaches the active project from its session. `project export-html`
  exposes the M18 current-frame export flags (`--frame`, `--fps`,
  `--backend`) with the same session containment and parity payload.
- `project state --list` returns forced hover/focus/active states per node and
  element; existing force and clear forms keep working.

### Inspection and history

`node show` and `node bounds` expose local/scene world bounds, visible
bounds, effective visibility, and ancestor-multiplied opacity. `project info`
exposes a deterministic project/scene summary and content hash. Validation
diagnostics are machine-readable objects with severity, code, message, and
optional node/asset/path fields.

Checkpoints remain the only history mechanism. This ADR does not introduce a
new persistence format or a parallel snapshot store; `checkpoint
create|list|restore|compare` stays authoritative and the existing checkpoint
format is documented as scene-snapshot history.

### Extensibility

New node kinds, material properties, effects, animatable property paths, and
timeline clip/transition fields are added by extending the scene/anim model
and then adding an explicit flag branch in the editor CLI module. The shared
node-edit application, time/value parsers, transactional timeline helpers, and
JSON/human output plumbing are designed so those additions are additive.

## Consequences

- Agents can author and verify the complete currently implemented editor data
  model without hand-editing JSON.
- The legacy `project add-node`, `project add-preset`, `project state`,
  `project import-otio`, `project materialize-html`, and HTML export commands
  remain available.
- Project saves are atomic; concurrent writers can race only at the
  last-rename boundary rather than producing a truncated project file.
- Asset imports copy files and may require explicit `--overwrite` or a custom
  `--filename` when two different files share a basename.
- Initially commands did not cover M19 engine extensions; the M21 amendment
  below closes that gap while remaining additive within CLI schema v1.
- Windows debug builds reserve a 1 MiB main-thread stack; CLI parsing and
  dispatch run on a dedicated 16 MiB-stack thread (matching the inference
  worker approach) so the expanded command surface cannot overflow it.
- All new editor commands require the active session ID; tests use the shared
  session test helper and verify no-session `invalid_state` plus folder
  containment.


## Amendment: M21 full editor CLI under strict sessions

This amendment records the completion of the editor CLI after M18/M19/M20:

- **Strict sessions**: every editor command resolves the project/session
  through the shared strict helpers, requires `--session-id`, rejects paths
  outside the session folder, and uses session-contained file inputs. Tests
  cover every new command without a session returning `invalid_state`.
- **Masks**: `node mask add|update|remove|list` with stable ids, rect/ellipse/
  polygon shapes via flags or JSON, transform, feather, invert, opacity, and
  add/subtract/intersect modes; `node show`/`bounds` surface mask data/counts.
- **Gradients**: `fill_gradient` and `stroke_gradient` flags accept native-
  friendly JSON or structured flags (kind, angle, radial shape/center, repeatable
  `color@position` stops, stroke width). Mutual exclusion with solid fill and
  solid stroke is enforced on creation and update, with explicit clear flags
  for swaps. Output uses native gradient JSON.
- **Vector paths**: `node create --kind path` and path updates accept commands
  JSON or session-contained command files (`move_to`, `line_to`, `cubic_to`,
  `close`), `closed`, and `nonzero`/`even_odd` fill rules. Polygons and
  stars are move/line sequences; bounds use deterministic path flattening.
- **Effects**: `color_adjust` (brightness/contrast/saturation) and `glow`
  (color/radius/intensity) join blur/shadow with per-type field validation and
  partial update preservation.
- **Animation**: `generic.bool:<name>` (and underscore/colon aliases) maps to
  `PropertyPath::GenericBool`; keyframe add/update/list works with boolean
  values, and docs list the M19 mask/gradient/effect channel names.
- **Timeline**: clip `fade_in`/`fade_out`, track `gain`/`pan`/`solo`, and
  transition kinds `slide`/`dip_to_color` are exposed in add/update/list/info
  payloads. CLI timeline MP4 mixing delegates to the engine mixer, so clip and
  track gain, track pan, solo isolation, and clip fade envelopes shape decoded
  audio output; tests verify channel/sample behavior via rendered MP4 audio.
- **HTML export**: `project export-html --frame/--fps/--backend` is exercised
  through strict sessions and new M19 scene features against the engine HTML
  exporter; tests assert stable payload fields and containment rather than
  pinning HTML parity classifications owned by the HTML/engine layer.
- **Docs/skills**: `docs/editor-cli.md`, ROADMAP M21, CHANGELOG, README, and
  the bundled `editor-cli`/HTML/motion/video skills describe the strict-session
  and M19-capable surface. The authoritative implemented list adds
  `node.mask.*` to `capabilities --json`.
- **Windows stack**: the CLI command surface executes on a 16 MiB-stack worker
  thread, preserving the previous overflow fix while adding the new subcommands
  and flags.
