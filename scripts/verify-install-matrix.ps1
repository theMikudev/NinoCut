param(
    [string]$Exe = "D:\NinoCut\target\release\ninocut.exe",
    [string]$Report = "D:\NinoCut\docs\install-matrix-report.json"
)

$ErrorActionPreference = "Stop"
$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$root = Join-Path $env:TEMP "ninocut-install-matrix-$stamp"
$payloads = Join-Path $root "payloads"
$installRoot = Join-Path $root "install"
New-Item -ItemType Directory -Force -Path $payloads | Out-Null

function New-Payload([string]$name, [string]$version, [string]$engine) {
    $dir = Join-Path $payloads $name
    $app = Join-Path $dir "app/$version"
    New-Item -ItemType Directory -Force -Path (Join-Path $dir "bin"), $app | Out-Null
    Copy-Item $engine (Join-Path $dir "bin/ninocut.exe") -Force
    Set-Content -Path (Join-Path $app "release-marker.txt") -Value $version
    return $dir
}

function Invoke-Ninocut([string]$program, [string[]]$arguments) {
    $output = & $program @arguments 2>&1
    $text = ($output | Out-String).Trim()
    $json = $null
    try { $json = $text | ConvertFrom-Json } catch { }
    [pscustomobject]@{ ExitCode = $LASTEXITCODE; Text = $text; Json = $json }
}

$steps = [System.Collections.Generic.List[object]]::new()
function Record([string]$name, [bool]$ok, [string]$detail) {
    $steps.Add([pscustomobject]@{ step = $name; ok = $ok; detail = $detail })
    Write-Host ("{0}: {1} {2}" -f $name, ($(if ($ok) { "OK" } else { "FAIL" })), $detail)
    if (-not $ok) { throw "matrix step failed: $name ($detail)" }
}

$versionJson = & $Exe version --json | ConvertFrom-Json
$currentVersion = $versionJson.data.version
$binarySourceCommit = $versionJson.data.source_commit
if (-not $currentVersion) { throw "cannot read the release version from $Exe" }
$parsedVersion = [version]$currentVersion
$targetVersion = "{0}.{1}.0" -f $parsedVersion.Major, ($parsedVersion.Minor + 1)
$brokenVersion = "{0}.{1}.0" -f $parsedVersion.Major, ($parsedVersion.Minor + 2)
$scheduledVersion = "{0}.{1}.0" -f $parsedVersion.Major, ($parsedVersion.Minor + 3)
$payload1 = New-Payload "p010" $currentVersion $Exe
$payload2 = New-Payload "p020" $targetVersion $Exe
$payload4 = New-Payload "p040" $scheduledVersion $Exe
$broken = Join-Path $root "broken/ninocut.exe"
New-Item -ItemType Directory -Force -Path (Split-Path $broken -Parent) | Out-Null
Copy-Item "$env:SystemRoot\System32\where.exe" $broken -Force
$payload3 = New-Payload "p030" $brokenVersion $broken

# 1. Fresh install
$r = Invoke-Ninocut $Exe @("install", "--from", $payload1, "--path", $installRoot, "--no-path", "--json")
Record "fresh-install" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true) "managed=$($r.Json.data.managed_files) embedded=$($r.Json.data.embedded_assets)"
$engine = Join-Path $installRoot "bin/ninocut.exe"
$version = Invoke-Ninocut $engine @("version", "--json")
Record "installed-version" ($version.ExitCode -eq 0 -and $version.Json.ok -eq $true) "version=$($version.Json.data.version)"
$current = Get-Content (Join-Path $installRoot "current.json") -Raw | ConvertFrom-Json
Record "current-pointer" ($current.version -eq $currentVersion) "current=$($current.version)"

# 2. Idempotent reinstall
$firstManifest = Get-Content (Join-Path $installRoot "install-manifest.json") -Raw
$r = Invoke-Ninocut $Exe @("install", "--from", $payload1, "--path", $installRoot, "--no-path", "--json")
$secondManifest = Get-Content (Join-Path $installRoot "install-manifest.json") -Raw
Record "idempotent-reinstall" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true) "already=$($r.Json.data.already_installed) files=$($r.Json.data.managed_files)"
Record "idempotent-manifest" ($firstManifest -eq $secondManifest) "manifest unchanged"

# 3. Update to the next minor version. The payload is the same engine with a
# different app version, so this validates staging, pointer switch, and rollback
# rather than an A/B engine upgrade.
$r = Invoke-Ninocut $Exe @("update", "--path", $installRoot, "--version", $targetVersion, "--from", $payload2, "--json")
Record "update-next" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true) "outcome=$($r.Json.data.outcome) from=$($r.Json.data.from) to=$($r.Json.data.to)"
$current = Get-Content (Join-Path $installRoot "current.json") -Raw | ConvertFrom-Json
Record "update-pointer" ($current.version -eq $targetVersion) "current=$($current.version)"
Record "update-marker" (Test-Path (Join-Path $installRoot "app/$targetVersion/release-marker.txt")) "$targetVersion app present"

# 3b. Self-update from the installed engine must schedule the separate helper
# process instead of replacing the running executable in place.
$r = Invoke-Ninocut $engine @("update", "--path", $installRoot, "--version", $scheduledVersion, "--from", $payload4, "--json")
Record "self-update-scheduled" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.outcome -eq "scheduled") "outcome=$($r.Json.data.outcome)"
# The helper writes current.json before it cleans old version directories and
# rewrites install-manifest.json. Wait for the helper to exit and the manifest to
# match the scheduled version so later steps never observe a half-applied update.
$deadline = (Get-Date).AddSeconds(30)
do {
    Start-Sleep -Milliseconds 300
    $current = Get-Content (Join-Path $installRoot "current.json") -Raw | ConvertFrom-Json
    $manifest = Get-Content (Join-Path $installRoot "install-manifest.json") -Raw | ConvertFrom-Json
    $helpers = @(Get-Process -Name ninocut-updater -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($installRoot, [System.StringComparison]::OrdinalIgnoreCase) })
} while (($current.version -ne $scheduledVersion -or $manifest.version -ne $scheduledVersion -or $helpers.Count -gt 0) -and (Get-Date) -lt $deadline)
Record "self-update-applied" ($current.version -eq $scheduledVersion -and $manifest.version -eq $scheduledVersion -and $helpers.Count -eq 0) "current=$($current.version) manifest=$($manifest.version) helper=$($helpers.Count)"

# 4. Failed update to the next version must keep the active version
$r = Invoke-Ninocut $Exe @("update", "--path", $installRoot, "--version", $brokenVersion, "--from", $payload3, "--json")
$current = Get-Content (Join-Path $installRoot "current.json") -Raw | ConvertFrom-Json
Record "rollback-keeps-current" ($r.ExitCode -ne 0 -and $r.Json.ok -eq $false -and $current.version -eq $scheduledVersion) "exit=$($r.ExitCode) current=$($current.version)"
$version = Invoke-Ninocut $engine @("version", "--json")
Record "rollback-engine-runs" ($version.ExitCode -eq 0 -and $version.Json.ok -eq $true) "installed engine still runs"

# 5. Uninstall and residue. The updater may have launched an engine from the
# install root; wait for it and stop only processes whose path is under that root
# so a font file cannot stay locked during removal.
Start-Sleep -Seconds 2
Get-Process -Name ninocut, ninocut-updater -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and $_.Path.StartsWith($installRoot, [System.StringComparison]::OrdinalIgnoreCase) } |
    Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500
$r = Invoke-Ninocut $Exe @("uninstall", "--path", $installRoot, "--json")
Record "uninstall" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.residue_clean -eq $true -and $r.Json.data.root_removed -eq $true) "removed=$($r.Json.data.removed_files) missing=$($r.Json.data.missing_files) failures=$($r.Json.data.failures.Count) residue_clean=$($r.Json.data.residue_clean) root_removed=$($r.Json.data.root_removed)"
Record "no-residue" (-not (Test-Path $installRoot)) "install root removed"

# 6. Portable single-EXE copy works without any sidecar files or install
# directories next to it.
$portableDir = Join-Path $root "portable"
New-Item -ItemType Directory -Force -Path $portableDir | Out-Null
$portable = Join-Path $portableDir "NinoCut-Portable.exe"
Copy-Item $Exe $portable -Force
$r = Invoke-Ninocut $portable @("version", "--json")
Record "portable-version" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.version -eq $currentVersion) "version=$($r.Json.data.version)"
$r = Invoke-Ninocut $portable @("capabilities", "--json")
Record "portable-capabilities" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true) "commands=$($r.Json.data.Count)"

# 7. Setup executable defaults to install and accepts a simple --path target.
$setupDir = Join-Path $root "setup"
$setupRoot = Join-Path $root "setup-install"
New-Item -ItemType Directory -Force -Path $setupDir | Out-Null
$setup = Join-Path $setupDir "NinoCut-Setup.exe"
Copy-Item $Exe $setup -Force
$r = Invoke-Ninocut $setup @("--path", $setupRoot, "--no-path", "--json")
Record "setup-path-install" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.root -eq $setupRoot) "root=$($r.Json.data.root)"
$setupEngine = Join-Path $setupRoot "bin/ninocut.exe"
$r = Invoke-Ninocut $setupEngine @("version", "--json")
Record "setup-installed-version" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.version -eq $currentVersion) "version=$($r.Json.data.version)"
$r = Invoke-Ninocut $Exe @("uninstall", "--path", $setupRoot, "--json")
Record "setup-uninstall" ($r.ExitCode -eq 0 -and $r.Json.ok -eq $true -and $r.Json.data.root_removed -eq $true) "root_removed=$($r.Json.data.root_removed)"

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$gitCommit = (git -C $repoRoot rev-parse HEAD 2>$null)
if ($env:NINOCUT_SOURCE_COMMIT -and $binarySourceCommit -and $env:NINOCUT_SOURCE_COMMIT -ne $binarySourceCommit) {
    throw "binary source_commit $binarySourceCommit does not match NINOCUT_SOURCE_COMMIT $env:NINOCUT_SOURCE_COMMIT"
}
$sourceCommit = if ($binarySourceCommit) { $binarySourceCommit } elseif ($env:NINOCUT_SOURCE_COMMIT) { $env:NINOCUT_SOURCE_COMMIT } else { $gitCommit }
$matrix = [pscustomobject]@{
    schema = "ninocut.install-matrix/v1"
    generated_unix = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    source_commit = if ($sourceCommit) { $sourceCommit.Trim() } else { $null }
    binary_version = $currentVersion
    executable = $Exe
    executable_sha256 = (Get-FileHash $Exe -Algorithm SHA256).Hash.ToLowerInvariant()
    test_root = $root
    steps = $steps
    ok = $true
}
New-Item -ItemType Directory -Force -Path (Split-Path $Report -Parent) | Out-Null
$matrix | ConvertTo-Json -Depth 8 | Set-Content -Path $Report -Encoding utf8
Remove-Item $root -Recurse -Force
Write-Host "matrix report: $Report"