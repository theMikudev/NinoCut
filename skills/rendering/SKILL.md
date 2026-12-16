---
name: ninocut-rendering
description: Render NinoCut scenes and projects to PNG/MP4 with the correct backend, frame range, quality, and caching behavior.
---

# NinoCut Rendering

Every render/capture/inspect command requires an active session id from
`ninocut session start --folder <existing-dir> --json`; outputs and media must
stay inside that folder. Add `--session-id <ID>` to each command:

```pwsh
ninocut render start --session-id <ID> scene.json --output frame.png --frame 0 --backend cpu --json
ninocut render start --session-id <ID> project.json --output out.mp4 --frames 0:300 --fps 30000/1001 --json
ninocut render start --session-id <ID> scene.json --output out.mp4 --frames 0:300 --audio soundtrack.wav --json
# split into two parallel worker processes and merge in frame order:
ninocut render start --session-id <ID> project.json --output out.mp4 --frames 0:300 --split 2 --json
# assign known adapters to workers (names or indices):
$env:NINOCUT_GPU_DEVICES="NVIDIA RTX 5060 Ti,NVIDIA RTX 4090"
ninocut render start --session-id <ID> project.json --output out.mp4 --frames 0:300 --split 2 --backend gpu --json
ninocut capture --session-id <ID> --project scene.json --range 0:10 --output .\frames --backend cpu --json
ninocut inspect --session-id <ID> --project scene.json --timeline 0:10 --backend cpu --json
```

- Frame ranges are `START:END`, end-exclusive.
- `.png` accepts exactly one frame; `.mp4` accepts a range.
- `--fps` accepts integers or rationals. Project FPS is used unless overridden.
- `auto` uses wgpu when available and falls back to CPU for unsupported display
  features. `cpu` is the deterministic reference.
- `preview` halves dimensions; `draft` quarters them.

Rendered today: groups, rects/rounded corners, ellipses, vector paths, images,
text, native linear/radial gradients, node masks, static HTML
backgrounds/text, transforms, opacity, blend modes, blur/shadow/glow/color
adjust, animation channels, PNG alpha, and deterministic 48 kHz stereo
timeline audio mixing.

Partial: GPU-native masks/gradients/paths/effects (the GPU backend reports
`gpu_cpu_fallback` and uses the CPU reference), CSS transform painting,
JavaScript, 3D scene compositing, video/audio timeline layers. Warnings name
the gap.

Frames are cached by scene hash, asset hash, frame index, FPS, size, and
backend. Cache memory is bounded; old frames are evicted.

Exit codes: `0` success, `2` usage, `20` not found, `30` invalid state,
`40` I/O, `50` internal. Parse one JSON envelope from stdout.