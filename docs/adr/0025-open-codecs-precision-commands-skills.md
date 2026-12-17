# ADR 0025: Remaining open codecs, precision inspection commands, and zero-trial skills

- Status: accepted (M25, post-1.0 capability completion)
- Date: 2026-12-17
- Source: user follow-up that open codecs, editor commands, and skills are still incomplete

## Context

v1.2.0 (M23 + M24) added editor ergonomics, GIF/WebP/MP3/FLAC, bulk authoring,
and expanded skills. Remaining open/royalty-free media formats and AI discovery
gaps are still visible: still JPEG, Ogg container with Opus encode/decode and
Vorbis decode, one-command media conversion, rich probe metadata, font
enumeration, text measurement without rendering, and animation sampling without
a full render. Skills can also be made more directly executable before an agent
experiments.

## Decisions

### 1. JPEG still image codec

- Add pure-Rust JPEG still encode/decode using the existing permissive
  jpeg-encoder/jpeg-decoder dependencies (bounded dimensions, pixel count and
  bytes; grayscale expands to RGBA8; malformed input typed).
- Extend probing with `ContainerFormat::Jpeg` and media metadata.
- CLI `codec jpeg <input> <output> [--quality 1..=100 default 85]` converts
  PNG <-> JPEG (output extension selects direction; atomic writes).
- `codec frames` decodes a JPEG to one PNG frame; render output accepts
  `.jpg`/`.jpeg` for single-frame output; engine asset loading and asset
  import/validation accept `jpg`/`jpeg` images.

### 2. Ogg container + Opus/Vorbis audio

- Add a deterministic pure-Rust Ogg page muxer/parser (CRC32, lacing, BOS/EOS,
  serial, granule positions, bounded pages/bytes) for:
  - **Ogg Opus encode** (`encode_ogg_opus(audio, quality: u8)`): 48 kHz
    mono/stereo PCM16 input via `rusty-opus` packets, OpusHead/OpusTags,
    deterministic serial and output; quality 0..=100 follows existing Opus
    mapping.
  - **Ogg Opus decode** using `rusty-opus` (pre-skip, mono/stereo, bounded
    samples).
  - **Ogg Vorbis decode** using pure-Rust Symphonia Ogg/Vorbis crates (PCM16
    mono/stereo output; bounded).
  - Unknown Ogg codecs return typed `Unsupported`.
- `decode_ogg(bytes:&[u8]) -> Result<AudioBuffer>` auto-detects Opus/Vorbis.
- Extend probing with `ContainerFormat::Ogg`; media info reports has_audio,
  sample rate, channels, duration where derivable.
- CLI `codec ogg <input> <output> [--quality 1..=100 default 80]`: WAV ->
  Ogg Opus (`.ogg`/`.opus`) or Ogg Opus/Vorbis -> WAV; atomic writes.
  `audio analyze` and timeline audio decoding accept Ogg containers; asset
  import/validation accept `ogg`/`opus`. Vorbis encoding is not added
  (no suitable pure-Rust encoder); decoding is supported.
- `codec probe` payload adds an additive `info` object with full
  `MediaInfo` fields (dimensions, frame count, has_video/has_audio, sample
  rate, channels, duration, codec labels) while keeping `format`.

### 3. Precision AI commands

- `codec convert <input> <output> [--quality 1..=100] [--bitrate KBPS]`
  (session-scoped, atomic): auto-converts still images among PNG/JPEG/WebP/GIF
  (first frame; GIF output needs frame sequence so not a single-frame target) —
  supported image targets PNG/JPEG/WebP — and audio among WAV/MP3/FLAC/Ogg
  Opus/Vorbis inputs and WAV/MP3/FLAC/Ogg Opus targets. Unknown/unsupported
  combinations fail typed without partial output; JSON reports input/output
  formats, details, bytes.
- `font list [--contains TEXT]` (global, no session): loads the same font
  source as render (system + bundled + embedded fallback or `NINOCUT_FONTS`)
  and returns source, face/family counts, sorted family names (optionally
  case-insensitive substring filter), `ninocut_fonts`, and `sources`.
- `text measure` (global, no session): flags `--content`, `--font-family`,
  `--font-size`, `--font-weight`, `--line-height`, `--letter-spacing`,
  `--align`, `--max-width`, `--box-size auto|W,H`, `--anchor X,Y`,
  `--anchor-mode legacy|pivot`. Returns measured layout (width/height/lines
  with line boxes), effective box, local bounds using legacy/pivot formula,
  warnings (missing font/glyph/clipping) and clipped line count without
  rasterizing.
- `animation evaluate <NODE>` (session/project): flags `--clip ID`,
  `--path PATH`, `--frame N`, `--time TIME`, `--fps RATE`, `--project`.
  Evaluates the node's active scene animation sample at the frame/time (or one
  clip's local sample with `--clip`), returns typed values keyed by canonical
  path, optional path filter, active clip metadata, and whether the node has
  animation.

### 4. Zero-trial skill upgrades

- All eight bundled skills remain, updated for M25: add a "zero-trial
  playbook" at the top of `editor-cli` (first commands: get-skills, read
  editor-cli, capabilities/filter, status/fonts, font list, codec capabilities,
  project validate --stats, render --dry-run; copy-paste first project/render
  recipe), new codec/command sections and capability-index entries, error/exit
  code table, decision matrices, and concise examples for `codec convert`,
  `codec jpeg`, `codec ogg`, `font list`, `text measure`, and
  `animation evaluate`. `rendering`, `video-creation`, `motion-graphics`,
  `visual-inspection`, `html-scenes`, `3d-scenes`, and `plugin-usage`
  are kept consistent; `skills_coverage.rs` covers all new implemented paths
  and core teaching tokens.
- `docs/codecs.md`, `docs/editor-cli.md`, README, ROADMAP, CHANGELOG, and
  security docs are updated with exact limits/matrices; no unverified claims.

## Consequences

- Remaining pure-Rust unsupported formats are documented honestly (AV1, VP8,
  HEVC, ProRes, Vorbis encoding, hardware codecs); JPEG, Ogg Opus, and Ogg
  Vorbis decode close the practical open-format gaps without C/FFI or external
  runtimes.
- All new commands are additive, deterministic, session-contained where they
  touch project/media paths, and covered by Linux + Windows CI.
