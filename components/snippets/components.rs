# 可复制的 Rust 片段（按项目类型自行替换 State）

## 时间显示

```rust
fn fmt_time(ts: i64) -> String {
    if ts <= 0 { return "未知".into(); }
    let ms = if ts > 1_000_000_000_000 { ts } else { ts * 1000 };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64).unwrap_or(ms);
    const DAY: i64 = 86_400_000;
    let diff = (now - ms).max(0);
    if diff < DAY { "今天".into() }
    else if diff < 2 * DAY { "昨天".into() }
    else if diff < 7 * DAY { format!("{} 天前", diff / DAY) }
    else { let (y,m,d) = civil_from_days(ms.div_euclid(DAY)); format!("{y}年{m}月{d}日") }
}

fn civil_from_days(z: i64) -> (i64,u32,u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe/1460 + doe/36_524 - doe/146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365*yoe + yoe/4 - yoe/100);
    let mp = (5*doy + 2)/153;
    let d = doy - (153*mp+2)/5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}
```

## 复制按钮：自身反馈

State 里加 `copied_key: Option<String>`；`select`/`lock` 时置 `None`。

```rust
fn copy_btn(s: &State, value: String, key: String, k: &Kit) -> El {
    let copied = s.copied_key.as_deref() == Some(key.as_str());
    let key_set = key.clone();
    Button::new(if copied { "已复制 ✓" } else { "复制" })
        .size(ButtonSize::Small)
        .variant(if copied { ButtonVariant::Submit } else { ButtonVariant::Ghost })
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            if value.is_empty() { s.status = "没有内容可复制".into(); return; }
            tx.copy(value.clone());
            s.status = "已复制到剪贴板".into();
            s.copied_key = Some(key_set.clone());
        })
        .build(k).key(key)
}
```

密码用 `tx.copy_secret(p, Duration::from_secs(30))`；label 变 `复制密码 → 复制密码 ✓`。

## 字段行

```rust
fn field_row(label: &str, value: El, actions: Vec<El>, t: Theme) -> El {
    let actions = actions.into_iter().fold(row().gap(2.0), |r,e| r.child(e));
    col().w_full().gap(3.0)
        .child(text(label).font(type_::LABEL).color(t.text_secondary))
        .child(row().w_full().gap(8.0).center_y().child(value.grow(1.0)).child(actions))
}

fn field_inline(label: &str, value: El, actions: Vec<El>, t: Theme) -> El {
    let actions = actions.into_iter().fold(row().gap(2.0), |r,e| r.child(e));
    col().w_full().gap(3.0)
        .child(text(label).font(type_::LABEL).color(t.text_secondary))
        .child(row().w_full().gap(8.0).center_y()
            .child(value).child(el().grow(1.0)).child(actions))
}
```

## 受保护文本（显示 / 隐藏 / 复制）

```rust
let masked = "•".repeat(content.chars().count().clamp(6, 16));
let shown = if revealed { content.to_string() } else { masked };
row().w_full().px(8.0).py(3.0).radius(6.0).gap(6.0).center_y()
    .fill(t.control_off)
    .child(text("🛡").font(type_::LABEL).color(tok::accent(0, false)))
    .child(text(shown).font(type_::BODY)
        .color(if revealed { t.text } else { t.text_secondary })
        .wrap_anywhere().selectable(revealed).grow(1.0))
    .child(Button::new(if revealed { "隐藏" } else { "显示" })
        .size(ButtonSize::Small).variant(ButtonVariant::Ghost)
        .on_press(move |s: &mut State| s.toggle_note_reveal(i))
        .build(k))
    .child(copy_btn(s, content.to_string(), format!("copy-prot-{i}"), k))
```

## Markdown 工具栏

```rust
for (label, before, after) in [
    ("B","**","**"), ("I","*","*"), ("</>","`","`"),
    ("H1","# ",""), ("H2","## ",""), ("•","- ",""),
    ("❝","> ",""), ("🛡","||","||"),
] {
    tools = tools.child(Button::new(label)
        .size(ButtonSize::Small).variant(ButtonVariant::Ghost)
        .on_press(move |s: &mut State| s.insert_note_snippet(before, after))
        .build(k));
}
```

插入后把光标放回结束标记前，点 🛡 直接输入才会落在保护块内：

```rust
edit.notes.insert(&text);
if !after.is_empty() {
    let caret = edit.notes.range().0;
    edit.notes.set_caret(caret.saturating_sub(after.len()));
}
```