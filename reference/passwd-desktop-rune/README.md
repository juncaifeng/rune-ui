# apps/desktop-rune

用 [Rune](https://github.com/anomalyco/rune)（GPU 渲染的 Rust UI 框架）实现的 Passwd 桌面客户端，
功能对齐 Tauri 版 `apps/desktop`，复用 `crates/passwd-core` 的全部加密与存储逻辑。

- 独立 workspace：不并入 paswd 根 workspace，避免 Rune 的 `[patch.crates-io]`
  影响现有 Tauri 客户端。
- 复用 `passwd-core`：与 Tauri 版共享 vault 格式，可直接打开同一个 `vault.db`。
- 支持 `--native-messaging` stdio 模式，供浏览器扩展调用。
- `rust-toolchain.toml` 固定 Rune 要求的 `1.99.1`。

## 功能

| 模块 | 内容 |
|---|---|
| 初始化 / 解锁 | 主密码 + BIP39 助记词展示，抄写后可点「我已抄好，进入密码库」；密码或助记词解锁；云端恢复 |
| 条目 | 三栏列表（中间栏 340pt、状态独立一行）、搜索、分类/标签过滤、详情解密、右键菜单（查看/编辑/删除，行尾「⋯」与 Shift+F10 同样可打开）、增删改；编辑/新建不换页，右侧当前栏位切换编辑器，新建先在中栏生成「未保存」草稿行，取消即丢弃 |
| 编辑 | 固定头部：左上「编辑条目 / 新建条目」+「带 * 为必填」，右上「保存」（主色）与「取消」（描边）始终可见；表单独立滚动；备注带完整 Markdown 工具栏（B/I/代码/H1/H2/列表/引用/🛡保护）；标题与类型必填字段带 * 标识 |
| 详情 | 与 Tauri 桌面端一致的卡片式布局（标签 chip 每行 5 个自动换行，不会把详情撑出窗口）：顶部图标 + 标题 + 类型/域名副标题 + 收藏☆ + 「复制 API Key/密码」「编辑」「在浏览器中打开」；分区展示字段（标签在上、值在下，右侧复制/显示/打开）；标签可添加/删除；备注 Markdown 渲染 + B/I/代码/H1/H2/列表/引用/🛡保护工具栏 + 快速追加（Enter 提交）；复制按钮点击后自身变为「已复制 ✓」并转为强调色；长标题/用户名在列表内省略号截断，服务商徽章只占内容宽度；`||保护||` 默认只显示圆点，点「显示」才展开、可直接复制；底部元数据（创建/最后修改）与删除 |
| 自定义类型 | 类型选择器；编辑器按 `custom_types.field_defs` 渲染动态字段；保存写 `type_id` + `custom_fields`（`api_key` 双写固定列）；详情页按 field_defs 展示，`protected` 字段脱敏 |
| 类型编辑器 | 增删字段、改 key/label、循环切换字段类型（TEXT/PASSWORD/SECRET/URL/MULTISELECT/BOOLEAN）、必填开关、明文/脱敏开关 |
| TOTP | 进入页面自动加载列表与实时验证码（添加/导入/删除后自动重算）、添加/删除、`otpauth://` URI 导入 |
| 安全审计 | 评分、弱密码、重复密码、过期密码、未启用 MFA、主密码强度 |
| 设置 | 改主密码、防护开关、失焦锁定、同步配置（Gitee/坚果云）测试与执行、诊断、关闭行为、重置、Native Messaging 注册 |
| 分类树 | 增删、层级缩进、过滤、自定义分类拖拽排序（同级换位，写回 `sort_order`）；侧栏整体可滚动，标签再多也不会顶出窗口 |
| 笔记 | 编辑用多行 TextArea（8 行、整宽）；详情按 Markdown 渲染并可拖选复制；`||文字||` 为保护块（默认圆点，点开显示，可复制明文）；详情页内嵌快速追加框（3 行）+ Markdown 工具栏（含 🛡），追加自动带「刚刚」时间戳 |
| 列表图标 | 站点真实 favicon：解析首页 `<link rel="icon">` → `/favicon.ico`，支持 PNG/ICO（含内嵌 PNG、24/32 位 BMP），缓存到 `<vault>/favicons/<host>.bin`；失败回落首字母色块 |
| 命令面板 | `Ctrl/Cmd+K` 打开：搜索条目（标题/用户名/网址/标签）+ 常用动作（新建/生成器/TOTP/审计/设置/锁定）；`↑↓` 选择、`Enter` 执行、`Esc` 关闭；顶栏「⌘K 搜索」入口 |
| 密码生成器 | 随机密码（8–64 位，大小写/数字/符号，可排除 `Il1O0o`）与 BIP39 口令短语（3–10 词）；实时熵/强度、30 秒自动清空复制、一键用于新条目；编辑器密码字段旁可生成 |
| 自动锁定 | 设置页「失焦锁定」：离开窗口立即清空内存密钥（默认关闭，持久化到 `lock_on_blur.txt`） |
| 快捷键 | `Ctrl+K` 命令面板、`Ctrl+F` 聚焦搜索、`Ctrl+N` 新建条目、`Ctrl+L` 立即锁定 |
| 桌面集成 | 固定顶栏：左侧 Logo + Passwd，右上角锁定（最小化/最大化/关闭沿用系统标题栏，已移除重复的自绘窗口键）；托盘（显示/锁定/退出）、关闭行为 `tray`/`exit`/`ask`（确认层）、外部改动监听；导航/分类/标签/条目行均有 hover 灰底、按下反馈和手型指针 |

## v0.3.0 产品与发布说明

- 规划与竞品对照：`docs/product/2026-12-12-v0.3.0.md`
- 发布说明：`docs/product/2026-12-12-v0.3.0-release-notes.md`
- CI：run `48844074227`（11/11，含 passwd-core 85 个测试）；rune-ui 快照仓库 run `48837852270`（3/3）
- 安装包：`Passwd_0.3.0_x64_setup.exe`，15,766,098 字节

## 可复刻参考仓库

本目录的完整实现已快照到 <https://github.com/juncaifeng/rune-ui>：

- `reference/passwd-desktop-rune/`：与本目录一致的源码 + `Cargo.lock`（Rune 快照仓库）
- `vendor/passwd-core/`：纯 Rust 核心，使快照脱离本仓库也能编译
- 该仓库 CI 在 `windows-latest` 上独立执行 `cargo check` / `cargo test` / headless 截图 + 元素树断言

## 构建与验证

**禁止本地构建**：所有编译、链接、冒烟、打包、发布都在 GitHub Actions 完成。

```sh
gh workflow run "Rune Desktop Check" --ref feat/rune-desktop
gh run watch
```

`.github/workflows/rune-desktop-check.yml` 的 job：

- `lock-refresh` / `lock-check`：解析并校验 `Cargo.lock`（CI 产出 lock artifact）
- `check-linux` / `check-windows`：`cargo check --locked`；Windows 上额外跑 `cargo test --locked`
- `build-linux` / `build-windows`：真实链接
- `smoke-linux` / `smoke-windows`：headless 截图（主界面 + totp/audit/settings/types/restore/editor）
- `interactions-windows`：用 Rune `--script` 在虚拟时钟里注入真实输入——
  拖拽自定义分类（重启后断言顺序）、右键菜单（查看/编辑/删除，元素树断言编辑器打开）、
  `close_request` 触发 ask 确认层（元素树断言），以及 `devtool fetch-favicon github.com`
  真实联网抓取并渲染站点图标
- `package-windows`：release 构建 + NSIS 安装包，发布到 `dev-rune` Release

单元测试覆盖：

- 编辑器映射：login 固定列、类型化条目的 `type_id` + `custom_fields`、`api_key` 双写、空值不落库、
  从 `Item` 回填动态字段（缺失时回落固定列）。
- favicon：host 归一化、`<link rel=icon>` 解析与相对/协议相对 URL、PNG 解码与非法字节拒绝。
- 分类拖拽：只在同级（同 parent）非系统分类之间换位；`reorder_categories` 的 `sort_order`
  持久化（临时 vault 里建 A/B 后反序，再读出验证）。

安装包：<https://github.com/juncaifeng/passwd/releases/tag/dev-rune>

## 冒烟用环境变量（非产品功能）

| 变量 | 作用 |
|---|---|
| `PASSWD_DATA_DIR` | 指定 vault 目录 |
| `PASSWD_MASTER_PASSWORD` | headless 解锁用的主密码 |
| `PASSWD_SYNC_LOAD=1` | 初始化时同步解锁（截图确定性） |
| `PASSWD_SELECT_FIRST=1` | 自动选中第一条 |
| `PASSWD_SELECT_TITLE=<标题片段>` | 按标题选中条目 |
| `PASSWD_SNAP_PAGE=<page>` | 逐页截图：`totp`/`audit`/`settings`/`types`/`restore`/`editor`/`generator` |
| `PASSWD_OPEN_PALETTE=1` | 启动后直接打开命令面板（截图/自动化） |
| `PASSWD_GEN_PHRASE=1` | 生成器页截图用口令短语模式 |
| `PASSWD_HEADLESS=1` | 走 `rune::run`，不建托盘 |

`src/bin/devtool.rs` 是 CI 工具：`init`、`add`（用户名/备注/网址）、`add-typed`（写 `type_id` + `custom_fields`）、
`seed-favicon` / `fetch-favicon`（缓存或联网抓取图标）、`set-close`（关闭行为）、
`write-interaction`（生成 drag/menu/edit/delete/ask 脚本）、`order` / `titles`（断言分类顺序与条目列表）。

## 真实桌面验证（opencode computer-use）

除 headless CI 外，发布包在真实 Windows 上用 opencode computer-use 跑过：

- 首启创建密码库 → 助记词页「我已抄好，进入密码库」→ 主界面
- 主密码解锁、助记词解锁、锁定
- 新建登录条目（https://github.com）→ 在线抓取并显示真实 favicon，重启后仍从缓存显示
- 新建 API Token 条目（动态字段）、详情按 field_defs 展示
- 自定义分类真实鼠标拖拽排序，重启后顺序保持
- 安全审计「重新审计」生成报告（100 / excellent）
- TOTP 添加条目并生成 6 位验证码
- 自定义类型编辑器：字段 key/label、SECRET / 必填 / 脱敏 控件保存后回显
- 关闭窗口触发 ask 确认层，点「取消」返回
- 条目行尾「⋯」打开菜单，执行查看详情 / 编辑 / 删除
- 条目编辑保存：列表标题立即更新（详情同步刷新）
- 详情「复制」：网址、用户名、备注分别写入系统剪贴板（`Get-Clipboard` 逐项核对）
- 详情「复制密码」：剪贴板得到真实密码，状态提示「30 秒后自动清空剪贴板」
- 详情「打开链接」：状态显示「已在浏览器打开 …」，默认浏览器实际打开页面
- 详情正文拖选后 Ctrl+C：剪贴板得到选中的用户名（`.selectable(true)` 生效）
- 备注编辑器为多行 TextArea（AX 高度 145pt），输入 5 行 Markdown 保存后详情渲染出标题、列表、粗体与可点击链接
- 三栏中间栏加宽到 340pt，搜索/新建/重读与状态分两行，长状态自动换行，不再被裁掉
- 详情页重做后实测：顶部图标/标题/域名副标题、☆→★ 收藏、复制密码（30 秒清空）、编辑、在浏览器中打开
- 标签区输入「验收」Enter 后生成 chip，列表行与左侧标签栏同步出现；× 可移除
- 备注工具栏点 B 在快速追加框插入 `****`；输入文字点「追加」后正文出现「刚刚 备注内容」
- 元数据行显示「创建于 今天 · 最后修改 今天」，登录/API Token 两种详情均走同一套布局
- 备注 `||保护||`：追加后默认显示 🛡 + 圆点，点「显示」展开明文，点「隐藏」恢复；复制按钮可取明文；重新选中条目后自动回到隐藏状态
- 工具栏 🛡 按钮把选中文字包成 `||...||`（无选区时插入一对标记，光标停在结束标记前）
- 侧栏 20 个标签时整体可滚动：滚轮滚到底能看到 t20 与「锁定」，顶部/底部有渐隐提示
- 导航/分类/标签/条目行悬停：像素从 `252,252,252` 变为 `239,239,239`（0.1.9），0.1.11 进一步增强到 `t.press` 灰底；按下更深并有手型指针
- 详情 20 个标签 chip 按 5 个一行换成 4 行，详情栏保持 558pt，不再横向溢出
- 编辑/新建不再换页：左侧导航与中栏保持，右侧 558pt 栏位切换编辑器；「保存」在 x=974、「取消」在 x=1034，窗口缩到 884×441 仍可见
- 新建时中栏出现「新建条目 · 未保存 / 编辑中」草稿行；点「取消」后草稿行消失、回到 T2 详情
- 标题显示「标题 *」、顶部「带 * 为必填」；编辑器备注带 B/I/代码/H1/H2/列表/引用/🛡 工具栏
- 复制反馈：点「复制密码」后按钮文字变「已复制 ✓」、底色转主色（真机 AX 已断言）；再次选中条目后恢复
- 列表标题列固定 168pt 并 `truncate()`，长标题显示省略号；服务商徽章不再被拉伸成整行
- 长文本：列表标题/用户名单行省略号截断；服务商徽章不再拉成整行灰条
- 顶栏锁定按钮位于窗口右上角（x=940,y=41），始终可见；最小化/最大化/关闭沿用系统标题栏（Rune 自绘这些操作在双显卡机器上会触发 GPU surface 错误）
- 分类过滤（点击分类）与删除（行尾 ×）；删除当前过滤的分类后过滤自动清除
- TOTP 删除、自定义类型删除
- 修改主密码：改完后锁定，用新密码解锁成功
- 防护开关：已启用 ↔ 已关闭
- 刷新诊断：显示 vault 路径、大小、条目/分类数、未同步操作、类型数
- 同步测试：无凭据时返回 `authentication failed`（证明请求发出；真实同步成功需用户凭据）
- 重置：二次确认；点「取消」保留数据；点「确认删除」清空并回到初始化（状态「密码库已重置」）
- 0.3.0：`Ctrl+K` 真机打开命令面板（`palette-overlay` 1100×700，焦点落在「搜索条目…」）；输入 `Radeon` 过滤到 1 项，Enter 打开详情（复制密码 / 编辑 / 在浏览器中打开）
- 0.3.0：生成器真机生成 `@S9dz[fP?9tFnAue9q&T`，点「重新生成」变为 `6Hb3m}2MG#[b6$=[7.!s`；点「复制」按钮自身变「已复制 ✓」，`Get-Clipboard` 返回同一字符串；口令短语 6 词 `Envelope-Risk-Envelope-Fence-Pilot-Timber`（强 · 66 bit）
- 0.3.0：设置「失焦锁定」开启后按钮变「已开启」、`lock_on_blur.txt` 写入 `1`；关闭后写入 `0`
- 0.3.0：点击顶栏「锁定」立即回到解锁页
- 关闭行为「直接退出」：关窗后进程退出
- 关闭行为设为「最小化到托盘」后关窗：进程存活、Passwd 窗口隐藏（Win32 visible=False）
- Native Messaging stdio 实测：handshake → unlock（拿到 session_token）→
  list_passwords（URL 匹配到条目）→ get_password → lock

## 已知限制

- favicon 只识别站点的 `<link rel=icon>` 与 `/favicon.ico`；SVG/AVIF 图标不解码，回落首字母。
- 拖拽排序只在同级分类之间换位，不支持拖入/拖出父级（改父级请在分类编辑里改）。
- 点击/右键/拖拽/关闭请求已由 `interactions-windows` 的 `--script` 与真实桌面 computer-use 双重验证；
  Native Messaging 与关闭到托盘已用真实进程/窗口验证。
- 托盘图标本身的点击（显示/锁定/退出菜单）无法由 computer-use 在 Windows 上驱动
  （不支持全局指针），需要手动点一次；其关闭到托盘的行为已经验证。
- 云同步真正成功（坚果云/Gitee）需要用户自己的账号与应用密码，自动化只验证了
  「无凭据时报错」和配置持久化；完整同步需用户手动测一次。
