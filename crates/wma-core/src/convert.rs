//! OpenAI `messages[]` → 网页版上游消息结构的转换。
//!
//! 协议依据是本仓库 `docs/` 里的上游抓包记录（2026-11 / 2026-12），
//!
//! - 纯文本 → `content_type: "text"`，`parts: ["..."]`
//! - 带图 → `content_type: "multimodal_text"`，
//!   **图片指针在前、文本在最后**，MIME 放在 `metadata.attachments[]`（不在 part 上）
//! - 用户上传图的指针是 `sediment://` 或 `file-service://`，两者都出现过
//! - 文件上传三步：申请 URL → PUT 到对象存储 → 确认

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::client::ChatClient;
use crate::error::{CoreError, Result};

/// 一次上传成功的文件引用。
struct FileRef {
    id: String,
    size: usize,
    mime: String,
    width: Option<u32>,
    height: Option<u32>,
}

/// 把 OpenAI 消息数组翻成上游消息数组。
pub struct Converter<'a> {
    client: &'a ChatClient,
    credential: String,
    account_id: Option<String>,
}

impl<'a> Converter<'a> {
    pub fn new(client: &'a ChatClient, credential: &str, account_id: Option<String>) -> Self {
        Self {
            client,
            credential: credential.to_string(),
            account_id,
        }
    }

    pub async fn convert(&self, messages: &[Value]) -> Result<Vec<Value>> {
        let mut out = Vec::with_capacity(messages.len());
        for m in messages {
            out.push(self.render(m).await?);
        }
        Ok(out)
    }

    // ------------------------------------------------------------- 单条消息

    async fn render(&self, msg: &Value) -> Result<Value> {
        let role = msg
            .get("role")
            .and_then(|r| r.as_str())
            .unwrap_or("user")
            .to_string();

        match msg.get("content") {
            // 纯字符串
            Some(Value::String(text)) => Ok(assemble(&role, vec![json!(text)], Value::Object(Default::default()))),

            // 数组：可能含 text / image_url
            Some(Value::Array(items)) => {
                let (parts, attachments) = self.expand(items).await?;
                if attachments.is_empty() {
                    // 没图就退化成纯文本，省得上游收一个空 attachments
                    let text = parts
                        .iter()
                        .filter_map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    Ok(assemble(&role, vec![json!(text)], Value::Object(Default::default())))
                } else {
                    let meta = json!({ "attachments": attachments });
                    Ok(assemble(&role, parts, meta))
                }
            }

            // content 缺失（占位消息）
            _ => Ok(assemble(&role, vec![json!("")], Value::Object(Default::default()))),
        }
    }

    /// 把一段 OpenAI content 数组摊成 (parts, attachments)。
    async fn expand(&self, items: &[Value]) -> Result<(Vec<Value>, Vec<Value>)> {
        let mut parts: Vec<Value> = Vec::new();
        let mut attachments: Vec<Value> = Vec::new();

        for item in items {
            match item.get("type").and_then(|t| t.as_str()) {
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(|t| t.as_str()) {
                        parts.push(json!(t));
                    }
                }
                Some("image_url") => {
                    let url = item
                        .pointer("/image_url/url")
                        .and_then(|u| u.as_str())
                        .unwrap_or_default();
                    if url.is_empty() {
                        continue;
                    }
                    let (bytes, mime) = fetch_bytes(url).await?;
                    let file = self.push(&bytes, &mime).await?;

                    parts.push(json!({
                        "content_type": "image_asset_pointer",
                        "asset_pointer": format!("file-service://{}", file.id),
                        "size_bytes": file.size,
                        "width": file.width,
                        "height": file.height,
                    }));
                    attachments.push(json!({
                        "id": file.id,
                        "size": file.size,
                        "name": format!("{}.bin", Uuid::new_v4()),
                        "mime_type": file.mime,
                        "width": file.width,
                        "height": file.height,
                    }));
                }
                _ => {}
            }
        }
        Ok((parts, attachments))
    }

    // ------------------------------------------------------------- 文件上传

    /// 三步上传：申请 → PUT → 确认。
    async fn push(&self, bytes: &[u8], mime: &str) -> Result<FileRef> {
        let base = self.client.base_url();
        let headers = self.client.raw_headers(&self.credential, self.account_id.as_deref());
        let http = self.client.http();

        // ① 申请上传凭证
        let mut grant = http.post(format!("{base}/backend-api/files"));
        for (k, v) in &headers {
            grant = grant.header(k.as_str(), v.as_str());
        }
        let grant = grant
            .json(&json!({
                "file_name": format!("{}.{}", Uuid::new_v4(), extension_of(mime)),
                "file_size": bytes.len(),
                "reset_rate_limits": false,
                "timezone_offset_min": -480,
                "use_case": if mime.starts_with("image/") { "multimodal" } else { "ace_upload" },
            }))
            .send()
            .await?;
        let status = grant.status();
        let text = grant.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }
        let v: Value = serde_json::from_str(&text)?;
        let id = v.get("file_id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
        let upload_url = v
            .get("upload_url")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        if id.is_empty() || upload_url.is_empty() {
            return Err(CoreError::Msg(format!("upload not granted: {text}")));
        }

        // ② 直传对象存储
        let put = http
            .put(&upload_url)
            .header("Content-Type", mime)
            .header("x-ms-blob-type", "BlockBlob")
            .header("x-ms-version", "2020-04-08")
            .body(bytes.to_vec())
            .send()
            .await?;
        if !put.status().is_success() {
            return Err(CoreError::Upstream {
                status: put.status().as_u16(),
                detail: "blob upload failed".into(),
            });
        }

        // ③ 确认入库
        let mut ack = http.post(format!("{base}/backend-api/files/{id}/uploaded"));
        for (k, v) in &headers {
            ack = ack.header(k.as_str(), v.as_str());
        }
        let ack = ack.json(&json!({})).send().await?;
        let status = ack.status();
        let text = ack.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }

        debug!(file_id = %id, bytes = bytes.len(), "file uploaded");
        let (width, height) = if mime.starts_with("image/") {
            probe_dimensions(bytes)
        } else {
            (None, None)
        };
        Ok(FileRef {
            id,
            size: bytes.len(),
            mime: mime.to_string(),
            width,
            height,
        })
    }
}

// ------------------------------------------------------------- 辅助

/// 拼一条上游消息。`parts` 里只要有一个对象就判成多模态。
fn assemble(role: &str, parts: Vec<Value>, metadata: Value) -> Value {
    let multimodal = parts.iter().any(|p| p.is_object());
    json!({
        "id": Uuid::new_v4().to_string(),
        "author": {"metadata": {}, "name": null, "role": role},
        "channel": null,
        "content": {
            "content_type": if multimodal { "multimodal_text" } else { "text" },
            "parts": parts,
        },
        "create_time": chrono::Utc::now().timestamp_nanos_opt().map(|n| n as f64 / 1e9),
        "end_turn": null,
        "metadata": metadata,
        "recipient": "all",
        "status": "finished_successfully",
        "update_time": null,
        "weight": 1
    })
}

/// 取图片字节：支持 `data:` 内联 base64 和普通 URL。
async fn fetch_bytes(url: &str) -> Result<(Vec<u8>, String)> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (head, payload) = rest.split_once(',').unwrap_or(("", rest));
        let mime = head.split(';').next().unwrap_or("image/png").to_string();
        let bytes = B64
            .decode(payload.trim())
            .map_err(|e| CoreError::Msg(format!("bad base64 image: {e}")))?;
        return Ok((bytes, mime));
    }

    let resp = reqwest::get(url)
        .await
        .map_err(|e| CoreError::Msg(format!("fetch image: {e}")))?;
    if !resp.status().is_success() {
        return Err(CoreError::Upstream {
            status: resp.status().as_u16(),
            detail: "image download failed".into(),
        });
    }
    let mime = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/png")
        .split(';')
        .next()
        .unwrap_or("image/png")
        .to_string();
    Ok((resp.bytes().await?.to_vec(), mime))
}

fn extension_of(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

/// 按魔数探测图片尺寸。返回 `(宽, 高)`，认不出来给 `(None, None)`。
fn probe_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    match magic(bytes) {
        Some(Fmt::Png) if bytes.len() >= 24 => (
            Some(u32::from_be_bytes(bytes[16..20].try_into().unwrap_or_default())),
            Some(u32::from_be_bytes(bytes[20..24].try_into().unwrap_or_default())),
        ),
        Some(Fmt::Jpeg) => jpeg_size(bytes),
        Some(Fmt::Gif) if bytes.len() >= 10 => (
            Some(u16::from_le_bytes([bytes[6], bytes[7]]) as u32),
            Some(u16::from_le_bytes([bytes[8], bytes[9]]) as u32),
        ),
        Some(Fmt::Webp) => webp_size(bytes),
        _ => {
            warn!("unknown image format, dimensions omitted");
            (None, None)
        }
    }
}

enum Fmt {
    Png,
    Jpeg,
    Gif,
    Webp,
}

fn magic(b: &[u8]) -> Option<Fmt> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some(Fmt::Png),
        [0xff, 0xd8, 0xff, ..] => Some(Fmt::Jpeg),
        [b'G', b'I', b'F', b'8', ..] => Some(Fmt::Gif),
        [b'R', b'I', b'F', b'F', .., b'W', b'E', b'B', b'P'] => Some(Fmt::Webp),
        _ => None,
    }
}

fn jpeg_size(b: &[u8]) -> (Option<u32>, Option<u32>) {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        // SOF0..SOF3 / SOF5..SOF7 都带尺寸
        if (0xc0..=0xc3).contains(&marker) || (0xc5..=0xc7).contains(&marker) {
            return (
                Some(u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32),
                Some(u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32),
            );
        }
        i += 2 + len;
    }
    (None, None)
}

fn webp_size(b: &[u8]) -> (Option<u32>, Option<u32>) {
    if b.len() < 30 {
        return (None, None);
    }
    match &b[12..16] {
        b"VP8 " => (
            Some(u16::from_le_bytes([b[26], b[27]]) as u32 & 0x3fff),
            Some(u16::from_le_bytes([b[28], b[29]]) as u32 & 0x3fff),
        ),
        b"VP8L" if b.len() >= 25 => {
            let bits = u32::from_le_bytes(b[21..25].try_into().unwrap_or_default());
            (Some((bits & 0x3fff) + 1), Some((bits >> 14 & 0x3fff) + 1))
        }
        _ => (None, None),
    }
}
