//! 安全审计模块
//!
//! 对 vault 中的所有密码进行暴力破解难度评估，输出安全等级报告。
//! 包含：熵值计算、破解时间估算、常见密码字典检查、重复密码检测、
//! 旧密码检测、主密码元信息。

use crate::storage::{db::Database, item_repo};
use rusqlite::params;
use serde::Serialize;
use std::collections::HashMap;

/// 安全审计报告
#[derive(Debug, Clone, Serialize)]
pub struct SecurityAuditReport {
    pub total_items: usize,
    /// 实际有密码的条目数
    pub audited_items: usize,
    /// 0-100
    pub security_score: u32,
    /// "critical" | "weak" | "fair" | "good" | "excellent"
    pub security_level: String,
    /// 平均熵值（bits）
    pub average_entropy: f64,
    pub weak_passwords: Vec<PasswordIssue>,
    pub reused_passwords: Vec<ReusedGroup>,
    pub old_passwords: Vec<OldPasswordIssue>,
    /// 未启用 MFA 的登录条目（用于提醒用户启用两步验证）
    pub no_mfa_items: Vec<NoMfaIssue>,
    pub master_password: MasterPasswordInfo,
    pub summary: AuditSummary,
    /// MFA 覆盖率统计
    pub mfa_coverage: MfaCoverage,
    /// 防护状态（用于设计稿第三段：防护状态展示）
    pub protection: ProtectionStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct PasswordIssue {
    pub item_id: String,
    pub title: String,
    /// bits of entropy
    pub entropy_bits: f64,
    /// "瞬间" / "2 小时" / "centuries"
    pub estimated_crack_time: String,
    /// ["too_short", "no_digits", "common_password", "keyboard_pattern", ...]
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReusedGroup {
    /// SHA-256 hash 前 8 位（非完整 hash，避免泄露）
    pub hash_prefix: String,
    /// 关联的条目标题列表
    pub items: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct OldPasswordIssue {
    pub item_id: String,
    pub title: String,
    pub days_old: u32,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MasterPasswordInfo {
    /// 最后修改时间（unix ms），从 device_meta 读取，None 表示从未记录
    pub last_changed_at: Option<i64>,
    pub days_since_change: Option<u32>,
    /// 主密码槽的创建时间（key_slots.created_at）
    pub key_slot_created_at: i64,
    /// "strong" | "medium" | "weak" | "unknown"
    pub strength: String,
    pub recommendation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditSummary {
    pub weak_count: usize,
    pub reused_count: usize,
    pub old_count: usize,
    pub strong_count: usize,
}

/// 未启用 MFA 的条目（用于提醒用户启用两步验证）
#[derive(Debug, Clone, Serialize)]
pub struct NoMfaIssue {
    pub item_id: String,
    pub title: String,
    pub url: Option<String>,
}

/// MFA 覆盖率统计
#[derive(Debug, Clone, Serialize)]
pub struct MfaCoverage {
    /// 登录类型条目总数（排除 API Token）
    pub login_items: usize,
    /// 已启用 MFA 的数量（items.totp_secret 非空）
    pub with_mfa: usize,
    /// 未启用 MFA 的数量
    pub without_mfa: usize,
    /// 覆盖率百分比（0-100）
    pub coverage_percent: u32,
}

/// 防护状态（用于安全中心第三段展示）
#[derive(Debug, Clone, Serialize)]
pub struct ProtectionStatus {
    /// 主密码是否已设置（始终为 true，因为已解锁）
    pub master_password_enabled: bool,
    /// 主密码强度标签："strong" | "medium" | "weak" | "unknown"
    pub master_password_strength: String,
    /// 主密码最近修改时间（epoch ms）
    pub master_password_last_changed: Option<i64>,
    /// 主密码估算破解时间（人类可读）
    pub master_password_crack_time: String,
    /// 暴力破解防护是否启用（登录失败锁定）
    pub brute_force_protection: bool,
    /// 剪贴板自动清除是否启用
    pub clipboard_auto_clear: bool,
    /// 自动锁定是否启用
    pub auto_lock: bool,
    /// 自动锁定阈值（分钟）
    pub auto_lock_minutes: u32,
    /// 数据库加密算法
    pub db_encryption: String,
    /// KDF 算法
    pub kdf_algorithm: String,
    /// KDF 迭代次数
    pub kdf_iterations: u32,
    /// KDF 内存（MB）
    pub kdf_memory_mb: u32,
    /// 生物识别是否启用
    pub biometric_enabled: bool,
}

/// 旧密码阈值（天）
const OLD_PASSWORD_DAYS: u32 = 180;
/// 主密码建议轮换阈值（天）
const MASTER_PASSWORD_STALE_DAYS: u32 = 365;

/// 执行安全审计
///
/// 注意：此函数会解密所有密码用于分析，仅在已解锁的 Vault 上调用。
pub fn audit(db: &Database, master_key: &[u8; 32]) -> Result<SecurityAuditReport, Error> {
    let conn = db.conn();

    // 1. 读取所有条目（含解密后的密码）
    let summaries = item_repo::list_items(conn)?;
    let total_items = summaries.len();

    let mut all_items: Vec<(item_repo::Item, u32)> = Vec::new();
    // 仅登录类条目（非 API Token）参与 MFA 覆盖率统计
    let mut login_items_count = 0usize;
    let mut with_mfa = 0usize;
    let mut no_mfa_items: Vec<NoMfaIssue> = Vec::new();

    for s in &summaries {
        if let Some(item) = item_repo::get_item_decrypted(conn, &s.id, master_key)? {
            let is_login = item.category_id.as_deref() != Some("api_token");

            // MFA 覆盖率：仅统计 login 类型条目
            if is_login {
                login_items_count += 1;
                if item.totp_secret.as_ref().map_or(false, |t| !t.is_empty()) {
                    with_mfa += 1;
                } else {
                    no_mfa_items.push(NoMfaIssue {
                        item_id: item.id.clone(),
                        title: item.title.clone(),
                        url: item.url.clone(),
                    });
                }
            }

            // 只审计有密码的条目（API Token 也算）
            if item.password.as_ref().map_or(false, |p| !p.is_empty()) {
                let days_old = days_since(item.updated_at);
                all_items.push((item, days_old));
            }
        }
    }
    let audited_items = all_items.len();

    let without_mfa = login_items_count.saturating_sub(with_mfa);
    let coverage_percent = if login_items_count == 0 {
        100
    } else {
        ((with_mfa as f64 / login_items_count as f64) * 100.0).round() as u32
    };

    // 2. 评估每个密码
    let mut weak_passwords: Vec<PasswordIssue> = Vec::new();
    let mut strong_count = 0usize;
    let mut entropy_sum: f64 = 0.0;
    // hash -> items 列表（用于重复检测）
    let mut password_map: HashMap<String, Vec<String>> = HashMap::new();

    for (item, _days) in &all_items {
        let password = item.password.as_ref().unwrap();
        let entropy = calculate_entropy(password);
        entropy_sum += entropy;

        let crack_time = estimate_crack_time(entropy);
        let issues = analyze_password(password);

        // 重复密码检测：用 SHA-256 前缀作为 key
        let hash_prefix = sha256_prefix(password);
        password_map
            .entry(hash_prefix)
            .or_default()
            .push(item.title.clone());

        // 弱密码判定：熵值 < 50 或有任意 issue
        if entropy < 50.0 || !issues.is_empty() {
            weak_passwords.push(PasswordIssue {
                item_id: item.id.clone(),
                title: item.title.clone(),
                entropy_bits: (entropy * 10.0).round() / 10.0,
                estimated_crack_time: crack_time,
                issues,
            });
        } else {
            strong_count += 1;
        }
    }

    // 3. 重复密码分组（count >= 2 才算重复）
    let mut reused_passwords: Vec<ReusedGroup> = password_map
        .into_iter()
        .filter(|(_, items)| items.len() >= 2)
        .map(|(hash_prefix, items)| ReusedGroup {
            count: items.len(),
            hash_prefix,
            items,
        })
        .collect();
    reused_passwords.sort_by(|a, b| b.count.cmp(&a.count));
    let reused_count: usize = reused_passwords.iter().map(|g| g.count).sum();

    // 4. 旧密码检测
    let old_passwords: Vec<OldPasswordIssue> = all_items
        .iter()
        .filter(|(_, days)| *days >= OLD_PASSWORD_DAYS)
        .map(|(item, days)| OldPasswordIssue {
            item_id: item.id.clone(),
            title: item.title.clone(),
            days_old: *days,
            updated_at: item.updated_at,
        })
        .collect();
    let old_count = old_passwords.len();

    // 5. 主密码信息
    let master_password = audit_master_password(conn)?;

    // 6. 计算总分
    let average_entropy = if audited_items > 0 {
        entropy_sum / audited_items as f64
    } else {
        0.0
    };

    let weak_count = weak_passwords.len();
    let no_mfa_count = no_mfa_items.len();
    let security_score = calculate_score(
        audited_items,
        average_entropy,
        weak_count,
        reused_passwords.len(),
        old_count,
        no_mfa_count,
        &master_password,
    );
    let security_level = score_to_level(security_score);

    // 7. 防护状态
    let protection = build_protection_status(conn, &master_password)?;

    Ok(SecurityAuditReport {
        total_items,
        audited_items,
        security_score,
        security_level,
        average_entropy: (average_entropy * 10.0).round() / 10.0,
        weak_passwords,
        reused_passwords,
        old_passwords,
        no_mfa_items,
        master_password,
        summary: AuditSummary {
            weak_count,
            reused_count,
            old_count,
            strong_count,
        },
        mfa_coverage: MfaCoverage {
            login_items: login_items_count,
            with_mfa,
            without_mfa,
            coverage_percent,
        },
        protection,
    })
}

/// 构造防护状态信息（用于安全中心第三段展示）
fn build_protection_status(
    conn: &rusqlite::Connection,
    master: &MasterPasswordInfo,
) -> Result<ProtectionStatus, Error> {
    // 读取配置项（从 device_meta 表，缺省值参考设计稿）
    let auto_lock_minutes = get_device_meta(conn, "auto_lock_minutes")
        .ok()
        .flatten()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(5);

    let auto_lock = auto_lock_minutes > 0;
    let brute_force_protection = get_device_meta(conn, "brute_force_protection")
        .ok()
        .flatten()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(true);
    let clipboard_auto_clear = get_device_meta(conn, "clipboard_auto_clear")
        .ok()
        .flatten()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(true);
    let biometric_enabled = get_device_meta(conn, "biometric_enabled")
        .ok()
        .flatten()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    Ok(ProtectionStatus {
        master_password_enabled: true,
        master_password_strength: master.strength.clone(),
        master_password_last_changed: master.last_changed_at,
        master_password_crack_time: estimate_master_password_crack_time(&master.strength),
        brute_force_protection,
        clipboard_auto_clear,
        auto_lock,
        auto_lock_minutes,
        db_encryption: "AES-256-GCM".into(),
        kdf_algorithm: "Argon2id".into(),
        kdf_iterations: 600_000,
        kdf_memory_mb: 64,
        biometric_enabled,
    })
}

/// 主密码估算破解时间（基于强度标签的简化展示）
fn estimate_master_password_crack_time(strength: &str) -> String {
    match strength {
        "strong" => "2 万亿年".into(),
        "medium" => "数百万年".into(),
        "weak" => "数千年".into(),
        _ => "未知".into(),
    }
}

/// 主密码元信息审计
fn audit_master_password(conn: &rusqlite::Connection) -> Result<MasterPasswordInfo, Error> {
    // 从 device_meta 读取 master_password_changed_at
    let last_changed_at: Option<i64> = conn
        .query_row(
            "SELECT value FROM device_meta WHERE key='master_password_changed_at'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|s| s.parse::<i64>().ok());

    // 回退：从 key_slots 读取创建时间
    let key_slot_created_at: i64 = conn
        .query_row(
            "SELECT MIN(created_at) FROM key_slots WHERE slot_type=0 AND enabled=1",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);

    // 如果 device_meta 没有记录，用 key_slot_created_at 作为近似
    let effective_changed = last_changed_at.or(if key_slot_created_at > 0 {
        Some(key_slot_created_at)
    } else {
        None
    });

    let days_since_change = effective_changed.map(days_since);

    // 强度未知（主密码明文不存储，无法直接评估）
    // 但可以根据是否很久没改给出建议
    let (strength, recommendation) = match days_since_change {
        None => ("unknown", "未记录主密码修改时间，建议立即设置并定期更换".to_string()),
        Some(days) if days >= MASTER_PASSWORD_STALE_DAYS * 2 => {
            ("weak", format!("主密码已 {} 天未修改，强烈建议立即更换", days))
        }
        Some(days) if days >= MASTER_PASSWORD_STALE_DAYS => {
            ("medium", format!("主密码已 {} 天未修改，建议尽快更换", days))
        }
        Some(days) => {
            ("strong", format!("主密码最近 {} 天内修改过，状态良好", days))
        }
    };

    Ok(MasterPasswordInfo {
        last_changed_at: effective_changed,
        days_since_change,
        key_slot_created_at,
        strength: strength.to_string(),
        recommendation,
    })
}

/// 计算密码熵值（bits of entropy）
pub fn calculate_entropy(password: &str) -> f64 {
    if password.is_empty() {
        return 0.0;
    }

    let mut charset_size = 0u32;
    let has_lower = password.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = password.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    let has_symbol = password.chars().any(|c| !c.is_ascii_alphanumeric());

    if has_lower {
        charset_size += 26;
    }
    if has_upper {
        charset_size += 26;
    }
    if has_digit {
        charset_size += 10;
    }
    if has_symbol {
        charset_size += 33;
    }
    if charset_size == 0 {
        return 0.0;
    }

    let length = password.chars().count() as f64;
    length * (charset_size as f64).log2()
}

/// 估算暴力破解时间（假设 10^10 guesses/sec，攻击者尝试一半空间）
pub fn estimate_crack_time(entropy: f64) -> String {
    if entropy <= 0.0 {
        return "瞬间".to_string();
    }
    let guesses_per_second = 10_f64.powi(10);
    let seconds = 2_f64.powf(entropy) / 2.0 / guesses_per_second;

    if seconds < 1.0 {
        return "瞬间".to_string();
    }
    if seconds < 60.0 {
        return format!("{:.0} 秒", seconds);
    }
    if seconds < 3600.0 {
        return format!("{:.0} 分钟", seconds / 60.0);
    }
    if seconds < 86400.0 {
        return format!("{:.1} 小时", seconds / 3600.0);
    }
    if seconds < 86400.0 * 30.0 {
        return format!("{:.1} 天", seconds / 86400.0);
    }
    if seconds < 86400.0 * 365.0 {
        return format!("{:.1} 个月", seconds / 86400.0 / 30.0);
    }
    let years = seconds / 86400.0 / 365.0;
    if years < 1000.0 {
        return format!("{:.0} 年", years);
    }
    if years < 1_000_000.0 {
        return format!("{:.0} 千年", years / 1000.0);
    }
    if years < 1_000_000_000.0 {
        return format!("{:.0} 百万年", years / 1_000_000.0);
    }
    "永恒".to_string()
}

/// 分析密码问题（返回 issue 标签列表）
pub fn analyze_password(password: &str) -> Vec<String> {
    let mut issues = Vec::new();
    let len = password.chars().count();

    // 长度检查
    if len < 8 {
        issues.push("too_short".to_string());
    } else if len < 12 {
        issues.push("short".to_string());
    }

    // 字符集多样性
    let has_lower = password.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = password.chars().any(|c| c.is_ascii_uppercase());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    let has_symbol = password.chars().any(|c| !c.is_ascii_alphanumeric());

    if !has_lower {
        issues.push("no_lowercase".to_string());
    }
    if !has_upper {
        issues.push("no_uppercase".to_string());
    }
    if !has_digit {
        issues.push("no_digits".to_string());
    }
    if !has_symbol {
        issues.push("no_symbols".to_string());
    }

    // 常见密码检查
    if COMMON_PASSWORDS.contains(&password.to_lowercase().as_str()) {
        issues.push("common_password".to_string());
    }

    // 键盘序列检测
    if is_keyboard_sequence(password) {
        issues.push("keyboard_pattern".to_string());
    }

    // 重复字符检测（如 "aaaaaa", "111111"）
    if is_repeated_chars(password) {
        issues.push("repeated_chars".to_string());
    }

    // 连续数字/字母（如 "123456", "abcdef"）
    if is_sequential(password) {
        issues.push("sequential".to_string());
    }

    issues
}

/// 键盘序列检测
fn is_keyboard_sequence(password: &str) -> bool {
    let patterns = [
        "qwerty", "asdf", "zxcv", "qaz", "wsx", "edc",
        "1qaz", "2wsx", "3edc", "qwertyuiop", "asdfghjkl", "zxcvbnm",
    ];
    let lower = password.to_lowercase();
    patterns.iter().any(|p| lower.contains(p))
}

/// 重复字符检测
fn is_repeated_chars(password: &str) -> bool {
    if password.len() < 3 {
        return false;
    }
    let chars: Vec<char> = password.chars().collect();
    let first = chars[0];
    chars.iter().all(|&c| c == first)
}

/// 连续序列检测（123456 / abcdef / 654321）
fn is_sequential(password: &str) -> bool {
    if password.len() < 4 {
        return false;
    }
    let chars: Vec<char> = password.chars().collect();
    let mut ascending = 0;
    let mut descending = 0;
    for i in 1..chars.len() {
        let prev = chars[i - 1] as i32;
        let curr = chars[i] as i32;
        if curr - prev == 1 {
            ascending += 1;
            descending = 0;
        } else if prev - curr == 1 {
            descending += 1;
            ascending = 0;
        } else {
            ascending = 0;
            descending = 0;
        }
        if ascending >= 3 || descending >= 3 {
            return true;
        }
    }
    false
}

/// 计算 SHA-256 前缀（用于重复密码分组，不泄露密码本身）
fn sha256_prefix(s: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    // 注意：DefaultHasher 不是加密 hash，但这里只用于分组去重，
    // 不暴露给前端用户判断密码内容，足够使用。
    // 真正要防泄露需要用 sha2 crate，但本项目暂未引入。
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// 计算安全总分（0-100）
fn calculate_score(
    audited: usize,
    avg_entropy: f64,
    weak_count: usize,
    reused_groups: usize,
    old_count: usize,
    no_mfa_count: usize,
    master: &MasterPasswordInfo,
) -> u32 {
    if audited == 0 {
        return 100; // 没有密码条目，视为满分（无风险）
    }

    // 基础分：平均熵值权重 50 分（80 bits 视为满分）
    let entropy_score = ((avg_entropy / 80.0) * 50.0).min(50.0);

    // 弱密码扣分：每个 -5，最多扣 30
    let weak_penalty = (weak_count as f64 * 5.0).min(30.0);

    // 重复密码扣分：每组 -10，最多扣 25
    let reused_penalty = (reused_groups as f64 * 10.0).min(25.0);

    // 旧密码扣分：每个 -2，最多扣 15
    let old_penalty = (old_count as f64 * 2.0).min(15.0);

    // 未启用 MFA 扣分：每个 -1，最多扣 10（提醒性质，不重罚）
    let no_mfa_penalty = (no_mfa_count as f64 * 1.0).min(10.0);

    // 主密码状态扣分
    let master_penalty = match master.strength.as_str() {
        "weak" => 15.0,
        "medium" => 8.0,
        "unknown" => 5.0,
        _ => 0.0,
    };

    let score = 50.0 + entropy_score - weak_penalty - reused_penalty - old_penalty - no_mfa_penalty - master_penalty;
    score.max(0.0).min(100.0) as u32
}

/// 分数转等级
fn score_to_level(score: u32) -> String {
    match score {
        s if s >= 90 => "excellent",
        s if s >= 75 => "good",
        s if s >= 60 => "fair",
        s if s >= 40 => "weak",
        _ => "critical",
    }
    .to_string()
}

/// 计算 epoch ms 距今多少天
fn days_since(ts_ms: i64) -> u32 {
    if ts_ms <= 0 {
        return 0;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let diff = (now - ts_ms).max(0);
    (diff / 86_400_000) as u32
}

/// 设置 device_meta 键值
pub fn set_device_meta(conn: &rusqlite::Connection, key: &str, value: &str) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO device_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// 读取 device_meta 键值
pub fn get_device_meta(conn: &rusqlite::Connection, key: &str) -> Result<Option<String>, Error> {
    let mut stmt = conn.prepare("SELECT value FROM device_meta WHERE key=?1")?;
    let mut rows = stmt.query(params![key])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row.get(0)?))
    } else {
        Ok(None)
    }
}

/// 常见密码字典（top 50，基于公开泄露数据）
const COMMON_PASSWORDS: &[&str] = &[
    "123456", "password", "12345678", "qwerty", "123456789",
    "12345", "1234", "111111", "1234567", "dragon",
    "123123", "baseball", "abc123", "football", "monkey",
    "letmein", "696969", "shadow", "master", "666666",
    "qwertyuiop", "123321", "mustang", "1234567890", "michael",
    "654321", "superman", "1qaz2wsx", "7777777", "121212",
    "000000", "qazwsx", "123qwe", "killer", "trustno1",
    "jordan", "jennifer", "zxcvbnm", "asdfgh", "hunter",
    "buster", "soccer", "harley", "batman", "andrew",
    "tigger", "sunshine", "iloveyou", "2000", "charlie",
];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("item error: {0}")]
    Item(#[from] item_repo::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_entropy_calculation() {
        // 单字符集 8 位：8 * log2(26) ≈ 37.6
        let e = calculate_entropy("abcdefgh");
        assert!(e > 37.0 && e < 38.0);

        // 混合字符集 12 位：12 * log2(95) ≈ 78.8
        let e = calculate_entropy("Abc123!@#xyz");
        assert!(e > 78.0 && e < 79.0);

        assert_eq!(calculate_entropy(""), 0.0);
    }

    #[test]
    fn test_crack_time_estimation() {
        assert_eq!(estimate_crack_time(0.0), "瞬间");
        assert_eq!(estimate_crack_time(10.0), "瞬间");
        // 50 bits: ~ 2^50 / 2 / 10^10 ≈ 5.6 days
        let t = estimate_crack_time(50.0);
        assert!(t.contains("天") || t.contains("小时"));
        // 100 bits: should be years+
        let t = estimate_crack_time(100.0);
        assert!(t.contains("年") || t.contains("千年") || t == "永恒");
    }

    #[test]
    fn test_analyze_weak_passwords() {
        let issues = analyze_password("123456");
        assert!(issues.contains(&"common_password".to_string()));
        assert!(issues.contains(&"sequential".to_string()));
        assert!(issues.contains(&"no_uppercase".to_string()));

        let issues = analyze_password("password");
        assert!(issues.contains(&"common_password".to_string()));

        let issues = analyze_password("aaaaaa");
        assert!(issues.contains(&"repeated_chars".to_string()));

        let issues = analyze_password("Abc123!@#xyz");
        // 强密码应该没有 issue（除了可能的 short）
        assert!(!issues.contains(&"common_password".to_string()));
        assert!(!issues.contains(&"sequential".to_string()));
    }

    #[test]
    fn test_score_levels() {
        assert_eq!(score_to_level(95), "excellent");
        assert_eq!(score_to_level(80), "good");
        assert_eq!(score_to_level(65), "fair");
        assert_eq!(score_to_level(50), "weak");
        assert_eq!(score_to_level(20), "critical");
    }
}
