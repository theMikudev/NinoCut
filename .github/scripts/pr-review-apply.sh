#!/usr/bin/env bash
set -euo pipefail

workspace="${GITHUB_WORKSPACE:-$PWD}"
cd "$workspace"
review_dir="$workspace/review"

if [ -z "${PR_NUMBER:-}" ]; then
  echo "PR_NUMBER is not set" >&2
  exit 1
fi
if [ ! -s review/opencode.jsonl ]; then
  echo "OpenCode produced no output" >&2
  if [ -f review/opencode.stderr ]; then tail -c 8000 review/opencode.stderr >&2; fi
  exit 1
fi

if ! jq -s -e . review/opencode.jsonl >/dev/null 2>&1; then
  echo "OpenCode output is not valid JSONL" >&2
  tail -c 4000 review/opencode.jsonl >&2
  exit 1
fi

jq -s -r '[.[] | select(.type == "text") | .part.text] | last // ""' review/opencode.jsonl > review/answer.txt
sed -i -e '/^[[:space:]]*```/d' review/answer.txt

if ! jq -e . review/answer.txt > review/answer.json 2>/dev/null; then
  echo "AI reviewer response did not contain valid JSON" >&2
  cat review/answer.txt >&2
  exit 1
fi

decision="$(jq -r '.decision // empty' review/answer.json)"
comment="$(jq -r '.comment // ""' review/answer.json)"
summary="$(jq -r '.summary // ""' review/answer.json)"

state="$(gh pr view "$PR_NUMBER" --repo "$REPO" --json state --jq .state)"
if [ "$state" != "OPEN" ]; then
  echo "PR #${PR_NUMBER} is ${state}; skipping review actions."
  exit 0
fi

echo "AI review decision for PR #${PR_NUMBER}: ${decision}"
{
  echo "## Pull request review"
  echo
  echo "- PR: #${PR_NUMBER}"
  echo "- Decision: \`${decision}\`"
  if [ -n "$summary" ]; then
    echo "- Summary: ${summary}"
  fi
} >> "${GITHUB_STEP_SUMMARY:-/dev/null}"

case "$decision" in
  close_harmful)
    gh pr close "$PR_NUMBER" --repo "$REPO"
    ;;
  request_changes)
    if [ -z "${comment//[[:space:]]/}" ]; then
      echo "request_changes requires a non-empty comment" >&2
      exit 1
    fi
    jq -r '.comment' review/answer.json > review/comment.md
    gh pr comment "$PR_NUMBER" --repo "$REPO" --body-file review/comment.md
    ;;
  looks_good)
    if [ -z "${comment//[[:space:]]/}" ]; then
      echo "looks_good requires a non-empty comment" >&2
      exit 1
    fi
    jq -r '.comment' review/answer.json > review/comment.md
    gh pr comment "$PR_NUMBER" --repo "$REPO" --body-file review/comment.md
    gh pr edit "$PR_NUMBER" --repo "$REPO" --add-assignee TheMikudev
    ;;
  *)
    echo "Unknown AI review decision: ${decision}" >&2
    exit 1
    ;;
esac