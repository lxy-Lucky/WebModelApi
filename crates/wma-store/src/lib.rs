//! SQLite 持久化层（rusqlite，WAL 模式）。
//!
//! 存三类数据：账号池、请求日志、设置。
//! 连接是同步的，调用方用 `spawn_blocking` 或专用 writer task 包一层。

mod accounts;
mod logs;
mod settings;
mod schema;

pub use accounts::{Account, AccountRepo, AccountStatus};
pub use logs::{LogRepo, RequestLog};
pub use settings::SettingsRepo;

use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Msg(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// 单连接 + 互斥锁。本项目写入量不大（请求日志异步批量），
/// 单连接足够；后续要提吞吐再换成连接池。
pub struct Store {
    conn: Mutex<Connection>,
    path: String,
}

impl Store {
    pub fn open(path: &str) -> Result<Self> {
        if let Some(parent) = Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        schema::migrate(&conn)?;
        tracing::info!(path, "sqlite opened");
        Ok(Self {
            conn: Mutex::new(conn),
            path: path.to_string(),
        })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| StoreError::Msg("store lock poisoned".into()))
    }

    /// 在连接上执行一次闭包（自动加锁）。
    pub fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let guard = self.lock()?;
        f(&guard)
    }
}
