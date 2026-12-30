# Test fixtures

## `tiny.ogg`

- Source: original synthetic test audio generated for NinoCut with
  `ffmpeg`/libvorbis from the expression
  `0.4*sin(2*PI*440*t)|0.3*sin(2*PI*660*t)` at 44,100 Hz stereo for 0.25 s.
  It contains no third-party audio or copyrighted sample material and is
  committed as project test data under the repository MIT license.
- Format: Ogg Vorbis I, 44,100 Hz, 2 channels, 11,025 sample frames (250 ms),
  final EOS page granule position 11025.
- SHA-256: 09B881626F6012AD043ED27B24111A584E3A3FF12B0F93257886F8800CCC7AA9
- Purpose: deterministic offline Vorbis decode and probe fixture.

## `cmyk_adobe.jpg`

- Source: original synthetic 64x48 RGB image with twelve 16x16 solid colour
  patches, converted to CMYK and encoded with Pillow 12.3.0 / libjpeg 8.0
  (quality 98, 4:4:4, Adobe APP14 transform 0). Contains no third-party image
  data and is committed as project test data under the repository MIT license.
- Format: baseline JPEG, 64x48, 4 components (C/M/Y/K, Adobe APP14 transform 0,
  inverted Adobe CMYK storage).
- SHA-256: 5E6D4A4616AE7E8B46EB6983F1AE4963524AA9E0CC61EEFCCF67655A56ED8D8F
- Purpose: deterministic offline Adobe CMYK decode fixture. Patch centres
  (x = 8, 24, 40, 56; y = 8, 24, 40) decode to authored sRGB colours within
  `<= 8` per channel.

## `ycck_adobe.jpg`

- Source: original handcrafted synthetic 16x8 baseline JPEG generated for
  NinoCut with a minimal Python writer using the standard ITU-T T.81 Huffman
  tables, 4:4:4 sampling, DC-only 8x8 blocks, and Adobe APP14 transform 2
  (YCCK). Contains no third-party image data and is committed as project test
  data under the repository MIT license.
- Format: baseline JPEG, 16x8, 4 components (Y/Cb/Cr/K with Adobe APP14
  transform 2).
- SHA-256: 2BDC7EC156DC8E810C0F579B8B41A93B547465123F89B1370507B6BBBA8F3674
- Purpose: deterministic offline Adobe YCCK/APP14 transform decode fixture;
  left 8x8 block targets RGB (200, 120, 40) and right 8x8 block targets
  (40, 120, 200) within `<= 6` per channel.

## `l16_gray16_lossless.jpg`

- Source: original handcrafted synthetic 64x48 lossless JPEG (SOF3) generated
  for NinoCut with a minimal Python writer using predictor selection 1 (Ra),
  a custom 16-symbol DC Huffman table, precision 16, and twelve 16x16 solid
  patches authored as `byte * 257` for 8-bit levels white 255, grey 128,
  dark 64, and light 192. Contains no third-party image data and is committed
  as project test data under the repository MIT license.
- Format: lossless Huffman JPEG (SOF3), 64x48, 1 component, precision 16.
- SHA-256: 94C6C9D7946ADBE7BDBB4E804D33FD9CC3F283DB307FC0A75839C38268D06BC4
- Purpose: deterministic offline L16 lossless JPEG decode fixture.

## `l12_gray12_lossless.jpg`

- Source: original handcrafted synthetic 64x48 lossless JPEG (SOF3) generated
  with the same minimal writer as `l16_gray16_lossless.jpg`, precision 12,
  patches authored as `{0, 0x404, 0x808, 0xC08, 0xFFF}` for 8-bit levels
  0/64/128/192/255. Contains no third-party image data and is committed as
  project test data under the repository MIT license.
- Format: lossless Huffman JPEG (SOF3), 64x48, 1 component, precision 12.
- SHA-256: 599F10A509921E02F6551A0FA85731D86CB5D8A505FAACDC96B9B0A0E27BF469
- Purpose: deterministic offline 12-bit lossless grayscale scaling fixture.

## `jxl_rgb8_raw.jxl`

- Source: deterministic synthetic RGB8 test fixture generated for NinoCut
  with libjxl (via FFmpeg 9.0 `-c:v libjxl -distance 0`, lossless) from an 8x8
  RGB24 pattern with R=32*x, G=32*y, B=128+x+y; committed as project test data
  under the repository MIT license.
- Format: raw JPEG XL codestream (`ff 0a`), 8x8, 8-bit, 3-channel RGB, opaque.
- SHA-256: 1F6A6C8A6DCC264E58B932E2C44A07258E7BBF563CF3F22E51216FF6B6638B8B
- Purpose: deterministic raw-codestream RGB decode fixture. Every pixel is
  RGBA (32*x, 32*y, 128+x+y, 255), so (0,0)=(0,0,128,255),
  (1,0)=(32,0,129,255), (0,1)=(0,32,128,255), and (7,7)=(224,224,142,255).

## `jxl_rgb8_box.jxl`

- Source: original handcrafted JXL box container generated for NinoCut:
  signature box (`JXL \x0d\x0a\x87\x0a`), `ftyp` box (brand `jxl `), and one
  `jxlc` box wrapping the exact codestream from `jxl_rgb8_raw.jxl`. Contains
  no third-party data beyond that fixture and is committed as project test
  data under the repository MIT license.
- Format: JPEG XL box container, 8x8, 8-bit, 3-channel RGB, opaque.
- SHA-256: EAA6871449A0DA439E88A2DD916E3C0B8340A312FBBBC9CFFC5775D3ABE38DED
- Purpose: deterministic box-container classification and decode fixture;
  must decode identically to `jxl_rgb8_raw.jxl`.

## `jxl_alpha_straight.jxl`

- Source: [JPEG XL conformance test corpus](https://github.com/libjxl/conformance)
  `alpha_nonpremultiplied/input.jxl` (Copyright the JPEG XL Project Authors,
  BSD-style license); copied unchanged as test data.
- Format: raw JPEG XL codestream, 1024x1024, 12-bit, 4 channels (RGB plus
  straight alpha).
- SHA-256: 15ACBE3EDBFD5A75C7609726AE60526FFC812642B5DD6BE8475F0B990CE9B1DB
- Purpose: deterministic straight-alpha 12-bit decode fixture. Samples within
  +/-1 per channel: (0,0)=(0,0,0,0), (512,512)=(255,128,128,128),
  (256,256)=(128,64,64,64), (768,256)=(255,191,191,64),
  (256,768)=(128,64,64,191), (768,768)=(255,191,191,191),
  (1023,1023)=(255,255,255,255).

## `jxl_alpha_associated.jxl`

- Source: [JPEG XL conformance test corpus](https://github.com/libjxl/conformance)
  `alpha_premultiplied/input.jxl` (Copyright the JPEG XL Project Authors,
  BSD-style license); copied unchanged as test data.
- Format: raw JPEG XL codestream, 1024x1024, 12-bit RGB with 16-bit associated
  (premultiplied) alpha.
- SHA-256: 5028E630DC358BF4031CBF06E8A80F2BFBFA21FD0D088AF74D83B473D3DD540A
- Purpose: deterministic associated-alpha decode fixture verifying
  un-premultiplication to straight alpha. Samples within +/-3 per channel:
  (512,512)=(255,128,127,128), (256,256)=(127,65,64,64),
  (768,256)=(255,193,188,64), (256,768)=(128,64,64,191),
  (768,768)=(255,192,192,191), (1023,1023)=(255,255,255,255). Pixels with
  alpha 0 have arbitrary straight-alpha colour and are not asserted.

## `jxl_grayscale8.jxl`

- Source: [JPEG XL conformance test corpus](https://github.com/libjxl/conformance)
  `grayscale/input.jxl` (Copyright the JPEG XL Project Authors, BSD-style
  license); copied unchanged as test data.
- Format: raw JPEG XL codestream, 200x200, 8-bit grayscale with embedded grey
  ICC colour metadata.
- SHA-256: 78FBBBA852E99946D187DCF0BCBD7FB0E7C22BE2F0852523AAAE6ED91E7E3C39
- Purpose: deterministic grayscale decode fixture with embedded colour
  metadata; decoded opaque RGBA8 expands the single channel equally, with
  (0,0)=(0,0,0,255) and (199,199)=(255,255,255,255).

## `tone.ac3`

- Source: original synthetic test audio generated for NinoCut offline with
  FFmpeg 9.0 (`ffmpeg -hide_banner -v error -y -fflags +bitexact -flags:a +bitexact
  -f lavfi -i "aevalsrc=exprs=0.3*sin(2*PI*440*t)|0.25*sin(2*PI*660*t):s=48000"
  -t 0.1 -map_metadata -1 -c:a ac3 -b:a 192k -f ac3`). Contains no third-party
  audio or copyrighted sample material and is committed as project test data
  under the repository MIT license.
- Format: raw AC-3 (syncword `0x0B77`, bsid 8, fscod 0, frmsizecod 20), 48,000 Hz
  stereo (acmod 2, no LFE), 192 kbps, four 768-byte syncframes (six 256-sample
  blocks each), 6,144 sample frames (128 ms).
- SHA-256: EC4B3B917EC4568B6DB608228B8B2BA7C9D640476CE6648132D9096438A46637
- Purpose: deterministic offline raw AC-3 decode, probe, and CLI convert fixture.

## `tone.ec3`

- Source: original synthetic test audio generated for NinoCut offline with
  FFmpeg 9.0 (`ffmpeg -hide_banner -v error -y -fflags +bitexact -flags:a +bitexact
  -f lavfi -i "aevalsrc=exprs=0.3*sin(2*PI*440*t)|0.25*sin(2*PI*660*t):s=48000"
  -t 0.1 -map_metadata -1 -c:a eac3 -b:a 192k -f eac3`). Contains no third-party
  audio or copyrighted sample material and is committed as project test data
  under the repository MIT license.
- Format: raw E-AC-3 (syncword `0x0B77`, bsid 16, strmtyp 0 independent primary
  substream 0, fscod 0, numblkscod 3), 48,000 Hz stereo (acmod 2, no LFE),
  192 kbps, four 768-byte syncframes (six 256-sample blocks each), 6,144 sample
  frames (128 ms).
- SHA-256: CE7ADA5D027491D6AB22EF5CEB4A3F42BB4F64AD05C44288DD3B8E094163B3E9
- Purpose: deterministic offline raw E-AC-3 decode, probe, and CLI convert fixture.
