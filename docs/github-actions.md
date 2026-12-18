# GitHub Actions

GitHub Actions is the authoritative CI and release environment. Hosted runners
are clean for every job and do not require a real local Windows installation.

## Continuous integration (`.github/workflows/ci.yml`)

Runs on pull requests (`opened`, `synchronize`, `reopened`), pushes to `main`,
and manual dispatch. Automatic post-release soak runs in the release workflow
after a GitHub release is published; failures on non-PR runs automatically
open or update a GitHub issue.

1. **Linux check and tests** (`ubuntu-latest`, timeout 60 min)
   - installs Mesa lavapipe software Vulkan (`mesa-vulkan-drivers`,
     `libvulkan1`, `vulkan-tools`), lists `/usr/share/vulkan/icd.d`, and
     verifies the Vulkan ICD/adapter with `vulkaninfo --summary`
   - sets `NINOCUT_REQUIRE_GPU=1` so GPU tests fail loudly when adapter/device
     creation fails instead of skipping
   - `cargo check --workspace --all-targets`
   - `cargo test --workspace` (GPU runtime tests skip locally without an
     adapter; on CI they run on lavapipe)
   - dedicated required-adapter smoke tests:
     `cargo test -p ninocut-render gpu_required_adapter_smoke -- --nocapture`
     and `cargo test -p ninocut-3d gpu_required_adapter_smoke -- --nocapture`
     (print the chosen adapter; exercises the 2D region/GPU and 3D GPU
     renderers, including real 3D visibility counters)
2. **Linux portability** (`ubuntu-22.04`, timeout 45 min)
   - release build of `ninocut` on Ubuntu 22.04 to pin the GLIBC 2.35
     baseline
   - `scripts/check-glibc-compat.sh` fails if any required `GLIBC_X.Y`
     symbol version exceeds `GLIBC_2.35` or `GLIBC_PRIVATE` is required
   - packages the release artifacts with `scripts/package-release-linux.sh`
     and checks `.deb` metadata and contents with `dpkg-deb -I`/`-c`
     (including `Depends: libc6 (>= 2.35)`)
   - smoke-tests the release binary and installed `.deb` in
     `debian:13-slim` (`version --json`, `--help`, `--get-skills --dir`
     verifying all 8 `SKILL.md` files plus README)
3. **Windows tests + install matrix** (`windows-latest`, timeout 60 min)
   - `cargo check --workspace --all-targets`
   - `cargo test --workspace` (exercises Windows WARP GPU tests where the
     runner provides an adapter; tests skip when unavailable)
   - release build of `ninocut`
   - `scripts/verify-install-matrix.ps1` (fresh install, idempotent reinstall,
     staged update, installed-engine helper self-update, failed-update rollback,
     setup `--path` install, portable single-EXE check, residue-free uninstall)
   - 5-minute soak on PR/push
   - uploads `docs/install-matrix-report.json`, `docs/soak-report-ci.json`, and
     `target/release/ninocut.exe` as `ninocut-windows-evidence`
4. **Two-hour soak (manual only)** (`windows-latest`, timeout 180 min; runs
   only on explicit `workflow_dispatch`; manual input `soak_seconds` defaults
   to 7200 with a 60-second floor). Automatic 2-hour soaks now run in the
   release workflow after publishing a release.
   - runs `cargo run -p ninocut-conformance --example soak -- --seconds 7200`
   - uploads `ninocut-soak-evidence`
5. **Auto-issue on failure** (`ubuntu-latest`, non-PR runs) - when any CI job
   fails, searches for an open issue with the same title (workflow, ref, commit)
   and comments the new run URL, or creates a new issue with event/ref/commit/run
   details and job results. Requires `issues: write` for the job via
   `github.token`; pull request runs are excluded.

## Release workflow (`.github/workflows/release.yml`)

Triggers on `v*` tag pushes and manual `workflow_dispatch`.

Manual inputs:

- `tag` — release tag (`vX.Y.Z`) or the default placeholder
  `v0.0.0-placeholder`, which is expanded to a unique
  `v0.0.0-placeholder-<run_number>` tag for test releases.
- `description` — Markdown text attached to the GitHub release. Empty input (or
  a tag push) falls back to generated release notes.

Jobs:

1. **Build Windows release** - runs tests, builds `ninocut.exe` with
   `NINOCUT_SOURCE_COMMIT`/`NINOCUT_BUILD_ID`, builds and verifies
   `ninocut-plugin-builder` against `sdk/template` (`--check --json` and a
   template build), verifies provenance, optionally signs with
   `CODESIGN_PFX_BASE64`/`CODESIGN_PASSWORD`, verifies the install matrix and
   its provenance, stages `NinoCut-Setup.exe`, `NinoCut-Portable.exe`, and
   `Build.exe` (the plugin SDK builder), writes internal SHA-256 verification
   files and `version.txt`, and uploads `windows-release`.
2. **Build Linux release** (`ubuntu-22.04`) - runs on Ubuntu 22.04 to pin
   the GLIBC 2.35 baseline, builds the release CLI and plugin SDK builder,
   verifies `target/release/ninocut` with `scripts/check-glibc-compat.sh`
   (fails if a required `GLIBC_X.Y` symbol version exceeds `GLIBC_2.35` or
   `GLIBC_PRIVATE` is required), verifies the builder against `sdk/template`
   (`--check --json` and a template build), verifies provenance, runs
   `scripts/package-release-linux.sh` (the `.deb` declares
   `Depends: libc6 (>= 2.35)`), checks `.deb` metadata and contents with
   `dpkg-deb -I`/`-c`, smoke-tests the release binary and installed `.deb`
   in `debian:13-slim` (`version --json`, `--help`, `--get-skills --dir`),
   stages the Linux builder as `build`, and uploads `linux-release`
   containing `NinoCut-<version>-linux-x86_64.tar.gz`,
   `ninocut_<version>_amd64.deb`, `build`, and internal SHA-256
   verification files.
3. **Publish GitHub release** — depends on both build jobs and only runs if both
   succeed. It downloads all artifacts, verifies checksums in a temporary
   verification directory, validates the tag (real tags must match the binary
   version; placeholder tags are allowed for test releases), ensures an existing
   tag points at the built commit, archives the checked-out `skills/` tree
   with `git archive --format=zip` as `NinoCut-<version>-skills.zip`
   (verifying `skills/README.md` and all eight `SKILL.md` entries), packages
   the plugin SDK with `scripts/package-plugin-sdk.sh` as
   `NinoCut-<version>-plugin-sdk.zip` (verifying the exact layout `Build.exe`,
   `build`, `README.md`, `TUTORIAL.md`, `template/marketplace.json`,
   `template/README.md`, and `template/effect.ncut`), and creates the release
   with exactly six assets: `NinoCut-Setup.exe`, `NinoCut-Portable.exe`,
   `NinoCut-<version>-linux-x86_64.tar.gz`, `ninocut_<version>_amd64.deb`,
   `NinoCut-<version>-skills.zip`, and `NinoCut-<version>-plugin-sdk.zip`.
   Checksum and provenance files stay internal.
4. **Post-release two-hour soak** — depends on `publish` and runs
   `cargo run -p ninocut-conformance --example soak -- --seconds 7200` on a
   clean `windows-latest` runner after the release is published, uploading
   `ninocut-post-release-soak-evidence`. Two-hour soaks are no longer run on
   every push to `main`; they run after releases (and on explicit manual CI
   dispatch).
5. **Auto-issue on release failure** — when any release/publish/soak job fails,
   opens or updates a GitHub issue with event/ref/commit/run details and job
   results (`issues: write` via `github.token`).

`ninocut install --github OWNER/REPO` consumes the Windows release
automatically; `ninocut update` fetches the latest GitHub release and stages
verified assets. Unsigned builds are allowed because code signing is waived by
user decision.

## Pull request review workflow (`.github/workflows/pr-review.yml`)

Triggered by `workflow_run` when the `CI` workflow completes for a pull request,
so it sees both successful and failed test results. The job has a 5-hour timeout
and uses read-only checkout/review tools:

1. Checks out the trusted default branch into `base/` and the pull request head
   into `pr/` (with persisted credentials disabled).
2. `.github/scripts/pr-review-collect.sh` collects PR metadata, diff, changed
   files, CI job results, and failure log excerpts. Trusted rules and the review
   prompt are copied from `base/`, never from the PR branch.
3. Installs pinned CLI `@opencode/cli@2.4.4` and configures the `tokenrouter`
   provider (`https://api.tokenrouter.com/v1`) with model
   `deepseek/deepseek-v4.1-flash-1214-free` and the repository secret
   `TOKENROUTER_API_KEY`. Shell, edit, and network permissions are denied for
   the reviewer.
4. Runs `opencode run --standalone --format json` and parses one JSON decision.
5. `.github/scripts/pr-review-apply.sh` applies the decision:
   - `close_harmful` — closes the PR with no comment.
   - `request_changes` — posts a concrete review comment.
   - `looks_good` — posts a review summary and assigns `TheMikudev`.
   Malformed or missing AI output fails the workflow without changing the PR.

Review rules live in [.github/pr-review-prompt.md](../.github/pr-review-prompt.md).

## Usage benchmark workflow (`.github/workflows/usage-benchmark.yml`)

Triggered by `workflow_run` when the `Release` workflow completes successfully,
and by manual `workflow_dispatch`. On a clean `windows-latest` runner it builds
the release CLI, resolves the latest release tag, launches 10, 50, and 100
concurrent NinoCut instances both idle and under active render load, measures
aggregate RAM, CPU, and GPU memory (where exposed), writes
`docs/usage-benchmark.json` and `docs/usage-benchmark.svg`, uploads them as an
artifact, and commits the updated graph and data to `main` when changed. The
SVG embeds the newest release version dynamically and is shown in the README
below the soak/After Effects comparison statistics.

## Plugin Marketplace Index workflow (`.github/workflows/plugin-marketplace.yml`)

Runs hourly (`cron: "0 * * * *"`) and on manual `workflow_dispatch`.
The workflow checks out `main` and completely rebuilds `marketplace.json` at the
repository root from the GitHub Search API query
`https://api.github.com/search/repositories?q=topic%3ANinoCut-marketplace&per_page=100&page=N`
(request headers include `Accept: application/vnd.github+json`,
`X-GitHub-Api-Version: 2022-11-28`, and a `User-Agent`; `GITHUB_TOKEN` is sent
as `Authorization: Bearer`).

- **Pagination:** requests `per_page=100`, stops when a page returns fewer than
  100 items, and caps at 10 pages (GitHub's 1000-result search limit).
- **Rate-limit budget:** sleeps at least 6 seconds between search requests
  (`MARKETPLACE_SLEEP_SECONDS`, default 6), respecting GitHub's 10 search
  requests/minute budget for up to 1000 repositories/minute. Transient errors
  and 403/429 rate-limit responses use bounded retries and honor
  `Retry-After` (and `x-ratelimit-reset`) with a bounded wait.
- **Official/suite flags:** the script reads each search item's `topics` array
  case-insensitively. An entry gets `suite: true` when topic
  `NinoCut-suite` is present and `official: true` only when its repository
  matches the canonical allowlist constant
  `https://github.com/theMikudev/NinoCut-MainFX` (case-insensitive
  owner/repository normalization). False flags are omitted so ordinary entries
  keep their existing JSON shape. The checked-in `marketplace.json` carries the
  live MainFX entry with `name: "NinoCut-MainFX"`, `official: true`, and
  `suite: true`.
- **Output:** only repositories with non-empty `name` and `html_url` are
  included, deduplicated by repository link, and sorted deterministically by
  `name` then `repository` under schema `ninocut.marketplace-index/v1`. The
  script writes `marketplace.json` atomically (temporary file plus rename) and
  prints a summary line with request, page, and plugin counts.
- **Fixture test:** `.github/scripts/test-index-plugin-marketplace.sh` uses a
  fake `curl` plus `jq` assertions to verify official/suite detection,
  case-insensitive topic/allowlist matching, deduplication, sorting, and JSON
  shape before the live index rebuild.
- **Validation and commit:** the workflow validates the generated JSON
  (schema, entry shape with optional boolean `official`/`suite` and no other
  keys, unique repositories, sorted order). When `marketplace.json` changed, it
  commits only that file to `main` as `github-actions[bot]` with message
  `chore: update plugin marketplace index` and pushes to `main`; unchanged
  runs finish without a commit.
- **Suite validation in CI:** workspace tests on Linux and Windows cover the
  official multi-effect suite contract (`schemas/plugin-suite.schema.json`
  embedded in `ninocut-schemas`): nested effect-only manifest validation,
  unique ids/assets, safe `.wasm` basenames, cached-index `suite: true`
  gating, `plugin.marketplace.suite_not_indexed`, suite info/versions/install/
  update flows, `--plugin` selection/rejection, and existing single-effect
  compatibility. Docs/ADR 0028 and `skills/plugin-usage` are included in the
  release skills archive.
- **Permissions:** `contents: write` with the workflow `github.token`;
  concurrency group `plugin-marketplace-index` serializes runs without
  cancelling an in-progress run, and the job timeout is 20 minutes.

## Local vs runner

- Local runs are development feedback; GitHub Actions is authoritative for
  builds, tests, and releases.
- All media codec tests use the native Rust codecs and do not require an
  external FFmpeg installation.
- Reports are artifacts, not committed by CI. Download an artifact and compare
  `completed:true`, zero errors/mismatches, and cache bytes within budget.
- The release artifacts `windows-release` and `linux-release` contain the files
  published to GitHub plus the staged plugin SDK builders (`Build.exe` and
  `build`); check `source_commit` and `executable_sha256` in
  `install-matrix-report.json` before treating them as release evidence.