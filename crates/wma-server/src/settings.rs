//! 运行时设置（存在 SQLite，改完立即生效，不用重启）。
//!
//! 与 `config.toml` 的分工：**静态、需要重启的**走 TOML；
//! **运行中会调的**走这里。键名是唯一事实来源，模板也从这里生成，
//! 避免文档 / 前端 / 后端三处各写一份然后漂移。

use serde_json::{json, Value};

use wma_store::{SettingsRepo, Store};

/// 是否不写入上游历史（= 网页端「临时聊天」，官网看不到这轮对话）
pub const HISTORY_DISABLED: &str = "history_disabled";
/// 请求没带 `model` 时用哪个
pub const DEFAULT_MODEL: &str = "default_model";

/// 可下载的 JSON 模板。**新增运行时设置必须同步加到这里**，
/// 否则前端拿到的模板会缺项。
pub fn template() -> Value {
    json!({
        HISTORY_DISABLED: true,
        DEFAULT_MODEL: "auto",
        "_说明": {
            HISTORY_DISABLED: "true=临时聊天，网页端不保存这轮对话；false=写入上游历史，官网能看到。画图必须为 false。",
            DEFAULT_MODEL: "请求体不带 model 时使用的模型名",
            "其余设置": "监听地址、上游、代理、模型映射、日志、存储、限流等静态配置在 config.toml，改完需重启"
        }
    })
}

fn get<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Option<T> {
    store.with(|c| SettingsRepo::new(c).get::<T>(key)).ok().flatten()
}

/// 本轮是否禁用历史。优先级：请求体 > 运行时设置 > 默认 true。
pub fn history_disabled(store: &Store, from_request: Option<bool>) -> bool {
    from_request
        .or_else(|| get::<bool>(store, HISTORY_DISABLED))
        .unwrap_or(true)
}

/// 本轮用的模型名。优先级：请求体 > 运行时设置 > 默认 auto。
pub fn default_model(store: &Store, from_request: Option<&str>) -> String {
    from_request
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| get::<String>(store, DEFAULT_MODEL))
        .unwrap_or_else(|| "auto".to_string())
}
