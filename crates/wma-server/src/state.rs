//! 共享应用状态。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use std::sync::Arc;

use wma_core::{AppConfig, ChatClient};
use wma_store::Store;

use crate::images::ImageStore;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub store: Arc<Store>,
    pub client: Arc<ChatClient>,
    /// 上游生成图片的本地令牌表
    pub images: Arc<ImageStore>,
    /// conversation_id -> 最近一条 assistant 消息 id（续聊自动补 parent）
    pub conversations: Arc<ConvCache>,
}

impl AppState {
    pub fn new(config: AppConfig, store: Store, client: ChatClient) -> Self {
        Self {
            config: Arc::new(config),
            store: Arc::new(store),
            client: Arc::new(client),
            images: Arc::new(ImageStore::new()),
            conversations: Arc::new(ConvCache::new()),
        }
    }
}

const CONV_TTL: Duration = Duration::from_secs(24 * 3600);
const CONV_MAX: usize = 512;

/// 会话续聊缓存：记录每个 conversation_id 最后一条 assistant 消息 id，
/// 客户端不传 `parent_message_id` 时自动补上。
pub struct ConvCache {
    map: Mutex<HashMap<String, ConvEntry>>,
}

struct ConvEntry {
    message_id: String,
    updated: Instant,
}

impl ConvCache {
    pub fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
        }
    }

    pub fn put(&self, conversation_id: &str, message_id: &str) {
        if conversation_id.is_empty() || message_id.is_empty() {
            return;
        }
        let mut guard = match self.map.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        // 顺手清理过期项
        guard.retain(|_, e| e.updated.elapsed() < CONV_TTL);
        if guard.len() >= CONV_MAX {
            // 淘汰最旧的一批
            let mut entries: Vec<(String, Instant)> = guard
                .iter()
                .map(|(k, v)| (k.clone(), v.updated))
                .collect();
            entries.sort_by_key(|(_, t)| *t);
            for (k, _) in entries.into_iter().take(guard.len() / 4 + 1) {
                guard.remove(&k);
            }
        }
        guard.insert(
            conversation_id.to_string(),
            ConvEntry {
                message_id: message_id.to_string(),
                updated: Instant::now(),
            },
        );
    }

    pub fn parent_of(&self, conversation_id: &str) -> Option<String> {
        let guard = self.map.lock().ok()?;
        let e = guard.get(conversation_id)?;
        if e.updated.elapsed() >= CONV_TTL {
            return None;
        }
        Some(e.message_id.clone())
    }
}
