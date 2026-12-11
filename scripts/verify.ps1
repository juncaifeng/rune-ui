<#
  本地复现 CI 的渲染冒烟：造数据 → 5 张截图 + 2 份元素树 → 断言。

  用法：
    pwsh -File .\scripts\verify.ps1
    pwsh -File .\scripts\verify.ps1 -DataDir "$env:TEMP\my-check"

  退出码 0 = 全部通过；非 0 = 有断言失败。
  只写临时数据目录，不会碰真实 vault。
#>
param(
    [string]$DataDir = (Join-Path $env:TEMP "opencode\rune-ui-verify")
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$app = Join-Path $root "reference\passwd-desktop-rune"

Remove-Item -Recurse -Force $DataDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $DataDir | Out-Null

$env:PASSWD_DATA_DIR = $DataDir
$env:PASSWD_MASTER_PASSWORD = "smoke-pass"
$env:PASSWD_SYNC_LOAD = "1"
$env:PASSWD_HEADLESS = "1"

Push-Location $app
try {
    Write-Host "== seed =="
    cargo run --locked --bin devtool -- init smoke-pass
    if ($LASTEXITCODE -ne 0) { throw "devtool init failed" }
    cargo run --locked --bin devtool -- add smoke-pass "GitHub" "user@example.com" "" "https://github.com"
    cargo run --locked --bin devtool -- add smoke-pass "Markdown Demo" demo "# Markdown 笔记`n`n- 列表项一`n- **粗体文本**"
    cargo run --locked --bin devtool -- add-typed smoke-pass "OpenAI API" api_token "provider=OpenAI;api_key=sk-demo-123456;base_url=https://api.openai.com/v1;default_model=gpt-4o"
    if ($LASTEXITCODE -ne 0) { throw "devtool seed failed" }

    Write-Host "== snapshots =="
    $env:PASSWD_SELECT_TITLE = "GitHub"
    $env:PASSWD_SNAP_PAGE = ""
    cargo run --locked --bin passwd-desktop-rune -- --snap smoke.png --tree tree-smoke.json
    if ($LASTEXITCODE -ne 0) { throw "snapshot smoke failed" }

    foreach ($p in @("totp", "settings")) {
        $env:PASSWD_SNAP_PAGE = $p
        cargo run --locked --bin passwd-desktop-rune -- --snap "page-$p.png"
        if ($LASTEXITCODE -ne 0) { throw "snapshot $p failed" }
    }

    $env:PASSWD_SNAP_PAGE = "editor"
    cargo run --locked --bin passwd-desktop-rune -- --snap page-editor.png --tree tree-editor.json
    if ($LASTEXITCODE -ne 0) { throw "snapshot editor failed" }

    $env:PASSWD_SNAP_PAGE = "generator"
    cargo run --locked --bin passwd-desktop-rune -- --snap page-generator.png --tree tree-generator.json
    if ($LASTEXITCODE -ne 0) { throw "snapshot generator failed" }

    $env:PASSWD_GEN_PHRASE = "1"
    cargo run --locked --bin passwd-desktop-rune -- --snap page-generator-phrase.png
    if ($LASTEXITCODE -ne 0) { throw "snapshot passphrase failed" }
    Remove-Item Env:PASSWD_GEN_PHRASE

    $env:PASSWD_SNAP_PAGE = ""
    $env:PASSWD_OPEN_PALETTE = "1"
    cargo run --locked --bin passwd-desktop-rune -- --snap page-palette.png --tree tree-palette.json
    if ($LASTEXITCODE -ne 0) { throw "snapshot palette failed" }
    Remove-Item Env:PASSWD_OPEN_PALETTE

    $env:PASSWD_SNAP_PAGE = ""
    $env:PASSWD_SELECT_TITLE = "OpenAI API"
    cargo run --locked --bin passwd-desktop-rune -- --snap page-detail-typed.png
    if ($LASTEXITCODE -ne 0) { throw "snapshot typed detail failed" }

    Write-Host "== assertions =="
    $failed = @()
    foreach ($f in @("smoke.png", "page-totp.png", "page-settings.png", "page-editor.png", "page-detail-typed.png", "page-generator.png", "page-generator-phrase.png", "page-palette.png")) {
        $size = (Get-Item $f).Length
        Write-Host ("{0,-24} {1,8} bytes" -f $f, $size)
        if ($size -le 8000) { $failed += "$f too small ($size)" }
    }
    foreach ($pair in @(
        @("tree-smoke.json", '"win-lock"'),
        @("tree-smoke.json", '"items"'),
        @("tree-smoke.json", '"detail-copy-primary"'),
        @("tree-editor.json", '"editor-pane"'),
        @("tree-editor.json", '"editor-save"'),
        @("tree-generator.json", '"gen-output"'),
        @("tree-generator.json", '"gen-strength"'),
        @("tree-palette.json", '"palette-overlay"'),
        @("tree-palette.json", '"palette-input"')
    )) {
        $hit = Select-String -Path $pair[0] -Pattern ([regex]::Escape($pair[1])) -Quiet
        Write-Host ("{0,-24} {1,-24} {2}" -f $pair[0], $pair[1], $(if ($hit) { "ok" } else { "MISSING" }))
        if (-not $hit) { $failed += "$($pair[0]) missing $($pair[1])" }
    }

    if ($failed.Count -gt 0) {
        Write-Host "FAIL:" -ForegroundColor Red
        $failed | ForEach-Object { Write-Host "  - $_" -ForegroundColor Red }
        exit 1
    }
    Write-Host "PASS: 8 snapshots + element tree assertions" -ForegroundColor Green
} finally {
    Pop-Location
}