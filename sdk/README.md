# NinoCut Plugin SDK

The packaged SDK (`NinoCut-<version>-plugin-sdk.zip` attached to every NinoCut
GitHub Release) contains everything needed to build a self-contained effect
plugin: `Build.exe` (Windows), `build` (Linux), and `template/` with a working
`marketplace.json`, `README.md`, and `effect.ncut`. This repository folder holds
the builder source, template, and packaging inputs.

**Read `TUTORIAL.md` (or [`docs/plugin-development.md`](../docs/plugin-development.md)
in the NinoCut repository) before writing or publishing a plugin.** It is the full
reference for repository requirements, manifest schemas, the v3 (and legacy v2)
DSL, typed/animated parameters, inputs/output, skills, local testing, and the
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

   The builder needs no network, Rust toolchain, or other runtime. It routes by
   manifest schema: `ninocut.plugin/v3` builds the rich ABI v2 module
   (`process_v2`) with typed/animatable parameters, presets, extra inputs,
   rgba8/rgba32f output, and validation of plugin `SKILL.md` files;
   `ninocut.plugin/v2` remains supported as the legacy float-only ABI v1
   compiler. It validates `marketplace.json`, README presence, listed skill
   files for v3, optional project `assets/` files, and `effect.ncut`, then
   writes `plugin.wasm` atomically (or the path given by `--out`) and a
   deterministic native `.ncx` package alongside it (`plugin.ncx` by
   default; use `--package-out PATH`, `--package-version SEMVER`, or
   `--no-package` to customize). The `.ncx` contains `manifest.json`,
   `effect.wasm`, `README.md`, declared skills, and `assets/`.
4. Inspect and install the package locally (offline):

   ```powershell
   ninocut plugin inspect .\plugin.ncx --json
   ninocut plugin install .\plugin.ncx --json
   ninocut plugin enable <plugin-id> --json
   ```

   `plugin inspect` is non-mutating. `plugin install <file.ncx>` records the
   package version/tag/BLAKE3/SHA-256 provenance and installs atomically;
   installing an updated `.ncx` for the same plugin id updates it while
   preserving `enabled`. Legacy directory installs
   (`ninocut plugin install . --version 1.0.0 --json`) remain supported.

   v3 plugins can ship optional skill files (`SKILL.md` and/or
   `skills/<slug>/SKILL.md`) listed in the manifest `skills` array. Installs
   copy and validate them, and `ninocut --get-skills --dir PATH` delivers
   enabled plugin skills to agents alongside the bundled skills. Optional
   `assets/...` files are installed only inside the plugin package directory.
5. Apply the effect while rendering:

   ```powershell
   ninocut render start project.json --output out.mp4 --frames 0:120 `
     --effect-plugin <plugin-id> --effect-preset soft `
     --effect-params '{"intensity":{"keyframes":[{"frame":0,"value":0.0},{"frame":30,"value":1.0}],"interpolation":"ease"}}' `
     --effect-input matte=./matte.png --session-id <ID> --json
   ```

6. Publish a GitHub Release tagged `vX.Y.Z` (semantic version) with the fixed
   asset name `plugin.wasm`, and add the GitHub topic
   `NinoCut-marketplace` to the repository.

> Official effect plugins (including glow, deep glow, drop shadow, and the rest
> of the ~1,100-effect MainFX suite) are **not bundled** with NinoCut. Install
> them explicitly with `ninocut plugin install-official --json` (use
> `--dry-run --json` first to see plugin counts and download size).

See `TUTORIAL.md` for the v3 manifest examples, full DSL reference, parameter
packing/animation, plugin skills, suite layout with optional `path`, builder
behavior, marketplace commands, security model, and troubleshooting.
