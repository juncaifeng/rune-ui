//! 应用状态、后台任务与业务操作。
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use passwd_core::generator::{self, PasswordOptions};
use passwd_core::security::{self, SecurityAuditReport};
use passwd_core::storage::category_repo::Category;
use passwd_core::storage::custom_type_repo::{CustomType, CustomTypeWithCount, FieldDef};
use passwd_core::storage::item_repo::{Item, ItemSummary};
use passwd_core::storage::totp_repo::{TotpEntry, TotpEntrySummary};
use passwd_core::sync::cloud::gitee::GiteeConfig;
use passwd_core::sync::cloud::webdav::JianguoConfig;
use passwd_core::sync::cloud::{self, SyncProviderConfig};
use passwd_core::vault::{self, LockedVault, Vault};
use rune::{Pixels, PointerPress, TextEdit};

use crate::favicon;

/// 当前页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    List,
    Totp,
    Audit,
    Settings,
    Types,
    Restore,
    Generator,
}

/// 后台线程 → UI 的消息。
pub enum Msg {
    Loaded {
        items: Vec<ItemSummary>,
        categories: Vec<Category>,
        tags: Vec<String>,
    },
    Failed(String),
    Error(String),
    Nm(String),
    Detail(Item),
    Deleted(String),
    Mnemonic(String),
    Totp(Vec<TotpEntrySummary>),
    TotpCodes(Vec<(String, String)>),
    Audit(Box<SecurityAuditReport>),
    Types(Vec<CustomTypeWithCount>),
    Synced(String),
    Restored(String),
    /// 后台线程拉到的 favicon 原始字节（空 = 拉取失败）。
    Favicon { key: String, bytes: Vec<u8> },
}

/// 分类拖拽排序的进行中状态。
pub struct CatDrag {
    pub id: String,
    /// 上一次触发换位时的累计位移，用于按 30pt 步长换位。
    pub base_dy: f32,
    pub moved: bool,
}

/// 关闭行为：0 = 关闭到托盘，1 = 直接退出，2 = 每次询问。由 on_close_request 读取。
pub static CLOSE_MODE: AtomicU8 = AtomicU8::new(0);
/// ask 模式下，on_close_request 置位，poll 读取后弹确认层。
pub static ASK_PENDING: AtomicBool = AtomicBool::new(false);

/// 已解锁的 Vault 的共享槽。
pub type VaultSlot = Arc<Mutex<Option<Vault>>>;

/// 条目编辑器状态（None = 未打开）。
pub struct EditorState {
    pub id: Option<String>,
    pub title: TextEdit,
    pub url: TextEdit,
    pub username: TextEdit,
    pub password: TextEdit,
    pub notes: TextEdit,
    pub tags: TextEdit,
    pub category_id: Option<String>,
    /// 条目类型（None = 内置 login）。
    pub type_id: Option<String>,
    /// 动态字段：按类型 field_defs 的 key 存值。
    pub custom: Vec<(String, TextEdit)>,
    /// 与 custom 对齐：protected 字段是否已点「显示」。
    pub revealed: Vec<bool>,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            id: None,
            title: TextEdit::new(""),
            url: TextEdit::new(""),
            username: TextEdit::new(""),
            password: TextEdit::new(""),
            notes: TextEdit::new(""),
            tags: TextEdit::new(""),
            category_id: None,
            type_id: None,
            custom: Vec::new(),
            revealed: Vec::new(),
        }
    }

    pub fn from_item(item: &Item, defs: &[FieldDef]) -> Self {
        let custom: Vec<(String, TextEdit)> = defs
            .iter()
            .map(|d| {
                let v = item
                    .custom_fields
                    .as_ref()
                    .and_then(|cf| cf.get(&d.key))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| match d.key.as_str() {
                        "url" => item.url.clone(),
                        "username" => item.username.clone(),
                        "password" | "api_key" => item.password.clone(),
                        _ => None,
                    })
                    .unwrap_or_default();
                (d.key.clone(), TextEdit::new(v))
            })
            .collect();
        Self {
            id: Some(item.id.clone()),
            title: TextEdit::new(item.title.clone()),
            url: TextEdit::new(item.url.clone().unwrap_or_default()),
            username: TextEdit::new(item.username.clone().unwrap_or_default()),
            password: TextEdit::new(item.password.clone().unwrap_or_default()),
            notes: TextEdit::new(item.notes.clone().unwrap_or_default()),
            tags: TextEdit::new(item.tags.clone().unwrap_or_default().join(", ")),
            category_id: item.category_id.clone(),
            type_id: item.type_id.clone(),
            revealed: vec![false; custom.len()],
            custom,
        }
    }

    fn text(edit: &TextEdit) -> String {
        edit.text.clone()
    }

    fn opt(edit: &TextEdit) -> Option<String> {
        let v = edit.text.trim().to_string();
        if v.is_empty() {
            None
        } else {
            Some(v)
        }
    }

    /// 构造（新建）或更新（编辑）用的 Item。
    pub fn to_item(&self, defs: &[FieldDef]) -> Item {
        let _ = defs;
        let tags: Vec<String> = self
            .tags
            .text
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let is_login = self.type_id.as_deref().map_or(true, |t| t == "login");
        let mut map = serde_json::Map::new();
        for (key, edit) in &self.custom {
            let v = edit.text.trim().to_string();
            if !v.is_empty() {
                map.insert(key.clone(), serde_json::Value::String(v));
            }
        }
        let api_key = map
            .get("api_key")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let (url, username, password, totp_secret) = if is_login {
            (
                Self::opt(&self.url),
                Self::opt(&self.username),
                Self::opt(&self.password),
                map.get("totp_secret")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
            )
        } else {
            // 非 login：固定列只保留 api_token 的 api_key 双写，其余全进 custom_fields。
            (None, None, api_key.clone(), None)
        };
        let custom_fields = if map.is_empty() {
            None
        } else {
            Some(serde_json::Value::Object(map))
        };
        Item {
            id: self.id.clone().unwrap_or_default(),
            title: Self::text(&self.title).trim().to_string(),
            url,
            username,
            password,
            notes: Self::opt(&self.notes),
            totp_secret,
            custom_fields,
            category_id: self.category_id.clone().or_else(|| {
                Some(
                    match self.type_id.as_deref() {
                        None | Some("login") => "login",
                        Some("api_token") => "api_token",
                        Some(_) => "custom",
                    }
                    .to_string(),
                )
            }),
            type_id: self.type_id.clone(),
            folder_id: None,
            tags: if tags.is_empty() { None } else { Some(tags) },
            icon: None,
            favorite: false,
            created_at: 0,
            updated_at: 0,
        }
    }
}

/// TOTP 新增表单。
pub struct TotpForm {
    pub issuer: TextEdit,
    pub account: TextEdit,
    pub secret: TextEdit,
    pub digits: TextEdit,
    pub period: TextEdit,
}

impl TotpForm {
    pub fn new() -> Self {
        Self {
            issuer: TextEdit::new(""),
            account: TextEdit::new(""),
            secret: TextEdit::new(""),
            digits: TextEdit::new("6"),
            period: TextEdit::new("30"),
        }
    }
}

/// 自定义类型字段编辑项。
pub struct FieldEdit {
    pub key: TextEdit,
    pub label: TextEdit,
    pub ty: String,
    pub required: bool,
    pub display: String,
}

impl FieldEdit {
    fn new() -> Self {
        Self {
            key: TextEdit::new(""),
            label: TextEdit::new(""),
            ty: "TEXT".to_string(),
            required: false,
            display: "plain".to_string(),
        }
    }

    fn from_def(d: &FieldDef) -> Self {
        Self {
            key: TextEdit::new(d.key.clone()),
            label: TextEdit::new(d.label.clone()),
            ty: d.field_type.clone(),
            required: d.required,
            display: d.display.clone(),
        }
    }
}

/// 自定义类型编辑器。
pub struct TypeEdit {
    pub id: Option<String>,
    pub name: TextEdit,
    pub fields: Vec<FieldEdit>,
}

/// 同步/恢复表单（0=坚果云，1=Gitee）。
pub struct SyncForm {
    pub provider: usize,
    pub a: TextEdit,
    pub b: TextEdit,
    pub c: TextEdit,
    pub d: TextEdit,
}

impl SyncForm {
    pub fn new() -> Self {
        Self {
            provider: 0,
            a: TextEdit::new(""),
            b: TextEdit::new(""),
            c: TextEdit::new(""),
            d: TextEdit::new(""),
        }
    }

    pub fn config(&self) -> SyncProviderConfig {
        if self.provider == 0 {
            SyncProviderConfig::Jianguo(JianguoConfig {
                username: self.a.text.trim().to_string(),
                password: self.b.text.clone(),
                base_dir: {
                    let v = self.c.text.trim();
                    if v.is_empty() { "passwd-sync".to_string() } else { v.to_string() }
                },
            })
        } else {
            SyncProviderConfig::Gitee(GiteeConfig {
                access_token: self.a.text.trim().to_string(),
                owner: self.b.text.trim().to_string(),
                repo: self.c.text.trim().to_string(),
                branch: {
                    let v = self.d.text.trim();
                    if v.is_empty() { "main".to_string() } else { v.to_string() }
                },
                sub_dir: "passwd-sync".to_string(),
            })
        }
    }
}

/// 命令面板（Ctrl+K）的一条结果。
#[derive(Clone, Debug)]
pub enum PaletteAction {
    Item(String),
    NewItem,
    Lock,
    GoPage(Page),
    Generate,
}

#[derive(Clone, Debug)]
pub struct PaletteEntry {
    pub label: String,
    pub hint: String,
    pub action: PaletteAction,
}

/// 密码生成器面板状态。
pub struct GenState {
    pub phrase: bool,
    pub length: usize,
    pub upper: bool,
    pub lower: bool,
    pub digits: bool,
    pub symbols: bool,
    pub avoid_ambiguous: bool,
    pub words: usize,
    pub capitalize: bool,
    pub separator: char,
    pub output: String,
    pub copied: bool,
}

impl GenState {
    fn new() -> Self {
        let mut s = Self {
            phrase: false,
            length: 20,
            upper: true,
            lower: true,
            digits: true,
            symbols: true,
            avoid_ambiguous: true,
            words: 6,
            capitalize: true,
            separator: '-',
            output: String::new(),
            copied: false,
        };
        s.output = generator::generate_password(&s.options());
        s
    }

    pub fn options(&self) -> PasswordOptions {
        PasswordOptions {
            length: self.length,
            lowercase: self.lower,
            uppercase: self.upper,
            digits: self.digits,
            symbols: self.symbols,
            avoid_ambiguous: self.avoid_ambiguous,
        }
    }

    pub fn entropy_bits(&self) -> f64 {
        if self.phrase {
            generator::passphrase_entropy_bits(self.words)
        } else {
            generator::password_entropy_bits(&self.options())
        }
    }
}

pub struct State {
    pub vault_path: PathBuf,
    pub status: String,
    pub items: Vec<ItemSummary>,
    pub categories: Vec<Category>,
    pub tags: Vec<String>,
    pub unlocked: bool,
    pub initialized: bool,
    pub busy: bool,
    pub page: Page,
    pub vault: VaultSlot,
    /// 后台任务 → UI 的消息队列。单槽会让并发任务互相覆盖（TOTP 列表曾被验证码消息挤掉）。
    pub inbox: Arc<Mutex<Vec<Msg>>>,
    pub waker: Option<Arc<dyn Fn() + Send + Sync>>,
    pub external_change: Arc<AtomicBool>,
    // 解锁
    pub password_edit: TextEdit,
    pub mnemonic_edit: TextEdit,
    pub use_mnemonic: bool,
    // 初始化
    pub setup_password_edit: TextEdit,
    pub setup_confirm_edit: TextEdit,
    pub new_mnemonic: Option<String>,
    // 列表
    pub search_edit: TextEdit,
    pub category_filter: Option<String>,
    pub tag_filter: Option<String>,
    // 详情/编辑器
    pub selected: Option<String>,
    pub detail: Option<Item>,
    /// 详情页是否明文显示密码（每次选中条目重置）。
    pub detail_reveal: bool,
    /// 最近一次复制的按钮 key：用于按钮上的「已复制」反馈。
    pub copied_key: Option<String>,
    /// 详情页标签输入框。
    pub tag_edit: TextEdit,
    /// 详情页「快速追加备注」输入框。
    pub note_edit: TextEdit,
    /// 备注里 `||保护内容||` 片段是否已点开（按分段序号）。
    pub note_revealed: HashSet<usize>,
    pub editor: Option<EditorState>,
    // TOTP
    pub totp: Vec<TotpEntrySummary>,
    pub totp_codes: Vec<(String, String)>,
    pub totp_form: Option<TotpForm>,
    // 审计
    pub audit: Option<SecurityAuditReport>,
    // 类型
    pub types: Vec<CustomTypeWithCount>,
    // 设置
    pub old_pw: TextEdit,
    pub new_pw: TextEdit,
    pub sync_form: SyncForm,
    pub protection: bool,
    // NM host
    pub ext_id_edit: TextEdit,
    pub nm_status: String,
    // 右键菜单：目标条目 id 与弹出点
    pub menu_item: Option<String>,
    pub menu_point: Option<PointerPress>,
    // TOTP URI 导入
    pub totp_uri: TextEdit,
    // 诊断信息
    pub diagnostics: String,
    // 关闭确认层
    pub confirm_close: bool,
    // 重置确认
    pub confirm_reset: bool,
    // 新分类名
    pub new_category_edit: TextEdit,
    // 自定义类型编辑器
    pub type_edit: Option<TypeEdit>,
    // favicon：host -> 已解码像素；tried 防止失败后反复请求
    pub favicons: HashMap<String, Pixels>,
    pub favicon_tried: HashSet<String>,
    pub favicon_dir: PathBuf,
    // 分类拖拽排序
    pub cat_drag: Option<CatDrag>,
    // 命令面板（Ctrl+K）
    pub palette_open: bool,
    pub palette_edit: TextEdit,
    pub palette_sel: usize,
    // 密码生成器
    pub gen: GenState,
    // 失焦锁定
    pub lock_on_blur: bool,
}

impl State {
    pub fn new() -> Self {
        let vault_path = resolve_vault_path();
        let initialized = LockedVault::open(&vault_path)
            .map(|v| v.is_initialized())
            .unwrap_or(false);
        let favicon_dir = favicon::dir(&vault_path);
        let mut s = Self {
            vault_path,
            status: if initialized {
                "请输入主密码解锁".to_string()
            } else {
                "创建你的密码库".to_string()
            },
            items: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            unlocked: false,
            initialized,
            busy: false,
            page: Page::List,
            vault: Arc::new(Mutex::new(None)),
            inbox: Arc::new(Mutex::new(Vec::new())),
            waker: None,
            external_change: Arc::new(AtomicBool::new(false)),
            password_edit: TextEdit::new(""),
            mnemonic_edit: TextEdit::new(""),
            use_mnemonic: false,
            setup_password_edit: TextEdit::new(""),
            setup_confirm_edit: TextEdit::new(""),
            new_mnemonic: None,
            search_edit: TextEdit::new(""),
            category_filter: None,
            tag_filter: None,
            selected: None,
            detail: None,
            detail_reveal: false,
            copied_key: None,
            tag_edit: TextEdit::new(""),
            note_edit: TextEdit::new(""),
            note_revealed: HashSet::new(),
            editor: None,
            totp: Vec::new(),
            totp_codes: Vec::new(),
            totp_form: None,
            audit: None,
            types: Vec::new(),
            old_pw: TextEdit::new(""),
            new_pw: TextEdit::new(""),
            sync_form: SyncForm::new(),
            protection: true,
            ext_id_edit: TextEdit::new(""),
            nm_status: String::new(),
            menu_item: None,
            menu_point: None,
            totp_uri: TextEdit::new(""),
            diagnostics: String::new(),
            confirm_close: false,
            confirm_reset: false,
            new_category_edit: TextEdit::new(""),
            type_edit: None,
            favicons: HashMap::new(),
            favicon_tried: HashSet::new(),
            favicon_dir,
            cat_drag: None,
            palette_open: false,
            palette_edit: TextEdit::new(""),
            palette_sel: 0,
            gen: GenState::new(),
            lock_on_blur: false,
        };

        if std::env::var("PASSWD_SYNC_LOAD").is_ok() {
            let password = std::env::var("PASSWD_MASTER_PASSWORD").unwrap_or_default();
            if let Msg::Loaded { items, categories, tags } = load_all(&s.vault_path, &password, &s.vault) {
                s.status = format!("已解锁，共 {} 条", items.len());
                s.items = items;
                s.categories = categories;
                s.tags = tags;
                s.unlocked = true;
                // 类型定义：详情页/编辑器按 field_defs 展示动态字段。
                if let Ok(guard) = s.vault.lock() {
                    if let Some(v) = guard.as_ref() {
                        s.types = v.list_custom_types_with_counts().unwrap_or_default();
                    }
                }
                // 离线走缓存，保证 headless 截图确定。
                s.load_cached_favicons();
                let select_title = std::env::var("PASSWD_SELECT_TITLE").ok();
                let select_first = std::env::var("PASSWD_SELECT_FIRST").is_ok();
                let target = select_title
                    .as_deref()
                    .and_then(|t| s.items.iter().find(|i| i.title.contains(t)))
                    .map(|i| i.id.clone())
                    .or_else(|| if select_first { s.items.first().map(|i| i.id.clone()) } else { None });
                if let Some(id) = target {
                    {
                        s.selected = Some(id.clone());
                        if let Ok(guard) = s.vault.lock() {
                            if let Some(v) = guard.as_ref() {
                                if let Ok(Some(item)) = v.get_item(&id) {
                                    s.detail = Some(item);
                                }
                            }
                        }
                    }
                }
            }
        }
        // 关闭行为（持久化文件）
        if let Ok(v) = std::fs::read_to_string(close_path(&s.vault_path)) {
            match v.trim() {
                "exit" => CLOSE_MODE.store(1, Ordering::SeqCst),
                "ask" => CLOSE_MODE.store(2, Ordering::SeqCst),
                _ => CLOSE_MODE.store(0, Ordering::SeqCst),
            }
        }
        // 失焦锁定（持久化文件，默认关闭）
        s.lock_on_blur = std::fs::read_to_string(lock_on_blur_path(&s.vault_path))
            .map(|v| v.trim() == "1")
            .unwrap_or(false);
        // 同步配置回填
        if let Some((provider, a, b, c, d)) = read_sync_config(&sync_config_path(&s.vault_path)) {
            s.sync_form.provider = provider;
            s.sync_form.a = TextEdit::new(a);
            s.sync_form.b = TextEdit::new(b);
            s.sync_form.c = TextEdit::new(c);
            s.sync_form.d = TextEdit::new(d);
        }
        // CI：指定页面截图
        if let Ok(page) = std::env::var("PASSWD_SNAP_PAGE") {
            let want_editor = page == "editor";
            s.page = match page.as_str() {
                "totp" => Page::Totp,
                "audit" => Page::Audit,
                "settings" => Page::Settings,
                "types" => Page::Types,
                "restore" => Page::Restore,
                "generator" => Page::Generator,
                _ => Page::List,
            };
            s.load_diagnostics();
            if let Ok(guard) = s.vault.lock() {
                if let Some(v) = guard.as_ref() {
                    if want_editor {
                        s.types = v.list_custom_types_with_counts().unwrap_or_default();
                    }
                    match s.page {
                        Page::Totp => {
                            s.totp = v.list_totp().unwrap_or_default();
                            for e in &s.totp {
                                if let Ok(c) = v.generate_totp_code(&e.id) {
                                    s.totp_codes.push((e.id.clone(), c.code));
                                }
                            }
                        }
                        Page::Audit => s.audit = v.security_audit().ok(),
                        Page::Types => {
                            s.types = v.list_custom_types_with_counts().unwrap_or_default()
                        }
                        _ => {}
                    }
                }
            }
            if want_editor {
                s.edit_selected();
            }
            if s.page == Page::Generator {
                if std::env::var("PASSWD_GEN_PHRASE").is_ok() {
                    s.gen_set_phrase(true);
                } else {
                    s.gen_regen();
                }
            }
            // CI：打开指定类型的字段编辑器（类型/必填/显示控件）。
            if let Ok(tid) = std::env::var("PASSWD_TYPE_EDIT") {
                let ct = s
                    .types
                    .iter()
                    .find(|c| c.custom_type.id == tid)
                    .map(|c| c.custom_type.clone());
                if let Some(ct) = ct {
                    s.start_type_edit(Some(ct));
                }
            }
        }
        // CI / 自动化：直接打开命令面板截图。
        if std::env::var("PASSWD_OPEN_PALETTE").is_ok() {
            s.open_palette();
        }
        s
    }

    fn spawn<F: FnOnce() -> Msg + Send + 'static>(&self, name: &str, f: F) {
        let Some(waker) = self.waker.clone() else { return };
        let inbox = Arc::clone(&self.inbox);
        let _ = rune::task::spawn(name, move || {
            let msg = f();
            if let Ok(mut queue) = inbox.lock() {
                queue.push(msg);
            }
            waker();
        });
    }

    // ===== favicon =====

    /// 从本地缓存同步加载 favicon（无网络，headless 截图也确定）。
    pub fn load_cached_favicons(&mut self) {
        let dir = self.favicon_dir.clone();
        let mut loaded = Vec::new();
        for item in &self.items {
            let Some(key) = item.url.as_deref().and_then(favicon::host_key) else {
                continue;
            };
            if self.favicons.contains_key(&key) {
                continue;
            }
            if let Some(bytes) = favicon::cached(&dir, &key) {
                if let Some((w, h, rgba)) = favicon::decode(&bytes) {
                    loaded.push((key, Pixels::from_rgba(w, h, rgba)));
                }
            }
        }
        for (key, pixels) in loaded {
            self.favicons.insert(key, pixels);
        }
    }

    /// 为还没有图标的条目起后台拉取任务（失败只记一次）。
    ///
    /// headless 冒烟只读本地缓存，避免截图受网络波动影响。
    pub fn request_missing_favicons(&mut self) {
        if std::env::var("PASSWD_SYNC_LOAD").is_ok() || std::env::var("PASSWD_HEADLESS").is_ok() {
            return;
        }
        let dir = self.favicon_dir.clone();
        let mut jobs: Vec<String> = Vec::new();
        for item in &self.items {
            let Some(key) = item.url.as_deref().and_then(favicon::host_key) else {
                continue;
            };
            if self.favicons.contains_key(&key) || self.favicon_tried.contains(&key) {
                continue;
            }
            self.favicon_tried.insert(key.clone());
            jobs.push(key);
        }
        for key in jobs {
            let dir = dir.clone();
            self.spawn("favicon", move || {
                let bytes = favicon::cached(&dir, &key)
                    .or_else(|| {
                        let fetched = favicon::fetch(&key);
                        if let Some(bytes) = &fetched {
                            favicon::store(&dir, &key, bytes);
                        }
                        fetched
                    })
                    .unwrap_or_default();
                Msg::Favicon { key, bytes }
            });
        }
    }

    // ===== 分类拖拽排序 =====

    pub fn begin_cat_drag(&mut self, id: String) {
        self.cat_drag = Some(CatDrag {
            id,
            base_dy: 0.0,
            moved: false,
        });
    }

    /// 按 30pt 步长与相邻同级分类换位；仅拖动自定义分类时调用。
    pub fn drag_cat(&mut self, dy: f32) {
        let Some(drag) = self.cat_drag.as_mut() else { return };
        const STEP: f32 = 16.0;
        let delta = dy - drag.base_dy;
        if delta.abs() < STEP {
            return;
        }
        let down = delta > 0.0;
        let id = drag.id.clone();
        if move_category(&mut self.categories, &id, down) {
            drag.base_dy += if down { STEP } else { -STEP };
            drag.moved = true;
        } else {
            // 已经到头，跟随指针避免回拉时反向跳动。
            drag.base_dy = dy;
        }
    }

    /// 结束拖拽：未取消且有移动时把顺序写回 vault。
    pub fn end_cat_drag(&mut self, cancelled: bool) {
        let Some(drag) = self.cat_drag.take() else { return };
        if cancelled || !drag.moved {
            return;
        }
        let ids: Vec<String> = self
            .categories
            .iter()
            .filter(|c| !c.is_system)
            .map(|c| c.id.clone())
            .collect();
        let mut status = None;
        if let Ok(guard) = self.vault.lock() {
            if let Some(v) = guard.as_ref() {
                status = Some(match v.reorder_categories(&ids) {
                    Ok(()) => "分类顺序已保存".to_string(),
                    Err(e) => format!("保存分类顺序失败: {e}"),
                });
            }
        }
        if let Some(text) = status {
            self.status = text;
        }
    }

    // ===== 初始化 / 解锁 =====
    pub fn create_vault(&mut self) {
        let pw = self.setup_password_edit.text.clone();
        let confirm = self.setup_confirm_edit.text.clone();
        if pw.len() < 8 {
            self.status = "主密码至少 8 位".to_string();
            return;
        }
        if pw != confirm {
            self.status = "两次输入的主密码不一致".to_string();
            return;
        }
        match vault::create_vault(&self.vault_path, &pw) {
            Ok(created) => {
                self.new_mnemonic = Some(created.mnemonic.clone());
                match created.vault.list_items() {
                    Ok(items) => {
                        self.items = items;
                        self.unlocked = true;
                        if let Ok(mut slot) = self.vault.lock() {
                            *slot = Some(created.vault);
                        }
                        self.load_meta();
                        self.status = "密码库已创建，请抄下恢复助记词".to_string();
                    }
                    Err(e) => self.status = format!("初始化失败: {e}"),
                }
            }
            Err(e) => self.status = format!("创建失败: {e}"),
        }
    }

    /// 助记词页「我已抄好」：进入主界面。
    ///
    /// 创建成功后先停在 setup_page 展示助记词（此时 initialized 仍为 false），
    /// 确认后置位，否则会一直停在初始化页且没有任何出口。
    pub fn finish_setup(&mut self) {
        self.initialized = true;
        self.new_mnemonic = None;
        self.page = Page::List;
        self.status = "密码库已创建，助记词请离线保存".to_string();
    }

    pub fn unlock(&mut self) {
        if self.busy {
            return;
        }
        let password = self.password_edit.text.clone();
        let mnemonic = self.mnemonic_edit.text.clone();
        let by_mnemonic = self.use_mnemonic;
        self.password_edit.replace_text("");
        self.mnemonic_edit.replace_text("");
        if (by_mnemonic && mnemonic.trim().is_empty()) || (!by_mnemonic && password.is_empty()) {
            self.status = "请输入凭据".to_string();
            return;
        }
        self.busy = true;
        self.status = "正在解锁…".to_string();
        let path = self.vault_path.clone();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-unlock", move || {
            let locked = match LockedVault::open(&path) {
                Ok(v) => v,
                Err(e) => return Msg::Failed(format!("打开密码库失败: {e}")),
            };
            let unlocked = if by_mnemonic {
                locked.unlock_with_mnemonic(&mnemonic)
            } else {
                locked.unlock_with_password(&password)
            };
            let v = match unlocked {
                Ok(v) => v,
                Err(_) => return Msg::Failed("凭据错误".to_string()),
            };
            let items = match v.list_items() {
                Ok(i) => i,
                Err(e) => return Msg::Failed(format!("读取条目失败: {e}")),
            };
            let categories = v.list_categories().unwrap_or_default();
            let tags = collect_tags(&items);
            if let Ok(mut slot) = vault.lock() {
                *slot = Some(v);
            }
            Msg::Loaded { items, categories, tags }
        });
    }

    /// 解锁后加载分类/标签（同步，数据小）。
    fn load_meta(&mut self) {
        if let Ok(guard) = self.vault.lock() {
            if let Some(v) = guard.as_ref() {
                self.categories = v.list_categories().unwrap_or_default();
            }
        }
        self.tags = collect_tags(&self.items);
    }

    pub fn refresh(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "正在读取…".to_string();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-refresh", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.list_items() {
                Ok(items) => Msg::Loaded {
                    tags: collect_tags(&items),
                    categories: v.list_categories().unwrap_or_default(),
                    items,
                },
                Err(e) => Msg::Error(format!("读取条目失败: {e}")),
            }
        });
    }

    pub fn lock(&mut self) {
        if let Ok(mut slot) = self.vault.lock() {
            *slot = None;
        }
        self.items.clear();
        self.categories.clear();
        self.tags.clear();
        self.unlocked = false;
        self.busy = false;
        self.selected = None;
        self.detail = None;
        self.detail_reveal = false;
        self.copied_key = None;
        self.note_revealed.clear();
        self.editor = None;
        self.palette_open = false;
        self.gen.output.clear();
        self.gen.copied = false;
        self.page = Page::List;
        self.status = "已锁定，请输入主密码解锁".to_string();
    }

    // ===== 命令面板（Ctrl+K）=====

    pub fn open_palette(&mut self) {
        self.palette_open = true;
        self.palette_edit.replace_text("");
        self.palette_sel = 0;
    }

    pub fn close_palette(&mut self) {
        self.palette_open = false;
        self.palette_edit.replace_text("");
        self.palette_sel = 0;
    }

    /// 当前查询下的结果：有输入时条目优先，空查询时动作 + 收藏/最近条目。
    pub fn palette_entries(&self) -> Vec<PaletteEntry> {
        let q = self.palette_edit.text.trim().to_lowercase();
        let actions = [
            ("新建条目", "Ctrl+N", PaletteAction::NewItem),
            ("密码生成器", "生成强密码 / 口令短语", PaletteAction::Generate),
            ("TOTP 验证码", "6 位动态码", PaletteAction::GoPage(Page::Totp)),
            ("安全审计", "评分 / 弱密码 / 重复密码", PaletteAction::GoPage(Page::Audit)),
            ("设置", "主密码 / 同步 / 防护", PaletteAction::GoPage(Page::Settings)),
            ("锁定密码库", "立即清除内存中的密钥", PaletteAction::Lock),
        ];
        let mut matched_actions: Vec<PaletteEntry> = Vec::new();
        for (label, hint, action) in actions {
            if q.is_empty()
                || label.to_lowercase().contains(&q)
                || hint.to_lowercase().contains(&q)
            {
                matched_actions.push(PaletteEntry {
                    label: label.to_string(),
                    hint: hint.to_string(),
                    action,
                });
            }
        }

        let mut candidates: Vec<&ItemSummary> = self
            .items
            .iter()
            .filter(|i| {
                if q.is_empty() {
                    return true;
                }
                let hay = format!(
                    "{} {} {} {}",
                    i.title,
                    i.username.clone().unwrap_or_default(),
                    i.url.clone().unwrap_or_default(),
                    i.tags.join(" ")
                )
                .to_lowercase();
                hay.contains(&q)
            })
            .collect();
        if q.is_empty() {
            // 收藏优先，其次最近修改。
            candidates.sort_by(|a, b| {
                b.favorite
                    .cmp(&a.favorite)
                    .then(b.updated_at.cmp(&a.updated_at))
            });
            candidates.truncate(6);
        } else {
            candidates.truncate(8);
        }
        let mut matched_items: Vec<PaletteEntry> = candidates
            .into_iter()
            .map(|i| PaletteEntry {
                label: i.title.clone(),
                hint: i
                    .username
                    .clone()
                    .or_else(|| i.url.clone())
                    .or_else(|| i.tags.first().cloned())
                    .unwrap_or_default(),
                action: PaletteAction::Item(i.id.clone()),
            })
            .collect();

        let mut out = if q.is_empty() {
            let mut out = matched_actions;
            out.append(&mut matched_items);
            out
        } else {
            matched_items.append(&mut matched_actions);
            matched_items
        };
        // 面板固定 8 行高，超出部分靠滚动，避免半行被裁掉。
        out.truncate(8);
        out
    }

    pub fn palette_move(&mut self, delta: isize) {
        let n = self.palette_entries().len();
        if n == 0 {
            self.palette_sel = 0;
            return;
        }
        let cur = self.palette_sel.min(n - 1) as isize;
        self.palette_sel = (cur + delta).rem_euclid(n as isize) as usize;
    }

    pub fn palette_activate(&mut self) {
        let entries = self.palette_entries();
        let Some(entry) = entries.get(self.palette_sel).cloned() else {
            self.close_palette();
            return;
        };
        self.close_palette();
        match entry.action {
            PaletteAction::Item(id) => {
                self.page = Page::List;
                self.search_edit.replace_text("");
                self.select(id);
            }
            PaletteAction::NewItem => {
                self.page = Page::List;
                self.start_new_item();
            }
            PaletteAction::Lock => self.lock(),
            PaletteAction::Generate => {
                self.page = Page::Generator;
                self.gen_regen();
            }
            PaletteAction::GoPage(page) => {
                self.page = page;
                match page {
                    Page::Totp => self.load_totp(),
                    Page::Audit => self.load_audit(),
                    Page::Types => self.load_types(),
                    _ => {}
                }
            }
        }
    }

    // ===== 密码生成器 =====

    pub fn gen_regen(&mut self) {
        self.gen.output = if self.gen.phrase {
            generator::generate_passphrase(self.gen.words, self.gen.separator, self.gen.capitalize)
        } else {
            generator::generate_password(&self.gen.options())
        };
        self.gen.copied = false;
    }

    pub fn gen_set_phrase(&mut self, phrase: bool) {
        self.gen.phrase = phrase;
        self.gen_regen();
    }

    pub fn gen_length(&mut self, delta: isize) {
        self.gen.length = (self.gen.length as isize + delta).clamp(8, 64) as usize;
        self.gen_regen();
    }

    pub fn gen_words(&mut self, delta: isize) {
        self.gen.words = (self.gen.words as isize + delta).clamp(3, 10) as usize;
        self.gen_regen();
    }

    pub fn gen_toggle(&mut self, which: u8) {
        match which {
            0 => self.gen.lower = !self.gen.lower,
            1 => self.gen.upper = !self.gen.upper,
            2 => self.gen.digits = !self.gen.digits,
            3 => self.gen.symbols = !self.gen.symbols,
            _ => self.gen.avoid_ambiguous = !self.gen.avoid_ambiguous,
        }
        self.gen_regen();
    }

    /// 把生成结果填进当前编辑器；没有编辑器就新开一条。
    pub fn gen_use_in_editor(&mut self) {
        if self.gen.output.is_empty() {
            self.gen_regen();
        }
        if self.editor.is_none() {
            self.start_new_item();
        }
        let pw = self.gen.output.clone();
        if let Some(edit) = self.editor.as_mut() {
            edit.password.replace_text(&pw);
        }
        self.page = Page::List;
        self.status = "已把生成的密码填入条目".to_string();
    }

    /// 编辑器里的「生成」按钮：沿用生成器当前选项，直接替换密码字段。
    pub fn editor_generate_password(&mut self) {
        let pw = if self.gen.phrase {
            generator::generate_passphrase(self.gen.words, self.gen.separator, self.gen.capitalize)
        } else {
            generator::generate_password(&self.gen.options())
        };
        let len = pw.chars().count();
        if let Some(edit) = self.editor.as_mut() {
            edit.password.replace_text(&pw);
        }
        self.status = format!("已生成 {len} 位密码");
    }

    // ===== 失焦锁定 =====

    pub fn set_lock_on_blur(&mut self, on: bool) {
        self.lock_on_blur = on;
        let _ = std::fs::write(
            lock_on_blur_path(&self.vault_path),
            if on { "1" } else { "0" },
        );
        self.status = if on {
            "离开窗口时自动锁定：已开启".to_string()
        } else {
            "离开窗口时自动锁定：已关闭".to_string()
        };
    }
    // ===== 条目 =====
    pub fn select(&mut self, id: String) {
        self.selected = Some(id.clone());
        self.detail = None;
        self.detail_reveal = false;
        self.copied_key = None;
        self.note_revealed.clear();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-detail", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.get_item(&id) {
                Ok(Some(item)) => Msg::Detail(item),
                Ok(None) => Msg::Error("条目不存在".into()),
                Err(e) => Msg::Error(format!("读取详情失败: {e}")),
            }
        });
    }

    pub fn start_new_item(&mut self) {
        self.editor = Some(EditorState::new());
    }

    pub fn edit_selected(&mut self) {
        if let Some(item) = &self.detail {
            let id = item.type_id.clone();
            let defs = self.type_defs(&id);
            self.editor = Some(EditorState::from_item(item, &defs));
        }
    }

    /// 右键菜单「编辑」：不依赖异步 detail，直接取条目并打开编辑器。
    pub fn edit_item_by_id(&mut self, id: &str) {
        let mut item = None;
        if let Ok(guard) = self.vault.lock() {
            if let Some(v) = guard.as_ref() {
                if self.types.is_empty() {
                    self.types = v.list_custom_types_with_counts().unwrap_or_default();
                }
                item = v.get_item(id).ok().flatten();
            }
        }
        if let Some(item) = item {
            let defs = self.type_defs(&item.type_id);
            self.selected = Some(item.id.clone());
            self.editor = Some(EditorState::from_item(&item, &defs));
            self.detail = Some(item);
        }
    }

    // close_menu 已在上方（菜单相关方法）定义。

    /// 某个类型的字段定义（None 视为 login）。
    pub fn type_defs(&self, type_id: &Option<String>) -> Vec<FieldDef> {
        let id = type_id.as_deref().unwrap_or("login");
        self.types
            .iter()
            .find(|t| t.custom_type.id == id)
            .map(|t| t.custom_type.field_defs.clone())
            .unwrap_or_default()
    }

    /// 切换编辑器里的条目类型，并按新类型 field_defs 重建动态字段（保留同 key 的值）。
    pub fn set_editor_type(&mut self, type_id: Option<String>) {
        let defs = self.type_defs(&type_id);
        if let Some(edit) = self.editor.as_mut() {
            let old: std::collections::HashMap<String, String> = edit
                .custom
                .iter()
                .map(|(k, e)| (k.clone(), e.text.clone()))
                .collect();
            edit.type_id = type_id;
            edit.custom = defs
                .iter()
                .map(|d| {
                    (
                        d.key.clone(),
                        TextEdit::new(old.get(&d.key).cloned().unwrap_or_default()),
                    )
                })
                .collect();
            edit.revealed = vec![false; edit.custom.len()];
        }
    }

    /// 切换第 i 个动态字段的明文/遮蔽显示。
    pub fn toggle_editor_reveal(&mut self, i: usize) {
        if let Some(edit) = self.editor.as_mut() {
            if let Some(flag) = edit.revealed.get_mut(i) {
                *flag = !*flag;
            }
        }
    }

    pub fn save_editor(&mut self) {
        let Some(editor) = self.editor.take() else { return };
        let defs = self.type_defs(&editor.type_id);
        let item = editor.to_item(&defs);
        if item.title.trim().is_empty() {
            self.status = "标题不能为空".to_string();
            self.editor = Some(editor);
            return;
        }
        let is_new = editor.id.is_none();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-save", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            let result = if is_new { v.add_item(item) } else { v.update_item(item).map(|_| String::new()) };
            match result {
                Ok(_) => match v.list_items() {
                    Ok(items) => Msg::Loaded {
                        tags: collect_tags(&items),
                        categories: v.list_categories().unwrap_or_default(),
                        items,
                    },
                    Err(e) => Msg::Error(format!("保存后读取失败: {e}")),
                },
                Err(e) => Msg::Error(format!("保存失败: {e}")),
            }
        });
    }

    pub fn delete_item(&mut self, id: String) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-delete", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.delete_item(&id) {
                Ok(()) => Msg::Deleted(id),
                Err(e) => Msg::Error(format!("删除失败: {e}")),
            }
        });
    }

    /// 详情页：切换收藏。
    pub fn toggle_favorite(&mut self) {
        let Some(mut item) = self.detail.clone() else { return };
        item.favorite = !item.favorite;
        self.selected = Some(item.id.clone());
        self.update_item_async(item);
    }

    /// 详情页：添加标签（Enter / 添加按钮）。
    pub fn add_tag(&mut self) {
        let tag = self.tag_edit.text.trim().to_string();
        if tag.is_empty() {
            return;
        }
        self.tag_edit.clear();
        let Some(mut item) = self.detail.clone() else { return };
        let tags = item.tags.get_or_insert_with(Vec::new);
        if tags.iter().any(|x| x == &tag) {
            return;
        }
        tags.push(tag);
        self.selected = Some(item.id.clone());
        self.update_item_async(item);
    }

    /// 详情页：移除标签。
    pub fn remove_tag(&mut self, tag: &str) {
        let Some(mut item) = self.detail.clone() else { return };
        let empty = item
            .tags
            .as_mut()
            .map(|tags| {
                tags.retain(|x| x != tag);
                tags.is_empty()
            })
            .unwrap_or(false);
        if empty {
            item.tags = None;
        }
        self.selected = Some(item.id.clone());
        self.update_item_async(item);
    }

    /// 备注 `||保护||` 片段：切换显示/隐藏。
    pub fn toggle_note_reveal(&mut self, i: usize) {
        if !self.note_revealed.remove(&i) {
            self.note_revealed.insert(i);
        }
    }

    /// 编辑器备注工具栏：把 Markdown 标记插到光标/选区处。
    pub fn insert_editor_note_snippet(&mut self, before: &str, after: &str) {
        let Some(edit) = self.editor.as_mut() else { return };
        let selected = edit.notes.selected().to_string();
        let text = if selected.is_empty() {
            format!("{before}{after}")
        } else {
            format!("{before}{selected}{after}")
        };
        edit.notes.insert(&text);
        if !after.is_empty() {
            let caret = edit.notes.range().0;
            edit.notes.set_caret(caret.saturating_sub(after.len()));
        }
    }

    /// 详情页备注工具栏：把 Markdown 标记插到光标/选区处。
    pub fn insert_note_snippet(&mut self, before: &str, after: &str) {
        let selected = self.note_edit.selected().to_string();
        let text = if selected.is_empty() {
            format!("{before}{after}")
        } else {
            format!("{before}{selected}{after}")
        };
        self.note_edit.insert(&text);
        // 把光标放回结束标记之前，点 🛡 后直接输入就会落在保护块内。
        if !after.is_empty() {
            let caret = self.note_edit.range().0;
            self.note_edit.set_caret(caret.saturating_sub(after.len()));
        }
    }

    /// 详情页「追加」：把备注带时间戳追加到条目末尾。
    pub fn append_note(&mut self) {
        let note = self.note_edit.text.trim().to_string();
        if note.is_empty() {
            return;
        }
        let Some(id) = self.selected.clone() else { return };
        self.note_edit.clear();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-quick-note", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.add_quick_note(&id, &note, "刚刚") {
                return Msg::Error(format!("追加备注失败: {e}"));
            }
            match v.list_items() {
                Ok(items) => Msg::Loaded {
                    tags: collect_tags(&items),
                    categories: v.list_categories().unwrap_or_default(),
                    items,
                },
                Err(e) => Msg::Error(format!("追加后读取失败: {e}")),
            }
        });
    }

    /// 更新条目后重新拉列表；Msg::Loaded 会同步刷新当前详情。
    fn update_item_async(&mut self, item: Item) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-update-item", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.update_item(item) {
                return Msg::Error(format!("更新失败: {e}"));
            }
            match v.list_items() {
                Ok(items) => Msg::Loaded {
                    tags: collect_tags(&items),
                    categories: v.list_categories().unwrap_or_default(),
                    items,
                },
                Err(e) => Msg::Error(format!("更新后读取失败: {e}")),
            }
        });
    }

    // ===== TOTP =====
    pub fn load_totp(&mut self) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-totp", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.list_totp() {
                Ok(entries) => Msg::Totp(entries),
                Err(e) => Msg::Error(format!("读取 TOTP 失败: {e}")),
            }
        });
    }

    pub fn refresh_totp_codes(&mut self) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-totp-codes", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            let mut codes = Vec::new();
            if let Ok(entries) = v.list_totp() {
                for e in entries {
                    if let Ok(c) = v.generate_totp_code(&e.id) {
                        codes.push((e.id.clone(), c.code));
                    }
                }
            }
            Msg::TotpCodes(codes)
        });
    }

    pub fn add_totp(&mut self) {
        let Some(form) = self.totp_form.take() else { return };
        let entry = TotpEntry {
            id: String::new(),
            issuer: form.issuer.text.trim().to_string(),
            account: form.account.text.trim().to_string(),
            secret: form.secret.text.trim().to_string(),
            algorithm: passwd_core::crypto::totp::TotpAlgorithm::Sha1,
            digits: form.digits.text.trim().parse().unwrap_or(6),
            period: form.period.text.trim().parse().unwrap_or(30),
            icon_color: None,
            icon_initial: None,
            favorite: false,
            created_at: 0,
            updated_at: 0,
            last_used_at: None,
            last_used_url: None,
        };
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-totp-add", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.add_totp(entry) {
                return Msg::Error(format!("添加失败: {e}"));
            }
            match v.list_totp() {
                Ok(entries) => Msg::Totp(entries),
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    pub fn delete_totp(&mut self, id: String) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-totp-del", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.delete_totp(&id) {
                return Msg::Error(format!("删除失败: {e}"));
            }
            match v.list_totp() {
                Ok(entries) => Msg::Totp(entries),
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    // ===== 审计 / 类型 =====
    pub fn load_audit(&mut self) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-audit", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.security_audit() {
                Ok(report) => Msg::Audit(Box::new(report)),
                Err(e) => Msg::Error(format!("审计失败: {e}")),
            }
        });
    }

    pub fn load_types(&mut self) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-types", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.list_custom_types_with_counts() {
                Ok(types) => Msg::Types(types),
                Err(e) => Msg::Error(format!("读取类型失败: {e}")),
            }
        });
    }

    pub fn delete_type(&mut self, id: String) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-type-del", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.delete_custom_type(&id) {
                return Msg::Error(format!("删除类型失败: {e}"));
            }
            match v.list_custom_types_with_counts() {
                Ok(types) => Msg::Types(types),
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    // ===== 设置 =====
    pub fn change_password(&mut self) {
        let old = self.old_pw.text.clone();
        let new = self.new_pw.text.clone();
        if new.len() < 8 {
            self.status = "新主密码至少 8 位".to_string();
            return;
        }
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-chpw", move || {
            let Ok(mut guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_mut() else { return Msg::Error("尚未解锁".into()) };
            match v.change_master_password(&old, &new) {
                Ok(()) => Msg::Error("主密码已修改".to_string()),
                Err(e) => Msg::Error(format!("修改失败: {e}")),
            }
        });
    }

    pub fn set_protection(&mut self, enabled: bool) {
        self.protection = enabled;
        let path = self.vault_path.clone();
        let flag = if enabled { "1" } else { "0" };
        let mirror = path.with_extension("protection.json");
        let _ = std::fs::write(&mirror, flag);
        if let Ok(guard) = self.vault.lock() {
            if let Some(v) = guard.as_ref() {
                let _ = security::set_device_meta(v.conn(), "brute_force_protection", flag);
            }
        }
    }

    pub fn sync_run(&mut self) {
        let config = self.sync_form.config();
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-sync", move || {
            let storage = match cloud::create_storage(&config) {
                Ok(s) => s,
                Err(e) => return Msg::Error(format!("配置错误: {e}")),
            };
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            match v.sync_with_cloud(storage.as_ref()) {
                Ok(stats) => Msg::Synced(format!(
                    "同步完成：上传 {} / 下载 {} / 应用 {}",
                    stats.uploaded, stats.downloaded, stats.applied
                )),
                Err(e) => Msg::Error(format!("同步失败: {e}")),
            }
        });
    }

    pub fn test_sync(&mut self) {
        let config = self.sync_form.config();
        self.spawn("passwd-sync-test", move || match cloud::create_storage(&config) {
            Ok(s) => match s.test_connection() {
                Ok(()) => Msg::Error("连接成功".to_string()),
                Err(e) => Msg::Error(format!("连接失败: {e}")),
            },
            Err(e) => Msg::Error(format!("配置错误: {e}")),
        });
    }

    pub fn restore(&mut self) {
        let password = self.password_edit.text.clone();
        let config = self.sync_form.config();
        let path = self.vault_path.clone();
        self.spawn("passwd-restore", move || {
            let storage = match cloud::create_storage(&config) {
                Ok(s) => s,
                Err(e) => return Msg::Error(format!("配置错误: {e}")),
            };
            match Vault::restore_from_cloud(&path, &password, storage.as_ref()) {
                Ok(v) => {
                    let n = v.list_items().map(|i| i.len()).unwrap_or(0);
                    Msg::Restored(format!("已从云端恢复 {n} 条"))
                }
                Err(e) => Msg::Error(format!("恢复失败: {e}")),
            }
        });
    }

    /// 危险操作的第一步：先要一次确认。
    pub fn request_reset(&mut self) {
        self.confirm_reset = true;
    }

    pub fn reset_vault(&mut self) {
        self.confirm_reset = false;
        if let Ok(mut slot) = self.vault.lock() {
            *slot = None;
        }
        let p = self.vault_path.clone();
        for f in [
            p.clone(),
            p.with_extension("db-shm"),
            p.with_extension("db-wal"),
            p.with_extension("db.lockout.json"),
            p.with_extension("db.protection.json"),
        ] {
            let _ = std::fs::remove_file(f);
        }
        self.items.clear();
        self.categories.clear();
        self.tags.clear();
        self.unlocked = false;
        self.initialized = false;
        self.selected = None;
        self.detail = None;
        self.status = "密码库已重置".to_string();
    }

    // ===== NM host =====
    pub fn register_nm_host(&mut self) {
        let ids: Vec<String> = self
            .ext_id_edit
            .text
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if ids.is_empty() {
            self.nm_status = "请先填写扩展 ID".to_string();
            return;
        }
        let data_dir = self
            .vault_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        self.spawn("passwd-nm", move || {
            match std::env::current_exe() {
                Ok(exe) => match crate::nm::register(&data_dir, &exe, &ids, true, true) {
                    Ok(json) => Msg::Nm(format!("已注册：{}", json.display())),
                    Err(e) => Msg::Nm(format!("注册失败：{e}")),
                },
                Err(e) => Msg::Nm(format!("无法获取 EXE 路径：{e}")),
            }
        });
    }

    pub fn close_menu(&mut self) {
        self.menu_item = None;
        self.menu_point = None;
    }

    /// 切换关闭行为（0 tray / 1 exit / 2 ask），持久化到 close_behavior.txt。
    pub fn set_close_mode(&mut self, mode: u8) {
        CLOSE_MODE.store(mode, Ordering::SeqCst);
        let label = match mode {
            1 => "exit",
            2 => "ask",
            _ => "tray",
        };
        let _ = std::fs::write(close_path(&self.vault_path), label);
        self.status = match mode {
            1 => "关闭按钮将直接退出".to_string(),
            2 => "关闭按钮将每次询问".to_string(),
            _ => "关闭按钮将最小化到托盘".to_string(),
        };
    }

    /// 新增分类（顶级）。
    pub fn add_category(&mut self) {
        let name = self.new_category_edit.text.trim().to_string();
        if name.is_empty() {
            self.status = "请输入分类名".to_string();
            return;
        }
        self.new_category_edit.replace_text("");
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-cat-add", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.create_category(&name, None, None, false) {
                return Msg::Error(format!("添加分类失败: {e}"));
            }
            match v.list_items() {
                Ok(items) => Msg::Loaded {
                    tags: collect_tags(&items),
                    categories: v.list_categories().unwrap_or_default(),
                    items,
                },
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    /// 打开类型编辑器（None = 新建）。
    pub fn start_type_edit(&mut self, ct: Option<CustomType>) {
        self.type_edit = Some(match ct {
            Some(ct) => TypeEdit {
                id: Some(ct.id.clone()),
                name: TextEdit::new(ct.name.clone()),
                fields: ct.field_defs.iter().map(FieldEdit::from_def).collect(),
            },
            None => TypeEdit {
                id: None,
                name: TextEdit::new(""),
                fields: Vec::new(),
            },
        });
    }

    /// 循环切换字段类型。
    pub fn cycle_field_type(&mut self, i: usize) {
        const TYPES: &[&str] = &["TEXT", "PASSWORD", "SECRET", "URL", "MULTISELECT", "BOOLEAN"];
        if let Some(edit) = self.type_edit.as_mut() {
            if let Some(f) = edit.fields.get_mut(i) {
                let pos = TYPES.iter().position(|t| *t == f.ty).unwrap_or(0);
                f.ty = TYPES[(pos + 1) % TYPES.len()].to_string();
            }
        }
    }

    pub fn toggle_field_required(&mut self, i: usize) {
        if let Some(edit) = self.type_edit.as_mut() {
            if let Some(f) = edit.fields.get_mut(i) {
                f.required = !f.required;
            }
        }
    }

    pub fn toggle_field_display(&mut self, i: usize) {
        if let Some(edit) = self.type_edit.as_mut() {
            if let Some(f) = edit.fields.get_mut(i) {
                f.display = if f.display == "plain" {
                    "protected".to_string()
                } else {
                    "plain".to_string()
                };
            }
        }
    }

    pub fn add_type_field(&mut self) {
        if let Some(edit) = self.type_edit.as_mut() {
            edit.fields.push(FieldEdit::new());
        }
    }

    pub fn remove_type_field(&mut self, i: usize) {
        if let Some(edit) = self.type_edit.as_mut() {
            if i < edit.fields.len() {
                edit.fields.remove(i);
            }
        }
    }

    /// 保存自定义类型（新建或更新）。
    pub fn save_type(&mut self) {
        let Some(edit) = self.type_edit.take() else { return };
        let name = edit.name.text.trim().to_string();
        if name.is_empty() {
            self.status = "类型名不能为空".to_string();
            self.type_edit = Some(edit);
            return;
        }
        let is_new = edit.id.is_none();
        let now = now_ms();
        let ct = CustomType {
            id: edit.id.clone().unwrap_or_default(),
            name,
            icon: "key-round".to_string(),
            color: "#3b82f6".to_string(),
            field_defs: edit
                .fields
                .iter()
                .filter(|f| !f.key.text.trim().is_empty())
                .map(|f| FieldDef {
                    key: f.key.text.trim().to_string(),
                    label: f.label.text.trim().to_string(),
                    field_type: f.ty.clone(),
                    required: f.required,
                    placeholder: None,
                    default_value: None,
                    options: None,
                    ref_type_id: None,
                    display: f.display.clone(),
                })
                .collect(),
            builtin: false,
            sort_order: 0,
            created_at: now,
            updated_at: now,
        };
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-type-save", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            let res = if is_new {
                v.create_custom_type(ct)
            } else {
                v.update_custom_type(ct)
            };
            if let Err(e) = res {
                return Msg::Error(format!("保存类型失败: {e}"));
            }
            match v.list_custom_types_with_counts() {
                Ok(types) => Msg::Types(types),
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    /// 删除分类。
    pub fn delete_category(&mut self, id: String) {
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-cat-del", move || {
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.delete_category(&id) {
                return Msg::Error(format!("删除分类失败: {e}"));
            }
            match v.list_items() {
                Ok(items) => Msg::Loaded {
                    tags: collect_tags(&items),
                    categories: v.list_categories().unwrap_or_default(),
                    items,
                },
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }

    /// 保存同步配置到 sync_config.txt。
    pub fn save_sync_config(&self) {
        let f = &self.sync_form;
        let body = format!(
            "provider={}
a={}
b={}
c={}
d={}
",
            f.provider, f.a.text, f.b.text, f.c.text, f.d.text
        );
        let _ = std::fs::write(sync_config_path(&self.vault_path), body);
    }

    /// 诊断信息（路径、文件大小、条目/分类/类型数量）。
    pub fn load_diagnostics(&mut self) {
        let size = std::fs::metadata(&self.vault_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let mut lines = vec![
            format!("vault: {}", self.vault_path.display()),
            format!("大小: {} KB", size / 1024),
            format!("条目: {} · 分类: {}", self.items.len(), self.categories.len()),
        ];
        if let Ok(guard) = self.vault.lock() {
            if let Some(v) = guard.as_ref() {
                let unsynced = v.unsynced_count().unwrap_or(0);
                lines.push(format!("未同步操作: {unsynced}"));
                if let Ok(types) = v.list_custom_types_with_counts() {
                    lines.push(format!("自定义类型: {}", types.len()));
                }
            }
        }
        self.diagnostics = lines.join("\n");
    }

    /// 从 otpauth:// URI 导入 TOTP。
    pub fn import_totp_uri(&mut self) {
        let uri = self.totp_uri.text.trim().to_string();
        if uri.is_empty() {
            self.status = "请粘贴 otpauth:// URI".to_string();
            return;
        }
        self.totp_uri.replace_text("");
        let vault = Arc::clone(&self.vault);
        self.spawn("passwd-totp-uri", move || {
            let entry = match Vault::parse_totp_uri(&uri) {
                Ok(e) => e,
                Err(e) => return Msg::Error(format!("URI 解析失败: {e}")),
            };
            let Ok(guard) = vault.lock() else { return Msg::Error("密码库忙".into()) };
            let Some(v) = guard.as_ref() else { return Msg::Error("尚未解锁".into()) };
            if let Err(e) = v.add_totp(entry) {
                return Msg::Error(format!("导入失败: {e}"));
            }
            match v.list_totp() {
                Ok(entries) => Msg::Totp(entries),
                Err(e) => Msg::Error(format!("读取失败: {e}")),
            }
        });
    }
}

/// 密码强度标签（长度 + 字符类别）。
pub fn password_strength(p: &str) -> &'static str {
    let mut classes = 0;
    if p.chars().any(|c| c.is_lowercase()) { classes += 1; }
    if p.chars().any(|c| c.is_uppercase()) { classes += 1; }
    if p.chars().any(|c| c.is_ascii_digit()) { classes += 1; }
    if p.chars().any(|c| !c.is_alphanumeric()) { classes += 1; }
    let score = p.len() + classes * 4;
    if score >= 24 { "强" } else if score >= 16 { "中" } else { "弱" }
}

pub fn close_path(vault_path: &Path) -> PathBuf {
    vault_path.with_file_name("close_behavior.txt")
}

/// 失焦锁定的持久化文件：`1` 开启，`0`/缺失关闭。
pub fn lock_on_blur_path(vault_path: &Path) -> PathBuf {
    vault_path.with_file_name("lock_on_blur.txt")
}

pub fn sync_config_path(vault_path: &Path) -> PathBuf {
    vault_path.with_file_name("sync_config.txt")
}

fn read_sync_config(path: &Path) -> Option<(usize, String, String, String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut provider = 0usize;
    let (mut a, mut b, mut c, mut d) = (String::new(), String::new(), String::new(), String::new());
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("provider=") {
            provider = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("a=") {
            a = v.to_string();
        } else if let Some(v) = line.strip_prefix("b=") {
            b = v.to_string();
        } else if let Some(v) = line.strip_prefix("c=") {
            c = v.to_string();
        } else if let Some(v) = line.strip_prefix("d=") {
            d = v.to_string();
        }
    }
    Some((provider, a, b, c, d))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn collect_tags(items: &[ItemSummary]) -> Vec<String> {
    let mut tags: Vec<String> = items.iter().flat_map(|i| i.tags.clone()).collect();
    tags.sort();
    tags.dedup();
    tags
}

pub fn resolve_vault_path() -> PathBuf {
    if let Ok(dir) = std::env::var("PASSWD_DATA_DIR") {
        return PathBuf::from(dir).join("vault.db");
    }
    match dirs::data_dir() {
        Some(d) => d.join("passwd").join("vault.db"),
        None => PathBuf::from(".data").join("vault.db"),
    }
}

fn load_all(path: &Path, password: &str, vault_slot: &VaultSlot) -> Msg {
    let locked = match LockedVault::open(path) {
        Ok(v) => v,
        Err(e) => return Msg::Failed(format!("打开密码库失败: {e}")),
    };
    let v = match locked.unlock_with_password(password) {
        Ok(v) => v,
        Err(_) => return Msg::Failed("主密码错误".to_string()),
    };
    let items = match v.list_items() {
        Ok(i) => i,
        Err(e) => return Msg::Failed(format!("读取条目失败: {e}")),
    };
    let categories = v.list_categories().unwrap_or_default();
    let tags = collect_tags(&items);
    if let Ok(mut slot) = vault_slot.lock() {
        *slot = Some(v);
    }
    Msg::Loaded { items, categories, tags }
}

/// vault.db 及其 WAL/SHM 的 mtime。
pub fn vault_mtime(path: &Path) -> Option<std::time::SystemTime> {
    let mut latest = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    for suffix in ["db-wal", "db-shm"] {
        if let Ok(meta) = std::fs::metadata(path.with_extension(suffix)) {
            if let Ok(t) = meta.modified() {
                if t > latest {
                    latest = t;
                }
            }
        }
    }
    Some(latest)
}

/// 专用线程轮询 vault.db（外部进程写入后刷新）。
pub fn spawn_vault_watcher(
    path: PathBuf,
    flag: Arc<AtomicBool>,
    waker: Arc<dyn Fn() + Send + Sync>,
) {
    let _ = std::thread::Builder::new()
        .name("passwd-vault-watch".to_string())
        .spawn(move || {
            let mut last = vault_mtime(&path);
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let current = vault_mtime(&path);
                if current != last {
                    last = current;
                    flag.store(true, Ordering::SeqCst);
                    waker();
                }
            }
        });
}

/// 应用 Msg 到 State（每帧 poll 调用）。
pub fn apply_msg(s: &mut State, msg: Msg) -> bool {
    s.busy = false;
    match msg {
        Msg::Loaded { items, categories, tags } => {
            s.status = format!("已解锁，共 {} 条", items.len());
            s.items = items;
            s.categories = categories;
            s.tags = tags;
            s.unlocked = true;
            // 类型定义用于编辑器的动态字段。
            if let Ok(guard) = s.vault.lock() {
                if let Some(v) = guard.as_ref() {
                    s.types = v.list_custom_types_with_counts().unwrap_or_default();
                }
            }
            if let Some(f) = s.category_filter.clone() {
                if !s.categories.iter().any(|c| c.id == f) {
                    s.category_filter = None;
                }
            }
            s.load_cached_favicons();
            s.request_missing_favicons();
            // 解锁瞬间就停在 TOTP 页时，补一次加载（导航回调可能早于解锁完成）。
            if s.page == Page::Totp {
                s.load_totp();
            }
            if let Some(sel) = s.selected.clone() {
                if !s.items.iter().any(|i| i.id == sel) {
                    s.selected = None;
                    s.detail = None;
                }
            }
            // 保存/刷新后详情要跟着更新，避免列表已是新标题、详情还是旧的。
            if let Some(id) = s.selected.clone() {
                if let Ok(guard) = s.vault.lock() {
                    if let Some(v) = guard.as_ref() {
                        if let Ok(Some(item)) = v.get_item(&id) {
                            s.detail = Some(item);
                        }
                    }
                }
            }
        }
        Msg::Favicon { key, bytes } => {
            if !bytes.is_empty() {
                if let Some((w, h, rgba)) = favicon::decode(&bytes) {
                    s.favicons.insert(key, Pixels::from_rgba(w, h, rgba));
                }
            }
        }
        Msg::Failed(reason) => {
            s.status = reason;
            s.items.clear();
        }
        Msg::Error(reason) => s.status = reason,
        Msg::Nm(text) => s.nm_status = text,
        Msg::Detail(item) => s.detail = Some(item),
        Msg::Deleted(id) => {
            s.items.retain(|i| i.id != id);
            if s.selected.as_deref() == Some(id.as_str()) {
                s.selected = None;
                s.detail = None;
            }
            s.status = format!("已删除，共 {} 条", s.items.len());
        }
        Msg::Mnemonic(m) => s.new_mnemonic = Some(m),
        Msg::Totp(entries) => {
            s.totp = entries;
            // 新增/导入/删除后立即重算验证码，不用再点「刷新」。
            s.refresh_totp_codes();
        }
        Msg::TotpCodes(codes) => s.totp_codes = codes,
        Msg::Audit(report) => s.audit = Some(*report),
        Msg::Types(types) => s.types = types,
        Msg::Synced(text) | Msg::Restored(text) => s.status = text,
    }
    true
}

/// 把分类在其同级（同 parent、非系统）中上/下移一位。返回是否真的移动了。
pub fn move_category(cats: &mut Vec<Category>, id: &str, down: bool) -> bool {
    let Some(pos) = cats.iter().position(|c| c.id == id) else {
        return false;
    };
    if cats[pos].is_system {
        return false;
    }
    let parent = cats[pos].parent_id.clone();
    let sibling = |c: &Category| c.parent_id == parent && !c.is_system;
    let target = if down {
        ((pos + 1)..cats.len()).find(|&i| sibling(&cats[i]))
    } else {
        (0..pos).rev().find(|&i| sibling(&cats[i]))
    };
    let Some(target) = target else {
        return false;
    };
    cats.swap(pos, target);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fd(key: &str, label: &str, ty: &str, display: &str) -> FieldDef {
        FieldDef {
            key: key.to_string(),
            label: label.to_string(),
            field_type: ty.to_string(),
            required: false,
            placeholder: None,
            default_value: None,
            options: None,
            ref_type_id: None,
            display: display.to_string(),
        }
    }

    fn cat(id: &str, parent: Option<&str>, system: bool) -> Category {
        Category {
            id: id.to_string(),
            parent_id: parent.map(|p| p.to_string()),
            name: id.to_string(),
            icon: None,
            sort_order: 0,
            is_system: system,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn ids(cats: &[Category]) -> Vec<&str> {
        cats.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn reorder_categories_persists_sort_order() {
        let dir = std::env::temp_dir().join(format!(
            "passwd-rune-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let path = dir.join("vault.db");
        let created = passwd_core::vault::create_vault(&path, "test-password").expect("vault");
        let v = created.vault;
        let a = v.create_category("A", None, None, false).expect("A");
        let b = v.create_category("B", None, None, false).expect("B");
        v.reorder_categories(&[b.id.clone(), a.id.clone()])
            .expect("reorder");
        let names: Vec<String> = v
            .list_categories()
            .expect("list")
            .into_iter()
            .filter(|c| !c.is_system)
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["B", "A"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn category_drag_reorders_only_siblings() {
        let mut cats = vec![
            cat("login", None, true),
            cat("a", None, false),
            cat("b", None, false),
            cat("c", None, false),
            cat("child", Some("a"), false),
            cat("child2", Some("a"), false),
        ];
        assert!(move_category(&mut cats, "a", true));
        assert_eq!(
            ids(&cats),
            ["login", "b", "a", "c", "child", "child2"]
        );
        // 不能越过系统分类
        assert!(!move_category(&mut cats, "b", false));
        // 顶级分类不会跨过别的父级的子分类
        assert!(!move_category(&mut cats, "c", true));
        // 子分类只在兄弟之间移动
        assert!(move_category(&mut cats, "child2", false));
        assert_eq!(
            ids(&cats),
            ["login", "b", "a", "c", "child2", "child"]
        );
        // 已经到了最后
        assert!(!move_category(&mut cats, "c", true));
    }

    #[test]
    fn login_editor_writes_fixed_columns() {
        let mut e = EditorState::new();
        e.title = TextEdit::new("GitHub");
        e.username = TextEdit::new("octocat");
        e.password = TextEdit::new("s3cret");
        e.url = TextEdit::new("https://github.com");
        e.tags = TextEdit::new("dev, ci");
        let item = e.to_item(&[]);
        assert_eq!(item.title, "GitHub");
        assert_eq!(item.username.as_deref(), Some("octocat"));
        assert_eq!(item.password.as_deref(), Some("s3cret"));
        assert_eq!(item.url.as_deref(), Some("https://github.com"));
        assert_eq!(item.category_id.as_deref(), Some("login"));
        assert_eq!(item.tags, Some(vec!["dev".to_string(), "ci".to_string()]));
        assert!(item.type_id.is_none());
        assert!(item.custom_fields.is_none());
    }

    #[test]
    fn typed_editor_writes_type_id_and_custom_fields() {
        let defs = vec![
            fd("provider", "服务商", "TEXT", "plain"),
            fd("api_key", "API Key", "SECRET", "protected"),
            fd("base_url", "Base URL", "URL", "plain"),
        ];
        let mut e = EditorState::new();
        e.title = TextEdit::new("OpenAI API");
        e.type_id = Some("api_token".to_string());
        e.custom = vec![
            ("provider".to_string(), TextEdit::new("OpenAI")),
            ("api_key".to_string(), TextEdit::new("sk-demo")),
            (
                "base_url".to_string(),
                TextEdit::new("https://api.openai.com/v1"),
            ),
            ("organization".to_string(), TextEdit::new("")),
        ];
        let item = e.to_item(&defs);
        assert_eq!(item.type_id.as_deref(), Some("api_token"));
        assert_eq!(item.category_id.as_deref(), Some("api_token"));
        let cf = item.custom_fields.expect("custom_fields");
        assert_eq!(cf.get("provider").and_then(|v| v.as_str()), Some("OpenAI"));
        assert_eq!(cf.get("api_key").and_then(|v| v.as_str()), Some("sk-demo"));
        // 空值不写入 custom_fields
        assert!(cf.get("organization").is_none());
        // api_key 双写固定列，旧读取路径仍可用
        assert_eq!(item.password.as_deref(), Some("sk-demo"));
        assert!(item.username.is_none());
        assert!(item.url.is_none());
    }

    #[test]
    fn from_item_prefills_dynamic_fields() {
        let defs = vec![
            fd("api_key", "API Key", "SECRET", "protected"),
            fd("provider", "服务商", "TEXT", "plain"),
        ];
        let item = Item {
            id: "x".into(),
            title: "OpenAI API".into(),
            url: None,
            username: None,
            password: Some("sk-fallback".into()),
            notes: None,
            totp_secret: None,
            custom_fields: Some(serde_json::json!({ "provider": "OpenAI" })),
            category_id: Some("api_token".into()),
            type_id: Some("api_token".into()),
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: 0,
            updated_at: 0,
        };
        let e = EditorState::from_item(&item, &defs);
        assert_eq!(e.type_id.as_deref(), Some("api_token"));
        assert_eq!(e.custom.len(), 2);
        // custom_fields 缺失时回落到固定列（api_key <- password）
        assert_eq!(e.custom[0].1.text, "sk-fallback");
        assert_eq!(e.custom[1].1.text, "OpenAI");
    }
}
