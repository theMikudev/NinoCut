# NinoCut Native Codecs

NinoCut owns its media pipeline in pure Rust (`ninocut-codec`, ADR 0010 and
ADR 0024). There is no FFmpeg, C library, system codec installation, network
call, or external runtime. Unsupported formats and features return typed
`CodecError` codes (`invalid_frame`, `decode`, `encode`, `unsupported`, `io`)
instead of silently changing format or succeeding with empty output.

## Format matrix

| Format | Encode | Decode | CLI helpers | Render output | Engine asset |
| --- | --- | --- | --- | --- | --- |
| PNG | Still RGBA8, numbered `frame-000000.png` sequences | Still RGB/gray/RGBA normalized to RGBA8, PNG sequences | `codec probe`, `codec frames` (writes PNG sequence), `codec apng` input | `.png` (single frame) | `png` (image) |
| APNG | Animated PNG with rational frame delay | Full-canvas APNG frames (sub-frame APNG rejected); still PNG returns one frame | `codec apng` (PNG sequence to APNG) | - | - |
| GIF | Animated GIF (deterministic palette, 1-bit alpha, loop or play-once) | Animated GIF composited to full RGBA8 frames (Background/Previous/Keep disposal, partial frames, transparency) | `codec gif`, `codec frames`, `codec probe` | `.gif` (animated, loop infinite) | `gif` (first frame as image) |
| WebP | Lossless still VP8L RGBA8, deterministic and exact | Still or first frame of animated WebP; opaque RGB expands to alpha 255 | `codec webp`, `codec frames`, `codec probe` | `.webp` (single frame lossless) | `webp` (first frame as image) |
| JPEG | Still RGBA8 to baseline JPEG, deterministic, quality 1..=100 (alpha discarded) | Still RGB24/L8 to RGBA8 with alpha 255; CMYK32/L16 rejected typed | `codec probe` (label `jpeg`) | - | - |
| WAV | Canonical PCM16 RIFF/WAVE, 1-8 channels | Canonical/chunked RIFF/WAVE PCM16 | `audio synth`, `audio analyze`, `codec mp3`/`codec flac` input/output, render `--audio` input | - | `wav` (audio) |
| MP3 (MPEG Layer III) | CBR PCM16 mono/stereo, 32-320 kbps requested, leading LAME/Info tag frame | MP3 including ID3v2-prefixed streams, to PCM16 | `codec mp3`, `codec probe`, `audio analyze` | - | `mp3` (audio) |
| FLAC | Lossless PCM16 mono/stereo, exact samples, deterministic single-threaded | PCM16 FLAC mono/stereo | `codec flac`, `codec probe`, `audio analyze` | - | `flac` (audio) |
| AVI | MJPEG video with optional PCM16 audio | MJPEG frames and optional PCM16 audio | `codec avi`, `codec frames` (`--audio WAV` extraction), `codec probe` | - | `avi` (video) |
| MP4 | Native MJPEG/PCM16 MP4 and H.264 (Constrained Baseline) with PCM16 or AAC-LC audio | MJPEG/H.264 frames and PCM16/AAC-LC audio | `codec mp4` (MJPEG), `codec h264` (H.264/AAC or PCM), `codec frames`, `codec probe` | `.mp4` | `mp4` (video) |
| WebM / Matroska subset | Deterministic in-repo EBML WebM with VP9 video and optional Opus audio (silent VP9 supported) | VP9 frames and Opus/PCM16 audio from the same subset; Matroska DocType accepted | `codec webm`, `codec frames`, `codec probe` | `.webm` | `webm` (video) |
| Ogg / Opus | Deterministic in-repo Ogg Opus: 48 kHz mono/stereo PCM16, quality 0..=100, 20 ms CELT-only packets, fixed serial, `NinoCut` OpusTags | Ogg Opus mono/stereo (mapping family 0 or 1), pre-skip and EOS granule trimming | `codec probe` (label `ogg`) | - | - |
| Ogg / Vorbis | - | Ogg Vorbis mono/stereo to PCM16 at source sample rate via pure-Rust Symphonia, gapless | `codec probe` (label `ogg`) | - | - |

Other containers are probed as `unknown` and rejected. HEVC, ProRes, VP8,
AV1, Vorbis encoding, HE-AAC/SBR, and hardware codecs are not implemented
natively. JPEG and Ogg codec primitives are exposed by `ninocut-codec`;
dedicated conversion/frames/asset CLI integration for them is not wired yet.

## Codec limits and behavior

| Codec | Limits | Behavior notes |
| --- | --- | --- |
| GIF | Input and output bytes each <= 256 MiB; frames <= 4096; pixels per frame/screen <= 16,777,216; GIF 16-bit dimensions | Alpha is thresholded at 128 (alpha < 128 becomes fully transparent, otherwise opaque); colours are deterministically quantized per frame (NeuQuant speed 10, local palette); every encoded frame is full-canvas with `Background` disposal; rational fps frame delay is rounded to the nearest centisecond and clamped to 1..=65535; loop extension (`NETSCAPE2.0` infinite) is optional |
| WebP | Input and output bytes each <= 256 MiB; each side <= 16,384 px; pixels <= 16,777,216; RGBA output <= 256 MiB | Encode is lossless still only; decode returns the first frame of animated WebP; malformed input is `decode`, resource-limit violations are `unsupported` |
| MP3 | Coded bytes <= 256 MiB; PCM samples <= 64,000,000; CBR bitrate 32..=320 kbps; mono/stereo; sample rates 8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000 Hz | Encoder snaps the requested bitrate to the nearest legal bitrate for the stream's MPEG version (MPEG-2/2.5 cap at 160 kbps), emits a leading LAME/Info tag frame, and is deterministic; CBR with no gapless trim; empty input is `invalid_frame`; unsupported rates/channels/bitrates/size caps are `unsupported` |
| FLAC | Coded bytes <= 256 MiB; PCM samples <= 32,000,000; PCM16; mono/stereo; sample rates 8000..=96,000 Hz | Lossless round trip preserves every PCM16 sample exactly; fixed single-threaded encoding is deterministic; empty input is `invalid_frame`; unsupported rates/channels/size caps are `unsupported`; truncated/malformed streams fail `decode` |
| JPEG | Input and output bytes each <= 256 MiB; each side <= 16,384 px; pixels <= 64 Mi pixels; RGBA output <= 256 MiB; quality 1..=100 | Encoder drops alpha (opaque output) and is deterministic; decoder expands RGB24/L8 to RGBA8 with alpha 255; CMYK32/L16 and resource bombs return `unsupported`; invalid quality returns `encode`; malformed input returns `decode`; probe reports dimensions and codec `jpeg` |
| Ogg Opus/Vorbis | Ogg input/output bytes <= 256 MiB; pages <= 2,000,000; packets <= 1,000,000; packet <= 64 MiB; decoded/encoded PCM <= 64,000,000 samples; duration <= 3600 s | Ogg writer/parser implements version 0, CRC-32 (0x04C11DB7, init 0, no xorout), lacing, continued packets, BOS/EOS and granule positions; Opus encode requires 48 kHz mono/stereo, quality 0..=100, pre-skip 120, mapping family 0, fixed serial `0x4E494E4F` and deterministic page output; Opus decode accepts mapping family 0/1 mono/stereo and trims pre-skip/EOS granule; Vorbis decode accepts mono/stereo only, converts f32 samples by `round(x*32768)` clamped to i16, and applies Symphonia gapless trims plus EOS granule; unknown Ogg codecs return `unsupported`; bad CRC/truncation/missing EOS return `decode`; one logical stream only |
| Other native codecs | PNG/AVI decoded bytes <= 1 GiB; H.264/VP9 <= 100,000 frames; VP9/Opus encoded <= 512 MiB; WebM <= 512 MiB, dimensions <= 16,384, elements <= 4,000,000; CLI media files <= 2 GiB | All demuxers/muxers validate bounds, table/sample counts, and typed errors; AAC bitrate 16..=192 kbps; Opus output is 48 kHz mono/stereo CELT-only with pre-skip/DiscardPadding handled |

`codec capabilities --json` (no session required) is the authoritative
machine-readable codec description: it lists supported formats, encode/decode
availability, limits, and supported render outputs. Run it instead of probing
by trial and error.

## Codec CLI commands

All codec commands except `codec capabilities` require an active session and
keep input/output paths inside the session folder (`--session-id <ID>`).
`codec capabilities` is global (no session, non-mutating).

```pwsh
# global capability report (formats, encode/decode, limits, render_outputs)
ninocut codec capabilities --json

# probe magic bytes: png, png-sequence, gif, webp, jpeg, wav, avi, mp4, mp3, flac, webm, matroska, ogg, unknown
ninocut codec probe .\media.mp3 --session-id <ID> --json

# PNG sequence -> animated GIF (default --fps 30; default infinite loop)
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json

# lossless WebP still <-> PNG
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec webp .\frame.webp .\frame.png --session-id <ID> --json

# WAV -> MP3 / MP3 -> WAV (CBR, default --bitrate 192, range 32..=320)
ninocut codec mp3 .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.mp3 .\sound.wav --session-id <ID> --json

# WAV -> FLAC / FLAC -> WAV
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.flac .\sound.wav --session-id <ID> --json

# decode GIF/WebP/AVI/MP4/WebM (and Matroska subset) to numbered PNG frames
ninocut codec frames .\anim.gif .\frames-out --session-id <ID> --json
ninocut codec frames .\clip.mp4 .\frames-out --audio .\audio.wav --session-id <ID> --json
```

- Positional arguments are input then output; `codec gif` takes an input
  directory of PNG frames and an output `.gif`.
- `codec mp3 --bitrate KBPS` must be `32..=320` (default `192`); values outside
  the range fail typed (`invalid_argument`).
- Existing helpers remain: `codec h264` (PNG sequence -> H.264 MP4, `--audio`
  WAV, `--audio-codec aac|pcm`), `codec webm` (PNG sequence -> VP9/Opus WebM),
  `codec mp4` (PNG sequence -> MJPEG MP4), `codec avi` (PNG sequence -> MJPEG
  AVI), `codec apng` (PNG sequence -> APNG), `codec frames` (decode containers
  to PNG sequence, optional `--audio WAV` extraction).
- `codec.gif`, `codec.webp`, `codec.mp3`, `codec.flac` are session-scoped and
  write output atomically; `codec.capabilities` is global. `codec.probe` and
  `codec.frames` are session-scoped. Use `capabilities --json codec.capabilities`
  or `codec capabilities --json` for exact flags.
- `MediaInfo` (returned by `probe_media`/`probe_media_path`) includes
  additive `video_codec` and `audio_codec` labels (`png`, `gif`, `webp`,
  `jpeg`, `mjpeg`, `h264`, `vp9`; `pcm`, `mp3`, `flac`, `aac`, `opus`,
  `vorbis`) where the probed container exposes them.

## Render output formats

`render start` chooses the format from the output extension and rejects
unsupported combinations with a typed error (never a silent format change).
All outputs stay inside the session folder and are published atomically.

| Extension | Frames | Video / audio | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame (`--frames`/`--frame`) | H.264 with AAC-LC audio (or PCM audio) | Supports `--split N` (2-32), `--audio WAV`, `--normalize-audio`/`--target-lufs`, `--video-quality`, `--audio-bitrate` (16..=192 kbps for AAC), `--encoding-preset` |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio; single-process |
| `.webm` | range or single frame | VP9 video with Opus audio, or silent VP9 | Single-process only; `--split` is rejected; resolved audio/codec mapping is reported in `encoding` |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit `--audio`, `--normalize-audio`, and `--split`; alpha threshold/quantized palette applies |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; no audio/split |

`render start --dry-run` validates the session, project, range, format,
audio plan, encoding options, and fonts, then returns the planned resolution,
frame rate, frame count, output extension/codecs, audio plan, font source, and
warnings with `dry_run: true`; it writes no media and creates no output
directories. `RenderSummary` includes `format`, `video_codec`, and `audio_codec`
alongside the existing output/frame/encoding/audio/warning fields. Use the
`encoding` block in the summary as authoritative for WebM audio bitrate/quality
mapping.

## Engine asset support

`asset import`, `asset relink`, and `project validate` accept these extensions:

```text
png  gif  webp  glb  gltf  mp4  webm  avi  wav  mp3  flac
```

- `png`, `gif`, `webp`: image assets. GIF and WebP decode as the first frame
  for `image` nodes and timeline image clips; animated GIF/WebP timeline
  playback is not implemented.
- `glb`, `gltf`: 3D mesh assets.
- `mp4`, `webm`, `avi`: video assets for `video` nodes and timeline video
  clips (native decode limits apply).
- `wav`, `mp3`, `flac`: audio assets for timeline audio mixing, `timeline audio`,
  and `audio analyze`. `audio analyze <FILE>` also accepts decoded audio streams
  from MP4, AVI, WebM, and Matroska containers.

Other extensions are rejected by `asset import`/`asset relink`
(`invalid_argument`) and reported by `project validate` as
`unsupported_asset_extension`.