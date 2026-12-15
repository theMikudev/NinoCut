# ADR 0001: CPU reference renderer plus headless wgpu renderer

- Status: accepted
- Date: 2026-12-15

## Context

NinoCut needs deterministic, headless rendering on Windows machines with
different GPUs and drivers, and agents must be able to verify output bit for
bit.

## Decision

Ship two render paths behind one display-list contract:

1. A CPU reference rasterizer used for determinism tests, fallback, and
   machines without a usable adapter.
2. A headless wgpu renderer (Vulkan/DX12) used through offscreen surfaces.

Both consume the same `ninocut_render::DisplayList`. Feature gaps fall back to
CPU with a machine-readable warning. The render path never opens a window.

## Consequences

- Determinism can be tested without GPU variance.
- GPU-only primitives must have CPU equivalents or documented fallbacks.
- Driver version is part of the render environment fingerprint.
