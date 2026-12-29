# Security model

NinoCut is local, offline-first software. The engine is headless and exposes no
network listener except loopback-only IPC for the daemon and per-session watcher,
each authenticated by a random per-process token stored in a user/folder-scoped
endpoint file. Both startup tokens are handed to hidden child processes through
environment variables (`NINOCUT_DAEMON_TOKEN` for the daemon,
`NINOCUT_WATCHER_TOKEN` for the session watcher) instead of process arguments;
the watcher rejects `--token` arguments without echoing values. Endpoints are
written atomically through a unique `create_new` temporary file; the daemon
endpoint uses mode 0600 on Unix (with newly created parent directories mode
0700), while Windows relies on the user-profile ACL plus
`create_new`/atomic rename.

## Trust boundaries

| Input | Handling |
| --- | --- |
| Project/scene JSON | Size/schema validation, asset paths must stay relative and inside the project, unknown fields preserved where safe; atomic project saves enforce the same 64 MiB cap before writing (typed `invalid_argument`, no file mutation) and use unique `create_new` temp + fsync/readback + rename; editor saves through `save_project`/`save_project_prepared` validate the active session before writing and, if the post-save watcher notification fails, atomically restore the exact original project bytes (or remove a newly created file when it was originally absent) only while the file still matches the bytes written, preserving concurrent external edits and reporting rollback/notification failures in the original typed error |
| HTML/CSS | Parsed as untrusted markup; unsupported constructs produce diagnostics, no network or file URLs are fetched |
| WASM plugins (effect-only) | wasmtime with an empty-allowlist linker; `ninocut.plugin/v2` (ABI `v1`, image-only) and `ninocut.plugin/v3` metadata validated (type `effect`, exactly one effect, optional `effect.media` `image`/`audio` default image, audio rejects inputs and ignores output, typed params/defaults/options/inputs/output/presets, safe skill paths); image ABI `v2` (`process_v2`) and audio ABI `ninocut.audio-effect/v1` (`process_audio`, optional only; interleaved f32 1-8 channels 8000-192000 Hz, context/result descriptor validation, output channels/frames/byte length/format, finite floats, `max_audio_samples` default 16,000,000 valid 1..=64,000,000; image custom output dimensions/bounds validated against manifest formats/dimensions and limits max_dimension 16384, max_output_bytes 256 MiB, width*height overflow); fixed `plugin.wasm` entrypoint containment and BLAKE3 checksum; memory, table, input/total-input/output/params/state/module, stack, and deterministic bounded per-call fuel limits (base 200,000,000 + 1024 per source pixel for image calls or 512 per interleaved audio sample, capped at `max_fuel` 2,000,000,000); v3 image input query builtins (`input_available`/`input_width`/`input_height`) read only descriptor availability/format/width/height and return false/0/0 for unavailable or data-role inputs; audio adds no ambient filesystem/network/process/clock/RNG or capability access. Optional persistent v3 state (`effect.state_bytes`, max 1 MiB / 1,048,576 bytes) is per instance, zero-initialized on load, retained after calls returning guest status 0 and host-reset via `reset_state`, addressed through ABI context offsets 64/68/72 with a fresh-zero flag, allocated/freed in reverse order, and left unchanged on non-zero guest status, host state/descriptor read failure, or trap (a trap poisons the instance); legacy v2 rejects state/media. Per-node plugin effects (`plugin_effects` scene field, `node plugin-effect` CLI) validate NodeId plugin ids, JSON object params (initial values plus per-frame animated values from `plugin_effect.<index>.<param>` scene generic scalar/bool/color/vec2/vec3/vec4 channels validated against manifest types/bounds), enabled flag, and padding 0..=1024 target pixels; they run through the sandboxed WASM plugin host on bounded per-node scratch regions, with the GPU path reading back and uploading only the bounded scratch region around the host call and keeping `backend: "gpu"` without `gpu_cpu_fallback` (no full CPU fallback; WASM execution remains CPU-sandboxed), reject audio/RGBA32F/resized output/missing inputs/inline keyframe objects, and HTML export marks them as `effect.plugin` raster fallback tiles. Plugin `SKILL.md` files are bounded (<=256 KiB each, <=1 MiB total, non-empty UTF-8) and copied only into the installed plugin directory and `--get-skills` output. Local registry operations reject pre-existing symbolic-link, junction, or reparse-point components from the selected registry root through `plugins`, staging, plugin, skill, asset, metadata, and entrypoint paths (checking each component and canonical containment) with typed `plugin.unsafe_path` before creating, writing, renaming, reading, or deleting; staging and writes use unique `create_new` temp files/directories with contained atomic rename and restore-on-failure rollback. Metadata-only listing still skips payload, skill-body, and asset-tree reads while rejecting linked root, `plugins`, plugin, metadata/record, and entrypoint paths. No native DLL or web plugins exist |
| Plugin marketplace | CLI GitHub HTTPS requests only (except loopback HTTP test mocks) while marketplace commands run (no background service): `plugin marketplace-refresh/info/versions/install/update`, `plugin search`, one-command official suite `plugin install-official`, and the installer prompt/flags `install --official-plugins`/`--no-official-plugins`; when a cache exists every command lazily checks freshness via local `schedule.json` and, when due, public Actions workflow runs `/repos/{owner}/{repo}/actions/workflows/plugin-marketplace.yml/runs?per_page=1` (bounded 256 KiB; 404/403/network/stale falls back to next UTC top-of-hour + 30 minutes; failures keep the local cache or the existing typed refresh hint); explicit `marketplace-refresh` bypasses the schedule and reports failures; GitHub contents API `sha` compared against the local cache before download; single-plugin repositories require `v<semver>` releases with `plugin.wasm`, while suite repositories (`ninocut.plugin-suite/v1`) require cached index `suite: true` (topics `NinoCut-suite` + `NinoCut-marketplace`), validated nested v2/v3 effect manifests/unique ids/assets/optional safe relative `path`, and `--plugin ID` with the named safe `.wasm` release asset; official batch install fetches the allowlisted suite manifest and releases once, reuses all verification, and skips already-matching installs; bounded downloads/timeouts; GitHub SHA-256 asset digest when present plus BLAKE3 verified before atomic install/update with rollback; cache lives under the install root. `NINOCUT_GITHUB_API_BASE`/`NINOCUT_GITHUB_RAW_BASE` overrides, contents `download_url`, and release asset `browser_download_url` values must be valid HTTPS URLs (plaintext HTTP only for loopback `localhost`, `127.0.0.1`, or `::1`) before any request is sent; redirects are followed manually up to 10 hops with every resolved `Location` validated the same way, and an HTTPS request is never allowed to downgrade to plaintext HTTP even to loopback. The maintainer-only hourly GitHub Action rebuilds the main `marketplace.json` from topic `NinoCut-marketplace` with 10 search requests/minute pagination (>=6s spacing), adding `suite` from topic `NinoCut-suite` and allowlisted `official` only for `theMikudev/NinoCut-MainFX` |
| glTF/GLB | Buffers/images resolved relative to the asset and forbidden from escaping it; typed errors for malformed data; no network URIs |
| OTIO | JSON validation, rational times, media policy rejects remote and parent-escaping targets |
| Session store | v3 session IDs are validated and required for every project/media/output command; one live session and one project per canonical folder via exclusive lock; durable state, snapshots, and watcher IPC live under `<folder>/.ninocut/`; project/state/snapshot/output writes use unique `create_new` temp files with fsync/readback and atomic rename; paths must stay inside the session folder through lexical normalization and canonicalized ancestor checks, and nested feedback/frame-evidence/session directories plus `.ninocut` metadata/snapshot directories and files reject existing symlink, junction, or reparse-point components with typed `invalid_state` before creating or writing; the watcher token is passed only via `NINOCUT_WATCHER_TOKEN`, the watcher verifies lock ownership before publishing/removing its endpoint, and liveness/ownership never treats a failed ping or unverified live PID as dead (stale recovery and `session stop` refuse live pids, stop verifies the recorded watcher command line before terminating and keeps the lock/index if it cannot verify or stop it); the watcher binds loopback with a random token, validates project documents before saving, and enforces bounded requests and early authentication (below); stopping a session waits for a final save and never deletes its folder or project files; per-session adaptive limits validate sizes/modes and sample only local process/system metrics |
| Archives/install payloads | Manifest-driven copy with depth limits; installer, updater, and uninstaller require a real canonical installation root and reject existing symlink, junction, or reparse-point components below the root before creating, writing, deleting, or renaming; payload entries and update destinations must be regular files/directories; atomic metadata and file writes use unique `create_new` temp files with fsync/readback and rename; manifest scans skip nested links and refuse linked root children without recording targets; uninstall deletes only manifest-listed paths and refuses linked parents/files/manifest instead of following them; residue scans do not descend links |
| Native media codecs | Pure-Rust parsers/encoders for PNG/APNG, GIF, WebP (lossless/lossy/animated), JPEG (CMYK/YCCK/L12/L16 decode), AVI, MP4/M4A (MJPEG/H.264/AAC-LC/HE-AAC v1/PCM, FLAC, ALAC, and Opus-in-MP4/M4A), WebM (VP9/AV1 with `V_AV1` `av1C` validation, optional Opus) and Matroska MKV (H.264/HEVC/AV1/VP9 with avcC/hvcC/av1C validation, optional AAC-LC/HE-AAC v1/Opus/FLAC with AudioSpecificConfig/OpusHead/STREAMINFO validation, parent CRC-32 value validation, lacing/encryption/subtitles rejected), VP8/AV1 IVF, HEVC Annex-B, ProRes MOV, Ogg Theora, WAV, MP3 (CBR/VBR + LAME gapless trim), FLAC (8/16/24/32-bit 1-8ch 8-192 kHz), HE-AAC v1 ADTS/M4A/MP4, Opus-in-MP4/M4A, and Ogg (Opus 1-8ch encode/decode, Vorbis mono/stereo encode + 1-8ch decode, multi-logical-stream API + CLI `codec ogg --stream/--serial`) with checked bounds, frame/pixel/sample/page limits, size caps, and typed errors; no FFmpeg, C codec library, or network access. The only `unsafe` code is isolated in `crates/ninocut-codec/src/av1_ffi.rs`, the SAFETY-justified FFI-boundary adapter around the pure-Rust `rav1d` AV1 decoder (single-threaded, 8-bit 4:2:0, bounded frame size/pixels). Multi-frame GIF/WebP asset maps store all frames/delays/loop metadata (bounded <=4096 frames, <=16M px/frame, <=256 MiB); `codec capabilities` reports limits, render outputs (`png/mp4/webm/mkv/gif/webp/jpg/jpeg/mov/ogv/ivf/hevc`), and `hardware_acceleration`. The pure-Rust `hardware` framework probe is deterministic/side-effect-free with a compile-time `HardwareBackend` registry, no system codec library/runtime loader/device side effects, optional H.264/HEVC dispatch returning `None` for byte-identical software fallback (hardware failures fall back safely), and reports available:false/supported:false with `backends`/`reason`/`software_codecs`/`extension_point` in CI; no hardware support is faked. GIF limits: <=4096 frames, <=16,777,216 pixels/frame or screen, <=256 MiB input/output. WebP: <=256 MiB input/output, <=16,384 px side, <=16,777,216 pixels, <=4096 animation frames, RGBA output <=256 MiB. JPEG: <=256 MiB input/output, <=16,384 px side, <=64 Mi pixels, RGBA output <=256 MiB. VP8/AV1 IVF: <=100000 frames, <=16384 side, <=64 Mi pixels/frame, <=512 MiB encoded, <=8 GiB decoded RGBA (`MAX_NATIVE_DECODED_BYTES`). HEVC/ProRes/Theora/H.264/AVI/VP9/WebM/Matroska video: <=100000 frames, <=16384 side, <=1 GiB bitstream/stream (Matroska <=512 MiB input/output/packet data, <=4M elements, <=64 Mi pixels, <=65,536 CodecPrivate, <=1M audio packets, <=64M decoded audio samples) (HEVC <=2M NALs; ProRes <=100k boxes/1M entries, single video track no audio; Theora <=2M pages, 4:2:0 decode only), <=8 GiB decoded RGBA shared native video budget. MP3: <=256 MiB coded, <=64,000,000 PCM samples. FLAC: <=256 MiB coded, <=32,000,000 PCM samples, 8/16/24/32-bit, 1-8 channels, 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz); 32-bit and >96 kHz use pure-Rust `rusty_flac`. HE-AAC ADTS/M4A/MP4: <=256 MiB coded, <=64,000,000 PCM samples, <=1,000,000 frames, mono/stereo, SBR 16-96 kHz (subject to `oxideav-aac` SBR band tables), bitrate 8..=192 kbps; M4A/MP4 use explicit hierarchical SBR ASC (AOT 5) and have no gapless edit-list trim; HE-AAC v2/PS unsupported. Opus-in-MP4/M4A: <=256 MiB coded/stream, <=64,000,000 PCM samples, <=1,000,000 MP4 samples, 48 kHz, 1-8 channels, mapping family 0/1, pre-skip 120, strict `Opus`/`dOps`/timescale/duration/chunk validation, no encryption/fragmented MP4, audio-only mux. Ogg: <=256 MiB, <=2,000,000 pages, <=1,000,000 packets, <=64 MiB packet, <=64,000,000 PCM samples, duration <=3600 s; unknown Ogg codecs fail typed `unsupported`; multi-stream API bounds each stream; CLI `--stream`/`--serial` selection is bounded by stream count. Codec commands are session-contained and write atomically with no partial output on error (hardware/inapplicable flags/unsupported profiles fail typed). CLI media decode cap: 2 GiB per input; codec helper inputs bounded where the 256 MiB codec input cap applies |
| Marketplace index/payload | Main `marketplace.json` index schema-validated; plugin repo `marketplace.json` validated as `ninocut.plugin/v2`, `ninocut.plugin/v3`, or `ninocut.plugin-suite/v1` before install/update (suite accepted only with cached index `suite: true`); plugin skills validated as safe relative paths and bounded UTF-8 payloads; marketplace/index/download URLs enforce HTTPS except loopback HTTP, reject invalid schemes/malformed URLs, and validate every redirect hop without HTTPS-to-HTTP downgrades; release asset size-capped, GitHub digest SHA-256 (when provided) and BLAKE3 verified, WASM header checked, installed atomically |
| User fonts | Global `font import`/`font remove` target only the persistent user font directory (`NINOCUT_USER_FONTS` or install-root `config/fonts`); import accepts only regular `.ttf`/`.otf`/`.ttc`/`.otc` files <=64 MiB (symlink/directory rejected), verifies OpenType faces/family names via the pure-Rust parser, rejects traversal/reserved/control names and unsupported extensions, and writes atomically (temp sibling + fsync + rename); remove accepts one safe basename or unambiguous stem and refuses symlinks/directories/traversal; `NINOCUT_FONTS` override excludes user fonts |
| Rendering/GPU | 2D/3D GPU runs headless wgpu (Vulkan/DX12) with bounded target size, <=64 masks per layer, bounded data textures for gradient stops/path segments/masks, and explicit `gpu_cpu_fallback`/`gpu_3d_fallback`/`gpu_3d_unavailable` warnings instead of silent degradation; CPU/GPU outputs are deterministic per fixed adapter/driver; GPU runtime tests skip locally when no adapter exists (and fail loudly when `NINOCUT_REQUIRE_GPU=1`), exercise Windows WARP and Linux Mesa lavapipe software Vulkan in CI with dedicated required-adapter smoke tests. Node plugin effects on the GPU path read back and upload only the bounded per-node scratch region around the sandboxed WASM host call (no full CPU fallback; WASM execution stays CPU-sandboxed), and region renders keep that bounded path. Adjustment layers are validated childless group nodes and composite lower siblings through the same bounded offscreen group path (conservative full-target dirty bounds; HTML export marks them unsupported). Partial dirty rendering clamps dirty rects, GPU renders region-sized resources/readback with bounded effect scratch (nested unbounded effect groups remain full-target scratch), falls back with `partial_render_fallback` on invalid/out-of-bounds regions, and never caches partial results; GPU 3D occlusion-derived `triangles_rasterized`, shared deterministic `triangles_clipped`, and deterministic `triangles_culled` (clip/projection classifier plus per-triangle occlusion queries, CPU parity) are real, while `fragments_written` stays 0 as an explicitly unavailable counter (DX12/WARP lacks pipeline statistics; occlusion queries are boolean only) |
| GitHub release install/update | Explicit opt-in `install --github OWNER/REPO` and `update`; HTTPS release metadata and asset; GitHub asset digest or same-release SHA-256 required before executing/installing the download; size limits; installed self-update schedules a separate updater helper instead of replacing the running executable; unsigned executable |
| Linux portability | Linux release builds are produced on Ubuntu 22.04 and must pass `scripts/check-glibc-compat.sh` (max required `GLIBC_2.35`, rejects `GLIBC_PRIVATE`); `.deb` metadata declares `libc6 (>= 2.35)`; CI/release smoke-test the portable binary and installed `.deb` in `debian:13-slim` |
| Portable assets | Portable EXE loads the embedded OFL font from memory; all input/output media decoding (including PNG/APNG, GIF, WebP, JPEG, AVI, MP4, WebM, VP8/AV1, HEVC, ProRes, Ogg Theora, WAV, MP3, FLAC, HE-AAC ADTS/M4A/MP4, Opus-in-MP4/M4A, and Ogg Opus/Vorbis) uses native Rust codecs with no external sidecar or FFmpeg; no network access |
| AI audio providers | Explicit `ai tts`/`ai stt` commands only; user-configured HTTP(S) endpoint, optional bearer key stored in the user config and redacted from reports; bearer keys are sent only over HTTPS except loopback HTTP endpoints (a plaintext non-loopback endpoint with a key fails typed `invalid_config` before any request); response size limits; no background access |
| Bundled AI inference | Explicit `runtime: "bundled"` providers only; installed model directory name validated, manifest schema/kind/runtime/identity checked, every manifest file path normalized and SHA-256 re-verified before loading; ONNX/safetensors bytes and WAV input are treated as untrusted with size caps (256 MiB audio, 64 KiB TTS text, 4 GiB per model file); pure-Rust tract/candle execution on CPU with no network, subprocess, or FFI (pinned tract-linalg 0.22.6 is vendored unmodified except for a row-stride guard in the x86_64 FMA 16x5 store path, with license notices preserved); Kokoro/Kitten graph rewrites and Parakeet ONNX proto normalization are applied only after exact pinned-layout checks (Kitten/Kokoro) or narrow optional-input normalization in memory; seeded random nodes keep TTS deterministic |
| AI model download | Explicit `ai models install` and `ai models install-preset`; curated presets carry immutable commit-revision URLs and pinned SHA-256 hashes (no metadata API needed), and `ai models resolve` requires a SHA-256 for every selected file; manifest files must use HTTP(S), are path-checked, streamed to staging files with a 4 GiB cap, verified incrementally by SHA-256, and atomically published; HuggingFace metadata endpoints reject invalid schemes/hosts/ports/userinfo/query/fragment/whitespace/backslashes, and `HF_TOKEN` bearer authorization is sent only over HTTPS except loopback HTTP endpoints (a plaintext non-loopback endpoint with `HF_TOKEN` fails typed `invalid_config` before any request; tokens containing whitespace/control characters are rejected); no background download |

## Resource limits

- WASM: bounded module/input/total-input/output/params size, input count
  (max 16), dimensions, memory, tables, stack, and deterministic bounded
  per-call fuel (ABI v2 defaults: memory 256 MiB, input 64 MiB, total inputs
  256 MiB, output 256 MiB, params 1 MiB, dimension 16384; fuel base
  200,000,000 + 1024 per source pixel for image calls or 512 per interleaved
  audio sample, clamped to `max_fuel` 2,000,000,000, with
  `fuel_per_pixel`/`fuel_per_audio_sample` configurable and 0 disabling
  scaling; `fuel_exhausted` reports the effective budget; v1 uses the same
  bounded fuel formula and otherwise unchanged limits; audio adds
  `max_audio_samples` default 16,000,000 valid 1..=64,000,000, 1-8 channels,
  8000-192000 Hz; optional persistent state `effect.state_bytes` max
  1,048,576 bytes per instance). Plugin skill files are bounded <=256 KiB each / <=1 MiB
  per plugin and copied only from validated safe relative paths. Node plugin
  effect padding is finite 0..=1024 target pixels; initial JSON params and
  per-frame animated param values from scene generic channels are validated
  against declared manifest types/bounds with typed errors (complex params and
  inline keyframe objects remain static/rejected; malformed or missing channel
  indices/params are ignored deterministically).
- Plugin marketplace: bounded index/metadata/module download sizes (repository
  metadata/suite manifests up to 10 GiB, index 4 MiB, contents API 256 KiB,
  Actions workflow runs API 256 KiB, schedule state 16 KiB, release API 4 MiB,
  plugin WASM size-capped), marketplace URLs <=2048 bytes, at most 10
  validated redirects per request, HTTP
  connect/total timeouts, cache under the install root, and hourly indexer
  search request/page caps with retry limits; `plugin install-official` uses
  the same bounded fetches/verification and command-only network access.
- Native codecs: GIF/WebP/JPEG/MP3/FLAC/HE-AAC/Ogg/VP8/AV1/HEVC/ProRes/
  Theora bounds listed in the trust-boundary row (exact numeric limits reported
  by `codec capabilities`); Ogg page/byte/sample caps, HE-AAC frame/PCM caps,
  and JPEG/WebP dimension/pixel/byte caps; PNG decoded output <=1 GiB; AVI and native video decoded RGBA <=8 GiB (shared `MAX_NATIVE_DECODED_BYTES`);
  H.264/VP9/VP8/AV1/HEVC/ProRes/Theora <=100,000 frames; VP9/Opus/WebM
  streams <=512 MiB; VP8/AV1 encoded <=512 MiB; CLI media inputs <=2 GiB
  (codec helper inputs <=256 MiB where applied); animated image assets <=4096
  frames / 16M px per frame / 256 MiB RGBA; user fonts <=64 MiB per file.
- GPU/rendering/audio: headless GPU resource limits are checked before
  allocation and explicit fallback warnings are emitted; frame cache default
  256 MiB; audio buffers bounded by the engine's PCM sample caps and mastering
  validation ranges (ceiling -20..=0 dBFS, lookahead <=50 ms, crossovers below
  Nyquist, finite sample sanitization); music scores <=120 s, <=64 tracks,
  <=100,000 notes.
- Frame cache: bounded LRU (default 256 MiB; conformance work adds a configurable
  budget).
- Sessions: adaptive auto limits sample process/system RAM and CPU, keep a
  minimum allocation floor, evict cache under pressure, and throttle frame
  pacing; `--no-limit` disables throttling and eviction, `--limit-ram` sets a
  fixed ceiling.
- Session watcher IPC: loopback-only, newline-delimited requests capped at 1 MiB with a 1 s total read deadline, at most 32 accepts per watcher tick, and constant-time token verification through a minimal token probe before full request parsing/dispatch; token errors never echo values.
- Governor: CPU/RAM/GPU admission, queueing, throttling, bounded cache.
- Daemon IPC: at most 32 concurrent connections (excess connections closed),
  requests capped at 1 MiB, a 3 s total read deadline (polled while waiting so
  shutdown is not blocked) and 5 s response write timeout before parsing or
  authentication; a slow unauthenticated client therefore cannot block other
  requests, status, render-stop, or shutdown. Each connection is handled on its
  own bounded worker thread. Project-open and render-start requests validate an
  optional `session_id` against the live session discovery index and folder
  lock, then canonically resolve and contain project/output paths within that
  session folder (or the daemon workspace when no session is selected); invalid,
  unknown, mismatched, or escaping requests are rejected with typed daemon
  error responses carrying stable `error_code` values. Only one render job can
  be active, stopping signals cancellation, shutdown joins the worker, and a new
  job cannot start until the previous worker has exited.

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
  `ai models install-preset`, `ai models resolve`), and plugin marketplace
  GitHub commands (`plugin marketplace-refresh`, `plugin search`,
  `marketplace-info`, `marketplace-versions`, `marketplace-install`,
  `marketplace-update`, `plugin install-official`), which lazily check cached
  index freshness when due (using the public Actions workflow run or the local
  hourly schedule) without background access. The maintainer GitHub Action
  runs hourly only to rebuild `marketplace.json`. Bundled inference
  (`runtime: "bundled"`), local
  command providers, local plugin commands, and all other commands are offline.
- Hardware codec acceleration is optional and platform-scoped. The default
  Linux build has only the unavailable placeholder; Windows adds a
  target-specific `windows` 0.52 Media Foundation backend
  (`hardware_windows.rs`, all `unsafe` FFI/COM isolated with SAFETY comments,
  balanced COM/MF init, cached hardware-only H.264/HEVC MFT probe using
  `MFT_ENUM_FLAG_HARDWARE`, software MFTs excluded, bounded inputs/outputs and
  safe byte-identical software fallback on any failure). `codec hardware`/
  `codec capabilities` honestly report `available:false`/`supported:false` when
  no hardware MFT is present (including hosted CI); real hardware execution is
  not claimed without a hardware MFT.
  Hardware GPU acceleration is optional (wgpu, including Linux software
  Vulkan/lavapipe in CI) with the CPU reference always available.

Report a vulnerability privately to the maintainer rather than filing a public
issue with a working exploit.
