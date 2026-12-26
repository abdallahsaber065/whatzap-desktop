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
        "instructions": "Local WhatZap Desktop MCP server. Read tools respect per-chat access controls and strictly hide locked chats. Use list_contacts (scope: 'all') or search_chats (include_restricted_metadata: true) to discover unlocked chats you cannot read yet, then call request_chat_access to ask the user for access in bulk. Media attachments expose live download_state and can be fetched via download_media. Mutating tools (send_message, send_media, forward_messages, send_batch, send_reaction, request_chat_access) use inline approvals, optional delayed-send countdown, and the Review Queue / Phone Relay."
    })
}

/// Complete MCP tool catalog (intentionally excludes mark_chat_read, bulk broadcast,
/// and destructive chat deletion).
pub fn tools_list() -> Value {
    let mut out = json!({
        "tools": [
            {
                "name": "list_chats",
                "description": "List WhatsApp chats for the bound account with rich filtering and sorting, excluding locked and blocked chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "filter": {
                            "type": "string",
                            "enum": ["all", "unread", "groups", "direct", "channels", "favorites", "archived", "pinned", "labeled"],
                            "default": "all"
                        },
                        "label_id": {
                            "type": "string",
                            "description": "Optional label ID when filter is 'labeled' (or to narrow any filter)."
                        },
                        "include_archived": {
                            "type": "boolean",
                            "default": false,
                            "description": "Include archived chats when filter is not 'archived'."
                        },
                        "sort": {
                            "type": "string",
                            "enum": ["activity", "name", "unread"],
                            "default": "activity"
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
                "name": "search_chats",
                "description": "Search chats by name, phone number, or chat_id. Set include_restricted_metadata=true to also discover unlocked chats you don't have access to yet (metadata only: chat_id, name, kind, access_level; never messages) so you can call request_chat_access.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "minLength": 1 },
                        "include_restricted_metadata": {
                            "type": "boolean",
                            "default": false,
                            "description": "If true, also returns non-locked restricted chats with metadata only so you can request access."
                        },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "request_chat_access",
                "description": "Request read-only or full access to one or more unlocked chats you currently lack access to (up to 20 per call). Shows a floating bulk access-request panel in WhatZap Desktop (or queues in Review Queue / Phone Relay if busy or away). Locked chats cannot be requested.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["requests"],
                    "properties": {
                        "summary": {
                            "type": "string",
                            "maxLength": 300,
                            "description": "Optional short summary explaining why access is requested."
                        },
                        "requests": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 20,
                            "items": {
                                "type": "object",
                                "required": ["requested_level"],
                                "properties": {
                                    "chat_id": { "type": "string", "description": "Exact chat_id (preferred if known)." },
                                    "query": { "type": "string", "description": "Name or phone lookup if chat_id is unknown." },
                                    "requested_level": { "type": "string", "enum": ["read_only", "full"] },
                                    "reason": { "type": "string", "maxLength": 240 }
                                }
                            }
                        }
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
                        },
                        "after_timestamp": {
                            "type": "integer",
                            "description": "Optional lower Unix timestamp bound (inclusive)."
                        },
                        "content_kind": {
                            "type": "string",
                            "enum": ["text", "image", "video", "audio", "document", "sticker", "poll", "location"],
                            "description": "Optional filter to return only messages of this content kind."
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
                "description": "Search message text, captions, filenames, or all messages from/involving a phone number across all allowed chats, or within one chat_id. At least one of query, phone, sender_id, date range, or has_media is required. Supports cursor pagination. Locked and blocked chats are automatically excluded.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "minLength": 1 },
                        "phone": { "type": "string", "description": "Phone number to find messages sent by, in the direct chat with, mentioning, or containing that number." },
                        "chat_id": { "type": "string" },
                        "from_timestamp": { "type": "integer", "description": "Optional minimum Unix timestamp (inclusive)." },
                        "until_timestamp": { "type": "integer", "description": "Optional maximum Unix timestamp (inclusive)." },
                        "sender_id": { "type": "string", "description": "Optional exact sender JID filter." },
                        "has_media": { "type": "boolean", "description": "Optional filter to require or exclude media attachments." },
                        "cursor": { "type": "string", "description": "Opaque cursor returned by a previous search_messages call." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 25 }
                    }
                }
            },
            {
                "name": "list_contacts",
                "description": "List or search WhatsApp contacts from the local archive with access_level metadata. Use scope='all' (default) to list all unlocked contacts (directory metadata only) or scope='allowed' for contacts with active chat access.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["all", "allowed"],
                            "default": "all"
                        },
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 300, "default": 50 }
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
                "name": "list_labels",
                "description": "List local WhatsApp chat labels along with how many allowed chats carry each label.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": { "type": "object", "properties": {} }
            },
            {
                "name": "list_starred_messages",
                "description": "List starred messages across allowed chats (or within one chat_id).",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "chat_id": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "list_pinned_messages",
                "description": "List currently active pinned messages in an allowed chat.",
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
                "name": "list_drafts",
                "description": "List unsent composer drafts across allowed chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "save_draft",
                "description": "Save a draft message into a chat's composer without sending it. Requires Full access on the target chat and write permission on the agent.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "text"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 4096 }
                    }
                }
            },
            {
                "name": "get_chat_media_links",
                "description": "List shared photos/videos, documents, and extracted web links in an allowed chat.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "kind": {
                            "type": "string",
                            "enum": ["all", "media", "docs", "links"],
                            "default": "all"
                        },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "get_poll_results",
                "description": "Get structured poll question, options, and vote counts for a poll message in an allowed chat.",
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
                "name": "list_calls",
                "description": "List call history entries filtered to allowed chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "chat_id": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            },
            {
                "name": "get_group_participants",
                "description": "List a group's members sorted by role (owner, admin, member) with resolved display names.",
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
                "description": "Send a WhatsApp text message, optionally replying in this chat or privately to a group message sender's direct chat with reply_to_chat_id. With attachments use send_media or send_batch. Subject to per-chat access controls and inline approval/countdown.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "text"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 4096 },
                        "reply_to_message_id": {
                            "type": "string",
                            "description": "Optional WhatsApp message_id to quote/reply to."
                        },
                        "reply_to_chat_id": {
                            "type": "string",
                            "description": "Optional source chat_id for a private reply to a group message sender's direct chat."
                        }
                    }
                }
            },
            {
                "name": "send_media",
                "description": "Send one or more local attachments with an optional caption on the first, optionally replying or privately replying. Paths must be absolute local files; previews show paths clearly and nothing uploads before approval and countdown.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "files"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "files": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 20,
                            "items": {
                                "type": "object",
                                "required": ["path"],
                                "properties": {
                                    "path": { "type": "string", "description": "Absolute local file path." },
                                    "as_document": { "type": "boolean", "default": false }
                                }
                            }
                        },
                        "caption": { "type": "string", "maxLength": 4096 },
                        "reply_to_message_id": { "type": "string" },
                        "reply_to_chat_id": { "type": "string" },
                        "view_once": { "type": "boolean", "default": false }
                    }
                }
            },
            {
                "name": "forward_messages",
                "description": "Forward one or more messages from a source chat to one or more destination chats, respecting WhatsApp forward limits and app settings. Subject to per-chat access controls and approval/countdown.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["from_chat_id", "message_ids", "to_chat_ids"],
                    "properties": {
                        "from_chat_id": { "type": "string" },
                        "message_ids": { "type": "array", "minItems": 1, "maxItems": 50, "items": { "type": "string" } },
                        "to_chat_ids": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "type": "string" } },
                        "strip_forward_tag": { "type": "boolean" }
                    }
                }
            },
            {
                "name": "send_batch",
                "description": "Send an ordered batch of actions to one target chat with a single approval, such as a photo with caption as a reply followed by text or reactions. Paths must be absolute local files.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "actions"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "actions": {
                            "type": "array",
                            "minItems": 1,
                            "maxItems": 20,
                            "items": {
                                "type": "object",
                                "required": ["type"],
                                "properties": {
                                    "type": { "type": "string", "enum": ["send_message", "send_media", "send_reaction"] },
                                    "text": { "type": "string", "maxLength": 4096 },
                                    "files": { "type": "array", "items": { "type": "object", "required": ["path"], "properties": { "path": { "type": "string" }, "as_document": { "type": "boolean" } } } },
                                    "caption": { "type": "string", "maxLength": 4096 },
                                    "view_once": { "type": "boolean" },
                                    "reply_to_message_id": { "type": "string" },
                                    "reply_to_chat_id": { "type": "string" },
                                    "message_id": { "type": "string" },
                                    "emoji": { "type": "string", "maxLength": 16 }
                                }
                            }
                        }
                    }
                }
            },
            {
                "name": "send_reaction",
                "description": "Send or remove an emoji reaction on a message. Pass empty emoji string to remove reaction. Subject to per-chat access controls and inline approval.",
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
    });
    if let Some(arr) = out.get_mut("tools").and_then(Value::as_array_mut) {
        arr.extend(webhook_tool_definitions());
        arr.extend(synced_action_tool_definitions());
    }
    out
}

/// Delay & combine properties shared by `register_webhook` and `update_webhook`
/// (merged in afterwards: `json!` would exceed its recursion limit).
fn webhook_delay_properties() -> Value {
    json!({
        "aggregate_enabled": { "type": "boolean", "description": "Hold the first incoming message of a chat and combine everything that arrives until the delay ends into ONE message.received event (default false = deliver directly)" },
        "aggregate_delay_secs": { "type": "integer", "minimum": 5, "maximum": 3600, "description": "Seconds to wait, counted from the first message of the chat (default 300)" },
        "typing_extend_enabled": { "type": "boolean", "description": "When the countdown ends while the contact is still typing, wait longer (default true)" },
        "typing_extend_secs": { "type": "integer", "minimum": 5, "maximum": 600, "description": "Seconds added each time the contact is still typing at the end of the countdown (default 60, 10 minutes at most in total)" }
    })
}

fn synced_action_tool_definitions() -> Vec<Value> {
    vec![
        json!({
                "name": "delete_draft",
                "description": "Clear an unsent composer draft in a chat. Requires Full access on the target chat and write permission on the agent.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id"],
                    "properties": {
                        "chat_id": { "type": "string" }
                    }
                }
            }),
        json!({
                "name": "list_scheduled_messages",
                "description": "List outgoing WhatsApp-native scheduled messages (synced between mobile and PC), optionally filtered by chat_id, excluding locked and blocked chats.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "chat_id": { "type": "string" }
                    }
                }
            }),
        json!({
                "name": "schedule_message",
                "description": "Schedule a WhatsApp text message for future delivery (synced with mobile via WhatsApp native scheduled messages, or local fallback). Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "text", "send_at"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 4096 },
                        "send_at": { "type": "integer", "description": "Future Unix timestamp in seconds." },
                        "allow_local_fallback": { "type": "boolean", "default": true }
                    }
                }
            }),
        json!({
                "name": "cancel_scheduled_message",
                "description": "Cancel an outgoing scheduled message on WhatsApp servers and sync cancellation to mobile. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "reveal_key_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "reveal_key_id": { "type": "string" }
                    }
                }
            }),
        json!({
                "name": "edit_message",
                "description": "Edit an already-sent outgoing text message in a chat. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "text"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 4096 }
                    }
                }
            }),
        json!({
                "name": "delete_message",
                "description": "Delete a message either 'for_me' or 'for_everyone'. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "scope"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "scope": { "type": "string", "enum": ["for_me", "for_everyone"] }
                    }
                }
            }),
        json!({
                "name": "forward_message",
                "description": "Forward a message from one allowed chat to another Full-access chat. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["from_chat_id", "message_id", "to_chat_id"],
                    "properties": {
                        "from_chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "to_chat_id": { "type": "string" }
                    }
                }
            }),
        json!({
                "name": "star_message",
                "description": "Star or unstar a message in an allowed chat. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "starred"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "starred": { "type": "boolean" }
                    }
                }
            }),
        json!({
                "name": "pin_message",
                "description": "Pin or unpin a message inside a chat. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "pinned"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "pinned": { "type": "boolean" }
                    }
                }
            }),
        json!({
                "name": "send_poll",
                "description": "Create and send a WhatsApp poll in a chat (2 to 12 options). Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "question", "options"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "question": { "type": "string", "minLength": 1, "maxLength": 255 },
                        "options": {
                            "type": "array",
                            "minItems": 2,
                            "maxItems": 12,
                            "items": { "type": "string", "minLength": 1, "maxLength": 100 }
                        },
                        "allow_multiple": { "type": "boolean", "default": false }
                    }
                }
            }),
        json!({
                "name": "vote_poll",
                "description": "Vote on a poll message using zero-based option indices. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id", "message_id", "option_indices"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "message_id": { "type": "string" },
                        "option_indices": {
                            "type": "array",
                            "items": { "type": "integer", "minimum": 0 }
                        }
                    }
                }
            }),
        json!({
                "name": "set_chat_state",
                "description": "Update chat pin, archive, favorite, or mute state (synced with phone). Pass muted_until=null to unmute, 0 for indefinite mute, or Unix timestamp. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["chat_id"],
                    "properties": {
                        "chat_id": { "type": "string" },
                        "pinned": { "type": "boolean" },
                        "archived": { "type": "boolean" },
                        "favorite": { "type": "boolean" },
                        "muted_until": { "type": ["integer", "null"] }
                    }
                }
            }),
        json!({
                "name": "list_statuses",
                "description": "List active WhatsApp Status updates from allowed contacts (and optionally your own), excluding locked and blocked contacts.",
                "annotations": { "readOnlyHint": true, "openWorldHint": false },
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "sender_id": { "type": "string" },
                        "include_own": { "type": "boolean", "default": true },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 30 }
                    }
                }
            }),
        json!({
                "name": "publish_text_status",
                "description": "Publish a text Status update to WhatsApp. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "minLength": 1, "maxLength": 700 },
                        "background_argb": { "type": "integer" }
                    }
                }
            }),
        json!({
                "name": "like_status",
                "description": "Like or unlike a contact's WhatsApp Status update. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["status_id", "sender_id"],
                    "properties": {
                        "status_id": { "type": "string" },
                        "sender_id": { "type": "string" },
                        "like": { "type": "boolean", "default": true }
                    }
                }
            }),
        json!({
                "name": "delete_status",
                "description": "Delete one of your own published WhatsApp Status updates. Subject to user approval popup.",
                "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
                "inputSchema": {
                    "type": "object",
                    "required": ["status_id"],
                    "properties": {
                        "status_id": { "type": "string" }
                    }
                }
            }),
    ]
}

fn webhook_tool_definitions() -> Vec<Value> {
    let mut tools = webhook_tool_definitions_base();
    let extra = webhook_delay_properties();
    for tool in &mut tools {
        let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
        if !matches!(name, "register_webhook" | "update_webhook") {
            continue;
        }
        if let (Some(props), Some(extra)) = (
            tool.pointer_mut("/inputSchema/properties")
                .and_then(Value::as_object_mut),
            extra.as_object(),
        ) {
            props.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    tools
}

fn webhook_tool_definitions_base() -> Vec<Value> {
    vec![
        json!({
            "name": "list_webhooks",
            "description": "List outbound webhooks owned by or linked to this agent, including active event/content/chat filters, auth mode (secrets masked), and delivery diagnostics.",
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "register_webhook",
            "description": "Register a new outbound webhook strictly bound to this agent's account and allowed chat scope. Supports bearer/custom-header auth tokens, wake-compatible payloads, and advanced event/direction/chat/sender/content/media/keyword filters. Returns the generated HMAC signing_secret once.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["name", "url"],
                "properties": {
                    "name": { "type": "string", "minLength": 1, "maxLength": 80 },
                    "url": { "type": "string", "description": "Target HTTP(S) endpoint URL (loopback by default, or https:// when network_mode is 'https_remote')." },
                    "network_mode": { "type": "string", "enum": ["localhost_only", "https_remote"], "default": "localhost_only" },
                    "events": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["message.received", "reaction.received", "mention.received", "message.edited", "message.deleted", "media.downloaded", "message.sent"]
                        },
                        "description": "WhatsApp event types to subscribe to (defaults to message.received, reaction.received, mention.received)."
                    },
                    "payload_mode": { "type": "string", "enum": ["full", "metadata_only"], "default": "full" },
                    "payload_format": { "type": "string", "enum": ["whatzap_standard", "wake_compatible"], "default": "whatzap_standard" },
                    "auth_mode": { "type": "string", "enum": ["none", "bearer_token", "custom_header"], "default": "none" },
                    "auth_token": { "type": "string", "description": "Optional bearer or custom header token sent on every POST." },
                    "auth_header_name": { "type": "string", "description": "Header name when auth_mode is 'custom_header' (e.g. 'X-OpenClaw-Token')." },
                    "custom_headers": { "type": "object", "additionalProperties": { "type": "string" } },
                    "include_direct": { "type": "boolean", "default": true },
                    "include_groups": { "type": "boolean", "default": true },
                    "include_channels": { "type": "boolean", "default": false },
                    "from_me_filter": { "type": "string", "enum": ["all", "incoming_only", "outgoing_only"], "default": "all" },
                    "filter_chat_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional subset of allowed chat IDs to fire for." },
                    "exclude_chat_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional chat IDs to exclude." },
                    "filter_sender_ids": { "type": "array", "items": { "type": "string" }, "description": "Optional sender JIDs filter." },
                    "filter_content_kinds": { "type": "array", "items": { "type": "string" }, "description": "Optional content kinds (e.g. text, image, video, audio, document, sticker)." },
                    "only_with_media": { "type": "boolean", "default": false },
                    "only_with_reply": { "type": "boolean", "default": false },
                    "trigger_prefix": { "type": "string" },
                    "trigger_keywords": { "type": "array", "items": { "type": "string" } },
                    "trigger_keywords_all": { "type": "boolean", "default": false },
                    "case_sensitive": { "type": "boolean", "default": false },
                    "rate_limit_per_min": { "type": "integer", "minimum": 1, "maximum": 300, "default": 60 }
                }
            }
        }),
        json!({
            "name": "update_webhook",
            "description": "Update settings, auth token, events, or advanced filters on a webhook owned by this agent.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["webhook_id"],
                "properties": {
                    "webhook_id": { "type": "string" },
                    "name": { "type": "string" },
                    "url": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "network_mode": { "type": "string", "enum": ["localhost_only", "https_remote"] },
                    "events": { "type": "array", "items": { "type": "string" } },
                    "payload_mode": { "type": "string", "enum": ["full", "metadata_only"] },
                    "payload_format": { "type": "string", "enum": ["whatzap_standard", "wake_compatible"] },
                    "auth_mode": { "type": "string", "enum": ["none", "bearer_token", "custom_header"] },
                    "auth_token": { "type": "string" },
                    "auth_header_name": { "type": "string" },
                    "custom_headers": { "type": "object", "additionalProperties": { "type": "string" } },
                    "include_direct": { "type": "boolean" },
                    "include_groups": { "type": "boolean" },
                    "include_channels": { "type": "boolean" },
                    "from_me_filter": { "type": "string", "enum": ["all", "incoming_only", "outgoing_only"] },
                    "filter_chat_ids": { "type": "array", "items": { "type": "string" } },
                    "exclude_chat_ids": { "type": "array", "items": { "type": "string" } },
                    "filter_sender_ids": { "type": "array", "items": { "type": "string" } },
                    "filter_content_kinds": { "type": "array", "items": { "type": "string" } },
                    "only_with_media": { "type": "boolean" },
                    "only_with_reply": { "type": "boolean" },
                    "trigger_prefix": { "type": "string" },
                    "trigger_keywords": { "type": "array", "items": { "type": "string" } },
                    "trigger_keywords_all": { "type": "boolean" },
                    "case_sensitive": { "type": "boolean" },
                    "rate_limit_per_min": { "type": "integer", "minimum": 1, "maximum": 300 }
                }
            }
        }),
        json!({
            "name": "delete_webhook",
            "description": "Delete an outbound webhook owned by this agent.",
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["webhook_id"],
                "properties": {
                    "webhook_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "test_webhook",
            "description": "Send a live signed webhook.test ping to a webhook owned by or linked to this agent and return delivery status, latency, and error details.",
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true },
            "inputSchema": {
                "type": "object",
                "required": ["webhook_id"],
                "properties": {
                    "webhook_id": { "type": "string" }
                }
            }
        }),
    ]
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
pub fn serialize_message(msg: &Message, is_downloading: bool, expose_local_path: bool) -> Value {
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
