# NinoCut v0.1.1 release evidence

This file records the release gate evidence for v0.1.1.

## Source and artifacts

- Tag: v0.1.1
- Tag commit: 21bad34cdcd6334cb7749bbf4dd7c8b3309cb30d
- Release workflow run: 49527369753 (20m34s, success)
- Assets: ninocut.exe, ninocut.exe.sha256, install-matrix-report.json
- Asset SHA-256: ad3e8bdd983a304bff4e6d330651964685c1fdc547e83c69060c2c0dabde36a4
- version --json: version 0.1.1, source_commit 21bad34cdcd6334cb7749bbf4dd7c8b3309cb30d,
  build_id 49527369753-1
- The published checksum matches the downloaded asset and the matrix report's
  executable_sha256.

## Tests and clean-runner matrix

- Local cargo test --workspace: 808 tests, 0 failures at commit 21bad34.
- GitHub Actions windows-latest CI run 49527365924 on tag commit 21bad34:
  success.
- GitHub Actions windows-latest CI run 49512934088 (commit 0b722f9):
  full test matrix, install matrix 12/12, short soak 12,737 frames, 0 errors.
- Release workflow matrix: 12/12, source_commit 21bad34, binary_version 0.1.1,
  executable_sha256 ad3e8bdd..., attached to the release as
  install-matrix-report.json.
- The matrix report now derives source_commit from the tested binary and the
  release workflow rejects a mismatching binary or report.

## Two-hour soak

- Report: docs/soak-report.json
- Completed: true, elapsed 7,200 s
- Frames: 180,695
- Errors: 0
- Determinism mismatches: 0
- Cache peak: 31.86 MiB of a 32 MiB budget
- Peak RSS: 47.06 MiB
- Harness commit: 0d3e99e

The diff from 0d3e99e to the tag changes no engine or renderer source; it
contains the JS test version fix, CLI GitHub-install hardening, docs, and
scripts.

## GitHub install

- Fresh `install --github theMikudev/NinoCut --tag v0.1.1`: downloaded the
  release, verified SHA-256 ad3e8bdd..., installed version 0.1.1 with
  source_commit 21bad34, and uninstalled with residue_clean=true and
  root_removed=true.
- Upgrade `v0.1.0 -> v0.1.1` through the same command: current.json moved from
  0.1.0 to 0.1.1 with previous=0.1.0; the installed engine reports 0.1.1 and
  source_commit 21bad34; uninstall removed the root with residue_clean=true.
- No GitHub token was used.
- The published v0.1.1 installer writes `app/0.1.1/FFMPEG-SOURCE.txt` with the
  source URL, source offer, license, and zip hash; `bin/ffplay.exe` is absent
  while `bin/ffmpeg.exe` is present; uninstall is residue-free.

## Audits

- A context-free re-audit of the published v0.1.1 artifacts returned
  **PASS WITH FINDINGS**: H1 (network-path documentation), H2 (tag/artifact
  provenance), and M2 (FFmpeg source offer) are fixed; the only open previous
  finding is M1, code signing. This is a model-run internal audit, not a
  third-party external audit.

## External gates

- Independent third-party security audit: external.
- Code-signing certificate: waived by user decision (2026-12-15); the v0.1.1
  executable is intentionally unsigned, and SHA-256 plus matrix provenance are
  the published trust path.
- Clean Windows VM: covered by GitHub-hosted windows-latest runners.
