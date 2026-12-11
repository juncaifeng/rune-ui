//! Native Messaging host 注册：浏览器扩展（apps/extension）靠它连桌面端。
//!
//! 与现有 Tauri 版 apps/desktop/src-tauri/src/commands.rs 的逻辑保持一致：
//! - 在 vault.db 同目录写 native_messaging_host.json
//! - 生成 passwd-nm-host.bat 包装器：先设 PASSWD_DATA_DIR，再调 exe --native-messaging
//!   （Chrome 的 path 字段不能带命令行参数；bat 也保证 NM host 与窗口模式用同一个 vault.db）
//! - 写 HKCU\Software\{Google\Chrome,Microsoft\Edge}\NativeMessagingHosts\com.passwd.app
//!
//! JSON 手写序列化，不引入 serde/serde_json（少一个依赖）。

use std::path::{Path, PathBuf};

/// 桌面端 Native Messaging Host 名称（与 Tauri 版、扩展侧一致）。
pub const NM_HOST_NAME: &str = "com.passwd.app";

const HOST_DESCRIPTION: &str = "Passwd Desktop Native Messaging Host";
const JSON_FILE: &str = "native_messaging_host.json";
const BAT_FILE: &str = "passwd-nm-host.bat";

/// 清理扩展 ID：去首尾空白、去 chrome-extension:// 前缀、去尾随斜杠、丢弃空串。
pub fn clean_extension_ids(raw: &[String]) -> Vec<String> {
    raw.iter()
        .filter_map(|id| {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return None;
            }
            let id = trimmed
                .strip_prefix("chrome-extension://")
                .unwrap_or(trimmed)
                .trim_end_matches('/');
            if id.is_empty() {
                None
            } else {
                Some(id.to_string())
            }
        })
        .collect()
}

/// JSON 字符串转义（路径里常见反斜杠和引号）。
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn host_json(bat_path: &Path, origins: &[String]) -> String {
    let origins_json: Vec<String> = origins
        .iter()
        .map(|o| format!("\"{}\"", json_escape(o)))
        .collect();
    format!(
        "{{\n  \"name\": \"{name}\",\n  \"description\": \"{desc}\",\n  \"path\": \"{path}\",\n  \"type\": \"stdio\",\n  \"allowed_origins\": [{origins}]\n}}\n",
        name = json_escape(NM_HOST_NAME),
        desc = json_escape(HOST_DESCRIPTION),
        path = json_escape(&bat_path.to_string_lossy()),
        origins = origins_json.join(", "),
    )
}

/// 写 .bat 包装器与 JSON 配置，返回 JSON 路径。
pub fn write_host_files(data_dir: &Path, exe: &Path, extension_ids: &[String]) -> Result<PathBuf, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建数据目录失败: {e}"))?;

    // 路径用绝对路径，避免依赖工作目录；bat 里含空格要加引号，且不能输出额外内容污染 stdio。
    let bat_path = data_dir.join(BAT_FILE);
    let bat = format!(
        "@echo off\r\nset \"PASSWD_DATA_DIR={data_dir}\"\r\n\"{exe}\" --native-messaging\r\n",
        data_dir = data_dir.to_string_lossy().replace('"', ""),
        exe = exe.to_string_lossy(),
    );
    std::fs::write(&bat_path, bat.as_bytes()).map_err(|e| format!("写入 .bat 包装器失败: {e}"))?;

    let origins: Vec<String> = extension_ids
        .iter()
        .map(|id| format!("chrome-extension://{id}/"))
        .collect();
    let json_path = data_dir.join(JSON_FILE);
    std::fs::write(&json_path, host_json(&bat_path, &origins).as_bytes())
        .map_err(|e| format!("写入 JSON 配置失败: {e}"))?;

    Ok(json_path)
}

#[cfg(windows)]
fn reg_path(browser: &str) -> String {
    format!(r"Software\{browser}\NativeMessagingHosts\{NM_HOST_NAME}")
}

#[cfg(windows)]
pub fn write_registry(json_path: &Path, chrome: bool, edge: bool) -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let value = json_path.to_string_lossy().to_string();

    for (enabled, browser) in [(chrome, "Google\\Chrome"), (edge, "Microsoft\\Edge")] {
        let path = reg_path(browser);
        if enabled {
            let (key, _) = hkcu
                .create_subkey(&path)
                .map_err(|e| format!("写入 {browser} 注册表失败: {e}"))?;
            key.set_value("", &value)
                .map_err(|e| format!("写入 {browser} 注册表失败: {e}"))?;
        } else {
            // 之前注册过但现在不需要：清掉
            let _ = hkcu.delete_subkey_all(&path);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn write_registry(_json_path: &Path, _chrome: bool, _edge: bool) -> Result<(), String> {
    Err("非 Windows 平台暂不支持自动注册".to_string())
}

/// 完整注册：写文件 + 写注册表。返回 JSON 配置路径。
pub fn register(
    data_dir: &Path,
    exe: &Path,
    extension_ids: &[String],
    chrome: bool,
    edge: bool,
) -> Result<PathBuf, String> {
    let ids = clean_extension_ids(extension_ids);
    if ids.is_empty() {
        return Err("请至少填写一个扩展 ID".to_string());
    }
    let json_path = write_host_files(data_dir, exe, &ids)?;
    write_registry(&json_path, chrome, edge)?;
    Ok(json_path)
}

/// 注销：删注册表项与 JSON（.bat 保留，便于排查）。
pub fn unregister(data_dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for browser in ["Google\\Chrome", "Microsoft\\Edge"] {
            let _ = hkcu.delete_subkey_all(reg_path(browser));
        }
    }
    let json_path = data_dir.join(JSON_FILE);
    if json_path.exists() {
        std::fs::remove_file(&json_path).map_err(|e| format!("删除 JSON 失败: {e}"))?;
    }
    Ok(())
}
