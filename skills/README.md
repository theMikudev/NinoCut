# NinoCut Skills

Bundled agent skills for driving NinoCut through its headless CLI. They describe
the current implementation honestly, including warnings and limits.

| Skill | Use |
| --- | --- |
| `video-creation` | Project → scene → MP4, verification loop |
| `rendering` | Backends, ranges, quality, caching, output contract |
| `html-scenes` | HTML/CSS authoring bridge and supported subset |
| `motion-graphics` | Native 2D transforms and keyframe workflow |
| `3d-scenes` | glTF/GLB import and current composition limits |
| `visual-inspection` | Frame metadata, SSIM/PSNR/pHash, checkpoints |
| `plugin-usage` | Local plugin registry and capability model |

The installer copies these into `<install>/skills/`; each GitHub release also
attaches the same `skills/` tree as `NinoCut-<version>-skills.zip`.
Repository-level agent rules live in `AGENTS.md`; roadmap scope is in
`ROADMAP.md`.