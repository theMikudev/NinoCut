# ADR 0011: Concurrent folder-scoped sessions (post-1.0)

- Status: superseded by ADR 0016 (2026-12-16); originally implemented in post-1.0 development (M12); 1.0 release did not include it
- Date: 2026-12-15
- Source: user requirement

## Context

The 1.0 CLI uses one implicit project session file. The user wants every start
to create a new session with a required project/export folder, keep old
sessions alive, and require a session ID for commands and stop/close.

## Decision

After 1.0, introduce concurrent sessions:

- A new start always creates a new session and requires a folder.
- Sessions are independent and are not stopped by starting another.
- Every session has a stable ID; project/export/save commands carry the ID.
- Stop/close requires the session ID.

## Consequences

- Agents must always know their session ID and folder.
- The daemon and CLI session envelope need a session-scoped routing model.
- Migration must preserve or explicitly close existing implicit sessions.
- Requires schema/CLI version bump and updated skills.
