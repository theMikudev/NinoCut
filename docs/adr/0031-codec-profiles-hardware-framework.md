# ADR 0031: Codec/container profile completion and maintainable hardware codec framework

- Status: accepted (2026-12-18)
- Source: user request to finish media/codec profiles and slowly add hardware
  codecs when architecture stays maintainable.

## Render output formats for existing video codecs (silent-only containers)
Add render extensions using existing pure-Rust codecs, supported by --split,
dry-run, atomic writes, strict warnings:
- .mov: ProRes 422 HQ MOV (encode_prores_mov profile 422hq; quality maps where
  supported; no audio track; reject audio with typed invalid_argument).
- .ogv: Ogg Theora (encode_theora_ogv; no audio; reject audio).
- .ivf: VP8 IVF by default; --video-codec av1 selects AV1 IVF (no audio).
  --video-codec accepted for render: auto/default per format plus av1/vp8 for
  .ivf only; other combinations typed invalid_argument.
- .hevc: HEVC Annex-B stream (encode_hevc_annexb; no audio).
Summary format/video_codec labels (mov/prores, ogv/theora, ivf/vp8|av1,
hevc/hevc); capabilities/render_outputs and dry-run updated. Single-frame
formats still reject multiple frames. Extend CLI input extensions/probing/
decoding so .mov (ProRes), .ogv (Theora), .ivf (VP8/AV1), and .hevc video
assets and scene Video nodes/timeline clips decode deterministically where
existing frame decoder supports them; update asset extension checks, probe/info
labels, tests.

## Ogg CLI multi-logical-stream decode selection
Add `codec ogg <in> <out> [--stream INDEX] [--serial U32]` for decode to WAV:
--stream INDEX selects N-th logical stream in BOS order (0-based); --serial U32
selects by serial; mutually exclusive; default first stream; encode paths reject
these flags. Use existing ogg_stream_serials/decode_ogg_streams/
decode_ogg_stream; typed invalid_argument/not_found on out-of-range. Probe/info
may add optional stream count (additive). Test multiplexed Ogg selection.

## Extended codec profiles (only where existing pure-Rust crates actually support them)
Inspect crate capabilities and extend without fake support:
- FLAC 32-bit PCM end-to-end (WAV 32-bit helpers if needed, encode/decode, CLI)
  only if flacenc/rusty_flac/claxon APIs support 32-bit; otherwise keep docs
  honest.
- Ogg Vorbis encode >2 channels / HE-AAC v2/PS / M4A/MP4 HE-AAC muxing: implement
  only if existing crates (or small pure-Rust deps) provide real APIs; no
  C/system dependencies or fake flags. Record remaining limits in docs/codecs.md.
- Add audio convert targets/flags only when real encoders exist. Existing
  behavior unchanged.

## Hardware codec framework (maintainable, architecture-light)
Add `ninocut-codec::hardware` (pure Rust, no new required runtime/system dep):
- Types HardwareCodec {H264Decode,H264Encode,HevcDecode,HevcEncode,Av1Decode,
  Av1Encode,Vp9Decode,Vp9Encode,AacDecode,AacEncode,OpusDecode,OpusEncode},
  HardwareBackendInfo {id,name,platform,codecs,available,probe_detail},
  HardwareCapabilities {available,supported,reason,backends,software_codecs}.
- probe_hardware() deterministic, side-effect-free. Compile-time backend
  registry with internal/test mock backend and documented extension point; real
  platform backends may report available=false with explicit reason when none is
  compiled/usable. Never claim hardware support unless backend can execute.
- Optional dispatch seam used by H.264/HEVC decode/encode entry points:
  try_hardware_decode/encode -> Option<Result<...>>; None when unavailable and
  existing software fallback gives byte-identical output. Hardware failures
  must not corrupt output; fallback metadata observable.
- CLI codec hardware and codec capabilities.hardware_acceleration use new probe,
  expose backends array, preserve available:false/supported:false in CI without
  hardware, reason and software list; no fake success. Tests probe shape,
  dispatch fallback, mock backend dispatch path (cfg(test)).
- Docs/codecs.md and security notes explain extension point and honest detection.

## Tests
Codec crate: ProRes/Theora/VP8/AV1/HEVC output roundtrip through decoders; Ogg
stream selection; FLAC/profile extensions if added; hardware probe/fallback/mock
dispatch. CLI: render each extension incl --split, audio rejection,
--video-codec validation, dry-run, capabilities; codec ogg --stream/--serial;
engine asset/video scene decode for new extensions if implemented; existing
tests remain green.
