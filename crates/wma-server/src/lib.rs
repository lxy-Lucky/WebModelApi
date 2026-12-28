//! wma-server —— Axum 数据面 + 控制面。

pub mod images;
pub mod routes;
pub mod settings;
pub mod state;
pub mod tokens;
pub mod tracing_init;

use axum::{
    http::{header, HeaderValue, Method},
    routing::{delete, get, post, put},
    Router,
};
use tower_http::cors::CorsLayer;

use wma_core::{AppConfig, ChatClient, CoreError};
use wma_store::Store;

pub use state::AppState;

/// 组装路由。
pub fn build_router(app: AppState) -> Router {
    let prefix = app.config.server.api_prefix.trim_matches('/');
    let p = |path: &str| {
        if prefix.is_empty() {
            path.to_string()
        } else {
            format!("/{prefix}{path}")
        }
    };

    let origins = &app.config.server.cors_origins;
    let cors = if origins.iter().any(|o| o == "*") {
        CorsLayer::very_permissive()
    } else {
        let list: Vec<HeaderValue> = origins.iter().filter_map(|o| o.parse().ok()).collect();
        CorsLayer::new()
            .allow_origin(list)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
    };

    Router::new()
        .route(&p("/v1/chat/completions"), post(routes::v1::chat_completions))
        .route(&p("/v1/models"), get(routes::v1::models))
        .route(&p("/v1/images/{token}"), get(images::serve))
        .route(&p("/admin/overview"), get(routes::admin::overview))
        .route(&p("/admin/accounts"), get(routes::admin::list_accounts))
        .route(&p("/admin/accounts"), post(routes::admin::add_accounts))
        .route(&p("/admin/accounts"), delete(routes::admin::clear_accounts))
        .route(&p("/admin/accounts/{id}"), delete(routes::admin::delete_account))
        .route(&p("/admin/accounts/{id}"), put(routes::admin::update_account))
        .route(
            &p("/admin/accounts/{id}/clear-cooldown"),
            post(routes::admin::clear_cooldown),
        )
        .route(&p("/admin/logs"), get(routes::admin::list_logs))
        .route(&p("/admin/logs"), delete(routes::admin::clear_logs))
        .route(&p("/admin/settings"), get(routes::admin::get_settings))
        .route(&p("/admin/settings"), put(routes::admin::put_settings))
        .route(&p("/admin/settings/template"), get(routes::admin::settings_template))
        .layer(cors)
        .with_state(app)
}

/// 用户数据目录（配置兜底、Program Files 下的可写落点）。
pub fn app_data_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"));
    base.unwrap_or_else(std::env::temp_dir).join("WebModelApi")
}

/// 找不到配置时写进用户目录的默认配置。
const DEFAULT_CONFIG: &str = r#"# WebModelApi 默认配置（首次运行自动生成）
# 位置：%APPDATA%\WebModelApi\config.toml

[server]
bind = "127.0.0.1:5005"
api_prefix = ""
cors_origins = ["*"]

[upstream]
base_url = "https://chatgpt.com"
proxy = ""
user_agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36"
timeout_secs = 60
retry_times = 3

[models]
[models.map]
"auto" = "auto"

[logging]
dir = "logs"
keep_days = 14
console_level = "info"
file_level = "debug"

[storage]
db_path = "data/webmodelapi.db"

[limits]
min_interval_secs = 3
cooldown_after_failures = 3
cooldown_secs = 300
"#;

/// 逐级向上找 `config.toml`。
///
/// 查找顺序：
/// 1. 显式传入的 `WMA_CONFIG`
/// 2. 当前工作目录及其上级（`cargo run` / `tauri dev` 的 cwd 是 `src-tauri/`）
/// 3. 可执行文件目录及其上级（**安装版**的 `config.toml` 随包放在这里）
/// 4. `%APPDATA%\WebModelApi\config.toml`
///
/// 全都找不到时，在用户目录生成一份默认配置再返回，避免"窗口开了但服务没起"。
pub fn find_config(hint: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let hint = hint.unwrap_or_else(|| std::path::Path::new("config.toml"));

    // 1. 显式路径
    if hint.is_absolute() || hint.exists() {
        if hint.is_file() {
            return Some(hint.to_path_buf());
        }
    }

    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.to_path_buf());
        }
    }
    roots.push(app_data_dir());

    // 2/3/4. 相对路径拼到各根上
    if hint.is_relative() {
        for root in &roots {
            let p = root.join(hint);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // 逐级向上
    for root in &roots {
        let mut cur = root.clone();
        for _ in 0..8 {
            let p = cur.join("config.toml");
            if p.is_file() {
                return Some(p);
            }
            if !cur.pop() {
                break;
            }
        }
    }

    // 5. 兜底：在用户目录生成默认配置
    let dir = app_data_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        let p = dir.join("config.toml");
        if !p.exists() && std::fs::write(&p, DEFAULT_CONFIG).is_ok() {
            tracing::warn!(path = %p.display(), "config.toml missing, wrote default");
            return Some(p);
        }
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 相对路径的落点：优先挂在基准目录下，**不可写时回退到用户目录**
/// （安装版的基准通常是 `Program Files`，非提权进程写不进去）。
fn resolve_path(base: &std::path::Path, rel: &str) -> String {
    let candidate = base.join(rel);
    let parent = candidate.parent().unwrap_or(base);
    if std::fs::create_dir_all(parent).is_ok() {
        candidate.to_string_lossy().into_owned()
    } else {
        let fallback = app_data_dir().join(rel);
        if let Some(p) = fallback.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        tracing::warn!(
            target = %candidate.display(),
            fallback = %fallback.display(),
            "base dir not writable, using user data dir"
        );
        fallback.to_string_lossy().into_owned()
    }
}

/// 找到并加载配置，并把相对的存储 / 日志路径解析成可写位置。
pub fn load_config(
    hint: Option<&std::path::Path>,
) -> Result<(std::path::PathBuf, AppConfig), InitError> {
    let path = find_config(hint).ok_or_else(|| {
        InitError(format!(
            "config.toml not found (cwd={:?}, exe={:?}, appdata={:?})",
            std::env::current_dir().ok(),
            std::env::current_exe().ok(),
            app_data_dir()
        ))
    })?;

    let mut config = AppConfig::load(&path).map_err(|e| InitError(e.to_string()))?;
    let base = path.parent().unwrap_or_else(|| std::path::Path::new("."));

    if !std::path::Path::new(&config.storage.db_path).is_absolute() {
        config.storage.db_path = resolve_path(base, &config.storage.db_path);
    }
    if !std::path::Path::new(&config.logging.dir).is_absolute() {
        config.logging.dir = resolve_path(base, &config.logging.dir);
    }
    Ok((path, config))
}

/// 初始化配置 / 存储 / 上游客户端，返回共享状态。
pub fn init(hint: Option<&std::path::Path>) -> Result<AppState, InitError> {
    let (path, config) = load_config(hint)?;
    let store = Store::open(&config.storage.db_path).map_err(|e| InitError(e.to_string()))?;
    let client = ChatClient::new(config.upstream.clone()).map_err(|e| InitError(e.to_string()))?;

    tracing::info!(config = %path.display(), "config loaded");

    Ok(AppState::new(config, store, client))
}

#[derive(Debug)]
pub struct InitError(pub String);

impl std::fmt::Display for InitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for InitError {}

impl From<CoreError> for InitError {
    fn from(e: CoreError) -> Self {
        InitError(e.to_string())
    }
}
