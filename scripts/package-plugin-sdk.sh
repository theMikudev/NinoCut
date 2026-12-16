#!/usr/bin/env bash
# Package the self-contained NinoCut plugin SDK zip.
#
# Usage: scripts/package-plugin-sdk.sh <windows-build-exe> <linux-build> [output-zip] [sdk-dir] [tutorial-md]
# Defaults: output-zip=NinoCut-Plugin-SDK.zip, sdk-dir=sdk, tutorial-md=docs/plugin-development.md
set -euo pipefail

if [ "$#" -lt 2 ]; then
  echo "usage: $0 <windows-build-exe> <linux-build> [output-zip] [sdk-dir] [tutorial-md]" >&2
  exit 2
fi

windows_binary="$1"
linux_binary="$2"
output="${3:-NinoCut-Plugin-SDK.zip}"
sdk_dir="${4:-sdk}"
tutorial="${5:-docs/plugin-development.md}"

fail() {
  echo "package-plugin-sdk: $*" >&2
  exit 1
}

for required in \
  "$windows_binary" \
  "$linux_binary" \
  "$sdk_dir/README.md" \
  "$tutorial" \
  "$sdk_dir/template/marketplace.json" \
  "$sdk_dir/template/README.md" \
  "$sdk_dir/template/effect.ncut"; do
  [ -f "$required" ] || fail "missing required input: $required"
done
[ -s "$windows_binary" ] || fail "Windows builder binary is empty: $windows_binary"
[ -s "$linux_binary" ] || fail "Linux builder binary is empty: $linux_binary"
[ -s "$sdk_dir/README.md" ] || fail "SDK README is empty"
[ -s "$tutorial" ] || fail "tutorial is empty"
command -v zip >/dev/null 2>&1 || fail "zip command is required"
command -v unzip >/dev/null 2>&1 || fail "unzip command is required"

output_dir="$(dirname "$output")"
mkdir -p "$output_dir"
output_dir_abs="$(cd "$output_dir" && pwd)"
output_abs="$output_dir_abs/$(basename "$output")"
rm -f "$output_abs"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

mkdir -p "$stage/template"
cp "$windows_binary" "$stage/Build.exe"
cp "$linux_binary" "$stage/build"
chmod 755 "$stage/Build.exe" "$stage/build"
cp "$sdk_dir/README.md" "$stage/README.md"
cp "$tutorial" "$stage/TUTORIAL.md"
cp "$sdk_dir/template/marketplace.json" "$stage/template/marketplace.json"
cp "$sdk_dir/template/README.md" "$stage/template/README.md"
cp "$sdk_dir/template/effect.ncut" "$stage/template/effect.ncut"

# Fixed timestamps make the ZIP layout reproducible.
TZ=UTC touch -t 200001010000 \
  "$stage/Build.exe" \
  "$stage/build" \
  "$stage/README.md" \
  "$stage/TUTORIAL.md" \
  "$stage/template/marketplace.json" \
  "$stage/template/README.md" \
  "$stage/template/effect.ncut"

(
  cd "$stage"
  TZ=UTC zip -X -D -q "$output_abs" \
    Build.exe \
    build \
    README.md \
    TUTORIAL.md \
    template/marketplace.json \
    template/README.md \
    template/effect.ncut
)

expected_entries="$(printf '%s\n' \
  Build.exe \
  README.md \
  TUTORIAL.md \
  build \
  template/README.md \
  template/effect.ncut \
  template/marketplace.json)"
actual_entries="$(unzip -Z1 "$output_abs" | LC_ALL=C sort)"
if [ "$actual_entries" != "$expected_entries" ]; then
  fail "unexpected ZIP layout: $actual_entries"
fi
unzip -tqq "$output_abs" >/dev/null || fail "ZIP integrity check failed"

echo "packaged $output_abs"