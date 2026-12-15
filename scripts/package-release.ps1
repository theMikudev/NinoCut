# Package a portable NinoCut release payload.
#
# Usage: pwsh -File scripts/package-release.ps1 [-Version 0.1.0]
#
# Produces dist/payload/bin/ninocut.exe and a complete app/<version>/ tree with
# fonts, schemas, skills, and licence files. Install it with:
#   dist/payload/bin/ninocut.exe install --from dist/payload --path <target>

param(
    [string]$Version = "0.1.0",
    # Optional directory containing an LGPL FFmpeg build (ffmpeg.exe, ffprobe.exe,
    # LICENSE). Bundling is the only way a clean machine gets codecs offline.
    [string]$FfmpegDir = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

cargo build --release -p ninocut-cli
if ($LASTEXITCODE -ne 0) { throw "release build failed" }

$payload = Join-Path $root "dist/payload"
$bin = Join-Path $payload "bin"
$app = Join-Path $payload "app/$Version"
if (Test-Path $payload) { Remove-Item $payload -Recurse -Force }
New-Item -ItemType Directory -Force -Path $bin, $app | Out-Null

Copy-Item "target/release/ninocut.exe" (Join-Path $bin "ninocut.exe")
if ($FfmpegDir) {
    Copy-Item (Join-Path $FfmpegDir "ffmpeg.exe") $bin
    Copy-Item (Join-Path $FfmpegDir "ffprobe.exe") $bin
    if (Test-Path (Join-Path $FfmpegDir "LICENSE")) {
        Copy-Item (Join-Path $FfmpegDir "LICENSE") (Join-Path $app "FFMPEG-LICENSE.txt")
    }
}
Copy-Item "assets/fonts" (Join-Path $app "fonts") -Recurse
Copy-Item "schemas" (Join-Path $app "schemas") -Recurse
Copy-Item "skills" (Join-Path $app "skills") -Recurse
Copy-Item "docs" (Join-Path $app "docs") -Recurse
Copy-Item "README.md", "CHANGELOG.md", "ROADMAP.md", "AGENTS.md", "ideas.md" $app

Write-Host "packaged payload $payload for version $Version"
