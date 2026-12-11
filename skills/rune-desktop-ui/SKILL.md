---
name: rune-desktop-ui
description: 用 Rune + rune-kit 构建或改造桌面应用 UI 时使用。覆盖三栏布局、侧栏滚动、详情页、内联编辑器、标签/备注保护块、复制反馈、hover/按下、文本截断、顶部窗口栏，以及把组件抽成可复用库的取舍。包含可直接复制的 Rust 片段与设计约束。
---

# Rune 桌面 UI 复用指南

来自 Passwd Rune 版（`apps/desktop-rune`）的真实实现与真机验证。Rune 是预发布框架，API 会变；先确认项目 pin 的 rev，再对照本 skill 的片段（示例基于 `618e6a19ff8af8ddd22d834013d78a833730dde8`）。

## 何时使用

- 新建 Rune 桌面 App，要三栏（导航 / 列表 / 详情）布局。
- 把“详情 + 编辑 + 新建”做在同一个窗口里，不跳页。
- 需要复制反馈、hover 边界、标签溢出、长文本截断、滚动侧栏。
- 要把现有页面里的组件抽成项目内模块或跨项目组件库。

## 核心原则

1. **所有可点击的行都要有交互态**：`hover_fill` / `hover` + `press` + 手型指针。只靠文字颜色用户看不出边界。
2. **滚动容器必须位于有界高度内**：`grow(1.0)` 的每一层都要 `min_h(0.0)`，否则内容把父级撑开、永远不会滚。
3. **固定列宽 + 截断**：列表文字列给固定宽度（如 168pt）+ `.truncate()`；只写 `.truncate()` 不够，父级仍会被长文本撑开。
4. **值不要一律 `grow(1)`**：徽章 / 状态标签会被拉成整行灰条；需要 `v2_field_inline` 这类“值不拉伸、后面放 spacer”的变体。
5. **复制反馈放在按钮自身**：`复制 → 已复制 ✓` + 主色，而不是只改顶部状态栏。
6. **编辑不换页**：列表和详情栏保持，右栏切换到编辑器；新建先在中栏放草稿行，取消即丢弃。
7. **不要轻易自绘窗口三键**：Rune 在部分双显卡 Windows 机器上 `toggle_maximized` / `close_window` 会触发 GPU surface 错误；最小化/最大化/关闭优先沿用系统标题栏。

## 完整参考实现（可直接运行）

本次的完整实现已快照到 <https://github.com/juncaifeng/rune-ui>：

- `reference/passwd-desktop-rune/`：完整应用，CI 在 windows-latest 上独立编译、跑单测、出截图并断言元素树。
- `vendor/passwd-core/`：纯 Rust 核心，使快照不依赖私有仓库。
- `docs/reproduction.md`：从零复刻与验收步骤。

新建项目：`pwsh -File scripts/scaffold.ps1 -Destination E:\git\my-app -Name my-app`。

## 资源文件

- `references/reproduction.md`：最短复刻路径、无桌面验收、硬约束。
- `references/layout.md`：三栏骨架、侧栏滚动、hover、标签换行、文本截断。
- `references/components.rs`：可复制的 Rust 片段：`fmt_time`、字段行、复制按钮、保护块、徽章行、工具栏。
- `references/inline-editor.md`：固定头部保存/取消、必填标识、新建草稿行、Markdown 工具栏。
- `references/protected-notes.md`：`||保护内容||` 切分、默认打码、点开/复制、状态复位。
- `references/window-bar.md`：Logo + 锁定的顶栏，系统窗口键保留的原因。
- `references/component-library.md`：项目内模块 / 独立 git crate / 发布 crate 的取舍与推荐目录结构。

## 工作顺序（建议）

0. 先跑一遍 `reference/passwd-desktop-rune`（`cargo run --locked`），对照真实界面再动手。
1. 先搭 `page_frame`（侧栏 + 内容剩余宽度），确认窗口缩放不溢出。
2. 做列表行（hover + 截断 + 行尾菜单），再接详情字段。
3. 详情复制统一走一个 helper，按钮带 copied 状态。
4. 编辑改为右栏内容切换，头部固定，表单独立滚动。
5. 加保护块、标签换行、侧栏滚动。
6. 用 `cua-windows-verify` skill 在真机走一遍所有交互。