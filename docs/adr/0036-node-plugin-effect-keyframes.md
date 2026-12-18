# ADR 0036: Node plugin effect parameter animation (keyframed generic channels)

- Status: accepted (2026-12-18)
- Source: remaining node/layer plugin effect gap: plugin params were static.

## Animation channels

Add generic vector channel types to the animation model:
- `PropertyPath::GenericVec2(String)` (ValueKind::Vec2; serde channel
  `generic_vec2`; display `generic.vec2:<name>`)
- `PropertyPath::GenericVec3(String)` (ValueKind::Vec3; serde channel
  `generic_vec3`; display `generic.vec3:<name>`)
Validate names with existing generic identifier grammar; CLI
`parse_property_path` accepts `generic.vec2:<name>`, `generic_vec2:<name>`,
`generic-vec2:<name>` (and vec3 equivalents); `parse_anim_value` accepts
`[x,y]`/`[x,y,z]` and maybe `x,y`/`x,y,z` consistent with existing vec
parsing. Update scene/project/checkpoint schemas (channel const entries) and
schema tests; update error text listing supported paths.

Node plugin effect parameter channels use names
`plugin_effect.<index>.<param>` (zero-based index into
`node.plugin_effects`, param identifier `[A-Za-z_][A-Za-z0-9_]*`):
- GenericScalar -> JSON number (finite; sample values valid for manifest param
  type)
- GenericBool -> JSON bool
- GenericColor -> JSON array [r,g,b,a] clipped/sanitized 0..1 (same color
  sanitation as existing animation)
- GenericVec2 -> JSON array [x,y] (finite x,y)
- GenericVec3 -> JSON array [x,y,z] (finite)
`apply_animation_sample` updates the cloned node's
`plugin_effects[index].params[param]` before rendering/HTML export. Channels
for missing indices/params or incompatible value kinds are ignored
deterministically like existing generic channels. Complex params (curve,
gradient, lut, matrix, path), enum option-name keyframes and vec4 remain
static in this initial include (scalar can animate int/enum indices).

## Amendment (M31)

`vec4` plugin effect params are now animatable through
`PropertyPath::GenericVec4` (`generic_vec4` serde tag, `generic.vec4:<name>`
display, `[x,y,z,w]`/comma CLI values, `ninocut_core::Vec4`,
`ValueKind::Vec4`/`AnimValue::Vec4`, additive scene/project/checkpoint schema
branches) mapping `plugin_effect.<index>.<param>` to JSON arrays of four
finite numbers with componentwise linear interpolation. Complex params
(curve/gradient/lut/matrix/path) and enum option-name keyframes remain static.

## Host/render

Engine already samples node animation before display-list mapping; each frame's
`LayerPluginEffect.params` therefore carries the animated JSON object.
`CliPluginHost` must compile params from the incoming `LayerPluginEffect.params`
on each apply (not freeze the initial params at load), caching the last
compiled JSON per (plugin,node,effect index) only as an optimization; dry-run
validates initial params and node effect declarations; animated invalid values
fail render with typed plugin error including node id. State cache per
(plugin,node,effect index) stays preserved across sequential frames.
`dirty_rect_for_nodes` already expands by padding/effect bounds; animation
sampling occurs in existing per-frame paths (render_dirty callers provide
sampled scene/dirty as before). HTML export uses sampled node clone so animated
params apply to tiles/metadata (existing animation metadata comments include
channels).

## CLI/tests

CLI animation channel/keyframe commands work with `generic.vec2:...` /
`generic.vec3:...` and `generic.scalar:plugin_effect.0.intensity`,
`generic.color:plugin_effect.0.tint`, `generic.bool:...`, etc. Tests:
PropertyPath Vec2/Vec3 roundtrip/kinds/CLI parse; engine apply_animation_sample
sets plugin params; CLI/SDK-built plugin with float/color/vec2/bool params
rendered across frames with keyframes shows changing pixels and static params
for complex/static; invalid animated value typed error; HTML export includes
animated meta; schema tests updated. Docs/skills updated in integration phase.
