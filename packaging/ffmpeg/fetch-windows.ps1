# Fetch the Windows FFmpeg *binary* package used by ffmpeg-sys-next 9.1.
#
# Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts as ANSI.
#
#   powershell -ExecutionPolicy Bypass -File packaging/ffmpeg/fetch-windows.ps1
#   powershell -ExecutionPolicy Bypass -File packaging/ffmpeg/fetch-windows.ps1 -Sha256 <hash>
#
# Output:
#   target/ffmpeg-win/<package>/          headers + import libs + DLLs (build time)
#   target/ffmpeg-win/.ffmpeg_dir.txt     resolved FFMPEG_DIR
#   target/ffmpeg-win/current             junction to <package> (the stable FFMPEG_DIR that
#                                         .cargo/config.toml points at, so `cargo run` works)
#   packaging/bin/windows-x64/ffmpeg-win-x64/
#                                         release runtime: the 6 DLLs keeping the upstream
#                                         versioned names (avcodec-*.dll, ...). package.ps1
#                                         collects them from here next to the exe.
#
# There is no ffmpeg.exe in this project: video, wallpapers and WebM stickers decode
# in-process through these runtime DLLs.
#
# The default is the BtbN LGPL shared build (same license family as before): shared
# libraries keep the app's own code LGPL-compatible.
[CmdletBinding()]
param(
    [string]$Url = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip',
    [string]$PackageName = 'ffmpeg-n9.1-latest-win64-lgpl-shared-9.1',
    [string]$Sha256 = $env:FFMPEG_WIN_SHA256,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root

$outDir = Join-Path $root 'target/ffmpeg-win'
$cacheDir = Join-Path $outDir '.cache'
$zip = Join-Path $cacheDir "$PackageName.zip"
$target = Join-Path $outDir $PackageName
$marker = Join-Path $target 'include/libavcodec/avcodec.h'
$runtimeDir = Join-Path $root 'packaging/bin/windows-x64/ffmpeg-win-x64'
# The six runtime libraries the exe links against (avfilter carries libass for ASS subtitles).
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

# Copies the release runtime DLLs keeping the upstream file names. The exe import table
# names these DLLs with their version suffix (avcodec-*.dll), so renaming them would break
# loading; package.ps1 collects the same versioned files into the release root.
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

if ((-not $Force) -and (Test-Path -LiteralPath $marker)) {
    Write-Host "==> FFmpeg dev package already present: $target"
    Complete $target
    exit 0
}

New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null

function Get-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# Upstream "latest" is rebuilt over time: remember the hash of what we downloaded, so a
# second run verifies the cached archive instead of silently trusting it.
$sidecar = "$zip.sha256"
if (-not $Sha256 -and (Test-Path -LiteralPath $sidecar)) {
    $Sha256 = (Get-Content -LiteralPath $sidecar -Raw).Trim()
    Write-Host "==> Using recorded sha256: $Sha256"
}

$needDownload = $true
if ((Test-Path -LiteralPath $zip) -and $Sha256) {
    if ((Get-Sha256 $zip) -eq $Sha256.ToLowerInvariant()) {
        Write-Host "==> Reusing cached archive (sha256 matches): $zip"
        $needDownload = $false
    } else {
        Write-Warning 'Cached archive sha256 mismatch, re-downloading'
        Remove-Item -LiteralPath $zip -Force
    }
} elseif ((Test-Path -LiteralPath $zip) -and (-not $Sha256)) {
    Write-Host "==> Reusing cached archive: $zip"
    $needDownload = $false
}

if ($needDownload) {
    Write-Host "==> Downloading FFmpeg dev package"
    Write-Host "    $Url"
    $oldProgress = $ProgressPreference
    $ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest progress bar is very slow
    try {
        Invoke-WebRequest -Uri $Url -OutFile $zip -UseBasicParsing -TimeoutSec 1800
    } finally {
        $ProgressPreference = $oldProgress
    }
    $actual = Get-Sha256 $zip
    if ($Sha256) {
        if ($actual -ne $Sha256.ToLowerInvariant()) {
            throw "sha256 mismatch: expected $Sha256, got $actual ($zip)"
        }
    } else {
        Write-Host "==> sha256 not pinned yet; this download is: $actual"
        Write-Host "    Pin it with -Sha256 $actual (or FFMPEG_WIN_SHA256) for reproducible builds."
    }
    Set-Content -LiteralPath $sidecar -Value $actual -Encoding ASCII
}

Write-Host "==> Extracting to $target"
if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
$oldProgress = $ProgressPreference
$ProgressPreference = 'SilentlyContinue'   # Expand-Archive progress output is unusable
try { Expand-Archive -LiteralPath $zip -DestinationPath $outDir -Force }
finally { $ProgressPreference = $oldProgress }
if (-not (Test-Path -LiteralPath $marker)) {
    throw "Extracted package has no include/libavcodec/avcodec.h: $target"
}

Complete $target
