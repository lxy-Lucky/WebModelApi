//! wma-core —— ChatGPT 网页版上游协议实现。
//!
//! 分层：
//! - [`config`]  TOML 配置类型
//! - [`pow`] / [`turnstile`]  两类挑战求解
//! - [`client`]  sentinel 两步 + prepare/conduit + 对话流
//! - [`sse`]     新版 JSON-Patch SSE 解析与回合状态机
//! - [`convert`] OpenAI 消息到上游消息的转换（含图片上传）

pub mod client;
pub mod config;
pub mod convert;
pub mod error;
pub mod pow;
pub mod sse;
pub mod turnstile;

pub use client::{ChatClient, DeviceFingerprint, Sentinel, TurnRequest};
pub use config::{AppConfig, LoggingConfig};
pub use convert::Converter;
pub use error::{CoreError, Result};
pub use sse::{SseParser, TurnOutput, TurnState};
