# ADR 0016: Folder-owned session state, strict session IDs, and per-session watcher

- Status: accepted (amends and supersedes ADR 0011)
- Date: 2026-12-16
- Source: user requirements (post-1.0 session hardening)

## Context

ADR 0011 introduced concurrent folder-scoped sessions stored as one global
record per session under the user data directory. It allowed multiple live
sessions in the same folder, auto-created missing folders, kept a legacy
single-project session file (v1) and scripted commands without an active
session ID, and had no background persistence. That is not reliable enough for
AI agents: an implicit active project can be edited by mistake, a crashed
command can leave state ambiguous, and another agent does not know which
session owns a project folder.

## Decision

1. **Folder reality and ownership**
   - `session start --folder DIR` requires an existing directory that is not a
     filesystem root. Missing, non-directory, or root paths fail with a typed
     JSON error before any record is created. The CLI never creates the folder.
   - A folder is owned by at most one live session. Ownership is an exclusive
     ``.ninocut/active.json`` lock created atomically with `create_new` and
     containing the session id, creation time, watcher pid, and resource policy.
     A stale lock whose watcher is dead is detected and recovered, not reused.
   - A folder holds at most one project. The durable folder state records the
     one project file path; a second `project create` or a different
     `project open` is rejected. `project close` clears the open project but
     keeps the folder's one project identity so it can be reopened.

2. **State lives inside the project folder**
   - Durable session and project state lives under `<folder>/.ninocut/`;
     every metadata/snapshot directory and file component is checked with
     `symlink_metadata` (including Windows reparse points) and existing
     symlinks, junctions, or non-regular metadata files are rejected with typed
     `invalid_state` before reading or writing outside the folder.
     - `state.json`: schema, last/current session id, label, open project
       (relative path), folder project file (relative path), timestamps, save
       sequence, and project content hash.
     - `snapshots/project.json`: the last saved project document (scene,
       timeline, HTML states, assets map, frame rate), written atomically and
       used to verify integrity/recover on resume.
     - `active.json`: live lock and session resource policy.
     - `watcher.json`: loopback IPC endpoint/token/pid for the live watcher.
   - The global sessions directory (`NINOCUT_SESSIONS_DIR` or the install root's
     `sessions/`) is only a tiny discovery index mapping active session id to
     folder path for `session list`/`session show` lookup. Project documents
     and snapshots never live there. Stopping a session removes the index entry
     and live lock; folder state and project files are kept for resume.
   - A new session in a folder with saved `state.json` resumes the saved open
     project path. Before resuming, the project document is validated; the
     watcher snapshot is used for recovery when the project file is missing or
     invalid, and a completed atomic project write newer than the last state
     save is accepted and re-hashed. Corrupt state with no valid recovery fails
     typed without creating a session.

3. **Per-session watcher process**
   - `session start` spawns the same `ninocut` executable in hidden mode
     `__session-watch --folder DIR --session-id ID` using the existing detached
     process launcher (no administrator privileges, no new runtime, no network).
     The watcher token is passed only through the `NINOCUT_WATCHER_TOKEN`
     environment variable; `--token` arguments are rejected without echoing
     values. The watcher binds loopback `127.0.0.1:0` only, verifies lock
     ownership before publishing/removing its endpoint (and while running), and
     writes `.ninocut/watcher.json` with pid, port, and token.
   - The watcher owns dirty session state. Every ~3 seconds while dirty, on
     explicit flush, and on shutdown it validates the project document, writes
     the snapshot and `state.json` using temp-file + `sync_all` + atomic
     rename, increments `seq`, and records `last_saved_unix` and hash.
   - CLI mutations save the project atomically and notify the watcher over
     newline-delimited authenticated JSON (`sync`), which marks it dirty.
     Project pointer/label changes use `sync` + `flush` so they are durable
     before the command returns. If the watcher is dead, the CLI detects it and
     performs the same atomic durable save directly (recovery path), marking the
     session status `watcher_dead` for `session show/list`. A failed endpoint
     ping alone is never treated as dead: a recorded live watcher PID keeps the
     session `active` and blocks takeover until the watcher can be verified and
     stopped.
   - The watcher request reader is bounded: loopback connections accept at most
     32 requests per tick, reject requests larger than 1 MiB or that do not
     finish within a 1 s total deadline, and verify the token (constant-time,
     minimal token probe) before full request parsing/dispatch.
   - `session stop` requires the session id, sends `shutdown`, waits until the
     watcher reports a successful final save, removes its endpoint, and exits.
     If the watcher is already dead, the CLI performs the recovery save from the
     last completed project document before removing the lock/index. Recorded
     watcher PIDs are verified as this session's watcher command before any
     forced termination; a PID that cannot be verified or stopped leaves the
     session, lock, and index intact for retry. A failed final save leaves the
     session and record intact. Windows forced process termination cannot run
     cleanup code, so durability always relies on atomic writes already on disk
     and liveness detection on the next command/start.

4. **Strict active session IDs and removal of legacy fallback**
   - The v1 `session.json` implicit single-project store and all
     `legacy_*` helpers are removed. No command falls back to an implicit
     project or current session.
   - Session-scoped commands require an active session ID: `project *`,
     `render *`, `capture`, `inspect`, `checkpoint *`, `codec *`, `ai tts`,
     `ai stt`, and `ai models resolve` require global `--session-id ID` (or
     `--id ID` where applicable). Missing, stopped, or unknown IDs return
     typed JSON errors whose message states that the active session cannot be
     identified and an active session ID must be provided.
   - `session start` and `session list` work without an ID. `session show`,
     `session update`, and `session stop` require `--id ID` or global
     `--session-id ID`; there is no `session current` command.
   - Global commands that do not touch a project, project media/output, or a
     session stay usable without a session: `version`, `status`,
     `capabilities`, `install`, `uninstall`, `update`, `start`, `stop`,
     `logs`, `resources`, global plugin registry commands, global AI
     configuration/model-store commands (`ai providers`, `ai models list`,
     `presets`, `install`, `install-preset`), and `--get-skills --dir PATH`
     (extracts the embedded skills without touching a session or project).
   - Session outputs remain contained in the session folder through lexical
     normalization plus deepest-existing-ancestor canonicalization.

5. **Session metadata**
   - `session start` accepts optional `--label LABEL`; `session update --id ID
     --label LABEL` updates it. `session list` and `session show` report id,
     label, folder, project, status, watcher pid, last saved time/seq/hash,
     creation/update times, and resource policy (both established snake_case
     keys and additive camelCase aliases).

## Consequences

- Agents must remember the session id returned by `session start` and pass it
  on every session-scoped command. This is intentional; no implicit lookup is
  provided.
- A live session keeps a small Rust watcher process per folder. Killing the
  watcher does not lose completed atomic project writes; the next command/start
  detects the dead endpoint, recovers from `.ninocut/state.json`/`snapshot`,
  and resumes.
- Existing scripts that relied on `NINOCUT_SESSION_FILE`, auto-created folders,
  or multiple live sessions per folder must start/resume a session by id. The
  old v1 legacy helpers and tests are removed; old global v2 session records are
  not migrated because they lack folder-owned state and ownership locks.
- Session CLI envelopes stay under `ninocut.cli/v1` with additive data fields;
  the durable session state and live watcher schemas are versioned separately
  (`ninocut.session.state/v1`, `ninocut.session/v3`,
  `ninocut.session.watcher/v1`).
