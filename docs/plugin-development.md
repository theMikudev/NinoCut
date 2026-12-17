# NinoCut plugin development tutorial

NinoCut plugins are small, self-contained **effect** plugins. One plugin
provides exactly one effect, written in the `.ncut` mini-shader DSL, compiled
by the self-contained SDK builder to a standalone WebAssembly module, and
executed inside NinoCut's sandboxed `ninocut.effect/v1` host. There is no
native-library plugin path, no plugin permissions system, and no runtime
toolchain requirement on the creator's side.

This document is also shipped as `TUTORIAL.md` inside the plugin SDK package.
Read it completely before publishing a plugin.

## 1. Repository requirements

A NinoCut plugin repository has these required files at its root:

| Path | Required | Purpose |
| --- | --- | --- |
| `marketplace.json` | yes | Plugin metadata, schema `ninocut.plugin/v2` |
| `README.md` (or `readme.md`, matched case-insensitively) | yes | Human/AI documentation checked by the builder |
| `effect.ncut` | yes | The effect shader source |
| `plugin.wasm` | release only | Built WASM payload; attach to GitHub Releases |

Additional repository rules:

- **Repository name**: choose a clear GitHub repository name such as
  `ninocut-brightness`. The marketplace index uses the GitHub repository name as
  the entry `name`; the plugin `id` in `marketplace.json` is separate and stable.
- **GitHub topic**: set the repository topic `NinoCut-marketplace`. This is the
  discovery label that the NinoCut marketplace index workflow searches for.
- **Release tags**: use `vX.Y.Z` semantic-version tags, for example `v1.0.0`.
  Optional prerelease/build suffixes are accepted by the version lister, but
  `v<major>.<minor>.<patch>` is the simplest stable form.
- **Release asset**: upload the built file with the fixed asset name
  `plugin.wasm` to every GitHub Release. Only releases with a `plugin.wasm`
  asset appear in the installable version list.
- **No prebuilt binaries required in git**: do not commit `plugin.wasm` unless
  you want to; release assets and the builder output are enough. The SDK itself
  must not need network access or a Rust toolchain.

### `marketplace.json` schema `ninocut.plugin/v2`

Required top-level fields: `schema`, `id`, `name`, `type`, and `effect`.
Optional top-level fields: `description`, `author`, `license`.

- `schema` must be exactly `"ninocut.plugin/v2"`.
- `id` is a stable NinoCut-style id with the same validation as node ids:
  1–128 bytes, ASCII letters/digits plus `.`, `_`, `:`, `-`, and no `..`.
  Use reverse-domain style ids such as `com.example.brightness`.
- `name` must be non-empty.
- `type` must be `"effect"`.
- `effect` is exactly one object:
  - `name` is required and non-empty.
  - `description` is optional (defaults to empty).
  - `params` is optional, at most 64 entries, in declaration order.
- Each parameter:
  - `name` matches `[A-Za-z_][A-Za-z0-9_]*` and is unique.
  - `type` must be `"float"`.
  - `default` is required and finite (and representable as f32).
  - `min` / `max` are optional finite f32 numbers. If both are present,
    `min <= max`; when a bound is present, `default` must lie inside it.
  - `description` is optional.

Example `marketplace.json`:

```json
{
  "schema": "ninocut.plugin/v2",
  "id": "com.example.brightness",
  "name": "Brightness & Contrast",
  "type": "effect",
  "description": "Adjusts normalized RGB channels with brightness and contrast controls.",
  "author": "Example",
  "license": "MIT",
  "effect": {
    "name": "Brightness & Contrast",
    "description": "Applies contrast around mid-gray and adds a brightness offset to RGB while preserving alpha.",
    "params": [
      {
        "name": "brightness",
        "type": "float",
        "default": 0.0,
        "min": -1.0,
        "max": 1.0,
        "description": "Additive brightness offset in normalized RGB units."
      },
      {
        "name": "contrast",
        "type": "float",
        "default": 1.0,
        "min": 0.0,
        "max": 2.0,
        "description": "Contrast multiplier around 0.5."
      }
    ]
  }
}
```

### Example `effect.ncut`

```text
shader {
  // Brightness and contrast around mid-gray; alpha is preserved.
  let brightness = param("brightness");
  let contrast = param("contrast");

  r = clamp((r - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
  g = clamp((g - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
  b = clamp((b - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
}
```

### Example `README.md`

The README is required by the builder. It should state what the effect does,
document every parameter (name, type, default, bounds), show how to build it,
and state the license and any third-party notices. Example:

```markdown
# Brightness & Contrast

Adjusts red, green, and blue around mid-gray and adds a brightness offset
while preserving alpha.

## Parameters

| Name | Type | Default | Range |
| --- | --- | --- | --- |
| brightness | float | 0.0 | -1.0 to 1.0 |
| contrast | float | 1.0 | 0.0 to 2.0 |

## License

MIT. No third-party assets or notices are bundled.
```

## 2. Multi-effect suite repositories (official NinoCut-MainFX)

There are two repository formats:

1. **Single-effect plugin** (section 1): root `marketplace.json` schema
   `ninocut.plugin/v2`, one effect, topic `NinoCut-marketplace`, releases
   tagged `vX.Y.Z` with fixed asset `plugin.wasm`.
2. **Multi-effect suite**: root `marketplace.json` schema
   `ninocut.plugin-suite/v1` listing multiple effect plugins, each plugin in
   its own `plugins/<slug>/` project, topics `NinoCut-marketplace` **and**
   `NinoCut-suite`, and releases tagged `vX.Y.Z` carrying one asset per
   suite plugin.

The official suite repository for all official NinoCut plugins is
<https://github.com/theMikudev/NinoCut-MainFX> (repository name
`NinoCut-MainFX`). The marketplace index marks this canonical repository
`official: true` and `suite: true`; `official` is allowlisted to that exact
repository (case-insensitive owner/repository) and is never inferred from a
similar name. Other suite repositories still set topic `NinoCut-suite` and
appear with `suite: true` but `official` omitted/false.

### Repository layout

```text
NinoCut-MainFX/
  marketplace.json                  root suite manifest (ninocut.plugin-suite/v1)
  README.md                         suite overview and plugin list
  plugins/
    brightness/
      marketplace.json              per-plugin ninocut.plugin/v2 manifest
      README.md                     per-plugin required README
      effect.ncut                   per-plugin shader source
    contrast/
      marketplace.json
      README.md
      effect.ncut
```

Root `marketplace.json` is the suite manifest; it is **not** a
`ninocut.plugin/v2` document. Each `plugins/<slug>/` directory is a complete
plugin project with its own `marketplace.json` (schema
`ninocut.plugin/v2`), `README.md` (or `readme.md`), and `effect.ncut`.
The nested `manifest` objects in the root suite manifest must match the
individual plugin manifests (including `id`, `name`, `effect`, params, and
all other fields). Each plugin project is validated and built independently
with the SDK builder; there is no root `effect.ncut`.

### Root suite manifest (`ninocut.plugin-suite/v1`)

JSON Schema:
[`schemas/plugin-suite.schema.json`](../schemas/plugin-suite.schema.json).

Required fields: `schema` (must be exactly `"ninocut.plugin-suite/v1"`),
non-empty `name`, and `plugins` (non-empty array, maximum 256 entries).
Optional fields: `description`, `author`, `license`.

Each entry in `plugins` is an object with:

- `manifest`: required full `ninocut.plugin/v2` effect manifest. Nested
  manifests follow every rule from section 1: `type` must be `"effect"`,
  `effect.name` non-empty, valid plugin id, unique finite float params, etc.
  Old/non-effect manifests and unknown fields are rejected.
- `asset`: optional safe release asset basename ending in `.wasm`. Allowed
  characters are ASCII `[A-Za-z0-9_-]` for the first character followed by
  `[A-Za-z0-9._-]`, maximum 128 bytes, and the name must not contain path
  separators or `..`. When omitted, the asset name defaults to
  `<plugin id>.wasm` if that name is safe; if the default is unsafe (for
  example an id containing `:` or an overlong id) validation fails and you
  must set an explicit safe `asset`.

Validation also rejects unknown fields/schema, empty suites, duplicate plugin
ids, duplicate resolved asset file names (case-insensitive), and non-effect
nested manifests. Plugin order in the array is preserved deterministically and
is the order shown by `marketplace-info`.

Example root `marketplace.json`:

```json
{
  "schema": "ninocut.plugin-suite/v1",
  "name": "NinoCut MainFX",
  "description": "Official NinoCut effect suite.",
  "author": "theMikudev",
  "license": "MIT",
  "plugins": [
    {
      "asset": "brightness.wasm",
      "manifest": {
        "schema": "ninocut.plugin/v2",
        "id": "com.example.brightness",
        "name": "Brightness & Contrast",
        "type": "effect",
        "description": "Adjusts normalized RGB channels.",
        "author": "Example",
        "license": "MIT",
        "effect": {
          "name": "Brightness & Contrast",
          "description": "Applies contrast around mid-gray and adds a brightness offset.",
          "params": [
            { "name": "brightness", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0, "description": "Additive brightness offset." },
            { "name": "contrast", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0, "description": "Contrast around 0.5." }
          ]
        }
      }
    },
    {
      "asset": "contrast.wasm",
      "manifest": {
        "schema": "ninocut.plugin/v2",
        "id": "com.example.contrast",
        "name": "Contrast",
        "type": "effect",
        "description": "Contrast control.",
        "author": "Example",
        "license": "MIT",
        "effect": {
          "name": "Contrast",
          "description": "Scales RGB around mid-gray.",
          "params": [
            { "name": "contrast", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0, "description": "Contrast multiplier." }
          ]
        }
      }
    }
  ]
}
```

The corresponding `plugins/brightness/marketplace.json` contains only the
nested `manifest` object (schema `ninocut.plugin/v2`), and
`plugins/contrast/marketplace.json` contains its nested manifest. Each plugin
directory also has its own `README.md` documenting that effect and its
`effect.ncut`.

### Building suite plugins and release assets

Extract `NinoCut-<version>-plugin-sdk.zip` as usual and run the SDK builder
once per plugin project. Each plugin produces its own WASM payload; name the
release asset according to the suite entry:

```powershell
# Check and build each nested plugin project independently
.\Build.exe --dir plugins\brightness --check --json
.\Build.exe --dir plugins\brightness --out dist\brightness.wasm --json
.\Build.exe --dir plugins\contrast --check --json
.\Build.exe --dir plugins\contrast --out dist\contrast.wasm --json
```

```bash
./build --dir plugins/brightness --check --json
./build --dir plugins/brightness --out dist/brightness.wasm --json
./build --dir plugins/contrast --check --json
./build --dir plugins/contrast --out dist/contrast.wasm --json
```

Release tags are `vX.Y.Z` (valid semver). Attach the assets with exactly the
names declared in the suite entries (or the safe default `<id>.wasm`), for
example `brightness.wasm` and `contrast.wasm`, instead of the single-plugin
fixed `plugin.wasm`:

```bash
gh release create v1.0.0 dist/brightness.wasm dist/contrast.wasm \
  --title "NinoCut MainFX v1.0.0" \
  --notes "Initial official effect suite release."
```

A release must contain at least one resolved suite asset to appear in
`marketplace-versions`. Installing a specific suite plugin requires that the
chosen release contains that plugin's asset (otherwise the command fails with a
clear `not_found` error); updating a suite-installed plugin to `latest`
chooses the highest stable release containing that plugin's asset (falling back
to the highest prerelease containing it). Recommended practice is attaching
every current suite plugin asset to each release.

### Topics, index, and client checks

A suite repository must set both GitHub topics:

```bash
gh repo edit OWNER/REPO --add-topic NinoCut-marketplace --add-topic NinoCut-suite
```

The hourly marketplace indexer searches topic `NinoCut-marketplace`, sets
`suite: true` when the search result topics contain `NinoCut-suite`
(case-insensitive), and sets `official: true` only for the allowlisted
canonical repository `https://github.com/theMikudev/NinoCut-MainFX`. False
flags are omitted from index entries. The client accepts a suite
`marketplace.json` only when the cached index entry for that repository has
`suite: true`; otherwise it returns the typed error
`plugin.marketplace.suite_not_indexed` explaining that both
`NinoCut-suite` and `NinoCut-marketplace` are required and that
`ninocut plugin marketplace-refresh` should be run. A repository that has
`suite: true` in the index but a single-plugin `marketplace.json` is also
rejected as inconsistent.

## 3. SDK package and `Build.exe` / `build`

Download `NinoCut-<version>-plugin-sdk.zip` from a NinoCut GitHub Release
and extract it. The flat layout is:

```text
Build.exe                  Windows builder
build                      Linux builder
README.md                  SDK quickstart
TUTORIAL.md                this guide
template/marketplace.json  working example
template/README.md
template/effect.ncut
```

The builder is a single self-contained native executable. It compiles the DSL
internally with compiled-in Rust crates; it does **not** call `rustc`, `cargo`,
any external compiler, any runtime, or the network.

### Command line

```text
Build.exe [--dir PATH] [--out PATH] [--check] [--json]
build     [--dir PATH] [--out PATH] [--check] [--json]
```

- `--dir PATH`: plugin project directory; defaults to the current directory.
- `--out PATH`: output WASM path; defaults to `<dir>/plugin.wasm`.
- `--check`: validate `marketplace.json`, README presence, and `effect.ncut`
  (including compilation) without writing any output file.
- `--json`: print exactly one deterministic machine-readable JSON object on
  stdout. In JSON mode, errors are also reported in that JSON object on stdout;
  human-readable errors otherwise go to stderr.
- `--help`, `-h`: print usage and exit 0.
- `--version`, `-V`: print the builder version and exit 0.
- `--dir=PATH` and `--out=PATH` are also accepted.

Exit codes: `0` success, `1` validation/build failure, `2` command-line usage
error. Output writes are atomic: the builder writes a temporary file in the
target directory and renames it over the output path, leaving no temporary file
on success or failure.

Examples:

```powershell
# Windows PowerShell
Copy-Item -Recurse template my-plugin
.\Build.exe --dir my-plugin --check --json
.\Build.exe --dir my-plugin
.\Build.exe --dir my-plugin --out dist\plugin.wasm --json
```

```bash
# Linux
cp -R template my-plugin
./build --dir my-plugin --check --json
./build --dir my-plugin
./build --dir my-plugin --out dist/plugin.wasm --json
```

### JSON result contract

Success (check or build):

```json
{
  "ok": true,
  "mode": "check",
  "dir": "my-plugin",
  "output": null,
  "plugin_id": "com.example.brightness",
  "plugin_name": "Brightness & Contrast",
  "effect_name": "Brightness & Contrast",
  "statements": 5,
  "locals": 2,
  "params": 2,
  "wasm_bytes": 1234,
  "diagnostics": []
}
```

For a build, `mode` is `"build"` and `output` is the written path string (set
to `null` for `--check`). No timestamps or ordering-sensitive data are emitted,
so repeated runs on the same inputs produce identical JSON text.

Failure:

```json
{
  "ok": false,
  "error": {
    "code": "invalid_dsl",
    "message": "unexpected character `@`",
    "file": "effect.ncut",
    "line": 2,
    "column": 7
  },
  "diagnostics": [
    {
      "code": "invalid_dsl",
      "message": "unexpected character `@`",
      "file": "effect.ncut",
      "line": 2,
      "column": 7
    }
  ]
}
```

Error codes include `cli_error`, `missing_file`, `invalid_metadata`,
`invalid_dsl`, `compile_error`, and `io_error`. DSL diagnostics always include
one-based `line` and `column`. Metadata JSON syntax errors include the
JSON parser line/column; semantic metadata errors identify `marketplace.json`.

## 4. DSL language reference

The file is UTF-8 text named `effect.ncut` in the project root. It contains
comments, exactly one `shader { ... }` block, and statements inside the block.

### Comments and structure

- `// ...` skips to the end of the line.
- `/* ... */` is a block comment; an unterminated comment is an error at its
  opening location.
- Top-level content is exactly one `shader { statement* }`. A second `shader`
  block or trailing tokens are errors.
- Limits: at most **1024 statements** in the block, at most **128 local
  variables**, and at most **64 parameters** declared in `marketplace.json`.
  Expressions may nest up to 64 levels; exceeding it is a diagnostic.
- Whitespace is free-form. Tokens are ASCII; strings are double-quoted.

### Statements

- `let name = expr;` declares a **mutable** float local. The name must be unique
  in the shader, must not collide with built-in variable names (`r`, `g`, `b`,
  `a`, `x`, `y`, `width`, `height`), and must be a valid identifier
  `[A-Za-z_][A-Za-z0-9_]*`. A local is visible only after its declaration and
  may be assigned again later.
- `name = expr;` assigns a float expression to a declared local or to one of
  the output channel built-ins `r`, `g`, `b`, `a`.
- `x`, `y`, `width`, and `height` are read-only; assigning them is an error.
- Statements execute in order for every pixel. There are no loops, branches,
  or side effects outside the pixel expression language; every statement is
  evaluated per output pixel.

### Built-in variables

| Name | Writable | Type | Meaning |
| --- | --- | --- | --- |
| `r`, `g`, `b`, `a` | yes | float | Current pixel channels from the original input RGBA8, normalized to `0.0..=1.0` by dividing by 255, premultiplied alpha preserved. |
| `x`, `y` | no | float | Zero-based pixel coordinates (cast from integer pixel position). |
| `width`, `height` | no | float | Image dimensions in pixels. |

At the start of each pixel, `r`, `g`, `b`, `a` hold the input channels. After
all statements, each channel is clamped to `0.0..=1.0`, multiplied by 255,
rounded to nearest (`+0.5` then truncate), and stored as RGBA8. NaN channels
become 0, positive infinity clamps to 255, and negative infinity clamps to 0;
there are no floating-point traps. Output dimensions always equal input
dimensions. The effect sees the exact bytes supplied by the caller and does not
convert color space.

### Expressions and precedence

Expressions are evaluated in f32. From lowest to highest precedence:

1. Ternary: `cond ? float_expr : float_expr` (right-associative; the condition
   must be a bool expression, and both branches must be floats).
2. `||` (bool operands, bool result)
3. `&&` (bool operands, bool result)
4. `==`, `!=` (float operands, bool result)
5. `<`, `<=`, `>`, `>=` (float operands, bool result)
6. `+`, `-` (float)
7. `*`, `/`, `%` (float)
8. Unary `-` (float) and `!` (bool)
9. Parentheses `( ... )`, decimal numeric literals, variables, `param("name")`,
   and function calls.

Numeric rules:

- Decimal literals are finite f32 decimals such as `0`, `1.5`, `.25`, `1e-3`.
  Non-finite or out-of-range literals are compile errors.
- `+ - * /` are f32 arithmetic. `%` is floating remainder:
  `a - trunc(a / b) * b`. Division or remainder by zero, overflow, and invalid
  operations produce IEEE NaN/infinity rather than traps.
- Comparisons and arithmetic require both operands to be float; logical
  `&&`, `||`, `!` require bool operands. Chained equality of booleans is not
  allowed; use `&&`/`||` on comparisons.
- Bool values may only flow into bool expressions that eventually form a
  ternary condition. A bool cannot be assigned to a local or to `r/g/b/a`, used
  as a float, or used as an arithmetic/comparison operand.
- Ternary selects between two float expressions. Only the selected branch's
  arithmetic matters; there are no side effects in expressions.

### Parameter reads: `param("name")`

`param("name")` returns a float parameter. The name must match a parameter
declared in `effect.params` in `marketplace.json`; an undeclared name is a
compile error. The argument must be a string literal.

At runtime the host passes an opaque parameter blob. Parameters are packed as
little-endian `f32` values in **declaration order** at byte offsets `0, 4, 8,
...` (parameter `i` is at offset `4*i`). For each `param`:

- If the blob is at least `offset + 4` bytes long, the builder-generated code
  reads the little-endian f32 at that offset.
- If the blob is shorter (including empty), the declared `default` from
  `marketplace.json` is used.

Extra trailing bytes are ignored. The builder embeds defaults and offsets in
the WASM module, so changing defaults requires rebuilding `plugin.wasm`.

### Neighbor sampling: `sample_r/g/b/a(dx, dy)`

`sample_r(dx, dy)`, `sample_g(dx, dy)`, `sample_b(dx, dy)`, and `sample_a(dx, dy)`
return a float channel (`0.0..=1.0`) sampled from the **original input buffer**
(the unmodified input, regardless of any assignments already made in the
shader). The sample coordinates are:

```text
sample_x = clamp(round_nearest(x + dx), 0, width - 1)
sample_y = clamp(round_nearest(y + dy), 0, height - 1)
```

`dx` and `dy` are floats rounded to the nearest integer (`f32.nearest`,
ties-to-even, same as the `round` builtin); invalid/NaN or out-of-range offsets
saturate safely before clamping. Coordinates are clamped to the image bounds, so
edges repeat edge pixels rather than failing. Sampling reads the original RGBA8
input and divides by 255. This is deterministic per pixel and supports blur,
average, sharpen, offset, and edge effects.

### Built-in functions

| Call | Arguments | Result |
| --- | --- | --- |
| `abs(x)` | 1 float | `|x|` |
| `min(a, b)` | 2 floats | smaller value (IEEE f32.min) |
| `max(a, b)` | 2 floats | larger value (IEEE f32.max) |
| `clamp(x, lo, hi)` | 3 floats | `min(max(x, lo), hi)` |
| `mix(a, b, t)` | 3 floats | `a + (b - a) * t` |
| `floor(x)` | 1 float | floor toward -infinity |
| `ceil(x)` | 1 float | ceil toward +infinity |
| `round(x)` | 1 float | nearest integer, ties-to-even (`f32.nearest`) |
| `sqrt(x)` | 1 float | square root; negative input yields NaN (safe at output) |

Unknown function names, wrong argument counts, and wrong argument types are
compile errors. `param` and `sample_*` have their own syntax above.

### Determinism and safety

The DSL has no clock, randomness, external state, imports, loops, or host calls.
Every output pixel is a deterministic function of its input pixel, the original
neighbor input pixels, pixel coordinates, dimensions, and parameter blob. The
same inputs always produce byte-identical output. The generated module
initializes memory with one page plus host-limited growth, has no imports
(no WASI, network, filesystem, process, clock, or RNG), and exports exactly
`memory`, `alloc`, `dealloc`, and `process`. The allocator is a deterministic
stack/bump allocator reused across frames; it reclaims blocks when the host
frees them in reverse allocation order (output, params, input) and tolerates
out-of-order frees.

## 5. Parameters and `--effect-params`

Parameters are declared in `marketplace.json` and read with `param("name")`.
For the template plugin, brightness and contrast can be overridden at render
time.

The CLI `--effect-params` option accepts:

1. **JSON object** mapping parameter names to numbers, for example:

   ```powershell
   ninocut render start project.json --output out.mp4 --frames 0:120 `
     --effect-plugin com.example.brightness `
     --effect-params '{"brightness":0.2,"contrast":1.1}' `
     --session-id <ID> --json
   ```

   Unknown names or non-numeric values are rejected by the CLI; omitted
   parameters use their declared defaults. The CLI packs the resulting float values in declared parameter
   order as little-endian f32 bytes.

2. **Hex blob** containing raw bytes, for example `04` for one zero byte or
   `cdcc4c3e0000803f` for `0.2f32` followed by `1.0f32`. Existing hex blobs
   remain accepted; the shader reads little-endian f32 values at declaration
   order offsets and falls back to defaults when bytes are missing.

Bool parameters, strings, and non-float parameter declarations are not
supported: all declared parameter types are `float`.

## 6. Local testing with NinoCut

Install and enable the plugin from its local project directory (the directory
containing `marketplace.json` and `plugin.wasm`):

```powershell
.\Build.exe --dir . --json
ninocut plugin install . --version 1.0.0 --json
ninocut plugin enable com.example.brightness --json
ninocut plugin list --json
```

`--version` is optional for local installs; when omitted, the local version is
recorded as `0.0.0-local`. Local install works offline without the marketplace.
Set `NINOCUT_PLUGIN_ROOT` to isolate the plugin registry during tests or
automation, and inspect the JSON envelope returned by each command.

Apply the effect while rendering an active session (replace `<ID>` with the
session id from `ninocut session start`):

```powershell
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.brightness `
  --effect-params '{"brightness":0.2,"contrast":1.1}' `
  --session-id <ID> --json
```

Useful lifecycle commands:

```powershell
ninocut plugin disable com.example.brightness --json
ninocut plugin enable com.example.brightness --json
ninocut plugin remove com.example.brightness --json
```

For a suite repository, install any nested plugin project directory offline
with `ninocut plugin install plugins/<slug> --version 1.0.0 --json` after
building `plugins/<slug>/plugin.wasm` with `Build.exe --dir plugins/<slug>`
(or `build`). The installed plugin's `marketplace.json` is the individual
`ninocut.plugin/v2` manifest; the root suite manifest is only used by the
marketplace client.

This NinoCut version requires an active `--session-id <ID>` on `render start`
and other session-scoped project/render commands; plugin registry and
marketplace commands are global and do not take a session id. Render output can
be checked with the usual NinoCut inspection/verification commands, and
`--check --json` from the builder is the fastest pre-build test loop.

## 7. Publishing releases

1. Create a GitHub repository for the plugin and push the project files
   (`marketplace.json`, `README.md`, `effect.ncut`) to its default branch.
2. Add the discovery topic:

   ```bash
   gh repo edit OWNER/REPO --add-topic NinoCut-marketplace
   ```

   You can also add `NinoCut-marketplace` in the GitHub repository settings.
3. Build the release payload:

   ```bash
   ./build --dir . --out plugin.wasm --json
   ```

4. Commit the source (do not commit unrelated build artifacts or secrets) and
   create a semantic version tag:

   ```bash
   git tag v1.0.0
   git push origin v1.0.0
   ```

5. Create a GitHub Release for that tag and attach **exactly named**
   `plugin.wasm`:

   ```bash
   gh release create v1.0.0 plugin.wasm \
     --title "Brightness & Contrast v1.0.0" \
     --notes "Initial release."
   ```

   For later versions, increment the semantic version (`v1.0.1`, `v1.1.0`,
   `v2.0.0`, ...), rebuild, and upload the new `plugin.wasm` asset to the new
   release. Prerelease tags such as `v1.2.0-beta.1` may be used; the version
   lister sorts semantic versions and marks the highest stable version as
   latest, falling back to the highest prerelease when no stable version exists.

For a **suite repository**, follow section 2 instead: root
`marketplace.json` uses `ninocut.plugin-suite/v1`, each plugin lives in
`plugins/<slug>/` with its own `marketplace.json`, `README.md`, and
`effect.ncut`, you build each plugin separately with `Build.exe --dir
plugins/<slug>`, and each `vX.Y.Z` release attaches assets named per suite
entry (for example `brightness.wasm`) rather than `plugin.wasm`. Add both
topics `NinoCut-marketplace` and `NinoCut-suite`.

The NinoCut marketplace index workflow
(`.github/workflows/plugin-marketplace.yml` in the NinoCut repository) queries
GitHub hourly for repositories with the `NinoCut-marketplace` topic and
rebuilds the main index. It records `suite: true` from topic
`NinoCut-suite` and `official: true` only for the allowlisted canonical
repository <https://github.com/theMikudev/NinoCut-MainFX>. It may take up to an
hour for a new repository or release to appear; users can refresh explicitly at
any time. Do not try to publish to a central index yourself, and do not expect
`plugin marketplace-publish` (it was removed and reports `not_implemented`).

## 8. Marketplace install and update

All marketplace network access is explicit; there are no background requests.
Commands support `--json`, use the configured GitHub API/raw bases (override
with `NINOCUT_GITHUB_API_BASE` / `NINOCUT_GITHUB_RAW_BASE` for tests or
mirrors), and cache the index under the install root or
`NINOCUT_PLUGIN_CACHE`/`--cache DIR`.

```powershell
# Refresh the cached main index (fetches only when the remote sha changed)
ninocut plugin marketplace-refresh --json

# Search the local cache; no network request
ninocut plugin search brightness --json

# Inspect a plugin from the local cache and its repository metadata
ninocut plugin marketplace-info ninocut-brightness --json

# List valid releases/tags with a plugin.wasm asset, newest semver first
ninocut plugin marketplace-versions ninocut-brightness --json

# Install the latest release, or a specific vX.Y.Z tag
ninocut plugin marketplace-install ninocut-brightness --json
ninocut plugin marketplace-install ninocut-brightness --version v1.0.0 --json

# Official suite: inspect/install a specific plugin by id; --plugin is required
ninocut plugin marketplace-info NinoCut-MainFX --json
ninocut plugin marketplace-versions NinoCut-MainFX --json
ninocut plugin marketplace-install NinoCut-MainFX --plugin com.example.brightness --json
ninocut plugin marketplace-install NinoCut-MainFX --plugin com.example.brightness --version v1.0.0 --json

# Update an installed marketplace plugin by installed plugin id; enabled state is preserved
ninocut plugin marketplace-update com.example.brightness --json
ninocut plugin marketplace-update com.example.brightness --version v1.1.0 --json
```

`<name-or-repository>` accepts the GitHub repository name, `OWNER/REPO`, or the
repository URL. Ambiguous duplicate names list candidates instead of guessing.
Search output exposes `official` and `suite`; `marketplace-info` adds `kind`
(`effect` or `suite`), `official`, and `suite`, keeps `manifest` for a
single effect, and for a suite omits `manifest` and returns `suite_metadata`
with `name`/`description` and a `plugins` array of `id`/`name`/`effect`/
`params`/`asset`. `marketplace-versions` for a suite lists valid
`vX.Y.Z` releases containing at least one suite asset, sorted newest semver
first, with all assets listed and latest marked as the highest stable release
(fallback highest prerelease).

Marketplace install/update fetch the repository's `marketplace.json` and verify
the selected release asset's GitHub digest SHA-256 when present, BLAKE3 payload
checksum, WASM header, and size, then replace the installed payload atomically
with rollback on failure. Single-effect plugins use fixed `plugin.wasm`;
suite plugins require `--plugin ID` on install (missing/unknown ids list
available ids; single-effect repositories reject `--plugin`) and require the
chosen release to contain that suite asset. Installed metadata records the local
id, version/tag, repository, release `asset` file name (when present), checksum,
and enabled state. For suite updates, `latest` selects the highest stable
release containing the plugin's asset (fallback highest prerelease containing
it). Local `plugin install <path>`, `plugin list`, `plugin enable`,
`plugin disable`, and `plugin remove` remain available offline.

## 9. Security and sandbox model

- Plugins are **effect-only** and **WASM-only**. Native libraries/DLLs, Web/JS
  plugins, importer/exporter/codec/renderer/timeline/scene-node/inspection/
  asset-provider plugin types, permission grants, Ed25519 marketplace trust
  keys, and `marketplace-publish` are not part of this plugin system.
- The compiled module is self-contained: it has **no imports** (no WASI, no
  network, no filesystem, no process spawning, no clock, no randomness, no
  host calls other than what the ABI permits; the builder emits no imports at
  all). It exports only `memory`, `alloc`, `dealloc`, and `process`.
- The host enforces budgets on module size, linear memory, table elements,
  input/output/parameter sizes, dimensions, and per-call fuel. Memory growth is
  limited by the host. A trap or guest failure is reported as a typed host
  error; a poisoned instance is not reused.
- Effects are deterministic per pixel and operate only on the supplied RGBA8
  input and opaque parameter blob. They cannot read user files, spawn
  processes, or make network requests.
- Installation and updates validate single `ninocut.plugin/v2` manifests or
  `ninocut.plugin-suite/v1` suite manifests (including nested effect manifests,
  unique ids/assets, and safe `.wasm` asset basenames), WASM headers, asset
  digests, and checksums. Suite metadata is accepted only for repositories
  marked `suite: true` in the cached marketplace index (topic
  `NinoCut-suite` plus `NinoCut-marketplace`). Treat plugin repositories and
  release assets as untrusted input until reviewed. Do not embed secrets,
  tokens, or personal data in plugin metadata or release assets.
- The builder validates metadata, README presence, and DSL before writing
  output; `--check` is safe for CI and agent loops.

## 10. Labels, notices, and AI-agent usage

- **Labels**: GitHub topics are the discovery labels for the marketplace. The
  required topic is `NinoCut-marketplace`; multi-effect suite repositories
  must also add `NinoCut-suite` (and the official canonical repository
  `theMikudev/NinoCut-MainFX` is allowlisted as `official`). Add descriptive
  topics (for example `video-effects`, `ninocut`) as extra labels but never
  omit the required ones. The GitHub repository name is the label shown in the
  marketplace index; the repository `marketplace.json` name,
  `effect.name`, and plugin `id` are the human-readable display names and
  stable plugin identity. Keep them consistent and do not rename `id` after
  publishing—installed plugins and render commands reference it.
- **Notices**: state the license in `marketplace.json` (`license`) and in the
  repository README. Preserve third-party license notices for any assets or
  code you redistribute, and do not claim endorsement by NinoCut or third
  parties. The README and `effect.description` are shown to users and agents;
  keep descriptions accurate about what the effect does, its parameters, and
  whether alpha is preserved.
- **AI-agent usage**: NinoCut is designed for AI agents to author, test, and
  automate plugins. Agents should read this tutorial, copy `template/`, keep
  edits small, and use the builder's deterministic `--check --json` /
  build `--json` output to iterate without parsing prose. Use `--json` on
  `ninocut plugin ...` and render commands, treat `ok:false` and diagnostics
  as authoritative failures, and never invent a successful build when the
  builder exits non-zero. Agents publishing single plugins should create the
  `vX.Y.Z` tag and `plugin.wasm` release asset, and agents publishing suites
  should create the `vX.Y.Z` tag and one asset per suite entry, using explicit
  commands (or `gh`) only when the user asks to publish. Use the explicit
  marketplace refresh/search/info/versions/install/update commands rather than
  assuming network access. Agents should never install unreviewed plugins or request
  permission changes outside this effect-only model; the safest default is to
  validate locally with `--check`, install the local directory, and render a
  small test frame before recommending a release.

## 11. Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `missing required file marketplace.json` | `marketplace.json` is not in `--dir` (or the default current directory). Check the path and filename case. |
| `missing required README.md (or readme.md)` | Add `README.md` or `readme.md` at the project root. The builder matches readme names case-insensitively, but the file must exist. |
| `missing required file effect.ncut` | Add the shader source at the project root; the filename is fixed. |
| `invalid_metadata ... schema` | `"schema"` must be exactly `"ninocut.plugin/v2"`. Old `v1` manifests are not accepted by the builder. |
| `invalid_metadata ... type` | `"type"` must be `"effect"`; other plugin types are not supported. |
| `invalid_metadata ... id` | Use 1–128 ASCII characters from `[A-Za-z0-9._:-]` and remove `..`, spaces, or slashes. |
| `invalid_metadata ... default/min/max` | Ensure all numbers are finite f32 values, `min <= max`, and `default` is inside the declared bounds. |
| `invalid_dsl ... line/column` | Fix the reported line and column. Typical causes: missing semicolon/brace, `=` instead of `==`, single `&`/`|`, or an unterminated comment/string. |
| `unknown parameter "x"` | Declare `x` under `effect.params` in `marketplace.json` and rebuild; parameter names are case-sensitive. |
| `unknown function "sin"` | Only the built-ins listed in section 4 exist. Use arithmetic, `sample_*`, and the listed functions. |
| `assignment value must be a float` / `ternary condition must be a bool` | Booleans cannot be stored in variables or used as floats; put comparisons/logical expressions directly in a ternary condition. |
| `cannot assign to read-only built-in x` | Only `r`, `g`, `b`, `a`, and declared locals are writable. |
| `operator ... requires bool operands` | `&&`, `||`, and `!` accept only bool expressions such as comparisons; use `clamp`/`mix` for numeric conditional math and a ternary for branching. |
| Output looks wrong for transparent pixels | Input channels are premultiplied alpha normalized `0..1`. Remember that RGB edits may need to respect premultiplication and alpha. |
| Build fails with `cannot write` / permission error | Ensure the output directory is writable and the output path is not a directory or open/locked file. `--check` writes nothing. |
| `marketplace-versions` shows no versions / `marketplace-install` fails | The tag must look like `vX.Y.Z`. Single-plugin releases need a `plugin.wasm` asset; suite releases need at least one asset named by a suite entry. Check the repository topic `NinoCut-marketplace`, refresh the index, and check the error for the missing asset name. |
| Suite install/update says `--plugin` is required or unknown | Suite repositories require `plugin marketplace-install <target> --plugin ID`; run `marketplace-info <target> --json` and read `suite_metadata.plugins[].id`. Single-effect repositories reject `--plugin`. |
| `plugin.marketplace.suite_not_indexed` | The repository's root `marketplace.json` is a suite but its cached index entry lacks `suite: true`. Add topics `NinoCut-suite` and `NinoCut-marketplace`, then run `ninocut plugin marketplace-refresh --json`. |
| Suite release has no asset for the selected plugin | The chosen tag does not contain the suite entry's asset (for example `brightness.wasm`). Attach the asset to the release, choose a tag that includes it, or use `latest` on update to select the newest release containing it. |
| Suite manifest rejected | Validate `schema` is `ninocut.plugin-suite/v1`, `plugins` is non-empty (max 256), each nested `manifest` is a valid `ninocut.plugin/v2` effect, plugin ids and resolved assets are unique, and each `asset` is a safe `.wasm` basename (no path separators/`..`); omitted `asset` defaults to `<id>.wasm` only when safe. |
| New release not found in marketplace | Run `ninocut plugin marketplace-refresh --json` explicitly; the index workflow runs hourly and network access is never automatic. |
| `--effect-params` JSON rejected | Pass a JSON object with declared float parameter names and numeric values, e.g. `{"brightness":0.2}`. The raw hex blob form is also accepted. |
| Plugin fails to load/run | Confirm the builder produced `plugin.wasm` from the current sources, install/enable it locally, inspect the typed CLI error, and check parameter sizes/dimensions against host limits. |