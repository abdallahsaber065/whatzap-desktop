//! Local-only Model Context Protocol (MCP) server and hardened outbound webhooks
//! for WhatZap Desktop.

pub mod aggregate;
pub mod approval;
pub mod audit;
pub mod auth;
pub mod config;
pub mod policy;
pub mod protocol;
pub mod server;
pub mod stdio_bridge;
pub mod webhooks;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use anyhow::Result;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::backend::{Command, Waker};
use crate::model::{AccountId, ChatId};
use crate::paths::AppDirs;

use self::approval::{PendingWriteApproval, QueuedWriteItem, load_review_queue, save_review_queue};
use self::audit::{AuditEntry, AuditFilter, AuditLog};
use self::auth::RateLimiter;
use self::config::McpConfig;
use self::server::ServerContext;
use self::webhooks::{WebhookTestOutcome, WebhookTriggerEvent};

/// Read request dispatched from the MCP server to an account's worker thread.
#[derive(Debug)]
pub enum McpReadRequest {
    ListChats {
        filter: String,
        label_id: Option<String>,
        include_archived: bool,
        sort: String,
        query: Option<String>,
        limit: usize,
        offset: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        read_only_chats: HashSet<ChatId>,
    },
    SearchChats {
        query: String,
        include_restricted_metadata: bool,
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        read_only_chats: HashSet<ChatId>,
    },
    /// Resolves `(chat_id?, query?)` items for `request_chat_access` while strictly omitting locked chats.
    ResolveAccessCandidates {
        items: Vec<(
            Option<ChatId>,
            Option<String>,
            config::ChatAccessLevel,
            String,
        )>,
        global_rules: std::collections::BTreeMap<ChatId, config::ChatAccessLevel>,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        read_only_chats: HashSet<ChatId>,
    },
    GetChatInfo {
        chat_id: ChatId,
        access_level: String,
    },
    GetMessages {
        chat_id: ChatId,
        limit: usize,
        before_timestamp: Option<i64>,
        after_timestamp: Option<i64>,
        content_kind: Option<String>,
        expose_local_path: bool,
    },
    GetMessage {
        chat_id: ChatId,
        message_id: String,
        expose_local_path: bool,
    },
    SearchMessages {
        query: Option<String>,
        chat_id: Option<ChatId>,
        from_timestamp: Option<i64>,
        until_timestamp: Option<i64>,
        sender_id: Option<String>,
        phone: Option<String>,
        has_media: Option<bool>,
        limit: usize,
        before_timestamp: Option<i64>,
        before_id: Option<String>,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        expose_local_path: bool,
    },
    ListContacts {
        scope: String,
        query: Option<String>,
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        read_only_chats: HashSet<ChatId>,
    },
    GetUnreadSummary {
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
    ListLabels {
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
    ListStarredMessages {
        chat_id: Option<ChatId>,
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
        expose_local_path: bool,
    },
    ListPinnedMessages {
        chat_id: ChatId,
        expose_local_path: bool,
    },
    ListDrafts {
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
    GetChatMediaLinks {
        chat_id: ChatId,
        kind: String,
        limit: usize,
        expose_local_path: bool,
    },
    GetPollResults {
        chat_id: ChatId,
        message_id: String,
    },
    ListCalls {
        chat_id: Option<ChatId>,
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
    GetGroupParticipants {
        chat_id: ChatId,
    },
    ResolvePreview {
        chat_id: ChatId,
        reply_to_message_id: Option<String>,
        reply_to_chat_id: Option<ChatId>,
        reaction_target_id: Option<String>,
    },
    /// Reads the source chat's WhatsApp forward limit for a message selection.
    ForwardLimit {
        from_chat_id: ChatId,
        message_ids: Vec<String>,
    },
    ListScheduledMessages {
        chat_id: Option<ChatId>,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
    ListStatuses {
        sender_id: Option<ChatId>,
        include_own: bool,
        limit: usize,
        blocked_chats: HashSet<ChatId>,
        allowed_only: Option<HashSet<ChatId>>,
    },
}

/// Media download request dispatched from MCP `download_media` to an account worker.
#[derive(Debug)]
pub struct McpDownloadMediaRequest {
    pub chat_id: ChatId,
    pub message_id: String,
    pub card_index: Option<usize>,
    pub wait_secs: u64,
}

/// Explicit quote target for an MCP outgoing message or attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpReplyRef {
    pub message_id: String,
    pub chat_id: Option<ChatId>,
}

/// One local file attachment to dispatch through the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpMediaFile {
    pub path: PathBuf,
    pub as_document: bool,
}

/// One action in a single-chat MCP batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpBatchAction {
    SendMessage {
        text: String,
        reply_to: Option<McpReplyRef>,
    },
    SendMedia {
        files: Vec<McpMediaFile>,
        caption: Option<String>,
        reply_to: Option<McpReplyRef>,
        view_once: bool,
    },
    SendReaction {
        message_id: String,
        emoji: String,
    },
}

/// Approved write request dispatched from MCP to an account worker.
#[derive(Debug)]
pub enum McpWriteRequest {
    SendMessage {
        chat_id: ChatId,
        text: String,
        reply_to: Option<McpReplyRef>,
    },
    SendMedia {
        chat_id: ChatId,
        files: Vec<McpMediaFile>,
        caption: Option<String>,
        reply_to: Option<McpReplyRef>,
        view_once: bool,
    },
    SendReaction {
        chat_id: ChatId,
        message_id: String,
        emoji: String,
    },
    ForwardMessages {
        from_chat_id: ChatId,
        message_ids: Vec<String>,
        to_chats: Vec<ChatId>,
        strip_forward_tag: Option<bool>,
    },
    SendBatch {
        chat_id: ChatId,
        actions: Vec<McpBatchAction>,
    },
    SaveDraft {
        chat_id: ChatId,
        text: String,
    },
    DeleteDraft {
        chat_id: ChatId,
    },
    ScheduleMessage {
        chat_id: ChatId,
        text: String,
        send_at: i64,
        allow_local_fallback: bool,
    },
    CancelScheduledMessage {
        chat_id: ChatId,
        message_id: String,
        reveal_key_id: String,
    },
    EditMessage {
        chat_id: ChatId,
        message_id: String,
        text: String,
    },
    DeleteMessage {
        chat_id: ChatId,
        message_id: String,
        for_everyone: bool,
    },
    ForwardMessage {
        from_chat_id: ChatId,
        message_id: String,
        to_chat_id: ChatId,
    },
    StarMessage {
        chat_id: ChatId,
        message_id: String,
        starred: bool,
    },
    PinMessage {
        chat_id: ChatId,
        message_id: String,
        pinned: bool,
    },
    SendPoll {
        chat_id: ChatId,
        question: String,
        options: Vec<String>,
        allow_multiple: bool,
    },
    VotePoll {
        chat_id: ChatId,
        message_id: String,
        option_indices: Vec<usize>,
    },
    SetChatState {
        chat_id: ChatId,
        pinned: Option<bool>,
        archived: Option<bool>,
        favorite: Option<bool>,
        muted_until: Option<Option<i64>>,
    },
    PublishStatus {
        text: String,
        background_argb: Option<u32>,
    },
    LikeStatus {
        status_id: String,
        sender_id: ChatId,
        like: bool,
    },
    DeleteStatus {
        status_id: String,
    },
}

/// Current runtime state of the local MCP listener.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum McpServerStatus {
    #[default]
    Stopped,
    Listening {
        port: u16,
    },
    Error(String),
}

enum RuntimeControl {
    SyncServer {
        enabled: bool,
        port: u16,
    },
    TestWebhook(Box<config::WebhookConfig>),
    SendRelayConfirmation {
        account_id: AccountId,
        chat_id: ChatId,
        reply_to_message_id: String,
        text: String,
    },
    Shutdown,
}

/// Process-wide manager owned by `App` for MCP server, approval queue, webhooks,
/// phone approval relay tracking, and the encrypted audit log.
pub struct McpManager {
    config_path: Option<PathBuf>,
    review_queue_path: Option<PathBuf>,
    config: Arc<RwLock<McpConfig>>,
    review_queue: Arc<RwLock<Vec<QueuedWriteItem>>>,
    relay_sent_ids: Arc<RwLock<HashSet<String>>>,
    status: Arc<RwLock<McpServerStatus>>,
    app_locked: Arc<AtomicBool>,
    popup_active: Arc<AtomicBool>,
    config_dirty: Arc<AtomicBool>,
    queue_dirty: Arc<AtomicBool>,
    audit: Arc<AuditLog>,
    accounts: Arc<RwLock<HashMap<AccountId, mpsc::UnboundedSender<Command>>>>,
    approval_rx: Mutex<mpsc::UnboundedReceiver<PendingWriteApproval>>,
    #[cfg_attr(not(any(test, feature = "demo")), allow(dead_code))]
    approval_tx: mpsc::UnboundedSender<PendingWriteApproval>,
    webhook_tx: mpsc::Sender<WebhookTriggerEvent>,
    live_chats: Arc<aggregate::LiveChatState>,
    test_result_rx: Mutex<mpsc::UnboundedReceiver<WebhookTestOutcome>>,
    control_tx: mpsc::UnboundedSender<RuntimeControl>,
    runtime_thread: Option<JoinHandle<()>>,
}

impl McpManager {
    /// Creates the real MCP & Webhook manager backed by encrypted disk storage
    /// and a dedicated lightweight Tokio runtime thread.
    pub fn start(dirs: &AppDirs, waker: Waker) -> Self {
        let config_path = dirs.mcp_config_file();
        let review_queue_path = dirs.mcp_review_queue_file();
        let initial_config = match McpConfig::load(&config_path) {
            Ok(cfg) => cfg,
            Err(err) => {
                log::warn!("mcp: failed to load config, starting with defaults: {err:#}");
                McpConfig::default()
            }
        };
        let initial_queue = match load_review_queue(&review_queue_path) {
            Ok(items) => items,
            Err(err) => {
                log::warn!("mcp: failed to load review queue, starting empty: {err:#}");
                Vec::new()
            }
        };
        let audit = match AuditLog::open(&dirs.mcp_audit_db()) {
            Ok(db) => {
                let _ = db.prune(
                    webhooks::unix_now(),
                    initial_config.audit_retention_days,
                    initial_config.audit_max_rows,
                );
                Arc::new(db)
            }
            Err(err) => {
                log::warn!(
                    "mcp: failed to open encrypted audit db, falling back to memory: {err:#}"
                );
                Arc::new(AuditLog::in_memory().expect("in-memory sqlite"))
            }
        };
        Self::spawn_with(
            Some(config_path),
            Some(review_queue_path),
            initial_config,
            initial_queue,
            audit,
            waker,
        )
    }

    /// Creates an in-memory manager for tests and `--demo` mode (never touches
    /// the OS keyring or real user files).
    pub fn in_memory(initial_config: McpConfig, audit: AuditLog, waker: Waker) -> Self {
        Self::spawn_with(
            None,
            None,
            initial_config,
            Vec::new(),
            Arc::new(audit),
            waker,
        )
    }

    fn spawn_with(
        config_path: Option<PathBuf>,
        review_queue_path: Option<PathBuf>,
        initial_config: McpConfig,
        initial_queue: Vec<QueuedWriteItem>,
        audit: Arc<AuditLog>,
        waker: Waker,
    ) -> Self {
        let start_enabled = initial_config.enabled && config_path.is_some();
        let start_port = initial_config.port;

        let initial_relay_ids: HashSet<String> = initial_queue
            .iter()
            .filter_map(|item| item.phone_relay.as_ref().map(|r| r.message_id.clone()))
            .collect();

        let config = Arc::new(RwLock::new(initial_config));
        let review_queue = Arc::new(RwLock::new(initial_queue));
        let relay_sent_ids = Arc::new(RwLock::new(initial_relay_ids));
        let status = Arc::new(RwLock::new(McpServerStatus::Stopped));
        let app_locked = Arc::new(AtomicBool::new(false));
        let popup_active = Arc::new(AtomicBool::new(false));
        let config_dirty = Arc::new(AtomicBool::new(false));
        let queue_dirty = Arc::new(AtomicBool::new(false));
        let rate_limiter = Arc::new(Mutex::new(RateLimiter::default()));
        let accounts = Arc::new(RwLock::new(HashMap::new()));

        let (approval_tx, approval_rx) = mpsc::unbounded_channel();
        let (webhook_tx, webhook_rx) = mpsc::channel(256);
        let live_chats = Arc::new(aggregate::LiveChatState::default());
        let live_bg = Arc::clone(&live_chats);
        let (test_result_tx, test_result_rx) = mpsc::unbounded_channel();
        let (control_tx, mut control_rx) = mpsc::unbounded_channel::<RuntimeControl>();

        let dirty_flag = Arc::clone(&config_dirty);
        let dirty_waker = waker.clone();
        let on_config_dirty: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            dirty_flag.store(true, Ordering::Relaxed);
            dirty_waker.wake();
        });

        let queue_dirty_flag = Arc::clone(&queue_dirty);
        let queue_waker = waker.clone();
        let on_queue_dirty: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            queue_dirty_flag.store(true, Ordering::Relaxed);
            queue_waker.wake();
        });

        let server_ctx = Arc::new(ServerContext {
            config: Arc::clone(&config),
            review_queue: Arc::clone(&review_queue),
            relay_sent_ids: Arc::clone(&relay_sent_ids),
            popup_active: Arc::clone(&popup_active),
            app_locked: Arc::clone(&app_locked),
            audit: Arc::clone(&audit),
            rate_limiter: Arc::clone(&rate_limiter),
            accounts: Arc::clone(&accounts),
            approval_tx: approval_tx.clone(),
            waker: waker.clone(),
            on_config_dirty: Arc::clone(&on_config_dirty),
            on_queue_dirty,
            test_pepper: None,
        });

        let status_bg = Arc::clone(&status);
        let cfg_bg = Arc::clone(&config);
        let locked_bg = Arc::clone(&app_locked);
        let audit_bg = Arc::clone(&audit);
        let limiter_bg = Arc::clone(&rate_limiter);
        let dirty_bg = Arc::clone(&on_config_dirty);
        let waker_bg = waker.clone();

        let runtime_thread = std::thread::Builder::new()
            .name("whatzap-mcp".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                else {
                    log::error!("mcp: could not build tokio runtime");
                    return;
                };

                rt.block_on(async move {
                    // Spawn background webhook worker.
                    tokio::spawn(webhooks::run_webhook_worker(
                        webhook_rx,
                        cfg_bg,
                        locked_bg,
                        Arc::clone(&audit_bg),
                        limiter_bg,
                        dirty_bg,
                        live_bg,
                    ));

                    let mut active_server: Option<(u16, watch::Sender<bool>)> = None;

                    let sync_listener = |enabled: bool,
                                         port: u16,
                                         active: &mut Option<(u16, watch::Sender<bool>)>,
                                         ctx: &Arc<ServerContext>,
                                         st: &Arc<RwLock<McpServerStatus>>,
                                         wk: &Waker| {
                        let already_ok = matches!(active, Some((p, _)) if enabled && *p == port);
                        if already_ok {
                            return;
                        }
                        if let Some((_, tx)) = active.take() {
                            let _ = tx.send(true);
                        }
                        if !enabled {
                            *st.write().unwrap_or_else(|p| p.into_inner()) =
                                McpServerStatus::Stopped;
                            wk.wake();
                            return;
                        }
                        match std::net::TcpListener::bind(("127.0.0.1", port)) {
                            Ok(std_listener) => {
                                let _ = std_listener.set_nonblocking(true);
                                match tokio::net::TcpListener::from_std(std_listener) {
                                    Ok(listener) => {
                                        let (stop_tx, stop_rx) = watch::channel(false);
                                        let ctx_clone = Arc::clone(ctx);
                                        tokio::spawn(async move {
                                            server::serve(listener, ctx_clone, stop_rx).await;
                                        });
                                        *active = Some((port, stop_tx));
                                        *st.write().unwrap_or_else(|p| p.into_inner()) =
                                            McpServerStatus::Listening { port };
                                    }
                                    Err(err) => {
                                        *st.write().unwrap_or_else(|p| p.into_inner()) =
                                            McpServerStatus::Error(err.to_string());
                                    }
                                }
                            }
                            Err(err) => {
                                *st.write().unwrap_or_else(|p| p.into_inner()) =
                                    McpServerStatus::Error(format!(
                                        "Could not bind 127.0.0.1:{port}: {err}"
                                    ));
                            }
                        }
                        wk.wake();
                    };

                    if start_enabled {
                        sync_listener(
                            true,
                            start_port,
                            &mut active_server,
                            &server_ctx,
                            &status_bg,
                            &waker_bg,
                        );
                    }

                    while let Some(ctrl) = control_rx.recv().await {
                        match ctrl {
                            RuntimeControl::SyncServer { enabled, port } => {
                                sync_listener(
                                    enabled,
                                    port,
                                    &mut active_server,
                                    &server_ctx,
                                    &status_bg,
                                    &waker_bg,
                                );
                            }
                            RuntimeControl::TestWebhook(wh) => {
                                let audit_t = Arc::clone(&audit_bg);
                                let tx = test_result_tx.clone();
                                let wk = waker_bg.clone();
                                tokio::spawn(async move {
                                    let outcome = webhooks::send_test_event(*wh, audit_t).await;
                                    let _ = tx.send(outcome);
                                    wk.wake();
                                });
                            }
                            RuntimeControl::SendRelayConfirmation {
                                account_id,
                                chat_id,
                                reply_to_message_id,
                                text,
                            } => {
                                let sender = server_ctx
                                    .accounts
                                    .read()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .get(&account_id)
                                    .cloned();
                                let sent_ids = Arc::clone(&server_ctx.relay_sent_ids);
                                if let Some(tx) = sender {
                                    tokio::spawn(async move {
                                        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                                        let _ = tx.send(Command::McpSendRelay {
                                            chat_id: Some(chat_id),
                                            text,
                                            reply_to_message_id: Some(reply_to_message_id),
                                            reply: reply_tx,
                                        });
                                        if let Ok(Ok((_, msg_id))) = reply_rx.await {
                                            let mut guard =
                                                sent_ids.write().unwrap_or_else(|p| p.into_inner());
                                            guard.insert(msg_id);
                                        }
                                    });
                                }
                            }
                            RuntimeControl::Shutdown => {
                                if let Some((_, tx)) = active_server.take() {
                                    let _ = tx.send(true);
                                }
                                break;
                            }
                        }
                    }
                });
            })
            .ok();

        Self {
            config_path,
            review_queue_path,
            config,
            review_queue,
            relay_sent_ids,
            status,
            app_locked,
            popup_active,
            config_dirty,
            queue_dirty,
            audit,
            accounts,
            approval_rx: Mutex::new(approval_rx),
            approval_tx,
            webhook_tx,
            live_chats,
            test_result_rx: Mutex::new(test_result_rx),
            control_tx,
            runtime_thread,
        }
    }

    /// Registers an account's backend command sender so MCP tools can reach it.
    pub fn register_account(&self, id: AccountId, sender: mpsc::UnboundedSender<Command>) {
        self.accounts
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, sender);
    }

    /// Removes an account from MCP routing (e.g., when removed from the roster).
    pub fn unregister_account(&self, id: &AccountId) {
        self.accounts
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }

    /// Updates App Lock state mirrored into the MCP & webhook policy layer.
    pub fn set_app_locked(&self, locked: bool) {
        self.app_locked.store(locked, Ordering::Relaxed);
    }

    pub fn is_app_locked(&self) -> bool {
        self.app_locked.load(Ordering::Relaxed)
    }

    /// Returns a snapshot of the current MCP configuration.
    pub fn config_snapshot(&self) -> McpConfig {
        self.config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Mutates the MCP configuration, persists it encrypted to disk, and syncs
    /// the local HTTP listener if `enabled` or `port` changed.
    pub fn update_config<R>(&self, f: impl FnOnce(&mut McpConfig) -> R) -> R {
        let (result, snapshot) = {
            let mut guard = self.config.write().unwrap_or_else(|p| p.into_inner());
            let r = f(&mut guard);
            (r, guard.clone())
        };
        if let Some(ref path) = self.config_path
            && let Err(err) = snapshot.save(path)
        {
            log::warn!("mcp: failed to save encrypted config: {err:#}");
        }
        if self.config_path.is_some() {
            let _ = self.control_tx.send(RuntimeControl::SyncServer {
                enabled: snapshot.enabled,
                port: snapshot.port,
            });
        }
        result
    }

    /// Persists any background mutations (config or review queue) triggered from async tasks.
    pub fn flush_dirty_config(&self) {
        if self.config_dirty.swap(false, Ordering::Relaxed)
            && let Some(ref path) = self.config_path
        {
            let snapshot = self.config_snapshot();
            if let Err(err) = snapshot.save(path) {
                log::warn!("mcp: failed to save dirty config: {err:#}");
            }
        }
        if self.queue_dirty.swap(false, Ordering::Relaxed) {
            self.persist_review_queue();
        }
    }

    fn persist_review_queue(&self) {
        if let Some(ref path) = self.review_queue_path {
            let items = self.review_queue_snapshot();
            if let Err(err) = save_review_queue(path, &items) {
                log::warn!("mcp: failed to save encrypted review queue: {err:#}");
            }
        }
    }

    /// Number of items currently waiting in the Review Queue.
    pub fn review_queue_len(&self) -> usize {
        self.review_queue
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Snapshot of all queued write items awaiting user review, newest first.
    pub fn review_queue_snapshot(&self) -> Vec<QueuedWriteItem> {
        self.review_queue
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Pushes an item onto the persistent Review Queue.
    pub fn push_review_queue_item(&self, item: QueuedWriteItem) {
        self.review_queue
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(0, item);
        self.persist_review_queue();
    }

    /// Removes and returns one queued item by `id`.
    pub fn take_review_queue_item(&self, id: &str) -> Option<QueuedWriteItem> {
        let removed = {
            let mut guard = self.review_queue.write().unwrap_or_else(|p| p.into_inner());
            let pos = guard.iter().position(|item| item.id == id)?;
            Some(guard.remove(pos))
        };
        if removed.is_some() {
            self.persist_review_queue();
        }
        removed
    }

    /// Removes and returns every queued item.
    pub fn take_all_review_queue(&self) -> Vec<QueuedWriteItem> {
        let items = {
            let mut guard = self.review_queue.write().unwrap_or_else(|p| p.into_inner());
            std::mem::take(&mut *guard)
        };
        if !items.is_empty() {
            self.persist_review_queue();
        }
        items
    }

    /// Updates the message text of a queued `SendMessage` item after inline editing.
    pub fn update_review_queue_text(&self, id: &str, new_text: String) {
        let mut changed = false;
        {
            let mut guard = self.review_queue.write().unwrap_or_else(|p| p.into_inner());
            if let Some(item) = guard.iter_mut().find(|i| i.id == id)
                && let Some(text) = item.preview.editable_text_mut()
                && *text != new_text
            {
                *text = new_text;
                changed = true;
            }
        }
        if changed {
            self.persist_review_queue();
        }
    }

    /// Finds a queued item linked to a specific Phone Approval Relay message.
    pub fn find_queued_by_relay(
        &self,
        account_id: &AccountId,
        chat_id: &str,
        message_id: &str,
    ) -> Option<QueuedWriteItem> {
        self.review_queue
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|item| {
                item.phone_relay.as_ref().is_some_and(|r| {
                    r.account_id == *account_id
                        && r.chat_id == chat_id
                        && r.message_id == message_id
                })
            })
            .cloned()
    }

    /// Records a relay message ID sent by the desktop app so webhooks and reply parsers ignore it.
    pub fn record_relay_sent_id(&self, message_id: String) {
        self.relay_sent_ids
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(message_id);
    }

    /// Returns true if `message_id` was generated by our desktop Phone Approval Relay.
    pub fn is_relay_sent_id(&self, message_id: &str) -> bool {
        self.relay_sent_ids
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .contains(message_id)
    }

    /// Sends a concise confirmation reply back to the Phone Approval Relay chat.
    pub fn send_relay_confirmation(
        &self,
        account_id: AccountId,
        chat_id: ChatId,
        reply_to_message_id: String,
        text: String,
    ) {
        let _ = self.control_tx.send(RuntimeControl::SendRelayConfirmation {
            account_id,
            chat_id,
            reply_to_message_id,
            text,
        });
    }

    /// Records a UI-originated audit event (e.g. Sent from Queue, Saved as Draft, Dismissed).
    pub fn record_audit(&self, entry: &AuditEntry) {
        let _ = self.audit.record(entry);
    }

    /// Returns whether a live write-approval popup is currently occupying the screen.
    pub fn is_popup_active(&self) -> bool {
        self.popup_active.load(Ordering::Acquire)
    }

    /// Explicitly marks the popup slot inactive (e.g., when Kill Switch closes it).
    pub fn clear_popup_active(&self) {
        self.popup_active.store(false, Ordering::Release);
    }

    /// Current live listener status.
    pub fn status(&self) -> McpServerStatus {
        self.status
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Sets status directly (used by demo mode).
    #[cfg(any(test, feature = "demo"))]
    pub fn set_demo_status(&self, status: McpServerStatus) {
        *self.status.write().unwrap_or_else(|p| p.into_inner()) = status;
    }

    /// Pushes a synthetic approval directly into the approval queue (for demo previews).
    #[cfg(any(test, feature = "demo"))]
    pub fn push_demo_approval(&self, pending: PendingWriteApproval) {
        let _ = self.approval_tx.send(pending);
    }

    /// Non-blocking drain of newly arrived write-approval requests for the UI.
    pub fn drain_approvals(&self) -> Vec<PendingWriteApproval> {
        let mut out = Vec::new();
        if let Ok(mut rx) = self.approval_rx.lock() {
            while let Ok(item) = rx.try_recv() {
                out.push(item);
            }
        }
        out
    }

    /// Non-blocking drain of completed "Send Test Event" webhook results.
    pub fn drain_webhook_test_results(&self) -> Vec<WebhookTestOutcome> {
        let mut out = Vec::new();
        if let Ok(mut rx) = self.test_result_rx.lock() {
            while let Ok(item) = rx.try_recv() {
                out.push(item);
            }
        }
        out
    }

    /// What the webhook wait-and-combine windows read about the chats.
    pub fn live_chats(&self) -> &aggregate::LiveChatState {
        &self.live_chats
    }

    /// Enqueues a live WhatsApp event for matching webhooks without blocking.
    pub fn emit_webhook_event(&self, event: WebhookTriggerEvent) {
        // Fast path: skip cloning/queuing when no webhooks exist.
        let has_active = {
            let cfg = self.config.read().unwrap_or_else(|p| p.into_inner());
            cfg.webhooks.iter().any(|w| w.enabled)
        };
        if !has_active {
            return;
        }
        let _ = self.webhook_tx.try_send(event);
    }

    /// Triggers an asynchronous signed test webhook delivery.
    pub fn send_test_webhook(&self, webhook: config::WebhookConfig) {
        let _ = self
            .control_tx
            .send(RuntimeControl::TestWebhook(Box::new(webhook)));
    }

    /// Queries the encrypted audit log.
    pub fn query_audit(&self, filter: &AuditFilter, limit: usize) -> Vec<AuditEntry> {
        self.audit.query(filter, limit).unwrap_or_default()
    }

    /// Number of audit entries in the last 24 hours.
    pub fn calls_last_24h(&self) -> usize {
        self.audit
            .count_since(webhooks::unix_now().saturating_sub(86_400))
    }

    pub fn clear_audit(&self) -> Result<()> {
        self.audit.clear()
    }

    pub fn export_audit_json(&self, path: &std::path::Path) -> Result<usize> {
        self.audit.export_json(path, 10_000)
    }

    /// Generates ready-to-paste client config JSON for Streamable HTTP MCP clients.
    pub fn http_client_snippet(endpoint: &str, token_placeholder: &str) -> String {
        let snippet: Value = json!({
            "mcpServers": {
                "whatzap-desktop": {
                    "type": "http",
                    "url": endpoint,
                    "headers": {
                        "Authorization": format!("Bearer {token_placeholder}")
                    }
                }
            }
        });
        serde_json::to_string_pretty(&snippet).unwrap_or_default()
    }

    /// Generates ready-to-paste client config JSON for stdio-only MCP clients
    /// (such as Claude Desktop) using `zapfast --mcp-stdio`.
    pub fn stdio_client_snippet(endpoint: &str, token_placeholder: &str) -> String {
        let exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "zapfast".to_string());
        let snippet: Value = json!({
            "mcpServers": {
                "whatzap-desktop": {
                    "command": exe,
                    "args": ["--mcp-stdio", "--mcp-url", endpoint],
                    "env": {
                        "WHATZAP_MCP_TOKEN": token_placeholder
                    }
                }
            }
        });
        serde_json::to_string_pretty(&snippet).unwrap_or_default()
    }

    /// Cleanly shuts down the background MCP server and flushes any dirty config.
    pub fn shutdown(&mut self) {
        self.flush_dirty_config();
        let _ = self.control_tx.send(RuntimeControl::Shutdown);
        if let Some(handle) = self.runtime_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for McpManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
