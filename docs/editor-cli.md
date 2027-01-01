# AI Editor CLI

NinoCut exposes the complete currently implemented project, scene, asset,
animation, timeline, audio, and HTML interaction-state model through explicit
JSON CLI commands. Every command accepts the global `--json` flag and emits
exactly one `ninocut.cli/v1` envelope on stdout. The sole documented
streaming exception is `ninocut events --follow --json`, which emits one
complete compact `ninocut.event/v1` record per stdout line (NDJSON, schema
`schemas/event.schema.json`); see "Live event stream (`events`)".
`capabilities --json [COMMAND]` is the authoritative command list and flag
metadata.

This document describes ADR 0015 as amended through M28 (M23 editor
ergonomics, animation/model extensions, rendering/audio controls, and
diagnostics; M24 expanded native codecs, precision AI commands, and bundled
skills; M25 JPEG/Ogg codecs, `codec convert`, `font list`, `text measure`,
`animation evaluate`, and the zero-trial playbook; M26 VP8/AV1/HEVC/ProRes/Ogg
Theora/WebP lossy+animated/HE-AAC/MP3 VBR+gapless/extended FLAC/Vorbis encode
and multichannel Ogg codecs, animated GIF/WebP assets, all-format split
rendering, dynamic audio mastering, the music arranger, full 2D/3D GPU parity,
user font management, and portable Linux GLIBC 2.35 builds; M28 audio effect
plugins/CLI (`audio effect`, render audio plugin flags), persistent plugin state
(`effect.state_bytes` + DSL `state` arrays), custom-sized plugin output,
per-node plugin effects (`node plugin-effect`), `.mov`/`.ogv`/`.ivf`/
`.hevc` render outputs and video assets, FLAC 32-bit, Ogg `--stream`/`--serial`
decode selection, the maintainable hardware codec framework/probe, true
region-sized 2D GPU rendering, Linux lavapipe GPU CI, and real 3D GPU
clipping/occlusion counters; M29 keyframed node plugin effect parameters via
`plugin_effect.<index>.<param>` generic channels (`generic.vec2`/`generic.vec3`/
`generic.vec4` channel types) and the GPU node plugin effect path using bounded
scratch-region readback/upload without full CPU fallback). New fields are
additive within the v1 CLI
envelope. For codec formats, limits, encode/decode behavior, and render format
support see [`docs/codecs.md`](codecs.md).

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

Enabled installed v3 plugins whose manifest declares `skills` also contribute
skill files: root `SKILL.md` becomes `skills/plugin-<safe-id>/SKILL.md` and
`skills/<slug>/SKILL.md` becomes
`skills/plugin-<safe-id>-<slug>/SKILL.md`. They are listed in the JSON
`skills`/`files` arrays and counted in `written`; disabled plugins and plugins
without skills add nothing. With no enabled plugin skills the output is
unchanged (`written: 9`, `skills: 8`). Plugin skill paths are validated
relative safe paths, non-empty UTF-8, max 256 KiB per file / 1 MiB per plugin.

## Sessions and containment

M20/ADR 0016 makes sessions folder-owned and strict: every editor, project,
asset, animation, timeline, render, capture, inspect, checkpoint, codec, and
audio output/media command requires an active session ID.

```pwsh
ninocut session start --folder .\existing-folder --label edit --json
ninocut project create "Demo" --session-id <ID> --json
```

- **Global (no session required):** `version`, `status`, `capabilities`,
  `font list|import|remove`, `text measure`, `codec capabilities`,
  `codec hardware`, `audio instruments`, `session
  start|list|show|update|stop`, `install`, `uninstall`, `update`, daemon
  commands (`start`, `stop`, `logs`), `resources`, `events` (global,
  non-mutating; `--session-id` optionally scopes it), `--get-skills` (including
  enabled installed plugin skills), plugin registry/marketplace commands and
  `plugin install-official`, and AI model/config commands. `font list`,
  `text measure`, `codec capabilities`, `codec hardware`, and `audio
  instruments` are non-mutating; `font import` and `font remove` are global
  mutating commands that write the persistent user font directory.
- **Session-required (`--session-id ID`):** `project.*`, `node.*`,
  `asset.*`, `animation.*` (including `animation evaluate`), `timeline.*`,
  `render.*`, `capture`, `inspect`, `checkpoint.*`,
  `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac|gif|webp|mp3|flac|jpeg|ogg|convert|probe|frames|h264|webm|mkv|mp4|avi|apng`,
  `audio synth`, `audio analyze`, `audio compose`, `audio master`,
  `audio effect`, `audio react`, and AI output commands (`ai tts`, `ai stt`).
  There is no implicit/current session and no legacy no-ID fallback.
- `session start --folder DIR [--label L] [--id ID] [--no-limit]
  [--limit-ram SIZE] [--min-ram SIZE] [--sample-seconds N]` requires an
  existing directory. `--id` is optional (1–64 characters: letters, digits,
  `.`, `_`, `-`). `--no-limit` disables the adaptive resource limiter for
  the session (conflicts with `--limit-ram`).
- Only one live session and one project are allowed per canonical folder;
  state and snapshots live under `<folder>/.ninocut/`. A new session in the
  same folder resumes the last saved state. Existing symlink/junction/reparse
  components or non-regular metadata files under `.ninocut/` (including
  snapshots) reject reads and writes with typed `invalid_state`.
- Asset import source files, `--markup-file`, `--metadata-file`,
  `--commands-file`, and output files (`project export-html --output`, render
  outputs, audio synth outputs, inspect reports/sheets/evidence) must stay
  inside the active session folder.
- Shared editor project saves (`save_project`/`save_project_prepared`) go
  through atomic saves (temp sibling + fsync + rename), validate the active
  session before writing, and notify the session watcher. If session validation
  or watcher notification fails, changed project files are rolled back to the
  exact original bytes (or original absence) while the file still matches the
  bytes written; concurrent external edits are preserved and
  rollback/notification failures are reported in the typed error. Asset copies
  use a temporary file + rename.
- A hidden per-session watcher autosaves dirty folder state about every 3
  seconds and on explicit flush/shutdown; its token is passed through
  `NINOCUT_WATCHER_TOKEN`, not process arguments. `session show/list` report
  `status: "watcher_dead"` only when the watcher ping fails and its recorded
  PID is no longer alive; a live recorded PID keeps the session `active` and
  blocks takeover. Run `session stop --id <ID>` (or `--session-id <ID>`) to
  flush and end the session; stop verifies recorded watcher PIDs before forced
  termination and keeps the lock/index when it cannot verify or stop a live
  process.
- Stale/unreadable session-index entries are skipped during scans. Human
  `session list` prints `warning: skipping unavailable session ...` to stderr
  for each one; `--json` mode (`session list --json`, `render start --json`,
  `capture --json`) suppresses these stderr warnings so stderr stays quiet for
  JSON pipelines while stdout remains the single JSON envelope. `session list
  --json` returns `sessions`, `count`, `skipped`, and `unavailable`
  (`[{id, message}]`); genuine scan errors still return a typed error envelope.

## Discovery and status

Use `capabilities --json [COMMAND]` instead of probing:

```pwsh
ninocut capabilities --json
ninocut capabilities --json render.start
ninocut capabilities --json node.create
ninocut status --json
```

- Every capability entry (generated from clap) includes canonical path
  (`command`), summary, `implemented`, `requires_session`, `mutating`,
  optional `mutating_flags` (only on conditionally mutating commands such as
  `project.doctor`, whose `--apply-safe` flag is the sole mutating flag, and
  `project.template.vary`, whose `--out-dir` flag is the sole mutating flag), and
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
  M26 adds `codec.vp8`, `codec.av1`, `codec.hevc`, `codec.prores`,
  `codec.theora`, `codec.heaac`, `codec.hardware`, `audio.compose`;
  `codec.dnx` adds DNxHD/DNxHR MOV encode/decode (with `codec.probe`,
  `codec.frames`, `codec.convert` audio extraction, and `.mov` assets);
  `codec.mxf` adds MXF (OP1a/OP-Atom VC-3 with optional PCM16 audio, with
  `codec.probe`, `codec.frames`, `codec.convert` audio extraction, and `.mxf`
  assets), `codec.apv` adds raw APV (RFC 9924 `.apv`, profiles
  `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10`, optional
  fixed `--qp`, `codec.probe` format `apv`, `codec.frames`, and `.apv`
  `video_apv` assets; video-only, not a `codec.convert` target); `codec.probe`,
  `codec.frames`, timeline/scene video assets, and `inspect --reference` also
  accept raw MPEG-2/MPEG-1 video elementary streams (`.m2v`/`.mpv`/`.m1v`,
  content-detected `mpeg2video`/`mpeg1video`, asset kinds
  `video_mpeg2`/`video_mpeg1`; decode-only v1, no encode command, video-only,
  not a `codec.convert` target), and `codec.av1`,
  `audio.compose`,
  `audio.instruments`, and `audio.master`. M28 adds implemented
  `audio.effect` (session-required, mutating), `node.plugin-effect.add`,
  `node.plugin-effect.update`, `node.plugin-effect.remove`,
  `node.plugin-effect.list`, and the render flags
  `--audio-effect-plugin`, `--audio-effect-params`, `--audio-effect-preset`,
  `--effect-fuel-limit`, `--video-codec`. M38 adds `audio.react`
  (session-required, mutating; `--dry-run` reports without writing).
  `font.list`, `text.measure`, `codec.capabilities`, `codec.hardware`, and
  `audio.instruments` are global non-mutating (`requires_session: false`,
  `mutating: false`); `font.import` and `font.remove` are global mutating
  (`requires_session: false`, `mutating: true`); `codec.probe` and
  `animation.evaluate` are session-scoped and non-mutating; `codec.frames`
  (writes PNG frames),
  `codec.jpeg|ogg|convert|gif|webp|mp3|flac|vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac`,
  `audio.compose`, `audio.master`, `audio.effect`, and `audio.react` are
  session-scoped and mutating.
- `status --json` includes a `fonts` report with `source`, `faces`,
  `face_count`, `families`, `family_count`, `family_names`, `ninocut_fonts`,
  `user_fonts`, `user_fonts_count`, `user_font_faces`,
  `user_font_family_count`, `user_font_families`, `sources`, and optional
  `error`.
- `ninocut --help` starts with the AI-agent notice and documents environment
  variables including `NINOCUT_FONTS` and `NINOCUT_USER_FONTS`.

## Live event stream (`events`)

`ninocut events [--follow] [--project FILE] [--inspect FILE]... [--evidence PATH]... [--interval-ms MS] [--max-events N] [--since N] [--json]`
is a global, non-mutating observer of existing local state. It never edits
projects/sessions, never starts background work, and uses only local files
plus the existing loopback daemon/watcher endpoints (no hidden network).
Without `--session-id` it observes all live sessions (id-sorted, max 64) and
their open projects; with `--session-id ID` it scopes to that active session,
its open project (unless `--project` overrides), and session-contained
`--inspect`/`--evidence` paths. `--project FILE` alone works without a
session and accepts a project or scene JSON file.

**Record schema (`ninocut.event/v1`, `schemas/event.schema.json`).** Each
record is `{schema, sequence, event, source, payload}` with
`schema: "ninocut.event/v1"`; `sequence` is an integer >= 1 increasing
monotonically per stream starting at `--since + 1`; `event` is one of
`project.updated`, `session.updated`, `render.started`,
`render.progress`, `render.completed`, `render.failed`,
`render.cancelled`, `inspect.warning`; `source` is `project`,
`session`, `daemon`, or `inspect`. Records contain no wall-clock
timestamps and no randomness; null is used for absent optional values. Every
emitted record is validated against the schema before output.

| Event (source) | Payload fields | Real source and emission rule |
| --- | --- | --- |
| `project.updated` (`project`) | `path`, `exists`, `valid`, `revision`, `scene_hash`, `byte_length` | Observed project/scene JSON file. `path` is canonical display path; `revision` is lowercase SHA-256 hex of raw file bytes (null when missing/unreadable/oversized); `scene_hash` is the `Scene` content hash hex for valid project/scene JSON (null when invalid). Emitted once per actual state change (raw bytes change); identical rewrites and repeated polls emit nothing new. |
| `session.updated` (`session`) | `session_id`, `folder`, `label`, `project`, `project_file`, `status`, `seq`, `project_hash`, `watcher_pid` | Live folder-owned session projection from existing session state/watcher/index files (stored wall-clock timestamps intentionally omitted). Emitted when label, project, status (`active`/`watcher_dead`), persisted state `seq`, `project_hash`, or watcher pid changes. |
| `render.started` / `render.progress` / `render.completed` / `render.failed` / `render.cancelled` (`daemon`) | `job_id`, `project`, `output`, `state`, `progress`, `message`, `error` | Local engine daemon `Status` job snapshot; `project` and `output` are the resolved paths contained in the selected session folder (or daemon workspace). A newly observed queued/running job emits `render.started`; running progress/message/state changes emit `render.progress`; `completed` -> `render.completed`, `failed` -> `render.failed`, `stopped` -> `render.cancelled`. Daemon `started_at`/`finished_at` wall-clock fields are intentionally omitted. Duplicate polls of the same job state/progress emit nothing; terminal jobs stay quiet. |
| `inspect.warning` (`inspect`) | `path`, `source`, `kind`, `frame`, `severity`, `code`, `message`, `node` | Saved `inspect --output FILE` report (`source: "inspection_report"`): `warnings` -> `kind: "render_warning"` (severity `warning`) and saved `feedback.issues` -> `kind: "feedback_issue"`. Saved evidence manifests (`source: "evidence_manifest"`, `inspect --evidence DIR` -> `evidence.json`): `crops` -> `kind: "evidence_crop"`, `skipped` -> `kind: "evidence_skipped"`. `node` is the node/object id when named. `--inspect FILE` is repeatable (max 32). `--evidence PATH` accepts a manifest file or a directory scanned deterministically (depth <= 3, max 32 sorted `evidence.json` manifests). |

**Non-follow snapshot (`events --json`, default).** Emits exactly one
`ninocut.cli/v1` success envelope with `command: "events"` and `data`:
`follow: false`, `events` (array of `ninocut.event/v1` records in
deterministic source order: sessions by id, projects by canonical path,
daemon render job, inspect/evidence sources by path), `count`, `since`,
`last_sequence` (`since + count`; pass it to a later `--since` to continue
numbering), `truncated`, `sources` (`project.paths`, `session.ids`,
`daemon.available`/`daemon.job_id`, `inspect.paths`, `evidence.paths`),
and `limits` (snapshot 256 events, 64 sessions, 32 inspect/evidence
sources, 256 records per source, 32 evidence manifests). Snapshot emits the
current observed state for each source (e.g. current job maps queued/zero-
progress running -> `render.started`, running with progress > 0 ->
`render.progress`, completed/failed/stopped -> terminal event; all current
report/evidence warnings). `--max-events N` (1..=1000000) caps emitted
snapshot events and sets `truncated: true` when capped. Repeated snapshot
runs over unchanged state are byte-identical. Without `--json` the same
events print as human `[sequence] event payload` lines (or `no events`).

**Follow streaming (`events --follow [--json]`).** The initial observation
is a silent baseline (no synthetic initial events); only subsequent observed
changes emit records. `--interval-ms MS` (requires `--follow`, default 500,
range 25..=60000) bounds polling latency; the clock is used only for sleeping
between polls, never in records. `--max-events N` exits cleanly (code 0)
after N emitted records. Closed stdout/pipe is detected on the next write and
stops cleanly (code 0); with explicit `--session-id`, stopping/removing the
session ends the stream cleanly (code 0). Ctrl+C/SIGINT uses platform default
termination; every record is a single complete line write + flush, and no
state is persisted. `--follow --json` is the documented streaming protocol:
stdout contains zero or more complete compact `ninocut.event/v1` JSON records,
one per line, each terminated by `\n` and flushed immediately; no
`ninocut.cli/v1` envelope is written into the stream and logs/diagnostics go
only to stderr. Startup validation failures (before any event) still emit one
`ninocut.cli/v1` failure envelope on stdout with a nonzero exit code; an
unexpected runtime stream failure after records have begun writes a diagnostic
to stderr and exits nonzero without writing non-event JSON lines. `--follow`
without `--json` streams human `[sequence] event payload` lines with the same
stop rules.

**Errors.** Invalid options (`--max-events 0`, out-of-range
`--interval-ms`, `--since 18446744073709551615`, `--interval-ms` without
`--follow`, >32 `--inspect`/`--evidence` args) -> `invalid_argument`
(exit 2); missing project/session/inspection report/evidence manifest ->
`not_found` (20); invalid JSON/schema in project, inspection report, or
evidence manifest -> `invalid_argument` (2); malformed daemon endpoint file or
invalid daemon status -> `invalid_state` (30); a missing daemon endpoint file
means the daemon source is simply unavailable (not an error); session
containment violations -> `invalid_state`/`not_found`.

**Honest limits.** Observation is polling-based (no push/watch channel), so
latency is bounded by `--interval-ms` plus source read time and intermediate
daemon job transitions between polls can be missed (daemon keeps only the
current/last job snapshot). No historical event log exists: `--since N` only
starts sequence numbering at N+1 and never replays skipped events. State/history
memory is bounded (no event history retained; per-source last observation/keys
only; documented caps above) and file reads are bounded (project/scene 64 MiB,
inspection/evidence 16 MiB; evidence directory scan depth <= 3, <=512 visited
entries). During follow, transiently unreadable/invalid project files emit
`project.updated` with `exists/valid` and null hashes; transiently
unreadable/invalid inspection/evidence sources are skipped until valid
(unchanged warnings do not duplicate; removed warnings emit no removal event
and an identical warning reappearing emits again). Sessions removed in global
mode emit no synthetic removal event; a stopped daemon simply stops producing
render events (no fake cancellation). Daemon disappearance mid-stream does not
emit an event; daemon job timestamps and all wall-clock values are omitted,
local-only, no external/unsubscribed sources.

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
  error envelope. Optional additive `error.context` object carries structured
  details for commands that need them (project patch conflicts and
  `stale_revision` include `kind`, operation/node/field or expected/actual).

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
- **Style-suffix aliases** when the exact family name is absent: trailing
  `Italic` or `Oblique` selects the base family with that request, and combines
  with a weight suffix (`"Times New Roman Italic"`, `"Times New Roman Bold
  Italic"`). An explicit non-default `--font-style` wins over a suffix; the
  default `normal` yields to it.

Face selection matches the closest available face by style and weight across
system, bundled, and persistent user fonts (including italic-only imported
faces such as `InstrumentSerif-Italic.ttf`, family `Instrument Serif`):
italic prefers italic, then oblique, then normal; oblique prefers oblique, then
italic, then normal. When the selected face is upright, cosmic-text applies
its synthetic 14-degree fake-italic skew for both italic and oblique requests
(advances are unchanged); synthetic emboldening is not generated. A family
without a slanted face therefore renders with that synthetic skew and no
`missing_font` warning; a missing family still emits `missing_font`.

Rendering determinism requires the same font bytes and build: pin
`NINOCUT_FONTS` or use an identical install/machine.

Text node flags:

| Flag | Meaning |
| --- | --- |
| `--content TEXT` (alias `--text`) | Text content |
| `--font-family FAMILY` | Family name, comma-separated fallback list, or weight/style-suffix alias |
| `--font-size PX` | Font size (> 0) |
| `--font-weight 1..=1000` | CSS numeric weight |
| `--font-style normal|italic|oblique` | Slant request (default `normal`, omitted in serialized style JSON when normal) |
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
- `text_style.font_style` accepts `normal`, `italic`, or `oblique`
  (default `normal`, omitted from serialized JSON when normal so existing
  scene/project/checkpoint JSON and hashes are unchanged). `--font-style`
  works on `node create`/`node update` and `text measure`; `text measure`
  echoes `font_style` in its payload. `--font-family "Times New Roman Italic"`
  and `--font-style italic` both select the italic face; an italic-only face
  imported with `font import` (for example `InstrumentSerif-Italic.ttf`, family
  `Instrument Serif`) resolves by family, explicit style, or suffix alias.
  Face selection uses the closest available face: if a family has no
  italic/oblique face, the upright face is used with cosmic-text's synthetic
  14-degree fake-italic skew for italic/oblique requests (widths unchanged); no
  synthetic emboldening is applied.

Distinct text warning codes:

| Code | Details |
| --- | --- |
| `missing_font` | Requested family not found; identifies requested family and fallback family or none |
| `missing_glyph` | Character has no glyph; identifies character/codepoint, paragraph, and family |
| `text_truncated` | Hidden lines from `max_lines` or box height; includes hidden line count |
| `unsupported_stroke_on_text` | Text nodes do not render `material.stroke` or `material.stroke_gradient`; the stroke is skipped deterministically on CPU and GPU (fails `--strict-warnings`) |

### Font enumeration: `font list`

`font list [--contains TEXT]` is global (no session, non-mutating) and loads
the same font source as render/inspect/capture/export-html/status and
`text measure`: system + bundled + embedded fallback + persistent user fonts,
or only `NINOCUT_FONTS` + embedded fallback when that explicit override is set
(user fonts excluded). The payload reports `source`, `face_count`,
`family_count`, `families` (sorted family names, optionally filtered by
case-insensitive substring `TEXT`), `faces` (deterministically sorted face
metadata: `family`, `style`, `weight`, `post_script_name`, `monospaced`;
filtered by the same `contains` text on `family`), the applied `contains` filter,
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
| `--font-family FAMILY` | `sans-serif` | Family or comma-separated fallback list (same resolution as text nodes, including weight/style-suffix aliases) |
| `--font-size PX` | `16` | Font size (> 0) |
| `--font-weight N` | `400` | Numeric weight |
| `--font-style normal|italic|oblique` | `normal` | Slant request |
| `--line-height F` | `1.2` | Line-height multiplier |
| `--letter-spacing PX` | `0` | Extra glyph advance |
| `--align left|center|right|justify` | `left` | Horizontal alignment |
| `--max-width PX` | none | Wrap width |
| `--box-size auto|W,H` | `auto` | Auto-size to measured text or fixed box |
| `--anchor X,Y` | `0,0` | Anchor coordinates |
| `--anchor-mode legacy|pivot` | `legacy` | Anchor/bounds formula |

The payload reports `content`, `font_family`, `font_style`, `layout` (`width`,
`height`, `line_count`, `lines` line boxes, and serialized `TextWarning`
objects), the effective `box` (`mode`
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

## Image editor mode

Use `image create` to open a layered still in a fresh session. It uses the
standard project schema and scene renderer. Edits persist through the existing
node and project commands. No timeline setup is required. `image export` also
works on existing projects and can select a frame from an animation.

```pwsh
# The folder already exists and contains the source file.
$id = (ninocut session start --folder ./photos --json | ConvertFrom-Json).data.id
ninocut image create Poster --input ./photos/photo.jpg --width 1200 --height 900 --fit cover --session-id $id --json
ninocut node effect add base --type color_adjust --saturation 0.6 --session-id $id --json
ninocut node create --kind rect --id stripe --size 1200,12 --fill "#ffa24a" --session-id $id --json
ninocut node list --session-id $id --json
ninocut image export --crop 150,0,900,900 --output ./photos/square.png --session-id $id --json
```

Both commands require `--session-id`. Use paths inside that session folder.
Run `capabilities image.create --json` or `capabilities image.export --json`
for flag metadata.

### Create an editable still

`image create NAME [--input FILE] [--width W] [--height H] [--fit MODE] [--background HEX]`

- Creation reserves a new folder under the session root using the sanitized
  project name. The session must have no existing project.
- With `--input`, the engine decodes a private copy of the image in
  `assets/source.EXT` (256 MiB input limit). See [image assets](#asset-commands)
  for supported formats. The source dimensions set the default canvas size.
  One supplied dimension preserves aspect ratio with nearest-integer rounding.
  With two dimensions the image fits that canvas using `contain` (default),
  `cover`, `fill`, or `none`. Animated assets sample the selected frame at export.
- Without input, supply both dimensions and omit `--fit`. The new canvas has
  no layers. The background defaults to transparent `#00000000` in both modes.
- The JSON data includes `session`, `project`, `root`, `opened`, `width`, `height`,
  `background`, and `source`. A blank canvas has a null source. Otherwise
  `source` holds the asset ID `source`, node ID `base`, and project-relative `path`.
- Use `node update base`, `node mask`, `node effect`, or `node plugin-effect` to
  edit the source layer. Use `asset import` and `node create` for new layers.
  Inspect with `project info`, `node tree`, and `inspect --frame 0`.

### Export a still

`image export --output FILE [--project FILE] [--frame N] [--backend cpu|gpu|auto] [--width W] [--height H] [--crop X,Y,W,H] [--flip horizontal|vertical] [--rotate 0|90|180|270]`

1. Render frame zero by default, using the open project and CPU. Set one
   dimension to scale proportionally or both to render at an exact size.
   Canvas and render sizes are limited to 1–16,384 per side and 67,108,864
   pixels in total. Nonblank render warnings block export.
2. Crop in rendered pixels from the top left. The rectangle must be nonempty
   and completely inside the frame.
3. Mirror horizontally (left/right) or vertically (top/bottom), then rotate
   clockwise. Quarter turns exchange width and height.
4. Write a new sRGB file. PNG and lossless WebP preserve straight RGBA8 alpha.
   JPEG (`.jpg` or `.jpeg`, quality 95) requires opaque pixels. For transparent
   content choose PNG/WebP or set an opaque `project update --background` first.

Export leaves the project unchanged. Existing destinations are refused with
`invalid_state`. Invalid geometry, unsupported extensions, and JPEG alpha loss
return `invalid_argument`. JSON data reports `session`, `project`, `output`,
`format`, `frame`, final `width` and `height`, `backend`, `bytes`, and the lowercase
`sha256` of the encoded file.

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
| `--adjustment [BOOL]` | Group adjustment layer (bare flag means `true`; `false` clears); see Adjustment layers |

### Composite groups, opacity, and blend modes

- **Container compositing:** a `group` node with children, an `html` node
  with materialized children, and any node with both own content and children
  composite their own paint and descendants into an isolated group. The node's
  `opacity` and `blend_mode` apply once to the flattened result, not
  separately to each child, so two overlapping opaque children inside an
  opacity-0.5 group flatten to alpha 0.5 (sRGB ~188 over black) instead of
  ~0.75. Masks, track matte, and plugin effects share that group wrapper in the
  documented order (masks -> matte -> effects -> opacity/blend); native
  effects on `group` or materialized `html` nodes remain unsupported with
  `unsupported_effect_on_group`.
- **Leaf HTML/CSS opacity:** a childless `html` node paints its whole
  document into one group so node opacity, blend mode, masks, effects, and
  matte apply once to the flattened HTML result. CSS `opacity` below 1 on an
  HTML element likewise wraps that element's box decorations, text, and
  descendants in a group before applying the element opacity once. Single
  box/text layers keep their existing opacity result.
- **Renderer isolation:** CPU and GPU renderers flatten a `normal`/opacity-1/
  unclipped/unmasked/unaffected group only when no descendant uses a non-normal
  blend mode; otherwise the group renders into its transparent isolation
  buffer so a descendant `multiply`/`screen`/`add`/`overlay` blends
  against the group content rather than the scene backdrop. Simple neutral
  groups keep the direct-paint fast path.
- **HTML frame export parity:** a group or HTML-container node with a
  non-normal blend mode is emitted as a per-node `raster_fallback` tile with
  `blend_mode: approximate`; group/container opacity below 1 is reported as
  `opacity: approximate` because browser per-child opacity can differ from
  NinoCut's flattened group opacity.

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
- **Radial center units:** `--fill-gradient-center x,y`,
  `--stroke-gradient-center x,y`, and gradient JSON `center` are node-local
  pixels relative to the content box top-left, not normalized `0..1` (default
  `0,0`). A 400x200 rect's center is `200,100`; `0,0.42` is on the left edge.
  Radial gradients size to the farthest content-box corner (`circle`: center to
  farthest corner; `ellipse`: box aspect ratio through that corner). Stop
  positions remain normalized `0..1`.

- Linear gradients accept `--fill-gradient-angle` / `--stroke-gradient-angle`
  (CSS convention) and reject shape/center flags. Radial gradients accept
  shape/center and **reject the angle flag** with `invalid_argument`
  (`--fill-gradient-angle` / `--stroke-gradient-angle` apply only to linear
  gradients); omit the angle flag for radial gradients.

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
- **Stop alpha and interpolation:** gradient stop colors honor per-stop alpha
  (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or JSON `{r,g,b,a}`), so
  `#2e6bff@0` -> `#2e6bff00@1` fades to transparent. Stops interpolate
  premultiplied in linear light on both CPU and GPU (visible RGB is not
  darkened as alpha approaches zero), and PNG output preserves the resulting
  alpha. Opaque stops render one continuous gradient across the whole shape
  with no center seam.

### Kind properties

- **group**: no own paint; `--adjustment [BOOL]` marks a childless group
  as an adjustment layer (see Adjustment layers).
- **rect**: `--size W,H`, `--corner-radius PX` (uniform), or individual
  `--corner-top-left`, `--corner-top-right`, `--corner-bottom-right`,
  `--corner-bottom-left`.
- **ellipse**: `--size W,H` bounding box (stored as radii W/2,H/2).
- **image**: `--asset ID`, `--size W,H`, `--fit contain|cover|fill|none`,
  `--corner-radius PX` (uniform; alias `--corner-radii`), or individual
  `--corner-top-left`, `--corner-top-right`, `--corner-bottom-right`,
  `--corner-bottom-left`. Native rounded corners clip the image and its fit
  box in node-local space on CPU and GPU, including rotated nodes/groups, so
  they do not require a rect mask and do not emit `clip_approximated`. All
  four radii are supported exactly for image nodes (unlike rect nodes, whose
  non-uniform radii are approximated with the minimum radius). JSON stores
  `corner_radii` with non-negative finite values and omits the field when
  all radii are zero. Image corner radii are a hard analytic clip only: no
  border, background fill, or feather (image material strokes remain
  unsupported; use a mask for feather). Non-`fill` images (`cover`,
  `contain`, `none`) without corner radii also clip exactly in node-local
  rect space on CPU/GPU, including rotated/scaled nodes/groups, and do not
  emit `clip_approximated` (see Warnings); `fit: fill` avoids the fit clip.
- **text**: flags in the Fonts and text layout section.
- **video**: `--asset ID`, `--size W,H`, `--source-in`/`--source-in-frame`,
  `--source-out`/`--source-out-frame` / `--clear-source-out`, `--speed`,
  `--volume`, `--looped BOOL`.
- **html**: `--markup HTML` or `--markup-file FILE`, `--size W,H`. Files are
  regular UTF-8 files up to 4 MiB inside the active session folder. CSS import
  uses CSS transform axes in y-down coordinates (clockwise `rotate()`,
  `skewX()` shears x and `skewY()` shears y) around the element center;
  relative percentage insets resolve against the containing block content box
  (vertical percentages behave as `auto` when its height is indefinite);
  percentage `line-height` computes to an inherited pixel length while unitless
  values stay multipliers; `currentColor` resolves against the final cascaded
  `color`; CSS font sizes must be finite, positive, and at most `4096px`
  (`MAX_FONT_SIZE`, matching native text `MAX_FONT_SIZE`), with invalid or
  non-finite authored `font-size`/`font` shorthand sizes emitting
  `html_invalid_value` and falling back (the configured root font size uses
  the same maximum); inherited `white-space` supports `normal`, `nowrap`,
  `pre`, `pre-wrap`, `pre-line`, and `break-spaces` with deterministic tab
  stops of up to 8 base space advances (non-finite space measurements use a
  finite fallback), and `<pre>` defaults to UA `white-space: pre` unless an
  author rule overrides it. Inherited `overflow-wrap` (legacy alias
  `word-wrap`) supports `normal`, `break-word`, and `anywhere`; inherited
  `word-break` supports
  `normal`, `break-all`, and `keep-all`. `break-word`/`anywhere` break an
  unbreakable word only when it cannot fit on a line by itself (`anywhere`
  also reduces min-content widths; `break-word` keeps longest-word
  min-content), `break-all` allows breaks between any characters and fills
  the remaining line, and `keep-all` currently behaves like `normal` because
  only whitespace/explicit newlines create breaks (no CJK/UAX #14 rules).
  `break-spaces` preserves spaces including trailing spaces and wraps at
  preserved spaces; breaks use UTF-8 scalar boundaries. Malformed values
  report `html_invalid_value` and unsupported keywords report
  `html_unsupported_value`; supported values never emit
  `html_unsupported_property`. These properties apply to layout line
  boxes/heights, intrinsic flex/grid/inline-block sizing, appended rendering,
  forced states, materialization, and HTML frame semantic export. See the
  `html-scenes` skill.
  Inherited `visibility` v1 (initial `visible`) accepts `visible` and `hidden`
  case-insensitively; `collapse` and CSS-wide keywords report
  `html_unsupported_value`, while empty, malformed, or multiple-token values
  report `html_invalid_value` and fall back. Hidden boxes keep layout space
  and skip their own paint; descendant `visibility: visible` overrides paint,
  and hidden descendants of visible boxes stay unpainted. See the `html-scenes`
  skill.
  Non-inherited `z-index` v1 (initial `auto`) accepts case-insensitive `auto`
  or a signed decimal integer within the `i32` range; floats, exponents,
  percentages, units, malformed or multiple-token values, and out-of-range
  integers report `html_invalid_value`, while CSS-wide keywords and functions
  report `html_unsupported_value`, both falling back to the previous
  declaration or initial `auto`. Integers apply to positioned boxes and direct
  flex/grid items, create a stacking context, and order participating boxes at
  the nearest stacking context; see the CSS z-index v1 note below. See the
  `html-scenes` skill.
  Non-inherited `order` v1 (initial `0`) accepts a single signed decimal
  integer within the `i32` range; empty, malformed, floating-point, exponent,
  unit, percentage, multiple-token, and out-of-range values report
  `html_invalid_value`, while CSS-wide keywords, functions, and unknown
  identifiers report `html_unsupported_value`, both falling back to the
  previous declaration or initial `0`. It reorders in-flow direct children of
  flex/grid containers; see the CSS order v1 note below. See the `html-scenes`
  skill.
  Non-inherited `text-overflow` v1 (initial `clip`) accepts case-insensitive
  `clip` or `ellipsis`; malformed and multiple-token non-keyword values report
  `html_invalid_value`, while two-keyword values, CSS-wide keywords,
  functions, and unknown keywords report `html_unsupported_value`, both falling
  back to the previous declaration or initial `clip`. Single-line `ellipsis`
  applies only to block containers with `overflow: hidden` and
  `white-space: nowrap`/`pre`; see the CSS text-overflow v1 note below. See the
  `html-scenes` skill.
  Non-inherited `float` v1 (initial `none`) accepts case-insensitive
  `none`/`left`/`right`; non-inherited `clear` v1 (initial `none`) accepts
  `none`/`left`/`right`/`both`; see the CSS float and clear v1 note below. See
  the `html-scenes` skill.
  Inherited `list-style-type` v1 (initial `disc`) accepts case-insensitive
  `none`/`disc`/`circle`/`square`/`decimal`/`decimal-leading-zero`/
  `lower-alpha`/`upper-alpha`/`lower-latin`/`upper-latin`/`lower-roman`/
  `upper-roman` (Latin aliases normalize to alpha); inherited
  `list-style-position` v1 (initial `outside`) accepts `inside`/`outside`;
  the `list-style` shorthand expands to both inherited longhands. See the CSS
  list-style and list markers v1 note below. See the `html-scenes` skill.
  CSS letter-spacing v1 supports the inherited `letter-spacing` property:
  initial `normal` and explicit `normal` compute to `0px`; author values
  are signed `px`/`em`/`rem` lengths or `calc()` (`em`/`rem` resolve
  against the declaring element's computed font context and inherit as
  computed pixels; `vw`/`vh` inside `calc()` resolve against the HTML node
  viewport). Percentages, including inside `calc()`, are invalid; negative
  and zero values are allowed. Malformed, percentage, unitless non-zero, and
  multiple-token values report `html_invalid_value`; unsupported units
  (`pt`, `ch`, plain `vw`/`vh`, etc.), keywords other than `normal`
  (including CSS-wide `inherit`/`initial`/`unset`, which the cascade does
  not implement), and non-`calc()` functions report
  `html_unsupported_value`; both fall back to the previous declaration or
  inherited/initial value, and supported values never emit
  `html_unsupported_property`. Computed spacing adds to every shaped glyph
  advance in native text measurement (spaces, tabs, and the final glyph of a
  line included; each glyph of a multi-glyph cluster is advanced), and
  `DeterministicTextMeasurer` adds it to every Unicode scalar including the
  final scalar. Line widths, wrapping, white-space modes, 8-space tab stops,
  `text-align` (`left`/`center`/`right`/`justify`), `overflow-wrap`/`word-break`,
  inline nesting/override, UTF-8
  scalar boundary breaks, forced states, and flex/grid/inline-block intrinsic
  sizing all use the spaced advances. Trailing spacing is included in line
  width, matching native `SceneTextStyle.letter_spacing` shaping; browsers
  may omit trailing spacing or differ in shaping/kerning. Materialized HTML
  text nodes map the computed value to native
  `SceneTextStyle.letter_spacing`; HTML frame semantic export emits computed
  `letter-spacing` on each flattened text line and adds approximate
  `html.letter_spacing` parity when the computed value is non-zero. Default,
  unset, `normal`, and `0px` rendering is pixel-identical. Extremely negative
  values can collapse or invert glyph advances; space measurement for word
  spacing and tab stops uses a deterministic finite half-font-size fallback
  when the measured space advance is non-positive or non-finite, and tab
  expansion is capped at eight base spaces per tab. See the `html-scenes` skill.
  CSS word-spacing v1 supports the inherited `word-spacing` property with the
  same syntax, inheritance, `calc()` context, and typed diagnostics as
  `letter-spacing`: initial `normal` and explicit `normal` compute to `0px`;
  signed `px`/`em`/`rem` lengths and absolute-unit `calc()` are accepted
  (negative and zero allowed); percentages (including inside `calc()`),
  malformed/duplicate declarations, and unitless non-zero values report
  `html_invalid_value`; unsupported units/keywords (including CSS-wide
  `inherit`/`initial`/`unset`) and non-`calc()` functions report
  `html_unsupported_value`; both fall back to the previous declaration or
  inherited/initial value and supported values never emit
  `html_unsupported_property`. Computed spacing is added to each laid-out
  U+0020 word-separator space across collapsed spaces, literal preserved
  spaces (`pre`/`pre-wrap`/`pre-line`/`break-spaces`), wrapped lines, nested
  inline inheritance/override, alignment, `overflow-wrap`/`word-break`, UTF-8
  scalar boundary breaks, forced states, and flex/grid/inline-block intrinsic
  sizing. Spaces generated by 8-column tab expansion in preserved whitespace
  are excluded, and tab stops use the base space advance without word-spacing;
  non-space break opportunities, `<br>`/hard breaks, and non-U+0020 characters
  such as NBSP are not spaced (collapsed whitespace produces a U+0020 separator
  that receives spacing; leading/trailing collapsed whitespace is trimmed).
  Trailing preserved spaces include their spacing in line width. Appended HTML
  rendering applies the spacing and uses deterministic UTF-8 scalar-safe
  measurement; default, unset, `normal`, and `0px` rendering is
  pixel-identical. Materialized HTML text nodes cannot represent word-spacing
  in native `SceneTextStyle`, so non-zero computed word-spacing is omitted from
  materialized text with the typed warning
  `html_materialized_word_spacing_unsupported`. HTML frame semantic export
  emits computed `word-spacing` on each flattened text line and adds
  approximate `html.word_spacing` parity when non-zero. See the `html-scenes`
  skill.
  CSS text-indent v1 supports the inherited `text-indent` property with the
  same syntax, inheritance, `calc()` context, and typed diagnostics as
  `letter-spacing` and `word-spacing`: initial `normal` and explicit
  `normal` compute to `0px`; signed `px`/`em`/`rem` lengths and
  absolute-unit `calc()` are accepted (negative and zero allowed);
  percentages (including inside `calc()`), malformed/duplicate declarations,
  and unitless non-zero values report `html_invalid_value`; unsupported
  units/keywords (including CSS-wide `inherit`/`initial`/`unset`) and
  non-`calc()` functions report `html_unsupported_value`; both fall back to
  the previous declaration or inherited/initial value and supported values
  never emit `html_unsupported_property`. It applies as a start-edge margin
  to the first formatted line of each inline formatting run of a block
  container in normal flow: the first line starts at the content left edge
  plus `text-indent` and wraps within `max(0, width - text-indent)`, while
  lines after a soft wrap or hard break use the full content width; negative
  values shift left and widen the first line. Inline element overrides do not
  change the enclosing block's first-line indent, while
  inline-block/flex/grid items apply their own inherited or overridden
  computed value. It participates in wrapping, white-space modes
  (`normal`/`pre`/`pre-wrap`/`pre-line`/`break-spaces`),
  `text-align` (`left`/`center`/`right`/`justify`),
  `overflow-wrap`/`word-break`, UTF-8 scalar boundary breaks,
  forced states, and flex/grid/inline-block intrinsic width/height sizing.
  Appended rendering applies the indent; default, unset, `normal`, and
  `0px` rendering is pixel-identical. The indent is always applied from the
  left/start edge (no RTL indentation); percentage indents are unsupported,
  and out-of-flow descendants split inline runs so an inline run after an
  out-of-flow child restarts first-line indentation. Materialized HTML text
  nodes bake the indent into text-line placement and line-wrapping geometry,
  but native `SceneTextStyle` has no text-indent field, so non-zero effective
  block-container text-indent emits
  `html_materialized_text_indent_unsupported`. HTML frame semantic export
  emits `text-indent:0px` on each flattened text line (the indent is already
  baked into line placement and wrapping width) and adds approximate
  `html.text_indent` parity when non-zero. See the `html-scenes` skill.
  CSS text-align justify v1 applies to block containers whose computed
  `text-align` is `justify`: non-final soft-wrapped lines of an inline
  formatting run distribute their positive leftover width equally across
  justifiable collapsed U+0020 word-separator gaps. Eligible gaps are collapsed
  spaces between text pieces (`normal`/`nowrap`/`pre-line`); preserved
  whitespace (`pre`/`pre-wrap`/`break-spaces`), spaces generated by tab
  expansion, inline padding/margin/borders, and atomic inline boxes are not
  eligible. The final line of a run, lines ended by `<br>` or preserved
  newlines, single-word or non-wrapping lines, overflowing lines, and lines
  with non-positive leftover stay left-aligned. Justification resolves within
  the `text-indent`-adjusted first-line box, interacts with
  `letter-spacing`/`word-spacing`, wrapping, `overflow-wrap`/`word-break`,
  inline runs/nested fragments, `text-transform`, forced states, and
  flex/grid/inline-block intrinsic sizing (intrinsic sizes are unchanged);
  non-justify alignment output stays pixel-identical. Appended HTML rendering
  paints per-fragment justified glyph offsets deterministically, including
  text shadows and text-decoration propagation. Materialized HTML text nodes
  keep baked fragment placement but cannot represent justified glyph spacing in
  native `SceneTextStyle`; when a line carries justification expansion,
  materialized text omits the internal expansion with the typed warning
  `html_materialized_justify_unsupported`. HTML frame semantic export emits
  `text-align: justify` on flattened text lines and adds approximate
  `html.text_align_justify` parity when computed `text-align` is justify. See
  the `html-scenes` skill.
  CSS vertical-align v1 supports the non-inherited `vertical-align` property
  (initial `baseline`): keywords `baseline`, `middle`, `top`, `bottom`,
  `text-top`, `text-bottom`, `sub`, `super`, and signed single offsets in
  `px`/`em`/`rem`/`%` or `calc()`/`min()`/`max()`/`clamp()` expressions.
  Percentages and `calc()`/math expressions with a percentage component
  resolve during layout against the declaring element's own computed
  `line-height` in pixels; negative offsets are allowed. Malformed, empty,
  multiple-token, and unitless non-zero values report `html_invalid_value`;
  unknown keywords (including CSS-wide `inherit`/`initial`/`unset`),
  unsupported units, and non-`calc()`/math functions report
  `html_unsupported_value`; both fall back to the previous declaration or
  initial `baseline`, and supported values never emit
  `html_unsupported_property`. Offsets accumulate from the owner and inline
  ancestors, and the nearest non-baseline keyword wins. Inline layout shifts
  text pieces, inline-element fragments, and inline-block margin boxes and
  expands affected line boxes deterministically: `sub` shifts down 0.2em and
  `super` up 0.4em of the keyword owner's font size; `middle` aligns the box
  midpoint with the line baseline plus 0.25em of the parent font size;
  `text-top`/`text-bottom` align against the baseline minus 0.8em / plus 0.2em
  of the parent font size; `top`/`bottom` align with the expanded line edges
  and ignore offsets. Line-height expansion raises the line top for content
  above the baseline (shifting non-top/bottom content down together) and
  extends the bottom for content below it. Alignment interacts with
  `line-height`, wrapping, `<br>` lines, `text-indent`, `text-align`
  (including justify), white-space modes, decorations and text shadows,
  nested inline runs, forced states, and inline-block/flex/grid intrinsic
  sizing; baseline/default/unset rendering stays pixel-identical. Limits:
  table-cell alignment, writing modes, and RTL alignment are outside v1, and
  intrinsic-height estimates assume one expanded line per text factor rather
  than simulating multi-child inline flow. Materialized HTML scene nodes bake
  shifted placement and expanded line boxes, but native scene nodes carry no
  vertical-align semantics, so any element with a non-baseline computed
  `vertical-align` emits `html_materialized_vertical_align_unsupported`;
  render the HTML node statically for those effects. HTML frame semantic
  export adds approximate `html.vertical_align` parity when any element has
  a non-baseline computed value. See the `html-scenes` skill.
  CSS text-overflow v1 supports the non-inherited `text-overflow` property
  (initial `clip`) accepting case-insensitive single keyword `clip` or
  `ellipsis`. Empty, malformed, and multiple-token non-keyword values report
  `html_invalid_value`; two-keyword values, CSS-wide keywords (`inherit`/
  `initial`/`unset`/`revert`/`revert-layer`), functions, and unknown keywords
  report `html_unsupported_value`; both fall back to the previous declaration
  or initial `clip`, and supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, and forced states use the existing cascade. Layout
  geometry and intrinsic sizes are unchanged; default/`clip` rendering stays
  pixel-identical (the existing `overflow: hidden` clipping approximation and
  `html_overflow` warning still apply). Ellipsis applies only to single-line
  LTR inline content (text pieces and inline runs) inside `Display::Block`
  containers with computed `overflow: hidden` and `white-space: nowrap` or
  `pre`. The block is skipped (ellipsis behaves as clip) when it contains
  `<br>`, multi-line text, nested blocks or other formatting contexts
  (`inline-block`, flex, grid, replaced elements such as `img`/`svg`/`canvas`/
  `video`/`audio`/`iframe`/`input`/`button`/`select`/`textarea`/`object`/
  `embed`/`picture`), or an out-of-flow descendant; `display: none`
  descendants are ignored. `overflow: visible` (or other non-`hidden` values)
  and wrapping `white-space` values also keep ellipsis as a no-op;
  `white-space: pre` applies when the content stays on one line. Fitting is
  deterministic over laid-out fragments ordered left to right: each fragment is
  measured with the shared text renderer, whole fragments are kept while their
  right edge fits inside the block content box (0.01px layout tolerance), and at
  the first overflowing fragment the longest UTF-8 scalar-boundary prefix whose
  width plus the fragment's U+2026 ellipsis width fits between the fragment's
  left edge and the content right edge is kept while later fragments keep zero
  bytes. The ellipsis uses the first truncated fragment's style and is placed
  at `fragment.x + prefix_width`; if the ellipsis itself does not fit, no
  ellipsis is painted and the longest fitting prefix is kept instead (clip-like
  fallback). Non-finite fragment positions or content edges leave every
  fragment unchanged. Appended and forced-state rendering paint the kept prefix
  and U+2026 glyph with the fragment's style, color, shadows, and decorations,
  clipped at the block content-box right edge, while preserving background/border
  paint; overflowing single-line center/right alignment starts at the content
  left edge in layout, so ellipsis placement matches across left/center/right
  alignment. Limits: no RTL/bidi, multi-line ellipsis, two-value
  `text-overflow`, `fade`, or per-side/longhand forms. Materialized HTML text
  nodes bake the kept prefix plus U+2026 (re-measured width and same laid-out
  placement/style) and emit the typed warning
  `html_materialized_text_overflow_unsupported` once per truncated text run
  (nodes whose truncated text would be empty are skipped); render the HTML node
  statically for exact clipping. HTML frame semantic export emits computed
  non-default `text-overflow` CSS on flattened elements, trims flattened line
  text/width to match baked truncation, keeps full text where v1 does not
  apply, and adds approximate `html.text_overflow` parity when computed
  `text-overflow` is `ellipsis`. See the `html-scenes` skill.
  CSS float and clear v1 supports the non-inherited `float` property (initial
  `none`, values `none`/`left`/`right`) and the non-inherited `clear`
  property (initial `none`, values `none`/`left`/`right`/`both`), matched
  case-insensitively. Empty, malformed, and multiple-token non-keyword values
  report `html_invalid_value`; two-keyword values, CSS-wide keywords
  (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and
  unknown keywords (including `inline-start`/`inline-end`) report
  `html_unsupported_value`; both fall back to the previous declaration or
  initial value, and supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, and forced states use the existing cascade. Layout v1
  applies floats only to block-level, non-table, non-replaced boxes with
  computed `display: block` inside normal block formatting contexts of
  `display: block` containers: floats are taken out of flow; auto width uses
  deterministic shrink-to-fit `min(max-content, available width)` bounded
  below by min-content and clamped by min/max width (definite widths, margins,
  borders, and padding use normal box sizing); the margin box is positioned
  inside the containing block content box against the left or right content
  edge at the current block position; same-side floats stack side by side
  after active same-side floats while they fit, otherwise drop below the
  bottom edge of the tallest overlapping previous float; left and right floats
  may coexist without overlap when they fit. Floats do not expand the
  containing block's auto height. Floats declared in a nested block are
  scoped to that block's layout flow (they affect lines and clear within it,
  not following siblings outside it), while ancestor floats remain active for
  descendant block flows; floats inside a floated box are laid out in an
  isolated float context. Following in-flow inline line boxes in the same
  container are narrowed and shifted to avoid active floats overlapping their
  vertical band, advancing below the float when no horizontal space remains;
  `<br>` starts another float-avoiding line. `clear: left`/`right`/`both`
  moves in-flow block-level boxes (and floats with `clear`) below the bottom
  edge of matching active preceding floats in the same context; `clear` only
  affects supported block-level boxes in the same block formatting context.
  `float`/`clear` in flex/grid items or containers, inline formatting
  contexts, out-of-flow (`position: absolute`/`fixed`) boxes, and
  table/replaced elements (`table`/`thead`/`tbody`/`tfoot`/`tr`/`td`/`th`/
  `caption`/`colgroup`/`col`, `img`, `input`, `button`, `select`, `textarea`,
  `canvas`, `video`, `audio`, `iframe`, `svg`, `embed`, `object`, `picture`)
  are ignored, keep normal flow (block-level `clear` is ignored), and emit
  `html_layout_fallback` diagnostics (surfacing as `html_layout_fallback`
  render/export warnings) naming the property and reason. Deterministic
  limits: 64 floats per layout flow, 256 active floats across nested flows,
  1,000,000 px maximum outer width or height, 128 placement attempts per
  float; over-limit or non-finite floats emit `html_layout_fallback` and are
  laid out in normal flow. Default `none` rendering stays pixel-identical.
  Appended and forced-state rendering paint floated boxes at their laid-out
  positions and float-avoiding lines in their narrowed boxes; materialized HTML
  nodes use the computed layout boxes for element groups, backgrounds,
  borders, and text lines (no float/clear materialization warning). HTML frame
  semantic export emits computed non-default `float`/`clear` CSS on flattened
  elements and adds approximate `html.float`/`html.clear` parity. Limits:
  browser float/clear interactions beyond this subset (inline formatting
  contexts, flex/grid, nested formatting contexts, BFC height expansion,
  margin collapsing, `inline-start`/`inline-end`, two-keyword values) are not
  modeled. See the `html-scenes` skill.
  CSS list-style and list markers v1 supports inherited `list-style-type`
  (initial `disc`) and `list-style-position` (initial `outside`) plus the
  `list-style` shorthand; Latin aliases (`lower-latin`/`upper-latin`)
  normalize to alpha and the shorthand resets omitted components to their
  initials. Empty, malformed, and multiple-token non-keyword values report
  `html_invalid_value`; CSS-wide keywords, functions, and unknown keywords
  report `html_unsupported_value`; duplicate/conflicting shorthand components
  report `html_invalid_value`; all fall back to the previous declaration or
  initial value, and supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, and forced states use the existing cascade. UA
  defaults give `ul` `disc`/`circle`/`square` by nested `ul` depth and `ol`
  `decimal`, overridden by author declarations. Deterministic per-parent
  counters start at 1 and honor `ol start` and `li value` (only for direct
  `ol` children); `ol reversed` emits `html_layout_fallback` and numbers
  forward. Markers use U+2022/U+25E6/U+25AA bullets or `"{n}."`,
  `"{:02}."`/`"-{:02}."` (negative leading zero), alphabetic (`a..z`, `aa..`;
  positive counters only, otherwise decimal fallback), and Roman
  (`1..=3999`, otherwise decimal fallback). Only block `li` direct children of
  a normal block container generate markers; non-block `li`, flex/grid or
  table/replaced contexts, out-of-flow boxes, non-integer or out-of-range
  `start`/`value` attributes, and deterministic limits (32 nested list levels,
  10,000 direct items per parent, `|counter| <= 1,000,000`) emit
  `html_layout_fallback` and skip affected markers; `display: none` items are
  skipped from markers/values/counters while still counting toward the item
  limit. `list-style-type: none` emits no marker. Outside placement puts the
  marker right edge at `principal_left - 0.5*font_size` (`principal_left` is
  the `li` border-box left) with baseline aligned to the first text descendant
  baseline or `content_y + ascent`, without changing layout geometry; inside
  placement prepends a marker piece that participates in wrapping and
  propagates into the first eligible block child (without nested list
  containers) or a standalone marker line when no inline run exists. Markers
  use the `li` computed text style (font family/size/weight/style, color, line
  height, letter/word spacing) with left alignment and zero text indent.
  Appended and forced-state rendering paint markers with that style, color,
  opacity, and clipping; materialization creates `{group_id}:marker` text
  nodes with fixed text boxes and computed position/style for non-empty
  markers; HTML frame semantic export emits computed non-default
  `list-style-type`/`list-style-position` CSS on flattened elements and
  separate absolutely positioned
  `<div data-part="html-marker" data-source-tag="marker"
  data-list-style-position="..." data-parent-ninocut-id="..."
  data-dom-path="...">` text elements (including `visibility:hidden` for
  hidden markers) and adds approximate `html.list_style`/`html.text` parity.
  Default/`none` output and non-list documents stay pixel-identical. Limits:
  browser `::marker` typography, reversed lists, custom counter styles, and
  broader counters/formatting contexts are not modeled. See the `html-scenes`
  skill.
  CSS visibility v1 supports the inherited `visibility` property (initial
  `visible`) with `visible` and `hidden` accepted case-insensitively;
  `collapse` and CSS-wide keywords (`inherit`/`initial`/`unset`) report
  `html_unsupported_value`, while empty, malformed, multiple-token, and
  non-identifier values report `html_invalid_value`; both fall back to the
  previous declaration or inherited/initial value, and supported values never
  emit `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, and forced states use the existing cascade.
  `visibility: hidden` boxes keep identical layout geometry (same content,
  padding, border, margin, and line-box positions as `visible`) but skip
  painting their own box background, gradient, borders, outer/inset shadows,
  outline, text, text decorations, and text shadows; `visibility: visible` on
  a descendant overrides inherited `hidden` and paints at its laid-out
  position (nested overrides work in both directions), while descendants that
  inherit `hidden` stay unpainted. Hidden boxes still apply their opacity
  group and transform to visible descendants and keep recursion/paint order
  intact; this is distinct from `display: none` (which removes layout space).
  Appended rendering skips hidden paint, materialization skips hidden own
  backgrounds, borders, outlines and hidden text nodes while still creating
  element groups and materializing visible descendants at their laid-out
  positions (hidden own background-image/box-shadow and hidden text-shadow
  warnings are suppressed), and HTML frame semantic export emits computed
  `visibility` on every flattened element and text line without adding an
  approximate visibility parity feature. Limits: `collapse` is unsupported
  and there is no table-collapse/grid visibility grouping beyond per-element
  inheritance and override. See the `html-scenes` skill.
  CSS z-index v1 supports the non-inherited `z-index` property (initial
  `auto`, not inherited) with case-insensitive `auto` or a signed decimal
  integer within the `i32` range. Floats, exponents, percentages, units,
  malformed or multiple-token values, and out-of-range integers report
  `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/
  `revert`/`revert-layer`) and functions report `html_unsupported_value`; both
  fall back to the previous declaration or initial `auto`, and supported
  values never emit `html_unsupported_property`. Duplicate declarations,
  `!important`, specificity, `var()`, and forced states use the existing
  cascade. `z-index` never changes layout geometry, and no `z-index` or all
  `auto` stays pixel-identical. `auto` creates no stacking context and keeps
  legacy paint order. An integer applies only to positioned boxes
  (`relative`/`absolute`/`fixed`) and direct flex/grid items; it creates a
  stacking context whose subtree paints atomically, ordered among
  participating boxes at the nearest stacking context: negative values
  ascending below in-flow content, then flow content, then zero/positive
  values ascending above flow, with ties keeping document/paint order.
  Unpositioned non-flex/grid boxes with an integer value are a paint-order
  no-op. Existing opacity `< 1` paint groups act as local ordering boundaries
  (descendant z-index stays inside the group, and a participating opacity box
  still orders as a whole at its parent context). Appended rendering applies
  this static paint order; materialization reorders direct child element
  groups deterministically using the same negative/flow/non-negative key with
  stable ties, but native scene nodes carry no z-index semantics and nested
  participant descendants are not hoisted out of their parent group (render
  statically for full nested-context ordering). HTML frame semantic export
  emits computed `z-index` declarations for integer elements and omits `auto`,
  adding no approximate z-index parity feature. Limits: table cells/columns,
  isolation, will-change, and extra stacking contexts from transform,
  filter, contain, or other properties (beyond the existing opacity paint
  group boundary) are not modeled. See the `html-scenes` skill.
  CSS grid-auto-flow v1 supports the non-inherited `grid-auto-flow` property
  (initial `row`, computed `GridAutoFlow::Row`/`Column`/`RowDense`/`ColumnDense`,
  exposed as `ComputedStyle::grid_auto_flow`; serde names are kebab-case
  `row`/`column`/`row-dense`/`column-dense`, while `as_str` returns the CSS
  keyword sequence). Case-insensitive one- or two-keyword values in any order
  accept `row`, `column`, and `dense`; a lone `dense` means `row dense`.
  Empty, malformed, non-keyword, duplicate-direction, duplicate-dense, and
  more-than-two-keyword values report `html_invalid_value`; CSS-wide keywords
  (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions, and
  unknown identifiers report `html_unsupported_value`; both fall back to the
  previous declaration or initial `row`, and supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`, specificity,
  `var()`, and forced states use the existing cascade. Row flow takes columns
  from `grid-template-columns` (one `auto` column when empty) and grows
  implicit rows; column flow is symmetric with rows from
  `grid-template-rows` (one `auto` row when empty) and implicit columns, with
  fixed/percent/fr/auto track sizing, gaps, spans, intrinsic auto sizing, and
  nested grids/flex; implicit tracks use the cyclic `grid-auto-rows`/
  `grid-auto-columns` patterns (initial `auto`). Auto-placement uses
  order-modified document order:
  both-definite items are placed first and an overlap emits `html_layout_fallback`
  `"explicit grid placement overlaps; the item is auto-placed"` and falls back
  to auto-placement; partially definite items follow, respecting the definite
  axis (a definite-row no-fit emits `html_layout_fallback` `"grid placement
  does not fit the definite row; the item is auto-placed"` in row flow; a
  definite-column no-fit emits `"grid placement does not fit the definite
  column; the item is auto-placed"` in column flow); fully automatic items are
  placed last. Sparse packing advances a monotonic row-major or column-major
  cursor without revisiting holes; dense packing resets the cursor to the start
  for each item and fills the earliest available slot/hole. Deterministic
  limits: `MAX_GRID_TRACKS` = 10,000 tracks per axis; oversized templates or
  implicit growth clamp with `html_layout_fallback` `"grid has N columns;
  limiting to 10000"` or `"grid has N rows; limiting to 10000"`, and placement
  beyond 10,000 rows/columns aborts with `html_layout_fallback` `"grid
  auto-placement aborted after 10000 rows"` or `"grid auto-placement aborted
  after 10000 columns"` (remaining items are skipped). Default row-sparse output
  stays pixel-identical. Limits: subgrid and other grid auto-flow features
  beyond this subset are not modeled. See the `html-scenes` skill.
  CSS grid-auto-rows/grid-auto-columns v1 supports the non-inherited
  `grid-auto-rows` and `grid-auto-columns` properties (initial `auto`, exposed
  as cyclic `Vec<TrackSize>` patterns in
  `ComputedStyle::grid_auto_rows`/`grid_auto_columns`; missing serialized
  fields default to a single `auto`, and an empty legacy pattern behaves as
  `auto`). Each value is one or more whitespace-separated track sizes:
  case-insensitive `auto`, `min-content`, and `max-content` (all map to
  `TrackSize::Auto`), non-negative `fr` values (`0fr`, `0.5fr`, `2fr`), fixed
  `px`/`em`/`rem`/`%` dimensions or unitless `0`, and
  `calc()`/`min()`/`max()`/`clamp()` expressions using the same math subset as
  `grid-template-columns`/`grid-template-rows`. Empty, whitespace-only,
  comma-separated/multiple-token groups, `none`, `repeat()`, `minmax()`,
  unknown identifiers, and CSS-wide keywords
  (`inherit`/`initial`/`unset`/`revert`/`revert-layer`, matching grid-template
  track parsing) report `html_invalid_value` (`"expected a track size"` or
  `"expected one track size"`); negative `fr` reports `html_invalid_value`
  (`"fr values must not be negative"`); a pattern longer than 10,000 entries
  reports `html_invalid_value` (`"accepts at most 10000 track sizes"`).
  Non-length dimensions/units (such as `10vw`) and unitless non-zero numbers
  report `html_unsupported_value` (`"unsupported track size"`), and
  unsupported units/functions inside math expressions report
  `html_unsupported_value` following the calc diagnostics. All errors fall
  back to the previous declaration or initial `auto`, and supported values
  never emit `html_unsupported_property`. Duplicate declarations,
  `!important`, specificity, `var()`, and forced states use the existing
  cascade. Layout keeps explicit template track sizes and uses a pattern entry
  for each implicit track in the auto-flow direction: the first track after
  the explicit template (zero-based implicit index 0) uses pattern entry 0,
  and subsequent implicit tracks cycle `pattern[implicit_index % len]`. Row
  flow grows implicit rows using `grid-auto-rows`; column flow grows implicit
  columns using `grid-auto-columns`. An empty fixed-axis template uses pattern
  entry 0 for its single track (row flow with empty `grid-template-columns`
  uses `grid-auto-columns[0]` for its single column; column flow with empty
  `grid-template-rows` uses `grid-auto-rows[0]` for its single row); extra
  pattern entries do not create fixed-axis tracks, and definite placements on
  the fixed axis clamp/fall back using existing grid placement behavior. Empty
  templates in the growing axis start their cyclic pattern at entry 0 (row
  flow with empty `grid-template-rows` cycles `grid-auto-rows` across all
  rows; column flow with empty `grid-template-columns` cycles
  `grid-auto-columns`). Fixed tracks resolve columns against container content
  width and rows against definite/available height like template tracks
  (negative fixed sizes clamp to 0); `fr` tracks share free definite space
  across all explicit plus implicit fr tracks on the axis; `auto` tracks use
  existing intrinsic sizing (single-span item content/margins/padding/border
  and multi-span deficit distribution across spanned auto tracks including
  gaps). Placement, order-modified sequencing, dense/sparse packing, spans,
  gaps, nested grids/flex, float/clear ignoring, out-of-flow children, and
  CPU/GPU parity follow the existing grid implementation; `grid-auto-*` is a
  layout no-op outside grid containers (the computed value is still exposed).
  Grid content alignment is documented in the CSS grid content alignment v1
  note below. Materialized nodes and HTML frame semantic export
  use the resulting flattened layout positions/sizes and order-modified
  sequence with no new grid warning or grid parity feature; semantic export
  does not emit `grid-template-*`, `grid-auto-flow`, `grid-auto-rows`, or
  `grid-auto-columns` CSS. Limits: 10,000 pattern entries per property at
  parse time and `MAX_GRID_TRACKS` = 10,000 tracks per axis during layout with
  the existing `html_layout_fallback` clamp/abort diagnostics; subgrid,
  `repeat()`/`minmax()` in auto-track patterns, and non-grid use are not
  modeled. See the `html-scenes` skill.
  CSS grid content alignment v1 supports the non-inherited `justify-content`
  and `align-content` properties (initial `flex-start`; parser extended
  consistently for flex and grid; exposed as
  `ComputedStyle::justify_content`/`align_content`). `justify-content`
  accepts case-insensitive single keywords `normal`/`flex-start`/`start`/
  `left` (computed `JustifyContent::FlexStart`), `flex-end`/`end`/`right`
  (`FlexEnd`), `center`, `space-between`, `space-around`, `space-evenly`,
  and `stretch` (`JustifyContent::Stretch`); `align-content` accepts
  `normal`/`flex-start`/`start` (`AlignContent::FlexStart`), `flex-end`/
  `end` (`FlexEnd`), `center`, `space-between`, `space-around`,
  `space-evenly` (`AlignContent::SpaceEvenly`), and `stretch`. Empty,
  multi-token, comma, non-keyword, length, function, and `calc()` values report
  `html_invalid_value` (`"expected a justify-content keyword"`/
  `"expected an align-content keyword"`); single unknown keywords and CSS-wide
  keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) report
  `html_unsupported_value` (`"justify-content: {value}"`/
  `"align-content: {value}"`); both fall back to the previous declaration or
  initial `flex-start`, and supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, and forced states use the existing cascade. Flex keeps
  its behavior: `JustifyContent::Stretch` behaves as start, `align-content:
  space-evenly` distributes extra multi-line cross free space equally around
  and between lines, and single-line flex ignores `align-content`. Grid layout
  aligns column tracks inside the content box for `justify-content` and row
  tracks for `align-content` using leftover space = content box size - used
  track sizes - base gaps (base `row-gap`/`column-gap` values are never
  changed): `start`/`normal`/`stretch` for `justify-content` leave tracks at
  the start (no auto-column stretching), `end` at the end, `center` centered,
  `space-between` (more than one track) equal between-track spacing,
  `space-around` equal between-track spacing with half-size outer margins, and
  `space-evenly` equal outer and between-track spacing; negative or non-finite
  leftover space clamps to zero, so overflowing grids fall back to start for
  every keyword, matching flex. Column alignment applies across all
  `grid-auto-flow` modes, explicit and implicit tracks,
  fixed/percent/fr/auto tracks, spans, nested grids, and order-modified
  placement; added alignment spacing is included in spanned cell sizes used for
  intrinsic hints. `align-content` is a no-op for auto content height without a
  positive `min-height` clamp; it aligns explicit and implicit rows when the
  content height is definite (explicit `height`, definite percentage/math
  height, parent cell/box size hint) or extended by `min-height`.
  `align-content: stretch` distributes free block space equally across `auto`
  row tracks before alignment; with no `auto` row track it falls back to start.
  Percentage/fr row sizing still resolves only against definite available
  height (`min-height` does not make them definite). The container
  background/border/content box is never shifted and default output stays
  pixel-identical; alignment is a layout no-op outside flex/grid containers
  (computed values are still exposed). Forced states, materialization,
  semantic HTML frame export flattened transforms/order, and CPU/GPU parity use
  the resulting positions/sizes with no new grid warning or grid parity
  feature; semantic export emits no `justify-content`/`align-content` CSS.
  Limits: auto-column stretching for `justify-content: stretch` is not
  modeled. See the `html-scenes` skill.
  **CSS `place-content` shorthand v1:** supported shorthand that expands to
  non-inherited `align-content` (first keyword) and `justify-content`
  (optional second keyword) without adding a computed style field
  (`is_supported_property("place-content")` is true;
  `PropertyId::from_name("place-content")` is none). Accepts one or two
  case-insensitive whitespace-separated keywords: one keyword must be valid
  for both longhands and sets both to the same computed value (`normal`,
  `flex-start`, `start`, `flex-end`, `end`, `center`, `space-between`,
  `space-around`, `space-evenly`, `stretch`; `normal` maps to `FlexStart` on
  both, matching the longhand parsers). Two keywords set `align-content`
  then `justify-content`: `align-content` accepts
  `normal`/`flex-start`/`start`/`flex-end`/`end`/`center`/`space-between`/
  `space-around`/`space-evenly`/`stretch` (no `left`/`right`), while
  `justify-content` also accepts `left`/`right`. Empty values (including
  empty custom-property fallbacks) and more than two keywords emit
  `html_invalid_value` (`"expected one or two keywords"`); non-keyword
  tokens, comma-separated or multi-token groups emit `html_invalid_value`
  (`"expected a place-content keyword"`); unsupported single keywords
  (including single `left`/`right`) and CSS-wide keywords
  (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit
  `html_unsupported_value` (`"place-content: {value}"`). Failed shorthands
  apply neither longhand, emit one shorthand diagnostic, and fall back to the
  previous declarations or initial `flex-start`; supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, inline styles, and forced states use the existing
  cascade, including shorthand-versus-longhand order. Layout behavior is
  exactly the existing grid and multi-line flex content alignment (grid
  stretch/`space-*`/definite or auto height/column flow, flex wrap/`space-*`/
  single-line ignoring `align-content`); non-flex/non-grid containers parse
  and expose computed values but ignore layout, and default output stays
  pixel-identical. Forced states, materialization, semantic HTML frame export
  flattened transforms, and CPU/GPU parity follow the resulting positions with
  no new warning or parity feature; semantic export emits no `place-content`/
  `justify-content`/`align-content` CSS. Limits: no CSS-wide keyword support,
  no safe/unsafe/baseline content keywords, and auto-column stretching for
  `justify-content: stretch` remains unmodeled. See the `html-scenes` skill.
  **CSS grid item alignment v1:** non-inherited `justify-items` (initial
  `stretch`; `ComputedStyle::justify_items`,
  `JustifyItems::{Stretch, FlexStart, FlexEnd, Center}`) and `justify-self`
  (initial `auto`; `ComputedStyle::justify_self`,
  `JustifySelf::{Auto, Stretch, FlexStart, FlexEnd, Center}`); existing
  `align-items`/`align-self` (initial `stretch`/`auto`) gain
  case-insensitive `normal` (mapped to `Stretch`) and apply to grid items as
  well as flex (flex behavior unchanged). `justify-items` accepts
  case-insensitive single keywords
  `normal`/`stretch`/`flex-start`/`start`/`left`/`flex-end`/`end`/`right`/`center`;
  `justify-self` also accepts `auto`; `align-items`/`align-self` accept
  `normal`/`stretch`/`flex-start`/`start`/`flex-end`/`end`/`center`
  (`left`/`right` are rejected). `place-items` and `place-self` shorthands
  accept one or two whitespace-separated keywords: first is the align value
  (`align-items`/`align-self`), second is the justify value
  (`justify-items`/`justify-self`); one keyword sets both to the same value
  (a single `left`/`right` is rejected by the align component parser). Empty
  longhand, multi-token longhand, comma, non-keyword, length, function, and
  `calc()` values emit `html_invalid_value`
  (`"expected a justify-items keyword"`/`"expected a justify-self keyword"`/`"expected an align-items keyword"`/`"expected an align-self keyword"`;
  empty or more than two shorthand keywords emit
  `"expected one or two keywords"`); single unknown keywords and CSS-wide
  keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`) emit
  `html_unsupported_value` (`"{property}: {value}"`); all errors fall back
  to the previous declaration(s) or initial values, shorthand errors apply
  neither longhand and emit one diagnostic for the shorthand, and supported
  values never emit `html_unsupported_property`. Duplicate declarations,
  `!important`, specificity, `var()`, inline styles, and forced states use
  the existing cascade; missing serialized `justify_items`/`justify_self`
  fields default to initial values. Grid layout aligns direct in-flow items
  on both axes: inline uses `justify-self` unless `auto`, then container
  `justify-items`; block uses `align-self` unless `auto`, then container
  `align-items`. `stretch` (default/`normal`) keeps the existing
  stretch-to-cell behavior when the corresponding size is auto
  (pixel-identical default output) and leaves a definite size (including
  `%`/`calc()`) unmodified at the cell start; `flex-start`/`start` (and
  `left` for justify-*) starts the margin box at the cell start without
  stretching — auto inline width uses fit-content
  `max(min-content, min(max-content, available content width))` clamped by
  min/max width (so text wraps at the fit-content width) and auto block
  height uses content height; `flex-end`/`end` (`right` for justify-*)
  flushes the margin box to the cell end; `center` centers the margin box;
  margins, padding, and borders are included in margin-box placement and
  relative/absolute descendants and static positions shift with the aligned
  subtree. Spanned items use the full spanned track sum plus gaps and
  content-alignment spacing; explicit/implicit tracks, all
  auto-flow/order/dense modes, nested grids/flex, forced states,
  materialization, semantic HTML frame export transforms, and CPU/GPU parity
  use the resulting geometry with no new grid diagnostics or parity feature,
  and semantic export emits no item alignment CSS. Non-grid containers and
  out-of-flow children ignore item alignment (computed values still
  exposed). Alignment applies after intrinsic auto-track sizing; auto rows
  still size from the item's intrinsic content height at container content
  width (a non-stretch item that wraps narrower inside a fixed column may
  not expand an auto row), and auto-width non-stretch hints resolve
  percentages against the cell width. Limits:
  baseline/`first baseline`/`last baseline`, `self-start`/`self-end`,
  safe/unsafe and `space-*` item keywords, full grid auto-margin resolution
  (inline auto margins keep existing layout distribution with border width
  omitted; block auto margins are not resolved), grid row stretching with
  auto container height, subgrid, and auto-column stretching for
  `justify-content: stretch` are not modeled. See the `html-scenes` skill.
  CSS grid-template-areas and grid-area v1 support the non-inherited
  `grid-template-areas` property (initial `none`, exposed as
  `ComputedStyle::grid_template_areas: GridTemplateAreas`; `areas` maps
  case-sensitive names to zero-based `GridArea { row_start, column_start,
  row_end, column_end }` rectangles with exclusive end tracks; missing
  serialized fields default to empty `none`). Accepts case-insensitive
  `none` or one or more whitespace-separated quoted row strings. Each row
  string tokenizes cells by longest-match runs: ASCII letters/digits/`-`/`_`/
  non-ASCII form named cells, one or more `.` form one null cell, ASCII
  whitespace is ignored, and other characters are invalid trash tokens. In v1
  each named cell must be a valid CSS identifier (letters/`_`/non-ASCII start,
  or `-` followed by `-`/ident start, then letters/digits/`-`/`_`/non-ASCII),
  so template names such as `1st` are rejected (`html_invalid_value`
  `grid-template-areas cell "1st" is not a valid CSS identifier`); escaped
  template cell names are not supported. Rows must contain at least one cell,
  all rows must have the same cell count, and every area's named cells must
  form one filled contiguous rectangle across rows and columns. Empty,
  malformed, non-string, adjacent-unseparated-string (e.g. `"a""b"`), invalid
  cell (one-based row message `grid-template-areas row {n} contains an
  invalid cell token`), empty-row (`grid-template-areas rows must contain at
  least one cell`), ragged-row (`grid-template-areas rows must have the same
  number of cells`), and disconnected/L-shaped/holed-area
  (`grid-template-areas area "{name}" is not a single filled rectangle`)
  values emit `html_invalid_value` with syntax errors reporting
  `expected none or one or more quoted strings`. CSS-wide keywords
  (`inherit`/`initial`/`unset`/`revert`/`revert-layer`, alone or as value
  tokens) and functions emit `html_unsupported_value`
  (`"{property}: {value} CSS-wide keyword is outside the supported subset"`,
  `"{property}: {name}() is outside the supported subset"`). Every error falls
  back to the previous declaration or initial `none`, and supported values
  never emit `html_unsupported_property`. Limits: at most 1,000 rows
  (`grid-template-areas accepts at most 1000 rows`), 1,000 columns
  (`grid-template-areas accepts at most 1000 columns`), 1,000 distinct named
  areas (`grid-template-areas accepts at most 1000 named areas`), and 128
  Unicode scalar values per area name (`grid-template-areas area names must be
  at most 128 characters`). `grid-area` is a supported shorthand
  (`is_supported_property("grid-area")` is true;
  `PropertyId::from_name("grid-area")` is none) that expands to
  `grid-row-start`, `grid-column-start`, `grid-row-end`, and
  `grid-column-end` without adding a computed style field. Each side is a
  `<grid-line>` (`auto`, positive one-based `<line>`, `span <count>` with
  `count >= 1`, or a case-sensitive `<custom-ident>` area name stored as
  `GridPlacement::NamedArea(String)`), with one to four `/`-separated sides
  and optional whitespace around `/`. Omitted sides follow CSS:
  column-start omitted becomes row-start when row-start is a custom-ident else
  `auto`; row-end omitted becomes row-start when row-start is a custom-ident
  else `auto`; column-end omitted becomes column-start when column-start is a
  custom-ident else `auto`. A single named area sets all four longhands to
  that name, while a single non-ident value sets only row-start and leaves the
  others `auto`. Existing `grid-row`/`grid-column` shorthands also accept
  custom-ident area names, and an omitted end side copies a custom-ident start
  (spanning that named area on the axis) instead of defaulting to `auto`.
  Empty sides or more than four sides report `html_invalid_value`
  (`expected one to four grid lines separated by /`); placement errors use
  `grid lines are one-based` (zero), `supported grid placements are auto,
  <line>, span <count> and <custom-ident>` (non-integer values, functions,
  stray `span`), and `expected a grid placement` (malformed multi-token or
  invalid `span` forms); negative lines emit `html_unsupported_value`
  (`negative grid lines are not supported`) and CSS-wide keywords emit
  `html_unsupported_value` (`"{property}: {value} CSS-wide keyword is
  outside the supported subset"`). Any shorthand error applies none of the
  four longhands, emits one diagnostic for `grid-area`, and falls back to
  previous declarations or initial `auto`; supported values never emit
  `html_unsupported_property`. Duplicate declarations, `!important`,
  specificity, `var()`, inline styles, and forced states use the existing
  cascade. Template areas define explicit tracks up to
  `max(area_rows, grid-template-rows.len())` rows and
  `max(area_columns, grid-template-columns.len())` columns (subject to the
  existing 10,000-track clamp/abort diagnostics); area-only explicit tracks
  beyond the template track lists take sizes from cyclic
  `grid-auto-rows`/`grid-auto-columns` starting at pattern index 0 for the
  first area-only track, and later implicit tracks continue that pattern.
  Named placement resolves a start `NamedArea` to the area's start track and
  an end `NamedArea` to the area's exclusive end track: named start with auto
  end spans 1 track; named start with `span N` spans N tracks; named start with
  named end (same or different area) spans from the start area's start through
  the end area's end (minimum 1 track); named start with numeric end spans from
  the named area's start to that line (minimum 1 track); numeric start with named end spans from
  the numeric start to the named area's end (minimum 1 track); span start with
  named end keeps its span; auto start with a named end falls back to auto
  placement with span 1; unknown or differently cased area names behave as auto
  placement with span 1 and emit no diagnostic. Named areas compose with
  row/column/dense/sparse `grid-auto-flow`, order-modified sequencing, spans,
  gaps, implicit tracks, track sizing/clamping, intrinsic auto sizing, content
  alignment, `justify-items`/`justify-self`/`place-*` alignment, nested
  grids/flex, forced states, materialization, semantic HTML frame export
  flattened positions, and CPU/GPU parity. Explicit named-area overlaps keep
  `html_layout_fallback` `"explicit grid placement overlaps; the item is
  auto-placed"`. Non-grid containers parse and expose computed values but
  ignore `grid-template-areas`/`grid-area` in layout, and default/`none`
  output stays pixel-identical. Semantic export emits no
  `grid-template-areas`/`grid-area`/grid placement CSS and no new grid parity
  feature. Limits: no `grid-template`/`grid` shorthands, named grid lines,
  implicit `foo-start`/`foo-end` line names, `span <name>`,
  `<integer> && <custom-ident>`, negative lines, escaped template cell names,
  or subgrid; template names spelling CSS-wide keywords, `auto`, or `span`
  cannot be referenced because placement keywords take precedence. See the
  `html-scenes` skill.
  CSS order v1 supports the non-inherited `order` property (initial `0`) with a
  single signed decimal integer within the `i32` range (`0`, `-1`, `+2`;
  `-2147483648..=2147483647`). Empty, malformed, floating-point, exponent,
  unit, percentage, multiple-token, and out-of-range values report
  `html_invalid_value`; CSS-wide keywords (`inherit`/`initial`/`unset`/
  `revert`/`revert-layer`), functions, and unknown identifiers report
  `html_unsupported_value`; both fall back to the previous declaration or
  initial `0`, and supported values never emit `html_unsupported_property`.
  Duplicate declarations, `!important`, specificity, `var()`, and forced states
  use the existing cascade. `order` applies only to in-flow direct children of
  normal-flow `display: flex` and `display: grid` containers; unpositioned
  non-flex/grid boxes and out-of-flow (`position: absolute`/`fixed`) children
  ignore it, and absent `order`/explicit `order: 0` output stays
  pixel-identical. Flex layout stably sorts items by `(order, DOM index)`
  before `flex-direction` reversal, so positions, wrapping, alignment, gap,
  intrinsic sizing, paint order, and materialization use the order-modified
  sequence. Grid auto-placement uses the order-modified document order for
  every implemented `grid-auto-flow` flow and packing mode (`row`, `column`,
  `row dense`, `column dense`); explicitly placed items keep their grid area,
  and paint/materialization follow the same order-modified sequence.
  `z-index` stacking precedence is unchanged, with ties keeping deterministic
  order-modified sequence order.
  Nested flex/grid containers apply `order` independently to their own direct
  children. Materialization reorders direct child element groups of flex/grid
  containers by the same order-modified sequence (nested containers keep their
  own child groups; z-index buckets still take precedence), matching the
  rendered layout without an extra materialization warning or order parity
  feature. HTML frame semantic export emits computed non-zero `order` CSS on
  flattened elements and omits `0`, traversing children in order-modified
  sequence, without adding an order parity feature. Limits: direct in-flow
  flex/grid children only; subgrid is outside v1. See the `html-scenes` skill.
  CSS borders v1 supports `border`, per-side `border-top/right/bottom/left`,
  `border-width/style/color` shorthands and longhands with `solid`,
  `dashed`, `dotted`, `none`, and `hidden` (`hidden` behaves as `none`;
  borders are not inherited; initial width is `medium` = 3px, style `none`,
  color `currentColor`). `double`/`groove`/`ridge`/`inset`/`outset`
  report `html_unsupported_value`; invalid/negative widths report
  `html_invalid_value`. Top/bottom bands span the full border-box width and
  own the rectangular corners; left/right bands span between them. Patterns
  start at each side edge: dashed uses dash = 3w, gap = w (period 4w);
  dotted uses square w x w dots with gap = w (period 2w); trailing segments
  clip to the side. Each side emits at most 256 segments, scaling the period
  to side_length/256 (same duty ratio) with `html_border` if exceeded.
  Uniform solid borders including uniform `border-radius` use an exact
  inside stroke; dashed/dotted or differing per-side borders with
  `border-radius > 0` clip straight bands/patterns to the rounded outer rect
  (no corner curve following or inner corner radii) with `html_border`.
  Borders apply to appended rendering, forced states, materialization
  (`html:<id>:border` native stroke rect for uniform solid; `border-<n>`
  fill rects for zero-radius per-side/pattern; rounded per-side/pattern
  skipped with `html_materialized_border_unsupported`), and semantic export
  (per-side CSS borders with approximate `html.border`/`html.border_pattern`
  parity). See the `html-scenes` skill.
  CSS outline v1 supports non-inherited longhands `outline-color`,
  `outline-style`, `outline-width`, `outline-offset` and the `outline`
  shorthand (color/style/width in any order; omitted longhands reset to
  initial: width `medium` = 3px, style `none`, color `currentColor` resolved
  against the element's final cascaded `color`; `outline-offset` is not part
  of the shorthand and keeps its value). `outline-style` supports `none`,
  `solid`, `dashed`, `dotted` and `hidden` (behaves as `none`);
  `auto` and `double`/`groove`/`ridge`/`inset`/`outset` emit
  `html_unsupported_value`; `outline-color: invert` emits
  `html_unsupported_value` and falls back (initial is `currentColor`);
  widths accept `thin` = 1px, `medium` = 3px, `thick` = 5px and
  non-negative `px`/`em`/`rem`/absolute `calc()` lengths; offsets accept
  negative `px`/`em`/`rem`/absolute `calc()` lengths (no percentages).
  Negative widths, percentages, duplicates and malformed values emit
  `html_invalid_value` and fall back. Outlines never affect layout,
  box-sizing, or layout bounds. They paint last above the element's borders,
  backgrounds, inset shadows, text, and descendants (inside the element's
  opacity group), clipped to the HTML node viewport. Geometry: the band lies
  outside the border box expanded by `outline-offset` and is
  `outline-width` thick (`outer = border box expanded by offset + width`,
  `inner = border box expanded by offset`); negative offsets inset the band,
  and non-positive outer dimensions paint nothing. Solid outlines use an exact
  inside stroke (square when border-radius is 0; otherwise a uniform circular
  outer radius `clamp(max(top-left border-radius + offset, 0) + width, 0,
  half the outer min side)`); dashed/dotted outlines reuse the border
  patterns (dash = 3w/gap = w, square dots w x w/gap = w, same 256-segment
  cap/period scaling) with `html_outline` for the cap and for clipping
  patterns to the rounded outer rect when border-radius > 0 (patterns do not
  follow the corner arc). Outlines apply to appended rendering, forced
  states, semantic export (emits `outline-color`, `outline-style`,
  `outline-width`, `outline-offset` with approximate
  `html.outline`/`html.outline_pattern` parity), and materialization
  (uniform solid outlines become a native stroke rect `html:<id>:outline`;
  zero-radius dashed/dotted outlines become `outline-<n>` fill rects;
  rounded dashed/dotted outlines are skipped with
  `html_materialized_outline_unsupported`). See the `html-scenes` skill.
  CSS text-decoration v1 supports non-inherited `text-decoration-line`
  (`none`, or one or more of `underline`, `overline`, `line-through`;
  `none` cannot be combined with other lines, duplicates are invalid, and
  `blink` is `html_unsupported_value`), `text-decoration-color` (initial
  `currentColor`, resolved against the element's final cascaded `color`;
  explicit `currentColor` resolves the same way), `text-decoration-style`
  (`solid` only; `dashed`/`dotted`/`double`/`wavy` emit
  `html_unsupported_value` and fall back), `text-decoration-thickness`
  (initial `auto` -> used thickness `max(1px, font-size / 16)`;
  non-negative `px`/`em`/`rem`/percentage (of font size)/`calc()`; `from-font`
  emits `html_unsupported_value`; negative values emit `html_invalid_value`),
  `text-underline-offset` (initial `auto` -> used offset
  `max(1px, font-size / 16)`; signed `px`/`em`/`rem`/percentage (of font
  size)/`calc()`, negative allowed), and the `text-decoration` shorthand
  (line/style/color/thickness tokens in any order; omitted longhands reset to
  line `none`, style `solid`, color `currentColor`, thickness `auto`;
  `text-underline-offset` is not part of the shorthand and keeps its value;
  duplicates and invalid syntax emit `html_invalid_value`, unsupported tokens
  such as `dashed`/`from-font`/`blink` emit `html_unsupported_value`, and a
  failed declaration leaves prior values intact). None of these longhands
  inherit computed values. For painting, an element's non-none decoration
  propagates visually to in-flow block/inline descendant text (including
  inline descendants), while its own decoration applies to its own text;
  propagation stops at out-of-flow and `inline-block`/flex/grid descendants.
  Active decorations paint outermost-to-innermost, up to 16 per text run
  (deeper decorations are skipped with `html_layout_fallback`). Each laid-out
  text line of affected text content paints solid rectangles spanning the
  line's text width (`line.rect.x`/`width`) and `thickness` tall: underline
  top = baseline + underline-offset, overline top = line top
  (baseline - ascent), line-through centered vertically in the line box; the
  font baseline/ascent come from text layout, color/alpha composite in linear
  light consistent with text, and decorations are clipped to the HTML node
  viewport inside the element opacity group. Decorations never affect layout,
  box sizing, or layout bounds; default rendering with no decoration is
  pixel-identical. Applies to appended rendering, forced states, HTML frame
  semantic export (emits `text-decoration-line` with unioned line keywords,
  `text-decoration-style`, `text-decoration-color`,
  `text-decoration-thickness`, and `text-underline-offset` on each text line
  with approximate `html.text_decoration` parity; multiple propagated
  decorations flatten to the innermost style/color/thickness/offset), and
  materialization (paints decoration rectangles as
  `html:<id>:text-<line>-deco-<n>` native fill rects above the text node in
  the element group, with CPU/GPU parity and no warning). See the
  `html-scenes` skill.
  CSS inset box-shadow v1 parses comma-separated `box-shadow` lists with
  `inset` flags, offsets (negative allowed), optional non-negative blur radius
  (negative blur emits `html_invalid_value` and falls back), optional spread
  radius (negative allowed), and optional color (defaults to `currentColor`;
  `var()` and `currentColor` resolve through the cascade). Inset shadows
  paint above the background color/image and below borders/content, clipped to
  the border box (opaque borders cover the shadow inside them; browsers clip
  to the padding edge). The shadow is the border box minus an inner hole inset
  by spread and shifted by offset (positive spread expands the shadow inward;
  negative spread expands the hole and can remove the shadow). Blur uses the
  same deterministic three-pass box blur as outer shadows, clamped at 128px
  with `html_blur_clamped`; the rounded outer clip is applied after blurring.
  Multiple shadows paint first-on-top per CSS, with alpha compositing in
  linear working space. Rounded corners use a uniform circular radius derived
  from the top-left `border-radius` (clamped to half the smaller border-box
  side) for the outer clip and inner hole radius `max(0, radius - spread)`,
  and emit `html_box_shadow_inset` as an approximation; rectangular corners
  are exact apart from the shared deterministic blur kernel. Each inset shadow
  adds one raster layer (zero blur) or one clip group plus one blurred layer
  (blur > 0, one blur effect per shadow, deterministic CPU/GPU parity). Inset
  shadows apply to appended rendering and forced states; semantic HTML export
  emits `inset` entries in source `box-shadow` order with approximate
  `html.box_shadow_inset` parity; materialized nodes drop outer/inset
  box-shadow with `html_materialized_box_shadow_unsupported` (render the HTML
  node statically). See the `html-scenes` skill.
  CSS background placement supports non-inherited `background-position`
  (initial `0% 0%`; keywords, lengths, percentages, `calc()`, 1/2-value and
  3/4-value edge-offset forms), `background-size` (initial `auto auto`;
  `auto`/`cover`/`contain` or one/two non-negative lengths/percentages/
  `calc()`/`auto`), `background-repeat` (initial `repeat`; one keyword
  `repeat`/`repeat-x`/`repeat-y`/`no-repeat`/`space`/`round` or the
  two-value `horizontal vertical` form where each axis takes
  `repeat`/`space`/`round`/`no-repeat`; `repeat-x`/`repeat-y` are the
  legacy single-keyword shorthands for `repeat no-repeat`/`no-repeat repeat`),
  `background-origin` (initial `padding-box`; `border-box`/`padding-box`/
  `content-box`), and `background-clip` (initial `border-box`;
  `border-box`/`padding-box`/`content-box`). The `background` shorthand
  accepts position and optional `/ size`, one or two repeat values, one or two
  box keywords (first sets origin, second sets clip, a single keyword sets
  both), and the final color layer alongside the single gradient image; it
  resets unspecified placement longhands to their initial values.
  `background-clip: text` is `html_unsupported_value`; invalid keyword
  combinations are `html_invalid_value`. Gradients use the background-origin
  box as intrinsic size, so `cover`/`contain` resolve to that box and one
  explicit dimension with `auto` preserves its aspect ratio; percentages in
  position follow `(positioning_area - image_size) * percent + px` and edge
  offsets resolve percentages against the positioning area. Tile placement is
  exact and deterministic per axis: `repeat` tiles from the image position
  across the clip box and wraps the tile phase near the clip box for large
  finite background positions; `space` keeps the image size, fits
  `floor(area/image)` tiles, pins the first and last tile to the origin-box
  edges and spreads the leftover space evenly across the N-1 gaps (gaps stay
  fractional, so a gap may straddle a pixel boundary) when at least two tiles
  fit; with fewer than two tiles fitting (including an image larger than the
  origin box), `space` paints a single image at its computed
  `background-position`. `round` rescales the tile to `area / N` with
  `N = round(area/image)` (nearest integer, ties away from zero, minimum one
  tile), so a ratio rounding to one yields one full-area tile. Both `space`
  and `round` compute their tile grid from the origin box and extend that
  pattern (same size or rescaling and phase) across a larger clip box.
  Background color and gradient tiles are clipped to the `background-clip`
  box; `border-box` clipping follows `border-radius` (uniform circular radius
  from the top-left radius), `padding-box` and `content-box` clip square. At
  most 256 tiles per element are painted in deterministic row-major order with
  `html_background_repeat_capped` when a configuration needs more;
  `round`/`space` counts are additionally clamped so a sub-pixel tile cannot
  explode the tile grid. Default placement on zero-padding/border boxes keeps
  the existing full-area gradient fast path pixel-identical, and an explicit
  `background-origin:padding-box`, `background-clip:border-box`,
  `background-repeat:repeat` is byte-identical to the defaults. Placement and
  background color clipping apply to appended rendering, forced states, and
  semantic export (which emits position/size/repeat and the computed
  origin/clip keywords, emits `background-clip` for non-default clips on
  color-only elements, and reports approximate `html.background_placement`
  parity; materialized nodes clip the background color to the computed box and
  still drop gradients with `html_materialized_background_image_unsupported`).
  See the `html-scenes` skill.
  CSS `calc()` v1 and math functions are supported with case-insensitive
  `calc()`, `min()`, `max()`, and `clamp()`, nested math functions/parentheses,
  unary `+`/`-`, binary `+`, `-`, `*`, `/` (standard precedence; binary
  `+`/`-` require whitespace around them), decimal/exponent numbers, and
  operands `px`, `%`, `em`, `rem`, `vw`, `vh` plus unitless numbers where
  valid. `min()`/`max()` take one or more comma-separated arguments and
  `clamp()` takes exactly three (minimum, value, maximum); arguments must be
  all lengths or all numbers, and mixing number and length types is rejected.
  `vw`/`vh` resolve against the HTML node viewport, `em`/`rem` against
  computed font context, and length+percentage expressions resolve
  deterministically during layout against each property's containing-block base
  (`Dimension::Calc`). Collapsible math expressions (single arguments,
  equal-slope or dominating arguments, and linear `px`+`%` forms) collapse to
  `Dimension::Px`/`Dimension::Percent`/`Dimension::Calc`; remaining
  layout-dependent length expressions stay deferred as `Dimension::Math` and
  evaluate deterministically against the layout base. Supported
  properties: `width`, `height`, `min-width`, `max-width`, `min-height`,
  `max-height`, `margin`/`padding` longhands and shorthand,
  `top`/`right`/`bottom`/`left` longhands and `inset` shorthand,
  `font-size`, `line-height` (length or
  number), border-radius longhands/shorthand, `gap`/`row-gap`/`column-gap`,
  `flex-basis` and the basis part of `flex`, `translate()`/`translateX()`/
  `translateY()` lengths, border-width longhands/shorthands (absolute units),
  `outline-width`/`outline-offset` (absolute lengths; negative offsets
  allowed, negative widths rejected), `letter-spacing`, `word-spacing`,
  `text-indent` (signed absolute lengths; percentages rejected, including inside
  `calc()` and math functions), and `vertical-align` (signed lengths or
  percentages; percentage components resolve against the element's own
  computed line-height in pixels during layout),
  `text-decoration-thickness`/`text-underline-offset` (resolved against font
  size at cascade; negative offsets allowed, negative thickness rejected),
  `grid-template-columns`/`grid-template-rows` and
  `grid-auto-columns`/`grid-auto-rows` track sizes,
  `background-position`/`background-size`, and `font` shorthand
  size/line-height. The `inset` shorthand follows CSS one-to-four-value
  expansion to `top`/`right`/`bottom`/`left` like margin/padding
  (1 value all sides, 2 vertical/horizontal, 3 top/horizontal/bottom,
  4 top/right/bottom/left) and accepts `auto` plus the same length,
  percentage, `calc()`, and math-function values as the longhands; too many
  components, malformed expressions, unitless non-zero values, and CSS-wide
  keywords emit typed diagnostics and fall back to the previous declaration.
  `var()` substitutes before value parsing, so
  cascade variables and fallbacks work inside `calc()` and math functions.
  Wrong argument counts/types, unsupported functions/units, malformed
  expressions, division by zero, and overflow emit contextual
  `html_invalid_value`/`html_unsupported_value` diagnostics (selector, source
  location, element) and fall back to the previous declaration or initial
  value. Non-negative constraints reject definitely negative calc/math values
  and clamp mixed values at used-value time where layout already clamps.
  Limits: nesting is bounded at 64 `calc()`/math-function/parenthesis levels and 64
  leading unary signs per factor, and CSS component/block nesting at 72 levels;
  deeper input reports a typed `html_invalid_value`/`html_malformed_css`
  diagnostic with deterministic fallback instead of recursing without bound.
  Also unsupported: `env()`, `attr()`, trigonometry/advanced math, other
  units (`ch`, `ex`, `vmin`, `vmax`, `cm`, `mm`, `in`, `pt`), plain
  `vw`/`vh` outside math functions, `calc()`/math
  functions in colors/shadows/gradients/opacity/`flex-grow`/`flex-shrink`,
  or properties outside this list; line breaking remains without
  full UAX #14, CJK per-character, or bidi rules.
  Selector and `var()` complexity is bounded deterministically: each rule
  selector prelude is limited to 4096 bytes, each complex selector to 64
  compound parts and 128 simple selectors, and matching uses a 2048-step
  per-element/per-selector budget (pathological descendant/sibling
  backtracking is iterative and bounded). Over-limit selectors are skipped and
  budget exhaustion treats the selector as non-matching for that element,
  reporting `html_complexity_limit` with selector, source location/stylesheet
  and element where available. `var()` substitution is limited to 16 nested
  levels, 16384 work steps, 4096 expanded components and 64 KiB of expanded
  component payload per declaration; exceeding a limit reports
  `html_complexity_limit` (selector, stylesheet/location, element) and falls
  back to the previous declaration or initial value without unbounded recursion
  or memory growth (undefined custom properties remain
  `html_undefined_custom_property`; malformed `var()` syntax reports
  `html_invalid_value`).
  `:nth-child()` An+B matching uses widened arithmetic, so extreme `i32`
  coefficients/offsets cannot overflow or panic.
- **mesh3d**: `--asset ID`, optional `--size W,H` / `--clear-size`.
- **path**: `--commands JSON` or `--commands-file FILE`, `--closed BOOL`,
  `--fill-rule RULE`. Commands are a non-empty JSON array of
  `{"cmd":"move_to","to":...}`, `{"cmd":"line_to","to":...}`,
  `{"cmd":"cubic_to","control1":...,"control2":...,"to":...}`, and
  `{"cmd":"close"}`; the path must start with `move_to` and contain at least
  one line or cubic command. Polygons and stars are authored as move/line
  sequences. `--commands-file` is size-limited UTF-8 inside the session folder.
  Local/world bounds follow the deterministically flattened path. Path nodes do
  not accept `--size`/`--clear-size` (bounds come from commands; the error
  names `path nodes`); inapplicable `--size` flags on other kinds name that
  kind in the error.

  Path points are normalized to the path's own raw flattened bbox (see Vector
  path fill rule and normalization). Local/world bounds follow the
  deterministically flattened path.


#### Vector path fill rule and normalization

Scene JSON accepts `non_zero`, `nonzero`, and `non-zero` for NonZero and
`even_odd`, `evenodd`, and `even-odd` for EvenOdd. Serialization stays
canonical `non_zero` / `even_odd`. CLI `--fill-rule` accepts those forms
too.

Path points are normalized to the path's **own raw flattened bounding box**
(max x/y minus min x/y), not to an inferred shared `0..W/H` design box: the raw
bbox size becomes the node's intrinsic `width,height`, and the raw minimum
offset is **not** preserved as a placement offset in pivot mode.

With `--anchor-mode pivot`, local bounds are `[-anchor.x*W, -anchor.y*H, W,
H]` (`node bounds` starts at the anchor offset, `0,0` for `--anchor 0,0`),
geometry is shifted to match, and the flattened bbox is anchored/centered on
`--position`: `--anchor 0.5,0.5 --position X,Y` puts the bbox center at `X,Y`.
In legacy mode (default) local bounds keep the raw bbox origin shifted by
`-anchor*size` and the legacy double-anchor placement applies; `--anchor
0,0 --position 0,0` keeps raw coordinates.

To position a path authored in a shared design box, set
`position = design_origin + bbox_min + anchor*(W,H)` (`design_origin` is
usually `0,0`). Example: a polygon spanning x 300..1920, y 60..1080 (bbox
1620×1020) uses `--anchor-mode pivot --anchor 0.5,0.5 --position 1110,570`
(300+810, 60+510) to render at its original coordinates, or `--anchor 0,0
--position 300,60`. Multiple paths sharing one coordinate system are
normalized independently, so their relative placement is lost unless each
node's `--position` is computed manually from its own bbox (or each path is
authored around its own bbox and positioned explicitly).

Example star in a 200×200 box (bbox min 0,0, so positions are direct):

```pwsh
ninocut node create --kind path --id star --position 540,540 --anchor 0.5,0.5 --anchor-mode pivot `
  --commands '[{"cmd":"move_to","to":{"x":100,"y":0}},{"cmd":"line_to","to":{"x":123.5,"y":67.6}},{"cmd":"line_to","to":{"x":195.1,"y":69.1}},{"cmd":"line_to","to":{"x":138,"y":112.4}},{"cmd":"line_to","to":{"x":158.8,"y":180.9}},{"cmd":"line_to","to":{"x":100,"y":140}},{"cmd":"line_to","to":{"x":41.2,"y":180.9}},{"cmd":"line_to","to":{"x":62,"y":112.4}},{"cmd":"line_to","to":{"x":4.9,"y":69.1}},{"cmd":"line_to","to":{"x":76.5,"y":67.6}},{"cmd":"close"}]' `
  --closed true --fill-rule even_odd --fill-gradient-kind linear --fill-gradient-angle 90 --fill-gradient-stop "#ffcc00@0" --fill-gradient-stop "#ff3366@1" --session-id <ID> --json
```

Path fills and strokes use the same native gradient flags as shapes; gradient
geometry is computed in the path's local bounds, so normalized coordinates
keep gradient placement consistent. Radial gradients reject the angle flag
(see Material and gradients). `--fill-rule even_odd` handles shapes whose
winding would otherwise fill holes.

**Geometry and exact bounds:** cubic segments are flattened deterministically at
16 equal parameter steps plus any interior x/y extrema, so fills, strokes, and
`local_bounds` cover the tight bounds of the curve itself. Control points are
not on-curve points and do not expand bounds. The open arch
`move_to(10,180)` + `cubic_to(10,20)-(270,20)->(290,180)` renders as one smooth
arch with bounds `{x:10, y:60, width:280, height:120}` (peak at t=0.5, y=60;
control y=20 lies outside the curve). `cubic_to` continues the current
subpath; only `move_to`/`close` begin or end a subpath.

**Auto-fit and pivot centering:** a path's intrinsic box is the
`[min_x,max_x] x [min_y,max_y]` of its own raw flattened commands, not a
shared design box. With legacy `--anchor 0,0 --position 0,0`, raw command
coordinates render as authored and `local_bounds` starts at `(min_x,min_y)`.
With `--anchor-mode pivot`, the intrinsic origin is normalized into the
pivot-local box: raw point `p` maps to `p - min - anchor*size + position`, so
raw offsets are discarded unless compensated. To keep several open paths in
one shared coordinate space (for example 0..96 logo arcs), either use legacy
`--anchor 0,0 --position 0,0`, or with pivot set each node's position to the
raw coordinate of its anchor point: `position = min + anchor*size` (anchor
`0.5,0.5` = raw bbox center; anchor `0,0` = raw bbox top-left). A path
authored in its own 0..W/H box is centered on `position` by
`--anchor 0.5,0.5 --anchor-mode pivot`. There is no explicit path `box`/
`origin`/preserve-coordinates flag.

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
- **Coordinate space:** shape coordinates (`--center`/`--radii`, rect
  `--x/--y/--width/--height`, polygon points) and `--feather` are in
  **node-local pixels**, the same box `node show`/`node bounds` report as
  `local_bounds` (`[local_bounds.x, +width] x [local_bounds.y, +height]`).
  For rect/image/text/video/html nodes `--anchor 0,0` gives `0..W x 0..H`
  and `--anchor 0.5,0.5` gives `-W/2..W/2 x -H/2..H/2` (both anchor modes);
  paths follow their own local bounds. Example: a 66x66 image node with
  `--anchor 0.5,0.5 --anchor-mode pivot --position 48,48` has local bounds
  `{-33,-33,66,66}`, so the centered circular mask is `--shape ellipse
  --center 0,0 --radii 31,31 --feather 1.5`; using intrinsic `--center 32,32`
  on that pivot node overlaps only the positive local quadrant and appears as
  a rectangular clipped fragment. For 0..66 top-left coordinates use
  `--anchor 0,0` (for example `--center 33,33 --radii 31,31`).
- **Transform and feather semantics:** mask transform flags set
  `mask.transform` (default identity) and are applied to the mask shape
  through the shape-bounds anchor rule (anchor normalized against the mask
  shape bounding box; rotation.z and scale.x/y apply; position translates),
  then composed with the node/animation world transform, so masks follow node
  and parent transforms. `feather` is a non-negative signed-distance band
  width in mask-local pixels (scaled with the node transform): coverage is
  `clamp(0.5 - d/feather, 0, 1)` for feather > 0 and `clamp(0.5 - d, 0, 1)`
  at feather 0 (d < 0 inside). `invert` flips coverage, `opacity` multiplies
  it, enabled masks combine in declaration order with add/subtract/intersect,
  and masks apply before node effects. Masks on a `group` wrap and clip the
  composed children on CPU, GPU, and partial dirty-region renders; nested
  group masks intersect.
- Mask shapes are exact affine transforms on CPU and GPU (including rounded
  rect masks and rotated groups/parents). Image and video node clipping is
  also affine-exact in node-local space (plain rect clips for non-`fill`
  image fits and video, rounded clips for image `corner_radii`), not just
  mask geometry; `clip_approximated` remains only for rotated precomposition
  isolation clips. Prefer image `corner_radii` for plain rounded image boxes;
  masks remain available for ellipses, polygons, feather, and other shapes.

### Adjustment layers (M34)

```pwsh
ninocut node create --kind group --id grade --adjustment --session-id <ID> --json
ninocut node effect add grade --type color_adjust --brightness 0.5 --session-id <ID> --json
ninocut node update grade --adjustment false --session-id <ID> --json
```

- **Model and validation:** `Node.adjustment: bool` is additive, defaults to
  `false`, and is omitted from serialized JSON when false (old documents are
  unchanged). Only childless `kind: "group"` nodes may set it; non-group nodes
  and groups with children are rejected with typed `invalid_argument`
  validation errors (including reparenting/creating children under an
  adjustment layer). Scene/project/checkpoint schemas accept the optional
  group boolean and reject the field on non-group node kinds.
- **Compositing semantics:** paint order in each sibling list (root list or a
  parent's children) is bottom-to-top. When an adjustment layer is encountered,
  all layers accumulated below it in the same sibling scope (including wrappers
  from earlier adjustments) are wrapped into an offscreen `Layer::group` with
  the adjustment node's stable id. The adjustment's native `effects`, enabled
  `plugin_effects`, `masks` (transformed by the adjustment's world affine),
  own `opacity`, and `blend_mode` apply to that combined lower backdrop;
  later siblings composite on top. Nested groups isolate scope: an adjustment
  inside a group only affects lower siblings in that group, not root siblings
  or upper siblings. Multiple adjustments chain bottom-to-top. An adjustment
  with an empty lower backdrop is a no-op; invisible or zero-opacity
  adjustments are no-ops and leave lower layers untouched. Parent group opacity
  is already applied to lower siblings, so the adjustment wrapper applies its
  own opacity once. Masks follow existing group-mask semantics: the wrapped
  adjusted content is clipped to the mask (outside the mask the group is
  transparent over the scene background).
- **CPU/GPU, bounds, cache:** both renderers use the shared display-list group
  path, so CPU and GPU match within existing tolerance. `node_world_bounds` and
  `dirty_rect_for_nodes` return the full target rectangle for a visible
  adjustment layer (expanded conservatively by effect/plugin padding and
  clamped for dirty rects). The scene content hash includes `adjustment`;
  toggling it invalidates frame-cache keys. Enabled plugin effects on an
  adjustment run through the sandboxed host and disable the frame cache as for
  any node.
- **CLI/JSON:** `node create/update --adjustment [BOOL]` accepts a bare flag or
  explicit `true|false`; non-group flags fail `invalid_argument`. `node show`,
  `node query`, `node bounds`, `node show --frame`, `node tree`, and
  `animation evaluate` report `adjustment: true` only when true; the full node
  JSON includes it only when true.
- **HTML frame export:** `project export-html` reproduces adjustments by
  rendering the affected lower-sibling block (all siblings through the last
  effective adjustment in that sibling scope) with the real renderer into one
  embedded PNG scope tile carried by the last adjustment node. Adjustment
  metadata keeps `adjustment: true`, feature `adjustment` is
  `raster_fallback`, and affected sibling nodes keep addressable metadata-only
  wrappers with feature `adjustment_scope` and `raster_fallback` parity; later
  siblings after the last effective adjustment remain independent DOM/CSS or
  per-node tiles. Native/plugin effects, masks, own opacity, and blend on
  adjustments are baked into the scope tile; nested groups rasterize their own
  child scope separately and precomps already rasterize their definitions.
  When a root-level scope contains a non-normal blend (adjustment or lower
  sibling), the scope tile is rendered with the scene background as its actual
  renderer backdrop (`data-backdrop-baked="true"`, metadata
  `backdrop_baked: true`) and the root container background is emitted
  transparent to avoid double compositing; nested group scopes remain isolated
  over transparent backdrops like the rasterizer. Leading/hidden/zero-opacity
  adjustments without lower painted siblings are exact no-ops with no tile.
  No adjustment warning is emitted. The scope tile is cropped to the affected
  alpha bounds (or full frame when the backdrop is baked) and trades DOM
  editability for pixel fidelity in that block; unrelated upper siblings stay
  editable. Legacy static `scene_to_html` still emits only an empty marker
  with `data-adjustment="true"` and a diagnostic comment.
- **HTML frame export and motion blur:** when scene motion blur is active,
  exported semantic DOM and per-node/scope tiles reflect the frame-center state
  without temporal subframe accumulation; the report emits warning
  `motion_blur_html_export_unsupported`, every rendered scene node carries
  feature `motion_blur: unsupported`, and the document limitations state the
  mismatch. Use raster render/capture for pixel-accurate motion blur.

### Track mattes

Every node may carry an optional additive `track_matte` object (omitted from
JSON when absent):

```json
"track_matte": { "layer": "matte-layer", "mode": "alpha" }
```

- Modes: `alpha` (default), `luma`, `alpha_inverted` (CLI also accepts
  `alpha-inverted`), `luma_inverted` (`luma-inverted`).
- `layer` must be a sibling node in the same parent scope (roots share the
  null parent scope). Scene validation rejects unknown (`track_matte_missing`),
  self (`track_matte_self`), non-sibling (`track_matte_not_sibling`), and
  cyclic (`track_matte_cycle`) references; acyclic matte chains are valid.
- `node create` and `node update` (visible alias `node set`) accept
  `--track-matte LAYER_ID[:MODE]` (mode defaults to `alpha`) and
  `--clear-track-matte`. The two flags conflict; an unknown mode returns
  `invalid_argument`. Scene validation errors map to `not_found` (missing)
  or `invalid_state` (self/non-sibling/cycle) in the CLI error envelope and
  never persist a partial edit. Delete and duplicate also validate, and
  duplicating a subtree remaps matte references that point inside the copied
  subtree.
- Rendering order: target content -> target masks -> track matte coverage ->
  target native effects -> target plugin effects -> target opacity/blend/clip
  composite. The target's node+children are wrapped and matted together when
  the target has children. The matte layer is rendered standalone in the same
  parent coordinate space/world transform on a transparent buffer with its own
  transform, opacity, masks, effects, and matte chain (ancestor group opacity
  is applied once to the target subtree); it stays a normal sibling layer in
  paint order unless hidden. A hidden/empty matte gives zero coverage
  (inverted modes give full coverage).
- Coverage is evaluated in linear straight-alpha working space: `alpha` uses
  `clamp(a, 0, 1)`; `luma` uses
  `clamp(clamp(0.2126*r + 0.7152*g + 0.0722*b, 0, 1) * clamp(a, 0, 1), 0, 1)`;
  inverted modes use `clamp(1 - coverage, 0, 1)`.
- CPU and GPU both implement matte coverage natively (`fs_matte`, no
  `gpu_cpu_fallback`); GPU matches CPU within the existing ~6-8 code value
  tolerance and region renders match the full GPU crop on a fixed adapter.
  Track matte content participates in the scene content hash/frame cache key.
- `node show` exposes top-level `track_matte` (plus full `node.track_matte` and
  `bounds.track_matte`), `node bounds` reports `track_matte`, and `node query`
  returns `has_track_matte` + `track_matte` and accepts
  `--has-track-matte BOOL`. Dirty bounds union a target with its matte and
  close transitively over matte dependencies in both directions.
- HTML frame export per-node tiles and legacy `project export-html` do not
  evaluate track matte semantics; use pixel rendering for byte-reference
  parity.

### Semantic node tags (M37)

Every scene node may carry optional static semantic tags and dotted
relationship labels as an additive `Node.tags: Vec<String>` (default empty,
omitted from serialized JSON when empty, so existing scenes serialize and
hash unchanged):

```pwsh
ninocut node create --kind text --id title --content "Hello" --font-size 32 \
  --tag title --tag hero --tag hero.product --session-id <ID> --json
ninocut node update title --tag title --tag hero.product --session-id <ID> --json
ninocut node update title --clear-tags --session-id <ID> --json
ninocut node query --tag hero --session-id <ID> --json
ninocut node query --tag-prefix hero --session-id <ID> --json
```

- **Syntax and bounds:** tags are canonical lowercase ASCII (at most 32
tags per node, 1..=64 characters each): letters `a-z`, digits `0-9`, `_`,
`-`, with `.` separating non-empty relationship segments (no leading,
trailing, or consecutive `.`). Examples: `hero`, `title`, `primary`,
`camera.primary`, `audio.voiceover`. Duplicate tags are rejected
(`invalid_argument`). Scene JSON and schemas require already-canonical tags;
CLI edit/query input is trimmed and ASCII-lowercased before validation.
- **Editing:** `node create`/`node update` accept repeatable `--tag TAG`,
which replaces the node's full tag list (repeat to set multiple);
`--clear-tags` clears it and conflicts with `--tag`. Invalid values fail
typed `invalid_argument` naming the node and ``tags[index]`` (count errors
name field ``tags``) and no partial write occurs. `node import` validates the
same way.
- **Query semantics:** `node query --tag TAG` is exact-match (repeatable,
AND across filters). `--tag-prefix PREFIX` matches any tag equal to `PREFIX`
or beginning with `PREFIX.` (segment boundary; repeatable, AND); it does not
match `PREFIX-suffix` or `PREFIXx`. For example `--tag hero` matches only
`hero`, while `--tag-prefix hero` matches `hero`, `hero.product`, and
`hero.cta`. Tag filters compose with all existing query filters with AND and
return nodes in stable preorder; `filters.tags`/`filters.tag_prefixes` report
the normalized filter values.
- **Outputs and schema:** `node show`, `node list`, and `node query` include
`tags` when non-empty (via full Node JSON); `node tree` and
`project context` node list/detail include `tags` when non-empty. Scene,
project, and checkpoint schemas accept the optional array additively with
the same bounds/charset/unique rules; invalid tags in scene/project JSON fail
load validation with the node id and `tags[index]` path.
- **Limits:** tags are static metadata: they are not rendered, animated, or
semantically resolved by the renderer/HTML exporter, and do not rename or
create references to nodes/assets. Tags do participate in scene serialization
and therefore the scene content hash when non-empty.

### Node effects

`node effect add NODE --type <blur|shadow|color_adjust|glow> [fields]`

These are the four supported built-in effect types:

- `blur`: `--radius PX` (required).
- `shadow`: `--color #hex --offset x,y --blur PX` (all required).
- `color_adjust`: at least one of `--brightness`, `--contrast`,
  `--saturation` (required; omitted factors default to 1.0; non-negative).
- `glow`: `--color #hex --radius PX [--intensity FACTOR]` (color and radius
  required; intensity defaults to 1.0; non-negative).

All numeric fields must be finite; radii, blur, brightness/contrast/saturation,
and glow intensity must be non-negative (shadow offset may be negative).
`node effect update NODE --index N [fields]` updates only fields valid for
the existing effect type and preserves unspecified fields.
`node effect remove NODE --index N`, `node effect list NODE`. Effects are
ordered by index and serialized through the native scene model. Blur radius,
shadow blur, and glow radius above 128 target pixels are clamped to 128 with an
`effect_radius_clamped` warning.

- **Leaf-only rendering:** built-in effects render on leaf content nodes
  (rect, ellipse, path, image, text, video, mesh3d, leaf HTML). Effects on
  group nodes (or HTML with children) are not rendered and the renderer emits
  `unsupported_effect_on_group`; put effects on the leaf content nodes.
  Animation channels targeting an inert group effect evaluate numerically but
  do not change pixels.
- **Blur is isotropic only:** native `blur` has one scalar `--radius`
  (target pixels) applied as a symmetric three-pass box blur approximating a
  Gaussian on both axes. It has no direction/angle/X-Y/`radius_x`/`radius_y`/
  `length` control and cannot produce directional/horizontal motion blur.
  Animate leaf blur with `generic.scalar:effect.<index>.radius` keyframes.
  MainFX `directional_blur` is an official FX plugin option with its own
  plugin/fuel limits, not native blur; FX plugin issues belong in the
  dedicated `NinoCut-MainFX` repository.
- **Update errors:** `node effect update` validates flags against the effect
  actually stored at `--index` and names the index, actual type, accepted
  flags, and valid index range on mismatch; use `node effect list` to map
  indices to types.

**Target restriction:** `node effect add` and `node effect update` reject
non-adjustment `group` nodes and materialized `html` nodes (HTML nodes with
child scene nodes) with typed `invalid_argument`, because those containers do
not render node effects. Childless adjustment-layer groups (`--adjustment`)
do legitimately apply effects to lower siblings and remain allowed; plain HTML
nodes without materialized children also render effects. Loaded/legacy project
files that already contain such effects still validate and render with the
deterministic `unsupported_effect_on_group` warning.

**HTML/CSS parse effects (`html_parse`):** these four built-in effect types are
native renderer primitives derived from HTML/CSS filters, shadows, glows, and
color adjustment; they are kept for HTML/CSS and renderer parity and are not
bundled official plugin effects. `Effect::source()` and `Effect::is_html_parse()`
return `"html_parse"`/`true`; CLI `node effect add/update/remove/list` payloads
include `"source": "html_parse"` on every effect object. Official effect
plugins (including glow, deep glow, drop shadow, and the MainFX suite) are
installed separately with `plugin install-official --json`.

### Node plugin effects

Per-node WASM plugin effects attach installed image effect plugins directly to
one scene node (ADR 0035). They are separate from the built-in `node effect`
HTML/CSS parse effects and from the global `render start --effect-plugin`
post-render effect. All four commands are session-required; add, update, and
remove are mutating atomic project writes, while list is non-mutating. They
return the normal envelope and human summaries.

```pwsh
ninocut node plugin-effect add NODE --plugin ID [--params JSON] [--enabled BOOL] [--padding PX]
ninocut node plugin-effect update NODE --index N [--plugin ID] [--params JSON] [--enabled BOOL] [--padding PX]
ninocut node plugin-effect remove NODE --index N
ninocut node plugin-effect list NODE
```

Flags and validation:

| Flag/field | Meaning |
| --- | --- |
| `--plugin ID` | Required on add; optional replacement on update. Must be a valid NodeId-grammar plugin id (1–128 ASCII letters/digits/`._:-`, no `..`). The plugin must be installed and enabled at render/dry-run/export time (not checked by the edit command itself). |
| `--params JSON` | Parameter JSON object, default `{}`. JSON `null` normalizes to `{}`; any non-object JSON fails typed `invalid_argument`. Initial values are compiled with the installed manifest at frame 0 and must match declared types/bounds. Inline keyframe/animated parameter objects (`{"keyframes":[...]}`) are rejected; animate parameters through scene animation channels `plugin_effect.<index>.<param>` instead (see below). |
| `--enabled BOOL` | Explicit `true`/`false`; default `true` on add. Disabled attachments are stored but skipped during rendering/host loading. |
| `--padding PX` | Finite target-pixel reach in `0..=1024`, default `0`. Expands the node's bounded effect region by the padding (rounded up to whole pixels, clamped to the target) for kernels that grow beyond content bounds; included in node/effect bounds for dirty-region calculations. Invalid/NaN/out-of-range values fail `invalid_argument`. |
| `--index N` | Zero-based attachment index for update/remove. Unknown node or out-of-range index fails `not_found`; scene validation errors are typed. `update` requires at least one of `--plugin`, `--params`, `--enabled`, or `--padding` (otherwise `invalid_argument`) and preserves unspecified fields. |

Payloads: every command returns `project`, `session`, `node` (node id string),
`plugin_effects` (array in declaration order), and `count`. `add`,
`update`, and `remove` also return `index` and `plugin_effect` (the
created/updated/removed attachment; `remove` returns the removed object while
`plugin_effects` is the remaining list). `list` returns `plugin_effects` and
`count` and prints one `index: plugin=... enabled=... padding=... params=...`
line per attachment (or a no-effects message) in human mode.

Scene model and rendering:

- Each node gains additive `plugin_effects: [{plugin, params, enabled,
  padding}]`; scene/project/checkpoint schemas include the optional array and
  old scenes are unchanged. `node show`, `node list`, and `node query` include
  `plugin_effects` in the node object; `--has-effects true` matches nodes with
  built-in effects or plugin effects (and `has_effects` is true when either is
  non-empty). `node duplicate`, reparent, delete, and animation/clone operations
  preserve or remove attachments with the node.
- Installed enabled image plugins work: v3 image plugins (ABI
  `ninocut.effect/v2`) and legacy v2 image plugins (ABI `ninocut.effect/v1`).
  Audio plugins, schema/ABI mismatches, RGBA32F output, custom-sized output that
  changes the region dimensions, required extra inputs, and inline keyframe
  objects in `params` are rejected with typed errors including the node id.
  Node effect v1 supplies no extra inputs or automatic previous/next frames
  (optional declared inputs are unavailable and `prev_*`/`next_*` sample as
  0).
- CPU rendering applies enabled attachments after native layer effects in
  declaration order to the layer's offscreen scratch region (content bounds
  plus padding, bounded by the render target; nested groups work and group
  effects apply to composed children). The scratch linear premultiplied f32
  frame is converted to sRGB premultiplied RGBA8 for the plugin, and the
  returned RGBA8 frame must match the region dimensions before being converted
  back. Missing/uninstalled/disabled plugins, bad params, and plugin failures
  fail typed (never silently skipped); existing engine render entry points
  without a plugin host reject scenes with enabled plugin effects.
- The GPU backend renders node plugin effects on the GPU path (ADR 0037):
  after native layer effects, only the layer's current bounded scratch texture
  region is read back to a tight frame, converted to the CPU-identical sRGB
  premultiplied RGBA8 host frame, passed to the plugin host, and uploaded
  back into a same-region GPU texture so subsequent native/plugin effects and
  compositing stay on the GPU. The render keeps `backend: "gpu"` and reports
  no `gpu_cpu_fallback` warning when an adapter is available; `gpu_cpu_fallback`
  remains reserved for genuine GPU errors (adapter/resource limits, validation
  failures). WASM execution itself remains CPU-sandboxed inside the host
  call. Missing host, wrong output dimensions, and host errors are typed
  render errors (never silently skipped or retried on CPU).
- One `WasmEffect` instance is cached per `(plugin id, node id, enabled effect
  slot)`, so persistent plugin state (`effect.state_bytes`) carries across
  sequential frames in frame order within one render/capture/inspect/
  `project export-html` invocation. State starts fresh zero at each new CLI
  invocation. `--split` workers are separate `capture` processes, so each
  chunk starts fresh node plugin state (state is not shared across chunks);
  the global `--effect-plugin` post-effect is still applied once sequentially
  in the parent after merging.
- Enabled node plugin effects disable the frame cache for that scene so
  sequential state is deterministic. `render start --dry-run` loads and
  validates all enabled attachments (plugin/ABI/media/params/padding) before
  writing any media, as do render, capture, inspect, and HTML export.
- `project export-html` loads the referenced plugins from the registry
  (`NINOCUT_PLUGIN_ROOT` isolates it) and renders node plugin effects through
  the sandboxed WASM plugin host inside the per-node raster fallback tile;
  animated params are sampled from the same per-frame node state used for
  rendering, so tiles apply animated values and animation metadata comments
  include the channels. Parity metadata reports `effects` and `effect.plugin`
  as `raster_fallback`. Missing or broken plugins fail typed instead of
  rendering without the effect.
- **Host WASM fuel budget (M32 scaled per invocation):** `EffectLimits`
  defaults are `fuel = 200_000_000`, `fuel_per_pixel = 1024`,
  `fuel_per_audio_sample = 512`, `max_fuel = 2_000_000_000`; each plugin
  image invocation gets
  `min(2,000,000,000, 200,000,000 + width * height * 1024)` fuel (a
  deterministic wasmtime instruction budget; see `docs/plugin-development.md`
  and `docs/plugin-sdk.md`). The budget is scaled per invocation, not a fixed
  200M cap: 960x540 (518,400 px) gets `200,000,000 + 518,400 * 1024 =
  730,841,600`; 1920x1080 (2,073,600 px) is capped at `2,000,000,000`.
  Older v1.7.0 builds used a fixed `200,000,000` base budget without
  per-pixel scaling; current builds report the effective scaled budget. For
  node plugin effects, `width * height` is the node's padded scratch region
  in target pixels for the current frame: content bounds after the animated
  transform (animated scale/position/size change the region dimensions)
  expanded by `--padding` (rounded up to whole pixels, 0..=1024, clipped to
  the render target). Larger regions/padding raise the allowance by 1024 per
  pixel (up to the 2B cap) but also increase plugin work; a blur kernel can
  grow faster than the allowance. Example: a 240x240 node at 1.0x with
  `--padding 40` has a roughly 320x320 = 102,400 px region, so the effective
  budget is `200,000,000 + 102,400 * 1024 = 304,857,600`. Explicit bounded
  overrides: v3 manifests may declare optional `effect.fuel_limit` (integer
  10000..=16000000000; v2 rejects it) and plugin-executing commands accept
  `--effect-fuel-limit U64` (same range; precedence CLI > manifest >
  default). The resolved limit overrides `max_fuel`; values below the default
  200,000,000 base also lower the base so the cap equals the limit, with
  scaling factors unchanged; invalid values fail typed
  `invalid_argument`/`plugin.invalid`. `render start --dry-run --json`
  validates enabled attachments and emits additive `plugin_fuel`:
  `post_effect` (`source_width`/`source_height` -> `estimated_per_call_fuel`,
  `base_fuel`, `fuel_per_pixel`, `max_fuel`, `fuel_limit_source`,
  `manifest_fuel_limit`, `cli_fuel_limit`, `basis`, `certainty`, `note`),
  `audio_effect` (explicit WAV `interleaved_samples` ->
  `estimated_per_call_fuel`, `fuel_per_audio_sample`; null when timeline
  audio is mixed only at render time), and `node_effects` (static
  `node_world_bounds` + padding estimates with `region_width`/
  `region_height`; null/`unknown` when the scene has animation,
  precomp-scoped bounds, or non-visible bounds). These are bounded per-call
  caps, not predicted `fuel_used`; node static estimates can differ from the
  render-time scratch region because of animation clipping/rounding/text
  measurement/HTML/3D. `--dry-run` loads and validates enabled attachments
  (plugin/ABI/media/initial params/padding) but does not execute frames. Fuel
  exhaustion is detected at render/capture/inspect/export time and surfaces as
  a typed render error with `invalid_argument` (exit code 2) naming the node,
  plugin, and attachment index; the underlying host error is
  `HostError::FuelExhausted` (code `plugin.fuel_exhausted`) with message
  `plugin <id> exhausted its fuel budget of <effective budget>`. Mitigate by
  keeping `--padding` at the kernel's real reach, reducing blur/kernel cost
  or node region/animated scale, or using built-in `node effect add --type
  blur` when acceptable (test frames at maximum animated scale with
  `capture --frame N`; `--split` does not reduce per-frame node fuel).
  Fuel/efficiency failures in official MainFX plugins (for example
  `gaussian_blur`) are FX plugin issues outside this repository: report them
  in the dedicated `theMikudev/NinoCut-MainFX` repository.

#### Animating node plugin effect parameters (ADR 0036)

Node plugin effect parameters can be keyframed through scene animation generic
channels named `plugin_effect.<index>.<param>`. `<index>` is the zero-based
index into `node.plugin_effects` (the attachment array, including disabled
entries) and `<param>` is a manifest parameter name matching
`[A-Za-z_][A-Za-z0-9_]*`. The key must already exist in the attachment's
`params` object; each sampled frame replaces
`plugin_effects[index].params[param]` before rendering and HTML export (the
channel never inserts missing keys). Values map to manifest parameter types by
channel kind:

| Channel path | Value kind | Manifest param types / payload |
| --- | --- | --- |
| `generic.scalar:plugin_effect.<index>.<param>` | scalar | JSON number (finite; integral values encode as integer JSON): `float`, `int` (rounded on compile), or `enum` option index |
| `generic.bool:plugin_effect.<index>.<param>` | bool | JSON bool: `bool` |
| `generic.color:plugin_effect.<index>.<param>` | color | JSON array `[r,g,b,a]` with finite components clamped/sanitized to 0..1: `color` |
| `generic.vec2:plugin_effect.<index>.<param>` | vec2 | JSON array `[x,y]` with finite components: `vec2` |
| `generic.vec3:plugin_effect.<index>.<param>` | vec3 | JSON array `[x,y,z]` with finite components: `vec3` |
| `generic.vec4:plugin_effect.<index>.<param>` | vec4 | JSON array `[x,y,z,w]` with finite components: `vec4` |

`generic_vec2:`/`generic-vec2:`, `generic_vec3:`/`generic-vec3:`, and
`generic_vec4:`/`generic-vec4:` aliases are
accepted like the other generic prefixes. CLI animation values accept bracketed
or comma-separated vectors (`[x,y]`/`x,y`, `[x,y,z]`/`x,y,z`, or `x,y` with
z=0 for vec3, `[x,y,z,w]`/`x,y,z,w` for vec4) and the existing color formats
(hex is sRGB→linear; JSON
`{r,g,b,a}` is linear).

```pwsh
# initial params include the keys that will be animated
ninocut node plugin-effect add box --plugin com.example.glow `
  --params '{"intensity":0.0,"tint":"#000000","offset":[0,0],"bias":[0,0,0],"enabled":false}' `
  --session-id <ID> --json
ninocut animation clip add box --id anim --duration-frames 30 --session-id <ID> --json
ninocut animation channel add box anim --path generic.scalar:plugin_effect.0.intensity --frame 0 --value 0.0 --session-id <ID> --json
ninocut animation channel add box anim --path generic.color:plugin_effect.0.tint --frame 0 --value "#000000" --session-id <ID> --json
ninocut animation channel add box anim --path generic.vec2:plugin_effect.0.offset --frame 0 --value "[0,0]" --session-id <ID> --json
ninocut animation channel add box anim --path generic-vec3:plugin_effect.0.bias --frame 0 --value "0,0,0" --session-id <ID> --json
ninocut animation channel add box anim --path generic.bool:plugin_effect.0.enabled --frame 0 --value false --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.scalar:plugin_effect.0.intensity --frame 30 --value 1.0 --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.vec2:plugin_effect.0.offset --frame 30 --value "[12,0]" --session-id <ID> --json
ninocut render start --session-id <ID> --output frame.png --frame 15 --backend gpu --json
```

`animation channel set-keyframes` accepts the same paths in bulk with tagged
`generic_vec2`/`generic_vec3`/`generic_vec4` paths (`{"channel":"generic_vec2","name":"plugin_effect.0.offset"}`).
`animation evaluate` and `node show --frame` report the sampled paths.

Limits and behavior:

- Complex parameters (`curve`, `gradient`, `lut`, `matrix`, `path`) and enum
  option-name keyframes remain static (animate `enum` parameters by
  numeric option index through `generic.scalar`; animate `vec4` through
  `generic.vec4`). Complex values stay as given in `params`.
- Channels with malformed names, non-numeric or out-of-range indices, absent
  param keys, or non-finite values are ignored deterministically (no key is
  added or removed). Unknown generic names remain inert as elsewhere.
- The CLI plugin host compiles the sampled params JSON for each effect apply
  (caching only the last serialized JSON and compiled bytes per
  `(plugin, node, effect index)`), so the manifest still validates every
  animated value's type and bounds. An invalid animated value fails render with
  a typed `invalid_argument` error naming the node id, plugin id, and
  parameter (for example an out-of-range scalar or wrong value kind).
  `--dry-run` validates attachments and initial params; frame-specific values
  are checked when those frames are rendered.
- Each `(plugin id, node id, enabled effect slot)` keeps its cached WASM
  instance and persistent `effect.state_bytes` state across sequential frames
  within one invocation; animated params are compiled per frame without
  resetting state. `--split` workers still start from fresh state per chunk,
  and enabled node plugin effects still disable the frame cache.
- Animation sampling happens in the existing engine per-frame path before
  display-list mapping, so CPU, GPU, region/dirty rendering, and HTML export
  all receive the same animated params object.

### Other node commands

- `node list` - deterministic pre-order with full node objects (masks,
  track_matte, material gradients, path commands, effects, plugin effects,
  tags).
- `node query [--kind KIND] [--parent ID|--root] [--name-contains TEXT]
  [--tag TAG]... [--tag-prefix PREFIX]...
  [--visible BOOL] [--animated BOOL] [--has-masks BOOL]
  [--has-track-matte BOOL] [--has-effects BOOL] [--frame N --fps RATE]` -
  deterministic preorder query list filtered by kind, parent/root, name
  substring, exact semantic `--tag` (AND), semantic relationship
  `--tag-prefix` (matches `PREFIX` or `PREFIX.*`, AND), effective visibility,
  animated channels/clips, masks, track mattes, or effects (built-in
  `effects` or `plugin_effects`). With
  `--frame`/`--fps` results
  report sampled bounds/effective state at that frame; text nodes include
  measured `text_metrics`. Tagged results include `tags` (omitted when empty).
  Adjustment-layer results include
  `adjustment: true` (omitted otherwise). Use this to plan edits instead of
  filtering `node list` manually.
- `node import <FILE> [--parent ID] [--replace]` — import a JSON array or
  `{"nodes":[...]}` document of complete Node JSON in one atomic
  all-or-nothing save. `--parent ID` attaches the imported roots under an
  existing node. Existing node IDs are rejected unless `--replace` is given;
  the whole document is validated before anything is saved. Use the exact
  full node objects from `node show`/`node list`/scene JSON. Malformed
  entries fail `invalid_argument` naming the node id (or `nodes[index]`) and
  field path (for example ``node `root` field `children[0]` ``) instead of
  only a raw serde line/column.
- `node show ID [--frame N] [--fps RATE]` - full node (including
  `masks`, `track_matte`, `effects`, `plugin_effects`, and `tags` when
  non-empty), top-level
  `masks`, `track_matte` (and `adjustment: true` when the node is an adjustment
  layer), bounds, effective values, and when a frame is given, sampled
  animation values at that frame.
- `node bounds ID [--frame N] [--fps RATE]` - measured/animated
  `local_bounds`, `world_bounds`, `visible_world_bounds`, `anchor_mode`,
  visibility/effective visibility, opacity/effective opacity, ancestors,
  mask count, and `track_matte`. `--fps` defaults to project fps.
- `node tree [--node ID]` — nested `{id,name,kind,parent,children,...}`.
- `node delete ID` — removes the node and descendants; returns removed IDs.
- `node duplicate ID --new-id NEW_ID` — deep-copies subtree and its clips.
- `node reparent ID --parent NEW_PARENT [--index N]` or
  `node reparent ID --to-root [--index N]`. `N` is the final zero-based
  index among the target siblings; `N == target sibling count` appends and is
  equivalent to omitting `--index` (when the node is already under the same
  parent, its pre-move sibling count is also accepted as append and clamped).
  Only `N > length` is out of range (`invalid_argument` names
  `0..=length`).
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
  Directory arguments append `project.json` only after verifying the final
  resolved file (including symlinks) stays inside the session folder; a
  `project.json` symlink escaping the session fails typed `invalid_state`.
- `project info` — name, schema, fps, dimensions, background and hex,
  metadata, node/root/mask/asset counts, animation counts, HTML state counts,
  timeline summary, scene content hash, file size.
- `project context [--node ID]` — read-only static context snapshot for agents
  (`schema: "ninocut.project.context/v1"`, no writes, no frame rendering).
  Returns project metadata (schemas, fps, exact duration frames/seconds with
  `source: "timeline" | "animation" | "none"`), state/revision (scene hash,
  file size, session seq/project hash, checkpoint count/latest),
  `scene` (bounded pre-order node list with id/kind/name/parent, tags when
  non-empty, static visible/effective visibility, local/world/visible bounds,
  animated flag, effect counts, roots, max depth, precomp summaries), `assets` (id, kind,
  relative path, exists/referenced, size, bounded SHA-256 up to
  `max_asset_hash_bytes` and aggregate `max_asset_hash_total_bytes` budget
  deduplicated by canonical file path, decoded image dimensions/animation
  metadata when known, capped references, missing/unmapped assets, unused
  warnings), `fonts`
  (loaded status/source/counts, text-node families with available/missing
  status and per-family nodes), `animation` (node clips, channels,
  keyframes/ranges, modifiers and counts), `timeline` (exists, frame rate,
  duration, tracks/clips/markers and audio summary when present), `plugins`
  (installed registry summaries and node `plugin_effects` references with
  installed/available/disabled/missing status, manifest id/schema/version,
  static param validation), `memory` (`path`, `present`, `valid`, `status`
  `absent`|`valid`|`invalid`, raw-byte SHA-256 `revision`, `size_bytes`,
  canonical `config` or null, bounded typed `errors` with `errors_truncated`;
  absent memory reports `present:false`, `valid:false`, `config:null` and
  never fails context), `diagnostics` (project validation diagnostics plus
  missing_font/plugin preflight findings and memory validation errors when
  malformed/unsafe), and `limits` (bounds and truncation flags including
  `max_memory_*`; large lists set `truncated: true`). Asset and project
  paths are bounded: project JSON reads are capped at
  `limits.max_project_json_bytes` (64 MiB), asset paths resolving through
  symlinks outside the project directory are rejected before metadata/hash/
  decode with diagnostic/missing reason `asset_path_escapes_project` (asset
  entries report `exists:false`, `rejected:true`, null size/hash/dimensions),
  hashing stops at the per-file and aggregate budgets with
  `sha256_skipped_size_limit`/`sha256_skipped_byte_budget`, asset reference/
  unused/missing lists are capped (`max_asset_references`,
  `max_unused_assets`, `max_missing_assets` with counts/flags), per-family
  font nodes and plugin used entries are capped, `metadata` is a bounded
  summary (`entry_count`/`returned`/`truncated`/`entries` with oversized
  values summarized), and checkpoint scans are capped
  (`max_checkpoint_files`, `max_checkpoint_json_bytes`,
  `max_checkpoint_total_bytes`; summary carries `returned`,
  `total_count`, `truncated`). `--node ID` returns
  project metadata plus focused `node` detail and `related` asset, precomp,
  animation, built-in effects (`source: "html_parse"`), plugin effects,
  fonts, HTML states, and related diagnostics. Unknown scene node IDs return
  typed `not_found`; malformed node IDs `invalid_argument`. Layout is
  deterministic (stable ordering, no generated timestamps/randomness).
  Diagnostics are static validation/preflight only (still images/models are
  decoded for validation; video/audio media are not decoded); render-time
  warnings and effects require rendering/inspection.
- `project collect --output FILE [--project FILE]` — collect the project,
  referenced media, used user fonts, installed referenced plugin payloads, and
  valid project memory into a deterministic self-contained `.ncpkg` ZIP
  archive (manifest schema `ninocut.project-package/v1`, format
  `ninocut.ncpkg/v1`, output must stay inside the active session folder and
  use the `.ncpkg` extension). The archive contains the exact original
  `project.json` bytes (raw SHA-256 and scene hash recorded in the manifest),
  only media assets referenced by scene nodes/precomps or timeline clips under
  `assets/` (a leading `assets/` in the project-relative path is not doubled;
  the manifest records both `path` and `archive_path`; unused mappings are
  skipped and reported, never bundled), used
  user font files under `fonts/<filename>`, `plugins/<id>/marketplace.json` and
  `plugins/<id>/plugin.wasm` for installed referenced plugins, valid
  `.ninocut/agent.json` under `metadata/agent.json`, and `manifest.json`
  (sorted `entries` with path/sha256/size/kind excluding `manifest.json`,
  project summary/resolution/fps/duration, dependencies, asset/font/plugin/
  memory sections, `skipped`, `unresolved`, `limits`, `capabilities`). Missing
  referenced assets or missing asset mappings fail typed `not_found` without
  writing output; symlinked/escaping asset, user-font, plugin, memory, or
  output paths fail typed `invalid_state`; malformed/missing projects fail
  typed `invalid_argument`/`not_found`; invalid/oversized memory fails typed.
  Missing referenced fonts/plugins are recorded honestly in `unresolved` and
  reported (collection still succeeds); disabled plugins are recorded with
  status `disabled`. System, bundled, generic, and `NINOCUT_FONTS` override
  font files are never bundled (only user fonts from `NINOCUT_USER_FONTS` /
  user font directory that are used by the project); installed referenced
  plugin binaries are bundled by default, missing plugin binaries cannot be.
  Deterministic output: sorted entries, fixed 1980-01-01 ZIP timestamps,
  fixed compression methods/permissions, no absolute paths/timestamps/
  signatures/encryption; repeated identical inputs produce identical bytes.
  Bounds: max 1024 entries (including manifest.json), 256 MiB per file,
  512 MiB total payload, 512-byte entry path / 128-byte path segment, project
  JSON 64 MiB, memory 256 KiB, user font 64 MiB, plugin wasm 16 MiB. Limits
  are reported in `limits` and honest capability gaps in `capabilities`: this
  is collect-only — no restore/import/hydration command exists yet; plugin
  binaries are only included when installed locally; no system/bundled font
  bundling; no signatures, encryption, or timestamps. Existing regular output
  files are atomically replaced via a unique `create_new` temporary file,
  fsync, exact-byte readback, and rename; errors leave no partial output or
  temporary file. Result schema `ninocut.project-package/v1`; human-readable
  output without `--json`, exactly one `ninocut.cli/v1` envelope with `--json`
  and empty stderr in JSON mode.
- `project doctor [--project FILE] [--apply-safe]` — static project
  doctor (`schema: "ninocut.project.doctor/v1"`, read-only unless
  `--apply-safe` is passed). Returns `mode` (`read_only` | `apply_safe`),
  `project`, `session`, `name`, `state` (`scene_hash`, `project_sha256`,
  `file_size_bytes`, `changed`), `summary` (`errors`, `warnings`, `infos`,
  `total`, `returned`, `truncated`, `safe_fixes_available`,
  `safe_fixes_applied`, `changed`), bounded deterministic `issues`, available
  `safe_fixes`, `applied_fixes`, and `limits`. Each issue carries `code`,
  `severity` (`error` | `warning` | `info`), `message`, `suggested_action`,
  `safe_fix` (boolean), and optional stable target id fields (`node`, `asset`,
  `precomp`, `font`, `plugin`, `track`, `clip`, `path`, `session`). Issues are
  sorted deterministically by severity/code/targets/message and deduplicated;
  lists stop at `limits.max_list_items` (500) while summary counts cover all
  issues. Reuses the shared static diagnostics from `project validate`/
  `project context` (missing/unmapped assets, missing asset files/unsafe
  paths/symlinked asset escapes (`asset_path_escapes_project`)/unsupported
  extensions/invalid static content, shared paths, unused assets, missing
  fonts, font status, plugin registry/missing/disabled/
  unsupported media/invalid params, checkpoint scan failures) and adds
  scene/timeline validation issue codes (for example `missing_node`,
  `missing_parent`, `cycle`, `track_matte_missing`, `missing_precomp`,
  `precomp_cycle`, `invalid_timeline`, `overlapping_clips`,
  `clip_out_of_bounds`, `invalid_html_states`), empty/invalid timeline
  checks (`timeline_empty`, `timeline_track_empty`, `timeline_zero_duration`,
  `timeline_clip_asset_kind_mismatch`, `timeline_frame_rate_mismatch`),
  precomp checks (`unused_precomp`, `empty_precomp`), session/state
  consistency (`session_project_file_mismatch`, `session_project_missing`,
  `session_open_project_differs`), project memory validation/unsafe findings
  (`memory_invalid_json`, `memory_invalid_utf8`, `memory_invalid_schema`,
  `memory_unknown_field`, `memory_invalid_field`, `memory_invalid_resolution`,
  `memory_invalid_fps`, `memory_invalid_rule`, `memory_invalid_plugin`,
  `memory_oversized`, `memory_unreadable`, `memory_unsafe_path`), and
  `project_json_not_canonical`. For valid memory, static doctor advisories
  report missing/disabled preferred plugins (`memory_plugin_missing` warning,
  `memory_plugin_disabled` info, `memory_plugin_registry_error` warning
  without creating registry directories) and resolution/fps mismatches
  (`memory_resolution_mismatch`/`memory_fps_mismatch` info). Memory is
  advisory and never modified by `--apply-safe`. Missing projects return
  typed `not_found`; malformed JSON/deserialization and wrong
  schema return typed `invalid_argument`; project JSON reads are capped at
  `limits.max_project_json_bytes` (64 MiB, typed `invalid_argument` when
  exceeded); symlinked asset paths escaping the project directory are
  reported as `asset_path_escapes_project` without probing the target;
  session errors follow existing conventions. `--apply-safe` applies only
  two clearly safe, deterministic, output-preserving, non-destructive repairs
  through the existing atomic project save/session notification path:
  canonical project JSON formatting when the raw document is semantically
  identical to canonical serialization, and normalization of safe relative
  asset paths (`./` segments or repeated `/`) to the same project-relative
  path. It re-reads and verifies the raw project revision (SHA-256) before
  saving and fails typed `invalid_state`/`stale_revision` if the file changed
  since analysis; validates before/after saving, verifies the saved bytes and
  rolls back with a unique `create_new` temporary file only while the file
  still matches the bytes it wrote (concurrent external edits are preserved
  and reported honestly together with any rollback/watcher-notification
  failure), is idempotent, and writes nothing (including session state) when
  no safe fix applies or for read-only runs.
  Destructive or behavior-changing changes — deleting/removing unused assets
  or precomps, installing fonts/plugins, editing node/timeline/content, or
  changing visual behavior — are never applied automatically and appear only
  as `suggested_action`; invalid projects fail `--apply-safe` typed without
  writes. Static doctor limits: it is not a render or inspect replacement and
  does not check render-time warnings/GPU fallback, frame visual quality or
  overlap/text overflow, video/audio codec decode, full image/model geometry,
  glyph coverage/text layout, HTML/CSS compile diagnostics or DOM element-level
  forced-state reference existence, plugin WASM runtime behavior, unused
  installed global plugins/environment hygiene, or git/backup history. Lists
  in `limits.not_checked` mirror these boundaries. Project memory
  (`.ninocut/agent.json`) is advisory only: style, rules, resolution, fps,
  and preferred plugins are reported in context/doctor but never enforced by
  rendering; it is local to the project folder (no cross-machine sync).
- `project qa [--project FILE] [--frame-range START:END] [--step N]
  [--min-text-hold-frames N] [--max-issues N] [--crowd-threshold N]` —
  deterministic read-only motion-design quality checks (`schema:
  "ninocut.motion.qa/v1"`, `schemas/motion-qa.schema.json`, no pixel
  rendering, no files written, no project/session mutation). Returns
  `project`, `session`, scene `width`/`height`, `fps`/`frame_rate`,
  effective `frame_range` (`START:END`, start inclusive, end exclusive; same
  convention for every issue `frame_range`), effective `step`,
  `sampled_frames` (indices), `safe_area` (5% inset per side), `checks`
  (`checked` plus `pin_validation` as `not_applicable`), bounded deterministic
  `issues`, `summary` (total/returned/omitted counts, error/warning/info counts,
  `by_code`, sampled frame count, checks run/not applicable, `truncated`),
  `limits` (effective thresholds/caps plus `not_applicable`), and `heuristics`
  describing every formula and limitation. Every issue has `index`, `code`,
  `severity` (`error` | `warning` | `info`), nullable `node`, `nodes`, inclusive/
  exclusive `frame_range`, `message`, object `fix` (for example text-hold
  `fix.duration_frames`), machine-oriented `suggested_action`, and `details`.
  Issues are aggregated over sampled frames per code/node/key, sorted
  deterministically by severity/code/node/nodes/range/message, deduplicated,
  and truncated at `--max-issues` (1..=1000, default 256) while summary counts
  cover all detected issues. `--frame-range` defaults to the project duration
  (`timeline.duration_frames` when a timeline exists, otherwise the maximum
  animation clip end at project fps; static projects default to `0:1`), must
  use `START:END` with `end > start` and `end <= max(1, duration_frames)`
  (otherwise typed `invalid_argument`), and `--step` (>= 1) defaults to the
  smallest step sampling at most 300 frames; explicit steps that would sample
  more than 300 frames fail typed `invalid_argument`. `--min-text-hold-frames`
  is >= 1 (default 45) and `--crowd-threshold` is >= 1 (default 8). Missing
  project files return typed `not_found`; malformed/invalid project JSON returns
  typed `invalid_argument`; project JSON reads are capped at 64 MiB. Checks
  (all evaluated via `SceneRenderer::evaluate_scene_at_frame`, no pixels):
  `offscreen` (error, painted leaf completely outside frame) and
  `clipped_offscreen` (warning, painted leaf extending outside frame) across
  sampled frames; `out_of_safe_area` (warning) for effectively visible
  non-empty text and `logo`-tagged nodes outside the 5% inset; `overlap`
  (warning) among effectively visible painted leaves excluding groups,
  adjustment layers, precomp nodes, HTML containers, ancestor-descendant pairs,
  and track-matte pairs (geometric only, may be intentional); `text_hold`
  (warning) for closed visible text intervals whose estimated duration
  (`first_invisible_sample_frame - first_visible_sample_frame`) is below
  `--min-text-hold-frames` with `fix.duration_frames`; a pre-range visibility
  probe marks intervals already visible before the checked range as open-start
  and skips them, and intervals still open at the range end and transitions
  between samples are not reported; `crowd`
  (warning) when strictly more than `--crowd-threshold` effectively visible
  painted leaves intersecting the frame change sampled local transform or world
  bounds (>0.5 px) between two consecutive samples; `judder` (warning) for
  conservative translation acceleration >= 2000 px/s^2 of world-bounds center
  across three consecutive samples (rotation/scale/opacity jumps, optical
  judder, and sub-sample motion are not modeled); `flash` (warning) from an
  analytic full-frame linear RGB/luminance proxy (scene background + solid-color
  painted leaf bounds area, effective opacity, and color in paint order) when
  adjacent sampled changes are >= 0.35 with direction reversal — not
  pixel-accurate and excludes gradients/images/video/HTML/meshes/text glyph
  coverage/masks/effects; `low_contrast` (warning) from analytic WCAG
  relative-luminance ratio for clear solid-color text over an opaque solid
  scene background or opaque solid rect/ellipse/rounded rect actually covering
  the text geometry (ellipse and rounded-rect containment is checked; rotated
  or uncertain shapes are conservatively skipped) with no later overlapping
  paint and no masks/effects/plugin effects/non-normal blend, reported below
  3.0; adjustment layers that can affect the text or its backdrop in any
  composition scope skip the confident check and emit info issue
  `low_contrast_not_evaluated` with reason; gradients/images/video/HTML/
  meshes/partial or translucent backgrounds/effects/blends are skipped honestly.
  `pin_validation` is listed
  as not applicable because NinoCut has no corner-pin/perspective warp node,
  effect, or model, and emits no fake issues. Issues aggregate only sampled
  frames; `--json` emits one `ninocut.cli/v1` envelope with empty stderr, and
  human-readable output is printed without `--json`.
- `project memory show [--project FILE]` — read-only `project.memory.show`.
  Reads `<project folder>/.ninocut/agent.json` (schema `ninocut.agent/v1`)
  and returns `schema: "ninocut.project.memory/v1"`, `project`, `session`,
  `path`, `present:true`, `status:"valid"`, raw-byte SHA-256 `revision`,
  `size_bytes`, canonical `memory`, `advisory:true`, `note`, and `limits`.
  Never writes and never creates `.ninocut`. Missing memory returns typed
  `not_found` (`error.context.kind="memory_not_found"`); malformed/oversized
  memory returns typed `invalid_argument` with `error.context.kind` set to
  the diagnostic code (`memory_invalid_json`, `memory_invalid_utf8`,
  `memory_invalid_schema`, `memory_unknown_field`, `memory_invalid_field`,
  `memory_invalid_resolution`, `memory_invalid_fps`, `memory_invalid_rule`,
  `memory_invalid_plugin`, `memory_oversized`); symlinks or paths escaping
  the project folder fail `invalid_state` (`memory_unsafe_path`).
- `project memory set --file FILE [--project FILE]` — validate and atomically
  save `project.memory.set`. `FILE` must be a regular UTF-8 JSON file inside
  the active session folder, max 256 KiB. The memory document is a closed
  object with required `schema: "ninocut.agent/v1"` and optional bounded
  `style`/`target` (non-whitespace, no control characters, <=256 chars),
  `resolution` (`{width,height}` integers 1..=65535), `fps`
  (`{numerator,denominator}` positive 32-bit integers, reduced on save, e.g.
  `60/2` -> `30/1`), `rules` (<=64 unique non-whitespace strings <=512 chars,
  no control characters), and `preferred_plugins` (<=32 unique plugin ids in
  plugin id syntax: ASCII letters/digits/`. _ : -`, max 128 bytes, no `..`;
  installation is not required to store or validate memory). Unknown fields,
  wrong types, invalid/duplicate values, or wrong/missing schema fail typed
  `invalid_argument` with `error.context.kind` and optional `field` before
  any write; no timestamps are stored. Canonical output is deterministic
  pretty JSON with a trailing newline; write uses a unique `create_new`
  temporary file, fsync, atomic rename, and exact-byte readback verification.
  Creates `.ninocut/` inside the resolved project folder only; `.ninocut` or
  `agent.json` symlinks/non-regular files/escapes are rejected typed
  `invalid_state` (`memory_unsafe_path`) and targets are never read or
  written. Returns the show payload plus `created`, `changed`, and
  `previous_revision`; setting identical canonical bytes reports
  `changed:false` without rewriting. Malformed/oversized existing memory can
  be repaired by a valid `set`. Human-readable output is printed without
  `--json`; JSON mode emits exactly one `ninocut.cli/v1` envelope.
- `project update` — `--name`, `--fps RATE`, `--width`, `--height`,
  `--background #hex`, `--metadata JSON` or `--metadata-file FILE`
  (session-contained; replaces scene metadata with a JSON object), or
  `--clear-metadata`.
- `project validate [--stats]` — validates and returns
  `{project, session, valid, errors, warnings, diagnostics}`. Diagnostic
  objects contain `severity`, `code`, `message`, and optional `asset`,
  `path`, `node`, `track`, or `clip`. Codes include `invalid_json`,
  `unsupported_schema`, `invalid_project`, `invalid_scene`,
  `invalid_timeline`, `invalid_asset_path`, `asset_path_escapes_project`,
  `missing_asset_file`, `asset_not_file`, `unsupported_asset_extension`,
  `invalid_asset_content`,
  `missing_asset_mapping`, `shared_asset_path`, and `unused_asset`.
  Unused assets are reported as warnings even without `--stats`.
- `project validate --stats` — adds statistics: node count, root count,
  depth, animation counts (clips, channels, keyframes, modifiers), asset
  counts (missing, unused), inactive/effective visibility counts, and
  per-frame active node counts when a timeline exists; diagnostics
  errors/warnings are included.
- `project save` - validates the project and active session, re-saves atomically, and notifies the watcher; watcher-notification failure rolls back to the exact original bytes (or original absence) while the file still matches the bytes written, preserving concurrent external edits and reporting rollback/notification failures in the typed error.
- `project patch apply FILE [--dry-run] [--expected-revision REV] [--project FILE]`
  validates and applies a bounded `ninocut.patch/v1` JSON patch atomically
  (`FILE` is session-contained, max 4 MiB; max 1000 operations; schema
  `schemas/patch.schema.json`). The document is
  `{"schema":"ninocut.patch/v1","operations":[...]}`; unknown schema, root
  fields, operation fields/operations, and `set` fields fail typed
  `invalid_argument` naming the operation index and field path (for example
  `operations[1].set.bogus`). Operations apply sequentially in memory to a
  single read-only project load:
  - `node.update`: `{"op":"node.update","id":"ID","set":{...}}` (non-empty set).
  - `node.create`: `{"op":"node.create","id":"ID","kind":"KIND","parent":"ID"|null,"set":{...}}`
    (parent optional; required kind fields follow `node create`).
  - `node.delete`: `{"op":"node.delete","id":"ID"}` removes the subtree.
  - `node.reparent`: `{"op":"node.reparent","id":"ID","parent":"ID"|null,"index":N}`
    (parent required, null means root; index optional).
  Supported `set` fields are `name`, `visible`, `opacity`,
  `blend_mode`, `position`, `rotation`, `scale`, `anchor`,
  `anchor_mode`, `adjustment`, `tags` (full replacement; `[]` clears),
  `track_matte` (string or null to clear), `fill` (hex or null to clear),
  `stroke_color`, `stroke_width`, `size`, `corner_radius`,
  `corner_top_left`, `corner_top_right`, `corner_bottom_right`,
  `corner_bottom_left`, `asset`, `fit`, `source_in`, `source_out`
  (value or null to clear), `speed`, `volume`, `looped`, `content`,
  `font_family`, `font_size`, `font_weight`, `font_style`,
  `text_color`, `line_height`, `letter_spacing`, `text_align`,
  `max_width` (number or null), `box_size` (`"auto"`, `"w,h"`,
  `[w,h]`, or null), `markup`, `commands` (JSON command array or JSON
  string), `closed`, `fill_rule`, `precomp`, `time_offset`,
  `time_scale`. Vectors accept `"x,y[,z]"` strings or number arrays;
  colors accept the normal `#hex` forms; times accept rational strings or
  numbers. Unsupported node flags (gradients, shadows/effects, masks, plugins,
  file-based markup/commands/time-remap, stroke/gradient clearing, mesh size
  clearing, and similar) are intentionally not part of v1 and fail as unknown
  fields instead of being ignored. Each operation reuses the existing
  `NodeEditArgs`/editor validation, then runs `Project::validate`/`Scene::validate`
  and scene/timeline asset-mapping checks; invalid precomps, parents, tags,
  timeline/assets, html_states, or unmapped asset references fail typed with the
  operation index. Deterministic conflicts fail `invalid_state` with
  `error.context.kind="conflict"`, operation index, node, field, and
  `previous_operation`: overlapping updates to the same node+field (including
  create-time set fields and reparent `parent`), duplicate creates/existing
  ids, updates/operations on nodes removed by an earlier delete, duplicate
  deletes, and reparent cycles/duplicate reparents. Any error writes nothing
  and triggers no session notification.
  `--dry-run` performs full validation and returns the planned ordered diff
  without writing or notifying (`applied:false`, `dry_run:true`, `valid:true`,
  `operations`, `changed`, ordered `changes` with `fields` before/after,
  `changed_nodes`, `before`/`after` `revision`+`scene_hash`+`nodes`,
  resulting `state`, empty `diagnostics`, and `limits`); invalid or
  conflicting patches still fail typed. `--expected-revision REV` checks the
  lowercase SHA-256 hex of the raw current `project.json` bytes
  (case-insensitive match against the single loaded document); mismatch returns
  `invalid_state` with `error.context.kind="stale_revision"`,
  `expected`, and `actual`, and writes nothing. Apply (no `--dry-run`) with
  `changed:true` runs one atomic project save, byte readback verification, and
  one watcher notification; notification or verification failure rolls back
  only while the file still matches the bytes written (exact original bytes
  via unique `create_new` temporary file; concurrent external edits are
  preserved) and reports rollback/watcher errors honestly instead of
  discarding them. Apply with `changed:false` (empty operations or
  semantically no-op updates) validates/evaluates the patch without
  rewriting the file or notifying the watcher; `applied:true` indicates
  apply mode (`dry_run:false`), while `changed` indicates whether project
  state changed. Project JSON reads and atomic saves are capped at
  `limits.max_project_json_bytes` (64 MiB); an oversized projection fails
  typed `invalid_argument` before writing and preserves the existing file bytes.
  Result schema is
  `ninocut.patch.result/v1` with `schema`, `project`, `session`,
  `patch`, `patch_schema`, `applied`, `dry_run`, `valid`, `operations`,
  `changed`, ordered `changes`, `changed_nodes`, `before`/`after`
  revision+scene_hash+node counts, resulting `state` (name/fps/dimensions/
  background/node/precomp/asset/timeline counts), `diagnostics`, and `limits`.
  Re-applying an absolute-value patch is idempotent (`changed:false`, same
  canonical revision). Honest limits: no three-way merge (operations conflict
  instead of merging), no OS file lock (a concurrent writer between the final
  revision re-check and the atomic rename is outside the guarantee; retry on
  `stale_revision`), `--expected-revision` must be supplied separately for a
  retry, and validation is structural/static (installed font/plugin availability,
  render-time diagnostics, and media decode are not checked; missing fonts remain
  valid fallback behavior as in `node update`). When a valid
  `.ninocut/template.json` exists, locked nodes/properties are also enforced by
  `project patch apply` (see `project template` below).
- `project template validate [--project FILE]` - read-only
  `project.template.validate`. Reads `<project folder>/.ninocut/template.json`
  (schema `ninocut.template/v1`, `schemas/template.schema.json`, max 256 KiB),
  validates strict schema/fields, typed slots, defaults/ranges/enums/max_length,
  target nodes/properties/node kinds, locked entries, and image/video asset
  mappings against the current project, and returns
  `schema: "ninocut.project.template/v1"`, `template_path`, `present:true`,
  `status` (`valid`/`invalid`), `valid`, `revision` (raw template SHA-256),
  `size_bytes`, `errors`, `warnings`, bounded deterministic `diagnostics`,
  `errors_truncated`, `summary` (`slot_count`, `locked_count`,
  `locked_entry_count`, `locked_property_count`), normalized `template` (or
  null when invalid), and `limits`. Missing template returns typed `not_found`
  (`error.context.kind="template_not_found"`). Invalid manifests report
  `valid:false` diagnostics with stable codes (`template_unsafe_path`,
  `template_oversized`, `template_unreadable`, `template_invalid_utf8`,
  `template_invalid_json`, `template_invalid_schema`, `template_unknown_field`,
  `template_invalid_field`, `slot_unknown_field`, `slot_invalid_name`,
  `slot_invalid_type`, `slot_invalid_field`, `slot_invalid_target`,
  `slot_invalid_property`, `slot_target_missing`, `slot_target_kind_unsupported`,
  `slot_target_type_mismatch`, `slot_target_locked`, `slot_duplicate_target`,
  `slot_target_conflict`, `slot_invalid_range`, `slot_invalid_max_length`,
  `slot_invalid_enum`, `slot_invalid_default`, `lock_invalid_entry`,
  `lock_unknown_field`, `lock_invalid_node`, `lock_node_missing`,
  `lock_invalid_field`, `lock_invalid_property`, `lock_duplicate`,
  `lock_conflict`). Never writes.
- `project template show [--project FILE]` - read-only
  `project.template.show`. Requires a fully valid template and returns the
  normalized `template`, `summary`, sorted `slots` entries (definition fields +
  `name`, `current_value`, `current {node,property,value}`, `locked`),
  `current_values` keyed by slot name, `locked` entries, `revision`,
  `size_bytes`, and `limits`. Never writes.
- `project template apply --values FILE [--dry-run] [--project FILE]` -
  validates and applies `project.template.apply` atomically. `FILE` must be a
  session-contained regular UTF-8 JSON object mapping slot names to values
  (max 256 KiB; symlinks rejected). Unknown slots, wrong types, min/max
  violations, enum/one_of violations, max_length violations, missing required
  slots, and target intrinsic violations fail typed `invalid_argument` with
  `error.context.field="values.<slot>"` and `error.context.kind` set to
  `template_value_invalid`, `template_value_missing`, or
  `template_value_unknown_slot`; unsupported/missing resulting node edits fail
  typed with `error.context.kind="template_apply"` and node/property context.
  Supplying a slot whose target is locked fails `invalid_state` with
  `error.context.kind="template_locked"`. Result reports `dry_run`, `applied`,
  `changed`, ordered `changes` (`slot`, `source` value/default, node,
  property, before/after), `changed_nodes`, `resolved_values`, `unset_slots`,
  `visibility` (effective visible/opacity before/after and
  `visibility_changed` per changed node), `text_layout` (bounded unanimated
  CPU text metrics for changed text/font/box nodes: width/height/measured,
  lines, truncated, clipped_lines, overflow, fits, bounded warnings),
  `warnings` count, `warnings_truncated`, `diagnostics` warning entries
  (`text_overflow`, `text_missing_font`, `text_missing_glyph`,
  `hidden_node_change`, `text_measure_unavailable`), `before`/`after`
  revision+scene_hash+nodes, `state`, and `limits`. Text overflow is a
  diagnostic warning only (never auto-resizes or rejects). `--dry-run` returns
  planned changes/diagnostics without writing or notifying; no-op apply
  (`changed:false`) does not rewrite or notify. Apply saves atomically,
  verifies exact saved bytes, notifies the watcher once, and rolls back exact
  original bytes on verification/notify failure while preserving external
  edits; stale revisions fail `invalid_state` `stale_revision`. The template
  manifest is never modified by any command.
- `project template vary --axis SLOT [--axis SLOT ...] [--count N] [--seed S] [--out-dir DIR] [--max-variants N] [--dry-run] [--project FILE]`
  - deterministic in-memory generation and validation of slot-axis variations
  (`project.template.vary`, session-required, capability `mutating: true`,
  `mutating_flags: ["out-dir"]`). Requires a valid template; the master
  project, template manifest, and session watcher are never modified or
  notified. Axes are repeatable slot names in CLI order; duplicate, unknown,
  non-variable, locked, or fewer-than-2-choice axes fail typed
  `invalid_argument` with `error.context.axis` and kinds
  `template_variation_axis_duplicate`, `template_variation_axis_unknown`,
  `template_variation_axis_not_variable`, `template_variation_axis_locked`, or
  `template_variation_axis_choices`. Choices are declared `enum`/`one_of`
  values in declaration order, else `[true,false]` for boolean slots. Bounds:
  at most 8 axes, 64 choices/axis, and 1024 total combinations;
  `--max-variants` is 1..=256 (default 256), `--count` defaults to
  `min(total_combinations, max_variants)`, and explicit counts must satisfy
  1..=min(total_combinations, max_variants). Invalid bounds/counts fail
  `invalid_argument` with `error.context.kind="template_variation_limit"` and
  `limit` (`axes`, `choices`, `combinations`, `max-variants`, `count`).
  Enumeration is the stable lexicographic Cartesian product in axis order with
  the last axis varying fastest; seed defaults to 0 and drives splitmix64
  (`state.wrapping_add(0x9e3779b97f4a7c15)`, then
  `z=(z^(z>>30)).wrapping_mul(0xbf58476d1ce4e5b9)`,
  `z=(z^(z>>27)).wrapping_mul(0x94d049bb133111eb)`, `z^(z>>31)`) with
  Fisher-Yates from the last index down to 1 (`j = next_u64() % (i+1)`); the
  first `count` shuffled combination indices are taken. Same inputs produce
  identical variants, order, and hashes with no duplicates, wall-clock time,
  or unseeded randomness. Each variant is staged/validated in memory with the
  same apply logic and reported with zero-based `index`, `id`
  (`variant-0001`), `values` (axis raw values usable directly by `template
  apply`), `valid` (invalid variants are kept with `valid:false`),
  `errors` (array of typed error objects), `changed`, `changes`,
  `changed_nodes`, `resolved_values`, `unset_slots`, `visibility`,
  `text_layout`, `warnings` count, `warnings_truncated`, `diagnostics`, and
  `revision`/`scene_hash`/`nodes` plus matching `after` (`revision` is the
  apply dry-run projected canonical revision; unchanged variants retain the
  before revision). Command payload uses schema `ninocut.project.template/v1`
  and includes `valid:true` (template valid), `all_valid`, `dry_run`, `out_dir`,
  `manifest_path`, `written`, `seed`, `axis_count`, `axes` (`slot`, `type`,
  `choice_source`, `choices`, `choice_count`, `required`, `target`),
  `total_combinations`, `max_variants`, `count`, `selection`, `summary`
  (`count`, `total_combinations`, `valid`, `invalid`), `variants`, `source`,
  `template_revision`, `variation_schema`, and `limits`.
  `--out-dir DIR` must be session-contained and is preflighted even for
  `--dry-run`: symlinks (path components, output directory, ancestors, or
  targets), outside/escape paths, non-directory/unsafe paths, and collisions
  with the project/template files or their directories are rejected
  (`invalid_state`/`invalid_argument`, `error.context.kind`
  `template_variations_unsafe_path` or `template_variations_invalid_output`).
  Without `--dry-run`, writes deterministic pretty JSON with trailing newline:
  per-variant `variant-0001.json` values objects plus `variants.json` manifest
  (`schema: "ninocut.template.variations/v1"`, `template_schema`,
  `template_path`, `template_revision`, `template_size_bytes`, `template_id`,
  `template_name`, `project`/`project_revision`/`project_scene_hash`/
  `project_nodes`, `source`, `axes`, `seed`, `axis_count`,
  `total_combinations`, `max_variants`, `count`, `valid` (all variants valid),
  `selection`, `summary`, `variants`, `limits`; no timestamps). Variants in
  manifest/report include `values_file` and `values_revision` when `--out-dir`
  is supplied. Writes use a unique `create_new` temporary file, atomic rename,
  and byte readback; only its own target files are overwritten and unrelated
  files/directories remain untouched. `--dry-run` never creates directories or
  writes files even with `--out-dir`. Honest v1 limits: generation/validation
  and optional values/manifest output only; no automatic batch rendering,
  preview, variant filtering/ranking beyond per-variant `valid`/`errors`, or
  applying variants to the master project.
- Template manifest details (`.ninocut/template.json`, schema
  `ninocut.template/v1`): closed root with required `schema` and optional
  bounded `id` (<=128 chars), `name` (<=128), `description` (<=1024), `slots`
  (<=64 typed slots; slot names 1..=64 chars starting with an ASCII letter,
  letters/digits/`_`/`-`), and `locked` (<=64 entries). Each slot has required
  `type` (`text|color|image|video|number|boolean`), required `target {node,
  property}`, optional `required` (default false), `default`, `min`/`max`
  (finite numbers; number slots only, min <= max), `enum` or `one_of` as
  aliases (not both; 1..=64 typed unique entries), `max_length` (text only,
  integer 1..=4096; default text limit 4096 chars), `description` (<=1024).
  Required slots must be supplied explicitly and cannot declare defaults;
  optional slots use their declared `default` when omitted, and omitted slots
  without defaults leave the current project value unchanged. Colors accept CSS
  `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa` (sRGB converted to linear RGBA via
  `Color::from_srgba8`) or existing scene color JSON `{r,g,b,a}` (linear
  components, finite numbers, alpha 0..=1); both resolve to the exact linear
  `Color` stored on the target and reports/diffs show scene color JSON.
  Supported slot targets/kinds: all nodes - `visible` (boolean),
  `opacity` (number 0..=1), `position`/`rotation`/`scale` (text vector
  strings `x,y[,z]`), `position.x/y/z`, `rotation.x/y/z`, `scale.x/y/z`
  (number), `fill`/`stroke_color` (color), `stroke_width` (number >=0); rect/
  ellipse/image/video/html/mesh3d - `size` (text `w,h`), `size.width/height`
  (number >=0; mesh3d needs existing size); rect/image - `corner_radius`
  (number >=0); group - `adjustment` (boolean); image/video - `asset`
  (image slot for image nodes, video slot for video nodes; asset id must exist
  in `project.assets` with matching image or video extension; file existence/
  decode is not checked by templates); video - `looped` (boolean),
  `volume` (number >=0), `speed` (number >0); text - `content`,
  `font_family` (text), `font_size` (number >0), `font_weight` (number
  integer 1..=1000), `font_style` (text normal/italic/oblique), `text_color`
  (color), `line_height` (number >0), `letter_spacing` (number),
  `max_width` (number >0), `box_size` (text `auto` or `w,h` positive).
  `locked` entries are node id strings (whole node locked) or
  `{"node":"ID","properties":["property",...]}` objects (1..=32 canonical
  properties). Lockable canonical properties include all patch set fields;
  vector components normalize to their parent (`position.x` -> `position`,
  `size.width` -> `size`) and all corner radii normalize to `corner_radius`.
  Locks are enforced by `project template apply`, `project patch apply`
  (`node.update/create/delete/reparent`), and direct `node` create/update/
  delete/duplicate/reparent/reorder/import commands: locked whole nodes block
  updates, deletes of their subtree/ancestors' descendant deletes, creates under
  them, reparenting them or children under them, reordering/duplicating them,
  and imports touching them; locked properties block updates touching those
  canonical properties, delete of the node, and template targets. Violations
  fail `invalid_state` with `error.context.kind="template_locked"` plus
  operation/node/property context. A present invalid/unsafe template fails
  closed for those mutating commands with `invalid_state`
  `error.context.kind="template_invalid"`. Honest limits: this is a project-
  local manifest over existing editable nodes/properties, not a composition
  language (no template marketplace, placeholders, loops, conditionals,
  expressions, or auto-resizing); text fit is a diagnostic warning measured on
  unanimated CPU text layout (horizontal glyph overhang beyond fixed box width
  may not be reported); low-level commands outside the enforced surface
  (`node effect/mask/plugin-effect`, `animation`, `precomp`, `timeline`,
  `asset`, `project update`, `doctor --apply-safe`) are not intercepted and
  may bypass locks; project context includes a bounded `template` summary
  (`path`, `present`, `valid`, `status`, `id`, `name`, counts, bounded
  `errors`, `errors_truncated`) and template diagnostics; `project doctor`
  reports malformed/unsafe manifests and invalid bindings/locks with
  suggested actions and never modifies `.ninocut/template.json`.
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
  [--backend auto|cpu|gpu] [--effect-fuel-limit U64]` - exports the complete current frame as inert
  standalone HTML through the real renderer pipeline. Output stays inside the
  session folder. The payload reports `schema: "ninocut.htmlframe/v1"`,
  `frame`, `fps`, rational `time`, dimensions, backend, node/overlay counts,
  scene hash, bytes, parity counts, and warnings. Browser byte-parity is not
  claimed; read per-node parity classes and warnings. The HTML contains no
  scripts or remote URLs. Node plugin effects are loaded from the plugin
  registry (`NINOCUT_PLUGIN_ROOT`) and rendered by the sandboxed WASM plugin
  host inside per-node raster tiles (sampled animated params apply to tiles
  and animation metadata); parity metadata reports `effects` and
  `effect.plugin` as `raster_fallback`, and missing/broken plugins fail typed.
  Adjustment layers rasterize the affected lower-sibling block through the
  last effective adjustment in each sibling scope into one shared PNG scope
  tile (`adjustment: raster_fallback` on the adjustment, `adjustment_scope:
  raster_fallback` on affected siblings, metadata-only wrappers for baked
  nodes, `adjustment: true` retained, no adjustment warning; root-level
  scopes with a non-normal blend bake the scene background as the actual
  backdrop and leave the root background transparent); later siblings
  stay normal and baked nodes trade DOM editability for pixel fidelity.
  Active scene motion blur emits warning
  `motion_blur_html_export_unsupported` and `motion_blur: unsupported`
  node parity because exported elements reflect the frame-center state; use
  raster rendering for pixel-accurate motion blur. Full metadata details are
  in the `html-scenes` skill.

## Asset commands

Supported asset extensions: `png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`,
`ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `emf`, `wmf`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `qoi`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`, `glb`, `gltf`, `mp4`, `mkv`, `webm`,
`avi`, `mov`, `ogv`, `ivf`, `h264`, `hevc`, `h265`, `wav`, `aiff`, `aif`, `aifc`,
`caf`, `mp3`, `flac`, `ogg`, `oga`, `opus`, `m4a`.
PNG/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (.pict/.pct)/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/Radiance HDR (hdr/pic)/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (.jxl)/JPEG 2000 (.jp2/.j2k/.j2c/.jph; `.jph` decode-only)/Netpbm (pnm/ppm/pgm/pbm/pam)/PSD (flattened composite) and single-frame
GIF/WebP are still images (HDR uses the documented clamp + sRGB OETF conversion;
ICNS selects one entry deterministically; DDS stills report asset kind `image_dds`
and decode the documented legacy/DXT1/DXT3/DXT5/ATI1/BC4U/ATI2/BC5U/DX10
(including BC4_UNORM, BC6H_UF16/SF16, and BC7_UNORM/SRGB) top-level-mip subset
with odd-dimension crop; KTX2 stills report asset kind `image_ktx2` and decode
the documented uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB plus
BC1_RGB/BC1_RGBA/BC3/BC4/BC5/BC6H/BC7/ETC2 block-compressed top-level-mip subset
(ETC2_R8G8B8 and ETC2_R8G8B8A8 UNORM/SRGB with ETC1/ETC2 T/H/planar and EAC
alpha) with partial-block crop; AVIF is a still `av01` item with optional
alpha auxiliary item and rejects animated `avis`/HEIF/10-bit/HDR typed; `.heic`/`.heif` assets report kind `image_heic`/`image_heif` and decode one opaque `hvc1`/`hev1` HEVC Main 8-bit 4:2:0 still item and reject alpha auxiliary items/sequences/10-bit/HDR typed; `.cur` assets report kind `image_cur` and decode CUR (type 2; entry hotspots validated inside image bounds and ignored for rendering); `.xbm` assets report kind `image_xbm` and decode strict XBM text (bit 1 = opaque black, bit 0 = transparent); `.xpm` assets report kind `image_xpm` and decode the strict XPM3 palette subset to straight-alpha RGBA8; `.pcx` assets report kind `image_pcx` and decode ZSoft PCX versions 0/2/3/4/5 raw/per-plane-row RLE (16/256-color indexed, 8-bit 3-plane RGB, 8-bit 4-plane straight RGBA; unsupported layouts typed unsupported); `.pict`/`.pct` assets report kind `image_pict` and decode 512-byte-padded, 4-byte `PICT`-prefixed, and trimmed big-endian QuickDraw PICT v1/v2 records (Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed PixMaps, 16/24/32-bit DirectBits packTypes 0/1/2/3/4, white-canvas straight-alpha RGBA8 with clip/region masks and crop/scale; unsupported opcodes/layouts typed unsupported); `.ras`/`.sun` assets report kind `image_sunraster` and decode Sun Raster types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps and grayscale/black-and-white defaults to opaque RGBA8 (TIFF/IFF/experimental types, raw colormaps, truecolor colormaps, and other depths typed unsupported); `.sgi`/`.rgb`/`.bw`/`.rgba` assets report kind `image_sgi` and decode SGI RGB verbatim/strict RLE dimension 1/2/3 1..=4-channel 8-bit images (bottom-to-top planar rows, grayscale/grayscale+straight alpha/RGB/straight RGBA, bpc=2/zsize>4/colormap IDs 1..=3/limits typed unsupported); `.xwd` assets report kind `image_xwd` and decode XWD v7 always-big-endian headers/tables, ZPixmap 1/8/16/24/32 TrueColor masks/indexed/grayscale (optional TrueColor tables accepted), XYBitmap, and Xlib-packed XYPixmap with xoffset/bitmap_unit/bitmap_pad/bit_order/stride validation to opaque RGBA8 (DirectColor/unsupported formats/bpp/visuals/>256-entry indexed/grayscale tables/>65,536-entry TrueColor tables/>8-bit gray tables/limits typed unsupported); `.dpx` assets report kind `image_dpx` and decode single-element big/little-endian DPX Luma/RGB/RGBA/ABGR 8/10/16-bit raw packed/filled images to straight RGBA8 (multi-element/orientation/RLE/unsupported descriptors/packing/limits typed unsupported); `.cin` assets report kind `image_cineon` and decode strict big-endian 1024-byte headers with 3-channel 10-bit RGB big-endian 32-bit words and validated eol/eoi padding to opaque RGBA8 without log conversion (other bit sizes/channels/packing/interleave/sign/sense/limits typed unsupported); `.emf` assets report kind `image_emf` and decode strict little-endian EMR headers/4-byte-aligned records/`EMR_EOF` and the raster subset (`BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` with `SRCCOPY` and identity transform) onto opaque white RGBA8 with bounded 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS DIBs, nearest-neighbor scaling, mirroring and clipping (other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster records/limits typed unsupported, malformed input typed decode); `.wmf` assets report kind `image_wmf` and decode strict optional placeable + standard headers, word-sized records and `META_EOF` and the raster subset (`META_DIBBITBLT`/`META_DIBSTRETCHBLT`/`META_SETDIBTODEV`/`META_STRETCHDIB` with `SRCCOPY` and `DIB_RGB_COLORS`) onto opaque white RGBA8 from the placeable bbox or max positive destination extents (without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version `0x0100`/limits typed unsupported, malformed input typed decode); `.qoi` assets report kind `image_qoi` and decode lossless straight-alpha QOI to RGBA8; `.jxl` assets report kind `image_jxl` and decode JPEG XL keyframe 0 (raw codestream or box container) to straight-alpha RGBA8 with orientation applied, sRGB color request, grayscale expansion, and associated-alpha un-premultiplication (CMYK, CMS/ICC-required colour conversions, unsupported colour encodings, and limits typed unsupported; malformed/truncated input typed decode; decode-only, no encoder); `.jp2`/`.j2k`/`.j2c`/`.jph` assets report kind `image_jpeg2000` and decode JPEG 2000 frame 0 (raw Annex A codestream `ff 4f ff 51` or JP2/JPH boxes) via pure-Rust `oxideav-jpeg2000` 0.0.22 to straight-alpha RGBA8 (reversible 5-3 and lossy 9-7; 1-16-bit scaling, gray/RGB/YCbCr/RGBA/palette, JP2 opacity alpha straight and premultiplied alpha un-premultiplied; strict trailing-byte and `ihdr`/`SIZ` checks; signed/mixed-precision/>16-bit/unsupported layouts/coding tools and limits typed unsupported; malformed/truncated/bad-box typed decode; `.jph` is decode-only and never encoded); `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` assets report kind `image_netpbm` and decode P1-P7 Netpbm to RGBA8, with MAXVAL >255/16-bit and unknown PAM tuple types typed unsupported; `.psd` assets report kind `image_psd` and decode flattened PSD v1 composite images (RGB/Grayscale/CMYK, 8/16-bit depth, Raw/RLE PackBits) to straight-alpha RGBA8, with PSB version 2/ZIP/bitmap/indexed/duotone/Lab/multichannel typed unsupported). Multi-frame GIF and WebP
assets are decoded into all composited RGBA frames with per-frame millisecond
delays and loop metadata; `image` nodes select the frame at the render
playhead time and timeline image clips select the frame at the clip's exact
source time (`source_in + (timeline_time - clip.start) * speed`). Elapsed
time is floor-converted to milliseconds; zero-delay frames contribute no time;
`loop_count 0` loops forever, finite loop counts play that many total cycles
and then hold the last frame for later times. Animation frames/delays are part
of the asset content hash, so cache entries invalidate when any frame or
timing changes. Limits: <=4096 frames, <=16,777,216 pixels/frame, identical
frame dimensions, <=256 MiB RGBA frames/file. WAV (including IEEE float,
WAVE_FORMAT_EXTENSIBLE, and RF64/ds64 decode), AIFF/AIFC, CAF lpcm, MP3, FLAC
(including extended 8/16/24/32-bit), Ogg Opus/Vorbis/FLAC (`.ogg`/`.opus`/`.oga`), and
Opus-in-M4A (`.m4a`) or Opus-in-MP4 audio are audio assets for timeline
mixing, `timeline audio`, and `audio analyze`; Opus-in-MP4/M4A decodes through
the native bounded `Opus`/`dOps` path. Matroska `.mkv` video assets report kind `video_mkv` and decode H.264/HEVC/AV1/VP9 frames plus AAC-LC/HE-AAC v1/Opus/FLAC audio per playhead/timeline. Other extensions fail
`invalid_argument` on import/relink and report `unsupported_asset_extension`
in `project validate`.

- `asset list` — entries with `id`, `path`, `absolute_path`, `kind`,
  `exists`, `size_bytes`, `sha256`, and `references`. SHA-256 hashing uses
  the same bounded per-file (64 MiB) and aggregate (512 MiB) budgets as
  project context, deduplicated by canonical file path; files skipped by the
  per-file limit report `sha256: null` plus `sha256_skipped_size_limit: true`,
  and files skipped by the aggregate budget report
  `sha256_skipped_byte_budget: true` (never partial hashes).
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
| `corner_radius` | scalar | Uniform rect or image corner radii |
| `stroke.width` | scalar (>= 0) | Solid stroke width |
| `stroke.color` | color | Solid stroke color |
| `generic.scalar:<name>` | scalar | Generic scalar channel |
| `generic.color:<name>` | color | Generic color channel |
| `generic.transform:<name>` | transform | Generic transform channel |
| `generic.bool:<name>` | bool | Generic bool channel |
| `generic.vec2:<name>` | vec2 | Generic vec2 channel (serde tag `generic_vec2`) |
| `generic.vec3:<name>` | vec3 | Generic vec3 channel (serde tag `generic_vec3`) |
| `generic.vec4:<name>` | vec4 | Generic vec4 channel (serde tag `generic_vec4`) |

Generic path prefixes also accept underscore/hyphen aliases (for example
`generic_bool:NAME`, `generic_vec2:NAME`/`generic-vec2:NAME`,
`generic_vec3:NAME`/`generic-vec3:NAME`, `generic_vec4:NAME`/`generic-vec4:NAME`). Generic names use the existing
generic identifier grammar. Compatibility generic names remain honored:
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
  gradients. These generic channels are the only animation path for native
  gradient stops/colors/linear angle; there is no dedicated typed gradient
  property path. Stop count, gradient kind, radial shape/center, and
  adding/removing stops remain static; animated stop positions clamp to 0..1;
  `fill_color` is ignored while a fill gradient is present. For palette
  crossfades beyond fixed stops (for example white→blue to blue→white), stack
  two gradient layers and animate `opacity`.
- Effects: `effect.<index>.radius` (blur/glow),
  `effect.<index>.blur` (shadow), `effect.<index>.intensity` (glow),
  `effect.<index>.color` (glow/shadow),
  `effect.<index>.offset_x`/`.offset_y` (shadow), and
  `effect.<index>.brightness`/`.contrast`/`.saturation` (color_adjust).
  The CLI accepts these typed `effect.<index>.<field>` paths directly in
  `animation channel add/remove/set-keyframes`, keyframe/modifier commands,
  `animation evaluate --path`, and list filters; they map to
  `generic.scalar:effect.<index>.<field>` (all fields except color) or
  `generic.color:effect.<index>.color` and are stored/serialized under that
  generic channel name. Unknown/malformed effect paths fail typed
  `invalid_argument` listing valid fields; the underlying generic names remain
  accepted. This typed form is a CLI convenience only: `project.json` stores
  channels with the generic `property_path` variants, i.e.
  `"path": {"channel":"generic_scalar","name":"effect.<index>.<field>"}` or
  `"path": {"channel":"generic_color","name":"effect.<index>.color"}`; a bare
  `effect.<index>.*` string is not a valid `property_path` variant in scene
  JSON.
- Node plugin effects (ADR 0036): `plugin_effect.<index>.<param>` under
  `generic.scalar:` (float/int/enum index), `generic.bool:`,
  `generic.color:`, `generic.vec2:`, `generic.vec3:`, and `generic.vec4:` for
  node attachment params. See "Animating node plugin effect parameters" under Node plugin
  effects for value mapping, examples, and limits.

Unknown generic names remain inert in the engine; scalar/bool values are
validated by type and clamping rules at evaluation time. Channels for missing
node plugin effect indices/params or incompatible kinds are ignored
deterministically during sampling; invalid manifest values fail render typed.

**2D motion and geometry limitations:** native 2D layers are sampled at
discrete integer frames with affine transforms, opacity, and the typed/generic
properties above. Native temporal motion blur/shutter v1 is opt-in per scene or
per `render start`/`capture`/`inspect` invocation (see "Native motion blur"
below): deterministic full-frame subframe accumulation with samples 1..=32 and
shutter angle 0..=360; disabled, shutter 0, or samples 1 bypasses extra renders
and matches single-frame output. v1 has no isolated per-layer pixel motion
blur, motion vectors, or per-layer isolated accumulation: node `motion_blur:
false` holds that node's own animation at frame-center time while descendants
and animated parents still move, and timeline overlays/video-node source frames
are held at the integer frame playhead. There is no 2D shape/text warp,
deformation, or path-command morphing (path `commands` and primitive geometry
stay static); approximate with stepped shape/path swaps and opacity/scale
transitions, or attach an installed image-effect distortion plugin via `node
plugin-effect add` (FX plugin limitations/bugs belong to the dedicated
`theMikudev/NinoCut-MainFX` repository). Gradient stop/color animation is
available only through the generic ADR 0013 channels above.

### Animation value formats

- scalar: finite number (property constraints apply, e.g. `style.font_size`
  > 0, `stroke.width` >= 0).
- bool: `true` or `false`.
- color: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or JSON linear color
  `{"r":..,"g":..,"b":..,"a":..}`.
- vec2: `x,y`, bracketed `[x,y]`, or JSON object/array where applicable
  (including `size` and `generic.vec2:*` channels).
- vec3: `x,y,z`, bracketed `[x,y,z]`, or `x,y` (z=0); also for
  `generic.vec3:*` channels.
- vec4: `x,y,z,w` or bracketed `[x,y,z,w]`; also for `generic.vec4:*` channels.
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
- `animation clip list [NODE] [--node NODE]` — entries `{node, clip}`;
  the optional NODE positional and `--node` are equivalent filters (passing
  both is `invalid_argument`).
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
`{"channel":"generic_scalar","name":"..."}`,
`{"channel":"generic_vec2","name":"plugin_effect.0.offset"}`,
`{"channel":"generic_vec3","name":"plugin_effect.0.bias"}`,
`{"channel":"generic_vec4","name":"plugin_effect.0.rect"}`, etc.); CLI
`--path` takes the familiar dotted form (`opacity`, `transform.position`,
`generic.vec2:<name>`, `generic.vec3:<name>`, `generic.vec4:<name>`).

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
  analyze <FILE>` accepts WAV/RF64 (PCM, IEEE float, WAVE_FORMAT_EXTENSIBLE),
  AIFF/AIFC, CAF lpcm, MP3, FLAC (including extended 8/16/24/32-bit 1-8
  channels), Ogg Opus/Vorbis/FLAC, HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A,
  ALAC-in-MP4/M4A, and Opus-in-MP4/M4A files plus decoded
  audio streams from MP4, AVI, WebM, and Matroska containers. It reports sample
  rate/channels/duration, peak/RMS dBFS with -120 floor, integrated LUFS,
  clipped samples with abs >= 1.0, and a clipping flag.
- `audio_clipping` on a render means the prepared (muxed) audio has samples
  with normalized abs >= 1.0 or the timeline mix clamped pre-clamp samples.
  For external `--audio WAV` with no processing it flags clipping/full-scale
  samples already in the supplied source soundtrack (not newly introduced by
  NinoCut). Check `audio analyze <file>` or `timeline audio` before rendering;
  in the render summary, `audio.analysis` is the final analysis,
  `audio.analysis_before` is present when normalize/mastering ran, and the
  timeline summary carries `audio.clipped_samples` and `audio.pre_clamp_peak`.
  `--normalize-audio`/`--mastering` can lower peaks below full scale and clear
  the final-sample warning, but cannot undo distortion already in the source.
  `--strict-warnings` fails on `audio_clipping` like any other render warning.
- `render start --normalize-audio --target-lufs <LUFS>` (default -14 LUFS,
  peak ceiling -1 dBFS) applies deterministic **linear gain + peak ceiling**
  normalization to MP4 AAC or WebM Opus audio without `--mastering`; this
  linear path is unchanged. Silent or shorter-than-one-analysis-block audio is
  unchanged. `--mastering` (MP4/WebM with audio only; requires audio and is
  rejected for PNG/JPEG/WebP/GIF) instead enables dynamic mastering: 3-band
  multiband compressor + optional target-LUFS gain from `--target-lufs`
  (default -14) + 4x true-peak look-ahead limiter (ceiling -1 dBFS). AAC can
  raise decoded peaks by about 0.15 dB; leave headroom. `render start
  --audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset
  NAME] [--effect-fuel-limit U64]` applies an installed v3 audio plugin once in the parent after file/
  timeline mixing and before normalize/mastering (MP4/WebM with audio only;
  silent formats/no-audio fail typed; validated by `--dry-run`; split applies
  once in the parent) and adds `audio.plugin` to the render summary.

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

### Music arranger, instruments, and dynamic mastering (M26)

`audio instruments [--json]` is global (no session, non-mutating) and lists
the 13 built-in deterministic instruments with `name`, `description`, and
default instrument config: `sine`, `triangle`, `saw`, `square`, `noise`,
`fm`, `pluck`, `kick`, `snare`, `hi_hat`, `clap`, `tom`, `riser`.
Instrument JSON uses `{"kind":"sine"}` style for unit variants and
`{"kind":{"fm":{"ratio":2.0,"index":2.0}}}` for FM.

`audio compose --score FILE --output WAV [--session-id <ID>] --json` is
session-required and mutating; `--score` and `--output` must stay inside the
session folder and the WAV is written atomically as interleaved stereo PCM16.
The score schema is `ninocut.music/v1`:

```json
{
  "schema": "ninocut.music/v1",
  "tempo_bpm": 120,
  "time_signature": {"numerator": 4, "denominator": 4},
  "bars": 2,
  "sample_rate": 48000,
  "master_gain": 1.0,
  "master_pan": 0.0,
  "tracks": [
    {
      "id": "lead",
      "name": "Lead",
      "instrument": {
        "kind": "saw",
        "adsr": {"attack_seconds": 0.01, "decay_seconds": 0.1, "sustain_level": 0.7, "release_seconds": 0.1, "level": 0.8},
        "filter": {"cutoff_hz": 8000, "resonance": 0}
      },
      "gain": 1.0,
      "pan": 0.0,
      "muted": false,
      "solo": false,
      "notes": [
        {"midi": 60, "start_beat": 0, "duration_beats": 1, "velocity": 0.8},
        {"frequency_hz": 440, "start_beat": 1, "duration_beats": 0.5, "pan": -0.2, "detune": 0}
      ],
      "delay": {"time_seconds": 0.3, "feedback": 0.35, "mix": 0.25},
      "reverb": {"room_size": 0.6, "damping": 0.4, "mix": 0.25}
    }
  ]
}
```

- Score fields: schema exact `ninocut.music/v1`; `tempo_bpm` 20..=400;
  `time_signature` numerator 1..=16 and denominator one of 1/2/4/8/16/32
  (default 4/4); exactly one of `bars` (>=1; bar = numerator*4/denominator
  beats) or `duration_seconds` (>0, <=120); `sample_rate` 8000..=192000
  (default 48000); `master_gain` 0..=4 (default 1), `master_pan` -1..=1
  (default 0); up to 64 tracks with unique non-empty ids and up to 100000 notes
  total.
- Track fields: `instrument.kind` one of the 13 instruments; `adsr` defaults
  0.01/0.1/0.7/0.1/level 0.8 (attack/decay/release 0..=10 s, sustain/level
  0..=1); optional `filter` cutoff 20..=20000 Hz default 8000, resonance
  0..=1 default 0; `noise_seed` default 0; `gain` 0..=4 default 1; `pan`
  -1..=1 default 0; optional `delay` (time_seconds default 0.3, range
  0.001..=5; feedback default 0.35, 0..=0.95; mix default 0.25, 0..=1);
  optional `reverb` (room_size default 0.6, damping default 0.4, mix default
  0.25, each 0..=1; deterministic four-comb two-allpass Schroeder).
- Notes: exactly one of `midi` (0..=127 -> `440 * 2^((midi-69)/12)`) or
  `frequency_hz` (1..=20000); `start_beat` >=0 finite; `duration_beats` >0
  finite; `velocity` 0..=1 default 0.8; optional `pan` -1..=1 and `detune`
  cents -1200..=1200. One beat is a quarter note:
  `seconds_per_beat = 60 / tempo_bpm`; note start sample =
  `round(start_beat * 60 * sample_rate / tempo_bpm)` (round half away from
  zero), length = `max(1, round(duration_beats * 60 * sample_rate / tempo_bpm))`,
  score frames = `max(1, round(duration_seconds * sample_rate))`. Notes are
  clipped at score end. Tracks are audible when not muted and either no track
  is soloed or they are soloed; pan is linear balance; per-track delay runs
  before reverb; output is clamped to [-1, 1].
- `audio compose` payload includes `output`, `sample_rate`, `channels`,
  `frames`, `duration_seconds`, `peak`, `clipped_samples`,
  `tracks_rendered`, and `analysis` (AudioAnalysis). Invalid scores fail
  typed `invalid_argument`; unsupported/invalid JSON is rejected before any
  output is written.

`audio master <input> <output> [--config FILE] [--target-lufs LUFS]
[--ceiling-dbfs DB] [--no-multiband] [--output-gain-db DB] --session-id <ID>
--json` is session-required and mutating. It decodes a supported audio input
(WAV/RF64, AIFF/AIFC, CAF, MP3, FLAC including extended, Ogg Opus/Vorbis/FLAC,
HE-AAC ADTS/M4A/MP4, FLAC/ALAC/Opus-in-MP4/M4A, and supported container audio streams), applies `MasteringConfig`, and writes PCM16 WAV
atomically. `--config FILE` is a session-contained JSON
`MasteringConfig`:

```json
{
  "true_peak_limiter": {"ceiling_dbfs": -1.0, "lookahead_ms": 5.0, "release_ms": 80.0, "oversample": 4},
  "multiband_compressor": {
    "enabled": true,
    "low_crossover_hz": 200.0,
    "high_crossover_hz": 2000.0,
    "bands": [
      {"threshold_db": -18.0, "ratio": 2.5, "attack_ms": 10.0, "release_ms": 150.0, "makeup_db": 0.0},
      {"threshold_db": -18.0, "ratio": 2.5, "attack_ms": 10.0, "release_ms": 150.0, "makeup_db": 0.0},
      {"threshold_db": -18.0, "ratio": 2.5, "attack_ms": 10.0, "release_ms": 150.0, "makeup_db": 0.0}
    ]
  },
  "target_lufs": null,
  "output_gain_db": 0.0
}
```

- Flags override config fields: `--target-lufs` sets `target_lufs` (valid
  -70..=-5), `--ceiling-dbfs` sets `true_peak_limiter.ceiling_dbfs` (valid
  -20..=0), `--output-gain-db` sets `output_gain_db` (-60..=24), and
  `--no-multiband` sets `multiband_compressor.enabled = false`.
- Processing order: sanitize non-finite samples to 0 -> 3-band multiband
  compressor (when enabled; 2nd-order Butterworth tree low/mid/high) -> output
  gain -> optional target-LUFS gain (difference clamped +-60 dB) -> 4x
  Catmull-Rom true-peak look-ahead limiter with sliding-minimum gain envelope
  and exponential release -> final 4x true-peak trim and safety clamp. Output
  peak never exceeds the limiter ceiling. Other validation ranges: lookahead
  0..=50 ms, release 0.1..=2000 ms, oversample must be 4, low crossover
  20..=2000 Hz, high crossover > low and <=20000 Hz and below Nyquist, band
  threshold -60..=0 dB, ratio 1..=20, attack 0..=1000 ms, release
  0.1..=5000 ms, makeup -24..=24 dB.
- Payload includes the mastering report fields `lufs_before`, `lufs_after`,
  `peak_dbfs_before`, `peak_dbfs_after`, `max_gain_reduction_db`,
  `average_gain_reduction_db`, `limiter_max_reduction_db`,
  `target_reached`, `clipped_samples`, and effective `config` plus output
  metadata. `target_reached` is true only when post-mastering integrated LUFS
  is present and within 0.1 LU of the requested target (false when no target is
  set). Mastering is single-pass: limiter-heavy material can end with
  `target_reached: false` even though the ceiling is enforced.

`audio effect <input> <output> --plugin ID [--effect-params JSON]
[--effect-preset NAME] [--effect-fuel-limit U64] --session-id <ID> --json` is session-required and
mutating. It decodes any supported audio/media input (WAV/RF64, AIFF/AIFC,
CAF, MP3, FLAC including extended 32-bit, Ogg Opus/Vorbis/FLAC, HE-AAC ADTS/M4A/MP4, FLAC/ALAC/Opus-in-MP4/M4A
and MP4/AVI/WebM/Matroska audio streams) to interleaved f32 at the source sample rate/channels (1-8 channels,
8000..=192000 Hz, at most `max_audio_samples` = 16,000,000 samples), loads an
installed enabled v3 audio plugin (`effect.media = "audio"`, ABI
`ninocut.audio-effect/v1` / `process_audio`), compiles typed params/preset at
frame 0, runs the plugin, converts output f32 via
`round(clamp(x,-1,1)*32767)` to PCM16, analyzes the resulting audio, and writes
`.wav` atomically inside the session folder. Image/v2 plugins and silent or
no-audio inputs fail typed `invalid_argument`; missing plugins are `not_found`;
disabled or broken plugins fail typed `invalid_state`/`invalid_argument`.
Payload: `input`, `output`, `plugin_id`, `media: "audio"`, `format`,
`sample_rate`, `channels`, `frames`, `duration_seconds`, `fuel_used`,
`analysis`; non-JSON output prints a short summary. `--effect-fuel-limit U64`
(10000..=16000000000, precedence over manifest `effect.fuel_limit` and the
2,000,000,000 default) overrides the per-call fuel ceiling.

### Audio-reactive baked keyframes (M38)

`audio react <NODE> --source <ASSET_ID|FILE> --feature <FEATURE> --target <TARGET> --from <F> --to <F> [--smoothing 0..=1] [--threshold 0..=1] [--curve linear|ease-in|ease-out|exponential] [--frame-range START:END] [--key-step N] [--fps RATE] [--clip ID] [--replace] [--dry-run] [--project FILE] --session-id <ID> --json` (`audio.react`, session-required/mutating, schema `ninocut.audio.react/v1`, `schemas/audio-react.schema.json`):

```pwsh
ninocut audio react title --source tone --feature rms --target opacity --from 0.2 --to 1.0 --frame-range 0:90 --smoothing 0.7 --threshold 0.1 --curve ease-out --session-id <ID> --json
ninocut audio react box --source .\whoosh.wav --feature high --target scale-uniform --from 1 --to 1.2 --frame-range 10:40 --key-step 2 --dry-run --session-id <ID> --json
```

- **Baked, not live:** the command analyzes a session-contained audio source frame by frame and writes ordinary editable linear animation keyframes into a normal node animation clip/channel. Playback, rendering, inspection, `animation evaluate`, cache keys, and `project validate` use the existing animation runtime; there is no runtime audio modifier. Re-run the command after audio/range/parameter changes (use `--replace` or a new `--clip ID`). Competing channels on the same property path across clips follow ordinary clip merge order.
- **Source:** `--source` is either a project asset id (resolved relative to the project document, e.g. `tone`) or a session-contained audio/media file path (absolute, or relative to the working directory, checked with session containment). Decoding uses the existing native audio pipeline: WAV/RF64 PCM/float/extensible, AIFF/AIFC, CAF lpcm, MP3, FLAC, Ogg, HE-AAC ADTS/M4A/MP4, and audio streams from MP4/AVI/WebM/Matroska/MPEG-TS/FLV/ProRes MOV/DNx MOV/MXF. Float WAVs pass through the 32-bit extended PCM path (clamped to `-1..=1`, 32-bit quantization). Timeline mixing/automation is not applied: the raw source asset/file is analyzed. Missing files/assets are typed `not_found`; unsupported/non-audio sources, directories, and files over 2 GiB are typed `invalid_argument`; files outside the session folder fail `invalid_state`.
- **Frames and windows:** `--frame-range START:END` uses the repository end-exclusive convention: analyzed video frames are `START..END`; if omitted, the range is `0..ceil(audio_sample_frames * fps_numerator / (sample_rate * fps_denominator))` (at least 1). The frame rate is always the project frame rate; `--fps RATE` is optional and must equal the project frame rate (mismatch fails `invalid_argument`) so keyframe times stay in sync with playback. Channels are mixed to mono by arithmetic mean across all channels (`sum / channels`), finite-guarded. For each frame `f`, the analysis window is `[floor(f*sample_rate*den/num), floor((f+1)*sample_rate*den/num))` samples (at least 1), with samples beyond the audio end treated as zero. Short audio is zero-padded and adds a deterministic warning; audio shorter than the whole range does not fail. Bounds: frame count `<= 100000`, `END <= 100000000`, key count `<= 100001`; spectral features require FFT length `<= 65536` and `analyzed_frames * fft_len <= 536870912` (typed `invalid_argument` with limits context).
- **Features (pure Rust, deterministic):** `rms` = `sqrt(mean(x^2))` over the window (zero-padded denominator = window length); `peak` = `max(|x|)`. Spectral features use a Hann window `h[i]=0.5-0.5*cos(2*pi*i/(w-1))` (w>2; 1 for w<=2), zero-padded to fixed `fft_len = next_power_of_two(ceil(sample_rate*den/num)) >= 2`, radix-2 FFT, normalized magnitude `M[k]=|Y[k]|/sum(h)`. Bins are `k*sample_rate/fft_len` for `k=0..=fft_len/2`. `low` = `sqrt(sum M[k]^2)` for bins < 250 Hz (includes DC); `mid` = 250..2000 Hz; `high` = >= 2000 Hz up to Nyquist; `band:b` (`b=0..7`) = `sqrt(sum M[k]^2)` for bins in `[20*1000^(b/8), 20*1000^((b+1)/8))` Hz (edges 20, 47.43, 112.47, 266.70, 632.46, 1499.94, 3556.56, 8434.33, 20000 Hz; bins above Nyquist are absent). `onset` = half-wave rectified spectral flux `sum_{k=1..=fft_len/2} max(0, M_t[k]-M_{t-1}[k])`, with the previous spectrum zero for the first analyzed frame (a sound already present at the first frame counts as an onset; not beat/music semantic detection). These are simple fixed FFT/energy heuristics, not trained tempo/beat/key detection.
- **Normalization and response:** with `raw_max = max(raw)` over the analyzed range, `normalized = raw / raw_max` (clamped 0..=1) when `raw_max > 1e-9`; otherwise `silent: true` and all normalized values are 0 (warning emitted). Then one-pole smoothing `smoothed[0]=normalized[0]`, `smoothed[i]=smoothing*smoothed[i-1]+(1-smoothing)*normalized[i]` (`--smoothing` 0..=1; 0 none, 1 holds the first value); threshold gate `v<=threshold or threshold>=1 => 0`, else `(v-threshold)/(1-threshold)` (`--threshold` 0..=1); response curve `linear: g`, `ease-in: g^2`, `ease-out: 1-(1-g)^2`, `exponential: (exp(5g)-1)/(exp(5)-1)`; mapped scalar `value = from + curved*(to-from)`. Frames are processed in increasing order; no randomness or wall-clock data; output is deterministic.
- **Targets:** allowlist maps to existing animatable property paths and validates node support before any write:
  - `opacity` -> scalar channel `opacity` (mapped values clamp to `0..=1`; warning when endpoints lie outside 0..=1), all node kinds.
  - `rotation` | `rotation.x|y|z` -> vec3 channel `transform.rotation` in degrees, all node kinds. Whole-vector targets set all three components to the mapped value; component targets vary only that axis and keep the node's current static transform components for the other two axes (they do not read other animation channels).
  - `scale` | `scale-uniform` | `scale.x|y|z` | `scale-uniform.x|y|z` -> vec3 channel `transform.scale` (uniform sets x=y=z; component targets keep the node's static scale on other axes), all node kinds.
  - `position` | `position.x|y|z` -> vec3 channel `transform.position` (whole vector sets x=y=z; component targets keep the node's static position on other axes), all node kinds.
  - `style.font_size`, `style.letter_spacing` -> scalar channels `style.font_size` / `style.letter_spacing`, text nodes only; `font_size` endpoints must be finite within `0.01..=4096`.
  - `corner_radius` -> scalar channel `corner_radius`, rect/image nodes only; `stroke.width` -> scalar channel `stroke.width`, nodes with a stroke only.
  - `effect.<index>.<field>` -> `generic.scalar:effect.<index>.<field>` matching the renderer scalar effect channels: blur `radius`; shadow `blur`, `offset_x`, `offset_y`; glow `radius`, `intensity`; color_adjust `brightness`, `contrast`, `saturation`. The effect index must exist on the node and the field must match that effect type. Non-negative fields reject negative `--from`/`--to`; `offset_x`/`offset_y` accept any finite values.
  - `transform.` prefix aliases and `font_size`/`letter_spacing`/`corner-radius`/`stroke_width` spellings are accepted and reported canonically (`scale-uniform` canonicalizes to `scale`; `scale-uniform.x`/`.y`/`.z` canonicalize to `scale.x`/`.y`/`.z`).
- **Keyframes and clips:** the default `--clip` id is `audio-react`; `--clip ID` selects another clip id. If the clip is missing on the node it is created with `start = Time::from_frames(START, fps)` and `duration = Time::from_frames(END-START, fps)`; if it exists, its span is preserved and every baked key time (timeline time minus clip start) must fall inside `[start, start+duration]` or the command fails typed `invalid_argument` (extend with `animation clip update` or pick another `--clip`). Keys are placed at `START + k*key_step` frames while `< END`, plus a closing key at exactly frame `END` holding the last analyzed frame's value; every key uses linear easing (response shaping is baked into values, not segment easing). `key_step` must be >= 1. Default step 1. Keyframe times are exact rationals via `Time::from_frames(local_frame, fps)`.
- **Replace/preserve:** if the target clip already has a channel on the property path, the command fails typed `invalid_state` (with node/clip/path context) unless `--replace` is passed; `--replace` overwrites that channel's keyframes while preserving its existing modifiers (loop/ping-pong), all other channels in the clip, and all other clips on the node. Unrelated nodes, assets, timelines, and clips are untouched. `changed:false` (identical re-bake with `--replace`) performs no write and no watcher notification.
- **Atomic save and readback:** apply mode re-checks the project bytes, saves via `Project::save` (unique temp sibling + fsync + rename), reads the file back and verifies exact canonical bytes, and sends one session watcher notification; verification/notification failures roll back exact original bytes only when the file still matches the written bytes (external edits are preserved and reported). `--dry-run` performs full validation/analysis and returns planned keyframes/hashes without writing or notifying. Failures before save never write or notify. Output is `ninocut.audio.react/v1` with `schema`, `project`, `session`, `node`, `clip`, `target`, `path`, `value_kind`, `source` (`kind` asset|file, `value`, `asset`, `path`, `format`, `sample_rate`, `channels`, `sample_frames`, `duration_seconds`), `feature`, `feature_parameters` (formulas, `window_samples_max`, `fft_len`, cutoffs, `band_edges_hz`), `fps`, `frame_rate`, `frame_range`, `analysis_frame_count`, `key_step`, `feature_stats` (`raw_min/max/mean`, `normalized_min/max/mean`, `scale`, `silent`, `normalization`), `response` (parameters, formulas, `processed_min/max/mean`), `keyframes` (`count`, `stepped_count`, `first_frame`, `last_frame`, `key_step`, `easing`, `closing_frame`, `closing_semantics`, `preview_limit:5`, bounded `preview` first <=5 keyframes with `frame`/`local_time`/`value`, `last_keyframe`), `clip_start`, `clip_duration`, `created_clip`, `created_channel`, `replaced`, `dry_run`, `applied`, `changed`, `before`/`after` (`revision` = raw project SHA-256, `scene_hash`), `warnings`, and `limits`. Human output without `--json` prints one concise line; JSON mode emits exactly one `ninocut.cli/v1` envelope and empty stderr. Honest limits: baked static keyframes only (audio edits require re-bake), local session-contained audio source only (no live/real-time inputs or timeline mix), normalization is relative to the analyzed range maximum (a loud transient changes quiet-frame mapping), feature/band/onset formulas are simple deterministic heuristics not semantic music detection, and no particles/expressions/custom user functions are supported.

## Render commands

`render start [PROJECT] --output PATH` (PROJECT is an optional positional
path; when omitted the session's open project is used; `--output` defaults to
the project path with `.mp4` when omitted). Output must stay inside the
session folder. Output formats are chosen by extension and unsupported
combinations fail typed (never a silent format change):

| Extension | Frames | Codecs | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame | H.264 with AAC-LC (or PCM), HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` (HEVC/AV1 silent or AAC-LC/HE-AAC audio) | `--split` allowed (2-32); `--video-codec auto|hevc|av1`; `--audio WAV`, `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]`, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--audio-codec auto|aac|heaac`, `--audio-bitrate`, `--encoding-preset` |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio flags (`--audio`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--audio-bitrate`, `--target-lufs`); `--split N` is validated but fails typed frame-count error because one frame < N |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | Rejects ranges and audio flags (including `--audio-effect-plugin`); `--split N` fails typed frame-count error; JPEG quality is explicit `--video-quality 1..=100`, else `--encoding-preset` video quality, else resolved quality preset (`final` 85, `preview` 60, `draft` 40); reported in `encoding.video_quality` |
| `.webm` | range or single frame | VP9 (default) or AV1 (`--video-codec av1`) with optional Opus audio, or silent | `--split` allowed (2-32); `--video-codec auto|vp9|av1`; audio/audio-effect/normalize/mastering/encoding controls apply; resolved audio/codec mapping reported in `encoding` |
| `.mkv` | range or single frame | Matroska; H.264 (default), HEVC, AV1, or VP9 via `--video-codec h264|hevc|av1|vp9` with optional AAC-LC/HE-AAC v1/Opus/FLAC audio via `--audio-codec auto|aac|heaac|opus|flac`, or silent | `--split` allowed (2-32); `--audio WAV`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--audio-bitrate` (AAC-LC/HE-AAC or Opus mapping; rejected for FLAC), `--encoding-preset`; resolved audio/codec mapping reported in `encoding` |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit audio flags (`--audio`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--audio-bitrate`, `--target-lufs`); `--split` allowed (2-32); quantized palette/1-bit alpha; <=4096 frames |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; rejects audio/audio-effect/normalize/mastering/audio-bitrate/target-lufs; `--split N` fails typed frame-count error |
| `.mov` | range or single frame | ProRes 422 HQ MOV with optional PCM16 audio via `--audio WAV` and `--audio-codec auto|pcm`; silent when no audio source | `--split` allowed (2-32); `--audio WAV`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--target-lufs`; `--audio-codec` other than auto/pcm and `--audio-bitrate` rejected typed `invalid_argument`; PCM audio (CLI analysis path mono/stereo) 8000..=192000 Hz; no edit lists. Render `.mov` remains ProRes; DNx MOV is encoded with `codec dnx` and then decodes as a `.mov` asset |
| `.ogv` | range or single frame | Ogg Theora, silent | Rejects audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split` allowed (2-32); 8-bit 4:2:0 opaque |
| `.ivf` | range or single frame | VP8 IVF by default, AV1 with `--video-codec av1`, silent | `--video-codec auto|vp8|av1` (vp8 only for `.ivf`; av1 for `.ivf`/`.webm`/`.mp4`/`.mkv`; h264/hevc for `.mp4`/`.mkv`; vp9 for `.webm`/`.mkv`; other combinations typed `invalid_argument`); rejects audio flags; `--split` allowed (2-32) |
| `.hevc` | range or single frame | HEVC Main 8-bit 4:2:0 Annex-B, silent | Rejects audio flags; `--split` allowed (2-32) |

`--frame N` or `--frames START:END` (end-exclusive); `--fps RATE`; `--width`/
`--height` override dimensions. `--effect-plugin` v3 plugins whose manifest
declares `"output": {"formats": [...], "dimensions": "custom"}` may change
final output dimensions (bounds origin exposed as descriptor bounds; output
files contain the full output frame): single-frame `.png`/`.jpg`/`.jpeg`/`.webp`
encode at the plugin output dimensions; multi-frame formats apply the effect
sequentially over raw source-sized frames, keep prev/next inputs source-sized,
and require all final frames to share identical dimensions (varying plugin
sizes fail typed `invalid_state`). Real render summary `width`/`height`
reflect final output dimensions when they change; `--dry-run` reports
planned/source dimensions and validates plugin/params/preset/inputs,
audio-effect plugins, and enabled per-node plugin effects.

| Flag | Meaning |
| --- | --- |
| `--quality final|preview|draft` | Resolution/quality preset (default final) |
| `--video-quality 1..=100` | Override H.264 quality (native QP = 51 - floor(q*50/100); higher is better/larger; 85→QP 9, 60→21, 40→31, 100→1) and JPEG quality for `.jpg`/`.jpeg` output (used directly as JPEG quality; otherwise the resolved encoding default/preset applies, default 85) |
| `--audio-bitrate <KBPS>` | Override AAC bitrate; range 16..=192 kbps for AAC (`invalid_argument` outside range) |
| `--encoding-preset web|balanced|high` | Exact preset mapping: `web` = video quality 55 + AAC 96 kbps; `balanced` = 70 + 128 kbps; `high` = 85 + 168 kbps. Explicit `--video-quality`/`--audio-bitrate` override the corresponding preset value. |
| `--dry-run` | Validate session/project/range/format/effect plugin/params/preset/inputs, enabled node plugin effects, audio-effect plugin, audio-mastering plan/encoding/fonts and return the render plan with `dry_run: true`; reports planned/source `width`/`height` (custom effect dimensions are applied at render time) and additive `plugin_fuel` per-call budget estimates (`post_effect`, `audio_effect`, `node_effects`; unknown node/audio cases are null with `basis`/`certainty`); writes no media and creates no output directories; does not execute plugins |
| `--effect-fuel-limit U64` | Explicit bounded per-call plugin fuel ceiling override (10000..=16000000000) for effect plugins executed by the render (post effect, audio effect, node effects, and forwarded to `--split` capture workers); precedence CLI > manifest `effect.fuel_limit` > default 2,000,000,000; values below the 200,000,000 base also lower the base so the effective budget equals the limit; out-of-range values fail typed `invalid_argument` |
| `--strict-warnings` (alias `--fail-on-warning`) | Any warning fails typed with warnings; incomplete output is removed/never published |
| `--normalize-audio` | Deterministic linear LUFS-targeted scalar gain + peak ceiling before audio encode (MP4 AAC or WebM Opus; rejected for silent formats). Without `--mastering` this legacy path is unchanged. |
| `--mastering` | Enable dynamic mastering for MP4/MKV/WebM with audio: multiband compressor + optional target-LUFS gain + 4x true-peak look-ahead limiter; requires audio and is rejected for silent formats |
| `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]` | Apply an installed enabled v3 audio effect plugin (`effect.media = "audio"`) once in the parent to prepared render audio after file/timeline mixing and before normalize/mastering; MP4/MKV/WebM with audio only; silent formats/no audio/wrong-media/disabled/missing plugins fail typed; validated by `--dry-run`; params/preset require the plugin; split applies audio once in the parent |
| `--video-codec auto|vp8|av1|hevc|h264|vp9` | Video codec override for render; default `auto` per extension (`vp8` for `.ivf`, `vp9` for `.webm`, `h264` for `.mp4`/`.mkv`, per-format codec otherwise); `vp8` is valid only for `.ivf`, `av1` for `.ivf`/`.webm`/`.mp4`/`.mkv`, `hevc` and `h264` for `.mp4`/`.mkv`, `vp9` for `.webm`/`.mkv`; other combinations fail typed `invalid_argument` |
| `--target-lufs <LUFS>` | Target loudness for normalization/mastering (default -14; finite range -70..=-5); requires `--normalize-audio` or `--mastering` |
| `--backend auto|cpu|gpu` | `cpu` deterministic reference; `auto` tries GPU then CPU; GPU renders the full 2D feature set (including per-node plugin effects via bounded scratch readback/upload) and reports `gpu_cpu_fallback` only on explicit adapter/resource/validation failures |
| `--motion-blur` / `--no-motion-blur` | Enable/disable native temporal motion blur for this invocation (CLI > scene `motion_blur.enabled` > default false; the two flags conflict) |
| `--shutter-angle DEGREES` | Shutter openness override in finite degrees 0..=360 (default scene value 180; 0 bypasses blur; invalid values fail typed `invalid_argument`) |
| `--motion-blur-samples N` | Temporal subframe samples per output frame override 1..=32 (default scene value 8; 1 bypasses blur; invalid values fail typed `invalid_argument`) |
| `--audio WAV` | External PCM16 WAV soundtrack for MP4, MKV, or WebM; replaces timeline audio mixing (rejected for silent formats) |
| `--split N` (alias `--split-jobs`) | N parallel worker processes (2-32) for every render format; workers render raw source frames, parent merges in frame order, applies any `--effect-plugin` once in the parent, and encodes target; requires >=N frames; incompatible with `--clip` |
| `--clip ID` | Render one timeline clip (relative range); not with `--split` |
| `--effect-plugin ID [--effect-params JSON|HEX] [--effect-preset NAME] [--effect-input NAME=PATH]` | Effect plugin per frame; works with `--split` (applied once in parent after merging raw frames, custom output dimensions supported). v3 typed/animated params, presets, extra image/data inputs (image first frame RGBA8, data raw bytes <=16 MiB; declared prev/next frames auto-supplied from the render sequence at raw source dimensions); legacy v2 float params/hex. v3 manifests with `effect.output.dimensions = "custom"` may return custom output dimensions/bounds (host validates manifest/format/limits; single-frame PNG/JPEG/WebP encode at output dims; multi-frame GIF/WebM/MP4 require identical final frame dims, varying sizes fail typed `invalid_state`; real summary `width`/`height` reflect final dims, dry-run reports planned/source dims). Dry-run validates plugins and reports per-call `plugin_fuel` budget estimates (target dimensions -> `fuel_for_image`) without executing them; actual `fuel_used` may be lower. Official effect plugins (glow, deep glow, drop shadow, ~1,100-effect MainFX suite) are **not bundled**; install with `plugin install-official --json` |

**Effect plugin renders:** `--effect-plugin ID` applies an installed, enabled
effect plugin per frame (session-required; `--split N` works and applies the
effect once in the parent after merging raw frames). For v3 plugins
(`ninocut.plugin/v3`, ABI `ninocut.effect/v2`), `--effect-preset NAME` applies
a declared preset, typed `--effect-params JSON` values (including keyframe
animation objects such as
`{"intensity":{"keyframes":[{"frame":0,"value":0},{"frame":30,"value":1}],"interpolation":"ease"}}`)
override it, and repeatable `--effect-input NAME=PATH` supplies declared extra
inputs (image roles decode the first frame as RGBA8; `data` roles pass raw
bytes up to 16 MiB; declared `previous_frame`/`next_frame` inputs are
auto-supplied from the render sequence when omitted). Legacy v2 plugins keep
float parameters (`--effect-params '{"brightness":0.2}'`) and raw hex blobs.

Custom output dimensions: a v3 image plugin whose manifest declares
`"output": {"formats": [...], "dimensions": "custom"}` may use the DSL block
`output { format = rgba8; width = width * 2.0; height = height; offset_x = 0.0; offset_y = 0.0; }`
(expressions may use params, context, source dimensions, literals, math/noise;
width/height rounded positive integers, offsets rounded i32 bounds origin) and
return frames with its own width/height and bounds (`EffectOutput` exposes
descriptor width/height/bounds). The host validates requested dimensions and
format against the manifest and limits (max dimension 16384, 256 MiB output,
overflow); a `"same"` manifest rejects changed dimensions at runtime and the
SDK builder rejects custom output blocks under `"same"`. Single-frame
`.png`/`.jpg`/`.jpeg`/`.webp` encode with the output frame dimensions.
Multi-frame `.gif`/`.webm`/`.mp4` (and `.mov`/`.ogv`/`.ivf`/`.hevc`)
apply the effect sequentially over raw source-sized frames; prev/next inputs
stay raw source-sized frames while output frames may be custom-sized, and all
final frames must share identical dimensions (varying plugin output sizes fail
typed `invalid_state`). Encoding uses the final output dimensions. Output
files contain the full output frame; bounds origin is metadata only. Render
summary `width`/`height` report final output dimensions when changed;
`--dry-run` validates plugin/params/preset/inputs and reports planned/source
dimensions.
Official effect plugins (including glow, deep glow, drop shadow, and the rest of
the roughly 1,100-effect MainFX suite) are **not bundled** with NinoCut; install
them explicitly with `ninocut plugin install-official --json` (use
`--dry-run --json` to inspect counts and download size) or install one plugin
with `plugin marketplace-install NinoCut-MainFX --plugin ID`. The interactive
`install` prompt asks once on a TTY; `install --official-plugins` runs the
batch without prompting, `install --no-official-plugins` never prompts, and
JSON/non-interactive installs never prompt (they report an
`official_plugins_command` hint). Enabled installed v3 plugin skills are
written by `--get-skills` alongside the bundled skills.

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
For `.webm`, the resolved video/audio encoding mapping (VP9 by default or AV1
with `--video-codec av1`, with optional Opus audio) is reported in
`encoding` and is authoritative. For `.mkv`, `video_codec` is
`h264`/`hevc`/`av1`/`vp9`, `format`/`audio_codec` report the resolved
Matroska codecs, Opus bitrate-to-quality mapping is reported in `encoding`,
and FLAC is lossless (bitrate flag rejected).

**Render summary and dry-run**: every render summary includes
`format`, `video_codec`, and `audio_codec` plus the existing fields `output`,
`clip` (if set), `frames`, `width`, `height` (final output dimensions when a
v3 custom-output effect plugin changes them), `fps`, `backend`, `motion_blur`
(`{enabled, active, shutter_angle_degrees, samples, subframes_per_frame}`
effective settings after CLI > scene > default resolution), `warnings`,
split metadata (`split_jobs`, `split_chunks`, `split_workers`,
`split_devices` when split), `limiter`, `encoding`, and `audio` (when audio is
present). Tags follow the format: `mov`/`prores`, `ogv`/`theora`,
`ivf`/`vp8` or `ivf`/`av1`, `mp4`/`h264`|`hevc`|`av1`,
`mkv`/`h264`|`hevc`|`av1`|`vp9`, and
`hevc`/`hevc`. Silent formats have no audio
codec/audio block. When an audio effect plugin is applied, the `audio` block
includes additive `plugin` = `{plugin_id, frames, channels, sample_rate,
fuel_used}`. When mastering is enabled, the `audio` block includes a
`mastering` report (`lufs_before`, `lufs_after`, `peak_dbfs_before`,
`peak_dbfs_after`, `max_gain_reduction_db`, `average_gain_reduction_db`,
`limiter_max_reduction_db`, `target_reached`, `clipped_samples`, `config`).
`render start --dry-run` runs all validation (project/session/range/format/
effect plugin/params/preset/inputs, enabled node plugin effects, audio-mastering
plan/audio-effect plugin+params+input limits/encoding/fonts); on success it returns the planned/source
resolution (custom v3 effect output dimensions are applied at render time), fps,
frame count, output extension/codecs, encoding plan, audio plan (additive
`plugin` and optional `plugin_preset` when an audio effect plugin is
configured), font source, and a `warnings` array (empty for a valid plan) with
`dry_run: true`; invalid format/flag/audio/mastering combinations fail typed.
It writes no output file and does not create output directories. Use it to
catch unsupported format/flag combinations before a real render. JPEG/GIF/WebP
still/clip limits (single frame, palette quantization, 1-bit alpha) are listed
in [`docs/codecs.md`](codecs.md). `--dry-run` also validates motion blur flag
bounds and reports the effective `motion_blur` object (`enabled`, `active`,
`shutter_angle_degrees`, `samples`, `subframes_per_frame`) plus the existing
`warnings` array.

### Native motion blur (M38 v1)

Optional scene JSON settings (`ninocut.scene/v1`, embedded in projects and
checkpoints): `motion_blur: { enabled: bool, shutter_angle_degrees: 0..=360,
 samples: 1..=32 }` with defaults disabled / 180 / 8; the field (and per-node
`motion_blur: bool | null`) is omitted when unset so legacy scenes serialize
and hash byte-identically. Per-node `motion_blur: false` opts a node out of
subframes by holding that node's own sampled animation (transform, opacity,
effects, mask channels, generic channels, plugin params) at the frame-center
time; descendants and animated parents still move. `true` or omitted inherits
the effective global setting and never enables blur by itself. Scene setting
changes alter scene content hashes, so checkpoint snapshots and scene-keyed
caches cannot serve stale frames; CLI overrides are per-command and never
persisted into project/checkpoint files.

Blur is active only when `enabled`, `shutter_angle_degrees > 0`, and `samples
> 1`; inactive settings bypass subframe rendering and reproduce the existing
single-frame path byte-identically. For output frame `k`, rational frame rate
`num/den`, shutter angle `theta` (converted to exact rational microdegrees
`round(theta * 1,000,000) / 1,000,000`), and `N = samples`, subframe `i =
0..N` is evaluated at exact rational time `t_i = k*den/num + ((i+0.5)/N -
0.5) * (theta/360) * (den/num)` using integer arithmetic and reduced `Time`
values (no accumulating floating timeline error). Samples are symmetric
around the frame center and spread across the open shutter interval with
endpoints excluded; frame 0 may evaluate negative times and the last frame may
exceed the nominal timeline end (times are not clamped). For `N=1` the time is
exactly the frame center.

Each subframe re-evaluates scene and precomposition animations/transforms,
opacity, effects, masks, HTML, 3D, plugin effects, and image/3D time state
through the existing display-list pipeline, renders to a linear premultiplied
RGBA float frame (`RGBA16F` GPU working canvas read back for accumulation),
sets equal-weight box-filter weights in deterministic sample order, averages
linear premultiplied values, unpremultiplies, and sRGB-encodes the final RGBA8
frame. Stateful node plugin effects therefore run once per subframe in
`0..N` order. Timeline overlays and video-node source frames are sampled at
the integer output frame's playhead and held across subframes (v1 limit).

Limits and interactions: no per-pixel motion vectors, no isolated per-layer
pixel motion blur, no 2D shape/text warp or path morphing; cost is up to 32
full scene evaluations/renders per output frame, budgeted by `samples <= 32`.
`--split` forwards the motion blur override flags to capture workers, so
split output matches single-process output byte-identically. Frame cache keys
include effective active shutter bits and subframe count (inactive keys keep
the historical format). `render_dirty` cannot reuse a non-blurred previous
frame while motion blur is active; it performs a full blurred render and
reports `partial_render_fallback`. `render start --dry-run`, `capture`, and
`inspect` report effective `motion_blur` settings.

**Audio normalization vs mastering**: `--normalize-audio --target-lufs -14`
without `--mastering` remains deterministic linear scalar gain with a fixed
-1 dBFS peak ceiling (silent or shorter-than-one-analysis-block audio is
unchanged), applied to MP4/WebM audio and rejected for PNG/JPEG/WebP/GIF.
Adding `--mastering` switches to dynamic mastering using
`MasteringConfig` defaults (multiband compressor + target LUFS default -14 +
true-peak look-ahead limiter at -1 dBFS ceiling); `--target-lufs` alone is
rejected unless `--normalize-audio` or `--mastering` is also set. `--mastering`
requires audio to be present (timeline mix or `--audio WAV`). AAC can raise
decoded peaks by ~0.15 dB; leave headroom or use `--mastering`.

**File size expectations**: final-quality native H.264 is high-bitrate; a
1080p60 10-second final render can be ~100+ Mbit/s (roughly 125 MB or more,
a very large MP4). Reduce with `--quality preview|draft`, `--video-quality 50..70`,
`--encoding-preset web`, and `--audio-bitrate`. AAC encode/decode can raise
sample peaks by ~0.15 dB; leave headroom (default -1 dBFS ceiling helps).

**Warnings** (`warnings` array): entries carry `node` (or null), `code`, and
`message`. Missing assets, text warnings, audio analysis/clipping warnings,
approximated features, `gpu_cpu_fallback`, and unsupported features are
reported, not silent. Blank/whitespace-only warning entries are filtered, and
`--strict-warnings` exits non-zero with a typed error carrying warnings and
removes incomplete output created by the failed render. Render warning codes:

| Code | Trigger / behavior |
| --- | --- |
| `clip_approximated` | Axis-aligned approximation of a rotated clip: emitted for a precomposition instance with painted content whose world transform is rotated (isolation clip uses a conservative target-space AABB). Rotation is detected when `\|m12\| > 0.0001` or `\|m21\| > 0.0001`. Masks themselves (including rounded-rect image/group masks) transform with the full affine and are exact on CPU/GPU. Image nodes (all fits: `fill`, `cover`, `contain`, `none`, including non-zero native `corner_radii`) and video nodes clip in node-local rounded-rect/rect space on CPU/GPU, including rotated and scaled nodes/groups, and do not emit this warning; `fit: fill` avoids the fit clip for unrounded full-box images. Fails `--strict-warnings`. |
| `approximated_corner_radii` | Rect `corner_radii` are non-uniform when `max - min > 0.0001`; the renderer approximates all four corners with the minimum radius and warns. Uniform radii (within `0.0001`) do not warn. In project JSON, omitted `corner_radii` fields default to 0, which can make radii non-uniform; specify all four values or use the CLI's uniform `corner_radius`. Image `corner_radii` are always exact for all four corners and never emit this warning. Use a path for truly different corners. Fails `--strict-warnings`. |
| `unsupported_stroke_on_text` | Text node has `material.stroke` or `material.stroke_gradient`; the stroke is skipped deterministically on CPU and GPU. Fails `--strict-warnings`; build outlined lettering from path contours. |
| `audio_clipping` | Prepared audio has at least one interleaved sample with normalized `abs >= 1.0` (for PCM16 source samples divided by 32768 this means `-32768`; `+32767` is `0.99997`), or timeline mixing clamped pre-clamp samples (`clipped_samples > 0`). With `--audio WAV` and no processing it reports full-scale/clipped samples already present in the supplied source soundtrack, not clipping introduced by NinoCut; `--normalize-audio`/`--mastering` can lower peaks below full scale but cannot undo distortion already in the source. Distinguish source, mix, and processing with `audio analyze`/`timeline audio`, summary `audio.analysis` (final), `audio.analysis_before` (pre-normalize/mastering when present), and timeline `audio.clipped_samples`/`audio.pre_clamp_peak`. Fails `--strict-warnings`. |
| `missing_font`, `missing_glyph`, `text_truncated`, `text_error` | Text warnings: requested family missing/fallback, missing glyph in family, lines hidden by `max_lines` or box/canvas clipping, text layout/rasterization failure. |
| `missing_asset`, `missing_video_asset`, `missing_precomp`, `missing_3d_asset` | Referenced image/video/precomp/3D asset missing or not decoded; node content is not painted. |
| `effect_radius_clamped` | Blur, shadow blur, or glow radius is finite and > 128 target pixels; clamped to 128. |
| `unsupported_stroke` | Stroke on image/video/html/mesh3d/group skipped (strokes render only for rect, ellipse, path). |
| `unsupported_effect_on_group` | Native effects on group or materialized HTML-with-children not rendered; apply effects to leaf nodes. |
| `degenerate_shape`, `invalid_stroke`, `no_fill` | Zero/negative content size not drawn; non-finite/negative stroke width skipped; path/shape has no fill or stroke material. |
| `gpu_cpu_fallback` | GPU backend returned explicit `RenderError::Gpu` (adapter/data limit, >64 masks on one layer, texture/validation error); CPU reference rendered instead and `backend` reports `cpu`. |
| `partial_render_fallback` | `render_dirty` could not use region rendering (invalid/non-finite dirty rect, mismatched previous frame, unsupported region, or active motion blur which requires full-frame temporal accumulation) and rendered the full frame instead. |
| `gpu_3d_unavailable`, `gpu_3d_fallback`, `3d_render_error`, `3d_camera_error` | 3D GPU renderer unavailable/failed (CPU 3D used); 3D render failed or no usable camera; node not painted. |
| `invalid_index`, `degenerate_triangle`, `missing_uv_set`, `missing_normal_uv_set`, `missing_skin_attributes`, `incomplete_primitive_data`, `unsupported_primitive_mode`, `texture_unavailable`, `texture_decode_failed`, `invalid_material_value`, `unsupported_texture_uv_set`, `invalid_light`, `light_budget_exceeded` | 3D renderer diagnostics forwarded from CPU/GPU 3D: invalid indices, degenerate triangles, missing UV/skin attributes, incomplete primitives, skipped primitive modes, missing/undecodable textures, invalid material/light values, texture maps using a non-base UV set sampled with the base UV set, light budget exceeded. |
| `html_compile_error`, `html_empty_box`, `html_clip_approximated`, `html_overflow`, `html_blur_clamped`, `html_text_shadow_error`, `html_text_error`, `html_border`, `html_outline`, `html_box_shadow_inset`, `html_background_repeat_capped` | HTML/CSS subset warnings: compile failure, non-positive box, rotated overflow clipping approximation, overflow clipping to node box, clamped text/box shadow blur, text-shadow/text rasterization failure, `html_border` only for border approximations (dashed/dotted side exceeding 256 segments scales its period; dashed/dotted or differing per-side borders with `border-radius > 0` are clipped to the rounded outer rect; uniform solid rounded borders and zero-radius per-side/pattern borders are exact), `html_outline` only for outline approximations (dashed/dotted outline side exceeding 256 segments scales its period; dashed/dotted outlines with `border-radius > 0` are clipped to the rounded outer rect; solid rounded outlines and zero-radius outline patterns are exact), `html_box_shadow_inset` only for inset box-shadow rounded-corner approximation (uniform circular radius derived from the top-left border-radius; elliptical/non-uniform corners and exact inner corner curves are not modeled), `html_background_repeat_capped` when repeated gradient tiles exceed 256 per element (only the first 256 deterministic row-major tiles are painted; `space` and `round` tile counts are also clamped so a sub-pixel tile cannot explode the grid). |
| `html_unsupported_property`, `html_unsupported_value`, `html_unsupported_at_rule`, `html_unsupported_element`, `html_invalid_selector`, `html_invalid_declaration`, `html_invalid_value`, `html_undefined_custom_property`, `html_malformed_css`, `html_malformed_html`, `html_duplicate_id`, `html_sanitized_id`, `html_grid_placement_fallback`, `html_layout_fallback`, `html_complexity_limit` | HTML/CSS parser/layout diagnostics prefixed `html_` (message includes selector/source position where available). `html_complexity_limit` reports deterministic selector or `var()` complexity budgets (`html_` diag message names the budget; selectors are skipped/non-matching and declarations fall back). Text-decoration styles `dashed`/`dotted`/`double`/`wavy` and `from-font` emit `html_unsupported_value` and fall back; invalid/duplicate/negative values emit `html_invalid_value` and fall back; propagation beyond 16 active decorations per text run is capped with `html_layout_fallback`. |
| `html_materialized_text_shadow_unsupported`, `html_materialized_background_image_unsupported`, `html_materialized_box_shadow_unsupported`, `html_materialized_border_unsupported`, `html_materialized_outline_unsupported`, `html_materialized_word_spacing_unsupported`, `html_materialized_text_indent_unsupported`, `html_materialized_justify_unsupported`, `html_materialized_vertical_align_unsupported`, `html_materialized_text_overflow_unsupported` | Materialized HTML scene nodes cannot paint these properties (including outer and inset box-shadow); rounded per-side or dashed/dotted borders are skipped in materialization (uniform solid borders including uniform radius become a native stroke rect, zero-radius per-side/pattern borders become `border-<n>` fill rects); rounded dashed/dotted outlines are skipped in materialization (uniform solid outlines including uniform radius become a native stroke rect, zero-radius outline patterns become `outline-<n>` fill rects); non-zero CSS word-spacing is omitted from materialized text because native `SceneTextStyle` has no word-spacing field; non-zero CSS text-indent on the enclosing block container is baked into materialized text-line placement and wrapping geometry, but native `SceneTextStyle` has no text-indent field, so materialized text also emits `html_materialized_text_indent_unsupported`; justified lines keep baked fragment placement and expanded line boxes, but native `SceneTextStyle` has no per-line justification expansion, so lines with justified collapsed-space expansion also emit `html_materialized_justify_unsupported`; non-baseline CSS vertical-align is baked into materialized placement and expanded line boxes, but native scene nodes carry no vertical-align semantics, so any element with a non-baseline computed vertical-align also emits `html_materialized_vertical_align_unsupported`; single-line CSS text-overflow: ellipsis truncation is baked into materialized text nodes (kept prefix plus U+2026 with re-measured width), but native SceneTextStyle has no text-overflow field, so each truncated text run also emits `html_materialized_text_overflow_unsupported`. |
| `timeline_clip_without_asset`, `timeline_missing_asset`, `timeline_video_decode`, `timeline_invalid_clip_id` | Timeline clip skipped: no asset reference, asset missing from map, video decode failed, or clip id not usable as overlay node id. |
| `scene_video_probe`, `scene_video_source_time`, `scene_video_asset_conflict`, `scene_video_decode` | Scene video prepare warnings: asset probe failed/no video stream, invalid/non-finite/overflow source time, multiple scene nodes using the same video asset at different source frames (asset map holds one frame; last node wins), frame decode failed. |
| `timeline_audio_decode`, `timeline_audio_stream` | Timeline audio asset probe/decode failed or has no audio stream; clip skipped. |
| `timeline_audio_speed`, `timeline_audio_missing_asset`, `timeline_audio_format`, `timeline_audio_range` | Timeline audio mix skipped/partially used: speed != 1.0, missing asset reference/asset, not mono/stereo PCM16 whole frames or no samples, invalid/out-of-source-range start. |

**Split rendering**: `--split N` (alias `--split-jobs`) works for **all**
render formats: `2 <= N <= 32`, at least N frames in the requested range, and
no `--clip`. Workers honor preview/draft scaling and width/height, receive the
same motion blur override flags (`--motion-blur`/`--no-motion-blur`,
`--shutter-angle`, `--motion-blur-samples`) so each worker accumulates
subframes deterministically, render raw source frames, and the parent merges
frames in order and encodes the target
format (MP4/WebM/MKV/MOV including the audio plan/audio effect plugin applied
once, `.ogv`/`.ivf`/`.hevc` silent video, animated GIF, still
PNG/JPEG/WebP). `--effect-plugin` is applied once in the parent after merging
raw frames (prev/next neighbors come from the full raw source-sized sequence,
so custom output dimensions work with split renders; varying plugin frame
sizes still fail typed `invalid_state`). Enabled node plugin effects run in
each worker `capture` process over its chunk, so stateful node plugins start
from fresh zero state per chunk and are not shared across workers. Single-frame formats `.png`,
`.jpg`/`.jpeg`, and `.webp` render exactly one frame, so `--split N`
(N >= 2) fails with a typed frame-count/frame-range error rather than writing a
partial file. Strict warnings from plan/workers are aggregated; any warning
fails before output is published, and failures leave no partial output. Each
worker has its own memory, cache, and limiter; size N to available RAM/CPU.
`NINOCUT_GPU_DEVICES` (comma-separated names or indices) assigns GPU adapters
to workers. Split metadata (`split_jobs`, `split_chunks`, `split_workers`,
`split_devices`) is in the response.

**Backends**: CPU is the deterministic reference and handles the complete 2D
display list (gradients, paths, masks, track mattes, effects, blends, clips,
groups, text layering, HTML, timeline audio, and per-node WASM plugin effects).
The GPU backend uses wgpu over linear
`RGBA16F` working textures with a final sRGB conversion and supports
gradients, paths, masks, track mattes (alpha/luma/inverted via `fs_matte`),
blur/shadow/glow/color adjust effects (including nested masks/groups/effects),
non-normal blend modes, clips, groups, opacity, images, and per-node WASM
plugin effects without `gpu_cpu_fallback`; text
glyph rasterization is done on the CPU into an image layer that the GPU
composites. For node plugin effects, the GPU renderer reads back only the
current layer's bounded scratch region to the shared sRGB premultiplied RGBA8
host frame and uploads the same-region result back into the GPU effect chain
(native/plugin declaration order is preserved; `backend` stays `gpu` and no
`gpu_cpu_fallback` warning is emitted when an adapter is available). WASM
execution remains CPU-sandboxed inside the host call. Region rendering reads
back/uploads only the scratch region and is byte-identical to the full GPU
render crop on a fixed adapter. `gpu_cpu_fallback` is reported only when the
GPU backend returns an explicit GPU error for genuinely unsupported
inputs/limits (for example data textures exceeding adapter texture limits
such as very large gradient-stop/path-segment/mask tables, more than 64 masks
on one layer, target dimensions beyond the adapter limit, or device validation
failure). Missing host, wrong output dimensions, and host errors are typed
render errors (never silently skipped or retried on CPU). GPU output is
deterministic on a fixed adapter/driver but can differ from the CPU reference
by roughly 6–8 8-bit code values because of half-float intermediate storage,
shader math, and hardware sRGB conversion; CPU and GPU plugin inputs are
byte-identical through shared linear↔sRGB conversion helpers, and
native+plugin chains match the CPU reference within the existing GPU
tolerance (tests use up to 8 code values). Use `--backend cpu` for
byte-reference parity claims.

**3D GPU parity**: the optional headless wgpu 3D renderer supports PBR
textures (base color, metallic-roughness, normal, occlusion, emissive),
directional/point/spot lights, per-pixel depth testing, alpha modes
(opaque/mask/blend), double-sided/culling, skinning, node hierarchy, cameras
and near clipping, and reports the same warning set as the CPU rasterizer.
Visibility counters reflect ADR 0032 plus the shared deterministic clipping
classifier: one draw per triangle is wrapped in hardware occlusion queries
(sets split at 8192 queries into consecutive passes that load/store the same
color/depth attachments), so `triangles_rasterized` is the number of triangles
with a non-zero occlusion query result; `triangles_clipped` and
`triangles_culled` are computed deterministically with the same near/far
polygon clipping/projection classification as the CPU reference renderer, and
GPU `triangles_culled` additionally counts emitted triangles with a zero
per-triangle occlusion query (matching CPU backface/offscreen/depth/alpha
culling, including alpha-mask discards). `fragments_written` remains explicitly
unavailable (0) on the GPU path because WebGPU occlusion queries only guarantee
zero/non-zero visibility (WARP returns 1) and DX12/WARP does not expose
pipeline-statistics queries. Submitted primitives/instances/
triangles, light counts, degenerate triangles, and warnings are reported.
Parity tests allow 2 code values for opaque output and 3 for alpha-blended
output; GPU outputs are deterministic on a fixed adapter/driver. Windows CI
exercises WARP; Linux CI installs Mesa lavapipe software Vulkan
(`mesa-vulkan-drivers`, `libvulkan1`, `vulkan-tools`), verifies the adapter
with `vulkaninfo --summary`, sets `NINOCUT_REQUIRE_GPU=1` so missing
adapter/device creation fails loudly, and runs dedicated
`gpu_required_adapter_smoke` tests for the 2D and 3D renderers. Local runs
without an adapter still skip GPU runtime tests when the variable is unset;
both GPU renderers retry with `force_fallback_adapter: true` when no hardware
adapter exists (Mesa lavapipe/WARP). Genuine GPU resource errors fall back to
the CPU rasterizer with `gpu_3d_fallback`/`gpu_3d_unavailable` as documented
in the `3d-scenes` skill.

`render stop` and `render status` report/control render jobs (session
required).

## Codec commands (M24-M28)

Codec formats, encode/decode availability, limits, and render/asset support
are documented in [`docs/codecs.md`](codecs.md). `codec capabilities --json`
and `codec hardware --json` are global (no session, non-mutating). `codec
capabilities` returns the authoritative machine-readable formats (including
VP8/AV1 IVF, VP9/AV1 WebM (`vp9-webm`, `vp9-opus-webm`, `av1-webm`,
`av1-opus-webm`), Matroska (`matroska`: H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC),
AV1-in-MP4 (`av1-mp4`), Opus-in-MP4/M4A (`opus-mp4`), HEVC Annex-B, ProRes MOV, DNx MOV, MXF, APV (`apv`), raw MPEG-2 (`mpeg2-video`)/MPEG-1 (`mpeg1-video`) video decode-only, Ogg Theora, HE-AAC v1 ADTS/M4A/MP4, Ogg
Opus/Vorbis encode/decode, WebP lossy/animated, JPEG CMYK/L16, MP3 CBR/VBR,
extended FLAC including 32-bit), encode/decode availability, limits,
`render_outputs` (`png`, `mp4`, `webm`, `mkv`, `gif`, `webp`, `jpg`, `jpeg`, `mov`,
`ogv`, `ivf`, `hevc`), and a `hardware_acceleration` status block from the
deterministic pure-Rust `ninocut-codec::hardware` probe. `codec hardware`
reports the probe result: in current hosted CI (Linux; Windows runners without
a real hardware H.264/HEVC MFT) `available: false`, `supported: false`, a reason
(no usable hardware backend or hardware MFT enumerated; software codecs remain
deterministic), a `backends` array with each backend's `id`/`name`/`platform`/
`codecs`/`available`/`probe_detail`, `software_codecs`, and the compile-time
`HardwareBackend` extension point. On Windows the optional
`windows-media-foundation` backend enumerates hardware H.264 and HEVC
decoder/encoder MFTs only (`MFT_ENUM_FLAG_HARDWARE`, software MFTs excluded),
implements H.264/HEVC hardware decode/encode through bounded FFI/COM with safe
software fallback, and never fakes availability; Linux uses only the
unavailable placeholder, and AV1/VP9/audio hardware operations remain software.
Real hardware execution is not exercised on hosted CI. Optional H.264/HEVC
dispatch seams return `None` without an available backend (software fallback
byte-identical) and hardware failures fall back safely with observable
dispatch metadata. All other codec commands require an active
session and keep paths inside the session folder; outputs are written
atomically. `codec probe` is session-scoped and non-mutating.

```pwsh
ninocut codec capabilities --json
ninocut codec hardware --json
ninocut codec probe .\media.ogv --session-id <ID> --json
ninocut codec vp8 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.mp4 --fps 30 --quality 80 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec hevc .\frames .\out.hevc --fps 30 --quality 80 --session-id <ID> --json
ninocut codec prores .\frames .\out.mov --fps 30 --profile 422hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx.mov --fps 30 --profile hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx-audio.mov --fps 30 --profile 444 --audio .\sound.wav --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --fps 30 --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --fps 30 --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec theora .\frames .\out.ogv --fps 30 --quality 80 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.m4a --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.aac .\sound.wav --session-id <ID> --json
ninocut codec heaac .\sound.m4a .\sound.wav --session-id <ID> --json
ninocut codec h264 .\frames .\out.mp4 --audio .\sound.wav --audio-codec heaac --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.oga --codec flac --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound.wav --session-id <ID> --json
ninocut codec ogg .\sound-flac.ogg .\sound-flac.wav --session-id <ID> --json
ninocut codec ogg .\multi.ogg .\stream.wav --stream 1 --session-id <ID> --json
ninocut codec ogg .\multi.ogg .\serial.wav --serial 1234 --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound.mp3 --mode cbr --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec mp3 .\sound.mp3 .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.flac .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.m4a --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.mp4 --session-id <ID> --json
ninocut codec flac .\sound-flac.m4a .\sound.wav --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.m4a --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.mp4 --session-id <ID> --json
ninocut codec alac .\sound-alac.m4a .\sound.wav --session-id <ID> --json
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec jpeg .\frame.jpg .\frame.png --session-id <ID> --json
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec webp .\frame.png .\frame-lossy.webp --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\anim.webp --fps 30 --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\once.webp --fps 30 --once --session-id <ID> --json
ninocut codec webp .\frame.webp .\frame.png --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json
ninocut codec convert .\frame.png .\frame.jpg --quality 90 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.oga --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.m4a --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec convert .\sound-flac.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.m4a --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\sound-alac.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.gif .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.webp .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ivf .\frames-out --session-id <ID> --json
ninocut codec frames .\out.hevc .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mov .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ogv .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mxf .\decoded-mxf --audio .\out-mxf.wav --session-id <ID> --json
ninocut codec frames .\out.apv .\decoded-apv --session-id <ID> --json
ninocut codec frames .\clip.mp4 .\frames-out --audio .\audio.wav --session-id <ID> --json
```

- `codec probe` reports `format`: `png`, `png-sequence`, `gif`, `webp`,
  `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `dpx`, `cineon`, `emf`, `wmf`, `xwd`, `sunraster`, `sgi`, `tiff`, `exr`, `hdr`, `icns`, `avif`, `heif`, `qoi`, `jxl`, `jpeg2000`, `netpbm`, `psd`, `wav`, `aiff`,
  `aifc`, `caf`, `avi`, `mp4`, `mpegts`, `flv`, `mp3`, `flac`, `aac-adts`, `ogg`,
  `ogg-theora`, `webm`, `matroska`, `ivf-vp8`, `ivf-av1`, `hevc`, `prores`, `dnx`, `mxf`, `apv`, `mpeg2video`, `mpeg1video`, or
  `unknown`, and adds an additive
  `info` object from
  `MediaInfo` (container; width/height; frame rate/count; `duration_ms`;
  `has_video`/`has_audio`; audio sample rate/channels/sample frames/duration;
  additive PNG `image_bits_per_channel` (IHDR bit depth 1/2/4/8/16) and
  `image_color_type` (`grayscale`/`rgb`/`indexed`/`grayscale_alpha`/`rgba`);
  additive `audio_bits_per_sample` (FLAC-in-MP4/M4A STREAMINFO bit depth or ALAC-in-MP4/M4A `bitDepth`);
  additive Ogg `stream_count`; optional `video_codec`/`audio_codec` labels;
  DDS adds additive `video_bits_per_pixel`, `video_pixel_format` (for
  example `32`/`A8R8G8B8`, `4`/`DXT1`, `ATI1`, `BC4U`, `BC4_UNORM`,
  `BC6H_UF16`, or `BC7_UNORM_SRGB`), and `image_compression` (`raw`, `bc1`..`bc5`,
  `bc6h`, or `bc7`); KTX2 adds additive `image_vk_format`,
  `image_type_size`, `image_mip_levels` (`max(1, levelCount)`),
  `video_bits_per_pixel`, `video_pixel_format` (for example
  `R8G8B8A8_UNORM`, `BC1_RGB_UNORM`, `BC6H_UFLOAT`, `BC7_SRGB`, or
  `ETC2_R8G8B8_UNORM`), and
  `image_compression` (`raw`, `bc1`, `bc3`, `bc4`, `bc5`, `bc6h`, `bc7`, `etc2`,
  or `etc2a`) (or
  format/container label `ktx2`); QOI, JPEG XL, JPEG 2000, Netpbm,
  PSD, PCX, PICT, Sun Raster, SGI RGB, XWD, DPX, Cineon, EMF, and WMF add `image_channels` (QOI 3|4; JPEG XL color + Black + alpha; JPEG 2000 component count; Netpbm source component count;
  PSD header channel count; PCX 1 indexed/3 rgb/4 rgba; PICT 1 grayscale-indexed/3 rgb/4 rgba; Sun Raster 1 for 1/8-bit, 3 for 24-bit, 4 for 32-bit; SGI RGB 1/2/3/4; XWD 3 rgb/1 indexed-grayscale; DPX 1 Luma/3 RGB/4 RGBA-ABGR; Cineon 3 RGB; EMF/WMF 4 RGBA), QOI adds `image_colorspace` (`srgb`|`linear`;
  null for other formats), JPEG XL adds `image_bits_per_channel` (header bits
  per sample)/`image_color_type` (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/
  `cmyk`/`cmyk_alpha`)/`image_colorspace` (`rgb`/`gray`/`xyb`/`unknown`/`cmyk`)
  and reports `frame_count: 1` for still inputs (omitted when animated), JPEG 2000 adds `image_bits_per_channel` (SIZ precision)/`image_color_type` (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`indexed`/`yuv`/`yuva`)/`image_colorspace` (`rgb`/`gray`/`ycbcr`/`unspecified`) and reports `frame_count: 1`, PSD adds `image_color_mode` (`rgb`/`grayscale`/
  `cmyk`) and `image_compression` (`raw`/`rle`, null for other formats),
  with Netpbm `image_color_type` (`blackandwhite`/`grayscale`/`rgb`/
  `blackandwhite_alpha`/`grayscale_alpha`/`rgba`), PSD `image_color_type`
  (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/`cmyk_alpha`), XBM
  `image_bits_per_channel: 1`/`image_color_type: blackandwhite_alpha`/`image_channels: 1`,
  XPM `image_bits_per_channel: 8`/`image_color_type: rgba`/`image_channels: 4`,
  PCX `image_bits_per_channel` 1/2/4/8/`image_color_type` indexed/rgb/rgba/`image_channels` 1/3/4/`image_compression` raw/rle, PICT `image_bits_per_channel` pixelSize/component size or 1/`image_color_type` rgb/rgba/indexed/grayscale/`image_channels` 1/3/4/`image_compression` raw/packbits, Sun Raster `image_bits_per_channel` 1/8/`image_color_type` blackandwhite/grayscale/indexed/rgb/rgba/`image_channels` 1/3/4/`image_compression` raw/rle/`video_bits_per_pixel` 1/8/24/32, SGI RGB `image_bits_per_channel` 8/`image_color_type` grayscale/grayscale_alpha/rgb/rgba/`image_channels` 1/2/3/4/`image_compression` raw/rle/`video_bits_per_pixel` 8/16/24/32, XWD `image_bits_per_channel` max-mask-width/index-bits/1/8/16/`image_color_type` rgb/indexed/grayscale/blackandwhite/`image_channels` 3/1/`image_compression` raw/`video_bits_per_pixel`, DPX `image_bits_per_channel` 8/10/16/`image_color_type` grayscale/rgb/rgba/`image_channels` 1/3/4/`image_compression` raw/`video_bits_per_pixel` bit_size*channels, Cineon `image_bits_per_channel` 10/`image_color_type` rgb/`image_channels` 3/`image_compression` raw/`video_bits_per_pixel` 30, EMF/WMF `image_bits_per_channel` 8/`image_color_type` rgba/`image_channels` 4/`image_compression` metafile/`video_bits_per_pixel` 32 (WMF probe falls back to format `wmf` with no `info` for unsupported records), and
  `frame_count: 1` (`cur` reports container/format/video_codec `cur` and selected
  dimensions; entry hotspots are validated but not exposed in probe);
  fields absent or null when not derivable). It keeps the existing `path` and
  `format` fields. MPEG-TS (`.ts`) reports format/container `mpegts` with
  `video_codec` `h264`/`hevc` (dimensions, fps, frame count derived from the
  Annex-B probe) and optional `audio_codec` `aac` (ADTS fields). FLV (`.flv`)
  reports format/container `flv` with `video_codec` `h264`, dimensions/fps/
  frame count/duration from the AVC/H.264 stream, and optional `audio_codec`
  `aac` with `audio_profile` `aac_lc`/`heaac_v1`, output sample rate and
  channels from the AudioSpecificConfig. HEVC
  `hvc1`/`hev1` MP4 probes report non-null `info` (`video_codec: hevc`,
  dimensions, fps, frame count, codecs); AAC `mp4a` probes add
  `audio_profile` (`aac_lc`/`heaac_v1`/`heaac_v2`, the last classified from
  an AOT 29/PS ASC even though HE-AAC v2/PS decode is unsupported). FLAC-in-MP4/M4A
  (`fLaC` sample entry + `dfLa` STREAMINFO) probes report container `mp4`,
  `audio_codec: flac`, native STREAMINFO sample rate/channels, `audio_bits_per_sample`,
  and `audio_sample_frames`/durations. ALAC-in-MP4/M4A (`alac` sample entry
  + `alac` magic cookie) probes report container `mp4`, `audio_codec: alac`,
  cookie sample rate/channels, `audio_bits_per_sample`, and
  `audio_sample_frames`/durations. Opus-in-MP4/M4A (`Opus` sample entry
  + version-0 `dOps`) probes report container `mp4`, `audio_codec: opus`,
  `audio_sample_rate: 48000`, `audio_channels`, no `audio_bits_per_sample`,
  and `audio_sample_frames`/durations after subtracting dOps pre-skip from
  the stored media duration. AV1 WebM (`V_AV1` + `av1C`
  CodecPrivate) reports format `webm` with `video_codec: av1`, dimensions,
  fps, frame count, duration, and optional `audio_codec: opus`; VP9 WebM
  reports `video_codec: vp9`. Matroska (`.mkv`) reports format `matroska`,
  container `matroska`, `video_codec` `h264`/`hevc`/`av1`/`vp9`, dimensions,
  fps, frame count, duration, and optional `audio_codec`
  `aac`/`heaac`/`opus`/`flac` with `audio_profile` (`aac_lc`/`heaac_v1`),
  sample rate/channels, FLAC `audio_bits_per_sample`, and audio sample
  frames/duration. AV1-in-MP4
  (`av01`/`av1C`/`colr` nclx) reports format/container `mp4` with
  `video_codec: av1`, dimensions, fps, frame count, duration, and optional
  `audio_codec: pcm|aac`/`audio_profile`. `info` is
  null only for `png-sequence` or when media probing cannot derive a
  `MediaInfo` (malformed container or unsupported sample entry/audio metadata).
  Raw APV (`.apv`) reports format/container `apv`, `video_codec: apv`,
  width/height, `frame_rate: null`, `duration_ms: null`, `frame_count` =
  Access Unit count, `has_video: true`, `has_audio: false`; a single direct
  `aPv1` Access Unit reports `frame_count: 1`. Malformed/truncated/unsupported
  APV falls back to `format: "apv"` with `info: null` in `codec probe`, while
  `codec frames` returns the typed decode/unsupported error. Raw MPEG-2/MPEG-1
  video detection is start-code based, not extension based: a leading valid
  sequence header followed by a sequence extension reports format/container
  `mpeg2video` (`video_codec: mpeg2video`), otherwise `mpeg1video`
  (`video_codec: mpeg1video`), with width/height, reduced rational
  `frame_rate: [num, den]`, `frame_count` = coded access unit count,
  `duration_ms`, `has_video: true`, `has_audio: false`. Malformed/truncated/
  unsupported MPEG video falls back to the content-detected format label with
  `info: null` in `codec probe`, while `codec frames` returns the typed error.
- `codec mkv <png-dir> <output.mkv> [--fps RATE default 30] [--quality 1..=100 default 80]
  --video-codec h264|hevc|av1|vp9 [--audio WAV --audio-codec aac|heaac|opus|flac
  --audio-bitrate KBPS --audio-quality 1..=100]` encodes deterministic
  Matroska (`DocType matroska`, video codec `h264` default) with optional
  audio (AAC-LC default; --audio-bitrate 16..=192 for aac, 8..=192 for heaac
  default 96, rejected for opus/flac; --audio-quality 1..=100 for opus default
  80 or AAC-LC when no bitrate, ignored for heaac/flac). Payload reports
  container `matroska`, `codec`/`video_codec`, frame dimensions/fps,
  `audio`/`audio_codec`, `audio_profile` (`aac_lc`/`heaac_v1`), optional
  bitrate/quality, and bytes.
- `codec vp8 <png-dir> <output.ivf> [--fps RATE default 30] [--quality 1..=100 default 80]`,
  `codec av1 <png-dir> <output.ivf|output.webm|output.mp4|output.mkv> [--fps RATE] [--quality]
  [--audio WAV --audio-codec aac|heaac|pcm|opus|flac --audio-bitrate KBPS]`
  (silent AV1 IVF or silent AV1 WebM, AV1-in-MP4 `av01`/`av1C`/`colr` with
  optional PCM16/AAC-LC/HE-AAC v1 audio, or AV1-in-Matroska `.mkv` with
  optional AAC-LC/HE-AAC v1/PCM/Opus/FLAC; .ivf/.webm reject audio flags; use
  `codec webm --video-codec av1` for optional WAV/Opus WebM audio),
  `codec hevc <png-dir> <output.hevc|output.mp4|output.mkv|output.ts> [--fps RATE] [--quality]
  [--audio WAV --audio-codec aac|heaac|pcm|opus|flac --audio-bitrate KBPS]`,
  `codec h264 <png-dir> <output.mp4|output.h264|output.ts|output.flv|output.mkv> [--fps RATE] [--quality]
  [--audio WAV --audio-codec aac|heaac|pcm|opus|flac --audio-bitrate KBPS]`,
  `codec theora <png-dir> <output.ogv> [--fps RATE] [--quality]` encode PNG
  sequences to native VP8/AV1 IVF, AV1-in-MP4, HEVC Annex-B or
  `hvc1`/`hvcC` HEVC MP4 (with optional PCM16/AAC-LC/HE-AAC v1 audio), or
  Ogg Theora; all are 8-bit 4:2:0 opaque (alpha ignored), deterministic, with
  bounded stream limits. Audio flags are valid for `codec av1` `.mp4`/`.mkv`,
  `codec hevc` `.mp4`/`.mkv`/`.ts`, and `codec h264` `.mp4`/`.mkv`/`.ts`/`.flv`
  targets; `.ivf`/`.webm`/`.hevc` are silent, `.ts` accepts aac/heaac ADTS
  only (pcm rejected), `.flv` accepts aac/heaac raw AAC-LC/HE-AAC v1 audio
  only (pcm rejected; deterministic onMetaData metadata), and `.mkv` accepts
  aac/heaac/opus/flac audio (pcm rejected; opus/flac are `.mkv` only).
- `codec prores <png-dir> <output.mov> [--fps RATE default 30] [--profile proxy|lt|standard|422|422hq|4444|4444xq default 422hq] [--audio WAV] [--audio-codec pcm]`
  encodes a QuickTime ProRes MOV with one video track and, when `--audio` is
  supplied, one PCM16 little-endian `soun` audio track (`sowt` v0 up to
  65535 Hz or `lpcm` v2 up to 192000 Hz; 1-8 channels 8000..=192000 Hz, no
  edit lists); profiles map ProRes Proxy/LT/422/422HQ/4444/4444XQ and 4444
  profiles preserve alpha (422 profiles opaque). `--audio-codec` accepts only
  pcm/auto (other codecs and `--audio-bitrate` rejected typed
  `invalid_argument`); omit `--audio` for the unchanged silent MOV.
- `codec dnx <png-dir> <output.mov> [--fps RATE default 30] [--profile lb|sq|hq|hqx|444 default hq] [--audio WAV] [--audio-codec pcm]`
  encodes a QuickTime DNx MOV with one `AVdn` DNxHD/DNxHR video track
  (4:2:2 profiles `lb`/`sq`/`hq` 8-bit and `hqx` 10-bit require even width;
  `444` 10-bit 4:4:4 accepts any width; alpha ignored opaque) and, when
  `--audio` is supplied, one PCM16 little-endian `soun` audio track (`sowt`
  v0 up to 65535 Hz or `lpcm` v2 up to 192000 Hz; 1-8 channels
  8000..=192000 Hz; no edit lists). `--audio-codec` accepts only pcm/auto
  (other codecs and `--audio-bitrate` rejected typed `invalid_argument`);
  output must end in `.mov` and invalid profiles/raster return typed errors.
  Encoding rejects rasters over 16384 px per side, odd widths for 4:2:2,
  >100000 frames or >1 GiB output; decode accepts `AVdn`/`AVdh` CIDs
  1235..=1260 (DNxHD) and 1270..=1274 (DNxHR).
- `codec mxf <png-dir> <output.mxf> [--fps RATE default 30] [--profile lb|sq|hq|hqx|444 default hq] [--audio WAV] [--audio-codec pcm] [--op1a|--op-atom]`
  encodes SMPTE ST 377-1 MXF with one VC-3 DNxHD/DNxHR picture track
  (4:2:2 profiles require even width; `444` accepts any width; alpha dropped
  opaque). OP1a (default/`--op1a`) is frame-wrapped with optional Broadcast
  Wave PCM16 audio (1-8 channels 8000..=192000 Hz, <=64,000,000 sample
  frames/<=256 MiB PCM, padded/truncated to picture duration); `--op-atom`
  writes single-essence clip-wrapped VC-3 picture only and rejects audio
  flags typed `invalid_argument`; `--op1a`/`--op-atom` conflict. Output must
  end in `.mxf`; `--audio-codec` accepts only pcm/auto; `--audio-bitrate`
  rejected typed. Payload adds `pattern` (`op1a`|`op-atom`) alongside
  `profile`, frame dimensions/count/fps, `codec: "mxf"`, and audio metadata.
  Encoding is deterministic with content-derived package IDs/timecode and
  zeroed modification timestamp; decode accepts OP1a frame-wrapped and
  OP-Atom clip-wrapped VC-3 CIDs 1235..=1260/1270..=1274 and PCM wave/AES3
  ST 331 sound (unsupported picture/sound essence typed `not_implemented`).
- `codec apv <png-dir> <output.apv> [--profile 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 default 422-10] [--qp 0..=63|0..=75]`
  encodes a raw RFC 9924 APV `.apv` bitstream (output extension must be
  `.apv`) as deterministic 32-bit big-endian `au_size`-prefixed Access Units
  via pure-Rust `filmcraft-apv` 0.9.0 `encode_raw_au` (single-threaded,
  BT.709 limited-range). Profile aliases ignore case/spaces/punctuation and
  accept `APV <name>`, `p<name>`, and numeric `profile_idc`
  (33/44/55/66/77/88/99); 4:2:2 profiles require even width (odd width typed
  `not_implemented`), `444`/`4444`/`400` accept any width, 4444 profiles
  carry straight alpha, and other profiles drop alpha opaque. `--qp` must be
  0..=63 for 10-bit or 0..=75 for 12-bit profiles (otherwise typed
  `invalid_argument`). `--fps` is rejected typed `invalid_argument` (raw APV
  has no frame-rate metadata), and `--audio`/`--audio-codec`/
  `--audio-bitrate` are rejected typed `invalid_argument` (video-only).
  Payload reports `input`, `output`, `frames`, `width`, `height`,
  `codec: "apv"`, `profile` (short name), `bytes`, and `qp` when supplied.
  Decode accepts `au_size`-prefixed sequences or one direct `aPv1` Access
  Unit with bounded PBU/AU/profile validation and strict trailing-data
  rejection; malformed/truncated/trailing typed `decode` ->
  `invalid_argument`, unsupported profile/chroma/depth/dimensions/limits
  typed `unsupported` -> `not_implemented`. Because raw APV carries no frame
  rate metadata, scene and timeline video sampling falls back to the render
  frame rate.
- Raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) is decode-only v1 via
  pure-Rust `filmcraft-mpeg2v` 0.9.0 (`default-features = false`, deterministic
  single-threaded) with no encode command and no container muxing: `codec
  probe`, `codec frames` (deterministic numbered PNGs in display order), engine/
  timeline video assets, and `inspect --reference` decode raw elementary
  streams; `codec frames --audio`, `codec convert`, and `audio analyze` reject
  them typed `invalid_argument` as video-only. Decoding supports 4:2:0 and
  4:2:2 chroma, progressive/interlaced frame and field pictures (opposite-
  parity field pairs woven into one frame), B-frame display order,
  `repeat_first_field` parsed without frame duplication, quantiser matrices,
  odd-dimension cropping, and rational frame rates; output is opaque straight
  RGBA8 via limited-range integer BT.601/BT.709 conversion with nearest-
  neighbour chroma upsampling (MPEG-1 always BT.601; MPEG-2
  `matrix_coefficients` 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at >=720
  lines and BT.601 below). Limits: input <=1 GiB, side <=16,384, pixels/frame
  <=64 Mi, frames <=100,000, decoded RGBA <=8 GiB; 4:4:4 chroma and limit
  violations return typed `unsupported` -> `not_implemented`, malformed/
  truncated/corrupt streams return typed `decode` -> `invalid_argument`.
  Raw MPEG video is not a render output extension.
- `codec heaac <input> <output> [--bitrate KBPS default 96, range 8..=192]`
  encodes WAV to HE-AAC v1 ADTS `.aac` or M4A `.m4a` (mono/stereo; payload
  includes `profile: "heaac_v1"`, M4A adds `container: "m4a"`);
  `.aac`/`.m4a`/`.mp4` -> `.wav` decodes HE-AAC v1 to PCM16 at the SBR output
  rate/channels (MP4 `mp4a` also accepts AAC-LC). `codec h264 --audio heaac
  --audio-bitrate` muxes H.264+HE-AAC and render `.mp4 --audio-codec
  auto|aac|heaac` selects it; HE-AAC bitrate is 8..=192, AAC-LC 16..=192;
  M4A/MP4 have no gapless edit-list trim and HE-AAC v2/PS encode/decode is
  unsupported (probe reports `audio_profile: heaac_v2` from the ASC without
  implementing PS decode). HE-AAC v1 scope is AAC-LC core + SBR, mono/stereo,
  in ADTS/M4A/MP4.
- `codec ogg <input> <output> [--quality 1..=100 default 80] [--codec opus|vorbis|flac default opus] [--stream INDEX] [--serial U32]`:
  WAV -> Ogg Opus (`.ogg`/`.opus`), Ogg Vorbis (`--codec vorbis`, `.ogg`), or
  Ogg FLAC mapping version 1.0 (`--codec flac`, `.ogg`/`.oga`; WAV PCM
  preserved 8/16/24/32-bit, 1-8 channels, 8-192 kHz), or Ogg
  Opus/Vorbis/FLAC -> WAV. Opus encode requires 48 kHz 1-8 channel PCM16
  (mapping family 0/1; quality maps mono 24-96, stereo 32-160 kbps); Vorbis
  encode supports mono/stereo 8-192 kHz and quality 0..=100 (CLI 1..=100);
  `--quality` is ignored for lossless FLAC (range still validated). Decode
  auto-detects Opus/Vorbis/FLAC and supports Opus mapping family 0/1 1-8
  channels, Vorbis 1-8 channels (gapless), and FLAC 8/16/24/32-bit 1-8
  channels 8-192 kHz (WAV output preserves FLAC PCM bit depth and payload adds
  `bits_per_sample`). Multiplexed/chained Ogg CLI WAV decode selects the first
  logical stream in BOS order by default, or the 0-based N-th BOS stream with
  `--stream INDEX`, or a stream by `--serial U32`; the two flags are mutually
  exclusive, encode paths reject them typed `invalid_argument`, out-of-range
  selections fail `not_found`, and payload reports `stream_count`. Unknown
  Ogg codecs fail typed `unsupported`.
- `codec mp3 <input> <output> [--mode cbr|vbr default cbr] [--bitrate KBPS 32..=320 default 192 (CBR)] [--quality 0..=9 default 4 (VBR, 0 best / 9 smallest)]`:
  WAV -> MP3 or MP3 -> WAV. CBR snaps the requested bitrate to a legal MPEG
  bitrate; VBR uses LAME quality. Explicit `--bitrate` with `--mode vbr` or
  explicit `--quality` with `--mode cbr` fails typed `invalid_argument`
  (as do out-of-range values). Decode trims LAME delay/padding for CBR and VBR
  (exact round-trip for NinoCut output); streams without a valid LAME tag are
  returned untrimmed.
- `codec flac <input.wav> <output.flac|output.m4a|output.mp4>` /
  `.flac|.m4a|.mp4 -> .wav`: supports PCM WAV 8/16/24/32-bit, 1-8 channels,
  8000..=192000 Hz via the extended FLAC APIs and preserves bit depth,
  channels, and sample rate; `.m4a`/`.mp4` write deterministic FLAC-in-MP4/M4A
  (`fLaC` sample entry, mandatory version-0 `dfLa` STREAMINFO metadata block,
  one FLAC frame per MP4 sample, audio-only mux, no video track) and decoding
  `.m4a`/`.mp4` accepts the first `fLaC` track and writes extended PCM WAV
  (legacy PCM16 mono/stereo 8-96 kHz `.flac` path remains). WAV input also
  accepts IEEE float32/64 (converted to 32-bit PCM), WAVE_FORMAT_EXTENSIBLE,
  and RF64/ds64.
- `codec alac <input.wav> <output.m4a|output.mp4>` /
  `.m4a|.mp4 -> .wav`: supports PCM WAV 16/24-bit, mono/stereo,
  8000..=192000 Hz via the extended ALAC APIs and preserves bit depth,
  channels, and sample rate in WAV output; `.m4a`/`.mp4` write deterministic
  ALAC-in-MP4/M4A (`alac` sample entry carrying one version-0 flags-0 `alac`
  magic-cookie FullBox wrapping the 24-byte ALACSpecificConfig, one ALAC
  frame per MP4 sample, audio-only mux, no video track) and `.m4a`/`.mp4`
  decoding writes extended PCM WAV preserving ALAC bit depth. WAV input also
  accepts IEEE float32/64 (converted to 32-bit PCM), WAVE_FORMAT_EXTENSIBLE,
  and RF64/ds64; other ALAC profiles/PCM bit depths fail typed `unsupported`
  (`not_implemented`), malformed input fails `decode` (`invalid_argument`),
  and invalid extension pairs fail `invalid_argument`.
- `codec webp <input> <output> [--fps RATE default 30] [--quality 1..=100 default 80] [--lossy] [--once]`:
  single PNG -> lossless WebP by default or lossy with `--lossy`; PNG
  sequence directory -> animated WebP with `--fps`, optional `--lossy`, and
  default infinite loop (`--once` plays once, loop count 1); `.webp -> .png`
  decodes the still/first frame. `codec frames` decodes all animated WebP
  frames to a PNG sequence. Lossless output is exact; `--quality` applies to
  lossy output (default 80).
- `codec convert <input> <output> [--quality 1..=100] [--bitrate KBPS] [--codec opus|vorbis|flac|alac] [--bit-depth 8|16] [--hotspot x,y]`
  performs one session-scoped atomic conversion with target format chosen by
  output extension. Images: inputs PNG/JPEG/WebP/GIF (first frame)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (.pict/.pct)/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/
  OpenEXR/Radiance HDR (.hdr/.pic)/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (.jxl, decode-only; not a target)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`, `.jph` source only; frame 0 straight-alpha RGBA8)/Netpbm (P1-P7 magic)/PSD (flattened composite), targets PNG/JPEG/WebP/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode 512-padded/`PICT`-prefixed/trimmed v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct, regions, clipping/crop/scaling; unsupported opcodes/layouts typed)/Sun Raster (.ras/.sun)/SGI RGB (`.sgi`/`.rgb` targets only, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top dropping alpha; decode accepts 1..=4 channels/RLE; `.bw`/`.rgba` targets rejected)/XWD (`.xwd`, deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 with standard masks, window name NinoCut, dropping alpha; decode ZPixmap 1/8/16/24/32 masks/indexed/grayscale, XYBitmap, and XYPixmap with Xlib XY packing; DirectColor/unsupported variants typed)/DPX (`.dpx`, deterministic big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048 dropping alpha; decode big/little-endian single-element Luma/RGB/RGBA/ABGR 8/10/16-bit raw packed/filled Method A/B; multi-element/RLE/YCbCr/unsupported descriptors/packing/limits typed)/Cineon (`.cin`, deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 dropping alpha; decode strict 1024-byte headers, 3-channel 10-bit RGB words with validated padding, typed unsupported for other bit sizes/channels/packing/interleave/sign/sense/limits; not a render output)/EMF (`.emf`, deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha; decode strict headers/records/EOF and raster subset `BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` onto opaque white RGBA8, typed unsupported for other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster/limits; not a render output)/WMF (`.wmf`, deterministic 22-byte placeable + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha; decode strict placeable/standard headers, word records, `META_EOF` and raster subset `DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB` onto opaque white RGBA8, typed unsupported for without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version 0x0100/limits; not a render output)/TIFF (`.tif`/`.tiff`)/OpenEXR (`.exr`)/Radiance HDR (`.hdr`/`.pic`)/ICNS (`.icns`)/AVIF (`.avif`, quality 1..=100 default 80)/HEIF/HEIC (`.heic`/`.heif`, quality 1..=100 default 80, opaque frames only)/QOI (`.qoi`, deterministic lossless)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`, deterministic lossless RGBA8 via `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT auto/3 levels/1 layer/LRCP; `.jph` target rejected typed `invalid_argument`)/Netpbm (`.ppm`/`.pnm`, deterministic binary PPM P6 RGB8 dropping alpha)/PSD (`.psd`, deterministic minimal PSD v1 RGB8/RGBA8 preserving alpha)/CUR (`.cur`, deterministic PNG-compressed RGBA8 entry sides 1..=256; `--hotspot x,y` decimal coordinates validated inside the frame, default 0,0, reported as `hotspot: [x,y]`)/XBM (`.xbm`, deterministic alpha-threshold bitmap: bit 1 alpha>=128, bit 0 otherwise, RGB discarded)/XPM (`.xpm`, deterministic lossless `#rrggbb`/`#rrggbbaa` XPM3, <=65,536 colors)/PCX (`.pcx`, deterministic PCX v5 24-bit RGB RLE dropping alpha; decode versions 0/2/3/4/5 raw/per-plane-row RLE, 16/256-color indexed, 8-bit RGB, 8-bit straight RGBA; bpp>8/planes>4/unsupported layouts typed unsupported; probe pcx)/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode 512-padded/`PICT`-prefixed/trimmed v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct, regions, clipping/crop/scaling, white canvas; unsupported opcodes/layouts typed; probe pict)/Sun Raster (`.ras`/`.sun`, deterministic RT_STANDARD type 1 24-bit BGR raw dropping alpha; decode types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps, 16-bit padded rows, strict continuous byte-run RLE; TIFF/IFF/experimental/unknown types, raw colormaps, truecolor colormaps, and other depths typed unsupported; probe sunraster)/SGI RGB (`.sgi`/`.rgb` targets, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top dropping alpha; decode `.sgi`/`.rgb`/`.bw`/`.rgba` verbatim or strict per-row RLE with dimension 1/2/3 and 1..=4 channels to straight RGBA8, shared/non-monotonic RLE tables accepted per spec; typed unsupported for bpc=2/zsize>4/colormap IDs 1..=3/limits; probe sgi)/XWD (`.xwd`, deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks dropping alpha; decode always-big-endian header/color table, byte_order 0/1 pixel data order, header_size/window name, ZPixmap 1/8/16/24/32 TrueColor masks/indexed/grayscale, XYBitmap, and Xlib-packed XYPixmap with xoffset/bitmap_unit/bitmap_pad/bit_order stride validation, optional TrueColor tables accepted/ignored; DirectColor/unsupported formats/bpp/visuals typed unsupported; probe xwd).
  Audio: inputs WAV/RF64 (PCM, WAVE_FORMAT_EXTENSIBLE, IEEE float)/MP3/FLAC (including extended
  8/16/24/32-bit)/AIFF/AIFC/CAF/Ogg Opus/Ogg Vorbis/Ogg FLAC/HE-AAC ADTS/M4A/MP4 (including FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, and Opus-in-MP4/M4A)/MPEG-TS/FLV/Matroska audio,
  targets WAV/MP3/FLAC/AIFF (`.aiff`/`.aif`)/AIFC (`.aifc`)/CAF (`.caf`)/Ogg (Opus, Vorbis,
  or FLAC via `--codec`; default opus; `.ogg`/`.oga` for FLAC, `.ogg` for Vorbis)/HE-AAC `.aac`/`.m4a` (plain `.m4a` remains HE-AAC v1),
  audio-only FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`), ALAC-in-MP4 `.m4a`/`.mp4` (`--codec alac`), and Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; `.mp4` requires `--codec flac`, `--codec alac`, or `--codec opus`, `.m4a` uses the `M4A ` brand, `.mp4` the `isom` brand). `.wav` targets remain canonical PCM16; `.caf` targets
  write little-endian integer lpcm preserving decoded bit depth (float sources
  become 32-bit PCM). Defaults:
  JPEG quality 85, AVIF quality 80, HEIF/HEIC quality 80, Ogg quality 80, Opus-in-MP4 quality 80, MP3 bitrate 192 (32..=320), HE-AAC bitrate
  96 (8..=192). `--quality` applies only to JPEG, AVIF, HEIF/HEIC, Ogg, and Opus-in-MP4 targets; `--bitrate`
  applies only to MP3 and HE-AAC `.aac`/`.m4a` targets; `--codec` applies only to Ogg (`opus`/`vorbis`/`flac`) and FLAC/ALAC/Opus-in-MP4 (`.m4a`/`.mp4` with `flac`, `alac`, or `opus`) targets; `--hotspot` applies only to `.cur` targets (decimal `x,y` validated inside the frame);
  `--bit-depth` applies only to `.png` targets (`8` default or `16`): 16-bit PNG
  output preserves 16-bit PNG inputs (`decode_png16`/`encode_png16`, exact sRGB
  RGBA16 samples), upsamples 8-bit sRGB image inputs by `v * 257`, and converts
  linear EXR/HDR inputs with `encode_png_hdr` (clamp [0,1] + sRGB OETF, highlights
  clip); 8-bit/default output normalizes any input to RGBA8 (16-bit PNG takes its
  high byte). PNG payloads report `bits_per_channel` (8|16).
  Inapplicable flags and unsupported input/target combinations fail typed
  `invalid_argument` with no partial output; `.jxl` targets fail typed
  `invalid_argument` because JPEG XL v1 is decode-only (no encoder); `.jph`
  targets fail typed `invalid_argument` because JPEG 2000 v1 is decode-only
  for `.jph` (HTJ2K encode is unsupported; use `.jp2`, `.j2k`, or `.j2c`). Payload reports `kind`,
  `input_format`/`output_format` labels (`png`, `jpeg`, `gif`, `webp`, `wav`,
  `mp3`, `flac`, `aiff`, `aifc`, `caf`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `dpx`, `cineon`, `emf`, `wmf`, `xwd`, `sunraster`, `sgi`, `tiff`, `exr`, `hdr`,
  `icns`, `avif`, `heif`, `qoi`, `jxl`, `jpeg2000`, `netpbm`, `psd`, `ogg-opus`, `ogg-vorbis`, `ogg-flac`, `aac-he`, `mpegts`, `flv`; FLAC-in-MP4 input/output labels `flac-m4a`/`flac-mp4`; ALAC-in-MP4 input/output labels `alac-m4a`/`alac-mp4`; Opus-in-MP4 input/output labels `opus-m4a`/`opus-mp4`), format details, quality/bitrate/codec/hotspot when used,
  and output bytes. AIFF/AIFC supports PCM 8/16/24/32-bit 1-8ch 8-192 kHz
  (`NONE`/`sowt`); CAF supports lpcm integer 8/16/24/32-bit and IEEE float
  32/64 decode (big/little endian, 1-8ch, 256 MiB/64M-sample bounds) and
  little-endian integer encode; BMP supports uncompressed 8-bit palette/16-bit/24-bit/32-bit
  decode and deterministic 32-bit BGRA encode; DDS decodes legacy uncompressed
  bitmask formats (A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8, 24-bit RGB, 16-bit
  R5G6B5/A1R5G5B5/A4R4G4B4, generic contiguous masks, L8, A8), DXT1/BC1,
  DXT3/BC2, DXT5/BC3, ATI1/BC4U, ATI2/BC5U, and DX10 formats including
  BC4_UNORM, BC6H_UF16 (95), BC6H_SF16 (96), BC7_UNORM (98), and
  BC7_UNORM_SRGB (99) (top-level mip only, strict block bounds, odd crop;
  BC7 decodes all eight BPTC modes to straight-alpha RGBA8 with the reserved
  all-zero mode transparent black and DX10 OPAQUE forcing alpha 255; BC6H
  decodes all fourteen endpoint modes to opaque RGBA8 through bounded
  half-float linear-to-sRGB conversion with clamped values and opaque-black
  reserved modes) and encodes deterministic uncompressed A8R8G8B8 BGRA
  preserving straight alpha (signed BC4S/BC4_SNORM/BC5_SNORM,
  cubemaps/volume/arrays/DX10 1D/3D/premultiplied/unsupported formats typed
  `unsupported`); KTX2 decodes
  2D 8-bit uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB `vkFormat` values
  (9/16/23/29/30/36/37/43/44/50) and block-compressed BC1_RGB/BC1_RGBA/BC3/
  BC4/BC5/BC6H/BC7/ETC2 UNORM/SRGB
  (131/132/133/134/137/138/139/141/143/144/145/146/147/148/151/152)
  with strict identifier/header/level-index/DFD/KVD validation,
  BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 DFD models, 4x4x1 blocks, block-aligned level 0,
  partial-block crop, ETC2 ETC1/ETC2 T/H/planar RGB with opaque alpha (RGB) or
  straight EAC alpha (RGBA), straight alpha (BC7) / opaque alpha (BC6H), and
  level 0 only, and encodes deterministic uncompressed VK_FORMAT_R8G8B8A8_UNORM
  (37) preserving straight alpha (BasisLZ/Zstandard/ZLIB/other supercompression,
  VK_FORMAT_UNDEFINED, other vkFormat values including BC4_SNORM/BC5_SNORM/
  ETC2_R8G8B8A1 punchthrough 149/150/EAC_R11 153/154/EAC_R11G11 155/156/ASTC,
  premultiplied alpha, 1D/3D/array/cubemaps typed `unsupported`); TGA decodes uncompressed/RLE
  true-color (24/32-bit), 8-bit grayscale, and 8-bit color-mapped images with
  all four origins and encodes deterministic top-left 24-bit (opaque) or 32-bit
  BGRA (alpha preserved) TGA; ICO decodes type-1 multi-entry PNG/BMP-DIB icons
  using deterministic largest-area/highest-depth/lowest-index selection and
  encodes a single PNG-compressed 32-bit RGBA8 entry (sides 1..=256). CUR
  (type 2) shares the ICO parser/selection: entry hotspots are validated inside
  each entry image and ignored for selection/rendering/probe, `--hotspot x,y`
  (default 0,0) is validated inside the image for encode, and probe reports
  container/format/codec `cur`; valid type-2 TGA still probes as `tga`. XBM
  decodes strict 7-bit ASCII C text (`<name>_width`/`<name>_height`, optional
  bounds-validated hotspots, `static [unsigned] char <name>_bits[]`, hex/octal/
  decimal 0..=255 literals, comments, exact byte count; MSB-first padded rows
  with padding ignored; bit 1 opaque black, bit 0 transparent) and encodes
  deterministic `ninocut` XBM with bit 1 for alpha>=128 (RGB discarded); probe
  reports `xbm`, bits 1, `blackandwhite_alpha`, channels 1. XPM decodes strict
  7-bit ASCII XPM3 C arrays (`static [const] char *name[]`, printable ASCII
  strings/escapes, `W H N C` with N<=65,536, C 1..=4, N color lines, H rows of
  `W*C` bytes; keys c/m/s/g/g4 with priority c,m,g,g4; `#RGB` nibble*17,
  `#RRGGBB`, `#RRGGBBAA` straight alpha, `None`/`background` transparent black;
  `XPMEXT`/other named colors/other hex lengths typed unsupported) and encodes
  deterministic lossless `ninocut` XPM3 (`#rrggbb`/`#rrggbbaa`, first-appearance
  palette <=65,536, 1..=4 char symbols over a 92-char printable ASCII alphabet
  excluding quote/backslash); probe reports `xpm`, bits 8, `rgba`, channels 4.
  PCX decodes ZSoft versions 0/2/3/4/5 with encoding 0 raw or 1 strict
  per-plane-row byte-run RLE in 1/2/4-bit 16-color indexed (bpp*planes<=4),
  8-bit 1-plane 256-color VGA-palette indexed (exact trailing 0x0C + 768
  bytes), 8-bit 3-plane RGB, and 8-bit 4-plane straight RGBA; bpp>8, planes>4,
  8-bit 2-plane and low-bitplane >4 index bits are typed unsupported;
  malformed/truncated/RLE-overrun/palette/trailing input is typed decode;
  encode writes deterministic PCX v5 24-bit RGB RLE dropping alpha; probe
  reports `pcx`, bits 1/2/4/8, `indexed`/`rgb`/`rgba`, channels 1/3/4, and
  `image_compression` `raw`/`rle`. Sun Raster decodes big-endian 32-byte headers
  (magic `0x59a66a95`, depth 1/8/24/32, type 0 RT_OLD/1 RT_STANDARD raw BGR,
  2 RT_BYTE_ENCODED continuous byte-run RLE with `0x80 0x00` literal escape and
  `0x80 count value` repeating `count+1` bytes across padded rows, 3
  RT_FORMAT_RGB raw RGB for 24/32-bit), maptype 0 none (depth 1 MSB-first
  0 black/1 white, depth 8 grayscale, depth 24/32 truecolor with a leading
  ignored pad byte on 32-bit and opaque alpha 255), maptype 1 equal-RGB
  R/G/B planes (depth 1 exact 2 entries, depth 8 1..=256 entries indexed with
  out-of-range index decode, truecolor colormap unsupported), and maptype 2
  raw/unknown unsupported; types 4 TIFF/5 IFF/0xFFFF experimental/other typed
  unsupported; malformed/truncated/overrun/length-mismatch/trailing input typed
  decode. Encode writes deterministic RT_STANDARD type 1 24-bit BGR raw with
  maptype 0, exact length, zero odd-width padding, dropping alpha; probe
  reports `sunraster`, bits 1/8, channels 1/3/4, color type
  `blackandwhite`/`grayscale`/`indexed`/`rgb`/`rgba`, compression `raw`/`rle`,
  and `video_bits_per_pixel` 1/8/24/32. SGI RGB decodes strict 512-byte
  big-endian headers (magic 474, storage 0 verbatim/1 RLE, bpc 1 only with
  bpc=2 16-bit typed unsupported, dimension 1/2/3 validated against zsize
  1..=4, colormap 0 only, pixmin/pixmax/dummy/imagename ignored), bounds
  16,384 side/64 Mi pixels/256 MiB input/output/planar working data, planar
  bottom-to-top no-padding rows (SGI lower-left origin), zsize 1 opaque
  grayscale, zsize 2 on dimension 3 grayscale+straight alpha, zsize 3 opaque
  RGB, zsize 4 straight RGBA, exact verbatim bytes, and RLE STARTTAB/LENGTHTAB
  absolute file offsets after the header (nonzero ranges after tables inside
  the file, trailing bytes rejected, shared/non-monotonic rows accepted) with
  strict per-row packets (`0x00` terminator, `0x80|count` literals 1..=127,
  `count` runs 1..=127, `0x80` rejected, exact width, no truncation/overrun/
  trailing); encode writes deterministic verbatim storage 0 bpc=1 dimension 3
  zsize=3 8-bit RGB planar bottom-to-top, pixmin 0/pixmax 255, zeroed
  dummy/imagename/colormap, dropping alpha; probe reports `sgi`, bits 8,
  channels 1/2/3/4, color type `grayscale`/`grayscale_alpha`/`rgb`/`rgba`,
  compression `raw`/`rle`, and `video_bits_per_pixel` 8/16/24/32.
  XWD decodes strict 100-byte v7 headers that are always big-endian
  (network byte order); the byte_order field only selects pixel data word/bit
  order (LSBFirst 0, MSBFirst 1; other values typed decode errors). header_size >= 100 within
  input (window name ignored), always-big-endian 12-byte XWDColor table +
  exact image data length, and bounds 16,384 side/64 Mi pixels/256 MiB
  input/output/image data: ZPixmap 1/8/16/24/32-bit TrueColor masks
  (contiguous nonzero non-overlapping within depth scaled to 8 bits; optional
  TrueColor XWDColor table up to 65,536 entries validated flags 0x07/pad 0 and
  ignored), 1/8-bit PseudoColor/StaticColor indexed tables (<= 256 entries,
  unique in-range pixels, flags 0x07, pad 0, high-byte RGB), grayscale
  StaticGray/GrayScale optional table or 1/8/16-bit ramp, XYBitmap 1-bit
  single plane, and XYPixmap MSB-first 1-bit planes depth 1..=32; XY formats
  use Xlib xoffset + bitmap_unit (8/16/32, <= bitmap_pad) + bitmap_bit_order
  + byte_order unit normalization; bytes_per_line >= XCreateImage rounded
  stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY
  ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored),
  bitmap_unit/pad 8/16/32, bit_order 0/1, xoffset <= window_width,
  bits_per_rgb 1..=16, colormap_entries <= 65,536, indexed/grayscale ncolors
  <= 256, TrueColor ncolors <= 65,536; DirectColor/unsupported
  formats/bpp/visuals, >256-entry indexed/grayscale tables, >65,536-entry
  TrueColor tables, >8-bit gray tables, and limits are typed unsupported;
  malformed/truncated/trailing/mask/palette/stride/unit/order input is typed
  decode; output opaque RGBA8 alpha 255 (no XWD alpha); encode writes
  deterministic big-endian header with byte_order 0 (LSBFirst pixel words)
  ZPixmap TrueColor 32 bpp depth 24 standard masks, bytes_per_line width*4,
  window name NinoCut, dropping alpha; probe reports `xwd`, bits
  max-mask-width/index-bits/1/8/16, channels 3 rgb/1 indexed-grayscale, color
  type `rgb`/`indexed`/`grayscale`/`blackandwhite`, compression `raw`, and
  `video_bits_per_pixel`.
  PICT decodes 512-byte-padded, 4-byte `PICT`-prefixed, and trimmed big-endian
  QuickDraw picture records: ignored `picSize`, validated non-negative
  positive `picFrame` within 16,384 px per side and 64 Mi pixels, white opaque
  RGBA8 canvas with `picFrame` clipping, `srcRect` cropping, `dstRect`
  nearest-neighbor placement, persistent `Clip` and transient embedded region
  masks (QuickDraw scan-line inversion tokens); v2 stanza `0011 02FF 0C00` +
  24-byte `HeaderOp` (`0xFFFE`/`0xFFFF`) with word-aligned opcodes, v1 `11 01`
  (plus padded `00 11 01` form) with byte-aligned opcodes; NOP, Clip, Version,
  HeaderOp, Short/LongComment, EndOfPicture (final, no trailing bytes),
  BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn; 1-bit BitMap (0 white,
  1 black), indexed 1/2/4/8-bit PixMaps with value/position RGB16 ColorTables
  (<=256 entries, high byte, missing black), DirectBits 16/24/32-bit
  packTypes 0/1/2/3/4 (raw RGB555, raw XRGB/straight ARGB, raw 24-bit RGB,
  PackBits16 RGB555, planar PackBits RGB/straight ARGB); strict PackBits rows
  (1-byte prefix rowBytes <= 250 else 2-byte), reserved rowBytes bit 0x4000,
  row capacity, regions/tables/RLE/truncation/trailing/missing EndOfPicture
  typed decode; unsupported opcodes (QuickTime/JPEG, text/font, vector,
  pattern) and layouts/limits typed unsupported; encode writes deterministic
  512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB
  (rowBytes max(4*width, 8), width <= 4095, extended HeaderOp 72 dpi, alpha
  dropped opaque); probe reports `pict`, bits, channels 1/3/4, color type
  `rgb`/`rgba`/`indexed`/`grayscale`, and compression `raw`/`packbits`.
  DPX decodes strict 768-byte file + 640-byte image headers with magic
  `SDPX`/`XPDS` endianness, V1.0/V2.0 version, generic size >= 1408,
  generic+industry+user bounds inside input, image offset >= header end,
  encryption key 0/0xFFFFFFFF, ignored metadata/transfer/colorimetric fields,
  single element, orientation 0, and bounds 16,384 side/64 Mi pixels/256 MiB
  input/output/image data: Luma 6 (grayscale opaque), RGB 50 (opaque), RGBA 51
  (straight alpha), ABGR 52 (A,B,G,R mapped to straight RGBA); 8/16-bit raw
  packing 0 rows (header-endian 16-bit samples), 10-bit packing 0 packed
  LSB-first words or packing 1/2 filled Method A/B (three samples per word,
  ignored padding bits); 10/16-bit round-to-nearest scaling; output straight
  RGBA8 opaque when alpha absent; element data_offset 0/0xFFFFFFFF or equal
  file offset, eol/eoa padding validated in exact span and ignored
  (0xFFFFFFFF treated as 0), truncated/trailing/mismatch typed decode,
  multi-element/orientation/RLE/RLE encoding/unsupported descriptors/bit
  sizes/packings/encrypted/limits typed unsupported; encode writes deterministic
  big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048, generic
  1664/industry 384/user 0, ditto key 1, encryption 0xFFFFFFFF, zeroed
  text/reserved/orientation/industry headers, `(R<<22)|(G<<12)|(B<<2)` words,
  dropping alpha opaque; probe reports `dpx`, bits 8/10/16, channels 1/3/4,
  color type `grayscale`/`rgb`/`rgba`, compression `raw`, and
  `video_bits_per_pixel` bit_size*channels.
  Cineon decodes strict big-endian 1024-byte generic headers (magic
  `0x802A5FD7`, generic >=1024, generic+industry+user bounds inside input,
  image offset >= header end and within input, metadata/channel descriptors/
  transfer hints/chromaticity/gamma ignored safely), orientation 0 only,
  exactly 3-channel RGB, all channels 10-bit (other bit sizes unsupported)
  with matching width/height, interleave 0, packing 5, unsigned positive
  sense, single still image, and bounds 16,384 side/64 Mi pixels/256 MiB
  input/output/image data. Three big-endian 10-bit samples per 32-bit word
  (R bits 31..22, G bits 21..12, B bits 11..2, bits 1..0 ignored; row payload
  width*4 bytes); eol padding after every row and eoi padding after the last
  row validated in the exact span and ignored (0xFFFFFFFF=0); truncated/
  trailing/offset/mismatch typed decode; other bit sizes/channels/packing/
  interleave/sign/sense/limits typed unsupported. 10-bit code values scale
  round-to-nearest `(v*255+511)/1023` to opaque RGBA8 with no log-to-linear
  conversion. Encode writes deterministic big-endian V4.5 at offset 2048
  (generic 1024/industry 1024/user 0, zeroed metadata, orientation 0, 3
  channels metric 0 descriptors 1/2/3 bit size 10 matching dimensions,
  interleave 0/packing 5/sign 0/sense 0, high data 1023/quantity 2.048,
  `(R<<22)|(G<<12)|(B<<2)` words from `(v*1023+127)/255`, dropping alpha
  opaque, exact 8-bit roundtrip); probe reports `cineon`, bits 10, channels 3,
  color type `rgb`, compression `raw`, and `video_bits_per_pixel` 30.
  EMF decodes strict little-endian streams (bounds 16,384 side/64 Mi
  pixels/256 MiB input-output-working): first `EMR_HEADER` (88/100/108+
  bytes, multiple of 4, signature `0x464D4520`, version `0x10000`, exact
  `nBytes`/`nRecords`, reserved 0, positive `rclBounds`/`rclFrame`, bounded
  non-overlapping description/pixel-format ranges), 4-byte-aligned records
  >=8 bytes, exactly one header, mandatory last `EMR_EOF` (type 14) with exact
  `SizeLast` and no trailing bytes, canvas from `rclBounds`; raster subset
  `EMR_BITBLT` 76, `EMR_STRETCHBLT` 77, `EMR_SETDIBITSTODEVICE` 80,
  `EMR_STRETCHDIBITS` 81, `EMR_ALPHABLEND` 114 (`AC_SRC_OVER`, `BlendFlags` 0,
  `AlphaFormat` 0 or `AC_SRC_ALPHA` 1 requiring 32-bit source), `SRCCOPY` and
  identity transform only, bounded DIB 1/4/8/16/24/32-bit
  BI_RGB/BI_BITFIELDS, nearest-neighbor scaling/mirroring/clipping onto opaque
  white RGBA8; no-op records skipped; other records/ROPs/usage/blends/
  transforms/compressed DIBs/no-raster streams typed unsupported naming the
  record; malformed/truncated/mismatched/trailing input typed decode. Encode
  writes deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` +
  20-byte `EMR_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA,
  dropping alpha opaque with exact 8-bit roundtrip; probe reports `emf`, bits
  8, channels 4, color type `rgba`, compression `metafile`, and
  `video_bits_per_pixel` 32.
  WMF decodes strict little-endian streams (bounds 16,384 side/64 Mi
  pixels/256 MiB input-output-working): optional validated 22-byte placeable
  header (key `0x9AC6CDD7`, reserved 0, XOR checksum, positive bbox), 18-byte
  standard header (type 1/2, 9 words, version `0x0300`; `0x0100` unsupported),
  exact 32-bit word count, `MaxRecord >= 3` within the record area, records
  >=3 words dispatched by low-byte function, mandatory last `META_EOF`
  (`0x0000`) of 3 words with no trailing bytes, canvas from placeable bbox or
  max positive destination extents; raster subset `META_DIBBITBLT` `0x40`
  (high byte 9), `META_DIBSTRETCHBLT` `0x41` (high byte 11),
  `META_SETDIBTODEV` `0x33`, `META_STRETCHDIB` `0x43` with `SRCCOPY` and
  `DIB_RGB_COLORS` only, packed DIB consuming payload with <=1 zero pad,
  BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit, nearest-neighbor scaling/mirroring/
  clipping onto opaque white RGBA8; no-op functions skipped; without-bitmap
  blits/other functions/ROPs/usage/compressed DIBs/no-raster streams typed
  unsupported naming the function; malformed/truncated/mismatched/trailing
  input typed decode. Encode writes deterministic 22-byte placeable (inch
  1440) + 18-byte standard header + `META_STRETCHDIB` `0x0F43` + 6-byte
  `META_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA, dropping
  alpha opaque with exact 8-bit roundtrip; probe reports `wmf`, bits 8,
  channels 4, color type `rgba`, compression `metafile`, and
  `video_bits_per_pixel` 32 when the raster subset decodes (unsupported records
  fall back to format `wmf` with no `info`).
  TIFF decodes first-page 8-bit
  grayscale/RGB/RGBA (uncompressed/Deflate/LZW) and encodes deterministic
  uncompressed RGBA8; OpenEXR decodes single-part scanline/single-level tiled
  half/float RGB(A) or Y (uncompressed/RLE/ZIP1/ZIP16/PIZ) to linear HDR RGBA
  f32 with clamp + sRGB OETF + linear alpha RGBA8 conversion, and encodes
  deterministic uncompressed float32 RGBA after sRGB linearization. Radiance HDR
  decodes RGBE/XYZE headers, new-style RLE and old-style/raw scanlines, signed
  X/Y orders, and converts to linear f32 RGBA/RGBA8 (alpha 1.0); it encodes
  deterministic RGBE RLE/raw from linear or sRGB RGBA8 (alpha discarded). ICNS
  decodes modern PNG entries and legacy ARGB/RGB RLE entries with masks using
  largest-area/highest-depth/lowest-index selection, rejects JPEG 2000 and
  unsupported metadata entry types typed, and encodes a deterministic single
  PNG-bearing entry for square sides 16/32/64/128/256/512/1024 (alpha preserved).
  AVIF decodes one primary `av01` still item (8-bit 4:2:0 BT.709/BT.601 limited/full
  `colr` nclx, default BT.709 limited) plus an optional monochrome full-range alpha
  auxiliary item through the existing `rav1d` adapter, and encodes deterministic
  still AVIF files with `rav1e` still-picture AV1 (BT.709 limited primary plus
  optional alpha when any pixel alpha != 255). Animated `avis`/tracks, HEIF/HEIC
  (handled by the separate heif codec), 10/12-bit, HDR transfer/primaries,
  4:2:2/4:4:4, monochrome primary, grid/overlay items, unknown essential
  properties, and external/idat item storage fail typed `not_implemented`; AVIF
  is not a render output extension.
  HEIF/HEIC decodes one primary `hvc1`/`hev1` still item (8-bit 4:2:0 Main HEVC
  via `hvcC` parameter sets + item extents and the existing HEVC decoder;
  `colr` nclx BT.709/BT.601 limited/full, default BT.709 limited; ftyp brands
  heic/heix/hevc/hevx/mif1/msf1) and encodes deterministic opaque still HEIC/HEIF
  files with the existing HEVC encoder and `build_hvcc` (BT.709 limited, quality
  1..=100 default 80). Non-opaque alpha, alpha auxiliary items, sequences
  (`moov`/`avis`), grid/overlay/derived items, 10-bit/HDR/multilayer, non-4:2:0,
  ICC/`prof`/`rICC`, unknown essential properties, and external/idat item storage
  fail typed `not_implemented`; probe reports container/format/codec `heif`,
  `image_bits_per_channel: 8`, `video_pixel_format: yuv420p`; HEIF/HEIC is not a
  render output extension.
  QOI decodes strict `qoif` headers (14 bytes, BE width/height, channels 3|4,
  colorspace 0 sRGB|1 linear), INDEX/DIFF/LUMA/RUN/RGB/RGBA chunks, the exact
  8-byte end marker, and rejects malformed/truncated/run-overflow/trailing input typed
  `invalid_argument` (`decode`); output is straight-alpha RGBA8. Encode writes
  deterministic colorspace-0 QOI (channels 3 for opaque, 4 with lossless alpha)
  and preserves RGBA8 exactly. Netpbm decodes P1/P2/P3 ASCII and P4/P5/P6 binary
  PBM/PGM/PPM plus P7 PAM (MAXVAL 1..=255 scaled to RGBA8; PAM BLACKANDWHITE/
  GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA; P4 row padding;
  comments/whitespace; straight alpha), encodes deterministic binary PPM P6
  RGB8 MAXVAL 255 dropping alpha, and returns typed `not_implemented` for
  MAXVAL >255/16-bit or unknown PAM tuple types. PSD decodes flattened PSD v1
  composites (RGB/Grayscale/CMYK, 8/16-bit, Raw/RLE PackBits; layers/resources/
  color mode data skipped; 16-bit high byte; naive CMYK-to-RGB; straight alpha
  per channel convention, extra channels ignored opaque), encodes
  deterministic minimal PSD v1 RGB8/RGBA8 Raw with alpha preserved and lossless
  RGBA8 roundtrip, rejects malformed/truncated/RLE-overflow/trailing input
  typed `decode`, and returns typed `not_implemented` for PSB version 2,
  bitmap/indexed/duotone/Lab/multichannel modes, ZIP compression, and limits
  (no PSD editing or layer write). JPEG XL decodes raw codestreams (`ff 0a`)
  and JXL box containers (12-byte signature box) through pure-Rust `jxl-oxide`
  0.12.6 (`default-features = false`; no rayon/threads/CMS/C/FFI): only
  keyframe 0/first displayed frame is rendered to straight-alpha RGBA8 with
  orientation applied, sRGB color request (built-in enum conversions),
  grayscale expansion, and associated-alpha un-premultiplication; extra
  channels after the first alpha are ignored. CMYK (Black extra channel),
  unsupported colour/CMS/ICC conversions, and limits (16,384 side, 64 Mi
  pixels, 256 MiB input/output, 512 MiB working allocation tracker) fail typed
  `not_implemented` (`unsupported`); malformed/truncated/bad-box/missing-frame
  input fails typed `invalid_argument` (`decode`). There is no encoder: `.jxl`
  convert targets fail typed `invalid_argument`, and `codec frames --audio` on
  JPEG XL rejects `--audio`. Probe reports container/format/codec `jxl`,
  orientation-applied dimensions, `image_bits_per_channel`, `image_color_type`,
  `image_channels`, `image_colorspace`, and `frame_count: 1` for stills.
  JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`) decodes raw Annex A codestreams
  (`ff 4f ff 51` SOC+SIZ) and JP2/JPH files (12-byte Signature box
  `00 00 00 0c 'jP  ' 0d 0a 87 0a`) through pure-Rust `oxideav-jpeg2000`
  0.0.22 (`default-features = false`): frame 0 of the single codestream to
  straight-alpha RGBA8 (reversible 5-3 and irreversible 9-7; 1-16-bit
  scaling, gray/RGB/YCbCr/RGBA/palette, JP2 opacity alpha straight and
  un-premultiplication of premultiplied alpha) with strict trailing-byte and
  `ihdr`/`SIZ` checks. Signed/mixed-precision/>16-bit samples, unsupported
  layouts/coding tools, and limits (16,384 side, 64 Mi pixels, 256 MiB
  input/output, 512 MiB decoder working set) fail typed `not_implemented`
  (`unsupported`); malformed/truncated/bad-box input fails typed
  `invalid_argument` (`decode`). Encode is deterministic lossless RGBA8 via
  `EncodeOptions::default()` (reversible 5-3, MCT auto for 3/4 components,
  3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP) to JP2 (`.jp2`)
  or raw J2K (`.j2k`/`.j2c`); `.jph` is decode-only and rejected as an encode
  target typed `invalid_argument` (HTJ2K encode unsupported), and
  `codec frames --audio` on JPEG 2000 rejects `--audio`. Probe reports
  container/format/video_codec `jpeg2000`, `image_bits_per_channel`,
  `image_color_type`, `image_channels`, `image_colorspace`, and
  `frame_count: 1`; JPEG 2000 is not a render output.
  Probe reports container/format/codec `qoi`,
  `netpbm`, or `psd`, with `image_channels` plus QOI `image_colorspace` and
  PSD `image_color_type`/`image_color_mode`/`image_compression` (see
  `docs/codecs.md`). None is a render output extension.
- `codec gif <input-dir> <output.gif> [--fps RATE default 30] [--once]` - PNG
  sequence to animated GIF; default infinite NETSCAPE loop, `--once` plays
  once. Alpha threshold 128 and deterministic per-frame quantized palette.
- `codec jpeg <input> <output> [--quality 1..=100 default 85]` converts
  PNG <-> JPEG stills (extension selects direction; atomic). `--quality` is
  validated on encode and ignored on JPEG -> PNG decode. JPEG decode supports
  L8/RGB24, CMYK/YCCK (Adobe APP14), and 12/16-bit lossless grayscale
  (L12/L16 scaled to 8-bit), normalized to opaque RGBA8.
- `codec frames <input> <output-dir> [--audio WAV]` decodes IVF VP8/AV1,
  H.264 Annex-B (`.h264`), HEVC Annex-B (`.hevc`/`.h265`), or
  AV1/HEVC/H.264/MJPEG MP4 (including `av01` `av1C` AV1, `hvc1` `hvcC` HEVC
  plus PCM16/AAC-LC/HE-AAC v1 audio, and `fLaC`/`alac`/`Opus` audio tracks in the
  PCM16 wrapper profile; audio-only FLAC/ALAC/Opus-in-MP4/M4A has no video frames; Opus uses `decode_opus_m4a`/`decode_opus_mp4` or `codec convert --codec opus`),
  MPEG-TS (`.ts`), FLV (`.flv`), Matroska (`.mkv`: H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC),
  ProRes MOV, DNx MOV, MXF, APV (raw `.apv`; video-only, no `--audio`), raw MPEG-1/MPEG-2 video (`.m2v`/`.mpv`/`.m1v`; video-only, no `--audio`), Ogg Theora (`.ogv`), animated GIF/WebP (all frames),
  JPEG/PNG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (.pict/.pct)/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm/PSD (one frame), AVI/MP4/MPEG-TS/FLV/WebM/Matroska to a numbered PNG
  sequence (16-bit PNG input stills are normalized to RGBA8 8-bit PNG frames via the high byte). `--audio WAV` extracts audio from
  containers with audio (MP4/MPEG-TS/FLV/AVI/WebM/Matroska/ProRes MOV/DNx MOV/MXF; MPEG-TS audio is ADTS
  AAC-LC/HE-AAC v1, FLV audio is raw AAC-LC/HE-AAC v1, Matroska audio is
  AAC-LC/HE-AAC v1/Opus/FLAC PCM16, ProRes/DNx MOV audio is PCM16 little-endian, and MXF audio is Broadcast Wave/AES3 PCM16 decoded to interleaved PCM16);
  silent MXF rejects `--audio` typed `not_found`; APV and raw MPEG video reject `--audio` typed `invalid_argument` (no audio track); audio-only Ogg and silent video/image inputs reject
  `--audio` with a typed error. Inputs are capped at 2 GiB and read fully
  into memory; all frames are decoded/retained as RGBA8 before PNG output under
  the shared 8 GiB `MAX_NATIVE_DECODED_BYTES` budget (see `docs/codecs.md`);
  356 1920x1080 RGBA frames use 2,952,806,400 bytes (~2.75 GiB) and fit, while
  larger decodes fail typed with `decoded ... exceeds the native size budget`.
- Existing helpers remain: `codec h264` (PNG sequence -> H.264 MP4, optional
  `--audio` WAV and `--audio-codec aac|heaac|pcm|opus|flac`; output extension `.h264`
  writes raw H.264 Annex-B and rejects audio flags; output extension `.ts`
  writes MPEG-TS with optional AAC-LC/HE-AAC v1 ADTS audio and rejects
  pcm/opus/flac; output extension `.flv` writes FLV with optional AAC-LC/HE-AAC
  v1 raw audio, deterministic onMetaData metadata, and rejects pcm/opus/flac;
  output extension `.mkv` writes Matroska with optional AAC-LC/HE-AAC v1/Opus/
  FLAC audio), `codec hevc` also targets `.ts`/`.mkv` with the same rules,
  `codec webm` (PNG sequence -> VP9/Opus WebM by default, or AV1/Opus WebM with
  `--video-codec av1`), `codec av1` (PNG sequence -> AV1 IVF, silent AV1 WebM
  when the output is `.webm`, AV1-in-MP4 when the output is `.mp4`, or
  AV1-in-Matroska when the output is `.mkv` with optional `--audio WAV
  --audio-codec aac|heaac|pcm|opus|flac --audio-bitrate KBPS`),
  `codec mp4` (PNG sequence -> MJPEG MP4), `codec avi`
  (PNG sequence -> MJPEG AVI), `codec apng` (PNG sequence -> APNG).
- Render formats added in M28: `.mov` (ProRes 422 HQ with optional PCM16
  audio via `--audio`; silent without audio), `.ogv` (silent
  Ogg Theora), `.ivf` (silent VP8 by default; `--video-codec av1` selects AV1
  IVF), and `.hevc` (silent HEVC Annex-B). `.webm` supports
  `--video-codec vp9|av1` (AV1 `V_AV1` video with `av1C` CodecPrivate;
  optional Opus audio or silent; default remains VP9). `.mp4` additionally
  supports `--video-codec av1` (`av01`/`av1C`/`colr` nclx; silent or
  AAC-LC/HE-AAC audio), `--video-codec hevc`, or `--video-codec h264`.
  `.mkv` writes Matroska with `--video-codec h264|hevc|av1|vp9` and
  `--audio-codec auto|aac|heaac|opus|flac`. `.mov` accepts `--audio WAV`
  with `--audio-codec auto|pcm` (other audio codecs and `--audio-bitrate`
  rejected typed). `--video-codec` values are
  `auto|vp8|av1|hevc|h264|vp9` with `vp8` only for `.ivf`, `av1` for
  `.ivf`/`.webm`/`.mp4`/`.mkv`, `hevc`/`h264` for `.mp4`/`.mkv`, and
  `vp9` for `.webm`/`.mkv`; other combinations fail typed
  `invalid_argument`. All support `--split`, atomic writes, strict warnings,
  and dry-run; audio flags (including `--audio-effect-plugin` and
  mastering/normalization) are rejected typed for silent formats. Summary
  `format`/`video_codec` labels are `mov`/`prores`, `ogv`/`theora`,
  `ivf`/`vp8|av1`, `mp4`/`h264|hevc|av1`, `mkv`/`h264|hevc|av1|vp9`,
  and `hevc`/`hevc`.
- All codec primitives are pure Rust (the `rav1d` AV1 decoder uses isolated
  SAFETY-justified FFI-boundary blocks), deterministic, and bounded. New
  audio commands/formats also accept Ogg/FLAC/HE-AAC where documented;
  `audio analyze` accepts WAV/RF64/MP3/FLAC (including extended)/AIFF/AIFC/CAF/
  Ogg Opus/Vorbis/FLAC/HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A (`format: flac-mp4`),
  ALAC-in-MP4/M4A (`format: alac-mp4`), Opus-in-MP4/M4A (`format: opus-mp4`), ProRes MOV PCM16 audio (`format: prores`), DNx MOV PCM16 audio (`format: dnx`), or MXF PCM16 audio (`format: mxf`) plus container audio streams; raw APV and raw MPEG video are video-only and rejected typed `invalid_argument`.
- Codec errors map to the standard envelope: codec `unsupported` -> exit 10
  `not_implemented`, codec `io` -> exit 40 `io`, other codec errors -> exit 2
  `invalid_argument`. Render codec failures map `unsupported` to
  `invalid_argument`; render encode failures are `internal` (exit 50).
- Asset support: `asset import`/`asset relink`/`project validate` accept
  `png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `qoi`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`, `glb`, `gltf`, `mp4`, `mkv`,
  `webm`, `avi`, `mov`, `mxf`, `apv`, `m2v`, `mpv`, `m1v`, `ogv`, `ivf`, `h264`, `hevc`, `h265`, `ts`, `flv`, `wav`, `mp3`, `flac`,
  `aiff`, `aif`, `aifc`, `caf`, `ogg`, `oga`, `opus`, `m4a`. `.m4a` audio assets
  decode HE-AAC, FLAC-in-M4A, ALAC-in-M4A, or Opus-in-M4A through the native
  codec paths. Matroska `.mkv` is a scene/timeline
  video asset (`asset kind video_mkv`; H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC);
  MPEG-TS `.ts` is a scene/timeline video asset (`asset kind video_mpegts`);
  FLV `.flv` is a scene/timeline video asset (`asset kind video_flv`); `.mov` accepts ProRes and DNx MOV tracks (asset kind `video_mov`; container detected from `stsd`); `.mxf` is a scene/timeline video asset (`asset kind video_mxf`; VC-3 DNxHD/DNxHR with optional PCM16 audio); `.apv` is a video-only scene/timeline video asset (`asset kind video_apv`; raw RFC 9924 APV, no audio); `.m2v`/`.mpv` are video-only scene/timeline video assets (`asset kind video_mpeg2`; raw MPEG-2 elementary stream, no audio); `.m1v` is a video-only scene/timeline video asset (`asset kind video_mpeg1`; raw MPEG-1 elementary stream, no audio); multi-frame GIF/WebP image assets store
  all frames/timing and animate deterministically in image nodes and timeline
  image clips; PNG assets (including 16-bit PNG, normalized to RGBA8 with high-byte 16-bit samples by the bounded codec PNG decoder)/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (.pict/.pct)/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/HDR/PIC/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (`.jxl` reports kind `image_jxl`)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only; reports kind `image_jpeg2000`)/Netpbm/PSD are still images (`.cur` reports kind `image_cur`, `.xbm` reports kind `image_xbm`, `.xpm` reports kind `image_xpm`, `.pcx` reports kind `image_pcx`, `.pict`/`.pct` report kind `image_pict`, `.xwd` reports kind `image_xwd`, `.dpx` reports kind `image_dpx`, `.cin` reports kind `image_cineon`, `.emf` reports kind `image_emf`, `.wmf` reports kind `image_wmf`, `.ras`/`.sun` report kind `image_sunraster`, `.sgi`/`.rgb`/`.bw`/`.rgba` report kind `image_sgi`, `.qoi` reports kind `image_qoi`, `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` report kind `image_netpbm`, `.psd` reports kind `image_psd`); `.mov`/`.ogv`/`.ivf`/`.hevc`/`.ts`/`.flv`/`.mkv`/`.webm`/`.mxf`/`.apv`/`.m2v`/`.mpv`/`.m1v` video assets
  and AV1/HEVC/H.264/MJPEG MP4 / H.264/HEVC MPEG-TS / H.264 FLV / H.264/HEVC/AV1/VP9 Matroska decode in scene Video nodes and timeline video
  clips; CAF lpcm and WAV (including float/extensible/RF64), MP3/FLAC/AIFF/AIFC/Ogg Opus/Vorbis/FLAC audio is supported by timeline
  mixing, `timeline audio`, `audio analyze`, and `audio effect`; `.m4a` assets
  report kind `audio_m4a` and HE-AAC, FLAC-in-M4A, ALAC-in-M4A, or
  Opus-in-M4A audio decodes through the native paths (`decode_flac_m4a_extended`,
  `decode_alac_m4a_extended`, `decode_opus_m4a`; `.mp4` keeps kind `video_mp4`
  and audio-only FLAC/ALAC/Opus-in-MP4 also decodes as timeline audio).
- `codec.capabilities`, `codec.hardware`, and `audio.instruments` are global
  non-mutating; `codec.probe` is session-scoped non-mutating; all other codec
  commands, `audio.compose`, `audio.master`, `audio.effect`, and
  `audio.react` are session-scoped and mutating (atomic contained writes). Use
  `capabilities --json codec.<command>` for exact flags.

## Performance, cache, and resource limiter

### Bounded CPU effects, GPU parity, and partial rendering

CPU offscreen effect passes (blur, shadow, glow, color adjust) operate on
bounded regions derived from content bounds plus effect reach instead of
full-target buffers, preserving byte-identical output. The 2D GPU path
supports gradients, paths, masks, effects (blur/shadow/glow/color adjust,
including nested masks/groups/effects), non-normal blends, clips, groups,
opacity, and per-node WASM plugin effects over `RGBA16F` intermediates
without `gpu_cpu_fallback`; `gpu_cpu_fallback` is reserved for explicit
adapter limits/GPU validation failures (e.g. data textures over adapter
limits, >64 masks on one layer, targets over the adapter limit). Node plugin
effects run through the host using bounded scratch-region readback/upload, so
rendering stays on the GPU path with `backend: gpu` and no fallback warning
(WASM execution itself remains CPU-sandboxed). CPU and GPU can differ by about
6–8 8-bit code values from half-float/shader math and hardware sRGB
conversion; plugin inputs are byte-identical via shared conversion helpers and
chains match within existing GPU tolerance; GPU output is deterministic on a
fixed adapter/driver. Use `--backend cpu` for byte-reference parity.

Partial dirty-region rendering (`SceneRenderer::render_dirty`,
`node_world_bounds`, `dirty_rect_for_nodes`) supports display lists with
effects, masks, clips, and groups without unconditional full-frame fallback.
The CPU region path rasterizes only the requested pixels (with bounded scratch
regions derived from the full display list) and is byte-identical inside the
dirty rectangle to a full render when the previous frame matches the scene
state and the dirty rectangle covers all changed pixels including effect
reach. `node_world_bounds`/`dirty_rect_for_nodes` expand blur/glow/shadow
bounds by the exact kernel reach and shadow offset; masks/clips only remove
pixels. The 2D GPU region path now renders the requested pixel rectangle into
region-sized canvas, intermediate, final, and readback resources instead of
rendering the full target and cropping; every shader pass sizes fragment work
from its output texture while evaluating shapes/gradients/paths/masks/clips/
blends/groups in absolute target coordinates using the region offset. Bounded
effect scratch buffers keep the same content-bounds-plus-kernel-reach regions
as the full-target path (blur/glow/shadow/color-adjust parity within the
requested crop); only layers/groups whose effect bounds are classified as
full-target (nested effect groups whose scratch cannot be bounded from content
alone) still allocate a full-target scratch buffer and composite only the
requested region — that remains the full-target intermediate case. GPU region
output is exact and faster than a full render except for that nested
full-target scratch case. Empty/non-positive dirty rectangles are a no-op;
non-finite/out-of-bounds rectangles, previous-frame size mismatch, or a
backend `RegionUnsupported` fall back to a full render with a
`partial_render_fallback` warning.

| Situation | Basis | Guidance |
| --- | --- | --- |
| Small layer blur/glow/shadow/color adjust | Verified in code/tests (bounded region, byte-identical parity) | Cost scales with content bounds + reach, not full frame; still one pass per effect layer |
| GPU with gradients/masks/paths/effects/blends | Verified renderer behavior | Supported without `gpu_cpu_fallback` for native effects and node plugin effects (bounded scratch-region readback/upload; `backend` stays `gpu`); fixed adapter/driver deterministic within ~6-8 code values of CPU; use `--backend cpu` for reference claims |
| Partial dirty-region re-render | Verified CPU region parity; 2D GPU renders region-sized resources/readback with bounded effect scratch | CPU and GPU regions are byte-identical inside the dirty rect if it covers effect reach; GPU avoids full-frame work except nested effect groups whose scratch stays full-target |
| Native temporal motion blur (M38 v1) | Verified deterministic linear premultiplied subframe accumulation on CPU and GPU within existing tolerance, plus scene defaults/bypass byte-identity, per-node opt-out, cache invalidation, dirty fallback, and split parity | Scene `motion_blur {enabled, shutter_angle_degrees: 0..=360, samples: 1..=32}` or CLI `--motion-blur`/`--no-motion-blur`, `--shutter-angle`, `--motion-blur-samples` (precedence CLI > scene > default disabled/180/8); samples 1/disabled/shutter 0 bypasses extra renders byte-identically; cost up to N full renders per frame; no per-pixel motion vectors, no isolated per-layer accumulation, no timeline/video source resampling across subframes (held at integer frame playhead), node `motion_blur:false` holds that node's own animation at frame center; stateful node plugin effects run once per subframe |
| Per-node WASM plugin effects | Verified host application on bounded node scratch region with padding; CPU and GPU paths both run the host (GPU reads back/uploads only the scratch region, no `gpu_cpu_fallback`); region GPU output is byte-identical to the full GPU crop | Plugin input/output conversions are shared and byte-identical across backends; state carries across sequential frames in one invocation, `--split` workers start fresh state per chunk. Fuel is `min(max_fuel, 200,000,000 + region_width * region_height * 1024)` per invocation (default `max_fuel` 2,000,000,000; override via v3 `effect.fuel_limit` or `--effect-fuel-limit`, precedence CLI > manifest > default) with region = content bounds + padding at that frame; `render start --dry-run --json` reports `plugin_fuel.node_effects` static estimates (null/`unknown` for animated scenes, precomp-scoped nodes, or non-visible bounds) and exhaustion fails render as `invalid_argument` (exit 2, host `plugin.fuel_exhausted`). Reduce padding/scale/kernel cost or use built-in blur; MainFX fuel/efficiency issues go to `theMikudev/NinoCut-MainFX` |
| Many small glow layers (e.g. 28) | Guidance (no timing benchmark claimed) | Replace decorative glows with radial gradient ellipses + `--blend-mode add`; reserve real glow for hero elements; merge where possible; use `--split` only with enough RAM/CPU |
| Full-frame blur/glow | Guidance | Reach is target-sized; lower resolution/output size; keep radius <= 128 px (clamp warning) |
| Long multi-core render | Guidance | `--split N` over frame ranges works for all render formats; size to CPU/RAM; each worker has its own cache |
| Render slower under pressure | Verified limiter behavior | Auto limiter may lower threads/cache and throttle frames; use `session start --no-limit` or adjust limits |

### Frame cache (from implementation)

- Per-`SceneRenderer` in-memory bounded LRU cache, default **256 MiB** of
  RGBA8 frame payload. `NINOCUT_FRAME_CACHE_BYTES` overrides at renderer
  construction (`0` disables; missing/non-numeric/negative uses default).
  No persistent disk frame cache.
- Cache key includes: scene content hash, asset-map content hash (including
  animated GIF/WebP frames and timing), frame index, rational fps
  numerator/denominator, render width×height, effective backend, forced HTML
  interaction states, timeline overlays (id, opacity bits, content hash
  prefix), and when motion blur is active the effective shutter-angle bits and
  subframe count (inactive motion blur keeps the historical key format).
- Cache hits return stored frame plus warnings and effective backend.
  Partial/dirty renders are not inserted; a dirty fallback to full render may
  populate the cache. With active motion blur, `render_dirty` ignores the
  previous frame/dirty region and returns a full blurred render with a
  `partial_render_fallback` warning.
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
- `inspect --frame N [--values] [--feedback] [--reference PATH] [--output PATH]
  [--evidence DIR] [--fps RATE] [--backend auto|cpu|gpu]
  [--motion-blur|--no-motion-blur] [--shutter-angle DEGREES]
  [--motion-blur-samples N] [--effect-fuel-limit U64]` - frame metadata
  (dimensions, alpha stats, mean luma, perceptual hash, warnings). `--values`
  adds sampled animation values per node/channel at the frame. `--feedback`
  adds a deterministic geometric/text-metric `feedback` payload
  (`ninocut.inspect.feedback/v1`, schema `schemas/feedback.schema.json`):
  preview reference (evidence `frame.png` path or bounded PNG thumbnail data URI
  at most 96x54 px / 24 KiB), evaluated per-node bounds (`world_bounds`,
  `visible_bounds`, `clipped_bounds`; visibility, opacity, offscreen/clipped
  flags; measured text metrics), issues with code/severity/node(s)/bounds/frame/
  message/`suggested_actions`/`details`, `overlaps` pairs (intersection rect,
  priority `text_text` > `text_content` > `content_content`), and summary/limits.
  Issue codes: `overlap`, `text_overflow`, `offscreen`, `clipped_offscreen`,
  `out_of_safe_area`, `invisible_or_zero_alpha`, `zero_size`, `missing_content`,
  `missing_asset`. Actions include `reduce_font_size`, `increase_container_width`,
  `increase_container_height`, `reduce_letter_spacing`, `adjust_position`,
  `resize_node`, `move_inside_safe_area`, `adjust_opacity`, `set_visible_true`,
  `set_visible_false`, `set_positive_size`, `add_content`, `relink_asset`,
  `replace_asset`. Bounds use evaluated animated node/text geometry in target
  pixels (without effect reach or mask boundaries) and are deterministically
  ordered (objects by node id, issues by severity/node/code, overlaps by
  priority/node pair). The safe area is a documented frame-relative 5% inset per
  side checked for visible text nodes and nodes with a `logo` tag segment.
  Limits: 256 objects, 256 issues, 64 overlaps, 64 crops (8 px padding), one
  static frame only (no temporal QA); repeated runs are byte-identical. With
  `--evidence DIR`, feedback crops are written through the evidence pack
  machinery into `DIR/feedback` (manifest `DIR/feedback/evidence.json`,
  `issue-<index>-<slug>.png` crops) and each issue links `evidence_crop`
  (`file`, `relative_path` relative to `DIR`, `artifact_path`, bounds/padding/
  bounds_source); without `--evidence`, deterministic crop geometry is still
  reported with `written: false`. Heuristics only: no OCR, semantic visual
  understanding, LLM analysis, or intent detection; overlaps can be intentional.
  Container/group/precomp bounds, ancestor-descendant pairs, track-matte
  target/matte pairs, and adjustment layers are excluded from overlap pairs;
  precomp definitions are treated as opaque canvas bounds, and masks/mattes/
  blends are not semantically interpreted.
- `inspect --timeline START:END [--output PATH] [--evidence DIR] [--fps RATE]
  [--backend ...]` — metadata for every frame in the range.
- Saved inspection reports (`--output`) and evidence manifests
  (`--evidence DIR/evidence.json`) can be observed read-only for warnings and
  issues with `events --inspect FILE` / `events --evidence PATH` (see
  "Live event stream (`events`)").
- `inspect --timeline START:END --sheet DIR [--step N] [--columns N]
  [--cell-width PX] [--cell-height PX]` — writes a contact-sheet PNG plus JSON
  manifest (storyboard) using `ninocut-verify`. Use the manifest for frame/cell
  mapping instead of writing custom sheet scripts.
- `inspect --reference PATH` — global/windowed SSIM, RGB PSNR, perceptual
  hashes with Hamming distance, per-pixel difference stats. Media references
  (MP4, WebM, Matroska, AVI, PNG) are decoded with native Rust codecs.
  relative links. With `--frame N --feedback`, feedback issue crops are added
  under `DIR/feedback` without changing the main evidence manifest.
- `timeline audio` and `audio analyze <FILE>` — audio mix/file metrics and
  warnings.
- `project export-html` — structural frame export; see the `html-scenes`
  skill.

## Precomposition commands (M34)

Reusable precompositions are stored additively in the scene as `precomps`
(stable `PrecompId` keys, each with `name`, `width`, `height`, `background`,
`nodes`, `roots`, and `animations`). Definition-local node ids live in their
own namespace; instances are regular scene nodes of kind `precomp`.

| Command | Purpose |
| --- | --- |
| `precomp create --id ID [--name NAME] [--width W] [--height H] [--background HEX] [--definition JSON | --definition-file FILE]` | Create a definition. Width/height default to the scene size; background defaults to transparent (`#00000000`). The definition JSON object may contain `nodes`, `roots`, and `animations` (same shapes as scene fields); `--definition-file` is session-contained (max 16 MiB). |
| `precomp update --id ID [--name NAME] [--width W] [--height H] [--background HEX] [--definition JSON | --definition-file FILE]` | Transactionally update metadata and/or replace content. |
| `precomp remove --id ID` | Remove an unreferenced definition; referenced definitions fail with `invalid_state`. |
| `precomp list` | List definitions with id, name, size, node/root/animation/instance counts. |
| `precomp show --id ID` | Show the full definition and referencing scene nodes/precomps. |
| `node create --kind precomp --id ID --precomp SOURCE [--time-offset TIME] [--time-scale RATIO] [--time-remap JSON | --time-remap-file FILE] [--clear-time-remap]` | Create an instance with ordinary node transform, opacity, blend, effects, masks, and plugin effects. `node update` edits the same flags. |

Time mapping uses exact rational arithmetic:
`local = remap((parent_time - time_offset) * time_scale)`.
`time_offset` accepts `NUM/DEN` or decimal seconds; `time_scale` accepts a
rational factor such as `2/1` or `1/2` (default `1/1`, `0/1` freezes at the
remapped zero time). `time_remap` accepts a keyframe array or
`{"keyframes":[...]}`; each keyframe has `at` and `value` times as rational
strings or `{numerator,denominator}` objects, strictly increasing `at`
(clamped before first/after last, exact rational linear interpolation between
keys, max 1024 keys). Definition animations, images, video, and 3D playback
sample at the mapped local time; nested instances compose recursively.

Rendering isolates each instance: definition background (if any) and children
render into one group clipped to the definition canvas, then the instance's
opacity, blend, effects, masks, and plugin effects apply to the composite.
Nested definitions are supported up to depth 32; missing references and cycles
are rejected by scene validation/project validate, including for untrusted
project JSON. Descendant display layer ids and plugin host keys are scoped as
`instance:child[:descendant]` with a stable hash suffix when longer than 128
bytes. Node show/bounds/query/tree report `precomp` metadata (definition id,
size, timing, and mapped `local_time` at `--frame`). Static
`project export-html` marks precomp instances as `data-unsupported="precomp"`
empty markers; HTML frame export uses a per-node raster fallback tile with
`HtmlParity::RasterFallback`. Rotated instance isolation clipping uses a
conservative axis-aligned target-space rectangle and emits `clip_approximated`.

```pwsh
ninocut precomp create --id badge --name Badge --width 16 --height 16 --background "#00000000" --definition-file .\work\badge.json --session-id <ID> --json
ninocut precomp list --session-id <ID> --json
ninocut node create --kind precomp --id hero --precomp badge --position 4,4 --time-scale 1/2 --time-offset 0 --session-id <ID> --json
ninocut node show hero --frame 1 --fps 1 --session-id <ID> --json
ninocut project validate --stats --session-id <ID> --json
ninocut capture --frame 0 --output .\work\captures --backend cpu --session-id <ID> --json
```

## Existing helper command groups

These already-implemented groups remain available; use `capabilities --json`
for full flags. Session requirement follows the rules in "Sessions and
containment":

- **Native codec commands:** `codec capabilities` and `codec hardware` are
  global non-mutating; `codec hardware` reports deterministic backend
  availability (optional Windows Media Foundation hardware-only H.264/HEVC
  with safe fallback; `available: false`, `supported: false` on hosted CI
  without hardware MFTs; reason and `software_codecs`). Session-required commands are `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora`
  (PNG sequence -> IVF/Annex-B/MOV/OGV/MXF/APV; `--fps` default 30, `--quality`
  1..=100 default 80, ProRes `--profile` default 422hq, DNx/MXF `--profile` lb|sq|hq|hqx|444 default hq, APV `--profile` default 422-10), `codec heaac`
  (WAV <-> HE-AAC v1 ADTS/M4A/MP4, `--bitrate` default 96, range 8..=192,
  profile `heaac_v1`; `codec h264 --audio-codec heaac`, render `.mp4
  --audio-codec heaac`), `codec ogg` (WAV <-> Ogg Opus, Vorbis, or FLAC via `--codec`,
  `--quality` 1..=100 default 80 for Opus/Vorbis; WAV decode `--stream INDEX` or `--serial U32` selects a multiplexed logical stream, default first, payload `stream_count`; FLAC writes `.ogg`/`.oga` and preserves PCM bit depth),
  `codec mp3` (WAV <-> MP3, `--mode cbr|vbr`, `--bitrate` default 192,
  `--quality` default 4, gapless CBR/VBR trim), `codec flac` (PCM WAV
  8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended FLAC; legacy PCM16),
  `codec alac` (PCM WAV 16/24-bit mono/stereo 8-192 kHz <-> ALAC-in-MP4/M4A),
  `codec jpeg` (PNG <-> JPEG, CMYK/YCCK/L12/L16 decode), `codec webp`
  (lossless/lossy still, animated WebP with `--fps`/`--lossy`/`--once`,
  still/first-frame decode), `codec gif`, `codec convert` (image + audio to
  JPEG 2000 `.jp2`/`.j2k`/`.j2c` lossless encode + `.jph` decode-only, WAV/MP3/FLAC/AIFF/AIFC/CAF/Ogg Opus/Vorbis/FLAC/HE-AAC `.aac`/`.m4a`/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4; strict flag rules),
  `codec probe` (all new container labels + `MediaInfo` labels + Ogg `stream_count`; raw MPEG-2/MPEG-1 video is decode-only `mpeg2video`/`mpeg1video` with no encode command), `codec dnx` (DNxHD/DNxHR MOV encode/decode, profiles lb|sq|hq|hqx|444, optional PCM16 audio), `codec mxf` (MXF OP1a/OP-Atom VC-3 DNxHD/DNxHR encode/decode, profiles lb|sq|hq|hqx|444, optional OP1a PCM16 audio), `codec apv` (raw RFC 9924 APV encode/decode, profiles 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 default 422-10, optional fixed QP, video-only), `codec
  frames` (all new video containers + all animated GIF/WebP frames; raw
  MPEG-2/MPEG-1 `.m2v`/`.mpv`/`.m1v` decode-only, video-only; optional
  `--audio WAV` only for containers with audio), `codec h264` (MP4 or raw
  H.264 Annex-B for `.h264` output; `.h264` assets are `video_h264`), `codec
  webm`, `codec mp4`, `codec avi`, and `codec apng`. See
  [`docs/codecs.md`](codecs.md) for the full matrix, limits, and render/asset
  support.
- **Global font/text inspection, user fonts, and audio helpers:** `font list
  [--contains TEXT]` and `text measure ...` are global, non-mutating
  commands that inspect the render font source (system + bundled + embedded +
  persistent user fonts, or explicit `NINOCUT_FONTS`) and measure text layout
  without rasterizing; `font import <FILE> [--name NAME] [--replace]` and
  `font remove <NAME>` are global mutating commands that manage the persistent
  user font directory (`NINOCUT_USER_FONTS` or install-root `config/fonts`).
  `audio instruments` is global non-mutating; `audio compose` and `audio
  master` are session-required mutating. See "Fonts and text layout" and
  "Music arranger, instruments, and dynamic mastering (M26)".
- **AI helpers:** global configuration/model commands `ai providers`,
  `ai models list`, `ai models presets`, `ai models install-preset`,
  `ai models install`, `ai models resolve`; session-required output commands
  `ai tts` and `ai stt`.
- **Plugins:** plugin registry/marketplace commands are global (see the
  `plugin-usage` skill and `docs/plugin-sdk.md`/`docs/plugin-development.md`).
  `plugin install-official` (alias `official-install`, capability path
  `plugin.install-official`) is an explicit network batch command installing or
  updating the canonical official `NinoCut-MainFX` suite atomically and
  idempotently; flags are `--version TAG|latest` (default latest), `--cache
  DIR`, and `--dry-run`. Its JSON report has target/repository/official/suite/
  release_tag, official_plugins/available_plugins/missing_plugins,
  local_plugins/local_matching_installed, total_bytes/downloaded_bytes,
  dry_run, `counts{installed,updated,skipped,failed,missing,planned}`,
  per-plugin `plugins` entries `{id,name,asset,tag,size,status,error?}`, and
  `failures`; `--dry-run` changes nothing and statuses are `planned`.
  Official effect plugins (including glow, deep glow, drop shadow, and the
  roughly 1,100-effect MainFX suite) are **not bundled** with NinoCut.
  Installer flags: interactive non-JSON `install` on a TTY (including
  `NinoCut-Setup.exe` with no args) shows local/official plugin counts and
  download size and asks once
  `Install official NinoCut-MainFX effect suite now? [y/N]`;
  `install --official-plugins` installs the batch without prompting and
  `install --no-official-plugins` never prompts; JSON/non-interactive installs
  never prompt and report an `official_plugins_command` hint.
  v3 manifests (`ninocut.plugin/v3`, ABI v2) add typed/animated parameters,
  presets, extra inputs, rgba8/rgba32f output, custom output
  dimensions/bounds (`output { format/width/height/offset_x/offset_y; }` with
  manifest `output.dimensions = "custom"`), optional persistent state
  (`effect.state_bytes` 0..=1 MiB + DSL `state` arrays), and plugin
  `SKILL.md` skills delivered by `--get-skills`; v3 audio plugins use
  `effect.media = "audio"` + ABI `ninocut.audio-effect/v1`
  (`process_audio`) with `audio effect` and render
  `--audio-effect-plugin`; per-node image attachments use
  `node plugin-effect add/update/remove/list` (params keyframed through
  `plugin_effect.<index>.<param>` generic scalar/bool/color/vec2/vec3/vec4
  channels, padding 0..=1024, bounded scratch-region host on CPU and GPU without full
  fallback, state cached per node/effect, HTML export `effect.plugin` raster
  fallback); legacy v2 stays
  supported. Suite entries accept
  nested v2 or v3 manifests plus optional safe relative `path` (max 256 bytes,
  default `""`, no `..`/backslashes/absolute prefixes). `render start
  --effect-plugin` is session-required and works with `--split` (applied once
  in the parent after merging raw frames so custom dimensions work);
  `--effect-preset`, typed/animated `--effect-params`, and
  `--effect-input NAME=PATH` apply v3 effects. Custom-output renders encode
  single-frame stills at plugin output dimensions, require identical final
  frame dimensions for multi-frame formats (varying sizes fail typed
  `invalid_state`), keep prev/next inputs raw source-sized, report final
  `width`/`height` in real summaries, and report planned/source dimensions in
  `--dry-run` (which validates plugin/params/preset/inputs).

## Agent workflows (`workflow`, M37 P0, ADR 0043)

`ninocut workflow validate|run|status|resume` is a bounded, deterministic,
checkpointed runner for multi-step NinoCut work. It is not a general-purpose
job system or a shell: v1 executes only an explicit allowlist of NinoCut CLI
operations via direct current-executable spawn (no shell, no PATH lookup of
arbitrary programs, no arbitrary external/network/install/update/uninstall,
audio-AI, plugin/font management, session, daemon, hidden `__updater`, or
nested `workflow` commands).

```pwsh
ninocut workflow validate .\work\flow.json --json
ninocut workflow run .\work\flow.json --run-id validate-and-patch --project .\work\demo\project.json --session-id <ID> --json
ninocut workflow status --project .\work\demo\project.json --session-id <ID> --json
ninocut workflow status validate-and-patch --project .\work\demo\project.json --session-id <ID> --json
ninocut workflow resume validate-and-patch --project .\work\demo\project.json --session-id <ID> --json
```

- **Definition (`ninocut.workflow/v1`, `schemas/workflow.schema.json`):**
  strict closed JSON object with `schema`, `id`, `name`, optional
  `description`, and ordered `steps` (1..=64). Each step has unique stable
  `id`, explicit `command` argv array (no executable name; 1..=32 tokens;
  each <=1024 bytes; argv total <=4096 bytes), optional `depends_on` (unique,
  existing, self/cycle rejected; max 64), optional `retry.max_attempts`
  (1..=5, default 1), and optional `capture_output` (boolean, default false).
  Unknown fields are rejected; workflow file <=256 KiB; workflow id <=48 and
  step id <=64 characters `[A-Za-z0-9][A-Za-z0-9._-]*` without `..`; name
  <=128 chars; description <=512 chars. Definition validation fails typed
  `invalid_argument` with field/step context before anything runs.
- **Deterministic order:** Kahn topological order, choosing the lowest
  definition index among ready steps at each step (stable definition order
  among simultaneously ready steps). `workflow validate` reports `order`.
- **Allowlist** (canonical CLI paths): `project.validate`,
  `project.context`, `project.info`, `project.doctor`,
  `project.patch.apply`, `node.list`, `node.show`, `node.bounds`,
  `node.tree`, `node.query`, `node.create`, `node.update`, `node.delete`,
  `node.duplicate`, `node.reparent`, `node.reorder`, `render.start`,
  `capture`, `inspect`, `audio.synth`, `audio.analyze`, `audio.compose`,
  `audio.master`. Raw step argv is parsed with the real clap surface and may
  not include reserved global/context flags (`--json`, `--session-id`,
  `--project`, `--get-skills`, `--dir`, help/version), `--`, or
  non-allowlisted commands. `validate` is read-only and session-independent.
- **Execution:** each step runs the current `ninocut` executable directly with
  explicit argv, no shell, `stdin` null, piped drained stdout/stderr capped at
  1 MiB/64 KiB stored, working directory set to the active session folder
  (relative file arguments resolve there). The engine injects
  `--session-id <active ID>`, `--json`, and the resolved workflow project:
  `--project <file>` for project-scoped commands, positional project for
  `render start`. Project context is the project passed to `workflow run`
  (`--project` or the session's open project); project-scoped steps therefore
  act on that project. No parameters/substitution/data piping, conditionals,
  loops, or additional commands exist in v1; steps pass explicit file/path
  arguments and captured envelopes are for inspection only.
- **Checks/checkpoints:** run/resume require an active session and resolved
  project; `workflow run FILE` requires `FILE` inside the session folder and
  copies its relative path into the checkpoint. State is
  `<project folder>/.ninocut/workflows/<run_id>.json`
  (`ninocut.workflow.checkpoint/v1`,
  `schemas/workflow-checkpoint.schema.json`), capped at 2 MiB; read/write
  rejects symlinks, escapes, and non-regular files. Run ids are 1..=64 chars
  in the session-id grammar; if omitted the run id is deterministic
  `<workflow.id>-<first 12 hex of raw workflow SHA-256>`. Existing run ids fail
  typed `invalid_state` (`context.kind=run_exists`); use resume. Checkpoints
  contain no wall-clock timestamps or random values and store
  `schema`, `run_id`, `workflow_id`, `workflow_name`, `workflow_schema`,
  `workflow_hash` (SHA-256 of raw workflow bytes), `workflow_path`/ `project`
  (session-folder-relative), `status` (`running|failed|succeeded`),
  `resume_count`, `limits`, and definition-order `steps` with
  `id`, declared `command`, `depends_on`, `capture_output`, `max_attempts`,
  `status` (`pending|running|succeeded|failed`), `attempts`, `exit_code`,
  `error` (`code/message/message_truncated`), `attempt_errors` (one per failed
  attempt: `attempt/exit_code/code/message/message_truncated`), and `output`.
  Output summary always records stdout/stderr byte counts and truncation
  flags; `capture_output:true` additionally captures the final attempt's
  `ninocut.cli/v1` envelope when compact JSON <=4096 bytes, otherwise records
  `envelope:null`, `envelope_truncated:true`, and `envelope_bytes` if known.
  Error messages are truncated to 1024 bytes.
- **Atomicity/status:** every attempt transition is atomically persisted
  (create-new temp sibling + fsync + rename + exact readback) before spawning
  and after completion; initial run state is written before the first step.
  Per-step writes mean crashes leave the last complete checkpoint; a
  `running`/interrupted step is re-run on resume. `workflow status` is
  read-only: with `RUN_ID` returns the exact checkpoint; without it returns
  `schema: "ninocut.workflow.runs/v1"` summaries sorted by run id, bounded to
  128 checkpoint files / 16 MiB aggregate, skipping invalid entries with
  `skipped` and setting `truncated` when capped. Run/resume/status return the
  checkpoint (`schema`, `data`); validate returns
  `ninocut.workflow.validation/v1` with allowlist, order, and limits.
- **Retries/failure:** failed attempts retry immediately up to
  `max_attempts` (no sleeps/backoff/wall-clock). First unrecoverable failure
  marks that step and the workflow `failed` and stops; later steps remain
  `pending` with attempts 0. Run/resume still emit a success envelope with the
  persisted checkpoint when the workflow outcome is `failed`; engine,
  validation, and IO errors use the normal failure envelope. Child exit,
  spawn/wait failure is a step failure; child error-envelope codes/messages
  are recorded when stdout is not truncated.
- **Resume:** accepts only `failed` or `running` (interrupted; `running` is
  allowed for a checkpoint whose run is considered interrupted) and rejects
  `succeeded` (`invalid_state`, `context.kind=run_already_succeeded`). It
  reloads the workflow from the checkpoint's relative path, verifies raw
  SHA-256 against `workflow_hash` (any byte change fails typed
  `invalid_state`/`workflow_changed`, missing file `not_found`/`workflow_missing`, no
  write), re-validates the definition, project binding, and that checkpoint
  steps match definition fields and succeeded dependencies. It increments
  `resume_count`, resets every non-succeeded step (pending/failed/running) to
  `pending` with attempts=0/error/attempt_errors/output/exit cleared,
  preserves succeeded steps verbatim (never re-executed), persists running
  state, and continues deterministic order. Workflow raw bytes may not change
  between run and resume (hash mismatch); external state a step depends on
  (files/project) may change to make the failure recoverable.
- **Limits:** allowlisted NinoCut commands only (no external programs/shell,
  install/update/uninstall/plugin/font/session/daemon/network workflow steps);
  stop-on-failure DAG with no conditional/loop/repair graph or inputs/data
  piping; no wall-clock scheduling/backoff/timeout (a hung child blocks until
  externally interrupted); local run id has no OS lock (existence check and
  checkpoint updates can race; do not run the same run id concurrently);
  checkpoints are local to the project folder (no cross-machine sync,
  migration, watching, or workflow file edits after run start); status list
  caps as above; nested workflow execution is rejected.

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
