# ADR 0017: GitHub-hosted effect-plugin marketplace, effect-only WASM plugins, and SDK

- Status: accepted (post-1.0 plugin system)
- Date: 2026-12-16
- Source: user plugin-system and marketplace requirements

## Context

The previous plugin system supported native C ABI libraries, broad plugin
capabilities, a signed file-based marketplace index, and Ed25519 trust keys.
The product is AI-agent-first and effect-centric. Plugins are now a single
purpose feature: **one plugin provides exactly one effect**, distributed
through a GitHub-topic marketplace and built with our self-contained SDK.

## Decisions

### 1. Effect-only, WASM-only plugins

- A plugin has metadata `type: "effect"` and exactly one `effect` object.
- No native libraries/DLLs, no Web/JS plugins, no importer/exporter/codec/
  renderer/timeline/scene-node/inspection/asset-provider plugin types, and no
  plugin permissions grants. Plugins execute only through the existing
  sandboxed `ninocut.effect/v1` WebAssembly ABI (no WASI/network/filesystem/
  process/clock/randomness).
- Remove the native C ABI host, Ed25519 signed marketplace index/trust keys,
  `plugin marketplace-publish`, and the old broad capability manifest.

### 2. Plugin repository metadata (`marketplace.json` at repo root)

Schema `ninocut.plugin/v2`. Required fields: `schema`, `id`, `name`,
`type` (must be `"effect"`), `effect`. Optional fields: `description`,
`author`, `license`, and `effect.params`.

```json
{
  "schema": "ninocut.plugin/v2",
  "id": "com.example.brightness",
  "name": "Brightness",
  "type": "effect",
  "description": "Adjusts pixel brightness and contrast.",
  "author": "Example",
  "license": "MIT",
  "effect": {
    "name": "Brightness",
    "description": "Adjusts normalized RGB channels.",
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

- `id` is a stable NinoCut-style id (same validation as node ids).
- `effect` is exactly one object with non-empty `name`; `description`
  defaults to empty; `params` is optional (max 64).
- Each param: `name` matches `[A-Za-z_][A-Za-z0-9_]*`, `type` must be
  `"float"`, `default` finite, optional `min`/`max` finite and
  non-contradictory (default within bounds), optional `description`.
- The plugin source is `effect.ncut` in the repository root; the compiled
  release asset is `plugin.wasm` (fixed name, uploaded to every GitHub
  Release). `README.md` (or `readme.md`) is required by the builder.
- The plugin repo must set the GitHub topic `NinoCut-marketplace`.

### 3. Main marketplace index (`marketplace.json` at NinoCut repo root)

Schema `ninocut.marketplace-index/v1`:

```json
{
  "schema": "ninocut.marketplace-index/v1",
  "plugins": [
    { "name": "ninocut-brightness", "repository": "https://github.com/owner/ninocut-brightness" }
  ]
}
```

- Sorted deterministically by `name`, then `repository`; unique repository
  links. `name` is the GitHub repository name.
- A GitHub Actions workflow (`.github/workflows/plugin-marketplace.yml`) runs
  hourly (cron `0 * * * *`) and on manual dispatch. It rebuilds the index
  completely each run from
  `https://api.github.com/search/repositories?q=topic%3ANinoCut-marketplace&per_page=100&page=N`.
- Respect GitHub's 10 search requests/minute budget: `per_page=100`, page
  through results, sleep at least 6 seconds between requests, so up to 1000
  repositories/minute; GitHub search caps at 1000 results. Commit the new
  `marketplace.json` to `main` automatically after rebuilding when it changed.

### 4. Client marketplace behavior

- Explicit network commands only; no background requests. GitHub API base
  defaults to `https://api.github.com`, raw base defaults to
  `https://raw.githubusercontent.com` (overridable for tests/mirrors via
  `NINOCUT_GITHUB_API_BASE` / `NINOCUT_GITHUB_RAW_BASE`). Repo default is
  `theMikudev/NinoCut`, ref `main`.
- `plugin marketplace-refresh [--cache DIR] [--repository OWNER/REPO]`:
  fetch GitHub contents metadata for the main index, compare its `sha` with
  the cached metadata hash; if unchanged report unchanged without downloading
  the file; if changed download/validate/write `marketplace.json` and
  `meta.json` (sha + repository/ref) atomically into the cache
  (default `<install-root>/cache/marketplace`, env `NINOCUT_PLUGIN_CACHE`).
- `plugin search <query> [--cache DIR]`: search the locally cached index by
  name/repository (case-insensitive substring), no network.
- `plugin marketplace-info <name-or-repository>`: resolve from local cache
  (name, `owner/repo`, or repository URL; ambiguous duplicate names error
  listing candidates), then fetch and validate that repo's root
  `marketplace.json` and return metadata + repository link. Latest release
  details stay in `plugin marketplace-versions`.
- `plugin marketplace-versions <name-or-repository>`: fetch GitHub Releases for the repo,
  accept only release tags matching `v<semver>` (`v1.2.3`,
  optional prerelease/build), filter releases with a `plugin.wasm` asset,
  sort semver descending; top entry is marked `latest` (highest stable
  semver, falling back to highest prerelease), include version, tag, assets,
  size, prerelease flag.
- `plugin marketplace-install <name-or-repository> [--version TAG|latest]`:
  fetch metadata + release `plugin.wasm` (default latest), verify checksum
  (GitHub asset digest SHA-256 when present) and BLAKE3, validate WASM header,
  install into local registry with installed version/tag/repository/checksum.
- `plugin marketplace-update <plugin-id> [--version TAG|latest]`: update an
  installed marketplace plugin using its recorded repository; preserve enabled
  state; atomic replacement with rollback on failure.
- Local `plugin list`, `plugin install <path>` (local dev plugin directory
  containing `marketplace.json` + `plugin.wasm`, optional
  `--version`), `plugin enable`, `plugin disable`, `plugin remove`
  remain. Installed plugin metadata records local id/version/tag/repository/
  checksum/enabled. `plugin marketplace-publish` is removed (any legacy
  invocation returns `not_implemented`).
- Cache and downloads are bounded; no telemetry; errors are typed.

### 5. SDK and builder

- Repository folder `sdk/` contains the SDK source/material:
  - `sdk/README.md` quickstart and `sdk/template/` (`marketplace.json`,
    `README.md`, `effect.ncut`).
  - `sdk/builder/` Rust workspace member `ninocut-plugin-builder`, pure Rust
    (no runtime/toolchain/network dependencies beyond compiled-in crates).
  - Release packaging builds the SDK zip `NinoCut-<version>-plugin-sdk.zip`
    (attached to every release) with `Build.exe` (Windows), `build` (Linux),
    README, `TUTORIAL.md`, and the template.
- Builder usage: `Build.exe [--dir PATH] [--out PATH] [--check] [--json]`.
  Defaults to current directory; requires `marketplace.json`, README
  (`README.md` or `readme.md`), and `effect.ncut`; validates metadata,
  params, README presence, and DSL; if not `--check`, compiles to
  `<dir>/plugin.wasm` (or `--out` file) atomically. Prints errors with
  line/column, exits non-zero on failure; `--json` emits a machine-readable
  result.
- **Effect DSL (`.ncut`)**:
  - Comments `//` and `/* ... */`; top-level exactly one
    `shader { statement* }`.
  - Statements: `let name = expr;` (declares mutable float variable),
    `name = expr;` or assignments to `r`, `g`, `b`, `a`; max 1024
    statements; identifiers unique; max 128 locals.
  - Built-in float variables: `r`, `g`, `b`, `a` (normalized 0..1
    premultiplied input; assigned values are clamped to 0..1 and rounded to
    8-bit output), `x`, `y` (zero-based pixel coordinates as float),
    `width`, `height` (float image dimensions).
  - Expressions (f32): decimal literals, variables, `param("name")` (must
    reference a param declared in `marketplace.json`; runtime reads
    little-endian f32 from params blob at declaration-order byte offset, or
    uses declared default when blob is shorter), `sample_r/g/b/a(dx, dy)`
    (original-input neighbor sample at current pixel + offsets rounded to
    nearest integer, clamped to image bounds), `abs(x)`, `min(a,b)`,
    `max(a,b)`, `clamp(x,lo,hi)`, `mix(a,b,t)`, `floor(x)`,
    `ceil(x)`, `round(x)`, `sqrt(x)`; arithmetic `+ - * / %` and
    unary `-`; numeric comparisons `< <= > >= == !=` produce bool; bool
    `&& || !` and parentheses; ternary `cond ? float_expr : float_expr`
    (conditions may only appear in ternary; bool values cannot be assigned
    to variables or used as floats).
  - Parameters blob passed by CLI `--effect-params`: existing hex blob still
    accepted; additionally a JSON object (e.g. `{"brightness":0.2}`) is
    accepted and packed as little-endian f32 values in declared param order
    using defaults for omitted entries.
  - Compilation emits a self-contained WASM module exporting
    `memory`, `alloc`, `dealloc`, `process` per `ninocut.effect/v1`
    using `wat` compiled in-process by the builder; no external compiler,
    runtime, or network is used. Deterministic bump allocator is reused across
    frames (host frees output, params, input in reverse allocation order).
  - Builtin `sample_*` reads the original input buffer; every effect is
    deterministic per-pixel (with optional neighbor sampling) and returns the
    same dimensions.
- Tutorial `docs/plugin-development.md` documents all creator requirements:
  repo name, README, marketplace.json, effect.ncut, SDK download/Build.exe,
  DSL reference, params, testing locally, tags `vX.Y.Z`, uploading
  `plugin.wasm` release asset, adding topic `NinoCut-marketplace`, and
  marketplace install/update usage. `skills/plugin-usage/SKILL.md` documents
  the new marketplace/plugin workflow for agents.

## Consequences

- The runtime remains offline-first and WASM-sandboxed; only explicit
  marketplace/info/versions/install/update commands use GitHub network.
- Native plugins and the old signed file index are removed; existing docs,
  tests, schemas, skills, and release workflow are updated.
- Builder is the single entry point for creators and guarantees metadata,
  README, DSL, and WASM ABI consistency without external toolchains.
