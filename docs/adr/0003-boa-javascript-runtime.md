# ADR 0003: Boa as the embedded JavaScript engine

- Status: accepted
- Date: 2026-12-15

## Context

HTML scenes need deterministic JavaScript without a Node.js or system runtime,
and the engine must stay pure Rust and offline.

## Decision

Embed Boa 0.20 behind `ninocut-js`. The runtime is sandboxed: no network,
filesystem, modules, workers, canvas, or OS access. Virtual time, seeded
randomness, deterministic timer ordering, and resource budgets replace ambient
authority. Scripts mutate an explicit host snapshot rather than touching the
scene directly.

## Consequences

- `rust-version = 1.85` pins Boa to 0.20 until a newer release lowers its MSRV.
- DOM and CSS support is a documented subset; unsupported APIs are rejected.
- No preemptive interruption: loops and microtasks are stopped by deterministic
  budgets, not a wall-clock watchdog.
