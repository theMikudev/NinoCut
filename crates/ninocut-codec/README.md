# ninocut-codec

Native, pure-Rust codec primitives for NinoCut (ADR 0010): the engine owns
PNG/APNG, MJPEG AVI/MP4, H.264/AAC-LC MP4, VP9/Opus WebM, PCM WAV, and native
media probing without FFmpeg.

## Implemented

- RGBA8 `Frame` with validated dimensions.
- Deterministic PNG encode/decode, including RGB/gray input normalization.
- Animated PNG (APNG) encoding with rational frame delays and decoding.
- Motion-JPEG AVI encoding and decoding with a rational frame rate, index, and
  optional PCM16 audio stream (including audio extraction to WAV).
- Motion-JPEG/PCM16 MP4 muxing and decoding/extraction with a rational frame
  rate, two tracks, and checked box/table/sample bounds.
- H.264/PCM16 MP4 encoding and decoding with `rusty_h264` Constrained
  Baseline (pure Rust, scalar build), `avc1`/`avcC` sample entries, BT.709
  limited-range YUV conversion, edge padding for odd dimensions, and checked
  AVCC/Annex-B parsing.
- AAC-LC encoding and decoding with `rusty_aac` (pure Rust, scalar build),
  `mp4a`/`esds` AudioSpecificConfig descriptors, and MP4 edit-list priming
  skip and duration trim.
- Numbered PNG sequence write/read with sorted order and atomic frame files.
- VP9 video and Opus audio in a deterministic in-repo WebM/EBML subset with
  `rusty_vp9` and `rusty-opus`; fixed CELT-only Opus mode and pre-skip handling;
  Matroska DocType accepted for the same VP9/Opus subset.
- Native media probing (`MediaInfo`, `probe_media`, `probe_media_path`) for
  dimensions, rational frame rate, frame count, duration, and audio metadata.
- Canonical PCM16 WAV encode/decode (1-8 interleaved channels) and WAV probing.
- Magic-byte probing for PNG, WAV, AVI, MP4, WebM, Matroska, and PNG sequence
  directories.

## Not implemented natively

- HEVC, ProRes, VP8, AV1, Vorbis, HE-AAC/SBR, or other compressed profiles.
- Hardware decode/encode.

Unsupported native formats return `CodecError::Unsupported`, never fake
success. Dependencies are bundleable pure-Rust crates: `png`, `jpeg-encoder`,
`jpeg-decoder` (MIT/Apache-2.0), `rusty_h264`, `rusty_aac`,
`rusty_vp9`, and `rusty-opus`.

