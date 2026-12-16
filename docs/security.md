# Security model

NinoCut is local, offline-first software. The engine is headless and exposes no
network listener except loopback-only IPC for the daemon and per-session watcher,
each authenticated by a random per-process token stored in a user/folder-scoped
endpoint file.

## Trust boundaries

| Input | Handling |
| --- | --- |
| Project/scene JSON | Size/schema validation, asset paths must stay relative and inside the project, unknown fields preserved where safe |
| HTML/CSS | Parsed as untrusted markup; unsupported constructs produce diagnostics, no network or file URLs are fetched |
| WASM plugins | wasmtime with an empty-allowlist linker; manifest/capability/permission/checksum checks; memory, table, input/output, module, stack, and fuel limits |
| Native plugins | Opt-in, in-process, **not sandboxed**; entrypoint containment and BLAKE3 checksum are enforced, but a crashing plugin can crash the host |
| glTF/GLB | Buffers/images resolved relative to the asset and forbidden from escaping it; typed errors for malformed data; no network URIs |
| OTIO | JSON validation, rational times, media policy rejects remote and parent-escaping targets |
| Session store | v3 session IDs are validated and required for every project/media/output command; one live session and one project per canonical folder via exclusive lock; durable state, snapshots, and watcher IPC live under `<folder>/.ninocut/`; project/state/snapshot writes are atomic temp+fsync+rename; paths must stay inside the session folder through lexical normalization and canonicalized ancestor checks; the watcher binds loopback with a random token and validates project documents before saving; stopping a session waits for a final save and never deletes its folder or project files; per-session adaptive limits validate sizes/modes and sample only local process/system metrics |
| Archives/install payloads | Manifest-driven copy with depth limits; uninstall deletes only manifest-listed paths; media inputs are parsed by native codec parsers with checked bounds, depth/iteration limits, size caps, and typed errors |
| Marketplace index/payload | Ed25519 signature per record, locally configured trust keys, BLAKE3 payload verification before any install |
| GitHub release install/update | Explicit opt-in `install --github OWNER/REPO` and `update`; HTTPS release metadata and asset; GitHub asset digest or same-release SHA-256 required before executing/installing the download; size limits; installed self-update schedules a separate updater helper instead of replacing the running executable; unsigned executable |
| Portable assets | Portable EXE loads the embedded OFL font from memory; all input/output media decoding uses native Rust codecs with no external sidecar; no network access |
| AI audio providers | Explicit `ai tts`/`ai stt` commands only; user-configured HTTP(S) endpoint, optional bearer key stored in the user config and redacted from reports; response size limits; no background access |
| Bundled AI inference | Explicit `runtime: "bundled"` providers only; installed model directory name validated, manifest schema/kind/runtime/identity checked, every manifest file path normalized and SHA-256 re-verified before loading; ONNX/safetensors bytes and WAV input are treated as untrusted with size caps (256 MiB audio, 64 KiB TTS text, 4 GiB per model file); pure-Rust tract/candle execution on CPU with no network, subprocess, or FFI (pinned tract-linalg 0.22.6 is vendored unmodified except for a row-stride guard in the x86_64 FMA 16x5 store path, with license notices preserved); Kokoro/Kitten graph rewrites and Parakeet ONNX proto normalization are applied only after exact pinned-layout checks (Kitten/Kokoro) or narrow optional-input normalization in memory; seeded random nodes keep TTS deterministic |
| AI model download | Explicit `ai models install` and `ai models install-preset`; curated presets carry immutable commit-revision URLs and pinned SHA-256 hashes (no metadata API needed), and `ai models resolve` requires a SHA-256 for every selected file; manifest files must use HTTP(S), are path-checked, streamed to staging files with a 4 GiB cap, verified incrementally by SHA-256, and atomically published; no background download |

## Resource limits

- WASM: bounded module/input/output/params size, memory, tables, stack, fuel.
- Native: library/input/output/params/dimension/instance budgets.
- JavaScript: source, operations, console, timers, events, microtasks, result
  size, loop/recursion/stack.
- Frame cache: bounded LRU (default 256 MiB; conformance work adds a configurable
  budget).
- Sessions: adaptive auto limits sample process/system RAM and CPU, keep a
  minimum allocation floor, evict cache under pressure, and throttle frame
  pacing; `--no-limit` disables throttling and eviction, `--limit-ram` sets a
  fixed ceiling.
- Governor: CPU/RAM/GPU admission, queueing, throttling, bounded cache.

## Deliberate non-goals

- The daemon is not exposed beyond loopback and is not authenticated for
  multi-user machines; run it in a single-user context.
- Plugins and project files are code/data from users; review third-party plugins
  before enabling native ones.
- No telemetry and no background network access. Network is used only by
  explicit commands: `install --github` and `update` (digest/checksum-verified
  release downloads), configured HTTP TTS/STT endpoints (`ai tts`/`ai stt`),
  and SHA-256-verified model manifest/preset downloads (`ai models install`,
  `ai models install-preset`, `ai models resolve`). Bundled inference
  (`runtime: "bundled"`), local command providers, and all other commands are
  offline.

Report a vulnerability privately to the maintainer rather than filing a public
issue with a working exploit.
