---
name: ninocut-plugin-usage
description: Use NinoCut effect-only WASM plugins from the GitHub marketplace, local registry, and official suite; ship plugin skills; and author, build, test, and publish v3 (and legacy v2) plugins with the self-contained SDK and .ncut DSL.
---

# NinoCut Plugin Usage and Development

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Every plugin
provides exactly one effect through a fixed `plugin.wasm` compiled by the
NinoCut SDK and executed by the sandboxed `wasmtime` host. Two manifest/ABI
generations are supported:

- **`ninocut.plugin/v3` + ABI `ninocut.effect/v2`** (rich image): typed and
  animatable parameters, presets, extra named inputs, rgba8/rgba32f output,
  custom output dimensions/bounds, optional persistent per-instance state
  (`effect.state_bytes` + DSL `state` arrays), plugin-shipped `SKILL.md`
  skills, rich DSL with passes, buffers, functions, loops, math/noise, HDR,
  and `process_v2`.
- **`ninocut.plugin/v3` + `effect.media = "audio"` + ABI
  `ninocut.audio-effect/v1`**: audio effect plugins (`process_audio`,
  interleaved f32 1-8 channels 8000-192000 Hz, `audio { ... }` DSL with
  optional `state` arrays, typed params/presets, `max_audio_samples`
  16,000,000 default; `inputs` must be empty/omitted, `output` ignored).
  `effect.media` defaults to `"image"`.
- **`ninocut.plugin/v2` + ABI `ninocut.effect/v1`** (legacy, fully
  supported, image-only and state-free): float-only parameters, one RGBA8
  input/output, straight-line shader, and `process`.

Multiple effect plugins can be distributed from one multi-effect suite
repository (root schema `ninocut.plugin-suite/v1`); the official suite is
`theMikudev/NinoCut-MainFX` (`NinoCut-MainFX`). There are no native DLL
plugins, no Web/JS plugins, no capability or permission grants, and no signed
file index/trust keys.

**Official effect plugins are NOT bundled with NinoCut** (including glow, deep
glow, drop shadow, and the rest of the roughly 1,100-effect MainFX suite).
Install them explicitly with `ninocut plugin install-official --json`, or via
the interactive installer prompt. Built-in scene `node effect` types
`blur`/`shadow`/`color_adjust`/`glow` are HTML/CSS parse effects marked
`html_parse` (`Effect::source()`, CLI payload `"source": "html_parse"`), not
official plugin effects.

References: runtime/CLI `docs/plugin-sdk.md`, full creator tutorial
`docs/plugin-development.md` (also `TUTORIAL.md` in the SDK ZIP), SDK
quickstart/template `sdk/README.md` and `sdk/template/`.

## Runtime model and security

- One plugin = one effect; `type` must be `"effect"`. A suite is a repository
  of multiple such effect plugins listed in root `ninocut.plugin-suite/v1`.
- The module is self-contained (no imports/WASI/network/filesystem/process/
  clock/RNG except optional `env.ninocut_trace`). ABI v1 exports `memory`,
  `alloc`, `dealloc`, `process`; image ABI v2 exports `memory`, `alloc`,
  `dealloc`, `process_v2`; audio ABI `ninocut.audio-effect/v1` exports
  `memory`, `alloc`, `dealloc`, `process_audio(ctx_ptr)->u32`. A v3 image
  manifest requires `process_v2`, a v3 audio manifest requires `process_audio`,
  and v2 requires `process`; mismatch is typed `plugin.abi`. Audio has no new
  privileges/capabilities — only the host-supplied interleaved f32 input and
  param blob (96-byte context: 0 version/flags, 8 sample_rate/channels/frames,
  20 params_ptr/len, 28 in_ptr/in_len_bytes, 36..64 reserved zero, 64
  state_ptr, 68 state_len, 72 state_flags, 76..96 reserved zero; 32-byte result
  descriptor: status/out_ptr/out_len/out_channels/out_frames/format 0/reserved;
  host validates matching shape/byte length/format/limits/finite floats).
- **Persistent state (v3 image and audio):** optional manifest
  `effect.state_bytes` (unsigned integer, default 0, max 1,048,576 bytes / 1
  MiB; v2 rejects non-zero/unknown). v3 manifest `effect.fuel_limit` is an
  optional bounded per-call fuel ceiling override (10000..=16000000000;
  default none/2B; CLI `--effect-fuel-limit` wins; v2 rejects it). State is
  one buffer per `WasmEffect`
  instance, deterministic, zero-initialized on load, and retained across calls
  whose guest result is status 0; `WasmEffect::reset_state()` zeroes it
  again and `WasmEffect::state_len()` reports its size. Context offsets
  64/68/72 hold `state_ptr`, `state_len`, and `state_flags` (bit 0
  `fresh_zero` = 1 on the first run after load/reset, 0 otherwise; all zero
  when `state_bytes == 0`). The guest mutates state bytes in place; the host
  reads them back after status 0. A non-zero guest status, host state/descriptor
  read failure, or trap keeps the previous state bytes (a trap/panic still
  poisons the instance; non-zero status still clears the fresh flag). Render sequential
  frames with one instance for temporal state; single-frame/random-frame calls
  start fresh zero. CLI post-render effects apply sequentially in frame order
  (including `--split` in the parent); node plugin effects cache per
  plugin/node/effect and `--split` workers start fresh state per chunk.
- v2 parameters are little-endian f32 in declaration order; output is RGBA8
  premultiplied normalized input, same dimensions; `sample_*` reads original
  input neighbors.
- v3 parameters are packed in declaration order (little-endian, max 1 MiB blob;
  defaults embedded in the module): float f32(4), int i32(4), bool u32 0/1(4),
  enum u32 index(4), color 4*f32(16), vec2 8, vec3 12, vec4 16, curve u32
  count + 16*(f32 x,f32 y)=132, gradient u32 count + 8*(f32 pos,r,g,b,a)=164,
  lut 64*(f32 r,g,b,a)=1024, matrix 16*f32=64, path u32 count +
  64*(f32 x,f32 y)=516. Unfilled tail entries are zero.
- v3 inputs: implicit input 0 is `source` (RGBA8 premultiplied); declared
  `effect.inputs` (max 16) have roles `image|matte|map|background|previous_frame|next_frame|data`
  (at most one previous_frame and one next_frame). Image roles are RGBA8;
  `data` is raw bytes. Output `formats` is a non-empty subset of
  `rgba8`/`rgba32f` (default `["rgba8"]`), `dimensions` `same` or `custom`
  (default `same`). Custom output uses the v3 DSL block
  `output { format = rgba8|rgba32f; width = ...; height = ...; offset_x = ...; offset_y = ...; }`
  (legacy `output rgba8;`/`output rgba32f;` stays source-sized, bounds 0,0):
  expressions evaluate once per `process_v2` call from params/context
  (`frame`,`time`,`fps`,`duration`)/source `width`/`height`/literals/math/
  noise/functions/ternary; they cannot use `x`/`y`/channels/samples/passes/
  inputs. Width/height must be finite >=1 (rounded positive integer), offsets
  finite rounded i32 pixels stored as descriptor `bounds_x`/`bounds_y`;
  invalid/overflow dims return guest status 1/2. Custom expressions/offsets
  require manifest `"output": {"formats": [...], "dimensions": "custom"}`
  including the chosen format; `"same"` manifests reject them in the builder
  (`invalid_dsl`) and changed dims at runtime in the host. Pixel loops use
  output `out_width` x `out_height`; `x`/`y` are output coordinates;
  `width`/`height` stay source dims; builtins `out_width`,`out_height`,
  `origin_x`,`origin_y`; default channels init from source at
  `(x-origin_x, y-origin_y)` or 0; `sample_*`/`prev_*`/`next_*` map via
  origin; `input_*` stays absolute; named pass buffers use output dims and
  `pass_*` offsets are relative output pixels; final descriptor uses output
  dims and bounds_x/y=origin; same-dimension legacy output is unchanged.
  RGBA32F is linear premultiplied and converted to sRGB premultiplied RGBA8 in
  `EffectOutput.rgba` plus raw floats in `EffectOutput.linear_rgba`;
  `EffectOutput` also exposes `width`,`height`, and
  `bounds: Option<(i32, i32)>`.
- Host limits: ABI v2 defaults memory 256 MiB, input 64 MiB, total inputs
  256 MiB, output 256 MiB, params 1 MiB, state max 1 MiB (manifest max), max
  inputs 16, max dimension 16384. Fuel is a deterministic per-invocation
  wasmtime instruction budget: base `200,000,000` plus `1024` per source
  pixel for image calls (`process`/`process_v2`) or `512` per interleaved
  audio sample for audio calls, clamped to `max_fuel` `2,000,000,000`
  (`EffectLimits` fields `fuel_per_pixel`/`fuel_per_audio_sample`; `0`
  disables scaling). Formula for image calls:
  `min(2_000_000_000, 200_000_000 + width * height * 1024)`. Explicit bounded
  overrides: v3 manifests may declare optional `effect.fuel_limit` (integer
  10000..=16000000000; v2 rejects it) and plugin-executing CLI commands
  accept `--effect-fuel-limit U64` (same bounds; precedence CLI > manifest >
  default). The resolved limit overrides `max_fuel`; below the 200,000,000
  base it also lowers the base so the budget equals the limit; scaling
  factors stay unchanged. Invalid values fail typed `plugin.invalid` /
  `invalid_argument`. Custom output dimensions are validated against max
  dimension 16384, max_output_bytes 256 MiB, width*height overflow, and
  manifest formats/dimensions; audio adds `max_audio_samples` default
  16,000,000 (valid 1..=64,000,000 interleaved samples), channels 1..=8,
  sample rate 8000..=192000 Hz; v1 module size 16 MiB plus
  memory/table/stack/trace/fuel budgets.
- After copying output the host calls `dealloc` in reverse allocation order:
  v1 frees output, parameters, input; v2 image allocates context, params (if
  any), source, extra inputs in manifest order, state (if `state_bytes > 0`),
  then guest output, and frees output, state, extra inputs in reverse manifest
  order, source, params, context; audio allocates context, params (if any),
  input bytes, state (if `state_bytes > 0`), then guest output, and frees
  output, state, input, params, context.
- Plugin skills are validated: safe relative `SKILL.md` or
  `skills/<slug>/SKILL.md` paths only (max 16), no `..`/backslash/absolute,
  each file non-empty UTF-8 <=256 KiB, total <=1 MiB; copied bounded into the
  installed plugin directory and `--get-skills` output.
- All plugin registry/marketplace commands are global and need no session id
  (`version`, `status`, `capabilities`, `font list`, `text measure`,
  `codec capabilities`, `session *`, `install`, `uninstall`, `update`,
  daemon/resource commands, and AI model/config commands are also global). Use
  `ninocut capabilities --json plugin.list` (or any command path) for
  authoritative flags, defaults, aliases, and `requires_session`/`mutating`
  metadata (flags include `aliases`). Project, node (including bulk `node
  import`/`node query`), asset, animation (including `animation clip
  import`/`animation channel set-keyframes`/`animation evaluate`), timeline,
  render, capture, inspect, checkpoint, all codec commands except global `codec
  capabilities` (`codec jpeg`, `codec ogg`, `codec convert`, `codec gif`,
  `codec webp`, `codec mp3`, `codec flac`, `codec alac`, `codec probe`, `codec frames`,
  `codec h264`, `codec webm` (`--video-codec vp9|av1`), `codec mp4`, `codec avi`, `codec apng`), audio
  synth/analyze/compose/master/effect, and AI output commands require an
  active `--session-id <ID>`.

## Local plugin workflow and plugin skills

```pwsh
ninocut plugin list --json
ninocut plugin inspect .\plugin.ncx --json
ninocut plugin install .\plugin.ncx --json
ninocut plugin install .\my-effect --version 1.0.0 --json
ninocut plugin enable com.example.effect --json
ninocut plugin disable com.example.effect --json
ninocut plugin remove com.example.effect --json
```

`plugin install <path>` accepts a local plugin directory with
`marketplace.json` and `plugin.wasm` (optional README; `--version` defaults
to `0.0.0-local`) or a native `.ncx` ZIP package file (type
`ninocut.plugin-package/v1`; wrapper `manifest.json` with `version`,
optional `effect_version`, embedded `plugin` manifest, optional `effect_wasm`
BLAKE3/SHA-256 checksums, `effect.wasm`, optional `README.md`, declared
`SKILL.md` files, optional `assets/...`). `plugin inspect <file.ncx>` (capability `plugin.inspect`) is
non-mutating and returns package/effect version, checksums, files, skills, and
assets summary. `.ncx` install uses the manifest version (no `--version`
override), records `package` provenance plus version/tag/archive BLAKE3 +
SHA-256, extracts assets only under the installed package directory, and
reinstalling an updated `.ncx` for the same id updates atomically preserving
`enabled`. Malicious/invalid packages (traversal, symlinks, encrypted or
duplicate entries, bombs/oversize, non-UTF-8, checksum mismatch, unexpected
files) are rejected typed. The registry stores metadata, wasm, and
`installed.json` with id/version/tag/repository/BLAKE3 checksum/enabled/type/
effect, plus `skills` for v3 plugins and `package` for `.ncx` installs.
Installs/updates/removals are atomic; updates preserve `enabled` and roll
back on failure. Set `NINOCUT_PLUGIN_ROOT` to isolate a registry.

v3 plugins may list `skills` in the manifest; local and marketplace installs
validate and copy those files into the installed plugin directory. Deliver them
to an agent together with the bundled skills:

```pwsh
ninocut --get-skills --dir .\skills --json
```

This writes the 8 bundled skills + README plus enabled installed plugin skills as
`skills/plugin-<safe-id>/SKILL.md` (root `SKILL.md`) or
`skills/plugin-<safe-id>-<slug>/SKILL.md` (`skills/<slug>/SKILL.md`), reports
them in JSON `skills`/`files`, and increments `written`. Disabled plugins
contribute no skills; with no enabled plugin skills the output is unchanged
(`written: 9`, `skills: 8`).

## Applying plugin effects at render time

`render start` accepts (session-required; `--split` works and applies the
effect once in the parent after merging raw frames):

- `--effect-plugin ID`: installed and enabled plugin id.
- `--effect-preset NAME`: v3 declared preset applied first.
- `--effect-params JSON|HEX`: typed v3 JSON values (including keyframe
  animation objects) or raw packed hex blob; overrides apply after the preset.
  Typed JSON forms: enum option string or index; color/vec arrays or
  `x/y/z/w` objects; gradient `{"position","color"}` objects or
  `[position,color]`; LUT `"identity"` or color array. Unknown names/options/
  keys and invalid types are typed errors.
- `--effect-input NAME=PATH` (repeatable): v3 extra inputs. Image roles decode
  the first frame as RGBA8; `data` roles pass raw bytes (<=16 MiB).
  `previous_frame`/`next_frame` inputs are auto-supplied from the render
  sequence when declared and not manually provided (unavailable samples are 0).
  Use frame ranges (for example `--frames 1:30`) for temporal prev/next
  rendering.
- Keyframes for any animatable param: `{"keyframes":[{"frame":0,"value":0},
  {"frame":30,"value":1}],"interpolation":"linear"}`. Frames strictly
  increasing non-negative u64; interpolation `linear` (default), `step`, or
  `ease` (smoothstep); int rounded, bool/enum step, color/vec componentwise;
  bounds checked per value. Complex params (`curve`, `gradient`, `lut`,
  `matrix`, `path`) and `animatable: false` reject keyframes.

```pwsh
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.glow --effect-preset soft `
  --effect-params '{"intensity":{"keyframes":[{"frame":0,"value":0.25},{"frame":30,"value":1.5}],"interpolation":"ease"}}' `
  --effect-input matte=./matte.png --session-id <ID> --json
```

Legacy v2 plugins accept `--effect-params '{"brightness":0.2,"contrast":1.1}'`
(declared float names, packed little-endian f32 in declaration order) or a raw
hex blob such as `cdcc4c3e0000803f`.

**Custom-sized output at CLI:** v3 image plugins with manifest
`"output": {"formats": [...], "dimensions": "custom"}` and a DSL output block
`output { format = ...; width = ...; height = ...; offset_x = ...; offset_y = ...; }`
may return frames with their own output width/height and bounds origin (host
validates manifest format/dimensions/limits; CLI output files contain the full
output frame, bounds are metadata on `EffectOutput`). Single-frame `.png`,
`.jpg`/`.jpeg`, and `.webp` encode with the output frame dimensions.
Multi-frame `.gif`, `.webm`, `.mp4` (and `.mov`/`.ogv`/`.ivf`/`.hevc`)
apply the effect sequentially over raw source-sized frames; declared
`previous_frame`/`next_frame` inputs stay raw source-sized frames while
output frames may be custom-sized, and all final frames must share identical
dimensions (varying plugin frame sizes fail typed `invalid_state`). Encoding
uses final output dimensions. `--split N` renders raw source frames in
workers and applies the effect once in the parent after merging, so custom
dimensions work with split renders (prev/next neighbors come from the full raw
source-sized range). Real render summaries report `width`/`height` as final
output dimensions when the effect changes them; `--dry-run` validates
plugin/params/preset/inputs and reports planned/source dimensions without
running the effect. `"same"` manifests and legacy v2 plugins still reject
changed dimensions (builder rejects custom blocks under `"same"`; host
rejects runtime dimension changes).

In JSON mode, read the render `warnings` array. Use `render start
--strict-warnings` (alias `--fail-on-warning`) for deliverables so any warning
fails typed and removes incomplete output. `--split N` (2-32) works for all
render formats including `--effect-plugin` (applied once in the parent after
merging raw frames, supporting custom output dimensions) and remains
incompatible with `--clip`; single-frame PNG/JPEG/WebP fail typed
frame-count error. Plugins are
session-scoped (not global). The 2D GPU backend supports the full native display
list (including native effects, `--effect-plugin`, and node plugin effects)
without `gpu_cpu_fallback`; explicit fallback is only for adapter limits/GPU
validation errors, and rendered frames with `--effect-plugin` still report
warnings normally. Node plugin effects stay on the GPU path via bounded
scratch-region readback/upload around the host call (WASM still executes in
the CPU sandbox; no full CPU fallback warning).

**Node plugin effects (per-node image plugins, ADR 0035/0036/0037):** attach
installed image plugins (v3 image ABI v2 or legacy v2 image ABI v1) to a scene
node with `node plugin-effect add/update/remove/list` (session-required;
add/update/remove are mutating atomic writes, list is non-mutating; the
node object carries additive `plugin_effects: [{plugin, params, enabled,
padding}]`):
```pwsh
ninocut node plugin-effect add NODE --plugin com.example.glow --params '{"intensity":1.2}' --enabled true --padding 24 --session-id <ID> --json
ninocut node plugin-effect update NODE --index 0 [--plugin ID] [--params JSON] [--enabled BOOL] [--padding PX] --session-id <ID> --json
ninocut node plugin-effect remove NODE --index 0 --session-id <ID> --json
ninocut node plugin-effect list NODE --session-id <ID> --json
```
`--plugin` must be NodeId grammar; `--params` is a JSON object
(default `{}`; `null` normalizes to `{}`, non-object fails) holding initial
values; `--enabled` defaults true; `--padding` is finite target pixels
0..=1024 (default 0, expands node scratch region, rounded up, clamped to
target, included in bounds). `update` requires at least one field and
preserves others; zero-based `--index`; unknown node/index `not_found`.
Inline keyframe objects in `params` are rejected; animate params with scene
animation generic channels `plugin_effect.<index>.<param>` (param key must
already exist in `params`): `generic.scalar:` for float/int/enum option index,
`generic.bool:` for bool, `generic.color:` for color (`[r,g,b,a]` clamped
0..1), `generic.vec2:` for vec2 (`[x,y]`), `generic.vec3:` for vec3
(`[x,y,z]`), `generic.vec4:` for vec4 (`[x,y,z,w]`). Complex params (`curve`,
`gradient`, `lut`, `matrix`, `path`) and enum option-name keyframes stay
static; malformed names, missing
indices/param keys, and non-finite values are ignored deterministically. The
host compiles sampled params per frame and validates manifest types/bounds;
invalid animated values fail render typed naming node/plugin/param. Example:
```pwsh
ninocut node plugin-effect add box --plugin com.example.glow --params '{"intensity":0.0,"offset":[0,0]}' --session-id <ID> --json
ninocut animation clip add box --id anim --duration-frames 30 --session-id <ID> --json
ninocut animation channel add box anim --path generic.scalar:plugin_effect.0.intensity --frame 0 --value 0.0 --session-id <ID> --json
ninocut animation keyframe add box anim --path generic.scalar:plugin_effect.0.intensity --frame 30 --value 1.0 --session-id <ID> --json
ninocut animation channel add box anim --path generic.vec2:plugin_effect.0.offset --frame 0 --value "[0,0]" --session-id <ID> --json
```
The effect supplies no extra inputs or prev/next frames (required inputs fail
typed; optional unavailable/`prev_*`/`next_*` 0) and requires image media +
RGBA8 same-size output (audio, ABI mismatch, RGBA32F, resized output rejected
typed with node id). CPU and GPU both run attachments after native layer
effects in declaration order over the node's padded scratch region
(groups/nested groups work). On GPU the renderer reads back only the bounded
scratch region to the shared host frame and uploads the result back into a
same-region texture, keeping `backend: "gpu"` with no `gpu_cpu_fallback`
warning (WASM remains CPU-sandboxed; no full CPU fallback); region renders
match the full GPU crop exactly, plugin inputs are byte-identical across
backends, and chains match CPU within ~6-8 code values. Each `(plugin, node,
enabled slot)` caches one `WasmEffect` so persistent state carries across
sequential frames in one render/capture/inspect/export invocation; animated
params compile per frame without resetting state; enabled node plugin effects
disable the frame cache; `--split` workers are separate `capture` processes
and start fresh state per chunk. `--dry-run`, render, capture, inspect, and
`project export-html` validate
enabled attachments up front (missing/disabled/audio plugins, bad initial
params, padding, ABI fail typed). HTML export loads plugins from
`NINOCUT_PLUGIN_ROOT` and renders them with the sandboxed WASM plugin host
inside per-node raster tiles using sampled animated params (metadata includes
the channels), reporting parity `effects` and `effect.plugin` as
`raster_fallback`.
Payloads include `project`, `session`, `node`, `plugin_effects`, `count`,
and for add/update/remove `index` + `plugin_effect`. `node show/list/query`
include `plugin_effects`; `node query --has-effects true` matches built-in or
plugin effects. Official MainFX/glow plugins are not bundled.

**Host WASM fuel budget (how node bounds, `--padding`, and animated scale
affect it):**

- **Defaults (verified in `crates/ninocut-plugins/src/wasm/abi.rs`,
  M32 scaled fuel):** `EffectLimits` defaults are `fuel = 200_000_000`,
  `fuel_per_pixel = 1024`, `fuel_per_audio_sample = 512`,
  `max_fuel = 2_000_000_000`. Each image invocation gets
  `min(2_000_000_000, 200_000_000 + width * height * 1024)` where
  `width * height` is the source pixel count passed to the plugin; audio
  calls use `min(2_000_000_000, 200_000_000 + interleaved_samples * 512)`.
  Examples: 960x540 (518,400 px) -> `200,000,000 + 518,400 * 1024 =
  730,841,600`; 1920x1080 (2,073,600 px) -> capped at `2,000,000,000`.
  The budget is scaled per invocation, not a fixed 200M cap. Fuel is wasmtime
  instruction accounting, not wall-clock time. Older v1.7.0 builds enforced a
  fixed `200,000,000` base budget without per-pixel scaling; current builds
  use the scaled formula above and report the effective scaled budget in the
  error. Explicit bounded overrides: v3 `effect.fuel_limit` or CLI
  `--effect-fuel-limit U64` (both 10000..=16000000000; precedence CLI >
  manifest > default `2,000,000,000`; `EffectLimits::with_fuel_limit`).
  Values below the 200,000,000 base lower the base too so the effective
  budget equals the limit; `fuel_per_pixel`/`fuel_per_audio_sample` scaling
  is unchanged. Out-of-range values fail typed (`plugin.invalid` in
  manifests, `invalid_argument` in CLI).
- **Node plugin effects:** the plugin receives the node's bounded scratch
  region in target pixels for the current frame: content bounds after the
  node's animated transform (so animated `scale`/`position`/`size` change
  the region dimensions) expanded by `--padding` (`0..=1024`, rounded up to
  whole pixels, clipped to the render target). Padding and a larger animated
  scale therefore increase the allowed fuel (1024 per region pixel, up to the
  2B cap) but also increase plugin work; a blur kernel can grow faster than
  that allowance. Example: a 240x240 node at 1.0x scale with `--padding 40`
  has a roughly 320x320 = 102,400 px region -> effective budget
  `200,000,000 + 102,400 * 1024 = 304,857,600`; a 960x540 region ->
  `730,841,600`; a full 1920x1080 frame reaches the `2,000,000,000` cap.
- **Dry-run `plugin_fuel` estimate:** `render start --dry-run --json`
  validates attachments and emits additive `plugin_fuel`: `post_effect`
  (`source_width`/`source_height` -> `estimated_per_call_fuel`, `base_fuel`,
  `fuel_per_pixel`, `max_fuel`, `fuel_limit_source`,
  `manifest_fuel_limit`, `cli_fuel_limit`, `basis`, `certainty`, `note`),
  `audio_effect` (explicit WAV `interleaved_samples` ->
  `estimated_per_call_fuel` with `fuel_per_audio_sample`; null if timeline
  audio is mixed only at render time), and `node_effects` (static
  `node_world_bounds` + padding -> `region_width`/`region_height` and
  `estimated_per_call_fuel`; null/`unknown` for animated scenes,
  precomp-scoped nodes, or non-visible bounds). These are bounded per-call
  caps, never predicted `fuel_used`, and node static estimates can differ
  from the render-time scratch region (animation, clipping, pixel rounding,
  text measurement, HTML/3D). `--dry-run`, render, capture, inspect, and
  HTML export still load and validate enabled attachments (installed/enabled
  image plugin, ABI, media, initial params at frame 0, padding range) but do
  not execute the plugin per frame; the global `--effect-plugin` post-effect
  behaves the same way at render time. `--effect-fuel-limit` is accepted by
  `render start`, `capture`, `inspect`, `project export-html`, and
  `audio effect`.
- **Failure class:** exhaustion is detected only when a frame executes (often
  the frame where an animated node reaches its largest scale, or where
  padding makes the region large). The host returns
  `HostError::FuelExhausted` (host error code `plugin.fuel_exhausted`) with
  message `plugin <id> exhausted its fuel budget of <effective budget>`;
  the CLI surfaces it as a render error with `invalid_argument` (exit code
  2) naming the node, plugin, and attachment index, e.g.
  `render error: node <node> plugin effect <id> (index 0) failed:
  plugin <id> exhausted its fuel budget of <N>`.
- **Mitigation and ownership:** keep `--padding` at the kernel's real reach,
  reduce blur radius/kernel work, keep the animated node region smaller
  (avoid large scale-ups of blurred nodes or split content), and use the
  built-in `node effect add --type blur` when its look is acceptable
  (`--radius PX`, bounded CPU blur). Test representative frames at the
  largest animated scale/size with `capture --frame N` before rendering a
  range; `--split` does not reduce per-frame per-node fuel. Fuel exhaustion
  in official MainFX plugins (for example `gaussian_blur`) is an FX plugin
  implementation/efficiency issue outside the NinoCut repository: report it
  in the dedicated `theMikudev/NinoCut-MainFX` repository; NinoCut enforces
  the sandbox budget deterministically and does not raise it.

**Render audio effect plugins:** `render start` also accepts
`--audio-effect-plugin ID` plus `--audio-effect-params JSON`,
`--audio-effect-preset NAME`, and optional `--effect-fuel-limit U64` for
`.mp4`/`.webm` with audio (`--audio` WAV or audible timeline clips). The plugin runs once in the parent after mixing and
before normalize/mastering; silent formats, missing/silent audio, wrong-media,
disabled, or missing plugins fail typed (params/preset require the plugin);
dry-run validates plugin/params/input limits; split renders apply it once.
The summary adds optional `audio.plugin` = `{plugin_id, frames, channels,
sample_rate, fuel_used}`; dry-run `audio_plan` adds `plugin`/`plugin_preset`.

**One-shot audio effect CLI (`audio.effect`):** session-required/mutating:

```pwsh
ninocut audio effect input.wav output.wav --plugin com.example.audiogain `
  --effect-preset soft --effect-params '{"gain":0.75}' `
  --effect-fuel-limit 4000000000 --session-id <ID> --json
```

Decodes supported audio/media input (WAV/RF64 incl. float/extensible, AIFF/AIFC,
CAF lpcm, MP3, raw AC-3/E-AC-3 and raw WavPack (decode-only v1; E-AC-3 primary substream 0 only; WavPack via pure-Rust `wavicle` 0.1.0, mono/stereo 16/24/32-bit integer and 32-bit float to deterministic PCM16; no CRC/dialnorm/pre-noise/encoder)/FLAC incl. 32-bit/Ogg Opus+Vorbis+FLAC/HE-AAC ADTS/M4A/MP4 +
FLAC/ALAC/Opus-in-MP4/M4A + AVI/WebM/Matroska audio streams) to interleaved f32 at source
rate/channels (1-8 ch, 8000-192000 Hz, <=16,000,000 samples), loads the enabled
v3 audio plugin (`effect.media="audio"`), compiles params/preset at frame 0,
runs `process_audio`, converts f32 to PCM16 with
`round(clamp(x,-1,1)*32767)`, analyzes, and writes `.wav` atomically inside the
session. Payload: `input`, `output`, `plugin_id`, `media:"audio"`, `format`,
`sample_rate`, `channels`, `frames`, `duration_seconds`, `fuel_used`,
`analysis`. `--effect-fuel-limit U64` overrides the per-call budget. Image/v2
plugins and silent/no-audio inputs are typed `invalid_argument`; missing
plugin `not_found`; disabled/broken plugin typed `invalid_state`.

M28 render formats: extension selects `.mp4` (H.264/AAC or PCM by default,
HEVC with `--video-codec hevc`, or AV1 with `--video-codec av1` plus optional
AAC-LC/HE-AAC), `.png`
(single frame), `.jpg`/`.jpeg` (single JPEG still frame, silent), `.webm`
(VP9/Opus default or AV1 with `--video-codec av1`, or silent), `.gif` (animated, silent), `.webp` (single-frame
lossless, silent), `.mov` (ProRes 422 HQ with optional PCM16 audio via
`--audio WAV --audio-codec auto|pcm`; silent without audio; DNx MOV is
encoded by `codec dnx` and MXF by `codec mxf` and decodes as a `.mov`/`.mxf` asset; raw APV is written by `codec apv` and decodes as a `.apv` video asset, raw MPEG-2/MPEG-1 video is decode-only v1 (no encode command) and decodes as a `.m2v`/`.mpv`/`.m1v` video-only asset, not render), `.ogv` (silent Ogg Theora),
`.ivf` (silent VP8 by default; `--video-codec av1` selects AV1), or `.hevc`
(silent HEVC Annex-B). `--video-codec auto|vp8|av1|hevc` (vp8 only for `.ivf`,
av1 for `.ivf`/`.webm`/`.mp4`, hevc only for `.mp4`);
`--split` works for all formats, `--mastering` (MP4/WebM/MKV/MOV with audio) enables
dynamic multiband + true-peak limiter mastering, and silent formats reject
audio/audio-effect/normalize/mastering/target-lufs flags. Unsupported
combinations fail typed. Use `render start --dry-run` to validate
format/audio-mastering plan/audio-effect plugin/encoding/fonts and return a
`dry_run: true` plan with `warnings` empty on a valid plan (invalid
combinations fail typed) without writing media or creating directories; render
summaries include `format`, `video_codec`, `audio_codec`, `audio.plugin`,
and `audio.mastering` when enabled. Codec commands include `codec
capabilities` and `codec hardware` (global; deterministic pure-Rust hardware
framework probe reports available:false/supported:false in CI with `backends`,
`reason`, `software_codecs`, `extension_point`; optional H.264/HEVC dispatch
falls back to byte-identical software), `codec vp8|av1|hevc|prores|dnx|mxf|apv|theora`,
`codec heaac`, `codec jpeg`, `codec ogg` (Opus/Vorbis/FLAC encode+decode;
`--codec flac` writes deterministic `.ogg`/`.oga` mapping version 1.0 and
preserves PCM bit depth on decode; WAV decode `--stream INDEX` or `--serial U32`
for multiplexed Ogg, mutually exclusive, payload `stream_count`), `codec mp3` (CBR/VBR+gapless), `codec flac` (extended
8/16/24/32-bit), `codec alac` (16/24-bit mono/stereo 8-192k; `.m4a`/`.mp4` ALAC-in-MP4/M4A), Opus-in-MP4/M4A via `codec convert --codec opus` (48 kHz 1-8ch `Opus`/`dOps`, labels `opus-m4a`/`opus-mp4`), `codec webp` (lossy/animated), `codec convert`, `codec probe`
(format + `info` labels + Ogg `stream_count`), and `codec frames` (all new
containers + animated GIF/WebP frames). Codec formats, limits, and asset
support (`png`, `gif`, `webp`, `jpg`, `jpeg`, `bmp`, `dds`, `ktx2`, `tga`, `ico`, `tif`, `tiff`, `exr`, `hdr`, `pic`, `icns`, `avif`, `heic`, `heif`, `glb`, `gltf`,
`mp4`, `webm`, `avi`, `mov`, `ogv`, `ivf`, `h264`, `hevc`, `h265`, `ts`, `flv`, `wav`,
`aiff`, `aif`, `aifc`, `caf`, `mp3`, `ac3`, `ec3`, `wv`, `flac`, `ogg`, `oga`, `opus`, `m4a`; multi-frame GIF/WebP animate deterministically in image nodes/clips; `.m4a` audio assets decode HE-AAC/FLAC/ALAC/Opus-in-MP4/M4A; raw `.ac3`/`.ec3` audio assets decode AC-3/E-AC-3 decode-only v1 via pure-Rust `filmcraft-ac3` 0.9.0, mono through 5.1 WAV/SMPTE order without downmix, 256 MiB coded/64M PCM/1M frames, AHT/enhanced coupling/stream type 3 typed unsupported, no encoder; raw `.wv` audio assets decode WavPack decode-only lossless v1 via pure-Rust `wavicle` 0.1.0, block versions 0x402..=0x410, mono/stereo, 16/24/32-bit integer PCM and 32-bit float to deterministic PCM16, 256 MiB coded/64M PCM/1M blocks, hybrid/lossy/DSD/.wvc/>2 channels/pre-4.0/8-bit/non-32-bit float typed unsupported, no encoder)
are documented in `docs/codecs.md`. Global non-mutating commands include
`font list`, `text measure`, `codec capabilities`, `codec hardware`, and
`audio instruments`; `font import`/`font remove` are global mutating.

## Marketplace workflow (network only during commands)

The main index is `marketplace.json` in `theMikudev/NinoCut` (`main`), built
hourly by GitHub Actions from topic `NinoCut-marketplace`. Index entries
optionally carry `official` and `suite` booleans (omitted when false).
`suite` is true when the repository carries topic `NinoCut-suite`;
`official` is true only for the canonical allowlisted official suite
`https://github.com/theMikudev/NinoCut-MainFX`. Marketplace commands lazily
refresh the cached index when due (about hourly, at least 30 minutes after the
next inferred hourly index run; local fallback is the next UTC top-of-hour plus
30 minutes) and otherwise use the local cache without an index request. With
no cache, run `marketplace-refresh` first. There is no background network
access.

```pwsh
ninocut plugin marketplace-refresh --json
ninocut plugin search brightness --json
ninocut plugin marketplace-info ninocut-brightness --json
ninocut plugin marketplace-versions ninocut-brightness --json
ninocut plugin marketplace-install ninocut-brightness --version latest --json
ninocut plugin marketplace-update com.example.brightness --version latest --json

# Official multi-effect suite (NinoCut-MainFX)
ninocut plugin marketplace-info NinoCut-MainFX --json
ninocut plugin marketplace-versions NinoCut-MainFX --json
ninocut plugin marketplace-install NinoCut-MainFX --plugin com.example.brightness --version latest --json
ninocut plugin marketplace-update com.example.brightness --version latest --json
```

- Selectors for info/versions/install accept repository name, `OWNER/REPO`, or
  `https://github.com/OWNER/REPO`; duplicate names error with candidates.
  `marketplace-update` takes the installed plugin id.
- `marketplace-refresh` is the explicit immediate check (bypasses the lazy
  schedule), compares the GitHub contents API blob `sha` with cached
  `meta.json`, skips download when unchanged, and updates `schedule.json`.
  Cache is `--cache DIR`, `NINOCUT_PLUGIN_CACHE`, or
  `<install-root>/cache/marketplace`.
- `plugin search` output exposes `name`, `repository`, `official`, and
  `suite`. `marketplace-info` adds `kind` (`"effect"` or `"suite"`),
  `official`, and `suite`; effect metadata is under `manifest`, while suites
  omit `manifest` and return `suite_metadata` with `name`, `description`,
  `author`, `license`, and `plugins` entries (`id`, `name`, `effect`,
  `params`, `asset`, optional `path`). Discover suite plugin ids from that
  array.
- `marketplace-versions` accepts only `v<semver>` tags, sorted semver
  descending; `latest` marks highest stable (fallback highest prerelease).
  Singles require `plugin.ncx`, safe `<id>.ncx`, or legacy `plugin.wasm`;
  suites list releases containing at least one resolved `.wasm`/`.ncx` suite
  asset and include the sorted release `assets` array. Drafts/invalid
  tags/other assets are ignored.
- `marketplace-install` adds `--plugin ID`: suites require it (missing or
  unknown id errors list available ids) and single-effect repositories reject
  it. The chosen release must contain that suite plugin's asset (otherwise a
  clear `not_found` error). For single-effect installs, release asset
  selection priority is `plugin.ncx`, then safe `<id>.ncx`, then
  `plugin.wasm`. `marketplace-install`/`marketplace-update` verify GitHub
  SHA-256 asset digest when present, compute/store BLAKE3, validate `.wasm`
  magic/version-1 header or `.ncx` package (32 MiB archive cap; embedded
  plugin id and version/tag must match repository/entry and release), validate
  metadata/effect/params/skills, then install atomically with rollback; updates
  use the recorded repository and preserve enabled state. `.ncx` installs use
  package metadata/README/skills/assets and record `package` provenance plus
  repository/`asset`; malformed/checksum/incompatible packages return typed
  `plugin.marketplace.invalid_package`, `plugin.marketplace.checksum`,
  `plugin.marketplace.incompatible_package` errors, unsafe paths
  `plugin.marketplace.unsafe_path`, and missing assets
  `plugin.marketplace.not_found`.
- Suite metadata in a repository `marketplace.json` is accepted only when its
  cached index entry has `suite: true`; otherwise the typed
  `plugin.marketplace.suite_not_indexed` error reminds you to add topics
  `NinoCut-suite` and `NinoCut-marketplace` and refresh. Suite
  `marketplace-update` finds the plugin entry/asset and selects the requested
  tag or the highest stable release containing that asset (prerelease fallback).
- `plugin marketplace-publish` is removed and returns `not_implemented`.
- Tests/mirrors may override `NINOCUT_GITHUB_API_BASE` and
  `NINOCUT_GITHUB_RAW_BASE` (defaults `https://api.github.com`,
  `https://raw.githubusercontent.com`).

### One-command official suite install (`plugin.install-official`)

`plugin install-official` (alias `official-install`, capability path
`plugin.install-official`) is an **explicit network command** that
installs/updates the entire official MainFX suite atomically and idempotently:

```pwsh
ninocut plugin install-official --dry-run --json   # changes nothing; see counts/size
ninocut plugin install-official --json             # install/update all available official plugins
ninocut plugin install-official --version v1.2.3 --cache .\cache --json
```

- Flags: `--version TAG|latest` (default `latest`), `--cache DIR`,
  `--dry-run`.
- Resolves canonical `theMikudev/NinoCut-MainFX` from the marketplace index
  (auto-refreshes cache if missing/no official suite entry), fetches root suite
  manifest + releases once, computes per-plugin release/asset/size, verifies
  assets (GitHub SHA-256 when present, BLAKE3, WASM header or `.ncx` package
  validation, manifest/skills), installs/updates atomically with rollback and
  preserves `enabled`. Plugins
  already installed from the same repository/tag/asset are skipped. Missing
  assets are reported; any failure yields nonzero typed error.
- JSON report fields: `target`, `repository`, `official`, `suite`,
  `release_tag`, `official_plugins`, `available_plugins`,
  `missing_plugins`, `local_plugins`, `local_matching_installed`,
  `total_bytes`, `downloaded_bytes`, `dry_run`,
  `counts{installed,updated,skipped,failed,missing,planned}`, `plugins`
  entries `{id,name,asset,tag,size,status,error?}`, and `failures`.
  `--dry-run` changes nothing and statuses are `planned`.
- Interactive non-JSON `install` on a TTY (including `NinoCut-Setup.exe` with
  no args) shows local installed plugin count, official plugin count/available
  assets/download size for latest release, and asks once
  `Install official NinoCut-MainFX effect suite now? [y/N]`. Yes runs the
  batch and prints summary; No prints the one-line command later. Network/plan
  failures never fail the NinoCut install (warning + manual command). Use
  `install --official-plugins` to run the batch without prompting or
  `install --no-official-plugins` to never prompt; JSON/non-interactive
  installs never prompt and report an `official_plugins_command` hint.

## Authoring and building a plugin (SDK tutorial)

### Repository and release requirements

Single-effect plugin repository root needs:

- `marketplace.json`: schema `ninocut.plugin/v3` (rich) or legacy
  `ninocut.plugin/v2`; stable `id`, non-empty `name`, `type: "effect"`,
  exactly one `effect` object with non-empty `effect.name`, optional
  `description`/`author`/`license`, optional v3 `skills`.
- `README.md` (or `readme.md`, matched case-insensitively) documenting the
  effect, parameters/bounds, build, license/notices.
- `effect.ncut` shader source.
- Optional v3 `SKILL.md` and/or `skills/<slug>/SKILL.md` files listed in
  `skills`.
- Optional `assets/` presets/resources packaged into `.ncx` and installed
  bounded inside the package directory.
- GitHub repository topic `NinoCut-marketplace` and a meaningful repo name
  (the marketplace index uses the GitHub repo name).
- GitHub Releases tagged `vX.Y.Z` (semver; optional prerelease/build) with
  the native package asset `plugin.ncx` (or safe `<id>.ncx`), or legacy
  `plugin.wasm`. Only matching tags with an installable asset are listed.

v3 manifest fields: top-level `skills` optional array (max 16) of safe
relative paths, each exactly `SKILL.md` or `skills/<slug>/SKILL.md` with slug
`[a-z0-9][a-z0-9-]*`. `effect` supports `name`, `description`, `media`
(optional `"image"` default or `"audio"`; audio requires empty/omitted
`inputs` and ignores `output`; v2 stays image-only), `state_bytes` (optional
unsigned integer 0..=1,048,576, default 0; v3 image/audio only), `params`
(max 256), `inputs` (max 16), `output`, `presets`. Each param has unique
`name` `[A-Za-z_][A-Za-z0-9_]*`, one `type` of `float`, `int`, `bool`,
`enum`, `color`, `vec2`, `vec3`, `vec4`, `curve`, `gradient`, `lut`,
`matrix`, `path`, required type-checked `default`, optional metadata
`description`/`label`/`group`/`unit`/`ui`, `animatable` (default true),
`options` (enum only, 1..=64 unique non-empty strings), `min`/`max`
(float/int only, finite f32, `min <= default <= max`). Defaults: float finite
number; int i32 integer; bool boolean; enum string in options; color
`"#rrggbb"`/`"#rrggbbaa"` or 3-4 numbers; vec2/3/4 arrays of 2/3/4 numbers;
curve 2..=16 `[x,y]` pairs non-decreasing x; gradient 2..=8
`{"position":0..=1,"color":<color>}` non-decreasing positions; lut
`"identity"` or 2..=64 colors; matrix 16 numbers or 4x4 row-major nested;
path 0..=64 `[x,y]` pairs. Unknown fields rejected.

Legacy v2 manifest/DSL (still supported): `ninocut.plugin/v2`, optional
`effect.params` max 64 float-only params (finite default, optional min/max
with `min <= default <= max`), fixed ABI v1. Old `ninocut.plugin/v1` shapes
are rejected.

Example v3 manifest (typed params, inputs/output, presets, skills):

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.glow",
  "name": "Glow",
  "type": "effect",
  "description": "Soft glow around bright pixels.",
  "author": "Example",
  "license": "MIT",
  "skills": ["SKILL.md"],
  "effect": {
    "name": "Glow",
    "params": [
      { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0, "label": "Intensity", "group": "Main", "unit": "x", "ui": "slider", "animatable": true },
      { "name": "tint", "type": "color", "default": "#ffffff" },
      { "name": "mode", "type": "enum", "default": "screen", "options": ["screen", "add"] }
    ],
    "inputs": [
      { "name": "matte", "role": "matte", "required": false }
    ],
    "output": { "formats": ["rgba8", "rgba32f"], "dimensions": "same" },
    "presets": [
      { "name": "soft", "description": "Subtle glow.", "params": { "intensity": 0.5 } }
    ]
  }
}
```

Other param types use the same shape, for example:
`{"name":"enabled","type":"bool","default":true}`,
`{"name":"steps","type":"int","default":2,"min":1,"max":4}`,
`{"name":"center","type":"vec2","default":[0.5,0.5]}`,
`{"name":"curve","type":"curve","default":[[0,0],[1,1]]}`,
`{"name":"ramp","type":"gradient","default":[{"position":0,"color":"#000000"},{"position":1,"color":"#ffffff"}]}`,
`{"name":"grade","type":"lut","default":"identity"}`,
`{"name":"matrix","type":"matrix","default":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}`,
`{"name":"outline","type":"path","default":[[0,0],[1,0]]}`.

### Multi-effect suite repository (official NinoCut-MainFX layout)

The official suite repository is `https://github.com/theMikudev/NinoCut-MainFX`
(`NinoCut-MainFX`). It uses:

```text
marketplace.json                  root suite manifest (ninocut.plugin-suite/v1)
README.md                         suite overview
plugins/<slug>/marketplace.json   per-plugin ninocut.plugin/v3 (or v2) manifest
plugins/<slug>/README.md          per-plugin required README
plugins/<slug>/effect.ncut        per-plugin shader source
plugins/<slug>/SKILL.md           optional skill listed in manifest.skills
plugins/<slug>/skills/<slug>/SKILL.md  optional named skill
```

- Root `marketplace.json`: schema `ninocut.plugin-suite/v1`, non-empty
  `name` (max 200), optional `description`/`author`/`license`, non-empty
  `plugins` array (no plugin-count cap, declaration order preserved). Each entry has
  `manifest` (full `ninocut.plugin/v3` or `v2` effect manifest validated with
  all schema rules), optional `asset` (safe ASCII basename ending `.wasm` or
  `.ncx`, max 128 bytes, `[A-Za-z0-9_-]` then `[A-Za-z0-9._-]*`, no path
  separators or `..`), and optional `path` (safe relative plugin project directory, max 256
  bytes, default `""`; no `..`, backslashes, or absolute prefixes; prefixes raw
  GitHub fetches and is the base directory for plugin `skills` paths). Omitted
  `asset` defaults to `<id>.wasm` when safe; otherwise set an explicit safe
  asset. Unknown fields, duplicate plugin ids, duplicate resolved assets
  (case-insensitive), and non-effect nested manifests are rejected.
- Each plugin project is a complete plugin project; build/check it individually
  with the SDK builder (`Build.exe --dir plugins/<slug>` or
  `build --dir plugins/<slug>`). There is no root `effect.ncut`. v3 suite
  plugins are installed from the suite manifest with their own asset, exactly
  like v2 suite plugins.
- GitHub topics: `NinoCut-marketplace` **and** `NinoCut-suite`. Suites
  require topic `NinoCut-suite` to appear with `suite: true`; only the
  canonical allowlisted MainFX repository is `official: true`.
- Releases use tags `vX.Y.Z` (semver) and attach assets named per suite entry
  (for example `glow.wasm`, or a declared `glow.ncx`; not fixed
  `plugin.wasm`). A release must contain at least one suite asset to be
  listed; installing/updating a specific plugin requires its asset in the
  chosen release.

### SDK and `Build.exe` / `build`

Download `NinoCut-<version>-plugin-sdk.zip` from a NinoCut GitHub Release.
Flat layout: `Build.exe` (Windows), `build` (Linux), `README.md`,
`TUTORIAL.md`, and `template/{marketplace.json,README.md,effect.ncut}`. The
builder is a single prebuilt, self-contained pure-Rust executable: it needs no
Rust toolchain, external compiler, runtime, or network.

```text
Build.exe [--dir PATH] [--out PATH] [--check] [--json]
Build.exe [--dir PATH] [--out PATH] [--package-out PATH] [--package-version SEMVER] [--no-package] [--check] [--json]
build     [--dir PATH] [--out PATH] [--check] [--json]
```

- Defaults: `--dir` is current directory; output is `<dir>/plugin.wasm` (or
  `--out PATH`); writes are atomic. Builds also write a deterministic native
  `.ncx` package alongside the WASM (`<out stem>.ncx`, default version
  `0.1.0`, tag `v<version>`, fixed ZIP order/timestamp/permissions, wrapper
  `ninocut.plugin-package/v1` with embedded plugin manifest and
  `effect_wasm` BLAKE3/SHA-256 checksums, README, declared skills, and project
  `assets/`). Use `--package-out PATH`, `--package-version SEMVER`, or
  `--no-package` to control it. `--check` validates metadata, README
  presence, v3 listed skill files, assets, compiles the DSL, and builds the
  package in memory without writing output.
- Builder routes by manifest `schema`: `ninocut.plugin/v2` uses the unchanged
  legacy compiler (v2 DSL, ABI v1, `process`); `ninocut.plugin/v3` uses the
  rich compiler (v3 DSL; image ABI v2 `process_v2`, audio ABI
  `ninocut.audio-effect/v1` `process_audio` for `media:"audio"`). It
  validates `effect.state_bytes` against DSL `state` declarations (exact
  match, both directions fail with diagnostics). Success JSON includes
  `schema`, `media`, `state_bytes`, and `skills`.
- Exit codes: 0 success, 1 validation/build failure, 2 CLI usage error.
- `--json` prints exactly one deterministic machine-readable object; failures
  include `ok:false` and diagnostics with `code`, `message`, `file`, and
  one-based `line`/`column` for DSL errors. Success JSON also reports
  `package_output`, `package_version`, `package_tag`, `package_bytes`,
  `package_blake3`, `package_sha256`, `package_skills`, and
  `package_assets`. Error codes include `cli_error`, `missing_file`,
  `invalid_metadata`, `invalid_dsl`, `compile_error`,
  `invalid_package_version`, `invalid_asset`, `invalid_readme`,
  `unsafe_path`, `package_limit`, `io_error`. `--help`/`--version`
  exit 0.

### v3 DSL quick reference (`effect.ncut`)

UTF-8; comments `//` and `/* ... */`; top-level declarations in any order,
at least one pass/shader:

- `output rgba8;` / `output rgba32f;` (default rgba8; rgba32f unclamped
  linear floats) or v3 block
  `output { format = rgba8; width = width * 2.0; height = height; offset_x = 0.0; offset_y = 0.0; }`
  (format optional default rgba8; width/height optional default source dims;
  offsets optional default 0 bounds origin). Expressions evaluate once per
  call from params/context/source dims/literals/math (not x/y/channels/samples);
  width/height finite >=1 rounded positive; offsets finite rounded i32 pixels
  stored as descriptor bounds_x/bounds_y. Custom expressions require manifest
  `"output": {"formats": [...], "dimensions": "custom"}` including the format;
  output expressions cannot reference `state` arrays.
- `buffer NAME[SIZE];` f32 array, SIZE 1..=4096, max 32 buffers, <=65536 total
  floats, zeroed per `process_v2` call, out-of-range read 0/write ignored.
- `state NAME[SIZE];` persistent f32 array (image and audio DSL), SIZE
  1..=4096, max 32 state arrays and <=65536 total state floats, names unique
  across buffers/state; not zeroed by guest (host owns initial zero/reset);
  `NAME[idx]` read/write like buffers (out-of-range read 0, write ignored).
  Manifest `effect.state_bytes` must exactly equal `4 * total state floats`
  and is required whenever `state` arrays exist.
- `fn NAME(a, b) = expr;` expression functions, f32 args, Float/Bool result,
  no recursion, max 32.
- `pass NAME [ : rgba8 | : rgba32f ] { statements }` (max 8 passes) and/or
  `shader { statements }`. Last pass/shader is final output; earlier named
  passes are sampleable stored buffers; final pass is not sampleable. Pass
  buffers use guest `alloc` (status 2 on failure), freed before return;
  descriptor at guest offset 0..40.
- Statements: `let NAME = expr;` (inferred Float/Bool), assignment to locals
  or channels `r,g,b,a` with `=`, `+=`, `-=`, `*=`, `/=`, indexed
  `NAME[idx] = expr;`, `if (cond) { ... } else { ... }`, `while (cond)`,
  `for (let i = init; cond; i = step)` or `i += step`. Block-scoped locals,
  unique names, max 256 locals per pass. Channels start as normalized premult
  RGBA input for RGBA8; unclamped linear floats for rgba32f passes/output.
- Expressions: numbers, variables, string literals where a builtin expects
  them, unary `-`/`!`, binary `+ - * / % < <= > >= == != && ||`, ternary
  (same branch types), calls, `buffer[idx]`.
- Builtins: `x,y` (output pixel coords f32), `width,height` (source
  dims f32), `out_width,out_height,origin_x,origin_y` (output grid/bounds
  origin f32), `frame` (f32), `time` (s), `fps`, `duration` (s). Pixel loops
  use output dims; default channels init from source at `(x-origin_x,y-origin_y)`
  or 0; same-dimension legacy output unchanged.
- Param access: `param("name")` f32 for float/int/bool(0/1)/enum(index);
  `param_bool`, `param_int`, `param_enum`, `param_enum_is("p","opt")`,
  `param_x/y/z/w`, `param_r/g/b/a`, `curve_eval("p",t)`,
  `gradient_r/g/b/a("p",t)`, `lut_r/g/b/a("p",t)` (64-entry linear sample
  t 0..1), `matrix_m("p",row,col)`, `path_count`, `path_x`, `path_y`.
  Out-of-range complex indices return 0; missing/short blobs use defaults.
- Sampling: `sample_r/g/b/a(dx,dy)` source nearest clamp at
  `(x-origin_x+dx,y-origin_y+dy)`; `input_r/g/b/a("name",x,y,filter,wrap)`
  continuous absolute pixel coords (centers at integers; filter 0 nearest/1
  bilinear/2 Catmull-Rom bicubic; wrap 0 clamp/1 repeat/2 mirror);
  `prev_r/g/b/a(dx,dy)` / `next_r/g/b/a(dx,dy)` nearest clamp on declared
  prev/next inputs at `(x-origin_x+dx,y-origin_y+dy)` (0 if unavailable; CLI
  supplies raw source-sized frames); `pass_r/g/b/a("passname",dx,dy,filter,wrap)`
  earlier pass buffer (output dims) at x+dx,y+dy relative to current output
  pixel;
  `data_u8("name",i)`, `data_f32("name",i)` (LE f32 at byte i*4),
  `data_len("name")` only for data-role inputs.
- Math: abs, min, max, clamp, mix, floor, ceil, round, trunc, fract, sign, sqrt,
  pow, exp, exp2, log, log2, log10, sin, cos, tan, asin, acos, atan, atan2,
  sinh, cosh, tanh, hypot, step, smoothstep, radians, degrees, mod (floor
  modulo). Self-contained WAT helpers; invalid domains finite (log<=0 ->
  -1e30, sqrt<0 -> 0, pow special-cased).
- Noise/RNG: hash1/2/3 -> [0,1); noise1/2/3(x[,y[,z]],seed) smooth value noise
  [0,1); fbm2/fbm3(x,y[,z],seed,octaves) octaves clamped 1..=8; worley2(x,y,seed)
  F1 distance. Deterministic seeded args; no ambient clock/randomness.

Example v3 blur/glow multipass:

```text
output rgba8;
pass blur_h : rgba32f {
  r = 0.0; g = 0.0; b = 0.0; a = 0.0;
  for (let i = -2.0; i <= 2.0; i += 1.0) {
    r += input_r("source", x + i, y, 1.0, 0.0) / 5.0;
    g += input_g("source", x + i, y, 1.0, 0.0) / 5.0;
    b += input_b("source", x + i, y, 1.0, 0.0) / 5.0;
    a += input_a("source", x + i, y, 1.0, 0.0) / 5.0;
  }
}
pass blur_v : rgba32f {
  r = 0.0; g = 0.0; b = 0.0; a = 0.0;
  for (let i = -2.0; i <= 2.0; i += 1.0) {
    r += pass_r("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    g += pass_g("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    b += pass_b("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    a += pass_a("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
  }
}
shader {
  let intensity = param("intensity");
  r = clamp(sample_r(0.0, 0.0) + pass_r("blur_v", 0.0, 0.0, 1.0, 0.0) * intensity, 0.0, 1.0);
  g = clamp(sample_g(0.0, 0.0) + pass_g("blur_v", 0.0, 0.0, 1.0, 0.0) * intensity, 0.0, 1.0);
  b = clamp(sample_b(0.0, 0.0) + pass_b("blur_v", 0.0, 0.0, 1.0, 0.0) * intensity, 0.0, 1.0);
  a = sample_a(0.0, 0.0);
}
```

Two-input transition example (manifest input `"to"` with role `image`; CLI
`--effect-input to=shot2.png`): read the base with `sample_r/g/b/a(0.0,0.0)`
and the second image with `input_r/g/b/a("to", x, y, 1.0, 0.0)`, then
`mix(a, b, param("progress"))`. HDR example: manifest output includes
`rgba32f`, source `output rgba32f;`, write unclamped linear values (for
example `sample_r(0.0,0.0) * gain`).

Audio DSL (v3 manifest `"media":"audio"`): top-level `audio { ... }` block plus
optional `state NAME[SIZE];`, `buffer NAME[SIZE];` and `fn NAME(...)=expr;`;
cannot combine with `output`/`pass`/`shader`. Builtins (f32): `sample` (current input sample),
`out` (writable, defaults to sample), `channel` (0-based), `channels`,
`index` (frame), `frames`, `sample_rate`, `time`, `duration`, and
`input_at(ch, frame)` (interleaved input with bounds checks, 0 outside).
Params/presets, functions, buffers (zeroed once per call), math, hash/noise
and statements work as in image DSL; image-only builtins (`r/g/b/a`, `x/y`,
sampling, passes, frame/fps) are rejected. Example stereo swap:
```text
audio {
  let other = 1.0 - channel;
  out = input_at(other, index);
}
```
Example gain with preset param:
```text
audio {
  out = out * param("gain");
}
```
Manifest example:
```json
{"schema":"ninocut.plugin/v3","id":"com.example.audiogain","name":"Audio Gain","type":"effect","effect":{"name":"Audio Gain","media":"audio","params":[{"name":"gain","type":"float","default":0.5,"min":0.0,"max":4.0}],"presets":[{"name":"loud","params":{"gain":2.0}}]}}
```
The builder routes `"media":"audio"` to the audio compiler and emits
`process_audio`; `--check --json` / build JSON reports `"media":"audio"`
and `state_bytes`. Apply via `audio effect` (above) or render
`--audio-effect-plugin ...`.
Limits: memory 256 MiB, input 64 MiB, output 256 MiB, params 1 MiB, state max
1 MiB, `max_audio_samples` 16,000,000, 8000-192000 Hz, 1-8 channels, fuel
base 200M + 512 per interleaved sample capped at `max_fuel` 2B (override
with v3 `effect.fuel_limit` or `--effect-fuel-limit` in 10000..=16000000000).
Stateful image/audio example (manifest `effect.state_bytes: 4`):
```text
state counter[1];

shader {
  let v = counter[0];
  counter[0] = v + 1.0;
  r = sample_r(0.0, 0.0) * (0.5 + 0.5 * v / 60.0);
  g = sample_g(0.0, 0.0) * (0.5 + 0.5 * v / 60.0);
  b = sample_b(0.0, 0.0) * (0.5 + 0.5 * v / 60.0);
  a = sample_a(0.0, 0.0);
}
```
```text
state accum[1];

audio {
  let previous = accum[0];
  accum[0] = previous + sample * 0.5;
  out = sample + previous * 0.25;
}
```

Legacy v2 DSL (for `ninocut.plugin/v2`): exactly one `shader { ... }`, max
1024 statements/128 locals, float-only expressions, statements `let`/assign to
locals or `r,g,b,a`, builtins `r,g,b,a,x,y,width,height`, `param("name")`
(LE f32 at offset 4*i, default fallback), `sample_r/g/b/a(dx,dy)` nearest clamp
on original input, functions `abs,min,max,clamp,mix,floor,ceil,round,sqrt`,
ternary for conditions; no loops/functions/branches.

### Local test loop

```pwsh
.\Build.exe --dir . --check --json
.\Build.exe --dir . --json
ninocut plugin install . --version 1.0.0 --json
ninocut plugin list --json
ninocut --get-skills --dir .\skills --json   # includes enabled plugin skills
# create/start a session first: ninocut session start --folder <DIR> --json
ninocut render start project.json --output out.png --frame 0 `
  --effect-plugin com.example.glow --effect-preset soft `
  --effect-params '{"intensity":1.2}' `
  --session-id <ID> --json
```

### Publishing a release

Single-effect plugin:

1. Push `marketplace.json`, `README.md`, `effect.ncut` (and listed skill
   files) to the default branch of a clearly named GitHub repo.
2. Add topic `NinoCut-marketplace` (e.g.
   `gh repo edit OWNER/REPO --add-topic NinoCut-marketplace`).
3. Build the plugin (builder outputs `plugin.wasm` and `plugin.ncx`), tag
   `vX.Y.Z`, push the tag, and create a GitHub Release attaching
   `plugin.ncx` (preferred; safe `<id>.ncx` also accepted) or legacy
   `plugin.wasm`, e.g.
   `gh release create v1.0.0 plugin.ncx --title "..." --notes "..."`.

Multi-effect suite (for example official `theMikudev/NinoCut-MainFX`):

1. Push root suite `marketplace.json`, root `README.md`, and each plugin
   project directory `plugins/<slug>/{marketplace.json,README.md,effect.ncut}`
   plus any listed skills; set optional suite entry `path` when a project
   directory is not the default.
2. Add both topics:
   `gh repo edit OWNER/REPO --add-topic NinoCut-marketplace --add-topic NinoCut-suite`.
3. Build each plugin with the SDK builder separately
   (`Build.exe --dir plugins/<slug> --out dist/<asset>`) and create tag
   `vX.Y.Z`; attach one GitHub Release asset per suite entry using the exact
   declared `asset` names (safe `.wasm` or `.ncx`, or safe default
   `<id>.wasm`; rename the builder's `plugin.ncx` to a declared `.ncx`
   name), e.g.
   `gh release create v1.0.0 dist/glow.wasm dist/brightness.wasm --title "..." --notes "..."`.
4. The NinoCut index workflow rebuilds `marketplace.json` hourly from topic
   `NinoCut-marketplace` (search API 100/page, >=6s spacing, max 10
   pages/1000 repos, complete rebuild per run), sets `suite: true` from topic
   `NinoCut-suite`, and sets `official: true` only for canonical
   `https://github.com/theMikudev/NinoCut-MainFX`. Do not edit the central
   index manually.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `missing required file marketplace.json` / `effect.ncut` | Put required files at `--dir` root with exact names. |
| `missing required README.md (or readme.md)` | Add a README file at project root. |
| `invalid_metadata` schema/type/id/params | Use `ninocut.plugin/v3` (or legacy v2), `type:"effect"`, valid id (1–128 ASCII `[A-Za-z0-9._:-]`, no `..`), valid typed defaults/bounds/options/skills. |
| `invalid_dsl` with line/column | Fix reported location: missing `;`/`}`, `=` vs `==`, single `&`/`|`, unterminated comment/string, or wrong DSL version for manifest schema. |
| unknown parameter/function | Declare param under `effect.params`; check function exists in v3 (full math/noise/sample/pass/data set) or legacy v2 builtins. |
| bool assignment/ternary error | Legacy v2 keeps bools only in ternary conditions; v3 `let` infers Float/Bool and ternary branches must match types. |
| transparent pixel errors | Input RGB is premultiplied-alpha; v2 normalized 0..1, v3 rgba32f unclamped linear. |
| keyframes rejected | Only animatable scalar/int/bool/enum/color/vec2/vec3/vec4 accept keyframes; complex params and `animatable:false` reject them; frames strictly increasing non-negative u64. |
| `--effect-input` rejected | Name must match a declared `effect.inputs` entry; image roles first frame RGBA8; data roles raw bytes <=16 MiB; prev/next auto-supplied from sequence. |
| plugin skills missing from `--get-skills` | Plugin must be enabled, v3 manifest `skills` must list `SKILL.md` or `skills/<slug>/SKILL.md` files that installed successfully; output unchanged (`written:9, skills:8`) when none. |
| no versions / install fails | Tag must be `vX.Y.Z` (valid semver); single releases need `plugin.ncx`, safe `<id>.ncx`, or `plugin.wasm`; suite releases need at least one suite asset (`.wasm`/`.ncx`); repo needs topic; refresh index. |
| suite install says `--plugin` required/unknown | Suite repositories require `plugin marketplace-install <target> --plugin ID`; list ids from `marketplace-info <target> --json` `suite_metadata.plugins[].id`. Single-effect repos reject `--plugin`. |
| `plugin.marketplace.suite_not_indexed` | Suites need topics `NinoCut-suite` and `NinoCut-marketplace`; refresh the cached index after adding topics. |
| suite release missing asset | Chosen tag lacks the suite entry's `.wasm`/`.ncx` asset; attach it, pick a containing tag, or use `latest` on update to pick the newest release containing it. |
| want official effects (glow, drop shadow, ...) | Not bundled. Run `ninocut plugin install-official --dry-run --json` for counts/size, then `ninocut plugin install-official --json`, or install one via `plugin marketplace-install NinoCut-MainFX --plugin ID`. |
| params JSON rejected | Use declared typed names/values, keyframes for animatable params, a declared preset, or legacy hex blob. |
| `plugin.fuel_exhausted` during render | Use `render start --dry-run --json` (`plugin_fuel`) to inspect bounded per-call budgets, then raise the ceiling if intended with v3 `effect.fuel_limit` or `--effect-fuel-limit U64` (10000..=16000000000; CLI > manifest > default 2B). Reduce node region/padding/scale/blur or use built-in `node effect add --type blur`; FX plugin efficiency issues go to the dedicated `theMikudev/NinoCut-MainFX` repository. |

## Hard rules

- Never add native DLL loading, Web/JS plugin runtimes, plugin permissions/
  capabilities, non-effect plugin kinds, Ed25519 trust keys, or marketplace
  publishing; never bypass the WASM sandbox. Suites contain only effect-only
  WASM plugins and still require declared safe `.wasm`/`.ncx` `asset`
  basenames, optional safe relative `path`, and topics `NinoCut-marketplace`
  and `NinoCut-suite`.
- Never claim official effect plugins are bundled; they must be installed with
  `plugin install-official`, the installer prompt, or individual marketplace
  install. `plugin install-official` and marketplace commands are the only
  plugin network paths and remain explicit.
- Check reported repository, tag, version, and checksum on install/update; treat
  plugin metadata, skills, WASM, and archives as untrusted input. Do not install
  unreviewed plugins or invent successful builds. Publish/tag only when the user
  asks.
