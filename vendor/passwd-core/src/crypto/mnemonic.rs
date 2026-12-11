use bip39::{Mnemonic, Language};

/// 生成 24 词 BIP39 助记词 (256-bit entropy)
pub fn generate_mnemonic() -> Result<Mnemonic, bip39::Error> {
    Mnemonic::generate_in(Language::English, 24)
}

/// 从助记词派生 256-bit 密钥
pub fn mnemonic_to_key(mnemonic: &Mnemonic) -> [u8; 32] {
    let seed = mnemonic.to_seed("");
    let mut key = [0u8; 32];
    key.copy_from_slice(&seed[..32]);
    key
}

/// 从助记词字符串解析
pub fn parse_mnemonic(s: &str) -> Result<Mnemonic, bip39::Error> {
    Mnemonic::parse_in_normalized(Language::English, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_and_parse_roundtrip() {
        let mnemonic = generate_mnemonic().unwrap();
        let words = mnemonic.to_string();
        let parsed = parse_mnemonic(&words).unwrap();
        assert_eq!(mnemonic.to_seed(""), parsed.to_seed(""));
    }

    #[test]
    fn test_mnemonic_to_key_deterministic() {
        let mnemonic = generate_mnemonic().unwrap();
        let key1 = mnemonic_to_key(&mnemonic);
        let key2 = mnemonic_to_key(&mnemonic);
        assert_eq!(key1, key2);
    }

    #[test]
    fn test_24_words() {
        let mnemonic = generate_mnemonic().unwrap();
        let word_count = mnemonic.to_string().split_whitespace().count();
        assert_eq!(word_count, 24);
    }
}
