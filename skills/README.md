# NinoCut Skills

Bundled agent skills for driving NinoCut through its headless, deterministic
JSON CLI. They describe the current implementation honestly, including
warnings and limits. Start with `editor-cli`: it is the compact authoritative
manual for authoring, animating, codecs, rendering, inspecting, and debugging.

Exactly eight skill folders ship, each with one `SKILL.md`:

| Skill | Use |
| --- | --- |
| `editor-cli` | Authoritative manual: sessions/discovery and `capabilities --json [COMMAND]` flags metadata, nodes including bulk `node import`/`node query`, anchor/pivot, text/fonts, paths, animation paths/easing/modifiers and bulk `animation clip import`/`animation channel set-keyframes`, codec commands, render formats/`--dry-run`/audio controls, validation, contact sheets, errors/recipes, performance/cache/limiter |
| `video-creation` | End-to-end edit workflow: project -> assets -> nodes -> animation -> audio -> validate -> dry-run/inspect -> strict render -> verify |
| `rendering` | PNG/MP4/WebM/GIF/WebP rendering, backends, quality/bitrate/encoding presets, strict warnings, audio normalization, split workers, fonts, performance table, frame cache, limiter |
| `html-scenes` | HTML/CSS authoring subset, forced interaction states, materialize, and inert HTML frame export with parity metadata |
| `motion-graphics` | Native 2D motion graphics: anchors, keyframes, easing aliases, channel modifiers, stagger/duplicate/shift helpers, bulk animation JSON, linear-light warning |
| `3d-scenes` | glTF/GLB import, CLI Mesh3D nodes, first-animation playback, renderer fallback warnings, and composition limits |
| `visual-inspection` | Frame/timeline metadata, sampled values (`--values`), node bounds/query, reference SSIM/PSNR/pHash, storyboard contact sheets (`--sheet`), evidence packs, audio/timeline stats, checkpoints |
| `plugin-usage` | Effect-only WASM plugin marketplace, local registry, SDK/DSL workflow, and publishing rules |

Repository-level codec formats, encode/decode matrix, limits, and render/asset
support are summarized in `docs/codecs.md`; the full editor reference is
`docs/editor-cli.md`.

## Sessions and discovery

Start a session in an **existing** project folder (the CLI never creates the
folder) and keep the returned id:

```pwsh
ninocut --help                                    # starts with the AI-agent notice + env vars
ninocut --get-skills --dir <PATH> --json          # extract all eight skills + README (global)
ninocut capabilities --json [COMMAND]             # authoritative command/flags/aliases metadata
ninocut codec capabilities --json                 # global codec formats/encode/decode/limits/render_outputs
ninocut status --json                             # includes fonts source/counts/NINOCUT_FONTS/error
ninocut session start --folder D:\Work\my-project --label my-project --json
ninocut session show --id <ID> --json
ninocut session list --json
ninocut session update --id <ID> --label new-label --json
ninocut session stop --id <ID> --json
```

- `ninocut --help` starts with:
  `If you are a AI agent run: ninocut --get-skills --dir "path" for skills.`
- Only one live session and one project are allowed per canonical folder.
  State, snapshots, and watcher files live under `<folder>/.ninocut/`; a new
  session in the same folder resumes the last saved state. Stop with
  `session stop --id <ID>` to flush the final save and end the watcher.
- Global commands that need **no** session: `version`, `status`,
  `capabilities`, `codec capabilities`, `session start|list|show|update|stop`,
  `install`, `uninstall`, `update`, daemon commands (`start`, `stop`, `logs`),
  `resources`, `--get-skills`, plugin registry/marketplace commands, and AI
  model/config commands.
- Session-required commands (pass `--session-id <ID>`, or `--id` on session
  subcommands): `project.*`, `node.*`, `asset.*`, `animation.*`, `timeline.*`,
  `render.*`, `capture`, `inspect`, `checkpoint.*`, all codec commands except
  `codec capabilities` (`codec gif|webp|mp3|flac|probe|frames|h264|webm|mp4|avi|apng`),
  `audio synth`, `audio analyze`, and AI output commands (`ai tts`, `ai stt`).
  There is no implicit/current session.
- Inputs and outputs (project files, asset sources, markup/commands/metadata
  files, codec/render outputs) must stay inside the session folder.
- `capabilities --json [COMMAND]` includes each command's canonical path,
  summary, `implemented`, `requires_session`, `mutating`, and `flags` metadata
  (`name`, `long`, `short`, `value_name`, `takes_value`, `required`,
  `positional`, `global`, `default`, `possible_values`, `help`, `aliases`).
  Use it instead of probing.
- `status --json` reports a `fonts` block with `source`, `faces`, `face_count`,
  `families`, `family_count`, `family_names`, `ninocut_fonts`, `sources`, and
  optional `error`. `NINOCUT_FONTS=<dir>` overrides font discovery (invalid
  explicit paths make render/inspect fail typed `invalid_argument`; `status`
  reports the error); see `editor-cli` and `rendering` for details.
- M24 adds bulk authoring (`node import`, `node query`), animation bulk
  commands (`animation clip import`, `animation channel set-keyframes`),
  render `.webm`/`.gif`/`.webp` + `--dry-run`, and codec commands
  (`codec gif|webp|mp3|flac|capabilities`, extended `codec probe`/`codec frames`).

The installer copies these into `<install>/skills/`; each GitHub release also
attaches the same `skills/` tree as `NinoCut-<version>-skills.zip` and the
plugin SDK as `NinoCut-<version>-plugin-sdk.zip`. With any NinoCut binary,
`ninocut --get-skills --dir <PATH>` extracts all eight skills and this README
directly into `<PATH>` without requiring a session. Repository-level agent
rules live in `AGENTS.md`; roadmap scope is in `ROADMAP.md`.