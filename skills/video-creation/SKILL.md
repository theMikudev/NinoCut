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

2. Author the scene with explicit CLI commands (no JSON hand-editing is
   required). Use `project info`/`project update` for project settings,
   `asset import` to copy media into `assets/`, `node create`/`node update`
   for all node kinds, `animation ...` for keyframes, and `timeline ...` for
   tracks/clips/transitions/markers:
   ```pwsh
   ninocut project update --width 640 --height 360 --fps 30 --background "#000000" --session-id <ID> --json
   ninocut node create --kind rect --id box --position 16,16,0 --size 32,32 --fill "#ff0000" --session-id <ID> --json
   ninocut project validate --session-id <ID> --json
   ```
   IDs are explicit and stable. For detailed command syntax and JSON shapes see
   `docs/editor-cli.md` and the bundled `editor-cli` skill.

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