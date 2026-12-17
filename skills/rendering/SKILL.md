---
name: ninocut-rendering
description: Render NinoCut projects to PNG/MP4 with the correct backend, quality/bitrate/encoding controls, strict warnings, audio normalization, split workers, font environment, bounded-effect performance guidance, frame cache, and resource limiter behavior.
---

# NinoCut Rendering

Every render/capture/inspect command requires an active session from
`ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` on every command and keep outputs inside the session
folder. Discover exact flags with `capabilities --json render.start`.

## Core render commands

```pwsh
# one PNG frame (exactly one frame required)
ninocut render start scene.json --session-id <ID> --output frame.png --frame 0 --backend cpu --json

# MP4 range (START:END end-exclusive), project fps used unless --fps overrides
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --fps 30000/1001 --quality preview --json

# external PCM16 WAV soundtrack (replaces automatic timeline audio mix)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --audio soundtrack.wav --json

# strict final render with audio loudness normalization
ninocut render start --session-id <ID> --output final.mp4 --frames 0:600 --fps 30 --quality final --strict-warnings --normalize-audio --target-lufs -14 --json

# two worker processes, merged in frame order
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --quality preview --json

# assign known adapters to split GPU workers (names or indices)
$env:NINOCUT_GPU_DEVICES="NVIDIA RTX 5060 Ti,NVIDIA RTX 4090"
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --backend gpu --json

ninocut capture --session-id <ID> --project scene.json --frame 0 --output .\frames --backend cpu --json
ninocut inspect --session-id <ID> --frame 0 --values --backend cpu --json
```

Supported render outputs are `.png` (single frame) and `.mp4` (frame range;
native H.264 + AAC when audio is present, atomic publish). Other extensions are
rejected with an invalid-argument error. Frame ranges are `START:END`,
end-exclusive; frame indices are zero-based. `--fps` accepts integers or
rationals. `--width`/`--height` override output dimensions (one given keeps
aspect ratio). `render stop` / `render status` manage render jobs (session
required).

## Backends and what is rendered

- `--backend cpu` is the deterministic reference: CPU handles gradients, masks,
  text, effects, paths, images, HTML, animation, and timeline audio.
- `--backend auto` uses wgpu when available; `--backend gpu` requests GPU.
  When the GPU path meets content it does not implement natively (for example
  native gradients/masks/effects), it renders that work on the CPU reference and
  reports `gpu_cpu_fallback` in `warnings`. Always read warnings; use `cpu` for
  pixel-parity claims and reference comparisons.
- Rendered: groups, rects/rounded corners, ellipses, vector paths, images,
  text, native linear/radial gradients, node masks, static HTML
  backgrounds/text, transforms, opacity, blend modes, blur/shadow/glow/color
  adjust, all animation paths (including typed `style.*`, `size`,
  `corner_radius`, `stroke.*`) and channel modifiers, PNG alpha, and
  deterministic 48 kHz stereo timeline audio mixing.
- Not native browser parity: HTML CSS transforms/animations are documented
  subsets; embedded JavaScript was removed; 3D Mesh3D composites as an image
  layer; see `html-scenes` and `3d-scenes` skills for limits and warnings.

## Quality, bitrate, encoding, warnings, and audio

| Flag | Behavior |
| --- | --- |
| `--quality final|preview|draft` | Preset for resolution scale and native video/audio quality (table below) |
| `--video-quality 1..=100` | Overrides native H.264 quality; higher = better/larger. Native QP = 51 - floor(quality*50/100) (100→1, 85→9, 60→21, 40→31) |
| `--audio-bitrate <KBPS>` | Overrides AAC bitrate; codec-validated (invalid values fail typed) |
| `--encoding-preset web|balanced|high` | Encoder size/fidelity tradeoff: `web` = smaller files, `balanced` = general, `high` = higher fidelity/larger. Inspect `render start --help` or `capabilities --json render.start` for the exact default/help metadata. |
| `--strict-warnings` / `--fail-on-warning` | Any render warning fails the command with a non-zero typed error that carries the warnings; incomplete output is removed |
| `--normalize-audio` | Deterministic LUFS-targeted gain normalization of the audio before AAC encode |
| `--target-lufs <LUFS>` | Target integrated loudness, default `-14`; peak ceiling is `-1 dBFS` |
| `--audio WAV` | External PCM16 WAV soundtrack; replaces the automatic timeline audio mix for MP4 |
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
corresponding preset values.

**File size expectations**: final-quality native H.264 baseline is
high-bitrate. A 1080p60 10-second final render can be on the order of
100+ Mbit/s (roughly 125 MB or more; a very large MP4). Reduce size with
`--quality preview` (4× fewer pixels) or `draft` (16× fewer pixels),
`--video-quality 50..70`, `--encoding-preset web`, and lower
`--audio-bitrate`. Preview drafts before final renders.

**Audio warnings and normalization**:
- Render reports audio analysis/clipping warnings. Evaluate mixes first with
  `timeline audio --session-id <ID> --json` (peak/RMS/integrated LUFS/clipping
  and track/clip warnings).
- `--normalize-audio --target-lufs -14` is deterministic **gain + peak ceiling**
  (ceiling fixed at -1 dBFS), not a dynamic multiband limiter or compressor:
  it computes scalar gain to the target, caps it to keep the peak at/below the
  ceiling, and clamps. Silent or shorter-than-one-analysis-block audio has no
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

`--split N` (2–32) spawns N worker processes, each rendering a frame range;
frames are merged in order into the final MP4. Requirements/behavior:

- MP4 output only; at least N frames in the range; cannot combine with
  `--clip` or `--effect-plugin`.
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
black is linear 0.2 → ≈ **#7c7c7c (~50% sRGB brightness)**, not 20%;
0.16 linear ≈ **#6f6f6f** and looks like a gray wash. Other examples:
0.05→≈#3f3f3f, 0.10→≈#595959, 0.25→≈#898989, 0.50→≈#bcbcbc,
0.75→≈#e1e1e1; black→white gradient midpoint ≈#bcbcbc. Use explicit dark hex
colors or lower alpha.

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
  `assets/fonts/`) and an embedded OFL Noto fallback.
- `NINOCUT_FONTS=<dir>` overrides the source: loads that directory plus the
  embedded fallback; an invalid explicit path fails typed. `--help` documents
  the variable.
- `status --json` includes `fonts` with `source`, `face_count`,
  `family_count`, and `ninocut_fonts`.
- Font families accept comma-separated fallback lists and weight-suffix aliases
  (`"Orbitron Black"` → Orbitron 900, `"Barlow Condensed Bold"` → Barlow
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

## Output contract and exit codes

Parse exactly one `ninocut.cli/v1` JSON envelope from stdout. Exit codes:
`0` success, `2` usage/invalid argument, `10` not_implemented, `20` not
found, `30` invalid state (including missing/out-of-folder session), `40`
I/O, `50` internal. Strict-warning failures return a non-zero typed error
envelope with the warnings and no incomplete output.

Use `inspect` for verification: frame/timeline metadata, `--reference` for
SSIM/PSNR/pHash, `--values` for sampled animation values, `--sheet DIR` for a
storyboard contact sheet + manifest, and `--evidence DIR` for an evidence pack.
See the `visual-inspection` skill.
