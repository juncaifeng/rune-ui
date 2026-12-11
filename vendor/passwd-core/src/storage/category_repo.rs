use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// 分类（明文结构，与条目类似，name/icon 等非敏感字段直接存储）
///
/// - 系统分类（is_system=1）：登录、API Token、信用卡等，固定不可删除、不可改变父级
/// - 用户分类（is_system=0）：可自由创建多级子分类（parent_id 指向父分类）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    /// 父分类 ID，NULL 表示顶级分类
    pub parent_id: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    pub sort_order: i64,
    pub is_system: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 从数据库读取的分类行（含 deleted_at，用于软删除判断）
#[derive(Debug, Clone)]
pub struct CategoryRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    pub sort_order: i64,
    pub is_system: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
}

pub fn insert_category(conn: &Connection, cat: &Category) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO categories (id, parent_id, name, icon, sort_order, is_system, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![cat.id, cat.parent_id, cat.name, cat.icon, cat.sort_order, cat.is_system as i32, cat.created_at, cat.updated_at],
    )?;
    Ok(())
}

pub fn update_category(conn: &Connection, cat: &Category) -> Result<(), Error> {
    conn.execute(
        "UPDATE categories SET parent_id=?1, name=?2, icon=?3, sort_order=?4, updated_at=?5
         WHERE id=?6",
        params![cat.parent_id, cat.name, cat.icon, cat.sort_order, cat.updated_at, cat.id],
    )?;
    Ok(())
}

pub fn get_category(conn: &Connection, id: &str) -> Result<Option<Category>, Error> {
    let row = get_category_row(conn, id)?;
    match row {
        Some(r) if r.deleted_at.is_none() => Ok(Some(row_to_category(r))),
        _ => Ok(None),
    }
}

pub fn get_category_row(conn: &Connection, id: &str) -> Result<Option<CategoryRow>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, parent_id, name, icon, sort_order, is_system, created_at, updated_at, deleted_at
         FROM categories WHERE id = ?1",
    )?;
    let mut rows = stmt.query_map(params![id], row_to_category_row)?;
    match rows.next() {
        Some(r) => Ok(Some(r?)),
        None => Ok(None),
    }
}

/// 列出所有未删除的分类（flat 列表，前端自行组装树）
pub fn list_categories(conn: &Connection) -> Result<Vec<Category>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, parent_id, name, icon, sort_order, is_system, created_at, updated_at, deleted_at
         FROM categories WHERE deleted_at IS NULL ORDER BY is_system DESC, sort_order ASC, created_at ASC",
    )?;
    let rows = stmt.query_map([], row_to_category_row)?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row_to_category(row?));
    }
    Ok(result)
}

/// 列出所有分类（含已删除，用于同步重建 op_log）
pub fn list_all_categories(conn: &Connection) -> Result<Vec<Category>, Error> {
    let mut stmt = conn.prepare(
        "SELECT id, parent_id, name, icon, sort_order, is_system, created_at, updated_at, deleted_at
         FROM categories ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([], row_to_category_row)?;
    let mut result = Vec::new();
    for row in rows {
        let r = row?;
        if r.deleted_at.is_none() {
            result.push(row_to_category(r));
        }
    }
    Ok(result)
}

/// 软删除分类
pub fn delete_category(conn: &Connection, id: &str) -> Result<(), Error> {
    conn.execute(
        "UPDATE categories SET deleted_at = ?2 WHERE id = ?1",
        params![id, now_ms()],
    )?;
    Ok(())
}

/// 按 deleted_at 软删除（用于同步 delete op）
pub fn delete_category_at(conn: &Connection, id: &str, deleted_at: i64) -> Result<(), Error> {
    conn.execute(
        "UPDATE categories SET deleted_at = ?2 WHERE id = ?1 AND (deleted_at IS NULL OR deleted_at < ?2)",
        params![id, deleted_at],
    )?;
    Ok(())
}

/// 硬删除分类（回收站清空时使用）
pub fn hard_delete_category(conn: &Connection, id: &str) -> Result<(), Error> {
    conn.execute("DELETE FROM categories WHERE id = ?1", params![id])?;
    Ok(())
}

/// upsert 分类（用于同步 apply）：
/// - 若本地已存在且 updated_at 不旧于远端，则跳过
/// - 否则插入或更新，并恢复软删除
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertResult {
    Inserted,
    Updated,
    Skipped,
}

pub fn upsert_category(conn: &Connection, cat: &Category) -> Result<UpsertResult, Error> {
    let existing: Option<CategoryRow> = get_category_row(conn, &cat.id)?;
    match existing {
        Some(row) if row.deleted_at.is_none() && row.updated_at >= cat.updated_at => {
            Ok(UpsertResult::Skipped)
        }
        Some(_) => {
            update_category(conn, cat)?;
            // 恢复软删除
            conn.execute(
                "UPDATE categories SET deleted_at = NULL WHERE id = ?1",
                params![cat.id],
            )?;
            Ok(UpsertResult::Updated)
        }
        None => {
            insert_category(conn, cat)?;
            Ok(UpsertResult::Inserted)
        }
    }
}

/// 统计某分类（含其子分类）下未删除的条目数量，用于删除校验
pub fn count_items_in_tree(conn: &Connection, category_ids: &[String]) -> Result<i64, Error> {
    if category_ids.is_empty() {
        return Ok(0);
    }
    let placeholders = category_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT COUNT(*) FROM items WHERE deleted_at IS NULL AND category_id IN ({})",
        placeholders
    );
    let params: Vec<&dyn rusqlite::ToSql> = category_ids
        .iter()
        .map(|s| s as &dyn rusqlite::ToSql)
        .collect();
    Ok(conn.query_row(&sql, params.as_slice(), |row| row.get(0))?)
}

/// 统计某分类的直接子分类数量
pub fn count_children(conn: &Connection, parent_id: &str) -> Result<i64, Error> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM categories WHERE parent_id = ?1 AND deleted_at IS NULL",
        params![parent_id],
        |row| row.get(0),
    )?)
}

fn row_to_category(row: CategoryRow) -> Category {
    Category {
        id: row.id,
        parent_id: row.parent_id,
        name: row.name,
        icon: row.icon,
        sort_order: row.sort_order,
        is_system: row.is_system,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn row_to_category_row(row: &rusqlite::Row) -> Result<CategoryRow, rusqlite::Error> {
    Ok(CategoryRow {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        name: row.get(2)?,
        icon: row.get(3)?,
        sort_order: row.get(4)?,
        is_system: row.get::<_, i32>(5)? != 0,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        deleted_at: row.get(8)?,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::Database;

    fn test_db() -> Database {
        Database::in_memory().unwrap()
    }

    fn sample(id: &str, parent: Option<&str>) -> Category {
        Category {
            id: id.into(),
            parent_id: parent.map(|s| s.into()),
            name: format!("Cat {}", id),
            icon: None,
            sort_order: 0,
            is_system: false,
            created_at: 1000,
            updated_at: 1000,
        }
    }

    #[test]
    fn test_insert_and_list() {
        let db = test_db();
        insert_category(db.conn(), &sample("a", None)).unwrap();
        insert_category(db.conn(), &sample("a1", Some("a"))).unwrap();
        let all = list_categories(db.conn()).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, "a");
        assert_eq!(all[1].parent_id.as_deref(), Some("a"));
    }

    #[test]
    fn test_soft_delete_and_upsert_restore() {
        let db = test_db();
        insert_category(db.conn(), &sample("a", None)).unwrap();
        delete_category(db.conn(), "a").unwrap();
        assert!(list_categories(db.conn()).unwrap().is_empty());

        // 远端更新的分类应恢复软删除
        let mut remote = sample("a", None);
        remote.updated_at = 2000;
        let r = upsert_category(db.conn(), &remote).unwrap();
        assert_eq!(r, UpsertResult::Updated);
        assert!(list_categories(db.conn()).unwrap().len() == 1);
    }

    #[test]
    fn test_upsert_skip_older() {
        let db = test_db();
        let mut cat = sample("a", None);
        cat.updated_at = 2000;
        insert_category(db.conn(), &cat).unwrap();

        let mut older = sample("a", None);
        older.updated_at = 1000;
        let r = upsert_category(db.conn(), &older).unwrap();
        assert_eq!(r, UpsertResult::Skipped);
    }

    #[test]
    fn test_count_items_in_tree() {
        let db = test_db();
        use crate::storage::item_repo;
        let key = crate::crypto::cipher::generate_key();
        let mut item = item_repo::Item {
            id: "i1".into(),
            title: "t".into(),
            url: None,
            username: None,
            password: None,
            notes: None,
            totp_secret: None,
            custom_fields: None,
            category_id: Some("a".into()),
            type_id: None,
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: 1000,
            updated_at: 1000,
        };
        item_repo::insert_item(db.conn(), &item, &key).unwrap();
        item.id = "i2".into();
        item.category_id = Some("a1".into());
        item_repo::insert_item(db.conn(), &item, &key).unwrap();

        let n = count_items_in_tree(db.conn(), &["a".into(), "a1".into()]).unwrap();
        assert_eq!(n, 2);
    }
}