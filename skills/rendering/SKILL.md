---
name: ninocut-rendering
description: Render NinoCut projects to PNG/JPEG/MP4/WebM/GIF/WebP with the correct backend, codec limits, dry-run planning, quality/bitrate/encoding controls, strict warnings, audio normalization, split workers, font environment, bounded-effect performance guidance, frame cache, and resource limiter behavior.
---

# NinoCut Rendering

Every render/capture/inspect command requires an active session from
`ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` on every command and keep outputs inside the session
folder. Discover exact flags with `capabilities --json render.start`;
`codec capabilities --json` is global (no session) and describes formats,
encode/decode availability, limits, and supported render outputs. Full codec
details live in `docs/codecs.md`.

## Core render commands

```pwsh
# validate without writing media or creating directories (plan has dry_run: true)
ninocut render start --session-id <ID> --output final.mp4 --frames 0:300 --fps 30 --backend cpu --dry-run --json

# one PNG frame (exactly one frame required)
ninocut render start scene.json --session-id <ID> --output frame.png --frame 0 --backend cpu --json

# MP4 range (START:END end-exclusive), project fps unless --fps overrides
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --fps 30000/1001 --quality preview --json

# WebM VP9/Opus (single-process; silent VP9 when no audio is present)
ninocut render start --session-id <ID> --output out.webm --frames 0:300 --fps 30 --backend cpu --json

# animated GIF (loop infinite, silent, no explicit audio/normalize/split)
ninocut render start --session-id <ID> --output out.gif --frames 0:60 --fps 15 --quality preview --backend cpu --json

# single-frame lossless WebP
ninocut render start --session-id <ID> --output frame.webp --frame 0 --backend cpu --json

# single-frame JPEG still (quality from --video-quality when given, default 85)
ninocut render start --session-id <ID> --output frame.jpg --frame 0 --video-quality 85 --backend cpu --json

# external PCM16 WAV soundtrack (replaces automatic timeline audio mix for MP4)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --audio soundtrack.wav --json

# strict final render with audio loudness normalization
ninocut render start --session-id <ID> --output final.mp4 --frames 0:600 --fps 30 --quality final --strict-warnings --normalize-audio --target-lufs -14 --json

# two worker processes, merged in frame order (MP4 only)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --quality preview --json

# assign known adapters to split GPU workers (names or indices)
$env:NINOCUT_GPU_DEVICES="NVIDIA RTX 5060 Ti,NVIDIA RTX 4090"
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --backend gpu --json

ninocut capture --session-id <ID> --project scene.json --frame 0 --output .\frames --backend cpu --json
ninocut inspect --session-id <ID> --frame 0 --values --backend cpu --json
```

### Supported render formats

The output extension selects the format; unsupported combinations fail typed
with `invalid_argument` instead of silently changing format. Frame ranges are
`START:END`, end-exclusive; indices are zero-based; `--fps` accepts integers or
rationals; `--width`/`--height` override dimensions (one given keeps aspect).
`render stop` / `render status` manage render jobs (session required).

| Extension | Frames | Video / audio | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame | H.264 with AAC-LC audio (or PCM) | `--split` allowed (2-32 workers); `--audio WAV`, `--normalize-audio`, `--target-lufs`, `--video-quality`, `--audio-bitrate`, `--encoding-preset` |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio; no split |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | Rejects ranges and audio; no split; `--video-quality 1..=100` controls JPEG quality when given, otherwise the resolved encoding default/preset applies (default 85; see `encoding.video_quality`) |
| `.webm` | range or single frame | VP9 + Opus audio, or silent VP9 | Single-process only; `--split` rejected; resolved audio/video encoding is reported in `encoding` |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit `--audio`, `--normalize-audio`, `--audio-bitrate`, and `--split`; GIF alpha threshold (128) and quantized palette apply; loop extension is infinite |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; rejects `--audio`, `--normalize-audio`, `--audio-bitrate`, and `--split` |

`RenderSummary` includes `format`, `video_codec`, and `audio_codec` alongside
`output`, optional `clip`, `frames`, `width`, `height`, `fps` (rational
string), `backend`, `warnings`, optional split metadata (`split_jobs`,
`split_chunks`, `split_workers`, `split_devices`), optional `limiter`,
`encoding`, and optional `audio` (audio source/analysis/normalization). Silent
outputs have no audio codec/audio block. For WebM, treat the `encoding` block
as the authoritative mapping of requested audio bitrate/preset/quality to the
actual VP9/Opus encoding settings.

### `--dry-run` planning

`render start --dry-run` validates the session, project, frame range, output
format, audio plan, encoding options, and fonts (including `NINOCUT_FONTS`
errors), then returns the planned resolution, fps, frame count, output
extension/codecs, encoding plan, audio plan, font source, and `warnings` (empty for a valid plan; invalid format/flag/audio combinations
fail typed) with `dry_run: true`. It writes no media and creates no output
directories. Use it before expensive renders and in CI/agent loops to catch
unsupported format/flag/audio combinations without trial and error.

## Backends and what is rendered

- `--backend cpu` is the deterministic reference: CPU handles gradients, masks,
  text, effects, paths, images (PNG/GIF/WebP/JPEG still frame), HTML,
  animation, and timeline audio.
- `--backend auto` uses wgpu when available; `--backend gpu` requests GPU.
  When the GPU path meets content it does not implement natively (for example
  native gradients/masks/effects), it renders that work on the CPU reference and
  reports `gpu_cpu_fallback` in `warnings`. Always read warnings; use `cpu` for
  pixel-parity claims and reference comparisons.
- Rendered: groups, rects/rounded corners, ellipses, vector paths, images,
  text, native linear/radial gradients, node masks, static HTML
  backgrounds/text, transforms, opacity, blend modes, blur/shadow/glow/color
  adjust, all animation paths (including typed `style.*`, `size`,
  `corner_radius`, `stroke.*`), channel modifiers, PNG alpha, and deterministic
  48 kHz stereo timeline audio mixing (WAV/MP3/FLAC/Ogg Opus/Vorbis assets).
- Not native browser parity: HTML CSS transforms/animations are documented
  subsets; embedded JavaScript was removed; 3D Mesh3D composites as an image
  layer; see `html-scenes` and `3d-scenes` skills for limits and warnings.

## Quality, bitrate, encoding, warnings, and audio

| Flag | Behavior |
| --- | --- |
| `--quality final|preview|draft` | Preset for resolution scale and native video/audio quality (table below) |
| `--video-quality 1..=100` | Overrides native H.264 quality (higher = better/larger; QP = 51 - floor(quality*50/100), e.g. 85->9, 60->21, 40->31, 100->1) and JPEG quality for `.jpg`/`.jpeg` output (used directly; otherwise resolved encoding default/preset applies, default 85) |
| `--audio-bitrate <KBPS>` | Overrides AAC bitrate; valid range 16..=192 kbps (`invalid_argument` outside range) |
| `--encoding-preset web|balanced|high` | Exact preset mapping `(video quality, AAC kbps)`: `web` = (55, 96), `balanced` = (70, 128), `high` = (85, 168). Explicit `--video-quality`/`--audio-bitrate` override the corresponding preset value. |
| `--dry-run` | Validate and return plan with `dry_run: true` and `warnings` (empty for a valid plan; invalid combinations fail typed); no writes, no output directories |
| `--strict-warnings` / `--fail-on-warning` | Any render warning fails with a non-zero typed error carrying the warnings; incomplete output is removed/never published |
| `--normalize-audio` | Deterministic LUFS-targeted gain normalization before audio encode (MP4 AAC or WebM Opus; rejected for GIF/WebP silent outputs) |
| `--target-lufs <LUFS>` | Target integrated loudness, default `-14` (valid -70..=-5); peak ceiling is `-1 dBFS` |
| `--audio WAV` | External PCM16 WAV soundtrack; replaces the automatic timeline audio mix for MP4 or WebM (rejected for GIF/PNG/JPEG/WebP) |
| `--clip ID` | Render one timeline clip (relative range within clip); incompatible with `--split` |
| `--effect-plugin ID [--effect-params JSON]` | Apply an installed WASM effect plugin per frame; incompatible with `--split` |

Quality preset maps in the native renderer:

| Preset | Scale | Native quality (H.264/AAC) | Default AAC bitrate* |
| --- | --- | --- | --- |
| `final` | 1.0 | 85 | 168 kbps |
| `preview` | 0.5 (half width/height) | 60 | 128 kbps |
| `draft` | 0.25 (quarter width/height) | 40 | 96 kbps |

*Without `--audio-bitrate`, native AAC bitrate = `32,000 + quality*1,600` bps
clamped to 32–256 kbps. `--video-quality` and `--audio-bitrate` override the
corresponding preset values; the `encoding` summary reports effective
`video_quality`, optional `audio_bitrate_kbps` (present when set by flag or
preset), and `preset`.

**Codec limits for render formats** (full matrix in `docs/codecs.md` and
`codec capabilities --json`): JPEG render output is a bounded still image
(single frame only; quality via `--video-quality`/resolved encoding); GIF
supports at most 4096 frames, 16,777,216 pixels per frame/screen, and 256 MiB
input/output; alpha is thresholded at 128 and colours are deterministically
quantized per frame. WebP render output is lossless still (single frame only),
while WebM uses native VP9 with optional 48 kHz Opus. MP3/FLAC/JPEG/Ogg are
asset/codec formats; MP3/FLAC/Ogg are not render extensions.

**File size expectations**: final-quality native H.264 baseline is
high-bitrate. A 1080p60 10-second final render can be on the order of
100+ Mbit/s (roughly 125 MB or more; a very large MP4). Reduce MP4 size with
`--quality preview` (4x fewer pixels) or `draft` (16x fewer pixels),
`--video-quality 50..70`, `--encoding-preset web`, and lower
`--audio-bitrate`. Preview drafts before final renders.

**Audio warnings and normalization**:
- Render reports audio analysis/clipping warnings. Evaluate mixes first with
  `timeline audio --session-id <ID> --json` (peak/RMS/integrated LUFS/clipping
  and track/clip warnings). Audio assets may be WAV, MP3, FLAC, or Ogg
  Opus/Vorbis; `audio analyze <FILE>` accepts WAV/MP3/FLAC/Ogg Opus/Vorbis and
  decoded audio from MP4/AVI/WebM/Matroska containers.
- `--normalize-audio --target-lufs -14` is deterministic **gain + peak ceiling**
  (ceiling fixed at -1 dBFS), not a dynamic multiband limiter or compressor:
  it computes scalar gain to the target, caps it to keep the peak at/below the
  ceiling, and clamps. It applies to MP4/WebM audio and is rejected for GIF/WebP
  silent outputs. Silent or shorter-than-one-analysis-block audio has no
  integrated loudness and is left unchanged.
- AAC encode/decode can raise decoded sample peaks by about **0.15 dB**. Leave
  headroom; the -1 dBFS ceiling plus a sensible target (default -14 LUFS) avoids
  clipping. Verify the encoded result with `timeline audio`/`audio analyze` and
  inspect for clipping warnings.

**Strict warnings**: use `--strict-warnings` for deliverables. When any warning
occurs (missing asset, text `missing_font`/`missing_glyph`/`text_truncated`,
`gpu_cpu_fallback`, audio clipping, unsupported feature, etc.) the command exits
non-zero with the typed error envelope containing the warnings, and no
incomplete output file is left behind. Fix warnings instead of ignoring them.

## Split rendering

`--split N` (2–32, alias `--split-jobs`) spawns N worker processes, each
rendering a frame range; frames are merged in order into the final MP4.
Requirements/behavior:

- MP4 output only; at least N frames in the range; cannot combine with
  `--clip` or `--effect-plugin`. WebM, GIF, WebP, PNG, and JPEG
  (`.jpg`/`.jpeg`) are single-process and reject `--split`.
- Workers honor `--quality preview|draft` scaling (no need to manually size
  around native scene size) and `--width`/`--height`.
- Each worker is a full render process with its own in-memory frame cache and
  limiter. Give workers enough RAM and CPU; do not over-subscribe.
- The render summary includes split metadata (`split_jobs`, `split_chunks`,
  `split_workers`, `split_devices`).
- `NINOCUT_GPU_DEVICES` assigns adapter names/indices to GPU split workers;
  workers without a matching adapter use the normal backend selection.

## Linear light warning

Compositing is linear light then encoded to sRGB. White at opacity 0.2 over
black is linear 0.2 -> approx **#7c7c7c (~50% sRGB brightness)**, not 20%;
0.16 linear approx **#6f6f6f** and looks like a gray wash. Other examples:
0.05 -> approx #3f3f3f, 0.10 -> approx #595959, 0.25 -> approx #898989,
0.50 -> approx #bcbcbc, 0.75 -> approx #e1e1e1; black->white gradient midpoint
approx #bcbcbc. Use explicit dark hex colors or lower alpha.

## Performance: verified behavior and guidance

CPU offscreen effects (blur, shadow, glow, color adjust) now operate on
**bounded regions** = content bounds + effect reach, rather than full
target-sized buffers; parity tests verify byte-identical output. CPU still
handles gradients, masks, text, and effects; GPU falls back with
`gpu_cpu_fallback` when needed.

| Situation | Basis | Guidance |
| --- | --- | --- |
| Small layer blur/glow/shadow/color adjust | Verified in code/tests (bounded region, byte-identical parity) | Cost tracks content bounds + reach, not full frame; still a pass per effect layer |
| GPU with gradients/masks/text/effects | Verified renderer behavior | Expect `gpu_cpu_fallback`; use `--backend cpu` for reference |
| 28 small glow layers | Guidance (no timing benchmark claimed here) | Replace decorative glows with radial gradient ellipses + `--blend-mode add`; reserve real glow for hero elements; merge layers; use `--split` with sufficient RAM/CPU |
| Full-frame large blur/glow | Guidance | Reach is target-sized; lower output resolution/`--quality preview|draft`; keep radius <= 128 px (larger clamps with warning) |
| Long multi-core render | Guidance | `--split N` parallelizes frame ranges; size N to CPU/RAM; each worker needs its own cache |
| Render slower under pressure | Verified limiter behavior | Auto limiter can lower threads/cache and add per-frame throttle delays; use `session start --no-limit` or adjust limits |

Do not invent timing numbers; measure on the target machine.

## Fonts

- The portable CLI automatically loads discovered system fonts plus bundled
  font directories (executable `fonts/`, parent `app/<version>/fonts/`, cwd
  `assets/fonts/`) and an embedded OFL Noto fallback. Default
  `status.fonts.source` is `system+bundled`.
- `NINOCUT_FONTS=<dir>` (non-empty) overrides the source: loads that directory
  plus the embedded fallback. Invalid explicit directories (missing, empty/no
  faces, load failure) make render/inspect/`font list` fail typed
  `invalid_argument` (exit 2); `status --json` still succeeds with
  `fonts.source: "NINOCUT_FONTS"` and `fonts.error` set. `--help` documents
  the variable.
- Before choosing families or boxes, run `font list --contains <TEXT> --json`
  (global, non-mutating: source, face/family counts, sorted filtered families,
  contains, ninocut_fonts, sources) and `text measure ... --json` (global: flags
  `--content`, `--font-family`, `--font-size`, `--font-weight`,
  `--line-height`, `--letter-spacing`, `--align`, `--max-width`,
  `--box-size auto|W,H`, `--anchor X,Y`, `--anchor-mode legacy|pivot`;
  returns layout, effective box, local_bounds, clipped line count, and
  TextWarning objects with `kind` missing_font/missing_glyph/truncated/clipped
  without rasterizing; a set `--max-width` is the auto box width).
- `status --json` includes `fonts` with `source`, `faces`, `face_count`,
  `families`, `family_count`, `family_names`, `ninocut_fonts`, `sources`, and
  optional `error`.
- Font families accept comma-separated fallback lists and weight-suffix aliases
  (`"Orbitron Black"` -> Orbitron 900, `"Barlow Condensed Bold"` -> Barlow
  Condensed 700 when exact family absent).
- Deterministic output needs identical font bytes (same machine/install or
  pinned `NINOCUT_FONTS` directory). Read text warnings `missing_font`,
  `missing_glyph`, and `text_truncated`; `--strict-warnings` fails on them.

## Frame cache (what actually governs invalidation)

- Each `SceneRenderer` instance owns an in-memory bounded LRU frame cache,
  default **256 MiB** of RGBA8 payload. `NINOCUT_FRAME_CACHE_BYTES`
  (environment, read at renderer construction) changes the budget; `0`
  disables caching; missing/invalid values use the default. There is no
  persistent disk frame cache.
- Cache keys include: scene content hash, asset-map content hash, frame index,
  rational fps (numerator/denominator), output width×height, effective backend,
  forced HTML interaction states, and timeline overlays (id, opacity bits,
  content hash prefix).
- Cache hits return the stored frame plus its warnings and effective backend.
  Partial/dirty renders are not cached; a dirty fallback to a full render may
  populate the cache.
- After external `project.json` edits, run `project validate --stats` and
  render again. Do not assume a cross-process or persistent cache invalidation
  beyond the content-hash key above.

## Sessions, watcher, and resource limiter

- The session watcher autosaves about every 3 seconds and on stop; finish with
  `session stop --id <ID>` so the final save flushes and the watcher exits.
  `session show/list` report `watcher_dead` if the watcher was killed.
- Auto resource limiter (default): samples RAM/CPU, limits threads, lowers the
  cache budget on memory pressure, and may add per-frame throttle delays (up to
  2 seconds). It changes render speed, not pixels or frame timing. Render
  responses include a `limiter` report (effective RAM, thread limit, throttle
  percent).
- `session start --no-limit` disables limits; `--limit-ram SIZE`,
  `--min-ram SIZE`, and `--sample-seconds N` configure them. `resources
  [--probe] [--frames START:END]` reports the global budget/split plan.

## Codec commands and assets (M24-M25)

Codec CLI commands (all session-scoped except global `codec capabilities`)
require `--session-id <ID>` and session-contained paths; outputs are atomic:

```pwsh
ninocut codec capabilities --json                    # global: formats/encode/decode/limits/render_outputs
ninocut codec probe .\media.ogg --session-id <ID> --json   # format + additive info metadata
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec jpeg .\frame.jpg .\frame.png --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound.wav --session-id <ID> --json
ninocut codec convert .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
```

- `codec jpeg <in> <out> [--quality 1..=100 default 85]`: PNG <-> JPEG still
  (extension selects direction; grayscale decode expands RGBA8; bounded
  dimensions/pixels/bytes). JPEG can also be rendered directly with
  `.jpg`/`.jpeg` output (one frame, silent).
- `codec ogg <in> <out> [--quality 1..=100 default 80]`: WAV -> Ogg Opus
  (`.ogg`/`.opus`, 48 kHz mono/stereo PCM16, deterministic) or Ogg
  Opus/Vorbis -> WAV. Vorbis encoding is not supported (decode is). Unknown Ogg
  codecs fail typed `unsupported`; `codec frames` rejects audio-only Ogg.
- `codec convert <in> <out> [--quality 1..=100] [--bitrate KBPS]`: image
  inputs PNG/JPEG/WebP/GIF (first frame) to PNG/JPEG/WebP targets; audio inputs
  WAV/MP3/FLAC/Ogg Opus/Vorbis to WAV/MP3/FLAC/Ogg Opus targets. Defaults:
  JPEG quality 85, Ogg Opus quality 80, MP3 bitrate 192 (32..=320).
  `--quality` only for JPEG/Ogg Opus targets, `--bitrate` only for MP3;
  inapplicable flags/unsupported pairs fail typed with no partial output.
- `codec gif <input-dir> <output.gif> [--fps RATE default 30] [--once]`:
  PNG sequence -> animated GIF (default infinite loop; `--once` plays once).
- `codec webp <input> <output>`: PNG -> lossless WebP still or WebP -> PNG
  (first frame). `codec mp3 <input> <output> [--bitrate KBPS default 192,
  range 32..=320]`: WAV <-> MP3 CBR (no gapless trim). `codec flac <input>
  <output>`: WAV <-> lossless PCM16 FLAC (mono/stereo 8-96 kHz, exact).
- `codec probe` recognizes PNG/PNG-sequence/GIF/WebP/JPEG/WAV/AVI/MP4/MP3/
  FLAC/Ogg/WebM/Matroska and adds `info` (container, dimensions, frame
  rate/count, duration, has_video/has_audio, audio sample rate/channels/sample
  frames/duration, optional codec labels). `codec frames` decodes
  GIF/WebP/JPEG/AVI/MP4/WebM (Matroska subset) to PNG frames (JPEG = one
  frame), with optional `--audio WAV` extraction.
- Asset extensions accepted by import/relink/validate: `png`, `gif`, `webp`,
  `jpg`, `jpeg`, `glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`, `mp3`, `flac`,
  `ogg`, `opus`. GIF/WebP/JPEG assets decode as first/still-frame images for
  image nodes/timeline image clips; MP3/FLAC/Ogg Opus/Vorbis are audio assets
  for timeline/`audio analyze`. See `docs/codecs.md`.

## Output contract and exit codes

Parse exactly one `ninocut.cli/v1` JSON envelope from stdout. Exit codes:
`0` success, `2` invalid_argument/usage (including codec decode/encode/limit
errors and render codec `unsupported`), `10` not_implemented (stubs and
codec-command `CodecError::unsupported`), `20` not_found (missing entities or
unknown/inactive session ID), `30` invalid_state (missing `--session-id`,
out-of-folder path, conflicting state), `40` I/O, `50` internal (including
render encode failures). Strict-warning failures return a non-zero typed error
envelope with the warnings and no incomplete output.

Use `inspect` for verification: frame/timeline metadata, `--reference` for
SSIM/PSNR/pHash, `--values` for sampled animation values, `--sheet DIR` for a
storyboard contact sheet + manifest, `--evidence DIR` for an evidence pack, and
`node query` for filtered bounds/effective state. See the `visual-inspection`
skill.