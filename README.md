<h1 align="center">
  <img src="https://github.com/theMikudev/NinoCut/blob/d59b9962c84017ee18b7afe0635dec0cadf99576/assets/ico.png" width="44" height="44" align="top">
  NinoCut
</h1>

<p align="center">
  <a href="https://github.com/theMikudev/NinoCut/releases"><img src="https://img.shields.io/github/v/release/theMikudev/NinoCut?style=flat-square&label=latest%20release" alt="Latest release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="License" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.85%2B-000?style=flat-square&logo=rust&logoColor=white" alt="Rust" /></a>
  <a href="#installation"><img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-blue?style=flat-square" alt="Platforms" /></a>
  <a href="https://github.com/theMikudev/NinoCut/stargazers"><img src="https://img.shields.io/github/stars/theMikudev/NinoCut?style=flat-square" alt="Stars" /></a>
  <a href="https://github.com/theMikudev/NinoCut/forks"><img src="https://img.shields.io/github/forks/theMikudev/NinoCut?style=flat-square" alt="Forks" /></a>
</p>
<p align="center"><strong>Headless, deterministic AI-native video editor in Rust — JSON CLI, GPU renderer, native codecs, and agent skills.</strong></p>

NinoCut is a video editing engine for AI agents and automation.(tip as a humane don´t even try to use it) There is no GUI
and no interactive timeline: every capability is a JSON CLI command backed by a
native Rust engine, built to be fast, small, reproducible, and easy for AI tools
to drive.

## Why NinoCut?

- **100% Rust.** The engine, renderer, CLI, codecs, plugins, installer, and
  updater are written in Rust; only repository and workflow files live outside
  Rust.
- **Built for AI, not clicks.** Every feature is native through the JSON CLI:
  stable envelopes, capability discovery with per-command flag/alias metadata,
  precision bulk authoring (`node import`, `node query`, `animation clip
  import`, `animation channel set-keyframes`), precision inspection without
  rendering (`font list`, `text measure`, `animation evaluate`, `codec
  probe` `info`), dry-run render planning, concurrent sessions, a zero-trial
  skill playbook, and bundled skills mean fewer round trips and fewer tokens.
- **Own codecs optimized for video editing.** Native pure-Rust PNG/APNG,
  GIF, lossless/lossy/animated WebP, JPEG (including CMYK/YCCK/L12/L16
  decode), MJPEG AVI/MP4, H.264/AAC-LC/PCM MP4, VP9/Opus WebM, VP8/AV1 IVF,
  HEVC Annex-B, ProRes MOV, Ogg Theora, PCM WAV, MP3 (CBR/VBR + gapless LAME
  trim), FLAC (8/16/24/32-bit, 1-8ch, 8-192 kHz), HE-AAC v1 ADTS, and Ogg
  (Opus 1-8ch encode/decode, Vorbis mono/stereo encode + 1-8ch decode) I/O are
  built directly into the engine, with bounded decode limits, typed errors,
  magic-byte probing with media `info`/Ogg `stream_count`, deterministic
  software codecs, and an optional maintainable hardware codec backend layer
  whose deterministic probe reports `available:false` on hosted CI without
  hardware MFTs (Windows Media Foundation hardware-only H.264/HEVC decode/encode
  with safe byte-identical software fallback; Linux placeholder; compile-time
  `HardwareBackend` extension point; no system runtime or fake acceleration).
  Conversion
  commands are `codec vp8|av1|hevc|prores|theora|heaac|jpeg|ogg|convert|gif|webp|mp3|flac`
  plus `codec frames`/`codec capabilities` (see [docs/codecs.md](docs/codecs.md)).
- **Folder-owned sessions + adaptive resource limiter.** Each session needs an
  existing project folder (one live session and one project per folder), keeps
  state/snapshots in `<folder>/.ninocut/`, runs a small per-session watcher that
  autosaves, and requires the returned session ID on every project/media/output
  command. Sessions sample system and process usage in auto mode with a minimum
  allocation floor, or use a custom fixed limit or `--no-limit`, evicting caches
  and throttling work before the PC runs out of resources.
- **Extensible.** Effect-only, sandboxed WebAssembly plugins built with our
  self-contained SDK: rich v3 manifests/ABI v2 (typed and animatable
  parameters, presets, extra inputs, rgba8/rgba32f output, custom output
  dimensions/bounds via `output { format/width/height/offset_x/offset_y; }`
  and manifest `output.dimensions = "custom"`, multipass/HDR DSL)
  plus v3 audio plugins (`effect.media = "audio"`, ABI
  `ninocut.audio-effect/v1`, `process_audio`, `audio { ... }` DSL, 1-8
  channels/8000-192000 Hz, `max_audio_samples` limit) and legacy v2 support,
  plugin-shipped `SKILL.md` skills, GitHub-topic marketplace and official
  multi-effect suite support, and one-command official suite install
  (`plugin install-official`). Custom-sized v3 plugin output renders with
  host-validated dimensions/bounds at render time (single-frame stills encode
  at plugin output dimensions; multi-frame GIF/WebM/MP4 require identical
  final frame sizes and fail typed if a plugin varies them; `--split` applies
  the plugin in the parent after merging raw frames; summaries report final
  output `width`/`height`; dry-run reports planned/source dimensions).
  Audio plugins run via `audio effect` and render `--audio-effect-plugin`
  flags. Bundled agent skills cover 3D scene, rendering, and plugin
  authoring/usage workflows.

## Real statistics

| Metric | Value |
| --- | --- |
| NinoCut 2-hour soak peak RSS | **47.06 MiB** (49,344,512 bytes) |
| Frames rendered in the 2-hour soak | **180,695** frames, **0 errors**, **0 determinism mismatches** |
| Frame cache peak in the soak | **31.86 MiB** under a 32 MiB budget |
| After Effects 2025 published minimum RAM | **16 GB** (Adobe system requirements) |
| NinoCut instances fitting in that minimum RAM | **≈ 340–348** (16 GB ÷ 47.06 MiB) |
| CI coverage | Windows (`windows-latest`) and Linux (`ubuntu-latest`; Linux portability job on `ubuntu-22.04` with GLIBC 2.35 baseline) |
| Bundled agent skills | **8** `SKILL.md` files + `skills/README.md` |

The NinoCut numbers come from the checked-in `docs/soak-report.json` run
(continued rendering, deterministic repeats, cache budget, and memory measured
on Windows). The After Effects figure is Adobe's published minimum RAM
requirement, not a measured idle working set; it is shown as a scale reference.

![NinoCut usage benchmark: idle vs active load for 10, 50, and 100 concurrent instances](docs/usage-benchmark.svg)

After every successful release, the benchmark workflow launches 10, 50, and 100
concurrent NinoCut instances both idle and under active render load on a clean
Windows runner. It records RAM, CPU, and GPU memory where the runner exposes it,
then commits the updated graph and raw numbers to
[`docs/usage-benchmark.json`](docs/usage-benchmark.json) together with the
current release version.

## Features

- **Rendering:** headless GPU (`wgpu`) renderer with full 2D parity for
  gradients, vector paths, masks, HTML/CSS parse effects (`html_parse`:
  blur/shadow/glow/color adjust, nested groups/masks/effects), non-normal
  blends, clips, groups and opacity
  over `RGBA16F` intermediates without `gpu_cpu_fallback` (explicit fallback
  only for adapter/resource limits; fixed adapter/driver deterministic within
  ~6-8 code values of CPU), node plugin effects on the GPU path via bounded
  scratch-region readback/upload around the host call (no full CPU fallback),
  region-sized GPU dirty rendering (region-sized
  canvas/intermediate/final/readback; bounded effect scratch; nested
  unbounded effect groups still use full-target scratch; CPU region
  byte-identical), CPU reference, alpha, transforms, images (including
  animated GIF/WebP assets with all frames/timing selected deterministically
  at playhead/source time), text/font discovery + persistent user fonts
  (`font import`/`font remove`, `NINOCUT_USER_FONTS`), and deterministic
  output to PNG, JPEG (`.jpg`/`.jpeg` single still frame), MP4 (H.264/AAC or
  PCM), WebM (VP9/Opus or silent VP9), `.mov` (silent ProRes 422 HQ), `.ogv`
  (silent Ogg Theora), `.ivf` (silent VP8 or AV1 with `--video-codec av1`),
  `.hevc` (silent HEVC Annex-B), animated GIF, and lossless WebP, with strict
  warnings, linear audio normalization, audio effect plugins, dynamic
  `--mastering` (multiband compressor + 4x true-peak limiter + target LUFS),
  `--split N` across workers for all render formats (effect plugins apply
  once in the parent after merging raw frames, supporting custom-sized plugin
  output), and `--dry-run` plan validation. `font list`, `font import`,
  `font remove`, and `text measure` inspect/manage the render font source and
  text layout without rasterizing.
- **Fonts + text:** per-user font import/removal (`font import`, `font remove`,
  atomic validation of TTF/OTF/TTC/OTC up to 64 MiB, persistent
  `NINOCUT_USER_FONTS`/install-root `config/fonts` directory), system +
  bundled + embedded Noto fallback + user font discovery, explicit
  `NINOCUT_FONTS` override, `font list --contains`, `text measure` without
  rasterizing, family fallback lists, weight-suffix aliases, and
  `missing_font`/`missing_glyph`/`text_truncated` diagnostics.
- **HTML/CSS authoring bridge + frame export:** HTML/CSS compiles into
  individually addressable scene nodes; `project export-html` exports the current
  frame as standalone inert HTML with per-object elements, machine-readable
  animation metadata comments (including masks, gradients, paths, effects,
  GenericBool/generic channels, clip fades, track gain/pan/solo, and
  slide/dip-to-color transitions), parity classes, and NinoCut per-node raster
  fallback tiles (never a whole-frame screenshot).
- **Scene graph + animation:** stable IDs, masks, native gradients, vector
  paths, legacy/pivot anchor modes, auto-size text boxes with measured text
  metrics, distinct `missing_font`/`missing_glyph`/`text_truncated` warnings,
  keyframes, easing aliases, animatable style/size/stroke properties, generic
  `vec2`/`vec3`/`vec4` channels (`generic.vec2:<name>`/`generic.vec3:<name>`/
  `generic.vec4:<name>`), keyframed
  node plugin effect params (`plugin_effect.<index>.<param>` generic
  scalar/bool/color/vec2/vec3/vec4 channels), clip
  update/duplicate/stagger, channel loop/ping-pong modifiers, clip fades, track
  gain/pan/solo, slide/dip transitions, timeline tracks, deterministic 48 kHz
  stereo audio mixing (WAV/MP3/FLAC/Ogg Opus/Vorbis), `animation evaluate`
  sampling without rendering, and frame-accurate export, all CLI-authorable
  through the agent-first `node`, `asset`, `animation`, `timeline`,
  `font list`, `text measure`, and `project` JSON commands under strict
  session IDs.
- **3D:** glTF/GLB import, PBR materials, skins, animations, cameras, lights,
  CPU rasterizer, and optional headless `wgpu` 3D renderer with GPU parity for
  base/MR/normal/occlusion/emissive textures, directional/point/spot lights,
  per-pixel depth, alpha modes, skinning/hierarchy/cameras/near clipping,
  warning parity (2 code values opaque, 3 blended), real GPU occlusion-derived
  `triangles_rasterized`, deterministic CPU-classified `triangles_clipped`,
  deterministic GPU `triangles_culled` matching CPU parity (clip/projection
  classifier plus occlusion queries), and explicit unavailable-zero
  `fragments_written` (DX12/WARP lacks pipeline statistics; occlusion queries
  are boolean only); Windows
  WARP and Linux Mesa lavapipe (`NINOCUT_REQUIRE_GPU=1` + required GPU smoke
  tests) are exercised in CI.
- **Native codecs:** PNG/APNG sequences, animated GIF, lossless/lossy/animated
  WebP, JPEG stills (CMYK/YCCK/L12/L16 decode), MJPEG AVI/MP4,
  H.264/AAC-LC MP4, VP9/Opus WebM, VP8/AV1 IVF, HEVC Annex-B, ProRes MOV
  (Proxy/LT/422/422HQ/4444/4444XQ), Ogg Theora, PCM16 WAV, MP3 CBR/VBR with
  gapless LAME trimming, FLAC 8/16/24/32-bit 1-8ch 8-192 kHz, HE-AAC v1 ADTS,
  and Ogg (Opus 1-8ch encode/decode, Vorbis mono/stereo encode + 1-8ch decode,
  multi-logical-stream API + CLI `codec ogg --stream INDEX|--serial U32`),
  magic-byte probing with additive `info` metadata (`codec probe` formats
  include ivf-vp8, ivf-av1, hevc, prores, ogg-theora, aac-adts; Ogg adds
  `stream_count`), single-file `codec convert` (images PNG/JPEG/WebP/GIF-first-
  frame; audio WAV/MP3/FLAC/Ogg Opus+Vorbis/HE-AAC ADTS), dedicated `codec
  vp8|av1|hevc|prores|theora|heaac|jpeg|ogg|mp3|flac|webp|gif` commands,
  all-container/all-animated-frame `codec frames`, and JSON `codec
  capabilities` + `codec hardware` (optional Windows Media Foundation
  hardware-only H.264/HEVC decode/encode backend with deterministic probe and
  safe byte-identical software fallback; Linux placeholder; software dispatch
  fallback for unwired codecs; reports available:false on hosted CI; no hardware
  acceleration faked; software codecs deterministic). Multi-frame GIF/WebP
  assets animate deterministically on image nodes and timeline image clips;
  MP3/FLAC/Ogg Opus/Vorbis audio is supported by timeline mixing, `audio
  analyze`, and `audio effect` (plus extended FLAC and HE-AAC ADTS files).
  Remaining limits: Linux has no hardware codec backend and Windows only
  wires H.264/HEVC Media Foundation hardware MFTs (AV1/VP9/audio hardware not
  wired; real hardware execution not exercised on hosted CI; honest probe),
  alpha in VP8/AV1/HEVC/Theora/ProRes 422, HEVC Main 8 4:2:0 only, Vorbis
  encode mono/stereo only (>2ch not implemented), HE-AAC v1 ADTS only
  (HE-AAC v2/PS and M4A/MP4 HE-AAC not implemented), ProRes single video track
  no audio, Theora 4:2:0 decode only.
- **Portable Linux release:** binaries and `.deb` packages are built on
  Ubuntu 22.04 with a maximum required `GLIBC_2.35` symbol baseline
  (`scripts/check-glibc-compat.sh` fails on newer GLIBC symbols or
  `GLIBC_PRIVATE`), declare `libc6 (>= 2.35)`, and are smoke-tested in
  Debian 13 (`version`, `--help`, `--get-skills`, installed `.deb`).
- **Sessions + resource governor:** existing-folder sessions with strict IDs,
  labels, resume, watcher autosave, adaptive auto limits with periodic sampling
  and a minimum allocation floor, custom fixed limits, `--no-limit` sessions,
  cache eviction, throttling, and multi-GPU split planning.
- **Plugins + marketplace:** effect-only WASM host supporting
  `ninocut.plugin/v3`/ABI v2 images (typed and animated parameters, presets,
  extra inputs, previous/next frame sampling, rgba8/rgba32f output, custom
  output dimensions/bounds via `output { format/width/height/offset_x/offset_y; }`
  with manifest `output.dimensions = "custom"`, optional persistent
  per-instance state via manifest `effect.state_bytes` + DSL
  `state NAME[SIZE]` arrays with ABI context offsets 64/68/72 fresh flag,
  reset, and sequential-frame retention, skills)
  and v3 audio effects (`effect.media = "audio"`, ABI
  `ninocut.audio-effect/v1` with `process_audio`, interleaved f32 1-8
  channels/8000-192000 Hz/`max_audio_samples` 16,000,000, audio DSL
  `audio { ... }` including `state` arrays, typed params/presets,
  `audio effect` CLI and render
  `--audio-effect-plugin/--audio-effect-params/--audio-effect-preset`
  integration) plus legacy `ninocut.plugin/v2`/ABI v1 (image-only); per-node
  image plugin attachments via scene `plugin_effects` and
  `node plugin-effect add/update/remove/list` (JSON object params animated
  through `plugin_effect.<index>.<param>` generic scalar/bool/color/vec2/vec3/
  vec4 scene channels, enabled, padding 0..=1024 target pixels, sandboxed WASM
  host over bounded node scratch regions with state cached per node/effect,
  GPU path via bounded scratch readback/upload without full CPU fallback,
  HTML export `effect.plugin` raster fallback);
  GitHub-topic marketplace index refreshed
  hourly by workflow (with `official`/`suite` flags), hash-based local cache
  refresh, metadata and release discovery, version-pinned install/update, and
  a plugin SDK with self-contained `Build.exe` compiler. Supports
  single-effect repos and multi-effect suites (`ninocut.plugin-suite/v1`,
  optional per-plugin `path`, nested v2/v3 manifests); the official suite is
  [NinoCut-MainFX](https://github.com/theMikudev/NinoCut-MainFX). **Official
  effect plugins (including glow, deep glow, drop shadow, and the rest of the
  ~1,100-effect MainFX suite) are not bundled with NinoCut**; install them
  with `ninocut plugin install-official --json` (or
  `plugin marketplace-install NinoCut-MainFX --plugin <ID>` for one plugin).
  No native DLL or web plugins.
- **Audio + music:** deterministic `audio compose` music sequencer/arranger
  (`ninocut.music/v1` score, 13 built-in instruments listed by `audio
  instruments`, tracks/ADSR/filters/notes/delay/reverb, stereo PCM16 WAV),
  `audio master` dynamic mastering (`MasteringConfig`: 3-band multiband
  compressor, output gain, optional target LUFS, 4x true-peak look-ahead
  limiter, machine-readable report), `audio effect` WASM audio-effect
  processing (1-8 channels, PCM16 WAV output, analysis/fuel payload), and
  render `--mastering`/audio-effect plugin flags. AI audio: TTS/STT
  HTTP providers, local command bridge, bundled offline inference runtime for
  verified Kokoro/Kitten TTS and Whisper/Parakeet STT models, curated pinned
  presets, and SHA-256-verified model installation.
- **Agent skills:** exactly eight bundled skills (`editor-cli`,
  `video-creation`, `rendering`, `html-scenes`, `motion-graphics`,
  `3d-scenes`, `visual-inspection`, `plugin-usage`) plus `skills/README.md`
  (enabled installed v3 plugins can add their own `SKILL.md` files to
  `--get-skills` output),
  with a zero-trial playbook (first commands, copy-paste workflow, decision
  trees, exact error/exit-code table, common pitfalls), M28 codec/audio/
  render/GPU/plugin/animated-asset/user-font coverage, `font list`, `text measure`,
  and `animation evaluate`, codec/render workflows, bulk authoring, precision
  JSON examples, and a complete capability-path index (including `codec.vp8`,
  `codec.av1`, `codec.hevc`, `codec.prores`, `codec.theora`, `codec.heaac`,
  `codec.hardware`, `audio.compose`, `audio.instruments`, `audio.master`,
  `audio.effect`, `node.plugin-effect.add`, `node.plugin-effect.update`,
  `node.plugin-effect.remove`, and `node.plugin-effect.list`).
  Each release also attaches the bundled `skills/` tree as
  `NinoCut-<version>-skills.zip` and the plugin SDK as
  `NinoCut-<version>-plugin-sdk.zip`.

## Installation

> **Official effect plugins are not bundled with NinoCut.** Effects such as
> glow, deep glow, and drop shadow, and the rest of the roughly 1,100-effect
> official [NinoCut-MainFX](https://github.com/theMikudev/NinoCut-MainFX) suite,
> must be installed explicitly after installation with
> `ninocut plugin install-official --json`. Preview plugin counts and download
> size first with `ninocut plugin install-official --dry-run --json`.
>
> **Built-in node effects are HTML/CSS parse effects.** `node effect` types
> `blur`, `shadow`, `color_adjust`, and `glow` remain internal renderer
> primitives parsed from HTML/CSS (`Effect::source() == "html_parse"`; CLI
> effect payloads include `"source": "html_parse"`). They are separate from
> official MainFX plugin effects and are not a bundled plugin suite.

### Windows

One command downloads the latest release installer and runs it (no administrator
rights required):

```pwsh
iwr https://github.com/theMikudev/NinoCut/releases/latest/download/NinoCut-Setup.exe -OutFile "$env:TEMP\NinoCut-Setup.exe"; & "$env:TEMP\NinoCut-Setup.exe"
```

Prefer zero installation? Download `NinoCut-Portable.exe` from
[Releases](https://github.com/theMikudev/NinoCut/releases) — it is a single
self-contained EXE that runs directly.

The interactive installer (including `NinoCut-Setup.exe` with no arguments)
asks once whether to install the official NinoCut-MainFX effect suite, showing
local/official plugin counts and download size; `install --official-plugins`
runs the batch without prompting and `install --no-official-plugins` skips the
prompt. JSON and non-interactive installs never prompt.

Installed copies update automatically from the latest GitHub release:

```pwsh
ninocut update --json
```

Custom installation directory:

```pwsh
ninocut install --path D:\Tools\NinoCut --json
```

### Linux

Download the portable `tar.gz` or the `.deb` installer from
[Releases](https://github.com/theMikudev/NinoCut/releases):

```bash
tar -xzf NinoCut-<version>-linux-x86_64.tar.gz
./NinoCut-<version>-linux-x86_64/bin/ninocut version --json

sudo apt install ./ninocut_<version>_amd64.deb
ninocut version --json
```

Linux release builds run on Ubuntu 22.04 and are gated to a maximum required
`GLIBC_2.35` baseline by `scripts/check-glibc-compat.sh` (which also rejects
`GLIBC_PRIVATE`), so portable binaries and `.deb` packages work on Debian 13
(`libc6 (>= 2.35)`) and other distributions at that baseline. Release CI
smoke-tests the portable binary and installed `.deb` inside `debian:13-slim`
(`version --json`, `--help`, `--get-skills --dir`).

### Build from source

Requires Rust 1.85 or newer (pinned in `rust-toolchain.toml`):

```bash
cargo build --workspace
cargo run -p ninocut-cli -- version --json
```

GitHub Actions runs tests on Windows and Linux; release builds and publishing
are handled by the `Release` workflow.

### Quick start

```bash
ninocut capabilities --json
ninocut --get-skills --dir ./skills --json   # bundled agent skills for this agent
mkdir -p work   # session start requires an existing folder
ninocut session start --folder ./work --json
ninocut project create demo --session-id <ID> --json
ninocut asset import ./logo.png --id logo --session-id <ID> --json
ninocut node create --kind rect --id card --size 320,180 --fill "#1d3557" --corner-radius 16 --session-id <ID> --json
ninocut node mask add card --id focus --shape rect --x 8 --y 8 --width 120 --height 80 --session-id <ID> --json
ninocut animation clip add card --id fade --duration-frames 30 --session-id <ID> --json
ninocut animation channel add card fade --path opacity --frame 0 --value 0 --session-id <ID> --json
ninocut animation keyframe add card fade --path opacity --frame 30 --value 1 --session-id <ID> --json
ninocut project validate --session-id <ID> --json
ninocut render start --session-id <ID> --output frame.png --frame 0 --backend cpu --json
ninocut inspect --session-id <ID> --frame 0 --evidence ./evidence --json
```

The editor command reference lives in [docs/editor-cli.md](docs/editor-cli.md);
codec formats, limits, render outputs, and asset support live in
[docs/codecs.md](docs/codecs.md). Security boundaries are in
[docs/security.md](docs/security.md) and plugin authoring in
[docs/plugin-development.md](docs/plugin-development.md).

Every command supports `--json`; `capabilities --json [COMMAND]` is the
authoritative command/flag/alias list and `codec capabilities --json` reports
codec support. Full guides live in [docs/](docs/) and [ROADMAP.md](ROADMAP.md).

<h1 align="center">
  <img src="https://github.com/theMikudev/NinoCut/blob/d59b9962c84017ee18b7afe0635dec0cadf99576/assets/banner.png" align="top">
</h1>
## Star history

<a href="https://www.star-history.com/#theMikudev/NinoCut&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
  </picture>
</a>

<p align="center">MIT © 2026 theMikudev · Made with ❤️ in Rust</p>
