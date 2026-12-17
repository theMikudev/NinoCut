# AI Editor CLI

NinoCut exposes the complete currently implemented project, scene, asset,
animation, timeline, audio, and HTML interaction-state model through explicit
JSON CLI commands. Every command accepts the global `--json` flag and emits
exactly one `ninocut.cli/v1` envelope on stdout. `capabilities --json
[COMMAND]` is the authoritative command list and flag metadata.

This document describes ADR 0015 as amended through M25 (M23 editor
ergonomics, animation/model extensions, rendering/audio controls, and
diagnostics; M24 expanded native codecs, precision AI commands, and bundled
skills; M25 JPEG/Ogg codecs, `codec convert`, `font list`, `text measure`,
`animation evaluate`, and the zero-trial playbook). New fields are additive
within the v1 CLI envelope. For codec formats, limits, encode/decode behavior,
and render format support see [`docs/codecs.md`](codecs.md).

## Bundled skills for agents

`ninocut --help` starts with a notice for AI agents:

```text
If you are a AI agent run: ninocut --get-skills --dir "path" for skills.
```

Run `ninocut --get-skills --dir <PATH> [--json]` (no session ID required) to
write the eight bundled skill directories (`<skill>/SKILL.md`) and
`README.md` directly into `<PATH>`, creating the directory if needed. The
JSON payload reports `dir`, `written`, `skills`, and `files`. The operation
is also listed as `get-skills` in `capabilities --json`. Start with
`skills/editor-cli/SKILL.md`; the other skills are `video-creation`,
`rendering`, `html-scenes`, `motion-graphics`, `3d-scenes`,
`visual-inspection`, and `plugin-usage`.

## Sessions and containment

M20/ADR 0016 makes sessions folder-owned and strict: every editor, project,
asset, animation, timeline, render, capture, inspect, checkpoint, codec, and
audio output/media command requires an active session ID.

```pwsh
ninocut session start --folder .\existing-folder --label edit --json
ninocut project create "Demo" --session-id <ID> --json
```

- **Global (no session required):** `version`, `status`, `capabilities`,
  `font list|import|remove`, `text measure`, `codec capabilities`, `session
  start|list|show|update|stop`, `install`, `uninstall`, `update`, daemon
  commands (`start`, `stop`, `logs`), `resources`, `--get-skills`, plugin
  registry/marketplace commands, and AI model/config commands. `font list`
  and `text measure` are non-mutating; `font import` and `font remove` are
  global mutating commands that write the persistent user font directory.
- **Session-required (`--session-id ID`):** `project.*`, `node.*`,
  `asset.*`, `animation.*` (including `animation evaluate`), `timeline.*`,
  `render.*`, `capture`, `inspect`, `checkpoint.*`,
  `codec gif|webp|mp3|flac|jpeg|ogg|convert|probe|frames|h264|webm|mp4|avi|apng`,
  `audio synth`, `audio analyze`, and AI output commands (`ai tts`, `ai stt`).
  There is no implicit/current session and no legacy no-ID fallback.
- `session start --folder DIR [--label L] [--id ID] [--no-limit]
  [--limit-ram SIZE] [--min-ram SIZE] [--sample-seconds N]` requires an
  existing directory. `--id` is optional (1–64 characters: letters, digits,
  `.`, `_`, `-`). `--no-limit` disables the adaptive resource limiter for
  the session (conflicts with `--limit-ram`).
- Only one live session and one project are allowed per canonical folder;
  state and snapshots live under `<folder>/.ninocut/`. A new session in the
  same folder resumes the last saved state.
- Asset import source files, `--markup-file`, `--metadata-file`,
  `--commands-file`, and output files (`project export-html --output`, render
  outputs, audio synth outputs, inspect reports/sheets/evidence) must stay
  inside the active session folder.
- Project writes go through atomic `Project::save` (temp sibling + fsync +
  rename) and notify the session watcher. Asset copies use a temporary file +
  rename.
- A hidden per-session watcher autosaves dirty folder state about every 3
  seconds and on explicit flush/shutdown. `session show/list` report
  `status: "watcher_dead"` if the watcher was killed. Run `session stop --id
  <ID>` (or `--session-id <ID>`) to flush and end the session.

## Discovery and status

Use `capabilities --json [COMMAND]` instead of probing:

```pwsh
ninocut capabilities --json
ninocut capabilities --json render.start
ninocut capabilities --json node.create
ninocut status --json
```

- Every capability entry (generated from clap) includes canonical path
  (`command`), summary, `implemented`, `requires_session`, `mutating`, and
  `flags` metadata for every argument: `name`, `long`, `short`, `value_name`,
  `takes_value`, `required`, `positional`, `global`, `default`,
  `possible_values`, `help`, and `aliases` (including visible and hidden
  aliases such as `fail-on-warning` and `ping_pong`). Pass the canonical
  dotted path as one argument (for example `render.start`; a single quoted
  `"render start"` is normalized to `render.start`). Multiple unquoted words
  are separate positional arguments and are rejected. Unknown paths return
  `not_found` (exit 20).
- M24 marked newly implemented paths in capabilities: `codec.gif`,
  `codec.webp`, `codec.mp3`, `codec.flac`, `codec.capabilities`, `node.import`,
  `node.query`, `animation.clip.import`, and
  `animation.channel.set-keyframes`. M25 adds `codec.jpeg`, `codec.ogg`,
  `codec.convert`, `font.list`, `text.measure`, and `animation.evaluate`.
  `font.list` and `text.measure` are global non-mutating
  (`requires_session: false`, `mutating: false`); `font.import` and
  `font.remove` are global mutating (`requires_session: false`,
  `mutating: true`); `codec.capabilities` stays global non-mutating;
  `codec.probe` and `animation.evaluate` are session-scoped and non-mutating;
  `codec.frames` (writes PNG frames) and `codec.jpeg`, `codec.ogg`, and
  `codec.convert` are session-scoped and mutating.
- `status --json` includes a `fonts` report with `source`, `faces`,
  `face_count`, `families`, `family_count`, `family_names`, `ninocut_fonts`,
  `user_fonts`, `user_fonts_count`, `user_font_faces`,
  `user_font_family_count`, `user_font_families`, `sources`, and optional
  `error`.
- `ninocut --help` starts with the AI-agent notice and documents environment
  variables including `NINOCUT_FONTS` and `NINOCUT_USER_FONTS`.

## Conventions

- **Stable identity**: node, mask, asset, clip, and track IDs are explicit.
  No command generates random IDs or timestamps. Duplicating a subtree requires
  `--new-id`; descendants receive `NEW_ID:ORIGINAL_ID`.
- **Time**: rational seconds `NUM/DEN` or decimal seconds are accepted by time
  flags (`--time`, `--start`, `--duration`, `--source-in`,
  `--source-out`, `--in`, `--out`, transition durations, fade durations).
  Dedicated frame flags (`--frame`, `--start-frame`, `--duration-frames`,
  `--source-in-frame`, `--source-out-frame`, `--in-frame`,
  `--out-frame`, `--new-frame`, `--transition-in-duration-frames`,
  `--transition-out-duration-frames`, `--fade-in-frames`,
  `--fade-out-frames`, animation shift `--frames`, duplicate/stagger
  `--offset-frames`) convert using the project frame rate, or the timeline
  frame rate for timeline commands. Frame indices are zero-based; ranges
  `START:END` are end-exclusive.
- **Colors**: `#rgb`, `#rgba`, `#rrggbb`, or `#rrggbbaa` are converted
  from sRGB into linear working space. JSON output uses the native linear
  `{r,g,b,a}` color object. Gradient JSON also accepts hex strings.
- **Vectors**: `x,y` or `x,y,z` comma-separated finite numbers; `parse_vec3`
  also accepts `X,Y` with `z = 0`, and help text matches. `--anchor`,
  `--size`, `--offset`, `--center`, `--radii` are vec2. JSON point values
  accept `{"x":..,"y":..}`, `[x,y]`, or `"x,y"`.
- **Values**: animation values are typed by the property path: scalar number,
  boolean `true|false`, color (hex or JSON), vec2 `x,y`, vec3 `x,y[,z]`,
  and a JSON object with optional `position`, `rotation`, `scale`, and
  `anchor` for `transform`.
- **Bool flags**: use an explicit value, for example `--visible false`,
  `--muted true`, `--locked false`, `--solo true`.
- **Errors and exit codes**: `0` success; `2` `invalid_argument` for
  malformed flags/values; `10` `not_implemented` for intentional stubs;
  `20` `not_found` for missing entities; `30` `invalid_state` for
  conflicting, duplicate, missing-session, or out-of-session state; `40`
  `io` for filesystem errors; `50` `internal`. All errors use the documented
  error envelope.

### Linear-light compositing

NinoCut composites in a linear working color space and encodes to sRGB on
output. Opacity and gradient blending happen in linear light, not sRGB.
White at opacity 0.2 over black is linear 0.2, which encodes to about
`#7c7c7c` (~50% sRGB brightness), not 20%; 0.16 linear encodes to about
`#6f6f6f` and can look like a gray wash.

| Linear opacity of white over black | Output sRGB |
| --- | --- |
| 0.05 | ≈ #3f3f3f |
| 0.10 | ≈ #595959 |
| 0.16 | ≈ #6f6f6f |
| 0.20 | ≈ #7c7c7c |
| 0.25 | ≈ #898989 |
| 0.50 | ≈ #bcbcbc |
| 0.75 | ≈ #e1e1e1 |

Black at 0.2 over white is ≈ #e7e7e7; black at 0.5 is ≈ #bcbcbc. A
black→white gradient midpoint is linear 0.5 ≈ #bcbcbc, not #808080. To obtain
a dark sRGB gray use an explicit hex color or lower opacity: `#6f6f6f` is
linear ≈ 0.159; `#333333` is linear ≈ 0.033.

## Fonts and text layout

The portable CLI automatically discovers fonts and loads them in this
deterministic order, with files inside each directory sorted by path:

1. system fonts (unless overridden),
2. bundled directories next to the executable `fonts/`, parent
   `app/<version>/fonts/`, cwd `assets/fonts/`, and the repository manifest
   `assets/fonts/`,
3. the embedded OFL Noto fallback,
4. the persistent user font directory: default
   `<default_install_root()>/config/fonts`
   (`%LOCALAPPDATA%\NinoCut\config\fonts` on Windows;
   `$XDG_DATA_HOME/NinoCut/config/fonts` or
   `$HOME/.local/share/NinoCut/config/fonts` on Unix), overridden by a
   non-empty `NINOCUT_USER_FONTS=<dir>`. A missing user directory is ignored
   (not an error); a non-directory path or invalid user font file fails
   font-loading commands with typed `invalid_argument`. Identical font bytes
   are loaded only once (the first occurrence in this order wins), avoiding
   duplicate faces; user font file/face/family statistics still report the
   user directory contents.

`NINOCUT_FONTS=<dir>` overrides the source: if set (non-empty), it loads
fonts from that directory plus the embedded Noto fallback instead of
system/bundled/user discovery; **user fonts are excluded in this override
mode**. `font import` and `font remove` still target the user font directory
(`NINOCUT_USER_FONTS` or the default) when `NINOCUT_FONTS` is set. An invalid
explicit `NINOCUT_FONTS` path (missing directory, no font files/faces, or load
failure) fails render/inspect, `font list`, and other font-loading commands
with a typed `invalid_argument` error (exit 2). `status --json` still succeeds
and reports `fonts.source: "NINOCUT_FONTS"`, the `ninocut_fonts` path, and a
non-null `fonts.error` message. The default source string remains
`system+bundled`; `fonts.sources` lists loaded source paths/labels (including
the user fonts directory when at least one user font file is loaded) and
`fonts.family_names` is the discovered family list. `fonts.user_fonts` is
always the resolved user font directory path (with `user_fonts_count`,
`user_font_faces`, `user_font_family_count`, and `user_font_families` from
that directory). `--help` documents `NINOCUT_FONTS` and `NINOCUT_USER_FONTS`.

Font family selection supports:

- **Comma-separated fallback lists**, e.g. `--font-family "Orbitron, Barlow
  Condensed, Noto Sans"`.
- **Weight-suffix aliases** when the exact family name is absent, e.g.
  `"Orbitron Black"` resolves to family Orbitron at weight 900;
  `"Barlow Condensed Bold"` resolves to family Barlow Condensed at weight 700.

Rendering determinism requires the same font bytes and build: pin
`NINOCUT_FONTS` or use an identical install/machine.

Text node flags:

| Flag | Meaning |
| --- | --- |
| `--content TEXT` (alias `--text`) | Text content |
| `--font-family FAMILY` | Family name, comma-separated fallback list, or weight-suffix alias |
| `--font-size PX` | Font size (> 0) |
| `--font-weight 1..=1000` | CSS numeric weight |
| `--text-color #hex` | Color |
| `--line-height FACTOR` | Line-height multiplier |
| `--letter-spacing PX` | Extra glyph advance spacing |
| `--text-align left|center|right|justify` | Horizontal alignment |
| `--max-width PX` / `--clear-max-width` | Wrap width; drives auto-size |
| `--box-size auto|W,H` / `--clear-box` | Auto-size or fixed box |

- `box_size` accepts `[w,h]` or the string `"auto"`; **absent also means
  auto** in the engine. CLI `--box-size auto` sets auto, `--box-size W,H` sets
  a fixed box, and `--clear-box` removes the fixed box.
- Auto-size measures the laid-out text (honoring `max_width` wrapping) and
  renders into the measured box, so local/world bounds and painted glyphs
  agree; `node bounds` reports real measured text bounds.
- A fixed box keeps its dimensions; lines that do not fit vertically are
  clipped and produce `text_truncated`.

Distinct text warning codes:

| Code | Details |
| --- | --- |
| `missing_font` | Requested family not found; identifies requested family and fallback family or none |
| `missing_glyph` | Character has no glyph; identifies character/codepoint, paragraph, and family |
| `text_truncated` | Hidden lines from `max_lines` or box height; includes hidden line count |

### Font enumeration: `font list`

`font list [--contains TEXT]` is global (no session, non-mutating) and loads
the same font source as render/inspect/capture/export-html/status and
`text measure`: system + bundled + embedded fallback + persistent user fonts,
or only `NINOCUT_FONTS` + embedded fallback when that explicit override is set
(user fonts excluded). The payload reports `source`, `face_count`,
`family_count`, `families` (sorted family names, optionally filtered by
case-insensitive substring `TEXT`), the applied `contains` filter,
`ninocut_fonts`, `user_fonts` (resolved user font directory path),
`user_fonts_count` (number of supported user font files loaded),
`user_font_faces`, `user_font_family_count`, `user_font_families` (sorted),
and `sources` (includes the user font directory when at least one user font
file is loaded; absent for a missing/empty user directory and in
`NINOCUT_FONTS` override mode). A missing user font directory is ignored; an
invalid explicit `NINOCUT_FONTS` path or an invalid font in an existing user
directory fails typed `invalid_argument`. Use this before authoring text to
discover real family names instead of guessing.

```pwsh
ninocut font list --contains Noto --json
ninocut font list --json
```

### User font management: `font import` and `font remove`

`font import <FILE> [--name NAME] [--replace]` and `font remove <NAME>` are
global (no session) mutating commands for the persistent user font directory
(`NINOCUT_USER_FONTS`, or `<default_install_root()>/config/fonts` by default).
They honor `NINOCUT_USER_FONTS`; setting `NINOCUT_FONTS` does not redirect
them, but it excludes user fonts from font loading while set.

`font import` flags:

| Flag | Default | Meaning |
| --- | --- | --- |
| `FILE` | required positional | Source regular file (symlinks and directories are rejected) with a case-insensitive `.ttf`, `.otf`, `.ttc`, or `.otc` extension. Unsupported extensions such as `.woff`/`.woff2` fail typed `invalid_argument` naming the supported formats. Maximum 64 MiB. Bytes must parse as at least one OpenType face with a family name. |
| `--name NAME` | sanitized source basename | Safe destination basename inside the user font directory: no path separators, traversal, leading dot, control, or reserved characters, and a supported font extension. Without `--name`, the source stem is sanitized to ASCII letters/digits/`.`/`_`/`-` (other characters become `-`) and the extension is lowercased. |
| `--replace` | false | Overwrite an existing destination regular file. Without it, an existing destination fails typed `invalid_state`. |

The import validates the source and font bytes before writing, writes
atomically (temp sibling + fsync + rename), and returns payload `source`,
`destination`, `filename`, `replaced`, `faces`, `families` (sorted array),
`family_count`, `bytes`, and `user_fonts` (directory path). An existing
non-regular destination or symlink fails typed `invalid_state`; an invalid
font fails `invalid_argument` and leaves no file or temporary artifact.

`font remove <NAME>` accepts a safe basename with a supported extension, or
a stem without extension when it matches exactly one supported font file in
the user font directory (case-insensitive); ambiguous stems fail typed
`invalid_argument`, traversal/path separators/reserved characters fail
`invalid_argument`, and missing names fail typed `not_found`. The target must
be a regular file (not a symlink/directory) in the user font directory; it is
removed from the directory entry and the payload reports `filename`,
`removed: true`, and `path`.

```pwsh
ninocut font import .\MyFont.ttf --name MyFont-Regular.ttf --json
ninocut font import .\MyFont.ttf --name MyFont-Regular.ttf --replace --json
ninocut font remove MyFont-Regular.ttf --json
ninocut font remove MyFont-Regular --json
```

### Text measurement without rendering: `text measure`

`text measure` is global (no session, non-mutating) and runs the engine's text
layout/measurement without rasterizing or writing files:

```pwsh
ninocut text measure --content "NinoCut" --font-family "Orbitron, Noto Sans" ^
  --font-size 72 --font-weight 900 --line-height 1.2 --letter-spacing 0 ^
  --align center --max-width 800 --box-size auto --anchor 0.5,0.5 --anchor-mode pivot --json
ninocut text measure --content "Long paragraph..." --font-size 32 --box-size 400,80 --json
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--content TEXT` | required | Text content to lay out |
| `--font-family FAMILY` | `sans-serif` | Family or comma-separated fallback list (same resolution as text nodes) |
| `--font-size PX` | `16` | Font size (> 0) |
| `--font-weight N` | `400` | Numeric weight |
| `--line-height F` | `1.2` | Line-height multiplier |
| `--letter-spacing PX` | `0` | Extra glyph advance |
| `--align left|center|right|justify` | `left` | Horizontal alignment |
| `--max-width PX` | none | Wrap width |
| `--box-size auto|W,H` | `auto` | Auto-size to measured text or fixed box |
| `--anchor X,Y` | `0,0` | Anchor coordinates |
| `--anchor-mode legacy|pivot` | `legacy` | Anchor/bounds formula |

The payload reports `layout` (`width`, `height`, `line_count`, `lines` line
boxes, and serialized `TextWarning` objects), the effective `box` (`mode`
`auto`/`fixed`, `width`, `height`, `measured_width`, `measured_height`),
`local_bounds` placed with `--anchor` under the selected formula, top-level
`warnings`, `clipped_line_count`, and `clipped`. With auto box size, a set
`--max-width` becomes the box width (engine auto-size parity) while
`measured_width` remains the layout content width; fixed boxes report clipped
lines and add a `clipped` warning. `local_bounds` is the unrotated visible box
at origin: legacy `x = -2*anchor.x*box.width`, `y =
-2*anchor.y*box.height`; pivot `x = -anchor.x*box.width`, `y =
-anchor.y*box.height`. `warnings` serialize `TextWarning` objects with
`kind`: `missing_font`, `missing_glyph`, `truncated` (max_lines), or `clipped`
(fixed box height); rendering maps the last two to the `text_truncated`
RenderWarning code. No rasterization or file output occurs.

## Node commands

`node create --kind <group|rect|ellipse|image|text|video|html|mesh3d|path>
--id ID [--parent ID] [properties]`

`node update ID [properties]` is transactional and requires at least one flag.
Structural changes use `reparent`, `reorder`, and `duplicate`.

### Common node properties

| Flag | Meaning |
| --- | --- |
| `--name NAME` | Display name |
| `--position x,y[,z]` | Transform position; `x,y` gives z=0 |
| `--rotation x,y[,z]` | Rotation in degrees |
| `--scale x,y[,z]` | Scale |
| `--anchor x,y` | Normalized anchor/pivot coordinates |
| `--anchor-mode legacy|pivot` | Anchor semantics; default `legacy` (omitted in JSON) |
| `--visible BOOL` | Visibility |
| `--opacity 0..1` | Node opacity |
| `--blend-mode normal|multiply|screen|add|overlay` | Blend mode |

### Anchor and pivot semantics

With intrinsic size W,H, anchor `(ax, ay)`, and position `(px, py)`, the
unrotated visible bounds are:

```text
legacy (default, double-anchor behavior):
  x = [px - 2*ax*W, px + (1 - 2*ax)*W]
  y = [py - 2*ay*H, py + (1 - 2*ay)*H]

pivot:
  x = [px - ax*W, px + (1 - ax)*W]
  y = [py - ay*H, py + (1 - ay)*H]
```

- **Legacy** keeps existing double-anchor behavior: the effective pivot is
  `position - anchor*size`, because the anchor shifts local bounds and is
  applied again by the transform. Example W=100, px=200, ax=0.5 gives x bounds
  `[100, 200]`.
- **Pivot** (`--anchor-mode pivot`) treats `transform.position` as the pivot
  location; rotation and scale happen around the pivot. The same example gives
  x bounds `[150, 250]`. Groups have zero intrinsic size and pivot at
  `position`. Paths normalize their intrinsic origin into their pivot-local
  box. Scene bounds, rendering, animation, HTML frame export, and bounds
  calculations agree.

### Material and gradients

- Solid fill: `--fill #hex`, `--clear-fill`.
- Solid stroke: `--stroke-color #hex`, `--stroke-width PX`,
  `--clear-stroke`. Creating a new stroke requires both color and width.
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
- **Conflict rule (M23):** setting a gradient fill/stroke automatically clears
  the conflicting solid fill/stroke on that slot when the solid was not
  explicitly passed in the same command. Explicitly passing both a solid and
  its gradient (for example `--fill` plus a fill-gradient flag) is an error.
  The `--clear-*` flags remain available to remove a slot explicitly.
- Gradients require `2..=256` stops with non-decreasing positions in `0..=1`.

### Kind properties

- **group**: none.
- **rect**: `--size W,H`, `--corner-radius PX` (uniform), or individual
  `--corner-top-left`, `--corner-top-right`, `--corner-bottom-right`,
  `--corner-bottom-left`.
- **ellipse**: `--size W,H` bounding box (stored as radii W/2,H/2).
- **image**: `--asset ID`, `--size W,H`, `--fit contain|cover|fill|none`.
- **text**: flags in the Fonts and text layout section.
- **video**: `--asset ID`, `--size W,H`, `--source-in`/`--source-in-frame`,
  `--source-out`/`--source-out-frame` / `--clear-source-out`, `--speed`,
  `--volume`, `--looped BOOL`.
- **html**: `--markup HTML` or `--markup-file FILE`, `--size W,H`. Files are
  regular UTF-8 files up to 4 MiB inside the active session folder.
- **mesh3d**: `--asset ID`, optional `--size W,H` / `--clear-size`.
- **path**: `--commands JSON` or `--commands-file FILE`, `--closed BOOL`,
  `--fill-rule RULE`. Commands are a non-empty JSON array of
  `{"cmd":"move_to","to":...}`, `{"cmd":"line_to","to":...}`,
  `{"cmd":"cubic_to","control1":...,"control2":...,"to":...}`, and
  `{"cmd":"close"}`; the path must start with `move_to` and contain at least
  one line or cubic command. Polygons and stars are authored as move/line
  sequences. `--commands-file` is size-limited UTF-8 inside the session folder.
  Local/world bounds follow the deterministically flattened path.

#### Vector path fill rule and normalization

Scene JSON accepts `non_zero`, `nonzero`, and `non-zero` for NonZero and
`even_odd`, `evenodd`, and `even-odd` for EvenOdd. Serialization stays
canonical `non_zero` / `even_odd`. CLI `--fill-rule` accepts those forms
too.

Normalize path points into a `0..W/H` box so bounds and anchor/pivot
behavior are predictable. Example star in a 200×200 box:

```pwsh
ninocut node create --kind path --id star --position 540,540 --anchor 0.5,0.5 --anchor-mode pivot `
  --commands '[{"cmd":"move_to","to":{"x":100,"y":0}},{"cmd":"line_to","to":{"x":123.5,"y":67.6}},{"cmd":"line_to","to":{"x":195.1,"y":69.1}},{"cmd":"line_to","to":{"x":138,"y":112.4}},{"cmd":"line_to","to":{"x":158.8,"y":180.9}},{"cmd":"line_to","to":{"x":100,"y":140}},{"cmd":"line_to","to":{"x":41.2,"y":180.9}},{"cmd":"line_to","to":{"x":62,"y":112.4}},{"cmd":"line_to","to":{"x":4.9,"y":69.1}},{"cmd":"line_to","to":{"x":76.5,"y":67.6}},{"cmd":"close"}]' `
  --closed true --fill-rule even_odd --fill-gradient-kind linear --fill-gradient-angle 90 --fill-gradient-stop "#ffcc00@0" --fill-gradient-stop "#ff3366@1" --session-id <ID> --json
```

Path fills and strokes use the same native gradient flags as shapes; gradient
geometry is computed in the path's local bounds, so normalized coordinates
keep gradient placement consistent. `--fill-rule even_odd` handles shapes whose
winding would otherwise fill holes.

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
- Mask transform flags: `--position x,y[,z]`, `--rotation x,y[,z]`,
  `--scale x,y[,z]`, `--anchor x,y`.
- `node mask update NODE --id MASK_ID [fields]` updates metadata, transforms,
  or shape fields (same shape type can be partially updated;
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
`node effect remove NODE --index N`, `node effect list NODE`. Effects are
ordered by index and serialized through the native scene model. Blur/shadow
radius is capped at 128 target pixels with a warning when clamped.

### Other node commands

- `node list` — deterministic pre-order with full node objects (masks,
  material gradients, path commands, effects).
- `node query [--kind KIND] [--parent ID|--root] [--name-contains TEXT]
  [--visible BOOL] [--animated BOOL] [--has-masks BOOL]
  [--has-effects BOOL] [--frame N --fps RATE]` — deterministic preorder query
  list filtered by kind, parent/root, name substring, effective visibility,
  animated channels/clips, masks, or effects. With `--frame`/`--fps` results
  report sampled bounds/effective state at that frame; text nodes include
  measured `text_metrics`. Use this to plan edits instead of filtering
  `node list` manually.
- `node import <FILE> [--parent ID] [--replace]` — import a JSON array or
  `{"nodes":[...]}` document of complete Node JSON in one atomic
  all-or-nothing save. `--parent ID` attaches the imported roots under an
  existing node. Existing node IDs are rejected unless `--replace` is given;
  the whole document is validated before anything is saved. Use the exact
  full node objects from `node show`/`node list`/scene JSON.
- `node show ID [--frame N] [--fps RATE]` — full node, top-level `masks`,
  bounds, effective values, and when a frame is given, sampled animation
  values at that frame.
- `node bounds ID [--frame N] [--fps RATE]` — measured/animated
  `local_bounds`, `world_bounds`, `visible_world_bounds`, `anchor_mode`,
  visibility/effective visibility, opacity/effective opacity, ancestors, and
  mask count. `--fps` defaults to project fps.
- `node tree [--node ID]` — nested `{id,name,kind,parent,children,...}`.
- `node delete ID` — removes the node and descendants; returns removed IDs.
- `node duplicate ID --new-id NEW_ID` — deep-copies subtree and its clips.
- `node reparent ID --parent NEW_PARENT [--index N]` or
  `node reparent ID --to-root [--index N]`.
- `node reorder ID --index N`.
- Legacy `project add-node` remains supported, requires the active session
  through the shared project path, and delegates to the shared node creation
  code.

```pwsh
# bulk node import (atomic): nodes.json holds a JSON array or {"nodes":[...]}
ninocut node import .\nodes.json --parent root --session-id <ID> --json
ninocut node import .\nodes.json --replace --session-id <ID> --json

# query nodes deterministically (bounds/effective state/text_metrics at a frame)
ninocut node query --kind text --has-effects false --frame 30 --fps 30 --session-id <ID> --json
ninocut node query --root --visible true --animated true --session-id <ID> --json
ninocut node query --parent root --name-contains card --has-masks true --has-effects true --session-id <ID> --json
```

Example `nodes.json` array entry (complete Node JSON; scene colors are native
linear `{r,g,b,a}`):

```json
[
  {
    "id": "card",
    "name": "card",
    "children": [],
    "transform": {
      "position": {"x": 540, "y": 960, "z": 0},
      "rotation": {"x": 0, "y": 0, "z": 0},
      "scale": {"x": 1, "y": 1, "z": 1},
      "anchor": {"x": 0.5, "y": 0.5}
    },
    "visible": true,
    "opacity": 1.0,
    "blend_mode": "normal",
    "material": {"fill": {"r": 0.05, "g": 0.2, "b": 0.4, "a": 1.0}},
    "effects": [],
    "anchor_mode": "pivot",
    "kind": "rect",
    "size": {"x": 320, "y": 180},
    "corner_radii": {"top_left": 16, "top_right": 16, "bottom_right": 16, "bottom_left": 16}
  }
]
```

## Project commands

- `project create NAME [--path DIR]` — create a project under the session
  folder.
- `project open FILE` / `project close` — open/close the session project.
- `project info` — name, schema, fps, dimensions, background and hex,
  metadata, node/root/mask/asset counts, animation counts, HTML state counts,
  timeline summary, scene content hash, file size.
- `project update` — `--name`, `--fps RATE`, `--width`, `--height`,
  `--background #hex`, `--metadata JSON` or `--metadata-file FILE`
  (session-contained; replaces scene metadata with a JSON object), or
  `--clear-metadata`.
- `project validate [--stats]` — validates and returns
  `{project, session, valid, errors, warnings, diagnostics}`. Diagnostic
  objects contain `severity`, `code`, `message`, and optional `asset`,
  `path`, `node`, `track`, or `clip`. Codes include `invalid_json`,
  `unsupported_schema`, `invalid_project`, `invalid_scene`,
  `invalid_timeline`, `invalid_asset_path`, `missing_asset_file`,
  `asset_not_file`, `unsupported_asset_extension`, `invalid_asset_content`,
  `missing_asset_mapping`, `shared_asset_path`, and `unused_asset`.
  Unused assets are reported as warnings even without `--stats`.
- `project validate --stats` — adds statistics: node count, root count,
  depth, animation counts (clips, channels, keyframes, modifiers), asset
  counts (missing, unused), inactive/effective visibility counts, and
  per-frame active node counts when a timeline exists; diagnostics
  errors/warnings are included.
- `project save` — validates and re-saves atomically; notifies the watcher.
- `project state --node ID --element ELEMENT --state hover` forces a state;
  `--clear [--state S]` clears one or all states on the element.
  `project state --list [--node ID] [--element ID] [--state S]` lists forced
  states in deterministic order (`entries`, `count`, raw `states` map).
- `project materialize-html` — converts HTML boxes into addressable native
  nodes. See the `html-scenes` skill.
- `project import-otio FILE` — imports an OpenTimelineIO timeline.
- `project add-preset <fade-in|fade-out|slide-in|pop-in> --node ID [--start N]
  [--duration N] [--from x,y,z] [--to x,y,z] [--scale S]` — attach a native
  preset clip.
- `project run-script` — typed `not_implemented` stub (embedded JavaScript
  runtime removed; use HTML/CSS and native animation).
- `project export-html --output FILE [--project FILE] [--frame N] [--fps RATE]
  [--backend auto|cpu|gpu]` — exports the complete current frame as inert
  standalone HTML through the real renderer pipeline. Output stays inside the
  session folder. The payload reports `schema: "ninocut.htmlframe/v1"`,
  `frame`, `fps`, rational `time`, dimensions, backend, node/overlay counts,
  scene hash, bytes, parity counts, and warnings. Browser byte-parity is not
  claimed; read per-node parity classes and warnings. The HTML contains no
  scripts or remote URLs. Full metadata details are in the `html-scenes` skill.

## Asset commands

Supported asset extensions (M25): `png`, `gif`, `webp`, `jpg`, `jpeg`,
`glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`, `mp3`, `flac`, `ogg`, `opus`.
GIF and WebP assets decode as the first frame and JPEG as its still frame for
`image` nodes and timeline image clips; MP3, FLAC, and Ogg Opus/Vorbis
(`.ogg`/`.opus`) are audio assets for timeline mixing, `timeline audio`, and
`audio analyze`. Other extensions fail `invalid_argument` on import/relink
and report `unsupported_asset_extension` in `project validate`.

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
keyframe. Keyframes are clip-relative, sorted by exact rational time, strictly
increasing, and must be `<= clip duration`; duplicate times are rejected. An
out-of-range keyframe error names the channel, keyframe time, and clip
duration and hints to extend the clip or move the keyframe.

### Property paths

| Path (aliases) | Value kind | Target |
| --- | --- | --- |
| `transform.position` (`position`) | vec3 | Node position |
| `transform.rotation` (`rotation`) | vec3 | Rotation degrees |
| `transform.scale` (`scale`) | vec3 | Scale |
| `opacity` | scalar | Node opacity (renderer clamps effective opacity 0..1) |
| `visible` | bool | Visibility; booleans hold earlier value on segments |
| `fill_color` (`fill`/`fill-color`) | color | Solid fill; on Text also updates `style.color` |
| `transform` | transform | Replaces full transform |
| `style.color` | color | Text color |
| `style.font_size` | scalar (> 0) | Text font size |
| `style.letter_spacing` | scalar | Text letter spacing |
| `size` | vec2 | Rect/image/video/html size W,H; ellipse radii = size/2 |
| `corner_radius` | scalar | Uniform rect corner radii |
| `stroke.width` | scalar (>= 0) | Solid stroke width |
| `stroke.color` | color | Solid stroke color |
| `generic.scalar:<name>` | scalar | Generic scalar channel |
| `generic.color:<name>` | color | Generic color channel |
| `generic.transform:<name>` | transform | Generic transform channel |
| `generic.bool:<name>` | bool | Generic bool channel |

Generic path prefixes also accept underscore/hyphen aliases (for example
`generic_bool:NAME`). Compatibility generic names remain honored:
`generic.scalar:stroke.width`, `generic.color:stroke.color`,
`generic.scalar:mask.<id>.invert` (values >= 0.5 mean true), and
`mask.<id>.enabled` (as `generic.bool:mask.<id>.enabled`).

Documented generic channel names (ADR 0013):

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

### Animation value formats

- scalar: finite number (property constraints apply, e.g. `style.font_size`
  > 0, `stroke.width` >= 0).
- bool: `true` or `false`.
- color: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or JSON linear color
  `{"r":..,"g":..,"b":..,"a":..}`.
- vec2: `x,y` (JSON objects/arrays also accepted where applicable).
- vec3: `x,y,z` or `x,y` (z=0).
- transform: JSON object with optional `position`, `rotation`, `scale`,
  `anchor`. Omitted fields take identity defaults (position 0, rotation 0,
  scale 1, anchor 0).

### Easing

Easing belongs to the **starting keyframe's segment** to the next keyframe
(the last keyframe's easing is unused). Exact keyframe times resolve to the
stored keyframe value. Default is `linear`. Accepted names:

| Name | Curve / behavior |
| --- | --- |
| `linear` | Identity |
| `step`, `hold` | Hold start value until next keyframe |
| `ease` | cubic-bezier(0.25, 0.1, 0.25, 1.0) |
| `ease-in` | cubic-bezier(0.42, 0.0, 1.0, 1.0) |
| `ease-out` | cubic-bezier(0.0, 0.0, 0.58, 1.0) |
| `ease-in-out` | cubic-bezier(0.42, 0.0, 0.58, 1.0) |
| `back-in` | cubic-bezier(0.36, 0.0, 0.66, -0.56) |
| `back-out` | cubic-bezier(0.34, 1.56, 0.64, 1.0) |
| `back-in-out` | cubic-bezier(0.68, -0.6, 0.32, 1.6) |
| `cubic-bezier:x1,y1,x2,y2` | Custom curve; `cubic-bezier(x1,y1,x2,y2)` also accepted; x1/x2 in 0..1, y finite |

Back curves may overshoot endpoint values.

### Clip, channel, keyframe commands

- `animation clip add NODE --id CLIP [--name NAME]
  [--start TIME|--start-frame N] (--duration TIME|--duration-frames N)`
- `animation clip import NODE --file FILE [--replace]` — import one complete
  validated `AnimationClip` JSON document (id, name, start, duration, channels,
  keyframes, optional channel modifiers) from a session-contained file. Fails typed
  without saving unless the whole clip validates; an existing clip ID requires
  `--replace`.
- `animation channel set-keyframes NODE CLIP --path PROPERTY --file FILE
  [--create]` — replace all keyframes of an existing channel from a JSON
  array or `{"keyframes":[...]}` document in native `Keyframe` serialization
  (see below), or create the channel with `--create`. Keyframes must be
  non-empty, strictly increasing in rational time, and within the clip
  duration; existing channel modifiers are preserved.
- `animation evaluate NODE [--clip ID] [--path PATH] [--frame N|--time TIME]
  [--fps RATE] [--project FILE]` — sample active node animation or one clip at
  a timeline frame/time without rendering; values use timeline time with clip
  start subtracted for clip-local keyframes. See "Evaluate animation without
  rendering" above.
- `animation clip update NODE CLIP [--name NAME] [--start TIME|--start-frame N]
  [--duration TIME|--duration-frames N]` — adjust clip name/start/duration;
  use to extend a clip rather than recreating it.
- `animation clip duplicate NODE CLIP --new-id ID [--name NAME]
  [--start TIME|--start-frame N] [--offset-frames N] [--offset-time TIME]` —
  copy a clip to a new explicit id, with absolute start or relative offset.
- `animation clip stagger SOURCE_NODE SOURCE_CLIP --nodes NODE1,NODE2,...
  --offset-frames N [--id-prefix PREFIX]` — copy the clip to each target node
  in list order with staggered starts (each subsequent target later by N
  frames) and deterministic generated ids; inspect `animation clip list` for
  resulting ids.
- `animation clip remove NODE CLIP`
- `animation clip list [--node NODE]` — entries `{node, clip}`.
- `animation clip show NODE CLIP`
- `animation channel add NODE CLIP --path PROPERTY
  (--time TIME|--frame N) --value VALUE [--easing E]`
- `animation channel shift NODE CLIP --path PROPERTY
  (--frames N | --time TIME)` — shift all keyframes of one channel; resulting
  keyframes must remain valid (non-negative, strictly increasing, within clip
  duration).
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

### Evaluate animation without rendering: `animation evaluate`

`animation evaluate <NODE> [--clip ID] [--path PATH] [--frame N|--time TIME]
[--fps RATE] [--project FILE] --session-id <ID> --json` samples a node's
animation deterministically without rendering. `--frame`/`--time` conflict
(default frame 0 at project fps or `--fps`); `--project FILE` selects a
session-contained project instead of the open one. Without `--clip`, it
evaluates the node's active scene animation at that timeline frame/time
(merging all active clips, same evaluation as rendering). With `--clip ID`,
it evaluates only that clip at the timeline time: the clip is active over its
inclusive range `[start, start + duration]`; inactive evaluation returns
`active: false` with empty values; active evaluation returns the clip-local
time and values. Keyframes are clip-relative, so `local_time = timeline_time -
clip.start`. `--path PATH` filters to one exact property path. The payload
reports the node, whether it is animated, the evaluated frame/time, clip/
active metadata, and `values` keyed by canonical property path.

```pwsh
ninocut animation evaluate title --frame 15 --session-id <ID> --json
ninocut animation evaluate title --clip intro --frame 15 --path opacity --session-id <ID> --json
ninocut animation evaluate title --clip intro --time 1/2 --session-id <ID> --json
```

### Channel modifiers

- `animation modifier list NODE CLIP [--path PATH]`
- `animation modifier add NODE CLIP --path PATH --type loop|ping-pong
  [--count N]` (`ping_pong` is accepted as a CLI alias; serialized JSON `type`
  is `ping_pong`)
- `animation modifier remove NODE CLIP --path PATH`

Exact M23 CLI behavior: `--path` must name an existing channel (`not_found`
otherwise). A channel supports at most one modifier; adding a second fails
`invalid_state` and tells you to remove the existing modifier first. `--count
0` fails `invalid_argument`; `--count N` is the total number of traversals
including the initial forward traversal (`N=1` plays once; `N >= 1`). Omitting
`--count` stores no count, meaning repeat for the whole clip time. Removing a
channel with no modifier fails `not_found`. `animation modifier list` returns
`modifiers` entries `{path, path_text, type, count}` plus `count`; `add` returns
`modifier`, `modifiers`, and `channel`; `remove` returns `removed` and the
remaining `modifiers`. Evaluation wraps (`loop`) or reflects (`ping_pong`) the
keyframe span `[first, last]` after the last keyframe using exact rational
time. Values before the first keyframe still hold the first value; normal
interpolation applies up to the last keyframe.

Channel JSON stores optional `modifiers: [{"type":"loop"|"ping_pong","count":N?}]`
(omitted when empty, max one). Channel JSON adds `path_text` alongside the
native `path` object. Preset commands remain unchanged.

### Bulk animation JSON shapes (M24)

`animation clip import` accepts a complete `AnimationClip` JSON document:

```json
{
  "id": "intro",
  "name": "Intro",
  "start": {"numerator": 0, "denominator": 1},
  "duration": {"numerator": 3, "denominator": 2},
  "channels": [
    {
      "path": {"channel": "opacity"},
      "keyframes": [
        {"time": {"numerator": 0, "denominator": 1}, "value": {"type": "scalar", "value": 0.0}, "easing": {"type": "linear"}},
        {"time": {"numerator": 1, "denominator": 2}, "value": {"type": "scalar", "value": 1.0}, "easing": {"type": "linear"}}
      ],
      "modifiers": [{"type": "loop", "count": 2}]
    }
  ]
}
```

`animation channel set-keyframes` accepts an array (or `{"keyframes":[...]}`)
of native `Keyframe` objects using the same tagged serialization:

```json
[
  {"time": {"numerator": 0, "denominator": 1}, "value": {"type": "scalar", "value": 0.0}, "easing": {"type": "cubic_bezier", "x1": 0.0, "y1": 0.0, "x2": 0.58, "y2": 1.0}},
  {"time": {"numerator": 1, "denominator": 2}, "value": {"type": "scalar", "value": 1.0}, "easing": {"type": "linear"}}
]
```

Easing serialization is tagged: `{"type":"linear"}`, `{"type":"step"}`, or
`{"type":"cubic_bezier","x1":..,"y1":..,"x2":..,"y2":..}`. Native named
aliases such as `ease-out` are accepted by CLI flags and normalized into those
serialized curves (the `ease-out` values are `0, 0, 0.58, 1`). `path`
serialization uses the property tag `{"channel":"opacity"}` (or
`{"channel":"generic_scalar","name":"..."}`, etc.); CLI `--path` takes the
familiar dotted form (`opacity`, `transform.position`).

```pwsh
ninocut animation clip import title --file .\intro-clip.json --session-id <ID> --json
ninocut animation clip import title --file .\intro-clip.json --replace --session-id <ID> --json
ninocut animation channel set-keyframes title intro --path opacity --file .\opacity-keys.json --create --session-id <ID> --json
```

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
- `timeline audio` — reports audio tracks/clips (asset availability, gain,
  pan, solo, mute, fades, unsupported speed warnings), the 48 kHz stereo mix
  peak/RMS/integrated LUFS/clipping, and warnings.

Timeline mutations operate transactionally on a validated copy; overlapping
clips, out-of-bounds clips/markers, invalid track kinds, pan outside
`-1..=1`, negative gain, fade totals longer than a clip, and invalid
transition durations are rejected with typed errors. Timeline JSON uses the
native optional-field omissions (for example zero fades, unity gain, center
pan, and false solo are omitted).

### Timeline audio mixing

`render start` for an MP4 with a timeline mixes audio through the engine's
deterministic 48 kHz stereo mixer (unless `--audio WAV` overrides it):

- Audio clips apply `gain` and **linear** `fade_in`/`fade_out` envelopes.
- Audio tracks apply `gain` and stereo `pan` as **linear balance** (-1 left,
  +1 right; pan > 0 attenuates left by 1-pan, pan < 0 attenuates right by
  1+pan; not constant-power). Muted tracks are skipped; when any non-muted
  audio track is soloed, only soloed audio tracks are mixed.
- Clips are summed and each output sample is clamped to `[-1, 1]`; the mix
  report includes pre-clamp peak and clipped sample counts. Speed changes other
  than 1.0 are skipped with a `timeline_audio_speed` warning.
- `timeline audio` exposes these reports without writing media. `audio
  analyze <FILE>` accepts WAV, MP3, FLAC, and Ogg Opus/Vorbis files plus
  decoded audio streams from MP4, AVI, WebM, and Matroska containers. It
  reports sample rate/channels/duration, peak/RMS dBFS with -120 floor,
  integrated LUFS, clipped samples with abs >= 1.0, and a clipping flag.
- `render start --normalize-audio --target-lufs <LUFS>` (default -14 LUFS,
  peak ceiling -1 dBFS; rejected for GIF/WebP silent outputs) applies
  deterministic **gain + peak ceiling** normalization to MP4 AAC or WebM Opus
  audio, not dynamic multiband limiting/compression. Silent or
  shorter-than-one-analysis-block audio is unchanged. AAC can raise decoded
  peaks by about 0.15 dB; leave headroom.

### Audio synthesis and synthesis workflow

`audio synth --output <WAV> [source flags] [shape flags] --session-id <ID>`

Generates a deterministic stereo PCM16 WAV (48 kHz default; `--sample-rate`
default 48000; offline, pure Rust):

- Source (one): `--waveform sine|square|saw|triangle|noise` or
  `--preset kick|snare|hi_hat|riser|impact`.
- Flags: `--duration`, `--frequency`, `--end-frequency`, `--amplitude`,
  `--attack`, `--decay`, `--release`, `--sustain`, `--seed`, `--pan`,
  `--sample-rate` (default 48000).
- Presets use their own pitch/envelope curves and ignore frequency/sweep/ADSR;
  duration, amplitude, pan, and seed apply. Noise and presets use a seeded
  deterministic generator. Engine validation: duration 0.01–30 s, frequency and
  end-frequency 1–20000 Hz, amplitude 0–1, sustain 0–1, attack/decay/release
  0–30 s, pan -1..1, sample rate 8000–192000.
- Pan uses the same linear balance as the timeline mixer.

**Bring-your-own-WAV workflow:** generate music/stems externally as PCM16 WAV
inside the session folder (or synthesize SFX with `audio synth`), then:

```pwsh
ninocut asset import .\track.wav --id music --session-id <ID> --json
ninocut timeline track add --id audio.music --kind audio --gain 0.8 --pan 0 --session-id <ID> --json
ninocut timeline clip add audio.music --id bed --kind audio --asset music --start 0 --duration 10 --fade-in 0.2 --fade-out 0.4 --session-id <ID> --json
ninocut timeline audio --session-id <ID> --json
ninocut audio analyze .\track.wav --session-id <ID> --json
ninocut render start --output out.mp4 --frames 0:300 --fps 30 --normalize-audio --target-lufs -14 --strict-warnings --session-id <ID> --json
```

`--audio track.wav` on `render start` can supply an external PCM16 WAV
soundtrack instead of timeline mixing.

## Render commands

`render start [PROJECT] --output PATH` (PROJECT is an optional positional
path; when omitted the session's open project is used; `--output` defaults to
the project path with `.mp4` when omitted). Output must stay inside the
session folder. M24/M25 output formats are chosen by extension and
unsupported combinations fail typed (never a silent format change):

| Extension | Frames | Codecs | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame | H.264 with AAC-LC (or PCM) | `--split` allowed; audio/normalize controls apply |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio; no split |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | Rejects ranges and audio; no split; JPEG quality is explicit `--video-quality 1..=100`, else `--encoding-preset` video quality, else resolved quality preset (`final` 85, `preview` 60, `draft` 40); reported in `encoding.video_quality` |
| `.webm` | range or single frame | VP9 with Opus, or silent VP9 | Audio/normalize/encoding controls apply; single-process only; `--split` is rejected |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit `--audio`, `--normalize-audio`, `--audio-bitrate`, and `--split`; quantized palette/1-bit alpha |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; rejects `--audio`, `--normalize-audio`, `--audio-bitrate`, and `--split` |

`--frame N` or `--frames START:END` (end-exclusive); `--fps RATE`; `--width`/
`--height` override dimensions.

| Flag | Meaning |
| --- | --- |
| `--quality final|preview|draft` | Resolution/quality preset (default final) |
| `--video-quality 1..=100` | Override H.264 quality (native QP = 51 - floor(q*50/100); higher is better/larger; 85→QP 9, 60→21, 40→31, 100→1) and JPEG quality for `.jpg`/`.jpeg` output (used directly as JPEG quality; otherwise the resolved encoding default/preset applies, default 85) |
| `--audio-bitrate <KBPS>` | Override AAC bitrate; range 16..=192 kbps for AAC (`invalid_argument` outside range) |
| `--encoding-preset web|balanced|high` | Exact preset mapping: `web` = video quality 55 + AAC 96 kbps; `balanced` = 70 + 128 kbps; `high` = 85 + 168 kbps. Explicit `--video-quality`/`--audio-bitrate` override the corresponding preset value. |
| `--dry-run` | Validate session/project/range/format/audio plan/encoding/fonts and return the render plan with `dry_run: true`; writes no media and creates no output directories |
| `--strict-warnings` (alias `--fail-on-warning`) | Any warning fails typed with warnings; incomplete output is removed/never published |
| `--normalize-audio` | Deterministic LUFS-targeted gain normalization before audio encode (MP4 AAC or WebM Opus; rejected for `.gif`/`.webp`) |
| `--target-lufs <LUFS>` | Target loudness for normalization (default -14; peak ceiling fixed -1 dBFS; finite range -70..=-5) |
| `--backend auto|cpu|gpu` | `cpu` deterministic reference; `auto` tries GPU then CPU; GPU fallback reports `gpu_cpu_fallback` |
| `--audio WAV` | External PCM16 WAV soundtrack for MP4 or WebM; replaces timeline audio mixing (rejected for `.gif`, `.png`, `.jpg`/`.jpeg`, and `.webp`) |
| `--split N` (alias `--split-jobs`) | N parallel worker processes (2–32), MP4 only, merged in frame order; rejected for `.webm`, `.gif`, `.webp`, `.png` |
| `--clip ID` | Render one timeline clip (relative range); not with `--split` |
| `--effect-plugin ID [--effect-params JSON]` | WASM effect plugin per frame; not with `--split` |

Quality preset mapping:

| Preset | Output scale | Native quality | Default AAC bitrate* |
| --- | --- | --- | --- |
| `final` | 1.0 | 85 | 168 kbps |
| `preview` | 0.5 | 60 | 128 kbps |
| `draft` | 0.25 | 40 | 96 kbps |

*Native AAC bitrate = `32,000 + quality*1,600` bps clamped to 32–256 kbps when
`--audio-bitrate` is omitted. `--video-quality`/`--audio-bitrate` override
the corresponding preset values. `--encoding-preset web|balanced|high` sets
exact defaults `(video quality, AAC kbps)`: `web` = (55, 96), `balanced` =
(70, 128), `high` = (85, 168); explicit quality/bitrate flags win. The
`encoding` summary reports the effective `video_quality`, optional
`audio_bitrate_kbps` (present when a flag or preset sets it), and `preset`.
For `.webm`, the resolved video/audio encoding mapping is reported in
`encoding` and is authoritative.

**Render summary and dry-run**: every render summary includes
`format`, `video_codec`, and `audio_codec` plus the existing fields `output`,
`clip` (if set), `frames`, `width`, `height`, `fps`, `backend`, `warnings`,
split metadata (`split_jobs`, `split_chunks`, `split_workers`,
`split_devices` when split), `limiter`, `encoding`, and `audio` (when audio is
present). Silent formats have no audio codec/audio block. `render start
--dry-run` runs all validation (project/session/range/format/audio plan/
encoding/fonts); on success it returns the planned resolution, fps, frame
count, output extension/codecs, encoding plan, audio plan, font source, and a
`warnings` array (empty for a valid plan) with `dry_run: true`; invalid
format/flag/audio combinations fail typed. It writes no output file and does
not create output directories. Use it to catch unsupported format/flag
combinations before a real render. JPEG/GIF/WebP still/clip limits (single
frame, palette quantization, 1-bit alpha, first-frame WebP decode) are listed
in [`docs/codecs.md`](codecs.md).

**File size expectations**: final-quality native H.264 is high-bitrate; a
1080p60 10-second final render can be ~100+ Mbit/s (roughly 125 MB or more,
a very large MP4). Reduce with `--quality preview|draft`, `--video-quality 50..70`,
`--encoding-preset web`, and `--audio-bitrate`. AAC encode/decode can raise
sample peaks by ~0.15 dB; leave headroom (default -1 dBFS ceiling helps).

**Warnings** (`warnings` array): missing assets, text warnings
(`missing_font`, `missing_glyph`, `text_truncated`), audio
analysis/clipping warnings, `gpu_cpu_fallback`, and unsupported features are
reported, not silent. `--strict-warnings` exits non-zero with a typed error
carrying warnings and removes incomplete output created by the failed render.

**Split rendering**: `--split N` requires MP4, `2 <= N <= 32`, at least N
frames, and no `--clip` or `--effect-plugin`. Workers honor preview/draft
scaling and render ranges merged in order. Each worker has its own memory,
cache, and limiter; size N to available RAM/CPU. `NINOCUT_GPU_DEVICES`
(comma-separated names or indices) assigns GPU adapters to workers. Split
metadata (`split_jobs`, `split_chunks`, `split_workers`, `split_devices`)
is in the response.

**Backends**: CPU is deterministic reference and handles gradients, masks,
text, effects, paths, HTML, and timeline audio. GPU backend uses wgpu where
possible and falls back to the CPU reference for unsupported display lists,
reporting `gpu_cpu_fallback`. Use `--backend cpu` for reference parity.

`render stop` and `render status` report/control render jobs (session
required).

## Codec commands (M24-M25)

Codec formats, encode/decode availability, limits, and render/asset support
are documented in [`docs/codecs.md`](codecs.md). `codec capabilities --json`
is global (no session, non-mutating) and returns the authoritative
machine-readable formats (including JPEG, Ogg Opus, Ogg Vorbis decode-only),
encode/decode availability, limits, and `render_outputs` (including
`.jpg`/`.jpeg`) report. All other codec commands require an active session
and keep paths inside the session folder; outputs are written atomically.
`codec probe` is non-mutating.

```pwsh
ninocut codec capabilities --json
ninocut codec probe .\media.ogg --session-id <ID> --json
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec jpeg .\frame.jpg .\frame.png --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound.wav --session-id <ID> --json
ninocut codec convert .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec webp .\frame.webp .\frame.png --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.mp3 .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.flac .\sound.wav --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.gif .\frames-out --session-id <ID> --json
```

- `codec probe` reports `format`: png, png-sequence, gif, webp, jpeg, wav,
  avi, mp4, mp3, flac, ogg, webm, matroska, or unknown, and adds an additive
  `info` object from `MediaInfo` (container; width/height; frame rate/count;
  `duration_ms`; `has_video`/`has_audio`; audio sample rate/channels/sample
  frames/duration; optional codec labels; fields absent or null when not
  derivable). It keeps the existing `path` and `format` fields.
- `codec jpeg <input> <output> [--quality 1..=100 default 85]` converts
  PNG <-> JPEG stills (output extension selects direction; atomic, session
  contained). `--quality` is validated on encode and ignored on JPEG -> PNG
  decode. JPEG decode expands grayscale to RGBA8; malformed input is typed.
- `codec ogg <input> <output> [--quality 1..=100 default 80]` converts WAV ->
  Ogg Opus (`.ogg`/`.opus`) or Ogg Opus/Vorbis -> WAV. Opus input must be
  48 kHz mono/stereo PCM16; quality maps through the native Opus bitrate
  mapping (mono 24-96 kbps, stereo 32-160 kbps). Vorbis encoding is not
  supported and fails typed; unknown Ogg codecs fail typed `unsupported`.
  `codec frames` is not applicable to audio-only Ogg and returns a typed error.
- `codec convert <input> <output> [--quality 1..=100] [--bitrate KBPS]`
  performs one session-scoped atomic conversion with the target format chosen
  by output extension. Images: inputs PNG/JPEG/WebP/GIF (first frame), targets
  PNG/JPEG/WebP. Audio: inputs WAV/MP3/FLAC/Ogg Opus/Ogg Vorbis, targets
  WAV/MP3/FLAC/Ogg Opus. Defaults: JPEG quality 85, Ogg Opus quality 80, MP3
  bitrate 192 (range 32..=320). `--quality` is valid only for JPEG/Ogg Opus
  targets and `--bitrate` only for MP3 targets; inapplicable flags and
  unsupported input/target combinations fail typed `invalid_argument` with no
  partial output. The JSON payload reports `kind`, `input_format`/`output_format`
  labels (`png`, `jpeg`, `gif`, `webp`, `wav`, `mp3`, `flac`, `ogg-opus`,
  `ogg-vorbis`), format details, quality or bitrate when used, and output bytes.
- `codec gif <input-dir> <output.gif> [--fps RATE default 30] [--once]` — PNG
  sequence to animated GIF; default emits an infinite-loop NETSCAPE extension,
  `--once` plays once. Alpha is thresholded at 128 and colours are
  deterministically quantized per frame.
- `codec webp <input> <output>` — PNG -> lossless WebP still or WebP -> PNG
  (WebP decode uses the first frame). `codec mp3 <input> <output> [--bitrate
  KBPS default 192, range 32..=320]` — WAV -> MP3 CBR or MP3 -> WAV (no
  gapless trim). `codec flac <input> <output>` — WAV -> lossless PCM16 FLAC or
  FLAC -> WAV (mono/stereo 8-96 kHz, exact samples).
- `codec frames` decodes GIF/WebP/JPEG/AVI/MP4/WebM (and Matroska subset) to a
  numbered PNG sequence; JPEG yields exactly one PNG frame; `--audio WAV`
  extracts container audio where present. Existing helpers remain:
  `codec h264` (PNG sequence -> H.264 MP4, optional `--audio` WAV and
  `--audio-codec aac|pcm`), `codec webm` (PNG sequence -> VP9/Opus WebM),
  `codec mp4` (PNG sequence -> MJPEG MP4), `codec avi` (PNG sequence -> MJPEG
  AVI), `codec apng` (PNG sequence -> APNG).
- JPEG/Ogg primitives are pure Rust and bounded (JPEG dimensions/pixels/bytes;
  Ogg pages/bytes/PCM samples; Opus 48 kHz mono/stereo, pre-skip; Vorbis decode
  mono/stereo). `codec capabilities --json` reports the authoritative numeric
  limits. Vorbis encoding, VP8, AV1, HEVC, ProRes, HE-AAC/SBR, animated WebP
  encoding, and hardware codecs remain unsupported natively.
- `audio analyze` and timeline mixing accept Ogg Opus/Vorbis in addition to
  WAV/MP3/FLAC and container audio streams.
- Codec errors map to the standard envelope: codec `unsupported` -> exit 10
  `not_implemented`, codec `io` -> exit 40 `io`, other codec errors -> exit 2
  `invalid_argument`. Render codec failures map `unsupported` to
  `invalid_argument`; render encode failures are `internal` (exit 50).
- Asset support: `asset import`/`asset relink`/`project validate` accept
  `png`, `gif`, `webp`, `jpg`, `jpeg`, `glb`, `gltf`, `mp4`, `webm`, `avi`,
  `wav`, `mp3`, `flac`, `ogg`, `opus`. GIF/WebP assets decode as the first
  frame and JPEG as its still frame for image nodes and timeline image clips;
  MP3/FLAC and Ogg Opus/Vorbis audio is supported by timeline mixing,
  `timeline audio`, and `audio analyze`.
- `codec.capabilities` and `codec.probe` are non-mutating, session-free for
  capabilities and session-scoped for probe; `codec.frames` writes PNG frames
  and `codec.jpeg|ogg|convert` mutate session files. Use `capabilities --json
  codec.convert` for exact flags.

## Performance, cache, and resource limiter

### Bounded CPU effects

CPU offscreen effect passes (blur, shadow, glow, color adjust) operate on
bounded regions derived from content bounds plus effect reach instead of
full-target buffers, preserving byte-identical output. CPU still handles
gradients/masks/text/effects; GPU fallback reports `gpu_cpu_fallback`.

| Situation | Basis | Guidance |
| --- | --- | --- |
| Small layer blur/glow/shadow/color adjust | Verified in code/tests (bounded region, byte-identical parity) | Cost scales with content bounds + reach, not full frame; still one pass per effect layer |
| GPU with gradients/masks/text/effects | Verified renderer behavior | Expect `gpu_cpu_fallback`; use `--backend cpu` for reference |
| Many small glow layers (e.g. 28) | Guidance (no timing benchmark claimed) | Replace decorative glows with radial gradient ellipses + `--blend-mode add`; reserve real glow for hero elements; merge where possible; use `--split` only with enough RAM/CPU |
| Full-frame blur/glow | Guidance | Reach is target-sized; lower resolution/output size; keep radius <= 128 px (clamp warning) |
| Long multi-core render | Guidance | `--split N` over frame ranges; size to CPU/RAM; each worker has its own cache |
| Render slower under pressure | Verified limiter behavior | Auto limiter may lower threads/cache and throttle frames; use `session start --no-limit` or adjust limits |

### Frame cache (from implementation)

- Per-`SceneRenderer` in-memory bounded LRU cache, default **256 MiB** of
  RGBA8 frame payload. `NINOCUT_FRAME_CACHE_BYTES` overrides at renderer
  construction (`0` disables; missing/non-numeric/negative uses default).
  No persistent disk frame cache.
- Cache key includes: scene content hash, asset-map content hash, frame index,
  rational fps numerator/denominator, render width×height, effective backend,
  forced HTML interaction states, and timeline overlays (id, opacity bits,
  content hash prefix).
- Cache hits return stored frame plus warnings and effective backend.
  Partial/dirty renders are not inserted; a dirty fallback to full render may
  populate the cache.
- After external `project.json` edits, run `project validate --stats` and
  render/inspect again; do not assume anything beyond the content-hash key
  above.

### Resource limiter

Sessions use an adaptive limiter by default: it samples RAM/CPU, reports
effective RAM/thread limits and throttle percent, can lower the frame-cache
budget under memory pressure, and adds frame pacing delays (up to 2 seconds per
frame). It changes speed, not rendered pixels or frame timing. `session start
--no-limit` disables it; `--limit-ram SIZE`, `--min-ram SIZE`, and
`--sample-seconds N` configure it. Render responses include a `limiter`
report; `resources [--probe] [--frames START:END]` reports the global budget
and split plan. Split workers each render ranges in their own processes.

## Inspection, validation, and contact sheets

- `project validate [--stats]` — see Project commands.
- `node show ID [--frame N] [--fps RATE]` and `node bounds ID [--frame N]
  [--fps RATE]` — effective node, sampled animation values, and
  measured/animated bounds/anchor mode/visibility/opacity.
- `inspect --frame N [--values] [--reference PATH] [--output PATH]
  [--evidence DIR] [--fps RATE] [--backend auto|cpu|gpu]` — frame metadata
  (dimensions, alpha stats, mean luma, perceptual hash, warnings). `--values`
  adds sampled animation values per node/channel at the frame.
- `inspect --timeline START:END [--output PATH] [--evidence DIR] [--fps RATE]
  [--backend ...]` — metadata for every frame in the range.
- `inspect --timeline START:END --sheet DIR [--step N] [--columns N]
  [--cell-width PX] [--cell-height PX]` — writes a contact-sheet PNG plus JSON
  manifest (storyboard) using `ninocut-verify`. Use the manifest for frame/cell
  mapping instead of writing custom sheet scripts.
- `inspect --reference PATH` — global/windowed SSIM, RGB PSNR, perceptual
  hashes with Hamming distance, per-pixel difference stats. Media references
  (MP4, WebM, Matroska, AVI, PNG) are decoded with native Rust codecs.
- `inspect --evidence DIR` — writes `evidence.json`, `frame.png`, up to 64
  issue crops with sanitized names, optional `difference.png`, metrics, and
  relative links.
- `timeline audio` and `audio analyze <FILE>` — audio mix/file metrics and
  warnings.
- `project export-html` — structural frame export; see the `html-scenes`
  skill.

## Existing helper command groups

These already-implemented groups remain available; use `capabilities --json`
for full flags. Session requirement follows the rules in "Sessions and
containment":

- **Native codec commands:** `codec capabilities` is global (no session) and
  reports formats (including JPEG, Ogg Opus, Ogg Vorbis decode-only),
  encode/decode availability, limits, and render outputs; session-required
  commands are `codec jpeg` (PNG <-> JPEG, `--quality 1..=100` default 85),
  `codec ogg` (WAV <-> Ogg Opus / Ogg Vorbis -> WAV, `--quality 1..=100`
  default 80), `codec convert` (single-file image/audio conversion with
  `--quality`/`--bitrate`), `codec gif` (PNG sequence -> animated GIF,
  `--fps RATE` default 30, `--once` for play-once), `codec webp` (PNG <->
  lossless WebP still), `codec mp3` (WAV <-> MP3, `--bitrate KBPS` default
  192, range 32..=320), `codec flac` (WAV <-> FLAC), plus `codec probe`
  (recognizes JPEG/Ogg and returns additive `info` metadata), `codec h264`,
  `codec webm`, `codec mp4`, `codec avi`, `codec frames` (now also decodes
  JPEG to one PNG frame; GIF/WebP to PNG sequences; optional `--audio WAV`
  extraction), and `codec apng`. See [`docs/codecs.md`](codecs.md) for the
  full matrix, limits, and render/asset support.
- **Global font/text inspection and user fonts:** `font list [--contains
  TEXT]` and `text measure ...` are global, non-mutating commands that inspect
  the render font source and measure text layout without rasterizing; `font
  import <FILE> [--name NAME] [--replace]` and `font remove <NAME>` are global
  mutating commands that manage the persistent user font directory. See
  "Fonts and text layout".
- **AI helpers:** global configuration/model commands `ai providers`,
  `ai models list`, `ai models presets`, `ai models install-preset`,
  `ai models install`, `ai models resolve`; session-required output commands
  `ai tts` and `ai stt`.
- **Plugins:** plugin registry/marketplace commands are global (see the
  `plugin-usage` skill and `docs/plugin-sdk.md`/`docs/plugin-development.md`);
  `render start --effect-plugin` is session-required and incompatible with
  `--split`.

## History and checkpoints

Checkpoints remain the only history persistence format:
`checkpoint create --label NAME --session-id <ID>`, `checkpoint list`,
`checkpoint restore <ID>`, and `checkpoint compare <A> <B>`. They store hash-
verified scene snapshots in the existing checkpoint schema; no separate project
snapshot/history format is introduced. Checkpoint commands require the active
session ID like every other project command.

## Extension points

The engine model is authoritative. New engine primitives add their typed
fields to `ninocut-scene`/`ninocut-anim`/`ninocut-engine` first, then extend
`crates/ninocut-cli/src/editor_cli.rs` and the matching module under
`crates/ninocut-cli/src/editor/` with explicit flags/branches. Shared
session/project resolution, time/value/gradient/path parsers, transactional
node update, transactional timeline mutation, atomic persist + watcher notify,
and JSON/human output plumbing keep new commands consistent with validation,
containment, and deterministic output. The CLI runs parsing and dispatch on a
dedicated 16 MiB-stack thread so the growing command surface stays safe on
Windows debug main-thread stacks.
