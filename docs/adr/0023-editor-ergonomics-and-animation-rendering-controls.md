# ADR 0023: Editor ergonomics, animatable model extensions, rendering/audio controls, and diagnostics

- Status: accepted (M23, post-1.0 usability milestone)
- Date: 2026-12-17
- Source: AI-agent production feedback for NinoCut 1.1.0 (NINOCUT-PROBLEME-UND-FEATURES.md)

## Context

A production edit authored by an AI agent surfaced concrete gaps: system fonts
were not discovered by the portable build, text warnings were ambiguous, text
metrics and anchor/pivot semantics were unclear, path fill-rule input was
inconsistent, several core properties were not animatable, animation lacked
loop/ping-pong modifiers and stagger/offset helpers, render strictness and
bitrate controls were missing, audio had no overview/clipping/LUFS tooling,
and inspection lacked sampled values and contact sheets. Existing projects and
the v1 scene/project schema must remain compatible.

## Decisions

### 1. Backward-compatible model changes

- **Anchor/pivot mode:** add optional node field `anchor_mode` with values
  `legacy` (default, omitted in JSON) and `pivot`. Legacy keeps the existing
  double-anchor behavior. Pivot uses `transform.anchor` as the normalized pivot
  inside the node's intrinsic box: `transform.position` is the pivot location,
  rotation/scale happen around the pivot, and the unrotated visible bounds are
  `position - anchor*size .. position + (1-anchor)*size`. Groups (zero
  intrinsic size) pivot at `position`. Paths normalize their intrinsic origin
  into their pivot-local box. Scene bounds, rendering, animation, HTML frame
  export, and collision/bounds calculations must agree.
- **Text box size:** `box_size` accepts the existing `[w,h]` array or the
  string `"auto"`; absent `box_size` also means auto-size in the engine.
  Auto-size measures the laid-out text (honoring `max_width` wrapping) and
  renders into the measured box, so local/world bounds and painted glyphs
  agree. Fixed boxes keep fixed dimensions and emit `text_truncated` when lines
  do not fit vertically.
- **Path fill rule aliases:** scene JSON accepts `non_zero`, `nonzero`, and
  `non-zero` for NonZero and `even_odd`, `evenodd`, `even-odd` for EvenOdd;
  serialization stays canonical `non_zero`/`even_odd`.
- **Animatable property paths:** add typed paths `style.color` (color),
  `style.font_size` (scalar, > 0), `style.letter_spacing` (scalar),
  `size` (vec2; rect/image/video/html size; ellipse radii = size/2),
  `corner_radius` (scalar, uniform rect radii), `stroke.width` (scalar
  >= 0), and `stroke.color` (color). Existing `fill_color` also updates a
  Text node's `style.color`; generic scalar/color names `stroke.width`,
  `stroke.color`, `mask.<id>.invert` (>= 0.5 boolean), and
  `mask.<id>.enabled` are honored for compatibility. The renderer and HTML
  frame export apply all paths deterministically.
- **Channel modifiers:** `AnimationChannel` gains optional
  `modifiers: Vec<ChannelModifier>` (omitted when empty, max one modifier):
  `{"type":"loop","count":N?}` and `{"type":"ping_pong","count":N?}`.
  `count` is the total number of traversals including the initial forward
  traversal; absent repeats for the whole clip time. Evaluation wraps/reflects
  the keyframe span `[first,last]` using exact rational time; values before
  the first keyframe still hold the first value.
- **Easing names:** accept shorthand aliases in addition to
  `linear`, `step`/`hold`, and `cubic-bezier(...)`:
  `ease`, `ease-in`, `ease-out`, `ease-in-out`, `back-in`, `back-out`,
  `back-in-out`. Segment easing remains attached to the starting keyframe.
- **Validation hint:** keyframes outside the owning clip duration produce an
  error naming the channel, keyframe time, clip duration, and a hint to extend
  the clip or move the keyframe; CLI adds `animation clip update` to adjust a
  clip's start/duration/name.

### 2. Fonts and text diagnostics

- Default font loading in the CLI: if `NINOCUT_FONTS` is set (a directory),
  load fonts from that directory plus the embedded OFL Noto fallback; otherwise
  load discovered system fonts plus bundled font directories (next to the
  executable, `fonts/`, install app fonts, `assets/fonts`) and the embedded
  fallback. Explicit invalid `NINOCUT_FONTS` paths fail with a typed error.
  `status --json` reports font source, face/family counts, and
  `NINOCUT_FONTS`; `--help` documents the environment variable.
- Family selection supports comma-separated fallback family lists and
  weight-suffix aliases (for example `Orbitron Black` -> family Orbitron with
  weight 900) when the exact family name is absent.
- Text warnings map to distinct machine-readable codes with details:
  `missing_font` (requested family and fallback family or none),
  `missing_glyph` (character/codepoint/paragraph and family), and
  `text_truncated` (hidden line count, from `max_lines` or canvas/box clip).

### 3. CLI authoring, inspection, and rendering controls

- `node create/update` accept `--anchor-mode legacy|pivot`; `--box-size`
  accepts `auto` or `W,H`; setting a gradient fill/stroke auto-clears the
  conflicting solid paint unless both are explicitly passed (then error).
- `node bounds` accepts optional `--frame`/`--fps`, uses measured text metrics
  and animation, and reports `anchor_mode`, local/world/visible bounds, and
  visibility/opacity at that frame. `node show` accepts optional `--frame`/
  `--fps` and returns sampled animation channels and effective properties.
- Animation CLI adds new paths and easing aliases, `animation clip update`,
  `animation clip duplicate` with start/offset options, `animation clip
  stagger` across target nodes, `animation channel shift`, and
  `animation modifier list/add/remove`.
- `render start` gains `--strict-warnings` (alias `--fail-on-warning`),
  `--video-quality 1..=100`, `--audio-bitrate` (kbps, codec-validated),
  `--encoding-preset web|balanced|high`, and `--normalize-audio` with
  `--target-lufs` (default -14 LUFS, peak ceiling -1 dBFS). Warnings are
  reported as usual; strict mode fails typed and removes incomplete output.
  Split workers honor preview/draft scaling; audio analysis/clipping warnings
  are reported and normalization is deterministic. `--help`/docs describe
  file-size expectations and linear-light opacity (example: 0.2 linear alpha
  over black is about 50% sRGB brightness, roughly #bcbcbc, not 20%).
- `project validate --stats` reports structure/animation/asset counts,
  unused assets, and per-frame active node counts for timelines.
- Storyboard contact sheet via `inspect --timeline START:END --sheet DIR`
  (with `--step`, `--columns`, `--cell-width`, `--cell-height`) writes a
  contact-sheet PNG and manifest using `ninocut-verify`; `inspect --frame N
  --values` adds sampled animation values.
- `capabilities --json` includes each command's flags, generated from clap;
  `parse_vec3` accepts `X,Y` (z=0) or `X,Y,Z` and help text matches.
- `timeline audio` reports tracks/clips (asset availability, gain, pan, solo,
  mute, fades, unsupported speed), mix peak/RMS/LUFS/clipping, and warnings.
- `audio synth` generates deterministic 48 kHz stereo PCM16 WAV from
  waveforms (sine/square/saw/triangle/noise with ADSR, frequency sweep, amplitude,
  pan, seed) and SFX presets (kick, snare, hi-hat, riser, impact). A documented
  bring-your-own-WAV workflow remains for full music production.

### 4. Performance and audio analysis

- CPU offscreen effect passes (blur, shadow, glow, color adjust) operate on
  bounded regions derived from content bounds plus effect reach instead of
  full target-sized buffers, preserving deterministic output while greatly
  reducing glow/blur cost on small layers. GPU effects/gradients still fall
  back to CPU with `gpu_cpu_fallback` and are documented; skills include a
  performance table and guidance.
- Audio analysis implements peak/RMS, clipping counts, and ITU-R BS.1770-style
  K-weighted gated integrated loudness for 48 kHz stereo mixes, plus
  deterministic gain normalization with a peak ceiling. Full music/SFX stems
  can be generated with `audio synth` or supplied as PCM16 WAV assets.

## Consequences

- Scene/project schema changes are additive (`anchor_mode`, `box_size: "auto"`,
  fill-rule aliases, new animation paths/modifiers). Existing projects render
  deterministically under legacy defaults; users opt into pivot semantics.
- Font discovery now uses system fonts by default in the portable build while
  `NINOCUT_FONTS` remains an explicit override; deterministic rendering still
  requires the same fonts on the same machine or pinned font directories.
- All project builds/tests remain GitHub Actions-only; milestone completion
  requires full CI on main and documentation/skill/changelog/roadmap updates.
