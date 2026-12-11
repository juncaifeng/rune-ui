//! Passwd 桌面端 —— Rune 版完整产品（条目 / TOTP / 审计 / 设置 / 类型 / 恢复）。
#![forbid(unsafe_code)]

mod favicon;
mod nm;
mod pages;
mod pages2;
mod state;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use passwd_core::native_messaging::{self, NmState};
use rune::tok::{self};
use rune::{
    App, AppSpec, CloseResponse, Cx, El, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, col, el,
    text,
};
use rune_kit::{MenuItem, Kit, context_menu, root};

use state::{Msg, Page, State, apply_msg, spawn_vault_watcher, resolve_vault_path};

fn setup(s: &mut State, waker: Arc<dyn Fn() + Send + Sync>) {
    spawn_vault_watcher(
        s.vault_path.clone(),
        Arc::clone(&s.external_change),
        waker.clone(),
    );
    s.waker = Some(waker);
}

fn poll(s: &mut State, _t: f64, _tx: &mut Tx) -> bool {
    let mut changed = false;
    // ask 模式：关闭请求被 Defer 后，弹出确认层。
    if state::ASK_PENDING.swap(false, Ordering::SeqCst) {
        s.confirm_close = true;
        return true;
    }
    if s.external_change.swap(false, Ordering::SeqCst) && s.unlocked && !s.busy {
        s.refresh();
        changed = true;
    }
    let msgs = {
        let Ok(mut queue) = s.inbox.lock() else {
            return changed;
        };
        std::mem::take(&mut *queue)
    };
    for msg in msgs {
        changed |= apply_msg(s, msg);
    }
    changed
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let k = Kit::neutral(dark);

    let mut layer = Vec::<El>::new();
    if let (Some(id), Some(point)) = (s.menu_item.clone(), s.menu_point) {
        let detail_id = id.clone();
        let edit_id = id.clone();
        let delete_id = id.clone();
        let _ = context_menu("item-menu", el(), Some(point))
            .item(
                MenuItem::new("查看详情").on_select(move |s: &mut State| {
                    s.close_menu();
                    s.select(detail_id.clone());
                }),
            )
            .item(
                MenuItem::new("编辑").on_select(move |s: &mut State| {
                    s.close_menu();
                    s.edit_item_by_id(&edit_id);
                }),
            )
            .separator()
            .item(
                MenuItem::new("删除")
                    .danger(true)
                    .on_select(move |s: &mut State| {
                        s.close_menu();
                        s.delete_item(delete_id.clone());
                    }),
            )
            .on_close(|s: &mut State| {
                s.menu_item = None;
                s.menu_point = None;
            })
            .build(&k, &mut layer);
    }

    if s.confirm_close {
        return root(pages::confirm_close_view(s, t, &k), layer);
    }

    let body = if !s.initialized {
        pages::setup_page(s, t, &k)
    } else if !s.unlocked {
        if s.page == Page::Restore {
            pages2::restore_page(s, t, &k)
        } else {
            pages::unlock_page(s, t, &k)
        }
    } else {
        match s.page {
            Page::List => pages::list_page(s, t, &k),
            Page::Totp => pages2::totp_page(s, t, &k),
            Page::Audit => pages2::audit_page(s, t, &k),
            Page::Settings => pages2::settings_page(s, t, &k),
            Page::Types => pages2::types_page(s, t, &k),
            Page::Restore => pages2::restore_page(s, t, &k),
            Page::Generator => pages2::generator_page(s, t, &k),
        }
    };
    // 命令面板盖在当前页面之上，背景仍可见。
    if s.palette_open && s.unlocked {
        layer.push(pages::palette_overlay(s, t, &k));
    }
    // 解锁后固定顶栏：锁定 / 最小化 / 最大化 / 关闭始终在窗口右上角。
    let body = if s.unlocked {
        col()
            .w_full()
            .h_full()
            .fill(t.bg)
            .child(pages::window_bar(s, t, &k))
            .child(el().w_full().h(1.0).fill(t.control_off))
            .child(col().grow(1.0).min_h(0.0).child(body))
    } else {
        body
    };
    root(body, layer)
}

/// 全局快捷键：Ctrl/Cmd+K 命令面板、Ctrl+N 新建、Ctrl+F 搜索、Ctrl+L 锁定。
fn key_capture(s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    if !s.unlocked {
        return false;
    }
    if ev.is_command('k') {
        if s.palette_open {
            s.close_palette();
        } else {
            s.open_palette();
            tx.focus("palette-input", true);
        }
        return true;
    }
    if s.palette_open {
        return match &ev.key {
            Key::Escape => {
                s.close_palette();
                true
            }
            Key::Up => {
                s.palette_move(-1);
                true
            }
            Key::Down => {
                s.palette_move(1);
                true
            }
            Key::Enter => {
                s.palette_activate();
                true
            }
            _ => false,
        };
    }
    if ev.is_command('n') {
        s.page = Page::List;
        s.start_new_item();
        return true;
    }
    if ev.is_command('f') {
        s.page = Page::List;
        tx.focus("search-input", true);
        return true;
    }
    if ev.is_command('l') {
        s.lock();
        return true;
    }
    false
}

/// 失焦锁定：默认关闭；开启后离开窗口立即清掉内存里的密钥。
fn on_focus(s: &mut State, focused: bool, _tx: &mut Tx) {
    if !focused && s.unlocked && s.lock_on_blur {
        s.lock();
    }
}

fn tray_icon() -> TrayIcon {
    let (w, h) = (16u32, 16u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        pixels.extend_from_slice(&[0x25, 0x50, 0xe4, 0xff]);
    }
    TrayIcon::rgba(w, h, pixels)
}

fn on_close_request(_s: &mut State, _tx: &mut Tx) -> CloseResponse {
    match state::CLOSE_MODE.load(Ordering::SeqCst) {
        1 => {
            // exit 模式：关闭即退出进程。
            std::process::exit(0)
        }
        2 => {
            // ask 模式：阻止关闭，交给 poll 弹确认层。
            state::ASK_PENDING.store(true, Ordering::SeqCst);
            CloseResponse::Defer
        }
        // tray 模式：配合 keep_running() 隐藏窗口。
        _ => CloseResponse::Close,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--native-messaging") {
        let vault_path = resolve_vault_path();
        if let Some(parent) = vault_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        native_messaging::run_loop(Arc::new(NmState::new(vault_path)));
        return;
    }

    let spec = AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Passwd", (1100.0, 700.0), State::new, view)
    };

    if std::env::var("PASSWD_HEADLESS").is_ok() {
        // headless 也接关闭请求：--script 的 close_request 能走到 ask 确认层。
        App::new(spec)
            .on_key_capture(key_capture)
            .on_focus(on_focus)
            .on_close_request(on_close_request)
            .run();
        return;
    }

    let app = App::new(spec)
        .keep_running()
        .on_key_capture(key_capture)
        .on_focus(on_focus)
        .on_close_request(on_close_request);
    let handle = app.handle();

    let tray = Tray::new(
        TraySpec::new("com.passwd.app", "Passwd", tray_icon())
            .tooltip("Passwd 密码管理")
            .menu(vec![
                TrayItem::action("show", "显示主窗口"),
                TrayItem::action("lock", "锁定密码库"),
                TrayItem::Separator,
                TrayItem::action("quit", "退出 Passwd"),
            ]),
        {
            let handle = handle.clone();
            move |event: TrayEvent| match event {
                TrayEvent::Activate { token } => handle.activate(token.unwrap_or_default()),
                TrayEvent::Menu(id) => match id.as_str() {
                    "show" => handle.activate(String::new()),
                    "lock" => handle.update(|s: &mut State, _tx: &mut Tx| s.lock()),
                    "quit" => handle.quit(),
                    _ => {}
                },
                _ => {}
            }
        },
    );
    let _tray = tray.ok();
    app.run();
}

#[allow(dead_code)]
fn _keep(_: Msg, _: &str) {
    let _ = text("");
}
