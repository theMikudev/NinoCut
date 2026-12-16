---
name: ninocut-plugin-usage
description: Discover, install, enable, and reason about NinoCut plugins and their capabilities.
---

# NinoCut Plugin Usage

Plugins declare capabilities (`renderer`, `effect`, `importer`, `exporter`,
`scene_node`, `timeline`, `inspection`, `asset_provider`, `codec`), permissions,
and a native or WASM entrypoint in `manifest.json`.

## Local workflow

```pwsh
ninocut plugin list --json
ninocut plugin search blur --json
ninocut plugin install .\my-plugin --json
ninocut plugin disable com.example.blur --json
ninocut plugin enable com.example.blur --json
ninocut plugin remove com.example.blur --json
```

`plugin install` accepts a local plugin directory. Installation copies the
directory, validates the manifest, verifies the entrypoint BLAKE3 checksum when
present, and enables the plugin. Set `NINOCUT_PLUGIN_ROOT` to isolate a
registry in tests.

## Signed marketplace workflow

Marketplace access is file-based and offline: no HTTP client is built in.
`--trust ID=HEX` (repeatable) or `--trust-file keys.json` is required.

```pwsh
ninocut plugin marketplace-refresh .\index.json --cache .\cache --trust acme=<64-hex> --json
ninocut plugin marketplace-search blur --cache .\cache --trust acme=<64-hex> --json
ninocut plugin marketplace-install com.example.blur --payload .\payloads --cache .\cache --trust acme=<64-hex> --json
ninocut plugin marketplace-publish .\manifest.json .\blur.wasm .\index.json --key-id acme --signing-key <64-hex-seed> --json
```

A payload file is accepted only when its BLAKE3 checksum matches the verified
record. Publishing supports a WASM entrypoint; index schema v1 cannot describe a
native-only plugin.

To apply an installed WASM effect to every rendered frame:

```pwsh
ninocut render start --session-id <ID> project.json --output out.mp4 --frames 0:120 --effect-plugin com.example.blur --effect-params 04 --json
```

The plugin must be enabled, declare the `effect` capability, and have every
declared permission granted (the CLI currently grants none automatically, so a
plugin that requests one cannot be loaded until a grants flag exists).

## Manifest minimum

```json
{
  "schema": "ninocut.plugin/v1",
  "id": "com.example.blur",
  "name": "Blur",
  "version": "1.0.0",
  "api_version": 1,
  "capabilities": ["effect"],
  "permissions": ["gpu"],
  "entrypoints": { "wasm": "blur.wasm" },
  "checksum": "<64-char blake3 hex of blur.wasm>"
}
```

## Rules

- Prefer WASM plugins for untrusted code; native plugins are an explicit trust
  boundary.
- Verify capabilities and permissions before running an effect; a plugin never
  gets ambient network/filesystem/process access.
- Marketplace signatures and payload checksums are verified before install. Do
  not present an unsigned or rejected record as verified.
- Native plugins run in-process with full host privileges. They are opt-in and
  are not a sandbox. WASM is the default sandbox for untrusted code.
- Never install a plugin from an untrusted source without review.