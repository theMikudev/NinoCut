# NinoCut

[![Release](https://img.shields.io/github/v/release/theMikudev/NinoCut?style=flat-square&label=release)](https://github.com/theMikudev/NinoCut/releases)
[![License](https://img.shields.io/badge/license-MIT-green?style=flat-square)](LICENSE)
[![CI](https://github.com/theMikudev/NinoCut/actions/workflows/ci.yml/badge.svg)](https://github.com/theMikudev/NinoCut/actions/workflows/ci.yml)
[![PR Review](https://github.com/theMikudev/NinoCut/actions/workflows/pr-review.yml/badge.svg)](https://github.com/theMikudev/NinoCut/actions/workflows/pr-review.yml)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-000?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-blue?style=flat-square)](#installation)
[![Stars](https://img.shields.io/github/stars/theMikudev/NinoCut?style=flat-square)](https://github.com/theMikudev/NinoCut/stargazers)
[![Forks](https://img.shields.io/github/forks/theMikudev/NinoCut?style=flat-square)](https://github.com/theMikudev/NinoCut/forks)

**Headless, deterministic AI-native video editor in Rust — JSON CLI, GPU renderer, native codecs, and agent skills.**

NinoCut is a video editing engine for AI agents and automation. There is no GUI
and no interactive timeline: every capability is a JSON CLI command backed by a
native Rust engine, built to be fast, small, reproducible, and easy for AI tools
to drive.

## Why NinoCut?

- **Almost 100% Rust.** The engine, renderer, CLI, codec foundation, plugins,
  installer, and updater are written in Rust. Only CI and release helper scripts
  use shell/PowerShell; the temporary LGPL FFmpeg sidecar is being replaced.
- **Built for AI, not clicks.** Every feature is native through the JSON CLI:
  stable envelopes, capability discovery, sessions, and bundled skills mean
  fewer round trips, fewer tokens, and no MCP layer required (an optional MCP
  bridge exists).
- **Own codecs optimized for video editing.** Native pure-Rust PNG/APNG, MJPEG
  AVI/MP4, H.264/AAC-LC MP4, and PCM16 WAV I/O are already implemented. The
  goal is a fully NinoCut-owned codec stack; VP9/Opus/WebM and the final FFmpeg
  removal are the active M14 work.
- **Concurrent sessions + resource limiter.** Multiple folder-scoped sessions
  can run at once, while per-task RAM/VRAM/CPU budgets, LRU eviction, cache
  limits, and safe degradation keep one instance from starving the rest of the
  PC.
- **Large import surface.** HTML/CSS, JSON scenes, PNG/APNG sequences, MJPEG
  AVI/MP4, H.264/AAC MP4, PCM16 WAV, glTF/GLB 3D, OpenTimelineIO, and plugins.
- **Rendered output you can verify.** Frame inspection, evidence packs,
  SSIM/PSNR/pHash comparisons, contact sheets, checkpoints, JSON reports, and
  content-addressed render caches.
- **Extensible.** Sandboxed WebAssembly effects, opt-in native plugins, a signed
  marketplace client, an optional MCP bridge, and bundled agent skills —
  including 3D scene and rendering workflows.

## Real statistics

| Metric | Value |
| --- | --- |
| NinoCut 2-hour soak peak RSS | **47.06 MiB** (49,344,512 bytes) |
| Frames rendered in the 2-hour soak | **180,695** frames, **0 errors**, **0 determinism mismatches** |
| Frame cache peak in the soak | **31.86 MiB** under a 32 MiB budget |
| After Effects 2025 published minimum RAM | **16 GB** (Adobe system requirements) |
| NinoCut instances fitting in that minimum RAM | **≈ 340–348** (16 GB ÷ 47.06 MiB) |
| CI coverage | Windows (`windows-latest`) and Linux (`ubuntu-latest`) |

The NinoCut numbers come from the checked-in `docs/soak-report.json` run
(continued rendering, deterministic repeats, cache budget, and memory measured
on Windows). The After Effects figure is Adobe's published minimum RAM
requirement, not a measured idle working set; it is shown as a scale reference.

## Features

- **Rendering:** headless GPU (`wgpu`) renderer with CPU fallback, alpha,
  transforms, groups, images, text, gradients, shadows, blur, and deterministic
  frame output.
- **HTML/CSS authoring bridge:** HTML/CSS compiles into individually addressable
  scene nodes; `project export-html` creates an inert deterministic HTML view.
- **Scene graph + animation:** stable IDs, keyframes, easing, clips, transitions,
  timeline tracks, audio mixing, and frame-accurate export.
- **3D:** glTF/GLB import, PBR materials, skins, animations, cameras, lights, CPU
  rasterizer, and optional headless `wgpu` 3D renderer.
- **Native codecs:** PNG/APNG sequences, MJPEG AVI/MP4, H.264/AAC-LC MP4, PCM16
  WAV, and magic-byte probing.
- **Sessions + resource governor:** concurrent folder-scoped sessions, RAM/VRAM
  limits, cache budgets, multi-GPU split planning, and safe degradation.
- **Plugins + marketplace:** WASM effect host, opt-in native ABI host, signed
  marketplace indexes.
- **AI audio:** TTS/STT HTTP providers, local command bridge, and verified model
  installation from manifests/HuggingFace metadata.
- **Agent skills:** video creation, rendering, HTML scenes, motion graphics, 3D
  scenes, visual inspection, and plugin usage.
- **Lifecycle:** manifest-driven Windows install/uninstall with user PATH,
  staged updates with rollback, and Linux CI/release packaging.

## Installation

### Windows

Download `ninocut.exe` from [Releases](https://github.com/theMikudev/NinoCut/releases)
and install it into a user-scope folder (no administrator rights required):

```pwsh
.\ninocut.exe install --json
```

Or install directly from a published release:

```pwsh
ninocut install --github theMikudev/NinoCut --tag v1.0.0 --json
```

### Linux

Download the portable `tar.gz` or `.deb` from a release:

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
ninocut session start --folder ./work --json
ninocut project create demo --session-id <ID> --json
ninocut render start --output frame.png --frame 0 --backend cpu --json
ninocut inspect --frame 0 --evidence ./evidence --json
```

Every command supports `--json`; `capabilities --json` is the authoritative
command list. Full guides live in [docs/](docs/) and
[ROADMAP.md](ROADMAP.md).

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md), follow
the [Code of Conduct](CODE_OF_CONDUCT.md), and use the issue/PR templates. For
security issues, follow [SECURITY.md](SECURITY.md) instead of opening a public
issue. Engineering rules and the automated PR reviewer rules are in
[AGENTS.md](AGENTS.md); tests run on Windows and Linux through GitHub Actions.

## License

[MIT](LICENSE) © 2026 theMikudev. Bundled third-party components keep their own
licenses; see [docs/security.md](docs/security.md) and the license notices
shipped with release assets.

**Made with love in Rust.**

## Star history

<a href="https://www.star-history.com/#theMikudev/NinoCut&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
  </picture>
</a>