#!/usr/bin/env bash
set -euo pipefail

# Rebuild the NinoCut plugin marketplace index from GitHub repositories tagged
# with the NinoCut-marketplace topic. Requires bash, curl, jq, and git.
# Entries add official=true only for the canonical allowlisted suite repository
# and suite=true when the repository topics include NinoCut-suite.

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
if ! repo_root="$(git -C "$script_dir" rev-parse --show-toplevel 2>/dev/null)"; then
  repo_root="$(cd -- "$script_dir/../.." && pwd)"
fi

output_path="${OUTPUT_PATH:-$repo_root/marketplace.json}"
api_base="${NINOCUT_GITHUB_API_BASE:-${GITHUB_API_URL:-https://api.github.com}}"
api_base="${api_base%/}"
token="${GITHUB_TOKEN:-}"
sleep_seconds="${MARKETPLACE_SLEEP_SECONDS:-6}"

per_page=100
max_pages=10
max_attempts=3
max_retry_after=120
# Allowlist constant of canonical repositories allowed to be marked official.
readonly OFFICIAL_REPOSITORIES='["https://github.com/themikudev/ninocut-mainfx"]'

for tool in curl jq git sleep; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool '$tool' was not found in PATH" >&2
    exit 1
  fi
done

if [ -z "$api_base" ]; then
  echo "error: GitHub API base URL is empty" >&2
  exit 1
fi

if [[ ! "$sleep_seconds" =~ ^(0|[1-9][0-9]*)([.][0-9]+)?$ ]]; then
  echo "error: MARKETPLACE_SLEEP_SECONDS must be a non-negative number, got '${sleep_seconds}'" >&2
  exit 1
fi

output_dir="$(dirname -- "$output_path")"
if [ ! -d "$output_dir" ]; then
  echo "error: output directory does not exist: $output_dir" >&2
  exit 1
fi

work_dir="$(mktemp -d "${TMPDIR:-/tmp}/ninocut-marketplace.XXXXXX")"
tmp_output=""
cleanup() {
  rm -rf -- "$work_dir"
  if [ -n "$tmp_output" ]; then
    rm -f -- "$tmp_output"
  fi
}
trap cleanup EXIT

header_value() {
  local file="$1" wanted="$2" line key value="" found=0
  while IFS= read -r line || [ -n "$line" ]; do
    line="${line%$'\r'}"
    if [[ "$line" == *:* ]]; then
      key="${line%%:*}"
      key="${key,,}"
      if [ "$key" = "$wanted" ]; then
        value="${line#*:}"
        value="${value#"${value%%[![:space:]]*}"}"
        value="${value%"${value##*[![:space:]]}"}"
        found=1
      fi
    fi
  done < "$file"
  if [ "$found" -eq 1 ]; then
    printf '%s' "$value"
  fi
}

retry_after_seconds() {
  local value="$1" epoch now
  if [[ "$value" =~ ^(0|[1-9][0-9]*)$ ]]; then
    printf '%s' "$value"
    return 0
  fi
  if command -v date >/dev/null 2>&1; then
    epoch="$(date -u -d "$value" +%s 2>/dev/null || true)"
    if [ -n "$epoch" ]; then
      now="$(date -u +%s)"
      if [ "$epoch" -gt "$now" ]; then
        printf '%s' "$((epoch - now))"
      else
        printf '0'
      fi
      return 0
    fi
  fi
  return 1
}

items_file="$work_dir/items.jsonl"
body_file="$work_dir/body.json"
headers_file="$work_dir/headers.txt"
curl_error_file="$work_dir/curl-error.txt"
: > "$items_file"

curl_args=(
  --silent
  --show-error
  --connect-timeout 15
  --max-time 60
  --header "Accept: application/vnd.github+json"
  --header "X-GitHub-Api-Version: 2022-11-28"
  --header "User-Agent: NinoCut-Plugin-Marketplace-Indexer"
)
if [ -n "$token" ]; then
  curl_args+=(--header "Authorization: Bearer ${token}")
fi

page=1
requests=0
pages=0

while [ "$page" -le "$max_pages" ]; do
  # Keep at least sleep_seconds between consecutive search requests.
  if [ "$page" -gt 1 ]; then
    sleep "$sleep_seconds"
  fi

  url="${api_base}/search/repositories?q=topic%3ANinoCut-marketplace&per_page=${per_page}&page=${page}"
  fetched=0

  for ((attempt = 1; attempt <= max_attempts; attempt++)); do
    requests=$((requests + 1))
    : > "$body_file"
    : > "$headers_file"
    : > "$curl_error_file"

    curl_status=0
    if http_code="$(curl "${curl_args[@]}" \
      --dump-header "$headers_file" \
      --output "$body_file" \
      --write-out '%{http_code}' \
      "$url" 2>"$curl_error_file")"; then
      curl_status=0
    else
      curl_status=$?
    fi

    if [ "$curl_status" -eq 0 ] && [ "$http_code" = "200" ]; then
      fetched=1
      break
    fi

    if [ "$curl_status" -ne 0 ]; then
      curl_message="$(tr '\r\n' '  ' < "$curl_error_file" 2>/dev/null || true)"
      failure="curl exit ${curl_status}"
      if [ -n "$curl_message" ]; then
        failure="${failure}: ${curl_message}"
      fi
    elif [[ "$http_code" =~ ^[0-9]{3}$ ]]; then
      failure="HTTP ${http_code}"
    else
      failure="unexpected HTTP status '${http_code}'"
    fi

    api_message="$(jq -r 'if type == "object" and (.message | type) == "string" then .message else empty end' "$body_file" 2>/dev/null || true)"
    if [ -n "$api_message" ]; then
      failure="${failure}: ${api_message}"
    fi

    retryable=0
    is_rate_limit=0
    retry_after_value="$(header_value "$headers_file" "retry-after")"
    if [ "$curl_status" -ne 0 ]; then
      retryable=1
    elif [ "$http_code" = "429" ]; then
      retryable=1
      is_rate_limit=1
    elif [ "$http_code" = "403" ]; then
      remaining="$(header_value "$headers_file" "x-ratelimit-remaining")"
      if [ -n "$retry_after_value" ] || [ "$remaining" = "0" ] || [[ "${api_message,,}" == *"rate limit"* ]]; then
        retryable=1
        is_rate_limit=1
      fi
    else
      case "$http_code" in
        500|502|503|504) retryable=1 ;;
      esac
    fi

    if [ "$is_rate_limit" -eq 1 ] && [ -z "$retry_after_value" ]; then
      remaining="$(header_value "$headers_file" "x-ratelimit-remaining")"
      reset_epoch="$(header_value "$headers_file" "x-ratelimit-reset")"
      if [ "$remaining" = "0" ] && [[ "$reset_epoch" =~ ^[0-9]+$ ]]; then
        now_epoch="$(date +%s 2>/dev/null || true)"
        if [[ "$now_epoch" =~ ^[0-9]+$ ]]; then
          if [ "$reset_epoch" -gt "$now_epoch" ]; then
            retry_after_value="$((reset_epoch - now_epoch + 1))"
          else
            retry_after_value="0"
          fi
        fi
      fi
    fi

    if [ "$retryable" -eq 1 ] && [ "$attempt" -lt "$max_attempts" ]; then
      retry_delay="$sleep_seconds"
      if [ -n "$retry_after_value" ]; then
        if retry_after_secs="$(retry_after_seconds "$retry_after_value")"; then
          if [ "$retry_after_secs" -gt "$max_retry_after" ]; then
            echo "error: GitHub API Retry-After (${retry_after_secs}s) exceeds maximum wait of ${max_retry_after}s on page ${page}" >&2
            exit 1
          fi
          retry_delay="$(jq -rn --argjson base "$sleep_seconds" --argjson retry "$retry_after_secs" 'if $retry > $base then $retry else $base end')"
        else
          echo "warning: ignoring unparseable Retry-After header '${retry_after_value}'" >&2
        fi
      fi
      echo "warning: page ${page} request failed (${failure}); retrying in ${retry_delay}s (attempt ${attempt}/${max_attempts})" >&2
      sleep "$retry_delay"
      continue
    fi

    echo "error: GitHub Search API request for page ${page} failed (${failure})" >&2
    exit 1
  done

  if [ "$fetched" -ne 1 ]; then
    echo "error: GitHub Search API request for page ${page} failed after ${max_attempts} attempts" >&2
    exit 1
  fi

  if ! jq -e 'type == "object" and (.items | type) == "array"' "$body_file" >/dev/null 2>&1; then
    echo "error: GitHub Search API response for page ${page} is not valid search result JSON" >&2
    exit 1
  fi

  items_on_page="$(jq -r '.items | length' "$body_file")"
  jq -c --argjson official_repositories "$OFFICIAL_REPOSITORIES" '
    def normalize_repository:
      ascii_downcase
      | sub("^https?://(www\\.)?github\\.com/"; "https://github.com/")
      | sub("/+$"; "")
      | sub("\\.git$"; "");
    .items[]
    | select(type == "object")
    | select((.name | type) == "string" and (.name | length) > 0)
    | select((.html_url | type) == "string" and (.html_url | length) > 0)
    | ([.topics[]? | select(type == "string") | ascii_downcase]) as $topics
    | (.html_url | normalize_repository) as $normalized
    | {name: .name, repository: .html_url}
      + (if ($official_repositories | index($normalized)) != null then {official: true} else {} end)
      + (if ($topics | index("ninocut-suite")) != null then {suite: true} else {} end)
  ' "$body_file" >> "$items_file"
  pages=$((pages + 1))

  if [ "$items_on_page" -lt "$per_page" ]; then
    break
  fi
  page=$((page + 1))
done

tmp_output="$(mktemp "${output_dir}/.marketplace.json.XXXXXX")"
jq -s --indent 2 '
  sort_by([.name, .repository])
  | unique_by(.repository)
  | sort_by([.name, .repository])
  | {schema: "ninocut.marketplace-index/v1", plugins: .}
' "$items_file" > "$tmp_output"

if ! jq -e '
  type == "object"
  and .schema == "ninocut.marketplace-index/v1"
  and (.plugins | type == "array")
  and all(.plugins[];
    type == "object"
    and ((keys - ["name", "repository", "official", "suite"]) | length == 0)
    and (.name | type == "string" and length > 0)
    and (.repository | type == "string" and length > 0)
    and ((has("official") | not) or (.official | type == "boolean"))
    and ((has("suite") | not) or (.suite | type == "boolean"))
  )
' "$tmp_output" >/dev/null 2>&1; then
  echo "error: generated marketplace index failed validation" >&2
  exit 1
fi

chmod 0644 "$tmp_output"
mv -f -- "$tmp_output" "$output_path"
tmp_output=""

plugin_count="$(jq '.plugins | length' "$output_path")"
echo "Plugin marketplace index rebuilt: requests=${requests} pages=${pages} plugins=${plugin_count}"
