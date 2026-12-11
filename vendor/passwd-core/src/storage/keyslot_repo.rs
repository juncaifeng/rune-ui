use rusqlite::{params, Connection};
use crate::crypto::{kdf, keyslot::{KeySlotCollection, KeySlot, SlotType}};

pub fn save_keyslots(conn: &Connection, collection: &KeySlotCollection) -> Result<(), Error> {
    // 清空旧密钥槽
    conn.execute("DELETE FROM key_slots", [])?;
    let now = now_ms();
    for (i, slot) in collection.slots.iter().enumerate() {
        conn.execute(
            "INSERT INTO key_slots (slot_id, slot_type, encrypted_k, salt, kdf_params, created_at, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)",
            params![
                i as i32,
                slot.slot_type as i32,
                slot.encrypted_master_key,
                slot.kdf_params.salt,
                serde_json::to_string(&slot.kdf_params)?,
                now,
            ],
        )?;
    }
    Ok(())
}

pub fn load_keyslots(conn: &Connection) -> Result<KeySlotCollection, Error> {
    let mut stmt = conn.prepare(
        "SELECT slot_type, encrypted_k, salt, kdf_params FROM key_slots WHERE enabled=1 ORDER BY slot_id"
    )?;
    let slots = stmt.query_map([], |row| {
        let slot_type_int: i32 = row.get(0)?;
        let slot_type = match slot_type_int {
            0 => SlotType::MasterPassword,
            1 => SlotType::RecoveryKey,
            2 => SlotType::PhoneKey,
            _ => SlotType::MasterPassword,
        };
        let encrypted_master_key: Vec<u8> = row.get(1)?;
        let _salt: Vec<u8> = row.get(2)?;
        let kdf_params_str: String = row.get(3)?;
        let kdf_params: kdf::KdfParams = serde_json::from_str(&kdf_params_str).unwrap_or_default();
        Ok(KeySlot {
            slot_type,
            encrypted_master_key,
            kdf_params,
        })
    })?;

    let mut collection = KeySlotCollection::default();
    for slot in slots {
        collection.slots.push(slot?);
    }
    Ok(collection)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::Database;

    #[test]
    fn test_save_and_load_keyslots() {
        let db = Database::in_memory().unwrap();
        let collection = KeySlotCollection::new_with_master_password(b"test-password").unwrap();

        save_keyslots(db.conn(), &collection).unwrap();
        let loaded = load_keyslots(db.conn()).unwrap();

        assert_eq!(loaded.slots.len(), 1);
        let key = loaded.unlock_with_master_password(b"test-password").unwrap();
        assert_eq!(key.len(), 32);
    }

    #[test]
    fn test_save_and_load_with_recovery() {
        let db = Database::in_memory().unwrap();
        let (collection, mnemonic) = KeySlotCollection::new_with_master_and_recovery(b"test-password").unwrap();

        save_keyslots(db.conn(), &collection).unwrap();
        let loaded = load_keyslots(db.conn()).unwrap();

        assert_eq!(loaded.slots.len(), 2);
        // 主密码解锁
        let key1 = loaded.unlock_with_master_password(b"test-password").unwrap();
        // 助记词解锁
        let key2 = loaded.unlock_with_mnemonic(&mnemonic).unwrap();
        assert_eq!(key1, key2);
    }
}
