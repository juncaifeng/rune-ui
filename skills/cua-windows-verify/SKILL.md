---
name: cua-windows-verify
description: 在真实 Windows 桌面上用 computer-use / cua 验证桌面应用 UI 与交互时使用。覆盖 CI 产物下载安装、PASSWD_DATA_DIR 式隔离数据、按进程绑定窗口、UIA 元素树断言、安全输入框 SendKeys、剪贴板核对、窗口缩放/托盘/关闭、避免误操作用户真实应用，以及网络不稳时的产物下载重试。
---

# Windows 真机验证（computer-use / cua）

面向 Rune / Tauri / Win32 桌面应用。目标是“每个操作都有证据”，而不是只看截图。

## 0. 安全边界

- **不要碰用户真实数据**：应用支持 `PASSWD_DATA_DIR` / `--data-dir` 之类环境变量时，先设临时目录再启动。
- 已登录的真实应用可能和测试应用同名（例如都叫 Passwd）。绑定前枚举进程，别用窗口标题猜。
- 关闭/删除/重置类操作只在临时 vault 里做。
- 测试结束停掉测试进程；若最小化过用户窗口，恢复它。

## 1. 构建与安装

不在本地 cargo build（若项目规定 CI 构建）：

```powershell
gh run list --branch <branch> --limit 1
gh run view <run-id> --json status,conclusion,jobs
gh run download <run-id> -n <installer-artifact> -D $env:TEMP\app-artifact
Start-Process "$env:TEMP\app-artifact\App_x.y.z_setup.exe" -ArgumentList '/S' -Wait
(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\App').DisplayVersion
```

网络差时：
- `gh run download` 失败就重试；
- Release 资产可用 `gh release download`；
- 仍失败再用代理 + `curl -C -` 断点续传，校验字节数与 release 一致再安装。

## 2. 启动与绑定

```powershell
$env:PASSWD_DATA_DIR = "$env:TEMP\opencode\passwd-live"
$p = Start-Process "$env:LOCALAPPDATA\App\App.exe" -PassThru
$p.Id
```

cua 里**按进程名/id 绑定**，不要按窗口标题：

```js
var app = await cua.getApp("passwd-desktop-rune"); // 进程名
// 不要 cua.getApp("Passwd")：可能绑到用户另一个同名应用
```

绑定后先 `getAXState({maxTreeNodes:..., maxTreeDepth:...})`，树太大时限制节点，避免超时。

## 3. 安全输入框

cua 对 secure/密码输入框通常禁用 `setValue`/`typeText`。做法：

```js
// 1) cua 点击输入框（只负责聚焦）
await app.click(passwordFieldIndex);
```

```powershell
# 2) 确认测试窗口在最前，再 SendKeys
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);'
$p = Get-Process -Id <pid>
[W.U]::SetForegroundWindow($p.MainWindowHandle) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
[System.Windows.Forms.SendKeys]::SendWait('Master-Password')
```

然后用 AX `Value:` 或后续解锁结果确认输入生效。多次失败时先检查焦点是否在目标窗口（同名窗口/错误窗口会吃掉按键）。

## 4. 断言与证据

- 每次导航/布局变化后重新 `getAXState()`，不要复用旧元素索引。
- 断言 AX 文本/按钮名，例如 `按钮 已复制 ✓`、`文本 新建条目 · 未保存`。
- 剪切板用 PowerShell 读：

```powershell
Get-Clipboard -Raw
```

- 截图用于布局（截断、溢出、滚动条），AX 用于行为。
- 滚动到视口外的元素不在 AX 树里；先滚到底（点击空白 + `End`，或鼠标滚轮 P/Invoke）再断言。
- hover 验证：把窗口置前，用 `SetCursorPos` 移到目标，再用 `Graphics.CopyFromScreen` 取像素；或截图目测。窗口被其他应用覆盖时，像素读到的是上层窗口。

## 5. 滚动 / 缩放 / 窗口状态

鼠标滚轮（侧栏滚动）：

```powershell
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, int d, System.UIntPtr e);
'@
[W.U]::SetCursorPos(100, 400)
[W.U]::mouse_event(0x0800, 0, 0, -720, [System.UIntPtr]::Zero)
```

窗口尺寸：

```powershell
Add-Type -Namespace W -Name U -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int hh, uint f);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
public struct RECT { public int L,T,R,B; }
'@
[W.U]::SetWindowPos($p.MainWindowHandle, [IntPtr]::Zero, 80, 80, 884, 441, 0x0040)
```

验证最小化/关闭：

```powershell
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h); [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);'
[W.U]::IsIconic($p.MainWindowHandle)
[W.U]::IsWindowVisible($p.MainWindowHandle)
```

恢复被最小化/隐藏的测试窗口用 `ShowWindow(h, 9)`。

## 6. 常见坑

- `getApp("Passwd")` 绑错同名应用：用进程名，并先 `Get-Process | Where ProcessName -match ...`。
- cua 点击按屏幕坐标时，其他窗口覆盖会点到别的应用；先 `SetForegroundWindow`/`ShowWindow`，或只用元素索引（UIA Invoke）。
- 自绘窗口按钮（minimize/maximize/close）在双显卡 Rune 上可能触发 `the GPU driving the primary display`；优先系统标题栏。
- `setValue` 对 TextArea/secure 字段不一定触发真实输入；secure 用 SendKeys，普通文本可用 setValue 后读 AX 校验。
- 元素索引在弹层/布局变化后失效；每次重新取树。
- 异步后台任务刷新详情时，操作后等 600–1500ms 再断言。
- 截图成功不等于操作成功：必须配 AX/剪贴板/进程状态证据。