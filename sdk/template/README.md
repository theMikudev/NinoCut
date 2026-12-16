# Brightness & Contrast

A NinoCut example effect plugin. It adjusts the red, green, and blue channels
around mid-gray and adds a brightness offset while preserving alpha.

## Parameters

| Name | Type | Default | Range | Description |
| --- | --- | --- | --- | --- |
| `brightness` | float | `0.0` | `-1.0` to `1.0` | Additive brightness offset in normalized RGB units. |
| `contrast` | float | `1.0` | `0.0` to `2.0` | Contrast multiplier around `0.5`. |

## Build

```powershell
.\Build.exe --dir . --check --json
.\Build.exe --dir .
```

```bash
./build --dir . --check --json
./build --dir .
```

The second command writes `plugin.wasm` next to `effect.ncut`. Upload that file
as the `plugin.wasm` asset of a GitHub Release tagged `vX.Y.Z`, and add the
GitHub topic `NinoCut-marketplace` to the repository.

## Local use

```powershell
ninocut plugin install . --version 1.0.0 --json
ninocut plugin enable com.example.brightness --json
ninocut render start project.json --output out.mp4 --frames 0:120 --effect-plugin com.example.brightness --effect-params '{"brightness":0.2,"contrast":1.1}' --session-id <ID> --json
```

See `TUTORIAL.md` (or `docs/plugin-development.md` in the NinoCut repository)
for the complete creator guide.
