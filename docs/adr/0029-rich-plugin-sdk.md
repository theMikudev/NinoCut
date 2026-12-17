# ADR 0029: Rich effect plugin ABI v2, SDK v3, plugin skills, and one-command official suite install

- Status: accepted (2026-12-17)
- Date: 2026-12-17
- Source: user request to close the NinoCut MainFX SDK gap report, allow
  plugin-shipped SKILL.md files, and install all official plugins with one
  command (including an installer prompt and explicit docs that official
  effect plugins are not bundled).

## Context

The v1 plugin system is effect-only, sandboxed WASM, one effect per plugin,
float-only parameters, a single RGBA8 input/output, and a straight-line
per-pixel DSL. The MainFX gap report lists missing parameter types, animation,
temporal/multi-input sampling, loops/functions/arrays, math built-ins,
noise/RNG, multipass/HDR, output sizing, structured data, and audio. It also
asks for skills delivered by plugins and for one-command installation of the
official suite.

This ADR is additive. `ninocut.plugin/v2` + `ninocut.effect/v1` remain fully
supported. New plugins use `ninocut.plugin/v3` + `ninocut.effect/v2`; the SDK
builder routes by manifest schema (legacy v2 compiler stays unchanged).

## 1. Manifest v3 (`ninocut.plugin/v3`)

Same top-level fields as v2 (`schema`, `id`, `name`, `type`, `effect`,
optional `description`, `author`, `license`) plus optional `skills` and
extended `effect`. Unknown fields are rejected.

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.glow",
  "name": "Glow",
  "type": "effect",
  "skills": ["SKILL.md"],
  "effect": {
    "name": "Glow",
    "description": "...",
    "params": [
      {
        "name": "intensity", "type": "float", "default": 1.0,
        "min": 0.0, "max": 4.0, "description": "...",
        "label": "Intensity", "group": "Main", "unit": "x",
        "ui": "slider", "animatable": true
      }
    ],
    "inputs": [
      { "name": "blurred", "role": "image", "required": true, "description": "..." }
    ],
    "output": { "formats": ["rgba8", "rgba32f"], "dimensions": "same" },
    "presets": [
      { "name": "soft", "description": "...", "params": { "intensity": 0.5 } }
    ]
  }
}
```

### Parameters

Max 256 parameters. `name` matches `[A-Za-z_][A-Za-z0-9_]*`, unique.
`type` is one of `float`, `int`, `bool`, `enum`, `color`, `vec2`,
`vec3`, `vec4`, `curve`, `gradient`, `lut`, `matrix`, `path`.
Metadata fields: optional `description`, `label`, `group`, `unit`, `ui`,
`options` (enum only, 1..=64 unique non-empty strings), `animatable` (default
true), `min`/`max` (float/int only, finite f32, min<=default<=max).
`default` is required and type-checked:

- float: finite JSON number (f32 range); int: integer in i32 range;
  bool: JSON boolean; enum: string in options.
- color: `"#rrggbb"`/`"#rrggbbaa"` or `[r,g,b,a]` finite numbers (accept 3
  numbers as alpha 1).
- vec2/vec3/vec4: array of 2/3/4 finite numbers.
- curve: 2..=16 `[x,y]` finite pairs with non-decreasing x.
- gradient: 2..=8 objects `{"position":0..=1,"color":<color>}` with
  non-decreasing positions.
- lut: `"identity"` or 2..=64 colors (expanded linearly to 64 RGBA entries).
- matrix: 16 finite numbers or 4x4 nested arrays (row-major).
- path: 0..=64 `[x,y]` finite pairs.

**Binary param blob layout (ABI v2, declaration order, little-endian):**
float=f32(4); int=i32(4); bool=u32 0/1(4); enum=u32 index(4); color=4*f32(16);
vec2=2*f32(8); vec3=3*f32(12); vec4=4*f32(16); curve=u32 count + 16*(f32 x,f32 y)
=132; gradient=u32 count + 8*(f32 pos,f32 r,g,b,a)=164; lut=64*(f32 r,g,b,a)=1024;
matrix=16*f32=64; path=u32 count + 64*(f32 x,f32 y)=516. Unfilled tail entries are
zero. Param blob limit is 1 MiB.

**JSON overrides and presets:** typed values as above (enum accepts index or
option; color/vec accept array or object components x/y/z/w; gradient accepts
`[position,color]` too; lut accepts identity or color array). Optional
`--effect-preset NAME` applies a declared preset first, then `--effect-params`
JSON overrides. `--effect-params` hex bytes remain accepted as raw packed blob.
Unknown names/options/keys and invalid types are typed errors.

**Animation:** any animatable param accepts
`{"keyframes":[{"frame":0,"value":0},{"frame":30,"value":1}],"interpolation":"linear"}`
for scalar/int/bool/enum/color/vec2/vec3/vec4 (frames strictly increasing,
non-negative u64; interpolation `linear` (default), `step`, or `ease`
(smoothstep); int rounded, bool/enum use step semantics, color/vec componentwise;
bounds are checked on each value). Complex params reject keyframes; non-animatable
params reject keyframes. Library API:
`PluginManifest::compile_params(&self, raw_json, preset: Option<&str>) -> PluginResult<EffectParams>`
with `EffectParams::bytes_at(&self, frame: u64) -> Vec<u8>` and
`is_animated() -> bool`. Static `encode_params_json` remains (frame 0).
`default_params_bytes()` returns the full default blob.

### Inputs and output

`effect.inputs` is optional (max 16, declaration order; `name` identifier,
unique, must not be `"source"`). Implicit input 0 is `source` (role source,
RGBA8). Extra inputs: `{name, role, required?: false, description?}` with role
`image|matte|map|background|previous_frame|next_frame|data` (at most one
previous_frame and one next_frame). Source/image inputs are RGBA8, raw data is
bytes. CLI `render start --effect-input NAME=PATH` (repeatable) supplies
extra inputs; for image roles the first frame is decoded as RGBA8; for data
role raw file bytes (bounded 16 MiB) are passed. Previous/next frames are
auto-supplied from the render sequence by the CLI when declared and not
manually provided.

`effect.output` optional: `formats` non-empty subset of `rgba8`,
`rgba32f` (default `["rgba8"]`), `dimensions` `"same"` or `"custom"`
(default same).`` Host validates descriptor format/dimensions against this.

### Skills shipped by plugins

Top-level optional `skills`: array (max 16) of safe repo/plugin-relative paths,
each exactly `SKILL.md` or `skills/<slug>/SKILL.md` where slug matches
`[a-z0-9][a-z0-9-]*`. Each file max 256 KiB, total max 1 MiB, non-empty UTF-8.
Paths must be relative without `..`, backslashes, or absolute prefixes. For
suite plugins, paths are relative to the plugin project directory; suite entry
optional `path` (safe relative dir, default `""`) prefixes raw GitHub fetches.
Builder validates listed skill files exist. Local and marketplace installs copy
them into the installed plugin directory and record `skills` in
`installed.json` (omitted when empty). `ninocut --get-skills --dir PATH`
continues to write the 8 bundled skills + README, then also writes enabled
installed plugin skills as `skills/plugin-<safe-id>/SKILL.md` (root skill) or
`skills/plugin-<safe-id>-<slug>/SKILL.md`, reports them in the JSON
`skills`/`files` arrays, and increments `written`; with no enabled plugin
skills output is unchanged (written=9, skills=8). This is how the editor hands
plugin authoring/usage guidance directly to the AI.

### Suite compatibility

`ninocut.plugin-suite/v1` nested `manifest` accepts v2 or v3. Suite entry
adds optional safe `path` (relative plugin project dir, max 256 bytes, no
`..`/absolute). All existing suite rules remain. v3 suite plugins must be
installed from the suite manifest with their own asset (as v2).

## 2. ABI `ninocut.effect/v2`

Exports: `memory`, `alloc`, `dealloc`, `process_v2(ctx_ptr: u32) -> u32`.
v3 manifests require `process_v2`; v2 manifests keep `process`. Host rejects a
v3 module without `process_v2` (or a v2 module without `process`) with
`plugin.abi`. No WASI/imports except optional `env.ninocut_trace`.

Context (96 bytes, little-endian): 0 u32 version=2; 4 u32 flags=0; 8 u32 width;
12 u32 height; 16 u64 frame_index; 24 f64 time_seconds; 32 f64 duration_seconds;
40 u32 fps_num; 44 u32 fps_den; 48 u32 params_ptr; 52 u32 params_len;
56 u32 input_count; 60 u32 inputs_ptr; 64..96 reserved zero.

Input descriptor (32 bytes): 0 u32 data_ptr; 4 u32 data_len; 8 u32 width;
12 u32 height; 16 u32 format (0 RGBA8 premult, 0xFFFFFFFF raw data);
20 u32 role (0 source,1 image,2 matte,3 map,4 background,5 previous_frame,
6 next_frame,7 data); 24 u32 flags (bit0 available); 28 reserved. Order is
source then manifest inputs. Optional missing inputs have flags=0, ptr/len=0.

Result descriptor (40 bytes, guest offset returned by `process_v2`): 0 u32 status
(0=ok); 4 u32 out_ptr; 8 u32 out_len; 12 u32 out_width; 16 u32 out_height;
20 u32 out_format (0 RGBA8 premult display/sRGB, 1 RGBA32F linear premult);
24 i32 bounds_x; 28 i32 bounds_y; 32 u32 color_space (format0 -> 0=display
sRGB, format1 -> 1=linear_srgb); 36 reserved. Host validates len, limits,
formats/dimensions from manifest, finite floats; converts rgba32f linear
premultiplied to sRGB premultiplied RGBA8 for `EffectOutput.rgba` and exposes
raw float pixels in `EffectOutput.linear_rgba` (`format`/`color_space`
fields). Host API:

```rust
pub struct EffectFrameContext { frame_index: u64, fps_num: u32, fps_den: u32, duration_frames: u64 }
pub enum EffectNamedInputData<'a> { Rgba8 { width: u32, height: u32, rgba: &'a [u8] }, RawBytes(&'a [u8]) }
pub struct EffectNamedInput<'a> { name: &'a str, data: EffectNamedInputData<'a> }
pub struct EffectInputV2<'a> { width, height, rgba, params, context, inputs: &'a [EffectNamedInput<'a>] }
```

Host allocation order for v2: context, params (if any), source, extra inputs in
manifest order; output allocated by guest. Host frees output then extra inputs
in reverse order, source, params, context. Limits default: memory 256 MiB,
input 64 MiB, total inputs 256 MiB, output 256 MiB, params 1 MiB, max inputs 16,
max dimension 16384, fuel 200M. `EffectLimits` gains `max_total_input_bytes`
and `max_inputs` (existing fields keep names; defaults updated). v1 behavior
unchanged.

## 3. DSL v3 (SDK builder, v3 manifests)

Top-level declarations (in any order, at least one pass/shader):
- `output rgba8;` or `output rgba32f;` (default rgba8).
- `buffer NAME[SIZE];` (f32 array, SIZE integer literal 1..=4096, max 32
  buffers, total <=65536 floats, zeroed at each process call; out-of-range
  read=0, write ignored).
- `fn NAME(a, b) = expr;` expression functions (f32 args, Float/Bool result,
  no recursion, max 32 functions).
- `pass NAME [ : rgba8 | : rgba32f ] { statements }` (max 8 passes) and/or
  `shader { statements }`. Last pass/shader is the final output; earlier named
  passes are stored buffers sampleable by later passes. Final pass is not
  sampleable. Pass rgba8 stores clamped quantized values; rgba32f stores raw f32.
- Pass buffers allocated via guest alloc (fail status 2 on failure) and freed
  before returning; descriptor at guest offset 0..40.

Statements: `let NAME = expr;` (inferred Float/Bool), `NAME = expr;` (local or
channel r,g,b,a; `+=`,`-=`,`*=`, `/=` also), `if (cond) { ... } [else ...]`,
`for (let i = init; cond; i = step) { ... }` (or `i += step`), `while (cond)`.
Block-scoped locals, function-scoped unique names limit 256 locals per pass.
Indexed buffer assignment `NAME[idx] = expr;`. Channels are normalized premult
RGBA input for RGBA8; for rgba32f passes/output they are unclamped linear floats.

Expressions: numbers, variables, string literals only where builtin expects
them, unary `- !`, binary `+ - * / % < <= > >= == != && ||`, ternary (both
branches same type), calls, `buffer[idx]`. Builtin vars:
`x,y,width,height` (f32 source pixel coords/dims), `frame` (f32 frame index),
`time` (f32 seconds), `fps` (f32), `duration` (f32 seconds, duration_frames/fps).
Legacy `param("name")` returns f32 for float/int/bool(0/1)/enum(index). Typed
accessors: `param_bool("p")` Bool; `param_int("p")` f32; `param_x/y/z/w("p")`
f32 for color(r,g,b,a)/vec2/vec3/vec4; `param_r/g/b/a("p")` color aliases;
`param_enum("p")` f32 index; `param_enum_is("p","option")` Bool;
`curve_eval("p",t)`; `gradient_r/g/b/a("p",t)`; `lut_r/g/b/a("p",t)` (64-entry
linear sample t 0..1); `matrix_m("p",row,col)`; `path_count("p")`,
`path_x("p",i)`, `path_y("p",i)`. Out-of-range complex indices return 0;
missing/short param blobs use declared defaults.

Sampling: `sample_r/g/b/a(dx,dy)` = source nearest clamp at x+dx,y+dy.
`input_r/g/b/a("name", x, y, filter, wrap)` samples source or a declared image
input at absolute continuous pixel coords (pixel centers at integer coords):
filter 0 nearest, 1 bilinear, 2 Catmull-Rom bicubic; wrap 0 clamp, 1 repeat,
2 mirror. `prev_r/g/b/a(dx,dy)` / `next_r/g/b/a(dx,dy)` nearest clamp on
declared previous_frame/next_frame inputs (0 when unavailable).
`pass_r/g/b/a("pasname", dx, dy, filter, wrap)` samples an earlier named pass at
x+dx,y+dy. `data_u8("name",i)` byte as f32 0..255, `data_f32("name",i)` LE f32 at
byte i*4, `data_len("name")` bytes f32; only data-role inputs.

Math (f32): abs, min, max, clamp, mix, floor, ceil, round, trunc, fract, sign,
sqrt, pow, exp, exp2, log, log2, log10, sin, cos, tan, asin, acos, atan,
atan2(y,x), sinh, cosh, tanh, hypot(x,y), step(edge,x), smoothstep(e0,e1,x),
radians, degrees, mod(a,b) (floor modulo). Self-contained polynomial WAT
helpers (no host imports); invalid domains return finite values (e.g. log<=0
-> -1e30, sqrt<0 -> 0, pow special-cased).

Noise/RNG (deterministic, seeded args): hash1(x), hash2(x,y), hash3(x,y,z)
-> [0,1); noise1(x,seed), noise2(x,y,seed), noise3(x,y,z,seed) smooth value
noise [0,1); fbm2(x,y,seed,octaves), fbm3(x,y,z,seed,octaves) (octaves clamped
1..=8); worley2(x,y,seed) F1 distance. No ambient clock/randomness.

## 4. One-command official suite install + installer prompt

- CLI `plugin install-official` (alias `official-install`, path
  `plugin.install-official`): flags `--version TAG|latest` (default latest),
  `--cache DIR`, `--dry-run`. Explicit network command. Resolves canonical
  official repo `theMikudev/NinoCut-MainFX` from the marketplace index (auto
  refreshes cache if missing/no official suite entry), fetches root suite
  manifest + releases once, computes per-plugin release/asset/size, and
  installs/updates every available plugin atomically and idempotently (skips a
  plugin already installed from the same repository/tag/asset). Missing assets
  are reported; failures are collected and reported (nonzero typed error if any
  failure). JSON report includes target/repository/official/suite/release_tag,
  official_plugins, available_plugins, missing_plugins, local_plugins,
  local_matching_installed, total_bytes, downloaded_bytes, dry_run,
  counts{installed,updated,skipped,failed,missing,planned}, plugins entries
  {id,name,asset,tag,size,status,error?}, failures. `--dry-run` changes
  nothing and statuses are `planned`.
- Library in `ninocut-plugins` marketplace: `OfficialSuitePlan`,
  `OfficialSuiteReport`, `MarketplaceClient::official_suite_plan(version)`
  and `install_official_suite(&registry, version, dry_run)`. Reuse verification
  (GitHub SHA-256 digest when present, BLAKE3, WASM header, manifest validation,
  atomic registry install/update with rollback, enabled state preserved) and
  fetch each release's asset list once per tag.
- Interactive installer: after a successful non-JSON `install` on a TTY
  (including NinoCut-Setup.exe with no args), show local installed plugin count,
  official plugin count/available assets/download size for latest release, and
  ask once `Install official NinoCut-MainFX effect suite now? [y/N]`. Yes runs
  the batch install and prints summary; No prints the one-line command later.
  Network/plan failures do not fail the NinoCut install; they print a warning
  and the manual command. Add `install --official-plugins` (install batch
  without prompting, still explicit) and `install --no-official-plugins`
  (never prompt); JSON/non-interactive default never prompts and reports
  `official_plugins_command` hint. Tests run non-interactive and must not block.
- Docs/README/skills state prominently that official effect plugins (including
  glow/deep glow/drop shadow etc.) are NOT bundled with NinoCut and must be
  installed with `ninocut plugin install-official --json` (or installer
  prompt); `plugin install-official --dry-run` shows counts/size; individual
  install via `plugin marketplace-install NinoCut-MainFX --plugin ID`.
- Plugin authors ship optional skills per section 1; docs/skills describe them.

## Consequences

- v2 plugins/API remain compatible; v3 adds typed/animatable params, rich DSL,
  multi-input/temporal/HDR ABI, skills, and batch official install.
- All code remains pure Rust, offline-first except explicit marketplace/install
  commands, WASM-sandboxed with no capability grants.
- Builds/tests run only through GitHub Actions; branch verification workflow is
  temporary and removed before merging to main.
