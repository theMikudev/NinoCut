# NinoCut Plugin SDK

The packaged SDK (`NinoCut-<version>-plugin-sdk.zip` attached to every NinoCut
GitHub Release) contains everything needed to build a self-contained effect
plugin: `Build.exe` (Windows), `build` (Linux), and `template/` with a working
`marketplace.json`, `README.md`, and `effect.ncut`. This repository folder holds
the builder source, template, and packaging inputs.

**Read `TUTORIAL.md` (or [`docs/plugin-development.md`](../docs/plugin-development.md)
in the NinoCut repository) before writing or publishing a plugin.** It is the full
reference for the repository requirements, DSL, parameters, local testing, and
release workflow.

## Quickstart

1. Copy `template/` to a new plugin repository and edit `marketplace.json`,
   `README.md`, and `effect.ncut`.
2. Validate the project:

   ```powershell
   .\Build.exe --dir . --check --json
   ```

   ```bash
   ./build --dir . --check --json
   ```

3. Build `plugin.wasm`:

   ```powershell
   .\Build.exe --dir .
   ```

   ```bash
   ./build --dir .
   ```

   The builder needs no network, Rust toolchain, or other runtime. It validates
   `marketplace.json` (`ninocut.plugin/v2`), README presence, and `effect.ncut`,
   then writes `plugin.wasm` atomically (or the path given by `--out`).
4. Install locally for testing:

   ```powershell
   ninocut plugin install . --version 1.0.0 --json
   ninocut plugin enable <plugin-id> --json
   ```

5. Publish a GitHub Release tagged `vX.Y.Z` (semantic version) with the fixed
   asset name `plugin.wasm`, and add the GitHub topic
   `NinoCut-marketplace` to the repository.

See `TUTORIAL.md` for the DSL reference, parameter packing, marketplace
commands, security model, and troubleshooting.
