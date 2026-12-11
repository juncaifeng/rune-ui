# 顶部窗口栏

目标：Logo 在左，右上角只有「锁定」；最小化/最大化/关闭用系统标题栏，不重复。

```rust
pub fn window_bar(_s: &State, t: Theme, k: &Kit) -> El {
    row().w_full().h(44.0).px(16.0).gap(6.0).center_y().fill(t.card)
        .child(el().size(22.0,22.0).radius(6.0).fill(tok::accent(0,false))
            .child(col().w_full().h_full().center()
                .child(text("P").font(type_::LABEL).color(t.text))))
        .child(text("Passwd").font(type_::LABEL).color(t.text_secondary))
        .child(el().grow(1.0))
        .child(Button::new("锁定").size(ButtonSize::Small).variant(ButtonVariant::Ghost)
            .on_press(|s: &mut State| s.lock()).build(k).key("win-lock"))
}
```

在主 view 里只在解锁后加：

```rust
let body = if s.unlocked {
    col().w_full().h_full().fill(t.bg)
        .child(pages::window_bar(s,t,&k))
        .child(el().w_full().h(1.0).fill(t.control_off))
        .child(col().grow(1.0).min_h(0.0).child(body))
} else { body };
```

## 不要自绘 — □ ✕

Rune 自绘窗口操作在部分双显卡 Windows 机器上会触发：

```
rune: GPU "NVIDIA ..." (wgpu; Dx12, DiscreteGpu): the GPU driving the primary display
```

窗口直接变成错误控制台。系统标题栏的最小化/最大化/关闭稳定；把锁定放应用顶栏，不要重复系统键。如果必须自绘完整标题栏，需要先在目标机器验证 maximize/restore/close 与拖拽，并处理窗口装饰/缩放。