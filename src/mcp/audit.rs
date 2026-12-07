//! SQLCipher-encrypted audit log for MCP tool calls and outbound webhook deliveries.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// Origin of an audit entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditSource {
    Mcp,
    Webhook,
}

impl AuditSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Webhook => "webhook",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "webhook" => Self::Webhook,
            _ => Self::Mcp,
        }
    }
}

/// High-level security / execution outcome recorded in the audit log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditDecision {
    Allowed,
    ApprovedOnce,
    ApprovedAlwaysChat,
    ApprovedAlwaysAgent,
    ApprovedFromQueue,
    QueuedForReview,
    SavedAsDraft,
    DeniedByUser,
    TimedOut,
    BlockedByPolicy,
    AuthFailed,
    RateLimited,
    Delivered,
    Failed,
}

impl AuditDecision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::ApprovedOnce => "approved_once",
            Self::ApprovedAlwaysChat => "approved_always_chat",
            Self::ApprovedAlwaysAgent => "approved_always_agent",
            Self::ApprovedFromQueue => "approved_from_queue",
            Self::QueuedForReview => "queued_for_review",
            Self::SavedAsDraft => "saved_as_draft",
            Self::DeniedByUser => "denied_by_user",
            Self::TimedOut => "timed_out",
            Self::BlockedByPolicy => "blocked_by_policy",
            Self::AuthFailed => "auth_failed",
            Self::RateLimited => "rate_limited",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::ApprovedOnce => "Approved once",
            Self::ApprovedAlwaysChat => "Approved (chat)",
            Self::ApprovedAlwaysAgent => "Approved (agent)",
            Self::ApprovedFromQueue => "Sent from queue",
            Self::QueuedForReview => "Queued for review",
            Self::SavedAsDraft => "Saved as draft",
            Self::DeniedByUser => "Denied",
            Self::TimedOut => "Timed out",
            Self::BlockedByPolicy => "Blocked",
            Self::AuthFailed => "Auth failed",
            Self::RateLimited => "Rate limited",
            Self::Delivered => "Delivered",
            Self::Failed => "Failed",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "allowed" => Self::Allowed,
            "approved_once" => Self::ApprovedOnce,
            "approved_always_chat" => Self::ApprovedAlwaysChat,
            "approved_always_agent" => Self::ApprovedAlwaysAgent,
            "approved_from_queue" => Self::ApprovedFromQueue,
            "queued_for_review" => Self::QueuedForReview,
            "saved_as_draft" => Self::SavedAsDraft,
            "denied_by_user" => Self::DeniedByUser,
            "timed_out" => Self::TimedOut,
            "blocked_by_policy" => Self::BlockedByPolicy,
            "auth_failed" => Self::AuthFailed,
            "rate_limited" => Self::RateLimited,
            "delivered" => Self::Delivered,
            _ => Self::Failed,
        }
    }

    pub const fn is_success(self) -> bool {
        matches!(
            self,
            Self::Allowed
                | Self::ApprovedOnce
                | Self::ApprovedAlwaysChat
                | Self::ApprovedAlwaysAgent
                | Self::ApprovedFromQueue
                | Self::SavedAsDraft
                | Self::Delivered
        )
    }

    pub const fn is_warning(self) -> bool {
        matches!(
            self,
            Self::QueuedForReview | Self::TimedOut | Self::RateLimited
        )
    }
}

/// One row stored in `mcp_audit.db`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub timestamp: i64,
    pub source: AuditSource,
    pub actor_id: Option<String>,
    pub actor_name: String,
    pub account_id: Option<String>,
    pub action: String,
    pub chat_id: Option<String>,
    pub chat_title: Option<String>,
    pub decision: AuditDecision,
    pub detail: Option<String>,
    pub preview: Option<String>,
    pub latency_ms: u64,
}

/// Filter parameters for querying audit log entries in the Settings UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditFilter {
    pub source: Option<AuditSource>,
    pub actor_id: Option<String>,
    pub decision_group: AuditDecisionFilter,
    pub search: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AuditDecisionFilter {
    #[default]
    All,
    Success,
    DeniedOrBlocked,
    Failed,
}

impl AuditDecisionFilter {
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Success => "Allowed / Delivered",
            Self::DeniedOrBlocked => "Denied / Blocked",
            Self::Failed => "Errors",
        }
    }
}

/// Thread-safe handle to the SQLCipher-encrypted audit database.
pub struct AuditLog {
    conn: Mutex<Connection>,
}

impl AuditLog {
    /// Opens or creates the SQLCipher-encrypted audit database at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = crate::archive::open_encrypted_db(path, "mcp-audit-key")
            .context("Could not open encrypted MCP audit log")?;
        Self::prepare(conn)
    }

    /// Opens an in-memory audit database (used in demo mode and tests).
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    /// Opens an encrypted audit DB with an explicit 32-byte key (used in tests).
    #[cfg(test)]
    pub fn open_with_key(path: &Path, key: &[u8; 32]) -> Result<Self> {
        let conn = crate::archive::open_encrypted_db_with_key(path, key)?;
        Self::prepare(conn)
    }

    fn prepare(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS mcp_access_log (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 timestamp INTEGER NOT NULL,
                 source TEXT NOT NULL,
                 actor_id TEXT,
                 actor_name TEXT NOT NULL,
                 account_id TEXT,
                 action TEXT NOT NULL,
                 chat_id TEXT,
                 chat_title TEXT,
                 decision TEXT NOT NULL,
                 detail TEXT,
                 preview TEXT,
                 latency_ms INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_mcp_audit_ts ON mcp_access_log (timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_mcp_audit_actor ON mcp_access_log (actor_id, timestamp DESC);
             CREATE INDEX IF NOT EXISTS idx_mcp_audit_decision ON mcp_access_log (decision, timestamp DESC);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Inserts a new audit record and returns its row id.
    pub fn record(&self, entry: &AuditEntry) -> Result<i64> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "INSERT INTO mcp_access_log (
                timestamp, source, actor_id, actor_name, account_id,
                action, chat_id, chat_title, decision, detail, preview, latency_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                entry.timestamp,
                entry.source.as_str(),
                entry.actor_id,
                entry.actor_name,
                entry.account_id,
                entry.action,
                entry.chat_id,
                entry.chat_title,
                entry.decision.as_str(),
                entry.detail,
                entry.preview,
                entry.latency_ms as i64,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Queries the newest `limit` entries matching `filter`.
    pub fn query(&self, filter: &AuditFilter, limit: usize) -> Result<Vec<AuditEntry>> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, source, actor_id, actor_name, account_id,
                    action, chat_id, chat_title, decision, detail, preview, latency_ms
             FROM mcp_access_log
             ORDER BY timestamp DESC, id DESC
             LIMIT ?1",
        )?;
        let fetch_limit = (limit.saturating_mul(4)).max(200) as i64;
        let rows = stmt.query_map(params![fetch_limit], |row| {
            let source: String = row.get(2)?;
            let decision: String = row.get(9)?;
            Ok(AuditEntry {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                source: AuditSource::parse(&source),
                actor_id: row.get(3)?,
                actor_name: row.get(4)?,
                account_id: row.get(5)?,
                action: row.get(6)?,
                chat_id: row.get(7)?,
                chat_title: row.get(8)?,
                decision: AuditDecision::parse(&decision),
                detail: row.get(10)?,
                preview: row.get(11)?,
                latency_ms: row.get::<_, i64>(12)?.max(0) as u64,
            })
        })?;

        let needle = filter.search.trim().to_lowercase();
        let mut out = Vec::with_capacity(limit.min(200));
        for row in rows {
            let entry = row?;
            if let Some(src) = filter.source
                && entry.source != src
            {
                continue;
            }
            if let Some(ref actor) = filter.actor_id
                && entry.actor_id.as_deref() != Some(actor.as_str())
            {
                continue;
            }
            let decision_ok = match filter.decision_group {
                AuditDecisionFilter::All => true,
                AuditDecisionFilter::Success => entry.decision.is_success(),
                AuditDecisionFilter::DeniedOrBlocked => matches!(
                    entry.decision,
                    AuditDecision::DeniedByUser
                        | AuditDecision::BlockedByPolicy
                        | AuditDecision::AuthFailed
                        | AuditDecision::RateLimited
                        | AuditDecision::TimedOut
                ),
                AuditDecisionFilter::Failed => entry.decision == AuditDecision::Failed,
            };
            if !decision_ok {
                continue;
            }
            if !needle.is_empty() {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    entry.actor_name,
                    entry.action,
                    entry.chat_id.as_deref().unwrap_or(""),
                    entry.chat_title.as_deref().unwrap_or(""),
                    entry.detail.as_deref().unwrap_or(""),
                    entry.preview.as_deref().unwrap_or(""),
                )
                .to_lowercase();
                if !hay.contains(&needle) {
                    continue;
                }
            }
            out.push(entry);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// Counts entries created since `since_unix`.
    pub fn count_since(&self, since_unix: i64) -> usize {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.query_row(
            "SELECT COUNT(*) FROM mcp_access_log WHERE timestamp >= ?1",
            params![since_unix],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as usize
    }

    /// Prunes entries older than `max_age_days` and trims excess beyond `max_rows`.
    pub fn prune(&self, now_unix: i64, max_age_days: u32, max_rows: usize) -> Result<usize> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = now_unix.saturating_sub(i64::from(max_age_days) * 86_400);
        let mut deleted = conn.execute(
            "DELETE FROM mcp_access_log WHERE timestamp < ?1",
            params![cutoff],
        )?;
        if max_rows > 0 {
            deleted += conn.execute(
                "DELETE FROM mcp_access_log WHERE id NOT IN (
                    SELECT id FROM mcp_access_log ORDER BY timestamp DESC, id DESC LIMIT ?1
                 )",
                params![max_rows as i64],
            )?;
        }
        Ok(deleted)
    }

    /// Deletes all audit records.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute("DELETE FROM mcp_access_log", [])?;
        Ok(())
    }

    /// Exports up to `limit` newest entries as pretty JSON.
    pub fn export_json(&self, path: &Path, limit: usize) -> Result<usize> {
        let entries = self.query(&AuditFilter::default(), limit)?;
        let json = serde_json::to_string_pretty(&entries)?;
        fs::write(path, json)?;
        Ok(entries.len())
    }
}

/// Sanitizes an optional preview string according to `log_message_previews`.
pub fn format_preview(raw: Option<&str>, allow_previews: bool) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    if !allow_previews {
        return Some("[redacted]".to_string());
    }
    let mut out: String = text.chars().take(120).collect();
    if text.chars().count() > 120 {
        out.push('…');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_audit_db_is_not_plaintext_sqlite_and_queries_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_audit.db");
        let key = [42u8; 32];
        let log = AuditLog::open_with_key(&path, &key).unwrap();

        log.record(&AuditEntry {
            id: 0,
            timestamp: 1_700_000_010,
            source: AuditSource::Mcp,
            actor_id: Some("ag_1".into()),
            actor_name: "Claude".into(),
            account_id: Some("1".into()),
            action: "send_message".into(),
            chat_id: Some("201001234567@s.whatsapp.net".into()),
            chat_title: Some("Ahmed".into()),
            decision: AuditDecision::ApprovedOnce,
            detail: None,
            preview: format_preview(Some("Hello secret world"), false),
            latency_ms: 42,
        })
        .unwrap();

        log.record(&AuditEntry {
            id: 0,
            timestamp: 1_700_000_020,
            source: AuditSource::Webhook,
            actor_id: Some("wh_1".into()),
            actor_name: "Wake Bot".into(),
            account_id: Some("1".into()),
            action: "message.received".into(),
            chat_id: Some("201001234567@s.whatsapp.net".into()),
            chat_title: Some("Ahmed".into()),
            decision: AuditDecision::Delivered,
            detail: Some("HTTP 200".into()),
            preview: None,
            latency_ms: 15,
        })
        .unwrap();

        // Raw file must NOT begin with plaintext SQLite header.
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3\0"));

        let all = log.query(&AuditFilter::default(), 50).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].source, AuditSource::Webhook);
        assert_eq!(all[1].preview.as_deref(), Some("[redacted]"));

        let only_mcp = log
            .query(
                &AuditFilter {
                    source: Some(AuditSource::Mcp),
                    ..Default::default()
                },
                50,
            )
            .unwrap();
        assert_eq!(only_mcp.len(), 1);
        assert_eq!(only_mcp[0].action, "send_message");
    }
}
