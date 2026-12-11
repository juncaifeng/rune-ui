//! TOTP (Time-based One-Time Password) 实现
//!
//! 基于 RFC 6238 / RFC 4226 HOTP，支持 SHA1/SHA256/SHA512 算法。
//! 兼容 Google Authenticator / Authy / Microsoft Authenticator 的 otpauth URI 格式。

use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};

/// TOTP 算法类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TotpAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl Default for TotpAlgorithm {
    fn default() -> Self {
        // RFC 6238 默认 SHA1，兼容 Google Authenticator
        TotpAlgorithm::Sha1
    }
}

impl TotpAlgorithm {
    pub fn as_str(&self) -> &'static str {
        match self {
            TotpAlgorithm::Sha1 => "SHA1",
            TotpAlgorithm::Sha256 => "SHA256",
            TotpAlgorithm::Sha512 => "SHA512",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.to_uppercase().as_str() {
            "SHA256" => TotpAlgorithm::Sha256,
            "SHA512" => TotpAlgorithm::Sha512,
            _ => TotpAlgorithm::Sha1,
        }
    }
}

/// TOTP 配置（来自 otpauth URI 或用户输入）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TotpConfig {
    /// 发行方（如 "GitHub"）
    pub issuer: String,
    /// 账户名（如 "user@example.com"）
    pub account: String,
    /// 共享密钥（Base32 编码的原始字符串，如 "JBSWY3DPEHPK3PXP"）
    pub secret: String,
    #[serde(default)]
    pub algorithm: TotpAlgorithm,
    /// 数字位数，通常 6 或 8
    #[serde(default = "default_digits")]
    pub digits: u32,
    /// 时间步长（秒），通常 30
    #[serde(default = "default_period")]
    pub period: u32,
}

fn default_digits() -> u32 {
    6
}
fn default_period() -> u32 {
    30
}

/// TOTP 生成结果
#[derive(Debug, Clone, serde::Serialize)]
pub struct TotpCode {
    /// 当前验证码（字符串形式，可能带前导 0）
    pub code: String,
    /// 当前周期剩余秒数
    pub remaining_seconds: u32,
    /// 当前周期起始时间戳（秒）
    pub current_period: u64,
}

/// 计算 TOTP 验证码
///
/// `timestamp_secs` 为 unix 时间戳（秒），传 0 表示使用当前时间
pub fn generate_totp(config: &TotpConfig, timestamp_secs: u64) -> Result<TotpCode, TotpError> {
    let now = if timestamp_secs == 0 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| TotpError::SystemTime)?
            .as_secs()
    } else {
        timestamp_secs
    };

    let period = if config.period == 0 { 30 } else { config.period };
    let current_period = now / period as u64;
    let remaining = period - (now % period as u64) as u32;

    let code = compute_hotp(config, current_period)?;

    Ok(TotpCode {
        code,
        remaining_seconds: remaining,
        current_period,
    })
}

/// 计算 HOTP（基于计数器的 OTP）
fn compute_hotp(config: &TotpConfig, counter: u64) -> Result<String, TotpError> {
    let key = decode_base32(&config.secret)?;
    let counter_bytes = counter.to_be_bytes();

    let hmac_result: Vec<u8> = match config.algorithm {
        TotpAlgorithm::Sha1 => {
            let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key)
                .map_err(|_| TotpError::InvalidKey)?;
            mac.update(&counter_bytes);
            mac.finalize().into_bytes().to_vec()
        }
        TotpAlgorithm::Sha256 => {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key)
                .map_err(|_| TotpError::InvalidKey)?;
            mac.update(&counter_bytes);
            mac.finalize().into_bytes().to_vec()
        }
        TotpAlgorithm::Sha512 => {
            let mut mac = <Hmac<Sha512> as Mac>::new_from_slice(&key)
                .map_err(|_| TotpError::InvalidKey)?;
            mac.update(&counter_bytes);
            mac.finalize().into_bytes().to_vec()
        }
    };

    // Dynamic truncation（RFC 4226）
    let offset = (hmac_result[hmac_result.len() - 1] & 0x0f) as usize;
    let truncated: u32 = ((hmac_result[offset] as u32 & 0x7f) << 24)
        | ((hmac_result[offset + 1] as u32) << 16)
        | ((hmac_result[offset + 2] as u32) << 8)
        | (hmac_result[offset + 3] as u32);

    let digits = if config.digits == 0 { 6 } else { config.digits };
    let modulus = 10u32.pow(digits);
    let code_num = truncated % modulus;

    // 补前导 0
    Ok(format!("{:0width$}", code_num, width = digits as usize))
}

/// Base32 解码（RFC 4648，不区分大小写，忽略空格和连字符）
fn decode_base32(s: &str) -> Result<Vec<u8>, TotpError> {
    use data_encoding::{DecodeError, BASE32};

    let cleaned: String = s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if cleaned.is_empty() {
        return Err(TotpError::EmptySecret);
    }

    // BASE32 默认需要 padding，但很多 TOTP secret 不带 padding，自动补齐
    let padded = pad_base32(&cleaned);
    BASE32
        .decode(padded.as_bytes())
        .map_err(|e: DecodeError| TotpError::InvalidBase32(e.to_string()))
}

/// 补齐 Base32 padding（8 字符为一组）
fn pad_base32(s: &str) -> String {
    let mut s = s.to_string();
    let rem = s.len() % 8;
    if rem != 0 {
        let pad = 8 - rem;
        s.push_str(&"=".repeat(pad));
    }
    s
}

/// 解析 otpauth URI（Google Authenticator 导出格式）
///
/// 格式：`otpauth://totp/Issuer:account?secret=XXX&issuer=YYY&algorithm=SHA1&digits=6&period=30`
pub fn parse_otpauth_uri(uri: &str) -> Result<TotpConfig, TotpError> {
    let uri = uri.trim();

    if !uri.starts_with("otpauth://totp/") {
        return Err(TotpError::InvalidUri("URI 必须以 otpauth://totp/ 开头".into()));
    }

    // 分离 path 和 query
    let rest = &uri["otpauth://totp/".len()..];
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));

    // path 形如 "Issuer:account" 或 "account"
    let (issuer_from_path, account) = match path.split_once(':') {
        Some((i, a)) => (i.to_string(), a.to_string()),
        None => (String::new(), path.to_string()),
    };

    // 解析 query 参数
    let mut secret = String::new();
    let mut issuer = issuer_from_path;
    let mut algorithm = TotpAlgorithm::Sha1;
    let mut digits = 6u32;
    let mut period = 30u32;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "secret" => secret = v.to_string(),
            "issuer" => {
                // query 中的 issuer 优先于 path 中的
                if !v.is_empty() {
                    issuer = v.to_string();
                }
            }
            "algorithm" => algorithm = TotpAlgorithm::from_str(v),
            "digits" => {
                digits = v.parse().unwrap_or(6);
            }
            "period" => {
                period = v.parse().unwrap_or(30);
            }
            _ => {}
        }
    }

    if secret.is_empty() {
        return Err(TotpError::InvalidUri("缺少 secret 参数".into()));
    }

    Ok(TotpConfig {
        issuer,
        account,
        secret,
        algorithm,
        digits,
        period,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum TotpError {
    #[error("system time error")]
    SystemTime,
    #[error("invalid secret key")]
    InvalidKey,
    #[error("empty secret")]
    EmptySecret,
    #[error("invalid base32 encoding: {0}")]
    InvalidBase32(String),
    #[error("invalid otpauth URI: {0}")]
    InvalidUri(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 附录 B 的测试向量
    /// Secret "12345678901234567890" (ASCII) -> Base32: GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ
    #[test]
    fn test_rfc6238_vectors_sha1() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        let config = TotpConfig {
            issuer: "Test".into(),
            account: "user".into(),
            secret: secret.into(),
            algorithm: TotpAlgorithm::Sha1,
            digits: 8,
            period: 30,
        };

        // RFC 6238 测试向量（8 位 SHA1）
        let test_cases = [
            (59u64, "94287082"),
            (1111111109, "07081804"),
            (1111111111, "14050471"),
            (1234567890, "89005924"),
            (2000000000, "69279037"),
        ];

        for (ts, expected) in test_cases {
            let result = generate_totp(&config, ts).unwrap();
            assert_eq!(result.code, expected, "ts={} expected={} got={}", ts, expected, result.code);
        }
    }

    #[test]
    fn test_standard_6digit() {
        // 标准的 6 位 30 秒 SHA1（最常见配置）
        let secret = "JBSWY3DPEHPK3PXP"; // "Hello!" in Base32
        let config = TotpConfig {
            issuer: "Test".into(),
            account: "user".into(),
            secret: secret.into(),
            algorithm: TotpAlgorithm::Sha1,
            digits: 6,
            period: 30,
        };

        let result = generate_totp(&config, 1234567890).unwrap();
        assert_eq!(result.code.len(), 6);
        assert!(result.code.chars().all(|c| c.is_ascii_digit()));
        assert!(result.remaining_seconds <= 30);
    }

    #[test]
    fn test_parse_otpauth_uri() {
        let uri = "otpauth://totp/GitHub:user@example.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub&algorithm=SHA1&digits=6&period=30";
        let config = parse_otpauth_uri(uri).unwrap();
        assert_eq!(config.issuer, "GitHub");
        assert_eq!(config.account, "user@example.com");
        assert_eq!(config.secret, "JBSWY3DPEHPK3PXP");
        assert_eq!(config.algorithm, TotpAlgorithm::Sha1);
        assert_eq!(config.digits, 6);
        assert_eq!(config.period, 30);
    }

    #[test]
    fn test_base32_no_padding() {
        // 不带 padding 的 Base32 也能正确解码
        let secret = "JBSWY3DPEHPK3PXP";
        let config = TotpConfig {
            issuer: "T".into(),
            account: "u".into(),
            secret: secret.into(),
            algorithm: TotpAlgorithm::Sha1,
            digits: 6,
            period: 30,
        };
        let result = generate_totp(&config, 1234567890).unwrap();
        assert_eq!(result.code.len(), 6);
    }
}
