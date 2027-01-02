#requires -Version 5.1
<#
.SYNOPSIS
  Build the Windows release artifacts: portable zip + NSIS installer.

.DESCRIPTION
  Release layout (same on Linux / macOS):

    tdeeeg/
      tdeeeg.exe           main binary
      avcodec-*.dll, avformat-*.dll, avfilter-*.dll, avutil-*.dll,
      swresample-*.dll, swscale-*.dll
                                FFmpeg runtime libraries linked by the exe (required;
                                they must stay next to the exe for the import resolver)
      assets/                   runtime resources: icons, fonts, TGS, shaders, models,
                                language packs (read from disk, NOT embedded in the exe)
      bin/tdjson.dll            TDLib backend (optional; without it: demo mode only)
      bin/tensorflowlite_c.dll  on-device language detection (optional)
      bin/tdeeeg-core.exe       helper process of the dual-process build (optional)
      README.txt

  Runs cargo build, collects native dependencies from target/<profile>/,
  crates/langdetect/vendor/ and packaging/bin/, then produces:

  There is no external ffmpeg.exe: video wallpapers and WebM stickers decode in-process
  through the FFmpeg runtime DLLs listed above.

  bin/tdeeeg-core.exe (helper process of the feature-gated dual-process [[bin]]) is
  collected from target/<profile>/ only when cargo built it. A default build does not
  produce that target, so a missing helper prints a warning and packaging continues.

    dist/tdeeeg-<ver>-windows-<arch>-portable.zip   green build, unzip and run
    dist/tdeeeg-<ver>-windows-<arch>-setup.exe     NSIS installer (per-user, no admin)

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File packaging/package.ps1

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File packaging/package.ps1 -SkipBuild -NoNsis

.NOTES
  Keep this file ASCII-only: Windows PowerShell 5.1 reads BOM-less scripts as ANSI,
  so non-ASCII text here would garble messages and can break parsing.
#>
[CmdletBinding()]
param(
    [string]$Version,
    [ValidateSet('release', 'debug')][string]$Profile = 'release',
    [switch]$SkipBuild,
    [switch]$NoZip,
    [switch]$NoNsis,
    [string]$TdjsonDir,
    [switch]$SkipFfmpegRuntime
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $match = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) { throw 'Cannot read version from Cargo.toml' }
    $Version = $match.Matches[0].Groups[1].Value
}

# NSIS 的 VIProductVersion 只接受四段数字；预发布后缀（如 0.3.0-rc3）只保留在展示版本里。
$numericParts = (@($Version -split '-', 2)[0]) -split '\.'
while ($numericParts.Count -lt 3) { $numericParts += '0' }
$VersionNumeric = (($numericParts | Select-Object -First 3) -join '.') + '.0'

$arch = if ($env:CARGO_BUILD_TARGET -match 'aarch64|arm64') { 'arm64' } else { 'x64' }
$profileDir = if ($Profile -eq 'release') { 'target/release' } else { 'target/debug' }
$exeName = 'tdeeeg.exe'
$exe = Join-Path $root (Join-Path $profileDir $exeName)

if (-not $SkipBuild) {
    Write-Host "==> cargo build ($Profile)"
    if ($Profile -eq 'release') { & cargo build --release } else { & cargo build }
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
}
if (-not (Test-Path -LiteralPath $exe)) { throw "Missing $exe; run cargo build first" }

$dist = Join-Path $root 'dist'
$portableDir = Join-Path $dist "tdeeeg-$Version-windows-$arch"
$stage = Join-Path $portableDir 'tdeeeg'
Remove-Item -LiteralPath $portableDir -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'bin') | Out-Null
Copy-Item -LiteralPath $exe -Destination $stage

if ($SkipFfmpegRuntime) {
    Write-Host '    FFmpeg runtime DLLs skipped (-SkipFfmpegRuntime)'
} else {
    # FFmpeg runtime is binary only (no ffmpeg.exe): the 6 DLLs (avcodec/avformat/avfilter/
    # avutil/swresample/swscale; avfilter carries libass for ASS subtitles) are import-table
    # dependencies of the exe and must sit next to it. fetch-windows.ps1 publishes them with
    # their upstream versioned names (avcodec-*.dll, ...) into packaging/bin/windows-x64/ffmpeg-win-x64/.
    $ffmpegRuntimeDir = Join-Path $root 'packaging/bin/windows-x64/ffmpeg-win-x64'
    $ffmpegPrefixes = @('avcodec', 'avformat', 'avfilter', 'avutil', 'swresample', 'swscale')
    foreach ($prefix in $ffmpegPrefixes) {
        $dlls = @(Get-ChildItem -LiteralPath $ffmpegRuntimeDir -Filter "$prefix-*.dll" -File -ErrorAction SilentlyContinue)
        if ($dlls.Count -ne 1) {
            throw "Missing $prefix-*.dll in $ffmpegRuntimeDir; run packaging/ffmpeg/fetch-windows.ps1 first"
        }
        $dll = $dlls[0]
        Copy-Item -LiteralPath $dll.FullName -Destination (Join-Path $stage $dll.Name) -Force
        Write-Host "    $($dll.Name)  <- $($dll.FullName)"
    }
}

# Runtime resources: assets/ is not compiled into the exe (src/assets.rs reads it
# from <exe>/assets). Ship the directory verbatim so a broken/updated resource can be
# replaced without rebuilding the binary.
$assetsSrc = Join-Path $root 'assets'
if (-not (Test-Path -LiteralPath $assetsSrc -PathType Container)) {
    throw "Missing assets directory: $assetsSrc"
}
Copy-Item -LiteralPath $assetsSrc -Destination (Join-Path $stage 'assets') -Recurse -Force
Write-Host '    assets/  <- assets (icons, fonts, TGS, shaders, models, language packs)'

Write-Host '==> collecting native dependencies into bin/'
$stagedBin = Join-Path $stage 'bin'
# Audio/video decoding uses FFmpeg via ffmpeg-sys-next; its runtime DLLs are
# collected next to the exe above. Only runtime-loaded native dependencies go in bin/.

function Copy-Native {
    param(
        [Parameter(Mandatory)][string]$Name,
        [string[]]$Candidates,
        [switch]$Required
    )
    foreach ($candidate in $Candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
            Copy-Item -LiteralPath $candidate -Destination (Join-Path $stagedBin $Name) -Force
            Write-Host "    bin/$Name  <- $candidate"
            return
        }
    }
    if ($Required) {
        throw "Missing $Name; put it in packaging/bin/windows-$arch/ or pass -TdjsonDir"
    }
    Write-Warning "Missing $Name (optional); the package will ship without that capability"
    return
}

Copy-Native -Name 'tdjson.dll' -Candidates @(
    $(if ($TdjsonDir) { Join-Path $TdjsonDir 'tdjson.dll' }),
    $(if ($env:TDJSON_DIR) { Join-Path $env:TDJSON_DIR 'tdjson.dll' }),
    (Join-Path $root "packaging/bin/windows-$arch/tdjson.dll"),
    (Join-Path $root 'packaging/bin/tdjson.dll')
)

Copy-Native -Name 'tensorflowlite_c.dll' -Candidates @(
    (Join-Path $root "$profileDir/bin/tensorflowlite_c.dll"),
    (Join-Path $root "$profileDir/tensorflowlite_c.dll"),
    (Join-Path $root 'crates/langdetect/vendor/tensorflowlite_c.dll')
)

# WebView2Loader.dll: MSVC builds statically link WebView2LoaderStatic into the exe,
# so the file is normally absent and nothing extra ships. A GNU-toolchain build
# links the DLL import library instead and build.rs stages the DLL into the profile dir.
$webview2Loader = @(
    (Join-Path $root "$profileDir/WebView2Loader.dll"),
    (Join-Path $root "$profileDir/bin/WebView2Loader.dll")
) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
if ($webview2Loader) {
    Copy-Item -LiteralPath $webview2Loader -Destination (Join-Path $stagedBin 'WebView2Loader.dll') -Force
    Write-Host "    bin/WebView2Loader.dll  <- $webview2Loader"
} else {
    Write-Host '    bin/WebView2Loader.dll not needed (MSVC links WebView2Loader statically)'
}

# tdeeeg-core.exe: helper process of the dual-process build. It is a separate, feature-
# gated [[bin]], so `cargo build --release` does not produce it unless that feature is on.
# Like the other sidecars it belongs in bin/ (the NSIS installer copies bin/ recursively).
# Optional on purpose: a missing helper only warns; packaging still succeeds.
$coreExe = Join-Path $root "$profileDir/tdeeeg-core.exe"
if (Test-Path -LiteralPath $coreExe -PathType Leaf) {
    Copy-Item -LiteralPath $coreExe -Destination (Join-Path $stagedBin 'tdeeeg-core.exe') -Force
    Write-Host "    bin/tdeeeg-core.exe  <- $coreExe"
} else {
    Write-Warning "Missing bin/tdeeeg-core.exe (optional): $coreExe was not built; the package ships without the helper process"
}

$readme = @(
    "tdeeeg $Version (Windows $arch, portable build)",
    "",
    "Run tdeeeg.exe. UI resources (icons, fonts, TGS animations, shaders,",
    "language packs, language model) live in assets/ and are read from there;",
    "native dependencies live in bin/ and are loaded automatically:",
    "",
    "  assets/                   runtime resources (must stay next to the exe)",
    "  bin/tdjson.dll            TDLib backend (without it the app runs in demo mode)",
    "  bin/tensorflowlite_c.dll  on-device language detection for translation gating",
    "  bin/tdeeeg-core.exe       helper process of the dual-process build (optional)",
    "  avcodec-*.dll, avformat-*.dll, avfilter-*.dll, avutil-*.dll,",
    "  swresample-*.dll, swscale-*.dll",
    "                            FFmpeg runtime libraries for video, wallpapers and stickers",
    "                            (must stay next to the exe)",
    "",
    "Settings and TDLib data go to %APPDATA%\tdeeeg.",
    "The folder is self-contained: copy or delete it as a whole."
) -join [Environment]::NewLine
Set-Content -LiteralPath (Join-Path $stage 'README.txt') -Value $readme -Encoding UTF8

$artifacts = @()

if (-not $NoZip) {
    $zip = Join-Path $dist "tdeeeg-$Version-windows-$arch-portable.zip"
    Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue
    Write-Host "==> portable zip $zip"
    Compress-Archive -Path $stage -DestinationPath $zip -CompressionLevel Optimal
    $artifacts += $zip
}

if (-not $NoNsis) {
    $makensis = (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
    if (-not $makensis) {
        $nsisCandidates = @()
        $pf86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
        if ($pf86) { $nsisCandidates += (Join-Path $pf86 'NSIS/makensis.exe') }
        if ($env:ProgramFiles) { $nsisCandidates += (Join-Path $env:ProgramFiles 'NSIS/makensis.exe') }
        foreach ($candidate in $nsisCandidates) {
            if (-not $makensis -and (Test-Path -LiteralPath $candidate)) { $makensis = $candidate }
        }
    }
    if (-not $makensis) {
        # Download the official portable NSIS toolchain on demand. Nothing is installed
        # system-wide: the ZIP is cached under target/ and expanded next to it.
        $nsisVersion = '3.11'
        $nsisUrl = "https://github.com/tauri-apps/binary-releases/releases/download/nsis-$nsisVersion/nsis-$nsisVersion.zip"
        $nsisSha1 = 'EF7FF767E5CBD9EDD22ADD3A32C9B8F4500BB10D'
        $nsisZip = Join-Path $root "target/nsis-$nsisVersion.zip"
        $nsisToolRoot = Join-Path $root "target/nsis-$nsisVersion"
        $portableExe = Join-Path $nsisToolRoot 'makensis.exe'
        $zipOk = $false
        if (Test-Path -LiteralPath $nsisZip -PathType Leaf) {
            $zipHash = (Get-FileHash -LiteralPath $nsisZip -Algorithm SHA1).Hash
            $zipOk = $zipHash -eq $nsisSha1
            if (-not $zipOk) {
                Write-Warning "Cached NSIS archive failed SHA1 verification; downloading again: $nsisZip"
            }
        }
        if (-not $zipOk) {
            Write-Host "==> downloading portable NSIS $nsisVersion"
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $nsisZip) | Out-Null
            Invoke-WebRequest -UseBasicParsing -Uri $nsisUrl -OutFile $nsisZip
            $zipHash = (Get-FileHash -LiteralPath $nsisZip -Algorithm SHA1).Hash
            if ($zipHash -ne $nsisSha1) {
                throw "NSIS download failed SHA1 verification (expected $nsisSha1, got $zipHash)"
            }
        }
        if (-not (Test-Path -LiteralPath $portableExe -PathType Leaf)) {
            Write-Host "==> extracting portable NSIS to $nsisToolRoot"
            Remove-Item -LiteralPath $nsisToolRoot -Recurse -Force -ErrorAction SilentlyContinue
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [System.IO.Compression.ZipFile]::OpenRead($nsisZip)
            try {
                [System.IO.Compression.ZipFileExtensions]::ExtractToDirectory($zip, (Split-Path -Parent $nsisToolRoot))
            } finally {
                $zip.Dispose()
            }
        }
        if (-not (Test-Path -LiteralPath $portableExe -PathType Leaf)) {
            throw "Portable NSIS extraction failed: $portableExe not found"
        }
        $makensis = $portableExe
        Write-Host "    makensis.exe  <- $makensis (portable, auto-downloaded)"
    }
    $setup = Join-Path $dist "tdeeeg-$Version-windows-$arch-setup.exe"
    $nsi = Join-Path $root 'packaging/windows/tdeeeg.nsi'
    $icon = Join-Path $root 'assets/app/icon.ico'
    Write-Host "==> NSIS installer $setup"
    & $makensis /V2 "/DAPP_VERSION=$Version" "/DAPP_VERSION_NUMERIC=$VersionNumeric" "/DSRC_DIR=$stage" "/DOUT_FILE=$setup" "/DICON_FILE=$icon" $nsi
    if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }
    $artifacts += $setup
}

Write-Host ''
Write-Host "==> done ($Version, windows-$arch)"
foreach ($artifact in $artifacts) {
    $size = [math]::Round((Get-Item -LiteralPath $artifact).Length / 1MB, 1)
    Write-Host ("    {0}  ({1} MB)" -f $artifact, $size)
}
