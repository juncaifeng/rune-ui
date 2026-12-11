//! Native Messaging 模块（与浏览器插件通信）
//!
//! 协议：Chrome Native Messaging 规范
//! - 输入：前 4 字节小端 uint32 长度 + UTF-8 JSON
//! - 输出：同上
//!
//! 11 个 action：handshake / unlock / get_password / list_passwords /
//! save_password / generate_password / get_totp / has_mfa / lock / status

use crate::crypto::totp::{self as totp_crypto, TotpConfig};
use crate::storage::item_repo::{self, Item};
use crate::vault::{Vault, LockedVault};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SESSION_TTL: Duration = Duration::from_secs(5 * 60); // 5 分钟

/// 会话令牌管理
pub struct SessionManager {
    sessions: Mutex<HashMap<String, Instant>>,
}

impl SessionManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn issue(&self) -> String {
        let token = generate_session_token();
        let mut sessions = self.sessions.lock().unwrap();
        self.evict_expired(&mut sessions);
        sessions.insert(token.clone(), Instant::now() + SESSION_TTL);
        token
    }

    pub fn validate(&self, token: &str) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        self.evict_expired(&mut sessions);
        sessions.contains_key(token)
    }

    pub fn revoke(&self, token: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.remove(token);
    }

    pub fn revoke_all(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.clear();
    }

    fn evict_expired(&self, sessions: &mut HashMap<String, Instant>) {
        let now = Instant::now();
        sessions.retain(|_, expiry| *expiry > now);
    }

    /// 清理所有过期会话（供外部清理线程调用）
    pub fn evict_expired_now(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        self.evict_expired(&mut sessions);
    }
}

fn generate_session_token() -> String {
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex_encode(&buf)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// Native Messaging 状态（在 main.rs 中通过 Arc 共享）
pub struct NmState {
    pub vault: Mutex<Option<Vault>>,
    pub sessions: SessionManager,
    pub vault_path: Mutex<PathBuf>,
}

impl NmState {
    pub fn new(vault_path: PathBuf) -> Self {
        Self {
            vault: Mutex::new(None),
            sessions: SessionManager::new(),
            vault_path: Mutex::new(vault_path),
        }
    }

    fn is_unlocked(&self) -> bool {
        self.vault.lock().unwrap().is_some()
    }
}

// ===== 消息协议 =====

#[derive(Debug, Deserialize)]
pub struct IncomingMessage {
    pub action: String,
    pub msg_id: String,
    #[serde(default)]
    pub session_token: Option<String>,
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct OutgoingMessage {
    pub msg_id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl OutgoingMessage {
    pub fn ok(msg_id: &str) -> Self {
        Self {
            msg_id: msg_id.to_string(),
            status: "ok".into(),
            error: None,
            session_token: None,
            data: None,
        }
    }

    pub fn err(msg_id: &str, error: &str) -> Self {
        Self {
            msg_id: msg_id.to_string(),
            status: "error".into(),
            error: Some(error.into()),
            session_token: None,
            data: None,
        }
    }
}

// ===== 各 action 的数据结构 =====

#[derive(Debug, Deserialize)]
pub struct HandshakeData {
    #[serde(default)]
    pub origin: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HandshakeResponse {
    pub unlocked: bool,
    pub desktop_version: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct UnlockData {
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct GetPasswordData {
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct PasswordMatch {
    pub id: String,
    pub title: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub totp_available: bool,
}

#[derive(Debug, Deserialize)]
pub struct SavePasswordData {
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GeneratePasswordData {
    #[serde(default = "default_length")]
    pub length: usize,
    #[serde(default = "default_true")]
    pub uppercase: bool,
    #[serde(default = "default_true")]
    pub lowercase: bool,
    #[serde(default = "default_true")]
    pub digits: bool,
    #[serde(default = "default_true")]
    pub symbols: bool,
}

fn default_length() -> usize { 20 }
fn default_true() -> bool { true }

// ===== 主消息循环 =====

pub fn run_loop(state: Arc<NmState>) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut stdin_lock = stdin.lock();
    let mut stdout_lock = stdout.lock();

    loop {
        match read_message(&mut stdin_lock) {
            Ok(None) => break, // EOF
            Ok(Some(raw)) => {
                let msg: IncomingMessage = match serde_json::from_slice(&raw) {
                    Ok(m) => m,
                    Err(e) => {
                        // 无法解析的消息，跳过
                        eprintln!("passwd native messaging: parse error: {}", e);
                        continue;
                    }
                };
                let response = handle_message(&msg, &state);
                if let Err(e) = write_message(&mut stdout_lock, &response) {
                    eprintln!("passwd native messaging: write error: {}", e);
                    break;
                }
            }
            Err(e) => {
                eprintln!("passwd native messaging: read error: {}", e);
                break;
            }
        }
    }
}

fn handle_message(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    match msg.action.as_str() {
        "handshake" => handle_handshake(msg, state),
        "unlock" => handle_unlock(msg, state),
        "status" => handle_status(msg, state),
        "lock" => handle_lock(msg, state),
        "get_password" => require_session(msg, state, handle_get_password),
        "list_passwords" => require_session(msg, state, handle_list_passwords),
        "save_password" => require_session(msg, state, handle_save_password),
        "generate_password" => require_session(msg, state, handle_generate_password),
        // MFA hooks: 获取当前 URL 关联条目的 TOTP 验证码（用于自动填充两步验证输入框）
        "get_totp" => require_session(msg, state, handle_get_totp),
        // MFA hooks: 查询当前 URL 是否需要 MFA（有 totp_secret 的条目）
        "has_mfa" => require_session(msg, state, handle_has_mfa),
        _ => OutgoingMessage::err(&msg.msg_id, &format!("unknown action: {}", msg.action)),
    }
}

fn require_session(
    msg: &IncomingMessage,
    state: &NmState,
    handler: fn(&IncomingMessage, &NmState) -> OutgoingMessage,
) -> OutgoingMessage {
    let token = match &msg.session_token {
        Some(t) => t,
        None => return OutgoingMessage::err(&msg.msg_id, "missing session_token"),
    };
    if !state.sessions.validate(token) {
        return OutgoingMessage::err(&msg.msg_id, "session expired or invalid");
    }
    handler(msg, state)
}

// ===== action 实现 =====

fn handle_handshake(msg: &IncomingMessage, _state: &NmState) -> OutgoingMessage {
    let resp = HandshakeResponse {
        unlocked: _state.is_unlocked(),
        desktop_version: env!("CARGO_PKG_VERSION").to_string(),
        capabilities: vec!["totp".into(), "biometric".into()],
    };
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::to_value(&resp).unwrap());
    out
}

fn handle_status(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::json!({
        "unlocked": state.is_unlocked(),
        "vault_path": state.vault_path.lock().unwrap().to_string_lossy(),
    }));
    out
}

fn handle_unlock(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: UnlockData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let path = state.vault_path.lock().unwrap().clone();
    let locked = match LockedVault::open(&path) {
        Ok(v) => v,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("open vault failed: {}", e)),
    };
    match locked.unlock_with_password(&data.password) {
        Ok(v) => {
            *state.vault.lock().unwrap() = Some(v);
            let token = state.sessions.issue();
            let mut out = OutgoingMessage::ok(&msg.msg_id);
            out.session_token = Some(token);
            out.data = Some(serde_json::json!({ "unlocked": true }));
            out
        }
        Err(e) => OutgoingMessage::err(&msg.msg_id, &format!("unlock failed: {}", e)),
    }
}

fn handle_lock(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    *state.vault.lock().unwrap() = None;
    state.sessions.revoke_all();
    OutgoingMessage::ok(&msg.msg_id)
}

fn handle_get_password(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: GetPasswordData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let guard = state.vault.lock().unwrap();
    let vault = match guard.as_ref() {
        Some(v) => v,
        None => return OutgoingMessage::err(&msg.msg_id, "vault is locked"),
    };
    let summaries = match vault.search_by_url(&data.url) {
        Ok(s) => s,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("search failed: {}", e)),
    };
    let ids: Vec<String> = summaries.iter().map(|s| s.id.clone()).collect();
    let items = match item_repo::decrypt_items_by_ids(vault.conn(), &ids, vault.master_key()) {
        Ok(i) => i,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("decrypt failed: {}", e)),
    };
    let matches: Vec<PasswordMatch> = items
        .into_iter()
        .map(|it| PasswordMatch {
            id: it.id,
            title: it.title,
            username: it.username,
            password: it.password,
            totp_available: it.totp_secret.is_some(),
        })
        .collect();
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::json!({ "matches": matches }));
    out
}

fn handle_list_passwords(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: GetPasswordData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let guard = state.vault.lock().unwrap();
    let vault = match guard.as_ref() {
        Some(v) => v,
        None => return OutgoingMessage::err(&msg.msg_id, "vault is locked"),
    };
    let summaries = match vault.search_by_url(&data.url) {
        Ok(s) => s,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("search failed: {}", e)),
    };
    // list_passwords 不返回明文密码，仅返回摘要
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::json!({ "matches": summaries }));
    out
}

fn handle_save_password(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: SavePasswordData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let guard = state.vault.lock().unwrap();
    let vault = match guard.as_ref() {
        Some(v) => v,
        None => return OutgoingMessage::err(&msg.msg_id, "vault is locked"),
    };
    let item = Item {
        id: String::new(),
        title: data.title,
        url: data.url,
        username: data.username,
        password: data.password,
        notes: data.notes,
        totp_secret: None,
        custom_fields: None,
        category_id: None,
        type_id: None,
        folder_id: None,
        tags: None,
        icon: None,
        favorite: false,
        created_at: 0,
        updated_at: 0,
    };
    match vault.add_item(item) {
        Ok(id) => {
            let mut out = OutgoingMessage::ok(&msg.msg_id);
            out.data = Some(serde_json::json!({ "id": id }));
            out
        }
        Err(e) => OutgoingMessage::err(&msg.msg_id, &format!("save failed: {}", e)),
    }
}

fn handle_generate_password(msg: &IncomingMessage, _state: &NmState) -> OutgoingMessage {
    let data: GeneratePasswordData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(_) => GeneratePasswordData {
            length: 20,
            uppercase: true,
            lowercase: true,
            digits: true,
            symbols: true,
        },
    };
    let password = generate_password_local(
        data.length,
        data.uppercase,
        data.lowercase,
        data.digits,
        data.symbols,
    );
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::json!({ "password": password }));
    out
}

fn generate_password_local(
    length: usize,
    uppercase: bool,
    lowercase: bool,
    digits: bool,
    symbols: bool,
) -> String {
    let mut pool = String::new();
    if lowercase { pool.push_str("abcdefghijklmnopqrstuvwxyz"); }
    if uppercase { pool.push_str("ABCDEFGHIJKLMNOPQRSTUVWXYZ"); }
    if digits { pool.push_str("0123456789"); }
    if symbols { pool.push_str("!@#$%^&*()-_=+[]{}"); }
    if pool.is_empty() {
        pool.push_str("abcdefghijklmnopqrstuvwxyz");
    }
    let pool_bytes = pool.as_bytes();
    let mut rng = rand::rngs::OsRng;
    let mut result = String::with_capacity(length);
    for _ in 0..length {
        let mut idx_buf = [0u8; 4];
        rng.fill_bytes(&mut idx_buf);
        let idx = u32::from_le_bytes(idx_buf) as usize % pool_bytes.len();
        result.push(pool_bytes[idx] as char);
    }
    result
}

// ===== MFA / TOTP 支持 =====

#[derive(Debug, Deserialize)]
pub struct GetTotpData {
    /// 关联条目的 ID（优先使用）
    #[serde(default)]
    pub item_id: Option<String>,
    /// 当前页面 URL（备用：通过 URL 查找关联条目的 totp_secret）
    #[serde(default)]
    pub url: Option<String>,
}

/// MFA 查询结果
#[derive(Debug, Serialize)]
pub struct TotpResponse {
    /// 是否找到 TOTP 配置
    pub available: bool,
    /// 当前验证码（仅当 available=true 时返回）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// 当前周期剩余秒数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_seconds: Option<u32>,
    /// 时间步长（秒）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<u32>,
    /// 数字位数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digits: Option<u32>,
    /// 关联条目 ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// 发行方（用于 UI 显示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    /// 账户名
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// 处理 get_totp 请求：根据 item_id 或 url 查找 TOTP 配置并生成当前验证码
///
/// 优先级：
/// 1. 如果提供 item_id，直接从 items.totp_secret 读取并生成
/// 2. 否则如果提供 url，按 URL 查找带 totp_secret 的条目
/// 3. 都没有则返回 available=false
fn handle_get_totp(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: GetTotpData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let guard = state.vault.lock().unwrap();
    let vault = match guard.as_ref() {
        Some(v) => v,
        None => return OutgoingMessage::err(&msg.msg_id, "vault is locked"),
    };

    // 查找带 totp_secret 的条目
    let target_item: Option<Item> = if let Some(item_id) = data.item_id.as_deref() {
        vault.get_item(item_id).ok().flatten()
    } else if let Some(url) = data.url.as_deref() {
        // 按 URL 搜索，取第一个带 totp_secret 的
        match vault.search_by_url(url) {
            Ok(summaries) => {
                let mut found = None;
                for s in summaries {
                    if let Ok(Some(it)) = vault.get_item(&s.id) {
                        if it.totp_secret.as_ref().map_or(false, |t| !t.is_empty()) {
                            found = Some(it);
                            break;
                        }
                    }
                }
                found
            }
            Err(_) => None,
        }
    } else {
        None
    };

    let item = match target_item {
        Some(it) => it,
        None => {
            // 没找到：返回 available=false（不是错误）
            let mut out = OutgoingMessage::ok(&msg.msg_id);
            out.data = Some(serde_json::to_value(TotpResponse { available: false, code: None, remaining_seconds: None, period: None, digits: None, item_id: None, issuer: None, account: None }).unwrap());
            return out;
        }
    };

    let totp_secret = match item.totp_secret.as_ref().filter(|s| !s.is_empty()) {
        Some(s) => s.clone(),
        None => {
            let mut out = OutgoingMessage::ok(&msg.msg_id);
            out.data = Some(serde_json::to_value(TotpResponse { available: false, code: None, remaining_seconds: None, period: None, digits: None, item_id: None, issuer: None, account: None }).unwrap());
            return out;
        }
    };

    // 默认参数：SHA1 / 6 位 / 30 秒（兼容 Google Authenticator 标准）
    let config = TotpConfig {
        issuer: item.title.clone(),
        account: item.username.clone().unwrap_or_default(),
        secret: totp_secret,
        algorithm: Default::default(),
        digits: 6,
        period: 30,
    };

    match totp_crypto::generate_totp(&config, 0) {
        Ok(code) => {
            let resp = TotpResponse {
                available: true,
                code: Some(code.code),
                remaining_seconds: Some(code.remaining_seconds),
                period: Some(30),
                digits: Some(6),
                item_id: Some(item.id),
                issuer: Some(item.title),
                account: item.username,
            };
            let mut out = OutgoingMessage::ok(&msg.msg_id);
            out.data = Some(serde_json::to_value(resp).unwrap());
            out
        }
        Err(e) => OutgoingMessage::err(&msg.msg_id, &format!("totp generate failed: {}", e)),
    }
}

#[derive(Debug, Deserialize)]
pub struct HasMfaData {
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct HasMfaResponse {
    /// 当前 URL 是否有需要 MFA 的条目
    pub has_mfa: bool,
    /// 关联条目数量
    pub count: usize,
    /// 关联条目 ID 列表（用于扩展 UI 展示哪些条目启用了 MFA）
    pub items: Vec<MfaItemInfo>,
}

#[derive(Debug, Serialize)]
pub struct MfaItemInfo {
    pub id: String,
    pub title: String,
    pub username: Option<String>,
    /// 是否已配置 TOTP（有 totp_secret 字段）
    pub totp_enabled: bool,
}

/// 处理 has_mfa 请求：查询当前 URL 关联的条目中是否有 MFA 配置
/// 用于浏览器扩展在登录页显示 MFA 提示徽章
fn handle_has_mfa(msg: &IncomingMessage, state: &NmState) -> OutgoingMessage {
    let data: HasMfaData = match serde_json::from_value(msg.data.clone()) {
        Ok(d) => d,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("invalid data: {}", e)),
    };
    let guard = state.vault.lock().unwrap();
    let vault = match guard.as_ref() {
        Some(v) => v,
        None => return OutgoingMessage::err(&msg.msg_id, "vault is locked"),
    };

    let summaries = match vault.search_by_url(&data.url) {
        Ok(s) => s,
        Err(e) => return OutgoingMessage::err(&msg.msg_id, &format!("search failed: {}", e)),
    };

    let mut items: Vec<MfaItemInfo> = Vec::new();
    for s in summaries {
        let totp_enabled = if let Ok(Some(it)) = vault.get_item(&s.id) {
            it.totp_secret.as_ref().map_or(false, |t| !t.is_empty())
        } else {
            false
        };
        items.push(MfaItemInfo {
            id: s.id,
            title: s.title,
            username: s.username,
            totp_enabled,
        });
    }

    let has_mfa = items.iter().any(|i| i.totp_enabled);
    let count = items.iter().filter(|i| i.totp_enabled).count();
    let resp = HasMfaResponse { has_mfa, count, items };
    let mut out = OutgoingMessage::ok(&msg.msg_id);
    out.data = Some(serde_json::to_value(resp).unwrap());
    out
}

// ===== stdio 读写 =====

fn read_message<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > 10 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid message length: {}", len),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

fn write_message<W: Write>(writer: &mut W, msg: &OutgoingMessage) -> io::Result<()> {
    let json = serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let len = (json.len() as u32).to_le_bytes();
    writer.write_all(&len)?;
    writer.write_all(&json)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault;
    use tempfile::NamedTempFile;

    #[test]
    fn test_session_issue_and_validate() {
        let sm = SessionManager::new();
        let token = sm.issue();
        assert!(sm.validate(&token));
        sm.revoke(&token);
        assert!(!sm.validate(&token));
    }

    #[test]
    fn test_password_generation_defaults() {
        let pwd = generate_password_local(20, true, true, true, true);
        assert_eq!(pwd.len(), 20);
    }

    #[test]
    fn test_password_generation_no_pool_falls_back() {
        let pwd = generate_password_local(10, false, false, false, false);
        assert_eq!(pwd.len(), 10);
    }

    #[test]
    fn test_full_native_messaging_flow() {
        let tmp = NamedTempFile::new().unwrap();
        let created = vault::create_vault(tmp.path(), "test-password").unwrap();
        drop(created);

        let state = Arc::new(NmState::new(tmp.path().to_path_buf()));

        // handshake (未解锁)
        let handshake = IncomingMessage {
            action: "handshake".into(),
            msg_id: "1".into(),
            session_token: None,
            data: serde_json::json!({}),
        };
        let resp = handle_message(&handshake, &state);
        assert_eq!(resp.status, "ok");

        // unlock
        let unlock = IncomingMessage {
            action: "unlock".into(),
            msg_id: "2".into(),
            session_token: None,
            data: serde_json::json!({ "password": "test-password" }),
        };
        let resp = handle_message(&unlock, &state);
        assert_eq!(resp.status, "ok");
        let token = resp.session_token.clone().unwrap();

        // save_password
        let save = IncomingMessage {
            action: "save_password".into(),
            msg_id: "3".into(),
            session_token: Some(token.clone()),
            data: serde_json::json!({
                "title": "GitHub",
                "url": "https://github.com/login",
                "username": "user@example.com",
                "password": "gh-secret"
            }),
        };
        let resp = handle_message(&save, &state);
        assert_eq!(resp.status, "ok");

        // get_password
        let get = IncomingMessage {
            action: "get_password".into(),
            msg_id: "4".into(),
            session_token: Some(token.clone()),
            data: serde_json::json!({ "url": "https://github.com/login" }),
        };
        let resp = handle_message(&get, &state);
        assert_eq!(resp.status, "ok");
        let data = resp.data.unwrap();
        let matches = data.get("matches").unwrap().as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["username"], "user@example.com");
        assert_eq!(matches[0]["password"], "gh-secret");

        // generate_password
        let gen = IncomingMessage {
            action: "generate_password".into(),
            msg_id: "5".into(),
            session_token: Some(token.clone()),
            data: serde_json::json!({ "length": 16 }),
        };
        let resp = handle_message(&gen, &state);
        assert_eq!(resp.status, "ok");
        let binding = resp.data.unwrap();
        let pwd = binding.get("password").unwrap().as_str().unwrap();
        assert_eq!(pwd.len(), 16);

        // lock
        let lock_msg = IncomingMessage {
            action: "lock".into(),
            msg_id: "6".into(),
            session_token: Some(token),
            data: serde_json::json!({}),
        };
        let resp = handle_message(&lock_msg, &state);
        assert_eq!(resp.status, "ok");
        assert!(!state.is_unlocked());
    }

    #[test]
    fn test_require_session_rejects_without_token() {
        let state = NmState::new(PathBuf::from("/nonexistent"));
        let msg = IncomingMessage {
            action: "get_password".into(),
            msg_id: "1".into(),
            session_token: None,
            data: serde_json::json!({ "url": "https://example.com" }),
        };
        let resp = handle_message(&msg, &state);
        assert_eq!(resp.status, "error");
        assert_eq!(resp.error.unwrap(), "missing session_token");
    }
}
