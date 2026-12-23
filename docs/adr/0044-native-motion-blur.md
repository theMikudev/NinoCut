# 0044 - Native Motion Blur Engine v1 (M38)

## Status

Accepted (M38 v1 implementation).

## Context

NinoCut renders animated 2D/HTML/3D/precomposition scenes only at the integer
output frame time. Fast motion produces hard snaps and there is no native way
to expose a camera shutter; a blur filter is not temporal motion blur. M38 adds
a deterministic, headless, agent-first temporal accumulation pass that reuses
the existing scene evaluation and CPU/GPU renderers without changing existing
disabled-scene output or cache hashes.

## Decision

### Data model and precedence

- Add optional scene setting
  `motion_blur: { enabled, shutter_angle_degrees, samples }` on
  `ninocut.scene/v1` scenes (also embedded in projects and checkpoints):
  defaults `enabled: false`, `shutter_angle_degrees: 180.0` (range 0..=360
  finite), `samples: 8` (integer range 1..=32). The scene field is omitted
  from JSON when absent, and node `motion_blur` is omitted when unset, so
  existing scenes deserialize and serialize byte-identically with unchanged
  content hashes.
- Add optional per-node `motion_blur: bool` (omitted when unset). `false`
  opts that node out of subframe time: its own animation sample is evaluated
  at the frame-center time for every subframe. Descendants and animated
  parents still move normally. `true` is equivalent to omission (inherits the
  global setting and never enables blur by itself). This is temporal
  accumulation of the full frame, not isolated per-layer pixel motion blur or
  motion vectors; a held node still rides an animated parent rigidly.
- CLI flags `--motion-blur` / `--no-motion-blur`, `--shutter-angle DEG`, and
  `--motion-blur-samples N` on `render start`, `capture`, and `inspect`
  override the scene values. Precedence is CLI > scene > default. Invalid
  values fail typed `invalid_argument`; `--split` workers receive the same
  overrides.
- Effective settings are reported in `render start` (summary and dry-run),
  `capture`, and `inspect` as `motion_blur: { enabled, active,
  shutter_angle_degrees, samples, subframes_per_frame }`.

### Subframe time and accumulation

- Blur is active only when `enabled`, `shutter_angle_degrees > 0`, and
  `samples > 1`. Disabled, shutter 0, or samples 1 bypasses subframe rendering
  and uses the existing single-frame path byte-identically.
- For output frame `k`, frame rate `num/den`, shutter angle `theta` (converted
  to exact rational microdegrees `round(theta * 1_000_000) / 1_000_000`), and
  `N = samples`, each sample `i = 0..N` is evaluated at the exact rational
  time

  `t_i = k * den / num + ((i + 0.5) / N - 0.5) * (theta / 360) * (den / num)`

  computed with integer arithmetic (i128) and reduced into `Time`; no
  floating timeline accumulation is used. Sample offsets are symmetric and
  centered on the frame time, spread across the open shutter interval
  `(center - theta*den/(720*num), center + theta*den/(720*num))` seconds with
  endpoints excluded (each sample represents an equal sub-interval).
  Frame 0 may therefore evaluate negative times and the last frame may pass
  the nominal end; times are not clamped to a timeline range. For `N = 1`
  the time is exactly the frame center.
- For each subframe the engine evaluates scene/precomposition animations,
  transforms, opacity, effects, masks, HTML/3D/image-frame state via the
  existing display-list pipeline, renders to a linear premultiplied RGBA
  float frame (`LinearFrame`, f32; GPU reads back the `RGBA16F` working
  canvas), sums equal-weight samples in deterministic sample order, divides by
  `N`, unpremultiplies, and sRGB-encodes the RGBA8 frame with the existing
  color conversion. Stateful node plugin effects run once per subframe in
  deterministic order. Timeline overlays and video-node source frames are
  still sampled at the integer output frame's playhead and held across
  subframes (documented v1 limit).

### Caching, dirty regions, split, and bounds

- Frame cache keys include the effective motion blur settings and subframe
  count when blur is active; when inactive the key format is unchanged. Scene
  content hashes include scene/node motion blur fields when present, so
  checkpoints and scene-keyed caches invalidate on change. CLI overrides are
  per-render and are not persisted into projects/checkpoints.
- `render_dirty` cannot reuse a non-blurred `previous` frame when motion blur
  is active; it falls back to a full blurred render and emits
  `partial_render_fallback` explaining temporal accumulation requires the full
  frame.
- `--split` forwards the motion blur override flags to each capture worker;
  each worker accumulates deterministically from the same scene, so split
  output matches single-process output byte-identically.
- Bounds: 1..=32 samples and 0..=360 degree finite shutter. Cost is up to 32
  full scene evaluations/renders per output frame even for static scenes;
  samples 1/disabled/shutter 0 avoids extra renders.

## Consequences

- Existing scenes, outputs, and cache keys are unchanged when motion blur is
  omitted/disabled.
- v1 has no per-pixel motion vectors, no per-layer isolated accumulation, no
  shape/text warp, and holds timeline/video source frames at the integer
  frame playhead; these limits are documented in CLI docs and skills.
- Deterministic CPU/GPU intent is preserved subject to existing GPU
  half-float/hardware conversion tolerance.
