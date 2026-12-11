// Gitee Contents API 客户端
//
// Gitee API v5：https://gitee.com/api/v5/swagger
// 通过 Contents API 在私有仓库中维护同步文件，类似于一个简易"对象存储"。
//
// 主要接口：
// - GET    /repos/{owner}/{repo}/contents/{path}        获取文件（返回 base64 + sha）
// - POST   /repos/{owner}/{repo}/contents/{path}        创建文件（需要 commit message）
// - PUT    /repos/{owner}/{repo}/contents/{path}        更新文件（必须提供 sha）
// - DELETE /repos/{owner}/{repo}/contents/{path}        删除文件（必须提供 sha）
//
// 认证：URL 查询参数 access_token={token} 或 HTTP Header Authorization: token {token}
//
// 注意事项：
// - Gitee Contents API 单文件 ≤ 1MB（推荐），超过可能被拒绝
// - 同步文件路径在仓库中以 passwd-sync/ 前缀存储
// - 必须使用私有仓库，避免敏感数据公开

use base64::Engine;
use serde::{Deserialize, Serialize};

use super::{CloudError, CloudFileMeta, CloudStorage};

const GITEE_API_BASE: &str = "https://gitee.com/api/v5";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GiteeConfig {
    /// Gitee 个人访问令牌（personal access token）
    pub access_token: String,
    /// 仓库所有者（用户名或组织名）
    pub owner: String,
    /// 仓库名称（须为私有仓库）
    pub repo: String,
    /// 目标分支（默认 main）
    #[serde(default = "default_branch")]
    pub branch: String,
    /// 仓库内子目录前缀（默认 passwd-sync）
    #[serde(default = "default_sub_dir")]
    pub sub_dir: String,
}

fn default_branch() -> String {
    "main".to_string()
}

fn default_sub_dir() -> String {
    "passwd-sync".to_string()
}

pub struct GiteeClient {
    config: GiteeConfig,
    client: reqwest::blocking::Client,
}

#[derive(Debug, Deserialize)]
struct ContentsResponse {
    sha: Option<String>,
    content: Option<String>,
    size: Option<i64>,
    #[serde(rename = "type")]
    item_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CommitResponse {
    content: Option<ContentsResponse>,
}

impl GiteeClient {
    pub fn new(config: GiteeConfig) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client");
        Self { config, client }
    }

    fn contents_url(&self, path: &str) -> String {
        let p = path.trim_start_matches('/');
        format!(
            "{}/repos/{}/{}/contents/{}",
            GITEE_API_BASE, self.config.owner, self.config.repo, p
        )
    }

    /// 将用户传入的相对路径（如 passwd-sync/op_log.json）转换为仓库内完整路径
    /// 这里 CloudStorage::download/upload 接收的 path 是相对路径，
    /// 我们将其拼接到 sub_dir 之下；如果 path 已以 sub_dir 开头则不重复拼接
    fn repo_path(&self, path: &str) -> String {
        let p = path.trim_start_matches('/');
        let prefix = self.config.sub_dir.trim_start_matches('/').trim_end_matches('/');
        if p.starts_with(prefix) {
            p.to_string()
        } else if prefix.is_empty() {
            p.to_string()
        } else {
            format!("{}/{}", prefix, p)
        }
    }

    fn auth_query(&self) -> String {
        format!("access_token={}", url_encode(&self.config.access_token))
    }

    /// 内部：GET 文件
    fn get_contents(&self, path: &str) -> Result<ContentsResponse, CloudError> {
        let repo_path = self.repo_path(path);
        let url = format!(
            "{}?{}&ref={}",
            self.contents_url(&repo_path),
            self.auth_query(),
            url_encode(&self.config.branch)
        );
        let resp = self.client.get(&url).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 => {
                let body: ContentsResponse = resp.json()?;
                Ok(body)
            }
            404 => Err(CloudError::NotFound(path.to_string())),
            401 | 403 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, path)),
        }
    }

    /// 内部：创建文件（POST）
    fn create_file(
        &self,
        path: &str,
        content_b64: &str,
        message: &str,
    ) -> Result<CloudFileMeta, CloudError> {
        let repo_path = self.repo_path(path);
        let url = format!("{}?{}", self.contents_url(&repo_path), self.auth_query());
        let body = serde_json::json!({
            "content": content_b64,
            "message": message,
            "branch": self.config.branch,
        });
        let resp = self.client.post(&url).json(&body).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 | 201 => {
                let cr: CommitResponse = resp.json()?;
                let c = cr.content.unwrap_or(ContentsResponse {
                    sha: None,
                    content: None,
                    size: None,
                    item_type: None,
                });
                Ok(CloudFileMeta {
                    sha: c.sha,
                    size: c.size.map(|s| s as u64),
                    modified_at: Some(now_ms()),
                })
            }
            401 | 403 => Err(CloudError::Auth),
            422 => {
                // 422 通常是文件已存在（"already exists"）
                Err(CloudError::InvalidResponse(format!(
                    "file already exists (use PUT to update): {}",
                    path
                )))
            }
            _ => Err(map_server_error(status, path)),
        }
    }

    /// 内部：更新文件（PUT）
    fn update_file(
        &self,
        path: &str,
        content_b64: &str,
        message: &str,
        sha: &str,
    ) -> Result<CloudFileMeta, CloudError> {
        let repo_path = self.repo_path(path);
        let url = format!("{}?{}", self.contents_url(&repo_path), self.auth_query());
        let body = serde_json::json!({
            "content": content_b64,
            "message": message,
            "branch": self.config.branch,
            "sha": sha,
        });
        let resp = self.client.put(&url).json(&body).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 | 201 => {
                let cr: CommitResponse = resp.json()?;
                let c = cr.content.unwrap_or(ContentsResponse {
                    sha: None,
                    content: None,
                    size: None,
                    item_type: None,
                });
                Ok(CloudFileMeta {
                    sha: c.sha,
                    size: c.size.map(|s| s as u64),
                    modified_at: Some(now_ms()),
                })
            }
            401 | 403 => Err(CloudError::Auth),
            404 => Err(CloudError::NotFound(format!(
                "update failed (file missing on remote): {}",
                path
            ))),
            409 => Err(CloudError::InvalidResponse(format!(
                "conflict (sha mismatch, refetch and retry): {}",
                path
            ))),
            _ => Err(map_server_error(status, path)),
        }
    }
}

impl CloudStorage for GiteeClient {
    fn provider(&self) -> &str {
        "gitee"
    }

    fn download(&self, path: &str) -> Result<(Vec<u8>, CloudFileMeta), CloudError> {
        let cr = self.get_contents(path)?;
        if cr.item_type.as_deref() == Some("dir") {
            return Err(CloudError::InvalidResponse(format!(
                "path is a directory, not a file: {}",
                path
            )));
        }
        let content_b64 = cr.content.ok_or_else(|| {
            CloudError::InvalidResponse(format!("missing content field for: {}", path))
        })?;
        // Gitee 返回的 content 字段可能包含换行符，需移除后再解码
        let cleaned: String = content_b64.chars().filter(|c| !c.is_whitespace()).collect();
        let data = base64::engine::general_purpose::STANDARD
            .decode(&cleaned)
            .map_err(|e| CloudError::InvalidResponse(format!("base64 decode failed: {}", e)))?;

        let meta = CloudFileMeta {
            sha: cr.sha,
            size: cr.size.map(|s| s as u64),
            modified_at: Some(now_ms()),
        };
        Ok((data, meta))
    }

    fn upload(
        &self,
        path: &str,
        data: &[u8],
        meta: Option<&CloudFileMeta>,
    ) -> Result<CloudFileMeta, CloudError> {
        let content_b64 = base64::engine::general_purpose::STANDARD.encode(data);
        let message = format!("passwd-sync: update {}", path);

        match meta.and_then(|m| m.sha.as_deref()) {
            Some(sha) => self.update_file(path, &content_b64, &message, sha),
            None => {
                // 尝试 POST 创建；若已存在（422），降级为先 GET 拿 sha 再 PUT
                match self.create_file(path, &content_b64, &message) {
                    Ok(m) => Ok(m),
                    Err(CloudError::InvalidResponse(_)) => {
                        let existing = self.get_contents(path)?;
                        let sha = existing.sha.ok_or_else(|| {
                            CloudError::InvalidResponse(
                                "existing file missing sha".to_string(),
                            )
                        })?;
                        self.update_file(path, &content_b64, &message, &sha)
                    }
                    Err(e) => Err(e),
                }
            }
        }
    }

    fn delete(&self, path: &str, meta: Option<&CloudFileMeta>) -> Result<(), CloudError> {
        let sha = match meta.and_then(|m| m.sha.as_deref()) {
            Some(s) => s.to_string(),
            None => {
                // 未提供 sha，尝试 GET 拿到
                match self.get_contents(path)? {
                    ContentsResponse { sha: Some(s), .. } => s,
                    _ => {
                        return Err(CloudError::InvalidResponse(format!(
                            "cannot delete without sha: {}",
                            path
                        )))
                    }
                }
            }
        };
        let repo_path = self.repo_path(path);
        let url = format!("{}?{}", self.contents_url(&repo_path), self.auth_query());
        let body = serde_json::json!({
            "message": format!("passwd-sync: delete {}", path),
            "branch": self.config.branch,
            "sha": sha,
        });
        let resp = self.client.delete(&url).json(&body).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 | 204 => Ok(()),
            404 => Ok(()), // 已删除视为成功
            401 | 403 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, path)),
        }
    }

    fn test_connection(&self) -> Result<(), CloudError> {
        // 1. 验证 token：GET /user
        let url = format!("{}/user?{}", GITEE_API_BASE, self.auth_query());
        let resp = self.client.get(&url).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 => {}
            401 | 403 => return Err(CloudError::Auth),
            _ => return Err(map_server_error(status, "/user")),
        }

        // 2. 验证仓库存在且可访问：GET /repos/{owner}/{repo}
        let url = format!(
            "{}/repos/{}/{}?{}",
            GITEE_API_BASE, self.config.owner, self.config.repo, self.auth_query()
        );
        let resp = self.client.get(&url).send()?;
        let status = resp.status();
        match status.as_u16() {
            200 => Ok(()),
            404 => Err(CloudError::Config(format!(
                "repo not found: {}/{}",
                self.config.owner, self.config.repo
            ))),
            401 | 403 => Err(CloudError::Auth),
            _ => Err(map_server_error(status, &self.config.repo)),
        }
    }
}

fn map_server_error(status: reqwest::StatusCode, ctx: &str) -> CloudError {
    let code = status.as_u16();
    let msg = format!("{} ({})", status.canonical_reason().unwrap_or(""), ctx);
    CloudError::Server(code, msg)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// 简化的 URL 编码（仅编码常见特殊字符）
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_encode() {
        assert_eq!(url_encode("abc123"), "abc123");
        assert_eq!(url_encode("a b"), "a%20b");
        assert_eq!(url_encode("a/b@c"), "a%2Fb%40c");
    }

    #[test]
    fn test_repo_path_with_subdir() {
        let cfg = GiteeConfig {
            access_token: "tok".into(),
            owner: "owner".into(),
            repo: "repo".into(),
            branch: default_branch(),
            sub_dir: "passwd-sync".into(),
        };
        let client = GiteeClient::new(cfg);
        assert_eq!(client.repo_path("op_log.json"), "passwd-sync/op_log.json");
        // path 已包含 sub_dir 前缀，不重复拼接
        assert_eq!(
            client.repo_path("passwd-sync/op_log.json"),
            "passwd-sync/op_log.json"
        );
    }

    #[test]
    fn test_repo_path_empty_subdir() {
        let cfg = GiteeConfig {
            access_token: "tok".into(),
            owner: "owner".into(),
            repo: "repo".into(),
            branch: default_branch(),
            sub_dir: "".into(),
        };
        let client = GiteeClient::new(cfg);
        assert_eq!(client.repo_path("op_log.json"), "op_log.json");
    }

    #[test]
    fn test_contents_url() {
        let cfg = GiteeConfig {
            access_token: "tok".into(),
            owner: "myowner".into(),
            repo: "myrepo".into(),
            branch: default_branch(),
            sub_dir: "passwd-sync".into(),
        };
        let client = GiteeClient::new(cfg);
        let url = client.contents_url("passwd-sync/op_log.json");
        assert_eq!(
            url,
            "https://gitee.com/api/v5/repos/myowner/myrepo/contents/passwd-sync/op_log.json"
        );
    }

    #[test]
    fn test_default_branch_and_subdir() {
        let cfg = GiteeConfig {
            access_token: "tok".into(),
            owner: "owner".into(),
            repo: "repo".into(),
            branch: default_branch(),
            sub_dir: default_sub_dir(),
        };
        assert_eq!(cfg.branch, "main");
        assert_eq!(cfg.sub_dir, "passwd-sync");
    }
}
