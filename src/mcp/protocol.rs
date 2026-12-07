//! MCP 2025-03-26 JSON-RPC 2.0 protocol types, tool schemas, and rich WhatsApp
//! message/media/reply serializers shared between MCP tools and webhooks.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::{Chat, ChatKind, Content, Delivery, Media, MediaState, Message};

pub const PROTOCOL_VERSION: &str = "2025-03-26";
pub const SERVER_NAME: &str = "whatzap-desktop";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, code: i32, message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data,
            }),
        }
    }
}

/// Standard MCP `tools/call` text result wrapper.
pub fn tool_result_json(value: &Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "structuredContent": value,
        "isError": is_error
    })
}

/// Builds the `initialize` response payload.
pub fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {
            "tools": {
                "listChanged": false
            }
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "title": "WhatZap Desktop MCP",
            "version": SERVER_VERSION
        },
        "instructions": "Local WhatZap Desktop MCP server. Read tools respect per-chat access controls and hide locked/blocked chats. Media attachments expose live download_state and can be fetched via download_media. Mutating tools (send_message, send_reaction) may require interactive user confirmation inside WhatZap Desktop."
    })
}

/// Complete MCP tool catalog (intentionally excludes mark_chat_read, bulk broadcast,
/// and destructive chat deletion).
pub fn tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": "list_chats",
                "description": "List WhatsApp chats for the bound account, excluding locked and blocked chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "filter": {
                            "type": "string",
                            "enum": ["all", "unread", "groups", "direct", "favorites"],
                            "default": "all"
                        },
                        "query": {
                            "type": "string",
                            "description": "Optional case-insensitive title or chat_id filter."
                        },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 },
                        "offset": { "type": "integer", "minimum": 0, "default": 0 }
                    }
                }
            },
            {
                "name": "get_chat_info",
                "description": "Get metadata, participants, description, mute/pin state, and effective MCP access level for one chat.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id"],
                    "properties": {
                        "chat_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "get_messages",
                "description": "Fetch paginated messages from a chat, including full reply_to details, reactions, mentions, and media/file download_state.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 },
                        "before_timestamp": {
                            "type": "integer",
                            "description": "Optional Unix timestamp cursor to paginate older messages."
                        }
                    }
                }
            },
            {
                "name": "get_message",
                "description": "Fetch a single message by chat_id and message_id with complete reply_to context and live media/file download_state.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" }
                    }
                }
            },
            {
                "name": "search_messages",
                "description": "Search message text, captions, and document filenames across allowed chats (or within one chat_id). Locked and blocked chats are automatically excluded.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "minLength": 1 },
                        "chat_id": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                    }
                }
            },
            {
                "name": "list_contacts",
                "description": "List or search saved WhatsApp contacts from the local archive.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
                    }
                }
            },
            {
                "name": "get_unread_summary",
                "description": "Get total unread count and unread chats summary, omitting locked and blocked chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "download_media",
                "description": "Request downloading an attachment/media file for a message if not already downloaded. Returns live download_state, mime_type, file_name, size_bytes, and local_path once downloaded.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "card_index": {
                            "type": "integer",
                            "minimum": 0,
                            "description": "Optional carousel card index for interactive carousel messages."
                        },
                        "wait_secs": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 30,
                            "default": 20,
                            "description": "Maximum seconds to wait for the download to finish before returning status."
                        }
                    }
                }
            },
            {
                "name": "send_message",
                "description": "Send a WhatsApp text message (optionally replying to reply_to_message_id). Subject to per-chat access controls and user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "text"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 4096 },
                        "reply_to_message_id": {
                            "type": "string",
                            "description": "Optional WhatsApp message_id in this chat to quote/reply to."
                        }
                    }
                }
            },
            {
                "name": "send_reaction",
                "description": "Send or remove an emoji reaction on a message. Pass empty emoji string to remove reaction. Subject to per-chat access controls and user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "emoji"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "emoji": { "type": "string", "maxLength": 32 }
                    }
                }
            }
        ]
    })
}

/// Serializes a `Chat` into the MCP JSON schema.
pub fn serialize_chat(chat: &Chat, access_level: &str) -> Value {
    json!({
        "chat_id": chat.id,
        "title": chat.name,
        "kind": match chat.kind {
            ChatKind::Direct => "direct",
            ChatKind::Group => "group",
            ChatKind::Broadcast => "channel",
        },
        "unread_count": chat.unread,
        "pinned": chat.pinned,
        "archived": chat.archived,
        "muted_until": chat.muted_until,
        "last_timestamp": chat.last_activity,
        "last_message_preview": chat.last.as_ref().map(|m| m.summary.clone()),
        "access_level": access_level,
    })
}

/// Presentation metadata passed to [`serialize_media`].
pub struct MediaMeta<'a> {
    pub kind: &'a str,
    pub file_name: Option<&'a str>,
    pub caption: Option<&'a str>,
    pub duration_secs: Option<u32>,
    pub pages: Option<u32>,
    pub is_downloading: bool,
    pub expose_local_path: bool,
}

/// Computes live media download state from archived `Media` + active download check.
pub fn serialize_media(media: &Media, meta: MediaMeta<'_>) -> Value {
    let exists_on_disk = media.path.as_ref().is_some_and(|p| p.exists());
    let download_state = if exists_on_disk {
        "downloaded"
    } else if meta.is_downloading || matches!(media.state, MediaState::Downloading) {
        "downloading"
    } else if matches!(media.state, MediaState::Failed(_)) {
        "failed"
    } else {
        "not_downloaded"
    };

    let local_path = if exists_on_disk && meta.expose_local_path {
        media
            .path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };

    json!({
        "kind": meta.kind,
        "mime_type": media.mime,
        "file_name": meta.file_name,
        "size_bytes": media.size,
        "width": media.width,
        "height": media.height,
        "duration_secs": meta.duration_secs,
        "pages": meta.pages,
        "caption": meta.caption,
        "view_once": media.view_once,
        "album_id": media.album,
        "download_state": download_state,
        "downloadable": !exists_on_disk && media.is_within_download_limit(),
        "local_path": local_path,
    })
}

/// Serializes a `Message` with complete reply-to context, media/file state,
/// reactions, mentions, and content metadata.
pub fn serialize_message(
    msg: &Message,
    is_downloading: bool,
    expose_local_path: bool,
) -> Value {
    let (content_kind, text, media, extra) = match &msg.content {
        Content::Text { text, preview } => (
            "text",
            Some(text.as_str()),
            Value::Null,
            preview.as_ref().map(|p| {
                json!({
                    "link_preview": {
                        "url": p.url,
                        "title": p.title,
                        "description": p.description
                    }
                })
            }),
        ),
        Content::Interactive { text, card } => {
            let cards = card.as_ref().map(|c| {
                c.carousel
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        json!({
                            "card_index": idx,
                            "body": item.body,
                            "media": item.image.as_ref().map(|m| {
                                serialize_media(
                                    m,
                                    MediaMeta {
                                        kind: "image",
                                        file_name: None,
                                        caption: None,
                                        duration_secs: None,
                                        pages: None,
                                        is_downloading: false,
                                        expose_local_path,
                                    },
                                )
                            })
                        })
                    })
                    .collect::<Vec<_>>()
            });
            (
                "interactive",
                Some(text.as_str()),
                Value::Null,
                cards.map(|c| json!({ "carousel_cards": c })),
            )
        }
        Content::Image {
            caption,
            media,
            motion,
        } => {
            let kind = if motion.is_some() {
                "motion_photo"
            } else {
                "image"
            };
            (
                kind,
                caption.as_deref(),
                serialize_media(
                    media,
                    MediaMeta {
                        kind,
                        file_name: None,
                        caption: caption.as_deref(),
                        duration_secs: None,
                        pages: None,
                        is_downloading,
                        expose_local_path,
                    },
                ),
                None,
            )
        }
        Content::Video {
            caption,
            media,
            seconds,
            gif,
            note,
        } => {
            let kind = if *note {
                "video_note"
            } else if *gif {
                "gif"
            } else {
                "video"
            };
            (
                kind,
                caption.as_deref(),
                serialize_media(
                    media,
                    MediaMeta {
                        kind,
                        file_name: None,
                        caption: caption.as_deref(),
                        duration_secs: *seconds,
                        pages: None,
                        is_downloading,
                        expose_local_path,
                    },
                ),
                None,
            )
        }
        Content::Audio {
            media,
            seconds,
            voice_note,
            ..
        } => {
            let kind = if *voice_note { "voice_note" } else { "audio" };
            (
                kind,
                None,
                serialize_media(
                    media,
                    MediaMeta {
                        kind,
                        file_name: None,
                        caption: None,
                        duration_secs: *seconds,
                        pages: None,
                        is_downloading,
                        expose_local_path,
                    },
                ),
                None,
            )
        }
        Content::Document {
            media,
            file_name,
            caption,
            pages,
        } => (
            "document",
            caption.as_deref(),
            serialize_media(
                media,
                MediaMeta {
                    kind: "document",
                    file_name: Some(file_name.as_str()),
                    caption: caption.as_deref(),
                    duration_secs: None,
                    pages: *pages,
                    is_downloading,
                    expose_local_path,
                },
            ),
            None,
        ),
        Content::Sticker {
            media, animated, ..
        } => (
            if *animated {
                "animated_sticker"
            } else {
                "sticker"
            },
            None,
            serialize_media(
                media,
                MediaMeta {
                    kind: "sticker",
                    file_name: None,
                    caption: None,
                    duration_secs: None,
                    pages: None,
                    is_downloading,
                    expose_local_path,
                },
            ),
            None,
        ),
        Content::Location {
            latitude,
            longitude,
            name,
            address,
        } => (
            "location",
            name.as_deref(),
            Value::Null,
            Some(json!({
                "location": {
                    "latitude": latitude,
                    "longitude": longitude,
                    "name": name,
                    "address": address
                }
            })),
        ),
        Content::LiveLocation {
            latitude,
            longitude,
            ended,
            ..
        } => (
            "live_location",
            None,
            Value::Null,
            Some(json!({
                "location": {
                    "latitude": latitude,
                    "longitude": longitude,
                    "live": true,
                    "ended": ended
                }
            })),
        ),
        Content::Contact { display_name, .. } => (
            "contact",
            Some(display_name.as_str()),
            Value::Null,
            Some(json!({ "contact_name": display_name })),
        ),
        Content::Poll {
            question, options, ..
        } => (
            "poll",
            Some(question.as_str()),
            Value::Null,
            Some(json!({ "poll": { "question": question, "options": options } })),
        ),
        Content::Revoked => ("revoked", None, Value::Null, None),
        Content::PhoneOnly { view_once, .. } => (
            "phone_only",
            None,
            json!({
                "kind": if *view_once { "view_once" } else { "phone_only" },
                "download_state": "unavailable",
                "downloadable": false,
                "local_path": Value::Null
            }),
            None,
        ),
        Content::Call {
            video,
            duration,
            group,
            ..
        } => (
            "call",
            None,
            Value::Null,
            Some(json!({ "call": { "video": video, "duration_secs": duration, "group": group } })),
        ),
        _ => ("other", None, Value::Null, None),
    };

    let reply_to = msg.quoted.as_ref().map(|q| {
        json!({
            "message_id": q.id,
            "chat_id": q.chat,
            "sender_id": q.sender,
            "sender_name": q.sender_name,
            "summary": q.summary,
            "mentions": q.mentions.iter().map(|m| json!({"user": m.user, "id": m.id})).collect::<Vec<_>>(),
        })
    });

    let reactions: Vec<Value> = msg
        .reactions
        .iter()
        .map(|r| {
            json!({
                "sender_id": r.sender,
                "from_me": r.from_me,
                "emoji": r.emoji,
            })
        })
        .collect();

    let mentions: Vec<Value> = msg
        .mentions
        .iter()
        .map(|m| json!({ "user": m.user, "id": m.id }))
        .collect();

    let delivery_status = match msg.status {
        Delivery::None => "received",
        Delivery::Pending => "pending",
        Delivery::Sent => "sent",
        Delivery::Delivered => "delivered",
        Delivery::Read => "read",
        Delivery::Played => "played",
        Delivery::Failed => "failed",
    };

    let mut obj = json!({
        "id": msg.id,
        "chat_id": msg.chat,
        "sender_id": msg.sender,
        "sender_name": msg.sender_name,
        "from_me": msg.from_me,
        "timestamp": msg.timestamp,
        "delivery_status": delivery_status,
        "edited": msg.edited,
        "forwarded": msg.forwarded,
        "content_kind": content_kind,
        "text": text,
        "summary": msg.summary(),
        "mentions": mentions,
        "reply_to": reply_to,
        "media": media,
        "reactions": reactions,
    });

    if let (Some(map), Some(Value::Object(extra_map))) = (obj.as_object_mut(), extra) {
        for (k, v) in extra_map {
            map.insert(k, v);
        }
    }
    obj
}
