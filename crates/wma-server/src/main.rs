//! 独立运行入口（开发 / 无桌面壳时用；Tauri 壳直接调 `wma_server::build_router`）。

use std::path::PathBuf;

use wma_server::{build_router, init, load_config, tracing_init};

#[tokio::main]
async fn main() {
    // 不传路径时由 load_config 自己逐级向上找 config.toml
    let hint: Option<PathBuf> = std::env::var("WMA_CONFIG").ok().map(PathBuf::from);

    match load_config(hint.as_deref()) {
        Ok((path, cfg)) => {
            tracing_init::init(&cfg.logging);
            tracing::info!(config = %path.display(), "logging ready");
        }
        Err(e) => {
            let _ = tracing_subscriber::fmt().with_target(false).try_init();
            tracing::error!("config load failed ({e}), using stdout logging");
        }
    }

    let state = match init(hint.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("init failed: {e}");
            std::process::exit(1);
        }
    };

    let bind = state.config.server.bind.clone();
    let router = build_router(state);

    tracing::info!(%bind, "WebModelApi listening");
    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("bind {bind} failed: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = axum::serve(listener, router).await {
        tracing::error!("server error: {e}");
        std::process::exit(1);
    }
}
