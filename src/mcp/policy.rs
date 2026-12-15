//! Pure access-control policy engine shared by MCP tools and outbound webhooks.

use crate::model::{ChatId, ChatKind};

use super::config::{
    ChatAccessLevel, ChatScopeMode, McpAgent, McpConfig, WebhookChatScope, WebhookConfig,
    WebhookEventKind, WritePolicy,
};

/// Why a read, media download, or write request was denied by policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyDenial {
    ServerDisabled,
    AppLocked,
    ChatLocked,
    ChatBlocked,
    ChatReadOnly,
    ReadDisabledForAgent,
    MediaDownloadDisabledForAgent,
    WriteDisabledForAgent,
}

impl PolicyDenial {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ServerDisabled => "server_disabled",
            Self::AppLocked => "app_locked",
            Self::ChatLocked => "chat_locked",
            Self::ChatBlocked => "chat_blocked",
            Self::ChatReadOnly => "chat_read_only",
            Self::ReadDisabledForAgent => "read_disabled",
            Self::MediaDownloadDisabledForAgent => "media_download_disabled",
            Self::WriteDisabledForAgent => "write_disabled",
        }
    }

    pub const fn message(&self) -> &'static str {
        match self {
            Self::ServerDisabled => "MCP server is disabled",
            Self::AppLocked => "Access is paused while WhatZap Desktop is locked",
            Self::ChatLocked => "This chat is locked and inaccessible to agents",
            Self::ChatBlocked => "Access to this chat is blocked by policy",
            Self::ChatReadOnly => "This chat is configured as read-only for MCP",
            Self::ReadDisabledForAgent => "Read access is disabled for this agent",
            Self::MediaDownloadDisabledForAgent => {
                "Media download access is disabled for this agent"
            }
            Self::WriteDisabledForAgent => "Write access is disabled for this agent",
        }
    }
}

/// Decision for a mutating MCP call (`send_message` or `send_reaction`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteDecision {
    AutoApprove,
    NeedsConfirmation,
    Deny(PolicyDenial),
}

/// Computes the strictest effective chat access level for an agent on a chat.
///
/// Precedence (strictest wins):
/// 1. Locked chat -> `Blocked`
/// 2. Global per-chat rule (`Blocked` > `ReadOnly` > `Full`)
/// 3. Agent `AllowlistOnly` mode (not in `allowed_chats` -> `Blocked`)
/// 4. Agent per-chat override (`Blocked` > `ReadOnly` > `Full`)
pub fn effective_chat_access(
    config: &McpConfig,
    agent: &McpAgent,
    chat_id: &str,
    is_locked: bool,
) -> ChatAccessLevel {
    if is_locked {
        return ChatAccessLevel::Blocked;
    }

    let global = config.global_chat_level(&agent.account_id, chat_id);
    if global == ChatAccessLevel::Blocked {
        return ChatAccessLevel::Blocked;
    }

    if agent.chat_scope == ChatScopeMode::AllowlistOnly && !agent.allowed_chats.contains(chat_id) {
        return ChatAccessLevel::Blocked;
    }

    let agent_override = agent
        .chat_overrides
        .get(chat_id)
        .copied()
        .unwrap_or(ChatAccessLevel::Full);

    // ChatAccessLevel derives Ord: Full < ReadOnly < Blocked, so max() picks strictest.
    global.max(agent_override)
}

/// Checks whether an agent may perform a read operation on a specific chat.
pub fn check_chat_read(
    config: &McpConfig,
    agent: &McpAgent,
    chat_id: &str,
    is_locked: bool,
    app_locked: bool,
) -> Result<(), PolicyDenial> {
    if !config.enabled {
        return Err(PolicyDenial::ServerDisabled);
    }
    if app_locked && config.pause_when_locked {
        return Err(PolicyDenial::AppLocked);
    }
    if !agent.allow_read {
        return Err(PolicyDenial::ReadDisabledForAgent);
    }
    if is_locked {
        return Err(PolicyDenial::ChatLocked);
    }
    if effective_chat_access(config, agent, chat_id, false) == ChatAccessLevel::Blocked {
        return Err(PolicyDenial::ChatBlocked);
    }
    Ok(())
}

/// Checks whether an agent may execute an account-wide read tool (`list_chats`,
/// `search_messages`, `list_contacts`, `get_unread_summary`). Individual chats
/// are filtered afterward with [`effective_chat_access`].
pub fn check_account_read(
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
) -> Result<(), PolicyDenial> {
    if !config.enabled {
        return Err(PolicyDenial::ServerDisabled);
    }
    if app_locked && config.pause_when_locked {
        return Err(PolicyDenial::AppLocked);
    }
    if !agent.allow_read {
        return Err(PolicyDenial::ReadDisabledForAgent);
    }
    Ok(())
}

/// Checks whether an agent may trigger `download_media` on a chat.
pub fn check_media_download(
    config: &McpConfig,
    agent: &McpAgent,
    chat_id: &str,
    is_locked: bool,
    app_locked: bool,
) -> Result<(), PolicyDenial> {
    check_chat_read(config, agent, chat_id, is_locked, app_locked)?;
    if !agent.allow_media_download {
        return Err(PolicyDenial::MediaDownloadDisabledForAgent);
    }
    Ok(())
}

/// Evaluates whether a write tool (`send_message`, `send_reaction`) should
/// auto-approve, prompt the user with the UI confirmation popup, or be denied.
pub fn check_write(
    config: &McpConfig,
    agent: &McpAgent,
    chat_id: &str,
    is_locked: bool,
    app_locked: bool,
) -> WriteDecision {
    if !config.enabled {
        return WriteDecision::Deny(PolicyDenial::ServerDisabled);
    }
    if app_locked && config.pause_when_locked {
        return WriteDecision::Deny(PolicyDenial::AppLocked);
    }
    if is_locked {
        return WriteDecision::Deny(PolicyDenial::ChatLocked);
    }
    match effective_chat_access(config, agent, chat_id, false) {
        ChatAccessLevel::Blocked => return WriteDecision::Deny(PolicyDenial::ChatBlocked),
        ChatAccessLevel::ReadOnly => return WriteDecision::Deny(PolicyDenial::ChatReadOnly),
        ChatAccessLevel::Full => {}
    }
    if !agent.allow_write || agent.write_policy == WritePolicy::DenyAll {
        return WriteDecision::Deny(PolicyDenial::WriteDisabledForAgent);
    }
    if agent.write_policy == WritePolicy::AllowAlways || agent.auto_approved_chats.contains(chat_id)
    {
        return WriteDecision::AutoApprove;
    }
    WriteDecision::NeedsConfirmation
}

/// Checks whether a live WhatsApp event should be dispatched to a given webhook.
#[allow(clippy::too_many_arguments)]
pub fn should_dispatch_webhook(
    config: &McpConfig,
    webhook: &WebhookConfig,
    event_kind: WebhookEventKind,
    account_id: &str,
    chat_id: &ChatId,
    chat_kind: ChatKind,
    is_locked: bool,
    app_locked: bool,
    text_for_trigger: Option<&str>,
    now_unix: i64,
) -> bool {
    if !webhook.enabled || webhook.is_circuit_open(now_unix) {
        return false;
    }
    if app_locked && config.pause_when_locked {
        return false;
    }
    if webhook.account_id.as_str() != account_id {
        return false;
    }
    if !webhook.events.contains(&event_kind) {
        return false;
    }
    // Locked chats and globally blocked chats NEVER leak to webhooks.
    if is_locked
        || config.global_chat_level(&webhook.account_id, chat_id) == ChatAccessLevel::Blocked
    {
        return false;
    }
    let kind_ok = match chat_kind {
        ChatKind::Direct => webhook.include_direct,
        ChatKind::Group => webhook.include_groups,
        ChatKind::Broadcast => webhook.include_channels,
    };
    if !kind_ok {
        return false;
    }
    match &webhook.chat_scope {
        WebhookChatScope::LinkedAgent { agent_id } => {
            let Some(agent) = config.agent(agent_id) else {
                return false;
            };
            if !agent.enabled || !agent.allow_read {
                return false;
            }
            if effective_chat_access(config, agent, chat_id, is_locked) == ChatAccessLevel::Blocked
            {
                return false;
            }
        }
        WebhookChatScope::Custom {
            scope_mode,
            allowed_chats,
            blocked_chats,
        } => {
            if blocked_chats.contains(chat_id) {
                return false;
            }
            if *scope_mode == ChatScopeMode::AllowlistOnly && !allowed_chats.contains(chat_id) {
                return false;
            }
        }
    }

    // Optional wake trigger filters apply to message events (never block non-text
    // events like reaction/delete/media_downloaded when no text is present unless
    // the event is MessageReceived).
    let has_prefix = !webhook.trigger_prefix.trim().is_empty();
    let has_keywords = webhook
        .trigger_keywords
        .iter()
        .any(|k| !k.trim().is_empty());
    if (has_prefix || has_keywords) && event_kind == WebhookEventKind::MessageReceived {
        let Some(text) = text_for_trigger else {
            return false;
        };
        let trimmed = text.trim_start();
        let prefix_match = has_prefix
            && trimmed
                .to_lowercase()
                .starts_with(&webhook.trigger_prefix.trim().to_lowercase());
        let keyword_match = has_keywords && {
            let lower = text.to_lowercase();
            webhook
                .trigger_keywords
                .iter()
                .filter(|k| !k.trim().is_empty())
                .any(|kw| lower.contains(&kw.trim().to_lowercase()))
        };
        if !prefix_match && !keyword_match {
            return false;
        }
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::config::{RateLimitConfig, WebhookNetworkMode, WebhookPayloadMode};
    use crate::model::AccountId;

    fn mk_agent(id: &str, policy: WritePolicy) -> McpAgent {
        McpAgent {
            id: id.into(),
            name: id.into(),
            account_id: AccountId::first(),
            enabled: true,
            key_prefix: "wzmcp_test".into(),
            key_hmac: "hmac".into(),
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: policy,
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

    #[test]
    fn always_allow_is_strictly_scoped_per_agent_and_respects_chat_rules() {
        let mut cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        let chat = "201001234567@s.whatsapp.net".to_string();
        let ro_chat = "201009998888@s.whatsapp.net".to_string();
        cfg.set_global_chat_level(
            &AccountId::first(),
            ro_chat.clone(),
            ChatAccessLevel::ReadOnly,
        );

        let agent_a = mk_agent("agent_a", WritePolicy::AllowAlways);
        let agent_b = mk_agent("agent_b", WritePolicy::AlwaysAsk);

        assert_eq!(
            check_write(&cfg, &agent_a, &chat, false, false),
            WriteDecision::AutoApprove
        );
        // Agent B must still ask even though Agent A is AllowAlways.
        assert_eq!(
            check_write(&cfg, &agent_b, &chat, false, false),
            WriteDecision::NeedsConfirmation
        );
        // Global ReadOnly still blocks writes from Agent A.
        assert_eq!(
            check_write(&cfg, &agent_a, &ro_chat, false, false),
            WriteDecision::Deny(PolicyDenial::ChatReadOnly)
        );
        // Locked chats always deny everyone.
        assert_eq!(
            check_write(&cfg, &agent_a, &chat, true, false),
            WriteDecision::Deny(PolicyDenial::ChatLocked)
        );
    }

    #[test]
    fn per_chat_auto_approve_only_applies_to_that_chat_and_agent() {
        let cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        let mut agent_a = mk_agent("agent_a", WritePolicy::AlwaysAsk);
        let agent_b = mk_agent("agent_b", WritePolicy::AlwaysAsk);
        let chat1 = "111@s.whatsapp.net".to_string();
        let chat2 = "222@s.whatsapp.net".to_string();
        agent_a.auto_approved_chats.insert(chat1.clone());

        assert_eq!(
            check_write(&cfg, &agent_a, &chat1, false, false),
            WriteDecision::AutoApprove
        );
        assert_eq!(
            check_write(&cfg, &agent_a, &chat2, false, false),
            WriteDecision::NeedsConfirmation
        );
        assert_eq!(
            check_write(&cfg, &agent_b, &chat1, false, false),
            WriteDecision::NeedsConfirmation
        );
    }

    #[test]
    fn allowlist_and_locked_chats_block_reads_and_webhooks() {
        let mut cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        let mut agent = mk_agent("agent_a", WritePolicy::AlwaysAsk);
        agent.chat_scope = ChatScopeMode::AllowlistOnly;
        agent.allowed_chats.insert("allowed@s.whatsapp.net".into());
        cfg.agents.push(agent.clone());

        assert!(check_chat_read(&cfg, &agent, "allowed@s.whatsapp.net", false, false).is_ok());
        assert_eq!(
            check_chat_read(&cfg, &agent, "other@s.whatsapp.net", false, false),
            Err(PolicyDenial::ChatBlocked)
        );
        assert_eq!(
            check_chat_read(&cfg, &agent, "allowed@s.whatsapp.net", true, false),
            Err(PolicyDenial::ChatLocked)
        );

        let webhook = WebhookConfig {
            id: "wh_1".into(),
            name: "Wake Claude".into(),
            account_id: AccountId::first(),
            url: "http://127.0.0.1:8787/hook".into(),
            enabled: true,
            network_mode: WebhookNetworkMode::LocalhostOnly,
            signing_secret: "whsec_x".into(),
            events: [WebhookEventKind::MessageReceived].into_iter().collect(),
            payload_mode: WebhookPayloadMode::Full,
            chat_scope: WebhookChatScope::LinkedAgent {
                agent_id: "agent_a".into(),
            },
            include_direct: true,
            include_groups: true,
            include_channels: false,
            trigger_prefix: "@ai".into(),
            trigger_keywords: Vec::new(),
            rate_limit_per_min: 60,
            consecutive_failures: 0,
            circuit_open_until: None,
            total_delivered: 0,
            total_failed: 0,
            last_status: None,
            last_latency_ms: None,
            last_delivered_at: None,
            last_error: None,
            created_at: 0,
        };

        // Allowed chat + matching prefix -> fires
        assert!(should_dispatch_webhook(
            &cfg,
            &webhook,
            WebhookEventKind::MessageReceived,
            AccountId::first().as_str(),
            &"allowed@s.whatsapp.net".into(),
            ChatKind::Direct,
            false,
            false,
            Some("@ai summarize today"),
            100,
        ));
        // Wrong prefix -> suppressed
        assert!(!should_dispatch_webhook(
            &cfg,
            &webhook,
            WebhookEventKind::MessageReceived,
            AccountId::first().as_str(),
            &"allowed@s.whatsapp.net".into(),
            ChatKind::Direct,
            false,
            false,
            Some("regular chat message"),
            100,
        ));
        // Locked chat -> never fires
        assert!(!should_dispatch_webhook(
            &cfg,
            &webhook,
            WebhookEventKind::MessageReceived,
            AccountId::first().as_str(),
            &"allowed@s.whatsapp.net".into(),
            ChatKind::Direct,
            true,
            false,
            Some("@ai secret"),
            100,
        ));
    }
}
