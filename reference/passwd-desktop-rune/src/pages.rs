//! 页面：初始化、解锁、列表/详情、条目编辑器。
use rune::tok::{self, type_, Theme};
use rune::{Color, El, PointerPress, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonSize, ButtonVariant, Field, Kit, Markdown, TextArea, TextInput};

use passwd_core::storage::item_repo::Item;

use crate::state::{Page, State};

pub fn sidebar(s: &State, t: Theme, k: &Kit) -> El {
    let brand = row()
        .h(40.0)
        .gap(8.0)
        .center_y()
        .child(el().size(22.0, 22.0).radius(6.0).fill(tok::accent(0, false)))
        .child(text("Passwd").font(type_::BODY).color(t.text));

    // 导航、分类、标签全部放进可滚动区域：窗口矮时标签再多也不会被裁掉。
    let mut body = col()
        .w_full()
        .gap(4.0)
        .child(text("导航").font(type_::LABEL).color(t.text_secondary));
    for (label, page) in [
        ("全部条目", Page::List),
        ("生成器", Page::Generator),
        ("TOTP", Page::Totp),
        ("安全审计", Page::Audit),
        ("设置", Page::Settings),
        ("自定义类型", Page::Types),
        ("从云端恢复", Page::Restore),
    ] {
        body = body.child(nav_row(label, s.page == page, page, t));
    }
    body = body.child(el().w_full().h(1.0).fill(t.control_off));
    if !s.categories.is_empty() {
        body = body.child(text("分类").font(type_::LABEL).color(t.text_secondary));
        for cat in &s.categories {
            let id = cat.id.clone();
            let drag_id = cat.id.clone();
            let active = s.category_filter.as_deref() == Some(cat.id.as_str());
            let dragging = s.cat_drag.as_ref().map(|d| d.id == cat.id).unwrap_or(false);
            let indent = if cat.parent_id.is_some() { 20.0 } else { 8.0 };
            let mut row_el = row()
                .key(format!("cat-{}", cat.id))
                .h(26.0)
                .px(indent)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(if active || dragging { t.control_off } else { t.card })
                .hover(t.press)
                .press(t.control_off)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    s.category_filter = if s.category_filter.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    }
                });
            // 系统分类不可重排/删除；自定义分类可拖拽换位、可删除。
            if !cat.is_system {
                row_el = row_el.on_drag(move |s: &mut State, d: &mut rune::Drag, _tx: &mut Tx| {
                    match d.phase {
                        rune::Phase::Down => s.begin_cat_drag(drag_id.clone()),
                        rune::Phase::Move => s.drag_cat(d.dy),
                        rune::Phase::Up => s.end_cat_drag(d.cancelled()),
                    }
                });
            }
            let mut row_el = row_el.child(
                text(cat.name.as_str())
                    .font(type_::LABEL)
                    .color(t.text)
                    .truncate()
                    .grow(1.0),
            );
            if !cat.is_system {
                let del_id = cat.id.clone();
                row_el = row_el.child(
                    Button::new("×")
                        .on_press(move |s: &mut State| s.delete_category(del_id.clone()))
                        .build(k)
                        .key(format!("cat-del-{}", cat.id)),
                );
            }
            body = body.child(row_el);
        }
        body = body.child(
            row()
                .gap(6.0)
                .child(
                    TextInput::new(&s.new_category_edit)
                        .width(Some(118.0))
                        .placeholder("新分类")
                        .on_edit(|s: &mut State| &mut s.new_category_edit)
                        .build(k),
                )
                .child(Button::new("添加").on_press(|s: &mut State| s.add_category()).build(k)),
        );
    }
    if !s.tags.is_empty() {
        body = body.child(text("标签").font(type_::LABEL).color(t.text_secondary));
        for tag in &s.tags {
            let active = s.tag_filter.as_deref() == Some(tag.as_str());
            body = body.child(tag_row(tag, active, t));
        }
    }
    col()
        .w(200.0)
        .h_full()
        .padding(12.0)
        .gap(4.0)
        .fill(t.card)
        .child(brand)
        .child(
            body.scroll(ScrollSpec::default())
                .scroll_edge_fade(12.0)
                .grow(1.0)
                .min_h(0.0),
        )
}
fn nav_row(label: &str, active: bool, page: Page, t: Theme) -> El {
    row()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(if active { t.control_off } else { t.card })
        .hover(t.press)
        .press(t.control_off)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| {
            s.page = page;
            // TOTP 页进入即加载列表并生成验证码，不用先点「刷新」。
            if page == Page::Totp {
                s.load_totp();
            }
        })
        .child(text(label).font(type_::LABEL).color(t.text))
}

fn tag_row(tag: &str, active: bool, t: Theme) -> El {
    let tag_owned = tag.to_string();
    row()
        .h(26.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .fill(if active { t.control_off } else { t.card })
        .hover(t.press)
        .press(t.control_off)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| {
            s.tag_filter = if s.tag_filter.as_deref() == Some(tag_owned.as_str()) {
                None
            } else {
                Some(tag_owned.clone())
            }
        })
        .child(
            text(tag)
                .font(type_::LABEL)
                .color(tok::accent(0, false))
                .truncate(),
        )
}

pub fn page_frame(s: &State, content: El, t: Theme, k: &Kit) -> El {
    row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(sidebar(s, t, k))
        .child(el().w(1.0).h_full().fill(t.control_off))
        // 内容放进「剩余宽度」容器：直接放 w_full 的页面会按整窗宽度排版，
        // 右侧按钮（如审计页的「重新审计」）会被推出窗口。
        .child(col().grow(1.0).h_full().child(content))
}

/// 初始化：创建密码库（主密码 + 确认），成功后展示助记词。
pub fn setup_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut card = col()
        .w(420.0)
        .padding(32.0)
        .gap(14.0)
        .radius(12.0)
        .fill(t.card)
        .child(
            col()
                .center()
                .gap(8.0)
                .child(el().size(52.0, 52.0).radius(13.0).fill(tok::accent(0, false)))
                .child(text("创建 Passwd 密码库").font(type_::TITLE).color(t.text))
                .child(
                    text("主密码只保存在你的记忆里，忘记后可用恢复助记词解锁")
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
        );
    if let Some(mnemonic) = &s.new_mnemonic {
        card = card
            .child(
                text("恢复助记词（请离线抄写，勿截图）")
                    .font(type_::LABEL)
                    .color(t.text_secondary),
            )
            .child(
                el()
                    .w_full()
                    .padding(12.0)
                    .radius(8.0)
                    .fill(t.control_off)
                    .child(text(mnemonic.as_str()).font(type_::BODY).color(t.text)),
            )
            .child(
                Button::new("我已抄好，进入密码库")
                    .on_press(|s: &mut State| s.finish_setup())
                    .build(k)
                    .key("setup-continue"),
            );
    } else {
        card = card
            .child(
                Field::new()
                    .label("主密码（至少 8 位）")
                    .control(
                        TextInput::new(&s.setup_password_edit)
                            .secure()
                            .placeholder("主密码")
                            .on_edit(|s: &mut State| &mut s.setup_password_edit)
                            .build(k)
                            .key("setup-password"),
                    )
                    .build(k),
            )
            .child(
                Field::new()
                    .label("确认主密码")
                    .control(
                        TextInput::new(&s.setup_confirm_edit)
                            .secure()
                            .placeholder("再次输入")
                            .on_edit(|s: &mut State| &mut s.setup_confirm_edit)
                            .build(k)
                            .key("setup-confirm"),
                    )
                    .build(k),
            )
            .child(
                Button::new("创建密码库")
                    .on_press(|s: &mut State| s.create_vault())
                    .build(k)
                    .key("setup-create"),
            );
    }
    card = card.child(text(s.status.as_str()).font(type_::LABEL).color(t.text_secondary));
    col().w_full().h_full().center().fill(t.bg).child(card)
}

/// 解锁：主密码 / 恢复助记词。
pub fn unlock_page(s: &State, t: Theme, k: &Kit) -> El {
    let mut card = col()
        .w(380.0)
        .padding(32.0)
        .gap(14.0)
        .radius(12.0)
        .fill(t.card)
        .child(
            col()
                .center()
                .gap(8.0)
                .child(el().size(52.0, 52.0).radius(13.0).fill(tok::accent(0, false)))
                .child(text("Passwd").font(type_::TITLE).color(t.text))
                .child(
                    text(if s.use_mnemonic { "使用恢复助记词解锁" } else { "本地优先的密码管理器" })
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
        );
    if s.use_mnemonic {
        card = card.child(
            TextInput::new(&s.mnemonic_edit)
                .placeholder("12/24 个单词")
                .on_edit(|s: &mut State| &mut s.mnemonic_edit)
                .on_submit(|s: &mut State, _tx: &mut Tx| s.unlock())
                .build(k),
        );
    } else {
        card = card.child(
            TextInput::new(&s.password_edit)
                .secure()
                .placeholder("主密码")
                .on_edit(|s: &mut State| &mut s.password_edit)
                .on_submit(|s: &mut State, _tx: &mut Tx| s.unlock())
                .build(k),
        );
    }
    card = card
        .child(
            Button::new(if s.busy { "解锁中…" } else { "解锁" })
                .on_press(|s: &mut State| s.unlock())
                .build(k),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new(if s.use_mnemonic { "改用主密码" } else { "用助记词解锁" })
                        .on_press(|s: &mut State| s.use_mnemonic = !s.use_mnemonic)
                        .build(k),
                )
                .child(
                    Button::new("从云端恢复")
                        .on_press(|s: &mut State| s.page = Page::Restore)
                        .build(k),
                ),
        )
        .child(text(s.status.as_str()).font(type_::LABEL).color(t.text_secondary));
    col().w_full().h_full().center().fill(t.bg).child(card)
}

fn visible_items(s: &State) -> Vec<&passwd_core::storage::item_repo::ItemSummary> {
    let q = s.search_edit.text.to_lowercase();
    s.items
        .iter()
        .filter(|i| {
            let hay = format!(
                "{} {} {}",
                i.title,
                i.username.clone().unwrap_or_default(),
                i.url.clone().unwrap_or_default()
            )
            .to_lowercase();
            (q.is_empty() || hay.contains(&q))
                && s.category_filter.as_deref().map_or(true, |c| {
                    i.category_id.as_deref() == Some(c) || i.type_id.as_deref() == Some(c)
                })
                && s
                    .tag_filter
                    .as_deref()
                    .map_or(true, |tg| i.tags.iter().any(|x| x == tg))
        })
        .collect()
}

pub fn list_page(s: &State, t: Theme, k: &Kit) -> El {
    // 编辑不换页：左/中栏保持不动，右侧在当前窗口里切换成编辑器。

    // 顶部两行：第一行是搜索与操作，第二行是状态。原来一行挤在 300pt 里，
    // 状态文本被挤出可视区域（三栏中间栏「顶部内容没显示全」）。
    let toolbar = col()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .fill(t.card)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    TextInput::new(&s.search_edit)
                        .width(Some(176.0))
                        .placeholder("搜索标题 / 用户名 / 网址")
                        .on_edit(|s: &mut State| &mut s.search_edit)
                        .build(k)
                        .key("search-input"),
                )
                .child(Button::new("新建").on_press(|s: &mut State| s.start_new_item()).build(k))
                .child(Button::new("重读").on_press(|s: &mut State| s.refresh()).build(k)),
        )
        // 状态可能很长（例如「已在浏览器打开 https://…」），换行而不是被裁掉。
        .child(
            text(s.status.as_str())
                .w_full()
                .wrap()
                .font(type_::LABEL)
                .color(t.text_secondary),
        );

    let mut list = col().key("items").gap(6.0).padding(12.0);
    let items = visible_items(s);
    // 新建条目：先在中间列表放一条草稿，右侧直接进入编辑；取消即丢弃。
    let draft = s.editor.as_ref().filter(|e| e.id.is_none());
    if let Some(draft) = draft {
        let title = draft.title.text.trim();
        let title = if title.is_empty() { "新建条目" } else { title };
        list = list.child(
            row()
                .key("item-draft")
                .h(56.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(t.control_off)
                .child(
                    el().size(34.0, 34.0)
                        .radius(9.0)
                        .fill(tok::accent(0, false))
                        .child(
                            col()
                                .w_full()
                                .h_full()
                                .center()
                                .child(text("＋").font(type_::BODY).color(t.text)),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(text(title.to_string()).font(type_::BODY).color(t.text))
                        .child(
                            text("新建条目 · 未保存")
                                .font(type_::LABEL)
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    text("编辑中")
                        .font(type_::LABEL)
                        .color(tok::accent(0, false)),
                ),
        );
    }
    if items.is_empty() && draft.is_none() {
        list = list.child(
            col()
                .w_full()
                .padding(40.0)
                .center()
                .child(text("暂无条目").font(type_::BODY).color(t.text_secondary)),
        );
    }
    for item in items {
        let press = item.id.clone();
        let menu = item.id.clone();
        let sub = item
            .username
            .clone()
            .or_else(|| item.url.clone())
            .unwrap_or_else(|| "—".to_string());
        let active = s.selected.as_deref() == Some(item.id.as_str());
        let initial = item
            .title
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_default();
        // 有缓存/已拉取的真实图标就画像素，否则回落到首字母色块。
        let favicon = item
            .url
            .as_deref()
            .and_then(crate::favicon::host_key)
            .and_then(|key| s.favicons.get(&key))
            .cloned();
        let icon = match favicon {
            Some(pixels) => el().size(34.0, 34.0).radius(9.0).pixels(&pixels),
            None => el()
                .size(34.0, 34.0)
                .radius(9.0)
                .fill(tok::accent(0, false))
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .center()
                        .child(text(initial.as_str()).font(type_::LABEL).color(t.text)),
                ),
        };
        list = list.child(
            row()
                .key(format!("item-{}", item.id))
                .focusable(true)
                .h(56.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(if active { t.control_off } else { t.card })
                .hover(t.press)
                .press(t.control_off)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| s.select(press.clone()))
                .on_secondary_press(move |s: &mut State, p, _tx: &mut Tx| {
                    s.menu_item = Some(menu.clone());
                    s.menu_point = Some(p);
                })
                .child(icon)
                .child(
                    // 固定文字列宽度，长标题才能出现省略号而不是压到菜单按钮下面。
                    col()
                        .w(168.0)
                        .gap(2.0)
                        .child(
                            text(item.title.as_str())
                                .font(type_::BODY)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(sub.as_str())
                                .font(type_::LABEL)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    text(item.tags.first().map(|s| s.as_str()).unwrap_or(""))
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                )
                // 显式菜单按钮：鼠标/触控/自动化都能打开同一右键菜单。
                .child(
                    Button::new("⋯")
                        .on_press({
                            let menu_id = item.id.clone();
                            move |s: &mut State| {
                                s.menu_item = Some(menu_id.clone());
                                s.menu_point = Some(PointerPress { x: 520.0, y: 160.0 });
                            }
                        })
                        .build(k)
                        .key(format!("item-menu-btn-{}", item.id)),
                ),
        );
    }

    let list_pane = col()
        .w(340.0)
        .h_full()
        .child(toolbar)
        .child(list.scroll(ScrollSpec::default()).grow(1.0).min_h(0.0));

    let content = row()
        .grow(1.0)
        .h_full()
        .child(list_pane)
        .child(el().w(1.0).h_full().fill(t.control_off))
        .child(if s.editor.is_some() {
            editor_pane(s, t, k)
        } else {
            detail_pane(s, t, k)
        });

    page_frame(s, content, t, k)
}

/// 详情页时间：兼容秒/毫秒时间戳，显示「今天 / 昨天 / N 天前 / 日期」。
fn fmt_time(ts: i64) -> String {
    if ts <= 0 {
        return "未知".to_string();
    }
    let ms = if ts > 1_000_000_000_000 { ts } else { ts * 1000 };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(ms);
    let diff = (now - ms).max(0);
    const DAY: i64 = 86_400_000;
    if diff < DAY {
        "今天".to_string()
    } else if diff < 2 * DAY {
        "昨天".to_string()
    } else if diff < 7 * DAY {
        format!("{} 天前", diff / DAY)
    } else {
        let (y, m, d) = civil_from_days(ms.div_euclid(DAY));
        format!("{y}年{m}月{d}日")
    }
}

/// 1970-01-01 起的天数 → (年, 月, 日)。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

fn v2_value(v: &str, t: Theme) -> El {
    text(v.to_string())
        .font(type_::BODY)
        .color(t.text)
        .wrap_anywhere()
        .selectable(true)
}

fn v2_muted(v: &str, t: Theme) -> El {
    text(v.to_string())
        .font(type_::LABEL)
        .color(t.text_secondary)
        .wrap_anywhere()
        .selectable(true)
}

/// 小号「复制」：把值写进剪贴板并回显状态。
fn v2_copy(s: &State, value: String, key: String, k: &Kit) -> El {
    let copied = s.copied_key.as_deref() == Some(key.as_str());
    let key_set = key.clone();
    Button::new(if copied { "已复制 ✓" } else { "复制" })
        .size(ButtonSize::Small)
        .variant(if copied {
            ButtonVariant::Submit
        } else {
            ButtonVariant::Ghost
        })
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            if value.is_empty() {
                s.status = "没有内容可复制".to_string();
                return;
            }
            tx.copy(value.clone());
            s.status = "已复制到剪贴板".to_string();
            s.copied_key = Some(key_set.clone());
        })
        .build(k)
        .key(key)
}

/// 小号「打开」：默认浏览器打开，裸域名补 https。
fn v2_open(url: String, key: String, k: &Kit) -> El {
    Button::new("打开")
        .size(ButtonSize::Small)
        .variant(ButtonVariant::Ghost)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| {
            let target = if url.contains("://") {
                url.clone()
            } else {
                format!("https://{url}")
            };
            match tx.open_url(&target) {
                Ok(()) => s.status = format!("已在浏览器打开 {target}"),
                Err(e) => s.status = format!("无法打开链接: {e}"),
            }
        })
        .build(k)
        .key(key)
}

/// 小号密码复制：30 秒后自动清空。
fn v2_copy_secret(
    s: &State,
    password: Option<String>,
    label: &str,
    key: String,
    k: &Kit,
) -> El {
    let copied = s.copied_key.as_deref() == Some(key.as_str());
    let key_set = key.clone();
    Button::new(if copied {
        format!("{label} ✓")
    } else {
        label.to_string()
    })
    .size(ButtonSize::Small)
    .variant(if copied {
        ButtonVariant::Submit
    } else {
        ButtonVariant::Ghost
    })
    .on_press_tx(move |s: &mut State, tx: &mut Tx| match password.as_deref() {
        Some(p) if !p.is_empty() => {
            let _ = tx.copy_secret(p.to_string(), std::time::Duration::from_secs(30));
            s.status = "已复制，30 秒后自动清空剪贴板".to_string();
            s.copied_key = Some(key_set.clone());
        }
        _ => s.status = "该条目没有密码".to_string(),
    })
    .build(k)
    .key(key)
}

/// 字段：小号灰色标签在上，值在下，右侧操作按钮。
fn v2_field(label: &str, value: El, actions: Vec<El>, t: Theme) -> El {
    let actions = actions.into_iter().fold(row().gap(2.0), |r, e| r.child(e));
    col()
        .w_full()
        .gap(3.0)
        .child(text(label).font(type_::LABEL).color(t.text_secondary))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(value.grow(1.0))
                .child(actions),
        )
}

/// 与 v2_field 相同，但值不拉伸（用于徽章等只占内容宽度的元素）。
fn v2_field_inline(label: &str, value: El, actions: Vec<El>, t: Theme) -> El {
    let actions = actions.into_iter().fold(row().gap(2.0), |r, e| r.child(e));
    col()
        .w_full()
        .gap(3.0)
        .child(text(label).font(type_::LABEL).color(t.text_secondary))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(value)
                .child(el().grow(1.0))
                .child(actions),
        )
}

fn v2_section(title: &str, t: Theme) -> El {
    text(title.to_string())
        .font(type_::LABEL)
        .color(t.text_secondary)
}

fn v2_divider(t: Theme) -> El {
    el().w_full().h(1.0).fill(t.control_off)
}

fn v2_badge(label: &str, t: Theme) -> El {
    row()
        .h(22.0)
        .px(8.0)
        .gap(4.0)
        .radius(6.0)
        .fill(t.control_off)
        .center_y()
        .child(
            text(label.to_string())
                .font(type_::LABEL)
                .color(tok::accent(0, false)),
        )
}

/// 详情页头部：图标、标题、类型副标题、主操作、收藏星标。
fn v2_header(s: &State, item: &Item, is_token: bool, type_name: &str, t: Theme, k: &Kit) -> El {
    let host = item
        .url
        .as_deref()
        .and_then(crate::favicon::host_key);
    let favicon = host.as_ref().and_then(|h| s.favicons.get(h)).cloned();
    let initial = if is_token {
        "AI".to_string()
    } else {
        item.title
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_default()
    };
    let icon = match favicon {
        Some(pixels) => el().size(48.0, 48.0).radius(12.0).pixels(&pixels),
        None => el()
            .size(48.0, 48.0)
            .radius(12.0)
            .fill(tok::accent(0, false))
            .child(
                col()
                    .w_full()
                    .h_full()
                    .center()
                    .child(text(initial).font(type_::BODY).color(t.text)),
            ),
    };

    let provider = item
        .custom_fields
        .as_ref()
        .and_then(|cf| cf.get("provider"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let subtitle = if is_token {
        let name = if provider.is_empty() || provider == "custom" {
            "自定义服务"
        } else {
            provider
        };
        format!("API Token · {name}")
    } else if let Some(h) = &host {
        h.clone()
    } else {
        type_name.to_string()
    };

    let copy_label = if is_token { "复制 API Key" } else { "复制密码" };
    let primary_copied = s.copied_key.as_deref() == Some("detail-copy-primary");
    let copy_primary = Button::new(if primary_copied {
        "已复制 ✓"
    } else {
        copy_label
    })
        .variant(ButtonVariant::Submit)
        .on_press_tx({
            let pw = item.password.clone();
            move |s: &mut State, tx: &mut Tx| match pw.as_deref() {
                Some(p) if !p.is_empty() => {
                    let _ = tx.copy_secret(p.to_string(), std::time::Duration::from_secs(30));
                    s.status = "已复制，30 秒后自动清空剪贴板".to_string();
                    s.copied_key = Some("detail-copy-primary".to_string());
                }
                _ => s.status = "该条目没有密码".to_string(),
            }
        })
        .build(k)
        .key("detail-copy-primary");

    let mut actions = row()
        .gap(8.0)
        .center_y()
        .child(copy_primary)
        .child(
            Button::new("编辑")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.edit_selected())
                .build(k)
                .key("detail-edit"),
        );
    if let Some(url) = item.url.clone().filter(|u| !u.is_empty()) {
        actions = actions.child(
            Button::new("在浏览器中打开")
                .variant(ButtonVariant::Ghost)
                .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                    let target = if url.contains("://") {
                        url.clone()
                    } else {
                        format!("https://{url}")
                    };
                    match tx.open_url(&target) {
                        Ok(()) => s.status = format!("已在浏览器打开 {target}"),
                        Err(e) => s.status = format!("无法打开链接: {e}"),
                    }
                })
                .build(k)
                .key("detail-open-top"),
        );
    }

    row()
        .w_full()
        .gap(14.0)
        .child(icon)
        .child(
            col()
                .grow(1.0)
                .gap(6.0)
                .child(
                    text(item.title.clone())
                        .font(type_::TITLE)
                        .color(t.text)
                        .wrap()
                        .selectable(true),
                )
                .child(
                    text(subtitle)
                        .font(type_::LABEL)
                        .color(if is_token {
                            tok::accent(0, false)
                        } else {
                            t.text_secondary
                        })
                        .selectable(true),
                )
                .child(actions),
        )
        .child(
            Button::new(if item.favorite { "★" } else { "☆" })
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.toggle_favorite())
                .build(k)
                .key("detail-star"),
        )
}

/// 把备注拆成「Markdown 片段 / `||保护||` 片段」。
fn split_protected(text: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        if let Some(start) = rest.find("||") {
            let after = &rest[start + 2..];
            if let Some(end) = after.find("||") {
                if start > 0 {
                    out.push((true, rest[..start].to_string()));
                }
                out.push((false, after[..end].to_string()));
                rest = &after[end + 2..];
                continue;
            }
        }
        if !rest.is_empty() {
            out.push((true, rest.to_string()));
        }
        break;
    }
    out
}

/// `||保护内容||`：默认只显示圆点，点「显示」才展开；可复制明文。
fn v2_protected_note(s: &State, i: usize, content: &str, revealed: bool, t: Theme, k: &Kit) -> El {
    let masked = "•".repeat(content.chars().count().clamp(6, 16));
    let shown = if revealed {
        content.to_string()
    } else {
        masked
    };
    let toggle = Button::new(if revealed { "隐藏" } else { "显示" })
        .size(ButtonSize::Small)
        .variant(ButtonVariant::Ghost)
        .on_press(move |s: &mut State| s.toggle_note_reveal(i))
        .build(k)
        .key(format!("note-reveal-{i}"));
    row()
        .w_full()
        .px(8.0)
        .py(3.0)
        .radius(6.0)
        .gap(6.0)
        .center_y()
        .fill(t.control_off)
        .child(
            text("🛡")
                .font(type_::LABEL)
                .color(tok::accent(0, false)),
        )
        .child(
            text(shown)
                .font(type_::BODY)
                .color(if revealed { t.text } else { t.text_secondary })
                .wrap_anywhere()
                .selectable(revealed)
                .grow(1.0),
        )
        .child(toggle)
        .child(v2_copy(
            s,
            content.to_string(),
            format!("detail-copy-protected-{i}"),
            k,
        ))
}
pub fn detail_pane(s: &State, t: Theme, k: &Kit) -> El {
    let body = match &s.detail {
        Some(item) => {
            let type_name = item
                .type_id
                .as_deref()
                .and_then(|id| s.types.iter().find(|c| c.custom_type.id == id))
                .map(|c| c.custom_type.name.clone())
                .unwrap_or_else(|| "登录密码".to_string());
            let is_token = item.type_id.as_deref() == Some("api_token")
                || item.category_id.as_deref() == Some("api_token");
            let is_login = !is_token && item.type_id.as_deref().map_or(true, |x| x == "login");
            let defs = s.type_defs(&item.type_id);

            let mut pane = col()
                .w_full()
                .padding(28.0)
                .gap(18.0)
                .fill(t.card)
                .child(v2_header(s, item, is_token, &type_name, t, k));

            // —— 信息区 ——
            if is_token {
                let get = |key: &str| {
                    item.custom_fields
                        .as_ref()
                        .and_then(|cf| cf.get(key))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                };
                let mut sec = col()
                    .w_full()
                    .gap(14.0)
                    .child(v2_section("API TOKEN 信息", t));
                let provider = get("provider");
                if !provider.is_empty() {
                    let label = if provider == "custom" {
                        "自定义服务".to_string()
                    } else {
                        provider
                    };
                    sec = sec.child(v2_field_inline("服务商", v2_badge(&label, t), Vec::new(), t));
                }
                if let Some(pw) = item.password.clone().filter(|p| !p.is_empty()) {
                    let shown = if s.detail_reveal {
                        v2_value(&pw, t)
                    } else {
                        v2_value(&"●".repeat(pw.chars().count().min(24)), t)
                    };
                    let reveal = Button::new(if s.detail_reveal { "隐藏" } else { "显示" })
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| s.detail_reveal = !s.detail_reveal)
                        .build(k)
                        .key("detail-reveal");
                    sec = sec.child(v2_field(
                        "API Key",
                        shown,
                        vec![
                            reveal,
                            v2_copy_secret(s, item.password.clone(), "复制 Key", "detail-copy-key".into(), k),
                        ],
                        t,
                    ));
                }
                let base_url = get("base_url");
                if !base_url.is_empty() {
                    sec = sec.child(v2_field(
                        "Base URL",
                        v2_value(&base_url, t),
                        vec![
                            v2_copy(s, base_url.clone(), "detail-copy-base".into(), k),
                            v2_open(base_url, "detail-open-base".into(), k),
                        ],
                        t,
                    ));
                }
                let model = get("default_model");
                if !model.is_empty() {
                    sec = sec.child(v2_field(
                        "默认模型",
                        v2_value(&model, t),
                        vec![v2_copy(s, model, "detail-copy-model".into(), k)],
                        t,
                    ));
                }
                for (key, label) in [
                    ("organization", "组织 ID"),
                    ("project_id", "项目 ID"),
                    ("api_version", "API 版本"),
                ] {
                    let value = get(key);
                    if !value.is_empty() {
                        sec = sec.child(v2_field(
                            label,
                            v2_value(&value, t),
                            vec![v2_copy(s, value, format!("detail-copy-{key}"), k)],
                            t,
                        ));
                    }
                }
                pane = pane.child(sec);
            } else if is_login {
                let mut sec = col().w_full().gap(14.0).child(v2_section("登录信息", t));
                if let Some(username) = item.username.clone().filter(|v| !v.is_empty()) {
                    sec = sec.child(v2_field(
                        "用户名",
                        v2_value(&username, t),
                        vec![v2_copy(s, username, "detail-copy-user".into(), k)],
                        t,
                    ));
                }
                if let Some(pw) = item.password.clone().filter(|v| !v.is_empty()) {
                    let shown = if s.detail_reveal {
                        v2_value(&pw, t)
                    } else {
                        v2_value(&"●".repeat(pw.chars().count().min(20)), t)
                    };
                    let reveal = Button::new(if s.detail_reveal { "隐藏" } else { "显示" })
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut State| s.detail_reveal = !s.detail_reveal)
                        .build(k)
                        .key("detail-reveal");
                    sec = sec.child(v2_field(
                        "密码",
                        shown,
                        vec![
                            reveal,
                            v2_copy_secret(s, item.password.clone(), "复制", "detail-copy-pw".into(), k),
                        ],
                        t,
                    ));
                }
                sec = sec.child(v2_field(
                    "一次性验证码",
                    v2_muted(if item.totp_secret.is_some() { "已设置" } else { "未设置" }, t),
                    vec![{
                        Button::new(if item.totp_secret.is_some() { "查看" } else { "设置" })
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut State| s.edit_selected())
                            .build(k)
                            .key("detail-totp")
                    }],
                    t,
                ));
                if let Some(url) = item.url.clone().filter(|v| !v.is_empty()) {
                    sec = sec.child(v2_field(
                        "网址",
                        v2_value(&url, t),
                        vec![
                            v2_copy(s, url.clone(), "detail-copy-url".into(), k),
                            v2_open(url, "detail-open-url".into(), k),
                        ],
                        t,
                    ));
                }
                pane = pane.child(sec);
            } else {
                let mut sec = col()
                    .w_full()
                    .gap(14.0)
                    .child(v2_section(&format!("{} 信息", type_name), t));
                for d in &defs {
                    let raw = item
                        .custom_fields
                        .as_ref()
                        .and_then(|cf| cf.get(&d.key))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let shown = if raw.is_empty() {
                        "—".to_string()
                    } else if d.display == "protected" {
                        "●".repeat(raw.chars().count().min(24))
                    } else {
                        raw.to_string()
                    };
                    let mut acts = Vec::new();
                    if !raw.is_empty() {
                        acts.push(v2_copy(
                            s,
                            raw.to_string(),
                            format!("detail-copy-{}-{}", item.id, d.key),
                            k,
                        ));
                    }
                    sec = sec.child(v2_field(&d.label, v2_value(&shown, t), acts, t));
                }
                pane = pane.child(sec);
            }

            // —— 标签 ——
            let tags = item.tags.clone().unwrap_or_default();
            // 标签按行分组：一行放太多会把详情撑出窗口（宽度无限增长）。
            let mut tag_rows = col().w_full().gap(6.0);
            for chunk in tags.chunks(5) {
                let mut tag_row = row().gap(6.0).center_y();
                for tag in chunk {
                    let owned = tag.clone();
                    tag_row = tag_row.child(
                        row()
                            .h(24.0)
                            .px(6.0)
                            .gap(2.0)
                            .radius(6.0)
                            .fill(t.control_off)
                            .center_y()
                            .child(text(tag.clone()).font(type_::LABEL).color(t.text))
                            .child(
                                Button::new("×")
                                    .size(ButtonSize::Small)
                                    .variant(ButtonVariant::Ghost)
                                    .on_press(move |s: &mut State| s.remove_tag(&owned))
                                    .build(k),
                            ),
                    );
                }
                tag_rows = tag_rows.child(tag_row);
            }
            let tags_section = col()
                .w_full()
                .gap(10.0)
                .child(v2_section("标签", t))
                .child(tag_rows)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            TextInput::new(&s.tag_edit)
                                .width(Some(240.0))
                                .placeholder("添加标签：输入后 Enter 确认")
                                .on_edit(|s: &mut State| &mut s.tag_edit)
                                .on_submit(|s: &mut State, _tx: &mut Tx| s.add_tag())
                                .build(k),
                        )
                        .child(
                            Button::new("添加")
                                .size(ButtonSize::Small)
                                .on_press(|s: &mut State| s.add_tag())
                                .build(k),
                        ),
                );

            // —— 备注 ——
            let notes = item.notes.clone().unwrap_or_default();
            let mut notes_parts = col().w_full().gap(8.0);
            let mut has_notes = false;
            for (i, (is_md, content)) in split_protected(&notes).into_iter().enumerate() {
                if content.trim().is_empty() {
                    continue;
                }
                if is_md {
                    notes_parts = notes_parts.child(
                        Markdown::new(content)
                            .selectable(true)
                            .wrap_anywhere(true)
                            .on_link_tx(|_s: &mut State, url: &str, tx: &mut Tx| {
                                let _ = tx.open_url(url);
                            })
                            .build(k),
                    );
                } else {
                    notes_parts = notes_parts.child(v2_protected_note(
                        s,
                        i,
                        &content,
                        s.note_revealed.contains(&i),
                        t,
                        k,
                    ));
                }
                has_notes = true;
            }
            let notes_view = if has_notes {
                notes_parts
            } else {
                v2_muted("无", t)
            };
            let mut tools = row().gap(4.0);
            for (label, before, after) in [
                ("B", "**", "**"),
                ("I", "*", "*"),
                ("</>", "`", "`"),
                ("H1", "# ", ""),
                ("H2", "## ", ""),
                ("•", "- ", ""),
                ("❝", "> ", ""),
                ("🛡", "||", "||"),
            ] {
                tools = tools.child(
                    Button::new(label)
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut State| s.insert_note_snippet(before, after))
                        .build(k),
                );
            }
            let notes_section = col()
                .w_full()
                .gap(10.0)
                .child(v2_section("备注", t))
                .child(notes_view)
                .child(tools)
                .child(
                    TextArea::new(&s.note_edit)
                        .width(None)
                        .rows(3)
                        .placeholder("快速追加备注 — 支持 Markdown 与 ||保护||")
                        .on_edit(|s: &mut State| &mut s.note_edit)
                        .build(k),
                )
                .child(
                    row()
                        .w_full()
                        .child(el().grow(1.0))
                        .child(
                            Button::new("追加")
                                .size(ButtonSize::Small)
                                .variant(ButtonVariant::Submit)
                                .on_press(|s: &mut State| s.append_note())
                                .build(k)
                                .key("detail-append-note"),
                        ),
                );

            // —— 元数据 / 删除 ——
            let meta = row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(format!(
                        "创建于 {} · 最后修改 {}",
                        fmt_time(item.created_at),
                        fmt_time(item.updated_at)
                    ))
                    .font(type_::LABEL)
                    .color(t.text_secondary)
                    .grow(1.0),
                )
                .child({
                    let id = item.id.clone();
                    Button::new("删除")
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Danger)
                        .on_press(move |s: &mut State| s.delete_item(id.clone()))
                        .build(k)
                        .key("detail-delete")
                });

            pane = pane
                .child(v2_divider(t))
                .child(tags_section)
                .child(v2_divider(t))
                .child(notes_section)
                .child(v2_divider(t))
                .child(meta);
            pane
        }
        None => col()
            .w_full()
            .h_full()
            .center()
            .fill(t.card)
            .child(
                text("选择左侧条目查看详情")
                    .font(type_::LABEL)
                    .color(t.text_secondary),
            ),
    };
    col()
        .grow(1.0)
        .h_full()
        .child(body.scroll(ScrollSpec::default()).grow(1.0).min_h(0.0))
}
pub fn editor_pane(s: &State, t: Theme, k: &Kit) -> El {
    let Some(edit) = s.editor.as_ref() else {
        return col();
    };
    let is_login = edit.type_id.as_deref().map_or(true, |x| x == "login");
    let defs = s.type_defs(&edit.type_id);

    // 固定头部：保存/取消始终在右上角，滚动表单不会把它们带走。
    let header = row()
        .w_full()
        .px(24.0)
        .py(14.0)
        .gap(10.0)
        .center_y()
        .fill(t.card)
        .child(
            text(if edit.id.is_some() { "编辑条目" } else { "新建条目" })
                .font(type_::TITLE)
                .color(t.text),
        )
        .child(
            text("带 * 为必填")
                .font(type_::LABEL)
                .color(t.text_secondary),
        )
        .child(el().grow(1.0))
        .child(
            Button::new("保存")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut State| s.save_editor())
                .build(k)
                .key("editor-save"),
        )
        .child(
            Button::new("取消")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut State| s.editor = None)
                .build(k)
                .key("editor-cancel"),
        );

    let mut form = col().w_full().padding(24.0).gap(12.0);
    form = form
        .child(text("类型").font(type_::LABEL).color(t.text_secondary));

    // 类型选择器：内置 login + 所有自定义类型。
    let mut type_row = row().gap(8.0);
    type_row = type_row.child(
        Button::new(if is_login { "登录密码 ✓" } else { "登录密码" })
            .on_press(|s: &mut State| s.set_editor_type(None))
            .build(k),
    );
    for ct in &s.types {
        if ct.custom_type.id == "login" {
            continue;
        }
        let id = ct.custom_type.id.clone();
        let name = ct.custom_type.name.clone();
        let active = edit.type_id.as_deref() == Some(id.as_str());
        type_row = type_row.child(
            Button::new(if active {
                format!("{name} ✓")
            } else {
                name
            })
            .on_press(move |s: &mut State| s.set_editor_type(Some(id.clone())))
            .build(k),
        );
    }
    form = form.child(type_row);

    form = form.child(field(
        "标题 *",
        &edit.title,
        |s| &mut s.editor.as_mut().expect("editor").title,
        k,
    ));

    if is_login {
        form = form
            .child(field(
                "用户名",
                &edit.username,
                |s| &mut s.editor.as_mut().expect("editor").username,
                k,
            ))
            .child(field(
                "网址",
                &edit.url,
                |s| &mut s.editor.as_mut().expect("editor").url,
                k,
            ))
            .child(
                Field::new()
                    .label("密码")
                    .control(
                        row()
                            .gap(8.0)
                            .child(
                                TextInput::new(&edit.password)
                                    .width(Some(300.0))
                                    .on_edit(|s: &mut State| {
                                        &mut s.editor.as_mut().expect("editor").password
                                    })
                                    .build(k),
                            )
                            .child(
                                Button::new("生成")
                                    .variant(ButtonVariant::Ghost)
                                    .on_press(|s: &mut State| s.editor_generate_password())
                                    .build(k)
                                    .key("editor-generate"),
                            ),
                    )
                    .build(k),
            );
    } else {
        for (i, (key, value)) in edit.custom.iter().enumerate() {
            let def = defs.iter().find(|d| &d.key == key);
            let required = def.map(|d| d.required).unwrap_or(false);
            let protected = def.map(|d| d.display == "protected").unwrap_or(false);
            let mut label = def
                .map(|d| {
                    if protected {
                        format!("{}（受保护）", d.label)
                    } else {
                        d.label.clone()
                    }
                })
                .unwrap_or_else(|| key.clone());
            if required {
                label.push_str(" *");
            }
            let shown = edit.revealed.get(i).copied().unwrap_or(false);

            let mut input = TextInput::new(value).on_edit(move |s: &mut State| {
                &mut s.editor.as_mut().expect("editor").custom[i].1
            });
            if protected {
                input = input.secure().revealed(shown);
            }
            let mut cell = row().gap(8.0).child(input.build(k));
            if protected {
                cell = cell.child(
                    Button::new(if shown { "隐藏" } else { "显示" })
                        .on_press(move |s: &mut State| s.toggle_editor_reveal(i))
                        .build(k),
                );
            }
            form = form.child(Field::new().label(label).control(cell).build(k));
        }
    }

    // 编辑器里的 Markdown 工具栏：和详情页一致，含保护块。
    let mut tools = row().gap(4.0);
    for (label, before, after) in [
        ("B", "**", "**"),
        ("I", "*", "*"),
        ("</>", "`", "`"),
        ("H1", "# ", ""),
        ("H2", "## ", ""),
        ("•", "- ", ""),
        ("❝", "> ", ""),
        ("🛡", "||", "||"),
    ] {
        tools = tools.child(
            Button::new(label)
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut State| s.insert_editor_note_snippet(before, after))
                .build(k),
        );
    }

    form = form
        .child(field(
            "标签（逗号分隔）",
            &edit.tags,
            |s| &mut s.editor.as_mut().expect("editor").tags,
            k,
        ))
        .child(
            Field::new()
                .label("备注（支持 Markdown，多行）")
                .control(
                    col()
                        .w_full()
                        .gap(6.0)
                        .child(tools)
                        .child(
                            TextArea::new(&edit.notes)
                                .width(None)
                                .rows(8)
                                .placeholder("支持 Markdown：**粗体**、- 列表、`代码`、[链接](https://example.com)、||保护||")
                                .on_edit(|s: &mut State| {
                                    &mut s.editor.as_mut().expect("editor").notes
                                })
                                .build(k),
                        ),
                )
                .build(k),
        );

    col()
        .key("editor-pane")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .fill(t.card)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.control_off))
        .child(form.scroll(ScrollSpec::default()).grow(1.0).min_h(0.0))
}

/// 应用顶栏：锁定 + 最小化 / 最大化 / 关闭，固定在窗口右上角。
pub fn window_bar(_s: &State, t: Theme, k: &Kit) -> El {
    row()
        .w_full()
        .h(44.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .fill(t.card)
        .child(
            el().size(22.0, 22.0)
                .radius(6.0)
                .fill(tok::accent(0, false))
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .center()
                        .child(text("P").font(type_::LABEL).color(t.text)),
                ),
        )
        .child(
            text("Passwd")
                .font(type_::LABEL)
                .color(t.text_secondary),
        )
        .child(el().grow(1.0))
        .child(
            Button::new("Ctrl+K 搜索")
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Ghost)
                .on_press_tx(|s: &mut State, tx: &mut Tx| {
                    s.open_palette();
                    tx.focus("palette-input", true);
                })
                .build(k)
                .key("win-palette"),
        )
        .child(
            Button::new("锁定")
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.lock())
                .build(k)
                .key("win-lock"),
        )
        // 最小化 / 最大化 / 关闭沿用系统标题栏：Rune 的自绘窗口操作在这台
        // 双显卡机器上会触发 GPU surface 重建错误，保留系统按钮更稳。
}
/// 命令面板（Ctrl+K）：搜索条目 + 常用动作，浮在当前页面之上。
pub fn palette_overlay(s: &State, t: Theme, k: &Kit) -> El {
    let entries = s.palette_entries();
    let mut list = col().w_full().gap(2.0);
    if entries.is_empty() {
        list = list.child(
            col()
                .w_full()
                .padding(24.0)
                .center()
                .child(
                    text("没有匹配结果")
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
        );
    }
    for (i, entry) in entries.iter().enumerate() {
        let active = i == s.palette_sel;
        list = list.child(
            row()
                .key(format!("palette-row-{i}"))
                .h(42.0)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(6.0)
                .fill(if active { t.control_off } else { t.card })
                .hover(t.press)
                .press(t.control_off)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    s.palette_sel = i;
                    s.palette_activate();
                })
                .child(
                    col()
                        .grow(1.0)
                        .gap(1.0)
                        .child(
                            text(entry.label.as_str())
                                .font(type_::BODY)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(entry.hint.as_str())
                                .font(type_::LABEL)
                                .color(t.text_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    text(if active { "↵" } else { "" })
                        .font(type_::LABEL)
                        .color(tok::accent(0, false)),
                ),
        );
    }

    col()
        .key("palette-overlay")
        // 浮层必须绝对定位：root 的 overlay 层没有 flex 布局，普通子项会被排到窗口外。
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.45))
        .child(
            col()
                .key("palette-panel")
                .w(560.0)
                .padding(12.0)
                .gap(8.0)
                .radius(12.0)
                .fill(t.card)
                .child(
                    TextInput::new(&s.palette_edit)
                        .width(None)
                        .placeholder("搜索条目，或输入：新建 / 生成器 / 审计 / 锁定")
                        .on_edit(|s: &mut State| {
                            s.palette_sel = 0;
                            &mut s.palette_edit
                        })
                        .build(k)
                        .key("palette-input"),
                )
                .child(list.h(336.0).scroll(ScrollSpec::default()))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("↑↓ 选择 · Enter 打开 · Esc 关闭")
                                .font(type_::LABEL)
                                .color(t.text_secondary),
                        )
                        .child(el().grow(1.0))
                        .child(
                            text(format!("{} 项", entries.len()))
                                .font(type_::LABEL)
                                .color(t.text_secondary),
                        ),
                ),
        )
}
/// 关闭确认层（ask 模式）。
pub fn confirm_close_view(s: &State, t: Theme, k: &Kit) -> El {
    let _ = s;
    col()
        .key("ask-overlay")
        .w_full()
        .h_full()
        .center()
        .fill(t.bg)
        .child(
            col()
                .w(400.0)
                .padding(24.0)
                .gap(12.0)
                .radius(12.0)
                .fill(t.card)
                .child(text("关闭 Passwd？").font(type_::TITLE).color(t.text))
                .child(
                    text("可以最小化到托盘继续运行，或直接退出。")
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("最小化到托盘")
                                .on_press(|s: &mut State| {
                                    s.confirm_close = false;
                                    s.set_close_mode(0);
                                })
                                .build(k)
                                .key("close-tray"),
                        )
                        .child(
                            Button::new("直接退出")
                                .on_press(|_s: &mut State| std::process::exit(0))
                                .build(k)
                                .key("close-exit"),
                        )
                        .child(
                            Button::new("取消")
                                .on_press(|s: &mut State| s.confirm_close = false)
                                .build(k)
                                .key("close-cancel"),
                        ),
                )
                .child(
                    text("提示：可在「设置」里固定关闭行为")
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
        )
}

fn field<'a>(
    label: &'a str,
    edit: &'a rune::TextEdit,
    get: fn(&mut State) -> &mut rune::TextEdit,
    k: &Kit,
) -> El {
    Field::new()
        .label(label)
        .control(
            TextInput::new(edit)
                .on_edit(get)
                .build(k),
        )
        .build(k)
}
