#!/usr/bin/env bash
set -euo pipefail

# Fixture tests for index-plugin-marketplace.sh: official/suite detection,
# case-insensitive topic/allowlist matching, deduplication, sorting, and JSON
# shape. Pure bash/jq with a fake curl executable; no network access.

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "$script_dir/../.." && pwd)"
indexer="$repo_root/.github/scripts/index-plugin-marketplace.sh"

for tool in bash jq mktemp; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool '$tool' was not found in PATH" >&2
    exit 1
  fi
done

work_dir="$(mktemp -d "${TMPDIR:-/tmp}/ninocut-indexer-fixture.XXXXXX")"
cleanup() {
  rm -rf -- "$work_dir"
}
trap cleanup EXIT

mkdir -p "$work_dir/bin"
cat > "$work_dir/bin/curl" <<'FAKE_CURL'
#!/usr/bin/env bash
set -euo pipefail
out=""
headers=""
url=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --output)
      out="$2"
      shift 2
      ;;
    --dump-header)
      headers="$2"
      shift 2
      ;;
    --write-out)
      shift 2
      ;;
    --header|--connect-timeout|--max-time)
      shift 2
      ;;
    --silent|--show-error)
      shift
      ;;
    http://*|https://*)
      url="$1"
      shift
      ;;
    *)
      shift
      ;;
  esac
done
if [ -z "$out" ] || [ -z "$url" ]; then
  echo "fake curl: missing --output or URL" >&2
  exit 1
fi
: > "$headers"
if [[ "$url" == *page=2* ]]; then
  printf '{"items":[]}' > "$out"
else
  cat "$FIXTURE_PAGE1" > "$out"
fi
printf '200'
FAKE_CURL
chmod +x "$work_dir/bin/curl"

cat > "$work_dir/page1.json" <<'JSON'
{
  "items": [
    {
      "name": "NinoCut-MainFX",
      "html_url": "https://github.com/theMikudev/NinoCut-MainFX",
      "topics": ["ninocut-marketplace", "ninocut-suite"]
    },
    {
      "name": "NinoCut-MainFX",
      "html_url": "https://github.com/theMikudev/NinoCut-MainFX",
      "topics": ["ninocut-marketplace", "ninocut-suite"]
    },
    {
      "name": "Acme/Suite",
      "html_url": "https://github.com/Acme/Suite",
      "topics": ["NinoCut-marketplace", "NinoCut-Suite"]
    },
    {
      "name": "acme/normal",
      "html_url": "https://github.com/acme/normal",
      "topics": ["NinoCut-marketplace"]
    },
    {
      "name": "theMikudev/NinoCut-MainFX-extra",
      "html_url": "https://github.com/theMikudev/NinoCut-MainFX-extra",
      "topics": ["NinoCut-marketplace", "NinoCut-suite"]
    },
    {
      "name": "Case/Repo",
      "html_url": "https://github.com/Case/Repo"
    }
  ]
}
JSON

run_indexer() {
  local fixture="$1" output="$2"
  PATH="$work_dir/bin:$PATH" \
    FIXTURE_PAGE1="$fixture" \
    OUTPUT_PATH="$output" \
    MARKETPLACE_SLEEP_SECONDS=0 \
    NINOCUT_GITHUB_API_BASE="https://fixture.invalid" \
    bash "$indexer" >/dev/null
}

output1="$work_dir/marketplace1.json"
run_indexer "$work_dir/page1.json" "$output1"
jq -e '
  type == "object"
  and .schema == "ninocut.marketplace-index/v1"
  and (.plugins | type == "array")
  and (.plugins | length) == 5
  and (.plugins == (.plugins | sort_by([.name, .repository])))
  and ((.plugins | map(.repository) | length) == (.plugins | map(.repository) | unique | length))
  and all(.plugins[];
    type == "object"
    and (((keys - ["name", "repository", "official", "suite"]) | length) == 0)
    and (.name | type == "string" and length > 0)
    and (.repository | type == "string" and length > 0)
    and ((has("official") | not) or (.official | type == "boolean"))
    and ((has("suite") | not) or (.suite | type == "boolean"))
  )
  and (.plugins | map(select(
    .name == "NinoCut-MainFX"
    and .repository == "https://github.com/theMikudev/NinoCut-MainFX"
    and .official == true
    and .suite == true
  )) | length) == 1
  and (.plugins | map(select(.name == "Acme/Suite"))[0]
    | .suite == true and (has("official") | not)
      and ((keys | sort) == ["name", "repository", "suite"]))
  and (.plugins | map(select(.name == "acme/normal"))[0]
    | (has("official") | not) and (has("suite") | not)
      and ((keys | sort) == ["name", "repository"]))
  and (.plugins | map(select(.name == "theMikudev/NinoCut-MainFX-extra"))[0]
    | .suite == true and (has("official") | not))
  and (.plugins | map(select(.name == "Case/Repo"))[0]
    | (has("official") | not) and (has("suite") | not))
' "$output1" >/dev/null

cat > "$work_dir/page2.json" <<'JSON'
{
  "items": [
    {
      "name": "NinoCut-MainFX",
      "html_url": "https://github.com/THEMIKUDEV/ninocut-mainfx",
      "topics": ["NinoCut-Marketplace", "NinoCut-Suite"]
    }
  ]
}
JSON
output2="$work_dir/marketplace2.json"
run_indexer "$work_dir/page2.json" "$output2"
jq -e '
  (.plugins | length) == 1
  and .plugins[0].name == "NinoCut-MainFX"
  and .plugins[0].official == true
  and .plugins[0].suite == true
' "$output2" >/dev/null

echo "Plugin marketplace indexer fixture tests passed"
