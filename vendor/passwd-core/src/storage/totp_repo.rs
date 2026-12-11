//! TOTP 验证码仓库
//!
//! 独立的 TOTP 配置存储，与 items.totp_secret 区分：
//! - items.totp_secret: 与登录密码条目绑定的 TOTP（旧字段，保留兼容）
//! - totp_entries: 独立的验证码管理（类似 Google Authenticator）
//!
//! 敏感字段（secret）使用主密钥加密存储，其余字段（issuer/account/algorithm 等）明文。

use crate::crypto::cipher;
use crate::crypto::totp::TotpAlgorithm;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// TOTP 条目（明文结构，secret 在存储前加密）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpEntry {
    pub id: String,
    pub issuer: String,
    pub account: String,
    /// Base32 编码的 secret（明文，存储前加密）
    pub secret: String,
    pub algorithm: TotpAlgorithm,
    pub digits: u32,
    pub period: u32,
    pub icon_color: Option<String>,
    pub icon_initial: Option<String>,
    pub favorite: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
    pub last_used_url: Option<String>,
}

/// 列表展示用的摘要（不含 secret）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpEntrySummary {
    pub id: String,
    pub issuer: String,
    pub account: String,
    pub algorithm: TotpAlgorithm,
    pub digits: u32,
    pub period: u32,
    pub icon_color: Option<String>,
    pub icon_initial: Option<String>,
    pub favorite: bool,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
}

/// 从数据库读取的原始行（secret 仍为加密 BLOB）
struct EncryptedTotpRow {
    id: String,
    issuer: String,
    account: String,
    secret: Vec<u8>,
    algorithm: String,
    digits: i64,
    period: i64,
    icon_color: Option<String>,
    icon_initial: Option<String>,
    favorite: bool,
    created_at: i64,
    updated_at: i64,
    last_used_at: Option<i64>,
    last_used_url: Option<String>,
}

pub fn insert_totp(
    conn: &Connection,
    entry: &TotpEntry,
    master_key: &[u8; 32],
) -> Result<(), Error> {
    let enc_secret = cipher::encrypt(master_key, entry.secret.as_bytes())?;
    conn.execute(
        "INSERT INTO totp_entries
         (id, issuer, account, secret, algorithm, digits, period, icon_color, icon_initial,
          favorite, created_at, updated_at, last_used_at, last_used_url)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            entry.id,
            entry.issuer,
            entry.account,
            enc_secret,
            entry.algorithm.as_str(),
            entry.digits as i64,
            entry.period as i64,
            entry.icon_color,
            entry.icon_initial,
            entry.favorite as i32,
            entry.created_at,
            entry.updated_at,
            entry.last_used_at,
            entry.last_used_url,
        ],
    )?;
    Ok(())
}

pub fn get_totp(
    conn: &Connection,
    id: &str,
    master_key: &[u8; 32],
) -> Result<Option<TotpEntry>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, issuer, account, secret, algorithm, digits, period, icon_color, icon_initial,
                favorite, created_at, updated_at, last_used_at, last_used_url
         FROM totp_entries WHERE id = ?1 AND deleted_at IS NULL",
    )?;
    let mut rows = stmt.query(params![id])?;
    if let Some(row) = rows.next()? {
        let enc_row = EncryptedTotpRow {
            id: row.get(0)?,
            issuer: row.get(1)?,
            account: row.get(2)?,
            secret: row.get(3)?,
            algorithm: row.get(4)?,
            digits: row.get(5)?,
            period: row.get(6)?,
            icon_color: row.get(7)?,
            icon_initial: row.get(8)?,
            favorite: row.get::<_, i32>(9)? != 0,
            created_at: row.get(10)?,
            updated_at: row.get(11)?,
            last_used_at: row.get(12)?,
            last_used_url: row.get(13)?,
        };
        return Ok(Some(decrypt_row(enc_row, master_key)?));
    }
    Ok(None)
}

/// 列出所有 TOTP 条目（摘要，不含 secret）
pub fn list_totp(conn: &Connection) -> Result<Vec<TotpEntrySummary>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, issuer, account, algorithm, digits, period, icon_color, icon_initial,
                favorite, updated_at, last_used_at
         FROM totp_entries WHERE deleted_at IS NULL
         ORDER BY favorite DESC, updated_at DESC",
    )?;
    let entries = stmt.query_map([], |row| {
        Ok(TotpEntrySummary {
            id: row.get(0)?,
            issuer: row.get(1)?,
            account: row.get(2)?,
            algorithm: TotpAlgorithm::from_str(row.get::<_, String>(3)?.as_str()),
            digits: row.get::<_, i64>(4)? as u32,
            period: row.get::<_, i64>(5)? as u32,
            icon_color: row.get(6)?,
            icon_initial: row.get(7)?,
            favorite: row.get::<_, i32>(8)? != 0,
            updated_at: row.get(9)?,
            last_used_at: row.get(10)?,
        })
    })?;
    let mut result = Vec::new();
    for entry in entries {
        result.push(entry?);
    }
    Ok(result)
}

/// 搜索 TOTP 条目（按 issuer / account 模糊匹配）
pub fn search_totp(conn: &Connection, query: &str) -> Result<Vec<TotpEntrySummary>, Error> {
    let pattern = format!("%{}%", query);
    let mut stmt = conn.prepare(
        "SELECT id, issuer, account, algorithm, digits, period, icon_color, icon_initial,
                favorite, updated_at, last_used_at
         FROM totp_entries
         WHERE deleted_at IS NULL AND (issuer LIKE ?1 OR account LIKE ?1)
         ORDER BY favorite DESC, updated_at DESC",
    )?;
    let entries = stmt.query_map(params![pattern], |row| {
        Ok(TotpEntrySummary {
            id: row.get(0)?,
            issuer: row.get(1)?,
            account: row.get(2)?,
            algorithm: TotpAlgorithm::from_str(row.get::<_, String>(3)?.as_str()),
            digits: row.get::<_, i64>(4)? as u32,
            period: row.get::<_, i64>(5)? as u32,
            icon_color: row.get(6)?,
            icon_initial: row.get(7)?,
            favorite: row.get::<_, i32>(8)? != 0,
            updated_at: row.get(9)?,
            last_used_at: row.get(10)?,
        })
    })?;
    let mut result = Vec::new();
    for entry in entries {
        result.push(entry?);
    }
    Ok(result)
}

pub fn update_totp(
    conn: &Connection,
    entry: &TotpEntry,
    master_key: &[u8; 32],
) -> Result<(), Error> {
    let enc_secret = cipher::encrypt(master_key, entry.secret.as_bytes())?;
    conn.execute(
        "UPDATE totp_entries SET
            issuer=?2, account=?3, secret=?4, algorithm=?5, digits=?6, period=?7,
            icon_color=?8, icon_initial=?9, favorite=?10, updated_at=?11,
            last_used_at=?12, last_used_url=?13
         WHERE id=?1",
        params![
            entry.id,
            entry.issuer,
            entry.account,
            enc_secret,
            entry.algorithm.as_str(),
            entry.digits as i64,
            entry.period as i64,
            entry.icon_color,
            entry.icon_initial,
            entry.favorite as i32,
            entry.updated_at,
            entry.last_used_at,
            entry.last_used_url,
        ],
    )?;
    Ok(())
}

/// 软删除
pub fn delete_totp(conn: &Connection, id: &str) -> Result<(), Error> {
    let now = chrono_now_ms();
    conn.execute(
        "UPDATE totp_entries SET deleted_at=?2 WHERE id=?1",
        params![id, now],
    )?;
    Ok(())
}

/// 记录最近使用（用于详情页"上次使用"展示）
pub fn touch_used(
    conn: &Connection,
    id: &str,
    url: Option<&str>,
) -> Result<(), Error> {
    let now = chrono_now_ms();
    conn.execute(
        "UPDATE totp_entries SET last_used_at=?2, last_used_url=?3 WHERE id=?1",
        params![id, now, url],
    )?;
    Ok(())
}

fn decrypt_row(row: EncryptedTotpRow, master_key: &[u8; 32]) -> Result<TotpEntry, Error> {
    let secret_bytes = cipher::decrypt(master_key, &row.secret)?;
    let secret = String::from_utf8(secret_bytes).unwrap_or_default();
    Ok(TotpEntry {
        id: row.id,
        issuer: row.issuer,
        account: row.account,
        secret,
        algorithm: TotpAlgorithm::from_str(row.algorithm.as_str()),
        digits: row.digits as u32,
        period: row.period as u32,
        icon_color: row.icon_color,
        icon_initial: row.icon_initial,
        favorite: row.favorite,
        created_at: row.created_at,
        updated_at: row.updated_at,
        last_used_at: row.last_used_at,
        last_used_url: row.last_used_url,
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
}

impl From<chacha20poly1305::Error> for Error {
    fn from(_: chacha20poly1305::Error) -> Self {
        Error::Cipher
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::totp::{generate_totp, TotpAlgorithm, TotpConfig};
    use crate::storage::db::Database;

    fn test_db() -> Database {
        Database::in_memory().unwrap()
    }

    fn test_key() -> [u8; 32] {
        crate::crypto::cipher::generate_key()
    }

    fn sample_entry(id: &str) -> TotpEntry {
        TotpEntry {
            id: id.to_string(),
            issuer: "GitHub".into(),
            account: "user@example.com".into(),
            secret: "JBSWY3DPEHPK3PXP".into(),
            algorithm: TotpAlgorithm::Sha1,
            digits: 6,
            period: 30,
            icon_color: Some("#24292f".into()),
            icon_initial: Some("G".into()),
            favorite: false,
            created_at: 1700000000000,
            updated_at: 1700000000000,
            last_used_at: None,
            last_used_url: None,
        }
    }

    #[test]
    fn test_insert_get_list() {
        let db = test_db();
        let key = test_key();
        let entry = sample_entry("test-1");
        insert_totp(db.conn(), &entry, &key).unwrap();

        let got = get_totp(db.conn(), "test-1", &key).unwrap().unwrap();
        assert_eq!(got.issuer, "GitHub");
        assert_eq!(got.secret, "JBSWY3DPEHPK3PXP");
        assert_eq!(got.algorithm, TotpAlgorithm::Sha1);

        let list = list_totp(db.conn()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].issuer, "GitHub");
    }

    #[test]
    fn test_update_and_search() {
        let db = test_db();
        let key = test_key();
        let mut entry = sample_entry("test-2");
        insert_totp(db.conn(), &entry, &key).unwrap();

        entry.account = "new@example.com".into();
        entry.issuer = "GitLab".into();
        update_totp(db.conn(), &entry, &key).unwrap();

        let got = get_totp(db.conn(), "test-2", &key).unwrap().unwrap();
        assert_eq!(got.issuer, "GitLab");
        assert_eq!(got.account, "new@example.com");

        let results = search_totp(db.conn(), "GitLab").unwrap();
        assert_eq!(results.len(), 1);

        let results = search_totp(db.conn(), "nonexistent").unwrap();
        assert_eq!(results.len(), 0);
    }

    #[test]
    fn test_delete_and_touch() {
        let db = test_db();
        let key = test_key();
        let entry = sample_entry("test-3");
        insert_totp(db.conn(), &entry, &key).unwrap();

        touch_used(db.conn(), "test-3", Some("https://github.com/login")).unwrap();
        let got = get_totp(db.conn(), "test-3", &key).unwrap().unwrap();
        assert!(got.last_used_at.is_some());
        assert_eq!(got.last_used_url.as_deref(), Some("https://github.com/login"));

        delete_totp(db.conn(), "test-3").unwrap();
        let got = get_totp(db.conn(), "test-3", &key).unwrap();
        assert!(got.is_none());
    }

    #[test]
    fn test_totp_generation_with_stored_secret() {
        let db = test_db();
        let key = test_key();
        let entry = sample_entry("test-4");
        insert_totp(db.conn(), &entry, &key).unwrap();

        let got = get_totp(db.conn(), "test-4", &key).unwrap().unwrap();
        let config = TotpConfig {
            issuer: got.issuer.clone(),
            account: got.account.clone(),
            secret: got.secret.clone(),
            algorithm: got.algorithm,
            digits: got.digits,
            period: got.period,
        };
        let code = generate_totp(&config, 1234567890).unwrap();
        assert_eq!(code.code.len(), 6);
    }
}
