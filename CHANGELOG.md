# Changelog

All notable changes to NinoCut are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/). NinoCut is pre-`1.0`; minor versions
may contain breaking changes.

## [Unreleased]

### Added

- **CSS `grid-template-areas` and `grid-area` named grid areas v1 (M40, branch CI 53070034847):** non-inherited `grid-template-areas` (initial `none`; case-insensitive `none` or whitespace-separated quoted row strings with longest-match cell identifiers, `.`/`...` null cells, case-sensitive names and CSS-ident validation) requires rectangular rows and one contiguous rectangle per area; limits 1000 rows, 1000 columns, 1000 names, 128 chars per name. Non-inherited `grid-area` shorthand maps 1–4 `<grid-line>` values separated by `/` to `grid-row-start`, `grid-column-start`, `grid-row-end`, `grid-column-end`; named-area names are accepted in longhands and shorthands; omitted ends clone named starts for `grid-area`/`grid-row`/`grid-column`; failed shorthands apply nothing. Named area rectangles resolve row/column spans, area-only tracks use cyclic `grid-auto-rows`/`grid-auto-columns`, and layout works with row/column flow, dense/sparse, order, gaps, implicit tracks, content/item alignment, nested grids/flex, non-grid no-op, cascade/`!important`/`var()` fallbacks/inline/forced states; default output pixel-identical, semantic export emits flattened transforms/order only, CPU/GPU parity verified. Invalid values emit typed `html_invalid_value`/`html_unsupported_value` diagnostics with fallback to previous declaration/`none`; CSS-wide keywords unsupported, zero lines invalid (`grid lines are one-based`), negative lines unsupported (`negative grid lines are not supported`), malformed/functions report typed diagnostics, overlap warning remains `explicit grid placement overlaps; the item is auto-placed`. 15 HTML + 4 engine tests; docs and skills updated; Linux+Windows targeted CI green.

- **Image editor mode** adds `image create` for blank or image-backed layered
  projects and `image export` for single-frame PNG, lossless WebP, or opaque
  JPEG output with resize, crop, mirror, quarter turns, and a SHA-256 digest.

- **Raw MPEG-2/MPEG-1 video elementary stream decode v1 (M35, branch CI 53047313267):** pure-Rust `filmcraft-mpeg2v =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled, deterministic single-threaded). Content-based start-code detection validates a sequence header and classifies MPEG-2 iff a sequence extension follows (trailing sequence extension classifies MPEG-2, otherwise MPEG-1; not extension-based, no false positives with H.264/HEVC Annex-B, MPEG-TS, garbage, or truncated headers). Probe reports `container_format`/`format` `mpeg2video` or `mpeg1video`, matching `video_codec`, width/height, reduced rational frame rate incl. frame-rate extension, frame_count coded access units, duration_ms, `has_video: true`, `has_audio: false`, `audio_codec: null`. Decode returns all pictures in display order as deterministic straight opaque RGBA8: 4:2:0 and 4:2:2 chroma (4:4:4 typed `Unsupported` mentioning 4:4:4), progressive/interlaced frame pictures and opposite-parity field-picture weaving (top even lines, bottom odd), B-frame display reordering, `repeat_first_field` metadata without frame duplication, quantiser matrices, rational frame rates, odd-dimension coded-size cropping, nearest-neighbour chroma upsampling, and limited-range integer color conversion (MPEG-1 always BT.601; MPEG-2 `matrix_coefficients` 1→BT.709, 5/6→BT.601, otherwise BT.709 at >=720 lines and BT.601 below). Limits: 1 GiB input, 16,384 side (decoder max 16,383), 64M pixels/frame, 100,000 frames, 8 GiB decoded RGBA. Malformed/truncated/zero-dimension/corrupt-slice/invalid-start-code inputs return typed `Decode` (CLI `invalid_argument` where applicable); 4:4:4 chroma and limit overruns return typed `Unsupported` (CLI `not_implemented` where applicable); no panics on truncation and deterministic mutation coverage. CLI `codec probe` supports both, `codec frames` writes deterministic PNGs in display order and rejects `--audio` (`codec frames: MPEG video has no audio stream; omit --audio`), `codec convert` preserves image/audio behavior and rejects MPEG video as video-only (`codec convert input <path> is an MPEG video file (video-only, no audio track)`), `audio analyze` rejects (`MPEG video input is video-only and has no audio stream`), and no encode command is registered. Capabilities add `mpeg2-video` and `mpeg1-video` format entries with `encode: false`, `decode: true`, extensions `["m2v","mpv"]`/`["m1v","mpv"]`, limits (`decode_only: true`) and notes citing `filmcraft-mpeg2v` 0.9.0 and noting raw MPEG video is not a render output extension. Engine/editor assets: `.m2v`/`.mpv` → `video_mpeg2`, `.m1v` → `video_mpeg1`, import validation/capability extensions/templates updated, timeline and reference decode without FFmpeg using existing fps fallback behavior. No committed static binary fixtures: valid streams synthesized deterministically at test runtime, invalid cases via in-memory truncation/mutation, fixture approach documented. Docs/README/skills/notice updated; codec+CLI tests and Linux+Windows targeted CI green; `Cargo.lock` updated.

- **CSS `place-content` shorthand v1 (M40, branch CI 53037921629):** `place-content` expands one or two whitespace-separated keywords to `align-content` (first) and `justify-content` (second) using the shared longhand keyword helpers; one keyword sets both and must be valid for both, so single `left`/`right` is unsupported while two-keyword `start left`/`center right` work. Supported keywords: `normal` (to FlexStart), `stretch`, `center`, `start`, `flex-start`, `flex-end`, `end`, `space-between`, `space-around`, `space-evenly`. Empty/>2 keywords emit `html_invalid_value` (`expected one or two keywords`), non-keyword tokens (length/comma list) emit `html_invalid_value` (`expected a place-content keyword`), unsupported single keywords/CSS-wide keywords emit `html_unsupported_value` (`place-content: {value}`), supported values never emit `html_unsupported_property`; failed shorthands apply neither longhand and emit exactly one diagnostic; cascade/specificity/`!important`/`var()` fallbacks/inline/forced states/duplicates/shorthand-vs-longhand order work. Grid containers align tracks via existing content alignment v1 (incl. `space-*`, auto-height stretch of auto row tracks, column flow); multi-line flex uses existing longhands while single-line flex still ignores `align-content`; non-flex/grid containers parse/serialize but do not change layout; absent property output stays pixel-identical. Limits unchanged: grid `justify-content: stretch` does not stretch auto columns, grid `align-content: stretch` only stretches auto row tracks, single-line flex ignores `align-content`, semantic export emits flattened transforms only (no content-alignment CSS). 6 HTML + 5 engine tests, docs and skills updated; Linux+Windows targeted CI green.

- **CSS grid item alignment v1 (M40, branch CI 53015133396):** non-inherited `justify-items` (initial `stretch`) and `justify-self` (initial `auto`) added with `JustifyItems`/`JustifySelf` enums, serde defaults, public fields/re-exports; existing `align-items`/`align-self` now accept case-insensitive `normal` (mapped to Stretch) and apply to grid items while flex behavior is unchanged. `justify-items` parses `normal`, `stretch`, `flex-start`, `start`, `left`, `flex-end`, `end`, `right`, `center`; `justify-self` also `auto`; `align-items`/`align-self` parse `normal`, `stretch`, `flex-start`, `start`, `flex-end`, `end`, `center` (`left`/`right` rejected); `place-items`/`place-self` accept one or two whitespace-separated keywords (align then justify; one keyword sets both; single `left`/`right` rejected). Invalid values emit `html_invalid_value` (`expected a justify-items/justify-self/align-items/align-self keyword`; shorthand `expected one or two keywords`), unknown single keywords and CSS-wide keywords emit `html_unsupported_value`, failed shorthands apply no longhand and emit one shorthand diagnostic, errors fall back to previous declarations/initial values, supported values never emit `html_unsupported_property`; cascade/specificity/`!important`/`var()`/inline/forced states work. Grid layout aligns direct in-flow items on both axes (inline `justify-self` else `justify-items`; block `align-self` else `align-items`): `stretch`/default keeps pixel-identical cell stretching for auto sizes and leaves definite sizes (`%`/`calc()`) at cell start; `flex-start`/`start` (+`left` justify) aligns the margin box at cell start without stretch, auto width uses fit-content `max(min-content, min(max-content, available content width))` with min/max clamp and auto height uses content height; `flex-end`/`end` (+`right` justify) aligns margin box at cell end; `center` centers it; margins/padding/borders are included, descendants/static positions follow, spans use the full spanned cell including gaps/content-alignment spacing, nested grids/flex, order/dense, row/column flow, explicit/implicit tracks, materialization, forced states, semantic export positions and CPU/GPU parity remain consistent; non-grid containers and out-of-flow children ignore item alignment. Limits: `baseline`/`first baseline`/`last baseline`, `self-start`/`self-end`, `safe`/`unsafe`, `space-*` item keywords; full grid auto-margin resolution; grid row stretching under auto container height; auto rows measuring intrinsic height at container content width; percent widths for non-stretch auto widths resolving against cell width; subgrid; auto-column stretching for `justify-content: stretch`. 9 HTML + 6 engine tests, docs and skills updated; Linux+Windows targeted CI green.

- **APV raw bitstream v1 (RFC 9924) (M35, branch CI 52996034640):** pure-Rust `filmcraft-apv =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled) detects, decodes, and encodes raw `.apv` (`aPv1` AU signature, 32-bit `au_size`-prefixed raw bitstream per RFC 9924 Appendix A); probe label `apv` with width/height/frame count, `video_codec` `apv`, and no frame rate metadata (timeline/reference playback falls back to the render frame rate); malformed/truncated/unsupported magic inputs classify as `apv` with `info: null` and deeper commands return typed errors. Profiles `422-10` (default), `422-12`, `444-10`, `444-12`, `4444-10`, `4444-12`, and `400-10` decode to straight RGBA8 presentation order deterministically single-threaded; non-alpha profiles decode opaque ignoring input alpha; monochrome `400-10` limited-range Y' 16..235 expands to 0..255 via `((298*(y-16)+128)>>8)`; alpha PBUs must match primary dimensions; odd-width 4:2:2 is typed unsupported (CLI `not_implemented`); metadata parse errors ignored. Encode via `encode_raw_au` accepts short names, `APV <name>`, `p<name>`, `<chroma>-<depth>`, and numeric `profile_idc` aliases; QP range base `0..=51`, 10-bit `0..=63`, 12-bit `0..=75`; unknown profile and out-of-range QP are typed `invalid_argument`. Limits: 1 GiB input, 16,384 px side, 64M pixels/frame, 100,000 frames, 8 GiB decoded RGBA, 4,096 AUs/PBUs per AU. CLI `codec apv <frames-dir> <out.apv>` (`--profile`, optional `--qp`; output must end in `.apv`; `--fps` and audio flags rejected with `invalid_argument`), `codec probe`/`frames`/`convert` (video-only rejection when audio requested), `audio analyze` rejection, capabilities (`codec.apv`, `apv` format entry with profiles/limits, not a render output extension), and `.apv` editor/engine assets (`video_apv`, video routing, timeline/reference decode without ffmpeg). Runtime-generated deterministic fixtures and in-memory mutations documented in fixtures README; docs/README/skills/notice updated, codec+CLI tests and Linux+Windows targeted CI green, `Cargo.lock` updated.

- **CSS `justify-content` / `align-content` for grid containers v1 (M40, branch CI 52961221508):** existing `justify-content` and `align-content` parsing now covers `normal`, `flex-start`, `start`, `left` (justify), `flex-end`, `end`, `right` (justify), `center`, `space-between`, `space-around`, `space-evenly` and `stretch` case-insensitively; `JustifyContent::Stretch` behaves as start in flex and `AlignContent::SpaceEvenly` participates in multi-line flex distribution (single-line flex still ignores `align-content`). Malformed/multi-token/length/calc/comma values emit `html_invalid_value` (`expected a justify-content keyword` / `expected an align-content keyword`), unknown single identifiers and CSS-wide keywords emit `html_unsupported_value`, supported properties never emit `html_unsupported_property`, and cascade/`!important`/specificity/`var()`/inline/forced states work; initial `FlexStart` output stays pixel-identical. Grid `justify-content` aligns column tracks inside the content box from leftover inline space (content width − track widths − base gaps) via start offsets and inter-track spacing without stretching tracks; negative leftover clamps to zero and falls back to start for every keyword, and `stretch` behaves as start (no auto-column stretch). Grid `align-content` aligns row tracks when definite/extra block space exists (explicit/percent/math height, parent cell hint, or `min-height`); auto height is a no-op, `stretch` equally stretches `TrackSize::Auto` rows by remaining free block space (behaving as start without auto rows), `fr`/percent rows still resolve only against definite available height (`min-height` does not make them definite), and negative leftover falls back to start. Alignment applies to all four grid-auto-flow modes, explicit and implicit tracks, spans, nested grids, order/dense placement; cell widths/heights and sizing hints, paint, materialization, forced states, semantic export positions and CPU/GPU parity stay consistent; container background/border/content box is unchanged. Limits: item alignment (`justify-items`/`align-items`/`justify-self`/`align-self`), auto-column stretching for `justify-content`, and base-gap changes remain out of scope; non-flex/grid containers parse/serialize these properties but ignore them in layout. 14 HTML + 7 engine tests, docs and skills updated; Linux+Windows targeted CI green.

- **MXF container v1 (VC-3/DNx + PCM16 audio) (M35, branch CI 52945167217):** pure-Rust `filmcraft-mxf =0.9.0` (`default-features = false`, MIT OR Apache-2.0 notice bundled) sniffs/probes `.mxf` (media label `mxf`, width/height/FPS/frame count/duration/video+audio presence, `video_codec` `dnxhd`/`dnxhr`, audio codec `pcm`, AES3 bits=0 reported as 24-bit; descriptor dimensions validated against all VC-3 frames). Decode supports VC-3 (DNxHD/DNxHR) picture tracks end-to-end in presentation order for frame-wrapped and clip-wrapped essence, OP1a and OP-Atom, producing straight RGBA8, and PCM audio (Wave/AES3/ST331) via `read_pcm` to PCM16 mono/stereo–8 channels synced to container edit rate; strict KLV structure validation (truncated/overlapping/trailing bytes typed decode), typed errors for missing/repeated/dropped frames, invalid ranges/edit rates and dimension mismatches, unsupported picture/sound essence typed `unsupported`. Limits: 16,384 px side, 100,000 frames, 1 GiB input, 256 MiB/64M samples audio, 8 channels, 8–192 kHz, ≤1,024 tracks/1M audio chunks, ≤8 GiB decoded RGBA. Deterministic encode via `MxfWriter`: OP1a (default) VC-3 + optional PCM16 and picture-only OP-Atom; profiles `lb`/`sq`/`hq`/`hqx`/`444` mapped to cids 1274/1273/1272/1271/1270; deterministic `PackageIds::from_seed` from content/parameters (no wall clock), fixed deterministic timecode/metadata, OP1a audio padded/truncated to picture duration; OP-Atom+audio rejected; profile parsing accepts normalized names, `dnxhr*`, `r444`, numeric CID. CLI `codec mxf` (`--fps`, `--profile`, `--audio`, `--op1a`/`--op-atom`, JSON payload with profile/pattern/bytes), `codec probe`/`frames`/`convert` (MXF→WAV, `--audio` label `mxf`), `audio analyze`, capabilities (`mxf`, extension `mxf`, limits/codecs/patterns/profiles, not a render output extension); `.mxf` editor/engine assets (`video_mxf`, video/audio routing, timeline test). Runtime-generated deterministic MXF fixtures with in-memory mutations documented in fixtures README; docs/README/skills/notice updated; codec+CLI tests and Linux+Windows targeted CI green.

- **CSS `grid-auto-rows` / `grid-auto-columns` v1 (M40, branch CI 52934442537):** non-inherited `grid-auto-columns` and `grid-auto-rows` (initial `auto`, cyclic `Vec<TrackSize>`, serde default for older serialized styles, `ComputedStyle::grid_auto_columns`/`grid_auto_rows`) accept whitespace-separated track-size lists: `auto` (and compatible `min-content`/`max-content` mapped to auto), non-negative `fr`, fixed lengths/percentages (`px`, `em`, `rem`, `%`, `0`) and existing calc math like `grid-template`; `none`, `repeat()`, `minmax()`, comma lists, unknown identifiers/functions and CSS-wide keywords in values follow `grid-template` diagnostics, supported values never emit `html_unsupported_property`, errors fall back to previous declaration or `auto`, and cascade/`!important`/specificity/`var()`/forced states work. Max 10,000 track sizes per value (`accepts at most 10000 track sizes`), negative `fr` `fr values must not be negative`, malformed `expected one track size`, unsupported units `unsupported track size`. Layout: explicit template tracks keep template sizes; implicit tracks beyond the template cycle `grid-auto-columns`/`grid-auto-rows` with implicit index 0 = first track after the explicit grid (`pattern[0]`, modulo list length; empty list treated as `auto`); template-less row flow creates implicit columns via `grid-auto-columns` and template-less column flow creates implicit rows via `grid-auto-rows`; fixed px/percent, fr distribution across explicit+implicit fr tracks, intrinsic auto sizing including spans/gaps, all four auto-flow modes with CSS order, nested grids/flex and the existing grid height formula are supported; default `auto` output stays pixel-identical. Existing 10,000-track-per-axis limits/warnings remain; grid flattened positions and materialization match across CPU/GPU; semantic export adds no grid parity feature/template CSS, and existing `justify-content`/`align-content` non-application to grid tracks remains documented. HTML/engine tests (13 HTML + 6 engine), docs and skills updated; Linux+Windows targeted CI green.

- **CSS `grid-auto-flow` column and dense v1 (M40, branch CI 52909762676):** non-inherited `grid-auto-flow` (initial `row`; computed `GridAutoFlow::{Row, Column, RowDense, ColumnDense}`, serde kebab-case `row`/`column`/`row-dense`/`column-dense`, `as_str()` CSS keywords, `is_column()`/`is_dense()`) parses case-insensitive one- or two-keyword values in any order (`row`, `column`, `dense`; lone `dense` means `row dense`) and supported values never emit `html_unsupported_property`; empty/malformed/non-keyword/duplicate-direction/duplicate-dense/>2-keyword values emit `html_invalid_value`, CSS-wide keywords/functions/unknown identifiers emit `html_unsupported_value`, both falling back to previous declaration or `row`; existing cascade/`!important`/specificity/`var()`/forced states work. Row flow uses `grid-template-columns` (one `auto` column when empty) with implicit `auto` rows; column flow is symmetric using `grid-template-rows` with implicit `auto` columns, supporting fixed/percent/fr/auto tracks, gaps, spans, intrinsic auto sizing and nested grids/flex. Auto-placement follows order-modified document order: both-definite items first (overlap warns `explicit grid placement overlaps; the item is auto-placed` and falls back), partially definite items next respecting the definite axis (no-fit warnings `grid placement does not fit the definite row/column; the item is auto-placed`), fully automatic items last; sparse packing advances a monotonic row-major/column-major cursor, dense packing resets and fills the earliest available hole. Deterministic 10,000-track-per-axis limits clamp oversized templates/implicit growth (`grid has N columns/rows; limiting to 10000`) and abort placement beyond limits (`grid auto-placement aborted after 10000 rows/columns`, skipping remaining items). Removes the old `grid-auto-flow: column` fallback warning and fixes pre-existing `span <count>` grid-placement parsing; default row-sparse output stays pixel-identical; paint/materialization/z-index/order/forced/GPU parity and semantic export traversal preserved. HTML/engine tests, docs and skills updated; Linux+Windows targeted CI green.

- **DNxHD/DNxHR in QuickTime MOV v1 (M35, branch CI 52899425589):** pure-Rust `filmcraft-dnx =0.9.0` with `default-features = false` (MIT OR Apache-2.0 notice bundled) decodes and encodes deterministic DNx in `.mov` (`AVdn`/`AVdh` sample entries). Decode/probe reports `video_codec` `dnxhd` (CIDs 1235–1260), `dnxhr` (1270–1274), or `dnx`, with width/height/frame rate/frame count/duration/audio metadata; covers 8/10/12-bit, 4:2:0/4:2:2/4:4:4/RGB, field-coded, alpha and BT.709/BT.2020 streams via single-thread deterministic decode with round-to-nearest RGBA8. Encode supports profiles `lb`/`sq`/`hq` (8-bit 4:2:2), `hqx` (10-bit 4:2:2), `444` (10-bit 4:4:4 RGB), default `hq`, even width required for 4:2:2, alpha dropped opaque, `AVdn` sample entry with `fiel`/`colr`, optional PCM16 MOV audio (`sowt`/`lpcm` v2, 1–8 channels, 8000–192000 Hz, no edit lists). Limits: ≤100,000 frames, ≤16,384 px per side, ≤1 GiB movie, ≤8 GiB decoded RGBA, ≤100,000 boxes, ≤1M entries, exact CBR sample-size validation with typed decode errors for malformed/truncated/trailing input. CLI `codec dnx`, `codec probe`/`frames`/`convert`, `audio analyze`, `codec.dnx` + `dnx-mov` capabilities, `.mov` video assets in engine/CLI (render `.mov` remains ProRes 422 HQ); docs/skills/readme updated, codec+CLI tests and Linux+Windows targeted CI green.

- **JPEG 2000 decode and lossless encode v1 (M35, branch CI 52877338131):** pure-Rust `oxideav-jpeg2000 =0.0.22` with `default-features = false` (MIT notice bundled) decodes raw Annex-A J2K codestreams (`FF 4F FF 51`) and JP2/JPH files (12-byte signature box, including truncated signature prefixes for typed errors) to straight-alpha RGBA8 frame 0; reversible 5-3 and irreversible 9-7, 1–16-bit scaling, Gray/RGB/YCbCr/RGBA/palette, JP2 opacity alpha straight and premultiplied alpha un-premultiplied; strict/malformed/truncated/SIZ-mismatch/trailing inputs typed `decode`, unsupported features/limits typed `unsupported` (side <=16,384, <=64M pixels, <=512 MiB working set, <=256 MiB input/output). Deterministic lossless RGBA8 encode writes JP2 containers (default, sRGB `colr` and opacity `cdef` for four channels) or raw J2K for `.j2k`/`.j2c` targets, `.jph` is decode-only and rejected as an encode target. Probe reports JPEG 2000 metadata (`image_bits_per_channel`, `image_color_type`, `image_channels`, `image_colorspace`); CLI `probe`/`convert`/`frames`/`capabilities`, `.jp2/.j2k/.j2c/.jph` editor/engine assets (`image_jpeg2000`), offline fixtures with provenance, docs/skills updated; Linux+Windows targeted CI green.

- **CSS `order` v1 (M40, branch CI 52874395274):** non-inherited `order` (initial 0, computed signed `i32`, `ComputedStyle::order`) accepts a single `<integer>` with optional sign within `-2147483648..=2147483647`; empty/malformed/float/exponent/unit/percentage/multiple-token/out-of-range values emit `html_invalid_value`, while CSS-wide keywords (`inherit`/`initial`/`unset`/`revert`/`revert-layer`), functions and unknown identifiers emit `html_unsupported_value`; both fall back to the previous declaration or 0, and supported values never emit `html_unsupported_property`. Duplicates, specificity, `!important`, `var()` and forced states use the existing cascade. Applies only to in-flow direct children of normal `display: flex`/`display: grid` containers (out-of-flow and non-flex/grid boxes ignore it; default or explicit `order: 0` stays pixel-identical). Flex uses a stable `(order, DOM index)` sort before `flex-direction` reversal (`row-reverse`/`column-reverse` reverse the order-modified sequence) across placement, wrapping, alignment, gaps and intrinsic sizing; grid auto-placement follows order-modified document order while explicit placements keep their grid area; nested containers apply order independently. Paint/stacking keeps existing `z-index` precedence with order-modified deterministic ties; materialization emits direct child groups in order-modified order (no new warnings or parity feature), and semantic export emits computed `order` CSS only for non-zero values on flattened elements with order-modified traversal. Limits: direct in-flow flex/grid children only, no grid dense auto-flow (`dense` rejected), `grid-auto-flow: column` still falls back to row flow with warning, no subgrid. HTML/engine/CLI tests and docs/skills updated; Linux+Windows targeted CI green.

- **Raw WavPack decode-only v1 (M35, branch CI 52843068307):** pure-Rust `wavicle =0.1.0` with `default-features = false, features = ["decode"]` (MIT OR Apache-2.0 notice bundled) decodes raw lossless WavPack v5 `wvpk` block streams (versions `0x402..=0x410`) mono/stereo including false/joint stereo, 16/24/32-bit integer PCM and 32-bit float with custom sample rate via `ID_SAMPLE_RATE` to deterministic PCM16 (16-bit bit-exact, 24-bit `>>8`, 32-bit `>>16`, float scaled/rounded/clamped). Bounds: coded input <=256 MiB, <=64,000,000 interleaved PCM samples, <=1,000,000 blocks (including metadata-only blocks); rejects hybrid/lossy, DSD, `.wvc`/correction, >2 channels, pre-4.0 versions and 8-bit/other float widths as typed `Unsupported`; empty/no-audio, truncation, trailing data, bad magic/size, format/channel change, non-contiguous blocks, CRC/magnitude errors, non-finite floats and declared-sample mismatches as typed `Decode` with no panics. Probe `wavpack`/`audio_codec: wavpack` (`has_video=false`), CLI probe/convert/frames/audio analyze/master/effect/capabilities with decode-only `.wv` targets rejected typed, `codec frames` audio-only rejection, and editor/engine `.wv` asset kind `audio_wavpack`; offline deterministic fixtures with provenance/SHA-256, codec/CLI tests, docs/README/skills and third-party notice updated; Linux+Windows targeted CI green; `Cargo.lock` updated.

## [1.12.0] - 2026-12-30

### Added

- **CSS `list-style` and list markers v1 (M40, branch CI 52831378946):** inherited `list-style-type` (`none|disc|circle|square|decimal|decimal-leading-zero|lower-alpha|upper-alpha|lower-latin|upper-latin|lower-roman|upper-roman`, initial `disc`) and `list-style-position` (`inside|outside`, initial `outside`) plus the inherited `list-style` shorthand accept valid keywords with existing cascade/`!important`/specificity/`var()`/forced-state support; empty/malformed/conflicting shorthand values emit `html_invalid_value`, CSS-wide keywords/functions/unknown keywords emit `html_unsupported_value`, fall back to the previous/initial value, and supported values never emit `html_unsupported_property`. UA defaults give `ul` disc/circle/square by nesting depth and `ol` decimal; author rules override. Markers render only for block-level direct children (`li`) of normal block containers with deterministic counters (`ol start`, direct-child `li value`, forward-numbered `ol reversed` with `html_layout_fallback`), disc/circle/square U+2022/U+25E6/U+25AA, decimal/leading-zero, alpha and Roman formats with defined fallbacks, and `none` suppression. Outside markers place their right edge at `principal_left - 0.5*font_size` on the first text baseline without changing layout geometry; inside markers prepend a wrapping marker piece and propagate into the first eligible block child or a standalone marker line. Limits: 32 nested list levels, 10,000 items per parent, counters `<=1,000,000`; unsupported contexts/attributes emit `html_layout_fallback`. Appended/forced-state rendering paints markers with the `li` computed text style, color, opacity, clipping and visibility; materialization emits `{group_id}:marker` fixed-box text nodes; semantic export emits computed non-default list-style CSS and separate absolutely positioned `div[data-part="html-marker"]` elements (`html.list_style`/`html.text` approximate parity). Default/`none` output stays pixel-identical; docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.

- **Raw AC-3 / E-AC-3 decode-only v1 (M35, branch CI 52659341865):** pure-Rust `filmcraft-ac3 =0.9.0` (MIT OR Apache-2.0 notice bundled) decodes raw AC-3 (`0x0B77`, bsid 8..=10) and E-AC-3 (bsid 11..=16) elementary streams to deterministic PCM16: strict sync/frame validation, 1..=6 channels (mono-5.1, WAV/SMPTE order, no downmix), AC-3 sample rates 48/44.1/32/24/22.05/16/12/11.025/8 kHz and E-AC-3 48/44.1/32/24/22.05/16 kHz with 1/2/3/6 blocks; E-AC-3 decodes only independent primary substream 0 (dependent/further programs skipped, 7.1 decodes as 5.1 core); rejects bsid 0..=7/>16, stream type 3, AHT/enhanced coupling, and malformed/truncated/no-sync/format-change/trailing data as typed errors. Limits: coded input <=256 MiB, <=64M PCM samples, <=1M frames; no encoder, no CRC check, no dialnorm/dynamic-range compression or transient pre-noise. Probe `ac3`/`eac3`, CLI probe/convert/frames/audio analyze/master/effect/capabilities, convert to WAV/FLAC/AIFF/AIFC/CAF/MP3/Ogg/HE-AAC/M4A, decode-only `.ac3`/`.ec3` convert targets and `codec frames` rejected; editor/engine `.ac3`/`.ec3` asset kinds `audio_ac3`/`audio_eac3`; offline deterministic tone fixtures, codec/CLI tests, docs/README/skills and third-party notice updated; Linux+Windows targeted CI green; `Cargo.lock` updated.
- **JPEG XL decode-only v1 (M35, branch CI 52613910045):** pure-Rust `jxl-oxide =0.12.6` with `default-features = false` (no rayon/threads/CMS/C/FFI; MIT OR Apache-2.0 notice bundled) decodes bare JPEG XL codestreams (`ff 0a`) and JXL box containers to straight-alpha RGBA8: frame 0/first displayed frame only (later frames/timing ignored; probe `frame_count` 1 for stills and none for animated, `has_video` true, `video_codec` `jxl`), color requested as sRGB via built-in enum conversions with orientation metadata applied, grayscale/RGB expanded to opaque RGBA8, first alpha extra channel preserved straight (associated alpha un-premultiplied), extra channels after the first alpha (including spot colors) ignored, and CMYK/Black extra channel, CMS-required/ICC or unsupported colour encodings, and allocation failures mapped to typed `unsupported`; malformed/truncated/bad-box input and missing frame 0 map to typed `decode`. Bounded limits: side <=16,384 px, <=64 Mi pixels, input/output <=256 MiB, working allocations <=512 MiB via `AllocTracker`. CLI probe/convert/frames/capabilities and editor/engine `.jxl` image assets (`image_jxl`) integrated; `.jxl` convert target rejected and `codec frames --audio` rejected (decode-only); offline raw/box/grayscale/straight+associated-alpha fixtures with provenance and codec/CLI tests; docs/README/skills and third-party notice updated; Linux+Windows targeted CI green; `Cargo.lock` updated.
- **CSS `float` / `clear` v1 (M40, branch CI 52593015388):** non-inherited `float` (initial `none`, `none|left|right`) and `clear` (initial `none`, `none|left|right|both`) accept case-insensitive keywords; malformed/empty/multiple-token non-keyword values emit `html_invalid_value`, while two-keyword values, CSS-wide keywords, functions and unknown keywords (including `inline-start`/`inline-end`) emit `html_unsupported_value`, both falling back to the previous declaration or initial value, and supported values never emit `html_unsupported_property`; duplicates, specificity, `!important`, `var()` and forced states use the existing cascade. Layout v1 supports block-level boxes (`display: block`) in normal block formatting contexts inside `display: block` containers: floats leave normal flow, auto width uses deterministic `min(max-content, available)` bounded below by min-content, same-side floats stack side by side or drop below the tallest overlapping float, left and right floats coexist, in-flow line boxes shrink/shift to avoid active floats (including `<br>` line breaks), `clear` moves blocks and floats below matching preceding floats, nested block flows contain their own float context, and floats do not expand auto height. Unsupported contexts fall back to normal flow with `html_layout_fallback`: flex/grid, inline formatting contexts, out-of-flow `absolute`/`fixed`, tables/replaced elements, non-finite values, plus deterministic limits (64 floats per flow, 256 active floats across nested flows, 1,000,000 px outer dimension, 128 placement attempts per float). Default `none` stays pixel-identical; materialization uses computed layout boxes and semantic export emits computed `float`/`clear` CSS with approximate `html.float`/`html.clear` parity. Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `text-overflow: ellipsis` v1 (M40, branch CI 52565476540):** non-inherited `text-overflow` (initial `clip`) accepts case-insensitive single keyword `clip` or `ellipsis`; malformed/empty/multiple-token non-keyword values emit `html_invalid_value`, while two-keyword values, CSS-wide keywords, functions and unknown keywords emit `html_unsupported_value`, both falling back to the previous declaration or initial `clip`, and supported values never emit `html_unsupported_property`. Cascade/specificity/`!important`/duplicates/`var()`/forced states supported; layout geometry and intrinsic sizes unchanged, default/`clip` pixel-identical. Single-line LTR ellipsis applies to `Display::Block` containers with `overflow: hidden` and `white-space: nowrap|pre`: deterministic left-to-right fragment plan keeps whole fragments that fit in the content box (0.01px tolerance), trims the first overflowing fragment to the longest UTF-8 scalar-boundary prefix whose measured width plus the U+2026 ellipsis width fits, zeroes later fragments, places the ellipsis with the truncated fragment's style (`fragment.x + prefix_width`), and falls back to the longest fitting prefix without ellipsis when the ellipsis itself does not fit. Appended and forced-state rendering paints the kept prefix + U+2026 with fragment style/color/shadows/decorations clipped at the content-box right edge while preserving backgrounds/borders; skipped for `<br>`, multi-line text, nested blocks, inline-block/flex/grid/replaced elements, out-of-flow descendants, non-`hidden` overflow and wrapping white-space, and `display: none` ignored. Materialization bakes the truncated prefix + ellipsis into text nodes with re-measured width and emits `html_materialized_text_overflow_unsupported` once per truncated run; semantic export emits non-default computed `text-overflow`, trims flattened line text/width to match baked truncation, and adds approximate `html.text_overflow` parity for `ellipsis`. Limits: no RTL/bidi, multi-line ellipsis, two-value `text-overflow`, `fade`, or per-side/longhand forms. Docs/skills/warning tables and HTML/engine/CLI tests updated; Linux+Windows targeted CI green.
- **KTX2 ETC2 decode v1 (M35, branch CI 52522535587):** pure-Rust no-dependency decode-only ETC2 in KTX2 for vkFormat 147/148 (`ETC2_R8G8B8_UNORM/SRGB`, 8-byte ETC1/ETC2 RGB blocks, alpha 255, 4 bpp) and 151/152 (`ETC2_R8G8B8A8_UNORM/SRGB`, 8-byte EAC alpha + 8-byte ETC2 RGB, straight alpha, 16-byte blocks, 8 bpp): ETC1 individual/differential modes with flip/table codewords, ETC2 T/H/Planar modes, EAC alpha including multiplier 0 and clamping, partial-block cropping, SRGB raw bytes. Strict KHR_DF_MODEL_ETC2 DFD validation (4x4x1 blocks, bytesPlane0 8/16, RGB/ALPHA sample descriptors, SRGB/LINEAR), exact level byte counts/alignment/bounds/overlap/trailing-mip checks; probe `video_pixel_format` plus `image_compression: etc2|etc2a` and bits-per-pixel 4/8; CLI probe/convert/frames tests. Unsupported typed: 149/150 punchthrough, 153-156 EAC R11/R11G11, ASTC, Basis/Zstd/ZLIB supercompression, cubemaps/arrays/3D/premultiplied; KTX2 encoder remains uncompressed RGBA8. Docs/skills/README and codec/CLI tests updated; Linux+Windows targeted CI green.
- **CSS `z-index` v1 (M40, branch CI 52484248493):** non-inherited `z-index` (initial `auto`) accepts case-insensitive `auto` or a signed decimal integer in the `i32` range; floats, exponents, percentages, units, malformed/multiple-token and out-of-range values emit `html_invalid_value`, CSS-wide keywords and functions emit `html_unsupported_value`, both falling back to the previous declaration/initial `auto`, and supported values never emit `html_unsupported_property`. Cascade/specificity/`!important`/`var()`/forced states supported; `z-index` never changes layout geometry and absent/all-`auto` stays pixel-identical. Integers apply to positioned boxes (`relative`/`absolute`/`fixed`) and direct flex/grid items, creating a stacking context whose subtree paints atomically and orders participating boxes at the nearest stacking context (negative ascending below flow, then flow, then zero/positive ascending above flow, stable document/paint order ties); `auto` creates no stacking context; unpositioned non-flex/grid boxes with integer `z-index` are a paint-order no-op; existing opacity `< 1` paint groups act as local ordering boundaries. Appended rendering applies full static paint order; materialization deterministically reorders direct child element groups by the same negative/flow/non-negative key with stable ties; semantic export emits computed `z-index` for integer elements and omits `auto` with no z-index parity feature. Limits: no table cells/columns, no `isolation`/`will-change` or extra stacking contexts from transform/filter/contain, and no nested participant hoisting in materialized native nodes (render statically for full nested-context ordering). Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **Opus-in-MP4/M4A v1 (M35, branch CI 52466072857):** pure-Rust deterministic audio-only Opus-in-ISO-BMFF mux/demux for `.m4a` (`M4A `/`isom`/`mp42`) and `.mp4` (`isom`/`isom`/`mp41`) with `Opus` sample entry, exactly one version-0 big-endian `dOps` (pre-skip 120, input rate 48000, output gain 0, mapping family 0/1 with stream/coupled/mapping table), one 20 ms Opus packet per MP4 sample, `stts` 960-sample durations with trimmed final sample, 48 kHz media timescale and `mdhd` duration = pre-skip + input frames; 48 kHz PCM16 1-8 channels, library quality 0..=100 (CLI 1..=100 default 80), bounded encode/decode (256 MiB, 64M PCM samples, 1M MP4 samples), strict sample-entry/dOps/timescale/duration/table validation, rejects encryption and fragmented MP4. New re-exported APIs `encode_opus_m4a`/`encode_opus_mp4`/`decode_opus_m4a`/`decode_opus_mp4`; probe reports container `mp4`, `audio_codec: opus`, 48000 Hz, pre-skip-trimmed frames/duration; CLI `codec convert --codec opus` `.m4a`/`.mp4` with `opus-m4a`/`opus-mp4` labels, capability `opus-mp4`, decode/analyze/master/timeline/asset `.m4a` routing. Limits: audio-only mux (no video+Opus MP4, edit lists, cover-art/multi-track semantics). Docs/skills and codec/CLI tests updated; Linux+Windows CI green.
- **CSS `visibility` v1 (M40, branch CI 52458745269):** inherited `visibility` (initial `visible`) accepts `visible`/`hidden` case-insensitively with cascade, specificity, `!important`, `var()` and forced-state support; empty/malformed/multiple-token/non-identifier values emit typed `html_invalid_value`, while `collapse` and CSS-wide keywords emit `html_unsupported_value`, both falling back to the previous declaration or inherited/initial value and supported values never emitting `html_unsupported_property`. Hidden boxes keep identical layout geometry but skip their own background, gradient, borders, shadows, outline, text, decorations and text shadows; visible descendants override inherited hidden in both directions while inherited-hidden descendants stay unpainted, and hidden boxes still pass opacity groups/transforms to visible descendants. Appended rendering skips hidden paint; materialization creates hidden element groups, skips hidden own backgrounds/borders/outlines and hidden text nodes while placing visible descendants at laid-out positions and suppressing hidden background-image/box-shadow/text-shadow warnings; semantic export emits computed `visibility` on every flattened element and text line without adding a visibility parity feature. Limits: `collapse` unsupported, no table-collapse/grid visibility grouping. Docs/skills and HTML/engine tests updated; Linux+Windows targeted CI green.
- **CSS `inset` shorthand v1 (M40, branch CI 52424276739):** `inset` expands one-to-four-value syntax to `top`/`right`/`bottom`/`left` exactly like margin/padding (1 all sides, 2 vertical/horizontal, 3 top/horizontal/bottom, 4 top/right/bottom/left), accepting `auto` and the same px/em/rem/% /`calc()`/`min()`/`max()`/`clamp()` values as the longhands; too many components, malformed expressions, unitless non-zero values and CSS-wide keywords emit typed `html_invalid_value`/`html_unsupported_value` diagnostics with fallback to the previous declaration. Cascade order, later/earlier longhand overrides, `!important`, specificity, relative/absolute positioning layout, percentage resolution, forced states, flex/grid/inline-block intrinsic sizing, materialization and semantic export behave like the longhands; unused output is pixel-identical. Docs/skills updated (removed from unsupported limits); HTML/engine tests cover expansion, math/percentage/auto, diagnostics, cascade and rendering/semantic parity. Linux+Windows targeted CI green.
- **Apple PICT image codec v1 (M35, branch CI 52427288880):** pure-Rust no-dependency decoder/encoder for QuickDraw PICT (`.pict`/`.pct`): accepts 512-byte-padded, 4-byte `PICT`-prefixed and trimmed big-endian records; validates `picSize`/`picFrame` (16,384 px side / 64 Mi pixels / 256 MiB bounds); v2 `0011 02FF 0C00` + 24-byte `HeaderOp` (`0xFFFE`/`0xFFFF`) word-aligned opcodes and v1 `11 01` (plus padded `00 11 01`) byte-aligned opcodes; NOP, Clip, Version, HeaderOp, Short/LongComment, EndOfPicture, BitsRect/Rgn, PackBitsRect/Rgn, DirectBitsRect/Rgn; white opaque RGBA8 canvas with `picFrame` clipping, srcRect crop, dstRect nearest-neighbor placement and persistent/transient QuickDraw region masks; 1-bit BitMap, indexed 1/2/4/8-bit PixMaps with RGB16 ColorTables (<=256 entries), DirectBits 16/24/32-bit packTypes 0/1/2/3/4 (raw RGB555/XRGB/ARGB/24-bit RGB, PackBits16, planar PackBits RGB/ARGB); strict rowBytes/RLE/region/table/truncation/trailing/missing-EndOfPicture validation; JPEG/QuickTime/text/font/vector/pattern opcodes typed unsupported. Deterministic encoder writes 512-byte-padded PICT v2 `DirectBitsRect` 32-bit packType 4 planar PackBits RGB (rowBytes max(4*width,8), width <= 4095, 72 dpi extended HeaderOp, alpha dropped opaque). Probe reports `pict` with bits/channels/color type/compression; CLI convert/probe/frames/capabilities and engine `.pict`/`.pct` assets (`image_pict`) added; docs/codecs/docs/editor-cli/skills and codec/CLI tests updated. Linux+Windows targeted CI green.

- **CSS vertical-align v1 (M40, branch CI 52410388848):** non-inherited `vertical-align` (initial `baseline`) accepts keywords `baseline`/`middle`/`top`/`bottom`/`text-top`/`text-bottom`/`sub`/`super` and a single signed `px`/`em`/`rem`/`%` offset or `calc()`/`min()`/`max()`/`clamp()` expression; percentage components resolve during layout against the declaring element's own computed `line-height` in pixels, negative offsets are allowed. Empty/malformed/multiple-token/unitless non-zero values emit `html_invalid_value`; unknown keywords (including CSS-wide `inherit`/`initial`/`unset`), unsupported units and non-math functions emit `html_unsupported_value`; both fall back to the previous declaration or `baseline`, and supported values never emit `html_unsupported_property`. Offsets accumulate from the owner and inline ancestors, nearest non-baseline keyword wins. Inline layout shifts text pieces, inline fragments and inline-block margin boxes and expands affected line boxes deterministically (`sub` +0.2em down, `super` up 0.4em of owner font-size, `middle` baseline +0.25em of parent font-size, `text-top`/`text-bottom` baseline -0.8em/+0.2em of parent font-size, `top`/`bottom` at expanded line edges ignoring offsets; expansion shifts non-top/bottom content together). Interacts with `line-height`, wrapping, `<br>` lines, `text-indent`, `text-align` including justify, white-space modes, decorations/text shadows, nested inline runs, forced states and inline-block/flex/grid intrinsic sizing; baseline/default/unset output stays pixel-identical. Limits: table-cell alignment, writing modes and RTL alignment are outside v1; intrinsic-height estimates assume one expanded line per text factor. Materialized scene nodes bake shifted placement/expanded line boxes but emit typed `html_materialized_vertical_align_unsupported` for any non-baseline computed value; semantic export adds approximate `html.vertical_align` parity. Docs/skills/warning tables/tests updated; Linux+Windows targeted CI green.

- **CSS `min()`/`max()`/`clamp()` math functions v1 (M40, branch CI 51956713631):** case-insensitive `calc()`, `min()`, `max()` and `clamp()` with nested math functions/parentheses, unary `+`/`-`, binary `+`/`-`/`*`/`/` and `px`/`%`/`em`/`rem`/`vw`/`vh` or unitless operands where valid. `min()`/`max()` take one or more arguments and `clamp()` exactly three; all arguments must be all lengths or all numbers. `vw`/`vh` resolve against the HTML viewport, `em`/`rem` against font context, and length+percentage expressions resolve deterministically in layout against each property's base. Collapsible expressions collapse to `Px`/`Percent`/`Calc`; remaining layout-dependent length expressions defer as `Dimension::Math`. Works across the calc() property set, layout/intrinsics/flex/grid/inline-block sizing, rendering, forced states, materialization and semantic export with typed `html_invalid_value`/`html_unsupported_value` diagnostics and fallback for wrong argument counts/types, malformed expressions, division by zero, overflow and unsupported functions/units; nesting remains bounded (64 math levels, 72 CSS component levels). Limits: no `env()`, `attr()`, trig/advanced math, other units, plain `vw`/`vh` outside math functions, `inset` shorthand, or math functions in colors/shadows/gradients/opacity/flex-grow/flex-shrink or unsupported properties. Docs/skills/tests updated; Linux+Windows targeted CI green.

- **CSS text-align: justify v1 (M40, branch CI 51916908689):** block containers whose computed `text-align` is `justify` distribute the positive leftover width of each non-final soft-wrapped line of an inline formatting run equally across justifiable collapsed U+0020 word-separator gaps. Eligible gaps are collapsed spaces between text pieces (`normal`/`nowrap`/`pre-line`); preserved whitespace (`pre`/`pre-wrap`/`break-spaces`), tab-expanded spaces, inline padding/margin/borders and atomic inline boxes are not eligible. The final line, lines ended by `<br>` or preserved newlines, single-word/non-wrapping/overflowing lines and lines with non-positive leftover stay left-aligned. Justification resolves within the `text-indent`-adjusted first-line box, interacts with `letter-spacing`/`word-spacing`, wrapping, `overflow-wrap`/`word-break`, inline runs/nested fragments, `text-transform`, forced states and flex/grid/inline-block intrinsic sizing (intrinsic sizes unchanged); non-justify output stays pixel-identical. Appended HTML rendering paints per-fragment justified glyph offsets deterministically including text shadows and text-decoration propagation. Materialized text nodes keep baked fragment placement/expanded line boxes but omit internal expansion with typed `html_materialized_justify_unsupported`; semantic export emits `text-align: justify` on flattened lines with approximate `html.text_align_justify` parity. Docs/skills/warning tables/tests updated; Linux+Windows targeted CI green.

- **CSS text-indent v1 (M40, branch CI 51874596429):** inherited `text-indent` with the same syntax, calc context and typed diagnostics/fallback as letter/word-spacing (initial/normal 0px, signed px/em/rem and absolute-unit `calc()`; percentages/malformed values typed `html_invalid_value`, unsupported keywords/units typed `html_unsupported_value`). Applies as a start-edge first-line margin to each inline formatting run of a normal-flow block container: first line starts at content left + indent and wraps within `max(0, width - indent)`, later lines use full width, negative values shift left and widen the first line; alignment resolves inside the indented first-line box (`justify` still lays out as `left`). Flows through white-space modes, overflow-wrap/word-break, inline inheritance/overrides, forced states and flex/grid/inline-block intrinsic sizing; default/0px rendering stays pixel-identical. Static HTML rendering applies the indent, materialized text nodes bake it into geometry (non-zero effective block-container indents emit `html_materialized_text_indent_unsupported`), semantic export emits computed text-indent on flattened lines with approximate `html.text_indent` parity. Limits: left/start-edge only (no RTL), percentages unsupported, out-of-flow descendants split inline runs and restart first-line indentation. Docs/skills/tests updated; merge-verification CI 51880769240 Linux+Windows green.

- **CSS word-spacing v1 (M40, branch CI 51847976156):** inherited
  `word-spacing` (`normal`/0px initial, signed px/em/rem and absolute-unit
  `calc()`, typed diagnostics/fallback) applies U+0020 word separators across
  wrapping, alignment, white-space modes, intrinsic widths, inline
  formatting, flex/grid and forced states while default/0px rendering stays
  pixel-identical; tabs, `<br>` breaks and NBSP are not expanded. Static
  rendering paints spacing; semantic export emits `word-spacing` with
  approximate `html.word_spacing` parity; materialized text runs cannot paint
  spacing and emit one `html_materialized_word_spacing_unsupported` warning
  per affected run. Limits: no inherit/initial/unset keywords, percentages or
  text-indent. HTML/engine tests, docs, skills and warning tables updated.

- **Bounded WMF/EMF raster codecs (M35, branch CI 51848276189):** pure-Rust
  no-dependency strict little-endian Enhanced Metafile (`.emf`) and Windows
  Metafile (`.wmf`) decoders/encoders with validated headers/records/EOF and
  a bounded raster subset (SRCCOPY, identity transform, 1/4/8/16/24/32-bit
  BI_RGB/BI_BITFIELDS DIBs, nearest-neighbor scaling/mirroring/clipping)
  composited onto opaque white RGBA8; deterministic Extension2 +
  EMR_STRETCHDIBITS + EOF and placeable + standard + META_STRETCHDIB + EOF
  encoders dropping alpha. Other records/ROPs/transforms/blends/compressed
  DIBs typed unsupported, malformed typed decode; bounds 16,384 px side /
  64 Mi pixels / 256 MiB. Probe `emf`/`wmf` metadata, CLI convert/probe/frames/
  capabilities, engine assets `.emf`/`.wmf` (`image_emf`/`image_wmf`), docs and
  skills updated. Limits: raster subset only (no vector/text playback).

- **BC6H and BC7 decode for DDS/KTX2 (M35, branch CI 51834814161):**
  pure-Rust no-dependency deterministic block decoders: BC7 modes 0-7
  (P-bits, rotation, index selection, 1-3 subsets, anchor fixup, straight
  alpha, reserved mode transparent black) and BC6H all 14 endpoint modes
  (UF16/SF16, 32 partitions, 3/4-bit indices, reserved mode opaque black,
  clipped linear-to-sRGB RGBA8). DDS DX10 formats 95/96/98/99 and KTX2
  vkFormat 143-146 with validated BC6H/BC7 DFD models, alignment,
  partial-block cropping and SRGB; probe labels/image_compression; encoder
  stays uncompressed RGBA8. Limits: no BC6H/BC7 encode, ETC/ASTC/Basis/Zstd
  or other supercompression, cubemaps/arrays/3D/premultiplied/mipmaps.
  Docs/skills/tests updated; bcdec attribution recorded.

- **ALAC and ALAC-in-MP4/M4A codec (M35, branch CI 51795046298):**
  pure-Rust deterministic bounded ALAC decoder/encoder (mono/stereo 16/24-bit
  8-192 kHz, canonical ALACSpecificConfig/magic-cookie validation, SCE/CPE
  elements, adaptive LPC predictors, Rice/escape residual coding, zero runs,
  stereo decorrelation, END tag) and ISO-BMFF audio-only `.m4a`/`.mp4`
  mux/demux with `alac` sample entry + magic cookie, deterministic frame
  choice, probe `audio_codec: alac`, `codec convert --codec alac`, `codec alac`
  WAV<->M4A/MP4, audio analyze/master/effect, timeline and asset import,
  bounded 256 MiB/32M samples, typed malformed/unsupported errors and
  encrypted/unsupported sample-entry rejection. Docs/skills/tests updated.

- **CSS letter-spacing v1 (M40, branch CI 51793519261):** inherited
  `letter-spacing` (`normal`/0px initial, signed px/em/rem and absolute calc,
  typed diagnostics/fallback) now affects glyph advances, wrapping,
  white-space/tabs, alignment, intrinsic widths, inline formatting and forced
  states while default rendering stays pixel-identical; materialization maps
  to native text letter_spacing and semantic export emits computed values with
  approximate `html.letter_spacing` parity. Limits: no inherit/initial/unset
  keywords, percentages, word-spacing or text-indent; justify acts as left.
  HTML/engine tests, docs and skills updated.

- **CSS text-decoration v1 (M40, branch CI 51729916307):** HTML/CSS now
  supports non-inherited `text-decoration-line`/`-color`/`-style`/`-thickness`
  and `text-underline-offset` plus the `text-decoration` shorthand with reset
  rules, `currentColor`, and typed diagnostics/fallback. Decorations propagate
  visually to in-flow inline/block descendants (stopping at out-of-flow,
  inline-block, flex and grid), paint per laid-out text line
  underline/overline/line-through from metrics/offset/thickness across
  combinations, wrapping and forced states without changing layout/bounds;
  default rendering stays pixel-identical. Semantic export emits CSS with
  approximate parity; materialization uses native fill rects with CPU/GPU
  parity; bounded to 16 active decorations per text run with layout fallback.
  Limits: solid style only (dashed/dotted/double/wavy and from-font/blink
  unsupported typed), semantic export flattens propagated decorations to the
  innermost style, and materialized decorations omit warning-only patterns.
  Docs/skills/tests updated.

- **CSS outline v1 (M40, branch CI 51715159153):** HTML/CSS now supports
  non-inherited outline-color/style/width/offset and outline shorthand
  (resets color/style/width, preserves offset), solid/dashed/dotted/none/hidden
  styles with deterministic border-matching dash/dot patterns and 256-segment
  cap warning, thin/medium/thick/length/calc widths, negative offsets, painting
  outside border box above borders/content/shadows/descendants without
  affecting layout, rounded/square geometry approximation, forced states,
  materialization (solid stroked rect; zero-radius patterns fill rects; rounded
  patterns warning), and semantic export CSS/approximate parity. Limits:
  auto/invert styles unsupported typed, no percentage widths/offsets, rounded
  uses uniform top-left circle approximation. Docs/skills/tests updated.

- **CSS background origin/clip/repeat v2 (M40, branch CI 51701907470):**
  HTML/CSS now supports non-inherited `background-origin`/`background-clip`
  (border/padding/content boxes, rounded border-box clips, shorthand box
  keywords/reset rules) and full two-value `background-repeat` with
  `repeat`/`no-repeat`/`space`/`round` (deterministic equal-gap space layout,
  nearest-away-from-zero round tile resizing with min-extent guard and
  256-tile cap warning) plus legacy repeat-x/y; semantic export emits all three
  properties with updated approximate parity, defaults stay pixel-identical,
  docs/skills/tests updated.

- **CSS background placement v1 (M40, branch CI 51685701033):** HTML/CSS now
  supports non-inherited `background-position` (keywords/lengths/%/calc,
  1/2/3/4-value edge syntax), `background-size` (auto/cover/contain/lengths),
  and `background-repeat` (repeat/repeat-x/repeat-y/no-repeat) for supported
  gradient backgrounds, with padding-box positioning, border-box rounded
  clipping, CSS percentage placement, deterministic 256-tile cap warning,
  shorthand `/ size` support, forced states, semantic export CSS/approximate
  parity, and byte-identical default rendering. Limits: space/round/two-value
  repeat and background-origin/clip longhands unsupported; materialized HTML
  still cannot paint gradient placement. Docs/skills/tests updated.

- **Cineon image codec (M35, branch CI 51677602850):** pure-Rust bounded
  `.cin` decode for strict big-endian 1024-byte header magic `0x802A5FD7`,
  orientation 0 3-channel 10-bit RGB packing 5 (3 BE 10-bit samples per 32-bit
  word, bits 1..0 ignored) with padded row/EOL/EIA validation and strict
  truncation/trailing/offset errors; scaling to opaque RGBA8 without log-to-
  linear conversion; deterministic big-endian V4.5 offset-2048 10-bit RGB
  encoder (alpha dropped opaque). Wired through probe/convert/frames/
  capabilities, `.cin` engine asset `image_cineon`, docs/skills/tests. Limits:
  bounds 16,384/64M/256 MiB; other depths/channels/packing/interleave/sign/
  sense/orientation, multi-image, alpha encode and log conversion unsupported.

- **DPX image codec (M35, branch CI 51660867715):** pure-Rust bounded `.dpx`
  decode for big-endian SDPX/little-endian XPDS V1.0/V2.0 with strict 768/640
  headers, single-element orientation 0 descriptors Luma/RGB/RGBA/ABGR,
  8/10/16-bit (10-bit packed + fill Methods A/B) to opaque/straight-alpha RGBA8
  with round-to-nearest scaling and strict offset/padding/truncation/trailing
  errors; deterministic big-endian SDPX V2.0 10-bit RGB fill Method A raw
  encoder (2048-byte prefix, alpha dropped). Wired through probe/convert/
  frames/capabilities, `.dpx` engine asset (`image_dpx`), docs/skills/tests.
  Limits: bounds 16,384/64M/256 MiB; no Cineon/log conversion, multi-element/
  subimages, RLE, YCbCr, planar, alpha encode or animation.

- **CSS inset box-shadow v1 (M40, branch CI 51645907165):** HTML/CSS now
  paints `box-shadow ... inset` (and mixed/multiple lists) above background
  and below borders/content clipped to the border box with offset/spread/blur
  semantics, deterministic 3-pass blur (clamp 128 px warning), first-shadow-
  on-top linear-light compositing, rounded outer clipping approximation and
  forced-state support; `html_box_shadow_inset` warning now only for rounded
  approximation. Semantic export emits inset shadows with approximate parity;
  outer box-shadow path remains byte-identical; materialization still warns.
  Docs/skills/tests updated.

- **CSS border styles v1 (M40, branch CI 51636154931):** HTML/CSS now supports
  per-side border styles/widths/colors and border shorthands with
  solid/dashed/dotted/none/hidden, CSS initial medium width 3px and
  `currentColor` initial border color. Deterministic dashed (3w dash + w gap)
  and dotted (w square + w gap) patterns, per-side painting, 256-segment cap
  with scaled period + warning, rounded mixed-style clipping + warning, forced
  states, materialization (uniform solid as one stroked rect; zero-radius
  per-side/pattern as fill rects; rounded pattern unsupported warning), and
  semantic export per-side CSS with approximate parity metadata. Uniform solid
  borders remain pixel-identical. Docs/skills/tests updated.

- **XWD image codec (M35, branch CI 51569552123):** pure-Rust `.xwd` decode
  for strict v7 headers (LE/BE by byte_order), ZPixmap 1/8/16/24/32-bit
  truecolor masks, indexed PseudoColor/StaticColor palettes, StaticGray/
  GrayScale ramps, XYBitmap and XYPixmap planes with strict header/table/
  stride/trailing validation and typed errors; deterministic LE ZPixmap 32bpp
  truecolor encode (alpha opaque). Wired via probe/convert/frames/capabilities
  and `.xwd` engine asset (`image_xwd`); docs/skills/tests updated. Limits:
  bounds 16,384/64M/256 MiB; DirectColor/unsupported bpp/formats typed
  unsupported; encode truecolor only; no alpha/animation.

- **CSS calc() v1 (M40, branch CI 51522633490):** HTML/CSS parser/evaluator
  supports nested calc() with + - * / precedence, parentheses, unary signs,
  px/%/em/rem/vw/vh/unitless values, var() substitution and mixed
  length-percentage resolution across width/height/min/max, margin/padding,
  insets, font-size/line-height/font shorthand, border-radius, gap/flex-basis/
  flex basis, translate transforms, border widths and grid track sizes in
  cascade/layout/intrinsic sizing/rendering/materialization/semantic export.
  Typed contextual diagnostics for malformed/unsupported/overflow/divide-by-
  zero with fallback. Limits: no min/max/clamp/env/attr or extra units, no
  calc in colors/shadows/gradients/opacity/flex-grow/shrink/unlisted
  properties; UAX #14/CJK/bidi line-breaking limits remain. Docs/skills/tests
  updated.

- **Audio-reactive animation v1 (M38, branch CI 51503871518):**
  `ninocut audio react` analyzes a project asset or session-contained audio
  source deterministically (per-frame Hann window + radix-2 FFT; rms/peak/
  low/mid/high/band:0..7/onset features, range-max normalization, one-pole
  smoothing, threshold gate, linear/ease-in/ease-out/exponential curves) and
  bakes normal editable animation keyframes for allowlisted node targets
  (opacity, rotation/scale/position components, text font_size/letter_spacing,
  corner_radius, stroke.width, scalar effect parameters), with clip selection,
  `--replace`, `--dry-run`, atomic save/notification/rollback and
  `ninocut.audio.react/v1` report/schema (`schemas/audio-react.schema.json`).
  Limits: baked keyframes (re-bake after audio changes, no live modifier), no
  timeline mixing, FFT/energy/onset heuristics not beat detection, bounded
  frame/key/FFT caps. Docs/skills/tests/capabilities updated.

- **DDS BC4 and KTX2 BC1/BC3/BC4/BC5 decode (M35, branch CI 51484550755):**
  DDS decodes legacy `ATI1`/`BC4U` and DX10 `BC4_UNORM` single-channel blocks;
  KTX2 decodes 2D single-face level-0 BC1_RGB/BC1_RGBA/BC3/BC4/BC5 UNORM/SRGB
  blocks with spec DFD/block-size/alignment/level-index/payload validation and
  partial-block cropping, reusing shared DDS block decoders. Probe reports
  `video_pixel_format`/`image_compression`; signed/SNORM, BC6H/BC7/ETC/ASTC,
  Basis/Zstd/ZLIB supercompression, cubemaps/arrays/3D/premultiplied and
  block-compressed encoding remain typed unsupported. Docs/skills/tests updated.

- **SGI RGB image codec (M35, branch CI 51474856492):** pure-Rust bounded
  `.sgi`/`.rgb`/`.bw`/`.rgba` decode for 512-byte BE header magic `0x01DA`,
  verbatim planar and RLE STARTTAB/LENGTHTAB rows, 8-bit bpc, 1–4 channels
  (opaque grayscale, grayscale+alpha, opaque RGB, straight RGBA), bottom-to-top
  no-padding rows, strict header/table/offset/packet validation and typed
  errors; deterministic verbatim 24-bit RGB planar encode (alpha dropped).
  Wired through probe/convert/frames/capabilities, engine asset `image_sgi`,
  docs/skills/tests. Limits: 8-bit only, no colormap modes/animation, encode
  RGB verbatim only.

- **Sun Raster image codec (M35, branch CI 51464040170):** pure-Rust `.ras`/
  `.sun` decode for RT_OLD/RT_STANDARD BGR and RT_FORMAT_RGB raw formats,
  RT_BYTE_ENCODED RLE, depth 1/8/24/32 with none or equal-RGB colormap planes,
  strict header/RLE/padding/trailing validation and typed errors; deterministic
  RT_STANDARD 24-bit BGR raw encode (alpha dropped opaque). Wired through codec
  probe/convert/frames, capabilities/help, `.ras`/`.sun` engine asset
  (`image_sunraster`), docs/skills/tests. Limits: no 4-bit/multi-image/RLE-
  indexed/32-bit encode, maptype 2 and truecolor colormaps unsupported, 32-bit
  pad not alpha.

- **PCX image codec (M35, branch CI 51456305261):** pure-Rust bounded
  encode/decode with header versions 0/2/3/4/5, raw/RLE row encoding, indexed
  1/2/4-bit plane layouts and 8-bit 256-color VGA palette, 8-bit RGB/RGBA
  layouts, strict palette/RLE/trailing validation and deterministic PCX v5
  24-bit RGB encode (alpha dropped opaque). Wired through codec probe/convert/
  frames, capabilities/help, `.pcx` engine asset (`image_pcx`), docs/skills/
  tests. Limits: bounds 16,384 side/64M pixels/256 MiB I/O; unsupported
  layouts/bpp typed unsupported; no alpha-preserving encode.

- **HTML text-flow enhancements (M40, branch CI 51439711629):**
  HTML/CSS now supports inherited `overflow-wrap: normal|break-word|anywhere`
  (`word-wrap` alias) and `word-break: normal|break-all|keep-all`, including
  long-word breaking across layout, intrinsic flex/grid/inline-block sizing,
  rendered/materialized/forced-state HTML and semantic export, with
  deterministic UTF-8 scalar-safe breaks. Added `white-space: break-spaces`
  (documented approximation) and UA default `<pre>` `white-space: pre`
  (author-overridable). Invalid values report typed CSS diagnostics; supported
  properties no longer emit unsupported-property warnings. Limits: no full
  UAX #14/CJK/bidi line-breaking; `keep-all` behaves like `normal` in this
  subset. Docs/skills/tests updated.

- **Automatic video variations v1 (M39, branch CI 51426005471):**
  `ninocut project template vary --axis SLOT ... [--count N] [--seed S]
  [--out-dir DIR] [--dry-run] [--json]` generates deterministic unique
  combinations from template slot enum/one_of or boolean choices using
  SplitMix64 Fisher-Yates, validates each variant in memory via shared template
  staging (keeping invalid variants with errors/diagnostics and summary counts)
  without mutating the master project, and optionally writes atomic
  session-contained `variant-0001.json`/`variants.json` manifests via
  `--out-dir`. No timestamps; dry-run writes nothing; typed option/path/
  containment errors. Limits: slot-axis variations only, no project resolution/
  fps/timing axes and no automatic batch rendering/preview/apply yet. Docs/
  skills/capabilities/tests updated.

- **Slot-based project templates v1 (M39, branch CI 51393215999):**
  `.ninocut/template.json` (`ninocut.template/v1`, `schemas/template.schema.json`)
  defines bounded typed slots (`text|color|image|video|number|boolean` with
  defaults/required/ranges/enums/max length) bound to allowlisted node
  properties and locked nodes/properties. CLI `project template validate`,
  `show`, and `apply --values FILE [--dry-run]` validate values/resulting
  project, reject locked edits with typed `invalid_state` (`template_locked`),
  report visibility impact and unanimated text-fit/overflow diagnostics
  (warning-only), and apply atomically with rollback/idempotent changed:false/
  stale-revision checks. Lock guards also apply to patch apply and direct node
  mutations; invalid/unsafe templates fail closed. Context/doctor include
  bounded template summary/diagnostics; docs/skills/schema/tests/capabilities
  updated. Limits: project-local manifest only (no marketplace/placeholders/
  loops/auto-resize); some low-level commands remain outside the lock guard
  surface as documented.

- **Motion-design quality checks v1 (M39, branch CI 51371536415):**
  `ninocut project qa [--project FILE] [--frame-range START:END] [--step N]
  [--min-text-hold-frames N] [--max-issues N] [--crowd-threshold N] [--json]`
  (`ninocut.motion.qa/v1`, `schemas/motion-qa.schema.json`) performs
  deterministic read-only analytic QA over sampled frames with aggregated
  frame-range issues/fix suggestions for offscreen/clipped content, safe-area
  violations, overlaps (with container/ancestor/precomp/matte exclusions),
  short text holds, crowd of moving elements, judder, analytic flash proxy,
  and solid-background low contrast; pin validation is reported
  not_applicable when no perspective model exists. Single-pass
  `evaluate_scene_at_frame` added; typed option errors/caps/limits documented
  (analytic heuristics, not pixel-render/OCR/optical flow). Docs/skills/schema/
  capabilities/tests updated.

- **Native motion blur engine v1 (M38, branch CI 51309597521, ADR 0044):**
  additive scene `motion_blur` settings (`enabled`, `shutter_angle_degrees`
  0..=360, `samples` 1..=32) and per-node `motion_blur` opt-out, plus CLI
  `--motion-blur`/`--no-motion-blur`, `--shutter-angle`,
  `--motion-blur-samples` on `render start`/`capture`/`inspect` (CLI > scene >
  default, typed bounds, dry-run effective settings, split forwarding). Exact
  rational subframe times accumulate deterministic linear-premultiplied
  RGBA16F frames then sRGB encode; disabled/shutter-0/samples-1 remain
  byte-identical; cache keys/dirty fallback updated; CPU/GPU parity and tests/
  schemas/ADR/docs/skills updated. Limits: temporal accumulation only (no
  per-pixel motion vectors or isolated per-layer pixel blur), overlays/video
  sources hold at integer playhead, plugins run once per subframe, max 32
  subframes.

- **Project packaging / collect media (M38, branch CI 51286788819):**
  `ninocut project collect --output FILE.ncpkg [--project FILE]` builds a
  deterministic `.ncpkg` ZIP (`ninocut.project-package/v1`,
  `schemas/project-package.schema.json`) containing exact project.json bytes,
  referenced assets, resolved used user fonts, installed referenced plugin
  metadata/wasm, optional `.ninocut/agent.json`, and a sorted manifest with
  hashes/dependencies/skipped/unresolved/limits. Fixed ZIP timestamps/order,
  atomic temp/fsync/readback/rename, session-contained `.ncpkg` output, typed
  errors and no partial files. Limits: collect-only (no restore command),
  bounded entry/size caps; system/bundled fonts never bundled; only installed
  plugin binaries included. Capabilities/help/docs/skills/schema/tests updated.

- **HTML frame export adjustment-layer raster fallback (M40, branch CI
  51271781597):** effective adjustment layers now rasterize the affected
  lower-sibling block with the real renderer/backend/plugins into a
  deterministic alpha-cropped embedded PNG scope tile carried by the last
  adjustment node instead of exporting `adjustment: unsupported`/empty wrapper.
  Adjustment metadata keeps `adjustment: true` with `adjustment:
  raster_fallback`, baked siblings keep addressable metadata-only wrappers
  with `adjustment_scope: raster_fallback`, later unaffected siblings remain
  normal DOM/CSS/tiles, no-op leading adjustments add no tile, and the stale
  `adjustment_html_export_unsupported` warning is removed. Schema/docs/skills/
  ADR 0014/0040/tests updated; browser sRGB compositing of semi-transparent
  tiles remains approximate and baked blocks trade DOM editability for pixel
  fidelity.

- **CSS white-space modes (M40, branch CI 51263020735):** HTML/CSS now
  supports inherited `white-space: normal|nowrap|pre|pre-wrap|pre-line` across
  layout measurement, intrinsic flex/grid/inline-block sizing, appended
  rendering, forced states, materialized HTML text/metrics, and HTML-frame
  semantic export. Tabs expand deterministically to 8-space stops; invalid/
  unsupported values (`break-spaces`) report typed CSS diagnostics and
  supported values no longer emit `html_unsupported_property`. Docs/skills/
  tests updated.

- **Agent workflow engine (M37, branch CI 51216534420, ADR 0043):**
  `ninocut workflow validate|run|status|resume` with strict bounded
  `ninocut.workflow/v1` definitions (`schemas/workflow.schema.json`), dependency
  DAG validation, deterministic topological execution, bounded immediate retries,
  stop-on-failure, atomic per-attempt checkpoints at
  `<project>/.ninocut/workflows/<run_id>.json`
  (`schemas/workflow-checkpoint.schema.json`), and resume that verifies workflow
  hash/project binding and skips succeeded steps. Executes allowlisted real
  NinoCut CLI operations via explicit argv (no shell/PATH lookup), with typed
  errors/capabilities/help/docs/skills/ADR 0043/tests. Limits: allowlisted ops
  only, no input substitution/piping/conditionals/loops/timeouts/wall-clock
  backoff/OS lock/cross-machine sync.

- **Project memory and agent instructions (M37, branch CI 51193144806):**
  per-project `.ninocut/agent.json` (`ninocut.agent/v1`,
  `schemas/agent-memory.schema.json`) storing bounded advisory style, target,
  resolution, fps, rules, and preferred_plugins with strict typed validation,
  canonical deterministic JSON, and raw-byte SHA-256 revision. CLI
  `project memory show --json` (read-only, never writes) and `project memory
  set --file FILE --json` (session-contained input, atomic unique-temp save
  with fsync/readback, symlink/escape rejection, idempotent changed:false);
  `project context` includes bounded memory section/errors and `project doctor`
  reports malformed/unsafe memory plus plugin/resolution/fps advisories.
  Advisory metadata only (not enforced by render); capabilities/help/docs/
  skills/schema/tests updated.

- **Live agent event stream (M37, branch CI 51168473070):**
  `ninocut events [--follow] [--project FILE] [--inspect FILE]...
  [--evidence PATH]... [--interval-ms MS] [--max-events N] [--since N]
  [--json]` with deterministic `ninocut.event/v1` records
  (`schemas/event.schema.json`, monotonic sequence, no wall-clock timestamps)
  sourced from real local project/session changes, loopback daemon render job
  status, saved inspect reports/warnings/feedback issues, and evidence
  manifests. Snapshot mode returns one deterministic CLI envelope; `--follow`
  streams compact event records one per line with silent baseline, clean
  bounded termination, typed startup errors, and documented polling/caps
  limits. Capabilities/help/docs/skills/tests updated.

- **Visual feedback API (M37, branch CI 51123692103):**
  `inspect --frame N --feedback [--json]` adds `data.feedback`
  (`ninocut.inspect.feedback/v1`, `schemas/feedback.schema.json`) with frame
  metadata, evidence `frame.png` link or bounded inline PNG thumbnail,
  deterministic per-node evaluated/clipped bounds and visibility, overlap/
  text-overflow/offscreen/safe-area/invisible/zero-size/missing-content/
  missing-asset issue records with `suggested_actions`, deterministic overlap
  pairs, and optional `--evidence` feedback crops. Read-only, deterministic
  and bounded; existing inspect output unchanged without `--feedback`.
  Heuristic geometric/text-metric single-frame feedback only (no OCR/semantic
  or temporal analysis); docs/skills/schema/capabilities/tests updated.

- **Atomic project patches (M37, branch CI 51086151369):**
  `ninocut project patch apply <FILE> [--dry-run] [--expected-revision REV]`
  with `ninocut.patch/v1` schema (`schemas/patch.schema.json`), bounded
  4 MiB/1000 ops, `node.update/create/delete/reparent`, strict unknown-field/
  op errors, per-op validation and deterministic conflict detection with
  typed error context, dry-run ordered diff without writes, atomic save with
  single notification and rollback, and optional raw project JSON SHA-256
  expected-revision check (typed stale_revision on mismatch). Result schema
  `ninocut.patch.result/v1`; capabilities/help/docs/skills/tests updated.
  Limits: no three-way merge or OS file lock; static structural validation.

- **Semantic node tags and queries (M37, branch CI 51062578753):**
  additive `Node.tags` (default empty, omitted from JSON when empty so old
  scenes/hashes are unchanged), canonical lowercase tags with dotted
  relationships (`hero`, `title`, `camera.primary`), bounded to 32 tags/node
  and 64 chars/tag with typed validation errors. CLI `node create`/`update`
  supports repeatable `--tag` and `--clear-tags`; `node query` adds `--tag`
  (exact, repeatable AND) and `--tag-prefix` (segment-boundary prefix),
  composing with existing preorder filters; tags exposed in node/context
  outputs, schemas, capabilities/help/docs/skills/tests.

- **Project doctor command (M37, branch CI 50955535464):**
  `ninocut project doctor [--project FILE] [--apply-safe]` returns a bounded
  deterministic static report (`ninocut.project.doctor/v1`) with stable issue
  codes/severities/suggested actions and summary counts, reusing shared
  validate/context diagnostics plus scene, timeline, precomp, session and
  state checks. `--apply-safe` applies only non-destructive output-preserving
  repairs (canonical project JSON formatting when semantically identical and
  safe relative asset-path normalization) via atomic save with validation and
  rollback; destructive changes are never automatic. Capabilities/help/docs/
  skills/tests updated. Static preflight only, not a render/inspect
  replacement.

- **Project context command (M37, branch CI 50945554384):**
  `ninocut project context [--node <id>] [--project <file>]` returns a
  read-only deterministic JSON context payload (`ninocut.project.context/v1`)
  covering project metadata/duration/state, scene nodes and precomps, assets,
  fonts, animation, timeline, installed/used plugins, and static validation/
  preflight diagnostics; `--node` focuses one node and its related references.
  Capabilities/help/docs/skills/tests updated. Static preflight only; video/
  audio media are not statically probed, asset hashing is skipped above
  64 MiB, and list sizes are bounded with truncation flags.

- **ProRes MOV PCM16 audio (M35):** optional single QuickTime `soun` track
  (`sowt` v0 up to 65535 Hz, `lpcm` v2 LE up to 192000 Hz; 1-8 channels,
  8-192 kHz interleaved PCM16, no edit lists) via
  `encode_prores_mov_with_audio`/`decode_prores_mov_with_audio`; silent APIs
  stay byte-identical. `probe_media` reports audio metadata. CLI/render:
  `render start --output out.mov --audio WAV` (normal + `--split`),
  `codec prores --audio`, `codec frames --audio`, `codec convert` audio
  extraction, `audio analyze` and `.mov` timeline assets; compressed audio
  flags rejected typed `invalid_argument`; docs/skills/capabilities/tests
  updated. Bounds 100k video frames, 16,384 side, 1 GiB movie, 64M audio
  samples, 256 MiB PCM. Branch CI 50923278687 Linux+Windows green.

- **Bounded plugin fuel override and dry-run estimate (M32/issue #20
  follow-up):** `EffectLimits::with_fuel_limit` validates limits
  `10,000..=16,000,000,000` and sets `max_fuel`/base deterministically;
  additive v3 manifest `effect.fuel_limit` optional u64 (v2 rejects; SDK builder
  validates); CLI `--effect-fuel-limit U64` on `render start`, `capture`,
  `inspect`, `project export-html`, `audio effect` with split workers
  forwarding it and precedence CLI > manifest > default, out-of-range typed
  `invalid_argument`; fuel exhaustion remains typed `plugin.fuel_exhausted`
  with effective budget. `render start --dry-run --json` adds `plugin_fuel`
  with bounded per-call cap estimates (`post_effect`, explicit-WAV
  `audio_effect`, static-bounds `node_effects`; animated/precomp/non-visible
  marked null/unknown; budget caps not predicted fuel_used). Schema/docs/
  skills/tests updated. Branch CI 50905280196 Linux+Windows green.

### Fixed

- **Codec bug-hunt fixes: EMF/WMF SetDIB band semantics, BC6H DFD, WMF probe validation (branch CI 52428886883):** `EMR_SETDIBITSTODEVICE` (EMF) and `META_SETDIBTODEV` (WMF) now decode bounded partial scan bands with correct `ySrc`/`yDib` source offsets, signed destination/source rects, lower-left source mapping, `StartScan`/`ScanCount` vs DIB height/width handling, slice-length validation, clipping and no-draw no-ops; KTX2 BC6H DFD validation accepts canonical KTX-Software/Khronos UFLOAT (`0x80`, range `0..=0x3F800000`) and SFLOAT (`0xC0`, range `0xBF800000..=0x3F800000`) descriptors while rejecting malformed ones; `probe_wmf` validates raster/DIB records and pixel data like decode so undecodable metafiles are no longer reported as valid probe info. Docs/codecs.md and codec tests updated; Linux+Windows targeted CI green.

- **HTML/engine audit fixes (branch CI 51889413169):** `text-transform` is now applied before word tokenization in `white-space: normal` intrinsic max-content width, intrinsic width and intrinsic height paths; `HtmlMeasurer` no longer floors measured widths to 1px, so non-positive/non-finite space widths reach the documented deterministic half-font-size fallback and match native shaping; `fitting_prefix_metrics` detects shrinking or non-finite prefix widths caused by negative `letter-spacing` and scans scalar boundaries for the longest fitting prefix (keeping the full-text fast path for normal positive spacing). Regression tests cover all three fixes. Linux+Windows targeted CI green.

- **EMF/WMF raster work budget and CSS font-size/tab overflow guards (branch CI 51871757077):** EMF/WMF composite raster operations are charged against a cumulative clipped destination-pixel budget (268,435,456 pixels per codec) with a preflight pass before canvas allocation and a typed `Unsupported` error, preventing amplified work from repeated tiny/overlapping blits; HTML/CSS `font-size` (longhand, shorthand, calc, keywords, keyframes, inheritance, root font options) is validated/clamped to finite positive `<= 4096px` matching native text `MAX_FONT_SIZE` with `html_invalid_value` diagnostics/fallback, and tab expansion is bounded to at most eight base-space advances per tab with non-finite space widths using a finite fallback. Docs/skills/tests updated; merge-verification CI 51879715886 Linux+Windows green.

- **HTML text width clamping for negative/non-finite metrics (branch CI 51858120675):** HTML layout, intrinsic sizing and inline measurement now clamp all measured text widths to finite values `>= 0` (non-finite to 0) via shared helpers, preventing negative/non-finite box and fragment rects under extreme negative `letter-spacing`/`word-spacing`; default/zero-spacing behavior is unchanged and tests cover white-space modes, auto/absolute/inline-block/flex/grid/inline fragments and non-finite measurers.

- **CLI asset/plugin performance hardening (branch CI 51861961877):** `asset list` now uses a shared bounded/deduplicated `AssetHashCache` (64 MiB per-file / 512 MiB total, canonical-path dedup, no partial hashes) and builds the reference map once instead of reparsing per asset; `plugin list` uses read-only metadata listing without creating registry directories or loading WASM; the plugin host caches verified WASM entries per `(plugin id, checksum, entrypoint)` with file-metadata fingerprint validation so repeat attachments validate once while tampering still invalidates. Docs and tests updated.

- **Codec hot-path performance (branch CI 51861718683):** MP3 gapless trim trims in place via `copy_within`/`truncate`; DDS full 4x4 blocks copy four 16-byte rows instead of 16 pixels; EXR/HDR sRGB8-to-linear uses an exact 256-entry bit-identical LUT; DIB raster composition has a 1:1 non-blend row-copy fast path preserving clipping, mirroring, strides and blending. Tests cover all LUT entries, block layouts and DIB parity.

- **Scene approximate text size with letter-spacing (branch CI 51808841343):**
  `approximate_text_size` now accounts for `TextStyle.letter_spacing` per
  glyph on the widest line (including the trailing glyph, matching native
  shaping), clamps negative widths to 0, and keeps zero-spacing byte-identical;
  tests cover positive/negative/zero spacing, multiline, empty text and
  auto-size node bounds.

- **Plugin registry path containment hardening (branch CI 51751978693):**
  plugin registry paths are validated component-by-component against symlinks,
  junctions/reparse points and escapes before filesystem operations, with
  root-contained atomic temp writes/staging/renames, pre-validated rollback/
  uninstall that never follows links, and preserved integrity validation and
  metadata-only listing. Docs and Linux/Windows tests updated.

- **Installer/updater/uninstaller containment (branch CI 51752176898):**
  installation, update staging/apply/rollback/cleanup/uninstall and manifest
  scans now enforce a canonical root and reject/follow no symlink, junction,
  or reparse-point components below it (payload and destinations must be
  regular files/dirs; unique create_new temp writes; linked roots/parents/
  manifests refused). Docs and Linux/Windows containment tests updated.

- **Session watcher and metadata security hardening (branch CI 51752959085):**
  `.ninocut` metadata paths reject symlinks/junctions and non-regular files
  before access (including Windows verbatim path normalization), watcher
  liveness/ownership and stop handling prevent live-watcher takeover or
  orphans, watcher requests are bounded with a total read deadline and early
  constant-time token auth, and the watcher token moves from `--token` argv to
  `NINOCUT_WATCHER_TOKEN`. Docs/ADR/tests updated.

- **XWD codec endianness, TrueColor and XY decoding (branch CI 51750516385):**
  XWD v7 headers and color tables are always big-endian with byte_order only
  controlling pixel word order, standard Xorg TrueColor visuals with bounded
  color tables decode correctly while indexed palettes stay strict, and XY
  bitmap/pixmap decoding honors xoffset/bitmap_unit/bit order with validated
  rounded-up row strides. Encoder emits conforming big-endian headers/tables.
  Docs/tests updated.

- **Daemon job lifecycle and session containment (branch CI 51746873946):**
  daemon render jobs now enforce single active execution with deterministic
  stop→start handoff, monotonic job IDs, stale-worker-safe finalization,
  cancellation checks in PNG/MP4 executors, and cancel/join on shutdown.
  Daemon ProjectOpen/ProjectClose/RenderStart validate session_id and contain
  project/output paths within the session folder (or legacy daemon workspace)
  with typed errors and additive Response.error_code; human daemon start prints
  the actual daemon PID. Docs/tests updated.

- **Network and editor-save safety hardening (branch CI 51744367726):**
  `HF_TOKEN` is only sent over HTTPS to non-loopback HuggingFace endpoints
  with strict endpoint/token validation; marketplace API/raw bases and
  download URLs enforce HTTPS (loopback HTTP limited to explicit localhost
  use), automatic redirects are replaced by a bounded validated redirect loop
  rejecting HTTPS-to-HTTP downgrades, and editor project saves validate the
  session first and roll back atomically to original bytes when watcher
  notification fails. Docs/tests updated.

- **HTML/CSS parser security hardening (branch CI 51741859251):** parser
  resource-limit cleanup now iteratively tears down in-progress/unprocessed
  subtrees (no recursive-drop stack overflow); selector matching is bounded
  (prelude bytes, compound/simple selector counts, iterative worklist steps)
  with `html_complexity_limit` diagnostics and safe non-matching fallback;
  `var()` expansion has level/step/component/payload budgets with typed
  fallback; `:nth-child` An+B arithmetic uses i128 to avoid overflow. Docs,
  skills, warning tables and regression tests updated.

- **HTML CSS background clip/repeat edge-case fixes (branch CI 51740793648):**
  background-color now respects background-clip in painting, materialization
  and semantic export (including color-only non-default clips), space/round
  tiles extend across larger painting/clip boxes with deterministic phase and
  the 256-tile cap, space with fewer than two tiles honors background-position
  as a single image, and huge finite repeat offsets compute grid phase near
  the paint area instead of clamping indices to an off-screen first tile.
  Regression tests and docs/skills updated.

- **Plugin load/compile performance and metadata-only context listing (branch
  CI 51740875888):** WasmHost caches compiled modules per plugin id + checksum
  within a host after full validation (failures/unsigned not cached; each
  attachment still verifies on-disk bytes and gets a fresh instance), CLI
  memoizes plugin registry lookup per load, and PluginRegistry adds read-only
  metadata listing for project context without reading WASM/skills/assets or
  creating directories while preserving strict integrity listing for install/
  update/render and identical context output. Tests/docs/roadmap updated.

- **Codec/AssetMap performance + correctness hardening (branch CI
  51737901429):** PNG HDR decode uses a bit-identical 65536-entry sRGB16→linear
  LUT and single-frame 8-bit RGBA PNGs move validated output directly into a
  Frame without a redundant full-buffer copy; YUV encode/decode hoists
  matrix/range selection into exact specialized 2x2-block/row-wise loops
  (odd/strided dimensions preserved); AssetMap::remove clears all image/video/
  model caches and content digests, is_empty checks every cache, and
  content_hash_hex includes deterministic canonical BLAKE3 digests for
  inserted models (legacy path format preserved, alias propagation and
  non-finite bits covered). Docs/roadmap/tests updated.

- **Render performance hardening (branch CI 51733324839):** sRGB8-to-linear
  conversion now uses a bit-identical 256-entry lookup table (no per-channel
  `powf`), CPU image layers compute bounds/culling before LinearImage
  conversion (skipping offscreen/clipped full-frame work), and GPU RGBA32F
  uploads borrow already 256-byte-aligned rows directly without a padded copy.
  LUT exhaustive equality, clipped image parity, and aligned/padded GPU parity
  tests added; docs/roadmap updated.

- **Audit2 performance hardening (branch CIs 51616842508/51615671641/51617864458):**
  codec: DDS precomputed channel decoders (no per-pixel 64-bit divisions), bounded
  4 KiB-prefix/header-only `probe_media_path` with existing stream parser budget
  prechecks and 1 GiB AVI/MP4 probe cap, `NativeAssetCache` reusing source bytes
  and probe info per render, DDS/KTX2 BC interior fast path, Sun Raster RLE
  row-streaming decode, PCX in-place indexed expansion/bit LUT/encoder
  preallocation. Render/HTML/QA: HTML layout VecDeque/borrowed styles + lazy
  suffix/galloping metrics (no O(n²) long-token breaking), tab expansion Cow +
  span measuring, feedback single-pass `evaluate_scene_at_frame` + matte map,
  QA single validation + cached text metrics + no pair-string clones, audio
  react windowed mono mixdown, motion blur static text raster cache across
  subframes. Project/CLI: `events --follow` metadata/observation cache with
  same-tick recheck, template apply/vary single clone/streamed revision hash,
  streamed collect archive verify/readback and EntryStore drop, prepared-bytes
  patch/template save, static diagnostics decode-one-at-a-time metadata,
  `validate --stats` bounded single parse + no full Node clones, single-pass
  checkpoint summary. Tests/docs updated; remaining limits (same-size/mtime
  external edits after recheck window, audio decoders still full-decode before
  range trim, full GPU motion-blur accumulation not changed) documented.

- **M37–M40 audit hardening (audits 2026-12-24):**
  **Security (branch CI 51547014578):** bounded CSS component/calc/unary
  nesting recursion (no stack overflow on untrusted HTML/CSS); symlink-safe
  nested feedback/evidence directories (`create_dir_all_within`); unique
  `create_new` atomic temp files for outputs/export-html/project saves/session/
  evidence; 64 MiB project save cap before write (typed invalid_argument, no
  mutation); daemon token via `NINOCUT_DAEMON_TOKEN` env instead of argv plus
  owner-only Unix endpoint/perms; multiplexed bounded daemon connections with
  1 MiB/3 s read deadline (no unauthenticated slowloris).
  **Project/templates (branch CI 51544244554):** `reconcile_html_states` after
  node mutations + validate-before-save; case-insensitive collect user-font
  matching; skip unused unsafe/oversized user-font entries; percent-encoded
  safe archive paths for colon plugin ids; `events --follow` propagates
  InvalidState; template validation precedence before lock/axis errors.
  **Render/HTML/QA/audio (branch CI 51543767718):** HTML export root
  adjustment scopes bake real backdrop for non-Normal blends and emit
  `motion_blur_html_export_unsupported` + parity instead of silently ignoring
  motion blur; QA low_contrast handles adjustment layers and true ellipse/
  rounded-rect geometry; QA text_hold skips open-start ranges; pre-wrap wraps
  after leading spaces; audio react supports `scale-uniform.x/y/z` aliases.
  **Codecs (branch CI 51537989148):** DDS DX10 OPAQUE forces alpha 255 for
  BC1/BC2/BC3; TGA with idLength 0x0A no longer misrouted as PCX; zero-mask
  A8 DDS accepted; KTX2 validates trailing mip sizes exactly; asset import
  help/capabilities list all supported extensions. Tests/docs/skills updated.

- **M37 performance hardening (branch CI 51327642971):** patch validation now
  runs localized per-op checks plus one full validation/asset-reference pass
  (replayed on failure to keep the first failing operation index/error),
  `node.reparent` no longer deep-clones the scene, and node diffs serialize
  once per before/after node; context computes transforms/visibility/bounds in
  one pass, focused context decodes only the related asset and reuses probes/
  memoizes hashes; doctor avoids duplicate parse/validation/serialization and
  reuses prevalidated post-apply analysis while keeping stale-revision and
  rollback guarantees; context/doctor load fonts only when text nodes exist and
  use targeted plugin lookups where installed lists are not required;
  checkpoint summaries hash only the latest snapshot. Outputs/error codes
  preserved; tests added for 1000-op patches, deferred validation indices and
  focused-vs-full diagnostics. Limits: zero-text projects report lightweight
  font status with zero face/family counts; asset decode and SHA-256 remain
  separate reads; checkpoint summaries still parse/validate all snapshots.

- **HTML/group compositing fidelity (M40, branch CI
  51241019557/51244680426):** Group and HTML nodes with non-Normal
  `blend_mode` and container/CSS element opacity now composite into one
  isolated group and apply opacity/blend once to the flattened subtree (so
  overlapping children under 0.5 opacity no longer become ~0.75); leaf HTML
  paints at full opacity inside one group; CSS element `opacity<1` wraps its
  decorations/text/descendants once. CPU and GPU only flatten neutral groups
  (all descendants Normal blend) and otherwise render offscreen into the
  group's transparent isolation buffer. HTML frame export marks approximate
  group/container blend/opacity as `raster_fallback` parity metadata. CPU+GPU
  parity and HTML tests, docs and skills updated.

- **HTML/CSS import fidelity (M40, branch CI 51230997457):** CSS `rotate()`
  now rotates clockwise in y-down coordinates and `skewX()`/`skewY()` parse
  and shear on the correct axes; root `html` relative `font-size` no longer
  applies twice while rem/em inheritance stays correct; relative positioning
  percentage insets resolve against the containing block content box (vertical
  needs definite height, inline ancestors skipped); `line-height` percentages
  (including `font` shorthand) compute to fixed lengths and inherit as such
  while unitless numbers stay multipliers; `currentColor` resolves against
  the final cascaded color independent of declaration/specificity order.
  Unit/integration tests, docs and html-scenes skill updated.

- **M37 security/robustness hardening (branch CI 51134034605):** doctor
  `--apply-safe` now verifies raw project SHA-256 before save (typed
  stale_revision), verifies post-save bytes/re-analysis, preserves external
  edits during rollback, surfaces rollback/notify failures, and uses unique
  `create_new` temp files. Patch rollback restores exact original bytes,
  skips rollback on external edits, reports failures, verifies readback, and
  no-op applies no longer rewrite/notify when `changed:false`. Asset and
  `--project` symlink escapes are rejected without probing outside targets.
  Context enforces documented list caps, a 512 MiB aggregate asset-hash budget
  (64 MiB per file, canonical-path dedupe), bounded checkpoint scans (500
  files/16 MiB each/128 MiB total), bounded metadata (64 entries/4096 bytes),
  and 64 MiB project JSON reads for context/doctor/patch. Docs/skills/tests
  updated.

- **AI command providers with early-exiting commands (issue #29):** command
  provider stdin is now written on a scoped thread concurrently with
  stdout/stderr draining, and `BrokenPipe` from commands that exit before
  reading stdin (such as Windows `cmd /C echo`) is tolerated; non-broken write
  errors still fail typed. Adds a 2 MiB large-stdin Windows regression test.
  Branch CI 50944625340 Linux+Windows green.

- **Rotation-aware image/video clipping (issue #21 follow-up):** image nodes with
  fit `cover`/`contain`/`none` and zero corner radii and all video nodes now
  clip in node-local space with the exact SDF clip path (CPU + WGSL GPU parity)
  under arbitrary affine rotation/scale instead of an axis-aligned target-space
  rectangle; rotated image/video clips no longer emit `clip_approximated`.
  `clip_approximated` remains only for rotated precomposition isolation clips.
  Existing non-zero image `corner_radii` clipping, masks/effects/opacity order,
  bounds/cache hashes and HTML export metadata are unchanged; tests cover
  CPU/GPU full and region parity, dirty renders, warnings and scene hash
  stability. Branch CI 50880193676 Linux+Windows green.

## [1.11.0] - 2026-12-21

### Added

- **M35 CUR, XBM and XPM still images:** pure-Rust bounded codecs with no
  new dependencies: ICO/CUR shared codec accepts ICO type 1 and CUR type 2
  (validated in-bounds entry hotspots, same PNG/DIB validation and
  deterministic selection; `decode_cur`, deterministic single-entry
  PNG-compressed `encode_cur(frame, hotspot_x, hotspot_y)`, CLI `.cur` convert
  with `--hotspot x,y` default 0,0 validated inside frame; 1..=256 sides,
  <=256 entries, 256 MiB); XBM strict ASCII parser width/height/hotspot
  defines + byte array hex/octal/decimal, MSB-first padded rows, 1 = opaque
  black / 0 = transparent, deterministic encode alpha>=128 bit (RGB dropped),
  probe `xbm` 1-bit blackandwhite_alpha; XPM3 strict C string array parser
  (printable/octal/hex escapes, W H N C with N 1..=65536 C 1..=4, c/m/s/g/g4
  keys, #RGB/#RRGGBB/#RRGGBBAA/None/background colors; other names/hex
  lengths/XPMEXT typed unsupported) and deterministic lossless RGBA8 encoder
  with first-appearance palette and 1..=4 char printable symbols, probe `xpm`;
  CLI `codec convert`/`frames` one frame (reject --audio)/probe/capabilities
  `cur`/`xbm`/`xpm`; engine `.cur`/`.xbm`/`.xpm` still assets (`image_cur`/
  `image_xbm`/`image_xpm`) load/validate/render; bounds 256 MiB input/output,
  16,384 side, 64 Mi pixels; README/docs/skills/tests. Branch CI 50832345494
  Linux+Windows green.

### Fixed

- **Large marketplace release-list responses (issue #27):** raised the bounded
  releases API page response limit `MAX_RELEASE_API_BYTES` from 4 MiB to
  32 MiB so official suites with long release histories and hundreds of
  assets (e.g. MainFX ~7.3 MB releases JSON) work for `plugin
  install-official`, `plugin marketplace-versions`, and explicit-version
  installs; added a regression test with a >4 MiB releases response.
- **Plugin suite schema plugin count:** removed the stale `maxItems: 256`
  constraint from `schemas/plugin-suite.schema.json` so the JSON schema matches
  the uncapped runtime validation (`PluginSuite::validate`).

## [1.10.0] - 2026-12-21

### Added

- **M35 PSD composite image codec:** pure-Rust bounded PSD v1 composite
  decode/encode with no new dependencies: strict 8BPS header/reserved bytes/
  channels 1..=56/8-or-16-bit depth; RGB, Grayscale and CMYK color modes (naive
  CMYK->RGB); color mode/image resources/layer-mask sections bounds-validated
  and skipped (flattened composite only); Raw and PackBits RLE planar data
  with strict row-length table/overflow/exact-length/trailing validation;
  16-bit high-byte scaling; straight-alpha channel convention (RGB4/gray2/
  CMYK5, extra channels ignored opaque); deterministic minimal RGB8/RGBA8 Raw
  encode (empty helper sections, 3 channels when opaque else 4); bounds
  256 MiB input/output, 16,384 side, 64 Mi pixels; probe label `psd` with
  additive image_color_mode/image_compression/image_bits_per_channel/
  image_channels/image_color_type; CLI `codec convert` PSD<->PNG/images,
  `codec frames` one frame (rejects --audio), probe/capabilities `psd`; engine
  `.psd` still assets (`image_psd`) load/validate/render; README/docs/skills/
  tests. Limits: PSB v2, bitmap/indexed/duotone/Lab/multichannel, ZIP/other
  compression, layer decode/edit typed unsupported; no PSD layer writing.
  Branch CI 50709568419 Linux+Windows green.
- **M35 QOI and Netpbm image codecs:** pure-Rust bounded QOI
  (`decode_qoi`/`encode_qoi`: strict 14-byte `qoif` header, channels 3/4,
  colorspace metadata, all QOI opcodes, exact end marker/no trailing bytes,
  3-channel opaque validation, deterministic lossless standard encoder with
  3-channel opaque/4-channel alpha output, straight-alpha RGBA8; probe `qoi`
  with image_channels/image_colorspace/image_bits_per_channel/color_type) and
  Netpbm (`decode_netpbm`/`encode_netpbm`: P1/P2/P3 ASCII + P4/P5/P6 binary
  PBM/PGM/PPM and P7 PAM MAXVAL 1..=255 scaled deterministically, P4 row
  padding, PAM BLACKANDWHITE/GRAYSCALE/RGB/(_ALPHA) tuple types, comments/
  whitespace, strict raster length/trailing checks; encode deterministic
  binary P6 RGB8 dropping alpha; probe `netpbm` with source channels/color
  type; MAXVAL >255 unsupported); CLI `codec convert` QOI/Netpbm <-> PNG/
  images, `codec frames` one frame rejecting `--audio`, probe/capabilities
  `qoi`/`netpbm`; engine assets `.qoi` (`image_qoi`), `.pnm/.ppm/.pgm/.pbm/.
  pam` (`image_netpbm`) load/validate/render; bounds 256 MiB input/output,
  16,384 side, 64 Mi pixels; docs/skills and tests added. Branch CI
  50698162016 Linux+Windows green.
- **M35 HEIF/HEIC still images:** pure-Rust bounded HEIF/HEIC ISO BMFF
  decode/encode using existing AVIF helpers, MP4 hvcC parser and HEVC codec
  path (no new dependencies): ftyp heic/heix/hevc/hevx/mif1/msf1,
  meta/hdlr pict/pitm/iinf/infe v2-3/iprp/ipco/ipma/iloc v0-2/mdat; primary
  hvc1/hev1 item with ispe/hvcC/pixi/optional colr nclx; reconstructs Annex-B
  from hvcC + length-prefixed item NALs and decodes one still picture (8-bit
  4:2:0 Main, BT.709/BT.601 limited/full, default BT.709 limited);
  deterministic opaque HEVC still encode (quality 1..=100, CLI default 80)
  with ispe/hvcC via build_hvcc/pixi 3x8/BT.709 limited colr; bounds 16,384
  side, 64 Mi pixels, 256 MiB input/output; typed unsupported for alpha
  auxiliary items/non-opaque alpha encode, moov/moof/avis sequences,
  grid/overlay/derived items, 10-bit/HDR/multilayer, other chroma, ICC/prof/
  rICC, unknown essential properties, external data refs and idat; probe
  container/format `heif`, image_bits_per_channel 8, video_pixel_format
  yuv420p; CLI `codec convert` HEIC/HEIF source/target, `codec frames` one
  still (rejects --audio), probe/capabilities `heif`; engine `.heic`/`.heif`
  still assets (`image_heic`/`image_heif`); README/docs/skills/tests. Branch CI
  50686894263 Linux+Windows green.
- **M35 Matroska/MKV container:** pure-Rust deterministic EBML Matroska
  (`DocType matroska`) mux/demux with no new dependencies: Info/Tracks/Clusters
  SimpleBlock/BlockGroup (DiscardPadding final Opus block only, no lacing),
  V_MPEG4/ISO/AVC H.264 Constrained Baseline (avcC), V_MPEGH/ISO/HEVC Main
  (hvcC), V_AV1 (av1C), V_VP9; A_AAC (AAC-LC/HE-AAC v1 ASC), A_OPUS (48 kHz
  mono/stereo OpusHead/CodecDelay/SeekPreRoll), A_FLAC (STREAMINFO CodecPrivate
  PCM16 wrapper profile); strict bounded demux validates CodecPrivate/field
  consistency, known/unknown-size segments/clusters, parent CRC-32, block
  flags, and rejects lacing, encryption/ContentEncodings, BlockAdditions/
  CodecState/Slices/SilentTracks, subtitles/other tracks, multiple video/audio
  tracks, unknown codecs (DTS etc), HE-AAC v2/PS and malformed/truncated EBML;
  probe container `matroska` with video/audio codecs profiles/dimensions/fps/
  frames/duration/audio metadata; CLI `codec mkv --video-codec h264|hevc|av1|
  vp9 [--audio WAV --audio-codec aac|heaac|opus|flac --audio-quality/
  --audio-bitrate]`, `.mkv` targets for `codec h264|hevc|av1`, `codec frames`
  (`--audio WAV`), `codec probe`/`codec convert` audio extraction, `audio
  analyze/master/effect`, `.mkv` scene/timeline video assets (`video_mkv`),
  `render start --output .mkv --video-codec h264|hevc|av1|vp9 --audio-codec
  auto|aac|heaac|opus|flac` with dry-run/split; capabilities `matroska`,
  docs/skills/tests; bounds 512 MiB input/output/packet data, 4M elements,
  16,384 side, 64 Mi pixels, 65,536-byte CodecPrivate, 100k video frames, 1M
  audio packets, 8 GiB decoded RGBA, 64M audio samples; limits: H.264 Baseline
  8-bit 4:2:0, HEVC Main 8-bit 4:2:0, AV1/VP9 8-bit 4:2:0, AAC-LC/HE-AAC v1,
  Opus 48 kHz mono/stereo, FLAC PCM16 mono/stereo 8-96 kHz wrapper, no lacing/
  subtitles/chapters/attachments interpretation/encryption/multi-track/SeekHead/
  Cues/Tags/AAC gapless trim. Branch CI 50670376560 Linux+Windows green.
- **M35 FLV container:** pure-Rust deterministic FLV v1 mux/demux/probe/decode
  with no new dependencies: strict header/flags/data-offset/PreviousTagSize0,
  audio/video/script tag validation, 24/32-bit timestamps, per-track monotonic
  timestamps, bounded AMF0 onMetaData writer/parser, AVC codec ID 7 with
  avcC/AVCC NALU/end-sequence, AAC codec ID 10 with AudioSpecificConfig and
  AAC-LC/HE-AAC v1 frames; H.264 Constrained Baseline 8-bit (odd-dimension SEI)
  + optional AAC-LC/HE-AAC v1 audio; probe container `flv`, video_codec h264,
  dimensions/fps/frames/duration + audio codec/profile/rate/channels/sample
  frames; CLI `codec h264 ... .flv [--audio WAV --audio-codec aac|heaac]`,
  `codec frames` (+ --audio WAV), `codec probe`/`convert`/audio analyze/master/
  effect, capabilities `flv`; `.flv` scene/timeline video assets; bounds
  input <=512 MiB, mux <=256 MiB, tags <=1M, tag <=16,777,215 bytes, script
  <=1 MiB, video <=100k frames, audio <=1M frames, NALs <=2M, timestamps <=7d;
  limits: no VP6/VP8/VP9/AV1/Sorenson/MP3/Nellymoser/Speex, no subtitles/
  encryption, no script editing, no gapless AAC trim, not a render output.
  Branch CI 50667499338 Linux+Windows green.

### Changed

- **Plugin suite plugin count uncapped:** removed the former 256-plugin per-suite
  limit (`MAX_SUITE_PLUGINS` and validation rejection); suites may declare any
  non-empty number of plugins, bounded only by the 10 GiB suite metadata size
  limit. Duplicate ids/assets, nested manifest validation, path/asset safety
  and ordering checks remain enforced; docs/skills/ADR updated and a 512-plugin
  suite regression test added.

## [1.9.0] - 2026-12-20

### Added

- **M35 KTX2 image codec:** pure-Rust bounded Khronos Texture 2.0
  decode/encode with no new dependencies: strict 12-byte identifier/80-byte
  header/24-byte level-index validation, DFD/KVD checks, overflow/bounds/
  alignment/non-overlap before allocation; uncompressed 2D single-face
  non-array non-3D `typeSize=1` level-0 formats R8_UNORM, R8G8_UNORM,
  R8G8B8_UNORM/SRGB, B8G8R8_UNORM/SRGB, R8G8B8A8_UNORM/SRGB,
  B8G8R8A8_UNORM/SRGB (SRGB DFD transfer/linear alpha validation; missing
  channels 0/missing alpha 255; trailing mips bounds-checked and ignored);
  deterministic minimal encode VK_FORMAT_R8G8B8A8_UNORM 37 with 92-byte
  Khronos DFD, no KVD/SGD, straight alpha preserved; typed unsupported for
  BasisLZ/Zstd/ZLIB/vendor supercompression, UNDEFINED/other vkFormats,
  premultiplied alpha, 1D/3D/array/cubemap and limits; bounds 256 MiB input/
  output (incl. 196-byte encode prefix), 16,384 side, 64 Mi pixels; probe
  label `ktx2` with additive `image_vk_format`/`image_type_size`/
  `image_mip_levels`/`video_bits_per_pixel`; CLI `codec convert` PNG<->KTX2,
  `codec frames` still image (rejecting `--audio`), probe/capabilities `ktx2`;
  engine `.ktx2` still assets (`image_ktx2`) load/render/validate; docs/skills
  and tests added. Branch CI 50642913274 Linux+Windows green.
- **M35 DDS image codec:** pure-Rust bounded DDS decode/encode using no new
  dependencies: strict header validation (magic/DDS_HEADER/pixel format/
  flags/caps/pitch/linear-size, payload bounds before allocation, top-level mip
  only), legacy uncompressed bitmask formats (A8R8G8B8/X8R8G8B8/
  A8B8G8R8/X8B8G8R8, 24-bit RGB, 16-bit R5G6B5/A1R5G5B5/A4R4G4B4, generic
  contiguous masks, L8, A8), DXT1/BC1 (incl. transparent mode), DXT3/BC2,
  DXT5/BC3, ATI2/BC5U, basic DX10 formats (R8G8B8A8/B8G8R8A8/B8G8R8X8 UNORM/
  SRGB, BC1/BC2/BC3 UNORM/SRGB, BC5_UNORM) with DX10 array/cube rejection and
  premultiplied-alpha handling; deterministic uncompressed A8R8G8B8 32-bit
  BGRA encode preserving straight alpha (no BC encode); bounds 256 MiB input/
  output, 16,384 side, 64 Mi pixels, decoded RGBA <=256 MiB; `probe_media`
  container `dds` with additive `video_bits_per_pixel`/`video_pixel_format`;
  CLI `codec convert` PNG<->DDS, `codec frames` still image (rejecting
  `--audio`), `codec probe`/capabilities `dds`; engine `.dds` still image
  assets (`image_dds`) load/render/validate; tests and docs/skills updated.
  Branch CI 50630590818 Linux+Windows green. Limits: top-level mip/first
  face only, no cubemaps/volume/array textures, unsupported FourCC/DXGI
  formats and premultiplied alpha typed unsupported.
- **M35 16-bit/HDR PNG:** pure-Rust bounded 16-bit PNG support using existing
  `png` 0.18 crate (no new deps): public `Png16Frame`, `decode_png16`,
  `encode_png16`, `decode_png_hdr`, `encode_png_hdr` plus PNG limits
  constants; decoder supports 16-bit grayscale/GA/RGB/RGBA non-interlaced
  and Adam7 interlaced first frame (sRGB-encoded samples, straight alpha,
  embedded ICC/sRGB/gAMA/cHRM not applied; sub-8-bit/indexed typed
  unsupported), HDR conversion applies sRGB EOTF to linear f32 `HdrFrame`
  and OETF back with highlight clamp (no tone mapping, NaN/negative safe),
  deterministic exact-sample 16-bit RGBA encode; bounds 256 MiB input/output,
  16,384 side, 64 Mi pixels, 64 MiB png intermediate, scaled RGBA16/HDR
  pixel caps; `codec probe` reports `image_bits_per_channel`/
  `image_color_type`; `codec convert --bit-depth 8|16` for `.png` targets
  (16-bit input preservation, sRGB RGBA8 upscale, linear EXR/HDR OETF+clamp);
  `codec frames` accepts 16-bit PNG -> RGBA8 output; engine PNG assets use
  bounded decoder normalizing 16-bit to RGBA8; capabilities/help/docs/skills
  updated; limits: APNG 16-bit animation unsupported, no JPEG 16-bit claim.
  Branch CI 50625386499 Linux+Windows green.
- **M35 AV1 in MP4:** pure-Rust deterministic ISO BMFF AV1 mux/demux using
  existing rav1e/rav1d codecs and MP4 machinery, no new dependencies: `isom`/
  `mp42` ftyp, `av01` sample entry + validated `av1C` derived from sequence
  header, BT.709 limited `colr` nclx, one OBU sample/frame with stts/stss/
  stsz/stsc/stco, optional PCM16/AAC-LC/HE-AAC v1 audio; APIs `encode_av1_mp4`,
  `encode_av1_aac_mp4`, `encode_av1_aac_mp4_with_bitrate`,
  `encode_av1_heaac_mp4`, `extract_av1_mp4_config`; strict decode validates
  av1C/reserved/configOBUs/sequence-header/tables/framed OBUs and rejects
  encrypted/fragmented/HDR/10-12-bit/unsupported profiles/multi-track/malformed
  input; `decode_native_mp4`/probe handle `av01`; CLI `codec av1 <frames>
  <.mp4|.webm|.ivf>` with audio flags for MP4, `codec probe`/`frames`/audio
  extraction/`convert`, engine/timeline `.mp4` assets, `render .mp4
  --video-codec av1` (AAC/HE-AAC audio), capabilities `av1-mp4`; tests and
  docs/skills updated. Branch CI 50612174101 Linux+Windows green. Limits: 8-bit
  4:2:0 Main profile 0 non-monochrome, no Opus-in-MP4, no edit lists or
  fragmented MP4, bounds 1 GiB bitstream / 512 MiB AV1 encode / 8 GiB decoded
  RGBA; `codec mp4` remains MJPEG and `codec convert` image/audio only.
- **M35 AV1 in WebM:** pure-Rust deterministic WebM mux/demux for `V_AV1`
  video (silent or + Opus audio) using existing rav1e/rav1d codec adapters and
  EBML machinery, no new dependencies: validated `av1C` CodecPrivate (marker/
  version/profile/level/tier/bit depth/subsampling/chroma/configOBUs matching
  sequence header/dimensions), strict lacing/BlockGroup/encryption/CRC/size
  validation, one frame per block; public `encode_av1_webm`/
  `encode_av1_opus_webm`; `decode_native_webm`/probe handle `V_AV1` with
  container `webm`/`matroska`, `video_codec: av1`, dimensions/fps/duration +
  optional Opus; CLI `codec webm --video-codec vp9|av1`, `codec av1 ...
  .webm`, `codec frames`/probe/convert, engine assets and `render start ...
  .webm --video-codec av1`; capabilities `av1-webm`/`av1-opus-webm`, tests
  and docs/skills. Branch CI 50599860147 Linux+Windows green. Limits: 8-bit
  4:2:0 Main profile opaque AV1 only (no 10/12-bit, 4:2:2/4:4:4, monochrome,
  HDR, alpha, multi-track, subtitles, encryption); output 4-byte av1C with
  in-band sequence header; existing WebM bounds (100k frames, 16,384 side,
  64 Mi pixels/frame, 512 MiB data, 4M elements, 8 GiB decoded RGBA; Opus 48k
  mono/stereo).
- **M35 FLAC-in-MP4/M4A:** pure-Rust deterministic ISO BMFF mux/demux using
  existing native FLAC codec and bounded MP4 machinery (no new dependencies):
  `fLaC` audio sample entry + version-0 `dfLa` box with STREAMINFO (and
  bounded metadata blocks), one FLAC frame per sample, `stsc`/`stco`/`stsz`/
  `stts`, strict box/entry/dfLa/frame CRC-8/CRC-16/STREAMINFO/sample-table
  validation; public `encode_flac_m4a`/`encode_flac_mp4` (+ extended) and
  `decode_flac_m4a`/`decode_flac_mp4` (+ extended), `codec probe` MediaInfo
  container `mp4`/`audio_codec: flac`/`audio_bits_per_sample`, `codec convert
  --codec flac` `.m4a`/`.mp4`, `codec flac` WAV<->`.flac`/`.m4a`/`.mp4`,
  `decode_m4a`/`decode_native_mp4` fLaC track routing, audio analyze/master/
  effect and timeline/asset `.m4a` support, capabilities `flac-mp4`;
  docs/skills updated. Branch CI 50586598327 Linux+Windows green. Limits:
  audio-only mux (external MP4 fLaC tracks decode), no gapless edit lists or
  cover-art semantics, 256 MiB FLAC/PCM bound 32M samples, 1M MP4 samples,
  4096 dfLa metadata blocks; `codec frames` requires a video track.
- **Text italic/oblique style (issue #21):** additive optional `TextStyle`
  `font_style: normal|italic|oblique` (default normal omitted from JSON/hash),
  CLI `--font-style` on `node create/update` and `text measure`, capabilities
  metadata, scene/project/checkpoint schemas, `Italic`/`Oblique` family-suffix
  aliases (incl. weight+suffix), closest-face selection across system/bundled/
  imported fonts, `FontBook::faces()` and `font list` `faces` metadata,
  cosmic-text synthetic 14-degree fake-italic skew when selected face is
  upright (advances unchanged, no synthetic emboldening), HTML/CSS
  `font-style`/`font` shorthand/`<em>`/`<i>` and materialize/export mapping,
  tests and docs/skills. Branch CI 50573493949 (plus html/conformance
  50575341916) Linux+Windows green.
- **Image corner radii (issue #21):** additive `NodeKind::Image`
  `corner_radii` (four finite non-negative radii, zero default omitted from
  JSON/hash) with CLI `--corner-radius`/`--corner-radii` and per-corner flags,
  `corner_radius` animation, scene/project/checkpoint schemas, deterministic
  CPU + WGSL GPU rounded-rect SDF clipping using the full node affine for
  fill/cover/contain/none, rotated groups without `clip_approximated` when
  rounded, dirty/partial render and cache/hash coverage, HTML CSS
  `border-radius` export, tests and docs/skills. Branch CI 50572805123
  Linux+Windows green. Limits: hard analytic clip only (no border/feather/
  background fill), radii clamp to half shorter box side, video nodes
  unchanged.
- **M35 Ogg FLAC:** pure-Rust bounded Ogg FLAC mapping v1.0 mux/demux using
  existing FLAC/Ogg machinery with no new dependencies: deterministic mapping
  header/STREAMINFO, VORBIS_COMMENT metadata, one FCB frame per packet,
  cumulative granule positions, fixed serial, EOS, strict mapping/metadata/
  frame CRC-8/CRC-16/page CRC/sequence/granule/STREAMINFO validation; public
  `encode_ogg_flac`/`decode_ogg_flac` (+ extended/stream APIs) and
  `probe_ogg_flac`; `codec ogg --codec flac`, auto-detected `.ogg`/`.oga`
  decode/convert, audio analyze/master, timeline/asset support (`.oga`),
  capabilities `ogg-flac`, probe container `ogg`/`audio_codec: flac`; bounded
  256 MiB input/output, 2M pages, 1M packets, 32M PCM samples, 3600 s; FLAC
  formats match native 8/16/24/32-bit 1-8ch 8-192 kHz; no cover-art
  semantics. Branch CI 50561199493 Linux+Windows green.

## [1.8.0] - 2026-12-19

### Added

- **M32 plugin SDK fuel scaling and input queries (issue #11):**
  `EffectLimits` adds saturating `fuel_per_pixel` (default 1024),
  `fuel_per_audio_sample` (default 512), and `max_fuel` (default
  2,000,000,000) with image budget `min(max_fuel, fuel + source_pixels *
  fuel_per_pixel)` and audio budget `min(max_fuel, fuel + interleaved_samples *
  fuel_per_audio_sample)`; `fuel_used`/`FuelExhausted` report effective
  budgets deterministically. V3 DSL adds image-only `input_available(name)`
  (Bool), `input_width(name)`, and `input_height(name)`; `source` is always
  available, missing/unavailable/data inputs return false/0/0. Tests cover
  resolution scaling, caps, optional/different-size inputs and unknown names.
- **M33 native .ncx plugin packages (issue #12):** ZIP-based
  `ninocut.plugin-package/v1` wrapper (`schemas/plugin-ncx.schema.json`) with
  `manifest.json` (existing v2/v3 manifest + semver package/effect version),
  `effect.wasm` verified by size/BLAKE3/SHA-256, optional README/skills/assets;
  strict raw-ZIP preflight rejects duplicates/case collisions/encrypted/ZIP64/
  multi-disk/malformed archives, unsafe paths and oversized entries with typed
  `plugin.package_*`/`checksum`/`invalid` errors; bounded 32 MiB package/
  256 entries/16 MiB WASM. CLI `plugin inspect <file.ncx>` and `plugin install
  <file.ncx>` install/update atomically through the registry with compact
  `plugin list` metadata, bounded installed assets API and embedded
  `--get-skills` delivery. SDK builder emits deterministic `plugin.ncx`
  (`--package-out/--package-version/--no-package`, `--check`) plus existing
  `plugin.wasm`. Marketplace releases now also ship `.ncx` assets
  (single-plugin precedence `plugin.ncx` → `<id>.ncx` → `plugin.wasm`; suites
  accept safe `.ncx`/`.wasm`; 32 MiB bounded download, GitHub `sha256:` +
  BLAKE3, package ID/version validation against release tag, recorded
  provenance for install/update preserving enabled state and rolling back on
  failure); signatures/trust keys remain future.
- **M36 lazy marketplace index refresh:** marketplace operations lazily check
  local cache freshness using `schedule.json`; when due and public GitHub
  Actions are readable, the latest `plugin-marketplace.yml` run timestamp
  determines the next hourly cron index time and remote checks are allowed
  only 30 minutes after it; unchanged contents `sha` keeps local cache,
  failures/API 404/403 fall back to local cache/backoff while a missing cache
  keeps the typed refresh error; explicit `marketplace-refresh` stays
  honest. Deterministic schedule/mock-server/CLI tests added.
- **M35 AVIF still images:** pure-Rust AVIF ISO BMFF decode/encode using
  existing rav1d/rav1e with no new dependencies/lockfile changes: single
  primary `av01` item 8-bit 4:2:0 (BT.709/BT.601 limited/full per colr nclx)
  plus optional alpha auxiliary I400 item; bounded `meta`/`iloc`/`iinf`/
  `iprp`/`ipco`/`ipma`/`av1C`/`auxC` validation; deterministic rav1e still
  encode with optional alpha and quality 1..=100; probe label `avif`,
  `codec convert` source/target `.avif` with `--quality`, `codec frames`,
  capabilities entry, still-image asset `image_avif`. Animated `avis`,
  HEIF/HEIC, 10-bit/HDR, grid/iovl, ICC profiles remain unsupported. Temp CI
  `50500625038` Linux+Windows green.
- **M34 adjustment layers and track mattes (compositing):** `Node.adjustment`
  on childless groups wraps accumulated lower siblings in each scope into an
  offscreen group carrying native/plugin effects, masks, opacity and blend
  (CPU/GPU parity, CLI `node create/update --adjustment`, schemas, ADR 0040);
  `Node.track_matte` supports sibling alpha/luma/alpha-inverted/luma-inverted
  mattes with cycle/sibling validation, real CPU and GPU WGSL matte
  pipelines (`fs_matte`), target masks -> matte -> target effects order,
  dirty-bounds/cache closure, CLI `--track-matte/--clear-track-matte` and
  schemas (ADR 0042). HTML exports report unsupported matte/adjustment
  semantics; use raster rendering for parity.
- **M34 precompositions:** additive `Scene.precomps` definitions
  (`PrecompDefinition` with local nodes/roots/animations, size/background) and
  `NodeKind::Precomp` instances with rational `time_offset`/`time_scale`,
  optional keyframed `time_remap`, cycle/depth/missing-reference validation,
  deterministic scoped layer/plugin IDs, isolation groups with overflow clip,
  effects/masks/plugin effects on instances, content-hash/cache invalidation,
  CLI `precomp create|update|remove|list|show` and `node create/update --kind
  precomp [--time-offset --time-scale --time-remap]`, project/checkpoint/scene
  schemas, HTML raster fallback tiles + unsupported static diagnostics, tests
  and ADR 0041. Branch CI 50503974407 Linux+Windows green.
- **Issue #15–#20 recreation fixes (v1.8.0):** HEVC `hvc1` MP4 `codec frames`
  confirmed covered; native decoded frame budget raised consistently to 8 GiB
  (`MAX_NATIVE_DECODED_BYTES`, bitstream caps stay 1 GiB; reported in `codec
  capabilities`) for 1080p/4K verification; text `material.stroke` now emits
  deterministic `unsupported_stroke_on_text` CPU/GPU warning; typed
  `effect.<index>.<field>` animation paths map to generic scalar/color effect
  channels (negative values accepted); `node effect add/update` rejects
  non-adjustment groups and materialized HTML nodes with typed
  `invalid_argument`; HTML flex max-content sizing/grow-priority fixes,
  `box-sizing` content-box/border-box documentation, fragment parsing
  (no false missing-doctype `html_malformed_html`), `exact_errors` token/mode
  diagnostics, one gradient + final background-color shorthand fallback,
  `rgba()` alpha units/percentages, and border-radius ring rendering;
  `node reparent --index len` appends; empty/whitespace warnings are filtered;
  exact cubic path bounds include interior x/y extrema; radial gradient
  `center` documented as node-local pixels and angle flags documented
  linear-only; capabilities list all node kinds/effect types; `animation clip
  list [NODE]` filter; quiet stale-session JSON scans with `skipped`/
  `unavailable`; clearer `node effect update` errors; scaled M32 fuel budget
  and 2D motion/gradient/warp limits documented in bundled skills
  (FX plugin issues directed to `theMikudev/NinoCut-MainFX`). Issue #16
  scaled rounded-rect ghosting fixed by including the analytic coverage AA
  fringe in CPU/GPU pixel bounds and engine dirty bounds (branch CI
  50519575946); issue #17 branch CI 50514515312; issue #19 branch CI
  50516567333; issue #15 branch CI 50522045643; issue #18 docs CI 50511928281;
  integrated verification CI 50507913992 + post-issue integration run.
- **M35 MPEG-TS container:** pure-Rust deterministic 188-byte MPEG-TS
  mux/demux (`encode_mpegts`, `encode_h264_mpegts`, `encode_hevc_mpegts`,
  `demux_mpegts`, `decode_mpegts`, `decode_mpegts_audio`) with PAT/PMT/PCR/
  PES PTS, CRC32, continuity counters, H.264/HEVC Annex-B video and optional
  AAC-LC/HE-AAC v1 ADTS audio; strict sync/continuity/CRC/PES validation and
  bounded limits (256 MiB input, 1 GiB output, 6M packets, 64 MiB PES, 256 MiB
  payload, 1M audio frames). Probe label `mpegts`; CLI `codec h264|hevc ...
  .ts [--audio ... --audio-codec aac|heaac]`, `codec frames`/`probe`/`convert`
  audio extraction, `.ts` video assets (`video_mpegts`), capabilities entry;
  BDAV 192-byte `.m2ts` and PCM-in-TS remain unsupported. Temp CI
  `50487473299` Linux+Windows green.
- **M35 Radiance HDR and ICNS images:** pure-Rust Radiance `.hdr`/`.pic`
  RGBE/XYZE decode (new-style RLE + old/raw fallback, all axis orientations,
  `decode_hdr` linear f32 `HdrFrame` + `decode_hdr_rgba8` clamp/sRGB, EXPOSURE/
  COLORCORR ignored) and deterministic RLE/raw RGBE encode (8-bit mantissa,
  alpha dropped); ICNS strict container decode (PNG entry types + legacy
  ARGB/RGB RLE entries with raw-alpha masks, deterministic largest-area/
  highest-depth/lowest-index selection) and deterministic single-entry PNG
  encode for 16..1024 square sizes; probe/CLI convert/frames/capabilities/
  engine assets `hdr`/`pic`/`icns`; CLI recursion_limit raised to 512. Temp CI
  `50460441939` Linux+Windows green.
- **M35 TIFF and OpenEXR HDR images:** pure-Rust `tiff` 0.11.3 (MIT,
  deflate+lzw) first-page 8-bit grayscale/RGB/RGBA decode + deterministic
  uncompressed RGBA8 encode; pure-Rust `exr` 1.74.3 (BSD-3-Clause, no rayon)
  single-part scanline/tiled half/float RGB(A)/Y decode (uncompressed/RLE/
  ZIP1/ZIP16/PIZ) to linear f32 `HdrFrame` and RGBA8 clamp+sRGB conversion,
  deterministic uncompressed f32 RGBA encode (`encode_exr_rgba8` linearizes
  sRGB); probe/CLI `codec convert`/`codec frames`/capabilities/engine still
  assets (`tif`/`tiff`/`exr`); licensed notices in `docs/third-party/`.
  Temp CI `50444548691` Linux+Windows green.
- **M35 CAF PCM and extended WAV:** pure-Rust CAF `lpcm` decode/encode
  (signed integer 8/16/24/32-bit big/little endian and IEEE float32/64,
  1-8ch 8-192 kHz, bounded 256 MiB/64M samples), probe label `caf`, CLI
  `codec convert`/audio analyze/master/effect/asset support; WAV adds
  IEEE float32/64 tag 3 decode/encode APIs, `WAVE_FORMAT_EXTENSIBLE` and
  RF64/ds64 decode with strict mask/GUID/alignment validation; existing
  PCM16/8/16/24/32 outputs preserved. Temp CI `50445818264` Linux+Windows
  green.
- **M35 TGA and ICO images:** pure-Rust TGA decode (color-mapped types 1/9,
  true-color types 2/10 24/32-bit, grayscale types 3/11, all origins, RLE,
  palette alpha rules) and deterministic encode (uncompressed/RLE,
  24-bit/32-bit BGRA); ICO decode (type 1 multi-entry PNG or uncompressed
  BITMAPINFOHEADER DIBs, palettes, AND masks, deterministic largest/highest-
  depth selection) and deterministic single-entry PNG ICO encode (1..=256);
  probe labels `tga`/`ico`, `codec convert`/`codec frames`/capabilities,
  still-image asset support (`image_tga`/`image_ico`) and engine rendering;
  16,384/256 side and 256 MiB bounds with typed errors. Temp CI `50434285362`
  Linux+Windows green.
- **M35 raw H.264 Annex-B:** `encode_h264_annexb`/`decode_h264_annexb`
  reuse the pure-Rust H.264 Constrained Baseline adapter with SPS/PPS and VUI
  timing, odd-dimension SEI (`NINOCUT-H264DIM1`), hardware dispatch/fallback,
  100k frames/16,384 side/2M NALs/1 GiB bounds; probe label `h264` with
  dimensions/fps/frame-count; `codec h264 <frames> <out.h264>` (rejects audio
  flags), `codec frames` raw H.264 input, `codec probe`, capabilities entry,
  and `.h264` engine video asset support. Branch CI `50424935184` Linux+Windows
  green.
- **M35 AIFF/AIFC PCM and BMP images:** pure-Rust AIFF/AIFC decode/encode
  for PCM 8/16/24/32-bit, 1-8 channels, 8-192 kHz with exact 80-bit extended
  sample-rate encoding and `NONE`/`sowt` AIFC compression; probe labels
  `aiff`/`aifc`, `codec convert` sources/targets, `audio analyze/master/effect`
  inputs, timeline/asset support. BMP decode (uncompressed 8-bit palette,
  16-bit 555/565, 24-bit BGR, 32-bit BGRA/BGRX, bottom-up/top-down, bitfield
  alpha masks), deterministic 32-bit BGRA `BITMAPV4HEADER` encode, probe label
  `bmp`, `codec convert`/`codec frames`, still-image asset support; bounded
  to 256 MiB and typed errors for malformed/unsupported inputs. Temp CI
  `50420980687` Linux+Windows green.
- **M35 HEVC-in-MP4/MOV:** `encode_hevc_mp4`, `encode_hevc_aac_mp4`,
  `encode_hevc_aac_mp4_with_bitrate`, `encode_hevc_heaac_mp4`, and
  `extract_hevc_mp4_config` mux/decode `hvc1`/`hev1` with out-of-band `hvcC`
  (VPS/SPS/PPS, 4-byte lengths), deterministic sample tables and bounded
  validation; probe reports `video_codec: hevc`; `codec hevc <frames>
  <out.mp4> [--audio ...]`, `codec frames`, and `render .mp4 --video-codec
  hevc` work; existing H.264/MJPEG/audio MP4 paths unchanged.

## [1.7.0] - 2026-12-18

### Added

- **Node plugin effect parameter animation (ADR 0036):** animation model adds
  `PropertyPath::GenericVec2`/`GenericVec3` (serde `generic_vec2`/
  `generic_vec3`, display `generic.vec2:<name>`/`generic.vec3:<name>`,
  CLI aliases and bracketed/comma values), schemas scene/project/checkpoint
  updated; `apply_animation_sample` applies generic channels named
  `plugin_effect.<index>.<param>` to node plugin effect params for finite
  scalars (float/int/enum index), bool, sanitized color [r,g,b,a], vec2,
  vec3 and vec4, ignoring missing indices/params/incompatible or non-finite
  values. M31 extends the model with `PropertyPath::GenericVec4`/
  `ValueKind::Vec4`/`AnimValue::Vec4` plus `ninocut_core::Vec4` (`generic_vec4`
  serde tag, `generic.vec4:<name>` display, CLI aliases and `[x,y,z,w]`/
  comma values, interpolation, finite validation, scene/project/checkpoint
  schema branches), and `apply_animation_sample` maps
  `plugin_effect.<index>.<param>` vec4 channels to JSON `[x,y,z,w]` arrays;
  CLI/WASM tests verify each component drives distinct output. `CliPluginHost`
  compiles animated `LayerPluginEffect.params` per frame (with
  last-compiled cache), preserves per-node/effect WASM state, validates initial
  params in dry-run, and reports invalid animated values as typed errors with
  node/plugin detail. Complex params (curve/gradient/lut/matrix/path) and
  enum option-name keyframes remain static.
- **GPU node plugin-effect path (ADR 0037):** the 2D GPU renderer now applies
  enabled node plugin effects in order after native effects by reading back
  only the bounded scratch texture region (shared linear-to-sRGB premult RGBA8
  conversion), calling the sandboxed WASM host with frame/node context,
  validating dimensions, and uploading the result back into the same GPU
  region to continue native/plugin chains and compositing. Scenes with node
  plugin effects stay on `backend: Gpu` without `gpu_cpu_fallback` when an
  adapter is available (Windows WARP + Linux lavapipe CI); missing host and
  dimension/plugin errors remain typed errors; CPU bytes unchanged; region
  renders match full GPU crops. Multiple plugin effects, padding, groups/
  nested groups, disabled effects and native+plugin chains covered by tests.
- **HE-AAC v1 M4A/MP4:** `encode_heaac_m4a` (audio-only ISO BMFF `M4A ` +
  `mp4a`/`esds`) and `encode_h264_heaac_mp4` use explicit hierarchical SBR
  AudioSpecificConfig (AOT 5, core+extension rate, inner AAC-LC AOT 2) and are
  verified against `oxideav_aac` and `rusty_aac` ASC parsers; `decode_m4a`
  demuxes the first `sowt`/`mp4a` audio track and decodes HE-AAC via
  `oxideav-aac` raw data blocks (AAC-LC path unchanged), bounded to 256 MiB
  coded / 64M PCM samples / 1M frames. `MediaInfo` adds additive
  `audio_profile` (`heaac_v1`/`heaac_v2`/`aac_lc`); MP4 probe uses SBR output
  rate. CLI: `codec heaac` WAV -> `.aac`/`.m4a`, `.aac`/`.m4a`/`.mp4` -> WAV,
  `codec convert` `.m4a` target and MP4/M4A audio inputs, `codec h264
  --audio-codec heaac [--audio-bitrate 8..=192]`, render `.mp4 --audio-codec
  auto|aac|heaac`, `audio analyze` HE-AAC M4A/MP4. No gapless edit-list trim
  (priming/flush frames retained); HE-AAC v2/PS and Vorbis >2ch encode remain
  unsupported; SBR rates depend on `oxideav-aac` band tables (88.2/96 kHz may
  return typed unsupported).
- **CI soak/auto-issue policy:** the automatic 2-hour soak moved from every
  push to `main` into the release workflow as a post-publish job (manual
  `workflow_dispatch` soak remains available in CI); non-PR CI and release
  failures automatically open or update a GitHub issue with event/ref/commit/run
  details and failed-job names (`issues: write` via `github.token`).
- **Marketplace metadata limit:** repository metadata and suite manifests
  (`marketplace.json`) are bounded to 10 GiB (`MAX_METADATA_BYTES =
  10 * 1024 * 1024 * 1024`) instead of 256 KiB so large suites such as the
  official MainFX suite no longer fail `plugin.install-official` with
  `resource limit`; suite parsing test covers >256 KiB metadata.
- Docs/skills/ADR README updated for generic vector channels, animated node
  plugin params, GPU plugin path, and limits; workspace version bumped to
  1.7.0.
- **3D GPU deterministic `triangles_culled`:** CPU and GPU now share
  `render/clip.rs` (`clip_and_project_triangle`: near/far clipping, projection
  validity, degenerate classification); GPU skips clip-culled/degenerate
  triangles, reports `triangles_clipped` parity, and adds per-triangle
  occlusion-query zero results (backface/offscreen/depth/alpha-mask rejection)
  to `triangles_culled` for CPU parity including alpha-mask tests.
  `fragments_written` stays honestly 0 because wgpu DX12/WARP lacks
  pipeline-statistics queries and occlusion queries are only boolean.
- **Optional Windows Media Foundation hardware backend (ADR 0038):**
  target-specific `windows` 0.52 dependency on Windows; new
  `hardware_windows.rs` (unsafe FFI/COM isolated with SAFETY comments) registers
  `windows-media-foundation` with hardware-only H.264 and HEVC decoder/encoder
  MFT enumeration (software MFTs excluded), cached deterministic probe, balanced
  COM/MF init, H.264/HEVC Annex-B/NV12/RGB32 decode with BT.709 conversion,
  H.264/HEVC hardware encode with AVCC-to-Annex-B normalization and HEVC
  VPS/SPS/PPS sequence headers + dimension SEI, bounded limits, and safe
  byte-identical software fallback on any failure; Linux keeps the unavailable
  placeholder; `codec hardware`/`codec capabilities` report real availability
  and backends honestly. Real hardware MFT execution is not exercised on hosted
  CI (and is unverified there); AV1/VP9/audio hardware codecs remain software.


## [1.6.0] - 2026-12-18

### Added

- **Audio effect plugins (ADR 0030):** `ninocut.plugin/v3` gains optional
  `effect.media` (`"image"` default or `"audio"`; audio manifests require
  empty/omitted `inputs` and ignore `output`; legacy v2 stays image-only)
  and ABI `ninocut.audio-effect/v1` `process_audio` (96-byte context,
  32-byte result descriptor, interleaved f32 1-8 channels 8000-192000 Hz,
  `max_audio_samples` default 16,000,000 valid 1..=64,000,000, descriptor/
  finite-float validation). SDK v3 adds the top-level `audio { ... }` DSL
  (with `input_at`, `channel`/`channels`, `index`/`frames`,
  `sample`/`out`, typed params/presets/buffers/functions/math/noise).
  CLI adds session-scoped `audio effect <in> <out> --plugin ID
  [--effect-params JSON] [--effect-preset NAME]` (decodes supported audio/
  media to interleaved f32, converts output to PCM16 WAV atomically, capability
  `audio.effect`) and render `--audio-effect-plugin` /
  `--audio-effect-params` / `--audio-effect-preset` for MP4/WebM with
  audio (applied once in the parent after mixing and before normalize/
  mastering, validated by `--dry-run`, `audio.plugin` summary, split-safe).
- **Persistent plugin state (ADR 0034):** optional manifest
  `effect.state_bytes` (unsigned integer 0..=1,048,576, default 0, v3 image
  and audio only; legacy v2 rejects it), one deterministic zero-initialized
  state buffer per `WasmEffect` instance retained after guest status 0
  calls, `WasmEffect::state_len()` /
  `reset_state()`, ABI context offsets 64/68/72 (`state_ptr`,
  `state_len`, `state_flags` fresh-zero bit) with zeroed reserved tail,
  reverse-order state allocation/free (image: after extras; audio: after input),
  and previous-state preservation on non-zero guest status, host state/descriptor
  read failure, or trap (traps still poison). SDK v3 adds top-level `state NAME[SIZE];`
  persistent f32 arrays (SIZE 1..=4096, max 32 arrays and 65536 total floats,
  names unique across buffers/state, out-of-range read 0/write ignored, not
  cleared by guest code, image+audio) whose total bytes must exactly equal
  manifest `effect.state_bytes`; builder JSON adds `schema`, `media`,
  `state_bytes`, and `skills`. Schemas updated for optional `state_bytes`.
- **Custom-sized plugin output (ADR 0033):** SDK v3 `output { format;
  width; height; offset_x; offset_y; }` expressions evaluated once per call
  (params/context/source dims/math, no pixel/state reads), manifest
  `"output": {"dimensions": "custom"}` validation with format requirement,
  host validation of descriptor formats/dimensions/bounds/limits, and CLI
  `render start --effect-plugin` support for custom output dimensions on
  single-frame PNG/JPEG/WebP, sequential multi-frame formats with identical
  final-frame size enforcement (`invalid_state` on variation), split renders
  (applied once in parent), summary width/height, and dry-run validation.
- **Node plugin effects (ADR 0035):** additive scene node `plugin_effects`
  array `{plugin, params, enabled, padding}` in scene/project/checkpoint
  schemas (plugin NodeId grammar, JSON object params with `null` -> `{}`,
  enabled default true, padding finite 0..=1024); CLI `node plugin-effect
  add/update/remove/list` session-scoped atomically with typed errors and
  payloads; `node show/list/query` include `plugin_effects` and
  `--has-effects true` matches built-in or plugin effects; CPU renderer
  applies enabled image attachments (v3 ABI v2 or legacy v2 ABI v1) after
  native layer effects in declaration order on per-node scratch regions
  expanded by padding (nested groups work) with static params only, no extra
  inputs/prev-next, RGBA8 same-size output required, and safe CPU fallback for
  GPU (`gpu_cpu_fallback` "plugin effects require CPU"); host caches one
  instance per plugin/node/effect for sequential frames, disables frame cache
  for enabled node plugin effects, split workers start fresh per chunk, and
  dry-run/capture/inspect/`project export-html` validate attachments. HTML
  export marks `effects` and `effect.plugin` as `raster_fallback` in
  per-node tiles.
- **Codec profile completion and hardware framework (ADR 0031):** render
  outputs `.mov` (silent ProRes 422 HQ), `.ogv` (silent Ogg Theora),
  `.ivf` (silent VP8 default or AV1 with `--video-codec av1`; `auto|vp8|
  av1` validated), and `.hevc` (silent HEVC Annex-B) with typed audio
  rejection, `--split`, dry-run, capabilities, and summaries; engine/CLI
  video assets for `.mov`/`.ogv`/`.ivf`/`.hevc` (`.h265`); `codec ogg
  --stream INDEX|--serial U32` multiplexed decode selection and additive probe
  `stream_count`; extended FLAC 32-bit PCM support; pure-Rust
  `ninocut-codec::hardware` framework with deterministic side-effect-free
  `probe_hardware()`, `HardwareCodec`/`HardwareBackendInfo`/
  `HardwareCapabilities`/`HardwareBackend` compile-time registry, optional
  H.264/HEVC dispatch seams with safe byte-identical software fallback, and
  honest `available:false`/`supported:false` `backends`/reason/
  `software_codecs`/`extension_point` reports in default/CI builds.
- **Renderer/GPU M28 (ADR 0032):** 2D GPU dirty-region path renders
  region-sized canvas/intermediate/final/readback resources with bounded
  effect scratch (nested/unbounded effect groups still allocate full-target
  scratch, the remaining caveat); Linux CI installs Mesa lavapipe software
  Vulkan, verifies the adapter with `vulkaninfo --summary`, sets
  `NINOCUT_REQUIRE_GPU=1` so missing adapter/device fails loudly, and runs
  required 2D/3D adapter smoke tests; 3D GPU reports real occlusion-query-
  derived `triangles_rasterized` and deterministic CPU-classified
  `triangles_clipped`, while `fragments_written` and `triangles_culled`
  remain explicitly unavailable (0).
- Docs, schemas, ADR README entries 0030-0035, README, roadmap, security
  notes/audit, and all eight skills updated for M28 (audio plugin ABI/DSL and
  CLI, persistent state, custom output, node plugin effects, codec formats,
  hardware framework, GPU/CI facts, and explicit official-plugin non-bundling
  notices). Workspace version bumped to 1.6.0.

### Changed

- Built-in node effects remain HTML/CSS parse effects (`html_parse`) separate
  from plugin effects; official MainFX effects are not bundled.
- Session watcher forces blocking mode on accepted Windows sockets.

### Remaining limits

- Hardware codecs: no real platform backend is compiled; the framework,
  deterministic probe, compile-time extension point, and dispatch/fallback
  seams are implemented only (honest `available:false`/`supported:false`
  in default/CI builds).
- Codec profiles: Ogg Vorbis encode is mono/stereo only (>2 channels not
  implemented); HE-AAC is v1 ADTS (mono/stereo) only (HE-AAC v2/PS and
  M4A/MP4 HE-AAC muxing not implemented); MP3 encode mono/stereo; Ogg Opus
  encode 48 kHz; ProRes MOV single video track no audio; Theora 4:2:0 decode
  only; new render containers are silent.
- Node plugin effects v1 are CPU-only (GPU fallback warning), use static
  params only (no keyframes/extra inputs/prev-next), require image RGBA8
  same-size output, and `--split` workers start fresh state per chunk.
- 3D GPU `fragments_written` and `triangles_culled` remain unavailable (0);
  2D GPU region path still uses full-target scratch for unbounded nested effect
  groups.

## [1.5.1] - 2026-12-18

### Changed

- Built-in scene node effects (`blur`, `shadow`, `color_adjust`, `glow`) are
  now explicitly marked as **HTML/CSS parse effects** (`html_parse`): scene API
  adds `Effect::source() == "html_parse"`, `Effect::is_html_parse() == true`,
  and `HTML_PARSE_EFFECT_SOURCE`; CLI `node effect add/update/remove/list`
  payloads include `"source": "html_parse"` on each serialized effect;
  scene schema description, README, `docs/editor-cli.md`,
  `docs/plugin-sdk.md`, `docs/plugin-development.md`, and all affected skills
  label these as HTML/CSS parse primitives distinct from the official MainFX
  plugin suite. The effects remain available for HTML/CSS parsing, masks, and
  renderer parity (user decision 2026-12-18).
- Hardware codecs remain explicitly reported as unavailable/unsupported by
  `codec hardware` with deterministic software fallback (confirmed as the
  documented behavior by user decision 2026-12-18).

## [1.5.0] - 2026-12-18

### Added

- Rich plugin SDK v3 and effect ABI v2 (ADR 0029), closing the MainFX SDK
  gap report while keeping legacy `ninocut.plugin/v2` + `ninocut.effect/v1`
  plugins fully compatible:
  - Manifest schema `ninocut.plugin/v3`: typed parameters (float, int, bool,
    enum with options, color, vec2/vec3/vec4, curve, gradient, lut, matrix,
    path; max 256), typed defaults and bounds, label/group/unit/ui/animatable
    metadata, fixed little-endian param blob layout (1 MiB cap), typed JSON
    overrides, keyframed parameters (`linear`/`step`/`ease` interpolation,
    per-frame encoding), named presets, declared extra inputs (image/matte/
    map/background/previous_frame/next_frame/data), output formats
    (`rgba8`/`rgba32f`) and `same`/`custom` dimensions. Suite schema
    `ninocut.plugin-suite/v1` accepts nested v2/v3 manifests and optional safe
    relative plugin `path`; new JSON Schema `schemas/plugin-manifest-v3.schema.json`
    embedded as `plugin-manifest-v3`.
  - ABI `ninocut.effect/v2` with `process_v2(ctx_ptr)`: 96-byte context
    (width/height, frame index, rational fps/time/duration, params and named
    inputs), 32-byte input descriptors (source + extra RGBA8/raw data inputs,
    previous/next frame roles, availability flags), 40-byte result descriptor
    (formats, dimensions, bounds, color space), deterministic allocation/free
    order, finite-float validation, linear premultiplied RGBA32F to sRGB
    premultiplied RGBA8 conversion, `linear_rgba` output, and updated limits
    (256 MiB memory/output, 64 MiB input, 256 MiB total inputs, 16 inputs,
    1 MiB params).
  - Self-contained SDK builder v3 DSL compiler (`sdk/builder/src/v3/`):
    top-level `output rgba8|rgba32f`, zeroed f32 `buffer` arrays, expression
    `fn` helpers (acyclic), multiple named `pass` blocks with optional
    `rgba8`/`rgba32f` storage and earlier-pass sampling, `shader`; let/
    assignment (+=,-=,*=,/=), if/else, for, while, block scoping, buffer
    indexing; all typed parameter accessors (curve/gradient/lut/matrix/path);
    context `frame`/`time`/`fps`/`duration`; nearest/bilinear/Catmull-Rom
    sampling with clamp/repeat/mirror wrap for source, named inputs, temporal
    prev/next and passes; data input byte/f32 access; full math built-ins
    (trig/inverse trig/hyperbolic/pow/exp/log2/log10/step/smoothstep/mod/etc.)
    as import-free WAT helpers with finite domain fallbacks; deterministic
    hash/value-noise/fbm/Worley primitives; v3 metadata/skill validation
    (`SKILL.md` files: <=256 KiB each, <=1 MiB total, non-empty UTF-8).
  - CLI integration: `render start` adds `--effect-preset NAME` and
    repeatable `--effect-input NAME=PATH`, typed/keyframed `--effect-params`
    (legacy hex unchanged), frame context and auto previous/next neighbor
    inputs, sequential effect application over raw frames for GIF/WebM/MP4
    including `--split`; dry-run validates plugin/preset/inputs.
  - Plugin-shipped agent skills: optional top-level manifest `skills` array
    (`SKILL.md` or `skills/<slug>/SKILL.md`); builder validates files, local
    and marketplace/suite installs copy them atomically and record `skills`
    in `installed.json`; `ninocut --get-skills --dir PATH` also extracts
    enabled plugins' skills as `skills/plugin-<safe-id>/SKILL.md` /
    `skills/plugin-<safe-id>-<slug>/SKILL.md` and reports them in JSON.
  - One-command official suite installation: `plugin install-official`
    (alias `official-install`, capability `plugin.install-official`) with
    `--version`, `--cache`, `--dry-run`; refreshes the marketplace index
    when needed, fetches the canonical `theMikudev/NinoCut-MainFX` suite
    manifest/releases once, installs or updates every available plugin
    atomically/idempotently using existing SHA-256/BLAKE3/WASM/manifest
    verification (fetching declared skill files from release tags), and reports
    official/available/missing/local/matching/total/downloaded counts and
    per-plugin statuses. Interactive `install` (including `NinoCut-Setup.exe`)
    shows local/official counts and download size and prompts once to install
    the suite; `--official-plugins` installs without prompting and
    `--no-official-plugins` skips; JSON/non-interactive installs emit
    `official_plugins_command` and never block/prompt.
  - Docs, schemas, security notes, README and all eight skills updated
    (including `skills/plugin-usage/SKILL.md` and `skills/editor-cli/SKILL.md`)
    to teach typed/animated params, inputs/temporal sampling, multi-pass/HDR
    DSL, plugin SKILL.md delivery, `plugin install-official` with dry-run
    counts/size, and the explicit notice that official effect plugins (e.g.
    glow/deep glow/drop shadow and the ~1100 MainFX effects) are NOT bundled
    with NinoCut and must be installed with the command or installer prompt.

## [1.4.0] - 2026-12-17

### Added

- Official multi-effect plugin suite support (ADR 0028) for
  `theMikudev/NinoCut-MainFX`:
  - Additive optional `official` and `suite` booleans on
    `ninocut.marketplace-index/v1` entries (omitted when false to preserve
    existing index JSON); the indexer reads topic `NinoCut-suite`
    case-insensitively and marks `official: true` only for the canonical
    allowlisted `https://github.com/theMikudev/NinoCut-MainFX` repository,
    while keeping pagination/rate-limit rules, unique repositories, and
    name/repository sorting. The checked-in root `marketplace.json` contains
    the MainFX entry (`official: true`, `suite: true`). The marketplace
    workflow validates optional boolean flags and runs a bash/jq indexer
    fixture test; search/info expose the flags.
  - New schema `schemas/plugin-suite.schema.json`
    (`ninocut.plugin-suite/v1`, embedded in `ninocut-schemas`): non-empty
    suite `name`, optional `description`/`author`/`license`, non-empty
    ordered `plugins` (max 256) with nested `ninocut.plugin/v2` manifests and
    optional safe `.wasm` asset basenames (default `<id>.wasm` when safe);
    Rust validation rejects duplicate ids/assets, unsafe asset paths, and
    invalid nested effect manifests.
  - Marketplace client/CLI suite flows: repository-root `marketplace.json`
    parsed as single plugin or suite; suite manifests accepted only when the
    cached index entry has `suite: true` (typed
    `plugin.marketplace.suite_not_indexed` error naming required topics
    `NinoCut-suite` and `NinoCut-marketplace`); `marketplace-info` adds
    `kind`, `official`, `suite`, and suite `suite_metadata`
    (`name`/`description`/`author`/`license`/`plugins` with
    `id`/`name`/`effect`/`params`/`asset`, omitting `manifest`);
    `marketplace-versions` lists suite releases containing at least one suite
    asset; `marketplace-install` adds `--plugin ID` (required for suites,
    rejected for single plugins; missing/unknown ids list available ids) and
    requires the named asset in the chosen release; installation/update verify
    SHA-256 asset digest when present, BLAKE3, WASM header, and size, and
    `installed.json` records optional `asset` for suite/single marketplace
    installs (backward-compatible default none). Suite updates refetch the
    recorded repository's suite manifest, find the plugin entry/asset, select
    the requested or latest release containing that asset, preserve `enabled`,
    and roll back on failure.
  - Docs/skills: ADR 0028, `docs/plugin-development.md` suite layout and
    publishing requirements (`marketplace.json`, `plugins/<slug>/` projects
    with README/`effect.ncut`, per-plugin `Build.exe` builds, `vX.Y.Z`
    release assets, topics `NinoCut-marketplace` + `NinoCut-suite`),
    `docs/plugin-sdk.md`, `docs/github-actions.md`,
    `skills/plugin-usage/SKILL.md`, README, and roadmap updated. Tests cover
    suite schema/index flags, indexer fixture detection, plugin mock HTTP
    suite/info/versions/install/update validation, CLI JSON suite flows, and
    capabilities metadata; existing single-effect behavior remains unchanged.

- M26 native codec completion (ADR 0026):
  - Pure-Rust deterministic VP8 and AV1 IVF encode/decode (`vp8-encoder`,
    `vp8-decoder`, `rav1e`, `rav1d` via isolated SAFETY-justified FFI adapter):
    8-bit BT.709 4:2:0 opaque, exact rational fps, odd/16-padded with visible
    crop, bounds 100000 frames / 16384 px side / 64 Mi pixels/frame / 512 MiB
    encoded / 1 GiB decoded; AV1 quality maps to quantizer
    `255 - quality*251/100`.
  - Pure-Rust HEVC Main-profile Annex-B encode/decode (`effectcraft-hevcenc`,
    `filmcraft-hevc`): 8-bit 4:2:0 opaque, quality 1..=100, keyint 60, odd
    dimensions restored via `NINOCUT-HEVCDIM1` prefix SEI, <=1 GiB.
  - Pure-Rust ProRes MOV encode/decode (`filmcraft-prores`, single QuickTime
    video track, no audio): profiles Proxy/LT/422/422HQ/4444/4444XQ mapped to
    `apco/apcs/apcn/apch/ap4h/ap4x`; 10-bit 4:2:2 opaque or 4:4:4 with alpha
    for 4444/4444XQ.
  - Pure-Rust Ogg Theora `.ogv` encode/decode (`oxideav-theora`, dedicated
    bounded Ogg muxer, fixed serial, quality 1..=100, keyint 30, 8-bit 4:2:0
    opaque, 4:2:0 decode only, <=1 GiB/2M pages).
  - WebP lossy still encode (quality 1..=100, lossless alpha plane) and
    lossless/lossy animated WebP encode + all-frame decode with millisecond
    delays and loop count (max 4096 frames, 16M px, 256 MiB); legacy
    first-frame `decode_webp` kept; `decode_webp_frames` returns all frames.
  - JPEG CMYK/YCCK decode (Adobe APP14 inversion/transform) and 12/16-bit
    lossless grayscale L12/L16 decode scaled to 8-bit opaque RGBA8.
  - Ogg Vorbis encode (pure-Rust VBR encoder, mono/stereo 8-192 kHz, quality
    0..=100, deterministic, fixed serial, gapless EOS granule) and Ogg Vorbis
    1-8 channel decode; Ogg Opus mapping-family-1 3-8 channel encode/decode
    (48 kHz) and nonstandard family-1 multistream decode; multi-logical-stream
    API (`ogg_stream_serials`, `decode_ogg_stream`, `decode_ogg_streams`).
  - HE-AAC v1 ADTS encode/decode (mono/stereo, SBR output rates 16-96 kHz,
    bitrate 8-192 kbps, implicit SBR in ADTS fill element, deterministic; decode
    returns all SBR frames without gapless trim; probe reports core ADTS rate
    half the SBR output rate, codec `aac`).
  - MP3 VBR encode (LAME quality 0..=9; 0 best/9 smallest) plus LAME/Xing
    gapless delay/padding trimming for CBR and VBR `decode_mp3` (skip encoder
    delay + 529 decoder delay + end padding; untrimmed when no valid tag).
  - Extended FLAC API (`FlacAudio`, `encode_flac_extended`,
    `decode_flac_extended`): 8/16/24-bit PCM, 1-8 channels, 8000..=192000 Hz
    exact lossless; legacy PCM16 mono/stereo 8-96 kHz wrapper remains.
  - Container/probe labels add `ivf-vp8`, `ivf-av1`, `hevc`, `prores`,
    `ogg-theora`, `aac-adts`; `MediaInfo` video/audio codec labels updated
    (vp8/av1/hevc/prores/theora, aac).
- M26 CLI codec/audio surface:
  - Session-scoped atomic `codec vp8 <png-dir> <out.ivf> [--fps RATE default
    30] [--quality 1..=100 default 80]`, `codec av1`, `codec hevc <out.hevc>`,
    `codec prores <out.mov> [--fps RATE] [--profile
    proxy|lt|standard|422|422hq|4444|4444xq default 422hq]`, `codec theora
    <out.ogv>`, `codec heaac <in> <out> [--bitrate default 96, 8..=192]`
    (payload profile `heaac_v1`), extended `codec ogg [--quality 1..=100
    default 80] [--codec opus|vorbis default opus]` (Vorbis encode now
    supported; multiplexed CLI decode selects first logical stream), `codec mp3
    [--mode cbr|vbr default cbr] [--bitrate 32..=320 default 192 CBR]
    [--quality 0..=9 default 4 VBR]` (incompatible explicit flags typed
    error; gapless decode), `codec flac` PCM WAV 8/16/24-bit 1-8ch 8-192 kHz
    preserving bit depth/channels/rate, `codec webp [--fps default 30]
    [--quality 1..=100 default 80] [--lossy] [--once]` (still lossy/lossless,
    animated WebP, first-frame decode), `codec convert` extended to audio
    targets WAV/MP3/FLAC/Ogg Opus+Vorbis/HE-AAC ADTS with strict flag
    applicability (`--quality` JPEG/Ogg, `--bitrate` MP3/AAC, `--codec` Ogg;
    payload labels incl. `aac-he`, `ogg-vorbis`), extended `codec frames` for
    all new video containers and all animated GIF/WebP frames (`--audio WAV`
    only containers with audio; silent/new video rejects typed).
  - Global non-mutating `codec hardware` reports `available: false`,
    `supported: false`, reason (no cross-platform pure-Rust hardware codec
    backend bundled; software deterministic), and `software_codecs`;
    `codec capabilities` updates formats/limits/render_outputs and adds
    `hardware_acceleration`.
- Animated GIF/WebP engine assets: `AssetMap` stores all composited frames,
  millisecond delays, and loop metadata (<=4096 frames, <=16M px/frame,
  identical dimensions, <=256 MiB); image nodes select the frame at render
  playhead time and timeline image clips at exact `source_time`
  (`source_in + (timeline_time - clip.start) * speed`); elapsed time floor to
  ms, zero-delay frames contribute no time; infinite loops wrap, finite loops
  hold the last frame after their cycles; still images unchanged; asset/cache
  content hash includes all frames/delays/loop metadata; HTML frame export
  selects the timed frame.
- M26 render changes: `--split N` (2-32) works for all render formats
  (`.mp4`, `.webm`, `.gif`, `.png`, `.jpg`/`.jpeg`, `.webp`): workers
  render frame ranges, parent merges in order and encodes the target, strict
  warnings are aggregated, failures publish no partial output; single-frame
  formats with N>=2 fail typed frame-count error; `--clip`/`--effect-plugin`
  remain incompatible. Render `--mastering` (MP4/WebM with audio; requires
  audio; rejected for PNG/JPEG/WebP/GIF) enables dynamic mastering (3-band
  multiband compressor + target LUFS from `--target-lufs` default -14 + 4x
  true-peak look-ahead limiter at -1 dBFS ceiling; `--target-lufs` requires
  `--normalize-audio` or `--mastering`; default linear `--normalize-audio`
  path unchanged without `--mastering`; `audio.mastering` report with
  LUFS/peak before/after, compressor/limiter reduction, `target_reached`,
  `clipped_samples`, `config`).
- Music arranger and dynamic mastering (ADR 0026):
  - Deterministic `ninocut.music/v1` sequencer renders stereo PCM16 WAV:
    tempo 20..=400 BPM, time signature, exactly one of bars or
    duration_seconds (<=120 s), sample_rate 8000..=192000 (default 48000),
    <=64 tracks, <=100000 notes, 13 instruments (sine, triangle, saw, square,
    noise, fm, pluck, kick, snare, hi_hat, clap, tom, riser), ADSR, optional
    per-voice SVF filter, MIDI/frequency/detune/velocity/pan, seeded noise,
    per-track delay + reverb, linear pan, solo/mute, exact beat-to-sample
    round-half-away-from-zero timing, output clamp and report metrics.
  - Session-scoped mutating `audio compose --score FILE --output WAV` (payload
    output/sample_rate/channels/frames/duration_seconds/peak/clipped_samples/
    tracks_rendered/analysis); global non-mutating `audio instruments`.
  - `audio_tools` adds `TruePeakLimiterConfig`, `MultibandCompressorConfig`,
    `MasteringConfig`, `MasteringReport`, `master_audio`, and
    `normalize_to_lufs_mastering`: processing order sanitize -> 3-band
    Butterworth-tree compressor -> output gain -> optional target-LUFS gain ->
    4x Catmull-Rom true-peak look-ahead limiter (default ceiling -1 dBFS,
    lookahead 5 ms, release 80 ms, oversample 4) -> final 4x trim + safety
    clamp; validation ranges documented; single-pass limiter-heavy material may
    report `target_reached: false`.
  - Session-scoped mutating `audio master <input> <output> [--config FILE]
    [--target-lufs LUFS] [--ceiling-dbfs DB] [--no-multiband]
    [--output-gain-db DB]` decodes supported audio, applies
    `MasteringConfig`, writes PCM16 WAV atomically, and reports before/after
    LUFS/peak, max/average gain reduction, limiter reduction, target_reached,
    clipped_samples, and effective config.
- Full 2D/3D GPU parity and partial dirty-region rendering (ADR 0026):
  - 2D GPU renderer supports gradients (linear/radial stops), vector path
    fills/centered strokes, masks (rect/ellipse/polygon, feather/invert/
    opacity/add/subtract/intersect), bounded offscreen effects
    (blur/shadow/glow/color_adjust in declaration order including nested
    masks/groups/effects), non-normal blends (multiply/screen/add/overlay),
    clips, paint groups/opacity, and images over `RGBA16F` working textures
    and final `RGBA8Srgb`; no `gpu_cpu_fallback` for these features.
    Explicit fallback only for genuine adapter limits/errors (data textures
    over adapter limits, >64 masks on one layer, target limits, GPU validation
    failure). GPU output deterministic per fixed adapter/driver and within
    ~6-8 8-bit code values of CPU (half-float/shader/hardware sRGB); Windows
    WARP tests exercised in CI; Linux skips GPU runtime without an adapter.
  - Partial dirty-region rendering (`render_dirty`) supports effects, masks,
    clips, and groups without full-frame fallback: CPU region path is
    byte-identical inside the dirty rectangle (which expands by exact effect
    kernel reach/shadow offset; masks/clips only remove); GPU region renders
    full target and crops (exact, not faster); non-finite/out-of-bounds/
    previous-size mismatch/RegionUnsupported fall back with
    `partial_render_fallback`.
  - 3D GPU forward renderer reaches parity with CPU for PBR base-color/MR/
    normal/occlusion/emissive textures, ambient + directional/point/spot
    lights, per-pixel depth, alpha modes, double-sided/culling, skinning,
    hierarchy, perspective/orthographic cameras, near clipping, and warnings
    (opaque tolerance 2 code values, blended 3; fixed adapter deterministic).
    GPU visibility queries are unavailable so `fragments_written`,
    `triangles_rasterized`, and `triangles_clipped` stay 0 while submitted
    primitives/instances/triangles, light counts, degenerate triangles, and
    warnings are reported; unsupported GPU resources return typed `GpuRender`
    for accurate fallback warnings.
- Persistent user fonts and Linux GLIBC baseline (ADR 0027):
  - Global mutating `font import <FILE> [--name NAME] [--replace]` validates
    regular `.ttf`/`.otf`/`.ttc`/`.otc` files <=64 MiB (parseable faces,
    family names, safe basename, symlink/traversal rejection) and atomically
    copies into the persistent user font directory (`NINOCUT_USER_FONTS` or
    `<default_install_root()>/config/fonts`); `font remove <NAME>` deletes one
    regular imported file (safe basename or unambiguous stem); default font
    loading is system + bundled + embedded Noto fallback + user fonts (wins
    dedupe by bytes), while `NINOCUT_FONTS` override excludes user fonts.
    `font list`/`status` report `user_fonts`, `user_fonts_count`,
    `user_font_faces`, `user_font_family_count`, `user_font_families`.
  - Linux release/CI builds run on Ubuntu 22.04 with max required GLIBC 2.35;
    `scripts/check-glibc-compat.sh` fails on higher GLIBC symbol versions or
    `GLIBC_PRIVATE`; `.deb` declares `Depends: libc6 (>= 2.35)`; CI and
    release smoke-test the portable binary and installed `.deb` in
    `debian:13-slim` (`version --json`, `--help`, `--get-skills`).
- CI: the two-hour soak job now runs on every push to `main` (plus weekly
  schedule and manual dispatch), within GitHub-hosted timeouts.
- Docs/skills: all eight bundled skills + `skills/README.md` updated with M26
  capability paths (`codec.vp8`, `codec.av1`, `codec.hevc`, `codec.prores`,
  `codec.theora`, `codec.heaac`, `codec.hardware`, `audio.compose`,
  `audio.instruments`, `audio.master`) and exact examples/matrices/limits;
  `docs/codecs.md` rewritten with full format/limit/render/asset/hardware
  matrices and remaining unsupported items; `docs/editor-cli.md`,
  `docs/github-actions.md`, README, ROADMAP, SECURITY/`docs/security.md`, and
  `crates/ninocut-codec/README.md` updated.

### Changed

- `codec capabilities` format/limit/render_outputs metadata updated for all
  M26 codecs and adds `hardware_acceleration`; probe `format`/`info` labels
  and `MediaInfo` codec labels updated.
- GIF/WebP engine assets now carry all frames/timing/loop metadata instead of
  first-frame-only playback; asset/cache hash includes animation frames and
  timing.
- Render backend policy now uses the full 2D GPU feature set without fallback
  for supported content; `gpu_cpu_fallback` is explicit adapter-limit/error
  fallback only.
- Render split metadata and warning aggregation now cover all formats (not only
  MP4); `--normalize-audio` remains the linear compatibility path while
  `--mastering` selects dynamic mastering.
- `audio analyze` accepts HE-AAC ADTS and extended FLAC inputs; probe labels
  and codec docs updated from decode-only/still-only statements to actual M26
  support.

### Fixed

- Portable Linux binaries no longer require GLIBC newer than 2.35: release
  builds pin Ubuntu 22.04, `scripts/check-glibc-compat.sh` guards the symbol
  baseline and rejects `GLIBC_PRIVATE`, and Debian 13 runtime/.deb smoke tests
  verify startup and skill extraction.
- MP3 decoding now trims LAME delay/padding for CBR and VBR (matching encoded
  sample count); FLAC preserves 8/16/24-bit depth, 1-8 channels, and 8-192 kHz
  rates; Ogg Vorbis/Opus retain exact sample framing and gapless trims.
- JPEG files with Adobe CMYK/YCCK or 12/16-bit lossless grayscale samples no
  longer fail unsupported during decode.

## [1.3.0] - 2026-12-17

### Added

- M25 open codecs, precision inspection commands, and zero-trial skills
  (ADR 0025):
  - Pure-Rust, bounded JPEG still encode/decode (quality 1..=100, CLI default
    85; grayscale expands to RGBA8; malformed input typed), `ContainerFormat`
    JPEG probing, session-scoped atomic `codec jpeg <input> <output>
    [--quality 1..=100]` PNG <-> JPEG conversion, and `codec frames` JPEG
    decoding to one PNG frame.
  - Deterministic pure-Rust Ogg page muxer/parser (CRC32, lacing, BOS/EOS,
    serial, granule positions, bounded pages/bytes) with Ogg Opus encode
    (48 kHz mono/stereo PCM16, library quality 0..=100, CLI default 80, 20 ms
    CELT-only frames, `OpusHead`/`OpusTags`, deterministic output), Ogg Opus
    decode (pre-skip, bounded), and pure-Rust Symphonia Ogg Vorbis decode
    (PCM16 mono/stereo, bounded); `decode_ogg` auto-detects Opus/Vorbis and
    unknown Ogg codecs fail typed `unsupported`. Vorbis encoding remains
    unsupported. Session-scoped atomic `codec ogg <input> <output>
    [--quality 1..=100]` converts WAV -> Ogg Opus (`.ogg`/`.opus`) and Ogg
    Opus/Vorbis -> WAV; `ContainerFormat` Ogg probing reports sample
    rate/channels.
  - Session-scoped atomic `codec convert <input> <output> [--quality 1..=100]
    [--bitrate KBPS]`: still-image conversion among PNG/JPEG/WebP targets from
    PNG/JPEG/WebP/GIF (first frame), and audio conversion from
    WAV/MP3/FLAC/Ogg Opus/Vorbis to WAV/MP3/FLAC/Ogg Opus. Defaults: JPEG
    quality 85, Ogg Opus quality 80, MP3 bitrate 192 (32..=320); `--quality`
    only applies to JPEG/Ogg targets and `--bitrate` only to MP3;
    inapplicable flags and unsupported input/target combinations fail typed
    `invalid_argument` with no partial output.
  - `codec probe` adds an additive `info` object from `MediaInfo`
    (container, dimensions, frame rate/count, duration, has_video/has_audio,
    audio sample rate/channels/sample frames/duration, optional codec labels)
    while keeping `format`; `codec capabilities` reports JPEG and Ogg formats
    (Ogg Vorbis decode-only) and `.jpg`/`.jpeg` render output.
  - Render output accepts `.jpg`/`.jpeg` for single-frame silent JPEG stills
    (`--video-quality 1..=100` controls JPEG quality when given; otherwise the
    resolved encoding default/preset applies, default 85). Engine asset support
    adds `jpg`/`jpeg` still images and `ogg`/`opus` audio (Ogg Opus/Vorbis
    decode) for asset import/relink/validate, image nodes/timeline image
    clips, timeline audio mixing, `timeline audio`, and `audio analyze`.
  - Global non-mutating `font list [--contains TEXT]` loads the render font
    source and returns `source`, `face_count`, `family_count`, sorted
    (optionally case-insensitive substring-filtered) `families`, applied
    `contains`, `ninocut_fonts`, and `sources`; invalid explicit
    `NINOCUT_FONTS` fails typed `invalid_argument`.
  - Global non-mutating `text measure` (`--content`, `--font-family`,
    `--font-size`, `--font-weight`, `--line-height`, `--letter-spacing`,
    `--align`, `--max-width`, `--box-size auto|W,H`, `--anchor X,Y`,
    `--anchor-mode legacy|pivot`) returns measured layout/line boxes,
    effective box, `local_bounds`, clipped line count, and serialized
    `TextWarning` objects (`kind` `missing_font`/`missing_glyph`/`truncated`/
    `clipped`; render warnings map the last two to `text_truncated`) without
    rasterizing; a set `--max-width` is the auto box width.
  - Session-scoped non-mutating `animation evaluate <NODE> [--clip ID]
    [--path PATH] [--frame N|--time TIME] [--fps RATE] [--project FILE]`
    samples active scene animation at a timeline frame/time or one clip over
    its inclusive range (clip-local values subtract clip start; inactive clips
    return empty values), with optional exact path filter.
  - Capabilities add implemented paths `codec.jpeg`, `codec.ogg`,
    `codec.convert`, `font.list`, `text.measure`, and `animation.evaluate`
    with global non-mutating classification for `font.list`/`text.measure`
    and non-mutating session classification for `codec.probe` and
    `animation.evaluate`.
  - `skills/editor-cli/SKILL.md` opens with a zero-trial playbook: first
    discovery commands, copy-paste minimal project -> node/text -> animation
    -> audio -> render workflow, decision trees (anchor mode, animation value
    kind, codec/command), exact error/exit-code table derived from the CLI
    source, and common pitfalls. All eight skills, `skills/README.md`,
    `docs/codecs.md`, `docs/editor-cli.md`, README, ROADMAP, SECURITY/security
    docs, and `crates/ninocut-codec/README.md` updated; exactly eight
    `SKILL.md` files remain and the capability-path index covers every
    implemented path (including the six M25 paths).
  - Reconciled M23/M24 documentation inaccuracies: capabilities filter takes a
    single canonical dotted path argument, `render start --dry-run` returns an
    empty `warnings` array for a valid plan (invalid combinations are typed
    errors), `--audio`/`--normalize-audio` apply to MP4 and WebM while
    GIF/WebP reject audio/normalize/audio-bitrate, and codec vs render error
    exit-code mapping is documented exactly.

## [1.2.0] - 2026-12-17

### Added

- M23 editor ergonomics, text diagnostics, animation/render/audio controls
  (ADR 0023):
  - Font discovery with system fonts, bundled directories, embedded OFL Noto
    fallback, comma-separated family fallbacks, weight-suffix aliases
    (`Orbitron Black` -> Orbitron 900), explicit `NINOCUT_FONTS` override,
    `status --json` font report (`source`, `faces`/`face_count`,
    `families`/`family_count`, `family_names`, `ninocut_fonts`,
    `sources`, optional `error`), and `--help` environment documentation.
  - Text auto-size (`box_size` absent or `"auto"`, measured metrics for
    bounds and painting), fixed-box clipping, and distinct `missing_font`,
    `missing_glyph`, and `text_truncated` warning codes replacing the
    generic text warning.
  - Optional node `anchor_mode` (`legacy` default, `pivot` with
    normalized pivot bounds and consistent scene/HTML/render/animation
    behavior), `node create/update --anchor-mode`, `node show/bounds
    --frame/--fps`, and path fill-rule input aliases canonicalized to
    `non_zero`/`even_odd`.
  - Animatable model paths `style.color`, `style.font_size`,
    `style.letter_spacing`, `size`, `corner_radius`, `stroke.width`,
    `stroke.color`; easing aliases `ease`, `ease-in`, `ease-out`,
    `ease-in-out`, `back-in`, `back-out`, `back-in-out`; channel
    modifiers `loop`/`ping_pong` (max one per channel, optional traversal
    `count`); validation hints for out-of-range keyframes.
  - Animation CLI `clip update`, `clip duplicate`, `clip stagger`,
    `channel shift`, and `modifier list/add/remove`.
  - Render controls `--strict-warnings` (alias `--fail-on-warning`),
    `--video-quality 1..=100`, `--audio-bitrate 16..=192` kbps,
    `--encoding-preset web|balanced|high` (exact defaults web 55/96,
    balanced 70/128, high 85/168), `--normalize-audio` with
    `--target-lufs` (default -14, peak ceiling -1 dBFS), split workers
    honoring preview/draft scaling, and file-size/linear-light help notes.
  - `capabilities --json` per-command flags metadata generated from clap;
    `project validate --stats`; `inspect --frame --values`;
    `inspect --timeline --sheet` contact sheet + manifest; `timeline audio`;
    `audio synth` deterministic 48 kHz stereo PCM16 WAV waveforms/SFX
    presets; `audio analyze` peak/RMS/LUFS/clipping metrics.
  - Bounded CPU offscreen effects (blur/shadow/glow/color adjust) on
    content-bounds + reach regions with byte-identical parity; verified
    performance/cache/limiter behavior documented in skills.
- M24 expanded native codecs, precision AI commands, and self-teaching skills
  (ADR 0024):
  - Pure-Rust, bounded, deterministic `ninocut-codec` primitives for animated
    GIF (deterministic palette quantization, 128 alpha threshold, rational
    centisecond delays, optional infinite loop, disposal-aware RGBA decode),
    lossless WebP still encode and still/first-frame decode, MP3 CBR
    encode/decode (ID3v2-prefixed decode, mono/stereo, 8-48 kHz MPEG rates,
    32-320 kbps requested with legal bitrate snapping, no gapless trim), and
    lossless PCM16 FLAC (mono/stereo 8-96 kHz exact, single-threaded
    deterministic); probe metadata for GIF/WebP/MP3/FLAC.
  - CLI codec commands: session-scoped `codec gif <input-dir> <output.gif>
    [--fps RATE default 30] [--once]`, `codec webp <input> <output>`,
    `codec mp3 <input> <output> [--bitrate KBPS default 192, range 32..=320]`,
    `codec flac <input> <output>`; `codec frames` decodes GIF/WebP plus
    AVI/MP4/WebM/Matroska subset; `codec probe` recognizes GIF/WebP/MP3/FLAC;
    global `codec capabilities` reports formats, encode/decode availability,
    limits, and `render_outputs`.
  - Engine asset support: GIF/WebP assets decode as first-frame images for
    image nodes and timeline image clips; MP3/FLAC audio works in timeline
    mixing and `audio analyze`; `asset import`/`asset relink`/`project
    validate` accept `png, gif, webp, glb, gltf, mp4, webm, avi, wav, mp3,
    flac`.
  - Render output formats chosen by extension: `.mp4` (H.264/AAC or PCM),
    `.png` (single frame), `.webm` (VP9/Opus or silent VP9; single-process
    only, split rejected), `.gif` (animated, loop infinite, silent; rejects
    explicit audio/normalize/split), `.webp` (single-frame lossless);
    unsupported combinations fail typed. `render start --dry-run` validates
    project/range/format/audio plan/encoding/fonts and returns a `dry_run:
    true` plan with no writes/directories. Render summaries include
    `format`, `video_codec`, and `audio_codec`; WebM audio/quality mapping
    is reported in `encoding`.
  - Precision bulk CLI: atomic `node import <FILE> [--parent ID]
    [--replace]` (array or `{"nodes":[...]}` full Node JSON);
    deterministic filtered `node query` (`--kind`, `--parent`/`--root`,
    `--name-contains`, `--visible`, `--animated`, `--has-masks`,
    `--has-effects`, `--frame/--fps`) returning preorder bounds/effective
    state/`text_metrics`; `animation clip import <NODE> --file FILE
    [--replace]`; `animation channel set-keyframes <NODE> <CLIP> --path PATH
    --file FILE [--create]` preserving channel modifiers.
  - `capabilities --json [COMMAND]` filter now includes command flag
    `aliases` and marks M24 paths implemented (codec.gif, codec.webp,
    codec.mp3, codec.flac, codec.capabilities, node.import, node.query,
    animation.clip.import, animation.channel.set-keyframes).
  - Rewritten/expanded exactly eight bundled skills + `skills/README.md` with
    codec/render workflows, bulk authoring examples, errors/exit codes,
    capability-path index, and `crates/ninocut-cli/tests/skills_coverage.rs`
    enforcing exactly eight skills, full implemented-capability coverage, the
    help notice/env docs, and capability metadata; new `docs/codecs.md`;
    updated `docs/editor-cli.md`, README, ROADMAP, SECURITY/security docs.

### Fixed

- Loopback marketplace mock servers force accepted sockets to blocking mode
  with timeout retries, eliminating a Windows CI race that could return a
  spurious 404 for mock metadata requests.
- Text clipping in fixed-size boxes now reports `text_truncated` with hidden
  line counts and auto-size text uses measured bounds instead of estimated
  bounds; legacy anchor behavior remains unchanged while `anchor_mode: pivot`
  opts into single-pivot semantics.

### Changed

- `audio analyze <FILE>` accepts WAV, MP3, and FLAC files plus decoded audio
  streams from MP4, AVI, WebM, and Matroska containers; asset extensions now
  include GIF, WebP, MP3, and FLAC.
- `status --json` `fonts` reports the actual full field set (`source`,
  `faces`, `face_count`, `families`, `family_count`, `family_names`,
  `ninocut_fonts`, `sources`, optional `error`); `NINOCUT_FONTS` override
  failures make render/inspect fail typed `invalid_argument` while `status`
  succeeds with `fonts.error`.
- `render start --encoding-preset` exact mapping documented and reported in
  `encoding` (web = quality 55 + 96 kbps, balanced = 70 + 128, high = 85 +
  168); explicit `--video-quality`/`--audio-bitrate` override preset values;
  `--audio-bitrate` AAC range is 16..=192 kbps.
- Skills enforce exactly eight `SKILL.md` files + README and literal coverage
  of every implemented capability command path; README release wording matches
  the skills ZIP and plugin SDK ZIP assets.

### Fixed

- Reconciled M23 skill/doc text with actual M23 CLI behavior: modifier add
  errors `invalid_state` when a channel already has a modifier, requires an
  existing channel, rejects `--count 0`, stores serialized `type: "ping_pong"`
  with CLI `--type loop|ping-pong` (alias `ping_pong`), and list supports
  `--path`; replaced the generic text warning with the distinct
  `missing_font`/`missing_glyph`/`text_truncated` codes; corrected font status
  fields, `NINOCUT_FONTS` error behavior, encoding preset mapping, audio
  analyze formats, and asset extension lists.
- Preserved the `ninocut --help` AI-agent `--get-skills` notice in docs and
  skills; clarified that legacy double-anchor bounds remain only in
  `--anchor-mode legacy` and that pivot is recommended for new layouts.

- Effect-only plugin marketplace and SDK (M22, ADR 0017): plugins are
  sandboxed WASM effects built with a self-contained SDK; no native DLLs or web
  plugins remain. Plugin repos use `marketplace.json` (`ninocut.plugin/v2`,
  `type: "effect"`, exactly one effect, typed float params), `effect.ncut`,
  README, topic `NinoCut-marketplace`, and GitHub releases tagged
  `v<semver>` carrying `plugin.wasm`. A GitHub Actions workflow rebuilds the
  root `marketplace.json` index hourly (search API, 100/page, >=6s spacing,
  10 requests/min and <=1000 results) and commits changes to `main`.
  `plugin marketplace-refresh` compares the upstream contents `sha` with the
  local cache and downloads only on change; `plugin search` searches the local
  cache; `plugin marketplace-info`/`marketplace-versions` read repo metadata
  and releases (latest first); `plugin marketplace-install`/`-update`
  install pinned/latest `plugin.wasm` with SHA-256 (when provided) and BLAKE3
  checks plus rollback. `render --effect-params` accepts hex bytes or a JSON
  object packed as little-endian f32 params. The SDK folder includes a pure
  Rust builder (`Build.exe`/`build`) that validates metadata/README and
  compiles the deterministic mini-shader DSL (constants, expressions,
  comparisons/ternary, params, neighbor `sample_*`, math builtins) to WAT/WASM
  in-process, a template project, tutorial `docs/plugin-development.md`, and
  `NinoCut-<version>-plugin-sdk.zip` as the sixth release asset (containing
  prebuilt `Build.exe`/`build`, `README.md`, `TUTORIAL.md`, and the template).

### Removed

- Removed the native C ABI plugin host/libloading feature and broad
  capabilities/permissions, plus the Ed25519 signed file-based marketplace
  index, trust-key flags, and `plugin marketplace-publish`. `plugin
  marketplace-publish` now reports `not_implemented`.

## [1.1.0] - 2026-12-16

### Removed

- Removed the optional `mcp` command, `ninocut-mcp` crate, and MCP stdio
  bridge. Agents use the JSON CLI directly, for example through PowerShell,
  instead of an MCP layer.
- Removed the legacy implicit single-project session file (`session.json` /
  `NINOCUT_SESSION_FILE`), the no-ID project fallback, and the v2 global
  session record store. Session-scoped commands now fail typed unless an active
  session ID is supplied.

### Added

- `ninocut --get-skills --dir <PATH> [--json]` extracts the eight embedded
  agent skill directories plus `README.md` directly into the chosen directory
  (no session required) and exits; `ninocut --help` now starts with an AI-agent
  notice pointing to that command, and `get-skills` is exposed through
  `capabilities --json`.
- Restyled usage benchmark SVG (`docs/usage-benchmark.svg`): a 920x556 dark
  card with branded header mark, latest-release badge, at-a-glance snapshot
  strip (per-instance RAM, whole-machine CPU, GPU memory), side-by-side memory
  and CPU charts, gradient bars with glow, animated bars and value labels,
  masked dot texture, and grouped numeric labels. The deterministic SVG
  generator emits the same design for future benchmark runs.
- M19 engine features in current-frame HTML export (ADR 0014 amendment):
  `path` nodes emit semantic inline SVG `<path>` geometry with documented
  `approximate` parity and per-node raster fallback for effects/masks/degenerate
  bounds/zero-area; enabled node masks, native gradient fills/strokes on
  rect/ellipse nodes, `color_adjust`/`glow` effects, and non-normal blends use
  per-node NinoCut PNG tiles with `masks`, `masks_ancestor` (descendants of a
  masked node), `fill_gradient`, `stroke_gradient`, `effect.color_adjust`,
  `effect.glow`, `effect.blur`, `effect.shadow`, and `blend_mode` features.
  Generic scalar/color/transform/bool channels (including `PropertyPath::GenericBool`
  mask flags) appear in animation comments and sampled values. New
  `SceneRenderer::export_html_frame_with_timeline` / `HtmlTimelineMetadata`
  attach track mute/locked/solo/gain/pan and active video/audio clip
  timing/fade/gain/transition metadata to the document comment, report
  (`timeline` optional field), overlay comments, and CLI payload; `slide` and
  `dip_to_color` transitions are rendered into overlay tiles with transition
  metadata. Schema `ninocut.htmlframe/v1` allows optional `timeline`.

- Current-frame HTML export with parity metadata (M18, ADR 0014):
  `project export-html` now exports the complete frame at `--frame` (default
  0), `--fps`, and `--backend` through the real animation, asset, HTML-state,
  font, and timeline-overlay pipeline. Scene nodes and overlays remain
  individually addressable elements with stable data attributes; shapes,
  images, and HTML nodes use semantic DOM/CSS while incompatible content
  (native text, video, Mesh3D, native effects, non-normal blends, timeline
  overlays, and HTML nodes with native effects/blend) uses cropped per-node
  NinoCut PNG tiles, never a whole-frame image. Deterministic
  `ninocut:frame`/`ninocut:node` JSON comments carry sampled state, all
  animation clips/channels/keyframes/easing, and predictive segment details.
  The CLI JSON payload adds `schema`, `frame`, `fps`, `time`, `width`,
  `height`, `backend`, `overlays`, `parity` counts, and `warnings`; see
  `schemas/html-frame-export.schema.json` (`ninocut.htmlframe/v1`). Exports
  remain inert and offline with PNG data URIs and no scripts or remote URLs.
  Browser byte-parity is not claimed; parity is reported per node/feature.
- Normal-editor engine model extensions (M19, ADR 0013): scenes gain additive
  node masks (`masks`: rect/ellipse/polygon shapes with transform, feather,
  invert, opacity, combine modes and stable ids), native linear/radial gradient
  fills and strokes (`material.fill_gradient`, `material.stroke_gradient`),
  a vector `path` node kind (move/line/cubic/close commands, nonzero/even-odd
  fill rules, deterministic 16-segment cubic flattening, centered round
  strokes), and `color_adjust` plus `glow` effects. Timeline clips gain
  `fade_in`/`fade_out` durations, tracks gain `gain`/`pan`/`solo`, transitions
  gain `slide` and `dip_to_color`, and `ninocut-engine` adds the deterministic
  48 kHz stereo `mix_timeline_audio` mixer (caller-supplied PCM16 buffers,
  clip/track gain, pan, fade envelopes, mono/stereo linear resampling,
  deterministic clamping and PCM16 conversion). `PropertyPath::GenericBool`
  and documented generic channel names animate mask, gradient, and effect
  parameters through the renderer. All additions preserve existing scene,
  project, snapshot, and timeline JSON defaults and content hashes; scene,
  project, and checkpoint schemas are updated together. GPU-selected renderers
  report `gpu_cpu_fallback` for the new CPU-reference features.
- Full AI-agent-first editor CLI (M21, ADR 0015 as amended): strict folder-owned session IDs are required and enforced for every editor command, with shared project resolution, session-contained file inputs/asset sources/outputs, atomic saves, and watcher notifications. Top-level `node` now covers all M19 fields: create/list/show/bounds/tree/update/delete/duplicate/reparent/reorder, `node effect add|update|remove|list` for Blur/Shadow/ColorAdjust/Glow, `node mask add|update|remove|list` for rect/ellipse/polygon masks, native linear/radial `fill_gradient`/`stroke_gradient` (JSON or structured flags, solid/gradient mutual exclusion), and `path` nodes with commands JSON/file, closed, and fill-rule fields. `asset` adds list/import/remove/relink/info with session-contained deterministic atomic copies; `animation` adds clip/channel/keyframe operations over all paths including `generic.bool:<name>` and documented M19 generic channels; `timeline` adds fades, track gain/pan/solo, slide/dip transitions, and full track/clip/transition/marker editing; CLI timeline MP4 audio mixing delegates to the deterministic engine mixer honoring gain/pan/fade/solo. `project` adds strict `info`, `update`, `validate` diagnostics, `save`, `state --list`, and M18 `export-html --frame/--fps/--backend` coverage; legacy `project add-node` remains and delegates to the shared node path. Added `docs/editor-cli.md`, updated ADR 0015, ROADMAP M21, README/skills, and integration tests in `crates/ninocut-cli/tests/editor_cli.rs` and `crates/ninocut-cli/tests/editor_cli_m21.rs`. CLI parsing/dispatch runs on a dedicated larger-stack worker thread to keep the expanded command surface safe on Windows debug builds.
- Native input media decoding and FFmpeg removal (M14): scene video nodes,
  timeline video/audio clips, and inspect video references now decode through
  `ninocut-codec` (native MP4 MJPEG/H.264 + AAC/PCM, MJPEG AVI, VP9/Opus
  WebM, PCM16 WAV) with deterministic 48 kHz stereo timeline mixing. The
  bundled FFmpeg sidecar archive, installer extraction, legacy `ninocut-video`
  crate, CI FFmpeg dependency, and CLI runtime FFmpeg dependency were removed;
  Matroska DocType is accepted for the VP9/Opus subset and the portable EXE is
  now purely native.
- Native MP4 render export (M14): `render start` MP4 output and daemon render
  jobs now encode native H.264 with AAC-LC (or no audio) through
  `ninocut-codec` instead of FFmpeg; normal and `--split` renders remain
  byte-identical. Rendering and media decoding no longer require FFmpeg.
- Native VP9/Opus WebM (M14): `ninocut-codec` now encodes and decodes native
  VP9 video and Opus audio in a deterministic in-repo WebM/EBML subset using the
  pure-Rust `rusty_vp9` 0.3.0 and `rusty-opus` 1.2.1 crates. New `codec webm`
  command encodes PNG sequences with optional Opus WAV audio; `codec frames`
  decodes native WebM to PNG frames and WAV audio; `codec probe` reports
  `webm`.
- Folder-owned session hardening (M20, ADR 0016): `session start --folder DIR`
  requires an existing non-root directory and never creates it; one live session
  and one project per canonical folder; durable state/snapshots live under
  `<folder>/.ninocut/`; a per-session Rust watcher (`__session-watch`, loopback
  token IPC, no new runtime) autosaves dirty state about every 3 seconds and
  flushes on stop; `session stop` waits for a successful final save and exits;
  dead watchers are detected and recovered; new sessions resume saved state;
  `--label` and `session update --id ID --label LABEL` add metadata reported by
  `session list/show` with watcher pid/status and save time/seq/hash; project
  saves are atomic temp+fsync+rename; `render/capture/codec/ai` output and
  media paths stay inside the session folder.
- Adaptive per-session resource limiter: `session start` now defaults to auto
  mode (periodic system/process sampling, minimum allocation floor, fair share
  across live sessions), supports `--no-limit`, `--limit-ram SIZE`,
  `--min-ram SIZE`, and `--sample-seconds N`, and persists the policy in the
  session record. `resources --session-id` evaluates the live plan, and
  render/capture reports include a limiter section; under memory pressure the
  frame cache is evicted down to the adaptive budget and frame pacing is
  throttled without changing rendered output.
- Simple installation and update flow: `NinoCut-Setup.exe` is the same engine
  binary under the installer name and defaults to `install` (including direct
  `--path DIR` targeting), `NinoCut-Portable.exe` runs as a single
  self-contained portable EXE with embedded fonts and native media codecs, and
  `ninocut update` fetches the latest GitHub
  release automatically (checking the latest tag with `--check`, downloading
  and verification-staging the release asset, and scheduling the separate
  updater helper when launched from an installed engine).
- Release artifact set (M16): GitHub releases publish five files:
  `NinoCut-Setup.exe`, `NinoCut-Portable.exe`,
  `NinoCut-<version>-linux-x86_64.tar.gz`,
  `ninocut_<version>_amd64.deb`, and `NinoCut-<version>-skills.zip` (the
  bundled `skills/` tree, archived deterministically from the release commit
  and validated for `skills/README.md` and all eight `SKILL.md` entries).
  Checksums and provenance stay verified inside the release workflow.
- Automated usage benchmark: a `Usage Benchmark` workflow runs after every
  successful `Release` workflow (and on manual dispatch), launches 10, 50, and
  100 concurrent NinoCut instances idle and under active render load on a clean
  Windows runner, measures RAM/CPU/GPU usage, commits
  `docs/usage-benchmark.json` and a custom SVG graph with the latest release
  version, and embeds the graph below the README statistics.
- Bundled offline AI audio inference runtime (M15): providers can set the
  additive field `runtime: "bundled"` to run an installed model locally with
  no network or subprocess. Kokoro-82M and Kitten TTS Nano 0.8 ONNX run through
  `tract-onnx` with `misaki-rs` US gold grapheme-to-phoneme conversion
  (no espeak/native dependency); the pinned Kokoro and Kitten graphs receive
  validated tract-compatibility rewrites for shape tuples, fractional
  Resize/STFT/alignment constructs, constant shape fragments, and Kitten's
  fixed random seeds and batch-1 LSTM lengths. Whisper
  tiny/base/small/medium/large-v3 run through `candle` CPU safetensors loading
  with a local Slaney mel filterbank and byte-level BPE greedy decoder;
  Parakeet TDT 0.6B v2 runs through `tract-onnx` with in-memory ONNX
  normalization for omitted Pad inputs and tract-compatible F32 position/mask
  rewrites, the NeMo log-mel frontend (ONNX with deterministic pure-Rust
  fallback), external-data encoder, and TDT greedy decoder. The pinned
  `tract-linalg` 0.22.6 crate is vendored in `vendor/tract-linalg` with its
  MIT/Apache-2.0 notices to patch the x86_64 FMA 16x5 store fast path: it now
  checks the row stride before using the contiguous store path, fixing
  corrupted NCHW Conv output on FMA/AVX2-only CPUs and keeping TTS/STT
  deterministic across CPU feature levels. Bundled inference
  runs on a dedicated scoped worker thread with a 64 MiB stack. TTS returns
  24 kHz mono PCM16 WAV; STT accepts PCM16 WAV and resamples to 16 kHz.
  Model loads re-verify manifest schema, kind, runtime, identity, safe paths,
  and every file's SHA-256. `ai models presets`/`install-preset` cover the
  curated Kokoro, Kitten, Whisper, and Parakeet presets with immutable
  commit-revision URLs and SHA-256 hashes (no metadata API round trip; each
  preset file record includes its additive `revision` field); `ai models install`
  now streams downloads to staging files instead of buffering whole files in
  memory. The HuggingFace resolver requests `?blobs=true` and reads the live
  LFS `sha256` metadata shape (while keeping legacy `oid` support). ADR 0012.
- Repository and GitHub automation (M17): MIT license, professional README with
  badges and Star History, repository metadata/topics, issue and PR templates,
  contributing/security/code-of-conduct guides, code owners, Dependabot, a
  Windows+Linux release workflow with manual tag/description inputs, and an
  automated OpenCode PR review workflow. Pull request review rules were added to
  `AGENTS.md`.
- Native AAC-LC audio (M14): `ninocut-codec` encodes PCM16 to AAC-LC
  access units with `rusty_aac` and muxes `mp4a`/`esds` audio into native
  H.264 MP4 files with an edit list for encoder priming and exact duration.
  `codec h264 --audio-codec aac|pcm` selects native AAC or PCM16 audio, and
  `codec frames` decodes AAC-LC back to PCM16 WAV.
- Native H.264 MP4 (M14): `ninocut-codec` now encodes and decodes
  Constrained Baseline H.264 in native `avc1`/`avcC` MP4 with optional PCM16
  audio, using the pure-Rust `rusty_h264` crate. RGBA converts to BT.709
  limited-range 4:2:0 YUV and back; odd frame dimensions are edge-padded and
  cropped on decode. The new `codec h264` command encodes a PNG sequence and
  `codec frames` decodes both MJPEG and H.264 native MP4 files.
- Cross-platform install layout: engine and updater file names are
  platform-aware (`ninocut`/`ninocut-updater` on Unix), the default root
  resolves through `XDG_DATA_HOME` or `$HOME/.local/share` on Unix, and Unix
  user PATH registration uses an idempotent marked block in `~/.profile` with
  exact removal on uninstall. GitHub Actions now runs workspace checks and
  tests on `ubuntu-latest` in addition to Windows.
- Native MJPEG/PCM16 MP4 decoding and extraction: `ninocut-codec` exposes
  `decode_mjpeg_mp4` with checked box, table, and sample bounds, and
  `codec frames` now accepts native MJPEG/PCM MP4 files in addition to MJPEG
  AVI, writing PNG frames and extracting PCM16 audio to WAV with `--audio`.
  H.264/AAC and WebM still use FFmpeg.

## [1.0.0] - 2026-12-15

### Added

- Concurrent folder-scoped sessions (M12, ADR 0011): `session start/list/show/stop`,
  stable session IDs, a `sessions/` store, global `--session-id`, folder
  containment for project and output paths, and legacy `session.json`
  compatibility.
- Scene-to-HTML export (M13, ADR 0009 first stage): `project export-html`
  writes an inert, deterministic HTML/CSS document with stable `data-node-id`
  attributes, escaped text/styles, and diagnostics for unsupported node kinds.
- Native codec foundation (M14, ADR 0010 first stage): `ninocut-codec` with
  RGBA8 frames, deterministic PNG/PNG-sequence, APNG encode/decode, MJPEG AVI
  encode/decode with optional PCM16 soundtrack extraction to WAV, PCM16 WAV
  I/O, and magic-byte probing. H.264/AAC and MP4/WebM still use FFmpeg.
- TTS/STT provider client (M15 first stage): `ninocut.ai/v1` config,
  `ai providers`, `ai tts`, and `ai stt` against user-configured HTTP(S)
  endpoints with optional bearer keys, redacted reports, and size limits.
  HuggingFace model download/local inference remains pending.
- Removed the embedded Boa JavaScript runtime and `ninocut-js` crate (M13,
  ADR 0009). `project run-script` still parses its legacy flags but returns a
  typed `not_implemented`; HTML/CSS, native presets, and explicit states are
  the authoring path.
- AI model installer: `ai models install/list` downloads model files from a
  JSON manifest, verifies SHA-256, rejects traversal/duplicate paths, publishes
  atomically, and lists installed models. `ai models resolve` builds a manifest
  from HuggingFace LFS SHA-256 metadata. Providers can run a user-installed
  local model CLI via a `command` bridge with text/input/output placeholders;
  a bundled model runtime remains pending.
- Workspace test matrix is 845 tests after removing the JS suite.

## [0.1.1] - 2026-12-15

### Added

- Initial documentation set: `README.md`, `ROADMAP.md`, `AGENTS.md`,
  and `CHANGELOG.md`.
- Cargo workspace with `ninocut-core` and `ninocut-cli`.
- `ninocut` CLI skeleton with the planned command surface: engine lifecycle,
  projects, rendering, capture, inspection, checkpoints, plugins, installation,
  updates, and uninstall.
- Implemented scaffold commands: `version`, `status`, and `capabilities`.
- Machine-readable CLI envelope `ninocut.cli/v1`, stable error codes, and the
  reserved exit-code map.
- CLI integration tests for the JSON contract, stub behavior, capability
  discovery, and machine-readable usage errors.
- Shared core contracts: rational frame rates/time, stable node/asset IDs,
  linear color conversion, 2D/3D geometry, and the error/exit-code model.
- Scene graph (`ninocut.scene/v1`): stable IDs, hierarchy, transforms, opacity,
  blend modes, materials, text/image/video/HTML/mesh nodes, validation,
  deterministic traversal, world bounds, BLAKE3 content hashes, snapshots, and
  asset reference collection.
- Animation (`ninocut-anim`): keyframe channels for position/rotation/scale,
  opacity, visibility, fill color, generic channels, linear/step/Bezier easing,
  clips, rational-time evaluation, timeline tracks/clips/gaps/markers,
  transitions, and deterministic sampling.
- Headless rendering: CPU reference rasterizer and wgpu GPU renderer (offscreen
  Vulkan/DX12), solid/rounded/image layers, transforms, alpha compositing,
  blend modes, PNG frames, deterministic repeats, a real GPU adapter test, and
  a bounded LRU frame cache keyed by scene/asset hashes and render settings.
- Engine orchestration: scene-to-display-list conversion, group transforms,
  animation evaluation, image assets, text nodes, static HTML backgrounds/text,
  HTML element materialization into addressable scene nodes, scene scaling,
  machine-readable warnings, project documents with FPS/assets, and
  project-aware rendering.
- Video/audio: FFmpeg sidecar discovery/probing, raw RGBA encoding to MP4,
  MP4 frame decoding, audio segment decoding, PCM WAV buffers and mixing, AAC
  soundtrack muxing, and end-to-end render/decode/audio tests.
- Timeline playback: image and video clips composite over the scene, audio
  tracks mix into MP4, `render start --clip` exports a single clip, and a
  300-frame export test verifies audio sync within 50 ms.
- JavaScript: embedded Boa runtime with a sandboxed DOM subset, virtual timers
  and animation frames, seeded randomness, resource budgets, and
  `project run-script` mutating scene text, style, opacity, and visibility.
- HTML/CSS compiler: html5ever DOM, cascade/specificity/custom properties,
  flex/grid/block/absolute layout, text measurement hooks, style data,
  transitions/keyframes extraction, diagnostics, deterministic scene IDs, and
  `project materialize-html` for native group/rect/text scene nodes.
- Typography: cosmic-text shaping, Unicode line layout, wrapping/alignment,
  glyph rasterization, text measurement, font book loading, and deterministic
  output.
- Verification: RGBA frame I/O, SSIM/windowed SSIM, PSNR, DCT pHash, difference
  maps, technical scene checks, severity-sorted reports, contact sheets, and
  JSON report schemas.
- OpenTimelineIO: Rust schema model, rational time, tracks/stacks/clips/gaps/
  transitions/markers, media policy, unknown-field preservation, warnings, and
  round-trip tests.
- Plugins: manifest/capability/permission schema, checksum verification, local
  registry install/search/enable/disable/remove, a sandboxed WASM effect host
  with fuel/memory/output budgets, signed static marketplace indexes, and CLI
  integration.
- 3D: glTF/GLB import with meshes, PBR materials, skins, animations,
  cameras, and lights; deterministic CPU rasterizer with PNG textures,
  directional lighting, clipping, and skinning; Mesh3D nodes composite through
  the engine display list.
- Painting: filled ellipses, inside strokes, uniform solid CSS borders,
  CSS linear/radial gradients, box/text shadows, CSS transforms, and a
  deterministic separable box-blur approximation, with machine-readable
  GPU-to-CPU fallback warnings.
- GPU 3D: a headless wgpu forward renderer with depth, base-color/directional
  lighting, hierarchy transforms, skinning matrices, and animation playback;
  the engine lazy-initializes it for the GPU backend and falls back to the CPU
  rasterizer with a typed warning. Textures and point/spot lights remain CPU-only.
- 3D animation: glTF animation sampling (STEP/LINEAR/CUBICSPLINE), morph
  weights, normal/metallic-roughness/occlusion/emissive maps, point and spot
  lights with a deterministic light budget, and cube/plane/sphere primitives.
  Mesh3D nodes play their first animation on the shared timeline.
- Marketplace and native plugins: signed-index refresh/search/install/publish,
  local payload verification, and an opt-in native C ABI effect host. A test
  builds a real cdylib and runs its effect through the host.
- Scene video: `NodeKind::Video` now decodes a source frame per render
  frame, participates in the asset content hash, honors speed/source range and
  looping, and reports typed warnings for missing frames or asset conflicts.
- Interaction states: `project state` forces `:hover`, `:focus`, or `:active`
  on HTML elements, persists them in the project, includes them in render/cache
  keys, and clears back to byte-identical default output.
- Conformance: checked-in golden-frame hashes, 10,000-insertion cache bounds,
  a 1,000-frame repeat loop, deterministic importer fuzz mutations, and a CPU
  benchmark.
- Schema enforcement: every JSON CLI envelope is validated against
  `schemas/cli-envelope.schema.json` before it reaches stdout.
- Agent bridge and authoring: `mcp` serves MCP over stdio; `project add-node`
  creates rect/ellipse/text nodes; `project add-preset` attaches fade/slide/pop
  animation clips; `render start --effect-plugin` applies a sandboxed WASM
  effect plugin to every frame.
- Schemas and resources: draft 2020-12 JSON Schemas for documents/reports with
  validation tests; deterministic resource budget, admission/eviction, and
  multi-GPU split planning exposed through `resources`.
- Interchange and evidence: `project import-otio` converts and copies media;
  `inspect --evidence` writes issue crops, metrics, and manifests.
- Bundled fonts and self-install: Noto Sans (OFL) ships under `assets/fonts`;
  `install` from the running EXE embeds fonts, schemas, and all seven skills
  and records them in the uninstall manifest.
- GitHub publishing: public repo `theMikudev/NinoCut`; GitHub Actions builds
  `v0.1.0`, publishes `ninocut.exe` + SHA-256, and `install --github` verifies and
  installs the release without a token.
- Release evidence: `scripts/verify-install-matrix.ps1` records fresh install,
  idempotent reinstall, version update, failed-update rollback, and residue-free
  uninstall in `docs/install-matrix-report.json`. A 2-hour soak harness writes
  periodic cache/RSS/determinism evidence to `docs/soak-report.json`.
  The 2-hour run completed with 199,817 frames, 0 errors, 0 determinism
  mismatches, a 33.4 MB cache under the 32 MiB budget, and 48.8 MB peak RSS.
- Split rendering: `render start --split N` (alias `--split-jobs`) renders
  contiguous chunks in parallel worker processes, verifies exact frame files,
  and encodes them in global order with the same audio/quality pipeline.
  `NINOCUT_GPU_DEVICES` assigns adapters to workers; `NINOCUT_GPU_ADAPTER`
  selects an adapter by index or name for both 2D and 3D GPU renderers.
- Partial re-render: `Renderer::render_region` rasterizes only a pixel region
  byte-identically to a full render; the engine exposes `render_dirty`,
  `node_world_bounds`, and `dirty_rect_for_nodes`, with a full-render fallback
  and warning for blur/shadow effects.
- Bundled FFmpeg: the LGPL FFmpeg shared build (OpenH264) ships inside the CLI,
  is extracted next to the engine on every install, recorded in the uninstall
  manifest, and found without PATH. Encoder fallback picks OpenH264/MPEG-4 when
  libx264 is absent.
- Portable payload: `scripts/package-release.ps1` builds a release payload with
  optional LGPL FFmpeg sidecars, fonts, schemas, skills, and docs. A packaged
  payload was installed into a fresh directory, rendered with the bundled font,
  and removed by the manifest-driven uninstaller.
- Portable lifecycle: manifest-driven install from the running EXE or payload,
  user PATH ownership, idempotent reinstall, staged update helper, rollback,
  versioned app directories, uninstall with residue checks, and keep-user-data.
- Local daemon: loopback JSON protocol, token authentication, status/logs,
  single-active-job queue with progress/cancel, endpoint file, and hidden
  detached process mode launched without inherited handles.
- Project sessions: `project create/open/close` with a persisted session file,
  project-scene/asset loading, and rendering through the open session.
- Checkpoints: hash-verified scene snapshots created, listed, compared, and
  restored for project or scene files.
- CLI: real `render start` (PNG/MP4, timeline clips, single-clip export,
  optional WAV mux), `capture`, `inspect` (references and evidence packs),
  projects, HTML materialization, JavaScript execution, OTIO import,
  checkpoints, local and marketplace plugins, `resources`,
  install/uninstall/update, daemon lifecycle, logs, and capability discovery,
  all with JSON envelopes.
- GitHub release install: `install --github OWNER/REPO --tag v0.1.1`
  downloads a release asset over HTTPS, requires the GitHub digest or a
  same-release SHA-256, verifies it, and runs the downloaded installer. Public
  repositories need no token; private ones use `GITHUB_TOKEN` or
  `--github-token`.
- Build provenance: `version --json` reports `source_commit` and `build_id`
  when release CI sets them, and the release workflow rejects a binary whose
  commit does not match the tag.
- Scope planning: eight user requirements accepted; four landed in 1.0
  milestones and four moved to the post-1.0 backlog (concurrent folder sessions,
  HTML/CSS-only authoring, native Rust codecs, TTS).
- GitHub Actions: clean-runner PR tests, install matrix, short soak, and a
  weekly/manual 2-hour soak; tagged releases publish the EXE and SHA-256.
- Optional release signing: the release workflow signs the EXE with
  `signtool` when `CODESIGN_PFX_BASE64` and `CODESIGN_PASSWORD` exist.
- Seven bundled agent skills under `skills/`: video creation, rendering,
  HTML scenes, motion graphics, 3D scenes, visual inspection, and plugins.

### Fixed

- The security model now names `install --github` as the only network path
  instead of claiming no HTTP client exists, and documents that the downloaded
  installer is unsigned.
- Installed FFmpeg now carries `FFMPEG-SOURCE.txt` (source, license, hash), and
  the installer no longer extracts the unused `ffplay.exe`.
- The daemon caps the request reader before `read_line`, so an oversized
  loopback request cannot allocate unbounded memory.
- Native plugin descriptor strings are read with a bounded scan instead of an
  unbounded `CStr` scan before the 128-byte check.
- `install --json` reports the final manifest file count, including bundled
  assets and FFmpeg, instead of the smaller pre-bundle payload count.
- Corrected plugin test count (76), CLI integration test count (38), and
  destination counts in the roadmap and release matrix.

### Notes

- This is a pre-`1.0` implementation, not a finished release. Cross-layer
  per-pixel 3D depth, wipe transitions, GPU textures/lights, and dashed/mixed
  borders remain, as do the external independent-audit and code-signing gates.
  Clean Windows validation runs on GitHub Actions `windows-latest`; the local
  2-hour soak completed with 180,695 frames, 0 errors, 0 determinism
  mismatches, a 31.86 MiB cache, and 47.06 MiB peak RSS.
- Partial features report warnings instead of silently dropping content. Read
  `capabilities --json` and `ROADMAP.md` for the current truth.

## Release history

### 1.1.0 - 2026-12-16

Post-1.0 milestones M18-M21: current-frame HTML export with parity metadata
and per-node raster fallback, normal-editor engine model extensions (node
masks, native gradients, vector paths, color-adjust/glow effects, timeline
clip fades, track gain/pan/solo, slide/dip transitions, deterministic 48 kHz
engine audio mixing), folder-owned session watcher with strict session IDs and
resume, and the full AI-agent-first editor CLI under strict sessions. Also
includes the vendored tract-linalg FMA store fix for cross-CPU local AI
inference, the bundled skills zip release asset, the restyled usage benchmark
card, and the temporary-branch cleanup rule.

### 1.0.0 - 2026-12-15

First 1.0 release: closed engineering gate, folder-scoped sessions, HTML/CSS-only
authoring (Boa removed), native PNG/APNG/MJPEG AVI/WAV codecs, TTS/STT HTTP
providers with model install/resolve, 841 tests, 12/12 clean-runner matrix, and
completed 2-hour soak. Tag commit 8c3f8a5; asset SHA-256 a8867bfc....

### 0.1.0 - 2026-12-15

First tagged Windows release. Superseded by 0.1.1: its security document did
not yet describe `install --github`, and its evidence artifacts predated the
tag.

## Versioning policy

- The CLI envelope and every scene, report, checkpoint, and plugin schema carry
  their own version string.
- Within a schema major version, changes are additive. Breaking changes require
  a new schema version and a migration note.
- Changelog entries are written for users and agents: what changed, what is now
  possible, and what broke.