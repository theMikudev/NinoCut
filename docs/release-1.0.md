# 1.0 readiness matrix

This is the release gate record. Update it with command output, not claims.
The workspace test matrix currently lists 808 tests and passes, and every CLI
JSON envelope is schema-validated at runtime. All engineering milestones are
implemented; the remaining gate is external validation (clean Windows VM,
independent security audit, code-signing certificate).

| Milestone | Evidence | Post-1.0 polish / external gate |
| --- | --- | --- |
| M0 portable lifecycle | Public GitHub release `theMikudev/NinoCut v0.1.0` publishes `ninocut.exe` + SHA-256; `install --github theMikudev/NinoCut --tag v0.1.0` downloaded, verified, installed, and uninstalled without a token; release binary (120 MB) self-installs 28 embedded assets incl. LGPL FFmpeg; installed engine renders MP4 with empty PATH; local matrix 12/12 | External: OS-level clean-VM matrix |
| M1 rendering | CPU/wgpu offscreen renderer; 47 render tests; release 1080p frame 211/214 ms with identical SHA-256; 30-frame 1080p MP4 in 3.6 s at exact 30/1; 128x128 benchmark 1.40 ms/frame | GPU gradient/effect shaders, VRAM budgets, higher-bit PNG |
| M2 scene graph | 49 scene + 58 animation tests; JSON Schema validated against real serializer output | - |
| M3 timeline/AV | 12 video tests + scene Video tests; image/video clips, scene Video nodes, fade/wipe, audio mix, `--clip`, 300-frame 50 ms sync test; motion presets | Audio/`volume` on scene Video nodes |
| M4 HTML/CSS | 57 HTML tests + engine border test; flex/grid, gradients, shadows, transforms, radius, uniform solid borders, text; materialized nodes; bundled font test | Dashed/mixed borders, overflow polish, inset shadows |
| M5 JavaScript/states | 18 runtime tests; DOM mutation; forced hover/focus/active compile + render cache keys; CLI state test; region partial re-render | Real pointer/focus system is out of scope |
| M6 3D | 97 3D tests; glTF animations, normal/MR/occlusion/emissive maps, point/spot lights, primitives; CPU and wgpu forward rasterizers; engine GPU-3D routing test; region split/paint order | GPU textures/point-spot lights, morph geometry |
| M7 verification | 46 verify tests; SSIM/PSNR/pHash; technical checks; evidence packs; checkpoint restore tests; CLI evidence test | Video timeline sync checks; more schema fixtures |
| M8 plugins | 76 plugin tests; WASM and native hosts; real cdylib test; signed marketplace; CLI applies WASM effects to rendered frames | HTTP transport; more entrypoint kinds |
| M9 OTIO | 44 tests; exact rational conversion both directions; CLI import copies media | Wider real-world fixture corpus |
| M10 AI surface | 38 CLI integration tests; runtime-validated JSON envelopes; 8 schemas; resources probe; MCP stdio bridge; seven skills; end-to-end agent recipe test | More negative contract fixtures |
| M11 hardening | 13 conformance tests; internal audit (`docs/security-audit.md`); install matrix 12/12; GPU 3D; region partial re-render; split merge; 2-hour soak **completed:true** (`docs/soak-report.json`: 199,817 frames, 0 errors, 0 determinism mismatches, 33.4 MB cache under 32 MiB, max RSS 48.8 MB) | External: OS-level clean-VM matrix, independent security audit, and code-signing certificate (the published binary is unsigned) |

## Release gate

All engineering milestones are implemented. Do not label a build 1.0 until
the external cells are executed on release hardware. The local Windows Sandbox
is unavailable on this machine, so the OS-level clean-VM matrix must run on a
separate clean Windows VM. The multi-hour soak runs locally and its report is
kept in `docs/soak-report.json`; attach it plus the clean-VM matrix and
independent security audit to the release notes. The published executable is
unsigned until a code-signing certificate is supplied; the release workflow has
an optional signing step gated on repository secrets.