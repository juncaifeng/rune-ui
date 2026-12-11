use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use crate::crypto::cipher;

/// 密码条目 (明文结构, 敏感字段加密后存入 DB)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,      // 明文, 存储前加密
    pub notes: Option<String>,         // 明文, 存储前加密
    pub totp_secret: Option<String>,   // 明文, 存储前加密
    pub custom_fields: Option<serde_json::Value>,
    pub category_id: Option<String>,
    /// 自定义类型 ID（NULL=系统分类；非空=用户自定义类型）
    #[serde(default)]
    pub type_id: Option<String>,
    /// 自定义分类文件夹 ID（用户归类，NULL=未归类）
    pub folder_id: Option<String>,
    /// 标签（明文 JSON 数组列存储，随条目快照同步）
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    pub icon: Option<String>,
    pub favorite: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 从数据库读取的条目 (敏感字段仍为加密 BLOB)
pub struct EncryptedItemRow {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<Vec<u8>>,
    pub notes: Option<Vec<u8>>,
    pub totp_secret: Option<Vec<u8>>,
    pub custom_fields: Option<Vec<u8>>,
    pub category_id: Option<String>,
    pub type_id: Option<String>,
    pub folder_id: Option<String>,
    pub tags: Option<String>,
    pub icon: Option<String>,
    pub favorite: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 解析 tags 列（JSON 数组字符串 → Vec）。NULL/非法 JSON → 空数组
fn parse_tags(raw: Option<String>) -> Vec<String> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// 序列化 tags 为 JSON 字符串（空数组存 NULL，节省空间）
fn tags_to_json(tags: &Option<Vec<String>>) -> Option<String> {
    match tags {
        None => None,
        Some(v) if v.is_empty() => None,
        Some(v) => serde_json::to_string(v).ok(),
    }
}

pub fn insert_item(conn: &Connection, item: &Item, master_key: &[u8; 32]) -> Result<(), Error> {
    let enc_password = item.password.as_ref()
        .map(|p| cipher::encrypt(master_key, p.as_bytes()))
        .transpose()?;
    let enc_notes = item.notes.as_ref()
        .map(|n| cipher::encrypt(master_key, n.as_bytes()))
        .transpose()?;
    let enc_totp = item.totp_secret.as_ref()
        .map(|t| cipher::encrypt(master_key, t.as_bytes()))
        .transpose()?;
    let enc_custom = item.custom_fields.as_ref()
        .map(|c| cipher::encrypt(master_key, serde_json::to_vec(c).unwrap().as_slice()))
        .transpose()?;

    conn.execute(
        "INSERT INTO items (id, title, url, username, password, notes, totp_secret, custom_fields, category_id, type_id, folder_id, tags, icon, favorite, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            item.id, item.title, item.url, item.username,
            enc_password, enc_notes, enc_totp, enc_custom,
            item.category_id, item.type_id, item.folder_id, tags_to_json(&item.tags), item.icon, item.favorite as i32,
            item.created_at, item.updated_at,
        ],
    )?;
    Ok(())
}

pub fn get_item_decrypted(conn: &Connection, id: &str, master_key: &[u8; 32]) -> Result<Option<Item>, Error> {
    let row = get_item_encrypted(conn, id)?;
    match row {
        Some(r) => Ok(Some(decrypt_item(r, master_key)?)),
        None => Ok(None),
    }
}

/// 批量解密多条记录（用于 native messaging 返回匹配列表含明文密码）
pub fn decrypt_items_by_ids(
    conn: &Connection,
    ids: &[String],
    master_key: &[u8; 32],
) -> Result<Vec<Item>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT id, title, url, username, password, notes, totp_secret, custom_fields, category_id, type_id, folder_id, tags, icon, favorite, created_at, updated_at
         FROM items WHERE deleted_at IS NULL AND id IN ({})",
        placeholders
    );
    let mut stmt = conn.prepare(&sql)?;
    let params: Vec<&dyn rusqlite::ToSql> = ids
        .iter()
        .map(|id| id as &dyn rusqlite::ToSql)
        .collect();
    let rows = stmt.query_map(params.as_slice(), |row| {
        Ok(EncryptedItemRow {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            password: row.get(4)?,
            notes: row.get(5)?,
            totp_secret: row.get(6)?,
            custom_fields: row.get(7)?,
            category_id: row.get(8)?,
            type_id: row.get(9)?,
            folder_id: row.get(10)?,
            tags: row.get(11)?,
            icon: row.get(12)?,
            favorite: row.get::<_, i32>(13)? != 0,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        })
    })?;
    let mut result = Vec::new();
    for row in rows {
        let r = row?;
        result.push(decrypt_item(r, master_key)?);
    }
    Ok(result)
}

pub fn get_item_encrypted(conn: &Connection, id: &str) -> Result<Option<EncryptedItemRow>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, title, url, username, password, notes, totp_secret, custom_fields, category_id, type_id, folder_id, tags, icon, favorite, created_at, updated_at
         FROM items WHERE id = ?1 AND deleted_at IS NULL"
    )?;
    let mut rows = stmt.query(params![id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(EncryptedItemRow {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            password: row.get(4)?,
            notes: row.get(5)?,
            totp_secret: row.get(6)?,
            custom_fields: row.get(7)?,
            category_id: row.get(8)?,
            type_id: row.get(9)?,
            folder_id: row.get(10)?,
            tags: row.get(11)?,
            icon: row.get(12)?,
            favorite: row.get::<_, i32>(13)? != 0,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        }))
    } else {
        Ok(None)
    }
}

/// 列出所有条目 (不含敏感字段, 用于列表展示)
pub fn list_items(conn: &Connection) -> Result<Vec<ItemSummary>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, title, url, username, icon, favorite, updated_at, category_id, type_id, folder_id, tags
         FROM items WHERE deleted_at IS NULL ORDER BY updated_at DESC"
    )?;
    let items = stmt.query_map([], |row| {
        Ok(ItemSummary {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            icon: row.get(4)?,
            favorite: row.get::<_, i32>(5)? != 0,
            updated_at: row.get(6)?,
            category_id: row.get(7)?,
            type_id: row.get(8)?,
            folder_id: row.get(9)?,
            tags: parse_tags(row.get(10)?),
        })
    })?;
    let mut result = Vec::new();
    for item in items {
        result.push(item?);
    }
    Ok(result)
}

/// 列出所有条目的完整明文（含敏感字段解密，含已软删除的）
///
/// 用途：重建 op_log 时需要扫描全量 items，为每条记录生成一条 upsert op。
/// 已软删除的记录（deleted_at IS NOT NULL）会被跳过，因为它们在同步语义上
/// 应该对应一条 delete op，但为了避免重建时误"复活"已删除数据，这里只处理
/// 未删除的条目；已删除条目的 delete op 由正常删除流程记录。
pub fn list_all_items_full(conn: &Connection, master_key: &[u8; 32]) -> Result<Vec<Item>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, title, url, username, password, notes, totp_secret, custom_fields, category_id, type_id, folder_id, tags, icon, favorite, created_at, updated_at
         FROM items WHERE deleted_at IS NULL ORDER BY updated_at ASC"
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(EncryptedItemRow {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            password: row.get(4)?,
            notes: row.get(5)?,
            totp_secret: row.get(6)?,
            custom_fields: row.get(7)?,
            category_id: row.get(8)?,
            type_id: row.get(9)?,
            folder_id: row.get(10)?,
            tags: row.get(11)?,
            icon: row.get(12)?,
            favorite: row.get::<_, i32>(13)? != 0,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        })
    })?;
    let mut result = Vec::new();
    for row in rows {
        let enc = row?;
        result.push(decrypt_item(enc, master_key)?);
    }
    Ok(result)
}

pub fn update_item(conn: &Connection, item: &Item, master_key: &[u8; 32]) -> Result<(), Error> {
    let enc_password = item.password.as_ref()
        .map(|p| cipher::encrypt(master_key, p.as_bytes()))
        .transpose()?;
    let enc_notes = item.notes.as_ref()
        .map(|n| cipher::encrypt(master_key, n.as_bytes()))
        .transpose()?;
    let enc_totp = item.totp_secret.as_ref()
        .map(|t| cipher::encrypt(master_key, t.as_bytes()))
        .transpose()?;
    let enc_custom = item.custom_fields.as_ref()
        .map(|c| cipher::encrypt(master_key, serde_json::to_vec(c).unwrap().as_slice()))
        .transpose()?;

    conn.execute(
        "UPDATE items SET title=?2, url=?3, username=?4, password=?5, notes=?6, totp_secret=?7, custom_fields=?8, category_id=?9, type_id=?10, folder_id=?11, tags=?12, icon=?13, favorite=?14, updated_at=?15
         WHERE id=?1",
        params![
            item.id, item.title, item.url, item.username,
            enc_password, enc_notes, enc_totp, enc_custom,
            item.category_id, item.type_id, item.folder_id, tags_to_json(&item.tags), item.icon, item.favorite as i32,
            item.updated_at,
        ],
    )?;
    Ok(())
}

/// 仅移动条目到指定文件夹（保留其他字段不变），并更新 updated_at。
/// folder_id 为 None 表示"未归类"。
pub fn move_item_to_folder(
    conn: &Connection,
    id: &str,
    folder_id: Option<String>,
    updated_at: i64,
) -> Result<(), Error> {
    conn.execute(
        "UPDATE items SET folder_id=?2, updated_at=?3 WHERE id=?1",
        params![id, folder_id, updated_at],
    )?;
    Ok(())
}

pub fn delete_item(conn: &Connection, id: &str) -> Result<(), Error> {
    let now = chrono_now_ms();
    conn.execute("UPDATE items SET deleted_at=?2 WHERE id=?1", params![id, now])?;
    Ok(())
}

/// 物理删除条目（用于同步时清理已删除条目）
pub fn hard_delete_item(conn: &Connection, id: &str) -> Result<(), Error> {
    conn.execute("DELETE FROM items WHERE id=?1", params![id])?;
    Ok(())
}

/// Upsert：插入或更新（用于同步 replay）
/// 如果条目已存在，仅当新 updated_at > 已有 updated_at 时才更新
pub fn upsert_item(
    conn: &Connection,
    item: &Item,
    master_key: &[u8; 32],
) -> Result<UpsertResult, Error> {
    // 检查现有记录的 updated_at
    let existing_updated: Option<i64> = conn
        .query_row(
            "SELECT updated_at FROM items WHERE id = ?1",
            params![item.id],
            |row| row.get(0),
        )
        .ok();

    match existing_updated {
        Some(existing_ts) if existing_ts >= item.updated_at => {
            // 已有记录更新，跳过
            return Ok(UpsertResult::Skipped);
        }
        Some(_) => {
            // 更新（已有但旧）
            update_item(conn, item, master_key)?;
            // 如果是被软删除的记录，恢复
            conn.execute(
                "UPDATE items SET deleted_at = NULL WHERE id = ?1",
                params![item.id],
            )?;
            return Ok(UpsertResult::Updated);
        }
        None => {
            // 插入新记录
            insert_item(conn, item, master_key)?;
            return Ok(UpsertResult::Inserted);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertResult {
    Inserted,
    Updated,
    Skipped,
}

/// 按 updated_at 软删除（用于同步 delete op）
pub fn delete_item_at(conn: &Connection, id: &str, deleted_at: i64) -> Result<(), Error> {
    conn.execute(
        "UPDATE items SET deleted_at = ?2 WHERE id = ?1 AND (deleted_at IS NULL OR deleted_at < ?2)",
        params![id, deleted_at],
    )?;
    Ok(())
}

pub fn search_items(conn: &Connection, query: &str) -> Result<Vec<ItemSummary>, Error> {
    let pattern = format!("%{}%", query);
    let mut stmt = conn.prepare(
        "SELECT id, title, url, username, icon, favorite, updated_at, category_id, type_id, folder_id, tags
         FROM items WHERE deleted_at IS NULL AND (title LIKE ?1 OR url LIKE ?1 OR username LIKE ?1 OR tags LIKE ?1)
         ORDER BY updated_at DESC"
    )?;
    let items = stmt.query_map(params![pattern], |row| {
        Ok(ItemSummary {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            icon: row.get(4)?,
            favorite: row.get::<_, i32>(5)? != 0,
            updated_at: row.get(6)?,
            category_id: row.get(7)?,
            type_id: row.get(8)?,
            folder_id: row.get(9)?,
            tags: parse_tags(row.get(10)?),
        })
    })?;
    let mut result = Vec::new();
    for item in items {
        result.push(item?);
    }
    Ok(result)
}

/// 按 URL 模糊查询（用于浏览器插件自动填充）。
/// 提取 url 的 host 部分，再匹配 items.url 字段。
pub fn search_by_url(conn: &Connection, url: &str) -> Result<Vec<ItemSummary>, Error> {
    let host = extract_host(url);
    if host.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", host);
    let mut stmt = conn.prepare(
        "SELECT id, title, url, username, icon, favorite, updated_at, category_id, type_id, folder_id, tags
         FROM items WHERE deleted_at IS NULL AND url LIKE ?1
         ORDER BY favorite DESC, updated_at DESC
         LIMIT 20"
    )?;
    let items = stmt.query_map(params![pattern], |row| {
        Ok(ItemSummary {
            id: row.get(0)?,
            title: row.get(1)?,
            url: row.get(2)?,
            username: row.get(3)?,
            icon: row.get(4)?,
            favorite: row.get::<_, i32>(5)? != 0,
            updated_at: row.get(6)?,
            category_id: row.get(7)?,
            type_id: row.get(8)?,
            folder_id: row.get(9)?,
            tags: parse_tags(row.get(10)?),
        })
    })?;
    let mut result = Vec::new();
    for item in items {
        result.push(item?);
    }
    Ok(result)
}

fn extract_host(url: &str) -> String {
    // 简化版 host 提取，避免引入 url crate
    let s = url
        .split("://")
        .nth(1)
        .unwrap_or(url);
    let host_part = s.split('/').next().unwrap_or(s);
    let host = host_part.split(':').next().unwrap_or(host_part);
    // 去掉 www. 前缀以增加匹配率
    host.strip_prefix("www.").unwrap_or(host).to_lowercase()
}

/// 列表展示用的摘要 (不含敏感字段)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemSummary {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub username: Option<String>,
    pub icon: Option<String>,
    pub favorite: bool,
    pub updated_at: i64,
    /// 条目类型分类（"login" / "api_token" 等，None 视为 "login"）
    pub category_id: Option<String>,
    /// 自定义类型 ID（NULL=系统分类）
    #[serde(default)]
    pub type_id: Option<String>,
    /// 自定义分类文件夹 ID（用户归类，NULL=未归类）
    pub folder_id: Option<String>,
    /// 标签（明文）
    #[serde(default)]
    pub tags: Vec<String>,
}

fn decrypt_item(row: EncryptedItemRow, master_key: &[u8; 32]) -> Result<Item, Error> {
    let password = row.password
        .map(|p| cipher::decrypt(master_key, &p))
        .transpose()?
        .map(|b| String::from_utf8(b).unwrap_or_default());
    let notes = row.notes
        .map(|n| cipher::decrypt(master_key, &n))
        .transpose()?
        .map(|b| String::from_utf8(b).unwrap_or_default());
    let totp_secret = row.totp_secret
        .map(|t| cipher::decrypt(master_key, &t))
        .transpose()?
        .map(|b| String::from_utf8(b).unwrap_or_default());
    let custom_fields = row.custom_fields
        .map(|c| cipher::decrypt(master_key, &c))
        .transpose()?
        .and_then(|b| serde_json::from_slice(&b).ok());

    let tags = parse_tags(row.tags);

    Ok(Item {
        id: row.id,
        title: row.title,
        url: row.url,
        username: row.username,
        password,
        notes,
        totp_secret,
        custom_fields,
        category_id: row.category_id,
        type_id: row.type_id,
        folder_id: row.folder_id,
        tags: Some(tags),
        icon: row.icon,
        favorite: row.favorite,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("cipher error")]
    Cipher,
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<chacha20poly1305::Error> for Error {
    fn from(_: chacha20poly1305::Error) -> Self {
        Error::Cipher
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::Database;

    fn test_db() -> Database {
        Database::in_memory().unwrap()
    }

    fn test_key() -> [u8; 32] {
        crate::crypto::cipher::generate_key()
    }

    #[test]
    fn test_insert_and_get() {
        let db = test_db();
        let key = test_key();
        let item = Item {
            id: "test-1".into(),
            title: "GitHub".into(),
            url: Some("https://github.com".into()),
            username: Some("user@example.com".into()),
            password: Some("super-secret".into()),
            notes: Some("work account".into()),
            totp_secret: None,
            custom_fields: None,
            category_id: None,
            type_id: None,
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: 1000,
            updated_at: 1000,
        };
        insert_item(db.conn(), &item, &key).unwrap();

        let fetched = get_item_decrypted(db.conn(), "test-1", &key).unwrap().unwrap();
        assert_eq!(fetched.title, "GitHub");
        assert_eq!(fetched.password, Some("super-secret".into()));
        assert_eq!(fetched.notes, Some("work account".into()));
    }

    #[test]
    fn test_list_items() {
        let db = test_db();
        let key = test_key();
        for i in 0..3 {
            let item = Item {
                id: format!("item-{i}"),
                title: format!("Item {i}"),
                url: None,
                username: None,
                password: Some(format!("pass{i}")),
                notes: None,
                totp_secret: None,
                custom_fields: None,
                category_id: None,
                type_id: None,
                folder_id: None,
                tags: None,
                icon: None,
                favorite: i == 0,
                created_at: i,
                updated_at: i,
            };
            insert_item(db.conn(), &item, &key).unwrap();
        }

        let list = list_items(db.conn()).unwrap();
        assert_eq!(list.len(), 3);
        // 最新的在前
        assert_eq!(list[0].id, "item-2");
    }

    #[test]
    fn test_update_item() {
        let db = test_db();
        let key = test_key();
        let item = Item {
            id: "test-1".into(),
            title: "Old".into(),
            url: None, username: None,
            password: Some("old-pass".into()),
            notes: None, totp_secret: None, custom_fields: None,
            category_id: None, type_id: None, folder_id: None, tags: None, icon: None, favorite: false,
            created_at: 1000, updated_at: 1000,
        };
        insert_item(db.conn(), &item, &key).unwrap();

        let mut updated = item.clone();
        updated.title = "New".into();
        updated.password = Some("new-pass".into());
        updated.updated_at = 2000;
        update_item(db.conn(), &updated, &key).unwrap();

        let fetched = get_item_decrypted(db.conn(), "test-1", &key).unwrap().unwrap();
        assert_eq!(fetched.title, "New");
        assert_eq!(fetched.password, Some("new-pass".into()));
    }

    #[test]
    fn test_delete_item() {
        let db = test_db();
        let key = test_key();
        let item = Item {
            id: "test-1".into(),
            title: "Test".into(),
            url: None, username: None,
            password: Some("pass".into()),
            notes: None, totp_secret: None, custom_fields: None,
            category_id: None, type_id: None, folder_id: None, tags: None, icon: None, favorite: false,
            created_at: 1000, updated_at: 1000,
        };
        insert_item(db.conn(), &item, &key).unwrap();
        delete_item(db.conn(), "test-1").unwrap();

        let fetched = get_item_decrypted(db.conn(), "test-1", &key).unwrap();
        assert!(fetched.is_none());
    }

    #[test]
    fn test_search_items() {
        let db = test_db();
        let key = test_key();
        let items = ["GitHub", "GitLab", "Twitter"];
        for (i, title) in items.iter().enumerate() {
            let item = Item {
                id: format!("item-{i}"),
                title: title.to_string(),
                url: Some(format!("https://{}.com", title.to_lowercase())),
                username: None,
                password: Some("pass".into()),
                notes: None, totp_secret: None, custom_fields: None,
                category_id: None, type_id: None, folder_id: None, tags: None, icon: None, favorite: false,
                created_at: i as i64, updated_at: i as i64,
            };
            insert_item(db.conn(), &item, &key).unwrap();
        }

        let results = search_items(db.conn(), "git").unwrap();
        assert_eq!(results.len(), 2);
    }
}
