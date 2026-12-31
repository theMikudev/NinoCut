---
name: ninocut-motion-graphics
description: Build deterministic 2D motion graphics in NinoCut with native nodes, bulk node import/query, anchor/pivot semantics, text/fonts/user font import and text measurement, path layout, keyframes, easing aliases, channel modifiers, animation evaluation, bulk animation imports, stagger/offset helpers, M26 codecs/assets/render split/mastering/GPU facts, and linear-light-safe colors.
---

# NinoCut Motion Graphics

Author native scene nodes for motion graphics: groups, rects, ellipses, vector
paths, images, and text, with solid or linear/radial gradient fills and strokes,
node masks, sibling track mattes (alpha/luma/inverted via `--track-matte`),
and HTML/CSS parse effects (`html_parse`: blur/shadow/glow/color-adjust,
not official plugin effects). Keep node IDs, mask IDs,
clip IDs, and track IDs explicit and stable. For the complete CLI surface read
the `editor-cli` skill, `docs/editor-cli.md`, and `docs/codecs.md`; discover
flags with `capabilities --json [COMMAND]` (including `aliases` metadata).

Every command needs an active folder-owned session (`session start --folder
<existing-dir> --json` → `--session-id <ID>` on every project/node/animation/
timeline/render/capture/inspect/checkpoint command). Keep paths inside the
session folder. State and snapshots live under `<folder>/.ninocut/`; the
watcher autosaves about every 3 seconds and on `session stop`. `node import`
and animation bulk commands are atomic; `font list`, `text measure`, and
`codec capabilities` are global non-mutating commands. `animation evaluate`
and `inspect --values` sample animations without rendering.

## Authoring model

- Scene animation lives in `ninocut.scene/v1` under `animations` using the
  `ninocut-anim` keyframe schema; evaluate at exact rational times (zero-based
  frame indices), so the same scene/frame/build/backend/asset/font bytes give
  the same pixels. No wall-clock or unseeded randomness.
- Layer order is sibling order (earlier siblings paint below later ones).
  Transforms, opacity, and visibility inherit down groups.
- Use `--anchor-mode pivot` for predictable motion transforms. With intrinsic
  size W,H, anchor `(ax,ay)`, position `(px,py)`:

```text
legacy (default, double-anchor): x = [px - 2*ax*W, px + (1-2*ax)*W]  (y analogous)
pivot:                           x = [px - ax*W,   px + (1-ax)*W]    (y analogous)
```

Legacy is preserved for compatibility and shifts the effective pivot to
`position - anchor*size`. Pivot makes `position` the pivot location:
rotation/scale happen around it. Groups (size 0) pivot at `position`; paths
normalize their intrinsic origin into their pivot-local box. Example: W=100,
px=200, ax=0.5 gives legacy x=[100,200] but pivot x=[150,250]. So:

```pwsh
ninocut node create --kind rect --id card --size 320,180 --position 540,960 --anchor 0.5,0.5 --anchor-mode pivot --fill "#1d3557" --corner-radius 18 --session-id <ID> --json
```

- **Paths**: commands are `move_to`, `line_to`, `cubic_to`
  (`control1`,`control2`,`to`), `close`; polygons/stars are move/line
  sequences. Cubic segments flatten deterministically at 16 parameter steps
  plus interior x/y extrema, so geometry and `local_bounds` cover the tight
  curve bounds; control points are not on-curve and never expand bounds (an
  open arch `move_to(10,180)`, `cubic_to(10,20)-(270,20)->(290,180)` has
  bounds `{x:10,y:60,width:280,height:120}` and renders as one smooth arch).
  Fill rule JSON accepts `non_zero`/`nonzero`/`non-zero` and
  `even_odd`/`evenodd`/`even-odd` (canonical output `non_zero`/`even_odd`).
  Paths support native gradients, filled or stroked. Author points in a
  0..W/H box to center on `position` with `--anchor 0.5,0.5 --anchor-mode
  pivot`. Each path auto-fits its own raw bbox: legacy `--anchor 0,0
  --position 0,0` keeps raw coordinates; pivot normalizes the intrinsic origin
  and maps raw `p` to `p - min - anchor*size + position`, so to share one
  coordinate space across multiple open paths either use legacy anchor 0,0 at
  position 0,0 or set each pivot node's position to its anchor point in raw
  coordinates (`min + anchor*size`; bbox center for 0.5,0.5, bbox top-left
  for 0,0). No explicit path box/origin flag exists. Radial gradient fills reject the linear-only angle flag.
- **Masks**: shape coordinates (`--center`/`--radii`, rect x/y/w/h, polygon
  points) and `--feather` are in node-local pixels (`local_bounds` box). With
  `--anchor 0,0` that box is `0..W x 0..H`; with `--anchor 0.5,0.5` it is
  `-W/2..W/2 x -H/2..H/2`. Example: a 66x66 image node with `--anchor
  0.5,0.5 --anchor-mode pivot --position 48,48` has local bounds
  `-33..33`; centered circle mask = `--shape ellipse --center 0,0 --radii
  31,31 --feather 1.5` (using center 32,32 from intrinsic coordinates masks
  only the positive quadrant and looks rectangularly clipped). Mask transform
  flags transform the shape about its bounding-box anchor and compose with
  the node/parent world transform; feather is a signed-distance band width in
  mask-local pixels (scaled by node transform); masks apply before effects.
- **Effects/blur**: built-in effects (`blur`, `shadow`, `color_adjust`,
  `glow`) are leaf-only: effects on groups/HTML-with-children do not render
  (renderer warning `unsupported_effect_on_group`), so apply them to leaf
  nodes. Native `blur` is isotropic only: scalar `radius` px (cap 128 with
  warning), three-pass box blur on both axes; there is no direction/angle/X-Y/
  `radius_x`/`radius_y`/`length` control. Animate leaf blur with
  `generic.scalar:effect.<index>.radius`. MainFX `directional_blur` is an
  FX plugin option with its own fuel limits and issues tracked in the
  `NinoCut-MainFX` repository, not native blur.
- **Composite groups and opacity**: a `group`, an `html` container with
  materialized children, or any node with own content plus children composites
  its subtree in an isolated group; node opacity and blend mode apply once to
  the flattened result (masks -> track matte -> effects -> opacity/blend).
  Overlapping children under parent opacity 0.5 flatten to alpha 0.5, not
  per-layer accumulation. CSS element opacity below 1 does the same for HTML
  content. Groups flatten only when all descendants blend normally; a
  non-normal descendant blend stays isolated in the group's transparent buffer
  on CPU and GPU.

- **Text**: `--box-size auto` (also omitted or `--clear-box`) measures laid-out
  text honoring `--max-width` and renders into the measured box; `node bounds`
  reports real measured bounds. Fixed `--box-size W,H` clips and can emit
  `text_truncated`. Fonts: system + bundled dirs + embedded Noto fallback +
  persistent user font directory (`NINOCUT_USER_FONTS` or install-root
  `config/fonts`), or `NINOCUT_FONTS=<dir>` override (excludes user fonts;
  invalid explicit dir makes render fail typed `invalid_argument`;
  `status.fonts` reports source/faces/families/family_names/ninocut_fonts/
  user_fonts/user_fonts_count/sources/optional error). `font import FILE
  [--name NAME] [--replace]` and `font remove NAME` are global mutating
  commands for the user font directory. Family accepts comma-separated
  fallbacks and weight-suffix aliases (`"Orbitron Black"` → Orbitron 900,
  `"Barlow Condensed Bold"` → Barlow Condensed 700). Italic/oblique text uses
  `font_style: normal|italic|oblique` (CLI `--font-style`) or a trailing
  `Italic`/`Oblique` family suffix alias; face matching picks the closest
  available face and uses cosmic-text's synthetic 14-degree fake-italic skew
  when only an upright face is available. Read `missing_font`,
  `missing_glyph`, and `text_truncated` warnings. Use global `font list
  --contains TEXT` to discover real families and face styles, and `text
  measure --content ... --font-family ... --font-size ... --font-style ...
  --box-size auto|W,H --anchor ... --anchor-mode legacy|pivot` to preview
  layout, line boxes, effective box, `local_bounds`, and warnings before
  creating text nodes (no rasterization).
- **Linear light warning**: compositing is linear, then encoded to sRGB. White
  at opacity 0.2 over black is linear 0.2 → ≈ #7c7c7c (~50% brightness), not
  20%; 0.16 linear ≈ #6f6f6f and can look like a gray wash. Practical values:
  0.05→≈#3f3f3f, 0.10→≈#595959, 0.25→≈#898989, 0.50→≈#bcbcbc,
  0.75→≈#e1e1e1. The black→white gradient midpoint is ≈#bcbcbc, not #808080.
  Use explicit dark hex fills or lower alpha; `#333333` is linear ≈0.033.

## Animation workflow

1. Start a session and build the static layout with stable IDs.
2. Create a clip on the node, add channels/keyframes with explicit values and
   easing.
3. Attach at most one modifier per channel; use clip helpers to copy/stagger.
4. Validate (`project validate --stats`), inspect sampled values/bounds/contact
   sheet, render, read warnings.

```pwsh
ninocut animation clip add title --id intro --duration-frames 30 --session-id <ID> --json
ninocut animation channel add title intro --path opacity --frame 0 --value 0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title intro --path opacity --frame 15 --value 1 --easing ease-in-out --session-id <ID> --json
ninocut animation keyframe add title intro --path opacity --frame 30 --value 1 --session-id <ID> --json
ninocut animation channel add title intro --path transform.position --frame 0 --value 540,420,0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title intro --path transform.position --frame 18 --value 540,340,0 --session-id <ID> --json
```

### Evaluate animation (`animation evaluate`)

`animation evaluate <NODE> [--clip ID] [--path PATH] [--frame N|--time TIME]
[--fps RATE] [--project FILE] --session-id <ID> --json` returns sampled values
without rendering. Without `--clip` it evaluates active clips at the timeline
frame/time (default frame 0, project fps); with `--clip` it evaluates one clip
over the inclusive timeline range `[start, start+duration]` and returns
`active: true/false` (inactive -> empty `values`). Keyframes are clip-relative:
values use `timeline_time - clip.start`; `--path` filters to one exact
property path. `--frame` and `--time` conflict; `--project FILE` selects a
session-contained project.

### Bulk animation authoring (M24)

`animation clip import NODE --file FILE [--replace]` imports one complete
validated `AnimationClip` JSON document (id, name, start, duration, channels,
keyframes, optional modifiers) atomically; an existing clip id requires
`--replace`. `animation channel set-keyframes NODE CLIP --path PATH --file
FILE [--create]` replaces all keyframes of an existing channel (or creates it
with `--create`) from a JSON array or `{"keyframes":[...]}`; times must be
strictly increasing rational values within the clip duration, and existing
channel modifiers are preserved.

```json
{"id":"intro","name":"Intro","start":{"numerator":0,"denominator":1},"duration":{"numerator":3,"denominator":2},"channels":[{"path":{"channel":"opacity"},"keyframes":[{"time":{"numerator":0,"denominator":1},"value":{"type":"scalar","value":0.0},"easing":{"type":"linear"}},{"time":{"numerator":1,"denominator":2},"value":{"type":"scalar","value":1.0},"easing":{"type":"linear"}}],"modifiers":[{"type":"ping_pong","count":4}]}]}
```

```pwsh
ninocut animation clip import title --file .\intro-clip.json --session-id <ID> --json
ninocut animation channel set-keyframes title intro --path opacity --file .\opacity-keys.json --create --session-id <ID> --json
```

Keyframes are tagged JSON: `time` is `{"numerator":N,"denominator":D}`,
`value` is `{"type":"scalar|bool|color|vec2|vec3|transform","value":...}`,
and `easing` is `{"type":"linear"}`, `{"type":"step"}`, or
`{"type":"cubic_bezier","x1":..,"y1":..,"x2":..,"y2":..}`. Use
`node import FILE [--parent ID] [--replace]` for complete Node JSON arrays or
`{"nodes":[...]}` atomically, and `node query` to filter nodes by kind,
parent/root, name substring, visibility, animated/masks/track-matte/effects
with bounds/effective state/text_metrics.

### Keyframe rules

- Clip start/duration are rational times (`--start`/`--start-frame`,
  `--duration`/`--duration-frames`).
- Keyframe times are **clip-relative**, strictly increasing, and `<= clip
  duration`; duplicate times and empty channels are rejected. Channels cannot
  be empty, so `animation channel add` creates the channel with its first
  keyframe; `animation keyframe remove` refuses to remove the last keyframe.
- An out-of-range keyframe error names the channel, keyframe time, and clip
  duration and hints to extend the clip or move the keyframe. Fix with
  `animation clip update <node> <clip> [--name] [--start/--start-frame]
  [--duration/--duration-frames]`, `animation keyframe update ... --new-frame`,
  or `animation channel shift <node> <clip> --path PATH (--frames N|--time TIME)`.
- Use `node show <node> [--frame N] [--fps RATE]` and `node bounds <node>
  [--frame N] [--fps RATE]` to inspect sampled values and measured/animated
  bounds; use `inspect --frame N --values` for all nodes at a frame.

### Value formats by path

| Type | CLI value | Paths |
| --- | --- | --- |
| scalar | number | `opacity`, `style.font_size` (>0), `style.letter_spacing`, `corner_radius`, `stroke.width` (>=0), `generic.scalar:*` |
| bool | `true`/`false` | `visible`, `generic.bool:*` (holds earlier value on segments) |
| color | `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa` or JSON `{r,g,b,a}` | `fill_color`, `style.color`, `stroke.color`, `generic.color:*` (hex is sRGB→linear; JSON is linear) |
| vec2 | `x,y` or `[x,y]` | `size` (rect/image/video/html size; ellipse radii = size/2), `generic.vec2:*` |
| vec3 | `x,y,z`, `[x,y,z]`, or `x,y` (z=0) | `transform.position`, `.rotation` (degrees), `.scale`, `generic.vec3:*` |
| vec4 | `x,y,z,w` or `[x,y,z,w]` | `generic.vec4:*` |
| transform | JSON object with optional `position`, `rotation`, `scale`, `anchor` | `transform`, `generic.transform:*`; omitted fields take identity defaults (position 0, rotation 0, scale 1, anchor 0) — include every field you mean |

Aliases: `position`, `rotation`, `scale`, `fill`/`fill-color` are accepted for
the typed paths. `fill_color` on a Text node also updates `style.color`.
Compatibility generic names remain honored: `generic.scalar:stroke.width`,
`generic.color:stroke.color`, `generic.scalar:mask.<id>.invert` (>=0.5 is
true), and `mask.<id>.enabled` (via `generic.bool:mask.<id>.enabled`).
Existing ADR 0013 generic names cover `mask.<id>.*`, `gradient.*`,
`stroke.gradient.*`, and `effect.<index>.*` (see editor-cli skill). Typed
`effect.<index>.<field>` strings are CLI conveniences; `project.json` stores
the generic `property_path` variants
`{"channel":"generic_scalar","name":"effect.<index>.<field>"}` or
`{"channel":"generic_color","name":"effect.<index>.color"}`.
Generic `vec2`/`vec3`/`vec4` paths (`generic.vec2:<name>`, `generic.vec3:<name>`,
`generic.vec4:<name>`; aliases `generic_vec2:`/`generic-vec2:`,
`generic_vec3:`/`generic-vec3:`, `generic_vec4:`/`generic-vec4:`) use
comma or bracketed values. Node plugin effect params are keyframed through
`plugin_effect.<index>.<param>` under `generic.scalar:` (float/int/enum
index), `generic.bool:`, `generic.color:`, `generic.vec2:`, `generic.vec3:`,
and `generic.vec4:` (ADR 0036); the param key must already exist in the
attachment's `params`, complex params/enum option names stay static,
missing indices/params are ignored deterministically, and invalid animated
values fail render typed:
```pwsh
ninocut animation channel add box anim --path generic.vec2:plugin_effect.0.offset --frame 0 --value "[0,0]" --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.vec2:plugin_effect.0.offset --frame 30 --value "[12,0]" --session-id <ID> --json
ninocut animation channel add box anim --path generic.scalar:plugin_effect.0.intensity --frame 0 --value 0.0 --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.scalar:plugin_effect.0.intensity --frame 30 --value 1.0 --session-id <ID> --json
```

### Easing (stored on the STARTING keyframe)

Easing on keyframe K applies from K to the next keyframe; the last keyframe's
easing is unused. Exact keyframe times snap to the keyframe value.

- `linear` (default), `step`/`hold` (hold start value)
- `ease` = cubic-bezier(0.25,0.1,0.25,1.0)
- `ease-in` = (0.42,0,1,1)
- `ease-out` = (0,0,0.58,1)
- `ease-in-out` = (0.42,0,0.58,1)
- `back-in` = (0.36,0,0.66,-0.56)
- `back-out` = (0.34,1.56,0.64,1) — overshoots above the end value
- `back-in-out` = (0.68,-0.6,0.32,1.6)
- `cubic-bezier:x1,y1,x2,y2` (or `cubic-bezier(x1,y1,x2,y2)`); x1,x2 in
  0..1, y finite.

Back curves intentionally overshoot; interpolation does not clamp scalars or
vectors. The renderer clamps opacity to 0..1.

### Channel modifiers

```pwsh
ninocut animation modifier list card float --path transform.position --session-id <ID> --json
ninocut animation modifier add card float --path transform.position --type loop --session-id <ID> --json
ninocut animation modifier add card float --path opacity --type ping-pong --count 4 --session-id <ID> --json
ninocut animation modifier remove card float --path opacity --session-id <ID> --json
```

- One modifier maximum per channel; adding a second fails `invalid_state`
  (remove first). `--path` must exist (`not_found` otherwise); removing a
  channel without a modifier fails `not_found`.
- CLI `--type loop|ping-pong` (`ping_pong` also accepted as an alias); the
  serialized JSON `type` is `loop` or `ping_pong`. `--count N` is total
  traversals including the initial forward traversal (`1` = play once; must
  be >= 1; `0` fails `invalid_argument`). Omitting count repeats for the whole
  clip time.
- Evaluation wraps (`loop`) or reflects (`ping_pong`) the keyframe span
  `[first,last]` after the last keyframe using exact rational time. Before the
  first keyframe the first value holds; up to the last keyframe normal
  interpolation applies. `animation modifier list` entries are
  `{path, path_text, type, count}`.

### Copying, staggering, shifting

```pwsh
# copy a clip with explicit new id and relative offset (or absolute --start/--start-frame)
ninocut animation clip duplicate card pulse --new-id pulse2 --offset-frames 8 --session-id <ID> --json

# copy the source clip to several nodes with staggered starts and deterministic ids
ninocut animation clip stagger card pulse --nodes card2,card3,card4 --offset-frames 4 --id-prefix pulse --session-id <ID> --json

# move all keyframes of one channel in time
ninocut animation channel shift card pulse --path opacity --frames 2 --session-id <ID> --json

# extend the clip when keyframes need more room
ninocut animation clip update card pulse --duration-frames 60 --session-id <ID> --json
```

`animation clip stagger` processes `--nodes` in list order, spaced by
`--offset-frames` per target (each subsequent target starts N frames later),
with deterministic IDs (inspect `animation clip list [NODE]` or
`animation clip list --node NODE`). `duplicate` accepts `--name`, absolute
`--start`/`--start-frame`, or relative `--offset-frames`/`--offset-time`.

## Media and codec facts (M24-M26)

- Asset extensions: `png`, `gif`, `webp`, `jpg`, `jpeg`, `avif`, `heic`, `heif`, `qoi`, `pnm`, `ppm`, `pgm`, `pbm`, `pam`, `psd`, `pcx`, `pict`, `pct`, `dpx`, `cin`, `emf`, `wmf`, `xwd`, `ras`, `sun`, `sgi`, `rgb`, `bw`, `rgba`, `glb`, `gltf`,
  `mp4`, `webm`, `avi`, `wav`, `mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`, `m4a`. PNG/JPEG/HEIC/HEIF and
  single-frame GIF/WebP are still; multi-frame GIF/WebP store all
  frames/delays/loop metadata, select frames deterministically at playhead
  time (image nodes) or clip source time (timeline image clips), hold the last
  frame after finite loops, and include frames/timing in the asset cache hash.
  MP3/FLAC/Ogg Opus/Vorbis/FLAC, FLAC/ALAC/Opus-in-MP4/M4A, raw AC-3/E-AC-3
  (decode-only v1; kinds `audio_ac3`/`audio_eac3`, mono through 5.1 WAV/SMPTE
  order, E-AC-3 primary substream 0 only, no encoder), and raw WavPack `.wv`
  (decode-only lossless v1 via pure-Rust `wavicle` 0.1.0; kind `audio_wavpack`,
  block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and
  32-bit float to deterministic PCM16, no encoder) are audio assets for timeline mixing and `audio
  analyze`.
- Render formats: `.mp4` (H.264/AAC or PCM, HEVC with `--video-codec hevc`,
  or AV1 with `--video-codec av1` plus AAC-LC/HE-AAC), `.png` (one frame), `.jpg`/
  `.jpeg` (one JPEG still frame, silent; `--video-quality` controls JPEG
  quality when given, otherwise resolved encoding default/preset, default 85),
  `.webm` (VP9/Opus default or AV1 with `--video-codec av1`, or silent), `.gif` (animated, loop infinite, silent),
  `.webp` (single frame lossless, silent). `--split N` (2-32) works for all
  formats; single-frame PNG/JPEG/WebP fail typed frame-count error with N>=2.
  PNG/JPEG/WebP/GIF reject audio/normalize/mastering/target-lufs flags.
  `--mastering` (MP4/WebM with audio; requires audio) enables multiband
  compressor + 4x true-peak limiter + target LUFS (default -14, `--target-lufs`
  requires `--normalize-audio` or `--mastering`); `--normalize-audio` without
  `--mastering` remains linear gain + -1 dBFS ceiling. Extension chooses
  format; unsupported combinations fail typed. Validate with `render start
  --dry-run` (`dry_run: true`, empty warnings on valid plan, no writes);
  summary includes `format`, `video_codec`, `audio_codec`, and
  `audio.mastering` when enabled.
- GIF output is quantized with 1-bit alpha thresholded at 128; WebP supports
  lossless/lossy still and animated output (`codec webp`), decode returns all
  frames via `codec frames`; JPEG decodes CMYK/YCCK/L12/L16; VP8/AV1/HEVC/
  ProRes/DNx/MXF/APV/Ogg Theora encode PNG sequences (`codec vp8|av1|hevc|prores|dnx|mxf|apv|theora`)
  and decode via `codec frames`; ProRes MOV and DNx MOV (`codec dnx --profile
  lb|sq|hq|hqx|444` default hq, 4:2:2 profiles require even width, alpha
  dropped opaque, `AVdn` output, <=100000 frames/16384 side/1 GiB) support
  optional PCM16 audio (`codec prores|dnx --audio WAV --audio-codec pcm`,
  `codec frames --audio WAV`, `codec convert`/`audio analyze`/`timeline audio`
  extraction; render .mov stays ProRes 422 HQ with `--audio WAV --audio-codec
  auto|pcm`; other audio codecs rejected; 1-8 ch 8000..=192000 Hz, no edit
  lists); DNx decode accepts `AVdn`/`AVdh` CIDs 1235..=1260 and 1270..=1274
  (8/10/12-bit 4:2:0/4:2:2/4:4:4/RGB, field-coded interlaced, alpha,
  BT.709/BT.2020); MXF (`codec mxf` `.mxf`; OP1a default frame-wrapped VC-3
  with optional Broadcast Wave PCM16 audio padded/truncated to picture duration,
  or `--op-atom` single-essence clip-wrapped VC-3 picture and no audio; same
  `--profile lb|sq|hq|hqx|444` default hq and even-width/opaque rules; output
  must be `.mxf`, `--audio-codec` pcm/auto, `--audio-bitrate` rejected typed;
  deterministic content-derived package IDs/timecode/zeroed timestamp;
  decode OP1a/OP-Atom VC-3 CIDs 1235..=1260/1270..=1274 to straight RGBA8
  and PCM wave/AES3 ST 331 sound to interleaved PCM16; `codec frames --audio
  WAV`, `codec convert`/`audio analyze`/`timeline audio` extraction; <=100000
  frames/16384 side/1 GiB/8 GiB RGBA, <=1024 tracks/1M audio chunks;
  unsupported picture/sound typed `not_implemented`, malformed/truncated/
  trailing/overlap/cyclic typed `invalid_argument`; render outputs are not
  `.mxf`); raw APV (`codec apv` `.apv`; pure-Rust `filmcraft-apv` 0.9.0,
  profiles 422-10/422-12/444-10/444-12/4444-10/4444-12/400-10 default
  422-10, aliases/numeric idc accepted, optional fixed `--qp` 0..=63/0..=75,
  4:2:2 even width, 4444 alpha, 400-10 monochrome, deterministic single-thread
  BT.709 limited-range `au_size`-prefixed `encode_raw_au` output; `--fps`
  and audio flags rejected typed `invalid_argument`; decode accepts
  `au_size`-prefixed or direct `aPv1` Access Unit to straight RGBA8 with
  bounded <=4096 PBUs/AU, <=100000 frames, <=16384 side, <=64M pixels/frame,
  <=1 GiB stream, <=8 GiB RGBA, strict trailing rejection, malformed/
  truncated typed `invalid_argument`, unsupported profile/layout/limit typed
  `not_implemented`; video-only, not a `codec convert` target, not render
  output); raw MPEG-2/MPEG-1 video (`.m2v`/`.mpv`/`.m1v`; decode-only v1 via
  pure-Rust `filmcraft-mpeg2v` 0.9.0, no encode command, start-code detection
  `mpeg2video`/`mpeg1video`, 4:2:0/4:2:2 chroma, field-pair weaving, B-frame
  display order, `repeat_first_field` without duplication, odd-dimension crop,
  limited-range integer BT.601/BT.709 to straight RGBA8 with nearest-neighbour
  chroma upsampling, <=1 GiB input/<=100000 frames/<=16384 side/<=64M
  pixels/<=8 GiB RGBA, 4:4:4 and limits typed `not_implemented`,
  malformed/truncated typed `invalid_argument`; video-only, not a `codec
  convert` target, not render output); Ogg Opus encode 48 kHz 1-8ch, Vorbis encode
  mono/stereo 8-192 kHz, Ogg FLAC mapping version 1.0 lossless 8/16/24/32-bit
  1-8ch 8-192 kHz (`--codec flac`, `.ogg`/`.oga`, deterministic), FLAC-in-MP4/M4A
  (`--codec flac` with `.m4a`/`.mp4`, audio-only fLaC/dfLa, probe adds
  `audio_bits_per_sample`), ALAC 16/24-bit mono/stereo 8-192 kHz and
  ALAC-in-MP4/M4A (`codec alac`/`--codec alac`, audio-only `alac` entry and
  magic cookie, probe adds `audio_bits_per_sample`), Opus-in-MP4/M4A (`--codec opus`
  on `.m4a`/`.mp4`; audio-only `Opus` + version-0 big-endian `dOps`, one 20 ms
  packet per sample, 48000 timescale, `stts` 960-sample durations with trimmed
  final sample, pre-skip 120, bounded decode with pre-skip/trailing trim; `.m4a`
  `M4A `/`isom`/`mp42`, `.mp4` `isom`/`isom`/`mp41`; labels `opus-m4a`/`opus-mp4`;
  probe reports `audio_codec: opus`, rate 48000, no bits per sample and
  pre-skip-trimmed frames/duration; 48 kHz PCM16 1-8ch, <=256 MiB/64M samples/
  1M MP4 samples; no video+Opus MP4 mux), Vorbis/FLAC
  decode 1-8ch (multiplexed CLI decode selects first logical stream; FLAC
  decode preserves PCM bit depth); HE-AAC v1 ADTS/M4A/MP4 (`codec heaac`, `--bitrate` 8..=192
  default 96; no gapless edit-list trim); MP3 CBR/VBR with gapless LAME trim; raw AC-3/E-AC-3 decode-only v1 (no encoder; `codec convert` rejects `.ac3`/`.ec3` targets typed; caps 256 MiB coded/64M PCM/1M frames; E-AC-3 primary substream 0 only, AHT/enhanced coupling/stream type 3 typed unsupported); raw WavPack `.wv` decode-only lossless v1 via pure-Rust `wavicle` 0.1.0 (no encoder; `codec convert` rejects `.wv` targets typed; caps 256 MiB coded/64M PCM/1M blocks; block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float, deterministic PCM16, strict block/CRC validation; hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported); FLAC extended 8/16/24/32-bit
  1-8ch 8-192 kHz. Codec CLI: `codec capabilities` and `codec hardware`
  (global; hardware reports available:false, no fake acceleration),
  `codec jpeg`, `codec ogg`, `codec convert`, `codec gif`, `codec webp`,
  `codec mp3`, `codec flac`, `codec alac`, `codec heaac`, `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora`,
  `codec probe` (format + `info` labels), `codec frames`; `codec convert`
  defaults JPEG 85 / Ogg 80 / Opus-in-MP4 80 / MP3 192 / HE-AAC 96, strict flag applicability
  (`--quality` JPEG/Ogg/Opus-in-MP4, `--bitrate` MP3/AAC, `--codec` Ogg/FLAC-in-MP4/ALAC-in-MP4/Opus-in-MP4, `--bit-depth 8|16`
  for `.png` targets; 16-bit PNG preserve/upsample/HDR clamp+sRGB OETF),
  inapplicable flags typed errors; probe adds PNG `image_bits_per_channel`/
  `image_color_type`, KTX2 `image_vk_format`/`image_type_size`/`image_mip_levels`, and QOI/JPEG XL/JPEG 2000/Netpbm/PSD/PCX/PICT/DPX/Cineon/XWD/Sun Raster/SGI RGB `image_channels` (PICT 1 grayscale-indexed/3 rgb/4 rgba; plus QOI `image_colorspace`, JPEG XL `image_bits_per_channel`/`image_color_type` (rgb/rgba/grayscale/grayscale_alpha/cmyk/cmyk_alpha)/`image_colorspace` (rgb/gray/xyb/unknown/cmyk) and `frame_count: 1` for non-animated inputs, JPEG 2000 `image_bits_per_channel` (SIZ precision)/`image_color_type` (grayscale/grayscale_alpha/rgb/rgba/indexed/yuv/yuva)/`image_colorspace` (rgb/gray/ycbcr/unspecified) and `frame_count: 1`, Netpbm/PSD/PCX/PICT/SGI RGB `image_color_type`, PCX/PICT/SGI RGB `image_compression`, Sun Raster/SGI RGB/XWD `video_bits_per_pixel`, XWD rgb/indexed/grayscale/blackandwhite + channels 3/1 + raw compression, DPX bits 8/10/16 + grayscale/rgb/rgba + channels 1/3/4 + raw compression + `video_bits_per_pixel` bit_size*channels, Cineon bits 10 + rgb + channels 3 + raw compression + `video_bits_per_pixel` 30, EMF/WMF bits 8 + rgba + channels 4 + `image_compression` metafile + `video_bits_per_pixel` 32 (WMF probe falls back to format `wmf` without `info` when unsupported), SGI RGB bits 8 + channels 1/2/3/4 grayscale/grayscale_alpha/rgb/rgba + raw/rle + video_bits_per_pixel 8/16/24/32, and PSD `image_color_mode`/`image_compression`). See `docs/codecs.md`.

## Motion recipes

- **Fade/slide/pop**: use native presets `project add-preset <fade-in|fade-out|
  slide-in|pop-in> --node ID --start N --duration N [--from x,y,z] [--to x,y,z]
  [--scale S] --session-id <ID>` or explicit `opacity`, `transform.position`,
  `transform.scale` channels. Keep IDs stable and avoid duplicate channels for
  the same property in one clip.
- **Staggered cards**: author one looped float clip on `card1`, extend its
  duration, then `animation clip stagger card1 float --nodes card2,card3,card4
  --offset-frames 4 --id-prefix float`. With `--type loop` and omitted count
  the motion repeats for the whole clip time.
- **Ping-pong pulse**: scalar `opacity` 0→1 with `ping-pong` and `--count 4`
  traverses forward, back, forward, back (four total traversals) over the keyframe
  span.
- **Animated text**: animate `style.font_size`, `style.color`,
  `style.letter_spacing`, `opacity`, and `transform.*`; use `node bounds
  --frame` to see measured bounds when auto-sizing.
- **Animated shapes/media**: `size` animates rect/image/video/html dimensions and
  ellipse radii (`size/2`); `corner_radius` animates uniform rect or image
  radii; use `node show --frame` to confirm effective properties.
- **Masks/gradients/effects**: animate with generic names documented in ADR
  0013, e.g. `generic.scalar:mask.focus.opacity`,
  `generic.bool:mask.focus.enabled`, `generic.scalar:gradient.angle`,
  `generic.color:gradient.stop.0.color`,
  `generic.scalar:gradient.stop.0.position`,
  `generic.scalar:effect.0.intensity`. Unknown generic names stay inert.
  Gradient stop colors/positions, linear angle, and the matching
  `stroke.gradient.*` paths are the supported animation mechanism for native
  gradient materials — there are no dedicated typed gradient paths. The stop
  count, gradient kind, radial shape/center, and add/remove of stops stay
  static; animated positions clamp to 0..1; `fill_color` is ignored while a
  fill gradient exists. Create the gradient first, e.g.:
  `ninocut node create --kind rect --id bg --size 1920,1080 --fill-gradient-kind linear --fill-gradient-angle 90 --fill-gradient-stop "#ffffff@0" --fill-gradient-stop "#2563eb@1" --session-id <ID> --json`
  then add channels with `--path generic.color:gradient.stop.0.color` or
  `--path generic.scalar:gradient.stop.0.position`. For palette swaps or
  looks beyond fixed native stops, stack two full-frame gradient layers and
  animate only `opacity` (crossfade), which is deterministic and cheap.

## Native 2D limitations and workarounds

- **Native temporal motion blur/shutter v1 (M38):** opt-in scene
  `motion_blur {enabled, shutter_angle_degrees: 0..=360, samples: 1..=32}`
  (defaults disabled/180/8) or `render start`/`capture`/`inspect` flags
  `--motion-blur`/`--no-motion-blur`, `--shutter-angle DEGREES`,
  `--motion-blur-samples N` (CLI > scene > default). Active settings render N
  full-frame subframes at exact rational centered shutter times through the
  existing animation/effects/masks/precomps/HTML/3D pipeline, average linear
  premultiplied RGBA frames deterministically, and sRGB-encode; samples 1,
  shutter 0, or disabled bypass extra renders byte-identically. Per-node
  `motion_blur: false` holds that node's own animation at frame-center time
  while descendants and animated parents still move (`true`/omitted inherits).
  Limits: no per-pixel motion vectors, no isolated per-layer pixel motion blur
  (whole frames accumulate), no timeline/video source resampling across
  subframes, stateful node plugin effects run once per subframe, and cost is
  up to 32 full renders per output frame. For per-layer-only smear or
  shape/text warp, approximate manually with ghost layers at bracketing
  positions/scales, pre-blurred trail layers, or installed distortion plugins
  (FX issues go to `theMikudev/NinoCut-MainFX`).
- **Gradient stop/color animation:** supported via the generic ADR 0013 paths
  above (`gradient.stop.<i>.color`/`.position`, `gradient.angle`, and
  `stroke.gradient.*`), never via typed paths; stop count and radial
  center/shape are fixed at creation. Stacked gradient layers with animated
  `opacity` are the workaround when you need more than a fixed-stop color
  fade.
- **Italic/oblique text limits and faces:** `text_style.font_style` accepts
  `normal|italic|oblique` (default normal, omitted in JSON when normal) and
  `--font-family "Times New Roman Italic"` resolves via style-suffix alias.
  Face selection picks the closest available face (italic prefers italic, then
  oblique, then normal; oblique prefers oblique, then italic, then normal).
  When the selected face is upright, cosmic-text applies its synthetic
  14-degree fake-italic skew for italic/oblique requests (advances unchanged);
  synthetic emboldening is not generated. Italic-only faces imported with
  `font import` (for example `InstrumentSerif-Italic.ttf`, family
  `Instrument Serif`) resolve by family, explicit style, or suffix alias; a
  missing family still emits `missing_font`.
- **Image `corner_radius` is a hard native clip:** image nodes support
  `corner_radii` (uniform `corner_radius` / per-corner values) clipped in
  node-local rounded-rect space on CPU/GPU, including rotated nodes/groups and
  all four radii, without needing a rect mask or `clip_approximated`. It
  clips image content only: no border, background fill, or feather (image
  strokes remain unsupported; use a mask for feather or non-rect shapes).
  Non-`fill` image nodes and video nodes without radii clip to the node box
  with an exact local rect clip on CPU/GPU, including rotated/scaled nodes
  and groups, and do not emit `clip_approximated` (`fit: fill` avoids the
  fit clip when aspect allows).
- **No 2D shape/text warp, deformation, or path-command morphing:** path
  `commands` and shapes are static geometry; text supports typed style/size
  and affine `transform.*` only. There is no morph between path command sets
  and no native bezier/bend/wave warp for rects, ellipses, paths, or text.
  Approximate with stepped shape/path swaps and opacity/scale transitions or
  stacked blurred ellipses for a fluid trail look. If you need distortion,
  install an image-effect plugin that provides warp/distortion (for example a
  MainFX distortion effect if installed) and attach it with
  `node plugin-effect add` or apply it with `render start --effect-plugin`;
  node plugin effects require same-region RGBA8 output and have a host fuel
  budget. FX plugin limitations, bugs, and fuel/efficiency issues belong to
  the dedicated `theMikudev/NinoCut-MainFX` repository, not NinoCut.

## Preview, verify, and quality rules

- Preview frames: `capture --session-id <ID> --project scene.json --frame N
  --output .\frames --backend cpu --json` or `inspect --frame N --values
  --backend cpu --session-id <ID>`.
- Storyboard: `inspect --timeline 0:120 --sheet .\storyboard --step 10
  --columns 4 --backend cpu --session-id <ID>`. Do not write custom
  contact-sheet scripts.
- Render draft MP4/WebM or animated GIF: `render start --output draft.mp4
  --frames 0:120 --fps 30 --quality preview --backend cpu --session-id <ID>
  --json`; preview plan first with `render start --dry-run --json` (validates
  format/audio plan/encoding/fonts, `dry_run: true`, no writes). Read warnings;
  use `--strict-warnings` (alias `--fail-on-warning`) for final renders.
  `--split N` (2-32) works for every render format (single-frame PNG/JPEG/
  WebP fail typed frame-count error); `.gif` is silent and rejects explicit
  `--audio`/`--normalize-audio`/`--mastering`/`--audio-bitrate`; `.png`,
  `.jpg`/`.jpeg`, and `.webp` take exactly one frame and reject audio/
  mastering flags.
- Use `--backend cpu` for byte-reference comparisons; `gpu`/`auto` now
  support gradients/paths/masks/track mattes/effects/blends/clips/groups over RGBA16F
  without `gpu_cpu_fallback`, falling back only on explicit adapter limits/
  validation errors (fixed adapter/driver deterministic, ~6-8 code values from
  CPU).
- **Performance**: CPU HTML/CSS parse effects (`html_parse`: blur/shadow/glow/color_adjust) process bounded
  regions (content bounds + reach) and are byte-identical to the reference.
  Partial dirty-region rendering supports effects/masks/clips/groups without
  unconditional full-frame fallback: CPU region is byte-identical inside the
  dirty rect (expanded by effect reach). The 2D GPU region path renders
  region-sized canvas/intermediate/final/readback resources with bounded effect
  scratch (nested unbounded effect groups keep full-target scratch and composite
  only the requested region); failures/fallbacks report `partial_render_fallback`.
  For many decorative glows (e.g. 28 small glow layers), guidance is to replace
  them with radial-gradient ellipses plus `--blend-mode add` and reserve real
  glow for hero elements; use `--split` only with enough RAM/CPU. No timing
  numbers are invented here; measure on your machine.
- Keep blur/shadow/glow radius <= 128 px (larger clamps with a warning).
- Do not promise motion the schema cannot express: native temporal motion
  blur/shutter v1 is opt-in full-frame subframe accumulation (`motion_blur` or
  `--motion-blur`/`--shutter-angle`/`--motion-blur-samples`; per-node
  `motion_blur: false` holds that node at frame center), but there is no
  per-pixel motion-vector motion blur, isolated per-layer accumulation,
  timeline/video subframe resampling, shape/text warp, or morphing between
  path command sets, no JS runtime (`project run-script` is a typed
  `not_implemented` stub), and no HTML CSS transition/keyframe sampling.
  Gradient stop/color animation exists only through the generic ADR 0013
  channels described above.
- Checkpoint before risky edits (`checkpoint create --label NAME`, `list`,
  `restore ID`, `compare A B` with `--session-id`). Stop sessions with
  `session stop --id <ID>`.
