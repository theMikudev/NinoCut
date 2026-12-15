# AGENTS.md

**Engineering contract for everyone changing NinoCut - human or AI.**

Read this file before touching the repository. `ROADMAP.md` defines committed
scope, `ideas.md` defines the user-owned idea inbox in `ideas/`, and
`CHANGELOG.md` records user-visible changes. If an instruction here conflicts
with an explicit request from the user, ask for clarification instead of
guessing.

## 1. Project snapshot

NinoCut is a headless, AI-native video editor written in Rust. It uses a custom
GPU renderer, compiles HTML/CSS/JS into native scene objects, embeds glTF 3D,
and is driven entirely through a JSON-speaking CLI. The release is a portable,
self-contained Windows installation that can update and uninstall itself.

**Current phase: post-1.0 development.** The CLI, scene graph, animation data
model, CPU/GPU renderer, FFmpeg export, folder-scoped concurrent sessions,
checkpoints, plugin registry, installer/updater, verification metrics, OTIO,
glTF import/CPU 3D rasterization, HTML/CSS + text rendering, scene-to-HTML
export, timeline playback, WASM/native effects, marketplace client, bundled
fonts, JSON Schemas, resource governor, local daemon, native PNG/APNG/MJPEG
AVI/PCM WAV codec primitives, and an HTTP TTS/STT provider client exist with
automated tests.
The 1.0 gate is closed: clean Windows validation runs on GitHub-hosted runners,
context-free audits passed after fixes, and code signing is waived by user
decision (2026-12-15). A third-party audit remains optional. Partial
region re-render, multi-process split rendering with device-aware worker
assignment, and a bundled LGPL FFmpeg build are implemented. Boa was removed in
M13 (ADR 0009); FFmpeg remains until M14/ADR 0010 meets the replacement gates.
3D renders with its own depth buffer and then composites as a layer in 2D paint
order; 2D/HTML layers have no shared depth.

Always describe the real state. A feature with a warning path or a partial
subset is not "complete"; say which part is missing. Never claim unimplemented
functionality works.

## 2. Non-negotiable invariants

1. **Headless only.** No windowing, GUI toolkit, desktop compositor, or
   interactive timeline. Rendering targets offscreen surfaces. The separate
   `ideas/NinoCut Ideas.exe` inbox utility is the only windowed tool; it is not
   part of the engine.
2. **Rust-only runtime.** No Python, Node.js, JVM, or system codec installation.
   FFmpeg is the only bundled native sidecar and is used strictly for codec I/O.
3. **Self-contained and offline-first.** Every runtime asset - engine, FFmpeg,
   fonts, schemas, skills - lives inside the installation directory. First run
   must work without network access. Network is only used by explicit commands:
   `install --github OWNER/REPO` (checksum-verified release installer) and
   user-configured TTS/STT endpoints (`ai tts`, `ai stt`), and explicit
   model-manifest downloads (`ai models install`). There is no automatic update
   feed or background network access.
4. **Agent-first CLI.** Every capability is reachable from the CLI. `--json`
   output is a stable contract; stdout is never polluted by logs or progress.
5. **Determinism.** Frame indices are integers, time is rational, and the render
   path never reads the wall clock or unseeded randomness.
6. **Stable identity.** Scene objects have deterministic, stable IDs that do not
   depend on sibling order or hash-map iteration order.
7. **Portable lifecycle.** Default install under `%LOCALAPPDATA%\NinoCut`, custom
   `--path`, user-level PATH registration, no administrator requirement.
8. **Manifest-driven removal.** Uninstall deletes only files listed in the
   installation manifest. It never deletes arbitrary paths.
9. **No self-replacement.** A running executable never deletes or overwrites
   itself. A separate updater process performs swaps and rollback.
10. **Verifiable output.** A render feature is incomplete without inspection,
    frame export, and machine-readable reporting hooks.
11. **Least privilege.** Plugins have no ambient network, filesystem, or OS
    access. Capabilities are explicit and revocable. The embedded JavaScript
    runtime was removed in M13; `project run-script` is a typed stub.
12. **Licensing.** Bundled components keep their licenses. FFmpeg ships as an
    LGPL build with license and source-offer information. No automatic runtime
    downloads; `install --github`, configured AI audio endpoints, and explicit
    `ai models install` downloads are the opt-in exceptions.
13. **No telemetry by default.** No analytics, tracking, or hidden network calls.

## 3. ideas.md and ideas/ - user-owned idea intake

The rules live in `ideas.md`. The ideas themselves are one Markdown file per
idea in `ideas/`. The local interface is `ideas/NinoCut Ideas.exe`, a windowed
utility that owns its own loopback server. The NinoCut engine remains headless;
this utility is the documented exception to the no-window rule.

### Ownership

- `ideas/` belongs to the user. **Only the user creates ideas.** Agents never
  add feature ideas, wishlist items, or TODOs there.
- Agents never delete, rewrite, shorten, move, or reorder user text. Details and
  Why it matters are user-owned.
- Agents may update the `Status` and `Updated` metadata lines, replace the
  agent-owned `Triage` section, and append `- agent` entries to
  `Conversation`.
- Renaming a title does not rename the file. The file name is the stable ID.
- The app does not change status; only an agent does.
- **Never implement an unprocessed idea.** It must first be placed in
  `ROADMAP.md`.
- **Never silently drop an idea.** Every file ends as `accepted`,
  `needs clarification`, or `rejected`, with a reason.

### When to check

Read `ideas.md` and every `ideas/*.md`:

- at the start of every work session that touches NinoCut;
- before every work block longer than a few edits, and at least once per hour
  of active coding;
- after every batch of subagent results and before accepting their changes;
- before any roadmap, planning, technology, architecture, or milestone change;
- before claiming a milestone or the 1.0 gate is complete;
- whenever the user says they added, edited, or answered an idea;
- whenever the user asks what comes next.

Never implement a feature that conflicts with an unanswered or newly answered
idea without triaging it first. An answered question is re-triaged immediately,
before further coding. Post-1.0 ADRs (0009 HTML/CSS-only, 0010 native codecs,
0011 concurrent sessions) do not retroactively change the 1.0 implementation,
but no new work may contradict them.

The cadence is mandatory, not advisory: long coding sessions must pause at
these checkpoints even when the current milestone is unfinished. Record the
triage result in the idea file and report it.

### Triage procedure

For every idea whose status is `new`, or whose user text or conversation
changed since the last triage:

1. Read the idea and restate it internally in one sentence.
2. Check it against the invariants in section 2, the scope in `ROADMAP.md`, and
   existing milestones. Check for duplicates and conflicts.
3. Decide:
   - **Accepted:** add a concise deliverable to the matching milestone in
     `ROADMAP.md` (or to the post-1.0 backlog), set `Status: accepted`, update
     `Updated`, and replace `Triage` with a short note naming the milestone and
     placement.
   - **Needs clarification:** put exactly one focused question in `Triage`, set
     `Status: needs clarification`, update `Updated`, and do not change the
     roadmap yet. Write the question in the user's language.
   - **Rejected:** explain the conflict in `Triage`, set `Status: rejected`,
     and update `Updated`. Leave the original text intact.
4. If the user answered a question in `Conversation`, re-evaluate instead of
   asking again.
5. Report the triage result to the user in the final response: idea, decision,
   and destination.
6. Keep `ROADMAP.md`, `ideas.md`, the idea files, and `CHANGELOG.md`
   consistent.

### File format

Each idea is a plain Markdown file shaped like:

```md
# Idea: A short title

- Status: new
- Created: 2026-12-14T22:11:45+01:00
- Updated: 2026-12-14T22:11:45+01:00

## Details
## Why it matters
## Triage
## Conversation
```

Preserve the app's format and any sections you do not own. Append conversation
entries as `### YYYY-MM-DD HH:MM - agent`. `ideas.md` is the complete format
reference.

### The local app

- Runtime folder `ideas/` contains only `NinoCut Ideas.exe` and idea `.md`
  files. Do not add source files, build output, or logs there.
- The UI source is `tools/ideas-app/ui/index.html` and is embedded in the EXE.
- The app binds only to `127.0.0.1`, uses a per-session token, and writes
  Markdown through the local server. It never uses the network.
- Do not edit the EXE. Change the Rust source and rebuild.

Status values are `new`, `needs clarification`, `accepted`, and `rejected`.
Only the user may reopen a rejected idea; an agent may ask whether to reopen
when the user provides new context.

## 4. Repository map

| Path | Status | Responsibility |
| --- | --- | --- |
| `crates/ninocut-core` | present | Product constants, error model, build info, path helpers |
| `crates/ninocut-cli` | present | `ninocut` binary, CLI surface, JSON envelopes, capabilities |
| `crates/ninocut-engine` | present | Project/timeline format, asset resolution, display lists, scene mutation |
| `crates/ninocut-scene` | present | Scene graph, materials, stable IDs, snapshots |
| `crates/ninocut-anim` | present | Timeline, keyframes, easing, transitions, sampling |
| `crates/ninocut-render` | present | CPU reference rasterizer, headless wgpu renderer, PNG frames |
| `crates/ninocut-video` | present | FFmpeg sidecar encoding and media probing |
| `crates/ninocut-codec` | present | Native PNG/APNG/MJPEG AVI/MP4/PCM WAV primitives; H.264/AAC/WebM stay on FFmpeg |
| `crates/ninocut-audio-ai` | present | Capability-gated HTTP TTS/STT client, model manifest installer, and HuggingFace LFS resolver; local inference pending |
| `crates/ninocut-verify` | present | Technical checks, SSIM/PSNR/pHash, reports, contact sheets |
| `crates/ninocut-otio` | present | OpenTimelineIO import/export model |
| `crates/ninocut-install` | present | Portable manifest install, PATH, uninstall |
| `crates/ninocut-update` | present | Staged updates, rollback, updater helper |
| `crates/ninocut-plugins` | present | Manifests, local registry, WASM + native effect hosts, signed index, marketplace client |
| `crates/ninocut-resource` | present | Deterministic resource governor and multi-GPU split planner |
| `crates/ninocut-schemas` | present | Versioned JSON Schemas and structural validation |
| `crates/ninocut-mcp` | present | Minimal stdio MCP bridge (generic CLI tool) |
| `crates/ninocut-conformance` | present | Golden corpus, cache soak, importer fuzz, CPU benchmark |
| `docs/adr` | present | Architecture decision records |
| `docs/release-1.0.md` | present | Release gate matrix and external validation steps |
| `assets/fonts` | present | Bundled OFL Noto Sans font and license |
| `assets/ffmpeg` | present | Embedded LGPL FFmpeg zip, license, source/hash notes |
| `crates/ninocut-daemon` | present | Loopback protocol, job queue, daemon server |
| `crates/ninocut-3d` | present | glTF/GLB import, deterministic CPU rasterizer, optional headless wgpu 3D |
| `crates/ninocut-text` | present | Text shaping, layout, rasterization |
| `crates/ninocut-html` | present | HTML/CSS compiler and layout |
| `skills/` | present | Seven bundled agent skills for the CLI surface |
| `tools/ideas-app` | present | Local loopback server and embedded UI for the idea inbox |
| `ideas.md` | present | Rules for the user-owned idea inbox |
| `ideas/` | present | One Markdown file per idea plus `NinoCut Ideas.exe` |
`ninocut-core` must stay free of CLI, GPU, filesystem-mutating, and
platform-specific dependencies.

## 5. Build, test, and lint

```pwsh
cargo build --workspace
cargo check --workspace --all-targets
cargo test --workspace
cargo run -p ninocut-cli -- --help
cargo run -p ninocut-cli -- version --json
cargo build -p ideas-app
cargo test -p ideas-app -- --nocapture
```

The shipped inbox EXE is a release build copied into the runtime folder:

```pwsh
cargo build --release -p ideas-app
Copy-Item target\release\ideas-app.exe "ideas\NinoCut Ideas.exe" -Force
```

- Use the workspace's stable toolchain from `rust-toolchain.toml`. Do not change
  global toolchain, PATH, or cache settings.
- `rustfmt` and `clippy` are recommended development components. If a component
  is missing, report it; do not install it globally without explicit permission.
- Run `cargo clippy --workspace --all-targets -- -D warnings` when clippy is
  available.
- Tests must not require network access or a real Windows installation. Use
  temporary directories and environment injection.
- Any new crate must be added to the workspace and documented in the map above.

## 6. Coding standards

- Stable Rust, edition 2024, MSRV `1.85`.
- Prefer small, focused modules and crates. No cyclic dependencies.
- Library and runtime code returns typed errors. Do not use `unwrap()` or
  `expect()` outside tests; startup code may only use them for proven invariants.
- Never panic on untrusted input (project files, HTML, CSS, JS, glTF, plugins,
  archives, paths).
- `unsafe` is allowed only at FFI/plugin boundaries, must have a `// SAFETY:`
  justification, and needs tests around the boundary.
- Log through `tracing` to stderr or log files. Never print logs to stdout in
  JSON mode.
- Inject clocks, RNG seeds, and paths instead of reading globals inside logic.
  This is required for deterministic tests.
- Measure before optimizing. Hot render paths must avoid per-frame heap
  allocation and synchronizing GPU readbacks.
- New dependencies need a reason, a license check, and must be bundleable into
  the offline installation. No dependency on a system runtime or service.
- Keep diffs focused. Do not refactor unrelated code while implementing a
  milestone.

## 7. CLI and schema contract

Every command supports the global `--json` flag. In JSON mode, stdout contains
exactly one envelope:

```json
{
  "schema": "ninocut.cli/v1",
  "ok": true,
  "command": "version",
  "version": "1.0.0",
  "data": {}
}
```

Rules:

- Human-readable output is emitted only when `--json` is absent. Logs always
  go to stderr or log files, never to stdout.
- Errors use the same envelope with `"ok": false` and an `error` object containing
  `code` and `message`. Exit codes are fixed: `0` success, `2` usage,
  `10` not implemented, `20` not found, `30` invalid state, `40` I/O, `50`
  internal.
- `ninocut capabilities --json` is the authoritative command list. When a
  command becomes implemented, update the implemented set in
  `crates/ninocut-cli/src/main.rs`.
- Stub commands return `not_implemented`; they never return fake success.
- Within `ninocut.cli/v1`, schema changes are additive. Renames, removals, or
  changed meanings require a new schema version and documentation.
- Command and flag names are part of the public contract. Deprecate before
  renaming.

## 8. Rendering, scene, and web rules

- Frame indices are zero-based. Time is rational (`num`/`den`), never a float
  that accumulates error.
- Color: linear working space, premultiplied alpha internally, explicit sRGB
  output. Alpha semantics must be documented per export format.
- Determinism: fixed timesteps, stable iteration order, seeded RNG only, no
  wall-clock reads in scene evaluation or rendering.
- Render caches are keyed by content hash, renderer version, and environment
  fingerprint. Invalidation needs tests; stale frames are a release blocker.
- Every scene object has a stable ID. IDs must not depend on sibling order,
  pointer addresses, frame timing, or hash-map iteration.
- Scene schemas are versioned and migrated. Unknown fields are preserved where
  possible and reported where not.
- HTML/CSS support is a documented subset, not "the web". Unsupported properties
  produce diagnostics with selector and source position.
- Each visible HTML element maps to an individual scene object. Do not flatten
  elements unless producing an explicit cache artifact.
- glTF imports validate assets and report missing files, unsupported extensions,
  and invalid skin/mesh data with machine-readable references.
- Checkpoints capture scene state, asset hashes, and render settings together.

## 9. Portable installation, updates, and uninstall

- Default root: `%LOCALAPPDATA%\NinoCut`. `--path` selects a custom directory.
- Layout: `bin\`, `app\<version>\`, `config\`, `cache\`, `logs\`, `current.json`.
- PATH registration uses `HKCU\Environment` only. Never require administrator
  rights. Registration must be idempotent.
- The release EXE carries an embedded payload and manifest. Installation writes
  every required file; first run is offline.
- Updates are staged in a sibling directory. A separate updater process waits
  for the engine to exit, swaps the active version atomically, updates
  `current.json`, restarts the engine, and rolls back on failure.
- The running `ninocut.exe` must never delete or overwrite itself.
- Uninstall stops processes, removes the PATH entry, deletes only manifest-listed
  files, and verifies residue. `--keep-user-data` preserves configuration and
  user project data.
- Validate custom paths: refuse filesystem roots, existing unrelated
  directories, and paths outside the chosen install root.
- Installer and updater tests run in temporary directories and on clean VMs.

## 10. Plugins and security

- Plugin manifests declare ID, version, ABI, capabilities, permissions, entry
  points, license, checksum, and signature.
- WebAssembly (`wasmtime`) is the default plugin sandbox. Native plugins use a
  versioned C ABI and are opt-in.
- A plugin receives only the capabilities it declares. No ambient filesystem,
  network, or process access.
- Verify signatures and checksums before installation. Reject unsigned plugins
  unless the user explicitly allows local development plugins.
- Marketplace access is optional. Offline installation from a local file always
  works.
- Treat archives, project files, HTML/CSS/JS, glTF, fonts, and plugin payloads as
  untrusted input. Guard against path traversal and decompression bombs.
- OpenFX support is a research spike until the roadmap milestone defines its
  host boundary.

## 11. Testing and definition of done

Required test types as milestones land:

- unit tests for pure logic and parsers;
- CLI integration tests for JSON envelopes, exit codes, and capability discovery;
- golden-frame and determinism tests for rendering;
- schema validation for scenes, reports, checkpoints, and plugin manifests;
- installer/update/uninstall tests in temporary directories and clean VMs;
- importer fuzzing for HTML, CSS, JS, glTF, OTIO, and archives.

A change is done only when:

- `cargo test --workspace` passes;
- the build has no new warnings (and clippy passes when available);
- new CLI behavior is documented and machine-readable;
- errors use typed codes and the documented exit-code map;
- determinism, memory, and performance implications are considered;
- no runtime dependency or hidden network access was added;
- `CHANGELOG.md`, `ROADMAP.md`, README, schemas, and skills are updated where
  applicable;
- any new user idea has been triaged through `ideas.md` and `ideas/`;
- stubs and unimplemented paths remain clearly marked.

## 12. Documentation duties

- `CHANGELOG.md`: add user-visible changes under `[Unreleased]`. Do not rewrite
  released entries.
- `ROADMAP.md`: update milestone status and acceptance evidence. Do not silently
  expand scope.
- `README.md`: keep the CLI surface, layout, installation story, and status
  banner accurate.
- `AGENTS.md`: update when invariants, workflows, or contracts change.
- `ideas.md`: rules only; never add ideas there.
- `ideas/*.md`: update status, updated timestamp, triage, and agent replies
  only; never rewrite user text.
- Schemas and skills: update alongside the feature they describe.
- Documentation must distinguish implemented behavior from planned behavior.

## 13. Working agreements

- Do exactly the requested work. Ask before guessing when scope, intent, or a
  product decision is unclear.
- Do not change global toolchain, interpreter, locale, or cache defaults.
- Keep user projects and unrelated files untouched.
- Do not renumber or delete milestones to make room; extend the roadmap instead.
- Record significant technology choices as ADRs before implementation.
- No feature work without a roadmap milestone. If an idea is valuable but has
  no milestone, route it through the user's `ideas/` inbox (rules in
  `ideas.md`) instead of inventing scope.
- Report failures honestly, including missing tools and skipped checks.

## 14. Current command status

| Command | Status |
| --- | --- |
| `version`, `status`, `capabilities` | implemented; every JSON envelope is schema-validated before writing |
| `start`, `stop`, `logs` | implemented through the local daemon |
| `session start/list/show/stop` | implemented: folder-scoped concurrent sessions, stable IDs, `--session-id`, legacy session compatibility |
| `codec probe`, `codec apng`, `codec avi`, `codec frames`, `codec mp4` | implemented: native PNG/PNG-sequence/APNG/AVI/MP4/WAV detection, APNG encode/decode, MJPEG AVI encode/decode with PCM audio extraction, MJPEG/PCM MP4 muxing |
| `ai providers`, `ai tts`, `ai stt` | implemented for configured HTTP(S) endpoints and local `command` bridges (offline user-installed model CLIs) |
| `ai models list/install` | implemented: SHA-256-verified manifest downloads with atomic publish |
| `ai models resolve` | implemented: HuggingFace LFS SHA-256 manifest resolution; local inference pending |
| `project create/open/close` | implemented with a persisted session; folder containment when a session is selected |
| `project export-html` | implemented: deterministic, inert scene-to-HTML/CSS export with stable node IDs |
| `project materialize-html` | implemented: HTML boxes become addressable scene nodes |
| `project run-script` | removed runtime: parses the legacy command and returns typed `not_implemented` (use HTML/CSS and native presets) |
| `project add-node` | implemented: rect, ellipse, and text nodes from CLI flags |
| `project add-preset` | implemented: fade-in/out, slide-in, pop-in native animation clips |
| `project state` | implemented: force/clear deterministic `:hover`, `:focus`, `:active` styles |
| `project import-otio` | implemented: OTIO timelines convert, copy media, and save into the project |
| `render start` | implemented (PNG/MP4, scene or project, CPU/GPU, timeline clips, `--clip`, `--split` workers, audio mux, WASM effects) |
| `render stop/status` | forwarded to the daemon job queue |
| `capture` | implemented (PNG frame or range, timeline-aware) |
| `inspect` | implemented for frame/timeline metadata, PNG/video references, technical checks, and `--evidence` packs |
| `checkpoint create/list/restore/compare` | implemented as hash-verified scene snapshots |
| `plugin list/search/install/remove/enable/disable` | implemented for local directories |
| `plugin marketplace-refresh/search/install/publish` | implemented for signed indexes and local payload directories; no HTTP transport |
| WASM and native effect hosts | implemented; native loading is opt-in and in-process (not sandboxed) |
| `resources` | implemented: budget, optional real probe, snapshot, and deterministic split plan |
| `mcp` | implemented: stdio MCP bridge exposing a generic validated CLI tool |
| `install`, `uninstall` | implemented with manifest/PATH lifecycle; self-install embeds fonts, schemas, skills, and FFmpeg; `install --github` verifies and installs a GitHub release |
| `update` | implemented for local payloads and `--check`; network release feed pending |

When a command gains or loses functionality, update this table, the capability
set in `crates/ninocut-cli/src/main.rs`, `CHANGELOG.md`, and the relevant docs.