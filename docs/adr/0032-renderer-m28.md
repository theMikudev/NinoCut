# ADR 0032: M28 renderer GPU region path, Linux software-Vulkan CI, and 3D GPU visibility counters

- Status: accepted (M28 implementation)
- Date: 2026-12-18

## Context

The M28 renderer/GPU/3D completion work needed to close three remaining
verification and implementation gaps without changing the CPU reference
pixels or inventing non-GPU counters:

1. Linux CI skipped every GPU runtime test when no adapter was present, so
   GPU regressions could only be caught on Windows WARP.
2. The 2D GPU dirty-region path rendered the complete target and cropped the
   readback, making partial renders exact but no faster than a full frame.
3. The 3D GPU renderer left visibility counters zero even though wgpu exposes
   hardware occlusion queries and near/far clipping can be classified from the
   same view-projection used by the reference renderer.

## Decisions

### 1. Linux GPU runtime CI with Mesa lavapipe

The Linux check/test job in `.github/workflows/ci.yml` installs
`mesa-vulkan-drivers`, `libvulkan1`, and `vulkan-tools`, verifies the
Vulkan ICD/adapter with `vulkaninfo --summary`, and sets
`NINOCUT_REQUIRE_GPU=1`. GPU tests in `ninocut-render`, `ninocut-3d`, and
`ninocut-engine` remain skipped on machines without an adapter when the
variable is unset, but fail loudly when it is `1` and adapter/device creation
fails. Dedicated `gpu_required_adapter_smoke` tests cover the 2D and 3D GPU
renderers and print the chosen adapter with `--nocapture` in CI.

Both GPU renderers keep hardware adapters preferred and retry with
`force_fallback_adapter: true` when no hardware adapter is available, so Mesa
lavapipe on Linux and WARP on Windows are both usable without changing the
runtime's network or rendering behavior.

### 2. Region-sized 2D GPU rendering

`GpuRenderer::render_region` renders the requested pixel rectangle into
region-sized canvas, intermediate, final, and readback resources instead of
rendering the full target and cropping. Every shader pass chooses its fragment
work from the size of its output texture; shaders continue to evaluate shapes,
gradients, paths, masks, clips, blends, and groups in absolute target
coordinates using the region offset. Bounded effect scratch buffers keep the
same content-bounds-plus-kernel-reach regions as the full-target path so blur,
glow, shadow, and color-adjust results are identical to a full GPU render crop
within the requested rectangle. Layers/groups whose effect bounds are
classified as full-target (nested effect groups whose scratch cannot be bounded
from content alone) still allocate a full-target scratch buffer to preserve
box-blur tails and then composite only the requested region; that is the
remaining full-target intermediate case. The CPU reference region path is
unchanged and remains byte-identical to a full CPU crop.

### 3. 3D GPU visibility counters

The GPU forward renderer keeps one draw per triangle (drawing in the original
primitive/triangle order) and wraps each triangle draw in a hardware occlusion
query. Query sets contain at most `QUERY_SET_MAX_QUERIES` (8192) queries;
larger scenes are split into consecutive render passes that load/store the
same color and depth attachments, preserving order and blending. WebGPU only
guarantees that occlusion query results are zero/non-zero, and Windows WARP
returns 1 for any visible triangle (verified by the GPU test suite), so query
results cannot be summed into a pixel-accurate fragment count.
`RenderReport::triangles_rasterized` is the number of triangles with a
non-zero query result. `RenderReport::fragments_written` stays 0 on the GPU
path as an explicitly unavailable counter instead of reporting a false pixel
count.

`RenderReport::triangles_clipped` is computed deterministically on the CPU
during geometry preparation by running the same near/far polygon clipping
classification as the CPU reference on the view-projected triangle (triangles
that survive clipping increment it; fully clipped triangles do not). The GPU
still submits the original triangles and hardware performs the actual clip.
`RenderReport::triangles_culled` remains 0 on the GPU path because CPU culling
also depends on rasterization/depth/alpha visibility; leaving it at its
documented unavailable value avoids reporting a partial count as parity.

Shading, textures, lights, skinning, alpha modes, and depth behavior are not
changed by the counter instrumentation.

## Consequences

- Linux CI exercises real GPU runtime tests on lavapipe and fails if no Vulkan
  adapter is available; local runs without an adapter still skip.
- Dirty-region 2D GPU renders avoid full-frame canvas/final/readback work and
  match a full GPU render crop exactly; full-target effect scratch remains only
  for unbounded nested effect groups.
- GPU 3D reports real GPU occlusion-derived `triangles_rasterized` counts and
  deterministic `triangles_clipped` counts; `fragments_written` and culling
  counts remain explicitly unavailable (zero) rather than false values.
- Documentation outside this ADR (for example the GPU region/3D parity
  paragraphs in `docs/editor-cli.md`) needs a follow-up update in the final
  M28 integration commit; code comments and tests reflect the implemented
  behavior.
