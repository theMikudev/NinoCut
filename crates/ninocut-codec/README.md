# ninocut-codec

Native, pure-Rust codec primitives for NinoCut (ADR 0010, extended by ADR
0024, ADR 0025, and ADR 0026): the engine owns PNG/APNG, animated GIF,
lossless/lossy/animated WebP, JPEG stills (including CMYK/YCCK/L12/L16
decode), MJPEG AVI/MP4, H.264/AAC-LC/PCM MP4, VP9/Opus WebM, VP8/AV1 IVF,
HEVC Annex-B, ProRes MOV, DNxHD/DNxHR MOV, MXF (VC-3 + PCM16), Ogg Theora, PCM/float WAV, AIFF/AIFC, CAF lpcm, MP3 CBR/VBR with gapless LAME
trimming, raw AC-3/E-AC-3 decode-only v1, raw WavPack decode-only v1, JPEG 2000 decode + deterministic lossless JP2/J2K encode v1, FLAC 8/16/24-bit 1-8 channels 8-192 kHz, FLAC-in-MP4/M4A, deterministic ALAC 16/24-bit mono/stereo 8-192 kHz, ALAC-in-MP4/M4A, DDS/KTX2/TGA/ICO stills, HE-AAC v1 ADTS, and Ogg
(Opus 1-8ch encode/decode, Vorbis mono/stereo encode + 1-8ch decode,
multi-logical-stream API) plus native media probing without FFmpeg. Full
format matrix, limits, CLI commands, render outputs, and asset support are
documented in `docs/codecs.md`.

## Implemented

- RGBA8 `Frame` with validated dimensions.
- Deterministic PNG encode/decode, including RGB/gray input normalization,
  and animated PNG (APNG) encoding/decoding.
- Deterministic animated GIF encoding/decoding (128 alpha threshold, per-frame
  quantization, centisecond delays, optional infinite loop, disposal-aware
  compositing, timing/loop metadata via `decode_gif_animation`; <=4096 frames,
  <=16M pixels/frame, <=256 MiB input/output).
- WebP lossless still encode, lossy still encode (quality 1..=100, lossless
  alpha), lossless/lossy animated WebP encode (rational fps delays rounded to
  ms, loop 0/1, <=4096 frames, 16M px, 256 MiB), all-frame animated decode
  (`decode_webp_animation`/`decode_webp_frames`), and legacy first-frame
  `decode_webp`.
- Bounded pure-Rust JPEG still encoding/decoding (quality 1..=100; L8/RGB24,
  Adobe CMYK/YCCK, and 12/16-bit lossless grayscale L12/L16 scaled to 8-bit
  opaque RGBA8; typed malformed/limit errors; exact numeric limits in `codec
  capabilities --json`).
- Native uncompressed/RLE TGA decode (24/32-bit BGR/BGRA true-color, 8-bit
  grayscale, 8-bit color-mapped, all four origins; deterministic uncompressed
  and RLE encode choosing 32-bit BGRA for non-opaque frames and 24-bit BGR for
  opaque frames; <=16,384 side, 64 Mi pixels, 256 MiB) and ICO type-1 decode
  (embedded PNG or uncompressed 1/4/8/24/32-bit BITMAPINFOHEADER DIB entries
  with deterministic largest-area/highest-depth/lowest-index selection;
  deterministic single-entry PNG-compressed RGBA8 encode for 1..=256 sides;
  CUR and unsupported DIB entries typed unsupported).
- DirectDraw Surface (DDS) stills with no new dependency: strict bounded
  header validation (magic, header/pixel-format sizes, required/reserved
  flags, caps/reserved fields, pitch/linear size, payload size before
  allocation); legacy uncompressed 8/16/24/32-bit contiguous bitmask RGB
  formats (A8R8G8B8, X8R8G8B8, A8B8G8R8, X8B8G8R8, R8G8B8, B8G8R8, R5G6B5,
  A1R5G5B5, X1R5G5B5, A4R4G4B4, X4R4G4B4, generic masks), L8 opaque gray, A8
  `[0,0,0,a]` (A mask 0xFF or all-zero masks); FourCC DXT1/BC1, DXT3/BC2, DXT5/BC3, ATI1/BC4U (BC4 UNORM
  R only), ATI2/BC5U; DX10 (R8G8B8A8/B8G8R8A8/B8G8R8X8 UNORM/SRGB,
  BC1/BC2/BC3 UNORM/SRGB, BC4_UNORM, BC5_UNORM, BC6H_UF16/SF16 (95/96),
  BC7_UNORM/SRGB (98/99), TEXTURE2D/arraySize 1 validation, OPAQUE alpha
  mode forcing output alpha 255 for uncompressed and BC1/BC2/BC3/BC7 block
  formats; BC7 decodes all eight BPTC modes to straight-alpha RGBA8 with the
  reserved all-zero mode transparent black; BC6H decodes all fourteen endpoint
  modes to opaque RGBA8 through bounded half-float linear-to-sRGB conversion
  with clamped values and opaque-black reserved modes); top-level mip only;
  strict block bounds and odd-dimension crop; cubemaps/volume/array textures,
  DX10 1D/3D/premultiplied, DXT2/DXT4, signed BC4S/BC4_SNORM/BC5_SNORM, YUV,
  luminance-alpha, and unsupported formats typed unsupported; deterministic
  uncompressed A8R8G8B8 encode preserving straight alpha; <=16,384 side,
  64 Mi pixels, 256 MiB input/output. Probe adds `video_bits_per_pixel`,
  `video_pixel_format`, and `image_compression` (raw, bc1..bc5, bc6h, bc7)
  for DDS.
- KTX2 (Khronos Texture 2.0) stills with no new dependency: strict bounded
  identifier/80-byte header/level index/DFD/KVD/level-data validation before
  allocation; uncompressed (`supercompressionScheme == 0`) 2D single-face
  non-array non-3D textures (`pixelDepth` 0, `layerCount` 0, `faceCount` 1)
  with `typeSize` 1 and `vkFormat` R8_UNORM (9), R8G8_UNORM (16),
  R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB
  (37/43), B8G8R8A8_UNORM/SRGB (44/50), plus block-compressed
  BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134),
  BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141),
  BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146),
  ETC2_R8G8B8_UNORM/SRGB (147/148), and ETC2_R8G8B8A8_UNORM/SRGB (151/152);
  matching Khronos basic DFD color models (RGBSDA/BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2),
  1x1x1x1 or 4x4x1 texel blocks, bytesPlane, 8/64-bit sample descriptors
  (single 128-bit channel-0 sample with no LINEAR qualifier for BC6H/BC7;
  ETC2_R8G8B8 COLOR channel 2 at offset 0; ETC2_R8G8B8A8 ALPHA channel 15 at
  offset 0, LINEAR-qualified on SRGB, plus COLOR channel 2 at offset 64), SRGB
  transfer + LINEAR alpha validation where an alpha sample exists, straight
  alpha only, per-level expected sizes for dimensions max(1, base >> level),
  block-aligned levels and partial-block crop, level 0 decoded and trailing
  mips validated for dimensions, exact sizes, alignment, bounds, and
  non-overlap then ignored; BC7 all eight BPTC modes to straight-alpha RGBA8
  (reserved all-zero mode transparent black), BC6H all fourteen endpoint
  modes to opaque RGBA8 through bounded linear-to-sRGB conversion (clamped
  values, reserved modes opaque black), ETC1 individual/differential plus
  ETC2 T/H/planar RGB with opaque alpha (RGB) or straight EAC alpha (RGBA);
  BasisLZ, Zstandard, ZLIB/vendor supercompression, VK_FORMAT_UNDEFINED,
  other vkFormat values (BC4_SNORM/BC5_SNORM/BC2/ETC2 punchthrough 149/150/
  EAC_R11 153/154/EAC_R11G11 155/156/ASTC), premultiplied alpha,
  1D/3D/array/cubemaps typed unsupported;
  deterministic minimal uncompressed VK_FORMAT_R8G8B8A8_UNORM encode (no
  KVD/SGD, 92-byte basic DFD, levelCount 1, straight RGBA); <=16,384 side,
  64 Mi pixels, 256 MiB input/output. Probe reports `image_vk_format`,
  `image_type_size`, `image_mip_levels`, `video_bits_per_pixel`,
  `video_pixel_format`, and `image_compression` (raw, bc1, bc3, bc4, bc5, bc6h,
  bc7, etc2, etc2a). ETC2 encoding remains unsupported.
- XWD (X Window Dump, `.xwd`) stills with no new dependency: strict always-big-endian 100-byte version 7 XWDFileHeader and XWDColor tables (byte_order at offset 28 only selects LSBFirst 0/MSBFirst 1 pixel data word/bit order; other values are typed decode errors), header_size/window-name bounds, exact color table + data length, ZPixmap 1/8/16/24/32 TrueColor masks, optional TrueColor XWDColor tables up to 65,536 entries validated and ignored, 1/8-bit indexed XWDColor tables up to 256 entries, grayscale ramps/tables, 1-bit XYBitmap, and XYPixmap MSB-first 1-bit planes depth 1..=32 with Xlib xoffset/bitmap_unit/bitmap_pad/bit_order/byte_order normalization and rounded stride validation to opaque RGBA8 (alpha 255; no XWD alpha), deterministic big-endian header + byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 encode dropping alpha; bounded 16,384 side/64 Mi pixels/256 MiB input/output/256 MiB image data; DirectColor and unsupported variants typed unsupported; probe label `xwd`.
- DPX (Digital Picture Exchange, `.dpx`) stills with no new dependency: big-endian `SDPX` or little-endian `XPDS` 768-byte file header + 640-byte image header at offset 768 with V1.0/V2.0 version, generic >=1408 and generic+industry+user bounds inside input, image offset >= header end, encryption key 0/0xFFFFFFFF only, metadata/transfer/colorimetric ignored safely; single element, orientation 0 only, descriptors Luma 6/RGB 50/RGBA 51/ABGR 52, 8/10/16-bit raw encoding with 8/16-bit packing 0 rows and 10-bit packed/filled Method A/B (round-to-nearest 10/16->8 scaling to straight RGBA8); element data_offset 0/0xFFFFFFFF/equal and eol/eoa padding validated in exact span, truncation/trailing typed decode, multi-element/RLE/unsupported variants/limits typed unsupported; deterministic big-endian `SDPX` V2.0 10-bit RGB filled Method A raw encode at offset 2048 (drop alpha opaque, exact 8-bit roundtrip); bounded 16,384 side/64 Mi pixels/256 Mi input/output/256 MiB image data; probe label `dpx`.
- Cineon (Kodak `.cin`) stills with no new dependency: strict big-endian 1024-byte generic header (magic `0x802A5FD7`, generic >=1024, generic+industry+user header lengths bounds-checked inside input, image offset >= header end and within input, metadata/channel metric-descriptor/transfer hints/chromaticity/gamma/origination/industry/user payloads ignored safely), orientation 0 only, exactly 3-channel RGB, all channels 10-bit and agreeing dimensions, pixel interleave 0, 32-bit left-justified packing 5, unsigned positive sense; bounds 16,384 side/64 Mi pixels/256 MiB input/output/working; three big-endian 10-bit samples per 32-bit word (R bits 31..22, G 21..12, B 11..2, bits 1..0 ignored), row payload width*4 bytes plus validated end-of-line/image padding in the exact span, round-to-nearest `(v*255+511)/1023` to opaque RGBA8 without log-to-linear conversion; no alpha, multi-image/animation, other bit sizes/channels/packing/interleave/sign/sense; truncation/trailing/offset mismatches typed decode, unsupported variants/limits typed unsupported; deterministic big-endian V4.5 encode at offset 2048 (generic 1024/industry 1024/user 0, zeroed metadata, 10-bit RGB words `(R<<22)|(G<<12)|(B<<2)` from `(v*1023+127)/255`, drop alpha opaque, exact 8-bit roundtrip); probe label `cineon`.
- EMF (Windows Enhanced Metafile, `.emf`) and WMF (Windows Metafile, `.wmf`) raster stills with no new dependency: strict little-endian record streams bounded to 16,384 side/64 Mi pixels/256 MiB input/output/working. EMF validates the first EMR_HEADER (88/100/108+ bytes, multiple of 4, signature 0x464D4520, version 0x10000, exact nBytes/nRecords, reserved 0, positive bounds/frame, bounded non-overlapping description/pixel-format ranges), 4-byte-aligned records >=8 bytes, mandatory last EMR_EOF (exact SizeLast, no trailing bytes), and canvas from rclBounds origin/dimensions; WMF validates the optional 22-byte placeable header (key 0x9AC6CDD7, reserved 0, XOR checksum, positive bbox), 18-byte standard header (type 1/2, 9 words, version 0x0300; 0x0100 unsupported), exact 32-bit size word count, MaxRecord >=3 words within the record area, records >=3 words by low-byte function, mandatory last META_EOF 0x0000 of 3 words with no trailing bytes, and canvas from placeable bbox or max positive destination extents. Raster subsets composite onto an opaque white RGBA8 canvas (alpha 255): EMF EMR_BITBLT 76, EMR_STRETCHBLT 77, EMR_SETDIBITSTODEVICE 80, EMR_STRETCHDIBITS 81, EMR_ALPHABLEND 114 (AC_SRC_OVER, AlphaFormat 0 or AC_SRC_ALPHA 1, BlendFlags 0); WMF META_DIBBITBLT 0x40 (high byte 9), META_DIBSTRETCHBLT 0x41 (high byte 11), META_SETDIBTODEV 0x33, META_STRETCHDIB 0x43; SRCCOPY and DIB_RGB_COLORS only, identity transform, bounded DIB ranges with exact header/palette/bits byte counts (WMF packed DIB consumes payload with <=1 zero pad), BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit pixels, nearest-neighbor scaling, mirroring, clipping. Other records/functions, ROPs, color usage, blend modes/alpha formats, transforms, without-bitmap blits, compressed DIBs, and no-raster streams return typed unsupported naming the record/function; malformed/truncated/mismatched/trailing input returns typed decode. Deterministic encode writes EMF (108-byte Extension2 header + EMR_STRETCHDIBITS + 20-byte EMR_EOF) and WMF (22-byte placeable with inch 1440 + 18-byte standard header + META_STRETCHDIB 0x0F43 + 6-byte META_EOF), both with 40-byte BITMAPINFOHEADER and bottom-up 32-bit BI_RGB BGRA bits dropping alpha opaque and roundtripping 8-bit RGB exactly. Probe labels `emf`/`wmf` with bits 8, channels 4, color type rgba, compression metafile, video_bits_per_pixel 32.
- PICT (Apple QuickDraw, `.pict`/`.pct`) stills with no new dependency: accepts 512-byte-padded, 4-byte `PICT`-prefixed, and trimmed big-endian picture records; validates picture frame and v2 `0011 02FF 0C00` + 24-byte `HeaderOp` (`0xFFFE`/`0xFFFF`) or v1 `11 01`/padded stanza; supports NOP/Clip/Version/HeaderOp/Short+LongComment/EndOfPicture, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap (0 white/1 black), indexed 1/2/4/8-bit PixMaps with value/position ColorTables, and DirectBits 16/24/32-bit packTypes 0/1/2/3/4 (raw RGB555, raw XRGB/straight ARGB, raw 24-bit RGB, PackBits16 RGB555, planar PackBits RGB/ARGB) on a clipped white opaque RGBA8 canvas with srcRect/dstRect and Clip/embedded inversion regions; strict PackBits/rowBytes/region/truncation/trailing validation, unsupported opcodes and layouts typed unsupported; deterministic 512-byte-padded v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB encode dropping alpha (width <= 4095); bounded 16,384 side/64 Mi pixels/256 MiB input/output/working; probe label `pict`.
- TIFF stills via pure-Rust `tiff` (`default-features = false`, deflate+lzw):
- JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`) via pure-Rust `oxideav-jpeg2000` 0.0.22
  (`default-features = false`, zero dependencies beyond itself, MIT notice in
  `docs/third-party/`): decode accepts raw Annex A codestreams (`ff 4f ff 51`
  SOC+SIZ) and JP2/JPH files (12-byte Signature box `00 00 00 0c 'jP  ' 0d 0a 87 0a`),
  frame 0 of the single codestream only, reversible 5-3 and lossy 9-7, gray/RGB/
  YCbCr/RGBA/palette to straight-alpha RGBA8 (1-16-bit samples scaled with
  rounding; JP2 opacity alpha preserved straight, premultiplied alpha
  un-premultiplied), strict mode rejecting trailing bytes after EOC and JP2
  `ihdr`/`SIZ` mismatch as typed `decode`; signed samples, mixed precision,
  >16-bit, unsupported layouts/coding tools, and limits (16,384 side, 64 Mi
  pixels, 256 MiB input/output, 512 MiB decoder working set) are typed
  `unsupported`; malformed/truncated/bad-box input typed `decode`. Deterministic
  lossless RGBA8 encode via `EncodeOptions::default()` (reversible 5-3, MCT auto
  for 3/4 components, 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP,
  single tile, serial, 256 MiB output cap): `encode_jpeg2000` writes JP2
  (sRGB colour signalling + opacity channel definition) and
  `encode_jpeg2000_j2k` writes a bare codestream (`Container::J2k`); `.jph` is
  decode-only and never encoded (HTJ2K encode unsupported). Probe reports
  container/format/video_codec `jpeg2000`, `has_video: true`, `frame_count: 1`,
  `image_bits_per_channel` (SIZ precision), `image_channels` (component count),
  `image_color_type`, and `image_colorspace`; header-only `info()` is wrapped
  with the 256 MiB input and dimension checks because it applies no limits.
  first-page 8-bit grayscale (WhiteIsZero/BlackIsZero), RGB, and RGBA chunky
  decode with uncompressed/Deflate/LZW; deterministic uncompressed
  little-endian RGBA8 encode; 16384 side/64 Mi px/256 MiB input+output bounds
  and typed malformed/unsupported errors.
- OpenEXR HDR stills via pure-Rust `exr` (`default-features = false`, no
  rayon): single-part scanline and single-level tiled decode of half/float
  RGB(+A) or Y channels with uncompressed/RLE/ZIP1/ZIP16/PIZ into linear
  `HdrFrame` RGBA f32 (or RGBA8 via clamp + sRGB OETF + linear alpha), and
  deterministic uncompressed float32 RGBA encode (`encode_exr`,
  `encode_exr_rgba8`); 16384 side/64 Mi px/256 MiB bounds (HDR f32 working
  buffer caps at 16,777,216 px); typed malformed/unsupported errors for
  compression, U32/subsampled/extra channels, mip/rip maps, multipart, and
  deep data.
- Motion-JPEG AVI/MP4 and H.264/PCM16 MP4 encode/decode with AAC-LC MP4
  support (`rusty_h264`/`rusty_aac`, checked AVCC/Annex-B parsing, edit-list
  priming trim).
- VP8 IVF (`vp8-encoder`/`vp8-decoder`) and AV1 IVF (`rav1e` pure Rust;
  `rav1d` pure-Rust FFI-boundary adapter in `av1_ffi.rs`): 8-bit BT.709 4:2:0
  opaque, exact rational fps, even/16-padded with visible crop, deterministic;
  100000 frames/16384 px/64 Mi pixels/512 MiB encoded/1 GiB decoded bounds.
- HEVC Annex-B (`effectcraft-hevcenc`/`filmcraft-hevc`): Main-profile 8-bit
  4:2:0 opaque, quality 1..=100, odd dimensions restored via
  `NINOCUT-HEVCDIM1` SEI, <=100000 frames/16384 px/2M NALs/1 GiB.
- ProRes MOV (`filmcraft-prores`): QuickTime video track plus optional
  PCM16 little-endian audio track (`soun`, `sowt` v0 <=65535 Hz or `lpcm` v2
  <=192000 Hz, 1-8 channels, 8000..=192000 Hz, deterministic, no edit lists),
  profiles Proxy/LT/422/422HQ/4444/4444XQ (`apco/apcs/apcn/apch/ap4h/ap4x`),
  10-bit 4:2:2 opaque or 4:4:4 with alpha for 4444/4444XQ, bounded boxes/
  entries/frames/bytes/audio (<=64M audio sample frames/256 MiB PCM);
  existing `encode_prores_mov`/`decode_prores_mov` remain silent, extended
  `encode_prores_mov_with_audio`/`decode_prores_mov_with_audio` carry audio.
- DNx MOV (`filmcraft-dnx` 0.9.0, SMPTE ST 2019-1 VC-3, default features
  disabled, deterministic single-threaded decode): bounded QuickTime
  muxer/demuxer (`AVdn` encode, `AVdn`/`AVdh` decode, optional PCM16
  `sowt`/`lpcm` audio with the same limits as ProRes MOV, no edit lists);
  encode profiles `lb`/`sq`/`hq` (8-bit 4:2:2, even width), `hqx`
  (10-bit 4:2:2, even width), `444` (10-bit 4:4:4 RGB, any width), opaque;
  decode all DNxHD/DNxHR CIDs 1235..=1260 and 1270..=1274 (8/10/12-bit,
  4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha, BT.709/BT.2020) to
  straight RGBA8; exact-size CBR validation, <=100000 frames/16384 px/1 GiB
  movie/100000 boxes/1M entries/8 GiB decoded, audio <=64M sample frames and
  <=256 MiB PCM; `encode_dnx_mov`/`decode_dnx_mov` silent,
  `encode_dnx_mov_with_audio`/`decode_dnx_mov_with_audio` carry audio.
- MXF (`filmcraft-mxf` 0.9.0, SMPTE ST 377-1, default features disabled,
  deterministic single-threaded decode): OP1a frame-wrapped VC-3
  (DNxHD/DNxHR) picture with optional Broadcast Wave PCM16 audio (1-8
  channels, 8000..=192000 Hz, <=64M sample frames/<=256 MiB PCM) and
  `--op-atom` single-essence clip-wrapped VC-3 picture (no audio); encode
  profiles `lb`/`sq`/`hq`/`hqx`/`444` with the same even-width/opaque/limit
  rules as DNx MOV, deterministic content-derived package IDs/timecode and
  zeroed modification timestamp; decode frame-wrapped OP1a and clip-wrapped
  OP-Atom VC-3 (DNxHD CIDs 1235..=1260, DNxHR CIDs 1270..=1274, 8/10/12-bit
  4:2:0/4:2:2/4:4:4 RGB/YCbCr, interlaced, alpha) in presentation order to
  straight RGBA8 and PCM wave/AES3 (ST 331) sound to interleaved PCM16;
  strict contiguous bounded KLV chain validation (<=1024 tracks, <=1M audio
  chunks), <=100000 frames/16384 px/1 GiB movie/8 GiB decoded, typed
  `decode`/`unsupported` errors for malformed/truncated/trailing/cyclic or
  unsupported essence; `decode_mxf`/`encode_mxf` silent,
  `decode_mxf_with_audio`/`encode_mxf_with_audio`/
  `encode_mxf_with_pattern` cover audio and OP-Atom.
- Ogg Theora `.ogv` (`oxideav-theora`, dedicated bounded Ogg muxer, fixed
  serial): 8-bit 4:2:0 opaque, quality 1..=100, keyint 30, 4:2:0 decode only,
  <=100000 frames/16384 px/1 GiB/2M pages.
- MP3 CBR (32-320 kbps requested, legal-bitrate snapping) and VBR (LAME
  quality 0..=9) encode with LAME/Info or Xing tag frame; decode skips ID3v2
  and trims valid LAME delay (encoder delay + 529 decoder samples) and end
  padding for exact gapless round-trips; untrimmed without valid tag;
  <=256 MiB coded, <=64M PCM samples.
- Raw AC-3 (bsid 8..=10, 8-48 kHz) and E-AC-3 (bsid 11..=16, 16-48 kHz)
  decode-only v1 via pure-Rust `filmcraft-ac3` 0.9.0: syncframes (`0x0B77`)
  with strict header/frame-length validation, all layouts mono through 5.1
  in WAV/SMPTE order without downmix, deterministic PCM16; E-AC-3 decodes
  independent primary substream 0 only (dependent substreams and further
  programs are validated and skipped, so 7.1 decodes as its 5.1 core;
  adaptive hybrid transform, enhanced coupling, and reserved stream type 3
  are typed `unsupported`); no CRC verification, dynamic-range/dialnorm
  compression, transient pre-noise processing, or encoder; <=256 MiB coded,
  <=64M PCM samples, <=1M frames.
- Raw WavPack (`.wv`, block version `0x402..=0x410`) decode-only lossless v1
  via pure-Rust `wavicle` 0.1.0: mono/stereo, 16/24/32-bit integer PCM and
  32-bit float (false/joint stereo and `ID_SAMPLE_RATE` rates), deterministic
  PCM16 (16-bit exact, 24-bit `>>8`, 32-bit `>>16`, float `round(x*32768)`
  clamped, non-finite rejected), strict block/sub-block/contiguity/CRC/
  magnitude/declared-total validation; hybrid/lossy, DSD, `.wvc`/shaping
  metadata, >2 channels, pre-4.0 versions, 8-bit integer, and non-32-bit
  float are typed `unsupported`; malformed/truncated/overrun/no-audio/trailing
  input is typed `decode`; no encoder; <=256 MiB coded, <=64M PCM samples,
  <=1M blocks.
- FLAC legacy wrapper (PCM16 mono/stereo 8-96 kHz) and extended `FlacAudio`
  API (8/16/24-bit, 1-8 channels, 8000..=192000 Hz exact lossless,
  `encode_flac_extended`/`decode_flac_extended`; <=256 MiB coded, <=32M PCM
  samples).
- ALAC (`AlacAudio`/`AlacConfig`, `encode_alac_frames`,
  `decode_alac_frames`/`decode_alac_frame_channels`): pure-Rust standard ALAC
  frame decoder (SCE mono/CPE stereo, per-channel adaptive LPC orders 0..=31
  and prediction type 15, Rice/escape residuals with history and zero runs,
  stereo decorrelation shifts, 16/24-bit extra bits, END tag) and
  deterministic encoder (order-31 first-order predictor, compressed Rice or
  verbatim frames, canonical magic cookie; mono/stereo 16/24-bit
  8000..=192000 Hz, <=256 MiB coded, <=32M PCM samples).
- ALAC-in-M4A/MP4 (`encode_alac_m4a`/`encode_alac_mp4`,
  `encode_alac_m4a_extended`/`encode_alac_mp4_extended`, `decode_alac_m4a`,
  `decode_alac_mp4`, `decode_alac_m4a_extended`/`decode_alac_mp4_extended`):
  deterministic ISO BMFF `alac` sample entry + version-0 `alac` magic-cookie
  FullBox, one ALAC frame per MP4 sample, `stts`/`stsc`/`stsz`/`stco` tables,
  audio-only mux with <=1,000,000 samples, legacy PCM16 mono/stereo 8-96 kHz
  wrappers plus extended 16/24-bit mono/stereo 8-192 kHz.
- Deterministic Ogg page muxer/parser (CRC32, lacing, BOS/EOS, serial, granule
  positions, bounded pages/bytes): Ogg Opus encode 48 kHz 1-8 channels
  (mapping family 0 mono/stereo, family 1 multichannel, 20 ms CELT-only
  packets, pre-skip/OpusHead/OpusTags, deterministic) and decode (pre-skip/EOS
  trim, family 0/1 incl. nonstandard family-1 multistream); Ogg Vorbis encode
  (mono/stereo 8-192 kHz, quality 0..=100, deterministic pure-Rust
  libvorbis-port, gapless EOS granule) and decode (1-8 channels, Symphonia
  gapless trims); multi-logical-stream API (`ogg_stream_serials`,
  `decode_ogg_stream`, `decode_ogg_streams`) with single-stream wrappers;
  unknown Ogg codecs typed `unsupported`.
- HE-AAC v1 ADTS encode/decode (`oxideav-aac`): mono/stereo, SBR output rates
  16-96 kHz, bitrate 8..=192 kbps, implicit SBR in ADTS fill element,
  deterministic; decoder returns all SBR frames without gapless trim; <=256
  MiB coded, <=64M PCM samples, <=1M frames.
- VP9 video and Opus audio in a deterministic in-repo WebM/EBML subset
  (`rusty_vp9`/`rusty-opus`; fixed CELT-only Opus mode and pre-skip handling;
  Matroska DocType accepted).
- Native media probing (`MediaInfo`, `probe_media`, `probe_media_path`) for
  dimensions, rational frame rate, frame count, duration, audio metadata, and
  video/audio codec labels; container formats include PNG/PNG sequence,
  GIF, WebP, JPEG, JPEG 2000, BMP, DDS, KTX2, TGA, ICO, TIFF, OpenEXR, WAV/RF64, AIFF/AIFC, CAF, AVI,
  MP4, MP3, AAC-ADTS, AC-3, E-AC-3, WavPack, FLAC, Ogg, Ogg Theora, WebM, Matroska, IVF VP8/AV1, HEVC, ProRes, DNx MOV, MXF.
- Canonical PCM16 WAV encode/decode (1-8 interleaved channels) and WAV
  probing; extended WAV decode supports PCM 8/16/24/32-bit, IEEE float32/64
  (tag 3), WAVE_FORMAT_EXTENSIBLE (PCM/float GUID, validated channel mask),
  and RF64/ds64, while `encode_wav_float`/`float32`/`float64` write tag-3
  float WAV; CAF version 1 lpcm decode/encode supports signed integer
  8/16/24/32-bit and IEEE float32/64 (big/little endian decode, little-endian
  encode) with 256 MiB/64M-sample bounds; numbered PNG sequence write/read
  with sorted order and atomic frame files; typed `CodecError` codes
  (`invalid_frame`, `decode`, `encode`, `unsupported`, `io`).

## Not implemented natively (remaining limits)

- Hardware codec acceleration (no cross-platform hardware backend; `codec
  hardware` reports available:false and deterministic software codecs).
- Alpha for VP8/AV1/HEVC/Ogg Theora/ProRes 422/DNx encode (opaque; ProRes
  4444/4444XQ and DNx decode preserve alpha); HEVC beyond Main-profile 8-bit
  4:2:0; AV1/VP8 beyond 8-bit 4:2:0 IVF; Theora beyond 4:2:0; DNx field-coded
  encode, VBR encode, and odd width for 4:2:2 profiles; ProRes/DNx MOV audio
  beyond PCM16 little-endian (`sowt`/`lpcm` v2), compressed/encrypted audio
  entries, and multiple video/audio tracks; MXF OP-Atom audio, multi-track
  editorial OP1a muxing, non-PCM16 encode, compressed/encrypted/AS-11
  essence, output to `.mxf` from render, and OP-Atom decode of any essence
  other than VC-3 picture.
- Vorbis encoding beyond mono/stereo; HE-AAC beyond v1 ADTS mono/stereo;
  MP3 beyond mono/stereo; AC-3/E-AC-3 encoding (decode-only v1), raw WavPack
  encoding (decode-only v1; no hybrid/lossy, DSD, `.wvc` correction/shaping
  metadata, >2 channels, pre-4.0 versions, 8-bit integer, or non-32-bit
  float), E-AC-3
  dependent substreams/further programs (primary substream 0 only), E-AC-3
  adaptive hybrid transform/enhanced coupling/stream type 3, and CRC/
  dynamic-range/dialnorm/transient pre-noise processing; FLAC beyond 8/16/24-bit 1-8ch 8-192 kHz; ALAC
  beyond 16/24-bit mono/stereo 8-192 kHz, and ALAC-in-MP4 beyond audio-only
  muxing (no video+ALAC, multi-track, cover art, edit lists, or fragmented
  MP4).

- JPEG 2000 beyond decode + deterministic lossless RGBA8 JP2/J2K encode v1
  (no `.jph`/HTJ2K encode, no lossy/irreversible encode, no tiles/precincts/ROI,
  no animation or multiple codestreams, no render output); CMYK/signed/
  mixed-precision/>16-bit decode unsupported.

Unsupported native formats/features return `CodecError::Unsupported`, never
fake success. Dependencies are bundleable pure-Rust crates (plus the pure-Rust
`rav1d` FFI boundary isolated in `av1_ffi.rs`): `png`, `image-webp`,
`webp-rust`, `jpeg-encoder`, `jpeg-decoder`, `zune-jpeg`, `gif`, `rusty_mp3`,
`flacenc`, `claxon`, `zvidlib-vorbis-encoder`, Symphonia Ogg/Vorbis,
`rusty_h264`, `rusty_aac`, `oxideav-aac`, `rusty_vp9`, `rusty-opus`,
`vp8-encoder`, `vp8-decoder`, `rav1e`, `rav1d`, `effectcraft-hevcenc`,
`filmcraft-hevc`, `filmcraft-prores`, `filmcraft-dnx`, `filmcraft-mxf`, `filmcraft-ac3` 0.9.0 (MIT OR
Apache-2.0), `wavicle` 0.1.0 (MIT OR Apache-2.0), `oxideav-theora`, `tiff` (MIT),
`exr` (BSD-3-Clause), `oxideav-jpeg2000` 0.0.22 (MIT; notices in `docs/third-party/`).
