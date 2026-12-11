param(
    [string]$Target = (Join-Path $env:USERPROFILE ".config\opencode\skills")
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$src = Join-Path $root "skills"
if (-not (Test-Path $src)) { throw "skills directory not found: $src" }
New-Item -ItemType Directory -Force -Path $Target | Out-Null

Get-ChildItem -Path $src -Directory | ForEach-Object {
    $dest = Join-Path $Target $_.Name
    if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
    Copy-Item -Recurse $_.FullName $dest
    Write-Host "installed $($_.Name) -> $dest"
}
Write-Host "done. target: $Target"