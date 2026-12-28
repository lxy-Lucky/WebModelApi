//! 上游生成图片的本地取回。
//!
//! 为什么不直接把上游 `download_url` 透给客户端：
//! 那个 URL 带签名且会过期，而且取它必须带账号 Bearer —— 放进 markdown 会把凭据泄漏给下游。
//!
//! 所以：SSE 里产出一个**本地随机令牌**，客户端拿它来 `GET /v1/images/{token}`，
//! 服务端首次请求时才用存好的凭据去上游换字节并缓存。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use uuid::Uuid;

use crate::routes::error_response;
use crate::state::AppState;

const TTL: Duration = Duration::from_secs(6 * 3600);
const MAX_ENTRIES: usize = 256;

struct Entry {
    file_id: String,
    credential: String,
    account_id: Option<String>,
    conversation_id: Option<String>,
    created: Instant,
    bytes: Option<Vec<u8>>,
    mime: String,
}

pub struct ImageStore {
    map: Mutex<HashMap<String, Entry>>,
}

impl ImageStore {
    pub fn new() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
        }
    }

    /// 登记一张待取回的图片，返回本地令牌。
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        file_id: &str,
        credential: &str,
        account_id: Option<&str>,
        conversation_id: Option<&str>,
    ) -> String {
        let token = Uuid::new_v4().simple().to_string();
        if let Ok(mut guard) = self.map.lock() {
            guard.retain(|_, e| e.created.elapsed() < TTL);
            while guard.len() >= MAX_ENTRIES {
                let oldest = guard
                    .iter()
                    .min_by_key(|(_, e)| e.created)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(k) => {
                        guard.remove(&k);
                    }
                    None => break,
                }
            }
            guard.insert(
                token.clone(),
                Entry {
                    file_id: file_id.to_string(),
                    credential: credential.to_string(),
                    account_id: account_id.map(|s| s.to_string()),
                    conversation_id: conversation_id.map(|s| s.to_string()),
                    created: Instant::now(),
                    bytes: None,
                    mime: String::new(),
                },
            );
        }
        token
    }

    fn lookup(
        &self,
        token: &str,
    ) -> Option<(String, String, Option<String>, Option<String>, Option<Vec<u8>>, String)> {
        let guard = self.map.lock().ok()?;
        let e = guard.get(token)?;
        if e.created.elapsed() >= TTL {
            return None;
        }
        Some((
            e.file_id.clone(),
            e.credential.clone(),
            e.account_id.clone(),
            e.conversation_id.clone(),
            e.bytes.clone(),
            e.mime.clone(),
        ))
    }

    fn store_bytes(&self, token: &str, bytes: Vec<u8>, mime: String) {
        if let Ok(mut guard) = self.map.lock() {
            if let Some(e) = guard.get_mut(token) {
                e.bytes = Some(bytes);
                e.mime = mime;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.lock().map(|g| g.len()).unwrap_or(0)
    }
}

impl Default for ImageStore {
    fn default() -> Self {
        Self::new()
    }
}

/// `GET /v1/images/{token}`
pub async fn serve(State(app): State<AppState>, Path(token): Path<String>) -> Response {
    let (file_id, credential, account_id, conversation_id, cached, mime) =
        match app.images.lookup(&token) {
            Some(v) => v,
            None => {
                return error_response(StatusCode::NOT_FOUND, "image token not found or expired");
            }
        };

    if let Some(bytes) = cached {
        return bytes_response(&bytes, &mime);
    }

    match app
        .client
        .fetch_image(
            &credential,
            account_id.as_deref(),
            &file_id,
            conversation_id.as_deref(),
        )
        .await
    {
        Ok((bytes, mime)) => {
            app.images.store_bytes(&token, bytes.clone(), mime.clone());
            bytes_response(&bytes, &mime)
        }
        Err(e) => error_response(
            StatusCode::from_u16(e.status()).unwrap_or(StatusCode::BAD_GATEWAY),
            &e.to_string(),
        ),
    }
}

fn bytes_response(bytes: &[u8], mime: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes.to_vec()))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "build image failed"))
}
