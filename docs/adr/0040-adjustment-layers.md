# ADR 0040: Adjustment layers (M34 compositing first feature)

- Status: accepted (2026-12-19)
- Source: M34 first feature request for After Effects-style compositing.

## Context

NinoCut scenes are flat node maps with sibling-ordered paint lists, native
effects/plugin effects, masks, opacity, and blend modes executed through the
shared display-list `Layer::group` offscreen path on CPU and GPU. M34 starts
with adjustment layers that affect already-painted lower content without
changing existing scene rendering when unused.

## Decisions

1. **Additive model:** `Node.adjustment: bool` defaults to false and is omitted
   from JSON when false. Only childless `kind: "group"` nodes may set it;
   non-group nodes and groups with children fail typed validation. Helper
   `Node::adjustment_group`. Scene/project/checkpoint schemas allow the optional
   boolean only on the group node variant.
2. **Compositing scope:** each sibling list (root list or one parent's
   children) is a composition scope. Visiting an adjustment layer wraps all
   layers accumulated below it since the start of that scope (including earlier
   adjustment wrappers) in `Layer::group(adjustment_id, inner)` carrying the
   adjustment's native effects, enabled plugin effects, masks (world affine
   from the adjustment transform), own opacity, and blend mode. Later siblings
   composite above; multiple adjustments chain bottom-to-top. The adjustment
   has no own content and cannot have children; empty backdrop and
   invisible/zero-opacity adjustments are no-ops leaving lower layers
   untouched. Masks use existing group-mask semantics (they clip the composed
   adjusted result).
3. **Bounds/cache/HTML:** visible adjustment layers return the full target
   rectangle from `node_world_bounds`/`dirty_rect_for_nodes` (expanded by
   effect/plugin padding conservatively); scene content hash includes
   `adjustment` and cache keys use it. `scene_to_html` still emits
   `data-adjustment="true"` plus a diagnostic. HTML frame export rasterizes
   the affected lower-sibling block through the last effective adjustment in
   each sibling scope into one shared scope PNG tile carried by that
   adjustment; adjustment metadata keeps `adjustment: true` with feature
   parity `adjustment: raster_fallback`, affected siblings stay addressable
   metadata-only wrappers with `adjustment_scope: raster_fallback`, and no
   `adjustment_html_export_unsupported` warning is emitted. Raster render
   remains the pixel-accurate output.
4. **CLI/JSON:** `node create/update --adjustment [BOOL]` (bare means true,
   explicit true/false accepted), capabilities expose the flag from clap.
   `node show`, `node query`, `node bounds`, `node show --frame`, `node tree`,
   and `animation evaluate` include `adjustment: true` only when true; false
   outputs remain byte-identical to pre-M34 behavior.

## Consequences

- CPU and GPU share existing group effect/mask/plugin pipelines, so both
  backends apply identical deterministic adjustment semantics within existing
  GPU tolerance.
- Adjustment dirty regions are conservative (full target) rather than tightly
  fitted to lower siblings.
- Precomps, mattes, layer styles, and effect stacks remain future M34 phases.
