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
                has_media,
                limit,
                blocked_chats,
                allowed_only,
                expose_local_path,
            } => self.mcp_search_messages(
                &query,
                chat_id.as_deref(),
                from_timestamp,
                until_timestamp,
                sender_id.as_deref(),
                has_media,
                limit,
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
            } => self.mcp_list_calls(chat_id.as_deref(), limit, &blocked_chats, allowed_only.as_ref()),
            McpReadRequest::GetGroupParticipants { chat_id } => {
                self.mcp_get_group_participants(&chat_id)
            }
            McpReadRequest::ResolvePreview {
                chat_id,
                reply_to_message_id,
                reaction_target_id,
            } => self.mcp_resolve_preview(
                &chat_id,
                reply_to_message_id.as_deref(),
                reaction_target_id.as_deref(),
            ),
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
                let access = if chat.kind == ChatKind::Broadcast
                    || read_only_chats.contains(&chat.id)
                {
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
            let alt_name = contact_names.get(&chat.id).map(String::as_str).unwrap_or("");
            let matched = chat.name.to_lowercase().contains(&needle)
                || chat.id.to_lowercase().contains(&needle)
                || alt_name.to_lowercase().contains(&needle);
            if !matched {
                continue;
            }
            let is_allowed = Self::chat_allowed(&chat.id, false, blocked_chats, allowed_only);
            if is_allowed {
                let access = if chat.kind == ChatKind::Broadcast
                    || read_only_chats.contains(&chat.id)
                {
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
                (ChatAccessLevel::Blocked, _)
                    | (ChatAccessLevel::ReadOnly, ChatAccessLevel::Full)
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
            "sticker" => matches!(content, Content::Sticker { .. } | Content::StickerPack { .. }),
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

    #[allow(clippy::too_many_arguments)]
    fn mcp_search_messages(
        &self,
        query: &str,
        chat_id: Option<&str>,
        from_timestamp: Option<i64>,
        until_timestamp: Option<i64>,
        sender_id: Option<&str>,
        has_media: Option<bool>,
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

        let extra_filters = from_timestamp.is_some()
            || until_timestamp.is_some()
            || sender_id.is_some()
            || has_media.is_some();
        let per_chat_cap = if extra_filters {
            limit.saturating_mul(4).min(300)
        } else {
            limit
        };

        let raw_hits: Vec<Message> = if let Some(cid) = chat_id {
            if !Self::chat_allowed(cid, locked_chats.contains(cid), blocked_chats, allowed_only) {
                return Err("Access to this chat is blocked".to_string());
            }
            self.archive
                .search_chat_messages(cid, query, None, None, per_chat_cap)
                .map_err(|e| format!("Archive error: {e}"))?
        } else if let Some(allowed) = allowed_only {
            // Query strictly inside each allowed chat so hits from disallowed chats
            // can never crowd out allowed results.
            let mut merged = Vec::new();
            for cid in allowed {
                if locked_chats.contains(cid) || blocked_chats.contains(cid) {
                    continue;
                }
                if let Ok(hits) = self
                    .archive
                    .search_chat_messages(cid, query, None, None, per_chat_cap)
                {
                    merged.extend(hits);
                }
            }
            merged.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
            merged
        } else {
            let cap = limit.saturating_mul(8).max(200);
            self.archive
                .search_messages(query, cap)
                .map_err(|e| format!("Archive error: {e}"))?
        };

        let items: Vec<Value> = raw_hits
            .into_iter()
            .filter(|m| {
                if !Self::chat_allowed(
                    &m.chat,
                    locked_chats.contains(&m.chat),
                    blocked_chats,
                    allowed_only,
                ) {
                    return false;
                }
                if let Some(from_ts) = from_timestamp
                    && m.timestamp < from_ts
                {
                    return false;
                }
                if let Some(until_ts) = until_timestamp
                    && m.timestamp > until_ts
                {
                    return false;
                }
                if let Some(sender) = sender_id
                    && m.sender != sender
                {
                    return false;
                }
                if let Some(want_media) = has_media
                    && m.content.media().is_some() != want_media
                {
                    return false;
                }
                true
            })
            .take(limit)
            .map(|m| {
                let dl = self.is_media_downloading(&m.chat, &m.id, None);
                serialize_message(&m, dl, expose_local_path)
            })
            .collect();

        Ok(json!({
            "query": query,
            "count": items.len(),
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
                c.unread > 0
                    && Self::chat_allowed(&c.id, c.locked, blocked_chats, allowed_only)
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
        let chat_map: HashMap<ChatId, Chat> = chats.into_iter().map(|c| (c.id.clone(), c)).collect();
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
                        .map(|w| w.trim_end_matches(&[',', '.', ')', ']', ';'][..]).to_string())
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
                let name = contacts
                    .get(jid)
                    .cloned()
                    .unwrap_or_else(|| jid.clone());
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
        reaction_target_id: Option<&str>,
    ) -> Result<Value, String> {
        let chat = self.archive.chat(chat_id).ok().flatten();
        let chat_title = chat
            .as_ref()
            .map(|c| c.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| chat_id.to_string());
        let is_locked = chat.as_ref().is_some_and(|c| c.locked);

        let quoted_preview = reply_to_message_id.and_then(|mid| {
            let msg = self.archive.message(chat_id, mid).ok().flatten()?;
            let sender_name = if msg.from_me {
                "You".to_string()
            } else {
                msg.sender_name
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| chat_title.clone())
            };
            Some(json!({
                "message_id": msg.id,
                "sender_name": sender_name,
                "summary": msg.summary(),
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
            "target_message_summary": target_message_summary,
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
        let rows = self
            .archive
            .statuses()
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = rows
            .into_iter()
            .filter(|s| {
                if let Some(sid) = sender_id
                    && s.sender != sid
                {
                    return false;
                }
                if s.from_me {
                    return include_own;
                }
                Self::chat_allowed(
                    &s.sender,
                    locked_chats.contains(&s.sender),
                    blocked_chats,
                    allowed_only,
                )
            })
            .take(limit)
            .map(|s| {
                let text = match &s.content {
                    Content::Text { text, .. } => Some(text.as_str()),
                    Content::Image { caption, .. } | Content::Video { caption, .. } => {
                        caption.as_deref()
                    }
                    _ => None,
                };
                let kind = match &s.content {
                    Content::Text { .. } => "text",
                    Content::Image { .. } => "image",
                    Content::Video { .. } => "video",
                    Content::Audio { .. } => "audio",
                    _ => "other",
                };
                json!({
                    "status_id": s.id,
                    "sender_id": s.sender,
                    "sender_name": s.sender_name,
                    "from_me": s.from_me,
                    "timestamp": s.timestamp,
                    "kind": kind,
                    "text": text,
                    "background_argb": s.background,
                    "viewed": s.viewed,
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
            (Content::Interactive { card: Some(card), .. }, Some(idx)) => {
                card.carousel.get(idx).and_then(|c| c.image.as_ref())
            }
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

        let key = (request.chat_id.clone(), request.message_id.clone(), request.card_index);
        self.mcp_download_waiters.entry(key).or_default().push(reply);
        self.download_media(request.chat_id, request.message_id, request.card_index, true);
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

    /// Executes an approved write command via the standard WhatsApp send/react/draft paths.
    pub(super) fn handle_mcp_write(
        &mut self,
        request: McpWriteRequest,
        reply: oneshot::Sender<Result<Value, String>>,
    ) {
        match request {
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
            other => {
                if self.connected_client().is_none() {
                    let _ = reply.send(Err("WhatZap Desktop is not connected to WhatsApp".to_string()));
                    return;
                }
                match other {
                    McpWriteRequest::SendMessage {
                        chat_id,
                        text,
                        reply_to_message_id,
                    } => {
                        if let Some(ref reply_id) = reply_to_message_id
                            && self
                                .archive
                                .message(&chat_id, reply_id)
                                .ok()
                                .flatten()
                                .is_none()
                        {
                            let _ = reply.send(Err(format!(
                                "Cannot reply: message {reply_id} was not found in this chat"
                            )));
                            return;
                        }
                        let quoting = reply_to_message_id.clone().map(ReplyTarget::from);
                        let msg_id = self.send_text(chat_id.clone(), text, quoting, Vec::new(), None);
                        let _ = reply.send(Ok(json!({
                            "status": "queued_for_send",
                            "chat_id": chat_id,
                            "message_id": msg_id,
                            "reply_to_message_id": reply_to_message_id,
                        })));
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
                        self.set_pin(chat_id.clone(), message_id.clone(), pinned);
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
                    McpWriteRequest::SaveDraft { .. } | McpWriteRequest::DeleteDraft { .. } => {
                        unreachable!()
                    }
                }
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
