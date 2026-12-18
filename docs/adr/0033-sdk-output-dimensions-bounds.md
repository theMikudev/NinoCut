# ADR 0033: SDK v3 output dimensions/bounds and custom-sized plugin output

- Status: accepted (2026-12-18)
- Source: remaining plugin SDK gap (OUTPUT-DIMENSIONS / OUTPUT-BOUNDS).

## DSL syntax

Top-level `output` declaration remains either legacy `output rgba8;` /
`output rgba32f;` (source-sized, bounds 0,0) or a block:

```
output {
  format = rgba8;          // optional, default rgba8; rgba8|rgba32f
  width = width * 2.0;     // optional expression, default source width
  height = height;         // optional expression, default source height
  offset_x = 0.0;          // optional expression, default 0 (bounds origin)
  offset_y = 0.0;          // optional expression, default 0
}
```

Expressions may use params (all typed accessors), context `frame`, `time`,
`fps`, `duration`, source `width`/`height`, literals, math/noise/functions,
and ternary/boolean operators; they cannot reference `x`/`y`/channel
variables or sample builtins. Evaluated once per process_v2 call (deterministic
for frame/params). Result width/height must be finite and >=1; offsets finite
integer pixels after rounding (`f32.round`), stored in descriptor `bounds_x`/
`bounds_y`; width/height rounded to nearest positive integer. Guest overflow
checks status 1/2.

## Pixel semantics

- Pixel loops (all passes) run over output dimensions `out_width` x
  `out_height`. `x`/`y` are output pixel coordinates starting at 0.
- `width`/`height` remain source dimensions (legacy compatibility). New
  builtins: `out_width`, `out_height`, `origin_x`, `origin_y` (offsets as f32).
- Default channel initialization (r,g,b,a) reads source at
  `(x - origin_x, y - origin_y)` when in source bounds, else 0.
- `sample_r/g/b/a(dx,dy)` and `prev_*`/`next_*` sample at
  `(x - origin_x + dx, y - origin_y + dy)` (same as legacy when origin=0 and
  dims equal). `input_*("name", px, py, filter, wrap)` keeps absolute
  coordinates; named pass buffers use output dimensions and
  `pass_*(dx,dy)` offsets relative to current output pixel.
- Final result descriptor uses out_width/out_height, format/color_space,
  bounds_x=origin_x, bounds_y=origin_y. Named pass allocations use output
  dimensions. Same-dimensions legacy programs produce identical output to
  before.

## Manifest/builder validation

A manifest with `effect.output.dimensions == "same"` (default) must not use a
custom output block (width/height/offset expressions not statically equal to
source/0) — builder emits a clear `invalid_dsl`/metadata diagnostic; manifests
using the block must declare `"output": {"dimensions": "custom", "formats":
[...] }` including the chosen output format. Legacy `output rgba8/rgba32f;`
works with both same/custom manifests. Builder JSON success remains additive
(no new mandatory fields; optionally reports output_dimensions mode).

## Host/CLI

Host v3 validation already enforces manifest dimensions/format; ensure custom
dims in descriptor accepted/validated (max_dimension, max_output_bytes,
width*height overflow) and bounds exposed in EffectOutput. CLI custom output:
render `--effect-plugin` may produce frames with plugin output dimensions
(single-frame formats use output dims; multi-frame formats require all frames
same dims; summary width/height reflect output dims; split applies plugin in
parent so dims constant across chunks; dry-run validates). Node/inspect/HTML
uses unchanged source-sized behavior unless later node plugin integration.

## Tests

SDK runtime: custom width/height scaling, origin offsets/bounds, sample_* and
pass sampling mapping, output rgba32f and rgba8 quantize, invalid dims/overflow
statuses, manifest same-dimension rejection, identical legacy results.
Host: custom dims/bounds descriptor accepted and validated/limits.
CLI: render PNG/JPEG/WebP (and multi-frame if implemented) with custom-sized
plugin output; split; summary dims; error cases. Docs/skills updated in docs
integration phase.
