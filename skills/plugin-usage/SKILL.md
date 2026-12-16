---
name: ninocut-plugin-usage
description: Use NinoCut effect-only WASM plugins from the GitHub marketplace and local registry, and author plugins with the SDK.
---

# NinoCut Plugin Usage

NinoCut plugins are **effect-only, WebAssembly-only** plugins. Every plugin
provides one effect through `plugin.wasm` and `ninocut.effect/v1` in the
sandboxed `wasmtime` host. There are no native DLL plugins, no plugin
permissions/capabilities grants, and no signed file index or trust keys.
Metadata uses schema `ninocut.plugin/v2` in `marketplace.json`.

Runtime and CLI reference: `docs/plugin-sdk.md`.
Creator tutorial, DSL, and publishing steps: `docs/plugin-development.md`.
SDK quickstart/template: `sdk/README.md` and `sdk/template/`.

## Local plugin workflow

Plugin commands are global and do not require `--session-id`.

```pwsh
ninocut plugin list --json
ninocut plugin install .\my-effect --version 1.0.0 --json
ninocut plugin enable com.example.effect --json
ninocut plugin disable com.example.effect --json
ninocut plugin remove com.example.effect --json
```

`plugin install <path>` requires a local directory with `marketplace.json` and
`plugin.wasm` (optional `README.md`); `--version` defaults to
`0.0.0-local`. The registry stores metadata, wasm, and an installed record with
id/version/tag/repository/BLAKE3 checksum/enabled/type/effect. Installs,
updates, and removals are atomic; updates preserve `enabled` and roll back on
failure. Set `NINOCUT_PLUGIN_ROOT` to isolate a registry in tests.

## Marketplace workflow (explicit network commands only)

The main index is `marketplace.json` in `theMikudev/NinoCut` (`main`), built
from the GitHub topic `NinoCut-marketplace`. Network access happens only in
the commands below; `plugin search` is offline over the local cache.

```pwsh
ninocut plugin marketplace-refresh --json
ninocut plugin search brightness --json
ninocut plugin marketplace-info brightness --json
ninocut plugin marketplace-versions brightness --json
ninocut plugin marketplace-install brightness --version latest --json
ninocut plugin marketplace-update com.example.brightness --version latest --json
```

- Selectors accept a plugin name, `OWNER/REPO`, or
  `https://github.com/OWNER/REPO`; duplicate names return an ambiguity error
  with candidates.
- `marketplace-refresh` compares the GitHub contents API blob `sha` with the
  local cache metadata and skips downloading when unchanged; pass
  `--cache DIR` or set `NINOCUT_PLUGIN_CACHE`.
- `marketplace-versions` accepts only tags matching `v<semver>` with a
  `plugin.wasm` release asset, sorted semver descending; `latest` marks the
  highest stable release (falling back to highest prerelease).
- `marketplace-install`/`marketplace-update` verify GitHub's SHA-256 asset
  digest when present, compute and store BLAKE3, validate the WASM
  magic/version-1 header, and install atomically. Updates use the recorded
  repository and preserve enabled state.
- `plugin marketplace-publish` is removed and returns `not_implemented`.
- Tests/mirrors may override `NINOCUT_GITHUB_API_BASE` and
  `NINOCUT_GITHUB_RAW_BASE`; defaults are `https://api.github.com` and
  `https://raw.githubusercontent.com`.

## Applying an effect

`--effect-params` accepts a JSON object of declared parameter names to numbers
(packed as little-endian f32 in declaration order, omitted entries use declared
defaults) or the legacy hex blob. Unknown or non-numeric parameters fail.

```pwsh
ninocut render start project.json --output out.mp4 --frames 0:120 `
  --effect-plugin com.example.brightness `
  --effect-params '{"brightness":0.2}' --session-id <ID> --json
```

## Plugin metadata minimum

```json
{
  "schema": "ninocut.plugin/v2",
  "id": "com.example.brightness",
  "name": "Brightness",
  "type": "effect",
  "description": "Adjusts brightness.",
  "author": "Example",
  "license": "MIT",
  "effect": {
    "name": "Brightness",
    "description": "Adjusts RGB channels.",
    "params": [
      {
        "name": "brightness",
        "type": "float",
        "default": 0.0,
        "min": -1.0,
        "max": 1.0,
        "description": "Additive brightness offset."
      }
    ]
  }
}
```

## Security rules

- Every runtime plugin runs as sandboxed WASM with no WASI, network,
  filesystem, process, clock, or randomness access; only
  `env.ninocut_trace(i32, i32)` is linked. Memory, table, module, input/output,
  params, dimension, stack, and fuel budgets are enforced.
- Only enabled effect plugins with verified BLAKE3 checksums and fixed
  `plugin.wasm` entrypoints load. The host frees output, params, then input in
  reverse allocation order after copying output.
- Install only reviewed plugin directories/releases from expected repositories.
  Check the reported `repository`, `tag`, `version`, and `checksum` in JSON
  output; do not treat unverified or failed downloads as installed.
- Prefer the marketplace/update commands over manual file copying; local
  installs are for development and must still provide valid `marketplace.json`
  and a valid `plugin.wasm` header.
- Never add native plugin loading or bypass the WASM sandbox for convenience.
