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


## Raw WavPack (`.wv`) fixtures

- Source: [wavicle](https://github.com/mark-ik/wavicle) 0.1.0
  `tests/fixtures/` (Copyright (c) 2026 Mark, MIT OR Apache-2.0; the combined
  license and attribution notice is bundled at
  `docs/third-party/wavicle-MIT-APACHE.txt`). The `.wv`, `.decoded.raw`, and
  `.ss.txt` files are copied unchanged from that release.
- Provenance: generated offline by wavicle's `tests/fixtures/gen.py` from
  deterministic synthetic tones, ramps, and silence (no third-party audio or
  copyrighted sample material), encoded with the reference `wavpack` CLI
  5.9.0. `.decoded.raw` files are reference `wvunpack -r` output
  (native-width little-endian interleaved: 2-byte 16-bit, 3-byte packed
  24-bit, 4-byte 32-bit integer, raw little-endian IEEE f32 for float) and
  `.ss.txt` files are reference `wvunpack -ss` stream descriptions.
- Formats: `int16_mono` (16-bit mono 44100 Hz, 4800 frames),
  `int16_stereo` (16-bit stereo 48000 Hz, 4800 frames), `int24_stereo`
  (24-bit stereo 48000 Hz, 4800 frames), `int32_stereo` (32-bit stereo
  48000 Hz, 4800 frames), `int32_shifted_mono` (32-bit mono 48000 Hz, 4800
  frames with low 12 bits zero), `f32_mono` and `f32_stereo` (32-bit float
  mono/stereo 48000 Hz, 4800 frames), `false_stereo` (16-bit stereo 48000 Hz,
  4800 frames, identical channels stored mono with FALSE_STEREO),
  `silence_stereo` (16-bit stereo 48000 Hz, 4800 frames of silence),
  `multiblock_int16_mono` (16-bit mono 44100 Hz, 20,000 frames across five
  blocks), and `f32_specials_mono` (32-bit float mono 48000 Hz, signed zeros,
  denormals, NaN payloads, and infinities tiled with a quiet tone).
  `hybrid_lossy_int16_stereo` is a hybrid/lossy 16-bit stereo 48000 Hz
  stream (4800 frames) used only to verify typed unsupported rejection; it has
  no decoded golden.
- SHA-256 of committed files:

| File | SHA-256 |
| --- | --- |
| `f32_mono.decoded.raw` | 9B4D1E3ACB39B000C8306A208226246405BC7376C498205409DB07C81581E590 |
| `f32_mono.ss.txt` | FD51C2F270A855BA26960D1D5FF76F6F1D51B32A97BF86E41CFC7656D8A7A54C |
| `f32_mono.wv` | E48C5DC59069B8998FB2B0301D15CEAF976592BCF2B912063450BA03CCF584CD |
| `f32_specials_mono.decoded.raw` | 44CE778D7784DC924DBC67F4ACE0AE82980C7D68CCEA2C45C9ED7BD6195AEDF3 |
| `f32_specials_mono.ss.txt` | E28F893017A48A5F00E934C33B6F0764557C1E414743301C3CE4EF3E425E7E6F |
| `f32_specials_mono.wv` | 7555BADE0E718E79F13165C30F3405A04BBA26D9DD540B30DFB74D9A9CE396C4 |
| `f32_stereo.decoded.raw` | F143B33591C0DA5A5D9FBD3701091A8BD102DEADC6BFCFCE7C647BD9C3F3448A |
| `f32_stereo.ss.txt` | 17287A54D4B4567918CDD7DD318113A3DB537C6546583A7C63EA6D621DD402E9 |
| `f32_stereo.wv` | D4DB6FDBFACAE9333EE5E0D2992671E6BA5CD0914B4C800640C6DFD5862F4855 |
| `false_stereo.decoded.raw` | 7DBDDEC00F9E4508D9D8CF4039307848D3D285D54C0419316CA1F301AFB09450 |
| `false_stereo.ss.txt` | 3906DE593DEA0C4934DA3C806CE88E4497543FFE180499D6DA6B5876A831FD01 |
| `false_stereo.wv` | E4711D6CCF8AE086C76C079C7BFB0FE335D05D90576B7A371629AA73D37A2762 |
| `hybrid_lossy_int16_stereo.ss.txt` | A4B72D0368BB8EC6FA177282FB30FAA59E64CE5571B7022E08F30893FB1A498E |
| `hybrid_lossy_int16_stereo.wv` | 62CB89C6E9B9F3AFAA8D53A1E9C78E7AD73F3730C4439F5FA2A33A837A5B09FB |
| `int16_mono.decoded.raw` | 47E41F2DBBB6D76243A7DCCB3EDA72D4DCA1AC1623A757B5D5717D9B024ECC39 |
| `int16_mono.ss.txt` | 136CE5EB64DCC10D7C460EA8266B63EE6BA66088E1E9205E1D2099F35E9B6210 |
| `int16_mono.wv` | 3F2E1CD82C4A940C475A4CD8B8295CFBE6FCF84D6AAF3A96192EFA9CFA438B21 |
| `int16_stereo.decoded.raw` | 9A8208D789804A239D5403439CED34789E7EF9B58E948B2B782750D25A75D2D4 |
| `int16_stereo.ss.txt` | BF4EF4E6D889CD521791A502203DCB148465CA8A9FB301D2E9EBC3BE47BA835A |
| `int16_stereo.wv` | B07CF4B2ED287C41AAAEF620F343F3010D16B1C9810CE461C7B16B87ECC64A34 |
| `int24_stereo.decoded.raw` | E7FC6E9F48E991ED2497809F4105BC3D7CFA21D1A914B0BA01C7D6F2EBCD5DFE |
| `int24_stereo.ss.txt` | BFC6E2246BEEA59AD06296098BC22E9E32B910BBA43D3B017583108E2C418E46 |
| `int24_stereo.wv` | 5E4B9CA6917611A6E6BAA44F7513DEC6B0A56BBA0820C4390595C6EA6EF7A349 |
| `int32_shifted_mono.decoded.raw` | 757C9AFBEBFB315B3379B38F97284D3F45CF97832E2D71A93FF8A7136955C3E2 |
| `int32_shifted_mono.ss.txt` | 59BFB849B4E41BA753741BAF0A197DD599ABB24ACD6341C70A8A640873BA7244 |
| `int32_shifted_mono.wv` | 8486102F46C745D9452BDE9A2EFF90A0CE258BC99593F9315CDBB5C488D38909 |
| `int32_stereo.decoded.raw` | CCEE7CC1C9B4AE6AB4845D3B23986BEBCACA077FC3BA4DDA04870521C29BAC14 |
| `int32_stereo.ss.txt` | 2FE7DF4242EF775151A1F2D683C5B5AFCB7248DEB41B2A3181A9FA0C71B3569D |
| `int32_stereo.wv` | EE007E4D1480B1DA00518420E4EBE94701C41AAD8E8DF83ED1949A5957D96EB2 |
| `multiblock_int16_mono.decoded.raw` | 3AACCB7574452B8EFEE05FEFDE2E663A62F2713BF75D347B428B5425E7F3F55D |
| `multiblock_int16_mono.ss.txt` | 7E21C1C8E0C600DC8A89C6A2896C6557A6000136106ADA10CDF8E1812B46153B |
| `multiblock_int16_mono.wv` | C4DC4141B9E6AB1714944E27C34E3A88975D543C54CB08CB07FA06679A5B4C55 |
| `silence_stereo.decoded.raw` | 17744BB6A4ED1D9D51D85D7EB645CDE30352530D494233C434027F9E3193BAE4 |
| `silence_stereo.ss.txt` | 1040EF527A8E188E209854B86BEC2F8E7F586A6922D73C9C9CA02F19E35E3887 |
| `silence_stereo.wv` | 3DE805ED369AEC9B45640B3CCB02F0B5D4C83FA8B2D8E2FA1557CF2FCE57D851 |


## JPEG 2000 (`.jp2`, `.j2k`) fixtures

- Source: original synthetic test images generated offline for NinoCut with
  Pillow 12.3.0 and its bundled OpenJPEG (libopenjp2 2.5.4). All six files
  are deterministic Pillow `Image.save(..., format="JPEG2000",
  irreversible=False)` outputs (except the intentionally lossy 9-7 fixture,
  encoded with `irreversible=True, quality_mode="dB", quality_layers=[65]`).
  They contain no third-party image data and are committed as project test
  data under the repository MIT license. Every fixture carries Pillow's
  33-byte `comment` metadata and uses the default one-tile, LRCP, 1-layer
  layout; the lossless fixtures use reversible 5-3 with 2 decomposition
  levels and no MCT.
- Formats and pixel patterns:
  - `jpeg2000_rgb8.jp2`: JP2 file (`jp2 ` brand), 8x6, 8-bit RGB, 3
    components, `colr` enum 16 (sRGB). Pixel at `(x, y)`:
    `r = (x*37 + y*11) % 256`, `g = (x*13 + y*53 + 40) % 256`,
    `b = (x*29 + y*7 + 120) % 256`.
  - `jpeg2000_rgb8.j2k`: raw Annex A codestream (`ff 4f ff 51`), same
    8x6 8-bit RGB pixels as `jpeg2000_rgb8.jp2` (no JP2 header boxes).
  - `jpeg2000_rgba8.jp2`: JP2 file, 8x6, 8-bit RGBA, 4 components,
    `colr` enum 16, `cdef` opacity channel definition on component 3.
    RGB as above; straight alpha by x: `[255, 128, 0, 64, 200, 17, 91,
    255]`.
  - `jpeg2000_gray8.jp2`: JP2 file, 8x6, 8-bit grayscale, 1 component,
    `colr` enum 17 (sRGB grey); pixel `(x*31 + y*17) % 256`.
  - `jpeg2000_gray16.jp2`: JP2 file, 8x6, 16-bit grayscale, 1 component
    (`SIZ` precision 15), `colr` enum 17; 16-bit value is
    `[0, 257, 514, 32639, 65278, 65535, 12850, 38550][(x + y*8) % 8]`,
    which scales to 8-bit `[0, 1, 2, 127, 254, 255, 50, 150]`.
  - `jpeg2000_lossy97.jp2`: JP2 file, 8x8, 8-bit RGB, 3 components,
    irreversible 9-7 wavelet (65 dB target). Source gradient
    `(x*30 + 10, y*30 + 20, 128)`; decoded pixels are within +/-1 of the
    source (e.g. `(0,0)=(10,21,128)`, `(7,7)=(220,230,128)`).
- SHA-256 of committed files:

| File | SHA-256 |
| --- | --- |
| `jpeg2000_gray16.jp2` | 32DF188A8110119222A993E698FCA4323F167517D3E59B7D8C4527153434257B |
| `jpeg2000_gray8.jp2` | FD5C8D0F74976CCA26C5EE65CB5D4ED9882D2344ECF1991757B260CD2ABE3D78 |
| `jpeg2000_lossy97.jp2` | 095684A676198A9BDE8C3465BAE60AA0F0C8435AB102024FDD21E412D2A842AD |
| `jpeg2000_rgb8.j2k` | A738408EFA50B748C91A5D8778CCA633299CC43A69735BDF2BE527251618818C |
| `jpeg2000_rgb8.jp2` | A980F56035A019CB893C9BBBB92D394BA4248EB1AF7C3638987FE07BE59CCAA5 |
| `jpeg2000_rgba8.jp2` | C88324697173BF3C9A1BD615932D7CFEE52FC98F7ED46463905F674646BE8944 |

- Purpose: deterministic offline JPEG 2000 header-probe, decode, lossy
  decode, straight-alpha, 16-bit down-conversion, and encode round-trip
  fixtures.

## DNx MOV (`.mov`) test streams

- No static binary DNx fixture is committed. Valid DNxHD/DNxHR QuickTime
  MOV test streams are generated deterministically offline at test runtime by
  NinoCut's own crate encoder (`encode_dnx_mov`/`encode_dnx_mov_with_audio`,
  pure-Rust `filmcraft-dnx` 0.9.0, `default-features = false`) from synthetic
  RGBA gradient/box frames and synthetic PCM16 tone WAV data in
  `crates/ninocut-codec/tests/m35_dnx.rs` and
  `crates/ninocut-cli/tests/m35_dnx.rs`. All inputs are original synthetic
  project test data under the repository MIT license; no third-party media,
  copyrighted sample material, network access, or external binaries are used.
- Invalid/malformed DNx inputs are likewise deterministic in-memory mutations
  of those generated streams or small hand-built byte arrays (truncated,
  trailing, and corrupt samples; header raster mismatch; replaced `AVdn`
  fourcc; unsupported audio entry; fake prefix probe inputs).
- SHA-256: not applicable (no committed binary fixture files).
- Purpose: deterministic offline DNx probe/decode/encode round-trip, profile
  and chroma/bit-depth coverage, PCM16 `sowt`/`lpcm` audio mux/demux,
  malformed-input rejection, and byte-identical encode determinism checks.

## MXF (`.mxf`) test streams

- No static binary MXF fixture is committed. Valid MXF (SMPTE ST 377-1) test
  streams are generated deterministically offline at test runtime by NinoCut's
  own crate encoder (`encode_mxf`/`encode_mxf_with_audio`/`encode_mxf_with_pattern`,
  pure-Rust `filmcraft-mxf` 0.9.0, `default-features = false`) from synthetic
  RGBA gradient/box frames and synthetic PCM16 tone WAV data in
  `crates/ninocut-codec/tests/m35_mxf.rs` and
  `crates/ninocut-cli/tests/m35_mxf.rs`. All inputs are original synthetic
  project test data under the repository MIT license; no third-party media,
  copyrighted sample material, network access, or external binaries are used.
- Invalid/malformed MXF inputs are likewise deterministic in-memory mutations
  of those generated streams or small hand-built byte arrays (empty/non-MXF
  input, truncated file, trailing bytes, corrupted KLV key, corrupted VC-3
  sample, repeated/extra picture KLV, missing picture KLV, replaced picture
  coding label with non-VC-3 essence, patched WAVE_DESCRIPTOR channel count).
- SHA-256: not applicable (no committed binary fixture files).
- Purpose: deterministic offline MXF sniff/probe/decode/encode round-trip,
  OP1a and OP-Atom coverage, all encoder profiles, PCM16 audio mux/demux,
  malformed/unsupported/limit rejection, and byte-identical encode determinism
  checks.

## APV (`.apv`) test streams

- No static binary APV fixture is committed. Valid raw APV (Advanced
  Professional Video, RFC 9924) test streams are generated deterministically at
  test runtime by NinoCut's own crate encoder (`encode_apv`, pure-Rust
  `filmcraft-apv` 0.9.0, `default-features = false`) from synthetic RGBA
  solid/box frames in `crates/ninocut-codec/tests/m35_apv.rs` and
  `crates/ninocut-cli/tests/m35_apv.rs`. All inputs are original synthetic
  project test data under the repository MIT license; no third-party media,
  copyrighted sample material, network access, or external binaries are used.
- Invalid/malformed APV inputs are deterministic in-memory mutations of those
  generated streams or small hand-built byte arrays (empty input, truncated
  au_size/record/AU/PBU/payload, trailing bytes, zero or oversized au_size, zero
  PBU size, malformed PBU/header fields, reserved-bit header, unsupported
  profile_idc, profile/chroma/bit-depth mismatch, dimensions over 16384 or zero,
  pixel-budget, 100,000-frame and 4096-PBU-per-AU limits, repeated/absent
  primary frame PBUs, mismatched group IDs, and alpha/PBU metadata cases).
- SHA-256: not applicable (no committed binary fixture files).
- Purpose: deterministic offline APV single-threaded probe/decode/encode
  round-trip, all seven RFC 9924 profiles, profile aliases/QP bounds, direct
  `aPv1` Access Unit and `au_size`-prefixed raw bitstream handling,
  4:2:2 even-width and 4:4:4/4:4:4:4/4:0:0 raster coverage, straight-alpha and
  limited-range monochrome conversion, malformed/truncated/trailing/unsupported
  typed rejection, limits, and byte-identical encode determinism checks.

## MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`) test streams

- No static binary MPEG-2/MPEG-1 video fixture is committed. Valid raw
  elementary streams are synthesized deterministically at test runtime by small
  bit-level builders in `crates/ninocut-codec/tests/m35_mpeg2v.rs` and
  `crates/ninocut-cli/tests/m35_mpeg2.rs` (sequence headers and MPEG-2 sequence
  extensions, picture headers/coding extensions, slices, and intra macroblocks
  with chosen luma DC values) and decoded by NinoCut's pure-Rust
  `filmcraft-mpeg2v` 0.9.0 decoder (`default-features = false`). All inputs
  are original synthetic project test data under the repository MIT license; no
  third-party media, copyrighted sample material, network access, or external
  binaries are used.
- Coverage includes MPEG-2/MPEG-1 intra probe and decode, start-code detection
  with zero padding and mislabeled temp paths, non-collision with H.264/HEVC/
  MPEG-TS/garbage/truncated inputs, 4:2:0 and 4:2:2 chroma conversion, odd
  dimensions, B-frame display order, opposite-parity field-picture weaving,
  `repeat_first_field` without frame duplication, 4:4:4 chroma typed
  unsupported, limits (1 GiB input, 16,384 side, 64 Mi pixels/frame, 100,000
  frames, 8 GiB decoded RGBA), malformed/truncated/mutated streams returning
  typed decode errors without panics, CLI probe/frames/convert/audio analyze
  behavior, capabilities, editor `video_mpeg2`/`video_mpeg1` assets,
  timeline rendering, and native scene/reference decode without FFmpeg.
- Invalid/malformed MPEG inputs are deterministic in-memory truncations and
  mutations of those generated streams or small hand-built byte arrays (empty
  input, missing/truncated/zero dimensions, malformed start-code/sequence/
  picture/GOP slices, 4:4:4 chroma, over-limit dimensions/frame counts, random
  mutations within the stream, and non-MPEG payloads).
- SHA-256: not applicable (no committed binary fixture files).
- Purpose: deterministic offline raw MPEG-2/MPEG-1 video-only probe/decode
  verification, start-code classification, display-order and field/frame
  reconstruction, color/chroma/dimension conversion, bounded-resource typed
  failure behavior, and FFmpeg-free timeline/scene/reference integration checks.
