//! Lightweight `--mcp-stdio` CLI bridge for stdio-only MCP clients.
//!
//! Reads newline-delimited JSON-RPC 2.0 requests from stdin, forwards them to
//! the running WhatZap Desktop local HTTP MCP server (`http://127.0.0.1:<port>/mcp`)
//! using `WHATZAP_MCP_TOKEN` from the environment, and writes responses to stdout.

use std::io::{self, BufRead, Write};
use std::time::Duration;

use anyhow::{Context, Result, ensure};

/// Runs the blocking stdin/stdout JSON-RPC proxy loop.
pub fn run_stdio_bridge(url: &str, token: Option<&str>) -> Result<()> {
    let token = token
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .or_else(|| {
            std::env::var("WHATZAP_MCP_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .context(
            "Set WHATZAP_MCP_TOKEN or pass --mcp-token to authenticate with WhatZap Desktop",
        )?;

    let parsed = reqwest::Url::parse(url).context("Invalid --mcp-url")?;
    let host = parsed.host_str().unwrap_or("");
    ensure!(
        host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost"),
        "--mcp-stdio only connects to local loopback WhatZap Desktop endpoints"
    );

    crate::proxy::https_ready();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(330))
        .build()
        .context("Could not initialize HTTP client for MCP stdio bridge")?;

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let resp = client
            .post(url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body(trimmed.to_string())
            .send();

        match resp {
            Ok(r) => {
                if r.status().as_u16() == 202 || r.status().as_u16() == 204 {
                    continue;
                }
                let body = r.text().unwrap_or_default();
                if !body.trim().is_empty() {
                    let compact = serde_json::from_str::<serde_json::Value>(&body)
                        .and_then(|v| serde_json::to_string(&v))
                        .unwrap_or(body);
                    let _ = writeln!(stdout, "{compact}");
                    let _ = stdout.flush();
                }
            }
            Err(err) => {
                let err_json = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": {
                        "code": -32000,
                        "message": format!("WhatZap Desktop MCP server unreachable at {url}: {err}")
                    }
                });
                let _ = writeln!(stdout, "{err_json}");
                let _ = stdout.flush();
            }
        }
    }

    Ok(())
}
