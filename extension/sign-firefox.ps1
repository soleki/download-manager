# Signs the built Firefox add-on with Mozilla so it can be installed
# permanently in release Firefox. You need free AMO API credentials:
#   https://addons.mozilla.org/developers/addon/api/key/
#
# Usage:
#   $env:AMO_JWT_ISSUER = "user:123456:789"
#   $env:AMO_JWT_SECRET = "0123456789abcdef..."
#   powershell -NoProfile -ExecutionPolicy Bypass -File .\sign-firefox.ps1
#
# The signed .xpi is written to dist/signed/ and can be opened in Firefox.
param(
    [string]$ApiKey = $env:AMO_JWT_ISSUER,
    [string]$ApiSecret = $env:AMO_JWT_SECRET
)

$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$source = Join-Path $here "dist\firefox"
$output = Join-Path $here "dist\signed"

if (-not (Test-Path (Join-Path $source "manifest.json"))) {
    throw "Run .\build.ps1 first: $source\manifest.json was not found."
}
if (-not $ApiKey -or -not $ApiSecret) {
    throw "Set AMO_JWT_ISSUER and AMO_JWT_SECRET (AMO API keys) before running this script."
}

New-Item -ItemType Directory -Force -Path $output | Out-Null

# web-ext submits an *unlisted* version, Mozilla signs it, and the signed XPI is
# downloaded. Unlisted versions do not appear in the public add-on gallery.
npx --yes web-ext sign `
    --source-dir $source `
    --artifacts-dir $output `
    --api-key $ApiKey `
    --api-secret $ApiSecret `
    --channel unlisted

Write-Host ""
Write-Host "Signed add-on written to: $output" -ForegroundColor Green
Write-Host "Open the .xpi in Firefox to install it permanently." -ForegroundColor Green
