<#
  从 reference 快照生成一个新的 Rune 应用骨架。

  用法：
    pwsh -File .\scripts\scaffold.ps1 -Destination E:\git\my-app -Name my-app -Title "My App"

  -Destination 不能已存在（避免覆盖）。
  生成结果：
    <Destination>/app              可直接 cargo run 的 Rune 应用
    <Destination>/vendor/passwd-core
    <Destination>/rust-toolchain.toml
    <Destination>/README.md
#>
param(
    [Parameter(Mandatory = $true)][string]$Destination,
    [Parameter(Mandatory = $true)][string]$Name,
    [string]$Title = "My App"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

if (Test-Path $Destination) { throw "destination already exists: $Destination" }
New-Item -ItemType Directory -Force -Path $Destination | Out-Null

$appOut = Join-Path $Destination "app"
$coreOut = Join-Path $Destination "vendor\passwd-core"
New-Item -ItemType Directory -Force -Path (Split-Path $coreOut -Parent) | Out-Null

Copy-Item -Recurse (Join-Path $root "reference\passwd-desktop-rune") $appOut
Copy-Item -Recurse (Join-Path $root "vendor\passwd-core") $coreOut
Copy-Item (Join-Path $root "reference\passwd-desktop-rune\rust-toolchain.toml") (Join-Path $Destination "rust-toolchain.toml")

# 包名：manifest + lock
$manifest = Join-Path $appOut "Cargo.toml"
$text = Get-Content $manifest -Raw
$text = $text -replace '(?m)^name = "passwd-desktop-rune"$', "name = `"$Name`""
$text = $text -replace 'path = "\.\./\.\./vendor/passwd-core"', 'path = "../vendor/passwd-core"'
Set-Content -Path $manifest -Value $text -NoNewline -Encoding utf8

$lock = Join-Path $appOut "Cargo.lock"
$lt = Get-Content $lock -Raw
$lt = $lt -replace '(?m)^name = "passwd-desktop-rune"$', "name = `"$Name`""
Set-Content -Path $lock -Value $lt -NoNewline -Encoding utf8

$readme = @"
# $Title

由 rune-ui 的 reference 快照生成。

    cd app
    cargo run

- 窗口标题在 `app/src/main.rs` 的 `AppSpec::new("Passwd", ...)`。
- 界面文案/布局在 `app/src/pages.rs`、`pages2.rs`，状态在 `state.rs`。
- Rune rev 已钉在 `app/Cargo.toml`；换 rev 时同步改 `[patch.crates-io]` 的每一行。
- 真机验证按 `rune-ui/skills/cua-windows-verify/SKILL.md` 执行。
"@
Set-Content -Path (Join-Path $Destination "README.md") -Value $readme -Encoding utf8

Write-Host "scaffolded $Name -> $Destination"
Write-Host "  app:    $appOut"
Write-Host "  core:   $coreOut"
Write-Host "next: cd `"$appOut`"; cargo run"