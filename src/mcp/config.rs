//! Encrypted configuration for the local MCP server and outbound webhooks.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{AccountId, ChatId};

/// Default localhost port for the Streamable HTTP MCP server.
pub const DEFAULT_MCP_PORT: u16 = 3847;
/// Default seconds before a pending write-approval popup auto-denies.
pub const DEFAULT_APPROVAL_TIMEOUT_SECS: u64 = 60;
/// Default countdown in seconds after approval before an MCP send is dispatched.
pub const DEFAULT_SEND_COUNTDOWN_SECS: u64 = 10;
/// Maximum configurable send countdown in seconds.
pub const MAX_SEND_COUNTDOWN_SECS: u64 = 30;
/// Segmented choices offered in MCP settings.
pub const SEND_COUNTDOWN_PRESETS: [u64; 5] = [0, 5, 10, 15, 30];
/// Default audit log retention window in days.
pub const DEFAULT_AUDIT_RETENTION_DAYS: u32 = 30;
/// Default maximum audit log entries retained.
pub const DEFAULT_AUDIT_MAX_ROWS: usize = 10_000;
/// Consecutive webhook failures before opening the circuit breaker.
pub const WEBHOOK_CIRCUIT_THRESHOLD: u32 = 10;
/// Shortest and longest wait before a combined webhook delivery (1 hour max).
pub const WEBHOOK_AGGREGATE_MIN_SECS: u32 = 5;
pub const WEBHOOK_AGGREGATE_MAX_SECS: u32 = 3600;
/// Shortest and longest typing extension step.
pub const WEBHOOK_TYPING_EXTEND_MIN_SECS: u32 = 5;
pub const WEBHOOK_TYPING_EXTEND_MAX_SECS: u32 = 600;

/// Access level granted to a specific chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatAccessLevel {
    /// Read, media download (if agent permits), and write (subject to write guard).
    #[default]
    Full,
    /// Read and media download allowed; all write tools denied.
    ReadOnly,
    /// Completely hidden from listings, search, tools, and webhooks.
    Blocked,
}

impl ChatAccessLevel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::ReadOnly => "Read-only",
            Self::Blocked => "Blocked",
        }
    }
}

/// How mutating MCP tools (`send_message`, `send_reaction`) are guarded for a single agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WritePolicy {
    /// Every write shows the UI confirmation popup.
    #[default]
    AlwaysAsk,
    /// Writes from THIS agent auto-approve (still subject to chat rules & rate limits).
    AllowAlways,
    /// Read-only agent; all write calls are denied.
    DenyAll,
}

impl WritePolicy {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AlwaysAsk => "Always ask",
            Self::AllowAlways => "Always allow",
            Self::DenyAll => "Deny all",
        }
    }
}

/// Which chats an agent or webhook can see by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatScopeMode {
    /// All unlocked chats except globally or per-agent blocked ones.
    #[default]
    AllExceptBlocked,
    /// Only chats explicitly listed in `allowed_chats`.
    AllowlistOnly,
}

impl ChatScopeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AllExceptBlocked => "All except blocked",
            Self::AllowlistOnly => "Allowlist only",
        }
    }
}

/// Sliding-window per-minute rate limits for one agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitConfig {
    pub read_per_min: u32,
    pub media_per_min: u32,
    pub write_per_min: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            read_per_min: 60,
            media_per_min: 15,
            write_per_min: 15,
        }
    }
}

/// One registered local AI agent / MCP client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAgent {
    pub id: String,
    pub name: String,
    pub account_id: AccountId,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Public non-secret prefix shown in UI and audit logs (e.g. `wzmcp_a1b2c3d4`).
    pub key_prefix: String,
    /// Hex-encoded HMAC-SHA256 digest of the full API key using the OS-keyring pepper.
    pub key_hmac: String,
    #[serde(default = "default_true")]
    pub allow_read: bool,
    #[serde(default = "default_true")]
    pub allow_media_download: bool,
    #[serde(default = "default_true")]
    pub allow_write: bool,
    #[serde(default)]
    pub write_policy: WritePolicy,
    #[serde(default)]
    pub chat_scope: ChatScopeMode,
    /// Chats explicitly permitted when `chat_scope == ChatScopeMode::AllowlistOnly`.
    #[serde(default)]
    pub allowed_chats: HashSet<ChatId>,
    /// Per-chat access overrides for this agent (can only further restrict global rules).
    #[serde(default)]
    pub chat_overrides: BTreeMap<ChatId, ChatAccessLevel>,
    /// Chats where the user chose "Always allow in this chat" for THIS agent only.
    #[serde(default)]
    pub auto_approved_chats: HashSet<ChatId>,
    #[serde(default)]
    pub rate_limit: RateLimitConfig,
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

impl McpAgent {
    /// Returns a stable color index derived from the agent id for monogram avatars.
    pub fn avatar_color_index(&self) -> usize {
        self.id
            .bytes()
            .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize))
    }

    /// Monogram initials (1–2 chars) for custom agent avatar pills.
    pub fn initials(&self) -> String {
        let mut parts = self.name.split_whitespace();
        let first = parts
            .next()
            .and_then(|w| w.chars().next())
            .unwrap_or('A');
        let second = parts.next().and_then(|w| w.chars().next());
        match second {
            Some(c) => format!("{}{}", first.to_uppercase(), c.to_uppercase()),
            None => first.to_uppercase().to_string(),
        }
    }
}

/// Live WhatsApp events that can trigger outbound webhooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookEventKind {
    MessageReceived,
    ReactionReceived,
    MentionReceived,
    MessageEdited,
    MessageDeleted,
    MediaDownloaded,
    MessageSent,
}

impl WebhookEventKind {
    pub const ALL: [Self; 7] = [
        Self::MessageReceived,
        Self::ReactionReceived,
        Self::MentionReceived,
        Self::MessageEdited,
        Self::MessageDeleted,
        Self::MediaDownloaded,
        Self::MessageSent,
    ];

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::MessageReceived => "message.received",
            Self::ReactionReceived => "reaction.received",
            Self::MentionReceived => "mention.received",
            Self::MessageEdited => "message.edited",
            Self::MessageDeleted => "message.deleted",
            Self::MediaDownloaded => "media.downloaded",
            Self::MessageSent => "message.sent",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MessageReceived => "Incoming message",
            Self::ReactionReceived => "Reaction",
            Self::MentionReceived => "@Mention in group",
            Self::MessageEdited => "Message edited",
            Self::MessageDeleted => "Message deleted",
            Self::MediaDownloaded => "Media downloaded",
            Self::MessageSent => "Outgoing message (self)",
        }
    }
}

/// How much content a webhook payload carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookPayloadMode {
    /// Includes message text, reply-to metadata, and media state.
    #[default]
    Full,
    /// Sends only chat_id, message_id, sender_id, timestamp, and flags so the
    /// woken agent pulls full content through authenticated local MCP.
    MetadataOnly,
}

impl WebhookPayloadMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Full => "Full payload",
            Self::MetadataOnly => "Metadata only (wake-up)",
        }
    }
}

/// Network boundary for outbound webhook delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookNetworkMode {
    /// Strictly loopback (`127.0.0.1`, `::1`, `localhost`), verified post-DNS.
    #[default]
    LocalhostOnly,
    /// Explicit opt-in for remote HTTPS endpoints (blocks plain HTTP, redirects,
    /// RFC1918 private networks, link-local, and cloud metadata IPs).
    HttpsRemote,
}

impl WebhookNetworkMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LocalhostOnly => "Localhost only",
            Self::HttpsRemote => "Remote HTTPS",
        }
    }
}

/// Chat filtering strategy for a webhook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WebhookChatScope {
    /// Inherits chat rules and allowlist from an existing MCP agent.
    LinkedAgent { agent_id: String },
    /// Independent chat filter for this webhook.
    Custom {
        #[serde(default)]
        scope_mode: ChatScopeMode,
        #[serde(default)]
        allowed_chats: HashSet<ChatId>,
        #[serde(default)]
        blocked_chats: HashSet<ChatId>,
    },
}

impl Default for WebhookChatScope {
    fn default() -> Self {
        Self::Custom {
            scope_mode: ChatScopeMode::AllExceptBlocked,
            allowed_chats: HashSet::new(),
            blocked_chats: HashSet::new(),
        }
    }
}

/// Outbound authentication sent with every webhook HTTP POST so receivers
/// expecting a bearer token or custom header (e.g. OpenClaw `/hooks/wake`,
/// n8n, FastAPI) never reject deliveries with `401 Unauthorized`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookAuthMode {
    /// Only `X-WhatZap-Signature-256` HMAC signing (no `Authorization` header).
    #[default]
    None,
    /// Sends `Authorization: Bearer <auth_token>` alongside HMAC signing.
    BearerToken,
    /// Sends `<auth_header_name>: <auth_token>` alongside HMAC signing.
    CustomHeader,
}

impl WebhookAuthMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "HMAC signature only",
            Self::BearerToken => "Bearer token (Authorization)",
            Self::CustomHeader => "Custom header token",
        }
    }

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::BearerToken => "bearer_token",
            Self::CustomHeader => "custom_header",
        }
    }
}

/// JSON envelope format emitted on outbound webhook POSTs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookPayloadFormat {
    /// Standard WhatZap Desktop structured JSON (`delivery_id`, `event`, `sent_at`, `meta`, `data`).
    #[default]
    WhatZapStandard,
    /// Adds top-level `"text"` and `"mode": "now"` alongside `"whatzap"` metadata so
    /// agent wake endpoints (e.g. OpenClaw `/hooks/wake`) work directly out of the box.
    WakeCompatible,
}

impl WebhookPayloadFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::WhatZapStandard => "WhatZap Standard JSON",
            Self::WakeCompatible => "Agent Wake Compatible (text + mode)",
        }
    }

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::WhatZapStandard => "whatzap_standard",
            Self::WakeCompatible => "wake_compatible",
        }
    }
}

/// Direction filter for message/reaction events dispatched to a webhook.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookDirectionFilter {
    #[default]
    All,
    IncomingOnly,
    OutgoingOnly,
}

impl WebhookDirectionFilter {
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "Incoming & outgoing",
            Self::IncomingOnly => "Incoming only",
            Self::OutgoingOnly => "Outgoing only (self)",
        }
    }

    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::IncomingOnly => "incoming_only",
            Self::OutgoingOnly => "outgoing_only",
        }
    }
}

/// Outbound webhook subscription to wake agents or integrate custom apps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookConfig {
    pub id: String,
    pub name: String,
    pub account_id: AccountId,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub network_mode: WebhookNetworkMode,
    /// Signing secret (`whsec_...`) stored inside the AES-256-GCM encrypted config file.
    pub signing_secret: String,
    /// Outbound HTTP authentication mode (`None`, `BearerToken`, or `CustomHeader`).
    #[serde(default)]
    pub auth_mode: WebhookAuthMode,
    /// Custom header name used when `auth_mode == WebhookAuthMode::CustomHeader` (e.g. `X-OpenClaw-Token`).
    #[serde(default)]
    pub auth_header_name: String,
    /// Outbound bearer/API token stored inside the AES-256-GCM encrypted config file.
    #[serde(default)]
    pub auth_token: String,
    /// Optional additional HTTP headers validated against CRLF/reserved header injection.
    #[serde(default)]
    pub custom_headers: BTreeMap<String, String>,
    /// Payload envelope shape (`WhatZapStandard` or `WakeCompatible`).
    #[serde(default)]
    pub payload_format: WebhookPayloadFormat,
    /// Set when registered programmatically by an authenticated MCP agent.
    #[serde(default)]
    pub owner_agent_id: Option<String>,
    #[serde(default = "default_webhook_events")]
    pub events: BTreeSet<WebhookEventKind>,
    #[serde(default)]
    pub payload_mode: WebhookPayloadMode,
    #[serde(default)]
    pub chat_scope: WebhookChatScope,
    #[serde(default = "default_true")]
    pub include_direct: bool,
    #[serde(default = "default_true")]
    pub include_groups: bool,
    #[serde(default)]
    pub include_channels: bool,
    /// Filter by message/reaction direction (`All`, `IncomingOnly`, `OutgoingOnly`).
    #[serde(default)]
    pub from_me_filter: WebhookDirectionFilter,
    /// Optional subset of chat IDs (within the webhook's allowed scope) to fire for.
    #[serde(default)]
    pub filter_chat_ids: HashSet<ChatId>,
    /// Optional chat IDs explicitly excluded from this webhook.
    #[serde(default)]
    pub exclude_chat_ids: HashSet<ChatId>,
    /// Optional sender JIDs filter (e.g. only fire when a specific contact speaks in a group).
    #[serde(default)]
    pub filter_sender_ids: HashSet<String>,
    /// Optional content kind filter (`"text"`, `"image"`, `"video"`, `"audio"`, `"document"`, `"sticker"`).
    #[serde(default)]
    pub filter_content_kinds: BTreeSet<String>,
    /// Only fire on events carrying a media attachment.
    #[serde(default)]
    pub only_with_media: bool,
    /// Only fire on events quoting/replying to another message.
    #[serde(default)]
    pub only_with_reply: bool,
    /// Optional prefix (e.g. `@ai ` or `/ask`) required on incoming text to fire.
    #[serde(default)]
    pub trigger_prefix: String,
    /// Optional keywords (matches ANY by default, or ALL when `trigger_keywords_all` is true).
    #[serde(default)]
    pub trigger_keywords: Vec<String>,
    /// When true, ALL `trigger_keywords` must appear in the text instead of ANY.
    #[serde(default)]
    pub trigger_keywords_all: bool,
    /// When true, `trigger_prefix` and `trigger_keywords` matching is case-sensitive.
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default = "default_webhook_rate")]
    pub rate_limit_per_min: u32,
    /// Wait and combine incoming messages of one chat into a single delivery
    /// instead of firing on the first one. Off = deliver directly.
    #[serde(default)]
    pub aggregate_enabled: bool,
    /// Seconds to wait, counted from the first message of a chat, before the
    /// combined event is delivered (`WEBHOOK_AGGREGATE_MIN_SECS..=WEBHOOK_AGGREGATE_MAX_SECS`).
    #[serde(default = "default_aggregate_delay")]
    pub aggregate_delay_secs: u32,
    /// Keep waiting while the contact is still typing when the countdown ends.
    #[serde(default = "default_true")]
    pub typing_extend_enabled: bool,
    /// Seconds a typing contact keeps the countdown alive past "now"
    /// (`WEBHOOK_TYPING_EXTEND_MIN_SECS..=WEBHOOK_TYPING_EXTEND_MAX_SECS`).
    #[serde(default = "default_typing_extend")]
    pub typing_extend_secs: u32,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub circuit_open_until: Option<i64>,
    #[serde(default)]
    pub total_delivered: u64,
    #[serde(default)]
    pub total_failed: u64,
    #[serde(default)]
    pub last_status: Option<u16>,
    #[serde(default)]
    pub last_latency_ms: Option<u64>,
    #[serde(default)]
    pub last_delivered_at: Option<i64>,
    #[serde(default)]
    pub last_error: Option<String>,
    pub created_at: i64,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            account_id: AccountId::first(),
            url: String::new(),
            enabled: true,
            network_mode: WebhookNetworkMode::LocalhostOnly,
            signing_secret: String::new(),
            auth_mode: WebhookAuthMode::None,
            auth_header_name: String::new(),
            auth_token: String::new(),
            custom_headers: BTreeMap::new(),
            payload_format: WebhookPayloadFormat::WhatZapStandard,
            owner_agent_id: None,
            events: default_webhook_events(),
            payload_mode: WebhookPayloadMode::Full,
            chat_scope: WebhookChatScope::default(),
            include_direct: true,
            include_groups: true,
            include_channels: false,
            from_me_filter: WebhookDirectionFilter::All,
            filter_chat_ids: HashSet::new(),
            exclude_chat_ids: HashSet::new(),
            filter_sender_ids: HashSet::new(),
            filter_content_kinds: BTreeSet::new(),
            only_with_media: false,
            only_with_reply: false,
            trigger_prefix: String::new(),
            trigger_keywords: Vec::new(),
            trigger_keywords_all: false,
            case_sensitive: false,
            rate_limit_per_min: default_webhook_rate(),
            aggregate_enabled: false,
            aggregate_delay_secs: default_aggregate_delay(),
            typing_extend_enabled: true,
            typing_extend_secs: default_typing_extend(),
            consecutive_failures: 0,
            circuit_open_until: None,
            total_delivered: 0,
            total_failed: 0,
            last_status: None,
            last_latency_ms: None,
            last_delivered_at: None,
            last_error: None,
            created_at: 0,
        }
    }
}

impl WebhookConfig {
    /// Whether incoming messages are held and combined before delivery.
    pub const fn aggregation_active(&self) -> bool {
        self.aggregate_enabled
    }

    /// The configured countdown, clamped to the supported range.
    pub fn aggregate_delay(&self) -> u32 {
        self.aggregate_delay_secs
            .clamp(WEBHOOK_AGGREGATE_MIN_SECS, WEBHOOK_AGGREGATE_MAX_SECS)
    }

    /// The typing extension, clamped, or `None` while it is switched off.
    pub fn typing_extend(&self) -> Option<u32> {
        self.typing_extend_enabled.then(|| {
            self.typing_extend_secs
                .clamp(WEBHOOK_TYPING_EXTEND_MIN_SECS, WEBHOOK_TYPING_EXTEND_MAX_SECS)
        })
    }

    /// Brings the delay settings into their supported ranges.
    pub fn clamp_aggregation(&mut self) {
        self.aggregate_delay_secs = self.aggregate_delay();
        self.typing_extend_secs = self
            .typing_extend_secs
            .clamp(WEBHOOK_TYPING_EXTEND_MIN_SECS, WEBHOOK_TYPING_EXTEND_MAX_SECS);
    }

    /// Returns true while the circuit breaker is open.
    pub fn is_circuit_open(&self, now: i64) -> bool {
        self.circuit_open_until.is_some_and(|until| until > now)
    }

    /// Masked secret prefix safe for UI display (`whsec_a1b2…`).
    pub fn masked_secret(&self) -> String {
        let prefix: String = self.signing_secret.chars().take(12).collect();
        format!("{prefix}…")
    }

    /// Masked outbound auth token preview safe for UI / MCP display.
    pub fn masked_auth_token(&self) -> Option<String> {
        let trimmed = self.auth_token.trim();
        if trimmed.is_empty() {
            return None;
        }
        let prefix: String = trimmed.chars().take(6).collect();
        Some(format!("{prefix}••••"))
    }
}

/// Configuration for forwarding timed-out or queued MCP approvals to the user's
/// phone via a self-chat or dedicated WhatsApp group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneRelayConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Account used to send relay messages and listen for `from_me` reactions/replies.
    #[serde(default = "default_first_account")]
    pub account_id: AccountId,
    /// `None` = self-chat ("Message Yourself"); `Some(chat_id)` = chosen group or contact.
    #[serde(default)]
    pub chat_id: Option<ChatId>,
    #[serde(default = "default_true")]
    pub relay_on_timeout: bool,
    #[serde(default = "default_true")]
    pub relay_on_busy: bool,
    #[serde(default)]
    pub relay_on_defer: bool,
    /// Allow replying to a relay card from your phone to edit text before sending.
    #[serde(default = "default_true")]
    pub allow_reply_edit: bool,
}

impl Default for PhoneRelayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            account_id: AccountId::first(),
            chat_id: None,
            relay_on_timeout: true,
            relay_on_busy: true,
            relay_on_defer: false,
            allow_reply_edit: true,
        }
    }
}

fn default_first_account() -> AccountId {
    AccountId::first()
}

/// Complete persisted MCP & Webhook settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Automatically pause MCP & webhook traffic while App Lock is active.
    #[serde(default = "default_true")]
    pub pause_when_locked: bool,
    /// Seconds before pending write-guard popups move to Review Queue.
    #[serde(default = "default_approval_timeout")]
    pub approval_timeout_secs: u64,
    /// Seconds after local approval before a send is dispatched; 0 sends immediately.
    #[serde(default = "default_send_countdown")]
    pub send_countdown_secs: u64,
    /// When false, message content previews are stored as `[redacted]` in the audit log.
    #[serde(default)]
    pub log_message_previews: bool,
    #[serde(default = "default_retention_days")]
    pub audit_retention_days: u32,
    #[serde(default = "default_max_rows")]
    pub audit_max_rows: usize,
    #[serde(default)]
    pub agents: Vec<McpAgent>,
    /// Global chat restrictions keyed by `AccountId.as_str()` -> `ChatId` -> `ChatAccessLevel`.
    #[serde(default)]
    pub global_chat_rules: BTreeMap<String, BTreeMap<ChatId, ChatAccessLevel>>,
    #[serde(default)]
    pub webhooks: Vec<WebhookConfig>,
    #[serde(default)]
    pub phone_relay: PhoneRelayConfig,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_MCP_PORT,
            pause_when_locked: true,
            approval_timeout_secs: DEFAULT_APPROVAL_TIMEOUT_SECS,
            send_countdown_secs: DEFAULT_SEND_COUNTDOWN_SECS,
            log_message_previews: false,
            audit_retention_days: DEFAULT_AUDIT_RETENTION_DAYS,
            audit_max_rows: DEFAULT_AUDIT_MAX_ROWS,
            agents: Vec::new(),
            global_chat_rules: BTreeMap::new(),
            webhooks: Vec::new(),
            phone_relay: PhoneRelayConfig::default(),
        }
    }
}

impl McpConfig {
    pub fn endpoint_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    pub fn global_chat_level(&self, account_id: &AccountId, chat_id: &str) -> ChatAccessLevel {
        self.global_chat_rules
            .get(account_id.as_str())
            .and_then(|map| map.get(chat_id))
            .copied()
            .unwrap_or(ChatAccessLevel::Full)
    }

    pub fn set_global_chat_level(
        &mut self,
        account_id: &AccountId,
        chat_id: ChatId,
        level: ChatAccessLevel,
    ) {
        let entry = self
            .global_chat_rules
            .entry(account_id.as_str().to_string())
            .or_default();
        if level == ChatAccessLevel::Full {
            entry.remove(&chat_id);
        } else {
            entry.insert(chat_id, level);
        }
    }

    /// Effective send countdown in seconds, clamped to the supported range.
    pub fn send_countdown(&self) -> u64 {
        self.send_countdown_secs.min(MAX_SEND_COUNTDOWN_SECS)
    }

    pub fn agent(&self, agent_id: &str) -> Option<&McpAgent> {
        self.agents.iter().find(|a| a.id == agent_id)
    }

    pub fn agent_mut(&mut self, agent_id: &str) -> Option<&mut McpAgent> {
        self.agents.iter_mut().find(|a| a.id == agent_id)
    }

    pub fn webhook(&self, webhook_id: &str) -> Option<&WebhookConfig> {
        self.webhooks.iter().find(|w| w.id == webhook_id)
    }

    pub fn webhook_mut(&mut self, webhook_id: &str) -> Option<&mut WebhookConfig> {
        self.webhooks.iter_mut().find(|w| w.id == webhook_id)
    }

    /// Loads encrypted MCP configuration from disk, returning defaults if absent.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(err).context("Could not read MCP configuration"),
        };
        let json = if crate::archive::is_encrypted_blob(&raw) {
            crate::archive::decrypt_sensitive_text(&raw)
                .context("Could not decrypt MCP configuration")?
        } else {
            raw
        };
        serde_json::from_str(&json).context("Invalid MCP configuration JSON")
    }

    /// Saves MCP configuration encrypted under the OS keyring with `0o600` permissions.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(self).context("Could not serialize MCP configuration")?;
        let encrypted = crate::archive::encrypt_sensitive_text(&json)
            .context("Could not encrypt MCP configuration")?;
        let tmp = path.with_extension("enc.tmp");
        write_private_file(&tmp, encrypted.as_bytes())?;
        fs::rename(&tmp, path).context("Could not atomically replace MCP configuration")?;
        Ok(())
    }
}

fn write_private_file(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

const fn default_true() -> bool {
    true
}
const fn default_port() -> u16 {
    DEFAULT_MCP_PORT
}
const fn default_approval_timeout() -> u64 {
    DEFAULT_APPROVAL_TIMEOUT_SECS
}
const fn default_send_countdown() -> u64 {
    DEFAULT_SEND_COUNTDOWN_SECS
}
const fn default_retention_days() -> u32 {
    DEFAULT_AUDIT_RETENTION_DAYS
}
const fn default_max_rows() -> usize {
    DEFAULT_AUDIT_MAX_ROWS
}
const fn default_webhook_rate() -> u32 {
    60
}
const fn default_aggregate_delay() -> u32 {
    300
}
const fn default_typing_extend() -> u32 {
    60
}
fn default_webhook_events() -> BTreeSet<WebhookEventKind> {
    [
        WebhookEventKind::MessageReceived,
        WebhookEventKind::ReactionReceived,
        WebhookEventKind::MentionReceived,
    ]
    .into_iter()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_config_round_trip_hides_secrets_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp_config.enc");

        let mut cfg = McpConfig {
            enabled: true,
            port: 3901,
            ..Default::default()
        };
        cfg.webhooks.push(WebhookConfig {
            id: "wh_1".into(),
            name: "Local Agent".into(),
            account_id: AccountId::first(),
            url: "http://127.0.0.1:8787/hook".into(),
            signing_secret: "whsec_super_secret_value_12345".into(),
            auth_mode: WebhookAuthMode::BearerToken,
            auth_token: "tok_secret_bearer_999".into(),
            created_at: 1_700_000_000,
            ..Default::default()
        });

        cfg.save(&path).unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(crate::archive::is_encrypted_blob(&on_disk));
        assert!(!on_disk.contains("whsec_super_secret_value_12345"));
        assert!(!on_disk.contains("tok_secret_bearer_999"));
        assert!(!on_disk.contains("127.0.0.1:8787"));

        let loaded = McpConfig::load(&path).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn webhook_delay_settings_default_off_clamp_and_load_from_old_files() {
        let wh = WebhookConfig::default();
        assert!(!wh.aggregation_active());
        assert_eq!(wh.aggregate_delay(), 300);
        assert_eq!(wh.typing_extend(), Some(60));
        let mut wh = WebhookConfig {
            aggregate_enabled: true,
            aggregate_delay_secs: 99_999,
            typing_extend_secs: 1,
            ..Default::default()
        };
        wh.clamp_aggregation();
        assert_eq!(wh.aggregate_delay_secs, WEBHOOK_AGGREGATE_MAX_SECS);
        assert_eq!(wh.typing_extend_secs, WEBHOOK_TYPING_EXTEND_MIN_SECS);
        wh.typing_extend_enabled = false;
        assert_eq!(wh.typing_extend(), None);
        // A webhook saved before these fields existed still loads, delivering directly.
        let mut json = serde_json::to_value(WebhookConfig::default()).unwrap();
        for key in ["aggregate_enabled", "aggregate_delay_secs", "typing_extend_enabled", "typing_extend_secs"] {
            json.as_object_mut().unwrap().remove(key);
        }
        let old: WebhookConfig = serde_json::from_value(json).unwrap();
        assert!(!old.aggregate_enabled);
        assert_eq!(old.aggregate_delay_secs, 300);
    }

    #[test]
    fn send_countdown_defaults_to_ten_and_clamps_to_thirty() {
        let cfg = McpConfig::default();
        assert_eq!(cfg.send_countdown_secs, 10);
        assert_eq!(cfg.send_countdown(), 10);

        let mut clamped = cfg;
        clamped.send_countdown_secs = 999;
        assert_eq!(clamped.send_countdown(), 30);

        clamped.send_countdown_secs = 0;
        assert_eq!(clamped.send_countdown(), 0);
    }
}
