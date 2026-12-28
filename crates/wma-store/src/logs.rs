use rusqlite::{params, Connection, Row};

use crate::Result;

#[derive(Debug, Clone, serde::Serialize)]
pub struct RequestLog {
    pub id: i64,
    pub trace_id: String,
    pub ts: i64,
    pub model_request: Option<String>,
    pub model_upstream: Option<String>,
    pub account_id: Option<String>,
    pub stream: bool,
    pub http_status: Option<i64>,
    pub upstream_status: Option<i64>,
    pub duration_ms: Option<i64>,
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub error: Option<String>,
}

fn row_to_log(r: &Row<'_>) -> rusqlite::Result<RequestLog> {
    Ok(RequestLog {
        id: r.get(0)?,
        trace_id: r.get(1)?,
        ts: r.get(2)?,
        model_request: r.get(3)?,
        model_upstream: r.get(4)?,
        account_id: r.get(5)?,
        stream: r.get::<_, i64>(6)? != 0,
        http_status: r.get(7)?,
        upstream_status: r.get(8)?,
        duration_ms: r.get(9)?,
        prompt_tokens: r.get(10)?,
        completion_tokens: r.get(11)?,
        error: r.get(12)?,
    })
}

const LOG_COLS: &str = "id, trace_id, ts, model_request, model_upstream, account_id, stream,
                        http_status, upstream_status, duration_ms, prompt_tokens,
                        completion_tokens, error";

pub struct LogRepo<'a> {
    conn: &'a Connection,
}

impl<'a> LogRepo<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert(&self, l: &RequestLog) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO request_logs(trace_id, ts, model_request, model_upstream, account_id,
                stream, http_status, upstream_status, duration_ms, prompt_tokens,
                completion_tokens, error)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                l.trace_id,
                l.ts,
                l.model_request,
                l.model_upstream,
                l.account_id,
                l.stream as i64,
                l.http_status,
                l.upstream_status,
                l.duration_ms,
                l.prompt_tokens,
                l.completion_tokens,
                l.error,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn recent(&self, limit: i64) -> Result<Vec<RequestLog>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {LOG_COLS} FROM request_logs ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit], row_to_log)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn by_trace(&self, trace_id: &str) -> Result<Option<RequestLog>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {LOG_COLS} FROM request_logs WHERE trace_id=?1"),
                [trace_id],
                row_to_log,
            )
            .optional()?)
    }

    pub fn count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM request_logs", [], |r| r.get(0))?)
    }

    /// 保留最近 N 条，其余删除（配合 tracing 滚动文件做日志轮转）。
    pub fn prune(&self, keep: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM request_logs WHERE id NOT IN
             (SELECT id FROM request_logs ORDER BY id DESC LIMIT ?1)",
            [keep],
        )?)
    }

    pub fn clear(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM request_logs", [])?)
    }
}
