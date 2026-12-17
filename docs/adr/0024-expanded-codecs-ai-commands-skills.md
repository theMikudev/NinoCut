# ADR 0024: Expanded native codecs, precision AI command surface, and self-teaching skills

- Status: accepted (M24, post-1.0 capability expansion)
- Date: 2026-12-17
- Source: active user goal (bigger codec capabilities, more precise AI editor commands, skills that teach the program before first use)

## Context

M23 closes the production-feedback gaps. The user goal additionally asks for
larger codec capabilities, more precise commands for AI agents, and skills that
teach NinoCut without a 15-minute trial-and-error phase. The runtime remains
Rust-only, offline-first, deterministic, and headless.

## Decisions

### 1. Expanded pure-Rust native codecs

Add pure-Rust, permissively licensed, offline-bundleable codec primitives in
`ninocut-codec` (no C/FFI/system runtime):

- **Animated GIF:** deterministic palette quantization and alpha handling,
  rational-fps frame delays, loop control, disposal-aware decode to RGBA8
  frames; bounded frames/pixels/bytes; typed errors.
- **WebP still lossless:** RGBA8 lossless encode and still/first-frame decode;
  bounded dimensions/pixels; typed errors.
- **MP3:** encode PCM16 WAV/audio buffers at a requested supported bitrate and
  decode MP3 (including ID3v2-prefixed streams) to PCM16 with bounded size;
  sample-rate/channel validity is checked and reported.
- **FLAC:** lossless PCM16 encode/decode (mono/stereo, supported sample rates)
  preserving samples exactly, with bounded size and typed errors.
- **Probe/container and editor integration:** magic-byte probing reports GIF,
  WebP, MP3, and FLAC metadata. CLI codec commands encode/decode them to/from
  PNG/WAV; timeline audio decoding accepts MP3 and FLAC; image/GIF/WebP assets
  can be imported and decoded where the engine supports image assets. Render
  export gains animated GIF output and WebM VP9/Opus output in addition to MP4
  and PNG (format chosen by output extension; unsupported combinations fail
  typed instead of silently changing format). `codec capabilities` (or
  equivalent machine-readable command) reports every supported container/codec,
  encode/decode availability, and limits.

### 2. Precision AI command surface

- `capabilities --json [COMMAND]` is generated from clap and includes for every
  command: canonical path, summary, implemented flag, requires-session/mutating
  metadata, and argument descriptors (`name`, long/short flags, value name,
  takes-value/required/positional/global, defaults, possible values, help).
  Optional command filter returns one entry. Existing capability fields stay
  stable.
- Bulk authoring commands remove the need to shell out once per node/keyframe:
  - `node import <FILE> [--parent ID] [--replace] [--project ...]` creates a
    validated node subtree/list from a JSON array/document in one atomic save.
  - `animation clip import <NODE> --file FILE [--replace]` imports one complete
    animation clip (channels/keyframes/modifiers) atomically.
  - `animation channel set-keyframes <NODE> <CLIP> --path PATH --file FILE`
    replaces all keyframes of an existing channel (or creates the channel with
    `--create`) from a JSON array in one atomic save.
  All validate fully before saving and report counts/ids; malformed input
  produces typed diagnostics with positions where applicable.
- `render start --dry-run` validates the project/session/render range/format and
  returns the planned resolution, fps, frame count, output extension/codec,
  audio plan, font source, and warnings without writing media.
- `audio analyze <FILE>` reports peak/RMS/LUFS/clipping for WAV/MP3/FLAC (and
  decoded audio from supported containers); `audio synth` and `timeline audio`
  from M23 remain the generation/mix workflow.
- `inspect --timeline START:END --sheet DIR` storyboard contact sheet and
  `inspect --frame N --values` sampled animation values from M23 stay part of
  the surface; `node query` adds deterministic filtering (kind, parent,
  name substring, visibility, animated/has-mask/has-effect) with bounds/metadata
  for agent planning.
- `project validate --stats` remains the structural/count/unused/active-node
  diagnostic and is referenced by skills.

### 3. Self-teaching skills

- Exactly eight bundled `SKILL.md` files remain (release validation depends on
  README + eight skills); their content is rewritten/expanded so an AI agent
  can use NinoCut precisely without exploratory probing:
  - `editor-cli`: authoritative quickstart, command discovery via
    `capabilities --json [COMMAND]`, session lifecycle, coordinate/anchor
    legacy vs pivot formulas, text auto-size/metr metrics, complete property
    catalog and value formats, easing names and segment semantics, channel
    modifiers, bulk import commands, validation/stats, common errors and
    remedies.
  - `motion-graphics`: animation recipes, keyframe/segment easing rules,
    modifiers, stagger/offset, linear-light opacity warning.
  - `rendering`: format/codec matrix (MP4/WebM/PNG/GIF), quality/bitrate/
    encoding presets, strict warnings, audio normalization, split behavior,
    font environment, performance table, cache/limiter behavior.
  - `video-creation` and `visual-inspection`: end-to-end edit workflow,
    inspect values/contact sheets, validation loop.
  - `html-scenes`, `3d-scenes`, `plugin-usage`: updated M22/M23/M24 facts.
  - `skills/README.md`: overview, session rules, release/--get-skills
    behavior.
- Add an integration test asserting every implemented capability command path
  is mentioned in at least one bundled skill (generated table or direct
  references) and that skills contain the required help notice/workflow
  pointers, preventing future CLI/skill drift.

## Consequences

- All codec/CLI/skill changes remain additive and deterministic; no external
  runtime, native library, network-at-runtime, telemetry, or hidden service is
  introduced. New crates must be pure Rust with permissive licenses and locked
  in `Cargo.lock`.
- Tests must cover codec roundtrips/bounds/malformed input, CLI JSON flows,
  capabilities argument metadata, bulk imports, dry-run, new render formats,
  skill coverage, and full CI on Linux and Windows.
