//! ChatGPT 网页版上游客户端。
//!
//! 一轮对话的完整链路：
//! 1. `GET /` 引导（data-build + PoW 脚本源，缓存）
//! 2. sentinel 两步：prepare -> PoW/Turnstile -> finalize（一次性，每轮都要重取）
//! 3. `POST /backend-api/f/conversation/prepare` 换 conduit_token（60s 有效）
//! 4. `POST /backend-api/f/conversation` 读 SSE，交给 TurnState 产出增量

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures::{Stream, StreamExt};
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::config::UpstreamConfig;
use crate::error::{CoreError, Result};
use crate::pow;
use crate::sse::{SseParser, TurnOutput, TurnState};
use crate::turnstile;

/// 指纹：device id / session id，按进程生成一次。
#[derive(Debug, Clone)]
pub struct DeviceFingerprint {
    pub device_id: String,
    pub session_id: String,
}

impl Default for DeviceFingerprint {
    fn default() -> Self {
        Self {
            device_id: uuid::Uuid::new_v4().to_string(),
            session_id: uuid::Uuid::new_v4().to_string(),
        }
    }
}

/// sentinel 挑战结果（一次性）。
#[derive(Debug, Clone, Default)]
pub struct Sentinel {
    pub token: String,
    pub proof_token: String,
    pub turnstile_token: String,
    pub persona: Option<String>,
}

/// 引导信息（首页解析结果）。
#[derive(Debug, Clone, Default)]
pub struct Bootstrap {
    pub data_build: String,
    pub script_src: String,
    pub fetched_at: Option<Instant>,
}

impl Bootstrap {
    fn fresh(&self) -> bool {
        self.fetched_at
            .map(|t| t.elapsed() < Duration::from_secs(900))
            .unwrap_or(false)
            && !self.data_build.is_empty()
    }
}

/// 一次对话请求。
pub struct TurnRequest {
    pub access_token: String,
    pub account_id: Option<String>,
    /// 上游 slug
    pub model: String,
    /// 已转换好的上游消息
    pub messages: Vec<Value>,
    pub history_disabled: bool,
    pub trace_id: String,
    /// 续聊：已有会话 id
    pub conversation_id: Option<String>,
    /// 续聊：上一条 assistant 消息 id（不给则用 `client-created-root`）
    pub parent_message_id: Option<String>,
}

pub struct ChatClient {
    http: reqwest::Client,
    cfg: UpstreamConfig,
    device: DeviceFingerprint,
    boot: tokio::sync::RwLock<Bootstrap>,
    seq: AtomicU64,
}

impl ChatClient {
    pub fn new(cfg: UpstreamConfig) -> Result<Self> {
        let mut b = reqwest::Client::builder()
            .user_agent(cfg.user_agent.clone())
            .timeout(Duration::from_secs(cfg.timeout_secs))
            .connect_timeout(Duration::from_secs(15))
            .danger_accept_invalid_certs(false);

        if !cfg.proxy.is_empty() {
            let proxy = reqwest::Proxy::all(&cfg.proxy)
                .map_err(|e| CoreError::Config(format!("proxy {}: {e}", cfg.proxy)))?;
            b = b.proxy(proxy);
        }

        let http = b
            .build()
            .map_err(|e| CoreError::Config(format!("build http client: {e}")))?;

        Ok(Self {
            http,
            cfg,
            device: DeviceFingerprint::default(),
            boot: tokio::sync::RwLock::new(Bootstrap::default()),
            seq: AtomicU64::new(0),
        })
    }

    pub fn base_url(&self) -> String {
        self.cfg.base_url().trim_end_matches('/').to_string()
    }

    pub fn device(&self) -> &DeviceFingerprint {
        &self.device
    }

    /// 暴露底层 HTTP 客户端（文件上传等复用）。
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// 暴露基础请求头（不含 sentinel），供上传等旁路接口使用。
    pub fn raw_headers(&self, token: &str, account_id: Option<&str>) -> Vec<(String, String)> {
        self.base_headers(token, account_id)
    }

    pub fn next_trace_id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    /// 基础请求头（不含 sentinel）。
    fn base_headers(&self, token: &str, account_id: Option<&str>) -> Vec<(String, String)> {
        let base = self.base_url();
        let mut h = vec![
            ("User-Agent".into(), self.cfg.user_agent.clone()),
            ("Origin".into(), base.clone()),
            ("Referer".into(), format!("{base}/")),
            ("Accept-Language".into(), "zh-CN,zh;q=0.9,en;q=0.8".into()),
            ("Content-Type".into(), "application/json".into()),
            ("oai-device-id".into(), self.device.device_id.clone()),
            ("oai-did".into(), self.device.device_id.clone()),
            ("oai-session-id".into(), self.device.session_id.clone()),
            ("oai-language".into(), "zh-CN".into()),
            ("originator".into(), "Codex Browser".into()),
            ("x-openai-web-frontend".into(), "codex_webview".into()),
            ("x-openai-codex-window-type".into(), "browser".into()),
            ("x-openai-rate-limit-join-workspace".into(), "1".into()),
            ("x-openai-rejoin-pro-cta".into(), "1".into()),
            ("x-oai-mcp-form-version".into(), "2".into()),
            ("sec-fetch-dest".into(), "empty".into()),
            ("sec-fetch-mode".into(), "cors".into()),
            ("sec-fetch-site".into(), "same-origin".into()),
        ];
        if !token.is_empty() {
            h.push(("Authorization".into(), format!("Bearer {token}")));
        }
        if let Some(a) = account_id {
            if !a.is_empty() {
                h.push(("ChatGPT-Account-ID".into(), a.to_string()));
            }
        }
        h
    }

    // ---------------------------------------------------------------- 引导

    /// 抓首页拿 data-build 与 PoW 脚本源，缓存 15 分钟。
    pub async fn ensure_bootstrap(&self) -> Result<Bootstrap> {
        {
            let b = self.boot.read().await;
            if b.fresh() {
                return Ok(b.clone());
            }
        }

        let url = format!("{}/", self.base_url());
        // 只要 HTML 抽 data-build 和 PoW 脚本源，不是真的页面导航。
        // 实测：sec-fetch-*(document/navigate/none/?1) + Upgrade-Insecure-Requests
        // 这套「顶层导航头」组合在一起会触发 Cloudflare 挑战（403 挑战页），
        // 去掉其中任意一组即恢复 200 —— 所以这里只保留 UA / Accept / Accept-Language。
        let resp = self
            .http
            .get(&url)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let data_build = extract_attr(&resp, "data-build").unwrap_or_default();
        let script_src = extract_script_src(&resp)
            .unwrap_or_else(|| "https://chatgpt.com/backend-api/sentinel/sdk.js".into());

        if data_build.is_empty() {
            warn!("homepage did not expose data-build");
        } else {
            info!(data_build = %data_build, "bootstrap ok");
        }

        let b = Bootstrap {
            data_build,
            script_src,
            fetched_at: Some(Instant::now()),
        };
        *self.boot.write().await = b.clone();
        Ok(b)
    }

    // ------------------------------------------------------------- sentinel

    /// sentinel 两步。每轮对话都要重新调用（token 一次性）。
    pub async fn get_sentinel(
        &self,
        token: &str,
        account_id: Option<&str>,
    ) -> Result<Sentinel> {
        let boot = self.ensure_bootstrap().await?;
        let config = pow::build_config(&self.cfg.user_agent, &boot.data_build, &boot.script_src);
        let p = pow::requirements_token(&config);

        let base = self.base_url();
        let url = format!("{base}/backend-api/sentinel/chat-requirements/prepare");
        let headers = self.base_headers(token, account_id);

        let mut req = self.http.post(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.json(&json!({ "p": p })).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &body));
        }

        let v: Value = serde_json::from_str(&body)?;
        let prepare_token = v
            .get("prepare_token")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();

        let pow_req = v
            .pointer("/proofofwork/required")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let pow_seed = v
            .pointer("/proofofwork/seed")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let pow_diff = v
            .pointer("/proofofwork/difficulty")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());

        let ts_req = v
            .pointer("/turnstile/required")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        let ts_dx = v
            .pointer("/turnstile/dx")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());

        let mut proof_token = String::new();
        if pow_req {
            if let (Some(seed), Some(diff)) = (pow_seed, pow_diff) {
                let t0 = Instant::now();
                let (tok, ok) = pow::answer_token(&seed, &diff, &config);
                debug!(ms = t0.elapsed().as_millis(), ok, "pow solved");
                if !ok {
                    return Err(CoreError::PowFailed);
                }
                proof_token = tok;
            }
        }

        let mut turnstile_token = String::new();
        if ts_req {
            if let Some(dx) = ts_dx {
                // 完整字节码求解优先，失败退回纯 XOR
                // solve() 跑完但没走到收尾时会返回 Some("")，不是 None ——
                // 必须先把空串滤掉，否则 .or_else 不触发，回退逻辑永远走不到。
                turnstile_token = turnstile::solve(&dx, &p)
                    .filter(|s| !s.is_empty())
                    .or_else(|| turnstile::xor_only(&dx, &p))
                    .unwrap_or_default();
                if turnstile_token.is_empty() {
                    warn!("turnstile solve produced empty token");
                }
            }
        }

        let url = format!("{base}/backend-api/sentinel/chat-requirements/finalize");
        let mut req = self.http.post(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req
            .json(&json!({
                "prepare_token": prepare_token,
                "proof_token": proof_token,
                "turnstile_token": turnstile_token,
            }))
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &body));
        }
        let v: Value = serde_json::from_str(&body)?;
        let sentinel_token = v
            .get("token")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        if sentinel_token.is_empty() {
            return Err(CoreError::Msg(format!(
                "sentinel finalize returned no token: {body}"
            )));
        }

        Ok(Sentinel {
            token: sentinel_token,
            proof_token,
            turnstile_token,
            persona: v
                .get("persona")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        })
    }

    // ------------------------------------------------------------- prepare

    /// 换 conduit_token（60 秒有效，必须紧接着用）。
    pub async fn prepare_conduit(
        &self,
        token: &str,
        account_id: Option<&str>,
        sentinel: &Sentinel,
        model: &str,
        trace_id: &str,
        parent_message_id: &str,
        conversation_id: Option<&str>,
    ) -> Result<String> {
        let base = self.base_url();
        let url = format!("{base}/backend-api/f/conversation/prepare");

        let mut body = json!({
            "client_prepare_state": "sent",
            "action": "next",
            "model": model,
            "parent_message_id": parent_message_id,
            "timezone": "Asia/Shanghai",
            "timezone_offset_min": -480,
            "is_do_not_remember": false,
            "local_function_names": ["local.continue_in_work"],
            "client_prepare_dispatch": "debounced",
            "client_prepare_source": "composer_editor_state",
        });
        if let Some(cid) = conversation_id {
            body["conversation_id"] = json!(cid);
            body["client_prepare_dispatch"] = json!("immediate");
            body["client_prepare_source"] = json!("context_change");
        }

        let headers = self.headers_with_sentinel(
            token,
            account_id,
            sentinel,
            trace_id,
            "/f/conversation/prepare",
        );
        let mut req = self.http.post(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.json(&body).send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }
        let v: Value = serde_json::from_str(&text)?;
        Ok(v.get("conduit_token")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string())
    }

    fn headers_with_sentinel(
        &self,
        token: &str,
        account_id: Option<&str>,
        sentinel: &Sentinel,
        trace_id: &str,
        target_path: &str,
    ) -> Vec<(String, String)> {
        let mut h = self.base_headers(token, account_id);
        h.push((
            "openai-sentinel-chat-requirements-token".into(),
            sentinel.token.clone(),
        ));
        if !sentinel.proof_token.is_empty() {
            h.push((
                "openai-sentinel-proof-token".into(),
                sentinel.proof_token.clone(),
            ));
        }
        if !sentinel.turnstile_token.is_empty() {
            h.push((
                "openai-sentinel-turnstile-token".into(),
                sentinel.turnstile_token.clone(),
            ));
        }
        h.push(("X-OAI-Turn-Trace-Id".into(), trace_id.to_string()));
        h.push(("X-OpenAI-Target-Path".into(), target_path.into()));
        h.push(("X-OpenAI-Target-Route".into(), target_path.into()));
        h
    }

    // ---------------------------------------------------------- conversation

    /// 发起一轮对话，返回增量输出流。
    pub async fn stream_turn(
        &self,
        req: TurnRequest,
    ) -> Result<impl Stream<Item = TurnOutput> + Send> {
        let trace_id = if req.trace_id.is_empty() {
            Self::next_trace_id()
        } else {
            req.trace_id.clone()
        };

        let sentinel = self
            .get_sentinel(&req.access_token, req.account_id.as_deref())
            .await?;
        debug!(persona = ?sentinel.persona, "sentinel ready");

        let parent = req
            .parent_message_id
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "client-created-root".to_string());
        let conversation_id = req.conversation_id.clone().filter(|s| !s.is_empty());
        let conduit = self
            .prepare_conduit(
                &req.access_token,
                req.account_id.as_deref(),
                &sentinel,
                &req.model,
                &trace_id,
                &parent,
                conversation_id.as_deref(),
            )
            .await?;
        if conduit.is_empty() {
            warn!("prepare returned empty conduit_token");
        }

        let mut body = json!({
            "turn_attribution": {"turn_trigger": "composer"},
            "action": "next",
            "model": req.model,
            "parent_message_id": parent,
            "timezone": "Asia/Shanghai",
            "timezone_offset_min": -480,
            "is_do_not_remember": false,
            "client_contextual_info": {
                "app_name": "chatgpt.com",
                "app_surface": "codex_browser",
                "has_web_push_capabilities": true,
                "web_push_notification_permission": "default"
            },
            "local_function_names": ["local.continue_in_work"],
            "supported_encodings": ["v1"],
            "genui_state_snapshots": [],
            "client_prepare_state": "success",
            "messages": req.messages,
        });
        if req.history_disabled {
            body["history_and_training_disabled"] = json!(true);
        }
        // 续聊：上游已有历史，带上会话 id 才能接上
        if let Some(cid) = &conversation_id {
            body["conversation_id"] = json!(cid);
        }

        let base = self.base_url();
        let url = format!("{base}/backend-api/f/conversation");
        let mut headers = self.headers_with_sentinel(
            &req.access_token,
            req.account_id.as_deref(),
            &sentinel,
            &trace_id,
            "/f/conversation",
        );
        headers.push(("Accept".into(), "text/event-stream".into()));
        if !conduit.is_empty() {
            headers.push(("X-Conduit-Token".into(), conduit));
        }

        let mut http_req = self.http.post(&url);
        for (k, v) in &headers {
            http_req = http_req.header(k.as_str(), v.as_str());
        }
        let resp = http_req.json(&body).send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await?;
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if !ctype.contains("text/event-stream") {
            let text = resp.text().await?;
            return Err(CoreError::Msg(format!(
                "unexpected content-type `{ctype}`: {}",
                text.chars().take(300).collect::<String>()
            )));
        }

        let stream = async_stream::stream! {
            let mut parser = SseParser::new();
            let mut state = TurnState::new();
            let mut bytes = resp.bytes_stream();
            let mut buf = String::new();
            // 设 WMA_SSE_DUMP=<path> 可把上游原始帧落盘，用于协议排查
            let dump_path = std::env::var("WMA_SSE_DUMP").ok();

            while let Some(chunk) = bytes.next().await {
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => { warn!(error = %e, "upstream stream broken"); break; }
                };
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = buf.find('\n') {
                    let line: String = buf.drain(..=pos).collect();
                    for frame in parser.feed(&line) {
                        if let Some(p) = &dump_path {
                            let _ = std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(p)
                                .and_then(|mut f| {
                                    use std::io::Write;
                                    writeln!(f, "--- event={:?}\n{}", frame.event, frame.data)
                                });
                        }
                        for out in state.feed_payload(&frame.data) {
                            yield out;
                        }
                    }
                }
            }
            for frame in parser.flush() {
                for out in state.feed_payload(&frame.data) {
                    yield out;
                }
            }
            if !state.done {
                yield TurnOutput::Done;
            }
        };

        Ok(stream)
    }

    /// 单次请求编号（日志用）。
    pub fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    /// 下载一张上游生成的图片（两步：换 download_url → 带凭据取二进制）。
    pub async fn fetch_image(
        &self,
        credential: &str,
        account_id: Option<&str>,
        file_id: &str,
        conversation_id: Option<&str>,
    ) -> Result<(Vec<u8>, String)> {
        let base = self.base_url();
        let mut url = format!("{base}/backend-api/files/download/{file_id}");
        let mut query = vec![
            "download_intent=false".to_string(),
            "inline=true".to_string(),
        ];
        if let Some(cid) = conversation_id {
            if !cid.is_empty() {
                query.push(format!("conversation_id={cid}"));
            }
        }
        url.push('?');
        url.push_str(&query.join("&"));

        // 图片请求不带 content-type
        let headers: Vec<(String, String)> = self
            .base_headers(credential, account_id)
            .into_iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
            .collect();

        let mut req = self.http.get(&url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.send().await?;
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            return Err(CoreError::from_upstream(status.as_u16(), &text));
        }
        let v: Value = serde_json::from_str(&text)?;
        let download_url = v
            .get("download_url")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        if download_url.is_empty() {
            return Err(CoreError::Msg(format!("no download_url in: {text}")));
        }

        let mut req = self.http.get(&download_url);
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let t = resp.text().await.unwrap_or_default();
            return Err(CoreError::from_upstream(status.as_u16(), &t));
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

    /// 发送一轮并聚合为完整文本（非流式路径）。
    pub async fn complete(
        &self,
        req: TurnRequest,
    ) -> Result<(String, Option<String>, Option<String>)> {
        let stream = self.stream_turn(req).await?;
        futures::pin_mut!(stream);
        let mut text = String::new();
        let mut model = None;
        let mut conv = None;
        while let Some(item) = stream.next().await {
            match item {
                TurnOutput::Text(s) => text.push_str(&s),
                TurnOutput::ModelSlug(s) => model = Some(s),
                TurnOutput::ConversationId(s) => conv = Some(s),
                TurnOutput::Done => break,
                _ => {}
            }
        }
        Ok((text, model, conv))
    }
}

/// 从 HTML 里取属性值。
fn extract_attr(html: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let i = html.find(&needle)?;
    let rest = &html[i + needle.len()..];
    let j = rest.find('"')?;
    Some(rest[..j].to_string())
}

/// 取第一个带绝对地址的 `<script src=...>`。
fn extract_script_src(html: &str) -> Option<String> {
    let mut from = 0usize;
    while let Some(i) = html[from..].find("<script") {
        let start = from + i;
        let end = html[start..].find('>').map(|e| start + e)?;
        let tag = &html[start..=end];
        if let Some(pos) = tag.find("src=\"") {
            let rest = &tag[pos + 5..];
            if let Some(j) = rest.find('"') {
                let src = rest[..j].to_string();
                if src.starts_with("http") {
                    return Some(src);
                }
            }
        }
        from = end + 1;
        if from >= html.len() {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_data_build() {
        let html = r#"<html data-build="abc123"><script src="https://x/y.js"></script>"#;
        assert_eq!(extract_attr(html, "data-build").as_deref(), Some("abc123"));
        assert_eq!(extract_script_src(html).as_deref(), Some("https://x/y.js"));
    }
}
