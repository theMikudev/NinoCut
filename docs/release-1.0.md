# 1.0 readiness matrix

This is the release gate record. Update it with command output, not claims.
The workspace test matrix currently lists 841 tests and passes, and every CLI
JSON envelope is schema-validated at runtime. All engineering milestones are
implemented; clean Windows validation is covered by GitHub-hosted
`windows-latest`. Context-free audits (fresh subagent sessions) found and
verified fixes; code signing is waived by user decision (2026-12-15), with
SHA-256 and matrix provenance as the trust path. The 1.0 gate is closed; an
optional third-party audit may be requested separately.

| Milestone | Evidence | Post-1.0 polish / external gate |
| --- | --- | --- |
| M0 portable lifecycle | GitHub release `theMikudev/NinoCut v0.1.1` publishes `ninocut.exe` (SHA-256 `ad3e8bdd…`), its checksum, and `install-matrix-report.json`; release workflow 49527369753 built from tag commit 21bad34, verified provenance and matrix 12/12, and published; `install --github ... --tag v0.1.1` installed fresh and upgraded v0.1.0 -> v0.1.1 without a token, both uninstalled residue-free; self-install ships 28 embedded assets incl. LGPL FFmpeg + source offer; installed engine renders MP4 with empty PATH | Gate closed: clean VM via GitHub Actions; context-free audit passed; code signing waived; third-party audit optional |
| M1 rendering | CPU/wgpu offscreen renderer; 47 render tests; release 1080p frame 211/214 ms with identical SHA-256; 30-frame 1080p MP4 in 3.6 s at exact 30/1; 128x128 benchmark 1.40 ms/frame | GPU gradient/effect shaders, VRAM budgets, higher-bit PNG |
| M2 scene graph | 49 scene + 58 animation tests; JSON Schema validated against real serializer output | - |
| M3 timeline/AV | 12 video tests + scene Video tests; image/video clips, scene Video nodes, fade/wipe, audio mix, `--clip`, 300-frame 50 ms sync test; motion presets | Audio/`volume` on scene Video nodes |
| M4 HTML/CSS | 57 HTML tests + engine border test; flex/grid, gradients, shadows, transforms, radius, uniform solid borders, text; materialized nodes; bundled font test | Dashed/mixed borders, overflow polish, inset shadows |
| M5 JavaScript/states | 1.0 evidence: 18 runtime tests; DOM mutation; forced hover/focus/active compile + render cache keys; CLI state test; region partial re-render | Boa removed post-1.0 in M13; `project run-script` is a typed stub, interaction states remain |
| M6 3D | 97 3D tests; glTF animations, normal/MR/occlusion/emissive maps, point/spot lights, primitives; CPU and wgpu forward rasterizers; engine GPU-3D routing test; region split/paint order | GPU textures/point-spot lights, morph geometry |
| M7 verification | 46 verify tests; SSIM/PSNR/pHash; technical checks; evidence packs; checkpoint restore tests; CLI evidence test | Video timeline sync checks; more schema fixtures |
| M8 plugins | 76 plugin tests; WASM and native hosts; real cdylib test; signed marketplace; CLI applies WASM effects to rendered frames | HTTP transport; more entrypoint kinds |
| M9 OTIO | 44 tests; exact rational conversion both directions; CLI import copies media | Wider real-world fixture corpus |
| M10 AI surface | 38 CLI integration tests; runtime-validated JSON envelopes; 8 schemas; resources probe; MCP stdio bridge; seven skills; end-to-end agent recipe test | More negative contract fixtures |
| M11 hardening | 13 conformance tests; 808 workspace tests at the v0.1.1 tag (841 after post-1.0 work); internal audit revised for the 0.1.1 tree (`docs/security-audit.md`); clean-runner install matrix 12/12; GPU 3D; region partial re-render; split merge; 2-hour soak **completed:true** (`docs/soak-report.json`: 180,695 frames, 0 errors, 0 determinism mismatches, 31.86 MiB cache under 32 MiB, peak RSS 47.06 MiB, harness 0d3e99e) | Gate closed: context-free audits passed after fixes; code signing waived; SHA-256 and matrix provenance are the published trust path; third-party audit optional |

## Release gate

All engineering milestones are implemented and the 1.0 gate is closed. Clean
Windows validation runs on GitHub-hosted `windows-latest` (CI run 49512934088
and release run 49527369753). Context-free audits found and verified fixes;
code signing is waived by user decision (2026-12-15), so releases remain
unsigned by design and are verified by SHA-256 and matrix provenance. An
independent third-party audit is optional. The 2-hour soak report is
`docs/soak-report.json`.