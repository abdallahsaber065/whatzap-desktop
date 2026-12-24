//! Hardened outbound webhook dispatcher with SSRF protection, HMAC-SHA256 signing,
//! replay timestamps, exponential backoff retries, circuit breaker, and audit logging.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::model::{AccountId, ChatId, ChatKind};

use super::audit::{AuditDecision, AuditEntry, AuditLog, AuditSource, format_preview};
use super::auth::{RateBucket, RateLimiter, random_id, sign_webhook_payload};
use super::config::{
    McpConfig, WEBHOOK_CIRCUIT_THRESHOLD, WebhookAuthMode, WebhookConfig, WebhookEventKind,
    WebhookNetworkMode, WebhookPayloadFormat, WebhookPayloadMode,
};
use super::aggregate::{AggregationMeta, Aggregator, Directive, LiveChatState, WindowParams};
use super::policy::{WebhookMatchInput, should_dispatch_webhook};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const CIRCUIT_COOLDOWN_SECS: i64 = 5 * 60;
const RETRY_DELAYS_SECS: [u64; 3] = [2, 10, 30];

/// Internal WhatsApp event fed into the webhook dispatcher.
#[derive(Clone, Debug)]
pub struct WebhookTriggerEvent {
    pub account_id: AccountId,
    pub event_kind: WebhookEventKind,
    pub chat_id: ChatId,
    pub chat_title: String,
    pub chat_kind: ChatKind,
    pub is_locked: bool,
    pub from_me: bool,
    pub message_id: Option<String>,
    pub sender_id: Option<String>,
    pub sender_name: Option<String>,
    pub timestamp: i64,
    pub text_for_trigger: Option<String>,
    pub content_kind: Option<String>,
    pub has_media: bool,
    pub has_reply: bool,
    pub full_data: Value,
    /// Set on a delivery that combines several messages of one chat.
    pub aggregation: Option<AggregationMeta>,
}

/// Result of a manual "Send Test Event" action.
#[derive(Clone, Debug)]
pub struct WebhookTestOutcome {
    pub webhook_id: String,
    pub ok: bool,
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub message: String,
}

/// Validated target URL + resolved safe socket addresses pinned for `reqwest`.
#[derive(Clone, Debug)]
pub struct ValidatedWebhookTarget {
    pub url: reqwest::Url,
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

/// Validates an outbound custom HTTP header name and value against injection or reserved overrides.
pub fn validate_custom_header(name: &str, value: &str) -> Result<()> {
    let trimmed = name.trim();
    ensure!(!trimmed.is_empty(), "Header name cannot be empty");
    ensure!(trimmed.len() <= 64, "Header name is too long");
    ensure!(
        trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "Header name contains invalid characters"
    );
    ensure!(
        !value.contains('\r') && !value.contains('\n'),
        "Header value cannot contain line breaks"
    );
    ensure!(value.len() <= 2048, "Header value is too long");
    let lower = trimmed.to_ascii_lowercase();
    ensure!(
        !matches!(
            lower.as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "x-whatzap-signature-256"
                | "x-whatzap-timestamp"
                | "x-whatzap-delivery"
                | "x-whatzap-event"
        ),
        "Header '{trimmed}' is reserved by WhatZap Desktop"
    );
    Ok(())
}

/// Validates a webhook URL synchronously (for live UI feedback before DNS lookup).
pub fn validate_webhook_url_syntax(url_str: &str, mode: WebhookNetworkMode) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(url_str.trim()).context("Enter a valid URL")?;
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .context("URL must include a hostname")?;

    match mode {
        WebhookNetworkMode::LocalhostOnly => {
            ensure!(
                matches!(url.scheme(), "http" | "https"),
                "Localhost webhooks must use http:// or https://"
            );
            ensure!(
                is_loopback_hostname(host),
                "Localhost-only mode only allows 127.0.0.1, ::1, or localhost"
            );
        }
        WebhookNetworkMode::HttpsRemote => {
            ensure!(
                url.scheme() == "https",
                "Remote webhooks must use https:// (plain HTTP is blocked)"
            );
            ensure!(
                !is_loopback_hostname(host),
                "Use Localhost-only mode for local endpoints"
            );
        }
    }
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "Webhook URLs must not embed credentials"
    );
    Ok(url)
}

/// Resolves DNS immediately before connecting and verifies every resolved IP
/// against strict SSRF boundaries.
pub async fn validate_webhook_target(
    url_str: &str,
    mode: WebhookNetworkMode,
) -> Result<ValidatedWebhookTarget> {
    let url = validate_webhook_url_syntax(url_str, mode)?;
    let host = url.host_str().unwrap().to_string();
    let port = url.port_or_known_default().context("URL has no valid port")?;

    let mut resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
        .await
        .with_context(|| format!("Could not resolve host {host}"))?
        .collect();
    ensure!(!resolved.is_empty(), "Host {host} resolved to no IP addresses");

    for addr in &resolved {
        let ip = addr.ip();
        match mode {
            WebhookNetworkMode::LocalhostOnly => {
                if !ip.is_loopback() {
                    bail!(
                        "SSRF guard blocked non-loopback address {ip} for localhost webhook"
                    );
                }
            }
            WebhookNetworkMode::HttpsRemote => {
                if is_forbidden_remote_ip(ip) {
                    bail!(
                        "SSRF guard blocked private, loopback, or metadata address {ip}"
                    );
                }
            }
        }
    }

    // Prefer IPv4 (`127.0.0.1`) ahead of IPv6 (`::1`) for `localhost` so local
    // receivers bound only to IPv4 connect cleanly on Windows/macOS/Linux.
    resolved.sort_by_key(SocketAddr::is_ipv6);
    resolved.dedup();

    Ok(ValidatedWebhookTarget {
        url,
        host,
        addrs: resolved,
    })
}

fn is_loopback_hostname(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']);
    h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1"
}

/// Returns true for any IP that must never be reached by a remote HTTPS webhook
/// (loopback, RFC1918 private, link-local / cloud metadata `169.254.x.x`, CGNAT,
/// multicast, unspecified, IPv6 ULA/link-local/mapped-v4).
pub fn is_forbidden_remote_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_documentation()
                // 100.64.0.0/10 CGNAT / Tailscale / internal cloud ranges
                || (a == 100 && (64..=127).contains(&b))
                // 0.0.0.0/8
                || a == 0
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_remote_ip(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unspecified()
                // fc00::/7 unique local (ULA)
                || (seg0 & 0xfe00) == 0xfc00
                // fe80::/10 link-local
                || (seg0 & 0xffc0) == 0xfe80
        }
    }
}

/// Builds the JSON payload respecting `WebhookPayloadMode` and `WebhookPayloadFormat`.
pub fn build_webhook_payload(
    webhook: &WebhookConfig,
    event: &WebhookTriggerEvent,
    delivery_id: &str,
    now_unix: i64,
) -> Value {
    let mut base_meta = json!({
        "account_id": event.account_id.as_str(),
        "chat_id": event.chat_id,
        "chat_title": event.chat_title,
        "chat_kind": match event.chat_kind {
            ChatKind::Direct => "direct",
            ChatKind::Group => "group",
            ChatKind::Broadcast => "channel",
        },
        "from_me": event.from_me,
        "message_id": event.message_id,
        "sender_id": event.sender_id,
        "sender_name": event.sender_name,
        "timestamp": event.timestamp,
        "content_kind": event.content_kind,
        "has_media": event.has_media,
        "has_reply": event.has_reply,
    });
    if let (Some(meta), Some(map)) = (&event.aggregation, base_meta.as_object_mut()) {
        map.insert("aggregated".into(), json!(true));
        map.insert("message_count".into(), json!(meta.message_count));
        map.insert("first_message_at".into(), json!(meta.first_message_at));
        map.insert("last_message_at".into(), json!(meta.last_message_at));
        map.insert("waited_secs".into(), json!(meta.waited_secs));
        map.insert(
            "typing_extended_secs".into(),
            json!(meta.typing_extended_secs),
        );
    }

    let standard = match webhook.payload_mode {
        WebhookPayloadMode::MetadataOnly => json!({
            "delivery_id": delivery_id,
            "event": event.event_kind.wire_name(),
            "sent_at": now_unix,
            "payload_mode": "metadata_only",
            "data": base_meta,
        }),
        WebhookPayloadMode::Full => json!({
            "delivery_id": delivery_id,
            "event": event.event_kind.wire_name(),
            "sent_at": now_unix,
            "payload_mode": "full",
            "meta": base_meta,
            "data": event.full_data,
        }),
    };

    match webhook.payload_format {
        WebhookPayloadFormat::WhatZapStandard => standard,
        WebhookPayloadFormat::WakeCompatible => {
            let sender = event
                .sender_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(event.sender_id.as_deref())
                .unwrap_or("Contact");
            let count_note = event
                .aggregation
                .as_ref()
                .map(|meta| format!(" ({} messages)", meta.message_count))
                .unwrap_or_default();
            let summary = match webhook.payload_mode {
                WebhookPayloadMode::MetadataOnly => format!(
                    "WhatsApp {} in {} (chat_id={}){count_note}",
                    event.event_kind.wire_name(),
                    event.chat_title,
                    event.chat_id
                ),
                WebhookPayloadMode::Full => {
                    if let Some(txt) = event.text_for_trigger.as_deref().filter(|t| !t.trim().is_empty()) {
                        format!(
                            "WhatsApp {} from {} in {}{count_note}: {}",
                            event.event_kind.wire_name(),
                            sender,
                            event.chat_title,
                            txt.trim()
                        )
                    } else {
                        format!(
                            "WhatsApp {} from {} in {}",
                            event.event_kind.wire_name(),
                            sender,
                            event.chat_title
                        )
                    }
                }
            };
            json!({
                "text": summary,
                "mode": "now",
                "whatzap": standard,
            })
        }
    }
}

/// Applies configured outbound auth headers (`BearerToken` / `CustomHeader`) and
/// validated extra headers onto a `reqwest::RequestBuilder`.
fn apply_outbound_auth_and_headers(
    mut req: reqwest::RequestBuilder,
    webhook: &WebhookConfig,
) -> Result<reqwest::RequestBuilder, String> {
    let raw_token = webhook.auth_token.trim();
    match webhook.auth_mode {
        WebhookAuthMode::None => {}
        WebhookAuthMode::BearerToken => {
            if !raw_token.is_empty() {
                // Avoid double-prefixing if the user already pasted "Bearer <token>".
                let token_only = raw_token
                    .strip_prefix("Bearer ")
                    .or_else(|| raw_token.strip_prefix("bearer "))
                    .unwrap_or(raw_token)
                    .trim();
                validate_custom_header("Authorization", token_only)
                    .map_err(|e| e.to_string())?;
                req = req.header("Authorization", format!("Bearer {token_only}"));
            }
        }
        WebhookAuthMode::CustomHeader => {
            let header_name = webhook.auth_header_name.trim();
            if !header_name.is_empty() && !raw_token.is_empty() {
                validate_custom_header(header_name, raw_token).map_err(|e| e.to_string())?;
                req = req.header(header_name, raw_token);
            }
        }
    }
    for (k, v) in &webhook.custom_headers {
        let k_trim = k.trim();
        let v_trim = v.trim();
        if k_trim.is_empty() {
            continue;
        }
        validate_custom_header(k_trim, v_trim).map_err(|e| e.to_string())?;
        req = req.header(k_trim, v_trim);
    }
    Ok(req)
}

/// Performs one SSRF-validated, HMAC-signed HTTP POST delivery without redirects.
async fn post_signed_webhook(
    webhook: &WebhookConfig,
    event_wire_name: &str,
    delivery_id: &str,
    body_bytes: Vec<u8>,
    timestamp: i64,
) -> Result<(u16, u64), (Option<u16>, u64, String)> {
    let started = Instant::now();
    let target = validate_webhook_target(&webhook.url, webhook.network_mode)
        .await
        .map_err(|e| (None, started.elapsed().as_millis() as u64, e.to_string()))?;

    crate::proxy::https_ready();
    let signature = sign_webhook_payload(&webhook.signing_secret, timestamp, &body_bytes);

    // For multi-address hosts (like `localhost` resolving to both 127.0.0.1 and ::1),
    // try each validated address in order on transport/connect failure.
    let mut last_connect_err: Option<String> = None;
    for addr in &target.addrs {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .no_proxy()
            .resolve_to_addrs(&target.host, std::slice::from_ref(addr))
            .user_agent(format!(
                "WhatZap-Desktop-Webhook/{}",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .map_err(|e| (None, started.elapsed().as_millis() as u64, e.to_string()))?;

        let req = client
            .post(target.url.clone())
            .header("Content-Type", "application/json")
            .header("X-WhatZap-Event", event_wire_name)
            .header("X-WhatZap-Delivery", delivery_id)
            .header("X-WhatZap-Timestamp", timestamp.to_string())
            .header("X-WhatZap-Signature-256", signature.clone())
            .body(body_bytes.clone());
        let req = apply_outbound_auth_and_headers(req, webhook)
            .map_err(|e| (None, started.elapsed().as_millis() as u64, e))?;

        match req.send().await {
            Ok(response) => {
                let status = response.status().as_u16();
                let latency_ms = started.elapsed().as_millis() as u64;
                if (200..300).contains(&status) {
                    return Ok((status, latency_ms));
                }
                let reason = response.status().canonical_reason().unwrap_or("");
                let snippet = response
                    .text()
                    .await
                    .ok()
                    .map(|t| {
                        let cleaned = t.split_whitespace().collect::<Vec<_>>().join(" ");
                        let mut s: String = cleaned.chars().take(180).collect();
                        if cleaned.chars().count() > 180 {
                            s.push('…');
                        }
                        s
                    })
                    .filter(|s| !s.is_empty());
                let detail = match (reason.is_empty(), snippet) {
                    (false, Some(body)) => format!("HTTP {status} {reason}: {body}"),
                    (true, Some(body)) => format!("HTTP {status}: {body}"),
                    (false, None) => format!("HTTP {status} {reason}"),
                    (true, None) => format!("HTTP {status}"),
                };
                return Err((Some(status), latency_ms, detail));
            }
            Err(err) => {
                let is_connect = err.is_connect();
                last_connect_err = Some(err.to_string());
                if !is_connect {
                    break;
                }
            }
        }
    }

    Err((
        None,
        started.elapsed().as_millis() as u64,
        last_connect_err.unwrap_or_else(|| "Webhook delivery failed".into()),
    ))
}

/// Sends a single signed `webhook.test` ping and records it in the audit log.
pub async fn send_test_event(
    webhook: WebhookConfig,
    audit: Arc<AuditLog>,
) -> WebhookTestOutcome {
    let now = unix_now();
    let delivery_id = random_id("whdel");
    let standard = json!({
        "delivery_id": delivery_id,
        "event": "webhook.test",
        "sent_at": now,
        "data": {
            "webhook_id": webhook.id,
            "webhook_name": webhook.name,
            "account_id": webhook.account_id.as_str(),
            "message": "Test webhook delivery from WhatZap Desktop"
        }
    });
    let payload = match webhook.payload_format {
        WebhookPayloadFormat::WhatZapStandard => standard,
        WebhookPayloadFormat::WakeCompatible => json!({
            "text": "Test webhook delivery from WhatZap Desktop",
            "mode": "now",
            "whatzap": standard,
        }),
    };
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    match post_signed_webhook(&webhook, "webhook.test", &delivery_id, body, now).await {
        Ok((status, latency_ms)) => {
            let _ = audit.record(&AuditEntry {
                id: 0,
                timestamp: now,
                source: AuditSource::Webhook,
                actor_id: Some(webhook.id.clone()),
                actor_name: webhook.name.clone(),
                account_id: Some(webhook.account_id.as_str().to_string()),
                action: "webhook.test".into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Delivered,
                detail: Some(format!("HTTP {status}")),
                preview: None,
                latency_ms,
            });
            WebhookTestOutcome {
                webhook_id: webhook.id,
                ok: true,
                status: Some(status),
                latency_ms,
                message: format!("Delivered (HTTP {status}) in {latency_ms} ms"),
            }
        }
        Err((status, latency_ms, err)) => {
            let _ = audit.record(&AuditEntry {
                id: 0,
                timestamp: now,
                source: AuditSource::Webhook,
                actor_id: Some(webhook.id.clone()),
                actor_name: webhook.name.clone(),
                account_id: Some(webhook.account_id.as_str().to_string()),
                action: "webhook.test".into(),
                chat_id: None,
                chat_title: None,
                decision: AuditDecision::Failed,
                detail: Some(err.clone()),
                preview: None,
                latency_ms,
            });
            WebhookTestOutcome {
                webhook_id: webhook.id,
                ok: false,
                status,
                latency_ms,
                message: err,
            }
        }
    }
}

/// Settings and guards a window is held to, read from the live configuration.
fn window_directive(
    cfg: &McpConfig,
    webhook_id: &str,
    last: &WebhookTriggerEvent,
    live: &LiveChatState,
    app_locked: bool,
    now: i64,
) -> Directive {
    let Some(wh) = cfg.webhooks.iter().find(|w| w.id == webhook_id) else {
        return Directive::Discard;
    };
    if !wh.enabled {
        return Directive::Discard;
    }
    // The chat may have been locked since the window opened.
    if live.is_locked(last.account_id.as_str(), &last.chat_id) {
        return Directive::Discard;
    }
    // Only the text trigger was judged when the window opened: everything
    // else (scope, blocked chats, filters) is checked again before delivery.
    let relaxed = relaxed_for_context(wh);
    let input = match_input(last, false, now);
    if !should_dispatch_webhook(cfg, &relaxed, &input) {
        return Directive::Discard;
    }
    if app_locked && cfg.pause_when_locked {
        return Directive::Hold;
    }
    if !wh.aggregation_active() {
        return Directive::FlushNow;
    }
    Directive::Wait(WindowParams {
        delay_secs: i64::from(wh.aggregate_delay()),
        typing_extend_secs: wh.typing_extend().map(i64::from),
    })
}

/// The webhook with its text trigger removed: once a window is open, the
/// messages that make up the conversation join it even when they do not
/// carry the trigger themselves.
fn relaxed_for_context(webhook: &WebhookConfig) -> WebhookConfig {
    let mut relaxed = webhook.clone();
    relaxed.trigger_prefix.clear();
    relaxed.trigger_keywords.clear();
    relaxed
}

fn match_input(event: &WebhookTriggerEvent, app_locked: bool, now: i64) -> WebhookMatchInput<'_> {
    WebhookMatchInput {
        event_kind: event.event_kind,
        account_id: event.account_id.as_str(),
        chat_id: &event.chat_id,
        chat_kind: event.chat_kind,
        is_locked: event.is_locked,
        app_locked,
        from_me: event.from_me,
        sender_id: event.sender_id.as_deref(),
        content_kind: event.content_kind.as_deref(),
        has_media: event.has_media,
        has_reply: event.has_reply,
        text_for_trigger: event.text_for_trigger.as_deref(),
        now_unix: now,
    }
}

/// Everything a delivery needs besides the event itself.
struct Pipeline {
    config: Arc<RwLock<McpConfig>>,
    audit: Arc<AuditLog>,
    rate_limiter: Arc<Mutex<RateLimiter>>,
    on_config_dirty: Arc<dyn Fn() + Send + Sync>,
}

impl Pipeline {
    /// Applies the per-webhook rate limit, then delivers on its own task.
    fn dispatch(&self, wh: WebhookConfig, event: WebhookTriggerEvent, now: i64, log_previews: bool) {
        let allowed = {
            let mut limiter = self.rate_limiter.lock().unwrap_or_else(|p| p.into_inner());
            limiter.allow(RateBucket::Webhook(wh.id.clone()), wh.rate_limit_per_min)
        };
        if !allowed {
            let _ = self.audit.record(&AuditEntry {
                id: 0,
                timestamp: now,
                source: AuditSource::Webhook,
                actor_id: Some(wh.id.clone()),
                actor_name: wh.name.clone(),
                account_id: Some(wh.account_id.as_str().to_string()),
                action: event.event_kind.wire_name().into(),
                chat_id: Some(event.chat_id.clone()),
                chat_title: Some(event.chat_title.clone()),
                decision: AuditDecision::RateLimited,
                detail: Some("Per-webhook rate limit exceeded".into()),
                preview: None,
                latency_ms: 0,
            });
            return;
        }
        let cfg_arc = Arc::clone(&self.config);
        let audit_arc = Arc::clone(&self.audit);
        let dirty_cb = Arc::clone(&self.on_config_dirty);
        tokio::spawn(async move {
            deliver_with_retries(wh, event, log_previews, cfg_arc, audit_arc, dirty_cb).await;
        });
    }
}

/// Runs the background webhook dispatch loop on the MCP Tokio runtime.
///
/// Webhooks that wait and combine hold incoming messages in an in-memory
/// [`Aggregator`]; a one second timer (only while a window is open) delivers
/// the combined events once their countdown, plus any typing extension, ends.
pub async fn run_webhook_worker(
    mut rx: mpsc::Receiver<WebhookTriggerEvent>,
    config: Arc<RwLock<McpConfig>>,
    app_locked: Arc<std::sync::atomic::AtomicBool>,
    audit: Arc<AuditLog>,
    rate_limiter: Arc<Mutex<RateLimiter>>,
    on_config_dirty: Arc<dyn Fn() + Send + Sync>,
    live: Arc<LiveChatState>,
) {
    let pipe = Pipeline {
        config: Arc::clone(&config),
        audit,
        rate_limiter,
        on_config_dirty,
    };
    let mut windows = Aggregator::default();
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            received = rx.recv() => {
                let Some(event) = received else { break };
                let now = unix_now();
                let locked_now = app_locked.load(std::sync::atomic::Ordering::Relaxed);
                let (targets, log_previews) = {
                    let cfg = config.read().unwrap_or_else(|p| p.into_inner());
                    let incoming_message = event.event_kind == WebhookEventKind::MessageReceived
                        && !event.from_me;
                    let mut targets: Vec<(WebhookConfig, bool)> = Vec::new();
                    for wh in &cfg.webhooks {
                        let combine = incoming_message && wh.aggregation_active();
                        // A window already open for this chat takes the
                        // message even when only the trigger is missing.
                        let joins = combine && windows.has_window(&wh.id, &event.chat_id);
                        let candidate = if joins { relaxed_for_context(wh) } else { wh.clone() };
                        let input = match_input(&event, locked_now, now);
                        if should_dispatch_webhook(&cfg, &candidate, &input) {
                            targets.push((wh.clone(), combine));
                        }
                    }
                    (targets, cfg.log_message_previews)
                };
                for (wh, combine) in targets {
                    if combine {
                        if let Some(ready) = windows.push(&wh.id, event.clone(), now) {
                            pipe.dispatch(wh, ready.event, now, log_previews);
                        }
                    } else {
                        pipe.dispatch(wh, event.clone(), now, log_previews);
                    }
                }
                live.set_pending(windows.len());
            }
            _ = ticker.tick(), if !windows.is_empty() => {
                let now = unix_now();
                let locked_now = app_locked.load(std::sync::atomic::Ordering::Relaxed);
                let (ready, log_previews) = {
                    let cfg = config.read().unwrap_or_else(|p| p.into_inner());
                    let ready = windows.tick(
                        now,
                        &|last| live.is_typing(last.account_id.as_str(), &last.chat_id),
                        &mut |id, last| window_directive(&cfg, id, last, &live, locked_now, now),
                    );
                    (ready, cfg.log_message_previews)
                };
                for item in ready {
                    let wh = {
                        let cfg = config.read().unwrap_or_else(|p| p.into_inner());
                        cfg.webhooks.iter().find(|w| w.id == item.webhook_id).cloned()
                    };
                    if let Some(wh) = wh {
                        pipe.dispatch(wh, item.event, now, log_previews);
                    }
                }
                live.set_pending(windows.len());
            }
        }
    }
    if !windows.is_empty() {
        log::info!(
            "mcp: webhook worker stopping with {} open message window(s); they are not delivered",
            windows.len()
        );
    }
}

async fn deliver_with_retries(
    webhook: WebhookConfig,
    event: WebhookTriggerEvent,
    log_previews: bool,
    config: Arc<RwLock<McpConfig>>,
    audit: Arc<AuditLog>,
    on_config_dirty: Arc<dyn Fn() + Send + Sync>,
) {
    let delivery_id = random_id("whdel");
    let wire_name = event.event_kind.wire_name();
    let preview = format_preview(event.text_for_trigger.as_deref(), log_previews);

    let mut attempt = 0usize;
    loop {
        let now = unix_now();
        let payload = build_webhook_payload(&webhook, &event, &delivery_id, now);
        let body = serde_json::to_vec(&payload).unwrap_or_default();

        match post_signed_webhook(&webhook, wire_name, &delivery_id, body, now).await {
            Ok((status, latency_ms)) => {
                {
                    let mut cfg = config.write().unwrap_or_else(|p| p.into_inner());
                    if let Some(wh) = cfg.webhook_mut(&webhook.id) {
                        wh.consecutive_failures = 0;
                        wh.circuit_open_until = None;
                        wh.total_delivered = wh.total_delivered.saturating_add(1);
                        wh.last_status = Some(status);
                        wh.last_latency_ms = Some(latency_ms);
                        wh.last_delivered_at = Some(now);
                        wh.last_error = None;
                    }
                }
                on_config_dirty();
                let _ = audit.record(&AuditEntry {
                    id: 0,
                    timestamp: now,
                    source: AuditSource::Webhook,
                    actor_id: Some(webhook.id.clone()),
                    actor_name: webhook.name.clone(),
                    account_id: Some(webhook.account_id.as_str().to_string()),
                    action: wire_name.into(),
                    chat_id: Some(event.chat_id.clone()),
                    chat_title: Some(event.chat_title.clone()),
                    decision: AuditDecision::Delivered,
                    detail: Some(match &event.aggregation {
                        Some(meta) => format!("HTTP {status} (combined {} messages)", meta.message_count),
                        None => format!("HTTP {status}"),
                    }),
                    preview,
                    latency_ms,
                });
                return;
            }
            Err((status, latency_ms, err)) => {
                let retryable = status.is_none() || status.is_some_and(|s| s >= 500 || s == 429);
                if retryable && attempt < RETRY_DELAYS_SECS.len() {
                    let delay = RETRY_DELAYS_SECS[attempt];
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    continue;
                }

                {
                    let mut cfg = config.write().unwrap_or_else(|p| p.into_inner());
                    if let Some(wh) = cfg.webhook_mut(&webhook.id) {
                        wh.consecutive_failures = wh.consecutive_failures.saturating_add(1);
                        wh.total_failed = wh.total_failed.saturating_add(1);
                        wh.last_status = status;
                        wh.last_latency_ms = Some(latency_ms);
                        wh.last_error = Some(err.clone());
                        if wh.consecutive_failures >= WEBHOOK_CIRCUIT_THRESHOLD {
                            wh.circuit_open_until = Some(now + CIRCUIT_COOLDOWN_SECS);
                        }
                    }
                }
                on_config_dirty();
                let _ = audit.record(&AuditEntry {
                    id: 0,
                    timestamp: now,
                    source: AuditSource::Webhook,
                    actor_id: Some(webhook.id.clone()),
                    actor_name: webhook.name.clone(),
                    account_id: Some(webhook.account_id.as_str().to_string()),
                    action: wire_name.into(),
                    chat_id: Some(event.chat_id.clone()),
                    chat_title: Some(event.chat_title.clone()),
                    decision: AuditDecision::Failed,
                    detail: Some(err),
                    preview,
                    latency_ms,
                });
                return;
            }
        }
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn ssrf_validator_blocks_private_metadata_and_plain_remote_http() {
        // Localhost mode allows loopback and rejects external hosts.
        assert!(validate_webhook_url_syntax(
            "http://127.0.0.1:8787/hook",
            WebhookNetworkMode::LocalhostOnly
        )
        .is_ok());
        assert!(validate_webhook_url_syntax(
            "https://example.com/hook",
            WebhookNetworkMode::LocalhostOnly
        )
        .is_err());

        // Remote HTTPS mode rejects plain HTTP and loopback.
        assert!(validate_webhook_url_syntax(
            "http://example.com/hook",
            WebhookNetworkMode::HttpsRemote
        )
        .is_err());
        assert!(validate_webhook_url_syntax(
            "https://127.0.0.1:8443/hook",
            WebhookNetworkMode::HttpsRemote
        )
        .is_err());
        assert!(validate_webhook_url_syntax(
            "https://hooks.example.com/whatzap",
            WebhookNetworkMode::HttpsRemote
        )
        .is_ok());

        // Forbidden remote IPs: cloud metadata, RFC1918, CGNAT, loopback, IPv6 ULA/link-local.
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))));
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))));
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
        assert!(is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(is_forbidden_remote_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(is_forbidden_remote_ip(IpAddr::V6(
            "fd00::1".parse().unwrap()
        )));
        assert!(is_forbidden_remote_ip(IpAddr::V6(
            "fe80::1".parse().unwrap()
        )));
        assert!(!is_forbidden_remote_ip(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))));
    }

    #[tokio::test]
    async fn signed_webhook_delivery_verifies_hmac_and_logs_audit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let secret = "whsec_test_secret_1234567890".to_string();
        let expected_secret = secret.clone();

        let receiver = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let raw = String::from_utf8_lossy(&buf[..n]).to_string();
            let (head, body) = raw.split_once("\r\n\r\n").unwrap();

            let mut sig = String::new();
            let mut ts = 0i64;
            let mut ev = String::new();
            let mut auth = String::new();
            for line in head.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "x-whatzap-signature-256" => sig = v.trim().to_string(),
                        "x-whatzap-timestamp" => ts = v.trim().parse().unwrap_or(0),
                        "x-whatzap-event" => ev = v.trim().to_string(),
                        "authorization" => auth = v.trim().to_string(),
                        _ => {}
                    }
                }
            }
            assert_eq!(ev, "webhook.test");
            assert_eq!(auth, "Bearer tok_receiver_42");
            let parsed_body: Value = serde_json::from_str(body).unwrap();
            assert_eq!(parsed_body["mode"], "now");
            assert!(parsed_body["text"].as_str().unwrap().contains("WhatZap Desktop"));
            assert!(crate::mcp::auth::verify_webhook_signature(
                &expected_secret,
                ts,
                body.as_bytes(),
                &sig
            ));

            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
        });

        let webhook = WebhookConfig {
            id: "wh_test".into(),
            name: "Local Test".into(),
            account_id: AccountId::first(),
            url: format!("http://127.0.0.1:{}/hook", addr.port()),
            signing_secret: secret,
            auth_mode: WebhookAuthMode::BearerToken,
            auth_token: "Bearer tok_receiver_42".into(),
            payload_format: WebhookPayloadFormat::WakeCompatible,
            ..Default::default()
        };

        let audit = Arc::new(AuditLog::in_memory().unwrap());
        let outcome = send_test_event(webhook, Arc::clone(&audit)).await;
        receiver.await.unwrap();

        assert!(outcome.ok);
        assert_eq!(outcome.status, Some(200));
        let rows = audit.query(&Default::default(), 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].decision, AuditDecision::Delivered);
    }
}
