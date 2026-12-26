//! Human-in-the-loop write-guard approval queue and persistent encrypted Review
//! Queue between the MCP server and the WhatZap Desktop UI.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::mcp::config::ChatAccessLevel;
use crate::model::{AccountId, ChatId};

/// Phase signal sent from the interface to a waiting MCP server call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalSignal {
    /// Final decision; the server completes the request.
    Decision(ApprovalDecision),
    /// The reader started a delayed-send countdown.
    CountdownStarted,
    /// The reader clicked Undo; the proposal is pending again with a fresh timeout.
    ReturnedToPending,
}

/// User or timeout decision on a live write/access confirmation proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Reject this call permanently.
    Deny,
    /// Approve only this single write call.
    AllowOnce,
    /// Approve this write AND auto-approve future writes from THIS agent in THIS chat.
    AllowAlwaysForChat,
    /// Approve this write AND switch THIS agent's write policy to `AllowAlways`
    /// (other agents still prompt; Read-only & Blocked chats remain enforced).
    AllowAlwaysForAgent,
    /// Save this message into the chat's WhatsApp draft composer instead of sending.
    SaveAsDraft,
    /// Grant the user-selected subset of chats (with chosen levels) for a bulk `request_chat_access` call.
    GrantChats(Vec<(ChatId, ChatAccessLevel)>),
    /// Defer into the persistent Review Queue (e.g., user clicked "Review later").
    MoveToQueue,
    /// Countdown expired while the user was away — move into the Review Queue.
    TimedOutToQueue,
}

/// Why a request landed in the Review Queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueReason {
    /// Live approval popup timed out while the user was away.
    PopupTimedOut,
    /// Another approval popup was already open on screen.
    PopupBusy,
    /// User explicitly clicked "Review later" on the popup.
    DeferredByUser,
}

impl QueueReason {
    pub const fn wire_code(self) -> &'static str {
        match self {
            Self::PopupTimedOut => "approval_timed_out",
            Self::PopupBusy => "another_approval_open",
            Self::DeferredByUser => "deferred_by_user",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::PopupTimedOut => "Timed out",
            Self::PopupBusy => "Queued while busy",
            Self::DeferredByUser => "Saved for later",
        }
    }
}

/// Quoted message details displayed inside the WhatsApp outgoing bubble preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotedPreview {
    pub message_id: String,
    pub sender_name: String,
    pub summary: String,
    /// Source chat for a cross-chat private reply; `None` means the target chat.
    #[serde(default)]
    pub chat_id: Option<ChatId>,
}

/// One local attachment shown in an MCP media proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPreviewItem {
    pub path: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    #[serde(default)]
    pub as_document: bool,
}

/// One destination shown in a forwarding proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub chat_id: ChatId,
    pub title: String,
}

/// One source message shown in a forwarding proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardMessagePreview {
    pub chat_id: ChatId,
    pub message_id: String,
    pub sender_name: String,
    pub summary: String,
    pub timestamp: i64,
}

/// One ordered action in a single-chat MCP batch proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpBatchPreviewItem {
    SendMessage {
        text: String,
        #[serde(default)]
        reply_to: Option<QuotedPreview>,
    },
    SendMedia {
        files: Vec<MediaPreviewItem>,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        reply_to: Option<QuotedPreview>,
        #[serde(default)]
        view_once: bool,
    },
    SendReaction {
        message_id: String,
        emoji: String,
        #[serde(default)]
        target_summary: Option<String>,
    },
}

/// One chat requested by an agent in a bulk `request_chat_access` call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessChatItem {
    pub chat_id: ChatId,
    pub chat_title: String,
    /// `"direct"`, `"group"`, or `"channel"`.
    pub chat_kind: String,
    pub requested_level: ChatAccessLevel,
    #[serde(default)]
    pub reason: String,
    /// True when granting this chat also relaxes a global block/read-only rule.
    #[serde(default)]
    pub relaxes_global_rule: bool,
    /// Current effective access status before granting (e.g. `"blocked"`, `"not_in_allowlist"`).
    #[serde(default)]
    pub current_status: String,
}

/// Persistent correlation linking a queued item to its forwarded Phone Approval Relay message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneRelayRef {
    pub account_id: AccountId,
    pub chat_id: ChatId,
    pub message_id: String,
    pub sent_at: i64,
}

/// Concrete mutating or access-elevation action awaiting user confirmation or queued for review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpWritePreview {
    SendMessage {
        text: String,
        #[serde(default)]
        reply_to: Option<QuotedPreview>,
    },
    SendMedia {
        files: Vec<MediaPreviewItem>,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        reply_to: Option<QuotedPreview>,
        #[serde(default)]
        view_once: bool,
    },
    ForwardMessages {
        from_chat_id: ChatId,
        from_chat_title: String,
        messages: Vec<ForwardMessagePreview>,
        to_chats: Vec<ChatSummary>,
        #[serde(default)]
        strip_forward_tag: Option<bool>,
    },
    SendBatch {
        actions: Vec<McpBatchPreviewItem>,
    },
    SendReaction {
        message_id: String,
        emoji: String,
        #[serde(default)]
        target_summary: Option<String>,
    },
    AccessRequest {
        #[serde(default)]
        summary: Option<String>,
        chats: Vec<AccessChatItem>,
    },
    ScheduleMessage {
        text: String,
        send_at: i64,
        #[serde(default = "default_true")]
        allow_local_fallback: bool,
    },
    CancelScheduledMessage {
        message_id: String,
        reveal_key_id: String,
        #[serde(default)]
        preview: Option<String>,
    },
    EditMessage {
        message_id: String,
        text: String,
        #[serde(default)]
        original_summary: Option<String>,
    },
    DeleteMessage {
        message_id: String,
        for_everyone: bool,
        #[serde(default)]
        target_summary: Option<String>,
    },
    ForwardMessage {
        from_chat_id: ChatId,
        from_chat_title: String,
        message_id: String,
        #[serde(default)]
        summary: Option<String>,
    },
    StarMessage {
        message_id: String,
        starred: bool,
        #[serde(default)]
        target_summary: Option<String>,
    },
    PinMessage {
        message_id: String,
        pinned: bool,
        #[serde(default)]
        target_summary: Option<String>,
    },
    SendPoll {
        question: String,
        options: Vec<String>,
        #[serde(default)]
        allow_multiple: bool,
    },
    VotePoll {
        message_id: String,
        option_indices: Vec<usize>,
        #[serde(default)]
        poll_question: Option<String>,
    },
    SetChatState {
        #[serde(default)]
        pinned: Option<bool>,
        #[serde(default)]
        archived: Option<bool>,
        #[serde(default)]
        favorite: Option<bool>,
        #[serde(default)]
        muted_until: Option<Option<i64>>,
    },
    PublishStatus {
        text: String,
        #[serde(default)]
        background_argb: Option<u32>,
    },
    LikeStatus {
        status_id: String,
        sender_id: ChatId,
        like: bool,
    },
    DeleteStatus {
        status_id: String,
    },
}

fn default_true() -> bool {
    true
}

impl McpWritePreview {
    pub const fn tool_name(&self) -> &'static str {
        match self {
            Self::SendMessage { .. } => "send_message",
            Self::SendMedia { .. } => "send_media",
            Self::ForwardMessages { .. } => "forward_messages",
            Self::SendBatch { .. } => "send_batch",
            Self::SendReaction { .. } => "send_reaction",
            Self::AccessRequest { .. } => "request_chat_access",
            Self::ScheduleMessage { .. } => "schedule_message",
            Self::CancelScheduledMessage { .. } => "cancel_scheduled_message",
            Self::EditMessage { .. } => "edit_message",
            Self::DeleteMessage { .. } => "delete_message",
            Self::ForwardMessage { .. } => "forward_message",
            Self::StarMessage { .. } => "star_message",
            Self::PinMessage { .. } => "pin_message",
            Self::SendPoll { .. } => "send_poll",
            Self::VotePoll { .. } => "vote_poll",
            Self::SetChatState { .. } => "set_chat_state",
            Self::PublishStatus { .. } => "publish_text_status",
            Self::LikeStatus { .. } => "like_status",
            Self::DeleteStatus { .. } => "delete_status",
        }
    }

    pub const fn is_message(&self) -> bool {
        matches!(
            self,
            Self::SendMessage { .. }
                | Self::SendMedia { .. }
                | Self::ForwardMessages { .. }
                | Self::SendBatch { .. }
                | Self::EditMessage { .. }
                | Self::ForwardMessage { .. }
                | Self::SendPoll { .. }
        )
    }

    pub const fn is_scheduled(&self) -> bool {
        matches!(
            self,
            Self::ScheduleMessage { .. } | Self::CancelScheduledMessage { .. }
        )
    }

    pub const fn is_status(&self) -> bool {
        matches!(
            self,
            Self::PublishStatus { .. } | Self::LikeStatus { .. } | Self::DeleteStatus { .. }
        )
    }

    pub const fn is_chat_action(&self) -> bool {
        matches!(
            self,
            Self::DeleteMessage { .. }
                | Self::StarMessage { .. }
                | Self::PinMessage { .. }
                | Self::VotePoll { .. }
                | Self::SetChatState { .. }
        )
    }

    pub const fn is_access_request(&self) -> bool {
        matches!(self, Self::AccessRequest { .. })
    }

    pub const fn is_reaction(&self) -> bool {
        matches!(self, Self::SendReaction { .. })
    }

    /// Whether approving this proposal starts a delayed-send countdown.
    pub const fn requires_send_countdown(&self) -> bool {
        !matches!(self, Self::SendReaction { .. } | Self::AccessRequest { .. })
    }

    /// Chats that should show a waiting-approval indicator for this proposal.
    pub fn target_chat_ids(&self, primary_chat: &str) -> Vec<ChatId> {
        match self {
            Self::ForwardMessages { to_chats, .. } => {
                to_chats.iter().map(|chat| chat.chat_id.clone()).collect()
            }
            Self::AccessRequest { chats, .. } => {
                chats.iter().map(|chat| chat.chat_id.clone()).collect()
            }
            _ => vec![primary_chat.to_owned()],
        }
    }

    /// Returns true when the queued item carries an inline-editable text body.
    pub fn editable_text(&self) -> Option<&str> {
        match self {
            Self::SendMessage { text, .. }
            | Self::ScheduleMessage { text, .. }
            | Self::EditMessage { text, .. }
            | Self::PublishStatus { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }

    /// Mutable access to the inline-editable text body (for Review Queue inline editing & phone relay replies).
    pub fn editable_text_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::SendMessage { text, .. }
            | Self::ScheduleMessage { text, .. }
            | Self::EditMessage { text, .. }
            | Self::PublishStatus { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Short preview for notifications, chat list badges, and audit logs.
    pub fn short_summary(&self) -> String {
        let clip = |s: &str, max: usize| {
            let trimmed = s.trim();
            let mut preview: String = trimmed.chars().take(max).collect();
            if trimmed.chars().count() > max {
                preview.push('…');
            }
            preview
        };
        match self {
            Self::SendMessage { text, .. } => clip(text, 120),
            Self::SendMedia { files, caption, .. } => {
                let mut preview = format!("{} attachment(s)", files.len());
                if let Some(text) = caption.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let short: String = text.chars().take(80).collect();
                    preview.push_str(": ");
                    preview.push_str(&short);
                }
                preview
            }
            Self::ForwardMessages {
                messages, to_chats, ..
            } => format!(
                "Forward {} message(s) to {} chat(s)",
                messages.len(),
                to_chats.len()
            ),
            Self::SendBatch { actions } => format!("{} action(s) in one chat", actions.len()),

            Self::SendReaction { emoji, .. } => {
                if emoji.is_empty() {
                    "Remove reaction".to_string()
                } else {
                    format!("React {emoji}")
                }
            }
            Self::AccessRequest { summary, chats } => {
                if let Some(text) = summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("Access to {} chat(s): {}", chats.len(), clip(text, 90))
                } else {
                    format!("Requesting access to {} chat(s)", chats.len())
                }
            }
            Self::ScheduleMessage { text, send_at, .. } => format!(
                "Schedule ({}): {}",
                crate::gb::format_local_short(*send_at),
                clip(text, 90)
            ),
            Self::CancelScheduledMessage { preview, .. } => {
                if let Some(p) = preview.as_deref().filter(|s| !s.is_empty()) {
                    format!("Cancel scheduled: {}", clip(p, 90))
                } else {
                    "Cancel scheduled message".to_string()
                }
            }
            Self::EditMessage { text, .. } => format!("Edit message: {}", clip(text, 90)),
            Self::DeleteMessage {
                for_everyone,
                target_summary,
                ..
            } => {
                let scope = if *for_everyone {
                    "Delete for everyone"
                } else {
                    "Delete for me"
                };
                if let Some(s) = target_summary.as_deref().filter(|s| !s.is_empty()) {
                    format!("{scope}: {}", clip(s, 80))
                } else {
                    scope.to_string()
                }
            }
            Self::ForwardMessage {
                from_chat_title,
                summary,
                ..
            } => {
                if let Some(s) = summary.as_deref().filter(|s| !s.is_empty()) {
                    format!("Forward from {from_chat_title}: {}", clip(s, 80))
                } else {
                    format!("Forward message from {from_chat_title}")
                }
            }
            Self::StarMessage { starred, .. } => {
                if *starred {
                    "Star message".to_string()
                } else {
                    "Unstar message".to_string()
                }
            }
            Self::PinMessage { pinned, .. } => {
                if *pinned {
                    "Pin message".to_string()
                } else {
                    "Unpin message".to_string()
                }
            }
            Self::SendPoll {
                question, options, ..
            } => format!("Poll ({} options): {}", options.len(), clip(question, 80)),
            Self::VotePoll {
                option_indices,
                poll_question,
                ..
            } => {
                if let Some(q) = poll_question.as_deref().filter(|s| !s.is_empty()) {
                    format!("Vote {:?} on: {}", option_indices, clip(q, 80))
                } else {
                    format!("Vote {:?} on poll", option_indices)
                }
            }
            Self::SetChatState {
                pinned,
                archived,
                favorite,
                muted_until,
            } => {
                let mut parts = Vec::new();
                if let Some(v) = pinned {
                    parts.push(if *v { "pin" } else { "unpin" });
                }
                if let Some(v) = archived {
                    parts.push(if *v { "archive" } else { "unarchive" });
                }
                if let Some(v) = favorite {
                    parts.push(if *v { "favorite" } else { "unfavorite" });
                }
                if let Some(m) = muted_until {
                    parts.push(if m.is_some() { "mute" } else { "unmute" });
                }
                if parts.is_empty() {
                    "Update chat state".to_string()
                } else {
                    format!("Chat state: {}", parts.join(", "))
                }
            }
            Self::PublishStatus { text, .. } => format!("Post status: {}", clip(text, 90)),
            Self::LikeStatus { like, .. } => {
                if *like {
                    "Like status ❤️".to_string()
                } else {
                    "Remove status like".to_string()
                }
            }
            Self::DeleteStatus { .. } => "Delete own status".to_string(),
        }
    }
}

/// One live pending write/access call rendered inline in the interface.
pub struct PendingWriteApproval {
    pub request_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub agent_prefix: String,
    pub agent_color_index: usize,
    pub account_id: AccountId,
    pub chat_id: ChatId,
    pub chat_title: String,
    pub preview: McpWritePreview,
    pub created_at: Instant,
    pub timeout: Duration,
    pub send_countdown_secs: u64,
    pub responder: Option<mpsc::UnboundedSender<ApprovalSignal>>,
}

impl PendingWriteApproval {
    /// Seconds remaining before moving into the Review Queue.
    pub fn remaining_secs(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.created_at);
        self.timeout.saturating_sub(elapsed).as_secs_f32().max(0.0)
    }

    /// Fraction in `[0.0, 1.0]` remaining for the animated timeout bar.
    pub fn remaining_fraction(&self, now: Instant) -> f32 {
        let total = self.timeout.as_secs_f32().max(1.0);
        (self.remaining_secs(now) / total).clamp(0.0, 1.0)
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.created_at) >= self.timeout
    }

    /// Tells the server that a delayed-send countdown began.
    pub fn countdown_started(&self) {
        if let Some(tx) = &self.responder {
            let _ = tx.send(ApprovalSignal::CountdownStarted);
        }
    }

    /// Cancels a countdown, restores pending state, and tells the server to reset its idle timer.
    pub fn return_to_pending(&mut self, now: Instant) {
        self.created_at = now;
        if let Some(tx) = &self.responder {
            let _ = tx.send(ApprovalSignal::ReturnedToPending);
        }
    }

    /// Resolves the awaiting MCP server call if not already answered.
    pub fn resolve(&mut self, decision: ApprovalDecision) {
        if let Some(tx) = self.responder.take() {
            let _ = tx.send(ApprovalSignal::Decision(decision));
        }
    }
}

impl Drop for PendingWriteApproval {
    fn drop(&mut self) {
        if let Some(tx) = self.responder.take() {
            let _ = tx.send(ApprovalSignal::Decision(ApprovalDecision::Deny));
        }
    }
}

/// One persisted item waiting in the Review Queue for the user to send, save
/// as a WhatsApp draft, grant access, or dismiss later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedWriteItem {
    pub id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub agent_prefix: String,
    pub agent_color_index: usize,
    pub account_id: AccountId,
    pub chat_id: ChatId,
    pub chat_title: String,
    pub preview: McpWritePreview,
    pub reason: QueueReason,
    pub queued_at: i64,
    #[serde(default)]
    pub phone_relay: Option<PhoneRelayRef>,
}

/// Loads the encrypted Review Queue from disk, returning empty when absent.
pub fn load_review_queue(path: &Path) -> Result<Vec<QueuedWriteItem>> {
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).context("Could not read MCP review queue"),
    };
    let json = if crate::archive::is_encrypted_blob(&raw) {
        crate::archive::decrypt_sensitive_text(&raw)
            .context("Could not decrypt MCP review queue")?
    } else {
        raw
    };
    serde_json::from_str(&json).context("Invalid MCP review queue JSON")
}

/// Saves the Review Queue encrypted under the OS keyring with `0o600` permissions.
pub fn save_review_queue(path: &Path, items: &[QueuedWriteItem]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(items).context("Could not serialize MCP review queue")?;
    let encrypted = crate::archive::encrypt_sensitive_text(&json)
        .context("Could not encrypt MCP review queue")?;
    let tmp = path.with_extension("enc.tmp");
    {
        use std::io::Write;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(encrypted.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path).context("Could not atomically replace MCP review queue")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_approval_phase_signals_and_drop_deny() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pending = PendingWriteApproval {
            request_id: "req_phase".into(),
            agent_id: "ag_1".into(),
            agent_name: "Agent".into(),
            agent_prefix: "wzmcp_12345678".into(),
            agent_color_index: 0,
            account_id: AccountId::first(),
            chat_id: "1@s.whatsapp.net".into(),
            chat_title: "Ada".into(),
            preview: McpWritePreview::SendMessage {
                text: "hello".into(),
                reply_to: None,
            },
            created_at: Instant::now(),
            timeout: Duration::from_secs(60),
            send_countdown_secs: 10,
            responder: Some(tx),
        };
        pending.countdown_started();
        assert_eq!(rx.try_recv().unwrap(), ApprovalSignal::CountdownStarted);
        let before = pending.created_at;
        pending.return_to_pending(before + Duration::from_secs(3));
        assert_eq!(rx.try_recv().unwrap(), ApprovalSignal::ReturnedToPending);
        assert!(pending.created_at > before);
        pending.resolve(ApprovalDecision::AllowOnce);
        assert_eq!(
            rx.try_recv().unwrap(),
            ApprovalSignal::Decision(ApprovalDecision::AllowOnce)
        );
        assert!(rx.try_recv().is_err());

        let (tx, mut rx) = mpsc::unbounded_channel();
        let pending = PendingWriteApproval {
            request_id: "req_drop".into(),
            agent_id: "ag_1".into(),
            agent_name: "Agent".into(),
            agent_prefix: "wzmcp_12345678".into(),
            agent_color_index: 0,
            account_id: AccountId::first(),
            chat_id: "1@s.whatsapp.net".into(),
            chat_title: "Ada".into(),
            preview: McpWritePreview::SendReaction {
                message_id: "m1".into(),
                emoji: "👍".into(),
                target_summary: None,
            },
            created_at: Instant::now(),
            timeout: Duration::from_secs(60),
            send_countdown_secs: 10,
            responder: Some(tx),
        };
        drop(pending);
        assert_eq!(
            rx.try_recv().unwrap(),
            ApprovalSignal::Decision(ApprovalDecision::Deny)
        );
        assert!(
            !McpWritePreview::SendReaction {
                message_id: "m1".into(),
                emoji: "👍".into(),
                target_summary: None,
            }
            .requires_send_countdown()
        );
        assert!(
            McpWritePreview::SendMessage {
                text: "hi".into(),
                reply_to: None,
            }
            .requires_send_countdown()
        );
    }

    #[test]
    fn encrypted_review_queue_round_trip_hides_message_bodies_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_review_queue.enc");
        let items = vec![QueuedWriteItem {
            id: "rev_1".into(),
            agent_id: "ag_1".into(),
            agent_name: "Claude Desktop".into(),
            agent_prefix: "wzmcp_12345678".into(),
            agent_color_index: 0,
            account_id: AccountId::first(),
            chat_id: "201001234567@s.whatsapp.net".into(),
            chat_title: "Ahmed".into(),
            preview: McpWritePreview::SendMessage {
                text: "Confidential salary update 42000".into(),
                reply_to: Some(QuotedPreview {
                    message_id: "m1".into(),
                    sender_name: "Ahmed".into(),
                    summary: "Let me know!".into(),
                    chat_id: None,
                }),
            },
            reason: QueueReason::PopupTimedOut,
            queued_at: 1_765_065_000,
            phone_relay: None,
        }];
        save_review_queue(&path, &items).unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(crate::archive::is_encrypted_blob(&on_disk));
        assert!(!on_disk.contains("Confidential salary update"));
        let loaded = load_review_queue(&path).unwrap();
        assert_eq!(loaded, items);
    }
}
