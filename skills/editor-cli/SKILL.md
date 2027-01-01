---
name: ninocut-editor-cli
description: Authoritative agent manual and zero-trial playbook for NinoCut's AI-agent-first JSON CLI covering sessions, capability discovery and flags metadata, nodes including bulk node import/query and per-node plugin effects (keyframed params via generic scalar/bool/color/vec2/vec3/vec4 plugin_effect channels), anchor/pivot, text/fonts/user font import and text measurement, animation clips/channels/modifiers/evaluation including generic vec2/vec3 channels, full M28 codecs (VP8/AV1/HEVC/ProRes/Theora/HE-AAC/WebP/MP3/FLAC-32/Ogg/music/mastering/hardware-framework), M35 DNxHD/DNxHR MOV (`codec dnx`) + MXF VC-3/PCM (`codec mxf`) + raw APV (`codec apv`) + raw MPEG-2/MPEG-1 video decode-only v1, audio effect plugins, persistent plugin state and custom output dimensions, animated image assets, render formats (incl. MOV/OGV/IVF/HEVC)/all-format split/dry-run/mastering/audio-effect, validation, inspection, contact sheets, errors, GPU parity/region/3D counters including node plugin effects on the GPU path via bounded scratch readback/upload, performance, cache, and resource limits.
---

# NinoCut Editor CLI — Authoritative Agent Manual

NinoCut is a headless, deterministic, AI-agent-first video editor. Use explicit
CLI commands instead of hand-editing `project.json`. Every command accepts the
global `--json` flag and prints exactly one `ninocut.cli/v1` envelope on
stdout (logs/progress go to stderr); the sole documented streaming exception
is `ninocut events --follow --json`, which prints one compact
`ninocut.event/v1` record per stdout line flushed per event (see "Live event
stream"). `ninocut --help` starts with the agent notice:

```text
If you are a AI agent run: ninocut --get-skills --dir "path" for skills.
```

Read every response's `ok`, `error`, and `warnings` fields and check the exit
code. Never parse human output in automation. This manual is compact; full
flag tables live in `docs/editor-cli.md`; codec formats, limits, encode/decode behavior, and render/asset support live in `docs/codecs.md`. M25 added JPEG/Ogg codecs, `codec convert`, `font list`, `text measure`, and `animation evaluate`; M26 adds VP8/AV1/HEVC/ProRes/Ogg Theora/WebP lossy+animated/HE-AAC/MP3 VBR+gapless/extended FLAC/Vorbis encode and multichannel Ogg, `codec hardware`, animated GIF/WebP assets, all-format `--split`, render `--mastering`, `audio instruments`, `audio compose`, `audio master` (music arranger + mastering), full 2D/3D GPU parity, and `font import`/`font remove`. M35 adds `codec dnx` (DNxHD/DNxHR MOV encode/decode, optional PCM16 audio), `codec mxf` (MXF OP1a/OP-Atom VC-3 encode/decode, optional PCM16 audio), `codec apv` (raw RFC 9924 APV encode/decode, profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10, optional fixed QP, video-only, no fps/audio flags), `codec apv` (raw APV), raw MPEG-2/MPEG-1 video decode-only v1 (`.m2v`/`.mpv`/`.m1v`, start-code content detection `mpeg2video`/`mpeg1video`, no encoder), and `codec probe` `dnx`/`mxf`/`apv`/`mpeg2video`/`mpeg1video` container support. Exactly eight bundled skill folders (`SKILL.md`) plus `skills/README.md` ship with NinoCut.

## 0. Zero-trial playbook (start here)

### First commands (discover before authoring)

Run these before experimenting; they are global unless noted:

```pwsh
ninocut --help                                      # agent notice + documented env vars
ninocut --get-skills --dir .\skills --json          # extract bundled + enabled plugin skills, then read .\skills\editor-cli\SKILL.md
ninocut capabilities --json                         # every command path + implemented metadata
ninocut capabilities --json render.start            # exact flags/defaults/aliases/possible values
ninocut status --json                               # engine status + fonts block
ninocut font list --contains "Noto" --json          # real font families loaded by the render font source
ninocut codec capabilities --json                   # authoritative codec formats/limits/render_outputs/hardware status
ninocut codec hardware --json                       # global: hardware codec status (available:false in CI; optional Windows MF H.264 backend; no fake acceleration)
ninocut audio instruments --json                    # global: 13 built-in deterministic music instruments
```

Inside a session, the first checks are `project validate --stats`,
`render start --dry-run`, and (for inspection) `inspect --frame --values`.
Use `ninocut capabilities --json <command>` (canonical dotted path as one
argument) instead of guessing flags. All text/codec formats, limits, and
constraints are in `docs/codecs.md` and `codec capabilities --json`.

### Copy-paste minimal workflow (project -> node/text -> animation -> audio -> render)

Create an existing session folder first; `session start` never creates it.
The session start JSON returns the id as `data.id`; substitute it for `<ID>`
below. All source/output paths must stay inside `.\work`.

```pwsh
New-Item -ItemType Directory -Force .\work | Out-Null
ninocut session start --folder .\work --label zero-trial --json   # use data.id as <ID>

ninocut project create "Zero Trial" --session-id <ID> --json
ninocut project update --width 1280 --height 720 --fps 30 --background "#0b1020" --session-id <ID> --json
ninocut node create --kind rect --id bg --size 1280,720 --fill "#0b1020" --session-id <ID> --json
ninocut node create --kind text --id title --content "Hello NinoCut" --font-family "Noto Sans" --font-size 72 --font-weight 700 --text-color "#ffffff" --max-width 900 --text-align center --position 640,260 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut text measure --content "Hello NinoCut" --font-family "Noto Sans" --font-size 72 --font-weight 700 --align center --max-width 900 --anchor 0.5,0.5 --anchor-mode pivot --json

ninocut animation clip add title --id intro --duration-frames 30 --session-id <ID> --json
ninocut animation channel add title intro --path opacity --frame 0 --value 0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title intro --path opacity --frame 10 --value 1 --easing ease-in-out --session-id <ID> --json
ninocut animation keyframe add title intro --path opacity --frame 30 --value 1 --session-id <ID> --json
ninocut animation evaluate title --frame 5 --session-id <ID> --json
ninocut animation evaluate title --clip intro --frame 15 --path opacity --session-id <ID> --json

ninocut audio synth --output .\work\tone.wav --waveform sine --duration 1 --frequency 440 --amplitude 0.4 --session-id <ID> --json
ninocut asset import .\work\tone.wav --id tone --session-id <ID> --json
ninocut timeline create --duration 1 --fps 30 --session-id <ID> --json
ninocut timeline track add --id audio.main --kind audio --gain 0.8 --pan 0 --session-id <ID> --json
ninocut timeline clip add audio.main --id bed --kind audio --asset tone --start 0 --duration 1 --fade-out 0.2 --session-id <ID> --json
ninocut timeline audio --session-id <ID> --json

ninocut project validate --stats --session-id <ID> --json
ninocut inspect --frame 5 --values --backend cpu --session-id <ID> --json
ninocut render start --output .\work\out.mp4 --frames 0:30 --fps 30 --quality preview --dry-run --session-id <ID> --json
ninocut render start --output .\work\out.mp4 --frames 0:30 --fps 30 --quality preview --backend cpu --strict-warnings --session-id <ID> --json
# native temporal motion blur (scene motion_blur or CLI overrides; CLI > scene > default)
ninocut render start --output .\work\out-mb.mp4 --frames 0:30 --fps 30 --motion-blur --shutter-angle 180 --motion-blur-samples 8 --backend cpu --session-id <ID> --json
ninocut session stop --id <ID> --json
```

Iterate in this order: author -> `project validate --stats` -> `node show/bounds`
/ `animation evaluate` -> `inspect --frame --values` / `inspect --timeline
--sheet` -> `render start --dry-run` -> `render start` (read warnings, use
`--strict-warnings` for deliverables) -> inspect output -> checkpoint or fix.

### Decision tree: which anchor mode?

- **New scene/layout, text, or motion needing centered pivots and predictable
  rotation/scale** -> `--anchor-mode pivot`, set `--anchor 0.5,0.5` (or the
  desired normalized pivot) and set `--position` to the pivot location.
- **Existing project or legacy-compatible scene** -> `legacy` (default,
  omitted from JSON). The anchor applies twice; bounds shift by
  `-2*anchor*size`. Use pivot only when you want deterministic transforms.
- Formula: legacy `x=[px-2*ax*W, px+(1-2*ax)*W]`; pivot
  `x=[px-ax*W, px+(1-ax)*W]` (y analogous).

### Decision tree: which value kind for an animation path?

| If the path is... | Value kind | Pass as |
| --- | --- | --- |
| `opacity`, `style.font_size` (>0), `style.letter_spacing`, `corner_radius`, `stroke.width` (>=0), `generic.scalar:*` | scalar | finite number |
| `visible`, `generic.bool:*` | bool | `true`/`false` (holds earlier value on segments) |
| `fill_color`, `style.color`, `stroke.color`, `generic.color:*` | color | `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa` or JSON `{r,g,b,a}` |
| `size`, `generic.vec2:*` | vec2 | `x,y` or `[x,y]` |
| `transform.position/rotation/scale`, `generic.vec3:*` | vec3 | `x,y,z`, `[x,y,z]`, or `x,y` (z=0) |
| `generic.vec4:*` | vec4 | `x,y,z,w` or `[x,y,z,w]` |
| `transform` | transform | JSON with optional `position`, `rotation`, `scale`, `anchor` (include all fields you mean) |

### Decision tree: which codec/command?

- Codec format/metadata? `codec probe <file>` returns `format` (including
  ivf-vp8, ivf-av1, hevc, mpegts, flv, prores, dnx, mxf, apv, mpeg2video, mpeg1video, ogg-theora, aac-adts, ac3, eac3, wavpack) + `info` (APV format/container `apv`, `video_codec: apv`, `frame_rate: null`, `frame_count` = Access Unit count; raw MPEG-2/MPEG-1 video format/container `mpeg2video`/`mpeg1video`, matching `video_codec`, width/height, reduced rational `frame_rate: [num, den]`, `frame_count` = coded access unit count, `duration_ms`, `has_video: true`, `has_audio: false`). Capabilities?
  `codec capabilities`; hardware status? `codec hardware` (global; honestly
  reports optional Windows MF H.264/HEVC availability with software fallback;
  available:false on hosted CI).
- Single image conversion? `codec convert <in> <out>` for PNG/JPEG/WebP/BMP/
  DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (`.pict`/`.pct`)/DPX/Cineon/EMF/WMF/XWD/Sun Raster (`.ras`/`.sun`)/SGI RGB (`.sgi`/`.rgb` targets, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha)/TIFF/OpenEXR/HDR (`.hdr`/`.pic`)/ICNS/AVIF/HEIC/HEIF/QOI/JPEG 2000 (`.jp2`/`.j2k`/`.j2c` lossless targets, `.jph` decode-only/rejected typed; pure-Rust `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT auto/3 levels/1 layer/LRCP; `.jp2`/`.j2k`/`.j2c`/`.jph` sources decode frame 0 straight-alpha RGBA8 incl. lossy 9-7; 16,384 side/64 Mi px/256 Mi input-output/512 Mi working limits typed unsupported; probe `jpeg2000` + bits/channels/color_type/colorspace)/Netpbm (`.ppm`/`.pnm`)/PSD (`.psd`) targets (JPEG XL `.jxl` is decode-only and rejected as a target) from PNG/JPEG/WebP/GIF (first frame)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT (`.pict`/`.pct`)/DPX/Cineon/EMF/WMF/XWD/Sun Raster (`.ras`/`.sun`)/SGI RGB (`.sgi`/`.rgb`/`.bw`/`.rgba`, verbatim/RLE 1..=4 channels)/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode 512-padded/`PICT`-prefixed/trimmed v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct, regions, clipping/crop/scaling; unsupported opcodes/layouts typed)/DPX (`.dpx`, deterministic big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048 dropping alpha; decode single-element Luma/RGB/RGBA/ABGR 8/10/16-bit raw packed/filled A/B, strict header/offset/padding/bounds; multi-element/RLE/YCbCr/unsupported descriptors/packing/limits typed)/Cineon (`.cin`, deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 dropping alpha; decode strict 1024-byte headers, 3-channel 10-bit RGB big-endian 32-bit words with validated eol/eoi padding, round-to-nearest scaling, typed unsupported for other bit sizes/channels/packing/interleave/sign/sense/limits)/EMF (`.emf`, deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` with bottom-up 32-bit BGRA dropping alpha; decode strict little-endian headers/4-byte-aligned records/EOF and raster subset `BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` onto opaque white RGBA8, typed unsupported for other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster/limits)/WMF (`.wmf`, deterministic 22-byte placeable + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` with bottom-up 32-bit BGRA dropping alpha; decode strict placeable/standard headers, word records, `META_EOF` and raster subset `DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB` onto opaque white RGBA8, typed unsupported for without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version 0x0100/limits)/TIFF/OpenEXR/HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (`.jxl`, decode-only; not a target)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`, `.jph` decode-only source; strict trailing/`ihdr`-`SIZ`)/Netpbm (P1-P7)/PSD (`.png` targets accept `--bit-depth 8|16`: 16-bit PNG inputs preserved exactly, 8-bit sRGB upsampled by v*257, EXR/HDR linear clamped + sRGB OETF); HEIC/HEIF encode is opaque-only (quality 1..=100 default 80) and rejects non-opaque alpha/alpha auxiliary items/sequences/grid/10-bit/HDR typed; CUR shares the ICO parser/selection (entry hotspots validated inside bounds and ignored for rendering; `--hotspot x,y` default 0,0 validated inside the image for encode); XBM is strict 7-bit ASCII 1-bit (1 opaque black, 0 transparent; encode bit 1 for alpha>=128, RGB discarded); XPM is strict XPM3 (`#RGB`/`#RRGGBB`/`#RRGGBBAA`/`None`/`background`, keys c/m/s/g/g4, 1..=4 char symbols, <=65,536 colors; XPMEXT/named colors/other hex lengths typed unsupported; lossless `#rrggbb`/`#rrggbbaa` encode); PCX decodes versions 0/2/3/4/5 raw/strict per-plane-row RLE (1/2/4-bit 16-color indexed bpp*planes<=4, 8-bit 256-color VGA-palette indexed, 8-bit 3-plane RGB, 8-bit 4-plane straight RGBA; bpp>8/planes>4/unsupported layouts typed unsupported) and encodes deterministic PCX v5 24-bit RGB RLE dropping alpha; Sun Raster decodes big-endian 32-byte headers (types 0/1 raw BGR, 2 continuous byte-run RLE with 0x80 0x00 literal escape and count+1 runs crossing rows, 3 raw RGB), depths 1/8/24/32, equal-RGB colormaps (depth 1 2 entries, depth 8 up to 256 entries), grayscale/black-and-white defaults, 16-bit padded rows, and a leading ignored pad byte with opaque alpha for 32-bit; TIFF/IFF/experimental/unknown types, raw/unknown colormaps, truecolor colormaps, and other depths typed unsupported, and encodes deterministic RT_STANDARD type 1 24-bit BGR raw dropping alpha; SGI RGB decodes strict 512-byte big-endian headers (magic 474, storage 0/1, bpc 1 only with bpc=2 16-bit typed unsupported, dimension 1/2/3 validated against zsize 1..=4, colormap 0 only, pixmin/pixmax/dummy/imagename ignored), bottom-to-top no-padding planar rows (SGI lower-left origin), 1..=4 channels to straight RGBA8 (opaque grayscale / grayscale+straight alpha on dimension 3 / opaque RGB / straight RGBA), exact verbatim bytes, and strict per-row RLE STARTTAB/LENGTHTAB absolute offsets after header with nonzero ranges inside file, trailing bytes rejected, shared/non-monotonic rows accepted per spec, and strict packets (0x00 terminator, high-bit literals 1..=127, low-bit runs 1..=127, 0x80 rejected, exact width, no truncation/overrun/trailing), and encodes deterministic verbatim 24-bit RGB dropping alpha; .bw/.rgba are decode/asset-only; XWD decodes always-big-endian version 7 headers and XWDColor tables (byte_order at offset 28 only selects LSBFirst 0/MSBFirst 1 pixel data word/bit order; other values typed decode errors), header_size >= 100 (window name ignored), exact color table + data length, ZPixmap 1/8/16/24/32 TrueColor masks/indexed/grayscale, optional TrueColor tables <= 65,536 entries validated and ignored, XYBitmap 1-bit, and XYPixmap planes depth 1..=32 with Xlib xoffset/bitmap_unit/bitmap_pad/bit_order/byte_order normalization and rounded stride validation to opaque RGBA8 alpha 255, strict palette/masks/padding/bounds with DirectColor/unsupported variants typed unsupported, and encodes deterministic big-endian header + byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks dropping alpha; QOI is deterministic lossless colorspace-0 (channels 3 opaque/4 preserving straight alpha); JPEG XL (`.jxl`, decode-only, pure-Rust `jxl-oxide` 0.12.6 `default-features = false`: no rayon/threads/CMS/C/FFI) decodes raw codestreams (`ff 0a`) and JXL box containers (12-byte signature box), keyframe 0/first displayed frame only (animated inputs ignore later frames/timing), oriented and requested as sRGB with built-in enum conversions, to straight-alpha RGBA8 (grayscale/RGB expand opaque, first alpha preserved straight with associated alpha un-premultiplied, extra channels after the first alpha ignored); CMYK (Black extra channel), unsupported colour/CMS/ICC conversions, and limits (16,384 side, 64 Mi pixels, 256 Mi input/output, 512 Mi working tracker) are typed `unsupported` (`not_implemented` in CLI), malformed/truncated/bad-box/missing-frame typed `decode` (`invalid_argument`); there is no encoder (`.jxl` convert targets rejected; `codec frames --audio` rejected); probe reports `jxl` + `image_bits_per_channel`/`image_color_type`/`image_channels`/`image_colorspace` and `frame_count: 1` for stills; Netpbm decodes P1-P7 (PAM straight alpha, MAXVAL 1..=255, >255/16-bit and unknown tuples typed unsupported) and encodes deterministic PPM P6 RGB8 dropping alpha; PSD decodes flattened PSD v1 composites (RGB/Grayscale/CMYK, 8/16-bit, Raw/RLE PackBits; skipped color mode/resources/layers, 16-bit high byte, naive CMYK-to-RGB, straight alpha per channel convention, extra channels ignored opaque), encodes deterministic minimal PSD v1 RGB8/RGBA8 Raw preserving alpha, rejects malformed/truncated/RLE-overflow/trailing typed and returns typed unsupported for PSB v2/bitmap/indexed/duotone/Lab/multichannel/ZIP/limits (no layer edit/write); use `codec jpeg` for PNG <->
  JPEG (CMYK/YCCK/L12/L16 decode), `codec webp` for lossless/lossy still or
  PNG sequence -> animated WebP (`--lossy`, `--fps`, `--once`), `codec gif`
  for PNG sequence -> animated GIF. GIF output is not a `codec convert` target.
- Single audio conversion? `codec convert <in> <out>` for WAV/MP3/FLAC/AIFF/
  AIFC/CAF/Ogg (Opus, Vorbis, or FLAC via `--codec`; FLAC `.ogg`/`.oga`)/HE-AAC `.aac`/`.m4a`/FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`)/ALAC-in-MP4 `.m4a`/`.mp4` (`--codec alac`)/Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; plain `.m4a` stays HE-AAC) targets from
  WAV/RF64 (PCM, IEEE float, extensible)/MP3/FLAC (extended 8/16/24/32-bit)/
  AIFF/AIFC/CAF/AC-3/E-AC-3 (decode-only v1; `.ac3`/`.ec3` targets rejected typed)/raw WavPack `.wv` (decode-only lossless v1 via pure-Rust `wavicle` 0.1.0; block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, strict block/sub-block/contiguity/CRC/magnitude/declared-total validation, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/trailing typed decode; `.wv` target rejected typed `invalid_argument`)/Ogg Opus/Vorbis/FLAC/HE-AAC ADTS/M4A/MP4/FLAC-in-MP4/M4A/ALAC-in-MP4/M4A/Opus-in-MP4/M4A/MPEG-TS/FLV audio; use `codec
  ogg` (Opus, Vorbis, or `--codec flac`; 1-8 ch decode, first stream; FLAC
  preserves PCM bit depth), `codec mp3`
  (CBR/VBR + gapless trim), `codec flac` (PCM WAV 8/16/24/32-bit 1-8ch 8-192k; `.flac`/`.m4a`/`.mp4` FLAC-in-MP4),
  `codec alac` (PCM WAV 16/24-bit mono/stereo 8-192k; `.m4a`/`.mp4` ALAC-in-MP4/M4A),
  `codec heaac` (HE-AAC v1 ADTS `.aac`/M4A `.m4a`, `--bitrate` 8..=192 default 96; decode `.aac`/`.m4a`/`.mp4` -> `.wav`).
  Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`) is 48 kHz PCM16 1-8 channels
  (20 ms packets, pre-skip 120, trimmed final stts sample, bounded decode);
  no video+Opus MP4 mux. Strict flag rules apply: `--quality` only
  JPEG/Ogg/Opus-in-MP4; `--bitrate` only MP3/HE-AAC; `--codec` only
  Ogg/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4; inapplicable flags fail typed.
- Video sequence encode? `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora <png-dir> <out>`
  (`--fps` default 30; `--quality` 1..=100 default 80; ProRes `--profile`
  proxy|lt|standard|422|422hq|4444|4444xq default 422hq; 4444 preserves
  alpha; DNx `--profile` lb|sq|hq|hqx|444 default hq, .mov output, optional
  `--audio WAV --audio-codec pcm`, 4:2:2 requires even width; MXF `codec mxf`
  `.mxf` output, same profiles, OP1a default with optional `--audio WAV
  --audio-codec pcm` or `--op-atom` silent picture-only; APV `codec apv`
  `.apv` output, profiles 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10
  default 422-10, optional fixed `--qp` 0..=63/0..=75, video-only, no
  `--fps`/audio flags); raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) is
  decode-only v1 with no encoder command; `codec av1` also targets `.mp4` (`av01`/`av1C`/`colr`,
  optional `--audio WAV --audio-codec aac|heaac|pcm|opus|flac --audio-bitrate`),
  `.mkv`, and `.webm`; `codec hevc` also targets `.mp4` (`hvc1`/`hvcC`),
  `.mkv`, and `.ts` (MPEG-TS, both optional `--audio WAV --audio-codec
  aac|heaac|opus|flac --audio-bitrate`; pcm only for .mp4); `codec h264` targets
  `.mp4`/`.h264`/`.ts`/`.flv`/`.mkv` (.ts AAC-LC/HE-AAC v1 ADTS, .flv
  AAC-LC/HE-AAC v1 raw FLV with deterministic onMetaData metadata, .mkv
  AAC-LC/HE-AAC v1/Opus/FLAC, .h264 silent, pcm rejected for .ts/.flv/.h264).
  Decode frames/containers with `codec frames` (all new containers, all
  animated GIF/WebP frames, JPEG 2000 one frame; `.jph` decode-only; `--audio` rejected on JPEG 2000); `--audio WAV` works for containers with audio
  (MP4/MPEG-TS/FLV/AVI/WebM/Matroska), silent/new video rejects typed.
- Music audio? `audio instruments` (global list), `audio compose --score
  FILE --output WAV` (`ninocut.music/v1` deterministic stereo PCM16),
  `audio master <in> <out>` (dynamic mastering config/flags).
- Render output? Extension chooses format: `.mp4` (H.264/AAC or PCM,
  HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1`),
  `.webm` (VP9/Opus default or AV1/Opus with `--video-codec av1`, or silent),
  `.png`/`.jpg`/`.jpeg`/`.webp` (one
  silent still frame), `.gif` (animated silent). `--split N` (2-32) works
  for all formats; single-frame formats fail typed frame-count error;
  `--mastering` enables dynamic mastering for MP4/WebM with audio; silent
  formats reject audio/normalize/mastering flags. Check `--dry-run`.
- Fonts or text layout before creating nodes? `font list --contains ...` and
  `text measure ...` (global, non-mutating). Custom fonts? `font import
  <FILE> [--name NAME] [--replace]` and `font remove <NAME>` (global
  mutating; `NINOCUT_USER_FONTS` or install-root `config/fonts`).
- Sampled animation values? `animation evaluate <node> [--clip ...] [--path
  ...]` for one node, or `inspect --frame N --values` for all nodes.

```pwsh
# concise new-command examples (paths inside the active session folder)
ninocut codec jpeg .\work\frame.png .\work\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec ogg .\work\tone.wav .\work\tone.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\work\tone.wav .\work\tone-vorbis.ogg --codec vorbis --session-id <ID> --json
ninocut codec ogg .\work\tone.wav .\work\tone-flac.ogg --codec flac --session-id <ID> --json
ninocut codec ogg .\work\tone-flac.ogg .\work\tone-flac.wav --session-id <ID> --json
ninocut codec mp3 .\work\tone.wav .\work\tone-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec heaac .\work\tone.wav .\work\tone.aac --bitrate 96 --session-id <ID> --json
ninocut codec flac .\work\tone.wav .\work\tone.flac --session-id <ID> --json
ninocut codec flac .\work\tone.wav .\work\tone-flac.m4a --session-id <ID> --json
ninocut codec convert .\work\tone.wav .\work\tone-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec alac .\work\tone.wav .\work\tone-alac.m4a --session-id <ID> --json
ninocut codec convert .\work\tone.wav .\work\tone-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\work\tone.wav .\work\tone-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\work\tone.wav .\work\tone-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec convert .\work\tone-opus.m4a .\work\tone-opus-rt.wav --session-id <ID> --json
ninocut codec webp .\work\frames .\work\anim.webp --fps 30 --lossy --quality 80 --session-id <ID> --json
ninocut codec vp8 .\work\frames .\work\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\work\frames .\work\out.av1.ivf --fps 30 --session-id <ID> --json
ninocut codec hevc .\work\frames .\work\out.hevc --fps 30 --session-id <ID> --json
ninocut codec prores .\work\frames .\work\out.mov --profile 422hq --session-id <ID> --json
ninocut codec dnx .\work\frames .\work\out-dnx.mov --profile hq --session-id <ID> --json
ninocut codec dnx .\work\frames .\work\out-dnx-audio.mov --profile 444 --audio .\work\tone.wav --session-id <ID> --json
ninocut codec mxf .\work\frames .\work\out.mxf --profile hq --audio .\work\tone.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\work\frames .\work\out-opatom.mxf --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\work\frames .\work\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec theora .\work\frames .\work\out.ogv --fps 30 --session-id <ID> --json
ninocut codec convert .\work\tone.wav .\work\tone.aac --bitrate 96 --session-id <ID> --json
ninocut codec probe .\work\out.mov --session-id <ID> --json
ninocut codec hardware --json
ninocut audio instruments --json
ninocut audio compose --score .\work\score.json --output .\work\music.wav --session-id <ID> --json
ninocut audio master .\work\music.wav .\work\mastered.wav --target-lufs -14 --session-id <ID> --json
ninocut font list --contains Noto --json
ninocut font import .\work\MyFont.ttf --name MyFont-Regular.ttf --json
ninocut font remove MyFont-Regular.ttf --json
ninocut text measure --content "Title" --font-family "Noto Sans" --font-size 64 --json
```

### Exact error and exit-code contract

Every command supports `--json`: stdout is exactly one `ninocut.cli/v1`
envelope (success: `schema`, `ok: true`, `command`, `version`, `data`;
failure: `schema`, `ok: false`, `command`, `version`, `error: {code,
message}` plus optional additive `error.context` details such as project
patch conflict/stale_revision expected/actual). The one documented exception
is `events --follow --json`: after a silent baseline it streams
newline-delimited `ninocut.event/v1` records on stdout (no CLI envelope in
the stream; stderr only for diagnostics); startup validation failures before
any event still emit one `ninocut.cli/v1` failure envelope. Usage/parse errors in `--json` mode still emit one
`invalid_argument` envelope (command `cli`). `--help`/`--version` exit 0.
Source contract: `crates/ninocut-core/src/lib.rs` (`ErrorCode::exit_code`),
`crates/ninocut-cli/src/output.rs`, `crates/ninocut-cli/src/main.rs`.

| Exit | Code | When |
| --- | --- | --- |
| 0 | - | success; also `--help`/`--version` |
| 2 | `invalid_argument` | malformed or out-of-range flags/values, bad JSON/IDs/easing, clap usage errors, codec decode/encode/limit errors, render codec `unsupported`; unknown capability filter is `not_found` |
| 10 | `not_implemented` | intentional stubs (`project run-script`, removed `plugin marketplace-publish`) and codec-command `CodecError::unsupported` (unknown Ogg codec, unsupported profiles/rates/channels/limits) |
| 20 | `not_found` | missing node/clip/track/mask/asset/project/capability; unknown or inactive session ID |
| 30 | `invalid_state` | missing `--session-id`, path outside the session folder, duplicate IDs, conflicting state/edits |
| 40 | `io` | filesystem read/write failure (including codec `io`) |
| 50 | `internal` | internal error, including render encode failures |

Codec nuance: codec CLI commands map `CodecError::Unsupported` to
`not_implemented` (10); render-time codec `unsupported` maps to
`invalid_argument` (2) and render codec encode failure to `internal` (50).
Read the envelope's `error` and `warnings`; use `--strict-warnings` for
deliverables.

### Common pitfalls (fix before rendering)

- **Linear-light alpha**: compositing is linear then sRGB-encoded. White at
  opacity 0.2 over black is `#7c7c7c` (~50% sRGB), not 20% gray; use explicit
  dark hex colors or lower opacity. 0.16 linear is ~#6f6f6f.
- **Easing on the wrong keyframe**: easing belongs to the **starting**
  keyframe of each segment; the last keyframe's easing is unused.
- **Keyframes are clip-relative**: strictly increasing, `<= clip duration`;
  out-of-range errors name the channel/time/duration. Extend the clip with
  `animation clip update --duration-frames N` instead of recreating it.
- **Path normalization**: author path points inside the `0..W/H` box; fill
  rules canonicalize to `non_zero`/`even_odd` (aliases accepted). Each path
  auto-fits its own raw bbox: legacy `--anchor 0,0 --position 0,0` preserves
  raw coordinates, while pivot maps raw `p` to `p - min - anchor*size +
  position`; use `--anchor-mode pivot --anchor 0.5,0.5` to center on
  `position`, or set pivot `position = min + anchor*size` to keep a shared
  coordinate space. Cubic bounds are tight curve bounds (control points do not
  expand them).

- **Fixed box clipping**: omitted/`auto` `box_size` measures text; fixed
  `--box-size W,H` clips and emits `text_truncated`. Check `font list` and
  `text measure` before authoring. Text nodes do **not** render
  `material.stroke`/`stroke_gradient`: setting one succeeds but emits
  deterministic `unsupported_stroke_on_text` (CPU/GPU parity; fails
  `--strict-warnings`); use path contours for outlined text. `text_style` has
  `font_style: normal|italic|oblique` (default `normal`, omitted in serialized
  JSON when normal so existing scene/project/checkpoint JSON and hashes are
  unchanged). `--font-family "Times New Roman Italic"` and `--font-style italic`
  both select the italic face; an italic-only face imported with `font import`
  (for example `InstrumentSerif-Italic.ttf`, family `Instrument Serif`)
  resolves by family, explicit style, or suffix alias. Face selection picks the
  closest available face (italic prefers italic then oblique then normal;
  oblique prefers oblique then italic then normal). When the selected face is
  upright, cosmic-text applies its synthetic 14-degree fake-italic skew for
  both italic and oblique requests (advances unchanged); synthetic emboldening
  is not generated. A family without a slanted face uses that synthetic skew
  without `missing_font`.
- **Effect targets**: built-in `node effect` on a non-adjustment `group` or
  materialized `html` node is rejected typed `invalid_argument`; apply
  effects to children, keep HTML unmaterialized, or use a childless
  `--adjustment` group.
- **Fonts environment**: default loading is system + bundled + embedded Noto
  fallback + persistent user fonts (`NINOCUT_USER_FONTS`, default
  `<default_install_root()>/config/fonts`); identical font bytes load once in
  that order. A missing user directory is ignored; `font import <FILE>
  [--name NAME] [--replace]` and `font remove <NAME>` manage it (global,
  mutating; `font.import`, `font.remove`). `NINOCUT_FONTS=<dir>` replaces all
  of that (user fonts excluded, plus embedded fallback); invalid explicit
  paths fail render/inspect/`font list` typed `invalid_argument` while
  `status` reports `fonts.error`. Pin fonts for deterministic output; read
  `missing_font`/`missing_glyph`/`text_truncated`.
- **Strict warnings**: missing assets, text warnings, audio clipping, and
  explicit `gpu_cpu_fallback` are reported; `--strict-warnings` makes any
  warning fail typed and removes incomplete output. GPU handles the full 2D
  display list (gradients/paths/masks/effects/blends/clips/groups) without
  fallback; fallback only on explicit adapter limits/errors.
- **Cache invalidation**: the frame cache is in-memory and keyed by scene
  content hash, asset-map hash, frame/fps/size/backend/HTML states/timeline
  overlays. After external `project.json` edits run `project validate
  --stats` and render again; there is no persistent disk cache to clear.
- **Codec flags/limits**: in `codec convert`, `--quality` applies only to
  JPEG/Ogg/Opus-in-MP4 targets, `--bitrate` only to MP3/HE-AAC `.aac`/`.m4a`, `--codec` only to
  Ogg/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4 targets; inapplicable flags fail typed. In `codec mp3`, explicit
  `--bitrate` with `--mode vbr` or `--quality` with `--mode cbr` fails typed.
  All codecs have bounded limits (see `codec capabilities`); outputs are
  atomic and never partial. The hardware codec probe reports available:false
  in CI (deterministic, no fake support; optional Windows Media Foundation
  hardware-only H.264/HEVC decode/encode backend with safe byte-identical software
  fallback; Linux placeholder; AV1/VP9/audio hardware not wired).
- **Gradient stops/colors not animating**: there is no typed gradient path;
  create a native gradient (`--fill-gradient-*`/`--stroke-gradient-*`) and
  animate `generic.color:gradient.stop.<i>.color`,
  `generic.scalar:gradient.stop.<i>.position`, or `generic.scalar:gradient.angle`
  (and `stroke.gradient.*`). Stop count/kind/radial center/shape are static;
  for palette swaps stack two gradient layers and keyframe `opacity`.
- **Fast motion smear or shape/text warp looks impossible**: native temporal
  motion blur/shutter v1 is opt-in: scene `motion_blur {enabled,
  shutter_angle_degrees: 0..=360, samples: 1..=32}` or `render start`/
  `capture`/`inspect` flags `--motion-blur`/`--no-motion-blur`,
  `--shutter-angle DEGREES`, `--motion-blur-samples N` (CLI > scene > default
  disabled/180/8; samples 1/shutter 0/disabled bypass byte-identically).
  It accumulates the full frame at exact rational subframe times in linear
  premultiplied light on CPU/GPU; per-node `motion_blur: false` holds that
  node's own animation at frame center. Limits: no per-pixel motion vectors,
  no isolated per-layer motion blur, no timeline/video source subframe
  resampling, up to 32 full renders per frame. For per-layer-only smear use
  duplicate ghost layers at bracketing transforms with decreasing opacity or
  pre-blurred trail shapes. There is no 2D shape/text warp or path-command
  morphing; approximate morphs with stepped shape/path swaps and crossfades
  (or an installed distortion plugin, with FX issues going to
  `theMikudev/NinoCut-MainFX`).
- **Plugin effect exhausts fuel** (`plugin.fuel_exhausted`): the per-call
  budget is `min(max_fuel, 200M + width * height * 1024)` (default `max_fuel`
  2B), with node attachments using the padded scratch region at that frame
  (content bounds + `--padding`, affected by animated scale). Use `render
  start --dry-run --json` (`plugin_fuel`) for bounded per-call estimates and
  raise/lower the cap with v3 `effect.fuel_limit` or `--effect-fuel-limit U64`
  (10000..=16000000000; precedence CLI > manifest > default). Reduce
  padding/size/scale/kernel cost, use built-in blur, and report MainFX plugin
  efficiency issues to `theMikudev/NinoCut-MainFX`.
- **Session paths**: source files, markup/commands JSON, asset imports, codec
  and render outputs must stay inside the session folder; pass `--session-id`
  on every session-scoped command and stop the session to flush.

## 2. Sessions, discovery, and conventions

### Sessions are mandatory and folder-owned

- Global commands that work **without** a session: `version`, `status`,
  `capabilities`, `font list|import|remove`, `text measure`,
  `codec capabilities`, `codec hardware`, `audio instruments`,
  `session start|list|show|update|stop`, `install`,
  `uninstall`, `update`, `start`, `stop`, `logs`, `resources`, `events`
  (global non-mutating observer; `--session-id` optionally scopes it),
  `--get-skills` (bundled plus enabled installed plugin skills), plugin
  registry/marketplace commands including explicit-network
  `plugin install-official`, and AI model/config commands. `font
  list`, `text measure`, `codec capabilities`, `codec hardware`, and `audio
  instruments` are non-mutating; `font import` and `font remove`
  are global mutating commands (`font.import`, `font.remove`) that write the
  persistent user font directory.
- **Session-required** commands: `project.*`, `node.*`, `asset.*`,
  `animation.*` (including `animation evaluate`), `timeline.*`, `render.*`,
  `capture`, `inspect`, `checkpoint.*`,
  `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac|gif|webp|mp3|flac|jpeg|ogg|convert|probe|frames|h264|webm|mkv|mp4|avi|apng`,
  `audio synth`, `audio analyze`, `audio compose`, `audio master`,
  `audio effect`, `audio react`, and AI output commands (`ai tts`, `ai stt`). Pass
  `--session-id <ID>` on every
  one; only `codec capabilities` and `codec hardware` are global codec
  commands. There is no implicit/current session; unknown/inactive session IDs
  return `not_found`.
- `session start --folder DIR [--label L] [--id ID] [--no-limit]
  [--limit-ram SIZE] [--min-ram SIZE] [--sample-seconds N]` requires an existing
  folder and starts a background watcher. `--id` is optional (1–64 chars:
  letters, digits, `.`, `_`, `-`).
- Only one live session and one project are allowed per canonical folder.
  State, snapshots, and watcher files live under `<folder>/.ninocut/`. A new
  session in the same folder resumes the last saved state.
- The watcher autosaves about every 3 seconds and on `session stop`;
  `session show/list` report `status: "watcher_dead"` if it was killed. Always
  run `session stop --id <ID>` (or `--session-id`) when finished so the final
  save is flushed and the watcher exits.
- `session list --json` silently skips stale/unavailable discovery entries and
  returns `sessions`, `count`, `skipped` (number of skipped entries), and
  `unavailable` (`[{"id", "message"}]`), with no stale-session warnings on
  stderr. Human mode still prints one warning per skipped entry to stderr;
  other commands that scan session discovery are also silent about stale
  entries.
- Project writes are atomic (temp sibling + fsync + rename) and notify the
  watcher. Checkpoints are the only history mechanism.
- Unreadable/stale session-index entries are skipped when scanning sessions.
  Human `session list` prints `warning: skipping unavailable session ...` on
  stderr; `--json` mode (`session list --json`, `render start --json`,
  `capture --json`) suppresses those stderr warnings so stdout stays the only
  machine-readable stream. Real scan errors (for example an unreadable sessions
  directory) still fail with a typed error envelope.

```pwsh
ninocut session start --folder .\work --label edit-1 --json
ninocut session show --id <ID> --json
ninocut session list --json
ninocut session update --id <ID> --label edit-2 --json
ninocut session stop --id <ID> --json
```

### Discover the CLI instead of probing

```pwsh
ninocut --help                             # global usage, agent notice, documented env vars
ninocut capabilities --json                # every command path + implemented flag
ninocut capabilities --json render.start   # one command with argument metadata
ninocut status --json                      # engine status + fonts block
ninocut font list --contains Noto --json   # global: families from the render font source
ninocut font import .\MyFont.ttf --name MyFont-Regular.ttf --json  # global mutating user font import
ninocut font remove MyFont-Regular.ttf --json  # global mutating user font remove
ninocut text measure --content "Hi" --font-family "Noto Sans" --json  # global: layout metrics
ninocut codec capabilities --json          # global: formats/limits/render_outputs/hardware status
ninocut codec hardware --json              # global: available:false, software_codecs, reason
ninocut audio instruments --json           # global: 13 built-in instruments + defaults
ninocut --get-skills --dir .\skills --json # extract bundled + enabled installed plugin skills (global)
```

`capabilities --json [COMMAND]` is authoritative (generated from clap; pass
the canonical dotted path as one argument, e.g. `render.start`; a single
quoted `"render start"` is normalized too, but multiple unquoted words are
rejected). Each entry includes its `command` path, summary, `implemented`,
`requires_session`, `mutating`, and `flags` metadata: `name`, `long`,
`short`, `value_name`, `takes_value`, `required`, `positional`, `global`,
`default`, `possible_values`, `help`, and `aliases` (visible and hidden
aliases such as `fail-on-warning` and `ping_pong`). Use it for exact flag
names, defaults, aliases, and enum choices rather than guessing.

M24 implemented `codec.gif`, `codec.webp`, `codec.mp3`, `codec.flac`,
`codec.capabilities` (global, non-mutating), `node.import`, `node.query`
(non-mutating), `animation.clip.import`, and
`animation.channel.set-keyframes`. M25 adds `codec.jpeg`, `codec.ogg`,
`codec.convert`, `font.list`, `text.measure`, and `animation.evaluate`.
M26 adds `codec.vp8`, `codec.av1`, `codec.hevc`, `codec.prores`,
`codec.theora`, `codec.heaac`, `codec.hardware`, `audio.compose`,
`audio.instruments`, and `audio.master`. M35 adds `codec.dnx` (DNxHD/DNxHR
MOV encode/decode; `codec.probe` format `dnx`; audio extraction via
`codec.frames`/`codec.convert`; `.mov` video assets). `codec.mxf` adds MXF
OP1a/OP-Atom VC-3 encode/decode with optional OP1a PCM16 audio;
`codec.probe` format `mxf`; audio extraction via
`codec.frames`/`codec.convert`; `.mxf` video assets. `codec.apv` adds raw
APV (RFC 9924 `.apv`, profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/
400-10 default 422-10, optional fixed `--qp`, `codec.probe` format `apv`,
`codec.frames`, `.apv` `video_apv` assets; video-only, not a `codec.convert`
target). Raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) is decode-only v1 via
pure-Rust `filmcraft-mpeg2v` 0.9.0 (default features disabled): start-code
content detection (valid sequence header plus sequence extension ->
`mpeg2video`, otherwise `mpeg1video`), `codec.probe`, `codec.frames`
(deterministic PNGs in display order), native scene/timeline/reference decode,
`.m2v`/`.mpv` `video_mpeg2` and `.m1v` `video_mpeg1` assets, 4:2:0/4:2:2
chroma, field-pair weaving, B-frame display order, `repeat_first_field`
without duplication, odd-dimension crop, limited-range integer BT.601/BT.709
to straight RGBA8 with nearest-neighbour chroma upsampling, <=1 GiB
input/<=100000 frames/<=16384 side/<=64M pixels/<=8 GiB RGBA; 4:4:4 and limits
typed unsupported, malformed/truncated typed decode; video-only, no audio,
not a `codec.convert` target, not render output. M28 adds `audio.effect`
(session-scoped mutating), render `--audio-effect-plugin/--audio-effect-params/
--audio-effect-preset` flags, and `.mov`/`.ogv`/`.ivf`/`.hevc` render outputs.
M38 adds `audio.react` (session-scoped mutating; `--dry-run` reports without
writing), which bakes deterministic audio-reactive keyframes into a normal
animation channel.
`font.list`, `text.measure`, `codec.capabilities`, `codec.hardware`, and
`audio.instruments` are global non-mutating; `codec.probe` and
`animation.evaluate` are session-scoped non-mutating; `codec.frames` (writes
PNG frames), `codec.jpeg|ogg|convert|gif|webp|mp3|flac|vp8|av1|hevc|prores|dnx|mxf|apv|theora|heaac`,
`audio.compose`, `audio.master`, `audio.effect`, and `audio.react` are
session-scoped mutating.
Font user management adds `font.import` and `font.remove`: global
(no session), mutating, writing the persistent user font directory.

`status --json` includes a `fonts` report with `source`, `faces`,
`face_count`, `families`, `family_count`, `family_names`, `ninocut_fonts`,
`user_fonts`, `user_fonts_count`, `user_font_faces`,
`user_font_family_count`, `user_font_families`, `sources`, and optional
`error`. Default source is `system+bundled` with system + bundled + embedded
+ persistent user fonts in that order (identical font bytes load once);
`user_fonts` is `NINOCUT_USER_FONTS` or
`<default_install_root()>/config/fonts`. `NINOCUT_FONTS` overrides and
excludes user fonts (loads only that directory plus embedded fallback). An
invalid explicit `NINOCUT_FONTS` directory or invalid user font makes
render/inspect/`font list` fail typed `invalid_argument`, while `status`
still succeeds with `fonts.error` set.

### Live event stream: `events` (M37)

`ninocut events [--follow] [--project FILE] [--inspect FILE]... [--evidence PATH]... [--interval-ms MS] [--max-events N] [--since N] [--json]`
is global, read-only, and local-only (no project/session mutation, no hidden
network, only existing local files and loopback daemon/watcher endpoints).
Without `--session-id` it observes all live sessions and their open projects
plus the local daemon; with `--session-id ID` it scopes to that session, its
open project, and session-contained `--inspect`/`--evidence` paths;
`--project FILE` also works without a session.

Record schema `ninocut.event/v1` (`schemas/event.schema.json`):
`{schema, sequence, event, source, payload}`; `sequence` increases
monotonically per stream from `--since + 1`; no wall-clock timestamps or
randomness. Events and payload fields:

- `project.updated` (source `project`): `path, exists, valid, revision,
  scene_hash, byte_length`; `revision` is raw file SHA-256 hex, `scene_hash`
  is the Scene content hash, emitted once per actual file/state change.
- `session.updated` (source `session`): `session_id, folder, label, project,
  project_file, status, seq, project_hash, watcher_pid` (stored wall-clock
  timestamps omitted); emitted on watcher/state/session changes.
- `render.started | render.progress | render.completed | render.failed |
  render.cancelled` (source `daemon`): `job_id, project, output, state,
  progress, message, error` from the local daemon job snapshot (`queued`/
  `running` -> started, running progress/message changes -> progress,
  completed/failed/stopped -> completed/failed/cancelled; daemon timestamps
  omitted; repeated identical polls emit nothing).
- `inspect.warning` (source `inspect`): `path, source, kind, frame, severity,
  code, message, node` from saved `inspect --output FILE` reports
  (`warnings` -> `render_warning`, `feedback.issues` -> `feedback_issue`) or
  saved evidence manifests (`--evidence PATH` file or directory scanning
  `evidence.json`: `crops` -> `evidence_crop`, `skipped` ->
  `evidence_skipped`).

`events --json` (no `--follow`) prints one `ninocut.cli/v1` envelope with
`data: {follow:false, events:[...], count, since, last_sequence, truncated,
sources, limits}` in deterministic order (sessions by id, projects by
canonical path, daemon job, inspect/evidence by path); it emits current
observed state and repeated runs over unchanged state are byte-identical.
`events --follow --json` establishes a silent baseline and then streams only
changes as complete compact `ninocut.event/v1` JSON lines, flushed per event
(no CLI envelope in the stream). `--interval-ms` (requires `--follow`,
default 500, 25..=60000) sets polling latency; `--max-events N` (1..=1000000)
stops cleanly after N records in both modes (snapshot truncates with
`truncated:true`); closed stdout, explicit session gone, or max-events exit
0 cleanly. Startup errors emit one `ninocut.cli/v1` failure envelope
(`invalid_argument`/`not_found`/`invalid_state`); missing daemon endpoint is
simply unavailable, malformed daemon endpoint is `invalid_state`. Human mode
prints `[sequence] event payload` lines (`no events` for empty snapshot).

Honest limits: polling observation only (latency <= interval + read time,
intermediate daemon transitions between polls may be missed), no persisted
event history (`--since` only offsets numbering; no replay), bounded memory
and caps (64 sessions, 32 inspect/evidence sources, 256 records/source, 32
evidence manifests, 256 snapshot events; project read/save 64 MiB, inspect/evidence
16 MiB, evidence scan depth <= 3/<=512 entries), transient invalid inspect/
evidence files skipped during follow, removed warnings/sessions emit no
removal event, stopped daemon emits no fake cancellation, no wall-clock
timestamps, no external sources.

### Conventions

- **Time**: rational seconds `NUM/DEN` or decimal seconds. Frame flags
  (`--frame`, `--start-frame`, `--duration-frames`, `--fade-in-frames`, …)
  convert using the project frame rate, or the timeline frame rate for timeline
  commands. Zero-based frames; ranges `START:END` are end-exclusive.
- **Vectors**: `--position`, `--rotation`, `--scale`, and vec3 values accept
  `X,Y,Z` **or** `X,Y` (z = 0). `--anchor`, `--size`, `--offset` accept `X,Y`.
  JSON points accept `{"x":..,"y":..}`, `[x,y]`, or `"x,y"`.
- **Colors**: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa` are sRGB and convert to
  linear working space. JSON responses use native linear `{r,g,b,a}`. Using a
  hex color in a scene is different from opacities; see linear light in §5.
- **Booleans**: pass explicit values, e.g. `--visible false`, `--muted true`.
- **Stable IDs**: node, mask, asset, clip, and track IDs are explicit. No
  random IDs or timestamps. `node duplicate --new-id NEW` gives descendants
  `NEW:ORIGINAL`.
- **Session containment**: project files, asset sources, `--markup-file`,
  `--metadata-file`, `--commands-file`, and all outputs must stay inside the
  active session folder.

### Image editor mode

For a still, start a fresh session in an existing folder. Use `image.create`
to open a normal editable project and `image.export` for a single frame.

```pwsh
$id = (ninocut session start --folder ./photos --json | ConvertFrom-Json).data.id
ninocut image create Cover --input ./photos/photo.jpg --session-id $id --json
ninocut node effect add base --type color_adjust --saturation 0 --session-id $id --json
ninocut image export --width 1200 --output ./photos/cover.webp --session-id $id --json
```

The copied asset is `source` and the editable image node is `base`. Set both
`--width` and `--height` with optional `--fit contain|cover|fill|none` for a custom
canvas. Omit input and fit for a blank canvas with both dimensions. Background
defaults to transparent. Add text, shapes, masks and effects with node commands.
Export also accepts an existing `--project`, defaults to CPU and frame 0, and
applies sizing, `--crop X,Y,W,H`, `--flip horizontal|vertical`, then clockwise
`--rotate 0|90|180|270`. Use a new PNG or lossless WebP path for alpha, or
JPEG for opaque pixels. Check final dimensions and `data.sha256`. Render
warnings block export. Use `inspect` to investigate them.

## 3. Nodes, anchor/pivot, text, and paths

### Node kinds and common commands

`node create --kind <group|rect|ellipse|image|text|video|html|mesh3d|path> --id ID [--parent ID] [properties]`
creates a node; `node update ID [properties]` edits transactionally (at least
one flag). Layer order is sibling order: earlier siblings paint below later
ones.

| Kind | Key properties |
| --- | --- |
| `group` | transform only; children inherit transform/opacity/visibility; `--adjustment [BOOL]` makes a childless group an adjustment layer |
| `rect` | `--size W,H`, `--corner-radius PX` (uniform) or per-corner flags |
| `ellipse` | `--size W,H` bounding box (stored as radii W/2,H/2) |
| `image` | `--asset ID`, `--size W,H`, `--fit contain|cover|fill|none`, `--corner-radius PX` (uniform; alias `--corner-radii`) or `--corner-top-left`/`--corner-top-right`/`--corner-bottom-right`/`--corner-bottom-left`; native local rounded clip on CPU/GPU incl. rotated/scaled nodes/groups (no mask needed, no `clip_approximated`; all four radii exact; hard clip only, no border/feather; non-`fill` images without radii use an exact local rect clip too) |
| `text` | content/style/box flags below |
| `video` | `--asset ID`, `--size W,H`, `--source-in/--source-in-frame`, `--source-out/--source-out-frame` / `--clear-source-out`, `--speed`, `--volume`, `--looped BOOL` |
| `html` | `--markup HTML` or `--markup-file FILE`, `--size W,H` |
| `mesh3d` | `--asset ID`, optional `--size W,H` / `--clear-size` |
| `path` | `--commands JSON` or `--commands-file FILE`, `--closed BOOL`, `--fill-rule RULE`; geometry normalized to its own raw bbox (see Vector paths) |

`--size`/`--clear-size` apply only to `rect`, `ellipse`, `image`, `video`,
`html`, and `mesh3d` nodes; `path` bounds come from `--commands` coordinates
(so `--size`/`--clear-size` fail `invalid_argument` naming `path nodes`), and
other inapplicable kinds name their own kind in the error.

Common fields: `--name`, `--position x,y[,z]`, `--rotation x,y[,z]`
(degrees), `--scale x,y[,z]`, `--anchor x,y`, `--anchor-mode legacy|pivot`,
`--visible BOOL`, `--opacity 0..1`, `--blend-mode
normal|multiply|screen|add|overlay`, `--tag TAG` (repeatable; replaces the
node's tags), `--clear-tags`. Other commands: `node list`, `node show`,
`node bounds`, `node tree [--node ID]`, `node delete ID`, `node duplicate ID
--new-id NEW_ID`, `node reparent ID --parent P [--to-root] [--index N]`,
`node reorder ID --index N`. For reparent, `N` is the final zero-based
index among the target siblings; `N == target sibling count` appends (same as
omitting `--index`; same-parent reparent also accepts its pre-move sibling
count as append and clamps), and only `N > length` fails typed
`invalid_argument` (with the valid `0..=length` range).

Material:

- Solid fill `--fill #hex` / `--clear-fill`; solid stroke requires both
  `--stroke-color #hex` and `--stroke-width PX` when creating a new stroke
  (`--clear-stroke` removes it).
- Gradient fill `--fill-gradient JSON` or structured flags
  `--fill-gradient-kind linear|radial`, `--fill-gradient-angle DEG`,
  `--fill-gradient-shape circle|ellipse`, `--fill-gradient-center x,y`, and
  repeatable `--fill-gradient-stop #color[@position]`; `--clear-fill-gradient`.
- Gradient stroke similarly with `--stroke-gradient*` and
  `--stroke-gradient-width PX`; `--clear-stroke-gradient`.
- **Radial center units:** `--fill-gradient-center x,y`,
  `--stroke-gradient-center x,y`, and gradient JSON `center` are **node-local
  pixels relative to the content box top-left**, not normalized `0..1`; the
  default is `0,0`. For a 400x200 rect, the geometric center is `200,100` (a
  normalized-looking `0,0.42` is pixel (0, 0.42) on the left edge). Radial
  gradients size to the farthest content-box corner (`circle` uses the
  distance from center to that corner; `ellipse` preserves the box aspect
  ratio through it). Stop positions remain normalized `0..1`.

- Linear gradients accept `--fill-gradient-angle`/`--stroke-gradient-angle`
  (CSS convention) and reject shape/center flags. Radial gradients accept
  shape/center and **reject the angle flag** with `invalid_argument`: omit
  `--fill-gradient-angle`/`--stroke-gradient-angle` for radial gradients.

- Setting a gradient fill/stroke **automatically clears** the conflicting solid
  paint on that slot when the solid was not explicitly passed in the same
  command. Explicitly passing both a solid and its gradient (e.g. `--fill` plus
  `--fill-gradient-kind`) is an error. Clear flags are still useful to remove a
  paint slot alone. Gradients need 2–256 stops with non-decreasing positions in
  0..1.
- **Stop alpha:** gradient stops honor per-stop alpha (`#rgb`, `#rgba`,
  `#rrggbb`, `#rrggbbaa`, or JSON `{r,g,b,a}`); for example
  `#2e6bff@0` → `#2e6bff00@1` fades to transparent. Stops interpolate
  premultiplied in linear light on CPU and GPU (visible RGB is preserved as
  alpha falls, and PNG output keeps the alpha channel). Opaque stops render a
  continuous gradient across the shape with no center seam.

Masks: `node mask add NODE --id MASK_ID (--shape rect|ellipse|polygon |
--shape-json JSON) [--name] [--enabled BOOL] [--mode add|subtract|intersect]
[--feather PX] [--invert BOOL] [--opacity 0..1] [transform flags]`. Rect:
`--x --y --width --height --corner-radius`; ellipse: `--center x,y --radii x,y`;
polygon: `--points "x,y;x,y;x,y"` or JSON array (3–4096 points). Also `node mask
update NODE --id MASK_ID ...`, `node mask remove NODE --id MASK_ID`, `node mask
list NODE`.

- **Mask coordinate space**: shape coordinates (`--center`/`--radii`,
  rect `--x/--y/--width/--height`, polygon points) and `--feather` are in
  **node-local pixels**, the same box reported as `local_bounds` by
  `node show`/`node bounds`: `[local_bounds.x, +width] x [local_bounds.y,
  +height]`. The local box shifts with the node anchor: for
  rect/image/text/video/html, `--anchor 0,0` gives `0..W x 0..H`, while
  `--anchor 0.5,0.5` gives `-W/2..W/2 x -H/2..H/2` (both anchor modes);
  paths follow their own local bounds. Example: a 66x66 image node with
  `--anchor 0.5,0.5 --anchor-mode pivot --position 48,48` has local bounds
  `{-33,-33,66,66}`; the centered circular mask is `--shape ellipse --center
  0,0 --radii 31,31 --feather 1.5`. Using intrinsic `--center 32,32` on that
  pivot node places the circle over local `1..63` and only its positive
  quadrant overlaps the image, which looks like a rectangular clipped fragment.
  For 0..66 top-left coordinates use `--anchor 0,0` (e.g. `--center 33,33
  --radii 31,31`).
- **Mask transform and feather**: mask transform flags set `mask.transform`
  (default identity) and are applied to the mask shape through the
  shape-bounds anchor rule (anchor normalized against the mask shape bounding
  box; rotation.z and scale.x/y apply; position translates), then composed
  with the node/animation world transform, so masks follow node and parent
  transforms. `feather` is a non-negative signed-distance band width in
  mask-local pixels (scaled with the node transform): coverage
  `clamp(0.5 - d/feather, 0, 1)` for feather > 0 and `clamp(0.5 - d, 0, 1)`
  at feather 0, with d < 0 inside. `invert` flips coverage, `opacity`
  multiplies it, enabled masks combine in declaration order with
  add/subtract/intersect, and masks apply before node effects. Masks on a
  `group` wrap and clip composed children on CPU/GPU/partial dirty renders;
  nested group masks intersect. Rounded-rect masks (for example on image or
  group nodes) are affine-exact on CPU/GPU; image/video node clips are also
  affine-exact in node-local space, and `clip_approximated` remains only for
  rotated precomp isolation clips, not mask geometry.

Adjustment layers (M34): `node create --kind group --id grade --adjustment`
or `node update grade --adjustment true|false`. Only childless groups may set
`adjustment`; non-group nodes, child groups, and children under an adjustment
layer fail `invalid_argument`. Scene JSON adds optional `adjustment: true`
(omitted when false); scene/project/checkpoint schemas accept it only on group
nodes. In each sibling list, an adjustment wraps all layers accumulated below
it in that same scope (including earlier adjustment wrappers) into an offscreen
group carrying its native effects, enabled plugin effects, masks (world affine
from the adjustment transform), own opacity, and blend mode; later siblings
composite above, nested group scope is isolated, adjustments chain
bottom-to-top, empty backdrop/invisible/zero-opacity is a no-op, and masks
clip the adjusted group like group masks. CPU/GPU share the group path;
adjustment dirty bounds are conservatively the full target (expanded by effect
padding); scene hash includes `adjustment`. `node show`, `node query`,
`node bounds`, `node show --frame`, `node tree`, and `animation evaluate`
report `adjustment: true` when true. Static `scene_to_html` still emits
`data-adjustment="true"` plus a diagnostic; `project export-html` rasterizes
the affected lower-sibling block through the last effective adjustment into a
shared embedded PNG scope tile carried by the last adjustment, marks
adjustments `adjustment: raster_fallback` and affected siblings
`adjustment_scope: raster_fallback` with metadata-only wrappers, and emits no
adjustment warning; root-level scopes with a non-normal blend bake the scene
background as the actual backdrop (`data-backdrop-baked="true"`,
`backdrop_baked: true`) with a transparent root background while nested
groups stay isolated over transparent backdrops. Active scene motion blur
emits frame warning `motion_blur_html_export_unsupported` and
`motion_blur: unsupported` node parity because export uses the frame-center
state; use raster rendering for pixel-accurate motion blur. Later siblings
remain normal; scope tiles trade DOM editability for pixel fidelity in the
baked block.

Track mattes: `node create`/`node update` (alias `node set`) accept
`--track-matte LAYER_ID[:alpha|luma|alpha-inverted|luma-inverted]`
(default `alpha`) and `--clear-track-matte`. `LAYER_ID` must be a sibling in
the same parent scope; unknown/self/non-sibling/cyclic references fail typed
(`not_found`/`invalid_state`) and are never saved. JSON is optional additive
`"track_matte": {"layer": "...", "mode": "alpha|luma|alpha_inverted|luma_inverted"}`.
Coverage multiplies target alpha after masks and before target effects (luma
is Rec.709 linear luminance x matte alpha; inverted uses 1-coverage); the
matte sibling remains rendered normally in paint order, supports its own
transform/opacity/masks/effects/matte chain, and is rendered standalone on a
transparent buffer (hidden matte = zero coverage, inverted = full). CPU and
GPU both render mattes natively without fallback. `node show`/`node bounds`
expose `track_matte`, `node query` adds `--has-track-matte BOOL` and returns
`has_track_matte` + `track_matte`; dirty bounds union target+matte
transitively. HTML exports do not evaluate track matte semantics.

Semantic node tags (M37): `node create`/`node update` accept repeatable
`--tag TAG` (replaces the full tag list; repeat for multiple tags) and
`--clear-tags` (conflicts with `--tag`). Tags are canonical lowercase ASCII
segments `a-z0-9_-` joined by single `.` relationship separators (no empty
segments), max 32 tags per node and 64 characters each; CLI input is trimmed
and ASCII-lowercased, duplicates/invalid values fail typed `invalid_argument`
naming the node and `tags[index]`, and scene JSON/schema require canonical
tags (omitted when empty; old scenes unchanged). `node query --tag TAG` is
exact-match and `--tag-prefix PREFIX` matches `PREFIX` or `PREFIX.*`
(segment boundary), both repeatable with AND semantics composing with all
existing filters in stable preorder; `filters.tags`/`filters.tag_prefixes`
report normalized filters. `node show`/`list`/`tree`/`query` and
`project context` node list/detail expose `tags` when non-empty. Tags are
static metadata: not rendered/animated/resolved, no implicit renaming or
references; non-empty tags participate in the scene content hash.

Effects (`node effect add NODE --type ...`; `update --index N`; `remove
--index N`; `list`): all four supported types are `blur --radius PX`
(required); `shadow --color #hex --offset x,y --blur PX` (all required);
`color_adjust --brightness/--contrast/--saturation` (at least one required;
omitted factors default to 1.0); `glow --color #hex --radius PX
[--intensity FACTOR]` (`--intensity` defaults to 1.0). Numeric fields must be
finite; radii, blur, brightness, contrast, saturation, and intensity must be
non-negative (shadow offset may be negative). `blur` radius, `shadow --blur`,
and `glow --radius` above 128 target pixels are clamped to 128 with an
`effect_radius_clamped` warning. `update` accepts only fields valid for the
existing effect type and preserves unspecified fields; effects apply in index
order (§4 generic `effect.<index>.*` paths). All four are **HTML/CSS parse
effects** (`html_parse`; `Effect::source()` and CLI effect payloads include
`"source": "html_parse"`), kept as internal renderer primitives for
HTML/CSS/masks/GPU parity. `add`/`update` reject non-adjustment `group`
nodes and materialized `html` nodes (HTML with child scene nodes) with typed `invalid_argument` because
those containers do not render node effects; childless adjustment-layer
groups (`--adjustment`) are allowed, and legacy loaded docs still warn
`unsupported_effect_on_group`. Official effect plugins (glow, deep glow, drop
shadow, MainFX) are separate and NOT bundled: install with

`plugin install-official --json`.

- **Leaf-only rendering**: built-in effects paint on leaf content nodes
  (rect, ellipse, path, image, text, video, mesh3d, leaf HTML). An effect on a
  `group` (or HTML with children) is not rendered and the renderer reports
  `unsupported_effect_on_group`; apply the effect to each leaf child instead.
  Animation channels targeting an inert group effect evaluate to numbers but
  do not change pixels.
- **Blur is isotropic only**: native `blur` has a single scalar `--radius`
  (target pixels, capped at 128 with a warning) applied as a symmetric
  three-pass box blur (approximating Gaussian) on both axes. There is no
  direction/angle/X-Y/`radius_x`/`radius_y`/`length` control, so it cannot
  produce directional/horizontal smear motion blur. Animate blur on a leaf
  node with `generic.scalar:effect.<index>.radius` keyframes (for example
  `--path generic.scalar:effect.0.radius`). MainFX `directional_blur` is an
  official FX plugin option with its own plugin/fuel limits, not native blur;
  FX plugin issues belong in the dedicated `NinoCut-MainFX` repository.
- **Effect update errors**: `node effect update NODE --index N` validates
  flags against the effect actually stored at `N` and reports the index,
  actual type, and accepted flags (plus valid index range when `N` is out of
  bounds); use `node effect list NODE` to map indices to types.

Per-node WASM plugin effects (ADR 0035; capability paths
`node.plugin-effect.add`, `node.plugin-effect.update`,
`node.plugin-effect.remove`, `node.plugin-effect.list`): attach installed,
enabled **image** plugins (v3 image ABI `ninocut.effect/v2` or legacy v2 image
ABI `ninocut.effect/v1`) to one node. Separate from built-in `node effect`
HTML/CSS parse effects and from global `render start --effect-plugin`.
Session-required; add/update/remove are mutating atomic project writes, while
list is non-mutating.

```pwsh
ninocut node plugin-effect add NODE --plugin ID [--params JSON] [--enabled BOOL] [--padding PX] --session-id <ID> --json
ninocut node plugin-effect update NODE --index N [--plugin ID] [--params JSON] [--enabled BOOL] [--padding PX] --session-id <ID> --json
ninocut node plugin-effect remove NODE --index N --session-id <ID> --json
ninocut node plugin-effect list NODE --session-id <ID> --json
```

- `--plugin ID`: NodeId grammar (1–128 chars `[A-Za-z0-9._:-]`, no `..`);
  installed/enabled state is checked at dry-run/render/capture/inspect/export,
  not by the edit command.
- `--params JSON`: parameter JSON **object** (default `{}`; `null` normalizes
  to `{}`; non-object fails `invalid_argument`). Initial values compiled with
  the installed manifest at frame 0; unknown keys/types/bounds fail. Inline
  keyframe objects (`{"keyframes":[...]}`) are rejected; animate params with
  scene animation channels `plugin_effect.<index>.<param>` (ADR 0036). Include
  each animated param key in initial `params`; channels never insert missing
  keys. No extra named inputs or automatic previous/next frames are supplied
  (required manifest inputs fail typed; optional inputs unavailable; `prev_*`/
  `next_*` sample as 0).
- `--enabled BOOL`: explicit `true`/`false`, default `true` on add. Disabled
  attachments are stored but skipped by the host/renderer.
- `--padding PX`: finite target-pixel reach `0..=1024`, default `0`. Expands
  the node's bounded effect region (content bounds + padding; rounded up to
  whole pixels, clamped to target) for kernels that grow beyond content bounds,
  and is included in node/effect bounds for dirty regions.
- `--index N`: zero-based attachment index for update/remove; unknown node or
  out-of-range index fails `not_found`. `update` requires at least one field and
  preserves unspecified fields.
- Output restrictions: image media only; RGBA8 output at the same region
  dimensions (audio plugins, ABI mismatch, RGBA32F output, and resized/custom
  output fail typed with the node id). Missing/disabled plugins and bad
  params/padding fail typed `--dry-run` and render/export (never silently
  skipped).
- Host WASM fuel (M32 scaled per-invocation budget): `EffectLimits`
  defaults are `fuel = 200_000_000`, `fuel_per_pixel = 1024`,
  `max_fuel = 2_000_000_000`, so each image invocation gets
  `min(2,000,000,000, 200,000,000 + width * height * 1024)` fuel
  (deterministic wasmtime instruction budget). This is not a fixed 200M cap:
  960x540 (518,400 px) gives `200,000,000 + 518,400 * 1024 = 730,841,600`;
  1920x1080 (2,073,600 px) is capped at `2,000,000,000`. Older v1.7.0
  builds used a fixed `200,000,000` base without scaling; current builds
  report the effective scaled budget. For node attachments the plugin's
  `width * height` is the node's padded scratch region in target pixels at
  that frame: content bounds after the animated transform (animated
  scale/size changes the region) expanded by `--padding` (rounded up,
  clipped to target). Larger region/padding raises the allowance by 1024 per
  pixel (capped at `max_fuel`) but also raises plugin work. Explicit bounded
  overrides: v3 manifests may declare optional `effect.fuel_limit` (integer
  10000..=16000000000; v2 rejects it) and plugin-executing commands accept
  `--effect-fuel-limit U64` (same range; precedence CLI > manifest >
  default). The resolved limit overrides `max_fuel`; below the 200,000,000
  base it also lowers the base so the budget equals the limit, with scaling
  factors unchanged; invalid values fail typed
  `plugin.invalid`/`invalid_argument`. `render start --dry-run --json` emits
  additive `plugin_fuel`: `post_effect` (render target dimensions ->
  `estimated_per_call_fuel`, `base_fuel`, `fuel_per_pixel`, `max_fuel`,
  `fuel_limit_source`, `manifest_fuel_limit`, `cli_fuel_limit`, `basis`,
  `certainty`, `note`), `audio_effect` (explicit WAV `interleaved_samples` ->
  `estimated_per_call_fuel`, `fuel_per_audio_sample`; null when timeline
  audio is mixed at render time), and `node_effects` (static
  `node_world_bounds` + padding -> `region_width`/`region_height`,
  `estimated_per_call_fuel`; null/`unknown` for animated scenes,
  precomp-scoped or non-visible bounds). These are bounded per-call caps, not
  predicted `fuel_used`; node static estimates can differ from the
  render-time scratch region. `--dry-run` validates attachments but does not
  execute frames, so exhaustion appears only during
  render/capture/inspect/export as a typed render error (`invalid_argument`,
  exit 2) naming node/plugin/index; the host error is
  `HostError::FuelExhausted` (code `plugin.fuel_exhausted`) with message
  `plugin <id> exhausted its fuel budget of <effective budget>`.
  `--effect-fuel-limit` is accepted by `render start`, `capture`, `inspect`,
  `project export-html`, and `audio effect`. Mitigate by reducing `--padding`,
  node size/animated scale, or kernel cost, or use built-in `node effect add
  --type blur`; official MainFX plugin fuel/efficiency failures belong in the
  dedicated `theMikudev/NinoCut-MainFX` repository (see `plugin-usage` skill
  for details and examples).

Payloads: all commands return `project`, `session`, `node` (id),
`plugin_effects` (declaration order), `count`; `add`/`update`/`remove` also
return `index` and `plugin_effect` (on remove, the removed attachment while
`plugin_effects` is the remaining list). `list` prints one
`index: plugin=... enabled=... padding=... params=...` line per attachment in
human mode.

Scene/rendering: nodes gain additive `plugin_effects: [{plugin, params,
enabled, padding}]` (scene/project/checkpoint schemas; old scenes unchanged).
`node show`, `node list`, and `node query` include `plugin_effects` in node
objects; `node query --has-effects true` matches nodes with built-in or plugin
effects. CPU and GPU both run enabled attachments after native layer effects
in declaration order on the layer's per-node scratch region expanded by
padding (nested groups work; group effects apply to composed children); the
plugin sees an sRGB premultiplied RGBA8 frame of that region and must return
the same dimensions. On the GPU path (ADR 0037) only the current scratch
texture region is read back to that shared host frame and the result is
uploaded back into a same-region GPU texture; renders keep `backend: "gpu"`
and report no `gpu_cpu_fallback` warning when an adapter is available (WASM
execution stays CPU-sandboxed inside the host call; `gpu_cpu_fallback` is
only for genuine GPU errors; missing host/wrong output size/host errors are
typed render errors, never silently skipped or CPU-retried). Plugin inputs are
byte-identical across backends and chains match CPU within existing GPU
tolerance (~6-8 code values); region renders match the full GPU crop exactly.
One plugin instance is cached per `(plugin, node, enabled slot)`, preserving
persistent `effect.state_bytes` state across sequential frames within one
render/capture/inspect/export invocation; animated params compile per frame
without resetting state. Enabled node plugin effects disable the frame cache.
`--split` workers are separate `capture` processes, so each chunk starts from
fresh zero node-plugin state (state is not shared across chunks).
`project export-html` loads plugins from the registry (`NINOCUT_PLUGIN_ROOT`)
and renders them through the sandboxed WASM plugin host inside per-node
raster tiles using sampled animated params (animation metadata comments
include the channels), marking parity `effects` and `effect.plugin` as
`raster_fallback`; missing/broken plugins fail typed. Official MainFX/glow
plugins are not bundled; install explicitly with `plugin install-official`.

**Animating node plugin params (ADR 0036):** keyframe params with scene
animation channels named `plugin_effect.<index>.<param>` (`<index>` zero-based
into `node.plugin_effects`; `<param>` manifest identifier
`[A-Za-z_][A-Za-z0-9_]*` already present as a key in the attachment's
`params`). Mapping:

| Channel path | Value kind | Manifest param |
| --- | --- | --- |
| `generic.scalar:plugin_effect.<i>.<param>` | scalar (number) | `float`, `int` (rounded), or `enum` option index |
| `generic.bool:plugin_effect.<i>.<param>` | bool | `bool` |
| `generic.color:plugin_effect.<i>.<param>` | color | `color` (JSON `[r,g,b,a]`, clamped 0..1) |
| `generic.vec2:plugin_effect.<i>.<param>` | vec2 | `vec2` (JSON `[x,y]`) |
| `generic.vec3:plugin_effect.<i>.<param>` | vec3 | `vec3` (JSON `[x,y,z]`) |
| `generic.vec4:plugin_effect.<i>.<param>` | vec4 | `vec4` (JSON `[x,y,z,w]`) |

```pwsh
ninocut node plugin-effect add box --plugin com.example.glow --params '{"intensity":0.0,"offset":[0,0]}' --session-id <ID> --json
ninocut animation clip add box --id anim --duration-frames 30 --session-id <ID> --json
ninocut animation channel add box anim --path generic.scalar:plugin_effect.0.intensity --frame 0 --value 0.0 --session-id <ID> --json
ninocut animation channel add box anim --path generic.vec2:plugin_effect.0.offset --frame 0 --value "[0,0]" --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.scalar:plugin_effect.0.intensity --frame 30 --value 1.0 --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.vec2:plugin_effect.0.offset --frame 30 --value "[12,0]" --session-id <ID> --json
ninocut render start --session-id <ID> --output frame.png --frame 15 --backend gpu --json
```

Limits: complex params (`curve`, `gradient`, `lut`, `matrix`, `path`) and enum
option-name keyframes stay static (animate enum by numeric option index;
animate vec4 via `generic.vec4`). Malformed names, missing/out-of-range indices, absent param keys, and
non-finite values are ignored deterministically (channels never add keys). The
host compiles sampled params each apply and validates types/bounds against
the installed manifest; an invalid animated value fails render with a typed
`invalid_argument` error naming node id, plugin, and parameter. `--dry-run`
validates attachments/initial params; frame values are checked at rendered
frames. `animation evaluate`/`node show --frame` report sampled paths;
`animation channel set-keyframes` accepts `generic_vec2`/`generic_vec3`/
`generic_vec4` paths.

### Bulk node authoring: `node import` and `node query` (M24)

```pwsh
# atomic bulk import: FILE is a JSON array or {"nodes":[...]} of complete Node JSON
ninocut node import .\nodes.json --parent root --session-id <ID> --json
ninocut node import .\nodes.json --replace --session-id <ID> --json

# deterministic preorder filtering with bounds/effective state/text_metrics at a frame
ninocut node query --kind text --has-effects false --frame 30 --fps 30 --session-id <ID> --json
ninocut node query --root --visible true --animated true --session-id <ID> --json
ninocut node query --parent root --name-contains card --has-masks true --has-effects true --session-id <ID> --json
```

- `node import <FILE> [--parent ID] [--replace]` validates the entire array or
  `{"nodes":[...]}` document and saves all-or-nothing (atomic). `--parent ID`
  attaches imported roots under an existing node. Existing IDs are rejected
  unless `--replace` is passed. Use complete Node JSON (same shape as scene
  `nodes` entries / `node show`), including `id`, `kind`, transform/material
  fields, and kind fields. Malformed entries fail `invalid_argument` naming the
  node id (or `nodes[index]`) and offending field path, for example
  ``node `root` field `children[0]` must be a node id string, got null``
  instead of only a raw serde line/column.
- `node query [--kind KIND] [--parent ID|--root] [--name-contains TEXT]
  [--tag TAG]... [--tag-prefix PREFIX]...
  [--visible BOOL] [--animated BOOL] [--has-masks BOOL]
  [--has-track-matte BOOL] [--has-effects BOOL] [--frame N --fps RATE]`
  returns a deterministic preorder list of matching nodes with bounds,
  effective state, `has_track_matte`/`track_matte`, `tags` when non-empty, and
  `text_metrics` for text nodes. `--tag` is exact match; `--tag-prefix`
  matches `PREFIX` or `PREFIX.*`; repeated tag filters AND together and with
  all other filters. `--frame`/`--fps` sample animated state; default is the
  static/project evaluation.

### Anchor vs pivot: use `--anchor-mode pivot` for predictable transforms

With intrinsic size W,H, anchor `(ax, ay)`, and position `(px, py)`, the
**unrotated visible bounds** are:

```text
legacy (default, historical double-anchor behavior):
  x = [px - 2*ax*W, px + (1 - 2*ax)*W]
  y = [py - 2*ay*H, py + (1 - 2*ay)*H]

pivot:
  x = [px - ax*W, px + (1 - ax)*W]
  y = [py - ay*H, py + (1 - ay)*H]
```

- **Legacy** is the default and is omitted from scene JSON. The anchor applies
  twice (bounds shift plus transform anchor): the effective pivot sits at
  `position - anchor*size`, so a centered box does **not** center on
  `position`. Example: W=100, px=200, ax=0.5 → x bounds `[100, 200]`.
- **Pivot** (`--anchor-mode pivot`): `position` **is** the pivot location;
  rotation and scale happen around it. Example: same values → x bounds
  `[150, 250]`. Set `--anchor 0.5,0.5 --anchor-mode pivot` to center a box on
  its position. Groups have W=H=0 and pivot at `position`. Paths normalize their
  intrinsic origin into their pivot-local box.
- `node show <node> [--frame N] [--fps RATE]` returns the
  node/masks/track_matte/effective values plus sampled animation values at
  that frame.
- `node bounds <node> [--frame N] [--fps RATE]` returns measured/animated
  local/world/visible bounds plus `anchor_mode`, visibility, opacity,
  ancestors, mask count, and `track_matte`. `--fps` defaults to the project
  rate.
- For new scenes requiring anchored rotation/scale or text layout, use
  `--anchor-mode pivot`; legacy stays for existing projects.

### Text: auto-size, fonts, and diagnostics

Flags: `--content TEXT` (alias `--text`), `--font-family`, `--font-size`,
`--font-weight 1..1000`, `--font-style normal|italic|oblique`,
`--text-color #hex`, `--line-height`, `--letter-spacing`,
`--text-align left|center|right|justify`, `--max-width PX` /
`--clear-max-width`, `--box-size auto|W,H` / `--clear-box`.

- `box_size` accepts `[w,h]` or `"auto"`; **absent also means auto** (CLI:
  `--box-size auto` or `--clear-box`). Auto-size measures the laid-out text
  (honoring `max_width` wrapping) and renders into the measured box, so
  `node bounds` reports the real measured text bounds and painted glyphs agree.
  Fixed `--box-size W,H` clips to the fixed box; clipped lines emit
  `text_truncated`.
- **Per-node styling limitation:** each text node has one style and renders a
  single glyph run; there is no per-character/per-glyph styling API, exposed
  glyph metrics, or built-in typewriter/reveal preset. For wordmark reveals,
  layer separate text nodes (for example grey ghost text plus white prefix
  overlays) and keyframe opacity/visibility per layer; native text reveal is
  a feature request, not a supported flag.
- **Fonts**: the portable CLI loads, in deterministic order: system fonts,
  bundled directories (executable `fonts/`, parent `app/<version>/fonts/`,
  cwd `assets/fonts/`, manifest `assets/fonts/`), the embedded Noto fallback,
  and the persistent user font directory (`NINOCUT_USER_FONTS`, default
  `<default_install_root()>/config/fonts`). A missing user directory is
  ignored; identical font bytes load once (first occurrence wins). An invalid
  user font fails font-loading commands typed `invalid_argument`.
  `NINOCUT_FONTS=<dir>` (non-empty) replaces all of that: it loads that
  directory plus the embedded fallback and excludes system, bundled, and user
  fonts. An invalid explicit path (missing dir, no font files/faces, load
  error) fails render/inspect, `font list`, and other font-loading commands
  typed `invalid_argument` (exit 2); `status --json` still succeeds with
  `fonts.source: "NINOCUT_FONTS"`, `ninocut_fonts`, and `fonts.error`.
  `status --json` reports `source`, `faces`/`face_count`,
  `families`/`family_count`, `family_names`, `ninocut_fonts`, `user_fonts`,
  `user_fonts_count`, `user_font_faces`, `user_font_family_count`,
  `user_font_families`, `sources` (includes the user directory when loaded),
  and optional `error`; `--help` documents `NINOCUT_FONTS` and
  `NINOCUT_USER_FONTS`. `font import <FILE> [--name NAME] [--replace]` and
  `font remove <NAME>` (global, mutating; `font.import`, `font.remove`)
  manage the user font directory: import accepts only regular `.ttf`/`.otf`/
  `.ttc`/`.otc` files up to 64 MiB that parse to faces/families, rejects
  symlinks/directories/unsupported extensions (such as `.woff`/`.woff2`) and
  unsafe `--name` basenames, writes atomically, fails `invalid_state` on an
  existing destination without `--replace`, and reports `source`,
  `destination`, `filename`, `replaced`, `faces`, `families`, `family_count`,
  `bytes`, and `user_fonts`; remove accepts a safe basename (or unambiguous
  stem without extension) and reports `filename`, `removed: true`, `path`
  (`not_found` if missing). `font list --contains TEXT` (global) lists real
  families and user font fields; `text measure` (global) computes layout, box,
  bounds, and warnings without rendering (see below).
- `--font-family` accepts a comma-separated fallback family list (for example
  `"Orbitron, Barlow Condensed, Noto Sans"`). Weight-suffix aliases are
  recognized when the exact family name is absent: `"Orbitron Black"` resolves
  to family Orbitron at weight 900, `"Barlow Condensed Bold"` to family Barlow
  Condensed at weight 700. Style-suffix aliases `Italic`/`Oblique` resolve the
  base family with that style request (and combine with a weight suffix);
  explicit non-default `--font-style` wins, default `normal` yields to the
  suffix. System, bundled, and imported user faces all use this matching.
- **Distinct text warning codes** (read details in the warning payload):

| Code | Meaning |
| --- | --- |
| `missing_font` | Requested family not found; payload names requested family and fallback family or none. |
| `missing_glyph` | A character has no glyph; payload identifies character/codepoint, paragraph, and family. |
| `text_truncated` | RenderWarning code for lines hidden by `max_lines` or fixed box height; `text measure` reports `TextWarning.kind` `truncated` or `clipped` with `hidden_lines`. |
| `unsupported_stroke_on_text` | Text nodes do not render `material.stroke`/`stroke_gradient`; the stroke is skipped on CPU and GPU with this explicit warning and fails `--strict-warnings`. |

Treat these warnings as defects unless the fallback/truncation is intentional.
For deterministic renders pin `NINOCUT_FONTS` (or use identical installed fonts
and build).

**Inspect fonts and measure text without rendering (global, non-mutating):**

```pwsh
ninocut font list --contains Noto --json
ninocut font list --json
ninocut font import .\MyFont.ttf --name MyFont-Regular.ttf --json
ninocut font import .\MyFont.ttf --name MyFont-Regular.ttf --replace --json
ninocut font remove MyFont-Regular.ttf --json
ninocut text measure --content "NinoCut" --font-family "Orbitron, Noto Sans" --font-size 72 --font-weight 900 --line-height 1.2 --letter-spacing 0 --align center --max-width 800 --anchor 0.5,0.5 --anchor-mode pivot --json
ninocut text measure --content "Long paragraph..." --font-size 32 --box-size 400,80 --json
```

- `font list [--contains TEXT]` loads the same font source as render/inspect
  and returns `source`, `face_count`, `family_count`, `families` (sorted;
  case-insensitive substring filter when `--contains` is given), `faces`
  (sorted face metadata: `family`, `style`, `weight`, `post_script_name`,
  `monospaced`; filtered by `contains`), the applied
  `contains` filter, `ninocut_fonts`, `user_fonts`, `user_fonts_count`,
  `user_font_faces`, `user_font_family_count`, `user_font_families`, and
  `sources` (includes the user directory when loaded). Invalid explicit
  `NINOCUT_FONTS` or invalid user fonts fail typed `invalid_argument`; a
  missing user directory is ignored. Use it before choosing `--font-family`.
- `font import` / `font remove` (global, mutating; `font.import`,
  `font.remove`) write/delete files in the user font directory
  (`NINOCUT_USER_FONTS` or default), honoring `NINOCUT_USER_FONTS` even when
  `NINOCUT_FONTS` is set for loading. `font import <FILE> [--name NAME]
  [--replace]` rejects symlinks/directories, unsupported extensions, files
  over 64 MiB, invalid font bytes, unsafe names/traversal (`invalid_argument`),
  and existing destinations without `--replace` (`invalid_state`); `font
  remove <NAME>` accepts safe filename or unambiguous stem and reports
  `not_found` when missing.
- `text measure` flags (defaults): `--content TEXT` (required),
  `--font-family FAMILY` (`sans-serif`), `--font-size PX` (`16`),
  `--font-weight N` (`400`), `--font-style normal|italic|oblique` (`normal`),
  `--line-height F` (`1.2`), `--letter-spacing PX` (`0`),
  `--align left|center|right|justify` (`left`), `--max-width PX` (optional),
  `--box-size auto|W,H` (`auto`), `--anchor X,Y` (`0,0`),
  `--anchor-mode legacy|pivot` (`legacy`).
- `text measure` returns `content`, `font_family`, `font_style`, `layout`
  (width/height, `line_count`, line boxes,
  serialized `TextWarning` objects), `box` (mode auto/fixed, width/height,
  measured_width/height), `local_bounds`, `clipped_line_count`, and top-level
  `warnings`. With auto box, a set `--max-width` is the box width (engine
  auto-size parity); `measured_width` stays the content width. `local_bounds`
  is the unrotated visible box at origin: legacy `x=-2*anchor.x*width`,
  `y=-2*anchor.y*height`; pivot `x=-anchor.x*width`, `y=-anchor.y*height`.
  Warnings serialize `TextWarning` objects with `kind`: `missing_font`,
  `missing_glyph`, `truncated` (max_lines), or `clipped` (fixed box height);
  renderer warnings map the last two to code `text_truncated`. It never
  rasterizes or writes files.

### Vector paths: bbox normalization, fill-rule aliases, gradients

```pwsh
ninocut node create --kind path --id diamond --anchor 0.5,0.5 --anchor-mode pivot --position 540,500 `
  --commands '[{"cmd":"move_to","to":{"x":100,"y":0}},{"cmd":"line_to","to":{"x":200,"y":100}},{"cmd":"line_to","to":{"x":100,"y":200}},{"cmd":"line_to","to":{"x":0,"y":100}},{"cmd":"close"}]' `
  --closed true --fill-rule even_odd --fill "#ffffff" --session-id <ID> --json
```

- Commands: `move_to {to}`, `line_to {to}`, `cubic_to {control1, control2,
  to}`, `close`. The path must start with `move_to` and contain at least one
  line or cubic command. Polygons/stars are `move_to` + `line_to` sequences +
  `close`. `--commands-file` must be UTF-8 inside the session folder.
- **Geometry and bounds**: cubic segments flatten deterministically at 16
  equal parameter steps plus any interior x/y extrema, so fills, strokes, and
  `local_bounds` cover the tight bounds of the curve itself. Control points
  are not on-curve points and do not expand bounds. Example open arch
  `move_to(10,180)` + `cubic_to(10,20)-(270,20)->(290,180)` renders as one
  smooth arch with bounds `{x:10, y:60, width:280, height:120}` (peak y=60 at
  t=0.5; the control y=20 is outside the curve). `cubic_to` continues the
  current subpath; only `move_to`/`close` begin or end one.
- **Auto-fit and pivot centering**: the path's intrinsic box is the
  `[min_x,max_x] x [min_y,max_y]` of its own raw flattened commands, not a
  shared design box. With legacy `--anchor 0,0 --position 0,0`, raw command
  coordinates render as authored (raw origin preserved; `local_bounds`
  starts at `(min_x,min_y)`). With `--anchor-mode pivot`, the intrinsic
  origin is normalized into the pivot-local box: raw point `p` maps to
  `p - min - anchor*size + position`, so raw offsets are discarded unless
  you compensate. To keep several open paths in one shared coordinate space
  (for example 0..96 logo arcs), either use legacy `--anchor 0,0 --position
  0,0`, or with pivot set each node's position to the raw coordinate of its
  anchor point: `position = min + anchor*size` (with anchor `0.5,0.5` that is
  the raw bbox center; with anchor `0,0` the raw bbox top-left). A path
  authored in its own 0..W/H box is centered on `position` by
  `--anchor 0.5,0.5 --anchor-mode pivot`; for example a star alternates outer
  and inner points in the 0..200 box. There is no explicit path `box`/
  `origin`/preserve-coordinates flag.

- **Fill rule**: scene JSON accepts `non_zero`, `nonzero`, `non-zero` for
  NonZero and `even_odd`, `evenodd`, `even-odd` for EvenOdd; serialized output
  is canonical `non_zero`/`even_odd`. CLI `--fill-rule nonzero|even_odd` also
  accepts the aliases.
- **Gradient note**: path fills/strokes support the same native gradient flags as
  shapes (`--fill-gradient*`, `--stroke-gradient*`); gradients are computed in
  the path's local bounds. Radial gradients reject the angle flag (see
  Material above).

## 4. Animation: values, easing, property paths, clips, modifiers

Clips are attached to scene nodes. Clip start and duration are rational times;
**keyframe times are clip-relative**, strictly increasing, and must be
`<= clip.duration`. Each channel needs at least one keyframe (so
`animation channel add` creates the channel with its first keyframe). Duplicate
keyframe times and empty channels are rejected. A keyframe outside the clip
duration produces a typed error naming the channel, keyframe time, and clip
duration with a hint to extend the clip or move the keyframe.

### Value formats

| Kind | CLI value format | Notes |
| --- | --- | --- |
| scalar | finite number | e.g. `opacity`, `style.font_size` (>0), `style.letter_spacing`, `corner_radius`, `stroke.width` (>=0), `generic.scalar:*` |
| bool | `true` or `false` | `visible`, `generic.bool:*`; booleans hold the earlier keyframe until the next keyframe |
| color | `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, or JSON `{"r":..,"g":..,"b":..,"a":..}` | hex is sRGB converted to linear; JSON color is native linear |
| vec2 | `x,y` or `[x,y]` | `size` (W,H), `generic.vec2:*`; JSON points also accept object/array |
| vec3 | `x,y,z`, `[x,y,z]`, or `x,y` (z=0) | `transform.position`, `.rotation`, `.scale`, `generic.vec3:*` |
| transform | JSON object with optional `position`, `rotation`, `scale`, `anchor` | omitted fields take identity defaults (position 0, rotation 0, scale 1, anchor 0) — include all fields you mean |

### Property paths

| Path (aliases) | Type | Effect |
| --- | --- | --- |
| `transform.position` (`position`) | vec3 | node position |
| `transform.rotation` (`rotation`) | vec3 | degrees |
| `transform.scale` (`scale`) | vec3 | scale |
| `transform` | transform | replaces full transform |
| `opacity` | scalar | node opacity; renderer clamps effective opacity to 0..1 |
| `visible` | bool | node visibility |
| `fill_color` (`fill`/`fill-color`) | color | solid fill; on Text also updates `style.color` |
| `style.color` | color | Text color |
| `style.font_size` | scalar > 0 | Text size |
| `style.letter_spacing` | scalar | Text letter spacing |
| `size` | vec2 W,H | rect/image/video/html size; ellipse radii = size/2 |
| `corner_radius` | scalar | uniform rect or image corner radii |
| `stroke.width` | scalar >= 0 | solid stroke width |
| `stroke.color` | color | solid stroke color |

Generic paths: `generic.scalar:<name>`, `generic.color:<name>`,
`generic.transform:<name>`, `generic.bool:<name>`, `generic.vec2:<name>`,
`generic.vec3:<name>`, `generic.vec4:<name>` (underscore/hyphen prefix aliases such as
`generic_bool:NAME`, `generic_vec2:NAME`/`generic-vec2:NAME`,
`generic_vec3:NAME`/`generic-vec3:NAME`, `generic_vec4:NAME`/`generic-vec4:NAME` are accepted; serde channel tags are
`generic_vec2`/`generic_vec3`/`generic_vec4`). Compatibility names that
must keep working: `generic.scalar:stroke.width`,
`generic.color:stroke.color`, `generic.scalar:mask.<id>.invert` (values >= 0.5
mean true), and `mask.<id>.enabled` (as `generic.bool:mask.<id>.enabled`).
Documented generic names from ADR 0013:

- Masks: `mask.<id>.opacity`, `mask.<id>.feather` (scalar); `mask.<id>.invert`,
  `mask.<id>.enabled` (bool); `mask.<id>.transform` (transform).
- Gradients: `gradient.angle` (linear fill), `gradient.stop.<i>.color`,
  `gradient.stop.<i>.position`, and the same prefixed with `stroke.gradient.`.
  These generic paths are the only way to animate native gradient stops/colors
  (there is no dedicated typed gradient property path); stop count, kind,
  radial shape/center, and adding/removing stops stay static; animated stop
  positions clamp to 0..1; `fill_color` is ignored while a fill gradient
  exists. Stack gradient layers and animate `opacity` for palette crossfades
  beyond fixed stops (for example white→blue to blue→white).
- Effects: `effect.<index>.radius` (blur/glow), `.blur` (shadow),
  `.intensity` (glow), `.color` (glow/shadow), `.offset_x`/`.offset_y`
  (shadow), `.brightness`/`.contrast`/`.saturation` (color_adjust). These
  typed `effect.<index>.<field>` paths are accepted directly by CLI animation
  commands and `animation evaluate --path` and map to
  `generic.scalar:effect.<index>.<field>` (all fields except `.color`) or
  `generic.color:effect.<index>.color`; unknown/malformed paths fail typed
  `invalid_argument` listing the valid fields. The typed string is a CLI
  convenience only: `project.json` uses generic `property_path` variants such
  as `{"channel":"generic_scalar","name":"effect.<index>.<field>"}` or
  `{"channel":"generic_color","name":"effect.<index>.color"}`.
- Node plugin effects (ADR 0036): `generic.scalar:plugin_effect.<i>.<param>`
  (float/int/enum index), `generic.bool:`, `generic.color:`, `generic.vec2:`,
  `generic.vec3:`, `generic.vec4:` update node attachment params (key must exist in `params`;
  complex/enum-name static; missing indices/params ignored; invalid
  values typed render error naming node/plugin/param). See the Node plugin
effects section for examples.

Unknown generic names remain inert in the engine; typed paths are preferred.

### Easing

Easing belongs to the **starting keyframe's segment** to the next keyframe (the
last keyframe's easing is unused). Exact keyframe times resolve to the stored
keyframe value. Default is `linear`. Named aliases map to CSS curves:

| Name | Curve / behavior |
| --- | --- |
| `linear` | identity |
| `step`, `hold` | hold start value until the next keyframe |
| `ease` | cubic-bezier(0.25, 0.1, 0.25, 1.0) |
| `ease-in` | cubic-bezier(0.42, 0.0, 1.0, 1.0) |
| `ease-out` | cubic-bezier(0.0, 0.0, 0.58, 1.0) |
| `ease-in-out` | cubic-bezier(0.42, 0.0, 0.58, 1.0) |
| `back-in` | cubic-bezier(0.36, 0.0, 0.66, -0.56) |
| `back-out` | cubic-bezier(0.34, 1.56, 0.64, 1.0) |
| `back-in-out` | cubic-bezier(0.68, -0.6, 0.32, 1.6) |
| `cubic-bezier:x1,y1,x2,y2` | custom; `cubic-bezier(x1,y1,x2,y2)` alias; x controls must be 0..1, y finite |

Back curves overshoot (values may exceed the endpoint value); scalars, vectors,
colors, and transforms interpolate with the eased fraction.

### Animation CLI commands

```pwsh
# clips
ninocut animation clip add card --id pulse --duration-frames 30 --session-id <ID> --json
ninocut animation clip list [card] [--node card] --session-id <ID> --json  # NODE positional or --node; both is invalid_argument
ninocut animation clip show card pulse --session-id <ID> --json
ninocut animation clip update card pulse --duration-frames 60 --name "Pulse longer" --session-id <ID> --json
ninocut animation clip duplicate card pulse --new-id pulse2 --offset-frames 10 --session-id <ID> --json
ninocut animation clip stagger card pulse --nodes card1,card2,card3 --offset-frames 4 --id-prefix pulse --session-id <ID> --json
ninocut animation clip remove card pulse --session-id <ID> --json

# channels and keyframes
ninocut animation channel add card pulse --path opacity --frame 0 --value 0 --easing ease-out --session-id <ID> --json
ninocut animation channel list card pulse --session-id <ID> --json
ninocut animation channel shift card pulse --path opacity --frames 2 --session-id <ID> --json
ninocut animation channel remove card pulse --path opacity --session-id <ID> --json
ninocut animation keyframe add card pulse --path opacity --frame 15 --value 1 --easing ease-in-out --session-id <ID> --json
ninocut animation keyframe update card pulse --path opacity --frame 15 --new-frame 18 --value 0.9 --session-id <ID> --json
ninocut animation keyframe list card pulse [--path opacity] --session-id <ID> --json
ninocut animation keyframe remove card pulse --path opacity --frame 15 --session-id <ID> --json
```

- `animation clip update NODE CLIP [--name NAME] [--start TIME|--start-frame N]
  [--duration TIME|--duration-frames N]` adjusts an existing clip; use it to
  extend duration instead of recreating clips when a keyframe is out of range.
- `animation clip duplicate NODE CLIP --new-id ID [--name NAME]
  [--start TIME|--start-frame N] [--offset-frames N] [--offset-time TIME]`
  copies a clip; specify an absolute new start or a relative offset.
- `animation clip stagger SOURCE_NODE SOURCE_CLIP --nodes
  NODE1,NODE2,... --offset-frames N [--id-prefix PREFIX]` copies the clip to
  each target node in list order with deterministically generated IDs and clip
  starts spaced by `--offset-frames` (each subsequent target starts N frames
  later). Inspect `animation clip list` for resulting IDs.
- `animation channel shift NODE CLIP --path PATH (--frames N | --time TIME)`
  shifts all keyframes of one channel; resulting keyframes must remain valid
  (non-negative, strictly increasing, within clip duration).
- `animation keyframe remove` refuses to remove the last keyframe; remove the
  channel instead.

### Bulk animation imports (M24)

`animation clip import NODE --file FILE [--replace]` imports one complete
validated `AnimationClip` JSON document (id, name, start, duration, channels,
keyframes, optional modifiers) atomically; an existing clip id requires
`--replace`. `animation channel set-keyframes NODE CLIP --path PROPERTY --file
FILE [--create]` replaces all keyframes of an existing channel (or creates it
with `--create`) from a JSON array or `{"keyframes":[...]}` in native
`Keyframe` serialization; keyframes must be non-empty, strictly increasing,
within the clip duration, and existing channel modifiers are preserved.

```json
{"id":"intro","name":"Intro","start":{"numerator":0,"denominator":1},"duration":{"numerator":3,"denominator":2},"channels":[{"path":{"channel":"opacity"},"keyframes":[{"time":{"numerator":0,"denominator":1},"value":{"type":"scalar","value":0.0},"easing":{"type":"linear"}},{"time":{"numerator":1,"denominator":2},"value":{"type":"scalar","value":1.0},"easing":{"type":"linear"}}],"modifiers":[{"type":"loop","count":2}]}]}
```

`set-keyframes` file example: `[{"time":{"numerator":0,"denominator":1},"value":{"type":"scalar","value":0.0},"easing":{"type":"linear"}},{"time":{"numerator":1,"denominator":2},"value":{"type":"scalar","value":1.0},"easing":{"type":"cubic_bezier","x1":0.0,"y1":0.0,"x2":0.58,"y2":1.0}}]`.

```pwsh
ninocut animation clip import title --file .\intro-clip.json --session-id <ID> --json
ninocut animation clip import title --file .\intro-clip.json --replace --session-id <ID> --json
ninocut animation channel set-keyframes title intro --path opacity --file .\opacity-keys.json --create --session-id <ID> --json
```

### Evaluate animation without rendering: `animation evaluate`

```pwsh
ninocut animation evaluate title --frame 15 --session-id <ID> --json
ninocut animation evaluate title --clip intro --frame 15 --path opacity --session-id <ID> --json
ninocut animation evaluate title --clip intro --time 1/2 --fps 30 --session-id <ID> --json
```

`animation evaluate <NODE> [--clip ID] [--path PATH] [--frame N|--time TIME]
[--fps RATE] [--project FILE] --session-id <ID> --json` samples animation
deterministically without rendering (`animation.evaluate`, session-scoped,
non-mutating). `--frame` and `--time` conflict (default frame 0, project fps or
`--fps`); `--project FILE` selects a session-contained project. Without
`--clip`, it evaluates the node's active scene animation at the timeline
frame/time (all active clips merged, same as rendering). With `--clip ID`, it
evaluates only that clip at the timeline time: active over the inclusive range
`[start, start+duration]`; inactive returns `active: false` with empty
`values`; active returns clip-local time and values. Keyframes are
clip-relative, so **values are evaluated at `timeline_time - clip.start`**;
the reported time/frame is the timeline position. `--path` filters to one exact
property path. The payload includes the node, whether it is animated, the
evaluated frame/time, clip/active metadata, and `values` keyed by canonical
property path (e.g. `opacity`, `transform.position`).

### Channel modifiers

```pwsh
ninocut animation modifier list card pulse --path opacity --session-id <ID> --json
ninocut animation modifier add card pulse --path opacity --type loop --session-id <ID> --json
ninocut animation modifier add card pulse --path transform.position --type ping-pong --count 4 --session-id <ID> --json
ninocut animation modifier remove card pulse --path opacity --session-id <ID> --json
```

- `animation modifier list NODE CLIP [--path PATH]`; `add NODE CLIP --path
  PATH --type loop|ping-pong [--count N]` (`ping_pong` is accepted as a CLI
  alias; serialized JSON `type` is `ping_pong`); `remove NODE CLIP --path
  PATH`.
- Exact M23 behavior: `--path` must name an existing channel (`not_found`).
  A channel supports **at most one modifier**; adding another fails
  `invalid_state` and tells you to remove the existing one first. `--count 0`
  fails `invalid_argument`; `--count N` is the total number of traversals
  including the initial forward traversal (`N=1` plays once; `N` must be >= 1).
  Omitting `--count` stores no count and repeats for the whole clip time.
  Removing from a channel with no modifier fails `not_found`. List payload
  entries are `{path, path_text, type, count}` plus `count`; add returns
  `modifier`, `modifiers`, and `channel`; remove returns `removed` and the
  remaining `modifiers`.
- Evaluation is exact rational wrap (`loop`) or reflect (`ping_pong`) over the
  keyframe span `[first, last]`. Normal keyframe interpolation applies up to
  the last keyframe; after it, the modifier wraps/reflects; values before the
  first keyframe hold the first value. `loop` jumps back to the first keyframe,
  `ping_pong` reverses direction at each end.

## 5. Rendering, audio, exports, and linear light

### Render command and quality controls

`render start [PROJECT] --output PATH` (PROJECT defaults to the session's open
project; output must be inside the session folder; `--output` defaults to
`<project>.mp4`). Output format is chosen by extension and unsupported
combinations fail typed (never silently changes format):

| Extension | Frames | Codecs | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame | H.264 + AAC-LC (or PCM), HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` (HEVC/AV1 silent or AAC-LC/HE-AAC) | `--split N` (2-32); `--video-codec auto|hevc|av1`; audio/audio-effect/normalize/mastering controls apply |
| `.png` | exactly one frame | PNG RGBA8, silent | rejects ranges/audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split N` fails typed frame-count error (1 frame < N) |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | same silent/audio rejections + `--split` frame-count error; `--video-quality 1..=100` when given, else resolved default/preset (default 85; see `encoding.video_quality`) |
| `.webm` | range or single frame | VP9 (default) or AV1 (`--video-codec av1`), with Opus or silent | `--split N` (2-32); `--video-codec auto|vp9|av1`; audio/audio-effect/normalize/mastering/encoding controls apply; resolved mapping in `encoding` |
| `.mkv` | range or single frame | Matroska: H.264 (default), HEVC, AV1, or VP9 (`--video-codec h264|hevc|av1|vp9`) with optional AAC-LC/HE-AAC v1/Opus/FLAC audio (`--audio-codec auto|aac|heaac|opus|flac`) or silent | `--split N` (2-32); audio/audio-effect/normalize/mastering/encoding controls apply; `--audio-bitrate` rejected for FLAC; resolved mapping in `encoding` |
| `.gif` | range or single frame | animated GIF, loop infinite, silent | rejects explicit audio/audio-effect/mastering/bitrate/target-lufs flags; `--split N` (2-32) allowed; quantized palette/1-bit alpha; <=4096 frames |
| `.webp` | exactly one frame | lossless WebP still, silent | single frame only; rejects audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split N` fails typed frame-count error |
| `.mov` | range or single frame | ProRes 422 HQ MOV with optional PCM16 audio via `--audio WAV --audio-codec auto|pcm`; silent without audio | `--split N` allowed; audio/audio-effect/normalize/mastering controls apply; other audio codecs and `--audio-bitrate` rejected typed; no edit lists. Render `.mov` stays ProRes; DNx MOV is written by `codec dnx` and decodes as a `.mov` asset; MXF is written by `codec mxf` and decodes as a `.mxf` asset; raw APV is written by `codec apv` and decodes as a `.apv` video-only asset; raw MPEG-2/MPEG-1 video is decode-only v1 and decodes as a `.m2v`/`.mpv`/`.m1v` video-only asset |
| `.ogv` | range or single frame | silent Ogg Theora | rejects audio/audio-effect/mastering flags; `--split N` allowed |
| `.ivf` | range or single frame | silent VP8 IVF by default or AV1 with `--video-codec av1` | `--video-codec auto|vp8|av1` (vp8 only for `.ivf`; av1 for `.ivf`/`.webm`/`.mp4`); rejects audio flags; `--split N` allowed |
| `.hevc` | range or single frame | silent HEVC Annex-B | rejects audio flags; `--split N` allowed |

`--frame N` or `--frames START:END` (end-exclusive); `--fps RATE` integer or
rational (defaults project fps); `--width`/`--height` override output size.
`--effect-plugin` v3 image plugins with manifest
`"output": {"formats": [...], "dimensions": "custom"}` and DSL
`output { format = ...; width = ...; height = ...; offset_x = ...; offset_y = ...; }`
may change final output dimensions/bounds (host validates manifest/format/
limits; output files contain full output frame; bounds origin exposed on
`EffectOutput`). Single-frame `.png`/`.jpg`/`.jpeg`/`.webp` encode at
plugin output dimensions; multi-frame formats apply the effect sequentially
over raw source-sized frames (prev/next inputs stay raw source-sized) and
require all final frames to share identical dimensions (varying sizes fail
typed `invalid_state`). Real render summary `width`/`height` report final
output dimensions when changed; `--dry-run` validates plugin/params/preset/
inputs and reports planned/source dimensions. `--split N` applies the effect
once in the parent after merging raw frames, so custom dimensions work.

| Flag | Meaning |
| --- | --- |
| `--quality final|preview|draft` | Resolution/quality preset (see table below) |
| `--video-quality 1..=100` | Override H.264 quality (higher = better/larger; QP = 51 - floor(q*50/100), so 85->9, 60->21, 40->31; 100->1) and JPEG quality for `.jpg`/`.jpeg` output (used directly; otherwise resolved encoding default/preset applies, default 85) |
| `--audio-bitrate <KBPS>` | Override AAC bitrate; range 16..=192 kbps (`invalid_argument` outside range) |
| `--encoding-preset web|balanced|high` | Exact mapping `(video quality, AAC kbps)`: `web` = (55, 96), `balanced` = (70, 128), `high` = (85, 168). Explicit `--video-quality`/`--audio-bitrate` override the corresponding value. |
| `--dry-run` | Validate session/project/range/format/effect plugin/params/preset/inputs/audio-mastering plan/encoding/fonts; return render plan with `dry_run: true` and `warnings` (empty for a valid plan; invalid combinations fail typed); reports planned/source `width`/`height` (effect custom dimensions apply at render) and additive `plugin_fuel` per-call budget estimates (`post_effect`, `audio_effect`, `node_effects`; unknown cases null with `basis`/`certainty`); no media written, no directories created |
| `--effect-fuel-limit U64` | Explicit bounded per-call plugin fuel ceiling override (10000..=16000000000) for post/audio/node effect plugins; forwarded to `--split` capture workers; precedence CLI > manifest `effect.fuel_limit` > default 2,000,000,000; below the 200,000,000 base lowers the base too; invalid values typed `invalid_argument` |
| `--strict-warnings` (alias `--fail-on-warning`) | Any render warning makes the command exit non-zero with a typed error carrying the warnings; incomplete output is removed/never published |
| `--normalize-audio` | Deterministic linear LUFS-targeted scalar gain + -1 dBFS peak ceiling before audio encode (MP4 AAC or WebM Opus; rejected for silent formats). Without `--mastering`, this legacy path is unchanged. |
| `--mastering` | Dynamic mastering for MP4/WebM with audio: 3-band multiband compressor + target LUFS + 4x true-peak look-ahead limiter; requires audio; rejected for silent formats |
| `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]` | Apply installed v3 audio plugin once in the parent to prepared render audio after mixing and before normalize/mastering; MP4/WebM with audio only; silent formats/missing audio/wrong-media/disabled/missing plugins fail typed; dry-run validates plugin/params/input; split applies once; summary adds `audio.plugin {plugin_id, frames, channels, sample_rate, fuel_used}`; dry-run `audio_plan` adds `plugin`/`plugin_preset` |
| `--video-codec auto|vp8|av1|hevc|h264|vp9` | Render video codec override; default `auto` per extension; `vp8` only for `.ivf`, `av1` for `.ivf`/`.webm`/`.mp4`/`.mkv`, `hevc`/`h264` for `.mp4`/`.mkv`, `vp9` for `.webm`/`.mkv` |
| `--target-lufs <LUFS>` | Target loudness for normalization/mastering, default `-14`, valid `-70..=-5`; requires `--normalize-audio` or `--mastering` |
| `--backend auto|cpu|gpu` | `cpu` is the deterministic reference; `auto` tries GPU then CPU; GPU renders the full 2D feature set (including node plugin effects via bounded scratch-region readback/upload) without `gpu_cpu_fallback` for supported content (explicit fallback only on adapter/resource/validation errors) |
| `--audio WAV` | External PCM16 WAV soundtrack for MP4 or WebM; replaces automatic timeline audio mix when supplied (rejected for `.gif`, `.png`, `.jpg`/`.jpeg`, `.webp`) |
| `--split N` (alias `--split-jobs`) | N parallel worker processes (2-32) for all render formats; workers render raw source frames, parent merges in order, applies any `--effect-plugin` once in the parent, and performs target encode; requires >=N frames; incompatible with `--clip` |
| `--clip ID` | Render one timeline clip (range relative to the clip); not with `--split` |
| `--effect-plugin ID [--effect-params JSON|HEX] [--effect-preset NAME] [--effect-input NAME=PATH]` | Apply an installed effect plugin to every frame (v3 typed/animated params, presets, extra inputs, prev/next frame auto-supply at raw source dimensions; legacy v2 floats/hex); works with `--split` (applied once in parent after merge, custom dimensions supported). v3 custom output dimensions/bounds require manifest `output.dimensions = "custom"` and DSL `output { format/width/height/offset_x/offset_y; }`; single-frame PNG/JPEG/WebP encode at output dims; multi-frame GIF/WebM/MP4 require identical final dims (varying sizes typed `invalid_state`); real summary `width`/`height` final dims; dry-run planned/source dims. Official effect plugins (glow, deep glow, drop shadow, ~1,100-effect MainFX suite) are **not bundled**; install with `plugin install-official --json` (dry-run shows counts/size) |

**Audio effect plugins:** `render start --audio-effect-plugin ID
[--audio-effect-params JSON] [--audio-effect-preset NAME]
[--effect-fuel-limit U64]` applies an enabled
v3 audio plugin (`effect.media="audio"`, ABI `ninocut.audio-effect/v1`) once in
the parent to external WAV or timeline-mixed audio before normalize/mastering
(MP4/WebM with audio only); params/preset without plugin are rejected, silent
formats/missing audio/wrong-media/disabled/missing plugins fail typed, split
renders apply once, and dry-run validates plugin/params/explicit-audio limits.
Summary `audio.plugin` = `{plugin_id, frames, channels, sample_rate,
fuel_used}`. One-shot CLI: `audio effect input.wav output.wav --plugin ID
[--effect-params JSON] [--effect-preset NAME] [--effect-fuel-limit U64]
--session-id <ID> --json`
(capability `audio.effect`, session-required/mutating): decodes supported
audio/media input to interleaved f32 (1-8 ch, 8000-192000 Hz, <=16,000,000
samples), converts output by `round(clamp(x,-1,1)*32767)` to PCM16 WAV
atomically, reports `plugin_id`, `media:"audio"`, `sample_rate`, `channels`,
`frames`, `duration_seconds`, `fuel_used`, `analysis`, `output`; image/v2
plugins and silent/no-audio inputs are typed `invalid_argument`.

**Effect plugins:** official effect plugins (including glow, deep glow, drop
shadow, and the roughly 1,100-effect MainFX suite) are **not bundled**; install
with `ninocut plugin install-official --json` (dry-run shows counts/size);
installer non-JSON TTY prompt asks once (or `install --official-plugins` /
`install --no-official-plugins`; JSON/non-interactive never prompt and report
`official_plugins_command`). v3 plugins support typed/animated params via
`--effect-params` keyframes (`{"p":{"keyframes":[{"frame":0,"value":0},{"frame":30,"value":1}],"interpolation":"linear|step|ease"}}`),
`--effect-preset NAME`, and repeatable `--effect-input NAME=PATH` (image first
frame RGBA8; data raw bytes <=16 MiB; declared `previous_frame`/`next_frame`
auto-supplied from the render sequence for temporal renders). Legacy v2 uses
float JSON/hex `--effect-params`. Custom output dimensions/bounds: a v3 image
manifest with `"output": {"formats": [...], "dimensions": "custom"}` may use
`output { format = rgba8|rgba32f; width = ...; height = ...; offset_x = ...; offset_y = ...; }`
output expressions (params/context/source dims/literals/math; width/height
finite >=1 rounded positive; offsets rounded i32 bounds origin; same-dimension
legacy `output rgba8;` works too). The host validates descriptor
format/dimensions/bounds against manifest and limits (max dimension 16384,
256 MiB output, overflow) and exposes `width`/`height`/`bounds` on
`EffectOutput`; `"same"` manifests reject custom blocks in the builder and
changed dims in the host. CLI renders: single-frame PNG/JPEG/WebP encode at
plugin output dimensions; multi-frame GIF/WebM/MP4 (and MOV/OGV/IVF/HEVC) apply
the effect sequentially over raw source-sized frames while prev/next stay raw
source-sized, and require identical final-frame dimensions (varying frame
sizes fail typed `invalid_state`); encoding uses final output dimensions;
`--split N` applies the plugin once in the parent after merging raw frames
(custom dims work); real summary `width`/`height` reflect final output dims
when changed; `--dry-run` validates plugin/params/preset/inputs and reports
planned/source dims. Enabled v3 plugin skills are delivered by
`--get-skills --dir PATH --json` at `skills/plugin-<safe-id>[-<slug>]/SKILL.md`
(`plugin.install-official` is the batch official suite command).

Every render summary includes `format`/`video_codec` labels (`mov`/`prores`,
`ogv`/`theora`, `ivf`/`vp8|av1`, `hevc`/`hevc`) and optional `audio.plugin`
when an audio effect plugin ran; silent formats have no audio block.

`--quality` maps in the native renderer:

| Preset | Output scale | Native quality (H.264/AAC) | Default AAC mapping when `--audio-bitrate` omitted* |
| --- | --- | --- | --- |
| `final` | 1.0 (full size) | 85 | 168 kbps |
| `preview` | 0.5 (half width/height) | 60 | 128 kbps |
| `draft` | 0.25 (quarter width/height) | 40 | 96 kbps |

*Native AAC default is `32,000 + quality*1,600` bps clamped to 32-256 kbps;
`--audio-bitrate` overrides it. `--video-quality` overrides the video quality
part of the preset. The `encoding` summary reports effective `video_quality`,
optional `audio_bitrate_kbps` (present when a flag or preset sets it), and
`preset`. For `.webm`, the resolved video/audio encoding mapping is reported
in `encoding` and is authoritative (use that block instead of assuming an
Opus bitrate formula).

Every render summary includes `format`, `video_codec`, and `audio_codec` plus
`output`, optional `clip`, `frames`, `width`, `height` (final output
dimensions when a v3 custom-output effect plugin changes them), `fps`,
`backend`, `warnings`, split metadata when split, `limiter`, `encoding`, and
optional `audio` (silent outputs have no audio codec/audio block). With `--mastering`,
`audio.mastering` reports `lufs_before`, `lufs_after`, `peak_dbfs_before`,
`peak_dbfs_after`, `max_gain_reduction_db`, `average_gain_reduction_db`,
`limiter_max_reduction_db`, `target_reached`, `clipped_samples`, `config`.
`render start --dry-run` validates project/session/range/format
(including effect plugin/params/preset/inputs)/audio-mastering plan/encoding/
fonts; on success it returns the planned/source resolution, fps, frame count,
output extension/codecs, encoding plan, audio plan, font source, and
`warnings` (empty for a valid plan) with `dry_run: true` without writing
media or creating output directories; invalid combinations fail typed before a
render. Custom effect output dimensions are computed at render time, so
dry-run `width`/`height` are planned/source dimensions. Use it before real
renders to catch format/flag/audio/font errors.

**File size expectations**: the native H.264 baseline at final quality is
high-bitrate; 1080p60 for 10 seconds at final can be on the order of 100+ Mbit/s
(roughly 125 MB or more; a very large MP4). Reduce with `--quality preview`/`draft`,
`--video-quality 50..70`, `--encoding-preset web`, and `--audio-bitrate`.
AAC encode/decode can raise decoded sample peaks by about **0.15 dB**; leave
headroom (the default -1 dBFS ceiling helps, and avoid pushing target loudness
to the ceiling).

**Warnings**: always read `warnings`. Missing assets, text warnings,
unsupported features, audio clipping, approximations, and explicit
`gpu_cpu_fallback` are not silent. Use `--strict-warnings` for final
deliverables and `--backend cpu` for reference comparisons. Strict mode fails
typed on any warning and does not leave incomplete output. Render warning
codes:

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

`audio_clipping` with external `--audio WAV` and no processing flags
full-scale/clipped samples already in the supplied source soundtrack, not
clipping newly introduced by NinoCut; inspect `audio analyze <file>` or
`timeline audio` before rendering and compare summary `audio.analysis`,
`audio.analysis_before`, and timeline `audio.clipped_samples`/`pre_clamp_peak`.

**Split rendering**: `--split N` (2-32) works for every render format: workers
render raw source frame ranges, parent merges in order and encodes the target
(MP4/WebM including audio plan, GIF, still formats). It requires at least N
frames and rejects `--clip`; `--effect-plugin` is allowed and applied once in
the parent after merging raw frames (prev/next neighbors come from the full
raw source-sized sequence, so custom output dimensions work; varying plugin
frame sizes fail typed `invalid_state`). Single-frame `.png`,
`.jpg`/`.jpeg`, `.webp` always have one frame, so `--split N` (N >= 2)
fails typed frame-count/frame-range error. Workers honor preview/draft
scaling, each needs its own memory/CPU/cache, strict warnings are aggregated,
failures/atomic publish leave no partial output, and the summary reports
`split_jobs`/`split_chunks`/`split_workers`/`split_devices`. For GPU workers
set `NINOCUT_GPU_DEVICES` (comma-separated adapter names or indices). Do not
over-subscribe RAM/CPU. Codec limits (JPEG single frame/bounded
dimensions/bytes; GIF 4096 frames/16M pixels/256 MiB, 1-bit alpha, quantized
palette; WebP lossless still) are in `docs/codecs.md` and `codec capabilities
--json`.

**GPU parity and partial rendering**: GPU uses wgpu with `RGBA16F`
intermediates and final sRGB; it supports gradients, paths, masks, track
mattes (`fs_matte` alpha/luma/inverted, no fallback), blur/shadow/glow/color adjust (including nested effects/groups/masks),
non-normal blends, clips, groups, opacity, images, and node plugin effects
without `gpu_cpu_fallback` (text glyphs are rasterized on CPU into an image
layer). Node plugin effects keep the GPU path: only the layer's bounded
scratch region is read back to the shared sRGB premultiplied RGBA8 host frame
and the result is uploaded back into a same-region GPU texture (`backend`
stays `gpu`, no fallback warning; WASM execution stays CPU-sandboxed, host
errors/`missing host`/wrong output size are typed errors). Plugin inputs are
byte-identical across backends; chains match CPU within existing GPU
tolerance (~6-8 code values); GPU region render matches the full GPU crop
exactly (readback/upload bounded to the scratch region).
Explicit fallback occurs only for adapter limits/data-texture sizes/>64
masks/target limits/GPU validation errors. GPU output is fixed-adapter/driver
deterministic but may differ from CPU by ~6-8 8-bit code values. Partial
`render_dirty` CPU region rendering supports effects/masks/clips/groups
byte-identically when the dirty rectangle covers effect reach. The 2D GPU
region path renders region-sized canvas/intermediate/final/readback resources
with bounded effect scratch (nested unbounded effect groups still allocate
full-target scratch and composite only the requested region), so it is exact
and avoids full-frame work except that nested case; fallbacks report
`partial_render_fallback`. 3D GPU reports real occlusion-derived
`triangles_rasterized`, deterministic shared-classifier `triangles_clipped`,
and deterministic `triangles_culled` (clip/projection + occlusion queries, CPU
parity); `fragments_written` remains unavailable (0); CI uses Windows
WARP and Linux Mesa lavapipe (`NINOCUT_REQUIRE_GPU=1` + required smoke tests).

### Linear-light compositing (important for opacity/colors)

NinoCut composites in **linear light** and converts to sRGB on output. Opacity
is a linear-light alpha multiplier, not an sRGB brightness percentage. White
over black at opacity 0.2 is linear 0.2 → sRGB ≈ **#7c7c7c (~50% brightness)**,
not `#333333`; 0.16 linear is ≈ **#6f6f6f** and can look like a gray wash.

| Linear opacity of white over black | Output sRGB |
| --- | --- |
| 0.05 | ≈ #3f3f3f |
| 0.10 | ≈ #595959 |
| 0.16 | ≈ #6f6f6f |
| 0.20 | ≈ #7c7c7c |
| 0.25 | ≈ #898989 |
| 0.50 | ≈ #bcbcbc |
| 0.75 | ≈ #e1e1e1 |

- Black at 0.2 over white gives ≈ #e7e7e7; black at 0.5 gives ≈ #bcbcbc.
- A linear gradient midpoint between black and white is linear 0.5 → ≈
  #bcbcbc, not #808080.
- To get a dark sRGB gray, use an explicit hex color (converted from sRGB) or a
  much lower opacity: `#6f6f6f` corresponds to linear ≈ 0.159; `#333333` to
  linear ≈ 0.033. Do not expect `opacity 0.2` to look like 20% gray.

### Timeline audio, synthesis, analysis, and BYO-WAV

```pwsh
ninocut timeline audio --session-id <ID> --json
ninocut audio synth --output .\kick.wav --preset kick --duration 0.4 --amplitude 0.9 --pan 0 --session-id <ID> --json
ninocut audio synth --output .\tone.wav --waveform sine --duration 1 --frequency 440 --end-frequency 880 --attack 0.01 --decay 0.1 --sustain 0.7 --release 0.2 --seed 7 --pan -0.2 --sample-rate 48000 --session-id <ID> --json
ninocut audio analyze .\kick.wav --session-id <ID> --json
```

- `timeline audio` reports audio tracks/clips (asset availability, gain, pan,
  solo, mute, fades, unsupported speed warnings), the 48 kHz stereo mix's peak /
  RMS / integrated LUFS / clipping metrics, and warnings. Mixer behavior:
  clip gain × track gain × **linear** fade envelope; track **pan is linear
  balance** (0 center, -1 full left, +1 full right; it attenuates the opposite
  channel, not constant-power); muted tracks skipped; if any non-muted audio
  track is soloed only soloed tracks mix; clips are summed and each sample is
  clamped to ±1; speed other than 1.0 is skipped with a
  `timeline_audio_speed` warning.
- `audio synth --output <WAV>` generates a deterministic stereo PCM16 WAV
  (48 kHz default; `--sample-rate` defaults to 48000; no external runtime). Source: `--waveform sine|square|saw|triangle|noise`
  or `--preset kick|snare|hi_hat|riser|impact`. Flags: `--duration`,
  `--frequency`, `--end-frequency`, `--amplitude`, `--attack`, `--decay`,
  `--release`, `--sustain`, `--seed`, `--pan`, `--sample-rate` (default 48000).
  Presets use their own pitch/envelope curves and ignore
  frequency/sweep/ADSR flags (duration, amplitude, pan, seed still apply).
  Engine validation: duration 0.01–30 s, frequency/end-frequency 1–20000 Hz,
  amplitude 0–1, sustain 0–1, attack/decay/release 0–30 s, pan -1..1, sample rate
  8000–192000. Noise/presets are deterministic from `--seed`.
- `audio analyze <FILE>` accepts WAV/RF64 (PCM, IEEE float, extensible),
  AIFF/AIFC, CAF lpcm, MP3, AC-3/E-AC-3 and raw WavPack (decode-only v1), FLAC (including
  extended 8/16/24/32-bit 1-8 channels), Ogg Opus/Vorbis/FLAC, HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A,
  ALAC-in-MP4/M4A, Opus-in-MP4/M4A, plus decoded audio streams
  from MP4, AVI, WebM, and Matroska containers. It
  reports sample rate/channels/duration, peak/RMS dBFS (floor -120), integrated
  LUFS (ITU-R BS.1770-style K-weighted, 400 ms blocks, 75% overlap, -70 LUFS
  absolute gate, -10 LU relative gate; null if <400 ms or silent), clipped
  sample count (samples with abs >= 1.0), and a clipping flag.
- `--normalize-audio` without `--mastering` is deterministic **linear gain +
  peak ceiling**, not dynamic: scalar gain toward `--target-lufs` (default
  -14), capped so peak stays <= -1 dBFS, then clamp. Applies to MP4/WebM audio
  and rejected for PNG/JPEG/WebP/GIF; silent/too-short audio is unchanged.
  `--mastering` switches to dynamic mastering (multiband compressor + target
  LUFS + 4x true-peak look-ahead limiter, ceiling -1 dBFS) and requires audio;
  `--target-lufs` requires `--normalize-audio` or `--mastering`.
  Leave headroom for AAC's ~0.15 dB peak rise.
- **Bring-your-own-WAV workflow**: generate music/stems in an external tool as
  PCM16 WAV inside the session folder (or synthesize SFX with `audio synth`),
  `asset import track.wav --id music`, add an audio track
  (`timeline track add --id audio.main --kind audio --gain 0.8 --pan 0`), add
  the clip (`timeline clip add audio.main --id bed --kind audio --asset music
  --start 0 --duration 10 --gain 0.9 --fade-in 0.2 --fade-out 0.4`), check
  `timeline audio`, then render; or pass `--audio track.wav` to `render start`
  for an external WAV soundtrack. For sculpted SFX, synth → analyze → import →
  place on audio track.

### Music arranger and dynamic mastering (M26)

- `audio instruments [--json]` is global non-mutating and lists the 13
  built-in deterministic instruments with `name`, `description`, and default
  config: `sine`, `triangle`, `saw`, `square`, `noise`, `fm`, `pluck`,
  `kick`, `snare`, `hi_hat`, `clap`, `tom`, `riser`. Instrument JSON uses
  `{"kind":"sine"}` style or `{"kind":{"fm":{"ratio":2.0,"index":2.0}}}`.
- `audio compose --score FILE --output WAV [--session-id <ID>] --json` is
  session-required/mutating, reads a session-contained `ninocut.music/v1` JSON
  score, renders deterministic stereo PCM16 WAV (score `sample_rate`, default
  48000) atomically. Payload: `output`, `sample_rate`, `channels`,
  `frames`, `duration_seconds`, `peak`, `clipped_samples`,
  `tracks_rendered`, `analysis`.
- Score shape:
  `{"schema":"ninocut.music/v1","tempo_bpm":120,"time_signature":{"numerator":4,"denominator":4},"bars":2,"sample_rate":48000,"master_gain":1.0,"master_pan":0.0,"tracks":[{"id":"lead","instrument":{"kind":"saw","adsr":{"attack_seconds":0.01,"decay_seconds":0.1,"sustain_level":0.7,"release_seconds":0.1,"level":0.8},"filter":{"cutoff_hz":8000,"resonance":0.0}},"gain":1.0,"pan":0.0,"notes":[{"midi":60,"start_beat":0,"duration_beats":1,"velocity":0.8}],"delay":{"time_seconds":0.3,"feedback":0.35,"mix":0.25},"reverb":{"room_size":0.6,"damping":0.4,"mix":0.25}}]}`
  (either `bars` >=1 or `duration_seconds` >0 <=120, not both; <=64 tracks;
  <=100000 notes total).
- Score bounds/defaults: tempo 20..=400 BPM; time signature numerator 1..=16,
  denominator 1/2/4/8/16/32; sample_rate 8000..=192000; master/track gain
  0..=4; pan/master_pan -1..=1; ADSR attack/decay/release 0..=10 s,
  sustain/level 0..=1; filter cutoff 20..=20000 Hz, resonance 0..=1; FM
  ratio 0.01..=32, index 0..=20; delay time 0.001..=5 s, feedback 0..=0.95,
  mix 0..=1; reverb room_size/damping/mix 0..=1; note exactly one of midi
  0..=127 or frequency_hz 1..=20000, start_beat >=0, duration_beats >0,
  velocity 0..=1 default 0.8, pan -1..=1, detune cents -1200..=1200.
- Timing/mixing: one beat = quarter note; `seconds_per_beat = 60/tempo_bpm`;
  bar = numerator*4/denominator beats; note start sample =
  `round(start_beat*60*sample_rate/tempo_bpm)`, note length =
  `max(1, round(duration_beats*60*sample_rate/tempo_bpm))`, score frames =
  `max(1, round(duration_seconds*sample_rate))` (round half away from zero).
  Linear balance pan per note/track/master; solo/mute rules; per-track delay
  then reverb; output clamped [-1,1]; `clipped_samples` counts pre-clamp >1
  samples; `tracks_rendered` audible track count; deterministic seeded noise.
- `audio master <input> <output> [--config FILE] [--target-lufs LUFS]
  [--ceiling-dbfs DB] [--no-multiband] [--output-gain-db DB] --session-id <ID>
  --json` is session-required/mutating, decodes supported audio inputs
  (WAV/RF64/AIFF/AIFC/CAF/MP3/AC-3/E-AC-3/WavPack/FLAC/Ogg/HE-AAC ADTS/M4A/MP4/FLAC-in-MP4/M4A/ALAC-in-MP4/M4A/Opus-in-MP4/M4A/container audio), applies `MasteringConfig`,
  and writes PCM16 WAV atomically. Flags override `--config FILE` (JSON with
  `true_peak_limiter`, `multiband_compressor` [`enabled`,
  `low_crossover_hz`, `high_crossover_hz`, `bands` x3 with `threshold_db`,
  `ratio`, `attack_ms`, `release_ms`, `makeup_db`], `target_lufs`,
  `output_gain_db`); `--no-multiband` disables the compressor.
- Mastering defaults/order: limiter ceiling -1 dBFS, lookahead 5 ms, release
  80 ms, oversample 4; crossovers 200/2000 Hz; band threshold -18 dB, ratio
  2.5, attack 10 ms, release 150 ms, makeup 0 dB; output gain 0. Order:
  sanitize non-finite -> 0, 3-band Butterworth-tree compressor (if enabled),
  output gain, optional target-LUFS gain (clamped +-60 dB), 4x Catmull-Rom
  true-peak look-ahead limiter (sliding min gain + exponential release),
  final 4x true-peak trim + safety clamp. Output peak <= ceiling.
- Master validation ranges: ceiling -20..=0 dBFS; lookahead 0..=50 ms;
  release 0.1..=2000 ms; oversample must be 4; low crossover 20..=2000 Hz;
  high crossover > low, <=20000 Hz, below Nyquist; band threshold -60..=0 dB,
  ratio 1..=20, attack 0..=1000 ms, release 0.1..=5000 ms, makeup -24..=24 dB;
  target LUFS -70..=-5; output gain -60..=24 dB. Payload reports
  `lufs_before/after`, `peak_dbfs_before/after`, `max_gain_reduction_db`,
  `average_gain_reduction_db`, `limiter_max_reduction_db`,
  `target_reached`, `clipped_samples`, effective `config`, plus output
  metadata. `target_reached` true only if final integrated LUFS is Some and
  within 0.1 LU of target (false without target); single-pass limiter-heavy
  material may report false.

`audio effect <input> <output> --plugin ID [--effect-params JSON] [--effect-preset NAME] [--effect-fuel-limit U64] --session-id <ID> --json` (`audio.effect`, session-required/mutating): decode supported audio/media input to interleaved f32 (1-8 channels, 8000-192000 Hz, <=16,000,000 samples), load enabled v3 audio plugin (`effect.media="audio"`, ABI `ninocut.audio-effect/v1` / `process_audio`), compile params/preset at frame 0, convert output via `round(clamp(x,-1,1)*32767)` to PCM16 WAV atomically inside the session, analyze, and report `input`, `output`, `plugin_id`, `media:"audio"`, `format`, `sample_rate`, `channels`, `frames`, `duration_seconds`, `fuel_used`, `analysis`. Image/v2 plugins and silent/no-audio inputs are typed `invalid_argument`; missing plugin `not_found`; disabled/broken plugin typed `invalid_state`. Never use raw `audio` commands without `--session-id`.

### Audio-reactive baked keyframes (M38)

`audio react <NODE> --source <ASSET_ID|FILE> --feature <FEATURE> --target <TARGET> --from <F> --to <F> [--smoothing 0..=1] [--threshold 0..=1] [--curve linear|ease-in|ease-out|exponential] [--frame-range START:END] [--key-step N] [--fps RATE] [--clip ID] [--replace] [--dry-run] [--project FILE] --session-id <ID> --json` (`audio.react`, session-required/mutating, schema `ninocut.audio.react/v1`, `schemas/audio-react.schema.json`):

```pwsh
ninocut audio react title --source tone --feature rms --target opacity --from 0.2 --to 1.0 --frame-range 0:90 --smoothing 0.7 --threshold 0.1 --curve ease-out --session-id <ID> --json
ninocut audio react box --source .\whoosh.wav --feature high --target scale-uniform --from 1 --to 1.2 --frame-range 10:40 --key-step 2 --dry-run --session-id <ID> --json
```

- **Baked, not live:** analyzes audio frame by frame and writes ordinary editable linear animation keyframes into a normal node clip/channel (`--clip`, default `audio-react`). Playback, render, inspect, `animation evaluate`, cache keys, and `project validate` use the existing animation runtime; there is no runtime audio modifier. Re-run after audio/range/parameter changes (`--replace` overwrites the same property-path channel preserving modifiers; otherwise existing path fails `invalid_state`; other channels/clips preserved). Changing audio does not update already-baked keys automatically.
- **Source:** project asset id or session-contained audio/media file path (absolute or relative to working directory); decoded with the existing native audio pipeline (WAV/RF64 PCM/float/extensible, AIFF/AIFC, CAF, MP3, AC-3/E-AC-3, WavPack, FLAC, Ogg, HE-AAC, MP4/AVI/WebM/Matroska/MPEG-TS/FLV/ProRes MOV/DNx MOV/MXF audio). Raw source only: timeline mix/automation is not applied. Missing source `not_found`; unsupported/non-audio/directory/>2 GiB `invalid_argument`; outside session `invalid_state`.
- **Frames:** `START:END` is end-exclusive; default is `0..ceil(audio_sample_frames * fps_num / (sample_rate * fps_den))`. `--fps` must equal project fps (mismatch `invalid_argument`). Mono = arithmetic channel mean (finite-guarded). Per frame `f`, window = samples `[floor(f*sample_rate*den/num), floor((f+1)*sample_rate*den/num))` (>=1), zero-padded past audio end (short audio warns, never fails). Bounds: frames `<= 100000`, end frame `<= 100000000`, keys `<= 100001`, spectral `fft_len <= 65536`, `frames*fft_len <= 536870912`.
- **Features (pure Rust, deterministic, normalized over the range):** `rms` = `sqrt(mean(x^2))`; `peak` = `max(|x|)`; spectral features use Hann window (`0.5-0.5*cos(2*pi*i/(w-1))`, w>2; 1 for w<=2), fixed FFT `next_power_of_two(ceil(sample_rate*den/num)) >= 2` (radix-2), magnitude `M[k]=|Y[k]|/sum(h)`; `low` <250 Hz (includes DC), `mid` 250..2000 Hz, `high` >=2000 Hz, `band:0..7` fixed log bands `[20*1000^(b/8), 20*1000^((b+1)/8))` Hz (20, 47.43, 112.47, 266.70, 632.46, 1499.94, 3556.56, 8434.33, 20000); band value = `sqrt(sum M[k]^2)` over bins `k*sample_rate/fft_len`. `onset` = half-wave rectified spectral flux `sum_{k=1..=N/2} max(0, M_t[k]-M_{t-1}[k])` with zero previous spectrum at the first analyzed frame. Heuristics only, not beat/tempo/music semantic detection.
- **Normalization/response:** raw max `>1e-9` -> `normalized = raw/raw_max` (clamped 0..=1) else `silent:true` and zeros with warning. Smoothing: `smoothed[0]=normalized[0]; smoothed[i]=smoothing*smoothed[i-1]+(1-smoothing)*normalized[i]`. Threshold gate: `v<=threshold` or `threshold>=1` -> 0 else `(v-threshold)/(1-threshold)`. Curves: `linear: g`, `ease-in: g^2`, `ease-out: 1-(1-g)^2`, `exponential: (exp(5g)-1)/(exp(5)-1)`. Map: `value = from + curved*(to-from)`. No randomness/wall-clock; identical inputs produce identical keyframes.
- **Targets (node-validated allowlist):** `opacity` (scalar, clamped 0..=1, warns if endpoints outside), `rotation[.x|.y|.z]` (vec3 degrees), `scale|scale-uniform[.x|.y|.z]`, `position[.x|.y|.z]` (whole-vector sets all axes; component targets vary one axis and keep the node's current static transform components), `style.font_size`/`style.letter_spacing` (text nodes; font size endpoints 0.01..=4096), `corner_radius` (rect/image), `stroke.width` (node with stroke), `effect.<index>.<field>` -> `generic.scalar:effect.<index>.<field>` (blur radius; shadow blur/offset_x/offset_y; glow radius/intensity; color_adjust brightness/contrast/saturation; index must exist and field must match effect type; non-negative fields reject negative endpoints). `scale-uniform.x|y|z` aliases `scale.x|y|z` and canonicalizes accordingly. `transform.` prefix accepted. Invalid node/kind/effect/target -> `invalid_argument` with node/target context; missing node `not_found`.
- **Keys/clips:** keys at `START + k*key_step` while `< END`, plus closing key at frame `END` holding last analyzed value; all easing `linear`; `key_step >= 1` (default 1). New clip starts at `Time::from_frames(START, fps)` with `duration = Time::from_frames(END-START, fps)`; existing clip span is preserved and keys outside it fail `invalid_argument` (pick another `--clip` or update clip duration). Keyframe times are exact rationals relative to clip start.
- **Atomic/safe:** `--dry-run` validates/analyzes and returns planned keyframes/hashes without writing or notifying. Apply re-checks bytes, atomically saves, verifies readback, sends one watcher notification, and rolls back exact original bytes on verification/notification failure when the file still matches written bytes. Failures never write or notify. Payload (`ninocut.audio.react/v1`): `schema`, `project`, `session`, `node`, `clip`, `target`, `path`, `value_kind`, `source`, `feature`, `feature_parameters`, `fps`, `frame_rate`, `frame_range`, `analysis_frame_count`, `key_step`, `feature_stats` (`raw_min/max/mean`, `normalized_min/max/mean`, `scale`, `silent`), `response` (`processed_min/max/mean`), `keyframes` (`count`, `stepped_count`, `first_frame`, `last_frame`, `easing`, `closing_frame`, bounded `preview` <=5, `last_keyframe`), `clip_start`, `clip_duration`, `created_clip`, `created_channel`, `replaced`, `dry_run`, `applied`, `changed`, `before`/`after` (`revision`, `scene_hash`), `warnings`, `limits`. Human output prints one line; JSON is one `ninocut.cli/v1` envelope with empty stderr.
- **Honest limits:** baked static keyframes (re-bake after audio edits), local session-contained audio only (no live/real-time inputs or timeline mix), normalization relative to range max (loud transients shift quiet-frame mapping), simple fixed FFT/energy/onset heuristics (no beat/music semantic detection), no particles/expressions/custom user functions.

### Codec commands (M24-M26)

`codec capabilities --json` and `codec hardware --json` are global (no
session, non-mutating). `codec capabilities` reports formats (including VP8/AV1
IVF, HEVC, ProRes, DNx MOV, MXF (OP1a/OP-Atom VC-3 + optional PCM16), raw APV (RFC 9924 `.apv`, profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10, optional fixed QP, video-only), raw MPEG-2/MPEG-1 video decode-only v1 (`mpeg2-video`/`mpeg1-video`, `.m2v`/`.mpv`/`.m1v`, pure-Rust `filmcraft-mpeg2v` 0.9.0, no encoder), Ogg Theora, HE-AAC v1 ADTS/M4A/MP4, Ogg Opus/Vorbis/FLAC encode+decode,
WebP lossy/animated, JPEG CMYK/L16, MP3 CBR/VBR, AC-3/E-AC-3 and raw WavPack decode-only
v1 (`ac3`/`eac3`/`wavpack`; WavPack via pure-Rust `wavicle` 0.1.0, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported), extended FLAC including
32-bit, ALAC 16/24-bit mono/stereo, FLAC-in-MP4/M4A `flac-mp4`,
ALAC-in-MP4/M4A `alac-mp4`, Opus-in-MP4/M4A `opus-mp4`), Matroska `matroska` entry (H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC),
encode/decode availability, limits, `render_outputs` (`png`, `mp4`,
`webm`, `mkv`, `gif`, `webp`, `jpg`, `jpeg`, `mov`, `ogv`, `ivf`, `hevc`), and a
`hardware_acceleration` status block from the deterministic side-effect-free
pure-Rust `ninocut-codec::hardware` probe. `codec hardware` reports the probe:
in CI `available:false`, `supported:false`, a reason, `backends` array
(`id/name/platform/codecs/available/probe_detail`), `software_codecs`, and the
compile-time `HardwareBackend` extension point; Windows registers the
optional hardware-only Media Foundation H.264/HEVC decode/encode backend (software
MFTs excluded, safe software fallback on any failure; real hardware execution
not exercised on hosted CI), while Linux keeps the unavailable placeholder;
AV1/VP9/audio hardware operations are not wired. No fake support. All
other codec commands require `--session-id
<ID>`, keep paths inside the session folder, and write outputs atomically;
`codec probe` is read-only. Full matrix and limits live in `docs/codecs.md`:

```pwsh
ninocut codec capabilities --json
ninocut codec hardware --json
ninocut codec probe .\media.ogv --session-id <ID> --json
ninocut codec vp8 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.av1.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out-av1.mp4 --fps 30 --quality 80 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec mkv .\frames .\out.mkv --video-codec h264 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec hevc .\frames .\out.hevc --fps 30 --quality 80 --session-id <ID> --json
ninocut codec hevc .\work\frames .\work\out.ts --fps 30 --audio .\work\tone.wav --audio-codec heaac --audio-bitrate 64 --session-id <ID> --json
ninocut codec h264 .\work\frames .\work\out.ts --fps 30 --audio .\work\tone.wav --audio-codec aac --audio-bitrate 96 --session-id <ID> --json
ninocut codec h264 .\work\frames .\work\out.flv --fps 30 --audio .\work\tone.wav --audio-codec heaac --audio-bitrate 64 --session-id <ID> --json
ninocut codec prores .\frames .\out.mov --fps 30 --profile 422hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx.mov --fps 30 --profile hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx-audio.mov --fps 30 --profile 444 --audio .\sound.wav --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --fps 30 --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --fps 30 --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec frames .\clip.m2v .\frames-out --session-id <ID> --json
ninocut codec theora .\frames .\out.ogv --fps 30 --quality 80 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.m4a --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.aac .\sound.wav --session-id <ID> --json
ninocut codec heaac .\sound.m4a .\sound.wav --session-id <ID> --json
ninocut codec h264 .\frames .\out.mp4 --audio .\sound.wav --audio-codec heaac --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound.wav --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound.mp3 --mode cbr --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec mp3 .\sound.mp3 .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.m4a --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.mp4 --session-id <ID> --json
ninocut codec flac .\sound.flac .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound-flac.m4a .\sound.wav --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.m4a --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.mp4 --session-id <ID> --json
ninocut codec alac .\sound-alac.m4a .\sound.wav --session-id <ID> --json
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec jpeg .\frame.jpg .\frame.png --session-id <ID> --json
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec webp .\frame.png .\frame-lossy.webp --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\anim.webp --fps 30 --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\once.webp --fps 30 --once --session-id <ID> --json
ninocut codec webp .\frame.webp .\frame.png --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json
ninocut codec convert .\frame.png .\frame.jpg --quality 90 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.m4a --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec convert .\sound-flac.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.m4a --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\sound-alac.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec convert .\sound-opus.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.gif .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.webp .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ivf .\frames-out --session-id <ID> --json
ninocut codec frames .\out.hevc .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mov .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ogv .\frames-out --session-id <ID> --json
ninocut codec frames .\clip.mp4 .\frames-out --audio .\audio.wav --session-id <ID> --json
ninocut codec frames .\clip.ts .\frames-out --audio .\audio.wav --session-id <ID> --json
ninocut codec frames .\clip.flv .\frames-out --audio .\audio.wav --session-id <ID> --json
```

- `codec probe` reports `format` (png, png-sequence, gif, webp, jpeg, bmp,
  dds, ktx2, tga, ico, cur, xbm, xpm, pcx, pict, dpx, cineon, emf, wmf, xwd, sunraster, sgi, tiff, exr, hdr, icns, avif, heif, qoi, jxl, jpeg2000, netpbm, psd, wav, avi, mp4, mpegts, flv, mp3, ac3, eac3, wavpack, flac, aac-adts, ogg, ogg-theora, webm,
  matroska, ivf-vp8, ivf-av1, hevc, prores, dnx, mxf, apv, mpeg2video, mpeg1video, unknown) and adds `info` from `MediaInfo` (DNx/MXF video_codec is `dnxhd` for CIDs 1235..=1260, `dnxhr` for 1270..=1274, else `dnx`; MXF reports container/format `mxf` and `pcm` audio; APV reports container/format `apv`, `video_codec: apv`, `frame_rate: null`, `duration_ms: null`, `frame_count` = Access Unit count, `has_video: true`, `has_audio: false`; raw MPEG-2/MPEG-1 video is start-code detected, reports content-detected container/format `mpeg2video` or `mpeg1video`, matching `video_codec`, width/height, reduced rational `frame_rate: [num, den]`, `frame_count` = coded access unit count, `duration_ms`, `has_video: true`, `has_audio: false`; malformed/truncated/unsupported APV or MPEG probe falls back to the detected format with `info: null`):
  container, width/height, frame rate/count, `duration_ms`,
  `has_video`/`has_audio`, PNG additive `image_bits_per_channel` (1/2/4/8/16) and
  `image_color_type` (grayscale/rgb/indexed/grayscale_alpha/rgba), audio sample rate/channels/sample frames/duration,
  additive `audio_bits_per_sample` (FLAC-in-MP4/M4A STREAMINFO or ALAC-in-MP4/M4A `bitDepth`; `Opus` reports none and subtracts dOps pre-skip from stored duration), additive Ogg `stream_count`,
  optional `video_codec`/`audio_codec` labels (includes `cur`/(`xbm`/`xpm`/`pcx`/`pict` image formats) plus DDS additive
  `video_bits_per_pixel`/`video_pixel_format`/`image_compression`, KTX2 additive
  `image_vk_format`/`image_type_size`/`image_mip_levels`/`video_bits_per_pixel`/`video_pixel_format`/`image_compression`, and QOI/JPEG XL/JPEG 2000/Netpbm/PSD/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster/SGI RGB
  additive `image_channels` (QOI 3|4, JPEG XL color + Black + alpha, JPEG 2000 component count, Netpbm source depth, PSD header count, PCX 1 indexed/3 rgb/4 rgba, PICT 1 grayscale-indexed/3 rgb/4 rgba, Sun Raster 1/3/4, SGI RGB 1/2/3/4) with QOI
  `image_colorspace` (srgb|linear; null for other formats), JPEG XL `image_bits_per_channel` (header bits per sample), `image_color_type` (rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha), `image_colorspace` (rgb/gray/xyb/unknown/cmyk) and `frame_count: 1` for non-animated inputs (omitted when animated), JPEG 2000 `image_bits_per_channel` (SIZ precision), `image_color_type` (grayscale/grayscale_alpha/rgb/rgba/indexed/yuv/yuva), `image_colorspace` (rgb/gray/ycbcr/unspecified), and `frame_count: 1`, PSD
  `image_color_mode` (rgb/grayscale/cmyk) and `image_compression` (raw/rle; null
  for other formats), and Netpbm/PSD `image_color_type`
  (Netpbm blackandwhite/grayscale/rgb/blackandwhite_alpha/grayscale_alpha/rgba;
  PSD rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha), XBM bits 1 +
  blackandwhite_alpha + channels 1, XPM bits 8 + rgba + channels 4, PICT bits
  pixelSize/component size or 1 + rgb/rgba/indexed/grayscale + channels 1/3/4 +
  compression raw/packbits, PCX bits
  1/2/4/8 + indexed/rgb/rgba + `image_compression` raw/rle, Sun Raster bits 1/8 +
  blackandwhite/grayscale/indexed/rgb/rgba + `image_compression` raw/rle +
  `video_bits_per_pixel` 1/8/24/32, SGI RGB bits 8 + grayscale/grayscale_alpha/
  rgb/rgba + channels 1/2/3/4 + `image_compression` raw/rle +
  `video_bits_per_pixel` 8/16/24/32, XWD bits max-mask-width/index-bits/1/8/16 +
  rgb/indexed/grayscale/blackandwhite + channels 3/1 + `image_compression` raw +
  `video_bits_per_pixel`, DPX bits 8/10/16 + channels 1/3/4 + raw compression, Cineon bits 10 + rgb + channels 3 + raw compression + `video_bits_per_pixel` 30, EMF/WMF bits 8 + rgba + channels 4 + `image_compression` metafile + `video_bits_per_pixel` 32 (WMF probe falls back to format `wmf` with no `info` for unsupported records; CUR
  container/codec `cur`, hotspots validated but not exposed)
  (fields absent/null when not derivable).
- `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora <png-dir> <out>`: PNG sequence -> native
  VP8/AV1 IVF, silent AV1 WebM (`.webm`), AV1-in-MP4 (`codec av1` `.mp4`,
  `av01`/`av1C`/`colr`, optional `--audio WAV --audio-codec aac|heaac|pcm
  --audio-bitrate`), HEVC Annex-B (`.hevc`), HEVC-in-MP4 (`.mp4`, optional `--audio
  WAV --audio-codec aac|heaac|pcm --audio-bitrate`), MPEG-TS (`.ts`, H.264/HEVC
  Annex-B 188-byte packets, PAT/PMT/PCR/PES PTS, optional AAC-LC/HE-AAC v1 ADTS
  audio only; pcm rejected for .ts), ProRes MOV (`.mov`, optional
  `--audio WAV --audio-codec pcm` PCM16 little-endian `soun` track; 1-8 ch
  8000..=192000 Hz, no edit lists; `--audio-bitrate` rejected), or
  Ogg Theora (`.ogv`), or DNxHD/DNxHR MOV (`codec dnx` `.mov`, profiles
  lb|sq|hq|hqx|444 default hq; optional `--audio WAV --audio-codec pcm` PCM16
  little-endian `soun` track 1-8 ch 8000..=192000 Hz, no edit lists;
  `--audio-bitrate` rejected; 4:2:2 profiles require even width, 444 any
  width, alpha dropped opaque; AVdn sample entry, CBR exact-size samples,
  <=100000 frames/16384 side/1 GiB movie), or MXF (`codec mxf` `.mxf`,
  profiles lb|sq|hq|hqx|444 default hq; OP1a default frame-wrapped VC-3 with
  optional Broadcast Wave PCM16 audio 1-8 ch 8000..=192000 Hz, padded to
  picture duration; `--op-atom` single-essence clip-wrapped VC-3 picture and
  no audio; output must be `.mxf`, `--audio-codec` pcm/auto, `--audio-bitrate`
  rejected typed, deterministic content-derived IDs/timecode and zeroed
  timestamp, <=100000 frames/16384 side/1 GiB/8 GiB RGBA; decode OP1a/OP-Atom
  VC-3 CIDs 1235..=1260/1270..=1274 + PCM wave/AES3 ST 331, unsupported
  picture/sound typed not_implemented), or raw APV (`codec apv` `.apv`,
  profiles 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 default
  422-10, aliases accepted, optional fixed `--qp` 0..=63/0..=75, 4:2:2 even
  width required, 4444 straight alpha, deterministic single-thread
  BT.709 limited-range `au_size`-prefixed `filmcraft-apv` 0.9.0
  `encode_raw_au` output; output must be `.apv`, `--fps` and audio flags
  rejected typed `invalid_argument`, <=100000 frames/16384 side/64M
  pixels/1 GiB stream/8 GiB RGBA; decode `au_size`-prefixed or direct
  `aPv1` Access Unit to straight RGBA8 with <=4096 PBUs/AU, strict trailing
  rejection, malformed/truncated/trailing typed decode, unsupported
  profile/layout/limit typed unsupported; video-only; no encode command for raw
  MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`, decode-only v1 via `filmcraft-mpeg2v`
  0.9.0, start-code content detection, 4:2:0/4:2:2 chroma, B-frame display
  order, field-pair weaving, `repeat_first_field` without duplication, odd-
  dimension crop, limited-range integer BT.601/BT.709 to straight RGBA8 with
  nearest-neighbour chroma upsampling, <=1 GiB/<=100000 frames/<=16384
  side/<=64M pixels/<=8 GiB RGBA, 4:4:4 and limits typed unsupported,
  malformed/truncated typed decode, video-only); scene/timeline video
  sampling falls back to the render fps). `--fps RATE` default 30; `--quality 1..=100` default 80
  for VP8/AV1/HEVC/Theora; ProRes `--profile
  proxy|lt|standard|422|422hq|4444|4444xq` (default 422hq; 4444 preserves
  alpha). 8-bit 4:2:0 opaque except 4444; deterministic; bounded (<=100000
  video frames, <=16384 side, <=64M audio frames/256 MiB PCM).
- `codec heaac <input> <output> [--bitrate KBPS default 96, 8..=192]`: WAV ->
  HE-AAC v1 ADTS `.aac` or M4A `.m4a` (profile `heaac_v1`), or
  `.aac`/`.m4a`/`.mp4` -> WAV; mono/stereo SBR rates 16-96 kHz subject to
  `oxideav-aac` band tables (typed unsupported for some 88.2/96 kHz configs);
  M4A/MP4 use explicit hierarchical SBR ASC (AOT 5) and have no gapless
  edit-list trim; `codec h264 --audio-codec heaac` and render `.mp4
  --audio-codec heaac` mux H.264+HE-AAC; probe adds `audio_profile`
  (`aac_lc`/`heaac_v1`/`heaac_v2`; HE-AAC v2/PS encode and decode are
  unsupported, probe only classifies the ASC profile).
- `codec jpeg <input> <output> [--quality 1..=100 default 85]`: PNG <-> JPEG
  still (extension chooses direction); decode L8/RGB24/CMYK/YCCK (Adobe
  APP14)/L12/L16 grayscale to opaque RGBA8; bounded dimensions/pixels/bytes.
- `codec ogg <input> <output> [--quality 1..=100 default 80] [--codec opus|vorbis|flac default opus] [--stream INDEX] [--serial U32]`:
  WAV -> Ogg Opus (`.ogg`/`.opus`, 48 kHz 1-8 ch), Ogg Vorbis (`--codec
  vorbis`, mono/stereo 8-192 kHz, CLI quality 1..=100), or Ogg FLAC mapping
  version 1.0 (`--codec flac`, `.ogg`/`.oga`; WAV PCM preserved 8/16/24/32-bit,
  1-8 ch, 8-192 kHz; `--quality` ignored), or Ogg Opus/Vorbis/FLAC -> WAV
  (Opus mapping family 0/1 1-8 ch, Vorbis 1-8 ch gapless, FLAC 8/16/24/32-bit
  1-8 ch with WAV bit depth preserved and payload `bits_per_sample`).
  Multiplexed Ogg WAV decode selects the first logical stream in BOS order by
  default, or 0-based `--stream INDEX`, or `--serial U32` (mutually exclusive,
  decode-only; encode paths reject typed `invalid_argument`; out-of-range
  `not_found`; payload `stream_count`). Library API supports all/by-serial
  streams. Unknown Ogg codecs fail typed `unsupported`. Ogg FLAC encode/decode
  is deterministic, bounded by shared Ogg/FLAC limits, validates mapping
  header/version, metadata block types/lengths (first metadata packet must be
  `VORBIS_COMMENT`, other blocks skipped bounded), STREAMINFO/frame CRCs/
  frame sequence/granule/EOS; no cover-art/application semantics beyond
  validation/skipping.
- `codec mp3 <input> <output> [--mode cbr|vbr default cbr] [--bitrate KBPS 32..=320 default 192 CBR] [--quality 0..=9 default 4 VBR, 0 best/9 smallest]`:
  WAV <-> MP3; explicit `--bitrate` with VBR or `--quality` with CBR fails
  typed `invalid_argument`; decode trims LAME delay/padding for CBR and VBR
  (exact NinoCut round-trip); streams without valid LAME tag untrimmed.
- `codec flac <input.wav> <output.flac|.m4a|.mp4>` / `.flac|.m4a|.mp4 -> .wav`: PCM WAV
  8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended FLAC APIs, preserving
  bit depth/channels/rate; `.m4a`/`.mp4` write deterministic audio-only FLAC-in-MP4/M4A (`fLaC` sample entry + version-0 `dfLa` STREAMINFO, one FLAC frame per MP4 sample, no video track) and decode writes extended PCM WAV; legacy PCM16 mono/stereo 8-96 kHz `.flac` remains.
- `codec alac <input.wav> <output.m4a|.mp4>` / `.m4a|.mp4 -> .wav`: PCM WAV 16/24-bit mono/stereo 8-192 kHz via extended ALAC APIs, preserving bit depth/channels/rate to WAV; `.m4a`/`.mp4` write deterministic audio-only ALAC-in-MP4/M4A (`alac` sample entry + version-0 `alac` magic cookie wrapping the 24-byte ALACSpecificConfig, one ALAC frame per MP4 sample, no video track); malformed input fails `decode`, unsupported profiles/PCM bit depths fail `unsupported` (`not_implemented`), invalid extension pairs fail `invalid_argument`.
- Opus-in-MP4/M4A (`--codec opus` on `.m4a`/`.mp4`, labels `opus-m4a`/`opus-mp4`): deterministic audio-only ISO BMFF `Opus` sample entry + exactly one version-0 `dOps` (big-endian pre-skip 120, input rate 48000, output gain 0, mapping family 0 mono/stereo or family 1 1-8 channels), one 20 ms Opus packet per MP4 sample, 48000 media timescale, run-length `stts` 960-sample durations with trimmed final sample so `mdhd` duration = pre-skip + exact input frames, no edit list; `.m4a` `M4A `/`isom`/`mp42` `ftyp`, `.mp4` `isom`/`isom`/`mp41`; bounded decode reconstructs `OpusHead` and applies pre-skip/trailing trim, validates sample entry (`samplesize=16`, entry rate 48000, channels 1-8 matching dOps), single `dOps`, mapping/table/timescale/duration/chunk consistency, rejects encryption (`sinf`/`schm`/`tenc`) and fragmented `mvex`; input/output <=256 MiB, coded <=256 MiB, PCM <=64,000,000 samples, <=1,000,000 MP4 samples; audio-only (no video track, no AV1 video+Opus).
- `codec webp <input> <output> [--fps RATE default 30] [--quality 1..=100 default 80] [--lossy] [--once]`:
  single PNG -> lossless WebP default or lossy with `--lossy`; PNG sequence
  dir -> animated WebP with `--fps`/`--lossy`/`--once` (default infinite
  loop, `--once` loop count 1); `.webp -> .png` still/first frame; lossy
  quality 1..=100 with lossless alpha, max 4096 frames/16M pixels/256 MiB.
- `codec gif <input-dir> <output.gif> [--fps RATE default 30] [--once]`: PNG
  sequence -> animated GIF; default infinite loop, `--once` plays once;
  palette deterministically quantized, alpha threshold 128.
- `codec convert <input> <output> [--quality 1..=100] [--bitrate KBPS] [--codec opus|vorbis|flac|alac] [--bit-depth 8|16] [--hotspot x,y]`:
  session-scoped atomic single-file conversion, output format from extension.
  Images: PNG/JPEG/WebP/GIF (first frame)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR (.hdr/.pic)/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (.jxl, decode-only; not a target)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`, `.jph` source only)/Netpbm (P1-P7)/PSD (flattened composite) -> PNG/JPEG/WebP/BMP/DDS/KTX2/
  TGA/ICO/CUR/XBM/XPM/PCX/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode 512-padded/`PICT`-prefixed/trimmed v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct, regions, clipping/crop/scaling; unsupported opcodes/layouts typed; probe pict)/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (`.sgi`/`.rgb` targets only, deterministic verbatim 24-bit RGB planar bottom-to-top dropping alpha; decode accepts 1..=4 channels/RLE; `.bw`/`.rgba` targets rejected)/TIFF (`.tif`/`.tiff`)/OpenEXR (`.exr`)/HDR (`.hdr`/`.pic`)/ICNS (`.icns`)/AVIF (`.avif`, quality 1..=100 default 80)/HEIF/HEIC (`.heic`/`.heif`, quality 1..=100 default 80, opaque frames only; probe reports container/format/codec `heif`, bits 8, `yuv420p`)/QOI (`.qoi`, lossless straight alpha, probe qoi + `image_channels`/`image_colorspace`)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`, deterministic lossless RGBA8 via `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT auto/3 levels/1 layer/LRCP; `.jph` decode-only/rejected typed `invalid_argument`; probe `jpeg2000` + bits/channels/color_type/colorspace)/JPEG XL (`.jxl` is decode-only and rejected as a target; source decodes keyframe 0 to straight-alpha RGBA8 with orientation applied and sRGB color request, probe jxl + `image_bits_per_channel`/`image_color_type`/`image_channels`/`image_colorspace` + `frame_count: 1` for stills; CMYK/CMS/ICC/limits typed unsupported; malformed/truncated typed decode)/Netpbm (`.ppm`/`.pnm`, PPM P6 RGB8 dropping alpha; probe netpbm + `image_channels`/`image_color_type`; >255/16-bit and unknown PAM tuples typed unsupported)/PSD (`.psd`, minimal PSD v1 RGB8/RGBA8 Raw preserving alpha, lossless RGBA8 roundtrip; probe psd + `image_color_mode`/`image_compression`; PSB v2/bitmap/indexed/duotone/Lab/multichannel/ZIP typed unsupported; composite only, no layer write)/CUR (`.cur`, deterministic PNG-compressed 32-bit RGBA8 entry sides 1..=256, `--hotspot x,y` decimal coordinates validated inside image default 0,0, payload `hotspot: [x,y]`; probe `cur`)/XBM (`.xbm`, strict 7-bit ASCII 1-bit, deterministic encode alpha>=128 -> 1, RGB discarded; probe bits 1/`blackandwhite_alpha`/`image_channels` 1)/XPM (`.xpm`, strict XPM3 `#RGB`/`#RRGGBB`/`#RRGGBBAA`/`None`/`background`, keys c/m/s/g/g4, <=65,536 colors, lossless deterministic `#rrggbb`/`#rrggbbaa` encode; XPMEXT/named colors/other hex lengths typed unsupported)/PCX (`.pcx`, deterministic PCX v5 24-bit RGB RLE dropping alpha; decode versions 0/2/3/4/5 raw/per-plane-row RLE, 1/2/4-bit 16-color indexed, 8-bit 256-color VGA palette, 8-bit 3-plane RGB, 8-bit 4-plane straight RGBA; bpp>8/planes>4/unsupported layouts typed unsupported; probe pcx)/EMF (`.emf`, deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` dropping alpha; decode strict 88/100/108+ byte `EMR_HEADER` signature `0x464D4520` version `0x10000`, exact `nBytes`/`nRecords`, positive bounds, 4-byte-aligned records, `EMR_EOF` with exact `SizeLast`/no trailing bytes, raster subset `BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` SRCCOPY identity onto opaque white RGBA8, typed unsupported for other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster/limits; probe `emf`)/WMF (`.wmf`, deterministic 22-byte placeable inch 1440 + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` dropping alpha; decode strict optional validated placeable header, 18-byte standard header version `0x0300`, exact word count/`MaxRecord`, word records >=3, `META_EOF` no trailing bytes, raster subset `DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB` SRCCOPY onto opaque white RGBA8, typed unsupported for without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version 0x0100/limits; probe `wmf` or format `wmf` without `info` when unsupported)/Sun Raster (`.ras`/`.sun`, deterministic type 1 24-bit BGR raw dropping alpha, decode types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps, strict RLE; unsupported variants typed; probe sunraster)/SGI RGB (`.sgi`/`.rgb` targets deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top dropping alpha; decode `.sgi`/`.rgb`/`.bw`/`.rgba` verbatim/strict RLE dimension 1/2/3 1..=4 channels to straight RGBA8, shared/non-monotonic tables accepted, bpc=2/zsize>4/colormap 1..=3/limits typed unsupported; probe sgi)/XWD (`.xwd`, deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks dropping alpha; decode always-big-endian header/color tables, ZPixmap 1/8/16/24/32 masks/indexed/grayscale, optional TrueColor tables accepted, XYBitmap, and Xlib-packed XYPixmap with xoffset/bitmap_unit/bitmap_pad/bit_order/stride validation, opaque RGBA8, DirectColor/unsupported variants typed; probe xwd). Audio:
  WAV/RF64/MP3/FLAC (including extended 8/16/24/32-bit)/AIFF/AIFC/CAF/AC-3/E-AC-3 (decode-only v1; `.ac3`/`.ec3` targets rejected typed `invalid_argument`)/raw WavPack `.wv` (decode-only lossless v1 via pure-Rust `wavicle` 0.1.0; block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, strict block/sub-block/contiguity/CRC/magnitude/declared-total validation, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/trailing typed decode; `.wv` target rejected typed `invalid_argument`)/Ogg Opus/Ogg
  Vorbis/Ogg FLAC/HE-AAC ADTS/M4A/MP4 (including FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, and Opus-in-MP4/M4A) -> WAV/MP3/FLAC/AIFF/AIFC/CAF/Ogg (Opus, Vorbis, or
  FLAC via `--codec`; FLAC `.ogg`/`.oga`)/HE-AAC `.aac`/`.m4a` (plain `.m4a` stays HE-AAC)/audio-only FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`)/audio-only ALAC-in-MP4 `.m4a`/`.mp4` (`--codec alac`)/audio-only Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; `.mp4` requires `--codec flac`, `--codec alac`, or `--codec opus`). `--bit-depth` applies only to `.png` targets: 8 default (RGBA8, 16-bit PNG high-byte normalized) or 16 (16-bit PNG input preserved via decode_png16/encode_png16; 8-bit sRGB upsampled v*257; EXR/HDR linear clamped + sRGB OETF with highlights clipped); PNG payload adds `bits_per_channel`; PNG 16-bit is sRGB-encoded straight-alpha (profiles ignored), 16-bit APIs decode 16-bit gray/GA/RGB/RGBA only, and `codec frames`/engine PNG assets normalize 16-bit PNG to RGBA8. AIFF/AIFC PCM is 8/16/24/32-bit 1-8ch
  8-192 kHz (`NONE`/`sowt`); BMP decodes uncompressed 8/16/24/32-bit and
  encodes deterministic 32-bit BGRA; DDS decodes legacy uncompressed bitmask
  formats (A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8, 24-bit RGB, 16-bit
  R5G6B5/A1R5G5B5/A4R4G4B4, generic contiguous masks, L8, A8), DXT1/BC1,
  DXT3/BC2, DXT5/BC3, ATI1/BC4U, ATI2/BC5U, and DX10 formats including
  BC4_UNORM, BC6H_UF16 (95), BC6H_SF16 (96), BC7_UNORM (98), and
  BC7_UNORM_SRGB (99) (top-level mip only, strict block bounds, odd crop; BC7
  decodes all eight BPTC modes to straight-alpha RGBA8 with the reserved
  all-zero mode transparent black and DX10 OPAQUE forcing alpha 255; BC6H
  decodes all fourteen endpoint modes to opaque RGBA8 through bounded
  half-float linear-to-sRGB conversion with clamped values and opaque-black
  reserved modes; signed BC4S/BC4_SNORM/BC5_SNORM, cubemaps/volume/arrays/
  DX10 1D/3D/premultiplied/unsupported typed `unsupported`) and encodes
  deterministic uncompressed A8R8G8B8 BGRA with straight alpha; KTX2 decodes
  2D 8-bit uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB vkFormat values
  (9/16/23/29/30/36/37/43/44/50) and block-compressed BC1_RGB/BC1_RGBA/BC3/
  BC4/BC5/BC6H/BC7/ETC2 UNORM/SRGB
  (131/132/133/134/137/138/139/141/143/144/145/146/147/148/151/152;
  BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 DFD models, 4x4x1 blocks, block-aligned level 0,
  partial-block crop, SRGB transfer/linear alpha validation where an alpha
  sample exists, straight alpha for BC7/ETC2 RGBA, opaque alpha for BC6H/ETC2
  RGB, ETC1/ETC2 T/H/planar color + EAC alpha, level 0 only) with strict
  identifier/header/index/DFD/KVD validation, and encodes deterministic
  uncompressed VK_FORMAT_R8G8B8A8_UNORM (37) preserving straight alpha
  (BasisLZ/Zstandard/ZLIB/other supercompression, VK_FORMAT_UNDEFINED, other
  vkFormat including BC4_SNORM/BC5_SNORM/BC2/ETC2 punchthrough 149/150/EAC_R11
  153/154/EAC_R11G11 155/156/ASTC, premultiplied alpha, 1D/3D/array/cubemaps
  typed `unsupported`); TGA decodes uncompressed/RLE true-color
  24/32-bit, 8-bit grayscale and 8-bit color-mapped with all origins and encodes
  deterministic 24-bit (opaque) or 32-bit BGRA (alpha) TGA; ICO decodes type-1
  multi-entry PNG/BMP-DIB (deterministic largest area, highest depth, lowest
  index) and encodes single PNG-compressed 32-bit RGBA8 1..=256 px. CUR (type
  2) shares the ICO parser/selection; entry hotspots are validated inside each
  entry image and ignored for selection/rendering/probe, encode stores
  `--hotspot x,y` validated inside the image (default 0,0), probe reports
  `cur` (valid type-2 TGA remains `tga`). XBM decodes strict ASCII C text
  (`<name>_width`/`<name>_height`, optional bounds-checked hotspots, `static
  [unsigned] char <name>_bits[]`, hex/octal/decimal 0..=255, comments, exact
  byte count; MSB-first padded rows, padding ignored; bit 1 opaque black, bit 0
  transparent) and encodes bit 1 for alpha>=128 (RGB discarded). XPM decodes
  strict XPM3 C arrays (#RGB/#RRGGBB/#RRGGBBAA/None/background, keys
  c/m/s/g/g4 priority c,m,g,g4, 1..=4 char symbols, N colors + H rows; XPMEXT/
  named colors/other hex lengths typed unsupported) and encodes deterministic
  lossless #rrggbb/#rrggbbaa XPM3 (first-appearance palette <=65,536, 1..=4
  char symbols over 92 printable ASCII chars excluding quote/backslash). PCX
  decodes ZSoft versions 0/2/3/4/5 with encoding 0 raw or 1 strict
  per-plane-row byte-run RLE in 1/2/4-bit 16-color indexed (bpp*planes<=4),
  8-bit 1-plane 256-color VGA-palette indexed (exact trailing 0x0C + 768
  bytes), 8-bit 3-plane RGB, and 8-bit 4-plane straight RGBA; bpp>8, planes>4,
  8-bit 2-plane and low-bitplane >4 index bits are typed unsupported;
  malformed/truncated/RLE-overrun/palette/trailing input is typed decode;
  encode writes deterministic PCX v5 24-bit RGB RLE dropping alpha. PICT
  decodes 512-byte-padded, `PICT`-prefixed, and trimmed big-endian QuickDraw
  v1/v2 records (validated frame/stanza/HeaderOp, v2 word-aligned or v1
  byte-aligned opcodes, NOP/Clip/Version/HeaderOp/Short+LongComment/
  EndOfPicture/Bits+PackBits+DirectBits Rect+Rgn, 1-bit BitMap, indexed
  1/2/4/8-bit PixMaps, DirectBits 16/24/32-bit packTypes 0/1/2/3/4, white
  opaque RGBA8 canvas with clip/regions/crop/scaling, strict RLE/header/
  truncation/trailing decode, unsupported opcodes/layouts typed unsupported)
  and writes deterministic 512-byte-padded v2 DirectBitsRect 32-bit packType 4
  planar PackBits RGB dropping alpha (width <= 4095); probe `pict`, bits,
  channels 1/3/4, rgb/rgba/indexed/grayscale, raw/packbits. Sun Raster
  decodes big-endian 32-byte headers (magic 0x59a66a95, depth 1/8/24/32, type 0
  RT_OLD/1 RT_STANDARD raw BGR, 2 RT_BYTE_ENCODED continuous byte-run RLE with
  0x80 0x00 literal escape and 0x80 count value repeating count+1 bytes, 3
  RT_FORMAT_RGB raw RGB for 24/32-bit), maptype 0 none (depth 1 MSB-first
  0 black/1 white, depth 8 grayscale, depth 24/32 truecolor, 32-bit leading pad
  ignored opaque alpha 255), maptype 1 equal-RGB R/G/B planes (depth 1 exact 2
  entries, depth 8 1..=256 indexed with out-of-range decode, truecolor
  colormap unsupported), maptype 2 raw/unknown unsupported; TIFF/IFF/
  experimental/unknown types typed unsupported; malformed/truncated/overrun/
  length-mismatch/trailing input typed decode; encode writes deterministic
  RT_STANDARD type 1 24-bit BGR raw dropping alpha; probe reports `sunraster`,
  bits 1/8, channels 1/3/4, color types, compression raw/rle, and
  `video_bits_per_pixel`. SGI RGB decodes strict big-endian 512-byte headers
  (magic 474, storage 0/1, bpc 1 only with bpc=2 typed unsupported, dimension
  1/2/3 validated against zsize 1..=4, colormap 0 only, pixmin/pixmax/dummy/
  imagename ignored), bottom-to-top no-padding planar rows (SGI lower-left
  origin), 1..=4 channels to straight RGBA8 (opaque grayscale, grayscale+straight
  alpha on dimension 3, opaque RGB, straight RGBA), exact verbatim bytes, and
  strict per-row RLE STARTTAB/LENGTHTAB absolute offsets after header with
  nonzero ranges inside file, trailing bytes rejected, shared/non-monotonic
  rows accepted per spec, and strict packets (0x00 terminator, high-bit
  literals 1..=127, low-bit runs 1..=127, 0x80 rejected, exact width, no
  truncation/overrun/trailing); encode writes deterministic verbatim 24-bit
  RGB planar bottom-to-top dropping alpha; probe reports `sgi`, bits 8,
  channels 1/2/3/4, grayscale/grayscale_alpha/rgb/rgba, compression raw/rle,
  and `video_bits_per_pixel` 8/16/24/32. DPX decodes strict 768-byte file + 640-byte image headers with magic SDPX/XPDS endianness, V1.0/V2.0, generic >=1408, header-sum/image-offset bounds, encryption 0/0xFFFFFFFF, ignored metadata, single element, orientation 0; descriptors Luma 6/RGB 50/RGBA 51 straight alpha/ABGR 52, 8/16-bit raw packing 0, 10-bit packed/filled Method A/B, round-to-nearest 10/16->8 scaling, raw encoding 0 only, element offset 0/0xFFFFFFFF/equal, eol/eoa padding validated in exact span; no Cineon/log transfer/multi-element/RLE/YCbCr/planar/animation; encode deterministic big-endian SDPX V2.0 10-bit RGB Method A raw offset 2048 (generic 1664/industry 384/user 0, ditto 1, encryption 0xFFFFFFFF, zeroed headers, alpha dropped opaque, exact 8-bit roundtrip); probe `dpx`, bits 8/10/16, channels 1/3/4, color type grayscale/rgb/rgba, raw, video_bits_per_pixel bit_size*channels. Cineon decodes strict big-endian 1024-byte headers (magic 0x802A5FD7, generic >=1024, header-sum/image-offset bounds, ignored metadata/descriptors/transfer hints), orientation 0, exactly 3-channel 10-bit RGB big-endian 32-bit words (R bits 31..22, G 21..12, B 11..2, bits 1..0 ignored) with validated eol/eoi padding in the exact span, round-to-nearest 10->8 scaling to opaque RGBA8 without log conversion, typed decode/unsupported on truncation/trailing/offset/other bit sizes/channels/packing/interleave/sign/sense/limits; encode deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 (zeroed metadata, alpha dropped opaque, exact 8-bit roundtrip); probe `cineon`, bits 10, channels 3, color type rgb, raw, video_bits_per_pixel 30. XWD decodes always-big-endian
  version 7 headers and XWDColor tables; byte_order at offset 28 only selects
  pixel data word/bit order (LSBFirst 0/MSBFirst 1; other values typed decode errors), header_size
  >= 100 within input (ignored window name), exact table/data length, ZPixmap
  1/8/16/24/32 TrueColor masks/indexed/grayscale, optional TrueColor tables
  <= 65,536 entries validated and ignored, XYBitmap 1-bit, and XYPixmap depth
  1..=32 with Xlib xoffset/bitmap_unit/bitmap_pad/bit_order/byte_order unit
  normalization and rounded stride validation, strict palette/masks/padding/
  bounds; DirectColor/unsupported variants typed; opaque RGBA8 alpha 255;
  deterministic big-endian header + byte_order 0 (LSBFirst pixel words)
  ZPixmap TrueColor 32 bpp depth 24 encode; probe reports `xwd`,
  bits/channels/color type/compression raw/video_bits_per_pixel.
  PICT is implemented in `pict.rs` with strict padded/OLE/trimmed header
  detection, v2/v1 stanzas, opcode loop, region masks, PackBits/row layouts,
  white-canvas compositing, and deterministic canonical encoder; probe
  `pict`.
  TIFF decodes first-page 8-bit grayscale/
  RGB/RGBA (uncompressed/Deflate/LZW) and encodes deterministic uncompressed
  RGBA8; OpenEXR decodes single-part scanline/single-level tiled half/float
  RGB(A) or Y (uncompressed/RLE/ZIP1/ZIP16/PIZ) to linear HDR RGBA and encodes
  deterministic uncompressed float32 RGBA (RGBA8 paths clamp linear RGB [0,1],
  apply sRGB OETF, linear-clamp alpha, and linearize sRGB on encode). Radiance
  HDR decodes RGBE/XYZE headers, new-style RLE and old-style/raw scanlines and
  signed X/Y orders to linear f32 RGBA/RGBA8 (alpha 1.0) and encodes
  deterministic RGBE RLE/raw (alpha discarded). ICNS decodes modern PNG entries
  and legacy ARGB/RGB RLE entries with masks (largest area, highest bit depth,
  lowest index), rejects JPEG 2000/metadata types typed, and encodes single
  PNG-bearing square sides 16..=1024 (alpha preserved). Defaults: JPEG 85, AVIF 80, HEIF/HEIC 80, Ogg 80, Opus-in-MP4 80, MP3 192 (32..=320), HE-AAC 96 (8..=192).
  `--quality` only JPEG/AVIF/HEIF/HEIC/Ogg/Opus-in-MP4 targets; `--bitrate` only MP3/HE-AAC `.aac`/`.m4a`;
  `--codec` only Ogg (`opus`/`vorbis`/`flac`) and FLAC/ALAC/Opus-in-MP4 (`.m4a`/`.mp4` with `flac`, `alac`, or `opus`) targets; `--hotspot` only `.cur` targets; inapplicable flags/unsupported pairs fail typed
  `invalid_argument` with no partial output. Payload labels include `png`,
  `jpeg`, `gif`, `webp`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `dpx`, `cineon`, `emf`, `wmf`, `xwd`, `sunraster`, `sgi`, `tiff`, `exr`, `hdr`, `icns`, `jpeg2000`, `wav`, `mp3`, `flac`, `aiff`,
  `aifc`, `ac3`, `eac3`, `wavpack`, `ogg-opus`, `ogg-vorbis`, `ogg-flac`, `aac-he`, `mpegts`, `flv`, `flac-m4a`/`flac-mp4`, `alac-m4a`/`alac-mp4`, `opus-m4a`/`opus-mp4`.
- `codec frames <input> <output-dir> [--audio WAV]`: decodes IVF VP8/AV1,
  HEVC Annex-B (`.hevc`/`.h265`) or H.264/HEVC/MJPEG MP4, ProRes MOV, DNx MOV, MXF, APV (`.apv`; video-only), raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`; video-only), Ogg
  Theora `.ogv`, animated GIF/WebP (all frames), JPEG/PNG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000/Netpbm/PSD
  (one frame), AVI/MP4/WebM/Matroska (.mkv; H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC; Defaults: JPEG 85, Ogg 80, Opus-in-MP4 80, MP3 192
  (32..=320), HE-AAC 96 (8..=192).
  `--quality` only JPEG/Ogg/Opus-in-MP4 targets; `--bitrate` only MP3/HE-AAC `.aac`/`.m4a`;
  `--codec` only Ogg/FLAC/ALAC/Opus-in-MP4 targets; inapplicable flags/unsupported pairs fail typed
  `invalid_argument` with no partial output. Payload labels include `png`,
  `jpeg`, `gif`, `webp`, `bmp`, `dds`, `tga`, `ico`, `tiff`, `exr`, `wav`, `mp3`, `flac`, `aiff`, `aifc`,
  `caf`, `ac3`, `eac3`, `wavpack`, `ogg-opus`, `ogg-vorbis`, `aac-he`, `opus-m4a`/`opus-mp4`.
- `codec frames <input> <output-dir> [--audio WAV]`: decodes IVF VP8/AV1,
  HEVC Annex-B (`.hevc`/`.h265`) or H.264/HEVC/MJPEG MP4 (HEVC `hvc1`
  with PCM16/AAC-LC/HE-AAC v1 audio included), MPEG-TS `.ts`
  (H.264/HEVC + ADTS AAC-LC/HE-AAC v1), FLV `.flv` (H.264 + raw
  AAC-LC/HE-AAC v1), ProRes MOV, DNx MOV, MXF, APV (`.apv`; video-only), raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`; video-only), Ogg
  Theora `.ogv`, animated GIF/WebP (all frames), JPEG/PNG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm/PSD (one frame),
  AVI/MP4/MPEG-TS/FLV/WebM/Matroska (.mkv H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC)
  to a PNG sequence; `--audio WAV` extracts audio from containers with
  audio (MP4/MPEG-TS/FLV/AVI/WebM/Matroska/ProRes MOV/DNx MOV/MXF; PCM16 from MOV/MXF); silent MXF rejects `--audio` typed `not_found`; APV and raw MPEG video reject `--audio` typed `invalid_argument` (video-only); audio-only Ogg and silent/new video inputs
  reject `--audio` typed. Existing `codec h264|webm|mp4|avi|apng` stay
  available (`codec webm --video-codec av1` writes AV1 `V_AV1`+`av1C` WebM
  with optional `--audio` WAV/Opus; `codec av1 ... .webm` writes silent AV1
  WebM; WebM probe reports `video_codec: av1`; `.webm` video assets decode
  VP9 or AV1; `codec av1 ... .mp4` writes AV1-in-MP4 `av01`/`av1C`/`colr`
  with optional PCM16/AAC-LC/HE-AAC audio, probe reports `video_codec: av1`,
  and `.mp4` video assets decode AV1 plus H.264/HEVC/MJPEG); `.ts` assets are accepted as scene/timeline video assets
  (`asset kind video_mpegts`; 188-byte packets only, .m2ts unsupported) and `.flv` assets are accepted as scene/timeline
  video assets (`asset kind video_flv`; FLV v1 H.264 Constrained Baseline 8-bit + AAC-LC/HE-AAC v1 only, no VP6/VP8/VP9/AV1/Sorenson/MP3/Nellymoser/Speex/encryption/subtitles, deterministic onMetaData write/read-skip, not a render output); raw AC-3/E-AC-3 and raw WavPack inputs are audio-only and `codec frames` rejects them typed (use `codec convert` to WAV).
  Input files are capped at 2 GiB and read fully into memory; video frames are
  decoded and retained as RGBA8 in memory before PNG output under
  `MAX_NATIVE_DECODED_BYTES` = 8 GiB total decoded RGBA (356 1920x1080 frames
  = 2,952,806,400 bytes ~2.75 GiB fits; 60 4K UHD frames ~1.99 GiB fits;
  larger decodes fail typed `unsupported`/`not_implemented` with
  `decoded ... exceeds the native size budget`). Budget RAM for the decoded
  bytes plus input and PNG buffers.
- Limits/unsupported (see `docs/codecs.md` and `codec capabilities --json`):
  JPEG <=16384 side/64Mi px/256 MiB; GIF <=4096 frames/16M px/256 MiB; WebP
  <=16384 side/16M px/4096 frames/256 MiB; VP8/AV1 <=100000 frames/16384
  side/512 MiB encoded/8 GiB decoded RGBA; HEVC/H.264/ProRes/DNx/MXF/APV/Theora/MPEG-2/MPEG-1
  <=100000 frames/16384 side/1 GiB bitstream or stream/8 GiB decoded RGBA (APV <=64M pixels/frame, <=4096 PBUs/AU; MPEG <=64M pixels/frame)
  (shared `MAX_NATIVE_DECODED_BYTES`; AVI/VP9/WebM video decoded RGBA also
  <=8 GiB); Ogg <=256 MiB/2M pages/1M packets/64M PCM samples/3600 s; MP3
  <=256 MiB/64M PCM; AC-3/E-AC-3 decode-only v1 `filmcraft-ac3` 0.9.0 <=256 MiB coded/64M PCM/1M
  frames (AC-3 bsid 8..=10 8-48 kHz; E-AC-3 bsid 11..=16 16-48 kHz, 1/2/3/6 blocks, primary substream 0 only;
  mono through 5.1 WAV/SMPTE order without downmix; no CRC/dialnorm/pre-noise/encoder; E-AC-3 AHT/enhanced coupling/stream type 3 typed unsupported); raw WavPack `.wv` decode-only lossless v1 `wavicle` 0.1.0 <=256 MiB coded/64M PCM/1M
  blocks (block versions 0x402..=0x410; mono/stereo; 16/24/32-bit integer PCM and 32-bit float; deterministic PCM16; hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported; malformed/truncated/overrun/no-audio/trailing typed decode; no encoder); FLAC <=256 MiB/32M PCM; HE-AAC <=256 MiB/64M PCM/1M
  frames; MPEG-TS <=256 MiB input/<=1 GiB output/<=6M packets/<=64 MiB PES/<=256 MiB
  elementary stream/<=1M ADTS frames; FLV <=512 MiB input/<=256 MiB output/<=1M tags/<=24-bit tag bytes/<=100k video frames/<=1M audio frames/<=2M NALs/<=7 days timestamps; TIFF/OpenEXR/HDR/ICNS <=16384 side/64M px/256 MiB input and output buffers
  (EXR and HDR linear RGBA f32 working buffer caps decode/encode at 16,777,216 px); ICNS <=256 entries. Hardware codec probe reports available:false on hosted CI
  (deterministic; optional Windows Media Foundation hardware-only H.264/HEVC
  decode/encode with safe byte-identical software fallback; Linux placeholder;
  AV1/VP9/audio hardware not wired). Vorbis encode is mono/stereo (no
  >2ch encode); Ogg Vorbis decode 1-8 ch; Opus encode requires 48 kHz 1-8 ch;
  HE-AAC is v1 mono/stereo in ADTS/M4A/MP4 (no HE-AAC v2/PS; M4A/MP4 have no gapless edit-list trim);
  ALAC is 16/24-bit mono/stereo 8-192 kHz and ALAC-in-MP4 is audio-only (no video+ALAC,
  multi-track, cover art, edit lists, or fragmented MP4);
  DNx decode accepts AVdn/AVdh CIDs 1235..=1260 and 1270..=1274 (8/10/12-bit 4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha, BT.709/BT.2020) with exact-size CBR validation; DNx audio PCM16 little-endian only, 1-8 ch 8000..=192000 Hz, <=64M sample frames/256 MiB PCM, no edit lists/multi-track; encode drops alpha (opaque), requires even width for 4:2:2, and has no field-coded/VBR encode.
  MXF accepts OP1a frame-wrapped and OP-Atom clip-wrapped VC-3 (same CIDs/formats) in presentation order to straight RGBA8 and PCM wave/AES3 ST 331 sound to interleaved PCM16; encoder profiles lb|sq|hq|hqx|444 (same even-width/opaque rules), optional OP1a Broadcast Wave PCM16 audio (1-8 ch 8000..=192000 Hz, <=64M sample frames/256 MiB PCM, padded to picture duration), OP-Atom picture only; strict bounded contiguous KLV chain (<=1024 tracks/1M audio chunks, <=100000 frames/16384 side/1 GiB movie/8 GiB RGBA); unsupported picture/sound typed `not_implemented`, malformed/truncated/trailing/overlap/cyclic data typed `invalid_argument`; deterministic content-derived package IDs/timecode/metadata with zeroed timestamp.
  APV accepts `au_size`-prefixed Access Unit sequences or a single direct `aPv1` Access Unit and decodes deterministically single-threaded to straight RGBA8 (BT.709/BT.2020 limited/full range, limited-range 4:0:0 expansion, 4444 alpha), bounds <=4096 PBUs/AU, <=100000 frames, <=16384 side, <=64M pixels/frame, <=1 GiB stream, <=8 GiB RGBA; profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10 (4:2:2 even width, 444/4444/400 any width, alpha only in 4444, 400-10 monochrome); malformed/truncated/trailing typed `invalid_argument`, unsupported profile/layout/limit typed `not_implemented`; video-only, not a render output and not a `codec convert` target.
  Raw MPEG-2/MPEG-1 video decode-only v1 uses pure-Rust `filmcraft-mpeg2v` 0.9.0 (default features disabled, deterministic single-threaded): start-code detection (valid sequence header plus sequence extension -> `mpeg2video`, otherwise `mpeg1video`), 4:2:0/4:2:2 chroma, progressive/interlaced frame and field pictures (opposite-parity field pairs woven into one frame), B-frame display order, `repeat_first_field` parsed without duplication, quantiser matrices, rational frame rate incl. extensions, odd-dimension cropping, limited-range integer BT.601/BT.709 conversion to opaque straight RGBA8 with nearest-neighbour chroma upsampling; limits <=1 GiB input, <=100000 frames, <=16384 side, <=64M pixels/frame, <=8 GiB RGBA; 4:4:4 chroma and limit violations typed `not_implemented`, malformed/truncated/corrupt streams typed `invalid_argument`; video-only, no encoder command, not a `codec convert` target, not a render output.
  video alpha unsupported except ProRes 4444/4444XQ, DNx/MXF/APV decode, and image codecs.
- M28 render formats: `.mov` ProRes 422 HQ with optional PCM16 audio
  (`--audio WAV --audio-codec auto|pcm`; other codecs/`--audio-bitrate`
  rejected typed; silent without audio), `.ogv` silent Ogg Theora,
  `.ivf` silent VP8 default / AV1 with `--video-codec av1`, `.hevc` silent
  HEVC Annex-B; all support `--split`, dry-run, strict warnings; silent
  formats reject audio/audio-effect/mastering flags typed. `.mp4` supports H.264 default,
  HEVC (`--video-codec hevc`), and AV1 (`--video-codec av1`, `av01`/`av1C`/`colr`).
  `--video-codec` other combinations typed `invalid_argument`; summary labels
  `mov/prores`, `ogv/theora`, `ivf/vp8|av1`, `mp4/h264|hevc|av1`, `hevc/hevc`.
- Assets: PNG/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR/PIC/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm/PSD and single-frame GIF/WebP are still (`.cur` kind `image_cur`, `.xbm` kind `image_xbm`, `.xpm` kind `image_xpm`, `.pcx` kind `image_pcx`, `.pict`/`.pct` kind `image_pict`, `.xwd` kind `image_xwd`, `.dpx` kind `image_dpx`, `.cin` kind `image_cineon`, `.emf` kind `image_emf`, `.wmf` kind `image_wmf`, `.ras`/`.sun` kind `image_sunraster`, `.sgi`/`.rgb`/`.bw`/`.rgba` kind `image_sgi`, `.qoi` kind `image_qoi`; `.jxl` kind `image_jxl`; `.jp2`/`.j2k`/`.j2c`/`.jph` kind `image_jpeg2000`; `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` kind `image_netpbm`; `.psd` kind `image_psd`); multi-frame GIF/WebP
  store all frames/timing in the asset map, animate deterministically at
  playhead/source time, and hold the last frame after finite loops. CAF lpcm,
  WAV (including IEEE float/extensible/RF64), AIFF/AIFC, MP3, raw AC-3/E-AC-3
  (kinds `audio_ac3`/`audio_eac3`, decode-only v1), raw WavPack `.wv` (kind
  `audio_wavpack`, decode-only v1 via pure-Rust `wavicle` 0.1.0, mono/stereo
  16/24/32-bit integer and 32-bit float to deterministic PCM16, no encoder)/FLAC/Ogg
  Opus/Vorbis audio is supported in timeline mixing, `timeline audio`,
  `audio analyze`, and `audio effect` (also extended FLAC 32-bit, HE-AAC
  ADTS/M4A/MP4, FLAC/ALAC-in-MP4/M4A, ProRes/DNx MOV, and MXF PCM16 audio files). Video assets also accept
  `mov`/`mxf`/`apv`/`m2v`/`mpv`/`m1v`/`ogv`/`ivf`/`hevc`/`h265`; `.mov` and `.mxf` timeline audio clips decode
  their optional PCM16 audio track (`.mxf` asset kind `video_mxf`); `.apv` is a
  video-only video asset (`video_apv`) with no audio track; `.m2v`/`.mpv` are
  `video_mpeg2` and `.m1v` is `video_mpeg1`, video-only assets with no audio
  track.

### Timeline audio formats and timeline commands

Timeline audio mixing accepts WAV (including IEEE float/extensible/RF64),
AIFF/AIFC, CAF lpcm, MP3, raw AC-3/E-AC-3 and raw WavPack (decode-only v1;
`.ac3` kind `audio_ac3`, `.ec3` kind `audio_eac3`, `.wv` kind `audio_wavpack`),
FLAC (legacy/extended), FLAC-in-MP4/M4A,
ALAC-in-MP4/M4A, Opus-in-MP4/M4A, and Ogg
Opus/Vorbis/FLAC audio assets; `audio analyze` also accepts HE-AAC ADTS/M4A/MP4,
FLAC-in-MP4/M4A (`format: flac-mp4`), ALAC-in-MP4/M4A (`format: alac-mp4`),
Opus-in-MP4/M4A (`format: opus-mp4`), and decoded container audio. Ogg
Opus/Vorbis/FLAC `.ogg`/`.opus` and `.m4a` (`asset kind audio_m4a`; `.mp4`
keeps `video_mp4` and audio-only FLAC/ALAC/Opus-in-MP4 also decodes) assets are imported
with `asset import` and placed on audio tracks like WAV. The mixer behavior
is documented above.

### Timeline commands (for audio/video overlays)

`timeline info`, `timeline create`, `timeline set-duration`,
`timeline set-in-out`, `timeline track add|update|remove|list`, `timeline clip
add|update|remove|list`, `timeline transition set|clear`, `timeline marker
add|update|remove|list`. Tracks support video/audio/text/group; clips support
video/audio/text/group/image, asset, start/duration, source in/out, speed, gain,
fades, transition in/out. Transition kinds: `cross_dissolve`, `fade`, `wipe`,
`slide`, `dip_to_color`. Timeline mutations are transactional; overlapping
clips, out-of-bounds clips/markers, pan outside -1..1, negative gain, fades
longer than clip, and invalid transition durations are rejected. Timeline MP4 and WebM
renders mix timeline audio when no `--audio` override is given; PNG, GIF, and
WebP outputs are silent.

### Project and asset commands

- `project create NAME`, `project open FILE`, `project close`, `project info`,
  `project context [--node ID]`, `project update` (`--name`, `--fps`,
  `--width`, `--height`, `--background`, `--metadata`/`--metadata-file`/
  `--clear-metadata`), `project validate`, `project doctor [--apply-safe]`,
  `project memory show [--project FILE]`,
  `project memory set --file FILE [--project FILE]`,
  `project qa`, `project collect --output FILE [--project FILE]`, `project save`,
  `project state` (forced HTML states), `project materialize-html`,
  `project import-otio FILE`.
  `project collect --session-id <ID> --output <FILE>.ncpkg [--project FILE] --json`
  builds a deterministic self-contained `.ncpkg` ZIP (manifest schema
  `ninocut.project-package/v1`, format `ninocut.ncpkg/v1`) with exact
  `project.json` bytes, only referenced assets under `assets/` (unused skipped),
  used user fonts under `fonts/` (system/bundled/generic/`NINOCUT_FONTS` fonts
  recorded but never bundled), installed referenced plugins under
  `plugins/<id>/{marketplace.json,plugin.wasm}` (missing plugins recorded in
  `unresolved`, collection succeeds; disabled status recorded), valid
  `.ninocut/agent.json` under `metadata/agent.json`, and sorted `manifest.json`
  entries/hashes/limits/capabilities. Missing referenced assets/mappings fail
  typed `not_found`; symlinked/escaping inputs or outputs and bad memory fail
  typed `invalid_state`/`invalid_argument`; output must stay in the session
  folder and end in `.ncpkg`; atomic unique temp + readback replace, errors
  leave no partial output. Deterministic bytes (fixed 1980 ZIP timestamps, no
  absolute paths/timestamps/signatures/encryption), bounds 1024 entries /
  256 MiB per file / 512 MiB total; collect-only — no restore/import command
  yet. See `docs/editor-cli.md`.
  Project memory is advisory persistent local configuration at
  `<project folder>/.ninocut/agent.json` (schema `ninocut.agent/v1`): bounded
  closed fields `style`, `target`, `resolution {width,height}` (1..=65535),
  `fps {numerator,denominator}` (positive u32, reduced on save), `rules`
  (<=64 unique strings <=512 chars, no control chars), `preferred_plugins`
  (<=32 unique plugin ids, plugin id syntax; not required installed); file
  max 256 KiB, no timestamps, deterministic pretty JSON + trailing newline.
  `project memory show` is read-only and fails typed for missing/malformed/
  oversized/unsafe memory (`error.context.kind`, optional `field`, symlink/
  escape rejection `memory_unsafe_path`); `project memory set` validates the
  session-contained input JSON then creates `.ninocut/` safely and saves via
  unique `create_new` temp + atomic rename + exact readback (idempotent
  `changed:false` when bytes match). Context includes a `memory` section
  (`path`, `present`, `valid`, `status` `absent|valid|invalid`, `revision`,
  `size_bytes`, `config` or null, bounded `errors`; absent is
  `present:false,valid:false,config:null`) and memory validation errors in
  `diagnostics`; doctor reports memory validation issues plus advisory
  `memory_plugin_missing` warning / `memory_plugin_disabled` info and
  `memory_resolution_mismatch`/`memory_fps_mismatch` info, never mutates
  memory (including `--apply-safe`). Memory never enforces style/rules/
  plugins/resolution/fps at render; local folder only, no sync.
  Start with `project context --session-id <ID> --json` to gather read-only
  context instead of many list/show calls: schema
  `ninocut.project.context/v1`, metadata summary (bounded entries/values with
  counts/truncated flags), duration/state, scene/composition
  nodes+precomps (bounded with `limits`/`truncated`), assets (hash/size/image
  dimensions/capped refs/missing refs), fonts (families used and available/
  missing, capped per-family nodes), animation clips/channels/keyframe ranges,
  timeline tracks/clips/markers/audio, installed/used plugins with
  installed/disabled/missing status (capped used entries), and `diagnostics`
  (static validation/preflight; not a render/inspect replacement). `--node ID`
  focuses one scene node plus related asset/precomp, animation, effects,
  plugin effects, fonts, HTML states, and diagnostics; unknown node IDs are
  typed `not_found`. Output is deterministic with no timestamps; asset hashes
  are skipped above `limits.max_asset_hash_bytes` or after the aggregate
  512 MiB `max_asset_hash_total_bytes` budget (deduplicated by canonical
  path), asset symlinks escaping the project directory are rejected before
  probing/hashing as `asset_path_escapes_project` (asset entry
  `rejected:true`, null metadata), checkpoint scans are capped
  (500 files / 16 MiB per file / 128 MiB total), project JSON reads are capped
  at 64 MiB, and media dimensions/durations are not probed statically.
  `project doctor --session-id <ID> --json` returns read-only static issues
  (`schema` `ninocut.project.doctor/v1`; deterministic code/severity/target
  ids/message/suggested_action, bounded issues, summary counts including
  safe_fixes_available/applied and changed, final state hashes). It reuses
  `project validate`/`project context` static diagnostics and adds validation
  scene/timeline/precomp codes, empty timeline/track checks, asset-kind
  mismatches, session/state checks, and canonical JSON detection.
  `--apply-safe` only applies two safe, output-preserving, non-destructive
  repairs atomically: canonical project JSON formatting when semantic JSON is
  identical, and normalization of safe relative asset paths (`./` or repeated
  `/`). It re-verifies the raw project SHA-256 before saving and fails typed
  `invalid_state`/`stale_revision` if the file changed; post-save readback is
  verified and rollback restores exact original bytes only while the file
  still matches what was written (concurrent external edits are preserved and
  rollback/watcher errors reported honestly). Symlinked asset escapes report
  `asset_path_escapes_project`; project JSON is capped at 64 MiB. Unused
  assets/precomps, missing fonts/plugins/media, and all content or behavior
  changes are suggestion-only and never automatic; destructive changes require
  explicit user action. Read-only runs never write project or session files.
  Static only (not render/inspect); render warnings, frame visual quality,
  video/audio decode, glyph coverage, HTML/CSS compile/DOM state references,
  and plugin WASM runtime behavior are not checked.
  `project qa --session-id <ID> --json [--project FILE] [--frame-range START:END]
  [--step N] [--min-text-hold-frames N] [--max-issues N]
  [--crowd-threshold N]` runs deterministic read-only motion-design quality
  checks (`schema` `ninocut.motion.qa/v1`, `schemas/motion-qa.schema.json`;
  no pixels rendered, no files written, no mutation). Returns effective
  `frame_range`/`step`/`sampled_frames`, `safe_area`, `checks` (with
  `pin_validation` reported `not_applicable` since NinoCut has no corner-pin/
  perspective warp model), bounded deterministic `issues`, `summary` counts/
  `by_code`/`truncated`, `limits`, and `heuristics` with exact formulas/limits.
  Frame ranges are `START:END` end-exclusive everywhere (including each issue's
  aggregated `frame_range`). Defaults: frame range is the full project duration
  (static projects `0:1`), step is the smallest step sampling at most 300
  frames (explicit steps that would exceed 300 samples fail `invalid_argument`),
  `--min-text-hold-frames 45` (>=1), `--max-issues 256` (1..=1000),
  `--crowd-threshold 8` (>=1); out-of-range frame bounds and invalid options
  fail typed `invalid_argument`, missing projects typed `not_found`. Issue
  codes: `offscreen` (error), `clipped_offscreen`, `out_of_safe_area` (5% inset
  for visible text and `logo`-tagged nodes), `overlap` (visible painted leaves;
  excludes groups/adjustment/precomps/HTML containers/ancestors/track-matte
  pairs; geometric only), `text_hold` (closed visible text intervals shorter
  than threshold; `fix.duration_frames`; pre-range open-start intervals and
  open holds/sub-step transitions skipped), `crowd` (> threshold visible painted leaves changing transform or
  world bounds >0.5 px between consecutive samples), `judder` (world-bounds
  center translation acceleration >= 2000 px/s^2 across three samples; not
  rotation/scale/optical/sub-sample), `flash` (analytic solid-color/bounds/
  opacity frame proxy with >=0.35 adjacent change and reversal; not
  pixel-accurate; gradients/images/video/HTML/meshes/glyphs/masks/effects
  excluded), `low_contrast` (analytic WCAG solid text over opaque solid
  scene background or fully covering opaque solid rect/ellipse/rounded rect
  with real ellipse/rounded geometry containment; ratio <3.0; gradients/images/
  rotated/uncertain shapes/etc skipped), and `low_contrast_not_evaluated`
  (info issue with reason when adjustment layers can affect the text or its
  backdrop in any composition scope, so no confident low_contrast/no-issue
  conclusion is emitted).
  Issues carry `code`, `severity`, `node`/`nodes`, `frame_range`, `message`,
  `fix`, `suggested_action`, `details`, sorted/deduplicated and truncated at
  `--max-issues` with full summary counts.
  `project patch apply FILE [--dry-run] [--expected-revision REV] [--project FILE] --session-id <ID> --json` applies a bounded
  `ninocut.patch/v1` document (`schema` + ordered `operations`, FILE inside
  the session folder, max 4 MiB/1000 operations). Supported operations:
  `node.update` (`id` + non-empty `set`), `node.create` (`id`+`kind`,
  optional `parent`, `set`), `node.delete` (`id`), `node.reparent`
  (`id`+`parent` id or null, optional `index`). Supported `set` fields:
  `name`, `visible`, `opacity`, `blend_mode`, `position`, `rotation`,
  `scale`, `anchor`, `anchor_mode`, `adjustment`, `tags` (full
  replacement; `[]` clears), `track_matte`, `fill`, `stroke_color`,
  `stroke_width`, `size`, `corner_radius`, `corner_top_left`,
  `corner_top_right`, `corner_bottom_right`, `corner_bottom_left`,
  `asset`, `fit`, `source_in`, `source_out`, `speed`, `volume`,
  `looped`, `content`, `font_family`, `font_size`, `font_weight`,
  `font_style`, `text_color`, `line_height`, `letter_spacing`,
  `text_align`, `max_width`, `box_size`, `markup`, `commands`, `closed`,
  `fill_rule`, `precomp`, `time_offset`, `time_scale` (vectors accept
  `"x,y[,z]"` or number arrays; null clears optional `track_matte`,
  `fill`, `source_out`, `max_width`, `box_size`). Unknown schema/fields/
  operations/set keys fail `invalid_argument` naming operation index and field
  path; overlapping same-node+field edits, duplicate creates/ids, operations
  after delete, duplicate deletes, and reparent cycles fail `invalid_state`
  with `error.context.kind="conflict"`; invalid nodes/tags/precomps/assets/
  project validation fail typed with operation index; any error leaves project
  and session files byte-identical with no notification. `--dry-run` returns
  the full planned diff (`applied:false`, `dry_run:true`, `operations`,
  ordered `changes`, `changed_nodes`, `before`/`after` revision+scene_hash,
  `state`, `diagnostics`, `limits`) without writing. `--expected-revision`
  checks the SHA-256 hex of raw `project.json` bytes (matches `project doctor`
  `state.project_sha256` / patch `before.revision`); mismatch returns
  `invalid_state` with `error.context.kind="stale_revision"`, expected, and
  actual, writing nothing. Apply with `changed:true` saves atomically, verifies
  the saved bytes by readback, and notifies the watcher once; verification or
  notification failure rolls back exact original bytes via unique `create_new`
  temp file only while the file still matches written bytes (external edits
  preserved; rollback/notify errors reported, not discarded). Apply with
  `changed:false` (empty operations or semantically no-op updates) validates
  without rewriting or notifying; `applied:true` means apply mode
  (`dry_run:false`), `changed` means state changed. Project JSON reads are
  capped at 64 MiB. Result schema `ninocut.patch.result/v1`, idempotent for
  absolute values, deterministic (no timestamps/random). No three-way merge;
  no OS file lock (small race between final revision re-check and atomic
  rename; retry on `stale_revision`); validation is structural/static
  (font/plugin availability and render-time diagnostics are not resolved).
  Capability names `project.template.validate`, `project.template.show`, and
  `project.template.apply` are implemented as
  `project template validate [--project FILE]`, `project template show [--project FILE]`,
  and `project template apply --values FILE [--dry-run] [--project FILE]` and are
  available with `--session-id <ID> --json`. They read the project-local
  `.ninocut/template.json` (schema `ninocut.template/v1`, closed/bounded,
  max 256 KiB, `schemas/template.schema.json`); validate/show are read-only,
  apply validates a session-contained values JSON object (max 256 KiB) and
  applies only bound node properties atomically with dry-run/planned changes,
  visibility impact, and unanimated CPU text fit/overflow warning diagnostics.
  Slot types are `text|color|image|video|number|boolean`; colors accept CSS
  hex (`#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`) or scene color JSON
  `{r,g,b,a}`; image/video slots must reference existing
  `project.assets` entries with matching image/video extensions; optional
  slots use their `default` when omitted and omitted slots without defaults
  leave the current value unchanged; required slots must be supplied and cannot
  declare defaults. Supported targets include `visible`, `opacity`,
  `position`/`rotation`/`scale` plus component paths,
  `fill`/`stroke_color`/`stroke_width`, `size` plus components,
  `corner_radius`, `adjustment`, `asset`, `looped`/`volume`/`speed`,
  text `content`/`font_family`/`font_size`/`font_weight`/`font_style`/
  `text_color`/`line_height`/`letter_spacing`/`max_width`/`box_size`.
  `locked` entries lock whole node ids or per-node canonical properties;
  locks are enforced by `project template apply`, `project patch apply`, and
  direct `node` create/update/delete/duplicate/reparent/reorder/import with
  typed `invalid_state` `template_locked` errors (invalid/unsafe templates fail
  closed with `template_invalid`). Context includes a bounded `template`
  summary and diagnostics; doctor reports template issues without modifying the
  manifest. Honest limits: templates are project-local manifests over existing
  editable nodes, not a composition language; no marketplace, placeholders,
  loops, conditionals, expressions, or auto-resizing; text overflow is a
  warning, not rejection; other low-level commands (node effect/mask/
  plugin-effect, animation, precomp, timeline, asset, project update, doctor
  --apply-safe) are not intercepted and may bypass locks. See
  `docs/editor-cli.md`.
- `project template vary --axis SLOT [--axis SLOT ...] [--count N] [--seed S]
  [--out-dir DIR] [--max-variants N] [--dry-run] [--project FILE]` —
  `project.template.vary` (session-required, capability `mutating: true` with
  `mutating_flags: ["out-dir"]`) deterministically generates slot-axis
  variations and validates each in memory using the template apply rules
  without modifying the master project/template or notifying the watcher.
  Repeatable `--axis` slot names preserve CLI order; duplicate,
  unknown, non-variable, locked, or fewer-than-2-choice axes fail typed
  `invalid_argument` (`context.axis`; kinds `template_variation_axis_*`).
  Choices are declared `enum`/`one_of` values in order, else `[true,false]` for
  boolean slots. Limits: 8 axes, 64 choices/axis, 1024 total combinations,
  `--max-variants` 1..=256 (default 256), `--count` default
  `min(total,max_variants)`; count/bounds errors are `invalid_argument` with
  `context.kind="template_variation_limit"` and `limit`. Seed default 0 uses
  splitmix64 (additive `0x9e3779b97f4a7c15`, multipliers
  `0xbf58476d1ce4e5b9`/`0x94d049bb133111eb`) to Fisher-Yates shuffle stable
  lexicographic Cartesian-product indices (last axis fastest); first `count` are
  taken, deterministic/no duplicates. Report (`schema
  ninocut.project.template/v1`) has `valid`, `all_valid`, `dry_run`, `out_dir`,
  `manifest_path`, `written`, `seed`, `axes`, `total_combinations`,
  `max_variants`, `count`, `selection`, `summary {count,total_combinations,valid,
  invalid}`, `variants`, `source`, `template_revision`, `limits`; each variant
  has zero-based `index`, `id` (`variant-0001`), apply-compatible `values`,
  `valid` (invalid variants kept with `valid:false`), `errors`, `changed`,
  `changes`, `changed_nodes`, `resolved_values`, `unset_slots`, `visibility`,
  `text_layout`, `warnings`, `warnings_truncated`, `diagnostics`,
  `revision`/`scene_hash`/`nodes`, and `after`. With `--out-dir` (session-
  contained; symlink/escape/non-dir/project-or-template collisions rejected
  even for dry-run; preflight never creates dirs) non-dry-run writes
  deterministic `variant-0001.json` values files plus `variants.json` manifest
  (`schema: "ninocut.template.variations/v1"`, template/project hashes/source,
  axes, seed/selection, summary, variants, limits; no timestamps) via
  create_new temp + rename + readback, leaving unrelated files untouched.
  `--dry-run` writes nothing. Honest v1 limits: generation/validation/manifest
  only; no automatic batch render/preview/filtering or applying to master. See
  `docs/editor-cli.md`.
- Legacy helpers remain available: `project add-node` (primitive nodes) and
  `project add-preset` (presets `fade-in`, `fade-out`, `slide-in`, `pop-in`
  with `--node`, `--start`, `--duration`, plus preset-specific flags).
  `project run-script` is a typed `not_implemented` stub because the embedded
  JavaScript runtime was removed.
- Assets: supported extensions `png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`,
  `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `emf`, `wmf`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `qoi`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`, `glb`, `gltf`, `mp4`, `mkv`, `webm`, `avi`, `mov`, `ogv`, `ivf`, `h264`, `hevc`, `ts`, `flv`, `wav`, `mp3`, `flac`,
  `aiff`, `aif`, `aifc`, `caf`, `ac3`, `ec3`, `wv`, `ogg`, `oga`, `opus`, `m4a`. `.ts` MPEG-TS is a scene/timeline video asset (`video_mpegts`, 188-byte packets, H.264/HEVC), `.flv` FLV is a scene/timeline video asset (`video_flv`, H.264 + AAC-LC/HE-AAC v1), `.mkv` Matroska is a scene/timeline video asset (`video_mkv`, H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC); `.wv` assets report kind `audio_wavpack` and decode raw WavPack lossless v1 via pure-Rust `wavicle` 0.1.0 (block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, 256 MiB coded/64M PCM/1M blocks, no encoder); `.m4a` assets report kind `audio_m4a` and decode HE-AAC v1, FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, or Opus-in-MP4/M4A; `.mp4` keeps kind `video_mp4` (audio-only FLAC/ALAC/Opus-in-MP4 also decodes as timeline audio); `.heic`/`.heif` report `image_heic`/`image_heif`, `.cur` reports `image_cur`, `.xbm` reports `image_xbm`, `.xpm` reports `image_xpm`, `.pcx` reports `image_pcx`, `.xwd` reports `image_xwd`, `.dpx` reports `image_dpx`, `.emf` reports `image_emf`, `.wmf` reports `image_wmf`, `.ras`/`.sun` report `image_sunraster`, `.sgi`/`.rgb`/`.bw`/`.rgba` report `image_sgi`, `.qoi` reports `image_qoi`, `.jxl` reports `image_jxl`, `.jp2`/`.j2k`/`.j2c`/`.jph` report `image_jpeg2000`, `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` report `image_netpbm`, `.psd` reports `image_psd`. PNG/JPEG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/TIFF/OpenEXR/HDR/PIC/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/JPEG 2000/Netpbm/PSD and single-frame GIF/WebP are still images; multi-frame GIF/WebP
  store all frames/delays/loop metadata and are selected deterministically at
  image-node playhead time or timeline clip `source_time`
  (`source_in + (timeline_time - clip.start) * speed`); finite loops hold the
  last frame after their cycles end; animation frames/timing are in the asset
  cache hash. MP3/FLAC, raw AC-3/E-AC-3 and raw WavPack (kinds `audio_ac3`/`audio_eac3`/`audio_wavpack`, decode-only v1), M4A (HE-AAC/FLAC/ALAC/Opus), and Ogg Opus/Vorbis/FLAC are audio assets for timeline
  mixing, `timeline audio`, and `audio analyze`. Other extensions
  fail `invalid_argument` on import/relink and report
  `unsupported_asset_extension` in `project validate`. `asset import SOURCE --id ID [--filename NAME] [--overwrite]`
  (SOURCE inside session folder; copies into `<project>/assets/` atomically;
  identical bytes reused, different bytes need `--overwrite`), `asset list`,
  `asset info ID`, `asset remove ID [--delete-file] [--force]` (refuses
  referenced assets without `--force`), `asset relink ID --path
  assets/file.ext`.
- HTML frame export: `project export-html --output frame.html [--frame N]
  [--fps RATE] [--backend auto|cpu|gpu] --session-id <ID> --json` exports the
  complete evaluated frame as standalone inert HTML with per-node parity
  metadata (adjustment layers use shared raster-fallback scope tiles with
  `adjustment`/`adjustment_scope` features and no unsupported warning;
  root-level non-normal scopes bake the scene backdrop with a transparent root
  background; active scene motion blur emits
  `motion_blur_html_export_unsupported` warning and `motion_blur: unsupported`
  parity); details are in the `html-scenes` skill.

## 6. Validation, inspection, and contact sheets

### `project validate` and `--stats`

```pwsh
ninocut project validate --stats --session-id <ID> --json
```

`project validate` returns `{valid, errors, warnings, diagnostics}`.
Diagnostics carry `severity`, `code`, `message`, and optional entity fields
(`node`, `asset`, `path`, `track`, `clip`). `project validate` reports unused
assets as warnings even without `--stats`; fix every `severity: "error"` before
rendering. `project doctor --json` gives deterministic triage with
`suggested_action` and bounded lists; `--apply-safe` is limited to canonical
JSON formatting and safe relative asset-path normalization (never deletes
unused assets or changes content/behavior).

`--stats` adds structure/animation/asset/visibility statistics: node count,
root count, depth, animation counts (clips, channels, keyframes, modifiers),
asset counts (missing, unused), inactive/effective visibility
counts, and per-frame active node counts when a timeline exists, plus the
diagnostics errors/warnings.

### `node show` / `node bounds` with animation

`node show ID [--frame N] [--fps RATE]` returns the static/effective node plus
sampled animation values at that frame. `node bounds ID [--frame N] [--fps
RATE]` returns measured/animated local/world/visible bounds, `anchor_mode`,
visibility, and opacity. Use these instead of guessing text auto-size bounds,
pivot positions, or animated transforms.

### `inspect`: frame/timeline metadata, `--values`, contact sheets

```pwsh
# metadata + sampled animation values at one frame
ninocut inspect --frame 30 --values --backend cpu --session-id <ID> --json

# compare to a reference PNG
ninocut inspect --frame 0 --reference reference.png --backend cpu --session-id <ID> --json

# storyboard contact sheet + JSON manifest (no custom sheet scripts)
ninocut inspect --timeline 0:90 --sheet .\storyboard --step 10 --columns 4 --cell-width 320 --cell-height 180 --backend cpu --session-id <ID> --json

# evidence pack for vision analysis
ninocut inspect --frame 30 --evidence .\evidence --backend cpu --session-id <ID> --json
```

- Frame/timeline `inspect` reports dimensions, alpha stats, mean luma,
  perceptual hash, and render warnings; timeline reports metadata per frame in
  the range.
- `--frame N --values` adds sampled animation values per node/channel at that
  frame (same evaluation as rendering).
- `--timeline START:END --sheet DIR [--step N] [--columns N] [--cell-width PX]
  [--cell-height PX]` writes a contact-sheet PNG plus JSON manifest (storyboard)
  using `ninocut-verify`. Read the manifest for frame/cell mapping instead of
  writing custom image-grid scripts.
- `--reference PATH` adds global/windowed SSIM, RGB PSNR, perceptual hashes
  with Hamming distance, and per-pixel difference stats. `--output PATH` writes
  the same JSON report; `--evidence DIR` writes `evidence.json`, `frame.png`,
  up to 64 issue crops, optional `difference.png`, metrics, and relative links.
- `--frame N --feedback` (requires `--frame`, conflicts with `--timeline`) adds
  report `feedback` (`schema: ninocut.inspect.feedback/v1`, schema
  `schemas/feedback.schema.json`): preview reference (`--evidence DIR` ->
  `DIR/frame.png`, otherwise bounded inline PNG thumbnail <=96x54 px / 24 KiB),
  per-node `objects` with evaluated world/visible/clipped bounds, visibility,
  effective visibility, opacity/effective_opacity, offscreen/clipped flags and
  measured text metrics; `issues` (`code`, `severity`, `node`, `nodes`, `frame`,
  `bounds`, `message`, `suggested_actions`, `details`, `evidence_crop`) for
  `overlap`, `text_overflow`, `offscreen`, `clipped_offscreen`,
  `out_of_safe_area`, `invisible_or_zero_alpha`, `zero_size`, `missing_content`,
  `missing_asset`; `overlaps` deterministic pairs with intersection rect and
  priority; `summary`, `limits`, `heuristics`. `suggested_actions` tokens:
  `reduce_font_size`, `increase_container_width`, `increase_container_height`,
  `reduce_letter_spacing`, `adjust_position`, `resize_node`,
  `move_inside_safe_area`, `adjust_opacity`, `set_visible_true`,
  `set_visible_false`, `set_positive_size`, `add_content`, `relink_asset`,
  `replace_asset`.
- `--feedback` is deterministic, read-only (no project mutations), and bounded:
  max 256 objects, 256 issues, 64 overlaps, 64 evidence crops (8 px padding);
  repeated runs are byte-identical. `--evidence DIR` additionally writes
  feedback crops into `DIR/feedback` (manifest `DIR/feedback/evidence.json`)
  and links `evidence_crop.file`/`relative_path`/`artifact_path`; without
  `--evidence` it still reports deterministic crop geometry. Safe area = 5%
  frame-relative inset per side for visible text and logo-tagged nodes. Heuristic
  limits: geometric/text-metric checks only, no OCR/semantic understanding/LLM,
  single static frame (no temporal QA), overlaps may be intentional, containers/
  groups/precomps/ancestor pairs/track-matte pairs excluded from overlap pairs,
  bounds omit effect reach and mask boundaries, precomp internals are opaque.
- Compare like with like: same backend, dimensions, frame rate, and assets.
  Use `--backend cpu` for reference parity claims.
- `animation evaluate NODE [--clip ID] [--path PATH] [--frame N|--time TIME]
  [--fps RATE] [--project FILE]` samples one node's animation at timeline
  frame/time (or one clip with clip-local evaluation) without rendering; use it
  for exact values, then `inspect --frame --values` for all nodes.
- `codec probe <file>` adds `info` media metadata (container, dimensions,
  frame rate/count, duration, audio sample rate/channels/sample frames,
  `has_video`/`has_audio`, Ogg `stream_count`, PNG `image_bits_per_channel`/
  `image_color_type`, DDS `video_bits_per_pixel`/`video_pixel_format`/
  `image_compression`, KTX2 `image_vk_format`/`image_type_size`/
  `image_mip_levels`/`video_pixel_format`/`image_compression`
  (raw/bc1/bc3/bc4/bc5/bc6h/bc7/etc2/etc2a), QOI/JPEG XL/JPEG 2000/Netpbm/PSD/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster/SGI RGB
  `image_channels` plus QOI `image_colorspace`, JPEG XL `image_bits_per_channel`/`image_color_type` (rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha)/`image_colorspace` (rgb/gray/xyb/unknown/cmyk) and `frame_count: 1` for stills (omitted when animated), JPEG 2000 `image_bits_per_channel` (SIZ precision), `image_color_type` (grayscale/grayscale_alpha/rgb/rgba/indexed/yuv/yuva), `image_colorspace` (rgb/gray/ycbcr/unspecified), and `frame_count: 1`, Netpbm/PSD `image_color_type`
  (XBM bits 1 + `blackandwhite_alpha`, XPM bits 8 + `rgba`, PICT bits
  pixelSize/component or 1 + rgb/rgba/indexed/grayscale + channels 1/3/4 +
  compression raw/packbits, PCX bits 1/2/4/8 +
  indexed/rgb/rgba + `image_compression` raw/rle, Sun Raster bits 1/8 +
  blackandwhite/grayscale/indexed/rgb/rgba + `image_compression` raw/rle +
  `video_bits_per_pixel`, SGI RGB bits 8 + grayscale/grayscale_alpha/rgb/rgba +
  channels 1/2/3/4 + `image_compression` raw/rle + `video_bits_per_pixel`
  8/16/24/32),
  and PSD `image_color_mode`/`image_compression`, optional codec labels; Opus-in-MP4/M4A
  reports `audio_codec: opus`, rate 48000, no bits per sample and pre-skip-trimmed
  sample frames/duration) alongside
  `format`; `codec capabilities --json` lists formats, limits, render outputs,
  and `hardware_acceleration`; `codec hardware --json` reports the honest
  probe result (available:false in CI with backends/extension point).

### Checkpoints

`checkpoint create [--label NAME]`, `checkpoint list`, `checkpoint restore ID`,
`checkpoint compare A B` — all require `--session-id`. Checkpoints are
hash-verified scene snapshots; restore rewrites the project scene only after
the snapshot hash validates. They are the only history persistence format.

## 7. Errors, pitfalls, and recipes

### Errors and exit codes

| Exit | Error code | Meaning |
| --- | --- | --- |
| 0 | — | success (`ok: true`); also `--help`/`--version` |
| 2 | `invalid_argument` | malformed/out-of-range flags or values, bad JSON/IDs/easing, clap usage errors (JSON mode still emits one `invalid_argument` envelope with command `cli`), codec decode/encode/limit errors, render codec `unsupported` |
| 10 | `not_implemented` | intentional stubs (`project run-script`, removed `plugin marketplace-publish`) and codec-command `CodecError::unsupported` (unknown Ogg codec, unsupported profiles/rates/channels/limits) |
| 20 | `not_found` | missing node/clip/track/mask/asset/project/capability; unknown or inactive session ID |
| 30 | `invalid_state` | missing `--session-id`, path outside session folder, duplicate IDs, conflicting session/state/edits |
| 40 | `io` | filesystem read/write failure (including codec `io`) |
| 50 | `internal` | internal error, including render encode failures |

Codec nuance: codec CLI commands (`codec jpeg|ogg|convert|...`) map
`CodecError::Unsupported` to `not_implemented` (exit 10) and `io` to `io`
(exit 40); render-time codec `unsupported` maps to `invalid_argument` (2), and
render codec encode failure to `internal` (50). In JSON mode stdout is exactly
one envelope; diagnostics also appear in `error`/`warnings`. Never ignore
warnings: `--strict-warnings` turns any render warning into a non-zero typed
failure and removes incomplete output.

### Common pitfalls and fixes

- **Missing session** → start a session in an existing folder and pass
  `--session-id <ID>`; only the global commands listed in §2 skip it
  (including `font list`, `text measure`, `font import`, `font remove`,
  `codec capabilities`, `codec hardware`, `audio instruments`). A missing flag is
  `invalid_state` (30); an unknown/inactive ID is `not_found` (20); paths
  outside the session folder are `invalid_state` (30).
- **Path outside session folder** → keep projects, assets, markup/commands
  files, and outputs inside the session folder.
- **Official effect plugins missing (glow, deep glow, drop shadow, ...)** →
  they are not bundled with NinoCut. Run
  `ninocut plugin install-official --dry-run --json` to inspect counts/download
  size, then `ninocut plugin install-official --json` (or the installer prompt /
  `install --official-plugins`), or install one plugin with
  `plugin marketplace-install NinoCut-MainFX --plugin ID`. v3 plugin skills
  appear via `--get-skills --dir PATH --json` only for enabled plugins with
  copied `SKILL.md` files (output unchanged at `written:9`, `skills:8` when
  none). Use `--effect-preset`, typed/animated `--effect-params`, and
  `--effect-input NAME=PATH` for v3 effects; v3 custom output uses
  `output { format/width/height/offset_x/offset_y; }` with manifest
  `output.dimensions="custom"` (single-frame stills encode at output dims;
  multi-frame require uniform final dims; split applies effect in parent;
  summary `width`/`height` final dims; dry-run planned/source dims); legacy v2
  stays float-only.
- **Anchored box is offset** → you are in legacy double-anchor mode; use
  `--anchor-mode pivot` and set `--position` to the pivot location.
- **Text clipped / wrong bounds** → omitted `box_size` and `auto` measure text;
  fixed `--box-size W,H` clips and may emit `text_truncated`. Use `--box-size
  auto` or `--clear-box`; check `missing_font`/`missing_glyph` warnings and
  pin `NINOCUT_FONTS` for deterministic output.
- **Gradient and solid conflict** → setting a gradient alone auto-clears the
  solid paint; explicitly passing both solid and gradient flags is an error.
  Use `--clear-fill`/`--clear-fill-gradient` or `--clear-stroke`/`--clear-stroke-gradient`
  when swapping deliberately.
- **Gradient stop/color animation unsupported?** → native gradient stops and
  colors do animate, but only through generic ADR 0013 channels
  (`generic.color:gradient.stop.<i>.color`,
  `generic.scalar:gradient.stop.<i>.position`, `generic.scalar:gradient.angle`,
  plus `stroke.gradient.*`), not typed paths. Stop count/kind/radial
  center/shape stay static; positions clamp 0..1. For palette crossfades stack
  gradient layers and animate `opacity`.
- **Motion blur/shutter, shape warp, or path morphing requested** → native
  temporal motion blur/shutter v1 exists as opt-in full-frame subframe
  accumulation (`motion_blur` scene field or `--motion-blur`,
  `--shutter-angle`, `--motion-blur-samples` on render start/capture/inspect;
  per-node `motion_blur: false` holds node animation at center). It is not
  isolated per-layer pixel motion blur and has no motion vectors or
  timeline/video subframe resampling; use manual ghost/trail layers for
  per-layer-only smear. No shape/text warp or path-command morphing exists;
  use stepped path swaps with opacity/scale transitions, or installed
  distortion plugins (`node plugin-effect add`; FX issues belong to the
  dedicated `theMikudev/NinoCut-MainFX` repository).
- **Plugin effect fails with fuel exhausted** → the default host budget is
  `min(max_fuel, 200,000,000 + region_width * region_height * 1024)` (default
  `max_fuel` 2,000,000,000); node attachments use the padded scratch region
  (content bounds + `--padding` at that frame, so animated scale matters).
  Inspect bounded per-call estimates in `render start --dry-run --json`
  (`plugin_fuel`), and override with v3 `effect.fuel_limit` or
  `--effect-fuel-limit U64` (10000..=16000000000; CLI > manifest > default).
  Failure is a render-time `invalid_argument` (exit 2) naming
  node/plugin/index with host code `plugin.fuel_exhausted`. Reduce
  padding/scale/kernel cost or use built-in `node effect add --type blur`;
  MainFX plugin fuel/efficiency issues go to `theMikudev/NinoCut-MainFX`.
- **Path fill rule alias rejected** → use `non_zero`/`even_odd` in JSON (aliases
  `nonzero`/`non-zero` and `evenodd`/`even-odd` accepted); output canonicalizes.
  Author path points in 0..W/H for predictable bounds/pivot; each path
  auto-fits its own raw bbox (legacy anchor 0,0 position 0,0 keeps raw
  coordinates; pivot maps raw p to p - min - anchor*size + position, so set
  position = min + anchor*size to preserve shared coordinates). Cubic bounds
  are tight curve bounds; control points do not expand them.

- **Keyframe out of range** → keyframes are clip-relative and must be `<= clip
  duration`; run `animation clip update NODE CLIP --duration-frames N` to extend
  the clip or move the keyframe with `animation keyframe update`.
- **Easing applies to wrong segment** → easing is stored on the starting
  keyframe of each segment. Set it on the keyframe before the segment; the last
  keyframe's easing is unused.
- **Transform animation resets fields** → `transform` JSON omitted fields take
  identity defaults (position 0, rotation 0, scale 1, anchor 0); include all
  fields you want.
- **Modifier add fails** → each channel supports max one modifier; remove the
  old one first. `count` includes the initial traversal; omit count for
  whole-clip repetition. Before the first keyframe the first value holds.
- **Everything looks washed out** → linear-light compositing: see §5 table.
  Use explicit dark hex colors or lower alpha; 0.2 white is ~50% sRGB gray.
- **Unexpected output file / warnings** → use `--strict-warnings`; note
  `--split` works for all formats (2–32, >=N frames, no `--clip`; any
  `--effect-plugin` is applied once in the parent after merge, so custom v3
  output dimensions work; honors preview/draft scaling); single-frame
  PNG/JPEG/WebP fail typed frame-count error with N>=2. GIF rejects explicit
  audio and mastering/normalize flags; PNG/JPEG/WebP/GIF reject audio/mastering
  flags. v3 custom-output plugins require manifest `output.dimensions="custom"`
  and DSL `output { format/width/height/offset_x/offset_y; }`; single-frame
  stills encode at plugin output dims; multi-frame final frames must share
  identical dims (varying sizes fail typed `invalid_state`); real summary
  `width`/`height` report final dims, dry-run planned/source dims. Run
  `render start --dry-run` to validate format/effect plugin/audio/mastering/
  encoding/fonts without writing files.
- **Unsupported format/flag combo** → extension chooses render format; never
  assume a silent fallback. Use `.mp4`/`.webm` for audio/mastering work,
  `.gif` for silent animated output, `.webp` for a single lossless still,
  `.png`/`.jpg`/`.jpeg` for one silent still frame. Read `docs/codecs.md`
  and the typed error.
- **Bulk import rejected** → `node import` accepts complete Node JSON (array
  or `{"nodes":[...]}`); existing IDs need `--replace`; `animation clip
  import` needs full AnimationClip JSON; `set-keyframes` expects tagged
  Keyframe JSON with strictly increasing rational times and preserves channel
  modifiers. Validate via `project validate --stats` after import.
- **Codec conversion fails or looks wrong** → check `codec capabilities`,
  `codec probe` (`info` metadata), `codec hardware`, and `docs/codecs.md`
  limits. GIF is quantized with 1-bit alpha; WebP supports lossless/lossy and
  animated output, decode returns all frames via `codec frames` (still `codec
  webp` PNG output uses first frame); JPEG decodes CMYK/YCCK/L12/L16; Ogg
  supports Opus 1-8ch at 48 kHz and Vorbis mono/stereo encode + 1-8ch decode;
  HE-AAC is v1 (AAC-LC core + SBR, mono/stereo) in ADTS/M4A/MP4; HE-AAC
  v2/PS encode/decode is unsupported (probe reports `heaac_v2` from the ASC
  without implementing PS decode); `codec convert` rejects inapplicable flags and
  unsupported pairs with no partial output; MP3 supports CBR and VBR with
  gapless LAME trimming; raw AC-3/E-AC-3 are decode-only v1 (bsid 8..=10/11..=16, mono through 5.1, E-AC-3 primary substream 0 only, AHT/enhanced coupling/stream type 3 unsupported, no CRC/dialnorm/pre-noise/encoder; `.ac3`/`.ec3` target rejected); raw WavPack `.wv` is decode-only lossless v1 via pure-Rust `wavicle` 0.1.0 (block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/trailing typed decode; `.wv` target rejected typed, no encoder); FLAC supports extended 8/16/24/32-bit 1-8ch 8-192 kHz;
  ALAC supports 16/24-bit mono/stereo 8-192 kHz via `codec alac` and WAV <-> ALAC-in-MP4/M4A.
  Opus-in-MP4/M4A supports 48 kHz PCM16 1-8 channels (mapping family 0/1) via
  `codec convert --codec opus` with pre-skip/trimmed final sample and bounded decode;
  no video+Opus MP4 mux.
  VP8/AV1/HEVC/ProRes/DNx/MXF/APV/Theora encode PNG sequences; decode via `codec frames`.
  Raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) is decode-only v1 (no encoder);
  Supported asset extensions are
  png/gif/webp/jpg/jpeg/bmp/dds/ktx2/tga/ico/cur/xbm/xpm/pcx/dpx/cin/emf/wmf/xwd/ras/sun/sgi/rgb/bw/rgba/tif/tiff/exr/hdr/pic/icns/glb/gltf/mp4/webm/m2v/mpv/m1v/avi/wav/mp3/flac/ac3/ec3/wv/ogg/opus/m4a.
- **Audio missing or clipped** → check `timeline audio` (speed ≠ 1 is skipped
  with `timeline_audio_speed`; muted/solo filtering; linear pan/fades; mix
  clamps ±1). `--normalize-audio --target-lufs -14` is linear gain + -1 dBFS
  ceiling; add `--mastering` (MP4/WebM with audio) for dynamic multiband +
  limiter mastering, or use `audio master`. Keep headroom for ~0.15 dB AAC
  peak rise. `audio_clipping` counts normalized samples with abs >= 1.0
  (PCM16 source -32768; +32767 is 0.99997) or timeline pre-clamp samples;
  `--audio WAV` without processing reports source clipping already in the WAV.
  Pre-check with `audio analyze`/`timeline audio`; summary `audio.analysis`
  is final, `audio.analysis_before` is pre-normalize/mastering when present;
  `--strict-warnings` fails on it like any warning.
- **Slow render / limiter** → auto limiter can throttle threads/frames and lower
  cache under pressure; `session start --no-limit` disables it; adjust
  `--limit-ram`/`--min-ram`/`--sample-seconds`; use `--split` with sufficient
  RAM/CPU.
- **Sheet script unnecessary** → `inspect --timeline ... --sheet DIR` produces
  the contact sheet and manifest.
- **External `project.json` edit** → run `project validate --stats` and render
  again; the in-memory frame cache is content-hash keyed (see §8), there is no
  persistent cache to clear.

### Recipes

**A. Centered title with fallback fonts and auto box**

```pwsh
ninocut node create --kind text --id title --content "Hello" --font-family "Orbitron Black, Barlow Condensed Bold, Noto Sans" --font-size 84 --text-color "#ffffff" --max-width 900 --text-align center --position 540,260 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut node bounds title --session-id <ID> --json
ninocut node create --kind text --id clipped --content "Long paragraph..." --font-size 32 --box-size 400,80 --position 100,100 --session-id <ID> --json
```

First title auto-sizes to measured lines (honoring `max_width`); second is a
deliberate fixed box and should emit `text_truncated` if lines do not fit.

**B. Star/path with even-odd fill and gradient**

```pwsh
ninocut node create --kind path --id star --position 540,540 --anchor 0.5,0.5 --anchor-mode pivot `
  --commands '[{"cmd":"move_to","to":{"x":100,"y":0}},{"cmd":"line_to","to":{"x":123.5,"y":67.6}},{"cmd":"line_to","to":{"x":195.1,"y":69.1}},{"cmd":"line_to","to":{"x":138,"y":112.4}},{"cmd":"line_to","to":{"x":158.8,"y":180.9}},{"cmd":"line_to","to":{"x":100,"y":140}},{"cmd":"line_to","to":{"x":41.2,"y":180.9}},{"cmd":"line_to","to":{"x":62,"y":112.4}},{"cmd":"line_to","to":{"x":4.9,"y":69.1}},{"cmd":"line_to","to":{"x":76.5,"y":67.6}},{"cmd":"close"}]' `
  --closed true --fill-rule even_odd --fill-gradient-kind linear --fill-gradient-angle 90 --fill-gradient-stop "#ffcc00@0" --fill-gradient-stop "#ff3366@1" --session-id <ID> --json
```

**C. Staggered cards with loop modifier**

```pwsh
ninocut node create --kind group --id cards --session-id <ID> --json
ninocut animation clip add card1 --id float --duration-frames 30 --session-id <ID> --json
ninocut animation channel add card1 float --path transform.position --frame 0 --value 0,0,0 --easing ease-in-out --session-id <ID> --json
ninocut animation keyframe add card1 float --path transform.position --frame 15 --value 0,-12,0 --easing ease-in-out --session-id <ID> --json
ninocut animation keyframe add card1 float --path transform.position --frame 30 --value 0,0,0 --session-id <ID> --json
ninocut animation modifier add card1 float --path transform.position --type loop --session-id <ID> --json
ninocut animation clip update card1 float --duration-frames 90 --session-id <ID> --json
ninocut animation clip duplicate card1 float --new-id float-card2 --offset-frames 6 --session-id <ID> --json
ninocut animation clip stagger card1 float --nodes card3,card4 --offset-frames 6 --id-prefix float --session-id <ID> --json
ninocut animation channel shift card1 float --path transform.position --frames 2 --session-id <ID> --json
```

**D. Mix audio, check loudness/clipping, and render strictly**

```pwsh
ninocut audio synth --output .\hit.wav --preset impact --duration 0.8 --amplitude 0.9 --session-id <ID> --json
ninocut asset import .\hit.wav --id hit --session-id <ID> --json
ninocut timeline track add --id audio.fx --kind audio --gain 0.9 --pan 0.1 --session-id <ID> --json
ninocut timeline clip add audio.fx --id hit-clip --kind audio --asset hit --start 0.5 --duration 0.8 --fade-out 0.15 --session-id <ID> --json
ninocut timeline audio --session-id <ID> --json
ninocut render start --output final.mp4 --frames 0:150 --fps 30 --quality final --encoding-preset web --video-quality 70 --normalize-audio --target-lufs -14 --strict-warnings --backend cpu --session-id <ID> --json
```

**E. Contact sheet, sampled values, evidence, checkpoint**

```pwsh
ninocut inspect --frame 30 --values --backend cpu --session-id <ID> --json
ninocut inspect --timeline 0:150 --sheet .\storyboard --step 15 --columns 5 --cell-width 320 --cell-height 180 --backend cpu --session-id <ID> --json
ninocut inspect --frame 30 --evidence .\evidence --backend cpu --session-id <ID> --json
ninocut checkpoint create --label before-grade --session-id <ID> --json
```

## 8. Performance, fonts, cache, and resource limiter

### Performance: verified behavior vs guidance

The CPU backend renders offscreen effects (blur, shadow, glow, color adjust)
on **bounded regions** derived from content bounds plus effect reach, with
byte-identical output. The 2D GPU backend now supports gradients, paths,
masks, effects, non-normal blends, clips, groups, opacity, and node plugin
effects (bounded scratch-region readback/upload, no fallback warning) over
RGBA16F intermediates **without** `gpu_cpu_fallback`; fallback is explicit
only for genuinely unsupported adapter limits/data textures/>64 masks/target
limits or GPU validation errors. GPU output is fixed-adapter/driver deterministic but
may differ from CPU by ~6-8 8-bit code values. Partial dirty-region rendering
supports effects/masks/clips/groups without unconditional full-frame fallback:
CPU region render is byte-identical inside the dirty rect (which expands by
effect reach). The 2D GPU region path renders the requested rectangle into
region-sized canvas/intermediate/final/readback resources (every shader pass
sizes fragment work from its output texture while evaluating absolute target
coords via the region offset); bounded effect scratch stays content-bounds plus
kernel reach, and only nested effect groups whose scratch cannot be bounded
from content alone still allocate full-target scratch and composite the
requested region. GPU region output is exact and avoids full-frame work except
that nested scratch case. Failures/fallbacks report `partial_render_fallback`.
3D GPU reports real occlusion-query-derived `triangles_rasterized`,
deterministic shared-classifier `triangles_clipped`, and deterministic
`triangles_culled` (clip/projection + occlusion queries, CPU parity);
`fragments_written` remains explicitly unavailable (0). CI exercises Windows
WARP and Linux Mesa lavapipe software Vulkan with `NINOCUT_REQUIRE_GPU=1` and
required GPU smoke tests.

| Situation | Basis | Guidance |
| --- | --- | --- |
| Small layer blur/glow/shadow/color adjust | Verified in code/tests: bounded CPU effect region + byte-identical parity tests | Cost scales with content bounds + reach, not the whole frame; still one pass per effect layer. |
| GPU with gradients/masks/text/effects/blends | Verified renderer behavior: full 2D support including node plugin effects via bounded scratch readback/upload without `gpu_cpu_fallback` (`backend` stays `gpu`) | Fixed adapter/driver deterministic within ~6-8 code values of CPU; use `--backend cpu` for byte-reference claims. |
| Per-node WASM plugin effects | Verified host call on bounded node scratch region with padding on both CPU and GPU; GPU reads back/uploads only the scratch region and region render matches full GPU crop exactly | Shared byte-identical host frame conversion; chains match CPU within ~6-8 code values; state cached per node/effect across sequential frames (`--split` fresh per chunk); keyframed params compile per frame. Fuel is `min(max_fuel, 200,000,000 + region_width * region_height * 1024)` per invocation (default `max_fuel` 2,000,000,000; override via v3 `effect.fuel_limit` or `--effect-fuel-limit`, CLI > manifest > default) with region = content bounds + padding at that frame. `render start --dry-run --json` reports `plugin_fuel.node_effects` static estimates (null/`unknown` for animated scenes, precomp-scoped nodes, or non-visible bounds), and exhaustion fails render as `invalid_argument` (exit 2, host `plugin.fuel_exhausted`). Reduce padding/scale/kernel cost or use built-in blur; MainFX fuel/efficiency issues go to `theMikudev/NinoCut-MainFX`. |
| Partial dirty-region re-render | Verified CPU region parity; 2D GPU region-sized resources/readback with bounded effect scratch | CPU/GPU byte-identical inside dirty rect when it covers effect reach; GPU avoids full-frame work except nested full-target effect scratch. |
| Many small glow layers (e.g. 28) | Guidance (no timing benchmark claimed here) | Replace decorative glows with radial-gradient ellipses + `--blend-mode add`; reserve real glow for hero elements; merge layers where possible; parallelize with `--split` only with enough RAM/CPU. |
| Full-frame large blur/glow | Guidance | Reach is target-sized; lower resolution (`--quality preview/draft`, `--width/--height`), keep radius <= 128 px (larger clamps with warning), split work. |
| Long multi-core render | Guidance | `--split N` runs N worker processes over frame ranges and merges in order; each worker needs its own memory/cache; keep N within machine capacity. |
| Render slower than expected under pressure | Verified limiter behavior | The session auto limiter may cut worker threads, lower cache, and add per-frame throttle delays; inspect render summary limiter fields / `resources`, or start session with `--no-limit`. |

No timing numbers are invented here; measure on your machine and record real
evidence if needed.

### Fonts

- Default source: discovered system fonts plus bundled directories
  (executable `fonts/`, parent `app/<version>/fonts/`, cwd `assets/fonts/`)
  and embedded OFL Noto fallback, followed by the persistent user font
  directory (`NINOCUT_USER_FONTS`, default
  `<default_install_root()>/config/fonts`). Files are sorted per directory;
  identical font bytes load once (first occurrence wins). A missing user
  directory is ignored. `status.fonts.source` is `system+bundled`.
- `NINOCUT_FONTS=<dir>` (non-empty): overrides the source, loading only that
  directory plus embedded fallback (user fonts excluded). Invalid explicit
  directories (missing, empty/no faces, load failure) fail render/inspect
  typed `invalid_argument` (exit 2); `status --json` still succeeds with
  `fonts.source: "NINOCUT_FONTS"`, `ninocut_fonts`, and non-null `fonts.error`. Full `fonts`
  fields: `source`, `faces`, `face_count`, `families`, `family_count`,
  `family_names`, `ninocut_fonts`, `user_fonts`, `user_fonts_count`,
  `user_font_faces`, `user_font_family_count`, `user_font_families`,
  `sources`, optional `error`. `--help` documents `NINOCUT_FONTS` and
  `NINOCUT_USER_FONTS`.
- `font list [--contains TEXT]` (global, non-mutating) loads the same source
  and returns `source`, `face_count`, `family_count`, sorted `families`
  (case-insensitive substring filtered when `--contains` is set), applied
  `contains`, `ninocut_fonts`, `user_fonts`, `user_fonts_count`,
  `user_font_faces`, `user_font_family_count`, `user_font_families`, and
  `sources` (includes the user directory when loaded). Invalid explicit
  `NINOCUT_FONTS` or invalid user fonts fail typed `invalid_argument`.
- `font import <FILE> [--name NAME] [--replace]` and `font remove <NAME>`
  (global, mutating; `font.import`, `font.remove`) manage files in the user
  font directory (`NINOCUT_USER_FONTS` or default). Import accepts only
  regular `.ttf`/`.otf`/`.ttc`/`.otc` files (case-insensitive) up to 64 MiB
  that parse to faces/families; symlinks, directories, unsupported extensions
  (`.woff`/`.woff2`), unsafe/traversal names fail `invalid_argument`; an
  existing destination fails `invalid_state` unless `--replace` is passed.
  Payload: `source`, `destination`, `filename`, `replaced`, `faces`,
  `families`, `family_count`, `bytes`, `user_fonts`. Remove accepts a safe
  basename with extension or unambiguous stem and returns `filename`,
  `removed: true`, `path` (`not_found` when missing).
- `text measure` (global, non-mutating) returns measured layout/line boxes,
  effective box (auto/fixed + measured dimensions), `local_bounds` for the
  selected legacy/pivot anchor mode, clipped line count, and
  `missing_font`/`missing_glyph`/`text_truncated` warnings without
  rasterizing.
- Deterministic rendering requires identical font bytes on the same machine or
  a pinned `NINOCUT_FONTS` directory. System font sets differ per machine.
- Comma-separated family fallback lists and weight-suffix aliases
  (`"Orbitron Black"` -> Orbitron 900, `"Barlow Condensed Bold"` -> Barlow
  Condensed 700 when exact family absent) are supported.

### Frame cache (accurate to implementation)

- Each in-memory `SceneRenderer` owns a bounded LRU frame cache, default
  **256 MiB** of RGBA8 payload; override with `NINOCUT_FRAME_CACHE_BYTES` before
  the renderer is constructed (`0` disables caching; missing/invalid values use
  the default). There is no persistent disk frame cache.
- Cache key components: scene content hash, asset map content hash, frame
  index, rational frame-rate numerator/denominator, output width×height,
  effective backend, forced HTML interaction states, and timeline overlays
  (id, opacity bits, content hash prefix).
- Cache hits replay the stored frame with its warnings and effective backend.
  Partial/dirty renders are not inserted into the frame cache; a dirty fallback
  to a full render may populate it.
- After editing `project.json` externally, run `project validate --stats` and
  render again; the content hash changes once the new scene is loaded. Do not
  rely on a running process having observed external edits.

### Resource limiter

- Sessions use an adaptive limiter by default: it samples RAM/CPU, reports
  effective RAM/thread limit and throttle percentage, can lower the frame-cache
  budget under memory pressure, and throttles frame pacing (up to 2 seconds
  added per frame). It changes speed, not rendered pixels or frame timing.
- `session start --no-limit` disables limits; `--limit-ram SIZE` sets a fixed
  ceiling; `--min-ram SIZE` sets the auto-mode floor; `--sample-seconds N` sets
  sampling cadence. Render responses include a `limiter` report; `resources`
  reports the global budget/split plan (`--probe`, `--frames START:END`).
- Split workers each render their own frame ranges and keep their own caches;
  size `--split N` to available CPU and RAM to avoid memory pressure throttling.

## Capability path index

Run `capabilities --json [COMMAND]` for authoritative metadata (flags,
defaults, possible values, `requires_session`, `mutating`). Dotted names below
are capability paths; the CLI invocation is the same words separated by
spaces (for example `project.validate` is `ninocut project validate`).

- Lifecycle/daemon: `version`, `status`, `capabilities`, `get-skills`,
  `install`, `uninstall`, `update`, `start`, `stop`, `logs`, `resources`,
  `events` (global non-mutating observer; optional `--session-id` scope).
- Agent workflows (M37 P0, ADR 0043): `workflow.validate` (read-only,
  session-independent), `workflow.run`, `workflow.status` (read-only;
  list when `RUN_ID` omitted), `workflow.resume`; see "Agent workflows".
- Sessions: `session.start`, `session.list`, `session.show`, `session.update`,
  `session.stop`.
- Project: `project.create`, `project.open`, `project.close`, `project.info`,
  `project.collect`, `project.context`, `project.doctor`, `project.qa`, `project.memory.show`, `project.memory.set`, `project.update`, `project.validate`, `project.save`, `project.patch.apply`, `project.add-node`,
  `project.add-preset`, `project.import-otio`, `project.materialize-html`,
  `project.state`, `project.export-html`, `project.run-script` (stub).
- Precomps: `precomp.create`, `precomp.update`, `precomp.remove`,
  `precomp.list`, `precomp.show` (definitions with `--definition`/
  `--definition-file`); instances via `node.create --kind precomp --precomp ID`
  with `--time-offset`, `--time-scale`, `--time-remap`/`--clear-time-remap`.
- Nodes: `node.create`, `node.list`, `node.show`, `node.bounds`, `node.tree`,
  `node.update`, `node.delete`, `node.duplicate`, `node.reparent`,
  `node.reorder`, `node.import`, `node.query`; masks `node.mask.add`,
  `node.mask.update`, `node.mask.remove`, `node.mask.list`; effects
  `node.effect.add`, `node.effect.update`, `node.effect.remove`,
  `node.effect.list`; plugin effects `node.plugin-effect.add`,
  `node.plugin-effect.update`, `node.plugin-effect.remove`,
  `node.plugin-effect.list`.
- Assets: `asset.list`, `asset.import`, `asset.remove`, `asset.relink`,
  `asset.info`.
- Animation: `animation.clip.add`, `animation.clip.remove`,
  `animation.clip.list`, `animation.clip.show`, `animation.clip.update`,
  `animation.clip.duplicate`, `animation.clip.stagger`, `animation.clip.import`,
  `animation.evaluate`, `animation.channel.add`, `animation.channel.remove`,
  `animation.channel.list`, `animation.channel.shift`,
  `animation.channel.set-keyframes`, `animation.keyframe.add`,
  `animation.keyframe.update`, `animation.keyframe.remove`,
  `animation.keyframe.list`; `animation.modifier.list`,
  `animation.modifier.add`, `animation.modifier.remove`.
- Timeline: `timeline.info`, `timeline.create`, `timeline.set-duration`,
  `timeline.set-in-out`, `timeline.audio`, `timeline.track.add`,
  `timeline.track.update`, `timeline.track.remove`, `timeline.track.list`,
  `timeline.clip.add`, `timeline.clip.update`, `timeline.clip.remove`,
  `timeline.clip.list`, `timeline.transition.set`,
  `timeline.transition.clear`, `timeline.marker.add`,
  `timeline.marker.update`, `timeline.marker.remove`, `timeline.marker.list`.
- Audio: `audio.synth`, `audio.analyze`, `audio.compose`, `audio.master`,
  `audio.effect`, `audio.react` (session-required, mutating);
  `audio.instruments` (global, no session, non-mutating).
- Render/inspect: `render.start`, `render.stop`, `render.status`, `capture`,
  `inspect`.
- Checkpoints: `checkpoint.create`, `checkpoint.list`, `checkpoint.restore`,
  `checkpoint.compare`.
- Fonts/text: `font.list` and `text.measure` (global, non-mutating);
  `font.import` and `font.remove` (global, mutating user font management;
  `font import` / `font remove`).
- Codec (M24-M26): `codec.capabilities` and `codec.hardware` (global, no
  session, non-mutating), `codec.jpeg`, `codec.ogg`, `codec.convert`,
  `codec.gif`, `codec.webp`, `codec.mp3`, `codec.flac`, `codec.alac`, `codec.vp8`,
  `codec.av1`, `codec.hevc`, `codec.prores`, `codec.dnx`, `codec.mxf`, `codec.apv`, `codec.theora`, `codec.heaac`,
  `codec.probe` (non-mutating), `codec.frames`, `codec.h264`, `codec.webm`,
  `codec.mkv`, `codec.mp4`, `codec.avi`, `codec.apng` (all except `codec.capabilities`/
  `codec.hardware` are session-required; `codec.capabilities`, `codec.hardware`,
  and `codec.probe` are non-mutating; every other codec command is mutating
  and writes outputs atomically).
- Existing AI helpers: global config/model commands `ai.providers`,
  `ai.models.list`, `ai.models.presets`, `ai.models.install-preset`,
  `ai.models.install`, `ai.models.resolve`; session-required output commands
  `ai.tts`, `ai.stt`.
- Plugins: `plugin.list`, `plugin.search`, `plugin.install`, `plugin.remove`,
  `plugin.enable`, `plugin.disable`, `plugin.marketplace-refresh`,
  `plugin.marketplace-info`, `plugin.marketplace-versions`,
  `plugin.marketplace-install`, `plugin.marketplace-update`,
  `plugin.install-official` (alias `official-install`; explicit network batch
  official suite install/update with `--version`, `--cache`, `--dry-run`), and
  `get-skills` plugin-skill delivery (see the `plugin-usage` skill).


## Precompositions (M34)

Precomps are reusable scene subgraphs stored in `scene.precomps` (stable id,
width/height/background, own `nodes`/`roots`/`animations`). Discover flags
with `capabilities --json precomp.create` and `capabilities --json node.create`.

```pwsh
ninocut precomp create --id badge --width 16 --height 16 --background "#00000000" --definition-file .\work\badge.json --session-id <ID> --json
ninocut precomp update --id badge --name "Badge 2" --definition-file .\work\badge-v2.json --session-id <ID> --json
ninocut precomp list --session-id <ID> --json
ninocut precomp show --id badge --session-id <ID> --json
ninocut node create --kind precomp --id hero --precomp badge --position 4,4 --time-scale 1/2 --time-offset 0 --time-remap '[{"at":"0/1","value":"0/1"},{"at":"1/1","value":"2/1"}]' --session-id <ID> --json
ninocut node update hero --time-offset 1/2 --clear-time-remap --session-id <ID> --json
ninocut node show hero --frame 1 --fps 1 --session-id <ID> --json
ninocut precomp remove --id badge --session-id <ID> --json
```

- Definition content JSON is `{ "nodes": {...}, "roots": [...], "animations": {...} }` (same node/clip shapes as scene; `precomp show` output under `precomp` is accepted since extra dimension keys are ignored). Definition-local node ids are separate from outer scene ids.
- Instances are ordinary scene nodes (`kind: "precomp"`) with transform, anchor, visible, opacity, blend, effects, masks, and plugin effects. Exact rational time maps `local = remap((parent - time_offset) * time_scale)`; time_scale is rational (`1/2`, `0/1` freezes); remap keys are strictly increasing `at` with rational `value` (clamped outside, linear exact interpolation between, max 1024). Nested definitions are allowed to depth 32; cycles/missing references fail validation.
- Rendering composites definition background + children into one isolated group clipped to the definition canvas, then applies instance opacity/blend/effects/masks/plugin effects. Inner display layer/plugin ids are scoped `instance:child[:...]` (stable hash suffix if >128 bytes). Dirty bounds cover the transformed definition canvas + outer children + effect/plugin reach; scene content hash/cache keys include definitions.
- HTML: static `project export-html` emits an empty `data-unsupported="precomp"` marker; HTML frame export emits a per-node NinoCut raster tile (`HtmlParity::RasterFallback`) with precomp metadata. Rotated isolation clipping is axis-aligned approximate and warns `clip_approximated`. Removing a referenced precomp fails `invalid_state`; delete/repoint instances first. Definition node animations are edited through `--definition`/`--definition-file` content replacement (no per-definition node animation CLI yet).

## Agent workflows (M37 P0, ADR 0043)

`ninocut workflow validate <FILE> [--json]` is read-only and needs no session;
`workflow run <FILE> [--run-id ID] [--project FILE] [--json]`,
`workflow status [<RUN_ID>] [--project FILE] [--json]` (list when omitted),
and `workflow resume <RUN_ID> [--project FILE] [--json]` require an active
session/project. Human output works without `--json`; JSON mode emits one
strict envelope. Checkpoints live at
`<project folder>/.ninocut/workflows/<run_id>.json`
(`ninocut.workflow.checkpoint/v1`, `schemas/workflow-checkpoint.schema.json`);
the strict closed definition is `ninocut.workflow/v1`
(`schemas/workflow.schema.json`): schema/id/name/description? and ordered steps
with unique id, explicit argv `command`, optional `depends_on`,
`retry.max_attempts` 1..=5, `capture_output`. Unknown fields/duplicate ids/
cycles/unknown commands fail `invalid_argument` with step context before
running. Limits: workflow <=256 KiB, 1..=64 steps, argv 1..=32 tokens /
1024 bytes each / 4096 total, 64 deps, name 128, description 512, captured
envelope <=4096 bytes, child stdout <=1 MiB/stderr <=64 KiB stored,
checkpoint <=2 MiB; run workflow file must be inside session folder. Default
run id is `<workflow.id>-<first 12 hex raw SHA-256>`; existing run id fails
`invalid_state` (use resume). Run ids are 1..=64 chars `[A-Za-z0-9._-]`
starting alphanumeric, no `..`.

Execution spawns the current `ninocut` executable directly (no shell/PATH
lookup) in the session folder with injected `--session-id`, `--json`, and
resolved project context (`--project`, positional for `render start`). v1
allowlist: `project.validate|context|info|doctor|patch.apply`,
`node.list|show|bounds|tree|query|create|update|delete|duplicate|reparent|reorder`,
`render.start`, `capture`, `inspect`, `audio.synth|analyze|compose|master`.
Raw argv must not contain reserved `--json`/`--session-id`/`--project`/
skills/help/version flags or `--`. Order is deterministic Kahn topological
order choosing the lowest definition index among ready steps. Failed attempts
retry immediately up to `max_attempts` (no sleeps/backoff/wall-clock); first
final failure stops with `status: "failed"` (run/resume return a success
envelope carrying the failed checkpoint; later steps stay `pending`). Each
attempt transition is atomic (create-new temp + fsync + rename + readback)
and records attempts/errors/exit/output summary/truncation; checkpoint has
`workflow_schema`, raw `workflow_hash`, `workflow_path`, `project`, `status`,
`resume_count`, steps, limits (no timestamps/randomness).

Resume rejects succeeded runs, reloads the workflow from the checkpoint's
relative path, rejects changed raw bytes (`invalid_state`,
`context.kind=workflow_changed`) before writing, validates checkpoint steps
against the definition, increments `resume_count`, resets non-succeeded steps
(failed/pending/interrupted running) to pending/attempts 0, preserves
succeeded steps verbatim (never re-executed), and continues. Limits: only
allowlisted NinoCut commands (no external/shell/install/update/uninstall/
plugin/font/session/daemon/network steps or arbitrary DSL); stop-on-failure,
no conditionals/loops/data piping/inputs; no timeout (hung child blocks); no
OS lock for concurrent same-run_id use; no cross-machine sync/watching/
migration. See `docs/editor-cli.md` "Agent workflows".
