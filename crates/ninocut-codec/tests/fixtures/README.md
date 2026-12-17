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
- Purpose: deterministic offline Adobe YCCK/AAPP14 transform decode fixture;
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
