//! tracing 初始化：控制台 + 滚动文件，带 trace_id。

use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    fmt,
    layer::{SubscriberExt, Layer},
    util::SubscriberInitExt,
    EnvFilter,
};

use wma_core::LoggingConfig;

pub fn init(cfg: &LoggingConfig) {
    let dir = std::path::Path::new(&cfg.dir);
    if let Some(p) = dir.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::create_dir_all(dir);

    let file_appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("wma")
        .filename_suffix("log")
        .max_log_files(cfg.keep_days)
        .build(dir)
        .unwrap_or_else(|_| {
            // 目录不可写时退回 stdout，保证服务仍能起来
            RollingFileAppender::new(Rotation::NEVER, dir, "wma.log")
        });

    let console_level = cfg.console_level.clone();
    let file_level = cfg.file_level.clone();

    let console_layer = fmt::layer()
        .with_writer(std::io::stdout)
        .with_ansi(true)
        .with_target(false)
        .with_filter(EnvFilter::new(format!(
            "info,wma_server={console_level},wma_core={console_level}"
        )));

    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_writer(file_appender)
        .with_filter(EnvFilter::new(format!(
            "trace,hyper=warn,reqwest=warn,rumqttc=warn,{file_level}"
        )));

    tracing_subscriber::registry()
        .with(console_layer)
        .with(file_layer)
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
}
