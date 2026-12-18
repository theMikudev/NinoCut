# ADR 0038: Optional Windows Media Foundation hardware codec backend

- Status: accepted (2026-12-18)
- Source: user request to slowly add real hardware codecs where maintainable
  without changing the pure-Rust/offline architecture.

## Scope

Implement a real optional Windows hardware backend behind `cfg(windows)` using
Microsoft Media Foundation through the existing `windows` crate ecosystem
(target-specific dependency; no C toolchain, no external runtime, no bundled
DLL). Linux continues to compile/run without the dependency; software codecs
remain deterministic defaults and fallback.

Backend id `windows-media-foundation`, platform `windows`, codecs
[`HardwareCodec::H264Decode`, `HardwareCodec::H264Encode`] for the first
increment (HEVC enumeration/implementation may follow only if genuinely
implemented; do not claim codecs not wired). Probe uses `MFTEnumEx` with
`MFT_ENUM_FLAG_HARDWARE` (plus sync/filter flags) for H.264 decoder/encoder
categories; available=true only when at least one hardware H.264 MFT is found
and the backend is usable. Probe must be cached/deterministic and never report
software MFTs as hardware. On CI runners without hardware MFTs it reports
available=false with an explicit detail/reason; fallback software path
byte-identical.

Register backend in `ninocut-codec::hardware::REGISTERED_BACKENDS` under
`cfg(windows)` alongside the unavailable placeholder; keep extension trait,
dispatch seams, mock test backend, and `codec hardware` JSON shape. H.264
decode/encode seams call the backend when probe says available; any MF failure
returns `Some(Err(HardwareDispatchError))` so existing `h264.rs` software
fallback is used unchanged; failure must not corrupt output.

## H.264 implementation notes

- Decode: parse Annex-B NAL units (SPS/PPS/IDR/non-IDR) from payload; create
  hardware decoder MFT via enumerated activate; configure input
  `MFVideoFormat_H264` with sequence header attribute from SPS/PPS as required
  by MF, output `MFVideoFormat_NV12` (or RGB32 only if NV12 unavailable),
  fixed dimensions; feed access-unit samples with timestamps; drain
  `ProcessOutput`; convert NV12 BT.709 limited range to RGBA8 matching the
  software H.264 decoder's color convention as closely as practical; validate
  bounds/frame count; free COM objects; return frames.
- Encode: create hardware H.264 encoder MFT; set input NV12/RGB32 and output
  H.264 byte-stream type with bitrate/framerate from fps/quality; feed frames
  with timestamps, drain output, return Annex-B/H.264 bytes accepted by
  `h264.rs` decode (if MF emits AVCC/length-prefixed, convert to Annex-B in
  backend before returning; validate).
- All unsafe FFI/COM isolated in `hardware_windows.rs` (or module) with
  SAFETY comments per AGENTS; no unwrap on fallible external calls; bounded
  input/output/frame dims; COM initialization balanced (CoInitializeEx/
  CoUninitialize or MFStartup/Shutdown via OnceLock); thread-safety as needed.
- Cargo.toml: target-specific `windows` dependency (version already in
  lockfile if possible, e.g. 0.52 with required Win32_Media_MediaFoundation,
  Win32_System_Com, Win32_Foundation features). Cargo.lock must be updated
  consistently (generate via GitHub Actions artifact if local cargo is not
  allowed; never leave stale lockfile).
- Tests: unit tests for Annex-B/NV12 conversion and probe shape on all
  platforms; Windows compile/test path; on CI without hardware probe honestly
  reports unavailable and software H.264 roundtrip/fallback still passes;
  `codec hardware` output includes windows-media-foundation backend entry with
  available flag/detail. Document that real hardware execution requires a
  Windows machine with a hardware H.264 MFT and is not exercised on hosted CI
  unless present. No fake success.

## Docs/integration

Docs/skills/ROADMAP/CHANGELOG/version updated in integration phase; this agent
edits codec crate + target dependency/lockfile + temp workflow only.

## Amendment (M31)

The same backend now also supports hardware-only HEVC decode/encode using
MFVideoFormat_HEVC hardware decoder/encoder MFT enumeration
(MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, software MFTs
excluded), shared Annex-B/access-unit handling, HEVC visible dimensions from
SPS/dimension SEI, NV12/RGB32 decode, quality-to-bitrate encode, Annex-B
output normalization with VPS/SPS/PPS sequence headers and dimension SEI for
odd edges, bounded budgets and safe byte-identical software fallback on any
failure. Probe enumerates H.264 and HEVC separately, reports all four wired
codec operations and remains honestly unavailable on hosted CI without
hardware MFTs. AV1/VP9/audio hardware codecs remain unwired; real hardware
execution is not exercised on hosted CI and D3D11-manager-requiring MFTs fall
back safely.
