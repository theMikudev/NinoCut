# ADR 0007: Minimal stdio MCP bridge (removed)

> Status: removed after 1.0. The `ninocut-mcp` crate and `ninocut mcp`
> command were deleted; agents use the JSON CLI directly.

- Status: accepted
- Date: 2026-12-15

## Context

Some agent frameworks prefer MCP tools over shell commands, while NinoCut's
public contract is its JSON-speaking CLI.

## Decision

Ship an optional `ninocut mcp` command that speaks newline-delimited JSON-RPC
on stdio and exposes one generic `ninocut` tool. The tool accepts a validated
argument array, appends `--json`, spawns the current executable without a
shell, and returns the CLI envelope. Only read/render/project/plugin commands
are exposed; `mcp` and daemon internals are rejected to prevent recursion.

## Consequences

- The bridge cannot drift from the CLI contract; it returns the same envelopes.
- No extra protocol surface or dependencies inside the engine.
- stdout is reserved for JSON-RPC; logs and child stderr never pollute it.
- HTTP/SSE transports are out of scope; agents that need them wrap this bridge.
