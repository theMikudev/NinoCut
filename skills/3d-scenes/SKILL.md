---
name: ninocut-3d-scenes
description: Import glTF/GLB assets into NinoCut, place Mesh3D nodes with the CLI (including bulk node import/query), understand animation playback, full 3D GPU parity (PBR textures/lights/depth/skinning/warnings), renderer/backend fallback warnings, current 3D composition limits, and M26 codec/render facts (all-format split, mastering, codec hardware, fonts).
---

# NinoCut 3D Scenes

NinoCut imports glTF 2.0 and GLB with meshes, PBR materials, textures, skins,
animations, cameras, and `KHR_lights_punctual` lights. The importer and CPU
rasterizer are deterministic; Mesh3D nodes composite as native image layers
and play their first animation on the shared render timeline.

Every project/asset/render/inspect command requires an active folder-owned
session from `ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` and keep assets/outputs inside that folder. Discover flags
with `capabilities --json [COMMAND]` (flags metadata includes `aliases`).
`docs/codecs.md` is the codec/render/asset reference; `codec capabilities
--json`, `codec hardware --json`, `font list`, `text measure`, and `audio
instruments` are global non-mutating commands; `font import`/`font remove`
are global mutating user-font commands.

## Import and place a Mesh3D node (CLI workflow)

```pwsh
# source must already be inside the session folder; asset import copies it atomically
ninocut asset import .\model.glb --id hero --session-id <ID> --json
ninocut node create --kind mesh3d --id model --asset hero --size 640,360 --position 960,540 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut node bounds model --session-id <ID> --json
ninocut inspect --frame 0 --values --backend cpu --session-id <ID> --json
ninocut render start --output model-preview.png --frame 0 --backend cpu --strict-warnings --session-id <ID> --json
```

M24/M25 bulk authoring and querying work for Mesh3D nodes too: `node import
FILE [--parent ID] [--replace]` imports complete Node JSON arrays or
`{"nodes":[...]}` atomically, `node query --kind mesh3d` returns preorder
bounds/effective state at `--frame/--fps`, and `animation evaluate <node>
--frame N` samples scene-node animation channels (not glTF internal clips).

- Supported asset extensions overall are `png`, `gif`, `webp`, `jpg`, `jpeg`,
  `glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`, `mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`;
  3D assets are `glb` and `gltf`. External buffers and images are constrained
  to the asset directory; path traversal and remote schemes are rejected.
  Missing external images are reported as diagnostics; missing buffers fail the
  import. M24/M25 GIF/WebP/JPEG image assets apply to 2D image nodes/timeline
  image clips and codec commands, not to 3D model textures.
- A Mesh3D node carries an asset id and optional `size` (viewport
  `--size W,H` / `--clear-size`). Without `size`, it renders at scene
  dimensions. Use `--anchor-mode pivot` for predictable centered placement;
  the default legacy anchor mode applies the historical double-anchor offset.
  The node transform, opacity, masks, effects, and blend mode composite the
  rendered image layer; Mesh3D does not support solid fill/stroke material or
  per-pixel depth with 2D layers.
- If the asset is missing, the renderer emits `missing_3d_asset` instead of
  silently dropping the node. Read all warnings; use `--strict-warnings` for
  deliverables.

The `ninocut-3d` Rust API also exposes `Scene3D`, nodes, meshes, materials,
images, cameras, lights, skins, and animations for tooling:

```rust
let scene = ninocut_3d::import("model.glb")?;
```

## Rendering, cameras, and animation

- CPU backend: deterministic CPU rasterizer (reference). GPU backend: the
  engine attempts the GPU 3D renderer and uses it when available, otherwise
  reports `gpu_3d_unavailable` (or `gpu_3d_fallback` when a GPU render fails)
  and uses the CPU rasterizer. Use `--backend cpu` for reproducible reference
  checks.
- 3D GPU parity (M26): the headless wgpu 3D renderer (Vulkan preferred then
  DX12, `Rgba16Float` target + `Depth32Float`) supports PBR textures
  (base-color/MR/normal/occlusion/emissive with CPU sampler semantics),
  ambient + directional/point/spot lights up to the shared light limit,
  per-pixel depth testing, alpha modes (opaque/mask/blend), double-sided/
  culling, skinning, node hierarchy, perspective/orthographic cameras, near
  clipping, and animation playback, with the same warning/report set as CPU.
  Parity tests allow 2 8-bit code values for opaque output and 3 for
  alpha-blended output; GPU output is deterministic on a fixed adapter/driver.
  Windows WARP and Linux Mesa lavapipe GPU tests run in CI with
  `NINOCUT_REQUIRE_GPU=1` and required 2D/3D adapter smoke tests; local runs
  without an adapter skip when the variable is unset. GPU 3D reports real
  occlusion-query-derived `triangles_rasterized`, shared deterministic
  `triangles_clipped`, and deterministic `triangles_culled` (clip/projection
  classifier + occlusion queries, CPU parity); `fragments_written` remains 0
  as an explicitly unavailable counter (DX12/WARP lacks pipeline statistics,
  occlusion queries are boolean only).
  Submitted primitives/instances/triangles, light counts, degenerate
  triangles, and warnings are reported. Unsupported GPU resources return a typed
  `GpuRender` error so the engine's fallback warning stays accurate.
- A glTF camera is used when present; otherwise a deterministic perspective
  fallback camera is used. If no usable camera can be constructed the renderer
  warns (`3d_camera_error`); 3D render failures warn `3d_render_error`.
- When the model has animations, the **first animation** plays on the shared
  render timeline with looping enabled, sampled at exact rational frame times.
- Verify motion by rendering frames at start and midpoint (and a
  `inspect --timeline START:END --sheet DIR` storyboard): identical frames mean
  sampling/asset wiring is wrong. `inspect --frame N --values` shows sampled
  animation channels for the scene node; `node query --kind mesh3d --frame N`
  reports bounds/effective state.
- Render formats (M24-M26): extension selects output - `.mp4` (H.264/AAC or
  PCM, HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` plus AAC-LC/HE-AAC), `.png` (one frame), `.jpg`/`.jpeg` (one JPEG still frame, silent),
  `.webm` (VP9/Opus default or AV1 with `--video-codec av1`, or silent), `.gif` (animated, silent),
  `.webp` (single-frame lossless, silent). `--split N` (2-32) works for all
  formats (single-frame PNG/JPEG/WebP fail typed frame-count error);
  `--mastering` (MP4/WebM with audio; requires audio) enables multiband
  compressor + 4x true-peak limiter + target LUFS (default -14; `--target-lufs`
  requires `--normalize-audio` or `--mastering`; without `--mastering`
  normalize stays linear gain + -1 dBFS ceiling). Silent formats reject
  audio/normalize/mastering/target-lufs flags. Unsupported combinations fail
  typed. `render start --dry-run` validates format/audio-mastering/encoding/
  fonts and returns a `dry_run: true` plan with `warnings` empty on a valid
  plan (invalid combinations fail typed) without writing media or creating
  directories; summaries include `format`, `video_codec`, `audio_codec`, and
  `audio.mastering` when enabled; GPU 2D full feature parity applies to
  composited 2D nodes (explicit `gpu_cpu_fallback` only adapter limits/
  validation).
  Codec commands: `codec capabilities` and `codec hardware` (global;
  deterministic pure-Rust hardware framework probe available:false in CI with
  backends/extension point, optional dispatch software fallback, no fake
  support), `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora`, `codec heaac`,
  `codec jpeg`, `codec ogg` (Opus/Vorbis/FLAC encode+decode; WAV decode `--stream INDEX` or `--serial U32`, payload `stream_count`), `codec mp3`
  (CBR/VBR+gapless), `codec flac` (extended 8/16/24/32-bit), `codec alac`
  (16/24-bit mono/stereo 8-192k; `.m4a`/`.mp4` ALAC-in-MP4/M4A), `codec webp`
  (lossy/animated), `codec convert` (audio inputs include raw AC-3/E-AC-3 and raw WavPack `.wv` via pure-Rust `wavicle` 0.1.0 decode-only v1; `.ac3`/`.ec3`/`.wv` targets rejected typed; audio targets WAV/MP3/FLAC/AIFF/AIFC/CAF/Ogg Opus/Vorbis/FLAC
  via `--codec`/HE-AAC `.aac`/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4 via `--codec`; Opus `.m4a`/`.mp4 --codec opus` is 48 kHz 1-8ch `Opus`/`dOps`, labels `opus-m4a`/`opus-mp4`), `codec gif`, `codec probe` (format + `info` labels),
  `codec frames` (all new containers + all animated GIF/WebP frames; audio
  only for containers with audio; raw AC-3/E-AC-3 and raw WavPack are audio-only
  and rejected typed; raw MPEG-2/MPEG-1 video `.m2v`/`.mpv`/`.m1v` is
  decode-only v1 via pure-Rust `filmcraft-mpeg2v` 0.9.0 with no encode command,
  start-code content detection `mpeg2video`/`mpeg1video`, 4:2:0/4:2:2 chroma,
  field-pair weaving, B-frame display order, odd-dimension crop, limited-range
  integer BT.601/BT.709 to straight RGBA8, <=1 GiB/<=100000 frames/<=16384
  side/<=64M pixels/<=8 GiB RGBA, 4:4:4 and limits typed unsupported,
  malformed/truncated typed decode, video-only). `font list`, `text measure`, and `audio
  instruments` are global non-mutating helpers; `font import`/`font remove`
  are global mutating. JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`) is decode + deterministic lossless encode v1 via pure-Rust `oxideav-jpeg2000` 0.0.22 (decode JP2/JPH/raw J2K frame 0 to straight-alpha RGBA8 including lossy 9-7; encode RGBA8 deterministically to `.jp2` or raw `.j2k`/`.j2c`; `.jph` decode-only and rejected as target; not a render output; probe `jpeg2000`). Raw MPEG-2/MPEG-1 `.m2v`/`.mpv`/`.m1v` are `video_mpeg2`/`video_mpeg1` video-only assets (decode-only v1, no encoder, not render outputs). See `docs/codecs.md`.

## Safe workflow

1. Validate the asset with the importer (mesh/node/material/animation counts and
   bounds) and import it through `asset import`.
2. Keep model creation external; NinoCut is not a modeling suite.
3. Use a camera named in the glTF and record its transform in the scene.
4. Render frames at the animation start and midpoint with `--backend cpu` and
   compare them; fix asset/camera/timing warnings before compositing.
5. Composite 2D/HTML over the rendered Mesh3D layer, then inspect the result
   with multiple frames/contact sheet and check bounds for out-of-frame content.

## Limits

- Morph-target geometry, vertex colors, and JPEG/WebP/KTX2 textures are not
  interpreted (3D textures are PNG only; M26 JPEG/WebP support is for 2D image
  assets/codec commands, not 3D texture decoding). Both CPU and GPU 3D
  renderers report the same `unsupported_primitive_mode`/`texture_unavailable`/
  `texture_decode_failed` warnings.
- Animation blending across multiple clips is not implemented; only the first
  animation plays (looping).
- Mesh3D composites as an image layer; per-pixel depth between 3D and 2D layers
  is not implemented. Only ambient/key and glTF punctual lights in the shared
  light budget are used.
- Embedded JavaScript/HTML scenes cannot script 3D; use CLI nodes and standard
  animation channels. HTML frame export treats Mesh3D as a per-node raster
  fallback layer (see `html-scenes`).
- Checkpoints (`checkpoint create|list|restore|compare`) are snapshots of scene
  state; stop sessions with `session stop --id <ID>` so the watcher save
  flushes.
