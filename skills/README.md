# NinoCut Skills

Bundled agent skills for driving NinoCut through its headless CLI. They describe
the current implementation honestly, including warnings and limits.

| Skill | Use |
| --- | --- |
| `editor-cli` | Agent-first JSON authoring under strict sessions: nodes, masks, gradients, paths, effects, assets, animation, timeline, validation, HTML export |
| `video-creation` | Project → scene → MP4, verification loop |
| `rendering` | Backends, ranges, quality, caching, output contract |
| `html-scenes` | HTML/CSS authoring bridge and supported subset |
| `motion-graphics` | Native 2D transforms and keyframe workflow |
| `3d-scenes` | glTF/GLB import and current composition limits |
| `visual-inspection` | Frame metadata, SSIM/PSNR/pHash, checkpoints |
| `plugin-usage` | Effect-only plugin marketplace, local registry, SDK workflow |

## Sessions

Start a session with an existing project folder (the CLI never creates the
folder) and remember the returned id:

```pwsh
ninocut session start --folder D:\Work\my-project --label my-project --json
ninocut session show --id <ID> --json
ninocut session list --json
ninocut session update --id <ID> --label new-label --json
ninocut session stop --id <ID> --json
```

Only one live session and one project are allowed per folder. State, snapshots,
and watcher files live under `<folder>/.ninocut/`; a new session in the same
folder resumes the last saved state. Every project, render, capture, inspect,
checkpoint, codec, and AI output command requires the active `--session-id`
(`--id` on session subcommands). There is no implicit/current session: keep the
id from `session start`, and use `session list` if you need to inspect live
sessions. Global commands (`version`, `capabilities`, `status`, `session
start/list`, `install`, `uninstall`, `update`, `start`, `stop`, `logs`,
`resources`, plugin registry, and global AI model/config commands) work without
a session. A small per-session watcher autosaves about every 3 seconds and on
stop; `session show`/list report `status: "watcher_dead"` if it was killed.

The installer copies these into `<install>/skills/`; each GitHub release also
attaches the same `skills/` tree as `NinoCut-<version>-skills.zip`. With any
NinoCut binary, `ninocut --get-skills --dir <PATH>` extracts all skills (and
this README) directly into `<PATH>` without requiring a session.
Repository-level agent rules live in `AGENTS.md`; roadmap scope is in
`ROADMAP.md`.
