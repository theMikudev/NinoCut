# NinoCut

[![CI](https://github.com/theMikudev/NinoCut/actions/workflows/ci.yml/badge.svg)](https://github.com/theMikudev/NinoCut/actions/workflows/ci.yml)
[![Release](https://github.com/theMikudev/NinoCut/actions/workflows/release.yml/badge.svg)](https://github.com/theMikudev/NinoCut/actions/workflows/release.yml)

**Headless AI video editor. One portable Windows install. Rust end to end.**

> **Status: 1.0.0.** The 1.0 gate is closed and the release is built from the
> tagged tree with SHA-256 and matrix provenance.
> Concurrent folder-scoped sessions, HTML/CSS-only authoring (Boa removed),
> native PNG/APNG/MJPEG AVI/MP4/H.264+AAC/PCM WAV codecs, and an HTTP TTS/STT provider client are
> in place. Remaining: an independent third-party audit; code signing is waived
> by user decision, and clean Windows validation runs on GitHub-hosted runners. Partial region re-render, split rendering with
> device-aware workers, and bundled LGPL FFmpeg are implemented. CSS gradients,
> transforms, shadows, ellipses, strokes,
> fades, wipes, an MCP stdio bridge, and WASM frame effects are implemented.
> Partial features emit warnings or require explicit flags; they are not
> silently presented as complete.

Repository: [github.com/theMikudev/NinoCut](https://github.com/theMikudev/NinoCut)

NinoCut is built for agents, not hands. There is no GUI and no interactive
timeline. Every capability is exposed through a command-line interface that
speaks JSON, so an AI agent can create projects, render frames, inspect results,
compare references, manage checkpoints, and install plugins without a human at
the mouse.

The engine is written in Rust and uses its own GPU-accelerated, headless
renderer. HTML/CSS authoring, 2D motion graphics, video, audio, and glTF 3D
content all live in one addressable scene graph. The embedded JavaScript runtime
was removed in M13; `project run-script` is a typed migration stub. The release is a single
self-contained Windows executable that installs everything it needs into its
own folder and can remove itself without leftovers.

---

## Why NinoCut

- **AI-native by construction.** Machine-readable output, stable identifiers,
  capability discovery, deterministic time, and no window or input device
  required.
- **Own rendering engine.** A custom render graph on top of `wgpu`, designed for
  offscreen GPU rendering, low memory pressure, frame-accurate output, and
  caching of unchanged scene elements.
- **Web content as native scene objects.** HTML elements become individually
  addressable scene nodes with native transforms, materials, and animations -
  not a browser screenshot pasted into a video.
- **One scene for 2D, 3D, HTML, and native elements.** Compose imported glTF
  models, typography, video layers, and DOM-derived objects in the same graph.
- **Self-contained and portable.** No Rust, Node.js, Python, or FFmpeg install
  on the target machine. The release carries its own runtime, codecs, skills,
  and assets, and installs under `%LOCALAPPDATA%` without administrator rights.
- **Verifiable output.** Technical inspection, frame inspection, reference
  comparison (SSIM, PSNR, perceptual hashes), checkpoints, and JSON reports are
  first-class features, not afterthoughts.
- **Deterministic where it matters.** Fixed timesteps, rational frame rates,
  stable ordering, seeded randomness only, and content-addressed caching.

## What it will do

| Area | Capability |
| --- | --- |
| Rendering | Headless GPU rendering, frame and clip export, real-time preview, alpha, multiple resolutions and frame rates, render caching |
| Web compiler | HTML/CSS/JS parsing, Flexbox, Grid, variables, transitions, keyframes, typography, gradients, shadows, blur, clipping, transforms |
| Scene graph | Stable object IDs, hierarchy, transforms, visibility, opacity, materials, animations, load/save, dynamic edits |
| Video & animation | Timeline, tracks, layers, clips, keyframes, transitions, motion graphics, camera moves, audio sync, frame-accurate export, FFmpeg integration |
| 3D | glTF/GLB import, meshes, PBR materials, textures, skeletons, skinned animation, cameras, lights, shaders, primitives |
| Verification | Overlap/out-of-bounds/missing-asset checks, frame inspection, contact sheets, reference comparison, diff maps, SSIM/PSNR, checkpoints, JSON reports |
| Plugins | Native and WebAssembly plugins, capabilities, install/enable/disable, machine-readable metadata, discovery, marketplace, OpenFX research |
| Interchange | OpenTimelineIO import and export with tracks, clips, transitions, markers, and time mapping |
| AI & CLI | Full command coverage, JSON envelopes, capability discovery, logs, resources, project and render control |
| Lifecycle | Portable install, user PATH registration, self-update with rollback, complete uninstall |
| Skills | Bundled skills for video creation, motion graphics, HTML scenes, 3D scenes, rendering, inspection, and plugin usage |

## Design principles

1. **Headless only.** No windowing, no GUI toolkit, no interactive timeline. A
   frame is produced by the engine, not by a desktop compositor.
2. **Agent-first interface.** CLI commands return stable JSON envelopes. Human
   text is a convenience, never the contract. Capabilities are discoverable.
3. **Rust-only runtime.** No Python, Node.js, JVM, or system codec installation
   is required. FFmpeg ships as a bundled sidecar for codec I/O.
4. **Self-contained installation.** Everything the program needs lives inside
   its installation directory. First run works offline.
5. **GPU-first, memory-aware.** Rendering targets the GPU; readbacks happen only
   when a frame must leave the device. Resource pools and caches have budgets.
6. **Deterministic and frame-accurate.** Time is rational, frame indices are
   explicit, and rendering never consults the wall clock.
7. **Verifiable by default.** Every render can be inspected, compared against a
   reference, checkpointed, and reported in machine-readable form.
8. **Extensible but constrained.** Plugins declare capabilities and run with
   explicit permissions; WebAssembly is preferred for untrusted code.

## Architecture at a glance

```
agents / scripts
      |
      |  JSON over CLI (and later a local engine daemon)
      v
+----------------------------- NinoCut engine -----------------------------+
|  project + scene graph (stable IDs, hierarchy, transforms, animations)   |
|                                                                          |
|  HTML/CSS/JS compiler --> native scene objects                           |
|  timeline + keyframes + audio sync                                       |
|  3D importer (glTF/GLB)                                                  |
|                                                                          |
|  custom render graph (wgpu, headless, offscreen, caching)                |
|  verification + frame inspection + reference comparison                  |
|  checkpoints + JSON reports                                               |
|  plugin host (native ABI / WebAssembly)                                  |
|  FFmpeg sidecar (decode / encode / mux)                                  |
+--------------------------------------------------------------------------+
```

### Crate layout

| Crate | Status | Responsibility |
| --- | --- | --- |
| `ninocut-core` | present | Product constants, error model, time/IDs/geometry/color |
| `ninocut-cli` | present | Command-line surface, JSON envelopes, capability discovery |
| `ninocut-engine` | present | Project format, assets, scene-to-display-list rendering |
| `ninocut-render` | present | CPU reference rasterizer, headless wgpu, PNG frames |
| `ninocut-scene` | present | Scene graph, stable IDs, materials, snapshots |
| `ninocut-anim` | present | Timeline, keyframes, easing, transitions |
| `ninocut-html` | present | HTML/CSS parsing, cascade, flex/grid layout, animation specs |
| `ninocut-text` | present | Unicode shaping, line layout, glyph rasterization |
| `ninocut-video` | present | FFmpeg sidecar encoding and media probing |
| `ninocut-codec` | present | Native PNG/APNG, MJPEG AVI/MP4, H.264/AAC MP4, and PCM WAV primitives (ADR 0010 foundation) |
| `ninocut-audio-ai` | present | TTS/STT provider config and HTTP client (M15 first stage) |
| `ninocut-3d` | present | glTF import, CPU rasterizer, optional wgpu 3D |
| `ninocut-verify` | present | Technical checks, SSIM/PSNR/pHash, reports, contact sheets |
| `ninocut-plugins` | present | Manifests, registry, WASM/native effects, signed marketplace |
| `ninocut-otio` | present | OpenTimelineIO import/export |
| `ninocut-install` | present | Portable manifest install, PATH, uninstall |
| `ninocut-update` | present | Staged updates, rollback, updater helper |
| `ninocut-daemon` | present | Loopback protocol, job queue, daemon server |
| `ninocut-schemas` | present | Versioned JSON Schemas and validation |
| `ninocut-resource` | present | Resource governor and multi-GPU split planner |
| `ninocut-mcp` | present | Optional stdio MCP bridge |
| `ninocut-conformance` | present | Golden frames, cache soak, importer fuzz, benchmark |

## Current implementation

Working, tested slices:

- **Projects and sessions:** `project create/open/close`, project files with
  scene/FPS/assets, relative asset loading, and folder-scoped concurrent
  sessions through `session start/list/show/stop`, `--session-id`, stable IDs,
  and output/project containment. The legacy `session.json` remains supported.
- **HTML/CSS bridge:** `project export-html` writes a deterministic, inert
  scene-to-HTML/CSS document with stable `data-node-id` attributes, escaped
  content, and diagnostics for unsupported node kinds.
- **Native codec foundation:** `ninocut-codec` provides RGBA8 frames,
  deterministic PNG/PNG-sequence, APNG, MJPEG AVI, and MJPEG/PCM MP4
  encode/decode I/O, native H.264/AAC-LC or PCM MP4 encode/decode via pure-Rust
  `rusty_h264` and `rusty_aac`, PCM16 WAV I/O, and magic-byte probing;
  `codec probe`, `codec apng`, `codec avi`, `codec frames` (PNG sequence
  output and `--audio` WAV extraction for MJPEG AVI/MP4 and H.264 MP4), `codec
  mp4`, and `codec h264` expose the foundation. VP9/Opus WebM, remaining
  MP4/MKV coverage, and FFmpeg removal remain on the M14 path.
- **AI audio providers:** `ninocut-audio-ai` validates `ninocut.ai/v1`
  provider configs and `ai providers/tts/stt` talk to user-configured HTTP(S)
  TTS/STT endpoints with optional bearer keys. `ai models resolve` builds a
  manifest from HuggingFace LFS SHA-256 metadata, and `ai models install/list`
  downloads verified files atomically. Providers with a `command` array run a
  user-installed local model CLI offline using input/output placeholders. A
  bundled model runtime and curated presets are still planned.
- **Rendering:** scene or project to PNG or MP4, single frame or range, CPU or
  headless wgpu backend, alpha, transforms, groups, images, text, static HTML
  backgrounds/text, animation evaluation, deterministic frames.
- **Video/audio:** FFmpeg encode/probe, MP4 frame decoding, PCM WAV buffers and
  mixing, AAC soundtrack muxing, timeline video clips, scene Video nodes with
  per-frame source decoding, and end-to-end render/decode/audio tests.
- **Capture and inspection:** PNG frame ranges, frame metadata, alpha stats,
  SSIM/PSNR/pHash comparison against PNG or video references.
- **Checkpoints:** hash-verified scene snapshots, list, restore, compare.
- **Plugins:** manifest validation, local install/search/enable/disable/remove,
  sandboxed WASM effect host with fuel/memory/output budgets, an opt-in native
  C ABI host, and a signed marketplace client (`plugin marketplace-*`).
  A test builds a real cdylib plugin and runs its effect.
- **Lifecycle:** manifest-driven portable install, self-install that embeds
  fonts, schemas, and skills, user PATH ownership, uninstall with residue
  checks, staged update helper and `update --check`.
- **Split rendering:** `render start --split N` runs contiguous frame chunks
  in parallel workers and merges them in order; `NINOCUT_GPU_DEVICES` assigns
  adapters per worker, and `resources` plans/verifies the split.
- **Resources:** deterministic budget, admission, eviction, and multi-GPU
  split planning via `resources`; `--probe` injects real RAM/CPU measurements,
  and the engine frame cache honors `NINOCUT_FRAME_CACHE_BYTES`.
- **Daemon:** `start/stop/logs` plus render job queue and JSON loopback protocol.
- **Interchange:** OpenTimelineIO import/export plus
  `project import-otio`, which converts tracks, copies media into the project,
  and saves the native timeline.
- **3D:** glTF/GLB import with meshes, PBR materials, skins, cameras, lights,
  point/spot lighting, normal/metallic/roughness/occlusion/emissive maps, and
  sampled skeletal animations on the shared timeline; a deterministic CPU
  rasterizer composites Mesh3D nodes as native layers.
- **Timeline playback:** image/video clips composite over the scene with fade
  and wipe transitions, `--clip` exports one clip, audio tracks mix into MP4,
  and a 300-frame export test checks audio sync within 50 ms.
- **JavaScript:** removed in M13 (ADR 0009). `project run-script` parses the
  legacy command and returns typed `not_implemented`; use HTML/CSS, native
  presets, and explicit interaction states instead.
- **Painting:** ellipses, inside strokes, rounded corners, drop shadows, text
  shadows, uniform solid CSS borders, CSS linear/radial gradients, and a deterministic box-blur
  approximation in the CPU renderer; GPU supports fills/strokes and falls back
  to CPU with a machine-readable warning for gradients/effects.
- **Inspection:** technical checks, SSIM/PSNR/pHash, contact sheets, and
  `inspect --evidence` packs with issue crops, metrics, and a manifest.
- **Agent bridge:** `mcp` serves newline-delimited MCP over stdio with one
  validated generic `ninocut` CLI tool, so MCP-native agents can drive it.
- **Interaction states:** `project state` forces `:hover`, `:focus`, or `:active`
  on an HTML element and persists it in the project; rendering honors forced
  states deterministically and `--clear` returns byte-identical default output.
- **Conformance:** seven golden scenes with checked-in BLAKE3 hashes, 10,000
  insertion cache soak, 1,000-frame repeat loop, and 500 mutation fuzz cases
  per importer.
- **Schemas:** draft 2020-12 documents for scenes, projects, checkpoints, CLI
  envelopes, plugin manifests/indexes, and inspection reports, with tests that
  validate real serializer output.

Still incomplete: an independent third-party security audit; code signing is
waived by user decision (2026-12-15), and clean Windows validation runs on
GitHub-hosted runners. M12 (concurrent sessions) and M13 (HTML/CSS-only bridge,
including Boa removal) are implemented; M14 (compressed native codecs) and M15
(TTS/STT local models) remain partial. Partial region re-render, split rendering, and bundled
LGPL FFmpeg are implemented. 3D renders with its own z-buffer and composites as
a layer in 2D paint order.

Build and run:

```pwsh
cargo build --workspace
cargo test --workspace
cargo run -p ninocut-cli -- version --json
cargo run -p ninocut-cli -- capabilities --json
cargo run -p ninocut-cli -- session start --folder .\work --json
cargo run -p ninocut-cli -- project create demo --session-id <ID> --json
cargo run -p ninocut-cli -- project export-html --output .\work\inspect.html --session-id <ID> --json
cargo run -p ninocut-cli -- render start --output frame.png --frame 0 --backend cpu --json
```

Install a published GitHub release directly (public repo requires no token; private repo uses `GITHUB_TOKEN` or `--github-token`):

```pwsh
ninocut install --github theMikudev/NinoCut --tag v1.0.0 --path .\NinoCut --no-path --json
```

The CLI fetches `ninocut.exe`, requires the release digest or `ninocut.exe.sha256`, verifies SHA-256, and runs the downloaded installer. The rest of the engine stays offline-first; network access happens only for this explicit command.

Portable release payload:

```pwsh
# Optional -FfmpegDir points at an LGPL FFmpeg build (ffmpeg.exe, ffprobe.exe,
# LICENSE). Without it the payload still installs, but codec commands need a
# sidecar next to the engine or on PATH.
pwsh -File scripts/package-release.ps1 -Version 0.1.1 -FfmpegDir ./ffmpeg-lgpl
pwsh -File scripts/soak-2h.ps1
pwsh -File scripts/verify-install-matrix.ps1
dist/payload/bin/ninocut.exe install --from dist/payload --path $env:LOCALAPPDATA\NinoCut
```

The installer writes the engine, font, schemas, skills, and every payload file
into a manifest it owns, so `uninstall` removes only managed files. Installing
from the running EXE embeds the font, schemas, and skills; a packaged payload is
the supported way to ship an FFmpeg sidecar.

## Local idea inbox

Product ideas are collected by the user in `ideas/`, one Markdown file per
idea. `ideas.md` defines the format and the triage rules. The local app
`ideas/NinoCut Ideas.exe` lists the inbox, creates ideas, edits them, and
appends replies. It is a small Rust server with an embedded HTML/CSS/JS UI,
opens in an Edge app window, binds only to `127.0.0.1`, and writes Markdown
through a per-session token. It works offline and is not part of the headless
rendering engine.

Agents read `ideas.md` and `ideas/*.md` at the start of a work session, then
either add an accepted idea to `ROADMAP.md` or ask one clarifying question in
the idea's `Triage` section. The runtime folder intentionally contains only the
EXE and idea files; the UI source lives in `tools/ideas-app/`.

```pwsh
cargo build -p ideas-app
```

## Planned CLI surface

The command surface is intentionally close to the original product brief. It
may still change before `1.0`; `ninocut capabilities --json` is the authoritative
list.

```pwsh
# Engine lifecycle
ninocut start
ninocut stop
ninocut status
ninocut version

# Concurrent folder-scoped sessions
ninocut session start --folder .\work --json
ninocut session list --json
ninocut session stop --id <ID> --json

# Projects (inside a session)
ninocut project create my-project --session-id <ID>
ninocut project open my-project.ninocut --session-id <ID>
ninocut project export-html --output inspect.html --session-id <ID>
ninocut project close --session-id <ID>

# Rendering
ninocut render start project.ninocut --output out.mp4
ninocut render stop
ninocut render status

# Frame capture
ninocut capture --frame 120
ninocut capture --range 0:300

# Inspection
ninocut inspect --frame 120
ninocut inspect --timeline 0:600
ninocut inspect --reference reference.mp4

# Checkpoints
ninocut checkpoint create --label before-grade
ninocut checkpoint list
ninocut checkpoint restore <id>

# Plugins
ninocut plugin list
ninocut plugin search blur
ninocut plugin install blur-pro
ninocut plugin remove blur-pro

# Installation
ninocut install
ninocut install --path "D:\Applications\NinoCut"
ninocut update
ninocut uninstall --keep-user-data
```

## JSON contract

Every command accepts the global `--json` flag. In JSON mode, stdout carries
exactly one envelope and nothing else; logs and human diagnostics go to stderr.

Success:

```json
{
  "schema": "ninocut.cli/v1",
  "ok": true,
  "command": "version",
  "version": "0.1.1",
  "data": {
    "product": "NinoCut",
    "cli": "ninocut",
    "version": "0.1.1",
    "os": "windows",
    "arch": "x86_64",
    "profile": "debug"
  }
}
```

Failure:

```json
{
  "schema": "ninocut.cli/v1",
  "ok": false,
  "command": "render.start",
  "version": "0.1.1",
  "error": {
    "code": "not_found",
    "message": "project file does not exist"
  }
}
```

Reserved exit codes:

| Code | Meaning |
| --- | --- |
| `0` | Success |
| `2` | Invalid arguments or usage |
| `10` | Not implemented |
| `20` | Resource not found |
| `30` | Invalid state |
| `40` | I/O failure |
| `50` | Internal error |

Within schema `ninocut.cli/v1`, changes are additive. Breaking changes require
a new schema version. Scene, report, plugin, and checkpoint formats are
versioned independently.

## Portable installation and lifecycle

The release is designed as one self-contained `NinoCut.exe`. Running
`NinoCut.exe install` (or `ninocut install`) extracts the payload into:

```text
%LOCALAPPDATA%\NinoCut\
  bin\ninocut.exe
  app\<version>\        engine, FFmpeg sidecar, assets, skills
  config\
  cache\
  logs\
  current.json          active version and rollback pointer
```

- Default root is `%LOCALAPPDATA%\NinoCut`; `--path` selects another directory.
- The CLI is registered in the **user** PATH (`HKCU\Environment`), so no
  administrator rights are needed.
- The engine, fonts, schemas, web runtime assets, and skills are bundled.
  Nothing is downloaded on first run. An FFmpeg payload is bundled when the
  packaging script is given an LGPL build; otherwise the engine looks for a
  sidecar next to itself or on PATH.
- Updates are staged, then applied by a separate updater process. The running
  executable is never asked to delete or replace itself. A failed update rolls
  back to the previous version.
- `uninstall` stops engine processes, removes the PATH entry, and deletes the
  installation directory. `--keep-user-data` preserves configuration and
  project data. Removal is verified against the actual installation manifest so
  unrelated files are never touched.

This lifecycle is implemented and covered by installer/update tests in
temporary directories. The running EXE installs itself with embedded fonts,
schemas, and skills; a packaged payload can additionally carry an LGPL FFmpeg
build. The clean-VM matrix is documented in `docs/release-1.0.md` and is an
external release step.

## Determinism

NinoCut aims for reproducible frames under a clearly defined contract:

- Same build, same GPU and driver, same source assets, same scene state, same
  output settings => identical frame bytes.
- Time is a rational value and frame indices are integers. Rendering never reads
  the system clock.
- Randomness is explicit and seeded; hash and map iteration order is made stable
  before values reach render or export code.
- Caches are content-addressed and versioned by renderer, driver, and asset
  hashes.

Bit-exact output across different GPU vendors or driver versions is not
promised; the verification system reports the environment alongside hashes.

## AI integration and skills

The engine ships with skills that teach coding agents how to use it:

- Video creation
- Motion graphics
- HTML/CSS scene creation
- 3D scene creation
- Rendering and export
- Visual inspection and reference comparison
- Plugin usage and discovery

Skills live inside the installation and describe concrete CLI recipes, scene
schemas, and verification loops. Repository-level agent rules are in
`AGENTS.md`; milestones are in `ROADMAP.md`. New product ideas are collected
by the user in `ideas/` (rules in `ideas.md`); agents triage them into the
roadmap or ask one clarifying question in the local inbox.

## Repository layout

```text
Cargo.toml                     workspace and shared profiles
rust-toolchain.toml            stable toolchain for the workspace
crates/ninocut-core/           shared time, IDs, geometry, color, errors
crates/ninocut-cli/            CLI binary `ninocut`
crates/ninocut-engine/         project, assets, scene -> display list
crates/ninocut-render/         CPU reference + headless wgpu renderer
crates/ninocut-scene/          scene graph, materials, snapshots
crates/ninocut-anim/           timeline, keyframes, easing, transitions
crates/ninocut-html/           HTML/CSS compiler and layout
crates/ninocut-text/           shaping, line layout, glyph rasterization
crates/ninocut-3d/             glTF/GLB import and 3D model
crates/ninocut-video/          FFmpeg sidecar export/probe
crates/ninocut-codec/          native PNG/APNG + MJPEG AVI/MP4 + H.264/AAC MP4 + PCM WAV primitives
crates/ninocut-audio-ai/       TTS/STT provider config and HTTP client
crates/ninocut-verify/         SSIM/PSNR/pHash, checks, reports
crates/ninocut-plugins/        manifests, capabilities, local registry
crates/ninocut-otio/           OpenTimelineIO import/export
crates/ninocut-install/        portable install, PATH, uninstall
crates/ninocut-update/         staged updates, rollback, updater
crates/ninocut-daemon/         local IPC, job queue, server
docs/adr/                      architecture decision records
docs/security.md               trust boundaries and resource limits
docs/security-audit.md         internal audit findings and residual risk
docs/plugin-sdk.md             manifest, ABI, marketplace, and effect usage
docs/release-1.0.md            1.0 readiness matrix and release gate
docs/github-actions.md         GitHub Actions clean-Windows test VM and jobs
schemas/                       versioned JSON Schemas for documents and reports
skills/                        bundled agent skills (7)
tools/ideas-app/               local idea inbox (Rust + embedded HTML UI)
ideas.md                       rules for the user-owned idea inbox
ideas/                         one Markdown file per idea + local app EXE
AGENTS.md                      engineering rules for contributors and agents
ROADMAP.md                     milestones, scope, and acceptance criteria
CHANGELOG.md                   user-visible changes
README.md                      this document
```

Planned additions include `docs/`, `schemas/`, bundled fonts, and release
packaging under `xtask/`.

## Building from source

Requirements:

- Windows 10 or 11 (primary target)
- Stable Rust 1.85 or newer
- A GPU with DirectX 12 or Vulkan support (required from the rendering
  milestones onward)

```pwsh
cargo build --workspace
cargo test --workspace
cargo run -p ninocut-cli -- --help
cargo test -p ninocut-render   # CPU + GPU rendering
cargo test -p ninocut-video    # FFmpeg export; skips cleanly if absent
```

FFmpeg is a development/CI sidecar today. The installer will bundle a licensed
build; the engine never links against libav*.

`rustfmt` and `clippy` are recommended; install them as project-local development
components if your toolchain does not already provide them. The runtime does not
need a Rust toolchain.

## Roadmap and changelog

- [ROADMAP.md](ROADMAP.md) - milestones from the scaffold to `1.0`
- [ideas.md](ideas.md) - rules for the user-owned idea inbox
- [ideas/](ideas/) - one Markdown file per idea plus the local inbox app
- [CHANGELOG.md](CHANGELOG.md) - released and unreleased changes
- [AGENTS.md](AGENTS.md) - invariants, contracts, and definition of done

## License and third-party components

The license for NinoCut itself has not been chosen yet. Bundled components keep
their own licenses. The embedded FFmpeg sidecar is an LGPL build with its
license and source-offer information shipped inside the installation. Fonts,
codecs, and plugin SDKs ship with attribution and license texts. No runtime
component is downloaded automatically; `install --github` is the explicit
opt-in exception that fetches a release installer.