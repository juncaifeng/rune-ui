use rusqlite::{Connection};
use std::path::Path;
use crate::storage::schema;

pub struct Database {
    conn: Connection,
}

impl Database {
    /// 打开或创建数据库
    ///
    /// 执行流程：
    /// 1. 设置 PRAGMA（WAL、外键）
    /// 2. 执行 migrate()：对旧版数据库补齐缺失列
    ///    —— 必须在 SCHEMA_SQL 之前执行，因为 SCHEMA_SQL 中的
    ///       CREATE INDEX 可能引用旧表缺失的列（如 op_log.synced）
    /// 3. 执行 SCHEMA_SQL（CREATE TABLE IF NOT EXISTS + CREATE INDEX IF NOT EXISTS）
    ///    —— 对全新数据库创建所有表/索引；对旧数据库是 no-op（表已存在）
    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        migrate(&conn)?;
        conn.execute_batch(schema::SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    /// 内存数据库 (测试用)
    #[cfg(test)]
    pub fn in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(schema::SCHEMA_SQL)?;
        Ok(Self { conn })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// 旧版数据库迁移：补齐 SCHEMA_SQL 中 `CREATE TABLE IF NOT EXISTS` 无法添加的列
///
/// 背景：`CREATE TABLE IF NOT EXISTS` 对已存在的表是 no-op，
/// 旧版 vault.db（在引入 payload/payload_hash 列之前创建）需要通过
/// `ALTER TABLE ADD COLUMN` 补齐缺失列，否则同步功能查询会报
/// "no such column: payload" 错误。
///
/// 迁移策略：
/// - 通过 PRAGMA table_info 检查列是否存在
/// - 缺失则 ALTER TABLE ADD COLUMN（SQLite 的 ADD COLUMN 不能加 NOT NULL 无默认值）
/// - 同时补齐可能缺失的表（如 totp_entries，CREATE IF NOT EXISTS 会自动建）
fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    // ---- op_log 表：补齐 payload / payload_hash 列（v1 → v2 迁移） ----
    if table_exists(conn, "op_log")? {
        if !column_exists(conn, "op_log", "payload")? {
            // BLOB 列允许 NULL，可直接 ADD COLUMN
            conn.execute("ALTER TABLE op_log ADD COLUMN payload BLOB", [])?;
        }
        if !column_exists(conn, "op_log", "payload_hash")? {
            conn.execute("ALTER TABLE op_log ADD COLUMN payload_hash TEXT", [])?;
        }
        if !column_exists(conn, "op_log", "synced")? {
            conn.execute("ALTER TABLE op_log ADD COLUMN synced INTEGER DEFAULT 0", [])?;
        }
    }

    // ---- categories 表：补齐 parent_id / is_system 列（分类树迁移） ----
    if table_exists(conn, "categories")? {
        if !column_exists(conn, "categories", "parent_id")? {
            conn.execute("ALTER TABLE categories ADD COLUMN parent_id TEXT", [])?;
        }
        if !column_exists(conn, "categories", "is_system")? {
            conn.execute("ALTER TABLE categories ADD COLUMN is_system INTEGER DEFAULT 0", [])?;
        }
    }

    // ---- items 表：补齐 totp_secret / custom_fields / version 列（极早期版本兼容） ----
    if table_exists(conn, "items")? {
        if !column_exists(conn, "items", "totp_secret")? {
            conn.execute("ALTER TABLE items ADD COLUMN totp_secret BLOB", [])?;
        }
        if !column_exists(conn, "items", "custom_fields")? {
            conn.execute("ALTER TABLE items ADD COLUMN custom_fields BLOB", [])?;
        }
        if !column_exists(conn, "items", "version")? {
            conn.execute("ALTER TABLE items ADD COLUMN version INTEGER DEFAULT 1", [])?;
        }
        if !column_exists(conn, "items", "category_id")? {
            conn.execute("ALTER TABLE items ADD COLUMN category_id TEXT", [])?;
        }
        if !column_exists(conn, "items", "folder_id")? {
            conn.execute("ALTER TABLE items ADD COLUMN folder_id TEXT", [])?;
        }
        if !column_exists(conn, "items", "tags")? {
            conn.execute("ALTER TABLE items ADD COLUMN tags TEXT", [])?;
        }
        if !column_exists(conn, "items", "icon")? {
            conn.execute("ALTER TABLE items ADD COLUMN icon TEXT", [])?;
        }
        if !column_exists(conn, "items", "favorite")? {
            conn.execute("ALTER TABLE items ADD COLUMN favorite INTEGER DEFAULT 0", [])?;
        }
        if !column_exists(conn, "items", "deleted_at")? {
            conn.execute("ALTER TABLE items ADD COLUMN deleted_at INTEGER", [])?;
        }
        // 自定义类型关联列（v0.1.3 引入）：旧库补齐后，把 login/api_token
        // 系统分类的条目一次性绑定到同 ID 的预置自定义类型（幂等）
        if !column_exists(conn, "items", "type_id")? {
            conn.execute("ALTER TABLE items ADD COLUMN type_id TEXT", [])?;
        }
        conn.execute(
            "UPDATE items SET type_id = category_id
             WHERE type_id IS NULL AND category_id IN ('login', 'api_token')",
            [],
        )?;
    }

    Ok(())
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        rusqlite::params![table],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
    let rows = stmt.query_map([], |row| {
        let name: String = row.get(1)?;
        Ok(name)
    })?;
    for row in rows {
        if row? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_open_in_memory() {
        let db = Database::in_memory().unwrap();
        // 验证表存在
        let count: i64 = db.conn()
            .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn test_open_file() {
        let path = std::env::temp_dir().join("passwd_test.db");
        let db = Database::open(&path).unwrap();
        let count: i64 = db.conn()
            .query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        drop(db);
        std::fs::remove_file(&path).ok();
    }

    /// 验证旧版 op_log（缺少 payload/payload_hash/synced 列）能被迁移补齐
    #[test]
    fn test_migrate_legacy_op_log() {
        let path = std::env::temp_dir().join("passwd_migrate_test.db");
        // 清理可能残留的旧文件
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{}-wal", path.display())).ok();
        std::fs::remove_file(format!("{}-shm", path.display())).ok();

        // 1. 模拟旧版数据库：手动创建一个缺少 payload/payload_hash/synced 列的 op_log 表
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA journal_mode=DELETE;").unwrap();
            conn.execute_batch(
                r#"CREATE TABLE op_log (
                    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
                    op_id        TEXT NOT NULL UNIQUE,
                    op_type      TEXT NOT NULL,
                    target_type  TEXT NOT NULL,
                    target_id    TEXT NOT NULL,
                    timestamp    INTEGER NOT NULL,
                    device_id    TEXT NOT NULL
                );"#,
            ).unwrap();
            conn.execute(
                "INSERT INTO op_log (op_id, op_type, target_type, target_id, timestamp, device_id)
                 VALUES ('test-1', 'upsert', 'item', 'item-1', 1000, 'dev-1')",
                [],
            ).unwrap();
        }

        // 2. 用 Database::open 打开（会触发 migrate）
        let db = Database::open(&path).unwrap();

        // 3. 验证列已补齐
        assert!(column_exists(db.conn(), "op_log", "payload").unwrap());
        assert!(column_exists(db.conn(), "op_log", "payload_hash").unwrap());
        assert!(column_exists(db.conn(), "op_log", "synced").unwrap());

        // 4. 验证旧数据仍在，且能用包含 payload 的查询语句读取
        let row: (i64, String, String, String, String, i64, String, Option<Vec<u8>>, Option<String>, i32) = {
            let mut stmt = db.conn()
                .prepare("SELECT seq, op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced FROM op_log WHERE op_id = 'test-1'")
                .unwrap();
            stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))
                .unwrap()
        };
        assert_eq!(row.1, "test-1");
        assert_eq!(row.9, 0); // synced 默认值 0

        drop(db);
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{}-wal", path.display())).ok();
        std::fs::remove_file(format!("{}-shm", path.display())).ok();
    }

    /// 验证全新数据库打开后所有同步相关列就绪
    #[test]
    fn test_fresh_db_has_sync_columns() {
        let db = Database::in_memory().unwrap();
        assert!(column_exists(db.conn(), "op_log", "payload").unwrap());
        assert!(column_exists(db.conn(), "op_log", "payload_hash").unwrap());
        assert!(column_exists(db.conn(), "op_log", "synced").unwrap());
        // 同步状态表
        assert!(table_exists(db.conn(), "sync_state").unwrap());
        // 设备元信息表
        assert!(table_exists(db.conn(), "device_meta").unwrap());
        // TOTP 表
        assert!(table_exists(db.conn(), "totp_entries").unwrap());
    }
}
