# ADR 0040: Reusable precompositions (precomps)

- Status: accepted (2026-12-19)
- Source: M34 After Effects-style compositing (reusable precompositions).

## Decisions

1. **Additive scene model:** `Scene` gains an optional `precomps` map
   (omitted when empty, so existing scene JSON and content hashes are
   unchanged) keyed by stable `PrecompId`. Each `PrecompDefinition` has
   `name`, positive `width`/`height`, `background`, its own flat `nodes`
   map, `roots`, and `animations`, validated with the same hierarchy and
   animation rules as the outer scene. Definition-local node ids are scoped
   separately from outer scene node ids; nested references, cycles, and
   missing references are rejected by `Scene::validate` (nesting depth limit
   32, checked with memoized DFS).
2. **Instances:** `NodeKind::Precomp { precomp, time_offset, time_scale,
   time_remap }` is an ordinary scene node with transform, anchor, visible,
   opacity, blend mode, effects, masks, plugin effects and optional outer
   hierarchy children. Its intrinsic canvas is the referenced definition's
   `width` x `height`; `Scene::node_local_bounds` resolves the scene-aware
   bounds. Multiple instances share one definition; definition edits update
   every instance and invalidate content hashes/frame caches.
3. **Exact rational time semantics:** parent-scope time `t` maps to instance
   local time `remap((t - time_offset) * time_scale)`. `time_offset` is a
   rational `Time` (default `0/1`), `time_scale` is a rational factor stored
   as `Time { numerator, denominator }` (default `1/1`; `0/1` freezes at the
   remapped zero point), and optional `time_remap.keyframes` map input time
   `at` to output time `value` piecewise-linearly with exact rational
   interpolation, clamping before the first / after the last keyframe (up to
   1024 keys, strictly increasing `at`). Definition node animations and
   media/3D lookups sample at the mapped local time; nested instances compose
   mappings recursively.
4. **Render pipeline:** each instance renders its definition roots through the
   existing display-list/CPU/GPU path into one offscreen group layer:
   definition background first (if non-transparent), then children, clipped to
   the definition rect in target space, with instance opacity/blend/effects/
   masks/plugin effects applied to the composite. Definition children are
   wrapped in an isolation group so they never leak into the outer scene.
   Descendant layer ids and plugin-effect host keys are deterministically
   scoped as `instance:child[:descendant]` (stable FNV-1a suffix if longer
   than 128 bytes). Max nesting depth 32 keeps untrusted input bounded.
5. **Bounds/cache/HTML:** node world bounds for a precomp instance use the
   transformed definition canvas union outer children plus effect/plugin
   padding (conservative, deterministic); cache keys already hash the full
   scene JSON including definitions. Static `project export-html` marks
   precomp instances as unsupported empty markers; HTML frame export renders
   each precomp instance as a per-node raster fallback tile with
   `HtmlParity::RasterFallback` and metadata (precomp id, size, mapped local
   time). Rotated instances use an axis-aligned target-space clipping
   approximation and emit `clip_approximated`.

## CLI and schema

- `precomp create|update|remove|list|show` manage definitions with
  `--definition JSON` or session-contained `--definition-file FILE`
  (`{nodes, roots, animations}`; optional width/height/background/name flags;
  remove rejects referenced definitions with `invalid_state`).
- `node create --kind precomp --id ID --precomp SOURCE [--time-offset TIME]
  [--time-scale RATIO] [--time-remap JSON | --time-remap-file FILE]
  [--clear-time-remap]` and `node update` create/edit instances;
  `node show`/`bounds`/`query`/`tree` report precomp info and mapped local
  time.
- `schemas/scene.schema.json` (and embedded scene copies in project and
  checkpoint schemas) add the optional `precomps` map, `precomp` node kind,
  and time remap definitions; schema version `ninocut.scene/v1` stays
  additive.

## Limitations

- Precomp isolation clipping is an axis-aligned target-space rectangle;
  rotated instances are conservative and report `clip_approximated`.
- Static HTML/CSS export does not expand definitions; HTML frame export uses
  raster fallback tiles per precomp instance (inner nodes are not DOM objects).
- Definition node animation editing uses definition JSON content replacement;
  only outer scene nodes have direct `animation ...` CLI commands today.
- Precomp definitions cannot be removed while referenced.
