//! Account-scoped MCP archive reads, on-demand media downloads, Phone Approval
//! Relay dispatch, and approved write execution on the backend worker thread.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::backend::Event;
use crate::mcp::config::ChatAccessLevel;
use crate::mcp::protocol::{serialize_chat, serialize_media, serialize_message};
use crate::mcp::{McpDownloadMediaRequest, McpReadRequest, McpWriteRequest};
use crate::model::{Chat, ChatId, ChatKind, Content, Message, ReplyTarget};

use super::Worker;

impl Worker {
    /// Checks whether a chat is currently downloading a specific message/card.
    fn is_media_downloading(&self, chat: &str, message_id: &str, card: Option<usize>) -> bool {
        let key = (chat.to_string(), message_id.to_string(), card);
        self.downloads.active.contains_key(&key)
            || self
                .downloads
                .queue
                .iter()
                .any(|item| item.chat == chat && item.id == message_id && item.card == card)
    }

    pub(super) fn handle_mcp_read(
        &mut self,
        request: McpReadRequest,
        reply: oneshot::Sender<Result<Value, String>>,
    ) {
        let result = match request {
            McpReadRequest::ListChats {
                filter,
                label_id,
                include_archived,
                sort,
                query,
                limit,
                offset,
                blocked_chats,
                allowed_only,
                read_only_chats,
            } => self.mcp_list_chats(
                &filter,
                label_id.as_deref(),
                include_archived,
                &sort,
                query.as_deref(),
                limit,
                offset,
                &blocked_chats,
                allowed_only.as_ref(),
                &read_only_chats,
            ),
            McpReadRequest::SearchChats {
                query,
                include_restricted_metadata,
                limit,
                blocked_chats,
                allowed_only,
                read_only_chats,
            } => self.mcp_search_chats(
                &query,
                include_restricted_metadata,
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
                &read_only_chats,
            ),
            McpReadRequest::ResolveAccessCandidates {
                items,
                global_rules,
                blocked_chats,
                allowed_only,
                read_only_chats,
            } => self.mcp_resolve_access_candidates(
                &items,
                &global_rules,
                &blocked_chats,
                allowed_only.as_ref(),
                &read_only_chats,
            ),
            McpReadRequest::GetChatInfo {
                chat_id,
                access_level,
            } => self.mcp_get_chat_info(&chat_id, &access_level),
            McpReadRequest::GetMessages {
                chat_id,
                limit,
                before_timestamp,
                after_timestamp,
                content_kind,
                expose_local_path,
            } => self.mcp_get_messages(
                &chat_id,
                limit,
                before_timestamp,
                after_timestamp,
                content_kind.as_deref(),
                expose_local_path,
            ),
            McpReadRequest::GetMessage {
                chat_id,
                message_id,
                expose_local_path,
            } => self.mcp_get_message(&chat_id, &message_id, expose_local_path),
            McpReadRequest::SearchMessages {
                query,
                chat_id,
                from_timestamp,
                until_timestamp,
                sender_id,
                phone,
                has_media,
                limit,
                before_timestamp,
                before_id,
                blocked_chats,
                allowed_only,
                expose_local_path,
            } => self.mcp_search_messages(
                query.as_deref(),
                chat_id.as_deref(),
                from_timestamp,
                until_timestamp,
                sender_id.as_deref(),
                phone.as_deref(),
                has_media,
                limit,
                before_timestamp,
                before_id.as_deref(),
                &blocked_chats,
                allowed_only.as_ref(),
                expose_local_path,
            ),
            McpReadRequest::ListContacts {
                scope,
                query,
                limit,
                blocked_chats,
                allowed_only,
                read_only_chats,
            } => self.mcp_list_contacts(
                &scope,
                query.as_deref(),
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
                &read_only_chats,
            ),
            McpReadRequest::GetUnreadSummary {
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_unread_summary(limit, &blocked_chats, allowed_only.as_ref()),
            McpReadRequest::ListLabels {
                blocked_chats,
                allowed_only,
            } => self.mcp_list_labels(&blocked_chats, allowed_only.as_ref()),
            McpReadRequest::ListStarredMessages {
                chat_id,
                limit,
                blocked_chats,
                allowed_only,
                expose_local_path,
            } => self.mcp_list_starred_messages(
                chat_id.as_deref(),
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
                expose_local_path,
            ),
            McpReadRequest::ListPinnedMessages {
                chat_id,
                expose_local_path,
            } => self.mcp_list_pinned_messages(&chat_id, expose_local_path),
            McpReadRequest::ListDrafts {
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_list_drafts(limit, &blocked_chats, allowed_only.as_ref()),
            McpReadRequest::GetChatMediaLinks {
                chat_id,
                kind,
                limit,
                expose_local_path,
            } => self.mcp_get_chat_media_links(&chat_id, &kind, limit, expose_local_path),
            McpReadRequest::GetPollResults {
                chat_id,
                message_id,
            } => self.mcp_get_poll_results(&chat_id, &message_id),
            McpReadRequest::ListCalls {
                chat_id,
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_list_calls(
                chat_id.as_deref(),
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
            ),
            McpReadRequest::GetGroupParticipants { chat_id } => {
                self.mcp_get_group_participants(&chat_id)
            }
            McpReadRequest::ResolvePreview {
                chat_id,
                reply_to_message_id,
                reply_to_chat_id,
                reaction_target_id,
            } => self.mcp_resolve_preview(
                &chat_id,
                reply_to_message_id.as_deref(),
                reply_to_chat_id.as_deref(),
                reaction_target_id.as_deref(),
            ),
            McpReadRequest::ForwardLimit {
                from_chat_id,
                message_ids,
            } => self.mcp_forward_limit(&from_chat_id, &message_ids),
            McpReadRequest::ListScheduledMessages {
                chat_id,
                blocked_chats,
                allowed_only,
            } => self.mcp_list_scheduled_messages(
                chat_id.as_deref(),
                &blocked_chats,
                allowed_only.as_ref(),
            ),
            McpReadRequest::ListStatuses {
                sender_id,
                include_own,
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_list_statuses(
                sender_id.as_deref(),
                include_own,
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
            ),
        };
        let _ = reply.send(result);
    }

    fn chat_allowed(
        chat_id: &str,
        locked: bool,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> bool {
        if locked || blocked_chats.contains(chat_id) {
            return false;
        }
        if let Some(allowed) = allowed_only
            && !allowed.contains(chat_id)
        {
            return false;
        }
        true
    }

    fn access_label_for(
        chat_id: &str,
        chat_kind: ChatKind,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        read_only_chats: &HashSet<ChatId>,
    ) -> &'static str {
        if blocked_chats.contains(chat_id) {
            return "blocked";
        }
        if let Some(allowed) = allowed_only
            && !allowed.contains(chat_id)
        {
            return "not_in_allowlist";
        }
        if chat_kind == ChatKind::Broadcast || read_only_chats.contains(chat_id) {
            "read_only"
        } else {
            "full"
        }
    }

    fn kind_str(kind: ChatKind) -> &'static str {
        match kind {
            ChatKind::Direct => "direct",
            ChatKind::Group => "group",
            ChatKind::Broadcast => "channel",
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mcp_list_chats(
        &self,
        filter: &str,
        label_id: Option<&str>,
        include_archived: bool,
        sort: &str,
        query: Option<&str>,
        limit: usize,
        offset: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        read_only_chats: &HashSet<ChatId>,
    ) -> Result<Value, String> {
        let chats = self
            .archive
            .chats()
            .map_err(|e| format!("Archive error: {e}"))?;
        let favorites: HashSet<String> = if filter == "favorites" {
            self.archive
                .favorites()
                .unwrap_or_default()
                .into_iter()
                .map(|f| f.chat)
                .collect()
        } else {
            HashSet::new()
        };
        let needle = query
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty());

        let mut filtered: Vec<Chat> = chats
            .into_iter()
            .filter(|chat| {
                if !Self::chat_allowed(&chat.id, chat.locked, blocked_chats, allowed_only) {
                    return false;
                }
                if filter != "archived" && !include_archived && chat.archived {
                    return false;
                }
                let kind_match = match filter {
                    "unread" => chat.unread > 0 || chat.marked_unread,
                    "groups" => chat.kind == ChatKind::Group,
                    "direct" => chat.kind == ChatKind::Direct,
                    "channels" => chat.kind == ChatKind::Broadcast,
                    "favorites" => favorites.contains(&chat.id),
                    "archived" => chat.archived,
                    "pinned" => chat.pinned,
                    "labeled" => !chat.labels.is_empty(),
                    _ => true,
                };
                if !kind_match {
                    return false;
                }
                if let Some(lid) = label_id.filter(|s| !s.trim().is_empty())
                    && !chat.labels.iter().any(|l| l == lid)
                {
                    return false;
                }
                if let Some(ref q) = needle {
                    return chat.name.to_lowercase().contains(q)
                        || chat.id.to_lowercase().contains(q);
                }
                true
            })
            .collect();

        match sort {
            "name" => filtered.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| b.last_activity.cmp(&a.last_activity))
            }),
            "unread" => filtered.sort_by(|a, b| {
                b.unread
                    .cmp(&a.unread)
                    .then_with(|| b.last_activity.cmp(&a.last_activity))
            }),
            _ => filtered.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.last_activity.cmp(&a.last_activity))
            }),
        }

        let total = filtered.len();
        let page: Vec<Value> = filtered
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|chat| {
                let access =
                    if chat.kind == ChatKind::Broadcast || read_only_chats.contains(&chat.id) {
                        "read-only"
                    } else {
                        "full"
                    };
                serialize_chat(&chat, access)
            })
            .collect();

        Ok(json!({
            "total": total,
            "offset": offset,
            "count": page.len(),
            "chats": page,
        }))
    }

    fn mcp_search_chats(
        &self,
        query: &str,
        include_restricted_metadata: bool,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        read_only_chats: &HashSet<ChatId>,
    ) -> Result<Value, String> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Err("Query cannot be empty".to_string());
        }
        let chats = self
            .archive
            .chats()
            .map_err(|e| format!("Archive error: {e}"))?;
        let contacts = self.archive.contacts().unwrap_or_default();
        let contact_names: HashMap<String, String> = contacts
            .into_iter()
            .filter_map(|c| c.display_name().map(|n| (c.id.clone(), n.to_string())))
            .collect();

        let mut results: Vec<Value> = Vec::new();
        for chat in chats {
            // Locked chats are strictly invisible even in discovery mode.
            if chat.locked {
                continue;
            }
            let alt_name = contact_names
                .get(&chat.id)
                .map(String::as_str)
                .unwrap_or("");
            let matched = chat.name.to_lowercase().contains(&needle)
                || chat.id.to_lowercase().contains(&needle)
                || alt_name.to_lowercase().contains(&needle);
            if !matched {
                continue;
            }
            let is_allowed = Self::chat_allowed(&chat.id, false, blocked_chats, allowed_only);
            if is_allowed {
                let access =
                    if chat.kind == ChatKind::Broadcast || read_only_chats.contains(&chat.id) {
                        "read-only"
                    } else {
                        "full"
                    };
                let mut val = serialize_chat(&chat, access);
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("restricted".to_string(), json!(false));
                }
                results.push(val);
            } else if include_restricted_metadata {
                // Return metadata ONLY — never messages, previews, or unread counts.
                let access_level = Self::access_label_for(
                    &chat.id,
                    chat.kind,
                    blocked_chats,
                    allowed_only,
                    read_only_chats,
                );
                let title = if !chat.name.is_empty() {
                    chat.name.clone()
                } else if !alt_name.is_empty() {
                    alt_name.to_string()
                } else {
                    chat.id.clone()
                };
                results.push(json!({
                    "chat_id": chat.id,
                    "title": title,
                    "kind": Self::kind_str(chat.kind),
                    "access_level": access_level,
                    "restricted": true,
                }));
            }
            if results.len() >= limit {
                break;
            }
        }

        Ok(json!({
            "query": query,
            "count": results.len(),
            "chats": results,
        }))
    }

    fn mcp_resolve_access_candidates(
        &self,
        items: &[(Option<ChatId>, Option<String>, ChatAccessLevel, String)],
        global_rules: &BTreeMap<ChatId, ChatAccessLevel>,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        read_only_chats: &HashSet<ChatId>,
    ) -> Result<Value, String> {
        let chats = self
            .archive
            .chats()
            .map_err(|e| format!("Archive error: {e}"))?;
        let contacts = self.archive.contacts().unwrap_or_default();
        let contact_names: HashMap<String, String> = contacts
            .into_iter()
            .filter_map(|c| c.display_name().map(|n| (c.id.clone(), n.to_string())))
            .collect();

        // Only unlocked chats are ever visible to resolution.
        let unlocked: Vec<&Chat> = chats.iter().filter(|c| !c.locked).collect();

        let mut seen = HashSet::new();
        let mut resolved = Vec::new();
        let mut already_allowed = Vec::new();
        let mut unresolved = Vec::new();

        for (chat_id, query, requested_level, reason) in items {
            let found: Option<&Chat> = if let Some(cid) = chat_id.as_deref() {
                unlocked.iter().copied().find(|c| c.id == cid)
            } else if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let needle = q.to_lowercase();
                unlocked
                    .iter()
                    .copied()
                    .find(|c| {
                        c.id.eq_ignore_ascii_case(q)
                            || c.name.eq_ignore_ascii_case(q)
                            || contact_names
                                .get(&c.id)
                                .is_some_and(|n| n.eq_ignore_ascii_case(q))
                    })
                    .or_else(|| {
                        unlocked.iter().copied().find(|c| {
                            c.name.to_lowercase().contains(&needle)
                                || c.id.to_lowercase().contains(&needle)
                                || contact_names
                                    .get(&c.id)
                                    .is_some_and(|n| n.to_lowercase().contains(&needle))
                        })
                    })
            } else {
                None
            };

            let Some(chat) = found else {
                // Report locked chats identically as "not_found" so lock state never leaks.
                unresolved.push(json!({
                    "chat_id": chat_id,
                    "query": query,
                    "status": "not_found",
                }));
                continue;
            };

            if !seen.insert(chat.id.clone()) {
                continue;
            }

            // Channels are read-only on WhatsApp.
            let effective_requested = if chat.kind == ChatKind::Broadcast {
                ChatAccessLevel::ReadOnly
            } else {
                *requested_level
            };

            let current_status = Self::access_label_for(
                &chat.id,
                chat.kind,
                blocked_chats,
                allowed_only,
                read_only_chats,
            );

            let already_satisfied = matches!(
                (current_status, effective_requested),
                ("full", _) | ("read_only", ChatAccessLevel::ReadOnly)
            );

            let title = if !chat.name.is_empty() {
                chat.name.clone()
            } else {
                contact_names
                    .get(&chat.id)
                    .cloned()
                    .unwrap_or_else(|| chat.id.clone())
            };

            if already_satisfied {
                already_allowed.push(json!({
                    "chat_id": chat.id,
                    "chat_title": title,
                    "access_level": current_status,
                }));
                continue;
            }

            let global = global_rules
                .get(&chat.id)
                .copied()
                .unwrap_or(ChatAccessLevel::Full);
            let relaxes_global_rule = matches!(
                (global, effective_requested),
                (ChatAccessLevel::Blocked, _) | (ChatAccessLevel::ReadOnly, ChatAccessLevel::Full)
            );

            resolved.push(json!({
                "chat_id": chat.id,
                "chat_title": title,
                "chat_kind": Self::kind_str(chat.kind),
                "requested_level": effective_requested,
                "reason": reason,
                "relaxes_global_rule": relaxes_global_rule,
                "current_status": current_status,
            }));
        }

        Ok(json!({
            "resolved": resolved,
            "already_allowed": already_allowed,
            "unresolved": unresolved,
        }))
    }

    fn mcp_get_chat_info(&self, chat_id: &str, access_level: &str) -> Result<Value, String> {
        let Some(chat) = self
            .archive
            .chat(chat_id)
            .map_err(|e| format!("Archive error: {e}"))?
        else {
            return Err(format!("Chat not found: {chat_id}"));
        };
        if chat.locked {
            return Err("This chat is locked and inaccessible to agents".to_string());
        }
        Ok(json!({
            "chat": serialize_chat(&chat, access_level),
            "description": chat.group_description,
            "participants": chat.participants,
            "is_admin": chat.admin,
            "left_group": chat.left,
            "labels": chat.labels,
            "is_community": chat.is_community,
            "community_parent": chat.community_parent,
            "community_name": chat.community_name,
            "disappearing_timer_secs": chat.disappearing_timer(),
        }))
    }

    fn content_kind_matches(content: &Content, wanted: &str) -> bool {
        match wanted {
            "text" => matches!(content, Content::Text { .. } | Content::Interactive { .. }),
            "image" => matches!(content, Content::Image { .. }),
            "video" => matches!(content, Content::Video { .. }),
            "audio" => matches!(content, Content::Audio { .. }),
            "document" => matches!(content, Content::Document { .. }),
            "sticker" => matches!(
                content,
                Content::Sticker { .. } | Content::StickerPack { .. }
            ),
            "poll" => matches!(content, Content::Poll { .. }),
            "location" => matches!(content, Content::Location { .. }),
            _ => true,
        }
    }

    fn mcp_get_messages(
        &self,
        chat_id: &str,
        limit: usize,
        before_timestamp: Option<i64>,
        after_timestamp: Option<i64>,
        content_kind: Option<&str>,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let before = before_timestamp.map(|ts| (ts, ""));
        let fetch_limit = if after_timestamp.is_some() || content_kind.is_some() {
            limit.saturating_mul(4).min(400)
        } else {
            limit
        };
        let messages = self
            .archive
            .messages(chat_id, before, fetch_limit)
            .map_err(|e| format!("Archive error: {e}"))?;
        let filtered: Vec<&Message> = messages
            .iter()
            .filter(|m| {
                if let Some(after) = after_timestamp
                    && m.timestamp < after
                {
                    return false;
                }
                if let Some(kind) = content_kind
                    && !Self::content_kind_matches(&m.content, kind)
                {
                    return false;
                }
                true
            })
            .collect();
        let trimmed: Vec<&Message> = if filtered.len() > limit {
            filtered[filtered.len() - limit..].to_vec()
        } else {
            filtered
        };
        let items: Vec<Value> = trimmed
            .iter()
            .map(|m| {
                let dl = self.is_media_downloading(chat_id, &m.id, None);
                serialize_message(m, dl, expose_local_path)
            })
            .collect();
        let oldest_timestamp = trimmed.first().map(|m| m.timestamp);
        Ok(json!({
            "chat_id": chat_id,
            "count": items.len(),
            "oldest_timestamp": oldest_timestamp,
            "messages": items,
        }))
    }

    fn mcp_get_message(
        &self,
        chat_id: &str,
        message_id: &str,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let Some(msg) = self
            .archive
            .message(chat_id, message_id)
            .map_err(|e| format!("Archive error: {e}"))?
        else {
            return Err(format!("Message not found: {message_id}"));
        };
        let dl = self.is_media_downloading(chat_id, message_id, None);
        Ok(json!({
            "message": serialize_message(&msg, dl, expose_local_path)
        }))
    }

    /// Resolves a typed phone number to its canonical aliases and direct chat.
    pub(super) fn phone_search_aliases(&self, raw: &str) -> Option<(Vec<String>, String, String)> {
        let trimmed = raw.trim();
        let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() < 7
            || digits.len() > 16
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | ' ' | '.'))
        {
            return None;
        }
        let direct = format!("{digits}@s.whatsapp.net");
        let mut aliases = vec![direct.clone()];
        for (lid, pn) in &self.lid_to_pn {
            let pn_bare = pn.split('@').next().unwrap_or(pn);
            if pn_bare == digits {
                aliases.push(format!("{lid}@lid"));
            }
        }
        // Also include the LID when the archive mapping has not been loaded yet.
        if let Ok(lids) = self.archive.lids() {
            for (lid, pn) in lids {
                if pn == digits && !aliases.contains(&format!("{lid}@lid")) {
                    aliases.push(format!("{lid}@lid"));
                }
            }
        }
        Some((aliases, direct, digits))
    }

    #[allow(clippy::too_many_arguments)]
    fn mcp_search_messages(
        &self,
        query: Option<&str>,
        chat_id: Option<&str>,
        from_timestamp: Option<i64>,
        until_timestamp: Option<i64>,
        sender_id: Option<&str>,
        phone: Option<&str>,
        has_media: Option<bool>,
        limit: usize,
        before_timestamp: Option<i64>,
        before_id: Option<&str>,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        if query.is_none()
            && sender_id.is_none()
            && phone.is_none()
            && from_timestamp.is_none()
            && until_timestamp.is_none()
            && has_media.is_none()
        {
            return Err(
                "Provide a search query, phone number, sender, date range, or media filter".into(),
            );
        }
        let locked_chats: HashSet<ChatId> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.locked)
            .map(|c| c.id)
            .collect();
        if let Some(cid) = chat_id
            && !Self::chat_allowed(cid, locked_chats.contains(cid), blocked_chats, allowed_only)
        {
            return Err("Access to this chat is blocked".to_string());
        }
        let phone_info = match phone {
            Some(raw) => Some(
                self.phone_search_aliases(raw)
                    .ok_or_else(|| "Invalid phone number filter".to_string())?,
            ),
            None => None,
        };
        let mut senders = Vec::new();
        if let Some((aliases, _, _)) = &phone_info {
            senders.extend(aliases.iter().cloned());
        }
        if let Some(sender) = sender_id {
            let canonical = self.canonical_str(sender);
            if !senders.contains(&canonical) {
                senders.push(canonical);
            }
        }
        let direct_chat = phone_info.as_ref().map(|(_, direct, _)| direct.clone());
        let phone_digits = phone_info.as_ref().map(|(_, _, digits)| digits.clone());
        let sender_only = phone_info.is_none() && sender_id.is_some();
        let mut excluded: HashSet<String> = locked_chats.iter().cloned().collect();
        excluded.extend(blocked_chats.iter().cloned());
        let mut excluded: Vec<String> = excluded.into_iter().collect();
        excluded.sort();
        let allowed_chats = allowed_only.map(|set| set.iter().cloned().collect::<Vec<_>>());
        let search = crate::archive::MessageSearchQuery {
            text: query.map(String::from),
            chat_id: chat_id.map(String::from),
            senders,
            sender_only,
            direct_chat,
            phone_digits,
            excluded_chats: excluded,
            allowed_chats,
            from_timestamp,
            until_timestamp,
            has_media,
            before_timestamp,
            before_id: before_id.map(String::from),
            limit,
        };
        let page = self
            .archive
            .search_messages_filtered(&search)
            .map_err(|e| format!("Archive error: {e}"))?;
        let kept = page.messages;
        let has_more = page.has_more;
        let next_cursor = if has_more {
            kept.last().map(|m| format!("{}:{}", m.timestamp, m.id))
        } else {
            None
        };
        let chats: HashMap<ChatId, (String, String)> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .map(|chat| {
                (
                    chat.id,
                    (
                        if chat.name.is_empty() {
                            String::new()
                        } else {
                            chat.name
                        },
                        Self::kind_str(chat.kind).to_string(),
                    ),
                )
            })
            .collect();
        let contact_names: HashMap<String, String> = self
            .archive
            .contacts()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|c| {
                c.display_name()
                    .map(|name| (c.id.clone(), name.to_string()))
            })
            .collect();
        let items: Vec<Value> = kept
            .into_iter()
            .map(|m| {
                let dl = self.is_media_downloading(&m.chat, &m.id, None);
                let mut value = serialize_message(&m, dl, expose_local_path);
                if let Some(obj) = value.as_object_mut() {
                    let (title, kind) = chats
                        .get(&m.chat)
                        .cloned()
                        .unwrap_or_else(|| (String::new(), String::from("direct")));
                    obj.insert(
                        "chat_title".to_string(),
                        json!(if title.is_empty() { &m.chat } else { &title }),
                    );
                    obj.insert(
                        "chat_kind".to_string(),
                        json!(if kind.is_empty() { "direct" } else { &kind }),
                    );
                    if m.sender_name
                        .as_deref()
                        .map(str::trim)
                        .is_none_or(str::is_empty)
                        && let Some(name) = contact_names.get(&m.sender)
                    {
                        obj.insert("sender_name".to_string(), json!(name));
                    }
                }
                value
            })
            .collect();
        Ok(json!({
            "query": query,
            "phone": phone,
            "count": items.len(),
            "has_more": has_more,
            "next_cursor": next_cursor,
            "messages": items,
        }))
    }

    fn mcp_list_contacts(
        &self,
        scope: &str,
        query: Option<&str>,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        read_only_chats: &HashSet<ChatId>,
    ) -> Result<Value, String> {
        let chats = self.archive.chats().unwrap_or_default();
        let locked_chats: HashSet<ChatId> = chats
            .iter()
            .filter(|c| c.locked)
            .map(|c| c.id.clone())
            .collect();
        let direct_chats: HashMap<ChatId, &Chat> = chats
            .iter()
            .filter(|c| !c.locked && c.kind == ChatKind::Direct)
            .map(|c| (c.id.clone(), c))
            .collect();

        let contacts = self
            .archive
            .contacts()
            .map_err(|e| format!("Archive error: {e}"))?;
        let needle = query
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty());

        type ContactMergeEntry = (Option<String>, Option<String>, Option<String>, bool, i64);
        let mut merged: BTreeMap<ChatId, ContactMergeEntry> = BTreeMap::new();
        for c in contacts {
            if locked_chats.contains(&c.id) {
                continue;
            }
            let chat_info = direct_chats.get(&c.id).copied();
            let activity = chat_info.map_or(0, |ch| ch.last_activity);
            merged.insert(
                c.id.clone(),
                (
                    c.display_name().map(String::from),
                    c.full_name,
                    c.push_name,
                    chat_info.is_some(),
                    activity,
                ),
            );
        }
        // Include direct chats that may not have a saved contact row yet.
        for (cid, chat) in &direct_chats {
            merged.entry(cid.clone()).or_insert_with(|| {
                (
                    (!chat.name.is_empty()).then(|| chat.name.clone()),
                    None,
                    None,
                    true,
                    chat.last_activity,
                )
            });
        }

        let mut rows: Vec<(i64, String, Value)> = Vec::new();
        for (jid, (display_name, full_name, push_name, has_chat, activity)) in merged {
            let access = Self::access_label_for(
                &jid,
                ChatKind::Direct,
                blocked_chats,
                allowed_only,
                read_only_chats,
            );
            if scope == "allowed" && (access == "blocked" || access == "not_in_allowlist") {
                continue;
            }
            let shown_name = display_name
                .as_deref()
                .or(full_name.as_deref())
                .or(push_name.as_deref())
                .unwrap_or(&jid);
            if let Some(ref q) = needle
                && !shown_name.to_lowercase().contains(q)
                && !jid.to_lowercase().contains(q)
            {
                continue;
            }
            rows.push((
                activity,
                shown_name.to_lowercase(),
                json!({
                    "jid": jid,
                    "display_name": display_name,
                    "full_name": full_name,
                    "push_name": push_name,
                    "has_chat": has_chat,
                    "access_level": access,
                }),
            ));
        }

        rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let total = rows.len();
        let items: Vec<Value> = rows.into_iter().take(limit).map(|(_, _, v)| v).collect();

        Ok(json!({
            "scope": scope,
            "total": total,
            "count": items.len(),
            "contacts": items,
        }))
    }

    fn mcp_unread_summary(
        &self,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let chats = self
            .archive
            .chats()
            .map_err(|e| format!("Archive error: {e}"))?;
        let unread_chats: Vec<_> = chats
            .into_iter()
            .filter(|c| {
                c.unread > 0 && Self::chat_allowed(&c.id, c.locked, blocked_chats, allowed_only)
            })
            .collect();
        let total_unread_messages: u32 = unread_chats.iter().map(|c| c.unread).sum();
        let total_unread_chats = unread_chats.len();
        let items: Vec<Value> = unread_chats
            .into_iter()
            .take(limit)
            .map(|c| {
                json!({
                    "chat_id": c.id,
                    "title": c.name,
                    "unread_count": c.unread,
                    "last_timestamp": c.last_activity,
                    "last_message_preview": c.last.map(|m| m.summary),
                })
            })
            .collect();
        Ok(json!({
            "total_unread_messages": total_unread_messages,
            "total_unread_chats": total_unread_chats,
            "chats": items,
        }))
    }

    fn mcp_list_labels(
        &self,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let labels = self
            .archive
            .labels()
            .map_err(|e| format!("Archive error: {e}"))?;
        let chats = self.archive.chats().unwrap_or_default();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for chat in chats {
            if !Self::chat_allowed(&chat.id, chat.locked, blocked_chats, allowed_only) {
                continue;
            }
            for lid in chat.labels {
                *counts.entry(lid).or_insert(0) += 1;
            }
        }
        let items: Vec<Value> = labels
            .into_iter()
            .map(|l| {
                let chat_count = counts.get(&l.id).copied().unwrap_or(0);
                json!({
                    "label_id": l.id,
                    "name": l.name,
                    "color_hex": l.color_hex,
                    "chat_count": chat_count,
                })
            })
            .collect();
        Ok(json!({
            "count": items.len(),
            "labels": items,
        }))
    }

    fn mcp_list_starred_messages(
        &self,
        chat_id: Option<&str>,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let locked_chats: HashSet<ChatId> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.locked)
            .map(|c| c.id)
            .collect();
        if let Some(cid) = chat_id
            && !Self::chat_allowed(cid, locked_chats.contains(cid), blocked_chats, allowed_only)
        {
            return Err("Access to this chat is blocked".to_string());
        }
        let starred = self
            .archive
            .starred(limit.saturating_mul(6).max(200))
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = starred
            .into_iter()
            .filter(|s| {
                if let Some(cid) = chat_id
                    && s.message.chat != cid
                {
                    return false;
                }
                Self::chat_allowed(
                    &s.message.chat,
                    locked_chats.contains(&s.message.chat),
                    blocked_chats,
                    allowed_only,
                )
            })
            .take(limit)
            .map(|s| {
                let dl = self.is_media_downloading(&s.message.chat, &s.message.id, None);
                let mut val = serialize_message(&s.message, dl, expose_local_path);
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("starred_at".to_string(), json!(s.starred_at));
                }
                val
            })
            .collect();
        Ok(json!({
            "count": items.len(),
            "messages": items,
        }))
    }

    fn mcp_list_pinned_messages(
        &self,
        chat_id: &str,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let now = crate::util::now();
        let pins = self
            .archive
            .chat_pins(chat_id, now)
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = pins
            .into_iter()
            .map(|p| {
                let message = self
                    .archive
                    .message(&p.chat, &p.id)
                    .ok()
                    .flatten()
                    .map(|m| {
                        let dl = self.is_media_downloading(&m.chat, &m.id, None);
                        serialize_message(&m, dl, expose_local_path)
                    });
                json!({
                    "message_id": p.id,
                    "chat_id": p.chat,
                    "pinned_at": p.pinned_at,
                    "expires_at": p.expires_at,
                    "text": p.text,
                    "from_me": p.from_me,
                    "sent_at": p.sent_at,
                    "message": message,
                })
            })
            .collect();
        Ok(json!({
            "chat_id": chat_id,
            "count": items.len(),
            "pinned_messages": items,
        }))
    }

    fn mcp_list_drafts(
        &self,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let chats = self.archive.chats().unwrap_or_default();
        let chat_map: HashMap<ChatId, Chat> =
            chats.into_iter().map(|c| (c.id.clone(), c)).collect();
        let drafts = self
            .archive
            .drafts()
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = drafts
            .into_iter()
            .filter(|(cid, text)| {
                !text.trim().is_empty()
                    && Self::chat_allowed(
                        cid,
                        chat_map.get(cid).is_some_and(|c| c.locked),
                        blocked_chats,
                        allowed_only,
                    )
            })
            .take(limit)
            .map(|(cid, text)| {
                let title = chat_map
                    .get(&cid)
                    .map(|c| c.name.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| cid.clone());
                json!({
                    "chat_id": cid,
                    "chat_title": title,
                    "text": text,
                })
            })
            .collect();
        Ok(json!({
            "count": items.len(),
            "drafts": items,
        }))
    }

    fn mcp_get_chat_media_links(
        &self,
        chat_id: &str,
        kind: &str,
        limit: usize,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let rows = self
            .archive
            .media_docs_links(chat_id, limit.saturating_mul(4).max(120))
            .map_err(|e| format!("Archive error: {e}"))?;
        let mut media_items = Vec::new();
        let mut doc_items = Vec::new();
        let mut link_items = Vec::new();

        for m in rows {
            match &m.content {
                Content::Image { .. } | Content::Video { .. } => {
                    if (kind == "all" || kind == "media") && media_items.len() < limit {
                        let dl = self.is_media_downloading(chat_id, &m.id, None);
                        media_items.push(serialize_message(&m, dl, expose_local_path));
                    }
                }
                Content::Document { .. } => {
                    if (kind == "all" || kind == "docs") && doc_items.len() < limit {
                        let dl = self.is_media_downloading(chat_id, &m.id, None);
                        doc_items.push(serialize_message(&m, dl, expose_local_path));
                    }
                }
                Content::Text { text, preview }
                    if (kind == "all" || kind == "links") && link_items.len() < limit =>
                {
                    let urls: Vec<String> = text
                        .split_whitespace()
                        .filter(|w| {
                            w.starts_with("http://")
                                || w.starts_with("https://")
                                || w.starts_with("www.")
                        })
                        .map(|w| {
                            w.trim_end_matches(&[',', '.', ')', ']', ';'][..])
                                .to_string()
                        })
                        .collect();
                    if !urls.is_empty() || preview.is_some() {
                        link_items.push(json!({
                            "message_id": m.id,
                            "timestamp": m.timestamp,
                            "sender": m.sender,
                            "urls": urls,
                            "preview_url": preview.as_ref().map(|p| &p.url),
                            "preview_title": preview.as_ref().and_then(|p| p.title.as_ref()),
                        }));
                    }
                }
                _ => {}
            }
        }

        Ok(json!({
            "chat_id": chat_id,
            "kind": kind,
            "media": media_items,
            "docs": doc_items,
            "links": link_items,
        }))
    }

    fn mcp_get_poll_results(&self, chat_id: &str, message_id: &str) -> Result<Value, String> {
        let Some(msg) = self
            .archive
            .message(chat_id, message_id)
            .map_err(|e| format!("Archive error: {e}"))?
        else {
            return Err(format!("Message not found: {message_id}"));
        };
        let Content::Poll {
            question,
            options,
            state,
        } = msg.content
        else {
            return Err("Specified message is not a poll".to_string());
        };
        let votes = self
            .archive
            .poll_votes(chat_id, message_id)
            .map_err(|e| format!("Archive error: {e}"))?;
        let mut counts = vec![0usize; options.len()];
        let mut voters_per_opt: Vec<Vec<String>> = vec![Vec::new(); options.len()];
        let mut total_voters = 0usize;
        for v in votes {
            if let Some(choices) = v.choices {
                if !choices.is_empty() {
                    total_voters += 1;
                }
                for idx in choices {
                    if idx < options.len() {
                        counts[idx] += 1;
                        voters_per_opt[idx].push(v.voter.clone());
                    }
                }
            }
        }
        let option_rows: Vec<Value> = options
            .into_iter()
            .enumerate()
            .map(|(idx, text)| {
                json!({
                    "index": idx,
                    "text": text,
                    "votes": counts[idx],
                    "voters": voters_per_opt[idx],
                })
            })
            .collect();
        Ok(json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "question": question,
            "selectable_limit": state.selectable,
            "total_voters": total_voters,
            "options": option_rows,
        }))
    }

    fn mcp_list_calls(
        &self,
        chat_id: Option<&str>,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let locked_chats: HashSet<ChatId> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.locked)
            .map(|c| c.id)
            .collect();
        if let Some(cid) = chat_id
            && !Self::chat_allowed(cid, locked_chats.contains(cid), blocked_chats, allowed_only)
        {
            return Err("Access to this chat is blocked".to_string());
        }
        let calls = self
            .archive
            .call_log(limit.saturating_mul(4).max(100))
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = calls
            .into_iter()
            .filter(|m| {
                if let Some(cid) = chat_id
                    && m.chat != cid
                {
                    return false;
                }
                Self::chat_allowed(
                    &m.chat,
                    locked_chats.contains(&m.chat),
                    blocked_chats,
                    allowed_only,
                )
            })
            .take(limit)
            .map(|m| serialize_message(&m, false, false))
            .collect();
        Ok(json!({
            "count": items.len(),
            "calls": items,
        }))
    }

    fn mcp_get_group_participants(&self, chat_id: &str) -> Result<Value, String> {
        let Some(chat) = self
            .archive
            .chat(chat_id)
            .map_err(|e| format!("Archive error: {e}"))?
        else {
            return Err(format!("Chat not found: {chat_id}"));
        };
        if chat.locked {
            return Err("This chat is locked and inaccessible to agents".to_string());
        }
        if !chat.is_group() {
            return Err("Chat is not a group".to_string());
        }
        let contacts: HashMap<String, String> = self
            .archive
            .contacts()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|c| c.display_name().map(|n| (c.id.clone(), n.to_string())))
            .collect();
        let super_admins: HashSet<&str> = chat
            .group_settings
            .as_ref()
            .map(|gs| gs.super_admins.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let admins: HashSet<&str> = chat
            .group_settings
            .as_ref()
            .map(|gs| gs.admins.iter().map(String::as_str).collect())
            .unwrap_or_default();

        let mut rows: Vec<(u8, String, Value)> = chat
            .participants
            .iter()
            .map(|jid| {
                let (rank, role) = if super_admins.contains(jid.as_str()) {
                    (0u8, "owner")
                } else if admins.contains(jid.as_str()) {
                    (1u8, "admin")
                } else {
                    (2u8, "member")
                };
                let name = contacts.get(jid).cloned().unwrap_or_else(|| jid.clone());
                (
                    rank,
                    name.to_lowercase(),
                    json!({
                        "jid": jid,
                        "name": name,
                        "role": role,
                    }),
                )
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let participants: Vec<Value> = rows.into_iter().map(|(_, _, v)| v).collect();

        Ok(json!({
            "chat_id": chat_id,
            "chat_title": chat.name,
            "count": participants.len(),
            "participants": participants,
        }))
    }

    fn mcp_resolve_preview(
        &self,
        chat_id: &str,
        reply_to_message_id: Option<&str>,
        reply_to_chat_id: Option<&str>,
        reaction_target_id: Option<&str>,
    ) -> Result<Value, String> {
        let chat = self.archive.chat(chat_id).ok().flatten();
        let chat_title = chat
            .as_ref()
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| chat_id.to_string());
        let is_locked = chat.as_ref().is_some_and(|c| c.locked);

        let source_chat_id = reply_to_chat_id.unwrap_or(chat_id);
        let source = self.archive.chat(source_chat_id).ok().flatten();
        let source_chat_title = source
            .as_ref()
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| source_chat_id.to_string());
        let source_is_locked = source.as_ref().is_some_and(|c| c.locked);
        let cross_chat = source_chat_id != chat_id;
        let mut private_reply_valid = !cross_chat;

        let quoted_preview = reply_to_message_id.and_then(|mid| {
            let msg = self.archive.message(source_chat_id, mid).ok().flatten()?;
            let forwardable = !matches!(
                msg.content,
                Content::Revoked
                    | Content::Unsupported { .. }
                    | Content::GroupInvitation { .. }
                    | Content::PhoneOnly { .. }
                    | Content::Poll { .. }
                    | Content::Interactive { .. }
                    | Content::DisappearingTimer { .. }
            ) && !msg.unsent_media()
                && self
                    .archive
                    .raw(source_chat_id, mid)
                    .ok()
                    .flatten()
                    .is_some();
            if cross_chat {
                let target_ok = self
                    .archive
                    .chat(chat_id)
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.kind == ChatKind::Direct);
                private_reply_valid = target_ok
                    && msg.private_reply_recipient().is_some()
                    && self.canonical_str(&msg.sender) == self.canonical_str(chat_id);
            }
            let sender_name = if msg.from_me {
                "You".to_string()
            } else {
                msg.sender_name
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| source_chat_title.clone())
            };
            Some(json!({
                "message_id": msg.id,
                "sender_name": sender_name,
                "summary": msg.summary(),
                "chat_id": if cross_chat { Some(source_chat_id.to_string()) } else { None },
                "timestamp": msg.timestamp,
                "forwardable": forwardable,
            }))
        });

        let target_message_summary = reaction_target_id.and_then(|mid| {
            self.archive
                .message(chat_id, mid)
                .ok()
                .flatten()
                .map(|m| m.summary())
        });

        Ok(json!({
            "chat_title": chat_title,
            "is_locked": is_locked,
            "quoted_preview": quoted_preview,
            "private_reply_valid": private_reply_valid,
            "source_chat_title": source_chat_title,
            "source_is_locked": source_is_locked,
            "target_message_summary": target_message_summary,
            "target_message_exists": target_message_summary.is_some(),
        }))
    }

    fn mcp_forward_limit(
        &self,
        from_chat_id: &str,
        message_ids: &[String],
    ) -> Result<Value, String> {
        let chat = self.archive.chat(from_chat_id).ok().flatten();
        let chat_title = chat
            .as_ref()
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| from_chat_id.to_string());
        let is_locked = chat.as_ref().is_some_and(|c| c.locked);
        let limit = self.forward_limit(from_chat_id, message_ids);
        Ok(json!({
            "chat_title": chat_title,
            "is_locked": is_locked,
            "forward_limit": limit,
        }))
    }

    fn mcp_list_scheduled_messages(
        &self,
        chat_id: Option<&str>,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let locked_chats: HashSet<ChatId> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.locked)
            .map(|c| c.id)
            .collect();
        if let Some(cid) = chat_id
            && !Self::chat_allowed(cid, locked_chats.contains(cid), blocked_chats, allowed_only)
        {
            return Err("Access to this chat is blocked".to_string());
        }
        let rows = self
            .archive
            .list_native_scheduled(chat_id)
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = rows
            .into_iter()
            .filter(|r| {
                Self::chat_allowed(
                    &r.chat,
                    locked_chats.contains(&r.chat),
                    blocked_chats,
                    allowed_only,
                )
            })
            .map(|r| {
                json!({
                    "chat_id": r.chat,
                    "message_id": r.message_id,
                    "reveal_key_id": r.reveal_key_id,
                    "scheduled_at": r.scheduled_at,
                    "kind": format!("{:?}", r.kind).to_lowercase(),
                    "preview": r.preview,
                    "caption": r.caption,
                    "status": format!("{:?}", r.status).to_lowercase(),
                    "created_at": r.created_at,
                })
            })
            .collect();
        Ok(json!({
            "count": items.len(),
            "scheduled_messages": items,
        }))
    }

    fn mcp_list_statuses(
        &self,
        sender_id: Option<&str>,
        include_own: bool,
        limit: usize,
        blocked_chats: &HashSet<ChatId>,
        allowed_only: Option<&HashSet<ChatId>>,
    ) -> Result<Value, String> {
        let locked_chats: HashSet<ChatId> = self
            .archive
            .chats()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.locked)
            .map(|c| c.id)
            .collect();
        if let Some(sid) = sender_id
            && !Self::chat_allowed(sid, locked_chats.contains(sid), blocked_chats, allowed_only)
        {
            return Err("Access to this contact is blocked".to_string());
        }
        let mut gb = crate::gb::GbRuntimeState::default();
        if let Some(state_dir) = self.dirs.state.parent().and_then(|p| p.parent()) {
            let candidate = state_dir.join("statuses.json");
            if candidate.exists() {
                gb.load_statuses(&candidate);
            }
        }
        let me_ids: Vec<&str> = [self.me_pn.as_deref(), self.me_lid.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        let items: Vec<Value> = gb
            .statuses
            .into_iter()
            .filter(|st| {
                let is_own = me_ids.iter().any(|m| *m == st.sender);
                if let Some(sid) = sender_id
                    && st.sender != sid
                {
                    return false;
                }
                if is_own {
                    return include_own;
                }
                Self::chat_allowed(
                    &st.sender,
                    locked_chats.contains(&st.sender),
                    blocked_chats,
                    allowed_only,
                )
            })
            .take(limit)
            .map(|st| {
                json!({
                    "status_id": st.id,
                    "sender_id": st.sender,
                    "sender_name": st.sender_name,
                    "timestamp": st.timestamp,
                    "kind": format!("{:?}", st.kind).to_lowercase(),
                    "text": st.text,
                    "viewed": st.viewed,
                    "liked": st.liked,
                })
            })
            .collect();
        Ok(json!({
            "count": items.len(),
            "statuses": items,
        }))
    }

    /// Triggers an on-demand attachment download for the MCP `download_media` tool.
    pub(super) fn handle_mcp_download_media(
        &mut self,
        request: McpDownloadMediaRequest,
        reply: oneshot::Sender<Result<Value, String>>,
    ) {
        let msg = match self.archive.message(&request.chat_id, &request.message_id) {
            Ok(Some(m)) => m,
            Ok(None) => {
                let _ = reply.send(Err(format!("Message not found: {}", request.message_id)));
                return;
            }
            Err(e) => {
                let _ = reply.send(Err(format!("Archive error: {e}")));
                return;
            }
        };

        let existing_media = match (&msg.content, request.card_index) {
            (
                Content::Interactive {
                    card: Some(card), ..
                },
                Some(idx),
            ) => card.carousel.get(idx).and_then(|c| c.image.as_ref()),
            (_, None) => msg.content.media(),
            _ => None,
        };

        let Some(media) = existing_media else {
            let _ = reply.send(Err(
                "This message does not contain a downloadable media attachment".to_string(),
            ));
            return;
        };

        if let Some(ref path) = media.path
            && path.exists()
        {
            let payload = self.build_media_download_result(&msg, request.card_index);
            let _ = reply.send(Ok(payload));
            return;
        }

        if !media.is_within_download_limit() {
            let _ = reply.send(Err(
                "Attachment exceeds the automatic/MCP download size limit".to_string(),
            ));
            return;
        }

        let key = (
            request.chat_id.clone(),
            request.message_id.clone(),
            request.card_index,
        );
        self.mcp_download_waiters
            .entry(key)
            .or_default()
            .push(reply);
        self.download_media(
            request.chat_id,
            request.message_id,
            request.card_index,
            true,
        );
    }

    /// Resolves any pending MCP `download_media` callers when a download completes.
    pub(super) fn notify_mcp_download_waiters(
        &mut self,
        chat: &str,
        id: &str,
        card: Option<usize>,
        result: &Result<std::path::PathBuf, String>,
    ) {
        let key = (chat.to_string(), id.to_string(), card);
        let Some(waiters) = self.mcp_download_waiters.remove(&key) else {
            return;
        };
        let response = match result {
            Ok(_) => match self.archive.message(chat, id).ok().flatten() {
                Some(msg) => Ok(self.build_media_download_result(&msg, card)),
                None => Err("Downloaded file could not be matched in archive".to_string()),
            },
            Err(err) => Err(err.clone()),
        };
        for waiter in waiters {
            let _ = waiter.send(response.clone());
        }
    }

    fn build_media_download_result(&self, msg: &Message, card_index: Option<usize>) -> Value {
        if let Some(idx) = card_index
            && let Content::Interactive { card: Some(c), .. } = &msg.content
            && let Some(item) = c.carousel.get(idx)
            && let Some(ref media) = item.image
        {
            return json!({
                "chat_id": msg.chat,
                "message_id": msg.id,
                "card_index": idx,
                "media": serialize_media(
                    media,
                    crate::mcp::protocol::MediaMeta {
                        kind: "image",
                        file_name: None,
                        caption: None,
                        duration_secs: None,
                        pages: None,
                        is_downloading: false,
                        expose_local_path: true,
                    },
                ),
            });
        }
        let serialized = serialize_message(msg, false, true);
        json!({
            "chat_id": msg.chat,
            "message_id": msg.id,
            "media": serialized.get("media").cloned().unwrap_or(Value::Null),
        })
    }

    fn mcp_reply_target(
        &self,
        chat_id: &str,
        reply: &Option<crate::mcp::McpReplyRef>,
    ) -> Result<Option<ReplyTarget>, String> {
        let Some(reply) = reply else {
            return Ok(None);
        };
        if reply.message_id.trim().is_empty() {
            return Err("Reply message id cannot be empty".into());
        }
        let target = ReplyTarget {
            id: reply.message_id.clone(),
            chat: reply.chat_id.clone(),
        };
        let source_id = reply.chat_id.as_deref().unwrap_or(chat_id);
        if self
            .archive
            .chat(source_id)
            .ok()
            .flatten()
            .is_some_and(|source| source.locked)
        {
            return Err("Blocked: source chat is locked".into());
        }
        if self
            .archive
            .message(source_id, &reply.message_id)
            .ok()
            .flatten()
            .is_none()
        {
            return Err(format!(
                "Cannot reply: message {} was not found in the source chat",
                reply.message_id
            ));
        }
        self.quote_target(chat_id, Some(&target))
            .map_err(|_| "Cannot reply to that message in this chat".to_string())?;
        Ok(Some(target))
    }

    fn validate_mcp_media_files(
        files: &[crate::mcp::McpMediaFile],
        view_once: bool,
    ) -> Result<(), String> {
        if files.is_empty() || files.len() > 20 {
            return Err("Media request must contain between 1 and 20 files".into());
        }
        let mut previews = Vec::with_capacity(files.len());
        for file in files {
            if !file.path.is_absolute() {
                return Err(format!(
                    "Attachment path must be absolute: {}",
                    file.path.display()
                ));
            }
            let meta = std::fs::metadata(&file.path).map_err(|error| {
                format!(
                    "Attachment is not readable ({}): {error}",
                    file.path.display()
                )
            })?;
            std::fs::File::open(&file.path).map_err(|error| {
                format!(
                    "Attachment is not readable ({}): {error}",
                    file.path.display()
                )
            })?;
            if !meta.is_file() {
                return Err(format!(
                    "Attachment is not a regular file: {}",
                    file.path.display()
                ));
            }
            if meta.len() > crate::model::WHATSAPP_MAX_DOCUMENT_BYTES {
                return Err(format!(
                    "Attachment exceeds WhatsApp's 2 GB limit: {}",
                    file.path.display()
                ));
            }
            let mime = mime_guess2::from_path(&file.path)
                .first_or_octet_stream()
                .to_string();
            previews.push(mime);
        }
        if view_once
            && (files.len() != 1
                || files.first().is_some_and(|file| file.as_document)
                || !previews
                    .first()
                    .is_some_and(|m| m.starts_with("image/") || m.starts_with("video/")))
        {
            return Err("'view_once' requires a single image or video file".into());
        }
        Ok(())
    }

    fn send_mcp_media(
        &mut self,
        chat_id: ChatId,
        files: Vec<crate::mcp::McpMediaFile>,
        caption: Option<String>,
        quoting: Option<ReplyTarget>,
        view_once: bool,
    ) -> Result<Value, String> {
        Self::validate_mcp_media_files(&files, view_once)?;
        let count = files.len();
        let mut groups: Vec<(bool, Vec<std::path::PathBuf>)> = Vec::new();
        for file in files {
            match groups.last_mut() {
                Some((as_doc, paths)) if *as_doc == file.as_document => {
                    paths.push(file.path);
                }
                _ => groups.push((file.as_document, vec![file.path])),
            }
        }
        let mut first = true;
        for (documents, paths) in groups {
            let group_caption = if first { caption.clone() } else { None };
            let group_quote = if first { quoting.clone() } else { None };
            self.send_files(
                chat_id.clone(),
                paths,
                super::FileSendOptions {
                    documents,
                    view_once: view_once && first,
                },
                group_caption,
                Vec::new(),
                group_quote,
            );
            first = false;
        }
        Ok(json!({
            "status": "queued_for_send",
            "chat_id": chat_id,
            "files": count,
            "view_once": view_once,
        }))
    }

    /// Executes an approved write command via the standard WhatsApp send/react/draft paths.
    pub(super) fn handle_mcp_write(
        &mut self,
        request: McpWriteRequest,
        reply: oneshot::Sender<Result<Value, String>>,
    ) {
        if let McpWriteRequest::SaveDraft { chat_id, text } = request {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                let _ = reply.send(Err("Draft text cannot be empty".to_string()));
                return;
            }
            if let Err(err) = self
                .archive
                .set_draft(&chat_id, trimmed, crate::util::now())
            {
                let _ = reply.send(Err(format!("Archive error: {err}")));
                return;
            }
            self.emit(Event::Drafts(self.archive.drafts().unwrap_or_default()));
            let _ = reply.send(Ok(json!({
                "status": "saved_as_draft",
                "chat_id": chat_id,
                "text": trimmed,
            })));
            return;
        }
        if let McpWriteRequest::DeleteDraft { chat_id } = request {
            if let Err(err) = self.archive.clear_draft(&chat_id) {
                let _ = reply.send(Err(format!("Archive error: {err}")));
                return;
            }
            self.emit(Event::Drafts(self.archive.drafts().unwrap_or_default()));
            let _ = reply.send(Ok(json!({
                "status": "draft_deleted",
                "chat_id": chat_id,
            })));
            return;
        }
        if self.connected_client().is_none() {
            let _ = reply.send(Err(
                "WhatZap Desktop is not connected to WhatsApp".to_string()
            ));
            return;
        }
        let locked_check = match &request {
            McpWriteRequest::ForwardMessages { from_chat_id, .. } => {
                Some((from_chat_id.as_str(), "Blocked: source chat is locked"))
            }
            McpWriteRequest::SendMessage { chat_id, .. }
            | McpWriteRequest::SendMedia { chat_id, .. }
            | McpWriteRequest::SendReaction { chat_id, .. }
            | McpWriteRequest::SendBatch { chat_id, .. } => {
                Some((chat_id.as_str(), "Blocked: target chat is locked"))
            }
            McpWriteRequest::ScheduleMessage { chat_id, .. }
            | McpWriteRequest::CancelScheduledMessage { chat_id, .. }
            | McpWriteRequest::EditMessage { chat_id, .. }
            | McpWriteRequest::DeleteMessage { chat_id, .. }
            | McpWriteRequest::StarMessage { chat_id, .. }
            | McpWriteRequest::PinMessage { chat_id, .. }
            | McpWriteRequest::SendPoll { chat_id, .. }
            | McpWriteRequest::VotePoll { chat_id, .. }
            | McpWriteRequest::SetChatState { chat_id, .. } => {
                Some((chat_id.as_str(), "Blocked: target chat is locked"))
            }
            McpWriteRequest::ForwardMessage { from_chat_id, .. } => {
                Some((from_chat_id.as_str(), "Blocked: source chat is locked"))
            }
            McpWriteRequest::PublishStatus { .. }
            | McpWriteRequest::LikeStatus { .. }
            | McpWriteRequest::DeleteStatus { .. }
            | McpWriteRequest::SaveDraft { .. }
            | McpWriteRequest::DeleteDraft { .. } => None,
        };
        if let Some((chat_id, error)) = locked_check
            && self
                .archive
                .chat(chat_id)
                .ok()
                .flatten()
                .is_some_and(|chat| chat.locked)
        {
            let _ = reply.send(Err(error.to_string()));
            return;
        }
        match request {
            McpWriteRequest::SendMessage {
                chat_id,
                text,
                reply_to,
            } => {
                let quoting = match self.mcp_reply_target(&chat_id, &reply_to) {
                    Ok(quoting) => quoting,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        return;
                    }
                };
                let reply_to_message_id = reply_to.as_ref().map(|r| r.message_id.clone());
                match self.send_text(chat_id.clone(), text, quoting, Vec::new(), None) {
                    Some(msg_id) => {
                        let _ = reply.send(Ok(json!({
                            "status": "queued_for_send",
                            "chat_id": chat_id,
                            "message_id": msg_id,
                            "reply_to_message_id": reply_to_message_id,
                        })));
                    }
                    None => {
                        let _ = reply.send(Err("Could not queue the message for sending".into()));
                    }
                }
            }
            McpWriteRequest::SendMedia {
                chat_id,
                files,
                caption,
                reply_to,
                view_once,
            } => {
                let quoting = match self.mcp_reply_target(&chat_id, &reply_to) {
                    Ok(quoting) => quoting,
                    Err(error) => {
                        let _ = reply.send(Err(error));
                        return;
                    }
                };
                let result = self.send_mcp_media(chat_id, files, caption, quoting, view_once);
                let _ = reply.send(result);
            }
            McpWriteRequest::SendReaction {
                chat_id,
                message_id,
                emoji,
            } => {
                if self
                    .archive
                    .message(&chat_id, &message_id)
                    .ok()
                    .flatten()
                    .is_none()
                {
                    let _ = reply.send(Err(format!(
                        "Cannot react: message {message_id} was not found in this chat"
                    )));
                    return;
                }
                self.react(chat_id.clone(), message_id.clone(), emoji.clone());
                let _ = reply.send(Ok(json!({
                    "status": "sent",
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "emoji": emoji,
                })));
            }
            McpWriteRequest::SaveDraft { chat_id, text } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    let _ = reply.send(Err("Draft text cannot be empty".to_string()));
                    return;
                }
                if let Err(err) = self.archive.set_draft(&chat_id, trimmed, crate::util::now()) {
                    let _ = reply.send(Err(format!("Archive error: {err}")));
                    return;
                }
                self.emit(Event::Drafts(self.archive.drafts().unwrap_or_default()));
                let _ = reply.send(Ok(json!({
                    "status": "saved_as_draft",
                    "chat_id": chat_id,
                    "text": trimmed,
                })));
            }
            McpWriteRequest::DeleteDraft { chat_id } => {
                if let Err(err) = self.archive.clear_draft(&chat_id) {
                    let _ = reply.send(Err(format!("Archive error: {err}")));
                    return;
                }
                self.emit(Event::Drafts(self.archive.drafts().unwrap_or_default()));
                let _ = reply.send(Ok(json!({
                    "status": "draft_deleted",
                    "chat_id": chat_id,
                })));
            }
            McpWriteRequest::ForwardMessages {
                from_chat_id,
                message_ids,
                to_chats,
                strip_forward_tag,
            } => {
                if to_chats.is_empty() {
                    let _ = reply.send(Err("No forwarding destinations given".into()));
                    return;
                }
                let limit = self.forward_limit(&from_chat_id, &message_ids);
                if to_chats.len() > limit {
                    let _ = reply.send(Err(format!(
                        "Messages can be forwarded to at most {limit} chat(s)"
                    )));
                    return;
                }
                for message_id in &message_ids {
                    if self
                        .archive
                        .message(&from_chat_id, message_id)
                        .ok()
                        .flatten()
                        .is_none()
                    {
                        let _ = reply.send(Err(format!(
                            "Cannot forward: message {message_id} was not found in the source chat"
                        )));
                        return;
                    }
                }
                for target in &to_chats {
                    if !self.forward_writable(target) {
                        let _ = reply.send(Err(format!(
                            "Blocked: destination chat {target} is locked or read-only"
                        )));
                        return;
                    }
                }
                let strip = strip_forward_tag.unwrap_or(self.gb.strip_forward_tag);
                for target in &to_chats {
                    self.forward_messages_with_options(
                        from_chat_id.clone(),
                        message_ids.clone(),
                        target.clone(),
                        strip,
                    );
                }
                let _ = reply.send(Ok(json!({
                    "status": "queued_for_send",
                    "from_chat_id": from_chat_id,
                    "message_ids": message_ids,
                    "to_chat_ids": to_chats,
                    "strip_forward_tag": strip,
                })));
            }
            McpWriteRequest::SendBatch { chat_id, actions } => {
                // Validate every action before sending anything.
                let mut prepared = Vec::with_capacity(actions.len());
                for action in &actions {
                    match action {
                        crate::mcp::McpBatchAction::SendMessage { text, reply_to } => {
                            if text.trim().is_empty() {
                                let _ =
                                    reply.send(Err("Batch message text cannot be empty".into()));
                                return;
                            }
                            let quoting = match self.mcp_reply_target(&chat_id, reply_to) {
                                Ok(quoting) => quoting,
                                Err(error) => {
                                    let _ = reply.send(Err(error));
                                    return;
                                }
                            };
                            prepared.push((action.clone(), quoting));
                        }
                        crate::mcp::McpBatchAction::SendMedia {
                            files,
                            reply_to,
                            view_once,
                            ..
                        } => {
                            if let Err(error) = Self::validate_mcp_media_files(files, *view_once) {
                                let _ = reply.send(Err(error));
                                return;
                            }
                            let quoting = match self.mcp_reply_target(&chat_id, reply_to) {
                                Ok(quoting) => quoting,
                                Err(error) => {
                                    let _ = reply.send(Err(error));
                                    return;
                                }
                            };
                            prepared.push((action.clone(), quoting));
                        }
                        crate::mcp::McpBatchAction::SendReaction { message_id, .. } => {
                            if self
                                .archive
                                .message(&chat_id, message_id)
                                .ok()
                                .flatten()
                                .is_none()
                            {
                                let _ = reply.send(Err(format!(
                                    "Cannot react: message {message_id} was not found in this chat"
                                )));
                                return;
                            }
                            prepared.push((action.clone(), None));
                        }
                    }
                }
                let mut results = Vec::with_capacity(prepared.len());
                for (action, quoting) in prepared {
                    let outcome: Result<Value, String> = match action {
                        crate::mcp::McpBatchAction::SendMessage { text, .. } => {
                            match self.send_text(chat_id.clone(), text, quoting, Vec::new(), None) {
                                Some(id) => Ok(json!({
                                    "kind": "send_message",
                                    "status": "queued_for_send",
                                    "message_id": id,
                                })),
                                None => Err("Could not queue the message for sending".into()),
                            }
                        }
                        crate::mcp::McpBatchAction::SendMedia {
                            files,
                            caption,
                            view_once,
                            ..
                        } => self
                            .send_mcp_media(chat_id.clone(), files, caption, quoting, view_once)
                            .map(|mut value| {
                                value["kind"] = json!("send_media");
                                value
                            }),
                        crate::mcp::McpBatchAction::SendReaction { message_id, emoji } => {
                            self.react(chat_id.clone(), message_id.clone(), emoji.clone());
                            Ok(json!({
                                "kind": "send_reaction",
                                "status": "sent",
                                "message_id": message_id,
                                "emoji": emoji,
                            }))
                        }
                    };
                    match outcome {
                        Ok(value) => results.push(value),
                        Err(error) => {
                            let _ = reply.send(Ok(json!({
                                "status": "partial_failure",
                                "chat_id": chat_id,
                                "results": results,
                                "error": error,
                            })));
                            return;
                        }
                    }
                }
                let _ = reply.send(Ok(json!({
                    "status": "queued_for_send",
                    "chat_id": chat_id,
                    "results": results,
                })));
            }
                    McpWriteRequest::ScheduleMessage {
                        chat_id,
                        text,
                        send_at,
                        allow_local_fallback,
                    } => {
                        self.schedule_native_message(
                            chat_id.clone(),
                            text,
                            None,
                            send_at,
                            allow_local_fallback,
                        );
                        let _ = reply.send(Ok(json!({
                            "status": "scheduled",
                            "chat_id": chat_id,
                            "send_at": send_at,
                        })));
                    }
                    McpWriteRequest::CancelScheduledMessage {
                        chat_id,
                        message_id,
                        reveal_key_id,
                    } => {
                        self.unschedule_native_message(
                            chat_id.clone(),
                            message_id.clone(),
                            reveal_key_id.clone(),
                        );
                        let _ = reply.send(Ok(json!({
                            "status": "unschedule_requested",
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "reveal_key_id": reveal_key_id,
                        })));
                    }
                    McpWriteRequest::EditMessage {
                        chat_id,
                        message_id,
                        text,
                    } => {
                        self.edit_text(chat_id.clone(), message_id.clone(), text, Vec::new());
                        let _ = reply.send(Ok(json!({
                            "status": "edited",
                            "chat_id": chat_id,
                            "message_id": message_id,
                        })));
                    }
                    McpWriteRequest::DeleteMessage {
                        chat_id,
                        message_id,
                        for_everyone,
                    } => {
                        if for_everyone {
                            self.revoke(chat_id.clone(), message_id.clone());
                        } else {
                            self.delete_message_for_me(chat_id.clone(), message_id.clone());
                        }
                        let _ = reply.send(Ok(json!({
                            "status": "deleted",
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "scope": if for_everyone { "for_everyone" } else { "for_me" },
                        })));
                    }
                    McpWriteRequest::ForwardMessage {
                        from_chat_id,
                        message_id,
                        to_chat_id,
                    } => {
                        self.forward_messages_with_options(
                            from_chat_id.clone(),
                            vec![message_id.clone()],
                            to_chat_id.clone(),
                            false,
                        );
                        let _ = reply.send(Ok(json!({
                            "status": "forwarded",
                            "from_chat_id": from_chat_id,
                            "message_id": message_id,
                            "to_chat_id": to_chat_id,
                        })));
                    }
                    McpWriteRequest::StarMessage {
                        chat_id,
                        message_id,
                        starred,
                    } => {
                        self.set_star(chat_id.clone(), message_id.clone(), starred);
                        let _ = reply.send(Ok(json!({
                            "status": "updated",
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "starred": starred,
                        })));
                    }
                    McpWriteRequest::PinMessage {
                        chat_id,
                        message_id,
                        pinned,
                    } => {
                        self.set_pin(chat_id.clone(), message_id.clone(), if pinned { Some(crate::model::PinDuration::Days7) } else { None });
                        let _ = reply.send(Ok(json!({
                            "status": "updated",
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "pinned": pinned,
                        })));
                    }
                    McpWriteRequest::SendPoll {
                        chat_id,
                        question,
                        options,
                        allow_multiple,
                    } => {
                        self.create_poll(
                            chat_id.clone(),
                            crate::model::PollDraft {
                                question: question.clone(),
                                options,
                                multiple: allow_multiple,
                            },
                        );
                        let _ = reply.send(Ok(json!({
                            "status": "poll_sent",
                            "chat_id": chat_id,
                            "question": question,
                        })));
                    }
                    McpWriteRequest::VotePoll {
                        chat_id,
                        message_id,
                        option_indices,
                    } => {
                        self.vote_poll(chat_id.clone(), message_id.clone(), option_indices.clone());
                        let _ = reply.send(Ok(json!({
                            "status": "voted",
                            "chat_id": chat_id,
                            "message_id": message_id,
                            "option_indices": option_indices,
                        })));
                    }
                    McpWriteRequest::SetChatState {
                        chat_id,
                        pinned,
                        archived,
                        favorite,
                        muted_until,
                    } => {
                        if let Some(pin) = pinned {
                            let _ = self.archive.set_pinned(&chat_id, pin);
                            self.emit_chat(&chat_id);
                            self.tell_phone(&chat_id, move |client, jid| async move {
                                if pin {
                                    client.chat_actions().pin_chat(&jid).await
                                } else {
                                    client.chat_actions().unpin_chat(&jid).await
                                }
                                .map_err(|error| error.to_string())
                            });
                        }
                        if let Some(arch) = archived {
                            self.archive_on_phone(&chat_id, arch);
                        }
                        if let Some(fav) = favorite {
                            self.set_favorite_chat(&chat_id, fav);
                        }
                        if let Some(until) = muted_until {
                            let _ = self.archive.set_muted(&chat_id, until);
                            self.emit_chat(&chat_id);
                            let channel = chat_id.ends_with("@newsletter");
                            self.tell_phone(&chat_id, move |client, jid| async move {
                                if channel
                                    && let Err(error) = client
                                        .newsletter()
                                        .set_admin_mute(&jid, until.is_some())
                                        .await
                                {
                                    log::debug!("channel mute not sent: {error}");
                                }
                                match until {
                                    None => client.chat_actions().unmute_chat(&jid).await,
                                    Some(0) => client.chat_actions().mute_chat(&jid).await,
                                    Some(seconds) => {
                                        client
                                            .chat_actions()
                                            .mute_chat_until(&jid, seconds * 1000)
                                            .await
                                    }
                                }
                                .map_err(|error| error.to_string())
                            });
                        }
                        let _ = reply.send(Ok(json!({
                            "status": "updated",
                            "chat_id": chat_id,
                            "pinned": pinned,
                            "archived": archived,
                            "favorite": favorite,
                            "muted_until": muted_until,
                        })));
                    }
                    McpWriteRequest::PublishStatus {
                        text,
                        background_argb,
                    } => {
                        self.publish_status_text(
                            text,
                            background_argb,
                            crate::gb::StatusTextFont::Sans,
                            crate::gb::StatusAudienceSpec::default(),
                        );
                        let _ = reply.send(Ok(json!({
                            "status": "published",
                        })));
                    }
                    McpWriteRequest::LikeStatus {
                        status_id,
                        sender_id,
                        like,
                    } => {
                        self.like_status(sender_id.clone(), status_id.clone(), like);
                        let _ = reply.send(Ok(json!({
                            "status": "updated",
                            "status_id": status_id,
                            "sender_id": sender_id,
                            "like": like,
                        })));
                    }
                    McpWriteRequest::DeleteStatus { status_id } => {
                        self.delete_status(status_id.clone(), Vec::new());
                        let _ = reply.send(Ok(json!({
                            "status": "deleted",
                            "status_id": status_id,
                        })));
                    }
        }
    }

    /// Sends a Phone Approval Relay card or confirmation message to the configured
    /// self-chat (when `chat_id` is `None`) or dedicated group, returning `(chat_id, msg_id)`.
    pub(super) fn handle_mcp_send_relay(
        &mut self,
        chat_id: Option<ChatId>,
        text: String,
        reply_to_message_id: Option<String>,
        reply: oneshot::Sender<Result<(ChatId, String), String>>,
    ) {
        if self.connected_client().is_none() {
            let _ = reply.send(Err("Account is not connected to WhatsApp".to_string()));
            return;
        }
        let target_chat = match chat_id {
            Some(cid) if !cid.trim().is_empty() => cid,
            _ => {
                let me = self.me();
                if me.is_empty() {
                    let _ = reply.send(Err(
                        "Self-chat JID is not known yet; connect to WhatsApp first".to_string(),
                    ));
                    return;
                }
                me
            }
        };
        let quoting = reply_to_message_id
            .filter(|mid| {
                self.archive
                    .message(&target_chat, mid)
                    .ok()
                    .flatten()
                    .is_some()
            })
            .map(ReplyTarget::from);
        match self.send_text(target_chat.clone(), text, quoting, Vec::new(), None) {
            Some(msg_id) => {
                let _ = reply.send(Ok((target_chat, msg_id)));
            }
            None => {
                let _ = reply.send(Err("Failed to dispatch Phone Relay message".to_string()));
            }
        }
    }
}
