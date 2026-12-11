// 云端存储抽象层
//
// 设计：
// - 定义统一的 CloudStorage trait，对接不同云存储服务（坚果云 WebDAV、Gitee Git）
// - 同步引擎只依赖 trait，与具体云存储解耦
// - 文件路径约定：
//   - op_log.json：加密的操作日志（ChaCha20-Poly1305 + master_key）
//   - device_meta.json：设备元信息（可选，用于多设备发现）
//
// 错误处理：
// - NotFound 错误用于表示云端文件不存在（首次同步时常见）
// - 其他错误统一为 CloudError::Network / CloudError::Auth 等

use std::sync::Arc;

pub mod gitee;
pub mod webdav;

/// 云端文件元信息（用于 Gitee 等需要 SHA 的服务）
#[derive(Debug, Clone, Default)]
pub struct CloudFileMeta {
    /// 文件 SHA（Gitee Contents API 更新时需要）
    pub sha: Option<String>,
    /// 文件大小（字节）
    pub size: Option<u64>,
    /// 最后修改时间（epoch ms）
    pub modified_at: Option<i64>,
}

/// 云端存储抽象
pub trait CloudStorage: Send + Sync {
    /// 提供商标识（"jianguo" / "gitee"）
    fn provider(&self) -> &str;

    /// 下载文件
    ///
    /// 返回 (文件内容, 元信息)
    /// 若文件不存在，返回 Err(CloudError::NotFound)
    fn download(&self, path: &str) -> Result<(Vec<u8>, CloudFileMeta), CloudError>;

    /// 上传文件
    ///
    /// - 若文件已存在，meta.sha 必须提供（Gitee 要求）
    /// - 若文件不存在，meta 应为默认值
    fn upload(
        &self,
        path: &str,
        data: &[u8],
        meta: Option<&CloudFileMeta>,
    ) -> Result<CloudFileMeta, CloudError>;

    /// 删除文件
    fn delete(&self, path: &str, meta: Option<&CloudFileMeta>) -> Result<(), CloudError>;

    /// 测试连接是否可用（用于 Settings 页验证配置）
    fn test_connection(&self) -> Result<(), CloudError>;
}

/// 同步使用的云端文件路径常量（相对路径，不含 base_dir/sub_dir 前缀）
///
/// 注意：WebDAV 客户端会将此路径拼接到 base_url（已含 base_dir）之后；
/// Gitee 客户端会在 repo_path() 中自动拼接 sub_dir 前缀。
/// 因此这里的路径不应包含 "passwd-sync/" 前缀，否则会导致路径重复。
pub const OP_LOG_PATH: &str = "op_log.json";
pub const DEVICE_META_PATH: &str = "device_meta.json";
/// 密钥槽云端文件（含 encrypted_master_key，本身已被主密码派生的 KEK 加密）
/// 用于新设备恢复：下载后写入本地 key_slots 表，用主密码即可解锁
pub const KEY_SLOTS_PATH: &str = "key_slots.json";

#[derive(Debug, thiserror::Error)]
pub enum CloudError {
    #[error("cloud file not found: {0}")]
    NotFound(String),

    #[error("authentication failed (check username/password/token)")]
    Auth,

    #[error("network error: {0}")]
    Network(String),

    #[error("invalid response: {0}")]
    InvalidResponse(String),

    #[error("server error ({0}): {1}")]
    Server(u16, String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("config error: {0}")]
    Config(String),
}

impl From<reqwest::Error> for CloudError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            CloudError::Network(format!("timeout: {}", e))
        } else if e.is_connect() {
            CloudError::Network(format!("connect: {}", e))
        } else if e.is_decode() {
            CloudError::InvalidResponse(e.to_string())
        } else {
            CloudError::Network(e.to_string())
        }
    }
}

/// 工厂函数：从配置创建云端存储实例
pub fn create_storage(config: &SyncProviderConfig) -> Result<Arc<dyn CloudStorage>, CloudError> {
    match config {
        SyncProviderConfig::Jianguo(c) => Ok(Arc::new(webdav::JianguoClient::new(c.clone()))),
        SyncProviderConfig::Gitee(c) => Ok(Arc::new(gitee::GiteeClient::new(c.clone()))),
    }
}

/// 同步提供商配置（用于序列化存储到 sync_state.config）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SyncProviderConfig {
    Jianguo(webdav::JianguoConfig),
    Gitee(gitee::GiteeConfig),
}

impl SyncProviderConfig {
    pub fn provider_name(&self) -> &str {
        match self {
            SyncProviderConfig::Jianguo(_) => "jianguo",
            SyncProviderConfig::Gitee(_) => "gitee",
        }
    }
}
