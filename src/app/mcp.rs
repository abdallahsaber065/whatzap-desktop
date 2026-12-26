//! Application-layer MCP & Webhook state, action handlers, write-approval
//! polling, and live WhatsApp event forwarding for outbound webhooks.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::backend::Command;
use crate::i18n::gettext;
use crate::mcp::approval::{
    ApprovalDecision, McpBatchPreviewItem, McpWritePreview, PendingWriteApproval, QueuedWriteItem,
    QuotedPreview,
};
use crate::mcp::audit::{AuditDecision, AuditEntry, AuditFilter, AuditSource};
use crate::mcp::auth::{generate_agent_key, generate_webhook_secret, random_id};
use crate::mcp::config::{
    ChatAccessLevel, ChatScopeMode, McpAgent, RateLimitConfig, WebhookChatScope, WebhookConfig,
    WebhookEventKind, WebhookNetworkMode, WebhookPayloadMode, WritePolicy,
};
use crate::mcp::protocol::serialize_message;
use crate::mcp::server::apply_granted_chat_access;
use crate::mcp::webhooks::{
    WebhookTestOutcome, WebhookTriggerEvent, unix_now, validate_webhook_url_syntax,
};
use crate::mcp::{McpBatchAction, McpMediaFile, McpReplyRef, McpWriteRequest};
use crate::model::{
    AccountId, Action, ChatId, ChatKind, Content, Dialog, McpQueueFilter, McpQueueTrust, McpSubTab,
    Message, Page, SettingsTab,
};

use super::App;

/// Quick filter chips for Settings -> MCP -> Chat Access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpChatListFilter {
    #[default]
    All,
    Restricted,
    ReadOnly,
    Blocked,
}

impl McpChatListFilter {
    pub const ALL: [Self; 4] = [Self::All, Self::Restricted, Self::ReadOnly, Self::Blocked];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Restricted => "Restricted",
            Self::ReadOnly => "Read-only",
            Self::Blocked => "Blocked",
        }
    }
}

/// Sub-filter for the Chats & Groups section in Settings -> MCP -> Chat Access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpChatKindFilter {
    #[default]
    All,
    Direct,
    Groups,
}

impl McpChatKindFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Direct, Self::Groups];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Direct => "Direct",
            Self::Groups => "Groups",
        }
    }
}

/// Which client config snippet is shown in Settings -> MCP -> Server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpSnippetMode {
    #[default]
    Http,
    Stdio,
}

/// Editable draft for the Create / Edit MCP Agent dialog.
#[derive(Clone, Debug)]
pub struct McpAgentDraft {
    pub editing_id: Option<String>,
    pub name: String,
    pub account_id: AccountId,
    pub enabled: bool,
    pub allow_read: bool,
    pub allow_media_download: bool,
    pub allow_write: bool,
    pub write_policy: WritePolicy,
    pub chat_scope: ChatScopeMode,
    pub read_per_min: u32,
    pub media_per_min: u32,
    pub write_per_min: u32,
}

impl Default for McpAgentDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            name: String::new(),
            account_id: AccountId::first(),
            enabled: true,
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllExceptBlocked,
            read_per_min: 60,
            media_per_min: 15,
            write_per_min: 15,
        }
    }
}

/// Editable draft for the Create / Edit Outbound Webhook dialog.
#[derive(Clone, Debug)]
pub struct McpWebhookDraft {
    pub editing_id: Option<String>,
    pub name: String,
    pub account_id: AccountId,
    pub url: String,
    pub enabled: bool,
    pub network_mode: WebhookNetworkMode,
    pub auth_mode: crate::mcp::config::WebhookAuthMode,
    pub auth_header_name: String,
    pub auth_token: String,
    pub show_auth_token: bool,
    pub payload_format: crate::mcp::config::WebhookPayloadFormat,
    pub events: BTreeSet<WebhookEventKind>,
    pub payload_mode: WebhookPayloadMode,
    /// `Some(agent_id)` links chat scope to that agent; `None` uses custom scope.
    pub linked_agent_id: Option<String>,
    pub custom_scope_mode: ChatScopeMode,
    pub include_direct: bool,
    pub include_groups: bool,
    pub include_channels: bool,
    pub from_me_filter: crate::mcp::config::WebhookDirectionFilter,
    pub only_with_media: bool,
    pub only_with_reply: bool,
    pub trigger_prefix: String,
    pub trigger_keywords_csv: String,
    pub trigger_keywords_all: bool,
    pub case_sensitive: bool,
    pub rate_limit_per_min: u32,
    pub aggregate_enabled: bool,
    pub aggregate_delay_secs: u32,
    pub typing_extend_enabled: bool,
    pub typing_extend_secs: u32,
}

impl Default for McpWebhookDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            name: String::new(),
            account_id: AccountId::first(),
            url: "http://127.0.0.1:8787/webhook".into(),
            enabled: true,
            network_mode: WebhookNetworkMode::LocalhostOnly,
            auth_mode: crate::mcp::config::WebhookAuthMode::None,
            auth_header_name: "X-API-Key".into(),
            auth_token: String::new(),
            show_auth_token: false,
            payload_format: crate::mcp::config::WebhookPayloadFormat::WhatZapStandard,
            events: [
                WebhookEventKind::MessageReceived,
                WebhookEventKind::ReactionReceived,
                WebhookEventKind::MentionReceived,
            ]
            .into_iter()
            .collect(),
            payload_mode: WebhookPayloadMode::Full,
            linked_agent_id: None,
            custom_scope_mode: ChatScopeMode::AllExceptBlocked,
            include_direct: true,
            include_groups: true,
            include_channels: false,
            from_me_filter: crate::mcp::config::WebhookDirectionFilter::All,
            only_with_media: false,
            only_with_reply: false,
            trigger_prefix: String::new(),
            trigger_keywords_csv: String::new(),
            trigger_keywords_all: false,
            case_sensitive: false,
            rate_limit_per_min: 60,
            aggregate_enabled: false,
            aggregate_delay_secs: 300,
            typing_extend_enabled: true,
            typing_extend_secs: 60,
        }
    }
}

/// Active delayed-send countdown for the single live inline proposal.
#[derive(Clone, Debug)]
pub struct InlineCountdown {
    pub request_id: String,
    pub started: Instant,
    pub duration: Duration,
    pub decision: ApprovalDecision,
}

impl InlineCountdown {
    pub fn remaining_secs(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.started);
        self.duration.saturating_sub(elapsed).as_secs().max(1)
    }

    pub fn remaining_fraction(&self, now: Instant) -> f32 {
        let total = self.duration.as_secs_f32().max(0.1);
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        (1.0 - elapsed / total).clamp(0.0, 1.0)
    }

    pub fn is_elapsed(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= self.duration
    }
}

/// One scheduled send batch from the persistent Review Queue.
#[derive(Clone, Debug)]
pub struct QueueSendSchedule {
    pub id: u64,
    pub item_ids: Vec<String>,
    pub started: Instant,
    pub duration: Duration,
    pub trust: Option<McpQueueTrust>,
}

impl QueueSendSchedule {
    pub fn remaining_secs(&self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.started);
        self.duration.saturating_sub(elapsed).as_secs().max(1)
    }

    pub fn is_elapsed(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= self.duration
    }
}

/// Transient UI state for MCP & Webhooks settings, the single live Write-Guard
/// proposal, and the dedicated Review Queue view.
pub struct McpUiState {
    pub sub_tab: McpSubTab,
    pub port_input: String,
    pub snippet_mode: McpSnippetMode,
    pub show_quick_connect: bool,
    /// `None` = Global rules (all agents & webhooks); `Some(agent_id)` = per-agent overrides.
    pub chat_scope_agent: Option<String>,
    pub chat_search: String,
    pub chat_filter: McpChatListFilter,
    pub chat_kind_filter: McpChatKindFilter,
    pub chat_list_limit: usize,
    pub channel_list_limit: usize,
    pub show_locked_chats_footer: bool,
    pub relay_chat_search: String,
    pub agent_draft: McpAgentDraft,
    pub webhook_draft: McpWebhookDraft,
    pub audit_filter: AuditFilter,
    pub audit_rows: Vec<AuditEntry>,
    pub audit_loaded: bool,
    pub audit_expanded_id: Option<i64>,
    /// Strictly at most ONE live write/access confirmation proposal at a time; concurrent
    /// or timed-out requests move automatically into the persistent Review Queue.
    pub active_approval: Option<PendingWriteApproval>,
    /// Active send countdown for `active_approval`, when the reader clicked approve.
    pub inline_countdown: Option<InlineCountdown>,
    /// Secondary actions menu expanded on the inline message proposal.
    pub inline_menu_open: bool,
    /// Scheduled Review Queue sends waiting out their countdown.
    pub queue_schedules: Vec<QueueSendSchedule>,
    pub queue_schedule_seq: u64,
    /// Per-row `(chat_id, selected, chosen_level)` state for the live bulk AccessRequest popup (default all selected).
    pub access_draft_choices: Vec<(ChatId, bool, ChatAccessLevel)>,
    /// Request id the live access choices belong to.
    pub access_draft_request: Option<String>,
    /// Per-queued-item `(chat_id, selected, chosen_level)` state for bulk AccessRequest cards in Review Queue.
    pub queue_access_choices: HashMap<String, Vec<(ChatId, bool, ChatAccessLevel)>>,
    pub queue_filter: McpQueueFilter,
    pub queue_search: String,
    pub queue_agent_filter: Option<String>,
    pub queue_selected: HashSet<String>,
    pub queue_sort_oldest_first: bool,
    /// Inline message editor state for a Review Queue card: `(item_id, draft_text)`.
    pub queue_editing: Option<(String, String)>,
    pub webhook_test_results: HashMap<String, WebhookTestOutcome>,
    pub copied_feedback_until: Option<Instant>,
}

impl Default for McpUiState {
    fn default() -> Self {
        Self {
            sub_tab: McpSubTab::Server,
            port_input: crate::mcp::config::DEFAULT_MCP_PORT.to_string(),
            snippet_mode: McpSnippetMode::Http,
            show_quick_connect: false,
            chat_scope_agent: None,
            chat_search: String::new(),
            chat_filter: McpChatListFilter::All,
            chat_kind_filter: McpChatKindFilter::All,
            chat_list_limit: 50,
            channel_list_limit: 30,
            show_locked_chats_footer: false,
            relay_chat_search: String::new(),
            agent_draft: McpAgentDraft::default(),
            webhook_draft: McpWebhookDraft::default(),
            audit_filter: AuditFilter::default(),
            audit_rows: Vec::new(),
            audit_loaded: false,
            audit_expanded_id: None,
            active_approval: None,
            inline_countdown: None,
            inline_menu_open: false,
            queue_schedules: Vec::new(),
            queue_schedule_seq: 0,
            access_draft_choices: Vec::new(),
            access_draft_request: None,
            queue_access_choices: HashMap::new(),
            queue_filter: McpQueueFilter::All,
            queue_search: String::new(),
            queue_agent_filter: None,
            queue_selected: HashSet::new(),
            queue_sort_oldest_first: false,
            queue_editing: None,
            webhook_test_results: HashMap::new(),
            copied_feedback_until: None,
        }
    }
}

/// Cloneable snapshot used by conversation and overlay renderers.
#[derive(Clone)]
pub struct InlineProposalSnapshot {
    pub request_id: String,
    pub agent_name: String,
    pub agent_prefix: String,
    pub agent_color_index: usize,
    pub account_id: AccountId,
    pub chat_id: ChatId,
    pub chat_title: String,
    pub preview: McpWritePreview,
    pub countdown_remaining: Option<(u64, f32)>,
    pub menu_open: bool,
}

fn reply_ref_from_preview(reply: &Option<QuotedPreview>) -> Option<McpReplyRef> {
    reply.as_ref().map(|q| McpReplyRef {
        message_id: q.message_id.clone(),
        chat_id: q.chat_id.clone(),
    })
}

fn media_files_from_preview(files: &[crate::mcp::approval::MediaPreviewItem]) -> Vec<McpMediaFile> {
    files
        .iter()
        .map(|file| McpMediaFile {
            path: std::path::PathBuf::from(&file.path),
            as_document: file.as_document,
        })
        .collect()
}

fn batch_action_from_preview(item: &McpBatchPreviewItem) -> McpBatchAction {
    match item {
        McpBatchPreviewItem::SendMessage { text, reply_to } => McpBatchAction::SendMessage {
            text: text.clone(),
            reply_to: reply_ref_from_preview(reply_to),
        },
        McpBatchPreviewItem::SendMedia {
            files,
            caption,
            reply_to,
            view_once,
        } => McpBatchAction::SendMedia {
            files: media_files_from_preview(files),
            caption: caption.clone(),
            reply_to: reply_ref_from_preview(reply_to),
            view_once: *view_once,
        },
        McpBatchPreviewItem::SendReaction {
            message_id, emoji, ..
        } => McpBatchAction::SendReaction {
            message_id: message_id.clone(),
            emoji: emoji.clone(),
        },
    }
}

fn mcp_request_from_preview(
    chat_id: &str,
    preview: &McpWritePreview,
) -> Result<McpWriteRequest, String> {
    Ok(match preview {
        McpWritePreview::SendMessage { text, reply_to } => McpWriteRequest::SendMessage {
            chat_id: chat_id.to_owned(),
            text: text.clone(),
            reply_to: reply_ref_from_preview(reply_to),
        },
        McpWritePreview::SendMedia {
            files,
            caption,
            reply_to,
            view_once,
        } => McpWriteRequest::SendMedia {
            chat_id: chat_id.to_owned(),
            files: media_files_from_preview(files),
            caption: caption.clone(),
            reply_to: reply_ref_from_preview(reply_to),
            view_once: *view_once,
        },
        McpWritePreview::SendReaction {
            message_id, emoji, ..
        } => McpWriteRequest::SendReaction {
            chat_id: chat_id.to_owned(),
            message_id: message_id.clone(),
            emoji: emoji.clone(),
        },
        McpWritePreview::ForwardMessages {
            from_chat_id,
            messages,
            to_chats,
            strip_forward_tag,
            ..
        } => McpWriteRequest::ForwardMessages {
            from_chat_id: from_chat_id.clone(),
            message_ids: messages.iter().map(|m| m.message_id.clone()).collect(),
            to_chats: to_chats.iter().map(|chat| chat.chat_id.clone()).collect(),
            strip_forward_tag: *strip_forward_tag,
        },
        McpWritePreview::SendBatch { actions } => McpWriteRequest::SendBatch {
            chat_id: chat_id.to_owned(),
            actions: actions.iter().map(batch_action_from_preview).collect(),
        },
            McpWritePreview::ScheduleMessage {
                text,
                send_at,
                allow_local_fallback,
            } => McpWriteRequest::ScheduleMessage {
                chat_id: chat_id.to_owned(),
                text: text.clone(),
                send_at: *send_at,
                allow_local_fallback: *allow_local_fallback,
            },
            McpWritePreview::CancelScheduledMessage {
                message_id,
                reveal_key_id,
                ..
            } => McpWriteRequest::CancelScheduledMessage {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                reveal_key_id: reveal_key_id.clone(),
            },
            McpWritePreview::EditMessage {
                message_id, text, ..
            } => McpWriteRequest::EditMessage {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                text: text.clone(),
            },
            McpWritePreview::DeleteMessage {
                message_id,
                for_everyone,
                ..
            } => McpWriteRequest::DeleteMessage {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                for_everyone: *for_everyone,
            },
            McpWritePreview::ForwardMessage {
                from_chat_id,
                message_id,
                ..
            } => McpWriteRequest::ForwardMessage {
                from_chat_id: from_chat_id.clone(),
                message_id: message_id.clone(),
                to_chat_id: chat_id.to_owned(),
            },
            McpWritePreview::StarMessage {
                message_id,
                starred,
                ..
            } => McpWriteRequest::StarMessage {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                starred: *starred,
            },
            McpWritePreview::PinMessage {
                message_id, pinned, ..
            } => McpWriteRequest::PinMessage {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                pinned: *pinned,
            },
            McpWritePreview::SendPoll {
                question,
                options,
                allow_multiple,
            } => McpWriteRequest::SendPoll {
                chat_id: chat_id.to_owned(),
                question: question.clone(),
                options: options.clone(),
                allow_multiple: *allow_multiple,
            },
            McpWritePreview::VotePoll {
                message_id,
                option_indices,
                ..
            } => McpWriteRequest::VotePoll {
                chat_id: chat_id.to_owned(),
                message_id: message_id.clone(),
                option_indices: option_indices.clone(),
            },
            McpWritePreview::SetChatState {
                pinned,
                archived,
                favorite,
                muted_until,
            } => McpWriteRequest::SetChatState {
                chat_id: chat_id.to_owned(),
                pinned: *pinned,
                archived: *archived,
                favorite: *favorite,
                muted_until: *muted_until,
            },
            McpWritePreview::PublishStatus {
                text,
                background_argb,
            } => McpWriteRequest::PublishStatus {
                text: text.clone(),
                background_argb: *background_argb,
            },
            McpWritePreview::LikeStatus {
                status_id,
                sender_id,
                like,
            } => McpWriteRequest::LikeStatus {
                status_id: status_id.clone(),
                sender_id: sender_id.clone(),
                like: *like,
            },
            McpWritePreview::DeleteStatus { status_id } => McpWriteRequest::DeleteStatus {
                status_id: status_id.clone(),
            },
        McpWritePreview::AccessRequest { .. } => {
            return Err("Access requests are resolved without a send command".into());
        }
    })
}

impl App {
    /// Chats in `account` with a live waiting approval target.
    pub(crate) fn mcp_pending_chat_ids(&self, account: &AccountId) -> Vec<ChatId> {
        self.mcp_ui
            .active_approval
            .as_ref()
            .filter(|req| req.account_id == *account)
            .map(|req| req.preview.target_chat_ids(&req.chat_id))
            .unwrap_or_default()
    }

    /// Whether a chat row should show the waiting-approval badge.
    /// Concise chat-list preview text when an AI agent has a live proposal or
    /// Review Queue item waiting for `chat_id` on the active account.
    pub(crate) fn pending_ai_preview_for_chat(&self, chat_id: &str) -> Option<String> {
        if self.app_lock.is_locked() {
            return None;
        }
        let account_id = &self.account().id;
        if let Some(ref req) = self.mcp_ui.active_approval
            && &req.account_id == account_id
            && req.chat_id == chat_id
            && !req.preview.is_access_request()
        {
            let summary = req.preview.short_summary();
            return Some(
                gettext(self.locale, "{agent} wants to send: {summary}")
                    .replace("{agent}", &req.agent_name)
                    .replace("{summary}", &summary),
            );
        }
        let queue = self.mcp.review_queue_snapshot();
        if let Some(item) = queue.iter().find(|i| {
            &i.account_id == account_id
                && i.chat_id == chat_id
                && !i.preview.is_access_request()
        }) {
            let summary = item.preview.short_summary();
            return Some(
                gettext(self.locale, "{agent} wants to send: {summary}")
                    .replace("{agent}", &item.agent_name)
                    .replace("{summary}", &summary),
            );
        }
        None
    }

    pub(crate) fn mcp_pending_for_chat(&self, account: &AccountId, chat: &str) -> bool {
        self.mcp_pending_chat_ids(account)
            .iter()
            .any(|id| id == chat)
    }

    /// Active inline proposal snapshot for a visible chat, excluding modal-only access panels.
    pub(crate) fn mcp_inline_proposal(
        &self,
        account: &AccountId,
        chat: &str,
    ) -> Option<(InlineProposalSnapshot, bool)> {
        let req = self.mcp_ui.active_approval.as_ref()?;
        if req.account_id != *account || req.chat_id != chat || req.preview.is_access_request() {
            return None;
        }
        let now = Instant::now();
        let countdown = self
            .mcp_ui
            .inline_countdown
            .as_ref()
            .filter(|cd| cd.request_id == req.request_id && !cd.is_elapsed(now));
        Some((
            InlineProposalSnapshot {
                request_id: req.request_id.clone(),
                agent_name: req.agent_name.clone(),
                agent_prefix: req.agent_prefix.clone(),
                agent_color_index: req.agent_color_index,
                account_id: req.account_id.clone(),
                chat_id: req.chat_id.clone(),
                chat_title: req.chat_title.clone(),
                preview: req.preview.clone(),
                countdown_remaining: countdown
                    .map(|cd| (cd.remaining_secs(now), cd.remaining_fraction(now))),
                menu_open: self.mcp_ui.inline_menu_open,
            },
            req.preview.is_reaction(),
        ))
    }

    /// Registers every active account's backend channel with `self.mcp`.
    pub(crate) fn register_all_mcp_accounts(&self) {
        for account in &self.accounts {
            self.mcp
                .register_account(account.id.clone(), account.backend.command_sender());
        }
    }

    /// Re-checks app lock, account linkage, chat existence/locks, and write
    /// policy before a delayed send or immediate inline send is resolved.
    fn mcp_inline_targets_safe(&self, req: &PendingWriteApproval) -> bool {
        if self.app_lock.is_locked() {
            return false;
        }
        let Some(account) = self.accounts.iter().find(|a| a.id == req.account_id) else {
            return false;
        };
        if !account.is_linked() && account.chats.is_empty() {
            return false;
        }
        if req.preview.is_access_request() {
            return true;
        }
        let cfg = self.mcp.config_snapshot();
        let Some(agent) = cfg.agent(&req.agent_id) else {
            return false;
        };
        let mut targets = req.preview.target_chat_ids(&req.chat_id);
        targets.sort();
        targets.dedup();
        for id in &targets {
            let Some(chat) = account.chats.iter().find(|chat| chat.id == *id) else {
                return false;
            };
            if chat.locked {
                return false;
            }
            if matches!(
                crate::mcp::policy::check_write(&cfg, agent, id, chat.locked, false),
                crate::mcp::policy::WriteDecision::Deny(_)
            ) {
                return false;
            }
        }
        let reply_sources: Vec<&str> = match &req.preview {
            McpWritePreview::SendMessage { reply_to, .. }
            | McpWritePreview::SendMedia { reply_to, .. } => reply_to
                .as_ref()
                .and_then(|q| q.chat_id.as_deref())
                .into_iter()
                .collect(),
            McpWritePreview::SendBatch { actions } => actions
                .iter()
                .filter_map(|action| match action {
                    McpBatchPreviewItem::SendMessage { reply_to, .. }
                    | McpBatchPreviewItem::SendMedia { reply_to, .. } => {
                        reply_to.as_ref().and_then(|q| q.chat_id.as_deref())
                    }
                    McpBatchPreviewItem::SendReaction { .. } => None,
                })
                .collect(),
            McpWritePreview::ForwardMessages { from_chat_id, .. } => vec![from_chat_id.as_str()],
            _ => Vec::new(),
        };
        for source in reply_sources {
            if targets.iter().any(|target| target == source) {
                continue;
            }
            let Some(chat) = account.chats.iter().find(|chat| chat.id == source) else {
                return false;
            };
            if chat.locked
                || crate::mcp::policy::check_chat_read(&cfg, agent, source, chat.locked, false)
                    .is_err()
            {
                return false;
            }
        }
        true
    }

    /// Cancels any live proposal and scheduled queue sends bound to an account
    /// that was unlinked or removed.
    pub(crate) fn cancel_mcp_for_account(&mut self, account_id: &AccountId) {
        if self
            .mcp_ui
            .active_approval
            .as_ref()
            .is_some_and(|req| &req.account_id == account_id)
        {
            self.mcp_ui.inline_countdown = None;
            self.mcp_ui.inline_menu_open = false;
            self.mcp_ui.access_draft_choices.clear();
            self.mcp_ui.access_draft_request = None;
            if let Some(mut req) = self.mcp_ui.active_approval.take() {
                req.resolve(ApprovalDecision::Deny);
            }
        }
        let removed_ids: std::collections::HashSet<String> = self
            .mcp
            .review_queue_snapshot()
            .into_iter()
            .filter(|item| &item.account_id == account_id)
            .map(|item| item.id)
            .collect();
        self.mcp_ui.queue_schedules.retain_mut(|schedule| {
            schedule.item_ids.retain(|id| !removed_ids.contains(id));
            !schedule.item_ids.is_empty()
        });
    }

    fn cancel_queue_schedule_item(&mut self, item_id: &str) {
        self.mcp_ui.queue_schedules.retain_mut(|schedule| {
            schedule.item_ids.retain(|id| id != item_id);
            !schedule.item_ids.is_empty()
        });
    }

    /// Tells the webhook wait-and-combine windows who is typing and which
    /// chats are locked, across every linked account. Locked chats are only
    /// gathered while a window is open, since that is all they guard.
    fn publish_live_chats(&self) {
        let live = self.mcp.live_chats();
        let mut typing = std::collections::HashSet::new();
        for account in &self.accounts {
            for (chat, typers) in &account.typing {
                if !typers.is_empty() {
                    typing.insert((account.id.as_str().to_owned(), chat.clone()));
                }
            }
        }
        let mut locked = std::collections::HashSet::new();
        if live.pending() > 0 {
            for account in &self.accounts {
                for chat in account.chats.iter().filter(|c| c.locked) {
                    locked.insert((account.id.as_str().to_owned(), chat.id.clone()));
                }
            }
        }
        if live.pending() > 0 || live.typing_differs(&typing) {
            live.publish(typing, locked);
        }
    }

    /// Runs once per UI frame inside `App::tick`.
    pub(crate) fn tick_mcp(&mut self, ctx: &egui::Context) {
        self.mcp.set_app_locked(self.app_lock.is_locked());
        self.mcp.flush_dirty_config();
        self.publish_live_chats();

        // Drain newly arrived write/access approval requests from the MCP server.
        // Strictly one popup is shown at a time; any overflow is routed directly
        // into the Review Queue so the agent receives a clear `queued_for_review` reply.
        let newly_arrived = self.mcp.drain_approvals();
        if !newly_arrived.is_empty() {
            let needs_notify = !self.window_focused || self.window_hidden;
            let locked = self.app_lock.is_locked();
            for mut req in newly_arrived {
                if self.mcp_ui.active_approval.is_some() {
                    req.resolve(ApprovalDecision::MoveToQueue);
                    continue;
                }
                if needs_notify {
                    let title = if locked {
                        gettext(self.locale, "Agent approval waiting").into_owned()
                    } else if req.preview.is_access_request() {
                        gettext(self.locale, "MCP chat access request").into_owned()
                    } else {
                        gettext(self.locale, "MCP write approval needed").into_owned()
                    };
                    let body = if locked {
                        title.clone()
                    } else {
                        format!(
                            "{} -> {}: {}",
                            req.agent_name,
                            req.chat_title,
                            req.preview.short_summary()
                        )
                    };
                    let waker = self.waker.clone();
                    let sound = self.settings.mention_sound.clone();
                    self.notifications.show(
                        self.locale,
                        title,
                        body,
                        None,
                        sound,
                        crate::notify::NotificationTarget {
                            account: req.account_id.clone(),
                            chat: req.chat_id.clone(),
                            message: None,
                            kind: crate::notify::NotificationTargetKind::Message,
                        },
                        std::sync::Arc::clone(&self.notification_opens),
                        move || waker.wake(),
                        false,
                    );
                    self.wants_attention = true;
                }
                if let McpWritePreview::AccessRequest { ref chats, .. } = req.preview {
                    // Default-all checked for rapid, frictionless approval.
                    self.mcp_ui.access_draft_choices = chats
                        .iter()
                        .map(|c| (c.chat_id.clone(), true, c.requested_level))
                        .collect();
                    self.mcp_ui.access_draft_request = Some(req.request_id.clone());
                } else {
                    self.mcp_ui.access_draft_choices.clear();
                    self.mcp_ui.access_draft_request = None;
                }
                let visible = !locked
                    && req.account_id == self.account().id
                    && matches!(
                        self.page,
                        crate::model::Page::Chats | crate::model::Page::Calls
                    )
                    && self.open_chat.as_deref() == Some(req.chat_id.as_str())
                    && !req.preview.is_access_request();
                if !needs_notify && !visible {
                    let said = if req.preview.is_access_request() {
                        gettext(self.locale, "Agent requests chat access").into_owned()
                    } else if locked {
                        gettext(self.locale, "Agent approval waiting").into_owned()
                    } else if req.preview.is_reaction() {
                        gettext(self.locale, "Agent wants to react in {chat}")
                            .replace("{chat}", &req.chat_title)
                    } else {
                        gettext(self.locale, "Agent wants to send a message in {chat}")
                            .replace("{chat}", &req.chat_title)
                    };
                    self.toast(said);
                }
                self.mcp_ui.inline_menu_open = false;
                self.mcp_ui.inline_countdown = None;
                self.mcp_ui.active_approval = Some(req);
            }
        }

        let now = Instant::now();
        // Complete or cancel an active delayed-send countdown.
        if let Some(countdown) = self.mcp_ui.inline_countdown.clone() {
            let matches = self
                .mcp_ui
                .active_approval
                .as_ref()
                .is_some_and(|req| req.request_id == countdown.request_id);
            if !matches {
                self.mcp_ui.inline_countdown = None;
            } else if countdown.is_elapsed(now) {
                self.mcp_ui.inline_countdown = None;
                let safe = self
                    .mcp_ui
                    .active_approval
                    .as_ref()
                    .is_some_and(|req| self.mcp_inline_targets_safe(req));
                if safe {
                    if let Some(mut req) = self.mcp_ui.active_approval.take() {
                        let chat = req.chat_title.clone();
                        req.resolve(countdown.decision.clone());
                        self.mcp_ui.access_draft_choices.clear();
                        self.mcp_ui.access_draft_request = None;
                        self.toast(gettext(self.locale, "Sent to {chat}").replace("{chat}", &chat));
                    }
                } else if self.app_lock.is_locked() {
                    if let Some(req) = self.mcp_ui.active_approval.as_mut() {
                        req.return_to_pending(now);
                    }
                    self.toast(
                        gettext(self.locale, "Send cancelled; approval is pending again")
                            .into_owned(),
                    );
                } else if let Some(mut req) = self.mcp_ui.active_approval.take() {
                    self.mcp_ui.access_draft_choices.clear();
                    self.mcp_ui.access_draft_request = None;
                    req.resolve(ApprovalDecision::MoveToQueue);
                    self.toast(
                        gettext(self.locale, "Send cancelled; moved to Review Queue").into_owned(),
                    );
                }
                self.mcp_ui.inline_menu_open = false;
            }
        }

        // When the single active proposal times out, move it into the persistent
        // Review Queue (and notify the AI agent not to resend).
        let counting = self.mcp_ui.inline_countdown.is_some();
        if !counting
            && self
                .mcp_ui
                .active_approval
                .as_ref()
                .is_some_and(|req| req.is_expired(now))
            && let Some(mut expired) = self.mcp_ui.active_approval.take()
        {
            let agent = expired.agent_name.clone();
            expired.resolve(ApprovalDecision::TimedOutToQueue);
            self.mcp_ui.inline_menu_open = false;
            self.toast(
                gettext(
                    self.locale,
                    "{agent} request timed out and moved to Review Queue",
                )
                .replace("{agent}", &agent),
            );
        }
        if let Some(cd) = self.mcp_ui.inline_countdown.clone() {
            let remain = cd
                .duration
                .saturating_sub(now.saturating_duration_since(cd.started));
            ctx.request_repaint_after(remain.min(Duration::from_millis(100)));
        } else if self.mcp_ui.active_approval.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        // Complete scheduled Review Queue sends after their countdown.
        let finished: Vec<(Vec<String>, Option<McpQueueTrust>)> = {
            let mut done = Vec::new();
            self.mcp_ui.queue_schedules.retain(|schedule| {
                if schedule.is_elapsed(now) {
                    done.push((schedule.item_ids.clone(), schedule.trust));
                    false
                } else {
                    true
                }
            });
            done
        };
        for (ids, trust) in finished {
            let mut sent = 0usize;
            for id in ids {
                if let Some(item) = self.mcp.take_review_queue_item(&id) {
                    match self.execute_queued_item(&item, trust) {
                        Ok(()) => sent += 1,
                        Err(error) => self.toast_error(error),
                    }
                }
            }
            if sent > 0 {
                self.toast(
                    crate::i18n::ngettext(
                        self.locale,
                        "Sent {count} queued request",
                        "Sent {count} queued requests",
                        sent as u32,
                    )
                    .replace("{count}", &sent.to_string()),
                );
            }
        }
        if !self.mcp_ui.queue_schedules.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        // Drain completed webhook test deliveries.
        for outcome in self.mcp.drain_webhook_test_results() {
            if outcome.ok {
                self.toast(outcome.message.clone());
            } else {
                self.toast_error(format!("Webhook test failed: {}", outcome.message));
            }
            self.mcp_ui
                .webhook_test_results
                .insert(outcome.webhook_id.clone(), outcome);
            if self.mcp_ui.sub_tab == McpSubTab::AccessLog {
                self.mcp_ui.audit_loaded = false;
            }
        }
    }

    /// Handles all `Action::Mcp*` variants cleanly after the frame.
    pub(crate) fn apply_mcp_action(&mut self, action: Action, _ctx: &egui::Context) -> bool {
        match action {
            Action::McpSelectSubTab(tab) => {
                self.mcp_ui.sub_tab = tab;
                if tab == McpSubTab::AccessLog {
                    self.refresh_mcp_audit_log();
                }
            }
            Action::McpSetEnabled(enabled) => {
                self.mcp.update_config(|cfg| cfg.enabled = enabled);
                self.mcp_ui.port_input = self.mcp.config_snapshot().port.to_string();
                let msg = if enabled {
                    gettext(self.locale, "Local MCP server enabled")
                } else {
                    gettext(self.locale, "Local MCP server stopped")
                };
                self.toast(msg.into_owned());
            }
            Action::McpSetPort(port) => {
                if port < 1024 {
                    self.toast_error(
                        gettext(self.locale, "Choose a local port between 1024 and 65535")
                            .into_owned(),
                    );
                } else {
                    self.mcp.update_config(|cfg| cfg.port = port);
                    self.mcp_ui.port_input = port.to_string();
                    self.toast(
                        gettext(self.locale, "MCP port updated to {port}")
                            .replace("{port}", &port.to_string()),
                    );
                }
            }
            Action::McpSetPauseWhenLocked(pause) => {
                self.mcp.update_config(|cfg| cfg.pause_when_locked = pause);
            }
            Action::McpSetLogPreviews(allow) => {
                self.mcp
                    .update_config(|cfg| cfg.log_message_previews = allow);
            }
            Action::McpSetApprovalTimeout(secs) => {
                self.mcp
                    .update_config(|cfg| cfg.approval_timeout_secs = secs.clamp(15, 300));
            }
            Action::McpSetSendCountdown(secs) => {
                self.mcp.update_config(|cfg| {
                    cfg.send_countdown_secs = secs.min(crate::mcp::config::MAX_SEND_COUNTDOWN_SECS);
                });
            }
            Action::McpInlineApprove { request_id } => {
                let Some(req) = self.mcp_ui.active_approval.as_ref() else {
                    return true;
                };
                if req.request_id != request_id {
                    return true;
                }
                if req.preview.is_access_request() {
                    let grants: Vec<(ChatId, ChatAccessLevel)> = self
                        .mcp_ui
                        .access_draft_choices
                        .iter()
                        .filter(|(_, selected, _)| *selected)
                        .map(|(id, _, level)| (id.clone(), *level))
                        .collect();
                    if let Some(mut req) = self.mcp_ui.active_approval.take() {
                        self.mcp_ui.access_draft_choices.clear();
                        self.mcp_ui.access_draft_request = None;
                        let decision = if grants.is_empty() {
                            ApprovalDecision::Deny
                        } else {
                            ApprovalDecision::GrantChats(grants)
                        };
                        req.resolve(decision);
                    }
                    return true;
                }
                if !self.mcp_inline_targets_safe(req) {
                    if self.app_lock.is_locked() {
                        self.toast(
                            gettext(self.locale, "Send cancelled; approval is pending again")
                                .into_owned(),
                        );
                    } else if let Some(mut req) = self.mcp_ui.active_approval.take() {
                        req.resolve(ApprovalDecision::MoveToQueue);
                        self.toast(
                            gettext(self.locale, "Send blocked; moved to Review Queue")
                                .into_owned(),
                        );
                    }
                    return true;
                }
                if req.preview.is_reaction() || req.send_countdown_secs == 0 {
                    if let Some(mut req) = self.mcp_ui.active_approval.take() {
                        self.mcp_ui.access_draft_choices.clear();
                        self.mcp_ui.access_draft_request = None;
                        let said = if req.preview.is_reaction() {
                            gettext(self.locale, "Reaction sent").into_owned()
                        } else {
                            gettext(self.locale, "Sent to {chat}")
                                .replace("{chat}", &req.chat_title)
                        };
                        req.resolve(ApprovalDecision::AllowOnce);
                        self.toast(said);
                    }
                } else if self.mcp_ui.inline_countdown.is_none() {
                    let secs = req.send_countdown_secs;
                    req.countdown_started();
                    self.mcp_ui.inline_countdown = Some(InlineCountdown {
                        request_id: request_id.clone(),
                        started: Instant::now(),
                        duration: Duration::from_secs(secs),
                        decision: ApprovalDecision::AllowOnce,
                    });
                    self.mcp_ui.inline_menu_open = false;
                }
            }
            Action::McpInlineUndo { request_id } => {
                if self
                    .mcp_ui
                    .inline_countdown
                    .as_ref()
                    .is_some_and(|countdown| countdown.request_id == request_id)
                {
                    self.mcp_ui.inline_countdown = None;
                    if let Some(req) = self.mcp_ui.active_approval.as_mut()
                        && req.request_id == request_id
                    {
                        req.return_to_pending(Instant::now());
                    }
                    self.toast(
                        gettext(self.locale, "Send undone; approval is pending again").into_owned(),
                    );
                }
            }
            Action::McpInlineToggleMenu { open } => {
                self.mcp_ui.inline_menu_open = open;
            }
            Action::McpKillSwitch => {
                self.mcp.update_config(|cfg| {
                    cfg.enabled = false;
                    for wh in &mut cfg.webhooks {
                        wh.enabled = false;
                    }
                });
                self.mcp_ui.inline_countdown = None;
                self.mcp_ui.inline_menu_open = false;
                self.mcp_ui.access_draft_choices.clear();
                self.mcp_ui.access_draft_request = None;
                self.mcp_ui.queue_schedules.clear();
                if let Some(mut req) = self.mcp_ui.active_approval.take() {
                    req.resolve(ApprovalDecision::Deny);
                }
                self.mcp.clear_popup_active();
                self.toast(
                    gettext(
                        self.locale,
                        "Kill switch engaged: MCP server stopped, webhooks paused, active prompt denied.",
                    )
                    .into_owned(),
                );
            }
            Action::McpOpenAgentDialog(editing_id) => {
                if let Some(ref id) = editing_id
                    && let Some(existing) = self.mcp.config_snapshot().agent(id).cloned()
                {
                    self.mcp_ui.agent_draft = McpAgentDraft {
                        editing_id: Some(existing.id),
                        name: existing.name,
                        account_id: existing.account_id,
                        enabled: existing.enabled,
                        allow_read: existing.allow_read,
                        allow_media_download: existing.allow_media_download,
                        allow_write: existing.allow_write,
                        write_policy: existing.write_policy,
                        chat_scope: existing.chat_scope,
                        read_per_min: existing.rate_limit.read_per_min,
                        media_per_min: existing.rate_limit.media_per_min,
                        write_per_min: existing.rate_limit.write_per_min,
                    };
                } else {
                    self.mcp_ui.agent_draft = McpAgentDraft {
                        account_id: self.account().id.clone(),
                        ..Default::default()
                    };
                }
                self.dialog = Some(Dialog::McpEditAgent(editing_id));
            }
            Action::McpSaveAgentDraft => {
                let draft = self.mcp_ui.agent_draft.clone();
                let name = draft.name.trim().to_string();
                if name.is_empty() {
                    self.toast_error(
                        gettext(self.locale, "Enter a name for this agent").into_owned(),
                    );
                    return true;
                }
                if let Some(ref editing_id) = draft.editing_id {
                    self.mcp.update_config(|cfg| {
                        if let Some(agent) = cfg.agent_mut(editing_id) {
                            agent.name = name.clone();
                            agent.account_id = draft.account_id.clone();
                            agent.enabled = draft.enabled;
                            agent.allow_read = draft.allow_read;
                            agent.allow_media_download = draft.allow_media_download;
                            agent.allow_write = draft.allow_write;
                            agent.write_policy = draft.write_policy;
                            agent.chat_scope = draft.chat_scope;
                            agent.rate_limit = RateLimitConfig {
                                read_per_min: draft.read_per_min.max(1),
                                media_per_min: draft.media_per_min.max(1),
                                write_per_min: draft.write_per_min.max(1),
                            };
                        }
                    });
                    self.dialog = None;
                    self.toast(gettext(self.locale, "Agent updated").into_owned());
                } else {
                    match generate_agent_key() {
                        Ok(generated) => {
                            let agent = McpAgent {
                                id: random_id("ag"),
                                name: name.clone(),
                                account_id: draft.account_id,
                                enabled: draft.enabled,
                                key_prefix: generated.prefix,
                                key_hmac: generated.key_hmac,
                                allow_read: draft.allow_read,
                                allow_media_download: draft.allow_media_download,
                                allow_write: draft.allow_write,
                                write_policy: draft.write_policy,
                                chat_scope: draft.chat_scope,
                                allowed_chats: Default::default(),
                                chat_overrides: Default::default(),
                                auto_approved_chats: Default::default(),
                                rate_limit: RateLimitConfig {
                                    read_per_min: draft.read_per_min.max(1),
                                    media_per_min: draft.media_per_min.max(1),
                                    write_per_min: draft.write_per_min.max(1),
                                },
                                created_at: unix_now(),
                                last_used_at: None,
                                expires_at: None,
                            };
                            let endpoint = self.mcp.config_snapshot().endpoint_url();
                            self.mcp.update_config(|cfg| cfg.agents.push(agent));
                            self.dialog = Some(Dialog::McpRevealSecret {
                                title: format!("API key for {name}"),
                                subtitle: gettext(
                                    self.locale,
                                    "Copy this key now. For your security, WhatZap Desktop stores only a salted HMAC digest and will never show this key again.",
                                )
                                .into_owned(),
                                secret: (*generated.raw_key).clone(),
                                endpoint: Some(endpoint),
                                is_webhook: false,
                            });
                        }
                        Err(err) => {
                            self.toast_error(format!("Could not generate key: {err:#}"));
                        }
                    }
                }
            }
            Action::McpToggleAgentEnabled { agent_id, enabled } => {
                self.mcp.update_config(|cfg| {
                    if let Some(a) = cfg.agent_mut(&agent_id) {
                        a.enabled = enabled;
                    }
                });
            }
            Action::McpRotateAgentKey(agent_id) => match generate_agent_key() {
                Ok(generated) => {
                    let mut agent_name = String::new();
                    let endpoint = self.mcp.config_snapshot().endpoint_url();
                    self.mcp.update_config(|cfg| {
                        if let Some(a) = cfg.agent_mut(&agent_id) {
                            agent_name = a.name.clone();
                            a.key_prefix = generated.prefix;
                            a.key_hmac = generated.key_hmac;
                        }
                    });
                    if !agent_name.is_empty() {
                        self.dialog = Some(Dialog::McpRevealSecret {
                            title: format!("Rotated API key for {agent_name}"),
                            subtitle: gettext(
                                self.locale,
                                "The previous key is immediately revoked. Copy this new key now — it will not be shown again.",
                            )
                            .into_owned(),
                            secret: (*generated.raw_key).clone(),
                            endpoint: Some(endpoint),
                            is_webhook: false,
                        });
                    }
                }
                Err(err) => self.toast_error(format!("Could not rotate key: {err:#}")),
            },
            Action::McpDeleteAgent(agent_id) => {
                self.mcp.update_config(|cfg| {
                    cfg.agents.retain(|a| a.id != agent_id);
                });
                if self.mcp_ui.chat_scope_agent.as_deref() == Some(agent_id.as_str()) {
                    self.mcp_ui.chat_scope_agent = None;
                }
                self.toast(gettext(self.locale, "Agent removed").into_owned());
            }
            Action::McpSetGlobalChatRule {
                account_id,
                chat_id,
                level,
            } => {
                self.mcp.update_config(|cfg| {
                    cfg.set_global_chat_level(&account_id, chat_id, level);
                });
            }
            Action::McpSetAgentChatRule {
                agent_id,
                chat_id,
                level,
            } => {
                self.mcp.update_config(|cfg| {
                    if let Some(agent) = cfg.agent_mut(&agent_id) {
                        if level == ChatAccessLevel::Full {
                            agent.chat_overrides.remove(&chat_id);
                        } else {
                            agent.chat_overrides.insert(chat_id, level);
                        }
                    }
                });
            }
            Action::McpToggleAgentAllowlistChat {
                agent_id,
                chat_id,
                allowed,
            } => {
                self.mcp.update_config(|cfg| {
                    if let Some(agent) = cfg.agent_mut(&agent_id) {
                        if allowed {
                            agent.allowed_chats.insert(chat_id);
                        } else {
                            agent.allowed_chats.remove(&chat_id);
                        }
                    }
                });
            }
            Action::McpClearAgentChatAutoApprove { agent_id, chat_id } => {
                self.mcp.update_config(|cfg| {
                    if let Some(agent) = cfg.agent_mut(&agent_id) {
                        agent.auto_approved_chats.remove(&chat_id);
                    }
                });
            }
            Action::McpResolveApproval {
                request_id,
                decision,
            } => {
                let trust_send = matches!(
                    decision,
                    ApprovalDecision::AllowAlwaysForChat | ApprovalDecision::AllowAlwaysForAgent
                );
                if trust_send
                    && self.mcp_ui.active_approval.as_ref().is_some_and(|req| {
                        req.request_id == request_id && req.preview.requires_send_countdown()
                    })
                {
                    let secs = self
                        .mcp_ui
                        .active_approval
                        .as_ref()
                        .map_or(0, |req| req.send_countdown_secs);
                    if let Some(req) = self.mcp_ui.active_approval.as_ref()
                        && !self.mcp_inline_targets_safe(req)
                    {
                        if !self.app_lock.is_locked()
                            && let Some(mut req) = self.mcp_ui.active_approval.take()
                        {
                            req.resolve(ApprovalDecision::MoveToQueue);
                            self.toast(
                                gettext(self.locale, "Send blocked; moved to Review Queue")
                                    .into_owned(),
                            );
                        }
                        return true;
                    }
                    if secs == 0 {
                        if let Some(mut req) = self.mcp_ui.active_approval.take() {
                            let chat = req.chat_title.clone();
                            self.mcp_ui.access_draft_choices.clear();
                            self.mcp_ui.access_draft_request = None;
                            req.resolve(decision);
                            self.toast(
                                gettext(self.locale, "Sent to {chat}").replace("{chat}", &chat),
                            );
                        }
                    } else if self.mcp_ui.inline_countdown.is_none()
                        && let Some(req) = self.mcp_ui.active_approval.as_ref()
                    {
                        req.countdown_started();
                        self.mcp_ui.inline_countdown = Some(InlineCountdown {
                            request_id: request_id.clone(),
                            started: Instant::now(),
                            duration: Duration::from_secs(secs),
                            decision,
                        });
                        self.mcp_ui.inline_menu_open = false;
                    }
                    return true;
                }
                if self
                    .mcp_ui
                    .active_approval
                    .as_ref()
                    .is_some_and(|req| req.request_id == request_id)
                    && let Some(mut req) = self.mcp_ui.active_approval.take()
                {
                    self.mcp_ui.access_draft_choices.clear();
                    self.mcp_ui.access_draft_request = None;
                    self.mcp_ui.inline_countdown = None;
                    self.mcp_ui.inline_menu_open = false;
                    match &decision {
                        ApprovalDecision::SaveAsDraft => {
                            if let McpWritePreview::SendMessage { ref text, .. }
                            | McpWritePreview::ScheduleMessage { ref text, .. } = req.preview
                            {
                                self.save_mcp_draft(
                                    &req.account_id,
                                    &req.chat_id,
                                    text.clone(),
                                    false,
                                );
                                self.toast(
                                    gettext(self.locale, "Saved as draft in {chat}")
                                        .replace("{chat}", &req.chat_title),
                                );
                            }
                        }
                        ApprovalDecision::MoveToQueue => {
                            self.toast(gettext(self.locale, "Moved to Review Queue").into_owned());
                        }
                        ApprovalDecision::GrantChats(grants) => {
                            let count = grants.len();
                            if count > 0 {
                                self.toast(
                                    crate::i18n::ngettext(
                                        self.locale,
                                        "Granted access to {count} chat",
                                        "Granted access to {count} chats",
                                        count as u32,
                                    )
                                    .replace("{count}", &count.to_string()),
                                );
                            } else {
                                self.toast(
                                    gettext(self.locale, "Chat access request denied").into_owned(),
                                );
                            }
                        }
                        _ => {}
                    }
                    req.resolve(decision);
                }
            }
            Action::McpOpenWebhookDialog(editing_id) => {
                if let Some(ref id) = editing_id
                    && let Some(existing) = self.mcp.config_snapshot().webhook(id).cloned()
                {
                    let aggregate_delay = existing.aggregate_delay();
                    let (linked_agent_id, custom_scope_mode) = match existing.chat_scope {
                        WebhookChatScope::LinkedAgent { agent_id } => {
                            (Some(agent_id), ChatScopeMode::AllExceptBlocked)
                        }
                        WebhookChatScope::Custom { scope_mode, .. } => (None, scope_mode),
                    };
                    self.mcp_ui.webhook_draft = McpWebhookDraft {
                        editing_id: Some(existing.id),
                        name: existing.name,
                        account_id: existing.account_id,
                        url: existing.url,
                        enabled: existing.enabled,
                        network_mode: existing.network_mode,
                        auth_mode: existing.auth_mode,
                        auth_header_name: if existing.auth_header_name.is_empty() {
                            "X-API-Key".into()
                        } else {
                            existing.auth_header_name
                        },
                        auth_token: existing.auth_token,
                        show_auth_token: false,
                        payload_format: existing.payload_format,
                        events: existing.events,
                        payload_mode: existing.payload_mode,
                        linked_agent_id,
                        custom_scope_mode,
                        include_direct: existing.include_direct,
                        include_groups: existing.include_groups,
                        include_channels: existing.include_channels,
                        from_me_filter: existing.from_me_filter,
                        only_with_media: existing.only_with_media,
                        only_with_reply: existing.only_with_reply,
                        trigger_prefix: existing.trigger_prefix,
                        trigger_keywords_csv: existing.trigger_keywords.join(", "),
                        trigger_keywords_all: existing.trigger_keywords_all,
                        case_sensitive: existing.case_sensitive,
                        rate_limit_per_min: existing.rate_limit_per_min,
                        aggregate_enabled: existing.aggregate_enabled,
                        aggregate_delay_secs: aggregate_delay,
                        typing_extend_enabled: existing.typing_extend_enabled,
                        typing_extend_secs: existing.typing_extend_secs.clamp(
                            crate::mcp::config::WEBHOOK_TYPING_EXTEND_MIN_SECS,
                            crate::mcp::config::WEBHOOK_TYPING_EXTEND_MAX_SECS,
                        ),
                    };
                } else {
                    self.mcp_ui.webhook_draft = McpWebhookDraft {
                        account_id: self.account().id.clone(),
                        ..Default::default()
                    };
                }
                self.dialog = Some(Dialog::McpEditWebhook(editing_id));
            }
            Action::McpSaveWebhookDraft => {
                let draft = self.mcp_ui.webhook_draft.clone();
                let name = draft.name.trim().to_string();
                if name.is_empty() {
                    self.toast_error(
                        gettext(self.locale, "Enter a name for this webhook").into_owned(),
                    );
                    return true;
                }
                if let Err(err) = validate_webhook_url_syntax(&draft.url, draft.network_mode) {
                    self.toast_error(format!("{err}"));
                    return true;
                }
                if draft.events.is_empty() {
                    self.toast_error(
                        gettext(self.locale, "Select at least one webhook event").into_owned(),
                    );
                    return true;
                }
                if draft.auth_mode == crate::mcp::config::WebhookAuthMode::CustomHeader
                    && let Err(err) = crate::mcp::webhooks::validate_custom_header(
                        &draft.auth_header_name,
                        &draft.auth_token,
                    )
                {
                    self.toast_error(format!("{err}"));
                    return true;
                }
                let keywords: Vec<String> = draft
                    .trigger_keywords_csv
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let chat_scope = match draft.linked_agent_id {
                    Some(agent_id) if !agent_id.is_empty() => {
                        WebhookChatScope::LinkedAgent { agent_id }
                    }
                    _ => WebhookChatScope::Custom {
                        scope_mode: draft.custom_scope_mode,
                        allowed_chats: Default::default(),
                        blocked_chats: Default::default(),
                    },
                };

                if let Some(ref editing_id) = draft.editing_id {
                    self.mcp.update_config(|cfg| {
                        if let Some(wh) = cfg.webhook_mut(editing_id) {
                            wh.name = name.clone();
                            wh.account_id = draft.account_id.clone();
                            wh.url = draft.url.trim().to_string();
                            wh.enabled = draft.enabled;
                            wh.network_mode = draft.network_mode;
                            wh.auth_mode = draft.auth_mode;
                            wh.auth_header_name = draft.auth_header_name.trim().to_string();
                            wh.auth_token = draft.auth_token.trim().to_string();
                            wh.payload_format = draft.payload_format;
                            wh.events = draft.events.clone();
                            wh.payload_mode = draft.payload_mode;
                            wh.chat_scope = chat_scope;
                            wh.include_direct = draft.include_direct;
                            wh.include_groups = draft.include_groups;
                            wh.include_channels = draft.include_channels;
                            wh.from_me_filter = draft.from_me_filter;
                            wh.only_with_media = draft.only_with_media;
                            wh.only_with_reply = draft.only_with_reply;
                            wh.trigger_prefix = draft.trigger_prefix.trim().to_string();
                            wh.trigger_keywords = keywords;
                            wh.trigger_keywords_all = draft.trigger_keywords_all;
                            wh.case_sensitive = draft.case_sensitive;
                            wh.rate_limit_per_min = draft.rate_limit_per_min.max(1);
                            wh.aggregate_enabled = draft.aggregate_enabled;
                            wh.aggregate_delay_secs = draft.aggregate_delay_secs;
                            wh.typing_extend_enabled = draft.typing_extend_enabled;
                            wh.typing_extend_secs = draft.typing_extend_secs;
                            wh.clamp_aggregation();
                            wh.consecutive_failures = 0;
                            wh.circuit_open_until = None;
                        }
                    });
                    self.dialog = None;
                    self.toast(gettext(self.locale, "Webhook updated").into_owned());
                } else {
                    match generate_webhook_secret() {
                        Ok(secret) => {
                            let wh = WebhookConfig {
                                id: random_id("wh"),
                                name: name.clone(),
                                account_id: draft.account_id,
                                url: draft.url.trim().to_string(),
                                enabled: draft.enabled,
                                network_mode: draft.network_mode,
                                signing_secret: (*secret).clone(),
                                auth_mode: draft.auth_mode,
                                auth_header_name: draft.auth_header_name.trim().to_string(),
                                auth_token: draft.auth_token.trim().to_string(),
                                payload_format: draft.payload_format,
                                events: draft.events,
                                payload_mode: draft.payload_mode,
                                chat_scope,
                                include_direct: draft.include_direct,
                                include_groups: draft.include_groups,
                                include_channels: draft.include_channels,
                                from_me_filter: draft.from_me_filter,
                                only_with_media: draft.only_with_media,
                                only_with_reply: draft.only_with_reply,
                                trigger_prefix: draft.trigger_prefix.trim().to_string(),
                                trigger_keywords: keywords,
                                trigger_keywords_all: draft.trigger_keywords_all,
                                case_sensitive: draft.case_sensitive,
                                rate_limit_per_min: draft.rate_limit_per_min.max(1),
                                aggregate_enabled: draft.aggregate_enabled,
                                aggregate_delay_secs: draft.aggregate_delay_secs,
                                typing_extend_enabled: draft.typing_extend_enabled,
                                typing_extend_secs: draft.typing_extend_secs,
                                created_at: unix_now(),
                                ..Default::default()
                            };
                            let mut wh = wh;
                            wh.clamp_aggregation();
                            self.mcp.update_config(|cfg| cfg.webhooks.push(wh));
                            self.dialog = Some(Dialog::McpRevealSecret {
                                title: format!("Signing secret for {name}"),
                                subtitle: gettext(
                                    self.locale,
                                    "Use this HMAC-SHA256 secret to verify X-WhatZap-Signature-256 on incoming webhook requests.",
                                )
                                .into_owned(),
                                secret: (*secret).clone(),
                                endpoint: None,
                                is_webhook: true,
                            });
                        }
                        Err(err) => self.toast_error(format!("Could not generate secret: {err:#}")),
                    }
                }
            }
            Action::McpToggleWebhookEnabled {
                webhook_id,
                enabled,
            } => {
                self.mcp.update_config(|cfg| {
                    if let Some(wh) = cfg.webhook_mut(&webhook_id) {
                        wh.enabled = enabled;
                        if enabled {
                            wh.consecutive_failures = 0;
                            wh.circuit_open_until = None;
                        }
                    }
                });
            }
            Action::McpRotateWebhookSecret(webhook_id) => match generate_webhook_secret() {
                Ok(secret) => {
                    let mut wh_name = String::new();
                    self.mcp.update_config(|cfg| {
                        if let Some(wh) = cfg.webhook_mut(&webhook_id) {
                            wh_name = wh.name.clone();
                            wh.signing_secret = (*secret).clone();
                        }
                    });
                    if !wh_name.is_empty() {
                        self.dialog = Some(Dialog::McpRevealSecret {
                            title: format!("Rotated signing secret for {wh_name}"),
                            subtitle: gettext(
                                self.locale,
                                "Update your receiver to verify X-WhatZap-Signature-256 with this new HMAC-SHA256 secret.",
                            )
                            .into_owned(),
                            secret: (*secret).clone(),
                            endpoint: None,
                            is_webhook: true,
                        });
                    }
                }
                Err(err) => self.toast_error(format!("Could not rotate secret: {err:#}")),
            },
            Action::McpTestWebhook(webhook_id) => {
                if let Some(wh) = self.mcp.config_snapshot().webhook(&webhook_id).cloned() {
                    self.mcp.send_test_webhook(wh);
                    self.toast(gettext(self.locale, "Sending signed test webhook…").into_owned());
                }
            }
            Action::McpDeleteWebhook(webhook_id) => {
                self.mcp.update_config(|cfg| {
                    cfg.webhooks.retain(|w| w.id != webhook_id);
                });
                self.mcp_ui.webhook_test_results.remove(&webhook_id);
                self.toast(gettext(self.locale, "Webhook removed").into_owned());
            }
            Action::McpRefreshAuditLog => {
                self.refresh_mcp_audit_log();
            }
            Action::McpClearAuditLog => {
                if let Err(err) = self.mcp.clear_audit() {
                    self.toast_error(format!("Could not clear audit log: {err:#}"));
                } else {
                    self.mcp_ui.audit_rows.clear();
                    self.toast(gettext(self.locale, "Access log cleared").into_owned());
                }
            }
            Action::McpExportAuditLog => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("whatzap-mcp-audit.json")
                    .add_filter("JSON", &["json"])
                    .save_file()
                {
                    match self.mcp.export_audit_json(&path) {
                        Ok(count) => self.toast(
                            gettext(self.locale, "Exported {count} access log entries")
                                .replace("{count}", &count.to_string()),
                        ),
                        Err(err) => self.toast_error(format!("Export failed: {err:#}")),
                    }
                }
            }
            Action::McpQueueUpdateText { item_id, text } => {
                self.cancel_queue_schedule_item(&item_id);
                let trimmed = text.trim().to_string();
                if trimmed.is_empty() {
                    self.toast_error(
                        gettext(self.locale, "Message text cannot be empty").into_owned(),
                    );
                } else {
                    self.mcp.update_review_queue_text(&item_id, trimmed);
                    if self
                        .mcp_ui
                        .queue_editing
                        .as_ref()
                        .is_some_and(|(id, _)| id == &item_id)
                    {
                        self.mcp_ui.queue_editing = None;
                    }
                    self.toast(gettext(self.locale, "Queued message updated").into_owned());
                }
            }
            Action::McpQueueScheduleSend { item_id, trust } => {
                if !self
                    .mcp
                    .review_queue_snapshot()
                    .iter()
                    .any(|item| item.id == item_id)
                {
                    return true;
                }
                if self
                    .mcp_ui
                    .queue_schedules
                    .iter()
                    .any(|schedule| schedule.item_ids.iter().any(|id| id == &item_id))
                {
                    return true;
                }
                let immediate = self
                    .mcp
                    .review_queue_snapshot()
                    .iter()
                    .find(|item| item.id == item_id)
                    .is_some_and(|item| {
                        item.preview.is_reaction() || item.preview.is_access_request()
                    });
                let duration = Duration::from_secs(self.mcp.config_snapshot().send_countdown());
                if duration.is_zero() || immediate {
                    if let Some(item) = self.mcp.take_review_queue_item(&item_id) {
                        match self.execute_queued_item(&item, trust) {
                            Ok(()) => self.toast(
                                gettext(self.locale, "Sent to {chat}")
                                    .replace("{chat}", &item.chat_title),
                            ),
                            Err(error) => self.toast_error(error),
                        }
                    }
                } else {
                    self.mcp_ui.queue_schedule_seq = self.mcp_ui.queue_schedule_seq.wrapping_add(1);
                    let id = self.mcp_ui.queue_schedule_seq;
                    self.mcp_ui.queue_schedules.push(QueueSendSchedule {
                        id,
                        item_ids: vec![item_id],
                        started: Instant::now(),
                        duration,
                        trust,
                    });
                    self.toast(
                        gettext(self.locale, "Sending in {secs}s")
                            .replace("{secs}", &duration.as_secs().to_string()),
                    );
                }
            }
            Action::McpQueueScheduleSendAll => {
                let pending: Vec<crate::mcp::approval::QueuedWriteItem> = self
                    .mcp
                    .review_queue_snapshot()
                    .into_iter()
                    .filter(|item| !item.preview.is_access_request())
                    .filter(|item| {
                        !self
                            .mcp_ui
                            .queue_schedules
                            .iter()
                            .any(|schedule| schedule.item_ids.iter().any(|id| id == &item.id))
                    })
                    .collect();
                if pending.is_empty() {
                    return true;
                }
                let duration = Duration::from_secs(self.mcp.config_snapshot().send_countdown());
                let mut scheduled = Vec::new();
                for item in pending {
                    if duration.is_zero() || item.preview.is_reaction() {
                        if let Err(error) = self.execute_queued_item(&item, None) {
                            self.toast_error(error);
                        }
                    } else {
                        scheduled.push(item.id);
                    }
                }
                if !scheduled.is_empty() {
                    self.mcp_ui.queue_schedule_seq = self.mcp_ui.queue_schedule_seq.wrapping_add(1);
                    let id = self.mcp_ui.queue_schedule_seq;
                    self.mcp_ui.queue_schedules.push(QueueSendSchedule {
                        id,
                        item_ids: scheduled,
                        started: Instant::now(),
                        duration,
                        trust: None,
                    });
                    self.toast(
                        gettext(self.locale, "Sending in {secs}s")
                            .replace("{secs}", &duration.as_secs().to_string()),
                    );
                }
            }
            Action::McpQueueUndo { schedule } => {
                let before = self.mcp_ui.queue_schedules.len();
                self.mcp_ui
                    .queue_schedules
                    .retain(|entry| entry.id != schedule);
                if self.mcp_ui.queue_schedules.len() < before {
                    self.toast(
                        gettext(self.locale, "Send cancelled; request remains queued").into_owned(),
                    );
                }
            }
            Action::McpQueueApprove { item_id, trust } => {
                self.mcp_ui.queue_selected.remove(&item_id);
                // Commit any unsaved inline edit on this item before sending.
                self.cancel_queue_schedule_item(&item_id);
                if let Some((editing_id, draft_text)) = self.mcp_ui.queue_editing.take() {
                    if editing_id == item_id && !draft_text.trim().is_empty() {
                        self.mcp
                            .update_review_queue_text(&item_id, draft_text.trim().to_string());
                    } else if editing_id != item_id {
                        self.mcp_ui.queue_editing = Some((editing_id, draft_text));
                    }
                }
                if let Some(item) = self.mcp.take_review_queue_item(&item_id) {
                    let chat_title = item.chat_title.clone();
                    match self.execute_queued_item(&item, trust) {
                        Ok(()) => {
                            self.toast(
                                gettext(self.locale, "Sent to {chat}")
                                    .replace("{chat}", &chat_title),
                            );
                        }
                        Err(err) => {
                            self.toast_error(err);
                        }
                    }
                }
            }
            Action::McpQueueSaveDraft(item_id) => {
                self.cancel_queue_schedule_item(&item_id);
                if let Some((editing_id, draft_text)) = self.mcp_ui.queue_editing.take() {
                    if editing_id == item_id && !draft_text.trim().is_empty() {
                        self.mcp
                            .update_review_queue_text(&item_id, draft_text.trim().to_string());
                    } else if editing_id != item_id {
                        self.mcp_ui.queue_editing = Some((editing_id, draft_text));
                    }
                }
                if let Some(item) = self.mcp.take_review_queue_item(&item_id) {
                    match &item.preview {
                        McpWritePreview::SendMessage { text, .. }
                        | McpWritePreview::ScheduleMessage { text, .. } => {
                            self.save_mcp_draft(&item.account_id, &item.chat_id, text.clone(), true);
                            self.record_queue_audit(
                                &item,
                                AuditDecision::SavedAsDraft,
                                Some("Saved to chat draft from Review Queue".into()),
                            );
                            self.toast(
                                gettext(self.locale, "Saved as draft in {chat}")
                                    .replace("{chat}", &item.chat_title),
                            );
                        }
                        _ => {
                            // Non-message items cannot be saved as composer drafts — keep in queue.
                            self.mcp.push_review_queue_item(item);
                            self.toast_error(
                                gettext(self.locale, "Only text messages can be saved as drafts")
                                    .into_owned(),
                            );
                        }
                    }
                }
            }
            Action::McpQueueDismiss(item_id) => {
                self.cancel_queue_schedule_item(&item_id);
                if self
                    .mcp_ui
                    .queue_editing
                    .as_ref()
                    .is_some_and(|(id, _)| id == &item_id)
                {
                    self.mcp_ui.queue_editing = None;
                }
                self.mcp_ui.queue_access_choices.remove(&item_id);
                if let Some(item) = self.mcp.take_review_queue_item(&item_id) {
                    self.record_queue_audit(
                        &item,
                        AuditDecision::DeniedByUser,
                        Some("Dismissed from Review Queue".into()),
                    );
                    self.toast(gettext(self.locale, "Queued request dismissed").into_owned());
                }
            }
            Action::McpQueueGrantAccess { item_id, grants } => {
                self.mcp_ui.queue_selected.remove(&item_id);
                self.mcp_ui.queue_access_choices.remove(&item_id);
                if let Some(item) = self.mcp.take_review_queue_item(&item_id) {
                    let count = grants.len();
                    if count > 0 {
                        let account_id = item.account_id.clone();
                        let agent_id = item.agent_id.clone();
                        self.mcp.update_config(|cfg| {
                            apply_granted_chat_access(cfg, &account_id, &agent_id, &grants);
                        });
                        self.record_queue_audit(
                            &item,
                            AuditDecision::ApprovedFromQueue,
                            Some(format!(
                                "Granted access to {count} chat(s) from Review Queue"
                            )),
                        );
                        self.toast(
                            crate::i18n::ngettext(
                                self.locale,
                                "Granted access to {count} chat",
                                "Granted access to {count} chats",
                                count as u32,
                            )
                            .replace("{count}", &count.to_string()),
                        );
                    } else {
                        self.record_queue_audit(
                            &item,
                            AuditDecision::DeniedByUser,
                            Some("Denied chat access request from Review Queue".into()),
                        );
                        self.toast(gettext(self.locale, "Chat access request denied").into_owned());
                    }
                }
            }
            Action::McpQueueApproveAll => {
                self.mcp_ui.queue_selected.clear();
                self.mcp_ui.queue_editing = None;
                self.mcp_ui.queue_access_choices.clear();
                self.mcp_ui.queue_schedules.clear();
                let items = self.mcp.take_all_review_queue();
                let mut sent = 0usize;
                let mut failed = 0usize;
                for item in items.into_iter().rev() {
                    if self.execute_queued_item(&item, None).is_ok() {
                        sent += 1;
                    } else {
                        failed += 1;
                    }
                }
                if failed == 0 {
                    self.toast(
                        gettext(self.locale, "Approved {count} queued requests")
                            .replace("{count}", &sent.to_string()),
                    );
                } else {
                    self.toast_error(
                        gettext(self.locale, "Sent {sent}, blocked {failed} by policy")
                            .replace("{sent}", &sent.to_string())
                            .replace("{failed}", &failed.to_string()),
                    );
                }
            }
            Action::McpQueueApproveSelected(ids) => {
                self.mcp_ui.queue_editing = None;
                let mut sent = 0usize;
                let mut failed = 0usize;
                for id in ids.into_iter().rev() {
                    self.mcp_ui.queue_selected.remove(&id);
                    self.mcp_ui.queue_access_choices.remove(&id);
                    if let Some(item) = self.mcp.take_review_queue_item(&id) {
                        if self.execute_queued_item(&item, None).is_ok() {
                            sent += 1;
                        } else {
                            failed += 1;
                        }
                    }
                }
                if failed == 0 {
                    self.toast(
                        gettext(self.locale, "Approved {count} selected requests")
                            .replace("{count}", &sent.to_string()),
                    );
                } else {
                    self.toast_error(
                        gettext(self.locale, "Sent {sent}, blocked {failed} by policy")
                            .replace("{sent}", &sent.to_string())
                            .replace("{failed}", &failed.to_string()),
                    );
                }
            }
            Action::McpQueueSaveAllDrafts => {
                self.mcp_ui.queue_selected.clear();
                self.mcp_ui.queue_editing = None;
                self.mcp_ui.queue_schedules.clear();
                let items = self.mcp.take_all_review_queue();
                let mut saved = 0usize;
                for item in items.into_iter().rev() {
                    if let McpWritePreview::SendMessage { ref text, .. }
                    | McpWritePreview::ScheduleMessage { ref text, .. } = item.preview
                    {
                        self.save_mcp_draft(&item.account_id, &item.chat_id, text.clone(), true);
                        self.record_queue_audit(
                            &item,
                            AuditDecision::SavedAsDraft,
                            Some("Saved to chat draft (bulk action)".into()),
                        );
                        saved += 1;
                    } else {
                        self.mcp.push_review_queue_item(item);
                    }
                }
                if saved > 0 {
                    self.toast(
                        gettext(self.locale, "Saved {count} messages as chat drafts")
                            .replace("{count}", &saved.to_string()),
                    );
                } else {
                    self.toast(
                        gettext(self.locale, "No text messages in queue to save as drafts")
                            .into_owned(),
                    );
                }
            }
            Action::McpQueueDismissAll => {
                self.mcp_ui.queue_selected.clear();
                self.mcp_ui.queue_editing = None;
                self.mcp_ui.queue_access_choices.clear();
                self.mcp_ui.queue_schedules.clear();
                let items = self.mcp.take_all_review_queue();
                let count = items.len();
                for item in items {
                    self.record_queue_audit(
                        &item,
                        AuditDecision::DeniedByUser,
                        Some("Dismissed all from Review Queue".into()),
                    );
                }
                if count > 0 {
                    self.toast(
                        gettext(self.locale, "Dismissed {count} queued requests")
                            .replace("{count}", &count.to_string()),
                    );
                }
            }
            Action::McpQueueDismissSelected(ids) => {
                self.mcp_ui.queue_editing = None;
                let mut count = 0usize;
                for id in ids {
                    self.mcp_ui.queue_selected.remove(&id);
                    self.mcp_ui.queue_access_choices.remove(&id);
                    if let Some(item) = self.mcp.take_review_queue_item(&id) {
                        self.record_queue_audit(
                            &item,
                            AuditDecision::DeniedByUser,
                            Some("Dismissed selected from Review Queue".into()),
                        );
                        count += 1;
                    }
                }
                if count > 0 {
                    self.toast(
                        gettext(self.locale, "Dismissed {count} selected requests")
                            .replace("{count}", &count.to_string()),
                    );
                }
            }
            Action::McpQueueOpenChat {
                account_id,
                chat_id,
            } => {
                if self.account().id != account_id {
                    self.switch_account(&account_id);
                }
                self.page = Page::Chats;
                self.open_chat(chat_id);
            }
            Action::McpOpenChatAccessSettings => {
                self.page = Page::Settings;
                self.settings_tab = SettingsTab::Mcp;
                self.mcp_ui.sub_tab = McpSubTab::ChatAccess;
                self.mcp_ui.chat_scope_agent = None;
            }
            Action::McpSetPhoneRelay(relay) => {
                let enabled = relay.enabled;
                self.mcp.update_config(|cfg| {
                    cfg.phone_relay = relay;
                });
                let msg = if enabled {
                    gettext(self.locale, "Phone Approval Relay updated")
                } else {
                    gettext(self.locale, "Phone Approval Relay paused")
                };
                self.toast(msg.into_owned());
            }
            _ => return false,
        }
        true
    }

    /// Saves a draft into the target account's chat, updating the active
    /// composer immediately if that chat is currently open on screen.
    pub(crate) fn save_mcp_draft(
        &mut self,
        account_id: &AccountId,
        chat_id: &str,
        text: String,
        send_command: bool,
    ) {
        let active_id = self.account().id.clone();
        let Some(target) = self.accounts.iter_mut().find(|a| a.id == *account_id) else {
            return;
        };
        if send_command {
            target.backend.send(Command::SaveDraft {
                chat: chat_id.to_string(),
                text: text.clone(),
            });
        }
        let is_open_on_screen =
            target.id == active_id && target.open_chat.as_deref() == Some(chat_id);
        if is_open_on_screen {
            target.drafts.remove(chat_id);
            self.composer = text;
        } else {
            target.drafts.insert(chat_id.to_string(), text);
        }
    }

    /// Re-verifies current chat policy, optionally grants scoped agent trust,
    /// dispatches the write (or access grant) to the target account, and records audit.
    fn execute_queued_item(
        &mut self,
        item: &QueuedWriteItem,
        trust: Option<McpQueueTrust>,
    ) -> Result<(), String> {
        if let McpWritePreview::AccessRequest { ref chats, .. } = item.preview {
            let grants: Vec<(ChatId, ChatAccessLevel)> = chats
                .iter()
                .map(|c| (c.chat_id.clone(), c.requested_level))
                .collect();
            let account_id = item.account_id.clone();
            let agent_id = item.agent_id.clone();
            self.mcp.update_config(|cfg| {
                apply_granted_chat_access(cfg, &account_id, &agent_id, &grants);
            });
            self.record_queue_audit(
                item,
                AuditDecision::ApprovedFromQueue,
                Some(format!(
                    "Granted access to {} chat(s) from Review Queue",
                    grants.len()
                )),
            );
            return Ok(());
        }

        let cfg = self.mcp.config_snapshot();
        let Some(target) = self.accounts.iter().find(|a| a.id == item.account_id) else {
            return Err(
                gettext(self.locale, "Target WhatsApp account is no longer linked").into_owned(),
            );
        };
        let Some(agent) = cfg.agent(&item.agent_id) else {
            return Err(gettext(self.locale, "Agent no longer exists").into_owned());
        };
        let mut targets = item.preview.target_chat_ids(&item.chat_id);
        targets.sort();
        targets.dedup();
        for chat_id in &targets {
            let Some(chat) = target.chats.iter().find(|c| c.id == *chat_id) else {
                self.record_queue_audit(
                    item,
                    AuditDecision::Failed,
                    Some("Target chat no longer exists".into()),
                );
                return Err(gettext(self.locale, "Target chat no longer exists").into_owned());
            };
            if chat.locked {
                self.record_queue_audit(
                    item,
                    AuditDecision::BlockedByPolicy,
                    Some("Chat is locked".into()),
                );
                return Err(gettext(self.locale, "Blocked: target chat is locked").into_owned());
            }
            if matches!(
                crate::mcp::policy::check_write(&cfg, agent, chat_id, chat.locked, false),
                crate::mcp::policy::WriteDecision::Deny(_)
            ) {
                self.record_queue_audit(
                    item,
                    AuditDecision::BlockedByPolicy,
                    Some("Chat is restricted by MCP policy".into()),
                );
                return Err(
                    gettext(self.locale, "Blocked: chat access is Read-only or Blocked")
                        .into_owned(),
                );
            }
        }
        let reply_sources: Vec<&str> = match &item.preview {
            McpWritePreview::SendMessage { reply_to, .. }
            | McpWritePreview::SendMedia { reply_to, .. } => reply_to
                .as_ref()
                .and_then(|q| q.chat_id.as_deref())
                .into_iter()
                .collect(),
            McpWritePreview::SendBatch { actions } => actions
                .iter()
                .filter_map(|action| match action {
                    McpBatchPreviewItem::SendMessage { reply_to, .. }
                    | McpBatchPreviewItem::SendMedia { reply_to, .. } => {
                        reply_to.as_ref().and_then(|q| q.chat_id.as_deref())
                    }
                    McpBatchPreviewItem::SendReaction { .. } => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        for source_id in reply_sources {
            if targets.iter().any(|target| target == source_id) {
                continue;
            }
            let Some(source) = target.chats.iter().find(|c| c.id == source_id) else {
                self.record_queue_audit(
                    item,
                    AuditDecision::Failed,
                    Some("Reply source chat no longer exists".into()),
                );
                return Err(gettext(self.locale, "Reply source chat no longer exists").into_owned());
            };
            if source.locked
                || crate::mcp::policy::check_chat_read(&cfg, agent, source_id, source.locked, false)
                    .is_err()
            {
                self.record_queue_audit(
                    item,
                    AuditDecision::BlockedByPolicy,
                    Some("Reply source chat is locked or blocked".into()),
                );
                return Err(
                    gettext(self.locale, "Blocked: source chat is locked or blocked").into_owned(),
                );
            }
        }
        if let McpWritePreview::ForwardMessages { from_chat_id, .. } = &item.preview {
            let Some(source) = target.chats.iter().find(|c| c.id == *from_chat_id) else {
                self.record_queue_audit(
                    item,
                    AuditDecision::Failed,
                    Some("Forward source chat no longer exists".into()),
                );
                return Err(
                    gettext(self.locale, "Forward source chat no longer exists").into_owned()
                );
            };
            if source.locked
                || crate::mcp::policy::check_chat_read(
                    &cfg,
                    agent,
                    from_chat_id,
                    source.locked,
                    false,
                )
                .is_err()
            {
                self.record_queue_audit(
                    item,
                    AuditDecision::BlockedByPolicy,
                    Some("Forward source chat is locked or blocked".into()),
                );
                return Err(
                    gettext(self.locale, "Blocked: source chat is locked or blocked").into_owned(),
                );
            }
        }

        let trust = if targets.len() > 1 && matches!(trust, Some(McpQueueTrust::AlwaysForChat)) {
            None
        } else {
            trust
        };
        if let Some(grant) = trust {
            let agent_id = item.agent_id.clone();
            let chat_id = item.chat_id.clone();
            self.mcp.update_config(|c| {
                if let Some(agent) = c.agent_mut(&agent_id) {
                    match grant {
                        McpQueueTrust::AlwaysForChat => {
                            agent.auto_approved_chats.insert(chat_id);
                        }
                        McpQueueTrust::AlwaysForAgent => {
                            agent.write_policy = WritePolicy::AllowAlways;
                        }
                    }
                }
            });
        }

        let request = match mcp_request_from_preview(&item.chat_id, &item.preview) {
            Ok(request) => request,
            Err(error) => {
                self.toast_error(error);
                return Ok(());
            }
        };
        let (reply_tx, _reply_rx) = tokio::sync::oneshot::channel();
        target.backend.send(Command::McpWrite {
            request,
            reply: reply_tx,
        });
        self.record_queue_audit(
            item,
            AuditDecision::ApprovedFromQueue,
            Some("Approved and sent from Review Queue".into()),
        );
        Ok(())
    }

    /// Orchestrates phone emoji reactions (`from_me == true`) on forwarded Phone
    /// Approval Relay cards, even when the relay chat is closed or minimized.
    pub(crate) fn handle_phone_relay_reaction(
        &mut self,
        account_id: &AccountId,
        message: &Message,
    ) {
        let Some(item) = self
            .mcp
            .find_queued_by_relay(account_id, &message.chat, &message.id)
        else {
            return;
        };
        // Security: strictly honor ONLY reactions from our own phone (`from_me == true`).
        let Some(reaction) = message
            .reactions
            .iter()
            .rev()
            .find(|r| r.from_me && !r.emoji.is_empty())
        else {
            return;
        };
        let Some(action) = parse_phone_relay_reaction(&reaction.emoji) else {
            return;
        };
        let Some(item) = self.mcp.take_review_queue_item(&item.id) else {
            return;
        };
        self.mcp_ui.queue_access_choices.remove(&item.id);
        let relay_chat = message.chat.clone();
        let relay_msg_id = message.id.clone();

        match action {
            PhoneRelayReactionKind::Approve => match self.execute_queued_item(&item, None) {
                Ok(()) => {
                    let reply_text = match &item.preview {
                        McpWritePreview::AccessRequest { chats, .. } => {
                            format!(
                                "✅ Granted access to {} chat(s) for {}",
                                chats.len(),
                                item.agent_name
                            )
                        }
                        _ => format!("✅ Sent to {}", item.chat_title),
                    };
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_msg_id,
                        reply_text,
                    );
                }
                Err(err) => {
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_msg_id,
                        format!("⚠️ Could not execute for {}: {err}", item.chat_title),
                    );
                }
            },
            PhoneRelayReactionKind::SaveDraft => {
                if let McpWritePreview::SendMessage { ref text, .. }
                | McpWritePreview::ScheduleMessage { ref text, .. } = item.preview
                {
                    self.save_mcp_draft(&item.account_id, &item.chat_id, text.clone(), true);
                    self.record_queue_audit(
                        &item,
                        AuditDecision::SavedAsDraft,
                        Some("Saved as draft via Phone Approval Relay reaction".into()),
                    );
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_msg_id,
                        format!("📝 Saved as draft in {}", item.chat_title),
                    );
                } else {
                    // Put non-text items back in queue and explain why.
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat.clone(),
                        relay_msg_id.clone(),
                        "📝 Only text messages can be saved as drafts".to_string(),
                    );
                    self.mcp.push_review_queue_item(item);
                }
            }
            PhoneRelayReactionKind::Dismiss => {
                self.record_queue_audit(
                    &item,
                    AuditDecision::DeniedByUser,
                    Some("Dismissed via Phone Approval Relay reaction".into()),
                );
                self.mcp.send_relay_confirmation(
                    account_id.clone(),
                    relay_chat,
                    relay_msg_id,
                    format!("❌ Dismissed request for {}", item.chat_title),
                );
            }
        }
    }

    /// Orchestrates phone quoted replies (`from_me == true`) to forwarded Phone
    /// Approval Relay cards, enabling reply-to-edit before sending, `/draft`, `/send`, and `/cancel`.
    pub(crate) fn handle_phone_relay_reply(
        &mut self,
        account_id: &AccountId,
        chat_id: &str,
        message: &Message,
    ) {
        if !message.from_me || self.mcp.is_relay_sent_id(&message.id) {
            return;
        }
        let Some(ref quoted) = message.quoted else {
            return;
        };
        let Some(item) = self
            .mcp
            .find_queued_by_relay(account_id, chat_id, &quoted.id)
        else {
            return;
        };
        let Content::Text { ref text, .. } = message.content else {
            return;
        };
        let Some(parsed) = parse_phone_relay_reply(text) else {
            return;
        };
        let allow_edit = self.mcp.config_snapshot().phone_relay.allow_reply_edit;
        let Some(mut item) = self.mcp.take_review_queue_item(&item.id) else {
            return;
        };
        self.mcp_ui.queue_access_choices.remove(&item.id);
        let relay_chat = chat_id.to_string();
        let relay_reply_id = message.id.clone();

        match parsed {
            PhoneRelayReplyAction::Cancel => {
                self.record_queue_audit(
                    &item,
                    AuditDecision::DeniedByUser,
                    Some("Dismissed via Phone Approval Relay reply".into()),
                );
                self.mcp.send_relay_confirmation(
                    account_id.clone(),
                    relay_chat,
                    relay_reply_id,
                    format!("❌ Dismissed request for {}", item.chat_title),
                );
            }
            PhoneRelayReplyAction::SendUnchanged => match self.execute_queued_item(&item, None) {
                Ok(()) => {
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_reply_id,
                        format!("✅ Sent to {}", item.chat_title),
                    );
                }
                Err(err) => {
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_reply_id,
                        format!("⚠️ Could not send to {}: {err}", item.chat_title),
                    );
                }
            },
            PhoneRelayReplyAction::SaveDraft(edited) => {
                if let McpWritePreview::SendMessage { ref text, .. }
                | McpWritePreview::ScheduleMessage { ref text, .. } = item.preview
                {
                    let final_text = edited.unwrap_or_else(|| text.clone());
                    self.save_mcp_draft(&item.account_id, &item.chat_id, final_text, true);
                    self.record_queue_audit(
                        &item,
                        AuditDecision::SavedAsDraft,
                        Some("Saved as draft via Phone Approval Relay reply".into()),
                    );
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat,
                        relay_reply_id,
                        format!("📝 Saved as draft in {}", item.chat_title),
                    );
                } else {
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat.clone(),
                        relay_reply_id.clone(),
                        "📝 Only text messages can be saved as drafts".to_string(),
                    );
                    self.mcp.push_review_queue_item(item);
                }
            }
            PhoneRelayReplyAction::EditAndSend(new_text) => {
                if !allow_edit {
                    self.mcp.push_review_queue_item(item);
                    return;
                }
                if let Some(text) = item.preview.editable_text_mut() {
                    *text = new_text;
                    match self.execute_queued_item(&item, None) {
                        Ok(()) => {
                            self.mcp.send_relay_confirmation(
                                account_id.clone(),
                                relay_chat,
                                relay_reply_id,
                                format!("✏️ Sent edited message to {}", item.chat_title),
                            );
                        }
                        Err(err) => {
                            self.mcp.send_relay_confirmation(
                                account_id.clone(),
                                relay_chat,
                                relay_reply_id,
                                format!(
                                    "⚠️ Could not send edited message to {}: {err}",
                                    item.chat_title
                                ),
                            );
                        }
                    }
                } else {
                    self.mcp.send_relay_confirmation(
                        account_id.clone(),
                        relay_chat.clone(),
                        relay_reply_id.clone(),
                        "✏️ Only text messages can be edited by reply".to_string(),
                    );
                    self.mcp.push_review_queue_item(item);
                }
            }
        }
    }

    fn record_queue_audit(
        &self,
        item: &QueuedWriteItem,
        decision: AuditDecision,
        detail: Option<String>,
    ) {
        let log_previews = self.mcp.config_snapshot().log_message_previews;
        self.mcp.record_audit(&AuditEntry {
            id: 0,
            timestamp: unix_now(),
            source: AuditSource::Mcp,
            actor_id: Some(item.agent_id.clone()),
            actor_name: item.agent_name.clone(),
            account_id: Some(item.account_id.as_str().to_string()),
            action: item.preview.tool_name().to_string(),
            chat_id: Some(item.chat_id.clone()),
            chat_title: Some(item.chat_title.clone()),
            decision,
            detail,
            preview: log_previews.then(|| item.preview.short_summary()),
            latency_ms: 0,
        });
    }

    pub(crate) fn refresh_mcp_audit_log(&mut self) {
        self.mcp_ui.audit_rows = self.mcp.query_audit(&self.mcp_ui.audit_filter, 200);
        self.mcp_ui.audit_loaded = true;
    }

    /// Emits a live message event to any matching outbound webhooks for the active account.
    pub(crate) fn emit_mcp_webhook_for_message(&self, msg: &Message, event_kind: WebhookEventKind) {
        // Prevent infinite loops: never emit outbound webhooks for our own Phone Relay cards/confirmations.
        if self.mcp.is_relay_sent_id(&msg.id) {
            return;
        }
        let account = self.account();
        let chat = account.chats.iter().find(|c| c.id == msg.chat);
        let chat_title = chat
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| msg.chat.clone());
        let chat_kind = chat
            .map(|c| c.kind)
            .unwrap_or_else(|| ChatKind::from_id(&msg.chat));
        let is_locked = chat.is_some_and(|c| c.locked);

        let full_data = serialize_message(msg, false, true);
        let text_for_trigger = full_data
            .get("text")
            .and_then(|v| v.as_str())
            .map(String::from);
        let content_kind = full_data
            .get("content_kind")
            .and_then(|v| v.as_str())
            .map(String::from);
        let has_media = !full_data.get("media").is_none_or(|v| v.is_null());
        let has_reply = msg.quoted.is_some();

        let base_event = WebhookTriggerEvent {
            account_id: account.id.clone(),
            event_kind,
            chat_id: msg.chat.clone(),
            chat_title,
            chat_kind,
            is_locked,
            from_me: msg.from_me,
            message_id: Some(msg.id.clone()),
            sender_id: Some(msg.sender.clone()),
            sender_name: msg.sender_name.clone(),
            timestamp: msg.timestamp,
            text_for_trigger,
            content_kind,
            has_media,
            has_reply,
            full_data,
            aggregation: None,
        };

        self.mcp.emit_webhook_event(base_event.clone());

        // Also fire `mention.received` when an incoming group message explicitly mentions us.
        if event_kind == WebhookEventKind::MessageReceived
            && !msg.from_me
            && chat_kind == ChatKind::Group
        {
            let mentions_me = msg.mentions.iter().any(|m| {
                account.me.as_deref() == Some(m.id.as_str())
                    || account.me_lid.as_deref() == Some(m.id.as_str())
            });
            if mentions_me {
                let mut mention_ev = base_event;
                mention_ev.event_kind = WebhookEventKind::MentionReceived;
                self.mcp.emit_webhook_event(mention_ev);
            }
        }
    }

    /// Emits `message.deleted` to matching webhooks.
    pub(crate) fn emit_mcp_webhook_for_deleted(&self, chat_id: &str, message_id: &str) {
        let account = self.account();
        let chat = account.chats.iter().find(|c| c.id == chat_id);
        let chat_title = chat
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| chat_id.to_string());
        let chat_kind = chat
            .map(|c| c.kind)
            .unwrap_or_else(|| ChatKind::from_id(chat_id));
        let is_locked = chat.is_some_and(|c| c.locked);

        self.mcp.emit_webhook_event(WebhookTriggerEvent {
            account_id: account.id.clone(),
            event_kind: WebhookEventKind::MessageDeleted,
            chat_id: chat_id.to_string(),
            chat_title,
            chat_kind,
            is_locked,
            from_me: false,
            message_id: Some(message_id.to_string()),
            sender_id: None,
            sender_name: None,
            timestamp: unix_now(),
            text_for_trigger: None,
            content_kind: Some("revoked".into()),
            has_media: false,
            has_reply: false,
            full_data: json!({
                "chat_id": chat_id,
                "message_id": message_id,
                "deleted": true,
            }),
            aggregation: None,
        });
    }

    /// Emits `media.downloaded` to matching webhooks once an attachment lands on disk.
    pub(crate) fn emit_mcp_webhook_for_media(
        &self,
        chat_id: &str,
        message_id: &str,
        path: &std::path::Path,
    ) {
        let account = self.account();
        let chat = account.chats.iter().find(|c| c.id == chat_id);
        let chat_title = chat
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| chat_id.to_string());
        let chat_kind = chat
            .map(|c| c.kind)
            .unwrap_or_else(|| ChatKind::from_id(chat_id));
        let is_locked = chat.is_some_and(|c| c.locked);

        let full_data = account
            .conversations
            .get(chat_id)
            .and_then(|c| c.message(message_id))
            .map(|m| serialize_message(m, false, true))
            .unwrap_or_else(|| {
                json!({
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "local_path": path.to_string_lossy(),
                })
            });

        self.mcp.emit_webhook_event(WebhookTriggerEvent {
            account_id: account.id.clone(),
            event_kind: WebhookEventKind::MediaDownloaded,
            chat_id: chat_id.to_string(),
            chat_title,
            chat_kind,
            is_locked,
            from_me: false,
            message_id: Some(message_id.to_string()),
            sender_id: None,
            sender_name: None,
            timestamp: unix_now(),
            text_for_trigger: None,
            content_kind: Some("media".into()),
            has_media: true,
            has_reply: false,
            full_data,
            aggregation: None,
        });
    }
}

impl App {
    /// Looks up a cached profile picture path for `chat_id` on any linked account,
    /// requesting it from that account's backend if not yet cached.
    pub(crate) fn avatar_for(
        &mut self,
        account_id: &AccountId,
        chat_id: &str,
    ) -> Option<std::path::PathBuf> {
        self.accounts
            .iter_mut()
            .find(|a| &a.id == account_id)
            .and_then(|acc| acc.avatar(chat_id))
    }
}

/// Supported emoji reaction conventions on Phone Approval Relay cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhoneRelayReactionKind {
    Approve,
    SaveDraft,
    Dismiss,
}

/// Supported quoted-reply conventions on Phone Approval Relay cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PhoneRelayReplyAction {
    Cancel,
    SendUnchanged,
    SaveDraft(Option<String>),
    EditAndSend(String),
}

/// Parses a WhatsApp reaction emoji from the user's phone into a Phone Approval
/// Relay action, normalizing variation selectors and Fitzpatrick skin-tone modifiers.
pub(crate) fn parse_phone_relay_reaction(emoji: &str) -> Option<PhoneRelayReactionKind> {
    let cleaned: String = emoji
        .trim()
        .chars()
        .filter(|&c| !matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}'))
        .collect();
    match cleaned.as_str() {
        "👍" | "❤" | "✅" | "👌" | "💚" | "✔" => Some(PhoneRelayReactionKind::Approve),
        "📝" | "💾" | "✏" => Some(PhoneRelayReactionKind::SaveDraft),
        "❌" | "👎" | "🚫" | "✖" => Some(PhoneRelayReactionKind::Dismiss),
        _ => None,
    }
}

/// Parses a quoted reply message from the user's phone to a Phone Approval Relay card.
pub(crate) fn parse_phone_relay_reply(text: &str) -> Option<PhoneRelayReplyAction> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "/cancel" || lower == "/deny" {
        return Some(PhoneRelayReplyAction::Cancel);
    }
    if lower == "/send" || lower == "/approve" {
        return Some(PhoneRelayReplyAction::SendUnchanged);
    }
    if lower == "/draft" {
        return Some(PhoneRelayReplyAction::SaveDraft(None));
    }
    if let Some(rest) = trimmed
        .strip_prefix("/draft")
        .or_else(|| trimmed.strip_prefix("/DRAFT"))
        .or_else(|| trimmed.strip_prefix("/Draft"))
        && rest.starts_with(char::is_whitespace)
    {
        let edited = rest.trim();
        return Some(PhoneRelayReplyAction::SaveDraft(
            (!edited.is_empty()).then(|| edited.to_string()),
        ));
    }
    Some(PhoneRelayReplyAction::EditAndSend(trimmed.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_agent(account: AccountId) -> McpAgent {
        McpAgent {
            id: "ag_1".into(),
            name: "Agent".into(),
            account_id: account,
            enabled: true,
            key_prefix: "wzmcp_test".into(),
            key_hmac: "hmac".into(),
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllExceptBlocked,
            allowed_chats: Default::default(),
            chat_overrides: Default::default(),
            auto_approved_chats: Default::default(),
            rate_limit: RateLimitConfig::default(),
            created_at: 0,
            last_used_at: None,
            expires_at: None,
        }
    }

    fn test_app() -> (tempfile::TempDir, App, ChatId, AccountId) {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _events) = App::headless(
            crate::paths::AppDirs::under(dir.path()),
            crate::settings::Settings::default(),
        );
        let account = app.account().id.clone();
        let chat = "123@s.whatsapp.net".to_string();
        app.account_mut().link = crate::backend::LinkStatus::Connected;
        app.account_mut()
            .chats
            .push(crate::model::Chat::new(chat.clone(), "Ada".into()));
        app.mcp.update_config(|cfg| {
            cfg.enabled = true;
            cfg.agents.push(test_agent(account.clone()));
        });
        (dir, app, chat, account)
    }

    fn pending_message(
        account: AccountId,
        chat: &str,
        request_id: &str,
        countdown: u64,
    ) -> (
        PendingWriteApproval,
        tokio::sync::mpsc::UnboundedReceiver<crate::mcp::approval::ApprovalSignal>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            PendingWriteApproval {
                request_id: request_id.into(),
                agent_id: "ag_1".into(),
                agent_name: "Agent".into(),
                agent_prefix: "wzmcp_test".into(),
                agent_color_index: 0,
                account_id: account,
                chat_id: chat.into(),
                chat_title: "Ada".into(),
                preview: McpWritePreview::SendMessage {
                    text: "hello".into(),
                    reply_to: None,
                },
                created_at: Instant::now(),
                timeout: Duration::from_secs(60),
                send_countdown_secs: countdown,
                responder: Some(tx),
            },
            rx,
        )
    }

    #[test]
    fn inline_countdown_undo_resets_and_completion_resolves_once() {
        let (_dir, mut app, chat, account) = test_app();
        let ctx = egui::Context::default();
        let (pending, mut rx) = pending_message(account, &chat, "req_1", 10);
        app.mcp_ui.active_approval = Some(pending);

        app.apply_mcp_action(
            Action::McpInlineApprove {
                request_id: "req_1".into(),
            },
            &ctx,
        );
        assert!(app.mcp_ui.inline_countdown.is_some());
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::CountdownStarted
        );
        assert!(app.mcp_ui.active_approval.is_some());

        let before = app.mcp_ui.active_approval.as_ref().unwrap().created_at;
        app.apply_mcp_action(
            Action::McpInlineUndo {
                request_id: "req_1".into(),
            },
            &ctx,
        );
        assert!(app.mcp_ui.inline_countdown.is_none());
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::ReturnedToPending
        );
        assert!(app.mcp_ui.active_approval.as_ref().unwrap().created_at >= before);
        assert!(rx.try_recv().is_err());

        app.apply_mcp_action(
            Action::McpInlineApprove {
                request_id: "req_1".into(),
            },
            &ctx,
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::CountdownStarted
        );
        app.mcp_ui.inline_countdown.as_mut().unwrap().started =
            Instant::now() - Duration::from_secs(11);
        app.tick_mcp(&ctx);
        assert!(app.mcp_ui.active_approval.is_none());
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::Decision(ApprovalDecision::AllowOnce)
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn locked_target_during_countdown_moves_to_queue_not_sent() {
        let (_dir, mut app, chat, account) = test_app();
        let ctx = egui::Context::default();
        let (pending, mut rx) = pending_message(account, &chat, "req_lock", 5);
        app.mcp_ui.active_approval = Some(pending);
        app.apply_mcp_action(
            Action::McpInlineApprove {
                request_id: "req_lock".into(),
            },
            &ctx,
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::CountdownStarted
        );
        app.account_mut().chats[0].locked = true;
        app.mcp_ui.inline_countdown.as_mut().unwrap().started =
            Instant::now() - Duration::from_secs(6);
        app.tick_mcp(&ctx);
        assert!(app.mcp_ui.active_approval.is_none());
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::Decision(ApprovalDecision::MoveToQueue)
        );
    }

    #[test]
    fn reactions_send_immediately_and_zero_countdown_messages_send_now() {
        let (_dir, mut app, chat, account) = test_app();
        let ctx = egui::Context::default();
        let (mut pending, mut rx) = pending_message(account.clone(), &chat, "req_react", 10);
        pending.preview = McpWritePreview::SendReaction {
            message_id: "m1".into(),
            emoji: "👍".into(),
            target_summary: Some("hello".into()),
        };
        app.mcp_ui.active_approval = Some(pending);
        app.apply_mcp_action(
            Action::McpInlineApprove {
                request_id: "req_react".into(),
            },
            &ctx,
        );
        assert!(app.mcp_ui.inline_countdown.is_none());
        assert!(app.mcp_ui.active_approval.is_none());
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::Decision(ApprovalDecision::AllowOnce)
        );

        let (pending, mut rx) = pending_message(account, &chat, "req_off", 0);
        app.mcp_ui.active_approval = Some(pending);
        app.apply_mcp_action(
            Action::McpInlineApprove {
                request_id: "req_off".into(),
            },
            &ctx,
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::Decision(ApprovalDecision::AllowOnce)
        );
    }

    #[test]
    fn queue_schedule_undo_and_edit_leave_items_in_queue() {
        let (_dir, mut app, chat, account) = test_app();
        let ctx = egui::Context::default();
        let item = QueuedWriteItem {
            id: "q1".into(),
            agent_id: "ag_1".into(),
            agent_name: "Agent".into(),
            agent_prefix: "wzmcp_test".into(),
            agent_color_index: 0,
            account_id: account,
            chat_id: chat.clone(),
            chat_title: "Ada".into(),
            preview: McpWritePreview::SendMessage {
                text: "queued".into(),
                reply_to: None,
            },
            reason: crate::mcp::approval::QueueReason::DeferredByUser,
            queued_at: 0,
            phone_relay: None,
        };
        app.mcp.push_review_queue_item(item.clone());
        app.apply_mcp_action(
            Action::McpQueueScheduleSend {
                item_id: item.id.clone(),
                trust: None,
            },
            &ctx,
        );
        assert_eq!(app.mcp_ui.queue_schedules.len(), 1);
        assert_eq!(app.mcp.review_queue_len(), 1);
        let schedule = app.mcp_ui.queue_schedules[0].id;
        app.apply_mcp_action(Action::McpQueueUndo { schedule }, &ctx);
        assert!(app.mcp_ui.queue_schedules.is_empty());
        assert_eq!(app.mcp.review_queue_len(), 1);

        app.apply_mcp_action(
            Action::McpQueueScheduleSend {
                item_id: item.id.clone(),
                trust: None,
            },
            &ctx,
        );
        assert_eq!(app.mcp_ui.queue_schedules.len(), 1);
        app.apply_mcp_action(
            Action::McpQueueUpdateText {
                item_id: item.id.clone(),
                text: "edited".into(),
            },
            &ctx,
        );
        assert!(app.mcp_ui.queue_schedules.is_empty());
        assert_eq!(app.mcp.review_queue_len(), 1);
    }

    #[test]
    fn queue_send_all_uses_one_shared_countdown_and_dispatches_on_elapsed() {
        let (_dir, mut app, chat, account) = test_app();
        let ctx = egui::Context::default();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = backend;
        for id in ["q1", "q2"] {
            app.mcp.push_review_queue_item(QueuedWriteItem {
                id: id.into(),
                agent_id: "ag_1".into(),
                agent_name: "Agent".into(),
                agent_prefix: "wzmcp_test".into(),
                agent_color_index: 0,
                account_id: account.clone(),
                chat_id: chat.clone(),
                chat_title: "Ada".into(),
                preview: McpWritePreview::SendMessage {
                    text: format!("queued {id}"),
                    reply_to: None,
                },
                reason: crate::mcp::approval::QueueReason::DeferredByUser,
                queued_at: 0,
                phone_relay: None,
            });
        }
        app.apply_mcp_action(Action::McpQueueScheduleSendAll, &ctx);
        assert_eq!(app.mcp_ui.queue_schedules.len(), 1);
        assert_eq!(app.mcp_ui.queue_schedules[0].item_ids.len(), 2);
        assert_eq!(app.mcp.review_queue_len(), 2);
        let schedule = app.mcp_ui.queue_schedules[0].id;
        app.apply_mcp_action(Action::McpQueueUndo { schedule }, &ctx);
        assert!(app.mcp_ui.queue_schedules.is_empty());
        assert_eq!(app.mcp.review_queue_len(), 2);

        app.apply_mcp_action(Action::McpQueueScheduleSendAll, &ctx);
        app.mcp_ui.queue_schedules[0].started = Instant::now() - Duration::from_secs(11);
        app.tick_mcp(&ctx);
        assert!(app.mcp_ui.queue_schedules.is_empty());
        assert_eq!(app.mcp.review_queue_len(), 0);
        let mut sent = 0;
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::McpWrite {
                request: crate::mcp::McpWriteRequest::SendMessage { text, .. },
                ..
            } = command
            {
                assert!(text.starts_with("queued q"));
                sent += 1;
            }
        }
        assert_eq!(sent, 2);
    }

    #[test]
    fn pending_chat_helpers_and_account_cancellation() {
        let (_dir, mut app, chat, account) = test_app();
        let (pending, mut rx) = pending_message(account.clone(), &chat, "req_chat", 10);
        app.mcp_ui.active_approval = Some(pending);
        assert!(app.mcp_pending_for_chat(&account, &chat));
        assert!(app.mcp_inline_proposal(&account, &chat).is_some());
        assert!(
            app.mcp_inline_proposal(&account, "other@s.whatsapp.net")
                .is_none()
        );
        app.cancel_mcp_for_account(&account);
        assert!(app.mcp_ui.active_approval.is_none());
        assert!(!app.mcp_pending_for_chat(&account, &chat));
        assert_eq!(
            rx.try_recv().unwrap(),
            crate::mcp::approval::ApprovalSignal::Decision(ApprovalDecision::Deny)
        );
    }

    #[test]
    fn phone_relay_reaction_parses_standard_and_skinned_emojis() {
        assert_eq!(
            parse_phone_relay_reaction("👍"),
            Some(PhoneRelayReactionKind::Approve)
        );
        assert_eq!(
            parse_phone_relay_reaction("👍🏽"),
            Some(PhoneRelayReactionKind::Approve)
        );
        assert_eq!(
            parse_phone_relay_reaction("❤️"),
            Some(PhoneRelayReactionKind::Approve)
        );
        assert_eq!(
            parse_phone_relay_reaction("✅"),
            Some(PhoneRelayReactionKind::Approve)
        );
        assert_eq!(
            parse_phone_relay_reaction("📝"),
            Some(PhoneRelayReactionKind::SaveDraft)
        );
        assert_eq!(
            parse_phone_relay_reaction("💾"),
            Some(PhoneRelayReactionKind::SaveDraft)
        );
        assert_eq!(
            parse_phone_relay_reaction("❌"),
            Some(PhoneRelayReactionKind::Dismiss)
        );
        assert_eq!(
            parse_phone_relay_reaction("👎🏻"),
            Some(PhoneRelayReactionKind::Dismiss)
        );
        assert_eq!(parse_phone_relay_reaction("🎉"), None);
    }

    #[test]
    fn phone_relay_reply_parses_commands_and_edits() {
        assert_eq!(
            parse_phone_relay_reply("/cancel"),
            Some(PhoneRelayReplyAction::Cancel)
        );
        assert_eq!(
            parse_phone_relay_reply(" /DENY "),
            Some(PhoneRelayReplyAction::Cancel)
        );
        assert_eq!(
            parse_phone_relay_reply("/send"),
            Some(PhoneRelayReplyAction::SendUnchanged)
        );
        assert_eq!(
            parse_phone_relay_reply("/draft"),
            Some(PhoneRelayReplyAction::SaveDraft(None))
        );
        assert_eq!(
            parse_phone_relay_reply("/draft Updated draft text"),
            Some(PhoneRelayReplyAction::SaveDraft(Some(
                "Updated draft text".into()
            )))
        );
        assert_eq!(
            parse_phone_relay_reply("Actually send this instead"),
            Some(PhoneRelayReplyAction::EditAndSend(
                "Actually send this instead".into()
            ))
        );
        assert_eq!(parse_phone_relay_reply("   "), None);
    }
}
