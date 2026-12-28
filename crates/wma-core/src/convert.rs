//! OpenAI `messages[]` -> 网页版上游消息结构的转换。
//!
//! 支持纯文本与 `image_url`（URL 或 base64），图片走官网文件上传三步：
//! `POST /backend-api/files` -> PUT 上传 -> `POST /backend-api/files/{id}/uploaded`。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};
use tracing::{debug, warn};
use uuid::Uuid;

use crate::client::ChatClient;
use crate::error::{CoreError, Result};

/// 上传后的文件元数据。
struct Uploaded {
    file_id: String,
    size: usize,
    mime_type: String,
    width: Option<u32>,
    height: Option<u32>,
}

pub struct Converter<'a> {
    client: &'a ChatClient,
    token: String,
    account_id: Option<String>,
}

impl<'a> Converter<'a> {
    pub fn new(client: &'a ChatClient, token: &str, account_id: Option<String>) -> Self {
        Self {
            client,
            token: token.to_string(),
            account_id,
        }
    }

    /// 把 OpenAI 消息数组转成上游消息数组。
    pub async fn convert(&self, messages: &[Value]) -> Result<Vec<Value>> {
        let mut out = Vec::with_capacity(messages.len());
        for m in messages {
            out.push(self.convert_one(m).await?);
        }
        Ok(out)
    }

    async fn convert_one(&self, m: &Value) -> Result<Value> {
        let role = m
            .get("role")
            .and_then(|r| r.as_str())
            .unwrap_or("user")
            .to_string();
        let content = m.get("content");

        // 纯字符串
        if let Some(Value::String(s)) = content {
            return Ok(upstream_message(&role, json!([s]), json!({}), None));
        }

        // 数组形式（多模态）
        if let Some(Value::Array(items)) = content {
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
                            .unwrap_or_default()
                            .to_string();
                        if url.is_empty() {
                            continue;
                        }
                        let (bytes, mime) = fetch_image(&url).await?;
                        let up = self.upload(&bytes, &mime).await?;
                        parts.push(json!({
                            "content_type": "image_asset_pointer",
                            "asset_pointer": format!("file-service://{}", up.file_id),
                            "size_bytes": up.size,
                            "width": up.width,
                            "height": up.height,
                        }));
                        attachments.push(json!({
                            "id": up.file_id,
                            "size": up.size,
                            "name": format!("{}.bin", Uuid::new_v4()),
                            "mime_type": up.mime_type,
                            "width": up.width,
                            "height": up.height,
                        }));
                    }
                    _ => {}
                }
            }

            if attachments.is_empty() {
                // 没有图片，退化成纯文本
                let text = parts
                    .iter()
                    .filter_map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                return Ok(upstream_message(&role, json!([text]), json!({}), None));
            }

            let meta = json!({ "attachments": attachments });
            return Ok(upstream_message(&role, Value::Array(parts), meta, None));
        }

        // content 缺失（例如只有 role 的占位消息）
        Ok(upstream_message(&role, json!([""]), json!({}), None))
    }

    async fn upload(&self, bytes: &[u8], mime: &str) -> Result<Uploaded> {
        let base = self.client.base_url();
        let headers = self.client.raw_headers(&self.token, self.account_id.as_deref());

        // ① 申请上传
        let url = format!("{base}/backend-api/files");
        let mut req = self.client.http().post(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req
            .json(&json!({
                "file_name": format!("{}.{}", Uuid::new_v4(), ext_of(mime)),
                "file_size": bytes.len(),
                "reset_rate_limits": false,
                "timezone_offset_min": -480,
                "use_case": if mime.starts_with("image/") { "multimodal" } else { "ace_upload" },
            }))
            .send()
            .await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }
        let v: Value = serde_json::from_str(&text)?;
        let file_id = v
            .get("file_id")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        let upload_url = v
            .get("upload_url")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        if file_id.is_empty() || upload_url.is_empty() {
            return Err(CoreError::Msg(format!("file upload not granted: {text}")));
        }

        // ② PUT 到 Azure Blob
        let client = self.client.http();
        let put = client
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

        // ③ 确认
        let url = format!("{base}/backend-api/files/{file_id}/uploaded");
        let mut req = client.post(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.json(&json!({})).send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }

        let (width, height) = if mime.starts_with("image/") {
            image_size(bytes)
        } else {
            (None, None)
        };

        debug!(file_id = %file_id, "file uploaded");
        Ok(Uploaded {
            file_id,
            size: bytes.len(),
            mime_type: mime.to_string(),
            width,
            height,
        })
    }
}

fn upstream_message(role: &str, parts: Value, metadata: Value, channel: Option<&str>) -> Value {
    json!({
        "id": Uuid::new_v4().to_string(),
        "author": {"metadata": {}, "name": null, "role": role},
        "channel": channel,
        "content": {"content_type": "text", "parts": parts},
        "create_time": chrono::Utc::now().timestamp_nanos_opt().map(|n| n as f64 / 1e9),
        "end_turn": null,
        "metadata": metadata,
        "recipient": "all",
        "status": "finished_successfully",
        "update_time": null,
        "weight": 1
    })
    .pipe(|mut v| {
        // 多模态时把 content_type 换成 multimodal_text
        if v["content"]["parts"]
            .as_array()
            .map(|a| a.iter().any(|p| p.is_object()))
            .unwrap_or(false)
        {
            v["content"]["content_type"] = json!("multimodal_text");
        }
        v
    })
}

/// 极简 pipe，避免引入额外依赖。
trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}

async fn fetch_image(url: &str) -> Result<(Vec<u8>, String)> {
    if let Some(b64) = url.strip_prefix("data:") {
        // data:image/png;base64,xxxx
        let (head, data) = b64.split_once(',').unwrap_or(("", b64));
        let mime = head
            .split(';')
            .next()
            .unwrap_or("image/png")
            .to_string();
        let bytes = B64
            .decode(data.trim())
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
    let bytes = resp.bytes().await?.to_vec();
    Ok((bytes, mime))
}

fn ext_of(mime: &str) -> &str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    }
}

/// 用纯 Rust 读图片宽高（PNG/JPEG/GIF/WebP 头部）。
fn image_size(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() > 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap_or([0; 4]));
        let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap_or([0; 4]));
        return (Some(w), Some(h));
    }
    if bytes.len() > 4 && &bytes[0..3] == b"\xff\xd8\xff" {
        let mut i = 2;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xff {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            // SOF0/1/2
            if (0xc0..=0xc3).contains(&marker) || (0xc5..=0xc7).contains(&marker) {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                return (Some(w), Some(h));
            }
            i += 2 + len;
        }
        return (None, None);
    }
    if bytes.len() > 10 && &bytes[0..6] == b"GIF89a" || bytes.len() > 6 && &bytes[0..6] == b"GIF87a" {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return (Some(w), Some(h));
    }
    if bytes.len() > 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 {
            let w = u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff;
            let h = u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff;
            return (Some(w as u32), Some(h as u32));
        }
        if &bytes[12..16] == b"VP8L" && bytes.len() >= 25 {
            let bits = u32::from_le_bytes(bytes[21..25].try_into().unwrap_or([0; 4]));
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            return (Some(w), Some(h));
        }
    }
    warn!("unknown image format, size omitted");
    (None, None)
}
