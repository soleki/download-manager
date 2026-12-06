# Assemble the browser extension into per-browser folders under extension/dist.
# Usage:  powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 [-Zip]
param(
    [switch]$Zip
)

$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
$dist = Join-Path $root "dist"

$common = @(
    "background.js",
    "content.js",
    "popup.html",
    "popup.css",
    "popup.js"
)

$icons = @("16.png", "32.png", "48.png", "128.png")

$targets = @("chromium", "firefox")

if (Test-Path $dist) {
    Remove-Item -Recurse -Force $dist
}
New-Item -ItemType Directory -Force $dist | Out-Null

foreach ($target in $targets) {
    $out = Join-Path $dist $target
    New-Item -ItemType Directory -Force $out | Out-Null

    foreach ($file in $common) {
        $source = Join-Path $root $file
        if (-not (Test-Path $source)) {
            throw "Missing source file: $source"
        }
        Copy-Item $source $out
    }

    Copy-Item (Join-Path $root "manifest.$target.json") (Join-Path $out "manifest.json")

    $iconOut = Join-Path $out "icons"
    New-Item -ItemType Directory -Force $iconOut | Out-Null
    foreach ($icon in $icons) {
        $source = Join-Path $root "icons\$icon"
        if (-not (Test-Path $source)) {
            throw "Missing icon: $source (run the icon copy step first)"
        }
        Copy-Item $source $iconOut
    }

    if ($Zip) {
        $zipPath = Join-Path $dist "download-manager-$target.zip"
        if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
        Compress-Archive -Path (Join-Path $out "*") -DestinationPath $zipPath
        Write-Host "Packaged $zipPath"
    }

    Write-Host "Built $out"
}

Write-Host ""
Write-Host "Chromium build (Chrome, Edge, Brave, Opera, Vivaldi, Arc):"
Write-Host "  $dist\chromium"
Write-Host "Firefox build (Firefox, LibreWolf, Waterfox):"
Write-Host "  $dist\firefox"
