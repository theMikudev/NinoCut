---
name: ninocut-video-creation
description: Create, render, inspect, and iterate a video project with NinoCut's headless CLI.
---

# NinoCut Video Creation

Use this skill to turn a scene or project into a video and verify it without a GUI.

## Workflow

1. Create/open a project:
   ```pwsh
   ninocut project create "My Video" --path D:\Projects --json
   ninocut project open D:\Projects\My-Video\project.json --json
   ```
   Commands without `--project` use the open session.

2. Author the `scene` inside `project.json`. A minimal scene:
   ```json
   {
     "schema": "ninocut.scene/v1",
     "width": 640.0,
     "height": 360.0,
     "background": { "r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0 },
     "nodes": {},
     "roots": [],
     "animations": {}
   }
   ```
   Add nodes with stable IDs and list roots. A red rect:
   ```json
   {
     "id": "box",
     "transform": {
       "position": { "x": 16.0, "y": 16.0, "z": 0.0 },
       "rotation": { "x": 0.0, "y": 0.0, "z": 0.0 },
       "scale": { "x": 1.0, "y": 1.0, "z": 1.0 },
       "anchor": { "x": 0.0, "y": 0.0 }
     },
     "visible": true,
     "opacity": 1.0,
     "blend_mode": "normal",
     "material": { "fill": { "r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0 } },
     "effects": [],
     "kind": "rect",
     "size": { "x": 32.0, "y": 32.0 },
     "corner_radii": { "top_left": 0.0, "top_right": 0.0, "bottom_right": 0.0, "bottom_left": 0.0 }
   }
   ```

3. Render:
   ```pwsh
   ninocut render start --output out.mp4 --frames 0:150 --fps 30 --quality final --json
   # optional soundtrack:
   ninocut render start --output out.mp4 --frames 0:150 --audio soundtrack.wav --json
  # export one timeline clip (absolute placement preserved internally):
  ninocut render start --output clip.mp4 --clip intro --json
   ```
   `START:END` is end-exclusive. Use `--backend cpu` for a deterministic
   reference; `auto` uses wgpu when available. A `.png` output renders one frame.

4. Verify:
   ```pwsh
   ninocut capture --range 0:3 --output .\captures --backend cpu --json
   ninocut inspect --frame 0 --reference reference.png --backend cpu --json
   ```

5. Checkpoint before changes:
   ```pwsh
   ninocut checkpoint create --label before-grade --json
   ninocut checkpoint list --json
   ```

## Rules

- Always read the render `warnings` array. Missing assets, text errors, and
  unsupported nodes are not silent.
- Do not claim completion while warnings remain relevant.
- Use `--json` and exit codes; never parse human output in automation.