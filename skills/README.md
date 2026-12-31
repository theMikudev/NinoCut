# NinoCut Skills

Bundled agent skills for driving NinoCut through its headless, deterministic
JSON CLI. They describe the current implementation honestly, including
warnings and limits. Start with `editor-cli`: it is the compact authoritative
manual for authoring, animating, codecs, rendering, inspecting, and debugging.

Exactly eight skill folders ship, each with one `SKILL.md`:

| Skill | Use |
| --- | --- |
| `editor-cli` | Authoritative manual + zero-trial playbook: first commands, copy-paste workflow, decision trees, exact error/exit-code table, sessions/discovery and `capabilities --json [COMMAND]` flags metadata, nodes including bulk `node import`/`node query` and per-node `node plugin-effect add/update/remove/list`, anchor/pivot, text/fonts/user `font import`/`font remove`/`font list`/`text measure`, paths, animation paths/easing/modifiers/`animation evaluate` and bulk imports, M28 codecs (VP8/AV1/HEVC/ProRes/Theora/HE-AAC/WebP/MP3/FLAC-32/Ogg/Vorbis/music/mastering) + M35 DNxHD/DNxHR MOV (`codec dnx`) + MXF VC-3/PCM (`codec mxf`) + raw APV (`codec apv`) + raw MPEG-2/MPEG-1 video decode-only v1 (`.m2v`/`.mpv`/`.m1v`, `codec probe`/`codec frames`, `video_mpeg2`/`video_mpeg1` assets, no encoder) + `codec hardware` + raw AC-3/E-AC-3 decode-only v1, raw WavPack decode-only v1, JPEG 2000 decode + deterministic lossless JP2/J2K encode v1, persistent plugin state/custom output, audio effect plugins (`audio.effect`/render flags), animated GIF/WebP assets, render formats/`--dry-run`/all-format split/`--mastering`/GPU parity, validation, contact sheets, errors/pitfalls/recipes, performance/cache/limiter |
| `video-creation` | End-to-end edit workflow: project -> assets (animated GIF/WebP, raw MPEG-2/MPEG-1 decode-only v1, raw AC-3/E-AC-3 decode-only v1, raw WavPack decode-only v1, JPEG 2000 decode + deterministic lossless JP2/J2K encode v1) -> nodes/text/user fonts -> animation/evaluate -> music/mastering -> validate -> dry-run/inspect -> strict render (split all formats, mastering) -> verify, with full M26 codecs |
| `rendering` | PNG/JPEG/MP4/WebM/GIF/WebP rendering, backends (full 2D GPU parity), quality/bitrate/encoding presets, strict warnings, linear normalization + dynamic mastering, all-format split workers, animated assets, fonts/user fonts/font list/text measure, performance/partial-region table, frame cache, limiter |
| `html-scenes` | HTML/CSS authoring subset, forced interaction states, materialize, inert HTML frame export with parity metadata, M26 render/codec/GPU facts |
| `motion-graphics` | Native 2D motion graphics: anchors, keyframes, easing aliases, channel modifiers, animation evaluation, stagger/duplicate/shift helpers, bulk animation JSON, M26 codec/assets/render/GPU facts, linear-light warning |
| `3d-scenes` | glTF/GLB import, CLI Mesh3D nodes, first-animation playback, full 3D GPU parity (PBR textures/lights/depth/skinning), renderer fallback warnings, M26 codec/render facts, and composition limits |
| `visual-inspection` | Frame/timeline metadata, sampled values (`--values` and `animation evaluate`), node bounds/query, font list/text measure/user fonts, codec probe `info`/capabilities/hardware, music/mastering reports, reference SSIM/PSNR/pHash, storyboard contact sheets (`--sheet`), evidence packs, audio/timeline stats (Ogg/HE-AAC/extended FLAC aware), checkpoints |
| `plugin-usage` | Effect-only WASM plugin marketplace, official MainFX suite + `--plugin` install, local registry, SDK/DSL workflow (image/audio/persistent state/custom output), node plugin effects, and publishing rules |

Repository-level codec formats, encode/decode matrix, limits, and render/asset
support are summarized in `docs/codecs.md`; the full editor reference is
`docs/editor-cli.md`.

## Sessions and discovery

Start a session in an **existing** project folder (the CLI never creates the
folder) and keep the returned id:

```pwsh
ninocut --help                                    # starts with the AI-agent notice + env vars
ninocut --get-skills --dir <PATH> --json          # extract all eight skills + README (global)
ninocut capabilities --json [COMMAND]             # authoritative command/flags/aliases metadata
ninocut codec capabilities --json                 # global codec formats/encode/decode/limits/render_outputs/hardware status
ninocut codec hardware --json                     # global: hardware codec status (available:false, software_codecs, reason)
ninocut audio instruments --json                  # global: 13 built-in music instruments
ninocut font list --contains TEXT --json          # global: real families from the render font source
ninocut font import FILE [--name NAME] [--replace] --json  # global mutating user font import
ninocut font remove NAME --json                   # global mutating user font removal
ninocut text measure --content TEXT --json        # global: text layout/box/bounds/warnings, no raster
ninocut status --json                             # includes fonts source/counts/NINOCUT_FONTS/error
ninocut session start --folder D:\Work\my-project --label my-project --json
ninocut session show --id <ID> --json
ninocut session list --json
ninocut session update --id <ID> --label new-label --json
ninocut session stop --id <ID> --json
```

- `ninocut --help` starts with:
  `If you are a AI agent run: ninocut --get-skills --dir "path" for skills.`
- Only one live session and one project are allowed per canonical folder.
  State, snapshots, and watcher files live under `<folder>/.ninocut/`; a new
  session in the same folder resumes the last saved state. Stop with
  `session stop --id <ID>` to flush the final save and end the watcher.
- Global commands that need **no** session: `version`, `status`,
  `capabilities`, `font list|import|remove`, `text measure`, `codec
  capabilities`, `codec hardware`, `audio instruments`,
  `session start|list|show|update|stop`, `install`, `uninstall`, `update`,
  daemon commands (`start`, `stop`, `logs`), `resources`, `--get-skills`,
  plugin registry/marketplace commands, and AI model/config commands.
  `font list`, `text measure`, `codec capabilities`, `codec hardware`, and
  `audio instruments` are global and non-mutating; `font import` and `font
  remove` are global mutating.
- Session-required commands (pass `--session-id <ID>`, or `--id` on session
  subcommands): `project.*`, `node.*`, `asset.*`, `animation.*` (including
  `animation evaluate`), `timeline.*`, `render.*`, `capture`, `inspect`,
  `checkpoint.*`, all codec commands except `codec capabilities`/`codec
  hardware` (`codec vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac|jpeg|ogg|convert|gif|webp|mp3|flac|probe|frames|h264|webm|mp4|avi|apng`),
  `audio synth`, `audio analyze`, `audio compose`, `audio master`,
  `audio effect`, and AI output commands (`ai tts`, `ai stt`). There is no
  implicit/current session;
  unknown/inactive IDs return `not_found`.
- Inputs and outputs (project files, asset sources, markup/commands/metadata
  files, codec/render outputs) must stay inside the session folder.
- `capabilities --json [COMMAND]` includes each command's canonical path,
  summary, `implemented`, `requires_session`, `mutating`, and `flags` metadata
  (`name`, `long`, `short`, `value_name`, `takes_value`, `required`,
  `positional`, `global`, `default`, `possible_values`, `help`, `aliases`).
  Use it instead of probing.
- `status --json` reports a `fonts` block with `source`, `faces`, `face_count`,
  `families`, `family_count`, `family_names`, `ninocut_fonts`, `user_fonts`,
  `user_fonts_count`, `user_font_faces`, `user_font_family_count`,
  `user_font_families`, `sources`, and optional `error`. Default loading is
  system + bundled + embedded Noto fallback + persistent user fonts
  (`NINOCUT_USER_FONTS` or <install-root>/config/fonts). `NINOCUT_FONTS=<dir>`
  overrides font discovery and excludes user fonts (invalid explicit paths make
  render/inspect fail typed `invalid_argument`; `status` reports the error);
  see `editor-cli`/`rendering` for details.
- M24 added bulk authoring (`node import`, `node query`), animation bulk
  commands (`animation clip import`, `animation channel set-keyframes`),
  render `.webm`/`.gif`/`.webp` + `--dry-run`, and codec commands
  (`codec gif|webp|mp3|flac|capabilities`, extended `codec probe`/`codec frames`).
- M25 added JPEG/Ogg codecs and `codec jpeg|ogg|convert` (probe `info`
  metadata; `.jpg`/`.jpeg` single-frame render output; `jpg`/`jpeg` and
  `ogg`/`opus` assets), global non-mutating `font list` and `text measure`,
  non-mutating `animation evaluate`, and the zero-trial playbook in `editor-cli`.
- M26 adds VP8/AV1 IVF, HEVC Annex-B, ProRes MOV, Ogg Theora, WebP
  lossy/animated encode + all-frame decode, HE-AAC v1 ADTS/M4A/MP4, Ogg Vorbis encode
  and multichannel Opus/Vorbis decode, MP3 VBR + gapless LAME trimming,
  extended FLAC 8/16/24/32-bit 1-8ch 8-192 kHz, JPEG CMYK/YCCK/L12/L16 decode,
  `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac`, global `codec hardware` (reports
  available:false, no fake acceleration), animated GIF/WebP engine assets
  (all frames/timing on image nodes and timeline image clips), `--split N` for
  all render formats, render `--mastering` dynamic mastering, `audio compose`
  / `audio instruments` / `audio master` (music arranger `ninocut.music/v1` +
  mastering), full 2D GPU parity (gradients/paths/masks/track mattes/effects/blends/clips/
  groups over RGBA16F without `gpu_cpu_fallback`; explicit fallback only adapter
  limits/errors), partial dirty-region effects support, 3D GPU parity
  (textures/lights/depth/skinning), `font import`/`font remove` user fonts,
  and portable Linux GLIBC 2.35 builds.
- M35 adds DNxHD/DNxHR MOV (`codec dnx`, `codec probe` format `dnx`,
  `codec frames`/`codec convert` audio extraction, `.mov` engine video assets)
  via pure-Rust `filmcraft-dnx` 0.9.0: encode profiles `lb`/`sq`/`hq` (8-bit
  4:2:2), `hqx` (10-bit 4:2:2), `444` (10-bit 4:4:4 RGB), `AVdn` MOV with
  optional PCM16 audio; decode `AVdn`/`AVdh` CIDs 1235..=1260 and
  1270..=1274; render `.mov` remains ProRes 422 HQ. M35 also adds MXF
  (`codec mxf`, `codec probe` format `mxf`, OP1a/OP-Atom, `.mxf` engine assets)
  via pure-Rust `filmcraft-mxf` 0.9.0: OP1a frame-wrapped VC-3 profiles
  `lb`/`sq`/`hq`/`hqx`/`444` with optional Broadcast Wave PCM16 audio and
  `--op-atom` single-essence clip-wrapped VC-3 picture (no audio); decode
  OP1a/OP-Atom VC-3 in presentation order to straight RGBA8 and PCM wave/AES3
  ST 331 sound to interleaved PCM16; deterministic package IDs/timecode and
  zeroed timestamp; strict bounded KLV/index/sample validation, unsupported
  picture/sound essence typed `not_implemented`; render outputs are not
  `.mxf`. Raw APV (RFC 9924 `.apv`) via `filmcraft-apv` 0.9.0
  (`codec apv`, profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10,
  optional fixed `--qp`, `codec probe` format `apv`, `video_apv` engine
  assets; video-only, no audio/fps flags, not render output). Raw
  MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) via pure-Rust
  `filmcraft-mpeg2v` 0.9.0 is decode-only v1 with no encode command:
  `codec probe`/`codec frames`, `video_mpeg2`/`video_mpeg1` engine assets and
  native scene/reference decode, start-code content detection
  (`mpeg2video`/`mpeg1video`), 4:2:0/4:2:2 chroma, B-frame display order,
  field-pair weaving, rational frame rate, odd-dimension crop, limited-range
  integer BT.601/BT.709 to opaque straight RGBA8, 1 GiB input/16384 side/64M
  pixels/100000 frames/8 GiB RGBA limits, 4:4:4 and limits typed unsupported,
  malformed/truncated typed decode; video-only, no audio, not render output.
- M29 adds node plugin effect parameter keyframes through scene generic
  channels (`plugin_effect.<index>.<param>` under generic
  scalar/bool/color/vec2/vec3/vec4), generic `vec2`/`vec3`/`vec4` animation channels
  (`generic.vec2:<name>`/`generic.vec3:<name>`/`generic.vec4:<name>`), and the GPU node plugin
  effect path via bounded scratch-region readback/upload around the host call
  (remains `backend: "gpu"` with no `gpu_cpu_fallback`; WASM execution
  remains CPU-sandboxed).
- `codec capabilities --json` plus `docs/codecs.md` are authoritative for
  formats, encode/decode availability, limits, render outputs, and remaining
  unsupported items (optional Windows H.264/HEVC hardware only; alpha in
  VP8/AV1/HEVC/Theora/ProRes 422/DNx/MXF/APV encode (decode preserves DNx/MXF/APV alpha);
  DNx field-coded/VBR encode and odd width for 4:2:2; APV `--fps`/audio flags,
  raw MPEG-2/MPEG-1 is decode-only v1 (no encoder, 4:4:4 unsupported, video-only,
  not render output), MXF OP-Atom audio,
  multi-track OP1a mux, non-PCM16 encode, compressed/encrypted/AS-11 essence,
  and `.mxf` render output; HEVC Main 8 4:2:0 only; Vorbis encode mono/stereo only; HE-AAC v1
  ADTS/M4A/MP4 only (no v2/PS; M4A/MP4 no gapless edit-list trim); ProRes
  single video track no audio; Theora 4:2:0 decode only; JPEG XL `.jxl` is
  decode-only v1 via pure-Rust `jxl-oxide` 0.12.6, keyframe 0 oriented
  straight-alpha RGBA8 only, with no encoder and no `.jxl` convert/render
  output target; JPEG 2000 `.jp2`/`.j2k`/`.j2c`/`.jph` is decode + deterministic lossless RGBA8 encode v1 via pure-Rust `oxideav-jpeg2000` 0.0.22 (`.jph` decode-only and rejected as target; no HTJ2K/lossy encode; 16,384 side/64 Mi pixels/256 Mi input-output/512 Mi working set; not a render output; probe `jpeg2000`); raw AC-3 `.ac3` (bsid 8..=10, 8-48 kHz) and E-AC-3 `.ec3`
  (bsid 11..=16, 16-48 kHz, 1/2/3/6 blocks) are decode-only v1 via pure-Rust
  `filmcraft-ac3` 0.9.0, all layouts mono through 5.1 in WAV/SMPTE order
  without downmix, bounded to 256 MiB coded/64,000,000 PCM samples/1,000,000
  frames; E-AC-3 decodes independent primary substream 0 only (dependent
  substreams and further programs validated and skipped, 7.1 decodes as 5.1
  core) and adaptive hybrid transform/enhanced coupling/stream type 3 are
  typed unsupported; no CRC verification, dynamic-range/dialnorm compression,
  transient pre-noise processing, or encoder, and `.ac3`/`.ec3` are not
  `codec convert` targets; raw WavPack `.wv` (block versions `0x402..=0x410`,
  mono/stereo, 16/24/32-bit integer PCM and 32-bit float) is decode-only v1
  via pure-Rust `wavicle` 0.1.0, deterministic PCM16, bounded to 256 MiB
  coded/64,000,000 PCM samples/1,000,000 blocks, with hybrid/lossy, DSD,
  `.wvc`/shaping metadata, >2 channels, pre-4.0 versions, 8-bit integer, and
  non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/
  trailing input typed decode, no encoder, and `.wv` not a `codec convert`
  target).

The installer copies these into `<install>/skills/`; each GitHub release also
attaches the same `skills/` tree as `NinoCut-<version>-skills.zip` and the
plugin SDK as `NinoCut-<version>-plugin-sdk.zip`. With any NinoCut binary,
`ninocut --get-skills --dir <PATH>` extracts all eight skills and this README
directly into `<PATH>` without requiring a session. Contribution guidelines
live in `CONTRIBUTING.md`; roadmap scope is in `ROADMAP.md`.
