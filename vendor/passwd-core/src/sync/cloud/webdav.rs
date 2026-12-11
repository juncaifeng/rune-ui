// 坚果云 WebDAV 客户端
//
// 坚果云 WebDAV 接口：
// - 端点：https://dav.jianguoyun.com/dav/
// - 认证：HTTP Basic Auth（账号邮箱 + 应用密码，非账号密码）
// - 支持 GET / PUT / DELETE / MKCOL / PROPFIND
// - 频率限制：约 1 req/s（实现未做限流，由调用方控制）
// - 文件大小限制：免费版 100MB / 付费版 1GB
//
// 应用密码获取：坚果云 → 安全选项 → 添加应用 → 选择"自定义应用" → 生成应用密码
// 详见 https://help.jianguoyun.com/?p=2064

use base64::Engine;
use serde::{Deserialize, Serialize};

use super::{CloudError, CloudFileMeta, CloudStorage};

const JIANGUO_DAV_BASE: &str = "https://dav.jianguoyun.com/dav";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JianguoConfig {
    /// 坚果云账号邮箱
    pub username: String,
    /// 应用密码（非账号密码）
    pub password: String,
    /// 云端子目录（默认 passwd-sync）
    /// 完整路径为 /dav/{base_dir}/...
    #[serde(default = "default_base_dir")]
    pub base_dir: String,
}

fn default_base_dir() -> String {
    "passwd-sync".to_string()
}

pub struct JianguoClient {
    config: JianguoConfig,
    client: reqwest::blocking::Client,
    auth_header: String,
    base_url: String,
}

impl JianguoClient {
    pub fn new(config: JianguoConfig) -> Self {
        let auth_header = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD
                .encode(format!("{}:{}", config.username, config.password))
        );
        let base_dir = config.base_dir.trim_start_matches('/').trim_end_matches('/');
        let base_url = format!("{}/{}", JIANGUO_DAV_BASE, base_dir);
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client");
        Self {
            config,
            client,
            auth_header,
            base_url,
        }
    }

    fn file_url(&self, path: &str) -> String {
        let p = path.trim_start_matches('/');
        format!("{}/{}", self.base_url, p)
    }

    fn dir_url(&self, dir: &str) -> String {
        let p = dir.trim_start_matches('/').trim_end_matches('/');
        format!("{}/{}", JIANGUO_DAV_BASE, p)
    }

    /// 确保父目录存在（递归 MKCOL，已存在则忽略 405）
    fn ensure_parent_dirs(&self, path: &str) -> Result<(), CloudError> {
        // 总是先确保 base_dir 存在（即使 path 只是一个文件名）
        let base = self.config.base_dir.trim_start_matches('/');
        self.mkcol_if_not_exists(base)?;

        // 然后确保 path 中的子目录存在
        let p = path.trim_start_matches('/');
        let parts: Vec<&str> = p.split('/').collect();
        if parts.len() < 2 {
            return Ok(()); // path 只是文件名，base_dir 已确保存在
        }
        // 累积创建每一级目录（最后一段是文件名，跳过）
        let mut current = base.to_string();
        for seg in &parts[..parts.len() - 1] {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(seg);
            self.mkcol_if_not_exists(&current)?;
        }
        Ok(())
    }

    fn mkcol_if_not_exists(&self, dir: &str) -> Result<(), CloudError> {
        let url = self.dir_url(dir);
        let resp = self
            .client
            .request(reqwest::Method::from_bytes(b"MKCOL").unwrap(), &url)
            .header("Authorization", &self.auth_header)
            .send()?;
        let status = resp.status();
        match status.as_u16() {
            201 => Ok(()),                          // Created
            405 => Ok(()),                          // Method Not Allowed（已存在）
            401 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, dir)),
        }
    }
}

impl CloudStorage for JianguoClient {
    fn provider(&self) -> &str {
        "jianguo"
    }

    fn download(&self, path: &str) -> Result<(Vec<u8>, CloudFileMeta), CloudError> {
        let url = self.file_url(path);
        let resp = self
            .client
            .get(&url)
            .header("Authorization", &self.auth_header)
            .send()?;
        let status = resp.status();
        match status.as_u16() {
            200 => {
                let size = resp.content_length();
                let modified = resp
                    .headers()
                    .get(reqwest::header::LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_http_date);
                let body = resp.bytes()?.to_vec();
                let meta = CloudFileMeta {
                    sha: None,
                    size,
                    modified_at: modified,
                };
                Ok((body, meta))
            }
            404 => Err(CloudError::NotFound(path.to_string())),
            401 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, path)),
        }
    }

    fn upload(
        &self,
        path: &str,
        data: &[u8],
        _meta: Option<&CloudFileMeta>,
    ) -> Result<CloudFileMeta, CloudError> {
        // 确保父目录存在
        self.ensure_parent_dirs(path)?;

        let url = self.file_url(path);

        // 坚果云 WebDAV PUT 覆盖已存在文件时可能返回 409 Conflict
        // 处理策略：先尝试 PUT，409 时先 DELETE 再 PUT 重试
        let resp = self
            .client
            .put(&url)
            .header("Authorization", &self.auth_header)
            .header("Content-Type", "application/octet-stream")
            .body(data.to_vec())
            .send()?;

        let resp = match resp.status().as_u16() {
            409 => {
                // Conflict: 文件已存在且不允许直接覆盖，先 DELETE 再 PUT
                let _ = self
                    .client
                    .delete(&url)
                    .header("Authorization", &self.auth_header)
                    .send();
                // 重试 PUT
                self.client
                    .put(&url)
                    .header("Authorization", &self.auth_header)
                    .header("Content-Type", "application/octet-stream")
                    .body(data.to_vec())
                    .send()?
            }
            _ => resp,
        };

        let status = resp.status();
        match status.as_u16() {
            200 | 201 | 204 => {
                let modified = resp
                    .headers()
                    .get(reqwest::header::LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_http_date);
                Ok(CloudFileMeta {
                    sha: None,
                    size: Some(data.len() as u64),
                    modified_at: modified,
                })
            }
            401 => Err(CloudError::Auth),
            507 => Err(CloudError::Server(
                507,
                "Insufficient Storage (坚果云空间不足或文件超出限制)".to_string(),
            )),
            _ => Err(map_server_error(status, path)),
        }
    }

    fn delete(&self, path: &str, _meta: Option<&CloudFileMeta>) -> Result<(), CloudError> {
        let url = self.file_url(path);
        let resp = self
            .client
            .delete(&url)
            .header("Authorization", &self.auth_header)
            .send()?;
        let status = resp.status();
        match status.as_u16() {
            200 | 204 => Ok(()),
            404 => Ok(()), // 已删除视为成功
            401 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, path)),
        }
    }

    fn test_connection(&self) -> Result<(), CloudError> {
        // PROPFIND base_dir，验证认证 + 目录可访问
        let url = self.dir_url(&self.config.base_dir);
        let resp = self
            .client
            .request(reqwest::Method::from_bytes(b"PROPFIND").unwrap(), &url)
            .header("Authorization", &self.auth_header)
            .header("Depth", "0")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(r#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><getlastmodified/></prop></propfind>"#)
            .send()?;
        let status = resp.status();
        match status.as_u16() {
            207 => Ok(()), // Multi-Status
            404 => {
                // base_dir 不存在，尝试创建
                self.mkcol_if_not_exists(&self.config.base_dir)?;
                Ok(())
            }
            401 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, &self.config.base_dir)),
        }
    }
}

fn map_server_error(status: reqwest::StatusCode, ctx: &str) -> CloudError {
    let code = status.as_u16();
    let msg = format!("{} ({})", status.canonical_reason().unwrap_or(""), ctx);
    CloudError::Server(code, msg)
}

/// 解析 HTTP-date（RFC 7231），如 "Sun, 06 Nov 1994 08:49:37 GMT"
fn parse_http_date(s: &str) -> Option<i64> {
    // 简化实现：依赖 chrono? 但为避免引入新依赖，使用 std 解析
    // 实际中 LAST_MODIFIED 不影响同步逻辑，解析失败返回 None 即可
    let s = s.trim();
    // 形如 "Sun, 06 Nov 1994 08:49:37 GMT"
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() != 6 {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let time_parts: Vec<&str> = parts[4].split(':').collect();
    if time_parts.len() != 3 {
        return None;
    }
    let hour: i64 = time_parts[0].parse().ok()?;
    let minute: i64 = time_parts[1].parse().ok()?;
    let second: i64 = time_parts[2].parse().ok()?;

    // 转换为 epoch（UTC），不考虑闰秒，简化算法
    Some(days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second)
}

/// 算法：从公历日期到 Unix epoch 天数（Howard Hinnant 算法）
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as i64; // [0, 399]
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_http_date() {
        // RFC 7231 IMF-fixdate
        let ts = parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(ts, Some(0));

        let ts = parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(ts, Some(784111777));
    }

    #[test]
    fn test_config_default_base_dir() {
        let cfg = JianguoConfig {
            username: "test@test.com".into(),
            password: "apppass".into(),
            base_dir: default_base_dir(),
        };
        assert_eq!(cfg.base_dir, "passwd-sync");
    }

    #[test]
    fn test_file_url() {
        let cfg = JianguoConfig {
            username: "test@test.com".into(),
            password: "apppass".into(),
            base_dir: "passwd-sync".into(),
        };
        let client = JianguoClient::new(cfg);
        assert_eq!(
            client.file_url("op_log.json"),
            "https://dav.jianguoyun.com/dav/passwd-sync/op_log.json"
        );
    }

    #[test]
    fn test_ensure_parent_dirs_path_handling() {
        // 仅验证路径拼接逻辑（不实际请求网络）
        let cfg = JianguoConfig {
            username: "test@test.com".into(),
            password: "apppass".into(),
            base_dir: "passwd-sync".into(),
        };
        let client = JianguoClient::new(cfg);
        let url = client.file_url("sub/dir/file.json");
        assert_eq!(
            url,
            "https://dav.jianguoyun.com/dav/passwd-sync/sub/dir/file.json"
        );
    }
}
