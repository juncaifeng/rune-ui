# `||保护内容||` 备注

与 Tauri 版一致：整个备注随 vault 加密；`||...||` 是展示级脱敏，默认只显示圆点，点开才显示明文。不是逐段加密。

## 切分

```rust
fn split_protected(text: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        if let Some(start) = rest.find("||") {
            let after = &rest[start + 2..];
            if let Some(end) = after.find("||") {
                if start > 0 { out.push((true, rest[..start].to_string())); }
                out.push((false, after[..end].to_string()));
                rest = &after[end + 2..];
                continue;
            }
        }
        if !rest.is_empty() { out.push((true, rest.to_string())); }
        break;
    }
    out
}
```

## 渲染

Markdown 片段照常 `Markdown::new(...).selectable(true).wrap_anywhere(true)`；保护片段用上面的 `v2_protected_note`。

State 加 `note_revealed: HashSet<usize>`；`select`/`lock` 清空。分段序号每帧稳定，切换显示/隐藏即可。

## 工具栏

`🛡` 按钮包裹选区：`insert_note_snippet("||","||")`；插入后光标放结束标记前，用户接着输入就在保护块内。