# NinoCut plugin development tutorial

NinoCut plugins are small, self-contained **effect** plugins. One plugin
provides exactly one effect, written in the `.ncut` mini-shader DSL, compiled
by the self-contained SDK builder to a standalone WebAssembly module, and
executed inside NinoCut's sandboxed `wasmtime` host. There is no
native-library plugin path, no plugin permissions system, and no runtime
toolchain requirement on the creator's side.

Two manifest/ABI generations exist:

- `ninocut.plugin/v3` + `ninocut.effect/v2` (recommended): typed and
  animatable parameters, presets, extra inputs, output formats, custom output
  dimensions and bounds, optional persistent per-instance state
  (`effect.state_bytes`), plugin-shipped `SKILL.md` skills, and the rich v3
  DSL.
- `ninocut.plugin/v2` + `ninocut.effect/v1` (legacy, still supported):
  float-only parameters, one RGBA8 input/output, and the straight-line v2
  shader DSL.

This document is also shipped as `TUTORIAL.md` inside the plugin SDK package.
Read it completely before publishing a plugin.

> **Official effect plugins are not bundled with NinoCut.** Effects such as
> glow, deep glow, and drop shadow, and the rest of the roughly 1,100-effect
> official MainFX suite, must be installed explicitly with
> `ninocut plugin install-official --json` (or via the installer prompt).
> Built-in `node effect` types `blur`/`shadow`/`color_adjust`/`glow` are
> separate **HTML/CSS parse effects** (`html_parse`), not plugin effects.

## 1. Repository requirements

A NinoCut plugin repository has these required files at its root:

| Path | Required | Purpose |
| --- | --- | --- |
| `marketplace.json` | yes | Plugin metadata, schema `ninocut.plugin/v3` (or legacy `ninocut.plugin/v2`) |
| `README.md` (or `readme.md`, matched case-insensitively) | yes | Human/AI documentation checked by the builder |
| `effect.ncut` | yes | The effect shader source |
| `SKILL.md` and/or `skills/<slug>/SKILL.md` | optional | Agent guidance listed in manifest `skills` |
| `plugin.wasm` | release only | Built WASM payload; attach to GitHub Releases (or ship the builder's `.ncx` package as `plugin.ncx`) |

Additional repository rules:

- **Repository name**: choose a clear GitHub repository name such as
  `ninocut-brightness`. The marketplace index uses the GitHub repository name as
  the entry `name`; the plugin `id` in `marketplace.json` is separate and stable.
- **GitHub topic**: set the repository topic `NinoCut-marketplace`. This is the
  discovery label that the NinoCut marketplace index workflow searches for.
- **Release tags**: use `vX.Y.Z` semantic-version tags, for example `v1.0.0`.
  Optional prerelease/build suffixes are accepted by the version lister, but
  `v<major>.<minor>.<patch>` is the simplest stable form.
- **Release asset**: upload the builder's `.ncx` package with asset name
  `plugin.ncx` (or safe `<id>.ncx`), or the built WASM payload with fixed
  asset name `plugin.wasm`, to every GitHub Release. Only releases with one
  of those installable assets appear in the version list. Selection priority
  is `plugin.ncx`, then `<id>.ncx`, then `plugin.wasm`.
- **No prebuilt binaries required in git**: do not commit `plugin.wasm` unless
  you want to; release assets and the builder output are enough. The SDK itself
  must not need network access or a Rust toolchain.

### Manifest `ninocut.plugin/v3`

JSON Schema:
[`schemas/plugin-manifest-v3.schema.json`](../schemas/plugin-manifest-v3.schema.json).

Required top-level fields: `schema`, `id`, `name`, `type`, and `effect`.
Optional top-level fields: `description`, `author`, `license`, and
`skills`.

- `schema` must be exactly `"ninocut.plugin/v3"`.
- `id` is a stable NinoCut-style id with the same validation as node ids:
  1–128 bytes, ASCII letters/digits plus `.`, `_`, `:`, `-`, and no `..`.
  Use reverse-domain style ids such as `com.example.glow`.
- `name` must be non-empty (max 200 bytes).
- `type` must be `"effect"`.
- `skills` is optional: at most 16 safe relative paths, each exactly
  `SKILL.md` or `skills/<slug>/SKILL.md` where `slug` matches
  `[a-z0-9][a-z0-9-]*`.
- `effect` is exactly one object:
  - `name` is required and non-empty (max 200 bytes).
  - `description` is optional.
  - `media` is optional: `"image"` (default when omitted) or `"audio"`
    (ABI `ninocut.audio-effect/v1`; `inputs` must be empty/omitted and
    `output` is ignored). Unknown media values are rejected and legacy v2
    stays image-only.
  - `state_bytes` is optional: unsigned integer default `0`, maximum
    `1048576` (1 MiB), allowed for v3 image and audio manifests. It declares
    the persistent per-instance state buffer in bytes and must exactly equal
    `4 * total state floats` declared in the DSL `state` arrays (0 when no
    `state` arrays exist). Legacy v2 rejects non-zero `state_bytes`.
  - `fuel_limit` is optional for v3: unsigned integer in
    `10000..=16000000000` overriding the default per-call fuel ceiling
    (`EffectLimits::max_fuel`, default 2,000,000,000; CLI
    `--effect-fuel-limit` takes precedence). Legacy v2 rejects
    `effect.fuel_limit`.
  - `params` is optional: at most 256 parameters in declaration order.
  - `inputs` is optional: at most 16 extra inputs in declaration order.
  - `output` is optional: declared output formats and dimensions policy
    (`formats`, `dimensions: "same"|"custom"`); custom DSL output dimensions
    or bounds require `"dimensions": "custom"` and the chosen format listed in
    `formats`.
  - `presets` is optional: named parameter sets for `--effect-preset`.
- Unknown fields are rejected.

#### Parameters and all v3 types

Each parameter has `name` matching `[A-Za-z_][A-Za-z0-9_]*` and unique,
`type`, required `default`, and optional metadata `description`, `label`,
`group`, `unit`, `ui`, `options` (enum only: 1..=64 unique non-empty
strings), `animatable` (default true), and `min`/`max` (float/int only:
finite f32 with `min <= default <= max`).

| Type | `default` shape | Notes |
| --- | --- | --- |
| `float` | finite JSON number (f32 range) | optional finite `min`/`max` |
| `int` | integer in i32 range | optional finite `min`/`max` |
| `bool` | `true` / `false` | read as 0/1 by legacy `param()` |
| `enum` | string in `options` | options required, 1..=64 unique non-empty strings |
| `color` | `"#rrggbb"`, `"#rrggbbaa"`, or 3-4 finite numbers | 3 numbers imply alpha 1 |
| `vec2` | array of 2 finite numbers | |
| `vec3` | array of 3 finite numbers | |
| `vec4` | array of 4 finite numbers | |
| `curve` | 2..=16 `[x, y]` finite pairs | non-decreasing x |
| `gradient` | 2..=8 `{"position": 0..=1, "color": <color>}` objects | non-decreasing positions |
| `lut` | `"identity"` or 2..=64 colors | expanded linearly to 64 RGBA entries |
| `matrix` | 16 finite numbers or 4x4 nested arrays | row-major |
| `path` | 0..=64 `[x, y]` finite pairs | |

Example manifest declaring every parameter type:

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.types",
  "name": "All Parameter Types",
  "type": "effect",
  "description": "Demonstrates every v3 parameter type.",
  "author": "Example",
  "license": "MIT",
  "effect": {
    "name": "All Parameter Types",
    "params": [
      { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0, "label": "Intensity", "group": "Main", "unit": "x", "ui": "slider", "animatable": true },
      { "name": "quality", "type": "int", "default": 2, "min": 1, "max": 4, "animatable": false },
      { "name": "invert", "type": "bool", "default": false },
      { "name": "mode", "type": "enum", "default": "screen", "options": ["screen", "add"], "description": "Blend mode." },
      { "name": "tint", "type": "color", "default": "#ffcc88" },
      { "name": "center", "type": "vec2", "default": [0.5, 0.5] },
      { "name": "direction", "type": "vec3", "default": [0.0, 1.0, 0.0] },
      { "name": "bounds", "type": "vec4", "default": [0.0, 0.0, 1.0, 1.0] },
      { "name": "ease", "type": "curve", "default": [[0.0, 0.0], [0.5, 1.0], [1.0, 1.0]] },
      { "name": "ramp", "type": "gradient", "default": [{ "position": 0.0, "color": "#000000" }, { "position": 1.0, "color": "#ffffff" }] },
      { "name": "grade", "type": "lut", "default": "identity" },
      { "name": "transform", "type": "matrix", "default": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1] },
      { "name": "outline", "type": "path", "default": [[0.0, 0.0], [0.5, 0.5], [1.0, 0.0]] }
    ]
  }
}
```

#### Rich glow manifest with inputs, output, presets, and skills

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.glow",
  "name": "Glow",
  "type": "effect",
  "description": "Adds a soft blurred glow around bright pixels.",
  "author": "Example",
  "license": "MIT",
  "skills": ["SKILL.md", "skills/glow-tips/SKILL.md"],
  "effect": {
    "name": "Glow",
    "description": "Blurs the source and blends it back over the original image.",
    "params": [
      {
        "name": "intensity", "type": "float", "default": 1.0,
        "min": 0.0, "max": 4.0, "description": "Glow strength.",
        "label": "Intensity", "group": "Main", "unit": "x",
        "ui": "slider", "animatable": true
      },
      {
        "name": "tint", "type": "color", "default": "#ffffff",
        "description": "Glow color multiplier."
      }
    ],
    "inputs": [
      { "name": "matte", "role": "matte", "required": false, "description": "Optional glow mask." }
    ],
    "output": { "formats": ["rgba8", "rgba32f"], "dimensions": "same" },
    "presets": [
      { "name": "soft", "description": "Subtle glow.", "params": { "intensity": 0.5 } },
      { "name": "bold", "description": "Strong glow.", "params": { "intensity": 2.0, "tint": [1.0, 0.8, 0.6, 1.0] } }
    ]
  }
}
```

A minimal v3 manifest can be as small as:

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.brightness",
  "name": "Brightness & Contrast",
  "type": "effect",
  "effect": {
    "name": "Brightness & Contrast",
    "params": [
      { "name": "brightness", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 },
      { "name": "contrast", "type": "float", "default": 1.0, "min": 0.0, "max": 2.0 }
    ]
  }
}
```

#### Inputs and output

`effect.inputs` is optional (max 16, declaration order). Each entry has
`name` (identifier, unique, must not be `"source"`), `role`, optional
`required` (default false), and optional `description`. Roles:
`image`, `matte`, `map`, `background`, `previous_frame`, `next_frame`,
`data`. At most one `previous_frame` and one `next_frame` may be declared.
Implicit input 0 is `source` (role source, RGBA8 premultiplied); image roles
are RGBA8 premultiplied and `data` inputs are raw bytes.

`effect.output` is optional: `formats` is a non-empty subset of
`rgba8`/`rgba32f` (default `["rgba8"]`), and `dimensions` is `"same"` or
`"custom"` (default `"same"`). A `"custom"` manifest must list the format
chosen by the DSL `output { format = ...; }` block and is required whenever
the DSL uses width/height expressions not statically equal to the source
dimensions or non-zero `offset_x`/`offset_y`. The SDK builder rejects custom
output expressions under a `"same"` manifest with `invalid_dsl` diagnostics
mentioning dimensions/custom; legacy `output rgba8;`/`output rgba32f;`
works with both modes. At runtime the host validates the guest result
descriptor format, dimensions, bounds, and limits (max dimension 16384, 256 MiB
output, width*height overflow) against the manifest and exposes descriptor
`width`/`height` and `bounds: Some((bounds_x, bounds_y))` on
`EffectOutput`; a `"same"` manifest rejects changed dimensions.

#### Presets

Each preset has required `name`, required `params` object mapping declared
parameter names to typed values, and optional `description`. At render time
`--effect-preset NAME` applies the declared preset first, then
`--effect-params` JSON overrides apply on top. Unknown preset or parameter
names and invalid value types are typed errors.

#### Animation keyframes

Any animatable scalar/int/bool/enum/color/vec2/vec3/vec4 parameter accepts:

```json
{"keyframes":[{"frame":0,"value":0.0},{"frame":30,"value":1.0}],"interpolation":"ease"}
```

Frames are strictly increasing non-negative u64 values.
`interpolation` is `linear` (default), `step`, or `ease` (smoothstep). Int
values are rounded; bool/enum use step semantics; color and vector components
interpolate componentwise; bounds are checked on every keyframe value.
`curve`, `gradient`, `lut`, `matrix`, and `path` reject keyframes, and
non-animatable parameters reject keyframes. At each rendered frame the host
packs the sampled parameter blob for that frame (`bytes_at(frame)`); static
values use frame 0.

#### Audio effects (`effect.media = "audio"`)

Audio plugins declare `"media": "audio"` and use the audio DSL. `inputs`
must be empty or omitted, `output` is ignored, and typed params/presets/skills
work as for image plugins. Example manifest:

```json
{
  "schema": "ninocut.plugin/v3",
  "id": "com.example.audiogain",
  "name": "Audio Gain",
  "type": "effect",
  "description": "Multiplies interleaved audio samples by a gain parameter.",
  "author": "Example",
  "license": "MIT",
  "effect": {
    "name": "Audio Gain",
    "media": "audio",
    "params": [
      { "name": "gain", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0 }
    ],
    "presets": [
      { "name": "loud", "params": { "gain": 2.0 } }
    ]
  }
}
```

```text
audio {
  out = out * param("gain");
}
```

The builder emits ABI `ninocut.audio-effect/v1` with `process_audio` instead of
`process_v2`. Manifest JSON reports `"media": "audio"`.

### Legacy manifest `ninocut.plugin/v2`

Legacy v2 plugins remain fully supported and use ABI `ninocut.effect/v1`.
Required top-level fields: `schema` (`"ninocut.plugin/v2"`), `id`, `name`,
`type` (`"effect"`), and `effect`. Optional top-level fields:
`description`, `author`, `license`. `effect` has required non-empty
`name`, optional `description`, and optional `params` (max 64). Each legacy
parameter is `type: "float"` with required finite f32 `default`, optional
finite `min`/`max` with `min <= default <= max`, and optional
`description`. Unknown fields and old v1 shapes are rejected.

Legacy v2 example `marketplace.json`:

```json
{
  "schema": "ninocut.plugin/v2",
  "id": "com.example.legacybrightness",
  "name": "Legacy Brightness",
  "type": "effect",
  "effect": {
    "name": "Legacy Brightness",
    "params": [
      { "name": "brightness", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 }
    ]
  }
}
```

Legacy v2 `effect.ncut` (single `shader` block, float-only):

```text
shader {
  let brightness = param("brightness");
  r = clamp(r + brightness, 0.0, 1.0);
  g = clamp(g + brightness, 0.0, 1.0);
  b = clamp(b + brightness, 0.0, 1.0);
}
```

### Plugin skills (`SKILL.md` files)

A v3 plugin can ship agent guidance that NinoCut hands to AI editors through
`--get-skills`. The manifest `skills` array lists safe relative paths, each
exactly `SKILL.md` (root skill) or `skills/<slug>/SKILL.md` where `slug`
matches `[a-z0-9][a-z0-9-]*`. Paths must be relative with no `..`,
backslashes, or absolute prefixes. Each file must be non-empty UTF-8, at most
256 KiB, with total size at most 1 MiB for the plugin.

Skill files are Markdown instructions for agents (what the effect is good for,
recommended presets/parameter ranges, examples). A typical file:

```markdown
---
name: glow-usage
description: When and how to use the Example Glow effect.
---

# Example Glow

Use `com.example.glow` for soft bloom on titles and light sources.

## Recommended settings

- `intensity` 0.5-1.5 for titles; `--effect-preset soft` is a good start.
- Animate `intensity` with `ease` keyframes over 15-30 frames for a fade-in.
- Pass `--effect-input matte=matte.png` to limit the glow region.
```

The SDK builder validates that listed skill files exist and fit the limits.
Local and marketplace installs copy them into the installed plugin directory
and record `skills` in `installed.json` (omitted when empty).
`ninocut --get-skills --dir PATH` writes the bundled skills plus enabled
installed plugin skills as `skills/plugin-<safe-id>/SKILL.md` (root) or
`skills/plugin-<safe-id>-<slug>/SKILL.md`. Disabled plugins contribute no
skills; with no enabled plugin skills the output stays at `written: 9`,
`skills: 8`.

### Native `.ncx` plugin packages (`ninocut.plugin-package/v1`)

A `.ncx` file is a ZIP-compatible native plugin package for one effect-only
plugin. It is an offline, self-contained distribution format around the same
sandboxed WebAssembly effect model: no native DLLs, Web/JS plugins, external
runtime, or capability grants are added. The schema is
[`schemas/plugin-ncx.schema.json`](../schemas/plugin-ncx.schema.json).

Archive layout (files only, no directory entries):

| Entry | Required | Purpose |
| --- | --- | --- |
| `manifest.json` | yes | Package wrapper (`ninocut.plugin-package/v1`) |
| `effect.wasm` | yes | Compiled effect-only WebAssembly module (same validation as `plugin.wasm`) |
| `README.md` | no | UTF-8 plugin documentation |
| `SKILL.md`, `skills/<slug>/SKILL.md` | no | Skill files listed in the embedded v3 manifest `skills` |
| `assets/...` | no | Presets/resources, safe relative paths below `assets/` |

`manifest.json` embeds the full existing `ninocut.plugin/v3` or legacy
`ninocut.plugin/v2` manifest under `plugin` and adds package/effect semver
metadata. The optional `effect_wasm` object declares expected `size`,
`blake3`, and `sha256` digests for `effect.wasm`; when present, both digests
and the size are verified against the embedded WASM. Future package
capabilities use a new wrapper schema version.

```json
{
  "schema": "ninocut.plugin-package/v1",
  "version": "1.0.0",
  "effect_version": "1.0.0",
  "plugin": {
    "schema": "ninocut.plugin/v3",
    "id": "com.example.glow",
    "name": "Glow",
    "type": "effect",
    "skills": ["SKILL.md"],
    "effect": { "name": "Glow", "params": [] }
  },
  "effect_wasm": {
    "size": 1234,
    "blake3": "<64 lowercase hex>",
    "sha256": "<64 lowercase hex>"
  }
}
```

`effect_version` defaults to `version` when omitted. Package tags recorded
on install are `v<version>`. Skills require a v3 manifest `skills` list
(the legacy v2 manifest has no `skills` field).

Validation treats packages as untrusted archives:

- Only safe package-relative ASCII paths with `[A-Za-z0-9._-]` segments are
  accepted; `..`/`.` segments, empty segments, absolute paths, backslashes,
  drive prefixes/colons, control characters, and Windows reserved device names
  are rejected.
- Directory entries, symlinks, encrypted entries, duplicate or case-colliding
  entry names, missing required entries, and unexpected entries (including
  DLL/executable files or undeclared skill files) are rejected.
- Bounds: max 256 entries, 32 MiB archive size, 32 MiB total uncompressed
  payload, 16 MiB `effect.wasm`, 1 MiB `manifest.json`/`README.md`, 256 KiB
  per skill (1 MiB total), 4 MiB per asset, 8 MiB total assets.
- `manifest.json`, `README.md`, skills, and the embedded plugin manifest are
  strict UTF-8 / validated JSON and reuse `PluginManifest` validation.

CLI usage:

```powershell
ninocut plugin inspect my-effect.ncx --json              # non-mutating summary
ninocut plugin install my-effect.ncx --json              # atomic install
ninocut plugin list --json                               # compact index (paths, no skill text)
ninocut --get-skills --dir .\skills --json               # delivers embedded skills
ninocut plugin remove com.example.glow --json            # uninstall
```

`plugin inspect` validates the archive without touching the registry and
returns `format`, `schema`, `version`, `effect_version`, `tag`, package and
WASM `size`/`blake3`/`sha256`, `id`, `name`, `plugin_schema`, `effect`,
the full embedded `manifest`, `readme`, `skills`, `assets`, and sorted
`files` entries (path, kind, size, BLAKE3, SHA-256).

`plugin install <file.ncx>` installs atomically through the existing plugin
registry; `--version` is rejected because the package manifest owns the
version. Installing an `.ncx` for an already-installed plugin id atomically
updates it and preserves the enabled state (legacy directory installs keep
their `already_installed` behavior). The installed record stores `version`
(package version), `tag` (`v<version>`), BLAKE3 `checksum` of
`plugin.wasm`, and a `package` provenance object with `format`, `version`,
optional `effect_version`, archive BLAKE3 `checksum`, archive `sha256`, and
recorded `assets`. `marketplace.json`, `plugin.wasm`, `README.md`, declared
skills, and `assets/...` are extracted into the installed plugin directory.
The registry verifies installed assets on read; `InstalledPlugin::read_asset`
exposes bounded reads of recorded `assets/...` files only (rooted in the
installed package directory, rejecting symlinks/unrecorded paths/traversal).
The SDK builder packages `plugin.wasm`, `marketplace.json`, `README.md`,
declared skills, and project `assets/` into `plugin.ncx` automatically
(see section 3). GitHub Releases may ship that package as `plugin.ncx` or
`<id>.ncx` for single-effect repositories, or as a safe `.ncx` asset
declared by a suite entry. Marketplace install/update verifies the release
digest, size, and package, records repository/asset provenance, and installs
the package metadata, README, skills, and assets atomically; expected package
id and version/tag must match the repository metadata and release tag.

## 2. Multi-effect suite repositories (official NinoCut-MainFX)

There are two repository formats:

1. **Single-effect plugin** (section 1): root `marketplace.json` schema
   `ninocut.plugin/v3` (or legacy `ninocut.plugin/v2`), one effect, topic
   `NinoCut-marketplace`, releases tagged `vX.Y.Z` carrying `plugin.ncx`
   (preferred), safe `<id>.ncx`, or legacy `plugin.wasm`.
2. **Multi-effect suite**: root `marketplace.json` schema
   `ninocut.plugin-suite/v1` listing multiple effect plugins, each plugin in
   its own `plugins/<slug>/` project (or the directory named by the entry
   `path`), topics `NinoCut-marketplace` **and** `NinoCut-suite`, and
   releases tagged `vX.Y.Z` carrying one safe `.wasm` or `.ncx` asset per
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
    glow/
      marketplace.json              per-plugin ninocut.plugin/v3 manifest
      README.md                     per-plugin required README
      effect.ncut                   per-plugin shader source
      SKILL.md                      optional root skill listed in manifest.skills
      skills/
        glow-tips/
          SKILL.md                  optional named skill listed in skills
    brightness/
      marketplace.json              legacy ninocut.plugin/v2 manifest allowed
      README.md
      effect.ncut
```

Root `marketplace.json` is the suite manifest; it is **not** a
`ninocut.plugin/v3` document. Each plugin project directory is a complete
plugin project with its own `marketplace.json` (schema `ninocut.plugin/v3` or
legacy `ninocut.plugin/v2`), `README.md` (or `readme.md`), `effect.ncut`,
and optional `SKILL.md` files listed in its `skills`. The nested `manifest`
objects in the root suite manifest must match the individual plugin manifests
(including `id`, `name`, `effect`, params, inputs/output, presets, skills, and
all other fields). Each plugin project is validated and built independently
with the SDK builder; there is no root `effect.ncut`.

### Root suite manifest (`ninocut.plugin-suite/v1`)

JSON Schema:
[`schemas/plugin-suite.schema.json`](../schemas/plugin-suite.schema.json).

Required fields: `schema` (must be exactly `"ninocut.plugin-suite/v1"`),
non-empty `name`, and `plugins` (non-empty array, no plugin-count cap; bounded only by the suite metadata size limit).
Optional fields: `description`, `author`, `license`.

Each entry in `plugins` is an object with:

- `manifest`: required full `ninocut.plugin/v3` **or**
  `ninocut.plugin/v2` effect manifest. Nested manifests follow every rule of
  their schema version: `type` must be `"effect"`, `effect.name`
  non-empty, valid plugin id, valid typed params, etc. Old/non-effect
  manifests and unknown fields are rejected.
- `asset`: optional safe release asset basename ending in `.wasm` or
  `.ncx`. Allowed characters are ASCII `[A-Za-z0-9_-]` for the first
  character followed by `[A-Za-z0-9._-]`, maximum 128 bytes, and the name
  must not contain path separators or `..`. When omitted, the asset name
  defaults to `<plugin id>.wasm` if that name is safe; if the default is
  unsafe (for example an id containing `:` or an overlong id) validation
  fails and you must set an explicit safe `asset`.
- `path`: optional safe relative plugin project directory within the suite
  repository, maximum 256 bytes, default `""`. It may be empty or `.` or a
  relative path such as `plugins/glow`; paths containing `..`, backslashes,
  or absolute prefixes are rejected. Raw GitHub fetches for that plugin's
  project files are prefixed with `path`, and the plugin's manifest `skills`
  paths are relative to that project directory.

Validation also rejects unknown fields/schema, empty suites, duplicate plugin
ids, duplicate resolved asset file names (case-insensitive), and non-effect
nested manifests. Plugin order in the array is preserved deterministically and
is the order shown by `marketplace-info`. v3 suite plugins are installed from
the suite manifest with their own asset, exactly like v2 suite plugins.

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
      "asset": "glow.wasm",
      "path": "plugins/glow",
      "manifest": {
        "schema": "ninocut.plugin/v3",
        "id": "com.example.glow",
        "name": "Glow",
        "type": "effect",
        "skills": ["skills/glow-tips/SKILL.md"],
        "effect": {
          "name": "Glow",
          "params": [
            { "name": "intensity", "type": "float", "default": 1.0, "min": 0.0, "max": 4.0 }
          ],
          "output": { "formats": ["rgba8"], "dimensions": "same" }
        }
      }
    },
    {
      "asset": "brightness.wasm",
      "path": "plugins/brightness",
      "manifest": {
        "schema": "ninocut.plugin/v3",
        "id": "com.example.brightness",
        "name": "Brightness & Contrast",
        "type": "effect",
        "effect": {
          "name": "Brightness & Contrast",
          "params": [
            { "name": "brightness", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 }
          ]
        }
      }
    }
  ]
}
```

The corresponding `plugins/glow/marketplace.json` contains only the nested
`manifest` object (schema `ninocut.plugin/v3`), and
`plugins/brightness/marketplace.json` contains its nested manifest. Each
plugin directory also has its own `README.md`, `effect.ncut`, and any skill
files listed in its manifest.

### Building suite plugins and release assets

Extract `NinoCut-<version>-plugin-sdk.zip` as usual and run the SDK builder
once per plugin project. Each plugin produces its own WASM payload; name the
release asset according to the suite entry:

```powershell
# Check and build each nested plugin project independently
.\Build.exe --dir plugins\glow --check --json
.\Build.exe --dir plugins\glow --out dist\glow.wasm --json
.\Build.exe --dir plugins\brightness --check --json
.\Build.exe --dir plugins\brightness --out dist\brightness.wasm --json
```

```bash
./build --dir plugins/glow --check --json
./build --dir plugins/glow --out dist/glow.wasm --json
./build --dir plugins/brightness --check --json
./build --dir plugins/brightness --out dist/brightness.wasm --json
```

Release tags are `vX.Y.Z` (valid semver). Attach the assets with exactly the
names declared in the suite entries (or the safe default `<id>.wasm`), for
example `glow.wasm` and `brightness.wasm`, or rename a plugin's builder
`plugin.ncx` to a declared `.ncx` asset name such as `glow.ncx` (instead of
the single-plugin fixed `plugin.wasm`):

```bash
gh release create v1.0.0 dist/glow.wasm dist/brightness.wasm \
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

### Builder behavior for v2 vs v3

The builder routes by the manifest `schema` field:

- `ninocut.plugin/v2`: legacy compiler, unchanged. Validates the float-only
  v2 manifest, requires `effect.ncut` with exactly one `shader { ... }` block
  using the v2 DSL, and emits an ABI `ninocut.effect/v1` module exporting
  `process`.
- `ninocut.plugin/v3`: rich compiler. Validates all v3 fields (typed param
  defaults/bounds/options, media, `effect.state_bytes`, inputs, output,
  presets, animation metadata, safe skill paths), validates that listed skill
  files exist and fit the limits, and compiles the v3 DSL. Image manifests
  (`effect.media` omitted or `"image"`) compile image
  outputs/buffers/functions/passes/shader (and optional `state` arrays) to ABI
  `ninocut.effect/v2` exporting `process_v2`; audio manifests
  (`"media": "audio"`) require a top-level `audio { ... }` block (and accept
  `state` arrays) and emit ABI `ninocut.audio-effect/v1` exporting
  `process_audio`. Builder JSON adds `schema`, `media`
  (`"image"|"audio"`), `state_bytes`, and `skills` (skill count). The DSL
  state declaration total is validated to exactly match `effect.state_bytes`.

Both modes validate `marketplace.json`, `README.md` presence, and
`effect.ncut`; `--check` writes nothing. Metadata and DSL failures are
reported with the same deterministic JSON/human error contract.

Both modes also build (or validate in `--check`) a native `.ncx` package
next to the WASM output: default version `0.1.0`, package tag `v<version>`,
fixed ZIP entry order (UTF-8 path order), fixed DOS timestamp
`1980-01-01 00:00:00`, fixed permissions `0644`, deflate compression, and
BLAKE3/SHA-256 checksums of `effect.wasm` recorded in `manifest.json`.
Regular files under the project `assets/` directory are included as
`assets/...`; symlinks, unsafe asset names, and oversized assets fail the
build. The package wrapper schema is `ninocut.plugin-package/v1`.

### Command line

```text
Build.exe [--dir PATH] [--out PATH] [--check] [--json]
Build.exe [--dir PATH] [--out PATH] [--package-out PATH] [--package-version SEMVER] [--no-package] [--check] [--json]
build     [--dir PATH] [--out PATH] [--check] [--json]
```

- `--dir PATH`: plugin project directory; defaults to the current directory.
- `--out PATH`: output WASM path; defaults to `<dir>/plugin.wasm`.
- `--package-out PATH`: output `.ncx` package path; defaults to the WASM
  output path with its extension replaced by `.ncx` (for example
  `dist/glow.wasm` -> `dist/glow.ncx`).
- `--package-version SEMVER`: semantic package/effect version written to the
  `.ncx` manifest; defaults to `0.1.0`. The tag is `v<version>`.
- `--no-package`: skip building `.ncx` (cannot be combined with
  `--package-out` or `--package-version`).
- `--check`: validate `marketplace.json`, README presence, listed skill
  files, project `assets/`, and `effect.ncut` (including compilation) and
  build the package in memory without writing any output file.
- `--json`: print exactly one deterministic machine-readable JSON object on
  stdout. In JSON mode, errors are also reported in that JSON object on stdout;
  human-readable errors otherwise go to stderr.
- `--help`, `-h`: print usage and exit 0.
- `--version`, `-V`: print the builder version and exit 0.
- `--dir=PATH`, `--out=PATH`, `--package-out=PATH`, and
  `--package-version=SEMVER` are also accepted.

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
  "package_output": null,
  "package_version": "0.1.0",
  "package_tag": "v0.1.0",
  "package_bytes": 1234,
  "package_blake3": "<64 hex>",
  "package_sha256": "<64 hex>",
  "package_skills": 0,
  "package_assets": 0,
  "plugin_id": "com.example.glow",
  "plugin_name": "Glow",
  "effect_name": "Glow",
  "statements": 5,
  "locals": 2,
  "params": 2,
  "schema": "ninocut.plugin/v3",
  "media": "image",
  "state_bytes": 0,
  "skills": 0,
  "wasm_bytes": 1234,
  "diagnostics": []
}
```

For a build, `mode` is `"build"`, `output` is the written WASM path
string, and `package_output` is the written `.ncx` path (`null` for
`--check` or `--no-package`). `package_version`, `package_tag`,
`package_bytes`, `package_blake3`, `package_sha256`, `package_skills`,
and `package_assets` describe the built package and are `null`/`0` when
packaging is disabled. No timestamps or ordering-sensitive data are emitted,
so repeated runs on the same inputs produce identical JSON text and
byte-identical `.ncx` archives.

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
`invalid_dsl`, `compile_error`, `invalid_package_version`,
`invalid_asset`, `invalid_readme`, `unsafe_path`, `package_limit`,
and `io_error`. DSL diagnostics always include one-based `line` and
`column`. Metadata JSON syntax errors include the JSON parser line/column;
semantic metadata errors identify `marketplace.json`.

## 4. DSL v3 language reference (`ninocut.plugin/v3` + ABI v2)

The file is UTF-8 text named `effect.ncut` in the project root. A v3 source
contains top-level declarations in any order and at least one pass or shader.
Legacy v2 sources keep exactly one `shader { ... }` block and the v2 rules in
section 4.1.

### Top-level declarations

- Legacy `output rgba8;` or `output rgba32f;` — source-sized output,
  bounds 0,0; default is `rgba8`. RGBA8 stores clamped quantized values;
  RGBA32F keeps unclamped linear floats. v3 also accepts an output block:

  ```text
  output {
    format = rgba8;          // optional: rgba8 (default) | rgba32f
    width = width * 2.0;     // optional expression, default source width
    height = height;         // optional expression, default source height
    offset_x = 0.0;          // optional expression, default 0 (bounds origin)
    offset_y = 0.0;          // optional expression, default 0 (bounds origin)
  }
  ```

  Output expressions are evaluated once per `process_v2` call (deterministic
  for frame/params). They may use params (all typed accessors), context
  `frame`, `time`, `fps`, `duration`, source `width`/`height`, literals,
  math/noise/functions, and ternary/boolean operators; they cannot reference
  `x`/`y`/channel variables, state arrays, or sample/pass/input builtins. Result
  width/height must be finite and >= 1 (rounded to the nearest positive
  integer); offsets must be finite integer pixels after `f32.round()`, stored
  in descriptor `bounds_x`/`bounds_y`. Guest overflow checks return status
  1/2. Custom width/height/offset expressions require manifest
  `"output": {"formats": [...], "dimensions": "custom"}` including the chosen
  format; `"same"` manifests reject them during build.
- `buffer NAME[SIZE];` — an f32 array. `SIZE` is an integer literal
  1..=4096; at most 32 buffers and at most 65536 total floats. Buffers are
  zeroed at each `process_v2` call. Out-of-range reads return 0 and
  out-of-range writes are ignored.
- `state NAME[SIZE];` — a persistent f32 array (v3 image and audio DSL).
  `SIZE` is an integer literal 1..=4096; at most 32 state arrays and at most
  65536 total state floats; names must be unique across buffers and state
  arrays. State arrays are not zeroed by guest code; the host zero-initializes
  the instance state on load/reset and retains it across calls. Indexed reads
  and writes use `NAME[index]` with the same rules as buffers (out-of-range
  read 0, write ignored). `state` declarations require plugin schema
  `ninocut.plugin/v3`, and the total state bytes (`4 * total state floats`)
  must exactly equal manifest `effect.state_bytes` (mismatch in either
  direction is a builder validation diagnostic). State reads cannot be used in
  `output` dimension/bounds expressions.
- `fn NAME(a, b) = expr;` — expression function with f32 arguments and
  Float/Bool result; no recursion; at most 32 functions.
- `pass NAME [ : rgba8 | : rgba32f ] { statements }` — a render pass (at most
  8 passes total with `shader`); default format is `rgba8`.
- `shader { statements }` — the shader body. The last pass/shader is the final
  output; earlier named passes are stored buffers that later passes and the
  final shader can sample. The final pass/shader is not sampleable.
  Pass buffers are allocated through guest `alloc` (failure reports guest
  status 2) and freed before returning; the result descriptor lives at guest
  offset 0..40.

### Statements

- `let NAME = expr;` declares a block-scoped local; its type is inferred as
  Float or Bool.
- `NAME = expr;` assigns to a local or to channel `r`, `g`, `b`, `a`;
  `+=`, `-=`, `*=`, and `/=` are also supported. Indexed buffer assignment is
  `NAME[idx] = expr;`.
- `if (cond) { ... } else { ... }` (else optional); `while (cond) { ... }`.
- `for (let i = init; cond; i = step) { ... }` or with `i += step`.
- Locals are block-scoped with unique names across the pass/function scope;
  at most 256 locals per pass.

Channels `r`, `g`, `b`, `a` start as the normalized premultiplied RGBA
input for RGBA8 passes/output; for `rgba32f` passes/output they are unclamped
linear floats.

### Output pixel semantics and bounds

Pixel loops (all passes and the final shader) run over the output dimensions
`out_width` x `out_height`. `x`/`y` are output pixel coordinates starting
at 0. `width`/`height` remain source dimensions; output-grid built-ins are
`out_width`, `out_height`, `origin_x`, and `origin_y` (offsets as f32).
Default channel initialization (`r/g/b/a`) reads the source at
`(x - origin_x, y - origin_y)` when in source bounds, else 0. `sample_*` and
`prev_*`/`next_*` sample at `(x - origin_x + dx, y - origin_y + dy)`
(identical to legacy when origin is 0 and dimensions match). `input_*` keeps
absolute coordinates; named pass buffers use output dimensions and
`pass_*(dx, dy)` offsets are relative to the current output pixel. The final
result descriptor reports `out_width`/`out_height`, format/color space, and
`bounds_x = origin_x`, `bounds_y = origin_y`; named pass allocations use the
output dimensions. Same-dimension legacy programs produce identical output.
Output files rendered by the CLI contain the full output frame; bounds origin
is exposed programmatically as `EffectOutput.bounds` and is not embedded in
image/video files.

### Expressions and built-ins

Expressions use numbers, variables, string literals (only where a builtin
expects them), unary `-` and `!`, binary
`+ - * / % < <= > >= == != && ||`, ternary `cond ? a : b` (both branches
must have the same type), function calls, and `buffer[idx]`.

Built-in variables (all f32): `x`, `y` (output pixel coordinates
starting at 0), `width`, `height` (source dimensions), `out_width`,
`out_height`, `origin_x`, `origin_y` (output grid and bounds origin),
`frame` (frame index), `time` (seconds), `fps`, and `duration`
(seconds, `duration_frames / fps`).

Parameter access:

- Legacy-compatible `param("name")` returns f32 for `float`, `int`, `bool`
  (0/1), and `enum` (index).
- `param_bool("p")` returns Bool.
- `param_int("p")` returns f32; `param_enum("p")` returns the f32 option
  index; `param_enum_is("p", "option")` returns Bool.
- `param_x/y/z/w("p")` return f32 components for color/vec2/vec3/vec4;
  `param_r/g/b/a("p")` are color aliases.
- `curve_eval("p", t)`; `gradient_r/g/b/a("p", t)`;
  `lut_r/g/b/a("p", t)` (64-entry linear LUT sample at t 0..1);
  `matrix_m("p", row, col)`; `path_count("p")`, `path_x("p", i)`,
  `path_y("p", i)`.
- Out-of-range complex indices return 0; missing or short parameter blobs use
  the declared defaults.

### Sampling

- `sample_r/g/b/a(dx, dy)`: source nearest sample at
  `(x - origin_x + dx, y - origin_y + dy)` clamped to source bounds.
- `input_r/g/b/a("name", x, y, filter, wrap)`: samples `"source"` or a
  declared image input at absolute continuous pixel coordinates (pixel centers
  at integer coordinates). `filter`: 0 nearest, 1 bilinear, 2 Catmull-Rom
  bicubic. `wrap`: 0 clamp, 1 repeat, 2 mirror.
- `input_available("name")` returns Bool; `input_width("name")` and
  `input_height("name")` return f32 pixel dimensions. `"name"` is
  `"source"` or a declared image input; missing/unavailable inputs and
  `data`-role inputs return false/0/0 deterministically.
- `prev_r/g/b/a(dx, dy)` and `next_r/g/b/a(dx, dy)`: nearest clamp samples
  from declared `previous_frame`/`next_frame` inputs at
  `(x - origin_x + dx, y - origin_y + dy)` (0 when unavailable). During
  sequence renders the CLI supplies previous/next frames automatically when
  declared and not manually provided via `--effect-input`; those frames stay
  raw source-sized inputs while effect output frames may use custom dimensions.
- `pass_r/g/b/a("passname", dx, dy, filter, wrap)`: samples an earlier named
  pass buffer (allocated at output dimensions) at `x + dx, y + dy` relative to
  the current output pixel.
- `data_u8("name", i)`: byte as f32 0..255; `data_f32("name", i)`: LE f32 at
  byte offset `i * 4`; `data_len("name")`: byte length as f32. Only valid
  for `data`-role inputs.
- `input_available("name")` returns Bool; `input_width("name")` and
  `input_height("name")` return f32 pixel dimensions. `"name"` is
  `"source"` or a declared manifest input name (unknown names are build
  diagnostics). `"source"` is always available with the source dimensions;
  missing/unavailable optional inputs and `data`-role inputs return
  false/0/0 deterministically. These are image-only built-ins and cannot be
  used in `output` dimension/bounds expressions.

### Math built-ins

All math arguments/results are f32:
`abs`, `min`, `max`, `clamp`, `mix`, `floor`, `ceil`, `round`, `trunc`,
`fract`, `sign`, `sqrt`, `pow`, `exp`, `exp2`, `log`, `log2`, `log10`,
`sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2(y, x)`, `sinh`,
`cosh`, `tanh`, `hypot(x, y)`, `step(edge, x)`,
`smoothstep(e0, e1, x)`, `radians`, `degrees`, and `mod(a, b)` (floor
modulo). They are self-contained polynomial WAT helpers with no host imports;
invalid domains return finite values (for example `log(x)` for `x <= 0` gives
`-1e30`, `sqrt(x)` for `x < 0` gives 0, and `pow` is special-cased).

### Noise and deterministic RNG

All functions are deterministic and take explicit seeds:
`hash1(x)`, `hash2(x, y)`, `hash3(x, y, z)` return `[0, 1)`;
`noise1(x, seed)`, `noise2(x, y, seed)`, `noise3(x, y, z, seed)` return
smooth value noise in `[0, 1)`; `fbm2(x, y, seed, octaves)` and
`fbm3(x, y, z, seed, octaves)` clamp octaves to 1..=8; `worley2(x, y, seed)`
returns F1 distance. There is no ambient clock or randomness.

### Limits

Parameter blob max 1 MiB; v3 params max 256; inputs max 16; passes max 8;
buffers max 32 with 4096 elements each and 65536 total floats; state arrays max
32 with 4096 elements each and 65536 total state floats; manifest
`effect.state_bytes` max 1 MiB (1,048,576 bytes) and must equal the declared
state bytes; functions max 32; locals max 256 per pass; expression nesting is
bounded by the builder.
Host ABI v2 defaults: memory 256 MiB, input 64 MiB, total inputs 256 MiB,
output 256 MiB, params 1 MiB, max dimension 16384. Fuel is deterministic and
bounded per invocation: `EffectLimits::fuel` (base, default 200,000,000) plus
scaling clamped to `max_fuel` (default 2,000,000,000, must be >= `fuel`).
Image calls (`process`/`process_v2`) get
`min(max_fuel, fuel + source_width * source_height * fuel_per_pixel)` with
`fuel_per_pixel` default 1024 (source pixel count; 0 disables scaling); audio
calls get `min(max_fuel, fuel + interleaved_samples * fuel_per_audio_sample)`
with `fuel_per_audio_sample` default 512 (0 disables scaling). Arithmetic
saturates and `max_fuel` is the hard upper bound. The effective budget is
scaled per invocation, not a fixed 200M cap: 960x540 (518,400 px) gives
`200,000,000 + 518,400 * 1024 = 730,841,600` and 1920x1080 (2,073,600 px)
is capped at `2,000,000,000`; older v1.7.0 builds enforced a fixed
`200,000,000` base budget without per-pixel scaling. `fuel_used` reports
consumed fuel and `plugin.fuel_exhausted` reports the effective per-call
budget in `fuel`. Explicit bounded overrides: v3 manifests may declare
optional `effect.fuel_limit` (integer 10000..=16000000000; v2 rejects it),
and plugin-executing CLI commands accept `--effect-fuel-limit U64` (same
range; precedence CLI > manifest > default). The resolved limit becomes
`EffectLimits::max_fuel`; values below the default 200,000,000 base also
lower the base so the effective budget equals the limit, while
`fuel_per_pixel`/`fuel_per_audio_sample` scaling is unchanged; out-of-range
values fail typed (`plugin.invalid` in manifests, `invalid_argument` in the
CLI). `render start --dry-run --json` reports `plugin_fuel` with per-plugin
`base_fuel`, `fuel_per_pixel`/`fuel_per_audio_sample`, `max_fuel`,
`fuel_limit_source` (`cli`/`manifest`/`default`), `estimated_per_call_fuel`,
`basis`, `certainty`, and `note`: post-effect budgets use the planned render
target dimensions, audio budgets use explicit WAV interleaved sample counts
(null when timeline audio is mixed only at render time), and node effects
use static `node_world_bounds` + padding estimates, marked null/`unknown`
when the scene has animation, precomp-scoped bounds, or non-visible bounds.
These are bounded per-call caps, never predicted `fuel_used`; node estimates
are static planning values and can differ from the per-frame region computed
at render time. For `node plugin-effect` attachments, the host passes the
node's padded scratch region as the source image: `width`/`height` are that
frame's region dimensions (content bounds after the animated transform
expanded by `--padding`, rounded up and clipped to the render target), so
animated scale/padding change the per-pixel scaling; CLI `--dry-run`
validates attachments and reports those static estimates without executing
frames. Custom output width/height must be finite and >= 1 after
rounding, within max dimension 16384, and fit max_output_bytes (256 MiB);
offsets are finite rounded i32 pixels stored as descriptor bounds_x/bounds_y;
invalid dimensions or overflow return guest status 1/2.

### Examples

#### Multipass box blur

```text
output rgba8;

pass blur_h : rgba32f {
  r = 0.0;
  g = 0.0;
  b = 0.0;
  a = 0.0;
  for (let i = -2.0; i <= 2.0; i += 1.0) {
    r += input_r("source", x + i, y, 1.0, 0.0) / 5.0;
    g += input_g("source", x + i, y, 1.0, 0.0) / 5.0;
    b += input_b("source", x + i, y, 1.0, 0.0) / 5.0;
    a += input_a("source", x + i, y, 1.0, 0.0) / 5.0;
  }
}

pass blur_v : rgba32f {
  r = 0.0;
  g = 0.0;
  b = 0.0;
  a = 0.0;
  for (let i = -2.0; i <= 2.0; i += 1.0) {
    r += pass_r("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    g += pass_g("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    b += pass_b("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
    a += pass_a("blur_h", 0.0, i, 1.0, 0.0) / 5.0;
  }
}

shader {
  r = clamp(pass_r("blur_v", 0.0, 0.0, 1.0, 0.0), 0.0, 1.0);
  g = clamp(pass_g("blur_v", 0.0, 0.0, 1.0, 0.0), 0.0, 1.0);
  b = clamp(pass_b("blur_v", 0.0, 0.0, 1.0, 0.0), 0.0, 1.0);
  a = clamp(pass_a("blur_v", 0.0, 0.0, 1.0, 0.0), 0.0, 1.0);
}
```

#### Glow (function helper + multipass)

```text
output rgba8;

fn tap_weight(d) = 1.0 / (abs(d) + 1.0);

pass glow_h : rgba32f {
  r = 0.0;
  g = 0.0;
  b = 0.0;
  a = 0.0;
  for (let i = -3.0; i <= 3.0; i += 1.0) {
    let w = tap_weight(i);
    r += input_r("source", x + i, y, 1.0, 0.0) * w;
    g += input_g("source", x + i, y, 1.0, 0.0) * w;
    b += input_b("source", x + i, y, 1.0, 0.0) * w;
    a += input_a("source", x + i, y, 1.0, 0.0) * w;
  }
  r = r / 3.1667;
  g = g / 3.1667;
  b = b / 3.1667;
  a = a / 3.1667;
}

pass glow_v : rgba32f {
  r = 0.0;
  g = 0.0;
  b = 0.0;
  a = 0.0;
  for (let i = -3.0; i <= 3.0; i += 1.0) {
    let w = tap_weight(i);
    r += pass_r("glow_h", 0.0, i, 1.0, 0.0) * w;
    g += pass_g("glow_h", 0.0, i, 1.0, 0.0) * w;
    b += pass_b("glow_h", 0.0, i, 1.0, 0.0) * w;
    a += pass_a("glow_h", 0.0, i, 1.0, 0.0) * w;
  }
  r = r / 3.1667;
  g = g / 3.1667;
  b = b / 3.1667;
  a = a / 3.1667;
}

shader {
  let intensity = param("intensity");
  let tint_r = param_r("tint");
  let tint_g = param_g("tint");
  let tint_b = param_b("tint");
  let glow_r = pass_r("glow_v", 0.0, 0.0, 1.0, 0.0) * tint_r;
  let glow_g = pass_g("glow_v", 0.0, 0.0, 1.0, 0.0) * tint_g;
  let glow_b = pass_b("glow_v", 0.0, 0.0, 1.0, 0.0) * tint_b;
  r = clamp(sample_r(0.0, 0.0) + glow_r * intensity, 0.0, 1.0);
  g = clamp(sample_g(0.0, 0.0) + glow_g * intensity, 0.0, 1.0);
  b = clamp(sample_b(0.0, 0.0) + glow_b * intensity, 0.0, 1.0);
  a = sample_a(0.0, 0.0);
}
```

#### Two-input transition

Manifest inputs include `{"name":"to","role":"image","required":true}` and a
float `progress` parameter; the CLI supplies the second image with
`--effect-input to=shot2.png`.

```text
output rgba8;

shader {
  let t = param("progress");
  let from_r = sample_r(0.0, 0.0);
  let from_g = sample_g(0.0, 0.0);
  let from_b = sample_b(0.0, 0.0);
  let from_a = sample_a(0.0, 0.0);
  r = mix(from_r, input_r("to", x, y, 1.0, 0.0), t);
  g = mix(from_g, input_g("to", x, y, 1.0, 0.0), t);
  b = mix(from_b, input_b("to", x, y, 1.0, 0.0), t);
  a = mix(from_a, input_a("to", x, y, 1.0, 0.0), t);
}
```

```pwsh
ninocut render start project.json --output out.mp4 --frames 0:60 `
  --effect-plugin com.example.transition `
  --effect-params '{"progress":{"keyframes":[{"frame":0,"value":0.0},{"frame":59,"value":1.0}],"interpolation":"ease"}}' `
  --effect-input to=shot2.png --session-id <ID> --json
```

#### Animated and temporal parameters

For a manifest with an animatable `intensity` param and declared
`previous_frame`/`next_frame` inputs:

```text
output rgba8;

shader {
  let intensity = param("intensity");
  let before_r = prev_r(0.0, 0.0);
  let after_r = next_r(0.0, 0.0);
  r = clamp(sample_r(0.0, 0.0) * intensity + (before_r + after_r) * 0.1, 0.0, 1.0);
  g = clamp(sample_g(0.0, 0.0) * intensity + (prev_g(0.0, 0.0) + next_g(0.0, 0.0)) * 0.1, 0.0, 1.0);
  b = clamp(sample_b(0.0, 0.0) * intensity + (prev_b(0.0, 0.0) + next_b(0.0, 0.0)) * 0.1, 0.0, 1.0);
  a = sample_a(0.0, 0.0);
}
```

Use `render start --frames START:END` for temporal rendering so previous and
next frames are available from the sequence; unavailable boundary frames
sample as 0. Animate parameters with keyframes in `--effect-params`:

```pwsh
ninocut render start project.json --output out.mp4 --frames 1:30 `
  --effect-plugin com.example.temporal `
  --effect-params '{"intensity":{"keyframes":[{"frame":0,"value":0.0},{"frame":30,"value":1.0}],"interpolation":"ease"}}' `
  --session-id <ID> --json
```

This inline `--effect-params` keyframe form applies to global `--effect-plugin`
renders. Node plugin effects reject inline keyframe objects in their `params`
and instead animate parameters through scene animation channels (see
"Node plugin effects" in section 5).

#### HDR output (`rgba32f`)

A manifest with `"output": {"formats": ["rgba32f"], "dimensions": "same"}`
and a shader declared `output rgba32f;` returns unclamped linear premultiplied
floats:

```text
output rgba32f;

shader {
  let gain = param("gain");
  r = sample_r(0.0, 0.0) * gain;
  g = sample_g(0.0, 0.0) * gain;
  b = sample_b(0.0, 0.0) * gain;
  a = sample_a(0.0, 0.0);
}
```

The host validates finite floats and converts the linear premultiplied RGBA32F
result to sRGB premultiplied RGBA8 in `EffectOutput.rgba`, while exposing the
raw linear floats in `EffectOutput.linear_rgba`.

#### Custom-sized output and bounds

A manifest declaring `"output": {"formats": ["rgba8"], "dimensions": "custom"}`
allows the output block to resize and offset the output grid:

```text
output {
  format = rgba8;
  width = width * 2.0;
  height = height;
  offset_x = width;
  offset_y = 0.0;
}
shader {
  r = r; g = g; b = b; a = a;
}
```

This doubles the canvas width and shifts the source right by the source width
(the left half initializes to transparent zero), reporting bounds origin
`(width, 0)` in `EffectOutput.bounds`. The CLI encodes single-frame
`.png`/`.jpg`/`.jpeg`/`.webp` outputs at the output frame dimensions.
Multi-frame `.gif`/`.webm`/`.mp4` (and `.mov`/`.ogv`/`.ivf`/`.hevc`)
apply the effect sequentially over raw source-sized frames, require every
final frame to share identical dimensions (varying frame sizes fail typed
`invalid_state`), and encode with the final output dimensions. `--split N`
applies the effect once in the parent after merging raw frames, so custom
dimensions work with split renders; `previous_frame`/`next_frame` inputs stay
raw source-sized frames. Render summaries report `width`/`height` as the
final output dimensions when they change; `--dry-run` validates
plugin/params/preset/inputs and reports planned/source dimensions. A
`"same"` manifest rejects changed dimensions in the host and custom output
blocks in the builder.

### Persistent state (`effect.state_bytes` + `state` arrays)

Temporal or simulation effects can declare persistent per-instance state in
v3 image and audio plugins. The manifest must declare the exact state size in
bytes (default 0, maximum 1,048,576) and the DSL `state NAME[SIZE];`
declarations must add up to that byte count (`4 * total floats`). Example
image counter (manifest `effect.state_bytes` = `4`):

```text
state counter[1];

shader {
  let value = counter[0];
  counter[0] = value + 1.0;
  let basis = value / 60.0;
  r = sample_r(0.0, 0.0) * (0.5 + 0.5 * basis);
  g = sample_g(0.0, 0.0) * (0.5 + 0.5 * basis);
  b = sample_b(0.0, 0.0) * (0.5 + 0.5 * basis);
  a = sample_a(0.0, 0.0);
}
```

Audio example (`effect.state_bytes` = `4`):

```text
state accum[1];

audio {
  let previous = accum[0];
  accum[0] = previous + sample * 0.5;
  out = sample + previous * 0.25;
}
```

State is one buffer per `WasmEffect` instance, zero-initialized on load or
`WasmEffect::reset_state()`, and retained across calls whose guest result is
status 0. Context offsets 64/68/72 carry `state_ptr`, `state_len`, and
`state_flags` (bit 0 `fresh_zero` = 1 on the first call after load/reset);
all state context fields are zero when `state_bytes == 0`. A non-zero guest
status, host state/descriptor read failure, or trap keeps the previous state
bytes (a trap still poisons the instance). Callers needing sequential state render
frames with one instance in frame order; the CLI does this for post-render
effects, and node plugin effects cache one instance per plugin/node/effect for
sequential frames within one invocation (`--split` workers start fresh state
per chunk). Allocation and reverse-free order including state are documented
in `docs/plugin-sdk.md`.

### Audio DSL (`effect.media = "audio"` + `ninocut.audio-effect/v1`)

An audio v3 source has one top-level `audio { statements }` block and optional
`state NAME[SIZE];`, `buffer NAME[SIZE];`, and `fn NAME(...) = expr;`
declarations. It cannot be combined with `output`, `pass`, or `shader`
(those are image DSL). Channels
`r/g/b/a`, `x/y`, pixel sampling, `frame/fps`, passes, and data inputs are
image-only and rejected in audio sources.

Audio built-ins (all f32 unless noted):

- `sample`: current input sample (default `out = sample`, so `out` starts as
  the input sample for each channel/frame).
- `out`: writable output sample.
- `channel`: zero-based channel index; `channels`: channel count.
- `index`: zero-based frame index; `frames`: total frames.
- `sample_rate`: Hz; `time = index / sample_rate`; `duration = frames /
  sample_rate`.
- `input_at(ch, frame)`: interleaved input sample at channel `ch`, frame
  `frame` with bounds checks (returns 0 outside); useful for stereo swaps or
  cross-channel processing.

Statements, locals, `if`/`while`/`for`, functions, buffers (zeroed once per
`process_audio` call), typed params/presets, math, and deterministic hash/
noise work as in the image v3 DSL. The compiler loops frames then channels:
loads `sample`, defaults `out = sample`, runs statements, stores `out` as f32.
It emits the 32-byte result descriptor at guest offset 0..32, returns status 1
for bad context and 2 for allocation failure, and frees all allocations in
reverse order. Host limits add `max_audio_samples` (default 16,000,000
interleaved samples, valid 1..=64,000,000); audio rate is 8000..=192000 Hz and
channels 1..=8. Audio calls use the bounded sample-scaled fuel formula (see
Limits): base 200,000,000 plus 512 per interleaved sample, capped at
`max_fuel` 2,000,000,000 (or the resolved explicit `effect.fuel_limit` /
`--effect-fuel-limit` override).

Example stereo swap:

```text
audio {
  let other = 1.0 - channel;
  out = input_at(other, index);
}
```

Example gain with typed parameter/preset:

```text
audio {
  out = out * param("gain");
}
```

Apply with `ninocut audio effect input.wav output.wav --plugin
com.example.audiogain --effect-params '{"gain":0.5}' --session-id <ID> --json`
or during a render with `render start ... --audio-effect-plugin
com.example.audiogain --audio-effect-preset loud` (MP4/WebM with audio).

### 4.1 Legacy DSL v2 (for `ninocut.plugin/v2`)

Legacy sources contain comments (`//`, `/* ... */`) and exactly one
`shader { statement* }` with at most 1024 statements and 128 locals. All
values are f32 unless used as bool in a ternary condition. Statements are
`let name = expr;` and assignment to locals/channels `r,g,b,a`; there are no
loops, branches, or user functions. Built-ins are `r,g,b,a` (normalized
premultiplied RGBA8 input), `x,y,width,height`; `param("name")` reads
little-endian f32 at offset `4*i` with declared default fallback;
`sample_r/g/b/a(dx,dy)` reads the original input at
`round_nearest(x+dx), round_nearest(y+dy)` clamped to bounds; functions are
`abs`, `min`, `max`, `clamp`, `mix`, `floor`, `ceil`, `round`, and
`sqrt`. Precedence, ternary, IEEE f32 arithmetic, and output clamping to
RGBA8 are unchanged.

## 5. Parameters, presets, inputs, and CLI flags

### `--effect-params`, `--effect-preset`, `--effect-input`

- `--effect-params` accepts typed JSON for v3 (keys are declared parameter
  names; omitted parameters use defaults/preset values), a keyframe animation
  object for animatable params, or a raw hex packed byte blob for legacy or
  explicit binary use.
- `--effect-preset NAME` applies a declared v3 `effect.presets` entry
  before `--effect-params` overrides.
- `--effect-input NAME=PATH` (repeatable) supplies declared extra inputs:
  image-role inputs decode the first frame as RGBA8; data-role inputs pass raw
  bytes (bounded 16 MiB). Declared previous/next frame inputs are filled from
  the render sequence when not provided manually.

Typed JSON value forms: enums as option string or index; colors/vectors as
arrays or `x/y/z/w` objects; gradients as `{"position","color"}` objects or
`[position,color]` pairs; LUTs as `"identity"` or a color array. Unknown
names/options/keys and invalid types are rejected by the CLI/library.

```pwsh
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.glow --effect-preset soft `
  --effect-params '{"intensity":{"keyframes":[{"frame":0,"value":0.25},{"frame":30,"value":1.5}],"interpolation":"ease"}}' `
  --effect-input matte=./matte.png --session-id <ID> --json
```

Legacy v2 hex blob example: `cdcc4c3e0000803f` is `0.2f32` followed by
`1.0f32` in declaration order; missing trailing bytes fall back to defaults.

Custom output dimensions at render time: `render start --effect-plugin`
accepts v3 image plugins whose manifest declares
`"output": {"formats": [...], "dimensions": "custom"}` and whose DSL
`output { format; width; height; offset_x; offset_y; }` changes dimensions.
The host validates the descriptor against manifest formats/dimensions and
limits (max dimension 16384, 256 MiB output, overflow); CLI output files
contain the full output frame (bounds origin is exposed in
`EffectOutput.bounds`). Single-frame PNG/JPEG/WebP encode at the effect output
dimensions. Multi-frame GIF/WebM/MP4 (and MOV/OGV/IVF/HEVC) apply the effect
sequentially over raw source-sized frames with prev/next neighbors kept at
source dimensions; all final frames must share identical dimensions, otherwise
the render fails typed `invalid_state`. Encoding uses the final output
dimensions. `--split N` applies the effect once in the parent after merging
raw frames, so custom dimensions work with split renders. Render summary
`width`/`height` reflect final output dimensions when the effect changes them;
`--dry-run` validates plugin/params/preset/inputs and reports planned/source
dimensions. Same-dimension manifests and legacy v2 plugins still reject
changed dimensions.

Audio plugins use the same typed `--effect-params` JSON and `--effect-preset`
semantics (frame 0, no hex blob) with two CLI entry points:

```pwsh
# one-shot audio file/stream processing -> PCM16 WAV
ninocut audio effect input.wav output.wav --plugin com.example.audiogain `
  --effect-preset soft --effect-params '{"gain":0.75}' --session-id <ID> --json

# render audio plugin for MP4/WebM with audio (after mix, before normalize/mastering)
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --audio-effect-plugin com.example.audiogain --audio-effect-params '{"gain":0.75}' `
  --session-id <ID> --json
```

`audio effect` decodes supported audio/media input to interleaved f32 (1-8
channels, 8000-192000 Hz, <= `max_audio_samples`), compiles plugin params at
frame 0, runs `run_audio`, converts `round(clamp(x,-1,1)*32767)` to PCM16,
writes `.wav` atomically inside the session, and returns plugin id/media,
sample rate/channels/frames/duration, `fuel_used`, analysis, and output path.
Image plugins and silent/no-audio inputs fail typed `invalid_argument`.
`render start --audio-effect-plugin` rejects silent formats/no audio, validates
the plugin/params/input in `--dry-run`, applies once in the parent (including
`--split`), and reports optional `audio.plugin` =
`{plugin_id, frames, channels, sample_rate, fuel_used}`.

### Node plugin effects (per-node image plugins)

Image v3 plugins (ABI `ninocut.effect/v2`) and legacy v2 image plugins (ABI
`ninocut.effect/v1`) can be attached per scene node with
`node plugin-effect add/update/remove/list`. Attachments are separate from the
built-in `node effect` HTML/CSS parse effects. Example:

```pwsh
ninocut node plugin-effect add title --plugin com.example.glow `
  --params '{"intensity":1.2}' --padding 24 --session-id <ID> --json
ninocut node plugin-effect update title --index 0 --enabled false --session-id <ID> --json
ninocut node plugin-effect list title --session-id <ID> --json
ninocut node plugin-effect remove title --index 0 --session-id <ID> --json
```

- `--plugin` must have NodeId grammar; `--params` must be a JSON object
  (default `{}`; JSON `null` normalizes to `{}`); `--enabled` defaults to
  true on add; `--padding` is finite target-pixel reach `0..=1024` (default
  0, rounded up to whole pixels for the bounded effect region and clamped to
  the target). `update` requires at least one field and preserves the rest;
  indexes are zero-based.
- **Runtime limits (node effect):** inline keyframe/animated param objects
  are rejected; no extra named inputs or automatic previous/next frames are
  supplied (required manifest inputs fail typed, optional inputs are
  unavailable); the plugin must be an image plugin and return RGBA8 at the
  same region dimensions (audio plugins, RGBA32F output, and custom-sized
  output that changes the region dimensions are rejected). Initial params are
  compiled with the installed manifest at frame 0.
- **Animated params (ADR 0036):** animate node plugin effect params with scene
  animation generic channels `plugin_effect.<index>.<param>` — zero-based
  index into the node's `plugin_effects` array and a manifest param identifier
  `[A-Za-z_][A-Za-z0-9_]*` whose key already exists in the attachment's
  `params` object. Supported channels: `generic.scalar:` (JSON number for
  `float`, `int` rounded on compile, or `enum` option index), `generic.bool:`
  (`bool`), `generic.color:` (`[r,g,b,a]`, finite components clamped 0..1 for
  `color`), `generic.vec2:` (`[x,y]` for `vec2`), `generic.vec3:`
  (`[x,y,z]` for `vec3`), and `generic.vec4:` (`[x,y,z,w]` for `vec4`).
  Complex params (`curve`, `gradient`, `lut`, `matrix`, `path`) and enum
  option-name keyframes remain static.
  Missing indices/param keys, malformed names, and non-finite values are
  ignored deterministically. The CLI plugin host compiles the sampled params
  JSON on each apply (caching only the last serialized JSON and compiled bytes
  per `(plugin, node, effect slot)`), so invalid animated values (wrong type
  or manifest bounds) fail render with a typed error naming the node id,
  plugin, and parameter. State cache per plugin/node/effect is preserved
  across sequential frames; animated params never reset it. Example:
  `ninocut animation channel add box anim --path generic.vec2:plugin_effect.0.offset --frame 0 --value "[0,0]"`
  and `ninocut animation keyframe add box anim --path generic.scalar:plugin_effect.0.intensity --frame 30 --value 1.0`
  (see `docs/editor-cli.md`).
- **Execution and state:** both renderers call the same sandboxed WASM host
  after native layer effects in declaration order on the layer's bounded
  scratch region expanded by padding (nested groups work; group effects
  apply to composed children). The CPU backend converts the scratch frame to
  sRGB premultiplied RGBA8 and back. The GPU backend executes node plugin
  effects on the GPU path (ADR 0037): only the current scratch texture region
  is read back, converted with the shared CPU-identical helper, passed to the
  host, dimension-checked (typed error on mismatch), converted back, and
  uploaded into a same-region GPU texture so the rest of the effect chain and
  compositing stay on GPU. Renders keep `backend: "gpu"` with no
  `gpu_cpu_fallback` warning when an adapter is available; WASM execution
  itself remains CPU-sandboxed inside the host call. Region renders only
  read back/upload the scratch region and match the full GPU crop exactly;
  plugin inputs are byte-identical across backends and native+plugin chains
  match CPU within existing GPU tolerance (~6–8 code values). One plugin
  instance is cached per `(plugin, node, effect slot)`, preserving persistent
  state across sequential frames within one render/capture/inspect/export
  invocation; `--split` workers are separate `capture` processes and start
  fresh state per chunk. Enabled node plugin effects disable the frame cache
  and are validated by `--dry-run` as well as
  render/capture/inspect/`project export-html` (missing/disabled plugins,
  wrong media, bad params/padding, and ABI mismatch fail typed with the node
  id). HTML export marks them as the `effect.plugin` `raster_fallback` feature
  rendered inside the per-node PNG tile using the sampled animated params and
  reports the channels in animation metadata.
- **Fuel budget (node effect):** each invocation receives the M32-scaled
  budget `min(2,000,000,000, 200,000,000 + region_width * region_height *
  1024)` fuel (not a fixed 200M cap) where the region is the node's padded
  scratch region at that frame (content bounds after animation + `--padding`,
  rounded up and clipped to target). For example a 240x240 node plus
  `--padding 40` (~102,400 px) gets `304,857,600`; a 960x540 region gets
  `730,841,600`; 1920x1080 hits the `2,000,000,000` cap. Older v1.7.0 builds
  used a fixed `200,000,000` base without scaling. Larger padding or animated
  scale increases both the region fuel allowance and plugin work; a plugin
  kernel can consume more than the allowance. The resolved per-call ceiling
  can be raised or lowered with a v3 manifest `effect.fuel_limit` or the CLI
  `--effect-fuel-limit` flag (precedence CLI > manifest > default; bounded
  10000..=16000000000). `render start --dry-run --json` reports
  `plugin_fuel.node_effects` estimates from static `node_world_bounds` plus
  padding with `region_width`/`region_height`, `estimated_per_call_fuel`,
  `base_fuel`, `fuel_per_pixel`, `max_fuel`, `fuel_limit_source`, `basis`,
  `certainty`, and `note`; estimates are null/`unknown` for animated scenes,
  precomp-scoped nodes, or non-visible bounds, and are planning caps rather
  than exact per-frame budgets. Exhaustion appears
  during render/capture/inspect/export as a CLI render error with
  `invalid_argument` (exit 2) naming node/plugin/index and the host
  `HostError::FuelExhausted` effective budget. Reduce padding, node
  region/animated scale, or kernel cost, or use built-in
  `node effect add --type blur`; plugin efficiency/fuel failures in MainFX
  effects belong to the dedicated `theMikudev/NinoCut-MainFX` repository.

## 6. Local testing with NinoCut

Build, inspect, install, and enable the plugin offline. `Build.exe --json`
automatically writes `plugin.wasm` and a native `.ncx` package (`plugin.ncx`
by default; pass `--package-version 1.0.0` for the release version):

```powershell
.\Build.exe --dir . --package-version 1.0.0 --json
ninocut plugin inspect .\plugin.ncx --json
ninocut plugin install .\plugin.ncx --json
ninocut plugin enable com.example.glow --json
ninocut plugin list --json
```

`plugin inspect` validates the `.ncx` without changing the registry.
`plugin install .\plugin.ncx` installs from the package manifest version and
records package provenance; reinstalling an updated `.ncx` for the same id
updates atomically and preserves `enabled`. The legacy directory install
`ninocut plugin install . --version 1.0.0 --json` remains supported; its
`--version` defaults to `0.0.0-local` when omitted. Local install works
offline without the marketplace.
For v3 plugins, listed skill files are validated, copied into the installed
plugin directory, and recorded in `installed.json`. Set `NINOCUT_PLUGIN_ROOT`
to isolate the plugin registry during tests or automation, and inspect the JSON
envelope returned by each command.

Apply the effect while rendering an active session (replace `<ID>` with the
session id from `ninocut session start`):

```powershell
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.glow --effect-preset soft `
  --effect-params '{"intensity":1.2}' `
  --session-id <ID> --json
```

For a v3 custom-output plugin (`"output": {"formats": ["rgba8"],
"dimensions": "custom"}` with an `output { width = width * 2.0; ... }`
block), the same command writes frames/encoded media at the plugin output
dimensions: single-frame PNG/JPEG/WebP encode at output size; multi-frame
GIF/WebM/MP4 require identical final-frame dimensions and fail typed
`invalid_state` if the plugin varies frame sizes; `--split` applies the
plugin once in the parent after merging raw source-sized frames; render
summary `width`/`height` report final dimensions when changed; and
`--dry-run` validates plugin/params/preset and reports planned/source
dimensions. See `docs/plugin-sdk.md` for CLI details and
`docs/editor-cli.md` for render summary fields.

Verify that plugin skills are delivered with the bundled skills:

```powershell
ninocut --get-skills --dir .\skills --json
# writes skills/plugin-com.example.glow/SKILL.md and
# skills/plugin-com.example.glow-glow-tips/SKILL.md for enabled v3 plugins
```

Useful lifecycle commands:

```powershell
ninocut plugin disable com.example.glow --json
ninocut plugin enable com.example.glow --json
ninocut plugin remove com.example.glow --json
```

For a suite repository, install any nested plugin project directory offline
with `ninocut plugin install plugins/<slug> --version 1.0.0 --json` after
building `plugins/<slug>/plugin.wasm` with `Build.exe --dir plugins/<slug>`
(or `build`). The installed plugin's `marketplace.json` is the individual
`ninocut.plugin/v3` (or v2) manifest; the root suite manifest is only used by
the marketplace client.

To install all official suite plugins with one explicit network command:

```powershell
ninocut plugin install-official --dry-run --json   # counts and download size; changes nothing
ninocut plugin install-official --json             # installs/updates every available official plugin
```

Official effect plugins (including glow, deep glow, drop shadow, and the rest
of the ~1,100-effect MainFX suite) are **not bundled** with NinoCut; the
command above or the installer prompt is required.

This NinoCut version requires an active `--session-id <ID>` on `render start`
and other session-scoped project/render commands; plugin registry and
marketplace commands are global and do not take a session id. Render output can
be checked with the usual NinoCut inspection/verification commands, and
`--check --json` from the builder is the fastest pre-build test loop.

## 7. Publishing releases

1. Create a GitHub repository for the plugin and push the project files
   (`marketplace.json`, `README.md`, `effect.ncut`, and optional skill files
   listed in `skills`) to its default branch.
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

5. Create a GitHub Release for that tag and attach the native package as
   `plugin.ncx` (or safe `<id>.ncx`), or legacy `plugin.wasm`:

   ```bash
   gh release create v1.0.0 plugin.ncx \
     --title "Glow v1.0.0" \
     --notes "Initial release."
   ```

   The builder writes `plugin.ncx` beside `plugin.wasm`; you may rename it
   to `plugin.ncx` or safe `<id>.ncx` for upload. For later versions,
   increment the semantic version (`v1.0.1`, `v1.1.0`, `v2.0.0`, ...),
   rebuild, and upload the new asset to the new release. Prerelease tags such
   as `v1.2.0-beta.1` may be used; the version lister sorts semantic versions
   and marks the highest stable version as latest, falling back to the highest
   prerelease when no stable version exists. If a release ships multiple
   installable assets, selection prefers `plugin.ncx`, then `<id>.ncx`, then
   `plugin.wasm`.

For a **suite repository**, follow section 2 instead: root
`marketplace.json` uses `ninocut.plugin-suite/v1`, each plugin lives in its
project directory (for example `plugins/<slug>/`, declared via optional
`path`) with its own `marketplace.json`, `README.md`, `effect.ncut`, and
optional skills, you build each plugin separately with `Build.exe --dir
plugins/<slug>`, and each `vX.Y.Z` release attaches assets named per suite
entry (for example `glow.wasm` or a declared `glow.ncx` renamed from the
builder's `plugin.ncx`) rather than `plugin.wasm`. Add both topics
`NinoCut-marketplace` and `NinoCut-suite`.

The NinoCut marketplace index workflow
(`.github/workflows/plugin-marketplace.yml` in the NinoCut repository) queries
GitHub hourly for repositories with the `NinoCut-marketplace` topic and
rebuilds the main index. It records `suite: true` from topic
`NinoCut-suite` and `official: true` only for the allowlisted canonical
repository <https://github.com/theMikudev/NinoCut-MainFX>. It may take up to an
hour for a new repository or release to appear; users can refresh explicitly at
any time. Do not try to publish to a central index yourself, and do not expect
`plugin marketplace-publish` (it was removed and reports `not_implemented`).

## 8. Marketplace install, update, and official suite install

Marketplace network access happens only while marketplace commands run; there
is no background daemon. When a cached index exists, every marketplace command
lazily checks `schedule.json` beside `marketplace.json` and, once due
(roughly hourly, at least 30 minutes after the next inferred hourly Plugin
Marketplace Index run; local fallback is the next UTC top-of-hour plus 30
minutes), compares the contents API blob `sha` with cached `meta.json` and
downloads only when it changed. The schedule queries
`GET {api-base}/repos/{owner}/{repo}/actions/workflows/plugin-marketplace.yml/runs?per_page=1`
when GitHub Actions metadata is publicly readable; 404/403/network/stale
fallbacks use the local schedule. Within the schedule buffer no index request
is made. Automatic freshness failures keep using a cached local index; with no
cache the existing typed not-found error asks for `marketplace-refresh`.
`plugin marketplace-refresh` remains the explicit immediate check (bypassing
the schedule) and reports failures honestly. Commands support `--json`, use
the configured GitHub API/raw bases (override with
`NINOCUT_GITHUB_API_BASE` / `NINOCUT_GITHUB_RAW_BASE` for tests or
mirrors), and cache the index and schedule under the install root or
`NINOCUT_PLUGIN_CACHE`/`--cache DIR`.

```powershell
# Explicit immediate refresh of the cached main index (fetches only when the remote sha changed)
ninocut plugin marketplace-refresh --json

# Search the cached index (lazily refreshes when the schedule is due; no network within the buffer)
ninocut plugin search glow --json

# Inspect a plugin from the local cache and its repository metadata
ninocut plugin marketplace-info ninocut-glow --json

# List valid releases/tags with the expected asset, newest semver first
ninocut plugin marketplace-versions ninocut-glow --json

# Install the latest release, or a specific vX.Y.Z tag
ninocut plugin marketplace-install ninocut-glow --json
ninocut plugin marketplace-install ninocut-glow --version v1.0.0 --json

# Official suite: inspect/install one plugin by id; --plugin is required
ninocut plugin marketplace-info NinoCut-MainFX --json
ninocut plugin marketplace-versions NinoCut-MainFX --json
ninocut plugin marketplace-install NinoCut-MainFX --plugin com.example.glow --json
ninocut plugin marketplace-install NinoCut-MainFX --plugin com.example.glow --version v1.0.0 --json

# One-command official suite install/update (explicit network)
ninocut plugin install-official --dry-run --json
ninocut plugin install-official --json
ninocut plugin install-official --version v1.0.0 --cache .\cache --json

# Update an installed marketplace plugin by installed plugin id; enabled state is preserved
ninocut plugin marketplace-update com.example.glow --json
ninocut plugin marketplace-update com.example.glow --version v1.1.0 --json
```

`<name-or-repository>` accepts the GitHub repository name, `OWNER/REPO`, or the
repository URL. Ambiguous duplicate names list candidates instead of guessing.
Search output exposes `official` and `suite`; `marketplace-info` adds `kind`
(`effect` or `suite`), `official`, and `suite`, keeps `manifest` for a
single effect, and for a suite omits `manifest` and returns `suite_metadata`
with `name`/`description` and a `plugins` array of `id`/`name`/`effect`/
`params`/`asset` (and optional `path`). `marketplace-versions` for a suite
lists valid `vX.Y.Z` releases containing at least one suite asset, sorted
newest semver first, with all assets listed and latest marked as the highest
stable release (fallback highest prerelease).

Marketplace install/update fetch the repository's `marketplace.json` and verify
the selected release asset's GitHub digest SHA-256 when present, BLAKE3 payload
checksum, WASM header or `.ncx` package (max 32 MiB archive) validation, and
size, then replace the installed payload atomically with rollback on failure.
v3 skill files are copied and recorded as on local installs for `.wasm`
assets; `.ncx` assets install package metadata, README, embedded skills, and
`assets/...` with package provenance and require matching plugin id and
release version/tag. Single-effect plugins select `plugin.ncx`, safe
`<id>.ncx`, or legacy `plugin.wasm` in that order; suite plugins require
`--plugin ID` on install (missing/unknown ids list available ids;
single-effect repositories reject `--plugin`) and require the chosen release
to contain that suite asset. Installed metadata records the local id,
version/tag, repository, release `asset` file name (when present), checksum,
package provenance for `.ncx`, and enabled state. For suite updates,
`latest` selects the highest stable release containing the plugin's asset
(fallback highest prerelease containing it). Malformed/unsafe/oversized/
mismatched/incompatible packages fail with typed marketplace codes.

`plugin install-official` (alias `official-install`, path
`plugin.install-official`) installs/updates the full official suite in one
step. It accepts `--version TAG|latest` (default latest), `--cache DIR`, and
`--dry-run`; resolves the official repository from the cached index (refreshing
if needed), fetches the suite manifest and releases once, skips plugins already
installed from the same repository/tag/asset, installs/updates every available
plugin atomically, reports missing assets/failures, and returns nonzero typed
error if any failure occurred. The JSON report includes
`target`/`repository`/`official`/`suite`/`release_tag`,
`official_plugins`/`available_plugins`/`missing_plugins`,
`local_plugins`/`local_matching_installed`,
`total_bytes`/`downloaded_bytes`/`dry_run`,
`counts{installed,updated,skipped,failed,missing,planned}`, per-plugin
`plugins` entries `{id,name,asset,tag,size,status,error?}`, and `failures`.
`--dry-run` changes nothing and marks planned entries `planned`.

The installer also asks once on interactive non-JSON installs whether to
install the official suite; `install --official-plugins` runs the batch
without prompting and `install --no-official-plugins` never prompts. JSON and
non-interactive installs never prompt and report an
`official_plugins_command` hint. Local `plugin install <path>`, `plugin
list`, `plugin enable`, `plugin disable`, and `plugin remove` remain
available offline.

## 9. Security and sandbox model

- Plugins are **effect-only** and **WASM-only**. Native libraries/DLLs, Web/JS
  plugins, importer/exporter/codec/renderer/timeline/scene-node/inspection/
  asset-provider plugin types, permission grants, Ed25519 marketplace trust
  keys, and `marketplace-publish` are not part of this plugin system.
- The compiled module is self-contained: it has **no imports** (no WASI, no
  network, no filesystem, no process spawning, no clock, no randomness, no
  host calls other than the ABI permits; the builder emits no imports at all).
  ABI v1 exports `memory`, `alloc`, `dealloc`, `process`; image ABI v2 exports
  `memory`, `alloc`, `dealloc`, `process_v2`; audio ABI
  `ninocut.audio-effect/v1` exports `memory`, `alloc`, `dealloc`,
  `process_audio`. v3 manifests require `process_v2` (image) or
  `process_audio` (audio), v2 requires `process`; mismatch is `plugin.abi`.
- The host enforces budgets on module size, linear memory, table elements,
  input/output/parameter sizes, total input bytes, input count, dimensions,
  audio samples, and deterministic per-call fuel. v3 defaults: memory 256 MiB,
  input 64 MiB, total inputs 256 MiB, output 256 MiB, params 1 MiB, max inputs
  16, max dimension 16384, max audio samples 16,000,000. Fuel is base 200M
  plus 1024 per source pixel (image) or 512 per interleaved sample (audio),
  clamped to the hard cap `max_fuel` 2,000,000,000 (configurable
  `fuel_per_pixel`/`fuel_per_audio_sample`; 0 disables scaling, or an
  explicit v3 `effect.fuel_limit` / CLI `--effect-fuel-limit` override in
  10000..=16000000000); `fuel_exhausted` reports the effective budget.
  Memory growth is limited by
  the host. A trap or guest failure is reported as a typed host error; a
  poisoned instance is not reused.
- Effects are deterministic per pixel/frame (image) or per sample buffer
  (audio) and operate only on the supplied inputs (RGBA8 image inputs,
  optional previous/next frames, bounded raw data input <=16 MiB, or
  interleaved f32 audio + typed params) and context metadata. Audio plugins
  grant no filesystem, network, clock, randomness, or capability access; they
  cannot read arbitrary user files, spawn processes, or make network requests.
  `process_audio` descriptors are validated for matching channels/frames,
  byte length, format, limits, and finite f32 samples. Optional persistent
  state is bounded by manifest `effect.state_bytes` (max 1 MiB), allocated
  and freed in the documented reverse order, and only retained after a
  successful guest result; node plugin effects are validated scene
  attachments executed only through the sandboxed WASM plugin host with
  bounded padding (0..=1024 target pixels), JSON object params (initial and
  per-frame animated values validated against the manifest via scene generic
  channels; complex params static), bounded scratch-region readback/upload on
  the GPU path without CPU fallback, and typed errors instead of silent skips.
- Installation and updates validate individual `ninocut.plugin/v2`/`v3`
  manifests or `ninocut.plugin-suite/v1` suite manifests (including nested
  effect manifests, unique ids/assets, safe `.wasm` asset basenames, and safe
  relative `path` values), WASM headers, asset digests, and checksums. Plugin
  skills are validated as safe relative paths, bounded to max 256 KiB per file
  and 1 MiB total, non-empty UTF-8, and copied only into the installed plugin
  directory and `--get-skills` output. Suite metadata is accepted only for
  repositories marked `suite: true` in the cached marketplace index (topic
  `NinoCut-suite` plus `NinoCut-marketplace`). Official suite install is an
  explicit network command; treat plugin repositories and release assets as
  untrusted input until reviewed. Do not embed secrets, tokens, or personal
  data in plugin metadata or release assets.
- Native `.ncx` packages are validated as untrusted ZIP archives before any
  extraction: safe relative ASCII paths only (no traversal, absolute paths,
  backslashes, drive prefixes, control characters, or Windows device names),
  no directory/symlink/encrypted/duplicate/case-colliding entries, bounded
  entry count and per-entry/total uncompressed sizes, strict UTF-8 JSON/text,
  checksum verification when declared, and the same effect-only WASM header and
  manifest validation. Assets are extracted only under `assets/` in the
  installed package directory and read through bounded recorded-path APIs.
- The builder validates metadata, README presence, skills, assets, and DSL
  before writing output and writes deterministic `.ncx` archives;
  `--check` is safe for CI and agent loops.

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
  builder exits non-zero. Ship `SKILL.md` guidance for v3 plugins when it helps
  agents choose presets/parameters, and verify delivery with
  `ninocut --get-skills --dir PATH --json`. Agents publishing single plugins
  should create the `vX.Y.Z` tag and `plugin.ncx` (or safe `<id>.ncx`, or
  legacy `plugin.wasm`) release asset, and agents publishing suites should
  create the `vX.Y.Z` tag and one safe `.wasm` or `.ncx` asset per suite
  entry, using explicit commands (or `gh`) only when the user asks to publish.
  Use the explicit marketplace refresh/search/info/versions/install/update and
  `plugin install-official` commands rather than assuming network access.
  Agents should never install unreviewed plugins or request permission changes
  outside this effect-only model; the safest default is to validate locally
  with `--check`, install the local directory, and render a small test frame
  before recommending a release.

## 11. Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `missing required file marketplace.json` | `marketplace.json` is not in `--dir` (or the default current directory). Check the path and filename case. |
| `missing required README.md (or readme.md)` | Add `README.md` or `readme.md` at the project root. The builder matches readme names case-insensitively, but the file must exist. |
| `missing required file effect.ncut` | Add the shader source at the project root; the filename is fixed. |
| `invalid_metadata ... schema` | Use `"ninocut.plugin/v3"` (or legacy `"ninocut.plugin/v2"`). Old `v1` manifests are not accepted by the builder. |
| `invalid_metadata ... type` | `"type"` must be `"effect"`; other plugin types are not supported. |
| `invalid_metadata ... id` | Use 1–128 ASCII characters from `[A-Za-z0-9._:-]` and remove `..`, spaces, or slashes. |
| `invalid_metadata ... default/min/max/options` | v3 defaults must match their type: enum default in `options` (1..=64 unique non-empty strings, enum only), num bounds only on float/int, finite f32, `min <= default <= max`, curve/gradient positions non-decreasing, LUT 2..=64 colors or `"identity"`, matrix 16 numbers or 4x4 nested, path 0..=64 pairs. Legacy v2 defaults are finite floats only. |
| `invalid_metadata ... skills` | List only safe relative `SKILL.md` or `skills/<slug>/SKILL.md` paths (slug `[a-z0-9][a-z0-9-]*`), max 16, no `..`/backslashes/absolute paths; files must exist, be non-empty UTF-8, <=256 KiB each, <=1 MiB total. |
| `invalid_dsl ... line/column` | Fix the reported line and column. Typical causes: missing semicolon/brace, `=` instead of `==`, single `&`/`|`, an unterminated comment/string, or v3 declarations in a legacy v2 manifest. |
| `unknown parameter "x"` | Declare `x` under `effect.params` in `marketplace.json` and rebuild; parameter names are case-sensitive. |
| `unknown function "sin"` | v2 only supports the small built-in list; v3 adds the full math/noise/sampling set. Check the function exists in your manifest schema's DSL. |
| `assignment value must be a float` / `ternary condition must be a bool` | Legacy v2 keeps bools out of locals/channels; in v3 `let` locals infer Float or Bool and ternaries require matching branch types. |
| `cannot assign to read-only built-in x` | Only `r`, `g`, `b`, `a`, locals, and indexed writable buffers (v3) accept assignments. |
| `operator ... requires bool operands` | `&&`, `||`, and `!` accept bool expressions such as comparisons. |
| Output looks wrong for transparent pixels | Input channels are premultiplied alpha; v2 is normalized `0..1` RGBA8, v3 RGBA32F passes/output are unclamped linear floats. Respect premultiplication and alpha. |
| Build fails with `cannot write` / permission error | Ensure the output directory is writable and the output path is not a directory or open/locked file. `--check` writes nothing. |
| `marketplace-versions` shows no versions / `marketplace-install` fails | The tag must look like `vX.Y.Z`. Single-plugin releases need `plugin.ncx`, safe `<id>.ncx`, or `plugin.wasm`; suite releases need at least one asset named by a suite entry (`.wasm` or `.ncx`). Check the repository topic `NinoCut-marketplace`, refresh the index, and check the error for the missing asset name. |
| Suite install/update says `--plugin` is required or unknown | Suite repositories require `plugin marketplace-install <target> --plugin ID`; run `marketplace-info <target> --json` and read `suite_metadata.plugins[].id`. Single-effect repositories reject `--plugin`. |
| `plugin.marketplace.suite_not_indexed` | The repository's root `marketplace.json` is a suite but its cached index entry lacks `suite: true`. Add topics `NinoCut-suite` and `NinoCut-marketplace`, then run `ninocut plugin marketplace-refresh --json`. |
| Suite release has no asset for the selected plugin | The chosen tag does not contain the suite entry's asset (for example `glow.wasm` or `glow.ncx`). Attach the asset to the release, choose a tag that includes it, or use `latest` on update to select the newest release containing it. |
| Suite manifest rejected | Validate `schema` is `ninocut.plugin-suite/v1`, `plugins` is non-empty (no plugin-count cap; bounded only by the metadata size limit), each nested `manifest` is a valid `ninocut.plugin/v3` or `v2` effect, plugin ids and resolved assets are unique, each `asset` is a safe `.wasm` or `.ncx` basename (no path separators/`..`; omitted defaults to `<id>.wasm` only when safe), and optional `path` is a safe relative project directory <=256 bytes without `..`/backslash/absolute prefix. |
| New release not found in marketplace | The index workflow runs hourly and marketplace commands lazily refresh the cached index when due (about 30 minutes after the next hourly run); run `ninocut plugin marketplace-refresh --json` for an immediate explicit check. |
| `--effect-params` JSON rejected | Use declared parameter names with valid typed values (or keyframes for animatable scalar/color/vec params), a declared `--effect-preset`, or a legacy hex blob. Unknown names/options/keys and invalid types fail typed. |
| `--effect-input` rejected | Name must match a declared v3 `effect.inputs` entry; image roles decode the first frame, data roles are capped at 16 MiB; previous/next frame roles are auto-supplied from the render sequence when omitted. |
| Plugin fails to load/run | Confirm the builder produced `plugin.wasm` from the current sources, install/enable it locally, inspect the typed CLI error, and check the schema/ABI pairing (`v3` + `process_v2`, `v2` + `process`) and parameter/input/dimension limits. |
| `invalid_metadata ... state_bytes` / state DSL diagnostic | `effect.state_bytes` is v3-only, 0..=1048576, and must exactly equal `4 * total floats` of all `state NAME[SIZE];` arrays (missing declaration or mismatch in either direction fails). `state` sizes are integer literals 1..=4096, max 32 arrays / 65536 total floats, names unique across buffers/state. |
| Node plugin effect fails at dry-run/render | The attachment needs an installed, enabled image plugin (v3 ABI v2 or legacy v2 ABI v1), JSON object params matching the manifest (no inline `keyframes` objects; animate via scene `plugin_effect.<index>.<param>` generic channels and include the param key in initial `params`), padding 0..=1024, and RGBA8 output at the region size; required extra inputs/prev-next are not supplied to node effects. Invalid animated values fail render typed with node/plugin/param. GPU renders keep the GPU path via bounded scratch readback/upload without `gpu_cpu_fallback`. |
| Want official effects (glow, drop shadow, ...) | They are not bundled. Run `ninocut plugin install-official --dry-run --json` to inspect counts/size, then `ninocut plugin install-official --json`, or install one plugin with `plugin marketplace-install NinoCut-MainFX --plugin ID`. |
