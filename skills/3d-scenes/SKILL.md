---
name: ninocut-3d-scenes
description: Import glTF/GLB assets into NinoCut and understand the current 3D composition limits.
---

# NinoCut 3D Scenes

NinoCut imports glTF 2.0 and GLB with meshes, PBR materials, textures, skins,
animations, cameras, and `KHR_lights_punctual` lights. The importer and CPU
rasterizer are implemented and tested; Mesh3D nodes composite as native layers
and play their first animation on the shared render timeline.

## Import

The `ninocut-3d` API exposes `Scene3D`, nodes, meshes, materials, images,
cameras, lights, skins, and animations. Use it from Rust or a tool adapter:

```rust
let scene = ninocut_3d::import("model.glb")?;
```

External buffers/images are constrained to the asset directory; path traversal
and remote schemes are rejected. Missing external images are reported as
diagnostics; missing buffers fail the import.

## Scene nodes today

A scene node can carry `kind: "mesh3d"` with an `asset` id and an optional
`size` (the viewport). Imported models render through the deterministic CPU
rasterizer and composite as a native image layer; a glTF camera is used when
present. If the asset is missing, the renderer emits a warning instead of
silently dropping the node. When the model has animations, the first animation
plays on the shared render timeline with looping enabled.

## Safe workflow

1. Validate the asset with the importer and inspect mesh/node/material/animation
   counts and bounds.
2. Keep model creation external; NinoCut is not a modeling suite.
3. Use a camera named in the glTF and record its transform in the scene.
4. Render frames at the animation start and midpoint and compare them; identical
   frames mean sampling or asset wiring is wrong.
5. Composite 2D/HTML over the rendered Mesh3D layer, then inspect the result.

## Limits

Morph-target geometry, vertex colors, and JPEG/WebP/KTX2 textures are not
interpreted. Animation blending across multiple clips, GPU 3D, and per-pixel
depth between 3D and 2D layers are not implemented; Mesh3D is an image layer.
Only ambient/key and glTF punctual lights in the shared light budget are used.