//! Integrated in-app browser and reader engine (module 26).
//!
//! Fetches `http` / `https` resources on a background thread using ZapFast's
//! proxy-aware `ureq` client, converts HTML into structured readable blocks
//! without external HTML-parser crates, and lazily downloads inline images
//! with strict size, count, and URL-scheme limits.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::net::ToSocketAddrs as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// Network timeout for page and inline image fetches.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum HTML / text response body read per page (2 MiB).
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum response size accepted for a single image (4 MiB).
pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of inline images fetched per page.
pub const MAX_INLINE_IMAGES: usize = 12;
/// Maximum pixel edge length kept when decoding an image into a GPU texture.
const MAX_TEXTURE_SIDE: u32 = 2048;

const USER_AGENT: &str = "Mozilla/5.0 (compatible; WhatZapDesktop/1.0)";

/// Styled inline run inside a paragraph or list item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

impl TextSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    fn same_style(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.code == other.code
            && self.link == other.link
    }
}

/// A top-level readable block extracted from a fetched document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageBlock {
    Heading { level: u8, text: String },
    Paragraph(Vec<TextSpan>),
    Quote(String),
    CodeBlock(String),
    ListItem(Vec<TextSpan>),
    Image { url: String, alt: String },
    Divider,
}

/// Parsed document ready for rendering inside the integrated browser UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserPage {
    pub url: String,
    pub title: String,
    pub og_title: Option<String>,
    pub description: Option<String>,
    pub og_image: Option<String>,
    pub content_type: String,
    pub blocks: Vec<PageBlock>,
}

impl BrowserPage {
    /// Unique validated image URLs referenced by this page, capped at [`MAX_INLINE_IMAGES`].
    pub fn inline_image_urls(&self) -> Vec<String> {
        let mut urls = Vec::new();
        let mut seen = HashSet::new();
        if let Some(og) = &self.og_image
            && seen.insert(og.clone())
        {
            urls.push(og.clone());
        }
        for block in &self.blocks {
            if urls.len() >= MAX_INLINE_IMAGES {
                break;
            }
            if let PageBlock::Image { url, .. } = block
                && seen.insert(url.clone())
            {
                urls.push(url.clone());
            }
        }
        urls.truncate(MAX_INLINE_IMAGES);
        urls
    }
}

/// Download and GPU upload state for an inline page image.
pub enum BrowserImageState {
    Loading,
    Ready(egui::TextureHandle),
    Failed(String),
}

impl std::fmt::Debug for BrowserImageState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loading => f.write_str("Loading"),
            Self::Ready(tex) => {
                let size = tex.resolution();
                write!(f, "Ready({}x{})", size[0], size[1])
            }
            Self::Failed(err) => f.debug_tuple("Failed").field(err).finish(),
        }
    }
}

/// Background-thread events delivered to [`BrowserState::poll`].
pub enum BrowserEvent {
    PageLoaded {
        request_id: u64,
        page: BrowserPage,
    },
    PageFailed {
        request_id: u64,
        url: String,
        error: String,
    },
    ImageLoaded {
        request_id: u64,
        url: String,
        image: egui::ColorImage,
    },
    ImageFailed {
        request_id: u64,
        url: String,
        error: String,
    },
}

impl std::fmt::Debug for BrowserEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PageLoaded { request_id, page } => f
                .debug_struct("PageLoaded")
                .field("request_id", request_id)
                .field("url", &page.url)
                .field("blocks", &page.blocks.len())
                .finish(),
            Self::PageFailed {
                request_id,
                url,
                error,
            } => f
                .debug_struct("PageFailed")
                .field("request_id", request_id)
                .field("url", url)
                .field("error", error)
                .finish(),
            Self::ImageLoaded {
                request_id,
                url,
                image,
            } => f
                .debug_struct("ImageLoaded")
                .field("request_id", request_id)
                .field("url", url)
                .field("size", &image.resolution())
                .finish(),
            Self::ImageFailed {
                request_id,
                url,
                error,
            } => f
                .debug_struct("ImageFailed")
                .field("request_id", request_id)
                .field("url", url)
                .field("error", error)
                .finish(),
        }
    }
}

/// Ephemeral session state for the integrated browser dialog.
pub struct BrowserState {
    pub history: Vec<String>,
    pub index: usize,
    pub url_input: String,
    pub request_id: u64,
    pub loading: bool,
    pub error: Option<String>,
    pub page: Option<BrowserPage>,
    pub images: HashMap<String, BrowserImageState>,
    tx: Option<mpsc::Sender<BrowserEvent>>,
    rx: Option<mpsc::Receiver<BrowserEvent>>,
    active_request: Arc<AtomicU64>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            history: Vec::new(),
            index: 0,
            url_input: String::new(),
            request_id: 0,
            loading: false,
            error: None,
            page: None,
            images: HashMap::new(),
            tx: None,
            rx: None,
            active_request: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl std::fmt::Debug for BrowserState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserState")
            .field("history", &self.history)
            .field("index", &self.index)
            .field("url_input", &self.url_input)
            .field("request_id", &self.request_id)
            .field("loading", &self.loading)
            .field("error", &self.error)
            .field("page", &self.page)
            .field("images", &self.images)
            .finish_non_exhaustive()
    }
}

impl BrowserState {
    /// Navigates to `url`, validating its scheme and pushing a new history entry.
    pub fn open(&mut self, url: &str, ctx: egui::Context) {
        let normalized = match normalize_browser_url(url) {
            Ok(valid) => valid,
            Err(reason) => {
                self.bump_request_id();
                self.url_input = url.trim().to_owned();
                self.loading = false;
                self.error = Some(reason);
                return;
            }
        };

        if self.history.is_empty() {
            self.history.push(normalized.clone());
            self.index = 0;
        } else if self.history.get(self.index).map(String::as_str) != Some(normalized.as_str()) {
            self.history.truncate(self.index + 1);
            self.history.push(normalized.clone());
            self.index = self.history.len() - 1;
        }

        self.url_input = normalized.clone();
        self.start_fetch(normalized, ctx);
    }

    /// Navigates to the previous page in history, if available.
    pub fn go_back(&mut self, ctx: egui::Context) {
        if !self.can_go_back() {
            return;
        }
        self.index -= 1;
        let url = self.history[self.index].clone();
        self.url_input = url.clone();
        self.start_fetch(url, ctx);
    }

    /// Navigates to the next page in history, if available.
    pub fn go_forward(&mut self, ctx: egui::Context) {
        if !self.can_go_forward() {
            return;
        }
        self.index += 1;
        let url = self.history[self.index].clone();
        self.url_input = url.clone();
        self.start_fetch(url, ctx);
    }

    /// Reloads the current page (or opens the URL bar text if history is empty).
    pub fn reload(&mut self, ctx: egui::Context) {
        if let Some(url) = self.current_url().map(str::to_owned) {
            self.url_input = url.clone();
            self.start_fetch(url, ctx);
        } else if !self.url_input.trim().is_empty() {
            let input = self.url_input.clone();
            self.open(&input, ctx);
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty() && self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        !self.history.is_empty() && self.index + 1 < self.history.len()
    }

    pub fn current_url(&self) -> Option<&str> {
        self.history.get(self.index).map(String::as_str)
    }

    /// Cancels in-flight requests and clears the loaded document and textures.
    pub fn reset(&mut self) {
        self.bump_request_id();
        self.loading = false;
        self.error = None;
        self.page = None;
        self.images.clear();
    }

    /// Drains completed background events, uploads decoded images to textures,
    /// and returns `true` if any state changed.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut drained = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                drained.push(event);
            }
        }
        if drained.is_empty() {
            return false;
        }

        let mut changed = false;
        for event in drained {
            match event {
                BrowserEvent::PageLoaded { request_id, page } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    self.loading = false;
                    self.error = None;
                    if let Some(slot) = self.history.get_mut(self.index) {
                        *slot = page.url.clone();
                    }
                    self.url_input = page.url.clone();
                    for img_url in page.inline_image_urls() {
                        self.images
                            .entry(img_url)
                            .or_insert(BrowserImageState::Loading);
                    }
                    self.page = Some(page);
                    changed = true;
                }
                BrowserEvent::PageFailed {
                    request_id,
                    url,
                    error,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    self.loading = false;
                    self.url_input = url;
                    self.error = Some(error);
                    changed = true;
                }
                BrowserEvent::ImageLoaded {
                    request_id,
                    url,
                    image,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    let texture = ctx.load_texture(
                        format!("browser-img-{request_id}-{url}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.images.insert(url, BrowserImageState::Ready(texture));
                    changed = true;
                }
                BrowserEvent::ImageFailed {
                    request_id,
                    url,
                    error,
                } => {
                    if request_id != self.request_id {
                        continue;
                    }
                    self.images.insert(url, BrowserImageState::Failed(error));
                    changed = true;
                }
            }
        }
        changed
    }

    fn ensure_channel(&mut self) -> mpsc::Sender<BrowserEvent> {
        if let Some(tx) = &self.tx {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        self.tx = Some(tx.clone());
        self.rx = Some(rx);
        tx
    }

    fn bump_request_id(&mut self) -> u64 {
        self.request_id = self.request_id.wrapping_add(1);
        self.active_request
            .store(self.request_id, Ordering::Release);
        self.request_id
    }

    fn start_fetch(&mut self, url: String, ctx: egui::Context) {
        let request_id = self.bump_request_id();
        self.loading = true;
        self.error = None;
        self.images.clear();

        let tx = self.ensure_channel();
        let active = Arc::clone(&self.active_request);
        let spawn_result = std::thread::Builder::new()
            .name("gb-browser-fetch".into())
            .spawn(move || {
                fetch_worker(url, request_id, active, tx, ctx);
            });
        if let Err(err) = spawn_result {
            self.loading = false;
            self.error = Some(format!("Could not start browser loader: {err}"));
        }
    }
}

struct BrowserDnsResolver;

impl reqwest::dns::Resolve for BrowserDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = (host.as_str(), 0)
                .to_socket_addrs()
                .map_err(|err| Box::new(err) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            if addrs.is_empty()
                || addrs
                    .iter()
                    .any(|addr| crate::safety::is_local_ip(addr.ip()))
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Blocked connection to local or private network address.",
                )
                .into());
            }
            let iter: Box<dyn Iterator<Item = std::net::SocketAddr> + Send> =
                Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

fn proxy_url_for_browser(url: &str) -> String {
    if let Some(rest) = url.strip_prefix("socks5://") {
        format!("socks5h://{rest}")
    } else if let Some(rest) = url.strip_prefix("socks4://") {
        format!("socks4a://{rest}")
    } else {
        url.to_owned()
    }
}

fn build_browser_client(url: &reqwest::Url) -> Result<reqwest::blocking::Client, String> {
    crate::proxy::https_ready();
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() > 5 || !crate::safety::literal_host_allowed(attempt.url()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .no_proxy();
    let proxied = if let Some(proxy) = crate::proxy::from_settings() {
        let p = reqwest::Proxy::all(proxy_url_for_browser(proxy.url()))
            .map_err(|err| format!("Invalid proxy configuration: {err}"))?;
        builder = builder.proxy(p);
        true
    } else if let Some(proxy) = url.host_str().and_then(crate::proxy::from_env) {
        let p = reqwest::Proxy::all(proxy_url_for_browser(proxy.url()))
            .map_err(|err| format!("Invalid proxy configuration: {err}"))?;
        builder = builder.proxy(p);
        true
    } else {
        false
    };
    if !proxied {
        builder = builder.dns_resolver(Arc::new(BrowserDnsResolver));
    }
    builder
        .build()
        .map_err(|err| format!("Could not initialize browser client: {err}"))
}

fn fetch_worker(
    url: String,
    request_id: u64,
    active: Arc<AtomicU64>,
    tx: mpsc::Sender<BrowserEvent>,
    ctx: egui::Context,
) {
    let Some(checked) = validate_http_url(&url) else {
        let _ = tx.send(BrowserEvent::PageFailed {
            request_id,
            url,
            error: "Only public http:// and https:// URLs are supported.".to_owned(),
        });
        ctx.request_repaint();
        return;
    };
    let Ok(parsed) = reqwest::Url::parse(&checked) else {
        let _ = tx.send(BrowserEvent::PageFailed {
            request_id,
            url,
            error: "Invalid URL.".to_owned(),
        });
        ctx.request_repaint();
        return;
    };
    let client = match build_browser_client(&parsed) {
        Ok(client) => client,
        Err(error) => {
            let _ = tx.send(BrowserEvent::PageFailed {
                request_id,
                url,
                error,
            });
            ctx.request_repaint();
            return;
        }
    };

    let response = client
        .get(parsed)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,text/plain,application/json,image/*;q=0.9,*/*;q=0.5",
        )
        .send()
        .and_then(|resp| resp.error_for_status());

    let mut response = match response {
        Ok(resp) => resp,
        Err(err) => {
            let _ = tx.send(BrowserEvent::PageFailed {
                request_id,
                url,
                error: describe_fetch_error(&err),
            });
            ctx.request_repaint();
            return;
        }
    };

    let final_url_raw = response.url().as_str().to_owned();
    let Some(final_url) = validate_http_url(&final_url_raw) else {
        let _ = tx.send(BrowserEvent::PageFailed {
            request_id,
            url,
            error: "Blocked redirect to a local or unsupported URL.".to_owned(),
        });
        ctx.request_repaint();
        return;
    };

    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "text/html".to_owned())
        .to_ascii_lowercase();

    if content_type.starts_with("image/") {
        let bytes = match read_bounded(&mut response, MAX_IMAGE_BYTES, true) {
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = tx.send(BrowserEvent::PageFailed {
                    request_id,
                    url: final_url,
                    error: err,
                });
                ctx.request_repaint();
                return;
            }
        };
        let image = match decode_image(&bytes) {
            Ok(image) => image,
            Err(err) => {
                let _ = tx.send(BrowserEvent::PageFailed {
                    request_id,
                    url: final_url,
                    error: err,
                });
                ctx.request_repaint();
                return;
            }
        };
        let title = title_from_url(&final_url);
        let page = BrowserPage {
            url: final_url.clone(),
            title: title.clone(),
            og_title: None,
            description: None,
            og_image: None,
            content_type,
            blocks: vec![PageBlock::Image {
                url: final_url.clone(),
                alt: title,
            }],
        };
        let _ = tx.send(BrowserEvent::PageLoaded { request_id, page });
        let _ = tx.send(BrowserEvent::ImageLoaded {
            request_id,
            url: final_url,
            image,
        });
        ctx.request_repaint();
        return;
    }

    let bytes = match read_bounded(&mut response, MAX_PAGE_BYTES, false) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = tx.send(BrowserEvent::PageFailed {
                request_id,
                url: final_url,
                error: err,
            });
            ctx.request_repaint();
            return;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);

    let page = if content_type.contains("json") {
        parse_json_text(&final_url, text, &content_type)
    } else if content_type.starts_with("text/plain")
        || content_type.starts_with("text/csv")
        || content_type.starts_with("text/markdown")
    {
        parse_plain_text(&final_url, text, &content_type)
    } else {
        let mut parsed = parse_html(&final_url, text);
        parsed.content_type = content_type;
        parsed
    };

    let image_urls = page.inline_image_urls();
    let _ = tx.send(BrowserEvent::PageLoaded { request_id, page });
    ctx.request_repaint();

    for img_url in image_urls {
        if active.load(Ordering::Acquire) != request_id {
            return;
        }
        let Some(safe_url) = validate_http_url(&img_url) else {
            let _ = tx.send(BrowserEvent::ImageFailed {
                request_id,
                url: img_url,
                error: "Unsupported image URL".to_owned(),
            });
            continue;
        };
        let result = fetch_single_image(&client, &safe_url);
        if active.load(Ordering::Acquire) != request_id {
            return;
        }
        match result {
            Ok(image) => {
                let _ = tx.send(BrowserEvent::ImageLoaded {
                    request_id,
                    url: img_url,
                    image,
                });
            }
            Err(error) => {
                let _ = tx.send(BrowserEvent::ImageFailed {
                    request_id,
                    url: img_url,
                    error,
                });
            }
        }
        ctx.request_repaint();
    }
}

fn fetch_single_image(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<egui::ColorImage, String> {
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "image/*,*/*;q=0.5")
        .send()
        .and_then(|resp| resp.error_for_status())
        .map_err(|err| describe_fetch_error(&err))?;

    let final_url = response.url().as_str().to_owned();
    if validate_http_url(&final_url).is_none() {
        return Err("Blocked image redirect to local or unsupported address.".to_owned());
    }
    let bytes = read_bounded(&mut response, MAX_IMAGE_BYTES, true)?;
    decode_image(&bytes)
}

fn read_bounded(
    mut reader: impl std::io::Read,
    limit: usize,
    reject_oversized: bool,
) -> Result<Vec<u8>, String> {
    let cap = if reject_oversized {
        limit.saturating_add(1)
    } else {
        limit
    };
    let mut buf = Vec::with_capacity(limit.min(64 * 1024));
    reader
        .by_ref()
        .take(cap as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("Failed to read response body: {err}"))?;
    if reject_oversized && buf.len() > limit {
        return Err(format!(
            "Response exceeds the {:.1} MiB limit.",
            limit as f64 / (1024.0 * 1024.0)
        ));
    }
    Ok(buf)
}

fn describe_fetch_error(err: &reqwest::Error) -> String {
    if let Some(status) = err.status() {
        format!("HTTP error {}", status.as_u16())
    } else if err.is_timeout() {
        "The request timed out.".to_owned()
    } else {
        format!("Network error: {err}")
    }
}

/// Validates that `raw` is a safe, public `http://` or `https://` URL via
/// [`crate::safety::external_url`] and [`crate::safety::literal_host_allowed`].
/// Rejects `javascript:`, `file:`, `data:`, `mailto:`, `localhost`, local/private
/// IPs, control characters, and backslashes.
pub fn validate_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let checked = crate::safety::external_url(trimmed)?;
    let parsed = reqwest::Url::parse(&checked).ok()?;
    crate::safety::literal_host_allowed(&parsed).then_some(checked)
}

/// Normalizes user-entered URL bar text into a validated `http://` or `https://` URL.
/// Explicit non-HTTP schemes (`javascript:`, `file:`, `data:`, `mailto:`, etc.) are rejected.
pub fn normalize_browser_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a web address.".to_owned());
    }
    if trimmed.chars().any(char::is_control) || trimmed.contains('\\') {
        return Err("Unsupported characters in URL.".to_owned());
    }
    if trimmed.contains("://") {
        return validate_http_url(trimmed).ok_or_else(|| {
            "Only public http:// and https:// links are supported (local/private addresses are blocked)."
                .to_owned()
        });
    }
    // Reject explicit schemes without `://` such as `javascript:`, `data:`, `mailto:`, `file:`.
    if let Some((prefix, _)) = trimmed.split_once(':') {
        let before_delim = !prefix.contains('/') && !prefix.contains('?') && !prefix.contains('#');
        let looks_like_scheme = before_delim
            && !prefix.is_empty()
            && prefix.as_bytes()[0].is_ascii_alphabetic()
            && prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        let looks_like_host_port = prefix.contains('.') || prefix.eq_ignore_ascii_case("localhost");
        if looks_like_scheme && !looks_like_host_port {
            return Err("Only http:// and https:// links are supported.".to_owned());
        }
    }
    let with_https = format!("https://{trimmed}");
    validate_http_url(&with_https).ok_or_else(|| "Invalid or private web address.".to_owned())
}

/// Resolves a relative or absolute `href` against `base` and validates it as `http`/`https`.
/// Returns `None` for empty/fragment-only links or unsafe schemes (`javascript:`, `file:`, `data:`).
pub fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    if href.chars().any(char::is_control) || href.contains('\\') {
        return None;
    }
    let base_url = reqwest::Url::parse(base.trim()).ok()?;
    let joined = base_url.join(href).ok()?;
    validate_http_url(joined.as_str())
}

/// Decodes raster images (PNG, JPEG, WebP, GIF) or SVGs into an `egui::ColorImage`
/// with strict dimension and allocation limits.
pub fn decode_image(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    if bytes.is_empty() {
        return Err("Empty image payload.".to_owned());
    }
    if looks_like_svg(bytes) {
        return decode_svg_image(bytes);
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| format!("Unsupported image format: {err}"))?;
    let mut limits = image::Limits::no_limits();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let dyn_img = reader
        .decode()
        .map_err(|err| format!("Unsupported or oversized image: {err}"))?;
    let (w, h) = (dyn_img.width(), dyn_img.height());
    if w == 0 || h == 0 {
        return Err("Image has zero dimensions.".to_owned());
    }
    let resized = if w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
        dyn_img.resize(
            MAX_TEXTURE_SIDE,
            MAX_TEXTURE_SIDE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        dyn_img
    };
    let rgba = resized.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head_len = bytes.len().min(512);
    let Ok(head) = std::str::from_utf8(&bytes[..head_len]) else {
        return false;
    };
    let lower = head.trim_start().to_ascii_lowercase();
    lower.starts_with("<svg")
        || (lower.starts_with("<?xml") && lower.contains("<svg"))
        || (lower.starts_with("<!doctype svg"))
}

fn decode_svg_image(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
        .map_err(|err| format!("Invalid SVG image: {err}"))?;
    let svg_size = tree.size();
    let (src_w, src_h) = (svg_size.width().max(1.0), svg_size.height().max(1.0));
    let scale = (960.0 / src_w).min(640.0 / src_h).min(2.0);
    let dst_w = ((src_w * scale).round() as u32).clamp(1, MAX_TEXTURE_SIDE);
    let dst_h = ((src_h * scale).round() as u32).clamp(1, MAX_TEXTURE_SIDE);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(dst_w, dst_h)
        .ok_or_else(|| "Could not allocate SVG canvas.".to_owned())?;
    let transform =
        resvg::tiny_skia::Transform::from_scale(dst_w as f32 / src_w, dst_h as f32 / src_h);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(egui::ColorImage::from_rgba_premultiplied(
        [dst_w as usize, dst_h as usize],
        pixmap.data(),
    ))
}

/// Builds a readable page from plain-text content.
pub fn parse_plain_text(url: &str, text: &str, content_type: &str) -> BrowserPage {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for chunk in normalized.split("\n\n") {
        let trimmed = chunk.trim();
        if !trimmed.is_empty() {
            blocks.push(PageBlock::Paragraph(vec![TextSpan::plain(trimmed)]));
        }
    }
    if blocks.is_empty() && !normalized.trim().is_empty() {
        blocks.push(PageBlock::Paragraph(vec![TextSpan::plain(
            normalized.trim(),
        )]));
    }
    BrowserPage {
        url: url.to_owned(),
        title: title_from_url(url),
        og_title: None,
        description: None,
        og_image: None,
        content_type: content_type.to_owned(),
        blocks,
    }
}

/// Builds a readable page from JSON content, pretty-printing when valid JSON.
pub fn parse_json_text(url: &str, text: &str, content_type: &str) -> BrowserPage {
    let formatted = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|val| serde_json::to_string_pretty(&val).ok())
        .unwrap_or_else(|| text.trim().to_owned());
    let blocks = if formatted.is_empty() {
        Vec::new()
    } else {
        vec![PageBlock::CodeBlock(formatted)]
    };
    BrowserPage {
        url: url.to_owned(),
        title: title_from_url(url),
        og_title: None,
        description: None,
        og_image: None,
        content_type: content_type.to_owned(),
        blocks,
    }
}

fn title_from_url(url: &str) -> String {
    if let Ok(parsed) = reqwest::Url::parse(url) {
        if let Some(last) = parsed
            .path_segments()
            .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
            && !last.is_empty()
        {
            if let Some(host) = parsed.host_str() {
                return format!("{host} — {last}");
            }
            return last.to_owned();
        }
        if let Some(host) = parsed.host_str() {
            return host.to_owned();
        }
    }
    url.to_owned()
}

/// Decodes common HTML named entities and decimal/hexadecimal numeric character references.
pub fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(rel_end) = input[i + 1..].find(';')
        {
            let entity = &input[i + 1..i + 1 + rel_end];
            if !entity.is_empty()
                && entity.len() <= 16
                && !entity.contains('&')
                && !entity.contains(char::is_whitespace)
                && let Some(decoded) = decode_single_entity(entity)
            {
                out.push_str(&decoded);
                i += rel_end + 2;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(rest) = entity.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            rest.parse::<u32>().ok()?
        };
        if code == 0 {
            return None;
        }
        let mapped = match code {
            0x80 => 0x20AC,
            0x82 => 0x201A,
            0x85 => 0x2026,
            0x91 => 0x2018,
            0x92 => 0x2019,
            0x93 => 0x201C,
            0x94 => 0x201D,
            0x95 => 0x2022,
            0x96 => 0x2013,
            0x97 => 0x2014,
            0x99 => 0x2122,
            other => other,
        };
        return char::from_u32(mapped).map(|c| c.to_string());
    }
    let ch = match entity {
        "amp" | "AMP" => "&",
        "lt" | "LT" => "<",
        "gt" | "GT" => ">",
        "quot" | "QUOT" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "bull" => "•",
        "middot" => "·",
        "copy" | "COPY" => "©",
        "reg" | "REG" => "®",
        "trade" => "™",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        "sect" => "§",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        // Latin accents (Portuguese, Spanish, French, German, Italian).
        "aacute" => "á",
        "Aacute" => "Á",
        "agrave" => "à",
        "Agrave" => "À",
        "acirc" => "â",
        "Acirc" => "Â",
        "atilde" => "ã",
        "Atilde" => "Ã",
        "auml" => "ä",
        "Auml" => "Ä",
        "aring" => "å",
        "Aring" => "Å",
        "ccedil" => "ç",
        "Ccedil" => "Ç",
        "eacute" => "é",
        "Eacute" => "É",
        "egrave" => "è",
        "Egrave" => "È",
        "ecirc" => "ê",
        "Ecirc" => "Ê",
        "euml" => "ë",
        "Euml" => "Ë",
        "iacute" => "í",
        "Iacute" => "Í",
        "igrave" => "ì",
        "Igrave" => "Ì",
        "icirc" => "î",
        "Icirc" => "Î",
        "iuml" => "ï",
        "Iuml" => "Ï",
        "ntilde" => "ñ",
        "Ntilde" => "Ñ",
        "oacute" => "ó",
        "Oacute" => "Ó",
        "ograve" => "ò",
        "Ograve" => "Ò",
        "ocirc" => "ô",
        "Ocirc" => "Ô",
        "otilde" => "õ",
        "Otilde" => "Õ",
        "ouml" => "ö",
        "Ouml" => "Ö",
        "uacute" => "ú",
        "Uacute" => "Ú",
        "ugrave" => "ù",
        "Ugrave" => "Ù",
        "ucirc" => "û",
        "Ucirc" => "Û",
        "uuml" => "ü",
        "Uuml" => "Ü",
        "yacute" => "ý",
        "Yacute" => "Ý",
        "yuml" => "ÿ",
        "szlig" => "ß",
        _ => return None,
    };
    Some(ch.to_owned())
}

#[derive(Debug)]
enum HtmlToken<'a> {
    Text(&'a str),
    StartTag {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    EndTag {
        name: String,
    },
}

fn is_raw_skip_tag(name: &str) -> bool {
    matches!(
        name,
        "script" | "style" | "noscript" | "svg" | "template" | "iframe"
    )
}

fn is_void_tag(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn tokenize_html(html: &str) -> Vec<HtmlToken<'_>> {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < len {
        if bytes[i] != b'<' {
            let start = i;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            tokens.push(HtmlToken::Text(&html[start..i]));
            continue;
        }

        // Comment: <!-- ... -->
        if html[i..].starts_with("<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }

        // Declaration or processing instruction: <!DOCTYPE ...>, <?xml ...?>
        if i + 1 < len && matches!(bytes[i + 1], b'!' | b'?') {
            if let Some(end) = html[i + 2..].find('>') {
                i = i + 2 + end + 1;
            } else {
                break;
            }
            continue;
        }

        // End tag: </name>
        if i + 1 < len && bytes[i + 1] == b'/' {
            let mut j = i + 2;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let name_start = j;
            while j < len && is_tag_name_byte(bytes[j]) {
                j += 1;
            }
            let name = html[name_start..j].to_ascii_lowercase();
            while j < len && bytes[j] != b'>' {
                j += 1;
            }
            if j < len {
                j += 1;
            }
            if !name.is_empty() {
                tokens.push(HtmlToken::EndTag { name });
            }
            i = j;
            continue;
        }

        // Start tag: <name attrs...>
        let mut j = i + 1;
        if j < len && bytes[j].is_ascii_alphabetic() {
            let name_start = j;
            while j < len && is_tag_name_byte(bytes[j]) {
                j += 1;
            }
            let name = html[name_start..j].to_ascii_lowercase();
            let (attrs, self_closing, next_i) = parse_tag_attrs(html, j);
            i = next_i;

            if is_raw_skip_tag(&name) {
                if !self_closing {
                    i = skip_until_end_tag(html, i, &name);
                }
                continue;
            }

            let is_self_closing = self_closing || is_void_tag(&name);
            tokens.push(HtmlToken::StartTag {
                name,
                attrs,
                self_closing: is_self_closing,
            });
            continue;
        }

        // Stray '<' not starting a tag: emit as literal text.
        tokens.push(HtmlToken::Text(&html[i..i + 1]));
        i += 1;
    }

    tokens
}

fn is_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')
}

fn parse_tag_attrs(html: &str, mut i: usize) -> (Vec<(String, String)>, bool, usize) {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut attrs = Vec::new();
    let mut self_closing = false;

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            self_closing = true;
            i += 1;
            continue;
        }
        let name_start = i;
        while i < len && !bytes[i].is_ascii_whitespace() && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let attr_name = html[name_start..i].to_ascii_lowercase();
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let attr_val = if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < len && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != quote {
                    i += 1;
                }
                let raw_val = &html[val_start..i];
                if i < len && bytes[i] == quote {
                    i += 1;
                }
                decode_entities(raw_val)
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                decode_entities(&html[val_start..i])
            }
        } else {
            String::new()
        };
        attrs.push((attr_name, attr_val));
    }

    (attrs, self_closing, i)
}

fn skip_until_end_tag(html: &str, mut i: usize, tag: &str) -> usize {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let tag_bytes = tag.as_bytes();
    while i < len {
        if bytes[i] == b'<' && i + 2 + tag_bytes.len() <= len && bytes[i + 1] == b'/' {
            let candidate = &bytes[i + 2..i + 2 + tag_bytes.len()];
            if candidate.eq_ignore_ascii_case(tag_bytes) {
                let after = i + 2 + tag_bytes.len();
                if after < len && (bytes[after] == b'>' || bytes[after].is_ascii_whitespace()) {
                    let mut j = after;
                    while j < len && bytes[j] != b'>' {
                        j += 1;
                    }
                    return (j + 1).min(len);
                }
            }
        }
        i += 1;
    }
    len
}

fn attr_value<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[derive(Debug, PartialEq, Eq)]
enum ActiveBlock {
    None,
    Heading(u8),
    Paragraph,
    ListItem,
    Quote,
    Pre,
}

/// Pure-Rust tolerant HTML-to-blocks parser.
///
/// Strips `<script>`, `<style>`, `<noscript>`, `<svg>`, `<template>`, and `<iframe>`,
/// decodes common named and numeric HTML entities, extracts `<title>` and OpenGraph
/// metadata, resolves relative links and images safely against `base_url`, and produces
/// structured [`PageBlock`] items.
pub fn parse_html(base_url: &str, html: &str) -> BrowserPage {
    let tokens = tokenize_html(html);

    let mut effective_base = base_url.to_owned();
    let mut doc_title = String::new();
    let mut in_title = false;
    let mut in_head = false;
    let mut og_title: Option<String> = None;
    let mut description: Option<String> = None;
    let mut og_image: Option<String> = None;

    let mut bold_depth: usize = 0;
    let mut italic_depth: usize = 0;
    let mut code_depth: usize = 0;
    let mut quote_depth: usize = 0;
    let mut link_stack: Vec<Option<String>> = Vec::new();

    let mut blocks: Vec<PageBlock> = Vec::new();
    let mut active = ActiveBlock::None;
    let mut spans: Vec<TextSpan> = Vec::new();
    let mut text_buf = String::new();

    let flush_block = |active: &mut ActiveBlock,
                       spans: &mut Vec<TextSpan>,
                       text_buf: &mut String,
                       blocks: &mut Vec<PageBlock>| {
        match *active {
            ActiveBlock::None => {}
            ActiveBlock::Heading(level) => {
                let heading = collapse_whitespace(text_buf);
                if !heading.is_empty() {
                    blocks.push(PageBlock::Heading {
                        level,
                        text: heading,
                    });
                }
            }
            ActiveBlock::Paragraph => {
                let normalized = finalize_spans(std::mem::take(spans));
                if !normalized.is_empty() {
                    blocks.push(PageBlock::Paragraph(normalized));
                }
            }
            ActiveBlock::ListItem => {
                let normalized = finalize_spans(std::mem::take(spans));
                if !normalized.is_empty() {
                    blocks.push(PageBlock::ListItem(normalized));
                }
            }
            ActiveBlock::Quote => {
                let quote = normalize_multiline_text(text_buf);
                if !quote.is_empty() {
                    blocks.push(PageBlock::Quote(quote));
                }
            }
            ActiveBlock::Pre => {
                let code = text_buf.trim_matches(['\r', '\n']).to_owned();
                if !code.trim().is_empty() {
                    blocks.push(PageBlock::CodeBlock(code));
                }
            }
        }
        spans.clear();
        text_buf.clear();
        *active = ActiveBlock::None;
    };

    for token in tokens {
        match token {
            HtmlToken::StartTag {
                name,
                attrs,
                self_closing,
            } => match name.as_str() {
                "head" => {
                    if !self_closing {
                        in_head = true;
                    }
                }
                "body" => {
                    in_head = false;
                }
                "title" => {
                    if !self_closing {
                        in_title = true;
                    }
                }
                "base" => {
                    if let Some(href) = attr_value(&attrs, "href")
                        && let Some(resolved) = resolve_url(base_url, href)
                    {
                        effective_base = resolved;
                    }
                }
                "meta" => {
                    let prop = attr_value(&attrs, "property")
                        .or_else(|| attr_value(&attrs, "name"))
                        .map(|s| s.trim().to_ascii_lowercase());
                    let content = attr_value(&attrs, "content").map(collapse_whitespace);
                    if let (Some(prop), Some(content)) = (prop, content)
                        && !content.is_empty()
                    {
                        match prop.as_str() {
                            "og:title" | "twitter:title" => {
                                if og_title.is_none() || prop == "og:title" {
                                    og_title = Some(content);
                                }
                            }
                            "og:description" | "twitter:description" | "description" => {
                                if description.is_none() || prop == "og:description" {
                                    description = Some(content);
                                }
                            }
                            "og:image" | "twitter:image" => {
                                if (og_image.is_none() || prop == "og:image")
                                    && let Some(resolved) = resolve_url(&effective_base, &content)
                                {
                                    og_image = Some(resolved);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    in_head = false;
                    flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    let level = name.as_bytes()[1] - b'0';
                    active = ActiveBlock::Heading(level);
                }
                "p" | "div" | "article" | "section" | "main" | "header" | "footer" | "aside"
                | "figure" | "figcaption" | "tr" | "dt" | "dd" => {
                    in_head = false;
                    match active {
                        ActiveBlock::Pre => {}
                        ActiveBlock::Quote => {
                            if !text_buf.is_empty() && !text_buf.ends_with("\n\n") {
                                text_buf.push_str("\n\n");
                            }
                        }
                        ActiveBlock::ListItem if name == "p" || name == "div" => {
                            append_space_if_needed(&mut spans);
                        }
                        _ => {
                            flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                            if name == "p" {
                                active = ActiveBlock::Paragraph;
                            }
                        }
                    }
                }
                "blockquote" => {
                    in_head = false;
                    if !self_closing {
                        quote_depth += 1;
                    }
                    if active != ActiveBlock::Quote {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                        active = ActiveBlock::Quote;
                    }
                }
                "pre" => {
                    in_head = false;
                    flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    active = ActiveBlock::Pre;
                }
                "li" => {
                    in_head = false;
                    flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    active = ActiveBlock::ListItem;
                }
                "ul" | "ol" | "table" => {
                    in_head = false;
                    if active != ActiveBlock::Quote {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                }
                "hr" => {
                    in_head = false;
                    flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    if !matches!(blocks.last(), Some(PageBlock::Divider)) {
                        blocks.push(PageBlock::Divider);
                    }
                }
                "br" => match active {
                    ActiveBlock::Pre | ActiveBlock::Quote => text_buf.push('\n'),
                    ActiveBlock::Heading(_) => text_buf.push(' '),
                    ActiveBlock::Paragraph | ActiveBlock::ListItem => {
                        push_span(
                            &mut spans,
                            TextSpan {
                                text: "\n".to_owned(),
                                bold: bold_depth > 0,
                                italic: italic_depth > 0,
                                code: code_depth > 0,
                                link: current_link(&link_stack),
                            },
                        );
                    }
                    ActiveBlock::None => {}
                },
                "img" => {
                    in_head = false;
                    let raw_src = attr_value(&attrs, "src")
                        .filter(|s| !s.trim().is_empty() && !s.trim().starts_with("data:"))
                        .or_else(|| attr_value(&attrs, "data-src"));
                    if let Some(src) = raw_src
                        && let Some(resolved) = resolve_url(&effective_base, src)
                    {
                        let alt = attr_value(&attrs, "alt")
                            .map(collapse_whitespace)
                            .unwrap_or_default();
                        if active != ActiveBlock::Quote && active != ActiveBlock::Pre {
                            flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                        }
                        blocks.push(PageBlock::Image { url: resolved, alt });
                    }
                }
                "b" | "strong" => {
                    if !self_closing {
                        bold_depth += 1;
                    }
                }
                "i" | "em" => {
                    if !self_closing {
                        italic_depth += 1;
                    }
                }
                "code" | "kbd" | "samp" => {
                    if !self_closing {
                        code_depth += 1;
                    }
                }
                "a" => {
                    if !self_closing {
                        let resolved = attr_value(&attrs, "href")
                            .and_then(|href| resolve_url(&effective_base, href));
                        link_stack.push(resolved);
                    }
                }
                "td" | "th" => {
                    append_space_if_needed(&mut spans);
                }
                _ => {}
            },
            HtmlToken::EndTag { name } => match name.as_str() {
                "head" => in_head = false,
                "title" => in_title = false,
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    if matches!(active, ActiveBlock::Heading(_)) {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                }
                "p" | "div" | "article" | "section" | "main" | "header" | "footer" | "aside"
                | "figure" | "figcaption" | "tr" | "dt" | "dd" => match active {
                    ActiveBlock::Paragraph => {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                    ActiveBlock::Quote if !text_buf.is_empty() && !text_buf.ends_with("\n\n") => {
                        text_buf.push_str("\n\n");
                    }
                    _ => {}
                },
                "blockquote" => {
                    quote_depth = quote_depth.saturating_sub(1);
                    if quote_depth == 0 && active == ActiveBlock::Quote {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                }
                "pre" => {
                    if active == ActiveBlock::Pre {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                }
                "li" => {
                    if active == ActiveBlock::ListItem {
                        flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);
                    }
                }
                "b" | "strong" => bold_depth = bold_depth.saturating_sub(1),
                "i" | "em" => italic_depth = italic_depth.saturating_sub(1),
                "code" | "kbd" | "samp" => code_depth = code_depth.saturating_sub(1),
                "a" => {
                    link_stack.pop();
                }
                _ => {}
            },
            HtmlToken::Text(raw) => {
                if in_title {
                    doc_title.push_str(&decode_entities(raw));
                    continue;
                }
                if in_head {
                    continue;
                }
                let decoded = decode_entities(raw);
                if active == ActiveBlock::Pre {
                    text_buf.push_str(&decoded.replace("\r\n", "\n").replace('\r', "\n"));
                    continue;
                }
                let collapsed = collapse_inline_whitespace(&decoded);
                if collapsed.is_empty() {
                    continue;
                }
                if active == ActiveBlock::None {
                    if collapsed == " " {
                        continue;
                    }
                    active = if quote_depth > 0 {
                        ActiveBlock::Quote
                    } else {
                        ActiveBlock::Paragraph
                    };
                }
                match active {
                    ActiveBlock::Heading(_) => {
                        if collapsed == " " && (text_buf.is_empty() || text_buf.ends_with(' ')) {
                            continue;
                        }
                        text_buf.push_str(&collapsed);
                    }
                    ActiveBlock::Quote => {
                        if collapsed == " "
                            && (text_buf.is_empty()
                                || text_buf.ends_with(' ')
                                || text_buf.ends_with('\n'))
                        {
                            continue;
                        }
                        text_buf.push_str(&collapsed);
                    }
                    ActiveBlock::Paragraph | ActiveBlock::ListItem => {
                        push_span(
                            &mut spans,
                            TextSpan {
                                text: collapsed,
                                bold: bold_depth > 0,
                                italic: italic_depth > 0,
                                code: code_depth > 0,
                                link: current_link(&link_stack),
                            },
                        );
                    }
                    ActiveBlock::Pre | ActiveBlock::None => {}
                }
            }
        }
    }

    flush_block(&mut active, &mut spans, &mut text_buf, &mut blocks);

    let title = collapse_whitespace(&doc_title);
    let title = if !title.is_empty() {
        title
    } else if let Some(og) = &og_title {
        og.clone()
    } else {
        title_from_url(base_url)
    };

    BrowserPage {
        url: base_url.to_owned(),
        title,
        og_title,
        description,
        og_image,
        content_type: "text/html".to_owned(),
        blocks,
    }
}

fn current_link(stack: &[Option<String>]) -> Option<String> {
    stack.iter().rev().find_map(|entry| entry.clone())
}

fn append_space_if_needed(spans: &mut [TextSpan]) {
    if let Some(last) = spans.last_mut()
        && !last.text.is_empty()
        && !last.text.ends_with(' ')
        && !last.text.ends_with('\n')
    {
        last.text.push(' ');
    }
}

fn push_span(spans: &mut Vec<TextSpan>, mut span: TextSpan) {
    if span.text.is_empty() {
        return;
    }
    // Avoid doubling spaces across adjacent spans or after a line break.
    if span.text.starts_with(' ') {
        let prev_ends_ws = spans
            .last()
            .is_none_or(|prev| prev.text.ends_with(' ') || prev.text.ends_with('\n'));
        if prev_ends_ws {
            span.text = span.text.trim_start_matches(' ').to_owned();
            if span.text.is_empty() {
                return;
            }
        }
    }
    if let Some(last) = spans.last_mut()
        && last.same_style(&span)
    {
        last.text.push_str(&span.text);
    } else {
        spans.push(span);
    }
}

fn finalize_spans(mut spans: Vec<TextSpan>) -> Vec<TextSpan> {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start_matches([' ', '\n']);
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            if trimmed.len() != first.text.len() {
                first.text = trimmed.to_owned();
            }
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end_matches([' ', '\n']);
        if trimmed.is_empty() {
            spans.pop();
        } else {
            if trimmed.len() != last.text.len() {
                last.text = trimmed.to_owned();
            }
            break;
        }
    }
    spans
}

fn collapse_inline_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_ws = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

fn collapse_whitespace(input: &str) -> String {
    collapse_inline_whitespace(input).trim().to_owned()
}

fn normalize_multiline_text(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.split('\n') {
        let cleaned = collapse_whitespace(line);
        if cleaned.is_empty() {
            if lines.last().is_some_and(|prev: &String| !prev.is_empty()) {
                lines.push(String::new());
            }
        } else {
            lines.push(cleaned);
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_named_and_numeric_html_entities() {
        assert_eq!(
            decode_entities(
                "Rock &amp; Roll &lt;2026&gt; &quot;hi&quot; &#39;ok&#39; &apos;y&apos;"
            ),
            "Rock & Roll <2026> \"hi\" 'ok' 'y'"
        );
        assert_eq!(
            decode_entities("A&nbsp;B &mdash; C &ndash; D&hellip;"),
            "A\u{00A0}B — C – D…"
        );
        assert_eq!(
            decode_entities(
                "Ol&aacute;, S&atilde;o Paulo! Cora&ccedil;&atilde;o &Eacute; &uuml;ber &ntilde;"
            ),
            "Olá, São Paulo! Coração É über ñ"
        );
        assert_eq!(
            decode_entities("Hex &#x1F600; and dec &#65; and upper &#X42;"),
            "Hex 😀 and dec A and upper B"
        );
        // Bare ampersands and unknown entities stay intact.
        assert_eq!(
            decode_entities("a & b &unknown_entity; ?x=1&y=2"),
            "a & b &unknown_entity; ?x=1&y=2"
        );
    }

    #[test]
    fn rejects_unsafe_url_schemes_and_normalizes_valid_urls() {
        for unsafe_url in [
            "javascript:alert(1)",
            "JAVASCRIPT:void(0)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "mailto:user@example.com",
            "ftp://example.com/file.txt",
            "https://example.com\nEvil",
            "https:\\\\example.com",
            "http://localhost:8080/test",
            "http://127.0.0.1:8080/admin",
            "http://169.254.169.254/latest/meta-data/",
            "http://192.168.1.1/",
            "http://10.0.0.1/",
            "http://[::1]:3000/",
            "http://printer.local/",
            "http://service.internal/",
            "",
            "   ",
        ] {
            assert!(
                validate_http_url(unsafe_url).is_none(),
                "validate_http_url should reject {unsafe_url:?}"
            );
            assert!(
                normalize_browser_url(unsafe_url).is_err(),
                "normalize_browser_url should reject {unsafe_url:?}"
            );
        }

        assert_eq!(
            normalize_browser_url("example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        assert_eq!(
            normalize_browser_url("http://example.com:8080/test").unwrap(),
            "http://example.com:8080/test"
        );
        assert_eq!(
            normalize_browser_url("  https://rust-lang.org/learn  ").unwrap(),
            "https://rust-lang.org/learn"
        );
    }

    #[test]
    fn resolves_relative_links_and_drops_unsafe_schemes() {
        let base = "https://example.com/blog/2026/post.html";
        assert_eq!(
            resolve_url(base, "/about").as_deref(),
            Some("https://example.com/about")
        );
        assert_eq!(
            resolve_url(base, "../index.html").as_deref(),
            Some("https://example.com/blog/index.html")
        );
        assert_eq!(
            resolve_url(base, "sub/img.png?v=1").as_deref(),
            Some("https://example.com/blog/2026/sub/img.png?v=1")
        );
        assert_eq!(
            resolve_url(base, "//cdn.example.com/a.jpg").as_deref(),
            Some("https://cdn.example.com/a.jpg")
        );
        assert_eq!(resolve_url(base, "#section-2"), None);
        assert_eq!(resolve_url(base, "javascript:alert(1)"), None);
        assert_eq!(resolve_url(base, "file:///tmp/secret"), None);
        assert_eq!(resolve_url(base, "data:image/png;base64,AAAA"), None);
        assert_eq!(resolve_url(base, "mailto:hi@example.com"), None);
    }

    #[test]
    fn strips_scripts_styles_noscript_and_svg_and_parses_blocks() {
        let html = r#"<!DOCTYPE html>
<html>
<head>
  <title>WhatZap Desktop &amp; Reader</title>
  <meta property="og:title" content="OG Title">
  <meta property="og:description" content="A clean &mdash; fast reader">
  <meta property="og:image" content="/assets/hero.png">
  <style>body { color: red; } /* <h1>not a heading</h1> */</style>
  <script>if (a < b && c > d) { document.write("<b>injected</b>"); }</script>
</head>
<body>
  <noscript>Enable JavaScript!</noscript>
  <svg width="24" height="24"><text>SVG text</text></svg>
  <!-- HTML comment <h1>ignored</h1> -->
  <h1>Main Heading</h1>
  <p>Read <a href="/guide/start">the <strong>quick</strong> guide</a> or
     <a href="javascript:alert(1)">unsafe link</a> with <code>cargo test</code>.</p>
  <blockquote><p>Simplicity is prerequisite for reliability.</p></blockquote>
  <pre><code>fn main() {
    println!("&lt;hello&gt;");
}</code></pre>
  <ul>
    <li>First <em>item</em></li>
    <li>Second <a href="next.html">item</a></li>
  </ul>
  <hr />
  <img src="../pic.webp" alt="Diagram &amp; flow" />
</body>
</html>"#;

        let page = parse_html("https://example.com/docs/index.html", html);
        assert_eq!(page.title, "WhatZap Desktop & Reader");
        assert_eq!(page.og_title.as_deref(), Some("OG Title"));
        assert_eq!(page.description.as_deref(), Some("A clean — fast reader"));
        assert_eq!(
            page.og_image.as_deref(),
            Some("https://example.com/assets/hero.png")
        );

        // Stripped content must never appear anywhere in blocks.
        let debug_dump = format!("{:?}", page.blocks);
        assert!(!debug_dump.contains("injected"));
        assert!(!debug_dump.contains("color: red"));
        assert!(!debug_dump.contains("Enable JavaScript"));
        assert!(!debug_dump.contains("SVG text"));
        assert!(!debug_dump.contains("ignored"));

        assert_eq!(
            page.blocks[0],
            PageBlock::Heading {
                level: 1,
                text: "Main Heading".to_owned(),
            }
        );

        // Paragraph with resolved link, bold inside link, stripped unsafe link, and inline code.
        let PageBlock::Paragraph(spans) = &page.blocks[1] else {
            panic!("expected paragraph, got {:?}", page.blocks[1]);
        };
        assert!(spans.iter().any(|s| {
            s.text.contains("quick")
                && s.bold
                && s.link.as_deref() == Some("https://example.com/guide/start")
        }));
        assert!(
            spans
                .iter()
                .any(|s| { s.text.contains("unsafe link") && s.link.is_none() })
        );
        assert!(spans.iter().any(|s| s.text == "cargo test" && s.code));

        assert_eq!(
            page.blocks[2],
            PageBlock::Quote("Simplicity is prerequisite for reliability.".to_owned())
        );
        assert_eq!(
            page.blocks[3],
            PageBlock::CodeBlock("fn main() {\n    println!(\"<hello>\");\n}".to_owned())
        );
        assert!(matches!(page.blocks[4], PageBlock::ListItem(_)));
        assert!(matches!(page.blocks[5], PageBlock::ListItem(_)));
        assert_eq!(page.blocks[6], PageBlock::Divider);
        assert_eq!(
            page.blocks[7],
            PageBlock::Image {
                url: "https://example.com/pic.webp".to_owned(),
                alt: "Diagram & flow".to_owned(),
            }
        );
    }

    #[test]
    fn parses_plain_text_and_pretty_prints_json() {
        let txt = parse_plain_text(
            "https://example.com/readme.txt",
            "First para.\n\nSecond para.",
            "text/plain",
        );
        assert_eq!(txt.title, "example.com — readme.txt");
        assert_eq!(txt.blocks.len(), 2);

        let json = parse_json_text(
            "https://api.example.com/v1/status",
            r#"{"ok":true,"count":3}"#,
            "application/json",
        );
        assert_eq!(json.blocks.len(), 1);
        let PageBlock::CodeBlock(body) = &json.blocks[0] else {
            panic!("expected CodeBlock");
        };
        assert!(body.contains("\"ok\": true"));
        assert!(body.contains('\n'));
    }

    #[test]
    fn browser_state_rejects_unsafe_url_without_history_entry_and_tracks_stale_events() {
        let mut state = BrowserState::default();
        let ctx = egui::Context::default();
        state.open("javascript:alert(1)", ctx.clone());
        assert!(!state.loading);
        assert!(state.error.is_some());
        assert!(state.history.is_empty());
        assert!(!state.can_go_back());
        assert!(!state.can_go_forward());

        // Simulate receiving a stale PageLoaded event and a fresh PageLoaded event.
        let (tx, rx) = mpsc::channel();
        state.tx = Some(tx.clone());
        state.rx = Some(rx);
        state.history = vec![
            "https://example.com/1".to_owned(),
            "https://example.com/2".to_owned(),
        ];
        state.index = 1;
        state.request_id = 5;
        state.loading = true;
        assert!(state.can_go_back());
        assert!(!state.can_go_forward());
        assert_eq!(state.current_url(), Some("https://example.com/2"));

        // Stale request id 4 must be ignored.
        tx.send(BrowserEvent::PageLoaded {
            request_id: 4,
            page: BrowserPage {
                url: "https://example.com/stale".to_owned(),
                title: "Stale".to_owned(),
                ..BrowserPage::default()
            },
        })
        .unwrap();
        assert!(!state.poll(&ctx));
        assert!(state.loading);
        assert!(state.page.is_none());

        // Current request id 5 updates page & stops loading.
        tx.send(BrowserEvent::PageLoaded {
            request_id: 5,
            page: BrowserPage {
                url: "https://example.com/2".to_owned(),
                title: "Page 2".to_owned(),
                ..BrowserPage::default()
            },
        })
        .unwrap();
        assert!(state.poll(&ctx));
        assert!(!state.loading);
        assert_eq!(state.page.as_ref().unwrap().title, "Page 2");
    }

    #[test]
    fn decodes_png_and_svg_images() {
        // Minimal 2x2 red PNG created via `image`.
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let decoded = decode_image(&png_bytes).expect("PNG decode");
        assert_eq!(decoded.resolution(), [2, 2]);
        assert_eq!(decoded.pixels()[0], egui::Color32::from_rgb(255, 0, 0));

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#00ff00"/></svg>"##;
        let decoded_svg = decode_image(svg).expect("SVG decode");
        assert!(decoded_svg.resolution()[0] >= 16 && decoded_svg.resolution()[1] >= 16);
    }

    #[test]
    fn inline_images_are_deduplicated_and_capped_and_poll_uploads_textures() {
        let mut html = String::from(
            r#"<html><head><meta property="og:title" content="Fallback OG Title"><meta property="og:image" content="/og.png"></head><body>"#,
        );
        for i in 0..20 {
            html.push_str(&format!(r#"<img src="/img-{i}.png" alt="img {i}">"#));
        }
        // Duplicate image URL should only be counted once.
        html.push_str(r#"<img src="/img-0.png" alt="dup"></body></html>"#);

        let page = parse_html("https://example.com/", &html);
        assert_eq!(page.title, "Fallback OG Title");
        let urls = page.inline_image_urls();
        assert_eq!(urls.len(), MAX_INLINE_IMAGES);
        assert_eq!(urls[0], "https://example.com/og.png");

        let ctx = egui::Context::default();
        let mut state = BrowserState::default();
        let (tx, rx) = mpsc::channel();
        state.tx = Some(tx.clone());
        state.rx = Some(rx);
        state.request_id = 7;
        tx.send(BrowserEvent::ImageLoaded {
            request_id: 7,
            url: "https://example.com/og.png".to_owned(),
            image: egui::ColorImage::filled([4, 4], egui::Color32::RED),
        })
        .unwrap();
        tx.send(BrowserEvent::ImageFailed {
            request_id: 7,
            url: "https://example.com/bad.png".to_owned(),
            error: "404".to_owned(),
        })
        .unwrap();
        assert!(state.poll(&ctx));
        assert!(matches!(
            state.images.get("https://example.com/og.png"),
            Some(BrowserImageState::Ready(_))
        ));
        assert!(matches!(
            state.images.get("https://example.com/bad.png"),
            Some(BrowserImageState::Failed(_))
        ));
    }
}
