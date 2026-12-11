//! 主密码暴力破解防护：倍增锁定机制
//!
//! 设计：
//! - 锁定状态持久化到 `<vault_path>.lockout.json`（与 vault.db 同目录）
//! - 即使进程重启，锁定状态也会保留
//! - 失败次数达到阈值时触发锁定，锁定时长按倍增策略递增
//! - 锁定期间无法尝试解锁（即使输入正确密码也拒绝）
//! - 成功解锁后重置所有计数
//!
//! 倍增策略：
//! - 第 1 次锁定：30 秒
//! - 第 2 次锁定：60 秒
//! - 第 3 次锁定：120 秒
//! - 第 N 次锁定：30 * 2^(N-1) 秒
//! - 上限：30 分钟（1800 秒）
//!
//! 阈值：连续失败 5 次触发锁定
//! 重置：成功解锁后清零；锁定解除后失败计数也清零（但 lockout_level 保留，下次锁定时长按 level+1 计算）

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 失败次数阈值：连续失败达到此值即触发锁定
pub const FAILED_THRESHOLD: u32 = 5;

/// 基础锁定时长（秒），第 1 次锁定使用此时长
pub const BASE_LOCKOUT_SECS: u64 = 30;

/// 最大锁定时长（秒），30 分钟
pub const MAX_LOCKOUT_SECS: u64 = 30 * 60;

/// 锁定状态文件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockoutState {
    /// 当前连续失败次数（成功后清零，锁定解除后也清零）
    pub failed_attempts: u32,
    /// 锁定截止时间（epoch 毫秒），0 表示未锁定
    pub lockout_until_ms: u64,
    /// 历史锁定等级（用于倍增计算），每次触发锁定 +1
    pub lockout_level: u32,
    /// 最近一次失败时间（epoch 毫秒）
    pub last_failed_at_ms: u64,
}

impl Default for LockoutState {
    fn default() -> Self {
        Self {
            failed_attempts: 0,
            lockout_until_ms: 0,
            lockout_level: 0,
            last_failed_at_ms: 0,
        }
    }
}

/// 锁定状态查询结果
#[derive(Debug, Clone, Serialize)]
pub struct LockoutStatus {
    /// 是否处于锁定状态
    pub locked: bool,
    /// 锁定剩余毫秒数（未锁定时为 0）
    pub remaining_ms: u64,
    /// 当前连续失败次数
    pub failed_attempts: u32,
    /// 触发锁定阈值
    pub threshold: u32,
    /// 历史锁定等级
    pub lockout_level: u32,
    /// 暴力破解防护是否启用（来自 device_meta，由调用方传入）
    pub protection_enabled: bool,
    /// 当前锁定等级对应的锁定时长（秒），未锁定时为 0
    pub current_lockout_secs: u64,
    /// 下次失败会触发的锁定时长（秒），若达到阈值
    pub next_lockout_secs: u64,
}

impl LockoutStatus {
    pub fn can_attempt(&self) -> bool {
        !self.locked
    }
}

/// 锁定操作错误
#[derive(Debug)]
pub enum LockoutError {
    Io(std::io::Error),
    Serde(serde_json::Error),
}

impl std::fmt::Display for LockoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockoutError::Io(e) => write!(f, "lockout io: {}", e),
            LockoutError::Serde(e) => write!(f, "lockout serde: {}", e),
        }
    }
}

impl std::error::Error for LockoutError {}

impl From<std::io::Error> for LockoutError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<serde_json::Error> for LockoutError {
    fn from(e: serde_json::Error) -> Self {
        Self::Serde(e)
    }
}

/// 获取锁定状态文件路径（与 vault.db 同目录，文件名 `<vault_filename>.lockout.json`）
pub fn lockout_file_path(vault_path: &Path) -> PathBuf {
    let mut p = vault_path.to_path_buf();
    // 在文件名后追加 .lockout.json
    let mut new_name = p.file_name().map(|s| s.to_os_string()).unwrap_or_default();
    new_name.push(".lockout.json");
    p.set_file_name(new_name);
    p
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 读取锁定状态（文件不存在则返回默认状态）
pub fn load(vault_path: &Path) -> Result<LockoutState, LockoutError> {
    let p = lockout_file_path(vault_path);
    if !p.exists() {
        return Ok(LockoutState::default());
    }
    let content = fs::read_to_string(&p)?;
    if content.trim().is_empty() {
        return Ok(LockoutState::default());
    }
    let state: LockoutState = serde_json::from_str(&content)?;
    Ok(state)
}

/// 写入锁定状态
pub fn save(vault_path: &Path, state: &LockoutState) -> Result<(), LockoutError> {
    let p = lockout_file_path(vault_path);
    // 确保父目录存在
    if let Some(parent) = p.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    let content = serde_json::to_string_pretty(state)?;
    fs::write(&p, content)?;
    Ok(())
}

/// 计算给定锁定等级对应的锁定时长（秒）
/// level=1 → 30s, level=2 → 60s, level=3 → 120s, ...
pub fn lockout_secs_for_level(level: u32) -> u64 {
    if level == 0 {
        return 0;
    }
    // 30 * 2^(level-1)
    let secs = BASE_LOCKOUT_SECS.saturating_mul(2u64.saturating_pow(level.saturating_sub(1)));
    secs.min(MAX_LOCKOUT_SECS)
}

/// 查询锁定状态（不修改）
/// `protection_enabled` 来自 device_meta 的 brute_force_protection 设置（"1"=true）
pub fn get_status(vault_path: &Path, protection_enabled: bool) -> Result<LockoutStatus, LockoutError> {
    let state = load(vault_path)?;
    let now = now_ms();
    let locked = state.lockout_until_ms > now;
    let remaining_ms = if locked { state.lockout_until_ms - now } else { 0 };

    // 下次失败会触发的锁定等级和时长
    // 若当前已锁定，下次失败（理论上不可能发生，因为锁定期间拒绝尝试）不影响
    let next_level = state.lockout_level + 1;
    let next_lockout_secs = lockout_secs_for_level(next_level);
    let current_lockout_secs = if locked {
        lockout_secs_for_level(state.lockout_level)
    } else {
        0
    };

    Ok(LockoutStatus {
        locked,
        remaining_ms,
        failed_attempts: state.failed_attempts,
        threshold: FAILED_THRESHOLD,
        lockout_level: state.lockout_level,
        protection_enabled,
        current_lockout_secs,
        next_lockout_secs,
    })
}

/// 尝试解锁前的检查：若处于锁定状态，返回 Err(剩余毫秒)
/// 若未启用暴力破解防护，直接放行
pub fn check_before_attempt(
    vault_path: &Path,
    protection_enabled: bool,
) -> Result<(), LockoutStatus> {
    if !protection_enabled {
        return Ok(());
    }
    let status = get_status(vault_path, protection_enabled).unwrap_or_else(|_| LockoutStatus {
        locked: false,
        remaining_ms: 0,
        failed_attempts: 0,
        threshold: FAILED_THRESHOLD,
        lockout_level: 0,
        protection_enabled,
        current_lockout_secs: 0,
        next_lockout_secs: lockout_secs_for_level(1),
    });
    if status.locked {
        Err(status)
    } else {
        Ok(())
    }
}

/// 记录一次失败尝试：
/// - failed_attempts += 1
/// - 若达到阈值，触发锁定（lockout_level += 1，lockout_until_ms = now + lockout_secs_for_level(level)）
/// - 若未启用防护，仅记录不触发锁定
pub fn record_failure(
    vault_path: &Path,
    protection_enabled: bool,
) -> Result<LockoutStatus, LockoutError> {
    let mut state = load(vault_path)?;
    let now = now_ms();

    // 若当前仍处于锁定状态（不应该发生，因为 check_before_attempt 会拦截），不增加计数
    if state.lockout_until_ms > now {
        return get_status(vault_path, protection_enabled);
    }

    // 锁定已过期但 failed_attempts 未清零：清零（给用户重新开始的机会，但 lockout_level 保留以维持倍增威慑）
    // 注意：这里选择"锁定解除后清零 failed_attempts"策略，避免用户刚解除锁定就因为 1 次手误再次被锁。
    if state.lockout_level > 0 && state.failed_attempts > 0 && state.lockout_until_ms <= now {
        state.failed_attempts = 0;
    }

    state.failed_attempts += 1;
    state.last_failed_at_ms = now;

    // 触发锁定
    if protection_enabled && state.failed_attempts >= FAILED_THRESHOLD {
        state.lockout_level += 1;
        let secs = lockout_secs_for_level(state.lockout_level);
        state.lockout_until_ms = now + secs * 1000;
        // 触发锁定后清零 failed_attempts（下次锁定需要重新累计 5 次）
        state.failed_attempts = 0;
    }

    save(vault_path, &state)?;
    get_status(vault_path, protection_enabled)
}

/// 记录成功解锁：清零所有计数（但保留 lockout_level 作为历史记录）
/// 也可选择完全重置 lockout_level。这里采取"成功解锁后完全重置"策略，
/// 让合法用户不会因为历史失败长期受影响。
pub fn record_success(vault_path: &Path) -> Result<(), LockoutError> {
    let mut state = load(vault_path)?;
    state.failed_attempts = 0;
    state.lockout_until_ms = 0;
    state.lockout_level = 0;
    state.last_failed_at_ms = 0;
    save(vault_path, &state)
}

/// 清除锁定状态（管理员/诊断用途）
pub fn reset(vault_path: &Path) -> Result<(), LockoutError> {
    save(vault_path, &LockoutState::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lockout_secs_for_level() {
        assert_eq!(lockout_secs_for_level(0), 0);
        assert_eq!(lockout_secs_for_level(1), 30);
        assert_eq!(lockout_secs_for_level(2), 60);
        assert_eq!(lockout_secs_for_level(3), 120);
        assert_eq!(lockout_secs_for_level(4), 240);
        assert_eq!(lockout_secs_for_level(5), 480);
        assert_eq!(lockout_secs_for_level(6), 960);
        assert_eq!(lockout_secs_for_level(7), 1800); // 上限
        assert_eq!(lockout_secs_for_level(100), 1800); // 上限
    }
}
