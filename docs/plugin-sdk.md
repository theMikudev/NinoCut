# Plugin SDK overview

NinoCut plugins are described by `manifest.json` and loaded by capability. The
manifest schema is published at `schemas/plugin-manifest.schema.json` and
validated by `ninocut-plugins`.

## Manifest

Required fields: `schema` (`ninocut.plugin/v1`), `id` (stable node id),
`name`, `version` (semver), `api_version` (1), at least one capability, and
an entrypoint. Optional: description, author, license, permissions, checksum,
signature.

Capabilities: renderer, effect, importer, exporter, scene_node, timeline,
inspection, asset_provider, codec. Permissions are declared explicitly and must
be granted by the host; nothing is ambient.

## Safety rules

- The host checks enabled state, capability, every declared permission, manifest
  validity, entrypoint containment, size, and checksum before loading.
- WASM: `ninocut.effect/v1` with exports `memory`, `alloc`, `dealloc`,
  `process`; only `env.ninocut_trace(i32,i32)` is linked. Fuel, memory, table,
  input/output, params, module, and stack budgets apply.
- Native: `ninocut.native.effect/v1` exports `ninocut_effect_abi_version`,
  `_descriptor`, `_create`, `_process`, `_destroy`. Native code runs
  in-process and is not sandboxed; it is opt-in.
- No network, filesystem, process, clock, or RNG access is provided to WASM.

## Marketplace

`ninocut.plugin-index/v1` records include an Ed25519 signature. The CLI
verifies locally configured trust keys and BLAKE3 payload checksums before
install. Publishing supports WASM entrypoints in schema v1.

## Applying effects

```pwsh
ninocut plugin install .my-effect --json
ninocut plugin enable com.example.effect --json
ninocut render start project.json --output out.mp4 --frames 0:120 --effect-plugin com.example.effect --effect-params 04 --json
```

The CLI currently grants no permissions automatically; an effect that declares
none can be loaded. A plugin requesting a permission needs a future grants flag
or Rust host embedding.
