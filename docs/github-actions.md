# GitHub Actions test VM

GitHub-hosted `windows-latest` runners are the clean Windows VM used for PR and
release validation. They are created fresh for each job; nothing from a previous
run survives. They are **not** nested-VM hosts, so Windows Sandbox/Hyper-V inside
the runner is not available or needed. The install/update/rollback/uninstall
matrix runs directly on the fresh runner.

## Release workflow

`.github/workflows/release.yml` runs on a `v*` tag or manual dispatch. It
tests, builds `target/release/ninocut.exe` with `NINOCUT_SOURCE_COMMIT`
and `NINOCUT_BUILD_ID`, rejects a binary whose reported commit differs from the
tag, signs it when `CODESIGN_PFX_BASE64` and `CODESIGN_PASSWORD` secrets exist,
verifies the install matrix, writes `ninocut.exe.sha256`, uploads the build
artifact, and publishes a GitHub release with the EXE, SHA-256, and
`install-matrix-report.json`.
`install --github OWNER/REPO --tag v1.0.0` consumes that release. Unsigned
builds remain possible; the release notes state whether the build was signed or
is unsigned.

## Jobs in `.github/workflows/ci.yml`

1. **Linux check and tests** (push/PR/manual)
   - `cargo check --workspace --all-targets`
   - `cargo test --workspace` on `ubuntu-latest` with FFmpeg installed for
     codec tests
2. **Windows tests + install matrix** (push/PR/manual)
   - `cargo check --workspace --all-targets`
   - `cargo test --workspace` (847 tests; GPU tests skip without an adapter)
   - release build of `ninocut`
   - `scripts/verify-install-matrix.ps1` (fresh install, idempotent reinstall,
     update, failed-update rollback, residue-free uninstall)
   - 5-minute soak on PR/push
   - uploads `docs/install-matrix-report.json`, `docs/soak-report-ci.json`, and
     the release binary as `ninocut-windows-evidence`
3. **Two-hour soak** (weekly schedule or manual `workflow_dispatch`)
   - runs `cargo run -p ninocut-conformance --example soak -- --seconds 7200`
   - uploads `ninocut-soak-evidence`

## Local vs runner

- Local runs are development feedback; the Windows runner is the OS-level clean
  machine for the release gate.
- FFmpeg is installed with Chocolatey on the runner if it is missing.
- The long soak runs only on schedule/manual dispatch; PR CI stays bounded.
- Reports are artifacts, not committed by CI. Download the artifact and compare
  `completed:true`, zero errors/mismatches, cache bytes <= budget.
- The release artifact `ninocut-windows-release` contains the EXE, its SHA-256,
  and `docs/install-matrix-report.json`. Check that the report's
  `source_commit` equals the tag commit and `executable_sha256` equals the
  downloaded asset hash before treating it as release evidence.
