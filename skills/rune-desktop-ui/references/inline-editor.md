# 内联编辑器

目标：编辑/新建不跳页，左/中栏保持，右栏切换编辑器。

## list_page

```rust
// 不要 if s.editor.is_some() { return editor_pane(...) }
let content = row()
    .grow(1.0).h_full()
    .child(list_pane)
    .child(el().w(1.0).h_full().fill(t.control_off))
    .child(if s.editor.is_some() { editor_pane(s,t,k) } else { detail_pane(s,t,k) });
```

## 新建草稿行

`start_new_item` 只设置 `editor = Some(EditorState::new())`；列表渲染时：

```rust
let draft = s.editor.as_ref().filter(|e| e.id.is_none());
if let Some(draft) = draft {
    let title = draft.title.text.trim();
    list = list.child(
        row().key("item-draft").h(56.0).px(12.0).gap(12.0).center_y().radius(8.0)
            .fill(t.control_off)
            .child(icon_plus)
            .child(col().w_full().gap(2.0).child(title).child("新建条目 · 未保存"))
            .child(text("编辑中").color(accent)),
    );
}
```

保存后 `save_editor` 清空 editor 并刷新列表；取消 `editor = None`，草稿行自然消失，不产生空条目。

## 固定头部

```rust
let header = row().w_full().px(24.0).py(14.0).gap(10.0).center_y().fill(t.card)
    .child(text("编辑条目").font(type_::TITLE).color(t.text))
    .child(text("带 * 为必填").font(type_::LABEL).color(t.text_secondary))
    .child(el().grow(1.0))
    .child(Button::new("保存").variant(ButtonVariant::Submit)
        .on_press(|s: &mut State| s.save_editor()).build(k).key("editor-save"))
    .child(Button::new("取消").variant(ButtonVariant::Outline)
        .on_press(|s: &mut State| s.editor = None).build(k).key("editor-cancel"));

col().key("editor-pane").grow(1.0).h_full().min_h(0.0).fill(t.card)
    .child(header)
    .child(el().w_full().h(1.0).fill(t.control_off))
    .child(form.scroll(ScrollSpec::default()).grow(1.0).min_h(0.0))
```

保存/取消必须在滚动区之外，否则表单一长就找不到；窗口缩到 884×441 仍应可见。

## 必填标识

- `Field::new().label("标题 *")`
- 动态字段：`if def.required { label.push_str(" *") }`
- 顶部固定提示「带 * 为必填」。

## 备注字段

`Field` 的 control 放 `col()`：工具栏 + TextArea（8 行、`width(None)` 整宽、`rows(8)`）。