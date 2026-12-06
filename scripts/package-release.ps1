# Build the files attached to a GitHub release:
#   release/download-manager-windows-x64.zip   (app + tdln + docs)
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
