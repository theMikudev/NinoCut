# ninocut-conformance

Conformance evidence for NinoCut: a checked-in golden-frame corpus, bounded
frame-cache soak tests, deterministic importer fuzz tests, and a tiny CPU
benchmark.

This crate is a library plus integration tests. It does not add a CLI command,
a build script, or network access.

## Golden-frame corpus

`corpus/golden_frames.json` stores one BLAKE3 hash per case. The hash domain is
width, height, and RGBA8 pixels, matching `ninocut_render::Frame::content_hash`.

Seven scenes are built through public APIs and rendered with
`ninocut_engine::SceneRenderer` on the CPU backend:

| Scene | Evidence |
| --- | --- |
| `shape-mosaic` | rounded rects, ellipse, shadow, `slide_in` animation, 64x64 and 128x128 |
| `strokes` | fill + inside stroke on an ellipse, rounded-rect stroke, thin stroke |
| `effects` | combined blur and shadow on a rounded rect, alpha ellipse |
| `html-gradient` | engine HTML/CSS linear gradient, border radius, box shadow |
| `text` | bundled OFL Noto Sans text with multi-line layout (skipped if absent) |
| `glb-triangle` | in-memory GLB fixture imported by `ninocut_3d::import_bytes` |
| `timeline-overlay` | generated overlay frame with a wipe transition |

`shape-mosaic` supplies three animation frames (0, 15, 30) and two output
resolutions. Every other scene supplies one fixed case. Each case is rendered
twice with the frame cache cleared in between, then checked for byte equality,
content-hash equality, corpus hash equality, and output dimensions.

### Regenerating hashes

Regeneration is deliberately test-only:

```pwsh
$env:NINOCUT_CONFORMANCE_UPDATE = "1"
cargo test -p ninocut-conformance --test golden_frames
Remove-Item Env:NINOCUT_CONFORMANCE_UPDATE
```

Review the corpus diff. Regenerate only for an intentional renderer or font
change; always report the changed cases in the change description.

### Limits

- CPU backend only. GPU output is not golden.
- Hashes are canonical for this repository's reference environment: current
  renderer, bundled `assets/fonts/NotoSans-Regular.ttf`, and the host's
  floating-point behavior. They are not expected to match across unrelated
  implementations or font builds.
- The HTML parser parses fragments without requiring a doctype, so ordinary
  fragments do not emit `html_malformed_html`; genuinely malformed markup still
  emits recoverable tree-construction diagnostics. The golden renderer treats
  `html_malformed_html` as allowed because it does not affect pixels; every
  other render warning is fatal for a golden case.
- The text scene is skipped when the bundled font is absent. The corpus may
  retain its text entry in that situation; other scenes still verify.
- `timeline-overlay` uses an in-memory generated frame, not a decoded video
  file. FFmpeg decoding is not part of this corpus.

## Frame-cache bounds

`ninocut-engine` now exposes:

- `ninocut_engine::render::DEFAULT_FRAME_CACHE_BYTES` (256 MiB)
- `SceneRenderer::with_cache_budget(backend, bytes)`
- `SceneRenderer::set_cache_budget(bytes)` / `cache_budget()`
- `SceneRenderer::cache_report()` returning
  `ninocut_engine::render::FrameCacheReport { budget_bytes, bytes, entries }`
- `NINOCUT_FRAME_CACHE_BYTES` for the existing default constructors (missing or
  invalid values fall back to 256 MiB; `0` disables caching)

Tests:

- 10,000 cache insertions through public render calls stay under a 4 KiB
  budget.
- A 1,000-frame animated render loop stays under a 32 KiB budget, never exceeds
  the derived entry bound, and reproduces frames 0, 500, and 999 exactly after
  the cache is cleared.
- Budget shrinking evicts immediately; a frame larger than the budget is not
  cached; `cache_report` tracks budget, bytes, and entries.

## Importer fuzz tests

Each importer receives 500 deterministic seeded mutations from
`mutate::DeterministicRng` (splitmix64). Mutations are bit flips, byte
replacement, truncation, insertion, and deletion. Targeted malformed documents
are also exercised. The assertion is bounded and simple: a typed result or a
parsed value, never a panic.

| Target | Input |
| --- | --- |
| glTF / GLB | valid in-memory GLB mutated at arbitrary byte offsets |
| OpenTimelineIO | minimal valid timeline JSON, ASCII mutations |
| HTML / CSS | document and stylesheet seeds mutated independently, 4,096 element cap |
| Plugin manifest | valid manifest JSON via `from_json`, 100 files via `from_path`, plus malformed fields |

This is not a coverage-guided fuzzer. It cannot prove parser safety; it is a
fast regression net for panics and unbounded allocation on common malformed
inputs.

## CPU benchmark

`tests/benchmark.rs` renders 100 frames of `shape-mosaic` at 128x128 with the
frame cache disabled and prints the total and per-frame time. There is no
wall-clock assertion.

Baseline measured on this Windows development machine (Rust 1.100.1):

| Profile | Total | Per frame |
| --- | --- | --- |
| release | 140 ms | 1.40 ms/frame |
| debug | 947 ms | 9.47 ms/frame |

Run it with:

```pwsh
cargo test -p ninocut-conformance --test benchmark -- --nocapture
cargo test --release -p ninocut-conformance --test benchmark -- --nocapture
```

These numbers are a smoke baseline for spotting large regressions, not a
benchmark framework. Timing varies with CPU, load, and profile.

## Layout

```
crates/ninocut-conformance/
  Cargo.toml
  README.md
  corpus/golden_frames.json
  src/golden.rs       scene definitions, corpus generation, hash helpers
  src/mutate.rs       seeded mutation generator
  tests/golden_frames.rs
  tests/cache_bounds.rs
  tests/import_fuzz.rs
  tests/benchmark.rs
```