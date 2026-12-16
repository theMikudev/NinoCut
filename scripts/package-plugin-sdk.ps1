# Package the self-contained NinoCut plugin SDK zip.
#
# Usage:
#   pwsh -File scripts/package-plugin-sdk.ps1 -WindowsBinary <Build.exe> -LinuxBinary <build> [-Output NinoCut-Plugin-SDK.zip] [-SdkDir sdk] [-Tutorial docs/plugin-development.md]
param(
    [Parameter(Mandatory = $true)][string]$WindowsBinary,
    [Parameter(Mandatory = $true)][string]$LinuxBinary,
    [string]$Output = "NinoCut-Plugin-SDK.zip",
    [string]$SdkDir = "",
    [string]$Tutorial = ""
)

$ErrorActionPreference = "Stop"

function Fail([string]$Message) {
    Write-Error "package-plugin-sdk: $Message"
    exit 1
}

$root = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($SdkDir)) { $SdkDir = Join-Path $root "sdk" }
if ([string]::IsNullOrWhiteSpace($Tutorial)) { $Tutorial = Join-Path $root "docs/plugin-development.md" }

try {
    $windowsPath = (Resolve-Path -LiteralPath $WindowsBinary -ErrorAction Stop).Path
    $linuxPath = (Resolve-Path -LiteralPath $LinuxBinary -ErrorAction Stop).Path
    $sdkPath = (Resolve-Path -LiteralPath $SdkDir -ErrorAction Stop).Path
    $tutorialPath = (Resolve-Path -LiteralPath $Tutorial -ErrorAction Stop).Path
} catch {
    Fail "missing required input: $($_.Exception.Message)"
}

$entries = @(
    @{ Name = "Build.exe"; Source = $windowsPath },
    @{ Name = "build"; Source = $linuxPath },
    @{ Name = "README.md"; Source = (Join-Path $sdkPath "README.md") },
    @{ Name = "TUTORIAL.md"; Source = $tutorialPath },
    @{ Name = "template/marketplace.json"; Source = (Join-Path $sdkPath "template/marketplace.json") },
    @{ Name = "template/README.md"; Source = (Join-Path $sdkPath "template/README.md") },
    @{ Name = "template/effect.ncut"; Source = (Join-Path $sdkPath "template/effect.ncut") }
)

foreach ($entry in $entries) {
    if (-not (Test-Path -LiteralPath $entry.Source -PathType Leaf)) {
        Fail "missing required input: $($entry.Source)"
    }
    $file = Get-Item -LiteralPath $entry.Source
    if ($file.Length -le 0 -and $entry.Name -in @("Build.exe", "build", "README.md", "TUTORIAL.md")) {
        Fail "required input is empty: $($entry.Source)"
    }
}

$outputFull = [IO.Path]::GetFullPath($Output)
$outputDir = [IO.Path]::GetDirectoryName($outputFull)
if ($outputDir) {
    New-Item -ItemType Directory -Force -Path $outputDir | Out-Null
}
if (Test-Path -LiteralPath $outputFull) {
    Remove-Item -LiteralPath $outputFull -Force
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$fixedTime = [DateTimeOffset]::new(2000, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
$stream = [IO.File]::Open($outputFull, [IO.FileMode]::CreateNew, [IO.FileAccess]::ReadWrite)
try {
    $archive = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        foreach ($entry in $entries) {
            $zipEntry = $archive.CreateEntry($entry.Name, [IO.Compression.CompressionLevel]::Optimal)
            $zipEntry.LastWriteTime = $fixedTime
            $input = [IO.File]::OpenRead($entry.Source)
            try {
                $entryStream = $zipEntry.Open()
                try {
                    $input.CopyTo($entryStream)
                } finally {
                    $entryStream.Dispose()
                }
            } finally {
                $input.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
} finally {
    $stream.Dispose()
}

$verify = [IO.Compression.ZipFile]::OpenRead($outputFull)
try {
    $actualNames = @($verify.Entries | ForEach-Object { $_.FullName })
} finally {
    $verify.Dispose()
}
$expectedNames = @($entries | ForEach-Object { $_.Name })
$actualSorted = (($actualNames | Sort-Object) -join "`n")
$expectedSorted = (($expectedNames | Sort-Object) -join "`n")
if ($actualNames.Count -ne $expectedNames.Count -or $actualSorted -ne $expectedSorted) {
    Fail "unexpected ZIP layout: $actualSorted"
}

Write-Host "packaged $outputFull"