# Internal security audit

Date: 2026-12-15 (revised 2026-12-17 for M22 plugin marketplace/SDK; revised
2026-12-18 for M28 audio/state/node plugin effects, M29 node plugin effect
keyframes and GPU plugin effect path, codecs, and hardware framework)
Scope: repository source, CLI surface, plugins, install/update, daemon, native
media codecs, bundled offline AI inference, and font payloads. This is an
internal review, not an independent audit.

Revision: after the first v0.1.0 audit, the GitHub release install path and its
trust boundary are documented here, and the release evidence was rebuilt from
the 0.1.1 tree (soak harness 0d3e99e; test fix 0635dd0). The
`install --github` path was exercised against the public v0.1.0 release and
verified by SHA-256 before execution.

## Threat boundaries

- Project/scene JSON, HTML/CSS, glTF, OTIO, plugin manifests, and install
  payloads are untrusted input.
- The embedded JavaScript runtime was removed in M13 (ADR 0009); the
  `project run-script` command is a typed `not_implemented` stub.
- Plugins are effect-only, sandboxed WASM modules validated against
  `ninocut.plugin/v2` (ABI v1: float-only params, image-only) or
  `ninocut.plugin/v3` (optional `effect.media` `image`/`audio` default image;
  image ABI v2 with typed/animatable params, inputs, output, presets; audio ABI
  `ninocut.audio-effect/v1` with `process_audio`, interleaved f32 1-8 channels
  8000-192000 Hz, 96-byte context (including state fields at offsets 64/68/72)/
  32-byte result descriptor validation, finite samples, `max_audio_samples`
  default 16,000,000 valid 1..=64,000,000; audio manifests reject
  `effect.inputs` and ignore `effect.output`; bounded `SKILL.md` skills),
  each with `type: "effect"` and exactly one effect, and run in wasmtime with
  an empty-allowlist linker; only `env.ninocut_trace(i32,i32)` is linked;
  memory/table/module/input/total-input/output/params/state/stack/fuel limits
  apply. Optional persistent v3 state `effect.state_bytes` (max 1,048,576
  bytes) is per `WasmEffect` instance, zero-initialized on load, retained
  after image/audio calls returning guest status 0, cleared by `reset_state`, copied
  through guest `alloc` at context offsets 64/68/72 with a `fresh_zero` flag,
  allocated after inputs/params and freed before them in reverse order, and
  kept unchanged on non-zero guest status, host state/descriptor read failure,
  or trap (traps poison the instance); legacy v2 rejects state/media. Per-node plugin effects
  (ADR 0035/0036/0037) store additive scene `plugin_effects` (NodeId plugin
  id, JSON object params, enabled, padding finite 0..=1024 target pixels)
  managed by `node plugin-effect add/update/remove/list`; params can be
  keyframed through scene generic channels `plugin_effect.<index>.<param>`
  (generic scalar/bool/color/vec2/vec3/vec4; complex params and enum option
  names stay static; malformed/missing indices or params are ignored
  deterministically), and the plugin host compiles sampled params per frame
  (last JSON/bytes cached per plugin/node/effect) with invalid animated values
  failing render as typed errors naming node/plugin/param. Enabled attachments
  are validated/loaded through the sandboxed WASM plugin host (image effects
  only, RGBA8 same-size output, no inline keyframe objects/extra
  inputs/prev-next, typed errors with node id), applied on bounded node
  scratch regions, and cache one instance per plugin/node/effect across
  sequential frames without animated params resetting state. The GPU path
  reads back and uploads only the bounded scratch region around the host call
  and keeps `backend: "gpu"` with no `gpu_cpu_fallback` (WASM execution
  remains CPU-sandboxed; no full CPU fallback), and HTML export renders them
  as `effect.plugin` `raster_fallback` tiles with sampled animated params.
  Audio plugins add no ambient filesystem, network,
  process, clock, randomness, or capability grants; the CLI audio-effect
  conversion (`round(clamp(x,-1,1)*32767)` to PCM16 WAV) and render
  `--audio-effect-plugin` path (MP4/WebM with audio, applied once in the
  parent before normalize/mastering) keep session containment, atomic output,
  and typed errors. Native DLL plugins, web plugins, and plugin
  capability/permission grants were removed in M22.
- The plugin marketplace uses explicit GitHub HTTPS CLI commands. Refresh
  compares the main index Git blob `sha` against the local cache before
  downloading; single-plugin releases accept only `v<semver>` tags with a fixed
  `plugin.wasm` asset, while suite repositories (`ninocut.plugin-suite/v1`)
  are accepted only when the cached index entry has `suite: true` and use
  validated nested `ninocut.plugin/v2`/`v3` manifests plus safe per-plugin
  `.wasm` assets, optional safe relative `path`, and bounded skill files
  selected by `--plugin ID`; downloads are size-capped and verify the GitHub
  asset SHA-256 digest when present plus BLAKE3 before atomic install/update
  with rollback. `plugin install-official` is the explicit-network batch
  wrapper reusing the same verification; interactive install prompts once
  (`install --official-plugins`/`--no-official-plugins` control it). The hourly index workflow rebuilds
  `marketplace.json` from topic `NinoCut-marketplace` with 10 search
  requests/minute pacing and a 1000-result cap, adds `suite` from topic
  `NinoCut-suite`, and marks `official` only for the allowlisted canonical
  `theMikudev/NinoCut-MainFX` repository.
- Native codecs remain pure Rust with bounded inputs; the M28 render formats
  (`.mov` ProRes, `.ogv` Theora, `.ivf` VP8/AV1, `.hevc` Annex-B), FLAC 32-bit,
  Ogg `--stream`/`--serial` selection, HE-AAC v1 M4A/MP4 mux/probe/decode
  (explicit hierarchical SBR ASC, bounded oxideav raw-block decode, additive
  `audio_profile`), and new video asset extensions reuse
  the existing bounded codec decoders/encoders. The hardware codec framework
  (`ninocut-codec::hardware`) uses a deterministic cached probe and compile-time
  `HardwareBackend` registry; Linux registers only an unavailable placeholder,
  while Windows uses a target-specific `windows` 0.52 Media Foundation backend
  (`hardware_windows.rs`, `unsafe` isolated with SAFETY comments, balanced
  COM/MF init, hardware-only H.264/HEVC MFT enumeration excluding software MFTs,
  bounded Annex-B/NV12 processing, typed hardware-failure metadata and safe
  byte-identical software fallback). AV1/VP9/audio hardware operations are
  not wired; availability is never faked (`available:false` on hosted CI).
- The daemon and per-session watcher bind loopback only and require a random
  per-process token; both child tokens are handed over through environment
  variables instead of process arguments.
- Uninstall deletes only manifest-listed paths.
- Sessions require an active ID, enforce one live session/project per folder
  with an exclusive lock, keep durable state/snapshots under `<folder>/.ninocut`,
  write state atomically, validate project documents in the watcher, and enforce
  canonical folder containment for project, media, and output paths; stopping a
  session waits for a final save and never deletes the folder or project files.
- The engine has no telemetry, analytics, or automatic update feed. Explicit
  network paths are `install --github OWNER/REPO` and configured TTS/STT
  endpoints used by `ai tts`/`ai stt`. The installer path fetches GitHub
  release metadata and one asset over HTTPS, requires the GitHub asset digest
  or a same-release `.sha256` asset, and executes the downloaded installer.
  The checksum proves transport integrity, not that the release account was not
  compromised; the downloaded executable is not code-signed (code signing is
  waived by user decision; SHA-256 and matrix provenance are the trust path).
  Every other
  runtime asset is embedded and installed offline.
- The AI audio client sends one explicit request to the user-configured
  HTTP(S) endpoint and stores the optional bearer key only in the user config;
  `ai providers` reports `has_api_key`, never the key. `ai models install`
  downloads only user-supplied manifest files, verifies SHA-256, rejects
  traversal, and publishes atomically; curated presets resolve to immutable
  HuggingFace commit revisions as well as pinned SHA-256 hashes. No background
  requests run.
- Bundled AI inference runs only for explicit `runtime: "bundled"` providers.
  Before loading, the engine validates the model directory name, manifest
  schema/kind/runtime/identity, safe relative paths, and re-verifies the
  SHA-256 of every manifest file. Inference is executed through pure-Rust
  tract/candle on CPU with no network, subprocess, or FFI; tract-linalg 0.22.6
  is vendored with its license notices and a narrow x86_64 FMA 16x5 store
  row-stride fix; the Kokoro and
  Kitten ONNX graph rewrites are gated on exact pinned-layout validation,
  Parakeet ONNX protos are parsed in memory after normalization of trailing
  empty optional Pad inputs, and Kitten random nodes receive fixed seeds.
  Malformed model/WAV input is bounded and returns typed errors.

## Evidence

- `cargo test --workspace`: 851 tests pass (WASM host, native host/policy,
  path traversal, install/update/uninstall, schema validation).
- `cargo check --workspace --all-targets`: clean.
- Unsafe inventory: 4 unsafe blocks, all in Windows process launch
  (`process_launch.rs`), each with a `// SAFETY:` justification. Native plugin
  FFI and its test cdylib fixture were removed in M22; other crates use
  `#![forbid(unsafe_code)]` where applicable.
- Install matrix `docs/install-matrix-report.json`: 12/12 steps (fresh install,
  idempotent reinstall, update, failed-update rollback, residue-free uninstall).
  GitHub Actions `windows-latest` run 49512934088 reproduced 12/12 and a
  5-minute soak with 12,737 frames, 0 errors, and 0 determinism mismatches; the
  built binary reports `source_commit` 0b722f9 and `build_id` 49512934088-1,
  and the matrix report derives `source_commit` from that binary.
- Release `v0.1.1` (tag commit 21bad34, workflow 49527369753) publishes
  `ninocut.exe` with SHA-256 `ad3e8bdd…`, its checksum, and a matrix report
  whose `source_commit` and `executable_sha256` match the release asset.
- 2-hour soak `docs/soak-report.json`: completed, 180,695 frames, 0 errors,
  0 determinism mismatches, 31.86 MiB cache under the 32 MiB budget, 47.06 MiB
  peak RSS (harness commit 0d3e99e).
- The OFL font is embedded. Media codecs are native Rust (M14 removed the
  FFmpeg sidecar). Network access exists only in explicit commands: release
  install/update, configured HTTP AI providers, and SHA-256-verified model
  manifest/preset download/resolve. Bundled AI inference is offline.
- No credentials or secrets are stored in the repository.

## Findings

No critical or high-severity issue remains in the revised tree. The first audit
found two: the security record denied the GitHub download/execute path, and the
v0.1.0 tag did not match its release evidence. This revision documents the
network path and the v0.1.1 release process builds from the tagged tree with
`source_commit`/SHA-256 provenance.

Residual risks:

- Effect plugins execute in the WASM sandbox, but third-party shader logic can
  still consume CPU/fuel or produce unwanted visual output; install reviewed
  metadata/releases and check reported repository, tag, and checksums.
- AI model weights are downloaded from pinned upstream URLs and verified by
  SHA-256 before install and again at load time; they are not re-signed. tract
  and candle parse untrusted model bytes, so a panic or DoS bug in a parser
  would affect the process.
- `cargo audit` / `cargo deny` are not available in the offline toolchain, so a
  dependency advisory scan was not run.
- Session folder claims use an atomic exclusive lock with stale-lock recovery;
  project-pointer/state updates are serialized through the per-session watcher
  (or direct recovery save if the watcher is dead). Containment remains
  check-then-use against a symlink swap during a command; the documented model
  is one writer per session in a single-user installation. The watcher token is
  passed through the `NINOCUT_WATCHER_TOKEN` environment variable (not process
  arguments), written to the folder-scoped endpoint file, and guarded by
  ownership-checked endpoint publish/remove and verified stop paths.
- The daemon startup token is passed to the hidden child process through the
  `NINOCUT_DAEMON_TOKEN` environment variable (not process arguments) and is
  written atomically to the user-scoped endpoint file (0600, with newly created
  Unix parent directories 0700; Windows relies on user-profile ACLs). Same-user
  processes can still inspect environment blocks/endpoint files; accepted for
  the documented single-user loopback model. The per-session watcher token uses
  the same environment-variable handoff (`NINOCUT_WATCHER_TOKEN`) and
  folder-scoped endpoint file; its request reader is bounded (1 MiB, 1 s total
  deadline) with constant-time early token authentication.
- The `install --github` installer is executed without a code signature.
  The SHA-256 check catches corruption and tampering in transit, but a
  compromised GitHub release account or token could publish a matching
  checksum. Code signing is waived by user decision (2026-12-15); only an
  independent audit remains an external gate item.
- An independent security audit remains an external 1.0 gate item.