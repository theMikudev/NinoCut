# 0040 - Track mattes for scene layers

## Status

Accepted (M34 After Effects-style compositing, track matte slice).

## Context

M34 direction adds After Effects-style layer compositing to the scene model.
The first slice adds deterministic alpha/luma track mattes without changing
existing scenes: legacy scene JSON omits the new optional node field and all
existing render, cache, CLI, and schema behavior stays unchanged when unused.

## Decision

### Scene model

Every `Node` gains an optional additive field:

```json
"track_matte": { "layer": "matte-layer", "mode": "alpha" }
```

`mode` is one of `alpha` (default), `luma`, `alpha_inverted`, or
`luma_inverted` (`TrackMatteMode`, serde snake_case). `track_matte` is
skipped in serialized JSON when absent, so legacy scenes keep their exact JSON
and content hash. Because scene content hashing uses canonical scene JSON,
changing the matte layer, mode, or any matte content changes the hash,
snapshot, and frame cache key.

`layer` must name a sibling node in the same parent scope: nodes with the same
`parent` value, including roots that share the null parent scope. Validation
rejects missing (`track_matte_missing`), self (`track_matte_self`),
non-sibling (`track_matte_not_sibling`), and cyclic
(`track_matte_cycle`) references with typed `SceneError` variants. Acyclic
chains (A matted by B, B matted by C) are valid.

### Render semantics

The target layer is rendered into its normal offscreen scratch region
(content, or the wrapped node+subtree when the node has children or a mask).
Then, in order:

1. target masks multiply composed alpha (existing behavior);
2. track matte coverage multiplies composed alpha;
3. target native effects run (existing behavior);
4. target node plugin effects run (existing behavior);
5. target opacity, blend mode, and clip composite into the destination.

The matte node is rendered standalone into a transparent same-region buffer in
the same parent coordinate space and world transform, with the same animation
sample, assets, HTML states, and frame index. Its own transform, opacity,
masks, native effects, plugin effects, and track matte chain apply; ancestor
group opacity is excluded because that opacity is applied once to the target
subtree. The matte node remains a normal sibling in scene paint order unless
the scene hides it; the renderer never hides it automatically. A hidden or
empty matte yields zero alpha/luma coverage (and full coverage for inverted
modes).

Coverage formulas use the linear straight-alpha working space:

- `alpha`: `clamp(matte.a, 0, 1)`
- `luma`: `clamp(clamp(0.2126*r + 0.7152*g + 0.0722*b, 0, 1) * clamp(a, 0, 1), 0, 1)`
- inverted variants: `clamp(1 - coverage, 0, 1)`

The display list adds `Layer::matte: Option<LayerMatte>` where
`LayerMatte { mode: MatteMode, layers: Vec<Layer> }`. Both the CPU reference
and GPU renderer implement coverage natively (GPU fragment shader
`fs_matte`); there is no CPU fallback for track mattes. Both backends use the
same mask-before-matte-before-effects order, region-crop semantics, and
plugin-host resolution. GPU output matches CPU within the existing ~6-8 code
value tolerance and region renders match the full GPU crop exactly on a fixed
adapter.

### Bounds and caching

`node_world_bounds` unions a target's bounds with its direct matte bounds.
`dirty_rect_for_nodes` closes transitively over the undirected track matte
dependency graph, so dirtying a matte includes dependent targets and
dirtying a target includes its matte. Partial CPU region renders remain
byte-identical to the full render crop when the dirty rect covers that union.

### CLI and schemas

`node create` and `node update` (visible alias `node set`) accept
`--track-matte LAYER_ID[:alpha|luma|alpha-inverted|luma-inverted]` and
`--clear-track-matte`. The query filter `--has-track-matte BOOL` is added.
`node show`, `node bounds`, and `node query` expose `track_matte` (and
`has_track_matte`) in their JSON payloads; the full serialized node keeps the
field. Scene, project, and checkpoint schemas gain additive
`track_matte`/`track_matte_mode` definitions. CLI creation, update, delete,
duplicate (with subtree reference remapping), and import validate the scene
before saving so invalid matte graphs never persist.

## Limits

HTML frame export per-node tiles and legacy `project export-html` do not
evaluate track matte semantics; use pixel rendering (`render start`) for
byte-reference compositing. Full HTML export compositing parity for track
mattes is future work.
