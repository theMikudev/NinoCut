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
- **Own codecs optimized for video editing.** Native pure-Rust PNG/APNG, GIF,
  lossless WebP, JPEG, MJPEG AVI/MP4, H.264/AAC-LC/PCM MP4, VP9/Opus WebM,
  PCM16 WAV, MP3, FLAC, and Ogg (Opus encode/decode, Vorbis decode) I/O are
  built directly into the engine, with bounded decode limits, typed errors,
  magic-byte probing with media `info`, and `codec
  jpeg|ogg|convert|gif|webp|mp3|flac` conversion commands (see
  [docs/codecs.md](docs/codecs.md)).
- **Folder-owned sessions + adaptive resource limiter.** Each session needs an
  existing project folder (one live session and one project per folder), keeps
  state/snapshots in `<folder>/.ninocut/`, runs a small per-session watcher that
  autosaves, and requires the returned session ID on every project/media/output
  command. Sessions sample system and process usage in auto mode with a minimum
  allocation floor, or use a custom fixed limit or `--no-limit`, evicting caches
  and throttling work before the PC runs out of resources.
- **Extensible.** Effect-only, sandboxed WebAssembly plugins built with our
  self-contained SDK and mini-shader language, discovered through a
  GitHub-topic marketplace, plus bundled agent skills - including 3D scene and
  rendering workflows.

## Real statistics

| Metric | Value |
| --- | --- |
| NinoCut 2-hour soak peak RSS | **47.06 MiB** (49,344,512 bytes) |
| Frames rendered in the 2-hour soak | **180,695** frames, **0 errors**, **0 determinism mismatches** |
| Frame cache peak in the soak | **31.86 MiB** under a 32 MiB budget |
| After Effects 2025 published minimum RAM | **16 GB** (Adobe system requirements) |
| NinoCut instances fitting in that minimum RAM | **≈ 340–348** (16 GB ÷ 47.06 MiB) |
| CI coverage | Windows (`windows-latest`) and Linux (`ubuntu-latest`) |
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

- **Rendering:** headless GPU (`wgpu`) renderer with CPU fallback, alpha,
  transforms, groups, images, text/font discovery, native linear/radial
  gradients, vector paths, node masks, shadows, blur, glow, color adjust, and
  deterministic output to PNG, JPEG (`.jpg`/`.jpeg` single still frame), MP4
  (H.264/AAC or PCM), WebM (VP9/Opus or silent VP9), animated GIF, and lossless
  WebP, with strict warnings, audio normalization, split MP4 rendering, and
  `--dry-run` plan validation. `font list` and `text measure` inspect the
  render font source and text layout without rasterizing.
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
  keyframes, easing aliases, animatable style/size/stroke properties, clip
  update/duplicate/stagger, channel loop/ping-pong modifiers, clip fades, track
  gain/pan/solo, slide/dip transitions, timeline tracks, deterministic 48 kHz
  stereo audio mixing (WAV/MP3/FLAC/Ogg Opus/Vorbis), `animation evaluate`
  sampling without rendering, and frame-accurate export, all CLI-authorable
  through the agent-first `node`, `asset`, `animation`, `timeline`,
  `font list`, `text measure`, and `project` JSON commands under strict
  session IDs.
- **3D:** glTF/GLB import, PBR materials, skins, animations, cameras, lights, CPU
  rasterizer, and optional headless `wgpu` 3D renderer.
- **Native codecs:** PNG/APNG sequences, animated GIF, lossless WebP, JPEG
  stills, MJPEG AVI/MP4, H.264/AAC-LC MP4, VP9/Opus WebM, PCM16 WAV, MP3, FLAC,
  and Ogg (Opus encode/decode, Vorbis decode only), magic-byte probing with
  additive `info` metadata (`codec probe`), single-file `codec convert`
  (PNG/JPEG/WebP images; WAV/MP3/FLAC/Ogg Opus audio), `codec jpeg`, `codec
  ogg`, GIF/WebP/JPEG frame extraction (`codec frames`), and JSON `codec
  capabilities` reporting formats, encode/decode availability, limits, and
  supported render outputs. GIF/WebP/JPEG assets decode as first/still-frame
  images; MP3/FLAC/Ogg Opus/Vorbis audio is supported by timeline mixing and
  `audio analyze`. Vorbis encoding, VP8, AV1, HEVC, ProRes, HE-AAC/SBR, and
  hardware codecs remain unsupported natively.
- **Sessions + resource governor:** existing-folder sessions with strict IDs,
  labels, resume, watcher autosave, adaptive auto limits with periodic sampling
  and a minimum allocation floor, custom fixed limits, `--no-limit` sessions,
  cache eviction, throttling, and multi-GPU split planning.
- **Plugins + marketplace:** effect-only WASM host, GitHub-topic marketplace
  index refreshed hourly by workflow (with `official`/`suite` flags),
  hash-based local cache refresh, metadata and release discovery, version-pinned
  install/update, and a plugin SDK with self-contained `Build.exe` mini-shader
  compiler. Supports single-effect repos and multi-effect suites; the official
  suite is [NinoCut-MainFX](https://github.com/theMikudev/NinoCut-MainFX)
  (`plugin marketplace-install NinoCut-MainFX --plugin <ID>`). No native DLL
  or web plugins.
- **AI audio:** TTS/STT HTTP providers, local command bridge, bundled offline
  inference runtime for verified Kokoro/Kitten TTS and Whisper/Parakeet STT
  models, curated pinned presets, and SHA-256-verified model installation.
- **Agent skills:** exactly eight bundled skills (`editor-cli`,
  `video-creation`, `rendering`, `html-scenes`, `motion-graphics`,
  `3d-scenes`, `visual-inspection`, `plugin-usage`) plus `skills/README.md`,
  with a zero-trial playbook (first commands, copy-paste workflow, decision
  trees, exact error/exit-code table, common pitfalls), JPEG/Ogg/convert,
  `font list`, `text measure`, and `animation evaluate` coverage,
  codec/render workflows, bulk authoring, precision JSON examples, and a
  complete capability-path index. Each release also attaches the bundled
  `skills/` tree as `NinoCut-<version>-skills.zip` and the plugin SDK as
  `NinoCut-<version>-plugin-sdk.zip`.

## Installation

### Windows

One command downloads the latest release installer and runs it (no administrator
rights required):

```pwsh
iwr https://github.com/theMikudev/NinoCut/releases/latest/download/NinoCut-Setup.exe -OutFile "$env:TEMP\NinoCut-Setup.exe"; & "$env:TEMP\NinoCut-Setup.exe"
```

Prefer zero installation? Download `NinoCut-Portable.exe` from
[Releases](https://github.com/theMikudev/NinoCut/releases) — it is a single
self-contained EXE that runs directly.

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
