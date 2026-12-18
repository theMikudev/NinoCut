# ADR 0039: M31 remaining codec/plugin/3D gaps and repository automation

- Status: accepted (2026-12-18)
- Source: user request to finish remaining media/codec, plugin SDK, GPU/3D,
  audio gaps and explicit user decisions on CI soak/auto-issue policy.

## Decisions

1. **Node plugin vec4 keyframes:** extend ADR 0036 with
   `PropertyPath::GenericVec4` / `ValueKind::Vec4` / `AnimValue::Vec4` and
   `ninocut_core::Vec4`, mapping `plugin_effect.<index>.<param>` channels to
   finite JSON arrays `[x,y,z,w]` with componentwise linear interpolation and
   additive scene/project/checkpoint schema branches. Complex params and enum
   option-name keyframes stay static.
2. **3D GPU counters:** share `render/clip.rs` (`clip_and_project_triangle`)
   between CPU and GPU; GPU `triangles_culled` combines deterministic
   clip/projection classification with per-triangle occlusion-query zero
   results for CPU parity. `fragments_written` remains honestly 0 because
   wgpu DX12/WARP lacks pipeline-statistics queries and occlusion queries are
   boolean only.
3. **HE-AAC v1 M4A/MP4:** audio-only `.m4a` and H.264+HE-AAC `.mp4` mux with
   explicit hierarchical SBR AudioSpecificConfig (AOT 5) verified against
   `oxideav_aac` and `rusty_aac`; decode MP4 `mp4a` via `oxideav-aac` raw
   data blocks (AAC-LC path unchanged), additive `audio_profile` probe field,
   CLI `codec heaac`/`codec h264`/render `--audio-codec heaac`/`codec
   convert`. Bounds mirror ADTS; no gapless edit-list trim; HE-AAC v2/PS and
   Vorbis >2ch encode remain unsupported.
4. **Windows MF HEVC extension (amends ADR 0038):** hardware-only HEVC
   decoder/encoder MFT enumeration and dispatch with SPS/dimension-SEI parsing,
   NV12/RGB32 decode, Annex-B normalization, VPS/SPS/PPS sequence headers,
   bounded limits and safe byte-identical software fallback; real hardware
   execution remains unverified on hosted CI. AV1/VP9/audio hardware codecs
   stay unwired.
5. **Marketplace metadata limit:** raise `MAX_METADATA_BYTES` from 256 KiB to
   10 GiB (`10 * 1024 * 1024 * 1024`) so large official suite manifests are
   accepted; metadata remains bounded/validated JSON.
6. **CI policy:** automatic 2-hour soaks run as a post-publish job in the
   release workflow (manual `workflow_dispatch` soak remains in CI), not on
   every push to `main`. Non-PR CI and release failures automatically open or
   update a GitHub issue with run details and failed job names.
7. **Periodic GitHub check:** when local `gh` is active as `theMikudev` or
   `TheNinoDev`, check GitHub issues/PRs once while waiting or after finishing
   a task; inspect every issue, verify valid features/real bugs and roadmap
   them to start after the next release, and handle only PRs assigned by the
   pull request review action bot (read bot review, quick own review, merge or
   decline with a response).

## Verification

Branch CI evidence (Linux + Windows): 3D counters 50384441632, vec4 keyframes
50385493941, Windows MF HEVC 50389812745, HE-AAC M4A/MP4 50391274073, metadata
limit 50383959405, M29 integration 50373520795, Windows MF H.264 50378467411.
