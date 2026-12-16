# ADR 0010: Native Rust codec engine (post-1.0)

- Status: implemented (M14). `ninocut-codec` implements PNG/APNG, PNG sequences, MJPEG AVI/MP4, H.264/AAC-LC MP4, VP9/Opus WebM, Matroska DocType for the VP9/Opus subset, PCM16 WAV, and native media probing; CLI rendering, scene/timeline decoding, inspection references, and installers no longer depend on or bundle FFmpeg
- Date: 2026-12-15
- Source: user requirement

## Context

NinoCut 1.0 uses a bundled LGPL FFmpeg shared build for codec I/O. The user
decided that NinoCut should own its codec/rendering engine instead of depending
on FFmpeg.

## Decision

After 1.0, replace the FFmpeg sidecar with a NinoCut-owned Rust codec engine.
The FFmpeg path stays until the replacement meets documented coverage,
determinism, and performance gates.

## Consequences

- No native sidecar, smaller and fully Rust-owned runtime.
- Codec coverage (H.264/AAC/etc.) must be implemented or explicitly reduced.
- Licence/source-offer burden for FFmpeg disappears.
- Requires a migration milestone, format matrix, and golden/fuzz evidence.
