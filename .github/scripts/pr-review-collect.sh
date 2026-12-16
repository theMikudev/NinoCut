#!/usr/bin/env bash
set -euo pipefail

workspace="${GITHUB_WORKSPACE:-$PWD}"
cd "$workspace"
mkdir -p review

if [ ! -f base/AGENTS.md ] || [ ! -f base/.github/pr-review-prompt.md ]; then
  echo "trusted base checkout is missing required review files" >&2
  exit 1
fi
cp base/AGENTS.md review/AGENTS.md
cp base/.github/pr-review-prompt.md review/prompt.md

pr_number=""
if [ -n "${GITHUB_EVENT_PATH:-}" ] && [ -f "${GITHUB_EVENT_PATH}" ]; then
  pr_number="$(jq -r '.workflow_run.pull_requests[0].number // empty' "$GITHUB_EVENT_PATH" 2>/dev/null || true)"
fi
if [ -z "$pr_number" ] && [ -n "${HEAD_SHA:-}" ]; then
  pr_number="$(gh api "repos/${REPO}/commits/${HEAD_SHA}/pulls" --jq '.[0].number // empty' 2>/dev/null || true)"
fi
if [ -z "$pr_number" ]; then
  echo "Could not resolve a pull request for this workflow run; skipping review."
  echo "skip=true" >> "${GITHUB_OUTPUT:-/dev/null}"
  exit 0
fi
echo "PR_NUMBER=${pr_number}" >> "$GITHUB_ENV"

pr_json="$(gh api "repos/${REPO}/pulls/${pr_number}")"
state="$(printf '%s' "$pr_json" | jq -r '.state')"
if [ "$state" != "open" ]; then
  echo "PR #${pr_number} is ${state}; skipping review."
  echo "skip=true" >> "${GITHUB_OUTPUT:-/dev/null}"
  exit 0
fi

printf '%s' "$pr_json" | jq '{
  number,
  title,
  body,
  state,
  author: .user.login,
  base_ref: .base.ref,
  head_ref: .head.ref,
  head_repo: .head.repo.full_name,
  cross_repository: .head.repo.full_name,
  additions,
  deletions,
  changed_files,
  labels: [.labels[].name],
  html_url
}' > review/pr.json

gh api -H "Accept: application/vnd.github.v3.diff" "repos/${REPO}/pulls/${pr_number}" > review/pr.diff.raw
diff_bytes="$(wc -c < review/pr.diff.raw)"
if [ "$diff_bytes" -gt 500000 ]; then
  head -c 500000 review/pr.diff.raw > review/pr.diff
  printf '\n\n[diff truncated at 500000 bytes; inspect files under pr/ directly]\n' >> review/pr.diff
else
  mv review/pr.diff.raw review/pr.diff
fi
rm -f review/pr.diff.raw

gh api --paginate --slurp "repos/${REPO}/pulls/${pr_number}/files?per_page=100" \
  | jq '[.[] | .[]?] | map({filename, status, additions, deletions, changes, sha})' \
  > review/changed-files.json

gh api --paginate --slurp "repos/${REPO}/actions/runs/${RUN_ID}/jobs?per_page=100" \
  | jq '{jobs: [.[] | .jobs[]?]}' > review/ci-jobs.json

{
  echo "# CI run ${RUN_ID}"
  echo
  echo "Workflow: ${WORKFLOW_NAME:-CI}"
  echo
  echo "Conclusion: ${WORKFLOW_CONCLUSION:-unknown}"
  echo
  echo "## Jobs"
  jq -r '.jobs[] | "- **\(.name)**: \(.conclusion // .status)"' review/ci-jobs.json
  echo
  echo "## Failed steps"
  jq -r '.jobs[] | select(.conclusion == "failure") | . as $job | ($job.steps // [])[] | select(.conclusion == "failure") | "- **\($job.name)**: \(.name)"' review/ci-jobs.json
} > review/ci-summary.md

: > review/ci-failures.log
failed_jobs="$(jq -r '.jobs[] | select(.conclusion == "failure") | .id' review/ci-jobs.json)"
for job_id in $failed_jobs; do
  printf '\n===== CI job %s logs =====\n' "$job_id" >> review/ci-failures.log
  if ! gh api --allow-escape-sequences "repos/${REPO}/actions/jobs/${job_id}/logs" 2>/dev/null \
    | sed -e 's/\x1b\[[0-9;]*[A-Za-z]//g' \
    | tail -c 60000 >> review/ci-failures.log; then
    echo "(logs unavailable)" >> review/ci-failures.log
  fi
done

echo "Collected review context for PR #${pr_number} (CI: ${WORKFLOW_CONCLUSION:-unknown})."