# ADR 0008: Headless wgpu forward renderer for 3D

- Status: accepted
- Date: 2026-12-15

## Context

The deterministic CPU 3D rasterizer is the reference path, but 3D scenes need
GPU acceleration for preview and export on machines with a usable adapter.

## Decision

Add an optional headless wgpu forward renderer that shares Scene3D,
ViewCamera, RenderOptions, and animation playback with the CPU path. It renders
to offscreen color/depth textures and reads back into a ninocut_render::Frame.

Hierarchy transforms and skinning matrices are evaluated deterministically on
the CPU and baked into world-space vertices; the GPU performs rasterization,
depth, and shading. The initial shader supports base-color factors, vertex
normals, ambient, and directional lights. Textures and point/spot lights stay on
the CPU path and emit report warnings.

The engine lazily initializes one GPU 3D renderer for the GPU backend and falls
back to the CPU rasterizer with gpu_3d_unavailable or gpu_3d_fallback on typed
errors.

## Consequences

- CPU remains the golden reference; GPU output is byte-identical for repeated
  renders on the same adapter/driver, not across vendors.
- Semi-transparent GPU pixels can differ from CPU by a few code values after
  8-bit quantization.
- GPU textures, normal maps, point/spot lights, and morph geometry need a later
  shader extension.