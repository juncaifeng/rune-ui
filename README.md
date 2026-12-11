# rune-ui

Rune 桌面应用的**可复用 UI 模式 + 真机验证 skills**独立仓库。

## 内容

- `skills/`：OpenCode skills 源文件（`rune-desktop-ui`、`cua-windows-verify`）。
- `components/`：按主题拆分的组件片段/说明，供新项目复制。
- `components/snippets/components.rs`：可复制的 Rust helper（时间、字段、复制反馈、保护块、Markdown 工具栏）。
- `scripts/install-skills.ps1`：安装 skills 到当前用户的 OpenCode 配置目录。

## Rune 兼容版本

```
rune = { git = "https://github.com/anomalyco/rune", rev = "618e6a19ff8af8ddd22d834013d78a833730dde8" }
rune-kit 同 rev
```

跨 rev 的 `El` / `Kit` 类型不兼容；复用前先对齐 pin。

## 安装 skills

```powershell
pwsh -File .\scripts\install-skills.ps1
```

默认目标 `$env:USERPROFILE\.config\opencode\skills`，同名 skill 会被覆盖。

## 组件库路线

1. **现在**：`components/` + skill 的 `references/*.rs` 作为可复制组件源。
2. **下一步**：抽 `crates/rune-ui-kit`：`layout` / `field` / `copy` / `notes` / `truncate`。
3. **跨项目**：git 依赖并锁同一个 Rune rev。
4. **暂不发布 crates.io**：Rune 是 git 依赖，crates.io 不接受 git 依赖。

## 原则

- 组件不持有业务 `State`，动作通过闭包/泛型注入；主题/Kit 由调用方传入。
- 可点击行必须有 hover / press / 手型；长文本固定宽度 + 截断。
- 不自绘窗口三键：Rune 在部分双显卡 Windows 上会触发 GPU surface 错误。
- 交互验证以 AX / 剪贴板 / 进程状态为证据，使用 `cua-windows-verify`。