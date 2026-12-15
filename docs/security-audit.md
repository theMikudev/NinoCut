# Internal security audit

Date: 2026-12-15
Scope: repository source, CLI surface, plugins, install/update, daemon, FFmpeg
and font payloads. This is an internal review, not an independent audit.

## Threat boundaries

- Project/scene JSON, HTML/CSS, glTF, OTIO, plugin manifests, and install
  payloads are untrusted input.
- JavaScript runs in Boa with no network, filesystem, modules, workers, canvas,
  or OS access; virtual clock, seeded RNG, deterministic budgets.
- WASM effects run in wasmtime with an empty-allowlist linker; only
  `env.ninocut_trace(i32,i32)` is linked; memory/table/module/input/output/
  params/stack/fuel limits apply.
- Native plugins are opt-in and run in-process; they are checked for entrypoint
  containment and BLAKE3 checksum but are **not sandboxed**.
- The daemon binds loopback only and requires a per-session token.
- The marketplace is file-based; signatures and payload checksums are verified.
- Uninstall deletes only manifest-listed paths.

## Evidence

- `cargo test --workspace`: 802 tests pass (JS sandbox, WASM host, native
  host/policy, path traversal, install/update/uninstall, schema validation).
- `cargo check --workspace --all-targets`: clean.
- Unsafe inventory: 22 occurrences, all in Windows process launch
  (`process_launch.rs`) or the native plugin FFI boundary
  (`native/dynamic.rs`) plus the test cdylib fixture. Each block carries a
  `// SAFETY:` justification; other crates use `#![forbid(unsafe_code)]` where
  applicable.
- Install matrix `docs/install-matrix-report.json`: 12/12 steps (fresh install,
  idempotent reinstall, update, failed-update rollback, residue-free uninstall).
- No HTTP client, telemetry, analytics, or runtime download path exists in the
  engine. FFmpeg and the OFL font are embedded/offline.
- No credentials or secrets are stored in the repository.

## Findings

No critical or high-severity issue was identified in this internal review.

Residual risks:

- Native plugins have host privileges; only enable reviewed libraries.
- The FFmpeg payload is a prebuilt LGPL shared build; its independent supply
  chain and advisory status are not verified by this review.
- `cargo audit` / `cargo deny` are not available in the offline toolchain, so a
  dependency advisory scan was not run.
- An independent security audit remains an external 1.0 gate item.