# Run the 2-hour render soak and write machine-readable evidence.
param(
    [int]$Seconds = 7200,
    [string]$Report = "docs/soak-report.json"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
if (-not $env:NINOCUT_SOURCE_COMMIT) {
    $env:NINOCUT_SOURCE_COMMIT = (git rev-parse HEAD).Trim()
}
if (-not $env:NINOCUT_BUILD_ID) {
    $env:NINOCUT_BUILD_ID = "local-" + $env:NINOCUT_SOURCE_COMMIT.Substring(0, 7)
}
cargo run -q -p ninocut-conformance --example soak -- --seconds $Seconds --report $Report
if ($LASTEXITCODE -ne 0) { throw "soak failed with exit $LASTEXITCODE" }
