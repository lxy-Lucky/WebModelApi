//! 控制面接口：账号池、请求日志、设置。
//! 给 Tauri 前端调用；鉴权走 `admin_key`（留空则依赖仅监听本机）。

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

use wma_store::{AccountRepo, LogRepo, SettingsRepo};

use crate::routes::error_response;
use crate::state::AppState;

fn guard(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let expected = &app.config.server.admin_key;
    if expected.is_empty() {
        return Ok(());
    }
    let got = headers
        .get("x-admin-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if got == expected {
        Ok(())
    } else {
        Err(error_response(StatusCode::UNAUTHORIZED, "invalid admin key"))
    }
}

// ---------------------------------------------------------------- 账号

pub async fn list_accounts(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| AccountRepo::new(c).list()) {
        Ok(list) => {
            let data: Vec<_> = list
                .iter()
                .map(|a| {
                    json!({
                        "id": a.id,
                        "label": a.label,
                        "token_kind": a.token_kind,
                        "chatgpt_account_id": a.chatgpt_account_id,
                        "status": a.status.as_str(),
                        "plan_type": a.plan_type,
                        "fail_count": a.fail_count,
                        "last_used_at": a.last_used_at,
                        "cooldown_until": a.cooldown_until,
                        "last_error": a.last_error,
                        "created_at": a.created_at,
                        "updated_at": a.updated_at,
                    })
                })
                .collect();
            Json(json!({ "accounts": data })).into_response()
        }
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct AddAccounts {
    pub text: String,
}

pub async fn add_accounts(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AddAccounts>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| AccountRepo::new(c).import_lines(&body.text)) {
        Ok(n) => Json(json!({ "status": "success", "imported": n })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub async fn delete_account(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| AccountRepo::new(c).remove(id)) {
        Ok(_) => Json(json!({ "status": "success" })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// 改账号备注名（表格里直接编辑，用来分辨是哪个号）。
#[derive(Deserialize)]
pub struct UpdateAccount {
    pub label: Option<String>,
}

pub async fn update_account(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<UpdateAccount>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    let res = app.store.with(|c| AccountRepo::new(c).set_label(id, body.label.as_deref()));
    match res {
        Ok(_) => Json(json!({ "status": "success" })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// 可下载的运行时设置 JSON 模板（前端「下载模板」按钮拉这个）。
pub async fn settings_template(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    // 模板本身来自 settings 模块，前端拿到的和后端实际读取的键永远一致
    let body = crate::settings::template();
    Response::builder()
        .status(StatusCode::OK)
        .header(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )
        .header(
            axum::http::header::CONTENT_DISPOSITION,
            "attachment; filename=\"webmodelapi-settings.json\"",
        )
        .body(axum::body::Body::from(body.to_string()))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "build template failed"))
}

pub async fn clear_cooldown(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| AccountRepo::new(c).clear_cooldown(id)) {
        Ok(_) => Json(json!({ "status": "success" })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub async fn clear_accounts(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| AccountRepo::new(c).clear_all()) {
        Ok(n) => Json(json!({ "status": "success", "deleted": n })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

// ---------------------------------------------------------------- 日志

#[derive(Deserialize)]
pub struct LogQuery {
    pub limit: Option<i64>,
}

pub async fn list_logs(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<LogQuery>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    let limit = q.limit.unwrap_or(100).clamp(1, 1000);
    match app.store.with(|c| LogRepo::new(c).recent(limit)) {
        Ok(rows) => Json(json!({ "logs": rows })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub async fn clear_logs(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| LogRepo::new(c).clear()) {
        Ok(n) => Json(json!({ "status": "success", "deleted": n })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

// ---------------------------------------------------------------- 设置 / 概览

pub async fn get_settings(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    match app.store.with(|c| SettingsRepo::new(c).all()) {
        Ok(v) => Json(json!({ "settings": v })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
pub struct PutSettings {
    pub values: HashMap<String, serde_json::Value>,
}

pub async fn put_settings(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PutSettings>,
) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    let res = app.store.with(|c| {
        let repo = SettingsRepo::new(c);
        for (k, v) in &body.values {
            repo.set(k, v)?;
        }
        Ok::<(), wma_store::StoreError>(())
    });
    match res {
        Ok(_) => Json(json!({ "status": "success" })).into_response(),
        Err(e) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

pub async fn overview(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = guard(&app, &headers) {
        return r;
    }
    let active = app
        .store
        .with(|c| AccountRepo::new(c).count_active())
        .unwrap_or(0);
    let total = app
        .store
        .with(|c| AccountRepo::new(c).list())
        .map(|v| v.len())
        .unwrap_or(0);
    let logs = app
        .store
        .with(|c| LogRepo::new(c).count())
        .unwrap_or(0);

    let proxy = if app.config.upstream.proxy.is_empty() {
        serde_json::Value::Null
    } else {
        json!(app.config.upstream.proxy)
    };

    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "bind": app.config.server.bind,
        "upstream": app.config.upstream.base_url,
        "proxy": proxy,
        "accounts_active": active,
        "accounts_total": total,
        "logs_total": logs,
        "models": app.config.exposed_models(),
        "device_id": app.client.device().device_id,
    }))
    .into_response()
}
