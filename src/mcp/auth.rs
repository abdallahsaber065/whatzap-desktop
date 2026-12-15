//! Cryptographic API key generation, HMAC-SHA256 verification, webhook signing,
//! and sliding-window rate limiting for MCP agents and webhooks.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::config::McpAgent;

type HmacSha256 = Hmac<Sha256>;

/// Freshly generated agent credentials. `raw_key` must only be shown once to the
/// user and never persisted to disk.
pub struct GeneratedAgentKey {
    pub raw_key: Zeroizing<String>,
    pub prefix: String,
    pub key_hmac: String,
}

/// Generates a random ID suitable for agent/webhook/delivery identifiers.
pub fn random_id(prefix: &str) -> String {
    let mut bytes = [0u8; 12];
    let _ = getrandom::fill(&mut bytes);
    format!("{prefix}_{}", hex_encode(&bytes))
}

/// Generates a high-entropy MCP bearer key (`wzmcp_<8hex>_<43b64url>`), its
/// display prefix, and its peppered HMAC-SHA256 digest.
pub fn generate_agent_key() -> Result<GeneratedAgentKey> {
    let pepper = crate::archive::mcp_auth_pepper()?;
    generate_agent_key_with_pepper(&pepper)
}

/// Generates a key using an explicit pepper (used directly in tests).
pub fn generate_agent_key_with_pepper(pepper: &[u8; 32]) -> Result<GeneratedAgentKey> {
    let mut id_bytes = [0u8; 4];
    let mut secret_bytes = [0u8; 32];
    getrandom::fill(&mut id_bytes).context("Could not generate key prefix")?;
    getrandom::fill(&mut secret_bytes).context("Could not generate key secret")?;

    let prefix = format!("wzmcp_{}", hex_encode(&id_bytes));
    let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret_bytes);
    let raw_key = Zeroizing::new(format!("{prefix}_{secret}"));
    let key_hmac = compute_key_hmac(pepper, &raw_key);

    Ok(GeneratedAgentKey {
        raw_key,
        prefix,
        key_hmac,
    })
}

/// Generates a high-entropy webhook signing secret (`whsec_<43b64url>`).
pub fn generate_webhook_secret() -> Result<Zeroizing<String>> {
    let mut secret_bytes = [0u8; 32];
    getrandom::fill(&mut secret_bytes).context("Could not generate webhook signing secret")?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret_bytes);
    Ok(Zeroizing::new(format!("whsec_{encoded}")))
}

/// Computes `hex(HMAC-SHA256(pepper, raw_key))`.
pub fn compute_key_hmac(pepper: &[u8; 32], raw_key: &str) -> String {
    let mut mac =
        <HmacSha256 as KeyInit>::new_from_slice(pepper).expect("HMAC accepts any key length");
    mac.update(raw_key.as_bytes());
    hex_encode(&mac.finalize().into_bytes())
}

/// Computes webhook signature header value: `sha256=<hex(HMAC-SHA256(secret, "{timestamp}.{body}"))>`.
pub fn sign_webhook_payload(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("sha256={}", hex_encode(&mac.finalize().into_bytes()))
}

/// Constant-time equality comparison for equal-length or unequal-length byte slices
/// (avoids deprecated `ring::constant_time::verify_slices_are_equal`).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// Constant-time verification of a webhook signature header.
pub fn verify_webhook_signature(secret: &str, timestamp: i64, body: &[u8], header: &str) -> bool {
    let expected = sign_webhook_payload(secret, timestamp, body);
    constant_time_eq(expected.as_bytes(), header.as_bytes())
}

/// Outcome of authenticating an incoming `Authorization: Bearer ...` header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthFailure {
    MissingToken,
    InvalidToken,
    AgentDisabled {
        agent_id: String,
        agent_name: String,
    },
    KeyExpired {
        agent_id: String,
        agent_name: String,
    },
}

/// Verifies a bearer token against all registered agents in constant time.
pub fn verify_bearer_token<'a>(
    token: &str,
    agents: &'a [McpAgent],
    now_unix: i64,
) -> Result<&'a McpAgent, AuthFailure> {
    let pepper = crate::archive::mcp_auth_pepper().map_err(|_| AuthFailure::InvalidToken)?;
    verify_bearer_token_with_pepper(token, agents, &pepper, now_unix)
}

/// Pepper-explicit token verification (also used in tests).
pub fn verify_bearer_token_with_pepper<'a>(
    token: &str,
    agents: &'a [McpAgent],
    pepper: &[u8; 32],
    now_unix: i64,
) -> Result<&'a McpAgent, AuthFailure> {
    let token = token.trim();
    if token.is_empty() {
        return Err(AuthFailure::MissingToken);
    }
    let candidate_hmac = compute_key_hmac(pepper, token);
    let mut matched: Option<&'a McpAgent> = None;

    // Scan every agent so verification time does not short-circuit on index.
    for agent in agents {
        if constant_time_eq(candidate_hmac.as_bytes(), agent.key_hmac.as_bytes()) {
            matched = Some(agent);
        }
    }

    let Some(agent) = matched else {
        return Err(AuthFailure::InvalidToken);
    };
    if !agent.enabled {
        return Err(AuthFailure::AgentDisabled {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
        });
    }
    if agent.expires_at.is_some_and(|exp| exp <= now_unix) {
        return Err(AuthFailure::KeyExpired {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
        });
    }
    Ok(agent)
}

/// Extracts the bearer token from an HTTP `Authorization` header value.
pub fn parse_bearer_header(header: &str) -> Option<&str> {
    let (scheme, rest) = header.trim().split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = rest.trim();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

/// Bucket identifier for sliding-window rate limiting.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RateBucket {
    AgentRead(String),
    AgentMedia(String),
    AgentWrite(String),
    Webhook(String),
}

/// Simple 60-second sliding-window rate limiter.
#[derive(Default)]
pub struct RateLimiter {
    windows: HashMap<RateBucket, VecDeque<Instant>>,
}

impl RateLimiter {
    /// Records one hit if below `limit_per_min`; returns `false` if rate limited.
    pub fn allow(&mut self, bucket: RateBucket, limit_per_min: u32) -> bool {
        self.allow_at(bucket, limit_per_min, Instant::now())
    }

    pub fn allow_at(&mut self, bucket: RateBucket, limit_per_min: u32, now: Instant) -> bool {
        if limit_per_min == 0 {
            return false;
        }
        let cutoff = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        let queue = self.windows.entry(bucket).or_default();
        while queue.front().is_some_and(|&ts| ts <= cutoff) {
            queue.pop_front();
        }
        if queue.len() >= limit_per_min as usize {
            return false;
        }
        queue.push_back(now);
        true
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::config::{ChatScopeMode, RateLimitConfig, WritePolicy};
    use crate::model::AccountId;

    fn sample_agent(id: &str, key_prefix: String, key_hmac: String) -> McpAgent {
        McpAgent {
            id: id.into(),
            name: "Claude".into(),
            account_id: AccountId::first(),
            enabled: true,
            key_prefix,
            key_hmac,
            allow_read: true,
            allow_media_download: true,
            allow_write: true,
            write_policy: WritePolicy::AlwaysAsk,
            chat_scope: ChatScopeMode::AllExceptBlocked,
            allowed_chats: Default::default(),
            chat_overrides: Default::default(),
            auto_approved_chats: Default::default(),
            rate_limit: RateLimitConfig::default(),
            created_at: 100,
            last_used_at: None,
            expires_at: None,
        }
    }

    #[test]
    fn key_generation_and_verification_succeed_and_reject_invalid() {
        let pepper = [7u8; 32];
        let generated = generate_agent_key_with_pepper(&pepper).unwrap();
        assert!(generated.prefix.starts_with("wzmcp_"));
        assert!(generated.raw_key.starts_with(&generated.prefix));

        let agents = vec![sample_agent(
            "ag_1",
            generated.prefix.clone(),
            generated.key_hmac.clone(),
        )];
        let ok =
            verify_bearer_token_with_pepper(&generated.raw_key, &agents, &pepper, 1_000).unwrap();
        assert_eq!(ok.id, "ag_1");

        let bad = verify_bearer_token_with_pepper("wzmcp_deadbeef_wrong", &agents, &pepper, 1_000);
        assert_eq!(bad, Err(AuthFailure::InvalidToken));
    }

    #[test]
    fn disabled_and_expired_agents_are_rejected() {
        let pepper = [9u8; 32];
        let generated = generate_agent_key_with_pepper(&pepper).unwrap();
        let mut agent = sample_agent("ag_1", generated.prefix, generated.key_hmac);
        agent.enabled = false;
        assert!(matches!(
            verify_bearer_token_with_pepper(&generated.raw_key, &[agent.clone()], &pepper, 1_000),
            Err(AuthFailure::AgentDisabled { .. })
        ));

        agent.enabled = true;
        agent.expires_at = Some(500);
        assert!(matches!(
            verify_bearer_token_with_pepper(&generated.raw_key, &[agent], &pepper, 1_000),
            Err(AuthFailure::KeyExpired { .. })
        ));
    }

    #[test]
    fn webhook_hmac_signature_verifies_and_detects_tampering() {
        let secret = generate_webhook_secret().unwrap();
        assert!(secret.starts_with("whsec_"));
        let body = br#"{"event":"message.received","chat_id":"123@s.whatsapp.net"}"#;
        let sig = sign_webhook_payload(&secret, 1_700_000_000, body);
        assert!(sig.starts_with("sha256="));
        assert!(verify_webhook_signature(&secret, 1_700_000_000, body, &sig));
        assert!(!verify_webhook_signature(
            &secret,
            1_700_000_001,
            body,
            &sig
        ));
        assert!(!verify_webhook_signature(
            &secret,
            1_700_000_000,
            b"tampered",
            &sig
        ));
    }

    #[test]
    fn sliding_window_rate_limiter_enforces_limit_and_recovers() {
        let mut limiter = RateLimiter::default();
        let t0 = Instant::now();
        let bucket = RateBucket::AgentWrite("ag_1".into());
        assert!(limiter.allow_at(bucket.clone(), 2, t0));
        assert!(limiter.allow_at(bucket.clone(), 2, t0 + Duration::from_secs(10)));
        assert!(!limiter.allow_at(bucket.clone(), 2, t0 + Duration::from_secs(20)));
        assert!(limiter.allow_at(bucket, 2, t0 + Duration::from_secs(61)));
    }
}
