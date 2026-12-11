use crate::crypto::keyslot::{KeySlotCollection, Error as KeySlotError};
use crate::crypto::totp::{self, TotpConfig};
use crate::security;
use crate::storage::{db::Database, item_repo, category_repo, custom_type_repo, keyslot_repo, totp_repo};
use crate::sync::{self, cloud, cloud::CloudStorage, SyncEngine, SyncStats};
use lru::LruCache;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Mutex;

/// 解密内容 LRU 池容量：足够覆盖"最近浏览"的工作集，同时封顶内存占用
const ITEM_CACHE_CAPACITY: usize = 32;

/// 已解锁的 Vault, 持有主密钥
pub struct Vault {
    db: Database,
    master_key: [u8; 32],
    /// 解密内容 LRU 池：详情面板反复查看同一条目时避免重复 ChaCha20 解密。
    /// - 容量固定 32 条（约百 KB 级明文），超出淘汰最久未访问
    /// - 写路径（update/delete/move）同步失效或刷新对应条目
    /// - 同步 replay 直接写 items 表，sync 后全量清空
    /// - 锁定时 Vault 被 lock(self) 消费，池随结构体一起销毁（主密钥同时销毁）
    item_cache: Mutex<LruCache<String, item_repo::Item>>,
}

/// 锁定的 Vault, 未解密
pub struct LockedVault {
    db: Database,
}

impl LockedVault {
    /// 打开已有 vault 文件
    pub fn open(path: &Path) -> Result<Self, VaultError> {
        let db = Database::open(path)?;
        Ok(Self { db })
    }

    /// 用主密码解锁
    pub fn unlock_with_password(self, password: &str) -> Result<Vault, VaultError> {
        let collection = keyslot_repo::load_keyslots(self.db.conn())?;
        let master_key = collection.unlock_with_master_password(password.as_bytes())?;
        let vault = Vault::with_key(self.db, master_key);
        // 兼容旧库：升级前创建的 vault 没有系统分类，解锁时补种（幂等）
        seed_system_categories(&vault);
        // 兼容旧库：升级前创建的 vault 没有预置自定义类型，解锁时补种（幂等）
        seed_builtin_custom_types(&vault);
        // 兼容旧库：自定义文件夹一次性迁移为标签（device_meta 幂等标记）
        migrate_folders_to_tags(&vault);
        // 兼容旧库：放宽内置 api_token 的「服务商」必填（幂等标记）
        relax_api_token_provider_required(&vault);
        Ok(vault)
    }

    /// 用助记词解锁
    pub fn unlock_with_mnemonic(self, mnemonic: &str) -> Result<Vault, VaultError> {
        let collection = keyslot_repo::load_keyslots(self.db.conn())?;
        let master_key = collection.unlock_with_mnemonic(mnemonic)?;
        let vault = Vault::with_key(self.db, master_key);
        // 兼容旧库：解锁时补种系统分类（幂等）
        seed_system_categories(&vault);
        // 兼容旧库：解锁时补种预置自定义类型（幂等）
        seed_builtin_custom_types(&vault);
        migrate_folders_to_tags(&vault);
        // 兼容旧库：放宽内置 api_token 的「服务商」必填（幂等标记）
        relax_api_token_provider_required(&vault);
        Ok(vault)
    }

    /// 检查是否已初始化 (有密钥槽)
    pub fn is_initialized(&self) -> bool {
        let count: i64 = self.db.conn()
            .query_row("SELECT COUNT(*) FROM key_slots WHERE enabled=1", [], |row| row.get(0))
            .unwrap_or(0);
        count > 0
    }

    /// 检查是否为空库（items 表无有效记录）
    /// 用于判断是否可以安全覆盖（如卸载残留或错误创建的空库）
    pub fn is_empty_vault(&self) -> Result<bool, VaultError> {
        let count: i64 = self.db.conn()
            .query_row("SELECT COUNT(*) FROM items WHERE deleted_at IS NULL", [], |row| row.get(0))
            .map_err(VaultError::Db)?;
        Ok(count == 0)
    }
}

/// 创建新 vault 的结果
pub struct NewVault {
    pub vault: Vault,
    pub mnemonic: String,
}

/// 创建新 vault
pub fn create_vault(path: &Path, master_password: &str) -> Result<NewVault, VaultError> {
    let db = Database::open(path)?;
    let (collection, mnemonic) = KeySlotCollection::new_with_master_and_recovery(master_password.as_bytes())?;
    keyslot_repo::save_keyslots(db.conn(), &collection)?;
    let master_key = collection.unlock_with_master_password(master_password.as_bytes())?;
    // 记录主密码修改时间到 device_meta
    let now = now_ms().to_string();
    let _ = security::set_device_meta(db.conn(), "master_password_changed_at", &now);
    // 预置系统分类
    let vault = Vault::with_key(db, master_key);
    seed_system_categories(&vault);
    seed_builtin_custom_types(&vault);
    Ok(NewVault {
        vault,
        mnemonic,
    })
}

/// 预置系统分类（is_system=1），仅用于全新创建的 vault
///
/// 系统分类固定：登录、API Token、信用卡、身份信息、安全笔记、附件。
/// 它们随 op_log 同步到其他设备，保证各处分类一致。
/// 已存在同名分类时跳过（幂等）。
fn seed_system_categories(vault: &Vault) {
    const SYSTEM_CATEGORIES: &[(&str, &str)] = &[
        ("login", "登录"),
        ("api_token", "API Token"),
        ("card", "信用卡"),
        ("identity", "身份信息"),
        ("note", "安全笔记"),
        ("attachment", "附件"),
    ];
    for (id, name) in SYSTEM_CATEGORIES {
        // 幂等：已存在则跳过
        if category_repo::get_category(vault.db.conn(), id)
            .ok()
            .flatten()
            .is_some()
        {
            continue;
        }
        let now = now_ms();
        let cat = category_repo::Category {
            id: (*id).to_string(),
            parent_id: None,
            name: (*name).to_string(),
            icon: None,
            sort_order: 0,
            is_system: true,
            created_at: now,
            updated_at: now,
        };
        if let Err(e) = category_repo::insert_category(vault.db.conn(), &cat) {
            tracing::warn!("failed to seed system category {}: {}", id, e);
            continue;
        }
        vault.try_record_category_upsert(&cat);
    }
}

/// 预置自定义类型（builtin=1）：登录密码 / API Token
///
/// 这两个类型与系统分类同 ID 对齐（"login" / "api_token"），条目通过 `type_id`
/// 引用；字段定义保存到 `custom_types.field_defs`（JSON）。
/// 预置类型不可删除（`delete()` 拒绝 builtin=1），但允许改名/改图标/改字段顺序，
/// 以满足用户自定义偏好；内置 ID 始终为 "login" 和 "api_token"。
/// 幂等：同 ID 已存在则跳过，不覆盖用户改动。
fn seed_builtin_custom_types(vault: &Vault) {
    use crate::storage::custom_type_repo::{CustomType, FieldDef};

    fn fd(key: &str, label: &str, ty: &str, required: bool, display: &str) -> FieldDef {
        FieldDef {
            key: key.to_string(),
            label: label.to_string(),
            field_type: ty.to_string(),
            required,
            placeholder: None,
            default_value: None,
            options: None,
            ref_type_id: None,
            display: display.to_string(),
        }
    }

    // 登录密码：URL / 用户名 / 密码 / TOTP
    let login_fields = vec![
        fd("url", "网址", "URL", false, "plain"),
        fd("username", "用户名", "TEXT", true, "plain"),
        fd("password", "密码", "PASSWORD", true, "protected"),
        fd("totp_secret", "TOTP 密钥", "SECRET", false, "protected"),
    ];

    // API Token：服务商 / API Key / Base URL / 默认模型 / 组织 ID / 项目 ID / API 版本
    // 注：服务商不设为必填（用户可能直接粘贴 Key，不一定要归类服务商）
    let api_token_fields = vec![
        fd("provider", "服务商", "TEXT", false, "plain"),
        fd("api_key", "API Key", "SECRET", true, "protected"),
        fd("base_url", "Base URL", "URL", false, "plain"),
        fd("default_model", "默认模型", "TEXT", false, "plain"),
        fd("organization", "组织 ID", "TEXT", false, "plain"),
        fd("project_id", "项目 ID", "TEXT", false, "plain"),
        fd("api_version", "API 版本", "TEXT", false, "plain"),
    ];

    let builtins: &[(&str, &str, &str, &str, Vec<FieldDef>, i64)] = &[
        ("login", "登录密码", "key-round", "#3b82f6", login_fields, 0),
        ("api_token", "API Token", "bot", "#8b5cf6", api_token_fields, 1),
    ];

    for (id, name, icon, color, fields, sort_order) in builtins {
        // 幂等：已存在则跳过（用户可能改过名字段，不要覆盖）
        if let Ok(Some(_)) = vault.get_custom_type(id) {
            continue;
        }
        let now = now_ms();
        let ct = CustomType {
            id: (*id).to_string(),
            name: (*name).to_string(),
            icon: (*icon).to_string(),
            color: (*color).to_string(),
            field_defs: fields.clone(),
            builtin: true,
            sort_order: *sort_order,
            created_at: now,
            updated_at: now,
        };
        let repo = custom_type_repo::CustomTypeRepo { db: &vault.db };
        if let Err(e) = repo.create(&ct) {
            tracing::warn!("failed to seed builtin custom type {}: {}", id, e);
        }
    }
}

impl Vault {
    /// 构造已解锁 Vault（初始化空的解密内容 LRU 池）
    fn with_key(db: Database, master_key: [u8; 32]) -> Self {
        Self {
            db,
            master_key,
            item_cache: Mutex::new(LruCache::new(
                NonZeroUsize::new(ITEM_CACHE_CAPACITY).expect("cache capacity > 0"),
            )),
        }
    }

    /// 添加密码条目
    pub fn add_item(&self, mut item: item_repo::Item) -> Result<String, VaultError> {
        if item.id.is_empty() {
            item.id = uuid::Uuid::now_v7().to_string();
        }
        let now = now_ms();
        if item.created_at == 0 { item.created_at = now; }
        if item.updated_at == 0 { item.updated_at = now; }
        item_repo::insert_item(self.db.conn(), &item, &self.master_key)?;
        // 写路径同步更新 LRU 缓存
        if let Ok(mut cache) = self.item_cache.lock() {
            cache.put(item.id.clone(), item.clone());
        }
        // 同步：记录 upsert op（失败不影响主流程，仅记录日志）
        if let Err(e) = self.try_record_upsert(&item) {
            tracing::warn!("failed to record upsert op: {}", e);
        }
        Ok(item.id)
    }

    /// 获取密码条目 (解密)。命中 LRU 直接返回，未命中走 DB + 解密后入池。
    pub fn get_item(&self, id: &str) -> Result<Option<item_repo::Item>, VaultError> {
        if let Ok(mut cache) = self.item_cache.lock() {
            if let Some(item) = cache.get(id) {
                return Ok(Some(item.clone()));
            }
        }
        let item = item_repo::get_item_decrypted(self.db.conn(), id, &self.master_key)?;
        if let Some(it) = &item {
            if let Ok(mut cache) = self.item_cache.lock() {
                cache.put(it.id.clone(), it.clone());
            }
        }
        Ok(item)
    }

    /// 清空解密内容 LRU。
    /// 外部进程（NM host）直接写 vault.db 时由宿主调用，防止读到陈旧明文。
    pub fn clear_item_cache(&self) {
        if let Ok(mut cache) = self.item_cache.lock() {
            cache.clear();
        }
    }

    /// 计算密码库数据版本号（items + categories 聚合哈希，十六进制字符串）。
    ///
    /// 任何写入路径（本进程 / NM host 进程 / 同步 replay）都会更新
    /// updated_at 或 deleted_at，从而改变聚合值。前端在 focus /
    /// vault-changed 时先查此值，未变化则跳过全量 list_items IPC。
    pub fn revision(&self) -> Result<String, VaultError> {
        use std::hash::{Hash, Hasher};
        let conn = self.db.conn();
        let items: (i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(updated_at),0), COALESCE(MAX(deleted_at),0) FROM items",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let cats: (i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(updated_at),0), COALESCE(MAX(deleted_at),0) FROM categories",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (items, cats).hash(&mut hasher);
        Ok(format!("{:016x}", hasher.finish()))
    }

    /// 列出所有条目摘要
    pub fn list_items(&self) -> Result<Vec<item_repo::ItemSummary>, VaultError> {
        Ok(item_repo::list_items(self.db.conn())?)
    }

    /// 搜索条目
    pub fn search_items(&self, query: &str) -> Result<Vec<item_repo::ItemSummary>, VaultError> {
        Ok(item_repo::search_items(self.db.conn(), query)?)
    }

    /// 按 URL 模糊查询条目（用于浏览器插件自动填充）
    pub fn search_by_url(&self, url: &str) -> Result<Vec<item_repo::ItemSummary>, VaultError> {
        Ok(item_repo::search_by_url(self.db.conn(), url)?)
    }

    /// 获取数据库连接引用（供 native messaging 等内部模块使用）
    pub fn conn(&self) -> &rusqlite::Connection {
        self.db.conn()
    }

    /// 主密钥引用（供 native messaging 解密使用）
    pub fn master_key(&self) -> &[u8; 32] {
        &self.master_key
    }

    /// 更新条目
    pub fn update_item(&self, item: item_repo::Item) -> Result<(), VaultError> {
        let mut item = item;
        item.updated_at = now_ms();
        item_repo::update_item(self.db.conn(), &item, &self.master_key)?;
        // 写路径同步更新 LRU 缓存为最新内容
        if let Ok(mut cache) = self.item_cache.lock() {
            cache.put(item.id.clone(), item.clone());
        }
        // 同步：记录 upsert op
        if let Err(e) = self.try_record_upsert(&item) {
            tracing::warn!("failed to record upsert op: {}", e);
        }
        Ok(())
    }

    /// 移动条目到指定文件夹（自定义分类），保留其他字段不变。
    /// folder_id 为 None 表示"未归类"。同步：记录 upsert op。
    pub fn move_item_to_folder(&self, id: &str, folder_id: Option<String>) -> Result<(), VaultError> {
        let updated_at = now_ms();
        item_repo::move_item_to_folder(self.db.conn(), id, folder_id, updated_at)?;
        // 同步：记录 upsert op（payload 为条目完整快照）
        if let Ok(Some(item)) = item_repo::get_item_decrypted(self.db.conn(), id, &self.master_key) {
            // 移动后刷新缓存中的条目快照（folder_id 已变化）
            if let Ok(mut cache) = self.item_cache.lock() {
                cache.put(item.id.clone(), item.clone());
            }
            if let Err(e) = self.try_record_upsert(&item) {
                tracing::warn!("failed to record upsert op: {}", e);
            }
        }
        Ok(())
    }

    /// 设置条目标签（全量替换）。走 update_item 路径：更新 LRU 缓存 + 记录同步 op。
    pub fn set_item_tags(&self, id: &str, tags: Vec<String>) -> Result<(), VaultError> {
        let mut item = self.get_item(id)?
            .ok_or_else(|| VaultError::ItemNotFound(id.to_string()))?;
        item.tags = Some(tags);
        self.update_item(item)
    }

    // ===== 自定义类型 CRUD =====

    pub fn list_custom_types(&self) -> Result<Vec<custom_type_repo::CustomType>, VaultError> {
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        Ok(repo.list()?)
    }

    pub fn list_custom_types_with_counts(&self) -> Result<Vec<custom_type_repo::CustomTypeWithCount>, VaultError> {
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        Ok(repo.list_with_counts()?)
    }

    pub fn get_custom_type(&self, id: &str) -> Result<Option<custom_type_repo::CustomType>, VaultError> {
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        Ok(repo.get(id)?)
    }

    pub fn create_custom_type(&self, mut ct: custom_type_repo::CustomType) -> Result<custom_type_repo::CustomType, VaultError> {
        let now = now_ms();
        if ct.id.is_empty() {
            ct.id = format!("ct_{}", uuid::Uuid::now_v7().simple());
        }
        ct.created_at = now;
        ct.updated_at = now;
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        repo.create(&ct)?;
        Ok(ct)
    }

    pub fn update_custom_type(&self, mut ct: custom_type_repo::CustomType) -> Result<custom_type_repo::CustomType, VaultError> {
        ct.updated_at = now_ms();
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        repo.update(&ct)?;
        Ok(ct)
    }

    /// 删除自定义类型。若有条目仍关联则返回错误，调用方应提示用户。
    pub fn delete_custom_type(&self, id: &str) -> Result<(), VaultError> {
        let repo = custom_type_repo::CustomTypeRepo { db: &self.db };
        repo.delete(id).map_err(VaultError::Internal)?;
        Ok(())
    }

    /// 快速追加一条备注（免编辑模式，详情页直接输入）。
    /// 追加格式：分隔线 + 时间戳 + 内容。timestamp_label 由前端本地化格式化后传入。
    /// 走 update_item 路径：更新 LRU 缓存 + 记录同步 op。
    pub fn add_quick_note(&self, id: &str, note: &str, timestamp_label: &str) -> Result<(), VaultError> {
        let note = note.trim();
        if note.is_empty() {
            return Ok(());
        }
        let mut item = self.get_item(id)?
            .ok_or_else(|| VaultError::ItemNotFound(id.to_string()))?;
        let addition = format!("**{}** {}", timestamp_label, note);
        item.notes = Some(match item.notes {
            Some(old) if !old.trim().is_empty() => format!("{}\n\n---\n{}", old, addition),
            _ => addition,
        });
        self.update_item(item)
    }

    /// 删除条目 (软删除)
    pub fn delete_item(&self, id: &str) -> Result<(), VaultError> {
        let deleted_at = now_ms();
        item_repo::delete_item(self.db.conn(), id)?;
        // 删除后失效缓存
        if let Ok(mut cache) = self.item_cache.lock() {
            cache.pop(id);
        }
        // 同步：记录 delete op
        if let Err(e) = self.try_record_delete(id, deleted_at) {
            tracing::warn!("failed to record delete op: {}", e);
        }
        Ok(())
    }

    // ===== 分类管理 =====

    /// 列出所有分类（flat 列表，前端组装树）
    pub fn list_categories(&self) -> Result<Vec<category_repo::Category>, VaultError> {
        Ok(category_repo::list_categories(self.db.conn())?)
    }

    /// 创建分类
    pub fn create_category(
        &self,
        name: &str,
        parent_id: Option<String>,
        icon: Option<String>,
        is_system: bool,
    ) -> Result<category_repo::Category, VaultError> {
        if name.trim().is_empty() {
            return Err(VaultError::InvalidCategory("分类名称不能为空".into()));
        }
        // 系统分类不可拥有子分类
        if is_system && parent_id.is_some() {
            return Err(VaultError::InvalidCategory("系统分类不能拥有父分类".into()));
        }
        // 校验父分类存在且非系统分类
        if let Some(pid) = &parent_id {
            let parent = category_repo::get_category(self.db.conn(), pid)?
                .ok_or_else(|| VaultError::InvalidCategory("父分类不存在".into()))?;
            if parent.is_system {
                return Err(VaultError::InvalidCategory("系统分类不能作为父分类".into()));
            }
        }
        let now = now_ms();
        let cat = category_repo::Category {
            id: uuid::Uuid::now_v7().to_string(),
            parent_id,
            name: name.trim().to_string(),
            icon,
            sort_order: 0,
            is_system,
            created_at: now,
            updated_at: now,
        };
        category_repo::insert_category(self.db.conn(), &cat)?;
        self.try_record_category_upsert(&cat);
        Ok(cat)
    }

    /// 更新分类（名称/图标/父级/排序）
    pub fn update_category(
        &self,
        id: &str,
        name: Option<String>,
        parent_id: Option<Option<String>>,
        icon: Option<Option<String>>,
    ) -> Result<(), VaultError> {
        let mut cat = category_repo::get_category(self.db.conn(), id)?
            .ok_or_else(|| VaultError::InvalidCategory("分类不存在".into()))?;
        if cat.is_system {
            return Err(VaultError::InvalidCategory("系统分类不可修改".into()));
        }
        if let Some(n) = name {
            if n.trim().is_empty() {
                return Err(VaultError::InvalidCategory("分类名称不能为空".into()));
            }
            cat.name = n.trim().to_string();
        }
        // parent_id 为 Some(Some(...)) 表示修改父级，Some(None) 表示移到顶级
        if let Some(new_parent) = parent_id {
            if let Some(pid) = &new_parent {
                if pid == &cat.id {
                    return Err(VaultError::InvalidCategory("不能将分类设为自身的父级".into()));
                }
                let parent = category_repo::get_category(self.db.conn(), pid)?
                    .ok_or_else(|| VaultError::InvalidCategory("父分类不存在".into()))?;
                if parent.is_system {
                    return Err(VaultError::InvalidCategory("系统分类不能作为父分类".into()));
                }
                // 防止成环：新父级不能是自身的后代（否则 A→B→A 无限递归，前端渲染会栈溢出）
                let all = category_repo::list_categories(self.db.conn())?;
                let mut descendants = Vec::new();
                collect_descendants(&all, &cat.id, &mut descendants);
                if descendants.iter().any(|d| d == pid) {
                    return Err(VaultError::InvalidCategory("不能将分类设为自身后代的父级".into()));
                }
            }
            cat.parent_id = new_parent;
        }
        if let Some(ic) = icon {
            cat.icon = ic.filter(|s| !s.is_empty());
        }
        cat.updated_at = now_ms();
        category_repo::update_category(self.db.conn(), &cat)?;
        self.try_record_category_upsert(&cat);
        Ok(())
    }

    /// 按给定顺序重写自定义分类的 sort_order（系统分类不参与）。
    ///
    /// 用于侧边栏拖拽排序：顺序从 100 起，避免和系统分类的 0..n 冲突。
    pub fn reorder_categories(&self, ordered_ids: &[String]) -> Result<(), VaultError> {
        let all = category_repo::list_categories(self.db.conn())?;
        for (i, id) in ordered_ids.iter().enumerate() {
            let Some(mut cat) = all.iter().find(|c| &c.id == id).cloned() else {
                continue;
            };
            if cat.is_system {
                continue;
            }
            let sort_order = 100 + i as i64;
            if cat.sort_order == sort_order {
                continue;
            }
            cat.sort_order = sort_order;
            cat.updated_at = now_ms();
            category_repo::update_category(self.db.conn(), &cat)?;
            self.try_record_category_upsert(&cat);
        }
        Ok(())
    }

    /// 删除分类（软删除）。若分类或子分类下仍有条目则拒绝。
    pub fn delete_category(&self, id: &str) -> Result<(), VaultError> {
        let cat = category_repo::get_category(self.db.conn(), id)?
            .ok_or_else(|| VaultError::InvalidCategory("分类不存在".into()))?;
        if cat.is_system {
            return Err(VaultError::InvalidCategory("系统分类不可删除".into()));
        }
        // 收集该分类及其所有子分类的 ID
        let all = category_repo::list_categories(self.db.conn())?;
        let mut tree_ids = Vec::new();
        collect_descendants(&all, &cat.id, &mut tree_ids);
        tree_ids.push(cat.id.clone());
        // 若树内仍有条目，拒绝删除
        let count = category_repo::count_items_in_tree(self.db.conn(), &tree_ids)?;
        if count > 0 {
            return Err(VaultError::InvalidCategory(format!(
                "该分类下仍有 {} 条条目，无法删除",
                count
            )));
        }
        let deleted_at = now_ms();
        // 先删子分类，再删自身（保证层级引用的视觉一致性）
        for id in tree_ids.iter().rev() {
            if id == &cat.id {
                continue;
            }
            category_repo::delete_category(self.db.conn(), id)?;
            self.try_record_category_delete(id, deleted_at);
        }
        category_repo::delete_category(self.db.conn(), &cat.id)?;
        self.try_record_category_delete(&cat.id, deleted_at);
        Ok(())
    }

    /// 内部：记录分类 upsert op（仅日志级错误）
    fn try_record_category_upsert(&self, cat: &category_repo::Category) {
        let result: Result<(), String> = (|| {
            let engine = self.sync_engine().map_err(|e| e.to_string())?;
            engine.record_category_upsert(cat).map(|_| ()).map_err(|e| e.to_string())
        })();
        if let Err(e) = result {
            tracing::warn!("failed to record category upsert op: {}", e);
        }
    }

    /// 内部：记录分类 delete op（仅日志级错误）
    fn try_record_category_delete(&self, cat_id: &str, ts: i64) {
        let result: Result<(), String> = (|| {
            let engine = self.sync_engine().map_err(|e| e.to_string())?;
            engine.record_category_delete(cat_id, ts).map(|_| ()).map_err(|e| e.to_string())
        })();
        if let Err(e) = result {
            tracing::warn!("failed to record category delete op: {}", e);
        }
    }

    /// 修改主密码
    pub fn change_master_password(&mut self, old_password: &str, new_password: &str) -> Result<(), VaultError> {
        let mut collection = keyslot_repo::load_keyslots(self.db.conn())?;
        collection.change_master_password(old_password.as_bytes(), new_password.as_bytes())?;
        keyslot_repo::save_keyslots(self.db.conn(), &collection)?;
        // 更新主密码修改时间到 device_meta
        let now = now_ms().to_string();
        let _ = security::set_device_meta(self.db.conn(), "master_password_changed_at", &now);
        // 主密钥 K 不变, self.master_key 无需更新
        Ok(())
    }

    /// 执行安全审计
    pub fn security_audit(&self) -> Result<security::SecurityAuditReport, VaultError> {
        Ok(security::audit(&self.db, &self.master_key)?)
    }

    /// 锁定 (销毁主密钥)
    pub fn lock(self) -> LockedVault {
        LockedVault { db: self.db }
        // master_key 在 drop 时被释放
    }

    // ===== 同步相关 =====

    /// 构造同步引擎（每次操作时构造，因为 SyncEngine 借用 conn/master_key）
    pub fn sync_engine(&self) -> Result<SyncEngine<'_>, VaultError> {
        Ok(SyncEngine::new(self.db.conn(), &self.master_key)?)
    }

    /// 执行云同步：下载 → 应用 → 合并 → 上传
    pub fn sync_with_cloud(&self, storage: &dyn CloudStorage) -> Result<SyncStats, VaultError> {
        let engine = self.sync_engine()?;
        let stats = engine.sync_with_cloud(storage)?;
        // replay 直接写 items 表（绕过 Vault 写方法），同步后全量清空缓存防止过期
        self.clear_item_cache();
        Ok(stats)
    }

    /// 获取本地未同步 op 数量
    pub fn unsynced_count(&self) -> Result<usize, VaultError> {
        let engine = self.sync_engine()?;
        Ok(engine.get_unsynced_ops()?.len())
    }

    /// 重建 op_log：为 items 表中尚未有 op 记录的条目补齐 upsert op
    ///
    /// 适用场景：旧版数据库在引入同步功能前创建，items 有数据但 op_log 为空，
    /// 导致首次同步"待同步:0条"。调用本方法后，所有 items 都会有对应的 op_log
    /// 记录，下次同步即可全量上传到云端。
    ///
    /// 返回：本次重建新增的 op 数量
    pub fn rebuild_op_log(&self) -> Result<usize, VaultError> {
        let engine = self.sync_engine()?;
        let item_added = engine.rebuild_op_log_from_items()?;
        let cat_added = engine.rebuild_op_log_from_categories()?;
        Ok(item_added + cat_added)
    }

    /// 验证云端凭据：下载 key_slots.json 并用主密码解锁（只读，不写本地）。
    ///
    /// 用于 restore_from_cloud 的「先验证后覆盖」流程：
    /// 在删除/覆盖本地密码库之前先确认主密码与云端匹配、云端存在可恢复的备份，
    /// 避免主密码错误或云端无数据时本地数据已被提前删除。
    pub fn verify_cloud_credentials(
        storage: &dyn CloudStorage,
        master_password: &str,
    ) -> Result<[u8; 32], VaultError> {
        let (data, _meta) = storage
            .download(cloud::KEY_SLOTS_PATH)
            .map_err(sync::SyncError::Cloud)?;
        let collection: KeySlotCollection = serde_json::from_slice(&data)
            .map_err(sync::SyncError::Json)?;
        let master_key = collection.unlock_with_master_password(master_password.as_bytes())?;
        Ok(master_key)
    }

    /// 从云端恢复密码库到本地（用于新设备/重装后首次设置）
    ///
    /// 完整流程：
    /// 1. 在本地创建一个新的空 vault.db（用主密码派生 KEK 加密新主密钥 K）
    ///    —— 这一步是为了初始化本地数据库结构
    /// 2. 从云端下载 key_slots.json，用主密码解锁得到云端的主密钥 K_cloud
    /// 3. 用 K_cloud 覆盖本地 vault 的主密钥（替换 key_slots 表）
    /// 4. 从云端下载 op_log.json，用 K_cloud 解密 payload 并 replay 到本地 items 表
    /// 5. 返回解锁后的 Vault（主密钥为 K_cloud）
    ///
    /// 关键：主密码在云端和本地必须相同，因为 key_slots 是用主密码派生的 KEK 加密的。
    /// 若主密码不同，步骤 2 的解锁会失败（KEK 不匹配，解密 K_cloud 失败）。
    /// 调用方应先通过 verify_cloud_credentials 验证密码与云端数据，再调用本方法。
    ///
    /// 参数：
    /// - path: 本地 vault.db 路径
    /// - master_password: 与云端一致的主密码
    /// - storage: 云端存储实例
    pub fn restore_from_cloud(
        path: &Path,
        master_password: &str,
        storage: &dyn CloudStorage,
    ) -> Result<Self, VaultError> {
        let result = Self::restore_from_cloud_inner(path, master_password, storage);
        if result.is_err() {
            // 清理半初始化状态：删除本次新建的本地库及相关文件，
            // 避免恢复失败后残留无法解锁的空库（下次重试可干净地重新开始）。
            // 注意：调用方已确认本地库为空/不存在后才进入本方法，
            // 因此删除的只会是本次 create_vault 新建的文件。
            for f in [
                path.to_path_buf(),
                path.with_extension("db-shm"),
                path.with_extension("db-wal"),
            ] {
                let _ = std::fs::remove_file(f);
            }
        }
        result
    }

    fn restore_from_cloud_inner(
        path: &Path,
        master_password: &str,
        storage: &dyn CloudStorage,
    ) -> Result<Self, VaultError> {
        // 1. 创建本地空 vault（初始化数据库结构 + 临时密钥）
        let new_vault = create_vault(path, master_password)?;
        // 丢弃新 vault 的主密钥，我们只需要它的数据库结构和 key_slots 表骨架
        let db = new_vault.vault.db;

        // 1.5 清空临时库的本地痕迹：
        // - create_vault 预置的系统分类及其 op_log 是用临时主密钥 K_local 加密的；
        // - 步骤 2 会用云端 key_slots 覆盖本地密钥（主密钥变为 K_cloud），
        //   若这些 op 残留并上传云端，其他设备用 K_cloud 解密会失败。
        // - 云端 op_log 会在同步时完整带回真实的分类数据。
        db.conn().execute("DELETE FROM op_log", [])?;
        db.conn().execute("DELETE FROM categories", [])?;
        db.conn().execute("DELETE FROM sync_state", [])?;

        // 2-4. 用云端数据恢复
        let engine = SyncEngine::new(db.conn(), &new_vault.vault.master_key)?;
        // download_and_install_key_slots 会用主密码解锁云端 key_slots，
        // 返回云端主密钥 K_cloud，并写入本地 key_slots 表
        let cloud_master_key = engine.download_and_install_key_slots(storage, master_password)?;

        // 5. 用 K_cloud 构造真正的 Vault，然后下载并应用 op_log
        let vault = Vault::with_key(db, cloud_master_key);
        let engine = vault.sync_engine()?;
        // 执行同步：会下载 op_log 并 replay 到 items 表
        let _stats = engine.sync_with_cloud(storage)?;

        Ok(vault)
    }

    /// 获取同步状态（最后同步时间、最后同步 op 序号）
    pub fn get_sync_state(&self, provider: &str) -> Result<Option<SyncStateInfo>, VaultError> {
        let engine = self.sync_engine()?;
        let state = engine.get_sync_state(provider)?;
        Ok(state.map(|s| SyncStateInfo {
            provider: s.provider,
            last_synced_op: s.last_synced_op,
            last_synced_at: s.last_synced_at,
        }))
    }

    /// 内部：记录 upsert op（仅日志级别错误，不向上抛）
    fn try_record_upsert(&self, item: &item_repo::Item) -> Result<(), VaultError> {
        let engine = self.sync_engine()?;
        engine.record_upsert(item)?;
        Ok(())
    }

    /// 内部：记录 delete op
    fn try_record_delete(&self, item_id: &str, ts: i64) -> Result<(), VaultError> {
        let engine = self.sync_engine()?;
        engine.record_delete(item_id, ts)?;
        Ok(())
    }

    // ===== TOTP 验证码管理 =====

    /// 添加 TOTP 条目
    pub fn add_totp(&self, mut entry: totp_repo::TotpEntry) -> Result<String, VaultError> {
        if entry.id.is_empty() {
            entry.id = uuid::Uuid::now_v7().to_string();
        }
        let now = now_ms();
        if entry.created_at == 0 { entry.created_at = now; }
        if entry.updated_at == 0 { entry.updated_at = now; }
        totp_repo::insert_totp(self.db.conn(), &entry, &self.master_key)?;
        Ok(entry.id)
    }

    /// 获取 TOTP 条目（解密 secret）
    pub fn get_totp(&self, id: &str) -> Result<Option<totp_repo::TotpEntry>, VaultError> {
        Ok(totp_repo::get_totp(self.db.conn(), id, &self.master_key)?)
    }

    /// 列出所有 TOTP 条目（摘要，不含 secret）
    pub fn list_totp(&self) -> Result<Vec<totp_repo::TotpEntrySummary>, VaultError> {
        Ok(totp_repo::list_totp(self.db.conn())?)
    }

    /// 搜索 TOTP 条目
    pub fn search_totp(&self, query: &str) -> Result<Vec<totp_repo::TotpEntrySummary>, VaultError> {
        Ok(totp_repo::search_totp(self.db.conn(), query)?)
    }

    /// 更新 TOTP 条目
    pub fn update_totp(&self, mut entry: totp_repo::TotpEntry) -> Result<(), VaultError> {
        entry.updated_at = now_ms();
        totp_repo::update_totp(self.db.conn(), &entry, &self.master_key)?;
        Ok(())
    }

    /// 删除 TOTP 条目（软删除）
    pub fn delete_totp(&self, id: &str) -> Result<(), VaultError> {
        totp_repo::delete_totp(self.db.conn(), id)?;
        Ok(())
    }

    /// 记录 TOTP 最近使用
    pub fn touch_totp_used(&self, id: &str, url: Option<&str>) -> Result<(), VaultError> {
        totp_repo::touch_used(self.db.conn(), id, url)?;
        Ok(())
    }

    /// 生成当前 TOTP 验证码（不记录使用）
    pub fn generate_totp_code(&self, id: &str) -> Result<TotpCodeResult, VaultError> {
        let entry = totp_repo::get_totp(self.db.conn(), id, &self.master_key)?
            .ok_or(VaultError::TotpNotFound)?;
        let config = TotpConfig {
            issuer: entry.issuer.clone(),
            account: entry.account.clone(),
            secret: entry.secret.clone(),
            algorithm: entry.algorithm,
            digits: entry.digits,
            period: entry.period,
        };
        let code = totp::generate_totp(&config, 0)
            .map_err(|e| VaultError::TotpGen(e.to_string()))?;
        Ok(TotpCodeResult {
            code: code.code,
            remaining_seconds: code.remaining_seconds,
            current_period: code.current_period,
            period: entry.period,
            digits: entry.digits,
        })
    }

    /// 解析 otpauth URI 为 TOTP 条目（不存储）
    pub fn parse_totp_uri(uri: &str) -> Result<totp_repo::TotpEntry, VaultError> {
        let config = totp::parse_otpauth_uri(uri)
            .map_err(|e| VaultError::TotpGen(e.to_string()))?;
        let now = now_ms();
        Ok(totp_repo::TotpEntry {
            id: String::new(),
            issuer: config.issuer,
            account: config.account,
            secret: config.secret,
            algorithm: config.algorithm,
            digits: config.digits,
            period: config.period,
            icon_color: None,
            icon_initial: None,
            favorite: false,
            created_at: now,
            updated_at: now,
            last_used_at: None,
            last_used_url: None,
        })
    }
}

/// TOTP 生成结果（前端展示用）
#[derive(Debug, Clone, serde::Serialize)]
pub struct TotpCodeResult {
    pub code: String,
    pub remaining_seconds: u32,
    pub current_period: u64,
    pub period: u32,
    pub digits: u32,
}

/// 同步状态信息（前端展示用）
#[derive(Debug, Clone, serde::Serialize)]
pub struct SyncStateInfo {
    pub provider: String,
    pub last_synced_op: i64,
    pub last_synced_at: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// 一次性迁移：把旧版"自定义文件夹"归类转为标签。
///
/// 背景：v0.1.3 起分类体验从树状文件夹切换为标签。为保证老数据平滑过渡，
/// 解锁时把每条有 folder_id 的条目自动打上"文件夹名"标签。
///
/// 幂等性：
/// - 设备级：device_meta 记录 folders_migrated_v1，每台设备只跑一次
/// - 条目级：标签已存在同名则跳过（多设备各自迁移时安全）
/// - 不写 op_log：folder_id 本身随条目快照同步，各设备独立迁移结果一致
fn migrate_folders_to_tags(vault: &Vault) {
    let conn = vault.db.conn();
    if security::get_device_meta(conn, "folders_migrated_v1")
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    // folder_id → folder 名映射（分类已删除时回退用 id 原文）
    let mut folder_names = std::collections::HashMap::new();
    if let Ok(cats) = category_repo::list_categories(conn) {
        for c in &cats {
            folder_names.insert(c.id.clone(), c.name.clone());
        }
    }
    // 扫描有 folder_id 的有效条目
    let rows: Vec<(String, String, Option<String>)> = match conn
        .prepare("SELECT id, folder_id, tags FROM items WHERE deleted_at IS NULL AND folder_id IS NOT NULL")
    {
        Ok(mut stmt) => stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    for (id, folder_id, tags_raw) in rows {
        let name = folder_names.get(&folder_id).cloned().unwrap_or(folder_id);
        let mut tags: Vec<String> = tags_raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if tags.contains(&name) {
            continue;
        }
        tags.push(name);
        if let Ok(json) = serde_json::to_string(&tags) {
            let _ = conn.execute(
                "UPDATE items SET tags=?2 WHERE id=?1",
                rusqlite::params![id, json],
            );
        }
    }
    let _ = security::set_device_meta(conn, "folders_migrated_v1", "1");
}

/// 放宽内置 api_token 类型的「服务商」必填（v0.1.3+ 用户反馈：不应强制归类服务商）
///
/// 仅把 provider 字段的 required 从 true 放宽为 false，其余字段定义与顺序不动。
/// 幂等：device_meta 标记 `api_token_provider_optional_v1`，只执行一次。
fn relax_api_token_provider_required(vault: &Vault) {
    let conn = vault.db.conn();
    if security::get_device_meta(conn, "api_token_provider_optional_v1")
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    if let Ok(Some(mut ct)) = vault.get_custom_type("api_token") {
        let mut changed = false;
        for f in ct.field_defs.iter_mut() {
            if f.key == "provider" && f.required {
                f.required = false;
                changed = true;
            }
        }
        if changed {
            let repo = custom_type_repo::CustomTypeRepo { db: &vault.db };
            if let Err(e) = repo.update(&ct) {
                tracing::warn!("failed to relax api_token provider required: {}", e);
            }
        }
    }
    let _ = security::set_device_meta(conn, "api_token_provider_optional_v1", "1");
}

/// 收集某分类的所有后代分类 ID（用于删除校验与级联删除）
fn collect_descendants(
    all: &[category_repo::Category],
    parent_id: &str,
    out: &mut Vec<String>,
) {
    for cat in all {
        if cat.parent_id.as_deref() == Some(parent_id) {
            out.push(cat.id.clone());
            collect_descendants(all, &cat.id, out);
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("key slot error: {0}")]
    KeySlot(#[from] KeySlotError),
    #[error("item error: {0}")]
    Item(#[from] item_repo::Error),
    #[error("item not found: {0}")]
    ItemNotFound(String),
    #[error("category error: {0}")]
    Category(#[from] category_repo::Error),
    #[error("invalid category: {0}")]
    InvalidCategory(String),
    #[error("keyslot repo error: {0}")]
    KeyslotRepo(#[from] keyslot_repo::Error),
    #[error("sync error: {0}")]
    Sync(#[from] sync::SyncError),
    #[error("security audit error: {0}")]
    Security(#[from] security::Error),
    #[error("TOTP repository error: {0}")]
    TotpRepo(#[from] totp_repo::Error),
    #[error("TOTP entry not found")]
    TotpNotFound,
    #[error("TOTP generation failed: {0}")]
    TotpGen(String),
    #[error("internal error: {0}")]
    Internal(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn test_create_and_unlock_vault() {
        let tmp = NamedTempFile::new().unwrap();
        let password = "my-master-password";

        let created = create_vault(tmp.path(), password).unwrap();
        assert!(!created.mnemonic.is_empty());
        let word_count = created.mnemonic.split_whitespace().count();
        assert_eq!(word_count, 24);

        // 添加条目
        let item = item_repo::Item {
            id: String::new(),
            title: "Test Site".into(),
            url: Some("https://test.com".into()),
            username: Some("user".into()),
            password: Some("secret123".into()),
            notes: None,
            totp_secret: None,
            custom_fields: None,
            category_id: None,
            type_id: None,
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: 0,
            updated_at: 0,
        };
        let item_id = created.vault.add_item(item).unwrap();

        // 锁定
        let locked = created.vault.lock();

        // 用主密码解锁
        let unlocked = locked.unlock_with_password(password).unwrap();
        let item = unlocked.get_item(&item_id).unwrap().unwrap();
        assert_eq!(item.title, "Test Site");
        assert_eq!(item.password, Some("secret123".into()));
    }

    #[test]
    fn test_full_crud_flow() {
        let tmp = NamedTempFile::new().unwrap();
        let created = create_vault(tmp.path(), "password").unwrap();
        let vault = created.vault;

        // Create
        let item = item_repo::Item {
            id: String::new(),
            title: "GitHub".into(),
            url: Some("https://github.com".into()),
            username: Some("user@github.com".into()),
            password: Some("gh-password".into()),
            notes: Some("personal account".into()),
            totp_secret: None,
            custom_fields: None,
            category_id: None,
            type_id: None,
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: 0,
            updated_at: 0,
        };
        let id = vault.add_item(item).unwrap();

        // Read
        let item = vault.get_item(&id).unwrap().unwrap();
        assert_eq!(item.title, "GitHub");

        // List
        let list = vault.list_items().unwrap();
        assert_eq!(list.len(), 1);

        // Update
        let mut item = item;
        item.title = "GitHub Inc".into();
        vault.update_item(item).unwrap();
        let updated = vault.get_item(&id).unwrap().unwrap();
        assert_eq!(updated.title, "GitHub Inc");

        // Search
        let results = vault.search_items("github").unwrap();
        assert_eq!(results.len(), 1);

        // Delete
        vault.delete_item(&id).unwrap();
        assert!(vault.get_item(&id).unwrap().is_none());
        let list = vault.list_items().unwrap();
        assert_eq!(list.len(), 0);
    }

    #[test]
    fn test_change_master_password() {
        let tmp = NamedTempFile::new().unwrap();
        let created = create_vault(tmp.path(), "old-password").unwrap();
        let mut vault = created.vault;

        // 添加条目
        let item = item_repo::Item {
            id: String::new(),
            title: "Test".into(),
            url: None, username: None,
            password: Some("secret".into()),
            notes: None, totp_secret: None, custom_fields: None,
            category_id: None, type_id: None, folder_id: None, tags: None, icon: None, favorite: false,
            created_at: 0, updated_at: 0,
        };
        let id = vault.add_item(item).unwrap();

        // 改密码
        vault.change_master_password("old-password", "new-password").unwrap();

        // 锁定后用新密码解锁
        let locked = vault.lock();
        let unlocked = locked.unlock_with_password("new-password").unwrap();
        let item = unlocked.get_item(&id).unwrap().unwrap();
        assert_eq!(item.password, Some("secret".into()));
    }
}
