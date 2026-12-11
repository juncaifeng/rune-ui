# 组件片段

当前是可复制的组件源，不是编译好的 crate。按主题查看 skill：

- `../skills/rune-desktop-ui/references/layout.md`
- `../skills/rune-desktop-ui/references/components.rs`
- `../skills/rune-desktop-ui/references/inline-editor.md`
- `../skills/rune-desktop-ui/references/protected-notes.md`
- `../skills/rune-desktop-ui/references/window-bar.md`
- `../skills/rune-desktop-ui/references/component-library.md`

`components/snippets/components.rs` 是纯 helper 集合，方便直接复制。

## 抽成 crate 时的 API 约定

- 不依赖业务 State；动作用 `impl Fn(&mut S) + 'static` 或 `on_press_tx` 注入。
- 主题通过 `Theme`/`Kit` 参数传入，不写死颜色。
- 复制反馈由调用方提供 `copied: bool`（避免库内全局状态）。
- 保护块切分/渲染是纯函数，优先抽。