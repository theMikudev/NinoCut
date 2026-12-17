#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat >&2 <<'EOF'
usage: check-glibc-compat.sh <binary> [max-version]

Verifies that an ELF binary requires no GLIBC symbol version newer than
max-version and does not require GLIBC_PRIVATE.

Arguments:
  <binary>       Path to the ELF binary to inspect.
  [max-version]  Maximum allowed GLIBC version, e.g. GLIBC_2.35 or 2.35.
                 Defaults to $MAX_GLIBC_VERSION or GLIBC_2.35.

Environment:
  MAX_GLIBC_VERSION  Default maximum allowed GLIBC version when the second
                     argument is omitted (default: GLIBC_2.35).
EOF
}

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  usage
  exit 2
fi

binary="$1"
max_raw="${2:-${MAX_GLIBC_VERSION:-GLIBC_2.35}}"

if [ ! -f "$binary" ]; then
  echo "glibc-check: binary not found: $binary" >&2
  exit 1
fi

max_clean="${max_raw#GLIBC_}"
max_clean="${max_clean#glibc_}"
if [[ ! "$max_clean" =~ ^([0-9]+)\.([0-9]+)$ ]]; then
  echo "glibc-check: invalid max GLIBC version '$max_raw' (expected GLIBC_X.Y or X.Y)" >&2
  exit 2
fi
max_major=$((10#${BASH_REMATCH[1]}))
max_minor=$((10#${BASH_REMATCH[2]}))
max_key=$((max_major * 1000 + max_minor))
max_display="GLIBC_${max_major}.${max_minor}"

elf_magic="$(od -An -tx1 -N4 "$binary" 2>/dev/null | tr -d ' \n' || true)"
if [ "$elf_magic" != "7f454c46" ]; then
  echo "glibc-check: not an ELF binary: $binary" >&2
  exit 1
fi

if command -v readelf >/dev/null 2>&1; then
  tool="readelf"
  version_output="$(readelf --version-info -W "$binary")"
elif command -v objdump >/dev/null 2>&1; then
  tool="objdump"
  version_output="$(objdump -p "$binary")"
else
  echo "glibc-check: neither readelf nor objdump is available" >&2
  exit 1
fi

mapfile -t glibc_versions < <(
  printf '%s\n' "$version_output" |
    grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' |
    LC_ALL=C sort -u || true
)

private_found=0
if printf '%s\n' "$version_output" | grep -qE '(^|[^A-Za-z0-9_])GLIBC_PRIVATE([^A-Za-z0-9_]|$)'; then
  private_found=1
fi

other_versions=()
while IFS= read -r other; do
  [ -n "$other" ] || continue
  other_versions+=("$other")
done < <(
  printf '%s\n' "$version_output" |
    grep -oE 'GLIBC_[A-Za-z0-9_]+(\.[A-Za-z0-9_]+)*' |
    grep -vE '^GLIBC_[0-9]+(\.[0-9]+)+$' |
    grep -vx 'GLIBC_PRIVATE' |
    LC_ALL=C sort -u || true
)

echo "glibc-check: binary=$binary tool=$tool"
if [ "${#other_versions[@]}" -gt 0 ]; then
  echo "glibc-check: note: non-numeric GLIBC versions present: ${other_versions[*]}"
fi

max_required=""
max_required_key=-1
offending=()
for version in "${glibc_versions[@]}"; do
  [ -n "$version" ] || continue
  clean="${version#GLIBC_}"
  IFS=. read -r major minor _patch <<< "$clean"
  major=$((10#$major))
  minor=$((10#$minor))
  key=$((major * 1000 + minor))
  if [ "$key" -gt "$max_required_key" ] ||
    { [ "$key" -eq "$max_required_key" ] && [[ "$version" > "$max_required" ]]; }; then
    max_required_key=$key
    max_required=$version
  fi
  if [ "$key" -gt "$max_key" ]; then
    offending+=("$version")
  fi
done

if [ "${#glibc_versions[@]}" -eq 0 ]; then
  echo "glibc-check: no GLIBC_X.Y symbol versions required"
else
  printf 'glibc-check: required GLIBC versions (%d): %s\n' "${#glibc_versions[@]}" "${glibc_versions[*]}"
  echo "glibc-check: required max version: $max_required"
fi
echo "glibc-check: allowed max version: $max_display"

status=0
if [ "${#offending[@]}" -gt 0 ]; then
  echo "glibc-check: FAIL: required versions exceed $max_display: ${offending[*]}" >&2
  status=1
fi
if [ "$private_found" -eq 1 ]; then
  echo "glibc-check: FAIL: binary requires GLIBC_PRIVATE" >&2
  status=1
fi
if [ "$status" -ne 0 ]; then
  exit 1
fi

echo "glibc-check: OK"
