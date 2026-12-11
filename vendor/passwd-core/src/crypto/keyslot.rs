use crate::crypto::{cipher, kdf};
use crate::crypto::mnemonic;
use serde::{Deserialize, Serialize};

/// 密钥槽类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotType {
    MasterPassword = 0,
    RecoveryKey = 1,
    PhoneKey = 2,
}

/// 密钥槽: 存储用 KEK 加密后的主密钥 K
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeySlot {
    pub slot_type: SlotType,
    pub encrypted_master_key: Vec<u8>, // cipher::encrypt(K, KEK) 的输出
    pub kdf_params: kdf::KdfParams,
}

/// 密钥槽集合 (一个 vault 的所有密钥槽)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KeySlotCollection {
    pub slots: Vec<KeySlot>,
}

impl KeySlotCollection {
    /// 创建新的 vault: 生成主密钥 K, 用主密码创建第一个密钥槽
    pub fn new_with_master_password(master_password: &[u8]) -> Result<Self, Error> {
        let master_key = cipher::generate_key();
        let kdf_params = kdf::KdfParams::default();
        let kek = kdf::derive_key(master_password, &kdf_params)?;
        let encrypted_master_key = cipher::encrypt(&kek, &master_key)?;

        Ok(Self {
            slots: vec![KeySlot {
                slot_type: SlotType::MasterPassword,
                encrypted_master_key,
                kdf_params,
            }],
        })
    }

    /// 用主密码解锁: 返回主密钥 K
    pub fn unlock_with_master_password(&self, password: &[u8]) -> Result<[u8; 32], Error> {
        let slot = self.slots.iter()
            .find(|s| s.slot_type == SlotType::MasterPassword)
            .ok_or(Error::SlotNotFound)?;

        let kek = kdf::derive_key(password, &slot.kdf_params)?;
        let master_key = cipher::decrypt(&kek, &slot.encrypted_master_key)?;
        if master_key.len() != 32 {
            return Err(Error::InvalidKeyLength);
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&master_key);
        Ok(key)
    }

    /// 添加恢复密钥槽 (用已有主密钥 K 解锁后调用)
    pub fn add_recovery_slot(&mut self, master_key: &[u8; 32], recovery_key: &[u8; 32]) -> Result<(), Error> {
        let kdf_params = kdf::KdfParams::default();
        let kek = kdf::derive_key(recovery_key, &kdf_params)?;
        let encrypted_master_key = cipher::encrypt(&kek, master_key)?;
        self.slots.push(KeySlot {
            slot_type: SlotType::RecoveryKey,
            encrypted_master_key,
            kdf_params,
        });
        Ok(())
    }

    /// 用恢复密钥解锁
    pub fn unlock_with_recovery_key(&self, recovery_key: &[u8; 32]) -> Result<[u8; 32], Error> {
        let slot = self.slots.iter()
            .find(|s| s.slot_type == SlotType::RecoveryKey)
            .ok_or(Error::SlotNotFound)?;

        let kek = kdf::derive_key(recovery_key, &slot.kdf_params)?;
        let master_key = cipher::decrypt(&kek, &slot.encrypted_master_key)?;
        if master_key.len() != 32 {
            return Err(Error::InvalidKeyLength);
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&master_key);
        Ok(key)
    }

    /// 修改主密码: 重新加密主密钥
    pub fn change_master_password(&mut self, old_password: &[u8], new_password: &[u8]) -> Result<(), Error> {
        let master_key = self.unlock_with_master_password(old_password)?;
        let kdf_params = kdf::KdfParams::default();
        let kek = kdf::derive_key(new_password, &kdf_params)?;
        let encrypted_master_key = cipher::encrypt(&kek, &master_key)?;

        // 替换主密码槽
        if let Some(slot) = self.slots.iter_mut().find(|s| s.slot_type == SlotType::MasterPassword) {
            slot.encrypted_master_key = encrypted_master_key;
            slot.kdf_params = kdf_params;
        }
        Ok(())
    }

    /// 创建新 vault, 同时生成主密码槽和恢复密钥(助记词)槽
    /// 返回 (collection, mnemonic_string)
    pub fn new_with_master_and_recovery(master_password: &[u8]) -> Result<(Self, String), Error> {
        let master_key = cipher::generate_key();

        // 主密码槽
        let kdf_params = kdf::KdfParams::default();
        let kek = kdf::derive_key(master_password, &kdf_params)?;
        let encrypted_master_key = cipher::encrypt(&kek, &master_key)?;

        // 恢复密钥槽
        let mnemonic = mnemonic::generate_mnemonic().map_err(|_| Error::MnemonicGeneration)?;
        let recovery_key = mnemonic::mnemonic_to_key(&mnemonic);
        let recovery_kdf_params = kdf::KdfParams::default();
        let recovery_kek = kdf::derive_key(&recovery_key, &recovery_kdf_params)?;
        let recovery_encrypted_master_key = cipher::encrypt(&recovery_kek, &master_key)?;

        let collection = Self {
            slots: vec![
                KeySlot {
                    slot_type: SlotType::MasterPassword,
                    encrypted_master_key,
                    kdf_params,
                },
                KeySlot {
                    slot_type: SlotType::RecoveryKey,
                    encrypted_master_key: recovery_encrypted_master_key,
                    kdf_params: recovery_kdf_params,
                },
            ],
        };

        Ok((collection, mnemonic.to_string()))
    }

    /// 用助记词解锁
    pub fn unlock_with_mnemonic(&self, mnemonic_str: &str) -> Result<[u8; 32], Error> {
        let mnemonic = mnemonic::parse_mnemonic(mnemonic_str).map_err(|_| Error::InvalidMnemonic)?;
        let recovery_key = mnemonic::mnemonic_to_key(&mnemonic);
        self.unlock_with_recovery_key(&recovery_key)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("key slot not found")]
    SlotNotFound,
    #[error("invalid key length")]
    InvalidKeyLength,
    #[error("KDF error: {0}")]
    Kdf(#[from] argon2::Error),
    #[error("cipher error")]
    Cipher,
    #[error("mnemonic generation failed")]
    MnemonicGeneration,
    #[error("invalid mnemonic")]
    InvalidMnemonic,
}

impl From<chacha20poly1305::Error> for Error {
    fn from(_: chacha20poly1305::Error) -> Self {
        Error::Cipher
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_and_unlock() {
        let collection = KeySlotCollection::new_with_master_password(b"my-password").unwrap();
        let master_key = collection.unlock_with_master_password(b"my-password").unwrap();
        assert_eq!(master_key.len(), 32);
    }

    #[test]
    fn test_wrong_password_fails() {
        let collection = KeySlotCollection::new_with_master_password(b"correct-password").unwrap();
        assert!(collection.unlock_with_master_password(b"wrong-password").is_err());
    }

    #[test]
    fn test_add_recovery_and_unlock() {
        let mut collection = KeySlotCollection::new_with_master_password(b"my-password").unwrap();
        let master_key = collection.unlock_with_master_password(b"my-password").unwrap();
        let recovery_key = cipher::generate_key();
        collection.add_recovery_slot(&master_key, &recovery_key).unwrap();

        // 用恢复密钥解锁
        let master_key_2 = collection.unlock_with_recovery_key(&recovery_key).unwrap();
        assert_eq!(master_key, master_key_2);
    }

    #[test]
    fn test_change_master_password() {
        let mut collection = KeySlotCollection::new_with_master_password(b"old-password").unwrap();
        let original_key = collection.unlock_with_master_password(b"old-password").unwrap();

        collection.change_master_password(b"old-password", b"new-password").unwrap();

        // 旧密码失败
        assert!(collection.unlock_with_master_password(b"old-password").is_err());
        // 新密码成功
        let new_key = collection.unlock_with_master_password(b"new-password").unwrap();
        // 主密钥 K 不变
        assert_eq!(original_key, new_key);
    }
}
