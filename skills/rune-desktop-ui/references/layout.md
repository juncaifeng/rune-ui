# 布局与交互片段

## 三栏骨架

```rust
pub fn page_frame(s: &State, content: El, t: Theme, k: &Kit) -> El {
    row()
        .w_full().h_full().fill(t.bg)
        .child(sidebar(s, t, k))          // 固定 200
        .child(el().w(1.0).h_full().fill(t.control_off))
        // 内容必须放进“剩余宽度”容器，否则 w_full 会按整窗宽排版。
        .child(col().grow(1.0).h_full().child(content))
}
```

列表 + 详情：

```rust
let content = row()
    .grow(1.0).h_full()
    .child(list_pane)                 // 固定 w(340)
    .child(el().w(1.0).h_full().fill(t.control_off))
    .child(if s.editor.is_some() { editor_pane(s,t,k) } else { detail_pane(s,t,k) });
```

详情/编辑器返回的根节点用 `grow(1.0).h_full().min_h(0.0)`，不要 `w_full()`（`w_full` 在 row 子项里会占满整行宽度并溢出）。

## 侧栏滚动

```rust
let body = col().w_full().gap(4.0)
    .child(text("导航").font(type_::LABEL).color(t.text_secondary));
// ... 导航/分类/标签全部 append 到 body ...
col().w(200.0).h_full().padding(12.0).gap(4.0).fill(t.card)
    .child(brand) // 固定 Logo
    .child(
        body.scroll(ScrollSpec::default())
            .scroll_edge_fade(12.0)
            .grow(1.0).min_h(0.0),
    )
```

标签全部展示，不要 `.take(6)`；标签多时靠滚动。滚动条是 overlay，滚动时出现；`scroll_edge_fade` 给静态提示。

## hover / press / 指针

```rust
row()
    .radius(6.0)
    .fill(if active { t.control_off } else { t.card })
    .hover(t.press)          // 半透明覆盖，选中行也会加深
    .press(t.control_off)    // 按下更深
    .cursor(rune::Cursor::Pointer)
    .on_press(...)
```

不要用 `hover_fill` 覆盖选中底色；用 `hover()` 叠层。kit Button 自带 hover/press，主要是自定义行需要补。

## 长文本截断

```rust
col().w(168.0).gap(2.0)
    .child(text(title).font(type_::BODY).color(t.text).truncate())
    .child(text(sub).font(type_::LABEL).color(t.text_secondary).truncate())
```

固定宽度是关键；只加 `.truncate()` 父级仍会被撑开。侧栏分类/标签同样 `.truncate()`。

## 标签 chip 换行

```rust
for chunk in tags.chunks(5) {
    let mut row_el = row().gap(6.0).center_y();
    for tag in chunk { row_el = row_el.child(chip(tag)); }
    tag_rows = tag_rows.child(row_el);
}
```

不要把所有 chip 塞进一个 `row()`：20 个标签会把 558pt 的详情栏撑到 1300pt+。

## 字段行与徽章

```rust
// 普通值：值 grow(1)，操作按钮靠右
row().w_full().gap(8.0).center_y()
    .child(value.grow(1.0))
    .child(actions)

// 徽章/状态：值不拉伸，中间 spacer，操作靠右
row().w_full().gap(8.0).center_y()
    .child(badge)
    .child(el().grow(1.0))
    .child(actions)
```