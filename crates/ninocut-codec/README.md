# ninocut-codec

Native, pure-Rust codec primitives for NinoCut. This is the first stage of
ADR 0010: the engine owns PNG/APNG, MJPEG AVI/MP4, H.264/AAC MP4, and PCM WAV
I/O without FFmpeg.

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
- Canonical PCM16 WAV encode/decode (1-8 interleaved channels).
- Magic-byte probing for PNG, WAV, AVI, MP4, and PNG sequence directories.

## Not implemented yet

- VP9/Opus and other compressed audio/video codecs; HEVC and ProRes; HE-AAC/SBR output.
- MP4 beyond the native MJPEG/H.264/PCM16 subset; WebM and MKV containers.
- Hardware decode/encode.

Those paths remain on the bundled LGPL FFmpeg sidecar until the native engine
meets the coverage, determinism, and performance gates in ADR 0010. Unsupported
native formats return `CodecError::Unsupported`, never fake success.

Dependencies are bundleable pure-Rust crates: `png` (MIT/Apache-2.0),
`jpeg-encoder` (MIT/Apache-2.0), and `jpeg-decoder` (MIT/Apache-2.0).

