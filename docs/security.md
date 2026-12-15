# Security model

NinoCut is local, offline-first software. The engine is headless and exposes no
network listener except the loopback daemon, which requires a per-session token.

## Trust boundaries

| Input | Handling |
| --- | --- |
| Project/scene JSON | Size/schema validation, asset paths must stay relative and inside the project, unknown fields preserved where safe |
| HTML/CSS | Parsed as untrusted markup; unsupported constructs produce diagnostics, no network or file URLs are fetched |
| WASM plugins | wasmtime with an empty-allowlist linker; manifest/capability/permission/checksum checks; memory, table, input/output, module, stack, and fuel limits |
| Native plugins | Opt-in, in-process, **not sandboxed**; entrypoint containment and BLAKE3 checksum are enforced, but a crashing plugin can crash the host |
| glTF/GLB | Buffers/images resolved relative to the asset and forbidden from escaping it; typed errors for malformed data; no network URIs |
| OTIO | JSON validation, rational times, media policy rejects remote and parent-escaping targets |
| Session store | v2 session IDs are validated; records are written atomically; project/output paths must stay inside the session folder through lexical normalization and canonicalized ancestor checks; stopping a session never deletes its folder |
| Archives/install payloads | Manifest-driven copy with depth limits; uninstall deletes only manifest-listed paths |
| Marketplace index/payload | Ed25519 signature per record, locally configured trust keys, BLAKE3 payload verification before any install |
| GitHub release install | Explicit opt-in `install --github OWNER/REPO`; HTTPS release metadata and asset; GitHub digest or same-release SHA-256 required before executing the downloaded installer; unsigned executable |
| AI audio providers | Explicit `ai tts`/`ai stt` commands only; user-configured HTTP(S) endpoint, optional bearer key stored in the user config and redacted from reports; response size limits; no background access |
| AI model download | Explicit `ai models install`; manifest files must use HTTP(S), are SHA-256 verified, path-checked, size-limited, staged, and atomically published; no background download |

## Resource limits

- WASM: bounded module/input/output/params size, memory, tables, stack, fuel.
- Native: library/input/output/params/dimension/instance budgets.
- JavaScript: source, operations, console, timers, events, microtasks, result
  size, loop/recursion/stack.
- Frame cache: bounded LRU (default 256 MiB; conformance work adds a configurable
  budget).
- Governor: CPU/RAM/GPU admission, queueing, throttling, bounded cache.

## Deliberate non-goals

- The daemon is not exposed beyond loopback and is not authenticated for
  multi-user machines; run it in a single-user context.
- Plugins and project files are code/data from users; review third-party plugins
  before enabling native ones.
- No telemetry and no automatic update feed. Network is used only by explicit
  commands: `install --github` (checksum-verified installer), configured
  TTS/STT endpoints (`ai tts`/`ai stt`), and SHA-256-verified model manifest
  downloads (`ai models install`). Everything else is offline or embedded.

Report a vulnerability privately to the maintainer rather than filing a public
issue with a working exploit.
