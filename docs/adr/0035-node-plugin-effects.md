# ADR 0035: Node/layer plugin effects (per-node WASM effects)

- Status: accepted (2026-12-18)
- Source: remaining MainFX/AE compatibility gap: plugins applied only as global
  post-render frame effects, not per scene node/layer.

## Scene model

Add additive `PluginEffect`:
`{ "plugin": "<NodeId-valid plugin id>", "params": <JSON object, default {}>,
"enabled": true, "padding": 0.0 }` where `padding` is finite 0..=1024 target
pixels used to expand the node's effect region for kernels that grow beyond
content bounds (e.g. glow/shadow); default 0. `Node` gains
`#[serde(default, skip_serializing_if = "Vec::is_empty")] pub plugin_effects:
Vec<PluginEffect>`. Validation: plugin id valid NodeId grammar; params must be
a JSON object (null normalized to empty object); padding finite non-negative
<=1024. Scene schema adds optional plugin_effects arrays (additive; old scenes
unchanged). `node show`/`node list`/`node query --has-effects` include plugin
effects in the node object; `has_effects` true if either effects or
plugin_effects non-empty.

## CLI

New capability group (global/session rules like node effect):
- `node plugin-effect add NODE --plugin ID [--params JSON] [--enabled BOOL]
  [--padding PX]` -> path `node.plugin-effect.add`
- `node plugin-effect update NODE --index N [--plugin ID] [--params JSON]
  [--enabled BOOL] [--padding PX]` -> `node.plugin-effect.update`
- `node plugin-effect remove NODE --index N` -> `node.plugin-effect.remove`
- `node plugin-effect list NODE` -> `node.plugin-effect.list`
Payloads {project,session,node,index,plugin_effect,plugin_effects,count}; atomic
save; typed errors; human output. `node effect` built-in HTML parse effects
stay unchanged.

## Render integration

- `ninocut-render`: add `LayerPluginEffect { plugin: String, params:
  serde_json::Value, padding: f32 }`, `PluginEffectContext { node: NodeId,
  effect_index: usize, frame_index: u64 }`, trait `PluginEffectHost {
  fn apply(&self, effect: &LayerPluginEffect, context: &PluginEffectContext,
  frame: &Frame) -> RenderResult<Frame>; }`. Add `Layer.plugin_effects:
  Vec<LayerPluginEffect>` (default empty via constructors/builders; all Layer
  literals updated). Add renderer entry points
  `render_outcome_with_plugins`, `render_region_outcome_with_plugins`,
  `render_with_plugins`, `render_region_with_plugins` taking
  `Option<&dyn PluginEffectHost>`; existing entry points call with None. If a
  display list has plugin effects and host is None, return typed
  `RenderError::Invalid` (never silently skip).
- CPU renderer: after native layer effects, apply enabled plugin effects in
  declaration order to the layer's offscreen scratch region expanded by
  `padding` (bounded by target; same content+reach region semantics as native
  effects). Convert scratch linear premult f32 -> RGBA8 sRGB premult Frame,
  call host.apply, require output frame dimensions equal input scratch region
  dimensions (typed error otherwise), convert output sRGB premult RGBA8 ->
  linear premult f32 and write back into scratch region (clipped to target).
  Deterministic; nested groups work. Add padding reach to dirty/effect bounds
  helpers in CPU and GPU mirror; CPU region render stays byte-identical to full
  CPU render for plugin effects (host deterministic).
- GPU renderer: plugin effects are CPU WASM; when any layer has plugin effects,
  GPU render returns RenderError::Gpu("plugin effects require CPU") so existing
  Renderer fallback renders CPU with the host and records `gpu_cpu_fallback`
  warning (no fake GPU execution). Native-only scenes keep full GPU path and
  parity. (Future optimization can upload plugin results.)
- Engine `SceneRenderer`: add host-aware render/render_dirty entry points (or
  option) that thread `Option<&dyn PluginEffectHost>` into `Renderer` and map
  enabled node `plugin_effects` into `Layer.plugin_effects` with node id and
  declaration index; existing methods pass None and error if the scene has
  enabled plugin effects. `dirty_rect_for_nodes` includes plugin padding reach
  in bounds. Cache keys include plugin effects (scene hash already serializes
  node). HTML export marks plugin effects as raster fallback feature
  `effect.plugin`; CLI `project export-html` uses host-aware rendering if
  feasible or returns typed unsupported when a plugin host is missing (no silent
  skip).
- CLI plugin host: `CliPluginHost` in ninocut-cli loads enabled v3 image
  plugins from registry/plugin_root via WasmHost, caches `WasmEffect` per
  (plugin id,node,effect index) for stateful sequential frames, rejects audio/
  v2? v2 image plugins allowed; audio media rejected invalid_argument; compiles
  typed params from the PluginEffect params JSON object (preset none) and
  calls run/run_v2 with frame context (no extra inputs/prev-next for node
  effects v1; params must decode under manifest); errors typed with node id.
  CLI render/capture use host-aware engine rendering whenever needed (validate
  plugins/params in dry-run; split workers load host in each worker). Plugin
  state persists per host across sequential frames; deterministic reset per
  render invocation.
- Keyframe animation of plugin effect params is not part of v1 (static params);
  generic scene animation does not rewrite plugin params. Documented.

## Tests

Scene serialization/validation/schema; CLI node.plugin-effect CRUD/capabilities/
errors; render CPU node plugin affects only that node (background unchanged),
padding expansion, group/nested layers, disabled skipped, wrong media/params/
missing plugin errors; CPU region render byte-identical; GPU path falls back to
CPU with warning and correct output; split/custom output dims? node plugin must
return region-sized frame (error otherwise); stateful plugin sequential frames;
capture/inspect as feasible; HTML export raster fallback or typed unsupported.
Docs/skills/schemas updated in docs phase.
