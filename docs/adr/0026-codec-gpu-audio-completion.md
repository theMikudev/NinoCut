# ADR 0026: Native codec completion, full GPU parity, dynamic audio mastering, and music arrangement

- Status: accepted (M26, completion of documented gaps)
- Date: 2026-12-17
- Source: active user goal after v1.3.0

## Context

v1.3.0 completed M12-M25 but documented remaining gaps: unsupported native
video/audio codecs (AV1, VP8, HEVC, ProRes, Ogg Theora, HE-AAC/SBR, Vorbis
encode), WebP lossy/animation encode and first-frame decode, first-frame-only
animated image assets, MP3 CBR/no gapless trim, limited FLAC/JPEG/Ogg
profiles, single-process non-MP4 render formats, GPU 2D/3D feature fallback,
full-frame partial-render fallback for effects, no full music arranger, and
linear-only LUFS normalization. M26 closes these gaps step by step with
pure-Rust, offline, bounded implementations and GitHub Actions verification.

## Decisions

### 1. Codec completion (pure Rust, no C/FFI/system runtime where avoidable)

- **Video codecs:** AV1 (encode/decode), VP8 (encode/decode), HEVC/H.265
  (encode/decode), ProRes (encode/decode), and Ogg Theora (encode/decode)
  through pure-Rust crates where available. Each codec receives deterministic
  bounded primitive APIs, magic/container probing/metadata, and a standard
  elementary/container path (IVF for VP8/AV1, Annex-B for HEVC, MOV/raw frame
  container for ProRes, Ogg .ogv for Theora) with CLI conversion commands and
  PNG-sequence round-trip tests. Hardware codecs: expose an explicit capability
  report and typed not_implemented/unsupported status where no cross-platform
  pure-Rust/hardware backend exists; do not fake hardware support.
- **Audio codecs:** Vorbis encode (Ogg Vorbis via pure-Rust encoder), Ogg
  multi-logical-stream parsing and multichannel Opus/Vorbis decode (3-8
  channels where crates support it), HE-AAC/SBR encode/decode (ADTS/M4A as
  supported by the pure-Rust crate), MP3 VBR encode + gapless delay/padding
  trim, FLAC 8/16/24-bit and multichannel/high-sample-rate support.
- **Image/container codecs:** WebP lossy encode, animated WebP encode/decode
  returning all frames with timing, JPEG CMYK/L16 decode where supported or
  implemented by conversion, and Ogg video/Theora container integration.
- **Animated image assets:** engine asset map stores animated GIF/WebP frames
  and timing; image nodes and timeline image clips select the correct frame at
  the render playhead deterministically; CLI asset import/validation and
  render/inspect use them.
- **Render formats split:** --split N works for all render formats: workers
  render frame ranges (respecting scaling/quality), parent merges in order and
  encodes MP4/WebM/GIF/PNG/JPEG/WebP as appropriate, with strict warning
  aggregation and atomic/no-partial output behavior.

### 2. Renderer/GPU parity

- 2D GPU renderer supports gradients, masks, effects (blur/shadow/glow/color
  adjust), non-normal blend modes, clips, groups/opacity without
  gpu_cpu_fallback; deterministic parity tests against CPU within the existing
  GPU tolerance policy, with CPU fallback only for genuinely unsupported edge
  cases (documented, no silent fallback).
- Bounded effects get a GPU effect path (offscreen render targets / shaders).
- Partial dirty-region re-render supports display lists containing effects
  (effect reach expands/constrains regions; no unconditional full-frame
  fallback), tested for determinism/parity.
- 3D GPU renderer reaches parity with CPU for textures, lights, and per-pixel
  depth; tests cover representative scenes.
- The 2-hour soak workflow is wired into normal CI push coverage or configured
  so every main push exercises it, with timeouts within GitHub limits.

### 3. Audio arrangement and mastering

- Built-in deterministic **music sequencer/arranger** in the engine: score
  schema ninocut.music/v1 with tempo/BPM, meter, bars/duration, tracks,
  instruments (oscillator waveforms, FM, noise, pluck, drum/synth presets),
  notes (MIDI/Hz, rational/beat time, duration, velocity), ADSR, deterministic
  seeded noise, stereo pan/gain, delay/reverb and mix; renders to interleaved
  stereo PCM16/f32 WAV deterministically.
- CLI audio compose --score FILE --output WAV [--json] and audio instruments
  [--json] (session-scoped media output/contained paths), plus validation
  diagnostics.
- **Dynamic mastering:** true-peak look-ahead limiter and multiband
  compressor/crossover processing in audio_tools; LUFS normalization gains
  optional true-peak limiter and multiband dynamics with machine-readable
  reports. CLI audio master and render mastering options use it; existing
  linear gain behavior remains available for compatibility.

### 4. CLI, capabilities, and self-teaching skills

- New codec commands/options, audio compose/instruments/master, render split
  formats, hardware capability report, GPU feature/capability reporting, and
  all new flags are exposed additively through capabilities --json.
- All eight skills, docs/codecs.md, docs/editor-cli.md, README, ROADMAP,
  CHANGELOG, SECURITY/security docs are updated with exact matrices/limits/
  limitations; skills_coverage.rs must pass for every new implemented path.
- Every branch is verified on Linux + Windows through GitHub Actions; final
  integration runs full main CI, lockfile generation, and a release when green.
