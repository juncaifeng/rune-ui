// 同步引擎
//
// 设计：
// - op_log 是 append-only，记录所有 items 变更
// - 同步流程：
//   1. 上传阶段：读取本地未推送的 op（synced=0），上传到云端
//   2. 下载阶段：从云端拉取所有 op（或增量），按 timestamp 顺序 replay
//   3. 标记阶段：本地 op 标记为 synced，记录 last_synced_ts
//
// 冲突解决策略：
// - 以 updated_at 为准，后写入覆盖先写入
// - 同一 target_id 的多个 op 按 timestamp 顺序应用
// - op_id 全局唯一（UUID v7），幂等去重
//
// 云端存储格式：
// 单个 JSON 文件（op_log.json），包含所有 op 数组
// 文件内容为加密后的 JSON（使用 master_key 加密）
// 这样云端只能看到加密数据

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::storage::item_repo;
use crate::storage::category_repo;
use crate::storage::keyslot_repo;
use crate::storage::op_log::{
    self, OpLogEntry, OpType, SyncOp, SyncState, TargetType,
};

pub mod cloud;
pub use cloud::{CloudError, CloudFileMeta, CloudStorage, SyncProviderConfig};

/// 同步结果统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncStats {
    pub uploaded: usize,    // 上传的 op 数
    pub downloaded: usize,  // 下载的 op 数
    pub applied: usize,     // 实际应用到本地的 op 数
    pub skipped: usize,     // 已存在被跳过的 op 数
    pub errors: usize,      // 错误数
    /// 密钥槽是否已同步到云端（用于新设备恢复）
    /// false 表示上传失败，新设备将无法从云端恢复
    pub key_slots_synced: bool,
    /// 密钥槽同步失败原因（key_slots_synced=false 时有值）
    pub key_slots_error: Option<String>,
}

/// 云端 op_log 文件格式
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudOpLog {
    /// 文件版本
    pub version: u32,
    /// 文件最后更新时间（epoch ms）
    pub updated_at: i64,
    /// 最后一个 op 的 timestamp（用于增量同步）
    pub last_op_timestamp: i64,
    /// 所有 op（按 timestamp 升序）
    pub ops: Vec<SyncOp>,
}

impl CloudOpLog {
    pub fn new() -> Self {
        Self {
            version: 1,
            updated_at: 0,
            last_op_timestamp: 0,
            ops: Vec::new(),
        }
    }

    /// 合并新的 op（去重）
    pub fn merge_ops(&mut self, new_ops: Vec<SyncOp>) {
        let existing_ids: std::collections::HashSet<String> =
            self.ops.iter().map(|o| o.op_id.clone()).collect();
        for op in new_ops {
            if !existing_ids.contains(&op.op_id) {
                if op.timestamp > self.last_op_timestamp {
                    self.last_op_timestamp = op.timestamp;
                }
                self.ops.push(op);
            }
        }
        // 按 timestamp 排序
        self.ops.sort_by_key(|o| o.timestamp);
        self.updated_at = now_ms();
    }
}

/// 同步引擎（与具体云存储无关）
pub struct SyncEngine<'a> {
    conn: &'a Connection,
    master_key: &'a [u8; 32],
    device_id: String,
}

impl<'a> SyncEngine<'a> {
    pub fn new(conn: &'a Connection, master_key: &'a [u8; 32]) -> Result<Self, SyncError> {
        let device_id = op_log::get_device_id(conn)?;
        Ok(Self {
            conn,
            master_key,
            device_id,
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// 记录一条 upsert 操作到本地 op_log
    pub fn record_upsert(&self, item: &item_repo::Item) -> Result<OpLogEntry, SyncError> {
        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Upsert,
            target_type: TargetType::Item,
            target_id: item.id.clone(),
            timestamp: item.updated_at,
            device_id: self.device_id.clone(),
            payload: None,
            payload_hash: None,
        };
        Ok(op_log::append_op(self.conn, &op, self.master_key, Some(item))?)
    }

    /// 记录一条 delete 操作到本地 op_log
    pub fn record_delete(&self, item_id: &str, timestamp: i64) -> Result<OpLogEntry, SyncError> {
        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Delete,
            target_type: TargetType::Item,
            target_id: item_id.to_string(),
            timestamp,
            device_id: self.device_id.clone(),
            payload: None,
            payload_hash: None,
        };
        Ok(op_log::append_op(self.conn, &op, self.master_key, None)?)
    }

    /// 记录一条分类 upsert 操作到本地 op_log
    pub fn record_category_upsert(&self, cat: &category_repo::Category) -> Result<OpLogEntry, SyncError> {
        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Upsert,
            target_type: TargetType::Category,
            target_id: cat.id.clone(),
            timestamp: cat.updated_at,
            device_id: self.device_id.clone(),
            payload: None,
            payload_hash: None,
        };
        Ok(op_log::append_category_op(self.conn, &op, self.master_key, Some(cat))?)
    }

    /// 记录一条分类 delete 操作到本地 op_log
    pub fn record_category_delete(&self, cat_id: &str, timestamp: i64) -> Result<OpLogEntry, SyncError> {
        let op = SyncOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            op_type: OpType::Delete,
            target_type: TargetType::Category,
            target_id: cat_id.to_string(),
            timestamp,
            device_id: self.device_id.clone(),
            payload: None,
            payload_hash: None,
        };
        Ok(op_log::append_category_op(self.conn, &op, self.master_key, None)?)
    }

    /// 获取本地未推送的 op（用于上传）
    pub fn get_unsynced_ops(&self) -> Result<Vec<SyncOp>, SyncError> {
        let entries = op_log::list_unsynced_ops(self.conn)?;
        Ok(entries.iter().map(SyncOp::from).collect())
    }

    /// 将远端下载的 op 应用到本地
    /// 返回应用统计
    pub fn apply_remote_ops(&self, remote_ops: Vec<SyncOp>) -> Result<SyncStats, SyncError> {
        let mut stats = SyncStats::default();

        for op in remote_ops {
            // 幂等：如果 op_id 已存在，跳过
            if op_log::get_op_by_op_id(self.conn, &op.op_id)?.is_some() {
                stats.skipped += 1;
                stats.downloaded += 1;
                continue;
            }

            // 写入 op_log（不重新加密 payload，使用远端传来的加密 payload）
            self.insert_remote_op(&op)?;
            let entry = match op_log::get_op_by_op_id(self.conn, &op.op_id)? {
                Some(e) => e,
                None => {
                    stats.errors += 1;
                    continue;
                }
            };

            // 应用到 items 表 / categories 表（按 target_type 分流）
            match op.target_type {
                TargetType::Item => {
                    match op.op_type {
                        OpType::Upsert => {
                            // 使用带 SHA-256 校验的解密；损坏/被篡改的 payload
                            // 计入 errors 并跳过，而不是中断整个同步（DB 错误仍传播）
                            match op_log::decrypt_payload(&entry, self.master_key) {
                                Ok(Some(item)) => {
                                    let result = item_repo::upsert_item(self.conn, &item, self.master_key)?;
                                    match result {
                                        item_repo::UpsertResult::Inserted | item_repo::UpsertResult::Updated => {
                                            stats.applied += 1;
                                        }
                                        item_repo::UpsertResult::Skipped => {
                                            stats.skipped += 1;
                                        }
                                    }
                                }
                                Ok(None) => {
                                    stats.errors += 1;
                                }
                                Err(e) => {
                                    tracing::warn!("decrypt item op {} payload failed: {}", op.op_id, e);
                                    stats.errors += 1;
                                }
                            }
                        }
                        OpType::Delete => {
                            item_repo::delete_item_at(self.conn, &op.target_id, op.timestamp)?;
                            stats.applied += 1;
                        }
                    }
                }
                TargetType::Category => {
                    match op.op_type {
                        OpType::Upsert => {
                            match op_log::decrypt_category_payload(&entry, self.master_key) {
                                Ok(Some(cat)) => {
                                    let result = category_repo::upsert_category(self.conn, &cat)?;
                                    match result {
                                        category_repo::UpsertResult::Inserted | category_repo::UpsertResult::Updated => {
                                            stats.applied += 1;
                                        }
                                        category_repo::UpsertResult::Skipped => {
                                            stats.skipped += 1;
                                        }
                                    }
                                }
                                Ok(None) => {
                                    stats.errors += 1;
                                }
                                Err(e) => {
                                    tracing::warn!("decrypt category op {} payload failed: {}", op.op_id, e);
                                    stats.errors += 1;
                                }
                            }
                        }
                        OpType::Delete => {
                            category_repo::delete_category_at(self.conn, &op.target_id, op.timestamp)?;
                            stats.applied += 1;
                        }
                    }
                }
            }
            stats.downloaded += 1;
        }

        Ok(stats)
    }

    /// 标记本地所有未推送 op 为已推送
    pub fn mark_all_synced(&self) -> Result<(), SyncError> {
        op_log::mark_all_synced(self.conn)?;
        Ok(())
    }

    /// 标记指定 op 为已推送
    pub fn mark_synced(&self, op_ids: &[String]) -> Result<(), SyncError> {
        op_log::mark_synced(self.conn, op_ids)?;
        Ok(())
    }

    /// 更新同步状态
    pub fn update_sync_state(&self, provider: &str, last_op_seq: i64) -> Result<(), SyncError> {
        let state = SyncState {
            provider: provider.to_string(),
            last_synced_op: last_op_seq,
            last_synced_at: now_ms(),
            config: String::new(),
        };
        op_log::upsert_sync_state(self.conn, &state)?;
        Ok(())
    }

    /// 获取同步状态
    pub fn get_sync_state(&self, provider: &str) -> Result<Option<SyncState>, SyncError> {
        Ok(op_log::get_sync_state(self.conn, provider)?)
    }

    /// 生成全量 CloudOpLog（本地所有 op，用于初始上传）
    pub fn build_full_cloud_log(&self) -> Result<CloudOpLog, SyncError> {
        let mut cloud = CloudOpLog::new();
        // 读取本地所有 op（不只是未同步的）
        let all_ops = self.get_all_ops()?;
        cloud.merge_ops(all_ops);
        Ok(cloud)
    }

    /// 重建 op_log：扫描 items 表，为每条记录补一条 upsert op
    ///
    /// 适用场景：旧版数据库在引入同步功能之前创建，items 表有数据但 op_log 为空，
    /// 导致首次同步时"待同步:0条"、上传 0 条。
    ///
    /// 策略：
    /// - 读取所有未删除的 items（按 updated_at 升序）
    /// - 对每条 item，若 op_log 中尚无该 target_id 的 op，则补一条 upsert op
    ///   （以 item.updated_at 作为 timestamp，保证冲突解决时与 items 表一致）
    /// - 已有 op 的 target_id 跳过，避免重复
    ///
    /// 返回：本次重建新增的 op 数量
    pub fn rebuild_op_log_from_items(&self) -> Result<usize, SyncError> {
        let items = item_repo::list_all_items_full(self.conn, self.master_key)?;
        let mut added = 0usize;
        for item in items {
            // 检查该 target_id 是否已有 op（避免重复）
            let existing: Option<String> = self.conn.query_row(
                "SELECT op_id FROM op_log WHERE target_type = 'item' AND target_id = ?1 LIMIT 1",
                rusqlite::params![item.id],
                |row| row.get(0),
            ).optional()?;
            if existing.is_some() {
                continue;
            }
            // 补一条 upsert op
            let op = SyncOp {
                op_id: uuid::Uuid::now_v7().to_string(),
                op_type: OpType::Upsert,
                target_type: TargetType::Item,
                target_id: item.id.clone(),
                timestamp: item.updated_at,
                device_id: self.device_id.clone(),
                payload: None,
                payload_hash: None,
            };
            op_log::append_op(self.conn, &op, self.master_key, Some(&item))?;
            added += 1;
        }
        Ok(added)
    }

    /// 重建分类 op_log：扫描 categories 表，为每条记录补一条 upsert op
    ///
    /// 与 rebuild_op_log_from_items 配合，用于旧库在引入同步前的数据补齐。
    pub fn rebuild_op_log_from_categories(&self) -> Result<usize, SyncError> {
        let cats = category_repo::list_all_categories(self.conn)?;
        let mut added = 0usize;
        for cat in cats {
            let existing: Option<String> = self.conn.query_row(
                "SELECT op_id FROM op_log WHERE target_type = 'category' AND target_id = ?1 LIMIT 1",
                rusqlite::params![cat.id],
                |row| row.get(0),
            ).optional()?;
            if existing.is_some() {
                continue;
            }
            let op = SyncOp {
                op_id: uuid::Uuid::now_v7().to_string(),
                op_type: OpType::Upsert,
                target_type: TargetType::Category,
                target_id: cat.id.clone(),
                timestamp: cat.updated_at,
                device_id: self.device_id.clone(),
                payload: None,
                payload_hash: None,
            };
            op_log::append_category_op(self.conn, &op, self.master_key, Some(&cat))?;
            added += 1;
        }
        Ok(added)
    }

    /// 读取本地所有 op（按 timestamp 升序）
    fn get_all_ops(&self) -> Result<Vec<SyncOp>, SyncError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced
             FROM op_log ORDER BY timestamp ASC, seq ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let op_type_str: String = row.get(2)?;
            let target_type_str: String = row.get(3)?;
            let synced: i32 = row.get(9)?;
            Ok(OpLogEntry {
                seq: row.get(0)?,
                op_id: row.get(1)?,
                op_type: op_log::OpType::from_str(&op_type_str).unwrap_or(OpType::Upsert),
                target_type: op_log::TargetType::from_str(&target_type_str).unwrap_or(TargetType::Item),
                target_id: row.get(4)?,
                timestamp: row.get(5)?,
                device_id: row.get(6)?,
                payload: row.get(7)?,
                payload_hash: row.get(8)?,
                synced: synced != 0,
            })
        })?;
        let mut result = Vec::new();
        for row in rows {
            result.push(SyncOp::from(&row?));
        }
        Ok(result)
    }

    /// 插入远端 op 到本地 op_log（不重新加密）
    fn insert_remote_op(&self, op: &SyncOp) -> Result<(), SyncError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO op_log (op_id, op_type, target_type, target_id, timestamp, device_id, payload, payload_hash, synced)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
            rusqlite::params![
                op.op_id,
                op.op_type.as_str(),
                op.target_type.as_str(),
                op.target_id,
                op.timestamp,
                op.device_id,
                op.payload,
                op.payload_hash,
            ],
        )?;
        Ok(())
    }

    /// 序列化 CloudOpLog 为加密的 JSON 字节
    /// 用于上传到云端
    pub fn serialize_cloud_log(
        &self,
        cloud: &CloudOpLog,
    ) -> Result<Vec<u8>, SyncError> {
        let json = serde_json::to_vec(cloud)?;
        // 不再加密整个文件（每个 op 的 payload 已加密）
        // 文件结构本身不泄露信息（op_type/target_id/timestamp/device_id 不敏感）
        Ok(json)
    }

    /// 反序列化 CloudOpLog
    pub fn deserialize_cloud_log(&self, data: &[u8]) -> Result<CloudOpLog, SyncError> {
        let cloud: CloudOpLog = serde_json::from_slice(data)?;
        Ok(cloud)
    }

    /// 上传密钥槽到云端
    ///
    /// 将本地 key_slots 表的内容序列化为 JSON 上传到 KEY_SLOTS_PATH。
    /// key_slots 中的 encrypted_master_key 已被主密码派生的 KEK 加密，
    /// 因此云端存储的是加密数据，即使云端账号泄露，没有主密码也无法解密主密钥 K。
    ///
    /// 调用时机：创建 vault 后、修改主密码后、添加恢复密钥后应调用本方法
    pub fn upload_key_slots(&self, storage: &dyn CloudStorage) -> Result<(), SyncError> {
        let collection = keyslot_repo::load_keyslots(self.conn)?;
        let json = serde_json::to_vec(&collection)?;
        let existing_meta = match storage.download(cloud::KEY_SLOTS_PATH) {
            Ok((_, m)) => Some(m),
            Err(CloudError::NotFound(_)) => None,
            Err(_) => None,
        };
        storage.upload(cloud::KEY_SLOTS_PATH, &json, existing_meta.as_ref())?;
        Ok(())
    }

    /// 从云端下载密钥槽并写入本地（用于新设备恢复）
    ///
    /// 流程：
    /// 1. 下载 KEY_SLOTS_PATH 的 JSON 数据
    /// 2. 反序列化为 KeySlotCollection
    /// 3. 用主密码尝试解锁（验证主密码正确性）
    /// 4. 解锁成功则将 key_slots 写入本地数据库
    ///
    /// 返回：解锁后的主密钥 K（调用方用于后续解密 op_log payload）
    pub fn download_and_install_key_slots(
        &self,
        storage: &dyn CloudStorage,
        master_password: &str,
    ) -> Result<[u8; 32], SyncError> {
        // 1. 下载
        let (data, _meta) = storage.download(cloud::KEY_SLOTS_PATH)?;
        // 2. 反序列化
        let collection: crate::crypto::keyslot::KeySlotCollection =
            serde_json::from_slice(&data)?;
        // 3. 用主密码解锁（验证密码正确性，同时得到主密钥 K）
        let master_key = collection.unlock_with_master_password(master_password.as_bytes())?;
        // 4. 写入本地 key_slots 表
        keyslot_repo::save_keyslots(self.conn, &collection)?;
        Ok(master_key)
    }

    /// 完整的云同步流程：下载 → 应用远端 → 合并本地 → 上传 → 标记
    ///
    /// 流程：
    /// 0. 自动重建 op_log：若 items 表有数据但 op_log 为空（旧库首次同步），
    ///    为每条 item 补一条 upsert op，使其可被上传
    /// 1. 从云端下载 op_log.json（若不存在视为首次同步）
    /// 2. 应用远端 ops 到本地（apply_remote_ops）
    /// 3. 读取本地未同步 ops，与远端合并去重，构建新的 CloudOpLog
    /// 4. 若有未同步 op，上传合并后的 CloudOpLog 到云端
    /// 5. 标记本地 ops 为已推送，更新 sync_state
    ///
    /// 返回统计信息（包含下载/上传/应用/跳过数）
    pub fn sync_with_cloud(
        &self,
        storage: &dyn CloudStorage,
    ) -> Result<SyncStats, SyncError> {
        let mut stats = SyncStats::default();
        let provider = storage.provider();

        // 0. 自动重建 op_log（旧库兼容：items 有数据但 op_log 为空）
        //    静默执行，失败仅记录日志不影响同步主流程
        match self.rebuild_op_log_from_items() {
            Ok(added) if added > 0 => {
                tracing::info!("rebuild_op_log: added {} missing ops", added);
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("rebuild_op_log failed (non-fatal): {}", e);
            }
        }

        // 1. 下载远端 op_log
        //    记录云端文件是否存在，用于后续判断是否需要全量上传
        let remote_existed: bool;
        let remote_log: CloudOpLog = match storage.download(cloud::OP_LOG_PATH) {
            Ok((data, _meta)) => {
                remote_existed = true;
                if data.is_empty() {
                    CloudOpLog::new()
                } else {
                    self.deserialize_cloud_log(&data)?
                }
            }
            Err(CloudError::NotFound(_)) => {
                // 首次同步或云端文件被清理
                remote_existed = false;
                CloudOpLog::new()
            }
            Err(e) => return Err(SyncError::Cloud(e)),
        };

        // 2. 应用远端 ops 到本地
        let remote_ops = remote_log.ops.clone();
        if !remote_ops.is_empty() {
            let apply_stats = self.apply_remote_ops(remote_ops)?;
            stats.downloaded += apply_stats.downloaded;
            stats.applied += apply_stats.applied;
            stats.skipped += apply_stats.skipped;
            stats.errors += apply_stats.errors;
        }

        // 3. 构建合并后的 CloudOpLog
        //    以远端 log 为基础，再 merge 本地未同步 op
        //    （已同步的 op 应该已经在远端 log 中，无需重复上传）
        let mut merged_log = remote_log;
        let unsynced_entries = op_log::list_unsynced_ops(self.conn)?;
        let unsynced_ops: Vec<SyncOp> = unsynced_entries.iter().map(SyncOp::from).collect();
        let unsynced_count = unsynced_ops.len();
        merged_log.merge_ops(unsynced_ops);

        // 4. 上传合并后的 CloudOpLog
        //    条件：有未同步 op，或云端文件不存在（需全量重新上传）
        //    场景：云端文件被手动删除/清理后，本地 op 虽标记为 synced 但云端已无数据，
        //    此时需用 build_full_cloud_log() 构建全量 log 重新上传
        if unsynced_count > 0 || !remote_existed {
            // 云端文件不存在时，构建全量 log（包含所有已同步的 op）
            if !remote_existed {
                let full_log = self.build_full_cloud_log()?;
                merged_log = full_log;
            }
            let upload_data = self.serialize_cloud_log(&merged_log)?;
            // 获取远端文件 meta（如果有 sha，传给 upload 用于 Gitee 更新）
            let existing_meta = match storage.download(cloud::OP_LOG_PATH) {
                Ok((_, m)) => Some(m),
                Err(CloudError::NotFound(_)) => None,
                Err(_) => None,
            };
            storage.upload(cloud::OP_LOG_PATH, &upload_data, existing_meta.as_ref())?;
            stats.uploaded = if !remote_existed {
                merged_log.ops.len()
            } else {
                unsynced_count
            };
        }

        // 5. 标记本地所有未推送 op 为已推送
        self.mark_all_synced()?;

        // 6. 更新 sync_state
        let last_seq = op_log::get_max_seq(self.conn)?;
        self.update_sync_state(provider, last_seq)?;

        // 7. 同步密钥槽到云端（用于新设备恢复）
        //    失败不中断主流程，但将结果返回给前端展示
        match self.upload_key_slots(storage) {
            Ok(()) => {
                stats.key_slots_synced = true;
            }
            Err(e) => {
                tracing::warn!("upload_key_slots failed: {}", e);
                stats.key_slots_synced = false;
                stats.key_slots_error = Some(e.to_string());
            }
        }

        Ok(stats)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("op_log error: {0}")]
    OpLog(#[from] op_log::Error),
    #[error("item error: {0}")]
    Item(#[from] item_repo::Error),
    #[error("category error: {0}")]
    Category(#[from] category_repo::Error),
    #[error("keyslot repo error: {0}")]
    KeyslotRepo(#[from] keyslot_repo::Error),
    #[error("keyslot error: {0}")]
    Keyslot(#[from] crate::crypto::keyslot::Error),
    #[error("cipher error")]
    Cipher,
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cloud error: {0}")]
    Cloud(#[from] CloudError),
}

impl From<chacha20poly1305::Error> for SyncError {
    fn from(_: chacha20poly1305::Error) -> Self {
        SyncError::Cipher
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::Database;
    use crate::storage::item_repo::Item;

    fn test_db() -> Database {
        Database::in_memory().unwrap()
    }

    fn test_key() -> [u8; 32] {
        crate::crypto::cipher::generate_key()
    }

    fn sample_item(id: &str, ts: i64) -> Item {
        Item {
            id: id.into(),
            title: format!("Item {}", id),
            url: Some("https://example.com".into()),
            username: Some("user".into()),
            password: Some("secret".into()),
            notes: None,
            totp_secret: None,
            custom_fields: None,
            category_id: None,
            type_id: None,
            folder_id: None,
            tags: None,
            icon: None,
            favorite: false,
            created_at: ts,
            updated_at: ts,
        }
    }

    #[test]
    fn test_record_upsert_and_apply() {
        // 模拟两台设备的同步
        let db_a = test_db();
        let db_b = test_db();
        let key = test_key();

        let engine_a = SyncEngine::new(db_a.conn(), &key).unwrap();
        let engine_b = SyncEngine::new(db_b.conn(), &key).unwrap();

        // 设备 A 创建一个 item 并记录 op
        let item = sample_item("item-1", 1000);
        engine_a.record_upsert(&item).unwrap();

        // 设备 A 上传：构建 cloud log
        let cloud = engine_a.build_full_cloud_log().unwrap();
        assert_eq!(cloud.ops.len(), 1);

        // 设备 B 下载：应用远端 op
        let stats = engine_b.apply_remote_ops(cloud.ops.clone()).unwrap();
        assert_eq!(stats.applied, 1);
        assert_eq!(stats.downloaded, 1);

        // 验证 B 上有该 item
        let fetched = item_repo::get_item_decrypted(db_b.conn(), "item-1", &key).unwrap();
        assert!(fetched.is_some());
        assert_eq!(fetched.unwrap().title, "Item item-1");
    }

    #[test]
    fn test_conflict_resolution_last_write_wins() {
        let db_a = test_db();
        let db_b = test_db();
        let key = test_key();

        let engine_a = SyncEngine::new(db_a.conn(), &key).unwrap();
        let engine_b = SyncEngine::new(db_b.conn(), &key).unwrap();

        // 设备 A 创建 item-1，timestamp=1000（先写入 items 表，再记录 op_log）
        let item_v1 = sample_item("item-1", 1000);
        item_repo::insert_item(db_a.conn(), &item_v1, &key).unwrap();
        engine_a.record_upsert(&item_v1).unwrap();

        // 设备 B 也独立创建 item-1，timestamp=2000（更新）
        let mut item_v2 = sample_item("item-1", 2000);
        item_v2.title = "Updated Title".into();
        item_repo::insert_item(db_b.conn(), &item_v2, &key).unwrap();
        engine_b.record_upsert(&item_v2).unwrap();

        // A 同步到 B：A 的 v1 应被 B 的 v2 覆盖
        let cloud_a = engine_a.build_full_cloud_log().unwrap();
        let stats_a_to_b = engine_b.apply_remote_ops(cloud_a.ops).unwrap();
        // 因为 B 的 updated_at (2000) > A 的 (1000)，应跳过
        assert_eq!(stats_a_to_b.applied, 0);
        assert_eq!(stats_a_to_b.skipped, 1);

        // B 上仍是 v2
        let fetched = item_repo::get_item_decrypted(db_b.conn(), "item-1", &key).unwrap();
        assert_eq!(fetched.unwrap().title, "Updated Title");

        // 反向：B 同步到 A，A 应接受 v2
        let cloud_b = engine_b.build_full_cloud_log().unwrap();
        let stats_b_to_a = engine_a.apply_remote_ops(cloud_b.ops).unwrap();
        assert_eq!(stats_b_to_a.applied, 1);

        let fetched_a = item_repo::get_item_decrypted(db_a.conn(), "item-1", &key).unwrap();
        assert_eq!(fetched_a.unwrap().title, "Updated Title");
    }

    #[test]
    fn test_delete_op_sync() {
        let db_a = test_db();
        let db_b = test_db();
        let key = test_key();

        let engine_a = SyncEngine::new(db_a.conn(), &key).unwrap();
        let engine_b = SyncEngine::new(db_b.conn(), &key).unwrap();

        // A 创建并删除 item-1
        let item = sample_item("item-1", 1000);
        engine_a.record_upsert(&item).unwrap();
        engine_a.record_delete("item-1", 2000).unwrap();

        // 同步到 B
        let cloud = engine_a.build_full_cloud_log().unwrap();
        let stats = engine_b.apply_remote_ops(cloud.ops).unwrap();
        assert_eq!(stats.applied, 2); // 1 upsert + 1 delete

        // B 上 item-1 应被软删除
        let fetched = item_repo::get_item_decrypted(db_b.conn(), "item-1", &key).unwrap();
        assert!(fetched.is_none());
    }

    #[test]
    fn test_idempotent_apply() {
        let db = test_db();
        let key = test_key();
        let engine = SyncEngine::new(db.conn(), &key).unwrap();

        let item = sample_item("item-1", 1000);
        engine.record_upsert(&item).unwrap();

        let cloud = engine.build_full_cloud_log().unwrap();
        let ops = cloud.ops.clone();

        // 第一次应用
        let _stats1 = engine.apply_remote_ops(ops.clone()).unwrap();
        // 第二次应用（幂等）
        let stats2 = engine.apply_remote_ops(ops.clone()).unwrap();

        assert_eq!(stats2.skipped, 1);
        assert_eq!(stats2.applied, 0);
    }

    // ===== sync_with_cloud 集成测试 =====

    /// 内存版 CloudStorage 实现，用于验证 sync_with_cloud 流程
    struct InMemoryCloud {
        files: std::sync::Mutex<std::collections::HashMap<String, (Vec<u8>, CloudFileMeta)>>,
        provider_name: String,
    }

    impl InMemoryCloud {
        fn new(provider: &str) -> Self {
            Self {
                files: std::sync::Mutex::new(std::collections::HashMap::new()),
                provider_name: provider.to_string(),
            }
        }
    }

    impl CloudStorage for InMemoryCloud {
        fn provider(&self) -> &str {
            &self.provider_name
        }

        fn download(&self, path: &str) -> Result<(Vec<u8>, CloudFileMeta), CloudError> {
            let files = self.files.lock().unwrap();
            match files.get(path) {
                Some((data, meta)) => Ok((data.clone(), meta.clone())),
                None => Err(CloudError::NotFound(path.to_string())),
            }
        }

        fn upload(
            &self,
            path: &str,
            data: &[u8],
            _meta: Option<&CloudFileMeta>,
        ) -> Result<CloudFileMeta, CloudError> {
            let mut files = self.files.lock().unwrap();
            let meta = CloudFileMeta {
                sha: Some(format!("sha-{}", data.len())),
                size: Some(data.len() as u64),
                modified_at: Some(now_ms()),
            };
            files.insert(path.to_string(), (data.to_vec(), meta.clone()));
            Ok(meta)
        }

        fn delete(&self, path: &str, _meta: Option<&CloudFileMeta>) -> Result<(), CloudError> {
            let mut files = self.files.lock().unwrap();
            files.remove(path);
            Ok(())
        }

        fn test_connection(&self) -> Result<(), CloudError> {
            Ok(())
        }
    }

    #[test]
    fn test_sync_with_cloud_first_upload() {
        // 首次同步：本地有 op，云端无文件
        let db = test_db();
        let key = test_key();
        let engine = SyncEngine::new(db.conn(), &key).unwrap();
        let cloud = InMemoryCloud::new("memory");

        let item = sample_item("item-1", 1000);
        item_repo::insert_item(db.conn(), &item, &key).unwrap();
        engine.record_upsert(&item).unwrap();

        let stats = engine.sync_with_cloud(&cloud).unwrap();
        assert_eq!(stats.uploaded, 1);
        assert_eq!(stats.downloaded, 0);
        assert_eq!(stats.applied, 0);

        // 验证云端已有文件
        assert!(cloud.download(cloud::OP_LOG_PATH).is_ok());
    }

    #[test]
    fn test_sync_with_cloud_download_only() {
        // 设备 A 上传 → 设备 B 下载
        let db_a = test_db();
        let db_b = test_db();
        let key = test_key();
        let engine_a = SyncEngine::new(db_a.conn(), &key).unwrap();
        let engine_b = SyncEngine::new(db_b.conn(), &key).unwrap();
        let cloud = InMemoryCloud::new("memory");

        // A 创建一个 item 并同步上传
        let item = sample_item("item-1", 1000);
        item_repo::insert_item(db_a.conn(), &item, &key).unwrap();
        engine_a.record_upsert(&item).unwrap();
        engine_a.sync_with_cloud(&cloud).unwrap();

        // B 同步：应下载并应用
        let stats_b = engine_b.sync_with_cloud(&cloud).unwrap();
        assert_eq!(stats_b.downloaded, 1);
        assert_eq!(stats_b.applied, 1);
        assert_eq!(stats_b.uploaded, 0); // B 没有新 op

        // 验证 B 上有该 item
        let fetched = item_repo::get_item_decrypted(db_b.conn(), "item-1", &key).unwrap();
        assert!(fetched.is_some());
    }

    #[test]
    fn test_sync_with_cloud_bidirectional_merge() {
        // A 和 B 各自独立创建 op，双向同步后应都有 2 条 op
        let db_a = test_db();
        let db_b = test_db();
        let key = test_key();
        let engine_a = SyncEngine::new(db_a.conn(), &key).unwrap();
        let engine_b = SyncEngine::new(db_b.conn(), &key).unwrap();
        let cloud = InMemoryCloud::new("memory");

        // A 创建 item-1（同时写入 items 表和 op_log）
        let item_a = sample_item("item-1", 1000);
        item_repo::insert_item(db_a.conn(), &item_a, &key).unwrap();
        engine_a.record_upsert(&item_a).unwrap();
        // A 先同步到云端
        engine_a.sync_with_cloud(&cloud).unwrap();

        // B 创建 item-2（A 不知道）
        let item_b = sample_item("item-2", 2000);
        item_repo::insert_item(db_b.conn(), &item_b, &key).unwrap();
        engine_b.record_upsert(&item_b).unwrap();
        // B 同步：下载 A 的 item-1，同时上传 item-2
        let stats_b = engine_b.sync_with_cloud(&cloud).unwrap();
        assert_eq!(stats_b.downloaded, 1);
        assert_eq!(stats_b.applied, 1);
        assert_eq!(stats_b.uploaded, 1);

        // A 再次同步：下载 2 条 op（item-1 已存在跳过，item-2 新应用）
        let stats_a2 = engine_a.sync_with_cloud(&cloud).unwrap();
        assert_eq!(stats_a2.downloaded, 2);
        assert_eq!(stats_a2.applied, 1);
        assert_eq!(stats_a2.skipped, 1);
        assert_eq!(stats_a2.uploaded, 0);

        // 验证两端都有两条 item
        let items_a = item_repo::list_items(db_a.conn()).unwrap();
        let items_b = item_repo::list_items(db_b.conn()).unwrap();
        assert_eq!(items_a.len(), 2);
        assert_eq!(items_b.len(), 2);
    }

    #[test]
    fn test_sync_with_cloud_idempotent() {
        // 同一个云端内容，多次同步应幂等
        let db = test_db();
        let key = test_key();
        let engine = SyncEngine::new(db.conn(), &key).unwrap();
        let cloud = InMemoryCloud::new("memory");

        let item = sample_item("item-1", 1000);
        item_repo::insert_item(db.conn(), &item, &key).unwrap();
        engine.record_upsert(&item).unwrap();

        // 第一次同步
        let s1 = engine.sync_with_cloud(&cloud).unwrap();
        assert_eq!(s1.uploaded, 1);

        // 第二次同步：本地无新 op，云端无变化
        let s2 = engine.sync_with_cloud(&cloud).unwrap();
        assert_eq!(s2.uploaded, 0);
        assert_eq!(s2.downloaded, 1); // 仍会下载，但 skipped=1
        assert_eq!(s2.skipped, 1);
    }

    /// 验证 rebuild_op_log_from_items：items 有数据但 op_log 为空时补齐
    #[test]
    fn test_rebuild_op_log_from_items() {
        let db = test_db();
        let key = test_key();

        // 直接 insert_item（不经过 record_upsert），模拟旧库
        let item1 = sample_item("item-1", 1000);
        let item2 = sample_item("item-2", 2000);
        item_repo::insert_item(db.conn(), &item1, &key).unwrap();
        item_repo::insert_item(db.conn(), &item2, &key).unwrap();

        let engine = SyncEngine::new(db.conn(), &key).unwrap();

        // rebuild 前：op_log 为空
        let unsynced_before = engine.get_unsynced_ops().unwrap();
        assert!(unsynced_before.is_empty());

        // rebuild：应补 2 条 op
        let added = engine.rebuild_op_log_from_items().unwrap();
        assert_eq!(added, 2);

        // rebuild 后：有 2 条未同步 op
        let unsynced_after = engine.get_unsynced_ops().unwrap();
        assert_eq!(unsynced_after.len(), 2);

        // 再次 rebuild：应 0 条（幂等，已有 op 的 target_id 跳过）
        let added2 = engine.rebuild_op_log_from_items().unwrap();
        assert_eq!(added2, 0);
    }

    /// 验证 sync_with_cloud 对旧库（items 有数据但 op_log 为空）的自动重建
    #[test]
    fn test_sync_with_cloud_auto_rebuild() {
        let db = test_db();
        let key = test_key();
        let engine = SyncEngine::new(db.conn(), &key).unwrap();
        let cloud = InMemoryCloud::new("memory");

        // 直接 insert_item（模拟旧库，无 op_log）
        let item = sample_item("item-1", 1000);
        item_repo::insert_item(db.conn(), &item, &key).unwrap();

        // 同步前：op_log 为空
        assert!(engine.get_unsynced_ops().unwrap().is_empty());

        // 执行同步：应自动 rebuild 后上传 1 条
        let stats = engine.sync_with_cloud(&cloud).unwrap();
        assert_eq!(stats.uploaded, 1);

        // 云端应有文件
        assert!(cloud.download(cloud::OP_LOG_PATH).is_ok());
    }
}
