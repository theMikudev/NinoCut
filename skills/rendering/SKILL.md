---
name: ninocut-rendering
description: Render NinoCut projects to PNG/JPEG/MP4/WebM/GIF/WebP/MOV/OGV/IVF/HEVC with the correct backend, codec limits, dry-run planning, native temporal motion blur flags/scene settings/per-node opt-out, quality/bitrate/encoding/audio-effect-plugin controls, v3 custom-sized effect plugin output/bounds, strict warnings, linear normalization and dynamic mastering, all-format split workers, animated image assets, full 2D GPU parity including node plugin effects via bounded scratch readback/upload with region-sized dirty rendering, 3D GPU visibility counters, Linux lavapipe/Windows WARP CI, font/user-font environment, bounded-effect/partial-region performance guidance, frame cache, and resource limiter behavior.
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

# WebM VP9/Opus (default; split allowed; silent VP9 when no audio is present)
ninocut render start --session-id <ID> --output out.webm --frames 0:300 --fps 30 --backend cpu --json
# WebM AV1/Opus (V_AV1 + av1C; 8-bit 4:2:0 Main profile 0; optional Opus audio)
ninocut render start --session-id <ID> --output out-av1.webm --frames 0:300 --fps 30 --video-codec av1 --backend cpu --json
ninocut render start --session-id <ID> --output out.mkv --frames 0:300 --fps 30 --video-codec h264 --audio-codec aac --backend cpu --json
# MP4 AV1 (av01 + av1C + colr; optional AAC-LC/HE-AAC audio via --audio)
ninocut render start --session-id <ID> --output out-av1.mp4 --frames 0:300 --fps 30 --video-codec av1 --audio .\tone.wav --backend cpu --json

# animated GIF (loop infinite, silent; rejects audio/normalize/mastering flags; split allowed)
ninocut render start --session-id <ID> --output out.gif --frames 0:60 --fps 15 --quality preview --backend cpu --json

# single-frame lossless WebP
ninocut render start --session-id <ID> --output frame.webp --frame 0 --backend cpu --json

# single-frame JPEG still (quality from --video-quality when given, default 85)
ninocut render start --session-id <ID> --output frame.jpg --frame 0 --video-quality 85 --backend cpu --json

# external PCM16 WAV soundtrack (replaces automatic timeline audio mix for MP4)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --audio soundtrack.wav --json

# strict final render with linear audio loudness normalization (unchanged legacy path)
ninocut render start --session-id <ID> --output final.mp4 --frames 0:600 --fps 30 --quality final --strict-warnings --normalize-audio --target-lufs -14 --json

# dynamic mastering (MP4/WebM with audio): multiband compressor + true-peak look-ahead limiter + target LUFS
ninocut render start --session-id <ID> --output mastered.mp4 --frames 0:600 --fps 30 --mastering --target-lufs -14 --strict-warnings --json

# two worker processes, frames merged in order, parent encodes target (all formats)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --quality preview --json
ninocut render start --session-id <ID> --output out.webm --frames 0:300 --split 2 --quality preview --json
ninocut render start --session-id <ID> --output out.gif --frames 0:60 --split 2 --quality preview --json
# single-frame formats (.png/.jpg/.webp): --split N with N>=2 fails typed frame-count error
ninocut render start --session-id <ID> --output frame.png --frame 0 --split 2 --json

# assign known adapters to split GPU workers (names or indices)
$env:NINOCUT_GPU_DEVICES="NVIDIA RTX 5060 Ti,NVIDIA RTX 4090"
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 2 --backend gpu --json

# native temporal motion blur (shutter 180 deg, 8 subframes; CLI > scene > default)
ninocut render start --session-id <ID> --output blurred.mp4 --frames 0:60 --fps 30 --motion-blur --shutter-angle 180 --motion-blur-samples 8 --backend cpu --json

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
| `.mp4` | range or single frame | H.264 with AAC-LC/HE-AAC/PCM audio, HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` (HEVC/AV1 silent or AAC-LC/HE-AAC) | `--split` allowed (2-32 workers); `--audio WAV`, `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]`, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--video-codec auto|hevc|av1`, `--audio-codec auto|aac|heaac`, `--audio-bitrate`, `--encoding-preset` |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio/audio-effect/mastering flags; `--split N` fails typed frame-count error (1 frame < N) |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | Same silent/audio/audio-effect/mastering rejections; `--split N` fails typed frame-count error; `--video-quality 1..=100` controls JPEG quality when given, otherwise resolved default/preset (default 85; see `encoding.video_quality`) |
| `.webm` | range or single frame | VP9 (default) or AV1 (`--video-codec av1`) with optional Opus audio, or silent | `--split` allowed (2-32); `--video-codec auto|vp9|av1`; `--audio WAV`, `--audio-effect-plugin` flags, `--normalize-audio`, `--mastering`, `--target-lufs`, encoding flags; resolved mapping reported in `encoding` |
| `.mkv` | range or single frame | Matroska: H.264 (default), HEVC, AV1, or VP9 (`--video-codec h264|hevc|av1|vp9`) with optional AAC-LC/HE-AAC v1/Opus/FLAC audio (`--audio-codec auto|aac|heaac|opus|flac`) or silent | `--split` allowed (2-32); audio/audio-effect/normalize/mastering/encoding controls apply; `--audio-bitrate` rejected for FLAC; resolved mapping reported in `encoding` |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit audio/audio-effect/mastering/bitrate/target-lufs flags; `--split` allowed (2-32); alpha threshold 128, quantized palette, <=4096 frames |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; rejects audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split N` fails typed frame-count error |
| `.mov` | range or single frame | ProRes 422 HQ MOV with optional PCM16 audio via `--audio WAV` and `--audio-codec auto|pcm`; silent without audio | `--split` allowed (2-32); audio/audio-effect/normalize/mastering controls apply; `--audio-codec` other than auto/pcm and `--audio-bitrate` rejected typed `invalid_argument`; CLI audio analysis mono/stereo 8000..=192000 Hz. Render `.mov` remains ProRes; DNx MOV is encoded with `codec dnx` and decodes as a `.mov` video asset; MXF is written by `codec mxf` and decodes as a `.mxf` video asset; raw APV is written by `codec apv` and decodes as a `.apv` video-only asset; raw MPEG-2/MPEG-1 video is decode-only v1 (no encode command) and decodes as a `.m2v`/`.mpv`/`.m1v` video-only asset |
| `.ogv` | range or single frame | Silent Ogg Theora | Rejects audio/audio-effect/mastering flags; `--split` allowed (2-32); 8-bit 4:2:0 opaque |
| `.ivf` | range or single frame | Silent VP8 IVF by default; AV1 with `--video-codec av1` | `--video-codec auto|vp8|av1` (vp8 only for `.ivf`; av1 for `.ivf`/`.webm`/`.mp4`/`.mkv`; other combinations typed `invalid_argument`); rejects audio flags; `--split` allowed |
| `.hevc` | range or single frame | Silent HEVC Main 8-bit 4:2:0 Annex-B | Rejects audio flags; `--split` allowed (2-32) |

`RenderSummary` includes `format`, `video_codec`, and `audio_codec` alongside
`output`, optional `clip`, `frames`, `width`, `height` (final output
dimensions when a v3 custom-output effect plugin changes them), `fps`
(rational string), `backend`, `motion_blur` (`enabled`, `active`,
`shutter_angle_degrees`, `samples`, `subframes_per_frame`), `warnings`, optional split metadata
(`split_jobs`, `split_chunks`, `split_workers`, `split_devices`), optional
`limiter`, `encoding`, and optional `audio` (audio source/analysis/normalization; with an
audio effect plugin, `audio.plugin` = `{plugin_id, frames, channels,
sample_rate, fuel_used}`; with `--mastering`, `audio.mastering` carries
`lufs_before`, `lufs_after`, `peak_dbfs_before`, `peak_dbfs_after`,
`max_gain_reduction_db`, `average_gain_reduction_db`,
`limiter_max_reduction_db`, `target_reached`, `clipped_samples`, `config`).
Silent outputs have no audio codec/audio block. `format`/`video_codec` labels
are `mov`/`prores` (or `dnxhd`/`dnxhr`/`dnx` when probing a DNx MOV), `ogv`/`theora`, `ivf`/`vp8|av1`, `webm`/`vp9|av1`,
`mp4`/`h264|hevc|av1`, `hevc`/`hevc`. For WebM, treat the `encoding` block as the authoritative
mapping of requested audio bitrate/preset/quality to the actual VP9/AV1 and
Opus encoding settings.

### `--dry-run` planning

`render start --dry-run` validates the session, project, frame range, output
format, effect plugin/manifest/params/preset/inputs, audio plan (including
audio-effect plugin load/params/input limits), encoding options, and fonts
(including `NINOCUT_FONTS` errors), then returns the planned/source
resolution, fps, frame count, output extension/codecs, encoding plan, audio
plan (additive `plugin`/`plugin_preset`), font source, and `warnings` (empty
for a valid plan; invalid format/flag/audio combinations fail typed) with
`dry_run: true`. Custom v3 effect output dimensions are applied at render
time, so dry-run `width`/`height` are planned/source dimensions. It writes no
media and creates no output directories. Plugin dry-run loads and validates
effects (plugin/ABI/media/initial params/padding) without executing them and
reports additive `plugin_fuel` bounded per-call budget estimates: `post_effect`
(render target dimensions -> `estimated_per_call_fuel`, `base_fuel`,
`fuel_per_pixel`, `max_fuel`, `fuel_limit_source`), `audio_effect` (explicit
WAV `interleaved_samples` -> `estimated_per_call_fuel`,
`fuel_per_audio_sample`; null for timeline audio mixed at render time), and
`node_effects` (static `node_world_bounds` + padding estimates; null/`unknown`
for animated scenes, precomp-scoped nodes, or non-visible bounds). It also
validates motion blur flag bounds and reports effective `motion_blur`
(`enabled`, `active`, `shutter_angle_degrees`, `samples`,
`subframes_per_frame`). Estimates
are caps, not predicted `fuel_used`; fuel exhaustion is only detected at
render/capture/inspect/export time unless an explicit bounded override (v3
`effect.fuel_limit` or `--effect-fuel-limit U64`, 10000..=16000000000) changes
the ceiling. Use it before expensive renders and in CI/agent loops to catch
unsupported format/flag/audio combinations without trial and error.

## Backends and what is rendered

- `--backend cpu` is the deterministic reference: CPU handles gradients, masks,
  track mattes (alpha/luma/inverted), text, effects, paths, images (including
  animated GIF/WebP timed frames), HTML, animation, and timeline audio.
- `--backend auto` uses wgpu when available; `--backend gpu` requests GPU.
  The 2D GPU path renders the complete display list (gradients, paths, masks,
  track mattes via `fs_matte` alpha/luma/inverted,
  HTML/CSS parse effects (`html_parse`: blur/shadow/glow/color adjust)
  including nested masks/groups/effects,
  non-normal blends, clips, groups, opacity, images, and per-node WASM plugin
  effects; text glyphs are rasterized CPU-side into an image layer) over
  linear `RGBA16F` intermediates without `gpu_cpu_fallback`. Node plugin
  effects stay on the GPU path (ADR 0037): after native layer effects, only
  the layer's bounded scratch texture region is read back to the shared sRGB
  premultiplied RGBA8 host frame, passed to the sandboxed WASM host (WASM
  execution remains CPU-sandboxed), dimension-checked, converted back, and
  uploaded into a same-region GPU texture so remaining effects/compositing
  stay on GPU. Renders report `backend: "gpu"` with no `gpu_cpu_fallback`
  warning when an adapter is available; missing host, wrong output size, and
  host errors are typed errors (never silently skipped or CPU-retried). Region
  renders read back/upload only the scratch region and match the full GPU
  render crop exactly; plugin inputs are byte-identical across backends and
  native+plugin chains match CPU within the existing GPU tolerance (tests use
  up to 8 code values). Explicit CPU fallback with `gpu_cpu_fallback` happens
  only when the GPU backend returns an explicit GPU error for genuinely
  unsupported adapter limits/data-texture sizes (>64 masks on a layer, huge
  gradient-stop/path-segment/mask tables, target exceeding adapter limit) or
  device validation failures. GPU output is deterministic on a fixed
  adapter/driver but may differ from CPU by ~6-8 8-bit code values (half-float
  intermediates/shader math/hardware sRGB); use `cpu` for byte-reference
  parity. Windows WARP and Linux Mesa lavapipe software Vulkan
  (`mesa-vulkan-drivers`/`libvulkan1`/`vulkan-tools`, `vulkaninfo --summary`,
  `NINOCUT_REQUIRE_GPU=1`, required 2D/3D `gpu_required_adapter_smoke` tests)
  are exercised in CI; both GPU renderers retry with `fallback_adapter: true`
  when no hardware adapter exists. Local runs without an adapter skip GPU
  runtime tests when the variable is unset.
- Rendered: groups, rects/rounded corners, ellipses, vector paths, images,
  text, native linear/radial gradients (premultiplied linear interpolation
  honoring per-stop alpha on CPU and GPU), node masks, sibling track mattes
  (alpha/luma/inverted; masks then matte then effects; matte layer stays a
  normal sibling), static HTML
  backgrounds/text, transforms, opacity, blend modes, blur/shadow/glow/color
  adjust, all animation paths (including typed `style.*`, `size`,
  `corner_radius`, `stroke.*`, typed `effect.<index>.<field>` paths mapped
  to generic scalar/color effect channels, generic `vec2`/`vec3` channels,
  and keyframed
  node plugin effect params via `plugin_effect.<index>.<param>` generic
  scalar/bool/color/vec2/vec3/vec4 channels), channel modifiers, PNG alpha, and
  deterministic 48 kHz stereo timeline audio mixing (WAV/MP3/AC-3/E-AC-3/WavPack decode-only v1/FLAC/Ogg
  Opus/Vorbis assets). Native text nodes skip `material.stroke`/`stroke_gradient`
  with deterministic `unsupported_stroke_on_text` on CPU and GPU. Text style
  supports `font_style: normal|italic|oblique` (default `normal`, omitted in
  serialized JSON when normal), CLI `--font-style` on node create/update and
  `text measure`, and `Italic`/`Oblique` family-suffix aliases
  (`--font-family "Times New Roman Italic"` resolves family Times New Roman
  with italic style; explicit non-default style wins, default normal yields).
  Face selection uses the closest available face of the family across system,
  bundled, and imported user fonts (italic prefers italic, then oblique, then
  normal; oblique prefers oblique, then italic, then normal). When the selected
  face is upright, cosmic-text applies its synthetic 14-degree fake-italic
  skew for both italic and oblique requests (advances unchanged); synthetic
  emboldening is not generated. A family without a slanted face uses that
  synthetic skew without `missing_font`. Italic-only faces imported with
  `font import` (for example `InstrumentSerif-Italic.ttf`, family
  `Instrument Serif`) resolve by family, style, or suffix alias. Image nodes
  support native `corner_radii` (CLI `--corner-radius` / alias
  `--corner-radii` and per-corner flags) as a node-local analytic rounded
  clip on CPU and GPU, including rotated/scaled nodes/groups; all four radii
  are exact and avoid `clip_approximated` without a mask. Image corner radii
  are a hard clip only (no border, background fill, or feather; image
  material strokes remain unsupported). Non-`fill` image fits and video
  nodes use the same exact node-local SDF clipping with a plain rect clip, so
  rotated/scaled image/video nodes do not emit `clip_approximated` either
  (masks themselves are affine-exact). Group masks clip composed children on
  CPU/GPU/partial dirty renders; nested group masks intersect.
- Built-in effects (`blur`, `shadow`, `color_adjust`, `glow`) are leaf-only:
  effects attached to group nodes (or HTML with children) are not rendered and
  emit `unsupported_effect_on_group`; `node effect add`/`update` reject
  non-adjustment groups and materialized HTML nodes with typed
  `invalid_argument`, while adjustment groups are allowed. Apply effects to
  leaf content nodes.
  Native blur is isotropic only: one scalar `radius` in target pixels
  (capped at 128 with a warning), rendered as a symmetric three-pass box blur
  on both axes on CPU and GPU. There is no direction/angle/X-Y/`radius_x`/
  `radius_y`/`length` control; animate leaf blur via
  `generic.scalar:effect.<index>.radius`. MainFX `directional_blur` is an FX
  plugin option with its own fuel limits (issues belong in the
  `NinoCut-MainFX` repository), not native blur.
- Path cubic segments flatten deterministically at 16 parameter steps plus
  interior x/y extrema (tight curve bounds; control points do not expand
  bounds). Mask shapes and feather are in node-local pixels (`local_bounds`
  box; `0..W` with anchor 0,0, `-W/2..W/2` with anchor 0.5,0.5), transformed
  with the node/parent world affine and applied before effects. See the
  `editor-cli` skill for path auto-fit/pivot and mask examples.

- Not native browser parity: HTML CSS transforms/animations are documented
  subsets; embedded JavaScript was removed; 3D Mesh3D composites as an image
  layer; see `html-scenes` and `3d-scenes` skills for limits and warnings.
- **Native motion blur/shutter v1 (M38):** opt-in scene `motion_blur`
  (`enabled`, `shutter_angle_degrees` 0..=360, `samples` 1..=32; defaults
  disabled/180/8) or CLI `--motion-blur`/`--no-motion-blur`,
  `--shutter-angle`, `--motion-blur-samples` on render start/capture/inspect
  (CLI > scene > default). Active settings render N subframes at exact rational
  centered shutter times across the open interval, evaluate the full scene
  pipeline, average linear premultiplied RGBA frames deterministically, then
  sRGB-encode. Disabled, shutter 0, or samples 1 bypasses extra renders and
  matches single-frame output byte-identically. Per-node `motion_blur: false`
  holds that node's own animation at frame-center time while children/animated
  parents still move; `true`/omitted inherits. Scene motion blur is part of
  scene hashes/checkpoints; active cache keys include shutter bits and sample
  count; dirty renders fall back to full blurred frames with
  `partial_render_fallback`; `--split` forwards the flags. Limits: no
  per-pixel motion vectors, no isolated per-layer pixel motion blur, no
  timeline/video source resampling across subframes (those frames hold at the
  integer playhead), stateful node plugin effects run once per subframe, cost
  up to 32 full renders per output frame; approximate per-layer-only smear
  with duplicate ghost layers at bracketing offsets/scales with decreasing
  opacity or pre-blurred trail layers. There is likewise no 2D shape/text warp
  or path-command morphing; use stepped shape swaps/crossfades or an installed
  distortion plugin if available (FX plugin issues belong to the dedicated
  `theMikudev/NinoCut-MainFX` repository). Gradient stop/color/angle
  animation is supported only through generic ADR 0013 channels on native
  gradient materials (no typed gradient path; fixed stop count/kind/radial
  center/shape; positions clamp 0..1), or stack gradient layers and animate
  `opacity`.

## Native motion blur (M38 v1)

Scene JSON (optional, omitted when absent; legacy scenes hash identically):
`"motion_blur": {"enabled": true, "shutter_angle_degrees": 180.0, "samples": 8}`
on the scene, plus optional per-node `"motion_blur": false` to hold that node's
sampled transform/opacity/effects/mask/generic/plugin-param animation at
frame-center time. CLI flags on `render start`, `capture`, `inspect`:
`--motion-blur` / `--no-motion-blur` (conflict), `--shutter-angle DEGREES`
(finite 0..=360), `--motion-blur-samples N` (integer 1..=32); out-of-range
values fail typed `invalid_argument`. Precedence: CLI > scene > default.

Timing/accumulation: for frame k, rate num/den, shutter theta (rational
microdegrees) and N samples, subframe i uses exact rational time
`k*den/num + ((i+0.5)/N - 0.5)*(theta/360)*(den/num)`; endpoints excluded,
frame 0 may use negative times and the last frame may exceed the timeline end
(no clamping). Each subframe builds/renderers the existing display list
(animations, precomps, effects, masks, HTML, 3D, images, plugin effects) into
a linear premultiplied float frame; equal-weight samples are summed in order,
divided by N, unpremultiplied, and sRGB-encoded. Report `motion_blur` =
`{enabled, active, shutter_angle_degrees, samples, subframes_per_frame}` in
render/capture/inspect/dry-run output.

## Quality, bitrate, encoding, warnings, and audio

| Flag | Behavior |
| --- | --- |
| `--quality final|preview|draft` | Preset for resolution scale and native video/audio quality (table below) |
| `--video-quality 1..=100` | Overrides native H.264 quality (higher = better/larger; QP = 51 - floor(quality*50/100), e.g. 85->9, 60->21, 40->31, 100->1) and JPEG quality for `.jpg`/`.jpeg` output (used directly; otherwise resolved encoding default/preset applies, default 85) |
| `--audio-bitrate <KBPS>` | Overrides AAC bitrate; valid range 16..=192 kbps (`invalid_argument` outside range) |
| `--encoding-preset web|balanced|high` | Exact preset mapping `(video quality, AAC kbps)`: `web` = (55, 96), `balanced` = (70, 128), `high` = (85, 168). Explicit `--video-quality`/`--audio-bitrate` override the corresponding preset value. |
| `--dry-run` | Validate and return plan with `dry_run: true` and `warnings` (empty for a valid plan; invalid combinations fail typed); no writes, no output directories; validates mastering/normalize flags, effect plugin/params/preset/inputs, and motion blur flag bounds; reports planned/source `width`/`height` (custom plugin output dimensions apply at render), effective `motion_blur` settings, and additive `plugin_fuel` bounded per-call estimates |
| `--motion-blur` / `--no-motion-blur` | Enable/disable native temporal motion blur (CLI > scene `motion_blur.enabled` > default false; flags conflict) |
| `--shutter-angle DEGREES` | Shutter openness override 0..=360 degrees (default scene 180; 0 bypasses blur; invalid typed `invalid_argument`) |
| `--motion-blur-samples N` | Subframe sample count override 1..=32 (default scene 8; 1 bypasses blur; invalid typed `invalid_argument`) |
| `--effect-fuel-limit U64` | Explicit bounded per-call plugin fuel ceiling override (10000..=16000000000; precedence CLI > manifest `effect.fuel_limit` > default 2,000,000,000; below the 200,000,000 base lowers the base too; invalid values typed `invalid_argument`; forwarded to split capture workers) |
| `--strict-warnings` / `--fail-on-warning` | Any render warning fails with a non-zero typed error carrying the warnings; incomplete output is removed/never published |
| `--normalize-audio` | Deterministic linear LUFS-targeted scalar gain + fixed -1 dBFS peak ceiling before audio encode (MP4 AAC or WebM Opus; rejected for PNG/JPEG/WebP/GIF). Without `--mastering`, unchanged legacy path. |
| `--mastering` | Dynamic mastering for MP4/WebM with audio: 3-band multiband compressor + target LUFS + 4x true-peak look-ahead limiter (ceiling -1 dBFS); requires audio; rejected for silent formats |
| `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]` | Apply an installed enabled v3 audio plugin (`effect.media="audio"`) once in the parent to prepared render audio after mixing and before normalize/mastering; MP4/WebM with audio only; silent formats/missing audio/wrong-media/disabled/missing plugins fail typed; dry-run validates plugin/params/input and reports `plugin_fuel.audio_effect`; split applies once; summary `audio.plugin {plugin_id, frames, channels, sample_rate, fuel_used}`; dry-run `audio_plan` adds `plugin`/`plugin_preset`; `--effect-fuel-limit` overrides its per-call fuel ceiling |
| `--video-codec auto|vp8|av1|hevc|h264|vp9` | Render video codec override; `vp8` only for `.ivf`, `av1` for `.ivf`/`.webm`/`.mp4`/`.mkv`, `hevc`/`h264` for `.mp4`/`.mkv`, `vp9` for `.webm`/`.mkv`; default `auto` picks per-format codec |
| `--target-lufs <LUFS>` | Target integrated loudness for normalization/mastering, default `-14` (valid -70..=-5); requires `--normalize-audio` or `--mastering` |
| `--audio WAV` | External PCM16 WAV soundtrack; replaces the automatic timeline audio mix for MP4 or WebM (rejected for GIF/PNG/JPEG/WebP) |
| `--split N` (alias `--split-jobs`) | N parallel worker processes (2-32) for all render formats; workers render raw source frames, parent merges frames, applies any `--effect-plugin` once in the parent, and encodes target; requires >=N frames; incompatible with `--clip` |
| `--clip ID` | Render one timeline clip (relative range within clip); incompatible with `--split` |
| `--effect-plugin ID [--effect-params JSON|HEX] [--effect-preset NAME] [--effect-input NAME=PATH]` | Apply an installed WASM effect plugin per frame (v3 typed/animated params, presets, extra inputs, prev/next raw source-sized frames; legacy v2 floats/hex); works with `--split` (applied once in parent after merge). v3 manifests with `output.dimensions = "custom"` and DSL `output { format/width/height/offset_x/offset_y; }` may return custom output dimensions/bounds (host validates format/dimensions/limits; single-frame PNG/JPEG/WebP encode at output dims; multi-frame GIF/WebM/MP4 require identical final frame dims, varying sizes fail typed `invalid_state`; real summary `width`/`height` final dims; dry-run planned/source dims); `"same"` manifests/legacy reject changed dims |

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

**Effect plugin custom output dimensions:** a v3 image plugin may declare
`"output": {"formats": [...], "dimensions": "custom"}` and use
`output { format = rgba8|rgba32f; width = ...; height = ...; offset_x = ...; offset_y = ...; }`
(width/height/offset expressions evaluate once per call from params/context/
source dims/literals/math; width/height finite >=1 rounded positive; offsets
rounded i32 bounds origin; builtins `out_width/out_height/origin_x/origin_y`;
pixel loops use output dims; default channels/sampling map via
`x-origin_x,y-origin_y`; `input_*` absolute; pass buffers output dims; final
descriptor bounds_x/y=origin). The host validates descriptor format/dimensions/
bounds against manifest and limits (max dimension 16384, 256 MiB output,
width*height overflow); `"same"` manifests reject custom blocks in the builder
(`invalid_dsl`) and changed dims in the host. CLI: single-frame PNG/JPEG/WebP
encode at output frame dimensions. Multi-frame GIF/WebM/MP4 (and MOV/OGV/IVF/
HEVC) apply the effect sequentially over raw source-sized frames; prev/next
inputs stay raw source-sized while output frames may be custom-sized, and all
final frames must share identical dimensions (varying plugin sizes fail typed
`invalid_state`). Encoding uses final output dimensions; output files contain
the full output frame (bounds origin is metadata on `EffectOutput`). `--split N`
applies the effect in the parent after merging raw frames, so custom dims work;
render summary `width`/`height` report final output dims when changed; dry-run
validates plugin/params/preset/inputs and reports planned/source dims.

**Codec limits for render formats** (full matrix in `docs/codecs.md` and
`codec capabilities --json`): JPEG render output is a bounded still image
(single frame only; quality via `--video-quality`/resolved encoding); GIF
supports at most 4096 frames, 16,777,216 pixels per frame/screen, and 256 MiB
input/output; alpha is thresholded at 128 and colours are deterministically
quantized per frame. WebP render output is lossless still (single frame only),
while WebM uses native VP9 by default or AV1 with `--video-codec av1`
(8-bit 4:2:0 Main profile 0, V_AV1 + av1C) with optional 48 kHz Opus; MP4
supports H.264 by default, HEVC with `--video-codec hevc`, or AV1 with
`--video-codec av1` (av01 + av1C + colr, optional AAC-LC/HE-AAC). `.mov` is ProRes
422 HQ with optional PCM16 audio (`--audio WAV --audio-codec auto|pcm`;
silent without audio; DNx MOV is written by `codec dnx`, MXF by `codec mxf`, raw APV by `codec apv`, and raw MPEG-2/MPEG-1 video is decode-only v1 with no encode command; not render),
`.ogv` silent Ogg Theora, `.ivf` silent VP8/AV1 (VP8
default, `--video-codec av1`), and `.hevc` silent HEVC Annex-B. MP3/FLAC/Ogg
and raw AC-3/E-AC-3/WavPack (decode-only v1) audio are asset/codec formats; MP4/WebM/MKV/MOV are the audio-bearing render
formats.

**File size expectations**: final-quality native H.264 baseline is
high-bitrate. A 1080p60 10-second final render can be on the order of
100+ Mbit/s (roughly 125 MB or more; a very large MP4). Reduce MP4 size with
`--quality preview` (4x fewer pixels) or `draft` (16x fewer pixels),
`--video-quality 50..70`, `--encoding-preset web`, and lower
`--audio-bitrate`. Preview drafts before final renders.

**Audio warnings, normalization, and mastering**:
- Render reports audio analysis/clipping warnings. Evaluate mixes first with
  `timeline audio --session-id <ID> --json` (peak/RMS/integrated LUFS/clipping
  and track/clip warnings). Audio assets may be WAV, MP3, raw AC-3/E-AC-3
  (decode-only v1; `.ac3` kind `audio_ac3`, `.ec3` kind `audio_eac3`; mono
  through 5.1 WAV/SMPTE order, E-AC-3 primary substream 0 only), raw WavPack
  (decode-only lossless v1; `.wv` kind `audio_wavpack`; pure-Rust `wavicle`
  0.1.0, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM
  and 32-bit float to deterministic PCM16, no encoder), FLAC (legacy or
  extended), FLAC/ALAC/Opus-in-MP4/M4A, or Ogg Opus/Vorbis/FLAC; `audio analyze <FILE>` accepts WAV/MP3/AC-3/E-AC-3/WavPack/FLAC/
  Ogg Opus/Vorbis/FLAC/HE-AAC ADTS/M4A/MP4, FLAC/ALAC/Opus-in-MP4/M4A, and decoded audio from MP4/AVI/WebM/Matroska.
- Without `--mastering`, `--normalize-audio --target-lufs -14` is the unchanged
  deterministic **linear scalar gain + peak ceiling** path (ceiling fixed at
  -1 dBFS): computes scalar gain to target, caps it so peak stays <= ceiling,
  clamps. It applies to MP4/WebM audio and is rejected for PNG/JPEG/WebP/GIF;
  silent or shorter-than-one-analysis-block audio is unchanged.
- `--mastering` (MP4/WebM only, requires audio) enables dynamic mastering:
  `MasteringConfig` defaults for 3-band multiband compressor (crossovers
  200/2000 Hz, band threshold -18 dB/ratio 2.5/attack 10 ms/release 150 ms/
  makeup 0), output gain 0 dB, target LUFS default -14 (from `--target-lufs`,
  valid -70..=-5), and 4x true-peak look-ahead limiter (ceiling -1 dBFS,
  lookahead 5 ms, release 80 ms, oversample 4). Processing order: sanitize
  non-finite -> 0, compressor, output gain, target-LUFS gain (clamped ±60 dB),
  limiter, final 4x trim + safety clamp. Output peak never exceeds ceiling;
  `target_reached` is true only when final LUFS is within 0.1 LU of target
  (single-pass limiter-heavy material may report false). Summary
  `audio.mastering` reports before/after LUFS/peak, max/average compressor
  gain reduction, limiter max reduction, `target_reached`, `clipped_samples`,
  and effective `config`. `--target-lufs` requires `--normalize-audio` or
  `--mastering`.
- AAC encode/decode can raise decoded sample peaks by about **0.15 dB**. Leave
  headroom; verify with `timeline audio`/`audio analyze` and check clipping
  warnings.

**Strict warnings**: use `--strict-warnings` for deliverables. When any warning
occurs (missing asset, text warnings, explicit `gpu_cpu_fallback`, audio
clipping, approximations, unsupported feature, etc.) the command exits
non-zero with the typed error envelope containing the warnings, and no
incomplete output file is left behind. Blank/whitespace-only warning entries
are filtered from warning arrays. Fix warnings instead of ignoring them.
Render warning codes:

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
| `partial_render_fallback` | `render_dirty` could not use region rendering (invalid/non-finite dirty rect, mismatched previous frame, unsupported region, or active motion blur requiring full-frame temporal accumulation) and rendered the full frame instead. |
| `gpu_3d_unavailable`, `gpu_3d_fallback`, `3d_render_error`, `3d_camera_error` | 3D GPU renderer unavailable/failed (CPU 3D used); 3D render failed or no usable camera; node not painted. |
| `invalid_index`, `degenerate_triangle`, `missing_uv_set`, `missing_normal_uv_set`, `missing_skin_attributes`, `incomplete_primitive_data`, `unsupported_primitive_mode`, `texture_unavailable`, `texture_decode_failed`, `invalid_material_value`, `unsupported_texture_uv_set`, `invalid_light`, `light_budget_exceeded` | 3D renderer diagnostics forwarded from CPU/GPU 3D: invalid indices, degenerate triangles, missing UV/skin attributes, incomplete primitives, skipped primitive modes, missing/undecodable textures, invalid material/light values, texture maps using a non-base UV set sampled with the base UV set, light budget exceeded. |
| `html_compile_error`, `html_empty_box`, `html_clip_approximated`, `html_overflow`, `html_blur_clamped`, `html_text_shadow_error`, `html_text_error`, `html_border`, `html_outline`, `html_box_shadow_inset` | HTML/CSS subset warnings: compile failure, non-positive box, rotated overflow clipping approximation, overflow clipping to node box, clamped text/box shadow blur, text-shadow/text rasterization failure, `html_border` only for border approximations (dashed/dotted side exceeding 256 segments scales its period; dashed/dotted or differing per-side borders with `border-radius > 0` are clipped to the rounded outer rect; uniform solid rounded borders and zero-radius per-side/pattern borders are exact), `html_outline` only for outline approximations (dashed/dotted outline side exceeding 256 segments scales its period; dashed/dotted outlines with `border-radius > 0` are clipped to the rounded outer rect; solid rounded outlines and zero-radius outline patterns are exact), `html_box_shadow_inset` only for inset box-shadow rounded-corner approximation (uniform circular radius derived from the top-left border-radius; elliptical/non-uniform corners and exact inner corner curves are not modeled). |
| `html_unsupported_property`, `html_unsupported_value`, `html_unsupported_at_rule`, `html_unsupported_element`, `html_invalid_selector`, `html_invalid_declaration`, `html_invalid_value`, `html_undefined_custom_property`, `html_malformed_css`, `html_malformed_html`, `html_duplicate_id`, `html_sanitized_id`, `html_grid_placement_fallback`, `html_layout_fallback`, `html_complexity_limit` | HTML/CSS parser/layout diagnostics prefixed `html_` (message includes selector/source position where available). `html_complexity_limit` reports deterministic selector or `var()` complexity budgets (`html_` diag message names the budget; selectors are skipped/non-matching and declarations fall back). Text-decoration styles `dashed`/`dotted`/`double`/`wavy` and `from-font` emit `html_unsupported_value` and fall back; invalid/duplicate/negative values emit `html_invalid_value` and fall back; propagation beyond 16 active decorations per text run is capped with `html_layout_fallback`. |
| `html_materialized_text_shadow_unsupported`, `html_materialized_background_image_unsupported`, `html_materialized_box_shadow_unsupported`, `html_materialized_border_unsupported`, `html_materialized_outline_unsupported`, `html_materialized_word_spacing_unsupported`, `html_materialized_text_indent_unsupported`, `html_materialized_justify_unsupported`, `html_materialized_vertical_align_unsupported`, `html_materialized_text_overflow_unsupported` | Materialized HTML scene nodes cannot paint these properties (including outer and inset box-shadow); rounded per-side or dashed/dotted borders are skipped in materialization (uniform solid borders including uniform radius become a native stroke rect, zero-radius per-side/pattern borders become `border-<n>` fill rects); rounded dashed/dotted outlines are skipped in materialization (uniform solid outlines including uniform radius become a native stroke rect, zero-radius outline patterns become `outline-<n>` fill rects); non-zero CSS word-spacing is omitted from materialized text because native `SceneTextStyle` has no word-spacing field; non-zero CSS text-indent on the enclosing block container is baked into materialized text-line placement and wrapping geometry, but native `SceneTextStyle` has no text-indent field, so materialized text also emits `html_materialized_text_indent_unsupported`; justified lines keep baked fragment placement and expanded line boxes, but native `SceneTextStyle` has no per-line justification expansion, so lines with justified collapsed-space expansion also emit `html_materialized_justify_unsupported`; non-baseline CSS vertical-align is baked into materialized placement and expanded line boxes, but native scene nodes carry no vertical-align semantics, so any element with a non-baseline computed vertical-align also emits `html_materialized_vertical_align_unsupported`; single-line CSS text-overflow: ellipsis truncation is baked into materialized text nodes (kept prefix plus U+2026 with re-measured width), but native SceneTextStyle has no text-overflow field, so each truncated text run also emits `html_materialized_text_overflow_unsupported`. |
| `timeline_clip_without_asset`, `timeline_missing_asset`, `timeline_video_decode`, `timeline_invalid_clip_id` | Timeline clip skipped: no asset reference, asset missing from map, video decode failed, or clip id not usable as overlay node id. |
| `scene_video_probe`, `scene_video_source_time`, `scene_video_asset_conflict`, `scene_video_decode` | Scene video prepare warnings: asset probe failed/no video stream, invalid/non-finite/overflow source time, multiple scene nodes using the same video asset at different source frames (asset map holds one frame; last node wins), frame decode failed. |
| `timeline_audio_decode`, `timeline_audio_stream` | Timeline audio asset probe/decode failed or has no audio stream; clip skipped. |
| `timeline_audio_speed`, `timeline_audio_missing_asset`, `timeline_audio_format`, `timeline_audio_range` | Timeline audio mix skipped/partially used: speed != 1.0, missing asset reference/asset, not mono/stereo PCM16 whole frames or no samples, invalid/out-of-source-range start. |

`audio_clipping` with external `--audio WAV` and no processing flags
full-scale/clipped samples already in the supplied source soundtrack, not
clipping newly introduced by NinoCut; pre-check with `audio analyze <file>` or
`timeline audio`, and distinguish source/final/mix values via summary
`audio.analysis`, `audio.analysis_before`, and timeline
`audio.clipped_samples`/`pre_clamp_peak`.

## Split rendering

`--split N` (2-32, alias `--split-jobs`) works for **all** render formats:
workers render raw source frame ranges; the parent merges frames in order and
encodes the target format (MP4/WebM including the audio plan, animated GIF,
still PNG/JPEG/WebP). Requirements/behavior:

- At least N frames in the range; cannot combine with `--clip`.
  `--effect-plugin` is allowed and applied once in the parent after merging
  raw frames (prev/next neighbors come from the full raw source-sized sequence,
  so custom output dimensions work; varying plugin frame sizes still fail
  typed `invalid_state`). Single-frame formats `.png`, `.jpg`/`.jpeg`, and
  `.webp` always have one frame, so `--split N` (N >= 2) fails with a typed
  frame-count/frame-range error and no partial output.
- Workers honor `--quality preview|draft` scaling (no need to manually size
  around native scene size), `--width`/`--height`, and motion blur override
  flags (`--motion-blur`/`--no-motion-blur`, `--shutter-angle`,
  `--motion-blur-samples`) so split output matches single-process accumulation.
- Strict warnings from all workers are aggregated; any warning fails before
  the output is published; failures leave no partial output.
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

CPU offscreen HTML/CSS parse effects (`html_parse`: blur, shadow, glow, color adjust) operate on
**bounded regions** = content bounds + effect reach, rather than full
target-sized buffers; parity tests verify byte-identical output. The 2D GPU
path handles gradients, paths, masks, track mattes (`fs_matte`), effects,
blends, clips, groups, and node plugin effects without `gpu_cpu_fallback` (GPU plugin effects use bounded
scratch-region readback/upload around the sandboxed host call; `backend` stays
`gpu`, no full CPU fallback; explicit fallback only on adapter limits, >64
masks, huge data textures, target-limit/GPU validation errors; uses RGBA16F
intermediates, fixed adapter/driver deterministic, ~6-8 code values from
CPU; plugin inputs byte-identical across backends). Partial dirty-region re-render supports effects/masks/clips/groups: CPU
region path is byte-identical inside the dirty rect (expanded by effect
reach). The 2D GPU region path renders the requested rectangle into
region-sized canvas/intermediate/final/readback resources with bounded effect
scratch (content bounds + kernel reach); nested effect groups whose scratch
cannot be bounded from content alone remain full-target scratch and composite
only the requested region. Failures/fallbacks report `partial_render_fallback`.
3D GPU reports real occlusion-query-derived `triangles_rasterized`,
deterministic shared-classifier `triangles_clipped`, and deterministic
`triangles_culled` (clip/projection + occlusion queries, CPU parity);
`fragments_written` stays 0 as an explicitly unavailable counter. CI runs Windows
WARP and Linux Mesa lavapipe (`NINOCUT_REQUIRE_GPU=1` + required smoke tests).

| Situation | Basis | Guidance |
| --- | --- | --- |
| Small layer blur/glow/shadow/color adjust | Verified in code/tests (bounded region, byte-identical parity) | Cost tracks content bounds + reach, not full frame; still a pass per effect layer |
| GPU with gradients/masks/track mattes/paths/effects/blends | Verified renderer behavior | Full 2D support including native track matte coverage (`fs_matte`), node plugin effects (bounded scratch readback/upload, `backend` stays `gpu`) without `gpu_cpu_fallback`; use `--backend cpu` for byte-reference claims |
| Native temporal motion blur (M38 v1) | Verified deterministic linear premultiplied subframe accumulation on CPU/GPU within existing tolerance, scene default/bypass byte-identity, per-node opt-out, cache invalidation, dirty fallback, split parity | CLI > scene > default (disabled/180/8); samples 1/disabled/shutter 0 bypasses extra renders; up to N full renders per frame; no per-pixel motion vectors, no isolated per-layer accumulation, no shape/text warp, timeline/video source frames held at integer playhead; stateful node plugins run once per subframe |
| Per-node WASM plugin effects | Verified host application on bounded node scratch region with padding; CPU/GPU paths share conversion helpers; GPU region render matches full GPU crop exactly | Keyframed params via `plugin_effect.<index>.<param>` generic scalar/bool/color/vec2/vec3/vec4 channels; state cached per node/effect across sequential frames (`--split` fresh per chunk). Fuel per invocation is `min(max_fuel, 200,000,000 + region_width * region_height * 1024)` (default `max_fuel` 2,000,000,000; override via v3 `effect.fuel_limit` or `--effect-fuel-limit`, CLI > manifest > default); the region is content bounds + `--padding` at that frame, so animated scale and padding change it. `render start --dry-run --json` reports `plugin_fuel.node_effects` static estimates (null/`unknown` for animated scenes, precomp-scoped nodes, or non-visible bounds); exhaustion fails render as `invalid_argument` (exit 2, host `plugin.fuel_exhausted`). Reduce padding/scale/kernel cost or use built-in blur; MainFX plugin fuel/efficiency issues go to `theMikudev/NinoCut-MainFX` |
| Partial dirty-region re-render | Verified CPU region parity; 2D GPU region-sized resources/readback with bounded effect scratch | CPU/GPU byte-identical if dirty covers effect reach; GPU avoids full-frame work except nested full-target effect scratch |
| 28 small glow layers | Guidance (no timing benchmark claimed here) | Replace decorative glows with radial gradient ellipses + `--blend-mode add`; reserve real glow for hero elements; merge layers; use `--split` with sufficient RAM/CPU |
| Full-frame large blur/glow | Guidance | Reach is target-sized; lower output resolution/`--quality preview|draft`; keep radius <= 128 px (larger clamps with warning) |
| Long multi-core render | Guidance | `--split N` parallelizes frame ranges for all render formats; size N to CPU/RAM; each worker needs its own cache |
| Render slower under pressure | Verified limiter behavior | Auto limiter can lower threads/cache and add per-frame throttle delays; use `session start --no-limit` or adjust limits |

Do not invent timing numbers; measure on the target machine.

## Fonts

- The portable CLI loads discovered system fonts, bundled font directories
  (executable `fonts/`, parent `app/<version>/fonts/`, cwd `assets/fonts/`),
  the embedded OFL Noto fallback, and the persistent user font directory
  (`NINOCUT_USER_FONTS`, default `<default_install_root()>/config/fonts`;
  `%LOCALAPPDATA%\NinoCut\config\fonts` on Windows, `$XDG_DATA_HOME/NinoCut/
  config/fonts` or `$HOME/.local/share/NinoCut/config/fonts` on Unix). Files
  are sorted; identical font bytes load once (first wins); missing user
  directory is ignored. Default `status.fonts.source` is `system+bundled`.
- `NINOCUT_FONTS=<dir>` (non-empty) overrides the source: loads that directory
  plus the embedded fallback and excludes user fonts. Invalid explicit
  directories (missing, empty/no faces, load failure) make render/inspect/
  `font list` fail typed `invalid_argument` (exit 2); `status --json` still
  succeeds with `fonts.source: "NINOCUT_FONTS"` and `fonts.error` set.
  `--help` documents `NINOCUT_FONTS` and `NINOCUT_USER_FONTS`.
- `font import <FILE> [--name NAME] [--replace]` and `font remove <NAME>` are
  global mutating commands for the user font directory (`font.import`,
  `font.remove`). Import accepts regular `.ttf`/`.otf`/`.ttc`/`.otc`
  files <=64 MiB that parse to faces/families, writes atomically, sanitizes
  the destination name or takes a safe basename, refuses existing files
  without `--replace`, and rejects symlinks/traversal/unsupported extensions.
  Remove accepts a safe basename (or unambiguous stem) and rejects traversal,
  symlinks, missing names, and non-regular files. User font fields in
  `status`/`font list`: `user_fonts`, `user_fonts_count`, `user_font_faces`,
  `user_font_family_count`, `user_font_families`.
- Before choosing families or boxes, run `font list --contains <TEXT> --json`
  (global, non-mutating; includes `faces` metadata with `family`, `style`,
  `weight`, `post_script_name`, `monospaced`) and `text measure ... --json`
  (global; flags `--content`, `--font-family`, `--font-size`,
  `--font-weight`, `--font-style normal|italic|oblique`, `--line-height`,
  `--letter-spacing`, `--align`, `--max-width`, `--box-size auto|W,H`,
  `--anchor X,Y`, `--anchor-mode legacy|pivot`; returns `font_style`,
  layout, effective box, local_bounds, clipped line count, TextWarning objects
  `missing_font`/`missing_glyph`/`truncated`/`clipped` without rasterizing).
- `status --json` includes `fonts` with `source`, `faces`, `face_count`,
  `families`, `family_count`, `family_names`, `ninocut_fonts`, `user_fonts`,
  `user_fonts_count`, `user_font_faces`, `user_font_family_count`,
  `user_font_families`, `sources`, and optional `error`.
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
- Stale/unreadable session-index entries are skipped during scans. Human
  `session list` warns on stderr; `--json` runs (`session list --json`,
  `render start --json`, `capture --json`) suppress those warnings so stderr
  stays quiet while stdout keeps the JSON envelope. `session list --json`
  reports `skipped` and `unavailable` (`[{"id","message"}]`) payload entries
  instead. Real scan errors still fail typed.

## Codec commands and assets (M24-M26)

Codec CLI commands (all session-scoped except global `codec capabilities` and
`codec hardware`) require `--session-id <ID>` and session-contained paths;
outputs are atomic. `codec hardware --json` reports `available:false`,
`supported:false`, a reason (no cross-platform pure-Rust hardware codec backend
bundled; software codecs deterministic), and `software_codecs`.

```pwsh
ninocut codec capabilities --json                    # global: formats/encode/decode/limits/render_outputs/hardware status
ninocut codec hardware --json                        # global: available:false, supported:false, software_codecs
ninocut codec probe .\media.ogv --session-id <ID> --json   # format + info metadata
ninocut codec vp8 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.av1.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec hevc .\frames .\out.hevc --fps 30 --quality 80 --session-id <ID> --json
ninocut codec prores .\frames .\out.mov --fps 30 --profile 422hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx.mov --fps 30 --profile hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx-audio.mov --fps 30 --profile 444 --audio .\sound.wav --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --fps 30 --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --fps 30 --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec theora .\frames .\out.ogv --fps 30 --quality 80 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec ogg .\sound-flac.ogg .\sound-flac.wav --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.m4a --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.mp4 --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.m4a --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.mp4 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec convert .\sound-opus.m4a .\sound-opus-rt.wav --session-id <ID> --json
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec webp .\frame.png .\frame-lossy.webp --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\anim.webp --fps 30 --lossy --once --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.m4a --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.m4a --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec frames .\anim.webp .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mov .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ivf .\frames-out --session-id <ID> --json
ninocut codec frames .\out.hevc .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ogv .\frames-out --session-id <ID> --json
```

- `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora <png-dir> <out>`: `--fps RATE` default
  30; `--quality 1..=100` default 80 (VP8/AV1/HEVC/Theora); ProRes `--profile
  proxy|lt|standard|422|422hq|4444|4444xq` default 422hq (4444 preserves
  alpha); DNx `--profile lb|sq|hq|hqx|444` default hq (`.mov` `AVdn` output;
  4:2:2 profiles lb/sq/hq/hqx require even width and 444 accepts any width;
  alpha dropped opaque; CBR exact-size samples; <=100000 frames/16384 side/
  1 GiB movie; no field-coded/VBR encode; decode accepts AVdn/AVdh DNxHD
  CIDs 1235..=1260 and DNxHR CIDs 1270..=1274, 8/10/12-bit
  4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha, BT.709/BT.2020);
  optional `--audio WAV` adds one PCM16 little-endian audio track
  (`--audio-codec pcm`/`auto` only, `--audio-bitrate` rejected; 1-8 ch,
  8000..=192000 Hz, no edit lists) for ProRes and DNx MOV. MXF `codec mxf`
  writes `.mxf` with the same profiles/CIDs/even-width/opaque rules: OP1a
  default frame-wrapped VC-3 with optional Broadcast Wave PCM16 audio (1-8 ch
  8000..=192000 Hz, padded to picture duration) or `--op-atom` single-essence
  clip-wrapped VC-3 picture (no audio, audio flags rejected typed); output
  must be `.mxf`, `--audio-codec` pcm/auto, `--audio-bitrate` rejected typed;
  deterministic content-derived package IDs/timecode/zeroed timestamp;
  decode OP1a/OP-Atom VC-3 CIDs 1235..=1260/1270..=1274 to straight RGBA8
  and PCM wave/AES3 ST 331 sound to interleaved PCM16; <=100000 frames/16384
  side/1 GiB movie/8 GiB RGBA, <=1024 tracks/1M audio chunks; unsupported
  picture/sound typed `not_implemented`, malformed/truncated/trailing/
  overlap/cyclic typed `invalid_argument`. Raw APV `codec apv <png-dir>
  <out.apv>` writes deterministic 32-bit big-endian `au_size`-prefixed
  Access Units via pure-Rust `filmcraft-apv` 0.9.0 `encode_raw_au`
  (single-threaded, BT.709 limited-range) with profiles
  `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10`
  default `422-10` (aliases `APV <name>`/`p<name>`/numeric `profile_idc`
  accepted), optional fixed `--qp` (0..=63 at 10-bit, 0..=75 at 12-bit),
  4:2:2 even width required (odd width typed `not_implemented`), 4444
  straight alpha, other profiles drop alpha opaque, `--fps` and audio flags
  rejected typed `invalid_argument`, <=100000 frames/16384 side/64M
  pixels/frame/1 GiB stream/8 GiB RGBA; decode accepts `au_size`-prefixed
  sequences or a single direct `aPv1` Access Unit with bounded <=4096
  PBUs/AU and profile/chroma/depth conformance to straight RGBA8
  (BT.709/BT.2020 limited/full range, limited-range 4:0:0 expansion), strict
  trailing rejection, malformed/truncated/trailing typed `invalid_argument`,
  unsupported profile/layout/limit typed `not_implemented`; video-only, no
  `codec convert` target, not render output. Raw MPEG-2/MPEG-1 video
  (`.m2v`/`.mpv`/`.m1v`; decode-only v1, no encode command) uses pure-Rust
  `filmcraft-mpeg2v` 0.9.0 (default features disabled, single-threaded):
  start-code content detection (sequence header plus sequence extension ->
  `mpeg2video`, else `mpeg1video`), 4:2:0/4:2:2 chroma, field-pair weaving,
  B-frame display order, `repeat_first_field` without duplication,
  quantiser matrices, rational frame rate, odd-dimension crop, limited-range
  integer BT.601/BT.709 to straight RGBA8 with nearest-neighbour chroma
  upsampling, <=1 GiB input/<=100000 frames/<=16384 side/<=64M pixels/<=8 GiB
  RGBA, 4:4:4 and limits typed `not_implemented`, malformed/truncated typed
  `invalid_argument`; video-only. `codec hevc` targets `.hevc` Annex-B,
  `.mp4` (`hvc1`/`hvcC` with optional `--audio WAV --audio-codec
  aac|heaac|pcm --audio-bitrate`), or `.ts` MPEG-TS (`codec h264` also targets
  `.ts` and `.flv`; optional `--audio WAV --audio-codec aac|heaac --audio-bitrate`,
  pcm rejected for .ts/.flv; `.ts` is not a render output but is a scene/timeline
  video asset, asset kind `video_mpegts`, and `.flv` is a scene/timeline video
  asset, asset kind `video_flv`). 8-bit
  4:2:0 opaque except ProRes 4444;
  bounds <=100000 frames, <=16384 side, 512 MiB encoded (VP8/AV1) or 1 GiB
  bitstream/stream others, with 8 GiB decoded RGBA total.
- `codec heaac <input> <output> [--bitrate KBPS default 96, 8..=192]`: WAV ->
  HE-AAC v1 ADTS `.aac` or M4A `.m4a` (`profile: heaac_v1`), or
  `.aac`/`.m4a`/`.mp4` -> WAV; mono/stereo SBR rates 16-96 kHz subject to
  `oxideav-aac` band tables; M4A/MP4 use explicit hierarchical SBR ASC and
  have no gapless edit-list trim; `codec h264 --audio-codec heaac` and render
  `.mp4 --audio-codec heaac` mux H.264+HE-AAC; probe adds `audio_profile`
  (`aac_lc`/`heaac_v1`/`heaac_v2`; HE-AAC v2/PS encode/decode is unsupported,
  probe only classifies the ASC profile). HE-AAC v1 scope is AAC-LC core +
  SBR, mono/stereo, in ADTS/M4A/MP4.
- MPEG-TS (`.ts`, 188-byte packets, PAT/PMT/PCR/PES PTS): `codec h264|hevc
  <png-dir> <out.ts> [--audio WAV --audio-codec aac|heaac --audio-bitrate]`,
  `codec frames <in.ts> <out-dir> [--audio WAV]`, `codec probe` format
  `mpegts`, and `codec convert` audio extraction; deterministic/bounded with
  typed decode/unsupported errors; .m2ts 192-byte packets unsupported.
- FLV (`.flv`, version 1): `codec h264 <png-dir> <out.flv> [--fps RATE]
  [--quality 1..=100 default 80] [--audio WAV --audio-codec aac|heaac
  --audio-bitrate]` (pcm rejected for .flv; deterministic onMetaData script
  metadata; AVC/H.264 Constrained Baseline 8-bit, AAC-LC 1-6 ch or HE-AAC v1
  mono/stereo, one frame/AU per tag, optional end-of-sequence), `codec frames
  <in.flv> <out-dir> [--audio WAV]`, `codec probe` format `flv`, `codec
  convert` audio extraction, `.flv` scene/timeline assets (`video_flv`); strict
  header/tag/PreviousTagSize/AMF0 metadata/AVCC NAL/AudioSpecificConfig
  validation, rejects VP6/VP8/VP9/AV1/Sorenson/MP3/Nellymoser/Speex, encrypted
  metadata, composition-time offsets, subtitles; not a render output; bounds
  input <=512 MiB, mux output <=256 MiB, <=1M tags, <=24-bit tag bytes,
  <=100k video frames, <=1M audio frames, <=2M NALs, timestamps <=7 days.
- `codec ogg <in> <out> [--quality 1..=100 default 80] [--codec opus|vorbis|flac default opus]`:
  WAV -> Ogg Opus (48 kHz 1-8ch; mono/stereo 24-96/32-160 kbps mapping), Ogg
  Vorbis (mono/stereo 8-192 kHz; `--codec vorbis`), or Ogg FLAC mapping
  version 1.0 (lossless 8/16/24/32-bit, 1-8ch 8-192 kHz; `--codec flac`,
  `.ogg`/`.oga`, `--quality` ignored); Ogg Opus/Vorbis/FLAC -> WAV (1-8ch
  decode, gapless; FLAC WAV preserves PCM bit depth; multiplexed CLI WAV
  decode selects first stream in BOS order by default or 0-based `--stream
  INDEX` / `--serial U32`, mutually exclusive, payload `stream_count`).
  Unknown Ogg codecs typed `unsupported`.
- `codec mp3 <in> <out> [--mode cbr|vbr default cbr] [--bitrate KBPS 32..=320 default 192] [--quality 0..=9 default 4 VBR, 0 best/9 smallest]`:
  WAV <-> MP3; explicit `--bitrate` with VBR or `--quality` with CBR fails
  typed `invalid_argument`; LAME gapless trim for CBR and VBR (exact
  round-trip), untrimmed if no valid LAME tag.
- `codec flac <input.wav> <output.flac|.m4a|.mp4>` / `.flac|.m4a|.mp4 -> .wav`: PCM WAV
  8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended FLAC APIs preserving
  bit depth/channels/rate; `.m4a`/`.mp4` write deterministic audio-only FLAC-in-MP4/M4A (`fLaC` sample entry + version-0 `dfLa` STREAMINFO, one FLAC frame per MP4 sample, no video track) and decode writes extended PCM WAV; legacy PCM16 mono/stereo 8-96 kHz `.flac` remains.
- `codec alac <input.wav> <output.m4a|.mp4>` / `.m4a|.mp4 -> .wav`: PCM WAV 16/24-bit mono/stereo 8-192 kHz preserving bit depth/channels/rate; `.m4a`/`.mp4` write deterministic audio-only ALAC-in-MP4/M4A (`alac` sample entry + version-0 `alac` magic cookie, one ALAC frame per MP4 sample, no video track).
- Opus-in-MP4/M4A (`codec convert --codec opus` on `.m4a`/`.mp4`, labels `opus-m4a`/`opus-mp4`): deterministic audio-only `Opus` sample entry + exactly one version-0 big-endian `dOps` (pre-skip 120, input rate 48000, output gain 0, mapping family 0 mono/stereo or family 1 1-8ch), one 20 ms Opus packet per MP4 sample, 48000 media timescale, `stts` 960-sample durations with trimmed final sample, `mdhd` duration = pre-skip + exact input frames, no edit list; `.m4a` `M4A `/`isom`/`mp42`, `.mp4` `isom`/`isom`/`mp41`; bounded decode via reconstructed `OpusHead` with pre-skip/trailing trim, strict entry/dOps/timescale/duration/chunk validation, rejects encryption (`sinf`/`schm`/`tenc`) and `mvex`; <=256 MiB coded/stream, <=64,000,000 PCM samples, <=1,000,000 MP4 samples, 48 kHz 1-8ch; no video+Opus MP4 mux.
- `codec jpeg <in> <out> [--quality 1..=100 default 85]`: PNG <-> JPEG still;
  decode L8/RGB24/CMYK/YCCK(Adobe APP14)/L12/L16 grayscale to opaque RGBA8;
  bounded dimensions/pixels/bytes. JPEG can render directly as `.jpg`/`.jpeg`.
- `codec webp <in> <out> [--fps RATE default 30] [--quality 1..=100 default 80] [--lossy] [--once]`:
  PNG -> lossless still default or lossy with `--lossy`; PNG sequence ->
  animated WebP (`--fps`/`--lossy`/`--once`; default infinite loop, `--once`
  loop count 1; max 4096 frames); `.webp -> .png` still/first frame;
  `codec frames` decodes all animated frames.
- `codec gif <input-dir> <output.gif> [--fps RATE default 30] [--once]`:
  PNG sequence -> animated GIF (default infinite loop; `--once` plays once;
  alpha threshold 128, quantized palette).
- `codec convert <in> <out> [--quality 1..=100] [--bitrate KBPS] [--codec opus|vorbis|flac] [--bit-depth 8|16] [--hotspot x,y]`: (`--hotspot` only `.cur` targets; decimal x,y validated inside the image, default 0,0)
  `--bit-depth 16` applies only to `.png` targets and writes deterministic 16-bit RGBA PNG (16-bit PNG inputs preserved exactly via decode_png16/encode_png16, 8-bit sRGB inputs upsampled v*257, EXR/HDR linear inputs clamped [0,1] + sRGB OETF with highlights clipped; payload `bits_per_channel`); default/`8` normalizes to RGBA8 (16-bit PNG takes high byte). Image inputs PNG/JPEG/WebP/GIF (first frame)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR (.hdr/.pic)/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm (P1-P7)/PSD (composite) -> PNG/JPEG/WebP/
  BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode v1/v2/Bits/PackBits/DirectBits, 1/2/4/8 indexed, 16/24/32 direct, regions, clip/crop/scale; unsupported typed; probe pict)/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb targets only, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha)/TIFF/OpenEXR/HDR (`.hdr`/`.pic`)/ICNS (`.icns`)/AVIF (`.avif`, quality 1..=100 default 80)/HEIF/HEIC (`.heic`/`.heif`, quality 1..=100 default 80, opaque frames only; alpha/sequences/grid/10-bit/HDR typed unsupported)/QOI (`.qoi`, deterministic lossless colorspace-0, channels 3 opaque/4 preserving straight alpha)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c` deterministic lossless RGBA8 via pure-Rust `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT auto/3 levels/1 layer/LRCP; `.jph` decode-only/rejected target; decode `.jp2`/`.j2k`/`.j2c`/`.jph` frame 0 straight-alpha RGBA8 incl. lossy 9-7; 16,384 side/64 Mi px/256 Mi input-output/512 Mi working limits typed unsupported; malformed/truncated/`ihdr`-`SIZ` typed decode; probe `jpeg2000`)/JPEG XL (`.jxl` decode-only via pure-Rust `jxl-oxide` 0.12.6 `default-features = false` no rayon/threads/CMS/C/FFI; raw codestream/box container; keyframe 0 oriented straight-alpha RGBA8, sRGB enum conversion, grayscale expansion, first alpha un-premultiplied, later extra channels ignored; CMYK/CMS/ICC/limits typed unsupported, malformed/truncated typed decode; not a target)/Netpbm (`.ppm`/`.pnm`, deterministic PPM P6 RGB8 dropping alpha; MAXVAL >255/16-bit and unknown PAM tuples typed unsupported)/CUR (`.cur`, deterministic PNG-compressed RGBA8 sides 1..=256, `--hotspot x,y` default 0,0 validated inside image; probe cur)/XBM (`.xbm`, strict ASCII 1-bit: 1 opaque black, 0 transparent; deterministic encode alpha>=128 -> 1, RGB discarded; probe bits 1/blackandwhite_alpha/channels 1)/XPM (`.xpm`, strict XPM3 #RGB/#RRGGBB/#RRGGBBAA/None/background, keys c/m/s/g/g4, 1..=4 char symbols, <=65,536 colors; XPMEXT/named colors/other hex lengths typed unsupported; lossless #rrggbb/#rrggbbaa encode; probe bits 8/rgba/channels 4)/PCX (`.pcx`, deterministic PCX v5 24-bit RGB RLE dropping alpha; decode versions 0/2/3/4/5 raw/per-plane-row RLE, 1/2/4-bit 16-color indexed bpp*planes<=4, 8-bit 256-color VGA-palette indexed, 8-bit 3-plane RGB, 8-bit 4-plane straight RGBA; bpp>8/planes>4/unsupported layouts typed unsupported; probe pcx + bits/channels/color_type/compression)/EMF (`.emf`, deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + 20-byte `EMR_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha; decode strict little-endian 88/100/108+ byte `EMR_HEADER` signature `0x464D4520` version `0x10000` exact `nBytes`/`nRecords` positive bounds/frame, 4-byte-aligned records >=8 bytes, mandatory last `EMR_EOF` exact `SizeLast` no trailing bytes, raster subset `BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` AC_SRC_OVER SRCCOPY identity onto opaque white RGBA8, bounded 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS DIBs; typed unsupported for other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster/limits, decode for malformed; probe `emf` bits 8/channels 4/rgba/metafile/32)/WMF (`.wmf`, deterministic 22-byte placeable inch 1440 + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + 6-byte `META_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha; decode strict optional validated placeable header, standard header type 1/2 version `0x0300` exact word count/`MaxRecord`, word records >=3 by low-byte function, mandatory last `META_EOF` no trailing bytes, raster subset `DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB` SRCCOPY (+DIB_RGB_COLORS) onto opaque white RGBA8 from placeable bbox or positive dest extents, packed DIB <=1 zero pad; typed unsupported for without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version 0x0100/limits, decode for malformed; probe `wmf` bits 8/channels 4/rgba/metafile/32 or format `wmf` without `info` when unsupported)/Sun Raster (`.ras`/`.sun`, deterministic RT_STANDARD type 1 24-bit BGR raw dropping alpha; decode types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps, 16-bit padded rows, strict continuous byte-run RLE; TIFF/IFF/experimental/unknown types, raw colormaps, truecolor colormaps, and other depths typed unsupported; probe sunraster + bits/channels/color_type/compression/video_bits_per_pixel)/SGI RGB (targets .sgi/.rgb, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha; decode .sgi/.rgb/.bw/.rgba verbatim or strict per-row RLE with dimension 1/2/3 and zsize 1..=4 to straight RGBA8, shared/non-monotonic RLE tables accepted, typed unsupported for bpc=2/zsize>4/colormap 1..=3/limits; probe sgi)/PSD (`.psd`, deterministic minimal PSD v1 RGB8/RGBA8 Raw preserving straight alpha, lossless RGBA8 roundtrip; PSB v2/bitmap/indexed/duotone/Lab/multichannel/ZIP typed unsupported; flattened composite only);
  audio inputs WAV/MP3/FLAC (including extended)/AIFF/AIFC/raw AC-3/E-AC-3 (decode-only v1 via pure-Rust `filmcraft-ac3` 0.9.0; bsid 8..=10/11..=16, mono through 5.1 WAV/SMPTE order, E-AC-3 primary substream 0 only, AHT/enhanced coupling/stream type 3 typed unsupported, no CRC/dialnorm/pre-noise/encoder; `.ac3`/`.ec3` targets rejected typed `invalid_argument`)/raw WavPack `.wv` (decode-only lossless v1 via pure-Rust `wavicle` 0.1.0; block version 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, strict block/sub-block/contiguity/CRC/magnitude/declared-total validation, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/trailing typed decode; `.wv` target rejected typed `invalid_argument`)/Ogg Opus/Vorbis/FLAC/
  HE-AAC ADTS/M4A/MP4 (including FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, and Opus-in-MP4/M4A) -> WAV/MP3/FLAC/AIFF/AIFC/Ogg (Opus, Vorbis, or FLAC via
  `--codec`; FLAC `.ogg`/`.oga`)/HE-AAC `.aac`/`.m4a` (plain `.m4a` stays HE-AAC)/audio-only FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`)/audio-only ALAC-in-MP4 `.m4a`/`.mp4` (`--codec alac`)/audio-only Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; `.mp4` requires `--codec flac`, `--codec alac`, or `--codec opus`). AIFF/AIFC PCM supports 8/16/24/32-bit
  1-8ch 8-192 kHz (`NONE`/`sowt`); BMP decodes uncompressed 8/16/24/32-bit
  and encodes deterministic 32-bit BGRA; DDS decodes legacy uncompressed
  bitmask formats (A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8, 24-bit RGB, 16-bit
  R5G6B5/A1R5G5B5/A4R4G4B4, generic masks, L8, A8), DXT1/BC1, DXT3/BC2,
  DXT5/BC3, ATI1/BC4U, ATI2/BC5U, and DX10 formats including BC4_UNORM,
  BC6H_UF16 (95), BC6H_SF16 (96), BC7_UNORM (98), and BC7_UNORM_SRGB (99)
  (top-level mip only, strict block bounds/odd crop; BC7 decodes all eight
  BPTC modes to straight-alpha RGBA8 with the reserved all-zero mode
  transparent black and DX10 OPAQUE forcing alpha 255; BC6H decodes all
  fourteen endpoint modes to opaque RGBA8 through bounded half-float
  linear-to-sRGB conversion with clamped values and opaque-black reserved
  modes; signed BC4S/BC4_SNORM/BC5_SNORM, cubemaps/volume/arrays/DX10
  1D/3D/premultiplied/unsupported typed `unsupported`) and encodes deterministic
  uncompressed A8R8G8B8 BGRA preserving straight alpha; KTX2 decodes 2D 8-bit
  uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB vkFormat values
  (9/16/23/29/30/36/37/43/44/50) and block-compressed BC1_RGB/BC1_RGBA/BC3/
  BC4/BC5/BC6H/BC7/ETC2 UNORM/SRGB
  (131/132/133/134/137/138/139/141/143/144/145/146/147/148/151/152)
  with strict header/index/DFD/KVD validation, BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2
  DFD models, 4x4x1 blocks, block-aligned level 0, partial-block crop, ETC2
  ETC1/ETC2 T/H/planar color + EAC alpha (straight alpha RGBA, opaque RGB),
  straight alpha (BC7) / opaque alpha (BC6H), and level 0 only, and encodes
  deterministic uncompressed VK_FORMAT_R8G8B8A8_UNORM (37) preserving straight
  alpha (BasisLZ/Zstandard/ZLIB/other supercompression, VK_FORMAT_UNDEFINED,
  other vkFormat including BC4_SNORM/BC5_SNORM/BC2/ETC2 punchthrough 149/150/
  EAC_R11 153/154/EAC_R11G11 155/156/ASTC, premultiplied alpha,
  1D/3D/array/cubemaps typed `unsupported`);
  TGA decodes uncompressed/RLE
  true-color 24/32-bit, 8-bit grayscale, and 8-bit color-mapped with all four
  origins and encodes deterministic 24-bit (opaque) or 32-bit BGRA (alpha)
  TGA; ICO decodes type-1 multi-entry PNG/BMP-DIB icons and CUR decodes type-2
  cursors with the same payload validation/selection (entry hotspots validated
  inside bounds and ignored for rendering; encode stores `--hotspot x,y`
  validated inside the image default 0,0; probe cur; valid type-2 TGA remains
  tga); XBM/XPM decode the documented strict ASCII subsets; PCX decodes
  ZSoft versions 0/2/3/4/5 raw/RLE indexed/RGB/RGBA layouts and encodes
  deterministic 24-bit RGB RLE; PICT decodes 512-byte-padded, `PICT`-prefixed,
  and trimmed big-endian v1/v2 QuickDraw records (Bits/PackBits/DirectBits
  Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed PixMaps, 16/24/32-bit
  DirectBits packTypes 0/1/2/3/4, white opaque canvas, clip/region/crop/scale)
  and encodes deterministic 512-byte-padded v2 DirectBitsRect 32-bit packType 4
  planar PackBits RGB dropping alpha (width <= 4095; unsupported opcodes/layouts
  typed); Sun Raster decodes big-endian 32-byte headers
  (types 0/1 raw BGR, 2 continuous byte-run RLE with 0x80 0x00 literal escape
  and count+1 runs across padded rows, 3 raw RGB for 24/32-bit), depths
  1/8/24/32, equal-RGB colormaps and grayscale/black-and-white defaults,
  16-bit padded rows, and opaque alpha with ignored leading pad for 32-bit,
  rejecting TIFF/IFF/experimental/unknown types, raw colormaps, truecolor
  colormaps, and other depths typed, and encodes deterministic type 1 24-bit
  BGR raw dropping alpha; SGI RGB decodes big-endian 512-byte headers (magic
  474, storage 0/1, bpc 1 only with bpc=2 typed unsupported, dimension 1/2/3
  validated against zsize 1..=4, colormap 0 only, pixmin/pixmax/dummy/imagename
  ignored), planar bottom-to-top no-padding rows (SGI lower-left origin), 1..=4
  channels (opaque gray / grayscale+straight alpha on dimension 3 / opaque RGB /
  straight RGBA), exact verbatim bytes, strict RLE STARTTAB/LENGTHTAB absolute
  offsets after header (nonzero ranges inside file, no trailing after furthest
  end, shared/non-monotonic rows accepted per spec) and strict per-row packets
  (0x00 terminator, high-bit literals 1..=127, low-bit runs 1..=127, 0x80
  rejected, exact width, no truncation/overrun/trailing), bounded 16,384
  side/64 Mi px/256 MiB, and encodes deterministic verbatim 24-bit RGB planar
  bottom-to-top dropping alpha; .bw/.rgba are decode/asset extensions; XWD decodes always-big-endian version 7 headers and XWDColor tables (byte_order at offset 28 only selects LSBFirst 0/MSBFirst 1 pixel data word/bit order; other values typed decode errors), header_size >= 100 (ignored window name), exact color table + data length, ZPixmap 1/8/16/24/32 TrueColor masks/indexed/grayscale, optional TrueColor tables <= 65,536 entries validated and ignored, XYBitmap 1-bit, and XYPixmap depth 1..=32 with Xlib xoffset/bitmap_unit/bitmap_pad/bit_order/byte_order normalization and rounded stride validation, strict palette/masks/padding/bounds, opaque RGBA8 alpha 255, DirectColor/unsupported variants typed unsupported, and encodes deterministic big-endian header + byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks dropping alpha; probe xwd; DPX decodes strict big/little-endian SDPX/XPDS 768-byte file + 640-byte image headers (V1.0/V2.0, generic >=1408, header-sum/image-offset bounds, encryption 0/0xFFFFFFFF, ignored metadata, single element, orientation 0) with Luma 6/RGB 50/RGBA 51 straight alpha/ABGR 52, 8/16-bit raw packing 0, 10-bit packed/filled Method A/B (3 samples/word, ignored pad bits), round-to-nearest 10/16->8 scaling, raw encoding 0 only, element offset 0/0xFFFFFFFF/equal, eol/eoa padding validated exact span, opaque alpha when absent, typed decode/unsupported on truncation/trailing/multi-element/RLE/limits; encode writes deterministic big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048 (generic 1664/industry 384/user 0, ditto 1, encryption 0xFFFFFFFF, zeroed headers, `(R<<22)|(G<<12)|(B<<2)` words, alpha dropped opaque, exact 8-bit roundtrip); probe dpx bits 8/10/16/channels 1/3/4/color type/raw/video_bits_per_pixel; Cineon decodes strict big-endian 1024-byte headers (magic 0x802A5FD7, generic >=1024, header-sum/image-offset bounds, ignored metadata/descriptors/transfer hints), orientation 0, exactly 3-channel 10-bit RGB big-endian 32-bit words with validated eol/eoi padding in the exact span, round-to-nearest 10->8 scaling to opaque RGBA8 without log conversion, typed decode/unsupported on truncation/trailing/offset/other bit sizes/channels/packing/interleave/sign/sense/limits; encode deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 (zeroed metadata, alpha dropped opaque, exact 8-bit roundtrip); probe cineon bits 10/channels 3/color type rgb/raw/video_bits_per_pixel 30; EMF decodes strict little-endian streams (bounds 16,384 side/64 Mi px/256 MiB input-output-working): first `EMR_HEADER` 88/100/108+ bytes multiple of 4 signature `0x464D4520` version `0x10000` exact `nBytes`/`nRecords` reserved 0 positive `rclBounds`/`rclFrame` bounded non-overlapping description/pixel-format ranges, 4-byte-aligned records >=8 bytes, exactly one header, mandatory last `EMR_EOF` exact `SizeLast` no trailing bytes, canvas from `rclBounds`; raster subset `EMR_BITBLT` 76, `EMR_STRETCHBLT` 77, `EMR_SETDIBITSTODEVICE` 80, `EMR_STRETCHDIBITS` 81, `EMR_ALPHABLEND` 114 (AC_SRC_OVER, BlendFlags 0, AlphaFormat 0 or AC_SRC_ALPHA 1 requiring 32-bit source), SRCCOPY + identity transform only, bounded DIB 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, nearest-neighbor/mirror/clip onto opaque white RGBA8; no-op records skipped; other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster typed unsupported naming the record; malformed/truncated/mismatched/trailing typed decode; encode deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + 20-byte `EMR_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha opaque exact 8-bit roundtrip; probe emf bits 8/channels 4/rgba/metafile/video_bits_per_pixel 32; WMF decodes strict little-endian streams (bounds 16,384 side/64 Mi px/256 MiB input-output-working): optional validated 22-byte placeable header (key `0x9AC6CDD7`, reserved 0, XOR checksum, positive bbox), 18-byte standard header (type 1/2, 9 words, version `0x0300`; `0x0100` unsupported), exact 32-bit word count, `MaxRecord >= 3` within records, records >=3 words by low-byte function, mandatory last `META_EOF` 0x0000 of 3 words no trailing bytes, canvas from placeable bbox or max positive destination extents; raster subset `META_DIBBITBLT` 0x40 (high byte 9), `META_DIBSTRETCHBLT` 0x41 (high byte 11), `META_SETDIBTODEV` 0x33, `META_STRETCHDIB` 0x43 with SRCCOPY/DIB_RGB_COLORS only, packed DIB <=1 zero pad, 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, nearest-neighbor/mirror/clip onto opaque white RGBA8; no-op functions skipped; without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster typed unsupported naming the function; malformed/truncated/mismatched/trailing typed decode; encode deterministic 22-byte placeable (inch 1440) + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + 6-byte `META_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA dropping alpha opaque exact 8-bit roundtrip; probe wmf bits 8/channels 4/rgba/metafile/video_bits_per_pixel 32 or format `wmf` without `info` when unsupported; ICO encodes single
  PNG-compressed 32-bit RGBA8 1..=256 px; CUR encodes the same PNG entry with
  hotspot. TIFF decodes first-page
  8-bit grayscale/RGB/RGBA (uncompressed/Deflate/LZW) and encodes deterministic
  uncompressed RGBA8; OpenEXR decodes single-part scanline/single-level tiled
  half/float RGB(A) or Y (uncompressed/RLE/ZIP1/ZIP16/PIZ) to linear HDR RGBA
  and encodes deterministic uncompressed float32 RGBA (RGBA8 conversion clamps
  RGB, applies sRGB OETF, linearly clamps alpha; encode linearizes sRGB);
  Radiance HDR decodes RGBE/XYZE headers, new-style RLE and old-style/raw
  scanlines and signed X/Y orders to linear f32 RGBA/RGBA8 (alpha 1.0) and
  encodes deterministic RGBE RLE/raw (alpha discarded); ICNS decodes modern PNG
  entries and legacy ARGB/RGB RLE entries with masks (largest area, highest bit
  depth, lowest index), rejects JPEG 2000/metadata types typed, and encodes a
  single PNG-bearing entry for square sides 16..=1024 (alpha preserved). Defaults: JPEG 85, Ogg 80, Opus-in-MP4 80, MP3 192,
  HE-AAC 96. `--quality` only JPEG/Ogg/Opus-in-MP4; `--bitrate` only MP3/HE-AAC `.aac`/`.m4a`;
  `--codec` only Ogg (`opus`/`vorbis`/`flac`) and FLAC/ALAC/Opus-in-MP4 (`.m4a`/`.mp4` with `flac`, `alac`, or `opus`); inapplicable flags fail typed; payload labels include
  `aac-he`, `jpeg2000`, `aiff`, `aifc`, `ac3`, `eac3`, `wavpack`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `dpx`, `cineon`, `emf`, `wmf`, `xwd`, `sunraster`, `sgi`, `tiff`, `exr`, `hdr`, `icns`, `ogg-vorbis`, `ogg-opus`, `ogg-flac`, `flac-m4a`/`flac-mp4`, `alac-m4a`/`alac-mp4`, `opus-m4a`/`opus-mp4`.
- `codec probe` recognizes PNG/PNG-sequence/GIF/WebP/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/EXR/HDR/ICNS/AVIF/HEIF/QOI/JPEG XL/JPEG 2000/Netpbm/PSD/WAV/AVI/MP4/MP3/
  FLAC/AC-3/E-AC-3/WavPack/AAC-ADTS/Ogg/Ogg Theora/WebM/Matroska/IVF-VP8/IVF-AV1/HEVC/ProRes/DNx/MXF/APV/raw MPEG-2/MPEG-1 video (start-code content-detected `mpeg2video`/`mpeg1video`) and
  adds `info` (container, dimensions, frame rate/count, duration,
  has_video/has_audio, PNG additive `image_bits_per_channel`/`image_color_type`,
  DDS additive `video_bits_per_pixel`/`video_pixel_format`/`image_compression`, KTX2 additive
  `image_vk_format`/`image_type_size`/`image_mip_levels`/`video_pixel_format`/`image_compression`
  (raw/bc1/bc3/bc4/bc5/bc6h/bc7/etc2/etc2a), QOI/JPEG XL/JPEG 2000/Netpbm/PSD/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster/SGI RGB
  additive `image_channels`, XBM bits 1 + `blackandwhite_alpha`, XPM bits 8 +
  `rgba`, PCX bits 1/2/4/8 + `indexed`/`rgb`/`rgba` + `image_compression` raw/rle,
  PICT bits pixelSize/component or 1 + `rgb`/`rgba`/`indexed`/`grayscale` +
  channels 1/3/4 + `image_compression` raw/packbits,
  Sun Raster bits 1/8 + `blackandwhite`/`grayscale`/`indexed`/`rgb`/`rgba` +
  `image_compression` raw/rle + `video_bits_per_pixel` 1/8/24/32, SGI RGB bits 8 +
  `grayscale`/`grayscale_alpha`/`rgb`/`rgba` + channels 1/2/3/4 +
  `image_compression` raw/rle + `video_bits_per_pixel` 8/16/24/32, XWD bits max-mask-width/index-bits/1/8/16 + rgb/indexed/grayscale/blackandwhite + channels 3/1 + `image_compression` raw + `video_bits_per_pixel`, DPX bits 8/10/16 + grayscale/rgb/rgba + channels 1/3/4 + `image_compression` raw + `video_bits_per_pixel` bit_size*channels, Cineon bits 10 + rgb + channels 3 + `image_compression` raw + `video_bits_per_pixel` 30, EMF/WMF bits 8 + rgba + channels 4 + `image_compression` metafile + `video_bits_per_pixel` 32 (WMF probe falls back to format `wmf` with no `info` for unsupported records),
  plus QOI `image_colorspace` (`srgb`/`linear`), JPEG XL `image_bits_per_channel`/`image_color_type` (rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha)/`image_colorspace` (rgb/gray/xyb/unknown/cmyk) and `frame_count: 1` for non-animated inputs (omitted when animated), JPEG 2000 `image_bits_per_channel` (SIZ precision)/`image_color_type` (grayscale/grayscale_alpha/rgb/rgba/indexed/yuv/yuva)/`image_colorspace` (rgb/gray/ycbcr/unspecified) and `frame_count: 1`, Netpbm
  `image_color_type` (`blackandwhite`/`grayscale`/`rgb`/
  `blackandwhite_alpha`/`grayscale_alpha`/`rgba`), and PSD `image_color_type`
  (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/`cmyk_alpha`),
  `image_color_mode` (`rgb`/`grayscale`/`cmyk`), and `image_compression`
  (`raw`/`rle`),
  audio sample rate/channels/sample frames/duration,
  additive `audio_bits_per_sample` for FLAC-in-MP4/M4A or ALAC-in-MP4/M4A; `Opus` reports `audio_codec: opus`, rate 48000, no bits per sample and pre-skip-trimmed sample frames/duration; optional codec labels).
  PNG 16-bit APIs (`decode_png16`/`encode_png16` raw sRGB RGBA16, `decode_png_hdr`/`encode_png_hdr` linear HdrFrame via sRGB EOTF/OETF with clamp [0,1]) accept 16-bit gray/GA/RGB/RGBA interlaced or not; 1/2/4/8-bit/indexed unsupported there; bounds 256 MiB/16,384 side/64 Mi pixels/64 MiB png intermediate, HdrFrame output <=256 MiB (<=16,777,216 px).
  `codec frames` decodes all new video containers
  (including HEVC `hvc1` MP4 + PCM16/AAC-LC/HE-AAC v1 audio), animated
  GIF/WebP (all frames), JPEG/PNG (16-bit PNG normalized to RGBA8)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR/ICNS/QOI/JPEG XL/JPEG 2000/Netpbm/PSD, AVI/MP4/WebM to numbered PNGs;
  `--audio WAV` only for containers with audio (MP4/AVI/WebM/Matroska);
  silent/new video and audio-only Ogg reject `--audio` typed. `codec frames`
  reads inputs up to 2 GiB fully into memory and retains all decoded frames as
  RGBA8 under the shared 8 GiB `MAX_NATIVE_DECODED_BYTES` budget (356
  1920x1080 frames = 2,952,806,400 bytes ~2.75 GiB fits; 4K UHD 60 frames
  ~1.99 GiB fits; larger decodes fail typed `unsupported`/`not_implemented`
  with `decoded ... exceeds the native size budget`). Budget RAM for decoded
  frames plus input and PNG output buffers; see `docs/codecs.md`.
- Asset extensions accepted by import/relink/validate: `png` (including 16-bit PNGs normalized to RGBA8 for compositing by the bounded codec decoder), `gif`, `webp`,
  `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `glb`, `gltf`, `mp4`, `webm`, `avi`, `ts`, `flv`, `wav`, `mp3`,
  `flac`, `aiff`, `aif`, `aifc`, `caf`, `ac3`, `ec3`, `wv`, `ogg`, `oga`, `opus`, `m4a`. Multi-frame GIF/WebP assets store all frames/delays/loop
  metadata and animate on image nodes at the playhead and timeline image
  clips at source time; finite loops hold the last frame; cache hash includes
  frames/timing. MP3/FLAC/Ogg and raw AC-3/E-AC-3/WavPack (decode-only v1; kinds `audio_ac3`/`audio_eac3`/`audio_wavpack`, `.wv` via pure-Rust `wavicle` 0.1.0, mono/stereo 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, no encoder; `codec frames` rejects them audio-only) audio assets work in timeline/`audio analyze`;
  `audio analyze` also accepts extended FLAC, AIFF/AIFC, HE-AAC ADTS/M4A/MP4, and FLAC/ALAC/Opus-in-MP4/M4A files. See
  `docs/codecs.md`.

## Output contract and exit codes

Parse exactly one `ninocut.cli/v1` JSON envelope from stdout. Exit codes:
`0` success, `2` invalid_argument/usage (including codec decode/encode/limit
errors and render codec `unsupported`), `10` not_implemented (stubs and
codec-command `CodecError::unsupported`), `20` not_found (missing entities or
unknown/inactive session ID), `30` invalid_state (missing `--session-id`,
out-of-folder path, conflicting state), `40` I/O, `50` internal (including
render encode failures). Strict-warning failures return a non-zero typed error
envelope with the warnings and no incomplete output.

WASM plugin fuel exhaustion during render/export is reported as
`invalid_argument` (exit 2) with the effective budget in the message (host
code `plugin.fuel_exhausted`). `render start --dry-run --json` reports bounded
per-call `plugin_fuel` estimates (never predicted `fuel_used`; node estimates
are static and null when unknown), and explicit bounded overrides are v3
`effect.fuel_limit` or `--effect-fuel-limit U64` (10000..=16000000000,
precedence CLI > manifest > default).

Use `inspect` for verification: frame/timeline metadata, `--reference` for
SSIM/PSNR/pHash, `--values` for sampled animation values, `--sheet DIR` for a
storyboard contact sheet + manifest, `--evidence DIR` for an evidence pack, and
`node query` for filtered bounds/effective state. See the `visual-inspection`
skill.