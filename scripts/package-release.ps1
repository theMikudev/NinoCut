# Package a portable NinoCut release payload.
#
# Usage: pwsh -File scripts/package-release.ps1 [-Version 1.0.0]
#
# Produces dist/payload/bin/ninocut.exe and a complete app/<version>/ tree with
# fonts, schemas, skills, and licence files. Install it with:
#   dist/payload/bin/ninocut.exe install --from dist/payload --path <target>

param(
    [string]$Version = "1.0.0"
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
Copy-Item "assets/fonts" (Join-Path $app "fonts") -Recurse
Copy-Item "schemas" (Join-Path $app "schemas") -Recurse
Copy-Item "skills" (Join-Path $app "skills") -Recurse
Copy-Item "docs" (Join-Path $app "docs") -Recurse
Copy-Item "README.md", "CHANGELOG.md", "ROADMAP.md", "AGENTS.md" $app

Write-Host "packaged payload $payload for version $Version"
