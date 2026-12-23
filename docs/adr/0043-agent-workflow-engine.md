# 0043 - Agent Workflow Engine (M37 P0)

## Status

Accepted (M37 P0 v1 implementation).

## Context

Agents need to run multi-step NinoCut projects reliably without inventing a
parallel DSL or shell wrappers: validate, inspect, patch, render dry-runs,
captures, and audio processing should be sequenced, checkpointed, retried in a
bounded way, and resumed after failures or interruption. The engine must stay
headless, deterministic, offline-first, and least-privilege. Workflow files
and checkpoints are untrusted local JSON and must never execute arbitrary
programs, use shell interpolation, or escape the active session/project.

## Decision

### Definition and validation

- A workflow is a strict `ninocut.workflow/v1` JSON document
  (`schemas/workflow.schema.json`): `schema`, `id`, `name`, optional
  `description`, and ordered `steps`. Step fields are `id`, `command`,
  optional `depends_on`, optional `retry: {max_attempts}`, and optional
  `capture_output`. Unknown fields are rejected.
- Limits: workflow file <= 256 KiB; 1..=64 steps; step/workflow ids match
  `[A-Za-z0-9][A-Za-z0-9._-]*` (workflow id <= 48, step id <= 64 chars);
  name <= 128; description <= 512; 1..=32 argv tokens; each argv token <= 1024
  bytes; argv total <= 4096 bytes; max_attempts 1..=5; `depends_on` unique,
  existing step ids, no self-dependency, acyclic (Kahn validation).
- Definition errors are typed `invalid_argument` with deterministic messages
  that include the workflow field or step index/id.
- Deterministic execution order is Kahn topological order choosing the lowest
  definition index among ready steps at each point. This is the stable
  definition order among all currently runnable steps.

### Allowlisted operations and execution

- Steps never invoke a shell or a PATH-resolved binary. The engine spawns the
  current `ninocut` executable directly with an explicit argv array
  (`stdin = null`, piped bounded stdout/stderr), working directory set to the
  active session folder, and injected shared context: `--session-id <id>`
  and `--json` for every step, plus the resolved workflow project for
  project-scoped commands (`--project <file>`; for `render start` the
  positional project argument).
- v1 allowlist by canonical CLI path:
  - project: `project.validate`, `project.context`, `project.info`,
    `project.doctor`, `project.patch.apply`
  - nodes: `node.list`, `node.show`, `node.bounds`, `node.tree`,
    `node.query`, `node.create`, `node.update`, `node.delete`,
    `node.duplicate`, `node.reparent`, `node.reorder`
  - render/inspection: `render.start`, `capture`, `inspect`
  - audio: `audio.synth`, `audio.analyze`, `audio.compose`,
    `audio.master`
- Step argv is validated with the real clap parser against the allowlist;
  raw steps may not contain reserved global/context flags (`--json`,
  `--session-id`, `--project`, `--get-skills`, `--dir`, help/version
  flags), `--`, or unsupported commands. `validate` fails before any step
  executes on invalid or unknown commands.
- Steps reuse existing CLI semantics and JSON envelopes instead of
  duplicating NinoCut operations in a workflow DSL. Destructive/global
  commands (`install`, `uninstall`, `update`, `session`, plugin/font
  management, daemon commands, hidden `__updater`, nested `workflow`) are
  not allowlisted. Project-mutating allowlisted commands still mutate the
  project only through their normal explicit CLI semantics.

### Checkpoints, status, and resume

- `workflow validate <FILE>` is read-only and session-independent.
- `workflow run <FILE> [--run-id ID] [--project FILE]` and
  `workflow resume <RUN_ID> [--project FILE]` require an active session and
  a resolved project. The workflow file must be inside the session folder.
  `workflow status [RUN_ID] [--project FILE]` is read-only and lists runs
  (sorted run id) when `RUN_ID` is omitted.
- Run ids match session-id grammar (1..=64 chars `[A-Za-z0-9._-]`, no
  `..`, dot, or dot-dot). If omitted, the id is deterministic:
  `<workflow.id>-<first 12 hex of raw workflow SHA-256>`. Existing run ids
  fail typed `invalid_state`; resume is the explicit path to continue.
- State lives at `<project dir>/.ninocut/workflows/<run_id>.json`
  (`ninocut.workflow.checkpoint/v1`, `schemas/workflow-checkpoint.schema.json`).
  `.ninocut` and `workflows` must be real directories inside the project
  folder; symlinked/escaping paths and non-regular files are rejected.
  Checkpoint size is capped at 2 MiB. Writes use create-new temp files,
  fsync, rename, and exact readback verification before reporting success;
  a crash leaves the previous complete checkpoint. No wall-clock timestamps
  or random values are written.
- A checkpoint records workflow hash (SHA-256 of raw workflow bytes),
  workflow schema/id/name/path (relative to session folder), project (relative
  to session folder), status (`running|failed|succeeded`), `resume_count`,
  limits, and per-step
  id/command/depends_on/status/attempts/max_attempts/exit_code/error/
  attempt_errors/output summary.
- `capture_output: true` captures the final attempt's parsed `ninocut.cli/v1`
  envelope when its compact JSON is <= 4096 bytes; otherwise the output summary
  records stdout/stderr byte counts and truncation with `envelope: null`.
  stdout capture is bounded to 1 MiB drained, stderr to 64 KiB drained; error
  messages are truncated to 1024 bytes. Attempt errors are bounded by
  `max_attempts <= 5`.
- Execution: before each attempt the checkpoint is atomically updated to step
  `running` with incremented `attempts`; after each attempt the error/output
  summary is persisted. Failed attempts are retried immediately up to
  `max_attempts` (no sleeps, backoff, wall-clock scheduling, or randomness).
  Nonzero child exit, spawn failure, or failure to emit the failure envelope
  is a step failure; successful exit is success. The first unrecoverable step
  failure sets that step and the workflow to `failed` and stops later steps
  (they remain `pending`). All succeeded steps remain recorded.
- Resume requires `failed` or `running` (interrupted) status, rejects
  `succeeded` runs, reloads the workflow from the checkpoint's relative path,
  verifies raw SHA-256 against `workflow_hash` and that the checkpoint steps
  match the validated definition (id/command/depends_on/retry/capture), then
  increments `resume_count`, resets all non-succeeded steps (pending, failed,
  or interrupted running) to `pending` with attempts/errors/output/exit
  cleared, and continues in deterministic order. Succeeded steps are never
  re-executed. A changed or missing workflow definition is rejected typed
  without mutating the checkpoint.

## Limits

- v1 is a bounded allowlist of NinoCut CLI operations only: no arbitrary
  external programs, shell execution, network/install/update/uninstall steps,
  or new expression/conditional/loop/repair DSL. Retries are fixed immediate
  attempts; there is no wall-clock timeout, scheduling, or backoff.
- Workflow inputs/parameter substitution and inter-step data piping are not
  implemented; steps pass explicit file/path arguments (relative arguments
  resolve against the active session folder) and captured envelopes are
  recorded for inspection, not fed into later steps.
- Stop-on-failure only; independent branches after a failure are not skipped
  as succeeded and remain pending for resume.
- One local run per `run_id` is intended, but there is no OS file lock: two
  concurrent processes can race between the existence check and initial
  checkpoint write, or overwrite each other's checkpoint updates. Do not run
  the same run concurrently.
- Checkpoints are local to the project folder; no cross-machine sync, no
  checkpoint migration, and no workflow file watching. `status` list scanning
  is capped at 128 checkpoint files / 16 MiB aggregate and skips invalid
  entries with a count.
- Child commands have no engine-imposed wall-clock timeout; a hung allowlisted
  command blocks the run until externally interrupted.
