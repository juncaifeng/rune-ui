<#
  把 juncaifeng/passwd 里的 Rune 实现同步到本仓库快照。

  用法：
    pwsh -File .\scripts\sync-reference.ps1
    pwsh -File .\scripts\sync-reference.ps1 -SourceRepo D:\git\paswd

  做的事：
    1. 复制 apps/desktop-rune    -> reference/passwd-desktop-rune
    2. 复制 crates/passwd-core   -> vendor/passwd-core
    3. 把 workspace 继承字段写成具体值（vendor 才能独立编译）
    4. 把 passwd-core 路径改成 ../../vendor/passwd-core

  重复执行安全：每次都会用上游覆盖，再重新打这两个补丁。
#>
param(
    [string]$SourceRepo = "E:\git\paswd"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$appSrc = Join-Path $SourceRepo "apps\desktop-rune"
$coreSrc = Join-Path $SourceRepo "crates\passwd-core"
$appDst = Join-Path $root "reference\passwd-desktop-rune"
$coreDst = Join-Path $root "vendor\passwd-core"

foreach ($p in @($appSrc, $coreSrc)) {
    if (-not (Test-Path $p)) { throw "source not found: $p" }
}

New-Item -ItemType Directory -Force -Path $appDst, $coreDst | Out-Null
& robocopy $appSrc $appDst /MIR /XD target .git /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { throw "robocopy app failed: $LASTEXITCODE" }
& robocopy $coreSrc $coreDst /MIR /XD target .git /NFL /NDL /NJH /NJS /NP | Out-Null
if ($LASTEXITCODE -ge 8) { throw "robocopy core failed: $LASTEXITCODE" }

# 1) vendor/passwd-core：workspace 继承字段 -> 具体值
$coreManifest = Join-Path $coreDst "Cargo.toml"
$coreText = Get-Content $coreManifest -Raw
$coreText = $coreText -replace '(?m)^version\.workspace = true$', 'version = "0.1.3"'
$coreText = $coreText -replace '(?m)^edition\.workspace = true$', 'edition = "2021"'
if ($coreText -notmatch '(?m)^license = "MIT"$') {
    $coreText = $coreText -replace '(?m)^(edition = "2021")$', "`$1`nlicense = `"MIT`"`npublish = false"
}
Set-Content -Path $coreManifest -Value $coreText -NoNewline -Encoding utf8

# 2) 应用清单：passwd-core 指向 vendor
$appManifest = Join-Path $appDst "Cargo.toml"
$appText = Get-Content $appManifest -Raw
$appText = $appText -replace 'path = "[^"]*crates/passwd-core"', 'path = "../../vendor/passwd-core"'
$appText = $appText -replace 'path = "[^"]*crates\\passwd-core"', 'path = "../../vendor/passwd-core"'
Set-Content -Path $appManifest -Value $appText -NoNewline -Encoding utf8

$appVersion = (Select-String -Path $appManifest -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "synced reference/passwd-desktop-rune ($appVersion) and vendor/passwd-core"
Write-Host "next: git add -A; git commit -m 'chore: sync reference snapshot'; git push"