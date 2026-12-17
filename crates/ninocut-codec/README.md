# ninocut-codec

Native, pure-Rust codec primitives for NinoCut (ADR 0010, extended by ADR
0024 and ADR 0025): the engine owns PNG/APNG, baseline JPEG stills, animated
GIF, lossless WebP stills, MJPEG AVI/MP4, H.264/AAC-LC/PCM MP4, VP9/Opus WebM,
PCM WAV, Ogg Opus encode/decode, Ogg Vorbis decode, MP3, FLAC, and native
media probing without FFmpeg. Full format matrix, limits, CLI commands, render
outputs, and asset support are documented in `docs/codecs.md`.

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
- Deterministic animated GIF encoding/decoding (128 alpha threshold, per-frame
  quantization, centisecond delays, optional infinite loop, disposal-aware
  compositing; <=4096 frames, <=16M pixels/frame, <=256 MiB input/output).
- Lossless WebP still encoding and still/first-frame decoding (<=16,384 px
  side, <=16M pixels, <=256 MiB input/output).
- Baseline JPEG still encoding/decoding with `jpeg-encoder`/`jpeg-decoder`
  (quality 1..=100, RGBA8 output with alpha 255, L8/RGB24 inputs, CMYK32/L16
  unsupported, <=16,384 px side, <=64M pixels, <=256 MiB input/output).
- Deterministic in-repo Ogg page muxer/parser (CRC-32, lacing, continued
  packets, BOS/EOS, granule positions; <=2M pages, <=1M packets, <=256 MiB)
  with Ogg Opus encode/decode via `rusty-opus` (48 kHz mono/stereo, quality
  0..=100, pre-skip 120, mapping families 0/1, fixed serial, `NinoCut`
  OpusTags) and Ogg Vorbis decode via pure-Rust Symphonia (mono/stereo PCM16,
  gapless; <=64M PCM samples, <=3600 s).
- MP3 CBR encoding/decoding (mono/stereo, 8-48 kHz MPEG rates, 32-320 kbps,
  ID3v2-prefixed decode, <=256 MiB coded, <=64M PCM samples, no gapless trim)
  and lossless PCM16 FLAC encoding/decoding (mono/stereo 8-96 kHz exact,
  <=256 MiB coded, <=32M PCM samples).
- Numbered PNG sequence write/read with sorted order and atomic frame files.
- VP9 video and Opus audio in a deterministic in-repo WebM/EBML subset with
  `rusty_vp9` and `rusty-opus`; fixed CELT-only Opus mode and pre-skip handling;
  Matroska DocType accepted for the same VP9/Opus subset.
- Native media probing (`MediaInfo`, `probe_media`, `probe_media_path`) for
  dimensions, rational frame rate, frame count, duration, and audio metadata.
- Canonical PCM16 WAV encode/decode (1-8 interleaved channels) and WAV probing.
- Magic-byte and metadata probing for PNG/PNG sequences, GIF, WebP, JPEG,
  WAV, AVI, MP4, MP3, FLAC, WebM, Matroska, and Ogg (Opus/Vorbis headers and
  audio metadata); `MediaInfo` carries optional `video_codec`/`audio_codec`
  labels. Typed `CodecError` codes (`invalid_frame`, `decode`, `encode`,
  `unsupported`, `io`) for bounded failure handling.

## Not implemented natively

- HEVC, ProRes, VP8, AV1, Vorbis encoding, HE-AAC/SBR, animated WebP
  encoding, or other compressed profiles. GIF keeps only 1-bit transparency
  and a quantized palette; WebP decode returns the first frame; MP3 is CBR
  with no gapless trim; FLAC is PCM16 mono/stereo only; JPEG is still-only and
  rejects CMYK32/L16 pixel formats; Ogg supports exactly one logical audio
  stream and Opus mapping families 0/1 for mono/stereo only (Vorbis decode is
  mono/stereo only).
- Hardware decode/encode.

Unsupported native formats return `CodecError::Unsupported`, never fake
success. Dependencies are bundleable pure-Rust crates: `png`, `jpeg-encoder`,
`jpeg-decoder` (MIT/Apache-2.0), `rusty_h264`, `rusty_aac`,
`rusty_vp9`, `rusty-opus`, and Symphonia 0.5.5 Ogg/Vorbis crates
(`symphonia-core`, `symphonia-format-ogg`, `symphonia-codec-vorbis`,
MPL-2.0, default features off).

