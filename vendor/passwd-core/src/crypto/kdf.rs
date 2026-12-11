use argon2::{Argon2, Algorithm, Version, Params};
use rand::RngCore;

/// Argon2id 参数
pub const KDF_TIME_COST: u32 = 3;
pub const KDF_MEMORY_COST: u32 = 65536; // 64 MB
pub const KDF_PARALLELISM: u32 = 4;
pub const SALT_LEN: usize = 16;
pub const KEY_LEN: usize = 32; // 256-bit

/// KDF 参数, 可序列化存储
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct KdfParams {
    pub time_cost: u32,
    pub memory_cost: u32,
    pub parallelism: u32,
    pub salt: Vec<u8>,
}

impl Default for KdfParams {
    fn default() -> Self {
        let mut salt = vec![0u8; SALT_LEN];
        rand::thread_rng().fill_bytes(&mut salt);
        Self {
            time_cost: KDF_TIME_COST,
            memory_cost: KDF_MEMORY_COST,
            parallelism: KDF_PARALLELISM,
            salt,
        }
    }
}

/// 从密码派生 256-bit 密钥
pub fn derive_key(password: &[u8], params: &KdfParams) -> Result<[u8; KEY_LEN], argon2::Error> {
    let argon2 = Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(params.memory_cost, params.time_cost, params.parallelism, Some(KEY_LEN))?,
    );
    let mut key = [0u8; KEY_LEN];
    argon2.hash_password_into(password, &params.salt, &mut key)?;
    Ok(key)
}

/// 生成随机 salt
pub fn generate_salt() -> Vec<u8> {
    let mut salt = vec![0u8; SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    salt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_derive_key_deterministic() {
        let params = KdfParams {
            time_cost: 1,
            memory_cost: 4096,
            parallelism: 1,
            salt: vec![0u8; SALT_LEN],
        };
        let key1 = derive_key(b"password123", &params).unwrap();
        let key2 = derive_key(b"password123", &params).unwrap();
        assert_eq!(key1, key2);
    }

    #[test]
    fn test_different_passwords_different_keys() {
        let params = KdfParams {
            time_cost: 1,
            memory_cost: 4096,
            parallelism: 1,
            salt: vec![0u8; SALT_LEN],
        };
        let key1 = derive_key(b"password123", &params).unwrap();
        let key2 = derive_key(b"password456", &params).unwrap();
        assert_ne!(key1, key2);
    }

    #[test]
    fn test_different_salts_different_keys() {
        let salt1 = vec![0u8; SALT_LEN];
        let mut salt2 = vec![0u8; SALT_LEN];
        salt2[0] = 1;
        let params1 = KdfParams { time_cost: 1, memory_cost: 4096, parallelism: 1, salt: salt1 };
        let params2 = KdfParams { time_cost: 1, memory_cost: 4096, parallelism: 1, salt: salt2 };
        let key1 = derive_key(b"password123", &params1).unwrap();
        let key2 = derive_key(b"password123", &params2).unwrap();
        assert_ne!(key1, key2);
    }
}
