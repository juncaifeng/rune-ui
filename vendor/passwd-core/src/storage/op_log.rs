// 操作日志仓库
//
// 设计：
// - op_log 是 append-only 表，记录所有对 items 的变更
// - 每条 op 包含：op_id（全局唯一 UUID v7）、op_type（upsert/delete）、
//   target_id（items.id）、timestamp、device_id、payload（加密的 Item 快照）
// - 同步时，将本地未推送的 op（synced=0）上传到云端，
//   并下载远端的 op，按 timestamp 顺序 replay 到本地
// - 冲突解决：以 timestamp 为准，后写入覆盖先写入；
//   同一 target_id 的多次 op 按 timestamp 顺序应用
//
// payload 加密：使用 master_key 加密 Item 的 JSON 序列化字节
// 这样云端存储的是加密数据，即使坚果云/Gitee 账号泄露也无法解密

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::crypto::cipher;
use crate::storage::item_repo::Item;
use crate::storage::category_repo::Category;

/// 操作类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpType {
    Upsert,
    Delete,
}

impl OpType {
    pub fn as_str(&self) -> &'static str {
        match self {
            OpType::Upsert => "upsert",
            OpType::Delete => "delete",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "upsert" => Some(OpType::Upsert),
            "delete" => Some(OpType::Delete),
            _ => None,
        }
    }
}

/// 目标类型（当前仅 item，预留 category 扩展）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetType {
    Item,
    Category,
}

impl TargetType {
    pub fn as_str(&self) -> &'static str {
        match self {
            TargetType::Item => "item",
            TargetType::Category => "category",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "item" => Some(TargetType::Item),
            "category" => Some(TargetType::Category),
            _ => None,
        }
    }
}

/// 操作日志记录（数据库行结构）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpLogEntry {
    pub seq: i64,
    pub op_id: String,
    pub op_type: OpType,
    pub target_type: TargetType,
    pub target_id: String,
    pub timestamp: i64,
    pub device_id: String,
    /// 加密的 payload（delete 时为 None）
    pub payload: Option<Vec<u8>>,
    /// payload 的 SHA-256 哈希（hex），用于校验/去重
    pub payload_hash: Option<String>,
    pub synced: bool,
}

/// 序列化后用于同步传输的结构（不含 seq 和 synced，由接收端重新分配）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncOp {
    pub op_id: String,
    pub op_type: OpType,
    pub target_type: TargetType,
    pub target_id: String,
    pub timestamp: i64,
    pub device_id: String,
    pub payload: Option<Vec<u8>>,
    pub payload_hash: Option<String>,
}

impl From<&OpLogEntry> for SyncOp {
    fn from(e: &OpLogEntry) -> Self {
        SyncOp {
            op_id: e.op_id.clone(),
            op_type: e.op_type,
            target_type: e.target_type,
            target_id: e.target_id.clone(),
            timestamp: e.timestamp,
            device_id: e.device_id.clone(),
            payload: e.payload.clone(),
            payload_hash: e.payload_hash.clone(),
        }
    }
}

/// 追加一条操作日志
pub fn append_op(
    conn: &Connection,
    op: &SyncOp,
    master_key: &[u8; 32],
    item: Option<&Item>,
) -> Result<OpLogEntry, Error> {
    // 加密 payload
    let (payload, payload_hash) = match item {
        Some(it) => {
            let json = serde_json::to_vec(it)?;
            let encrypted = cipher::encrypt(master_key, &json)?;
            let hash = sha256_hex(&encrypted);
            (Some(encrypted), Some(hash))
        }
        None => (None, None),
    };

    // 如果 op_id 已存在（幂等），返回已有记录
    if let Some(existing) = get_op_by_op_id(conn, &op.op_id)? {
        return Ok(existing);
    }

    conn.execute(
        "INSERT INTO op_log (op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
        params![
            op.op_id,
            op.op_type.as_str(),
            op.target_type.as_str(),
            op.target_id,
            op.timestamp,
            op.device_id,
            payload,
            payload_hash,
        ],
    )?;

    let seq = conn.last_insert_rowid();
    Ok(OpLogEntry {
        seq,
        op_id: op.op_id.clone(),
        op_type: op.op_type,
        target_type: op.target_type,
        target_id: op.target_id.clone(),
        timestamp: op.timestamp,
        device_id: op.device_id.clone(),
        payload,
        payload_hash,
        synced: false,
    })
}

/// 追加一条分类操作日志（payload 为加密的 Category JSON）
pub fn append_category_op(
    conn: &Connection,
    op: &SyncOp,
    master_key: &[u8; 32],
    category: Option<&Category>,
) -> Result<OpLogEntry, Error> {
    let (payload, payload_hash) = match category {
        Some(cat) => {
            let json = serde_json::to_vec(cat)?;
            let encrypted = cipher::encrypt(master_key, &json)?;
            let hash = sha256_hex(&encrypted);
            (Some(encrypted), Some(hash))
        }
        None => (None, None),
    };

    if let Some(existing) = get_op_by_op_id(conn, &op.op_id)? {
        return Ok(existing);
    }

    conn.execute(
        "INSERT INTO op_log (op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
        params![
            op.op_id,
            op.op_type.as_str(),
            op.target_type.as_str(),
            op.target_id,
            op.timestamp,
            op.device_id,
            payload,
            payload_hash,
        ],
    )?;

    let seq = conn.last_insert_rowid();
    Ok(OpLogEntry {
        seq,
        op_id: op.op_id.clone(),
        op_type: op.op_type,
        target_type: op.target_type,
        target_id: op.target_id.clone(),
        timestamp: op.timestamp,
        device_id: op.device_id.clone(),
        payload,
        payload_hash,
        synced: false,
    })
}

/// 按 op_id 查询
pub fn get_op_by_op_id(conn: &Connection, op_id: &str) -> Result<Option<OpLogEntry>, Error> {
    let mut stmt = conn.prepare(
        "SELECT seq, op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced
         FROM op_log WHERE op_id = ?1",
    )?;
    let mut rows = stmt.query(params![op_id])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row_to_entry(row)?))
    } else {
        Ok(None)
    }
}

/// 列出所有未推送的 op（synced=0），按 seq 升序
pub fn list_unsynced_ops(conn: &Connection) -> Result<Vec<OpLogEntry>, Error> {
    let mut stmt = conn.prepare(
        "SELECT seq, op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced
         FROM op_log WHERE synced = 0 ORDER BY seq ASC",
    )?;
    let rows = stmt.query_map([], row_to_entry)?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

/// 列出指定 timestamp 之后的所有 op（用于增量同步）
pub fn list_ops_since(conn: &Connection, since_ts: i64) -> Result<Vec<OpLogEntry>, Error> {
    let mut stmt = conn.prepare(
        "SELECT seq, op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced
         FROM op_log WHERE timestamp > ?1 ORDER BY timestamp ASC, seq ASC",
    )?;
    let rows = stmt.query_map(params![since_ts], row_to_entry)?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

/// 获取最新的 op timestamp（用于同步时记录 last_synced_ts）
pub fn get_max_timestamp(conn: &Connection) -> Result<i64, Error> {
    let ts: Option<i64> = conn.query_row(
        "SELECT MAX(timestamp) FROM op_log",
        [],
        |row| row.get(0),
    )?;
    Ok(ts.unwrap_or(0))
}

/// 获取最大的 seq
pub fn get_max_seq(conn: &Connection) -> Result<i64, Error> {
    let seq: Option<i64> = conn.query_row(
        "SELECT MAX(seq) FROM op_log",
        [],
        |row| row.get(0),
    )?;
    Ok(seq.unwrap_or(0))
}

/// 标记一批 op 为已推送
pub fn mark_synced(conn: &Connection, op_ids: &[String]) -> Result<(), Error> {
    if op_ids.is_empty() {
        return Ok(());
    }
    let placeholders = op_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!("UPDATE op_log SET synced = 1 WHERE op_id IN ({})", placeholders);
    let params: Vec<&dyn rusqlite::ToSql> = op_ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    conn.execute(&sql, params.as_slice())?;
    Ok(())
}

/// 标记所有本地 op 为已推送（用于初始全量同步后）
pub fn mark_all_synced(conn: &Connection) -> Result<(), Error> {
    conn.execute("UPDATE op_log SET synced = 1 WHERE synced = 0", [])?;
    Ok(())
}

/// 解密 payload 得到 Item
pub fn decrypt_payload(entry: &OpLogEntry, master_key: &[u8; 32]) -> Result<Option<Item>, Error> {
    match &entry.payload {
        Some(enc) => {
            // 校验 hash
            if let Some(hash) = &entry.payload_hash {
                let actual = sha256_hex(enc);
                if &actual != hash {
                    return Err(Error::PayloadHashMismatch);
                }
            }
            let plain = cipher::decrypt(master_key, enc)?;
            let item: Item = serde_json::from_slice(&plain)?;
            Ok(Some(item))
        }
        None => Ok(None),
    }
}

/// 解密 payload 得到 Category
pub fn decrypt_category_payload(
    entry: &OpLogEntry,
    master_key: &[u8; 32],
) -> Result<Option<Category>, Error> {
    match &entry.payload {
        Some(enc) => {
            if let Some(hash) = &entry.payload_hash {
                let actual = sha256_hex(enc);
                if &actual != hash {
                    return Err(Error::PayloadHashMismatch);
                }
            }
            let plain = cipher::decrypt(master_key, enc)?;
            let cat: Category = serde_json::from_slice(&plain)?;
            Ok(Some(cat))
        }
        None => Ok(None),
    }
}

/// 设备元信息读写
pub fn get_device_id(conn: &Connection) -> Result<String, Error> {
    if let Some(value) = get_device_meta(conn, "device_id")? {
        return Ok(value);
    }
    // 生成新设备 ID
    let device_id = uuid::Uuid::now_v7().to_string();
    set_device_meta(conn, "device_id", &device_id)?;
    Ok(device_id)
}

pub fn get_device_meta(conn: &Connection, key: &str) -> Result<Option<String>, Error> {
    let result = conn.query_row(
        "SELECT value FROM device_meta WHERE key = ?1",
        params![key],
        |row| row.get(0),
    );
    match result {
        Ok(v) => Ok(Some(v)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn set_device_meta(conn: &Connection, key: &str, value: &str) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO device_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        params![key, value],
    )?;
    Ok(())
}

/// 同步状态读写
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncState {
    pub provider: String,
    pub last_synced_op: i64,
    pub last_synced_at: i64,
    pub config: String,
}

pub fn get_sync_state(conn: &Connection, provider: &str) -> Result<Option<SyncState>, Error> {
    let result = conn.query_row(
        "SELECT provider, last_synced_op, last_synced_at, config FROM sync_state WHERE provider = ?1",
        params![provider],
        |row| {
            Ok(SyncState {
                provider: row.get(0)?,
                last_synced_op: row.get(1)?,
                last_synced_at: row.get(2)?,
                config: row.get(3)?,
            })
        },
    );
    match result {
        Ok(s) => Ok(Some(s)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn upsert_sync_state(conn: &Connection, state: &SyncState) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO sync_state (provider, last_synced_op, last_synced_at, config)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(provider) DO UPDATE SET
           last_synced_op = ?2,
           last_synced_at = ?3,
           config = ?4",
        params![
            state.provider,
            state.last_synced_op,
            state.last_synced_at,
            state.config,
        ],
    )?;
    Ok(())
}

// ====== 内部工具 ======

fn row_to_entry(row: &rusqlite::Row) -> Result<OpLogEntry, rusqlite::Error> {
    let op_type_str: String = row.get(2)?;
    let target_type_str: String = row.get(3)?;
    let synced: i32 = row.get(9)?;
    Ok(OpLogEntry {
        seq: row.get(0)?,
        op_id: row.get(1)?,
        op_type: OpType::from_str(&op_type_str).unwrap_or(OpType::Upsert),
        target_type: TargetType::from_str(&target_type_str).unwrap_or(TargetType::Item),
        target_id: row.get(4)?,
        timestamp: row.get(5)?,
        device_id: row.get(6)?,
        payload: row.get(7)?,
        payload_hash: row.get(8)?,
        synced: synced != 0,
    })
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let result = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in result {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("cipher error")]
    Cipher,
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("payload hash mismatch")]
    PayloadHashMismatch,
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

    fn sample_item(id: &str) -> Item {
        Item {
            id: id.into(),
            title: format!("Item {}", id),
            url: Some("https://example.com".into()),
            username: Some("user".into()),
            password: Some("secret".into()),
            notes: None,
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
        }
    }

    #[test]
    fn test_append_and_get_op() {
        let db = test_db();
        let key = test_key();
        let device_id = get_device_id(db.conn()).unwrap();
        let item = sample_item("item-1");

        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Upsert,
            target_type: TargetType::Item,
            target_id: "item-1".into(),
            timestamp: 5000,
            device_id: device_id.clone(),
            payload: None,
            payload_hash: None,
        };

        let entry = append_op(db.conn(), &op, &key, Some(&item)).unwrap();
        assert_eq!(entry.op_type, OpType::Upsert);
        assert!(entry.payload.is_some());
        assert!(entry.payload_hash.is_some());
        assert!(!entry.synced);

        // 重复 append 应幂等返回
        let entry2 = append_op(db.conn(), &op, &key, Some(&item)).unwrap();
        assert_eq!(entry.seq, entry2.seq);
    }

    #[test]
    fn test_list_unsynced_and_mark_synced() {
        let db = test_db();
        let key = test_key();
        let device_id = get_device_id(db.conn()).unwrap();

        for i in 0..3 {
            let id = format!("item-{}", i);
            let item = sample_item(&id);
            let op = SyncOp {
                op_id: uuid::Uuid::now_v7().to_string(),
                op_type: OpType::Upsert,
                target_type: TargetType::Item,
                target_id: id,
                timestamp: 1000 + i,
                device_id: device_id.clone(),
                payload: None,
                payload_hash: None,
            };
            append_op(db.conn(), &op, &key, Some(&item)).unwrap();
        }

        let unsynced = list_unsynced_ops(db.conn()).unwrap();
        assert_eq!(unsynced.len(), 3);

        // 标记前 2 条已同步
        let ids: Vec<String> = unsynced.iter().take(2).map(|e| e.op_id.clone()).collect();
        mark_synced(db.conn(), &ids).unwrap();

        let unsynced2 = list_unsynced_ops(db.conn()).unwrap();
        assert_eq!(unsynced2.len(), 1);
    }

    #[test]
    fn test_decrypt_payload() {
        let db = test_db();
        let key = test_key();
        let device_id = get_device_id(db.conn()).unwrap();
        let item = sample_item("item-1");

        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Upsert,
            target_type: TargetType::Item,
            target_id: "item-1".into(),
            timestamp: 1000,
            device_id,
            payload: None,
            payload_hash: None,
        };

        let entry = append_op(db.conn(), &op, &key, Some(&item)).unwrap();
        let decrypted = decrypt_payload(&entry, &key).unwrap().unwrap();
        assert_eq!(decrypted.id, "item-1");
        assert_eq!(decrypted.title, "Item item-1");
        assert_eq!(decrypted.password, Some("secret".into()));
    }

    #[test]
    fn test_list_ops_since() {
        let db = test_db();
        let key = test_key();
        let device_id = get_device_id(db.conn()).unwrap();

        for ts in [1000, 2000, 3000, 4000] {
            let id = format!("item-{}", ts);
            let item = sample_item(&id);
            let op = SyncOp {
                op_id: uuid::Uuid::now_v7().to_string(),
                op_type: OpType::Upsert,
                target_type: TargetType::Item,
                target_id: id,
                timestamp: ts,
                device_id: device_id.clone(),
                payload: None,
                payload_hash: None,
            };
            append_op(db.conn(), &op, &key, Some(&item)).unwrap();
        }

        let since = list_ops_since(db.conn(), 2500).unwrap();
        assert_eq!(since.len(), 2);
        assert_eq!(since[0].timestamp, 3000);
        assert_eq!(since[1].timestamp, 4000);
    }

    #[test]
    fn test_sync_state_crud() {
        let db = test_db();
        let state = SyncState {
            provider: "jianguo".into(),
            last_synced_op: 100,
            last_synced_at: 1700000000,
            config: r#"{"url":"https://dav.jianguoyun.com/dav/"}"#.into(),
        };
        upsert_sync_state(db.conn(), &state).unwrap();

        let loaded = get_sync_state(db.conn(), "jianguo").unwrap().unwrap();
        assert_eq!(loaded.last_synced_op, 100);

        // 更新
        let mut updated = loaded.clone();
        updated.last_synced_op = 200;
        upsert_sync_state(db.conn(), &updated).unwrap();

        let loaded2 = get_sync_state(db.conn(), "jianguo").unwrap().unwrap();
        assert_eq!(loaded2.last_synced_op, 200);
    }

    #[test]
    fn test_device_id_persistent() {
        let db = test_db();
        let id1 = get_device_id(db.conn()).unwrap();
        let id2 = get_device_id(db.conn()).unwrap();
        assert_eq!(id1, id2, "device_id 应在首次生成后保持不变");
    }
}
