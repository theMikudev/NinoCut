---
name: ninocut-video-creation
description: End-to-end NinoCut workflow to create, author, bulk import, measure text/fonts, import user fonts, animate/evaluate, compose music/master audio, apply audio effect plugins, render (MP4/WebM/PNG/JPEG/GIF/WebP/MOV/OGV/IVF/HEVC) with v3 custom-sized effect plugin output/bounds, all-format split, and dynamic mastering, inspect, and iterate a video project with the headless JSON CLI, including full M28 codecs (VP8/AV1/HEVC/ProRes/Theora/HE-AAC/WebP/MP3/FLAC-32/Ogg/hardware framework), M35 DNxHD/DNxHR MOV (`codec dnx`), MXF VC-3/PCM (`codec mxf`), raw APV (`codec apv`), raw MPEG-2/MPEG-1 video decode-only v1 (`.m2v`/`.mpv`/`.m1v`), and raw AC-3/E-AC-3 and raw WavPack decode-only v1, dry-run plans, validation, contact sheets, and strict rendering.
---

# NinoCut Video Creation

Turn a project or scene into a verified MP4/PNG without a GUI. Every
project/media/output command needs an active folder-owned session id from
`ninocut session start --folder <existing-dir> --json`. Pass
`--session-id <ID>` on every command and keep source/output paths inside the
session folder. The CLI never creates the folder. Use `--json` and parse the
single `ninocut.cli/v1` envelope; check `ok`, `error`, `warnings`, and exit
code. Discover flags with `capabilities --json [COMMAND]` (do not guess).
For the complete reference and zero-trial playbook see the `editor-cli`
skill, `docs/editor-cli.md`, and `docs/codecs.md` (codec formats, limits,
render/asset support). Discover flags with `capabilities --json [COMMAND]`
and codec facts with `codec capabilities --json`.

## 1. Session and project

```pwsh
ninocut session start --folder D:\Projects\My-Video --label edit --json
ninocut project create "My Video" --session-id <ID> --json
ninocut project open D:\Projects\My-Video\project.json --session-id <ID> --json   # only if reopening
ninocut project update --width 1920 --height 1080 --fps 30 --background "#0b1020" --session-id <ID> --json
ninocut project info --session-id <ID> --json
```

Only one live session and one project are allowed per canonical folder; state
and snapshots live under `<folder>/.ninocut/`. A new session resumes the last
saved state. The watcher autosaves about every 3 seconds and on stop; always
finish with `ninocut session stop --id <ID> --json`. Never hand-edit
`project.json`; if it was edited externally, run `project validate --stats`
and render again.

## 2. Import assets and author the scene

`asset import SOURCE --id ID` copies media into `<project>/assets/` atomically;
SOURCE must stay inside the session folder. Supported extensions: `png`,
`gif`, `webp`, `jpg`, `jpeg`, `glb`, `gltf`, `mp4`, `webm`, `avi`, `ts`, `flv`, `wav`,
`mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`, plus image extensions `cur`, `xbm`, `xpm`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `emf`, `wmf`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `qoi`, `jxl`, `jp2`, `j2k`, `j2c`, `jph`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd` where supported by the engine. PNG/JPEG/AVIF/HEIC/HEIF/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba)/QOI/JPEG XL/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph`; `.jph` decode-only)/Netpbm/PSD and single-frame GIF/WebP are still
images; multi-frame GIF/WebP store all frames/delays/loop metadata and animate
deterministically on image nodes (playhead time) and timeline image clips
(clip source time); finite loops hold the last frame. MP3/FLAC/Ogg Opus/Vorbis/FLAC
and raw AC-3/E-AC-3 (decode-only v1; `.ac3` kind `audio_ac3`, `.ec3` kind
`audio_eac3`; mono through 5.1 WAV/SMPTE order without downmix, E-AC-3
primary substream 0 only), and raw WavPack `.wv` (decode-only lossless v1 via
pure-Rust `wavicle` 0.1.0; kind `audio_wavpack`, block versions 0x402..=0x410,
mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16,
no encoder) are audio assets for timeline mixing and `audio analyze`. Use
`asset list`, `asset info`, `asset remove [--delete-file] [--force]`, `asset
relink`. Other extensions fail `invalid_argument` and `project validate`
reports `unsupported_asset_extension`.

```pwsh
ninocut asset import .\media\logo.png --id logo --session-id <ID> --json
ninocut asset import .\media\voice.wav --id voice --session-id <ID> --json
ninocut node create --kind group --id root --session-id <ID> --json
ninocut node create --kind rect --id card --parent root --size 640,360 --position 960,540 --anchor 0.5,0.5 --anchor-mode pivot --fill "#1d3557" --corner-radius 20 --session-id <ID> --json
ninocut node create --kind image --id logo --parent root --asset logo --size 120,120 --fit contain --position 720,420 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut node create --kind text --id title --parent root --content "My Video" --font-family "Orbitron, Noto Sans" --font-size 72 --font-weight 900 --text-color "#ffffff" --max-width 760 --text-align center --position 960,480 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut project validate --stats --session-id <ID> --json
```

Bulk node authoring (M24): prepare complete Node JSON as an array or
`{"nodes":[...]}` and import atomically, then query deterministically:

```pwsh
ninocut node import .\nodes.json --parent root --session-id <ID> --json
ninocut node import .\nodes.json --replace --session-id <ID> --json
ninocut node query --kind text --has-effects false --frame 30 --fps 30 --session-id <ID> --json
ninocut node query --parent root --visible true --animated true --has-masks true --session-id <ID> --json
```

`node import` validates all-or-nothing and rejects existing IDs unless
`--replace` is given. `node query` returns a deterministic preorder list with
bounds, effective state, and `text_metrics` (filters: `--kind`, `--parent` or
`--root`, `--name-contains`, `--visible`, `--animated`, `--has-masks`,
`--has-effects`, `--frame N --fps RATE`).

Codec conversion helpers (all session-scoped and atomic except global
`codec capabilities` and `codec hardware`; run `codec probe` for format +
`info` metadata):

```pwsh
ninocut codec capabilities --json  # global, no session: formats/limits/render_outputs/hardware_acceleration
ninocut codec hardware --json      # global: available:false, supported:false, reason, software_codecs
ninocut codec probe .\sound.ogg --session-id <ID> --json
ninocut codec jpeg .\frame.png .\frame.jpg --quality 85 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound.ogg --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec ogg .\sound.wav .\sound-flac.ogg --codec flac --session-id <ID> --json
ninocut codec ogg .\sound.ogg .\sound.wav --session-id <ID> --json
ninocut codec ogg .\sound-flac.ogg .\sound-flac.wav --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound.mp3 --mode cbr --bitrate 192 --session-id <ID> --json
ninocut codec mp3 .\sound.wav .\sound-vbr.mp3 --mode vbr --quality 4 --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound.flac --session-id <ID> --json
ninocut codec flac .\sound.wav .\sound-flac.m4a --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-flac.mp4 --codec flac --session-id <ID> --json
ninocut codec alac .\sound.wav .\sound-alac.m4a --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-alac.mp4 --codec alac --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.m4a --codec opus --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-opus.mp4 --codec opus --quality 80 --session-id <ID> --json
ninocut codec heaac .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec webp .\frame.png .\frame-lossy.webp --lossy --quality 80 --session-id <ID> --json
ninocut codec webp .\frames .\anim.webp --fps 30 --lossy --session-id <ID> --json
ninocut codec gif .\frames .\anim.gif --fps 30 --session-id <ID> --json
ninocut codec vp8 .\frames .\out.ivf --fps 30 --quality 80 --session-id <ID> --json
ninocut codec av1 .\frames .\out.av1.ivf --fps 30 --session-id <ID> --json
ninocut codec hevc .\frames .\out.hevc --fps 30 --session-id <ID> --json
ninocut codec hevc .\frames .\out.ts --fps 30 --audio .\sound.wav --audio-codec heaac --session-id <ID> --json
ninocut codec h264 .\frames .\out.flv --fps 30 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec mkv .\frames .\out.mkv --video-codec h264 --audio .\sound.wav --audio-codec aac --session-id <ID> --json
ninocut codec prores .\frames .\out.mov --profile 422hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx.mov --profile hq --session-id <ID> --json
ninocut codec dnx .\frames .\out-dnx-audio.mov --profile 444 --audio .\sound.wav --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --profile hqx --op-atom --session-id <ID> --json
ninocut codec mxf .\frames .\out.mxf --profile hq --audio .\sound.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --profile hqx --op-atom --session-id <ID> --json
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
ninocut codec theora .\frames .\out.ogv --fps 30 --session-id <ID> --json
ninocut codec convert .\frame.png .\frame.webp --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound-vorbis.ogg --codec vorbis --quality 80 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.aac --bitrate 96 --session-id <ID> --json
ninocut codec convert .\sound.wav .\sound.mp3 --bitrate 192 --session-id <ID> --json
ninocut codec frames .\still.jpg .\frames-out --session-id <ID> --json
ninocut codec frames .\anim.webp .\frames-out --session-id <ID> --json
ninocut codec frames .\out.mov .\frames-out --session-id <ID> --json
ninocut codec frames .\clip.m2v .\frames-out --session-id <ID> --json
```

`codec convert` handles one file at a time: images PNG/JPEG/WebP/GIF (first frame)/Netpbm/QOI/JPEG XL (.jxl decode-only via pure-Rust jxl-oxide 0.12.6; keyframe 0 oriented straight-alpha RGBA8, sRGB enum conversion, first alpha un-premultiplied; CMYK/CMS/ICC/limits typed unsupported, malformed/truncated typed decode; not a target)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`/`.jph` decode via pure-Rust `oxideav-jpeg2000` 0.0.22 frame 0 to straight-alpha RGBA8; lossless 5-3 and lossy 9-7; strict trailing/`ihdr`-`SIZ`; malformed/truncated/bad-box typed decode; signed/mixed-precision/>16-bit/unsupported layouts/coding tools and limits 16,384 side/64 Mi px/256 Mi input-output/512 Mi working typed unsupported)/raw AC-3/E-AC-3 (decode-only v1 via pure-Rust `filmcraft-ac3` 0.9.0; bsid 8..=10/11..=16, mono through 5.1 WAV/SMPTE order without downmix, E-AC-3 primary substream 0 only, AHT/enhanced coupling/stream type 3 typed unsupported, no CRC/dialnorm/pre-noise/encoder; `.ac3`/`.ec3` targets rejected typed `invalid_argument`)/raw WavPack `.wv` (decode-only lossless v1 via pure-Rust `wavicle` 0.1.0; block version 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, strict block/sub-block/contiguity/CRC/magnitude/declared-total validation, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, malformed/truncated/overrun/no-audio/trailing typed decode; `.wv` target rejected typed `invalid_argument`)/PSD/CUR/XBM/XPM/PCX/PICT/DPX/Cineon/EMF/WMF/XWD/Sun Raster (.ras/.sun)/SGI RGB (.sgi/.rgb/.bw/.rgba, verbatim/RLE)/ICO -> PNG/JPEG/WebP/AVIF/HEIC (`.heic`/`.heif`, opaque frames only)/QOI (`.qoi`, lossless)/JPEG 2000 (`.jp2`/`.j2k`/`.j2c`, deterministic lossless JP2 or raw J2K via `oxideav-jpeg2000` 0.0.22 reversible 5-3/MCT auto/3 levels/1 layer/LRCP preserving alpha; `.jph` decode-only/rejected typed `invalid_argument`; probe `jpeg2000` + bits/channels/color_type/colorspace)/Netpbm (`.ppm`/`.pnm`, P6 RGB8 dropping alpha)/PSD (`.psd`, minimal PSD v1 RGB8/RGBA8 Raw preserving alpha; composite only; `.cur` RGBA8 cursor with `--hotspot x,y` default 0,0 validated inside image; `.xbm` 1-bit alpha>=128 encode; `.xpm` lossless #rrggbb/#rrggbbaa XPM3 <=65,536 colors; `.pcx` deterministic PCX v5 24-bit RGB RLE dropping alpha (decode versions 0/2/3/4/5 raw/per-plane-row RLE, 16/256-color indexed, 8-bit RGB, 8-bit straight RGBA); `.ras`/`.sun` deterministic RT_STANDARD type 1 24-bit BGR raw dropping alpha (decode types 0/1/2/3, depths 1/8/24/32, equal-RGB colormaps, strict byte-run RLE; unsupported variants typed); `.sgi`/`.rgb` deterministic verbatim storage 0 bpc=1 dimension 3 zsize=3 RGB planar bottom-to-top dropping alpha (decode `.sgi`/`.rgb`/`.bw`/`.rgba` verbatim/strict per-row RLE dimension 1/2/3 1..=4 channels to straight RGBA8, shared/non-monotonic tables accepted; bpc=2/zsize>4/colormap 1..=3/limits typed unsupported); `.xwd` deterministic big-endian XWD v7 header with `byte_order` 0 (LSBFirst pixel words) ZPixmap TrueColor 32 bpp depth 24 standard masks dropping alpha (decode always-big-endian header/color tables, ZPixmap 1/8/16/24/32 masks/indexed/grayscale, optional TrueColor tables accepted, XYBitmap, and Xlib-packed XYPixmap depth 1..=32 with xoffset/bitmap_unit/bitmap_pad/bit_order/stride validation to opaque RGBA8 alpha 255, DirectColor/unsupported variants typed); `.dpx` deterministic big-endian SDPX V2.0 10-bit RGB filled Method A raw at offset 2048 dropping alpha (decode big/little-endian single-element Luma/RGB/RGBA/ABGR 8/10/16-bit raw packed/filled A/B, strict header/offset/padding/bounds, multi-element/RLE/YCbCr/unsupported variants typed); `.emf` deterministic 108-byte Extension2 header + `EMR_STRETCHDIBITS` + `EMR_EOF` dropping alpha (decode strict little-endian EMR header/records/EOF and raster subset `BITBLT`/`STRETCHBLT`/`SETDIBITSTODEVICE`/`STRETCHDIBITS`/`ALPHABLEND` onto opaque white RGBA8; unsupported records/ROPs/blends/transforms/compressed DIBs/no-raster/limits typed unsupported); `.wmf` deterministic 22-byte placeable + 18-byte standard header + `META_STRETCHDIB` 0x0F43 + `META_EOF` dropping alpha (decode strict placeable/standard headers, word records, `META_EOF` and raster subset `DIBBITBLT`/`DIBSTRETCHBLT`/`SETDIBTODEV`/`STRETCHDIB` onto opaque white RGBA8; without-bitmap blits/other functions/ROPs/compressed DIBs/no-raster/version 0x0100/limits typed unsupported); PNG output accepts `--bit-depth 8|16`; 16-bit PNG input preserved with `--bit-depth 16`, 8-bit sRGB output normalizes via high byte, EXR/HDR linear -> 16-bit clamps + sRGB OETF); audio WAV/MP3/FLAC (including extended 8/16/24/32-bit)/
raw AC-3/E-AC-3 (decode-only v1)/raw WavPack `.wv` (decode-only v1)/Ogg Opus/Vorbis/FLAC/HE-AAC ADTS/M4A/MP4 (including FLAC/ALAC/Opus-in-MP4/M4A) -> WAV/MP3/FLAC/Ogg (Opus, Vorbis, or
FLAC via `--codec`; FLAC `.ogg`/`.oga`)/HE-AAC `.aac`/`.m4a` (plain `.m4a` stays HE-AAC)/audio-only FLAC-in-MP4 `.m4a`/`.mp4` (`--codec flac`)/audio-only ALAC-in-MP4 `.m4a`/`.mp4` (`--codec alac`)/audio-only Opus-in-MP4 `.m4a`/`.mp4` (`--codec opus`; `.mp4` requires `--codec flac`, `--codec alac`, or `--codec opus`). Defaults JPEG 85, Ogg 80, Opus-in-MP4 80, AVIF/HEIF 80, MP3 192, HE-AAC 96;
`--quality` only JPEG/AVIF/HEIF/Ogg/Opus-in-MP4 targets, `--bitrate` only MP3/HE-AAC targets,
`--codec` only Ogg/FLAC/ALAC/Opus-in-MP4 targets, `--bit-depth` only `.png` targets; inapplicable flags/pairs fail typed with no
partial output. Hardware codec framework probe reports `available:false` in CI
(deterministic, no system deps, no fake support; optional H.264/HEVC dispatch
falls back byte-identically to software); Ogg Opus/Vorbis/FLAC encode supported
(Vorbis mono/stereo; FLAC deterministic mapping version 1.0 lossless
8/16/24/32-bit 1-8 ch 8-192 kHz; decode 1-8 ch), Ogg WAV decode supports `--stream INDEX`
or `--serial U32`, MP3 supports CBR/VBR with gapless LAME trim, raw AC-3/E-AC-3 decode-only v1 (no encoder; `codec frames` rejects them audio-only; caps 256 MiB coded/64M PCM/1M frames); raw WavPack `.wv` decode-only lossless v1 via pure-Rust `wavicle` 0.1.0 (no encoder; `codec frames` rejects it audio-only; caps 256 MiB coded/64M PCM/1M blocks; block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float, deterministic PCM16; hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported), FLAC supports
extended 8/16/24/32-bit formats, HE-AAC is v1 ADTS/M4A/MP4 (no gapless edit-list trim), and `codec frames` decodes all new video
containers and all animated GIF/WebP frames.

- Use `--anchor-mode pivot` for new layouts: `position` is the pivot location,
  so `--anchor 0.5,0.5` centers the box on `position`. Legacy default applies
  the anchor twice; see the `editor-cli` skill formulas.
- Text auto-sizes unless you give a fixed `--box-size W,H` (fixed boxes clip and
  warn `text_truncated`). `node bounds title --session-id <ID>` reports real
  measured bounds. Before authoring text run global `font list --contains <TEXT>`
  (families plus `faces` style metadata) and `text measure ...` (layout, box,
  local_bounds, warnings, `font_style`; no rasterization). Italic/oblique text
  uses `--font-style normal|italic|oblique` or a family suffix alias such as
  `"Times New Roman Italic"`; face matching picks the closest available face
  and uses cosmic-text's synthetic 14-degree fake-italic skew if only an
  upright face is available. Persistent user fonts live in `NINOCUT_USER_FONTS` or
  `<install-root>/config/fonts`; `font import FILE [--name NAME] [--replace]`
  and `font remove NAME` are global mutating commands, and
  `NINOCUT_FONTS=<dir>` excludes user fonts (loads that directory + embedded
  fallback). Read `missing_font` / `missing_glyph` warnings; pin fonts for
  deterministic renders; check `status --json` fonts.
- Paths: geometry is normalized to each path's own raw bbox (pivot mode
  discards the min offset and anchors the bbox at `--position`; shared design
  coordinates need manual `--position` per path—see `editor-cli` skill).
  Fill-rule JSON accepts `non_zero`/`nonzero`/`non-zero` and
  `even_odd`/`evenodd`/`even-odd` (canonical output `non_zero`/`even_odd`).
  Radial gradients reject gradient angle flags (linear only). Gradients
  auto-clear conflicting solid paint unless both are explicitly passed (then
  error).
- Remember linear light: white at opacity 0.2 over black looks ≈ #7c7c7c (~50%
  sRGB), not 20%; use explicit dark hex fills for dark grays.

## 3. Animate

```pwsh
ninocut animation clip add title --id reveal --start-frame 0 --duration-frames 45 --session-id <ID> --json
ninocut animation channel add title reveal --path opacity --frame 0 --value 0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title reveal --path opacity --frame 15 --value 1 --session-id <ID> --json
ninocut animation channel add title reveal --path transform.position --frame 0 --value 960,560,0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title reveal --path transform.position --frame 18 --value 960,480,0 --session-id <ID> --json

# modifiers, copy/stagger/shift, clip duration fixes
ninocut animation modifier add title reveal --path opacity --type loop --session-id <ID> --json
ninocut animation clip update title reveal --duration-frames 60 --session-id <ID> --json
ninocut animation clip duplicate title reveal --new-id reveal2 --offset-frames 8 --session-id <ID> --json
ninocut animation clip stagger title reveal --nodes card,logo --offset-frames 4 --id-prefix reveal --session-id <ID> --json
ninocut animation channel shift title reveal --path opacity --frames 2 --session-id <ID> --json
```

Bulk animation (M24): `animation clip import NODE --file FILE [--replace]`
takes a complete validated `AnimationClip` JSON (including optional
`modifiers`); `animation channel set-keyframes NODE CLIP --path PATH --file
FILE [--create]` replaces channel keyframes from an array or
`{"keyframes":[...]}` of tagged `Keyframe` JSON (`time` rational numerator/
denominator, `value` `{"type":"scalar","value":...}`, `easing`
`{"type":"linear"|"step"|"cubic_bezier",...}`), strictly increasing,
preserving channel modifiers.

```pwsh
ninocut animation clip import title --file .\intro-clip.json --session-id <ID> --json
ninocut animation channel set-keyframes title intro --path opacity --file .\opacity-keys.json --create --session-id <ID> --json
```

Sample values without rendering via `animation evaluate title --frame 15
--session-id <ID> --json` (or `--clip reveal --path opacity`; keyframes are
clip-relative, so values use `timeline_time - clip.start`).

Typed paths include `transform.position/rotation/scale`, `opacity`, `visible`,
`fill_color`, `transform`, `style.color`, `style.font_size`,
`style.letter_spacing`, `size`, `corner_radius`, `stroke.width`,
`stroke.color`, plus `generic.*` compatibility names. Easing is stored on the
starting keyframe of each segment (`linear`, `step`/`hold`, `ease`,
`ease-in`, `ease-out`, `ease-in-out`, `back-in`, `back-out`,
`back-in-out`, `cubic-bezier:x1,y1,x2,y2`). Keyframes are clip-relative,
strictly increasing, and must be <= clip duration; an out-of-range error names
the channel/time/duration and hints to extend the clip (`animation clip
update`) or move the keyframe. At most one modifier per channel (`--type
loop|ping-pong`, alias `ping_pong`; serialized JSON `type` is `ping_pong`;
`--count N >= 1` includes initial traversal, omit count for whole clip;
adding a second fails `invalid_state`). Read `motion-graphics` for recipes.

## 4. Timeline and audio

```pwsh
ninocut timeline set-duration --duration 10 --session-id <ID> --json
ninocut timeline track add --id audio.voice --kind audio --gain 0.9 --pan 0 --session-id <ID> --json
ninocut timeline clip add audio.voice --id vo --kind audio --asset voice --start 0.5 --duration 3 --fade-in 0.1 --fade-out 0.2 --session-id <ID> --json

# synthesize deterministic SFX or generate PCM16 WAV externally, import, then place
ninocut audio synth --output .\whoosh.wav --waveform noise --duration 0.8 --amplitude 0.6 --attack 0.05 --release 0.3 --seed 42 --pan -0.1 --session-id <ID> --json
ninocut audio synth --output .\kick.wav --preset kick --duration 0.4 --amplitude 0.9 --session-id <ID> --json
ninocut asset import .\whoosh.wav --id whoosh --session-id <ID> --json
ninocut audio analyze .\whoosh.wav --session-id <ID> --json

# inspect the mix before rendering
ninocut timeline audio --session-id <ID> --json
ninocut timeline info --session-id <ID> --json
```

- `audio synth` writes deterministic stereo PCM16 WAV (48 kHz default) from
  `--waveform sine|square|saw|triangle|noise` or
  `--preset kick|snare|hi_hat|riser|impact` with `--duration`, `--frequency`,
  `--end-frequency`, `--amplitude`, `--attack/--decay/--release`, `--sustain`,
  `--seed`, `--pan`, `--sample-rate` (default 48000). Presets use their own
  pitch/envelope and ignore frequency/ADSR flags.
- Audio-reactive keyframes (M38): `audio react <NODE> --source <asset|wav>
  --feature rms|peak|low|mid|high|band:0..7|onset --target opacity|rotation|scale|position|... --from F --to F [--frame-range START:END] [--smoothing 0..=1] [--threshold 0..=1] [--curve linear|ease-in|ease-out|exponential] [--key-step N] [--replace] [--dry-run] --session-id <ID> --json`
  deterministically bakes ordinary editable linear keyframes into the node's `audio-react` clip (or `--clip ID`); see `audio.react` and the `editor-cli` skill for formulas and limits. Re-run after editing audio; there is no live runtime audio modifier.
- Music sequencer (M26): `audio instruments --json` lists 13 built-in
  deterministic instruments; `audio compose --score score.json --output
  music.wav --session-id <ID> --json` renders a `ninocut.music/v1` score
  (tempo/BPM, meter, bars or duration_seconds, tracks/instruments/notes/ADSR/
  filter, per-track delay/reverb, pan/gain/solo/mute, seeded noise) to stereo
  PCM16 WAV deterministically. Score bounds: <=120 s, <=64 tracks, <=100000
  notes, tempo 20..=400, sample_rate 8000..=192000 (default 48000); note start
  = round(start_beat*60*sample_rate/tempo), length = max(1, round(duration_beats
  *60*sample_rate/tempo)). Payload includes output, sample_rate, channels,
  frames, duration_seconds, peak, clipped_samples, tracks_rendered, analysis.
- Mastering (M26): `audio master <input> <output> [--config FILE]
  [--target-lufs LUFS] [--ceiling-dbfs DB] [--no-multiband]
  [--output-gain-db DB] --session-id <ID> --json` decodes supported audio
  (WAV/MP3/AC-3/E-AC-3/WavPack/FLAC/Ogg/HE-AAC ADTS/M4A/MP4/FLAC/ALAC/Opus-in-MP4/M4A/containers), applies `MasteringConfig`
  (3-band multiband compressor -> output gain -> optional target LUFS gain ->
  4x true-peak look-ahead limiter -> safety clamp; default ceiling -1 dBFS,
  lookahead 5 ms, release 80 ms, crossovers 200/2000 Hz, target LUFS optional,
  output gain 0), writes PCM16 WAV atomically, and reports lufs/peak
  before/after, max/average compressor gain reduction, limiter max reduction,
  target_reached, clipped_samples, config. Single pass may report
  target_reached=false on limiter-heavy material.
- Audio effect plugins (M28): `audio effect <input> <output> --plugin ID
  [--effect-params JSON] [--effect-preset NAME] --session-id <ID> --json`
  (capability `audio.effect`) loads an enabled v3 audio plugin
  (`effect.media="audio"`, ABI `ninocut.audio-effect/v1`, `process_audio`),
  processes interleaved f32 audio (1-8 ch, 8000-192000 Hz, <=16,000,000
  samples), converts with `round(clamp(x,-1,1)*32767)` to PCM16 WAV
  atomically, and reports plugin id/media/rate/channels/frames/duration,
  `fuel_used`, `analysis`, and output. Image/v2 plugins and silent/no-audio
  inputs fail typed `invalid_argument`; missing plugin `not_found`; disabled/
  broken plugin typed `invalid_state`. Render with `--audio-effect-plugin ID
  [--audio-effect-params JSON] [--audio-effect-preset NAME]` for MP4/WebM
  with audio (after mixing, before normalize/mastering; split applies once;
  dry-run validates plugin/params/input and reports `audio_plan.plugin`;
  summary adds `audio.plugin`).
- For full music, either compose with `audio compose` or bring your own PCM16
  WAV: place it inside the session folder, `asset import`, add an audio
  track/clip with `--gain`/`--pan`/`--fade-in`/`--fade-out`, verify with
  `timeline audio`, optionally run `audio master`, then render. Or pass
  `--audio track.wav` to `render start` to override timeline audio.
- Mixer: gain × track gain × linear fade; pan is linear balance (not
  constant-power); muted tracks skipped; solo rules apply; samples summed and
  clamped ±1; speed ≠ 1 is skipped with `timeline_audio_speed` warning.
- `timeline audio` reports asset availability, track/clip warnings, mix
  peak/RMS/integrated LUFS/clipping. `audio analyze <FILE>` accepts WAV, MP3,
  raw AC-3/E-AC-3 and raw WavPack (decode-only v1), FLAC, FLAC-in-MP4/M4A, ALAC-in-MP4/M4A, Opus-in-MP4/M4A, Ogg Opus/Vorbis/FLAC, and decoded audio streams from MP4/AVI/WebM/Matroska
  containers and reports sample rate/channels/duration/peak/RMS/LUFS/clipping.
  Ogg Opus/Vorbis/FLAC audio assets (`.ogg`/`.opus`) can be imported and mixed like
  WAV.

## 5. Validate, inspect, and contact sheet

```pwsh
ninocut project validate --stats --session-id <ID> --json
ninocut node show title --frame 10 --session-id <ID> --json
ninocut node bounds title --frame 10 --session-id <ID> --json

ninocut inspect --frame 15 --values --backend cpu --session-id <ID> --json
ninocut inspect --timeline 0:90 --sheet .\storyboard --step 10 --columns 4 --cell-width 320 --cell-height 180 --backend cpu --session-id <ID> --json
ninocut inspect --frame 15 --evidence .\evidence --backend cpu --session-id <ID> --json
```

`project validate` reports unused assets as warnings plus typed diagnostics;
fix every error and review warnings before rendering. `--stats` adds node,
root, depth, animation (clips/channels/keyframes/modifiers), asset
(missing/unused), visibility, and timeline per-frame active-node counts.
`inspect --frame N --values` adds sampled animation values per node/channel;
`node query` filters nodes with bounds/effective state/text_metrics;
`inspect --timeline START:END --sheet DIR` writes a storyboard contact-sheet PNG
and JSON manifest via `ninocut-verify` — do not write custom sheet scripts.
Use `--reference reference.png` for SSIM/PSNR/pHash comparison.

## 6. Render and verify

```pwsh
# validate render plan without writing media or creating directories
ninocut render start --session-id <ID> --output final.mp4 --frames 0:300 --fps 30 --encoding-preset web --dry-run --json

# fast draft with preview scaling and explicit controls
ninocut render start --session-id <ID> --output draft.mp4 --frames 0:300 --fps 30 --quality preview --backend cpu --json

# other formats: WebM VP9/Opus default or AV1 with --video-codec av1 (split allowed), MKV H.264/HEVC/AV1/VP9 + optional AAC-LC/HE-AAC/Opus/FLAC, silent GIF, single-frame WebP/JPEG
ninocut render start --session-id <ID> --output out.webm --frames 0:300 --fps 30 --backend cpu --json
ninocut render start --session-id <ID> --output out.mkv --frames 0:300 --fps 30 --video-codec h264 --audio-codec aac --backend cpu --json
ninocut render start --session-id <ID> --output out.gif --frames 0:90 --fps 15 --quality preview --backend cpu --json
ninocut render start --session-id <ID> --output frame.webp --frame 30 --backend cpu --json
ninocut render start --session-id <ID> --output frame.jpg --frame 30 --video-quality 85 --backend cpu --json

# M28 render formats: ProRes MOV (optional PCM16 audio), Ogg Theora, VP8/AV1 IVF, HEVC Annex-B
# M35 DNx MOV: encode with `codec dnx` (render .mov stays ProRes), then use as a .mov video asset
ninocut codec dnx .\frames .\out-dnx.mov --profile hq --audio .\track.wav --audio-codec pcm --session-id <ID> --json
# M35 MXF: encode with `codec mxf` (OP1a default with PCM16 audio; `--op-atom` picture only), then use as a .mxf video asset
ninocut codec mxf .\frames .\out.mxf --profile hq --audio .\track.wav --audio-codec pcm --session-id <ID> --json
ninocut codec mxf .\frames .\out-opatom.mxf --profile hqx --op-atom --session-id <ID> --json
# raw APV: encode with `codec apv` (profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10; no fps/audio), then use as a .apv video asset
ninocut codec apv .\frames .\out.apv --profile 422-10 --qp 20 --session-id <ID> --json
# raw MPEG-2/MPEG-1 video: decode-only v1 (no encode command); .m2v/.mpv/.m1v are video-only assets via `codec probe`/`codec frames` and timeline/scene decode
ninocut render start --session-id <ID> --output out.mov --frames 0:300 --fps 30 --audio track.wav --audio-codec pcm --backend cpu --json
ninocut render start --session-id <ID> --output out.ogv --frames 0:300 --fps 30 --backend cpu --json
ninocut render start --session-id <ID> --output out.ivf --frames 0:300 --fps 30 --video-codec av1 --backend cpu --json
ninocut render start --session-id <ID> --output out.hevc --frames 0:300 --fps 30 --backend cpu --json

# audio effect plugin on render audio (MP4/WebM with --audio or timeline audio; applied before normalize/mastering)
ninocut render start --session-id <ID> --output fx.mp4 --frames 0:300 --fps 30 --audio track.wav --audio-effect-plugin com.example.audiogain --audio-effect-params '{"gain":0.5}' --backend cpu --json

# final, strict, linear normalized audio (legacy gain + ceiling path)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --fps 30 --quality final --encoding-preset web --video-quality 70 --audio-bitrate 160 --normalize-audio --target-lufs -14 --strict-warnings --backend cpu --json

# dynamic mastering (MP4/WebM/MKV/MOV with audio; multiband + true-peak limiter + target LUFS default -14)
ninocut render start --session-id <ID> --output mastered.mp4 --frames 0:300 --fps 30 --mastering --target-lufs -14 --strict-warnings --backend cpu --json

# split across workers (all formats; no --clip; effect plugin if any applied in parent; preview/draft scaling honored)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 4 --quality preview --json
ninocut render start --session-id <ID> --output out.webm --frames 0:300 --split 4 --quality preview --json
ninocut render start --session-id <ID> --output out.gif --frames 0:60 --split 2 --quality preview --json

# verify output and frames
ninocut inspect --session-id <ID> --frame 30 --reference reference-030.png --backend cpu --json
ninocut capture --session-id <ID> --frame 30 --output .\captures --backend cpu --json
```

- Extension selects format and unsupported combinations fail typed (never a
  silent change): `.mp4` (H.264/AAC or PCM by default, HEVC with
  `--video-codec hevc`, or AV1 with `--video-codec av1` plus optional
  AAC-LC/HE-AAC audio; ranges), `.png` (exactly one
  frame, silent), `.jpg`/`.jpeg` (exactly one JPEG still frame, silent;
  `--video-quality` controls JPEG quality when given, otherwise resolved
  encoding default/preset, default 85), `.webm` (VP9/Opus default or AV1/Opus
  with `--video-codec av1`, or silent), `.mkv` (Matroska; H.264 default or
  HEVC/AV1/VP9 with `--video-codec h264|hevc|av1|vp9`, optional
  AAC-LC/HE-AAC v1/Opus/FLAC via `--audio-codec`, or silent),
  `.gif` (animated GIF loop infinite, silent), `.webp` (single-frame
  lossless, silent), `.mov` (ProRes 422 HQ with optional PCM16 audio via
  `--audio WAV --audio-codec auto|pcm`; other audio codecs/`--audio-bitrate`
  rejected typed; silent without audio; DNx MOV is written by `codec dnx`, MXF by `codec mxf`, raw APV by `codec apv`, and raw MPEG-2/MPEG-1 video is decode-only v1 with no encode command; none are render), `.ogv` (silent Ogg
  Theora), `.ivf` (silent VP8 default or AV1 with `--video-codec av1`), and
  `.hevc` (silent HEVC Annex-B). `--split N` (2-32) works for all formats;
  single-frame PNG/JPEG/WebP fail typed frame-count error with N>=2. Silent
  formats reject `--audio`, `--audio-effect-plugin`, `--normalize-audio`,
  `--mastering`, `--audio-bitrate`, `--target-lufs`; `--video-codec`
  `vp8` is valid only for `.ivf`, `av1` for `.ivf`/`.webm`/`.mp4`/`.mkv`,
  `hevc` only for `.mp4`. `START:END` is end-exclusive; project
  fps is used unless `--fps` overrides. `--audio-effect-plugin ID
  [--audio-effect-params JSON] [--audio-effect-preset NAME]` applies an
  installed v3 audio plugin once in the parent after mixing and before
  normalize/mastering (MP4/WebM with audio only; silent formats/missing audio/
  wrong-media/disabled/missing plugins fail typed; dry-run validates and
  reports `audio_plan.plugin`; summary adds `audio.plugin`; split applies once).
  `--effect-plugin ID [--effect-params JSON|HEX] [--effect-preset NAME]
  [--effect-input NAME=PATH]` applies an installed effect plugin per frame
  (v3 typed/animated params/presets/extra inputs; prev/next raw source-sized
  frames; legacy v2 floats/hex); `--split` applies it once in the parent after
  merging raw frames. v3 image manifests with `"output": {"formats": [...],
  "dimensions": "custom"}` and DSL `output { format = ...; width = ...;
  height = ...; offset_x = ...; offset_y = ...; }` may change output
  dimensions/bounds (expressions use params/context/source dims/literals/math;
  width/height finite >=1 rounded positive; offsets rounded i32 bounds origin;
  host validates format/dimensions/limits max 16384 px, 256 MiB output,
  overflow and exposes `EffectOutput.width/height/bounds`; `"same"` manifests/
  legacy reject changed dims in builder/host). Single-frame PNG/JPEG/WebP encode
  at output dims; multi-frame GIF/WebM/MP4 (and MOV/OGV/IVF/HEVC) require
  identical final frame dims (varying sizes fail typed `invalid_state`); real
  summary `width`/`height` report final dims when changed; dry-run validates
  plugin/params/preset/inputs and reports planned/source dims.
  `--backend cpu` is deterministic reference; `auto`/`gpu` supports the full 2D
  feature set without `gpu_cpu_fallback` (explicit fallback only on GPU
  adapter/resource/validation errors, ~6-8 code values from CPU on a fixed
  adapter); 2D GPU dirty regions render region-sized resources with bounded
  effect scratch (nested unbounded effect groups stay full-target scratch),
  and Linux lavapipe + Windows WARP GPU CI runs with `NINOCUT_REQUIRE_GPU=1`.
- `render start --dry-run` validates session/project/range/format/effect
  plugin/params/preset/inputs/audio plan/encoding/fonts and returns a plan
  (`dry_run: true`) with planned/source resolution (custom effect output
  dimensions apply at render time), fps, frame count, output extension/codecs,
  audio/encoding plan, font source, and `warnings` (empty for a valid plan;
  invalid combinations fail typed) without writing media or creating
  directories. Render summaries include `format`, `video_codec`, and
  `audio_codec`, with `width`/`height` reporting final output dimensions when
  a custom v3 effect plugin changes them.
- `--quality`: final = full scale/85, preview = 0.5/60, draft = 0.25/40.
  `--video-quality 1..=100` and `--audio-bitrate KBPS` (AAC valid 16..=192)
  override the corresponding native quality/bitrate. `--encoding-preset web|balanced|high` maps exactly to `(video quality, AAC kbps)`: web = (55,
  96), balanced = (70, 128), high = (85, 168); explicit flags win. For WebM,
  the resolved audio/video mapping is reported in `encoding`. Final-native
  H.264 is high bitrate (1080p60 10 s final can be 100+ Mbit/s, large MP4);
  prefer preview drafts and smaller quality/bitrate/web settings for iteration
  and delivery.
- `--strict-warnings` (alias `--fail-on-warning`) exits non-zero typed with
  warnings and does not leave incomplete output. Always read `warnings`: missing
  assets, text `missing_font`/`missing_glyph`/`text_truncated`, audio
  clipping, explicit `gpu_cpu_fallback`, and unsupported features are explicit.
- `--normalize-audio --target-lufs -14` without `--mastering` remains
  deterministic linear gain + -1 dBFS peak ceiling (default -14, valid
  -70..=-5), applies to MP4/WebM audio, and is rejected for PNG/JPEG/WebP/GIF.
  Add `--mastering` (requires audio, MP4/WebM only) for dynamic mastering:
  multiband compressor + target LUFS + 4x true-peak look-ahead limiter
  (ceiling -1 dBFS), with `audio.mastering` report. `--target-lufs` requires
  `--normalize-audio` or `--mastering`. AAC can raise peak approx 0.15 dB;
  leave headroom.
- `--split N` (2-32) works for all render formats: workers render raw source
  frame ranges, parent merges in order, applies any `--effect-plugin` once in
  the parent after merge (prev/next from full raw source-sized range, custom
  output dimensions supported; varying plugin frame sizes fail typed
  `invalid_state`), and encodes target; requires >=N frames, rejects
  `--clip`, aggregates strict warnings, leaves no partial output, honors
  preview/draft scaling, and requires enough RAM/CPU per worker. Single-frame
  PNG/JPEG/WebP fail typed frame-count error.
- The session auto limiter can slow rendering (thread/RAM limits, throttle);
  `session start --no-limit` disables it. Frame cache is in-memory, bounded
  (default 256 MiB), keyed by scene/asset hashes, frame/fps/size/backend/HTML
  states/timeline overlays; no persistent cache.

## 7. Checkpoints and finish

```pwsh
ninocut checkpoint create --session-id <ID> --label before-grade --json
ninocut checkpoint list --session-id <ID> --json
ninocut checkpoint compare --session-id <ID> <A> <B> --json
ninocut checkpoint restore --session-id <ID> <ID> --json
ninocut session stop --id <ID> --json
```

## Rules

- Use `--json` everywhere; parse stdout as one envelope, never parse human
  output. Exit codes: 0 success, 2 invalid_argument/usage (codec decode/encode/
  limit errors, render codec unsupported, inapplicable codec/convert/mastering
  flags), 10 not_implemented (stubs and codec-command unsupported profiles/
  codecs/rates/channels), 20 not_found (missing entities or unknown/inactive
  session ID), 30 invalid_state (missing session flag/outside-folder/
  conflicting state), 40 I/O, 50 internal (including render encode failures).
- Do not claim completion while errors or relevant warnings remain. Fix root
  causes (fonts, assets, text box sizes, clip durations, audio levels) rather
  than suppressing output.
- Compare like with like: same backend, dimensions, fps, assets, and font
  bytes. Pin `NINOCUT_FONTS` for reproducible typography.
- Use checkpoints for risky edits; checkpoints are the only history mechanism.
  The project files remain after `session stop`; stop to end the watcher.
