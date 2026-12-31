# NinoCut Native Codecs

NinoCut owns its media pipeline in pure Rust (`ninocut-codec`, ADR 0010,
ADR 0024, ADR 0025, ADR 0026, and ADR 0031). There is no FFmpeg, C codec library, system
codec installation, network call, or external runtime. The only `unsafe` code
is isolated in the `rav1d` AV1 decoder adapter (a pure-Rust port with a
dav1d-compatible API) behind SAFETY-justified FFI-boundary blocks. Unsupported
formats and features return typed `CodecError` codes (`invalid_frame`,
`decode`, `encode`, `unsupported`, `io`) instead of silently changing format
or succeeding with empty output.

## Format matrix

| Format | Encode | Decode | CLI helpers | Render output | Engine asset |
| --- | --- | --- | --- | --- | --- |
| PNG | Still RGBA8, numbered `frame-000000.png` sequences; bounded 16-bit APIs: deterministic 16-bit RGBA (`encode_png16`) and linear HDR -> 16-bit sRGB RGBA (`encode_png_hdr`, clamp [0,1] + sRGB OETF, highlights clip) | Still 1/2/4/8/16-bit gray/GA/RGB/RGBA/indexed normalized to RGBA8 (16-bit takes high byte; Adam7 deinterlaced), PNG sequences; 16-bit APIs decode 16-bit gray/GA/RGB/RGBA (interlaced or not) to straight-alpha sRGB-encoded `Png16Frame`/RGBA16 or linear `HdrFrame` (sRGB EOTF); 1/2/4/8-bit/indexed rejected typed unsupported | `codec probe` (adds `image_bits_per_channel`/`image_color_type`), `codec frames`, `codec convert` (`--bit-depth 8|16` for `.png` output), image codec sequences/inputs | `.png` (single frame, RGBA8) | `png` (still image, 16-bit normalized to RGBA8) |
| APNG | Animated PNG with rational frame delay | Full-canvas APNG frames (sub-frame APNG rejected); still PNG returns one frame | `codec apng` | - | - |
| GIF | Animated GIF (deterministic palette, 1-bit alpha, loop or play-once) | Animated GIF composited to full RGBA8 frames with timing and loop metadata (Background/Previous/Keep disposal, partial frames, transparency) | `codec gif`, `codec convert` (first-frame input), `codec frames` (all frames), `codec probe` | `.gif` (animated, loop infinite) | `gif` (animated frames/timing when multi-frame; still image otherwise) |
| WebP | Lossless VP8L still, lossy still (quality 1..=100, alpha lossless), lossless/lossy animated WebP | Still or every animated frame with millisecond delays and loop count; opaque RGB expands to alpha 255 | `codec webp` (still lossy/lossless, animation, still decode), `codec convert`, `codec frames` (all frames), `codec probe` | `.webp` (single-frame lossless still) | `webp` (animated frames/timing when multi-frame; still image otherwise) |
| JPEG | Baseline still JPEG encode (quality 1..=100, CLI default 85), alpha dropped | Still JPEG to RGBA8: grayscale L8, RGB24, CMYK/YCCK (Adobe APP14), 12/16-bit lossless grayscale (L12/L16 scaled to 8-bit) | `codec jpeg`, `codec convert`, `codec frames` (one PNG frame), `codec probe` | `.jpg` / `.jpeg` (single frame) | `jpg`, `jpeg` (still image) |
| BMP | Deterministic uncompressed 32-bit BGRA `BITMAPV4HEADER` with RGBA masks preserving alpha | Uncompressed 8-bit palette, 16-bit 555/565, 24-bit BGR, 32-bit BGRA/BGRX; bottom-up/top-down; BI_RGB/BI_BITFIELDS/V4/V5 alpha masks | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `bmp` (still image) |
| DDS | Deterministic uncompressed A8R8G8B8 (R `0x00FF0000`, G `0x0000FF00`, B `0x000000FF`, A `0xFF000000`), 32-bit BGRA pixels, `DDSD_PITCH = width*4`, mip count 1, `DDSCAPS_TEXTURE`; straight alpha preserved | Legacy uncompressed `DDPF_RGB` 8/16/24/32-bit contiguous masks (A8R8G8B8, X8R8G8B8, A8B8G8R8, X8B8G8R8, R8G8B8, B8G8R8, R5G6B5, A1R5G5B5, X1R5G5B5, A4R4G4B4, X4R4G4B4, generic masks), L8 opaque gray, A8 `[0,0,0,a]`; DXT1/BC1 (4 bpp incl. 1-bit transparent mode), DXT3/BC2 (explicit 4-bit alpha), DXT5/BC3 (interpolated alpha), ATI1/BC4U (BC4 UNORM single channel R, G/B=0, A=255), ATI2/BC5U (R/G, B=0, A=255); DX10 R8G8B8A8/B8G8R8A8/B8G8R8X8 UNORM/SRGB, BC1/BC2/BC3 UNORM/SRGB, BC4_UNORM (80), BC5_UNORM (83), BC6H_UF16 (95), BC6H_SF16 (96), BC7_UNORM (98), BC7_UNORM_SRGB (99); BC7 all 8 BPTC modes to straight-alpha RGBA8 (reserved all-zero mode transparent black; DX10 OPAQUE forces alpha 255), BC6H all 14 endpoint modes to opaque RGBA8 via bounded half-float linear-to-sRGB conversion (clamp <=0/NaN to 0, >=1/infinity to 255; reserved modes opaque black); top-level mip only; strict block bounds + odd-size crop; signed BC4S/BC4_SNORM/BC5_SNORM, cubemaps/volume/arrays/DX10 1D/3D/premultiplied/other formats unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (`video_pixel_format`/`video_bits_per_pixel`/`image_compression`), engine image asset | - (not a render output) | `dds` (still image) |
| KTX2 | Deterministic uncompressed `VK_FORMAT_R8G8B8A8_UNORM` (37), `typeSize` 1, levelCount 1, no supercompression/KVD/SGD, 92-byte Khronos basic DFD (RGBSDA, BT709 primaries, LINEAR transfer, straight alpha, 4 samples), RGBA8 straight pixels, top mip only | Uncompressed (`supercompressionScheme` 0) 2D single-face non-array non-3D textures (`pixelDepth` 0, `layerCount` 0, `faceCount` 1), `typeSize` 1, `vkFormat`: R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB (37/43), B8G8R8A8_UNORM/SRGB (44/50), BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134), BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141), BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146), ETC2_R8G8B8_UNORM/SRGB (147/148), ETC2_R8G8B8A8_UNORM/SRGB (151/152); validated 12-byte identifier/80-byte header/level index/KVD/DFD (BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 models, 4x4x1 blocks, 64-bit samples for BC1A/BC3/BC4/BC5 and ETC2 RGB/EAC alpha+color, BC6H channel-0 sample FLOAT qualifier 0x80 with range 0..=0x3F800000 for UFLOAT or FLOAT|SIGNED 0xC0 with range 0xBF800000..=0x3F800000 for SFLOAT, BC7 channel-0 sample with no qualifier and range 0..=UINT32_MAX, block-aligned level size, SRGB transfer + LINEAR alpha qualifiers on alpha-carrying formats); ETC2 decodes ETC1 individual/differential plus ETC2 T/H/planar blocks with opaque alpha (RGB) or straight EAC alpha (RGBA); straight alpha (BC7/ETC2 RGBA) / opaque alpha (BC6H/ETC2 RGB); level 0 only; partial-block crop for non-multiple-of-4 sizes; BasisLZ/Zstandard/ZLIB/vendor supercompression, vkFormat 0/other (BC4_SNORM/BC5_SNORM/BC2/ETC2 punchthrough 149/150/EAC_R11 153/154/EAC_R11G11 155/156/ASTC), premultiplied alpha, 1D/3D/array/cubemaps unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (adds `image_vk_format`/`image_type_size`/`image_mip_levels`/`video_pixel_format`/`image_compression`), engine image asset | - (not a render output) | `ktx2` (still image) |
| TGA | Deterministic uncompressed top-left 24-bit BGR (opaque frames) or 32-bit BGRA with 8 alpha bits (non-opaque frames, alpha preserved); `encode_tga_rle` writes deterministic RLE true-color with the same rule | Uncompressed/RLE true-color (24-bit BGR, 32-bit BGRA), 8-bit grayscale, 8-bit color-mapped (24/32-bit palette entries, color map origin); left/right and top/bottom origins normalized | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `tga` (still image) |
| ICO | Deterministic single-entry PNG-compressed 32-bit RGBA8 ICO (sides 1..=256, alpha preserved) | ICO (type 1) multi-entry: embedded PNG or uncompressed BITMAPINFOHEADER DIB (1/4/8-bit palette, 24-bit BGR, 32-bit BGRA with AND mask); deterministic selection: largest area, highest depth (PNG = 32), lowest index; unknown container types typed unsupported | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `ico` (still image) |
| CUR | Deterministic single-entry PNG-compressed 32-bit RGBA8 CUR (sides 1..=256, alpha preserved, hotspot x,y validated inside the image; CLI `--hotspot x,y` default 0,0) | CUR (type 2) multi-entry sharing the ICO parser: embedded PNG or uncompressed BITMAPINFOHEADER DIB (1/4/8/24/32-bit, optional AND mask); entry hotspot x/y parsed and validated inside each entry image, then ignored for selection/rendering (not exposed in probe); deterministic selection: largest area, highest depth (PNG = 32), lowest index | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset (`.cur`, `image_cur`) | - (not a render output) | `cur` (still image) |
| XBM (X BitMap) | Deterministic `ninocut` XBM (`static unsigned char ninocut_bits[]`): bit 1 for alpha >= 128, bit 0 for alpha < 128; RGB discarded | Strict 7-bit ASCII C text: `#define <name>_width W` / `_height H`, optional bounds-validated `_x_hot`/`_y_hot`, `static [unsigned] char <name>_bits[] = { ... };` with hex/octal/decimal 0..=255 bytes, C comments/whitespace, exact `ceil(width/8)*height` byte count; MSB-first padded rows (padding bits ignored); bit 1 = opaque black, bit 0 = transparent | `codec convert`, `codec frames` (one frame), `codec probe` (`xbm`, `image_bits_per_channel: 1`, `image_color_type: blackandwhite_alpha`, `image_channels: 1`), engine image asset (`.xbm`, `image_xbm`) | - (not a render output) | `xbm` (still image) |
| XPM3 (X PixMap) | Deterministic `ninocut` XPM3: unique colors in first-appearance order (<=65,536), minimal 1..=4 char symbols over a 92-char printable ASCII alphabet excluding quote/backslash, `#rrggbb` opaque / `#rrggbbaa` non-opaque (lossless RGBA8 roundtrip) | Strict 7-bit ASCII C string array: optional comments, `static [const] char *name[] = { ... };`, printable-ASCII C escapes/octal/hex, `W H N C` (1..=65,536 colors, 1..=4 char symbols), exactly N color lines (keys c/m/s/g/g4; rendered color priority c,m,g,g4; s ignored) with `#RGB` (nibble*17), `#RRGGBB`, `#RRGGBBAA` straight alpha, `None`/`background` transparent black, exactly H rows of `W*C` bytes; XPMEXT/other named colors/other hex lengths typed unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (`xpm`, `image_bits_per_channel: 8`, `image_color_type: rgba`, `image_channels: 4`), engine image asset (`.xpm`, `image_xpm`) | - (not a render output) | `xpm` (still image) |
| PCX (ZSoft) | Deterministic PCX v5 24-bit RGB (encoding 1 RLE, 8 bits per pixel, 3 planes, even-rounded `bytes_per_line` with zero padding on odd widths, `0xC0` RLE escapes for runs/bytes >= `0xC0`, alpha dropped opaque) | Strict 128-byte header (manufacturer `0x0A`, versions 0/2/3/4/5, encoding 0 raw or 1 byte-run RLE, bits_per_pixel 1/2/4/8, planes 1..=4, inclusive `xmin/ymin/xmax/ymax` bounds with nonzero origins, `bytes_per_line >= ceil(width*bpp/8)`, hres/vres/palette_info/screen/reserved ignored); 1/2/4-bit indexed 16-color (`bpp*planes <= 4`, header 16-entry RGB palette, plane 0 = least-significant index bits, MSB-first rows with ignored padding), 8-bit 1-plane 256-color indexed (exact trailing `0x0C` + 768-byte VGA palette), 8-bit 3-plane RGB opaque, 8-bit 4-plane straight RGBA; strict per-plane-row RLE (counts 1..=63, no zero count/overrun/cross-plane runs), trailing bytes rejected except exact VGA palette; unsupported layouts (8-bit 2 planes, low-bitplane >4 index bits), bpp>8/planes>4, and limits typed unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (`pcx`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`), engine image asset (`.pcx`, `image_pcx`) | - (not a render output) | `pcx` (still image) |
| Sun Raster (`.ras`/`.sun`) | Deterministic uncompressed RT_STANDARD (type 1) 24-bit BGR, maptype 0, big-endian 32-byte header with exact length, 16-bit row padding with zero byte on odd widths, alpha dropped opaque | Big-endian 32-byte header (magic `0x59a66a95`, width, height, depth 1/8/24/32, length, type, maptype, maplength); types 0 RT_OLD and 1 RT_STANDARD raw BGR, 2 RT_BYTE_ENCODED continuous byte-run RLE (`0x80 0x00` = literal `0x80`; `0x80 count value` with count 1..=255 repeats value `count+1` times; runs may cross padded rows; strict no overrun/trailing), 3 RT_FORMAT_RGB raw RGB for 24/32-bit; types 4 TIFF, 5 IFF, 0xFFFF experimental, and other types typed unsupported; maptype 0 none (depth 1 MSB-first 0 black/1 white, depth 8 grayscale, depth 24/32 truecolor), maptype 1 equal-RGB three planes in R/G/B plane order (depth 1 exact 2 entries/maplength 6, depth 8 1..=256 entries indexed, out-of-range index decode, truecolor colormap unsupported), maptype 2 raw/unknown unsupported, other maptypes decode; rows 16-bit padded; depth 32 leading pad ignored with opaque alpha 255; raw exact bytes with header length 0 or exact, RLE nonzero exact length, malformed/truncated/trailing decode | `codec convert`, `codec frames` (one frame), `codec probe` (`sunraster`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`, `video_bits_per_pixel`), engine image asset (`.ras`/`.sun`, `image_sunraster`) | - (not a render output) | `sunraster` (still image) |
| SGI RGB (`.sgi`/`.rgb`/`.bw`/`.rgba`) | Deterministic verbatim (storage 0) bpc=1 dimension 3 zsize=3 8-bit R/G/B planar bottom-to-top, 512-byte big-endian header (magic 474, pixmin 0, pixmax 255, zeroed dummy/imagename/colormap), no row padding, alpha dropped opaque; encode targets `.sgi`/`.rgb` | Strict 512-byte big-endian header (magic 474, storage 0/1, bpc 1 only with bpc=2 16-bit typed unsupported, dimension 1/2/3 validated against zsize 1..=4, colormap 0 normal only, pixmin/pixmax/dummy/imagename ignored); 16,384 side, 64 Mi px, 256 Mi input/output; planar bottom-to-top no-padding rows (SGI lower-left origin); zsize 1 grayscale opaque, zsize 2 on dimension 3 grayscale+straight alpha, zsize 3 RGB opaque, zsize 4 straight RGBA; verbatim exact `width*height*zsize` bytes; RLE per-scanline STARTTAB/LENGTHTAB absolute file offsets (nonzero ranges after tables inside file, no trailing bytes after furthest end; arbitrary/shared/non-monotonic rows accepted), strict per-row packets (`0x00` terminator, high-bit literals 1..=127, low-bit runs 1..=127, `0x80` zero-count rejected, exact width, no truncation/overrun/trailing); malformed/truncated/trailing/invalid-combo decode, bpc=2/zsize>4/colormap 1..=3/limits unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (`sgi`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`, `video_bits_per_pixel`), engine image asset (`.sgi`/`.rgb`/`.bw`/`.rgba`, `image_sgi`) | - (not a render output) | `sgi`, `rgb`, `bw`, `rgba` (still image) |
| XWD (X Window Dump, `.xwd`) | Deterministic big-endian v7 header with `byte_order` 0 (LSBFirst 32-bit pixel words), ZPixmap TrueColor 32 bpp (depth 24), masks red `0x00FF0000`/green `0x0000FF00`/blue `0x000000FF`, bitmap_unit/pad 32, `bytes_per_line` width*4, window name `NinoCut\0` (`header_size` 108), B/G/R/0 bytes dropping alpha opaque | Strict big-endian 100-byte XWDFileHeader v7 (`byte_order` at byte offset 28 only selects 0 LSBFirst / 1 MSBFirst pixel data word and bit order; other values are typed decode errors), `header_size` >= 100 within input (window name bytes ignored), big-endian XWDColor table plus exact image data length (no truncation/overrun/trailing); ZPixmap 1/8/16/24/32-bit TrueColor contiguous nonzero non-overlapping masks within depth scaled to 8 bits; optional TrueColor XWDColor table (up to 65,536 big-endian entries, flags 0x07, pad 0) accepted and ignored for pixel extraction; 1/8-bit indexed PseudoColor/StaticColor XWDColor tables (up to 256 entries, big-endian, unique in-range pixels, flags 0x07, pad 0, high-byte 16-bit RGB); grayscale StaticGray/GrayScale optional table or 1/8/16-bit ramp; XYBitmap 1-bit single plane; XYPixmap 1-bit MSB-first planes depth 1..=32 interpreted as truecolor/indexed/grayscale; XY formats use Xlib `xoffset`, `bitmap_unit` (8/16/32, <= `bitmap_pad`), `bitmap_bit_order`, and `byte_order` unit normalization; `bytes_per_line` >= XCreateImage rounded stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored); xoffset <= window_width, bits_per_rgb 1..=16, colormap_entries <= 65,536; DirectColor/unsupported formats/bpp/visuals, indexed/grayscale tables > 256 entries, TrueColor tables > 65,536 entries, and >8-bit grayscale color tables typed unsupported; output opaque straight RGBA8 alpha 255 | `codec convert`, `codec frames` (one frame), `codec probe` (`xwd`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`, `video_bits_per_pixel`), engine image asset (`.xwd`, `image_xwd`) | - (not a render output) | `xwd` (still image) |
| DPX (Digital Picture Exchange, `.dpx`) | Deterministic big-endian (`SDPX`) V2.0 single-element 10-bit RGB, image offset 2048, generic header 1664, industry 384, user 0, ditto key 1, encryption key 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, descriptor 50, packing 1 (filled Method A), encoding 0 (raw), orientation 0, `(R<<22)|(G<<12)|(B<<2)` big-endian words with bits 1..0 zero, alpha dropped opaque, exact 8-bit roundtrip | Big-endian `SDPX` or little-endian `XPDS` 768-byte file header + 640-byte image header at offset 768: V1.0/V2.0 version, generic size >= 1408, generic+industry+user bounds within input, image data offset >= header end and inside input, encryption key 0/0xFFFFFFFF only, metadata/transfer/colorimetric/data-sign/reference fields ignored safely; single element (0 decode, >1 unsupported), orientation 0 only (1..=7 unsupported, >7 decode), bounds 16,384 side/64 Mi px/256 MiB input/output/image data; descriptors 6 Luma (opaque gray), 50 RGB (opaque), 51 RGBA straight alpha, 52 ABGR -> RGBA; bit sizes 8/10/16; 8/16-bit packing 0 contiguous rows with header-endian 16-bit samples; 10-bit packing 0 packed LSB-first 32-bit words per-row word-aligned, packing 1 filled Method A (3 samples/word bits 31..22,21..12,11..2; bits 1..0 ignored), packing 2 filled Method B (bits 29..20,19..10,9..0; bits 31..30 ignored); 10/16-bit round-to-nearest scaling to 8 bits (`(v*255+511)/1023`, `(v*255+32767)/65535`), straight RGBA8 opaque alpha when absent; encoding 1 RLE/other typed unsupported; element data_offset 0/0xFFFFFFFF or equal file offset; eol/eoa padding validated in exact input span and ignored (0xFFFFFFFF = 0), truncation/trailing/offset mismatch decode | `codec convert`, `codec frames` (one frame), `codec probe` (`dpx`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`, `video_bits_per_pixel`), engine image asset (`.dpx`, `image_dpx`) | - (not a render output) | `dpx` (still image) |
| Cineon (Kodak `.cin`) | Deterministic big-endian V4.5 single image at offset 2048 (generic 1024/industry 1024/user 0, zeroed metadata, orientation 0, 3 channels metric 0 descriptors 1/2/3 with 10-bit matching width/height, interleave 0, packing 5, sign/sense 0, reference high data 1023/quantity 2.048, zero padding), `(R<<22)|(G<<12)|(B<<2)` big-endian 10-bit words from `(v*1023+127)/255`, alpha dropped opaque, exact 8-bit RGB roundtrip | Strict big-endian 1024-byte generic header magic `0x802A5FD7`, generic >=1024, generic+industry+user header lengths bounds-checked inside input, image-data offset >= header end and within input, metadata/channel metric+descriptor/printing-density vs Rec709 hints/chromaticity/gamma/origination/industry/user ignored safely; orientation 0 only (1..=7 unsupported, >7 decode), exactly 3-channel RGB, all channels 10-bit (other bit sizes unsupported) with matching width/height, interleave 0, packing 5, unsigned positive sense only, single still image; bounds 16,384 side/64 Mi px/256 MiB input/output/working; each big-endian 32-bit word holds R bits 31..22, G bits 21..12, B bits 11..2 with bits 1..0 ignored (row payload width*4 bytes); end-of-line padding after each row and end-of-image padding after the last row validated in the exact span and ignored (`0xFFFFFFFF` = 0); truncation/trailing/offset errors typed decode; no log-to-linear conversion, 10-bit code values scale via `(v*255+511)/1023` to opaque RGBA8 | `codec convert`, `codec frames` (one frame), `codec probe` (`cineon`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`, `video_bits_per_pixel`), engine image asset (`.cin`, `image_cineon`) | - (not a render output) | `cin` (still image) |
| EMF (Windows Enhanced Metafile, `.emf`) | Deterministic little-endian 108-byte EmfMetafileHeaderExtension2 + one EMR_STRETCHDIBITS (40-byte BITMAPINFOHEADER, bottom-up 32-bit BI_RGB BGRA bits, alpha dropped opaque) + 20-byte EMR_EOF; exact 8-bit RGB roundtrip | Strict little-endian record stream: first EMR_HEADER 88/100/108+ bytes multiple of 4 with signature `0x464D4520`, version `0x10000`, exact nBytes/nRecords, reserved 0, positive bounds/frame, bounded non-overlapping description/pixel-format ranges; records 4-byte aligned >=8 bytes, mandatory last EMR_EOF with exact SizeLast and no trailing bytes; canvas from rclBounds origin/dimensions; raster subset EMR_BITBLT 76, EMR_STRETCHBLT 77, EMR_SETDIBITSTODEVICE 80 (signed source/destination rectangle, unsigned iStartScan/cScans, lower-left source mapping, effective-band clipping, full or band-only BitsSrc, validated no-draw no-ops), EMR_STRETCHDIBITS 81, EMR_ALPHABLEND 114 (AC_SRC_OVER, AlphaFormat 0 or 1) composited onto opaque white RGBA8, SRCCOPY and identity transform only, bounded DIB 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, mirroring/nearest-neighbor/clipping; other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster typed unsupported; bounds 16,384 side/64 Mi px/256 MiB input/output/working and a cumulative clipped destination-pixel work budget of 4×64 Mi = 268,435,456 pixels (`MAX_EMF_COMPOSITE_PIXELS`, checked before compositing) | `codec convert`, `codec frames` (one frame), `codec probe` (`emf`, `image_bits_per_channel: 8`, `image_channels: 4`, `image_color_type: rgba`, `image_compression: metafile`, `video_bits_per_pixel: 32`), engine image asset (`.emf`, `image_emf`) | - (not a render output) | `emf` (still image) |
| WMF (Windows Metafile, `.wmf`) | Deterministic little-endian 22-byte placeable header (0,0,w,h, Inch 1440, XOR checksum) + 18-byte standard header + one META_STRETCHDIB (0x0F43, SRCCOPY, 40-byte BITMAPINFOHEADER, bottom-up 32-bit BI_RGB BGRA bits, alpha dropped opaque) + 6-byte META_EOF; exact 8-bit RGB roundtrip | Strict little-endian stream: optional validated 22-byte placeable header (key `0x9AC6CDD7`, reserved 0, XOR checksum, positive bbox); 18-byte standard header (type 1/2, 9 words, version `0x0300`; `0x0100` unsupported, exact 32-bit word count matching remaining bytes, MaxRecord >=3 words within record area); 16-bit word-size records >=3 words with low-byte function, mandatory last META_EOF `0x0000` size 3 words with no trailing bytes; canvas from placeable bbox or max positive destination extents; raster subset META_DIBBITBLT 0x40 (high byte 9), META_DIBSTRETCHBLT 0x41 (high byte 11), META_SETDIBTODEV 0x33 (signed source/destination and width/height, unsigned StartScan/ScanCount, lower-left source mapping, effective-band clipping, full or band-only packed DIB bits, validated no-draw no-ops), META_STRETCHDIB 0x43 composited onto opaque white RGBA8, SRCCOPY and DIB_RGB_COLORS only, packed DIB consuming payload with <=1 zero pad, 1/4/8/16/24/32-bit BI_RGB/BI_BITFIELDS, mirroring/nearest-neighbor/clipping; probe validates the header, records, raster plans, packed-DIB payloads, readable source pixels and work budget; without-bitmap blits/other records/ROPs/usage/compressed DIBs/no-raster typed unsupported; bounds 16,384 side/64 Mi px/256 MiB input/output/working and a cumulative clipped destination-pixel work budget of 4×64 Mi = 268,435,456 pixels (`MAX_WMF_COMPOSITE_PIXELS`, checked before compositing) | `codec convert`, `codec frames` (one frame), `codec probe` (`wmf`, `image_bits_per_channel: 8`, `image_channels: 4`, `image_color_type: rgba`, `image_compression: metafile`, `video_bits_per_pixel: 32`), engine image asset (`.wmf`, `image_wmf`) | - (not a render output) | `wmf` (still image) |
| PICT (Apple QuickDraw, `.pict`/`.pct`) | Deterministic 512-byte-padded PICT v2, big-endian picture size/frame, 72 dpi extended-v2 `HeaderOp` (`0xFFFE`), one `DirectBitsRect` 32-bit PixMap packType 4 (planar PackBits R/G/B, rowBytes = max(4*width, 8), alpha dropped opaque), word padding and `EndOfPicture`; encode width <= 4095 due to the 14-bit rowBytes field | Accepts 512-byte-padded, 4-byte `PICT`-prefixed, and trimmed records; big-endian `picSize`/`picFrame` (ignored size, positive frame within 16,384 side/64 Mi pixels); canonical v2 stanza `0011 02FF 0C00` + 24-byte `HeaderOp` (`0xFFFE`/`0xFFFF`) and v1 `11 01` (plus padded `00 11 01` form); word-aligned v2 / byte-aligned v1 NOP, Clip, Version, HeaderOp, Short/LongComment, EndOfPicture, BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn; white opaque RGBA8 canvas with `picFrame` clipping, srcRect crop, dstRect placement/scaling, Clip and transient region masks (QuickDraw inversion decoding); 1-bit BitMap (0 white/1 black), indexed 1/2/4/8-bit PixMap with value/position-keyed RGB16 ColorTable (missing entries black), DirectBits 16/24/32-bit packTypes 0/1/2/3/4 (raw RGB555, raw XRGB/ARGB straight alpha, raw 24-bit RGB, PackBits16 RGB555, planar PackBits RGB/ARGB); 1-byte PackBits row prefix when rowBytes <= 250 else 2-byte; strict header/frame/rowBytes/reserved-bit/RLE/region/truncation/trailing/payload validation; unsupported opcodes (JPEG/QuickTime, text/font, vector/pattern) and layouts typed unsupported | `codec convert`, `codec frames` (one frame), `codec probe` (`pict`, `image_bits_per_channel`, `image_channels`, `image_color_type`, `image_compression`), engine image asset (`.pict`/`.pct`, `image_pict`) | - (not a render output) | `pict` (still image) |
| TIFF | Deterministic single-page little-endian uncompressed baseline RGBA8 strip preserving alpha | First page of 8-bit grayscale (BlackIsZero/WhiteIsZero -> opaque gray RGBA), RGB (opaque alpha 255), RGBA (straight alpha preserved); chunky; uncompressed, Deflate (8/0x80B2), LZW | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `tif`, `tiff` (still image) |
| OpenEXR (HDR) | Deterministic single-part uncompressed scanline 32-bit float RGBA preserving linear HDR values; `encode_exr_rgba8` linearizes sRGB RGB8 and stores alpha as `a/255` | Single-part scanline and single-resolution tiled; half/float R/G/B + optional A or single Y -> linear f32 RGBA; uncompressed, RLE, ZIP1, ZIP16, PIZ; RGBA8 conversion clamps linear RGB [0,1], applies sRGB OETF, clamps alpha linearly (no premultiply) | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `exr` (still image, RGBA8 conversion) |
| Radiance HDR | Deterministic `#?RADIANCE` `FORMAT=32-bit_rle_rgbe` `-Y H +X W`; new-style RLE widths 8..=32767, raw RGBE narrower; `encode_hdr_rgba8` linearizes sRGB RGB8; alpha discarded | `#?RADIANCE`/`#?RGBE`, `FORMAT=32-bit_rle_rgbe` or `32-bit_rle_xyze`, signed X/Y resolution tokens in either order; new-style RLE and old-style/raw fallback; RGBE/XYZE -> linear f32 RGBA (alpha 1.0); RGBA8 clamps RGB + sRGB OETF; EXPOSURE/COLORCORR ignored | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `hdr`, `pic` (still image, RGBA8 conversion) |
| ICNS | Deterministic single-entry PNG-bearing `.icns` for square RGBA8 sides 16/32/64/128/256/512/1024 -> `icp4`/`icp5`/`icp6`/`ic07`/`ic08`/`ic09`/`ic10`, alpha preserved via PNG | Big-endian `icns` container; PNG entries `icp4`..`ic14`; legacy PNG/ARGB (`ic04`/`ic05` ARGB marker + 4 RLE channels), PNG/RGB RLE (`is32`/`il32`/`ih32`/`it32`; `icp4`/`icp5` legacy RGB), raw masks `s8mk`/`l8mk`/`h8mk`/`t8mk`; selection largest area, highest bit depth (PNG/ARGB=32, RGB=24), lowest index; JPEG 2000 and metadata types typed unsupported | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `icns` (still image, RGBA8 conversion) |
| AVIF | Deterministic single-still AVIF (`ftyp` avif/mif1/miaf + `meta` + `mdat`): 8-bit 4:2:0 BT.709 limited primary via `rav1e` still-picture/reduced header, optional full-range monochrome alpha auxiliary item when any alpha != 255; quality 1..=100 (CLI default 80) | Single primary `av01` still item plus optional alpha auxiliary item (`auxC` `urn:mpeg:mpegB:cicp:systems:auxiliary:alpha`); parses `ftyp`/`meta`/`hdlr`/`pitm`/`iloc`/`iinf`/`infe`/`iprp`/`ipco`/`ipma` and `mdat`; 8-bit 4:2:0 with `colr` nclx BT.709/BT.601 limited/full range (default BT.709 limited); `rav1d` decode via isolated FFI adapter (I420 color, I400 alpha) | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset | - (not a render output) | `avif` (still image, RGBA8 output) |
| HEIF/HEIC | Deterministic opaque single-still HEIF/HEIC (`ftyp` heic/mif1 + `meta` + `mdat`) via existing HEVC Main 8-bit 4:2:0 encoder (BT.709 limited, quality 1..=100, CLI default 80); non-opaque alpha rejected typed unsupported | Single primary `hvc1`/`hev1` still item with `hvcC`/`ispe`/optional `pixi`/optional `colr` nclx; parses `ftyp` brands heic/heix/hevc/hevx/mif1/msf1, `meta`/`hdlr`/`pitm`/`iloc` v0-2/`iinf`/`infe` v2-3/`iprp`/`ipco`/`ipma` and `mdat`; 8-bit 4:2:0 Main HEVC reconstructed as Annex-B from `hvcC` + item extents; `colr` nclx BT.709/BT.601 limited/full range (default BT.709 limited); alpha auxiliary items, sequences (`moov`/`avis`), grid/derived, 10-bit/HDR/multilayer, ICC, `idat`/external refs unsupported | `codec convert`, `codec frames` (one frame), `codec probe`, engine image asset (`.heic` `image_heic`, `.heif` `image_heif`) | - (not a render output) | `heic`, `heif` (still image, RGBA8 output) |
| QOI | Deterministic standard QOI (`qoif`): header colorspace 0 (sRGB), channels 3 when all alpha=255 else 4, 64-entry index + RUN/INDEX/DIFF/LUMA/RGB/RGBA chunks, exact 8-byte end marker; lossless straight-alpha RGBA8 roundtrip | Strict 14-byte header (BE width/height, channels 3|4, colorspace 0 sRGB|1 linear), all QOI chunks, bounds/truncation/run-overflow/end-marker/trailing checks; output straight-alpha RGBA8 (colorspace reported, no color conversion) | `codec convert`, `codec frames` (one frame), `codec probe` (adds `image_channels`/`image_colorspace`), engine image asset (`.qoi` `image_qoi`) | - (not a render output) | `qoi` (still image, RGBA8) |
| JPEG XL (`.jxl`) | - (decode-only v1; no encoder) | Pure-Rust `jxl-oxide` 0.12.6 (`default-features = false`: no rayon/threads/CMS/C/FFI): bare JPEG XL codestream (`ff 0a`) or JXL box container (12-byte signature box + boxes); keyframe 0/first displayed frame only with later frames/timing ignored; color requested as sRGB via built-in enum conversions; orientation applied; grayscale/RGB expanded to opaque RGBA8; first alpha extra channel preserved as straight alpha (associated/premultiplied alpha un-premultiplied); extra channels after the first alpha (including spot colors) ignored; CMYK (Black extra channel), CMS-required colour/ICC conversions, unsupported colour encodings, and resource limits typed `unsupported`; malformed/truncated/bad-box input and missing frame 0 typed `decode` | `codec convert` (source `.jxl` only; `.jxl` target rejected), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (adds `image_bits_per_channel`/`image_color_type`/`image_channels`/`image_colorspace`), engine image asset (`.jxl` `image_jxl`) | - (not a render output) | `jxl` (still image, RGBA8; decode-only) |
| JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`) | Deterministic lossless JP2 (`.jp2`) or raw J2K (`.j2k`/`.j2c`) via pure-Rust `oxideav-jpeg2000` 0.0.22: reversible 5-3 wavelet, MCT auto (on for 3/4 components), 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP, no tiles/precincts/HT; RGBA input preserves the 4th channel as straight alpha; `.jph` is decode-only and rejected as a target | Pure-Rust `oxideav-jpeg2000` 0.0.22 (`default-features = false`, zero dependencies): raw Annex A codestreams (`ff 4f ff 51` SOC+SIZ) and JP2/JPH files (12-byte Signature box `00 00 00 0c 'jP  ' 0d 0a 87 0a`); frame 0 of the single codestream only; lossless reversible 5-3 and lossy irreversible 9-7 (HTJ2K/JPH streams accepted when the crate decodes them); gray/RGB/YCbCr/RGBA/palette to straight-alpha RGBA8 (1-16-bit samples scaled with rounding, JP2 opacity alpha preserved straight, premultiplied alpha un-premultiplied); strict decode rejects trailing bytes after EOC and JP2 `ihdr`/`SIZ` mismatch; malformed/truncated/bad-box input typed `decode`; signed samples, mixed precision, >16-bit, unsupported layouts/coding tools and limits typed `unsupported` | `codec convert` (source/target `.jp2`/`.j2k`/`.j2c`; `.jph` source only, target rejected), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (label `jpeg2000`, adds `image_bits_per_channel`/`image_color_type`/`image_channels`/`image_colorspace`), engine image assets (`.jp2`/`.j2k`/`.j2c`/`.jph`, kind `image_jpeg2000`) | - (not a render output) | `jp2`, `j2k`, `j2c`, `jph` (still image, RGBA8; `.jph` decode-only) |
| Netpbm (PNM/PAM) | Deterministic binary PPM P6 RGB8 MAXVAL 255; alpha dropped to opaque | ASCII P1/P2/P3 and binary P4/P5/P6 PBM/PGM/PPM plus P7 PAM (MAXVAL 1..=255 scaled; BLACKANDWHITE/GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA; P4 row padding; comments/whitespace; straight RGBA8 output; >255/16-bit typed unsupported) | `codec convert`, `codec frames` (one frame), `codec probe` (label `netpbm`, adds `image_channels`), engine image assets (`.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam`, kind `image_netpbm`) | - (not a render output) | `pnm`, `ppm`, `pgm`, `pbm`, `pam` (still image, RGBA8) |
| PSD | Deterministic minimal PSD v1 RGB8/RGBA8: version 1, depth 8, color mode 3 RGB, empty color mode/resources/layer sections, Raw compression, planar channels (3 when all alpha=255, 4 with straight alpha otherwise); lossless RGBA8 roundtrip | PSD v1 composite decode: strict 8BPS header (version 1 only; PSB v2 typed unsupported; zero reserved bytes; 1..=56 channels; 8/16-bit depth; RGB/Grayscale/CMYK modes; bitmap/indexed/duotone/Lab/multichannel typed unsupported), bounds-validated skipped color mode/resources/layer-and-mask sections (flattened composite only), Raw (0) and PackBits RLE (1) channel-planar data with strict row-table/row/overflow/trailing checks (ZIP/other typed unsupported), 16-bit high-byte normalization, straight-alpha RGBA8 output, exact-alpha channel convention (RGB 4, grayscale 2, CMYK 5; extra channels ignored opaque), naive CMYK-to-RGB | `codec convert`, `codec frames` (one frame), `codec probe` (label `psd`, adds `image_channels`/`image_color_mode`/`image_compression`), engine image asset (`.psd`, kind `image_psd`) | - (not a render output) | `psd` (still image, RGBA8) |
| WAV / RF64 | Canonical PCM16 RIFF/WAVE, 1-8 channels; `codec flac` writes PCM WAV 8/16/24/32-bit and `codec alac` writes PCM WAV 16/24-bit; library `encode_wav_float`/`encode_wav_float32`/`encode_wav_float64` writes tag-3 IEEE float32/64 | Canonical/chunked RIFF/WAVE PCM 8/16/24/32-bit (8-bit unsigned), IEEE float32/64 (tag 3), WAVE_FORMAT_EXTENSIBLE (tag 0xFFFE with PCM/float GUID, validated channel mask, container-width valid bits), and RF64/ds64; bounded 256 MiB/64M samples; float decode to extended PCM clamps [-1,1], scales by 2^31, rounds half away from zero | `audio synth`, `audio analyze`, `audio compose`, `audio master`, `audio effect`, `codec mp3/flac/ogg/heaac/convert` input/output, render `--audio` input | - | `wav` (audio) |
| AIFF / AIFC | AIFF big-endian PCM and AIFC `NONE`/`sowt`, 8/16/24/32-bit, 1-8 channels, 8-192 kHz, exact 80-bit extended sample rate | AIFF/AIFC `NONE`/`sowt` PCM to extended audio; malformed FORM/COMM/SSND rejected typed | `codec convert` (`.aiff`/`.aif`/`.aifc`), `codec probe`, `audio analyze`, `audio master`, `audio effect`, timeline audio | - | `aiff`, `aif`, `aifc` (audio) |
| CAF | Canonical little-endian CAF version 1 lpcm: signed integer 8/16/24/32-bit preserving samples; library `encode_caf_float`/`encode_caf_float32`/`encode_caf_float64` writes normalized IEEE float32/64 | CAF version 1 lpcm: signed integer 8/16/24/32-bit (8-bit signed) and IEEE float32/64, big or little endian, 1-8 channels, 32-byte desc, data edit count ignored; unknown chunks ignored; bytes/frames-per-packet, sample rate, chunk sizes/truncation validated; bounded 256 MiB/64M samples | `codec convert` (source/target `.caf`), `codec probe`, `audio analyze`, `audio master`, `audio effect`, timeline audio, asset import | - | `caf` (audio) |
| AC-3 (Dolby Digital, `.ac3`) | - (decode-only v1; no encoder) | Raw AC-3 syncframes (`0x0B77`, bsid 8..=10): 48/44.1/32 kHz plus half/quarter-rate bsid 9/10 variants (8-48 kHz), all layouts mono through 5.1 (1+1, 1/0, 2/0, 3/0, 2/1, 3/1, 2/2, 3/2 with/without LFE) in WAV/SMPTE order (L R C LFE Ls Rs) without downmix; strict syncword/header/frame-length walk, deterministic decoder from pure-Rust `filmcraft-ac3` 0.9.0, PCM16 `round(sample*32768)` clamped; no CRC check, no dynamic-range/dialnorm compression, no transient pre-noise processing, no encoder | `codec convert` (source `.ac3` only; `.ac3` target rejected decode-only), `codec probe` (container `ac3`, `audio_codec: ac3`), `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`.ac3`, kind `audio_ac3`); `codec frames` rejects | - | `ac3` (audio) |
| E-AC-3 (Dolby Digital Plus, `.ec3`) | - (decode-only v1; no encoder) | Raw E-AC-3 syncframes (`0x0B77`, bsid 11..=16): 48/44.1/32 kHz plus reduced 24/22.05/16 kHz (`fscod=3`), 1/2/3/6 blocks per syncframe, all layouts mono through 5.1 in WAV/SMPTE order without downmix, spectral extension, frame-based exponent strategies, deterministic decoder from pure-Rust `filmcraft-ac3` 0.9.0; independent primary substream 0 only (dependent substreams and further programs validated and skipped; 7.1 decodes as its 5.1 core); adaptive hybrid transform, enhanced coupling, and reserved stream type 3 typed `unsupported`; no CRC check, no dynamic-range/dialnorm compression, no transient pre-noise processing, no encoder | `codec convert` (source `.ec3` only; `.ec3` target rejected decode-only), `codec probe` (container `eac3`, `audio_codec: eac3`), `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`.ec3`, kind `audio_eac3`); `codec frames` rejects | - | `ec3` (audio) |
| WavPack (`.wv`) | - (decode-only v1; no encoder) | Raw WavPack v5 blocks (`wvpk`, block version `0x402..=0x410`, mono/stereo, 16/24/32-bit integer PCM and 32-bit float) decoded by pure-Rust `wavicle` 0.1.0 to deterministic PCM16 (16-bit exact, 24-bit `>>8`, 32-bit `>>16`, float `round(x*32768)` clamped with non-finite rejected); strict block/sub-block/contiguity/CRC/magnitude/declared-total validation; `ID_SAMPLE_RATE` custom rates; hybrid/lossy, DSD, `.wvc`/shaping metadata, >2 channels, pre-4.0 versions, 8-bit integer/non-32-bit float typed `unsupported`; malformed/truncated/overrun/no-audio/trailing typed `decode`; limits <=256 MiB coded, <=64M PCM samples, <=1M blocks | `codec convert` (source `.wv` only; `.wv` target rejected decode-only), `codec probe` (container `wavpack`, `audio_codec: wavpack`, bits, sample rate, channels, frames, duration), `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`.wv`, kind `audio_wavpack`); `codec frames` rejects | - | `wv` (audio) |
| MP3 (MPEG Layer III) | CBR PCM16 mono/stereo (32-320 kbps requested) and VBR (LAME quality 0..=9) with LAME/Info or Xing tag frame | MP3 including ID3v2-prefixed streams to PCM16; gapless delay/padding trimming when a valid LAME/Info/Xing tag is present | `codec mp3`, `codec convert`, `codec probe`, `audio analyze`, `audio master` | - | `mp3` (audio) |
| FLAC | Legacy PCM16 mono/stereo 8-96 kHz; extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz | Legacy PCM16 mono/stereo 8-96 kHz; extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz | `codec flac`, `codec convert`, `codec probe`, `audio analyze`, `audio master`, `audio effect` | - | `flac` (audio) |
| Ogg Opus | Deterministic pure-Rust Ogg page muxer + Opus encode at 48 kHz, 1-8 channels (mapping family 0 mono/stereo, family 1 multichannel), library quality 0..=100 (CLI 1..=100 default 80) | Pure-Rust Ogg Opus decode (pre-skip, mapping family 0/1 1-8 channels, nonstandard family-1 layouts via multistream decoder, bounded samples) | `codec ogg`, `codec convert`, `codec probe`, `audio analyze`, `audio master` | - | `ogg`, `opus` (audio) |
| Opus in MP4/M4A | Deterministic pure-Rust Opus-in-ISO-BMFF v1: audio-only `.m4a` (`M4A `/`isom`/`mp42` `ftyp`) or `.mp4` (`isom`/`isom`/`mp41`), `Opus` sample entry + exactly one version-0 `dOps` OpusSpecificBox (big-endian pre-skip 120/input rate/channels/output gain 0/mapping family 0/1), one 20 ms Opus packet per MP4 sample, `stts` durations 960 with trimmed final sample, 48000 media timescale, `mdhd` duration = pre-skip + exact input frames, no edit list; 48 kHz PCM16 1-8 channels, library quality 0..=100 (CLI 1..=100 default 80) | Bounded decode via reconstructed `OpusHead` and existing Opus decoder with pre-skip/trailing trim, mapping family 0/1 1-8 channels incl. nonstandard family-1 layouts; strict sample-entry/dOps/timescale/stts/duration/chunk validation; rejects encryption and fragmented MP4 | `codec convert --codec opus` (`.m4a`/`.mp4`), `codec probe` (container `mp4`, `audio_codec: opus`), `codec convert`/decode, `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`audio_m4a`) | - (audio-only mux; no video+Opus MP4) | `m4a`, `mp4` (audio; labels `opus-m4a`/`opus-mp4`) |
| Ogg Vorbis | Pure-Rust Vorbis encode (mono/stereo, 8-192 kHz, quality 0..=100, CLI 1..=100 default 80) | Pure-Rust Symphonia decode to PCM16, 1-8 channels at source rate, gapless trim, bounded | `codec ogg` (`--codec vorbis` encode or Ogg -> WAV decode), `codec convert`, `codec probe`, `audio analyze`, `audio master` | - | `ogg` (audio) |
| Ogg FLAC | Deterministic Ogg FLAC mapping version 1.0: 51-byte identification header (`0x7F "FLAC"` major 1 minor 0, header-packet count 1, `"fLaC"`, STREAMINFO) alone on the 79-byte BOS page, `VORBIS_COMMENT` metadata packet (vendor `NinoCut`), one native FLAC frame per packet, cumulative sample granules, EOS; legacy PCM16 mono/stereo 8-96 kHz plus extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz via `encode_ogg_flac_extended` | Validates mapping version, first-page shape, metadata block types/lengths (first metadata packet must be `VORBIS_COMMENT`; known/unknown blocks skipped bounded), STREAMINFO consistency/totals, one complete frame per packet with CRC-8/CRC-16, frame sequence, granule/EOS and STREAMINFO totals, page sequence/CRC/BOS/EOS, Ogg/FLAC limits; reconstructs native FLAC for the existing FLAC decoder; legacy PCM16 mono/stereo 8-96 kHz wrapper plus extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz | `codec ogg --codec flac` (`.ogg`/`.oga`), `codec ogg` auto-detect decode, `codec convert` (`ogg-flac`), `codec probe` (container `ogg`, `audio_codec: flac`), `audio analyze`, `audio master`, timeline audio/asset import | - | `ogg`, `oga` (audio) |
| FLAC in MP4/M4A | Deterministic pure-Rust FLAC-in-ISO-BMFF 0.0.4: audio-only `.m4a` (`M4A `/`isom`/`mp42` `ftyp`) or `.mp4` (`isom`/`isom`/`mp41`), `soun` track, `fLaC` sample entry with `channelcount`/`samplesize`/16.16 `samplerate` normalized per spec, one version-0 `dfLa` FullBox carrying a last-flagged STREAMINFO block, one FLAC frame per MP4 sample in `mdat`, `stsc`/`stco`/`stsz` sample tables, per-frame `stts` block-size durations, no `stss`; legacy PCM16 mono/stereo 8-96 kHz wrappers plus extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz via `encode_flac_m4a_extended`/`encode_flac_mp4_extended` | Validates `fLaC` sample entry fields against STREAMINFO, exactly one version-0 `dfLa` (first metadata block STREAMINFO 34 bytes, last-flag terminator, additional metadata blocks bounds-validated/preserved, optional leading `fLaC` marker tolerated), one complete FLAC frame per MP4 sample with sync/CRC-8/CRC-16/frame sequence, STREAMINFO totals, and existing bounded FLAC decoder; rejects malformed/truncated input (`decode`), unsupported dfLa versions/profiles/encrypted or other sample entries/caps (`unsupported`); legacy PCM16 wrapper plus extended 8/16/24/32-bit, 1-8 channels, 8-192 kHz | `codec convert --codec flac` (`.m4a`/`.mp4` output, `flac-m4a`/`flac-mp4`), `codec flac` WAV <-> `.m4a`/`.mp4`, `codec probe` (container `mp4`, `audio_codec: flac`, additive `audio_bits_per_sample`), `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`audio_m4a`) | - (audio-only mux; decoder reads `fLaC` tracks in MP4/M4A) | `m4a`, `mp4` (audio) |
| ALAC in MP4/M4A | Deterministic pure-Rust ALAC-in-ISO-BMFF: audio-only `.m4a` (`M4A `/`isom`/`mp42` `ftyp`) or `.mp4` (`isom`/`isom`/`mp41`), `soun` track, `alac` sample entry carrying an `alac` magic-cookie child atom (36-byte version-0 flags-0 FullBox wrapping the 24-byte `ALACSpecificConfig`), one ALAC frame per MP4 sample in `mdat`, `stsc`/`stco`/`stsz` sample tables, per-frame `stts` durations, no `stss`; deterministic encoder emits SCE/CPE elements with order-31 first-order predictor, Rice/escape residuals, per-frame compressed-or-verbatim choice and END tag; mono/stereo 16/24-bit 8-192 kHz via `encode_alac_m4a_extended`/`encode_alac_mp4_extended` (legacy `encode_alac_m4a`/`decode_alac_m4a` PCM16 mono/stereo 8-96 kHz wrappers) | Validates magic-cookie fields (`compatibleVersion`=0, 16/24-bit, mono/stereo, 8000..=192000 Hz, `pb`/`mb`/`kb`, `maxRun`, `maxFrameBytes`, `avgBitRate`), sample entry fields against the cookie, exactly one version-0 flags-0 `alac` cookie (28-byte body), one ALAC frame per MP4 sample with element tags SCE/CPE/END, per-channel predictors (orders 0..=31, prediction_type 15), Rice history/escape, zero runs, stereo decorrelation, 16/24-bit extra bits, and bounded sample/byte limits; rejects malformed/truncated input (`decode`), unsupported cookies/profiles/encrypted or other sample entries/caps (`unsupported`) | `codec convert --codec alac` (`.m4a`/`.mp4` output, `alac-m4a`/`alac-mp4`), `codec alac` WAV <-> `.m4a`/`.mp4`, `codec probe` (container `mp4`, `audio_codec: alac`, additive `audio_bits_per_sample`), `audio analyze`, `audio master`, `audio effect`, timeline audio/asset import (`audio_m4a`) | - (audio-only mux; decoder reads `alac` tracks in MP4/M4A) | `m4a`, `mp4` (audio) |
| HE-AAC v1 ADTS / M4A / MP4 | HE-AAC v1 (AAC-LC core + SBR), mono/stereo, 8-192 kbps (CLI default 96), SBR rates 16-96 kHz subject to `oxideav-aac` SBR band tables; ADTS (implicit SBR) and ISO BMFF `.m4a`/H.264/HEVC/AV1 `.mp4` (explicit hierarchical SBR AudioSpecificConfig AOT 5 in `mp4a`/`esds`) | HE-AAC v1 ADTS/M4A/MP4 to PCM16 at SBR output rate/channels, all decoded frames (no gapless edit list/trim); MP4 `mp4a` also accepts AAC-LC | `codec heaac`, `codec h264/hevc/av1 --audio-codec heaac`, `render --audio-codec heaac`, `codec convert` (`.aac`/`.m4a`), `codec probe`, `audio analyze`, `audio master` | `.mp4` with `--audio-codec heaac` | - (not an engine asset extension) |
| AVI | MJPEG video with optional PCM16 audio | MJPEG frames and optional PCM16 audio | `codec avi`, `codec frames` (`--audio WAV`), `codec probe` | - | `avi` (video) |
| MP4 | Native MJPEG/PCM16 MP4, H.264 (Constrained Baseline) with PCM16/AAC-LC/HE-AAC v1 audio, HEVC (`hvc1`/`hvcC`) with optional PCM16/AAC-LC/HE-AAC v1 audio, AV1 (`av01`/`av1C` + `colr` nclx, 8-bit 4:2:0 Main profile 0) with optional PCM16/AAC-LC/HE-AAC v1 audio, and audio-only FLAC-in-MP4/M4A (`fLaC`/`dfLa`) or ALAC-in-MP4/M4A (`alac` sample entry + `alac` magic cookie) | MJPEG/H.264/HEVC/AV1 frames and PCM16/AAC-LC/HE-AAC v1 audio; `fLaC` tracks decode through `decode_m4a` wrapper PCM16 mono/stereo 8-96 kHz or `decode_flac_m4a_extended` for all FLAC profiles; `alac` tracks decode through `decode_m4a` wrapper PCM16 mono/stereo 8-96 kHz or `decode_alac_m4a_extended` for all ALAC profiles | `codec mp4`, `codec h264`, `codec hevc`, `codec av1`, `codec frames`, `codec probe` | `.mp4` (H.264 default, HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1`) | `mp4` (video) |
| MPEG-TS | Deterministic ISO/IEC 13818-1 transport stream (188-byte packets): PAT/PMT (H.264 0x1B, HEVC 0x24, AAC ADTS 0x0F), PCR in video adaptation fields, PES PTS, one video access unit and one ADTS frame per PES, per-PID continuity counters; H.264/HEVC Annex-B video with optional AAC-LC or HE-AAC v1 ADTS audio | Strict sync 0x47, packet/adaptation/continuity, PAT/PMT CRC32, PES length/PTS and bounded reassembly validation; H.264/HEVC Annex-B frames and AAC-LC/HE-AAC v1 ADTS audio decode | `codec h264`/`codec hevc` (`.ts`), `codec frames` (`--audio WAV`), `codec probe`, `codec convert` (audio), `codec capabilities` | - (not a render output) | `ts` (video; asset kind `video_mpegts`) |
| FLV | Deterministic FLV version 1: strict 9-byte header (signature `FLV`, version 1, audio/video flags, data offset 9), PreviousTagSize0, optional deterministic onMetaData AMF0 script tag (duration, width, height, framerate, video/audio codec IDs/rates, sizes, filesize), AVC codec id 7 (AVCPacketType 0 `avcC` sequence header, one 4-byte length-prefixed AVCC access unit per video tag, AVCPacketType 2 end-of-sequence), AAC codec id 10 (AACPacketType 0 AudioSpecificConfig, raw AAC-LC or HE-AAC v1 access units); H.264 Constrained Baseline 8-bit video with optional AAC-LC/HE-AAC v1 audio; one frame/access unit per tag | Strict header/flags/data offset/PreviousTagSize0, tag size/timestamp/stream id 0/PreviousTagSize validation, bounded AMF0 onMetaData parsing/skip, avcC SPS/PPS validation, AVCC NAL length validation, AAC AudioSpecificConfig AAC-LC/HE-AAC v1 validation; H.264 frames and PCM16 AAC-LC/HE-AAC v1 audio decode; rejects VP6/VP8/VP9/AV1/Sorenson/MP3/Nellymoser/Speex, encrypted metadata, composition-time offsets, subtitles | `codec h264` (`.flv`), `codec frames` (`--audio WAV`), `codec probe`, `codec convert` (audio), `codec capabilities` | - (not a render output) | `flv` (video; asset kind `video_flv`) |
| WebM | Deterministic in-repo EBML WebM with VP9 (`V_VP9`) or AV1 (`V_AV1` + required `av1C` `CodecPrivate` derived from the encoded sequence header) video and optional Opus audio (silent VP9/AV1 supported) | VP9 or AV1 frames (AV1 8-bit 4:2:0 Main profile 0, non-monochrome) and Opus/PCM16 audio from the same subset; `av1C` marker/version/reserved/profile/level/tier/bit-depth/subsampling/configOBUs validated | `codec webm --video-codec vp9|av1`, `codec av1` (.webm silent, .ivf, .mp4, or .mkv), `codec frames`, `codec probe`, `render .webm --video-codec av1` | `.webm` (VP9 default or `--video-codec av1`) | `webm` (video) |
| Matroska (MKV) | Deterministic in-repo EBML Matroska (`DocType "matroska"`): `V_MPEG4/ISO/AVC` (H.264 Constrained Baseline 8-bit 4:2:0 `avcC`), `V_MPEGH/ISO/HEVC` (HEVC Main 8-bit 4:2:0 `hvcC`), `V_AV1` (8-bit 4:2:0 Main `av1C`), or `V_VP9`; optional `A_AAC` (AAC-LC or HE-AAC v1 raw `AudioSpecificConfig`), `A_OPUS` (48 kHz mono/stereo `OpusHead`, `CodecDelay`, `SeekPreRoll`, final `DiscardPadding`), or `A_FLAC` (raw 34-byte STREAMINFO `CodecPrivate`, lossless PCM16 mono/stereo 8-96 kHz wrapper) | Strict bounded demux of external Matroska: TrackEntry/CodecPrivate validation (avcC/hvcC/av1C/OpusHead/AudioSpecificConfig/STREAMINFO including STREAMINFO metadata-block/`fLaC`/dfLa-style FLAC CodecPrivate), known/unknown-size Segment/Cluster, one frame per SimpleBlock/BlockGroup, parent CRC-32 value validation, bounded unknown-element skipping; rejects lacing, invisible/discardable/reserved block flags, ContentEncodings/encryption, BlockAdditions/CodecState/Slices/SilentTracks, multiple video/audio tracks, subtitles/other track types, unknown codecs (DTS etc), HE-AAC v2/PS and malformed/truncated EBML with typed errors; no chapters/attachments interpretation | `codec mkv --video-codec h264|hevc|av1|vp9 [--audio WAV --audio-codec aac|heaac|opus|flac]`, `codec h264|hevc|av1` (`.mkv` output), `codec frames` (`--audio WAV`), `codec probe` (format `matroska`), `codec convert` (audio), `.mkv` scene/timeline assets (kind `video_mkv`), `render .mkv --video-codec h264|hevc|av1|vp9 --audio-codec auto|aac|heaac|opus|flac` | `.mkv` (H.264 default or `--video-codec hevc|av1|vp9`) | `mkv` (video; asset kind `video_mkv`) |

| VP8 IVF | Raw VP8 packets in standard IVF (BT.709 limited 4:2:0, opaque) | VP8 IVF to RGBA8 at IVF visible dimensions | `codec vp8`, `codec frames`, `codec probe`, engine video asset decode | `.ivf` (silent VP8; `--video-codec vp8`) | `ivf` (video; VP8/AV1 detected) |
| AV1 IVF | `rav1e` pure-Rust AV1 8-bit 4:2:0 IVF (opaque, single-threaded low-latency) | `rav1d` pure-Rust AV1 decode via isolated FFI adapter (8-bit 4:2:0) | `codec av1`, `codec frames`, `codec probe`, engine video asset decode | `.ivf` with `--video-codec av1` (silent AV1) | `ivf` (video; VP8/AV1 detected) |
| H.264 Annex-B | Pure-Rust H.264 Constrained Baseline 8-bit 4:2:0 Annex-B elementary stream (SPS/PPS prepended, VUI timing, odd-dimension SEI) | Pure-Rust H.264 Annex-B decode | `codec h264` (.h264 output), `codec frames`, `codec probe`, engine video asset decode | - (raw write via `codec h264` .h264 output) | `h264` (video) |
| HEVC Annex-B / MP4 | Pure-Rust HEVC Main-profile 8-bit 4:2:0 Annex-B elementary stream or `hvc1`/`hev1` MP4 with out-of-band `hvcC` (VPS/SPS/PPS) and optional PCM16/AAC-LC/HE-AAC v1 audio | Pure-Rust HEVC Annex-B or MP4 decode (reconstructs Annex-B from `hvcC` + length-prefixed samples) | `codec hevc`, `codec frames`, `codec probe`, engine video asset decode | `.hevc` (silent HEVC Annex-B), `.mp4` with `--video-codec hevc` | `hevc`, `h265`, `mp4` (video) |
| ProRes MOV | QuickTime MOV with one ProRes video track (Proxy/LT/422/422HQ/4444/4444XQ; 4444 profiles preserve alpha) and optional one PCM16 little-endian audio track (`soun`, 1-8 channels, 8000..=192000 Hz) | ProRes MOV video track to RGBA8 and optional PCM16 audio to `AudioBuffer` (extended API) | `codec prores` (`--audio WAV`), `codec frames` (`--audio WAV`), `codec probe`, `codec convert` (audio), `audio analyze`, engine video/timeline audio decode | `.mov` (ProRes 422 HQ, optional PCM16 audio) | `mov` (video; asset kind `video_mov`) |
| DNx MOV | QuickTime MOV with one `AVdn` DNxHD/DNxHR video track (encoder profiles `lb`/`sq`/`hq` 8-bit 4:2:2, `hqx` 10-bit 4:2:2, `444` 10-bit 4:4:4 RGB; opaque) and optional one PCM16 little-endian audio track (`soun`, 1-8 channels, 8000..=192000 Hz) | `AVdn`/`AVdh` DNx MOV video track decoded to straight-alpha RGBA8 (all `filmcraft-dnx` DNxHD/DNxHR CIDs 1235..=1260 and 1270..=1274: 8/10/12-bit 4:2:0/4:2:2/4:4:4, YCbCr/RGB, field-coded interlaced, alpha; BT.709 or BT.2020 matrix) and optional PCM16 audio to `AudioBuffer` | `codec dnx` (`--audio WAV`), `codec frames` (`--audio WAV`), `codec probe`, `codec convert` (audio), `audio analyze`, engine video/timeline audio decode | - (render `.mov` remains ProRes 422 HQ; DNx MOV is written by `codec dnx`) | `mov` (video; asset kind `video_mov`) |
| MXF | SMPTE ST 377-1 MXF written by `codec mxf`: OP1a frame-wrapped VC-3 (DNxHD/DNxHR) picture with optional Broadcast Wave PCM16 audio (1-8 channels, 8000..=192000 Hz), or `--op-atom` single-essence clip-wrapped VC-3 picture (no audio). Encoder profiles `lb`/`sq`/`hq`/`hqx`/`444` match DNx MOV (opaque, same width/limit rules) | Frame-wrapped OP1a and clip-wrapped OP-Atom VC-3 (DNxHD CIDs 1235..=1260, DNxHR CIDs 1270..=1274, all `filmcraft-mxf`/`filmcraft-dnx` VC-3 formats) in presentation order to straight RGBA8, plus PCM wave/AES3 (ST 331) sound to interleaved PCM16 `AudioBuffer`; unsupported picture/sound essence typed `unsupported` | `codec mxf` (optional `--audio WAV --audio-codec pcm`), `codec frames` (optional `--audio WAV`), `codec probe`, `codec convert` (audio), `audio analyze`, engine `.mxf` video/timeline audio decode | - (render outputs stay ProRes `.mov`/etc.; MXF is written by `codec mxf`, not render) | `mxf` (video; asset kind `video_mxf`) |
| APV | Raw Advanced Professional Video (RFC 9924) written by `codec apv`: 32-bit big-endian `au_size`-prefixed Access Units produced deterministically (single-threaded, BT.709 limited-range RGBA8 -> Y'CbCr) via pure-Rust `filmcraft-apv` 0.9.0 `encode_raw_au`; profiles `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10` (default `422-10`, aliases `APV 422-10`/`p422-10`/numeric `profile_idc` accepted), optional fixed `--qp` 0..=63 (10-bit) or 0..=75 (12-bit); 4:2:2 requires even width, 444/4444/400 accept any width, alpha is carried by 4444 profiles and dropped opaque by non-alpha profiles; `--fps` and audio flags rejected typed `invalid_argument` | `au_size`-prefixed Access Unit sequences (RFC 9924 Appendix A) or a single direct `aPv1` Access Unit; bounded Access Unit/PBU structure (<=4096 PBUs/AU) with strict trailing-data rejection; `profile_idc` 33/44/55/66/77/88/99 profile/chroma/bit-depth conformance; deterministic single-threaded decode to straight RGBA8 with BT.709/BT.2020 limited/full-range handling, 10/12-bit -> 8-bit rounding, limited-range 4:0:0 expansion, and straight alpha from 4444 alpha PBUs; unsupported profile/chroma/depth/dimensions/limits typed `unsupported`, malformed/truncated/trailing typed `decode` | `codec apv` (optional `--profile`, `--qp`), `codec frames` (no audio), `codec probe` (format/container `apv`, `video_codec: apv`, `frame_rate: null`), engine/timeline `.apv` video assets (`video_apv`), native scene/reference video decode; `codec convert`, `audio analyze`, and `codec frames --audio` reject APV as video-only | - (not a render output extension; raw video-only, no container muxing, no frame-rate metadata) | `apv` (video; asset kind `video_apv`) |
| MPEG-2 video | - (decode-only v1; no MPEG encoder or container muxing) | Raw MPEG-2 video elementary stream (ITU-T H.262) detected by start-code validated sequence header followed by a sequence extension; 4:2:0 and 4:2:2 chroma, progressive/interlaced frame and field pictures, field-pair weaving, B-frame display order, repeat_first_field metadata without duplication, quantiser matrices, rational frame_rate incl. extensions; deterministic single-threaded straight opaque RGBA8 with limited-range integer BT.601/BT.709 (MPEG-2 matrix_coefficients 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at >=720 lines and BT.601 below), nearest-neighbour chroma upsampling, odd-dimension cropping; 4:4:4 chroma/dimensions/frame-count/decoded-RGBA limits typed `unsupported`, malformed/truncated/corrupt input typed `decode` | `codec probe` (format/container `mpeg2video`, `video_codec: mpeg2video`), `codec frames` (no audio), engine/timeline `.m2v`/`.mpv` video assets (`video_mpeg2`), native scene/reference video decode; `codec convert`, `audio analyze`, and `codec frames --audio` reject MPEG video as video-only | - (not a render output extension; raw video-only elementary stream, no audio, no container muxing) | `mpeg2video` (video; asset kind `video_mpeg2`) |
| MPEG-1 video | - (decode-only v1; no MPEG encoder or container muxing) | Raw MPEG-1 video elementary stream (ISO/IEC 11172-2) detected by start-code validated sequence header without sequence extension; 4:2:0 chroma, I/P/B/D pictures in display order, odd-dimension cropping, rational frame_rate, deterministic single-threaded straight opaque RGBA8 with limited-range integer BT.601 and nearest-neighbour chroma upsampling; dimensions/frame-count/decoded-RGBA limits typed `unsupported`, malformed/truncated/corrupt input typed `decode` | `codec probe` (format/container `mpeg1video`, `video_codec: mpeg1video`), `codec frames` (no audio), engine/timeline `.m1v`/`.mpv` video assets (`video_mpeg1`), native scene/reference video decode; `codec convert`, `audio analyze`, and `codec frames --audio` reject MPEG video as video-only | - (not a render output extension; raw video-only elementary stream, no audio, no container muxing) | `mpeg1video` (video; asset kind `video_mpeg1`) |
| Ogg Theora | Ogg Theora `.ogv`, 8-bit 4:2:0 (opaque) | Ogg Theora 4:2:0 to RGBA8; other pixel formats typed unsupported | `codec theora`, `codec frames`, `codec probe`, engine video asset decode | `.ogv` (silent Ogg Theora) | `ogv` (video) |

Other containers are reported by `codec probe` as `unknown` and rejected by
decoders and `codec convert` with typed errors (never a silent format change).
Unknown Ogg codecs return typed `unsupported`.

### Remaining unsupported items

- **Hardware codecs (remaining limits).** The default build keeps deterministic
  pure-Rust software codecs. On Windows an optional `windows-media-foundation`
  backend probes hardware-only H.264 and HEVC decoder/encoder MFTs
  (`MFT_ENUM_FLAG_HARDWARE`, software MFTs are never counted), and implements
  H.264/HEVC decode/encode with safe software fallback on any MF failure; real
  hardware execution requires a Windows machine with a hardware H.264/HEVC MFT
  and is not exercised on hosted CI.
  Linux has only the unavailable platform placeholder; AV1/VP9/audio
  hardware codecs are not wired yet. `codec hardware` /
  `codec capabilities.hardware_acceleration` report the deterministic probe
  result (`available: false`, `supported: false` in CI without hardware MFTs,
  reason, `backends` array with `id/name/platform/codecs/available/probe_detail`,
  `software_codecs` list, and the compile-time `HardwareBackend` extension
  point). No hardware acceleration is faked; see "Codec capabilities and
  hardware report".
- **PNG 16-bit (remaining limits):** `encode_png`/`decode_png` remain RGBA8;
  `decode_png` normalizes 16-bit samples to their high byte (no rounding).
  `decode_png16`/`decode_png_hdr` accept only 16-bit grayscale, grayscale+alpha,
  RGB, and RGBA (non-interlaced or Adam7; first frame only); 1/2/4/8-bit and
  indexed inputs return typed `unsupported`, malformed/truncated input `decode`.
  `Png16Frame`/`encode_png16` preserve straight-alpha sRGB-encoded RGBA16
  samples exactly and always write deterministic 16-bit RGBA (color type 6).
  PNG 16-bit samples are interpreted as sRGB-encoded sRGB primaries; embedded
  iCCP/sRGB/gAMA/cHRM profiles are not applied (no CMS conversion).
  `decode_png_hdr`/`encode_png_hdr` convert with the standard sRGB EOTF/OETF;
  `encode_png_hdr` clamps linear RGB to [0,1] (NaN/negative -> 0, >=1/+inf ->
  65535), clamps alpha linearly without premultiplication, and clips highlights
  above linear 1.0 (no compressive tone mapping). 16-bit PNG is
  display-referred sRGB-encoded data, not scene-linear HDR storage. Bounds:
  input/output <=256 MiB, side <=16,384 px, pixels <=64 Mi, png-crate
  intermediate buffers <=64 MiB; RGBA16 output/input <=256 MiB (<=33,554,432
  px) and linear HdrFrame output/input <=256 MiB (<=16,777,216 px). `codec
  frames` and engine PNG assets normalize 16-bit PNG to RGBA8 (high byte);
  APNG 16-bit animation is not supported (APNG remains RGBA8).
- **TIFF/OpenEXR (remaining limits):** TIFF decodes only the first page,
  chunky 8-bit grayscale/RGB/RGBA, and uncompressed/Deflate/LZW (PackBits,
  JPEG, Fax, ZSTD, WebP, planar storage, 16/32/64-bit or float samples and
  palette/CMYK/YCbCr return typed `unsupported`); TIFF encode is uncompressed
  RGBA8 baseline. OpenEXR decodes only single-part, single-resolution
  scanline or tiled images with half/float RGB(+A) or single Y channels and
  uncompressed/RLE/ZIP1/ZIP16/PIZ (B44/B44A/DWA/PXR24/HTJ2K, U32 channels,
  subsampling, mip/rip maps, multipart/multi-layer, deep data, and extra or
  mixed channels return typed `unsupported`); RGBA8 conversion clips HDR
  highlights above linear 1.0 to white (no compressive tone curve). Both are
  bounded to 16384 px per side, 64 Mi pixels, 256 MiB input, and 256 MiB
  output/decoded buffers; the EXR linear RGBA f32 working buffer is 16 bytes
  per pixel, so its 256 MiB output bound caps HDR decode/encode at 16,777,216
  pixels.
- **Radiance HDR/ICNS (remaining limits):** Radiance HDR decodes only
  `32-bit_rle_rgbe`/`32-bit_rle_xyze` (other `FORMAT=` values are typed
  `unsupported`); metadata such as `EXPOSURE`/`COLORCORR` is ignored, RGBE
  encode is 8-bit-mantissa quantized and stores no alpha, and XYZE is decoded
  only (encode writes RGBE). ICNS rejects JPEG 2000 payloads and unsupported
  entry types (including metadata `TOC `/`icnV`/`name`) with typed
  `unsupported`; encode supports only the seven PNG-bearing square sides
  listed above. Both are bounded to 16,384 px per side, 64 Mi pixels, 256 MiB
  input/output and RGBA8 buffers; HDR's linear RGBA f32 working buffer caps
  HDR decode/encode at 16,777,216 pixels.
- **AVIF (remaining limits):** still `avif` files with one primary `av01`
  item only. Animated AVIF sequences (`avis` brand or `moov` tracks),
  HEIF/HEIC brands (handled by the separate HEIF/HEIC codec), 10/12-bit (`av1C` high bit depth or `pixi` != 8),
  HDR transfer/primaries (PQ/HLG, BT.2020), 4:2:2/4:4:4/identity matrix,
  monochrome/grayscale primary items, grid/overlay/derived items, essential
  unknown properties, external data references, `idat` construction,
  multiple alpha items, and malformed/truncated/trailing/out-of-mdat extents
  return typed `unsupported`/`decode` errors. `colr` nclx SDR BT.709/BT.601
  limited/full range is honored for primary images (default BT.709 limited);
  ICC/`prof`/`rICC` colour boxes are `unsupported`. AVIF is a still-image
  input/convert/asset format, not an animated format or render output.
- **HEIF/HEIC (remaining limits):** one primary `hvc1` or `hev1` still item
  only (8-bit 4:2:0 Main profile via the existing HEVC decoder; parameter sets
  may be in `hvcC` or, for `hev1`, in-band). `ftyp` accepts heic/heix/hevc/
  hevx/mif1/msf1 brands, but HEIF image sequences/tracks (`moov`), fragmented
  `moof`, `avis` animation brands, grid/overlay/derived items, alpha
  auxiliary items (monochrome HEVC is unsupported; encode also rejects any
  non-opaque alpha), 10-bit/HDR/Main 10/multilayer profiles, non-4:2:0 chroma,
  ICC/`prof`/`rICC`, unknown essential properties, external data references,
  and `idat` storage return typed `unsupported`; malformed/truncated/trailing/
  out-of-mdat data returns typed `decode`. `colr` nclx SDR BT.709/BT.601
  limited/full range is honored for the 4:2:0 conversion (default BT.709
  limited); encode always writes BT.709 limited. Probe reports container/format
  `heif`, `video_codec` `heif`, `image_bits_per_channel: 8`,
  `video_pixel_format: yuv420p`, dimensions, and `frame_count: 1`. HEIF/HEIC is
  a still-image input/convert/asset format, not an animated format or render
  output.
- **QOI (remaining limits):** one still image per file. Decode requires the
  `qoif` magic, positive dimensions, channels 3 or 4, colorspace 0 or 1, valid
  chunk payloads, runs that do not exceed the pixel count, and exactly the
  8-byte end marker with no trailing bytes; malformed/truncated input is
  `decode`. Output is straight-alpha RGBA8; channels=3 files decode opaque
  through their RGB opcodes (non-opaque alpha in a 3-channel stream is
  `decode`), and colorspace 1 (`linear`) is reported by probe
  as `image_colorspace: linear` without changing pixel values. Encode is
  deterministic standard QOI (colorspace 0 `srgb`, channels 3 for opaque or
  4 when any alpha != 255) and is lossless for RGBA8. Bounded to 16,384 px per
  side, 64 Mi pixels, and 256 MiB input/output (encoded output is checked
  incrementally); limits are typed `unsupported`. Not an animated format or
  render output.
- **JPEG XL (remaining limits):** decode-only v1 using pure-Rust `jxl-oxide`
  0.12.6 built with default features disabled (no rayon/threads, no C, no
  CMS, no FFI). Input may be a bare JPEG XL codestream (`ff 0a`) or a JPEG XL
  ISO BMFF box container (12-byte signature box). Only keyframe 0 (the first
  displayed frame) is decoded; animated inputs ignore later frames and timing.
  Color is requested as sRGB and converted with jxl-oxide's built-in enum
  colour conversions; files whose colour metadata requires an external
  CMS/ICC transform, unsupported colour encodings, CMYK files (Black extra
  channel), and resource limits return typed `unsupported`; malformed/
  truncated/box-invalid input, a truncated header, and input missing frame 0
  return typed `decode`. Orientation metadata is applied by the decoder, so
  output and probe dimensions are the orientation-applied size. Grayscale and
  RGB images expand to opaque RGBA8; the first alpha extra channel is
  preserved as straight alpha (associated/premultiplied alpha is
  un-premultiplied; alpha <= 0 yields zero color), and extra channels other
  than the first alpha (including spot colors) are ignored. There is no
  encoder: `.jxl` is not a `codec convert` target and not a render output
  extension. Probe reports container/format/codec `jxl`, orientation-applied
  dimensions, `image_bits_per_channel` (source header bits per sample),
  `image_color_type`, `image_channels`, `image_colorspace`, and `frame_count:
  1` for still inputs (omitted for animated inputs). Bounded to 16,384 px per
  side, 64 Mi pixels, 256 MiB input/output, and a 512 MiB `jxl-oxide` working
  allocation tracker limit (`MAX_JXL_WORKING_BYTES`); limits are typed
  `unsupported`. Not an animated format or render output.
- **JPEG 2000 (remaining limits):** decode + deterministic lossless encode v1
  via pure-Rust `oxideav-jpeg2000` 0.0.22 (`default-features = false`,
  zero dependencies beyond itself). Decode accepts raw Annex A codestreams
  (`ff 4f ff 51` SOC+SIZ, `.j2k`/`.j2c`) and JP2/JPH files (12-byte signature
  box `00 00 00 0c 'jP  ' 0d 0a 87 0a`), decodes frame 0 of the single
  codestream, and converts to straight-alpha RGBA8 (gray/RGB expanded opaque,
  `Ya`/`RGBA` preserve straight alpha, JP2 palette expanded, JP2 premultiplied
  opacity un-premultiplied, YCbCr converted with the signalled H.273 matrix/
  range or sYCC BT.601 full range when unspecified, 1-16-bit samples scaled
  with `(v*255 + max/2)/max`). Lossless reversible 5-3 and lossy irreversible
  9-7 streams decode; HTJ2K/JPH streams are accepted when the underlying
  decoder decodes them. Strict mode rejects trailing bytes after EOC and a
  JP2 `ihdr` whose geometry/component count disagrees with `SIZ` (typed
  `decode`); malformed/truncated/bad-box input is typed `decode`; signed
  samples, mixed component precisions, >16-bit samples, unsupported component
  layouts, unimplemented coding tools, and limits are typed `unsupported`.
  Encode uses `EncodeOptions::default()` (reversible 5-3, MCT auto-enabled for
  3/4 components, 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP,
  single tile, serial) and is deterministic and lossless for RGBA8: `.jp2`
  writes the JP2 container (sRGB colour signalling + opacity channel
  definition), `.j2k`/`.j2c` write a bare codestream (`Container::J2k`).
  `.jph` is decode-only: the v1 encoder never signals HTJ2K, so `.jph` output
  targets are rejected. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB
  input/output, and a 512 MiB decoder working-set cap
  (`MAX_JPEG2000_WORKING_BYTES`); limits are typed `unsupported`. Probe
  reports container/format/codec `jpeg2000`, `has_video: true`,
  `frame_count: 1`, `image_bits_per_channel` (SIZ precision), `image_channels`
  (component count), `image_color_type`, and `image_colorspace`. Not a render
  output extension.
- **Netpbm (remaining limits):** one still image per file (ASCII P1-P3,
  binary P4-P6, PAM P7). MAXVAL 1..=255 is supported with deterministic
  scaling `(value*255 + maxval/2)/maxval`; MAXVAL >255 (16-bit) returns typed
  `unsupported`. P1/P4 and PAM BLACKANDWHITE/BLACKANDWHITE_ALPHA use 1=black,
  0=white; P4 rows are MSB-first padded to whole bytes with padding ignored;
  PAM supports BLACKANDWHITE/GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/
  RGB_ALPHA (a missing TUPLTYPE is inferred from DEPTH 1/2/3/4), rejects
  unknown tuple types typed `unsupported`, and requires MAXVAL 1 for
  BLACKANDWHITE types. Output is straight-alpha RGBA8 (PAM alpha scaled from
  MAXVAL, never premultiplied). Comments/whitespace are accepted in headers and
  ASCII rasters; binary rasters must match the expected byte length exactly
  (truncation/trailing data is `decode`). Encode always writes deterministic
  binary PPM P6 RGB8 MAXVAL 255 and drops alpha. Probe reports container/
  format/codec label `netpbm`, dimensions, `image_bits_per_channel: 8`,
  source `image_channels` (1/2/3/4), and `image_color_type`
  (`blackandwhite`/`grayscale`/`rgb`/`blackandwhite_alpha`/
  `grayscale_alpha`/`rgba`). Bounded to 16,384 px per side, 64 Mi pixels, and
  256 MiB input/output; limits are typed `unsupported`. Not an animated format
  or render output.
- **CUR (remaining limits):** one selected cursor image per file (ICONDIR type 2); directory entries share ICO's embedded PNG or uncompressed BITMAPINFOHEADER DIB payload validation and deterministic selection (largest area, highest depth with PNG = 32, lowest index). CUR directory entries carry hotspot x/y instead of planes/bit depth; every entry hotspot must lie inside its `width x height` image (otherwise `decode`) and is then ignored for selection/rendering and not exposed in probe. Encode writes a deterministic single-entry PNG-compressed 32-bit RGBA8 CUR for sides 1..=256 with `hotspot_x < width` and `hotspot_y < height` (otherwise `invalid_frame`); `decode_cur` accepts CUR only (type 1 ICO is a typed `decode`), while `decode_ico` accepts both type 1 and type 2. Bounded to 256 px per side, 256 entries, 256 MiB input/output; unknown container types, unsupported DIBs, and limits return typed `unsupported`. Probe reports container/format/codec `cur` when the ICONDIR type is 2 (ICO remains `ico`). Not an animated format or render output.
- **XBM (remaining limits):** one 1-bit still bitmap per file, strict 7-bit ASCII C text only (`#define <name>_width W`, `#define <name>_height H`, optional `<name>_x_hot`/`<name>_y_hot` validated inside the image and ignored for rendering, then `static [unsigned] char <name>_bits[] = { ... };`); only hex, octal, and decimal byte literals 0..=255 are accepted (no expressions, casts, typedefs, or preprocessor conditionals), and the literal count must equal exactly `ceil(width/8)*height`. Rows are MSB-first padded to whole bytes; padding bits are ignored. Bit 1 decodes to opaque black `[0,0,0,255]` and bit 0 to transparent `[0,0,0,0]` (straight RGBA8); there is no polarity flag or white background. Encode writes deterministic `ninocut` XBM text using bit 1 for alpha >= 128 and bit 0 for alpha < 128 (RGB discarded). Malformed/truncated/non-ASCII/trailing input returns `decode`; bounds return `unsupported`. Probe reports container/format/codec `xbm`, dimensions, `frame_count: 1`, `image_bits_per_channel: 1`, `image_color_type: blackandwhite_alpha`, `image_channels: 1`. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output; not an animated format or render output.
- **XPM (remaining limits):** one XPM3 still array per file, strict 7-bit ASCII C text only (`static [const] char *name[] = { ... };` with printable ASCII string literals and C escapes/octal/hex; escaped bytes must remain 0x20..=0x7E). Header `W H N C` requires positive dimensions (bounded to 16,384 px per side and 64 Mi pixels), N in 1..=65,536, and C in 1..=4; `XPMEXT` extensions return `unsupported`. Color lines are `<symbol><space><key> <value> ...` with known keys `c`, `m`, `s`, `g`, `g4` (unknown/duplicate keys, missing color key, or malformed lines are `decode`); the rendered color is selected `c` then `m` then `g` then `g4` (`s` is ignored). Values `None` and `background` (ASCII case-insensitive) map to transparent black `[0,0,0,0]`; `#RGB` expands each nibble as `v*17` opaque; `#RRGGBB` is opaque; `#RRGGBBAA` preserves straight alpha without premultiplication; other named colors and other hex lengths return `unsupported`, malformed hex returns `decode`. Exactly N color strings and H row strings are required; duplicate/undefined symbols, wrong row length, missing/extra strings, and trailing data are `decode`. Encode writes deterministic `ninocut` XPM3 with unique colors in first-appearance order (up to 65,536; more return `unsupported`), minimal symbol width over a 92-character printable ASCII alphabet excluding `"` and `\`, `#rrggbb` for opaque colors and `#rrggbbaa` for non-opaque colors (lossless RGBA8 roundtrip). Probe reports container/format/codec `xpm`, dimensions, `frame_count: 1`, `image_bits_per_channel: 8`, `image_color_type: rgba`, `image_channels: 4`. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output, 65,536 colors; not an animated format or render output.
- **PCX (remaining limits):** one still image per file. Decode accepts the 128-byte header with manufacturer `0x0A`, versions 0/2/3/4/5 (palette presence is not gated on version), encoding 0 raw or 1 byte-run RLE, bits_per_pixel 1/2/4/8, planes 1..=4, inclusive `xmin/ymin/xmax/ymax` bounds with nonzero origins, positive `bytes_per_line >= ceil(width*bpp/8)` (odd values accepted, extra padding ignored), and ignores `hres`/`vres`/`palette_info`/screen-size/reserved fields. Supported layouts: 1-bit 1..=4 plane, 2-bit 1..=2 plane, and 4-bit 1-plane 16-color indexed using the 16-entry RGB palette at header bytes 16..64 with plane 0 as least-significant index bits and MSB-first packed rows (padding bits/bytes ignored); 8-bit 1-plane 256-color indexed requiring exactly the trailing 769 bytes (`0x0C` marker + 768 RGB VGA palette); 8-bit 3-plane RGB (opaque alpha 255); 8-bit 4-plane straight RGBA (fourth plane is alpha). RLE runs are strict per plane row: control bytes with `0xC0` set hold repeat count 1..=63, `0xC0` with zero count is malformed, non-marker bytes are literals, and a run may not overrun or cross the plane's `bytes_per_line`; raw encoding 0 reads exact row bytes. Truncated headers/scanlines/runs, zero counts, run overruns, missing/invalid/truncated/extra-trailing VGA palettes, and any trailing bytes after non-indexed image data are `decode`; unsupported layouts (8-bit 2 planes; low-bitplane combinations with `bpp*planes > 4`), `bits_per_pixel > 8`, `planes > 4`, and resource limits are `unsupported`. Encode is deterministic 24-bit RGB PCX v5 (version 5, encoding 1, 8 bpp, 3 planes, `bytes_per_line` rounded up to even with zero padding on odd widths, `0xC0` escaping for bytes >= `0xC0` and runs of 2..=63); alpha is dropped to opaque 255 and no indexed/raw/4-plane encode is provided. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB decoded scanline working data (`bytes_per_line*planes*height`); limits are `unsupported`. Probe reports container/format/codec `pcx`, dimensions, `frame_count: 1`, `image_bits_per_channel` (1/2/4/8), `image_channels` (1 indexed, 3 rgb, 4 rgba), `image_color_type` (indexed/rgb/rgba), and `image_compression` (raw/rle). Not an animated format or render output.
- **Sun Raster (remaining limits):** one still image per file (`.ras`/`.sun`). The big-endian 32-byte header carries magic `0x59a66a95`, width, height, depth, image length, type, maptype, and maplength. Supported depths are 1, 8, 24, and 32; other depths return `unsupported`. Types 0 (RT_OLD) and 1 (RT_STANDARD) are raw rows with standard B/G/R byte order for 24/32-bit pixels; type 2 (RT_BYTE_ENCODED) is Sun byte-run RLE read as one continuous stream across all 16-bit-padded rows (`0x80 0x00` is a literal `0x80`; `0x80 count value` with count 1..=255 repeats value `count+1` times, 2..=256 bytes; other bytes are literals; runs may cross row boundaries; truncated packets, zero remaining space overruns, and trailing bytes are `decode`); type 3 (RT_FORMAT_RGB) is raw with R/G/B byte order for 24/32-bit pixels and typed `unsupported` for 1/8-bit. Types 4 (TIFF), 5 (IFF), 0xFFFF (experimental), and any other type are `unsupported`. Maptype 0 requires maplength 0: depth 1 decodes MSB-first bits with padding bits ignored and 0 = opaque black / 1 = opaque white, depth 8 decodes grayscale, depth 24/32 are truecolor. Maptype 1 (equal RGB) requires `maplength % 3 == 0` and stores three planes of `entries = maplength/3` bytes in R-plane, G-plane, B-plane order: depth 1 requires exactly 2 entries (maplength 6) mapping bits 0/1 to entries 0/1; depth 8 requires 1..=256 entries and indexes them (out-of-range index is `decode`); 24/32-bit colormaps are `unsupported`. Maptype 2 (raw/unknown colormap) is `unsupported`; other maptypes are `decode`. Depth 32 is a 24-bit pixel with a leading unused pad byte (B/G/R for types 0/1/2, R/G/B for type 3): the pad byte is ignored and output straight-alpha RGBA8 always has alpha 255 (Sun Raster defines no transparency). Every row is padded to a 16-bit boundary and padding bytes/bits are ignored. Raw types require the exact expected image byte count with no trailing data and header length 0 (historical RT_OLD) or exact; byte-encoded input requires a nonzero header length matching the exact compressed byte count. Encode writes deterministic RT_STANDARD (type 1) 24-bit standard B/G/R raw output with maptype 0 and zero row padding on odd widths, dropping alpha to opaque 255; no RLE/indexed/32-bit encode is provided. Bounded to 16,384 px per side, 64 Mi pixels, 256 Mi input/output, and 256 MiB decoded scanline working data; malformed fields/truncation/overruns/trailing are `decode`, unsupported variants and limits are `unsupported`. Probe reports container/format/codec `sunraster`, dimensions, `frame_count: 1`, `image_bits_per_channel` (1 or 8), `image_channels` (1 for 1/8-bit, 3 for 24-bit, 4 for 32-bit), `image_color_type` (`blackandwhite`/`grayscale`/`indexed`/`rgb`/`rgba`), `image_compression` (`raw`/`rle`), and `video_bits_per_pixel` (1/8/24/32). Not an animated format or render output.
- **SGI RGB (remaining limits):** one still image per file (`.sgi`/`.rgb`/`.bw`/`.rgba`). The 512-byte big-endian header carries magic 474 (`0x01DA`), storage 0 verbatim or 1 RLE, bpc 1 only (bpc=2 16-bit is `unsupported`, other bpc values are `decode`), dimension 1/2/3, positive xsize/ysize, zsize 1..=4 (>4 is `unsupported`), pixmin/pixmax, dummy/imagename fields (ignored safely), and colormap 0 only (dithered/screen/colormap IDs 1..=3 are `unsupported`, other IDs `decode`). Dimension 1 requires zsize 1 and ysize 1, dimension 2 requires zsize 1, and dimension 3 carries zsize 1..=4 channels (invalid combinations are `decode`). Planar channel data is stored bottom-to-top (SGI lower-left origin; stored row 0 is the bottom image row) with exactly xsize bytes per scanline and no row padding, so decoding flips rows into top-down frames and encoding writes bottom-to-top: zsize 1 decodes opaque grayscale, zsize 2 on dimension 3 decodes grayscale plus straight alpha, zsize 3 decodes opaque RGB, and zsize 4 decodes straight R/G/B/A unchanged; output is straight-alpha RGBA8. Verbatim data requires exactly `width*height*zsize` bytes after the header with no truncation/trailing. RLE files carry `ysize*zsize` big-endian STARTTAB absolute file offsets (including the 512-byte header) then `ysize*zsize` LENGTHTAB compressed lengths; every range must have nonzero length, start after both tables, and stay inside the file without overflow, and no bytes may trail the furthest row end (trailing bytes are `decode`). Arbitrary row order and shared identical offset/length ranges are accepted per the SGI specification. Rows decode packets until `0x00`: `0x80|count` (1..=127) copies count literal bytes, `count` (1..=127) repeats the following value byte; `0x80` is rejected, and each row must decode exactly xsize bytes with the `0x00` terminator as the final byte of its declared range (truncated packets, early terminators, overruns, zero-length rows, and trailing row bytes are `decode`; probe validates RLE packets too). Encode writes deterministic verbatim (storage 0) bpc=1 dimension 3 zsize=3 8-bit R/G/B planar bottom-to-top data with pixmin 0, pixmax 255, zeroed dummy/imagename/colormap, no row padding, and alpha dropped opaque; `.sgi`/`.rgb` are encode targets and `.bw`/`.rgba` are decode/asset-only extensions. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB decoded planar working data; malformed/truncated/trailing/overflow/table/packet/invalid-dimension input is `decode`, unsupported variants/limits are `unsupported`. Probe reports container/format/codec `sgi`, dimensions, `frame_count: 1`, `image_bits_per_channel` 8, `image_channels` 1/2/3/4, `image_color_type` (`grayscale`/`grayscale_alpha`/`rgb`/`rgba`), `image_compression` (`raw`/`rle`), and `video_bits_per_pixel` (8/16/24/32). Not an animated format or render output.
- **XWD (remaining limits):** one still image per file (`.xwd`). Decode validates the 100-byte version 7 XWDFileHeader, which is always big-endian (network byte order); the `byte_order` word at byte offset 28 describes only pixel data word/bit order (LSBFirst 0 or MSBFirst 1; any other value is `decode`). `header_size` must be >= 100 and within the input (bytes between 100 and `header_size` are the ignored window name), and the always-big-endian color table plus exact image data length follow with no truncation/overrun/trailing. `pixmap_format` supports ZPixmap 2 (1/8/16/24/32-bit TrueColor masks contiguous, nonzero, non-overlapping, within the depth, scaled to 8 bits with rounding; an optional big-endian XWDColor table of up to 65,536 entries is validated (flags 0x07, pad 0) and ignored for pixel extraction; 1/8-bit PseudoColor/StaticColor indexed with up to 256 entries; StaticGray/GrayScale optional table or 1/8/16-bit grayscale ramp), XYBitmap 0 (depth 1, bits_per_pixel 1 single 1-bit plane), and XYPixmap 1 (1-bit planes in most-significant to least-significant bit order, depth 1..=32, bits_per_pixel 1 or equal to depth) interpreted as truecolor/indexed/grayscale. XY formats (XYBitmap/XYPixmap) decode with Xlib XY semantics: pixels start at `x + xoffset`, bits are grouped in `bitmap_unit` units (8/16/32, at most `bitmap_pad`) normalized using `byte_order` and `bitmap_bit_order` (0 LSBFirst / 1 MSBFirst). `bitmap_unit` and `bitmap_pad` must be 8/16/32, `bitmap_bit_order` 0/1, `bytes_per_line` must be at least the XCreateImage rounded stride (ceil(width * bits_per_pixel / bitmap_pad) * (bitmap_pad / 8) for ZPixmap; ceil((width + xoffset) / bitmap_pad) * (bitmap_pad / 8) for XY formats; padding bytes/bits ignored), `xoffset` 0 or within `window_width`, `bits_per_rgb` 1..=16, `colormap_entries` <= 65,536; TrueColor `ncolors` <= 65,536, other `ncolors` <= 256. Indexed images require a nonzero color table: 12-byte big-endian XWDColor entries with in-range unique pixel values, flags exactly 0x07, pad 0, 16-bit RGB channels reduced by taking the high byte, and every referenced pixel present (missing/out-of-range/duplicate entries are `decode`). XWD has no alpha channel: decoded output is straight-alpha RGBA8 with alpha always 255. DirectColor (5), unknown visual classes/formats/bpp values, indexed/grayscale tables over 256 entries, TrueColor tables over 65,536 entries, grayscale color tables for >8-bit pixels, indexed pixels >8 bits, and resource limits are typed `unsupported`; malformed/truncated/trailing/overrunning/mask/palette/stride/unit/order errors are typed `decode`. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB image data. Encode writes a deterministic big-endian v7 header with `byte_order` 0 (LSBFirst 32-bit pixel words), ZPixmap TrueColor 32 bpp depth 24, standard masks `0x00FF0000`/`0x0000FF00`/`0x000000FF`, `bits_per_rgb` 8, `bitmap_unit`/`bitmap_pad` 32, `bytes_per_line` = width*4, window name `NinoCut\0`, B/G/R/0 pixels, dropping alpha to opaque 255; no 24-bit/indexed/XY encode is provided. Probe reports container/format/codec `xwd`, dimensions, `frame_count: 1`, `image_bits_per_channel` (max mask width for truecolor, index bits for indexed, 1/8/16 for ZPixmap grayscale), `image_channels` (3 rgb or 1 indexed/grayscale), `image_color_type` (`rgb`/`indexed`/`grayscale`/`blackandwhite`), `image_compression: raw`, and `video_bits_per_pixel`. Not an animated format or render output.
- **PICT (remaining limits):** one still image per file (`.pict`/`.pct`). Decode accepts standard 512-byte-header PICT files, 4-byte `PICT`-prefixed OLE payloads, and trimmed streams beginning directly with the 2-byte picture size; the big-endian `picSize` is ignored, while `picFrame` must be non-negative, positive, and within 16,384 px per side and 64 Mi pixels. The canvas is straight-alpha RGBA8 initialized to opaque white and every supported raster record composites with source-copy semantics (straight alpha for 32-bit ARGB/planar alpha data). v2 requires the version stanza `0011 02FF` immediately followed by `0C00` and a 24-byte `HeaderOp` whose first big-endian word is `0xFFFE` (extended v2) or `0xFFFF` (v2); v1 accepts canonical `11 01` and the padded `00 11 01 xx` form. v2 opcodes are word-aligned relative to the picture-record body with pad bytes skipped; v1 opcodes are byte-aligned. Supported opcodes are NOP, Clip, Version, HeaderOp, ShortComment (u16 kind), LongComment (u16 kind + u16 length + data), EndOfPicture (must be final with no trailing bytes), BitsRect/BitsRgn, PackBitsRect/PackBitsRgn, and DirectBitsRect/DirectBitsRgn. Raster validation rejects reserved `rowBytes` bit `0x4000`, insufficient row capacity, truncated scanlines, invalid regions/color tables, malformed/overrunning PackBits packets, missing `EndOfPicture`, and trailing bytes as `decode`; unsupported opcodes (JPEG/QuickTime `0x8200`/`0x8201`, text/font, vector polygons, patterns, compressed pictures, unknown QuickDraw opcodes), unsupported pixel layouts, and resource limits are `unsupported`. BitMap 1-bit uses MSB-first bits with 0 white/1 black; indexed PixMap supports pixelSize 1/2/4/8 with value- or position-keyed ColorTables (up to 256 entries, high-byte RGB16 to RGB8, missing entries black); DirectBits supports pixelType 16 (`RGBDirect`) packTypes 0/1/2/3/4 as raw 16-bit RGB555, raw 32-bit XRGB/straight ARGB, raw 24-bit RGB, PackBits16 RGB555, and planar PackBits RGB/straight ARGB. PackBits rows use a 1-byte stored length when rowBytes <= 250 and a 2-byte big-endian length otherwise; PackBits control bytes are strict with no overrun/truncation/trailing within each row, and `rowBytes < 8` or non-PackBits opcodes store raw rows. Encode writes deterministic canonical PICT v2 with 512 zero bytes, big-endian picture size (total length when <= 65,535, otherwise 0), `(0,0,height,width)` frame, extended-v2 HeaderOp at 72 dpi, one DirectBitsRect 32-bit packType 4 planar PackBits RGB record (`rowBytes = max(4*width, 8)`), word padding, and EndOfPicture; alpha is dropped to opaque 255, and the 14-bit rowBytes field limits encode width to 4095. Bounded to 16,384 px per side, 64 Mi pixels, and 256 MiB input/output/working data. Probe reports container/format/codec `pict`, dimensions, `frame_count: 1`, and the first raster's `image_bits_per_channel` (pixelSize/component size or 1), `image_channels` (1 grayscale/indexed, 3 rgb, 4 rgba), `image_color_type` (`rgb`/`rgba`/`indexed`/`grayscale`), and `image_compression` (`raw`/`packbits`). Not an animated format or render output.
- **DPX (remaining limits):** one single-element still image per file (`.dpx`), bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output/image data, with no Cineon/log transfer conversion, multi-element/subimages, RLE, YCbCr, planar layouts, or animation. The 768-byte file header selects big-endian (`SDPX`) or little-endian (`XPDS`) header/data endianness, validates version V1.0/V2.0 (first four version bytes; trailing version padding ignored), generic header size >= 1408, generic+industry+user header sizes within the input, image data offset >= header end and within the input, and encryption key 0 or 0xFFFFFFFF (other keys typed `unsupported`). File name, creation time, creator, project, copyright, reserved, file size, ditto key, transfer characteristic, colorimetric specification, data sign, and reference low/high fields are ignored without UTF-8 or floating-point assumptions. `number_elements` must be 1 (0 is `decode`, >1 is `unsupported`); orientation must be 0 (1..=7 are `unsupported`, other values `decode`). Element 0 descriptor supports 6 Luma (opaque grayscale), 50 RGB (opaque), 51 RGBA straight alpha, and 52 ABGR mapped to straight RGBA; all other descriptors are `unsupported`. Bit size supports 8, 10, and 16 (`decode`/`unsupported` for others); 8-bit packing is contiguous `width*components` bytes; 16-bit packing 0 is contiguous `width*components*2` bytes with header-endian samples; 8/16-bit packing 1/2 is `unsupported`. 10-bit supports packing 0 packed (samples packed 10 bits each LSB-first into header-endian 32-bit words, a sample may span words, each row restarts word-aligned, unused bits ignored), packing 1 filled Method A (three samples per 32-bit word at bits 31..22, 21..12, 11..2; bits 1..0 ignored), and packing 2 filled Method B (three samples per word at bits 29..20, 19..10, 9..0; bits 31..30 ignored). 10-bit values are masked to 10 bits and scaled as `(v*255+511)/1023`; 16-bit values are scaled as `(v*255+32767)/65535`; 8-bit values are unchanged. Output is straight-alpha RGBA8 with opaque alpha 255 for Luma/RGB descriptors. Encoding 1 RLE and other encodings are `unsupported`. Element 0 `data_offset` must be 0, 0xFFFFFFFF, or equal the file image offset (mismatch is `decode`); end-of-line padding after every row and end-of-image padding after the last row (0xFFFFFFFF treated as 0) are validated as part of the exact input span and ignored; truncated, overlong, trailing, or offset-mismatched input is `decode`. Deterministic encode writes big-endian `SDPX` V2.0 single-element 10-bit RGB at offset 2048, generic 1664, industry 384, user 0, ditto key 1, encryption 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, orientation 0, descriptor 50 (high data 1023), packing 1 (filled Method A), encoding 0, words `(R<<22)|(G<<12)|(B<<2)` big-endian with bits 1..0 zero, alpha dropped opaque, exact 8-bit roundtrip. Probe reports container/format/codec `dpx`, dimensions, `frame_count: 1`, `image_bits_per_channel` 8/10/16, `image_channels` 1/3/4, `image_color_type` grayscale/rgb/rgba, `image_compression: raw`, and `video_bits_per_pixel` bit_size*channels. Not an animated format or render output.
- **Cineon (remaining limits):** one single still image per file (`.cin`), bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output/image data. The big-endian 1,024-byte generic header starts with magic `0x802A5FD7`; generic header length must be >= 1024, the generic+industry+user header length sum must fit inside the input, and the image-data offset must be >= that header end and inside the input. Version, file size, text fields, channel metric/descriptor pairs (including printing-density vs Rec709 transfer hints), chromaticities, gamma, origination, and industry/user headers are ignored safely without assuming UTF-8 or validating floats. Only orientation 0, exactly 3 channels (RGB), channel bit size 10 on all channels, matching channel dimensions, pixel interleave 0, 32-bit left-justified packing 5, unsigned data, and positive image sense are supported; other bit sizes/channels/packing/interleave/sign/sense return typed `unsupported`, malformed counts/orientation/dimension mismatches return typed `decode`. Pixels are packed big-endian three 10-bit samples per 32-bit word (R bits 31..22, G 21..12, B 11..2; bits 1..0 ignored), so each RGB row is `width*4` bytes; end-of-line padding after every row and end-of-image padding after the last row are validated as the exact padded span and ignored (`0xFFFFFFFF` means 0). Output is opaque RGBA8 scaled by `(v*255+511)/1023` with no log-to-linear/printing-density transfer conversion; alpha is always 255 and encode drops alpha opaque. No multi-image/animation, alpha, other bit depths/channels, non-pixel interleave, other packing, signed data, or negative sense.
- **EMF (remaining limits):** one still image per `.emf`, bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output/working. Strict little-endian EMR_HEADER first (88/100/108+ bytes, multiple of 4, signature 0x464D4520, version 0x10000, exact nBytes/nRecords, reserved 0, positive bounds and frame rectangles, optional description/pixel-format ranges inside the header and non-overlapping), 4-byte-aligned records >=8 bytes, mandatory last EMR_EOF with exact SizeLast and no trailing bytes; canvas comes from rclBounds origin/dimensions. Only raster records are interpreted: EMR_BITBLT 76, EMR_STRETCHBLT 77, EMR_SETDIBITSTODEVICE 80, EMR_STRETCHDIBITS 81, and EMR_ALPHABLEND 114 (AC_SRC_OVER, BlendFlags 0, AlphaFormat 0 or AC_SRC_ALPHA 1 with 32-bit source), SRCCOPY and identity transform only, bounded BmiSrc/BitsSrc ranges with exact DIB header/palette counts and full-bitmap or effective-band bits byte counts. EMR_SETDIBITSTODEVICE reads signed xDest/yDest/xSrc/ySrc and cxSrc/cySrc (positive cxSrc/cySrc required, else typed decode), unsigned iUsageSrc, iStartScan and cScans, maps the lower-left source rectangle into the scan band (zero cScans, iStartScan at or past the bitmap height, or an empty clipped intersection is a validated no-draw no-op), clamps bottom-up bands and top-down effective height to the declared bitmap height, clips source/destination, and accepts BitsSrc holding either the full bitmap or just the effective band rows. DIBs support BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit pixels, composited onto an opaque white RGBA8 canvas (alpha 255) with nearest-neighbor scaling, mirroring and clipping. No-op records (including validated SETDIBITSTODEVICE no-draws) are skipped; every other record type, other ROPs/usage/blend modes/alpha formats/transforms, compressed DIBs, and streams with no raster records return typed unsupported naming the record; malformed/truncated/mismatched/trailing input returns typed decode. Encode is deterministic EMR_HEADER Extension2 + EMR_STRETCHDIBITS + EMR_EOF.
- **WMF (remaining limits):** one still image per `.wmf`, bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output/working. Optional 22-byte placeable header (key 0x9AC6CDD7, reserved 0, XOR checksum, positive bbox); 18-byte standard header (type 1/2, 9 words, version 0x0300 with 0x0100 typed unsupported, exact 32-bit word count matching remaining bytes, MaxRecord >=3 words within the record area). Records are 16-bit word-sized >=3 words and dispatched by low byte; mandatory last META_EOF 0x0000 exact 3 words with no trailing bytes. Raster subset: META_DIBBITBLT 0x40 (high byte 9), META_DIBSTRETCHBLT 0x41 (high byte 11), META_SETDIBTODEV 0x33, META_STRETCHDIB 0x43; SRCCOPY and DIB_RGB_COLORS only; packed DIB header/masks/palette/pixels consume the payload with at most one zero pad byte (full bitmap or effective band); META_SETDIBTODEV uses signed xDib/yDib/Width/Height/xDest/yDest (positive Width/Height required, else typed decode), unsigned StartScan/ScanCount, lower-left source mapping into the scan band, bottom-up band and top-down effective-height clamping to the bitmap height, source/destination clipping, full or effective-band payload rows, and validated no-draw no-ops for zero ScanCount, StartScan at/past the bitmap height, or empty clipped intersections (no-draws still validate their packed DIB payload); BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit; composited onto an opaque white RGBA8 canvas (alpha 255) with nearest-neighbor scaling, mirroring and clipping; canvas dimensions come from the placeable bbox or max positive destination extents. No-op functions (including validated SETDIBTODEV no-draws) are skipped; without-bitmap blits, other functions/ROPs/usage/compressed DIBs and no-raster streams return typed unsupported naming the function; malformed/truncated/mismatched/trailing input returns typed decode. Encode is deterministic placeable (inch 1440) + standard header + META_STRETCHDIB 0x0F43 + META_EOF.
- **PSD (remaining limits):** one flattened composite still image per file.
  Decode requires the `8BPS` signature, version 1 (PSB version 2 is typed
  `unsupported`), zeroed reserved bytes, 1..=56 channels, positive dimensions,
  depth 8 or 16, and color mode RGB (3), Grayscale (1), or CMYK (4); bitmap,
  indexed, duotone, Lab, and multichannel modes are typed `unsupported`.
  Color mode data, image resources, and layer and mask information sections
  are bounds-validated and skipped; PSD layers are never decoded or edited and
  PSD editing/layer writing is unsupported. Image data supports Raw (0) and
  PackBits RLE (1) with channel-planar samples: RLE row-length tables and
  exact payload lengths are validated before output allocation, every row must
  decode to `width * bytes_per_sample` bytes without overflow, and trailing
  bytes inside rows or after image data are rejected; ZIP (2/3) and unknown
  compressions are typed `unsupported`, while malformed/truncated/overflowing/
  trailing data is typed `decode`. 16-bit big-endian samples are normalized to
  8 bits by taking the high byte. RGB with 3 channels is opaque and exactly 4
  channels treats channel 4 as straight alpha; grayscale with 1 channel is
  opaque and exactly 2 channels treats channel 2 as straight alpha; CMYK with
  4 channels is opaque and exactly 5 channels treats channel 5 as straight
  alpha; extra channels beyond base+1 are validated/bounded and ignored
  opaque. CMYK uses naive deterministic conversion
  `((255 - channel) * (255 - k) + 127) / 255` per high-byte sample. Encode
  writes a deterministic minimal PSD v1 RGB8/RGBA8 with empty helper sections,
  Raw compression, and planar channels (3 opaque / 4 straight alpha), lossless
  for RGBA8. Probe reports container/format/codec `psd`, dimensions,
  `image_bits_per_channel` 8/16, source `image_channels`,
  `image_color_type` `rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/
  `cmyk_alpha`, `image_color_mode` `rgb`/`grayscale`/`cmyk`, and
  `image_compression` `raw`/`rle`. Bounded to 16,384 px per side (stricter
  than the 30,000 PSD format header limit), 64 Mi pixels, and 256 MiB
  input/output; limits are typed `unsupported`. Not an animated format or
  render output.
- **DDS (remaining limits):** only the top-level mip (level 0) is decoded;
  mip chains beyond level 0 are ignored, not decoded. Cubemaps, volume/3D
  textures, texture arrays, DX10 1D resources, premultiplied-alpha DX10
  textures, DXT2/DXT4, signed BC4S/BC4_SNORM (81)/BC5_SNORM (84), YUV,
  luminance-alpha, and unknown legacy or DXGI formats return typed
  `unsupported`. BC7 supports all eight BPTC modes (1/2/3-subset partitions,
  shared and per-endpoint P-bits, component rotation, mode 4 index selection)
  to straight-alpha RGBA8; the reserved all-zero mode decodes to transparent
  black. BC6H supports all fourteen endpoint modes (two-subset modes 1-10 with
  the 32 partition sets and one-subset modes 11-14), UF16/SF16 delta sign
  extension, inverse transforms, unquantization, and 3/4-bit index
  interpolation, converting half-float RGB to opaque RGBA8 through bounded
  deterministic linear-to-sRGB conversion (values <= 0 or NaN clip to 0, values
  >= 1 or infinity clip to 255, so SF16 highlights and negatives are clipped
  and HDR values are not preserved); reserved mode prefixes decode to opaque
  black. Both block decoders are pure-Rust, bounded, allocation-free per block,
  deterministic, and never panic on arbitrary input. Block grids require every
  block byte (short payloads are `decode`) and crop odd/non-multiple-of-4
  dimensions. Encode is always uncompressed A8R8G8B8 (no block-compressed
  encode). Bounded to 16,384 px per side, 64 Mi pixels, and 256 MiB
  input/output; for 64 Mi-pixel frames the 128-byte header makes total output
  exceed 256 MiB, so encode returns `unsupported`.
- **KTX2 (remaining limits):** only uncompressed (`supercompressionScheme == 0`)
  KTX2 files are supported; BasisLZ (1), Zstandard (2), ZLIB (3), vendor, and
  other supercompression schemes return typed `unsupported` (no Basis
  transcode, Zstd, or Deflate inflation). Only 2D single-face non-array,
  non-3D textures (`pixelDepth` 0, `layerCount` 0, `faceCount` 1) are
  supported; 1D/3D/array/cubemaps return typed `unsupported`. Supported
  `vkFormat` values are exactly R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM
  (23), R8G8B8_SRGB (29), B8G8R8_UNORM (30), B8G8R8_SRGB (36),
  R8G8B8A8_UNORM (37), R8G8B8A8_SRGB (43), B8G8R8A8_UNORM (44),
  B8G8R8A8_SRGB (50), BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB
  (133/134), BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141),
  BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146),
  ETC2_R8G8B8_UNORM/SRGB (147/148), and ETC2_R8G8B8A8_UNORM/SRGB (151/152)
  with `typeSize` 1; other `vkFormat` values (including BC4_SNORM/BC5_SNORM
  140/142, BC2, ETC2_R8G8B8A1 punchthrough 149/150, EAC_R11 153/154,
  EAC_R11G11 155/156, ASTC) and `VK_FORMAT_UNDEFINED` (0) return typed
  `unsupported`. Only level 0 (the base mip) is decoded into the output frame;
  every trailing mip entry is still validated for expected level dimensions
  `max(1, base >> level)`, exact uncompressed byte size
  `level_width*level_height*texel_bytes` or block-compressed size
  `ceil(level_width/4)*ceil(level_height/4)*block_bytes` (with
  `byteLength == uncompressedByteLength` and block-multiple lengths), plus
  level-index alignment, file bounds, and non-overlap, then ignored.
  Block-compressed textures require BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 DFD color
  models, 4x4x1 texel blocks, 8/16-byte bytesPlane, 64-bit samples for
  BC1A/BC3/BC4/BC5 and ETC2, a single 128-bit channel-0 sample for BC6H/BC7,
  and `levelCount >= 1`, block-aligned offsets/lengths, and crop partial
  blocks for non-multiple-of-4 dimensions. ETC2_R8G8B8 carries one 64-bit
  COLOR (channel 2) sample and ETC2_R8G8B8A8 carries a 64-bit ALPHA (channel
  15, LINEAR-qualified on SRGB) sample at bit offset 0 followed by a 64-bit
  COLOR (channel 2) sample at bit offset 64, both range 0..=UINT32_MAX. The BC6H sample must use channel `RED` (0)
  with qualifiers `FLOAT` (0x80) and range 0..=0x3F800000 for BC6H_UFLOAT, or
  `FLOAT|SIGNED` (0xC0) and range 0xBF800000..=0x3F800000 for BC6H_SFLOAT;
  BC7 uses channel `RED` (0) with no qualifiers and range 0..=UINT32_MAX.
  The DFD must contain a Khronos basic block matching bytesPlane and all samples
  (straight alpha only; premultiplied alpha is `unsupported`), and KVD entries
  are bounds-validated but otherwise ignored. Missing channels decode as 0 and
  missing alpha as 255 (R8 -> `[r,0,0,255]`, R8G8 -> `[r,g,0,255]`); BC1_RGB
  special value is opaque black, BC1_RGBA is 1-bit transparent, BC3
  interpolates alpha, BC4 -> `[r,0,0,255]`, BC5 -> `[r,g,0,255]`; BC7 decodes
  all eight mode patterns (reserved all-zero mode transparent black),
  BC6H_UFLOAT/SFLOAT decode all fourteen endpoint modes through the same
  bounded opaque linear-to-sRGB RGBA8 conversion (clamped values, reserved
  modes opaque black); ETC2_R8G8B8 decodes ETC1 individual/differential plus
  ETC2 T/H/planar blocks to opaque RGBA8, and ETC2_R8G8B8A8 decodes an EAC
  alpha block followed by the same ETC2 color block to straight-alpha RGBA8;
  SRGB formats preserve their sRGB-encoded bytes in RGBA8 without
  linearization. Encode is
  always uncompressed VK_FORMAT_R8G8B8A8_UNORM (no block compression, no mips,
  no KVD); total output includes the 196-byte prefix, so 64 Mi-pixel frames
  exceed 256 MiB and return `unsupported`. Malformed/truncated input and DFD
  or level-index inconsistencies are `decode`; bounded to 16,384 px per side,
  64 Mi pixels, and 256 MiB input/output.
- **Alpha:** VP8, AV1 IVF/WebM/MP4, H.264, HEVC, Ogg Theora, ProRes 422 profiles,
  and DNx/MXF encode ignore alpha (opaque output); DNx/MXF decode preserves
  alpha from VC-3 frames that carry it (input alpha in `codec dnx`/`codec mxf`
  is dropped). AVIF preserves alpha through an optional
  full-range monochrome AV1 alpha auxiliary item and ignores alpha when all
  pixels are opaque. HEIF/HEIC is opaque only: encode rejects non-opaque
  alpha and decode rejects alpha auxiliary items (native HEVC monochrome
  alpha is unsupported). ProRes 4444 and 4444 XQ preserve alpha. PNG/APNG, GIF,
  WebP, JPEG (no alpha in JPEG), BMP, DDS (32-bit masks preserve straight
  alpha; X8 formats and L8 opaque; A8 `[0,0,0,a]` with A mask 0xFF or all-zero
  masks; DXT1 1-bit transparent mode; DXT3 explicit and DXT5 interpolated alpha;
  BC4 opaque R only G/B=0/A=255; BC5 opaque B=0/A=255; BC6H opaque half-float
  RGB converted to opaque RGBA8; DX10 OPAQUE alpha mode forces alpha 255 for
  uncompressed and BC1/BC2/BC3/BC7 block formats), TGA (32-bit when descriptor alpha bits
  are non-zero or 32-bit palette entries), ICO/CUR (32-bit DIB alpha/AND mask and
  PNG entries), XBM (bit 1 opaque black, bit 0 transparent; encode thresholds
  alpha at 128 while discarding RGB), XPM (straight alpha via `#RRGGBBAA`,
  `#RRGGBB`/`#RGB` opaque, `None`/`background` transparent; encode is lossless
  for RGBA8), PCX (1/2/4/8-bit indexed and 8-bit 3-plane RGB expand opaque
  alpha 255; 8-bit 4-plane preserves straight alpha; encode writes 24-bit RGB
  and drops alpha), Sun Raster (all depths expand opaque alpha 255; the 32-bit
  leading pad byte is ignored and Sun Raster defines no transparency; encode
  writes 24-bit BGR and drops alpha), SGI RGB (1/3-channel images expand
  opaque alpha 255; 2-channel dimension-3 images decode grayscale plus
  straight alpha; 4-channel images preserve straight RGB/A unchanged; encode
  writes 3-channel RGB and drops alpha), XWD (all formats expand opaque alpha
  255; XWD defines no alpha channel; encode drops alpha), PICT (bitmap/indexed and 16/24-bit direct expand
  opaque alpha 255; 32-bit ARGB and planar alpha preserve straight alpha on a
  white opaque canvas with source-copy compositing; encode writes RGB and
  drops alpha), DPX (Luma/RGB expand
  opaque alpha 255; RGBA and ABGR preserve straight alpha; encode writes
  10-bit RGB and drops alpha), Cineon (always opaque alpha 255; 3-channel
  10-bit RGB only, encode drops alpha opaque), EMF (raster records composite onto
  an opaque white canvas with alpha 255; EMR_ALPHABLEND AC_SRC_ALPHA mixes
  source alpha into the canvas; encode drops alpha opaque), WMF (raster records
  composite onto an opaque white canvas with alpha 255; encode drops alpha
  opaque), Radiance HDR (always opaque alpha 1.0), TIFF, OpenEXR, and
  ICNS (PNG entries, legacy ARGB, and legacy RGB with matching mask; unmasked
  legacy RGB is opaque), and KTX2 (straight alpha only; premultiplied DFD flag
  rejected; missing alpha opaque; BC1_RGB opaque black special vs BC1_RGBA
  1-bit transparent; BC3 alpha; BC4 R only G/B=0/A=255; BC5 R/G B=0/A=255; BC7
  straight alpha including reserved transparent black; BC6H opaque alpha 255
  with linear-to-sRGB clamping; ETC2 RGB opaque alpha 255, ETC2 RGBA straight
  EAC alpha; SRGB bytes raw), QOI (channels 3 opaque, channels 4
  preserves straight alpha exactly; colorspace flag not applied), Netpbm
  (PPM/PGM/PBM opaque; PAM BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA
  preserve scaled straight alpha; P6 encode drops alpha to opaque), and PSD
  (RGB 3 opaque / 4 straight alpha; grayscale 1 opaque / 2 straight alpha;
  CMYK 4 opaque / 5 straight alpha; extra channels ignored opaque; encode
  writes 3 channels when every alpha byte is 255 and 4 channels with straight
  alpha otherwise), and JPEG XL (grayscale/RGB opaque alpha 255; first alpha
  extra channel straight, with associated/premultiplied alpha un-premultiplied;
  later extra channels ignored), and JPEG 2000 (gray/RGB opaque alpha 255; fourth component preserved as straight alpha, JP2 opacity cdef type 1 straight / type 2 un-premultiplied, palette alpha expanded) follow their own alpha rules.
- **Video profiles:** HEVC is Main-profile 8-bit 4:2:0 only (no 10-bit/HDR,
  4:2:2, 4:4:4, or alpha); AV1 encode/decode is 8-bit 4:2:0 Main profile 0
  (non-monochrome) in IVF, WebM (`V_AV1` `av1C`), MP4 (`av01` `av1C` +
  `colr` nclx), and still AVIF (still AVIF adds monochrome alpha auxiliary
  items); HEIF/HEIC uses the same Main 8-bit 4:2:0 HEVC profile with `hvc1`/
  `hev1` + `hvcC`; VP8 is 8-bit 4:2:0 in IVF only; Theora decode supports 4:2:0 only;
  ProRes MOV has at most one ProRes video track plus one optional PCM16
  little-endian audio track (`sowt` version 0 up to 65535 Hz or `lpcm`
  version 2 up to 192000 Hz, 1-8 channels at 8000..=192000 Hz, <=64,000,000
  sample frames, <=256 MiB PCM, no edit lists; no AAC/ALAC/other compressed
  or encrypted audio, no multiple video/audio tracks, no edit lists; CLI
  render/audio analyze audio analysis is mono/stereo). DNx MOV has one
  `AVdn` DNx video track plus optional PCM16 `soun` audio with the same
  channel/rate/limit rules and no edit lists; encode profiles are `lb`/`sq`/`hq`/
  `hqx`/`444` (4:2:2 profiles require even width; `444` accepts any width),
  decode accepts `AVdn`/`AVdh` and all DNxHD/DNxHR CIDs supported by
  `filmcraft-dnx` (8/10/12-bit, 4:2:0/4:2:2/4:4:4, YCbCr/RGB, field-coded
  interlaced, alpha; BT.709 or BT.2020 matrix). MXF (SMPTE ST 377-1, pure-Rust
  `filmcraft-mxf` 0.9.0, default features disabled, deterministic
  single-threaded) writes OP1a frame-wrapped VC-3 picture with optional
  Broadcast Wave PCM16 audio and OP-Atom single-essence clip-wrapped VC-3
  picture (no audio); decoder accepts frame-wrapped OP1a and clip-wrapped
  OP-Atom VC-3 in presentation order to straight RGBA8 plus PCM wave/AES3
  (ST 331) sound, with strict bounded contiguous KLV validation, at most 1024
  tracks/1M audio chunks, <=100000 frames/16384 px side/1 GiB movie/8 GiB
  decoded RGBA and the same PCM rates/channels/limits. Unsupported picture
  (for example ProRes) or sound (for example AAC) essence fails typed
  `unsupported`; malformed/truncated/trailing/overlapping/cyclic KLV, index,
  or sample data fails typed `decode`. Raw APV (RFC 9924, pure-Rust
  `filmcraft-apv` 0.9.0, default features disabled, deterministic
  single-threaded) writes `au_size`-prefixed Access Units with profiles
  `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10`
  (optional fixed QP 0..=63/0..=75), requires even width for 4:2:2, carries
  straight alpha in 4444 profiles, and decodes `au_size`-prefixed sequences or
  a single direct `aPv1` Access Unit to straight RGBA8 with bounded
  Access Unit/PBU (<=4096 PBUs/AU), profile-conformance, dimension (<=16384
  side, <=64M pixels/frame), frame-count (<=100,000), file-size (<=1 GiB) and
  decoded-RGBA (<=8 GiB) checks; malformed/truncated/trailing returns typed
  `decode`, unsupported profiles/layouts/limits typed `unsupported`. Raw
  MPEG-2/MPEG-1 video elementary streams (pure-Rust `filmcraft-mpeg2v` 0.9.0,
  default features disabled, deterministic single-threaded) are decode-only
  v1: detection validates a leading sequence header (and a following sequence
  extension to distinguish MPEG-2 from MPEG-1), decoding emits all pictures
  in display order (B pictures reordered, opposite-parity field pictures woven
  into one frame, `repeat_first_field` never duplicating a frame), supports
  4:2:0 and 4:2:2 chroma with nearest-neighbour upsampling, crops odd
  dimensions to the coded size, and converts limited-range Y'CbCr to opaque
  straight RGBA8 with integer BT.601/BT.709 (`matrix_coefficients` policy
  above). Limits are 1 GiB input, 16,384 side, 64M pixels/frame, 100,000
  frames, and 8 GiB decoded RGBA; 4:4:4 chroma and limit violations return
  typed `unsupported`, malformed/truncated/corrupt streams return typed
  `decode`. Render output supports
  `.mov` (ProRes 422 HQ with optional PCM16 audio via `--audio WAV`,
  `--audio-codec auto|pcm`; silent without audio), `.ogv` (Theora), `.ivf`
  (VP8 default or AV1 with `--video-codec av1`), `.webm` (VP9 default or AV1
  with `--video-codec av1`, optional Opus audio), `.mkv` (Matroska; H.264
  default or HEVC/AV1/VP9 with `--video-codec h264|hevc|av1|vp9`, optional
  AAC-LC/HE-AAC v1/Opus/FLAC audio), `.mp4` (H.264 default, HEVC with
  `--video-codec hevc`, or AV1 with `--video-codec av1`; optional
  AAC-LC/HE-AAC audio), and `.hevc` (HEVC Annex-B); MP4/WebM/MKV/MOV are the
  audio-bearing render formats.
- **Audio profiles (remaining limits):** Ogg Vorbis encode supports mono/stereo
  only (1-8 channel Vorbis decode is supported; Vorbis encode >2 channels is
  not implemented); HE-AAC v1 (mono/stereo) is supported in ADTS, M4A, and
  H.264+MP4 with explicit hierarchical SBR signaling and no gapless edit-list
  trim, but HE-AAC v2/PS is not implemented; MP3 encode supports mono/stereo
  only; FLAC supports 8/16/24/32-bit, 1-8 channels, 8-192 kHz; Ogg FLAC
  inherits the same FLAC profiles through the Ogg mapping version 1.0
  (8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended APIs; legacy wrapper
  PCM16 mono/stereo 8-96 kHz), with one native FLAC frame per Ogg packet; FLAC
  in MP4/M4A inherits the same FLAC profiles with one FLAC frame per MP4
  sample, audio-only muxing (no video+FLAC mux), and no gapless edit lists or
  cover-art semantics beyond metadata validation; ALAC supports 16/24-bit PCM
  mono/stereo at 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) with
  one ALAC frame per MP4 sample, audio-only muxing (no video+FLAC/ALAC mux),
  and no gapless edit lists or cover-art semantics; Opus in MP4/M4A uses the
  same 48 kHz PCM16 1-8-channel Opus profile (mapping family 0 mono/stereo,
  family 1 multichannel), writes an audio-only `Opus`/`dOps` mux with one
  20 ms packet per sample, pre-skip 120 and a trimmed final `stts` sample so
  `mdhd` duration equals pre-skip plus input frames (no edit list), and decodes
  with exact pre-skip/trailing trim; Ogg Opus encode requires 48 kHz and 1-8
  channels. Raw AC-3 and E-AC-3 are decode-only v1 (no encoder): AC-3 accepts
  bsid 8..=10 at 8-48 kHz and E-AC-3 bsid 11..=16 at 16-48 kHz, all layouts
  mono through 5.1 (1..=6 channels) in WAV/SMPTE order without downmix;
  E-AC-3 decodes only independent primary substream 0 (dependent substreams
  and further programs are validated and skipped, so 7.1 decodes as its 5.1
  core), with adaptive hybrid transform, enhanced coupling, and reserved
  stream type 3 typed unsupported; CRC verification, dynamic-range/dialnorm
  compression, and transient pre-noise processing are not applied. Raw WavPack
  (`.wv`) is decode-only lossless v1 (no encoder) via pure-Rust `wavicle` 0.1.0:
  block version `0x402..=0x410`, mono/stereo, 16/24/32-bit integer PCM and
  32-bit float, deterministic PCM16, bounded to 256 MiB coded/64,000,000 PCM
  samples/1,000,000 blocks; hybrid/lossy, DSD, `.wvc`/shaping metadata, >2
  channels, pre-4.0 versions, 8-bit integer, and non-32-bit float return typed
  unsupported; malformed/truncated/overrun/no-audio/trailing input returns
  typed decode.
- **Multi-logical-stream Ogg CLI:** `codec ogg` decodes WAV output with
  `--stream INDEX` (0-based BOS order) or `--serial U32` (mutually exclusive,
  default first stream); probe/info includes additive `stream_count`. Library
  APIs expose all streams and by-serial decode (see below).

## TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, HEIF/QOI, JPEG XL, JPEG 2000, Netpbm, PSD, CUR, XBM, XPM, PCX, Sun Raster, SGI RGB, XWD, PICT, DPX, Cineon, EMF, and WMF details

- **PNG 16-bit** (`Png16Frame`/`decode_png16`/`encode_png16`,
  `decode_png_hdr`/`encode_png_hdr`, pure-Rust `png` 0.18): `decode_png16`
  returns row-major straight-alpha RGBA16 samples interpreted as sRGB-encoded
  sRGB primaries; grayscale expands to R=G=B and missing alpha becomes 65535.
  `decode_png_hdr` returns linear f32 RGBA `HdrFrame` via the standard sRGB
  EOTF (alpha linear `a/65535`); `encode_png_hdr` converts linear `HdrFrame`
  with the sRGB OETF and clamps linear RGB [0,1] (NaN/negative -> 0, >=1 and
  +infinity -> 65535) and alpha linearly [0,1] (no premultiplication).
  `encode_png16` writes a deterministic `Compression::Balanced` 16-bit RGBA
  PNG preserving every sample exactly. `decode_png` keeps its RGBA8 contract
  (`EXPAND | STRIP_16` high-byte normalization), and `codec probe` reports
  PNG IHDR `image_bits_per_channel` (1/2/4/8/16) and `image_color_type`
  (`grayscale`/`rgb`/`indexed`/`grayscale_alpha`/`rgba`). 1/2/4/8-bit and
  indexed inputs are rejected by the 16-bit APIs with typed `unsupported`;
  truncated/malformed/bad-CRC input returns typed `decode`; side >16,384,
  pixels >64 Mi, buffers >256 MiB, and png-crate intermediate allocations
  >64 MiB return typed `unsupported`.
- **TIFF** (`decode_tiff`/`encode_tiff`, pure-Rust `tiff` 0.11.3, MIT,
  `default-features = false` with only `deflate` and `lzw`): BigTIFF is
  accepted by the decoder; multi-page files deterministically decode the first
  page only. Encode writes a deterministic single-page little-endian baseline
  TIFF with one uncompressed RGBA8 strip. Malformed/truncated input returns
  `decode`; unsupported compression/color/sample layouts and limits return
  `unsupported`.
- **OpenEXR** (`decode_exr`/`HdrFrame`/`hdr_to_frame`/`decode_exr_rgba8`,
  `encode_exr`/`encode_exr_rgba8`, pure-Rust `exr` 1.74.3, BSD-3-Clause,
  `default-features = false`, single-threaded/non-parallel decode):
  `decode_exr` returns linear f32 straight-alpha RGBA pixels. When A is absent
  alpha is 1.0; Y expands to R=G=B. `hdr_to_frame`/`decode_exr_rgba8` map NaN
  and negative linear channels to 0, values >= 1 (including +infinity) to
  255, otherwise apply the standard sRGB OETF and round to nearest 8-bit;
  alpha is clamped to [0,1] linearly and rounded to nearest (no sRGB transfer,
  no premultiplication). `encode_exr` writes deterministic uncompressed
  scanline float32 RGBA; `encode_exr_rgba8` linearizes RGB with the sRGB EOTF
  and stores alpha as `a/255`. Third-party notice texts are in
  [docs/third-party/](third-party/README.md).
- **Radiance HDR** (`decode_hdr`/`decode_hdr_rgba8`/`encode_hdr`/`encode_hdr_rgba8`,
  pure Rust, no external dependency): accepts `#?RADIANCE` or `#?RGBE`,
  `FORMAT=32-bit_rle_rgbe` or `32-bit_rle_xyze`, and signed X/Y resolution
  tokens in either axis order (standard `-Y H +X W` plus the other sign/order
  combinations normalized to top-left row-major). New-style RLE requires the
  `2 2 hi lo` marker and width 8..=32767; otherwise old-style/raw scanlines
  decode (`[1,1,1,count]` repeats the previous pixel `count` times). RGBE
  converts with `component * 2^(e-136)`; XYZE converts the same way to CIE
  XYZ then applies the D65 linear-sRGB matrix (`R=3.2404542X-1.5371385Y-0.4985314Z`,
  `G=-0.9692660X+1.8760108Y+0.0415560Z`, `B=0.0556434X-0.2040259Y+1.0572252Z`).
  `decode_hdr` returns linear f32 RGBA with alpha 1.0;
  `decode_hdr_rgba8`/`hdr_to_frame` clamp RGB [0,1], apply the sRGB OETF, and
  set alpha 255. `encode_hdr` writes deterministic `32-bit_rle_rgbe` with
  new-style RLE for widths 8..=32767 and raw RGBE otherwise; NaN/negative
  channels become 0, +infinity clamps to the largest RGBE value, alpha is
  discarded. `encode_hdr_rgba8` linearizes sRGB RGB8 and discards alpha.
  Malformed/truncated headers, scanlines, RLE streams, and trailing data
  return typed `decode`; unsupported `FORMAT=` values and limits return
  `unsupported`.
- **ICNS** (`decode_icns`/`encode_icns`, pure Rust, no external dependency):
  strict `icns` magic and big-endian total length (trailing bytes rejected),
  <=256 entries, each bounded by its 8-byte header/declared length. PNG-bearing
  entries `icp4` (16), `icp5` (32), `icp6` (64), `ic07` (128), `ic08`
  (256), `ic09` (512), `ic10` (1024), `ic11` (32), `ic12` (64), `ic13`
  (256), `ic14` (512) decode through the PNG codec and must match their
  nominal dimensions. Legacy `ic04`/`ic05` accept PNG or `ARGB` + four
  PackBits-like RLE channels (alpha, red, green, blue); `is32`/`il32`/
  `ih32`/`it32` accept PNG or three RGB RLE channels (with `it32` skipping
  its ignored 4-byte header); `icp4`/`icp5` also accept legacy RGB RLE;
  `s8mk`/`l8mk`/`h8mk`/`t8mk` are raw 8-bit masks applied to matching
  legacy RGB entries. RLE control `0..=127` is `control+1` literals;
  `128..=255` repeats the next byte `control-128+3` times. Selection:
  largest area, highest bit depth (PNG/legacy ARGB = 32, legacy RGB = 24),
  lowest index; masks are not selectable. JPEG 2000 payloads and unsupported
  entry types (including metadata `TOC `/`icnV`/`name`) are typed
  `unsupported`. Encode writes deterministic single-entry PNG-bearing ICNS for
  square RGBA8 frames with sides 16, 32, 64, 128, 256, 512, or 1024 mapped to
  `icp4`/`icp5`/`icp6`/`ic07`/`ic08`/`ic09`/`ic10`, preserving alpha.
- **AVIF** (`decode_avif`/`encode_avif`, pure Rust using the existing
  `rav1e`/`rav1d` AV1 adapters and an in-repo ISO BMFF parser/muxer, no new
  dependency): decode accepts `ftyp` brands `avif` (or compatible `avif`;
  `avis` is typed unsupported animated), `meta` with `hdlr` (`pict`),
  `pitm`, `iloc` (version 0/1/2, offset/length/base_offset/index sizes
  0/4/8, construction_method 0 file offsets in `mdat`), `iinf`/`infe`
  (version 2/3), and `iprp`/`ipco`/`ipma` properties `ispe`, `pixi`,
  `av1C`, `colr` nclx, and `auxC`. One primary `av01` still item is
  decoded through `rav1d` I420 (8-bit 4:2:0) using colr nclx BT.709/BT.601
  limited or full range (default BT.709 limited); optional monochrome
  full-range alpha auxiliary item (`auxC` `urn:mpeg:mpegB:cicp:systems:auxiliary:alpha`)
  is decoded through `rav1d` I400 and written to alpha (limited-range alpha
  sequence headers are expanded, though AVIF alpha shall be full range).
  `av1C` configOBUs are validated; if an item data payload lacks its
  sequence header, a single sequence header in configOBUs is prepended. Encode
  writes deterministic `ftyp(avif/mif1/miaf)`, `meta(hdlr/pitm/iloc/iinf/iprp)`,
  and `mdat` boxes for exact RGBA8 dimensions (odd/tiny sizes use rav1e
  still_picture + reduced header at exact dimensions), a BT.709 limited 4:2:0
  primary with `av1C` fields derived from the encoded sequence header and
  `colr` nclx (1/1/1, limited), and when any pixel alpha != 255 a
  full-range monochrome alpha auxiliary item with its own `ispe`/`pixi`(1x8)/
  `av1C`/`auxC`. Quality is the 1..=100 AV1 scale (quantizer = 255 -
  quality*251/100; CLI default 80). Bounds: side <= 16,384 px, pixels
  <= 64 Mi, input/output <= 256 MiB, <=4096 items/properties/extents; all
  parse arithmetic is checked and malformed/truncated/trailing data returns
  typed `decode`, while unsupported features/limits return `unsupported`.
- **HEIF/HEIC** (`decode_heif`/`encode_heif`, pure Rust reusing the existing
  ISO BMFF helpers, HEVC encoder/decoder, and `build_hvcc`/hvcC parser, no new
  dependency): decode accepts `ftyp` major or compatible brands heic/heix/hevc/
  hevx/mif1/msf1 (`avif`/`avis` routes to AVIF/returns unsupported), `meta`
  with `hdlr` (`pict`), `pitm`, `iloc` v0-2 (file offsets in `mdat` only),
  `iinf`/`infe` v2-3, and `iprp`/`ipco`/`ipma` properties `ispe`, `hvcC`,
  `pixi`, `colr` nclx, and `auxC`. The primary item must be `hvc1` or `hev1`;
  `hvcC` is parsed by the shared bounded hvcC parser plus strict Main 8-bit
  4:2:0 profile/chroma/bit-depth checks (hvcC fields and SPS header), and the
  primary item's 1/2/4-byte length-prefixed NAL units are appended after the
  `hvcC` parameter sets to reconstruct Annex-B for the existing HEVC decoder.
  Exactly one still picture is required; SPS dimensions must match `ispe`
  (allowing the one-pixel odd-dimension pad cropped by the NinoCut dimension
  SEI). `colr` nclx SDR BT.709/BT.601 limited/full range selects 4:2:0 to
  RGBA8 conversion (default BT.709 limited); HDR transfer/primaries, identity
  matrix, and ICC/`prof`/`rICC` colour are typed unsupported. Alpha auxiliary
  items (single or multiple) are rejected as unsupported because the native
  HEVC decoder/encoder has no monochrome support. Encode requires an opaque
  RGBA8 frame (alpha 255), runs the existing HEVC Main encoder/path for one
  still frame, builds `hvcC` via `build_hvcc`, and writes deterministic
  `ftyp(heic/mif1)` + `meta(hdlr/pitm/iloc/iinf/iprp)` + `mdat` with `ispe`,
  `hvcC`, `pixi` (3x8), and BT.709 limited `colr` nclx; quality is 1..=100
  (CLI default 80). Probe reports container `heif`, `video_codec` `heif`,
  `image_bits_per_channel: 8`, `video_pixel_format: yuv420p`, dimensions, and
  `frame_count: 1`. Bounds: side <= 16,384 px, pixels <= 64 Mi, input/output
  <= 256 MiB, <=4096 properties/items/extents.
- **QOI** (`decode_qoi`/`encode_qoi`, no new dependency): decode validates the
  14-byte header (`qoif` magic, big-endian width/height, channels 3 or 4,
  colorspace 0/1), bounds dimensions before allocation, and decodes
  INDEX/DIFF/LUMA/RUN/RGB/RGBA chunks with u8 wrapping arithmetic and the
  standard 64-entry index. Runs that exceed the remaining pixel count, short
  chunk payloads, missing/invalid end markers, and trailing bytes return typed
  `decode`; invalid headers return `decode`, resource limits `unsupported`.
  Encode writes colorspace 0, channels 3 for opaque frames and 4 when any
  alpha differs from 255, the standard hash index and opcode selection, and the
  8-byte end marker; output length is enforced incrementally against 256 MiB.
  Probe reports container `qoi`, `video_codec` `qoi`, width/height,
  `frame_count: 1`, `image_bits_per_channel: 8`, `image_color_type`
  `rgb`/`rgba`, `image_channels` 3/4, and `image_colorspace`
  `srgb`/`linear`.
- **JPEG XL** (`decode_jxl`/`probe_jxl`, decode-only v1, pure-Rust `jxl-oxide`
  0.12.6, MIT OR Apache-2.0, `default-features = false` so there is no rayon/
  threading, no C/CMS library, and no FFI): accepts a bare codestream (`ff 0a`)
  or a JPEG XL box container (strict 12-byte signature box `00 00 00 0c 'JXL '
  0d 0a 87 0a`). Header parsing feeds bytes in chunks to
  `JxlImage::builder().build_uninit()` with an `AllocTracker` capped at
  `MAX_JXL_WORKING_BYTES` (512 MiB) so probing does not allocate frame buffers;
  it validates the pre-orientation and orientation-applied dimensions, then
  reports the metadata. Decode feeds the whole input, requires
  `is_loading_done()` (a truncated stream or missing frame 0 is typed
  `decode`), requests sRGB output with relative rendering intent,
  renders frame 0, applies orientation, and converts samples to straight-alpha
  RGBA8 (`(value * 255 + 0.5)` clamped, non-finite samples to 0). Grayscale
  expands to opaque RGBA8; if the first alpha extra channel is marked
  associated, color samples are divided by alpha to produce straight alpha;
  extra channels other than the first alpha are ignored. CMYK inputs (Black
  extra channel) return typed `unsupported`; jxl-oxide errors mentioning
  limits, memory/allocation, unsupported features, CMS/colour management, or
  ICC are mapped to typed `unsupported`, and other parse/bitstream/truncated
  errors to typed `decode`. Probe reports container/format/video_codec `jxl`,
  orientation-applied width/height, `frame_count: 1` for non-animated files
  (omitted when animation metadata is present), `image_bits_per_channel` from
  the header bit depth, `image_color_type`
  (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/`cmyk_alpha`),
  `image_channels` (color + Black + alpha), and `image_colorspace`
  (`rgb`/`gray`/`xyb`/`unknown`, or `cmyk` when a Black channel exists).
  Bounds: side <= 16,384 px, pixels <= 64 Mi, input/output <= 256 MiB,
  working allocations <= 512 MiB. There is no encoder.
- **JPEG 2000** (`decode_jpeg2000`/`encode_jpeg2000`/`encode_jpeg2000_j2k`/
  `probe_jpeg2000`, pure-Rust `oxideav-jpeg2000` 0.0.22, MIT,
  `default-features = false`): accepts raw Annex A codestreams starting with
  `SOC`+`SIZ` (`ff 4f ff 51`) and JP2/JPH files starting with the 12-byte
  Signature box (`00 00 00 0c 'jP  ' 0d 0a 87 0a`); truncated signature
  prefixes and any other input are typed `decode`. Decode uses
  `DecodeOptions::new().with_strict(true)` with `max_width`/`max_height`
  16,384, `max_pixels` 64 Mi, `max_bytes` 512 MiB (decoder working set: sum
  of per-component `w*h*4` planes), `reduce` 0 and all layers, rejects inputs
  over 256 MiB, validates output dimensions and RGBA8 size <=256 MiB, and
  normalizes `to_rgba8()` straight-alpha output. `LimitExceeded`, `Unsupported`
  and `NotImplemented` map to typed `unsupported`; malformed/truncated input,
  trailing bytes after EOC, `ihdr`/`SIZ` mismatch and other parse/bitstream
  errors map to typed `decode`. Header-only probe calls `info()` (without
  decoding sample planes), enforces the same 256 MiB input and dimension
  bounds itself (because `info()` does not apply limits), and reports
  container/format/video_codec `jpeg2000`, width/height, `has_video: true`,
  `frame_count: 1`, `image_bits_per_channel`, `image_color_type`
  (`grayscale`/`grayscale_alpha`/`rgb`/`rgba`/`indexed`/`yuv`/`yuva`),
  `image_channels` (component count), and `image_colorspace`
  (`rgb`/`gray`/`ycbcr`/`unspecified`; JP2 sRGB/gray colr maps to `rgb`/`gray`,
  raw 3-component J2K defaults to `unspecified`, YUV/BT.601 maps to `ycbcr`).
  Encode is deterministic lossless via `encode_rgba8` with
  `EncodeOptions::default()` (reversible 5-3, MCT auto, 3 decomposition
  levels, 64x64 code-blocks, 1 layer, LRCP), writes JP2 by default
  (`encode_jpeg2000`) or a raw codestream with `Container::J2k`
  (`encode_jpeg2000_j2k` for `.j2k`/`.j2c`), enforces side <=16,384, pixels
  <=64 Mi and output <=256 MiB, and never emits `.jph` (HTJ2K encode is not
  supported). Bounds: input/output <=256 MiB, 16,384 side, 64 Mi pixels,
  512 MiB working set. Not a render output extension.
- **Netpbm** (`decode_netpbm`/`encode_netpbm`, no new dependency): token/header
  parser accepts P1/P2/P3 ASCII with comments and whitespace, P4/P5/P6 binary
  with a single whitespace delimiter (CRLF counted as one line ending), and P7
  PAM CRLF/LF line headers with comments/blank lines. Dimensions and MAXVAL are
  validated before allocation; P4 rows use `(width+7)/8` bytes with ignored
  padding bits; binary raster lengths must match exactly. MAXVAL 0 or sample >
  MAXVAL is `decode`; MAXVAL >255, unknown PAM tuple types, and limits are
  `unsupported`; malformed/truncated/trailing data is `decode`. Output is
  straight-alpha RGBA8. Encode writes deterministic `P6\n<width> <height>\n255\n`
  followed by RGB8 bytes and drops alpha. Probe reports container
  `netpbm`, `video_codec` `netpbm`, dimensions, `frame_count: 1`,
  `image_bits_per_channel: 8`, source `image_channels`, and
  `image_color_type`. Bounds: side <= 16,384 px, pixels <= 64 Mi, input/output
  <= 256 MiB.
- **PSD** (`decode_psd`/`encode_psd`, no new dependency): header parsing
  validates `8BPS`, version 1 (PSB version 2 typed `unsupported`), zeroed
  reserved bytes, channels 1..=56, positive dimensions bounded to 16,384 px
  per side and 64 Mi pixels, depth 8/16 (1/32 and invalid depths rejected),
  color mode RGB/Grayscale/CMYK (bitmap/indexed/duotone/Lab/multichannel
  typed `unsupported`), and minimum channels per mode. Color mode data, image
  resources, and layer/mask sections are length-checked and skipped (flattened
  composite only). Compression 0 Raw and 1 RLE/PackBits are decoded with
  channel-planar samples; RLE validates the channel-major per-row 2-byte
  length table, exact payload length (truncation/trailing rejected), and
  strict PackBits literal/repeat/no-op (`0x80`) rows with overflow and exact
  row-length checks. ZIP compressions (2/3) and unknown values return typed
  `unsupported`. 16-bit big-endian samples take the high byte; the exact
  base+1 channel conventions above determine alpha; extra channels are validated but
  ignored opaque. CMYK converts to RGB with
  `((255 - c) * (255 - k) + 127) / 255` (rounded to nearest). Encode writes
  deterministic minimal PSD v1 RGB8/RGBA8 with empty sections and Raw planar
  channels (3 opaque or 4 straight alpha), lossless for RGBA8. Probe reports
  container `psd`, `video_codec` `psd`, dimensions, `frame_count: 1`,
  `image_bits_per_channel` 8/16, source `image_channels`,
  `image_color_type`, `image_color_mode`, and `image_compression`.
  Bounds: side <= 16,384 px, pixels <= 64 Mi, input/output <= 256 MiB.

## Ogg container, Opus, Vorbis, and FLAC

The Ogg path uses a pure-Rust page muxer/parser (CRC32, lacing, continuation,
BOS/EOS pages, deterministic serial `0x4E494E4F` ("NINO"), granule positions,
bounded pages/bytes):

- **Ogg Opus encode** takes 48 kHz PCM16 and supports 1-8 channels: mono/stereo
  use RFC 7845 mapping family 0; 3-8 channels use mapping family 1 with the
  standard Vorbis channel layout (channel order FL, FC, FR, RL, RR, LFE for
  5.1). It emits deterministic 20 ms CELT-only Opus packets, `OpusHead`
  (version 1, pre-skip 120), and `OpusTags` (vendor `NinoCut`). Library
  quality is 0..=100; CLI flags restrict to 1..=100 (default 80). For
  mono/stereo the existing quality mapping targets 24-96 kbps mono and
  32-160 kbps stereo.
- **Ogg Opus decode** applies pre-skip and EOS granule trimming, supports
  mapping family 0/1 (1-8 channels) including nonstandard family-1 layouts via
  the multistream decoder, and is bounded in samples and bytes.
- **Opus in MP4/M4A** (`encode_opus_m4a`, `encode_opus_mp4`, `decode_opus_m4a`,
  `decode_opus_mp4`, `decode_m4a`/`decode_audio_track` `Opus` routing):
  deterministic pure-Rust Opus-in-ISO-BMFF v1 for audio-only `.m4a` (`M4A `
  major, `isom`/`mp42` compatible) and `.mp4` (`isom` major, `isom`/`mp41`
  compatible). Encode reuses the existing Opus encoder (48 kHz PCM16, 1-8
  channels, mapping family 0 mono/stereo and family 1 standard multichannel
  layout, 20 ms CELT-only packets, quality 0..=100, CLI 1..=100 default 80)
  and writes one `trak` (`soun`, `SoundHandler`, `smhd`, `dinf`, `stbl`), an
  `Opus` sample entry (16-bit samples, 48000 Hz, `channelcount` matching the
  mapping) with exactly one version-0 `dOps` OpusSpecificBox (big-endian
  `PreSkip` 120, `InputSampleRate` 48000, `OutputGain` 0, mapping family 0/1
  and channel mapping), one Opus packet per MP4 sample in `mdat`, one sample
  per chunk (`stsc`/`stco`/`stsz`), 48000 Hz media timescale, run-length
  `stts` durations of 960 samples with a trimmed final sample so the `mdhd`
  duration equals pre-skip plus the exact input frame count, `mvhd`/`tkhd`
  durations rounded down to milliseconds, and no edit list. Decode strictly
  validates the `Opus` sample entry (`samplesize=16`, entry rate 48000,
  `channelcount` equal to `dOps` channels, 1-8 channels), exactly one `dOps`
  (version 0, output gain 0, valid mapping family/layout reconstructed as an
  `OpusHead` and checked by `parse_opus_head_ogg`), rejection of encrypted
  entries (`encv`/`enca`/`sinf`/`schm`/`tenc`) and fragmented `mvex`, media
  timescale 48000, `mdhd` duration equal to the `stts` sum, sample/chunk
  tables, nonempty samples, coded bytes within 256 MiB, and feeds the packets
  to the bounded Opus decoder with final granule equal to the `stts` sum and
  pre-skip trim (decoded PCM sample cap 64,000,000). `codec probe` reports
  container `mp4`, `audio_codec: opus`, `audio_sample_rate: 48000`, channels,
  no `audio_bits_per_sample` (or null), and `audio_sample_frames`/duration
  after subtracting pre-skip (stored `mdhd` duration shorter than pre-skip is
  an error). Library decode wrappers return `AudioBuffer`; `codec convert`
  writes/reads `.m4a`/`.mp4` via `--codec opus` (labels `opus-m4a`/`opus-mp4`),
  and `audio analyze`/`audio master`/`audio effect` and timeline/asset audio
  decode use the native path. Audio-only muxing: no video track, no multi-track,
  no edit list or cover art, in-memory bounded API only.
- **Ogg Vorbis encode** uses the pure-Rust libvorbis-port encoder
  (`zvidlib-vorbis-encoder`) in VBR mode. It accepts mono/stereo PCM16 at
  8000..=192000 Hz, maps `quality 0..=100` to the Vorbis quality knob
  0.0..=1.0 (CLI 1..=100 default 80), writes the standard three Vorbis headers
  (identification alone on the BOS page, comment and setup together on the
  second page when they fit), vendor `NinoCut`, per-packet granule positions
  and EOS granule trimming for gapless decode, and is deterministic. Channels
  other than mono/stereo and rates outside 8-192 kHz return `Unsupported`;
  quality > 100 returns `Encode`.
- **Ogg Vorbis decode** uses pure-Rust Symphonia crates to produce bounded
  PCM16 audio with 1-8 channels at the stream's source sample rate. Decoded f32
  samples are converted by `round(x * 32768)` clamped to i16; gapless trimming
  uses Symphonia packet trims and the EOS granule position. Output channels are
  in Vorbis channel order (for 5.1: FL, FC, FR, RL, RR, LFE).
- **Ogg FLAC mapping version 1.0** (`encode_ogg_flac`,
  `encode_ogg_flac_extended`, `decode_ogg_flac`, `decode_ogg_flac_extended`,
  `decode_ogg_flac_stream_extended`, `probe_ogg_flac`): a bounded,
  deterministic pure-Rust muxer/demuxer reusing the existing native FLAC
  codec and Ogg page machinery. Encode emits fixed serial `0x4E494E4F`, a
  51-byte identification header (`0x7F "FLAC"`, major 1, minor 0, big-endian
  header-packet count 1, `"fLaC"`, STREAMINFO metadata block with its 4-byte
  header and last flag clear) alone on the 79-byte BOS page with granule 0, a
  single `VORBIS_COMMENT` metadata packet (vendor `NinoCut`, no comments, last
  flag set), one native FLAC frame per Ogg packet with cumulative sample-count
  granules, and EOS on the last page. Decode validates mapping major/minor
  version, first-page shape, declared or unknown (`0`) header-packet count,
  metadata block types and lengths (first metadata packet must be
  `VORBIS_COMMENT` with a structurally valid vendor/comment list; PADDING,
  APPLICATION, and other known/unknown blocks are skipped bounded), STREAMINFO
  block sizes/format/total samples, exactly one complete FLAC frame per audio
  packet including frame header CRC-8, frame CRC-16, sequential frame/sample
  numbers, final granule equal to the summed frame sample count and STREAMINFO
  totals, page sequence/CRC/BOS/EOS/continued flags through the shared Ogg
  parser, and all Ogg/FLAC byte/page/packet/sample/duration bounds; it then
  reconstructs a native FLAC stream for the existing bounded FLAC decoder.
  `encode_ogg_flac`/`decode_ogg_flac` mirror the native legacy wrapper
  (PCM16 mono/stereo 8-96 kHz); the extended APIs support 8/16/24/32-bit,
  1-8 channels, 8-192 kHz exactly as the native FLAC extended codec. No Ogg
  FLAC cover-art/application block semantics beyond validation/skipping; no
  streaming API (in-memory bounded only). CLI `codec ogg --codec flac` writes
  `.ogg`/`.oga` from WAV, decode auto-detects FLAC and writes WAV preserving
  PCM bit depth, `codec convert` labels Ogg FLAC input/output `ogg-flac`,
  and probe reports container `ogg` with `audio_codec: flac`.
- **FLAC in MP4/M4A** (`encode_flac_m4a`, `encode_flac_mp4`,
  `encode_flac_m4a_extended`, `encode_flac_mp4_extended`, `decode_flac_m4a`,
  `decode_flac_mp4`, `decode_flac_m4a_extended`, `decode_flac_mp4_extended`,
  `decode_m4a`/`decode_native_mp4` `fLaC` routing): bounded deterministic
  pure-Rust ISO BMFF mapping 0.0.4. Encode writes `ftyp` (`M4A ` major with
  `isom`/`mp42` compatible brands for `.m4a`; `isom` major with
  `isom`/`mp41` for `.mp4`), one `trak` (`soun`, `SoundHandler`, `smhd`,
  `dinf`, `stbl`), an `fLaC` sample entry whose `channelcount` and
  `samplesize` match STREAMINFO and whose 16.16 `samplerate` is the native rate
  for <=65535 Hz, repeatedly halved for high rates (96/192 kHz -> 48000, 176.4
  kHz -> 44100), or 65535 Hz for unusual odd rates (STREAMINFO is
  authoritative), plus exactly one version-0 flags-0 `dfLa` FullBox carrying a
  single STREAMINFO metadata block with the last-metadata-block flag set
  (34-byte payload, 50-byte `dfLa` box). `mdat` holds one complete FLAC frame
  per MP4 sample; `stsd/stts/stsc/stsz/stco` describe frames with
  one-sample-per-chunk tables, `stts` run-length durations equal to FLAC frame
  block sizes, `mdhd` timescale = native sample rate and duration = total
  samples, `mvhd` timescale 1000, and no `stss`/edit list. STREAMINFO total
  samples are written concretely; output is deterministic and bounded by
  MP4 sample cap (1,000,000) and FLAC coded-byte/PCM-sample limits (256 MiB /
  32,000,000 samples). Decode accepts standard external variations: optional
  leading `fLaC` marker inside `dfLa`, additional metadata blocks after
  STREAMINFO (max 4096 blocks, bounds validated and preserved in the
  reconstructed native FLAC stream; no cover-art/comment semantics beyond
  bounds), high-rate sample-entry rate mismatch (STREAMINFO authoritative),
  and either `stco` or `co64` chunk offsets. It strictly validates sample
  entry type `fLaC` (rejecting encrypted `enca`/`sinf` and other audio
  entries), exactly one `dfLa` FullBox (version 0, flags 0, first metadata
  block STREAMINFO, last-flag terminator, no trailing bytes/duplicate
  STREAMINFO/type 127, 256 MiB metadata/stream cap), entry channel/bit-depth
  match, and one complete FLAC frame per sample with sync, CRC-8, CRC-16,
  sequential frame numbers, and STREAMINFO total agreement before delegating
  to the existing bounded FLAC decoder. Audio-only muxing: no video track is
  written and no video+FLAC MP4 encoder exists; external MP4 files with a FLAC
  audio track alongside supported video can route the track through
  `decode_native_mp4`/`decode_m4a` when it fits the PCM16 wrapper profile
  (`decode_flac_m4a_extended` covers all profiles). CLI `codec convert`
  writes `.m4a`/`.mp4` with `--codec flac` (plain `.m4a` remains HE-AAC
  v1; `.mp4` requires `--codec flac`), labels output `flac-m4a`/`flac-mp4`
  and FLAC input `flac-m4a`/`flac-mp4`; `codec flac` supports WAV <->
  `.flac`/`.m4a`/`.mp4` preserving PCM bit depth to WAV; probe reports
  container `mp4`, `audio_codec: flac`, and additive
  `audio_bits_per_sample`.
- **ALAC in MP4/M4A** (`encode_alac_m4a`, `encode_alac_mp4`,
  `encode_alac_m4a_extended`, `encode_alac_mp4_extended`, `decode_alac_m4a`,
  `decode_alac_mp4`, `decode_alac_m4a_extended`, `decode_alac_mp4_extended`,
  `AlacAudio`/`AlacConfig`, `decode_alac_frames`/`decode_alac_frame_channels`,
  `encode_alac_frames`, `decode_m4a`/`decode_native_mp4` `alac` routing):
  bounded deterministic pure-Rust ALAC codec and ISO BMFF mapping. The
  codec's canonical `AlacConfig` (`ALACSpecificConfig`, 24 bytes; `parse`
  accepts the raw config or the 36-byte `alac` FullBox) validates
  `compatibleVersion`=0, `frameLength` 1..=65536, 16/24-bit samples,
  mono/stereo channels, 8000..=192000 Hz, `pb`/`mb`/`kb` (`kb` <=24, or 0
  only when no compressed frame is present), `maxRun` (0 or <= `frameLength`),
  bounded `maxFrameBytes` (256 MiB cap; 0 or <4 rejected when nonzero/too
  small), and `avgBitRate` (0 or <= 2x uncompressed). The decoder handles
  standard ALAC frames: 3-bit element tags SCE (0, mono) and CPE (1, stereo),
  4-bit instance, 12-bit unused field, per-channel predictor
  (`prediction_type` 0..=15 with 15 meaning no prediction, `lpc_quant`,
  `rice_history_mult`, `lpc_order` 0..=31, 16-bit signed LPC coefficients),
  adaptive Rice/escape residuals with history, signed/unsigned mapping, stereo
  decorrelation shifts/weights, 16/24-bit extra bits and sign extension,
  zero runs limited by `maxRun`, END tag 7, and trailing current-byte padding.
  Unknown element tags (2..=6), nonzero instance/reserved fields, zero or
  oversized sample counts, order >= frame length, zero quant, unsupported
  decorrelation shifts with nonzero weights, unexpected extra bits, missing/
  extra channels, missing END, or more than 7 trailing bits return typed
  `decode` errors; compressed frames with `kb`=0 return `unsupported`. The
  deterministic encoder emits canonical SCE/CPE headers and per-frame
  first-order predictor (order 31 with 31 zero coefficients, `prediction_type`
  0, quant 1, history 4) Rice/escape residuals or verbatim frames, choosing
  the smaller representation per frame, and sets `maxFrameBytes` to the
  actual maximum chosen frame size; 24-bit samples use high-16 + low-8 extra
  bits; stereo uses `(0,0)`/`(1,1)`/`(31,1)`/`(0,1)` decorrelation decisions.
  Encode writes `ftyp` (`M4A ` major with `isom`/`mp42` for `.m4a`; `isom`
  major with `isom`/`mp41` for `.mp4`), one `trak` (`soun`, `SoundHandler`,
  `smhd`, `dinf`, `stbl`), an `alac` sample entry (28-byte body after the box
  header: 6 reserved bytes, data reference index, 8 reserved bytes,
  `channelcount`, `samplesize`, 16-bit pre-defined/reserved, 16.16
  `samplerate` - 0 above 65535 Hz, cookie authoritative) with exactly one
  version-0 flags-0 `alac` magic-cookie child atom (36-byte FullBox wrapping
  the 24-byte config; 28-byte body), `mdat` one ALAC frame per MP4 sample,
  `stsd/stts/stsc/stsz/stco` with one-sample-per-chunk tables, `stts`
  durations equal to frame block sizes, `mdhd` timescale = native sample rate,
  `mvhd` timescale 1000, and no `stss`/edit list. Output is deterministic and
  bounded by the MP4 sample cap (1,000,000) and ALAC coded-byte/PCM-sample
  limits (256 MiB / 32,000,000 samples). Decode validates the sample entry
  type `alac` (rejecting `enca`/`sinf`/`schm`/`tenc` encrypted markers and
  other audio entries as `unsupported`), exactly one `alac` child of 28-byte
  body (version 0, flags 0; missing/duplicate/malformed cookie `decode`),
  sample-entry `channelcount`/`samplesize` match and 16.16 rate match when
  the cookie rate is <=65535 Hz (cookie authoritative above), chunk offset
  ranges (`stco`/`co64`) within `mdat`, nonempty samples <= `maxFrameBytes`,
  total coded <=256 MiB, and each frame through the bounded ALAC decoder;
  external ALAC tracks alongside supported video can route through
  `decode_m4a` when they fit the PCM16 wrapper profile. Audio-only muxing:
  no video track, no multi-track/fragmented (`mvex`) MP4, no cover art, no
  edit lists, bounded in-memory API only. CLI `codec convert` writes
  `.m4a`/`.mp4` with `--codec alac` (plain `.m4a` remains HE-AAC v1; `.mp4`
  requires `--codec flac` or `--codec alac`), labels output
  `alac-m4a`/`alac-mp4` and ALAC input `alac-m4a`/`alac-mp4`; `codec alac`
  supports WAV <-> `.m4a`/`.mp4` preserving PCM bit depth to WAV; probe
  reports container `mp4`, `audio_codec: alac`, and additive
  `audio_bits_per_sample`.
- **Multi-logical-stream API:** `ogg_stream_serials(bytes)` lists serials in
  BOS-page order, `decode_ogg_streams(bytes)` returns one `AudioBuffer` per
  logical stream in BOS order, and `decode_ogg_stream(bytes, serial)` decodes
  one stream by serial from single-stream, multiplexed, or chained files.
  `decode_ogg`, `decode_ogg_opus`, and `decode_ogg_vorbis` accept exactly
  one logical stream and reject multiple streams with `Unsupported`. CLI
  `codec ogg <in> <out> [--stream INDEX] [--serial U32]` decodes Ogg
  Opus/Vorbis/FLAC to WAV:
  `--stream INDEX` selects the N-th logical stream in BOS order (0-based),
  `--serial U32` selects by serial; the flags are mutually exclusive, default
  to the first stream, reject encode paths with typed `invalid_argument`, and
  out-of-range selections fail typed `not_found`. Payload reports
  `stream_count`; encode paths reject both flags.
- `codec probe` reports `ogg` with audio metadata (sample rate/channels and
  additive `stream_count`; Opus is 48 kHz, Vorbis uses its
  identification-header rate, FLAC uses STREAMINFO rate/channels/total samples
  checked against the EOS granule); Ogg Theora is reported separately as
  `ogg-theora`.

## Video codec details

- **VP8 IVF** (`encode_vp8_ivf`/`decode_vp8_ivf`): pure-Rust `vp8-encoder`
  (single-threaded, no randomness/look-ahead) and `vp8-decoder` RFC 6386
  decoder. RGBA is converted to 8-bit BT.709 limited-range 4:2:0 YUV; alpha is
  ignored; odd dimensions are edge-replicated to even, at-least-16 padded
  dimensions and cropped back using the IVF header's visible size. Quality
  1..=100 maps monotonically to a target bits-per-pixel budget (about 0.02 bpp
  at 1 to 0.40 bpp at 100); frame dropping is disabled so every input frame
  produces one IVF packet; exact rational fps is written to the IVF header.
  Bounds: 100000 frames, 16384 px per side, 64 Mi pixels/frame, 512 MiB
  encoded, 8 GiB decoded RGBA (shared `MAX_NATIVE_DECODED_BYTES` video
  budget). Deterministic.
- **AV1 IVF** (`encode_av1_ivf`/`decode_av1_ivf`): `rav1e` pure Rust built
  without assembly/binaries/threading, single-threaded speed preset 10,
  low-latency constant-quantizer mode; `quantizer = 255 - quality * 251 / 100`
  (quality 1 = 253, quality 100 = 4), 8-bit 4:2:0 BT.709 limited range, alpha
  ignored, odd dimensions padded to even/at-least-16 and cropped to IVF visible
  size, exact rational fps in the header/time base. Decode uses `rav1d`
  (pure-Rust dav1d port) through the isolated `av1_ffi` adapter: single thread,
  no film grain, 8-bit 4:2:0 output, bounded frame-size limit and pixel budget.
  Same IVF bounds as VP8 (100000 frames, 16384 side, 64 Mi pixels/frame,
  512 MiB encoded, 8 GiB decoded RGBA). Deterministic.
- **H.264 Annex-B** (`encode_h264_annexb`/`decode_h264_annexb`): reuses the
  pure-Rust `rusty_h264` Constrained Baseline adapter (no new dependencies).
  8-bit BT.709 limited 4:2:0 YUV; alpha ignored; quality 1..=100; gop_size 250
  / min_keyint 25; 4-byte start codes with SPS/PPS prepended, IDR/non-IDR
  access units, and VUI timing injected into the SPS for the exact rational
  fps. Odd visible dimensions are padded to even for 4:2:0 encoding with edge
  replication and the original dimensions are carried in a prefix SEI
  user_data_unregistered message (`NINOCUT-H264DIM1`); the decoder and probe
  crop back to those dimensions. Hardware H.264 encode/decode dispatch is
  used with safe byte-identical software fallback. Bounds: 100000 frames,
  16384 px per side, 2000000 NAL units, 1 GiB bitstream input/output, 8 GiB
  decoded RGBA (shared native video budget); strict start-code/NAL/SPS
  validation with typed `decode`/`unsupported` errors. Deterministic.
- **HEVC Annex-B / MP4** (`encode_hevc_annexb`/`decode_hevc_annexb`,
  `encode_hevc_mp4`/`encode_hevc_aac_mp4`/`encode_hevc_heaac_mp4`,
  `extract_hevc_mp4_config`, `decode_native_mp4`): pure-Rust
  `effectcraft-hevcenc` Main-profile encoder and `filmcraft-hevc` decoder (no
  C/FFI). 8-bit BT.709 limited 4:2:0 YUV; alpha ignored; quality 1..=100;
  keyframe interval 60; exact rational fps. The 4:2:0 conformance window cannot
  express odd visible dimensions, so odd frames are encoded at the next even
  size with edge replication and the original dimensions are carried in a
  standard prefix SEI user_data_unregistered message (`NINOCUT-HEVCDIM1`);
  the decoder crops back to those dimensions when present. MP4 mux writes
  `hvc1` sample entry + out-of-band `hvcC` (single VPS/SPS/PPS per list, 4-byte
  length size), 4-byte length-prefixed samples, deterministic sample tables,
  optional PCM16/AAC-LC/HE-AAC v1 audio (no gapless edit list); MP4 decode
  accepts `hvc1`/`hev1` by reconstructing Annex-B from `hvcC` + samples. No
  `hvc2`/multilayer support. Bounds: 100000 frames, 16384 px per side,
  2000000 NAL units, 1 GiB bitstream, 8 GiB decoded RGBA (shared native video
  budget). Deterministic.
- **ProRes MOV** (`encode_prores_mov`/`decode_prores_mov`,
  extended `encode_prores_mov_with_audio`/`decode_prores_mov_with_audio`):
  pure-Rust `filmcraft-prores` (SMPTE RDD 36) with a bounded QuickTime
  `.mov` muxer/demuxer (`ftyp` `qt  `, `moov` with
  `mvhd/trak/tkhd/mdia/mdhd/hdlr/minf/stbl`, `mdat`; `stsd` sample entry
  fourcc `apco`/`apcs`/`apcn`/`apch`/`ap4h`/`ap4x`, `fiel` and `colr` `nclc`
  BT.709 extensions). Frames are converted between RGBA8 and 10-bit planar
  Y'CbCr BT.709 limited range (4:2:2 for 422 profiles, 4:4:4 for 4444
  profiles). The existing silent APIs write/read a single video track
  unchanged; the extended APIs add/return one optional `soun` PCM16
  little-endian interleaved audio track. Audio uses `sowt` version 0 sample
  entries (16-bit LE PCM, 16.16 sample rate) up to 65535 Hz and `lpcm`
  version 2 entries (64-bit float rate, signed packed little-endian flag
  0x0C) above 65535 Hz, 1-8 channels at 8000..=192000 Hz, fixed `stsz`
  sample size `2*channels` bytes per PCM frame (2 bytes for mono),
  `stts/stsc/stco` sample tables, one audio chunk after the video samples in
  `mdat`, `mdhd` timescale = sample rate/duration = sample frames, `tkhd`
  duration in movie timescale, `mvhd` duration = max(video, audio), and no
  edit lists. Demux validates the audio `stsd` (`sowt` v0 or `lpcm` v2
  only), sample tables/chunk bounds, `mdhd` consistency, rejects multiple
  audio/video tracks, compressed/encrypted/unknown audio sample entries with
  typed `unsupported`, and malformed/truncated tables/bounds with typed
  `decode`. Audio limits: 64,000,000 sample frames, 256 MiB PCM, 1 GiB total
  movie. Profile mapping:

  | CLI/profile name | FourCC | Chroma / alpha |
  | --- | --- | --- |
  | `proxy` (`422Proxy`, `apco`) | `apco` | 4:2:2, opaque |
  | `lt` (`422LT`, `apcs`) | `apcs` | 4:2:2, opaque |
  | `standard` or `422` (`422`, `apcn`) | `apcn` | 4:2:2, opaque |
  | `422hq` or `hq` (`422HQ`, `apch`) | `apch` | 4:2:2, opaque |
  | `4444` (`ap4h`) | `ap4h` | 4:4:4, alpha preserved |
  | `4444xq` or `xq` (`ap4x`) | `ap4x` | 4:4:4, alpha preserved |

  Bounds: 100000 video frames, 16384 px per side, 1 GiB bitstream, 8 GiB
  decoded RGBA (shared native video budget), 100000 MOV boxes, 1000000
  entries; optional audio <=64,000,000 sample frames and <=256 MiB PCM (total
  movie <=1 GiB). At most one ProRes video track and one PCM16 audio track.
  Deterministic; the profile's nominal Apple bitrate controls quality.
- **DNx MOV** (`encode_dnx_mov`/`decode_dnx_mov`,
  extended `encode_dnx_mov_with_audio`/`decode_dnx_mov_with_audio`):
  pure-Rust `filmcraft-dnx` 0.9.0 (SMPTE ST 2019-1 VC-3) with a bounded
  QuickTime `.mov` muxer/demuxer (`ftyp` `qt  `, `moov` with
  `mvhd/trak/tkhd/mdia/mdhd/hdlr/minf/stbl`, `mdat`; `stsd` sample entry
  `AVdn` with `fiel` progressive and `colr` `nclc` BT.709 extensions;
  decoding also accepts `AVdh`). Encode profiles and CIDs:

  | CLI/profile name | CID | Bit depth / chroma |
  | --- | --- | --- |
  | `lb` (`DNxHR LB`) | 1274 | 8-bit 4:2:2, opaque |
  | `sq` (`DNxHR SQ`) | 1273 | 8-bit 4:2:2, opaque |
  | `hq` (`DNxHR HQ`, CLI default) | 1272 | 8-bit 4:2:2, opaque |
  | `hqx` (`DNxHR HQX`) | 1271 | 10-bit 4:2:2, opaque |
  | `444` (`DNxHR 444`) | 1270 | 10-bit 4:4:4 RGB, opaque |

  Encoding converts RGBA8 to BT.709 limited-range Y'CbCr for 4:2:2 profiles
  (chroma averaged over each horizontal pair) and full-range 10-bit RGB for
  `444`; 4:2:2 profiles require an even width, `444` accepts any width.
  Decoding supports every DNxHD/DNxHR compression ID handled by
  `filmcraft-dnx` (DNxHD CIDs 1235..=1260 and DNxHR CIDs 1270..=1274:
  8/10/12-bit 4:2:0/4:2:2/4:4:4 YCbCr and RGB, field-coded interlaced
  samples, and straight alpha), with deterministic single-threaded decode and
  round-to-nearest conversion to straight-alpha RGBA8 using the frame's
  BT.709 or BT.2020 matrix (constant-luminance BT.2020 uses the
  non-constant-luminance matrix; out-of-band defaults to BT.709). CBR samples
  are validated for exact size (truncated/trailing bytes are typed `decode`);
  probes report `video_codec: "dnxhd"` for CIDs 1235..=1260, `"dnxhr"` for
  1270..=1274, and `"dnx"` otherwise. Audio uses the same optional `soun`
  PCM16 little-endian interleaved track as ProRes MOV: `sowt` v0 up to
  65535 Hz, `lpcm` v2 above 65535 Hz up to 192000 Hz, 1-8 channels at
  8000..=192000 Hz, fixed `stsz` sample size `2*channels` bytes, one audio
  chunk after video samples, no edit lists. At most one DNx video track and
  one PCM16 audio track. Limits: 100000 video frames, 16384 px per side,
  1 GiB movie, 8 GiB decoded RGBA (shared native video budget), 100000 MOV
  boxes, 1000000 entries, audio <=64,000,000 sample frames and <=256 MiB
  PCM; rejects multiple audio/video tracks, compressed/encrypted/other audio
  entries typed `unsupported`, malformed/truncated tables/bounds typed
  `decode`. Deterministic; no field-coded encode.
- **MXF** (`encode_mxf`/`decode_mxf`, extended
  `encode_mxf_with_audio`/`decode_mxf_with_audio`,
  `encode_mxf_with_pattern`/`probe_mxf`): pure-Rust `filmcraft-mxf` 0.9.0
  (SMPTE ST 377-1) with bounded KLV/partition/essence validation and the same
  VC-3 profiles/CIDs and RGBA8 conversion rules as DNx MOV. OP1a is
  frame-wrapped and carries one VC-3 picture track plus optional Broadcast
  Wave PCM16 audio (1-8 channels, 8000..=192000 Hz, <=64,000,000 sample
  frames, <=256 MiB PCM; audio is padded/truncated to picture duration);
  OP-Atom is single-essence clip-wrapped VC-3 picture only and rejects audio
  encode. Decode accepts frame-wrapped OP1a and clip-wrapped OP-Atom VC-3
  picture in presentation order to straight-alpha RGBA8 (all DNxHD/DNxHR
  CIDs 1235..=1260 and 1270..=1274, 8/10/12-bit, 4:2:0/4:2:2/4:4:4,
  YCbCr/RGB, field-coded interlaced, alpha) and PCM wave/AES3 ST 331 sound to
  interleaved PCM16 `AudioBuffer`; audio-only MXF is allowed by
  `decode_mxf_with_audio`, while `decode_mxf` requires picture. Probes report
  container `mxf` and `video_codec` `dnxhd` (CIDs 1235..=1260) or `dnxhr`
  (1270..=1274). Package IDs are derived deterministically from content and
  parameters (`PackageIds::from_seed`), timecode/metadata are deterministic,
  and `Timestamp::default()` is all-zero (no wall-clock time). Limits:
  100000 frames, 16384 px side, 1 GiB movie, 8 GiB decoded RGBA, 1024 tracks,
  1M audio chunks; malformed/truncated/trailing/overlap/cyclic KLV, index, or
  sample data returns typed `decode`; unsupported picture/sound essence
  returns typed `unsupported`.
- **APV** (`encode_apv`/`decode_apv`/`probe_apv`, `ApvProfile`): pure-Rust
  `filmcraft-apv` 0.9.0 (Advanced Professional Video, RFC 9924) raw `.apv`
  v1 with no new runtime/container layer. Input is either a sequence of
  32-bit big-endian `au_size`-prefixed Access Units or a single Access Unit
  starting directly with the `aPv1` signature; output is always the
  `au_size`-prefixed form produced by `Encoder::encode_raw_au`. Encoder
  profiles are `422-10`/`422-12` (4:2:2 10/12-bit, even width required),
  `444-10`/`444-12` (4:4:4 10/12-bit), `4444-10`/`4444-12` (4:4:4:4 10/12-bit
  with straight alpha), and `400-10` (4:0:0 monochrome 10-bit); RGBA8 is
  converted to BT.709 limited-range Y'CbCr, input alpha is dropped opaque
  outside 4444 profiles, and `qp` selects a fixed quantizer (0..=63 at
  10-bit, 0..=75 at 12-bit; otherwise deterministic encoder selection).
  Decoder validation rejects malformed/truncated/trailing streams typed
  `decode`, skips PBUs with non-zero reserved bits as RFC 9924 specifies,
  bounds PBUs (<=4096 per AU) and frames (<=100,000), and requires a known
  supported `profile_idc` matching the frame chroma/bit depth (typed
  `unsupported` otherwise). Decoding is deterministic single-threaded to
  straight RGBA8 with BT.709/BT.2020 limited/full-range matrix handling,
  rounded 10/12-bit down-conversion, limited-range 4:0:0 expansion, and
  alpha from 4:4:4:4 alpha PBUs. Limits: input/output <=1 GiB, side <=16384,
  <=64M pixels/frame, <=8 GiB decoded RGBA. Probe reports container `apv`,
  `video_codec: apv`, `frame_rate: None`, `frame_count` = Access Unit count,
  `has_video: true`, `has_audio: false`. One frame per Access Unit; no
  interlaced encode, no container muxing, no audio, no frame-rate metadata.
- **MPEG-2/MPEG-1 video** (`decode_mpeg_video`/`probe_mpeg_video`, no
  encoder): pure-Rust `filmcraft-mpeg2v` 0.9.0 raw video elementary stream
  decode-only v1 with no new runtime/container layer. Detection is
  start-code based (not extension based): the first start code after optional
  zero padding must be a valid sequence header; a following sequence
  extension classifies the stream as MPEG-2 (`mpeg2video`), otherwise it is
  MPEG-1 (`mpeg1video`), so mislabeled files probe by content. Decoding
  splits the stream into coded access units (opposite-parity field pictures
  paired into one frame), decodes all pictures in display order (B pictures
  reordered relative to decode order) with deterministic single-threaded
  `filmcraft-mpeg2v` decoding, and converts planar 8-bit 4:2:0/4:2:2 Y'CbCr
  to straight RGBA8 with opaque alpha 255 and limited-range integer
  BT.601/BT.709 conversion (MPEG-1 always BT.601; MPEG-2
  `matrix_coefficients` 1 -> BT.709, 5/6 -> BT.601, otherwise BT.709 at
  >=720 lines and BT.601 below). Chroma is upsampled by sample replication
  (4:2:0 uses ceil(width/2) x ceil(height/2); 4:2:2 uses ceil(width/2) x
  height) and odd dimensions are cropped to the coded width/height.
  `repeat_first_field` is parsed but never duplicates a frame. Frame rate
  comes from the sequence header (MPEG-2 frame-rate extensions applied and
  reduced); `frame_count` is the coded access unit count and `duration_ms`
  is derived from those two values. 4:4:4 chroma returns typed `unsupported`;
  corrupt/truncated slice or header data returns typed `decode`; limits are
  input <=1 GiB, side <=16,384, <=64M pixels/frame, <=100,000 frames, and
  <=8 GiB decoded RGBA (typed `unsupported`). Probe reports container/format
  `mpeg2video` or `mpeg1video`, `video_codec: mpeg2video`/`mpeg1video`,
  width/height, rational `frame_rate`, `frame_count`, `duration_ms`,
  `has_video: true`, `has_audio: false`. Raw video-only elementary streams:
  no container muxing, no audio, no encoder, and not a render output
  extension.
- **Ogg Theora** (`encode_theora_ogv`/`decode_theora_ogv`): pure-Rust
  `oxideav-theora` with a dedicated bounded Ogg muxer/demuxer (CRC32,
  lacing/continuation, granule positions, BOS/EOS, fixed serial `0x4E494E4F`).
  RGBA is converted to 8-bit BT.709 limited 4:2:0 at picture dimensions (odd
  sizes are carried inside 16-pixel-aligned coded frames), alpha ignored;
  quality 1..=100; keyframe interval 30; exact rational fps. Decode supports
  4:2:0 only; other Theora pixel formats return typed `unsupported`. Bounds:
  100000 frames, 16384 px per side, 1 GiB stream, 8 GiB decoded RGBA (shared
  native video budget), 2000000 Ogg pages. Deterministic.

- **MPEG-TS** (`encode_mpegts`/`encode_h264_mpegts`/`encode_hevc_mpegts`,
  `demux_mpegts`/`demux_mpegts_with_limits`, `decode_mpegts`,
  `decode_mpegts_audio`): pure-Rust ISO/IEC 13818-1 transport stream mux/demux
  with no new dependencies. The muxer writes deterministic 188-byte packets:
  PAT (PID 0) and PMT (PID 0x1000) with MPEG-2 CRC32, video PID 0x0100, audio
  PID 0x0101, PCR in the first video PES TS packet adaptation field, PES
  packets with PTS timestamps at 90 kHz, one Annex-B access unit per video PES
  (SPS/PPS or VPS/SPS/PPS repeated at random-access access units), one ADTS
  frame per audio PES, and independent continuity counters. H.264 uses the
  existing Constrained Baseline path (VUI timing, odd-dimension SEI); HEVC
  uses the existing Main-profile path. Audio is ADTS AAC-LC (16..=192 kbps
  explicit or quality-mapped) or HE-AAC v1 (8..=192 kbps, default 96 kbps);
  PCM is not muxed into MPEG-TS. The demuxer strictly validates sync 0x47 at
  every 188-byte boundary, transport error/scrambling/adaptation fields,
  per-PID continuity counters, PAT/PMT section bounds and CRC32, PES start
  codes/stream ids/lengths/header markers/PTS (and optional DTS markers), and
  reassembles bounded elementary streams; malformed/truncated data returns
  typed `decode` errors, unsupported stream types or scrambling return
  `unsupported`, and size/count limits return `unsupported`. Default limits:
  input <=256 MiB, packets <=6,000,000, one PES <=64 MiB, one elementary stream
  <=256 MiB, ADTS frames <=1,000,000, mux output <=1 GiB; custom limits are
  available through `MpegTsLimits`. Probe reports container `mpegts`,
  derived video dimensions/fps/frame count/duration from the existing H.264 or
  HEVC Annex-B probe, and ADTS audio rate/channels/duration (ADTS does not
  signal implicit SBR in headers, so audio codec is reported as `aac` and the
  probe sample rate is the core/header rate); PCM decode uses the existing
  ADTS HE-AAC/AAC decoder. Only 188-byte transport packets are supported;
  BDAV 192-byte `.m2ts` packets are not.

- **FLV** (`encode_flv`/`encode_h264_flv`, `demux_flv`/`demux_flv_with_limits`,
  `decode_flv`, `decode_flv_audio`): pure-Rust Flash Video version 1 mux/demux
  with no new dependencies. The muxer writes a deterministic 9-byte header
  (signature `FLV`, version 1, flags video 0x01 plus optional audio 0x04,
  data offset 9), PreviousTagSize0 = 0, an optional deterministic onMetaData
  AMF0 script tag (duration, width, height, framerate, videocodecid 7,
  videodatarate, audiosamplerate, audiosamplesize 16, stereo, audiocodecid 10,
  audiodatarate, filesize; `FlvMuxOptions { write_metadata: false }` omits it),
  an AVC video sequence header tag (AVCPacketType 0 carrying the `avcC`
  record), one 4-byte length-prefixed AVCC NAL access unit per video tag
  (AVCPacketType 1, composition time 0, keyframe/inter frame types) and an
  AVCPacketType 2 end-of-sequence tag, plus optional AAC sequence header
  (AACPacketType 0 carrying the AudioSpecificConfig) and one raw AAC access
  unit per audio tag (AACPacketType 1). Video reuses the existing H.264
  Constrained Baseline 8-bit 4:2:0 encoder with injected SPS VUI timing and
  odd-dimension SEI `NINOCUT-H264DIM1`; audio reuses the existing AAC-LC
  encoder (1-6 channels, 16..=192 kbps explicit or quality-mapped) or HE-AAC
  v1 explicit hierarchical SBR AAC-LC-core encoder (mono/stereo, 8..=192
  kbps, default 96 kbps). FLV has no edit list/gapless trim, so decoded AAC
  includes the encoder priming/flush frames. The demuxer strictly validates
  the signature/version/reserved flag bits/data offset/PreviousTagSize0, tag
  type/length/stream id 0/exact PreviousTagSize, 24-bit plus extended 32-bit
  timestamps (monotonic per track), audio/video flag consistency, sequence
  header presence/order/uniqueness, AVCC NAL lengths, avcC SPS/PPS via the
  existing H.264 parser (Constrained Baseline 8-bit supported-subset checks),
  AVCPacketType values, composition time 0, AAC AudioSpecificConfig (only
  AAC-LC or HE-AAC v1; HE-AAC v2/PS and other AOTs unsupported), and bounded
  AMF0 onMetaData script data (only `onMetaData` objects/ECMA arrays; unknown
  script names, unsupported AMF0 types, encrypted metadata, duplicate or
  trailing data are rejected). Malformed/truncated inputs and framing errors
  return typed `decode` errors; unsupported codecs/tags/packet types,
  encrypted streams and limit violations return `unsupported`. Default
  limits: input <=512 MiB, mux output <=256 MiB, tags <=1,000,000, one tag
  <=24-bit max (16,777,215 bytes), script payload <=1 MiB, video frames
  <=100,000, audio frames <=1,000,000, NALs <=2,000,000, timestamps <=7 days
  (604,800,000 ms); custom limits are available through `FlvLimits`. Probe
  reports container `flv`, `video_codec` `h264` with H.264-derived
  dimensions/fps/frame count/duration (SPS VUI timing; metadata framerate
  fallback), and `audio_codec` `aac` with `audio_profile`
  `aac_lc`/`heaac_v1`, output sample rate, channels, sample frames and
  duration. Honest limits: H.264 Constrained Baseline 8-bit only; AAC-LC or
  HE-AAC v1 via the existing encoders/decoders only; no VP6/VP8/VP9/AV1/
  Sorenson video, no MP3/Nellymoser/Speex audio, no script-tag editing beyond
  deterministic onMetaData write/read-skip, no subtitles or encryption, and
  FLV is not a render output.

All new video containers report `MediaInfo`: VP8/AV1 IVF, HEVC, ProRes, DNx,
MXF, APV, MPEG-2/MPEG-1 video, and Ogg Theora probe width, height, reduced rational `frame_rate`,
`frame_count`, `duration_ms`, `has_video: true`, and video codec labels
`vp8`, `av1`, `hevc`, `prores`, `dnxhd`/`dnxhr`/`dnx`, `apv`, `mpeg2video`/`mpeg1video`, `theora`;
silent ProRes/DNx/MXF/APV/Theora/IVF and raw MPEG video report
`has_audio: false`. Raw APV reports container/format `apv`, `video_codec: apv`,
`frame_rate: null`, `duration_ms: null`, and `frame_count` = Access Unit count.
Raw MPEG video reports container/format `mpeg2video` or `mpeg1video`, matching
`video_codec`, reduced rational `frame_rate`, `frame_count`, and `duration_ms`. ProRes, DNx MOV, and MXF
with an audio track report `has_audio: true`, `audio_codec: "pcm"`,
`audio_sample_rate`, `audio_channels`, `audio_bits_per_sample: 16`,
`audio_sample_frames`, `audio_duration_ms`, and `duration_ms` =
max(video, audio). FLV reports H.264 video and optional AAC-LC/HE-AAC v1
audio metadata.

## Image codec details

- **GIF:** animated GIF encode/decode with deterministic per-frame palette
  quantization (NeuQuant speed 10, local palette), alpha threshold 128, rational
  fps frame delay rounded to nearest centisecond and clamped to 1..=65535,
  optional NETSCAPE2.0 infinite loop or play-once. Decode composites full RGBA8
  frames with Background/Previous/Keep disposal, partial frames, transparency,
  and returns timing metadata (`decode_gif_animation`): per-frame delay in ms
  (`delay_cs * 10`, zero clamped to 10 ms), loop count (`0` infinite; missing
  loop extension = 1 play-once; finite extension n = n+1 total cycles).
  `decode_gif` is the timing-free view. Limits: <=256 MiB input/output,
  <=4096 frames, <=16,777,216 pixels/frame or screen, 16-bit GIF dimensions.
- **WebP:** lossless still encode (`image-webp`, VP8L, exact RGBA8),
  deterministic lossy still encode (`encode_webp_lossy`, `webp-rust`,
  quality 1..=100, alpha plane lossless), deterministic animated WebP encode
  (`encode_webp_animation`, rational fps delays rounded to ms without
  accumulated error, quality 1..=100 ignored for lossless frames, loop count 0
  infinite or 1 play-once, full-canvas frames without blending/disposal so
  each frame preserves its own alpha; max 4096 frames, every frame >=1 ms,
  delay <=0x00FFFFFF ms), and animated decode
  (`decode_webp_animation`/`decode_webp_animation_with_timing`) returning all
  composited frames, delays_ms, and loop_count. `decode_webp` keeps the legacy
  first-frame-only behavior for still/first-frame callers; `decode_webp_frames`
  returns all frames. Still WebP decodes as one frame with delay 0 and loop 0.
  Limits: input/output <=256 MiB, each side <=16384 px, pixels <=16,777,216,
  RGBA output <=256 MiB. Probe reports animated frame_count, duration_ms, and
  rational frame_rate. Malformed input is `decode`; resource limits are
  `unsupported`.
- **JPEG:** pure-Rust still encode (`jpeg-encoder`, baseline, quality
  1..=100, alpha dropped, deterministic) and decode (`jpeg-decoder` for
  L8/RGB24/12-16-bit lossless grayscale L12/L16 scaled to 8-bit, and
  `zune-jpeg` for CMYK/YCCK honoring Adobe APP14 inversion/transform and
  converting to RGB; output opaque RGBA8). Limits: input/output <=256 MiB,
  side <=16384 px, pixels <=64 Mi, RGBA output <=256 MiB. Invalid quality is
  `encode`; malformed input is `decode`; resource bombs are `unsupported`.
  Probe reports dimensions and codec `jpeg`.
- **TGA** (`decode_tga`/`encode_tga`/`encode_tga_rle`): pure-Rust decoder for
  uncompressed (types 1/2/3) and RLE (types 9/10/11) images: 24-bit BGR and
  32-bit BGRA true-color, 8-bit grayscale, and 8-bit color-mapped images with
  24-bit or 32-bit palette entries and color map origin. Left/right and
  top/bottom origins (descriptor bits 4/5) are normalized to top-left RGBA8.
  Alpha/depth rules: 24-bit true-color and 8-bit grayscale are opaque; 32-bit
  true-color uses the fourth byte as alpha only when descriptor alpha bits
  (bits 0-3) are non-zero (zero alpha bits = opaque BGRX); 32-bit palette
  entries preserve their alpha byte and 24-bit entries are opaque. Encoding
  writes a deterministic top-left TGA: non-opaque RGBA frames become 32-bit
  BGRA with 8 alpha bits (exact alpha round-trip), opaque frames become 24-bit
  BGR; `encode_tga` is uncompressed (type 2) and `encode_tga_rle` is RLE
  (type 10). Bounds: input/output <=256 MiB, side <=16,384 px, pixels <=64 Mi,
  RGBA output <=256 MiB. Malformed/truncated input is `decode`; unsupported
  image/pixel/map depths and resource limits are `unsupported`. Probe reports
  dimensions and codec `tga`. TGA has no fixed magic; probe uses a strict
  header heuristic (image type, color map declaration, dimensions, pixel depth,
  descriptor reserved bits/alpha bits).
- **ICO** (`decode_ico`/`encode_ico`): pure-Rust ICO (type 1) decoder for
  multi-entry files whose entries contain embedded PNG streams (decoded through
  the native PNG decoder) or uncompressed BITMAPINFOHEADER DIBs (1/4/8-bit
  palette, 24-bit BGR, 32-bit BGRA, optional 1-bit AND mask; BI_RGB only).
  Every directory entry is structurally validated before decoding (PNG IHDR
  dimensions/signature, DIB header/planes/compression/dimensions/palette/pixel
  sizes, offsets/sizes within input). One entry is selected deterministically:
  largest pixel area, then highest actual bit depth (PNG entries count as
  32-bit RGBA8, DIB entries use biBitCount), then lowest directory index.
  32-bit DIB alpha rules: if any alpha byte is non-zero the alpha channel is
  used (AND mask ignored); if all alpha bytes are zero and an AND mask is
  present, mask bit 1 means transparent and 0 means opaque; otherwise opaque.
  Non-32-bit DIBs use palette/BGR color with AND-mask transparency. Encode
  writes a deterministic single-entry PNG-compressed 32-bit RGBA8 ICO for frames
  with both sides 1..=256 px (non-square allowed), preserving alpha exactly.
  Bounds: input/output <=256 MiB, <=256 directory entries, side <=256 px;
  unsupported DIB header sizes/depths/compression and unknown container types
  return typed `unsupported`. Probe reports the selected entry dimensions and
  codec `ico` (container/format `ico`). Type 2 CUR files share this parser;
  `decode_ico` accepts both types and `decode_cur` requires type 2; CUR
  directory hotspots are validated inside each entry image and ignored for
  selection/rendering (not exposed in probe); probe reports `cur`.
- **CUR** (`decode_cur`/`encode_cur`, shared with ICO): pure-Rust CUR (type 2)
  decode using the same embedded PNG or uncompressed BITMAPINFOHEADER DIB
  validation and deterministic selection as ICO; CUR directory entries carry
  hotspot x/y (validated inside the entry image, then ignored for
  selection/rendering and probe). `encode_cur(frame, hotspot_x, hotspot_y)`
  validates the hotspot inside the frame and writes a deterministic
  single-entry PNG-compressed 32-bit RGBA8 CUR for sides 1..=256, preserving
  alpha exactly. CLI `codec convert ... .cur [--hotspot x,y]` defaults the
  hotspot to 0,0 and reports `hotspot` in its JSON payload. Bounds match ICO
  (256 px per side, 256 entries, 256 MiB input/output). Probe reports
  container/format/codec `cur`.
- **XBM** (`decode_xbm`/`encode_xbm`, no new dependency): strict 7-bit ASCII C
  text parser for `#define <name>_width W` / `<name>_height H` (decimal),
  optional `_x_hot`/`_y_hot` defines (validated inside the image and ignored
  for rendering), `static [unsigned] char <name>_bits[] = { ... };` with
  hex/octal/decimal byte literals 0..=255, C comments/whitespace, and exact
  `ceil(width/8)*height` byte count. Rows are MSB-first padded with padding
  bits ignored; bit 1 decodes to opaque black `[0,0,0,255]`, bit 0 to
  transparent `[0,0,0,0]`. Encode writes deterministic `ninocut` XBM with
  bit 1 for alpha >= 128 and bit 0 otherwise (RGB discarded). Bounds: 256 MiB
  input/output, 16,384 px per side, 64 Mi pixels; malformed/truncated/
  non-ASCII/trailing input is `decode`, limits `unsupported`. Probe reports
  container/format/codec `xbm`, `image_bits_per_channel: 1`,
  `image_color_type: blackandwhite_alpha`, `image_channels: 1`.
- **XPM** (`decode_xpm`/`encode_xpm`, no new dependency): strict 7-bit ASCII
  XPM3 C string-array parser (optional comments, `static [const] char
  *name[] = { ... };`, printable-ASCII C strings with escapes/octal/hex,
  `W H N C` header with N <=65,536, C 1..=4, exact N color lines and H rows of
  `W*C` symbol bytes). Color keys `c`/`m`/`s`/`g`/`g4` are parsed
  (duplicates/unknown keys are `decode`); rendered color priority is
  `c`, `m`, `g`, `g4` (`s` ignored). Values `None`/`background`
  (case-insensitive) are transparent black; `#RGB` (nibble*17),
  `#RRGGBB` (opaque), `#RRGGBBAA` (straight alpha) are supported; other
  named colors/hex lengths and `XPMEXT` are `unsupported`. Encode writes
  deterministic `ninocut` XPM3 with first-appearance palette order (<=65,536
  colors), minimal symbol width 1..=4 over a 92-character printable ASCII
  alphabet excluding quote/backslash, `#rrggbb`/`#rrggbbaa` for lossless
  RGBA8 roundtrip. Bounds: 256 MiB input/output, 16,384 px per side, 64 Mi
  pixels, 65,536 colors; probe reports container/format/codec `xpm`,
  `image_bits_per_channel: 8`, `image_color_type: rgba`, `image_channels: 4`.
- **PCX** (`decode_pcx`/`encode_pcx`, no new dependency): validates the
  128-byte header (`0x0A` manufacturer, versions 0/2/3/4/5, encoding 0 raw or
  1 RLE, bits_per_pixel 1/2/4/8, planes 1..=4) and inclusive
  `xmin/ymin/xmax/ymax` bounds before allocation; `bytes_per_line` must be
  positive and at least `ceil(width*bpp/8)` (padding ignored), and
  `hres`/`vres`/`palette_info`/screen/reserved fields are ignored. Decodes to
  straight-alpha RGBA8: 1-bit 1..=4 plane, 2-bit 1..=2 plane, and 4-bit
  1-plane 16-color indexed from the 16-entry RGB header palette (plane 0 is
  the least-significant index bits, MSB-first packed rows, padding ignored);
  8-bit 1-plane 256-color indexed from the exact trailing 769-byte VGA
  palette (`0x0C` marker + 768 RGB bytes); 8-bit 3-plane RGB (opaque); 8-bit
  4-plane RGBA (straight alpha). RLE is decoded strictly per plane row: `0xC0`
  control bytes carry a 1..=63 repeat count (`0xC0` zero count is malformed),
  other bytes are literals, and runs may not overrun or cross the plane row.
  Missing/invalid/truncated/extra-trailing VGA palettes, truncated
  headers/rows/runs, zero counts, run overruns, and trailing bytes after
  non-indexed data are `decode`; 8-bit 2-plane, low-bitplane `bpp*planes > 4`,
  `bits_per_pixel > 8`, `planes > 4`, and limits are `unsupported`. Encode
  writes deterministic PCX v5 24-bit RGB RLE (3 planes, 8 bpp, even-rounded
  `bytes_per_line`, zero padding, `0xC0` escaping for runs and bytes >=
  `0xC0`, alpha dropped opaque); output length is checked incrementally
  against 256 MiB. Probe reports container `pcx`, `video_codec` `pcx`,
  width/height, `frame_count: 1`, `image_bits_per_channel` 1/2/4/8,
  `image_channels` 1/3/4, `image_color_type` indexed/rgb/rgba, and
  `image_compression` raw/rle. Bounds: side <= 16,384 px, pixels <= 64 Mi,
  input/output <= 256 MiB, scanline working data <= 256 MiB.
- **Sun Raster** (`decode_sunraster`/`encode_sunraster`, no new dependency):
  validates the big-endian 32-byte header (magic `0x59a66a95`, positive
  width/height, depth 1/8/24/32, image length, type, maptype, maplength) and
  bounds 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB
  decoded scanline working data before allocation. Type 0 (RT_OLD) and type 1
  (RT_STANDARD) are raw BGR rows (32-bit has a leading unused pad byte); type 2
  (RT_BYTE_ENCODED) is a continuous byte-run RLE stream across all 16-bit-padded
  rows (`0x80 0x00` decodes to literal `0x80`; `0x80 count value` repeats
  `value` `count+1` times for count 1..=255; runs may cross rows; truncated
  packets, overruns, and trailing bytes are `decode`); type 3 (RT_FORMAT_RGB)
  is raw RGB order for 24/32-bit depths and `unsupported` for 1/8-bit. Types 4
  (TIFF), 5 (IFF), 0xFFFF (experimental), and other types are `unsupported`.
  Maptype 0 (none, maplength must be 0) decodes depth 1 as MSB-first black
  (0) / white (1) with padding ignored, depth 8 as grayscale, depth 24 RGB,
  and depth 32 BGRX/RGBX with the leading pad byte ignored and opaque alpha
  255. Maptype 1 (equal RGB) is three planes of `entries = maplength/3` bytes
  in R, G, B plane order: depth 1 requires exactly 2 entries (maplength 6),
  depth 8 requires 1..=256 entries and rejects out-of-range indices as
  `decode`, and 24/32-bit colormaps are `unsupported`. Maptype 2 (raw/unknown)
  is `unsupported`; other maptypes are `decode`. Raw types require exact image
  bytes (header length 0 or exact matching length, no trailing bytes); RLE
  requires a nonzero header length equal to the exact compressed byte count.
  Encode writes deterministic RT_STANDARD (type 1) 24-bit standard B/G/R raw
  output, maptype 0, exact header length, zero 16-bit row padding, dropping
  alpha to opaque 255; output length is bounded to 256 MiB. Probe reports
  container `sunraster`, `video_codec` `sunraster`, width/height,
  `frame_count: 1`, `image_bits_per_channel` 1/8, `image_channels` 1/3/4,
  `image_color_type` blackandwhite/grayscale/indexed/rgb/rgba,
  `image_compression` raw/rle, and `video_bits_per_pixel` 1/8/24/32. Bounds:
  side <= 16,384 px, pixels <= 64 Mi, input/output <= 256 MiB, scanline
  working data <= 256 MiB; not an animated format or render output.
- **SGI RGB** (`decode_sgi_rgb`/`encode_sgi_rgb`, no new dependency):
  validates the 512-byte big-endian header: magic 474 (`0x01DA`), storage 0
  (verbatim) or 1 (RLE), bpc 1 (8-bit; bpc=2 16-bit is `unsupported`, other
  bpc values are `decode`), dimension 1/2/3, positive xsize/ysize, zsize
  1..=4 (larger is `unsupported`), and colormap 0 (normal; dithered/screen/
  colormap IDs 1..=3 are `unsupported`, other IDs `decode`). Dimension 1
  requires zsize 1 and ysize 1; dimension 2 requires zsize 1; dimension 3
  carries zsize 1..=4 channels (invalid combinations are `decode`).
  pixmin/pixmax, both dummy regions, and the image name are ignored safely.
  Bounds are 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and
  256 MiB decoded planar working data, validated before allocation. Planar
  channel data is stored bottom-to-top (SGI lower-left origin; stored row 0
  is the bottom image row and decoding flips to top-down frames, encoding
  writes bottom-to-top) with exactly xsize bytes per scanline and no row
  padding (the SGI spec defines no scanline alignment). zsize 1 expands to
  opaque gray, zsize 2 on dimension 3 is grayscale plus straight alpha, zsize
  3 is opaque RGB, and zsize 4 is straight R/G/B/A preserved unchanged;
  output is always straight-alpha RGBA8. Verbatim files require exactly
  `width*height*zsize` data bytes after the header with no truncation or
  trailing bytes. RLE files have `ysize*zsize` big-endian STARTTAB absolute
  file offsets (including the 512-byte header) followed by the same number of
  LENGTHTAB compressed lengths. Each row range must have nonzero length,
  start after both tables, and lie inside the file without overflow; no bytes
  may follow the furthest row end (trailing bytes are `decode`). Per the spec
  rows may be stored in arbitrary order and identical rows may share ranges,
  so shared and non-monotonic tables are accepted. Each row decodes packets
  until control byte `0x00`: `0x80|count` (count 1..=127) copies the next
  count literal bytes, and `count` (1..=127) repeats the following value byte
  count times. `0x80` (zero-count literal) is rejected, rows must expand to
  exactly xsize bytes, and the `0x00` terminator must be the final byte of
  the declared row range; truncated packets, early terminators, overruns,
  zero-length rows, and trailing bytes inside a row are `decode` (probe
  validates RLE packet structure too). Encode writes deterministic verbatim
  (storage 0) bpc=1 dimension 3 zsize=3 8-bit R/G/B planar bottom-to-top data
  with pixmin 0, pixmax 255, zeroed dummy/image-name/colormap fields, no row
  padding, and alpha dropped opaque; output is bounded to 256 MiB, and
  oversized frames are `unsupported`. One still image per file; no
  animation, multi-image, 16-bit, colormap-mode, grayscale/alpha/RLE encode.
  Probe reports container `sgi`, `video_codec` `sgi`, width/height,
  `frame_count: 1`, `image_bits_per_channel` 8, `image_channels`
  1/2/3/4, `image_color_type` grayscale/grayscale_alpha/rgb/rgba,
  `image_compression` raw/rle, and `video_bits_per_pixel` 8/16/24/32.
  Supported asset extensions are `.sgi`/`.rgb`/`.bw`/`.rgba` (kind
  `image_sgi`); `.sgi`/`.rgb` are encode targets.
- **XWD** (`decode_xwd`/`encode_xwd`, no new dependency): validates the
  100-byte version 7 XWDFileHeader before allocation. The header and every
  12-byte XWDColor entry are always big-endian (network byte order) regardless
  of `byte_order`; `byte_order` at byte offset 28 only selects pixel data word
  and bit byte order (LSBFirst 0 or MSBFirst 1; any other value is `decode`).
  `header_size` must be at least 100 and within the input; bytes from 100 to
  `header_size` are the ignored window name. The big-endian color table
  (ncolors entries) and exact image data length follow; truncation, overrun,
  and trailing bytes are `decode`. Bounds are 16,384 px per side, 64 Mi
  pixels, 256 MiB input/output, 256 MiB image data, indexed/grayscale
  `ncolors` <= 256, and TrueColor `ncolors` <= 65,536. Supported formats:
  ZPixmap (2) with 1/8/16/24/32-bit pixels; XYBitmap (0) with depth 1 and
  bits_per_pixel 1; and XYPixmap (1) with 1-bit planes in most-significant to
  least-significant bit order for depth 1..=32 (`bits_per_pixel` 1 or equal to
  the depth). TrueColor (4) requires three contiguous, nonzero, non-overlapping
  masks within the pixmap depth (each mask width <= `bits_per_rgb`), extracts
  channels with precomputed shifts and rounded scaling to 8 bits; an optional
  TrueColor XWDColor table (up to 65,536 big-endian entries with flags 0x07 and
  pad 0, matching Xorg xwd) is accepted and ignored for pixel extraction
  (masks suffice). PseudoColor (3) and StaticColor (2) index the color table
  for 1- and 8-bit pixels (XYPixmap depth <= 8) with nonzero `ncolors <=
  colormap_entries <= 2^index_bits` and `ncolors <= 256`; XWDColor entries must
  have unique in-range pixel values, flags 0x07, pad 0, and 16-bit RGB channels
  reduced by taking the high byte; every referenced index must exist (missing
  or out-of-range indices are `decode`). StaticGray (0) and GrayScale (1)
  decode an optional big-endian color table (<= 256 entries) as indexed or a
  1/8/16-bit grayscale ramp with rounded scaling. DirectColor (5), unknown
  visual classes, unsupported pixmap formats or `bits_per_pixel` values,
  grayscale color tables for >8-bit pixels, and limits are `unsupported`.
  `bitmap_unit` and `bitmap_pad` must be 8/16/32, `bitmap_bit_order` 0/1,
  `bits_per_rgb` 1..=16, and `colormap_entries` <= 65,536; XY formats require
  `bitmap_unit <= bitmap_pad`. XYBitmap/XYPixmap use Xlib XY semantics: pixel
  positions start at `x + xoffset`, bits are grouped in `bitmap_unit` units
  normalized from `byte_order` and `bitmap_bit_order` (byte-swapped and
  bit-reversed as Xlib `XYNORMALIZE` does), and `xoffset` must be 0 or within
  `window_width`. `bytes_per_line` must be at least the XCreateImage rounded
  stride: ceil(width * bits_per_pixel / bitmap_pad) * (bitmap_pad / 8) bytes
  for ZPixmap and ceil((width + xoffset) / bitmap_pad) * (bitmap_pad / 8) bytes
  for XY formats; invalid unit/pad/order values, `bitmap_unit > bitmap_pad`,
  or undersized `bytes_per_line` are `decode`. Extra padding bytes and padding
  bits are ignored (not required to be zero). XWD defines no alpha channel:
  decoded output is straight-alpha RGBA8 with alpha always 255. Encode writes
  a deterministic big-endian v7 header with `byte_order` 0 (LSBFirst pixel
  words): ZPixmap TrueColor 32 bpp depth 24 with standard masks
  `0x00FF0000`, `0x0000FF00`, `0x000000FF`, `bits_per_rgb` 8, `bitmap_unit`/
  `bitmap_pad` 32, `bytes_per_line` = width*4, window name `NinoCut\0`
  (`header_size` 108), and B/G/R/0 pixel bytes, dropping alpha to opaque 255;
  no 24-bit/indexed/XY encode is provided. Probe reports container `xwd`,
  `video_codec` `xwd`, width/height, `frame_count: 1`,
  `image_bits_per_channel` (max mask width for truecolor, index bits for
  indexed, 1/8/16 for ZPixmap grayscale), `image_channels` (3 rgb or 1
  indexed/grayscale), `image_color_type` blackandwhite/grayscale/indexed/rgb,
  `image_compression` raw, and `video_bits_per_pixel`. Not an animated
  format or render output.
- **PICT** (`decode_pict`/`encode_pict`, no new dependency): accepts big-endian Apple QuickDraw PICT v1/v2 stills as 512-byte-header files, 4-byte `PICT`-prefixed payloads, or trimmed picture records beginning with the 2-byte size. The 10-byte picture header carries ignored `picSize` and validated `picFrame` (non-negative, positive, sides <= 16,384 px, pixels <= 64 Mi). The canvas is opaque white straight-alpha RGBA8, clipped to `picFrame`; raster records composite with source-copy semantics, `srcRect` cropping, `dstRect` placement with nearest-neighbor scaling, and persistent `Clip` or transient embedded region masks. Regions decode QuickDraw scan-line inversion tokens (bbox, XOR parity, `0x7FFF` terminator, exact payload bounds). v2 requires `0011 02FF 0C00` plus a 24-byte `HeaderOp` with version word `0xFFFE` or `0xFFFF`, then word-aligned opcodes with skipped pad bytes; v1 accepts `11 01` and the padded `00 11 01` form with byte-aligned single-byte opcodes. Supported opcodes: NOP, Clip, Version, HeaderOp, ShortComment, LongComment, EndOfPicture (final, no trailing bytes), BitsRect/Rgn, PackBitsRect/Rgn, and DirectBitsRect/Rgn. BitMap 1-bit maps 0 to white and 1 to black; indexed PixMaps (1/2/4/8-bit) use value- or position-keyed ColorTables (up to 256 entries, 16-bit RGB reduced by high byte, missing entries black); DirectBits PixMaps support 16/24/32-bit layouts with packType defaults `(rowBytes < 8 -> 1, else 16-bit -> 3, 32-bit -> 4)` and explicit packType 1 raw RGB555 / raw 32-bit XRGB or straight ARGB, packType 2 raw 24-bit RGB, packType 3 PackBits-16 RGB555, and packType 4 planar PackBits RGB/ARGB (alpha plane first for cmpCount 4). PackBits expands to exact row byte counts with strict control-byte validation; rows use a 1-byte prefix for `rowBytes <= 250` and a 2-byte big-endian prefix otherwise, and `rowBytes < 8` or non-PackBits records store raw rows. Reserved `rowBytes` bit `0x4000`, too-small row capacity, invalid frames/regions/color tables/RLE/truncation/trailing bytes, missing EndOfPicture, and bad HeaderOp words are `decode`; unsupported opcodes (including JPEG/QuickTime `0x8200`/`0x8201`, text/font, vectors, patterns), unsupported pixel layouts, and resource limits are `unsupported`. Encode writes deterministic 512-byte-padded PICT v2 with big-endian picture size (patched when <= 65,535, otherwise 0), `(0,0,height,width)` frame, extended-v2 72 dpi HeaderOp, and one DirectBitsRect 32-bit packType 4 planar PackBits RGB record with `rowBytes = max(4*width, 8)` (width <= 4095), word padding, and EndOfPicture; alpha is dropped opaque and 8-bit opaque RGB roundtrips exactly. Bounded to 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB working data. Probe reports container/format/codec `pict`, dimensions, `frame_count: 1`, and the first raster header's `image_bits_per_channel`, `image_channels` (1 grayscale/indexed, 3 rgb, 4 rgba), `image_color_type` (`rgb`/`rgba`/`indexed`/`grayscale`), and `image_compression` (`raw`/`packbits`) without allocating pixel rows. Not an animated format or render output.
- **DPX** (`decode_dpx`/`encode_dpx`, no new dependency): big-endian (`SDPX`) and little-endian (`XPDS`) streams are parsed with the magic-selected endianness using the 768-byte file header and the 640-byte image header at byte offset 768. Version V1.0/V2.0 is validated from the first four version bytes (trailing version padding ignored). `generic_size` must be at least 1408 bytes (file + image headers); `generic_size`, `industry_size`, and `user_size` are bounds-checked within the input, and the file-level offset to image data must be at least their sum and within the input. Encryption key 0 and 0xFFFFFFFF are accepted; other keys are typed `unsupported`. File name, timestamp, creator, project, copyright, reserved, file size, ditto key, transfer characteristic, colorimetric specification, data sign, and reference low/high/quantity fields are ignored safely (including non-UTF8 strings and arbitrary/NaN float bits). Only `number_elements == 1` (0 is `decode`, >1 is `unsupported`) and orientation 0 (1..=7 are `unsupported`, other values `decode`) are accepted. Bounds are 16,384 px per side, 64 Mi pixels, 256 MiB input/output, and 256 MiB image data. Supported element 0 descriptors: 6 Luma (opaque grayscale), 50 RGB (opaque), 51 RGBA (straight alpha), 52 ABGR (components A,B,G,R mapped to straight RGBA); other descriptors are `unsupported`. Bit sizes: 8, 10, and 16 (other values `unsupported`). 8-bit uses packing 0 with contiguous `width*components` row bytes; 16-bit uses packing 0 with contiguous `width*components*2` row bytes and samples in header endianness; 8/16-bit packing 1/2 are `unsupported`. 10-bit supports packing 0 packed (10-bit samples packed LSB-first into header-endian 32-bit words, spanning word boundaries as needed, each row restarting on a 32-bit word boundary, unused bits ignored), packing 1 filled Method A (three samples per 32-bit word at bits 31..22, 21..12, and 11..2; bits 1..0 ignored), and packing 2 filled Method B (three samples per word at bits 29..20, 19..10, and 9..0; bits 31..30 ignored). 10-bit samples scale with round-to-nearest as `(v*255+511)/1023`, 16-bit as `(v*255+32767)/65535`, and 8-bit unchanged; output is straight-alpha RGBA8 with opaque alpha 255 when the descriptor has no alpha. Encoding 0 raw is supported; RLE encoding 1 and any other encoding are `unsupported`. Element 0 `data_offset` must be 0, 0xFFFFFFFF, or equal the file image offset; image data starts at the file-level offset. `end_of_line_padding` bytes after each row and `end_of_image_padding` bytes after the last row (0xFFFFFFFF treated as 0) are validated as part of the exact input span and ignored; truncation, trailing bytes, header/offset violations, and offset mismatches are `decode`. Encode writes deterministic big-endian `SDPX` V2.0 single-element 10-bit RGB at image offset 2048, generic 1664, industry 384, user 0, ditto key 1, encryption key 0xFFFFFFFF, zeroed text/reserved/orientation/industry headers, orientation 0, descriptor 50 with high data 1023, packing 1 filled Method A, encoding 0 raw, and big-endian words `(R<<22)|(G<<12)|(B<<2)` (bits 1..0 zero) using `(value*1023+127)/255` scaling; alpha is dropped opaque and 8-bit RGBA inputs roundtrip exactly. Probe reports container/format/codec `dpx`, dimensions, `frame_count: 1`, `image_bits_per_channel` 8/10/16, `image_channels` 1/3/4, `image_color_type` grayscale/rgb/rgba, `image_compression: raw`, and `video_bits_per_pixel` bit_size*channels. No Cineon/log transfer conversion, multi-element/subimages, RLE, YCbCr, planar layouts, or animation; not a render output.
- **Cineon** (`decode_cineon`/`encode_cineon`, no new dependency): big-endian (`.cin`) stills are parsed from the strict 1,024-byte generic header: magic `0x802A5FD7` at bytes 0..4, image-data offset at 4..8, generic header length at 8..12 (>= 1024), industry header length at 12..16, and user header length at 16..20. The sum of generic, industry, and user header lengths must fit inside the input, and the image-data offset must be at least that header end and inside the input; bytes between the declared header end and the image offset are ignored. Version/file size/file name/dates/reserved fields, per-channel metric and descriptor bytes (printing-density vs Rec709 transfer hints), low/high reference floats, chromaticities, label, origination/gamma, and industry/user payloads are parsed or skipped without UTF-8 or floating-point validation. Only `orientation == 0` is accepted (1..=7 typed unsupported, other values decode), `number_channels` must be 3 (0/>8 decode, 1/2/4..=8 unsupported), all three channel descriptors must declare bit size 10 (any other bit size typed unsupported) and identical width/height (mismatch decode). Pixel interleave must be 0, packing must be 5 (32-bit left-justified), data sign must be 0, and image sense must be 0; other values are typed unsupported. Data is packed big-endian with three 10-bit samples per 32-bit word: red in bits 31..22, green in bits 21..12, blue in bits 11..2, and bits 1..0 ignored; each RGB pixel is one word (row payload `width*4` bytes). End-of-line padding at byte 684 is skipped after every row and end-of-image (channel) padding at byte 688 after the last row, both validated as part of the exact input span and ignored (`0xFFFFFFFF` treated as 0). Truncated/overrunning data, offset mismatches, and trailing bytes return typed `decode`; other bit sizes/channels/packing/interleave/sign/sense and limits return typed `unsupported`. 10-bit code values are scaled to 8 bits with `(value * 255 + 511) / 1023` (round-to-nearest) and written as opaque RGBA8 alpha 255; no log-to-linear or transfer conversion is performed. Encode writes a deterministic big-endian V4.5 image at offset 2048 with generic header size 1024, industry size 1024, user size 0, file size, orientation 0, three channels (metric 0, descriptors 1/2/3, bit size 10, matching width/height, reference low 0 / high data 1023 / quantity 2.048), interleave 0, packing 5, unsigned positive data, zeroed metadata/industry/origination/padding, and `(R << 22) | (G << 12) | (B << 2)` big-endian words scaled by `(value * 1023 + 127) / 255`, dropping alpha opaque and roundtripping 8-bit RGB exactly. Bounds are 16,384 side, 64 Mi pixels, 256 MiB input/output/image data. Probe reports container/format/video_codec `cineon`, dimensions, `frame_count: 1`, `image_bits_per_channel: 10`, `image_channels: 3`, `image_color_type: rgb`, `image_compression: raw`, and `video_bits_per_pixel: 30`. Not an animated format or render output.
- **EMF** (`decode_emf`/`encode_emf`, no new dependency): little-endian Windows Enhanced Metafile stills (`.emf`) are bounded to 16,384 px per side, 64 Mi pixels, and 256 MiB input/output/working. Each decode also charges every raster record's clipped destination pixels against a cumulative work budget of 4 × 64 Mi = 268,435,456 pixels (`MAX_EMF_COMPOSITE_PIXELS`); the whole stream is preflighted against the budget before canvas allocation and each composite recharges its clipped area before pixel work, with over-budget streams returning typed `unsupported`. The first record must be `EMR_HEADER` (type 1) with an 88-, 100-, or 108-or-more-byte header size that is a multiple of 4, signature `0x464D4520` at byte 40, version `0x00010000` at byte 44, exact file `nBytes` and `nRecords`, reserved 0, positive `rclBounds`/`rclFrame` rectangles, and optional description/pixel-format ranges inside the header that do not overlap the fixed header; other header sizes or mismatched fields are typed `decode`. Records are 4-byte aligned and at least 8 bytes, with each record's declared size fitting inside the stream. The stream must end with exactly one `EMR_EOF` (type 14) whose `SizeLast` matches the record size, with no trailing bytes, and no second header record. Canvas width/height come from `rclBounds` and bytes are composited onto an opaque white RGBA8 canvas. Only raster records are interpreted: `EMR_BITBLT` (76, fixed 100 bytes), `EMR_STRETCHBLT` (77, fixed 108 bytes), `EMR_SETDIBITSTODEVICE` (80, fixed 76 bytes), `EMR_STRETCHDIBITS` (81, fixed 80 bytes), and `EMR_ALPHABLEND` (114, fixed 108 bytes). All require `SRCCOPY` and an identity world transform. `EMR_ALPHABLEND` requires `AC_SRC_OVER` with `BlendFlags == 0` and `AlphaFormat` 0 or `AC_SRC_ALPHA` (1); `AC_SRC_ALPHA` requires a 32-bit source DIB. BmiSrc/BitsSrc ranges are bounds-checked with exact DIB header/palette counts and full-bitmap or effective-band bits byte counts (BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit pixels, palette RGBQUAD entries, 16/32-bit masks, no RLE/JPEG/PNG). `EMR_SETDIBITSTODEVICE` reads signed `xDest`/`yDest`/`xSrc`/`ySrc`/`cxSrc`/`cySrc` (positive `cxSrc`/`cySrc` required, else typed `decode`), unsigned `iUsageSrc` (only `DIB_RGB_COLORS` 0), `iStartScan` and `cScans`; it maps the signed lower-left source rectangle into the scan band, clamps bottom-up bands and top-down effective height to the declared bitmap height, clips source/destination, treats zero `cScans`, `iStartScan` at or past the bitmap height, or an empty clipped intersection as validated no-draw no-ops (which still require valid DIB sections and a full-bitmap or effective-band payload), and accepts `BitsSrc` holding either the full bitmap or just the effective band rows. Source pixels are copied/scaled nearest-neighbor with signed destination width/height mirroring and clipping; alpha in a 32-bit BI_RGB/BI_BITFIELDS source is ignored except with `AC_SRC_ALPHA`. No-op records (including validated `EMR_SETDIBITSTODEVICE` no-draws) are skipped; every other record type (including vector/text records, `EMR_POLYGON`, `EMR_MASKBLT`, `EMR_EXTTEXTOUTW`, unknown types), other ROPs/usage/blend modes/alpha formats/transforms, compressed DIBs, and streams with no raster records return typed `unsupported` naming the record type/name. Encode writes a deterministic 108-byte `EmfMetafileHeaderExtension2` (device pixels 96 dpi, millimeter 0, micrometer 2540, `nRecords: 3`), one `EMR_STRETCHDIBITS` (80-byte fixed record plus 40-byte `BITMAPINFOHEADER` and bottom-up 32-bit BI_RGB BGRA bits), and a 20-byte `EMR_EOF`; alpha is dropped opaque and 8-bit RGB roundtrips exactly. Probe reports container/format/video_codec `emf`, dimensions, `frame_count: 1`, `image_bits_per_channel: 8`, `image_channels: 4`, `image_color_type: rgba`, `image_compression: metafile`, and `video_bits_per_pixel: 32`; probe parses the header/canvas without scanning records. Not an animated format or render output.
- **WMF** (`decode_wmf`/`encode_wmf`, no new dependency): little-endian Windows Metafile stills (`.wmf`) are bounded to 16,384 px per side, 64 Mi pixels, and 256 MiB input/output/working. Each decode also charges every raster record's clipped destination pixels against a cumulative work budget of 4 × 64 Mi = 268,435,456 pixels (`MAX_WMF_COMPOSITE_PIXELS`); the whole stream is preflighted against the budget before canvas allocation and each composite recharges its clipped area before pixel work, with over-budget streams returning typed `unsupported`. An optional 22-byte placeable header (key `0x9AC6CDD7`, reserved 0, XOR checksum over the first 10 words, positive bounding box) is validated when present. The 18-byte standard header must have type 1 or 2, 9 words, version `0x0300` (`0x0100` is typed `unsupported`, others `decode`), a 32-bit `size` word count matching the remaining bytes from the standard-header start, and `MaxRecord >= 3` within the record area. Records are 16-bit word-sized with declared sizes of at least 3 words, dispatched by the low byte of the function field; the stream must end with `META_EOF` (`0x0000`) of exactly 3 words and no trailing bytes. Canvas width/height come from the placeable header bbox or, without one, from the maximum positive destination extents, and bytes are composited onto an opaque white RGBA8 canvas. Only the raster subset is interpreted: `META_DIBBITBLT` (`0x40`, fixed 22 bytes / 11 words, high function byte 9), `META_DIBSTRETCHBLT` (`0x41`, fixed 26 bytes / 13 words, high function byte 11), `META_SETDIBTODEV` (`0x33`, fixed 24 bytes), and `META_STRETCHDIB` (`0x43`, fixed 28 bytes), all with `SRCCOPY` (and `DIB_RGB_COLORS` usage where present). Packed DIBs provide `BITMAPINFOHEADER` + optional masks/palette + pixel bits (BI_RGB/BI_BITFIELDS 1/4/8/16/24/32-bit, compressed DIBs unsupported) consuming the remaining payload except at most one zero pad byte for the full bitmap or effective band; malformed/truncated/mismatched payloads are typed `decode`. `META_SETDIBTODEV` reads signed `xDib`/`yDib`/`Width`/`Height`/`xDest`/`yDest` (positive `Width`/`Height` required, else typed `decode`), unsigned `ColorUsage` (only `DIB_RGB_COLORS` 0), `StartScan` and `ScanCount`; it maps the signed lower-left source rectangle into the scan band, clamps bottom-up bands and top-down effective height to the declared bitmap height, clips source/destination, treats zero `ScanCount`, `StartScan` at or past the bitmap height, or an empty clipped intersection as validated no-draw no-ops (which still require valid packed DIB sections and a full-bitmap or effective-band payload), and accepts full-bitmap or effective-band rows in the packed DIB. Source pixels are copied/scaled nearest-neighbor with signed destination width/height mirroring and clipping. No-op functions (including validated `META_SETDIBTODEV` no-draws) are skipped; `META_DIBBITBLT`/`META_DIBSTRETCHBLT` without a bitmap (playback-DC source) and every other record/function (including vector/text records, unknown functions), other ROPs/usage/compressed DIBs, and streams with no raster records return typed `unsupported` naming the function. Encode writes a deterministic 22-byte placeable header (origin 0,0, inch 1440, XOR checksum), 18-byte standard header, one `META_STRETCHDIB` (`0x0F43`, `SRCCOPY`, 40-byte `BITMAPINFOHEADER`, bottom-up 32-bit BI_RGB BGRA bits), and 6-byte `META_EOF`; alpha is dropped opaque and 8-bit RGB roundtrips exactly. Probe validates the header, all records, raster plans, packed-DIB payloads, every readable source pixel (including palette-index bounds), canvas limits and the cumulative work budget without allocating pixels, and reports container/format/video_codec `wmf`, dimensions, `frame_count: 1`, `image_bits_per_channel: 8`, `image_channels: 4`, `image_color_type: rgba`, `image_compression: metafile`, and `video_bits_per_pixel: 32` only for streams decode accepts; `probe_media` propagates matching typed decode/unsupported errors, while CLI `codec probe` falls back to the extension/prefix-detected format without `info`. Not an animated format or render output.
- **DDS** (`decode_dds`/`encode_dds`): pure-Rust DirectDraw Surface
  decoder/encoder. Decode validates the `DDS ` magic, 124-byte header size,
  required CAPS/HEIGHT/WIDTH/PIXELFORMAT flags, known/reserved flags, reserved
  header words, 32-byte pixel format, caps (`DDSCAPS_TEXTURE` required;
  cubemaps/volume/array caps unsupported), depth/volume, pitch/linear-size
  consistency, and payload size before allocating pixels. Only the top-level
  mip (level 0) is decoded; trailing mip levels are ignored. Legacy
  uncompressed formats: `DDPF_RGB` 8/16/24/32-bit contiguous non-overlapping
  masks including A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8 (32-bit),
  R8G8B8/B8G8R8 (24-bit), R5G6B5/A1R5G5B5/X1R5G5B5/A4R4G4B4/X4R4G4B4
  (16-bit), and generic contiguous masks; a missing alpha mask is opaque and
  channels scale as `(value*255 + max/2)/max`; 8-bit L8 (opaque gray) and A8
  (`[0,0,0,a]`, accepting A mask 0xFF or all-zero masks where the low byte is
  alpha). FourCC: DXT1/BC1 (4 bpp, 4-color or 3-color+transparent
  mode), DXT3/BC2 (explicit 4-bit alpha low nibble first, always 4-color color
  block), DXT5/BC3 (6/8-value interpolated alpha + 4-color color block),
  ATI1/BC4U (BC4 UNORM, 8-byte block decoded to R only with G/B=0/A=255),
  and ATI2/BC5U (BC5 UNORM, two BC4 blocks decoded to R/G, B=0, A=255);
  `BC4S` (signed BC4) is rejected as `unsupported`. Block grids require
  every block byte and crop non-multiple-of-4 dimensions. DX10 header (`DX10`
  FourCC + 20-byte header) supports R8G8B8A8_UNORM (28),
  R8G8B8A8_UNORM_SRGB (29), B8G8R8A8_UNORM (87), B8G8R8X8_UNORM (88),
  B8G8R8A8_UNORM_SRGB (91), B8G8R8X8_UNORM_SRGB (93), BC1_UNORM/BC1_UNORM_SRGB
  (71/72), BC2_UNORM/BC2_UNORM_SRGB (74/75), BC3_UNORM/BC3_UNORM_SRGB
  (77/78), BC4_UNORM (80), BC5_UNORM (83), BC6H_UF16 (95), BC6H_SF16 (96),
  BC7_UNORM (98), and BC7_UNORM_SRGB (99), requiring `TEXTURE2D`
  resource dimension, arraySize 1, no cubemap/misc flags, and rejecting
  premultiplied alpha; signed BC4_SNORM (81) and BC5_SNORM (84) are
  `unsupported`; `OPAQUE` alpha mode forces output alpha 255 for uncompressed
  and BC1/BC2/BC3/BC7 block formats (BC4/BC5/BC6H are already opaque). BC7
  decodes all eight BPTC modes (1/2/3-subset partitions, shared and
  per-endpoint P-bits, component rotation, mode-4 index selection, fixed
  anchor indices) to straight-alpha RGBA8; the reserved all-zero mode decodes
  to transparent black. BC6H decodes all fourteen endpoint modes
  (two-subset modes using the 32 partition sets and one-subset modes, UF16/SF16
  delta sign extension, inverse transforms, unquantization, and 3/4-bit index
  interpolation) to opaque RGBA8 through bounded deterministic half-float
  linear-to-sRGB conversion: values <= 0 or NaN clip to 0, values >= 1 or
  infinity clip to 255 (SF16 highlights and negatives are clipped and HDR
  values are not preserved), and reserved mode prefixes decode to opaque
  black. Both block decoders are pure-Rust, per-block allocation-free, and
  deterministic. Encode writes a deterministic
  uncompressed A8R8G8B8 DDS with 32-bit BGRA pixels, pitch `width*4`,
  mipMapCount 1, and `DDSCAPS_TEXTURE`, preserving straight alpha exactly.
  Bounds: input/output <=256 MiB (encode total includes the 128-byte header),
  side <=16,384 px, pixels <=64 Mi, RGBA output <=256 MiB. Malformed/truncated
  input and header inconsistencies are `decode`; unsupported FourCC/DXGI
  formats (DXT2/DXT4, signed BC4S/BC4_SNORM/BC5_SNORM, YUV, luminance-alpha),
  cubemaps/volume/array textures, DX10 1D/3D/premultiplied, and resource
  limits are `unsupported`. Probe reports dimensions, codec `dds`, additive
  `video_bits_per_pixel` (uncompressed bit depth or block bpp),
  `video_pixel_format` (for example `A8R8G8B8`, `R8G8B8A8_UNORM`, `DXT1`,
  `ATI1`, `BC4U`, `BC4_UNORM`, `BC6H_UF16`, or `BC7_UNORM_SRGB`), and
  `image_compression` (`raw`, `bc1`..`bc5`, `bc6h`, or `bc7`).
- **KTX2** (`decode_ktx2`/`encode_ktx2`): pure-Rust Khronos Texture 2.0
  decoder/encoder with no new dependency. Decode validates the 12-byte
  `«KTX 20»\r\n\x1A\n` identifier, the 80-byte header, supercompression
  scheme 0, 2D single-face non-array non-3D layout, bounded dimensions/typeSize
  1, `levelCount >= 1` for block formats, the level index (overflow, file
  bounds, alignment `lcm(texel_size,4)` = 4/12/8/16, non-overlap,
  `byteLength == uncompressedByteLength`, block-multiple byteLength, exact
  expected size for every level using `max(1, base >> level)` dimensions),
  DFD total size/offset, Khronos basic DFD block (version <= 2,
  format-matching RGBSDA, BC1A/BC3/BC4/BC5/BC6H/BC7, or ETC2 color model,
  1x1x1x1 or 4x4x1 texel blocks, bytesPlane matching 1..4-byte texels or
  8/16-byte blocks, exact 8-bit sample descriptors (`0..=255` range), 64-bit
  block sample descriptors (`0..=UINT32_MAX` range with BC1A/BC3/BC4/BC5
  channel IDs and offsets, or ETC2 COLOR channel 2 at offset 0 for RGB and
  LINEAR-qualified ALPHA channel 15 at offset 0 plus COLOR channel 2 at
  offset 64 for RGBA), and a single 128-bit channel-0 block sample for
  BC6H/BC7;
  the BC6H sample must use channel `RED` (0) with qualifier `FLOAT` (0x80)
  and range 0..=0x3F800000 for BC6H_UFLOAT or `FLOAT|SIGNED` (0xC0) and
  range 0xBF800000..=0x3F800000 for BC6H_SFLOAT, while the BC7 sample uses
  channel `RED` (0) with no qualifier and range 0..=UINT32_MAX; SRGB transfer
  for SRGB formats and LINEAR alpha qualifier for SRGB alpha samples where
  the DFD carries an alpha sample), and KVD
  entry framing before allocating pixels. Supported formats: R8_UNORM (9), R8G8_UNORM
  (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36),
  R8G8B8A8_UNORM/SRGB (37/43), B8G8R8A8_UNORM/SRGB (44/50),
  BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134),
  BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141),
  BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146),
  ETC2_R8G8B8_UNORM/SRGB (147/148), and ETC2_R8G8B8A8_UNORM/SRGB (151/152).
  Only level 0 is
  decoded into the output frame; trailing mips are validated for expected
  level dimensions `max(1, base >> level)` and exact uncompressed or
  block-compressed byte size, and are bounds/alignment/overlap-checked before
  being ignored.
  Non-multiple-of-4 block dimensions crop partial blocks; BC1_RGB special
  value is opaque black while BC1_RGBA is 1-bit transparent; BC3 decodes
  color + interpolated alpha; BC4 outputs R only (`[r,0,0,255]`); BC5
  outputs R/G (`[r,g,0,255]`); BC7 decodes all eight BPTC modes (reserved
  all-zero mode transparent black) to straight-alpha RGBA8; BC6H_UFLOAT/SFLOAT
  decode all fourteen endpoint modes to opaque RGBA8 through the same bounded
  deterministic half-float linear-to-sRGB conversion (clamped values,
  reserved modes opaque black). ETC2_R8G8B8 blocks decode ETC1 individual and
  differential modes plus ETC2 T/H/planar modes from big-endian 8-byte blocks
  to opaque RGBA8; ETC2_R8G8B8A8 blocks decode an 8-byte EAC alpha block
  (base/multiplier/table/modifier, zero-multiplier and low/high clamp cases)
  followed by the ETC2 color block to straight-alpha RGBA8. Missing channels
  become 0 and missing alpha 255; SRGB bytes (including BC7_UNORM_SRGB and
  ETC2 SRGB formats) are returned as-is in RGBA8.
  Encode writes deterministic minimal uncompressed
  VK_FORMAT_R8G8B8A8_UNORM (37) with typeSize 1, levelCount 1, no
  supercompression/KVD/SGD, a 92-byte basic DFD (RGBSDA, BT709 primaries,
  LINEAR transfer, straight alpha, 4 samples), level index entry at offset
  196, and level 0 only, preserving straight alpha exactly. Bounds: input/output
  <=256 MiB (encode total includes the 196-byte prefix), side <=16,384 px,
  pixels <=64 Mi, RGBA output <=256 MiB. Malformed/truncated input and
  header/index/DFD/KVD inconsistencies are `decode`; BasisLZ/Zstandard/ZLIB
  and other supercompression schemes, vkFormat 0/unsupported values (including
  BC2, BC4_SNORM/BC5_SNORM 140/142, ETC2_R8G8B8A1 punchthrough 149/150,
  EAC_R11 153/154, EAC_R11G11 155/156, ASTC), premultiplied alpha,
  1D/3D/array/cubemaps, and resource limits are `unsupported`. Probe reports
  dimensions, codec `ktx2`, additive `image_vk_format`, `image_type_size`,
  `image_mip_levels` (`max(1, levelCount)`), `video_bits_per_pixel`,
  `video_pixel_format` (for example `R8G8B8A8_UNORM`, `BC1_RGB_UNORM`,
  `BC6H_UFLOAT`, `BC7_SRGB`, or `ETC2_R8G8B8_UNORM`), and
  `image_compression` (`raw`, `bc1`, `bc3`, `bc4`, `bc5`, `bc6h`, `bc7`,
  `etc2`, or `etc2a`).

- **AV1 WebM** (`encode_av1_webm`, `encode_av1_opus_webm`,
  `decode_native_webm`, reusing the existing `rav1e`/`rav1d` AV1 adapters and
  in-repo EBML muxer/demuxer, no new dependency): video track `V_AV1` carries a
  required 4-byte `av1C` `CodecPrivate` derived from the encoded sequence
  header (configOBUs empty on encode; sequence header in-band in the first
  packet). Demux validates `av1C` marker/version/reserved bits, profile 0
  (Main), 8-bit (rejects high_bitdepth/twelve_bit), non-monochrome 4:2:0
  subsampling, chroma_sample_position <= 2, level (reserved 24-30 rejected,
  31 maximum parameters accepted), tier zero below level 4.0, and optional
  configOBUs framing (sequence header/metadata/padding only, at most one
  sequence header that must match all `av1C` fields and cover the track
  dimensions); decode prepends a configOBU sequence header when the first
  block lacks an in-band sequence header. One frame per SimpleBlock/Block;
  strict parsing rejects missing/invalid CodecPrivate, lacing, invisible or
  discardable block flags, reserved flag bits, BlockAdditions, CodecState,
  Slices, BlockVirtual, ReferenceFrame, unknown BlockGroup children,
  SilentTracks, encrypted blocks, `ContentEncodings`, AlphaMode,
  TrackOperation/TrackTranslate, malformed CRC-32 lengths (must be 4 bytes),
  and negative/non-final DiscardPadding. Quality is the 1..=100 AV1 scale
  (quantizer = 255 - quality*251/100); odd source dimensions pad to even
  at-least-16 and crop back to the WebM PixelWidth/PixelHeight; encoder
  output and decode are deterministic. Supported subset is exactly 8-bit
  4:2:0 Main profile 0 (no 10/12-bit, 4:2:2/4:4:4, monochrome, HDR, alpha,
  multi-track, subtitles, or encryption). Bounds match the existing WebM
  path: <=100,000 frames, dimensions <=16,384 px, <=64 Mi pixels/frame,
  WebM input/output and packet data <=512 MiB, <=4,000,000 elements,
  Opus 48 kHz mono/stereo, decoded RGBA <=8 GiB. `codec probe` reports
  container `webm`/`matroska`, `video_codec: av1`, dimensions, fps, duration,
  frame count, and optional `audio_codec: opus`; supported by `codec webm
  --video-codec av1` (optional `--audio` WAV), `codec av1 ... .webm` (silent),
  `codec frames`/probe/convert, engine video assets, and `render .webm
  --video-codec av1`.

- **Matroska (MKV)** (`encode_mkv`, `decode_native_mkv`, `probe_mkv`, reusing the existing `h264.rs`/`hevc.rs`/`av1.rs`/`vp9.rs`/`aac.rs`/`opus.rs`/`flac.rs`/`ogg_flac.rs` codec primitives, no new dependency): deterministic EBML `matroska` files with `Info` (`TimecodeScale=1_000_000`, `Duration`, MuxingApp/WritingApp NinoCut), `Tracks`, and `Clusters` of `SimpleBlock`/`BlockGroup` (BlockGroup only for final Opus `DiscardPadding`), one frame per block and no lacing. Video tracks: `V_MPEG4/ISO/AVC` (H.264 Constrained Baseline 8-bit 4:2:0 with `avcC` CodecPrivate from SPS/PPS), `V_MPEGH/ISO/HEVC` (HEVC Main 8-bit 4:2:0 with `hvcC` VPS/SPS/PPS), `V_AV1` (8-bit 4:2:0 Main profile 0 non-monochrome with 4-byte `av1C`, validated like WebM), or `V_VP9`. Audio tracks: `A_AAC` (AAC-LC 16..=192 kbps or HE-AAC v1 8..=192 kbps default 96, raw AudioSpecificConfig CodecPrivate; bitrate 16..=192 / 8..=192), `A_OPUS` (48 kHz mono/stereo OpusHead, CodecDelay, SeekPreRoll, final DiscardPadding), or `A_FLAC` (raw 34-byte STREAMINFO CodecPrivate; existing PCM16 mono/stereo 8-96 kHz wrapper profile; decoder also accepts STREAMINFO metadata-block, `fLaC`-prefixed, and dfLa-style CodecPrivate). Encode via `codec mkv <png-dir> <out.mkv> --video-codec h264|hevc|av1|vp9 [--audio WAV --audio-codec aac|heaac|opus|flac --audio-bitrate KBPS --audio-quality 1..=100]` or `codec h264/hevc/av1 ... .mkv`. Demux accepts known- and unknown-size `Segment`/`Cluster`, validates CodecPrivate records and field consistency (H.264 avcC version/reserved/trailing/SPS/pps, hvcC arrays/SPS, av1C fields/configOBUs, OpusHead/CodecDelay/SamplingFrequency, AAC AudioSpecificConfig AOT/channels/rate, FLAC STREAMINFO/channels/rate/BitDepth), validates CRC-32 values in parsed parents (EBML header, Segment, Info, Tracks, TrackEntry, Cluster, BlockGroup; 4-byte length + value match), rejects lacing, invisible/discardable/reserved flags, BlockAdditions/CodecState/Slices/BlockVirtual/ReferenceFrame, SilentTracks, encrypted blocks, ContentEncodings (encryption/compression), TrackOperation/TrackTranslate, AlphaMode != 0, subtitles/other track types, multiple video/audio tracks, unknown codecs (DTS etc), HE-AAC v2/PS, AAC core AOT != 2 and malformed/truncated EBML with typed errors. AAC-LC MKV has no gapless edit-list trim (decoded PCM includes priming/padding like HE-AAC MP4); Opus decodes to 48 kHz PCM16; FLAC decode returns PCM16 wrapper profile (extended FLAC profiles reject typed unsupported). Supported subset limits: <=100,000 video frames/blocks, <=1,000,000 audio packets, <=512 MiB input/output/packet data, <=4,000,000 elements, <=16,384 px side, <=64 Mi pixels/frame, <=65,536 CodecPrivate bytes, <=8 GiB decoded RGBA, <=64,000,000 decoded audio samples; no SeekHead/Cues/Tags are written (skipped bounded when reading), and chapters/attachments are skipped not interpreted. `codec probe` reports container `matroska`, `video_codec` `h264|hevc|av1|vp9`, dimensions/fps/frame count/duration, and optional `audio_codec` `aac|heaac|opus|flac`, `audio_profile` `aac_lc|heaac_v1`, sample rate/channels/bits/sample frames/duration. Supported by `codec frames`/`--audio WAV`, `codec convert` audio extraction, `audio analyze`, scene/timeline `.mkv` assets (asset kind `video_mkv`), and `render .mkv` (including `--split`).
- **AV1 in MP4** (`encode_av1_mp4`, `encode_av1_aac_mp4`,
  `encode_av1_aac_mp4_with_bitrate`, `encode_av1_heaac_mp4`,
  `decode_native_mp4`, `extract_av1_mp4_config`, reusing the existing
  `rav1e`/`rav1d` AV1 adapters, AAC-LC/HE-AAC audio paths, and in-repo ISO
  BMFF muxer/demuxer, no new dependency): deterministic single-video-track
  MP4 with `isom`/`mp42` `ftyp`, a `vide` track using an `av01` sample
  entry, required `av1C` derived from the encoded sequence header (configOBUs
  empty on encode; sequence header in-band in the first sample), and a
  BT.709 limited-range `colr` (`nclx`) box; each MP4 sample is one raw OBU
  access unit in `mdat`, `stts/stss/stsz/stsc/stco` tables are written, and
  optional audio uses existing `sowt` PCM16, AAC-LC `mp4a`/`esds`, or
  HE-AAC v1 `mp4a`/`esds` tracks. Decode/probe validate `av01`,
  `av1C` marker/version/reserved bits, profile 0 (Main), 8-bit (rejects
  high_bitdepth/twelve_bit), non-monochrome 4:2:0 subsampling,
  chroma_sample_position <= 2, level (reserved 24-30 rejected, 31 maximum
  parameters accepted), tier zero below level 4.0, optional configOBUs
  framing (sequence header/metadata/padding only, at most one sequence header
  matching all `av1C` fields and covering the track dimensions), and optional
  `colr` (nclx SDR BT.709/BT.601 limited only; HDR PQ/HLG/BT.2020,
  full-range, and non-BT.709 matrix return `unsupported`; `prof`/`rICC`
  profiles are passed through as opaque metadata). Decode reads standard
  `stco`/`co64`/`stsc`/`stsz`/`stts` sample tables, validates each
  sample as a framed OBU stream, prepends `av1C` configOBUs to the first
  sample when it lacks an in-band sequence header, requires a sequence header
  in configOBUs or the first sample, rejects malformed/truncated samples and
  empty/oversized tracks, and decodes through `rav1d` at the visible track
  dimensions (one decoded frame per sample). Encrypted/unsupported entries
  (`encv`/`enca`, `sinf`), 10/12-bit, other profiles/chroma layouts,
  monochrome, HDR/full-range `colr`, fragmented MP4 (`mvex`), subtitles,
  multi-track AV1 are unsupported; audio-only Opus-in-MP4 uses the separate
  `opus-mp4` path and is not muxed with AV1 video; AV1 video edit lists are
  not written or applied. Supported subset is exactly 8-bit 4:2:0 Main
  profile 0; bounds are <=100,000 frames, dimensions <=16,384 px and <=64 Mi
  pixels/frame, <=512 MiB encoded AV1, <=1 GiB MP4 bitstream, decoded RGBA
  <=8 GiB, and existing MP4 sample table limits (<=1,000,000 samples/chunks/
  entries, 32-bit `mdat`/duration). `codec probe` reports container `mp4`,
  `video_codec: av1`, dimensions, fps, duration, frame count, and optional
  `audio_codec: pcm|aac` + `audio_profile`; audio analyze/master/effect,
  `codec frames --audio`, `codec convert`, and timeline/asset audio decoding
  work through the existing MP4 audio paths; video assets decode through
  `decode_native_mp4`. Supported by `codec av1 <png-dir> <out.mp4>` (optional
  `--audio WAV --audio-codec aac|heaac|pcm --audio-bitrate KBPS`),
  `render .mp4 --video-codec av1` (AAC-LC/HE-AAC audio), `codec frames`,
  `codec probe`, and scene/timeline `.mp4` video assets.

## Audio codec details

- **HE-AAC v1 M4A/MP4** (`encode_heaac_m4a`/`encode_h264_heaac_mp4`/
  `decode_m4a`, pure-Rust `oxideav-aac`): audio-only ISO BMFF `.m4a` (`M4A `
  `ftyp`, `mp4a` + `esds`) and H.264+HE-AAC v1 `.mp4` use an explicit
  hierarchical SBR AudioSpecificConfig (AOT 5, core SBR rate index, extension
  SBR rate index, inner AAC-LC AOT 2) and decode through `oxideav-aac`
  `StreamDecoder::decode_raw_data_block`; `mp4a` input also accepts AAC-LC
  via the existing `rusty_aac` path. `codec probe` adds additive
  `audio_profile` (`heaac_v1`/`heaac_v2`/`aac_lc`); `heaac_v2` is ASC
  classification from an AOT 29/PS config only — HE-AAC v2/PS encoding and
  decoding are unsupported (HE-AAC v1 scope is AAC-LC core + SBR,
  mono/stereo, in ADTS/M4A/MP4). M4A/MP4 audio tracks have
  no gapless edit list, so decoded PCM includes encoder priming/flush frames
  (2048 output samples per packet, matching the ADTS API). Bounds mirror ADTS
  (coded <=256 MiB, PCM <=64,000,000 samples, <=1,000,000 frames).
- **HE-AAC v1 ADTS** (`encode_heaac_adts`/`decode_heaac_adts`, pure-Rust
  `oxideav-aac`): encodes PCM16 mono/stereo at SBR output rates 16000, 22050,
  24000, 32000, 44100, 48000, 64000, 88200, 96000 Hz (subject to the encoder's
  SBR band tables), target bitrate 8..=192 kbps (CLI default 96). ADTS frames
  carry the AAC-LC core rate with implicit SBR signalled in the fill element,
  matching standard ADTS HE-AAC carriage. Output is deterministic. The
  encoder adds its normal priming delay; `decode_heaac_adts` walks consecutive
  standard ADTS frames (verifying lengths and any ADTS CRC), decodes AAC-LC core
  with implicit SBR, returns the SBR output sample rate and channel count
  without gapless trimming. Bounds: coded bytes <=256 MiB, PCM samples
  <=64,000,000, frames <=1,000,000. Empty input is `invalid_frame`; unsupported
  rates/channels are `unsupported`; out-of-range bitrate is `encode`;
  malformed/truncated streams and trailing garbage are `decode`. Probe reports
  container `aac-adts`, audio codec `aac`, the ADTS header's AAC-LC core
  sample rate (implicit SBR output is twice the core rate), channels, sample
  frames, and duration.
- **AC-3** (`decode_ac3`/`probe_ac3`, pure-Rust `filmcraft-ac3` 0.9.0):
  raw AC-3 syncframes (`0x0B77`, bsid 8..=10) for standard 48/44.1/32 kHz and
  half/quarter-rate bsid 9/10 variants (24/22.05/16 kHz and 12/11.025/8 kHz),
  all AC-3 channel layouts from mono through 5.1 (1+1, 1/0, 2/0, 3/0, 2/1,
  3/1, 2/2, 3/2, with or without LFE) output in WAV/SMPTE order (L R C LFE
  Ls Rs) without downmix. Decoding is deterministic (fresh decoder per
  stream, dither seed derived per syncframe from its CRC words) and returns
  PCM16 via `round(sample*32768)` clamped to i16. Every syncframe is
  validated for syncword, header fields, and exact frame length with no
  trailing bytes; empty/truncated/malformed/wrong-family input, mid-stream
  sample-rate or channel changes, and non-finite decoder samples are
  `decode` (unsupported `bsid` 0..=7 or >16 and input/frame/sample caps are
  `unsupported`). No CRC verification, dynamic-range/dialnorm compression,
  transient pre-noise processing, or encoder; `.ac3` is not a `codec convert`
  target. Limits: coded bytes <=256 MiB, PCM samples <=64,000,000, frames
  <=1,000,000. Probe walks every syncframe header and reports container and
  audio codec `ac3`, sample rate, channels, sample frames, and duration.
- **E-AC-3** (`decode_eac3`/`probe_eac3`, pure-Rust `filmcraft-ac3` 0.9.0):
  raw E-AC-3 syncframes (`0x0B77`, bsid 11..=16) at 48/44.1/32 kHz plus
  reduced 24/22.05/16 kHz (`fscod=3`), 1/2/3/6 blocks per syncframe, all
  channel layouts mono through 5.1 in WAV/SMPTE order without downmix,
  spectral extension, and frame-based exponent strategies. Only independent
  primary substream 0 is decoded: dependent substreams and further
  independent programs are validated for header/frame length and skipped,
  so a 7.1 stream decodes as its 5.1 core; non-primary frames do not
  contribute to the reported format, samples, or PCM. Adaptive hybrid
  transform, enhanced coupling, and reserved stream type 3 return typed
  `unsupported`; malformed/truncated/wrong-family input, trailing bytes,
  mid-stream primary format changes, and non-finite decoder samples are
  `decode`. Decoding is deterministic (dither seed derived per syncframe
  from its CRC words), PCM16 `round(sample*32768)` clamped, with no CRC
  verification, dynamic-range/dialnorm compression, transient pre-noise
  processing, or encoder; `.ec3` is not a `codec convert` target. Limits:
  coded bytes <=256 MiB, PCM samples <=64,000,000, frames <=1,000,000.
  Probe walks every syncframe header and reports container and audio codec
  `eac3`, sample rate, channels, sample frames, and duration.
- **WavPack** (`decode_wavpack`/`probe_wavpack`, pure-Rust `wavicle` 0.1.0):
  raw WavPack v5 blocks (`wvpk`, stream version `0x402..=0x410`) with mono or
  stereo output and 16/24/32-bit integer PCM or 32-bit IEEE float, including
  false-stereo/joint-stereo blocks and non-standard `ID_SAMPLE_RATE` rates.
  Decoding is deterministic and returns PCM16: 16-bit samples are bit-exact,
  24-bit samples shift right by 8, 32-bit samples shift right by 16, and
  float samples are scaled by 32768, rounded half away from zero, and clamped
  to i16 (non-finite values are `decode`). Every block header, metadata
  sub-block, block contiguity, channel consistency, declared total sample
  count, CRC-32, and decoded magnitude is validated. Empty, no-audio,
  trailing-data, malformed, truncated, overrun, format-change, CRC, and
  magnitude errors are `decode`; hybrid/lossy streams, DSD, `.wvc`
  correction/shaping metadata, more than two channels, pre-4.0 versions,
  8-bit integer, unsupported float widths, and coded/block/PCM caps are
  `unsupported`. There is no encoder and `.wv` is not a `codec convert`
  target. Limits: coded bytes <=256 MiB, PCM samples <=64,000,000, blocks
  <=1,000,000. Probe reports container and audio codec `wavpack`, bits per
  sample, sample rate, channels, sample frames, and duration.
- **MP3** (`encode_mp3`/`encode_mp3_vbr`/`decode_mp3`, pure-Rust
  `rusty_mp3`): mono/stereo at MPEG Layer III sample rates 8000, 11025, 12000,
  16000, 22050, 24000, 32000, 44100, 48000 Hz. CBR bitrate 32..=320 kbps is
  snapped to the nearest legal bitrate for the MPEG version (MPEG-2/2.5 cap at
  160 kbps); VBR quality index 0..=9 maps to LAME-style quality (0 best/highest
  bitrate, 9 smallest); both emit a leading LAME-style Info (CBR) or Xing (VBR)
  tag frame with encoder delay and end padding and are deterministic. Decode
  skips leading ID3v2 tags, rounds f32 samples by `round(x*32768)` clamped to
  i16. When the stream starts with a valid LAME/Info/Xing tag frame and frame
  sizes are consistent, decode trims the presented audio range: skip encoder
  delay + 529-sample decoder delay and remove trailing end padding, restoring
  the exact input sample count for NinoCut CBR/VBR output. Streams without a
  valid tag are returned untrimmed. Limits: coded bytes <=256 MiB, PCM samples
  <=64,000,000; format changes between frames are `decode`; size caps and
  unsupported rates/channels/bitrates are `unsupported`. Probe skips leading
  ID3v2 for sample frames.
- **FLAC** (`encode_flac`/`decode_flac` legacy, `encode_flac_extended`/
  `decode_flac_extended` extended, pure-Rust `flacenc`/`claxon`/`rusty_flac`):
  the legacy `AudioBuffer` wrapper is PCM16 mono/stereo 8-96 kHz with exact
  sample round-trip and deterministic single-threaded encoding. The extended
  `FlacAudio` API covers 8/16/24/32-bit PCM, 1-8 channels, and 8000..=192000 Hz
  with exact lossless round-trips (validating sample ranges per bit depth);
  8-24-bit at <=96 kHz uses `flacenc`, while 32-bit and >96 kHz use pure-Rust
  `rusty_flac`; bits other than 8/16/24/32, >8 channels, or rates outside
  8-192 kHz are `unsupported`; empty/misaligned/out-of-range samples are
  `invalid_frame`; malformed/truncated streams are `decode`. Limits: coded
  bytes <=256 MiB, PCM samples <=32,000,000. Extended streams outside the
  legacy profile are rejected by the legacy wrapper and decoded by
  `decode_flac_extended`.
- **AAC-LC MP4** and **Opus WebM** remain as before: AAC bitrate 16..=192 kbps
  for MP4 AAC-LC; WebM Opus is 48 kHz mono/stereo CELT-only with pre-skip and
  DiscardPadding handling.

## Codec limits and behavior

| Codec | Limits | Behavior notes |
| --- | --- | --- |
| PNG | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; png-crate intermediate buffers <=64 MiB; RGBA8 output <=256 MiB; RGBA16 output/input <=256 MiB (<=33,554,432 px); linear HdrFrame output/input <=256 MiB (<=16,777,216 px) | `encode_png`/`decode_png` RGBA8 stills/sequences (decode normalizes every depth to RGBA8; 16-bit samples take high byte); 16-bit APIs `decode_png16`/`decode_png_hdr` support 16-bit gray/GA/RGB/RGBA interlaced or not (sRGB-encoded sRGB primaries, straight alpha, embedded profiles ignored), `encode_png16` deterministic 16-bit RGBA, `encode_png_hdr` clamp [0,1] + sRGB OETF (highlights clip); 1/2/4/8-bit/indexed rejected `unsupported` by 16-bit APIs; malformed/truncated `decode`; probe adds `image_bits_per_channel`/`image_color_type`; `codec convert .png --bit-depth 8|16`; engine assets/`codec frames` normalize 16-bit to RGBA8; not a render output; APNG 16-bit animation unsupported |
| GIF | Input/output <=256 MiB; frames <=4096; pixels/frame or screen <=16,777,216; 16-bit dimensions | Alpha threshold 128; per-frame deterministic quantization; full-canvas frames with Background disposal; fps delay nearest centisecond clamped 1..=65535; loop extension optional; decode returns timing/loop metadata |
| WebP | Input/output <=256 MiB; side <=16,384 px; pixels <=16,777,216; RGBA output <=256 MiB; animation frames <=4096; frame delay <=0xFFFFFF ms | Lossless still exact; lossy still/animation quality 1..=100 with lossless alpha; animation full-canvas with exact per-frame alpha, delays rounded to ms; decode returns all frames + delays + loop; malformed `decode`, limits `unsupported` |
| JPEG | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB; quality 1..=100 | Baseline encode drops alpha; decode L8/RGB24/CMYK/YCCK/L12/L16 to opaque RGBA8; invalid quality `encode`; malformed `decode`; limits `unsupported`; probe dimensions/codec `jpeg` |
| TGA | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB | Uncompressed/RLE 24/32-bit BGR/BGRA, 8-bit grayscale, 8-bit color map (24/32-bit entries); all four origins; 32-bit alpha only with non-zero descriptor alpha bits; encode deterministic uncompressed (`encode_tga`) or RLE (`encode_tga_rle`), 32-bit BGRA when any alpha !=255 else 24-bit BGR; malformed/truncated `decode`, unsupported depths/limits `unsupported`; probe dimensions/codec `tga` |
| ICO | Input/output <=256 MiB; <=256 entries; side <=256 px | Type 1 ICO (type 2 CUR handled by `cur`); embedded PNG or uncompressed 40-byte BITMAPINFOHEADER DIB (1/4/8/24/32-bit, optional AND mask); deterministic selection largest area, highest depth (PNG=32), lowest index; encode single PNG-compressed 32-bit RGBA8 entry; malformed/truncated `decode`, unsupported entries/limits `unsupported`; probe selected dimensions/codec `ico` |
| CUR | Input/output <=256 MiB; <=256 entries; side <=256 px | Type 2 CUR sharing ICO payload validation/selection; hotspots parsed and validated inside each entry image, ignored for selection/rendering/probe; encode `encode_cur(frame, hotspot_x, hotspot_y)` validates hotspot inside frame (CLI `--hotspot x,y` default 0,0), single PNG-compressed 32-bit RGBA8 entry; malformed/truncated/out-of-range hotspot `decode`/`invalid_frame`, unknown types/unsupported entries/limits `unsupported`; probe container/codec `cur` |
| XBM | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB | Strict 7-bit ASCII C text (`<name>_width`/`<name>_height`, optional `_x_hot`/`_y_hot`, `static [unsigned] char <name>_bits[]`), hex/octal/decimal 0..=255 literals, exact byte count, comments/whitespace; MSB-first padded rows with padding ignored; 1=opaque black, 0=transparent; deterministic encode bit 1 for alpha>=128 otherwise 0 (RGB discarded); malformed/truncated/non-ASCII/trailing `decode`, limits `unsupported`; probe container/codec `xbm`, `image_bits_per_channel` 1, `image_color_type` blackandwhite_alpha, `image_channels` 1 |
| XPM | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB; <=65,536 colors | Strict 7-bit ASCII XPM3 C array (`static [const] char *name[]`, printable ASCII strings/escapes, `W H N C`, 1..=4 char symbols, N color lines, H rows of `W*C` bytes); keys c/m/s/g/g4 with priority c,m,g,g4; `#RGB`/`#RRGGBB`/`#RRGGBBAA`/`None`/`background`; XPMEXT/other named colors/other hex lengths `unsupported`; malformed/truncated/trailing/duplicate/undefined symbols `decode`; deterministic lossless encode (first-appearance palette, 1..=4 char symbols over 92-char printable ASCII alphabet excluding quote/backslash, #rrggbb/#rrggbbaa); probe container/codec `xpm`, bits 8, color type rgba, channels 4 |
| PCX | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB; scanline working data <=256 MiB | Strict 128-byte header (manufacturer 0x0A, versions 0/2/3/4/5, encoding 0 raw or 1 byte-run RLE, bits_per_pixel 1/2/4/8, planes 1..=4, inclusive bounds with nonzero origins, bytes_per_line >= ceil(width*bpp/8), hres/vres/palette_info/screen/reserved ignored); 1/2/4-bit 16-color indexed (bpp*planes <= 4, header palette, plane 0 = LSB index, MSB-first padded rows), 8-bit 1-plane 256-color indexed (exact trailing 0x0C + 768-byte VGA palette), 8-bit 3-plane RGB, 8-bit 4-plane straight RGBA; strict per-plane-row RLE (0xC0 count 1..=63, no zero count/overrun/cross-plane run) or raw rows; trailing bytes rejected except exact VGA palette; missing/bad/truncated/extra palettes, truncated RLE/raw, zero counts, run overruns, trailing data `decode`; 8-bit 2-plane, low-bitplane >4 index bits, bpp>8, planes>4, limits `unsupported`; deterministic PCX v5 24-bit RGB RLE encode (3 planes, 8 bpp, even bytes_per_line zero padding, alpha dropped opaque); probe container/format/codec `pcx`, bits 1/2/4/8, channels 1/3/4, color type indexed/rgb/rgba, compression raw/rle |
| Sun Raster | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB; scanline working data <=256 MiB; colormap <=256 entries | Big-endian 32-byte header (magic 0x59a66a95, width/height, depth 1/8/24/32, length, type 0 RT_OLD/1 RT_STANDARD raw BGR/2 RT_BYTE_ENCODED continuous byte-run RLE/3 RT_FORMAT_RGB raw RGB, maptype 0 none/1 equal-RGB three planes/2 raw unsupported); 16-bit padded rows with ignored padding; RLE escape 0x80 with 0x00 = literal 0x80 and count 1..=255 repeating count+1 bytes, runs may cross rows, strict no overrun/trailing; maptype 1 depth 1 exact 2 entries, depth 8 1..=256 entries (out-of-range index `decode`), truecolor colormap unsupported; depth 1 MSB-first 0 black/1 white without map, depth 8 grayscale without map, depth 32 leading pad ignored opaque alpha 255; truncated/malformed/trailing/length mismatch `decode`; types 4/5/0xFFFF/other, depths other than 1/8/24/32, raw/unknown colormap, RGB type on 1/8-bit, limits `unsupported`; deterministic RT_STANDARD type 1 24-bit BGR raw encode (maptype 0, exact length, zero odd-width padding, alpha dropped opaque); probe container/format/codec `sunraster`, bits 1/8, channels 1/3/4, color type blackandwhite/grayscale/indexed/rgb/rgba, compression raw/rle, video_bits_per_pixel 1/8/24/32 |
| SGI RGB | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output/planar working data <=256 MiB | Strict big-endian 512-byte header (magic 474, storage 0 verbatim/1 RLE, bpc 1 only with bpc=2 typed unsupported, dimension 1/2/3 requiring dimension 1 ysize=1/zsize=1 and dimension 2 zsize=1, positive xsize/ysize, zsize 1..=4 with >4 unsupported, colormap 0 only with IDs 1..=3 unsupported, pixmin/pixmax/dummy/imagename ignored); planar channels stored bottom-to-top (SGI lower-left origin) with exactly xsize bytes per scanline and no row padding; zsize 1 grayscale opaque, 2 on dimension 3 grayscale+straight alpha, 3 RGB opaque, 4 straight RGBA; verbatim exact data with no truncation/trailing; RLE ysize*zsize BE STARTTAB/LENGTHTAB absolute offsets after tables, nonzero length, start after tables, range inside file, no trailing after furthest end, shared/non-monotonic rows accepted; per-row packets 0x00 terminator, 0x80|count literal 1..=127, count 1..=127 run value, 0x80 rejected, exact width and no early terminator/overrun/truncation/trailing; malformed/truncated/trailing/overflow/table/packet/invalid dimension combos `decode`; bpc=2, zsize>4, colormap IDs 1..=3, limits `unsupported`; deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top encode (pixmin 0/pixmax 255, zeroed dummy/imagename/colormap, alpha dropped opaque); encode targets .sgi/.rgb while .bw/.rgba are decode/asset extensions; probe container/format/codec `sgi`, bits 8, channels 1/2/3/4, color type grayscale/grayscale_alpha/rgb/rgba, compression raw/rle, video_bits_per_pixel 8/16/24/32 |
| XWD | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output/image data <=256 MiB; indexed/grayscale <=256 colors; TrueColor <=65,536 table entries | Strict big-endian 100-byte v7 header (byte_order at offset 28 only selects 0 LSBFirst / 1 MSBFirst pixel data word/bit order, other values typed decode errors), header_size >=100 within input (window name ignored), big-endian 12-byte XWDColor table + exact data length no truncation/trailing; ZPixmap 1/8/16/24/32 TrueColor contiguous nonzero non-overlapping masks within depth scaled to 8, optional TrueColor XWDColor table accepted/validated (flags 0x07, pad 0) and ignored, 1/8-bit indexed/grayscale tables (unique in-range pixels, flags 0x07, pad 0, high-byte 16-bit RGB, colormap_entries bounded), 1/8/16-bit gray ramp, XYBitmap 1-bit single plane, XYPixmap MSB-first 1-bit planes depth 1..=32; XY formats use Xlib xoffset + bitmap_unit (8/16/32 <= bitmap_pad) + bitmap_bit_order + byte_order unit normalization; bytes_per_line >= XCreateImage rounded stride (ZPixmap ceil(width*bpp/bitmap_pad)*(bitmap_pad/8), XY ceil((width+xoffset)/bitmap_pad)*(bitmap_pad/8), padding ignored), bitmap_unit/pad 8/16/32, bit_order 0/1, xoffset <= window_width, bits_per_rgb 1..=16, colormap_entries <=65,536; DirectColor/unsupported formats/bpp/visuals, indexed/grayscale tables >256 entries, TrueColor tables >65,536 entries, >8-bit gray tables, limits unsupported; malformed/truncated/trailing/mask/palette/stride/unit/order errors decode; opaque RGBA8 output alpha 255; deterministic big-endian header byte_order 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 encode (standard masks, bits_per_rgb 8, bitmap unit/pad 32, bytes_per_line width*4, window name NinoCut\0 header_size 108, alpha dropped opaque); probe container/format/codec `xwd`, bits max-mask-width/index-bits/1/8/16, channels 3 rgb/1 indexed-grayscale, color type rgb/indexed/grayscale/blackandwhite, compression raw, video_bits_per_pixel |
| PICT | Input/output/working data <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB; encode width <=4095 | 512-byte padded, `PICT`-prefixed, or trimmed big-endian picture record; ignored `picSize`, validated positive `picFrame`; v2 `0011 02FF 0C00` + 24-byte `HeaderOp` (`0xFFFE`/`0xFFFF`) word-aligned opcodes, v1 `11 01` (+ padded form) byte-aligned; NOP/Clip/Version/HeaderOp/Short+LongComment/EndOfPicture/BitsRect+Rgn/PackBitsRect+Rgn/DirectBitsRect+Rgn; white opaque RGBA8 canvas with picFrame clipping, srcRect crop, dstRect nearest-neighbor placement, Clip/embedded inversion regions; 1-bit BitMap 0 white/1 black, indexed 1/2/4/8 PixMap value/position ColorTable (<=256 entries, RGB16 high byte, missing black), DirectBits packTypes 0/1/2/3/4 (raw RGB555, raw XRGB/straight ARGB, raw 24-bit RGB, PackBits16 RGB555, planar PackBits RGB/ARGB); 1-byte PackBits row prefix rowBytes <=250 else 2-byte, strict RLE/overrun/truncation/trailing; reserved rowBytes 0x4000, bad rows/regions/tables/RLE/header/trailing `decode`; unsupported opcodes (QuickTime/JPEG/text/vector/pattern) and layouts/limits `unsupported`; deterministic 512-byte-padded v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB encode (72 dpi extended HeaderOp, width <=4095, alpha dropped opaque); probe `pict` bits/channels/color_type rgb/rgba/indexed/grayscale/compression raw/packbits |
| DPX | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA output/image data <=256 MiB | Big/little-endian SDPX/XPDS 768-byte file header + 640-byte image header at 768; V1.0/V2.0; generic size >=1408, generic+industry+user bounds and image offset >= header end within input; encryption 0/0xFFFFFFFF only; metadata ignored; single element, orientation 0; descriptors Luma 6/RGB 50/RGBA 51/ABGR 52; bit 8/10/16; 8/16 packing 0 header-endian rows; 10-bit packing 0 packed LSB-first word-aligned rows or filled Method A/B (3 samples/word, ignored pad bits); scale 10/16 round-to-nearest -> RGBA8 straight alpha opaque when absent; encoding 0 raw only (RLE 1 unsupported); element offset 0/0xFFFFFFFF/equal; eol/eoa padding exact span ignored (0xFFFFFFFF=0), truncation/trailing decode; limits/multi-element/orientation/descriptor/bit/packing/RLE/encryption unsupported; deterministic BE SDPX V2.0 10-bit RGB Method A raw offset 2048, generic 1664/industry 384/user 0, ditto 1, encryption 0xFFFFFFFF, zeroed headers, alpha dropped, exact 8-bit roundtrip; probe `dpx` bits/channels/color_type/compression raw/video_bits_per_pixel |
| Cineon | Input/output <=256 MiB (encode includes 2048-byte header); side <=16,384 px; pixels <=64 Mi; RGBA output/image data <=256 MiB | Strict big-endian 1024-byte generic header (magic 0x802A5FD7, generic >=1024, generic+industry+user bounds inside input, image offset >= header end and inside input, metadata/channel descriptors/transfer hints/chromaticity/gamma/origination/industry/user ignored safely); orientation 0 only; 3-channel RGB; all channels 10-bit and dimension-consistent; interleave 0, packing 5, sign 0, sense 0; big-endian words R 31..22/G 21..12/B 11..2, bits 1..0 ignored; row payload width*4 bytes; eol/eoi padding validated in exact span and ignored (0xFFFFFFFF=0); round-to-nearest (v*255+511)/1023 to opaque RGBA8 without log conversion; encode deterministic big-endian V4.5 at offset 2048 with zeroed metadata, (R<<22)|(G<<12)|(B<<2) words, alpha dropped opaque, exact 8-bit roundtrip |
| DDS | Input/output <=256 MiB (encode includes 128-byte header); side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB | Top-level mip only; legacy DDPF_RGB 8/16/24/32-bit masks (A8R8G8B8/X8R8G8B8/A8B8G8R8/X8B8G8R8/R8G8B8/B8G8R8/R5G6B5/A1R5G5B5/A4R4G4B4/generic), L8, A8; FourCC DXT1/BC1, DXT3/BC2, DXT5/BC3, ATI1/BC4U, ATI2/BC5U; DX10 R8G8B8A8/B8G8R8A8/B8G8R8X8 UNORM/SRGB, BC1/BC2/BC3 UNORM/SRGB, BC4_UNORM, BC5_UNORM, BC6H_UF16/SF16 (95/96), BC7_UNORM/SRGB (98/99); BC7 all 8 BPTC modes straight-alpha RGBA8 (reserved all-zero mode transparent black, OPAQUE alpha mode forces 255), BC6H all 14 endpoint modes opaque RGBA8 via bounded half-float linear-to-sRGB conversion (values <=0/NaN clip 0, >=1/infinity clip 255; reserved modes opaque black); strict block bounds/odd crop; encode deterministic uncompressed A8R8G8B8 BGRA preserving straight alpha; signed BC4S/BC4_SNORM/BC5_SNORM, cubemaps/volume/arrays/premultiplied/unsupported formats `unsupported`, malformed/truncated `decode`; probe dimensions/codec `dds` + `video_bits_per_pixel`/`video_pixel_format`/`image_compression` |
| KTX2 | Input/output <=256 MiB (encode includes 196-byte prefix); side <=16,384 px; pixels <=64 Mi; RGBA output <=256 MiB | Uncompressed 2D single-face non-array non-3D `typeSize` 1 textures: R8_UNORM (9), R8G8_UNORM (16), R8G8B8_UNORM/SRGB (23/29), B8G8R8_UNORM/SRGB (30/36), R8G8B8A8_UNORM/SRGB (37/43), B8G8R8A8_UNORM/SRGB (44/50); block-compressed BC1_RGB_UNORM/SRGB (131/132), BC1_RGBA_UNORM/SRGB (133/134), BC3_UNORM/SRGB (137/138), BC4_UNORM (139), BC5_UNORM (141), BC6H_UFLOAT/SFLOAT (143/144), BC7_UNORM/SRGB (145/146), ETC2_R8G8B8_UNORM/SRGB (147/148), ETC2_R8G8B8A8_UNORM/SRGB (151/152) with BC1A/BC3/BC4/BC5/BC6H/BC7/ETC2 DFD color models, 4x4x1 blocks, 64-bit samples for BC1A/BC3/BC4/BC5 and ETC2 (ETC2 RGB COLOR channel 2; ETC2 RGBA LINEAR-qualified ALPHA channel 15 at offset 0 plus COLOR channel 2 at offset 64), 128-bit channel-0 sample for BC6H/BC7 (BC6H `RED` sample FLOAT 0x80 range 0..=0x3F800000 or FLOAT|SIGNED 0xC0 range 0xBF800000..=0x3F800000; BC7 `RED` sample no qualifier range 0..=UINT32_MAX), 8/16-byte planes, per-level expected sizes with level dimensions max(1, base >> level), block-aligned levels and partial-block crop; strict identifier/header/level-index/DFD/KVD validation; level 0 output only (trailing mip entries dimension/size/bounds/alignment/overlap-validated, ignored); SRGB formats require SRGB transfer + linear alpha samples where an alpha sample exists; BC7 straight alpha (reserved all-zero mode transparent black), BC6H opaque alpha via bounded half-float linear-to-sRGB clamping (reserved modes opaque black), ETC2 ETC1 individual/differential + ETC2 T/H/planar RGB with opaque alpha (RGB) or straight EAC alpha (RGBA); missing channels 0/alpha 255; encode deterministic uncompressed VK_FORMAT_R8G8B8A8_UNORM (37) preserving straight alpha; BasisLZ/Zstandard/ZLIB/other supercompression, vkFormat 0/other (BC4_SNORM/BC5_SNORM/BC2/ETC2 punchthrough 149/150/EAC_R11 153/154/EAC_R11G11 155/156/ASTC), premultiplied alpha, 1D/3D/array/cubemaps/limits `unsupported`; malformed/truncated/DFD/level-index/KVD errors `decode`; probe dimensions/codec `ktx2` + `image_vk_format`/`image_type_size`/`image_mip_levels`/`video_bits_per_pixel`/`video_pixel_format`/`image_compression` |
| Radiance HDR | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; linear RGBA f32 working buffer <=256 MiB (<=16,777,216 px); RGBA8 output <=256 MiB | RGBE/XYZE headers, signed X/Y order normalization, new-style RLE and old-style/raw; RGBE/XYZE -> linear f32 RGBA (alpha 1.0); RGBA8 clamp + sRGB OETF + alpha=1; deterministic RGBE encode (RLE widths 8..=32767 else raw), alpha discarded; malformed/truncated/trailing `decode`, unsupported FORMAT/limits `unsupported`; probe dimensions/codec `hdr` |
| ICNS | Input/output <=256 MiB; <=256 entries; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB | PNG entries `icp4`..`ic14`; legacy ARGB (`ic04`/`ic05`), RGB RLE (`is32`/`il32`/`ih32`/`it32`, legacy `icp4`/`icp5`), masks (`s8mk`/`l8mk`/`h8mk`/`t8mk`); selection largest area, highest depth (PNG/ARGB=32, RGB=24), lowest index; encode single PNG entry for square sides 16..=1024; malformed/truncated/trailing `decode`, JPEG 2000/unsupported entries/limits `unsupported`; probe selected dimensions/codec `icns` |
| AVIF | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB; <=4096 items/properties/extents | Single primary `av01` still item (8-bit 4:2:0; `colr` nclx BT.709/BT.601 limited/full, default BT.709 limited) plus optional monochrome full-range alpha auxiliary item; encode deterministic still AVIF (primary BT.709 limited 4:2:0 + optional alpha, quality 1..=100); animated `avis`/tracks, HEIF/HEIC (separate heif codec), 10/12-bit, HDR transfer/primaries, 4:2:2/4:4:4/identity, monochrome primary, grid/overlay/derived items, external/idat storage, unknown essential properties `unsupported`; malformed/truncated/trailing/outside-mdat `decode`; probe dimensions/codec `avif` |
| HEIF/HEIC | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB; <=4096 properties/items/extents | Single primary `hvc1`/`hev1` still item (8-bit 4:2:0 Main HEVC from `hvcC` + item extents; `colr` nclx BT.709/BT.601 limited/full, default BT.709 limited; `ftyp` brands heic/heix/hevc/hevx/mif1/msf1); encode deterministic opaque still HEIC/HEIF (BT.709 limited, quality 1..=100); non-opaque alpha/alpha auxiliary items, sequences/moov/avis, grid/overlay/derived items, 10-bit/HDR/multilayer, other chroma, ICC/prof/rICC, external/idat storage, unknown essential properties `unsupported`; malformed/truncated/trailing/outside-mdat `decode`; probe container/format/codec `heif`, dimensions, bits 8, pixel format `yuv420p` |
| QOI | Input/output <=256 MiB (encoded output checked incrementally); side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB | Strict `qoif` 14-byte header (channels 3|4, colorspace 0 sRGB|1 linear), INDEX/DIFF/LUMA/RUN/RGB/RGBA chunks (3-channel streams must decode opaque), exact 8-byte end marker, no trailing bytes; output straight RGBA8; encode deterministic standard QOI colorspace 0 with channels 3/4 and lossless RGBA8 roundtrip; malformed/truncated/run-overflow/trailing/end-marker `decode`; limits `unsupported`; probe dimensions/codec `qoi` + `image_channels`/`image_colorspace` |
| JPEG XL | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB; working allocations <=512 MiB (`MAX_JXL_WORKING_BYTES`) | Decode-only v1 via pure-Rust `jxl-oxide` 0.12.6 (`default-features = false`, no rayon/threads/CMS/C/FFI): bare codestream (`ff 0a`) or JXL box container; keyframe 0/first displayed frame only; orientation applied; color requested as sRGB (built-in enum conversions); grayscale/RGB expanded opaque; first alpha preserved straight (associated alpha un-premultiplied); extra channels after first alpha ignored; CMYK/unsupported colour/ICC/CMS conversions and limits `unsupported`; malformed/truncated/bad-box/missing-frame `decode`; no encoder; probe container/format/codec `jxl`, orientation-applied dimensions, `image_bits_per_channel`, `image_color_type`, `image_channels`, `image_colorspace`, `frame_count: 1` for stills |
| JPEG 2000 | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB; decoder working set <=512 MiB (`MAX_JPEG2000_WORKING_BYTES`) | Decode + deterministic lossless encode v1 via pure-Rust `oxideav-jpeg2000` 0.0.22 (`default-features = false`): raw Annex A J2K codestreams (`ff 4f ff 51` SOC+SIZ) and JP2/JPH files (12-byte signature box); frame 0 only; reversible 5-3 and lossy 9-7 (HTJ2K/JPH accepted when decoded); gray/RGB/YCbCr/RGBA/palette to straight-alpha RGBA8, 1-16-bit scaling, JP2 opacity straight/un-premultiplied; strict trailing-EOC and `ihdr`/`SIZ` rejection; signed/mixed-precision/>16-bit/unsupported layouts/coding tools and limits `unsupported`; malformed/truncated/bad-box `decode`; encode deterministic lossless (`EncodeOptions::default()`: reversible 5-3, MCT auto, 3 levels, 64x64 code-blocks, 1 layer, LRCP) to JP2 (`.jp2`) or raw J2K (`Container::J2k` for `.j2k`/`.j2c`); `.jph` decode-only/never encoded; probe container/format/codec `jpeg2000`, `has_video: true`, `frame_count: 1`, `image_bits_per_channel`, `image_color_type`, `image_channels`, `image_colorspace` |
| Netpbm | Input/output <=256 MiB; side <=16,384 px; pixels <=64 Mi; RGBA8 output <=256 MiB | P1/P2/P3 ASCII and P4/P5/P6 binary PBM/PGM/PPM plus P7 PAM (MAXVAL 1..=255 scaled; BLACKANDWHITE/GRAYSCALE/RGB/BLACKANDWHITE_ALPHA/GRAYSCALE_ALPHA/RGB_ALPHA; P4 padded rows; comments/whitespace; straight RGBA8); deterministic P6 PPM RGB8 encode dropping alpha; MAXVAL >255/16-bit, unknown PAM tuples, limits `unsupported`; malformed/truncated/trailing/bad-maxval/sample `decode`; probe container/format/codec `netpbm`, source `image_channels`, `image_color_type` |
| PSD | Input/output <=256 MiB; side <=16,384 px (PSD format allows 30,000); pixels <=64 Mi; RGBA8 output <=256 MiB | PSD v1 composite decode: 8BPS signature, version 1 only (PSB v2 typed `unsupported`), zero reserved bytes, 1..=56 channels, 8/16-bit depth, RGB/Grayscale/CMYK modes (bitmap/indexed/duotone/Lab/multichannel typed `unsupported`), bounds-skipped color mode/resources/layer sections (flattened composite only, no layer decode/edit), Raw and PackBits RLE planar data with strict row-table/overflow/trailing checks (ZIP/other typed `unsupported`), high-byte 16-bit normalization, straight-alpha channel convention (RGB 4/grayscale 2/CMYK 5; extra channels ignored opaque), naive CMYK->RGB; deterministic minimal PSD v1 RGB8/RGBA8 Raw encode (3 opaque/4 straight alpha) lossless roundtrip; malformed/truncated/trailing/overflow `decode`, unsupported/limits `unsupported`; probe container/format/codec `psd`, `image_bits_per_channel`/`image_channels`/`image_color_type`/`image_color_mode`/`image_compression` |
| VP8 IVF | <=100,000 frames; side <=16,384; <=64 Mi pixels/frame; encoded <=512 MiB; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`) | BT.709 limited 8-bit 4:2:0; alpha ignored; even/16-padded with visible crop; quality 1..=100 bpp mapping; every frame one packet; exact rational fps; deterministic |
| AV1 IVF | Same IVF bounds as VP8 | `rav1e` single-threaded low-latency CQ (quantizer = 255 - quality*251/100); `rav1d` 8-bit 4:2:0 decode via isolated FFI adapter; alpha ignored; even/16-padded with visible crop; deterministic |
| AV1 in MP4 | <=100,000 frames; side <=16,384; <=64 Mi pixels/frame; encoded <=512 MiB; bitstream <=1 GiB; decoded RGBA <=8 GiB; MP4 samples/chunks/entries <=1,000,000; audio shares PCM16/AAC-LC 16..=192 kbps/HE-AAC v1 8..=192 kbps limits | `isom`/`mp42` `ftyp`, `av01` + required `av1C` derived from the sequence header (empty configOBUs on encode), BT.709 limited `colr` nclx, one raw OBU sample per frame, `stts/stss/stsz/stsc/stco`; decode validates `stco`/`co64`, `av1C`/configOBUs/`colr` SDR limited rules, framed OBUs per sample, configOBU prepending to first sample when needed; 8-bit 4:2:0 Main profile 0 non-monochrome only; encrypted `encv`/`sinf`, HDR/full-range, 10/12-bit, fragments (`mvex`), subtitles, multi-track; audio-only Opus-in-MP4 is handled by the separate `opus-mp4` codec and is not muxed with AV1 video; deterministic; no AV1 video edit list |
| H.264 Annex-B | <=100,000 frames; side <=16,384; <=2,000,000 NALs; <=1 GiB bitstream; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`) | Constrained Baseline 8-bit 4:2:0 BT.709; alpha ignored; quality 1..=100; gop_size 250/min_keyint 25; SPS/PPS prepended; VUI timing fps; odd sizes encoded even with SEI `NINOCUT-H264DIM1` original dimensions; deterministic |
| HEVC Annex-B / MP4 | <=100,000 frames; side <=16,384; <=2,000,000 NALs; <=1 GiB bitstream; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`) | Main-profile 8-bit 4:2:0 BT.709; alpha ignored; quality 1..=100; keyint 60; odd sizes encoded even with SEI `NINOCUT-HEVCDIM1` original dimensions; deterministic. MP4 uses `hvc1`/`hvcC` (single VPS/SPS/PPS per list), 4-byte lengths, `stts/stss/stsz/stsc/stco`; `hev1` decode/probe accepted from sample entry; no `hvc2`/multilayer; audio variants share existing AAC-LC/HE-AAC/PCM limits and have no gapless edit list |
| MPEG-TS | Input <=256 MiB; packets <=6,000,000; PES <=64 MiB; elementary stream <=256 MiB; <=1,000,000 ADTS frames; output <=1 GiB; H.264/HEVC video limits above; AAC-LC 16..=192 kbps; HE-AAC v1 8..=192 kbps mono/stereo | 188-byte packets; PAT/PMT CRC32, PCR in video adaptation fields, PES PTS 90 kHz, one access unit and one ADTS frame per PES; strict sync/adaptation/continuity/PES validation; typed `decode` for malformed/truncated, `unsupported` for scrambling/limits/no supported streams; deterministic |
| FLV | Input <=512 MiB; mux output <=256 MiB; tags <=1,000,000; tag payload <=24-bit max (16,777,215 bytes); onMetaData <=1 MiB; <=100,000 video frames; <=1,000,000 audio frames; <=2,000,000 NALs; timestamps <=7 days (604,800,000 ms); H.264 limits above; AAC-LC 1-6 channels 16..=192 kbps; HE-AAC v1 mono/stereo 8..=192 kbps | Strict FLV v1 header/flags/data offset/PreviousTagSize0; tag headers/stream id 0/PreviousTagSize; 24+8-bit timestamps monotonic per track; AMF0 onMetaData validation (encrypted/unsupported script rejected); AVC sequence header before NALUs, composition time 0, AVCC NAL lengths, optional end-of-sequence; AAC AudioSpecificConfig AAC-LC/HE-AAC v1 only (PS/v2 unsupported); no edit list (decoded AAC includes priming/flush frames); deterministic; typed decode/unsupported errors |
| ProRes MOV | <=100,000 video frames; side <=16,384; <=1 GiB movie bitstream; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`); <=100,000 boxes; <=1,000,000 entries; optional PCM16 audio <=64,000,000 sample frames and <=256 MiB PCM, 1-8 channels, 8000..=192000 Hz | Single QuickTime ProRes video track plus optional single PCM16 little-endian `soun` audio track (`sowt` v0 <=65535 Hz or `lpcm` v2 <=192000 Hz; `stsz` fixed `2*channels` bytes, `stts/stsc/stco`, no edit lists); 6 profiles/fourccs; 10-bit 4:2:2 (422 profiles, opaque) or 4:4:4 (4444/4444XQ with alpha); BT.709 limited; rejects multiple audio/video tracks, compressed/encrypted/other audio entries typed `unsupported`, malformed tables/bounds typed `decode`; deterministic |
| DNx MOV | Same MOV limits as ProRes MOV (<=100,000 frames, side <=16,384, <=1 GiB movie, <=8 GiB decoded RGBA, <=100,000 boxes, <=1,000,000 entries; optional PCM16 audio <=64,000,000 sample frames/<=256 MiB PCM, 1-8 channels, 8000..=192000 Hz) | `AVdn` encode (profiles `lb`/`sq`/`hq` 8-bit 4:2:2, `hqx` 10-bit 4:2:2, `444` 10-bit 4:4:4 RGB; 4:2:2 requires even width) and `AVdn`/`AVdh` decode (all `filmcraft-dnx` CIDs 1235..=1260/1270..=1274, 8/10/12-bit 4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha, BT.709/BT.2020); exact-size CBR sample validation (truncated/trailing rejected), optional PCM16 `sowt`/`lpcm` audio, no edit lists; malformed tables/bounds typed `decode`, unsupported profiles/audio/limits typed `unsupported`; deterministic |
| MXF | <=100,000 frames; side <=16,384; <=1 GiB movie; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`); <=1024 tracks; <=1,000,000 audio chunks; optional PCM16 audio <=64,000,000 sample frames/<=256 MiB PCM, 1-8 channels, 8000..=192000 Hz | OP1a frame-wrapped or OP-Atom single-essence clip-wrapped VC-3 with encoder profiles `lb`/`sq`/`hq`/`hqx`/`444` (same CIDs/size/chroma rules as DNx MOV, 4:2:2 even width) and decoder coverage of all `filmcraft-mxf` VC-3 CIDs; optional OP1a Broadcast Wave PCM16 audio (padded/truncated to picture duration; OP-Atom rejects audio encode); decode PCM wave/AES3 ST 331 to interleaved PCM16; strict contiguous bounded KLV/partition/index/sample validation; unsupported picture/sound essence typed `unsupported`, malformed/truncated/trailing/overlap/cyclic data typed `decode`; deterministic package IDs/timecode/metadata and zeroed timestamp; no field-coded encode |
| APV | Input/output <=1 GiB; <=100,000 frames; side <=16,384; <=64 Mi pixels/frame; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`); <=4096 PBUs/Access Unit | Raw RFC 9924 `.apv` v1: `au_size`-prefixed Access Unit sequences or a single direct `aPv1` Access Unit; encoder profiles `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10` (default `422-10`, aliases accepted; fixed QP 0..=63 at 10-bit, 0..=75 at 12-bit); 4:2:2 even width required, 444/4444/400 any width; BT.709 limited-range encode from RGBA8 (alpha carried only by 4444, otherwise opaque), strict trailing-data rejection, deterministic single-threaded straight RGBA8 decode (BT.709/BT.2020 limited/full range, limited-range 4:0:0 expansion); known profile/chroma/bit-depth conformance; malformed/truncated/trailing typed `decode`, unsupported profile/layout/limit typed `unsupported`; `--fps` and audio flags rejected typed; no container muxing, no audio, no frame-rate metadata, no interlaced encode, not a render output |
| MPEG-2/MPEG-1 video | Input <=1 GiB; <=100,000 frames; side <=16,384; <=64 Mi pixels/frame; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`) | Raw video elementary stream decode-only v1 via `filmcraft-mpeg2v` 0.9.0 (default features disabled, deterministic single-threaded): start-code validation distinguishes MPEG-2 (sequence extension present) from MPEG-1; 4:2:0 and 4:2:2 chroma, progressive/interlaced frame and field pictures, field-pair weaving, B-frame display order, `repeat_first_field` parsed without frame duplication, rational frame rate incl. extensions, odd-dimension cropping; limited-range integer BT.601/BT.709 to opaque straight RGBA8 with nearest-neighbour chroma upsampling; 4:4:4 chroma and limit violations typed `unsupported`, malformed/truncated/corrupt input typed `decode`; no encoder, no audio, no container muxing, not a render output |
| Ogg Theora | <=100,000 frames; side <=16,384; <=1 GiB stream; decoded RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`); <=2,000,000 pages; <=100,064 packets | Ogg `.ogv` fixed serial; 8-bit 4:2:0 BT.709; alpha ignored; quality 1..=100; keyint 30; 4:2:0 decode only; odd picture sizes in 16-aligned coded frames; deterministic |
| Ogg Opus / Vorbis | Ogg input/output <=256 MiB; pages <=2,000,000; packets <=1,000,000; packet <=64 MiB; PCM <=64,000,000 samples; duration <=3600 s | Version 0, CRC-32 0x04C11DB7 init 0 no xorout, lacing, continued packets, BOS/EOS, granule positions; Opus encode 48 kHz 1-8 ch, quality 0..=100 (CLI 1..=100), pre-skip 120, mapping family 0/1, fixed serial, deterministic; Opus decode family 0/1 1-8 ch incl. nonstandard family-1 multistream, pre-skip/EOS trim; Vorbis encode mono/stereo 8-192 kHz quality 0..=100 (CLI 1..=100), fixed serial, gapless; Vorbis decode 1-8 ch, f32 `round(x*32768)` clamp, Symphonia gapless + EOS; `decode_ogg*` single-stream only, multi-stream API by serial; unknown codecs `unsupported`; bad CRC/truncation/missing EOS `decode` |
| Ogg FLAC | Ogg input/output <=256 MiB; pages <=2,000,000; packets <=1,000,000; packet <=64 MiB; FLAC coded bytes <=256 MiB; PCM <=32,000,000 samples (FLAC decoder cap; Ogg allows 64,000,000); duration <=3600 s; 8/16/24/32-bit; 1-8 channels; 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) | Mapping version 1.0 (`0x7F "FLAC"` major 1 minor 0, header-packet count, `"fLaC"`, STREAMINFO; 79-byte BOS page; `VORBIS_COMMENT` first metadata packet; one native FLAC frame per Ogg packet); cumulative sample granules; page sequence/CRC/BOS/EOS via shared Ogg parser; validates metadata block types/lengths and STREAMINFO/totals/frame CRCs/frame sequence/granule; bounded unknown metadata skipped; legacy/extended FLAC profiles reuse existing FLAC encoder/decoder; deterministic; malformed mapping/version/frame/CRC/truncation/granule mismatch `decode`, unsupported mapping version or FLAC profile/limits `unsupported`; no cover-art/application semantics; in-memory API only |
| HE-AAC v1 ADTS / M4A / MP4 | Coded <=256 MiB; PCM <=64,000,000 samples; <=1,000,000 frames; encode mono/stereo; SBR rates 16-96 kHz subject to `oxideav-aac` SBR band tables; bitrate 8..=192 kbps | ADTS uses implicit SBR in fill element; M4A/MP4 use explicit hierarchical SBR ASC (AOT 5) in `mp4a`/`esds`; deterministic; decode returns all SBR frames without gapless trim/edit list; malformed/truncated/trailing garbage `decode`; unsupported rate/channels `unsupported`; out-of-range bitrate `encode`; probe adds `audio_profile`; M4A/MP4 decode also accepts AAC-LC |
| MP3 | Coded <=256 MiB; PCM <=64,000,000 samples; CBR 32..=320 kbps; VBR quality 0..=9; mono/stereo; MPEG Layer III rates 8-48 kHz | CBR snaps legal bitrate (MPEG-2/2.5 cap 160 kbps); LAME/Info or Xing tag with delay/padding; deterministic; decode skips ID3v2, trims valid LAME tags by encoder delay + 529 decoder delay + padding for exact NinoCut round-trip, untrimmed otherwise; empty `invalid_frame`; unsupported `unsupported` |
| AC-3 | Coded <=256 MiB; PCM <=64,000,000 samples; frames <=1,000,000; bsid 8..=10; 1+1/mono/stereo/3.0/2.1/3.1/2.2/5.1 (1..=6 channels); 8-48 kHz (bsid 9/10 half/quarter rate); bitrate 32..=640 kbps scaled for bsid 9/10 | Decode-only v1 (no encoder); strict syncframe header/length walk with no trailing bytes; deterministic per-stream decoder with per-syncframe CRC-word dither seed; PCM16 `round(sample*32768)` clamped; WAV/SMPTE order without downmix; no CRC check/dynamic-range/dialnorm/transient pre-noise; empty/truncated/malformed/wrong-family/format-change `decode`; bsid 0..=7/>16/caps `unsupported`; probe reports container/format `ac3`, `audio_codec: ac3` |
| E-AC-3 | Coded <=256 MiB; PCM <=64,000,000 samples; frames <=1,000,000; bsid 11..=16; 1..=6 channels (mono through 5.1); 16-48 kHz (48/44.1/32 kHz plus 24/22.05/16 kHz); 1/2/3/6 blocks per syncframe | Decode-only v1 (no encoder); strict syncframe walk validating non-primary frames and skipping them; independent primary substream 0 only (7.1 decodes as 5.1 core); deterministic; spectral extension and frame-based exponent strategies supported; adaptive hybrid transform/enhanced coupling/reserved stream type 3 `unsupported`; malformed/truncated/wrong-family/format-change `decode`; no CRC check/dynamic-range/dialnorm/transient pre-noise; probe reports container/format `eac3`, `audio_codec: eac3` |
| WavPack | Coded <=256 MiB; PCM <=64,000,000 samples; blocks <=1,000,000; block version `0x402..=0x410`; mono/stereo; 16/24/32-bit integer PCM or 32-bit float | Decode-only lossless v1 (no encoder); raw `wvpk` lossless blocks only; deterministic PCM16 (16-bit exact, 24-bit `>>8`, 32-bit `>>16`, float `round(x*32768)` clamped); strict block/sub-block/contiguity/CRC/magnitude/declared-total validation; custom `ID_SAMPLE_RATE` rates; hybrid/lossy/DSD/`.wvc`/>2 channels/pre-4.0/8-bit integer/non-32-bit float/caps `unsupported`; malformed/truncated/overrun/no-audio/trailing `decode`; probe reports container/format `wavpack`, `audio_codec: wavpack` |
| FLAC | Coded <=256 MiB; PCM <=32,000,000 samples; 8/16/24/32-bit; 1-8 channels; 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) | Exact lossless deterministic single-threaded; empty `invalid_frame`; unsupported bits/channels/rates/caps `unsupported`; malformed/truncated `decode` |
| FLAC in MP4/M4A | FLAC coded/stream bytes <=256 MiB; PCM <=32,000,000 samples; MP4 samples <=1,000,000; dfLa metadata blocks <=4096; 8/16/24/32-bit; 1-8 channels; 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) | ISO BMFF fLaC sample entry + version-0 dfLa STREAMINFO metadata blocks; one FLAC frame per MP4 sample; stsc/stco/stsz/stts, no stss; audio-only mux (no video track); deterministic; decode validates sample-entry/STREAMINFO consistency, dfLa blocks/bounds, frame sync/CRC-8/CRC-16/sequence, STREAMINFO totals, and existing FLAC decoder; malformed/truncated `decode`; unsupported version/profile/encrypted/other entries/limits `unsupported`; no gapless edit list or cover-art semantics |
| ALAC | Coded <=256 MiB; PCM <=32,000,000 samples; frame length 1..=65536; 16/24-bit; mono/stereo; 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) | Exact lossless deterministic single-threaded; canonical 24-byte/36-byte ALACSpecificConfig validation (compatibleVersion=0, pb/mb/kb, maxRun, maxFrameBytes, avgBitRate); decoder handles SCE/CPE elements, adaptive LPC orders 0..=31 and prediction_type 15, Rice history/escape, zero runs, stereo decorrelation, 16/24-bit extra bits, END tag 7, trailing <=7 padding bits; empty `invalid_frame`; compressed frame with kb=0 or unsupported bits/channels/rates/caps `unsupported`; malformed/truncated `decode` |
| ALAC in MP4/M4A | ALAC coded/stream bytes <=256 MiB; PCM <=32,000,000 samples; MP4 samples <=1,000,000; 16/24-bit; mono/stereo; 8-192 kHz (legacy wrapper PCM16 mono/stereo 8-96 kHz) | ISO BMFF alac sample entry + one version-0 flags-0 alac magic-cookie FullBox (28-byte body wrapping 24-byte ALACSpecificConfig); one ALAC frame per MP4 sample; stsc/stco/stsz/stts, no stss; audio-only mux (no video track); deterministic; decode validates sample-entry/cookie consistency (channelcount/samplesize and <=65535 Hz 16.16 samplerate), cookie fields, chunk offsets/mdat bounds, nonempty samples <= maxFrameBytes, total coded <=256 MiB, and bounded ALAC frame decode; malformed/truncated `decode`; unsupported cookie versions/profiles/encrypted (`enca`/`sinf`/`schm`/`tenc`) or other entries/fragmented `mvex`/limits `unsupported`; no gapless edit list, cover-art, multi-track, or fragmented MP4 semantics |
| Opus in MP4/M4A | MP4 input/output <=256 MiB; coded <=256 MiB; PCM <=64,000,000 samples; MP4 samples <=1,000,000; 48 kHz; 1-8 channels; quality 0..=100 (CLI 1..=100 default 80) | ISO BMFF `Opus` sample entry with exactly one version-0 `dOps` (big-endian pre-skip/input rate/output gain, output gain 0, mapping family 0/1), `soun` track, `stts` 960-sample durations with trimmed final sample, 48000 media timescale, `mdhd` duration = `stts` sum = pre-skip + input frames, `stsc`/`stco`/`stsz`, no `stss`/edit list; audio-only mux (no video track); deterministic; decode validates sample entry (`samplesize=16`, entry rate/channels), single `dOps`, mapping family/OpusHead consistency, channel count 1-8, duration/timescale/tables, nonempty samples and codec limits, rejects encryption (`sinf`/`schm`/`tenc`) and fragmented `mvex`; bounded Opus multistream decode with pre-skip/trailing trim; probe subtracts pre-skip from stored duration; malformed/truncated `decode`, unsupported profile/encrypted/fragmented/limits `unsupported`; no multi-track/cover-art semantics |
| Other native codecs | AVI/VP9/AV1 WebM/Matroska decoded video RGBA <=8 GiB (`MAX_NATIVE_DECODED_BYTES`, shared with H.264/HEVC/VP8/AV1/ProRes/Theora); H.264/VP9/AV1 WebM/Matroska <=100,000 frames; VP9/AV1/Opus/WebM streams <=512 MiB; WebM <=512 MiB, dimensions <=16,384, elements <=4,000,000; Matroska <=512 MiB input/output/packet data, <=4,000,000 elements, <=16,384 px, <=64 Mi pixels, <=65,536 CodecPrivate, <=1,000,000 audio packets, <=64,000,000 decoded audio samples; CLI codec helper inputs <=256 MiB where the codec input cap applies; CLI media files <=2 GiB | All demuxers/muxers validate bounds, table/sample counts, typed errors; AAC-LC bitrate 16..=192 kbps; WebM/Matroska Opus 48 kHz mono/stereo CELT-only with pre-skip/DiscardPadding; Matroska lacing/subtitles/encryption/unknown codecs typed unsupported |

## Codec capabilities and hardware report

`codec capabilities --json` (global, no session, non-mutating) is the
authoritative machine-readable description: supported formats (including
PNG 16-bit APIs/limits, JPEG, BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, Sun Raster, SGI RGB, XWD, PICT, DPX, Cineon, EMF, WMF, TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, HEIF/HEIC, QOI, JPEG XL (decode-only), JPEG 2000 (decode + deterministic lossless JP2/J2K encode), Netpbm, PSD, Ogg Opus, Ogg Vorbis, Ogg FLAC encode/decode, FLAC-in-MP4/M4A encode/decode, ALAC-in-MP4/M4A encode/decode, Opus-in-MP4/M4A encode/decode (`opus-mp4`), VP8/AV1 IVF, AV1-in-MP4 (`av1-mp4`), raw

H.264 Annex-B, HEVC, ProRes, Ogg Theora, HE-AAC ADTS, WebP lossy/animated,
MP3 CBR/VBR, extended FLAC 8/16/24/32-bit, raw AC-3 and E-AC-3 decode-only
v1 (`ac3`/`eac3`), raw WavPack decode-only v1 (`wavpack`)), encode/decode availability,
limits, `render_outputs` (`png`,
`mp4`, `webm`, `mkv`, `gif`, `webp`, `jpg`, `jpeg`, `mov`, `ogv`, `ivf`, `hevc`), and
a `hardware_acceleration` status block.

The pure-Rust `ninocut-codec::hardware` framework provides a deterministic,
side-effect-free `probe_hardware()` with:

- `HardwareCodec` variants for H.264/HEVC/AV1/VP9/AAC/Opus decode and encode,
  plus `HardwareBackendInfo { id, name, platform, codecs, available,
  probe_detail }`, `HardwareCapabilities { available, supported, reason,
  backends, software_codecs }`, and optional dispatch seams
  `try_hardware_decode` / `try_hardware_encode`.
- A compile-time backend registry (`HardwareBackend` trait; static entries
  registered in `crates/ninocut-codec/src/hardware.rs`). On Windows it registers
  `windows-media-foundation` (H.264/HEVC decode/encode via hardware MFTs
  enumerated with `MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER`; cached
  deterministic probe; COM/MF init balanced; `windows` is a target-specific
  0.52 dependency; all `unsafe` FFI/COM isolated in `hardware_windows.rs` with
  SAFETY comments) alongside the unavailable placeholder. Linux registers only
  the placeholder. Unit tests compile a mock backend under `cfg(test)` to
  verify probe/dispatch/fallback without claiming real hardware. Adding a real
  backend means implementing `HardwareBackend`, registering it at compile time,
  reporting accurate availability, and returning `None` for unsupported
  codecs; `Some(Err(..))` carries `HardwareDispatchError { backend_id, codec,
  message }` so callers fall back safely without corrupting output.
- Optional H.264/HEVC decode/encode dispatch seams: when no backend is
  available they return `None` and the existing pure-Rust software path
  produces byte-identical output; hardware failures fall back safely and the
  fallback metadata stays observable. Windows MF H.264/HEVC decode/encode is
  wired through these seams (Annex-B access units/SPS/PPS, NV12/RGB32 output,
  AVCC-to-Annex-B output normalization, HEVC VPS/SPS/PPS sequence headers and
  dimension SEI); AV1/VP9/audio hardware operations remain unwired and fall
  back to software.
- No system codec library, runtime loader, device enumeration side effect, or
  network access is required.

`codec hardware --json` returns the probe payload. In current hosted CI
(Linux; Windows runners without a real hardware H.264/HEVC MFT) `available: false`,
`supported: false`, a `reason` explaining no usable hardware backend is
available and software codecs are deterministic, a non-empty `backends` array
with each backend's availability/`probe_detail` (including the Windows
hardware-MFT enumeration detail or the unavailable placeholder), `software_codecs`,
and the `extension_point` description. Hardware acceleration is never faked;
software codecs remain deterministic across machines, and any hardware failure
falls back byte-identically to software.

## Render output formats

`render start` chooses the format from the output extension and rejects
unsupported combinations with a typed error (never a silent format change).
All outputs stay inside the session folder and are published atomically.
`--split N` (2-32 workers) works for all render formats: workers render frame
ranges, the parent merges frames in order and performs the final encode; strict
warnings are aggregated and failures leave no partial output.

| Extension | Frames | Video / audio | Constraints |
| --- | --- | --- | --- |
| `.mp4` | range or single frame | H.264 with AAC-LC/HE-AAC/PCM audio, HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` (HEVC/AV1 silent or AAC-LC/HE-AAC audio) | `--split N` (2-32), `--audio WAV`, `--audio-effect-plugin ID [--audio-effect-params JSON] [--audio-effect-preset NAME]`, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--video-codec auto|hevc|av1`, `--audio-codec auto|aac|heaac`, `--audio-bitrate` (16..=192 kbps for AAC-LC, 8..=192 for HE-AAC), `--encoding-preset` |
| `.png` | exactly one frame | PNG RGBA8, silent | Rejects ranges and audio flags (`--audio`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--audio-bitrate`, `--target-lufs`); `--split N` is validated but fails typed frame-count error because one frame < N |
| `.jpg` / `.jpeg` | exactly one frame | JPEG still, silent | Same silent/audio rejections; `--split N` fails typed frame-count error; `--video-quality 1..=100` controls JPEG quality when given, otherwise resolved encoding default/preset applies (default 85; reported in `encoding.video_quality`) |
| `.webm` | range or single frame | VP9 (default) or AV1 (`--video-codec av1`) with optional Opus audio; silent when no audio | `--split N` (2-32), `--video-codec auto|vp9|av1`, `--audio WAV`, `--audio-effect-plugin` flags, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--audio-bitrate`, `--encoding-preset`; resolved audio/codec mapping reported in `encoding` |
| `.mkv` | range or single frame | Matroska; H.264 (default), HEVC, AV1, or VP9 via `--video-codec h264|hevc|av1|vp9`, with optional AAC-LC/HE-AAC v1/Opus/FLAC audio via `--audio-codec auto|aac|heaac|opus|flac`; silent when no audio | `--split N` (2-32), `--audio WAV`, `--audio-effect-plugin` flags, `--normalize-audio`, `--mastering`, `--target-lufs`, `--video-quality`, `--audio-bitrate` (AAC-LC/HE-AAC or Opus quality mapping; rejected for FLAC), `--encoding-preset`; resolved audio/codec mapping reported in `encoding` |
| `.gif` | range or single frame | Animated GIF, loop infinite, silent | Rejects explicit `--audio`, `--audio-effect-plugin`, `--normalize-audio`, `--mastering`, `--audio-bitrate`, `--target-lufs`; `--split N` (2-32) allowed; alpha threshold 128, deterministic quantized palette, <=4096 frames, <=16M pixels/frame |
| `.webp` | exactly one frame | Lossless WebP still, silent | Single frame only; rejects audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split N` fails typed frame-count error |
| `.mov` | range or single frame | QuickTime ProRes 422 HQ with optional PCM16 audio via `--audio WAV` and `--audio-codec auto|pcm`; silent when no audio source | `--split N` (2-32), `--audio WAV`, `--audio-effect-plugin` flags, `--normalize-audio`, `--mastering`, `--target-lufs`; `--audio-codec` other than auto/pcm and `--audio-bitrate` rejected typed `invalid_argument`; PCM audio 1-2 channels (audio analysis path) at 8000..=192000 Hz; no edit lists |
| `.ogv` | range or single frame | Ogg Theora, silent | Rejects audio/audio-effect/normalize/mastering/target-lufs/audio-bitrate; `--split N` (2-32) allowed; 8-bit 4:2:0 opaque |
| `.ivf` | range or single frame | VP8 IVF by default or AV1 IVF with `--video-codec av1`, silent | `--video-codec auto|vp8|av1` (vp8 only for `.ivf`; av1 for `.ivf`, `.webm`, `.mp4`, or `.mkv`; h264/hevc for `.mp4`/`.mkv`, vp9 for `.webm`/`.mkv`; other combinations typed `invalid_argument`); rejects audio/audio-effect/normalize/mastering flags; `--split N` allowed |
| `.hevc` | range or single frame | HEVC Main 8-bit 4:2:0 Annex-B elementary stream, silent | Rejects audio/audio-effect/normalize/mastering flags; `--split N` allowed |

`--mastering` works only for formats with audio (`.mp4`, `.webm`, `.mkv`, `.mov`) and
requires audio to be present (timeline mix or `--audio WAV`). It enables
dynamic mastering: 3-band multiband compressor, optional target-LUFS gain
from `--target-lufs` (default -14 LUFS, valid -70..=-5), and a 4x true-peak
look-ahead limiter (ceiling -1 dBFS). Without `--mastering`, the existing
`--normalize-audio` path remains deterministic linear scalar gain + peak
ceiling and is unchanged. `--target-lufs` requires `--normalize-audio` or
`--mastering`; `--normalize-audio`/mastering flags are rejected for silent
formats. `--audio-effect-plugin ID` (with `--audio-effect-params JSON` /
`--audio-effect-preset NAME`) applies an installed v3 audio plugin once in
the parent to prepared render audio after file/timeline mixing and before
normalization/mastering; it requires audio, is rejected for silent formats,
and split renders apply it once in the parent. The summary adds optional
`audio.plugin` = `{plugin_id, frames, channels, sample_rate, fuel_used}`, and
dry-run `audio_plan` adds `plugin`/`plugin_preset`. The render summary includes
an `audio.mastering` report with
`lufs_before`, `lufs_after`, `peak_dbfs_before`, `peak_dbfs_after`,
`max_gain_reduction_db`, `average_gain_reduction_db`,
`limiter_max_reduction_db`, `target_reached`, `clipped_samples`, and the
effective `config`.

`render start --dry-run` validates the session, project, range, format,
audio plan (including audio-effect plugin load, params/preset, and explicit
audio input limits), mastering/normalization flags, encoding options, and
fonts; on success it returns the planned resolution, frame rate, frame count,
output extension/codecs, audio plan, font source, and `warnings` (empty for a
valid plan; invalid combinations return typed errors) with `dry_run: true`. It
writes no media and creates no output directories. `RenderSummary` includes
`format`, `video_codec`, and `audio_codec` alongside the existing
output/frame/encoding/audio/warning fields. Use the `encoding` block in the
summary as authoritative for WebM audio bitrate/quality and JPEG quality
mapping.

## Engine asset support

`asset import`, `asset relink`, and `project validate` accept these extensions:

```text
png  gif  webp  jpg  jpeg  bmp  dds  ktx2  tga  ico  cur  xbm  xpm  pcx  pict  pct  dpx  cin  xwd  ras  sun  sgi  rgb  bw  rgba  tif  tiff  exr  hdr  pic  icns  avif  heic  heif  qoi  jxl  jp2  j2k  j2c  jph  pnm  ppm  pgm  pbm  pam  psd  glb  gltf  mp4  mkv  webm  avi  mov  ogv  ivf  h264  hevc  h265  ts  flv  wav  mp3  flac  aiff  aif  aifc  caf  ac3  ec3  wv  ogg  oga  opus  m4a
```

- `png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `qoi`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`: image assets. PNG assets use the bounded native PNG codec decoder (`decode_png`: all bit depths including 16-bit gray/GA/RGB/RGBA are normalized to RGBA8, 16-bit samples take the high byte, Adam7 deinterlaces, alpha/tRNS preserved); BMP, DDS, KTX2, TGA, ICO, CUR, XBM, XPM, PCX, PICT, XWD, Sun Raster, SGI RGB, TIFF, OpenEXR, Radiance HDR, ICNS, AVIF, HEIF/HEIC, QOI, JPEG XL, JPEG 2000, Netpbm, and PSD are still images decoded to RGBA8; DDS assets report kind `image_dds` and decode the documented legacy/DXT1/DXT3/DXT5/BC5/DX10 top-level-mip subset; KTX2 assets report kind `image_ktx2` and decode the documented uncompressed R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB top-level-mip subset; EXR and HDR use the documented clamp + sRGB OETF conversion and encode/linearization rules, ICNS selects one entry deterministically, AVIF decodes a still `av01` primary item plus optional alpha auxiliary item (opaque `image_avif` assets render as still images; animated `avis` is unsupported), `.heic`/`.heif` assets report kind `image_heic`/`image_heif` and decode a single opaque `hvc1`/`hev1` HEVC Main 8-bit 4:2:0 still item (alpha auxiliary items and sequences unsupported), `.qoi` assets report kind `image_qoi` and decode lossless straight-alpha RGBA8, `.jxl` assets report kind `image_jxl` and decode JPEG XL keyframe 0 (raw codestream or box container) to straight-alpha RGBA8 with orientation applied, sRGB color request, and first-alpha handling (decode-only; no encode), `.jp2`/`.j2k`/`.j2c`/`.jph` assets report kind `image_jpeg2000` and decode JP2/JPH files or raw J2K codestreams (frame 0 of the single codestream, strict trailing/ihdr-SIZ checks, .jph decode-only) to straight-alpha RGBA8, and `.cur` assets report kind `image_cur` and decode CUR (type 2, hotspot validated and ignored for rendering) to RGBA8; `.xbm` assets report kind `image_xbm` and decode strict XBM text (1 = opaque black, 0 = transparent); `.xpm` assets report kind `image_xpm` and decode strict XPM3 palette subset to straight-alpha RGBA8, `.pcx` assets report kind `image_pcx` and decode the documented ZSoft PCX raw/RLE, indexed 16/256-color, 3-plane RGB, and 4-plane straight RGBA layouts to RGBA8, `.pict`/`.pct` assets report kind `image_pict` and decode the documented QuickDraw PICT v1/v2 bitmap/indexed/direct subset to RGBA8, `.ras`/`.sun` assets report kind `image_sunraster` and decode the documented Sun Raster raw/RLE, depth 1/8/24/32, and equal-RGB colormap subset to opaque RGBA8, `.sgi`/`.rgb`/`.bw`/`.rgba` assets report kind `image_sgi` and decode the documented SGI RGB verbatim/RLE 8-bit 1..=4-channel subset (bottom-to-top planar rows, straight alpha for 2/4-channel data, opaque 1/3-channel) to RGBA8, `.xwd` assets report kind `image_xwd` and decode the documented XWD v7 ZPixmap/XYBitmap/XYPixmap, masks/indexed/grayscale subset to opaque RGBA8, and `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` assets report kind `image_netpbm` and decode P1-P7 Netpbm to RGBA8 (deterministic P6 PPM encode drops alpha), and `.psd` assets report kind `image_psd` and decode flattened PSD v1 composite images (RGB/Grayscale/CMYK, 8/16-bit, Raw/RLE) to straight-alpha RGBA8. PNG/JPEG and
  single-frame GIF/WebP are still images. Multi-frame GIF and WebP are stored
  in the engine `AssetMap` as animated images with all composited RGBA frames,
  per-frame millisecond delays, and loop metadata; `image()` still returns the
  first frame for compatibility. Image nodes select the animation frame at the
  render playhead time; timeline image clips select the frame at the clip's
  exact `source_time` (`source_in + (timeline_time - clip.start) * speed`).
  Elapsed time is floor-converted to milliseconds using exact rational time;
  zero-delay frames contribute no time. `loop_count == 0` loops forever;
  finite loops play that many total cycles and then hold the last frame for all
  later times; single-frame/still assets are unchanged. The asset content hash
  used by the render cache includes every animation frame's content hash, the
  delays, and loop count, so changing a later frame or timing invalidates
  cached frames. Animated asset limits: <=4096 frames, <=16,777,216 pixels per
  frame, identical frame dimensions, <=256 MiB total RGBA frames and file
  size. HTML frame export selects the same timed frame. HTML markup URL images
  remain unsupported.
- `glb`, `gltf`: 3D mesh assets.
- `mp4`, `mkv` (Matroska; asset kind `video_mkv`), `webm`, `avi`, `mov` (ProRes or DNx MOV, detected from `stsd`; optional PCM16 timeline audio via `decode_prores_mov_with_audio`/`decode_dnx_mov_with_audio`), `mxf` (VC-3 DNxHD/DNxHR with optional PCM16 audio; asset kind `video_mxf`; timeline video/audio via `decode_mxf_with_audio`), `apv` (raw RFC 9924 APV; asset kind `video_apv`; video-only via `decode_apv`, no audio track), `m2v`/`mpv` (raw MPEG-2 video; asset kind `video_mpeg2`; video-only via `decode_mpeg_video`, no audio track), `m1v` (raw MPEG-1 video; asset kind `video_mpeg1`; video-only via `decode_mpeg_video`, no audio track), `ogv` (Theora), `ivf` (VP8/AV1),
  `h264` (H.264 Annex-B), `hevc`/`h265` (HEVC Annex-B), `ts` (MPEG-TS, asset
  kind `video_mpegts`), `flv` (FLV, asset kind `video_flv`): video assets for `video` nodes and timeline video
  clips (native decode limits apply); `.mp4` assets decode MJPEG, H.264,
  HEVC, and AV1 (`av01`/`av1C`) video tracks through `decode_native_mp4`. CLI input extensions, probing
  (`prores`, `dnx`, `mxf`, `apv`, `mpeg2video`, `mpeg1video`, `ogg-theora`, `ivf-vp8`, `ivf-av1`, `h264`, `hevc`, `mpegts`, `flv`),
  and decoding cover these formats deterministically.
- `wav`, `mp3`, `flac`, `aiff`, `aif`, `aifc`, `caf`, `ac3`, `ec3`, `wv`, `ogg`, `oga`, `opus`, `m4a`: audio assets
  for timeline audio mixing, `timeline audio`, and `audio analyze`. Ogg assets
  may contain Opus, Vorbis, or FLAC; AIFF/AIFC provide PCM audio (8/16/24/32-bit); CAF
  provides lpcm integer/float audio; `.ac3` assets report kind `audio_ac3` and
  decode raw AC-3 (bsid 8..=10, mono through 5.1, 8-48 kHz) decode-only;
  `.ec3` assets report kind `audio_eac3` and decode raw E-AC-3 (bsid 11..=16,
  independent primary substream 0 only, mono through 5.1, 16-48 kHz)
  decode-only; `.wv` assets report kind `audio_wavpack` and decode raw WavPack
  (lossless v5 blocks, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit
  PCM and 32-bit float) decode-only; WAV decode also accepts IEEE float,
  WAVE_FORMAT_EXTENSIBLE, and RF64/ds64; and
  `audio analyze`/`audio effect` accept decoded audio streams from MP4, AVI,
  WebM, Matroska, ProRes MOV, DNx MOV, and MXF containers (`audio analyze`
  reports `format: "mxf"`; APV and MPEG video are video-only and rejected typed `invalid_argument`) (and HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A,
  ALAC-in-MP4/M4A, or Opus-in-MP4/M4A as audio files). `.m4a` assets report kind `audio_m4a` and decode as FLAC,
  ALAC, Opus, or HE-AAC M4A; `.mp4` keeps kind `video_mp4` (audio-only FLAC/ALAC/Opus-in-MP4 also
  decodes as timeline audio via `decode_flac_m4a_extended`/`decode_alac_m4a_extended`/`decode_opus_m4a`). FLV audio tracks
  decode through `decode_flv_audio` for `codec convert`/`codec frames --audio`
  and timeline audio extraction.

Other extensions are rejected by `asset import`/`asset relink`
(`invalid_argument`) and reported by `project validate` as
`unsupported_asset_extension`.

## Codec CLI commands

All codec commands require an active session and keep input/output paths
inside the session folder (`--session-id <ID>`), and outputs are written
atomically, except the global non-mutating `codec capabilities` and
`codec hardware`. `codec probe` is session-scoped and non-mutating.

```pwsh
# global capability and hardware reports (no session, non-mutating)
ninocut codec capabilities --json
ninocut codec hardware --json

# probe magic bytes/container; labels include png, png-sequence, gif, webp, jpeg,
# bmp, dds, ktx2, tga, ico, cur, xbm, xpm, pcx, pict, dpx, cineon, emf, wmf, xwd, sunraster, sgi, tiff, exr, hdr, icns, avif, heif, qoi, jxl, jpeg2000, netpbm, psd, wav, aiff, aifc, caf, ac3, eac3, wavpack, avi, mp4, mp3, flac, aac-adts, ogg, ogg-theora,
# webm, matroska, ivf-vp8, ivf-av1, h264, hevc, mpegts, flv, prores, dnx, mxf, apv, mpeg2video, mpeg1video, unknown
ninocut codec probe .\media.ogv --session-id <ID> --json

# PNG sequence -> native video elementary/container formats (fps rational, default 30;
# quality 1..=100 default 80; ProRes profile default 422hq; DNx/MXF profile default hq)
ninocut codec vp8 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out-av1.webm --fps 30 --quality 80 --session-id <ID> --json
ninocut codec webm .\frames .\out-av1-opus.webm --video-codec av1 --audio .\sound.wav --session-id <ID> --json
ninocut codec mkv .\frames .\out.mkv --video-codec h264 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec hevc .\frames .\out.hevc --fps 30 --quality 80 --session-id <ID> --json
ninocut codec hevc .\frames .\out.mp4 --fps 30 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec hevc .\frames .\out.ts --fps 30 --audio .\sound.wav --audio-codec heaac --audio-bitrate 64 --session-id <ID> --json
ninocut codec h264 .\frames .\out.ts --fps 30 --audio .\sound.wav --audio-codec aac --audio-bitrate 96 --session-id <ID> --json
ninocut codec h264 .\frames .\out.flv --fps 30 --quality 80 --audio .\sound.wav --audio-codec heaac --audio-bitrate 64 --session-id <ID> --json
ninocut render start --session-id <ID> --output out.mp4 --video-codec hevc --backend cpu --json
ninocut codec prores .\frames .\out.mov --fps 30 --profile 422hq --session-id <ID> --json
ninocut codec prores .\frames .\out-audio.mov --fps 30 --profile 422hq --audio .\sound.wav --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx.mov --fps 30 --profile hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx-audio.mov --fps 30 --profile 444 --audio .\sound.wav --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --fps 30 --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --fps 30 --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec apv .\frames .\out-4444.apv --profile 4444-10 --session-id <ID> --json
ninocut codec frames .\out-audio.mov .\decoded --audio .\out.wav --session-id <ID> --json
ninocut codec frames .\out.mxf .\decoded-mxf --audio .\out-mxf.wav --session-id <ID> --json
ninocut codec theora .\frames .\out.ogv --fps 30 --quality 80 --session-id <ID> --json

# HE-AAC v1 (default bitrate 96, range 8..=192) WAV <-> .aac/.m4a/.mp4
ninocut codec heaac .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.m4a --bitrate 96 --session-id <ID> --json
ninocut codec heaac .\sound.m4a .\sound.wav --session-id <ID> --json
ninocut codec h264 .\frames .\out.mp4 --audio .\sound.wav --audio-codec heaac --session-id <ID> --json
ninocut codec h264 .\frames .\out.h264 --fps 30 --quality 80 --session-id <ID> --json

# Ogg Opus, Vorbis, or FLAC encode; Ogg Opus/Vorbis/FLAC decode (default first stream; --stream/--serial select another)
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.opus --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.oga --codec flac --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound-decoded.wav --session-id <ID> --json
ninocut codec ogg .\sound-flac.ogg .\sound-flac.wav --session-id <ID> --json
ninocut codec ogg .\multi.ogg .\stream0.wav --stream 0 --session-id <ID> --json
ninocut codec ogg .\multi.ogg .\serial.wav --serial 1234 --session-id <ID> --json

# MP3 CBR/VBR; decode trims LAME delay/padding for CBR and VBR
ninocut codec mp3 .\sound.wav .\sound.mp3 --mode cbr --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec mp3 .\sound.mp3 .\sound-decoded.wav --session-id <ID> --json

# FLAC: PCM WAV 8/16/24/32-bit, 1-8 channels, 8-192 kHz via extended FLAC APIs
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.flac .\sound.wav --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.m4a --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.mp4 --session-id <ID> --json
ninocut codec flac .\sound-flac.m4a .\sound.wav --session-id <ID> --json

# ALAC: PCM WAV 16/24-bit mono/stereo 8-192 kHz to ALAC-in-MP4/M4A
ninocut codec alac .\sound.wav .\sound-alac.m4a --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.mp4 --session-id <ID> --json
ninocut codec alac .\sound-alac.m4a .\sound.wav --session-id <ID> --json

# WebP still/lossy/animation and still decode
ninocut codec webp .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec webp .\frame.png .\frame-lossy.webp --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\anim.webp --fps 30 --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\once.webp --fps 30 --once --session-id <ID> --json
ninocut codec webp .\frame.webp .\frame.png --session-id <ID> --json

# PNG <-> JPEG still (quality 1..=100 default 85)
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec jpeg .\frame.jpg .\frame.png --session-id <ID> --json

# PNG sequence -> animated GIF (default --fps 30; default infinite loop)
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec gif .\frames .\once.gif --fps 30 --once --session-id <ID> --json

# generic single-file conversion (extension selects target; atomic; strict flag rules)
ninocut codec convert .\frame.png .\frame.jpg --quality 90 --session-id <ID> --json
ninocut codec convert .\frame.gif .\frame.webp --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.oga --codec flac --session-id <ID> --json
ninocut codec convert .\sound-flac.ogg .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.m4a --codec flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec convert .\sound-flac.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.m4a --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\sound-alac.m4a .\roundtrip.wav --session-id <ID> --json
# Opus-in-MP4/M4A: 48 kHz PCM16 1-8 channels (quality 1..=100 default 80)
ninocut codec convert .\sound.wav .\sound-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec convert .\sound-opus.m4a .\roundtrip.wav --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec convert .\sound.mp3 .\sound.flac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json

# decode all frames/containers to numbered PNG frames (--audio only for containers with audio)
ninocut codec frames .\anim.gif .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.webp .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ivf .\frames-out --session-id <ID> --json
ninocut codec frames .\out.h264 .\frames-out --session-id <ID> --json
ninocut codec frames .\out.hevc .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mov .\frames-out --session-id <ID> --json
ninocut codec frames .\out.ogv .\frames-out --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
ninocut codec frames .\clip.mp4 .\frames-out --audio .\audio.wav --session-id <ID> --json
ninocut codec frames .\clip.ts .\frames-out --audio .\audio.wav --session-id <ID> --json
ninocut codec frames .\clip.flv .\frames-out --audio .\audio.wav --session-id <ID> --json
ninocut codec frames .\clip.mxf .\frames-out --audio .\audio.wav --session-id <ID> --json
```

- `codec probe` keeps `format` and adds an additive `info` object from
  `MediaInfo`: `container`, optional `width`/`height`, frame rate/frame count,
  `duration_ms`, `has_video`, `has_audio`, audio `sample_rate`/`channels`/
  `bits_per_sample` (additive `audio_bits_per_sample` for FLAC-in-MP4/M4A and ALAC-in-MP4/M4A; `Opus` tracks report no bits per sample and subtract dOps pre-skip from stored media duration for `audio_sample_frames`/`audio_duration_ms`)/
  `sample_frames`/`duration_ms`, additive `stream_count` for Ogg, additive PNG
  `image_bits_per_channel`/`image_color_type` (IHDR bit depth and color type), additive DDS
  `video_bits_per_pixel`/`video_pixel_format`/`image_compression` (`raw`, `bc1`..`bc5`, `bc6h`, or `bc7`), additive KTX2
  `image_vk_format`/`image_type_size`/`image_mip_levels`/`video_pixel_format`/`image_compression` (`raw`, `bc1`, `bc3`, `bc4`, `bc5`, `bc6h`, `bc7`, `etc2`, or `etc2a`), additive
  `image_channels` (QOI 3|4; JPEG XL color + Black + alpha channels; JPEG 2000 component count; PCX 1 indexed/3 rgb/4 rgba; PICT 1 grayscale-indexed/3 rgb/4 rgba; Sun Raster 1 for 1/8-bit, 3 for 24-bit, 4 for 32-bit; SGI RGB 1/2/3/4; XWD 3 rgb/1 indexed-grayscale; Netpbm source
  component count; PSD header channel count), `image_colorspace` (QOI
  `srgb`|`linear`; JPEG XL `rgb`|`gray`|`xyb`|`unknown`|`cmyk`; JPEG 2000 `rgb`|`gray`|`ycbcr`|`unspecified`; null for other formats),
  `image_color_mode` (PSD `rgb`/`grayscale`/`cmyk`; null for other formats),
  `image_compression` (PSD `raw`/`rle`, PCX `raw`/`rle`, Sun Raster `raw`/`rle`, SGI RGB `raw`/`rle`, XWD `raw`, PICT `raw`/`packbits`; null for other
  formats), and optional
  `video_codec`/`audio_codec` labels (`video_codec`: png/gif/webp/jpeg/bmp/
  dds/ktx2/tga/ico/cur/xbm/xpm/pcx/pict/dpx/cineon/emf/wmf/xwd/sunraster/sgi/tiff/exr/hdr/icns/avif/heif/qoi/jxl/jpeg2000/netpbm/psd/mjpeg/h264/vp9/vp8/av1/hevc/prores/dnxhd/dnxhr/dnx/apv/mpeg2video/mpeg1video/theora; MXF reports container/format `mxf` with `dnxhd`/`dnxhr` and `pcm`, APV reports container/format `apv` with `video_codec: apv`, `frame_rate: null`, `duration_ms: null`, and no audio, and raw MPEG video reports container/format `mpeg2video` or `mpeg1video` with matching `video_codec`, rational `frame_rate`, `frame_count`, `duration_ms`, and no audio;
  DDS adds additive `video_bits_per_pixel`, `video_pixel_format`, and `image_compression`;
  KTX2 adds `video_bits_per_pixel`, `video_pixel_format`, and `image_compression`; `audio_codec`:
  pcm/float/mp3/flac/alac/aac/opus/vorbis/ac3/eac3/wavpack). Fields are absent or null when they cannot be derived;
  AIFF/AIFC labels are `aiff`/`aifc`, CAF is `caf`, raw AC-3 is
  container/format/audio codec `ac3` and raw E-AC-3 is `eac3` (frame-walk
  validated headers, sample rate, channels, sample frames, duration), raw WavPack is
  container/format/audio codec `wavpack` (block-walk validated headers, bits per
  sample, sample rate, channels, sample frames, duration), RF64 reports container `wav`,
  BMP is `bmp`, DDS is `dds`, KTX2 is `ktx2`, TGA/ICO/CUR are `tga`/`ico`/`cur` (CUR type 2 classifies as `cur`; valid type-2 TGA still classifies as `tga`), XBM/XPM are `xbm`/`xpm`, PCX is `pcx` (manufacturer byte `0x0A`, classified after XBM/XPM), PICT is `pict` (validated picture frame + v2/v1 stanza at 512-byte padding, 4-byte `PICT` prefix, or trimmed start; extensions `.pict`/`.pct`), Sun Raster is `sunraster` (magic `0x59a66a95`, extension `.ras`/`.sun`), SGI RGB is `sgi` (magic `0x01DA`, extensions `.sgi`/`.rgb`/`.bw`/`.rgba`), DPX is `dpx` (magic `SDPX`/`XPDS`, extension `.dpx`), Cineon is `cineon` (magic `0x802A5FD7`, extension `.cin`), EMF is `emf` (header/record classification with signature `0x464D4520`, extension `.emf`), WMF is `wmf` (placeable key `0x9AC6CDD7` or standard header type 1/2 version `0x0300`/`0x0100` with 9 words, size >=12 words, MaxRecord >=3), XWD is `xwd` (version 7 header classification, extension `.xwd`), TIFF is `tiff`, OpenEXR is `exr`,
  Radiance HDR/PIC is `hdr`, ICNS is `icns`, AVIF stills report container/format
  `avif`, codec `avif`, dimensions, and `frame_count: 1`, and HEIF/HEIC stills
  report container/format `heif`, codec `heif`, dimensions,
  `image_bits_per_channel: 8`, `video_pixel_format: yuv420p`, and
  `frame_count: 1` (`.heic` and `.heif` extensions are both accepted). QOI
  stills report container/format `qoi`, codec `qoi`, dimensions,
  `image_bits_per_channel: 8`, `image_color_type` `rgb`/`rgba`,
  `image_channels` 3/4, `image_colorspace` `srgb`/`linear`, and
  `frame_count: 1`. JPEG XL stills report container/format `jxl`, codec
  `jxl`, orientation-applied width/height, `image_bits_per_channel` (header
  bits per sample), `image_color_type` (`rgb`/`rgba`/`grayscale`/
  `grayscale_alpha`/`cmyk`/`cmyk_alpha`), `image_channels` (color + Black +
  alpha), `image_colorspace` (`rgb`/`gray`/`xyb`/`unknown`/`cmyk`), and
  `frame_count: 1` for non-animated inputs (omitted when animation metadata is
  present). JPEG 2000 stills report container/format/codec `jpeg2000`,
  width/height, `has_video: true`, `frame_count: 1`, `image_bits_per_channel`
  (SIZ precision, 1..=16), `image_channels` (component count),
  `image_color_type` (`grayscale`/`grayscale_alpha`/`rgb`/`rgba`/`indexed`/
  `yuv`/`yuva`), and `image_colorspace` (`rgb`/`gray`/`ycbcr`/
  `unspecified`). Netpbm stills report container/format `netpbm`, codec
  `netpbm`, dimensions, `image_bits_per_channel: 8`, source
  `image_channels`, `image_color_type` (`blackandwhite`/`grayscale`/`rgb`/
  `blackandwhite_alpha`/`grayscale_alpha`/`rgba`), and `frame_count: 1`.
  PSD stills report container/format `psd`, codec `psd`, dimensions,
  `image_bits_per_channel` 8/16, source `image_channels`,
  `image_color_type` (`rgb`/`rgba`/`grayscale`/`grayscale_alpha`/`cmyk`/
  `cmyk_alpha`), `image_color_mode` (`rgb`/`grayscale`/`cmyk`),
  `image_compression` (`raw`/`rle`), and `frame_count: 1`. CUR stills report
  container/format `cur`, codec `cur`, selected dimensions, and
  `frame_count: 1` (hotspot x/y is validated but not exposed in probe). XBM
  stills report container/format `xbm`, codec `xbm`, dimensions,
  `image_bits_per_channel: 1`, `image_color_type: blackandwhite_alpha`,
  `image_channels: 1`, and `frame_count: 1`. XPM stills report
  container/format `xpm`, codec `xpm`, dimensions,
  `image_bits_per_channel: 8`, `image_color_type: rgba`, `image_channels: 4`,
  and `frame_count: 1`. PCX stills report container/format `pcx`, codec
  `pcx`, dimensions, `frame_count: 1`, `image_bits_per_channel` 1/2/4/8,
  `image_channels` (1/3/4), `image_color_type` (`indexed`/`rgb`/`rgba`), and
  `image_compression` (`raw`/`rle`). Sun Raster stills report container/format
  `sunraster`, codec `sunraster`, dimensions, `frame_count: 1`,
  `image_bits_per_channel` 1/8, `image_channels` 1/3/4, `image_color_type`
  (`blackandwhite`/`grayscale`/`indexed`/`rgb`/`rgba`), `image_compression`
  (`raw`/`rle`), and `video_bits_per_pixel` 1/8/24/32. SGI RGB stills report
  container/format `sgi`, codec `sgi`, dimensions, `frame_count: 1`,
  `image_bits_per_channel` 8, `image_channels` 1/2/3/4, `image_color_type`
  (`grayscale`/`grayscale_alpha`/`rgb`/`rgba`), `image_compression`
  (`raw`/`rle`), and `video_bits_per_pixel` 8/16/24/32. XWD stills report
  container/format `xwd`, codec `xwd`, dimensions, `frame_count: 1`,
  `image_bits_per_channel` (max mask width or index bits, 1/8/16), `image_channels`
  (3 rgb or 1 indexed/grayscale), `image_color_type`
  (`rgb`/`indexed`/`grayscale`/`blackandwhite`), `image_compression: raw`, and
  `video_bits_per_pixel`. PICT stills report container/format `pict`, codec `pict`,
  dimensions, `frame_count: 1`, and the first raster's `image_bits_per_channel`,
  `image_channels` (1 grayscale/indexed, 3 rgb, 4 rgba), `image_color_type`
  (`rgb`/`rgba`/`indexed`/`grayscale`), and `image_compression`
  (`raw`/`packbits`). DPX stills report container/format `dpx`, codec `dpx`,
  dimensions, `frame_count: 1`, `image_bits_per_channel` 8/10/16,
  `image_channels` 1/3/4, `image_color_type` (`grayscale`/`rgb`/`rgba`),
  `image_compression: raw`, and `video_bits_per_pixel` bit_size*channels. Cineon stills report container/format `cineon`, codec `cineon`, dimensions, `frame_count: 1`, `image_bits_per_channel: 10`, `image_channels: 3`, `image_color_type: rgb`, `image_compression: raw`, and `video_bits_per_pixel: 30`. EMF stills report container/format `emf`, codec `emf`, dimensions, `frame_count: 1`, `image_bits_per_channel: 8`, `image_channels: 4`, `image_color_type: rgba`, `image_compression: metafile`, and `video_bits_per_pixel: 32`; WMF stills report the same with `wmf` only when `probe_media` validates the header, records, raster plans, packed DIB payloads, readable source pixels and work budget (probe errors match decode's typed errors; CLI `codec probe` falls back to `format: "wmf"`, `info: null` on probe failure).
- `avif`: still AVIF is handled through `codec convert` (source/target `.avif`),
  `codec frames` (one PNG frame; `--audio` rejected), `codec probe`, and engine
  `avif` image assets. `codec convert --quality 1..=100` selects AV1 quality
  (default 80); animated `avis`, HEIF, 10/12-bit, HDR, non-4:2:0, and derived
  items fail typed `not_implemented`; AVIF is not a render output extension.
- `heif`: HEIF/HEIC stills are handled through `codec convert` (source
  `.heic`/`.heif`, target `.heic`/`.heif`), `codec frames` (one PNG frame;
  `--audio` rejected), `codec probe` (format `heif`), and engine
  `.heic`/`.heif` image assets (`image_heic`/`image_heif`). `codec convert
  --quality 1..=100` selects HEVC quality (default 80). Non-opaque alpha,
  alpha auxiliary items, sequences (`moov`/`avis`), grid/overlay/derived items,
  10-bit/HDR/multilayer, non-4:2:0, ICC, and other unsupported features fail
  typed `not_implemented` (`unsupported`); malformed/truncated input fails
  typed `invalid_argument` (`decode`); HEIF/HEIC is not a render output
  extension.
- `cur`: CUR stills are handled through `codec convert` (source/target
  `.cur`, optional `--hotspot x,y` default 0,0 validated inside the image and
  reported as `hotspot` in the JSON payload), `codec frames` (one PNG frame;
  `--audio` rejected), `codec probe` (format/container/codec `cur`), and
  engine `.cur` image assets (`image_cur`). Hotspots in decoded CUR entries
  are validated inside each entry image and ignored for entry selection and
  rendering. Malformed/truncated input and out-of-range hotspots fail typed
  `invalid_argument` (`decode`/`invalid_frame`); unknown container types,
  unsupported DIBs, and limits fail typed `not_implemented` (`unsupported`);
  CUR is not a render output extension.
- `xbm`: XBM stills are handled through `codec convert` (source/target
  `.xbm`), `codec frames` (one PNG frame; `--audio` rejected), `codec probe`
  (format `xbm`), and engine `.xbm` image assets (`image_xbm`). Decode maps
  bit 1 to opaque black and bit 0 to transparent (padding bits ignored);
  encode writes bit 1 for alpha >= 128 and bit 0 otherwise, discarding RGB.
  Malformed/truncated/non-ASCII/trailing input fails typed
  `invalid_argument` (`decode`); limits fail typed `not_implemented`
  (`unsupported`); XBM is not a render output extension.
- `xpm`: XPM stills are handled through `codec convert` (source/target
  `.xpm`), `codec frames` (one PNG frame; `--audio` rejected), `codec probe`
  (format `xpm`), and engine `.xpm` image assets (`image_xpm`). Decode
  supports the documented XPM3 palette subset (`#RGB`/`#RRGGBB`/
  `#RRGGBBAA`/`None`/`background`, 1..=4 char symbols, keys
  c/m/s/g/g4) with `XPMEXT`, other named colors, and other hex lengths
  rejected typed `not_implemented` (`unsupported`); malformed/truncated/
  trailing/duplicate/undefined-symbol input fails typed `invalid_argument`
  (`decode`). Encode writes deterministic lossless `#rrggbb`/`#rrggbbaa`
  XPM3 with at most 65,536 colors (oversize palettes typed `unsupported`) and
  is not a render output extension.
- `pcx`: PCX stills are handled through `codec convert` (source/target
  `.pcx`; source detection by `0x0A` manufacturer byte or extension; target
  writes deterministic PCX v5 24-bit RGB RLE and drops alpha), `codec frames`
  (one PNG frame; `--audio` rejected), `codec probe` (format `pcx`), and
  engine `.pcx` image assets (`image_pcx`). Decode supports the documented
  versions 0/2/3/4/5, raw and strict per-plane-row RLE, 16-color indexed
  (1-bit 1..=4 planes, 2-bit 1..=2 planes, 4-bit 1 plane), 256-color indexed
  8-bit 1-plane VGA palette, 8-bit 3-plane RGB, and 8-bit 4-plane straight
  RGBA; malformed/truncated/RLE-overrun/palette/trailing input fails typed
  `invalid_argument` (`decode`), while bpp>8, planes>4, unsupported layouts
  (8-bit 2 planes or low-bitplane >4 index bits), and limits fail typed
  `not_implemented` (`unsupported`); PCX is not a render output extension.
- `sunraster`: Sun Raster stills are handled through `codec convert`
  (source/target `.ras`/`.sun`; source detection by the big-endian
  `0x59a66a95` magic or extension; target writes deterministic RT_STANDARD
  type 1 24-bit BGR raw and drops alpha), `codec frames` (one PNG frame;
  `--audio` rejected), `codec probe` (format `sunraster`), and engine
  `.ras`/`.sun` image assets (`image_sunraster`). Decode supports types 0/1/2/3,
  depths 1/8/24/32, equal-RGB colormaps for depth 1/8, grayscale/black-and-white
  defaults, 16-bit padded rows, and strict continuous byte-run RLE; malformed,
  truncated, overrunning, length-mismatched, or trailing input fails typed
  `invalid_argument` (`decode`), while TIFF/IFF/experimental/unknown types, raw
  colormaps, truecolor colormaps, other depths, and limits fail typed
  `not_implemented` (`unsupported`); Sun Raster is not a render output
  extension.
- `sgi`: SGI RGB stills are handled through `codec convert` (source
  `.sgi`/`.rgb`/`.bw`/`.rgba`; source detection by big-endian magic
  `0x01DA`; targets `.sgi`/`.rgb` write deterministic verbatim storage 0
  bpc=1 dimension 3 zsize=3 8-bit RGB planar bottom-to-top and drop alpha;
  `.bw`/`.rgba` output targets are rejected), `codec frames` (one PNG frame;
  `--audio` rejected), `codec probe` (format `sgi`), and engine
  `.sgi`/`.rgb`/`.bw`/`.rgba` image assets (`image_sgi`). Decode supports
  verbatim and strict per-row RLE, dimension 1/2/3, 1..=4 channels
  (grayscale/grayscale+straight alpha/RGB/straight RGBA), bottom-to-top
  no-padding planar rows, and shared/non-monotonic RLE tables per spec;
  malformed/truncated/trailing/overflow/table/packet/invalid-dimension input
  fails typed `invalid_argument` (`decode`), while bpc=2 16-bit, zsize>4,
  colormap IDs 1..=3, and limits fail typed `not_implemented`
  (`unsupported`); SGI RGB is not a render output extension.
- `xwd`: X Window Dump stills are handled through `codec convert` (source/target `.xwd`; source detection by version 7 header classification or extension; target writes a deterministic big-endian header with `byte_order` 0 (LSBFirst pixel words), ZPixmap TrueColor 32 bpp depth 24 with standard masks, `bytes_per_line` width*4, window name `NinoCut\0`, and drops alpha opaque), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `xwd`), and engine `.xwd` image assets (`image_xwd`). Decode supports ZPixmap 1/8/16/24/32-bit TrueColor masks, optional ignored TrueColor color tables, 1/8-bit indexed color tables, grayscale ramps/tables, XYBitmap 1-bit with Xlib `xoffset`/`bitmap_unit`/`bitmap_bit_order`/`byte_order` unit normalization, and MSB-first XYPixmap 1-bit planes depth 1..=32; malformed/truncated/trailing/overrun/mask/palette/stride/unit/order input fails typed `invalid_argument` (`decode`), while DirectColor, unsupported formats/bpp/visuals, >8-bit gray color tables, oversized color tables, and limits fail typed `not_implemented` (`unsupported`); XWD is not a render output extension.
- `pict`: Apple QuickDraw PICT stills are handled through `codec convert` (source `.pict`/`.pct`; source detection by validated padded, `PICT`-prefixed, or trimmed picture header/stanza; target writes deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB and drops alpha), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `pict`), and engine `.pict`/`.pct` image assets (`image_pict`). Decode supports v1/v2 headers and stanzas, NOP/Clip/Version/HeaderOp/Short+LongComment/EndOfPicture, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, indexed 1/2/4/8-bit PixMaps, DirectBits 16/24/32-bit packTypes 0/1/2/3/4, regions, cropping/scaling, and straight-alpha 32-bit data on a white opaque canvas; malformed/truncated/overrunning/trailing/region/table/RLE input fails typed `invalid_argument` (`decode`), while unsupported opcodes (QuickTime/JPEG, text/font, vectors, patterns), unsupported pixel layouts, and limits fail typed `not_implemented` (`unsupported`); PICT is not a render output extension.
- `dpx`: DPX stills are handled through `codec convert` (source/target `.dpx`; source detection by `SDPX`/`XPDS` magic or extension; target writes deterministic big-endian `SDPX` V2.0 10-bit RGB filled Method A raw at offset 2048, dropping alpha opaque), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `dpx`), and engine `.dpx` image assets (`image_dpx`). Decode supports single-element Luma/RGB/RGBA/ABGR descriptors, 8/16-bit raw rows, and 10-bit packed/filled Method A/B rows; malformed/truncated/trailing/offset/header input fails typed `invalid_argument` (`decode`), while multi-element, non-zero orientation, RLE/other encoding, unsupported descriptors/bit sizes/packings, encrypted files, and limits fail typed `not_implemented` (`unsupported`); DPX is not a render output extension.
- `cineon`: Cineon stills are handled through `codec convert` (source/target `.cin`; source detection by `0x802A5FD7` magic or extension; target writes deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 with generic 1024/industry 1024/user 0, zeroed metadata, and drops alpha opaque), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `cineon`), and engine `.cin` image assets (`image_cineon`). Decode supports strict 1024-byte headers, 10-bit RGB 32-bit left-justified words with validated eol/eoi padding, round-to-nearest scaling to opaque RGBA8 and no log conversion; malformed/truncated/trailing input fails typed `invalid_argument` (`decode`), while other bit sizes/channels/packing/interleave/sign/sense and limits fail typed `not_implemented` (`unsupported`); Cineon is not a render output extension.
- `emf`: EMF stills are handled through `codec convert` (source/target `.emf`; source detection by signature `0x464D4520` header/record classification or extension; target writes deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA and drops alpha opaque), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `emf`, metadata above), and engine `.emf` image assets (`image_emf`). Decode supports strict little-endian EMR headers/records/EOF and the raster subset (`BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND`, with signed `SETDIBITSTODEVICE` rectangles, unsigned scan fields, lower-left source mapping, effective-band clipping, full/band-only `BitsSrc` and validated no-draw no-ops) composited onto opaque white RGBA8; malformed/truncated/mismatched/trailing input fails typed `invalid_argument` (`decode`), while other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster streams and limits (including the `MAX_EMF_COMPOSITE_PIXELS` cumulative destination-pixel work budget) fail typed `not_implemented` (`unsupported`); EMF is not a render output extension.
- `wmf`: WMF stills are handled through `codec convert` (source/target `.wmf`; source detection by `0x9AC6CDD7` placeable key / standard-header heuristic or extension; target writes deterministic 22-byte placeable + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` with 40-byte BITMAPINFOHEADER bottom-up 32-bit BGRA and drops alpha opaque), `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format `wmf`, metadata above only when `probe_media` validates the header, records, raster plans, packed DIB payloads, readable source pixels and work budget; failed probes fall back to format `wmf` without `info`), and engine `.wmf` image assets (`image_wmf`). Decode supports strict placeable/standard headers, word-sized records, `META_EOF`, and the raster subset (`DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB`) composited onto opaque white RGBA8 (with signed `SETDIBTODEV` source/destination and width/height, unsigned `StartScan`/`ScanCount`, lower-left source mapping, effective-band clipping, full/band-only packed DIB bits and validated no-draw no-ops); malformed/truncated/mismatched/trailing input fails typed `invalid_argument` (`decode`), while without-bitmap blits, other functions/ROPs/usage/compressed DIBs/no-raster streams, version `0x0100`, and limits (including the `MAX_WMF_COMPOSITE_PIXELS` cumulative destination-pixel work budget) fail typed `not_implemented` (`unsupported`); WMF is not a render output extension.
- `qoi`: QOI stills are handled through `codec convert` (source/target
  `.qoi`), `codec frames` (one PNG frame; `--audio` rejected), `codec probe`
  (format `qoi`), and engine `.qoi` image assets (`image_qoi`). Encoding is
  deterministic standard colorspace-0 QOI, lossless for RGBA8 (channels 3 for
  opaque, channels 4 preserving straight alpha); malformed/truncated/trailing/
  end-marker input fails typed `invalid_argument` (`decode`) and limits fail
  typed `not_implemented` (`unsupported`); QOI is not a render output extension.
- `jpeg2000`: JPEG 2000 stills are handled through `codec convert` (source
  `.jp2`/`.j2k`/`.j2c`/`.jph` or signature-detected JP2/J2K/JPH; targets
  `.jp2` writing deterministic lossless JP2, `.j2k`/`.j2c` writing a bare
  Annex A codestream, and `.jph` rejected typed `invalid_argument` because
  JPEG 2000 v1 never encodes HTJ2K), `codec frames` (one PNG frame;
  `--audio` rejected), `codec probe` (format `jpeg2000`, metadata above), and
  engine `.jp2`/`.j2k`/`.j2c`/`.jph` image assets (`image_jpeg2000`).
  Decode normalizes frame 0 to straight-alpha RGBA8 (gray/RGB opaque,
  RGBA/opacity straight with premultiplied alpha un-premultiplied, palette
  expanded, YCbCr via signalled H.273/sYCC, 1-16-bit rounding) and supports
  lossless 5-3 and lossy 9-7 streams; malformed/truncated/trailing/bad-box/
  `ihdr`-`SIZ`-mismatch input fails typed `invalid_argument` (`decode`),
  while signed/mixed-precision/>16-bit/unsupported layouts/coding tools and
  limits (16,384 side, 64 Mi pixels, 256 MiB input/output, 512 MiB working
  set) fail typed `not_implemented` (`unsupported`); `.jph` is decode-only and
  JPEG 2000 is not a render output extension.
- `jxl`: JPEG XL stills are handled through `codec convert` (source `.jxl`
- `jxl`: JPEG XL stills are handled through `codec convert` (source `.jxl`
  or signature-detected raw codestream/box container only; `.jxl` output is
  rejected typed `invalid_argument` because JPEG XL v1 is decode-only),
  `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format
  `jxl`), and engine `.jxl` image assets (`image_jxl`). Decode renders keyframe
  0 to straight-alpha RGBA8 with orientation applied, sRGB color request,
  grayscale expansion, and associated-alpha un-premultiplication; malformed/
  truncated/bad-box/missing-frame input fails typed `invalid_argument`
  (`decode`), while CMYK, unsupported colour/CMS/ICC conversions, and limits
  fail typed `not_implemented` (`unsupported`); JPEG XL is not a render output
  extension and has no encoder.
- `netpbm`: Netpbm stills are handled through `codec convert` (source
  `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` or magic-detected P1-P7, targets
  `.ppm`/`.pnm` writing deterministic binary PPM P6 RGB8 with alpha dropped),
  `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format
  `netpbm`), and engine `.pnm`/`.ppm`/`.pgm`/`.pbm`/`.pam` image assets
  (`image_netpbm`). MAXVAL >255/16-bit, unknown PAM tuple types, and limits fail
  typed `not_implemented` (`unsupported`); malformed/truncated/trailing input
  fails typed `invalid_argument` (`decode`); Netpbm is not a render output
  extension.
- `psd`: PSD stills are handled through `codec convert` (source/target
  `.psd`), `codec frames` (one PNG frame; `--audio` rejected), `codec probe`
  (format `psd`), and engine `.psd` image assets (`image_psd`). Decode reads
  only the flattened composite of PSD v1 files (RGB/Grayscale/CMYK, 8/16-bit,
  Raw/RLE; layers/resources/color mode data skipped and never edited),
  preserves/derives straight alpha per the channel convention, takes the high
  byte for 16-bit samples, and applies naive CMYK-to-RGB; encode writes
  deterministic minimal PSD v1 RGB8/RGBA8 with Raw compression and roundtrips
  RGBA8 losslessly. PSB version 2, bitmap/indexed/duotone/Lab/multichannel,
  ZIP compression, and limits fail typed `not_implemented` (`unsupported`);
  malformed/truncated/RLE-overflow/trailing input fails typed
  `invalid_argument` (`decode`); PSD is not a render output extension (no PSD
  editing or layer writing).
- `dds`: DDS is handled through `codec convert` (source/target `.dds`),
  `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format
  `dds`, additive `video_bits_per_pixel`/`video_pixel_format`/
  `image_compression`), and engine `dds` image assets (`image_dds`). Decode
  supports the bounded legacy-uncompressed/DXT1/DXT3/DXT5/ATI1/BC4U/ATI2/BC5U/
  DX10 subset (including DX10 BC4_UNORM 80, BC6H_UF16 95, BC6H_SF16 96,
  BC7_UNORM 98, BC7_UNORM_SRGB 99) with top-level mip only, strict
  block bounds, and odd-dimension crop; signed BC4S/BC4_SNORM/BC5_SNORM,
  cubemaps, volume/array textures, DX10 1D/3D/premultiplied, DXT2/DXT4,
  and unsupported formats fail typed `unsupported`. Encode is deterministic
  uncompressed A8R8G8B8 preserving straight alpha; DDS is not a render output
  extension.
- `ktx2`: KTX2 is handled through `codec convert` (source/target `.ktx2`),
  `codec frames` (one PNG frame; `--audio` rejected), `codec probe` (format
  `ktx2`, additive `image_vk_format`/`image_type_size`/`image_mip_levels`/
  `video_bits_per_pixel`/`video_pixel_format`/`image_compression`), and engine
  `ktx2` image assets (`image_ktx2`). Decode supports bounded 2D single-face
  uncompressed 8-bit R8/R8G8/RGB/BGR/RGBA/BGRA UNORM/SRGB and block-compressed
  BC1_RGB/BC1_RGBA/BC3/BC4/BC5/BC6H/BC7/ETC2 UNORM/SRGB (147/148/151/152;
  ETC2_R8G8B8 decodes ETC1 individual/differential plus ETC2 T/H/planar to
  opaque RGBA8, ETC2_R8G8B8A8 decodes EAC alpha plus ETC2 color to straight
  RGBA8; BC6H `RED` sample requires FLOAT qualifier 0x80 with range
  0..=0x3F800000 for UFLOAT or FLOAT|SIGNED 0xC0 with range
  0xBF800000..=0x3F800000 for SFLOAT; partial-block crop) with level 0 only;
  BasisLZ/Zstandard/ZLIB/other supercompression, VK_FORMAT_UNDEFINED, other
  vkFormat values (BC2/BC4_SNORM/BC5_SNORM/ETC2_R8G8B8A1 punchthrough 149/150/
  EAC_R11 153/154/EAC_R11G11 155/156/ASTC), premultiplied alpha,
  1D/3D/array/cubemaps, and limits fail typed `unsupported`. Encode is deterministic uncompressed VK_FORMAT_R8G8B8A8_UNORM
  (37) preserving straight alpha; KTX2 is not a render output extension.
- `codec vp8`, `codec av1`, `codec hevc`, `codec prores`, `codec theora`:
  encode a PNG sequence directory to `.ivf` (VP8; AV1 also writes `.ivf`),
  `.webm` (AV1 silent `.webm`), `.hevc` (HEVC Annex-B),
  `.mp4` (`codec av1` AV1-in-MP4 or `codec hevc` HEVC-in-MP4, both with
  optional `--audio FILE --audio-codec aac|heaac|pcm --audio-bitrate KBPS`;
  `codec av1` silent `.mp4` is also supported), `.ts` (MPEG-TS with
  optional `--audio FILE --audio-codec aac|heaac --audio-bitrate KBPS`),
  `.flv` (FLV with optional `--audio FILE --audio-codec aac|heaac --audio-bitrate KBPS`;
  deterministic onMetaData metadata), `.mov` (ProRes, optional PCM16 audio via
  `--audio WAV --audio-codec pcm`; `--audio-bitrate` rejected), or `.ogv` (Ogg Theora). `codec h264` writes `.mp4`, raw
  `.h264` (silent), `.ts` (MPEG-TS with optional AAC-LC/HE-AAC v1 ADTS
  audio; `--audio-codec pcm` is rejected for `.ts`), or `.flv`
  (H.264 FLV with optional AAC-LC/HE-AAC v1 audio; `pcm` rejected for `.flv`). `--fps RATE` defaults
  to 30; `--quality 1..=100` defaults to 80 for VP8/AV1/HEVC/Theora; ProRes
  takes `--profile proxy|lt|standard|422|422hq|4444|4444xq` (default
  `422hq`; 4444 profiles preserve alpha). PCM audio flags are accepted for
  MP4 and ProRes/DNx MOV outputs; `.hevc`/`.h264` raw and silent formats reject
  them typed. `codec prores --audio WAV` and `codec dnx --audio WAV` mux PCM16
  audio; `--audio-codec` must be `pcm`/`auto`, and `--audio-bitrate` is
  rejected typed. `codec mxf` writes OP1a (default) or OP-Atom (`--op-atom`)
  MXF with the same profiles and PCM16 audio rules (`--op-atom` rejects audio
  flags typed; `--audio-codec` must be `pcm`/`auto`; `--audio-bitrate`
  rejected). `codec apv` is the raw video-only exception: it accepts no
  `--fps` and no audio flags (all rejected typed `invalid_argument`) and
  writes `.apv` with profile and optional fixed QP. Raw MPEG-2/MPEG-1 video
  has no encode command at all: `codec probe`, `codec frames`, and
  `codec convert` recognize .m2v/.mpv/.m1v elementary streams by start-code
  content, `codec frames` writes deterministic PNGs (no audio), and
  `codec convert`/`audio analyze`/`codec frames --audio` reject them typed
  `invalid_argument` as video-only. Payloads report
  input/output paths, frame/dimension/fps metadata, quality/profile where used,
  codec/container labels, audio metadata where used, and output bytes.
- `codec dnx <png-dir> <output.mov> [--fps RATE default 30] [--profile lb|sq|hq|hqx|444 default hq] [--audio WAV] [--audio-codec pcm] [--audio-bitrate KBPS]`:
  encodes a QuickTime DNx MOV with one `AVdn` video track (4:2:2 profiles
  require even width; `444` accepts any width; alpha is dropped opaque) and,
  when `--audio` is supplied, one PCM16 little-endian `soun` track (`sowt` v0
  up to 65535 Hz or `lpcm` v2 up to 192000 Hz; 1-8 channels 8000..=192000 Hz;
  no edit lists). `--audio-codec` accepts only pcm/auto and `--audio-bitrate`
  is rejected typed; output extension must be `.mov`. Payload reports
  `profile`, frame dimensions/count/fps, container/codec labels, and audio
  metadata when present.
- `codec mxf <png-dir> <output.mxf> [--fps RATE default 30] [--profile lb|sq|hq|hqx|444 default hq] [--audio WAV] [--audio-codec pcm] [--audio-bitrate KBPS] [--op1a|--op-atom]`:
  encodes SMPTE ST 377-1 MXF (output extension must be `.mxf`) with one
  VC-3 DNxHD/DNxHR picture track (4:2:2 profiles require even width; `444`
  accepts any width; alpha is dropped opaque). OP1a (default/`--op1a`) is
  frame-wrapped and adds one Broadcast Wave PCM16 audio track with `--audio`
  (1-8 channels 8000..=192000 Hz, <=64,000,000 sample frames/<=256 MiB PCM,
  padded/truncated to picture duration); `--op-atom` writes single-essence
  clip-wrapped VC-3 picture only and rejects `--audio`/`--audio-codec`/
  `--audio-bitrate` typed `invalid_argument`. `--op1a` and `--op-atom` are
  mutually exclusive. `--audio-codec` accepts only pcm/auto and
  `--audio-bitrate` is rejected typed. Output is deterministic (content-derived
  package IDs/timecode/metadata, zeroed modification timestamp). Payload adds
  `pattern` (`op1a`|`op-atom`) alongside `profile`, frame
  dimensions/count/fps, container/codec labels (`codec: "mxf"`), and audio
  metadata when present.
- `codec apv <png-dir> <output.apv> [--profile 422-10|422-12|444-10|444-12|4444-10|4444-12|400-10 default 422-10] [--qp 0..=63|0..=75]`:
  encodes the PNG sequence as a raw RFC 9924 `.apv` bitstream (output
  extension must be `.apv`) using `filmcraft-apv` `encode_raw_au`,
  deterministic single-threaded, as 32-bit big-endian `au_size`-prefixed
  Access Units. Profiles are `422-10`/`422-12` (4:2:2; even width required,
  odd width rejected typed `not_implemented`), `444-10`/`444-12` (4:4:4),
  `4444-10`/`4444-12` (4:4:4:4 with straight alpha), and `400-10`
  (monochrome); aliases ignore case/spaces/punctuation and accept
  `APV <name>`, `p<name>`, and numeric `profile_idc` (33/44/55/66/77/88/99).
  `--qp` selects a fixed quantizer and must be 0..=63 for 10-bit or 0..=75
  for 12-bit profiles (otherwise typed `invalid_argument`); omitted QP uses
  deterministic encoder selection. `--fps` is rejected typed
  `invalid_argument` (raw APV carries no frame rate metadata), and `--audio`,
  `--audio-codec`, `--audio-bitrate` are rejected typed `invalid_argument`
  (raw APV is video-only). Payload reports `input`, `output`, `frames`,
  `width`, `height`, `codec: "apv"`, `profile` (short name), `bytes`, and
  `qp` when supplied. Because raw APV carries no frame rate metadata, scene
  and timeline video sampling falls back to the render frame rate.
- `codec heaac <input> <output> [--bitrate KBPS default 96, 8..=192]`: WAV ->
  HE-AAC v1 ADTS `.aac` or M4A `.m4a`, or `.aac`/`.m4a`/`.mp4` -> WAV
  decode; payload reports `profile: "heaac_v1"` (`container: "m4a"` for
  M4A), codec/profile, sample rate/channels/frames, bitrate when encoding, and
  bytes. `codec h264 --audio heaac --audio-bitrate` and render `.mp4`
  `--audio-codec heaac` mux H.264+HE-AAC; `--audio-bitrate` accepts 8..=192
  for HE-AAC and 16..=192 for AAC-LC.
- `codec ogg <input> <output> [--quality 1..=100 default 80] [--codec opus|vorbis|flac default opus] [--stream INDEX] [--serial U32]`:
  WAV -> Ogg Opus (`.ogg`/`.opus`), Ogg Vorbis (`--codec vorbis`, `.ogg`),
  or Ogg FLAC (`--codec flac`, `.ogg`/`.oga`, WAV PCM preserved 8/16/24/32-bit,
  1-8 channels, 8-192 kHz), or Ogg Opus/Vorbis/FLAC -> WAV. Opus encode
  requires 48 kHz input; Vorbis encode supports mono/stereo 8-192 kHz;
  `--quality` is ignored for lossless FLAC (range still validated). Decode
  auto-detects Opus/Vorbis/FLAC, supports multi-stream files, selects the
  first logical stream in BOS order by default or a stream by 0-based
  `--stream INDEX` / `--serial U32` (mutually exclusive, WAV-decode only;
  encode paths and out-of-range selections fail typed
  `invalid_argument`/`not_found`), preserves PCM bit depth in decoded WAV for
  FLAC, and reports `codec: "flac"`, `bits_per_sample`, `serial`,
  `stream_index`, and `stream_count`. Unknown Ogg codecs fail typed
  `unsupported`.
- `codec mp3 <input> <output> [--mode cbr|vbr default cbr] [--bitrate KBPS 32..=320 default 192 (CBR)] [--quality 0..=9 default 4 (VBR, 0 best / 9 smallest)]`:
  WAV -> MP3 or MP3 -> WAV. Explicit `--bitrate` with `--mode vbr` and
  explicit `--quality` with `--mode cbr` are incompatible and fail typed
  `invalid_argument`; out-of-range values also fail typed. Decode applies
  gapless trimming for CBR and VBR LAME tags.
- `codec flac <input.wav> <output.flac|output.m4a|output.mp4>` /
  `.flac|.m4a|.mp4 -> .wav`: supports PCM WAV 8/16/24/32-bit, 1-8 channels,
  sample rates 8-192 kHz via the extended FLAC APIs, preserving bit depth,
  channel count, and sample rate; `.m4a`/`.mp4` write FLAC-in-MP4/M4A
  (`encode_flac_m4a_extended`/`encode_flac_mp4_extended`), and decoding
  `.m4a`/`.mp4` routes the first `fLaC` track through
  `decode_flac_m4a_extended` before writing extended PCM WAV. The legacy PCM16
  path remains for mono/stereo 16-bit 8-96 kHz `.flac` inputs. WAV input
  decoding also accepts IEEE float32/64 (converted to 32-bit PCM),
  WAVE_FORMAT_EXTENSIBLE, and RF64/ds64.
- `codec alac <input.wav> <output.m4a|output.mp4>` /
  `.m4a|.mp4 -> .wav`: encodes PCM WAV 16/24-bit mono/stereo 8-192 kHz to
  ALAC-in-MP4/M4A via `encode_alac_m4a_extended`/`encode_alac_mp4_extended`
  and decodes ALAC-in-MP4/M4A through `decode_alac_m4a_extended`, preserving
  PCM bit depth, channel count, and sample rate in extended PCM WAV. WAV
  input decoding also accepts IEEE float32/64 (converted to 32-bit PCM),
  WAVE_FORMAT_EXTENSIBLE, and RF64/ds64; ALAC rejects other profiles/PCM bit
  depths (`unsupported` -> `not_implemented`), malformed input (`decode` ->
  `invalid_argument`), and invalid input/output extension pairs
  (`invalid_argument`).
- `codec webp <input> <output> [--fps RATE default 30] [--quality 1..=100 default 80] [--lossy] [--once]`:
  single PNG -> lossless WebP by default or lossy with `--lossy`; PNG sequence
  directory -> animated WebP with `--fps`, optional `--lossy`, and default
  infinite loop (or `--once` play-once); `.webp -> .png` decodes the first
  still/first frame. `codec frames` decodes all animated frames to a PNG
  sequence. `--quality` controls lossy output (default 80); lossless output is
  exact.
- `codec convert <input> <output> [--quality 1..=100] [--bitrate KBPS] [--codec opus|vorbis|flac|alac] [--bit-depth 8|16] [--hotspot x,y]`:
  single-file conversion with target selected by extension. Image inputs are
  PNG/JPEG/WebP/GIF (first frame)/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/PICT (.pict/.pct)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/Radiance HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL (.jxl decode-only; not a target)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph` decode; `.jph` is not a target)/Netpbm (P1-P7 magic)/PSD (composite) and targets are
  PNG/JPEG/WebP/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`, deterministic lossless JP2 or raw J2K; `.jph` target rejected decode-only; probe `jpeg2000`)/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode v1/v2 Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8 indexed, 16/24/32 direct packTypes 0/1/2/3/4, regions, clipping/crop/scaling; malformed decode, unsupported opcodes/layouts typed and limits unsupported; probe pict)/Sun Raster (.ras/.sun)/SGI RGB (targets `.sgi`/`.rgb` only, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha; decode accepts 1..=4 channels and RLE)/XWD (`.xwd`, deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 dropping alpha; decode ZPixmap 1/8/16/24/32, XYBitmap, XYPixmap, masks/indexed/grayscale and ignored TrueColor tables; unsupported variants typed)/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode 512-padded/`PICT`-prefixed/trimmed v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct packTypes 0/1/2/3/4, regions, clipping/crop/scaling; strict malformed decode, unsupported opcodes/layouts/limits typed)/DPX (`.dpx`, deterministic big-endian `SDPX` V2.0 10-bit RGB filled Method A raw at offset 2048 dropping alpha; decode Luma/RGB/RGBA/ABGR 8/10/16-bit packed/filled, typed unsupported for multi-element/RLE/YCbCr/unsupported descriptors/packing/limits)/Cineon (`.cin`, deterministic big-endian V4.5 10-bit RGB packing 5 raw at offset 2048 dropping alpha; decode strict 1024-byte headers, 3-channel 10-bit RGB words with validated padding, typed unsupported for other bit sizes/channels/packing/interleave/sign/sense/limits)/EMF (`.emf`, deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` dropping alpha; decode strict header/records/EOF and raster subset onto opaque white, typed unsupported for other records/ROPs/usage/blends/transforms/compressed DIBs/no-raster/limits)/WMF (`.wmf`, deterministic placeable + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` dropping alpha; decode strict headers/records/`META_EOF` and raster subset onto opaque white, typed unsupported for without-bitmap blits/other functions/ROPs/usage/compressed DIBs/no-raster/version 0x0100/limits)/TIFF (`.tif`/`.tiff`)/OpenEXR (`.exr`, linearized from the
  RGBA8 conversion)/Radiance HDR (`.hdr`/`.pic`, linearized from RGBA8)/ICNS
  (`.icns`, square sides 16/32/64/128/256/512/1024)/AVIF (`.avif`, quality 1..=100
  default 80)/HEIF/HEIC (`.heic`/`.heif`, quality 1..=100 default 80, opaque
  frames only)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`, deterministic lossless JP2 or raw J2K via `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT/3 levels/1 layer/LRCP, alpha preserved; `.jph` target rejected decode-only; probe `jpeg2000`)/QOI (`.qoi`, deterministic lossless)/Netpbm (`.ppm`/`.pnm`,
  deterministic binary PPM P6 RGB8 dropping alpha)/PSD (`.psd`, deterministic
  minimal PSD v1 RGB8/RGBA8 preserving alpha)/CUR (`.cur`, hotspot PNG-compressed
  RGBA8 entry for sides 1..=256; `--hotspot x,y` decimal coordinates validated
  inside the image, default 0,0)/XBM (`.xbm`, deterministic alpha-threshold
  bitmap)/XPM (`.xpm`, deterministic lossless `#rrggbb`/`#rrggbbaa` XPM3,
  <=65,536 colors)/PCX (`.pcx`, deterministic PCX v5 24-bit RGB RLE dropping
  alpha)/Sun Raster (`.ras`/`.sun`, deterministic RT_STANDARD type 1 24-bit BGR
  raw with exact length and zero odd-width row padding, dropping alpha; decode
  types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps, typed unsupported for
  TIFF/IFF/experimental types, raw colormaps, truecolor colormaps, and limits)/SGI RGB (targets `.sgi`/`.rgb`, deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha; decode `.sgi`/`.rgb`/`.bw`/`.rgba` verbatim or strict per-row RLE with dimension 1/2/3 and 1..=4 channels to straight RGBA8, shared/non-monotonic RLE tables accepted, typed unsupported for bpc=2/zsize>4/colormap IDs 1..=3/limits)/XWD (`.xwd`, deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 dropping alpha; decode ZPixmap 1/8/16/24/32 TrueColor masks/indexed/grayscale, XYBitmap, and XYPixmap with Xlib XY packing, opaque RGBA8 alpha 255; DirectColor/unsupported formats/bpp/visuals typed unsupported)/PICT (`.pict`/`.pct`, deterministic 512-byte-padded PICT v2 DirectBitsRect 32-bit packType 4 planar PackBits RGB dropping alpha; decode v1/v2, Bits/PackBits/DirectBits Rect+Rgn, 1-bit BitMap, 1/2/4/8-bit indexed, 16/24/32-bit direct, regions, clipping/crop/scaling, white opaque canvas; unsupported opcodes/layouts/limits typed). Audio inputs
  are WAV/RF64 (PCM, WAVE_FORMAT_EXTENSIBLE, IEEE float)/MP3/FLAC (including extended 8/16/24/32-bit FLAC)/AIFF/AIFC/CAF/AC-3/E-AC-3/WavPack/Ogg
  Opus/Ogg Vorbis/Ogg FLAC/HE-AAC ADTS/M4A/MP4 (including FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, and Opus-in-MP4/M4A)/MPEG-TS/FLV audio and targets are WAV/MP3/FLAC/AIFF/
  AIFC/CAF/Ogg (`--codec opus|vorbis|flac` selects the Ogg codec, default `opus`; `.ogg`/`.oga` for FLAC, `.ogg` for Vorbis)/
  HE-AAC `.aac`/`.m4a` (plain `.m4a` without `--codec` remains HE-AAC v1) and
  FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`), ALAC-in-MP4 `.m4a`/`.mp4`
  (`--codec alac`), and Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; `.mp4`
  requires `--codec flac`, `--codec alac`, or `--codec opus`; `.m4a` with
  `--codec flac`/`alac`/`opus` writes the `M4A ` brand and `.mp4` writes the
  `isom` brand). `.wav` targets remain canonical PCM16; `.caf` targets
  write little-endian integer lpcm preserving decoded bit depth (float sources
  decode to 32-bit PCM). Raw AC-3/E-AC-3 are decode-only v1 sources: `.ac3`
  and `.ec3` targets are rejected with typed `invalid_argument` naming the
  decode-only raw format (no encoder). Raw WavPack is also decode-only v1:
  `.wv` targets are rejected with typed `invalid_argument` naming the
  decode-only raw format (no encoder). Defaults: JPEG quality
  85, AVIF quality 80, HEIF/HEIC quality 80, Ogg quality 80, Opus-in-MP4 quality 80, MP3 bitrate 192 (range 32..=320), HE-AAC bitrate 96
  (range 8..=192). `--quality` applies only to JPEG, AVIF, HEIF/HEIC, Ogg, and Opus-in-MP4 targets;
  `--bitrate` applies only to MP3 and HE-AAC `.aac`/`.m4a` targets; `--codec` applies
  only to Ogg (`opus`/`vorbis`/`flac`) and FLAC/ALAC/Opus-in-MP4 (`.m4a`/`.mp4` with
  `flac`, `alac`, or `opus`) targets. `--hotspot` applies only to `.cur` targets (decimal
  `x,y` inside the frame). `--bit-depth` applies only to `.png` targets and accepts
  `8` (default RGBA8) or `16`: with `--bit-depth 16` a 16-bit PNG input is
  decoded with `decode_png16` and re-encoded exactly as deterministic 16-bit
  RGBA (`encode_png16`), an 8-bit/other sRGB image input is upsampled by
  `v * 257`, and EXR/HDR linear inputs are clamp + sRGB-OETF converted with
  `encode_png_hdr`; default/`8` output normalizes any input to RGBA8 (16-bit
  PNG input takes its high byte). PNG output payloads add `bits_per_channel`
  (8 or 16); inapplicable flags and unsupported input/target
  combinations fail typed `invalid_argument` with no partial output. The JSON
  payload reports `kind`, `input_format`/`output_format` labels (image
  `png`/`jpeg`/`gif`/`webp`/`bmp`/`dds`/`ktx2`/`tga`/`ico`/`cur`/`xbm`/`xpm`/`pcx`/`pict`/`sunraster`/`sgi`/`xwd`/`dpx`/`cineon`/`emf`/`wmf`/`tiff`/`exr`/`hdr`/`icns`/`avif`/`heif`/`qoi`/`jxl`/`netpbm`/`psd`; `.cur` payloads add `hotspot` as `[x,y]`; `wav`, `mp3`, `flac`,
  `aiff`, `aifc`, `caf`, `ac3`, `eac3`, `wavpack`,
  `ogg-opus`, `ogg-vorbis`, `ogg-flac`, `aac-he`, `mpegts`, `flv`, `mxf`; MXF audio extraction reports `kind: "audio"`, `input_format: "mxf"`, `output_format: "wav"`; APV and raw MPEG video are video-only and are not `codec convert` targets; FLAC-in-MP4
  `flac-m4a`/`flac-mp4`, ALAC-in-MP4 `alac-m4a`/`alac-mp4`, and Opus-in-MP4
  `opus-m4a`/`opus-mp4` input and output labels), format details, quality/bitrate/codec
  when used, and output bytes.
- `codec frames <input> <output-dir> [--audio WAV]`: decodes IVF VP8/AV1,
  H.264 Annex-B (`.h264`), HEVC Annex-B (`.hevc`/`.h265`), MPEG-TS (`.ts`),
  FLV (`.flv`), ProRes MOV, DNx MOV, MXF, APV (raw `.apv`; video-only), MPEG-1/MPEG-2 video (raw `.m2v`/`.mpv`/`.m1v`; video-only), Ogg Theora (`.ogv`), animated
  GIF/WebP (all frames), JPEG/PNG/BMP/DDS/KTX2/TGA/ICO/CUR/XBM/XPM/PCX/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/XWD (.xwd)/PICT (.pict/.pct)/DPX (.dpx)/Cineon (.cin)/EMF (.emf)/WMF (.wmf)/TIFF/OpenEXR/HDR/ICNS/AVIF/HEIC/HEIF/QOI/JPEG XL/Netpbm/PSD (one frame; 16-bit PNG stills are normalized to RGBA8 PNG output via the high byte),
  AVI/MP4/MPEG-TS/FLV/WebM/Matroska (H.264/HEVC/AV1/VP9 + AAC-LC/HE-AAC v1/Opus/FLAC) to a numbered PNG sequence. MP4
  covers MJPEG, H.264 (`avc1`), HEVC (`hvc1`/`hev1`), and AV1
  (`av01`/`av1C`) with PCM16/AAC-LC/HE-AAC v1 audio, and `fLaC`/`alac` audio
  tracks in the PCM16 wrapper profile plus `Opus` audio tracks
  (audio-only FLAC/ALAC/Opus-in-MP4/M4A has no video frames; use `codec convert`,
  `codec flac`, `codec alac`, or `codec convert --codec opus` for audio-only MP4/M4A). `--audio WAV` extracts audio from
  containers with audio (MP4/MPEG-TS/FLV/AVI/WebM/Matroska/ProRes MOV/DNx MOV/MXF; ADTS AAC-LC/HE-AAC v1
  from MPEG-TS and raw AAC-LC/HE-AAC v1 from FLV; PCM16 from ProRes/DNx MOV/MXF); silent MXF rejects `--audio` typed `not_found`; APV and MPEG video reject `--audio` typed `invalid_argument` (no audio track, video-only); audio-only Ogg and silent video/image inputs reject `--audio`
  with a typed `not_found`/`invalid_argument` error; raw AC-3/E-AC-3/WavPack inputs
  are rejected by `codec frames` with typed `invalid_argument` (audio-only,
  use `codec convert` to WAV to decode).
  **Native decode budgets and memory:** input files are capped at 2 GiB
  (`MAX_NATIVE_MEDIA_BYTES`) and read completely into memory. Video frames are
  decoded and retained in memory as RGBA8 (4 bytes per pixel) before the PNG
  sequence is written, bounded by `MAX_NATIVE_DECODED_BYTES` = 8 GiB total
  decoded RGBA across H.264/HEVC/VP8/AV1/VP9/AVI/ProRes/DNx/MXF/APV/MPEG-1/MPEG-2/Theora/WebM paths
  (plus the codec's own frame/side caps: 100000 frames, 16384 px per side;
  APV additionally caps its input/output bitstream at 1 GiB and its Access
  Units at 4096 PBUs each; raw MPEG video caps its input at 1 GiB, side at
  16384, 64 Mi pixels/frame, and frames at 100000).
  For example, 356 full-HD frames at 1920x1080 are 2,952,806,400 bytes
  (~2.75 GiB), which fits the 8 GiB budget (so self-verification of NinoCut's
  own 1080p H.264 render works), and 60 4K UHD frames are ~1.99 GiB. Budget
  failure returns typed `unsupported` (`not_implemented`) with
  `decoded ... exceeds the native size budget`; memory use during
  `codec frames` is roughly the decoded RGBA bytes plus the input bytes and
  output PNG buffers, so budget RAM accordingly. Still-image and audio decoders
  keep their smaller per-format limits documented below.
- `codec jpeg` unchanged: PNG <-> JPEG, quality 1..=100 default 85; decode
  now covers CMYK/YCCK and L12/L16 grayscale as well as L8/RGB24.
- `codec gif` unchanged: PNG sequence -> animated GIF, `--fps RATE` default
  30, `--once` play-once.
- Existing helpers remain: `codec h264` (PNG sequence -> H.264 MP4 with
  `--audio` WAV and `--audio-codec aac|heaac|pcm`, MPEG-TS when the output
  extension is `.ts` with AAC-LC/HE-AAC v1 ADTS audio and PCM rejected, FLV
  when the output extension is `.flv` with optional AAC-LC/HE-AAC v1 audio and
  deterministic onMetaData metadata and PCM rejected, or raw
  H.264 Annex-B when the output extension is `.h264` with audio flags rejected),
  `codec webm` (PNG sequence -> VP9/Opus WebM by default, or AV1/Opus WebM
  with `--video-codec av1`), `codec mkv` (PNG sequence -> Matroska `.mkv`
  with `--video-codec h264|hevc|av1|vp9` and optional
  `--audio WAV --audio-codec aac|heaac|opus|flac --audio-bitrate --audio-quality`),
  `codec av1` (`.ivf`, silent `.webm`, or `.mp4`/`.mkv` with optional
  AAC-LC/HE-AAC v1 audio plus PCM16 in `.mp4` or Opus/FLAC in `.mkv`),
  `codec mp4` (PNG sequence -> MJPEG MP4), `codec avi` (PNG sequence
  -> MJPEG AVI), `codec apng` (PNG sequence -> APNG).
- Codec errors map to the standard envelope: codec `unsupported` ->
  `not_implemented` (exit 10), codec `io` -> `io` (exit 40), other codec
  errors -> `invalid_argument` (exit 2). Render codec failures map `unsupported`
  to `invalid_argument`; render encode failures are `internal` (exit 50).
- `codec.capabilities` and `codec.hardware` are global non-mutating;
  `codec.probe` is session-scoped non-mutating; all other codec commands are
  session-scoped and mutating (atomic contained writes). Use `capabilities
  --json codec.<command>` or `codec capabilities --json` for exact flags.

## Audio CLI commands and mastering

- `audio synth` and `audio analyze` are documented in
  [docs/editor-cli.md](editor-cli.md); `audio analyze` now also accepts
  HE-AAC ADTS/M4A/MP4, FLAC-in-MP4/M4A (`format: flac-mp4`), ALAC-in-MP4/M4A
  (`format: alac-mp4`), Opus-in-MP4/M4A (`format: opus-mp4`), AIFF/AIFC PCM,
  CAF lpcm, raw AC-3/E-AC-3/WavPack, BMP/WAV/RF64/MP3/FLAC/Ogg Opus/Vorbis/FLAC inputs, MXF PCM16 audio (`format: mxf`), and extended FLAC.
- `audio compose --score FILE --output WAV [--session-id <ID>] --json`:
  session-required mutating command rendering a `ninocut.music/v1` score JSON
  to deterministic stereo PCM16 WAV (sample rate from the score, default
  48000; frames = round(duration_seconds * sample_rate)). Payload includes
  `output`, `sample_rate`, `channels`, `frames`, `duration_seconds`, `peak`,
  `clipped_samples`, `tracks_rendered`, and `analysis`. See
  [docs/editor-cli.md](editor-cli.md) for the full score schema, instruments,
  timing, and bounds.
- `audio instruments [--json]`: global non-mutating list of the 13 built-in
  instruments (sine, triangle, saw, square, noise, fm, pluck, kick, snare,
  hi_hat, clap, tom, riser) with `name`, `description`, and `defaults`
  (default instrument configuration).
- `audio master <input> <output> [--config FILE] [--target-lufs LUFS] [--ceiling-dbfs DB] [--no-multiband] [--output-gain-db DB] --session-id <ID> --json`:
  session-required mutating command decoding a supported audio input (WAV/RF64,
  AIFF/AIFC, CAF, MP3, FLAC including extended, AC-3, E-AC-3, WavPack, Ogg Opus/Vorbis/FLAC, HE-AAC
  ADTS/M4A/MP4, FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, Opus-in-MP4/M4A, and supported container audio streams), applying `MasteringConfig` (true-peak look-ahead
  limiter + 3-band multiband compressor + optional target LUFS), encoding PCM16
  WAV atomically. `--config FILE` reads a session-contained JSON
  `MasteringConfig`; CLI flags override fields (`--no-multiband` disables the
  compressor). Payload reports the mastering report fields
  `lufs_before`, `lufs_after`, `peak_dbfs_before`, `peak_dbfs_after`,
  `max_gain_reduction_db`, `average_gain_reduction_db`,
  `limiter_max_reduction_db`, `target_reached`, `clipped_samples`, and the
  effective `config` alongside output metadata.
- `audio effect <input> <output> --plugin ID [--effect-params JSON] [--effect-preset NAME] --session-id <ID> --json`:
  session-required mutating command decoding any supported audio/media input to
  interleaved f32 at its source rate/channels (1-8 channels, 8000-192000 Hz,
  <= `max_audio_samples`, default 16,000,000), loading an installed enabled
  `ninocut.plugin/v3` audio plugin (`effect.media = "audio"`, ABI
  `ninocut.audio-effect/v1` / `process_audio`), compiling manifest
  params/preset at frame 0, running `run_audio`, converting f32 to PCM16 with
  `round(clamp(x,-1,1)*32767)`, analyzing the output, and writing PCM16 WAV
  atomically inside the session. Payload includes `input`, `output`,
  `plugin_id`, `media: "audio"`, `format`, `sample_rate`, `channels`, `frames`,
  `duration_seconds`, `fuel_used`, and `analysis`. Image/v2 plugins and
  silent/no-audio inputs fail typed `invalid_argument`; missing plugins are
  `not_found`; disabled/broken plugins fail typed.
- Mastering processing order: sanitize non-finite samples to 0 -> 3-band
  Butterworth-tree multiband compressor (when enabled) -> output gain ->
  optional target-LUFS gain (difference clamped +-60 dB) -> 4x Catmull-Rom
  true-peak look-ahead limiter with exponential release -> final 4x true-peak
  trim and safety clamp. Defaults: limiter ceiling -1 dBFS, lookahead 5 ms,
  release 80 ms, oversample 4; crossovers 200 Hz / 2000 Hz; band defaults
  threshold -18 dB, ratio 2.5, attack 10 ms, release 150 ms, makeup 0 dB;
  output gain 0 dB. Validation ranges: ceiling -20..=0 dBFS, lookahead 0..=50
  ms, release 0.1..=2000 ms, low crossover 20..=2000 Hz, high crossover >
  low and <=20000 Hz and below Nyquist, band threshold -60..=0 dB, ratio
  1..=20, attack 0..=1000 ms, release 0.1..=5000 ms, makeup -24..=24 dB,
  target LUFS -70..=-5, output gain -60..=24 dB. The limiter estimates peaks
  with 4x oversampling and guarantees output peak <= ceiling. `target_reached`
  is true only when post-mastering integrated LUFS is Some and within 0.1 LU of
  the target; `target_reached` is false when no target is configured. Because
  mastering is a single pass, limiter-heavy material may report
  `target_reached: false` even though the ceiling was enforced. Non-finite
  input samples are treated as silence; `clipped_samples` counts the final
  safety-clamp events.
