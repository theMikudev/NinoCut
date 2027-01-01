# NinoCut Roadmap

> **Current phase: post-1.0 development; the 1.0 gate is closed.**
> The CLI, scene graph +
> animation, CPU/GPU rendering, HTML/CSS + text painting, timeline
> video/audio, native codec export, inspection/evidence, checkpoints, portable
> install/update, effect-only plugin marketplace/SDK, OTIO, glTF 3D + CPU
> rasterization, resources, schemas, and the local daemon are implemented.
> Clean Windows validation runs on GitHub-hosted `windows-latest`, context-free
> audits passed after fixes, and code signing is waived by user decision
> (2026-12-15). Post-1.0 milestones M12-M29 are implemented: concurrent
> sessions, the HTML/CSS-only bridge, native codecs, the bundled offline
> TTS/STT runtime; M16 release-artifact scope and M17 repository presentation
> and GitHub automation; M18 current-frame HTML export with per-node raster
> fallback and parity metadata; M19 normal-editor engine model extensions
> (masks, native gradients, vector paths, glow/color-adjust effects, clip
> fades, track gain/pan/solo, slide/dip transitions, deterministic 48 kHz
> timeline mixer); M20 folder-owned session state, watcher autosave, strict
> active session IDs, and resume; M21 the full AI-agent-first editor CLI; M22
> the effect-only plugin marketplace, self-contained SDK/mini-shader compiler,
> and plugin development tutorial; M23 editor ergonomics, typography/text
> diagnostics, anchor/pivot, animatable model extensions, animation controls,
> render strictness/audio controls, inspection values/contact sheets, and audio
> tools; M24 expanded native GIF/WebP/MP3/FLAC codecs, codec commands and
> capabilities, render WebM/GIF/WebP plus dry-run planning, bulk node/animation
> imports, node query, capabilities flag metadata, and rewritten/expanded
> self-teaching skills; M25 JPEG/Ogg codecs, codec convert, font list/text
> measure, animation evaluate, and the zero-trial playbook; and M26 completion
> of native codecs (VP8/AV1 IVF, HEVC Annex-B, ProRes MOV, Ogg Theora, WebP
> lossy/animated, HE-AAC v1 ADTS/M4A/MP4, Ogg Vorbis encode + multichannel Ogg, MP3
> VBR/gapless, extended FLAC, JPEG CMYK/YCCK/L12/L16), full 2D GPU parity and
> 3D GPU PBR/light/depth parity, partial dirty-region effects, animated
> GIF/WebP engine assets, all-format split rendering, render mastering, the
> deterministic music arranger (`audio compose`/`audio instruments`) and
> `audio master`, persistent user font import/remove, the official MainFX
> plugin suite (ADR 0028), and portable Linux GLIBC 2.35 release builds with
> Debian 13 smoke tests; and M27 the rich effect plugin SDK v3 / ABI v2
> (typed and keyframed parameters, named inputs, temporal/multi-pass/HDR DSL,
> plugin-shipped SKILL.md delivery) plus one-command official MainFX suite
> installation with installer prompt (ADR 0029); and M28 audio effect plugin
> ABI/DSL/CLI, persistent plugin state, custom-sized SDK output, codec render
> formats `.mov`/`.ogv`/`.ivf`/`.hevc` + video assets + Ogg stream
> selection + FLAC 32-bit + the maintainable hardware codec framework, the 2D
> GPU region path/Linux lavapipe CI/3D GPU visibility counters, node plugin
> effects, and the Windows session watcher accepted-socket blocking fix (ADRs
> 0030-0035). Built-in node effects remain as HTML/CSS parse effects marked
> `html_parse`. M29 (ADRs 0036-0037) adds node plugin effect keyframes via
> generic vec2/vec3/vec4/plugin_effect channels and the GPU plugin-effect path
> without full CPU fallback; ADR 0038 adds an optional Windows Media Foundation
> hardware-only H.264+HEVC decode/encode backend with honest probe/fallback.
> Remaining
> honest limits: Linux has no hardware backend and Windows wires H.264+HEVC
> hardware MFTs (AV1/VP9/audio hardware not wired; real hardware execution
> not exercised on hosted CI; honest `available:false`/`supported:false` without
> a hardware MFT); complex/enum-name node plugin params remain static;
> Ogg Vorbis encode >2 channels and HE-AAC v2/PS are not implemented
> (M4A/MP4 HE-AAC v1 is implemented in M31 without gapless edit-list trim);
> 3D GPU `fragments_written` remains 0 (DX12/WARP lacks
> pipeline statistics; occlusion queries are boolean only) while GPU
> `triangles_culled` is deterministic with CPU parity (shared clip/projection
> classifier + occlusion queries); unbounded nested 2D effect groups still use
> full-target GPU scratch.
> and M29/M31 node plugin effect parameter keyframes (generic vec2/vec3/vec4 channels)
> plus the GPU plugin-effect readback/upload path without full CPU fallback
> (ADRs 0036-0037).
> GPU 3D, partial region re-render, split rendering, and the 2-hour soak are
> implemented.
>
> Last updated: 2026-12-18.

NinoCut is a headless, AI-native video editor written in Rust. It compiles
HTML/CSS, 2D motion graphics, video, audio, and glTF 3D content into one
addressable scene graph and renders it with a custom GPU engine. It is operated
entirely through a JSON-speaking CLI and ships as a portable, self-contained
Windows installation.

The roadmap is milestone-based, not date-based. A milestone is complete only
when its acceptance criteria pass on a clean Windows machine. Features are
implemented as vertical slices: each milestone leaves the engine usable from the
CLI for the capability it adds.

## 1. Product constraints

These constraints apply to every milestone:

- **Headless only.** No window, no GUI toolkit, no desktop compositor.
- **Rust-only runtime.** No Python, Node.js, JVM, system codec installation,
  or external codec binary. All supported media codecs are native pure Rust.
- **Self-contained installation.** First run works offline; all assets, codecs,
  fonts, schemas, and skills live inside the installation directory.
- **Agent-first interface.** Every capability is reachable from the CLI and
  returns a stable JSON envelope. Human output is optional.
- **Frame-accurate and deterministic.** Rational time, integer frame indices,
  fixed timesteps, no wall-clock reads in the render path.
- **Low memory pressure.** Explicit budgets for CPU RAM and GPU memory, pooled
  resources, and caches with eviction policies.
- **Portable lifecycle.** User-level installation, user PATH, staged updates
  with rollback, and a manifest-driven uninstall with no leftovers.
- **Verifiable output.** Rendering without inspection is considered incomplete.

## 2. Milestone overview

| Milestone | Outcome |
| --- | --- |
| M0 | Foundation, CLI contract, portable install/update/uninstall |
| M1 | Headless GPU rendering core with deterministic frame export |
| M2 | Scene graph, stable IDs, keyframes, scene persistence |
| M3 | Timeline, video/audio pipeline, frame-accurate export |
| M4 | HTML/CSS compiler producing native scene objects |
| M5 | Embedded JavaScript runtime and deterministic interaction states |
| M6 | glTF/GLB import, PBR, skeletal animation, cameras and lights |
| M7 | Technical and visual verification, reference comparison, checkpoints |
| M8 | Plugin SDK, WebAssembly host, discovery, marketplace |
| M9 | OpenTimelineIO import and export |
| M10 | Complete AI-facing CLI, daemon, capability discovery, bundled skills |
| M11 | Performance hardening, determinism suite, packaging, `1.0` |

Dependency chain: `M0 -> M1 -> M2 -> M3 -> M7`, with `M4 -> M5` and `M6`
branching from `M2`, `M8` from `M1/M2`, and `M9` from `M3`. M10 integrates
continuously; M11 closes the release.

## 3. Milestones

### M0 - Foundation and portable lifecycle

**Outcome:** A clean Windows machine can install NinoCut from one release EXE,
use the CLI from any terminal, update it safely, and uninstall it completely.

**Deliverables**

- Final crate boundaries, workspace policies, MSRV, formatting and lint rules.
- Shared error model, logging (`tracing`), configuration, and exit-code map.
- CLI envelope `ninocut.cli/v1`, capability discovery, daemon protocol spec.
- Self-contained release EXE with an embedded payload manifest.
- Installer: default `%LOCALAPPDATA%\NinoCut`, custom `--path`, user PATH
  registration under `HKCU\Environment`, idempotent re-install detection.
- Versioned application directories, staged updates, a separate updater helper,
  atomic switch-over, and rollback on failure.
- Manifest-driven uninstall: stop processes, remove PATH entries, delete only
  managed files, optional `--keep-user-data`, residue verification.
- Bundled FFmpeg sidecar, license texts, fonts, schemas, and skills placeholder.
- Installer/updater/uninstaller tests in temporary directories and a clean VM.

**Acceptance**

- Copying the release EXE to a clean VM and running `NinoCut.exe install`
  succeeds without administrator rights.
- A newly opened terminal resolves `ninocut version --json`.
- A second install of the same version is detected and does not duplicate files
  or PATH entries.
- Interrupting an update at each stage leaves either the old or the new version
  runnable; the running EXE is never replaced in place.
- `uninstall` removes all managed files and PATH entries; a residue scan finds
  nothing outside optional preserved data.

**Covers:** requirement 10 (portable installation).

### M1 - Headless rendering core

**Outcome:** The engine renders deterministic frames and frame sequences on the
GPU without any window or presentation surface.

**Deliverables**

- `wgpu` device and queue setup for headless DX12/Vulkan operation.
- Render graph with offscreen color, depth, and alpha targets.
- 2D layer primitives (solid, rectangle, rounded rectangle, image) and a
  compositor with premultiplied alpha and linear working color.
- Frame export (PNG with alpha; higher bit-depth output where supported).
- Resolution and rational frame-rate profiles; single-frame and range rendering.
- Resource pools, LRU texture caches, glyph atlas groundwork, memory budgets.
- Backend and device selection with capability probing: auto/CPU/GPU, DX12/Vulkan
  backend choice, and per-task overrides for rendering, preview, and AI compute.
- Adaptive resource governor: configurable per-task RAM/VRAM/CPU limits, LRU
  eviction, throttling, and safe degradation instead of crashes.
- Deterministic clock abstraction and render environment fingerprint.
- Benchmark and golden-frame harness.

**Acceptance**

- Rendering a 1080p sequence with alpha produces stable, correct frames.
- Repeating the same render on the same machine yields identical hashes.
- Rendering never opens a window or requires a display.
- Peak CPU/GPU memory stays within the documented budgets for the test scenes.

**Covers:** requirement 1 (core rendering engine).

### M2 - Scene graph and animation data model

**Outcome:** A single scene representation addresses HTML, 2D, 3D, video, and
native objects, and can be saved, loaded, diffed, and animated.

**Deliverables**

- Versioned scene schema (`ninocut.scene/v1`) with JSON Schema.
- Stable object IDs derived deterministically, hierarchy, parent/child
  transforms, position/rotation/scale, visibility, opacity.
- Materials, effects, and render hints.
- Keyframe channels, interpolation/easing, and animation clips.
- Scene load/save, dynamic create/update/delete, and change tracking.
- Checkpoint hooks for scene state snapshots.
- Round-trip and schema-compatibility tests.

**Acceptance**

- A scene round-trips through save/load without semantic changes.
- Every object can be addressed by ID through the CLI or scene API.
- Reordering siblings does not silently change stable IDs.
- Animation evaluation at a frame index is pure and repeatable.

**Covers:** requirement 3 (scene graph).

### M3 - Timeline, video, and audio

**Outcome:** Multi-track projects with video, audio, clips, transitions, and
frame-accurate export, including single-clip export.

**Deliverables**

- Timeline model: tracks, layers, clips, gaps, markers, in/out points.
- Keyframed transforms, opacity, effects, and speed changes.
- Transition model and motion-graphics presets.
- FFmpeg sidecar protocol for decode, encode, and mux; bundled LGPL build.
- Audio decode, resampling, gain, mixing, and sample-accurate synchronization.
- Export profiles for resolution, frame rate, codec, bitrate, and alpha.
- Preview rendering at reduced resolution and quality.
- `render start/stop/status`, clip export, and frame-range export.
- A/V sync and long-timeline soak tests.

**Acceptance**

- Exported video has the exact requested frame count and frame rate.
- Audio stays synchronized within the documented tolerance over a long export.
- Exporting a single clip matches the same frames in a full-timeline export.
- Preview and final renders share the same scene evaluation.

**Covers:** requirement 4 (video and animation), part of 1 (export,
preview), part of 9 (render control).

### M4 - HTML/CSS compiler

**Outcome:** Web frontend structures are parsed and translated into native,
individually addressable scene objects.

**Deliverables**

- HTML parsing (`html5ever`) with a defined supported element set.
- CSS parsing and cascade (`cssparser`, `selectors`), specificity, inheritance,
  custom properties, and computed styles.
- Layout: block, inline, and text flow; Flexbox; CSS Grid; absolute positioning.
- Typography: font loading, shaping, line breaking, and text rendering.
- Gradients, shadows, blur, border radius, clipping, transforms, opacity.
- Transitions and `@keyframes` translated into native animation channels.
- Element-to-scene mapping with stable IDs; each element is a separate object.
- Deterministic state injection for `:hover`, `:focus`, and `:active`.
- Unsupported-property diagnostics with selectors and source positions.

**Acceptance**

- A fixture suite of HTML/CSS layouts matches reference renders within tolerance.
- Every visible element has a stable scene ID and can be moved/changed without
  recompiling the page.
- Flex and Grid fixtures cover wrapping, alignment, gaps, and nested layouts.
- Animations evaluate identically to their native keyframe equivalents.

**Covers:** requirement 2 (HTML/CSS compiler and native scene integration).

### M5 - JavaScript runtime and web interactions

> Historical 1.0 milestone. M13 removed Boa and the `ninocut-js` crate after
> 1.0; the acceptance evidence below describes the 1.0 release, not current
> authoring.

**Outcome:** Dynamic web content and interaction states run deterministically in
a sandboxed, embedded JavaScript runtime.

**Deliverables**

- Embedded pure-Rust JavaScript engine (Boa) with a documented ES subset.
- DOM subset, style mutation, timers on a virtual clock, and event dispatch.
- Deterministic `hover`, `focus`, and `active` state simulation without a mouse.
- Scripted scene mutations tracked for cache invalidation.
- Resource limits, network disabled by default, explicit capability grants.
- Fixtures for dynamic layout, state changes, and animation triggers.

**Acceptance**

- The same script and inputs produce the same frame at the same timestamp.
- JavaScript cannot access the network, filesystem, or OS unless a capability is
  explicitly granted.
- State changes trigger correct partial re-render and cache invalidation.
- A page can combine DOM-driven objects with native 2D and 3D objects.

**Covers:** rest of requirement 2 (JavaScript and interactions), animation
integration from requirement 3.

### M6 - Embedded 3D engine

**Outcome:** Imported glTF/GLB content renders and composites with 2D, HTML,
video, and native scene objects.

**Deliverables**

- glTF 2.0 / GLB import: scenes, nodes, meshes, materials, textures, samplers.
- PBR metallic-roughness shading, normal maps, alpha modes.
- Skeletal animation: skins, joints, clips, blending with timeline.
- Cameras (perspective/orthographic) and directional, point, spot lights.
- Shader pipeline extensions and primitive geometry (cube, sphere, plane).
- Depth/stencil compositing with 2D and HTML layers.
- Import validation, missing-asset and unsupported-feature reports.

**Acceptance**

- Reference GLB assets render with correct transforms, materials, and skinning.
- Imported animations play frame-accurately on the shared timeline.
- 3D, 2D, and HTML objects composite correctly with depth and alpha.
- Import errors are machine-readable and reference the affected asset nodes.

**Covers:** requirement 5 (embedded 3D).

### M7 - Visual verification, references, checkpoints

**Outcome:** Every render can be inspected technically and visually, compared
against references, and restored through checkpoints with machine-readable
evidence.

**Deliverables**

- Technical analysis: overlaps, out-of-bounds objects, missing assets, invisible
  objects, invalid transforms, layout problems, animation errors, render errors,
  alpha-channel checks.
- Frame inspection: export frames, inspect metadata, contact sheets, sequence
  comparison.
- Reference images and videos: side-by-side, overlay, difference maps,
  time-synchronized comparison, SSIM, PSNR, perceptual hashing.
- Manual and automatic checkpoints; list, restore, compare, and scene-state
  snapshots including object and keyframe state.
- JSON inspection reports with object IDs, bounding boxes, severity levels, and
  combined technical/visual results.
- Preview and final quality modes, selective frame rendering.
- AI evidence packs: crops, bounding boxes, metrics, and report links that a
  vision model or agent can consume.

**Acceptance**

- Known-bad fixtures produce every expected diagnostic with correct object IDs
  and bounding boxes.
- SSIM/PSNR/pHash values match reference implementations on fixed fixtures.
- A checkpoint restores a scene bit-for-bit at the scene-schema level and
  reproduces identical renders.
- Reports validate against their published JSON Schema.

**Covers:** requirement 6 (visual verification).

### M8 - Plugin system and marketplace

**Outcome:** External developers can extend renderers, effects, importers, and
exporters; agents can discover and install plugins by capability.

**Deliverables**

- Plugin manifest schema: ID, version, ABI, capabilities, permissions, entry
  points, license, checksum.
- Native plugin SDK with a versioned C ABI; WebAssembly host (`wasmtime`) as the
  default sandbox for untrusted plugins.
- Install, remove, enable, disable, list, search, and capability inspection.
- Codec provider plugins for additional import/export codecs, declared through
  manifest capabilities and checked by the host sandbox.
- Machine-readable plugin descriptions and agent-oriented search metadata.
- Signed registry index, marketplace client, publish/update flow.
- Isolation rules, resource limits, and failure containment.
- OpenFX compatibility research spike with a scoped host design.

**Acceptance**

- A sample native plugin and a sample WASM plugin both load and render.
- A plugin without a required capability is rejected with a clear error.
- Installing, disabling, and removing plugins leaves the core install intact.
- Agent discovery returns matching plugins from capabilities alone.
- Registry signatures are verified before installation.

**Covers:** requirement 7 (plugins and marketplace).

### M9 - OpenTimelineIO interchange

**Outcome:** Timelines move between NinoCut and other editing tools without
losing tracks, clips, timing, transitions, or markers.

**Deliverables**

- Own Rust model of the OTIO schema (no C++ runtime dependency).
- Import and export of timelines, stacks, tracks, clips, gaps, transitions,
  markers, and rational time values.
- Media reference mapping and path resolution policy.
- Namespaced NinoCut metadata for round-trip-only properties.
- Round-trip fixtures and compatibility tests against OTIO samples.

**Acceptance**

- Imported OTIO timelines render with correct frame placement.
- Export -> import -> export is stable for the supported feature set.
- Unsupported constructs produce warnings instead of silent data loss.
- Time values remain rational and frame-accurate.

**Covers:** requirement 8 (timeline interchange).

### M10 - Complete AI integration and skills

**Outcome:** An agent can discover, drive, and verify the entire engine through
stable CLI and JSON interfaces, guided by bundled skills.

**Deliverables**

- Full CLI coverage for projects, scenes, assets, render, capture, inspect,
  checkpoints, plugins, logs, resources, and system control.
- Engine daemon with a documented local IPC protocol and job lifecycle.
- Capability and tool discovery (`capabilities`), stable JSON Schemas for every
  report and scene format.
- Resource and log endpoints suitable for long-running agent sessions.
- Optional MCP bridge for agent frameworks that prefer tools over shell calls.
- Seven bundled skills: video creation, motion graphics, HTML/CSS scenes, 3D
  scenes, rendering, visual inspection, plugin usage.
- End-to-end agent recipes and tests.

**Acceptance**

- Every documented capability is reachable without a GUI.
- Every command supports `--json` and validates against its schema.
- An agent can complete create -> render -> inspect -> fix -> re-render using
  only CLI commands and bundled skills.
- Logs and machine output never mix on stdout.

**Covers:** requirement 9 (AI integration and CLI), requirement 11 (skills),
part of 12 (consolidated product surface).

### M11 - Performance, determinism, and 1.0

**Outcome:** A hardened, benchmarked, fully portable `1.0` release.

**Deliverables**

- Render cache correctness and invalidation suite; partial re-render.
- CPU/GPU memory budgets, leak detection, long-running soak tests.
- Multi-GPU job splitting for rendering and batch work, with deterministic
  merge and device-aware scheduling.
- Adaptive resource governor across CPU/GPU/RAM with per-task limits, eviction,
  throttling, and removable configuration.
- Performance profiling and optimization passes on reference scenes.
- Determinism suite across repeated runs and supported driver versions.
- Golden-frame corpus, fuzzing for parsers/importers, security review.
- Installer/update/uninstall matrix on clean VMs and release packaging.
  Code signing is waived by user decision; SHA-256 and matrix provenance are
  the published trust path.
- Complete documentation, schema references, plugin SDK docs, and skills.
- `1.0` release criteria review.

**Acceptance**

- All golden scenes render deterministically on the reference machine.
- No leaks or unbounded cache growth across a multi-hour soak test.
- Install, update, rollback, and uninstall pass the full VM matrix.
- Documented performance targets are met or explicitly revised with evidence.
- No critical or high-severity security findings remain open.

**Covers:** all requirements; release gate.

## 4. Cross-cutting workstreams

- **Security:** sandboxed JS and WASM plugins, signed plugin manifests, path
  traversal protection in installers and importers, no network by default.
- **Licensing:** LGPL FFmpeg build and source offer, font licenses, plugin SDK
  license, third-party notices inside the installation.
- **Schemas:** versioned JSON Schemas for CLI envelopes, scenes, reports,
  checkpoints, and plugin manifests; additive changes within a major version.
- **Testing:** unit tests, golden frames, determinism repeats, parser fuzzing,
  installer tests in temporary directories, clean-VM lifecycle tests.
- **Documentation:** every milestone updates README, ROADMAP, CHANGELOG, and the
  relevant schema or skill documentation.
- **Performance:** budgets are defined before optimization; regressions are
  measured, not guessed.

## 5. Non-goals

- A graphical editor, NLE timeline UI, or interactive preview window.
- A full 3D modeling, sculpting, or texturing suite. Models are created
  externally and imported.
- A general-purpose browser or full website compatibility. The HTML/CSS/JS
  subset is documented and verified.
- Cloud rendering or a mandatory online service. Marketplace access is optional;
  the editor works offline.
- Mobile, console, or web-hosted versions.
- Real-time multi-user collaboration.
- Native project interchange with every NLE. OTIO is the supported bridge.

## 6. Proposed technology decisions

These are starting points; each becomes an ADR before implementation.

| Area | Proposed choice | Rationale |
| --- | --- | --- |
| GPU | `wgpu` (DX12/Vulkan) | Headless offscreen rendering, cross-backend, Rust-native |
| Codecs | Bundled FFmpeg sidecar (LGPL) | Broad, reliable decode/encode without system installs |
| JavaScript | Boa | Pure Rust, embeddable, sandboxable, deterministic clock control |
| HTML/CSS | `html5ever`, `cssparser`, `selectors` + own layout | Mature parsing, own layout and paint pipeline |
| Text | `cosmic-text` / `rustybuzz` / `swash` | Shaping, line breaking, glyph rasterization |
| 3D | `gltf` crate + custom wgpu renderer | Standards-compliant import, own render path |
| Hashing | BLAKE3 | Fast content-addressed caches and asset identity |
| Serialization | `serde` + JSON Schema | Agent-readable formats and validation |
| CLI | `clap` | Stable, discoverable command surface |
| Logging | `tracing` | Structured logs to stderr/files, never stdout in JSON mode |
| Plugins | `wasmtime` + versioned C ABI | Sandbox for untrusted code, native escape hatch |
| OTIO | Own Rust schema model | No C++ runtime, full control over mapping |
| Windows | `windows` crate, HKCU PATH, named pipes | User-level install, local IPC |

## 7. Risks and mitigations

| Risk | Mitigation |
| --- | --- |
| HTML/CSS/JS scope grows without bound | Publish the supported subset, run a conformance suite, emit warnings |
| Bit-exact determinism across GPUs is impossible | Define determinism per build/GPU/driver, capture environment, provide hashes |
| FFmpeg licensing or packaging mistakes | Use an LGPL build, ship license/source offer, legal review at M0 |
| Memory pressure from video + 3D + web | Explicit budgets, streaming, pools, LRU caches, readback only on demand |
| Native plugin ABI crashes the engine | Prefer WASM, version C ABI, isolate plugin failures, signing |
| Updater corrupts an installation | Staged directories, separate updater process, atomic pointer, rollback drills |
| Marketplace becomes a hard dependency | Static signed index and offline install are always supported |
| Twelve feature areas delay a usable release | Vertical slices per milestone; each milestone is demonstrable |
| OCR/AI visual analysis is subjective | Machine metrics and evidence packs first; AI judgment stays advisory |

## 8. Success metrics

- A fresh Windows VM installs, updates, rolls back, and uninstalls without
  administrator rights and without residue.
- 100% of released commands support `--json` and validate against published
  schemas.
- Golden scenes render byte-identically across repeated runs on the reference
  machine.
- Export produces the exact requested frame count and rational frame rate.
- Frame inspection and reference comparison pass fixed known-good/known-bad
  fixtures.
- A sample native plugin and a sample WASM plugin ship and pass security tests.
- OTIO round-trip tests pass for the supported construct set.
- An agent completes the create/render/inspect/fix loop using only the CLI and
  bundled skills.
- Memory and performance budgets are documented and met for every reference
  scene.

## 9. Requirement map

| Brief section | Milestones |
| --- | --- |
| 1. Core rendering engine | M0, M1, M3, M7, M11 |
| 2. HTML/CSS/JS compiler | M4, M5 |
| 3. Scene graph | M2, M5, M6 |
| 4. Video and animation | M2, M3, M6 |
| 5. Embedded 3D | M6 |
| 6. Visual verification | M7 |
| 7. Plugins and marketplace | M8 |
| 8. Timeline interchange | M9 |
| 9. AI integration and CLI | M0, M10 |
| 10. Portable installation | M0, M11 |
| 11. AI skills | M10 |
| 12. Consolidated overview | all milestones |

## 10. Post-1.0 milestones and backlog

Post-1.0 scope is tracked here in milestone order. Every milestone below
records its implemented slice, remaining work, and acceptance evidence.
M12-M20 extend the roadmap after 1.0.

### M12 - Concurrent folder-scoped sessions (implemented; hardened in M20)

Every start creates a new session with a required folder; sessions stay alive in
parallel, carry stable IDs, and stop/close requires the ID. Project, render,
capture, inspect, checkpoint, and HTML export commands accept `--session-id`
and keep project/output paths inside the session folder. ADR 0011 is
superseded by ADR 0016 (M20).

### M13 - HTML/CSS-only authoring bridge (implemented)

Deterministic static scene-to-HTML/CSS export (`scene_to_html`); the export
is inert, escaped, carries stable `data-node-id`s, and never inlines
HTML-node markup. The CLI `project export-html` path was later replaced by the
current-frame export in M18 (ADR 0014). The Boa runtime and `ninocut-js` crate were removed;
`project run-script` parses the legacy command and returns typed
`not_implemented`. HTML/CSS, native presets, and explicit interaction states
are the authoring path. ADR 0009.

### M14 - Native Rust codec engine (implemented)

Implemented foundation: `ninocut-codec` RGBA8 frames, deterministic PNG,
PNG sequences and APNG, MJPEG AVI and MJPEG/PCM MP4 with optional PCM16
soundtracks (AVI and MP4 encode/decode/audio extraction with checked box,
table, and sample bounds), native H.264/PCM MP4 encode/decode through the
pure-Rust `rusty_h264` Constrained Baseline encoder/decoder (BT.709 limited
4:2:0, AVCC/`avcC` sample entries, edge-padded odd dimensions), native
AAC-LC audio through `rusty_aac` with `mp4a`/`esds` entries and edit-list
priming/trim, native VP9 video and Opus audio in a deterministic WebM/EBML
subset through `rusty_vp9` and `rusty-opus`, PCM16 WAV, and magic-byte
probing, with typed unsupported errors and `codec probe`/`codec apng`/`codec
avi`/`codec frames`/`codec mp4`/`codec h264`/`codec webm` CLI commands.
MP4 render export and daemon render jobs use native H.264/AAC-LC encoding;
split and single renders stay byte-identical. Scene video nodes, timeline
video/audio clips, and inspect video references decode natively through
`ninocut-codec` with deterministic 48 kHz stereo timeline mixing. The bundled
Matroska DocType is accepted for the native VP9/Opus WebM subset.
FFmpeg sidecar archive, installer extraction, legacy `ninocut-video` crate,
CI FFmpeg dependency, and CLI runtime FFmpeg dependency were removed. ADR
0010.

### M15 - AI audio providers (TTS/STT) (implemented)

Implemented: `ninocut.ai/v1` provider config, `ai providers`, `ai tts`,
`ai stt`, an HTTP(S) endpoint client with optional bearer key, response size
limits, key redaction, and mock-server tests. `ai models install/list`
streams SHA-256-verified files into a staging directory and publishes
atomically; `ai models resolve` builds a manifest from a HuggingFace repo's
LFS SHA-256 metadata. Providers can also use a local command bridge
(`command: [program, args...]` with text/input/output placeholders) to run a
user-installed model CLI offline.

The bundled offline runtime executes verified installed models when a provider
sets `runtime: "bundled"`: Kokoro-82M ONNX (style voice selection, 510-token
chunking, misaki US gold G2P, validated tract compatibility rewrites for shape
tuples, fractional sine Resize, rank-3 STFT input, F32 frame indices and the
istft window slice), Kitten TTS Nano 0.8 ONNX (NPZ voices, IPA tokenizer,
validated alignment/shape/Resize/If/LSTM compatibility rewrites, fixed random
seeds), Whisper tiny/base/small/medium/large-v3 (candle CPU safetensors, local
mel filterbank, byte-level BPE greedy decoding in 30-second chunks), and
Parakeet TDT 0.6B v2 ONNX (in-memory ONNX normalization for omitted Pad inputs
and tract-compatible F32 position/mask rewrites, NeMo log-mel frontend with
deterministic pure-Rust fallback, external-data encoder, TDT greedy decoder,
and a vendored `tract-linalg` 0.22.6 patch guarding the FMA 16x5 store fast
path with the row-stride check so 2-D NCHW Conv layouts stay correct on
AVX2/FMA-only CPUs as well as AVX-512).
Bundled inference runs on a dedicated scoped worker thread with a 64 MiB stack
to keep recursive tract/candle passes safe on Windows main-thread stacks. TTS
emits 24 kHz mono PCM16 WAV; STT accepts PCM16 WAV, downmixes to mono, and
resamples to 16 kHz. Every model load checks the manifest schema, kind,
runtime, model identity, file paths, and SHA-256 of every manifest file.
Curated presets (`ai models presets`, `ai models install-preset <id>`) cover
Kokoro-82M, Kitten TTS Nano 0.8, Whisper tiny/base/small/medium/large-v3, and
Parakeet TDT 0.6B v2 with immutable commit-revision URLs and SHA-256 hashes, so
preset installation needs no metadata API call and cannot drift with upstream
branch updates. Real-model smoke verified deterministic Kitten/Kokoro WAV
hashes, Whisper/Parakeet transcripts, and identical Parakeet output on
AVX-512, FMA/AVX2-only (AMD EPYC 7763), and QEMU Haswell (no AVX-512) CPUs.
ADR 0012.

### M16 - Release artifact set (implemented)

GitHub releases publish one Windows installer EXE (`NinoCut-Setup.exe`),
one 100% portable Windows EXE (`NinoCut-Portable.exe`), Linux support with
one portable archive (`tar.gz`) and one installer package (`.deb`), and the
bundled agent skills as `NinoCut-<version>-skills.zip` (repository
`skills/` tree). Checksum and provenance verification stay in the release
workflow; other release assets are omitted apart from the M22 plugin SDK zip
(`NinoCut-<version>-plugin-sdk.zip`).
The setup executable defaults to `install` and accepts `--path` directly;
installed copies update from the latest GitHub release through the separate
updater helper. A usage benchmark workflow runs after every successful release
and commits the measured idle/active RAM and CPU graph with the newest release
version.

### M17 - Repository and GitHub presentation (implemented)

Professional README with badges and Star History, repository description and
topics, issue/PR templates, contributing/security/code-of-conduct guides, code
owners, dependency updates, and automated PR review. Test code and
`Cargo.lock` stay in the repository because project CI policy requires
Windows/Linux CI and reproducible builds; they are excluded from release
artifacts.

### M18 - Current-frame HTML export with parity metadata (implemented)

`SceneRenderer::export_html_frame` and `project export-html` (`--frame`,
`--fps`, `--backend`) export the complete frame at an integer playhead through
the real render/media/font/HTML-state/overlay pipeline as a standalone inert
HTML document. Scene nodes and timeline overlays remain individually
addressable elements with stable data attributes. Shapes, images, and HTML
nodes use semantic DOM/CSS; native text, video, Mesh3D, native effects,
non-normal blends, and timeline overlays use NinoCut-rendered per-node PNG
tiles cropped to the node (never a whole-frame image). Every node reports
`exact`/`approximate`/`raster_fallback`/`unsupported` parity and named
feature details; the CLI payload reports counts and warnings. Document and
node JSON comments carry the sampled frame state and all attached animation
clips/channels/keyframes/easing plus the current segment and merged samples
for future-frame prediction. Exported HTML contains no scripts, raw scene
markup, or remote URLs. Schema `schemas/html-frame-export.schema.json`
(`ninocut.htmlframe/v1`) covers the CLI payload. Browser byte-parity is not
claimed or verified by offline tests; ADR 0014. M19 engine features are
integrated through the ADR 0014 M19 amendment: semantic SVG paths, per-node
raster tiles for masks/native gradients/new effects, GenericBool and generic
channel metadata, and timeline track/clip/transition metadata including slide
and dip-to-color.

### M19 - Normal-editor engine model extensions (implemented)

Engine-only normal-editor primitives: additive node masks (rect/ellipse/
polygon shapes, transform, feather, invert, opacity, combine modes),
native linear and radial gradient fills/strokes with premultiplied linear
interpolation matching HTML gradients, additive `path` node kind with
polyline/cubic commands and nonzero/even-odd fill rules plus centered round
strokes, `color_adjust` and `glow` effects, clip `fade_in`/`fade_out`, track
`gain`/`pan`/`solo`, `slide` and `dip_to_color` transitions, `GenericBool` and
generic-channel animation of masks/gradients/effects, `ninocut-engine`
deterministic 48 kHz stereo timeline mixing, and synchronized scene/project/
checkpoint schemas. CPU reference implements all features deterministically;
GPU-selected rendering reports `gpu_cpu_fallback` for CPU-reference-only
layers. Existing scene/project/timeline JSON and content hashes are preserved.
ADR 0013. CLI authoring for these fields is delivered by M21.
Current-frame HTML export consumes these features (ADR 0014 amendment): SVG
paths, per-node tiles for masks/native gradients/effects, generic/Bool
animation metadata, and clip fade/track gain-pan-solo/slide/dip timeline
metadata.

### M20 - Folder-owned session watcher and strict session IDs (implemented)

Session hardening (ADR 0016, amending and superseding ADR 0011): `session start
--folder DIR` requires an existing non-root project folder and never creates
it; one live session and one project are allowed per canonical folder; durable
state, project snapshots, and watcher IPC live under `<folder>/.ninocut/`; a
per-session hidden Rust watcher autosaves dirty state about every 3 seconds,
flushes on stop, and exits only after a successful final save; dead watchers
and stale locks are detected and recovered; new sessions resume saved project
state with integrity checks; `--label` and `session update` metadata are
reported by `session list/show`; project saves are atomic temp+fsync+rename;
every project/media/output command (including `project export-html --frame/--fps/
--backend`) requires an active session ID; legacy implicit `session.json`
fallback and v2 global records were removed. ADR 0016.

### M21 - Full AI-agent-first editor CLI under strict sessions (implemented)

Completed ADR 0015 for the M18/M19/M20 engine and session model. Every editor
command requires an active folder-owned session ID, resolves the project via
the shared strict helper, contains project, asset-source, file-input, and
output paths inside the session folder, saves atomically, and notifies the
session watcher. Added first-class CLI support for M19 node masks (`node mask
add|update|remove|list` plus show/bounds exposure), native linear/radial
`fill_gradient`/`stroke_gradient` with JSON or structured flags and mutual
exclusion validation, vector `path` nodes with commands JSON/file, closed and
fill-rule fields, `color_adjust` and `glow` effects, `generic.bool:<name>`
animation and documented M19 generic channel names, clip `fade_in`/`fade_out`,
track `gain`/`pan`/`solo`, transitions `slide`/`dip_to_color`, and CLI
timeline MP4 mixing delegated to the deterministic engine mixer. `project
export-html` is covered with `--frame`/`--fps`/`--backend` under strict
session containment and M19 scene features, with tests asserting stable
payload fields rather than pinning HTML parity classes. Updated capabilities,
`docs/editor-cli.md`, ADR 0015 amendment, README, skills, and integration
tests (`tests/editor_cli.rs` plus `tests/editor_cli_m21.rs`) covering all
commands, typed errors, strict-session failures, containment, roundtrips,
deterministic JSON, and decoded audio output changes for gain/pan/fade/solo.
The CLI runs parsing/dispatch on a 16 MiB-stack worker thread to keep the
expanded surface safe on Windows debug builds.

### M22 - Effect-only plugin marketplace, SDK, and tutorial (implemented)

Replaces native/libloading plugins, broad plugin capabilities/permissions,
Ed25519 signed file-index/trust-key marketplace and marketplace publishing with
one effect-only sandboxed WASM plugin model (ADR 0017). Plugin repos use root
`marketplace.json` schema `ninocut.plugin/v2` (type `effect`, exactly one
effect, float params), `effect.ncut`, README, topic `NinoCut-marketplace`,
GitHub Releases tags `v<semver>` with fixed `plugin.wasm` asset. A GitHub
Actions workflow rebuilds the root `marketplace.json` index hourly (cron) via
the search API with pagination and >=6s spacing (10 requests/min, <=1000
results) and commits changes to `main`. CLI marketplace refresh checks the
upstream Git blob SHA against the local cache, downloads only on change, then
supports local search, metadata info, version listing (latest first), pinned
install/update with SHA-256/BLAKE3 verification, and retains local
list/install/enable/disable/remove. The self-contained Rust builder
(`Build.exe`/`build`) validates metadata/README and compiles the deterministic
mini-shader DSL to the WASM effect ABI via in-process `wat`, with an SDK folder,
template, release SDK zip asset, `docs/plugin-development.md` tutorial, and
updated plugin skill/schema/security docs. Missing/old plugin work is removed;
no native or web plugins remain.

### M23 - Editor ergonomics, text diagnostics, animation/render/audio controls (implemented)

Implements ADR 0023 (post-1.0 AI-agent production feedback): backward-
compatible scene model additions (optional `anchor_mode` legacy/pivot,
`box_size: "auto"` or omitted auto-size with measured text metrics, path
fill-rule input aliases canonicalized to `non_zero`/`even_odd`, animatable
`style.color`, `style.font_size`, `style.letter_spacing`, `size`,
`corner_radius`, `stroke.width`, `stroke.color`, channel `modifiers` with
one `loop` or `ping_pong` and optional traversal count, shorthand easing
aliases including `ease*`/`back*`, and validation hints for out-of-range
keyframes). Font discovery loads system fonts plus bundled directories and the
embedded OFL Noto fallback; `NINOCUT_FONTS` overrides the source; `status
--json` reports font source/face/family counts and errors; text warnings are
distinct `missing_font`, `missing_glyph`, and `text_truncated` codes with
details. CLI gains `--anchor-mode`, `--box-size auto|W,H`, `node show/bounds
--frame/--fps`, gradient-vs-solid conflict handling, `animation clip
update/duplicate/stagger`, `animation channel shift`, `animation modifier
list/add/remove`, `render start --strict-warnings/--video-quality/
--audio-bitrate/--encoding-preset/--normalize-audio/--target-lufs`,
`capabilities --json` generated flags metadata, `project validate --stats`,
`inspect --frame --values` and `inspect --timeline --sheet`, `timeline
audio`, `audio synth`, and `audio analyze` (WAV/MP3/FLAC and decoded
container audio). CPU effects run on bounded content+reach regions with
byte-identical parity; skills/docs document the exact preset mapping
(web 55/96, balanced 70/128, high 85/168), linear-light opacity (#7c7c7c for
0.2 white over black), fonts, cache keys, limiter, and performance guidance.

Acceptance evidence: engine/model implementation and serialization schema
updates; `crates/ninocut-cli/tests/m23.rs` integration coverage for fonts
status/override/help environment, anchor/pivot/bounds/sampled values,
text/gradient diagnostics, animation paths/modifiers/clips/shift/errors,
render strict warnings and audio controls, split preview scaling, timeline
audio/audio synth/audio analyze, and capabilities flags/classification;
`docs/editor-cli.md`, eight bundled skills, changelog, and README updated.
GitHub Actions verification: typography run 49953613135, CLI run
49968167096, and full main CI run 49970683143 on `7b6cb42` all succeeded on
Linux and Windows (Linux check/tests; Windows tests + install matrix).

### M24 - Expanded native codecs, precision AI commands, self-teaching skills (implemented)

Implements ADR 0024: pure-Rust, offline, bounded codec primitives in
`ninocut-codec` for animated GIF (deterministic palette quantization, 128
alpha threshold, rational centisecond delays, loop control, disposal-aware
RGBA decode), lossless WebP still encode and still/first-frame decode, MP3 CBR
encode/decode (ID3v2-prefixed decode, supported MPEG rates, 32-320 kbps
requested with legal-bitrate snapping, no gapless trim), and lossless PCM16
FLAC (mono/stereo 8-96 kHz exact, deterministic). Magic-byte probing reports
GIF/WebP/MP3/FLAC metadata; CLI adds session-scoped `codec gif`, `codec
webp`, `codec mp3`, `codec flac`, extends `codec frames` (GIF/WebP to PNG)
and `codec probe`, and adds global `codec capabilities` (formats,
encode/decode, limits, render_outputs). Engine asset support adds
GIF/WebP first-frame images for image nodes/timeline image clips, MP3/FLAC
audio for timeline mixing and `audio analyze`, and asset extension
acceptance `png, gif, webp, glb, gltf, mp4, webm, avi, wav, mp3, flac`.
Render output formats extend to `.mp4` (H.264/AAC or PCM), `.png` (single
frame), `.webm` (VP9/Opus or silent VP9, single-process only; split
rejected), `.gif` (animated, loop infinite, silent, no explicit
audio/normalize/split), and `.webp` (single-frame lossless); `render start
--dry-run` validates and returns a `dry_run: true` plan without writing
media or creating directories; render summaries include `format`,
`video_codec`, `audio_codec`, with WebM audio/quality mapping reported in
`encoding`. Precision CLI adds atomic bulk `node import`, deterministic
filtered `node query` (bounds/effective state/text_metrics),
`animation clip import`, and `animation channel set-keyframes`;
`capabilities --json [COMMAND]` filter includes flags metadata with
`aliases` and newly implemented paths. Exactly eight skills plus
`skills/README.md` are rewritten/expanded as a self-teaching manual with a
complete capability-path index and required skill/CLI coverage test;
`docs/editor-cli.md`, new `docs/codecs.md`, README, security docs, changelog,
and roadmap are updated.

Acceptance evidence: `crates/ninocut-codec/tests/expanded_codec.rs` covers
GIF/WebP/MP3/FLAC roundtrips, determinism, alpha/disposal/composite behavior,
bitrate/error bounds, malformed/oversized input rejection, and probe metadata
(workflow run 49945075379, Linux + Windows); `crates/ninocut-cli/tests/m24.rs`
covers codec commands, asset integration, `.gif`/`.webm`/`.webp` render
outputs, `--dry-run`, bulk node/animation imports, `node query`, and new
capabilities metadata (workflow run 49981744220, Linux + Windows);
`crates/ninocut-cli/tests/skills_coverage.rs` enforces exactly eight
`SKILL.md` files + `skills/README.md`, literal coverage of every implemented
capability path in bundled skills, the help notice/environment docs, and
capability flag metadata. The merged tree is verified by the full main CI
workflow (Linux check/tests and Windows tests + install matrix); no local
build/test commands were run per project policy.

### M25 - Open codecs, precision inspection commands, zero-trial skills (implemented)

Implements ADR 0025: pure-Rust JPEG still encode/decode (bounded dimensions,
pixels, bytes; grayscale expands to RGBA8), deterministic pure-Rust Ogg page
muxer/parser with Opus encode (48 kHz mono/stereo, library quality 0..=100,
CLI 1..=100, 20 ms CELT-only frames, pre-skip) and Opus/Vorbis decode (Vorbis
decode via pure-Rust Symphonia; Vorbis encoding remains unsupported), and
`ContainerFormat::Jpeg`/`Ogg` probing with sample rate/channels metadata.
CLI adds session-scoped atomic `codec jpeg <in> <out> [--quality 1..=100
default 85]`, `codec ogg <in> <out> [--quality 1..=100 default 80]`, and
`codec convert <in> <out> [--quality 1..=100] [--bitrate KBPS]` (images
PNG/JPEG/WebP/GIF-first-frame -> PNG/JPEG/WebP; audio WAV/MP3/FLAC/Ogg
Opus/Vorbis -> WAV/MP3/FLAC/Ogg Opus; defaults JPEG 85, Ogg Opus 80, MP3 192;
inapplicable flags/unsupported combinations fail typed with no partial
output), extends `codec probe` with additive `info` `MediaInfo` fields, and
`codec frames` decodes JPEG to one PNG frame (audio-only Ogg is a typed
error). Render output adds single-frame silent `.jpg`/`.jpeg` (JPEG quality
from `--video-quality` when given, otherwise resolved encoding default/preset,
default 85); assets accept `jpg`, `jpeg`, `ogg`, `opus`; timeline audio,
`audio analyze`, asset import/validation, and codec capabilities cover the
new formats. Global non-mutating `font list [--contains TEXT]` returns the
render font source, face/family counts, sorted filtered families, applied
filter, `ninocut_fonts`, and `sources`. Global non-mutating `text measure`
(`--content`, `--font-family`, `--font-size`, `--font-weight`,
`--line-height`, `--letter-spacing`, `--align`, `--max-width`,
`--box-size auto|W,H`, `--anchor X,Y`, `--anchor-mode legacy|pivot`) returns
measured layout, effective box, `local_bounds`, clipped line count, and
`missing_font`/`missing_glyph`/`text_truncated` warnings without
rasterizing. Session-scoped non-mutating `animation evaluate <NODE>` adds
`--clip`, `--path`, `--frame`/`--time` (conflict), `--fps`, and `--project`
for timeline-time sampling (clip-local values subtract clip start; inclusive
clip activity; inactive returns empty values). Capability paths add
`codec.jpeg`, `codec.ogg`, `codec.convert`, `font.list`, `text.measure`,
and `animation.evaluate`. `skills/editor-cli/SKILL.md` opens with a
zero-trial playbook (first commands, copy-paste minimal workflow, decision
trees, exact error/exit-code table from the CLI source, common pitfalls) and
all eight skills, `skills/README.md`, `docs/codecs.md`, `docs/editor-cli.md`,
README, SECURITY/security docs, and the codec crate README are updated with
honest unsupported statements (VP8, AV1, HEVC, ProRes, Vorbis encoding,
HE-AAC/SBR, hardware codecs).

Acceptance evidence: M25 codec primitives (JPEG/Ogg/Vorbis/MediaInfo labels,
`tests/m25_codec.rs`, fixture `tests/fixtures/tiny.ogg`) passed Linux + Windows
workflow run 50016672445; M25 CLI/engine integration (codec jpeg/ogg/convert,
probe `info`, render `.jpg`/`.jpeg`, JPEG/Ogg assets, font list, text measure,
animation evaluate, `tests/m25.rs`, `skills_coverage.rs`) passed Linux +
Windows workflow run 50031942132; the merged docs/skills base passed main CI
run 50020916525. The merged v1.3.0 tree is verified by the full main CI
workflow (Linux check/tests + Windows tests/install matrix); no local builds
or tests are run per project policy.

### M26 - Native codec completion, full GPU parity, music/mastering, fonts, GLIBC 2.35 (implemented)

Implements ADR 0026 and ADR 0027. Pure-Rust, offline, bounded native codecs
complete the documented gaps:
- **Video:** VP8 and AV1 IVF encode/decode (pure-Rust `vp8-encoder`/`vp8-decoder`,
  `rav1e` + `rav1d` isolated FFI adapter; 8-bit 4:2:0 opaque, exact rational
  fps, bounds 100000 frames/16384 side/512 MiB encoded/1 GiB decoded); HEVC
  Main-profile Annex-B encode/decode via pure-Rust `effectcraft-hevcenc`/
  `filmcraft-hevc` (8-bit 4:2:0 opaque, odd dimensions carried in
  `NINOCUT-HEVCDIM1` SEI, keyint 60, <=1 GiB); ProRes MOV encode/decode via
  pure-Rust `filmcraft-prores` (single QuickTime video track, six
  profiles/fourccs `apco/apcs/apcn/apch/ap4h/ap4x`, 10-bit 4:2:2 opaque or
  4:4:4 with alpha for 4444/4444XQ); Ogg Theora `.ogv` encode/decode via
  pure-Rust `oxideav-theora` with dedicated bounded Ogg muxer (8-bit 4:2:0
  opaque, fixed serial, 4:2:0 decode only). All deterministic.
- **Audio:** Ogg Vorbis encode (mono/stereo 8-192 kHz, quality 0..=100,
  deterministic pure-Rust libvorbis-port, gapless EOS granule) and Ogg Vorbis
  1-8 channel decode; Ogg Opus mapping-family-1 3-8 channel encode/decode
  (48 kHz) plus multi-logical-stream API (`ogg_stream_serials`,
  `decode_ogg_stream`, `decode_ogg_streams`); HE-AAC v1 ADTS encode/decode
  (mono/stereo, SBR rates 16-96 kHz, 8-192 kbps, implicit SBR, probe reports
  core rate, no gapless trim); MP3 VBR quality 0..=9 plus LAME/Xing gapless
  delay/padding trim for CBR and VBR; extended FLAC API for 8/16/24-bit PCM,
  1-8 channels, 8-192 kHz exact lossless (legacy PCM16 wrapper unchanged).
- **Image:** WebP lossy still encode (quality 1..=100, alpha lossless) and
  lossless/lossy animated WebP encode/decode (all frames, millisecond delays,
  loop count, max 4096 frames) plus still/first-frame compatibility helpers;
  JPEG CMYK/YCCK (Adobe APP14) and 12/16-bit lossless grayscale (L12/L16)
  decode to opaque RGBA8.
- **Container/probe:** `ContainerFormat` adds IVF VP8/AV1, HEVC, ProRes, Ogg
  Theora, HE-AAC ADTS; `MediaInfo` adds video/audio codec labels; CLI probe
  labels include `ivf-vp8`, `ivf-av1`, `hevc`, `prores`, `ogg-theora`,
  `aac-adts`.
- **CLI codec commands:** session-scoped atomic (except global non-mutating
  `codec capabilities`/`codec hardware`) `codec vp8 <png-dir> <out.ivf>
  [--fps default 30] [--quality 1..=100 default 80]`, `codec av1`,
  `codec hevc <out.hevc>`, `codec prores <out.mov> [--fps] [--profile
  proxy|lt|standard|422|422hq|4444|4444xq default 422hq]`, `codec theora
  <out.ogv>`, `codec heaac <in> <out> [--bitrate default 96, 8..=192]`
  (payload `profile: heaac_v1`), extended `codec ogg [--quality 1..=100
  default 80] [--codec opus|vorbis default opus]` (Vorbis encode; multi-stream
  decode selects first logical stream), `codec mp3 [--mode cbr|vbr default cbr]
  [--bitrate 32..=320 default 192 CBR] [--quality 0..=9 default 4 VBR]`
  (incompatible explicit flags rejected; gapless decode), `codec flac` PCM
  WAV 8/16/24-bit 1-8ch 8-192 kHz preserving bit depth/channels/rate, `codec
  webp [--fps default 30] [--quality 1..=100 default 80] [--lossy] [--once]`
  (still lossy/lossless, animated WebP, first-frame decode), `codec convert`
  with WAV/MP3/FLAC/Ogg Opus+Vorbis/HE-AAC `.aac` targets and strict flag
  applicability (`--quality` JPEG/Ogg, `--bitrate` MP3/AAC, `--codec` Ogg),
  extended `codec frames` for all new containers and all animated GIF/WebP
  frames (audio extraction only containers with audio), and global `codec
  hardware` reporting `available:false`, `supported:false`, reason, and
  `software_codecs` (no fake hardware acceleration). `codec capabilities`
  updates formats/limits/render_outputs + `hardware_acceleration`.
- **Animated image assets:** engine `AssetMap` stores all animated GIF/WebP
  frames, millisecond delays, and loop metadata (limits 4096 frames, 16M
  px/frame, 256 MiB RGBA); image nodes select frame at render playhead time and
  timeline image clips at exact source time (`source_in + (timeline_time -
  clip.start) * speed`); zero-delay frames contribute no time; infinite loops
  wrap, finite loops hold last frame after their cycles; still images unchanged;
  asset/cache hash includes all frames/delays/loop; HTML frame export uses the
  timed frame.
- **Render:** `--split N` (2-32) works for all render formats (`.mp4`,
  `.webm`, `.gif`, `.png`, `.jpg`/`.jpeg`, `.webp`): workers render frame
  ranges, parent merges order and encodes target, aggregates strict warnings,
  and publishes atomically with no partial output; single-frame formats with
  N>=2 fail typed frame-count error; `--clip` remains incompatible with split
  (M27 later adds split `--effect-plugin` support). Render `--mastering` (MP4/WebM with audio; requires
  audio; rejected for PNG/JPEG/WebP/GIF) enables dynamic mastering
  (multiband compressor + 4x true-peak look-ahead limiter + target LUFS default
  -14 via `--target-lufs`; `--target-lufs` requires `--normalize-audio` or
  `--mastering`; default linear `--normalize-audio` path unchanged without
  `--mastering`; summary `audio.mastering` report).
- **Audio CLI + music/mastering:** `audio compose --score FILE --output WAV
  [--session-id] --json` renders `ninocut.music/v1` deterministic stereo
  PCM16 WAV (default 48000 Hz, 8-192 kHz; tempo 20..=400; meter; exactly one
  of bars or duration_seconds <=120; <=64 tracks; <=100000 notes; 13
  instruments sine/triangle/saw/square/noise/fm/pluck/kick/snare/hi_hat/clap/
  tom/riser; ADSR/filter/notes MIDI or Hz/detune/velocity/pan; per-track delay
  and reverb; linear pan; solo/mute; exact beat-to-sample rounding; payload
  output/sample_rate/channels/frames/duration_seconds/peak/clipped_samples/
  tracks_rendered + analysis); global non-mutating `audio instruments`;
  `audio master <input> <output> [--config FILE] [--target-lufs] [--ceiling-dbfs]
  [--no-multiband] [--output-gain-db] --session-id --json` (supported audio
  input -> PCM16 WAV atomic; `MasteringConfig` defaults/order: sanitize ->
  multiband compressor (3 bands, 200/2000 Hz crossovers) -> output gain ->
  target-LUFS gain -> 4x true-peak look-ahead limiter (ceiling -1 dBFS,
  lookahead 5 ms, release 80 ms, oversample 4) -> safety clamp; report
  lufs/peak before/after, max/average compressor + limiter reduction,
  target_reached, clipped_samples, config; single pass may report
  target_reached=false on limiter-heavy material).
- **Renderer/GPU:** 2D GPU renders gradients, paths, masks,
  blur/shadow/glow/color_adjust, non-normal blends, clips, groups/opacity and
  nested effects over `RGBA16F` intermediates without `gpu_cpu_fallback`
  (explicit fallback only adapter limits/data textures/>64 masks/target limit/
  validation; ~6-8 code values from CPU, fixed adapter deterministic; Windows
  WARP tested, Linux skips GPU runtime without adapter). Partial dirty-region
  rendering supports effects/masks/clips/groups without unconditional
  full-frame fallback (CPU region byte-identical, dirty rect expanded by effect
  reach; GPU region full target + crop exact not faster; fallback warning
  `partial_render_fallback`). 3D GPU parity for base-color/MR/normal/
  occlusion/emissive textures, directional/point/spot lights, depth/alpha/
  blending, skinning/hierarchy/cameras/near clipping, warnings parity (2 code
  values opaque, 3 blended); GPU visibility queries unsupported so
  fragments_written/triangles_rasterized/triangles_clipped stay 0.
- **Fonts + Linux:** persistent per-user font directory (`NINOCUT_USER_FONTS`
  or install-root `config/fonts`) loaded after system+bundled+embedded;
  global `font import <FILE> [--name NAME] [--replace]` validates
  TTF/OTF/TTC/OTC (<=64 MiB, parseable faces, safe basename) and atomically
  copies; `font remove <NAME>` deletes one regular imported file; `font
  list`/`status` report user font fields; `NINOCUT_FONTS` override excludes
  user fonts. Linux release builds on Ubuntu 22.04 with max GLIBC 2.35
  (`scripts/check-glibc-compat.sh`, rejects GLIBC_PRIVATE), `.deb` metadata
  `Depends: libc6 (>= 2.35)`, Debian 13 container smoke tests for portable
  binary and installed `.deb`.
- **Docs/skills/CI:** all eight skills + `skills/README.md` updated with M26
  capability paths (`codec.vp8`, `codec.av1`, `codec.hevc`, `codec.prores`,
  `codec.theora`, `codec.heaac`, `codec.hardware`, `audio.compose`,
  `audio.instruments`, `audio.master`), `docs/codecs.md` full matrix/limits,
  `docs/editor-cli.md`, `docs/github-actions.md`, README, CHANGELOG,
  SECURITY/security docs; two-hour soak runs post-release in the release
  workflow and on manual dispatch (not on every main push); CI/release
  failures auto-open or update a GitHub issue; official plugin suite docs/ADR
  0028 kept.

Acceptance evidence: M26 backend tests (`m26_video_codecs.rs`,
`m26_audio_codecs.rs`, `m26_image_codecs.rs`, `m26_gif_animation.rs`,
music/mastering engine tests, GPU parity/dirty-region tests, animated asset
tests, font import tests, marketplace suite tests) and CLI integration tests
(`crates/ninocut-cli/tests/m26.rs`, `skills_coverage.rs`) passed Linux + Windows
branch workflows: AV1/VP8 50060342542, HEVC/ProRes/Theora 50064694190, image
codecs 50062909990, audio codecs 50071027495, audio engine 50064605351, 2D
renderer 50070689800, 3D GPU 50066352897, animated assets 50084666277, fonts
50063038223, GLIBC 50059699270, plugin suite 50074574790, lockfile generation
50082313796, CLI 50121769329. The merged v1.4.0 tree is verified by the full
main CI workflow (Linux check/tests + Windows tests/install matrix + 2-hour
soak on main push); no local build/test commands are run per project policy.

### Official plugin suite repository and additive index flags (post-M26 additive, implemented)

Implements ADR 0028 for the official multi-effect repository
<https://github.com/theMikudev/NinoCut-MainFX> (`NinoCut-MainFX`). The
`ninocut.marketplace-index/v1` schema and client entries add optional booleans
`official` and `suite` (omitted when false to preserve existing index JSON).
The hourly indexer reads search item `topics` case-insensitively,
sets `suite: true` for topic `NinoCut-suite`, sets `official: true` only for
the canonical allowlisted `https://github.com/theMikudev/NinoCut-MainFX`
repository, preserves sorting/dedup/pagination/rate limits, and keeps the
checked-in root `marketplace.json` entry for MainFX with `official: true` and
`suite: true`; the workflow validates optional boolean flags and runs a pure
bash/jq indexer fixture test. New schema `ninocut.plugin-suite/v1`
(`schemas/plugin-suite.schema.json`, embedded in `ninocut-schemas`) defines a
suite manifest with non-empty name, optional description/author/license, and a
non-empty ordered `plugins` array (no plugin-count cap) of nested validated
`ninocut.plugin/v2` manifests plus optional safe `.wasm` asset basenames
(default `<id>.wasm` when safe); duplicate ids/assets and unsafe names are
rejected. Clients parse repository-root `marketplace.json` as either single
plugin or suite, accept suite metadata only when the cached index entry has
`suite: true` (typed `plugin.marketplace.suite_not_indexed` error naming
topics `NinoCut-suite` + `NinoCut-marketplace` otherwise), and expose
`official`/`suite` in search, `kind`/`official`/`suite`/`suite_metadata`
in info, and suite asset filtering in versions. `plugin marketplace-install`
adds `--plugin ID` (required for suites, rejected for single-effect repos,
missing/unknown ids list available ids); suite install/update verify the
selected release's named asset (SHA-256 when present, BLAKE3, WASM header,
size), record optional `asset` in `installed.json`, and update using the
recorded repository while selecting the requested or latest release containing
that asset and preserving enabled/rollback semantics. Existing single-effect
behavior is unchanged. Docs updated: ADR 0028, `docs/plugin-development.md`
(MainFX `plugins/<slug>/` layout, root suite manifest, per-plugin
`Build.exe` builds and release assets, topics), `docs/plugin-sdk.md`,
`docs/github-actions.md`, `skills/plugin-usage/SKILL.md`, README, CHANGELOG.
Tests cover suite schema/index flags, indexer fixture detection, plugin crate
mock HTTP suite validation/info/versions/install/update flows, CLI JSON suite
flows and capabilities metadata, and existing single-effect tests. No local
build/test commands were run per project policy; verification uses the
branch-only GitHub Actions workflow on Linux and Windows.

### M27 - Rich plugin SDK v3, ABI v2, plugin skills, one-command official suite install (implemented)

Implements ADR 0029 and keeps `ninocut.plugin/v2` + `ninocut.effect/v1`
plugins working unchanged.
- **Manifest v3:** `ninocut.plugin/v3` adds typed parameters (float, int, bool,
  enum, color, vec2/vec3/vec4, curve, gradient, lut, matrix, path; max 256)
  with typed defaults/bounds/options, label/group/unit/ui/animatable metadata,
  fixed little-endian param blobs (1 MiB limit), typed JSON overrides,
  keyframed params (`linear`/`step`/`ease`), presets, named extra inputs
  (image/matte/map/background/previous_frame/next_frame/data), output formats
  (`rgba8`/`rgba32f`), `same`/`custom` dimensions, and optional
  `skills` paths (`SKILL.md` or `skills/<slug>/SKILL.md`). Suite schema
  `ninocut.plugin-suite/v1` accepts v2/v3 nested manifests and optional safe
  relative `path`. Schemas: `plugin-manifest-v3.schema.json` (embedded) and
  updated suite schema.
- **ABI v2:** `process_v2(ctx_ptr)` with 96-byte frame/time/fps/duration/
  params/inputs context, 32-byte input descriptors (source + extras + previous/
  next frame/data roles), 40-byte result descriptor (formats/dimensions/bounds/
  color space), deterministic reverse deallocation, finite float validation,
  linear premultiplied RGBA32F to sRGB premultiplied RGBA8 conversion with raw
  `linear_rgba` exposed, and updated limits (256 MiB memory/output, 64 MiB
  input, 256 MiB total inputs, 16 inputs, 1 MiB params); v1 preserved.
- **SDK builder v3 DSL:** `output rgba8|rgba32f`, zeroed f32 `buffer`
  arrays, acyclic expression `fn`, multiple named `pass` blocks with
  earlier-pass sampling (rgba8/rgba32f storage), if/else/for/while and
  compound assignment, typed/complex parameter accessors, frame/time/fps/
  duration context, nearest/bilinear/Catmull-Rom sampling with clamp/repeat/
  mirror wrap for source/inputs/prev-next/passes, data input access, full math
  built-ins as import-free WAT helpers with finite domain fallbacks, and
  deterministic hash/value-noise/fbm/Worley primitives. v3 metadata parsing,
  skill-file validation, and v3 build/runtime tests added; legacy v2 compiler
  path unchanged.
- **CLI:** `render start` adds `--effect-preset` and repeatable
  `--effect-input NAME=PATH`; v3 `--effect-params` accepts typed/keyframed
  JSON (legacy hex preserved); frame context and automatic previous/next frame
  inputs; effects apply across GIF/WebM/MP4 including `--split`; dry-run
  checks plugin/preset/inputs. `--get-skills` additionally writes enabled
  plugin skills as `skills/plugin-<safe-id>/SKILL.md` or
  `skills/plugin-<safe-id>-<slug>/SKILL.md` and reports them. New
  `plugin install-official` (alias `official-install`, path
  `plugin.install-official`) with `--version`/`--cache`/`--dry-run`
  installs/updates the full canonical MainFX suite idempotently with existing
  digest/BLAKE3/WASM/manifest verification and fetches declared skill files.
  `install` adds `--official-plugins`/`--no-official-plugins`; interactive
  TTY installs (including `NinoCut-Setup.exe`) show local/official plugin
  counts and download size and prompt once; JSON/non-interactive installs never
  prompt and report `official_plugins_command`.
- **Docs/skills/security:** README, `docs/plugin-sdk.md`,
  `docs/plugin-development.md`, `docs/editor-cli.md`, security docs,
  `docs/adr/0029-rich-plugin-sdk.md`, and skills explicitly teach plugin
  `SKILL.md` delivery, rich v3 authoring/rendering, and the one-command
  official suite install, and state that official effect plugins (glow/deep
  glow/drop shadow/MainFX ~1100 effects) are NOT bundled and must be installed
  explicitly.
- **Decisions / remaining:** built-in node effects `blur`/`shadow`/
  `color_adjust`/`glow` remain for HTML/CSS parsing, masks, and renderer parity
  and are explicitly marked HTML/CSS parse effects (`html_parse`): scene API
  `Effect::source()` / `HTML_PARSE_EFFECT_SOURCE`, CLI effect payloads
  `source: "html_parse"`, schema/docs/skills labels (user decision 2026-12-18).
  Hardware codecs remain honestly reported unavailable/unsupported by
  `codec hardware` with software fallback (confirmed by user 2026-12-18); DSL
  output dimensions remain source-sized (custom dimensions are supported at
  ABI/manifest level for hand-authored modules); no audio plugin ABI was added;
  the official effect suite content lives in `theMikudev/NinoCut-MainFX`.

Acceptance evidence: docs/schemas branch run 50170678896, core run 50183535558,
SDK run 50185379473, CLI run 50193370537 (all Linux + Windows green);
integration branch `feat/plugin-v3` run 50196467435 (Linux + Windows targeted
workspace checks/tests); main CI run 50197564735 on merged v1.5.0 commit
`e9f224d` green (Linux check/tests, Linux GLIBC 2.35 + Debian 13 portability,
Windows tests/install matrix, 2-hour soak); release workflow 50214748278
published v1.5.0 with six verified assets. The v1.5.1 HTML/CSS parse effect
marker follow-up is verified by the main CI and release workflows after push.
No local build/test commands are run per project policy.

### M28 - Audio plugins, persistent state, node plugin effects, codec profiles/hardware framework, GPU/3D completion (implemented)

Implements ADRs 0030-0035 and keeps `ninocut.plugin/v2` + ABI v1 plugins
working unchanged.
- **Audio effect plugins (ADR 0030):** manifest v3 optional `effect.media`
  (`"image"` default or `"audio"`; audio rejects inputs and ignores output),
  ABI `ninocut.audio-effect/v1` (`process_audio`, 96-byte context, 32-byte
  result descriptor, interleaved f32 1-8 channels 8000-192000 Hz,
  `max_audio_samples` default 16,000,000 valid 1..=64,000,000, finite-float
  validation); SDK audio DSL `audio { ... }` with `input_at`, channel/frame
  context, params/presets/functions/buffers/math/noise; CLI `audio effect`
  (supported audio/media decode to interleaved f32, PCM16 WAV atomic output,
  analysis/fuel payload) and render `--audio-effect-plugin`/
  `--audio-effect-params`/`--audio-effect-preset` (MP4/WebM with audio,
  applied once in the parent after mixing and before normalize/mastering,
  dry-run validation, split-safe, `audio.plugin` summary).
- **Persistent plugin state (ADR 0034):** v3 manifest `effect.state_bytes`
  (unsigned integer 0..=1,048,576, default 0; v2 rejects non-zero), per-
  `WasmEffect` zero-initialized state retained across successful `run_v2`/
  `run_audio`, `state_len()`/`reset_state()`, ABI context offsets 64/68/72
  (`state_ptr`, `state_len`, `state_flags` fresh-zero bit, zeroed when
  state-free), reverse allocation/free order including state, previous-state
  rollback on non-zero status/descriptor failure/trap (traps poison); DSL
  `state NAME[SIZE];` (1..=4096, max 32 arrays/65536 total floats, unique
  across buffers/state, out-of-range read 0/write ignored, host-owned initial
  zero, image+audio) with exact `effect.state_bytes` manifest match
  validation; builder JSON `schema`/`media`/`state_bytes`/`skills`.
- **SDK output dimensions/bounds (ADR 0033):** v3 `output { format; width;
  height; offset_x; offset_y; }` expressions (params/context/source dims/
  math/noise/functions; no pixel/state reads), manifest `dimensions:
  "custom"` + format validation, host descriptor width/height/bounds/limits
  validation and `EffectOutput.bounds`; CLI custom-sized single-frame
  PNG/JPEG/WebP output, sequential multi-frame application requiring identical
  final dimensions (`invalid_state` otherwise), split parent application,
  summary width/height, and dry-run planned/source dimensions.
- **Node plugin effects (ADR 0035):** additive scene node `plugin_effects`
  (`plugin`, JSON object `params` with `null` -> `{}`, `enabled`,
  `padding` finite 0..=1024 target pixels) in scene/project/checkpoint
  schemas; session-scoped `node plugin-effect add/update/remove/list` with
  typed errors/payloads; `node show/list/query` expose `plugin_effects` and
  `--has-effects` matches built-in or plugin effects; CPU plugin host applies
  enabled image attachments (v3 ABI v2 / legacy v2 ABI v1) after native layer
  effects in declaration order on padded per-node scratch regions (groups/
  nested groups work), requires RGBA8 same-size output, rejects audio/
  keyframes/extra inputs/prev-next (node effect v1), caches one instance per
  plugin/node/effect across sequential frames (frame cache disabled when
  enabled), GPU returns `plugin effects require CPU` -> explicit
  `gpu_cpu_fallback`, split worker processes start fresh state per chunk;
  `--dry-run`/capture/inspect/`project export-html` validate attachments;
  HTML export marks `effects`/`effect.plugin` as `raster_fallback` in
  per-node tiles.
- **Codec/container profiles + hardware framework (ADR 0031):** render
  `.mov` (silent ProRes 422 HQ), `.ogv` (silent Ogg Theora), `.ivf`
  (silent VP8 default or AV1 with `--video-codec av1`; `auto|vp8|av1`
  validation), `.hevc` (silent HEVC Annex-B) with audio rejection, split/
  dry-run/capabilities/summary updates and engine/CLI video assets; Ogg
  `codec ogg --stream INDEX|--serial U32` multiplexed decode selection and
  additive probe `stream_count`; extended FLAC 32-bit; pure-Rust
  `ninocut-codec::hardware` deterministic side-effect-free probe,
  `HardwareCodec`/`HardwareBackendInfo`/`HardwareCapabilities`/
  `HardwareBackend` compile-time registry/extension point, optional H.264/
  HEVC dispatch seams with safe byte-identical software fallback, honest
  `available:false`/`supported:false` `backends`/reason/`software_codecs`/
  `extension_point` in default/CI builds.
- **Renderer/GPU M28 (ADR 0032):** 2D GPU region path renders region-sized
  canvas/intermediate/final/readback resources with bounded effect scratch
  (unbounded nested effect groups still allocate full-target scratch);
  Linux CI installs Mesa lavapipe software Vulkan, verifies with
  `vulkaninfo --summary`, sets `NINOCUT_REQUIRE_GPU=1` (fail loudly when
  adapter/device creation fails) and runs required 2D/3D
  `gpu_required_adapter_smoke` tests; GPU 3D reports real occlusion-query
  `triangles_rasterized` and deterministic CPU-classified
  `triangles_clipped`, with `fragments_written`/`triangles_culled`
  explicitly unavailable (0).
- **Other fixes/docs:** Windows session watcher accepted sockets forced to
  blocking mode; docs/schemas/skills/ADR README updated; workspace version
  bumped to 1.6.0; official MainFX effect plugins remain not bundled.

Remaining honest limits:
- No real platform hardware codec backend is compiled: only the framework,
  deterministic probe, extension point, mock dispatch test seam, and optional
  H.264/HEVC dispatch/fallback are implemented (`available:false`/
  `supported:false` in default/CI builds).
- Node plugin effects v1 are static-params-only (no keyframes/extra inputs/
  previous-next frames), image/RGBA8 same-size only, and CPU-only (GPU falls
  back with `gpu_cpu_fallback`); `--split` workers start fresh state per
  chunk.
- Ogg Vorbis encode >2 channels, HE-AAC v2/PS, and M4A/MP4 HE-AAC muxing are
  not implemented with the current pure-Rust crates; new render containers
  (`.mov`/`.ogv`/`.ivf`/`.hevc`) are silent.
- 3D GPU `fragments_written` remains 0 (unavailable; DX12/WARP lacks
  pipeline statistics and occlusion queries are boolean only), while
  `triangles_culled` is deterministic with CPU parity (M31);
  2D GPU region nesting with unbounded effect groups keeps full-target scratch.

Acceptance evidence: branch CI runs codec 50280004219, render 50280779812 +
ci.yml 50283151965, audio 50283946110, CLI 50299849335, state 50309987836,
output-cli 50309163612, SDK 50291332734, node 50335034328, and integration CI
50314237152 (Linux + Windows green). Final verification of the merged v1.6.0
tree is performed by the main CI/release workflow after merge; no local
build/test commands are run per project policy.

### M29 - Node plugin effect keyframes and GPU plugin-effect path (implemented)

Implements ADRs 0036 and 0037.
- **Keyframes (ADR 0036 + M31 vec4):** `PropertyPath::GenericVec2`/
  `GenericVec3`/`GenericVec4` (and `ninocut_core::Vec4`, ValueKind Vec2/Vec3/
  Vec4, serde/display/CLI aliases, schema branches in scene/project/checkpoint);
  `apply_animation_sample` maps `plugin_effect.<index>.<param>` generic
  scalar/bool/color/vec2/vec3/vec4 channels into node plugin effect `params`
  (finite sanitization, missing/incompatible ignored); CLI animation
  channel/keyframe/evaluate commands support the new vector paths;
  `CliPluginHost` recompiles per-frame params from incoming
  `LayerPluginEffect.params` with a last-compiled cache, preserves state, and
  returns typed errors for invalid animated values. Complex params
  (curve/gradient/lut/matrix/path) and enum option names remain static.
- **GPU plugin-effect path (ADR 0037):** `GpuRenderer` render/region paths
  accept the optional `PluginEffectHost`; after native effects each enabled
  node plugin effect reads back only its bounded scratch region, uses shared
  linear-to-sRGB premult RGBA8 conversion, calls the WASM host,
  validates same dimensions, converts back and uploads into a same-region GPU
  texture to continue native/plugin chains and compositing. Scenes with plugin
  effects keep `backend: Gpu` and no `gpu_cpu_fallback` warning on
  Windows WARP/Linux lavapipe; CPU bytes unchanged; region render equals full
  GPU crop; missing host/wrong dims/host errors propagate typed.

- **Optional Windows Media Foundation hardware backend (ADR 0038):**
  target-specific `windows` 0.52 dependency on `cfg(windows)`; new
  `hardware_windows.rs` (all unsafe FFI/COM isolated with SAFETY comments)
  registers `windows-media-foundation` with hardware-only H.264 and HEVC
  decoder/encoder MFT enumeration (`MFT_ENUM_FLAG_HARDWARE |
  MFT_ENUM_FLAG_SORTANDFILTER`; software MFTs are never counted), cached
  deterministic probe with balanced COM/MF init, Annex-B/SPS/PPS + NV12/RGB32
  decode with BT.709 conversion, hardware H.264/HEVC encode with
  AVCC-to-Annex-B normalization and HEVC VPS/SPS/PPS sequence-header
  prepending, bounded frame/sample/dimension limits, and safe byte-identical
  software fallback on any MF failure. Linux keeps only the unavailable
  placeholder; `codec hardware` and `codec capabilities` report real
  availability/backends honestly; real hardware execution requires a Windows
  machine with a hardware H.264/HEVC MFT and is not exercised on hosted CI.

Remaining honest limits: Linux has no hardware codec backend, Windows wires
only H.264/HEVC hardware MFTs (AV1/VP9/audio hardware not wired), and hosted CI
has no hardware MFT so real hardware execution is unverified; node plugin params
beyond scalar/bool/color/vec2/vec3/vec4 remain static; Ogg Vorbis >2ch encode
and HE-AAC v2/PS remain unimplemented (M4A/MP4 HE-AAC v1 implemented, no
gapless edit-list trim); 3D GPU
`fragments_written` remains 0 (DX12/WARP lacks pipeline statistics;
occlusion queries are boolean only) while `triangles_culled` is deterministic
with CPU parity; unbounded nested 2D GPU effect groups keep full-target scratch.

Acceptance evidence: keyframes branch run 50362192764, GPU plugin branch run
50360482865, M29 docs run 50369733292, M29 integration run 50373520795, Windows
MF hardware backend run 50378467411 (all Linux + Windows green); merged v1.7.0
tree verified by main CI and release workflow; automatic 2-hour soak runs in
the release workflow after publishing and failures auto-open GitHub issues
(user decision 2026-12-18). Release v1.7.0 published 2026-12-19 with 6 verified
assets; release workflow 50413807241 completed successfully including the
post-release two-hour soak. No local build/test commands are run per project policy.

### M32 - Plugin SDK v3 gap closure from GitHub issue #11 (fuel scaling + input queries implemented; remaining gaps planned)

Verification against the v1.7.0 tree of the issue #11 report (written against
v1.5.1): already resolved by M28/M29/M31 are the audio effect ABI
(`ninocut.audio-effect/v1`, `process_audio`, PCM f32 audio plugins),
persistent per-instance state (`effect.state_bytes` + DSL `state`),
animatable scalar/int/bool/enum/color/vec2/vec3/vec4 parameters and node plugin
keyframes, extra image/matte/map/background/data inputs (max 16) with
previous/next frame roles, custom output dimensions/bounds
(`output.dimensions = "custom"`, `out_width`/`out_height`/`origin_*`), and
RGBA32F pass/output formats. Still verified missing and tracked here:

- **Fuel scaling (implemented, branch CI 50410494915):** `EffectLimits`
  defaults to base `fuel=200,000,000`, `fuel_per_pixel=1024`,
  `fuel_per_audio_sample=512`, `max_fuel=2,000,000,000`; image budget
  `min(max_fuel, fuel + source_pixels * fuel_per_pixel)`, audio
  `min(max_fuel, fuel + interleaved_samples * fuel_per_audio_sample)`;
  configurable/0 disables scaling; effective budget reported in
  `fuel_used`/`FuelExhausted`.
- **Input queries (implemented, branch CI 50410494915):** v3 DSL
  `input_available("name")` (Bool), `input_width("name")`,
  `input_height("name")`; source always available, missing/unavailable/data
  inputs return false/0/0 deterministically; unknown names typed DSL errors.
- **Temporal access:** bounded arbitrary frame-offset/history fetch, parameter
  history windows, and host subframe/motion-blur sampling beyond ±1 frame.
- **Stateful/3D/stack data:** particle/geometry and depth buffers, host 3D
  camera/light transforms, and a "source before earlier effects" input role.
- **Host data:** mask/path/brush geometry binding, expression controller
  values, tracking/optical-flow data, font/text layout API, host-mediated
  external data (LUT/ICC/OCIO) inputs, and region/contour primitives.
- **Reductions/HDR:** frame-wide reduction/shared-buffer primitives
  (histogram/min/max/sum) and RGBA16F/RGBA32F/auxiliary-channel (depth/ID/
  normal) inputs.
- **Bounds/params:** layer-bounds growth semantics for custom effect output and
  larger/animatable complex params (curve >16 points), plus host layer-quality
  and working color-space queries.
- **Issue #20 follow-up implemented (branch CI 50905280196):**
  `EffectLimits::with_fuel_limit` bounded `10,000..=16,000,000,000`; additive v3
  manifest `effect.fuel_limit` optional u64 (range validated typed, v2 rejects);
  CLI `--effect-fuel-limit U64` on render start/capture/inspect/project
  export-html/audio effect (split workers forwarded) with precedence CLI >
  manifest > default; out-of-range typed invalid_argument; fuel exhaustion
  still typed plugin.fuel_exhausted with effective budget. `render start
  --dry-run --json` adds `plugin_fuel` with deterministic per-call caps for
  post_effect, audio_effect (explicit WAV) and static node_effects (null/
  unknown for animated/precomp-scoped/non-visible), explicitly budget caps not
  predicted fuel_used; docs/skills/schema/builder/tests updated.

### M33 - Native .ncx plugin package format from GitHub issue #12 (implemented)

Verified valid feature request: a self-contained NinoCutFX package format
around the existing sandboxed WASM effect model, starting after the v1.7.0
release.

- **Format:** ZIP-compatible `.ncx` package containing `manifest.json`
  (existing v3 or legacy v2 effect manifest plus package/effect version
  declarations), `effect.wasm`, optional `SKILL.md`, and optional
  `assets/` (presets/resources) with safe relative paths, bounded entry
  count/sizes, deterministic validation, and an extensible structure for
  future package capabilities. WASM remains the executable format; no native
  DLLs, web plugins, external runtime, or new capability grants.
- **CLI/host:** `plugin install <file.ncx>`, uninstall/update through the
  existing registry, inspect/validate command with typed diagnostics, compact
  installed-effect index so agent context loads only the selected effect's
  embedded `SKILL.md` on demand, asset access bounded to the installed package,
  and embedded WASM execution through the existing sandboxed host.
- **Marketplace:** release assets may ship `.ncx` packages alongside or
  instead of standalone `plugin.wasm`; suite `marketplace.json` stays compact
  discovery metadata without per-effect full manifests.
- **SDK:** bundled `Build.exe` / builder packages compiled `plugin.wasm`,
  manifest, optional `SKILL.md`, and assets into a ready-to-release `.ncx`
  automatically while preserving existing v2/v3 build modes and offline,
  self-contained SDK behavior.

**Implemented (branch CI 50421650669 Linux+Windows green, `--locked`):**
ZIP `.ncx` with `manifest.json` wrapper schema `ninocut.plugin-package/v1`
(`schemas/plugin-ncx.schema.json`), `effect.wasm` with BLAKE3/SHA-256,
optional README/skills/assets; raw EOCD/central-directory preflight rejects
duplicates/case collisions/encrypted/ZIP64/multi-disk/malformed archives;
safe relative ASCII paths; limits 256 entries, 32 MiB archive/uncompressed,
16 MiB WASM; typed `plugin.package_unsafe/limit/incompatible`, `checksum`,
`invalid`. CLI `plugin inspect <file.ncx>` (global non-mutating) and
`plugin install <file.ncx>` (atomic install/update preserving enabled; record
package metadata; bounded assets API; `--get-skills` delivers embedded skills;
`plugin list` compact metadata). SDK builder writes deterministic `plugin.ncx`
by default (`--package-out/--package-version/--no-package`, `--check` in
memory). Follow-up: marketplace `.ncx` release assets implemented (branch CI
50432685983; single releases prefer `plugin.ncx` then `<id>.ncx` then
`plugin.wasm`, suites accept `.ncx`/`.wasm`, bounded 32 MiB download with
GitHub `sha256:` + BLAKE3, package ID/version validation, recorded
provenance and atomic update/rollback). Remaining limits: direct URL `.ncx`
install, signatures/trust keys, assets CLI command, ZIP64/multi-disk, v2
skills.

### M34 - After Effects-style compositing for layers and effects (v1.8.0 core implemented; follow-ups tracked)

User direction (2026-12-19): NinoCut remains a video editor, but its core
editing model should move from a Premiere-style timeline editor toward an
After Effects-style **compositor** for motion graphics and VFX, driven fully by
the headless JSON CLI (no GUI).

- **Composition model:** nested compositions/precomps, first-class layers with
  stable IDs, parenting, 2D/3D layers, camera/light layers, shape layers,
  adjustment layers, track mattes (alpha/luma), pre/post-effect layers, blend
  modes, layer styles, masks on layers/effects, and per-layer effect stacks
  with multi-input chains.
- **Unified compositing pipeline:** render layers and their effect stacks in a
  deterministic composition graph (not only a linear timeline); explicit
  layer + effect render order, bounds/dilation, motion blur/shutter, frame
  blending, time remapping, and expression/controller rigs.
- **CLI/agent surface:** versioned composition/effect-stack JSON commands and
  schemas, capability/flag discovery, dry-run/plan inspection, and deterministic
  CPU/GPU parity; the timeline remains for clip/audio editing while compositor
  compositions become the primary motion-graphics workspace.
- **Phasing:** (1) composition/layer/effect-stack data model + CLI + schema
  migrations; (2) precomps, adjustment layers, mattes, layer/effect masks,
  parenting and effect chains; (3) expressions/controls, motion blur, time
  remapping and time-varying effect stacks; (4) GPU parity/caching and
  migrations from existing scene/timeline nodes without breaking the CLI
  contract. Leverages M32/M33 plugin capabilities (temporal access, host
  masks/paths, source-before-effect-stack input, reductions, HDR inputs) as
  they land.

### M35 - Missing codec/container expansion (phase 1 + AVIF implemented in v1.8.0; remaining gaps tracked)

Verified missing native media coverage (pure-Rust, offline-first, bounded, no
FFmpeg/system codecs; keep CLI/schema compatibility and existing fallbacks):

**Containers / video container-codec combinations**
- HEVC inside MP4/MOV (`hvc1`/`hev1` + `hvcC`, read/write/probe/CLI/render) -
  **implemented** (branch CI 50413941541; AIFF/AIFC + BMP branch CI
  50420980687; `encode_hevc_mp4` family,
  `extract_hevc_mp4_config`, `codec hevc ... .mp4 [--audio ...]`, `codec
  frames`, `render .mp4 --video-codec hevc`; `hev1` decode/probe accepted,
  no `hvc2`/multilayer).
- **AV1 in WebM implemented** (branch CI 50599860147; `V_AV1` track +
  validated `av1C` CodecPrivate, silent AV1 and AV1+Opus deterministic WebM
  mux/demux, rav1e/rav1d 8-bit 4:2:0 Main, probe `webm`/`video_codec: av1`,
  CLI `codec webm --video-codec av1`, `codec av1 ... .webm`, `codec frames`/
  convert/render `.webm --video-codec av1`, assets/capabilities/tests/docs;
  no 10-bit/4:2:2/4:4:4/alpha/multi-track/encryption), **AV1 in MP4
  implemented** (branch CI 50612174101; `av01`+`av1C`/`colr` mux/demux,
  AV1+AAC-LC/HE-AAC v1/PCM16 audio, `codec av1 ... .mp4`, render `.mp4
  --video-codec av1`, probe/frames/convert/assets/capabilities, strict
  validation; 8-bit 4:2:0 Main, no Opus audio in video MP4/edit lists/fragmented MP4),
  **full Matroska/MKV implemented** (branch CI 50670376560; DocType
  matroska, V_MPEG4/ISO/AVC H.264 Baseline + avcC, V_MPEGH/ISO/HEVC Main +
  hvcC, V_AV1 + av1C, V_VP9; A_AAC AAC-LC/HE-AAC v1, A_OPUS 48k mono/stereo
  + CodecDelay/SeekPreRoll/DiscardPadding, A_FLAC PCM16 wrapper; strict EBML/
  CodecPrivate/CRC-32/block validation; rejects lacing/encryption/subtitles/
  multi-track/unknown codecs; `codec mkv --video-codec h264|hevc|av1|vp9`,
  `.mkv` outputs from codec h264/hevc/av1, frames/--audio/probe/convert/
  analyze, `.mkv` assets, `render .mkv --video-codec ... --audio-codec auto|
  aac|heaac|opus|flac`, capabilities/docs/tests; bounds 512 MiB/4M elements/
  100k video frames/1M audio packets/8 GiB RGBA/64M samples; no lacing/
  subtitles/chapters/attachments/encryption/multi-video-audio tracks, no
  SeekHead/Cues/Tags, no AAC gapless trim), MPEG-TS, **FLV implemented** (branch
  CI 50667499338; pure-Rust deterministic H.264 Constrained Baseline + AAC-LC/
  HE-AAC v1 FLV v1 mux/demux, strict header/tag/PreviousTagSize/AVCC/ASC/
  AMF0 onMetaData validation, probe `flv`, CLI `codec h264 ... .flv`,
  `codec frames`/probe/convert/audio analyze, `.flv` timeline/scene assets,
  bounds 512 MiB input/256 MiB output/1M tags/100k video frames; no render
  output, no VP6/MP3/other codecs/subtitles/encryption, metadata deterministic
  write/read-skip, no gapless AAC trim), **ProRes MOV PCM16 audio
  implemented** (branch CI 50923278687; optional single QuickTime `soun`
  track with `sowt` v0 <=65535 Hz or `lpcm` v2 LE <=192000 Hz, 1-8ch
  8-192 kHz interleaved PCM16, no edit lists, silent APIs byte-identical;
  `encode_prores_mov_with_audio`/`decode_prores_mov_with_audio`, probe audio
  metadata, CLI/render `.mov --audio WAV` + split, `codec prores --audio`,
  `codec frames/convert/audio analyze`, timeline `.mov` audio; bounds
  100k frames/16,384 side/1 GiB movie/64M samples/256 MiB PCM; no compressed
  audio/multi-track/edit lists), raw H.264 Annex-B
  I/O, MPEG-2 / MPEG-4 Part 2 (DivX/Xvid) / VC-1, multi-track/
  fragmented MP4, and HEVC/AV1/VP9 profile depths beyond 8-bit 4:2:0 where
  feasible.
- Audio containers/codecs: **AIFF/AIFC PCM implemented** (M35; 8/16/24/32-bit,
  1-8ch 8-192 kHz, NONE/sowt; no fl32/fl64); **CAF lpcm implemented**
  (integer 8/16/24/32 LE/BE + IEEE float32/64, branch CI 50445818264);
  **WAV IEEE float32/64, WAVE_FORMAT_EXTENSIBLE and RF64/ds64 implemented**;
  **Ogg FLAC implemented** (branch CI 50561199493; pure-Rust mapping v1.0
  mux/demux using existing FLAC/Ogg machinery, no new deps; 8/16/24/32-bit
  1-8ch 8-192 kHz extended, deterministic serial/granule/CRC, probe
  `ogg`/`audio_codec: flac`, CLI `codec ogg --codec flac`, `.ogg`/`.oga`
  decode/convert/assets, bounded tests; no cover-art/application semantics),
  **FLAC-in-MP4/M4A implemented** (branch CI 50586598327; deterministic ISO
  BMFF mux/demux `fLaC` sample entry + `dfLa` STREAMINFO, PCM16/extended
  8-32-bit 1-8ch 8-192kHz, probe MediaInfo `audio_codec: flac` +
  `audio_bits_per_sample`, `codec convert --codec flac` `.m4a`/`.mp4`,
  `codec flac` WAV<->`.flac`/`.m4a`/`.mp4`, timeline/asset `.m4a` audio,
  bounded tests; audio-only mux, external fLaC track decode, no edit lists/
  cover-art semantics), **ALAC in MP4/M4A implemented** (branch CI
  51795046298; pure-Rust deterministic bounded ALAC decoder/encoder for
  mono/stereo 16/24-bit 8-192 kHz with canonical 24-byte/36-byte
  ALACSpecificConfig validation, SCE/CPE elements, orders 0..=31 predictors,
  Rice/escape residuals, zero runs, stereo decorrelation, 16/24-bit extra
  bits and END tag; deterministic ISO BMFF audio-only `.m4a`/`.mp4` mux/demux
  with `alac` sample entry + magic cookie, one frame per sample, sample
  tables, encrypted/unsupported markers rejected; probe `audio_codec: alac`,
  `codec convert --codec alac`, `codec alac` WAV<->M4A/MP4, timeline/asset
  audio; bounds 256 MiB coded/PCM and 32M samples), **Opus in
  MP4/M4A implemented** (branch CI 52466072857; deterministic pure-Rust
  audio-only ISO BMFF mux/demux `Opus` sample entry + exactly one version-0
  `dOps`, 48 kHz PCM16 1-8 channels mapping family 0/1, 20 ms CELT packets,
  pre-skip 120 with trimmed final `stts` sample, strict sample-entry/dOps/
  timescale/duration/sample-table validation, encryption/fragmented MP4
  rejected; probe `audio_codec: opus`, `codec convert --codec opus`
  `.m4a`/`.mp4` labels `opus-m4a`/`opus-mp4`, capabilities, timeline/asset
  `.m4a` audio and decode routing; bounds 256 MiB/64M PCM samples/1M MP4
  samples; audio-only, no video+Opus MP4/edit lists/multi-track),
  **raw AC-3 / E-AC-3 decode-only implemented** (branch CI 52659341865;
  `filmcraft-ac3 =0.9.0`, strict raw `0x0B77` AC-3 bsid 8..=10 / E-AC-3
  bsid 11..=16 frame validation, deterministic PCM16 1..=6 channels mono-5.1
  no downmix, AC-3 8-48 kHz / E-AC-3 16-48 kHz with 1/2/3/6 blocks, E-AC-3
  primary substream 0 only (7.1 decodes as 5.1 core), typed errors for
  unsupported/malformed/truncated/format-change/trailing data; bounds
  256 MiB coded/64M PCM samples/1M frames; probe `ac3`/`eac3`, CLI probe/
  convert/frames/audio analyze/master/effect/capabilities, decode-only
  `.ac3`/`.ec3` targets rejected, editor/engine `audio_ac3`/`audio_eac3`
  assets, offline fixtures/tests/docs/skills/notice; no encoder/CRC/
  dialnorm/dynamic-range/transient pre-noise),
  **raw WavPack decode-only implemented** (branch CI 52843068307;
  `wavicle =0.1.0` decode-only, raw lossless `wvpk` v5 `0x402..=0x410`
  mono/stereo incl. false/joint stereo, 16/24/32-bit integer and 32-bit
  float with `ID_SAMPLE_RATE`, deterministic PCM16 conversion, bounds
  256 MiB/64M PCM samples/1M blocks, typed unsupported for hybrid/lossy/
  DSD/correction/>2ch/pre-4.0/8-bit, typed decode for malformed/truncated/
  trailing/format-change/CRC/magnitude/sample-count errors; probe
  `wavpack`, CLI probe/convert/frames/audio analyze/master/effect/
  capabilities, decode-only `.wv` target rejection, editor/engine
  `audio_wavpack` assets, offline fixtures/tests/docs/skills/notice), DTS,
  Speex, FLAC in additional containers, Vorbis >2-channel encode,
  HE-AAC v2/PS.
- **Newly identified missing image codecs (codec search 2026-12-20):** **QOI
  implemented** (branch CI 50698162016; `decode_qoi`/`encode_qoi`, strict
  `qoif` header/all opcodes/end marker, deterministic lossless RGBA8,
  channels 3/4, colorspace metadata, probe `qoi`, CLI convert/frames/
  capabilities, `.qoi` assets; bounds 256 MiB/16,384 side/64 Mi px), **Netpbm
  PPM/PGM/PBM/PAM implemented** (same branch CI; P1-P7 decode ASCII/binary
  MAXVAL 1..=255 scaled, PAM tuple types, P6 RGB8 encode drops alpha, probe
  `netpbm`, CLI convert/frames/capabilities, `.pnm/.ppm/.pgm/.pbm/.pam`
  assets; MAXVAL >255 typed unsupported, strict header/raster bounds), **PSD
  composite implemented** (branch CI 50709568419; PSD v1 8/16-bit RGB/Gray/
  CMYK flattened composite decode Raw/PackBits RLE with strict row/table/
  trailing validation, deterministic RGB8/RGBA8 Raw encode, probe
  `psd`/image_color_mode/image_compression, CLI convert/probe/frames/
  capabilities, `.psd` assets; PSB/layers/ZIP compression/bitmap/indexed/
  Lab/duotone/multichannel unsupported, bounds 256 MiB/16,384 side/64 Mi px),
  AVIF/HEIF sequences and 10-bit/HDR
  variants, **DDS BC4 + KTX2 compressed BC1/BC3/BC4/BC5 decode implemented**
  (branch CI 51484550755; DDS legacy `ATI1`/`BC4U` + DX10 BC4_UNORM 8-byte
  blocks -> `[r,0,0,255]`, signed BC4S/BC4_SNORM/BC5_SNORM typed unsupported;
  KTX2 BC1_RGB/BC1_RGBA/BC3/BC4/BC5 UNORM/SRGB 2D single-face level-0 with
  spec DFD models, 4x4x1 blocks, bytesPlane/typeSize/alignment/exact block
  byte count/trailing validation, partial-block cropping, shared DDS block
  decoder, SRGB raw bytes/straight alpha, probe video_pixel_format+
  image_compression; encoder stays uncompressed RGBA8; BC6H/BC7/ASTC/
  signed/SNORM/Basis/Zstd/ZLIB/other supercompression/cubemaps/arrays/3D/
  premultiplied/mipmaps remain unsupported), **BC6H/BC7 decode implemented**
  (branch CI 51834814161; pure-Rust no-deps 16-byte block decoders, BC7 modes
  0-7 with P-bits/rotation/index selection/1-3 subsets/anchor fixup/straight
  alpha and reserved transparent-black block, BC6H all 14 endpoint modes
  UF16/SF16 with 32 partitions/3-4-bit indices/reserved opaque black and
  clipped linear-to-sRGB RGBA8; DDS DX10 95/96/98/99 and KTX2 vkFormat
  143-146 with validated BC6H/BC7 DFD models, alignment, partial-block crop
  and SRGB; probe labels/image_compression; encoder stays uncompressed RGBA8;
  BC6H/BC7 encode, ASTC/Basis/Zstd/ZLIB/other supercompression/cubemaps/
  arrays/3D/premultiplied/mipmaps remain unsupported), **KTX2 ETC2 decode
  implemented** (branch CI 52522535587; pure-Rust no-deps decode-only ETC2
  vkFormat 147/148 ETC2_R8G8B8_UNORM/SRGB (8-byte ETC1/ETC2 RGB blocks, alpha
  255) and 151/152 ETC2_R8G8B8A8_UNORM/SRGB (8-byte EAC alpha + 8-byte ETC2
  RGB, straight alpha); ETC1 individual/differential, ETC2 T/H/Planar and EAC
  alpha including multiplier 0/clamping; strict KHR_DF_MODEL_ETC2 DFD model/
  sample descriptors 4x4x1 bytesPlane0 8/16/SRGB/LINEAR alpha validation,
  exact block sizes/alignment/bounds/overlap/partial-block crop/trailing-mip
  validation; probe `video_pixel_format` + `image_compression: etc2|etc2a`,
  bits-per-pixel 4/8, CLI convert/frames; encoder stays uncompressed RGBA8;
  149/150 punchthrough, 153-156 EAC R/R11, ASTC/Basis/Zstd/ZLIB/cubemaps/
  arrays/3D/premultiplied/other supercompression remain unsupported), - **JPEG XL decode-only v1 (implemented, branch CI 52613910045):** pure-Rust `jxl-oxide =0.12.6` (`default-features = false`, no rayon/threads/CMS/C/FFI; MIT OR Apache-2.0 notice bundled) decodes raw JPEG XL codestreams (`ff 0a`) and JXL box containers to straight-alpha RGBA8: frame 0/first displayed frame only (later frames/timing ignored; probe `frame_count` 1 for stills, none for animated, `has_video` true, `video_codec` `jxl`), color requested as sRGB with orientation applied, grayscale/RGB expanded opaque, first alpha extra channel kept straight (associated alpha un-premultiplied), extra channels after first alpha (including spot colors) ignored, CMYK/Black extra channel, CMS/ICC/unsupported colour encodings and allocation limits typed `unsupported`; malformed/truncated/bad-box/missing-frame input typed `decode`. Limits: side <=16,384 px, <=64 Mi pixels, I/O <=256 MiB, working allocations <=512 MiB (`AllocTracker`). CLI probe/convert/frames/capabilities, decode-only `.jxl` target rejection, `codec frames --audio` rejection, editor/engine `.jxl` assets (`image_jxl`), offline raw/box/grayscale/straight+associated-alpha fixtures, codec/CLI tests, docs/README/skills/third-party notice updated; Linux+Windows targeted CI green; `Cargo.lock` updated. - **JPEG 2000 decode and lossless encode v1 (implemented, branch CI 52877338131):** pure-Rust `oxideav-jpeg2000 =0.0.22` (`default-features = false`, MIT notice bundled) decodes raw Annex-A J2K (`FF 4F FF 51` SOC+SIZ) and JP2/JPH files (12-byte signature box) to straight-alpha RGBA8 frame 0: reversible 5-3 and irreversible 9-7, 1-16-bit scaling, Gray/RGB/YCbCr/RGBA/palette, JP2 straight opacity alpha and un-premultiplied premultiplied alpha, strict/malformed/truncated/SIZ-mismatch/trailing typed decode, limits (16,384 side, 64M pixels, 512 MiB working set, 256 MiB I/O) and unsupported features typed unsupported; deterministic lossless RGBA8 encode writes JP2 (sRGB `colr`, opacity `cdef` for four channels) or raw J2K for `.j2k`/`.j2c` targets, `.jph` decode-only target rejected; probe `jpeg2000` metadata (`image_bits_per_channel`/`image_color_type`/`image_channels`/`image_colorspace`), CLI probe/convert/frames/capabilities, editor/engine `.jp2/.j2k/.j2c/.jph` assets (`image_jpeg2000`), offline Pillow/libopenjp2 fixtures with SHA-256 provenance, docs/README/skills/third-party notice updated, tests and Linux+Windows targeted CI green, `Cargo.lock` updated.
  remaining DDS/KTX2 compressed formats (Basis/Zstd),
  newly identified missing classic raster codecs (codec search 2026-12-23):
  **PCX implemented** (branch CI 51456305261; pure-Rust no deps, header
  versions 0/2/3/4/5, encoding 0 raw/1 strict per-plane-row byte-run RLE,
  1/2/4-bit 1-4 plane indexed with header palette, 8-bit 1-plane 256-color
  trailing 0x0C+768 VGA palette, 8-bit 3-plane RGB, 8-bit 4-plane straight
  RGBA; strict header/RLE/palette/padding/trailing validation typed Decode/
  Unsupported; deterministic PCX v5 24-bit RGB encoder drops alpha opaque,
  even-rounded bytes_per_line padding, RLE escaping; bounds 16,384 side/64M
  pixels/256 MiB I/O; probe pcx dimensions/bits/channels/color_type/
  compression; CLI convert/probe/frames/capabilities, `.pcx` engine asset kind
  `image_pcx`, docs/skills/tests; unsupported 8-bit 2-plane/low-bit
  bpp*planes>4/bpp>8/planes>4 typed unsupported, no alpha-preserving encode),
  **Sun Raster implemented** (branch CI 51464040170; `.ras`/`.sun`, pure-Rust
  no deps, big-endian header magic 0x59a66a95, spec types RT_OLD/RT_STANDARD
  raw BGR + RT_BYTE_ENCODED RLE + RT_FORMAT_RGB raw RGB, maptype 0/none and
  equal-RGB map planes for depth 1 2-entry/6-byte and depth 8 1..=256, depths
  1 MSB bit-packed/8 grayscale-indexed/24 BGR-RGB/32 pad+BGR-RGB opaque, strict
  row padding/RLE 0x80 literal/count+1 runs/truncation/overrun/trailing/length
  validation typed Decode/Unsupported; deterministic RT_STANDARD 24-bit BGR raw
  encoder drops alpha opaque with exact length/odd padding; bounds 16,384 side/
  64M pixels/256 MiB I/O; probe `sunraster` dims/bits/channels/color_type/
  compression/video_bits_per_pixel; CLI convert/probe/frames/capabilities,
  `.ras`/`.sun` engine asset kind `image_sunraster`, docs/skills/tests; limits
  no 4-bit/multi-image/RLE-indexed-32-bit encode, maptype 2/truecolor maps
  unsupported, 32-bit pad not alpha), **SGI RGB implemented** (branch CI
  51474856492; `.sgi`/`.rgb`/`.bw`/`.rgba`, pure-Rust no deps, 512-byte BE
  header magic 0x01DA, storage 0 verbatim planar + storage 1 RLE with
  ysize*zsize STARTTAB/LENGTHTAB absolute offsets, bpc 1 only, dimension
  1/2/3 valid for zsize 1..=4, colormap 0 only, bottom-to-top rows no padding,
  channels 1 opaque grayscale/2 grayscale+alpha/3 opaque RGB/4 straight RGBA;
  strict verbatim exact size and RLE offset/table/packet 0-terminator
  literal/run exact-width validation no overrun/trailing; bounds 16,384 side/
  64M pixels/256 MiB; deterministic verbatim 24-bit RGB planar bottom-to-top
  encoder drops alpha opaque; probe `sgi` dims/bits/channels/color_type/
  compression; CLI convert/probe/frames/capabilities, `.sgi`/`.rgb`/`.bw`/
  `.rgba` engine asset kind `image_sgi`, docs/skills/tests; limits no 16-bit/
  colormap/grayscale-alpha-RLE encode/animation),
  **XWD implemented** (branch CI 51569552123; `.xwd`, pure-Rust no deps,
  strict 100-byte v7 header with endianness from offset-28 byte_order
  LSBFirst/MSBFirst, header_size>=100 window name ignored, exact color table
  + data length no truncation/overrun/trailing, bounds 16,384 side/64M pixels/
  256 MiB I/O/256 colors; decodes ZPixmap 1/8/16/24/32-bit TrueColor
  contiguous non-overlapping masks scaled to 8-bit, indexed PseudoColor/
  StaticColor 1/8-bit with strict 12-byte XWDColor tables unique in-range
  pixels flags 0x07 pad 0, StaticGray/GrayScale 1/8/16-bit ramps, XYBitmap
  1-bit single plane and XYPixmap MSB-first 1-bit planes for truecolor/indexed/
  grayscale; bitmap_unit/pad 8/16/32, bit order 0/1, bytes_per_line padding,
  xoffset<=window_width, bits_per_rgb 1..=16; RGBA8 opaque alpha 255;
  deterministic LE v7 ZPixmap TrueColor 32bpp depth24 encoder masks
  00FF0000/0000FF00/000000FF bits_per_rgb 8 unit/pad 32 bytes_per_line=w*4
  window name NinoCut, alpha dropped opaque; probe `xwd` dims/bits/channels/
  color_type/compression/video_bits_per_pixel; CLI convert/probe/frames/
  capabilities, `.xwd` engine asset `image_xwd`, docs/skills/tests; limits:
  DirectColor/unknown visual/unsupported bpp/indexed>8-bit/TrueColor color
  tables/>8-bit grayscale tables typed unsupported, encode only 32bpp
  truecolor no alpha/animation/multi-image, XYPixmap >8-bit truecolor/
  grayscale only), **DPX implemented** (branch CI 51660867715; `.dpx`,
  pure-Rust no deps, BE SDPX/LE XPDS, strict 768-byte file + 640-byte image
  headers V1.0/V2.0, header/offset/encryption(0 or FFFFFFFF) validation, single
  element orientation 0, descriptors Luma 6 opaque gray/RGB 50 opaque/RGBA 51
  straight alpha/ABGR 52; bit sizes 8/10/16 with 8/16 packing 0 contiguous
  header-endian samples, 10-bit packing 0 packed LSB-first word-aligned rows,
  packing 1 filled Method A, packing 2 filled Method B; round-to-nearest
  10/16->8 scaling; encoding 0 raw only, element data_offset 0/FFFFFFFF/equal
  file offset, EOL/EIA padding exact span validated; truncation/trailing/offset
  mismatch typed decode; multi-element/nonzero orientation/RLE/unsupported
  descriptors/bpp/packing/encryption/limits typed unsupported; deterministic
  BE SDPX V2.0 2048-byte prefix 10-bit RGB filled Method A raw encoder with
  generic 1664/industry 384/user 0, ditto 1, encryption FFFFFFFF, zeroed
  text/reserved/orientation/industry headers, words (R<<22)|(G<<12)|(B<<2)
  big-endian, alpha dropped opaque; bounds 16,384 side/64M pixels/256 MiB;
  probe `dpx` dims/bits/channels/color_type/compression; CLI convert/probe/
  frames/capabilities, `.dpx` engine asset `image_dpx`, docs/skills/tests;
  limits no Cineon/log conversion/multi-element/subimages/RLE/YCbCr/planar/
  alpha encode/animation), **Cineon implemented** (branch CI 51677602850;
  `.cin`, pure-Rust no deps, strict big-endian 1024-byte header magic
  0x802A5FD7, generic>=1024 + industry/user/header-end/image-offset bounds,
  safe ignore metadata/channel descriptors/transfer hints/chromaticity/gamma;
  orientation 0, exactly 3 RGB channels all 10-bit matching dims, interleave 0,
  packing 5 32-bit left-justified, unsigned, positive sense, single still;
  others typed unsupported; 10-bit layout 3 BE samples per 32-bit word R bits
  31..22/G 21..12/B 11..2 bits1..0 ignored, row width*4 bytes, EOL/EIA padding
  @684/@688 exact span validated (FFFFFFFF=0); strict no truncation/trailing/
  overrun typed decode; scaling (v*255+511)/1023 opaque RGBA8 no log-to-linear
  transfer conversion; deterministic BE V4.5 offset 2048 10-bit encoder
  generic 1024/industry 1024/user 0 zeroed metadata descriptors 1/2/3
  reference 1023/2.048 interleave0/packing5/sign0/sense0 words
  (R<<22)|(G<<12)|(B<<2) from (v*1023+127)/255 alpha dropped opaque;
  bounds 16,384 side/64M/256 MiB; probe `cineon` dims/bits/channels/
  color_type/compression; CLI convert/probe/frames/capabilities, `.cin` asset
  `image_cineon`, docs/skills/tests; limits no alpha encode/other depths/
  channels/packing/interleave/sign/sense/multi-image/animation/log
  conversion), and PCX-adjacent legacy image formats (PICT implemented below);
  **WMF/EMF raster subset implemented** (branch CI 51848276189; pure-Rust
  no-deps strict little-endian EMF (`0x464D4520`, 88/100/108+ header, aligned
  records, exact EMR_EOF) and WMF (optional validated placeable header,
  standard header type 1/2 `0x0300`, word records, exact META_EOF) decode to
  opaque white RGBA8 via bounded raster records (EMF BITBLT/STRETCHBLT/
  SETDIBITSTODEVICE/STRETCHDIBITS/ALPHABLEND; WMF DIBBITBLT/DIBSTRETCHBLT/
  SETDIBTODEV/STRETCHDIB, SRCCOPY/DIB_RGB_COLORS) with 1/4/8/16/24/32-bit
  BI_RGB/BI_BITFIELDS DIBs, nearest-neighbor scale/mirror/clip; deterministic
  Extension2+STRETCHDIBITS+EOF / placeable+standard+STRETCHDIB+EOF encoders
  dropping alpha; other records/ROPs/transforms/blends/compressed DIBs typed
  unsupported, malformed typed decode; bounds 16,384 side/64 Mi px/256 MiB;
  probe `emf`/`wmf` bits 8/channels 4/rgba/metafile/video_bits_per_pixel 32
  (unsupported WMF probe falls back to format wmf without info); CLI
  convert/probe/frames/capabilities, `.emf`/`.wmf` assets `image_emf`/
  `image_wmf`, docs/skills/tests; no vector/text playback)
  **CUR cursors and XBM/XPM implemented** (branch CI 50832345494; CUR ICO
  type 2 decode with validated in-bounds hotspots + deterministic single-entry
  PNG CUR encode + CLI --hotspot, XBM strict parser 1=opaque black/0=transparent
  + alpha>=128 encode, XPM3 color/keys/None palette <=65,536 lossless RGBA8
  encode/decode, probe labels/capabilities/engine assets, docs/tests).
- **Apple PICT image codec implemented** (branch CI 52427288880; `.pict`/`.pct`, pure-Rust no deps, 512-byte-padded / `PICT`-prefixed / trimmed records, big-endian big `picSize`/`picFrame`, v2 `0011 02FF 0C00` + 24-byte `HeaderOp` word-aligned and v1 `11 01` byte-aligned opcodes, NOP/Clip/Version/HeaderOp/Comments/EndOfPicture/BitsRect/Rgn/PackBitsRect/Rgn/DirectBitsRect/Rgn, white opaque RGBA8 canvas with picFrame clipping/src crop/dst nearest placement and region masks, 1-bit BitMap, indexed 1/2/4/8-bit PixMaps with RGB16 ColorTables, DirectBits 16/24/32-bit packTypes 0-4 including planar PackBits, strict rowBytes/RLE/region/truncation/trailing validation, unsupported JPEG/QuickTime/text/vector/pattern typed unsupported; deterministic 512-byte-padded v2 `DirectBitsRect` 32-bit packType 4 planar PackBits RGB encoder width<=4095 dropping alpha; bounds 16,384 side/64M px/256 MiB; probe `pict` dims/bits/channels/color_type/compression; CLI convert/probe/frames/capabilities, `.pict`/`.pct` engine asset `image_pict`, docs/skills/tests; limits as documented)
- Image/HDR codecs for compositing: **OpenEXR and TIFF implemented**
  (pure-Rust `tiff` 0.11.3 MIT first-page 8-bit/RGB/RGBA + uncompressed
  encode; `exr` 1.74.3 BSD-3 single-part scanline/tiled half/float to linear
  f32 `HdrFrame`/RGBA8 + uncompressed f32 encode; notices in
  `docs/third-party/`; branch CI 50444548691), **BMP implemented**
  (uncompressed 8/16/24/32-bit decode, 32-bit BGRA encode, still asset),
  **TGA and ICO implemented** (TGA color-mapped/true-color/grayscale + RLE raw
  decode, uncompressed/RLE encode; ICO multi-entry PNG/DIB decode, PNG ICO
  encode; still assets), **Radiance HDR (`.hdr`/`.pic` RGBE/XYZE + RLE) and
  ICNS implemented** (PNG/legacy entries, deterministic selection, PNG ICNS
  encode 16..1024; branch CI 50460441939), **AVIF still images implemented**
  (branch CI 50500625038; 8-bit 4:2:0 + I400 alpha, BT.709/601, rav1e still
  encode, no new deps; `avis`/10-bit remain), **HEIF/HEIC still images
  implemented** (branch CI 50686894263; bounded HEIC/HEIF ISO BMFF primary
  hvc1/hev1 + hvcC + ispe/pixi/colr decode via existing HEVC decoder, 8-bit
  4:2:0 Main BT.709/601 limited/full, deterministic opaque HEVC encode with
  hvcC/ispe/pixi/colr quality 1..=100, probe heif, CLI convert/probe/frames/
  capabilities, engine image_heic/image_heif assets; alpha auxiliary encode/
  decode, sequences/avis, grid/derived, 10-bit/HDR/multilayer/ICC unsupported,
  256 MiB/16,384 side/64 Mi px bounds, tests/docs), **16-bit/HDR PNG
  implemented** (branch CI 50625386499; `decode_png16`/`encode_png16`,
  `decode_png_hdr`/`encode_png_hdr` linear sRGB EOTF/OETF + clip/no
  tone-map, 16-bit gray/GA/RGB/RGBA non-interlaced+Adam7, probe
  `image_bits_per_channel`/`image_color_type`, `codec convert --bit-depth
  8|16`, `codec frames`, engine PNG assets normalized, sRGB-encoded policy,
  bounds/tests/docs; sub-8-bit/16-bit APNG/indexed unsupported), **DDS
  implemented** (branch CI 50630590818; `decode_dds`/`encode_dds` legacy
  uncompressed bitmask formats, DXT1/BC1, DXT3/BC2, DXT5/BC3, ATI2/BC5U and
  basic DX10 formats top-level mip, deterministic A8R8G8B8 BGRA encode,
  probe `dds` with `video_bits_per_pixel`/`video_pixel_format`, CLI
  convert/probe/frames/capabilities, engine `.dds` still assets; cubemaps/
  volumes/arrays/BC encode unsupported, bounded tests/docs), **KTX2
  implemented** (branch CI 50642913274; uncompressed KTX 2.0 2D single-face
  vkFormat R8/R8G8/RGB/RGBA/BGRA UNORM/SRGB level 0, strict DFD/KVD/level-index
  validation, deterministic RGBA8 UNORM encode; probe `ktx2` with
  `image_vk_format`/`image_type_size`/`image_mip_levels`/
  `video_bits_per_pixel`, CLI convert/probe/frames/capabilities, engine
  `.ktx2` still assets; BasisLZ/Zstd/ZLIB/vendor supercompression, arrays/
  cubemaps/3D/1D/premultiplied unsupported, bounded tests/docs), **HEIF/HEIC
  implemented** (branch CI 50686894263), JPEG HDR or 16-bit variants.
- **DNxHD/DNxHR in QuickTime MOV v1 (implemented, branch CI 52899425589):** pure-Rust `filmcraft-dnx =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled) decodes/encodes `AVdn`/`AVdh` `.mov`: probe `video_codec` `dnxhd` (CIDs 1235-1260)/`dnxhr` (1270-1274)/`dnx` with FPS/frame count/duration/audio metadata; deterministic single-thread decode of 8/10/12-bit 4:2:0/4:2:2/4:4:4/RGB, field-coded, alpha, BT.709/BT.2020 to round-to-nearest RGBA8; deterministic encode profiles `lb`/`sq`/`hq` 8-bit 4:2:2, `hqx` 10-bit 4:2:2, `444` 10-bit 4:4:4 RGB (default `hq`, even width required for 4:2:2, alpha dropped opaque), `AVdn` sample entry with `fiel`/`colr`, optional PCM16 MOV audio (`sowt`/`lpcm` v2, 1-8ch 8-192 kHz, no edit lists); limits 100,000 frames, 16,384 side, 1 GiB movie, 8 GiB decoded RGBA, 100,000 boxes, 1M entries with exact CBR sample-size validation and typed malformed/truncated/trailing errors; CLI `codec dnx`, probe/frames/convert/audio analyze/capabilities (`codec.dnx`, `dnx-mov`), `.mov` engine/CLI video assets (render `.mov` stays ProRes 422 HQ); docs/skills/readme/notice updated, codec+CLI tests and Linux+Windows targeted CI green, `Cargo.lock` updated.
- **MXF container v1 (VC-3/DNx + PCM16 audio) (implemented, branch CI 52945167217):** pure-Rust `filmcraft-mxf =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled) sniff/probe `.mxf` (media label `mxf`, width/height/FPS/frame count/duration/has_video/has_audio, `video_codec` `dnxhd`/`dnxhr`, audio `pcm` with AES3 bits=0 as 24-bit; dimensions validated across VC-3 frames); decode VC-3 frame/clip-wrapped OP1a and OP-Atom to straight RGBA8 presentation order + PCM Wave/AES3/ST331 via `read_pcm` to PCM16 mono–8ch synced to edit rate; strict KLV validation (truncated/overlap/trailing typed decode), typed errors for missing/repeated/dropped frames, invalid ranges/edit rates, dimension mismatch; unsupported picture/sound essence typed unsupported. Limits 16,384 side, 100,000 frames, 1 GiB input, 256 MiB/64M audio samples, 8ch 8–192 kHz, 1,024 tracks/1M audio chunks, 8 GiB decoded RGBA. Deterministic `MxfWriter` encode OP1a VC-3 + optional PCM16 (default) or picture-only OP-Atom; profiles `lb`/`sq`/`hq`/`hqx`/`444` → cids 1274/1273/1272/1271/1270; deterministic `PackageIds::from_seed` from content/parameters (no wall clock), deterministic timecode/metadata, OP1a audio padded/truncated to picture duration, OP-Atom+audio rejected; profile names incl. `dnxhr*`/`r444`/numeric CID. CLI `codec mxf` (`--fps`, `--profile`, `--audio`, `--op1a`/`--op-atom`, JSON payload profile/pattern/bytes), probe/frames/convert (MXF→WAV, `--audio` label `mxf`), audio analyze, capabilities (`mxf`, extension `mxf`, not a render output), `.mxf` editor/engine assets (`video_mxf`, video/audio routing, timeline test); runtime-generated deterministic MXF fixtures + in-memory mutations documented; docs/README/skills/notice updated, codec+CLI tests and Linux+Windows targeted CI green, `Cargo.lock` updated.
- **APV raw bitstream v1 (RFC 9924) (implemented, branch CI 52996034640):** pure-Rust `filmcraft-apv =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled) detects and decodes/encodes raw `.apv` (`aPv1` AU signature, 32-bit `au_size`-prefixed raw bitstream semantics per RFC 9924 Appendix A); probe label `apv`, width/height/frame count, `video_codec` `apv`, no frame rate metadata (timeline/reference playback falls back to render fps; raw APV carries no rate), malformed/truncated/unsupported magic files classify as `apv` with `info: null` and deeper commands return typed errors. Decode profiles `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10` to straight RGBA8 presentation order, deterministic single-thread; non-alpha profiles opaque ignoring input alpha; monochrome `400-10` limited-range Y' 16..235 expanded to 0..255 (`((298*(y-16)+128)>>8)`); alpha PBUs must match primary dimensions; odd-width 4:2:2 typed unsupported (CLI `not_implemented`); metadata parse errors ignored; bounded validation of profile/dimensions/pixel budget/PBU count/malformed/truncated/trailing data. Encode via `encode_raw_au` with profiles incl. aliases (`APV <name>`, `p<name>`, `<chroma>-<depth>`, numeric `profile_idc`), offsets QP range `0..=51` (10-bit `0..=63`, 12-bit `0..=75`), unknown profile/out-of-range QP typed invalid_argument. Limits 1 GiB input, 16,384 side, 64M px/frame, 100,000 frames, 8 GiB RGBA, 4,096 AUs/PBUs per AU. CLI `codec apv <frames-dir> <out.apv>` (`--profile` default `422-10`, optional `--qp`; `.apv` extension required, `--fps` and audio flags rejected with invalid_argument), `codec probe`/`frames`/`convert` (video-only rejection with audio), `audio analyze` rejection, capabilities (`codec.apv`, `apv` format entry, not a render output), `.apv` editor/engine assets (`video_apv`, timeline/reference decode without ffmpeg); runtime-generated deterministic fixtures + in-memory mutations documented; docs/README/skills/notice updated, codec+CLI tests and Linux+Windows targeted CI green, `Cargo.lock` updated.
- **Raw MPEG-2/MPEG-1 video elementary stream decode v1 (implemented, branch CI 53047313267):** pure-Rust `filmcraft-mpeg2v =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled, deterministic single-threaded) content-based start-code detection validates a sequence header and classifies MPEG-2 iff a sequence extension follows (trailing sequence extension classifies MPEG-2, else MPEG-1; not extension-based; no H.264/HEVC Annex-B, MPEG-TS, garbage or truncated-header false positives). Probe outputs `container_format`/`format` `mpeg2video` or `mpeg1video` with matching `video_codec`, width/height, reduced rational frame rate incl. frame-rate extension, frame_count coded access units, duration_ms, has_video true, has_audio false, audio_codec null. Decode outputs all pictures in display order as deterministic straight opaque RGBA8: 4:2:0 and 4:2:2 chroma (4:4:4 typed `Unsupported` mentioning `4:4:4`), progressive/interlaced frame pictures and opposite-parity field-picture weaving (top even lines, bottom odd), B-frame display reordering, repeat_first_field metadata without frame duplication, quantiser matrices, rational frame rates, odd-dimension coded-size cropping, nearest-neighbour chroma upsampling, limited-range integer conversion (MPEG-1 always BT.601; MPEG-2 matrix_coefficients 1→BT.709, 5/6→BT.601, otherwise BT.709 at >=720 lines and BT.601 below). Limits: 1 GiB input, 16,384 side (decoder max 16,383), 64M pixels/frame, 100,000 frames, 8 GiB decoded RGBA; malformed/truncated/zero-dimension/corrupt-slice/invalid-start-code inputs return typed `Decode` (CLI invalid_argument where applicable), 4:4:4 and limit overruns return typed `Unsupported` (CLI not_implemented where applicable), no panics on truncation/mutation. CLI `codec probe` supports both, `codec frames` writes deterministic PNGs in display order and rejects `--audio` (`codec frames: MPEG video has no audio stream; omit --audio`), `codec convert` preserves image/audio behavior and rejects MPEG as video-only (`codec convert input <path> is an MPEG video file (video-only, no audio track)`), `audio analyze` rejects (`MPEG video input is video-only and has no audio stream`), no encode command is registered; capabilities add `mpeg2-video` (`m2v`/`mpv`) and `mpeg1-video` (`m1v`/`mpv`) with `encode: false`, `decode: true`, `decode_only: true`, limits and notes (not a render output extension). Editor/engine assets: `.m2v`/`.mpv` → `video_mpeg2`, `.m1v` → `video_mpeg1`, timeline/reference decode without FFmpeg using fps fallback. No committed static binary fixtures: valid streams synthesized deterministically at test runtime, invalid via in-memory truncation/mutation, fixtures README updated; docs/README/skills/notice updated, codec+CLI tests and Linux+Windows targeted CI green, `Cargo.lock` updated.
- **Codec search 2026-12-30 (DNxHD/DNxHR, MXF, APV, and MPEG-2/MPEG-1 video implemented above; remaining not yet implemented):** missing video/container/audio/image codecs found on crates.io with permissive licenses and Rust 1.95-compatible pure-Rust crates: **MPEG-4 Part 2** (`oxideav-mpeg4video 0.1.13`), **H.263** (`oxideav-h263 0.0.13`), **DTS** (`oxideav-dts 0.0.5`/`0.0.2`), **Speex** (`oxideav-speex 0.0.14`/`0.0.10`, `soundkit-speex 0.14.0`), **MP2/MP1** (`oxideav-mp2 0.0.13`, `oxideav-mp1 0.0.9`), **WMA** (`oxideav-wma 0.0.7`), **APE** (`oxideav-ape 0.0.7`), **TTA** (`oxideav-tta 0.0.6`), **Shorten** (`oxideav-shorten 0.0.6`), **HEIF/AVIF sequences** (`oxideav-heif 0.0.18`, `oxideav-avif 0.0.22`), **DNG** (`filmcraft-dng 0.9.0`), **JBIG2** (`jbig2-decoder 0.3.4`), **DSF** (`dsf 0.2.2`), **Musepack** (`musepack-rs 0.2.0`), **TrueHD** (`truehdd 0.8.0`), plus further `oxideav-*` image/video/audio candidates (Farbfeld, WBMP, VC-2, FFV1, UtVideo, HuffYUV, Lagarith, MagicYUV, Cinepak, Indeo, VP6, Dirac, EVC, JPEG XS, H.266, AC-4, GSM, G.711, G.722, G.723.1, G.728, G.729, ADPCM, aptX). Excluded for GPL/AGPL licenses: `djvu 0.1.0` (GPL-3.0), `qoa 1.0.1` (AGPL-3.0).
- Existing documented codec limits remain (HEVC Main 8-bit, AV1/VP8 8-bit
  4:2:0, alpha rules, hardware-only Windows MF H.264/HEVC; AV1/VP9/audio
  hardware not wired).

**M34 implementation status (mandatory v1.8.0 scope, implemented 2026-12-19):**
- Adjustment layers implemented (branch CI 50498014662; `Node.adjustment`
  childless group scope wrapping, CLI/schemas/ADR 0040).
- Track mattes implemented (branch CI 50499197687; alpha/luma/inverted,
  CPU+GPU WGSL matte pipeline, CLI/schemas/ADR 0042).
- Precompositions implemented (branch CI 50503974407; scene `precomps`
  definitions/instances, rational time offset/scale and time remap, isolation
  groups, scoped layer/plugin IDs, CLI `precomp`/`node --kind precomp`,
  schemas, ADR 0041).
- Integrated M34 branch CI 50507913992 Linux+Windows green; shipped in v1.8.0.
- Remaining M34 follow-up increments (post-1.8.0): expression/controller rigs,
  per-layer 2D motion blur/shutter and temporal supersampling, layer styles,
  pre/post-effect layer separation, 3D camera/light layer parity, and
  animated precomp definition editing (definition nodes are replaced via
  `precomp update --definition`).
- **Issue #21 feature follow-ups (post-1.8.0):** **`font_style:
  normal|italic|oblique` text style + system italic/oblique face resolution
  implemented** (branch CI 50573493949/50575341916; optional TextStyle field,
  CLI `--font-style`, Italic/Oblique family-suffix aliases, FontBook faces +
  `font list` metadata, closest-face selection with cosmic-text synthetic
  14-degree fake italic when no slanted face, HTML font-style mapping,
  schemas/tests/docs); **rotation-aware image/video fit clipping
  implemented** (branch CI 50880193676; exact node-local SDF clip CPU/GPU,
  no clip_approximated for rotated image/video; clip_approximated remains only
  for rotated precomp isolation clips); remaining source-vs-render audio
  clipping warning distinction; **native
  `image` `corner_radii` clipping implemented** (branch CI 50572805123;
  additive Image field, CLI flags, CPU+GPU rounded-rect SDF clipping,
  rotated fill/cover/contain/none, HTML border-radius, schemas/tests/docs;
  hard analytic clip only, no border/feather/background, radii clamp to half
  shorter side, video nodes unchanged); remaining source-vs-render audio
  clipping warning distinction if needed. Bugs/docs
  from #21 (group masks, warning tables, HEVC probe) fixed in v1.8.0 cycle.

**Suggested phases**
1. **Implemented (M35 phase 1 + part of phase 2):** HEVC-in-MP4/MOV
   (`hvc1`/`hvcC`, branch CI 50413941541), AIFF/AIFC PCM + BMP still images
   (branch CI 50420980687), raw H.264 Annex-B I/O + `.h264` assets (branch CI
   50424935184), TGA + ICO images (branch CI 50434285362), TIFF + OpenEXR HDR
   images (branch CI 50444548691), CAF PCM + extended WAV float/RF64/
   extensible (branch CI 50445818264), Radiance HDR + ICNS images (branch CI
   50460441939), AVIF still images (branch CI 50500625038); probe/CLI/asset/
   render support and tests included.
2. AVIF/HEIF HDR and animation image support (**HEIF/HEIC still implemented**,
   branch CI 50686894263), **16-bit/HDR PNG implemented**
   (branch CI 50625386499), **DDS implemented** (branch CI 50630590818),
   JPEG 16-bit; **KTX2 implemented** (branch CI 50642913274);
   **Ogg FLAC container implemented** (branch CI 50561199493); **FLAC-in-MP4/
   M4A implemented** (branch CI 50586598327); **ALAC-in-MP4/M4A
   implemented** (branch CI 51795046298); **raw AC-3/E-AC-3 decode-only
   implemented** (branch CI 52659341865, `filmcraft-ac3 =0.9.0`); **raw
   WavPack decode-only implemented** (branch CI 52843068307, `wavicle =0.1.0`);
   **JPEG 2000 decode/lossless encode implemented** (branch CI 52877338131,
   `oxideav-jpeg2000 =0.0.22`); remaining DTS/Speex/FLAC-container/Vorbis >2ch/HE-AAC v2 audio containers
   (codec crates with license checks and CI-generated lockfiles).
3. **MPEG-TS implemented** (branch CI 50487473299; H.264/HEVC + AAC-LC/
   HE-AAC ADTS 188-byte TS mux/demux, probe label `mpegts`, CLI/`.ts` assets;
   `.m2ts` and PCM-in-TS remain unsupported); remaining: MPEG-4
   Part 2, H.263; **DNxHD/DNxHR in QuickTime MOV
   implemented** (branch CI 52899425589, `filmcraft-dnx =0.9.0`); **MXF
   container implemented** (branch CI 52945167217, `filmcraft-mxf =0.9.0`); **APV raw
   bitstream implemented** (branch CI 52996034640, `filmcraft-apv =0.9.0`); **raw MPEG-2/MPEG-1
   video decode implemented** (branch CI 53047313267, `filmcraft-mpeg2v =0.9.0`); **AV1 in WebM implemented** (branch CI 50599860147),
   **AV1 in MP4 implemented** (branch CI 50612174101), **full Matroska/MKV
   implemented** (branch CI 50670376560), **FLV implemented** (branch CI
   50667499338); remaining audio profiles and hardware
   expansions.
- Each phase keeps deterministic encode/decode bounds, typed errors, probe
  metadata, JSON CLI envelopes, docs/schemas/skills, and Windows+Linux CI.

### M36 - Lazy hourly marketplace index refresh with GitHub Actions schedule awareness (implemented)

When a user performs any marketplace-related operation (search/index resolve,
info, versions, install, update, official suite install/prompt, explicit
refresh as applicable), lazily check whether the local cached main index is
due for a freshness check and compare it with GitHub (existing contents sha
comparison; download only on change). If public GitHub Actions are readable,
read the latest Plugin Marketplace Index workflow run to infer the next
hourly cron index time and allow the next remote check only **30 minutes after
that next index time** (not every 3 seconds); persist local schedule state so
repeated operations within the buffer make no GitHub requests. If the Actions
API is unavailable or there is no network, keep using the local cache; only a
missing cache preserves the existing typed refresh error. Deterministic tests
cover changed/unchanged index, buffer suppression, post-buffer refresh, Actions
API failure, offline fallback, and no-cache errors.

Acceptance evidence: branch CI 50413667051 Linux+Windows green;
`crates/ninocut-plugins/src/marketplace/schedule.rs`,
`crates/ninocut-plugins/tests/marketplace_schedule.rs`, CLI marketplace tests;
schedule file `<cache>/schedule.json` (`ninocut.marketplace-schedule/v1`);
Actions endpoint `GET {api}/repos/{owner}/{repo}/actions/workflows/plugin-marketplace.yml/runs?per_page=1`.

### M37 - Agent-first project operations (implemented)

Collected feature ideas (2026-12-22), all implemented across branch CIs:

- **P0 Project Context Generator (implemented, branch CI 50945554384):**
  `ninocut project context [--node <id>] [--project <file>]` (`--json`
  schema `ninocut.project.context/v1`) summarizes project metadata/duration/
  state (scene hash, session seq/hash, checkpoints), scene nodes/precomp
  summaries with static bounds/visibility, assets (references/size/bounded
  SHA-256/image dimensions/animation metadata/missing refs), font status and
  text-node family availability, animation clips/channels/keyframe ranges/
  modifiers, timeline tracks/clips/markers/audio summary, installed/used
  plugins with status and static param validation, and static validation/
  preflight diagnostics. `--node` focuses a node plus related asset/precomp/
  animation/effects/fonts/HTML states/diagnostics; unknown node typed
  `not_found`. Read-only, deterministic, one JSON envelope; capabilities/help/
  docs/skills/tests updated. Limits: static preflight only (not render/
  inspect), video/audio assets not probed statically, asset hash skipped
  above 64 MiB, bounded lists with truncation flags, font availability is
  family-level not glyph coverage.
- **P0 Atomic Project Patches (implemented, branch CI 51086151369):**
  `ninocut project patch apply <FILE> [--dry-run] [--expected-revision REV]
  [--project FILE]` (`ninocut.patch/v1`, result `ninocut.patch.result/v1`,
  `schemas/patch.schema.json`) supports `node.update`, `node.create`,
  `node.delete`, `node.reparent` with strict unknown-field/schema/op errors
  and bounded 4 MiB/1000 operations. `node.update.set` covers name/visible/
  opacity/blend/transform/anchor/tags/track_matte/shape fill/stroke/size/
  corners/assets/fit/timing/volume/content/text fields/path/precomp fields
  (null clears optional fields); unsupported node features fail explicitly.
  Sequential in-memory validation includes per-op project validation, asset/
  reference checks, and deterministic conflict detection (overlapping
  node+field mutations, duplicate creates/ids, ops on deleted nodes, duplicate
  deletes, reparent cycles/duplicates) with typed `invalid_state` conflict
  context and operation indices. `--dry-run` validates and returns ordered
  changes/diff without writes/notifications; apply saves atomically with one
  watcher notification and best-effort original-byte rollback on notification
  failure. `--expected-revision` uses raw project.json SHA-256 (matching
  doctor `project_sha256`/`before.revision`) re-checked before atomic save;
  mismatch returns typed stale_revision context. Limits: no three-way merge,
  no OS file lock (small race window between final check and rename; retry on
  stale_revision), static structural validation only (not installed fonts/
  plugins/render-time media). Docs/skills/capabilities/schema/tests updated.
- **P0 Project Doctor (implemented, branch CI 50955535464):**
  `project doctor [--project FILE] [--apply-safe]` (`schema:
  ninocut.project.doctor/v1`, read-only unless `--apply-safe`) returns bounded
  deterministic `issues` (`code`, `severity`, `message`, `suggested_action`,
  `safe_fix`, stable node/asset/precomp/font/plugin/track/clip/path/session
  targets) and summary counts (`safe_fixes_available`/`safe_fixes_applied`),
  reusing shared static validate/context diagnostics plus scene/timeline/
  precomp/session/state checks. `--apply-safe` applies only two clearly safe,
  output-preserving repairs via atomic project save: canonical project JSON
  formatting when semantically identical, and normalization of safe relative
  asset paths (`./`, repeated `/`); idempotent with before/after validation and
  rollback on failure. Destructive/behavior-changing changes (deleting unused
  assets/precomps, installing fonts/plugins, editing content/visuals) are only
  suggestions and require explicit user action. Limits: static doctor only,
  not a render/inspect replacement (no render-time warnings/GPU fallback,
  visual overlap/text overflow, codec decode, full geometry/glyph/HTML compile
  diagnostics, WASM runtime behavior). Capabilities/help/docs/skills/tests
  updated.
- **P0 Semantic Node Tags (implemented, branch CI 51062578753):** additive
  `Node.tags: Vec<String>` default empty/omitted from JSON when empty (old
  scenes/hashes unchanged); canonical lowercase ASCII tags
  `[a-z0-9_-]+` segments separated by single `.`, max 32 tags/node and 64
  chars/tag, duplicates rejected with typed `invalid_argument` and node/field
  paths across scene/project load, schema validation and `node import`.
  CLI `node create`/`update` adds repeatable `--tag TAG` (replaces full list)
  and `--clear-tags`; `node query` adds repeatable AND filters `--tag` (exact)
  and `--tag-prefix` (segment-boundary prefix or `PREFIX.*`), composing with
  existing filters in stable preorder and reporting normalized filters. Tags
  appear in `node show`/`list`/`tree`/`query` and `project context`; scene/
  project/checkpoint schemas, capabilities/help/docs/skills/tests updated.
  Tags are static metadata only (not rendered/animated/resolved, no renaming/
  implicit references); non-empty tags affect scene content hash.
- **P0 Agent Workflow Engine (implemented, branch CI 51216534420, ADR 0043):**
  `ninocut.workflow/v1` (`schemas/workflow.schema.json`, strict closed bounded
  validation: unique step ids, dependency existence/self/cycles, reserved/global
  flag rejection, clap-validated argv) and commands `workflow validate`, `run`,
  `status [RUN_ID]`, `resume` (single JSON envelope or human output;
  capabilities/help updated). Executes the current `ninocut` executable
  directly with explicit argv (no shell/PATH lookup), cwd = session folder,
  injected `--session-id`, `--json`, resolved project context; v1 allowlist:
  project validate/context/info/doctor/patch apply; core node read/edit ops;
  render start/capture/inspect; audio synth/analyze/compose/master. Deterministic
  Kahn topological order (lowest definition index among ready steps), immediate
  bounded retries 1..=5 with per-attempt errors/exit/output summary/truncation,
  stop on first unrecoverable failure. Atomic per-attempt checkpoints at
  `<project>/.ninocut/workflows/<run_id>.json` (`schemas/
  workflow-checkpoint.schema.json`, create-new temp + fsync + rename + readback,
  2 MiB cap, containment/symlink checks, deterministic derived run ids, typed
  collisions); checkpoint/status include workflow hash/run id/status/steps with
  attempts/errors/bounded outputs. Resume verifies raw workflow SHA-256, project
  binding and checkpoint/definition integrity, increments resume_count, resets
  non-succeeded steps, preserves/never re-executes succeeded steps; status list
  capped 128 files/16 MiB aggregate skipping invalid entries. Limits: allowlisted
  NinoCut ops only (no shell/external programs/install/update/uninstall/nested
  workflows/input substitution/data piping/conditionals/loops/timeouts/wall-clock
  backoff/OS lock/cross-machine sync); same-run concurrent processes can race
  outside no-lock window. Docs/skills/ADR 0043/schemas/tests updated.
- **Live Agent Event Stream (implemented, branch CI 51168473070):**
  `ninocut events [--follow] [--project FILE] [--inspect FILE]...
  [--evidence PATH]... [--interval-ms MS] [--max-events N] [--since N]
  [--json]` — global read-only local observer (`ninocut.event/v1`,
  `schemas/event.schema.json`): `{schema, sequence, event, source, payload}`
  with monotonic sequence starting at `--since + 1` and no wall-clock
  timestamps/randomness; every record validated before output. Real observed
  events: `project.updated` (raw SHA-256 revision, scene hash, validity/size,
  once per actual change), `session.updated` (live session projection without
  stored timestamps), `render.started/progress/completed/failed/cancelled`
  (loopback daemon Status job snapshot; terminal jobs quiet), `inspect.warning`
  (saved inspect `warnings` + `feedback.issues` and evidence manifests' crops/
  skipped, file/bounded directory scan). Snapshot mode (no `--follow`): single
  `ninocut.cli/v1` envelope with deterministic sorted events/count/since/
  last_sequence/truncated/sources/limits; follow mode streams compact
  `ninocut.event/v1` records one per line, silent baseline then changes only,
  flushed per event, clean exit on `--max-events`/closed stdout/session gone,
  errors on stderr after start (startup errors use CLI failure envelope).
  `--interval-ms` 25..=60000 default 500 (clock only for sleeping). Limits:
  polling-only (intermediate daemon states can be missed), local files/loopback
  endpoints only, no persisted history/replay (`--since` only offsets numbering),
  bounded caps (64 sessions, 32 inspect/evidence sources, 256 records/source,
  32 manifests, 256 snapshot events, 64 MiB project/16 MiB inspection reads,
  evidence scan depth <=3/<=512 entries), transient invalid files skipped in
  follow, no synthetic removal/cancellation events. Capabilities/help/docs/
  skills/schema/tests updated.
- **P0 Visual Feedback API (implemented, branch CI 51123692103):**
  `inspect --frame N --feedback [--json]` (`schema:
  ninocut.inspect.feedback/v1`, `schemas/feedback.schema.json`) adds
  `data.feedback`: frame/fps/resolution; preview (evidence `DIR/frame.png`
  link with `--evidence`, otherwise bounded inline PNG thumbnail <=96x54 px
  <=24 KiB); deterministic `objects` with stable IDs, kinds, parent/tags,
  visibility/effective opacity, evaluated world/visible/clipped bounds,
  offscreen/clipped flags and text metrics; `issues` (`overlap`,
  `text_overflow`, `offscreen`, `clipped_offscreen`, `out_of_safe_area`,
  `invisible_or_zero_alpha`, `zero_size`, `missing_content`, `missing_asset`)
  with severity/node(s)/frame/bounds/message/`suggested_actions`/details/
  evidence-crop references; deterministic `overlaps` pairs with intersection
  rect and priority; summary/limits/heuristics. Evidence crops reuse
  `ninocut-verify` at `DIR/feedback` with `--evidence` (crop geometry reported
  without writing otherwise). Read-only, deterministic, bounded (256 objects/
  issues, 64 overlaps/crops, 8 px crop padding). Limits: geometric/text-metric
  heuristics only (no OCR/semantic intent), overlaps can be intentional,
  containers/ancestors/precomps/mattes excluded, masks/mattes/blends not
  semantically interpreted, static single frame (no temporal QA), bounds omit
  effect/mask reach, 5% frame relative safe area for visible text/`logo`-tagged
  nodes. Existing inspect output unchanged without `--feedback`; docs/skills/
  schema/capabilities/tests updated.
- **M37 security/robustness hardening (branch CI 51134034605):** doctor
  `--apply-safe` re-checks project raw SHA-256 before save (typed
  `invalid_state`/`stale_revision`), verifies post-save bytes/re-analysis,
  and rolls back only if the file still equals written bytes via unique
  `create_new` temp files; patch exact-byte rollback (no appended newline),
  external-edit preservation, honest rollback/notify errors, readback verify,
  and no-op applies (`changed:false`) no longer rewrite/notify; asset and
  `--project` symlink escapes rejected with typed/context rejection codes
  without probing outside targets; context limits enforced everywhere with
  512 MiB aggregate/64 MiB per-file asset-hash budget + canonical-path dedupe,
  checkpoint scan capped 500 files/16 MiB each/128 MiB total, metadata capped
  64 entries/4096 bytes, list caps with truncation flags; project JSON reads
  capped 64 MiB for context/doctor/patch. Docs/skills/tests updated.

- **M37 performance hardening (branch CI 51327642971):** patch applies
  localized per-op structural/asset checks and one full validation/asset-
  reference pass at end (replayed on failure to preserve first failing op
  index), `node.reparent` snapshots only affected parent/child/root state
  instead of cloning the scene, and diff serialization happens once per
  before/after node instead of per field; added 1000-op/deferred-validation
  tests. Context computes world transforms/effective visibility/subtree bounds
  in one pass instead of per-node full traversals; focused context decodes only
  the related asset, reuses file probes and memoizes canonical hash paths;
  doctor uses one direct parse/validation pass, cached metadata/probes, prepared
  pretty serialization, and in-memory prevalidated post-apply analysis while
  preserving stale-revision/rollback checks; context/doctor skip FontBook load
  when no text nodes and use targeted PluginRegistry::get for focused/doctor/
  memory plugin checks while full context keeps installed list(); checkpoint
  summaries hash only the latest snapshot while preserving scan caps/sorting/
  errors. Limits: zero-text projects report lightweight loaded font status with
  zero face/family counts; image decode and SHA-256 remain separate reads;
  checkpoint summaries still parse/validate every snapshot.

- **P1 Project Memory / Agent Instructions (implemented, branch CI
  51193144806):** per-project `<project>/.ninocut/agent.json` (`schema:
  ninocut.agent/v1`, `schemas/agent-memory.schema.json`) persists advisory
  style, target, resolution, fps, rules, preferred_plugins with strict bounded
  validation (256 KiB file, counts/lengths, plugin-id syntax, unknown fields
  rejected), canonical pretty JSON + trailing newline, raw-byte SHA-256
  revision, and no timestamps. CLI `project memory show [--project FILE]`
  (read-only, never creates `.ninocut`) and `project memory set --file FILE`
  (session-contained input, validate-before-save, unique `create_new` temp +
  fsync + rename + readback, idempotent changed:false, symlink/escape/non-
  regular rejection typed `memory_unsafe_path`). `project context` includes a
  bounded `memory` section/errors; `project doctor` reports memory validation/
  unsafe issues plus preferred-plugin missing/disabled/registry and resolution/
  fps mismatch advisories without mutating memory. Limits: advisory metadata
  only (not enforced by rendering), local project folder only, no cross-machine
  sync; capabilities/help/docs/skills/schema/tests updated.

### M38 - Creative engine and packaging ideas (proposed; not implemented)

Collected feature ideas (2026-12-22):

- **Native Motion Blur Engine v1 (implemented, branch CI 51309597521, ADR 0044):**
  scene `motion_blur { enabled, shutter_angle_degrees: 0..=360, samples:
  1..=32 }` (default disabled/180/8, omitted when absent) and per-node optional
  `motion_blur` bool (`false` holds that node's own animation at frame-center;
  `true`/omitted inherits, propagation into precomps covered by tests); CLI
  `--motion-blur`/`--no-motion-blur`, `--shutter-angle`, `--motion-blur-samples`
  on `render start`/`capture`/`inspect` with precedence CLI > scene > default,
  typed bounds errors, dry-run effective settings and split-worker forwarding.
  Exact rational subframe times centered on frame (microdegree shutter
  rationals, open-interval samples, no frame-0/end clamping) rendered through
  existing display-list pipeline into linear premultiplied float frames
  (RGBA16F GPU readback), deterministic equal-weight accumulation then sRGB
  encode. Disabled/shutter 0/samples 1 bypass extra renders byte-identically;
  active cache keys include shutter bits + subframe count while inactive keys
  keep legacy format; dirty renders fall back to full blurred render with
  `partial_render_fallback`; split output matches single-process byte-identically.
  Limits: no per-pixel motion vectors, no isolated per-layer pixel motion blur,
  no 2D shape/text warp; timeline overlays/video-node source frames hold at
  integer playhead; stateful node plugin effects run once per subframe; up to
  32 full renders/output frame. Schemas/ADR 0044/docs/skills/tests updated.
  Remaining: transform-based vector/pixel motion blur and isolated per-layer
  pixel blur beyond v1 temporal accumulation.
- **Audio-Reactive Animation v1 (implemented, branch CI 51503871518):**
  `ninocut audio react <NODE> --source <ASSET_ID|FILE> --feature
  <rms|peak|low|mid|high|band:0..7|onset> --target <opacity|rotation[.x|.y|.z]|
  scale|scale-uniform[.x|.y|.z]|position[.x|.y|.z]|style.font_size|
  style.letter_spacing|corner_radius|stroke.width|effect.<index>.<field>>
  --from F --to F [--smoothing 0..1] [--threshold 0..1]
  [--curve linear|ease-in|ease-out|exponential] [--frame-range START:END]
  [--key-step N] [--fps RATE] [--clip ID] [--replace] [--dry-run]
  [--project FILE] [--json]` (`ninocut.audio.react/v1`,
  `schemas/audio-react.schema.json`) — source via project asset id or
  session-contained audio path decoded through existing native pipeline,
  deterministic mono mixdown, fixed per-frame Hann windows + radix-2 FFT,
  features rms/peak/low(<250Hz incl DC)/mid(250..2000)/high(>=2000)/8 log bands
  (20..20000Hz)/onset (half-wave rectified spectral flux), range-max
  normalization with silence epsilon 1e-9, one-pole smoothing, threshold gate,
  curves (linear/square/ease-out compensated/exponential), mapping from + g*(to-
  from). Target allowlist matches actual animatable channels (opacity clamped
  0..1 with warning; rotation/scale/position vec3 or components preserving
  static base others; text font_size/letter_spacing; rect/image corner_radius;
  stroke.width; effect scalar channels e.g. blur radius, shadow, glow,
  color_adjust). Bakes normal editable keyframes in clip `audio-react`
  (`--clip` override), exact rational clip start/duration, keys at START+k*step
  plus closing key at END holding last value, linear easing; `--replace`
  overwrites channel preserving modifiers/unrelated channels, conflict without
  it typed invalid_state; --dry-run/changed:false no writes/notifications;
  atomic save with stale-byte recheck, bounded readback, single notify, exact-
  byte rollback; result report schema with stats/preview<=5/clip metadata/
  before-after revisions/hashes/warnings/limits. Limits: baked static keyframes
  (re-bake after audio edits, not live runtime modifier), no timeline mixing,
  normalization relative to analyzed range, simple FFT/energy/onset heuristics
  (not beat/music semantic detection), caps 100k frames/100,001 keys/FFT
  <=65,536/frames*fft_len<=536M, no particles/expressions/custom functions.
  Capabilities/help/docs/skills/schema/tests updated.
- **Advanced Typography Engine:** per-character/word/line text animators,
  range selectors, stagger/randomization, text on paths, per-character
  rotate/scale/blur/opacity, auto reveals, text morphing and optional
  TTS/STT word-timing sync for voiceover-driven text animation.
- **Smart Reframe Engine:** automatic reformatting to multiple aspect ratios
  (16:9, 9:16, 1:1, etc.) using object/face/subject tracking, safe areas,
  automatic positioning and scene-aware layout rather than naive cropping.
- **Motion Design Template System:** parametric `.nctemplate` compositions
  (JSON parameters such as product name, colors, duration, camera style)
  producing editable scenes with 3D/animation/camera-rig/text/audio/transition
  presets; later a template marketplace.
- **Project Packaging / Collect Media (implemented, branch CI 51286788819):**
  `ninocut project collect --output <FILE.ncpkg> [--project FILE]` produces a
  deterministic `.ncpkg` ZIP (`schema: ninocut.project-package/v1`, format
  `ninocut.ncpkg/v1`, `schemas/project-package.schema.json`): exact original
  project.json bytes + raw SHA-256/scene hash; referenced assets only under
  `assets/` with manifest id/path/archive_path/kind/hash/size/references;
  used resolved user fonts under `fonts/` (system/bundled/generic/override
  fonts inventoried but never bundled); installed referenced plugins under
  `plugins/<id>/{marketplace.json,plugin.wasm}` with missing/disabled status
  in unresolved/manifest; valid `.ninocut/agent.json` under metadata/agent.json;
  sorted manifest with entries/hashes/project/duration/dependencies/sections/
  skipped/unresolved/limits/capabilities. Deterministic bytes (sorted entries,
  fixed 1980-01-01 ZIP timestamps/permissions, no absolute paths/timestamps/
  signatures/encryption/network); archive verified before atomic `create_new`
  temp + fsync + exact-byte readback + rename, output confined to session and
  `.ncpkg`; typed errors (missing referenced asset/mapping `not_found`, symlink/
  escape/unsafe output invalid_state, malformed/limits invalid_argument) leave
  no partial/temp files. Limits: collect-only (no restore/import/hydration yet),
  caps 1024 entries incl. manifest, 256 MiB/file, 512 MiB total payload,
  512-byte paths, 64 MiB project JSON, 256 KiB memory, 64 MiB user font,
  16 MiB plugin wasm; only installed plugin binaries bundled; no signatures or
  encryption. Capabilities/help/docs/skills/schema/tests updated.
- **Native Color Management Engine:** color-science pipeline with ACES,
  OpenColorIO, ICC profiles, .cube LUTs, HDR10, 10/16-bit processing,
  per-node color spaces and HDR visualization.

### M39 - Vector footage, design QA, templates, variations, text presets, puppet/IK ideas (proposed; not implemented)

Collected feature ideas (2026-12-22):

- **PDF / AI / EPS Vector Footage:** import vector files (.pdf, PDF-compatible
  .ai, .eps) as media assets and render actual vector paths/curves/forms at
  output resolution rather than pre-rasterized pixels; animate position/
  rotation/scale/opacity, combine with masks/effects, preserve transparency
  and vector paths as faithfully as feasible.
- **Motion-Design Quality Checks v1 (implemented, branch CI 51371536415):**
  `ninocut project qa [--project FILE] [--frame-range START:END] [--step N]
  [--min-text-hold-frames N] [--max-issues N] [--crowd-threshold N]
  [--json]` (`schema: ninocut.motion.qa/v1`,
  `schemas/motion-qa.schema.json`) is read-only, deterministic, analytic and
  validated before JSON emit. Defaults full duration (0:1 static), auto step
  sampling <=300 frames, min_text_hold 45, max_issues 256 (1..=1000),
  crowd_threshold 8; typed invalid_argument for bad range/step/bounds,
  not_found for missing project. Issues aggregate `frame_range [start,end)`,
  sorted/deduped, truncated at max_issues with full summary counts/by_code/
  truncated; fields code/severity/node(s)/frame_range/message/fix/
  suggested_actions. Implemented checks: offscreen/clipped_offscreen;
  out_of_safe_area (5% inset, text + logo-tagged); overlap excluding groups/
  adjustment/precomps/HTML containers/ancestors/matte pairs; text_hold with
  fix.duration_frames; crowd strict > threshold; judder (>=2000 px/s^2
  world-center translation heuristic); analytic flash proxy on solid-color/
  bounds/opacity full-frame changes (>=0.35 adjacent + reversal); low_contrast
  for opaque solid text/background (WCAG <3.0); pin_validation reported
  not_applicable (no corner-pin/perspective model, no fake issues).
  `SceneRenderer::evaluate_scene_at_frame` single-pass analytic evaluation.
  Limits documented: no pixel render/OCR/thumbnails, bounds omit effect/mask/
  glyph overhang, flash excludes gradients/images/video/HTML/meshes/text/
  effects/masks and is not pixel-accurate, contrast skips gradients/images/
  partial/translucent/effects/masks/blends, text hold only closed intervals
  ended by observed invisible sample (open-at-range-end/sub-step transitions
  unreported), crowd/judder/flash depend on step, judder only translation
  center. Capabilities/help/docs/skills/schema/tests updated. Easing/optical-
  flow pixel-accurate QA and pin validation remain for future models.
- **Slot-Based Templates v1 (implemented, branch CI 51393215999):** project-
  local `.ninocut/template.json` (`ninocut.template/v1`,
  `schemas/template.schema.json`, closed/bounded 256 KiB, max 64 slots/locks,
  unknown fields rejected, safe path containment/symlink/non-regular
  rejection) with typed slots `text|color|image|video|number|boolean`
  (defaults/required/min/max/enum/one_of/max_length) bound to allowed node
  properties (text/font/layout fields, colors via deterministic CSS hex <->
  linear scene color, asset ids validated for kind, numbers/booleans for
  opacity/transform/volume/speed/shape/text settings) and `locked` node IDs/
  properties. CLI `project template validate`, `show`, `apply --values FILE
  [--dry-run] [--project FILE]` with JSON envelopes/human output/capabilities/
  help; apply validates values + resulting project, only applies bound
  properties, rejects locked targets typed `invalid_state`
  `kind=template_locked`, dry-run returns planned changes without writes,
  atomic save/readback/single notify/rollback/idempotent changed:false/
  stale-revision checks; diagnostics include visibility impact
  (`visibility_changed`, effective opacity/visible before/after,
  `hidden_node_change`) and unanimated CPU text layout (`text_layout`,
  `text_overflow`, `text_missing_font`, `text_missing_glyph`, warning-only no
  auto-resize). Lock guard also enforced in patch apply (`node.update/create/
  delete/reparent`) and direct node create/update/delete/duplicate/reparent/
  reorder/import; invalid/unsafe present templates fail closed typed
  `template_invalid`. Context/doctor include bounded template summary/
  diagnostics; doctor never modifies manifest. Limits: project-local manifest
  over existing editable nodes (no composition language/marketplace/
  placeholders/loops/conditionals/expressions/auto-resize); text fit is warning
  only and may miss horizontal glyph overhang; low-level commands outside the
  guard surface (`node effect/mask/plugin-effect`, `animation`, `precomp`,
  `timeline`, `asset`, `project update`, `doctor --apply-safe`) may bypass
  locks. Tests/docs/skills/schema updated.
- **Automatic Video Variations v1 (implemented, branch CI 51426005471):**
  `ninocut project template vary [--project FILE] --axis SLOT ... [--count N]
  [--seed S] [--max-variants N] [--out-dir DIR] [--dry-run] [--json]` extends
  slot templates: axes use slot enum/one_of or boolean choices (>=2 choices,
  bounded axes/choices/combinations/variants), deterministic SplitMix64
  Fisher-Yates selection of unique combinations (seed default deterministic 0,
  same inputs -> identical order/hashes). Each variant is validated in-memory
  through shared template apply staging (values + resulting project) without
  mutating master; invalid variants kept with `valid:false` + typed errors and
  diagnostics (visibility/text layout), summary valid/invalid counts,
  per-variant index/id/values/project hash/revision. Optional `--out-dir DIR`
  (session-contained) atomically writes deterministic `variant-0001.json`
  files + `variants.json` manifest (no timestamps) with containment/symlink/
  escape/non-directory/collision checks, create_new temp + rename + readback;
  `--dry-run` never writes; no master mutation/notifications. Capabilities/
  help/docs/skills/capabilities/tests updated. Limits: slot-axis variations
  only (no project resolution/fps/timing axes yet), generation/validation/
  manifest only (no automatic batch render/preview/apply-to-master yet).
- **Text Animation Presets:** named text-animation presets (fade-up, slam,
  rise, typewriter, word/character stagger, push-in, swing-in, blur-reveal)
  via CLI (e.g. text animate <node> --preset ... --duration --stagger --easing)
  that generate normal editable keyframes/animation channels, not locked
  static effects; configurable duration, easing, stagger delay, direction,
  start/end scale, rotation, opacity and motion blur.
- **Puppet Animation / Inverse Kinematics (IK):** mesh-based puppet
  deformation via animatable pins (rigid regions and smooth transitions) and
  two-bone IK with fixed bone lengths, elbow/joint direction limits, pole
  targets, optional stretch, and animatable target positions for simplified
  character/object animation.

### M40 - HTML import and special export focused release (in progress)

A dedicated release should focus exclusively on substantially improving HTML
import and special/dedicated export, with no unrelated features competing for
scope. The goal is concentrated improvements, docs, skills, tests, and
verification for the HTML import path and special export path so HTML-based
workflows become significantly more capable and reliable.

Progress:
- **HTML/CSS import fidelity fixes (implemented, branch CI 51230997457):**
  CSS `rotate()` is clockwise in y-down coordinates and `skewX()`/`skewY()`
  parse/apply on correct axes (shared by render/appended HTML/html-frame
  semantic export; list composition unchanged); root `html` relative
  `font-size` resolves against configured initial root while descendants' rem
  uses computed root (skips duplicate pass when unchanged); relative
  positioning percentage insets resolve against nearest block-container
  ancestor content box (definite height required for vertical, else auto;
  inline ancestors skipped); `line-height` percentages (and font shorthand)
  compute to fixed `Px` against element font-size and inherit as length while
  unitless numbers remain inherited multipliers; `currentColor` resolves
  against final cascaded color independent of declaration/specificity order
  (`color: currentColor` uses inherited parent color). Tests/docs/html-scenes
  skill updated.
- **HTML/group compositing fidelity fixes (implemented, branch CI
  51241019557/51244680426):** Group nodes, HTML nodes with materialized
  children, and nodes with own content + children now composite into one
  isolated group with opacity and blend applied once to the flattened subtree
  (masks/matte/effects/plugin ordering preserved; native effects on group/
  materialized HTML still emit `unsupported_effect_on_group`). Leaf HTML paints
  at full opacity in one group so node opacity/blend/masks/effects/matte apply
  once; CSS element `opacity < 1` wraps decorations/text/descendants before
  applying opacity once; single box/text opacity unchanged. CPU/GPU group
  flattening only flattens when no descendant uses non-Normal blend, otherwise
  renders offscreen into transparent isolation; neutral groups keep fast path.
  HTML frame export marks group/HTML-container non-normal blend as
  `raster_fallback` (`blend_mode: approximate`) and group/container opacity<1
  as `opacity: approximate`; precomp isolation unchanged. CPU+GPU parity tests/
  docs/skills updated.
- **CSS white-space modes (implemented, branch CI 51263020735):** inherited
  `white-space` supports `normal` (existing default unchanged), `nowrap`
  (collapse, no automatic wrapping; `<br>`/block boundaries still break),
  `pre` (preserve spaces/tabs/newlines, no automatic wrap), `pre-wrap`
  (preserve and wrap at preserved break opportunities), and `pre-line`
  (collapse spaces/tabs, preserve explicit newlines, wrap); tabs expand to
  next multiple of 8 space advances from line start and emit as spaces. Applied
  consistently in layout line boxes, width/height and intrinsic flex/grid/
  inline-block sizing, appended HTML rendering, forced states, materialized
  HTML text/metrics, and HTML-frame semantic export CSS/line text. Invalid/
  unsupported values emit `html_invalid_value`/`html_unsupported_value`;
  supported values no longer emit `html_unsupported_property`. Initial v1
  limits (later addressed by the text-flow enhancements below): `break-spaces`,
  long-word soft-break, and `<pre>` default white-space; no full Unicode/bidi
  line-breaking remains, `pre-wrap` line-end preserved whitespace may hang.
  Tests/docs/html-scenes skill updated.
- **HTML frame export adjustment-layer raster fallback (implemented, branch CI
  51271781597):** effective adjustment layers rasterize the affected
  lower-sibling block (through last effective adjustment in that sibling scope)
  with the real renderer/backend/plugins into one deterministic alpha-cropped
  PNG scope tile carried by the last adjustment node; adjustment metadata keeps
  `adjustment: true` with feature `adjustment: raster_fallback` (plus effect/
  mask/blend features), baked siblings keep addressable metadata-only wrappers
  with `adjustment_scope: raster_fallback`. Leading/hidden/zero-opacity
  adjustments without lower painted content stay exact no-ops with no tile;
  later unaffected siblings remain normal DOM/CSS or per-node tiles; nested
  groups rasterize child scopes independently; precomps keep per-node tiles.
  `adjustment_html_export_unsupported` warning removed and adjustment no longer
  counts unsupported. Limits: baked blocks trade DOM editability for pixel
  fidelity, tiles cropped to affected alpha bounds (bounded by target frame),
  browser sRGB compositing of semi-transparent tiles remains approximate.
  Tests/docs/schema/ADR 0014/0040/skills updated.
- **HTML text-flow enhancements (implemented, branch CI 51439711629):**
  inherited `overflow-wrap: normal|break-word|anywhere` (legacy alias
  `word-wrap`) and `word-break: normal|break-all|keep-all` across style/
  cascade/layout/intrinsic sizing/rendered HTML/forced states/materialized
  text/HTML-frame semantic export; `break-word`/`anywhere` split unbreakable
  words only when they cannot fit a line, `break-all` fills remaining line
  space and breaks between any scalars, `anywhere`/`break-all` reduce
  min-content width to widest scalar while `break-word` preserves longest-word
  min-content; breaks are deterministic UTF-8 scalar-boundary safe; invalid/
  malformed values emit `html_invalid_value`/`html_unsupported_value` and
  supported properties no longer warn unsupported. Added
  `white-space: break-spaces` (preserved spaces incl. trailing and wrapping at
  preserved spaces, documented approximation). `<pre>` now receives UA default
  `white-space: pre` overridable by author CSS. Limits: no full UAX #14/CJK
  per-character/bidi rules; `keep-all` behaves like `normal` (soft breaks only
  at whitespace/explicit newlines); pre-wrap trailing-space hanging remains
  approximated. Tests/docs/html-scenes skill updated.
- **CSS calc() support v1 (implemented, branch CI 51522633490):**
  parser/evaluator (`crates/ninocut-html/src/css/calc.rs`) for case-insensitive
  calc() with nested calc()/parentheses, unary +/- and binary + - * / standard
  precedence, decimal/exponent numbers, whitespace rules for +/-; units px,
  %,
  em, rem, vw, vh (unitless where valid), mixed length+percentage represented
  as Dimension::Calc {px,percent} resolved deterministically in layout/paint,
  var() substitution works before parsing; typed contextual invalid_value/
  unsupported_value diagnostics for divide-by-zero/malformed/type mismatch/
  non-finite/overflow/nesting and fallback to prior declaration; no panics/NaN.
  Supported properties: width/height/min/max, margin/padding longhands+
  shorthands, top/right/bottom/left, font-size/line-height/font shorthand,
  border-radius longhands/shorthand, gap/row-gap/column-gap, flex-basis/flex
  basis, translate/translateX/translateY, border-width/border width parts
  (absolute units), grid-template-columns/rows track sizes; applied across
  cascade/inheritance/compute/layout/intrinsic sizing/forced states/appended
  rendering/materialization/HTML-frame semantic export (engine clamps resolved
  calc border radii non-negative). Limits: no min/max/clamp/env/attr/trig/
  advanced math, no ch/ex/vmin/vmax/cm/mm/in/pt (plain vw/vh outside calc
  still unsupported), no inset shorthand/calc in colors/shadows/gradients/
  opacity/flex-grow/shrink/outside listed properties, negative values rejected
  for non-negative properties, mixed length+percentage uses existing layout
  clamping; remaining UAX #14/CJK/bidi line-breaking limits. Tests/docs/
  html-scenes skill updated.
- **CSS border styles v1 (implemented, branch CI 51636154931):** per-side
  border longhands and border/border-top/right/bottom/left/border-width/style/
  color shorthands with solid/dashed/dotted/none/hidden (hidden->none,
  non-inherited); initial border width CSS medium 3px, initial color resolves
  to final element color (currentColor); unsupported double/groove/ridge/inset/
  outset and invalid/negative values emit typed diagnostics with fallback.
  Rendering paints per-side widths/styles/colors (top/bottom own rectangular
  corners, left/right between) with deterministic patterns: dashed=3w dash+w
  gap (period 4w), dotted=w square+w gap (period 2w), phase at side start,
  trailing clipped; uniform solid borders keep pixel-identical single stroke;
  uniform solid rounded exact. Cap 256 segments/side; longer sides scale period
  preserving duty ratio + emit html_border; dashed/dotted or differing sides
  with border-radius>0 clip straight bands/patterns to rounded outer rect (no
  corner-curve following, inner corners unrounded) + html_border warning.
  Materialization: uniform solid -> one html:<id>:border rect with inside
  stroke (incl rounded); zero-radius per-side/pattern -> html:<id>:border-<n>
  fill rects; rounded per-side/pattern skipped with
  html_materialized_border_unsupported. Semantic export emits per-side border
  CSS and marks html.border/html.border_pattern approximate; forced states work.
  Tests/docs/skills/warnings tables updated. Remaining M40 scope: further HTML
  import subset gaps and special export improvements (precomp/export
  limitations).
- **CSS inset box-shadow v1 (implemented, branch CI 51645907165):** parses
  inset/mixed/multiple box-shadow lists with currentColor/var/negative
  offset+spread allowed, duplicate inset and negative blur rejected typed with
  fallback; inset shadows paint above background color/gradient and below
  borders/content, clipped to the border box; hole = border box inset by
  spread and shifted by offset (positive spread grows inward, negative expands
  hole/removes); blur uses shared deterministic 3-pass box blur clamped 128 px
  with `html_blur_clamped`; outer rounded clip applied after blur; first shadow
  on top via reverse push per phase; linear-light alpha compositing; zero-blur
  = one rounded layer with inverted hole mask, blurred = clip group + padded
  blurred layer + hole mask (no per-pixel geometry); `html_box_shadow_inset`
  warning only for rounded-corner approximation (uniform circular top-left
  border-radius, inner radius max(0,radius-spread)), not rectangular inset;
  forced states work; semantic export emits inset entries in source order +
  approximate `html.box_shadow_inset` feature; outer shadows unchanged/
  byte-identical; materialization still warns for outer/inset box-shadow.
  Limits: clipped to border box not browser padding edge (semi-transparent
  borders may differ), rounded corners use uniform circular top-left
  approximation/elliptical/non-uniform curves unsupported + warning, shared
  blur approximation/clamp, materialized HTML does not paint shadows.
  Tests/docs/skills updated.
- **CSS background placement v1 (implemented, branch CI 51685701033):**
  non-inherited computed background-position (keywords/lengths/%/calc,
  1/2/3/4-value edge syntax), background-size (auto/cover/contain/1-2
  lengths/%/calc), background-repeat (repeat/repeat-x/repeat-y/no-repeat);
  shorthand accepts position, optional `/ size`, repeat, single gradient +
  final color fallback and resets unspecified placement longhands; URL images/
  multiple image layers still typed rejected. Rendering uses padding-box
  positioning area, border-box clip with rounded-corner mask, CSS position
  formula `(area-image)*percent+px`, gradient intrinsic size = positioning
  area, 256-tile deterministic row-major cap with
  `html_background_repeat_capped`; default placement with zero padding/border
  keeps old single-layer fast path pixel-identical. Applied to appended HTML,
  forced states, materialized warning path, semantic export CSS
  (background-origin:padding-box, background-clip:border-box, position/size/
  repeat) with `html.background_placement` approximate parity. Limits: space/
  round/two-value repeat/background-origin/background-clip longhands unsupported
  typed; cover/contain resolve to positioning area; one explicit dim + auto
  preserves positioning-area aspect; repeats >256 tiles paint first 256 + warn;
  materialized HTML cannot paint gradients/placement. Tests/docs/skills updated.
- **CSS background origin/clip/repeat v2 (implemented, branch CI
  51701907470):** non-inherited background-origin (default padding-box;
  border/padding/content box positioning area) and background-clip (default
  border-box; rounded mask for border-box, square padding/content clips),
  longhands + shorthand (1 box keyword sets both, 2 set origin then clip, resets
  omitted); full two-value background-repeat: horizontal vertical with
  repeat/no-repeat/space/round plus legacy repeat-x/repeat-y/single; shorthand
  accepts repeat pairs and origin/clip tokens in valid || ordering alongside
  gradient/position/size/slash/color with typed invalid/unsupported
diagnostics. space keeps image size, floor(area/image) tiles pinned to origin-
  box edges with equal fractional gaps across N-1 gaps (single image if larger
  than area); round uses N=round(area/image) nearest ties away from zero min 1,
  tile size area/N, gradient rescaled to tile; min tile extent 1e-4 px treated
  empty, counts clamp 1e9, 256-tile cap row-major + html_background_repeat_capped.
  Default fast path and explicit default origin/clip/repeat pixel-identical;
  inset shadow/border ordering/forced states preserved; semantic export emits
  background-origin/clip/repeat + updated html.background_placement parity;
  materialized warning unchanged. Tests/docs/skills/warning tables updated.
- **CSS background clip/repeat edge-case fixes (implemented, branch CI
  51740793648):** background-color now clips to background-clip in paint
  (border-box rounded mask; padding/content clips matching existing approach),
  materialization and semantic export (background-clip emitted for color-only
  non-default elements with accurate parity metadata); space/round patterns
  extend from the origin box across a larger painting/clip area preserving
  step/gap phase and the 256-tile cap/warning; space with fewer than two
  fitting tiles behaves as a single background-position-placed image (outside
  paint area paints nothing); repeat computes tile phase near the paint area
  in f64 rather than independently clamping first/last indices so huge finite
  offsets still paint the repeating grid. Eight regression tests + docs/skills
  updated; no new warnings. Linux+Windows CI green.
- **CSS outline v1 (implemented, branch CI 51715159153):** non-inherited
  outline-color/style/width/offset longhands + outline shorthand (any order;
  resets color/style/width, preserves outline-offset); defaults width medium
  3px, style none, color currentColor resolved against final color, offset 0.
  Styles none/solid/dashed/dotted/hidden(=none); auto/double/groove/ridge/
  inset/outset and outline-color:invert unsupported typed with fallback.
  Widths thin 1px/medium 3px/thick 5px + non-negative px/em/rem/absolute calc;
  negative widths/percentages/duplicates/malformed typed invalid. Offsets
  negative px/em/rem/absolute calc allowed without percentages. Outline does
  not affect layout/box size/bounds; painted last above border/background/inset
  shadow/text/descendants inside element opacity group, clipped to viewport;
  outer=border box expanded by offset+width, inner=expanded by offset, negative
  offsets inward, non-positive outer draws nothing. Solid exact inside-stroke;
  border-radius>0 uniform circle outer radius clamp(max(top-left+offset,0)+
  width,0,half-outer-min-side) else square. Dashed/dotted reuse border patterns
  (3w/w and w/w), 256-segment cap period scaling; html_outline on cap or
  rounded clip. Materialize solid -> html:<id>:outline stroke rect incl radius,
  zero-radius patterns -> html:<id>:outline-<n> fill rects, rounded dashed/
  dotted skipped with html_materialized_outline_unsupported. Semantic export
  emits outline-color/style/width/offset + html.outline/html.outline_pattern
  approximate parity. Limits: outline-style auto/outline-color invert unsupported
  typed, no percentage widths/offsets/calc only absolute, rounded outline uses
  uniform top-left circle approximation, dashed/dotted rounded doesn't follow
  corner curve (clipped to rounded outer rect). Tests/docs/skills/warnings
  tables updated.
- **CSS text-decoration v1 (implemented, branch CI 51729916307):**
  non-inherited text-decoration-line/color/style/thickness and
  text-underline-offset longhands + text-decoration shorthand (any valid
  order, resets omitted longhands, currentColor resolved, typed invalid/
  unsupported diagnostics with fallback). Visual propagation reaches in-flow
  block/inline descendants and stops at out-of-flow, inline-block, flex and
  grid boundaries (computed value stays non-inherited). Per laid-out text line
  underline/overline/line-through using font metrics, underline offset and
  thickness; combined decorations, wrapped/multiline text, per-line text
  extents and forced states supported; layout/bounds unchanged and default
  no-decoration rendering pixel-identical. At most 16 active decorations per
  text run (html_layout_fallback). Semantic export emits CSS properties with
  approximate html.text_decoration parity; materialization uses native fill
  rects with CPU/GPU parity. Limits: only solid style (dashed/dotted/double/
  wavy and from-font/blink typed unsupported with fallback); semantic export
  flattens multiple propagated decorations to innermost style/color/thickness/
  offset; materialized decorations are simple rects without unsupported-value
  warnings. Tests/docs/skills updated.
- **CSS letter-spacing v1 (implemented, branch CI 51793519261):** inherited
  `letter-spacing`: initial/normal = 0px; signed px/em/rem and absolute-unit
  `calc()`; percentages, malformed/duplicates emit typed `html_invalid_value`,
  unsupported keywords/units emit `html_unsupported_value` with fallback.
  Computed px value flows into glyph advance/line breaking/white-space/tabs/
  alignment/overflow-wrap/word-break/intrinsics/inline formatting/forced
  states with UTF-8-scalar-safe measurement; default/0px keeps rendering
  pixel-identical. Materialization maps computed letter-spacing to native
  SceneTextStyle.letter_spacing; semantic export emits computed letter-spacing
  and marks non-zero values with approximate `html.letter_spacing` parity.
  Limits: inherit/initial/unset keywords, percentages (incl. calc), word-spacing
  and text-indent remain unsupported; text-align justify behaves as left in
  this subset; extreme negative spacing falls back to half font-size for
  space/tab measurement. 9 HTML + 6 engine tests; docs/skills updated.
  Linux+Windows CI green.
- **CSS word-spacing v1 (implemented, branch CI 51847976156):** inherited
  `word-spacing` (`normal`/0px = 0, signed px/em/rem and absolute-unit
  `calc()`; percentages/typos typed `html_invalid_value`, unsupported
  keywords/units typed `html_unsupported_value` with fallback); spacing
  applies only to U+0020 word separators (not tab-generated spaces, `<br>`
  hard breaks or NBSP) and flows into wrapping/alignment/white-space modes/
  intrinsics/inline inheritance-override/flex/grid/forced states; extreme
  negative values use deterministic half font-size fallback; default/0px
  rendering pixel-identical. Static HTML rendering paints word-spacing;
  semantic export emits `word-spacing` CSS and marks non-zero values with
  approximate `html.word_spacing` parity; materialized text nodes cannot
  paint word spacing and emit one typed
  `html_materialized_word_spacing_unsupported` warning per affected run.
  Limits: inherit/initial/unset keywords remain unsupported (text-indent is
  handled by the separate text-indent v1 entry below).
  HTML/engine tests, docs/skills and warning tables updated; Linux+Windows
  CI green.
- **CSS text-indent v1 (implemented, branch CI 51874596429):** inherited
  `text-indent` (initial/normal = 0px, signed px/em/rem and absolute-unit
  `calc()`, same typed diagnostics/fallback as letter/word-spacing)
  applies a start-edge margin to the first formatted line of each inline
  formatting run of a normal-flow block container: first line starts at
  content left + indent and wraps within `max(0, width - indent)`; later
  lines use full width; negative values shift left and widen the first line.
  Alignment resolves within the indented first-line box (historic v1 behavior
  laid `justify` out like `left`; see text-align justify v1 below). Flows into wrapping, white-space modes, overflow-wrap/
  word-break, inline inheritance/overrides, forced states and
  flex/grid/inline-block intrinsic width/height sizing; `0px`/normal
  rendering is pixel-identical. Static rendering applies the indent;
  materialized text bakes it into line placement/wrapping and emits
  `html_materialized_text_indent_unsupported` for non-zero effective
  block-container indents (native SceneTextStyle has no text-indent);
  semantic export emits computed text-indent on flattened lines with
  approximate `html.text_indent` parity. Limits: left/start-edge only (no
  RTL), percentage indents unsupported, out-of-flow descendants split inline
  runs so a later inline run restarts indentation. Docs/skills/tests updated;
  merge-verification CI 51880769240 Linux+Windows green.
- **CSS text-align: justify v1 (implemented, branch CI 51916908689):** block containers with computed `text-align: justify` distribute the positive leftover width of each non-final soft-wrapped line of an inline formatting run equally across justifiable collapsed U+0020 word-separator gaps. Eligible gaps are collapsed spaces between text pieces (`normal`/`nowrap`/`pre-line`); preserved whitespace (`pre`/`pre-wrap`/`break-spaces`), tab-expanded spaces, inline padding/margin/borders and atomic inline boxes are not eligible. The final line, lines ended by `<br>` or preserved newlines, single-word/non-wrapping/overflowing lines and lines with non-positive leftover stay left-aligned. Justification resolves within the `text-indent`-adjusted first-line box and interacts with `letter-spacing`/`word-spacing`, wrapping, `overflow-wrap`/`word-break`, inline runs/nested fragments, `text-transform`, forced states and flex/grid/inline-block intrinsic sizing without changing intrinsic sizes; left/center/right output stays pixel-identical. Appended HTML rendering paints per-fragment justified offsets deterministically including text shadows and text-decoration propagation; materialized text nodes keep baked fragment placement and expanded line boxes but omit internal expansion with typed `html_materialized_justify_unsupported`; semantic export emits `text-align: justify` on flattened lines with approximate `html.text_align_justify` parity. Docs/skills/warning tables and HTML/engine/CLI tests updated; Linux+Windows targeted CI green.
- **CSS `min()`/`max()`/`clamp()` v1 (implemented, branch CI 51956713631):** case-insensitive `calc()`, `min()`, `max()` and `clamp()` with nested math functions/parentheses, unary `+`/`-`, binary `+`/`-`/`*`/`/` (standard precedence; binary `+`/`-` require whitespace), decimal/exponent numbers and operands `px`, `%`, `em`, `rem`, `vw`, `vh` plus unitless numbers where valid. `min()`/`max()` accept one or more comma-separated arguments; `clamp()` requires exactly three (minimum, value, maximum); arguments must be all lengths or all numbers (mixing types rejected). `vw`/`vh` resolve against the HTML node viewport and `em`/`rem` against computed font context; mixed length+percentage expressions evaluate deterministically during layout against each property's containing-block base. Collapsible math expressions (single arguments, equal-slope or dominating arguments, linear `px`+`%` forms) collapse to `Dimension::Px`/`Percent`/`Calc`; remaining layout-dependent length expressions stay deferred as `Dimension::Math` and evaluate against the layout base. Supported across the calc() property set (`width`/`height`/mine/max, margin/padding, inset offsets, font-size, line-height, border-radius, gap, flex-basis, translate lengths, absolute-unit border/outline widths and outline-offset, signed letter/word-spacing and text-indent, text-decoration thickness/offset, grid tracks, background-position/size and font shorthand size/line-height), layout/intrinsics/rendering/forced states/semantic export/materialization. Wrong argument counts/types, unsupported functions/units, malformed expressions, division by zero and non-finite/overflow results emit contextual `html_invalid_value`/`html_unsupported_value` diagnostics with fallback; nesting remains bounded at 64 calc/math/parenthesis levels and 72 component/block levels. Limits remain: no `env()`, `attr()`, trig/advanced math, other units (`ch`, `ex`, `vmin`, `vmax`, `cm`, `mm`, `in`, `pt`), plain `vw`/`vh` outside math functions, `inset` shorthand, or math functions in colors/shadows/gradients/opacity/`flex-grow`/`flex-shrink` or properties outside the list. Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS vertical-align v1 (implemented, branch CI 52410388848):** non-inherited `vertical-align` (initial `baseline`) supports keywords `baseline`/`middle`/`top`/`bottom`/`text-top`/`text-bottom`/`sub`/`super` and a single signed `px`/`em`/`rem`/`%` offset or `calc()`/`min()`/`max()`/`clamp()` expression (percentage components resolve during layout against the declaring element's own computed `line-height` in pixels; negative offsets allowed). Malformed/empty/multiple-token/unitless non-zero values emit `html_invalid_value`; unknown keywords (including CSS-wide `inherit`/`initial`/`unset`), unsupported units and non-math functions emit `html_unsupported_value`; both fall back to previous declaration or `baseline`. Offsets accumulate from owner and inline ancestors and the nearest non-baseline keyword wins. Inline layout shifts text pieces/fragments/inline-block margin boxes and expands line boxes deterministically (`sub` +0.2em down, `super` up 0.4em owner font-size, `middle` baseline +0.25em parent font-size, `text-top`/`text-bottom` baseline -0.8em/+0.2em parent font-size, `top`/`bottom` expanded line edges ignoring offsets), interacting with line-height, wrapping, `<br>`, text-indent, text-align including justify, white-space modes, decorations/shadows, nested inline runs, forced states and inline-block/flex/grid intrinsic sizing; baseline/default/unset rendering stays pixel-identical. Limits: no table-cell alignment, writing modes or RTL alignment; intrinsic-height estimates assume one expanded line per text factor. Materialized nodes bake shifted placement/expanded line boxes but emit `html_materialized_vertical_align_unsupported` for any non-baseline computed value; semantic export adds approximate `html.vertical_align` parity. Docs/skills/warning tables and HTML/engine/CLI tests updated; Linux+Windows targeted CI green.
- **CSS `inset` shorthand v1 (implemented, branch CI 52424276739):** `inset` follows CSS one-to-four-value expansion to `top`/`right`/`bottom`/`left` like margin/padding (1 all sides, 2 vertical/horizontal, 3 top/horizontal/bottom, 4 top/right/bottom/left) and accepts `auto` plus the same px/em/rem/%/`calc()`/`min()`/`max()`/`clamp()` values as the longhands; too many components, malformed expressions, unitless non-zero values and CSS-wide keywords emit typed `html_invalid_value`/`html_unsupported_value` diagnostics with fallback. Interacts normally with cascade specificity/`!important`/later longhand overrides, relative/absolute positioning layout, percentage resolution, forced states, flex/grid/intrinsic sizing, materialization and semantic export; unused output stays pixel-identical. Docs/skills updated and removed from unsupported limits; HTML/engine tests cover expansion, math/percentage/auto, diagnostics, cascade and rendering/semantic parity; Linux+Windows targeted CI green.
- **CSS `visibility` v1 (implemented, branch CI 52458745269):** inherited `visibility` (initial `visible`) accepts `visible`/`hidden` case-insensitively; malformed/empty/multiple-token/non-identifier values emit `html_invalid_value` and `collapse`/CSS-wide keywords emit `html_unsupported_value` with fallback to previous declaration or inherited/initial value, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()` and forced states use the existing cascade. Hidden boxes keep identical layout geometry (content, padding, border, margin and line boxes unchanged) but skip own background, gradient, borders, outer/inset shadows, outline, text, decorations and text shadows; descendant `visibility: visible` overrides inherited `hidden` and paints at its laid-out position, nested overrides work both directions, inherited-hidden descendants stay unpainted, and hidden boxes still apply opacity groups/transforms to visible descendants while preserving paint order (distinct from `display: none`). Appended rendering skips hidden paint; materialization creates hidden element groups, skips hidden own background/border/outline and text nodes while materializing visible descendants at laid-out positions and suppressing hidden own background-image/box-shadow and text-shadow warnings; HTML frame semantic export emits computed `visibility` on every flattened element and text line without adding a visibility parity feature. Limits: `collapse` unsupported, no table-collapse/grid visibility grouping beyond per-element inheritance/override. Docs/skills/warning tables and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `z-index` v1 (implemented, branch CI 52484248493):** non-inherited `z-index` (initial `auto`) accepts case-insensitive `auto` or a signed decimal integer within the `i32` range; floats/exponents/percentages/units/malformed/multiple-token/out-of-range values emit `html_invalid_value`, CSS-wide keywords/functions emit `html_unsupported_value`, both fall back to the previous declaration or initial `auto`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()` and forced states use the existing cascade. `z-index` never changes layout geometry, and absent/all-`auto` output is pixel-identical. `auto` creates no stacking context and keeps legacy paint order; an integer applies to positioned boxes (`relative`/`absolute`/`fixed`) and direct flex/grid items, creates a stacking context painted atomically, and orders participating boxes at the nearest stacking context (negative ascending below in-flow content, then flow content, then zero/positive ascending above flow, stable document/paint-order ties). Unpositioned non-flex/grid boxes with integer `z-index` are a paint-order no-op; existing opacity `< 1` paint groups are local ordering boundaries. Appended rendering applies the static stacking order; materialization reorders direct child element groups deterministically by the same negative/flow/non-negative key with stable ties (native scene nodes carry no `z-index` semantics and nested participants are not hoisted out of their parent group); semantic export emits computed `z-index` for integer elements and omits `auto` without a parity feature. Limits: no table cells/columns, no `isolation`/`will-change`, and no extra stacking contexts from `transform`/`filter`/`contain` beyond the existing opacity paint-group boundary. Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `text-overflow: ellipsis` v1 (implemented, branch CI 52565476540):** non-inherited `text-overflow` (initial `clip`) accepts case-insensitive single keyword `clip` or `ellipsis`; empty/malformed/multiple-token non-keyword values emit `html_invalid_value`, two-keyword values/CSS-wide keywords/functions/unknown keywords emit `html_unsupported_value`, both fall back to previous declaration or initial `clip`, and supported values never emit `html_unsupported_property`. Duplicate declarations, `!important`, specificity, `var()` and forced states use the existing cascade. Layout geometry and intrinsic sizes remain unchanged and default/`clip` output is pixel-identical. Single-line LTR ellipsis applies to `Display::Block` containers with `overflow: hidden` and `white-space: nowrap|pre`: fragments are measured left-to-right with the shared text renderer, whole fragments that fit in the content box (0.01px tolerance) are kept, the first overflowing fragment is trimmed to the longest UTF-8 scalar-boundary prefix whose width plus its U+2026 width fits, later fragments keep zero bytes, the ellipsis is placed at `fragment.x + prefix_width` with the truncated fragment's style, and if even the ellipsis does not fit the longest fitting prefix is kept without ellipsis. Appended and forced-state rendering paint kept prefix and U+2026 with the fragment's style/color/shadows/decorations clipped at the content-box right edge while preserving background/border paint. Skipped (ellipsis behaves as clip) for `<br>`, multi-line text, nested blocks and other formatting contexts (`inline-block`, flex, grid, replaced elements), out-of-flow descendants, non-`hidden` overflow and wrapping white-space; `display: none` descendants are ignored and `white-space: pre` applies when content stays on one line. Materialization bakes kept prefix + U+2026 into truncated text nodes with re-measured width/same placement/style and emits `html_materialized_text_overflow_unsupported` once per truncated run; semantic export emits computed non-default `text-overflow` CSS, trims flattened line text/width to match baked truncation, keeps full text where v1 does not apply, and adds approximate `html.text_overflow` parity when `ellipsis`. Limits: no RTL/bidi, multi-line ellipsis, two-value `text-overflow`, `fade` or per-side/longhand forms. Docs/skills/warning tables and HTML/engine/CLI tests updated; Linux+Windows targeted CI green.
- **CSS `float` / `clear` v1 (implemented, branch CI 52593015388):** non-inherited `float` (initial `none`, `none|left|right`) and `clear` (initial `none`, `none|left|right|both`) accept case-insensitive keywords; malformed/empty/multiple-token non-keyword values emit `html_invalid_value`, two-keyword values/CSS-wide keywords/functions/unknown keywords (including `inline-start`/`inline-end`) emit `html_unsupported_value`, both fall back to previous declaration or initial value, and supported values never emit `html_unsupported_property`; duplicates, specificity, `!important`, `var()` and forced states use the existing cascade. Layout v1 supports block-level boxes (`display: block`) in normal block formatting contexts inside `display: block` containers: floats leave normal flow, auto width is deterministic `min(max-content, available)` bounded below by min-content, same-side floats stack side by side or drop below the tallest overlapping float, left/right floats coexist, in-flow line boxes shrink/shift to avoid active floats (including `<br>` line breaks), `clear` moves blocks/floats below matching preceding floats, nested block flows contain their own float context (outer floats stay active), floats inside floats use an isolated context, and floats do not expand auto height. Unsupported contexts fall back to normal flow with `html_layout_fallback`: flex/grid, inline formatting contexts, out-of-flow `absolute`/`fixed`, tables/replaced elements, non-finite values, and deterministic limits (64 floats per flow, 256 active floats across nested flows, 1,000,000 px outer dimension, 128 placement attempts per float). `none` stays pixel-identical; materialization places floated nodes from computed layout boxes; semantic export emits computed non-default `float`/`clear` CSS with approximate `html.float`/`html.clear` parity. Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `list-style` and list markers v1 (implemented, branch CI 52831378946):** inherited `list-style-type` (initial `disc`; `none|disc|circle|square|decimal|decimal-leading-zero|lower/upper-alpha|lower/upper-latin|lower/upper-roman`, Latin aliases normalized) and `list-style-position` (initial `outside`; `inside|outside`) plus the inherited `list-style` shorthand with cascade/`!important`/specificity/`var()`/forced states; malformed/empty/conflicting values emit `html_invalid_value`, CSS-wide keywords/functions/unknown keywords emit `html_unsupported_value`, falling back to previous/initial values with no `html_unsupported_property`. UA defaults give `ul` disc/circle/square by nested `ul` depth and `ol` decimal, accepted by author cascade. Block-level `li` direct children of normal block containers generate markers with deterministic per-parent counters (`ol start`, direct-child `li value`, forward `ol reversed` warning) and bullet/decimal/leading-zero/alpha/Roman formats (`none` suppresses). Outside markers right-align at `principal_left - 0.5*font_size` on the first text baseline without affecting layout geometry; inside markers prepend a wrapping marker piece and propagate into the first eligible block child or standalone line. Limits: 32 nested list levels, 10,000 items per parent, `|counter| <= 1,000,000`; unsupported contexts/attributes warn `html_layout_fallback` and skip/number forward. Rendering/materialization/forced states paint `{group_id}:marker` fixed-box text nodes with computed `li` style/color/opacity/clipping/visibility; semantic export emits non-default list-style CSS and separate absolutely positioned `div[data-part="html-marker"]` elements with `html.list_style`/`html.text` approximate parity. Default/`none` output stays pixel-identical; docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `order` v1 (implemented, branch CI 52874395274):** non-inherited `order` (initial 0, signed `i32` `ComputedStyle::order`) accepts one `<integer>` with optional sign in `-2147483648..=2147483647`; malformed/float/exponent/unit/percentage/multiple-token/out-of-range values emit `html_invalid_value`, CSS-wide keywords/functions/unknown identifiers emit `html_unsupported_value`, both falling back to previous declaration or 0, with supported values never emitting `html_unsupported_property`; cascade/`!important`/specificity/`var()`/forced states work. Applies only to in-flow direct children of normal flex/grid containers; non-flex/grid boxes and out-of-flow children ignore it; default/`order: 0` rendering stays pixel-identical. Flex sorts stably by `(order, DOM index)` before `flex-direction` reversal (reverse directions reverse the order-modified sequence) across placement, wrapping, alignment, gaps and intrinsics; grid auto-placement uses order-modified document order while explicit placements keep their grid areas; nested containers apply order independently. Paint/stacking keeps `z-index` precedence with order-modified deterministic ties; materialization emits direct child groups in order-modified order; semantic export emits computed `order` CSS only for non-zero values on flattened elements with order-modified traversal (no order parity feature). Limits: direct in-flow flex/grid children only, no subgrid (dense auto-flow and `grid-auto-flow: column` are implemented by the later grid-auto-flow v1 entry). Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `grid-auto-flow` column and dense v1 (implemented, branch CI 52909762676):** non-inherited `grid-auto-flow` (initial `row`; `GridAutoFlow::{Row,Column,RowDense,ColumnDense}`, serde kebab-case, `as_str()`/`is_column()`/`is_dense()`) parses case-insensitive one/two keywords in any order (`row`, `column`, `dense`; lone `dense` = `row dense`), supported values never emit `html_unsupported_property`; empty/malformed/non-keyword/duplicate-direction/duplicate-dense/>2 keywords emit `html_invalid_value`, CSS-wide keywords/functions/unknown identifiers emit `html_unsupported_value`, both fall back to previous declaration or `row`; cascade/`!important`/specificity/`var()`/forced states work. Row flow templates columns (default one `auto`) and grows implicit `auto` rows; column flow symmetric with template rows (default one `auto`) and implicit `auto` columns; fixed/percent/fr/auto tracks, gaps, spans, intrinsic span sizing, nested grids/flex supported. Placement uses order-modified document order: both-definite first with overlap warning `explicit grid placement overlaps; the item is auto-placed` + auto fallback; partial definite next with no-fit warnings `grid placement does not fit the definite row/column; the item is auto-placed`; fully automatic last. Sparse monotonic row/column cursor; dense resets and fills earliest hole. Limits 10,000 tracks/axis: oversized templates/implicit growth clamp (`grid has N columns/rows; limiting to 10000`); placement beyond limits aborts (`grid auto-placement aborted after 10000 rows/columns`, remaining items skipped). Removes old column-flow fallback warning, fixes pre-existing `span <count>` placement parsing, default row-sparse pixel-identical, paint/materialization/z-index/order/forced/GPU parity and semantic export traversal preserved (no new grid parity feature). Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green (implicit tracks are later sized by `grid-auto-columns`/`grid-auto-rows` v1).
- **CSS `grid-auto-rows`/`grid-auto-columns` v1 (implemented, branch CI 52934442537):** non-inherited `grid-auto-columns`/`grid-auto-rows` (initial `auto`, cyclic `Vec<TrackSize>`, serde default for old styles, `ComputedStyle::grid_auto_columns`/`grid_auto_rows`) parse whitespace-separated track sizes: `auto` (+ compatible `min-content`/`max-content`→auto), non-negative `fr`, fixed lengths/percentages (`px`/`em`/`rem`/`%`/`0`) and existing calc math like `grid-template`; `none`/`repeat()`/`minmax()`/comma lists/unknown idents/functions and CSS-wide keywords in values follow `grid-template` diagnostics, supported values never emit `html_unsupported_property`, errors fall back to previous declaration/`auto`, cascade/`!important`/specificity/`var()`/forced states work. Limits/diagnostics: max 10,000 track sizes (`accepts at most 10000 track sizes`), negative fr `fr values must not be negative`, malformed `expected one track size`, unsupported units `unsupported track size`. Layout: explicit template tracks use template sizes; implicit tracks cycle grid-auto-* with implicit index 0 = first track after explicit template (`pattern[0]`, modulo length, empty = auto); template-less row flow creates implicit columns via `grid-auto-columns`, template-less column flow creates implicit rows via `grid-auto-rows`; fixed px/percent, fr distribution across explicit+implicit fr tracks, intrinsic auto sizing incl. spans/gaps, all four auto-flow modes with order, nested grids/flex and height formula supported; default `auto` output pixel-identical; existing 10,000-track/axis limits/warnings retained; flattened positions/materialization CPU/GPU parity; semantic export adds no grid parity feature/template CSS (grid track `justify-content`/`align-content` was implemented later by the next entry). 13 HTML + 6 engine tests, docs/skills updated, Linux+Windows targeted CI green.
- **CSS `justify-content`/`align-content` for grid containers v1 (implemented, branch CI 52961221508):** extended shared parsers accept case-insensitive keywords: `justify-content` `normal`/`flex-start`/`start`/`left`→FlexStart, `flex-end`/`end`/`right`→FlexEnd, `center`, `space-between`/`space-around`/`space-evenly`, `stretch`→`JustifyContent::Stretch`; `align-content` `normal`/`flex-start`/`start`→FlexStart, `flex-end`/`end`→FlexEnd, `center`, `space-between`/`space-around`/`space-evenly`→`AlignContent::SpaceEvenly`, `stretch`. Malformed/multi-token/length/calc/comma values emit `html_invalid_value` (`expected a justify-content keyword`/`expected an align-content keyword`), unknown single identifiers/CSS-wide keywords emit `html_unsupported_value`, supported properties never emit `html_unsupported_property`; cascade/`!important`/specificity/`var()`/inline/forced states work; initial FlexStart output pixel-identical. Grid `justify-content` aligns column tracks inside the content box from leftover inline space = content width − track widths − base gaps via start offset/inter-track spacing without stretching tracks; negative leftover clamps to zero and falls back to start; `stretch` behaves as start (no auto-column stretching). Grid `align-content` aligns row tracks when definite/extra block space exists (explicit/percent/math height, parent cell hint, `min-height`); auto height no-op; `stretch` equally stretches `TrackSize::Auto` rows by remaining free block space (acts as start without auto rows); `fr`/percent rows still resolve only against definite available height (`min-height` is not definite); negative leftover falls back to start. Applies to all four grid-auto-flow modes, explicit/implicit tracks, spans, nested grids, order/dense placement; cell widths/heights/sizing hints, paint, materialization, forced states, semantic export positions and CPU/GPU parity stay consistent; container background/border/content box unchanged. Limits: item alignment (`justify-items`/`align-items`/`justify-self`/`align-self`), auto-column stretching for `justify-content`, and base-gap changes out of scope; non-flex/grid parse/serialize but ignore in layout. Flex additions: `JustifyContent::Stretch` as start; `AlignContent::SpaceEvenly` in multi-line flex (single-line still ignores `align-content`). 14 HTML + 7 engine tests, docs/skills updated, Linux+Windows targeted CI green.
- **CSS grid item alignment v1 (implemented, branch CI 53015133396):** non-inherited `justify-items` (initial `stretch`) and `justify-self` (initial `auto`) with `JustifyItems { Stretch, FlexStart, FlexEnd, Center }`/`JustifySelf { Auto, Stretch, FlexStart, FlexEnd, Center }`, serde-defaulted `ComputedStyle` fields and public re-exports; existing `align-items`/`align-self` accept case-insensitive `normal`→Stretch and apply to grid items while flex behavior stays identical. `justify-items` accepts `normal`/`stretch`/`flex-start`/`start`/`left`/`flex-end`/`end`/`right`/`center`; `justify-self` additionally `auto`; `align-items`/`align-self` accept `normal`/`stretch`/`flex-start`/`start`/`flex-end`/`end`/`center` (`left`/`right` rejected); `place-items`/`place-self` accept one or two whitespace-separated keywords (align then justify; one sets both; single `left`/`right` rejected). Invalid longhands/shorthands emit `html_invalid_value` (`expected a justify-items/justify-self/align-items/align-self keyword`, shorthand `expected one or two keywords`), unknown single keywords and CSS-wide keywords emit `html_unsupported_value` (`{property}: {value}`), failed shorthands apply no longhand and emit one shorthand diagnostic, errors fall back to previous declaration(s)/initial, supported values never emit `html_unsupported_property`; cascade/specificity/`!important`/`var()`/inline/forced states work. Layout applies inline `justify-self` else `justify-items` and block `align-self` else `align-items` to direct in-flow grid items: `stretch`/default keeps pixel-identical cell stretch for auto sizes and leaves definite sizes (`%`/`calc()`) at cell start; `flex-start`/`start` (+`left` justify) starts the margin box at cell start without stretch, auto width uses fit-content `max(min-content, min(max-content, available content width))` with min/max clamp and auto height uses content height; `flex-end`/`end` (+`right` justify) aligns margin box to cell end; `center` centers the margin box; margins/padding/borders included, relative/absolute descendants and static positions follow, spans use the full spanned cell including gaps/content-alignment spacing, works across nested grids/flex, order/dense, row/column flow, explicit/implicit tracks, materialization, forced states, semantic export positions and CPU/GPU parity; non-grid containers and out-of-flow children ignore item alignment. Limits: `baseline`/`first baseline`/`last baseline`, `self-start`/`self-end`, `safe`/`unsafe`, `space-*` item keywords; full grid auto-margin resolution (inline auto margins keep existing distribution without border width, block auto margins not resolved); grid row stretching under auto container height; auto rows still measure intrinsic height at container content width; percent widths for non-stretch auto widths resolve against cell width; subgrid; auto-column stretching for `justify-content: stretch`. 9 HTML + 6 engine tests, docs/skills updated, Linux+Windows targeted CI green.
- **CSS `place-content` shorthand v1 (implemented, branch CI 53037921629):** maps `place-content` to `Shorthand::PlaceContent`; one or two whitespace-separated keywords expand to `align-content` (first) and `justify-content` (second) via the shared longhand keyword helpers so shorthand/longhand parsing cannot diverge; one keyword sets both longhands and must be valid for both, so single `left`/`right` is unsupported while two-keyword `start left`/`center right` work; supported keywords `normal` (→FlexStart), `stretch`, `center`, `start`, `flex-start`, `flex-end`, `end`, `space-between`, `space-around`, `space-evenly`. Diagnostics: empty/>2 keywords `html_invalid_value` (`expected one or two keywords`), non-keyword token (length/comma list) `html_invalid_value` (`expected a place-content keyword`), unsupported single keyword/CSS-wide keyword `html_unsupported_value` (`place-content: {value}`), supported values never emit `html_unsupported_property`; failed shorthand applies neither longhand and emits exactly one diagnostic, fallback/cascade/specificity/`!important`/`var()`/inline/forced states/duplicate/shorthand-vs-longhand order follow existing cascade. Grid containers align tracks via existing content alignment v1 (incl. `space-*`, auto-height stretch of auto row tracks, column flow); multi-line flex uses existing longhands, single-line flex still ignores `align-content`; non-flex/grid parse/serialize but ignore layout. Limits unchanged: grid `justify-content: stretch` does not stretch auto columns; grid `align-content: stretch` only stretches auto row tracks; single-line flex ignores `align-content`; semantic export emits flattened transforms only, no content-alignment CSS. 6 HTML + 5 engine tests, docs/skills updated, Linux+Windows targeted CI green.

- **CSS `grid-template-areas` + `grid-area` named grid areas v1 (implemented, branch CI 53070034847):** non-inherited `grid-template-areas` (initial `none`, case-insensitive `none` or whitespace-separated quoted row strings; longest-match cell identifiers, `.`/`...` null cells, case-sensitive names, CSS-ident validation) requires rectangular rows and one contiguous filled rectangle per area; limits 1000 rows, 1000 columns, 1000 names, 128 chars per name. Non-inherited `grid-area` shorthand maps 1–4 `<grid-line>` values separated by `/` to row-start/column-start/row-end/column-end; named-area names accepted in longhands and shorthands; omitted ends clone named starts for `grid-area`/`grid-row`/`grid-column`; no partial application on error. Named area rectangles resolve row/column spans; area-only tracks use cyclic `grid-auto-rows`/`grid-auto-columns`; works with row/column flow, dense/sparse, order, gaps, implicit tracks, alignment, nested grids/flex, non-grid no-op, cascade/`!important`/`var()` fallbacks/inline/forced states; default pixels unchanged; semantic export flattens transforms/order without adding a grid parity feature; CPU/GPU parity verified. Diagnostics typed `html_invalid_value`/`html_unsupported_value` with fallback to previous declaration/`none`; CSS-wide keywords unsupported; zero lines invalid `grid lines are one-based`; negative lines unsupported `negative grid lines are not supported`; malformed/functions report typed messages; overlap warning remains `explicit grid placement overlaps; the item is auto-placed`. 15 HTML + 4 engine tests, docs/skills updated, Linux+Windows targeted CI green.

### Cross-milestone audit hardening (implemented 2026-12-24)

Seven read-only audits on M37–M40 work and four fix branches landed:
- **Security (CI 51547014578):** CSS component/calc/unary nesting budgets
  (no stack overflow); symlink-safe nested session evidence/feedback dirs;
  unique create_new atomic temps for outputs/export-html/project/session/
  evidence; 64 MiB project save cap before write; daemon token via
  `NINOCUT_DAEMON_TOKEN` env + owner-only Unix endpoint; bounded concurrent
  daemon connections with 1 MiB/3 s read deadline (slowloris-resistant).
- **Project/templates (CI 51544244554):** `Project::reconcile_html_states()` on
  node update/delete/duplicate/reparent/reorder/import + validate-before-save;
  ASCII-case-insensitive collect user-font matching; skip unused unsafe/
  oversized user-font entries; safe percent-encoded archive paths for colon
  plugin ids; events --follow propagates InvalidState; template validation
  precedence before lock/axis errors.
- **Render/HTML/QA/audio (CI 51543767718):** HTML export bakes root backdrops
  for non-Normal adjustment scope blends (`data-backdrop-baked`) and warns/
  marks parity for active motion blur; QA low_contrast handles adjustments +
  real ellipse/rounded-rect geometry, text_hold pre-range visibility; pre-wrap
  wraps overflowing words after leading spaces; audio react supports
  `scale-uniform.x/y/z`/transform aliases.
- **Codecs (CI 51537989148):** DDS DX10 OPAQUE blocks force alpha 255;
  TGA idLength 0x0A TGA/PCX disambiguation in engine; zero-mask A8 DDS;
  KTX2 trailing mip size validation; asset import help/capabilities list all
  extensions.
- **Audit2 performance hardening (CIs 51616842508/51615671641/51617864458):**
  DDS precomputed pixel decoders, bounded/streamed codec probes with parser
  budget prechecks, native media cache reusing bytes/probe info, BC interior
  fast path, Sun Raster row-streaming RLE, PCX in-place indexed expansion + bit
  LUT + encoder prealloc; HTML layout borrowed/deque pieces + lazy suffix/
  galloping metrics and Cow/span tab expansion; feedback single-pass scene
  evaluation; QA single validation/text cache/no pair clones; audio react
  windowed mixdown; motion blur subframe text raster cache; events follow
  metadata/observation cache; template apply/vary clone/serialization
  reduction; streamed collect verification/readback; single-serialization
  patch/template save; decode-one-at-a-time static asset metadata; validate
  stats bounded single parse/no Node clones; single-pass checkpoint summary.
  Remaining limits: external same-size/mtime edits after follow recheck window,
  audio decoders still full-decode before range trim, GPU motion-blur
  accumulation architecture unchanged; other optimization findings remain in
  audit reports.

### Post-M40 audit hardening (in progress 2026-12-25)

- **Scene approximate text size with letter-spacing (implemented, branch CI
  51808841343):** `approximate_text_size` includes
  `TextStyle.letter_spacing` per glyph on the widest line (including the
  trailing glyph, matching native shaping), clamps negative widths to 0, and
  keeps the zero-spacing path byte-identical; unit tests cover
  positive/negative/zero spacing, multiline, empty text and auto-size node
  bounds.
- **Render performance (implemented, branch CI 51733324839):** 256-entry
  sRGB8-to-linear lookup table built from the exact existing conversion
  (bit-identical, alpha unchanged); CPU image bounds/culling before
  LinearImage conversion so offscreen/clipped images skip full-frame work;
  GPU RGBA32F upload borrows aligned rows directly instead of allocating a
  padded copy when row pitch is already 256-byte aligned. Tests cover all LUT
  entries, clipped image parity, and aligned/padded GPU parity (Linux Lavapipe
  GPU + Windows green).
- **Codec/AssetMap performance + correctness (implemented, branch CI
  51737901429):** 65536-entry sRGB16-to-linear LUT built from the exact
  conversion for HDR PNG decode; single-frame 8-bit RGBA PNG moves validated
  output directly into Frame without a second full copy (non-RGBA row-wise
  preallocated, APNG validation retained); YUV encode/decode hoists
  matrix/range branches, uses const-generic specialized loops with 2x2 chroma
  blocks/row-wise processing and exact original integer formulas (odd/strided
  dimensions covered). AssetMap::remove now clears images/animated images,
  video frames, models, model paths and model digests; is_empty checks all
  caches; content_hash_hex keeps legacy path format for path-loaded models and
  adds canonical BLAKE3 digest entries for insert_model (non-finite bits
  distinguished, cached per model, propagated through alias and cleared on
  remove/load_model). Tests cover exhaustive LUT equality, PNG color/APNG/
  truncation paths, YUV parity, removal/emptiness/hash invalidation and alias
  behavior. Linux+Windows CI green.
- **Plugin module cache + metadata-only listing (implemented, branch CI
  51740875888):** WasmHost caches compiled wasmtime modules per
  (plugin id, lowercase checksum) within one host lifetime only after
  size/checksum/header/import/memory validation succeeds; failed/unsigned/
  blank-checksum plugins are never cached; each attachment creates fresh
  Store/Instance/state and fresh hosts recompile (post-M40 CLI/plugin hardening
  below adds a verified-entry cache keyed by plugin id, lowercase checksum and
  entrypoint with file-metadata fingerprint validation). CliPluginHost::load memoizes registry.get per plugin id for one
  load while retaining per-attachment params/padding/media/fuel checks.
  PluginRegistry gains read_only construction (no directory creation),
  list_metadata and get_metadata sharing manifest/record/filename/version/
  checksum-shape validation and regular wasm metadata/size-cap checks without
  reading wasm bytes, skills or package assets; strict list/get remain for
  install/update/render. Project context uses metadata-only read-only listing
  with identical fields/order/diagnostics. Tests cover cache reuse/invalidation/
  tamper rejection/unsigned non-caching, metadata parity/skipped reads/no-dir
  creation, and repeated effect rendering. Linux+Windows CI green.
- **HTML/CSS parser security hardening (implemented, branch CI 51741859251):**
  resource-limit parser cleanup iteratively drains in-progress and unprocessed
  TreeSink subtrees (no recursive-drop stack overflow on deeply nested
  untrusted HTML, 80k-nesting regression). CSS selector matching is bounded:
  4096-byte selector preludes, 64 compound parts and 128 simple selectors per
  complex selector, iterative nearest-first matching worklist capped at 2048
  steps per element/selector; over-limit selectors are skipped and budget
  exhaustion reports `html_complexity_limit` (with selector/location/element
  where available) and treats the selector as non-matching. `var()` expansion
  is bounded to 16 levels, 16384 work steps, 4096 expanded components and
  64 KiB payload per declaration with typed fallback/diagnostics. `:nth-child`
  An+B arithmetic widened to i128 to avoid overflow on extreme coefficients.
  Docs/skills/warning tables and regression tests updated (bounded TreeSink
  parsing and plugin 10 GiB metadata cap remain follow-ups). Linux+Windows CI
  green.
- **Network and editor-save safety (implemented, branch CI 51744367726):**
  HuggingFace endpoint validation sends `HF_TOKEN` only over HTTPS to
  non-loopback hosts (loopback HTTP allowed), rejects invalid schemes/host/
  port/userinfo/query/fragment/whitespace/backslashes and control-character
  tokens before any request. Marketplace URL policy enforces strict HTTPS
  (loopback HTTP only for localhost/127.0.0.1/[::1]), validates configured API/
  raw bases plus download_url/browser_download_url, disables automatic ureq
  redirects in favor of a bounded 10-hop manual loop validating every
  Location and rejecting HTTPS-to-HTTP downgrades. Editor save_project/
  save_project_prepared validate the active session before writing, snapshot
  original content, write atomically, and atomically restore original bytes
  (or remove a newly created file only if unchanged) when watcher notification
  fails, preserving external edits and typed rollback error context. Docs and
  tests updated. Linux+Windows CI green.
- **Daemon lifecycle and session containment (implemented, branch CI
  51746873946):** JobManager permits only one active render job; stop cancels
  queued/running jobs and new starts are rejected until the old worker exits
  and is joined; monotonic job IDs and atomic finalization prevent stale
  workers from clobbering active/last state; shutdown/Drop cancel and join.
  PNG/MP4 executors check cancellation before/after loading, before render,
  between MP4 frames and before writes, creating output dirs only after the
  cancel check (native MP4 encode itself remains non-interruptible mid-encode;
  non-cooperative executors can block new starts/shutdown by design). Daemon
  ProjectOpen/ProjectClose/RenderStart validate optional session_id against
  discovery index + .ninocut/active.json (ninocut.session/v3), canonicalize
  project/output paths inside the session folder or daemon workspace for
  legacy requests, reject traversal/absolute escapes/symlink escapes/roots/
  mixed sessions with typed errors, and add Response.error_code additively.
  Human daemon start prints the actual daemon PID from status; docs/tests
  updated (read-only CLI session files; TOCTOU remains outside a real
  sandbox). Linux+Windows CI green.
- **XWD codec correctness (implemented, branch CI 51750516385):** XWD v7
  header and XWDColor table always read/written big-endian (network order)
  regardless of byte_order; byte_order only selects pixel word bit order and
  encoder writes matching LSBFirst/MSBFirst pixel bytes with big-endian header
  and table. TrueColor visuals accept and length-validate bounded big-endian
  color tables (Xorg xwd writes map_entries entries such as 256; indexed
  palettes stay strict) and ignore them for mask-based RGB extraction. XY
  bitmap/pixmap decoding honors xoffset, bitmap_unit and byte_order vs
  bitmap_bit_order normalization per Xlib XYINDEX/XYNORMALIZE, and validates
  bytes_per_line against the bitmap_pad-rounded stride for width+xoffset,
  rejecting unsupported combos/undersized strides with typed errors. Docs/
  codecs.md and tests updated; Linux+Windows CI green.
- **Session watcher and metadata security (implemented, branch CI
  51752959085):** `.ninocut`/snapshots metadata paths reject symlink/
  junction components on Linux and Windows (verbatim `\\?` normalization)
  and non-regular metadata files before reads/writes/deletes. Watcher liveness
  and ownership use probe-based health instead of a single 750 ms ping, verify
  watcher termination and lock/endpoint ownership, handle zombies/dead PIDs,
  and prevent live-watcher takeover or orphaned watchers. Watcher requests
  use a bounded total read deadline/size limit with early constant-time token
  authentication before full parsing; watcher token is passed via
  `NINOCUT_WATCHER_TOKEN` environment variable and `--token` argv is rejected
  without echoing values. Security docs/ADR 0016/editor-cli/audit notes and
  integration tests updated. Linux+Windows CI green.
- **Installer/updater/uninstaller containment (implemented, branch CI
  51752176898):** shared containment helpers in ninocut-install validate a
  real canonical installation root and reject existing symlink/junction/
  reparse-point components below it before creating, writing, deleting or
  renaming (Windows reparse points and Unix symlinks covered). Payload entries
  and update destinations must be regular files/dirs; metadata/file writes
  use unique create_new temp files with fsync/readback/rename; manifest scans
  skip nested links and refuse linked root children without recording targets;
  uninstall deletes only manifest-listed paths and refuses linked parents/
  files/manifest instead of following; update staging/apply/rollback/recover/
  version cleanup stay inside the validated root and remove nested directory
  trees safely. Docs/security.md and Linux/Windows containment tests updated.
  Linux+Windows CI green (plugin-registry containment handled separately).
- **Plugin registry path containment (implemented, branch CI 51751978693):**
  registry validates root, plugins/, staging, package/plugin, skill, asset,
  metadata, record and entrypoint paths component-by-component, rejecting
  symlinks, Windows junctions/reparse points and non-normal/escaping
  components with typed `plugin.unsafe_path` before create/write/rename/read/
  delete; canonical containment anchored at the registry root (existing OS
  ancestor links above root allowed). Uninstall/update/rollback pre-validate
  the whole tree before deleting and restore intact on failure without
  following links; atomic writes use unique create_new temps, staging uses
  exclusive create_dir and renames are containment-checked. Strict WASM/
  checksum/schema validation and metadata-only listing semantics preserved
  (linked root/plugins/plugin/entrypoint still rejected). Docs/security.md and
  Linux/Windows tests updated; not a kernel TOCTOU guarantee (no new deps).
  Linux+Windows CI green.

- **HTML negative/non-finite text width clamping (implemented, branch CI 51858120675):** shared `clamped_measured_width`/`clamped_text_metrics` helpers clamp measured, intrinsic and inline text widths to finite `>= 0` (non-finite -> 0) across normal/nowrap/pre/pre-wrap/break-spaces, auto/absolute/inline-block/flex/grid and inline fragments; default/zero-spacing rendering unchanged; tests cover extreme negative `letter-spacing`/`word-spacing` and non-finite measurers.
- **CLI asset/plugin performance hardening (implemented, branch CI 51861961877):** shared bounded `AssetHashCache` (64 MiB per-file / 512 MiB total, canonical-path dedup, no partial hashes) reused by `asset list` (with single-pass reference map) and project context; `asset import` keeps full hashing. `plugin list` uses `PluginRegistry::read_only` + `list_metadata` (no registry dir creation, no WASM/skills reads). WasmHost caches verified entries keyed by `(plugin id, lowercase checksum, entrypoint)` with file-metadata fingerprint validation (length, timestamps, Unix dev/ino/ctime, Windows attributes) so repeat attachments validate once while tampering re-verifies; unsigned/invalid modules still uncached. Tests/docs updated.
- **Codec hot-path performance (implemented, branch CI 51861718683):** MP3 gapless trim in place (`copy_within` + `truncate`); DDS full 4x4 blocks copy four 16-byte rows via `as_flattened`/`copy_from_slice` (edge blocks unchanged); EXR `srgb8_to_linear` uses a `OnceLock<[f32;256]>` LUT with the exact f64 formula (all 256 entries bit-identical; `linear_to_srgb8` intentionally unchanged); DIB composition gets a 1:1 non-blend row-copy fast path preserving clipping/mirroring/strides/blend/general scaling. Tests cover LUT entries, block layouts and DIB parity.
- **EMF/WMF raster work budget and CSS font-size/tab overflow guards (implemented, branch CI 51871757077):** EMF/WMF raster blits now pass validated `RasterOp` descriptors to a shared `compose_raster` charged against a cumulative `RasterWorkBudget` of 268,435,456 clipped destination pixels per decode (preflight before canvas allocation; overruns return typed `Unsupported`, and DIB 1:1 non-blend fast path stays). HTML font sizes (longhand/shorthand/calc/keywords/keyframes/inheritance/root font options) are validated/clamped to finite positive `<= 4096px` matching native `MAX_FONT_SIZE` with `html_invalid_value` diagnostics/fallback; tab expansion caps at eight base-space advances with a bounded safe fallback for overflow/non-finite values. Docs/skills/tests updated; merge-verification CI 51879715886 Linux+Windows green.
- **HTML/engine audit fixes (implemented, branch CI 51889413169):** `text-transform` is applied before tokenization in `white-space: normal` intrinsic width/height branches (including text-indent-aware height); `HtmlMeasurer` drops the `.max(1.0)` width floor so non-positive/non-finite space widths reach the documented half-font-size fallback consistently with native shaping; `fitting_prefix_metrics` detects shrinking/non-finite spacing widths from negative letter-spacing and scans all scalar boundaries for the longest fitting prefix, preserving the full-text fast path for normal spacing. Six regression tests added; Linux+Windows targeted CI green.
- **Post-M40 audit remaining performance follow-ups (not yet implemented):** selected large perf findings deferred for focused future branches: (opt-engine) 3D scene deep-clone and texture decode/upload per frame in `ninocut-3d`, plugin-effect GPU path blocking readback and per-effect/frame texture churn in `ninocut-render/src/gpu.rs`, uncached HTML/text line rasterization per frame, `ComputedStyle`/`TextStyle`/`TextLayout` clones, O(glyphs x tabs) skip-offset scan, per-pass GPU arena/uniform allocation and per-node deep clone; (opt-cli) repeated full process scans in session `load`/watcher probe, workflow checkpoint write/validate/re-read per step, CLI envelope schema reparse/Value intermediate, duplicate plugin metadata reads in `collect`; (opt-codec) render cache key hashing full scene/all asset pixels per frame, whole-file reads in `probe_media_path` for many containers, EXR/HDR/BC6H per-channel `f64::powf` (`linear_to_srgb8` intentionally unchanged), DIB general-path per-pixel division, PCM16/float multi-buffer allocations, MP4/Matroska duplicate buffers, MP4 FLAC double parse, Matroska FLAC concat and DDS edge-block copies.
- **Project context determinism test (implemented, branch CI 51855182637):** `project_context_reports_sections_deterministically` flushes pending watcher session state with `session update --label` before capturing two read-only `project context` outputs, eliminating the Windows flake from asynchronous watcher `seq` advancement between calls (issues #31/#32; no product behavior change).

- **Codec bug-hunt fixes (implemented, branch CI 52428886883):** EMF `EMR_SETDIBITSTODEVICE` and WMF `META_SETDIBTODEV` honor signed destination/source rectangles, source `ySrc`/`yDib` offsets, lower-left DIB mapping, unsigned `StartScan`/`ScanCount` partial bands against DIB height/width, band slice lengths, source clipping and no-draw no-ops with strict bounds; KTX2 BC6H DFD validation accepts canonical Khronos KTX-Software UFLOAT (channel `FLOAT` 0x80, range 0..=0x3F800000) and SFLOAT (`FLOAT|SIGNED` 0xC0, range 0xBF800000..=0x3F800000) descriptors while rejecting malformed ones; `probe_wmf` validates raster/DIB records and pixel data consistently with decode. Docs/codecs.md and tests updated; Linux+Windows targeted CI green.

## 11. Status and change policy

- Milestones are numbered, not dated. Dates appear only when a release date is
  actually committed.
- A milestone's scope may shrink to protect its acceptance criteria; it may not
  silently add unreviewed features.
- Changes to product constraints or technology choices require an ADR and an
  update to the engineering guidelines.
- Every completed milestone updates `CHANGELOG.md` and the status line at the
  top of this file.

## 12. Implementation log

### 2026-12-15

| Area | Evidence | Remaining |
| --- | --- | --- |
| Core contracts | 16 tests: rational time, stable IDs, geometry, linear color | More schema/version fixtures |
| CLI + projects | 38 integration tests: render/timeline/clip/split, scene Video nodes, capture, inspect+evidence, OTIO, JS, add-node/preset/state, marketplace, WASM effects, MCP, self-install with bundled FFmpeg | More error fixtures |
| Scene + animation | 58 animation tests + 49 scene tests + 69 engine tests: hierarchy, keyframes, snapshots, HTML/text/gradients/transforms/shadows/borders/states, JS, timeline/CPU+GPU 3D/video compositing, effects, cache budgets, region dirty render | - |
| Renderer | 47 tests: CPU reference + wgpu Vulkan, ellipses, strokes, gradients, shadows, blur, images, transforms, alpha, region rendering; bounded LRU cache; release CPU 1080p 211/214 ms with identical SHA-256; 30-frame 1080p MP4 in 3.6 s; 128x128 benchmark 1.40 ms/frame release | GPU gradients/effects |
| HTML/CSS + text | 57 HTML tests + 16 text tests + bundled-font test; materialized nodes; gradients, shadows, transforms, and forced `:hover/:focus/:active` states | Overflow polish, inherited text shadows |
| Video/audio | 12 video tests + engine/CLI scene Video tests: FFmpeg encode/probe, MP4 decode, audio segment decode, WAV mixing, AAC mux; timeline overlay/mixing, 50 ms sync test; scene Video nodes decode per frame | Video-node audio, more codecs |
| Verification | 46 tests: SSIM/PSNR/pHash, checks, reports, contact sheets, evidence packs; CLI inspect against PNG/video references and `--evidence` | Video timeline sync checks |
| OTIO | 44 tests: rational time, tracks/clips/transitions/markers, round trips, `to_timeline`/`from_timeline` | Wider real-world fixture corpus |
| Plugins | 76 tests: manifests, registry, WASM host, native C ABI host, real cdylib fixture, signed index, marketplace client; CLI renders with a WASM effect | More entrypoint kinds, HTTP transport |
| Installer/update | 43 install tests + 18 update tests; GitHub Actions release `v0.1.1` (run 49527369753, SHA-256 `ad3e8bdd…`) publishes binary + checksum + matrix report; `install --github` verified, installed fresh, and upgraded v0.1.0 -> v0.1.1 without a token; clean `windows-latest` matrix 12/12 fresh install, idempotent reinstall, update, rollback, residue-free uninstall | Network update feed |
| Daemon | 7 tests: protocol, jobs, cancellation, loopback server; CLI lifecycle test | Real render executor coverage |
| 3D | 97 tests: import, PBR, skins, animations, normal/MR/occlusion/emissive maps, point/spot lights, primitives, CPU rasterizer, headless wgpu 3D (depth, base color, directional lighting), engine GPU routing with CPU fallback | Cross-layer per-pixel depth, GPU textures/lights |
| Schemas | 16 tests: 8 draft 2020-12 schemas, including evidence manifests, validated against real serializer output and negative fixtures; CLI envelopes validate at runtime | More report/schema fixtures |
| Resources | 50 tests: budget, admission, eviction, queueing, split plans, merge manifests; `resources` CLI test | Real hardware probe and renderer wiring |
| MCP bridge | 6 crate tests + CLI stdio test: initialize, tools/list, tools/call, errors, newline framing | Optional HTTP/SSE transport |
| CLI envelopes | Every JSON success/failure envelope is validated against the published schema at runtime; all 38 CLI integration tests pass | More negative schema fixtures |
| Conformance | 13 tests: 7 golden scenes/12 cases, 10k cache insertions, 1,000-frame repeat loop, 4×500 fuzz mutations, CPU benchmark; split merge byte-identical; 2-hour soak completed (`docs/soak-report.json`: 180,695 frames, 0 errors/mismatches, 31.86 MiB cache, 47.06 MiB RSS) | GPU golden hashes |
| Scope intake | User requirements tracked into M12-M17: concurrent folder sessions, HTML/CSS-only bridge, native Rust codecs, TTS/STT, release artifacts, and repository presentation | Remaining M14/M15/M16 work tracked above |
| Skills | Eight `SKILL.md` files under `skills/`, embedded by self-install | Real-world recipe tests |
| JavaScript | 18 runtime tests (sandbox, virtual clock, DOM, budgets) + engine scripting tests; `project run-script` CLI test; dirty-region render API | More DOM APIs |

### 2026-12-16

| Area | Evidence | Remaining |
| --- | --- | --- |
| Editor CLI (M21) | `tests/editor_cli.rs` and `tests/editor_cli_m21.rs`: 16 integration tests cover all command groups including masks, gradients, paths, color-adjust/glow effects, generic-bool animation, timeline fades/track mixer fields/transitions, rendered MP4 audio gain/pan/fade/solo behavior, HTML frame export, strict-session `invalid_state` for every command, containment, roundtrips, and deterministic JSON; workspace check and CLI/engine/scene/anim tests verified on Linux and Windows through the branch-only GitHub Actions workflow for ADR 0015 | Future engine primitives need additive CLI flags |

### 2026-12-17

| Area | Evidence | Remaining |
| --- | --- | --- |
| M23 engine/CLI/docs | ADR 0023 implementation and reconciliation on main; `tests/m23.rs` integration coverage (fonts/status/help, anchor/pivot/bounds/show sampling, text/gradient diagnostics, animation paths/modifiers/clips/shift/errors, render strict warnings/audio controls, split preview scaling, timeline audio, audio synth/analyze, capabilities flags); typography engine tests; updated eight skills + `docs/editor-cli.md`; main CI run 49970683143 and branch runs 49953613135/49968167096 green on Linux and Windows. | - |
| M24 codec primitives | `crates/ninocut-codec/src/{gif_codec,webp,mp3,flac,probe,media}.rs`; `tests/expanded_codec.rs`: GIF/WebP/MP3/FLAC roundtrips/determinism/limits/malformed input/probe metadata and AAC explicit bitrate; workflow run 49945075379 green on Linux + Windows. | - |
| M24 CLI/integration | `tests/m24.rs`, engine asset tests, codec commands, render `.gif`/`.webm`/`.webp` + `--dry-run`, bulk node/animation imports, `node query`, capabilities metadata; workflow run 49981744220 green on Linux + Windows. | - |
| M24 docs/skills/coverage | All eight skills + `skills/README.md`, `docs/editor-cli.md`, new `docs/codecs.md`, README, ROADMAP, CHANGELOG, SECURITY/security docs; `crates/ninocut-cli/tests/skills_coverage.rs` enforces exactly eight SKILL.md files, literal coverage of every implemented capability path, help notice/env docs, and capability flag metadata. | - |
| M25 codecs/CLI/docs | `crates/ninocut-codec/src/{jpeg,ogg,media,probe}.rs` + `tests/m25_codec.rs` (run 50016672445); CLI/engine commands, render JPEG, assets, `tests/m25.rs`, `skills_coverage.rs` (run 50031942132); eight updated skills with zero-trial playbook/capability index, `docs/codecs.md` exact JPEG/Ogg limits, `docs/editor-cli.md` text-measure warning shape/anchor formulas/codec labels/JPEG quality mapping, README, ROADMAP, CHANGELOG, security docs; main base CI 50020916525 green. | - |
| M26 codec backends | `tests/m26_video_codecs.rs`, `tests/m26_audio_codecs.rs`, `tests/m26_image_codecs.rs`, `tests/m26_gif_animation.rs`: VP8/AV1 IVF, HEVC Annex-B, ProRes MOV/profiles/alpha, Ogg Theora, WebP lossy/animated, JPEG CMYK/YCCK/L12/L16, Vorbis encode, multichannel Opus/Vorbis, Ogg multistream API, HE-AAC ADTS, MP3 CBR/VBR+gapless, extended FLAC; branch workflows 50060342542, 50064694190, 50062909990, 50071027495 green Linux+Windows. | - |
| M26 renderer/GPU/audio/fonts/assets | 2D GPU parity + partial dirty-region tests (Windows WARP exercised; Linux skips GPU runtime without adapter; run 50070689800), 3D GPU parity tests (run 50066352897), music arranger + mastering engine tests (run 50064605351), animated GIF/WebP engine/timeline playback (run 50084666277), persistent user font import/remove CLI tests (run 50063038223), GLIBC 2.35 + Debian 13 smoke (run 50059699270), official plugin suite tests/schema (run 50074574790); all green Linux+Windows. | - |
| M26 CLI surface | `tests/m26.rs`: `codec vp8|av1|hevc|prores|theora|heaac|mp3|flac|webp|ogg|convert` updates, `codec hardware`, `audio compose|instruments|master`, render all-format `--split` + `--mastering`, animated assets, capabilities updates; branch workflow 50121769329 green Linux+Windows including `skills_coverage.rs`. | - |
| M26 docs/skills | All eight skills + `skills/README.md` (exact 8 folders, literal M26 capability paths, animated assets/all-format split/mastering/GPU/3D/fonts/plugin suite), `docs/codecs.md`, `docs/editor-cli.md`, `docs/github-actions.md`, README (codecs/audio/GPU/fonts/MainFX/GLIBC 2.35), ROADMAP, CHANGELOG, SECURITY/security docs, codec crate README; verified through main CI. | - |

### 2026-12-18

| Area | Evidence | Remaining |
| --- | --- | --- |
| M27 plugin SDK v3 / ABI v2 | ADR 0029; docs/schemas run 50170678896, core run 50183535558, SDK run 50185379473, CLI run 50193370537 all Linux+Windows green; integration run 50196467435; main CI 50197564735 green incl. 2h soak; release 50214748278 published v1.5.0 with 6 assets and verified skills/SDK ZIPs; plugin manifest v3 typed/keyframed params/presets/inputs/output/skills, ABI v2 context/multi-input/temporal/rgba32f host, SDK v3 loops/functions/buffers/passes/math/noise/sampling, CLI `--effect-preset`/`--effect-input`/split effects/plugin skills/`plugin install-official`/installer prompt, docs+skills no-bundled-official-effects notice; v1.5.1 adds `html_parse` marker on built-in node effects. | Hardware codecs documented unavailable/unsupported (user-confirmed); DSL custom output dimensions not exposed in syntax. |
| M28 audio/state/node/output/codec/GPU docs+integration | ADRs 0030-0035; branch CI evidence codec 50280004219, render 50280779812 + ci.yml 50283151965, audio 50283946110, CLI 50299849335, state 50309987836, output-cli 50309163612, SDK 50291332734, node 50335034328, integration CI 50314237152 (Linux+Windows green); docs/schemas/skills/ADR README updated (v3 schema optional `effect.state_bytes`, audio ABI/DSL/CLI, persistent state, custom output dimensions, node plugin effects, codec render formats/assets/Ogg selection/FLAC 32-bit + hardware framework, GPU region/Linux lavapipe/3D counters, watcher Windows blocking-socket fix), workspace version 1.6.0. Final merged v1.6.0 tree verification is performed by the main CI/release workflow after merge. | No real hardware codec backend compiled (framework/probe/dispatch only); node plugin effects static-params/CPU-only with GPU→CPU fallback warning; Vorbis >2ch, HE-AAC v2/PS, M4A/MP4 HE-AAC not implemented; GPU 3D `fragments_written`/`triangles_culled` unavailable 0; unbounded nested 2D effect GPU scratch still full-target. |

| M29/M30/M31 node keyframes, GPU plugin path, 3D counters, Windows MF H.264/HEVC, HE-AAC M4A/MP4, metadata hotfix | ADR 0036/0037/0038; keyframes run 50362192764, GPU plugin 50360482865, M29 docs 50369733292, M29 integration 50373520795, Windows MF H.264 50378467411, metadata limit 50383959405, 3D counters 50384441632, vec4 keyframes 50385493941, Windows MF HEVC 50389812745, HE-AAC M4A/MP4 50391274073 (all Linux+Windows green); generic_vec2/vec3/vec4 channels + plugin_effect.<index>.<param> mapping, GPU bounded readback/upload host call keeping backend Gpu/no fallback, deterministic GPU triangles_culled (fragments_written honestly 0), optional Windows hardware-only H.264/HEVC MF backend with honest probe/fallback, HE-AAC v1 M4A/MP4 mux/probe/decode + CLI, 10 GiB metadata limit; main CI/release after merge. | Linux/AV1/VP9/audio hardware backends, remaining codec/audio profiles (Vorbis >2ch, HE-AAC v2/PS), complex/enum-name plugin param animation. |

This log records evidence, not milestone completion. A milestone is complete
only when its acceptance section says so.