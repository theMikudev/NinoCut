# ADR 0037: GPU renderer plugin-effect path (readback/upload around WASM host call)

- Status: accepted (2026-12-18)
- Source: remaining rendering gap: node/layer plugin effects forced full GPU->CPU
  fallback; WASM execution remains CPU-sandboxed but GPU rendering should stay on
  the GPU path.

## Behavior

When a 2D GPU layer has enabled `plugin_effects`, the GPU renderer applies them
after native layer effects in declaration order, analogous to CPU:
1. Read back only the current layer scratch texture region to a tight RGBA8
   frame (respecting target clip/regions and existing padding/scratch bounds).
2. Convert linear premultiplied f32 readback -> sRGB premultiplied RGBA8 Frame
   using the same conversion as the CPU plugin path (shared helper in
   `ninocut-render` to guarantee identical bytes), call
   `PluginEffectHost::apply` with `PluginEffectContext { node, effect_index,
   frame_index }`.
3. Require output frame dimensions equal input scratch dimensions (typed
   `RenderError::Invalid` otherwise), convert sRGB premult RGBA8 -> linear
   premult f32, upload into a new/reused GPU texture with the same region, and
   continue subsequent native/plugin effects/compositing on GPU.
4. Preserve GPU region rendering path: only scratch-region pixels read back and
   uploaded; output frame and region crop semantics match full GPU render.
5. If layer has no plugin effects, existing pure-GPU fast path unchanged. Host is
   still required (None -> RenderError::Invalid, never silently skip). Audio/
   wrong-media errors propagate as render errors.
6. `Renderer::render_outcome_with_plugins` should keep `backend: Gpu` and no
   `gpu_cpu_fallback` warning when a GPU adapter is available; CPU fallback only
   for genuine GPU errors. Update any code/comments that said plugin effects
   require CPU. 3D GPU unaffected.

## Implementation notes

`GpuRenderer` needs optional host reference threaded into render/region
functions and `apply_effects`/layer rendering (similar to CPU). Use existing
rgba16f texture readback/upload helpers; avoid full-target readback; manage
texture region tracking/arena allocation safely. Ensure deterministic bytes
(no async races; pollster wait as existing readback path). Tests under
Windows WARP and Linux lavapipe: plugin effects on layer/group produce
`backend: Gpu`, no fallback warning, pixels match CPU path (within existing GPU
tolerance or exact), region render matches full GPU crop, padding/disabled/
multiple plugin effects/native+plugin chains work, missing host/error cases.
