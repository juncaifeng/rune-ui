# 组件复用与“在线组件库”

## 推荐路径（按成本从低到高）

1. **项目内模块**（现在最稳）：把通用 helper 放进 `src/ui/`，例如
   `ui/layout.rs`、`ui/fields.rs`、`ui/copy.rs`、`ui/notes.rs`。只依赖 `rune` 与 `rune_kit`，不依赖业务 State；业务侧通过闭包/泛型注入动作。
2. **仓库内独立 crate**：`crates/passwd-rune-ui`（或 `rune-ui`），apps 通过 path 依赖。优点：可独立测试、边界清晰；CI 仍在本仓库。
3. **独立 git 仓库 / git 依赖**：`rune-ui = { git = "...", rev = "..." }`。适合跨项目；必须与主项目 pin 同一个 Rune rev，否则 `El`/`Kit` 类型不兼容。
4. **crates.io 发布**：crates.io 不允许 git 依赖；而 Rune 本身是 git 依赖。除非 Rune 发布稳定 crate 或你 vendor/发布 Rune，否则不建议。

## 组件库 API 设计

- 组件不持有业务 `State`；动作用 `impl Fn(&mut S) + 'static` / `on_press_tx` 注入。
- 主题/Kit 通过参数传入（`t: Theme, k: &Kit`），不要在库里写死颜色。
- 可复制的反馈（copied key）由调用方状态提供：传入 `copied: bool`，或库内维护自己的 `HashMap`（不推荐跨页面）。
- 保护块切分/渲染是纯函数，最容易复用；布局 helper 次之；窗口栏与业务强相关。

## 目录建议

```
crates/rune-ui/
  src/lib.rs
  src/layout.rs      // page_frame, scroll_pane, hover_row
  src/field.rs       // field_row, field_inline
  src/copy.rs        // copy_button(copied, on_copy)
  src/notes.rs       // split_protected, protected_note, md_toolbar
  src/truncate.rs    // list_text_column
```

## Skill 资源 vs 在线库

- 在线库适合“稳定、跨项目、有版本”的基础件；当前 Rune 预发布阶段 API 变动频繁，建议先用本 skill 的 `references/*.rs` 片段快速复制。
- 等组件在 2–3 个应用里稳定后，再抽 crate；把 Rune rev 固定、在 README 写清兼容版本。
- 本 skill 的资源文件可以当“离线组件库”：复制片段、改 State 类型即可，不需要网络与发布流程。