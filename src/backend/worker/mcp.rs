//! Account-scoped MCP archive reads, on-demand media downloads, and approved
//! write execution on the backend worker thread.

use std::collections::HashSet;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::mcp::protocol::{serialize_chat, serialize_media, serialize_message};
use crate::mcp::{McpDownloadMediaRequest, McpReadRequest, McpWriteRequest};
use crate::model::{ChatId, ChatKind, Content, ReplyTarget};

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
                query,
                limit,
                offset,
                blocked_chats,
                allowed_only,
                read_only_chats,
            } => self.mcp_list_chats(
                &filter,
                query.as_deref(),
                limit,
                offset,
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
                expose_local_path,
            } => self.mcp_get_messages(&chat_id, limit, before_timestamp, expose_local_path),
            McpReadRequest::GetMessage {
                chat_id,
                message_id,
                expose_local_path,
            } => self.mcp_get_message(&chat_id, &message_id, expose_local_path),
            McpReadRequest::SearchMessages {
                query,
                chat_id,
                limit,
                blocked_chats,
                allowed_only,
                expose_local_path,
            } => self.mcp_search_messages(
                &query,
                chat_id.as_deref(),
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
                expose_local_path,
            ),
            McpReadRequest::ListContacts {
                query,
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_list_contacts(
                query.as_deref(),
                limit,
                &blocked_chats,
                allowed_only.as_ref(),
            ),
            McpReadRequest::GetUnreadSummary {
                limit,
                blocked_chats,
                allowed_only,
            } => self.mcp_unread_summary(limit, &blocked_chats, allowed_only.as_ref()),
            McpReadRequest::ResolvePreview {
                chat_id,
                reply_to_message_id,
                reaction_target_id,
            } => self.mcp_resolve_preview(
                &chat_id,
                reply_to_message_id.as_deref(),
                reaction_target_id.as_deref(),
            ),
        };
        let _ = reply.send(result);
    }

    #[allow(clippy::too_many_arguments)]
    fn mcp_list_chats(
        &self,
        filter: &str,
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
        let needle = query.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());

        let filtered: Vec<_> = chats
            .into_iter()
            .filter(|chat| {
                if chat.locked || blocked_chats.contains(&chat.id) {
                    return false;
                }
                if let Some(allowed) = allowed_only
                    && !allowed.contains(&chat.id)
                {
                    return false;
                }
                let kind_match = match filter {
                    "unread" => chat.unread > 0,
                    "groups" => chat.kind == ChatKind::Group,
                    "direct" => chat.kind == ChatKind::Direct,
                    "favorites" => favorites.contains(&chat.id),
                    _ => true,
                };
                if !kind_match {
                    return false;
                }
                if let Some(ref q) = needle {
                    return chat.name.to_lowercase().contains(q)
                        || chat.id.to_lowercase().contains(q);
                }
                true
            })
            .collect();

        let total = filtered.len();
        let page: Vec<Value> = filtered
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|chat| {
                let access = if read_only_chats.contains(&chat.id) {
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
            "disappearing_timer_secs": chat.disappearing_timer(),
        }))
    }

    fn mcp_get_messages(
        &self,
        chat_id: &str,
        limit: usize,
        before_timestamp: Option<i64>,
        expose_local_path: bool,
    ) -> Result<Value, String> {
        let before = before_timestamp.map(|ts| (ts, ""));
        let messages = self
            .archive
            .messages(chat_id, before, limit)
            .map_err(|e| format!("Archive error: {e}"))?;
        let items: Vec<Value> = messages
            .iter()
            .map(|m| {
                let dl = self.is_media_downloading(chat_id, &m.id, None);
                serialize_message(m, dl, expose_local_path)
            })
            .collect();
        let oldest_timestamp = messages.first().map(|m| m.timestamp);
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

    fn mcp_search_messages(
        &self,
        query: &str,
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

        let raw_hits = if let Some(cid) = chat_id {
            if locked_chats.contains(cid) || blocked_chats.contains(cid) {
                return Err("Access to this chat is blocked".to_string());
            }
            self.archive
                .search_chat_messages(cid, query, None, None, limit)
                .map_err(|e| format!("Archive error: {e}"))?
        } else {
            self.archive
                .search_messages(query, limit.saturating_mul(3).max(50))
                .map_err(|e| format!("Archive error: {e}"))?
        };

        let items: Vec<Value> = raw_hits
            .into_iter()
            .filter(|m| {
                if locked_chats.contains(&m.chat) || blocked_chats.contains(&m.chat) {
                    return false;
                }
                if let Some(allowed) = allowed_only
                    && !allowed.contains(&m.chat)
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
        query: Option<&str>,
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
        let contacts = self
            .archive
            .contacts()
            .map_err(|e| format!("Archive error: {e}"))?;
        let needle = query.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());

        let items: Vec<Value> = contacts
            .into_iter()
            .filter(|c| {
                if locked_chats.contains(&c.id) || blocked_chats.contains(&c.id) {
                    return false;
                }
                if let Some(allowed) = allowed_only
                    && !allowed.contains(&c.id)
                {
                    return false;
                }
                if let Some(ref q) = needle {
                    let display = c.display_name().unwrap_or("").to_lowercase();
                    return display.contains(q) || c.id.to_lowercase().contains(q);
                }
                true
            })
            .take(limit)
            .map(|c| {
                json!({
                    "jid": c.id,
                    "display_name": c.display_name(),
                    "full_name": c.full_name,
                    "push_name": c.push_name,
                })
            })
            .collect();

        Ok(json!({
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
                !c.locked
                    && c.unread > 0
                    && !blocked_chats.contains(&c.id)
                    && allowed_only.is_none_or(|a| a.contains(&c.id))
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

        // Check whether this message actually holds downloadable media (or carousel card).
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

        // Already downloaded on disk? Return immediately!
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

    fn build_media_download_result(
        &self,
        msg: &crate::model::Message,
        card_index: Option<usize>,
    ) -> Value {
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

    /// Executes an approved write command via the standard WhatsApp send/react paths.
    pub(super) fn handle_mcp_write(
        &mut self,
        request: McpWriteRequest,
        reply: oneshot::Sender<Result<Value, String>>,
    ) {
        if self.connected_client().is_none() {
            let _ = reply.send(Err("WhatZap Desktop is not connected to WhatsApp".to_string()));
            return;
        }
        match request {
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
                self.send_text(chat_id.clone(), text, quoting, Vec::new(), None);
                let _ = reply.send(Ok(json!({
                    "status": "queued_for_send",
                    "chat_id": chat_id,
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
        }
    }
}
