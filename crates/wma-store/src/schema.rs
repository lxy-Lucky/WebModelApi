use rusqlite::Connection;

use crate::Result;

const SCHEMA_VERSION: i64 = 1;

pub fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS meta (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS accounts (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            token          TEXT NOT NULL,
            token_kind     TEXT NOT NULL DEFAULT 'access',   -- access | refresh
            chatgpt_account_id TEXT,
            label          TEXT,
            status         TEXT NOT NULL DEFAULT 'active',   -- active | error | cooldown
            plan_type      TEXT,
            fail_count     INTEGER NOT NULL DEFAULT 0,
            last_used_at   INTEGER,
            cooldown_until INTEGER,
            last_error     TEXT,
            created_at     INTEGER NOT NULL,
            updated_at     INTEGER NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_accounts_token ON accounts(token);
        CREATE INDEX IF NOT EXISTS idx_accounts_status ON accounts(status);

        CREATE TABLE IF NOT EXISTS request_logs (
            id                INTEGER PRIMARY KEY AUTOINCREMENT,
            trace_id          TEXT NOT NULL,
            ts                INTEGER NOT NULL,
            model_request     TEXT,
            model_upstream    TEXT,
            account_id        TEXT,
            stream            INTEGER NOT NULL DEFAULT 0,
            http_status       INTEGER,
            upstream_status   INTEGER,
            duration_ms       INTEGER,
            prompt_tokens     INTEGER,
            completion_tokens INTEGER,
            error             TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_logs_ts ON request_logs(ts DESC);
        CREATE INDEX IF NOT EXISTS idx_logs_trace ON request_logs(trace_id);

        CREATE TABLE IF NOT EXISTS settings (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        "#,
    )?;

    let ver: i64 = conn
        .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| {
            let s: String = r.get(0)?;
            Ok(s.parse().unwrap_or(0))
        })
        .unwrap_or(0);

    if ver < SCHEMA_VERSION {
        conn.execute(
            "INSERT INTO meta(key, value) VALUES('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [SCHEMA_VERSION.to_string()],
        )?;
        tracing::info!(from = ver, to = SCHEMA_VERSION, "schema migrated");
    }
    Ok(())
}
