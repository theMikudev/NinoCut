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
| WASM plugins (effect-only) | wasmtime with an empty-allowlist linker; `ninocut.plugin/v2` metadata validated (type `effect`, exactly one effect, typed float params); fixed `plugin.wasm` entrypoint containment and BLAKE3 checksum; memory, table, input/output, module, stack, and fuel limits. No native DLL or web plugins exist |
| Plugin marketplace | Explicit CLI GitHub HTTPS commands only (`plugin marketplace-refresh/info/versions/install/update`); GitHub contents API `sha` compared against the local cache before download; single-plugin repositories require `v<semver>` releases with `plugin.wasm`, while suite repositories (`ninocut.plugin-suite/v1`) require cached index `suite: true` (topics `NinoCut-suite` + `NinoCut-marketplace`), validated nested effect manifests/unique ids/assets, and `--plugin ID` with the named safe `.wasm` release asset; bounded downloads/timeouts; GitHub SHA-256 asset digest when present plus BLAKE3 verified before atomic install/update with rollback; cache lives under the install root. The maintainer-only hourly GitHub Action rebuilds the main `marketplace.json` from topic `NinoCut-marketplace` with 10 search requests/minute pagination (>=6s spacing), adding `suite` from topic `NinoCut-suite` and allowlisted `official` only for `theMikudev/NinoCut-MainFX` |
| glTF/GLB | Buffers/images resolved relative to the asset and forbidden from escaping it; typed errors for malformed data; no network URIs |
| OTIO | JSON validation, rational times, media policy rejects remote and parent-escaping targets |
| Session store | v3 session IDs are validated and required for every project/media/output command; one live session and one project per canonical folder via exclusive lock; durable state, snapshots, and watcher IPC live under `<folder>/.ninocut/`; project/state/snapshot writes are atomic temp+fsync+rename; paths must stay inside the session folder through lexical normalization and canonicalized ancestor checks; the watcher binds loopback with a random token and validates project documents before saving; stopping a session waits for a final save and never deletes its folder or project files; per-session adaptive limits validate sizes/modes and sample only local process/system metrics |
| Archives/install payloads | Manifest-driven copy with depth limits; uninstall deletes only manifest-listed paths |
| Native media codecs | Pure-Rust parsers for PNG/APNG, GIF, WebP, JPEG, AVI, MP4 (MJPEG/H.264/AAC/PCM), WebM/Matroska subset (VP9/Opus), WAV, MP3, FLAC, and Ogg (Opus encode/decode, Vorbis decode) with checked bounds, frame/pixel/sample/page limits, size caps, and typed errors; no FFmpeg, C/FFI codec, or network access. GIF/WebP/JPEG assets decode as first/still-frame images; MP3/FLAC/Ogg Opus/Vorbis decode only bounded PCM16 mono/stereo audio (Opus encode 48 kHz mono/stereo); `codec capabilities` reports limits and render outputs. GIF limits: <=4096 frames, <=16,777,216 pixels/frame or screen, <=256 MiB input/output. WebP: <=256 MiB input/output, <=16,384 px side, <=16,777,216 pixels, RGBA output <=256 MiB. JPEG: bounded dimensions, pixel count, and coded bytes (numeric limits in `codec capabilities`); grayscale expands to RGBA8. MP3: <=256 MiB coded, <=64,000,000 PCM samples. FLAC: <=256 MiB coded, <=32,000,000 PCM samples, PCM16 mono/stereo 8-96 kHz. Ogg: bounded pages/bytes/PCM samples (numeric limits in `codec capabilities`); unknown Ogg codecs and Vorbis encoding fail typed `unsupported`; `codec convert`/jpeg/ogg are session-contained and write atomically with no partial output on error. CLI media decode cap: 2 GiB per input; codec helper inputs bounded where the 256 MiB codec input cap applies |
| Marketplace index/payload | Main `marketplace.json` index schema-validated; plugin repo `marketplace.json` validated as `ninocut.plugin/v2` or `ninocut.plugin-suite/v1` before install/update (suite accepted only with cached index `suite: true`); release asset size-capped, GitHub digest SHA-256 (when provided) and BLAKE3 verified, WASM header checked, installed atomically |
| GitHub release install/update | Explicit opt-in `install --github OWNER/REPO` and `update`; HTTPS release metadata and asset; GitHub asset digest or same-release SHA-256 required before executing/installing the download; size limits; installed self-update schedules a separate updater helper instead of replacing the running executable; unsigned executable |
| Portable assets | Portable EXE loads the embedded OFL font from memory; all input/output media decoding (including PNG/APNG, GIF, WebP, JPEG, AVI, MP4, WebM, WAV, MP3, FLAC, and Ogg Opus/Vorbis) uses native Rust codecs with no external sidecar or FFmpeg; no network access |
| AI audio providers | Explicit `ai tts`/`ai stt` commands only; user-configured HTTP(S) endpoint, optional bearer key stored in the user config and redacted from reports; response size limits; no background access |
| Bundled AI inference | Explicit `runtime: "bundled"` providers only; installed model directory name validated, manifest schema/kind/runtime/identity checked, every manifest file path normalized and SHA-256 re-verified before loading; ONNX/safetensors bytes and WAV input are treated as untrusted with size caps (256 MiB audio, 64 KiB TTS text, 4 GiB per model file); pure-Rust tract/candle execution on CPU with no network, subprocess, or FFI (pinned tract-linalg 0.22.6 is vendored unmodified except for a row-stride guard in the x86_64 FMA 16x5 store path, with license notices preserved); Kokoro/Kitten graph rewrites and Parakeet ONNX proto normalization are applied only after exact pinned-layout checks (Kitten/Kokoro) or narrow optional-input normalization in memory; seeded random nodes keep TTS deterministic |
| AI model download | Explicit `ai models install` and `ai models install-preset`; curated presets carry immutable commit-revision URLs and pinned SHA-256 hashes (no metadata API needed), and `ai models resolve` requires a SHA-256 for every selected file; manifest files must use HTTP(S), are path-checked, streamed to staging files with a 4 GiB cap, verified incrementally by SHA-256, and atomically published; no background download |

## Resource limits

- WASM: bounded module/input/output/params size, memory, tables, stack, fuel.
- Plugin marketplace: bounded index/metadata/module download sizes, HTTP
  connect/total timeouts, cache under the install root, and hourly indexer
  search request/page caps with retry limits.
- Native codecs: GIF/WebP/JPEG/MP3/FLAC/Ogg bounds listed in the
  trust-boundary row (exact numeric limits reported by `codec capabilities`);
  Ogg page/byte/sample caps and JPEG dimension/pixel/byte caps; PNG/AVI decoded
  output <=1 GiB; H.264/VP9 <=100,000 frames; VP9/Opus/WebM streams <=512 MiB;
  CLI media inputs <=2 GiB (codec helper inputs <=256 MiB where applied).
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
- Plugins and project files are code/data from users; review third-party effect
  plugins before enabling them. All runtime plugins are sandboxed WASM; native
  DLL loading and web plugins are deliberately unsupported.
- No telemetry and no background network access. Network is used only by
  explicit commands: `install --github` and `update` (digest/checksum-verified
  release downloads), configured HTTP TTS/STT endpoints (`ai tts`/`ai stt`),
  SHA-256-verified model manifest/preset downloads (`ai models install`,
  `ai models install-preset`, `ai models resolve`), and explicit plugin
  marketplace GitHub commands (`plugin marketplace-refresh`,
  `marketplace-info`, `marketplace-versions`, `marketplace-install`,
  `marketplace-update`). The maintainer GitHub Action runs hourly only to
  rebuild `marketplace.json`. Bundled inference (`runtime: "bundled"`), local
  command providers, local plugin commands, and all other commands are offline.

Report a vulnerability privately to the maintainer rather than filing a public
issue with a working exploit.
