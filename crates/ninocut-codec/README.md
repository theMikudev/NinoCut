# ninocut-codec

Native, pure-Rust codec primitives for NinoCut. This is the first stage of
ADR 0010: the engine owns PNG and PCM WAV I/O without FFmpeg.

## Implemented

- RGBA8 `Frame` with validated dimensions.
- Deterministic PNG encode/decode, including RGB/gray input normalization.
- Animated PNG (APNG) encoding with rational frame delays and decoding.
- Motion-JPEG AVI encoding and decoding with a rational frame rate, index, and
  optional PCM16 audio stream (including audio extraction to WAV).
- Motion-JPEG/PCM16 MP4 muxing with a rational frame rate and two tracks.
- Numbered PNG sequence write/read with sorted order and atomic frame files.
- Canonical PCM16 WAV encode/decode (1-8 interleaved channels).
- Magic-byte probing for PNG, WAV, and PNG sequence directories.

## Not implemented yet

- H.264/AAC and other compressed video/audio codecs.
- Container muxing beyond WAV (MP4/WebM/MKV).
- Hardware decode/encode.

Those paths remain on the bundled LGPL FFmpeg sidecar until the native engine
meets the coverage, determinism, and performance gates in ADR 0010. Unsupported
native formats return `CodecError::Unsupported`, never fake success.

Dependencies are bundleable pure-Rust crates: `png` (MIT/Apache-2.0),
`jpeg-encoder` (MIT/Apache-2.0), and `jpeg-decoder` (MIT/Apache-2.0).

