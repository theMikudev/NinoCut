---
name: ninocut-visual-inspection
description: Verify NinoCut frames and timelines with metadata, sampled animation values (inspect --values and animation evaluate), filtered node queries, font list/text measure, codec probing with info metadata, JPEG/Ogg conversion checks, reference SSIM/PSNR comparisons, storyboard contact sheets, evidence packs, audio/timeline stats (WAV/MP3/FLAC/Ogg/containers), validation stats, and checkpoints.
---

# NinoCut Visual Inspection

Inspection commands require an active session from
`ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` and keep outputs inside the session folder. Use
`--json` and parse the single envelope. Discover flags with
`capabilities --json [COMMAND]` (including `aliases` metadata) rather than
probing. Global non-mutating helpers: `font list`, `text measure`, and
`codec capabilities --json`; codec formats/limits/render outputs are also
documented in `docs/codecs.md`.

## Frame, timeline, and sampled-value checks

```pwsh
# metadata for one frame
ninocut inspect --session-id <ID> --frame 120 --backend cpu --json

# metadata for every frame in a range (START:END, end-exclusive)
ninocut inspect --session-id <ID> --timeline 0:300 --backend cpu --json

# add sampled animation values per node/channel at a frame
ninocut inspect --session-id <ID> --frame 30 --values --backend cpu --json

# inspect measured/animated bounds and effective properties for one node
ninocut node show title --frame 30 --session-id <ID> --json
ninocut node bounds title --frame 30 --session-id <ID> --json

# exact sampled values for one node (or one clip) without rendering
ninocut animation evaluate title --frame 30 --session-id <ID> --json
ninocut animation evaluate title --clip intro --frame 10 --path opacity --session-id <ID> --json
```

`animation evaluate NODE [--clip ID] [--path PATH] [--frame N|--time TIME]
[--fps RATE] [--project FILE]` is session-scoped and non-mutating. Without
`--clip` it evaluates the node's active scene animation at the timeline
frame/time (default frame 0, project fps); with `--clip` it evaluates that clip
over the inclusive timeline range `[start, start+duration]` and reports
`active: false` with empty values outside it. Keyframes are clip-relative, so
values are sampled at `timeline_time - clip.start`; the payload includes node,
animated flag, frame/time, clip/active metadata, and values keyed by canonical
property path.

The frame report includes dimensions, alpha statistics, mean luma, perceptual
hash, and render warnings; a timeline report contains metadata for every frame
in the range. `--frame N --values` adds sampled animation values per
node/channel at that frame (same deterministic evaluation as rendering).
`--fps RATE` overrides the project frame rate. Use `--backend cpu` for
deterministic reference checks; `auto`/`gpu` may report `gpu_cpu_fallback`.

Filtered structural/value inspection with `node query` (M24):

```pwsh
ninocut node query --kind text --frame 30 --fps 30 --session-id <ID> --json
ninocut node query --root --visible true --animated true --session-id <ID> --json
ninocut node query --parent root --name-contains card --has-masks true --has-effects true --session-id <ID> --json
```

`node query` supports `--kind`, `--parent ID` or `--root`, `--name-contains`,
`--visible BOOL`, `--animated BOOL`, `--has-masks BOOL`, `--has-effects BOOL`,
and `--frame N --fps RATE`; it returns a deterministic preorder list with
bounds, effective state, and `text_metrics` for text nodes. Use it to plan
inspections instead of filtering `node list` manually.

## Storyboard contact sheets (no custom sheet scripts)

```pwsh
ninocut inspect --session-id <ID> --timeline 0:300 --sheet .\storyboard --step 15 --columns 5 --cell-width 320 --cell-height 180 --backend cpu --json
```

`inspect --timeline START:END --sheet DIR [--step N] [--columns N]
[--cell-width PX] [--cell-height PX]` writes a contact-sheet PNG plus a JSON
manifest (storyboard) using `ninocut-verify`. The manifest maps frames to grid
cells and output paths; read it for frame order and metadata. Use this instead
of writing custom image-grid scripts. Keep DIR inside the session folder.

## Reference comparison

Render or supply a reference PNG, then compare like with like (same backend,
dimensions, fps, assets, fonts, and build):

```pwsh
ninocut inspect --session-id <ID> --frame 0 --reference reference.png --backend cpu --json
ninocut inspect --session-id <ID> --frame 0 --reference reference.png --output report.json --backend cpu --json
```

The report contains global and windowed SSIM (1.0 = identical), RGB PSNR
(absent for identical frames), perceptual hashes with Hamming distance, and
per-pixel difference stats. `--output FILE` writes the same JSON report to disk.
MP4, WebM, Matroska, AVI, and PNG references are decoded with native Rust codecs;
unsupported reference containers return a typed error.

## Evidence packs

```pwsh
ninocut inspect --session-id <ID> --frame 0 --evidence .\evidence --backend cpu --json
ninocut inspect --session-id <ID> --timeline 0:60 --evidence .\evidence --backend cpu --json
```

Technical checks run against the real scene. A pack contains `evidence.json`,
`frame.png`, up to 64 issue crops with sanitized names, optional
`difference.png`, metrics, and relative links. Use the manifest's issue IDs and
bounds to give a vision model only the relevant crops.

## Project validation and audio/timeline inspection

```pwsh
ninocut project validate --stats --session-id <ID> --json
ninocut timeline audio --session-id <ID> --json
ninocut audio analyze .\whoosh.wav --session-id <ID> --json
```

- `project validate` reports diagnostics errors/warnings and reports unused
  assets as warnings; `--stats` adds nodes/roots/depth, animation counts
  (clips/channels/keyframes/modifiers), asset counts (missing/unused),
  inactive/effective visibility, and per-frame active node counts for timelines.
  Asset extensions (M25): `png`, `gif`, `webp`, `jpg`, `jpeg`, `glb`, `gltf`,
  `mp4`, `webm`, `avi`, `wav`, `mp3`, `flac`, `ogg`, `opus`.
- `timeline audio` reports audio tracks/clips (asset availability, gain, pan,
  solo, mute, fades, unsupported speed warnings), mix peak/RMS/integrated
  LUFS/clipping, and warnings. Pan is linear balance, fades are linear, mix
  clamps ±1, speed ≠ 1 is skipped with `timeline_audio_speed`. Audio assets may
  be WAV/MP3/FLAC/Ogg Opus/Vorbis.
- `audio analyze <FILE>` accepts WAV, MP3, FLAC, and Ogg Opus/Vorbis plus
  decoded audio streams from MP4, AVI, WebM, and Matroska containers. It
  reports sample rate/channels/duration, peak/RMS dBFS, integrated LUFS
  (BS.1770-style gated; null if <400 ms or silent), clipped sample count, and
  clipping flag.
- Render `--normalize-audio --target-lufs -14` is deterministic gain + -1 dBFS
  peak ceiling, not a dynamic limiter; AAC can raise peak ≈0.15 dB, so leave
  headroom.

## Structural inspection

```pwsh
ninocut project info --session-id <ID> --json
ninocut node tree --node root --session-id <ID> --json
ninocut node list --session-id <ID> --json
ninocut animation clip list --session-id <ID> --json
ninocut animation clip show card pulse --session-id <ID> --json
ninocut timeline info --session-id <ID> --json
ninocut asset info logo --session-id <ID> --json
ninocut project export-html --session-id <ID> --frame 45 --fps 30 --backend cpu --output .\frame-045.html --json
```

Codec/asset inspection: `codec probe` recognizes png, png-sequence, gif, webp,
jpeg, wav, avi, mp4, mp3, flac, ogg, webm, matroska, and unknown (unknown files
are reported as `unknown` by probe), and adds an additive `info` object with
container, width/height, frame rate/count, duration, has_video/has_audio,
audio sample rate/channels/sample frames/duration, and optional codec labels
(absent/null when not derivable). `codec capabilities` (global, no session)
reports supported formats including JPEG/Ogg Opus/Ogg Vorbis decode-only,
encode/decode availability, limits, and `render_outputs` including
`.jpg`/`.jpeg`. `codec frames` decodes GIF/WebP/JPEG/AVI/MP4/WebM (Matroska
subset) to PNG frames for inspection (JPEG -> one frame; audio-only Ogg is
not applicable and returns a typed error). Asset extensions include png, gif,
webp, jpg, jpeg, glb, gltf, mp4, webm, avi, wav, mp3, flac, ogg, opus;
GIF/WebP/JPEG assets decode as first/still-frame images, MP3/FLAC/Ogg
Opus/Vorbis as timeline/analysis audio. Render outputs can be `.mp4`
(H.264/AAC or PCM), `.png` (one frame), `.jpg`/`.jpeg` (one JPEG still frame),
`.webm` (VP9/Opus or silent VP9, single-process), `.gif` (animated, silent),
or `.webp` (single-frame lossless); use `render start --dry-run` to validate a
plan (`dry_run: true`, `warnings` empty on a valid plan; invalid combinations
fail typed, no writes) and read `format`/`video_codec`/`audio_codec` in render
summaries. New M25 codec helpers `codec jpeg`, `codec ogg`, and `codec
convert` (session-scoped atomic) produce JPEG/Ogg/WAV/MP3/FLAC/PNG/WebP
outputs for inspection; `font list --contains TEXT` and `text measure ...`
(global, non-mutating) inspect font families and text layout/box/bounds/
warnings without rendering.

`project export-html` exports the complete evaluated frame as inert standalone
HTML with per-node parity metadata and comments (current sampled values,
evaluated transforms, clips/keyframes/easing, masks/gradients/effects, timeline
overlay metadata); see the `html-scenes` skill. It is for reading a frame's
objects/styles/animations, not a browser pixel-parity guarantee.

## Checkpoints

```pwsh
ninocut checkpoint create --session-id <ID> --label before-grade --json
ninocut checkpoint list --session-id <ID> --json
ninocut checkpoint compare --session-id <ID> <id-a> <id-b> --json
ninocut checkpoint restore --session-id <ID> <id> --json
```

Checkpoints are hash-verified scene snapshots. Restoring rewrites the project
scene (or scene file) only after the snapshot hash validates. They are the only
history mechanism; no separate history format exists.

## Rules

- Compare like with like: same backend, dimensions, frame rate, assets, and
  font bytes. Pin `NINOCUT_FONTS` for reproducible typography; check
  `status --json` for `fonts` (`source`, `faces`/`face_count`,
  `families`/`family_count`, `family_names`, `ninocut_fonts`, `sources`, and
  optional `error`), `font list --contains TEXT` for real families, and `text
  measure` for layout/box/bounds/warnings without rasterizing. An invalid
  explicit `NINOCUT_FONTS` directory makes render/inspect/`font list` fail typed
  `invalid_argument` while `status` reports `fonts.error`.
- Treat a render warning as a defect unless the limitation is explicitly
  accepted and documented. Warning codes include text `missing_font`,
  `missing_glyph`, `text_truncated`, missing asset warnings, and
  `gpu_cpu_fallback`. `render start --strict-warnings` (alias
  `--fail-on-warning`) fails typed with warnings and does not leave incomplete
  output. Check render warnings and `encoding`/`audio`/split/limiter reports
  for the selected format.
- Do not claim visual quality from a single thumbnail; inspect multiple frames,
  transitions, alpha, bounds, and out-of-bounds content, plus contact sheet and
  sampled values where motion is involved.
- After external `project.json` edits, run `project validate --stats` and
  re-inspect/render; the in-memory frame cache is keyed by content hashes, not
  a claim about external reloads.
- Stop sessions with `session stop --id <ID>` to flush the watcher save.
- Exit codes: 0 success, 2 invalid_argument (flags/values, codec decode/
  encode/limit errors, render codec unsupported), 10 not_implemented (stubs,
  codec-command unsupported formats/codecs/Vorbis encode), 20 not_found
  (missing entities, unknown/inactive session ID), 30 invalid_state (missing
  session flag/outside-folder/conflicting state), 40 I/O, 50 internal (including
  render encode failures). Read the envelope's `error`/`warnings`.
