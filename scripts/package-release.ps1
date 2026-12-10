# Build the files attached to a GitHub release:
#   release/download-manager-windows-x64.zip   (single exe with tdln + yt-dlp + ffmpeg embedded, plus docs)
#   release/download-manager.exe               (the same exe, raw, for direct download)
#   release/download-manager-chromium.zip
#   release/download-manager-firefox.zip
#
# The Windows build is a single self-contained executable: yt-dlp (video site
# extraction), ffmpeg (merging separate video/audio streams), and tdln
# (Telegram MTProto client) are gzipped into app\src-tauri\tools\ and linked
# into the exe with the `embed-tools` feature. On first use the app unpacks
# them into its app-data bin folder.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
# Add -SkipBuild to reuse the current target\release binary (it must already
# have been built with --features embed-tools).

param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $repo "release"
$appDir = Join-Path $releaseDir "download-manager-windows-x64"
$appExe = Join-Path $repo "target\release\download-manager.exe"
$toolsDir = Join-Path $repo "app\src-tauri\tools"

function Compress-Gzip([string]$Source, [string]$Dest) {
    $inStream = [IO.FileStream]::new($Source, [IO.FileMode]::Open, [IO.FileAccess]::Read)
    try {
        $outStream = [IO.FileStream]::new($Dest, [IO.FileMode]::Create, [IO.FileAccess]::Write)
        try {
            $gzip = [IO.Compression.GZipStream]::new($outStream, [IO.Compression.CompressionLevel]::Optimal)
            try { $inStream.CopyTo($gzip) } finally { $gzip.Dispose() }
        } finally { $outStream.Dispose() }
    } finally { $inStream.Dispose() }
}

# --- Resolve the helper tools to embed ------------------------------------
# yt-dlp: video-page extraction (YouTube, Facebook, Instagram, ...).
$ytDlp = Join-Path $repo "target\release\yt-dlp.exe"
if (-not (Test-Path $ytDlp)) {
    Write-Host "Downloading yt-dlp.exe..."
    Invoke-WebRequest "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" -OutFile $ytDlp
}
if (-not (Test-Path $ytDlp)) {
    throw "yt-dlp.exe not found and could not be downloaded; cannot build the single-file exe."
}

# ffmpeg: merges YouTube's separate video/audio streams and converts audio.
$ffmpeg = $null
if ($env:DM_FFMPEG -and (Test-Path $env:DM_FFMPEG)) {
    $ffmpeg = $env:DM_FFMPEG
}
else {
    $cmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($cmd) { $ffmpeg = $cmd.Source }
}
if (-not $ffmpeg) {
    $local = Get-ChildItem (Join-Path $env:USERPROFILE "Downloads\Compressed\ffmpeg-*\*\bin\ffmpeg.exe") -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($local) { $ffmpeg = $local.FullName }
}
if (-not $ffmpeg) {
    Write-Host "Downloading ffmpeg essentials..."
    $zipPath = Join-Path $env:TEMP "ffmpeg-release-essentials.zip"
    Invoke-WebRequest "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip" -OutFile $zipPath
    $extractPath = Join-Path $env:TEMP "ffmpeg-essentials-extract"
    if (Test-Path $extractPath) { Remove-Item -Recurse -Force $extractPath }
    Expand-Archive $zipPath $extractPath
    $found = Get-ChildItem (Join-Path $extractPath "**\bin\ffmpeg.exe") -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { $ffmpeg = $found.FullName }
}
if (-not ($ffmpeg -and (Test-Path $ffmpeg))) {
    throw "ffmpeg.exe not found; cannot build the single-file exe."
}
Write-Host "Embedding ffmpeg: $ffmpeg"

# tdln: Telegram MTProto client used by the dm-telegram wrapper crate.
$tdln = Join-Path $repo "telegram download\tdln.exe"
if (-not (Test-Path $tdln)) {
    throw "tdln.exe not found at $tdln; cannot build the single-file exe."
}

New-Item -ItemType Directory -Force $toolsDir | Out-Null
Compress-Gzip $ytDlp (Join-Path $toolsDir "yt-dlp.exe.gz")
Compress-Gzip $ffmpeg (Join-Path $toolsDir "ffmpeg.exe.gz")
Compress-Gzip $tdln (Join-Path $toolsDir "tdln.exe.gz")
Write-Host "Embedded tools payloads written to $toolsDir"

# --- Build the single-file exe --------------------------------------------
if (-not $SkipBuild) {
    Push-Location $repo
    try {
        cargo build --release -p download-manager --features embed-tools
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path $appExe)) {
    throw "Missing app binary: $appExe (run without -SkipBuild)"
}
if ((Get-Item $appExe).Length -lt 40MB) {
    Write-Warning "download-manager.exe is only $((Get-Item $appExe).Length / 1MB) MB; it was probably built without --features embed-tools, so the tools will not be embedded."
}

Write-Host "Building browser extensions..."
powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $repo "extension\build.ps1") -Zip

if (Test-Path $releaseDir) {
    Remove-Item -Recurse -Force $releaseDir
}
New-Item -ItemType Directory -Force $appDir | Out-Null

Copy-Item $appExe $appDir
Copy-Item (Join-Path $repo "README.md") $appDir
Copy-Item (Join-Path $repo "LICENSE") $appDir

$zip = Join-Path $releaseDir "download-manager-windows-x64.zip"
Compress-Archive -Path (Join-Path $appDir "*") -DestinationPath $zip
Write-Host "Packaged $zip"

# Also attach the bare executable so people can download and run it directly
# without unzipping; the app is fully self-contained in the one file.
Copy-Item $appExe (Join-Path $releaseDir "download-manager.exe")
Write-Host "Copied raw exe to release folder"

foreach ($target in @("chromium", "firefox")) {
    Copy-Item (Join-Path $repo "extension\dist\download-manager-$target.zip") $releaseDir
}

Write-Host ""
Write-Host "Release files:"
Get-ChildItem $releaseDir -File | ForEach-Object {
    Write-Host ("  {0}  ({1:N1} MB)" -f $_.FullName, ($_.Length / 1MB))
}
