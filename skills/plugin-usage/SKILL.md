---
name: ninocut-plugin-usage
description: Use NinoCut effect-only WASM plugins from the GitHub marketplace and local registry, and author, build, test, and publish plugins with the self-contained SDK and .ncut DSL.
---

# NinoCut Plugin Usage and Development

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Every plugin
provides exactly one effect through a fixed `plugin.wasm` compiled by the
NinoCut SDK and executed by the sandboxed `wasmtime` host via `ninocut.effect/v1`.
Multiple effect plugins can be distributed from one multi-effect suite
repository (root schema `ninocut.plugin-suite/v1`); the official suite is
`theMikudev/NinoCut-MainFX` (`NinoCut-MainFX`). There are no native DLL
plugins, no Web/JS plugins, no capability or permission grants, and no signed
file index/trust keys. Single-plugin metadata uses schema
`ninocut.plugin/v2` in repository-root `marketplace.json`.

References: runtime/CLI `docs/plugin-sdk.md`, full creator tutorial
`docs/plugin-development.md` (also `TUTORIAL.md` in the SDK ZIP), SDK
quickstart/template `sdk/README.md` and `sdk/template/`.

## Runtime model and security

- One plugin = one effect; `type` must be `"effect"`. A suite is a repository
  of multiple such effect plugins listed in root `ninocut.plugin-suite/v1`.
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
hourly by GitHub Actions from topic `NinoCut-marketplace`. Index entries
optionally carry `official` and `suite` booleans (omitted when false).
`suite` is true when the repository carries topic `NinoCut-suite`;
`official` is true only for the canonical allowlisted official suite
`https://github.com/theMikudev/NinoCut-MainFX`. Only the commands below use
network; `plugin search` is offline over the local cache.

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
- `marketplace-refresh` compares the GitHub contents API blob `sha` with
  cached `meta.json` and skips download when unchanged. Cache is `--cache DIR`,
  `NINOCUT_PLUGIN_CACHE`, or `<install-root>/cache/marketplace`.
- `plugin search` output exposes `name`, `repository`, `official`, and
  `suite`. `marketplace-info` adds `kind` (`"effect"` or `"suite"`),
  `official`, and `suite`; effect metadata is under `manifest`, while suites
  omit `manifest` and return `suite_metadata` with `name`, `description`,
  `author`, `license`, and `plugins` entries (`id`, `name`, `effect`,
  `params`, `asset`). Discover suite plugin ids from that array.
- `marketplace-versions` accepts only `v<semver>` tags, sorted semver
  descending; `latest` marks highest stable (fallback highest prerelease).
  Singles require a `plugin.wasm` asset; suites list releases containing at
  least one resolved suite asset and include the sorted release `assets` array.
  Drafts/invalid tags/other assets are ignored.
- `marketplace-install` adds `--plugin ID`: suites require it (missing or
  unknown id errors list available ids) and single-effect repositories reject
  it. The chosen release must contain that suite plugin's asset (otherwise a
  clear `not_found` error). `marketplace-install`/`marketplace-update`
  verify GitHub SHA-256 asset digest when present, compute/store BLAKE3, check
  WASM magic/version-1 header, validate metadata/effect/params, then install
  atomically with rollback; updates use the recorded repository and preserve
  enabled state. Installed records add optional `asset` (release asset file
  name; `plugin.wasm` for single marketplace installs).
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

## Authoring and building a plugin (SDK tutorial)

### Repository and release requirements

There are two repository formats. A **single-effect plugin** repository root
needs:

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

### Multi-effect suite repository (official NinoCut-MainFX layout)

The official suite repository is `https://github.com/theMikudev/NinoCut-MainFX`
(`NinoCut-MainFX`). It uses:

```text
marketplace.json                  root suite manifest (ninocut.plugin-suite/v1)
README.md                         suite overview
plugins/<slug>/marketplace.json   per-plugin ninocut.plugin/v2 manifest
plugins/<slug>/README.md          per-plugin required README
plugins/<slug>/effect.ncut        per-plugin shader source
```

- Root `marketplace.json`: schema `ninocut.plugin-suite/v1`, non-empty
  `name` (max 200), optional `description`/`author`/`license`, non-empty
  `plugins` array (max 256, declaration order preserved). Each entry has
  `manifest` (a full `ninocut.plugin/v2` effect manifest validated with all
  single-plugin rules) and optional `asset` (safe ASCII basename ending
  `.wasm`, max 128 bytes, `[A-Za-z0-9_-]` then `[A-Za-z0-9._-]*`, no path
  separators or `..`). Omitted `asset` defaults to `<id>.wasm` when safe;
  otherwise set an explicit safe asset. Unknown fields, duplicate plugin ids,
  duplicate resolved assets (case-insensitive), and non-effect nested manifests
  are rejected.
- Each `plugins/<slug>/` is a complete plugin project; build/check it
  individually with the SDK builder (`Build.exe --dir plugins/<slug>` or
  `build --dir plugins/<slug>`). There is no root `effect.ncut`.
- GitHub topics: `NinoCut-marketplace` **and** `NinoCut-suite`. Suites
  require topic `NinoCut-suite` to appear with `suite: true`; only the
  canonical allowlisted MainFX repository is `official: true`.
- Releases use tags `vX.Y.Z` (semver) and attach assets named per suite entry
  (for example `brightness.wasm`; not fixed `plugin.wasm`). A release must
  contain at least one suite asset to be listed; installing/updating a specific
  plugin requires its asset in the chosen release.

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
fails typed and removes incomplete output. `--split N` (2-32) works for all
render formats but still cannot be combined with `--effect-plugin` or
`--clip` (single-frame PNG/JPEG/WebP fail typed frame-count error). Plugins are
session-scoped (not global). The 2D GPU backend supports the full display list
(including effects) without `gpu_cpu_fallback`; explicit fallback is only for
adapter limits/GPU validation errors, and rendered frames with `--effect-plugin`
still report warnings normally.

M24-M26 render formats: extension selects `.mp4` (H.264/AAC or PCM), `.png`
(single frame), `.jpg`/`.jpeg` (single JPEG still frame, silent), `.webm`
(VP9/Opus or silent VP9), `.gif` (animated, silent), or `.webp` (single-frame
lossless, silent); `--split` works for all formats, `--mastering` (MP4/WebM
with audio) enables dynamic multiband + true-peak limiter mastering, and
silent formats reject audio/normalize/mastering/target-lufs flags.
Unsupported combinations fail typed. Use `render start --dry-run` to validate
format/audio-mastering plan/encoding/fonts and return a `dry_run: true` plan
with `warnings` empty on a valid plan (invalid combinations fail typed) without
writing media or creating directories; render summaries include `format`,
`video_codec`, `audio_codec`, and `audio.mastering` when enabled. Codec
commands include `codec capabilities` and `codec hardware` (global;
hardware reports available:false), `codec vp8|av1|hevc|prores|theora`,
`codec heaac`, `codec jpeg`, `codec ogg` (Opus/Vorbis encode+decode),
`codec mp3` (CBR/VBR+gapless), `codec flac` (extended), `codec webp`
(lossy/animated), `codec convert`, `codec probe` (format + `info` labels),
and `codec frames` (all new containers + animated GIF/WebP frames). Codec
formats, limits, and asset support (`png`, `gif`, `webp`, `jpg`, `jpeg`,
`glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`, `mp3`, `flac`, `ogg`,
`opus`; multi-frame GIF/WebP animate deterministically in image nodes/clips)
are documented in `docs/codecs.md`. Global non-mutating commands include
`font list`, `text measure`, `codec capabilities`, `codec hardware`, and
`audio instruments`; `font import`/`font remove` are global mutating.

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

Single-effect plugin:

1. Push `marketplace.json`, `README.md`, and `effect.ncut` to the default
   branch of a clearly named GitHub repo.
2. Add topic `NinoCut-marketplace` (e.g.
   `gh repo edit OWNER/REPO --add-topic NinoCut-marketplace`).
3. Build `plugin.wasm`, tag `vX.Y.Z`, push the tag, and create a GitHub
   Release attaching the asset named exactly `plugin.wasm`, e.g.
   `gh release create v1.0.0 plugin.wasm --title "..." --notes "..."`.

Multi-effect suite (for example official `theMikudev/NinoCut-MainFX`):

1. Push root suite `marketplace.json`, root `README.md`, and each
   `plugins/<slug>/{marketplace.json,README.md,effect.ncut}` project.
2. Add both topics:
   `gh repo edit OWNER/REPO --add-topic NinoCut-marketplace --add-topic NinoCut-suite`.
3. Build each plugin with the SDK builder separately
   (`Build.exe --dir plugins/<slug> --out dist/<asset>`) and create tag
   `vX.Y.Z`; attach one GitHub Release asset per suite entry using the exact
   declared `asset` names (or safe default `<id>.wasm`), e.g.
   `gh release create v1.0.0 dist/brightness.wasm dist/contrast.wasm --title "..." --notes "..."`.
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
| `invalid_metadata` schema/type/id/params | Use `ninocut.plugin/v2`, `type:"effect"`, valid id (1–128 ASCII `[A-Za-z0-9._:-]`, no `..`), finite f32 params with `min<=default<=max`. |
| `invalid_dsl` with line/column | Fix reported location: missing `;`/`}`, `=` vs `==`, single `&`/`|`, unterminated comment/string. |
| unknown parameter/function | Declare param under `effect.params`; only listed builtins exist. |
| bool assignment/ternary error | Keep bools only inside ternary conditions. |
| transparent pixel errors | Input RGB is premultiplied-alpha normalized; respect alpha. |
| no versions / install fails | Tag must be `vX.Y.Z` (valid semver); single releases need `plugin.wasm`, suite releases need at least one suite asset; repo needs topic; refresh index. |
| suite install says `--plugin` required/unknown | Suite repositories require `plugin marketplace-install <target> --plugin ID`; list ids from `marketplace-info <target> --json` `suite_metadata.plugins[].id`. Single-effect repos reject `--plugin`. |
| `plugin.marketplace.suite_not_indexed` | Suites need topics `NinoCut-suite` and `NinoCut-marketplace`; refresh the cached index after adding topics. |
| suite release missing asset | Chosen tag lacks the suite entry's `.wasm` asset; attach it, pick a containing tag, or use `latest` on update to pick the newest release containing it. |
| params JSON rejected | Use declared float names with numeric values or hex blob. |

## Hard rules

- Never add native DLL loading, Web/JS plugin runtimes, plugin permissions/
  capabilities, non-effect plugin kinds, Ed25519 trust keys, or marketplace
  publishing; never bypass the WASM sandbox. Suites contain only effect-only
  WASM plugins and still require declared `asset` basenames plus topics
  `NinoCut-marketplace` and `NinoCut-suite`.
- Check reported repository, tag, version, and checksum on install/update; treat
  plugin metadata, WASM, and archives as untrusted input. Do not install
  unreviewed plugins or invent successful builds. Publish/tag only when the user
  asks.
