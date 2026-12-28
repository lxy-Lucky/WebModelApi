//! 配置定义。自定义那部分是 TOML（config.toml），这里只负责类型与加载。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub upstream: UpstreamConfig,
    pub models: ModelsConfig,
    pub logging: LoggingConfig,
    pub storage: StorageConfig,
    pub limits: LimitsConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default)]
    pub api_prefix: String,
    #[serde(default = "default_origins")]
    pub cors_origins: Vec<String>,
    /// 调用方密钥。非空时请求必须携带其中之一，服务端从账号池挑号；
    /// 为空时 Bearer 直接当作上游 token 使用。
    #[serde(default)]
    pub api_keys: Vec<String>,
    /// 控制面（账号 / 日志 / 设置）密钥。留空则只允许本机访问。
    #[serde(default)]
    pub admin_key: String,
}

fn default_bind() -> String {
    "127.0.0.1:3897".into()
}
fn default_origins() -> Vec<String> {
    vec!["*".into()]
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpstreamConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default)]
    pub proxy: String,
    #[serde(default = "default_ua")]
    pub user_agent: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_retry")]
    pub retry_times: u32,
}

fn default_base_url() -> String {
    "https://chatgpt.com".into()
}
fn default_ua() -> String {
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/157.0.0.0 Safari/537.36".into()
}
fn default_timeout() -> u64 {
    60
}
fn default_retry() -> u32 {
    3
}

impl UpstreamConfig {
    /// 支持逗号分隔的多 base_url，随机取一个。
    pub fn base_url(&self) -> &str {
        let list: Vec<&str> = self
            .base_url
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if list.is_empty() {
            return "https://chatgpt.com";
        }
        if list.len() == 1 {
            return list[0];
        }
        let idx = rand::random::<usize>() % list.len();
        list[idx]
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelsConfig {
    /// 对外模型名 -> 上游 slug
    #[serde(default, rename = "map")]
    pub map: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingConfig {
    #[serde(default = "default_log_dir")]
    pub dir: String,
    #[serde(default = "default_keep_days")]
    pub keep_days: usize,
    #[serde(default = "default_console_level")]
    pub console_level: String,
    #[serde(default = "default_file_level")]
    pub file_level: String,
}
fn default_log_dir() -> String {
    "logs".into()
}
fn default_keep_days() -> usize {
    14
}
fn default_console_level() -> String {
    "info".into()
}
fn default_file_level() -> String {
    "debug".into()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StorageConfig {
    #[serde(default = "default_db_path")]
    pub db_path: String,
}
fn default_db_path() -> String {
    "data/webmodelapi.db".into()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LimitsConfig {
    #[serde(default = "default_interval")]
    pub min_interval_secs: u64,
    #[serde(default = "default_cooldown_after")]
    pub cooldown_after_failures: i64,
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: i64,
}
fn default_interval() -> u64 {
    3
}
fn default_cooldown_after() -> i64 {
    3
}
fn default_cooldown() -> i64 {
    300
}

impl AppConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let raw = std::fs::read_to_string(path).map_err(|e| {
            CoreError::Config(format!("read {}: {e}", path.display()))
        })?;
        toml::from_str(&raw).map_err(|e| CoreError::Config(format!("parse {}: {e}", path.display())))
    }

    /// 请求的模型名 -> 上游 slug；未配置的按原样透传。
    pub fn map_model(&self, requested: &str) -> String {
        self.models
            .map
            .get(requested)
            .cloned()
            .unwrap_or_else(|| requested.to_string())
    }

    /// 对外暴露的模型列表。
    pub fn exposed_models(&self) -> Vec<String> {
        let mut v: Vec<String> = self.models.map.keys().cloned().collect();
        v.sort();
        if v.is_empty() {
            v.push("auto".into());
        }
        v
    }
}
