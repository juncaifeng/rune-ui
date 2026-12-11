# 组件片段

本目录是**可复制组件源**；完整、可编译的实现在 `../reference/passwd-desktop-rune`。

- 端到端说明：`../docs/reproduction.md`
- 设计约束与片段：`../skills/rune-desktop-ui/references/`
- 纯 helper 集合：`snippets/components.rs`

## 抽成 crate 时的 API 约定

- 不依赖业务 State；动作用 `impl Fn(&mut S) + 'static` 或 `on_press_tx` 注入。
- 主题通过 `Theme` / `Kit` 参数传入，不写死颜色。
- 复制反馈由调用方提供 `copied: bool`（避免库内全局状态）。
- 保护块切分/渲染是纯函数，优先抽。
- 抽取顺序：先在 reference 与 skill 片段里稳定 → `crates/rune-ui-kit` → 跨仓库 git 依赖。
- 暂不发布 crates.io：Rune 是 git 依赖，crates.io 不接受 git 依赖。
