# ADR 0006: CPU 3D rasterizer for imported glTF

- Status: accepted
- Date: 2026-12-15

## Context

3D content must composite deterministically and work on machines without a
reliable GPU path, while the import model stays renderer-independent.

## Decision

Import glTF/GLB into an owned `Scene3D` and rasterize it with a deterministic
CPU renderer that shares `ninocut_render::Frame` with the 2D compositor. Depth
uses a z-buffer with strict tie-breaking. Mesh nodes become image layers in the
engine display list. GPU 3D remains a later acceleration path.

## Consequences

- PNG textures only in the first implementation; unsupported formats return
  typed errors.
- Only ambient + directional lights are evaluated; point/spot support is
  additive later.
- CPU rasterization cost scales with pixels; frame caching and preview quality
  modes mitigate it.
