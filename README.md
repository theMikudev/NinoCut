<h1 align="center">
  <img src="assets/logo.svg" width="56" height="48" align="top" alt="NinoCut icon">
  NinoCut
</h1>

<p align="center">
  <img src="assets/banner.png" alt="NinoCut banner" width="100%">
</p>

<p align="center">
  <a href="https://github.com/theMikudev/NinoCut/releases"><img src="https://img.shields.io/github/v/release/theMikudev/NinoCut?style=flat-square&label=latest%20release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green?style=flat-square" alt="License"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.85%2B-000?style=flat-square&logo=rust&logoColor=white" alt="Rust"></a>
  <a href="#installation"><img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-blue?style=flat-square" alt="Platforms"></a>
  <a href="https://github.com/theMikudev/NinoCut/stargazers"><img src="https://img.shields.io/github/stars/theMikudev/NinoCut?style=flat-square" alt="Stars"></a>
  <a href="https://github.com/theMikudev/NinoCut/forks"><img src="https://img.shields.io/github/forks/theMikudev/NinoCut?style=flat-square" alt="Forks"></a>
</p>

<p align="center"><strong>Headless, deterministic, AI-native video editor in Rust — JSON CLI, GPU renderer, native codecs, sandboxed WASM plugins, and agent skills.</strong></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#installation">Install</a> ·
  <a href="docs/editor-cli.md">CLI docs</a> ·
  <a href="docs/codecs.md">Codecs</a> ·
  <a href="docs/plugin-development.md">Plugins</a> ·
  <a href="ROADMAP.md">Roadmap</a>
</p>

> **Built for AI agents, not for clicks.** There is no GUI and no interactive timeline. Every capability is a deterministic JSON CLI command backed by a native Rust engine — fast, small, reproducible, and easy for agents to drive.

## At a glance

| | |
| --- | --- |
| **Engine** | 100% Rust · headless · deterministic · offline-first · Windows + Linux |
| **Interface** | JSON CLI with stable envelopes, `capabilities --json`, dry-run plans, and zero-trial agent skills |
| **Media** | Native pure-Rust codecs, bounded decode limits, typed errors, no FFmpeg or system codec runtime |
| **Rendering** | CPU reference + optional headless `wgpu` GPU renderer for 2D and 3D |
| **Extensibility** | Effect-only sandboxed WebAssembly plugins (image + audio), SDK builder, marketplace, official suite installer |
| **Scale** | 47 MiB peak RSS across 180,695 frames in the 2-hour soak; ~340 instances fit in After Effects' minimum 16 GB |

## How it fits together

<p align="center">
  <img src="assets/architecture.svg" alt="NinoCut architecture: AI agent to JSON CLI to session governor to scene graph, audio, and sandboxed plugins through renderers and native codecs to verified files" width="100%">
</p>

## Why NinoCut?

- **Rust all the way down.** Engine, renderer, CLI, codecs, plugins, installer, and updater are one native codebase.
- **Agent-first by design.** Stable envelopes, capability discovery, bulk authoring, precision inspection without rendering, dry-run validation, and bundled skills — fewer round trips, fewer tokens.
- **Deterministic & offline-first.** Fixed timesteps, integer frames, rational time, seeded randomness, explicit sRGB output, and explicit network commands only.
- **Tiny footprint.** Point-release binaries and a self-contained plugin SDK `Build.exe`; no FFmpeg, Python, Node.js, or GUI toolkit.

## Features

| Capability | Highlights |
| --- | --- |
| **Rendering** | Headless `wgpu` GPU with 2D parity (gradients, paths, masks, track mattes, blends, groups, adjustment layers, precompositions, rounded images, italic text, HTML/CSS parse effects, `RGBA16F` intermediates), bounded GPU node-plugin effects without full CPU fallback, region-sized GPU dirty rendering, CPU reference, `--split N`, `--dry-run`, and deterministic output to `.png` (8/16-bit), `.jpg/.jpeg`, `.mp4` (H.264/HEVC/AV1 + AAC-LC/HE-AAC v1/PCM/FLAC-in-MP4), `.webm` (VP9/AV1 + Opus), `.mkv` (Matroska H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC), `.mov` (ProRes 422 HQ + optional PCM16 audio), `.ogv` (Theora), `.ivf` (VP8/AV1), `.hevc`, animated GIF, and WebP. |
| **Scene & animation** | Stable IDs, masks, adjustment layers, reusable precompositions, sibling track mattes (alpha/luma/inverted), gradients, vector paths, text boxes + user font import, HTML/CSS → scene graph export, keyframes/easing, clip fades/tracks/transitions, generic `vec2`/`vec3`/`vec4` channels, keyframed node plugin params (`plugin_effect.<i>.<param>` scalar/bool/color/vec2/vec3/vec4), deterministic 48 kHz stereo mixing, and `animation evaluate` without rendering. |
| **3D** | glTF/GLB import, PBR textures, skins, animations, cameras, lights, CPU rasterizer, and optional `wgpu` 3D renderer with GPU parity. Deterministic counters: real `triangles_rasterized`, shared CPU/GPU `triangles_clipped`, GPU-parity `triangles_culled`; `fragments_written` stays honestly 0. |
| **Native codecs** | Pure-Rust PNG/APNG + 16-bit/HDR PNG, GIF, WebP, JPEG (CMYK/YCCK/L12/L16), BMP/TGA/ICO/CUR, XBM/XPM/PCX, PICT (.pict/.pct), Sun Raster (.ras/.sun), SGI RGB (.sgi/.rgb/.bw/.rgba), XWD (.xwd), DPX (.dpx), Cineon (.cin), EMF/WMF raster metafiles (.emf/.wmf), QOI, Netpbm (PPM/PGM/PBM/PAM), PSD (v1 composite RGB/Grayscale/CMYK, Raw/RLE), DDS (incl. BC4), KTX2 (incl. BC1/BC3/BC4/BC5/BC6H/BC7/ETC2), TIFF, OpenEXR HDR (`HdrFrame`), Radiance HDR/ICNS, AVIF and HEIF/HEIC still images, JPEG XL decode-only still images, JPEG 2000 (`oxideav-jpeg2000` 0.0.22; JP2/J2K/JPH decode, deterministic lossless JP2/J2K encode, `.jph` decode-only), MJPEG AVI/MP4, H.264 MP4 + raw Annex-B, HEVC Annex-B/MP4 (`hvc1`/`hvcC`), AV1 MP4/WebM, Matroska/MKV (H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC), FLV (H.264 + AAC-LC/HE-AAC v1), MPEG-TS (H.264/HEVC + AAC), VP9/Opus WebM, VP8/AV1 IVF, ProRes MOV (optional PCM16 audio), DNxHD/DNxHR MOV (optional PCM16 audio), MXF (VC-3 DNxHD/DNxHR + optional PCM16 audio), raw APV (RFC 9924 `.apv` 4:2:2/4:4:4/4:4:4:4/4:0:0 10/12-bit profiles via `codec apv`), raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v` decode-only v1 via `filmcraft-mpeg2v`), Ogg Theora, WAV/RF64 + float/extensible, AIFF/AIFC, CAF, MP3 CBR/VBR, raw AC-3/E-AC-3 decode-only v1, raw WavPack decode-only v1, FLAC 8/16/24/32-bit, Ogg FLAC/Opus/Vorbis, FLAC-in-MP4/M4A, ALAC 16/24-bit, ALAC-in-MP4/M4A, Opus-in-MP4/M4A, and HE-AAC v1 ADTS/M4A/MP4. Optional Windows Media Foundation hardware-only H.264/HEVC decode/encode with safe byte-identical software fallback. |
| **Plugins & SDK** | Effect-only sandboxed WASM host: `ninocut.plugin/v3` / ABI v2 images (typed + animated params, presets, extra inputs, previous/next frames, `rgba8`/`rgba32f`, custom output dimensions/bounds, persistent state, bundled skills) and `ninocut.audio-effect/v1` audio effects; per-node plugin effects with keyframed params; self-contained SDK `Build.exe`; GitHub-topic marketplace + official suite installer. |
| **Audio & music** | `audio compose` sequencer/arranger with 13 instruments, `audio master` multiband compressor + 4x true-peak limiter + target LUFS, `audio effect` WASM processing, render `--mastering`, and optional verified TTS/STT local or HTTP providers. |
| **Sessions & governor** | Folder-owned sessions with strict IDs and snapshots, per-session watcher autosave, adaptive resource limiter (auto/fixed/`--no-limit`), cache eviction, throttling, and multi-GPU split planning. |
| **Agent skills** | Exactly eight bundled skills (`editor-cli`, `video-creation`, `rendering`, `html-scenes`, `motion-graphics`, `3d-scenes`, `visual-inspection`, `plugin-usage`) plus plugin-shipped `SKILL.md` delivery via `--get-skills`. |
| **Portable Linux** | Ubuntu 22.04 builds with maximum `GLIBC_2.35` baseline, `.deb` (`libc6 (>= 2.35)`), and Debian 13 runtime smoke tests. |

> [!IMPORTANT]
> **Official effect plugins are not bundled.** Install the official [NinoCut-MainFX](https://github.com/theMikudev/NinoCut-MainFX) suite explicitly with `ninocut plugin install-official --json` (preview with `--dry-run`, or install one plugin with `plugin marketplace-install NinoCut-MainFX --plugin <ID>`). The installer also offers this once interactively.

> [!NOTE]
> **Built-in node effects are HTML/CSS parse effects.** `blur`, `shadow`, `color_adjust`, and `glow` remain internal renderer primitives parsed from HTML/CSS (`"source": "html_parse"`). They are separate from plugin effects. See [docs/editor-cli.md](docs/editor-cli.md).

<details>
<summary><strong>Current honest limits</strong> (click to expand)</summary>

- Hardware codecs: Linux has no compiled backend; Windows wires hardware-only H.264 and HEVC Media Foundation MFTs with safe software fallback. AV1/VP9/audio hardware codecs are not wired; real hardware MFT execution is not exercised on hosted CI (probe honestly reports `available:false` there).
- Node plugin parameter animation: scalar/bool/color/vec2/vec3/vec4 are animatable; complex params (`curve`/`gradient`/`lut`/`matrix`/`path`) and enum option-name keyframes stay static. Split workers start fresh plugin state per chunk.
- AVIF still images are 8-bit 4:2:0 with optional I400 alpha; animated `avis`, 10-bit/HDR, grid/derived items and ICC profiles are unsupported. JPEG XL (`.jxl`) is decode-only v1 via pure-Rust `jxl-oxide` 0.12.6 (`default-features = false`, no rayon/threads/CMS/C/FFI): raw codestream and box containers decode keyframe 0 (animated inputs use the first displayed frame only) to straight-alpha RGBA8 with orientation applied, sRGB color request, grayscale expansion, and associated-alpha un-premultiplication; CMYK, CMS/ICC-required conversions, unsupported color encodings, and limits (16,384 side/64 Mi pixels/256 MiB input/output/512 MiB working) are typed unsupported, malformed/truncated input typed decode; there is no encoder, `.jxl` is not a `codec convert` target or render output, and probe reports `jxl` with header bits, color type/channels/colorspace and `frame_count: 1` for stills. JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`) is decode + deterministic lossless encode v1 via pure-Rust `oxideav-jpeg2000` 0.0.22 (`default-features = false`): raw Annex A codestreams (`ff 4f ff 51`) and JP2/JPH boxes decode frame 0 of the single codestream to straight-alpha RGBA8 (reversible 5-3 and irreversible 9-7; 1-16-bit scaling, gray/RGB/YCbCr/RGBA/palette, JP2 straight or un-premultiplied alpha) with strict trailing-byte and `ihdr`/`SIZ` checks; signed/mixed-precision/>16-bit/unsupported layouts/coding tools and limits (16,384 side/64 Mi pixels/256 MiB input/output/512 MiB working set) are typed unsupported, malformed/truncated typed decode; encode is deterministic lossless via `EncodeOptions::default()` (reversible 5-3, MCT auto, 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP) to JP2 (`.jp2`) or raw J2K (`.j2k`/`.j2c`); `.jph` is decode-only and rejected as an encode target (HTJ2K encode unsupported), and JPEG 2000 is not a render output. HEIF/HEIC still images are 8-bit 4:2:0 Main HEVC opaque-only (encode rejects non-opaque alpha; decode rejects alpha auxiliary items); sequences/`moov`/`avis`, grid/derived items, 10-bit/HDR/multilayer and ICC profiles are unsupported. AV1 WebM/MP4 is 8-bit 4:2:0 Main profile opaque only (no 10/12-bit, 4:2:2/4:4:4, monochrome, HDR, alpha, multi-track, subtitles, encryption, edit lists or fragmented MP4); FLAC-in-MP4, ALAC-in-MP4, and Opus-in-MP4/M4A are audio-only muxes with no edit lists/cover-art/multi-track/fragmented MP4 semantics; ALAC is mono/stereo 16/24-bit 8000..=192000 Hz with a deterministic first-order Rice/verbatim encoder and standard ALAC frame decoder; Opus-in-MP4/M4A uses 48 kHz PCM16 1-8 channels (mapping family 0 mono/stereo, family 1 multichannel), `Opus` + version-0 `dOps`, 20 ms packets, pre-skip 120 with a trimmed final `stts` sample, and bounded Opus decode with pre-skip/trailing trim (no video+Opus MP4 mux). 16-bit PNG is display-referred sRGB-encoded (embedded profiles ignored, highlight clip/no tone-map), 16-bit APNG unsupported. DDS/KTX2 decode top-level mip only: DDS supports uncompressed masks plus DXT1/BC1, DXT3/BC2, DXT5/BC3, ATI1/BC4U/BC4_UNORM, ATI2/BC5U/BC5_UNORM, BC6H_UF16/SF16 and BC7_UNORM/SRGB (odd-dimension crop, signed BC4/BC5 unsupported); KTX2 supports uncompressed 8-bit formats plus BC1_RGB/BC1_RGBA/BC3/BC4/BC5/BC6H/BC7/ETC2 UNORM/SRGB (ETC2_R8G8B8 and ETC2_R8G8B8A8 UNORM/SRGB with ETC1/ETC2 T/H/planar and EAC alpha) with spec DFD validation and partial-block crop. Signed BC4/BC5, ETC2 punchthrough (149/150), EAC_R11/R11G11 (153..=156), ASTC, BasisLZ/Zstandard/ZLIB supercompression, mip chains beyond level 0, cubemaps/arrays/3D, premultiplied alpha and block-compressed encoding remain unsupported. Matroska supports H.264 Baseline/HEVC Main/AV1/VP9 8-bit 4:2:0 + AAC-LC/HE-AAC v1/Opus 48k mono-stereo/FLAC PCM16 wrapper (no lacing/subtitles/encryption/multi-track/SeekHead/Cues/Tags); FLV supports H.264 Baseline + AAC-LC/HE-AAC v1 only and is not a render output; PSD supports flattened v1 8/16-bit RGB/Gray/CMYK composite Raw/RLE (no PSB/layers/edit); QOI/Netpbm are 8-bit still images with documented PAM/PPM/alpha policies; CUR shares the ICO parser with bounded hotspots (parsed/validated, ignored for rendering), XBM is strict ASCII 1-bit (1 = opaque black, 0 = transparent; encode thresholds alpha 128 and discards RGB), and XPM is a strict XPM3 subset (#RGB/#RRGGBB/#RRGGBBAA/None/background, 1-4 char symbols, <=65,536 palette colors, lossless #rrggbb/#rrggbbaa encode) with named colors/XPMEXT unsupported; PCX decodes versions 0/2/3/4/5 with raw or strict per-plane-row byte-run RLE in 16-color indexed (1/2/4-bit, bpp*planes<=4), 256-color VGA-palette indexed, 8-bit 3-plane RGB, and 8-bit 4-plane straight RGBA layouts (8-bit 2-plane and low-bitplane >4 index bits unsupported, no multi-image) and encodes deterministic PCX v5 24-bit RGB RLE dropping alpha; PICT decodes 512-byte-padded, 4-byte `PICT`-prefixed, and trimmed big-endian v1/v2 picture records with validated frame/stanza/HeaderOp, word-aligned v2 or byte-aligned v1 opcodes (NOP, Clip, Version, HeaderOp, Short/LongComment, EndOfPicture, BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn), 1-bit BitMap, indexed 1/2/4/8-bit PixMaps, and 16/24/32-bit DirectBits packTypes 0/1/2/3/4 to white-canvas straight-alpha RGBA8 with srcRect cropping, dstRect scaling, and clip/region masks (malformed input typed decode, unsupported QuickTime/JPEG, text/font, vector, and pattern opcodes typed unsupported) and encodes deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha (encode width <= 4095); Sun Raster decodes big-endian 32-byte headers for types 0/1 raw BGR, 2 continuous byte-run RLE (0x80 0x00 literal escape, count+1 runs crossing rows), and 3 raw RGB, depths 1/8/24/32 with equal-RGB colormaps or grayscale/black-and-white defaults, 16-bit padded rows, and a leading ignored pad byte with opaque alpha for 32-bit (TIFF/IFF/experimental/unknown types, raw/unknown colormaps, truecolor colormaps, and other depths typed unsupported, no multi-image), and encodes deterministic RT_STANDARD (type 1) 24-bit BGR raw dropping alpha. SGI RGB decodes strict 512-byte big-endian headers (magic 474, storage 0/1, bpc 1 only with bpc=2 16-bit typed unsupported, dimension 1/2/3 validated against zsize 1..=4, colormap 0 only, pixmin/pixmax/dummy/imagename ignored) bounded to 16,384 side, 64 Mi pixels, and 256 MiB input/output/planar data: bottom-to-top no-padding planar rows decode 1..=4 channels to opaque grayscale, grayscale+straight alpha (dimension 3 zsize 2), opaque RGB, or straight RGBA; verbatim requires exact bytes; RLE validates STARTTAB/LENGTHTAB absolute offsets/ranges and strict per-row packets (0x00 terminator, high-bit literals 1..=127, low-bit runs 1..=127, 0x80 rejected, exact width, no truncation/overrun/trailing) while accepting arbitrary/shared/non-monotonic row tables per spec; encode writes deterministic verbatim 24-bit RGB dropping alpha (encode targets .sgi/.rgb; .bw/.rgba assets decode-only); 16-bit, colormap modes, and grayscale/alpha/RLE encoding are unsupported. XWD decodes always-big-endian version 7 XWDFileHeaders and 12-byte XWDColor tables; byte_order at byte offset 28 only selects pixel data word/bit order (LSBFirst 0 or MSBFirst 1; other values are typed decode errors), header_size >= 100 within input with ignored window name, exact color table + data length, and bounds 16,384 side, 64 Mi pixels, 256 MiB input/output/image data; supports ZPixmap 1/8/16/24/32 TrueColor masks (contiguous nonzero non-overlapping within depth scaled to 8 bits; optional TrueColor XWDColor tables up to 65,536 entries validated flags 0x07/pad 0 and ignored), 1/8-bit PseudoColor/StaticColor indexed XWDColor tables (up to 256 entries, unique in-range pixels, flags 0x07, pad 0, high-byte RGB, bounded colormap_entries), grayscale StaticGray/GrayScale optional table or 1/8/16-bit ramp, XYBitmap 1-bit single plane, and XYPixmap 1-bit MSB-first planes depth 1..=32; XY formats use Xlib xoffset + bitmap_unit (8/16/32, <= bitmap_pad) + bitmap_bit_order + byte_order unit normalization, bytes_per_line >= XCreateImage rounded stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored), bitmap_unit/pad 8/16/32, xoffset <= window_width, bits_per_rgb 1..=16, strict no truncation/trailing; DirectColor/unsupported formats/bpp/visuals, indexed/grayscale tables over 256 entries, TrueColor tables over 65,536 entries, and >8-bit grayscale tables are typed unsupported; output is opaque RGBA8 alpha 255 (XWD has no alpha), and encode writes deterministic big-endian XWD v7 header with byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 (standard masks, bytes_per_line width*4, window name NinoCut, alpha dropped). DPX decodes big/little-endian SDPX/XPDS 768-byte file + 640-byte image headers (V1.0/V2.0, generic >=1408, header sums/image offset bounds, encryption key 0/0xFFFFFFFF, ignored metadata, single element, orientation 0) bounded to 16,384 side/64 Mi pixels/256 MiB input/output/image data with descriptors Luma 6/RGB 50/RGBA 51 straight alpha/ABGR 52, 8/16-bit raw packing 0, 10-bit packed or filled Method A/B, round-to-nearest 10/16->8 scaling, raw encoding 0 only, element offset 0/0xFFFFFFFF/equal and eol/eoa padding validated in the exact span; no Cineon/log transfer, multi-element, RLE, YCbCr, planar or animation; encode writes deterministic big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048 (generic 1664/industry 384/user 0, ditto 1, encryption 0xFFFFFFFF, zeroed headers, alpha dropped opaque, exact 8-bit roundtrip); engine asset `.dpx` (`image_dpx`). Cineon decodes strict big-endian 1024-byte headers (magic 0x802A5FD7, generic >=1024, generic+industry+user header bounds and image offset >= header end within input, metadata/channel descriptors/transfer hints/chromaticity/gamma ignored safely) bounded to 16,384 side/64 Mi pixels/256 Mi input/output/working as 10-bit single-still 3-channel RGB pixel-interleaved packing 5 (three big-endian samples per 32-bit word: R bits 31..22, G 21..12, B 11..2, bits 1..0 ignored; end-of-line/image padding validated in the exact span) with round-to-nearest (v*255+511)/1023 scaling to opaque RGBA8 and no log conversion; no alpha, multi-image/animation, other bit depths/channels, interleave/packing/sign/sense variants; deterministic big-endian V4.5 encode at offset 2048 drops alpha opaque and roundtrips 8-bit RGB exactly; engine asset `.cin` (`image_cineon`). EMF/WMF raster metafiles decode strict little-endian Windows metafile record streams (EMF: 88/100/108+ byte EMR_HEADER, signature 0x464D4520, version 0x10000, exact nBytes/nRecords, positive bounds/frame, aligned records, mandatory last EMR_EOF with no trailing bytes, canvas from rclBounds; WMF: optional validated 22-byte placeable header with XOR checksum, 18-byte standard header type 1/2 version 0x0300, exact 32-bit word length, MaxRecord, records >=3 words, mandatory last META_EOF 0x0000 with no trailing bytes, canvas from placeable bbox or positive destination extents) bounded to 16,384 side/64 Mi pixels/256 Mi input-output-working. Only raster records are composited onto opaque white RGBA8 alpha 255 (EMF BITBLT 76/STRETCHBLT 77/SETDIBITSTODEVICE 80/STRETCHDIBITS 81/ALPHABLEND 114 with AC_SRC_OVER AlphaFormat 0/1; WMF META_DIBBITBLT 0x40/META_DIBSTRETCHBLT 0x41/META_SETDIBTODEV 0x33/META_STRETCHDIB 0x43), SRCCOPY and DIB_RGB_COLORS only, identity transform, bounded DIB payloads (1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, packed DIB <=1 zero pad), nearest-neighbor scaling, mirroring and clipping; all other records/functions/ROPs/blend modes/transforms/without-bitmap blits/compressed DIBs and streams with no raster records are typed unsupported naming the record/function, not vector playback. Deterministic EMF encode writes 108-byte Extension2 header + one EMR_STRETCHDIBITS + 20-byte EMR_EOF; deterministic WMF encode writes 22-byte placeable (inch 1440) + 18-byte standard header + one META_STRETCHDIB (0x0F43) + 6-byte META_EOF; both use 40-byte BITMAPINFOHEADER + bottom-up 32-bit BI_RGB BGRA, drop alpha opaque and roundtrip 8-bit RGB exactly; engine assets `.emf`/`.wmf` (`image_emf`/`image_wmf`), not render outputs or animated. M34 precomps clip rotated instances with an axis-aligned approximation (`clip_approximated`), HTML/CSS export uses raster fallback tiles for precomp instances, text italic without a slanted face uses cosmic-text synthetic 14-degree skew, and expressions/motion blur/layer styles remain M34 follow-ups.
- Audio/codecs: Ogg Vorbis encode is mono/stereo only (decode 1-8ch); HE-AAC v2/PS is unsupported; HE-AAC v1 M4A/MP4 has no gapless edit-list trim; SBR 88.2/96 kHz depends on `oxideav-aac` band tables and may return typed `unsupported`. Raw AC-3 (`.ac3`, bsid 8..=10, 8-48 kHz) and E-AC-3 (`.ec3`, bsid 11..=16, 16-48 kHz) are decode-only v1 via pure-Rust `filmcraft-ac3` 0.9.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`): all layouts mono through 5.1 in WAV/SMPTE order without downmix, deterministic PCM16, bounded to 256 MiB coded/64,000,000 PCM samples/1,000,000 frames; E-AC-3 decodes only independent primary substream 0 (dependent substreams and further programs are validated and skipped, so 7.1 decodes as its 5.1 core), and adaptive hybrid transform/enhanced coupling/reserved stream type 3 are typed unsupported; no CRC check, dynamic-range/dialnorm compression, transient pre-noise processing, or encoder, so `.ac3`/`.ec3` are not `codec convert` targets (they decode to WAV/FLAC/AIFF/AIFC/CAF/MP3/Ogg/HE-AAC/M4A targets). Raw WavPack (`.wv`) is decode-only lossless v1 via pure-Rust `wavicle` 0.1.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`): block versions `0x402..=0x410`, mono/stereo, 16/24/32-bit integer PCM and 32-bit float decoded deterministically to PCM16 (16-bit exact, 24-bit `>>8`, 32-bit `>>16`, float rounded/clamped), with strict block/sub-block/contiguity/CRC/magnitude/declared-total validation and bounded to 256 MiB coded/64,000,000 PCM samples/1,000,000 blocks; hybrid/lossy streams, DSD, `.wvc`/shaping metadata, more than two channels, pre-4.0 versions, 8-bit integer, and non-32-bit float are typed unsupported, malformed/truncated/overrun/no-audio/trailing input is typed decode, and there is no encoder so `.wv` is not a `codec convert` target (it decodes to WAV/FLAC/AIFF/AIFC/CAF/MP3/Ogg/HE-AAC/M4A targets). HEVC is Main 8-bit 4:2:0; VP8/AV1/HEVC/Theora/ProRes 422 drop alpha; ProRes MOV has at most one ProRes video track plus one optional PCM16 little-endian audio track (`sowt` v0 up to 65535 Hz or `lpcm` v2 up to 192000 Hz, 1-8 channels, 8000..=192000 Hz, <=64M sample frames/256 MiB PCM; no AAC/ALAC/compressed or encrypted audio, no multi-audio/multi-video tracks, no edit lists; CLI render/audio analyze audio analysis is mono/stereo). DNxHD/DNxHR (VC-3 / SMPTE ST 2019-1) MOV via pure-Rust `filmcraft-dnx` 0.9.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`, default features disabled, deterministic single-threaded): `codec dnx` encodes `lb`/`sq`/`hq` (8-bit 4:2:2), `hqx` (10-bit 4:2:2), and `444` (10-bit 4:4:4 RGB) `AVdn` MOV with optional PCM16 `soun` audio using the same rate/channel/limit rules; 4:2:2 requires even width, 444 accepts any width, alpha is dropped opaque, rasters <=16384 px per side, <=100000 frames and <=1 GiB movie, CBR samples are validated for exact size, and no field-coded encode; decode accepts `AVdn`/`AVdh` and all DNxHD CIDs 1235..=1260 and DNxHR CIDs 1270..=1274 (8/10/12-bit 4:2:0/4:2:2/4:4:4, YCbCr/RGB, field-coded interlaced, straight alpha) through `codec dnx`, `codec probe` (`dnxhd`/`dnxhr`/`dnx`), `codec frames` (optional `--audio`), `codec convert` audio extraction, audio analysis, and engine `.mov` video assets, with BT.709/BT.2020 matrix conversion; render `.mov` remains ProRes. MXF (SMPTE ST 377-1) via pure-Rust `filmcraft-mxf` 0.9.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`, default features disabled, deterministic single-threaded): `codec mxf` encodes OP1a frame-wrapped VC-3 (DNxHD/DNxHR) picture with optional Broadcast Wave PCM16 audio (1-8 channels, 8000..=192000 Hz, <=64M sample frames/256 MiB PCM) and `--op-atom` single-essence clip-wrapped VC-3 picture (no audio), profiles `lb`/`sq`/`hq`/`hqx`/`444` with the same even-width/opaque/limit rules as DNx MOV, deterministic content-derived package IDs/timecode/metadata and zeroed modification timestamp; decode accepts OP1a frame-wrapped and OP-Atom clip-wrapped VC-3 picture (DNxHD CIDs 1235..=1260, DNxHR CIDs 1270..=1274) in presentation order to straight RGBA8 and PCM wave/AES3 (ST 331) sound to interleaved PCM16 (AudioBuffer conventions), reporting `dnxhd`/`dnxhr` and `pcm` via `codec probe`; unsupported picture/sound essence returns typed `unsupported`, malformed/truncated/cyclic/overlapping KLV/index/sample data returns typed `decode`; `.mxf` works with `codec frames` (optional `--audio`), `codec convert` audio extraction, audio analysis, and engine/timeline `.mxf` video assets (`video_mxf`), and is not a render output extension. Raw APV (Advanced Professional Video, RFC 9924) via pure-Rust `filmcraft-apv` 0.9.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`, default features disabled, deterministic single-threaded): `codec apv` encodes PNG sequences to raw `.apv` as 32-bit big-endian `au_size`-prefixed Access Units using `encode_raw_au`, with profiles `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10` (default `422-10`; aliases accepted) and optional fixed `--qp` (0..=63 for 10-bit, 0..=75 for 12-bit); 4:2:2 requires even width, 444/4444/400 accept any width, alpha is carried by 4444 profiles and ignored opaque by other profiles, `--fps` and audio flags are rejected typed, and output is deterministic BT.709 limited-range Y'CbCr with rasters <=16384 px per side, <=64M pixels/frame, <=100,000 frames, <=1 GiB file and <=8 GiB decoded RGBA; decode accepts `au_size`-prefixed Access Unit sequences or a single direct `aPv1` Access Unit, validates bounded PBUs/AUs/profile conformance with strict trailing-data rejection, and outputs single-threaded straight-alpha RGBA8 (BT.709/BT.2020 limited/full-range handling, limited-range 4:0:0 expansion), reporting container `apv`, `video_codec: apv`, `frame_rate: null` through `codec probe`; malformed/truncated/trailing returns typed `decode`, unsupported profiles/dimensions/limits return typed `unsupported`, `.apv` works with `codec frames` (no audio) and engine/timeline `.apv` video assets (`video_apv`), `codec convert`/`audio analyze` reject APV as video-only, and APV is not a render output extension. Raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) is decode-only v1 via pure-Rust `filmcraft-mpeg2v` 0.9.0 (`MIT OR Apache-2.0`, notice in `docs/third-party/`, default features disabled, deterministic single-threaded): detection is start-code based (not extension based), requiring a valid sequence header and using a following sequence extension to report container/format `mpeg2video` (`video_codec: mpeg2video`) versus `mpeg1video` (`video_codec: mpeg1video`), with width/height, reduced rational `frame_rate`, `frame_count`, `duration_ms`, `has_video: true`, and `has_audio: false`; `codec frames` writes deterministic PNGs in display order, supporting 4:2:0 and 4:2:2 chroma, progressive/interlaced frame and field pictures (opposite-parity field pairs woven into one frame), B-frame display order, `repeat_first_field` parsed without frame duplication, quantiser matrices, odd-dimension cropping, and limited-range integer BT.601/BT.709 conversion to opaque straight RGBA8 with nearest-neighbour chroma upsampling (MPEG-1 always BT.601; MPEG-2 `matrix_coefficients` 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at >=720 lines and BT.601 below); limits are 1 GiB input, 16,384 side, 64M pixels/frame, 100,000 frames, and 8 GiB decoded RGBA, with 4:4:4 chroma and limit violations typed `unsupported` and malformed/truncated/corrupt streams typed `decode`; `.m2v`/`.mpv`/`.m1v` work as video-only engine/timeline video assets (`video_mpeg2`/`video_mpeg1`) and native scene/reference decode, `codec convert`/`audio analyze`/`codec frames --audio` reject them as video-only, there is no MPEG encoder command, and raw MPEG video is not a render output extension.
- 3D GPU: `fragments_written` remains 0 because DX12/WARP exposes no pipeline-statistics queries and occlusion queries are boolean only.
- 2D GPU: unbounded nested effect groups still use full-target scratch.

</details>

## Real statistics

| Metric | Value |
| --- | --- |
| 2-hour soak peak RSS | **47.06 MiB** |
| Frames rendered in the soak | **180,695** · 0 errors · 0 determinism mismatches |
| Frame cache peak | **31.86 MiB** / 32 MiB budget |
| After Effects 2025 minimum RAM | **16 GB** (Adobe system requirements) |
| NinoCut instances fitting in that RAM | **≈ 340–348** |
| CI coverage | Windows + Linux (lavapipe GPU) + Ubuntu 22.04 GLIBC 2.35 portability |
| Bundled skills | **8** `SKILL.md` + `skills/README.md` |

NinoCut values come from the checked-in `docs/soak-report.json` run (continued rendering, deterministic repeats, cache budget, and memory on Windows). The 2-hour soak now runs automatically as a post-release job in the release workflow; After Effects is Adobe's published minimum RAM requirement (a scale reference, not a measured idle working set).

![NinoCut usage benchmark: idle vs active load for 10, 50, and 100 concurrent instances](docs/usage-benchmark.svg)

The benchmark workflow refreshes this chart and `docs/usage-benchmark.json` after every successful release.

## Installation

### Windows

No administrator rights required:

```pwsh
iwr https://github.com/theMikudev/NinoCut/releases/latest/download/NinoCut-Setup.exe -OutFile "$env:TEMP\NinoCut-Setup.exe"; & "$env:TEMP\NinoCut-Setup.exe"
```

Prefer zero install? Use the single self-contained `NinoCut-Portable.exe` from [Releases](https://github.com/theMikudev/NinoCut/releases). Installed copies update with `ninocut update --json`; custom location: `ninocut install --path D:\Tools\NinoCut --json`.

### Linux

```bash
tar -xzf NinoCut-<version>-linux-x86_64.tar.gz
./NinoCut-<version>-linux-x86_64/bin/ninocut version --json

sudo apt install ./ninocut_<version>_amd64.deb
ninocut version --json
```

Release binaries require at most `GLIBC_2.35` (`libc6 (>= 2.35)`), verified on Debian 13.

### Build from source

Requires Rust 1.85+ (pinned in `rust-toolchain.toml`):

```bash
cargo build --workspace
cargo run -p ninocut-cli -- version --json
```

## Quick start

```bash
ninocut capabilities --json
ninocut --get-skills --dir ./skills --json   # agent playbooks
mkdir -p work                                 # sessions require an existing folder
ninocut session start --folder ./work --json
ninocut project create demo --session-id <ID> --json
ninocut asset import ./logo.png --id logo --session-id <ID> --json
ninocut node create --kind rect --id card --size 320,180 --fill "#1d3557" --corner-radius 16 --session-id <ID> --json
ninocut animation clip add card --id fade --duration-frames 30 --session-id <ID> --json
ninocut animation channel add card fade --path opacity --frame 0 --value 0 --session-id <ID> --json
ninocut animation keyframe add card fade --path opacity --frame 30 --value 1 --session-id <ID> --json
ninocut project validate --session-id <ID> --json
ninocut render start --session-id <ID> --output frame.png --frame 0 --backend cpu --json
```

### Image editor mode

Start a fresh session in a folder containing `photo.jpg`. Use the session ID
to create an editable still, adjust its base layer, and export a new file.

```pwsh
$id = (ninocut session start --folder ./photos --json | ConvertFrom-Json).data.id
ninocut image create Cover --input ./photos/photo.jpg --session-id $id --json
ninocut node effect add base --type color_adjust --saturation 0 --session-id $id --json
ninocut image export --width 1200 --output ./photos/cover.png --session-id $id --json
```

For a blank canvas use `image create Cover --width 1200 --height 800` with
the session flags. See [Image editor mode](docs/editor-cli.md#image-editor-mode)
for layers, masks, cropping, flipping, rotation, and export formats.

### Plugins in one line

```pwsh
ninocut plugin install-official --dry-run --json   # counts + download size
ninocut plugin install-official --json
```

### Audio in one line

```pwsh
ninocut codec heaac .\sound.wav .\sound.m4a --bitrate 96 --session-id <ID> --json
ninocut audio master .\mix.wav .\mastered.wav --target-lufs -14 --session-id <ID> --json
```

## Documentation

| Guide | What's inside |
| --- | --- |
| [docs/editor-cli.md](docs/editor-cli.md) | Full editor CLI command/JSON reference, animation, rendering, sessions, errors |
| [docs/codecs.md](docs/codecs.md) | Format matrix, limits, HE-AAC M4A/MP4, hardware probe, codec CLI |
| [docs/plugin-sdk.md](docs/plugin-sdk.md) · [docs/plugin-development.md](docs/plugin-development.md) | v3 plugin manifest/ABI, audio plugins, DSL, SDK builder, marketplace |
| [docs/security.md](docs/security.md) · [docs/security-audit.md](docs/security-audit.md) | Trust boundaries, sandboxing, limits, audit notes |
| [docs/github-actions.md](docs/github-actions.md) | CI, release workflow, post-release soak, auto-issue policy |
| [ROADMAP.md](ROADMAP.md) · [CHANGELOG.md](CHANGELOG.md) | Milestones, acceptance evidence, release history |
| [skills/README.md](skills/README.md) | Bundled agent skill index |

Every command supports `--json`; `capabilities --json [COMMAND]` is authoritative for command/flag/alias lists, and `codec capabilities --json` reports codec support.

## Star history

<a href="https://www.star-history.com/#theMikudev/NinoCut&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=theMikudev/NinoCut&type=Date" />
  </picture>
</a>

<p align="center">MIT © 2026 theMikudev · Made with ❤️ in Rust</p>
