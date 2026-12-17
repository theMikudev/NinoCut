---
name: ninocut-plugin-usage
description: Use NinoCut effect-only WASM plugins from the GitHub marketplace and local registry, and author, build, test, and publish plugins with the self-contained SDK and .ncut DSL.
---

# NinoCut Plugin Usage and Development

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Every plugin
provides exactly one effect through a fixed `plugin.wasm` compiled by the
NinoCut SDK and executed by the sandboxed `wasmtime` host via `ninocut.effect/v1`.
There are no native DLL plugins, no Web/JS plugins, no capability or permission
grants, and no signed file index/trust keys. Metadata uses schema
`ninocut.plugin/v2` in repository-root `marketplace.json`.

References: runtime/CLI `docs/plugin-sdk.md`, full creator tutorial
`docs/plugin-development.md` (also `TUTORIAL.md` in the SDK ZIP), SDK
quickstart/template `sdk/README.md` and `sdk/template/`.

## Runtime model and security

- One plugin = one effect; `type` must be `"effect"`.
- The module must be self-contained (no imports/WASI/network/filesystem/process/
  clock/RNG) and export `memory`, `alloc`, `dealloc`, `process`. Parameters are
  little-endian f32 in declared order; output is RGBA8 premultiplied RGBA
  normalized input, same dimensions; `sample_*` reads original input neighbors.
- Host limits cover module size (16 MiB), memory/table, input/output/param sizes,
  dimensions, stack, trace entries, and deterministic fuel.
- After copying output the host calls `dealloc` in reverse allocation order:
  output, parameters, input.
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
  `codec webp`, `codec mp3`, `codec flac`, `codec probe`, `codec frames`,
  `codec h264`, `codec webm`, `codec mp4`, `codec avi`, `codec apng`), audio
  synth/analyze, and AI output commands require an active `--session-id <ID>`.

## Local plugin workflow

```pwsh
ninocut plugin list --json
ninocut plugin install .\my-effect --version 1.0.0 --json
ninocut plugin enable com.example.effect --json
ninocut plugin disable com.example.effect --json
ninocut plugin remove com.example.effect --json
```

`plugin install <path>` needs a local directory with `marketplace.json` and
`plugin.wasm` (optional README). `--version` defaults to `0.0.0-local`. The
registry stores metadata, wasm, and `installed.json` with id/version/tag/
repository/BLAKE3 checksum/enabled/type/effect. Installs/updates/removals are
atomic; updates preserve `enabled` and roll back on failure. Set
`NINOCUT_PLUGIN_ROOT` to isolate a registry.

## Marketplace workflow (explicit network only)

The main index is `marketplace.json` in `theMikudev/NinoCut` (`main`), built
hourly by GitHub Actions from topic `NinoCut-marketplace`. Only the commands
below use network; `plugin search` is offline over the local cache.

```pwsh
ninocut plugin marketplace-refresh --json
ninocut plugin search brightness --json
ninocut plugin marketplace-info ninocut-brightness --json
ninocut plugin marketplace-versions ninocut-brightness --json
ninocut plugin marketplace-install ninocut-brightness --version latest --json
ninocut plugin marketplace-update com.example.brightness --version latest --json
```

- Selectors for info/versions/install accept repository name, `OWNER/REPO`, or
  `https://github.com/OWNER/REPO`; duplicate names error with candidates.
  `marketplace-update` takes the installed plugin id.
- `marketplace-refresh` compares the GitHub contents API blob `sha` with
  cached `meta.json` and skips download when unchanged. Cache is `--cache DIR`,
  `NINOCUT_PLUGIN_CACHE`, or `<install-root>/cache/marketplace`.
- `marketplace-versions` accepts only `v<semver>` tags carrying a
  `plugin.wasm` asset, sorted semver descending; `latest` marks highest stable
  (fallback highest prerelease). Drafts/invalid tags/other assets are ignored.
- `marketplace-install`/`marketplace-update` verify GitHub SHA-256 asset digest
  when present, compute/store BLAKE3, check WASM magic/version-1 header,
  validate metadata/effect/params, then install atomically with rollback;
  updates use the recorded repository and preserve enabled state.
- `plugin marketplace-publish` is removed and returns `not_implemented`.
- Tests/mirrors may override `NINOCUT_GITHUB_API_BASE` and
  `NINOCUT_GITHUB_RAW_BASE` (defaults `https://api.github.com`,
  `https://raw.githubusercontent.com`).

## Authoring and building a plugin (SDK tutorial)

### Repository and release requirements

A plugin repository root needs:

- `marketplace.json`: schema `ninocut.plugin/v2`, stable `id`, non-empty
  `name`, `type: "effect"`, exactly one `effect` object with non-empty
  `effect.name`, optional `description`/`author`/`license`, optional
  `effect.params` (max 64).
- `README.md` (or `readme.md`, matched case-insensitively) documenting the
  effect, parameters/bounds, build, license/notices.
- `effect.ncut` shader source.
- GitHub repository topic `NinoCut-marketplace` and a meaningful repo name
  (the marketplace index uses the GitHub repo name).
- GitHub Releases tagged `vX.Y.Z` (semver; optional prerelease/build) with the
  fixed release asset name `plugin.wasm`. Only matching tags with that asset
  are installable.

Each param: `name` matches `[A-Za-z_][A-Za-z0-9_]*` and unique, `type` is
`"float"`, `default` finite f32, optional finite `min`/`max` with
`min <= default <= max`, optional `description`. Unknown fields and old
`ninocut.plugin/v1` shapes are rejected.

Example `marketplace.json`:

```json
{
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
```

Example `effect.ncut`:

```text
shader {
  let brightness = param("brightness");
  let contrast = param("contrast");
  r = clamp((r - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
  g = clamp((g - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
  b = clamp((b - 0.5) * contrast + 0.5 + brightness, 0.0, 1.0);
}
```

### SDK and `Build.exe` / `build`

Download `NinoCut-<version>-plugin-sdk.zip` from a NinoCut GitHub Release.
Flat layout: `Build.exe` (Windows), `build` (Linux), `README.md`,
`TUTORIAL.md`, and `template/{marketplace.json,README.md,effect.ncut}`. The
builder is a single prebuilt, self-contained pure-Rust executable: it needs no
Rust toolchain, external compiler, runtime, or network.

```text
Build.exe [--dir PATH] [--out PATH] [--check] [--json]
build     [--dir PATH] [--out PATH] [--check] [--json]
```

- Defaults: `--dir` is current directory; output is `<dir>/plugin.wasm` (or
  `--out PATH`); writes are atomic. `--check` validates metadata, README
  presence, and compiles the DSL without writing output.
- Exit codes: 0 success, 1 validation/build failure, 2 CLI usage error.
- `--json` prints exactly one deterministic machine-readable object; failures
  include `ok:false` and diagnostics with `code`, `message`, `file`, and
  one-based `line`/`column` for DSL errors. Error codes include `cli_error`,
  `missing_file`, `invalid_metadata`, `invalid_dsl`, `compile_error`,
  `io_error`. `--help`/`--version` exit 0.

### DSL reference (`effect.ncut`)

UTF-8, comments `//` and `/* ... */`, top-level exactly one
`shader { statement* }`. Limits: 1024 statements, 128 locals, 64 params,
expression nesting up to 64.

- `let name = expr;` declares a mutable float local (unique, not a builtin).
- `name = expr;` assigns a float to a declared local or `r`, `g`, `b`, `a`.
- Builtins: `r`, `g`, `b`, `a` = input channels normalized 0..1
  (premultiplied RGBA8); `x`, `y` = zero-based pixel coords; `width`,
  `height` = dimensions. Only `r/g/b/a` and locals are writable.
- Output channels clamp to 0..1, multiply by 255, round nearest (`+0.5`,
  truncate), store RGBA8. NaN becomes 0, infinities saturate; no traps. Output
  dimensions always equal input dimensions; color space is unchanged.
- Expressions are f32. Precedence high to low: literals/vars/`param("name")`/
  calls/parentheses; unary `-` (float), `!` (bool); `* / %`; `+ -`;
  comparisons `< <= > >=`; equality `== !=`; `&&`; `||`; ternary
  `cond ? float_expr : float_expr` (right-associative). Bool values only feed
  ternary conditions; they cannot be assigned to locals/channels or used as
  floats. No loops, branches, or side effects outside these expressions.
- Arithmetic follows IEEE f32; division/remainder by zero yields NaN/inf; `%`
  is `a - trunc(a/b)*b`.
- `param("name")` requires a declared param and string literal. Runtime blob
  layout: little-endian f32 at offset `4*i` in declaration order; if missing
  bytes, the declared default is used; trailing bytes ignored. Defaults are
  embedded at build time, so rebuild after changing them.
- `sample_r/g/b/a(dx, dy)` reads the **original** input at
  `round_nearest(x+dx), round_nearest(y+dy)` clamped to bounds (ties-to-even),
  returning channel 0..1; supports blur/average/sharpen/offset/edge effects.
- Function calls (fixed arity): `abs(x)`, `min(a,b)`, `max(a,b)`,
  `clamp(x,lo,hi)` = `min(max(x,lo),hi)`, `mix(a,b,t)` = `a+(b-a)*t`,
  `floor(x)`, `ceil(x)`, `round(x)` (nearest, ties-to-even), `sqrt(x)`
  (negative → NaN, safe at output). Unknown functions/wrong arity/types are
  compile errors.
- Literals are finite f32 decimals (`0`, `1.5`, `.25`, `1e-3`).

### Parameters and `--effect-params`

In JSON mode, read the render `warnings` array. Use `render start
--strict-warnings` (alias `--fail-on-warning`) for deliverables so any warning
fails typed and removes incomplete output. `--split` cannot be combined with
`--effect-plugin`, `--clip`, or non-MP4 outputs (WebM/GIF/WebP/PNG/JPEG are
single-process). Plugins are session-scoped (not global).

M24/M25 render formats: extension selects `.mp4` (H.264/AAC or PCM), `.png`
(single frame), `.jpg`/`.jpeg` (single JPEG still frame, silent), `.webm`
(VP9/Opus or silent VP9; single-process), `.gif` (animated, silent, no
explicit audio/normalize/audio-bitrate/split), or `.webp` (single-frame
lossless, silent). Unsupported combinations fail typed. Use `render start
--dry-run` to validate format/audio plan/encoding/fonts and return a
`dry_run: true` plan with `warnings` empty on a valid plan (invalid
combinations fail typed) without writing media or creating directories; render
summaries include `format`, `video_codec`, and `audio_codec`. Codec commands
include `codec jpeg`, `codec ogg`, `codec convert`, `codec probe` (format +
`info` metadata), and session-scoped paths; Vorbis decode is supported but
Vorbis encoding is not. Codec formats, limits, and asset support (`png`,
`gif`, `webp`, `jpg`, `jpeg`, `glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`,
`mp3`, `flac`, `ogg`, `opus`) are documented in `docs/codecs.md`. Global
`font list`, `text measure`, and `codec capabilities` are non-mutating.

`--effect-params` accepts a JSON object mapping declared names to numbers
(omitted names use declared defaults; unknown/non-numeric rejected), packed as
little-endian f32 in declaration order, OR a legacy hex byte blob. Example:

```pwsh
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.brightness `
  --effect-params '{"brightness":0.2,"contrast":1.1}' `
  --session-id <ID> --json
```

### Local test loop

```pwsh
.\Build.exe --dir . --check --json
.\Build.exe --dir . --json
ninocut plugin install . --version 1.0.0 --json
ninocut plugin list --json
# create/start a session first: ninocut session start --folder <DIR> --json
ninocut render start project.json --output out.png --frame 0 `
  --effect-plugin com.example.brightness `
  --effect-params '{"brightness":0.2,"contrast":1.1}' `
  --session-id <ID> --json
```

### Publishing a release

1. Push `marketplace.json`, `README.md`, and `effect.ncut` to the default
   branch of a clearly named GitHub repo.
2. Add topic `NinoCut-marketplace` (e.g.
   `gh repo edit OWNER/REPO --add-topic NinoCut-marketplace`).
3. Build `plugin.wasm`, tag `vX.Y.Z`, push the tag, and create a GitHub
   Release attaching the asset named exactly `plugin.wasm`, e.g.
   `gh release create v1.0.0 plugin.wasm --title "..." --notes "..."`.
4. The NinoCut index workflow rebuilds `marketplace.json` hourly from the
   topic (search API 100/page, >=6s spacing, max 10 pages/1000 repos, complete
   rebuild per run). Do not edit the central index manually.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `missing required file marketplace.json` / `effect.ncut` | Put required files at `--dir` root with exact names. |
| `missing required README.md (or readme.md)` | Add a README file at project root. |
| `invalid_metadata` schema/type/id/params | Use `ninocut.plugin/v2`, `type:"effect"`, valid id (1–128 ASCII `[A-Za-z0-9._:-]`, no `..`), finite f32 params with `min<=default<=max`. |
| `invalid_dsl` with line/column | Fix reported location: missing `;`/`}`, `=` vs `==`, single `&`/`|`, unterminated comment/string. |
| unknown parameter/function | Declare param under `effect.params`; only listed builtins exist. |
| bool assignment/ternary error | Keep bools only inside ternary conditions. |
| transparent pixel errors | Input RGB is premultiplied-alpha normalized; respect alpha. |
| no versions / install fails | Tag must be `vX.Y.Z` (valid semver), release needs `plugin.wasm`, repo needs topic; refresh index. |
| params JSON rejected | Use declared float names with numeric values or hex blob. |

## Hard rules

- Never add native DLL loading, Web/JS plugin runtimes, plugin permissions/
  capabilities, non-effect plugin kinds, Ed25519 trust keys, or marketplace
  publishing; never bypass the WASM sandbox.
- Check reported repository, tag, version, and checksum on install/update; treat
  plugin metadata, WASM, and archives as untrusted input. Do not install
  unreviewed plugins or invent successful builds. Publish/tag only when the user
  asks.
