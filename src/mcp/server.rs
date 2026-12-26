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
    AccessChatItem, ApprovalDecision, ChatSummary, ForwardMessagePreview, McpBatchPreviewItem,
    McpWritePreview, MediaPreviewItem, PendingWriteApproval, PhoneRelayRef, QueueReason,
    QueuedWriteItem, QuotedPreview,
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
use super::{
    McpBatchAction, McpDownloadMediaRequest, McpMediaFile, McpReadRequest, McpReplyRef,
    McpWriteRequest,
};

const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_MESSAGE_TEXT_CHARS: usize = 4096;

/// Shared server context passed to every accepted loopback connection.
pub struct ServerContext {
    pub config: Arc<RwLock<McpConfig>>,
    pub review_queue: Arc<RwLock<Vec<QueuedWriteItem>>>,
    pub relay_sent_ids: Arc<RwLock<HashSet<String>>>,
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

/// Awaits a live proposal's phase-aware decision while honoring idle timeout and
/// the paused countdown window. A countdown that never resolves is moved to the
/// Review Queue instead of being sent automatically.
async fn await_approval_decision(
    mut signals: mpsc::UnboundedReceiver<super::approval::ApprovalSignal>,
    idle_timeout: Duration,
    countdown_secs: u64,
) -> ApprovalDecision {
    use super::approval::ApprovalSignal;
    let idle_sleep = tokio::time::sleep_until(tokio::time::Instant::now() + idle_timeout);
    tokio::pin!(idle_sleep);
    let countdown_sleep = tokio::time::sleep_until(tokio::time::Instant::now());
    tokio::pin!(countdown_sleep);
    let mut counting_down = false;
    loop {
        tokio::select! {
            biased;
            signal = signals.recv() => match signal {
                Some(ApprovalSignal::Decision(decision)) => return decision,
                Some(ApprovalSignal::CountdownStarted) => {
                    counting_down = true;
                    let wait = Duration::from_secs(countdown_secs.min(super::config::MAX_SEND_COUNTDOWN_SECS))
                        + Duration::from_secs(5);
                    countdown_sleep.as_mut().reset(tokio::time::Instant::now() + wait);
                }
                Some(ApprovalSignal::ReturnedToPending) => {
                    counting_down = false;
                    idle_sleep.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                }
                None => return ApprovalDecision::Deny,
            },
            _ = idle_sleep.as_mut(), if !counting_down => {
                return ApprovalDecision::TimedOutToQueue;
            }
            _ = countdown_sleep.as_mut(), if counting_down => {
                return ApprovalDecision::TimedOutToQueue;
            }
        }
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

async fn read_http_request(
    stream: &mut TcpStream,
) -> Result<ParsedHttpRequest, (u16, &'static str)> {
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
    let head =
        format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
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
            return write_json_response(&mut stream, code, msg, &json!({ "error": msg }), &[])
                .await;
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
    let token: &str = if let Some(auth) = headers.get("authorization") {
        let Some(parsed) = parse_bearer_header(auth) else {
            return Err((
                401,
                "Malformed Authorization header; expected Bearer token".into(),
                None,
                "Unknown".into(),
            ));
        };
        parsed.trim().trim_matches('"')
    } else if let Some(api_key) = headers.get("x-api-key") {
        let trimmed = api_key.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Err((
                401,
                "Empty X-API-Key header".into(),
                None,
                "Unknown".into(),
            ));
        }
        trimmed
    } else {
        return Err((
            401,
            "Missing Authorization: Bearer token (or X-API-Key header)".into(),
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
        "list_chats" | "search_chats" | "list_contacts" | "get_unread_summary" | "list_labels"
        | "list_drafts" => {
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
            if !check_rate(
                ctx,
                RateBucket::AgentRead(fresh_agent.id.clone()),
                fresh_agent.rate_limit.read_per_min,
            ) {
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
                    label_id: args
                        .get("label_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                    include_archived: args
                        .get("include_archived")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    sort: args
                        .get("sort")
                        .and_then(Value::as_str)
                        .unwrap_or("activity")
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
                "search_chats" => {
                    let Some(query) = args
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|q| !q.is_empty())
                    else {
                        return tool_result_json(
                            &json!({ "error": "Missing non-empty 'query'" }),
                            true,
                        );
                    };
                    McpReadRequest::SearchChats {
                        query: query.to_string(),
                        include_restricted_metadata: args
                            .get("include_restricted_metadata")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        limit: args
                            .get("limit")
                            .and_then(Value::as_u64)
                            .unwrap_or(30)
                            .clamp(1, 100) as usize,
                        blocked_chats,
                        allowed_only,
                        read_only_chats,
                    }
                }
                "list_contacts" => McpReadRequest::ListContacts {
                    scope: args
                        .get("scope")
                        .and_then(Value::as_str)
                        .unwrap_or("all")
                        .to_string(),
                    query: args.get("query").and_then(Value::as_str).map(String::from),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(50)
                        .clamp(1, 300) as usize,
                    blocked_chats,
                    allowed_only,
                    read_only_chats,
                },
                "list_labels" => McpReadRequest::ListLabels {
                    blocked_chats,
                    allowed_only,
                },
                "list_drafts" => McpReadRequest::ListDrafts {
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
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

            execute_read(
                ctx,
                &backend_tx,
                &fresh_agent,
                tool_name,
                None,
                None,
                request,
                started,
            )
            .await
        }

        "search_messages" | "list_starred_messages" | "list_calls" => {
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

            if !check_rate(
                ctx,
                RateBucket::AgentRead(fresh_agent.id.clone()),
                fresh_agent.rate_limit.read_per_min,
            ) {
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
            let request = match tool_name {
                "search_messages" => {
                    let query = arg_nonempty(&args, "query");
                    let phone = arg_nonempty(&args, "phone");
                    let sender_id = arg_nonempty(&args, "sender_id");
                    let from_timestamp = args.get("from_timestamp").and_then(Value::as_i64);
                    let until_timestamp = args.get("until_timestamp").and_then(Value::as_i64);
                    let has_media = args.get("has_media").and_then(Value::as_bool);
                    if query.is_none()
                        && phone.is_none()
                        && sender_id.is_none()
                        && from_timestamp.is_none()
                        && until_timestamp.is_none()
                        && has_media.is_none()
                    {
                        return tool_result_json(
                            &json!({ "error": "Provide query, phone, sender_id, date range, or has_media" }),
                            true,
                        );
                    }
                    let cursor = arg_nonempty(&args, "cursor");
                    let (before_timestamp, before_id) = match cursor.as_deref() {
                        None => (None, None),
                        Some(value) => {
                            let Some((timestamp, id)) = value.split_once(':') else {
                                return tool_result_json(
                                    &json!({ "error": "Invalid search cursor" }),
                                    true,
                                );
                            };
                            let Some(timestamp) =
                                timestamp.parse::<i64>().ok().filter(|_| !id.is_empty())
                            else {
                                return tool_result_json(
                                    &json!({ "error": "Invalid search cursor" }),
                                    true,
                                );
                            };
                            (Some(timestamp), Some(id.to_string()))
                        }
                    };
                    McpReadRequest::SearchMessages {
                        query,
                        chat_id: chat_id.clone(),
                        from_timestamp,
                        until_timestamp,
                        sender_id,
                        phone,
                        has_media,
                        limit: args
                            .get("limit")
                            .and_then(Value::as_u64)
                            .unwrap_or(25)
                            .clamp(1, 100) as usize,
                        before_timestamp,
                        before_id,
                        blocked_chats,
                        allowed_only,
                        expose_local_path: fresh_agent.allow_media_download,
                    }
                }
                "list_starred_messages" => McpReadRequest::ListStarredMessages {
                    chat_id: chat_id.clone(),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    blocked_chats,
                    allowed_only,
                    expose_local_path: fresh_agent.allow_media_download,
                },
                _ => McpReadRequest::ListCalls {
                    chat_id: chat_id.clone(),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    blocked_chats,
                    allowed_only,
                },
            };
            execute_read(
                ctx,
                &backend_tx,
                &fresh_agent,
                tool_name,
                chat_id,
                None,
                request,
                started,
            )
            .await
        }

        "get_chat_info"
        | "get_messages"
        | "get_message"
        | "list_pinned_messages"
        | "get_chat_media_links"
        | "get_poll_results"
        | "get_group_participants" => {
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
            if !check_rate(
                ctx,
                RateBucket::AgentRead(fresh_agent.id.clone()),
                fresh_agent.rate_limit.read_per_min,
            ) {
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

            let level =
                effective_chat_access(&config, &fresh_agent, &chat_id, preview_info.is_locked);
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
                    after_timestamp: args.get("after_timestamp").and_then(Value::as_i64),
                    content_kind: args
                        .get("content_kind")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                    expose_local_path: fresh_agent.allow_media_download,
                },
                "list_pinned_messages" => McpReadRequest::ListPinnedMessages {
                    chat_id: chat_id.clone(),
                    expose_local_path: fresh_agent.allow_media_download,
                },
                "get_chat_media_links" => McpReadRequest::GetChatMediaLinks {
                    chat_id: chat_id.clone(),
                    kind: args
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("all")
                        .to_string(),
                    limit: args
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(30)
                        .clamp(1, 100) as usize,
                    expose_local_path: fresh_agent.allow_media_download,
                },
                "get_poll_results" => {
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
                    McpReadRequest::GetPollResults {
                        chat_id: chat_id.clone(),
                        message_id,
                    }
                }
                "get_group_participants" => McpReadRequest::GetGroupParticipants {
                    chat_id: chat_id.clone(),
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

        "request_chat_access" => {
            handle_request_chat_access(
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

        "save_draft" => {
            handle_save_draft(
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

        "delete_draft" => {
            handle_delete_draft(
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

        "list_scheduled_messages" => {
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
            if !check_rate(
                ctx,
                RateBucket::AgentRead(fresh_agent.id.clone()),
                fresh_agent.rate_limit.read_per_min,
            ) {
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
            let request = McpReadRequest::ListScheduledMessages {
                chat_id: chat_id.clone(),
                blocked_chats,
                allowed_only,
            };
            execute_read(ctx, &backend_tx, &fresh_agent, tool_name, chat_id, None, request, started)
                .await
        }

        "list_statuses" => {
            let sender_id = args
                .get("sender_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            if let Some(ref sid) = sender_id {
                let preview_info = resolve_chat_preview(&backend_tx, sid.clone(), None, None).await;
                if let Err(denial) = check_chat_read(
                    &config,
                    &fresh_agent,
                    sid,
                    preview_info.is_locked,
                    app_locked,
                ) {
                    return record_and_error(
                        ctx,
                        &fresh_agent,
                        tool_name,
                        Some(sid.clone()),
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
            if !check_rate(
                ctx,
                RateBucket::AgentRead(fresh_agent.id.clone()),
                fresh_agent.rate_limit.read_per_min,
            ) {
                return record_and_error(
                    ctx,
                    &fresh_agent,
                    tool_name,
                    sender_id,
                    None,
                    AuditDecision::RateLimited,
                    "Read rate limit exceeded for this agent",
                    None,
                    started,
                );
            }
            let (blocked_chats, allowed_only, _) = compute_chat_sets(&config, &fresh_agent);
            let request = McpReadRequest::ListStatuses {
                sender_id: sender_id.clone(),
                include_own: args
                    .get("include_own")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                limit: args
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(30)
                    .clamp(1, 100) as usize,
                blocked_chats,
                allowed_only,
            };
            execute_read(ctx, &backend_tx, &fresh_agent, tool_name, sender_id, None, request, started)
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
                return tool_result_json(
                    &json!({ "error": "Missing required 'message_id'" }),
                    true,
                );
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

        "send_message" | "send_reaction" | "send_media" | "forward_messages" | "send_batch" => {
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
        "schedule_message"
        | "cancel_scheduled_message"
        | "edit_message"
        | "delete_message"
        | "forward_message"
        | "star_message"
        | "pin_message"
        | "send_poll"
        | "vote_poll"
        | "set_chat_state"
        | "publish_text_status"
        | "like_status"
        | "delete_status" => {
            handle_synced_write_tool(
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

        "list_webhooks" | "register_webhook" | "update_webhook" | "delete_webhook"
        | "test_webhook" => {
            handle_webhook_tool(tool_name, args, &fresh_agent, app_locked, ctx, started).await
        }

        _ => tool_result_json(
            &json!({ "error": format!("Unknown tool: {tool_name}") }),
            true,
        ),
    }
}

fn arg_nonempty(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn parse_mcp_reply(args: &Value) -> Result<Option<McpReplyRef>, String> {
    let message_id = arg_nonempty(args, "reply_to_message_id");
    let chat_id = arg_nonempty(args, "reply_to_chat_id");
    if chat_id.is_some() && message_id.is_none() {
        return Err("'reply_to_chat_id' requires 'reply_to_message_id'".into());
    }
    Ok(message_id.map(|message_id| McpReplyRef {
        message_id,
        chat_id,
    }))
}

fn parse_media_files(args: &Value) -> Result<(Vec<McpMediaFile>, Vec<MediaPreviewItem>), String> {
    let raw = args
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing required 'files' array".to_string())?;
    if raw.is_empty() {
        return Err("'files' must contain at least one attachment".into());
    }
    if raw.len() > 20 {
        return Err("A single send_media call supports at most 20 files".into());
    }
    let mut files = Vec::with_capacity(raw.len());
    let mut previews = Vec::with_capacity(raw.len());
    for item in raw {
        let Some(path_text) = item
            .as_str()
            .or_else(|| item.get("path").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err("Each file entry requires a non-empty 'path'".into());
        };
        let as_document = item
            .get("as_document")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let path = std::path::PathBuf::from(path_text);
        if !path.is_absolute() {
            return Err(format!(
                "Attachment path must be absolute: {}",
                path.display()
            ));
        }
        let metadata = std::fs::metadata(&path)
            .map_err(|error| format!("Attachment is not readable ({}): {error}", path.display()))?;
        std::fs::File::open(&path)
            .map_err(|error| format!("Attachment is not readable ({}): {error}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!(
                "Attachment is not a regular file: {}",
                path.display()
            ));
        }
        if metadata.len() > crate::model::WHATSAPP_MAX_DOCUMENT_BYTES {
            return Err(format!(
                "Attachment exceeds WhatsApp's 2 GB limit: {}",
                path.display()
            ));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let mime = mime_guess2::from_path(&path)
            .first_or_octet_stream()
            .to_string();
        files.push(McpMediaFile {
            path: path.clone(),
            as_document,
        });
        previews.push(MediaPreviewItem {
            path: path.display().to_string(),
            name,
            mime,
            size: metadata.len(),
            as_document,
        });
    }
    Ok((files, previews))
}

fn parse_batch_actions(
    args: &Value,
) -> Result<(Vec<McpBatchAction>, Vec<MediaPreviewItem>), String> {
    let raw = args
        .get("actions")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing required 'actions' array".to_string())?;
    if raw.is_empty() {
        return Err("'actions' must contain at least one action".into());
    }
    if raw.len() > 20 {
        return Err("A single send_batch call supports at most 20 actions".into());
    }
    let mut actions = Vec::with_capacity(raw.len());
    for action in raw {
        let kind = action
            .get("type")
            .or_else(|| action.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "send_message" => {
                let Some(text) = arg_nonempty(action, "text") else {
                    return Err(
                        "Each send_batch send_message action requires non-empty 'text'".into(),
                    );
                };
                if text.chars().count() > MAX_MESSAGE_TEXT_CHARS {
                    return Err("A batch message exceeds the 4,096 character limit".into());
                }
                let reply_to = parse_mcp_reply(action)?;
                actions.push(McpBatchAction::SendMessage { text, reply_to });
            }
            "send_media" => {
                let (files, previews) = parse_media_files(action)?;
                let caption = arg_nonempty(action, "caption");
                if let Some(ref text) = caption
                    && text.chars().count() > MAX_MESSAGE_TEXT_CHARS
                {
                    return Err("A batch media caption exceeds the 4,096 character limit".into());
                }
                let reply_to = parse_mcp_reply(action)?;
                let view_once = action
                    .get("view_once")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if view_once
                    && (files.len() != 1
                        || !previews.first().is_some_and(|f| {
                            !f.as_document
                                && (f.mime.starts_with("image/") || f.mime.starts_with("video/"))
                        }))
                {
                    return Err(
                        "'view_once' requires a single image or video file in the batch action"
                            .into(),
                    );
                }
                actions.push(McpBatchAction::SendMedia {
                    files,
                    caption,
                    reply_to,
                    view_once,
                });
            }
            "send_reaction" => {
                let Some(message_id) = arg_nonempty(action, "message_id") else {
                    return Err("Each send_batch send_reaction action requires 'message_id'".into());
                };
                let Some(emoji) = action
                    .get("emoji")
                    .and_then(Value::as_str)
                    .map(String::from)
                else {
                    return Err("Each send_batch send_reaction action requires 'emoji'".into());
                };
                if emoji.chars().count() > 16 {
                    return Err("Invalid reaction emoji".into());
                }
                actions.push(McpBatchAction::SendReaction { message_id, emoji });
            }
            other => {
                return Err(format!(
                    "Unsupported send_batch action type '{other}'; expected send_message, send_media, or send_reaction"
                ));
            }
        }
    }
    Ok((actions, Vec::new()))
}

const MAX_WEBHOOKS_PER_AGENT: usize = 10;

fn parse_webhook_event_wire(raw: &str) -> Option<super::config::WebhookEventKind> {
    use super::config::WebhookEventKind;
    match raw.trim().to_ascii_lowercase().as_str() {
        "message.received" => Some(WebhookEventKind::MessageReceived),
        "reaction.received" => Some(WebhookEventKind::ReactionReceived),
        "mention.received" => Some(WebhookEventKind::MentionReceived),
        "message.edited" => Some(WebhookEventKind::MessageEdited),
        "message.deleted" => Some(WebhookEventKind::MessageDeleted),
        "media.downloaded" => Some(WebhookEventKind::MediaDownloaded),
        "message.sent" => Some(WebhookEventKind::MessageSent),
        _ => None,
    }
}

fn parse_webhook_network_mode(raw: &str) -> Option<super::config::WebhookNetworkMode> {
    use super::config::WebhookNetworkMode;
    match raw.trim().to_ascii_lowercase().as_str() {
        "localhost_only" | "localhost" => Some(WebhookNetworkMode::LocalhostOnly),
        "https_remote" | "remote" | "https" => Some(WebhookNetworkMode::HttpsRemote),
        _ => None,
    }
}

fn parse_webhook_payload_mode(raw: &str) -> Option<super::config::WebhookPayloadMode> {
    use super::config::WebhookPayloadMode;
    match raw.trim().to_ascii_lowercase().as_str() {
        "full" => Some(WebhookPayloadMode::Full),
        "metadata_only" | "metadata" => Some(WebhookPayloadMode::MetadataOnly),
        _ => None,
    }
}

fn parse_webhook_payload_format(raw: &str) -> Option<super::config::WebhookPayloadFormat> {
    use super::config::WebhookPayloadFormat;
    match raw.trim().to_ascii_lowercase().as_str() {
        "whatzap_standard" | "standard" => Some(WebhookPayloadFormat::WhatZapStandard),
        "wake_compatible" | "wake" | "openclaw" => Some(WebhookPayloadFormat::WakeCompatible),
        _ => None,
    }
}

fn parse_webhook_auth_mode(raw: &str) -> Option<super::config::WebhookAuthMode> {
    use super::config::WebhookAuthMode;
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" => Some(WebhookAuthMode::None),
        "bearer_token" | "bearer" => Some(WebhookAuthMode::BearerToken),
        "custom_header" | "header" => Some(WebhookAuthMode::CustomHeader),
        _ => None,
    }
}

fn parse_webhook_direction(raw: &str) -> Option<super::config::WebhookDirectionFilter> {
    use super::config::WebhookDirectionFilter;
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" => Some(WebhookDirectionFilter::All),
        "incoming_only" | "incoming" => Some(WebhookDirectionFilter::IncomingOnly),
        "outgoing_only" | "outgoing" => Some(WebhookDirectionFilter::OutgoingOnly),
        _ => None,
    }
}

fn serialize_webhook_for_agent(wh: &super::config::WebhookConfig, agent_id: &str) -> Value {
    let mut filter_chat_ids: Vec<&String> = wh.filter_chat_ids.iter().collect();
    filter_chat_ids.sort();
    let mut exclude_chat_ids: Vec<&String> = wh.exclude_chat_ids.iter().collect();
    exclude_chat_ids.sort();
    let mut filter_sender_ids: Vec<&String> = wh.filter_sender_ids.iter().collect();
    filter_sender_ids.sort();
    json!({
        "webhook_id": wh.id,
        "name": wh.name,
        "account_id": wh.account_id.as_str(),
        "url": wh.url,
        "enabled": wh.enabled,
        "owned_by_agent": wh.owner_agent_id.as_deref() == Some(agent_id),
        "network_mode": match wh.network_mode {
            super::config::WebhookNetworkMode::LocalhostOnly => "localhost_only",
            super::config::WebhookNetworkMode::HttpsRemote => "https_remote",
        },
        "payload_mode": match wh.payload_mode {
            super::config::WebhookPayloadMode::Full => "full",
            super::config::WebhookPayloadMode::MetadataOnly => "metadata_only",
        },
        "payload_format": wh.payload_format.wire_name(),
        "auth_mode": wh.auth_mode.wire_name(),
        "auth_header_name": if wh.auth_header_name.is_empty() { Value::Null } else { json!(wh.auth_header_name) },
        "auth_token_preview": wh.masked_auth_token(),
        "signing_secret_preview": wh.masked_secret(),
        "custom_header_names": wh.custom_headers.keys().collect::<Vec<_>>(),
        "events": wh.events.iter().map(|e| e.wire_name()).collect::<Vec<_>>(),
        "filters": {
            "include_direct": wh.include_direct,
            "include_groups": wh.include_groups,
            "include_channels": wh.include_channels,
            "from_me_filter": wh.from_me_filter.wire_name(),
            "filter_chat_ids": filter_chat_ids,
            "exclude_chat_ids": exclude_chat_ids,
            "filter_sender_ids": filter_sender_ids,
            "filter_content_kinds": wh.filter_content_kinds.iter().collect::<Vec<_>>(),
            "only_with_media": wh.only_with_media,
            "only_with_reply": wh.only_with_reply,
            "trigger_prefix": wh.trigger_prefix,
            "trigger_keywords": wh.trigger_keywords,
            "trigger_keywords_all": wh.trigger_keywords_all,
            "case_sensitive": wh.case_sensitive,
        },
        "rate_limit_per_min": wh.rate_limit_per_min,
        "delay": {
            "aggregate_enabled": wh.aggregate_enabled,
            "aggregate_delay_secs": wh.aggregate_delay(),
            "typing_extend_enabled": wh.typing_extend_enabled,
            "typing_extend_secs": wh.typing_extend_secs.clamp(
                super::config::WEBHOOK_TYPING_EXTEND_MIN_SECS,
                super::config::WEBHOOK_TYPING_EXTEND_MAX_SECS,
            ),
        },
        "stats": {
            "total_delivered": wh.total_delivered,
            "total_failed": wh.total_failed,
            "consecutive_failures": wh.consecutive_failures,
            "circuit_open": wh.is_circuit_open(unix_now()),
            "last_status": wh.last_status,
            "last_latency_ms": wh.last_latency_ms,
            "last_delivered_at": wh.last_delivered_at,
            "last_error": wh.last_error,
        },
        "created_at": wh.created_at,
    })
}

fn apply_webhook_patch(wh: &mut super::config::WebhookConfig, args: &Value) -> Result<(), String> {
    if let Some(name) = args.get("name").and_then(Value::as_str) {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 80 {
            return Err("Webhook name must be 1..=80 characters".into());
        }
        wh.name = trimmed.to_owned();
    }
    if let Some(enabled) = args.get("enabled").and_then(Value::as_bool) {
        wh.enabled = enabled;
        if enabled {
            wh.consecutive_failures = 0;
            wh.circuit_open_until = None;
        }
    }
    if let Some(raw_net) = args.get("network_mode").and_then(Value::as_str) {
        wh.network_mode = parse_webhook_network_mode(raw_net)
            .ok_or_else(|| format!("Invalid network_mode '{raw_net}'"))?;
    }
    if let Some(url) = args.get("url").and_then(Value::as_str) {
        wh.url = url.trim().to_owned();
    }
    super::webhooks::validate_webhook_url_syntax(&wh.url, wh.network_mode)
        .map_err(|e| e.to_string())?;

    if let Some(events_arr) = args.get("events").and_then(Value::as_array) {
        let mut parsed = std::collections::BTreeSet::new();
        for item in events_arr {
            let Some(s) = item.as_str() else {
                return Err("Every entry in 'events' must be a string".into());
            };
            let ev = parse_webhook_event_wire(s)
                .ok_or_else(|| format!("Unknown webhook event '{s}'"))?;
            parsed.insert(ev);
        }
        if parsed.is_empty() {
            return Err("At least one event must be subscribed".into());
        }
        wh.events = parsed;
    }
    if let Some(raw_pm) = args.get("payload_mode").and_then(Value::as_str) {
        wh.payload_mode = parse_webhook_payload_mode(raw_pm)
            .ok_or_else(|| format!("Invalid payload_mode '{raw_pm}'"))?;
    }
    if let Some(raw_pf) = args.get("payload_format").and_then(Value::as_str) {
        wh.payload_format = parse_webhook_payload_format(raw_pf)
            .ok_or_else(|| format!("Invalid payload_format '{raw_pf}'"))?;
    }
    if let Some(raw_am) = args.get("auth_mode").and_then(Value::as_str) {
        wh.auth_mode = parse_webhook_auth_mode(raw_am)
            .ok_or_else(|| format!("Invalid auth_mode '{raw_am}'"))?;
    }
    if let Some(tok) = args.get("auth_token").and_then(Value::as_str) {
        wh.auth_token = tok.trim().to_owned();
        if wh.auth_mode == super::config::WebhookAuthMode::None && !wh.auth_token.is_empty() {
            wh.auth_mode = super::config::WebhookAuthMode::BearerToken;
        }
    }
    if let Some(hdr) = args.get("auth_header_name").and_then(Value::as_str) {
        wh.auth_header_name = hdr.trim().to_owned();
    }
    if wh.auth_mode == super::config::WebhookAuthMode::CustomHeader {
        if wh.auth_header_name.trim().is_empty() {
            return Err("'auth_header_name' is required when auth_mode is 'custom_header'".into());
        }
        super::webhooks::validate_custom_header(&wh.auth_header_name, &wh.auth_token)
            .map_err(|e| e.to_string())?;
    } else if wh.auth_mode == super::config::WebhookAuthMode::BearerToken
        && !wh.auth_token.is_empty()
    {
        super::webhooks::validate_custom_header("Authorization", &wh.auth_token)
            .map_err(|e| e.to_string())?;
    }
    if let Some(obj) = args.get("custom_headers").and_then(Value::as_object) {
        if obj.len() > 16 {
            return Err("At most 16 custom headers are allowed".into());
        }
        let mut validated = std::collections::BTreeMap::new();
        for (k, v) in obj {
            let Some(val) = v.as_str() else {
                return Err(format!("Custom header '{k}' must have a string value"));
            };
            super::webhooks::validate_custom_header(k, val).map_err(|e| e.to_string())?;
            validated.insert(k.trim().to_owned(), val.trim().to_owned());
        }
        wh.custom_headers = validated;
    }
    if let Some(v) = args.get("include_direct").and_then(Value::as_bool) {
        wh.include_direct = v;
    }
    if let Some(v) = args.get("include_groups").and_then(Value::as_bool) {
        wh.include_groups = v;
    }
    if let Some(v) = args.get("include_channels").and_then(Value::as_bool) {
        wh.include_channels = v;
    }
    if let Some(raw_dir) = args.get("from_me_filter").and_then(Value::as_str) {
        wh.from_me_filter = parse_webhook_direction(raw_dir)
            .ok_or_else(|| format!("Invalid from_me_filter '{raw_dir}'"))?;
    }
    if let Some(arr) = args.get("filter_chat_ids").and_then(Value::as_array) {
        wh.filter_chat_ids = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Some(arr) = args.get("exclude_chat_ids").and_then(Value::as_array) {
        wh.exclude_chat_ids = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Some(arr) = args.get("filter_sender_ids").and_then(Value::as_array) {
        wh.filter_sender_ids = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Some(arr) = args.get("filter_content_kinds").and_then(Value::as_array) {
        wh.filter_content_kinds = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect();
    }
    if let Some(v) = args.get("only_with_media").and_then(Value::as_bool) {
        wh.only_with_media = v;
    }
    if let Some(v) = args.get("only_with_reply").and_then(Value::as_bool) {
        wh.only_with_reply = v;
    }
    if let Some(v) = args.get("trigger_prefix").and_then(Value::as_str) {
        wh.trigger_prefix = v.trim().to_owned();
    }
    if let Some(arr) = args.get("trigger_keywords").and_then(Value::as_array) {
        wh.trigger_keywords = arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Some(v) = args.get("trigger_keywords_all").and_then(Value::as_bool) {
        wh.trigger_keywords_all = v;
    }
    if let Some(v) = args.get("case_sensitive").and_then(Value::as_bool) {
        wh.case_sensitive = v;
    }
    if let Some(v) = args.get("rate_limit_per_min").and_then(Value::as_u64) {
        wh.rate_limit_per_min = (v as u32).clamp(1, 300);
    }
    if let Some(v) = args.get("aggregate_enabled").and_then(Value::as_bool) {
        wh.aggregate_enabled = v;
    }
    if let Some(v) = args.get("aggregate_delay_secs").and_then(Value::as_u64) {
        wh.aggregate_delay_secs = u32::try_from(v).unwrap_or(u32::MAX);
    }
    if let Some(v) = args.get("typing_extend_enabled").and_then(Value::as_bool) {
        wh.typing_extend_enabled = v;
    }
    if let Some(v) = args.get("typing_extend_secs").and_then(Value::as_u64) {
        wh.typing_extend_secs = u32::try_from(v).unwrap_or(u32::MAX);
    }
    wh.clamp_aggregation();
    Ok(())
}

async fn handle_webhook_tool(
    tool_name: &str,
    args: Value,
    agent: &McpAgent,
    app_locked: bool,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    {
        let cfg = ctx.config.read().unwrap_or_else(|p| p.into_inner());
        if let Err(denial) = check_account_read(&cfg, agent, app_locked) {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                None,
                None,
                AuditDecision::BlockedByPolicy,
                denial.message(),
                None,
                started,
            );
        }
    }

    match tool_name {
        "list_webhooks" => {
            let cfg = ctx.config.read().unwrap_or_else(|p| p.into_inner());
            let items: Vec<Value> = cfg
                .webhooks
                .iter()
                .filter(|wh| {
                    wh.owner_agent_id.as_deref() == Some(agent.id.as_str())
                        || matches!(
                            &wh.chat_scope,
                            super::config::WebhookChatScope::LinkedAgent { agent_id }
                                if agent_id == &agent.id
                        )
                })
                .map(|wh| serialize_webhook_for_agent(wh, &agent.id))
                .collect();
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Allowed,
                detail: Some(format!("{} webhook(s)", items.len())),
                preview: None,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(&json!({ "webhooks": items, "count": items.len() }), false)
        }

        "register_webhook" => {
            let Some(name) = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing required 'name'" }), true);
            };
            let Some(url) = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing required 'url'" }), true);
            };

            let signing_secret = match super::auth::generate_webhook_secret() {
                Ok(secret) => (*secret).clone(),
                Err(err) => {
                    return tool_result_json(
                        &json!({ "error": format!("Could not generate signing secret: {err:#}") }),
                        true,
                    );
                }
            };
            let mut wh = super::config::WebhookConfig {
                id: random_id("wh"),
                name: name.to_owned(),
                account_id: agent.account_id.clone(),
                url: url.to_owned(),
                signing_secret: signing_secret.clone(),
                owner_agent_id: Some(agent.id.clone()),
                chat_scope: super::config::WebhookChatScope::LinkedAgent {
                    agent_id: agent.id.clone(),
                },
                created_at: unix_now(),
                ..Default::default()
            };
            if let Err(err) = apply_webhook_patch(&mut wh, &args) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    None,
                    None,
                    AuditDecision::BlockedByPolicy,
                    &err,
                    None,
                    started,
                );
            }

            let summary = serialize_webhook_for_agent(&wh, &agent.id);
            {
                let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                let owned_count = cfg
                    .webhooks
                    .iter()
                    .filter(|w| w.owner_agent_id.as_deref() == Some(agent.id.as_str()))
                    .count();
                if owned_count >= MAX_WEBHOOKS_PER_AGENT {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        None,
                        None,
                        AuditDecision::BlockedByPolicy,
                        &format!(
                            "Agent webhook limit reached (max {MAX_WEBHOOKS_PER_AGENT} per agent)"
                        ),
                        None,
                        started,
                    );
                }
                cfg.webhooks.push(wh.clone());
            }
            (ctx.on_config_dirty)();
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Allowed,
                detail: Some(format!("Registered {} ({})", wh.id, wh.url)),
                preview: None,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(
                &json!({
                    "status": "registered",
                    "webhook": summary,
                    "signing_secret": signing_secret,
                    "note": "Save signing_secret now to verify X-WhatZap-Signature-256 headers; it is only shown once."
                }),
                false,
            )
        }

        "update_webhook" => {
            let Some(webhook_id) = args
                .get("webhook_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing required 'webhook_id'" }), true);
            };
            let updated_summary = {
                let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                let Some(wh) = cfg.webhook_mut(webhook_id) else {
                    return tool_result_json(&json!({ "error": "Webhook not found" }), true);
                };
                if wh.owner_agent_id.as_deref() != Some(agent.id.as_str()) {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        None,
                        None,
                        AuditDecision::BlockedByPolicy,
                        "Only the agent that registered this webhook can modify it via MCP",
                        None,
                        started,
                    );
                }
                let mut candidate = wh.clone();
                if let Err(err) = apply_webhook_patch(&mut candidate, &args) {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        None,
                        None,
                        AuditDecision::BlockedByPolicy,
                        &err,
                        None,
                        started,
                    );
                }
                // Keep agent ownership & scope invariants locked.
                candidate.owner_agent_id = Some(agent.id.clone());
                candidate.account_id = agent.account_id.clone();
                candidate.chat_scope = super::config::WebhookChatScope::LinkedAgent {
                    agent_id: agent.id.clone(),
                };
                *wh = candidate;
                serialize_webhook_for_agent(wh, &agent.id)
            };
            (ctx.on_config_dirty)();
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Allowed,
                detail: Some(format!("Updated {webhook_id}")),
                preview: None,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(&json!({ "status": "updated", "webhook": updated_summary }), false)
        }

        "delete_webhook" => {
            let Some(webhook_id) = args
                .get("webhook_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing required 'webhook_id'" }), true);
            };
            {
                let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                let Some(pos) = cfg.webhooks.iter().position(|w| w.id == webhook_id) else {
                    return tool_result_json(&json!({ "error": "Webhook not found" }), true);
                };
                if cfg.webhooks[pos].owner_agent_id.as_deref() != Some(agent.id.as_str()) {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        None,
                        None,
                        AuditDecision::BlockedByPolicy,
                        "Only the agent that registered this webhook can delete it via MCP",
                        None,
                        started,
                    );
                }
                cfg.webhooks.remove(pos);
            }
            (ctx.on_config_dirty)();
            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Allowed,
                detail: Some(format!("Deleted {webhook_id}")),
                preview: None,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            tool_result_json(&json!({ "status": "deleted", "webhook_id": webhook_id }), false)
        }

        "test_webhook" => {
            let Some(webhook_id) = args
                .get("webhook_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return tool_result_json(&json!({ "error": "Missing required 'webhook_id'" }), true);
            };
            let target_wh = {
                let cfg = ctx.config.read().unwrap_or_else(|p| p.into_inner());
                cfg.webhooks
                    .iter()
                    .find(|w| {
                        w.id == webhook_id
                            && (w.owner_agent_id.as_deref() == Some(agent.id.as_str())
                                || matches!(
                                    &w.chat_scope,
                                    super::config::WebhookChatScope::LinkedAgent { agent_id }
                                        if agent_id == &agent.id
                                ))
                    })
                    .cloned()
            };
            let Some(wh) = target_wh else {
                return tool_result_json(
                    &json!({ "error": "Webhook not found or not accessible to this agent" }),
                    true,
                );
            };
            let outcome = super::webhooks::send_test_event(wh, Arc::clone(&ctx.audit)).await;
            tool_result_json(
                &json!({
                    "webhook_id": outcome.webhook_id,
                    "ok": outcome.ok,
                    "status": outcome.status,
                    "latency_ms": outcome.latency_ms,
                    "message": outcome.message,
                }),
                !outcome.ok,
            )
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
    let chat_id = if tool_name == "forward_messages" {
        arg_nonempty(&args, "from_chat_id").unwrap_or_default()
    } else {
        let Some(chat_id) = arg_nonempty(&args, "chat_id") else {
            return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
        };
        chat_id
    };

    let raw_preview_text: String;

    let request: McpWriteRequest = match tool_name {
        "send_message" => {
            let Some(text) = arg_nonempty(&args, "text") else {
                return tool_result_json(&json!({ "error": "Missing non-empty 'text'" }), true);
            };
            if text.chars().count() > MAX_MESSAGE_TEXT_CHARS {
                return tool_result_json(
                    &json!({ "error": "Message exceeds 4,096 character limit" }),
                    true,
                );
            }
            let reply_to = match parse_mcp_reply(&args) {
                Ok(reply) => reply,
                Err(error) => return tool_result_json(&json!({ "error": error }), true),
            };
            raw_preview_text = text.clone();
            McpWriteRequest::SendMessage {
                chat_id: chat_id.clone(),
                text,
                reply_to,
            }
        }
        "send_reaction" => {
            let Some(message_id) = arg_nonempty(&args, "message_id") else {
                return tool_result_json(
                    &json!({ "error": "Missing required 'message_id'" }),
                    true,
                );
            };
            let Some(emoji) = args.get("emoji").and_then(Value::as_str).map(String::from) else {
                return tool_result_json(&json!({ "error": "Missing required 'emoji'" }), true);
            };
            if emoji.chars().count() > 16 {
                return tool_result_json(&json!({ "error": "Invalid reaction emoji" }), true);
            }
            raw_preview_text = if emoji.is_empty() {
                "Remove reaction".into()
            } else {
                format!("React {emoji}")
            };
            McpWriteRequest::SendReaction {
                chat_id: chat_id.clone(),
                message_id,
                emoji,
            }
        }
        "send_media" => {
            let (files, previews) = match parse_media_files(&args) {
                Ok(value) => value,
                Err(error) => return tool_result_json(&json!({ "error": error }), true),
            };
            let caption = arg_nonempty(&args, "caption");
            if let Some(ref text) = caption
                && text.chars().count() > MAX_MESSAGE_TEXT_CHARS
            {
                return tool_result_json(
                    &json!({ "error": "Caption exceeds 4,096 character limit" }),
                    true,
                );
            }
            let reply_to = match parse_mcp_reply(&args) {
                Ok(reply) => reply,
                Err(error) => return tool_result_json(&json!({ "error": error }), true),
            };
            let view_once = args
                .get("view_once")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if view_once
                && (files.len() != 1
                    || !previews.first().is_some_and(|f| {
                        !f.as_document
                            && (f.mime.starts_with("image/") || f.mime.starts_with("video/"))
                    }))
            {
                return tool_result_json(
                    &json!({ "error": "'view_once' requires a single image or video file" }),
                    true,
                );
            }
            raw_preview_text = caption.clone().unwrap_or_else(|| {
                previews
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            });
            McpWriteRequest::SendMedia {
                chat_id: chat_id.clone(),
                files,
                caption,
                reply_to,
                view_once,
            }
        }
        "forward_messages" => {
            let Some(from_chat_id) = arg_nonempty(&args, "from_chat_id") else {
                return tool_result_json(
                    &json!({ "error": "Missing required 'from_chat_id'" }),
                    true,
                );
            };
            let Some(message_ids) =
                args.get("message_ids")
                    .and_then(Value::as_array)
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect::<Vec<_>>()
                    })
            else {
                return tool_result_json(
                    &json!({ "error": "Missing required 'message_ids' array" }),
                    true,
                );
            };
            if message_ids.is_empty() || message_ids.len() > 50 {
                return tool_result_json(
                    &json!({ "error": "'message_ids' must contain between 1 and 50 ids" }),
                    true,
                );
            }
            let Some(to_chats) = args
                .get("to_chat_ids")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect::<Vec<_>>()
                })
            else {
                return tool_result_json(
                    &json!({ "error": "Missing required 'to_chat_ids' array" }),
                    true,
                );
            };
            if to_chats.is_empty() || to_chats.len() > 20 {
                return tool_result_json(
                    &json!({ "error": "'to_chat_ids' must contain between 1 and 20 chats" }),
                    true,
                );
            }
            let strip_forward_tag = args.get("strip_forward_tag").and_then(Value::as_bool);
            raw_preview_text = format!(
                "Forward {} message(s) to {} chat(s)",
                message_ids.len(),
                to_chats.len()
            );
            McpWriteRequest::ForwardMessages {
                from_chat_id,
                message_ids,
                to_chats,
                strip_forward_tag,
            }
        }
        "send_batch" => {
            let (actions, _) = match parse_batch_actions(&args) {
                Ok(value) => value,
                Err(error) => return tool_result_json(&json!({ "error": error }), true),
            };
            raw_preview_text = format!("{} action(s) in one chat", actions.len());
            McpWriteRequest::SendBatch {
                chat_id: chat_id.clone(),
                actions,
            }
        }
        _ => {
            return tool_result_json(
                &json!({ "error": format!("Unknown write tool: {tool_name}") }),
                true,
            );
        }
    };

    // Build the persisted/display preview while validating targets and replies.
    let preview: McpWritePreview;
    let primary_chat_id: ChatId;
    let primary_title: String;
    let primary_locked;
    let mut combined_decision: Option<WriteDecision> = None;

    match &request {
        McpWriteRequest::SendMessage {
            chat_id,
            text,
            reply_to,
        } => {
            let reply_id = reply_to.as_ref().map(|r| r.message_id.clone());
            let reply_chat = reply_to.as_ref().and_then(|r| r.chat_id.clone());
            let resolved = resolve_chat_preview_with_source(
                backend_tx,
                chat_id.clone(),
                reply_id.clone(),
                reply_chat.clone(),
                None,
            )
            .await;
            if reply_id.is_some() && resolved.quoted_preview.is_none() {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(chat_id.clone()),
                    Some(resolved.chat_title),
                    AuditDecision::Failed,
                    "Cannot reply: the quoted message was not found in the source chat",
                    format_preview(Some(text), config.log_message_previews),
                    started,
                );
            }
            if let Some(source) = reply_chat.as_deref().filter(|source| source != chat_id) {
                if !resolved.private_reply_valid {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id.clone()),
                        Some(resolved.chat_title),
                        AuditDecision::BlockedByPolicy,
                        "Private reply target must be the direct chat of the group message's sender",
                        format_preview(Some(text), config.log_message_previews),
                        started,
                    );
                }
                if let Err(denial) =
                    check_chat_read(config, agent, source, resolved.source_is_locked, app_locked)
                {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id.clone()),
                        Some(resolved.chat_title),
                        AuditDecision::BlockedByPolicy,
                        denial.message(),
                        format_preview(Some(text), config.log_message_previews),
                        started,
                    );
                }
            }
            preview = McpWritePreview::SendMessage {
                text: text.clone(),
                reply_to: resolved.quoted_preview.clone(),
            };
            primary_chat_id = chat_id.clone();
            primary_title = resolved.chat_title;
            primary_locked = resolved.is_locked;
        }
        McpWriteRequest::SendMedia {
            chat_id,
            files,
            caption,
            reply_to,
            view_once,
        } => {
            let reply_id = reply_to.as_ref().map(|r| r.message_id.clone());
            let reply_chat = reply_to.as_ref().and_then(|r| r.chat_id.clone());
            let resolved = resolve_chat_preview_with_source(
                backend_tx,
                chat_id.clone(),
                reply_id.clone(),
                reply_chat.clone(),
                None,
            )
            .await;
            if reply_id.is_some() && resolved.quoted_preview.is_none() {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(chat_id.clone()),
                    Some(resolved.chat_title),
                    AuditDecision::Failed,
                    "Cannot reply: the quoted message was not found in the source chat",
                    None,
                    started,
                );
            }
            if let Some(source) = reply_chat.as_deref().filter(|source| source != chat_id) {
                if !resolved.private_reply_valid {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id.clone()),
                        Some(resolved.chat_title),
                        AuditDecision::BlockedByPolicy,
                        "Private reply target must be the direct chat of the group message's sender",
                        None,
                        started,
                    );
                }
                if let Err(denial) =
                    check_chat_read(config, agent, source, resolved.source_is_locked, app_locked)
                {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id.clone()),
                        Some(resolved.chat_title),
                        AuditDecision::BlockedByPolicy,
                        denial.message(),
                        None,
                        started,
                    );
                }
            }
            let previews = match parse_media_files(&json!({
                "files": files.iter().map(|f| json!({
                    "path": f.path,
                    "as_document": f.as_document,
                })).collect::<Vec<_>>()
            })) {
                Ok((_, previews)) => previews,
                Err(error) => {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(chat_id.clone()),
                        Some(resolved.chat_title),
                        AuditDecision::Failed,
                        &error,
                        None,
                        started,
                    );
                }
            };
            preview = McpWritePreview::SendMedia {
                files: previews,
                caption: caption.clone(),
                reply_to: resolved.quoted_preview.clone(),
                view_once: *view_once,
            };
            primary_chat_id = chat_id.clone();
            primary_title = resolved.chat_title;
            primary_locked = resolved.is_locked;
        }
        McpWriteRequest::SendReaction {
            chat_id,
            message_id,
            emoji,
        } => {
            let resolved =
                resolve_chat_preview(backend_tx, chat_id.clone(), None, Some(message_id.clone()))
                    .await;
            if resolved.target_message_exists == Some(false) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(chat_id.clone()),
                    Some(resolved.chat_title),
                    AuditDecision::Failed,
                    &format!("Cannot react: message {message_id} was not found in this chat"),
                    None,
                    started,
                );
            }
            preview = McpWritePreview::SendReaction {
                message_id: message_id.clone(),
                emoji: emoji.clone(),
                target_summary: resolved.target_message_summary.clone(),
            };
            primary_chat_id = chat_id.clone();
            primary_title = resolved.chat_title;
            primary_locked = resolved.is_locked;
        }
        McpWriteRequest::ForwardMessages {
            from_chat_id,
            message_ids,
            to_chats,
            strip_forward_tag,
        } => {
            let source = resolve_chat_preview(backend_tx, from_chat_id.clone(), None, None).await;
            if let Err(denial) =
                check_chat_read(config, agent, from_chat_id, source.is_locked, app_locked)
            {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(from_chat_id.clone()),
                    Some(source.chat_title),
                    AuditDecision::BlockedByPolicy,
                    denial.message(),
                    None,
                    started,
                );
            }
            let mut messages = Vec::with_capacity(message_ids.len());
            for message_id in message_ids {
                let lookup = resolve_chat_preview(
                    backend_tx,
                    from_chat_id.clone(),
                    Some(message_id.clone()),
                    None,
                )
                .await;
                let timestamp = lookup.quoted_timestamp.unwrap_or(0);
                let forwardable = lookup.quoted_forwardable;
                let Some(quoted) = lookup.quoted_preview else {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(from_chat_id.clone()),
                        Some(source.chat_title.clone()),
                        AuditDecision::Failed,
                        &format!(
                            "Cannot forward: message {message_id} was not found in the source chat"
                        ),
                        None,
                        started,
                    );
                };
                if forwardable == Some(false) {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(from_chat_id.clone()),
                        Some(source.chat_title.clone()),
                        AuditDecision::Failed,
                        "This message cannot be forwarded",
                        None,
                        started,
                    );
                }
                messages.push(ForwardMessagePreview {
                    chat_id: from_chat_id.clone(),
                    message_id: message_id.clone(),
                    sender_name: quoted.sender_name,
                    summary: quoted.summary,
                    timestamp,
                });
            }
            if let Some(limit) =
                resolve_forward_limit(backend_tx, from_chat_id.clone(), message_ids.clone()).await
                && to_chats.len() > limit
            {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(from_chat_id.clone()),
                    Some(source.chat_title),
                    AuditDecision::BlockedByPolicy,
                    &format!("Messages can be forwarded to at most {limit} chat(s)"),
                    None,
                    started,
                );
            }
            let mut destinations = Vec::with_capacity(to_chats.len());
            let mut all_auto = true;
            let mut first_chat = String::new();
            let mut first_title = String::new();
            let mut first_locked = false;
            for target in to_chats {
                let resolved = resolve_chat_preview(backend_tx, target.clone(), None, None).await;
                match check_write(config, agent, target, resolved.is_locked, app_locked) {
                    WriteDecision::Deny(denial) => {
                        return record_and_error(
                            ctx,
                            agent,
                            tool_name,
                            Some(target.clone()),
                            Some(resolved.chat_title),
                            AuditDecision::BlockedByPolicy,
                            denial.message(),
                            None,
                            started,
                        );
                    }
                    WriteDecision::AutoApprove => {}
                    WriteDecision::NeedsConfirmation => all_auto = false,
                }
                if first_chat.is_empty() {
                    first_chat = target.clone();
                    first_title = resolved.chat_title.clone();
                    first_locked = resolved.is_locked;
                }
                destinations.push(ChatSummary {
                    chat_id: target.clone(),
                    title: resolved.chat_title,
                });
            }
            primary_chat_id = first_chat;
            primary_title = first_title;
            primary_locked = first_locked;
            combined_decision = Some(if all_auto {
                WriteDecision::AutoApprove
            } else {
                WriteDecision::NeedsConfirmation
            });
            preview = McpWritePreview::ForwardMessages {
                from_chat_id: from_chat_id.clone(),
                from_chat_title: source.chat_title,
                messages,
                to_chats: destinations,
                strip_forward_tag: *strip_forward_tag,
            };
        }
        McpWriteRequest::SendBatch { chat_id, actions } => {
            let resolved = resolve_chat_preview(backend_tx, chat_id.clone(), None, None).await;
            let mut preview_actions = Vec::with_capacity(actions.len());
            for action in actions {
                match action {
                    McpBatchAction::SendMessage { text, reply_to } => {
                        let reply_id = reply_to.as_ref().map(|r| r.message_id.clone());
                        let reply_chat = reply_to.as_ref().and_then(|r| r.chat_id.clone());
                        let quote = if reply_id.is_some() {
                            let q = resolve_chat_preview_with_source(
                                backend_tx,
                                chat_id.clone(),
                                reply_id.clone(),
                                reply_chat.clone(),
                                None,
                            )
                            .await;
                            if q.quoted_preview.is_none() {
                                return record_and_error(
                                    ctx,
                                    agent,
                                    tool_name,
                                    Some(chat_id.clone()),
                                    Some(resolved.chat_title.clone()),
                                    AuditDecision::Failed,
                                    "Cannot reply: the quoted message was not found in the source chat",
                                    None,
                                    started,
                                );
                            }
                            if let Some(source) =
                                reply_chat.as_deref().filter(|source| source != chat_id)
                            {
                                if !q.private_reply_valid {
                                    return record_and_error(
                                        ctx,
                                        agent,
                                        tool_name,
                                        Some(chat_id.clone()),
                                        Some(resolved.chat_title.clone()),
                                        AuditDecision::BlockedByPolicy,
                                        "Private reply target must be the direct chat of the group message's sender",
                                        None,
                                        started,
                                    );
                                }
                                if let Err(denial) = check_chat_read(
                                    config,
                                    agent,
                                    source,
                                    q.source_is_locked,
                                    app_locked,
                                ) {
                                    return record_and_error(
                                        ctx,
                                        agent,
                                        tool_name,
                                        Some(chat_id.clone()),
                                        Some(resolved.chat_title.clone()),
                                        AuditDecision::BlockedByPolicy,
                                        denial.message(),
                                        None,
                                        started,
                                    );
                                }
                            }
                            q.quoted_preview
                        } else {
                            None
                        };
                        preview_actions.push(McpBatchPreviewItem::SendMessage {
                            text: text.clone(),
                            reply_to: quote,
                        });
                    }
                    McpBatchAction::SendMedia {
                        files,
                        caption,
                        reply_to,
                        view_once,
                    } => {
                        let reply_id = reply_to.as_ref().map(|r| r.message_id.clone());
                        let reply_chat = reply_to.as_ref().and_then(|r| r.chat_id.clone());
                        let quote = if reply_id.is_some() {
                            let q = resolve_chat_preview_with_source(
                                backend_tx,
                                chat_id.clone(),
                                reply_id.clone(),
                                reply_chat.clone(),
                                None,
                            )
                            .await;
                            if q.quoted_preview.is_none() {
                                return record_and_error(
                                    ctx,
                                    agent,
                                    tool_name,
                                    Some(chat_id.clone()),
                                    Some(resolved.chat_title.clone()),
                                    AuditDecision::Failed,
                                    "Cannot reply: the quoted message was not found in the source chat",
                                    None,
                                    started,
                                );
                            }
                            if let Some(source) =
                                reply_chat.as_deref().filter(|source| source != chat_id)
                            {
                                if !q.private_reply_valid {
                                    return record_and_error(
                                        ctx,
                                        agent,
                                        tool_name,
                                        Some(chat_id.clone()),
                                        Some(resolved.chat_title.clone()),
                                        AuditDecision::BlockedByPolicy,
                                        "Private reply target must be the direct chat of the group message's sender",
                                        None,
                                        started,
                                    );
                                }
                                if let Err(denial) = check_chat_read(
                                    config,
                                    agent,
                                    source,
                                    q.source_is_locked,
                                    app_locked,
                                ) {
                                    return record_and_error(
                                        ctx,
                                        agent,
                                        tool_name,
                                        Some(chat_id.clone()),
                                        Some(resolved.chat_title.clone()),
                                        AuditDecision::BlockedByPolicy,
                                        denial.message(),
                                        None,
                                        started,
                                    );
                                }
                            }
                            q.quoted_preview
                        } else {
                            None
                        };
                        let previews = match parse_media_files(&json!({
                            "files": files.iter().map(|f| json!({
                                "path": f.path,
                                "as_document": f.as_document,
                            })).collect::<Vec<_>>()
                        })) {
                            Ok((_, previews)) => previews,
                            Err(error) => {
                                return record_and_error(
                                    ctx,
                                    agent,
                                    tool_name,
                                    Some(chat_id.clone()),
                                    Some(resolved.chat_title.clone()),
                                    AuditDecision::Failed,
                                    &error,
                                    None,
                                    started,
                                );
                            }
                        };
                        preview_actions.push(McpBatchPreviewItem::SendMedia {
                            files: previews,
                            caption: caption.clone(),
                            reply_to: quote,
                            view_once: *view_once,
                        });
                    }
                    McpBatchAction::SendReaction { message_id, emoji } => {
                        let reaction = resolve_chat_preview(
                            backend_tx,
                            chat_id.clone(),
                            None,
                            Some(message_id.clone()),
                        )
                        .await;
                        if reaction.target_message_exists == Some(false) {
                            return record_and_error(
                                ctx,
                                agent,
                                tool_name,
                                Some(chat_id.clone()),
                                Some(resolved.chat_title.clone()),
                                AuditDecision::Failed,
                                &format!(
                                    "Cannot react: message {message_id} was not found in this chat"
                                ),
                                None,
                                started,
                            );
                        }
                        preview_actions.push(McpBatchPreviewItem::SendReaction {
                            message_id: message_id.clone(),
                            emoji: emoji.clone(),
                            target_summary: reaction.target_message_summary,
                        });
                    }
                }
            }
            preview = McpWritePreview::SendBatch {
                actions: preview_actions,
            };
            primary_chat_id = chat_id.clone();
            primary_title = resolved.chat_title;
            primary_locked = resolved.is_locked;
        }
        _ => unreachable!(),
    };

    let logged_preview = format_preview(Some(&raw_preview_text), config.log_message_previews);
    let decision = combined_decision.unwrap_or_else(|| {
        check_write(config, agent, &primary_chat_id, primary_locked, app_locked)
    });
    let audit_decision = match decision {
        WriteDecision::Deny(denial) => {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                Some(primary_chat_id),
                Some(primary_title),
                AuditDecision::BlockedByPolicy,
                denial.message(),
                logged_preview,
                started,
            );
        }
        WriteDecision::AutoApprove => {
            if !check_rate(
                ctx,
                RateBucket::AgentWrite(agent.id.clone()),
                agent.rate_limit.write_per_min,
            ) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(primary_chat_id),
                    Some(primary_title),
                    AuditDecision::RateLimited,
                    "Write rate limit exceeded for this agent",
                    logged_preview,
                    started,
                );
            }
            AuditDecision::Allowed
        }
        WriteDecision::NeedsConfirmation => {
            if !check_rate(
                ctx,
                RateBucket::AgentWrite(agent.id.clone()),
                agent.rate_limit.write_per_min,
            ) {
                return record_and_error(
                    ctx,
                    agent,
                    tool_name,
                    Some(primary_chat_id),
                    Some(primary_title),
                    AuditDecision::RateLimited,
                    "Write rate limit exceeded for this agent",
                    logged_preview,
                    started,
                );
            }
            let chat_id_for_review = primary_chat_id.clone();
            let chat_title_for_review = primary_title.clone();
            let preview_for_review = preview.clone();
            let enqueue_for_review = |reason: QueueReason| -> Value {
                let queue_id = random_id("rev");
                let item = QueuedWriteItem {
                    id: queue_id.clone(),
                    agent_id: agent.id.clone(),
                    agent_name: agent.name.clone(),
                    agent_prefix: agent.key_prefix.clone(),
                    agent_color_index: agent.avatar_color_index(),
                    account_id: agent.account_id.clone(),
                    chat_id: chat_id_for_review.clone(),
                    chat_title: chat_title_for_review.clone(),
                    preview: preview_for_review.clone(),
                    reason,
                    queued_at: unix_now(),
                    phone_relay: None,
                };
                ctx.review_queue
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(0, item.clone());
                (ctx.on_queue_dirty)();
                spawn_phone_relay_for_queued_item(ctx, &item);
                let _ = ctx.audit.record(&AuditEntry {
                    id: 0,
                    timestamp: unix_now(),
                    source: AuditSource::Mcp,
                    actor_id: Some(agent.id.clone()),
                    actor_name: agent.name.clone(),
                    account_id: Some(agent.account_id.as_str().to_string()),
                    action: tool_name.into(),
                    chat_id: Some(chat_id_for_review.clone()),
                    chat_title: Some(chat_title_for_review.clone()),
                    decision: AuditDecision::QueuedForReview,
                    detail: Some(format!("{} (queue_id: {queue_id})", reason.label())),
                    preview: logged_preview.clone(),
                    latency_ms: started.elapsed().as_millis() as u64,
                });
                let human_note = match reason {
                    QueueReason::PopupTimedOut => {
                        "The desktop approval proposal timed out while the user was away, so this request has been moved to the WhatZap Desktop Review Queue. Do NOT resend or retry this request; notify the user it is waiting in their Review Queue to approve or dismiss."
                    }
                    QueueReason::PopupBusy => {
                        "Another write approval proposal is already open in WhatZap Desktop, so this request was added to the user's Review Queue (only one live proposal is shown at a time). Do NOT resend this request; notify the user it is waiting in their Review Queue."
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
                        "chat_id": chat_id_for_review,
                        "chat_title": chat_title_for_review,
                        "do_not_resend": true,
                        "message": human_note,
                    }),
                    false,
                )
            };

            if ctx
                .popup_active
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return enqueue_for_review(QueueReason::PopupBusy);
            }
            let _popup_guard = PopupSlotGuard(&ctx.popup_active);

            let timeout = Duration::from_secs(config.approval_timeout_secs.clamp(15, 300));
            let countdown_secs = config.send_countdown();
            let (signal_tx, signal_rx) = mpsc::unbounded_channel();
            let pending = PendingWriteApproval {
                request_id: random_id("req"),
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                agent_prefix: agent.key_prefix.clone(),
                agent_color_index: agent.avatar_color_index(),
                account_id: agent.account_id.clone(),
                chat_id: primary_chat_id.clone(),
                chat_title: primary_title.clone(),
                preview: preview.clone(),
                created_at: Instant::now(),
                timeout,
                send_countdown_secs: countdown_secs,
                responder: Some(signal_tx),
            };
            if ctx.approval_tx.send(pending).is_err() {
                return enqueue_for_review(QueueReason::PopupBusy);
            }
            ctx.waker.wake();

            match await_approval_decision(signal_rx, timeout, countdown_secs).await {
                ApprovalDecision::AllowOnce => AuditDecision::ApprovedOnce,
                ApprovalDecision::AllowAlwaysForChat => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.auto_approved_chats.insert(primary_chat_id.clone());
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysChat
                }
                ApprovalDecision::AllowAlwaysForAgent => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.write_policy = WritePolicy::AllowAlways;
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysAgent
                }
                ApprovalDecision::SaveAsDraft => {
                    if let McpWriteRequest::SendMessage { ref text, .. } = request {
                        let _ = backend_tx.send(Command::SaveDraft {
                            chat: primary_chat_id.clone(),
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
                        chat_id: Some(primary_chat_id),
                        chat_title: Some(primary_title),
                        decision: AuditDecision::SavedAsDraft,
                        detail: Some("Saved into chat composer draft".into()),
                        preview: logged_preview,
                        latency_ms: started.elapsed().as_millis() as u64,
                    });
                    return tool_result_json(
                        &json!({
                            "status": "saved_as_draft",
                            "chat_id": request_chat_id(&request),
                            "do_not_resend": true,
                            "message": "The user saved your message as a draft in the chat composer inside WhatZap Desktop to edit or send manually. Do NOT resend this message.",
                        }),
                        false,
                    );
                }
                ApprovalDecision::MoveToQueue => {
                    return enqueue_for_review(QueueReason::DeferredByUser);
                }
                ApprovalDecision::TimedOutToQueue => {
                    return enqueue_for_review(QueueReason::PopupTimedOut);
                }
                ApprovalDecision::Deny | ApprovalDecision::GrantChats(_) => {
                    return record_and_error(
                        ctx,
                        agent,
                        tool_name,
                        Some(primary_chat_id),
                        Some(primary_title),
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
        .send(Command::McpWrite { request, reply: tx })
        .is_err()
    {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            Some(primary_chat_id),
            Some(primary_title),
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
                chat_id: Some(primary_chat_id),
                chat_title: Some(primary_title),
                decision: audit_decision,
                detail: None,
                preview: logged_preview,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            let partial = val.get("status").and_then(Value::as_str) == Some("partial_failure");
            tool_result_json(&val, partial)
        }
        Ok(Ok(Err(err))) => record_and_error(
            ctx,
            agent,
            tool_name,
            Some(primary_chat_id),
            Some(primary_title),
            AuditDecision::Failed,
            &err,
            logged_preview,
            started,
        ),
        _ => record_and_error(
            ctx,
            agent,
            tool_name,
            Some(primary_chat_id),
            Some(primary_title),
            AuditDecision::TimedOut,
            "Timed out waiting for WhatsApp write confirmation",
            logged_preview,
            started,
        ),
    }
}


#[allow(clippy::too_many_arguments)]
async fn handle_synced_write_tool(
    tool_name: &str,
    args: Value,
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
    backend_tx: &mpsc::UnboundedSender<Command>,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    let is_status_tool = matches!(
        tool_name,
        "publish_text_status" | "like_status" | "delete_status"
    );
    let chat_id = if is_status_tool {
        "status@broadcast".to_string()
    } else if tool_name == "forward_message" {
        let Some(to_cid) = args
            .get("to_chat_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
        else {
            return tool_result_json(&json!({ "error": "Missing required 'to_chat_id'" }), true);
        };
        to_cid
    } else {
        let Some(cid) = args
            .get("chat_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
        else {
            return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
        };
        cid
    };

    let (write_request, reply_to_id, reaction_target_id, raw_preview_text, extra_source_chat) =
        match tool_name {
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
                        reply_to: reply_to.clone().map(|message_id| crate::mcp::McpReplyRef { message_id, chat_id: None }),
                    },
                    reply_to,
                    None,
                    text,
                    None,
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
                    return tool_result_json(
                        &json!({ "error": "Missing required 'message_id'" }),
                        true,
                    );
                };
                let Some(emoji) = args.get("emoji").and_then(Value::as_str).map(String::from)
                else {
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
                    None,
                )
            }
            "schedule_message" => {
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
                let Some(send_at) = args.get("send_at").and_then(Value::as_i64) else {
                    return tool_result_json(
                        &json!({ "error": "Missing required integer 'send_at'" }),
                        true,
                    );
                };
                if send_at <= unix_now() {
                    return tool_result_json(
                        &json!({ "error": "'send_at' must be a future Unix timestamp" }),
                        true,
                    );
                }
                let allow_local_fallback = args
                    .get("allow_local_fallback")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let summary = format!("Schedule: {text}");
                (
                    McpWriteRequest::ScheduleMessage {
                        chat_id: chat_id.clone(),
                        text,
                        send_at,
                        allow_local_fallback,
                    },
                    None,
                    None,
                    summary,
                    None,
                )
            }
            "cancel_scheduled_message" => {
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
                let Some(reveal_key_id) = args
                    .get("reveal_key_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'reveal_key_id'" }),
                        true,
                    );
                };
                (
                    McpWriteRequest::CancelScheduledMessage {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        reveal_key_id,
                    },
                    None,
                    None,
                    format!("Cancel scheduled {message_id}"),
                    None,
                )
            }
            "edit_message" => {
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
                (
                    McpWriteRequest::EditMessage {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        text: text.clone(),
                    },
                    None,
                    Some(message_id),
                    format!("Edit: {text}"),
                    None,
                )
            }
            "delete_message" => {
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
                let for_everyone = match args.get("scope").and_then(Value::as_str) {
                    Some("for_me") => false,
                    Some("for_everyone") => true,
                    _ => {
                        return tool_result_json(
                            &json!({ "error": "Invalid 'scope': expected 'for_me' or 'for_everyone'" }),
                            true,
                        );
                    }
                };
                let summary = if for_everyone {
                    "Delete for everyone".to_string()
                } else {
                    "Delete for me".to_string()
                };
                (
                    McpWriteRequest::DeleteMessage {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        for_everyone,
                    },
                    None,
                    Some(message_id),
                    summary,
                    None,
                )
            }
            "forward_message" => {
                let Some(from_chat_id) = args
                    .get("from_chat_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'from_chat_id'" }),
                        true,
                    );
                };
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
                (
                    McpWriteRequest::ForwardMessage {
                        from_chat_id: from_chat_id.clone(),
                        message_id: message_id.clone(),
                        to_chat_id: chat_id.clone(),
                    },
                    None,
                    None,
                    format!("Forward {message_id} from {from_chat_id}"),
                    Some((from_chat_id, message_id)),
                )
            }
            "star_message" => {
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
                let Some(starred) = args.get("starred").and_then(Value::as_bool) else {
                    return tool_result_json(
                        &json!({ "error": "Missing required boolean 'starred'" }),
                        true,
                    );
                };
                (
                    McpWriteRequest::StarMessage {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        starred,
                    },
                    None,
                    Some(message_id),
                    if starred { "Star message" } else { "Unstar message" }.to_string(),
                    None,
                )
            }
            "pin_message" => {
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
                let Some(pinned) = args.get("pinned").and_then(Value::as_bool) else {
                    return tool_result_json(
                        &json!({ "error": "Missing required boolean 'pinned'" }),
                        true,
                    );
                };
                (
                    McpWriteRequest::PinMessage {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        pinned,
                    },
                    None,
                    Some(message_id),
                    if pinned { "Pin message" } else { "Unpin message" }.to_string(),
                    None,
                )
            }
            "send_poll" => {
                let Some(question) = args
                    .get("question")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing non-empty 'question'" }),
                        true,
                    );
                };
                if question.chars().count() > 255 {
                    return tool_result_json(
                        &json!({ "error": "Poll question exceeds 255 characters" }),
                        true,
                    );
                }
                let Some(raw_opts) = args.get("options").and_then(Value::as_array) else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'options' array" }),
                        true,
                    );
                };
                let options: Vec<String> = raw_opts
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                if options.len() < 2 || options.len() > 12 {
                    return tool_result_json(
                        &json!({ "error": "Polls require between 2 and 12 non-empty options" }),
                        true,
                    );
                }
                if options.iter().any(|o| o.chars().count() > 100) {
                    return tool_result_json(
                        &json!({ "error": "Poll options cannot exceed 100 characters" }),
                        true,
                    );
                }
                let allow_multiple = args
                    .get("allow_multiple")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let summary = format!("Poll: {question}");
                (
                    McpWriteRequest::SendPoll {
                        chat_id: chat_id.clone(),
                        question,
                        options,
                        allow_multiple,
                    },
                    None,
                    None,
                    summary,
                    None,
                )
            }
            "vote_poll" => {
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
                let Some(raw_idx) = args.get("option_indices").and_then(Value::as_array) else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'option_indices' array" }),
                        true,
                    );
                };
                let option_indices: Vec<usize> = raw_idx
                    .iter()
                    .filter_map(Value::as_u64)
                    .map(|v| v as usize)
                    .collect();
                if option_indices.len() != raw_idx.len() {
                    return tool_result_json(
                        &json!({ "error": "All 'option_indices' must be non-negative integers" }),
                        true,
                    );
                }
                let summary = format!("Vote poll {message_id}");
                (
                    McpWriteRequest::VotePoll {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        option_indices,
                    },
                    None,
                    Some(message_id),
                    summary,
                    None,
                )
            }
            "set_chat_state" => {
                let pinned = args.get("pinned").and_then(Value::as_bool);
                let archived = args.get("archived").and_then(Value::as_bool);
                let favorite = args.get("favorite").and_then(Value::as_bool);
                let muted_until = args.get("muted_until").map(|v| v.as_i64());
                if pinned.is_none()
                    && archived.is_none()
                    && favorite.is_none()
                    && muted_until.is_none()
                {
                    return tool_result_json(
                        &json!({ "error": "Provide at least one of pinned, archived, favorite, muted_until" }),
                        true,
                    );
                }
                (
                    McpWriteRequest::SetChatState {
                        chat_id: chat_id.clone(),
                        pinned,
                        archived,
                        favorite,
                        muted_until,
                    },
                    None,
                    None,
                    "Update chat state".to_string(),
                    None,
                )
            }
            "publish_text_status" => {
                let Some(text) = args
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .filter(|s| !s.trim().is_empty())
                else {
                    return tool_result_json(&json!({ "error": "Missing non-empty 'text'" }), true);
                };
                if text.chars().count() > 700 {
                    return tool_result_json(
                        &json!({ "error": "Text status exceeds 700 character limit" }),
                        true,
                    );
                }
                let background_argb = args
                    .get("background_argb")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                let summary = format!("Post status: {text}");
                (
                    McpWriteRequest::PublishStatus {
                        text,
                        background_argb,
                    },
                    None,
                    None,
                    summary,
                    None,
                )
            }
            "like_status" => {
                let Some(status_id) = args
                    .get("status_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'status_id'" }),
                        true,
                    );
                };
                let Some(sender_id) = args
                    .get("sender_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'sender_id'" }),
                        true,
                    );
                };
                let like = args.get("like").and_then(Value::as_bool).unwrap_or(true);
                let summary = if like {
                    "Like status ❤️".to_string()
                } else {
                    "Remove status like".to_string()
                };
                (
                    McpWriteRequest::LikeStatus {
                        status_id,
                        sender_id: sender_id.clone(),
                        like,
                    },
                    None,
                    None,
                    summary,
                    Some((sender_id, String::new())),
                )
            }
            "delete_status" => {
                let Some(status_id) = args
                    .get("status_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                else {
                    return tool_result_json(
                        &json!({ "error": "Missing required 'status_id'" }),
                        true,
                    );
                };
                (
                    McpWriteRequest::DeleteStatus {
                        status_id: status_id.clone(),
                    },
                    None,
                    None,
                    format!("Delete own status {status_id}"),
                    None,
                )
            }
            _ => unreachable!(),
        };

    let mut preview_info = if is_status_tool {
        ResolvedPreview {
            chat_title: "WhatsApp Status".to_string(),
            is_locked: false,
            quoted_preview: None,
            target_message_summary: None,
            ..Default::default()
        }
    } else {
        resolve_chat_preview(
            backend_tx,
            chat_id.clone(),
            reply_to_id.clone(),
            reaction_target_id.clone(),
        )
        .await
    };

    // Enforce read policy on source chat for forward_message & status author for like_status.
    let mut source_chat_title_for_forward = None;
    let mut source_summary_for_forward = None;
    if let Some((ref src_chat, ref src_msg_id)) = extra_source_chat {
        let src_preview = resolve_chat_preview(
            backend_tx,
            src_chat.clone(),
            None,
            (!src_msg_id.is_empty()).then(|| src_msg_id.clone()),
        )
        .await;
        if let Err(denial) =
            check_chat_read(config, agent, src_chat, src_preview.is_locked, app_locked)
        {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                Some(src_chat.clone()),
                Some(src_preview.chat_title),
                AuditDecision::BlockedByPolicy,
                denial.message(),
                None,
                started,
            );
        }
        source_chat_title_for_forward = Some(src_preview.chat_title);
        source_summary_for_forward = src_preview.target_message_summary;
        if tool_name == "like_status" {
            preview_info.chat_title = source_chat_title_for_forward
                .clone()
                .unwrap_or_else(|| src_chat.clone());
        }
    }

    let logged_preview = format_preview(Some(&raw_preview_text), config.log_message_previews);

    let decision = if is_status_tool {
        if !config.enabled {
            WriteDecision::Deny(super::policy::PolicyDenial::ServerDisabled)
        } else if !agent.enabled {
            WriteDecision::Deny(super::policy::PolicyDenial::WriteDisabledForAgent)
        } else if app_locked && config.pause_when_locked {
            WriteDecision::Deny(super::policy::PolicyDenial::AppLocked)
        } else if !agent.allow_write {
            WriteDecision::Deny(super::policy::PolicyDenial::WriteDisabledForAgent)
        } else if agent.write_policy == WritePolicy::AllowAlways {
            WriteDecision::AutoApprove
        } else {
            WriteDecision::NeedsConfirmation
        }
    } else {
        check_write(config, agent, &chat_id, preview_info.is_locked, app_locked)
    };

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
                McpWriteRequest::ScheduleMessage {
                    text,
                    send_at,
                    allow_local_fallback,
                    ..
                } => McpWritePreview::ScheduleMessage {
                    text: text.clone(),
                    send_at: *send_at,
                    allow_local_fallback: *allow_local_fallback,
                },
                McpWriteRequest::CancelScheduledMessage {
                    message_id,
                    reveal_key_id,
                    ..
                } => McpWritePreview::CancelScheduledMessage {
                    message_id: message_id.clone(),
                    reveal_key_id: reveal_key_id.clone(),
                    preview: None,
                },
                McpWriteRequest::EditMessage {
                    message_id, text, ..
                } => McpWritePreview::EditMessage {
                    message_id: message_id.clone(),
                    text: text.clone(),
                    original_summary: preview_info.target_message_summary.clone(),
                },
                McpWriteRequest::DeleteMessage {
                    message_id,
                    for_everyone,
                    ..
                } => McpWritePreview::DeleteMessage {
                    message_id: message_id.clone(),
                    for_everyone: *for_everyone,
                    target_summary: preview_info.target_message_summary.clone(),
                },
                McpWriteRequest::ForwardMessage {
                    from_chat_id,
                    message_id,
                    ..
                } => McpWritePreview::ForwardMessage {
                    from_chat_id: from_chat_id.clone(),
                    from_chat_title: source_chat_title_for_forward
                        .clone()
                        .unwrap_or_else(|| from_chat_id.clone()),
                    message_id: message_id.clone(),
                    summary: source_summary_for_forward.clone(),
                },
                McpWriteRequest::StarMessage {
                    message_id,
                    starred,
                    ..
                } => McpWritePreview::StarMessage {
                    message_id: message_id.clone(),
                    starred: *starred,
                    target_summary: preview_info.target_message_summary.clone(),
                },
                McpWriteRequest::PinMessage {
                    message_id, pinned, ..
                } => McpWritePreview::PinMessage {
                    message_id: message_id.clone(),
                    pinned: *pinned,
                    target_summary: preview_info.target_message_summary.clone(),
                },
                McpWriteRequest::SendPoll {
                    question,
                    options,
                    allow_multiple,
                    ..
                } => McpWritePreview::SendPoll {
                    question: question.clone(),
                    options: options.clone(),
                    allow_multiple: *allow_multiple,
                },
                McpWriteRequest::VotePoll {
                    message_id,
                    option_indices,
                    ..
                } => McpWritePreview::VotePoll {
                    message_id: message_id.clone(),
                    option_indices: option_indices.clone(),
                    poll_question: preview_info.target_message_summary.clone(),
                },
                McpWriteRequest::SetChatState {
                    pinned,
                    archived,
                    favorite,
                    muted_until,
                    ..
                } => McpWritePreview::SetChatState {
                    pinned: *pinned,
                    archived: *archived,
                    favorite: *favorite,
                    muted_until: *muted_until,
                },
                McpWriteRequest::PublishStatus {
                    text,
                    background_argb,
                } => McpWritePreview::PublishStatus {
                    text: text.clone(),
                    background_argb: *background_argb,
                },
                McpWriteRequest::LikeStatus {
                    status_id,
                    sender_id,
                    like,
                } => McpWritePreview::LikeStatus {
                    status_id: status_id.clone(),
                    sender_id: sender_id.clone(),
                    like: *like,
                },
                McpWriteRequest::DeleteStatus { status_id } => McpWritePreview::DeleteStatus {
                    status_id: status_id.clone(),
                },
                _ => unreachable!(),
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
                    phone_relay: None,
                };
                ctx.review_queue
                    .write()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(0, item.clone());
                (ctx.on_queue_dirty)();
                spawn_phone_relay_for_queued_item(ctx, &item);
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
            let countdown_secs = config.send_countdown();
            let (signal_tx, signal_rx) = mpsc::unbounded_channel();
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
                send_countdown_secs: countdown_secs,
                responder: Some(signal_tx),
            };
            if ctx.approval_tx.send(pending).is_err() {
                return enqueue_for_review(QueueReason::PopupBusy);
            }
            ctx.waker.wake();

            match await_approval_decision(signal_rx, timeout, countdown_secs).await {
                ApprovalDecision::AllowOnce => AuditDecision::ApprovedOnce,
                ApprovalDecision::AllowAlwaysForChat => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.auto_approved_chats.insert(chat_id.clone());
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysChat
                }
                ApprovalDecision::AllowAlwaysForAgent => {
                    {
                        let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                        if let Some(a) = cfg.agent_mut(&agent.id) {
                            a.write_policy = WritePolicy::AllowAlways;
                        }
                    }
                    (ctx.on_config_dirty)();
                    AuditDecision::ApprovedAlwaysAgent
                }
                ApprovalDecision::SaveAsDraft => {
                    if let McpWriteRequest::SendMessage { ref text, .. }
                    | McpWriteRequest::ScheduleMessage { ref text, .. } = write_request
                    {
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
                ApprovalDecision::MoveToQueue => {
                    return enqueue_for_review(QueueReason::DeferredByUser);
                }
                ApprovalDecision::TimedOutToQueue => {
                    return enqueue_for_review(QueueReason::PopupTimedOut);
                }
                ApprovalDecision::Deny | ApprovalDecision::GrantChats(_) => {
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

/// Saves a non-sending composer draft into a `Full`-access chat (requires write capability).
fn request_chat_id(request: &McpWriteRequest) -> &str {
    match request {
        McpWriteRequest::SendMessage { chat_id, .. }
        | McpWriteRequest::SendMedia { chat_id, .. }
        | McpWriteRequest::SendReaction { chat_id, .. }
        | McpWriteRequest::SendBatch { chat_id, .. }
        | McpWriteRequest::SaveDraft { chat_id, .. } => chat_id,
        McpWriteRequest::ForwardMessages { from_chat_id, .. }
        | McpWriteRequest::ForwardMessage { from_chat_id, .. } => from_chat_id,
        McpWriteRequest::ScheduleMessage { chat_id, .. }
        | McpWriteRequest::CancelScheduledMessage { chat_id, .. }
        | McpWriteRequest::EditMessage { chat_id, .. }
        | McpWriteRequest::DeleteMessage { chat_id, .. }
        | McpWriteRequest::StarMessage { chat_id, .. }
        | McpWriteRequest::PinMessage { chat_id, .. }
        | McpWriteRequest::SendPoll { chat_id, .. }
        | McpWriteRequest::VotePoll { chat_id, .. }
        | McpWriteRequest::SetChatState { chat_id, .. }
        | McpWriteRequest::DeleteDraft { chat_id } => chat_id,
        McpWriteRequest::PublishStatus { .. }
        | McpWriteRequest::LikeStatus { .. }
        | McpWriteRequest::DeleteStatus { .. } => "status@broadcast",
    }
}

/// Saves a non-sending composer draft into a `Full`-access chat (requires write capability).
async fn handle_save_draft(
    args: Value,
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
    backend_tx: &mpsc::UnboundedSender<Command>,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    let tool_name = "save_draft";
    let Some(chat_id) = args
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
    else {
        return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
    };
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
            &json!({ "error": "Draft exceeds 4,096 character limit" }),
            true,
        );
    }

    let preview_info = resolve_chat_preview(backend_tx, chat_id.clone(), None, None).await;
    let logged_preview = format_preview(Some(&text), config.log_message_previews);
    if let WriteDecision::Deny(denial) =
        check_write(config, agent, &chat_id, preview_info.is_locked, app_locked)
    {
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
    if !check_rate(
        ctx,
        RateBucket::AgentWrite(agent.id.clone()),
        agent.rate_limit.write_per_min,
    ) {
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

    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpWrite {
            request: McpWriteRequest::SaveDraft {
                chat_id: chat_id.clone(),
                text,
            },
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

    match tokio::time::timeout(Duration::from_secs(10), rx).await {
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
                decision: AuditDecision::SavedAsDraft,
                detail: Some("Saved via save_draft tool".into()),
                preview: logged_preview,
                latency_ms: started.elapsed().as_millis() as u64,
            });
            let partial = val.get("status").and_then(Value::as_str) == Some("partial_failure");
            tool_result_json(&val, partial)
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
            "Timed out saving draft",
            logged_preview,
            started,
        ),
    }
}

/// Clears a composer draft in a `Full`-access chat (requires write capability).
async fn handle_delete_draft(
    args: Value,
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
    backend_tx: &mpsc::UnboundedSender<Command>,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    let tool_name = "delete_draft";
    let Some(chat_id) = args
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
    else {
        return tool_result_json(&json!({ "error": "Missing required 'chat_id'" }), true);
    };

    let preview_info = resolve_chat_preview(backend_tx, chat_id.clone(), None, None).await;
    if let WriteDecision::Deny(denial) =
        check_write(config, agent, &chat_id, preview_info.is_locked, app_locked)
    {
        return record_and_error(
            ctx,
            agent,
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
        RateBucket::AgentWrite(agent.id.clone()),
        agent.rate_limit.write_per_min,
    ) {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            Some(chat_id),
            Some(preview_info.chat_title),
            AuditDecision::RateLimited,
            "Write rate limit exceeded for this agent",
            None,
            started,
        );
    }

    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpWrite {
            request: McpWriteRequest::DeleteDraft {
                chat_id: chat_id.clone(),
            },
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
            None,
            started,
        );
    }

    match tokio::time::timeout(Duration::from_secs(10), rx).await {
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
                decision: AuditDecision::Allowed,
                detail: Some("Cleared composer draft".into()),
                preview: None,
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
            None,
            started,
        ),
        _ => record_and_error(
            ctx,
            agent,
            tool_name,
            Some(chat_id),
            Some(preview_info.chat_title),
            AuditDecision::TimedOut,
            "Timed out clearing draft",
            None,
            started,
        ),
    }
}

/// Applies user-approved chat access grants for `agent_id` inside `McpConfig`.
pub fn apply_granted_chat_access(
    cfg: &mut McpConfig,
    account_id: &AccountId,
    agent_id: &str,
    grants: &[(ChatId, ChatAccessLevel)],
) {
    let clamped: Vec<(ChatId, ChatAccessLevel)> = grants
        .iter()
        .map(|(chat_id, level)| {
            let eff = if chat_id.ends_with("@newsletter") && *level == ChatAccessLevel::Full {
                ChatAccessLevel::ReadOnly
            } else {
                *level
            };
            (chat_id.clone(), eff)
        })
        .collect();
    for (chat_id, level) in &clamped {
        // Relax global rule only as much as needed so the granted chat actually works.
        let global = cfg.global_chat_level(account_id, chat_id);
        let relaxed_global = match (global, *level) {
            (ChatAccessLevel::Blocked, ChatAccessLevel::ReadOnly) => {
                Some(ChatAccessLevel::ReadOnly)
            }
            (ChatAccessLevel::Blocked, ChatAccessLevel::Full) => Some(ChatAccessLevel::Full),
            (ChatAccessLevel::ReadOnly, ChatAccessLevel::Full) => Some(ChatAccessLevel::Full),
            _ => None,
        };
        if let Some(new_global) = relaxed_global {
            cfg.set_global_chat_level(account_id, chat_id.clone(), new_global);
        }
    }
    if let Some(agent) = cfg.agent_mut(agent_id) {
        for (chat_id, level) in &clamped {
            if agent.chat_scope == ChatScopeMode::AllowlistOnly {
                agent.allowed_chats.insert(chat_id.clone());
            }
            if *level == ChatAccessLevel::Full {
                agent.chat_overrides.remove(chat_id);
            } else {
                agent.chat_overrides.insert(chat_id.clone(), *level);
            }
        }
    }
}

/// Handles bulk `request_chat_access`: resolves unlocked chats, opens the single
/// live default-all bulk approval popup (or queues to Review Queue / Phone Relay),
/// and applies only user-selected grants.
async fn handle_request_chat_access(
    args: Value,
    config: &McpConfig,
    agent: &McpAgent,
    app_locked: bool,
    backend_tx: &mpsc::UnboundedSender<Command>,
    ctx: &ServerContext,
    started: Instant,
) -> Value {
    let tool_name = "request_chat_access";
    if let Err(denial) = check_account_read(config, agent, app_locked) {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            None,
            None,
            AuditDecision::BlockedByPolicy,
            denial.message(),
            None,
            started,
        );
    }
    if !check_rate(
        ctx,
        RateBucket::AgentWrite(agent.id.clone()),
        agent.rate_limit.write_per_min,
    ) {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            None,
            None,
            AuditDecision::RateLimited,
            "Request rate limit exceeded for this agent",
            None,
            started,
        );
    }

    let Some(raw_reqs) = args.get("requests").and_then(Value::as_array) else {
        return tool_result_json(
            &json!({ "error": "Missing required 'requests' array" }),
            true,
        );
    };
    if raw_reqs.is_empty() || raw_reqs.len() > 20 {
        return tool_result_json(
            &json!({ "error": "'requests' must contain between 1 and 20 items" }),
            true,
        );
    }

    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(300).collect::<String>());

    let mut parsed_items = Vec::with_capacity(raw_reqs.len());
    for req in raw_reqs {
        let chat_id = req
            .get("chat_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        let query = req
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        if chat_id.is_none() && query.is_none() {
            return tool_result_json(
                &json!({ "error": "Each request item must specify either 'chat_id' or 'query'" }),
                true,
            );
        }
        let requested_level = match req.get("requested_level").and_then(Value::as_str) {
            Some("read_only") => ChatAccessLevel::ReadOnly,
            Some("full") => ChatAccessLevel::Full,
            _ => {
                return tool_result_json(
                    &json!({ "error": "Each item's 'requested_level' must be 'read_only' or 'full'" }),
                    true,
                );
            }
        };
        let reason = req
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(240)
            .collect::<String>();
        parsed_items.push((chat_id, query, requested_level, reason));
    }

    let (blocked_chats, allowed_only, read_only_chats) = compute_chat_sets(config, agent);
    let global_rules = config
        .global_chat_rules
        .get(agent.account_id.as_str())
        .cloned()
        .unwrap_or_default();

    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpRead {
            request: McpReadRequest::ResolveAccessCandidates {
                items: parsed_items,
                global_rules,
                blocked_chats,
                allowed_only,
                read_only_chats,
            },
            reply: tx,
        })
        .is_err()
    {
        return record_and_error(
            ctx,
            agent,
            tool_name,
            None,
            None,
            AuditDecision::Failed,
            "Account worker is unavailable",
            None,
            started,
        );
    }

    let resolved_payload = match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Ok(Ok(Ok(val))) => val,
        Ok(Ok(Err(err))) => {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                None,
                None,
                AuditDecision::Failed,
                &err,
                None,
                started,
            );
        }
        _ => {
            return record_and_error(
                ctx,
                agent,
                tool_name,
                None,
                None,
                AuditDecision::TimedOut,
                "Timed out resolving requested chats",
                None,
                started,
            );
        }
    };

    let already_allowed = resolved_payload
        .get("already_allowed")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let unresolved = resolved_payload
        .get("unresolved")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let candidates: Vec<AccessChatItem> = resolved_payload
        .get("resolved")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    if candidates.is_empty() {
        return tool_result_json(
            &json!({
                "status": "no_new_access_needed",
                "granted": [],
                "denied": [],
                "already_allowed": already_allowed,
                "unresolved": unresolved,
            }),
            false,
        );
    }

    let preview = McpWritePreview::AccessRequest {
        summary: summary.clone(),
        chats: candidates.clone(),
    };
    let header_title = format!("{} chat(s)", candidates.len());

    let enqueue_for_review = |reason: QueueReason| -> Value {
        let queue_id = random_id("rev");
        let item = QueuedWriteItem {
            id: queue_id.clone(),
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            agent_prefix: agent.key_prefix.clone(),
            agent_color_index: agent.avatar_color_index(),
            account_id: agent.account_id.clone(),
            chat_id: candidates
                .first()
                .map(|c| c.chat_id.clone())
                .unwrap_or_default(),
            chat_title: header_title.clone(),
            preview: preview.clone(),
            reason,
            queued_at: unix_now(),
            phone_relay: None,
        };
        ctx.review_queue
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(0, item.clone());
        (ctx.on_queue_dirty)();
        spawn_phone_relay_for_queued_item(ctx, &item);
        let _ = ctx.audit.record(&AuditEntry {
            id: 0,
            timestamp: unix_now(),
            source: AuditSource::Mcp,
            actor_id: Some(agent.id.clone()),
            actor_name: agent.name.clone(),
            account_id: Some(agent.account_id.as_str().to_string()),
            action: tool_name.into(),
            chat_id: None,
            chat_title: Some(header_title.clone()),
            decision: AuditDecision::QueuedForReview,
            detail: Some(format!("{} (queue_id: {queue_id})", reason.label())),
            preview: Some(preview.short_summary()),
            latency_ms: started.elapsed().as_millis() as u64,
        });
        tool_result_json(
            &json!({
                "status": "queued_for_review",
                "queue_id": queue_id,
                "reason": reason.wire_code(),
                "requested_count": candidates.len(),
                "already_allowed": already_allowed,
                "unresolved": unresolved,
                "do_not_resend": true,
                "message": "Your bulk chat access request has been placed in the WhatZap Desktop Review Queue for the user to approve. Do NOT resend this request; let the user know it is waiting for approval.",
            }),
            false,
        )
    };

    if ctx
        .popup_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return enqueue_for_review(QueueReason::PopupBusy);
    }
    let _popup_guard = PopupSlotGuard(&ctx.popup_active);

    let timeout = Duration::from_secs(config.approval_timeout_secs.clamp(15, 300));
    let (signal_tx, signal_rx) = mpsc::unbounded_channel();
    let pending = PendingWriteApproval {
        request_id: random_id("req"),
        agent_id: agent.id.clone(),
        agent_name: agent.name.clone(),
        agent_prefix: agent.key_prefix.clone(),
        agent_color_index: agent.avatar_color_index(),
        account_id: agent.account_id.clone(),
        chat_id: candidates
            .first()
            .map(|c| c.chat_id.clone())
            .unwrap_or_default(),
        chat_title: header_title.clone(),
        preview: preview.clone(),
        created_at: Instant::now(),
        timeout,
        send_countdown_secs: 0,
        responder: Some(signal_tx),
    };
    if ctx.approval_tx.send(pending).is_err() {
        return enqueue_for_review(QueueReason::PopupBusy);
    }
    ctx.waker.wake();

    match await_approval_decision(signal_rx, timeout, 0).await {
        ApprovalDecision::GrantChats(grants) => {
            if !grants.is_empty() {
                {
                    let mut cfg = ctx.config.write().unwrap_or_else(|p| p.into_inner());
                    apply_granted_chat_access(&mut cfg, &agent.account_id, &agent.id, &grants);
                }
                (ctx.on_config_dirty)();
            }
            let granted_ids: HashSet<&str> = grants.iter().map(|(id, _)| id.as_str()).collect();
            let granted_json: Vec<Value> = grants
                .iter()
                .map(|(id, lvl)| {
                    json!({
                        "chat_id": id,
                        "access_level": lvl.label().to_lowercase(),
                    })
                })
                .collect();
            let denied_json: Vec<Value> = candidates
                .iter()
                .filter(|c| !granted_ids.contains(c.chat_id.as_str()))
                .map(|c| json!({ "chat_id": c.chat_id, "chat_title": c.chat_title }))
                .collect();

            let _ = ctx.audit.record(&AuditEntry {
                id: 0,
                timestamp: unix_now(),
                source: AuditSource::Mcp,
                actor_id: Some(agent.id.clone()),
                actor_name: agent.name.clone(),
                account_id: Some(agent.account_id.as_str().to_string()),
                action: tool_name.into(),
                chat_id: None,
                chat_title: Some(header_title),
                decision: if grants.is_empty() {
                    AuditDecision::DeniedByUser
                } else {
                    AuditDecision::Allowed
                },
                detail: Some(format!(
                    "Granted {} of {} requested chat(s)",
                    grants.len(),
                    candidates.len()
                )),
                preview: Some(preview.short_summary()),
                latency_ms: started.elapsed().as_millis() as u64,
            });

            tool_result_json(
                &json!({
                    "status": if grants.is_empty() { "denied" } else { "granted" },
                    "granted": granted_json,
                    "denied": denied_json,
                    "already_allowed": already_allowed,
                    "unresolved": unresolved,
                }),
                false,
            )
        }
        ApprovalDecision::MoveToQueue => enqueue_for_review(QueueReason::DeferredByUser),
        ApprovalDecision::TimedOutToQueue => enqueue_for_review(QueueReason::PopupTimedOut),
        _ => record_and_error(
            ctx,
            agent,
            tool_name,
            None,
            Some(header_title),
            AuditDecision::DeniedByUser,
            "User denied the chat access request",
            Some(preview.short_summary()),
            started,
        ),
    }
}

/// Formats a rich, readable WhatsApp message for the Phone Approval Relay chat.
pub fn format_phone_relay_message(item: &QueuedWriteItem, allow_reply_edit: bool) -> String {
    let short_id: String = item.id.chars().take(12).collect();
    let mut out = format!(
        "🤖 *WhatZap MCP Approval* (`#{short_id}`)\n*Agent:* {}\n",
        item.agent_name
    );
    match &item.preview {
        McpWritePreview::SendMessage { text, reply_to } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            if let Some(quoted) = reply_to {
                out.push_str(&format!(
                    "*Replying to:* {} — \"{}\"\n",
                    quoted.sender_name, quoted.summary
                ));
            }
            out.push_str("\n*Draft message:*\n");
            for line in text.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push_str("\nReact 👍/❤️/✅ to send · 📝/💾 to save draft · ❌/👎 to dismiss");
            if allow_reply_edit {
                out.push_str(
                    "\nReply to this message with new text to edit & send (or `/draft <text>`, `/send`, `/cancel`)",
                );
            }
        }
        McpWritePreview::SendReaction {
            emoji,
            target_summary,
            ..
        } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            if let Some(summary) = target_summary {
                out.push_str(&format!("*On message:* \"{summary}\"\n"));
            }
            let act = if emoji.is_empty() {
                "Remove reaction".to_string()
            } else {
                format!("React with {emoji}")
            };
            out.push_str(&format!("\n*Action:* {act}\n"));
            out.push_str("\nReact 👍/❤️/✅ to send · ❌/👎 to dismiss");
        }
        McpWritePreview::AccessRequest { summary, chats } => {
            if let Some(s) = summary.as_deref().filter(|s| !s.is_empty()) {
                out.push_str(&format!("*Summary:* {s}\n"));
            }
            out.push_str(&format!("\n*Requested chats ({}):*\n", chats.len()));
            for chat in chats.iter().take(10) {
                out.push_str(&format!(
                    "• {} ({}) — {}\n",
                    chat.chat_title,
                    chat.requested_level.label(),
                    if chat.reason.is_empty() {
                        "No reason given"
                    } else {
                        chat.reason.as_str()
                    }
                ));
            }
            if chats.len() > 10 {
                out.push_str(&format!("…and {} more\n", chats.len() - 10));
            }
            out.push_str("\nReact 👍/❤️/✅ to approve all · ❌/👎 to deny");
        }
        McpWritePreview::SendMedia { files, caption, .. } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            out.push_str(&format!("\n*Attachments ({}):*\n", files.len()));
            for file in files.iter().take(10) {
                out.push_str(&format!(
                    "• {} ({}, {} bytes)\n",
                    file.name, file.mime, file.size
                ));
            }
            if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
                out.push_str(&format!("\n*Caption:*\n> {caption}\n"));
            }
            out.push_str("\nReact 👍/❤️/✅ to send · ❌/👎 to dismiss");
        }
        McpWritePreview::ForwardMessages {
            from_chat_title,
            messages,
            to_chats,
            ..
        } => {
            out.push_str(&format!("*Forward from:* {from_chat_title}\n"));
            out.push_str(&format!(
                "*Messages:* {} · *Destinations:* {}\n",
                messages.len(),
                to_chats.len()
            ));
            for chat in to_chats.iter().take(10) {
                out.push_str(&format!("• {}\n", chat.title));
            }
            out.push_str("\nReact 👍/❤️/✅ to forward · ❌/👎 to dismiss");
        }
        McpWritePreview::SendBatch { actions } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            out.push_str(&format!("\n*Batch actions:* {}\n", actions.len()));
            for (index, action) in actions.iter().take(10).enumerate() {
                let summary = match action {
                    McpBatchPreviewItem::SendMessage { text, .. } => {
                        format!("message: {}", text.chars().take(80).collect::<String>())
                    }
                    McpBatchPreviewItem::SendMedia { files, .. } => {
                        format!("{} attachment(s)", files.len())
                    }
                    McpBatchPreviewItem::SendReaction { emoji, .. } => format!("reaction {emoji}"),
                };
                out.push_str(&format!("{}. {summary}\n", index + 1));
            }
            out.push_str("\nReact 👍/❤️/✅ to send · ❌/👎 to dismiss");
        }
        McpWritePreview::ScheduleMessage { text, send_at, .. } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            out.push_str(&format!(
                "*Scheduled for:* {}\n\n*Message:*\n",
                crate::gb::format_local_short(*send_at)
            ));
            for line in text.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push_str("\nReact 👍/❤️/✅ to schedule · 📝/💾 to save draft · ❌/👎 to dismiss");
            if allow_reply_edit {
                out.push_str(
                    "\nReply with new text to edit & schedule (or `/draft <text>`, `/send`, `/cancel`)",
                );
            }
        }
        McpWritePreview::EditMessage {
            text,
            original_summary,
            ..
        } => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            if let Some(orig) = original_summary.as_deref().filter(|s| !s.is_empty()) {
                out.push_str(&format!("*Original:* \"{orig}\"\n"));
            }
            out.push_str("\n*Edited text:*\n");
            for line in text.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push_str("\nReact 👍/❤️/✅ to apply edit · ❌/👎 to dismiss");
            if allow_reply_edit {
                out.push_str("\nReply with new text to edit & apply (or `/send`, `/cancel`)");
            }
        }
        McpWritePreview::PublishStatus { text, .. } => {
            out.push_str("*Target:* WhatsApp Status\n\n*Status text:*\n");
            for line in text.lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
            out.push_str("\nReact 👍/❤️/✅ to post status · ❌/👎 to dismiss");
            if allow_reply_edit {
                out.push_str("\nReply with new text to edit & post (or `/send`, `/cancel`)");
            }
        }
        _ => {
            out.push_str(&format!("*Target chat:* {}\n", item.chat_title));
            out.push_str(&format!(
                "\n*Action:* {}\n",
                item.preview.short_summary()
            ));
            out.push_str("\nReact 👍/❤️/✅ to approve · ❌/👎 to dismiss");
        }
    }
    out
}

/// Dispatches a queued MCP approval card to the configured Phone Approval Relay
/// chat straight from the MCP runtime (works even when the app is minimized to tray).
fn spawn_phone_relay_for_queued_item(ctx: &ServerContext, item: &QueuedWriteItem) {
    let relay_cfg = {
        let cfg = ctx.config.read().unwrap_or_else(|p| p.into_inner());
        cfg.phone_relay.clone()
    };
    if !relay_cfg.enabled {
        return;
    }
    let should_relay = match item.reason {
        QueueReason::PopupTimedOut => relay_cfg.relay_on_timeout,
        QueueReason::PopupBusy => relay_cfg.relay_on_busy,
        QueueReason::DeferredByUser => relay_cfg.relay_on_defer,
    };
    if !should_relay {
        return;
    }
    let sender = {
        let map = ctx.accounts.read().unwrap_or_else(|p| p.into_inner());
        map.get(&relay_cfg.account_id).cloned()
    };
    let Some(backend_tx) = sender else {
        return;
    };

    let text = format_phone_relay_message(item, relay_cfg.allow_reply_edit);
    let queue_id = item.id.clone();
    let account_id = relay_cfg.account_id.clone();
    let target_chat = relay_cfg.chat_id.clone();
    let review_queue = Arc::clone(&ctx.review_queue);
    let relay_sent_ids = Arc::clone(&ctx.relay_sent_ids);
    let on_queue_dirty = Arc::clone(&ctx.on_queue_dirty);

    tokio::spawn(async move {
        let (reply_tx, reply_rx) = oneshot::channel();
        if backend_tx
            .send(Command::McpSendRelay {
                chat_id: target_chat,
                text,
                reply_to_message_id: None,
                reply: reply_tx,
            })
            .is_err()
        {
            return;
        }
        if let Some(Ok((resolved_chat, msg_id))) =
            tokio::time::timeout(Duration::from_secs(15), reply_rx)
                .await
                .ok()
                .and_then(Result::ok)
        {
            relay_sent_ids
                .write()
                .unwrap_or_else(|p| p.into_inner())
                .insert(msg_id.clone());
            {
                let mut guard = review_queue.write().unwrap_or_else(|p| p.into_inner());
                if let Some(entry) = guard.iter_mut().find(|q| q.id == queue_id) {
                    entry.phone_relay = Some(PhoneRelayRef {
                        account_id,
                        chat_id: resolved_chat,
                        message_id: msg_id,
                        sent_at: unix_now(),
                    });
                }
            }
            on_queue_dirty();
        }
    });
}

async fn resolve_forward_limit(
    backend_tx: &mpsc::UnboundedSender<Command>,
    from_chat_id: ChatId,
    message_ids: Vec<String>,
) -> Option<usize> {
    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpRead {
            request: McpReadRequest::ForwardLimit {
                from_chat_id,
                message_ids,
            },
            reply: tx,
        })
        .is_err()
    {
        return None;
    }
    let Ok(Ok(Ok(val))) = tokio::time::timeout(Duration::from_secs(5), rx).await else {
        return None;
    };
    val.get("forward_limit")
        .and_then(Value::as_u64)
        .map(|limit| limit as usize)
}

#[derive(Default)]
struct ResolvedPreview {
    chat_title: String,
    is_locked: bool,
    quoted_preview: Option<QuotedPreview>,
    quoted_timestamp: Option<i64>,
    quoted_forwardable: Option<bool>,
    target_message_summary: Option<String>,
    target_message_exists: Option<bool>,
    private_reply_valid: bool,
    source_is_locked: bool,
}

async fn resolve_chat_preview(
    backend_tx: &mpsc::UnboundedSender<Command>,
    chat_id: ChatId,
    reply_to_message_id: Option<String>,
    reaction_target_id: Option<String>,
) -> ResolvedPreview {
    resolve_chat_preview_with_source(
        backend_tx,
        chat_id,
        reply_to_message_id,
        None,
        reaction_target_id,
    )
    .await
}

async fn resolve_chat_preview_with_source(
    backend_tx: &mpsc::UnboundedSender<Command>,
    chat_id: ChatId,
    reply_to_message_id: Option<String>,
    reply_to_chat_id: Option<ChatId>,
    reaction_target_id: Option<String>,
) -> ResolvedPreview {
    let fallback_title = chat_id.clone();
    let (tx, rx) = oneshot::channel();
    if backend_tx
        .send(Command::McpRead {
            request: McpReadRequest::ResolvePreview {
                chat_id,
                reply_to_message_id,
                reply_to_chat_id,
                reaction_target_id,
            },
            reply: tx,
        })
        .is_err()
    {
        return ResolvedPreview {
            chat_title: fallback_title,
            private_reply_valid: true,
            ..Default::default()
        };
    }

    let Ok(Ok(Ok(val))) = tokio::time::timeout(Duration::from_secs(5), rx).await else {
        return ResolvedPreview {
            chat_title: fallback_title,
            private_reply_valid: true,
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
            chat_id: q
                .get("chat_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
        })
    });
    let quoted_timestamp = val
        .get("quoted_timestamp")
        .and_then(Value::as_i64)
        .or_else(|| {
            val.get("quoted_preview")
                .and_then(|q| q.get("timestamp"))
                .and_then(Value::as_i64)
        });
    let quoted_forwardable = val
        .get("quoted_preview")
        .and_then(|q| q.get("forwardable"))
        .and_then(Value::as_bool);
    let target_message_summary = val
        .get("target_message_summary")
        .and_then(Value::as_str)
        .map(String::from);
    let target_message_exists = val.get("target_message_exists").and_then(Value::as_bool);
    let private_reply_valid = val
        .get("private_reply_valid")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let source_is_locked = val
        .get("source_is_locked")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    ResolvedPreview {
        chat_title,
        is_locked,
        quoted_preview,
        quoted_timestamp,
        quoted_forwardable,
        target_message_summary,
        target_message_exists,
        private_reply_valid,
        source_is_locked,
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
            let partial = val.get("status").and_then(Value::as_str) == Some("partial_failure");
            tool_result_json(&val, partial)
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
    tool_result_json(
        &json!({ "error": message, "decision": decision.as_str() }),
        true,
    )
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
            relay_sent_ids: Arc::new(RwLock::new(HashSet::new())),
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
        let (st, _) = http_post(
            addr,
            "/mcp",
            &[],
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
        )
        .await;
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
            &[
                ("Origin", "https://evil.example.com"),
                ("Authorization", &auth_a),
            ],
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
        assert_eq!(
            busy_json["result"]["structuredContent"]["do_not_resend"],
            true
        );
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

    #[tokio::test]
    async fn approval_idle_timeout_and_channel_close_never_send() {
        let (_tx, rx) = mpsc::unbounded_channel();
        assert_eq!(
            await_approval_decision(rx, Duration::from_millis(30), 10).await,
            ApprovalDecision::TimedOutToQueue
        );
        let (tx, rx) = mpsc::unbounded_channel::<super::super::approval::ApprovalSignal>();
        drop(tx);
        assert_eq!(
            await_approval_decision(rx, Duration::from_secs(5), 10).await,
            ApprovalDecision::Deny
        );
    }

    #[tokio::test]
    async fn approval_countdown_pauses_idle_timeout_and_undo_starts_fresh_window() {
        use super::super::approval::ApprovalSignal;
        let (tx, rx) = mpsc::unbounded_channel();
        let idle = Duration::from_millis(120);
        let task = tokio::spawn(await_approval_decision(rx, idle, 1));
        tx.send(ApprovalSignal::CountdownStarted).unwrap();
        tokio::time::sleep(Duration::from_millis(170)).await;
        assert!(
            !task.is_finished(),
            "the idle timeout is paused while the countdown runs"
        );
        tx.send(ApprovalSignal::ReturnedToPending).unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            !task.is_finished(),
            "Undo starts a fresh idle window instead of expiring immediately"
        );
        tx.send(ApprovalSignal::Decision(ApprovalDecision::AllowOnce))
            .unwrap();
        assert_eq!(task.await.unwrap(), ApprovalDecision::AllowOnce);
    }

    #[test]
    fn tools_list_exposes_expanded_write_and_phone_search_schemas() {
        let tools = tools_list();
        let list = tools["tools"].as_array().unwrap();
        let by_name = |name: &str| {
            list.iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("missing tool {name}"))
        };
        for name in [
            "send_message",
            "send_media",
            "forward_messages",
            "send_batch",
            "send_reaction",
            "search_messages",
        ] {
            by_name(name);
        }
        let send_message = by_name("send_message");
        assert!(
            send_message["inputSchema"]["properties"]
                .get("reply_to_chat_id")
                .is_some()
        );
        let media = by_name("send_media");
        assert_eq!(
            media["inputSchema"]["required"],
            json!(["chat_id", "files"])
        );
        assert_eq!(
            media["inputSchema"]["properties"]["files"]["maxItems"],
            json!(20)
        );
        assert!(
            media["inputSchema"]["properties"]["files"]["items"]["properties"]["path"]
                ["description"]
                .as_str()
                .is_some_and(|d| d.contains("Absolute"))
        );
        let forward = by_name("forward_messages");
        assert_eq!(
            forward["inputSchema"]["required"],
            json!(["from_chat_id", "message_ids", "to_chat_ids"])
        );
        let batch = by_name("send_batch");
        assert_eq!(
            batch["inputSchema"]["required"],
            json!(["chat_id", "actions"])
        );
        assert!(
            batch["inputSchema"]["properties"]["actions"]["items"]["properties"]["type"]["enum"]
                .as_array()
                .is_some_and(|values| values.contains(&json!("send_media")))
        );
        let search = by_name("search_messages");
        assert!(search["inputSchema"]["required"].is_null());
        for key in ["query", "phone", "cursor", "sender_id", "has_media"] {
            assert!(
                search["inputSchema"]["properties"].get(key).is_some(),
                "{key}"
            );
        }
    }

    #[test]
    fn media_file_validation_requires_absolute_existing_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        std::fs::write(&path, b"png bytes").unwrap();
        let (files, previews) = parse_media_files(&json!({
            "files": [{ "path": path.to_string_lossy() }]
        }))
        .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(previews[0].name, "photo.png");
        assert_eq!(previews[0].size, 9);
        assert!(previews[0].mime.starts_with("image/"));

        assert!(parse_media_files(&json!({ "files": [{ "path": "relative.png" }] })).is_err());
        assert!(
            parse_media_files(&json!({ "files": [{ "path": dir.path().join("missing.png") }] }))
                .is_err()
        );
        assert!(parse_media_files(&json!({ "files": [{ "path": dir.path() }] })).is_err());
        assert!(
            parse_batch_actions(&json!({
                "actions": [{
                    "type": "send_media",
                    "files": [{ "path": path.to_string_lossy(), "as_document": true }],
                    "view_once": true
                }]
            }))
            .is_err()
        );
    }

    #[test]
    fn phone_relay_summaries_cover_media_forward_and_batch() {
        let base = |preview: McpWritePreview| QueuedWriteItem {
            id: "q1".into(),
            agent_id: "ag_1".into(),
            agent_name: "Claude".into(),
            agent_prefix: "wzmcp_1".into(),
            agent_color_index: 0,
            account_id: AccountId::first(),
            chat_id: "123@s.whatsapp.net".into(),
            chat_title: "Alice".into(),
            preview,
            reason: QueueReason::PopupTimedOut,
            queued_at: 100,
            phone_relay: None,
        };
        let media = format_phone_relay_message(
            &base(McpWritePreview::SendMedia {
                files: vec![MediaPreviewItem {
                    path: "/tmp/photo.png".into(),
                    name: "photo.png".into(),
                    mime: "image/png".into(),
                    size: 42,
                    as_document: false,
                }],
                caption: Some("Look".into()),
                reply_to: None,
                view_once: false,
            }),
            true,
        );
        assert!(media.contains("photo.png"));
        assert!(!media.contains("/tmp/photo.png"));
        assert!(!media.contains("save draft"));
        let forward = format_phone_relay_message(
            &base(McpWritePreview::ForwardMessages {
                from_chat_id: "1@g.us".into(),
                from_chat_title: "Group".into(),
                messages: vec![ForwardMessagePreview {
                    chat_id: "1@g.us".into(),
                    message_id: "m1".into(),
                    sender_name: "Bob".into(),
                    summary: "Hello".into(),
                    timestamp: 1,
                }],
                to_chats: vec![ChatSummary {
                    chat_id: "2@s.whatsapp.net".into(),
                    title: "Alice".into(),
                }],
                strip_forward_tag: None,
            }),
            true,
        );
        assert!(forward.contains("Forward from"));
        assert!(forward.contains("Alice"));
        let batch = format_phone_relay_message(
            &base(McpWritePreview::SendBatch {
                actions: vec![McpBatchPreviewItem::SendMessage {
                    text: "Batch hello".into(),
                    reply_to: None,
                }],
            }),
            true,
        );
        assert!(batch.contains("Batch actions"));
        assert!(batch.contains("Batch hello"));
    }

    #[test]
    fn apply_granted_chat_access_updates_allowlist_and_relaxes_global_blocks() {
        let mut cfg = McpConfig::default();
        let acct = AccountId::first();
        cfg.set_global_chat_level(&acct, "111@s.whatsapp.net".into(), ChatAccessLevel::Blocked);
        cfg.set_global_chat_level(&acct, "222@newsletter".into(), ChatAccessLevel::Blocked);
        cfg.agents.push(McpAgent {
            id: "ag_1".into(),
            name: "Claude".into(),
            account_id: acct.clone(),
            enabled: true,
            key_prefix: "wzmcp_111".into(),
            key_hmac: "hmac".into(),
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllowlistOnly,
            allowed_chats: Default::default(),
            chat_overrides: Default::default(),
            auto_approved_chats: Default::default(),
            rate_limit: Default::default(),
            created_at: 1,
            last_used_at: None,
            expires_at: None,
        });

        apply_granted_chat_access(
            &mut cfg,
            &acct,
            "ag_1",
            &[
                ("111@s.whatsapp.net".into(), ChatAccessLevel::Full),
                ("222@newsletter".into(), ChatAccessLevel::Full),
            ],
        );

        assert_eq!(
            cfg.global_chat_level(&acct, "111@s.whatsapp.net"),
            ChatAccessLevel::Full
        );
        assert_eq!(
            cfg.global_chat_level(&acct, "222@newsletter"),
            ChatAccessLevel::ReadOnly
        );
        let agent = cfg.agent("ag_1").unwrap();
        assert!(agent.allowed_chats.contains("111@s.whatsapp.net"));
        assert!(agent.allowed_chats.contains("222@newsletter"));
        assert_eq!(
            agent.chat_overrides.get("111@s.whatsapp.net").copied(),
            None
        );
        // Channels must never be granted Full write access.
        assert_eq!(
            agent.chat_overrides.get("222@newsletter").copied(),
            Some(ChatAccessLevel::ReadOnly)
        );
    }

    #[test]
    fn format_phone_relay_message_includes_context_and_instructions() {
        let item = QueuedWriteItem {
            id: "q_1".into(),
            agent_id: "ag_1".into(),
            agent_name: "Claude".into(),
            agent_prefix: "wzmcp_1".into(),
            agent_color_index: 0,
            account_id: AccountId::first(),
            chat_id: "123@s.whatsapp.net".into(),
            chat_title: "Alice".into(),
            reason: QueueReason::PopupTimedOut,
            queued_at: 100,
            preview: McpWritePreview::SendMessage {
                text: "Hello Alice!".into(),
                reply_to: None,
            },
            phone_relay: None,
        };
        let msg = format_phone_relay_message(&item, true);
        assert!(msg.contains("Claude"));
        assert!(msg.contains("Alice"));
        assert!(msg.contains("Hello Alice!"));
        assert!(msg.contains("/draft"));
        assert!(msg.contains("👍"));
    }

    #[tokio::test]
    async fn agent_webhook_registration_and_isolation() {
        let pepper = [9u8; 32];
        let gen_a = crate::mcp::auth::generate_agent_key_with_pepper(&pepper).unwrap();
        let gen_b = crate::mcp::auth::generate_agent_key_with_pepper(&pepper).unwrap();

        let mut cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        let make_agent = |id: &str, name: &str, prefix: String, hmac: String| McpAgent {
            id: id.into(),
            name: name.into(),
            account_id: AccountId::first(),
            enabled: true,
            key_prefix: prefix,
            key_hmac: hmac,
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllExceptBlocked,
            allowed_chats: Default::default(),
            chat_overrides: Default::default(),
            auto_approved_chats: Default::default(),
            rate_limit: Default::default(),
            created_at: 1,
            last_used_at: None,
            expires_at: None,
        };
        cfg.agents
            .push(make_agent("ag_a", "Agent A", gen_a.prefix, gen_a.key_hmac));
        cfg.agents
            .push(make_agent("ag_b", "Agent B", gen_b.prefix, gen_b.key_hmac));

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel::<Command>();
        let mut accounts = HashMap::new();
        accounts.insert(AccountId::first(), cmd_tx);
        let (approval_tx, _approval_rx) = mpsc::unbounded_channel();

        let ctx = Arc::new(ServerContext {
            config: Arc::new(RwLock::new(cfg)),
            review_queue: Arc::new(RwLock::new(Vec::new())),
            relay_sent_ids: Arc::new(RwLock::new(HashSet::new())),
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

        // Authenticate using X-API-Key header & register a wake-compatible webhook with Bearer token
        let reg_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "register_webhook",
                "arguments": {
                    "name": "OpenBot Wake",
                    "url": "http://127.0.0.1:9999/hooks/wake",
                    "auth_mode": "bearer_token",
                    "auth_token": "secret_wake_tok",
                    "payload_format": "wake_compatible",
                    "events": ["message.received", "reaction.received"],
                    "from_me_filter": "incoming_only",
                    "only_with_media": true,
                    "aggregate_enabled": true,
                    "aggregate_delay_secs": 300,
                    "typing_extend_enabled": true,
                    "typing_extend_secs": 60
                }
            }
        });
        let (st, body) = http_post(
            addr,
            "/mcp",
            &[("X-API-Key", gen_a.raw_key.as_str())],
            &reg_req.to_string(),
        )
        .await;
        assert_eq!(st, 200);
        let rpc: Value = serde_json::from_str(&body).unwrap();
        let payload: Value =
            serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["status"], "registered");
        assert!(payload["signing_secret"].as_str().unwrap().starts_with("whsec_"));
        let wh_id = payload["webhook"]["webhook_id"].as_str().unwrap().to_string();
        assert_eq!(payload["webhook"]["auth_mode"], "bearer_token");
        assert_eq!(payload["webhook"]["payload_format"], "wake_compatible");
        assert_eq!(payload["webhook"]["filters"]["only_with_media"], true);
        assert_eq!(payload["webhook"]["delay"]["aggregate_enabled"], true);
        assert_eq!(payload["webhook"]["delay"]["aggregate_delay_secs"], 300);
        assert_eq!(payload["webhook"]["delay"]["typing_extend_enabled"], true);
        assert_eq!(payload["webhook"]["delay"]["typing_extend_secs"], 60);

        // Agent B must NOT be able to modify or delete Agent A's webhook
        let auth_b = format!("Bearer {}", *gen_b.raw_key);
        let bad_del = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "delete_webhook",
                "arguments": { "webhook_id": wh_id }
            }
        });
        let (st, body) = http_post(
            addr,
            "/mcp",
            &[("Authorization", &auth_b)],
            &bad_del.to_string(),
        )
        .await;
        assert_eq!(st, 200);
        let rpc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(rpc["result"]["isError"], true);

        // Agent A can update and delete its own webhook
        let upd_req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "update_webhook",
                "arguments": {
                    "webhook_id": wh_id,
                    "only_with_media": false,
                    "trigger_keywords": ["urgent", "deploy"],
                    "trigger_keywords_all": true
                }
            }
        });
        let (st, body) = http_post(
            addr,
            "/mcp",
            &[("X-API-Key", gen_a.raw_key.as_str())],
            &upd_req.to_string(),
        )
        .await;
        assert_eq!(st, 200);
        let rpc: Value = serde_json::from_str(&body).unwrap();
        let upd: Value =
            serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(upd["webhook"]["filters"]["only_with_media"], false);
        assert_eq!(upd["webhook"]["filters"]["trigger_keywords_all"], true);

        let (st, body) = http_post(
            addr,
            "/mcp",
            &[("X-API-Key", gen_a.raw_key.as_str())],
            &bad_del.to_string(),
        )
        .await;
        assert_eq!(st, 200);
        let rpc: Value = serde_json::from_str(&body).unwrap();
        let del: Value =
            serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(del["status"], "deleted");

        let _ = shutdown_tx.send(true);
    }

    #[test]
    fn tools_list_includes_all_synced_action_tools_and_excludes_mark_chat_read() {
        let catalog = tools_list();
        let names: HashSet<&str> = catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "list_scheduled_messages",
            "schedule_message",
            "cancel_scheduled_message",
            "edit_message",
            "delete_message",
            "forward_message",
            "star_message",
            "pin_message",
            "send_poll",
            "vote_poll",
            "set_chat_state",
            "list_statuses",
            "publish_text_status",
            "like_status",
            "delete_status",
            "delete_draft",
        ] {
            assert!(names.contains(expected), "missing MCP tool {expected}");
        }
        assert!(!names.contains("mark_chat_read"));
    }

    #[tokio::test]
    async fn schedule_message_uses_write_guard_and_forward_checks_source_chat_policy() {
        let pepper = [17u8; 32];
        let generated = generate_agent_key_with_pepper(&pepper).unwrap();
        let mut cfg = McpConfig {
            enabled: true,
            ..Default::default()
        };
        let acct = AccountId::first();
        cfg.set_global_chat_level(&acct, "blocked@s.whatsapp.net".into(), ChatAccessLevel::Blocked);
        cfg.agents.push(McpAgent {
            id: "ag_sync".into(),
            name: "SyncAgent".into(),
            account_id: acct.clone(),
            enabled: true,
            key_prefix: generated.prefix.clone(),
            key_hmac: generated.key_hmac.clone(),
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllExceptBlocked,
            allowed_chats: Default::default(),
            chat_overrides: Default::default(),
            auto_approved_chats: Default::default(),
            rate_limit: RateLimitConfig::default(),
            created_at: 1,
            last_used_at: None,
            expires_at: None,
        });

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                if let Command::McpRead { reply, .. } = cmd {
                    let _ = reply.send(Ok(json!({
                        "chat_title": "Test Chat",
                        "is_locked": false,
                    })));
                }
            }
        });
        let mut accounts = HashMap::new();
        accounts.insert(acct, cmd_tx);

        let (approval_tx, mut approval_rx) = mpsc::unbounded_channel();
        let ctx = Arc::new(ServerContext {
            config: Arc::new(RwLock::new(cfg)),
            review_queue: Arc::new(RwLock::new(Vec::new())),
            relay_sent_ids: Arc::new(RwLock::new(HashSet::new())),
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
        tokio::spawn(serve(listener, Arc::clone(&ctx), shutdown_rx));

        // 1. forward_message from a Blocked chat must be denied even if to_chat_id is allowed.
        let fwd_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "forward_message",
                "arguments": {
                    "from_chat_id": "blocked@s.whatsapp.net",
                    "message_id": "m1",
                    "to_chat_id": "allowed@s.whatsapp.net"
                }
            }
        });
        let (st, body) = http_post(
            addr,
            "/mcp",
            &[(
                "Authorization",
                &format!("Bearer {}", generated.raw_key.as_str()),
            )],
            &fwd_req.to_string(),
        )
        .await;
        assert_eq!(st, 200);
        let rpc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(rpc["result"]["isError"], true);
        assert_eq!(rpc["result"]["structuredContent"]["decision"], "blocked_by_policy");

        // 2. schedule_message triggers write-guard popup and moves cleanly to Review Queue on defer.
        let future_ts = unix_now() + 3600;
        let sched_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "schedule_message",
                "arguments": {
                    "chat_id": "allowed@s.whatsapp.net",
                    "text": "Reminder at 5pm",
                    "send_at": future_ts
                }
            }
        });
        let auth_hdr = format!("Bearer {}", generated.raw_key.as_str());
        let client_task = tokio::spawn(async move {
            http_post(
                addr,
                "/mcp",
                &[("Authorization", auth_hdr.as_str())],
                &sched_req.to_string(),
            )
            .await
        });
        let mut pending = tokio::time::timeout(Duration::from_secs(3), approval_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            pending.preview,
            McpWritePreview::ScheduleMessage { .. }
        ));
        pending.resolve(ApprovalDecision::MoveToQueue);

        let (st2, body2) = client_task.await.unwrap();
        assert_eq!(st2, 200);
        let rpc2: Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(
            rpc2["result"]["structuredContent"]["status"],
            "queued_for_review"
        );
        assert_eq!(ctx.review_queue.read().unwrap().len(), 1);

        let _ = shutdown_tx.send(true);
    }
}
