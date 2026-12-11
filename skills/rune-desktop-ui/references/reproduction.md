# 复刻完整 Rune 应用（可运行参考）

本次 Passwd Rune 版的完整实现已快照到独立仓库：

```
https://github.com/juncaifeng/rune-ui
  reference/passwd-desktop-rune/   完整应用（0.2.6，src/assets/installer/Cargo.lock）
  vendor/passwd-core/              纯 Rust 核心，使快照独立可编译
  .github/workflows/check.yml      Windows 编译 + 单测 + 渲染截图 + 元素树断言
  docs/reproduction.md             从零到验收的完整步骤
```

## 最短复刻路径

```powershell
git clone https://github.com/juncaifeng/rune-ui.git
cd rune-ui
pwsh -File .\scripts\install-skills.ps1
cd reference\passwd-desktop-rune
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-demo"
cargo run --locked
```

新项目用骨架：

```powershell
pwsh -File .\scripts\scaffold.ps1 -Destination E:\git\my-app -Name my-app -Title "My App"
```

## 无桌面验收

```powershell
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-seed"
cargo run --locked --bin devtool -- init demo-pass
cargo run --locked --bin devtool -- add demo-pass "GitHub" "user@example.com" "" "https://github.com"
$env:PASSWD_MASTER_PASSWORD = "demo-pass"
$env:PASSWD_SYNC_LOAD = "1"
$env:PASSWD_HEADLESS = "1"
cargo run --locked -- --snap smoke.png --tree tree.json
Select-String -Path tree.json -Pattern 'win-lock'
```

CI 断言 5 张 PNG > 8KB，且元素树含 `win-lock` / `items` / `editor-pane` / `editor-save`。

## 复刻时的硬约束

1. Rune rev 必须与 `[patch.crates-io]` 的 9 个 crate 完全一致：`618e6a19ff8af8ddd22d834013d78a833730dde8`。
2. 工具链 `1.99.1`。
3. 不要自绘窗口三键（双显卡 Windows 上会触发 Rune GPU surface 错误）。
4. 长文本必须“固定列宽 + truncate”，只写 truncate 无效。
5. 复制反馈放在按钮自身，切换条目时复位。
6. 编辑器保存/取消在滚动区外，884×441 仍要可见。