//! 数据面：`POST /v1/chat/completions`、`GET /v1/models`。

use std::convert::Infallible;
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bytes::Bytes;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use tracing::{info, warn};
use uuid::Uuid;

use wma_core::{Converter, TurnOutput, TurnRequest};
use wma_store::{Account, AccountRepo, LogRepo, RequestLog};

use crate::routes::{bearer, error_response};
use crate::state::AppState;
use crate::tokens;

#[derive(Debug, Deserialize)]
pub struct ChatRequest {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub messages: Vec<Value>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub max_tokens: Option<u64>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub user: Option<String>,
    /// 续聊：上一轮返回的会话 id
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// 续聊：上一轮返回的 assistant 消息 id；不传则从本地缓存补
    #[serde(default)]
    pub parent_message_id: Option<String>,
    /// 是否不写入上游历史（默认 true）
    #[serde(default)]
    pub history_disabled: Option<bool>,
}

/// 一次回合的身份上下文（选号结果 + 上游凭据）。
struct TurnCtx {
    /// 本地账号主键（写日志用）
    account_pk: Option<i64>,
    /// 上游 ChatGPT account id
    chatgpt_account_id: Option<String>,
    /// 上游凭据（图片取回时要用）
    credential: String,
}

/// 鉴权结果。
enum Authed {
    /// 调用方传的是本服务的 api_key，服务端从账号池挑号
    Pooled,
    /// Bearer 即上游凭据（可带 `,account_id`）
    Pooledless {
        credential: String,
        account_id: Option<String>,
    },
}

fn resolve_auth(app: &AppState, headers: &HeaderMap) -> Result<Authed, Response> {
    let key = bearer(headers);
    let keys = &app.config.server.api_keys;

    if !keys.is_empty() {
        match key {
            Some(k) if keys.contains(&k) => Ok(Authed::Pooled),
            _ => Err(error_response(StatusCode::UNAUTHORIZED, "invalid api key")),
        }
    } else {
        match key {
            Some(t) if !t.is_empty() => {
                let mut parts = t.splitn(2, ',');
                let credential = parts.next().unwrap_or("").to_string();
                let account_id = parts
                    .next()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                Ok(Authed::Pooledless {
                    credential,
                    account_id,
                })
            }
            _ => Err(error_response(
                StatusCode::UNAUTHORIZED,
                "missing Authorization bearer token",
            )),
        }
    }
}

fn pick_account(app: &AppState) -> Result<Account, Response> {
    let now = chrono::Utc::now().timestamp();
    let picked = app
        .store
        .with(|c| AccountRepo::new(c).pick(now))
        .map_err(|e| error_response(StatusCode::INTERNAL_SERVER_ERROR, &format!("store: {e}")))?;
    match picked {
        Some(a) => Ok(a),
        None => Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "no available account in pool",
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn write_log(
    app: &AppState,
    trace_id: &str,
    model_req: &str,
    model_up: &str,
    account_id: Option<&str>,
    stream: bool,
    started: Instant,
    http_status: i64,
    error: Option<String>,
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
) {
    let rec = RequestLog {
        id: 0,
        trace_id: trace_id.to_string(),
        ts: chrono::Utc::now().timestamp(),
        model_request: Some(model_req.to_string()),
        model_upstream: Some(model_up.to_string()),
        account_id: account_id.map(|s| s.to_string()),
        stream,
        http_status: Some(http_status),
        upstream_status: None,
        duration_ms: Some(started.elapsed().as_millis() as i64),
        prompt_tokens,
        completion_tokens,
        error,
    };
    if let Err(e) = app.store.with(|c| LogRepo::new(c).insert(&rec)) {
        warn!("write request log failed: {e}");
    }
}

pub async fn models(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = resolve_auth(&app, &headers) {
        return r;
    }
    let list: Vec<Value> = app
        .config
        .exposed_models()
        .into_iter()
        .map(|id| {
            json!({
                "id": id,
                "object": "model",
                "created": 1735689600,
                "owned_by": "webmodelapi"
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": list })).into_response()
}

pub async fn chat_completions(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ChatRequest>,
) -> Response {
    let trace_id = Uuid::new_v4().to_string();
    let started = Instant::now();

    let authed = match resolve_auth(&app, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if req.messages.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "`messages` must not be empty");
    }

    // 请求体 > 运行时设置 > 默认值（运行时设置存在 SQLite，改完立即生效）
    let requested_model = crate::settings::default_model(&app.store, req.model.as_deref());
    let upstream_model = app.config.map_model(&requested_model);
    let want_stream = req.stream;

    // ---- 续聊上下文 ----
    let conversation_id = req
        .conversation_id
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let parent_message_id = req
        .parent_message_id
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            conversation_id
                .as_ref()
                .and_then(|cid| app.conversations.parent_of(cid))
        });
    // 上游已有历史时只发本轮最后一条，否则会重复灌入
    let turn_msgs: Vec<Value> = if conversation_id.is_some() {
        req.messages.last().cloned().into_iter().collect()
    } else {
        req.messages.clone()
    };
    // 是否写入上游历史（= 网页端能不能看到这轮对话）
    let history_disabled = crate::settings::history_disabled(&app.store, req.history_disabled);

    let direct = match &authed {
        Authed::Pooledless {
            credential,
            account_id,
        } => Some((credential.clone(), account_id.clone())),
        Authed::Pooled => None,
    };

    let attempts = app.config.upstream.retry_times.max(1) as usize;
    let mut last: Option<(u16, String)> = None;

    for attempt in 0..attempts {
        // ---- 选号 ----
        let (credential, account_id, acc_pk) = match &direct {
            Some((c, a)) => (c.clone(), a.clone(), None),
            None => match pick_account(&app) {
                Ok(a) => (a.token.clone(), a.chatgpt_account_id.clone(), Some(a.id)),
                Err(r) => return r,
            },
        };

        // ---- 消息转换（含图片上传）----
        let converter = Converter::new(&app.client, &credential, account_id.clone());
        let upstream_messages = match converter.convert(&turn_msgs).await {
            Ok(m) => m,
            Err(e) => {
                warn!(trace = %trace_id, attempt, error = %e, "convert failed");
                last = Some((e.status(), e.to_string()));
                continue;
            }
        };

        let turn = TurnRequest {
            access_token: credential.clone(),
            account_id: account_id.clone(),
            model: upstream_model.clone(),
            messages: upstream_messages,
            history_disabled,
            trace_id: trace_id.clone(),
            conversation_id: conversation_id.clone(),
            parent_message_id: parent_message_id.clone(),
        };

        let ctx = TurnCtx {
            account_pk: acc_pk,
            chatgpt_account_id: account_id.clone(),
            credential: credential.clone(),
        };

        match app.client.stream_turn(turn).await {
            Ok(s) => {
                if let Some(id) = acc_pk {
                    let _ = app
                        .store
                        .with(|c| AccountRepo::new(c).touch(id, chrono::Utc::now().timestamp()));
                }
                info!(
                    trace = %trace_id,
                    model = %requested_model,
                    upstream = %upstream_model,
                    attempt,
                    stream = want_stream,
                    conversation = ?conversation_id,
                    "turn accepted"
                );
                if want_stream {
                    return sse_response(app.clone(), s, &trace_id, &requested_model, &ctx, started);
                }
                return json_response(app.clone(), s, &trace_id, &requested_model, &req, &ctx, started)
                    .await;
            }
            Err(e) => {
                warn!(trace = %trace_id, attempt, error = %e, "turn failed");
                let msg = e.to_string();
                if let Some(id) = acc_pk {
                    let _ = app.store.with(|c| {
                        let repo = AccountRepo::new(c);
                        if e.is_auth_failure() {
                            repo.mark_error(id, &msg)
                        } else {
                            repo.mark_fail(
                                id,
                                &msg,
                                app.config.limits.cooldown_after_failures,
                                app.config.limits.cooldown_secs,
                            )
                        }
                    });
                }
                last = Some((e.status(), msg));
                if !e.retryable() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(
                    400 * (attempt as u64 + 1),
                ))
                .await;
            }
        }
    }

    let (status, msg) = last.unwrap_or((500, "unknown failure".to_string()));
    write_log(
        &app,
        &trace_id,
        &requested_model,
        &upstream_model,
        None,
        want_stream,
        started,
        status as i64,
        Some(msg.clone()),
        None,
        None,
    );
    error_response(
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        &msg,
    )
}

fn chunk_id() -> String {
    let u = Uuid::new_v4().simple().to_string();
    format!("chatcmpl-{}", &u[..29])
}

fn sse_response(
    app: AppState,
    stream: impl futures::Stream<Item = TurnOutput> + Send + 'static,
    trace_id: &str,
    model: &str,
    ctx: &TurnCtx,
    started: Instant,
) -> Response {
    let id = chunk_id();
    let created = chrono::Utc::now().timestamp();
    let trace = trace_id.to_string();
    let model_owned = model.to_string();
    let account = ctx.account_pk.map(|i| i.to_string());
    let credential = ctx.credential.clone();
    let chat_account = ctx.chatgpt_account_id.clone();

    let body = async_stream::stream! {
        let mut stream = Box::pin(stream);
        let mut conv: Option<String> = None;

        let initial = json!({
            "id": id, "object": "chat.completion.chunk", "created": created,
            "model": model_owned,
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": ""},
                         "logprobs": null, "finish_reason": null}]
        });
        yield Ok::<Bytes, Infallible>(Bytes::from(format!("data: {initial}\n\n")));

        let mut finish: Option<String> = None;
        let mut slug: Option<String> = None;
        let mut last_msg: Option<String> = None;
        let mut completion_tokens: i64 = 0;
        let mut image_count: i64 = 0;

        while let Some(out) = stream.next().await {
            match out {
                TurnOutput::Text(s) => {
                    if s.is_empty() { continue; }
                    completion_tokens += tokens::estimate(&s) as i64;
                    let line = {
                        let mut chunk = json!({
                            "id": id, "object": "chat.completion.chunk", "created": created,
                            "model": model_owned,
                            "choices": [{"index": 0, "delta": {"content": s},
                                         "logprobs": null, "finish_reason": null}]
                        });
                        if let Some(c) = &conv { chunk["conversation_id"] = json!(c); }
                        if let Some(m) = &last_msg { chunk["parent_message_id"] = json!(m); }
                        format!("data: {chunk}\n\n")
                    };
                    yield Ok(Bytes::from(line));
                }
                TurnOutput::Image { file_id, conversation_id } => {
                    let cid = conversation_id.or_else(|| conv.clone());
                    let token = app.images.register(
                        &file_id,
                        &credential,
                        chat_account.as_deref(),
                        cid.as_deref(),
                    );
                    if cid.is_some() && conv.is_none() {
                        conv = cid.clone();
                    }
                    image_count += 1;
                    let md = format!("\n\n![image](/v1/images/{token})\n\n");
                    completion_tokens += tokens::estimate(&md) as i64;
                    let line = {
                        let mut chunk = json!({
                            "id": id, "object": "chat.completion.chunk", "created": created,
                            "model": model_owned,
                            "choices": [{"index": 0, "delta": {"content": md},
                                         "logprobs": null, "finish_reason": null}]
                        });
                        if let Some(c) = &conv { chunk["conversation_id"] = json!(c); }
                        if let Some(m) = &last_msg { chunk["parent_message_id"] = json!(m); }
                        format!("data: {chunk}\n\n")
                    };
                    yield Ok(Bytes::from(line));
                }
                TurnOutput::MessageId(mid) => {
                    last_msg = Some(mid);
                    if let Some(cid) = conv.clone() {
                        if let Some(m) = last_msg.clone() {
                            app.conversations.put(&cid, &m);
                        }
                    }
                }
                TurnOutput::Finish(f) => finish = Some(f),
                TurnOutput::ConversationId(c) => {
                    conv = Some(c);
                }
                TurnOutput::ModelSlug(s) => slug = Some(s),
                TurnOutput::Done => break,
                TurnOutput::Skip => {}
            }
        }

        let fr = finish.unwrap_or_else(|| "stop".into());
        let last_chunk = json!({
            "id": id, "object": "chat.completion.chunk", "created": created,
            "model": model_owned,
            "choices": [{"index": 0, "delta": {}, "logprobs": null, "finish_reason": fr}]
        });
        yield Ok(Bytes::from(format!("data: {last_chunk}\n\n")));
        yield Ok(Bytes::from("data: [DONE]\n\n"));

        // 收尾时再补一次会话缓存（文本流可能先于 MessageId 结束）
        if let (Some(cid), Some(mid)) = (conv.clone(), last_msg.clone()) {
            app.conversations.put(&cid, &mid);
        }

        let status = if completion_tokens > 0 { 200 } else { 502 };
        write_log(
            &app,
            &trace,
            &model_owned,
            slug.as_deref().unwrap_or(&model_owned),
            account.as_deref(),
            true,
            started,
            status,
            if completion_tokens > 0 { None } else { Some("empty completion".into()) },
            None,
            Some(completion_tokens),
        );
        tracing::info!(
            trace = %trace,
            conversation_id = ?conv,
            parent_message_id = ?last_msg,
            model_slug = ?slug,
            images = image_count,
            ms = started.elapsed().as_millis() as u64,
            completion_tokens,
            "stream finished"
        );
    };

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream; charset=utf-8")
        .header("cache-control", "no-cache")
        .header("connection", "keep-alive")
        .header("x-request-id", trace_id)
        .body(Body::from_stream(body))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "build sse failed"))
}

async fn json_response(
    app: AppState,
    stream: impl futures::Stream<Item = TurnOutput> + Send + 'static,
    trace_id: &str,
    model: &str,
    req: &ChatRequest,
    ctx: &TurnCtx,
    started: Instant,
) -> Response {
    let id = chunk_id();
    let created = chrono::Utc::now().timestamp();
    let account_str = ctx.account_pk.map(|i| i.to_string());

    let mut content = String::new();
    let mut finish: Option<String> = None;
    let mut slug: Option<String> = None;
    let mut conv: Option<String> = None;
    let mut last_msg: Option<String> = None;
    let mut image_count: i64 = 0;
    let mut stream = Box::pin(stream);

    while let Some(out) = stream.next().await {
        match out {
            TurnOutput::Text(s) => content.push_str(&s),
            TurnOutput::Image {
                file_id,
                conversation_id,
            } => {
                let cid = conversation_id.or_else(|| conv.clone());
                let token = app.images.register(
                    &file_id,
                    &ctx.credential,
                    ctx.chatgpt_account_id.as_deref(),
                    cid.as_deref(),
                );
                if conv.is_none() {
                    conv = cid;
                }
                image_count += 1;
                content.push_str(&format!("\n\n![image](/v1/images/{token})\n\n"));
            }
            TurnOutput::MessageId(m) => last_msg = Some(m),
            TurnOutput::Finish(f) => finish = Some(f),
            TurnOutput::ModelSlug(s) => slug = Some(s),
            TurnOutput::ConversationId(c) => conv = Some(c),
            TurnOutput::Done => break,
            TurnOutput::Skip => {}
        }
    }

    if let (Some(cid), Some(mid)) = (conv.as_ref(), last_msg.as_ref()) {
        app.conversations.put(cid, mid);
    }

    if content.is_empty() {
        write_log(&app, trace_id, model, model, account_str.as_deref(), false, started,
                  502, Some("empty completion".into()), None, None);
        return error_response(StatusCode::BAD_GATEWAY, "upstream returned empty completion");
    }

    let prompt_tokens = tokens::estimate_messages(&req.messages) as i64;
    let completion_tokens = tokens::estimate(&content) as i64;
    let fr = finish.unwrap_or_else(|| "stop".into());
    let response_model = slug.clone().unwrap_or_else(|| model.to_string());

    write_log(&app, trace_id, model, &response_model, account_str.as_deref(), false, started,
              200, None, Some(prompt_tokens), Some(completion_tokens));

    let mut body = json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": response_model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "logprobs": null,
            "finish_reason": fr
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens
        }
    });

    // 续聊回传：客户端下一轮把这两个字段原样带回来即可
    if let Some(c) = &conv {
        body["conversation_id"] = json!(c);
    }
    if let Some(m) = &last_msg {
        body["parent_message_id"] = json!(m);
    }

    tracing::info!(
        trace = %trace_id,
        conversation_id = ?conv,
        parent_message_id = ?last_msg,
        images = image_count,
        "json completion finished"
    );

    (StatusCode::OK, Json(body)).into_response()
}
