# NinoCut Skills

Bundled agent skills for driving NinoCut through its headless, deterministic
JSON CLI. They describe the current implementation honestly, including
warnings and limits. Start with `editor-cli`: it is the compact authoritative
manual for authoring, animating, rendering, inspecting, and debugging.

| Skill | Use |
| --- | --- |
| `editor-cli` | Authoritative manual: sessions/discovery, nodes, anchor/pivot, text/fonts, paths, animation paths/easing/modifiers, render/audio controls, validation, contact sheets, errors/recipes, performance/cache/limiter |
| `video-creation` | End-to-end edit workflow: project → assets → nodes → animation → audio → validate → inspect → strict render → verify |
| `rendering` | PNG/MP4 rendering, backends, quality/bitrate/encoding presets, strict warnings, audio normalization, split workers, fonts, performance table, frame cache, limiter |
| `html-scenes` | HTML/CSS authoring subset, forced interaction states, materialize, and inert HTML frame export with parity metadata |
| `motion-graphics` | Native 2D motion graphics: anchors, keyframes, easing aliases, channel modifiers, stagger/duplicate/shift helpers, linear-light warning |
| `3d-scenes` | glTF/GLB import, CLI Mesh3D nodes, first-animation playback, renderer fallback warnings, and composition limits |
| `visual-inspection` | Frame/timeline metadata, sampled values (`--values`), reference SSIM/PSNR/pHash, storyboard contact sheets (`--sheet`), evidence packs, audio/timeline stats, checkpoints |
| `plugin-usage` | Effect-only WASM plugin marketplace, local registry, SDK/DSL workflow, and publishing rules |

## Sessions and discovery

Start a session in an **existing** project folder (the CLI never creates the
folder) and keep the returned id:

```pwsh
ninocut --get-skills --dir <PATH> --json          # extract these skills without a session
ninocut capabilities --json [COMMAND]             # authoritative command/flags/metadata discovery
ninocut status --json                             # includes fonts source/counts/NINOCUT_FONTS
ninocut session start --folder D:\Work\my-project --label my-project --json
ninocut session show --id <ID> --json
ninocut session list --json
ninocut session update --id <ID> --label new-label --json
ninocut session stop --id <ID> --json
```

- Only one live session and one project are allowed per canonical folder.
  State, snapshots, and watcher files live under `<folder>/.ninocut/`; a new
  session in the same folder resumes the last saved state.
- Global commands that need **no** session: `version`, `status`,
  `capabilities`, `session start|list|show|update|stop`, `install`,
  `uninstall`, `update`, daemon commands (`start`, `stop`, `logs`),
  `resources`, `--get-skills`, plugin registry/marketplace commands, and AI
  model/config commands.
- Session-required commands (pass `--session-id <ID>`, or `--id` on session
  subcommands): `project.*`, `node.*`, `asset.*`, `animation.*`,
  `timeline.*`, `render.*`, `capture`, `inspect`, `checkpoint.*`, `codec.*`,
  `audio synth`, `audio analyze`, and AI output commands (`ai tts`,
  `ai stt`). There is no implicit/current session.
- Inputs and outputs (project files, asset sources, markup/commands/metadata
  files, render outputs) must stay inside the session folder.
- `capabilities --json [COMMAND]` includes each command's canonical path,
  summary, `implemented`, `requires_session`, `mutating`, and flags/argument
  metadata (long/short names, value name, takes-value/required/positional/
  global, defaults, possible values, help). Use it instead of probing.
- `status --json` reports a `fonts` block with `source`, `face_count`,
  `family_count`, and `ninocut_fonts`. `NINOCUT_FONTS=<dir>` overrides font
  discovery (invalid explicit paths fail typed); see `editor-cli` and
  `rendering` for details.
- A small per-session watcher autosaves about every 3 seconds and on stop;
  `session show/list` report `status: "watcher_dead"` if it was killed. Stop
  with `session stop --id <ID>` to flush the final save and end the watcher.

The installer copies these into `<install>/skills/`; each GitHub release also
attaches the same `skills/` tree as `NinoCut-<version>-skills.zip`. With any
NinoCut binary, `ninocut --get-skills --dir <PATH>` extracts all eight skills
and this README directly into `<PATH>` without requiring a session.
Repository-level agent rules live in `AGENTS.md`; roadmap scope is in
`ROADMAP.md`.
