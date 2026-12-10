# Build the files attached to a GitHub release:
#   release/download-manager-windows-x64.zip   (app + tdln + yt-dlp + ffmpeg + docs)
#   release/download-manager-chromium.zip
#   release/download-manager-firefox.zip
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
# Add -SkipBuild to reuse the current target\release binary.

param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$repo = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $repo "release"
$appDir = Join-Path $releaseDir "download-manager-windows-x64"
$appExe = Join-Path $repo "target\release\download-manager.exe"
$tdln = Join-Path $repo "telegram download\tdln.exe"

if (-not $SkipBuild) {
    Push-Location $repo
    try {
        cargo build --release -p download-manager
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path $appExe)) {
    throw "Missing app binary: $appExe (run without -SkipBuild)"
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
if (Test-Path $tdln) {
    Copy-Item $tdln $appDir
}
else {
    Write-Warning "tdln.exe not found; Telegram downloads will need it on PATH."
}

# YouTube/video downloads need yt-dlp to resolve streams and ffmpeg to merge
# YouTube's separate video+audio tracks. Bundle both next to the executable
# so a fresh portable install works without PATH setup or first-run
# downloads (which can stall on slow connections).
$ytDlp = Join-Path $repo "target\release\yt-dlp.exe"
if (-not (Test-Path $ytDlp)) {
    Write-Host "Downloading yt-dlp.exe..."
    Invoke-WebRequest "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" -OutFile $ytDlp
}
if (Test-Path $ytDlp) {
    Copy-Item $ytDlp $appDir
}
else {
    Write-Warning "yt-dlp.exe not found; the app will download it on first video use."
}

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
if ($ffmpeg -and (Test-Path $ffmpeg)) {
    Copy-Item $ffmpeg $appDir
    Write-Host "Bundled ffmpeg: $ffmpeg"
}
else {
    Write-Warning "ffmpeg.exe not found; the app will download it on first video use (video options need it to merge streams)."
}

$zip = Join-Path $releaseDir "download-manager-windows-x64.zip"
Compress-Archive -Path (Join-Path $appDir "*") -DestinationPath $zip
Write-Host "Packaged $zip"

foreach ($target in @("chromium", "firefox")) {
    Copy-Item (Join-Path $repo "extension\dist\download-manager-$target.zip") $releaseDir
}

Write-Host ""
Write-Host "Release files:"
Get-ChildItem $releaseDir -File | ForEach-Object {
    Write-Host ("  {0}  ({1:N1} MB)" -f $_.FullName, ($_.Length / 1MB))
}
