# Plugin runtime and marketplace CLI reference

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Each plugin
provides exactly one effect, declares metadata `ninocut.plugin/v2` in
`marketplace.json`, and ships a compiled `plugin.wasm` release asset. Native
DLLs, web/JS plugins, broad plugin capabilities, permission grants, signed file
indexes, and Ed25519 trust keys are not supported.

For creating, compiling, and publishing a plugin with the SDK and `.ncut`
effect DSL, see [`docs/plugin-development.md`](plugin-development.md) and the
SDK in [`sdk/`](../sdk/README.md).

## Metadata schema (`ninocut.plugin/v2`)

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

## WebAssembly ABI (`ninocut.effect/v1`)

Installed plugins store `marketplace.json`, `plugin.wasm`, `installed.json`,
and an optional `README.md` under `<plugin-root>/plugins/<id>/`. The fixed
entrypoint is `plugin.wasm`; there is no configurable path and no permission
grant list.

The sandboxed `wasmtime` host exposes no WASI, networking, filesystem, process,
clock, or randomness APIs. Only `env.ninocut_trace(level: i32, value: i32)` may
be imported. Required exports: `memory`, `alloc(len: u32) -> u32`,
`dealloc(ptr: u32, len: u32)`, and
`process(in_ptr, in_len, width, height, params_ptr, params_len) -> descriptor_ptr`.

`process` returns a 20-byte little-endian result descriptor:
`status` (0 = success), `out_ptr`, `out_len`, `width`, `height`.
Output length must be `width * height * 4` (RGBA8, premultiplied, row-major).
Limits cover module size (16 MiB), memory, table, input/output, parameters,
dimensions, stack, trace entries, and deterministic fuel.

Allocation and deallocation are stack-ordered. The host allocates the input and
optional parameter buffers through `alloc`; the guest allocates its output
buffer after them. After copying the output into host memory, the host calls
`dealloc` in reverse allocation order: **output, parameters, input**. A
deterministic stack/bump allocator can therefore reclaim every buffer between
frames.

## CLI commands

Plugin commands are global and do not require `--session-id`. JSON output uses
the normal `--json` envelope. Set `NINOCUT_PLUGIN_ROOT` to isolate the local
registry (default `<install-root>/plugins`).

### Local registry

```pwsh
ninocut plugin list --json
ninocut plugin install .\my-effect --version 1.0.0 --json
ninocut plugin enable com.example.effect --json
ninocut plugin disable com.example.effect --json
ninocut plugin remove com.example.effect --json
```

`plugin install <path>` requires a local directory containing
`marketplace.json` and `plugin.wasm`; `README.md` (or `readme.md`) is copied
when present. `--version` defaults to `0.0.0-local`. The registry records
`id`, `version`, `tag`, `repository`, BLAKE3 `checksum`, `enabled`,
`type: "effect"`, and `effect`. Symlinks, oversized files, non-regular files,
invalid metadata, invalid WASM headers, and traversal ids are rejected.
Install/update/remove are staged and atomic; updates preserve the enabled state
and roll back on failure.

### Marketplace

The marketplace index lives at `marketplace.json` in `theMikudev/NinoCut`
(`main`) using schema `ninocut.marketplace-index/v1`
([`schemas/plugin-marketplace-index.schema.json`](../schemas/plugin-marketplace-index.schema.json)).
Plugin repositories are discovered from the GitHub topic
`NinoCut-marketplace` by a maintainer workflow.

Network access happens only in explicit marketplace commands. Base URLs can be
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
ninocut plugin marketplace-install <name-or-repository> [--version TAG|latest] [--cache DIR] --json
ninocut plugin marketplace-update <plugin-id> [--version TAG|latest] [--cache DIR] --json
```

- `marketplace-refresh` queries the GitHub contents API for the main index
  blob `sha`. If cached `meta.json` matches the same `sha`, repository, and
  ref, it reports `unchanged` without downloading the index; otherwise it
  downloads, validates, and atomically writes `marketplace.json` and
  `meta.json`.
- `search` is offline and searches the cached index by case-insensitive
  substring over names and repositories. With no cache it errors and instructs
  running `marketplace-refresh`.
- Selectors accept a plugin name, `OWNER/REPO`, or
  `https://github.com/OWNER/REPO`. Duplicate names produce an ambiguity error
  listing candidate repositories.
- `marketplace-info` fetches and validates the plugin repository's root
  `marketplace.json` via
  `{raw-base}/{owner}/{repo}/HEAD/marketplace.json`.
- `marketplace-versions` reads GitHub Releases, ignores drafts and tags not
  matching `^v<semver>$`, requires a `plugin.wasm` asset, sorts by semantic
  version descending, and marks the highest stable release as `latest` (or the
  highest prerelease when no stable release exists).
- `marketplace-install` downloads `plugin.wasm` within size/time limits,
  verifies the GitHub asset `sha256:` digest when present, computes and stores
  the BLAKE3 checksum, validates the WASM magic/version-1 header, and installs
  atomically with `version`, `tag`, and `repository`.
- `marketplace-update` uses the installed plugin's recorded repository,
  updates to the requested tag or latest release, preserves `enabled`, and
  leaves the previous installation intact on any verification or replacement
  failure.
- `plugin marketplace-publish` is removed; invoking it returns the typed CLI
  error code `not_implemented`.

## Applying an installed effect

`--effect-params` accepts either a legacy hex byte blob or a JSON object of
declared parameter names to numbers:

```pwsh
# JSON parameter object (packed as little-endian f32 in declared order; omitted
# parameters use their declared defaults)
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.brightness --effect-params '{"brightness":0.2}' `
  --session-id <ID> --json

# Legacy hex blob
ninocut render start project.json --output out.png --frame 0 `
  --effect-plugin com.example.xor --effect-params ff --session-id <ID> --json
```

Unknown parameter names and non-numeric values are rejected. The plugin must be
installed and enabled; disabled plugins, checksum mismatches, invalid metadata,
unsupported imports, traps, and budget overruns return typed errors.
