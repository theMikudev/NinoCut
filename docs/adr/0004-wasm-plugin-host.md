# ADR 0004: WebAssembly as the default plugin sandbox

- Status: accepted; runtime and native-host parts amended by ADR 0017 (effect-only WASM plugins, no native host, no capability grants)
- Date: 2026-12-15

## Context

Third-party effects must be installable without granting ambient filesystem,
network, or process access, and failures must stay contained.

## Decision

Use wasmtime with an empty-allowlist linker as the default plugin runtime. The
host verifies manifest validity, capability + explicit permission grants,
plugin enablement, entrypoint containment, module size, and BLAKE3 checksums
before instantiation. Limits cover memory, tables, module/input/output/params
size, stack, and fuel per call. Native plugins are opt-in and use a versioned C
ABI with an explicit unsafe boundary.

## Consequences

- Effects are deterministic: fuel replaces wall-clock timeouts.
- WASI, network, filesystem, clocks, and RNG are not linked.
- Native plugins are documented as less trusted and require checksum
  verification before loading.
