# Prepare the trimmed Windows FFmpeg 9.1 shared build for ffmpeg-sys-next.
#
# Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts as ANSI.
#
#   powershell -ExecutionPolicy Bypass -File packaging/ffmpeg/fetch-windows.ps1
#
# If target/ffmpeg-win/ffmpeg-minimal-win64-shared is missing, this script runs
# packaging/ffmpeg/build-windows.sh through MSYS2 (set MSYS2_BASH if bash.exe is not
# in a standard location). build-windows.sh documents the required MSYS2 packages.
#
# Output:
#   target/ffmpeg-win/ffmpeg-minimal-win64-shared/
#       include/ + lib/*.lib (build-time headers + MSVC import libraries)
#       bin/avcodec-*.dll etc. (upstream versioned names used by the exe import table)
#   target/ffmpeg-win/.ffmpeg_dir.txt
#   target/ffmpeg-win/current             junction to the package (stable FFMPEG_DIR)
#   packaging/bin/windows-x64/ffmpeg-win-x64/
#       release runtime: the six DLLs, keeping their versioned names.
#
# There is no ffmpeg.exe in this project: video, wallpapers and WebM stickers decode
# in-process through these DLLs.
[CmdletBinding()]
param(
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root

$outDir = Join-Path $root 'target/ffmpeg-win'
$packageName = 'ffmpeg-minimal-win64-shared'
$target = Join-Path $outDir $packageName
$marker = Join-Path $target 'lib/.ffmpeg-minimal-v2'
$markerHeader = Join-Path $target 'include/libavcodec/avcodec.h'
$runtimeDir = Join-Path $root 'packaging/bin/windows-x64/ffmpeg-win-x64'
$runtimeNames = @('avcodec', 'avformat', 'avfilter', 'avutil', 'swresample', 'swscale')

# Stable entry used by .cargo/config.toml ([env] FFMPEG_DIR = target/ffmpeg-win/current).
# A junction needs no admin rights. Only the link itself is deleted; a real directory
# sitting at that path is never removed recursively.
function Set-CurrentLink([string]$OutDir, [string]$PackageDir) {
    $current = Join-Path $OutDir 'current'
    if (Test-Path -LiteralPath $current) {
        $item = Get-Item -LiteralPath $current -Force
        if (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "$current exists and is not a junction; remove it manually"
        }
        [IO.Directory]::Delete($current, $false)
    }
    New-Item -ItemType Junction -Path $current -Target $PackageDir | Out-Null
}

# Copy the release runtime DLLs keeping their versioned names. The exe import table
# names these DLLs (avcodec-*.dll), so renaming them would break loading; package.ps1
# collects the same versioned files into the release root.
function Publish-RuntimeDlls([string]$PackageDir) {
    $binDir = Join-Path $PackageDir 'bin'
    New-Item -ItemType Directory -Force -Path $runtimeDir | Out-Null
    Get-ChildItem -LiteralPath $runtimeDir -File | Remove-Item -Force
    foreach ($name in $runtimeNames) {
        $dlls = @(Get-ChildItem -LiteralPath $binDir -Filter "$name-*.dll" -File)
        if ($dlls.Count -ne 1) {
            throw "FFmpeg package $PackageDir has $($dlls.Count) $name-*.dll in bin/ (expected 1)"
        }
        Copy-Item -LiteralPath $dlls[0].FullName -Destination (Join-Path $runtimeDir $dlls[0].Name) -Force
    }
    Write-Host "==> runtime DLLs: $runtimeDir"
}

function Complete([string]$PackageDir) {
    Set-Content -LiteralPath (Join-Path $outDir '.ffmpeg_dir.txt') -Value $PackageDir -Encoding ASCII
    Set-CurrentLink $outDir $PackageDir
    Publish-RuntimeDlls $PackageDir
    Write-Host "FFMPEG_DIR=$PackageDir"
}

function Find-Msys2Bash {
    $candidates = @(
        $env:MSYS2_BASH,
        'C:\msys64\usr\bin\bash.exe',
        'C:\msys2\usr\bin\bash.exe',
        'C:\tools\msys64\usr\bin\bash.exe'
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return $candidate }
    }
    return $null
}

if ($Force -or -not (Test-Path -LiteralPath $marker) -or -not (Test-Path -LiteralPath $markerHeader)) {
    $bash = Find-Msys2Bash
    if (-not $bash) {
        throw 'Trimmed Windows FFmpeg is not built. Install MSYS2, run packaging/ffmpeg/build-windows.sh inside its MINGW64 shell (required packages are listed in that script), or set MSYS2_BASH to its usr/bin/bash.exe.'
    }
    $posixRoot = ($root -replace '\\', '/')
    $oldMsystem = $env:MSYSTEM
    $oldChere = $env:CHERE_INVOKING
    try {
        $env:MSYSTEM = 'MINGW64'
        $env:CHERE_INVOKING = '1'
        Write-Host "==> Building trimmed Windows FFmpeg via MSYS2: $bash"
        & $bash -lc "cd '$posixRoot' && packaging/ffmpeg/build-windows.sh"
        if ($LASTEXITCODE -ne 0) { throw "build-windows.sh failed with exit code $LASTEXITCODE" }
    } finally {
        if ($null -eq $oldMsystem) { Remove-Item Env:MSYSTEM -ErrorAction SilentlyContinue } else { $env:MSYSTEM = $oldMsystem }
        if ($null -eq $oldChere) { Remove-Item Env:CHERE_INVOKING -ErrorAction SilentlyContinue } else { $env:CHERE_INVOKING = $oldChere }
    }
}

if (-not (Test-Path -LiteralPath $marker)) {
    throw "Trimmed FFmpeg package is missing its marker (lib/.ffmpeg-minimal-v2): $target"
}
if (-not (Test-Path -LiteralPath $markerHeader)) {
    throw "Trimmed FFmpeg package has no include/libavcodec/avcodec.h: $target"
}

Complete $target
