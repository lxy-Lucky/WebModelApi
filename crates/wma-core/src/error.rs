//! 上游协议错误，带 HTTP 状态语义，方便 Axum 直接映射。

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("transport: {0}")]
    Transport(#[from] reqwest::Error),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("config: {0}")]
    Config(String),

    /// 上游返回 401 —— token 失效
    #[error("unauthorized: {0}")]
    Unauthorized(String),

    /// 上游返回 429 —— 账号限流
    #[error("rate limited: {0}")]
    RateLimited(String),

    /// 上游返回 403 unusual activity —— sentinel 失效（一次性），需重取
    #[error("sentinel rejected: {0}")]
    SentinelRejected(String),

    /// 其余非 2xx
    #[error("upstream {status}: {detail}")]
    Upstream { status: u16, detail: String },

    #[error("proof of work failed")]
    PowFailed,

    #[error("no available account")]
    NoAccount,

    #[error("{0}")]
    Msg(String),
}

impl CoreError {
    /// 映射到对外 HTTP 状态码。
    pub fn status(&self) -> u16 {
        match self {
            CoreError::Unauthorized(_) => 401,
            CoreError::RateLimited(_) => 429,
            CoreError::SentinelRejected(_) => 403,
            CoreError::Upstream { status, .. } => *status,
            CoreError::NoAccount => 503,
            CoreError::PowFailed => 502,
            _ => 500,
        }
    }

    /// 是否值得重试（会重新取 sentinel 并可能换账号）。
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            CoreError::SentinelRejected(_)
                | CoreError::RateLimited(_)
                | CoreError::Upstream { .. }
                | CoreError::Transport(_)
        )
    }

    /// 上游 401：token 彻底失效，账号应标记为 error。
    pub fn is_auth_failure(&self) -> bool {
        matches!(self, CoreError::Unauthorized(_))
    }

    /// 从上游响应体里解析 detail/message。
    pub fn from_upstream(status: u16, body: &str) -> Self {
        let detail = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| {
                v.get("detail")
                    .and_then(|d| d.get("message").or(Some(d)))
                    .and_then(|m| m.as_str().map(|s| s.to_string()))
                    .or_else(|| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(|s| s.to_string()))
            })
            .unwrap_or_else(|| body.chars().take(400).collect());

        match status {
            401 => CoreError::Unauthorized(detail),
            429 => CoreError::RateLimited(detail),
            403 if detail.to_lowercase().contains("unusual activity") => {
                CoreError::SentinelRejected(detail)
            }
            _ => CoreError::Upstream { status, detail },
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
