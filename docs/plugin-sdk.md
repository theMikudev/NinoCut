# Plugin runtime and marketplace CLI reference

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Each plugin
provides exactly one effect and is validated and executed by NinoCut's
sandboxed `wasmtime` host. Two manifest/ABI generations are supported:

- **`ninocut.plugin/v2` (legacy, ABI `ninocut.effect/v1`)**: float-only
  parameters, one RGBA8 input, one RGBA8 output of the same dimensions,
  straight-line per-pixel shader, `process` export.
- **`ninocut.plugin/v3` (rich, ABI `ninocut.effect/v2`)**: typed and
  animatable parameters, presets, extra named inputs, output formats and
  custom dimensions, optional persistent per-instance state
  (`effect.state_bytes`), plugin-shipped `SKILL.md` skills, and the rich
  `.ncut` DSL compiled to `process_v2`. v3 manifests may instead select
  `effect.media = "audio"`, which uses ABI `ninocut.audio-effect/v1` and
  the `process_audio` export (see below); `effect.media` defaults to
  `"image"` when omitted and v2 manifests remain image-only and state-free.

Both generations ship a compiled `plugin.wasm` release asset. Multiple effect
plugins may also be distributed from one multi-effect suite repository using
root schema `ninocut.plugin-suite/v1` (the official suite is
<https://github.com/theMikudev/NinoCut-MainFX>). Native DLLs, web/JS plugins,
broad plugin capabilities, permission grants, signed file indexes, and Ed25519
trust keys are not supported.

> **Official effect plugins are not bundled with NinoCut.** Effects such as
> glow, deep glow, and drop shadow, and the rest of the roughly 1,100-effect
> official MainFX suite, must be installed explicitly:
> `ninocut plugin install-official --json` (use `--dry-run` first to see
> plugin counts and download size).
>
> Built-in `node effect` types `blur`/`shadow`/`color_adjust`/`glow` are
> **HTML/CSS parse effects** (`Effect::source() == "html_parse"`, CLI effect
> payloads include `"source": "html_parse"`). They are internal renderer
> primitives for HTML/CSS parsing and parity, not official plugin effects.

For creating, compiling, and publishing a plugin with the SDK and `.ncut`
effect DSL, see [`docs/plugin-development.md`](plugin-development.md) and the
SDK in [`sdk/`](../sdk/README.md).

## Metadata schema `ninocut.plugin/v2` (legacy)

JSON Schema: [`schemas/plugin-manifest.schema.json`](../schemas/plugin-manifest.schema.json).

Required fields: `schema` (`"ninocut.plugin/v2"`), `id` (NinoCut node id),
`name`, `type` (must be `"effect"`), and exactly one `effect` object with a
non-empty `name`. Optional: `description`, `author`, `license`, and
`effect.params` / `effect.description`.

Each parameter has `name` matching `[A-Za-z_][A-Za-z0-9_]*`, `type`
(`"float"`), finite `default`, optional finite `min`/`max` with
`min <= default <= max`, and optional `description`. At most 64 parameters;
names must be unique. Unknown fields and old `ninocut.plugin/v1` shapes
(`version`, `api_version`, `capabilities`, `permissions`, `entrypoints`,
`checksum`, `signature`) are rejected.

## Metadata schema `ninocut.plugin/v3` (rich)

JSON Schema:
[`schemas/plugin-manifest-v3.schema.json`](../schemas/plugin-manifest-v3.schema.json).

Required top-level fields are the same as v2 with `schema` equal to
`"ninocut.plugin/v3"`: `id`, `name`, `type` (`"effect"`), and `effect`.
Optional top-level fields: `description`, `author`, `license`, and
`skills` (array of plugin-shipped skill paths, max 16). Unknown fields are
rejected.

`effect` is one object with required non-empty `name` and optional
`description`, `media`, `state_bytes`, `params`, `inputs`, `output`,
and `presets`.
`effect.media` is optional and defaults to `"image"`; allowed values are
`"image"` and `"audio"` (unknown values are rejected; legacy v2 is always
image and rejects audio). An image v3 manifest selects the rich ABI
`ninocut.effect/v2` and requires the `process_v2` export; an audio v3
manifest selects ABI `ninocut.audio-effect/v1`, requires `process_audio`,
must omit or leave empty `effect.inputs`, and ignores `effect.output`.
v2 manifests keep ABI `ninocut.effect/v1` and `process`.
`effect.state_bytes` is optional (default `0`, maximum `1048576` / 1 MiB)
and is allowed for v3 image and audio manifests; it declares the persistent
per-instance state buffer size in bytes. Legacy v2 manifests reject non-zero
`effect.state_bytes` (and unknown fields). `effect.fuel_limit` is optional
for v3 (unsigned integer `10000..=16000000000`, overriding the default 2B
per-call fuel ceiling; CLI `--effect-fuel-limit` has precedence); legacy v2
rejects it. See "Persistent plugin state"
below and `docs/plugin-development.md` for the DSL `state` declaration.

### Parameters (max 256, declaration order)

Each parameter has:

- `name`: identifier `[A-Za-z_][A-Za-z0-9_]*`, unique within the effect.
- `type`: one of the 13 types below.
- `default`: required, type-checked value.
- Optional metadata: `description`, `label`, `group`, `unit`, `ui`,
  `animatable` (boolean, default `true`), `options` (enum only: 1..=64
  unique non-empty strings), `min`/`max` (float/int only: finite f32 with
  `min <= default <= max`).

`default` values and type rules:

| Type | Default / value shape | Binary size (bytes) |
| --- | --- | --- |
| `float` | finite JSON number in f32 range | 4 (f32) |
| `int` | integer in i32 range | 4 (i32) |
| `bool` | JSON boolean | 4 (u32 0/1) |
| `enum` | string present in `options` | 4 (u32 option index) |
| `color` | `"#rrggbb"` / `"#rrggbbaa"` or 3-4 finite numbers (RGB or RGBA) | 16 (4 x f32) |
| `vec2` | array of 2 finite numbers | 8 (2 x f32) |
| `vec3` | array of 3 finite numbers | 12 (3 x f32) |
| `vec4` | array of 4 finite numbers | 16 (4 x f32) |
| `curve` | 2..=16 `[x, y]` finite pairs, non-decreasing x | 132 (u32 count + 16 x (f32 x, f32 y)) |
| `gradient` | 2..=8 `{"position": 0..=1, "color": <color>}` objects, non-decreasing positions | 164 (u32 count + 8 x (f32 pos, r, g, b, a)) |
| `lut` | `"identity"` or 2..=64 colors (expanded linearly to 64 RGBA entries) | 1024 (64 x (f32 r, g, b, a)) |
| `matrix` | 16 finite numbers or 4x4 nested arrays (row-major) | 64 (16 x f32) |
| `path` | 0..=64 `[x, y]` finite pairs | 516 (u32 count + 64 x (f32 x, f32 y)) |

### Binary parameter blob (ABI v2)

Parameters are packed in declaration order, little-endian. Sizes are listed in
the table above. Unfilled tail entries for `curve`, `gradient`, `lut`, and
`path` are zero. The parameter blob limit is 1 MiB. The builder embeds
declared defaults and offsets into `plugin.wasm`; changing defaults or the
parameter declaration order requires rebuilding the plugin.

### JSON overrides, presets, and animation

The CLI accepts typed JSON values in `--effect-params` and `--effect-preset`
(name) applies a declared preset first; `--effect-params` overrides then
apply on top. Accepted JSON forms include:

- enums as option string or option index;
- colors and vectors as arrays or component objects (`x`/`y`/`z`/`w`);
- gradients as `{"position", "color"}` objects or `[position, color]` pairs;
- LUTs as `"identity"` or a color array.
- `--effect-params` hex bytes remain accepted as a raw packed blob.

Unknown parameter names, unknown options/keys, and invalid types return typed
errors. Library API:

```rust
PluginManifest::compile_params(&self, raw_json, preset: Option<&str>) -> PluginResult<EffectParams>
EffectParams::bytes_at(&self, frame: u64) -> Vec<u8>
EffectParams::is_animated(&self) -> bool
```

Static `encode_params_json` remains available (frame 0), and
`default_params_bytes()` returns the full default blob.

Any animatable parameter accepts an animation object:

```json
{"keyframes":[{"frame":0,"value":0},{"frame":30,"value":1}],"interpolation":"linear"}
```

Keyframes apply to `float`, `int`, `bool`, `enum`, `color`, `vec2`,
`vec3`, and `vec4`; frames are strictly increasing non-negative u64 values.
Interpolation is `linear` (default), `step`, or `ease` (smoothstep). Int
values are rounded; bool and enum use step semantics; color/vector components
interpolate componentwise. Bounds are checked on every keyframe value. Complex
parameter types (`curve`, `gradient`, `lut`, `matrix`, `path`) reject
keyframes, and non-animatable parameters reject keyframes.

### Inputs and output

`effect.inputs` is optional (max 16, declaration order). Each input has
`name` (identifier, unique, must not be `"source"`), `role`, optional
`required` (default false), and optional `description`. Roles are
`image`, `matte`, `map`, `background`, `previous_frame`, `next_frame`,
and `data`; at most one `previous_frame` and one `next_frame` may be
declared. Implicit input 0 is `source` (role source, RGBA8). Source and image
roles are premultiplied RGBA8; `data` inputs are raw bytes.

At render time, `render start --effect-input NAME=PATH` (repeatable) supplies
extra inputs. Image-role inputs decode the first frame as RGBA8; `data`-role
inputs pass raw file bytes (bounded 16 MiB). `previous_frame`/`next_frame`
inputs are automatically supplied from the render sequence by the CLI when
declared and not manually provided.

`effect.output` is optional:

- `formats`: non-empty subset of `rgba8`, `rgba32f` (default
  `["rgba8"]`); it must include every output format selected by the DSL
  declaration.
- `dimensions`: `"same"` (default) or `"custom"`. A v3 image plugin
  that uses an `output { format; width; height; offset_x; offset_y; }`
  block with non-default width/height/offset expressions must declare
  `"dimensions": "custom"` (including the chosen format in `formats`).
  The SDK builder rejects custom expressions under a `"same"` manifest with
  `invalid_dsl` diagnostics mentioning dimensions/custom; legacy
  `output rgba8;` / `output rgba32f;` declarations work with either mode.
  See `docs/plugin-development.md` for output dimension/bounds DSL
  semantics.

The host validates the guest result descriptor format, dimensions, and bounds
against this declaration and the host limits (`max_dimension`,
`max_output_bytes`, width*height overflow). A `"same"` manifest rejects
any output dimensions other than the source dimensions; a `"custom"`
manifest accepts the descriptor width/height and exposes the signed pixel
origin as `EffectOutput.bounds: Option<(i32, i32)>` (`bounds_x`,
`bounds_y`). RGBA32F results are linear premultiplied; the host converts
them to sRGB premultiplied RGBA8 for `EffectOutput.rgba` and exposes raw
float pixels in `EffectOutput.linear_rgba` with `format`/`color_space`
fields.

### Skills shipped by plugins

Top-level `skills` is an optional array (max 16) of safe repo/plugin-relative
paths. Each entry is exactly `SKILL.md` or
`skills/<slug>/SKILL.md`, where `slug` matches `[a-z0-9][a-z0-9-]*`. Paths
must be relative without `..`, backslashes, or absolute prefixes. Each file
must be non-empty UTF-8, at most 256 KiB, with total size at most 1 MiB.

For suite plugins, skill paths are relative to the plugin project directory
(see suite entry `path` below). The SDK builder validates that every listed
skill file exists. Local and marketplace installs copy the listed skill files
into the installed plugin directory and record `skills` in `installed.json`
(omitted when empty).

`ninocut --get-skills --dir PATH` continues to write the 8 bundled skills plus
`README.md`, then additionally writes enabled installed plugin skills as
`skills/plugin-<safe-id>/SKILL.md` (root skill) or
`skills/plugin-<safe-id>-<slug>/SKILL.md`, reports them in the JSON
`skills`/`files` arrays, and increments `written`. With no enabled plugin
skills the output is unchanged (`written: 9`, `skills: 8`). Disabled plugins
contribute no skills.

## Suite metadata schema (`ninocut.plugin-suite/v1`)

JSON Schema:
[`schemas/plugin-suite.schema.json`](../schemas/plugin-suite.schema.json).

A suite repository root `marketplace.json` has `schema`
(`"ninocut.plugin-suite/v1"`), non-empty `name`, optional
`description`/`author`/`license`, and a non-empty `plugins` array (max
256) in deterministic order. Each entry has:

- `manifest`: required full `ninocut.plugin/v2` **or**
  `ninocut.plugin/v3` effect manifest. Nested manifests follow every rule of
  their schema version; old/non-effect manifests and unknown fields are
  rejected.
- `asset`: optional safe release asset basename ending in `.wasm` or
  native `.ncx` (safe ASCII `[A-Za-z0-9_-][A-Za-z0-9._-]*` ending in
  `.wasm` or `.ncx`, max 128 bytes, no path separators or `..`). Omitted
  `asset` defaults to `<id>.wasm` when that name is safe; otherwise an
  explicit safe `asset` is required.
- `path`: optional safe relative plugin project directory within the suite
  repository (for example `plugins/glow`), max 256 bytes, default `""`.
  Relative paths without `..`, backslashes, or absolute prefixes are
  accepted; it prefixes raw GitHub fetches of the plugin's project files.

Nested manifests keep all effect-only rules; plugin ids and resolved asset
names must be unique (asset uniqueness is case-insensitive). Unknown fields and
schemas are rejected.

The official suite repository layout is `marketplace.json` plus
`plugins/<slug>/{marketplace.json,README.md,effect.ncut}` (plus any optional
`SKILL.md` files listed in the plugin manifest); releases use tags `vX.Y.Z`
with one asset per suite plugin named by its `asset` entry. The repository
needs GitHub topics `NinoCut-marketplace` and `NinoCut-suite`; suite
metadata is accepted by clients only when the cached index entry has
`suite: true`. v3 suite plugins are installed from the suite manifest with
their own asset, exactly like v2 suite plugins.

## WebAssembly ABI `ninocut.effect/v1` (legacy v2 plugins)

Installed plugins store `marketplace.json`, `plugin.wasm`, `installed.json`,
and an optional `README.md` under `<plugin-root>/plugins/<id>/`. The fixed
entrypoint is `plugin.wasm`; there is no configurable path and no permission
grant list. Installed `marketplace.json` always contains the individual effect
manifest (`ninocut.plugin/v2` or `ninocut.plugin/v3`) even when installed
from a suite.

The sandboxed `wasmtime` host exposes no WASI, networking, filesystem, process,
clock, or randomness APIs. Only `env.ninocut_trace(level: i32, value: i32)` may
be imported. Required v1 exports: `memory`, `alloc(len: u32) -> u32`,
`dealloc(ptr: u32, len: u32)`, and
`process(in_ptr, in_len, width, height, params_ptr, params_len) -> descriptor_ptr`.

`process` returns a 20-byte little-endian result descriptor:
`status` (0 = success), `out_ptr`, `out_len`, `width`, `height`.
Output length must be `width * height * 4` (RGBA8, premultiplied, row-major).
Limits cover module size (16 MiB), memory, table, input/output, parameters,
dimensions, stack, trace entries, and a deterministic bounded per-call fuel
budget (base plus per-pixel scaling capped by `max_fuel`, optionally
overridden by v3 `effect.fuel_limit` / CLI `--effect-fuel-limit`; see
"Host API and limits" below).

Allocation and deallocation are stack-ordered. The host allocates the input and
optional parameter buffers through `alloc`; the guest allocates its output
buffer after them. After copying the output into host memory, the host calls
`dealloc` in reverse allocation order: **output, parameters, input**. A
deterministic stack/bump allocator can therefore reclaim every buffer between
frames.

## WebAssembly ABI `ninocut.effect/v2` (rich v3 plugins)

v3 manifests require exports `memory`, `alloc`, `dealloc`, and
`process_v2(ctx_ptr: u32) -> u32`. A v3 module without `process_v2` (or a v2
module without `process`) is rejected with `plugin.abi`. No WASI/imports
are allowed except optional `env.ninocut_trace`.

### Frame context (96 bytes, little-endian)

| Offset | Field |
| --- | --- |
| 0 | u32 version = 2 |
| 4 | u32 flags = 0 |
| 8 | u32 width |
| 12 | u32 height |
| 16 | u64 frame_index |
| 24 | f64 time_seconds |
| 32 | f64 duration_seconds |
| 40 | u32 fps_num |
| 44 | u32 fps_den |
| 48 | u32 params_ptr |
| 52 | u32 params_len |
| 56 | u32 input_count |
| 60 | u32 inputs_ptr |
| 64 | u32 state_ptr (0 when `effect.state_bytes == 0`) |
| 68 | u32 state_len in bytes (= `state_bytes`; 0 when state-free) |
| 72 | u32 state_flags (bit 0 `fresh_zero` = 1 on the first run after load/reset, 0 otherwise; 0 when state-free) |
| 76..96 | reserved, zero |

When `effect.state_bytes == 0` all fields at offsets 64..96 are zero.

### Input descriptors (32 bytes each)

Inputs are ordered source first, then manifest inputs in declaration order.

| Offset | Field |
| --- | --- |
| 0 | u32 data_ptr |
| 4 | u32 data_len |
| 8 | u32 width |
| 12 | u32 height |
| 16 | u32 format (0 = RGBA8 premultiplied, 0xFFFFFFFF = raw data) |
| 20 | u32 role (0 source, 1 image, 2 matte, 3 map, 4 background, 5 previous_frame, 6 next_frame, 7 data) |
| 24 | u32 flags (bit 0 = available) |
| 28 | reserved |

Optional missing inputs have `flags = 0` and `ptr = len = 0`.

The v3 image DSL queries these descriptors with `input_available("name")`
(Bool), `input_width("name")` (f32), and `input_height("name")` (f32).
`"name"` is `"source"` or a declared manifest input name. Unavailable
inputs, data-role inputs (format `0xFFFFFFFF`), and missing optional inputs
return false/0/0 deterministically; the source input is always available with
the context width/height.

### Result descriptor (40 bytes, guest offset returned by `process_v2`)

| Offset | Field |
| --- | --- |
| 0 | u32 status (0 = ok) |
| 4 | u32 out_ptr |
| 8 | u32 out_len |
| 12 | u32 out_width |
| 16 | u32 out_height |
| 20 | u32 out_format (0 = RGBA8 premultiplied display/sRGB, 1 = RGBA32F linear premultiplied) |
| 24 | i32 bounds_x |
| 28 | i32 bounds_y |
| 32 | u32 color_space (format 0 -> 0 = display sRGB, format 1 -> 1 = linear_srgb) |
| 36 | reserved |

The host validates output length, limits, formats/dimensions against the
manifest, overflow checks, and finite floats; RGBA32F linear premultiplied
output is converted to sRGB premultiplied RGBA8 for `EffectOutput.rgba` and
raw float pixels are exposed in `EffectOutput.linear_rgba`
(`format`/`color_space` fields). Custom-dimension output descriptors expose
their width/height and signed bounds origin (`bounds_x`, `bounds_y`) in
`EffectOutput.width`, `height`, and `bounds: Some((bounds_x, bounds_y))`.

### Persistent state (v3 image and audio)

A v3 manifest with `effect.state_bytes > 0` gets one mutable state buffer
of exactly that size (max 1 MiB) per `WasmEffect` instance. The host
zero-initializes it on load, writes it into a guest `alloc` buffer before the
call, and reads it back after the call. The buffer is deterministic and
retained after `run_v2`/`run_audio` calls whose guest result is status 0; it
is not shared between instances. The host API exposes `WasmEffect::state_len()` and
`WasmEffect::reset_state(&mut self)`, which zeroes the buffer and marks the
next call fresh. The guest may mutate the state bytes in place for the whole
call. Context fields at offsets 64/68/72 are `state_ptr`, `state_len`, and
`state_flags` (bit 0 `fresh_zero` = 1 on the first run after load or reset,
0 otherwise); all three are zero when `state_bytes == 0`.

Allocation order for v2 image calls with state: context, params (if any),
source, extra inputs in manifest order, state (if `state_bytes > 0`); the
guest allocates its output after these buffers. The host frees output, state,
extra inputs in reverse manifest order, source, params, context. For audio
calls the order is context, params (if any), input bytes, state (if
`state_bytes > 0`), guest output; the host frees output, state, input,
params, context.

State bytes are read back and retained after a guest call returns
`status == 0` (before host output validation). A non-zero guest status,
descriptor/state read failure, or trap leaves the previous state bytes
unchanged; a trap or panic still poisons the instance. A call that returns
from the guest entrypoint with a non-zero status still clears the fresh flag.
Callers that need temporal state render frames sequentially with one instance;
a single-frame or random-frame call starts from fresh zero state. The CLI
already applies post-render `--effect-plugin` calls sequentially in frame
order (including `--split`, where the effect runs once in the parent). Node
plugin effects cache one instance per `(plugin, node, effect)` for sequential
frames within one render/capture/export invocation (their sampled params are
compiled per frame without resetting that state), and `--split` workers are
separate `capture` processes that start fresh state in each chunk.

### Host API and limits

```rust
pub struct EffectFrameContext { frame_index: u64, fps_num: u32, fps_den: u32, duration_frames: u64 }
pub enum EffectNamedInputData<'a> { Rgba8 { width: u32, height: u32, rgba: &'a [u8] }, RawBytes(&'a [u8]) }
pub struct EffectNamedInput<'a> { name: &'a str, data: EffectNamedInputData<'a> }
pub struct EffectInputV2<'a> { width, height, rgba, params, context, inputs: &'a [EffectNamedInput<'a>] }
pub fn WasmEffect::state_len(&self) -> usize
pub fn WasmEffect::reset_state(&mut self)
```

`EffectOutput` exposes `width`, `height`, `rgba`, `fuel_used`,
`format`, `color_space`, `linear_rgba`, and
`bounds: Option<(i32, i32)>`.

Allocation order for v2: context, params (if any), source, extra inputs in
manifest order, state (if `state_bytes > 0`); output is allocated by the
guest. The host frees output, state, extra inputs in reverse order, source,
params, context.

Default limits: memory 256 MiB, input 64 MiB, total inputs 256 MiB, output
256 MiB, params 1 MiB, max inputs 16, max dimension 16384, state manifest
max 1 MiB. Fuel is deterministic and bounded per invocation:
`EffectLimits::fuel` (base, default 200,000,000) plus scaling clamped to
`max_fuel` (default 2,000,000,000; must be >= `fuel`). Image invocations
(`process`/`process_v2`) get
`min(max_fuel, fuel + width * height * fuel_per_pixel)` with
`fuel_per_pixel` default 1024 (source pixel count; 0 disables scaling);
audio invocations (`process_audio`) get
`min(max_fuel, fuel + samples * fuel_per_audio_sample)` where `samples`
is the interleaved sample count and `fuel_per_audio_sample` default 512
(0 disables scaling). Arithmetic saturates and `max_fuel` is the hard upper
bound, so huge inputs cannot demand unbounded fuel. The budget is scaled per
invocation, not a fixed 200M cap: 960x540 (518,400 px) gets
`200,000,000 + 518,400 * 1024 = 730,841,600` and 1920x1080 is capped at
`2,000,000,000`; older v1.7.0 builds enforced a fixed `200,000,000` base
without scaling. Explicit bounded overrides: v3 manifests may declare
optional `effect.fuel_limit` (integer 10000..=16000000000; v2 rejects it)
and plugin-executing CLI commands accept `--effect-fuel-limit U64` (same
range; precedence CLI > manifest > default). The resolved limit becomes
`EffectLimits::max_fuel`; values below the default base lower the base too
so the effective budget equals the limit, with scaling factors unchanged;
invalid values are typed (`plugin.invalid`/`invalid_argument`).
`EffectLimits::with_fuel_limit` applies the same rule. `render start
--dry-run --json` reports `plugin_fuel` per plugin (`base_fuel`,
`fuel_per_pixel`/`fuel_per_audio_sample`, `max_fuel`, `fuel_limit_source`,
`estimated_per_call_fuel`, `basis`, `certainty`, `note`): post-effect budgets
use render target dimensions, audio budgets use explicit WAV sample counts
(null for timeline audio not mixed at dry-run), and node effects use static
`node_world_bounds` + padding estimates marked null/`unknown` for animation,
precomp-scoped, or non-visible nodes. Estimates are bounded per-call caps,
not predicted `fuel_used`, and node static estimates can differ from the
per-frame scratch region. `EffectLimits` also has
`max_total_input_bytes` and `max_inputs`; existing fields keep their names
and defaults. `fuel_used` reports deterministic consumed fuel and
`HostError::FuelExhausted { plugin, fuel }` reports the effective per-call
budget. v1 uses the same bounded fuel formula; other v1 behavior is
unchanged. For node plugin-effect attachments the source dimensions are the
node's padded scratch region at that frame (animated content bounds +
`--padding`, clipped to the render target), so animated scale changes the
per-pixel scaling; CLI dry-run validates attachments and reports static
estimates without executing frames, and exhaustion surfaces as a
render-time `invalid_argument` (exit 2) error reporting host code
`plugin.fuel_exhausted`.

## WebAssembly ABI `ninocut.audio-effect/v1` (v3 audio plugins)

Audio plugins are v3 manifests with `effect.media = "audio"` and require
`memory`, `alloc`, `dealloc`, and
`process_audio(ctx_ptr: u32) -> u32` exports. No WASI/imports are allowed
except optional `env.ninocut_trace`; an audio v3 manifest without
`process_audio` is rejected with `plugin.abi`. Audio inputs are interleaved
f32 PCM `[frame * channels + channel]`; one call processes the whole buffer.

### Audio context (96 bytes, little-endian)

| Offset | Field |
| --- | --- |
| 0 | u32 version = 1 |
| 4 | u32 flags = 0 |
| 8 | u32 sample_rate (8000..=192000) |
| 12 | u32 channels (1..=8) |
| 16 | u32 frames |
| 20 | u32 params_ptr |
| 24 | u32 params_len |
| 28 | u32 in_ptr |
| 32 | u32 in_len_bytes (= frames * channels * 4) |
| 36..64 | reserved, zero |
| 64 | u32 state_ptr (0 when `effect.state_bytes == 0`) |
| 68 | u32 state_len in bytes (= `state_bytes`; 0 when state-free) |
| 72 | u32 state_flags (bit 0 `fresh_zero` = 1 on the first run after load/reset, 0 otherwise; 0 when state-free) |
| 76..96 | reserved, zero |

When `effect.state_bytes == 0` all fields at offsets 64..96 are zero.

`params_ptr`/`params_len` are zero when there are no parameters; otherwise
they point to the typed v3 parameter blob (same encoding as image ABI v2, max
1 MiB). The CLI compiles presets plus `--effect-params` JSON and uses frame 0
for one-shot audio invocation.

### Audio result descriptor (32 bytes, guest offset returned by `process_audio`)

| Offset | Field |
| --- | --- |
| 0 | u32 status (0 = ok) |
| 4 | u32 out_ptr |
| 8 | u32 out_len |
| 12 | u32 out_channels |
| 16 | u32 out_frames |
| 20 | u32 format (0 = interleaved f32) |
| 24 | reserved, zero |
| 28 | reserved, zero |

The host validates `out_channels == channels`, `out_frames == frames`,
`out_len == frames * channels * 4`, `format == 0`, output limits, and finite
f32 samples (non-finite output is `plugin.abi`). Allocation order is context,
params (if any), input bytes, state (if `effect.state_bytes > 0`), then the
guest output; after copying output the host frees output, state, input,
params, and context in reverse order. Audio plugins may declare persistent
state exactly like image plugins (see "Persistent state" above).

### Host API and limits

```rust
pub enum EffectMedia { Image, Audio }
pub struct AudioEffectInput<'a> { sample_rate: u32, channels: u32, interleaved: &'a [f32], params: &'a [u8] }
pub struct AudioEffectOutput { sample_rate: u32, channels: u32, frames: u32, interleaved: Vec<f32>, fuel_used: u64 }
pub fn WasmEffect::media(&self) -> EffectMedia
pub fn WasmEffect::run_audio(&mut self, input: &AudioEffectInput<'_>) -> Result<AudioEffectOutput, HostError>
pub fn WasmEffect::state_len(&self) -> usize
pub fn WasmEffect::reset_state(&mut self)
```

`EffectLimits` adds `max_audio_samples` (interleaved samples, default
16,000,000, valid 1..=64,000,000); the default byte limits remain input 64 MiB,
output 256 MiB, params 1 MiB, plus memory/table/stack/fuel budgets. Audio
calls use the bounded sample-scaled fuel formula above
(`fuel + samples * fuel_per_audio_sample`, clamped to `max_fuel`);
`fuel_used` reports consumption and `FuelExhausted.fuel` the effective
budget. Wrong media or entrypoint returns typed `HostError::WrongMedia`
(`plugin.wrong_media`) or `Abi` (`plugin.abi`). Calling `run`/`run_v2` on
an audio plugin or `run_audio` on an image plugin is rejected without running
the guest.

## CLI commands

Plugin commands are global and do not require `--session-id`. JSON output uses
the normal `--json` envelope. Set `NINOCUT_PLUGIN_ROOT` to isolate the local
registry (default `<install-root>/plugins`). `plugin inspect <file.ncx>`
validates a native `.ncx` package without mutating the registry; see
"Native `.ncx` packages" below.

### Local registry

```pwsh
ninocut plugin list --json
ninocut plugin install .\my-effect --version 1.0.0 --json
ninocut plugin enable com.example.effect --json
ninocut plugin disable com.example.effect --json
ninocut plugin remove com.example.effect --json
```

`plugin install <path>` requires a local directory containing
`marketplace.json` and `plugin.wasm`, or a native `.ncx` package file.
`README.md` (or `readme.md`) is copied when present. For v3 manifests,
listed skill files are validated (bounded: max 256 KiB each, max 1 MiB total,
non-empty UTF-8, safe relative paths) and copied into the installed plugin
directory. `--version` defaults to `0.0.0-local` for directories and is
rejected for `.ncx` packages, whose manifest declares the version. The
registry records `id`, `version`, `tag`, `repository`, optional `asset`
(release asset file name for marketplace/suite installs; omitted for
legacy/local records), BLAKE3 `checksum`, `enabled`, `type: "effect"`,
`effect`, optional v3 `skills` (omitted when empty), and for `.ncx`
installs an optional `package` provenance object. Symlinks, oversized files,
non-regular files, invalid metadata, invalid WASM headers, and traversal ids
are rejected. Install/update/remove are staged and atomic; updates preserve
the enabled state and roll back on failure.

### Native `.ncx` packages

```pwsh
ninocut plugin inspect my-effect.ncx --json
ninocut plugin install my-effect.ncx --json
```

`plugin inspect <file.ncx>` (capability `plugin.inspect`, non-mutating,
global) validates the package without touching the registry and returns the
package format/schema/version/effect_version/tag, package and WASM
size/BLAKE3/SHA-256, embedded manifest/effect metadata, README path, skills,
assets, and sorted file list. `plugin install <file.ncx>` validates and
extracts `marketplace.json` (from the wrapper `plugin`), `plugin.wasm`
(from `effect.wasm`), optional `README.md`, declared skill files, and
recorded `assets/...` into the installed plugin directory atomically;
reinstalling a different `.ncx` for the same plugin id updates atomically
and preserves `enabled`. The installed record stores `version`, tag
`v<version>`, WASM BLAKE3 `checksum`, and `package` =
`{format:"ninocut.ncx/v1", version, effect_version?, checksum (archive
BLAKE3), sha256 (archive SHA-256), assets}`. Installed package skills are
delivered by `--get-skills`; `plugin list --json` exposes paths/provenance
without skill text; `InstalledPlugin::read_asset` provides bounded reads of
recorded `assets/...` files only.

Package format: ZIP archive containing required `manifest.json`
(`ninocut.plugin-package/v1` wrapper; schema
[`schemas/plugin-ncx.schema.json`](../schemas/plugin-ncx.schema.json)) and
`effect.wasm`, optional `README.md`, declared `SKILL.md` /
`skills/<slug>/SKILL.md` files, and `assets/...`. Wrapper fields:
`schema`, `version` (semver), optional `effect_version` (semver, defaults
to `version`), `plugin` (existing `ninocut.plugin/v2` or `v3` manifest),
and optional `effect_wasm` `{size, blake3, sha256}` checksums verified
against the embedded WASM. Limits: max 256 entries, 32 MiB archive/total
uncompressed, 16 MiB WASM, 1 MiB manifest/README, 256 KiB per skill (1 MiB
total), 4 MiB per asset, 8 MiB total assets. Unsafe paths, directory/symlink/
encrypted/duplicate/case-colliding entries, unexpected entries, non-UTF-8
JSON/text, and checksum mismatches are rejected with typed codes
`plugin.package_unsafe`, `plugin.package_limit`,
`plugin.package_incompatible`, `plugin.checksum`, or `plugin.invalid`.

Marketplace releases may ship native `.ncx` packages instead of
`plugin.wasm`. Single-effect repositories select a release asset
deterministically in this order: `plugin.ncx`, then `<id>.ncx` when the
manifest id is a safe asset basename, then legacy `plugin.wasm`. Suite
entries may declare any safe `.wasm` or `.ncx` basename. Marketplace
downloads of `.ncx` assets are bounded to 32 MiB, verified against the
GitHub asset `sha256:` digest when present and BLAKE3, validated with
`NcxPackage`, and installed atomically with `repository` and `asset`
provenance plus package metadata/skills/README/assets. Installed `.ncx`
records keep `package` provenance and support `marketplace-update`.

### Marketplace

The marketplace index lives at `marketplace.json` in `theMikudev/NinoCut`
(`main`) using schema `ninocut.marketplace-index/v1`
([`schemas/plugin-marketplace-index.schema.json`](../schemas/plugin-marketplace-index.schema.json)).
Plugin repositories are discovered from the GitHub topic
`NinoCut-marketplace` by a maintainer workflow. Index entries add optional
booleans `official` and `suite` (omitted when false): `suite` is true when
the repository carries topic `NinoCut-suite` (case-insensitive), and
`official` is true only for the canonical allowlisted official suite
repository <https://github.com/theMikudev/NinoCut-MainFX>. The checked-in
index includes that entry with `name: "NinoCut-MainFX"`, `official: true`,
and `suite: true`. Search output always exposes `official` and `suite`
booleans; info output adds `kind`, `official`, and `suite`.

Marketplace network access happens only while marketplace commands run; there
is no background service. The client lazily keeps the cached main index fresh:
when a cache exists, every marketplace command (`plugin search`,
`marketplace-info`, `marketplace-versions`, `marketplace-install`,
`marketplace-update`, `plugin install-official`, and the installer
official-suite prompt/plan) checks `schedule.json` beside `marketplace.json`
and, once due, compares the GitHub contents API blob `sha` with cached
`meta.json` and downloads the index only when it changed. The schedule follows
the hourly Plugin Marketplace Index workflow
(`.github/workflows/plugin-marketplace.yml`, cron `0 * * * *`): after a
successful check the client queries
`GET {api-base}/repos/{owner}/{repo}/actions/workflows/plugin-marketplace.yml/runs?per_page=1`
for the latest run timestamp, infers the next hourly index run, and allows the
next remote check 30 minutes later (for example a 22:00 run allows the next
check at or after 23:30). If GitHub Actions metadata is unreadable (404, 403,
network, or invalid JSON) or the run is missing/stale, the local fallback
allows the next check at the next UTC top-of-hour plus 30 minutes. The
schedule file is written atomically with schema
`ninocut.marketplace-schedule/v1` and fields `schema`, `repository`,
`ref`, `last_checked_unix`, `next_check_unix`, optional
`latest_run_unix`, and `source` (`github-actions`, `local-fallback`, or
`offline-fallback`). Before the allowed time, marketplace commands make no
index request and use the cache. Automatic freshness-check failures never fail
a cached marketplace operation; with no local cache the existing typed
`plugin.marketplace.not_found` error instructs running
`marketplace-refresh`. Explicit `marketplace-refresh` bypasses the schedule,
always performs a remote contents check, reports failures as typed errors, and
updates `schedule.json` on success. Repository
metadata and suite manifests (`marketplace.json`) are accepted up to a 10 GiB
(`10 * 1024 * 1024 * 1024` bytes) resource limit so large suites such as the
official MainFX suite are not rejected; metadata is still validated as UTF-8
JSON with the schema rules below. Base URLs can be
overridden for tests/mirrors with `NINOCUT_GITHUB_API_BASE` (default
`https://api.github.com`) and `NINOCUT_GITHUB_RAW_BASE` (default
`https://raw.githubusercontent.com`). The cache directory is
`--cache DIR`, else `NINOCUT_PLUGIN_CACHE`, else
`<install-root>/cache/marketplace`.

```pwsh
ninocut plugin marketplace-refresh [--cache DIR] [--repository OWNER/REPO] --json
ninocut plugin search <query> [--cache DIR] --json
ninocut plugin marketplace-info <name-or-repository> [--cache DIR] --json
ninocut plugin marketplace-versions <name-or-repository> [--cache DIR] --json
ninocut plugin marketplace-install <name-or-repository> [--version TAG|latest] [--plugin ID] [--cache DIR] --json
ninocut plugin marketplace-update <plugin-id> [--version TAG|latest] [--cache DIR] --json
```

- `marketplace-refresh` is the explicit immediate check: it bypasses the lazy
  schedule, queries the GitHub contents API for the main index blob `sha`, and
  updates `schedule.json` on success. If cached `meta.json` matches the same
  `sha`, repository, and ref, it reports `unchanged` without downloading the
  index; otherwise it downloads, validates, and atomically writes
  `marketplace.json` and `meta.json`.
- `search` searches the cached index by case-insensitive substring over names
  and repositories, returning `name`, `repository`, `official`, and
  `suite` for each entry. It triggers the lazy freshness check when due and
  makes no index request within the schedule buffer. With no cache it errors and
  instructs running `marketplace-refresh`.
- Selectors accept a plugin name, `OWNER/REPO`, or
  `https://github.com/OWNER/REPO` (official suite name `NinoCut-MainFX`).
  Duplicate names produce an ambiguity error listing candidate repositories.
- `marketplace-info` fetches and validates the repository's root
  `marketplace.json` via
  `{raw-base}/{owner}/{repo}/HEAD/marketplace.json` as either
  `ninocut.plugin/v2`/`v3` or `ninocut.plugin-suite/v1` (other schemas
  rejected). Output keeps `name`, `repository`, `owner`, `repo` and adds
  `kind` (`"effect"` or `"suite"`), `official`, and `suite`. Effect entries
  include `manifest`; suite entries omit `manifest` and include
  `suite_metadata` (`name`, `description`, `author`, `license`,
  `plugins` with `id`, `name`, `effect`, `params`, `asset`, and optional
  `path`). A suite
  `marketplace.json` is accepted only when the cached index entry has
  `suite: true`; otherwise a typed `plugin.marketplace.suite_not_indexed`
  error names the required GitHub topics `NinoCut-suite` and
  `NinoCut-marketplace` and suggests refreshing the index.
- `marketplace-versions` reads GitHub Releases, ignores drafts and tags not
  matching `^v<semver>$`, sorts by semantic version descending, and marks the
  highest stable release as `latest` (or the highest prerelease when no stable
  release exists). Single-effect repositories list releases containing at least
  one of `plugin.ncx`, safe `<id>.ncx`, or legacy `plugin.wasm`; suite
  repositories list releases containing at least one resolved suite asset
  (`.wasm` or `.ncx`) and include the full sorted release `assets` array.
  Output also includes `kind`, `official`, and `suite`. A release's
  top-level `size` is the matching asset size when exactly one expected asset
  matched, otherwise null.
- `marketplace-install` requires `--plugin ID` for suite repositories (missing
  or unknown ids error listing available plugin ids) and rejects `--plugin`
  for single-effect repositories. The selected release must contain the
  plugin's suite asset (clear `not_found` error otherwise). It downloads the
  asset within size/time limits, verifies the GitHub asset `sha256:` digest
  when present, computes and stores the BLAKE3 checksum, and installs
  atomically with `version`, `tag`, `repository`, and `asset`
  (`plugin.ncx`, `<id>.ncx`, or `plugin.wasm` for single-effect installs;
  the suite asset basename for suites). For `.wasm` assets it validates the
  WASM magic/version-1 header and copies v3 skill files from the repository as
  on local installs. For `.ncx` assets (32 MiB archive limit) it validates the
  package, requires the embedded plugin id to match the repository/suite
  plugin and the package version/tag to match the release, and installs the
  package metadata, README, embedded skills, and assets atomically with
  package provenance. Malformed, unsafe, oversized, checksum-mismatched, or
  incompatible packages fail with typed codes
  `plugin.marketplace.invalid_package`, `plugin.marketplace.unsafe_path`,
  `plugin.marketplace.resource_limit`, `plugin.marketplace.checksum`, and
  `plugin.marketplace.incompatible_package`; missing assets fail with
  `plugin.marketplace.not_found`.
- `marketplace-update` uses the installed plugin's recorded repository,
  updates to the requested tag or latest release (supporting `.ncx` and
  `.wasm` releases, including `.ncx` installed packages), preserves `enabled`,
  and leaves the previous installation intact on any verification or
  replacement failure. For a suite-installed plugin it refetches the suite
  manifest, finds the plugin entry/asset, requires the requested tag to contain
  that asset, and for `latest` chooses the highest stable release containing
  that asset (falling back to the highest prerelease containing it).
- `plugin marketplace-publish` is removed; invoking it returns the typed CLI
  error code `not_implemented`.

### One-command official suite install

`plugin install-official` (alias `official-install`, capability path
`plugin.install-official`) is an **explicit network command** that installs
or updates the whole official suite in one step:

```pwsh
ninocut plugin install-official --dry-run --json
ninocut plugin install-official --json
ninocut plugin install-official --version v1.2.3 --cache .\cache --json
```

Flags:

- `--version TAG|latest` (default `latest`): release tag to install.
- `--cache DIR`: marketplace cache directory override.
- `--dry-run`: change nothing on disk; every planned plugin reports status
  `planned`.

The command resolves the canonical official repository
`theMikudev/NinoCut-MainFX` from the marketplace index (automatically
refreshing the cache if it is missing or lacks the official suite entry),
fetches the root suite manifest and release assets once per tag, computes each
plugin's release/asset/size, and installs or updates every available plugin
atomically and idempotently. A plugin already installed from the same
repository, tag, and asset is skipped. Missing assets and individual failures
are reported; any failure results in a nonzero typed error. Verification reuses
the normal path (GitHub SHA-256 asset digest when present, BLAKE3, WASM header
or `.ncx` package validation, manifest validation, atomic registry
install/update with rollback, enabled state preserved).

JSON report fields:

- `target`, `repository`, `official`, `suite`, `release_tag`.
- Counts/number fields: `official_plugins`, `available_plugins`,
  `missing_plugins`, `local_plugins`, `local_matching_installed`,
  `total_bytes`, `downloaded_bytes`, `dry_run`.
- `counts`: `{installed, updated, skipped, failed, missing, planned}`.
- `plugins`: entries `{id, name, asset, tag, size, status, error?}`.
- `failures`: collected failure descriptions.

Library API in `ninocut-plugins` marketplace:
`OfficialSuitePlan`, `OfficialSuiteReport`,
`MarketplaceClient::official_suite_plan(version)`, and
`install_official_suite(&registry, version, dry_run)`.

### Installer prompt and install flags

After a successful non-JSON `install` on a TTY (including
`NinoCut-Setup.exe` with no arguments), the installer shows the local installed
plugin count, the official plugin count/available assets/download size for the
latest release, and asks once:

```text
Install official NinoCut-MainFX effect suite now? [y/N]
```

Yes runs the batch official install and prints a summary; No prints the
one-line command to run later. Network or plan failures never fail the NinoCut
installation: they print a warning plus the manual command.

- `install --official-plugins` installs the official batch without prompting
  (still an explicit network action).
- `install --no-official-plugins` never prompts.
- JSON and non-interactive installs never prompt and report an
  `official_plugins_command` hint.

Official effect plugins are **not bundled** with NinoCut. Individual suite
plugins can still be installed with
`ninocut plugin marketplace-install NinoCut-MainFX --plugin ID`.

### Plugin skills and `--get-skills`

`ninocut --get-skills --dir PATH [--json]` writes the eight bundled skills
plus `skills/README.md`. Enabled installed plugins whose manifest declares
`skills` add their copied `SKILL.md` files as
`skills/plugin-<safe-id>/SKILL.md` (root `SKILL.md`) or
`skills/plugin-<safe-id>-<slug>/SKILL.md` (`skills/<slug>/SKILL.md`). The
JSON payload lists them in `skills` and `files`, and `written` counts them.
Disabled plugins contribute no skills. When no enabled installed plugin
declares skills, the output is unchanged (`written: 9`, `skills: 8`). This is
how editors deliver plugin authoring/usage guidance directly to the AI.

## Applying an installed effect

`render start` accepts `--effect-plugin ID` together with:

- `--effect-preset NAME`: apply a declared v3 preset before other overrides.
- `--effect-params JSON|HEX`: typed v3 JSON values (including keyframe
  animation objects) or legacy hex packed blob; overrides apply after the
  preset.
- `--effect-input NAME=PATH` (repeatable): extra image/data inputs declared
  in a v3 manifest. Image roles decode the first frame as RGBA8; data roles
  pass raw bytes (max 16 MiB). Declared `previous_frame`/`next_frame` inputs
  are auto-supplied from the render sequence when not provided manually.

Legacy v2 float parameters remain accepted as a JSON object of numbers (packed
as little-endian f32 in declared order; omitted parameters use declared
defaults) or a raw hex byte blob:

```pwsh
# Legacy v2 JSON parameter object
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.brightness --effect-params '{"brightness":0.2}' `
  --session-id <ID> --json

# v3 typed parameters, preset, keyframe animation, extra input
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.glow --effect-preset soft `
  --effect-params '{"intensity":{"keyframes":[{"frame":0,"value":0.0},{"frame":30,"value":1.0}],"interpolation":"ease"}}' `
  --effect-input matte=./matte.png --session-id <ID> --json

# Legacy hex blob
ninocut render start project.json --output out.png --frame 0 `
  --effect-plugin com.example.xor --effect-params ff --session-id <ID> --json
```

Unknown parameter names, options, and invalid value types are rejected. The
plugin must be installed and enabled; disabled plugins, checksum mismatches,
invalid metadata, unsupported imports, traps, and budget overruns return typed
errors.

**Custom-sized output:** a v3 image plugin with manifest
`"output": {"formats": [...], "dimensions": "custom"}` may return frames
with its own output width/height and bounds origin. The host validates the
manifest format/dimensions and limits (`max_dimension` 16384,
`max_output_bytes` 256 MiB, width*height overflow); the CLI accepts the
resulting dimensions. Single-frame `.png`, `.jpg`/`.jpeg`, and `.webp`
outputs are encoded with the effect output frame dimensions. Multi-frame
`.gif`, `.webm`, `.mp4` (and `.mov`/`.ogv`/`.ivf`/`.hevc`) apply
`PostEffect` sequentially over raw source-sized frames: declared
`previous_frame`/`next_frame` inputs remain raw source-sized frames while
output frames may be custom-sized, and all final frames must share identical
dimensions (varying plugin output sizes fail typed `invalid_state`). The
target is encoded with the final output dimensions. `--split N` renders raw
source frames in workers and applies the effect once in the parent after
merging them, so custom dimensions work with split renders. Render summaries
report `width`/`height` as the final output dimensions when the effect
changes them; `--dry-run` validates the plugin/params/preset/inputs and
reports the planned/source dimensions without running the effect. Legacy v2
and `"same"` manifests keep rejecting changed dimensions.

### Applying an audio effect plugin

`audio effect` is session-scoped and requires `--session-id <ID>`
(capability path `audio.effect`, mutation output inside the session folder):

```pwsh
ninocut audio effect input.wav output.wav --plugin com.example.audiogain `
  --effect-params '{"gain":0.5}' --session-id <ID> --json
ninocut audio effect input.wav output.wav --plugin com.example.audiogain `
  --effect-preset loud --session-id <ID> --json
```

- Input is any supported audio/media input decoded by the CLI audio loader
  (WAV, MP3, FLAC incl. extended 32-bit, Ogg Opus/Vorbis, HE-AAC ADTS, and
  audio streams from MP4/AVI/WebM/Matroska) to interleaved f32 at the source
  sample rate/channels. Inputs with no audio stream (for example PNG or
  Ogg Theora) are typed `invalid_argument`.
- Channels must be 1..=8, sample rate 8000..=192000, and interleaved samples
  <= `max_audio_samples`; larger inputs fail typed `invalid_argument`.
- The plugin must be installed and enabled, have v3 manifest
  `effect.media = "audio"`, and pass `process_audio`. Image/v2 plugins are
  typed `invalid_argument`; missing plugins are `not_found`; disabled or
  broken plugins are `invalid_state`/`invalid_argument` as appropriate.
- Parameters/preset compile from the manifest at frame 0; unknown presets,
  keys, or wrong types are typed `invalid_argument`.
- Output f32 samples are converted to PCM16 with
  `round(clamp(x, -1, 1) * 32767)` and written atomically as a .wav file
  (output extension must be `.wav`). The JSON payload includes `input`,
  `output`, `plugin_id`, `media: "audio"`, `format`, `sample_rate`,
  `channels`, `frames`, `duration_seconds`, `fuel_used`, and `analysis`
  (existing AudioAnalysis helper, including multichannel fold-down stats);
  non-JSON output prints a short summary.

`render start` also accepts `--audio-effect-plugin ID` with
`--audio-effect-params JSON` and `--audio-effect-preset NAME` for
`.mp4`/`.webm` renders with audio (an `--audio` WAV or audible timeline
clips). The plugin is applied once in the parent to prepared render audio after
file/timeline mixing and before `--normalize-audio`/`--mastering`; silent
formats, silent/missing audio, and wrong-media/disabled/missing plugins fail
typed (dry-run validates plugin, params, and audio input limits). Split
renders apply the plugin once in the parent. Render summaries add optional
`audio.plugin` = `{plugin_id, frames, channels, sample_rate, fuel_used}`;
dry-run `audio_plan` adds `plugin` and optional `plugin_preset`.

### Node plugin effects (per-node image attachments)

Installed, enabled image plugins — v3 image plugins (ABI
`ninocut.effect/v2`/`process_v2`) and legacy v2 image plugins (ABI
`ninocut.effect/v1`/`process`) — can be attached to individual scene nodes
instead of applying globally. The scene node carries an additive
`plugin_effects` array of `{ "plugin": "<NodeId-valid plugin id>",
"params": <JSON object, default {}>, "enabled": true, "padding": 0.0 }`
entries; `node plugin-effect add/update/remove/list` manages them (full CLI
flags and payloads are in `docs/editor-cli.md`).

- **Params:** `params` must be a JSON object (JSON `null` normalizes to
  `{}`); initial values are compiled with the installed manifest at frame 0
  with no preset. Inline keyframe objects (`{"keyframes":[...]}`) are
  rejected; animate parameters through scene animation generic channels
  instead (see Animation below). Unknown keys/types/bounds fail typed.
- **Animation (ADR 0036):** node plugin effect params can be keyframed with
  scene animation channels named `plugin_effect.<index>.<param>` (zero-based
  index into the node's `plugin_effects` array; `<param>` is a manifest param
  identifier `[A-Za-z_][A-Za-z0-9_]*`; the key must already exist in the
  attachment's `params` object). Supported channel/value mappings:
  `generic.scalar:` for `float`, `int` (rounded on compile), or `enum`
  option index (finite number); `generic.bool:` for `bool`; `generic.color:`
  for `color` (`[r,g,b,a]`, finite components clamped 0..1); `generic.vec2:`
  for `vec2` (`[x,y]`); `generic.vec3:` for `vec3` (`[x,y,z]`); `generic.vec4:`
  for `vec4` (`[x,y,z,w]`). Complex
  params (`curve`, `gradient`, `lut`, `matrix`, `path`) and enum option-name
  keyframes remain static. Sampling replaces the param JSON value
  on the cloned node before display-list mapping/HTML export; malformed names,
  missing indices/param keys, and non-finite values are ignored
  deterministically. The host compiles the sampled params JSON on each effect
  apply (caching only the last serialized JSON and compiled bytes per
  `(plugin, node, effect index)`), so invalid animated values (type or
  manifest bounds) fail render with a typed error naming the node id, plugin,
  and parameter. Persistent state stays cached per `(plugin, node, effect
  index)` across sequential frames; animated params do not reset it.
- **Enabled and padding:** disabled attachments are skipped. `padding` is a
  finite target-pixel reach in `0..=1024` (default 0); it expands the node's
  bounded effect region by the rounded-up pixel reach (clamped to the target)
  for kernels that grow beyond content bounds, and is included in node/effect
  bounds for dirty regions.
- **No extra inputs/temporal neighbors:** node effect v1 does not supply
  extra named inputs or automatic previous/next frames; a manifest with
  required extra inputs fails typed, optional inputs are unavailable, and
  `prev_*`/`next_*` sampling returns 0.
- **Output restrictions:** the plugin must be an image media plugin and
  return RGBA8 output at the same width/height as the per-node region frame.
  Audio plugins, v2/v3 ABI mismatches, RGBA32F output, and custom-sized output
  that changes the region dimensions are rejected with typed errors. The host
  validates params and dimensions; the renderer requires the returned frame
  to match the region.
- **Execution:** WASM execution remains a CPU sandbox; both renderers call
  the same `PluginEffectHost` after native layer effects in declaration order
  on the layer's bounded scratch region (content bounds plus padding, clamped
  to the target; nested groups work and group effects apply to composed
  children). The CPU backend converts the scratch region to an sRGB
  premultiplied RGBA8 frame and back. The GPU backend stays on the GPU path
  (ADR 0037): it reads back only the current scratch texture region into that
  same CPU-identical host frame (shared conversion helper in `ninocut-render`),
  calls the host, requires the returned frame to match the region dimensions
  (typed `RenderError::Invalid` otherwise), converts it back, and uploads it
  into a same-region GPU texture so subsequent native/plugin effects and
  compositing stay on GPU. With an adapter available, renders with node plugin
  effects report `backend: "gpu"` and no `gpu_cpu_fallback` warning;
  `gpu_cpu_fallback` remains for genuine GPU errors only, and host errors are
  never retried on CPU. Passing no plugin host when a display list has plugin
  effects is a typed error (never silently skipped). Region rendering reads
  back/uploads only the scratch region and matches the full GPU render crop
  byte-for-byte on a fixed adapter; plugin inputs are byte-identical across
  backends, and native+plugin chains match the CPU reference within the
  existing GPU tolerance (about 6–8 code values). Scenes with enabled node
  plugin effects disable the frame cache so sequential state is
  deterministic.
- **Persistent state:** each `(plugin id, node id, effect slot)` gets one
  cached instance per host, so stateful plugins see sequential frames in
  order within one render/capture/inspect/export invocation; animated params
  are compiled per frame without resetting cached state. State is reset on a
  new CLI invocation; `--split` workers run separate `capture` processes and
  each chunk starts from fresh zero state (state is not shared across chunks).
- **CLI validation and HTML export:** `--dry-run`, render, capture, inspect,
  and `project export-html` load and validate enabled node plugin effects up
  front (missing/disabled/audio plugins, bad initial params, padding, ABI
  mismatch, and load errors fail typed with the node id); animated values are
  validated when the host compiles each rendered frame's params. HTML export
  evaluates node plugin effects through the sandboxed WASM plugin host inside
  the per-node raster tile using the sampled node state (animated params apply
  to tiles and animation metadata) and reports `effects` and `effect.plugin`
  as `raster_fallback` parity features.
