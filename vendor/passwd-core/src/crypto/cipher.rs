use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce, aead::{Aead, OsRng, AeadCore},
};
use rand::RngCore;

pub const NONCE_LEN: usize = 12; // 96-bit nonce for ChaCha20-Poly1305
pub const TAG_LEN: usize = 16;   // Poly1305 auth tag

/// 加密结果: nonce + ciphertext (含 auth tag)
pub fn encrypt(key: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, chacha20poly1305::Error> {
    let cipher = ChaCha20Poly1305::new(key.into());
    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = cipher.encrypt(&nonce, plaintext)?;
    // 输出格式: nonce(12B) || ciphertext
    let mut result = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    result.extend_from_slice(&nonce);
    result.extend_from_slice(&ciphertext);
    Ok(result)
}

/// 解密: 输入为 nonce + ciphertext
pub fn decrypt(key: &[u8; 32], data: &[u8]) -> Result<Vec<u8>, chacha20poly1305::Error> {
    if data.len() < NONCE_LEN {
        return Err(chacha20poly1305::Error);
    }
    let (nonce_bytes, ciphertext) = data.split_at(NONCE_LEN);
    let nonce = Nonce::from_slice(nonce_bytes);
    let cipher = ChaCha20Poly1305::new(key.into());
    cipher.decrypt(nonce, ciphertext)
}

/// 生成随机 256-bit 密钥
pub fn generate_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_roundtrip() {
        let key = generate_key();
        let plaintext = b"hello world this is a secret password";
        let encrypted = encrypt(&key, plaintext).unwrap();
        let decrypted = decrypt(&key, &encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn test_encrypt_different_each_time() {
        let key = generate_key();
        let plaintext = b"same plaintext";
        let enc1 = encrypt(&key, plaintext).unwrap();
        let enc2 = encrypt(&key, plaintext).unwrap();
        // nonce 不同, 密文不同
        assert_ne!(enc1, enc2);
        // 但都能解密
        assert_eq!(decrypt(&key, &enc1).unwrap(), plaintext);
        assert_eq!(decrypt(&key, &enc2).unwrap(), plaintext);
    }

    #[test]
    fn test_decrypt_with_wrong_key_fails() {
        let key1 = generate_key();
        let key2 = generate_key();
        let encrypted = encrypt(&key1, b"secret").unwrap();
        assert!(decrypt(&key2, &encrypted).is_err());
    }

    #[test]
    fn test_tampered_ciphertext_fails() {
        let key = generate_key();
        let mut encrypted = encrypt(&key, b"secret").unwrap();
        // 篡改密文最后一个字节
        let last = encrypted.len() - 1;
        encrypted[last] ^= 0xff;
        assert!(decrypt(&key, &encrypted).is_err());
    }
}
