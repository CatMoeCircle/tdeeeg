# One-command Windows build: FFmpeg dev package + TDLib check + cargo build + package.
#
# Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts as ANSI.
#
#   powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1
#   powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1 -SkipFfmpeg
#   powershell -ExecutionPolicy Bypass -File packaging/build-windows.ps1 -NoNsis
#
# Steps:
#   1. Trimmed FFmpeg 9.1 shared build (headers + import libs + DLLs) for ffmpeg-sys-next:
#      built once by packaging/ffmpeg/build-windows.sh inside MSYS2 MinGW64 (fetch-windows.ps1
#      auto-locates MSYS2 and passes the build through). Skip when FFMPEG_DIR is already set or
#      -SkipFfmpeg is passed.
#   2. TDLib tdjson.dll: from packaging/bin/windows-<arch>/ or -TdjsonDir. Missing only
#      prints a warning (the app still builds, but cannot connect to TDLib).
#   3. cargo build (release by default).
#   4. packaging/package.ps1 -> dist/ portable zip + NSIS installer.
#
# Environment:
#   FFMPEG_DIR         use an existing FFmpeg dev tree instead of downloading
#   MSYS2_BASH         path to MSYS2 usr/bin/bash.exe when it is not in a standard location
#   TDJSON_URL         download tdjson.dll (+ tensorflowlite_c.dll if bundled) from a zip
#   TDJSON_DIR         directory holding tdjson.dll
[CmdletBinding()]
param(
    [switch]$SkipFfmpeg,
    [switch]$SkipBuild,
    [switch]$NoNsis,
    [switch]$NoZip,
    [string]$TdjsonDir,
    [string]$TdjsonUrl,
    [string]$Version,
    [ValidateSet('release', 'debug')][string]$Profile = 'release'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$step = { param($n, $msg) Write-Host ''; Write-Host "==> [$n] $msg" }

# ---- 1. FFmpeg development package ----------------------------------------
& $step '1/4' 'FFmpeg dev package'
if ($SkipFfmpeg) {
    Write-Host '    skipped (-SkipFfmpeg)'
} elseif ($env:FFMPEG_DIR -and (Test-Path -LiteralPath (Join-Path $env:FFMPEG_DIR 'include/libavcodec/avcodec.h'))) {
    Write-Host "    using FFMPEG_DIR=$env:FFMPEG_DIR"
} else {
    $fetch = Join-Path $PSScriptRoot 'ffmpeg/fetch-windows.ps1'
    $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $fetch
    $line = $out | Where-Object { $_ -like 'FFMPEG_DIR=*' } | Select-Object -Last 1
    if (-not $line) { throw 'fetch-windows.ps1 did not report FFMPEG_DIR' }
    $env:FFMPEG_DIR = $line.Substring('FFMPEG_DIR='.Length)
    Write-Host "    FFMPEG_DIR=$env:FFMPEG_DIR"
}

# The DLLs next to the import libs are needed at runtime (tests / the built exe).
if ($env:FFMPEG_DIR) {
    $ffBin = Join-Path $env:FFMPEG_DIR 'bin'
    if (Test-Path -LiteralPath $ffBin) {
        $env:PATH = "$ffBin;$env:PATH"
    }
}

# ---- 2. TDLib --------------------------------------------------------------
& $step '2/4' 'TDLib (tdjson.dll)'
$arch = if ($env:CARGO_BUILD_TARGET -match 'aarch64|arm64') { 'arm64' } else { 'x64' }
$tdjson = @(
    $(if ($TdjsonDir) { Join-Path $TdjsonDir 'tdjson.dll' }),
    $(if ($env:TDJSON_DIR) { Join-Path $env:TDJSON_DIR 'tdjson.dll' }),
    (Join-Path $root "packaging/bin/windows-$arch/tdjson.dll"),
    (Join-Path $root "target/$Profile/bin/tdjson.dll")
) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

if (-not $tdjson -and $TdjsonUrl) {
    $dest = Join-Path $root "packaging/bin/windows-$arch"
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    $zip = Join-Path $env:TEMP 'tdjson-win.zip'
    Write-Host "    downloading $TdjsonUrl"
    $old = $ProgressPreference; $ProgressPreference = 'SilentlyContinue'
    try { Invoke-WebRequest -Uri $TdjsonUrl -OutFile $zip -UseBasicParsing -TimeoutSec 1800 }
    finally { $ProgressPreference = $old }
    Expand-Archive -LiteralPath $zip -DestinationPath $dest -Force
    $tdjson = Join-Path $dest 'tdjson.dll'
}

if ($tdjson) {
    Write-Host "    found $tdjson"
    if (-not $TdjsonDir) { $TdjsonDir = Split-Path -Parent $tdjson }
} else {
    Write-Warning 'tdjson.dll not found: the package will build but cannot connect to TDLib.'
    Write-Warning "Put it in packaging/bin/windows-$arch/ or pass -TdjsonDir <dir> (or -TdjsonUrl <zip>)."
}

# ---- 3. cargo build --------------------------------------------------------
& $step '3/4' "cargo build ($Profile)"
if ($SkipBuild) {
    Write-Host '    skipped (-SkipBuild)'
} else {
    if ($Profile -eq 'release') { & cargo build --release } else { & cargo build }
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
}

# ---- 4. package ------------------------------------------------------------
& $step '4/4' 'package.ps1'
$args = @('-Profile', $Profile, '-SkipBuild')
if ($Version) { $args += @('-Version', $Version) }
if ($TdjsonDir) { $args += @('-TdjsonDir', $TdjsonDir) }
if ($NoNsis) { $args += '-NoNsis' }
if ($NoZip) { $args += '-NoZip' }
& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'package.ps1') @args
if ($LASTEXITCODE -ne 0) { throw 'package.ps1 failed' }
