# ADR 0034: Persistent plugin state for temporal/simulation effects

- Status: accepted (2026-12-18)
- Source: remaining SDK gap for stateful simulation/particles across frames.

## Manifest v3

`effect.state_bytes`: optional unsigned integer, default 0, max 1_048_576
(1 MiB), allowed for v3 image and audio manifests; v2 rejects non-zero/unknown.
State is per `WasmEffect` instance, deterministic, zero-initialized on first
run, and retained across successful `run_v2`/`run_audio` calls. Host API:
`WasmEffect::reset_state(&mut self)` zeroes it again. On guest failure/status
non-zero or trap the previous state is kept unchanged (trap still poisons the
instance). Callers that need temporal state render frames sequentially with
one instance (CLI already applies post-effects sequentially in frame order for
all formats including `--split`; single-frame/random frame renders start from
fresh zero state, which is deterministic and documented).

## ABI v2 context extension (uses reserved bytes 64..96)

When `state_bytes > 0`, context fields: 64 u32 state_ptr; 68 u32 state_len
(= state_bytes); 72 u32 state_flags (bit0 fresh_zero=1 on the first run of an
instance after load/reset, 0 otherwise); 76..96 reserved zero. When
state_bytes==0 all these fields are zero. Host allocates the mutable state
buffer through guest alloc after inputs/params and before guest output;
deallocation reverse order becomes output, state, extra inputs reverse, source,
params, context (image) and output, state, input, params, context (audio).
Guest may mutate the state bytes in place; host reads them back only after
successful status=0 and stores them.

## SDK DSL v3

Top-level `state NAME[SIZE];` declaration (f32 array, SIZE integer literal
1..=4096, max 32 state arrays, total state floats <=65536 and <=255? keep
same 65536; names unique across buffers/state). State arrays persist across
calls and are addressed via `NAME[index]` read/write exactly like buffers
(out-of-range read 0, write ignored); `buffer` arrays remain process-local and
zeroed each call. State arrays are not zeroed by guest code. Compiler loads
state_ptr/state_len from context; accesses use state_ptr + declaration offset;
validates state_len >= required bytes (status 1 if too short); no init loop.
Manifest `effect.state_bytes` must equal total state bytes computed by builder
(4 * total state floats); mismatch or state declarations without manifest
field (or vice versa) fail builder validation with clear diagnostic. Audio DSL
supports state declarations too (compiler emits process_audio with state_ptr;
same validation). Builder JSON may add additive `state_bytes` field.

## Tests

Host: state zero first run, mutation visible next run, flags fresh only first,
reset_state, failure/status non-zero leaves prior state, trap poisons, state
limit validation, allocation/free order, image and audio; legacy manifests
state_bytes=0 unchanged. SDK: state counter/accumulator across wasmtime calls,
state+buffer coexistence, out-of-range, audio state, manifest mismatch errors,
legacy unchanged. Docs/skills updated in integration phase.
