//! Loopback-only MCP Streamable HTTP server (`127.0.0.1:<port>/mcp`).
//!
//! Hardened against DNS rebinding (Host header validation), browser CSRF
//! (Origin rejection), oversized bodies (256 KiB cap), and unauthorized access
//! (constant-time HMAC-SHA256 bearer authentication + per-agent rate limits).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};

use crate::backend::{Command, Waker};
use crate::model::{AccountId, ChatId};

use super::approval::{
    ApprovalDecision, McpWritePreview, PendingWriteApproval, QueueReason, QueuedWriteItem,
    QuotedPreview,
};
use super::audit::{AuditDecision, AuditEntry, AuditLog, AuditSource, format_preview};
use super::auth::{
    AuthFailure, RateBucket, RateLimiter, parse_bearer_header, random_id, verify_bearer_token,
};
use super::config::{ChatAccessLevel, ChatScopeMode, McpAgent, McpConfig, WritePolicy};
use super::policy::{
    WriteDecision, check_account_read, check_chat_read, check_media_download, check_write,
    effective_chat_access,
};
use super::protocol::{
    JsonRpcRequest, JsonRpcResponse, PROTOCOL_VERSION, initialize_result, tool_result_json,
    tools_list,
};
use super::webhooks::unix_now;
use super::{McpDownloadMediaRequest, McpReadRequest, McpWriteRequest};

const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_MESSAGE_TEXT_CHARS: usize = 4096;

/// Shared server context passed to every accepted loopback connection.
pub struct ServerContext {
    pub config: Arc<RwLock<McpConfig>>,
    pub review_queue: Arc<RwLock<Vec<QueuedWriteItem>>>,
    pub popup_active: Arc<AtomicBool>,
    pub app_locked: Arc<AtomicBool>,
    pub audit: Arc<AuditLog>,
    pub rate_limiter: Arc<Mutex<RateLimiter>>,
    pub accounts: Arc<RwLock<HashMap<AccountId, mpsc::UnboundedSender<Command>>>>,
    pub approval_tx: mpsc::UnboundedSender<PendingWriteApproval>,
    pub waker: Waker,
    pub on_config_dirty: Arc<dyn Fn() + Send + Sync>,
    pub on_queue_dirty: Arc<dyn Fn() + Send + Sync>,
    /// Optional explicit pepper override (used in tests so keyring isn't required).
    pub test_pepper: Option<[u8; 32]>,
}

/// RAII guard guaranteeing `popup_active` resets even on cancellation or timeout.
struct PopupSlotGuard<'a>(&'a AtomicBool);

impl Drop for PopupSlotGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Runs the loopback-only HTTP server until `shutdown` signals `true`.
pub async fn serve(
    listener: TcpListener,
    ctx: Arc<ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else {
                    continue;
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let ctx = Arc::clone(&ctx);
                let mut conn_shutdown = shutdown.clone();
                tokio::spawn(async move {
                    let _ = tokio::select! {
                        res = handle_connection(stream, peer, ctx) => res,
                        _ = conn_shutdown.changed() => Ok(()),
                    };
                });
            }
        }
    }
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<ParsedHttpRequest, (u16, &'static str)> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut tmp))
            .await
            .map_err(|_| (408, "Request timeout"))?
            .map_err(|_| (400, "Connection read failed"))?;
        if n == 0 {
            return Err((400, "Empty request"));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err((431, "Request headers too large"));
        }
    };

    let head_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| (400, "Invalid UTF-8"))?;
    let mut lines = head_str.split("\r\n");
    let request_line = lines.next().ok_or((400, "Missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or((400, "Missing method"))?.to_string();
    let raw_target = parts.next().ok_or((400, "Missing path"))?;
    let path = raw_target
        .split('?')
        .next()
        .unwrap_or(raw_target)
        .to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_HTTP_BODY_BYTES {
        return Err((413, "Request body exceeds 256 KiB limit"));
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(tmp.len());
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut tmp[..to_read]))
            .await
            .map_err(|_| (408, "Body read timeout"))?
            .map_err(|_| (400, "Connection closed mid-body"))?;
        if n == 0 {
            return Err((400, "Incomplete body"));
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);

    Ok(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn is_valid_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("[::1]") {
        return rest.is_empty() || rest.starts_with(':');
    }
    let host_only = trimmed.split(':').next().unwrap_or("");
    host_only == "127.0.0.1" || host_only.eq_ignore_ascii_case("localhost")
}

async fn write_json_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &Value,
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        bytes.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await
}

async fn write_empty_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    stream.flush().await
}

async fn handle_connection(
    mut stream: TcpStream,
    _peer: SocketAddr,
    ctx: Arc<ServerContext>,
) -> std::io::Result<()> {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err((code, msg)) => {
            return write_json_response(&mut stream, code, msg, &json!({ "error": msg }), &[]).await;
        }
    };

    // DNS-rebinding guard: reject any Host header that is not loopback.
    if let Some(host) = req.headers.get("host")
        && !is_valid_loopback_host(host)
    {
        return write_json_response(
            &mut stream,
            403,
            "Forbidden",
            &json!({ "error": "Host header must be loopback (127.0.0.1 or localhost)" }),
            &[],
        )
        .await;
    }

    // CSRF guard: reject browser cross-origin requests carrying an Origin header.
    if req
        .headers
        .get("origin")
        .is_some_and(|origin| !origin.trim().is_empty())
    {
        return write_json_response(
            &mut stream,
            403,
            "Forbidden",
            &json!({ "error": "Browser Origin requests are forbidden on local MCP endpoint" }),
            &[],
        )
        .await;
    }

    if req.path == "/health" && req.method == "GET" {
        return write_json_response(
            &mut stream,
            200,
            "OK",
            &json!({
                "status": "ok",
                "server": "whatzap-desktop-mcp",
                "protocolVersion": PROTOCOL_VERSION
            }),
            &[],
        )
        .await;
    }

    if req.path != "/mcp" {
        return write_json_response(
            &mut stream,
            404,
            "Not Found",
            &json!({ "error": "Use POST /mcp for MCP JSON-RPC requests" }),
            &[],
        )
        .await;
    }

    // Authenticate Bearer token for every /mcp request.
    let agent = match authenticate_request(&req.headers, &ctx) {
        Ok(agent) => agent,
        Err((status, detail, actor_id, actor_name)) => {
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id,
                actor_name,
                account_id: None,
                action: format!("{} /mcp", req.method),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::AuthFailed,
                detail: Some(detail.clone()),
                preview: None,
                latency_ms: 0,
            });
            return write_json_response(
                &mut stream,
                status,
                "Unauthorized",
                &json!({ "error": detail }),
                &[("WWW-Authenticate", "Bearer realm=\"WhatZap Desktop MCP\"")],
            )
            .await;
        }
    };

    // Update last_used_at asynchronously.
    {
        let now = unix_now();
        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
        if let Some(a) = cfg.agent_mut(&agent.id) {
            a.last_used_at = Some(now);
        }
    }

    match req.method.as_str() {
        "DELETE" => write_empty_response(&mut stream, 204, "No Content").await,
        "GET" => {
            // Minimal SSE keepalive stream for Streamable HTTP clients that open GET /mcp.
            let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n";
            stream.write_all(headers.as_bytes()).await?;
            stream.flush().await?;
            let mut interval = tokio::time::interval(Duration::from_secs(20));
            loop {
                interval.tick().await;
                if stream.write_all(b": keepalive\n\n").await.is_err() {
                    break;
                }
                let _ = stream.flush().await;
            }
            Ok(())
        }
        "POST" => {
            let rpc: JsonRpcRequest = match serde_json::from_slice(&req.body) {
                Ok(parsed) => parsed,
                Err(err) => {
                    let resp = JsonRpcResponse::err(
                        Value::Null,
                        -32700,
                        format!("Parse error: {err}"),
                        None,
                    );
                    return write_json_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        &serde_json::to_value(resp).unwrap_or_default(),
                        &[],
                    )
                    .await;
                }
            };

            if rpc.jsonrpc != "2.0" {
                let resp = JsonRpcResponse::err(
                    rpc.id.unwrap_or(Value::Null),
                    -32600,
                    "Invalid JSON-RPC version; expected \"2.0\"",
                    None,
                );
                return write_json_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    &serde_json::to_value(resp).unwrap_or_default(),
                    &[],
                )
                .await;
            }

            // Notifications carry no `id` and expect 202 Accepted.
            let Some(req_id) = rpc.id.clone() else {
                return write_empty_response(&mut stream, 202, "Accepted").await;
            };

            let response = dispatch_rpc(req_id, &rpc.method, rpc.params, agent, &ctx).await;
            let session_header = [("MCP-Protocol-Version", PROTOCOL_VERSION)];
            write_json_response(
                &mut stream,
                200,
                "OK",
                &serde_json::to_value(response).unwrap_or_default(),
                &session_header,
            )
            .await
        }
        _ => {
            write_json_response(
                &mut stream,
                405,
                "Method Not Allowed",
                &json!({ "error": "Only POST, GET, and DELETE are supported on /mcp" }),
                &[("Allow", "POST, GET, DELETE")],
            )
            .await
        }
    }
}

fn authenticate_request(
    headers: &HashMap<String, String>,
    ctx: &ServerContext,
) -> Result<McpAgent, (u16, String, Option<String>, String)> {
    let Some(auth) = headers.get("authorization") else {
        return Err((
            401,
            "Missing Authorization: Bearer token".into(),
            None,
            "Unknown".into(),
        ));
    };
    let Some(token) = parse_bearer_header(auth) else {
        return Err((
            401,
            "Malformed Authorization header; expected Bearer token".into(),
            None,
            "Unknown".into(),
        ));
    };
    let cfg = ctx.config.read().unwrap_or_else(|p| p.into_inner());
    let now = unix_now();
    let result = match ctx.test_pepper {
        Some(ref pepper) => {
            super::auth::verify_bearer_token_with_pepper(token, &cfg.agents, pepper, now)
        }
        None => verify_bearer_token(token, &cfg.agents, now),
    };
    match result {
        Ok(agent) => Ok(agent.clone()),
        Err(AuthFailure::MissingToken) => {
            Err((401, "Missing bearer token".into(), None, "Unknown".into()))
        }
        Err(AuthFailure::InvalidToken) => {
            Err((401, "Invalid MCP API key".into(), None, "Unknown".into()))
        }
        Err(AuthFailure::AgentDisabled {
            agent_id,
            agent_name,
        }) => Err((
            403,
            "Agent key is disabled".into(),
            Some(agent_id),
            agent_name,
        )),
        Err(AuthFailure::KeyExpired {
            agent_id,
            agent_name,
        }) => Err((
            401,
            "Agent key has expired".into(),
            Some(agent_id),
            agent_name,
        )),
    }
}

async fn dispatch_rpc(
    id: Value,
    method: &str,
    params: Option<Value>,
    agent: McpAgent,
    ctx: &ServerContext,
) -> JsonRpcResponse {
    match method {
        "initialize" => JsonRpcResponse::ok(id, initialize_result()),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => JsonRpcResponse::ok(id, tools_list()),
        "resources/list" => JsonRpcResponse::ok(id, json!({ "resources": [] })),
        "prompts/list" => JsonRpcResponse::ok(id, json!({ "prompts": [] })),
        "tools/call" => {
            let params = params.unwrap_or(Value::Null);
            let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                return JsonRpcResponse::err(id, -32602, "Missing tool name", None);
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let res = handle_tool_call(tool_name, args, agent, ctx).await;
            JsonRpcResponse::ok(id, res)
        }
        _ => JsonRpcResponse::err(id, -32601, format!("Method not found: {method}"), None),
    }
}

async fn handle_tool_call(
    tool_name: &str,
    args: Value,
    agent: McpAgent,
    ctx: &ServerContext,
) -> Value {
    let started = Instant::now();
    let app_locked = ctx.app_locked.load(Ordering::Relaxed);
    let config = ctx.config.read().unwrap_or_else(|p| p.into_inner()).clone();
    let fresh_agent = config.agent(&agent.id).cloned().unwrap_or(agent);

    let sender = {
        let map = ctx.accounts.read().unwrap_or_else(|p| p.into_inner());
        map.get(&fresh_agent.account_id).cloned()
    };
    let Some(backend_tx) = sender else {
        return record_and_error(
            ctx,
            &fresh_agent,
            tool_name,
            None,
            None,
            AuditDecision::Failed,
            "Bound WhatsApp account is not active or connected",
            None,
            started,
        );
    };

    match tool_name {
        "list_chats" | "list_contacts" | "get_unread_summary" => {
            if let Err(denial) = check_account_read(&config, &fresh_agent, app_locked) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    None,
                    None,
                    AuditDecision::BlockedByPolicy,
                    denial.message(),
                    None,
                    started,
                );
            }
            if !check_rate(ctx, RateBucket::AgentRead(fresh_agent.id.clone()), fresh_agent.rate_limit.read_per_min) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    None,
                    None,
                    AuditDecision::RateLimited,
                    "Read rate limit exceeded for this agent",
                    None,
                    started,
                );
            }

            let (blocked_chats, allowed_only, read_only_chats) =
                compute_chat_sets(&config, &fresh_agent);

            let request = match tool_name {
                "list_chats" => McpReadRequest::ListChats {
                    filter: args
                        .get("filter")
                        .and_then(Value::as_str)
                        .unwrap_or("all")
                        .to_string(),
                    query: args.get("query").and_then(Value::as_str).map(String::from),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    offset: args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    blocked_chats,
                    allowed_only,
                    read_only_chats,
                },
                "list_contacts" => McpReadRequest::ListContacts {
                    query: args.get("query").and_then(Value::as_str).map(String::from),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(50)
                        .clamp(1, 200) as usize,
                    blocked_chats,
                    allowed_only,
                },
                _ => McpReadRequest::GetUnreadSummary {
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    blocked_chats,
                    allowed_only,
                },
            };

            execute_read(ctx, &backend_tx, &fresh_agent, tool_name, None, None, request, started)
                .await
        }

        "search_messages" => {
            let Some(query) = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|q| !q.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing non-empty 'query'" }), true);
            };
            let chat_id = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);

            if let Some(ref cid) = chat_id {
                let preview_info = resolve_chat_preview(&backend_tx, cid.clone(), None, None).await;
                if let Err(denial) = check_chat_read(
                    &config,
                    &fresh_agent,
                    cid,
                    preview_info.is_locked,
                    app_locked,
                ) {
                    return record_and_error(
                        ctx,
                        &fresh_agent,
                        tool_name,
                        Some(cid.clone()),
                        Some(preview_info.chat_title),
                        AuditDecision::BlockedByPolicy,
                        denial.message(),
                        None,
                        started,
                    );
                }
            } else if let Err(denial) = check_account_read(&config, &fresh_agent, app_locked) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    None,
                    None,
                    AuditDecision::BlockedByPolicy,
                    denial.message(),
                    None,
                    started,
                );
            }

            if !check_rate(ctx, RateBucket::AgentRead(fresh_agent.id.clone()), fresh_agent.rate_limit.read_per_min) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    chat_id,
                    None,
                    AuditDecision::RateLimited,
                    "Read rate limit exceeded for this agent",
                    None,
                    started,
                );
            }

            let (blocked_chats, allowed_only, _) = compute_chat_sets(&config, &fresh_agent);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(25)
                .clamp(1, 100) as usize;
            let request = McpReadRequest::SearchMessages {
                query: query.to_string(),
                chat_id: chat_id.clone(),
                limit,
                blocked_chats,
                allowed_only,
                expose_local_path: fresh_agent.allow_media_download,
            };
            execute_read(ctx, &backend_tx, &fresh_agent, tool_name, chat_id, None, request, started)
                .await
        }

        "get_chat_info" | "get_messages" | "get_message" => {
            let Some(chat_id) = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
            };
            let preview_info = resolve_chat_preview(&backend_tx, chat_id.clone(), None, None).await;
            if let Err(denial) = check_chat_read(
                &config,
                &fresh_agent,
                &chat_id,
                preview_info.is_locked,
                app_locked,
            ) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::BlockedByPolicy,
                    denial.message(),
                    None,
                    started,
                );
            }
            if !check_rate(ctx, RateBucket::AgentRead(fresh_agent.id.clone()), fresh_agent.rate_limit.read_per_min) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::RateLimited,
                    "Read rate limit exceeded for this agent",
                    None,
                    started,
                );
            }

            let level = effective_chat_access(&config, &fresh_agent, &chat_id, preview_info.is_locked);
            let request = match tool_name {
                "get_chat_info" => McpReadRequest::GetChatInfo {
                    chat_id: chat_id.clone(),
                    access_level: level.label().to_lowercase(),
                },
                "get_messages" => McpReadRequest::GetMessages {
                    chat_id: chat_id.clone(),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    before_timestamp: args.get("before_timestamp").and_then(Value::as_i64),
                    expose_local_path: fresh_agent.allow_media_download,
                },
                _ => {
                    let Some(message_id) = args
                        .get("message_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                    else {
                        return tool_result_json(
                            &json!({ "error": "Missing required 'message_id'" }),
                            true,
                        );
                    };
                    McpReadRequest::GetMessage {
                        chat_id: chat_id.clone(),
                        message_id,
                        expose_local_path: fresh_agent.allow_media_download,
                    }
                }
            };

            execute_read(
                ctx,
                &backend_tx,
                &fresh_agent,
                tool_name,
                Some(chat_id),
                Some(preview_info.chat_title),
                request,
                started,
            )
            .await
        }

        "download_media" => {
            let Some(chat_id) = args
                .get("chat_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
            };
            let Some(message_id) = args
                .get("message_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                return tool_result_json(&json!({ "error": "Missing required 'message_id'" }), true);
            };

            let preview_info = resolve_chat_preview(&backend_tx, chat_id.clone(), None, None).await;
            if let Err(denial) = check_media_download(
                &config,
                &fresh_agent,
                &chat_id,
                preview_info.is_locked,
                app_locked,
            ) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::BlockedByPolicy,
                    denial.message(),
                    None,
                    started,
                );
            }
            if !check_rate(
                ctx,
                RateBucket::AgentMedia(fresh_agent.id.clone()),
                fresh_agent.rate_limit.media_per_min,
            ) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::RateLimited,
                    "Media download rate limit exceeded for this agent",
                    None,
                    started,
                );
            }

            let card_index = args
                .get("card_index")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let wait_secs = args
                .get("wait_secs")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 30);

            let (tx, rx) = oneshot::channel();
            if backend_tx
                .send(Command::McpDownloadMedia {
                    request: McpDownloadMediaRequest {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        card_index,
                        wait_secs,
                    },
                    reply: tx,
                })
                .is_err()
            {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::Failed,
                    "Account worker is unavailable",
                    None,
                    started,
                );
            }

            match tokio::time::timeout(Duration::from_secs(wait_secs + 5), rx).await {
                Ok(Ok(Ok(val))) => {
                    let _ = ctx.audit.record(&AuditEntry {
                        id: 0,
                        timestamp: unix_now(),
                        source: AuditSource::Mcp,
                        actor_id: Some(fresh_agent.id.clone()),
                        actor_name: fresh_agent.name.clone(),
                        account_id: Some(fresh_agent.account_id.as_str().to_string()),
                        action: tool_name.into(),
                        chat_id: Some(chat_id),
                        chat_title: Some(preview_info.chat_title),
                        decision: AuditDecision::Allowed,
                        detail: Some(format!("message {message_id}")),
                        preview: None,
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    tool_result_json(&val, false)
                }
                Ok(Ok(Err(err))) => record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::Failed,
                    &err,
                    None,
                    started,
                ),
                _ => record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::TimedOut,
                    "Timed out waiting for media download",
                    None,
                    started,
                ),
            }
        }

        "send_message" | "send_reaction" => {
            handle_write_tool(
                tool_name,
                args,
                &config,
                &fresh_agent,
                app_locked,
                &backend_tx,
                ctx,
                started,
            )
            .await
        }

        _ => tool_result_json(&json!({ "error": format!("Unknown tool: {tool_name}") }), true),
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_write_tool(
    tool_name: &str,
    args: Value,
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
    backend_tx: &mpsc::UnboundedSender<Command>,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    let Some(chat_id) = args
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
    else {
        return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
    };

    let (write_request, reply_to_id, reaction_target_id, raw_preview_text) = match tool_name {
        "send_message" => {
            let Some(text) = args
                .get("text")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing non-empty 'text'" }), true);
            };
            if text.chars().count() > MAX_MESSAGE_TEXT_CHARS {
                return tool_result_json(
                    &json!({ "error": "Message exceeds 4,096 character limit" }),
                    true,
                );
            }
            let reply_to = args
                .get("reply_to_message_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            (
                McpWriteRequest::SendMessage {
                    chat_id: chat_id.clone(),
                    text: text.clone(),
                    reply_to_message_id: reply_to.clone(),
                },
                reply_to,
                None,
                text,
            )
        }
        "send_reaction" => {
            let Some(message_id) = args
                .get("message_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                return tool_result_json(&json!({ "error": "Missing required 'message_id'" }), true);
            };
            let Some(emoji) = args.get("emoji").and_then(Value::as_str).map(String::from) else {
                return tool_result_json(&json!({ "error": "Missing required 'emoji'" }), true);
            };
            if emoji.chars().count() > 16 {
                return tool_result_json(&json!({ "error": "Invalid reaction emoji" }), true);
            }
            let summary = if emoji.is_empty() {
                "Remove reaction".to_string()
            } else {
                format!("React {emoji}")
            };
            (
                McpWriteRequest::SendReaction {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                    emoji,
                },
                None,
                Some(message_id),
                summary,
            )
        }
        _ => unreachable!(),
    };

    let preview_info = resolve_chat_preview(
        backend_tx,
        chat_id.clone(),
        reply_to_id.clone(),
        reaction_target_id.clone(),
    )
    .await;
    let logged_preview = format_preview(Some(&raw_preview_text), config.log_message_previews);

    let decision = check_write(config, agent, &chat_id, preview_info.is_locked, app_locked);
    let audit_decision = match decision {
        WriteDecision::Deny(denial) => {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                Some(chat_id),
                Some(preview_info.chat_title),
                AuditDecision::BlockedByPolicy,
                denial.message(),
                logged_preview,
                started,
            );
        }
        WriteDecision::AutoApprove => {
            if !check_rate(ctx, RateBucket::AgentWrite(agent.id.clone()), agent.rate_limit.write_per_min) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::RateLimited,
                    "Write rate limit exceeded for this agent",
                    logged_preview,
                    started,
                );
            }
            AuditDecision::Allowed
        }
        WriteDecision::NeedsConfirmation => {
            if !check_rate(ctx, RateBucket::AgentWrite(agent.id.clone()), agent.rate_limit.write_per_min) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(chat_id),
                    Some(preview_info.chat_title),
                    AuditDecision::RateLimited,
                    "Write rate limit exceeded for this agent",
                    logged_preview,
                    started,
                );
            }

            let write_preview = match &write_request {
                McpWriteRequest::SendMessage { text, .. } => McpWritePreview::SendMessage {
                    text: text.clone(),
                    reply_to: preview_info.quoted_preview.clone(),
                },
                McpWriteRequest::SendReaction {
                    message_id, emoji, ..
                } => McpWritePreview::SendReaction {
                    message_id: message_id.clone(),
                    emoji: emoji.clone(),
                    target_summary: preview_info.target_message_summary.clone(),
                },
            };

            let enqueue_for_review = |reason: QueueReason| -> Value {
                let queue_id = random_id("rev");
                let item = QueuedWriteItem {
                    id: queue_id.clone(),
                    agent_id: agent.id.clone(),
                    agent_name: agent.name.clone(),
                    agent_prefix: agent.key_prefix.clone(),
                    agent_color_index: agent.avatar_color_index(),
                    account_id: agent.account_id.clone(),
                    chat_id: chat_id.clone(),
                    chat_title: preview_info.chat_title.clone(),
                    preview: write_preview.clone(),
                    reason,
                    queued_at: unix_now(),
                };
                ctx.review_queue
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(0, item);
                (ctx.on_queue_dirty)();
                let _ = ctx.audit.record(&AuditEntry {
                    id: 0,
                    timestamp: unix_now(),
                    source: AuditSource::Mcp,
                    actor_id: Some(agent.id.clone()),
                    actor_name: agent.name.clone(),
                    account_id: Some(agent.account_id.as_str().to_string()),
                    action: tool_name.into(),
                    chat_id: Some(chat_id.clone()),
                    chat_title: Some(preview_info.chat_title.clone()),
                    decision: AuditDecision::QueuedForReview,
                    detail: Some(format!("{} (queue_id: {queue_id})", reason.label())),
                    preview: logged_preview.clone(),
                    latency_ms: started.elapsed().as_millis() as u64,
                });
                let human_note = match reason {
                    QueueReason::PopupTimedOut => {
                        "The desktop approval popup timed out while the user was away, so this request has been moved to the WhatZap Desktop Review Queue. Do NOT resend or retry this request; notify the user it is waiting in their Review Queue to approve, save as draft, or dismiss."
                    }
                    QueueReason::PopupBusy => {
                        "Another write approval popup is already open in WhatZap Desktop, so this request was added to the user's Review Queue (only one popup is shown at a time). Do NOT resend this request; notify the user it is waiting in their Review Queue."
                    }
                    QueueReason::DeferredByUser => {
                        "The user moved this request to the WhatZap Desktop Review Queue to inspect later. Do NOT resend this request; notify the user it is saved in their Review Queue."
                    }
                };
                tool_result_json(
                    &json!({
                        "status": "queued_for_review",
                        "queue_id": queue_id,
                        "reason": reason.wire_code(),
                        "chat_id": chat_id,
                        "chat_title": preview_info.chat_title,
                        "do_not_resend": true,
                        "message": human_note,
                    }),
                    false,
                )
            };

            // Strictly allow at most ONE live approval popup on screen at a time.
            if ctx
                .popup_active
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return enqueue_for_review(QueueReason::PopupBusy);
            }
            let _popup_guard = PopupSlotGuard(&ctx.popup_active);

            let timeout = Duration::from_secs(config.approval_timeout_secs.clamp(15, 300));
            let (resp_tx, resp_rx) = oneshot::channel();
            let pending = PendingWriteApproval {
                request_id: random_id("req"),
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                agent_prefix: agent.key_prefix.clone(),
                agent_color_index: agent.avatar_color_index(),
                account_id: agent.account_id.clone(),
                chat_id: chat_id.clone(),
                chat_title: preview_info.chat_title.clone(),
                preview: write_preview.clone(),
                created_at: Instant::now(),
                timeout,
                responder: Some(resp_tx),
            };
            if ctx.approval_tx.send(pending).is_err() {
                return enqueue_for_review(QueueReason::PopupBusy);
            }
            ctx.waker.wake();

            match tokio::time::timeout(timeout + Duration::from_secs(2), resp_rx).await {
                Ok(Ok(ApprovalDecision::AllowOnce)) => AuditDecision::ApprovedOnce,
                Ok(Ok(ApprovalDecision::AllowAlwaysForChat)) => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.auto_approved_chats.insert(chat_id.clone());
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysChat
                }
                Ok(Ok(ApprovalDecision::AllowAlwaysForAgent)) => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.write_policy = WritePolicy::AllowAlways;
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysAgent
                }
                Ok(Ok(ApprovalDecision::SaveAsDraft)) => {
                    if let McpWriteRequest::SendMessage { ref text, .. } = write_request {
                        let _ = backend_tx.send(Command::SaveDraft {
                            chat: chat_id.clone(),
                            text: text.clone(),
                        });
                    }
                    let _ = ctx.audit.record(&AuditEntry {
                        id: 0,
                        timestamp: unix_now(),
                        source: AuditSource::Mcp,
                        actor_id: Some(agent.id.clone()),
                        actor_name: agent.name.clone(),
                        account_id: Some(agent.account_id.as_str().to_string()),
                        action: tool_name.into(),
                        chat_id: Some(chat_id.clone()),
                        chat_title: Some(preview_info.chat_title.clone()),
                        decision: AuditDecision::SavedAsDraft,
                        detail: Some("Saved into chat composer draft".into()),
                        preview: logged_preview,
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    return tool_result_json(
                        &json!({
                            "status": "saved_as_draft",
                            "chat_id": chat_id,
                            "chat_title": preview_info.chat_title,
                            "do_not_resend": true,
                            "message": "The user saved your message as a draft in the chat composer inside WhatZap Desktop to edit or send manually. Do NOT resend this message.",
                        }),
                        false,
                    );
                }
                Ok(Ok(ApprovalDecision::MoveToQueue)) => {
                    return enqueue_for_review(QueueReason::DeferredByUser);
                }
                Ok(Ok(ApprovalDecision::TimedOutToQueue)) | Err(_) => {
                    return enqueue_for_review(QueueReason::PopupTimedOut);
                }
                Ok(Ok(ApprovalDecision::Deny)) | Ok(Err(_)) => {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id),
                        Some(preview_info.chat_title),
                        AuditDecision::DeniedByUser,
                        "User denied this write request",
                        logged_preview,
                        started,
                    );
                }
            }
        }
    };

    // Execute the approved write on the target account's backend worker.
    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpWrite {
            request: write_request,
            reply: tx,
        })
        .is_err()
    {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            Some(chat_id),
            Some(preview_info.chat_title),
            AuditDecision::Failed,
            "Account worker is unavailable",
            logged_preview,
            started,
        );
    }

    match tokio::time::timeout(Duration::from_secs(20), rx).await {
        Ok(Ok(Ok(val))) => {
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: Some(chat_id),
                chat_title: Some(preview_info.chat_title),
                decision: audit_decision,
                detail: None,
                preview: logged_preview,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(&val, false)
        }
        Ok(Ok(Err(err))) => record_and_error(
            ctx,
            agent,
            tool_name,
            Some(chat_id),
            Some(preview_info.chat_title),
            AuditDecision::Failed,
            &err,
            logged_preview,
            started,
        ),
        _ => record_and_error(
            ctx,
            agent,
            tool_name,
            Some(chat_id),
            Some(preview_info.chat_title),
            AuditDecision::TimedOut,
            "Timed out waiting for WhatsApp write confirmation",
            logged_preview,
            started,
        ),
    }
}

#[derive(Default)]
struct ResolvedPreview {
    chat_title: String,
    is_locked: bool,
    quoted_preview: Option<QuotedPreview>,
    target_message_summary: Option<String>,
}

async fn resolve_chat_preview(
    backend_tx: &mpsc::UnboundedSender<Command>,
    chat_id: ChatId,
    reply_to_message_id: Option<String>,
    reaction_target_id: Option<String>,
) -> ResolvedPreview {
    let fallback_title = chat_id.clone();
    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpRead {
            request: McpReadRequest::ResolvePreview {
                chat_id,
                reply_to_message_id,
                reaction_target_id,
            },
            reply: tx,
        })
        .is_err()
    {
        return ResolvedPreview {
            chat_title: fallback_title,
            ..Default::default()
        };
    }

    let Ok(Ok(Ok(val))) = tokio::time::timeout(Duration::from_secs(5), rx).await else {
        return ResolvedPreview {
            chat_title: fallback_title,
            ..Default::default()
        };
    };

    let chat_title = val
        .get("chat_title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_title)
        .to_string();
    let is_locked = val
        .get("is_locked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let quoted_preview = val.get("quoted_preview").and_then(|q| {
        if q.is_null() {
            return None;
        }
        Some(QuotedPreview {
            message_id: q.get("message_id")?.as_str()?.to_string(),
            sender_name: q.get("sender_name")?.as_str()?.to_string(),
            summary: q.get("summary")?.as_str()?.to_string(),
        })
    });
    let target_message_summary = val
        .get("target_message_summary")
        .and_then(Value::as_str)
        .map(String::from);

    ResolvedPreview {
        chat_title,
        is_locked,
        quoted_preview,
        target_message_summary,
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_read(
    ctx: &ServerContext,
    backend_tx: &mpsc::UnboundedSender<Command>,
    agent: &McpAgent,
    tool_name: &str,
    chat_id: Option<ChatId>,
    chat_title: Option<String>,
    request: McpReadRequest,
    started: Instant,
) -> Value {
    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpRead { request, reply: tx })
        .is_err()
    {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            chat_id,
            chat_title,
            AuditDecision::Failed,
            "Account worker is unavailable",
            None,
            started,
        );
    }
    match tokio::time::timeout(Duration::from_secs(15), rx).await {
        Ok(Ok(Ok(val))) => {
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id,
                chat_title,
                decision: AuditDecision::Allowed,
                detail: None,
                preview: None,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(&val, false)
        }
        Ok(Ok(Err(err))) => record_and_error(
            ctx,
            agent,
            tool_name,
            chat_id,
            chat_title,
            AuditDecision::Failed,
            &err,
            None,
            started,
        ),
        _ => record_and_error(
            ctx,
            agent,
            tool_name,
            chat_id,
            chat_title,
            AuditDecision::TimedOut,
            "Timed out reading from local archive",
            None,
            started,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn record_and_error(
    ctx: &ServerContext,
    agent: &McpAgent,
    tool_name: &str,
    chat_id: Option<ChatId>,
    chat_title: Option<String>,
    decision: AuditDecision,
    message: &str,
    preview: Option<String>,
    started: Instant,
) -> Value {
    let _ = ctx.audit.record(&AuditEntry {
        id: 0,
        timestamp: unix_now(),
        source: AuditSource::Mcp,
        actor_id: Some(agent.id.clone()),
        actor_name: agent.name.clone(),
        account_id: Some(agent.account_id.as_str().to_string()),
        action: tool_name.into(),
        chat_id,
        chat_title,
        decision,
        detail: Some(message.to_string()),
        preview,
        latency_ms: started.elapsed().as_millis() as u64,
    });
    tool_result_json(&json!({ "error": message, "decision": decision.as_str() }), true)
}

fn check_rate(ctx: &ServerContext, bucket: RateBucket, limit: u32) -> bool {
    let mut limiter = ctx.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
    limiter.allow(bucket, limit)
}

fn compute_chat_sets(
    config: &McpConfig,
    agent: &McpAgent,
) -> (HashSet<ChatId>, Option<HashSet<ChatId>>, HashSet<ChatId>) {
    let mut blocked = HashSet::new();
    let mut read_only = HashSet::new();

    if let Some(global) = config.global_chat_rules.get(agent.account_id.as_str()) {
        for (cid, &level) in global {
            match level {
                ChatAccessLevel::Blocked => {
                    blocked.insert(cid.clone());
                }
                ChatAccessLevel::ReadOnly => {
                    read_only.insert(cid.clone());
                }
                ChatAccessLevel::Full => {}
            }
        }
    }
    for (cid, &level) in &agent.chat_overrides {
        match level {
            ChatAccessLevel::Blocked => {
                blocked.insert(cid.clone());
            }
            ChatAccessLevel::ReadOnly => {
                read_only.insert(cid.clone());
            }
            ChatAccessLevel::Full => {}
        }
    }

    let allowed_only = if agent.chat_scope == ChatScopeMode::AllowlistOnly {
        Some(agent.allowed_chats.clone())
    } else {
        None
    };

    (blocked, allowed_only, read_only)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::auth::generate_agent_key_with_pepper;
    use crate::mcp::config::RateLimitConfig;

    async fn http_post(
        addr: SocketAddr,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        let mut has_host = false;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("host") {
                has_host = true;
            }
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !has_host {
            req.push_str(&format!("Host: 127.0.0.1:{}\r\n", addr.port()));
        }
        req.push_str("\r\n");
        req.push_str(body);
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, resp_body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (status, resp_body.to_string())
    }

    #[tokio::test]
    async fn server_enforces_auth_host_origin_and_write_approval_scoping() {
        let pepper = [11u8; 32];
        let gen_a = generate_agent_key_with_pepper(&pepper).unwrap();
        let gen_b = generate_agent_key_with_pepper(&pepper).unwrap();

        let mut cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        cfg.agents.push(McpAgent {
            id: "ag_a".into(),
            name: "Agent A".into(),
            account_id: AccountId::first(),
            enabled: true,
            key_prefix: gen_a.prefix.clone(),
            key_hmac: gen_a.key_hmac.clone(),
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
        });
        cfg.agents.push(McpAgent {
            id: "ag_b".into(),
            name: "Agent B".into(),
            account_id: AccountId::first(),
            enabled: true,
            key_prefix: gen_b.prefix.clone(),
            key_hmac: gen_b.key_hmac.clone(),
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
        });

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();
        let (approval_tx, mut approval_rx) = mpsc::unbounded_channel::<PendingWriteApproval>();
        let mut accounts = HashMap::new();
        accounts.insert(AccountId::first(), cmd_tx);

        // Mock backend responder.
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    Command::McpRead {
                        request: McpReadRequest::ResolvePreview { chat_id, .. },
                        reply,
                    } => {
                        let _ = reply.send(Ok(json!({
                            "chat_title": format!("Title({chat_id})"),
                            "is_locked": false,
                            "quoted_preview": Value::Null,
                            "target_message_summary": Value::Null
                        })));
                    }
                    Command::McpWrite { reply, .. } => {
                        let _ = reply.send(Ok(json!({ "status": "sent" })));
                    }
                    _ => {}
                }
            }
        });

        let ctx = Arc::new(ServerContext {
            config: Arc::new(RwLock::new(cfg)),
            review_queue: Arc::new(RwLock::new(Vec::new())),
            popup_active: Arc::new(AtomicBool::new(false)),
            app_locked: Arc::new(AtomicBool::new(false)),
            audit: Arc::new(AuditLog::in_memory().unwrap()),
            rate_limiter: Arc::new(Mutex::new(RateLimiter::default())),
            accounts: Arc::new(RwLock::new(accounts)),
            approval_tx,
            waker: Waker::default(),
            on_config_dirty: Arc::new(|| {}),
            on_queue_dirty: Arc::new(|| {}),
            test_pepper: Some(pepper),
        });

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server_ctx = Arc::clone(&ctx);
        tokio::spawn(async move {
            serve(listener, server_ctx, shutdown_rx).await;
        });

        // 1. Missing token -> 401
        let (st, _) = http_post(addr, "/mcp", &[], r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await;
        assert_eq!(st, 401);

        // 2. DNS rebinding bad Host -> 403
        let auth_a = format!("Bearer {}", *gen_a.raw_key);
        let (st, _) = http_post(
            addr,
            "/mcp",
            &[("Host", "evil.example.com"), ("Authorization", &auth_a)],
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )
        .await;
        assert_eq!(st, 403);

        // 3. Browser Origin header -> 403
        let (st, _) = http_post(
            addr,
            "/mcp",
            &[("Origin", "https://evil.example.com"), ("Authorization", &auth_a)],
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )
        .await;
        assert_eq!(st, 403);

        // 4. tools/list contains download_media & get_message, and omits mark_chat_read
        let (st, body) = http_post(
            addr,
            "/mcp",
            &[("Authorization", &auth_a)],
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .await;
        assert_eq!(st, 200);
        assert!(body.contains("download_media"));
        assert!(body.contains("get_message"));
        assert!(!body.contains("mark_chat_read"));

        // 5. send_message triggers approval popup; while it is open, a 2nd write goes
        //    straight into the Review Queue (strictly one popup at a time!).
        let auth_a_owned = auth_a.clone();
        let send_call = tokio::spawn(async move {
            http_post(
                addr,
                "/mcp",
                &[("Authorization", &auth_a_owned)],
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"send_message","arguments":{"chat_id":"123@s.whatsapp.net","text":"Hi!"}}}"#,
            )
            .await
        });
        let mut pending = approval_rx.recv().await.unwrap();
        assert_eq!(pending.agent_id, "ag_a");

        // Concurrent request from Agent B while Agent A's popup is open -> queued_for_review!
        let auth_b = format!("Bearer {}", *gen_b.raw_key);
        let (st_busy, body_busy) = http_post(
            addr,
            "/mcp",
            &[("Authorization", &auth_b)],
            r#"{"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"send_message","arguments":{"chat_id":"123@s.whatsapp.net","text":"Queued while busy"}}}"#,
        )
        .await;
        assert_eq!(st_busy, 200);
        let busy_json: Value = serde_json::from_str(&body_busy).unwrap();
        assert_eq!(busy_json["result"]["isError"], false);
        assert_eq!(
            busy_json["result"]["structuredContent"]["status"],
            "queued_for_review"
        );
        assert_eq!(
            busy_json["result"]["structuredContent"]["reason"],
            "another_approval_open"
        );
        assert_eq!(busy_json["result"]["structuredContent"]["do_not_resend"], true);
        assert_eq!(ctx.review_queue.read().unwrap().len(), 1);

        // Now resolve Agent A's popup with AllowAlwaysForAgent.
        pending.resolve(ApprovalDecision::AllowAlwaysForAgent);
        let (st, body) = send_call.await.unwrap();
        assert_eq!(st, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["isError"], false);
        assert_eq!(parsed["result"]["structuredContent"]["status"], "sent");

        // Agent A's policy is now AllowAlways, while Agent B MUST remain AlwaysAsk.
        {
            let cfg_after = ctx.config.read().unwrap();
            assert_eq!(
                cfg_after.agent("ag_a").unwrap().write_policy,
                WritePolicy::AllowAlways
            );
            assert_eq!(
                cfg_after.agent("ag_b").unwrap().write_policy,
                WritePolicy::AlwaysAsk
            );
        }

        // 6. Agent B triggers popup; popup timeout moves item to Review Queue with do_not_resend.
        let auth_b_owned = auth_b.clone();
        let timeout_call = tokio::spawn(async move {
            http_post(
                addr,
                "/mcp",
                &[("Authorization", &auth_b_owned)],
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"send_message","arguments":{"chat_id":"123@s.whatsapp.net","text":"Away from PC"}}}"#,
            )
            .await
        });
        let mut pending_b = approval_rx.recv().await.unwrap();
        assert_eq!(pending_b.agent_id, "ag_b");
        pending_b.resolve(ApprovalDecision::TimedOutToQueue);
        let (st, body) = timeout_call.await.unwrap();
        assert_eq!(st, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["isError"], false);
        assert_eq!(
            parsed["result"]["structuredContent"]["status"],
            "queued_for_review"
        );
        assert_eq!(
            parsed["result"]["structuredContent"]["reason"],
            "approval_timed_out"
        );
        assert_eq!(ctx.review_queue.read().unwrap().len(), 2);

        // 7. SaveAsDraft returns saved_as_draft without error and tells agent not to resend.
        let auth_b_owned = auth_b.clone();
        let draft_call = tokio::spawn(async move {
            http_post(
                addr,
                "/mcp",
                &[("Authorization", &auth_b_owned)],
                r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"send_message","arguments":{"chat_id":"123@s.whatsapp.net","text":"Save me as draft"}}}"#,
            )
            .await
        });
        let mut pending_draft = approval_rx.recv().await.unwrap();
        pending_draft.resolve(ApprovalDecision::SaveAsDraft);
        let (st, body) = draft_call.await.unwrap();
        assert_eq!(st, 200);
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["result"]["isError"], false);
        assert_eq!(
            parsed["result"]["structuredContent"]["status"],
            "saved_as_draft"
        );
        assert_eq!(parsed["result"]["structuredContent"]["do_not_resend"], true);

        let _ = shutdown_tx.send(true);
    }
}
