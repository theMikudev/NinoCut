# ADR 0002: FFmpeg as a bundled sidecar

- Status: superseded by ADR 0010 (post-1.0 native codec engine)
- Date: 2026-12-15

## Context

Codec coverage must work offline on a clean Windows machine without requiring
FFmpeg, Rust, Python, or Node installations. Linking libav* would complicate
licensing, size, and crash isolation.

## Decision

Bundle an LGPL FFmpeg build inside the installation and talk to it through
argv/pipes only. The Rust runtime never links libav*. The sidecar is used
strictly for decode, encode, and mux; timeline, scene, and audio mixing logic
stay in Rust.

## Consequences

- Licence and source-offer files ship with the installation.
- Decoding is process-per-request; long exports batch frames through one encoder
  process, and audio segments are decoded per clip.
- A missing sidecar produces a typed error, never a silent black frame.
