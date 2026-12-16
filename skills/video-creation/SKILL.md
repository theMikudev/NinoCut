---
name: ninocut-video-creation
description: Create, render, inspect, and iterate a video project with NinoCut's headless CLI.
---

# NinoCut Video Creation

Use this skill to turn a scene or project into a video and verify it without a GUI.

## Workflow

1. Start a session in an existing project folder and create/open a project:
   ```pwsh
   ninocut session start --folder D:\Projects\My-Video --json
   ninocut project create "My Video" --session-id <ID> --json
   ninocut project open D:\Projects\My-Video\project.json --session-id <ID> --json
   ```
   Keep the returned `id`. Every project/media/output command needs
   `--session-id <ID>`; commands without `--project` use that session's open
   project. Only one session and one project are allowed per folder.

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

3. Render (add `--session-id <ID>` to all commands):
   ```pwsh
   ninocut render start --session-id <ID> --output out.mp4 --frames 0:150 --fps 30 --quality final --json
   # optional soundtrack:
   ninocut render start --session-id <ID> --output out.mp4 --frames 0:150 --audio soundtrack.wav --json
   # export one timeline clip (absolute placement preserved internally):
   ninocut render start --session-id <ID> --output clip.mp4 --clip intro --json
   ```
   `START:END` is end-exclusive. Use `--backend cpu` for a deterministic
   reference; `auto` uses wgpu when available. A `.png` output renders one frame.

4. Verify:
   ```pwsh
   ninocut capture --session-id <ID> --range 0:3 --output .\captures --backend cpu --json
   ninocut inspect --session-id <ID> --frame 0 --reference reference.png --backend cpu --json
   ```

5. Checkpoint before changes:
   ```pwsh
   ninocut checkpoint create --session-id <ID> --label before-grade --json
   ninocut checkpoint list --session-id <ID> --json
   ```
6. Stop when done (final save is written first; project files remain):
   ```pwsh
   ninocut session stop --id <ID> --json
   ```

## Rules

- Always read the render `warnings` array. Missing assets, text errors, and
  unsupported nodes are not silent.
- Do not claim completion while warnings remain relevant.
- Use `--json` and exit codes; never parse human output in automation.