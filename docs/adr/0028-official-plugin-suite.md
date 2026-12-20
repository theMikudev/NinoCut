# ADR 0028: Official plugin suite repository, suite manifests, and additive official/suite index flags

- Status: accepted
- Date: 2026-12-17
- Source: user requirement to consolidate official NinoCut effects in one multi-effect repository

## Context

ADR 0017 defined one effect plugin per GitHub repository with root
`marketplace.json` (`ninocut.plugin/v2`), a `plugin.wasm` release asset, and
the `NinoCut-marketplace` GitHub topic. Official NinoCut plugins are now
consolidated in the public repository
<https://github.com/theMikudev/NinoCut-MainFX>, which contains multiple
effect-only plugins. The marketplace index and client must identify that
repository as official and as a suite without breaking existing single-plugin
repositories or index JSON.

## Decisions

### 1. Additive official/suite flags in the root marketplace index

The root `marketplace.json` index keeps schema
`ninocut.marketplace-index/v1`. Its entry objects add optional booleans:

- `official`: true only for the canonical allowlisted repository
  `https://github.com/theMikudev/NinoCut-MainFX` (owner/repository comparison
  is case-insensitive). The indexer defines this allowlist as a constant.
- `suite`: true when the GitHub Search API item `topics` array contains
  `NinoCut-suite` (case-insensitive).

False flags are omitted from serialized entries so existing index JSON and
canonicalization are unchanged for ordinary repositories. The indexer still
pages the `NinoCut-marketplace` search API with existing pacing/retry/dedup
rules and sorts entries by `name` then `repository`. The checked-in root
index contains the live MainFX entry (`name: "NinoCut-MainFX"`,
`repository: "https://github.com/theMikudev/NinoCut-MainFX"`,
`official: true`, `suite: true`). The client parser accepts omitted flags
(default false), preserves canonical sort/unique repository validation, and
exposes `official`/`suite` in search and info output.

### 2. Suite repository manifest (`ninocut.plugin-suite/v1`)

A suite repository's root `marketplace.json` may instead use schema
`ninocut.plugin-suite/v1`:

```json
{
  "schema": "ninocut.plugin-suite/v1",
  "name": "NinoCut MainFX",
  "description": "Official NinoCut effect suite",
  "author": "theMikudev",
  "license": "MIT",
  "plugins": [
    {
      "asset": "brightness.wasm",
      "manifest": { "schema": "ninocut.plugin/v2", "...": "full effect manifest" }
    }
  ]
}
```

- `schema` is the constant, `name` is non-empty (max 200 chars), and
  `description`/`author`/`license` are optional strings.
- `plugins` is a non-empty array with no plugin-count cap (bounded only by the suite metadata size limit), in deterministic
  declaration order. Each entry contains a nested full
  `ninocut.plugin/v2` `manifest` (same effect-only validation as a single
  plugin) and an optional `asset`.
- `asset` is an optional safe release basename ending in `.wasm`
  (`[A-Za-z0-9_-][A-Za-z0-9._-]*\.wasm`, at most 128 bytes, no path
  separators and no `..`). When omitted it defaults to `<id>.wasm`; if that
  default is not safe (for example an id containing `:`) validation fails and
  an explicit safe asset is required.
- Plugin ids and resolved asset file names must be unique (asset uniqueness is
  case-insensitive); nested manifests keep the effect-only
  `type: "effect"` and finite float param rules unchanged.
- Unknown fields, unknown schemas, empty suites, duplicate ids/assets, and
  unsafe asset names are rejected. The suite schema is published at
  `schemas/plugin-suite.schema.json` and embedded in `ninocut-schemas`.

### 3. Official suite repository layout and releases

The official suite repository `theMikudev/NinoCut-MainFX` has this layout:

```text
marketplace.json              root suite manifest (ninocut.plugin-suite/v1)
README.md                     suite overview and per-plugin index
plugins/<slug>/marketplace.json   per-plugin ninocut.plugin/v2 manifest
plugins/<slug>/README.md          per-plugin required README
plugins/<slug>/effect.ncut        per-plugin .ncut shader source
```

Each `plugins/<slug>/` directory is a complete plugin project checked and
built with the SDK builder (`Build.exe --dir plugins/<slug> ...` on Windows
or `build --dir plugins/<slug> ...` on Linux). Each plugin manifest is
duplicated in the root suite manifest's `plugins[].manifest` entry and the
root entry's `asset` names the release asset (for example
`brightness.wasm`; the default is `<id>.wasm` when safe). Releases use tags
`vX.Y.Z` (semver) and attach each plugin's WASM payload under its declared
asset name instead of the single-plugin fixed `plugin.wasm` name.

Suite repositories must carry the GitHub topics `NinoCut-marketplace` and
`NinoCut-suite`. The official repository is allowlisted by the canonical URL
above; `official: true` is never inferred from the repository name alone.

### 4. Client and CLI behavior

- The client parses a repository root `marketplace.json` as either
  `ninocut.plugin/v2` or `ninocut.plugin-suite/v1` and rejects other/unknown
  schemas. Suite metadata is accepted only when the cached index entry for that
  repository has `suite: true`; otherwise the client returns the typed
  `plugin.marketplace.suite_not_indexed` error explaining that the repository
  needs topics `NinoCut-suite` and `NinoCut-marketplace` and a refreshed index.
  A cached `suite: true` entry whose metadata is a single plugin is rejected
  as inconsistent.
- `plugin marketplace-info` adds `kind` (`effect`|`suite`),
  `official`, and `suite`. Single-effect entries keep `manifest`; suite
  entries omit `manifest` and include `suite_metadata` with
  `name`/`description`/`author`/`license` and a `plugins` array of
  `id`/`name`/`effect`/`params`/`asset`.
- `plugin marketplace-versions` for a suite lists valid `v<semver>` releases
  containing at least one resolved suite asset, sorted semver descending, with
  the highest stable release marked `latest` (highest prerelease fallback) and
  all release assets included (top-level `size` is populated only when a
  release matches exactly one expected asset, otherwise null).
- `plugin marketplace-install <target> [--version TAG|latest] [--plugin ID]`
  adds `--plugin`. Single-effect repositories reject `--plugin`. Suite
  repositories require `--plugin` selecting a suite plugin id; missing or
  unknown ids produce a typed error listing the available ids. The chosen
  release must contain that plugin's asset (clear `not_found` error otherwise).
  The client verifies the asset's GitHub `sha256:` digest when present,
  BLAKE3 checksum, WASM header, and size limit, then installs atomically.
- `InstalledRecord`/`installed.json` adds optional `asset: Option<String>`
  (serde default, omitted when absent for backward compatibility). Single
  marketplace installs record `plugin.wasm`; suite installs record the suite
  asset file name. Legacy records without `asset` parse as `None`.
- `plugin marketplace-update <installed-id> [--version TAG|latest]`: for a
  suite-installed plugin, the client refetches the suite manifest from the
  recorded repository, finds the plugin entry by id and its resolved asset, and
  selects the requested tag or (for latest) the highest stable release
  containing that asset (falling back to the highest prerelease containing it).
  Updates verify the asset and use registry atomic replacement preserving
  `enabled` and rolling back on failure.
- Existing single-effect registry/marketplace behavior, local installs, and the
  removed `marketplace-publish` `not_implemented` behavior are unchanged.

## Consequences

- Existing single-plugin repositories, their fixed `plugin.wasm` assets, and
  existing index JSON remain valid; the schema/CLI changes are additive.
- `NinoCut-MainFX` installs individual effect plugins via `--plugin` while
  sharing one repository, release stream, and index entry.
- Suite acceptance is tied to the cached index `suite` flag and repository
  topics, preventing unlabelled repositories from silently changing client
  behavior; users refresh the index after adding the topics.
- Tests cover suite schema validation, official/suite index flags, indexer
  fixture detection, suite info/versions/install/update flows, single-plugin
  `--plugin` rejection, and existing single-effect behavior.
