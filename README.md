# rune-ui

Rune 桌面 UI 的**可复刻**参考实现 + OpenCode skills。

这里的核心不是“片段”，而是一份**能独立编译、能出截图、能被 CI 证明**的完整应用快照：
`reference/passwd-desktop-rune`（Passwd 的 Rune 版，0.3.0）。配套的 `vendor/passwd-core`
是它的纯 Rust 核心库，所以本仓库不依赖任何私有仓库即可构建。

```
.
├─ reference/passwd-desktop-rune/   完整 Rune 应用快照（src / assets / installer / Cargo.lock）
├─ vendor/passwd-core/              纯 Rust vault 核心（快照，仅改 workspace 继承字段）
├─ skills/
│  ├─ rune-desktop-ui/              布局/组件/交互的设计与 Rust 片段
│  └─ cua-windows-verify/           Windows 真机验证流程与清单
├─ components/                      组件抽取约定 + 可复制 snippets
├─ docs/reproduction.md             从零复刻的完整步骤与验收标准
├─ scripts/
│  ├─ install-skills.ps1            安装 skills 到 ~/.config/opencode/skills
│  ├─ sync-reference.ps1            从 juncaifeng/passwd 重新同步快照
│  ├─ verify.ps1                    本地复现 CI 的截图 + 元素树断言
│  └─ scaffold.ps1                  用快照生成新项目骨架
└─ .github/workflows/check.yml      Windows 编译 + 单测 + 渲染快照 + 元素树断言
```

## 快速开始

```powershell
git clone https://github.com/juncaifeng/rune-ui.git
cd rune-ui

# 1) 安装 skills 到本机 OpenCode
pwsh -File .\scripts\install-skills.ps1

# 2) 编译并运行完整示例（Windows）
cd reference\passwd-desktop-rune
cargo run --locked
```

首次启动会创建密码库。用临时目录避免碰真实数据：

```powershell
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-demo"
cargo run --locked
```

## CI 如何证明“可复刻”

每次 push，`.github/workflows/check.yml` 在 `windows-latest` 上执行：

| job | 证明什么 |
|---|---|
| `Cargo.lock is current` | 清单与提交的 `Cargo.lock` 一致，依赖可确定性解析 |
| `Windows compile + unit tests` | 快照**独立编译**（不依赖 paswd 仓库）并通过全部单测 |
| `Windows render smoke + element tree` | 真实 headless 渲染出 8 张截图；可访问性树里存在 `win-lock`、`items`、`editor-pane`、`editor-save`、`gen-output`、`palette-overlay` |

截图与元素树作为 `rune-ui-snapshots` artifact 保留 14 天，可直接下载对照。

本地想跑同一套断言：

```powershell
pwsh -File .\scripts\verify.ps1
```

输出示例：

```
smoke.png                   194550 bytes
page-totp.png               ...
tree-smoke.json             "win-lock"               ok
PASS: 8 snapshots + element tree assertions
```

## 验证记录

| 日期 | 代码提交 | CI run | 结果 |
|---|---|---|---|
| 2026-12-11 | `2bd670b` | [48769092598](https://github.com/juncaifeng/rune-ui/actions/runs/48769092598) | 3/3 job 绿；单元测试 11 个通过（3 + 8）；5 张截图；元素树断言 `win-lock` / `items` / `detail-copy-primary` / `editor-pane` / `editor-save` 全部命中 |

截图实际尺寸（同一 run 的 artifact）：`smoke.png` 194,550 B、`page-totp.png` 89,862 B、
`page-settings.png` 150,845 B、`page-editor.png` 195,995 B、`page-detail-typed.png` 203,025 B。
页面之间尺寸不同，说明确实切换到了对应页面，而不是重复渲染同一帧。

## Rune 兼容版本

```toml
rune     = { git = "https://github.com/anomalyco/rune", rev = "618e6a19ff8af8ddd22d834013d78a833730dde8" }
rune-kit = { git = "https://github.com/anomalyco/rune", rev = "618e6a19ff8af8ddd22d834013d78a833730dde8", features = ["markdown"] }
```

`[patch.crates-io]` 里 9 个 crate 必须与该 rev 完全一致。跨 rev 的 `El` / `Kit` 类型不兼容。

## 复刻路线（推荐）

1. **看设计**：`skills/rune-desktop-ui/SKILL.md` + `references/*.md`。
2. **跑完整实现**：`reference/passwd-desktop-rune`（本仓库 CI 已验证）。
3. **做新项目**：
   ```powershell
   pwsh -File .\scripts\scaffold.ps1 -Destination E:\git\my-app -Name my-app -Title "My App"
   cd E:\git\my-app\app
   cargo run
   ```
4. **真机验收**：按 `skills/cua-windows-verify/SKILL.md`，以 AX 树、剪贴板、进程状态为证据。

## 同步上游

Passwd 的 Rune 实现更新后：

```powershell
pwsh -File .\scripts\sync-reference.ps1
git add -A
git commit -m "chore: sync reference snapshot"
git push
```

脚本会用 `robocopy /MIR` 覆盖 `reference/` 与 `vendor/`，然后重新打两个必要补丁
（core 的 workspace 字段、应用的 `passwd-core` 路径）。CI 会重新证明它可编译。

## 已知约束

- **不要自绘窗口三键**：Rune 在部分双显卡 Windows 机器上 `toggle_maximized` / `close_window`
  会触发 `the GPU driving the primary display`；保留系统标题栏，只在应用顶栏放「锁定」。
- **crates.io 发布暂不可行**：Rune 是 git 依赖，crates.io 不接受 git 依赖。
- **组件抽取顺序**：先在 `reference/` 与 skill 片段中稳定，再抽 `crates/rune-ui-kit`，
  最后才考虑跨仓库 git 依赖。