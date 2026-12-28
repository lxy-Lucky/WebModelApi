use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::Result;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStatus {
    Active,
    Error,
    Cooldown,
}

impl AccountStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            AccountStatus::Active => "active",
            AccountStatus::Error => "error",
            AccountStatus::Cooldown => "cooldown",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "error" => AccountStatus::Error,
            "cooldown" => AccountStatus::Cooldown,
            _ => AccountStatus::Active,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Account {
    pub id: i64,
    pub token: String,
    pub token_kind: String,
    pub chatgpt_account_id: Option<String>,
    pub label: Option<String>,
    pub status: AccountStatus,
    pub plan_type: Option<String>,
    pub fail_count: i64,
    pub last_used_at: Option<i64>,
    pub cooldown_until: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn row_to_account(r: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?,
        token: r.get(1)?,
        token_kind: r.get(2)?,
        chatgpt_account_id: r.get(3)?,
        label: r.get(4)?,
        status: AccountStatus::parse(&r.get::<_, String>(5)?),
        plan_type: r.get(6)?,
        fail_count: r.get(7)?,
        last_used_at: r.get(8)?,
        cooldown_until: r.get(9)?,
        last_error: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
    })
}

const COLS: &str = "id, token, token_kind, chatgpt_account_id, label, status, plan_type,
                    fail_count, last_used_at, cooldown_until, last_error, created_at, updated_at";

pub struct AccountRepo<'a> {
    conn: &'a Connection,
}

impl<'a> AccountRepo<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    /// 新增账号；已存在同一 token 时忽略。
    pub fn add(
        &self,
        token: &str,
        token_kind: &str,
        account_id: Option<&str>,
        label: Option<&str>,
    ) -> Result<i64> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "INSERT INTO accounts(token, token_kind, chatgpt_account_id, label, created_at, updated_at)
             VALUES(?1,?2,?3,?4,?5,?5)
             ON CONFLICT(token) DO UPDATE SET
                token_kind=excluded.token_kind,
                chatgpt_account_id=COALESCE(excluded.chatgpt_account_id, accounts.chatgpt_account_id),
                label=COALESCE(excluded.label, accounts.label),
                updated_at=excluded.updated_at",
            params![token, token_kind, account_id, label, now],
        )?;
        let id = self
            .conn
            .query_row(
                "SELECT id FROM accounts WHERE token=?1",
                [token],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(id)
    }

    pub fn remove(&self, id: i64) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM accounts WHERE id=?1", [id])?)
    }

    pub fn get(&self, id: i64) -> Result<Option<Account>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM accounts WHERE id=?1"),
                [id],
                row_to_account,
            )
            .optional()?)
    }

    pub fn list(&self) -> Result<Vec<Account>> {
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM accounts ORDER BY id"))?;
        let rows = stmt.query_map([], row_to_account)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// 取一个可用账号：active、不在冷却中、最久未使用优先。
    pub fn pick(&self, now: i64) -> Result<Option<Account>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM accounts
             WHERE status='active' AND (cooldown_until IS NULL OR cooldown_until <= ?1)
             ORDER BY COALESCE(last_used_at, 0) ASC, id ASC
             LIMIT 1"
        ))?;
        let acc = stmt.query_row([now], row_to_account).optional()?;
        Ok(acc)
    }

    pub fn touch(&self, id: i64, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET last_used_at=?2, updated_at=?2 WHERE id=?1",
            params![id, now],
        )?;
        Ok(())
    }

    /// 记一次成功：清失败计数。
    pub fn mark_ok(&self, id: i64, plan_type: Option<&str>) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "UPDATE accounts SET fail_count=0, last_error=NULL, cooldown_until=NULL,
                    plan_type=COALESCE(?2, plan_type), updated_at=?3 WHERE id=?1",
            params![id, plan_type, now],
        )?;
        Ok(())
    }

    /// 记一次失败：累加计数，超阈值进入冷却。
    pub fn mark_fail(
        &self,
        id: i64,
        err: &str,
        cooldown_after: i64,
        cooldown_secs: i64,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "UPDATE accounts SET fail_count = fail_count + 1,
                    last_error = ?2,
                    cooldown_until = CASE WHEN fail_count + 1 >= ?3 THEN ?4 ELSE cooldown_until END,
                    status = CASE WHEN fail_count + 1 >= ?3 THEN 'cooldown' ELSE status END,
                    updated_at = ?5
             WHERE id = ?1",
            params![id, err, cooldown_after, now + cooldown_secs, now],
        )?;
        Ok(())
    }

    /// 标记 token 失效（401），后续不再参与轮询。
    pub fn mark_error(&self, id: i64, err: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "UPDATE accounts SET status='error', last_error=?2, updated_at=?3 WHERE id=?1",
            params![id, err, now],
        )?;
        Ok(())
    }

    /// 手动解除冷却。
    pub fn clear_cooldown(&self, id: i64) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "UPDATE accounts SET status='active', cooldown_until=NULL, fail_count=0, updated_at=?2
             WHERE id=?1",
            params![id, now],
        )?;
        Ok(())
    }

    pub fn set_account_id(&self, id: i64, account_id: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.conn.execute(
            "UPDATE accounts SET chatgpt_account_id=?2, updated_at=?3 WHERE id=?1",
            params![id, account_id, now],
        )?;
        Ok(())
    }

    /// 改账号备注名（前端表格里直接编辑，用来区分是哪个号）。
    pub fn set_label(&self, id: i64, label: Option<&str>) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let label = label.map(str::trim).filter(|s| !s.is_empty());
        self.conn.execute(
            "UPDATE accounts SET label=?2, updated_at=?3 WHERE id=?1",
            params![id, label, now],
        )?;
        Ok(())
    }

    pub fn count_active(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM accounts WHERE status='active'",
            [],
            |r| r.get(0),
        )?)
    }

    /// 一行文本导入（每行一个 token，# 开头为注释）。
    pub fn import_lines(&self, text: &str) -> Result<usize> {
        let mut n = 0usize;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // 45 位是 RefreshToken，其余按 AccessToken 处理
            let kind = if line.len() == 45 { "refresh" } else { "access" };
            self.add(line, kind, None, None)?;
            n += 1;
        }
        Ok(n)
    }

    pub fn clear_all(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM accounts", [])?)
    }
}
