# Architecture decision records

Significant technology choices are recorded here before implementation. Each
record states context, decision, and consequences. Accepted records describe the
current design; superseding records must reference the one they replace.

| ADR | Decision |
| --- | --- |
| 0001 | CPU reference renderer plus headless wgpu renderer |
| 0002 | FFmpeg as a bundled sidecar (superseded by 0010) |
| 0003 | Boa as the embedded JavaScript engine |
| 0004 | WebAssembly as the default plugin sandbox |
| 0005 | Rational timeline and scene animation model |
| 0006 | CPU 3D rasterizer for imported glTF |
| 0007 | Minimal stdio MCP bridge (removed) |
| 0008 | Headless wgpu forward renderer for 3D |
| 0009 | HTML/CSS-only authoring bridge (post-1.0) |
| 0010 | Native Rust codec engine (post-1.0) |
| 0011 | Concurrent folder-scoped sessions (post-1.0; superseded by 0016) |
| 0012 | Bundled pure-Rust AI audio inference runtime (post-1.0) |
| 0013 | Normal-editor scene/timeline model extensions (post-1.0) |
| 0014 | HTML frame export with per-node raster fallback and parity reporting (post-1.0) |
| 0015 | AI-agent-first editor CLI, amended for M21 full editor CLI under strict sessions (post-1.0) |
| 0016 | Folder-owned session state, strict session IDs, per-session watcher (amends/supersedes 0011) |
| 0017 | GitHub-hosted effect-plugin marketplace, effect-only WASM plugins, and SDK |
| 0023 | Editor ergonomics, animatable model extensions, rendering/audio controls, diagnostics (M23) |
| 0024 | Expanded native codecs, precision AI command surface, and self-teaching skills (M24) |
| 0025 | Remaining open codecs (JPEG, Ogg Opus/Vorbis), precision inspection commands, zero-trial skills (M25) |
| 0026 | Native codec completion (AV1/VP8/HEVC/ProRes/Theora/Vorbis/HE-AAC/WebP/MP3/FLAC/JPEG/Ogg), GPU parity, dynamic mastering and music arranger (M26) |
| 0027 | User font import and portable Linux GLIBC baseline (M26 addendum) |
| 0028 | Official NinoCut-MainFX plugin suite, suite manifest schema, and additive official/suite index flags |
| 0029 | Rich effect plugin ABI v2, SDK v3, plugin SKILL.md delivery, and one-command official suite install |
| 0030 | Audio effect plugin ABI, SDK audio DSL, and audio CLI integration |
| 0031 | Codec/container profile completion and maintainable hardware codec framework |
| 0032 | M28 renderer GPU region path, Linux software-Vulkan CI, and 3D GPU visibility counters |
| 0033 | SDK v3 output dimensions/bounds and custom-sized plugin output |
| 0034 | Persistent plugin state for temporal/simulation effects |
| 0035 | Node/layer plugin effects (per-node WASM effects) |
| 0036 | Node plugin effect parameter animation via keyframed generic channels |
| 0037 | GPU renderer plugin-effect path (bounded scratch readback/upload around host call) |
| 0038 | Optional Windows Media Foundation H.264/HEVC hardware codec backend (probe/dispatch/fallback; target-specific) |
| 0039 | M31 remaining gaps: vec4 plugin keyframes, GPU triangles_culled, HE-AAC v1 M4A/MP4, 10 GiB metadata limit, post-release soak/auto-issue and periodic GitHub checks |
| 0040 | M34 adjustment layers: childless group adjustment compositing over lower siblings |
| 0041 | Reusable precompositions (precomps): definitions, instances, rational time mapping, isolation groups, CLI/schema |
| 0042 | M34 track mattes: sibling alpha/luma/inverted mattes in scene, CPU/GPU render, CLI, schemas, bounds/caching |
| 0043 | M37 P0 agent workflow engine: strict ninocut.workflow/v1, allowlisted direct NinoCut CLI steps, deterministic ordering/retries, atomic checkpoints, resume/status |
| 0044 | M38 native motion blur engine v1: scene/node settings, exact rational subframe times, linear premultiplied temporal accumulation, CLI overrides, cache/dirty/split semantics |
