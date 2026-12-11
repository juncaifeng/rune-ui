# 从零复刻 Rune 桌面 UI

目标：任何一台 Windows 机器，仅凭本仓库，能编译、运行、截图，并复现本次 Passwd Rune 版的全部 UI 与交互决策。

## 0. 前置条件

| 项 | 要求 |
|---|---|
| OS | Windows 10/11 x64（Rune 的 GPU 后端） |
| Rust | `1.99.1`（`reference/passwd-desktop-rune/rust-toolchain.toml` 已钉住） |
| 网络 | 首次构建需拉取 Rune git 依赖（约 1–3 分钟，取决于网络） |
| 可选 | `gh` CLI（查看/下载 CI 截图） |

```powershell
rustup toolchain install 1.99.1
rustc --version   # 1.99.1
```

> 不想本地构建也可以：每次 push 后 CI 会产出 `rune-ui-snapshots` artifact。
> `gh run download <run-id> -n rune-ui-snapshots -D .\snap`

## 1. 取代码 + 装 skills

```powershell
git clone https://github.com/juncaifeng/rune-ui.git
cd rune-ui
pwsh -File .\scripts\install-skills.ps1
```

安装脚本输出应为：

```
installed cua-windows-verify -> C:\Users\<you>\.config\opencode\skills\cua-windows-verify
installed rune-desktop-ui   -> C:\Users\<you>\.config\opencode\skills\rune-desktop-ui
done. target: C:\Users\<you>\.config\opencode\skills
```

之后在 OpenCode 里说「用 Rune 做三栏桌面 UI」或「在 Windows 上用 cua 验证桌面应用」即可命中。

## 2. 编译并运行

```powershell
cd reference\passwd-desktop-rune
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-demo"
cargo run --locked
```

预期：1100×700 窗口，标题 `Passwd`，首启为“创建主密码 / 显示助记词”流程。

用 CI 的种子数据直接看主界面：

```powershell
cd reference\passwd-desktop-rune
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-seed"
cargo run --locked --bin devtool -- init demo-pass
cargo run --locked --bin devtool -- add demo-pass "GitHub" "user@example.com" "" "https://github.com"
cargo run --locked --bin devtool -- add-typed demo-pass "OpenAI API" api_token "provider=OpenAI;api_key=sk-demo-123456;base_url=https://api.openai.com/v1;default_model=gpt-4o"
$env:PASSWD_MASTER_PASSWORD = "demo-pass"
$env:PASSWD_SYNC_LOAD = "1"
cargo run --locked
```

`PASSWD_DATA_DIR` 是隔离的关键：不设它就会落到系统数据目录，可能碰到你的真实 vault。

## 3. 无桌面也能验收：headless 截图 + 元素树

在 GitHub Actions 里（无 GPU）Rune 会用软件渲染。本地也可以：

```powershell
cd reference\passwd-desktop-rune
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\rune-ui-seed"
$env:PASSWD_MASTER_PASSWORD = "demo-pass"
$env:PASSWD_SYNC_LOAD = "1"
$env:PASSWD_HEADLESS = "1"
$env:PASSWD_SELECT_TITLE = "GitHub"
cargo run --locked -- --snap smoke.png --tree tree-smoke.json
Select-String -Path tree-smoke.json -Pattern 'win-lock'
```

`PASSWD_SNAP_PAGE` 逐页：`totp` / `audit` / `settings` / `types` / `restore` / `editor`。

CI 断言（见 `.github/workflows/check.yml`）：

- 5 张 PNG 均 > 8 KB；
- `tree-smoke.json` 含 `"win-lock"`、`"items"`；
- `tree-editor.json` 含 `"editor-pane"`、`"editor-save"`。

## 4. 真机交互验收

按 `skills/cua-windows-verify/SKILL.md`。最小闭环：

1. `cua.getApp("passwd-desktop-rune")`（**按进程名绑定**，不要 `getApp("Passwd")`，否则可能绑到 Tauri 版）。
2. 断言登录页：`编辑 主密码`、`按钮 解锁`。
3. 安全输入框：cua 点击 → PowerShell `SendKeys` → 点「解锁」。
4. 断言顶栏只有 `按钮 锁定`，没有重复的 `— □ ✕`。
5. 选中条目，点「复制密码」，断言按钮文本变为 `已复制 ✓`，`Get-Clipboard` 内容一致。
6. 打开编辑器，断言 `保存` / `取消` 的屏幕坐标，缩窗到 884×441 后仍可见。
7. 新建条目，断言中栏出现 `新建条目 · 未保存`；点「取消」后该行消失且回到原详情。

每步都要保留 AX 文本或剪贴板输出作为证据，截图只用于布局。

## 5. UI 决策清单（复刻时必须保留）

| # | 决策 | 原因 |
|---|---|---|
| 1 | 三栏：侧栏 200 / 列表 340 / 详情剩余 | 列表与详情同时可见，不跳页 |
| 2 | 侧栏整体滚动（`grow(1)+min_h(0)+scroll`） | 标签多时锁定按钮仍可达 |
| 3 | 列表文字列固定 168pt + `truncate()` | 只写 `truncate` 不生效，父级仍被撑开 |
| 4 | 可点击行 `hover(t.press)` + `press(t.control_off)` + `Cursor::Pointer` | 明确可点区域 |
| 5 | 详情卡片：图标/标题/副标题/收藏/主操作 | 与 Tauri 版一致 |
| 6 | 标签 chip 每行 5 个换行 | 20 个标签不会撑破详情栏 |
| 7 | 徽章用 inline 字段，不 `grow(1)` | 否则拉成整行灰条 |
| 8 | 编辑在右栏内联，头部固定 | 保存/取消始终可见（884×441 仍可见） |
| 9 | 必填字段 `*` + 顶部「带 * 为必填」 | 提交前可判断 |
| 10 | 备注 Markdown 工具栏含 🛡 | `\|\|保护\|\|` 可一键包裹 |
| 11 | 复制反馈在按钮自身：`已复制 ✓` + 主色 | 状态栏不够显眼，且切换条目要复位 |
| 12 | 顶栏：左 Logo+P，右仅「锁定」 | 不重复系统标题栏三键 |
| 13 | 保护块默认圆点，点「显示」才展开 | 展示级脱敏，vault 仍整体加密 |
| 14 | 不做自绘最小化/最大化/关闭 | 双显卡机器触发 Rune GPU surface 错误 |

## 6. 常见问题

**`cargo run` 报 Rune GPU 错误**  
换用系统标题栏方案（本仓库已如此），或更新显卡驱动；不要恢复自绘窗口三键。

**编译报 `El` / `Kit` 类型不匹配**  
Rune rev 不一致。确认 `rune`、`rune-kit` 与 `[patch.crates-io]` 全是 `618e6a19...`。

**`Cargo.lock` 过期**  
改依赖后需要重新生成 lock；CI 的 `Cargo.lock is current` job 会失败并指出。

**中文显示成方框**  
系统缺 CJK 字体。Windows 正常；Linux runner 需 `fonts-noto-cjk`。

## 7. 同步与再验证

```powershell
pwsh -File .\scripts\sync-reference.ps1   # 从 juncaifeng/passwd 拉最新实现
git add -A; git commit -m "chore: sync reference snapshot"; git push
gh run watch                              # 等 CI 全绿
```

CI 全绿 = 快照仍可独立编译、单测通过、5 张截图与元素树断言通过。

已记录的一次完整验证：代码提交 `2bd670b`，run
[48769092598](https://github.com/juncaifeng/rune-ui/actions/runs/48769092598)。
3 个 job 全部 success；单测 3 + 8 = 11 个通过；5 张截图尺寸互不相同；
`tree-smoke.json` / `tree-editor.json` 中 `win-lock`、`items`、`detail-copy-primary`、
`editor-pane`、`editor-save` 均存在。