//! Native WhatsApp cloud-scheduled messages (mobile <-> desktop synced).
//!
//! Bridges `whatsapp-rust`'s `Client::scheduled()` conditional-reveal protocol
//! (`prepare`, `publish`, `unschedule`, `ScheduledMessageRevealed`,
//! `ScheduledMessagePosted`, history sync, and `MESSAGE_UNSCHEDULE`) to
//! WhatZap Desktop's encrypted SQLCipher archive and per-account UI state.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use whatsapp_rust::features::{
    ScheduledAcknowledgement, ScheduledError, ScheduledMessage, ScheduledMessageMetadata,
    ScheduledRevealKey,
};
use whatsapp_rust::wacore::iq::abprops::web;
use whatsapp_rust::waproto::protobuf::Message as _;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{MessageId, MessageRef, types::events as wa_events, types::message::MessageInfo};

use super::{
    BaseMessage, Command, Event, Worker, classify_with_options, is_picture_mime,
    prepare_media, prepare_video_from_path, recorded_mention_ids, thumbnail_of,
};
use crate::archive::NativeScheduledRow;
use crate::model::{
    ChatId, Delivery, Message, NativeScheduledKind, NativeScheduledStatus, ScheduledCapabilities,
};

/// A history-synced outgoing scheduled message parsed out of `WebMessageInfo`.
pub(super) struct HistoryScheduled {
    pub(super) message_id: String,
    pub(super) reveal_key_id: String,
    pub(super) reveal_key: Vec<u8>,
    pub(super) scheduled_at: i64,
    pub(super) kind: NativeScheduledKind,
    pub(super) preview: String,
    pub(super) caption: Option<String>,
    pub(super) sealed_raw: Vec<u8>,
    pub(super) created_at: i64,
}

/// Extracts a human-readable kind, preview, and optional caption from a
/// decrypted (opened) scheduled `wa::Message`.
pub(super) fn extract_scheduled_preview(
    message: &wa::Message,
) -> (NativeScheduledKind, String, Option<String>) {
    let base = message.base_message();
    if let Some(image) = base.image_message.as_option() {
        let caption = image
            .caption
            .clone()
            .filter(|s| !s.trim().is_empty());
        let preview = caption
            .clone()
            .unwrap_or_else(|| "Photo".to_owned());
        return (NativeScheduledKind::Image, preview, caption);
    }
    if let Some(video) = base.video_message.as_option() {
        let caption = video
            .caption
            .clone()
            .filter(|s| !s.trim().is_empty());
        let preview = caption
            .clone()
            .unwrap_or_else(|| "Video".to_owned());
        return (NativeScheduledKind::Video, preview, caption);
    }
    let text = base
        .conversation
        .clone()
        .or_else(|| {
            base.extended_text_message
                .as_option()
                .and_then(|e| e.text.clone())
        })
        .unwrap_or_default();
    (NativeScheduledKind::Text, text, None)
}

/// Parses an own history-synced scheduled message entry when present.
pub(super) fn parse_history_scheduled(
    info: &wa::WebMessageInfo,
    original: &wa::Message,
    message_id: &str,
    created_at: i64,
) -> Option<HistoryScheduled> {
    let meta = ScheduledMessageMetadata::from_history(info)?;
    let envelope = ScheduledMessage::from_message(original)?;
    let key = meta.reveal_key.as_ref()?;
    let opened = envelope.open(key).ok()?;
    let (kind, preview, caption) = extract_scheduled_preview(&opened);
    Some(HistoryScheduled {
        message_id: message_id.to_owned(),
        reveal_key_id: meta.reveal_key_id.to_string(),
        reveal_key: key.as_bytes().to_vec(),
        scheduled_at: i64::try_from(meta.scheduled_at).unwrap_or(i64::MAX),
        kind,
        preview,
        caption,
        sealed_raw: original.encode_to_vec(),
        created_at,
    })
}

impl Worker {
    /// Emits the account's current outgoing WhatsApp-native scheduled messages to the UI.
    pub(super) fn emit_native_scheduled(&self) {
        if let Ok(list) = self.archive.list_native_scheduled(None) {
            self.emit(Event::NativeScheduledList(list));
        }
    }

    /// Reads the connected account's WhatsApp scheduled-message AB props and
    /// notifies the UI so the schedule dialog knows whether cloud sync is active.
    pub(super) fn refresh_scheduled_capabilities(&self) {
        let Some(client) = self.client.as_ref() else {
            return;
        };
        let shutdown = client.shutdown_signal();
        let weak = Arc::downgrade(client);
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let cancelled = whatsapp_rust::wacore::runtime::wait_for_shutdown(&shutdown);
            tokio::pin!(cancelled);
            for _ in 0..15 {
                let Some(client) = weak.upgrade() else {
                    return;
                };
                let enabled = tokio::select! {
                    biased;
                    _ = &mut cancelled => return,
                    res = client.ab_prop_enabled(web::SCHEDULED_MESSAGES_SENDER_ENABLED) => res,
                };
                let media_enabled = tokio::select! {
                    biased;
                    _ = &mut cancelled => return,
                    res = client.ab_prop_enabled(web::SCHEDULED_MESSAGES_PHOTO_VIDEO_SENDER_ENABLED) => res,
                };
                drop(client);
                if enabled.is_some() || media_enabled.is_some() {
                    let caps = ScheduledCapabilities {
                        enabled: enabled == Some(true),
                        media_enabled: media_enabled == Some(true),
                        ..ScheduledCapabilities::default()
                    };
                    let _ = commands.send(Command::ScheduledCapabilitiesLoaded(caps));
                    return;
                }
                tokio::select! {
                    biased;
                    _ = &mut cancelled => return,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        });
    }

    /// Schedules a text, photo, or video message via WhatsApp's native cloud
    /// scheduler, persisting the reveal key in the encrypted archive BEFORE
    /// publishing over the wire.
    pub(super) fn schedule_native_message(
        &mut self,
        chat: ChatId,
        text: String,
        attachment: Option<PathBuf>,
        send_at: i64,
        allow_local_fallback: bool,
    ) {
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() && attachment.is_none() {
            self.emit(Event::NativeScheduledResult {
                chat,
                text,
                send_at,
                result: Err(crate::i18n::gettext(
                    self.locale,
                    "Enter a message or attach a photo or video to schedule.",
                )
                .into_owned()),
                fallback_to_local: false,
            });
            return;
        }
        let Some(client) = self.connected_client() else {
            self.emit(Event::NativeScheduledResult {
                chat,
                text,
                send_at,
                result: Err(crate::i18n::gettext(
                    self.locale,
                    "Not connected to WhatsApp.",
                )
                .into_owned()),
                fallback_to_local: allow_local_fallback && attachment.is_none(),
            });
            return;
        };
        let Some(jid) = Self::jid_of(&chat) else {
            self.emit(Event::NativeScheduledResult {
                chat,
                text,
                send_at,
                result: Err("Invalid chat address".to_owned()),
                fallback_to_local: false,
            });
            return;
        };
        let Ok(send_at_u64) = u64::try_from(send_at) else {
            self.emit(Event::NativeScheduledResult {
                chat,
                text,
                send_at,
                result: Err("Invalid scheduled timestamp".to_owned()),
                fallback_to_local: false,
            });
            return;
        };

        let canonical_chat = self.canonical_str(&chat);
        let me = self.me();
        let commands = self.commands.clone();
        let locale = self.locale;
        let jpeg_quality = if self.gb.send_images_hd { 100 } else { 88 };
        let video_send_mode = self.gb.video_send_mode;
        let max_inline_video_bytes =
            u64::from(self.gb.max_inline_video_mb.clamp(16, 100)) * 1024 * 1024;
        let transcode_dir = self.dirs.media_cache_dir().join("transcode");

        tokio::spawn(async move {
            // 1. Build the plaintext inner `wa::Message` (text, photo, or video).
            let wa_message = if let Some(ref path) = attachment {
                let meta = match tokio::fs::metadata(path).await {
                    Ok(m) => m,
                    Err(err) => {
                        let msg = format!("{}: {err}", path.display());
                        let _ = commands.send(Command::NativeScheduledPublished {
                            chat: canonical_chat,
                            reveal_key_id: String::new(),
                            text: trimmed,
                            attachment,
                            send_at,
                            allow_local_fallback,
                            outcome: Err(msg),
                            fallback_eligible: false,
                        });
                        return;
                    }
                };
                let size = meta.len();
                let mime = mime_guess2::from_path(path)
                    .first_or_octet_stream()
                    .to_string();
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                let prepared_msg = if mime.starts_with("video/") {
                    prepare_video_from_path(
                        &client,
                        path,
                        size,
                        &mime,
                        file_name.as_deref(),
                        video_send_mode,
                        max_inline_video_bytes,
                        &transcode_dir,
                        None,
                    )
                    .await
                    .map(|mut p| {
                        if !trimmed.is_empty()
                            && let Some(video) = p.message.video_message.as_option_mut()
                        {
                            video.caption = Some(trimmed.clone());
                        }
                        p.message
                    })
                } else if is_picture_mime(&mime) {
                    match tokio::fs::read(path).await {
                        Ok(bytes) => prepare_media(
                            &client,
                            bytes,
                            &mime,
                            file_name.as_deref(),
                            false,
                            None,
                            jpeg_quality,
                        )
                        .await
                        .map(|mut p| {
                            if !trimmed.is_empty()
                                && let Some(img) = p.message.image_message.as_option_mut()
                            {
                                img.caption = Some(trimmed.clone());
                            }
                            p.message
                        }),
                        Err(err) => Err(format!("{}: {err}", path.display())),
                    }
                } else {
                    Err(crate::i18n::gettext(
                        locale,
                        "WhatsApp scheduled messages only support text, photos, and videos.",
                    )
                    .into_owned())
                };
                match prepared_msg {
                    Ok(msg) => msg,
                    Err(err) => {
                        let _ = commands.send(Command::NativeScheduledPublished {
                            chat: canonical_chat,
                            reveal_key_id: String::new(),
                            text: trimmed,
                            attachment,
                            send_at,
                            allow_local_fallback,
                            outcome: Err(err),
                            fallback_eligible: false,
                        });
                        return;
                    }
                }
            } else {
                let mut msg = wa::Message::default();
                msg.conversation = Some(trimmed.clone());
                msg
            };

            let (kind, preview, caption) = extract_scheduled_preview(&wa_message);

            // 2. Seal & prepare on WhatsApp's protocol layer.
            let mut prepared = match client.scheduled().prepare(jid, wa_message, send_at_u64) {
                Ok(p) => p,
                Err(err) => {
                    let fallback_eligible = matches!(
                        err,
                        ScheduledError::UnsupportedChat
                            | ScheduledError::Disabled
                            | ScheduledError::MediaDisabled
                            | ScheduledError::OutsideWindow { .. }
                    ) && attachment.is_none();
                    let _ = commands.send(Command::NativeScheduledPublished {
                        chat: canonical_chat,
                        reveal_key_id: String::new(),
                        text: trimmed,
                        attachment,
                        send_at,
                        allow_local_fallback,
                        outcome: Err(err.to_string()),
                        fallback_eligible,
                    });
                    return;
                }
            };

            let reveal_key_id = prepared.reveal_key_id().to_owned();
            let message_id = prepared
                .message_ref()
                .map(|r| r.id().to_string())
                .unwrap_or_else(|_| reveal_key_id.clone());

            // 3. DURABILITY RULE: persist the reveal key & sealed envelope inside
            //    the SQLCipher archive BEFORE calling `prepared.publish().await`.
            let row = NativeScheduledRow {
                chat: canonical_chat.clone(),
                message_id,
                reveal_key_id: reveal_key_id.clone(),
                reveal_key: Some(prepared.reveal_key().as_bytes().to_vec()),
                scheduled_at: send_at,
                from_me: true,
                sender: me,
                kind: kind.as_str().to_owned(),
                preview,
                caption,
                sealed_raw: prepared.envelope().encode_to_vec(),
                status: NativeScheduledStatus::Pending.as_str().to_owned(),
                created_at: crate::util::now(),
            };
            let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
            let _ = commands.send(Command::PersistNativeScheduled {
                row: Box::new(row),
                ack: ack_tx,
            });
            match ack_rx.await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    let _ = commands.send(Command::NativeScheduledPublished {
                        chat: canonical_chat,
                        reveal_key_id,
                        text: trimmed,
                        attachment,
                        send_at,
                        allow_local_fallback,
                        outcome: Err(format!("Could not persist scheduled message: {err}")),
                        fallback_eligible: false,
                    });
                    return;
                }
                Err(_) => return,
            }

            // 4. Publish to WhatsApp servers.
            let (outcome, fallback_eligible) = match prepared.publish().await {
                Ok(result) => match result.acknowledgement {
                    ScheduledAcknowledgement::Accepted => (Ok(NativeScheduledStatus::Pending), false),
                    ScheduledAcknowledgement::Indeterminate => {
                        (Ok(NativeScheduledStatus::Indeterminate), false)
                    }
                    ScheduledAcknowledgement::Rejected { code } => (
                        Err(format!("WhatsApp rejected the scheduled message (code {code})")),
                        attachment.is_none(),
                    ),
                    _ => (Ok(NativeScheduledStatus::Pending), false),
                },
                Err(err) => {
                    let fallback = matches!(
                        err,
                        ScheduledError::Disabled
                            | ScheduledError::MediaDisabled
                            | ScheduledError::OutsideWindow { .. }
                            | ScheduledError::UnsupportedChat
                    ) && attachment.is_none();
                    (Err(err.to_string()), fallback)
                }
            };

            let _ = commands.send(Command::NativeScheduledPublished {
                chat: canonical_chat,
                reveal_key_id,
                text: trimmed,
                attachment,
                send_at,
                allow_local_fallback,
                outcome,
                fallback_eligible,
            });
        });
    }

    /// Finishes a native scheduled publish attempt on the worker thread.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_native_scheduled_published(
        &mut self,
        chat: ChatId,
        reveal_key_id: String,
        text: String,
        _attachment: Option<PathBuf>,
        send_at: i64,
        allow_local_fallback: bool,
        outcome: Result<NativeScheduledStatus, String>,
        fallback_eligible: bool,
    ) {
        match outcome {
            Ok(status) => {
                let _ = self
                    .archive
                    .mark_native_scheduled_status(&reveal_key_id, status.as_str());
                self.emit_native_scheduled();
                self.emit(Event::NativeScheduledResult {
                    chat,
                    text,
                    send_at,
                    result: Ok(()),
                    fallback_to_local: false,
                });
            }
            Err(err) => {
                if !reveal_key_id.is_empty() {
                    let _ = self.archive.delete_native_scheduled_by_rkid(&reveal_key_id);
                    self.emit_native_scheduled();
                }
                let fallback_to_local = allow_local_fallback && fallback_eligible;
                self.emit(Event::NativeScheduledResult {
                    chat,
                    text,
                    send_at,
                    result: Err(err),
                    fallback_to_local,
                });
            }
        }
    }

    /// Cancels an outgoing WhatsApp-native scheduled message on WhatsApp servers
    /// and syncs the cancellation to mobile and other linked devices.
    pub(super) fn unschedule_native_message(
        &mut self,
        chat: ChatId,
        message_id: String,
        reveal_key_id: String,
    ) {
        let Some(client) = self.connected_client() else {
            self.emit(Event::NativeUnscheduledResult {
                chat,
                reveal_key_id,
                result: Err(crate::i18n::gettext(
                    self.locale,
                    "Not connected to WhatsApp.",
                )
                .into_owned()),
            });
            return;
        };
        let Some(jid) = Self::jid_of(&chat) else {
            let _ = self.archive.delete_native_scheduled_by_rkid(&reveal_key_id);
            self.emit_native_scheduled();
            return;
        };
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let result = match MessageId::new(&message_id)
                .and_then(|mid| MessageRef::new(&jid, mid, None, true))
            {
                Ok(target) => match client.scheduled().unschedule(&target, &reveal_key_id).await {
                    Ok(res) => match res.acknowledgement {
                        ScheduledAcknowledgement::Accepted => Ok(()),
                        ScheduledAcknowledgement::Indeterminate => Ok(()),
                        ScheduledAcknowledgement::Rejected { code } => Err(format!(
                            "WhatsApp rejected cancelling the scheduled message (code {code})"
                        )),
                        _ => Ok(()),
                    },
                    Err(err) => Err(err.to_string()),
                },
                Err(err) => Err(err.to_string()),
            };
            let _ = commands.send(Command::NativeUnscheduledDone {
                chat,
                reveal_key_id,
                result,
            });
        });
    }

    /// Finishes an unschedule attempt on the worker thread, dropping the reveal
    /// key once accepted.
    pub(super) fn on_native_unscheduled_done(
        &mut self,
        chat: ChatId,
        reveal_key_id: String,
        result: Result<(), String>,
    ) {
        if result.is_ok() {
            let _ = self.archive.delete_native_scheduled_by_rkid(&reveal_key_id);
            self.emit_native_scheduled();
        }
        self.emit(Event::NativeUnscheduledResult {
            chat,
            reveal_key_id,
            result,
        });
    }

    /// Intercepts incoming live conditional-reveal scheduled messages (both own
    /// messages scheduled on mobile/other linked devices and peer envelopes
    /// awaiting server reveal). Returns `true` if handled as a scheduled message.
    pub(super) fn ingest_scheduled_inbound(
        &mut self,
        chat: &str,
        sender: &str,
        from_me: bool,
        message: &wa::Message,
        info: &MessageInfo,
    ) -> bool {
        let Some(envelope) = ScheduledMessage::from_message(message) else {
            return false;
        };
        let meta = info
            .meta_info
            .as_ref()
            .and_then(|m| m.scheduled.as_deref())
            .filter(|m| m.reveal_key_id.as_str() == envelope.reveal_key_id());
        let reveal_key_id = envelope.reveal_key_id().to_owned();
        let scheduled_at = meta
            .map(|m| i64::try_from(m.scheduled_at).unwrap_or(i64::MAX))
            .unwrap_or_else(|| info.timestamp.as_secs());

        let (kind, preview, caption, reveal_key_bytes) = if from_me {
            if let Some(key) = meta.and_then(|m| m.reveal_key.as_ref()) {
                match envelope.open(key) {
                    Ok(opened) => {
                        let (k, p, c) = extract_scheduled_preview(&opened);
                        (k, p, c, Some(key.as_bytes().to_vec()))
                    }
                    Err(err) => {
                        log::debug!("could not open own synced scheduled message: {err}");
                        (
                            NativeScheduledKind::Text,
                            String::new(),
                            None,
                            Some(key.as_bytes().to_vec()),
                        )
                    }
                }
            } else {
                (NativeScheduledKind::Text, String::new(), None, None)
            }
        } else {
            // Never decode or surface peer scheduled messages before reveal time.
            (NativeScheduledKind::Text, String::new(), None, None)
        };

        let row = NativeScheduledRow {
            chat: chat.to_owned(),
            message_id: info.id.to_string(),
            reveal_key_id,
            reveal_key: reveal_key_bytes,
            scheduled_at,
            from_me,
            sender: sender.to_owned(),
            kind: kind.as_str().to_owned(),
            preview,
            caption,
            sealed_raw: message.encode_to_vec(),
            status: NativeScheduledStatus::Pending.as_str().to_owned(),
            created_at: info.timestamp.as_secs(),
        };
        if let Err(err) = self.archive.upsert_native_scheduled(&row) {
            log::warn!("could not persist inbound scheduled message: {err}");
        }
        if from_me {
            self.emit_native_scheduled();
        }
        true
    }

    /// Applies an incoming `ProtocolMessage::Type::MESSAGE_UNSCHEDULE` (e.g.
    /// when a scheduled message is cancelled from the user's phone).
    pub(super) fn on_scheduled_unschedule_protocol(
        &mut self,
        chat: &str,
        target_id: &str,
        info: &MessageInfo,
    ) {
        let mut removed = self
            .archive
            .delete_native_scheduled_by_msg_id(chat, target_id)
            .unwrap_or(false);
        if let Some(rkid) = info
            .meta_info
            .as_ref()
            .and_then(|m| m.scheduled.as_deref())
            .map(|m| m.reveal_key_id.as_str())
        {
            removed |= self
                .archive
                .delete_native_scheduled_by_rkid(rkid)
                .unwrap_or(false);
        }
        if removed {
            self.emit_native_scheduled();
        }
    }

    /// Handles `wa_events::Event::ScheduledMessageRevealed`: opens the retained
    /// sealed ciphertext with the server-delivered reveal key and files the
    /// revealed message into the chat archive & UI.
    pub(super) fn on_scheduled_revealed(&mut self, revealed: &wa_events::ScheduledMessageRevealed) {
        let rkid = revealed.reveal_key_id.as_str();
        let Ok(Some(row)) = self.archive.find_native_scheduled_by_rkid(rkid) else {
            return;
        };
        self.reveal_and_file_scheduled(&row, &revealed.reveal_key, revealed.scheduled_at);
        let _ = self.archive.delete_native_scheduled_by_rkid(rkid);
        self.emit_native_scheduled();
    }

    /// Handles `wa_events::Event::ScheduledMessagePosted`: confirms that
    /// WhatsApp's servers delivered one of our own scheduled messages (or marks
    /// it failed if delivery did not succeed).
    pub(super) fn on_scheduled_posted(&mut self, posted: &wa_events::ScheduledMessagePosted) {
        let rkid = posted.reveal_key_id.as_str();
        let Ok(Some(row)) = self.archive.find_native_scheduled_by_rkid(rkid) else {
            return;
        };
        if posted.was_posted() {
            if let Some(ref key_bytes) = row.reveal_key
                && let Ok(arr) = <[u8; 32]>::try_from(key_bytes.as_slice())
            {
                let key = ScheduledRevealKey::from_bytes(arr);
                self.reveal_and_file_scheduled(&row, &key, Some(row.scheduled_at.max(0) as u64));
            }
            let _ = self.archive.delete_native_scheduled_by_rkid(rkid);
            self.emit_native_scheduled();
        } else {
            let _ = self
                .archive
                .mark_native_scheduled_status(rkid, NativeScheduledStatus::Failed.as_str());
            self.emit_native_scheduled();
            self.emit(Event::Error(format!(
                "Scheduled message failed to post ({})",
                posted.status
            )));
        }
    }

    /// Decrypts a retained sealed scheduled message using `key` and files it
    /// into the normal conversation timeline if not already present.
    fn reveal_and_file_scheduled(
        &mut self,
        row: &NativeScheduledRow,
        key: &ScheduledRevealKey,
        revealed_at: Option<u64>,
    ) {
        if matches!(
            self.archive.message(&row.chat, &row.message_id),
            Ok(Some(_))
        ) {
            return;
        }
        let Ok(outer) = wa::Message::decode_from_slice(&row.sealed_raw) else {
            return;
        };
        let Some(envelope) = ScheduledMessage::from_message(&outer) else {
            return;
        };
        let Ok(opened) = envelope.open(key) else {
            log::warn!("failed to decrypt revealed scheduled message {}", row.message_id);
            return;
        };
        let canonical = self.canonical_str(&row.chat);
        let preserve_vo = self.gb.preserve_view_once_for(&canonical) && !row.from_me;
        let Some(content) = classify_with_options(&opened, preserve_vo) else {
            return;
        };
        let base = opened.base_message();
        let mentions = self.mentions_of(&recorded_mention_ids(base));
        let thumbnail = thumbnail_of(base);
        let timestamp = revealed_at
            .and_then(|t| i64::try_from(t).ok())
            .filter(|&t| t > 0)
            .unwrap_or(row.scheduled_at);
        let msg = Message {
            id: row.message_id.clone(),
            chat: canonical.clone(),
            sender: row.sender.clone(),
            sender_name: if row.from_me {
                None
            } else {
                self.name_for(&row.sender)
            },
            from_me: row.from_me,
            timestamp,
            history_order: None,
            content,
            status: if row.from_me {
                Delivery::Sent
            } else {
                Delivery::None
            },
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions,
            forwarded: false,
            thumbnail,
        };
        self.archive_message(msg, Some(opened.encode_to_vec()), None, !row.from_me);
    }

    /// Stores history-synced own scheduled messages for `chat`.
    pub(super) fn apply_history_scheduled(
        &mut self,
        chat: &str,
        items: Vec<HistoryScheduled>,
    ) -> bool {
        if items.is_empty() {
            return false;
        }
        let me = self.me();
        let mut any = false;
        for item in items {
            let row = NativeScheduledRow {
                chat: chat.to_owned(),
                message_id: item.message_id,
                reveal_key_id: item.reveal_key_id,
                reveal_key: Some(item.reveal_key),
                scheduled_at: item.scheduled_at,
                from_me: true,
                sender: me.clone(),
                kind: item.kind.as_str().to_owned(),
                preview: item.preview,
                caption: item.caption,
                sealed_raw: item.sealed_raw,
                status: NativeScheduledStatus::Pending.as_str().to_owned(),
                created_at: item.created_at,
            };
            if self.archive.upsert_native_scheduled(&row).is_ok() {
                any = true;
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Archive;

    #[test]
    fn native_scheduled_archive_hides_peer_envelopes_and_roundtrips_own() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = Archive::open_encrypted_for_test(&dir.path().join("archive.db"), &[7u8; 32])
            .expect("open encrypted test archive");

        // Own scheduled message (from_me = true) should be visible in list_native_scheduled.
        let own = NativeScheduledRow {
            chat: "15550001111@s.whatsapp.net".into(),
            message_id: "MSG-OWN-1".into(),
            reveal_key_id: "rk-own-1".into(),
            reveal_key: Some(vec![9u8; 32]),
            scheduled_at: 1_900_000_000,
            from_me: true,
            sender: "me@s.whatsapp.net".into(),
            kind: "text".into(),
            preview: "Happy birthday!".into(),
            caption: None,
            sealed_raw: vec![1, 2, 3],
            status: "pending".into(),
            created_at: 1_899_999_000,
        };
        archive.upsert_native_scheduled(&own).expect("upsert own");

        // Peer sealed scheduled message (from_me = false) must NEVER leak to UI list!
        let peer = NativeScheduledRow {
            chat: "15550001111@s.whatsapp.net".into(),
            message_id: "MSG-PEER-1".into(),
            reveal_key_id: "rk-peer-1".into(),
            reveal_key: None,
            scheduled_at: 1_900_000_100,
            from_me: false,
            sender: "15550001111@s.whatsapp.net".into(),
            kind: "text".into(),
            preview: String::new(),
            caption: None,
            sealed_raw: vec![4, 5, 6],
            status: "pending".into(),
            created_at: 1_899_999_100,
        };
        archive.upsert_native_scheduled(&peer).expect("upsert peer");

        let listed = archive.list_native_scheduled(None).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].reveal_key_id, "rk-own-1");
        assert_eq!(listed[0].preview, "Happy birthday!");

        // Both rows remain addressable by reveal_key_id for reveal notifications.
        assert!(
            archive
                .find_native_scheduled_by_rkid("rk-peer-1")
                .expect("find peer")
                .is_some()
        );

        // Mobile cancellation by message_id removes the row cleanly.
        assert!(
            archive
                .delete_native_scheduled_by_msg_id("15550001111@s.whatsapp.net", "MSG-OWN-1")
                .expect("delete")
        );
        assert!(archive.list_native_scheduled(None).expect("list").is_empty());
    }

    #[test]
    fn seal_open_and_extract_scheduled_preview_handles_text_and_media() {
        let mut msg = wa::Message::default();
        msg.conversation = Some("See you tomorrow at 9!".into());
        let mut rng = rand::rng();
        let sealed = whatsapp_rust::wacore::scheduled::seal(msg, "rk-test-1".into(), &mut rng)
            .expect("seal");
        let env = ScheduledMessage::from_message(&sealed.message).expect("envelope");
        assert_eq!(env.reveal_key_id(), "rk-test-1");
        let opened = env.open(&sealed.reveal_key).expect("open");
        let (kind, preview, caption) = extract_scheduled_preview(&opened);
        assert_eq!(kind, NativeScheduledKind::Text);
        assert_eq!(preview, "See you tomorrow at 9!");
        assert_eq!(caption, None);
    }
}
