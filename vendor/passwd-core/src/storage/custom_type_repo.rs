use crate::storage::db::Database;
use crate::storage::item_repo::ItemSummary;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 自定义密码类型的字段定义
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDef {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub default_value: Option<serde_json::Value>,
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub ref_type_id: Option<String>,
    #[serde(default = "default_display")]
    pub display: String, // "plain" | "protected"
}

fn default_display() -> String {
    "plain".to_string()
}

/// 自定义密码类型
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomType {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub color: String,
    pub field_defs: Vec<FieldDef>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 自定义类型计数（带条目数）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomTypeWithCount {
    #[serde(flatten)]
    pub custom_type: CustomType,
    pub item_count: i64,
}

pub struct CustomTypeRepo<'a> {
    pub db: &'a Database,
}

impl<'a> CustomTypeRepo<'a> {
    pub fn list(&self) -> Result<Vec<CustomType>, rusqlite::Error> {
        let conn = self.db.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, icon, color, field_defs, builtin, sort_order, created_at, updated_at
             FROM custom_types
             WHERE deleted_at IS NULL
             ORDER BY sort_order ASC, created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let field_defs_raw: String = row.get(4)?;
            let field_defs: Vec<FieldDef> =
                serde_json::from_str(&field_defs_raw).unwrap_or_default();
            Ok(CustomType {
                id: row.get(0)?,
                name: row.get(1)?,
                icon: row.get(2)?,
                color: row.get(3)?,
                field_defs,
                builtin: row.get::<_, i64>(5)? != 0,
                sort_order: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
            })
        })?;
        rows.collect()
    }

    pub fn list_with_counts(&self) -> Result<Vec<CustomTypeWithCount>, rusqlite::Error> {
        let types = self.list()?;
        let conn = self.db.conn();
        let mut stmt = conn.prepare(
            "SELECT COUNT(*) FROM items WHERE type_id = ?1 AND deleted_at IS NULL",
        )?;
        let mut out = Vec::with_capacity(types.len());
        for t in types {
            let count: i64 = stmt.query_row([&t.id], |r| r.get(0))?;
            out.push(CustomTypeWithCount {
                custom_type: t,
                item_count: count,
            });
        }
        Ok(out)
    }

    pub fn get(&self, id: &str) -> Result<Option<CustomType>, rusqlite::Error> {
        let conn = self.db.conn();
        let row = conn
            .query_row(
                "SELECT id, name, icon, color, field_defs, builtin, sort_order, created_at, updated_at
                 FROM custom_types
                 WHERE id = ?1 AND deleted_at IS NULL",
                [id],
                |row| {
                    let field_defs_raw: String = row.get(4)?;
                    let field_defs: Vec<FieldDef> =
                        serde_json::from_str(&field_defs_raw).unwrap_or_default();
                    Ok(CustomType {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        icon: row.get(2)?,
                        color: row.get(3)?,
                        field_defs,
                        builtin: row.get::<_, i64>(5)? != 0,
                        sort_order: row.get(6)?,
                        created_at: row.get(7)?,
                        updated_at: row.get(8)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn create(&self, ct: &CustomType) -> Result<(), rusqlite::Error> {
        let field_defs_json = serde_json::to_string(&ct.field_defs).unwrap_or_else(|_| "[]".into());
        let conn = self.db.conn();
        conn.execute(
            "INSERT INTO custom_types
                (id, name, icon, color, field_defs, builtin, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                ct.id,
                ct.name,
                ct.icon,
                ct.color,
                field_defs_json,
                ct.builtin as i64,
                ct.sort_order,
                ct.created_at,
                ct.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update(&self, ct: &CustomType) -> Result<(), rusqlite::Error> {
        let field_defs_json = serde_json::to_string(&ct.field_defs).unwrap_or_else(|_| "[]".into());
        let conn = self.db.conn();
        conn.execute(
            "UPDATE custom_types
                SET name = ?1, icon = ?2, color = ?3, field_defs = ?4,
                    sort_order = ?5, updated_at = ?6
              WHERE id = ?7 AND deleted_at IS NULL",
            params![
                ct.name,
                ct.icon,
                ct.color,
                field_defs_json,
                ct.sort_order,
                ct.updated_at,
                ct.id,
            ],
        )?;
        Ok(())
    }

    /// 软删除；若仍有条目关联或是内置类型则返回错误
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let conn = self.db.conn();
        // 内置类型不允许删除
        let builtin: i64 = conn
            .query_row(
                "SELECT builtin FROM custom_types WHERE id = ?1 AND deleted_at IS NULL",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if builtin != 0 {
            return Err("预置类型不可删除".to_string());
        }
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM items WHERE type_id = ?1 AND deleted_at IS NULL",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if count > 0 {
            return Err(format!("该类型下还有 {count} 条条目，无法删除"));
        }
        let now = now_ms();
        conn.execute(
            "UPDATE custom_types SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2 AND deleted_at IS NULL",
            params![now, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 关联到本类型的条目摘要（侧边栏用）
    pub fn items_by_type(&self, type_id: &str) -> Result<Vec<ItemSummary>, rusqlite::Error> {
        // 复用 item_repo::list 的过滤逻辑；此处直接 SQL 拉取简化
        let conn = self.db.conn();
        let mut stmt = conn.prepare(
            "SELECT id, title, url, username, category_id, type_id, folder_id, tags,
                    icon, favorite, created_at, updated_at
             FROM items
             WHERE type_id = ?1 AND deleted_at IS NULL
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map([type_id], |row| {
                let tags_raw: Option<String> = row.get(7)?;
                let tags: Vec<String> = tags_raw
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                Ok(ItemSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    url: row.get(2)?,
                    username: row.get(3)?,
                    category_id: row.get(4)?,
                    type_id: row.get(5)?,
                    folder_id: row.get(6)?,
                    tags,
                    icon: row.get(8)?,
                    favorite: row.get::<_, i64>(9)? != 0,
                    updated_at: row.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
