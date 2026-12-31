---
name: ninocut-visual-inspection
description: Verify NinoCut frames and timelines with metadata, sampled animation values (inspect --values and animation evaluate), filtered node queries, font list/text measure/user fonts, codec probing with info metadata, full M26 codec/hardware/audio-compose/mastering checks, animated GIF/WebP assets, reference SSIM/PSNR comparisons, storyboard contact sheets, evidence packs, audio/timeline stats (WAV/MP3/AC-3/E-AC-3/WavPack decode-only v1/FLAC/Ogg/HE-AAC/containers), validation stats, and checkpoints.
---

# NinoCut Visual Inspection

Inspection commands require an active session from
`ninocut session start --folder <existing-dir> --json`; pass
`--session-id <ID>` and keep outputs inside the session folder. Use
`--json` and parse the single envelope. Discover flags with
`capabilities --json [COMMAND]` (including `aliases` metadata) rather than
probing. Global non-mutating helpers: `font list`, `text measure`,
`codec capabilities --json`, `codec hardware --json`, and `audio instruments
--json`; `font import`/`font remove` are global mutating. Codec
formats/limits/render outputs are also documented in `docs/codecs.md`.

## Frame, timeline, and sampled-value checks

```pwsh
# metadata for one frame
ninocut inspect --session-id <ID> --frame 120 --backend cpu --json

# metadata for every frame in a range (START:END, end-exclusive)
ninocut inspect --session-id <ID> --timeline 0:300 --backend cpu --json

# add sampled animation values per node/channel at a frame
ninocut inspect --session-id <ID> --frame 30 --values --backend cpu --json

# inspect measured/animated bounds and effective properties for one node
ninocut node show title --frame 30 --session-id <ID> --json
ninocut node bounds title --frame 30 --session-id <ID> --json

# exact sampled values for one node (or one clip) without rendering
ninocut animation evaluate title --frame 30 --session-id <ID> --json
ninocut animation evaluate title --clip intro --frame 10 --path opacity --session-id <ID> --json
```

`animation evaluate NODE [--clip ID] [--path PATH] [--frame N|--time TIME]
[--fps RATE] [--project FILE]` is session-scoped and non-mutating. Without
`--clip` it evaluates the node's active scene animation at the timeline
frame/time (default frame 0, project fps); with `--clip` it evaluates that clip
over the inclusive timeline range `[start, start+duration]` and reports
`active: false` with empty values outside it. Keyframes are clip-relative, so
values are sampled at `timeline_time - clip.start`; the payload includes node,
animated flag, frame/time, clip/active metadata, and values keyed by canonical
property path.

The frame report includes dimensions, alpha statistics, mean luma, perceptual
hash, and render warnings; a timeline report contains metadata for every frame
in the range. `--frame N --values` adds sampled animation values per
node/channel at that frame (same deterministic evaluation as rendering).
`--fps RATE` overrides the project frame rate. Use `--backend cpu` for
deterministic reference checks; `auto`/`gpu` render the full 2D feature set and report `gpu_cpu_fallback` only on explicit adapter limits/validation errors (fixed adapter deterministic within ~6-8 code values of CPU).

Filtered structural/value inspection with `node query` (M24):

```pwsh
ninocut node query --kind text --frame 30 --fps 30 --session-id <ID> --json
ninocut node query --root --visible true --animated true --session-id <ID> --json
ninocut node query --parent root --name-contains card --has-masks true --has-effects true --session-id <ID> --json
```

`node query` supports `--kind`, `--parent ID` or `--root`, `--name-contains`,
`--visible BOOL`, `--animated BOOL`, `--has-masks BOOL`, `--has-effects BOOL`,
and `--frame N --fps RATE`; it returns a deterministic preorder list with
bounds, effective state, and `text_metrics` for text nodes. Use it to plan
inspections instead of filtering `node list` manually.

## Storyboard contact sheets (no custom sheet scripts)

```pwsh
ninocut inspect --session-id <ID> --timeline 0:300 --sheet .\storyboard --step 15 --columns 5 --cell-width 320 --cell-height 180 --backend cpu --json
```

`inspect --timeline START:END --sheet DIR [--step N] [--columns N]
[--cell-width PX] [--cell-height PX]` writes a contact-sheet PNG plus a JSON
manifest (storyboard) using `ninocut-verify`. The manifest maps frames to grid
cells and output paths; read it for frame order and metadata. Use this instead
of writing custom image-grid scripts. Keep DIR inside the session folder.

## Reference comparison

Render or supply a reference PNG, then compare like with like (same backend,
dimensions, fps, assets, fonts, and build):

```pwsh
ninocut inspect --session-id <ID> --frame 0 --reference reference.png --backend cpu --json
ninocut inspect --session-id <ID> --frame 0 --reference reference.png --output report.json --backend cpu --json
```

The report contains global and windowed SSIM (1.0 = identical), RGB PSNR
(absent for identical frames), perceptual hashes with Hamming distance, and
per-pixel difference stats. `--output FILE` writes the same JSON report to disk.
MP4, WebM, Matroska, AVI, and PNG references are decoded with native Rust codecs;
unsupported reference containers return a typed error.

## Evidence packs

```pwsh
ninocut inspect --session-id <ID> --frame 0 --evidence .\evidence --backend cpu --json
ninocut inspect --session-id <ID> --timeline 0:60 --evidence .\evidence --backend cpu --json
```

Technical checks run against the real scene. A pack contains `evidence.json`,
`frame.png`, up to 64 issue crops with sanitized names, optional
`difference.png`, metrics, and relative links. Use the manifest's issue IDs and
bounds to give a vision model only the relevant crops.

## Visual feedback (`inspect --frame N --feedback`)

```pwsh
ninocut inspect --session-id <ID> --frame 30 --feedback --backend cpu --json
ninocut inspect --session-id <ID> --frame 30 --feedback --evidence .\evidence --backend cpu --json
```

Adds a deterministic read-only `feedback` object
(`ninocut.inspect.feedback/v1`) to the inspect report without changing the
report when `--feedback` is absent. It contains a preview reference
(`evidence/frame.png` with `--evidence`, otherwise a bounded PNG thumbnail data
URI <=96x54 px / 24 KiB), visible/evaluated node `objects` with world, visible,
and clipped bounds plus visibility/opacity flags and text metrics, and `issues`
with `code` (`overlap`, `text_overflow`, `offscreen`, `clipped_offscreen`,
`out_of_safe_area`, `invisible_or_zero_alpha`, `zero_size`, `missing_content`,
`missing_asset`), `severity`, `node`/`nodes`, `frame`, `bounds`, `message`,
concrete `suggested_actions` (for example `reduce_font_size`,
`increase_container_height`, `reduce_letter_spacing`, `adjust_position`,
`resize_node`, `adjust_opacity`, `move_inside_safe_area`), and `evidence_crop`.
`overlaps` lists deterministic pairs with intersection rect and priority
(`text_text`, `text_content`, `content_content`). With `--evidence DIR` feedback
crops are written to `DIR/feedback` and linked from each issue; without it,
crop geometry is still reported. Limits: 256 objects/issues, 64 overlaps/crops,
safe area is a 5% frame inset for visible text and `logo`-tagged nodes, bounds
omit effect reach/masks, single static frame only. These are geometric and text
metric heuristics: no OCR, semantic understanding, LLM, or intent claims;
overlaps may be intentional and container/ancestor/precomp/track-matte pairs are
filtered best-effort.

## Motion QA (`project qa`)

```pwsh
ninocut project qa --session-id <ID> --project project.json --json
ninocut project qa --session-id <ID> --frame-range 0:600 --step 2 --json
```

`project qa` is deterministic and read-only (no pixels, no files, no mutation;
schema `ninocut.motion.qa/v1`, `schemas/motion-qa.schema.json`). It samples at
most 300 frames (default step is chosen automatically; explicit steps that
would exceed 300 samples fail `invalid_argument`), defaults to the full project
duration (`0:1` for static projects), validates frame bounds against the
project duration, and aggregates detected frames into end-exclusive issue
`frame_range`s. Checks: `offscreen`/`clipped_offscreen`; `out_of_safe_area`
(visible text and `logo`-tagged nodes outside the 5% inset); `overlap` among
visible painted leaves (excludes groups/containers/precomps/ancestors/matte
pairs; geometric only); `text_hold` for closed text visibility intervals
shorter than `--min-text-hold-frames` (default 45; `fix.duration_frames`;
pre-range open-start intervals and open holds at range end are not reported); `crowd` when more than
`--crowd-threshold` (default 8) visible painted leaves move between consecutive
samples; `judder` for translation acceleration >= 2000 px/s^2 across three
samples (conservative); `flash` from an analytic full-frame solid-color/bounds/
opacity proxy (>=0.35 adjacent change with reversal; not pixel-accurate;
gradients/images/video/HTML/meshes/glyphs/masks/effects excluded); and
`low_contrast` for clear opaque solid text/background pairs with real
ellipse/rounded-rect geometry containment and analytic WCAG
ratio <3.0 (gradients/images/translucency/effects/blends skipped honestly);
adjustment layers that can affect the text/backdrop emit info
`low_contrast_not_evaluated` instead of a confident contrast result.
`pin_validation` is listed as `not_applicable` (no corner-pin/perspective warp
model exists). Issues include `code`, `severity`, `node`/`nodes`, `frame_range`,
`message`, `fix`, `suggested_action`, and `details`; `summary` reports total/
returned/omitted and severity/by-code counts with `truncated`; `heuristics`
documents formulas and limits. `--max-issues` is 1..=1000 (default 256).

## Project validation and audio/timeline inspection

```pwsh
ninocut project validate --stats --session-id <ID> --json
ninocut timeline audio --session-id <ID> --json
ninocut audio analyze .\whoosh.wav --session-id <ID> --json
```

- `project validate` reports diagnostics errors/warnings and reports unused
  assets as warnings; `--stats` adds nodes/roots/depth, animation counts
  (clips/channels/keyframes/modifiers), asset counts (missing/unused),
  inactive/effective visibility, and per-frame active node counts for timelines.
  Asset extensions: `png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`,
  `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `glb`, `gltf`, `mp4`, `mkv`, `webm`, `avi`, `ogv`, `ivf`, `h264`, `hevc`, `h265`, `ts`, `flv`,
  `wav`, `aiff`, `aif`, `aifc`, `caf`, `mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`. Multi-frame
  GIF/WebP assets carry all frames/delays/loop metadata and select frames at
  playhead/source time (finite loops hold last frame).
- `timeline audio` reports audio tracks/clips (asset availability, gain, pan,
  solo, mute, fades, unsupported speed warnings), mix peak/RMS/integrated
  LUFS/clipping, and warnings. Pan is linear balance, fades are linear, mix
  clamps ±1, speed ≠ 1 is skipped with `timeline_audio_speed`. Audio assets may
  be WAV/RF64, AIFF/AIFC, CAF lpcm, MP3, raw AC-3/E-AC-3 (decode-only v1; `.ac3` kind `audio_ac3`, `.ec3` kind `audio_eac3`; mono through 5.1 WAV/SMPTE order without downmix, E-AC-3 primary substream 0 only), raw WavPack (decode-only lossless v1; `.wv` kind `audio_wavpack`; pure-Rust `wavicle` 0.1.0, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, no encoder)/FLAC/Ogg Opus/Vorbis/FLAC, FLAC/ALAC/Opus-in-MP4/M4A.
- `audio analyze <FILE>` accepts WAV/RF64 (PCM, IEEE float, extensible),
  AIFF/AIFC, CAF lpcm, MP3, raw AC-3/E-AC-3 and raw WavPack (decode-only v1), FLAC (including extended 8/16/24/32-bit 1-8 ch),
  Ogg Opus/Vorbis/FLAC, HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A, ALAC-in-MP4/M4A,
  and Opus-in-MP4/M4A plus decoded audio
  streams from MP4, AVI, WebM, and Matroska containers. It reports sample
  rate/channels/duration, peak/RMS dBFS, integrated LUFS (BS.1770-style gated;
  null if <400 ms or silent), clipped sample count, and clipping flag.
- `audio compose --score FILE --output WAV` (`ninocut.music/v1`) and
  `audio master <in> <out>` are session-scoped mutating; inspect their
  payloads: compose reports `output`, `sample_rate`, `channels`, `frames`,
  `duration_seconds`, `peak`, `clipped_samples`, `tracks_rendered`,
  `analysis`; master reports `lufs_before/after`, `peak_dbfs_before/after`,
  `max_gain_reduction_db`, `average_gain_reduction_db`,
  `limiter_max_reduction_db`, `target_reached`, `clipped_samples`, `config`
  (final peak <= ceiling; single-pass limiter-heavy material may report
  `target_reached:false`). `audio instruments` is global non-mutating.
- Render `--normalize-audio --target-lufs -14` without `--mastering` is
  deterministic linear gain + -1 dBFS peak ceiling; `--mastering` (MP4/WebM
  with audio) enables dynamic multiband compressor + 4x true-peak limiter +
  target LUFS (summary `audio.mastering` reports the MasteringReport; silent
  formats reject audio/normalize/mastering/target-lufs). AAC can raise peak
  ≈0.15 dB, so leave headroom.

## Structural inspection

```pwsh
ninocut project info --session-id <ID> --json
ninocut node tree --node root --session-id <ID> --json
ninocut node list --session-id <ID> --json
ninocut animation clip list --session-id <ID> --json
ninocut animation clip show card pulse --session-id <ID> --json
ninocut timeline info --session-id <ID> --json
ninocut asset info logo --session-id <ID> --json
ninocut project export-html --session-id <ID> --frame 45 --fps 30 --backend cpu --output .\frame-045.html --json
```

Codec/asset inspection: `codec probe` recognizes png, png-sequence, gif,
webp, jpeg, avif, heif, qoi, jxl, jpeg2000, netpbm, psd, cur, xbm, xpm, pcx, pict, dpx, cineon, emf, wmf, xwd, sunraster, sgi, wav, avi, mp4, mkv, mp3, flac, ac3, eac3, wavpack, aac-adts, ogg, ogg-theora, webm,
matroska, ivf-vp8, ivf-av1, hevc, prores, dnx, mxf, apv, mpeg2video, mpeg1video, and unknown (unknown files are
reported as `unknown` by probe), and adds an additive `info` object with
container, width/height, frame rate/count, duration, has_video/has_audio,
PNG additive `image_bits_per_channel` (1/2/4/8/16) and `image_color_type`
(grayscale/rgb/indexed/grayscale_alpha/rgba), HEIF/HEIC additive `image_bits_per_channel: 8` and `video_pixel_format: yuv420p`, QOI additive `image_channels` (3|4) and `image_colorspace` (`srgb`/`linear`), JPEG XL additive `image_bits_per_channel` (header bits per sample), `image_color_type` (rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha), `image_channels` (color + Black + alpha), `image_colorspace` (rgb/gray/xyb/unknown/cmyk), and `frame_count: 1` for non-animated inputs (omitted when animated; CMYK/CMS/ICC/limits typed unsupported, malformed/truncated typed decode), JPEG 2000 additive `image_bits_per_channel` (SIZ precision), `image_color_type` (grayscale/grayscale_alpha/rgb/rgba/indexed/yuv/yuva), `image_channels` (component count), `image_colorspace` (rgb/gray/ycbcr/unspecified), and `frame_count: 1` (decode JP2/JPH/raw J2K frame 0; `.jph` decode-only; limits typed unsupported, malformed/truncated/bad-box typed decode), Netpbm additive `image_channels` (source depth) and `image_color_type`, XBM `image_bits_per_channel: 1`/`image_color_type: blackandwhite_alpha`/`image_channels: 1`, XPM bits 8/`rgba`/channels 4, PCX bits 1/2/4/8 + `indexed`/`rgb`/`rgba` + channels 1/3/4 + `image_compression` (`raw`/`rle`), PICT bits pixelSize/component or 1 + `rgb`/`rgba`/`indexed`/`grayscale` + channels 1/3/4 + `image_compression` (`raw`/`packbits`), Sun Raster bits 1/8 + `blackandwhite`/`grayscale`/`indexed`/`rgb`/`rgba` + channels 1/3/4 + `image_compression` (`raw`/`rle`) + `video_bits_per_pixel` 1/8/24/32, SGI RGB bits 8 + `grayscale`/`grayscale_alpha`/`rgb`/`rgba` + channels 1/2/3/4 + `image_compression` (`raw`/`rle`) + `video_bits_per_pixel` 8/16/24/32, XWD bits max-mask-width/index-bits/1/8/16 + `rgb`/`indexed`/`grayscale`/`blackandwhite` + channels 3/1 + `image_compression` `raw` + `video_bits_per_pixel`, DPX bits 8/10/16 + `grayscale`/`rgb`/`rgba` + channels 1/3/4 + `image_compression` `raw` + `video_bits_per_pixel` bit_size*channels, Cineon bits 10 + `rgb` + channels 3 + `image_compression` `raw` + `video_bits_per_pixel` 30, EMF/WMF bits 8 + `rgba` + channels 4 + `image_compression` `metafile` + `video_bits_per_pixel` 32 (WMF probe falls back to format `wmf` with no `info` when records are unsupported), PSD additive `image_channels` (header count), `image_color_type` (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/`cmyk_alpha`), `image_color_mode` (`rgb`/`grayscale`/`cmyk`), and `image_compression` (`raw`/`rle`), DDS additive
`video_bits_per_pixel`/`video_pixel_format`/`image_compression` (`raw`/`bc1`..`bc5`/`bc6h`/`bc7`), KTX2 additive `image_vk_format`/
`image_type_size`/`image_mip_levels`/`video_pixel_format`/`image_compression` (`raw`/`bc1`/`bc3`/`bc4`/`bc5`/`bc6h`/`bc7`/`etc2`/`etc2a`),
audio sample rate/channels/sample frames/duration (Ogg FLAC reports container
`ogg`, `audio_codec: "flac"`, STREAMINFO rate/channels and EOS/STREAMINFO
sample frames/duration; FLAC-in-MP4/M4A reports container `mp4`,
`audio_codec: "flac"`, STREAMINFO rate/channels, additive `audio_bits_per_sample`
and sample frames/durations; ALAC-in-MP4/M4A reports `audio_codec: "alac"`,
`audio_bits_per_sample` (16/24) and sample frames/durations; Opus-in-MP4/M4A
reports `audio_codec: "opus"`, rate 48000, no `audio_bits_per_sample` and
pre-skip-trimmed sample frames/duration; ProRes MOV and DNx MOV with optional PCM16 audio report
`audio_codec: "pcm"`, sample rate/channels, `audio_bits_per_sample: 16`,
audio sample frames/duration and `duration_ms` = max(video, audio); DNx/MXF
video_codec is `dnxhd` for DNxHD CIDs 1235..=1260, `dnxhr` for DNxHR CIDs
1270..=1274, else `dnx`; MXF reports format/container `mxf` and PCM audio `pcm`; APV reports format/container `apv`, `video_codec: "apv"`, `frame_rate`/`duration_ms` null, `frame_count` = Access Unit count, `has_video: true`, `has_audio: false`; malformed/truncated/unsupported APV probe falls back to `format: "apv"` with `info: null`), raw MPEG-2/MPEG-1 video reports content-detected format/container `mpeg2video` or `mpeg1video`, matching `video_codec`, width/height, reduced rational `frame_rate`, `frame_count` = coded access unit count, `duration_ms`, `has_video: true`, `has_audio: false` (start-code detection is not extension based; malformed/truncated/unsupported MPEG probe falls back to the detected format with `info: null`),
audio_profile
(`aac_lc`/`heaac_v1`/`heaac_v2`; HE-AAC v2/PS decode is unsupported while
probe still classifies the ASC), and optional video_codec/audio_codec labels
(absent/null when not derivable). HEVC `hvc1`/`hev1` MP4 probes return
non-null info with video_codec hevc, dimensions, fps, frame count, and codec
fields. `codec capabilities`
(global, no session) reports supported formats including VP8/AV1/HEVC/ProRes/
DNxHD/DNxHR MOV (profiles lb/sq/hq/hqx/444, optional PCM16 audio)/MXF OP1a/OP-Atom VC-3 (same profiles, optional OP1a PCM16 audio, deterministic content-derived IDs/timecode, strict bounded KLV validation, unsupported essence typed `not_implemented`)/raw APV (`apv`; pure-Rust `filmcraft-apv` 0.9.0, profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10, optional fixed `--qp`, `au_size`-prefixed or direct `aPv1` Access Unit decode, <=4096 PBUs/AU, <=100000 frames/16384 side/64M pixels/1 GiB stream/8 GiB RGBA, malformed/truncated/trailing typed decode, unsupported profile/layout/limit typed unsupported, video-only)/raw MPEG-2/MPEG-1 video decode-only v1 (`mpeg2-video`/`mpeg1-video`; pure-Rust `filmcraft-mpeg2v` 0.9.0, no encoder, content-detected `mpeg2video`/`mpeg1video`, 4:2:0/4:2:2 chroma, field-pair weaving, B-frame display order, rational frame rate, odd-dimension crop, limited-range integer BT.601/BT.709 to opaque straight RGBA8, <=1 GiB input/<=100000 frames/<=16384 side/<=64M pixels/<=8 GiB RGBA, 4:4:4 and limits typed unsupported, malformed/truncated typed decode, video-only, not render output)/
Theora/HE-AAC/WebP lossy+animated/JPEG CMYK+L16/Ogg Opus+Vorbis+FLAC encode+decode/
FLAC-in-MP4/M4A (`flac-mp4`) encode+decode/ALAC-in-MP4/M4A (`alac-mp4`) encode+decode/Opus-in-MP4/M4A (`opus-mp4`) encode+decode/MP3 CBR+VBR/raw AC-3+E-AC-3 decode-only v1 (`ac3`/`eac3`; no encoder; 256 MiB coded/64M PCM/1M frames; E-AC-3 primary substream 0 only, AHT/enhanced coupling/stream type 3 typed unsupported)/raw WavPack decode-only v1 (`wavpack`; no encoder; pure-Rust `wavicle` 0.1.0, 256 MiB coded/64M PCM/1M blocks, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported)/extended FLAC/ALAC 16/24-bit, encode/decode availability, limits,
`render_outputs`, and `hardware_acceleration`; `codec hardware --json`
reports `available:false`, `supported:false`, reason, and `software_codecs`.
`codec frames` decodes all new video containers (IVF VP8/AV1, HEVC Annex-B,
ProRes MOV, DNx MOV, MXF, APV, raw MPEG-2/MPEG-1 video `.m2v`/`.mpv`/`.m1v`, Ogg Theora, AVI/MP4/WebM/Matroska MKV H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC) and animated GIF/WebP (all
frames) plus JPEG/PNG to PNG sequences for inspection (JPEG -> one frame;
16-bit PNG input stills are normalized to RGBA8 8-bit PNG frames via the high byte;
audio-only Ogg typed error; raw AC-3/E-AC-3 and raw WavPack are audio-only and rejected typed `invalid_argument`; `--audio WAV` only containers with audio,
including ProRes/DNx MOV/MXF PCM16 audio extraction; silent MXF rejects `--audio` typed `not_found`). DNx decode accepts AVdn/AVdh CIDs 1235..=1260 and 1270..=1274 (8/10/12-bit 4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha, BT.709/BT.2020) with exact-size CBR validation; CBR truncated/trailing samples are typed decode errors. MXF decode accepts OP1a frame-wrapped and OP-Atom clip-wrapped VC-3 (same CIDs/formats) in presentation order to straight RGBA8 and PCM wave/AES3 ST 331 sound (1-8 ch 8000..=192000 Hz) to interleaved PCM16; unsupported picture/sound essence typed `not_implemented`; strict contiguous KLV chain, <=1024 tracks/1M audio chunks, <=100000 frames/16384 side/1 GiB/8 GiB RGBA; malformed/truncated/trailing/overlap/cyclic typed `invalid_argument`. APV decode accepts `au_size`-prefixed Access Unit sequences or a single direct `aPv1` Access Unit, validates bounded PBUs/AUs and profile/chroma/depth conformance, and outputs deterministic single-threaded straight RGBA8 (BT.709/BT.2020 limited/full range, limited-range 4:0:0 expansion, 4444 alpha); malformed/truncated/trailing typed `invalid_argument`, unsupported profile/layout/limit typed `not_implemented`; video-only, no audio (rejects `--audio`). Raw MPEG-2/MPEG-1 video is decode-only v1 via pure-Rust `filmcraft-mpeg2v` 0.9.0 (default features disabled, deterministic single-threaded): start-code detection (sequence header plus sequence extension -> `mpeg2video`, otherwise `mpeg1video`), 4:2:0/4:2:2 chroma, progressive/interlaced frame and field pictures (field pairs woven into one frame), B-frame display order, `repeat_first_field` parsed without duplication, quantiser matrices, rational frame rate incl. extensions, odd-dimension cropping, limited-range integer BT.601/BT.709 conversion to opaque straight RGBA8 with nearest-neighbour chroma upsampling; limits <=1 GiB input, <=100000 frames, <=16384 side, <=64M pixels/frame, <=8 GiB RGBA; 4:4:4 chroma and limits typed `not_implemented`, malformed/truncated/corrupt streams typed `invalid_argument`; video-only, no encoder command, not a `codec convert` target, not a render output.
Asset extensions include png, gif, webp, jpg, jpeg, avif, heic, heif, jxl, jp2, j2k, j2c, jph, glb, gltf, mp4, webm,
avi, mov, m2v, mpv, m1v, ogv, ivf, h264, hevc, ts, aiff, aif, aifc, caf, wav, mp3, ac3, ec3, wv, flac, ogg, opus, m4a; multi-frame GIF/WebP store all frames/timing
and animate on image nodes/timeline clips; CAF lpcm, WAV (including float/extensible/RF64), AIFF/AIFC, MP3, raw AC-3/E-AC-3 and raw WavPack (decode-only v1; kinds `audio_ac3`/`audio_eac3`/`audio_wavpack`, E-AC-3 primary substream 0 only, WavPack `.wv` via pure-Rust `wavicle` 0.1.0, mono/stereo 16/24/32-bit integer and 32-bit float to deterministic PCM16, no encoder)/FLAC/Ogg Opus/Vorbis/FLAC, FLAC/ALAC/Opus-in-MP4/M4A as
timeline/analysis audio; `audio analyze` also accepts extended FLAC,
HE-AAC ADTS/M4A/MP4, FLAC/ALAC/Opus-in-MP4/M4A, ProRes/DNx MOV PCM16 audio, and MXF PCM16 audio (`format: mxf`). Render outputs can be `.mp4` (H.264/AAC-LC/HE-AAC v1/PCM,
HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` plus AAC-LC/HE-AAC), `.mkv` (Matroska H.264/HEVC/AV1/VP9 + optional AAC-LC/HE-AAC v1/Opus/FLAC), `.mov` (ProRes
422 HQ with optional PCM16 audio via `--audio WAV --audio-codec auto|pcm`; silent without audio; DNx MOV is created by `codec dnx`, MXF by `codec mxf`, raw APV by `codec apv`, and raw MPEG-2/MPEG-1 video is decode-only v1 and decodes as a `.m2v`/`.mpv`/`.m1v` video-only asset; none are render outputs), `.png` (one
frame), `.jpg`/`.jpeg` (one JPEG still frame), `.webm` (VP9/Opus default or
AV1/Opus with `--video-codec av1`, or silent), `.gif` (animated, silent), or
`.webp` (single-frame lossless);
`--split N` works for all formats (single-frame PNG/JPEG/WebP fail typed
frame-count error), `--mastering` works for MP4/WebM/MKV/MOV with audio. Use
`render start --dry-run` to validate a plan (`dry_run: true`, `warnings`
empty on a valid plan; invalid combinations fail typed, no writes) and read
`format`/`video_codec`/`audio_codec` (plus `audio.mastering` when enabled)
in render summaries. Codec helpers (session-scoped atomic)
`codec vp8|av1|hevc|prores|dnx|mxf|theora|heaac|jpeg|ogg|mp3|flac|webp|gif|convert`
produce outputs for inspection; `font list --contains TEXT`, `text measure
...`, and `audio instruments` (global non-mutating) inspect fonts, text layout,
and built-in music instruments without rendering.

`project export-html` exports the complete evaluated frame as inert standalone
HTML with per-node parity metadata and comments (current sampled values,
evaluated transforms, clips/keyframes/easing, masks/gradients/effects, timeline
overlay metadata); see the `html-scenes` skill. It is for reading a frame's
objects/styles/animations, not a browser pixel-parity guarantee.

## Checkpoints

```pwsh
ninocut checkpoint create --session-id <ID> --label before-grade --json
ninocut checkpoint list --session-id <ID> --json
ninocut checkpoint compare --session-id <ID> <id-a> <id-b> --json
ninocut checkpoint restore --session-id <ID> <id> --json
```

Checkpoints are hash-verified scene snapshots. Restoring rewrites the project
scene (or scene file) only after the snapshot hash validates. They are the only
history mechanism; no separate history format exists.

## Rules

- Compare like with like: same backend, dimensions, frame rate, assets, and
  font bytes. Pin `NINOCUT_FONTS` for reproducible typography; check
  `status --json` for `fonts` (`source`, `faces`/`face_count`,
  `families`/`family_count`, `family_names`, `ninocut_fonts`, `sources`, and
  optional `error`), `font list --contains TEXT` for real families, and `text
  measure` for layout/box/bounds/warnings without rasterizing. An invalid
  explicit `NINOCUT_FONTS` directory makes render/inspect/`font list` fail typed
  `invalid_argument` while `status` reports `fonts.error`.
- Treat a render warning as a defect unless the limitation is explicitly
  accepted and documented. `render start --strict-warnings` (alias
  `--fail-on-warning`) fails typed with any warning and does not leave
  incomplete output. Check render warnings and `encoding`/`audio`/split/limiter
  reports for the selected format. Render warning codes:

| Code | Trigger / behavior |
| --- | --- |
| `clip_approximated` | Axis-aligned approximation of a rotated clip: emitted for a precomposition instance with painted content whose world transform is rotated (isolation clip uses a conservative target-space AABB). Rotation is detected when `\|m12\| > 0.0001` or `\|m21\| > 0.0001`. Masks themselves (including rounded-rect image/group masks) transform with the full affine and are exact on CPU/GPU. Image nodes (all fits: `fill`, `cover`, `contain`, `none`, including non-zero native `corner_radii`) and video nodes clip in node-local rounded-rect/rect space on CPU/GPU, including rotated and scaled nodes/groups, and do not emit this warning; `fit: fill` avoids the fit clip for unrounded full-box images. Fails `--strict-warnings`. |
| `approximated_corner_radii` | Rect `corner_radii` are non-uniform when `max - min > 0.0001`; the renderer approximates all four corners with the minimum radius and warns. Uniform radii (within `0.0001`) do not warn. In project JSON, omitted `corner_radii` fields default to 0, which can make radii non-uniform; specify all four values or use the CLI's uniform `corner_radius`. Image `corner_radii` are always exact for all four corners and never emit this warning. Use a path for truly different corners. Fails `--strict-warnings`. |
| `unsupported_stroke_on_text` | Text node has `material.stroke` or `material.stroke_gradient`; the stroke is skipped deterministically on CPU and GPU. Fails `--strict-warnings`; build outlined lettering from path contours. |
| `audio_clipping` | Prepared audio has at least one interleaved sample with normalized `abs >= 1.0` (for PCM16 source samples divided by 32768 this means `-32768`; `+32767` is `0.99997`), or timeline mixing clamped pre-clamp samples (`clipped_samples > 0`). With `--audio WAV` and no processing it reports full-scale/clipped samples already present in the supplied source soundtrack, not clipping introduced by NinoCut; `--normalize-audio`/`--mastering` can lower peaks below full scale but cannot undo distortion already in the source. Distinguish source, mix, and processing with `audio analyze`/`timeline audio`, summary `audio.analysis` (final), `audio.analysis_before` (pre-normalize/mastering when present), and timeline `audio.clipped_samples`/`audio.pre_clamp_peak`. Fails `--strict-warnings`. |
| `missing_font`, `missing_glyph`, `text_truncated`, `text_error` | Text warnings: requested family missing/fallback, missing glyph in family, lines hidden by `max_lines` or box/canvas clipping, text layout/rasterization failure. |
| `missing_asset`, `missing_video_asset`, `missing_precomp`, `missing_3d_asset` | Referenced image/video/precomp/3D asset missing or not decoded; node content is not painted. |
| `effect_radius_clamped` | Blur, shadow blur, or glow radius is finite and > 128 target pixels; clamped to 128. |
| `unsupported_stroke` | Stroke on image/video/html/mesh3d/group skipped (strokes render only for rect, ellipse, path). |
| `unsupported_effect_on_group` | Native effects on group or materialized HTML-with-children not rendered; apply effects to leaf nodes. |
| `degenerate_shape`, `invalid_stroke`, `no_fill` | Zero/negative content size not drawn; non-finite/negative stroke width skipped; path/shape has no fill or stroke material. |
| `gpu_cpu_fallback` | GPU backend returned explicit `RenderError::Gpu` (adapter/data limit, >64 masks on one layer, texture/validation error); CPU reference rendered instead and `backend` reports `cpu`. |
| `partial_render_fallback` | `render_dirty` could not use region rendering (invalid/non-finite dirty rect, mismatched previous frame, unsupported region) and rendered the full frame instead. |
| `gpu_3d_unavailable`, `gpu_3d_fallback`, `3d_render_error`, `3d_camera_error` | 3D GPU renderer unavailable/failed (CPU 3D used); 3D render failed or no usable camera; node not painted. |
| `invalid_index`, `degenerate_triangle`, `missing_uv_set`, `missing_normal_uv_set`, `missing_skin_attributes`, `incomplete_primitive_data`, `unsupported_primitive_mode`, `texture_unavailable`, `texture_decode_failed`, `invalid_material_value`, `unsupported_texture_uv_set`, `invalid_light`, `light_budget_exceeded` | 3D renderer diagnostics forwarded from CPU/GPU 3D: invalid indices, degenerate triangles, missing UV/skin attributes, incomplete primitives, skipped primitive modes, missing/undecodable textures, invalid material/light values, texture maps using a non-base UV set sampled with the base UV set, light budget exceeded. |
| `html_compile_error`, `html_empty_box`, `html_clip_approximated`, `html_overflow`, `html_blur_clamped`, `html_text_shadow_error`, `html_text_error`, `html_border`, `html_outline`, `html_box_shadow_inset` | HTML/CSS subset warnings: compile failure, non-positive box, rotated overflow clipping approximation, overflow clipping to node box, clamped text/box shadow blur, text-shadow/text rasterization failure, `html_border` only for border approximations (dashed/dotted side exceeding 256 segments scales its period; dashed/dotted or differing per-side borders with `border-radius > 0` are clipped to the rounded outer rect; uniform solid rounded borders and zero-radius per-side/pattern borders are exact), `html_outline` only for outline approximations (dashed/dotted outline side exceeding 256 segments scales its period; dashed/dotted outlines with `border-radius > 0` are clipped to the rounded outer rect; solid rounded outlines and zero-radius outline patterns are exact), `html_box_shadow_inset` only for inset box-shadow rounded-corner approximation (uniform circular radius derived from the top-left border-radius; elliptical/non-uniform corners and exact inner corner curves are not modeled). |
| `html_unsupported_property`, `html_unsupported_value`, `html_unsupported_at_rule`, `html_unsupported_element`, `html_invalid_selector`, `html_invalid_declaration`, `html_invalid_value`, `html_undefined_custom_property`, `html_malformed_css`, `html_malformed_html`, `html_duplicate_id`, `html_sanitized_id`, `html_grid_placement_fallback`, `html_layout_fallback`, `html_complexity_limit` | HTML/CSS parser/layout diagnostics prefixed `html_` (message includes selector/source position where available). `html_complexity_limit` reports deterministic selector or `var()` complexity budgets (`html_` diag message names the budget; selectors are skipped/non-matching and declarations fall back). Text-decoration styles `dashed`/`dotted`/`double`/`wavy` and `from-font` emit `html_unsupported_value` and fall back; invalid/duplicate/negative values emit `html_invalid_value` and fall back; propagation beyond 16 active decorations per text run is capped with `html_layout_fallback`. |
| `html_materialized_text_shadow_unsupported`, `html_materialized_background_image_unsupported`, `html_materialized_box_shadow_unsupported`, `html_materialized_border_unsupported`, `html_materialized_outline_unsupported`, `html_materialized_word_spacing_unsupported`, `html_materialized_text_indent_unsupported`, `html_materialized_justify_unsupported`, `html_materialized_vertical_align_unsupported`, `html_materialized_text_overflow_unsupported` | Materialized HTML scene nodes cannot paint these properties (including outer and inset box-shadow); rounded per-side or dashed/dotted borders are skipped in materialization (uniform solid borders including uniform radius become a native stroke rect, zero-radius per-side/pattern borders become `border-<n>` fill rects); rounded dashed/dotted outlines are skipped in materialization (uniform solid outlines including uniform radius become a native stroke rect, zero-radius outline patterns become `outline-<n>` fill rects); non-zero CSS word-spacing is omitted from materialized text because native `SceneTextStyle` has no word-spacing field; non-zero CSS text-indent on the enclosing block container is baked into materialized text-line placement and wrapping geometry, but native `SceneTextStyle` has no text-indent field, so materialized text also emits `html_materialized_text_indent_unsupported`; justified lines keep baked fragment placement and expanded line boxes, but native `SceneTextStyle` has no per-line justification expansion, so lines with justified collapsed-space expansion also emit `html_materialized_justify_unsupported`; non-baseline CSS vertical-align is baked into materialized placement and expanded line boxes, but native scene nodes carry no vertical-align semantics, so any element with a non-baseline computed vertical-align also emits `html_materialized_vertical_align_unsupported`; single-line CSS text-overflow: ellipsis truncation is baked into materialized text nodes (kept prefix plus U+2026 with re-measured width), but native SceneTextStyle has no text-overflow field, so each truncated text run also emits `html_materialized_text_overflow_unsupported`. |
| `timeline_clip_without_asset`, `timeline_missing_asset`, `timeline_video_decode`, `timeline_invalid_clip_id` | Timeline clip skipped: no asset reference, asset missing from map, video decode failed, or clip id not usable as overlay node id. |
| `scene_video_probe`, `scene_video_source_time`, `scene_video_asset_conflict`, `scene_video_decode` | Scene video prepare warnings: asset probe failed/no video stream, invalid/non-finite/overflow source time, multiple scene nodes using the same video asset at different source frames (asset map holds one frame; last node wins), frame decode failed. |
| `timeline_audio_decode`, `timeline_audio_stream` | Timeline audio asset probe/decode failed or has no audio stream; clip skipped. |
| `timeline_audio_speed`, `timeline_audio_missing_asset`, `timeline_audio_format`, `timeline_audio_range` | Timeline audio mix skipped/partially used: speed != 1.0, missing asset reference/asset, not mono/stereo PCM16 whole frames or no samples, invalid/out-of-source-range start. |

  `audio_clipping` with external `--audio WAV` and no processing reports
  full-scale/clipped samples already in the supplied source soundtrack, not
  clipping newly introduced by NinoCut; pre-check with `audio analyze <file>`
  or `timeline audio`, and compare summary `audio.analysis`,
  `audio.analysis_before`, and timeline `audio.clipped_samples`/`pre_clamp_peak`.
- Current documented limitations to check before claiming parity: text
  supports `font_style: normal|italic|oblique` (CLI `--font-style`) and
  `Italic`/`Oblique` family-suffix aliases; face selection picks the closest
  available face across system/bundled/user fonts; when the selected face is
  upright, cosmic-text applies its synthetic 14-degree fake-italic skew for
  italic/oblique requests (advances unchanged), with no synthetic emboldening
  (import a true italic-only face with `font import` if needed and select by
  family, explicit style, or suffix); `font list` exposes `faces` style
  metadata and `text measure` echoes `font_style`; image nodes support
  native `corner_radii` (CLI `--corner-radius` / alias `--corner-radii`
  and per-corner flags) as an exact local rounded clip on CPU/GPU incl.
  rotated/scaled nodes/groups, with all four radii exact and no
  `clip_approximated` when radii are set (hard clip only: no border,
  background fill, or feather; image strokes remain unsupported). Non-`fill`
  image fits and video nodes use exact local rect clips on CPU/GPU too, so
  rotated/scaled image/video nodes never emit `clip_approximated`;
  `clip_approximated` remains only for rotated precomp isolation clips while
  mask geometry itself is affine-exact;
  group masks clip composed children on CPU/GPU/partial dirty renders with
  nested intersection; HE-AAC v2/PS encode/decode is unsupported (HE-AAC v1
  is AAC-LC core + SBR mono/stereo in ADTS/M4A/MP4).
- `session list --json` skips stale/unavailable discovery entries quietly and
  reports `skipped` and `unavailable` payload entries; human mode prints the
  warnings on stderr.
- Do not claim visual quality from a single thumbnail; inspect multiple frames,
  transitions, alpha, bounds, and out-of-bounds content, plus contact sheet and
  sampled values where motion is involved.
- After external `project.json` edits, run `project validate --stats` and
  re-inspect/render; the in-memory frame cache is keyed by content hashes, not
  a claim about external reloads.
- Stop sessions with `session stop --id <ID>` to flush the watcher save.
- Exit codes: 0 success, 2 invalid_argument (flags/values, codec decode/
  encode/limit errors, render codec unsupported, inapplicable convert/mastering
  flags), 10 not_implemented (stubs, codec-command unsupported profiles/
  codecs/rates/channels), 20 not_found (missing entities, unknown/inactive
  session ID), 30 invalid_state (missing session flag/outside-folder/
  conflicting state), 40 I/O, 50 internal (including render encode failures).
  Read the envelope's `error`/`warnings`.
