#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 2 ]; then
  echo "usage: $0 <version> <output-dir> [binary]" >&2
  exit 2
fi
version="$1"
output_dir="$2"
binary="${3:-target/release/ninocut}"

if [[ ! "$version" =~ ^[0-9A-Za-z.+_-]+$ ]]; then
  echo "invalid version '$version'" >&2
  exit 1
fi
if [[ ! -x "$binary" ]]; then
  echo "release binary not found: $binary" >&2
  exit 1
fi

mkdir -p "$output_dir"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

tar_name="NinoCut-${version}-linux-x86_64"
tar_stage="$work/$tar_name"
mkdir -p "$tar_stage/bin" "$tar_stage/app/$version"
install -m 755 "$binary" "$tar_stage/bin/ninocut"
cp -R assets/fonts "$tar_stage/app/$version/fonts"
cp -R schemas "$tar_stage/app/$version/schemas"
cp -R skills "$tar_stage/app/$version/skills"
cp README.md CHANGELOG.md ROADMAP.md AGENTS.md "$tar_stage/"
if [ -d docs ]; then
  cp -R docs "$tar_stage/app/$version/docs"
fi
tar -C "$work" -czf "$output_dir/$tar_name.tar.gz" "$tar_name"

deb_name="ninocut_${version}_amd64.deb"
deb_root="$work/deb"
install -Dm755 "$binary" "$deb_root/usr/lib/ninocut/bin/ninocut"
install -Dm644 README.md "$deb_root/usr/share/doc/ninocut/README.md"
install -Dm644 CHANGELOG.md "$deb_root/usr/share/doc/ninocut/CHANGELOG.md"
mkdir -p "$deb_root/usr/lib/ninocut/app/$version"
cp -R assets/fonts "$deb_root/usr/lib/ninocut/app/$version/fonts"
cp -R schemas "$deb_root/usr/lib/ninocut/app/$version/schemas"
cp -R skills "$deb_root/usr/lib/ninocut/app/$version/skills"
mkdir -p "$deb_root/usr/bin"
ln -s ../lib/ninocut/bin/ninocut "$deb_root/usr/bin/ninocut"
mkdir -p "$deb_root/DEBIAN"
cat > "$deb_root/DEBIAN/control" <<EOF
Package: ninocut
Version: ${version}
Section: video
Priority: optional
Architecture: amd64
Depends: libc6 (>= 2.35)
Maintainer: theMikudev <363689710+theMikudev@users.noreply.github.com>
Description: Headless AI-native video editor and deterministic rendering engine
 NinoCut exposes a JSON CLI for scene authoring, headless GPU rendering,
 inspection, plugins, sessions, and native codecs.
EOF
chmod 0644 "$deb_root/DEBIAN/control"
dpkg-deb --build --root-owner-group "$deb_root" "$output_dir/$deb_name" >/dev/null

(
  cd "$output_dir"
  sha256sum "$tar_name.tar.gz" > "$tar_name.tar.gz.sha256"
  sha256sum "$deb_name" > "$deb_name.sha256"
)

echo "packaged Linux artifacts in $output_dir"
