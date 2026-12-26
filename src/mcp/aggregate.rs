//! "Wait and combine" windows for outbound webhooks.
//!
//! A webhook that opts in does not fire on the first incoming message of a
//! chat (often just a greeting). The first message opens a window for that
//! webhook and chat; messages arriving until the countdown ends join it, and
//! one combined `message.received` event is delivered at the end.
//!
//! When the countdown ends while the contact is still typing, it is extended
//! by `typing_extend_secs` and checked again when that runs out, repeating
//! until they stop, up to [`TYPING_EXTENSION_CAP_SECS`] beyond the configured
//! delay. Typing earlier in the window never moves the deadline (the elapsed
//! time plus the extension must pass the countdown for it to matter, which is
//! only true at its end), so a window with a quiet contact keeps its countdown.
//!
//! Windows live in memory only and are dropped when the app exits; nothing is
//! written to disk, so no message content outlives the process. The state
//! machine is pure (the clock and the typing lookup are passed in), which is
//! what the tests drive.

use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::webhooks::WebhookTriggerEvent;
use crate::model::{ChatId, ChatKind};

/// A window delivers early once it holds this many messages, bounding memory.
pub const MAX_WINDOW_MESSAGES: usize = 200;
/// Most a typing contact can push a countdown past its configured end.
pub const TYPING_EXTENSION_CAP_SECS: i64 = 10 * 60;

/// How one window is currently configured to behave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowParams {
    pub delay_secs: i64,
    /// `None` while the typing extension is off.
    pub typing_extend_secs: Option<i64>,
}

/// What to do with an open window, decided from the live configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Directive {
    /// Keep counting down with these settings.
    Wait(WindowParams),
    /// Keep the window untouched (the app is locked): nothing leaves, nothing is lost.
    Hold,
    /// Aggregation was switched off: deliver what was gathered now.
    FlushNow,
    /// The webhook or the chat is gone or off limits: forget the window.
    Discard,
}

/// Facts about a combined delivery, carried into the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregationMeta {
    pub message_count: usize,
    pub first_message_at: i64,
    pub last_message_at: i64,
    /// Seconds between the window opening and the delivery.
    pub waited_secs: i64,
    /// Seconds the countdown was pushed out because the contact kept typing.
    pub typing_extended_secs: i64,
}

#[derive(Debug)]
struct Window {
    opened_at: i64,
    /// Latest deadline a typing contact has pushed the countdown to (0 = never).
    extended_until: i64,
    events: Vec<WebhookTriggerEvent>,
}

/// A combined event ready to go out for one webhook.
#[derive(Debug)]
pub struct Ready {
    pub webhook_id: String,
    pub event: WebhookTriggerEvent,
}

/// All open windows, keyed by webhook and chat.
#[derive(Debug, Default)]
pub struct Aggregator {
    windows: HashMap<(String, ChatId), Window>,
}

impl Aggregator {
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn has_window(&self, webhook_id: &str, chat: &ChatId) -> bool {
        self.windows
            .contains_key(&(webhook_id.to_owned(), chat.clone()))
    }

    /// Adds a message, opening the window at `now` when the chat has none.
    /// Returns the combined event right away when the window is full.
    pub fn push(
        &mut self,
        webhook_id: &str,
        event: WebhookTriggerEvent,
        now: i64,
    ) -> Option<Ready> {
        let key = (webhook_id.to_owned(), event.chat_id.clone());
        let window = self.windows.entry(key.clone()).or_insert_with(|| Window {
            opened_at: now,
            extended_until: 0,
            events: Vec::new(),
        });
        window.events.push(event);
        if window.events.len() >= MAX_WINDOW_MESSAGES {
            let window = self.windows.remove(&key)?;
            return Some(merge(webhook_id, window, now, 0));
        }
        None
    }

    /// Drops every window of a webhook (deleted, disabled, or re-registered).
    pub fn discard_webhook(&mut self, webhook_id: &str) {
        self.windows.retain(|(id, _), _| id != webhook_id);
    }

    /// Advances every window to `now`.
    ///
    /// `directive` reads the live configuration for a window; `typing` says
    /// whether the contact of its chat is composing right now.
    pub fn tick(
        &mut self,
        now: i64,
        typing: &dyn Fn(&WebhookTriggerEvent) -> bool,
        directive: &mut dyn FnMut(&str, &WebhookTriggerEvent) -> Directive,
    ) -> Vec<Ready> {
        let mut flush = Vec::new();
        let mut forget = Vec::new();
        for (key, window) in &mut self.windows {
            let Some(last) = window.events.last() else {
                forget.push(key.clone());
                continue;
            };
            match directive(&key.0, last) {
                Directive::Hold => {}
                Directive::Discard => forget.push(key.clone()),
                Directive::FlushNow => flush.push((key.clone(), 0)),
                Directive::Wait(params) => {
                    let base = window.opened_at + params.delay_secs;
                    let mut deadline = base.max(window.extended_until);
                    if now >= deadline
                        && let Some(extend) = params.typing_extend_secs
                        && typing(last)
                    {
                        // Still typing as the countdown ends: give them
                        // `extend` more seconds, then look again.
                        let candidate = (now + extend).min(base + TYPING_EXTENSION_CAP_SECS);
                        if candidate > deadline {
                            window.extended_until = candidate;
                            deadline = candidate;
                        }
                    }
                    if now >= deadline {
                        flush.push((key.clone(), (deadline - base).max(0)));
                    }
                }
            }
        }
        for key in forget {
            self.windows.remove(&key);
        }
        flush
            .into_iter()
            .filter_map(|(key, extended)| {
                let window = self.windows.remove(&key)?;
                Some(merge(&key.0, window, now, extended))
            })
            .collect()
    }
}

/// Folds a window's messages into one `message.received` event.
fn merge(webhook_id: &str, window: Window, now: i64, extended_secs: i64) -> Ready {
    let Window {
        opened_at, events, ..
    } = window;
    let count = events.len();
    let first_at = events.first().map_or(now, |e| e.timestamp);
    let last_at = events.last().map_or(now, |e| e.timestamp);
    let meta = AggregationMeta {
        message_count: count,
        first_message_at: first_at,
        last_message_at: last_at,
        waited_secs: (now - opened_at).max(0),
        typing_extended_secs: extended_secs,
    };

    let group_like = events
        .last()
        .is_some_and(|e| e.chat_kind != ChatKind::Direct);
    let mut lines: Vec<String> = Vec::with_capacity(count);
    for event in &events {
        let Some(text) = event
            .text_for_trigger
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let who = event
            .sender_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .or(event.sender_id.as_deref());
        match who {
            Some(who) if group_like => lines.push(format!("{who}: {text}")),
            _ => lines.push(text.to_owned()),
        }
    }
    let combined = lines.join("\n");

    let kinds: HashSet<&str> = events
        .iter()
        .filter_map(|e| e.content_kind.as_deref())
        .collect();
    let content_kind = match kinds.len() {
        0 => None,
        1 => kinds.iter().next().map(|k| (*k).to_owned()),
        _ => Some("mixed".to_owned()),
    };
    let has_media = events.iter().any(|e| e.has_media);
    let has_reply = events.iter().any(|e| e.has_reply);
    let messages: Vec<Value> = events.iter().map(|e| e.full_data.clone()).collect();

    let mut last = events.into_iter().next_back().expect("window has messages");
    let mut data = match last.full_data.take() {
        Value::Object(map) => map,
        other => {
            let mut map = serde_json::Map::new();
            map.insert("message".into(), other);
            map
        }
    };
    data.insert("aggregated".into(), json!(true));
    data.insert("message_count".into(), json!(count));
    data.insert("combined_text".into(), json!(combined));
    data.insert("messages".into(), Value::Array(messages));

    last.full_data = Value::Object(data);
    last.text_for_trigger = Some(combined);
    last.content_kind = content_kind;
    last.has_media = has_media;
    last.has_reply = has_reply;
    last.aggregation = Some(meta);
    Ready {
        webhook_id: webhook_id.to_owned(),
        event: last,
    }
}

#[derive(Default)]
struct LiveInner {
    typing: HashSet<(String, ChatId)>,
    locked: HashSet<(String, ChatId)>,
}

/// What the window needs to know about the chats, published by the app each
/// frame: who is typing, which chats are locked now, and how many windows are
/// open (so the app only gathers locked chats while there is something to guard).
#[derive(Default)]
pub struct LiveChatState {
    inner: RwLock<LiveInner>,
    pending: AtomicUsize,
}

impl LiveChatState {
    /// Replaces the snapshot. `account` strings are `AccountId::as_str`.
    pub fn publish(
        &self,
        typing: HashSet<(String, ChatId)>,
        locked: HashSet<(String, ChatId)>,
    ) {
        let mut inner = self.inner.write().unwrap_or_else(|p| p.into_inner());
        inner.typing = typing;
        inner.locked = locked;
    }

    /// Whether the published typing set differs from `typing` (cheap change check).
    pub fn typing_differs(&self, typing: &HashSet<(String, ChatId)>) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        &inner.typing != typing
    }

    pub fn is_typing(&self, account: &str, chat: &ChatId) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner.typing.contains(&(account.to_owned(), chat.clone()))
    }

    pub fn is_locked(&self, account: &str, chat: &ChatId) -> bool {
        let inner = self.inner.read().unwrap_or_else(|p| p.into_inner());
        inner.locked.contains(&(account.to_owned(), chat.clone()))
    }

    pub fn set_pending(&self, count: usize) {
        self.pending.store(count, Ordering::Relaxed);
    }

    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::config::WebhookEventKind;
    use crate::model::AccountId;

    fn message(chat: &str, id: &str, text: &str, at: i64) -> WebhookTriggerEvent {
        WebhookTriggerEvent {
            account_id: AccountId::first(),
            event_kind: WebhookEventKind::MessageReceived,
            chat_id: chat.to_owned(),
            chat_title: "Mira".into(),
            chat_kind: ChatKind::Direct,
            is_locked: false,
            from_me: false,
            message_id: Some(id.to_owned()),
            sender_id: Some(chat.to_owned()),
            sender_name: Some("Mira".into()),
            timestamp: at,
            text_for_trigger: Some(text.to_owned()),
            content_kind: Some("text".into()),
            has_media: false,
            has_reply: false,
            full_data: json!({ "id": id, "text": text }),
            aggregation: None,
        }
    }

    const FIVE_MIN: WindowParams = WindowParams {
        delay_secs: 300,
        typing_extend_secs: Some(60),
    };

    fn run(
        agg: &mut Aggregator,
        now: i64,
        typing: bool,
        params: WindowParams,
    ) -> Vec<Ready> {
        agg.tick(now, &|_| typing, &mut |_, _| Directive::Wait(params))
    }

    #[test]
    fn combines_messages_until_the_delay_after_the_first() {
        let mut agg = Aggregator::default();
        assert!(agg.push("w", message("a", "1", "hi", 1000), 1000).is_none());
        assert!(agg.push("w", message("a", "2", "are you there?", 1100), 1100).is_none());
        assert!(agg.push("w", message("a", "3", "need a quote", 1290), 1290).is_none());
        // Counted from the FIRST message: nothing before 1300, a message
        // arriving later does not restart the clock.
        assert!(run(&mut agg, 1299, false, FIVE_MIN).is_empty());
        let ready = run(&mut agg, 1300, false, FIVE_MIN);
        assert_eq!(ready.len(), 1);
        let event = &ready[0].event;
        let meta = event.aggregation.as_ref().expect("aggregation meta");
        assert_eq!(meta.message_count, 3);
        assert_eq!(meta.first_message_at, 1000);
        assert_eq!(meta.last_message_at, 1290);
        assert_eq!(meta.waited_secs, 300);
        assert_eq!(meta.typing_extended_secs, 0);
        assert_eq!(
            event.text_for_trigger.as_deref(),
            Some("hi\nare you there?\nneed a quote")
        );
        assert_eq!(event.message_id.as_deref(), Some("3"));
        assert_eq!(event.full_data["aggregated"], json!(true));
        assert_eq!(event.full_data["messages"].as_array().map(Vec::len), Some(3));
        assert!(agg.is_empty());
    }

    #[test]
    fn typing_early_in_the_window_does_not_move_the_deadline() {
        let mut agg = Aggregator::default();
        agg.push("w", message("a", "1", "hi", 1000), 1000);
        // 2 minutes in: 2:00 + 1:00 = 3:00, still before 5:00.
        assert!(run(&mut agg, 1120, true, FIVE_MIN).is_empty());
        let ready = run(&mut agg, 1300, false, FIVE_MIN);
        assert_eq!(ready.len(), 1, "keeps the original countdown");
        assert_eq!(ready[0].event.aggregation.as_ref().unwrap().typing_extended_secs, 0);
    }

    #[test]
    fn typing_at_the_end_extends_and_repeats_until_they_stop() {
        let mut agg = Aggregator::default();
        agg.push("w", message("a", "1", "hi", 1000), 1000);
        // Typing before the end (4:30) changes nothing.
        assert!(run(&mut agg, 1270, true, FIVE_MIN).is_empty());
        // At 5:00 still typing: extended to 6:00.
        assert!(run(&mut agg, 1300, true, FIVE_MIN).is_empty());
        assert!(run(&mut agg, 1330, true, FIVE_MIN).is_empty());
        // At 6:00 still typing: extended to 7:00.
        assert!(run(&mut agg, 1360, true, FIVE_MIN).is_empty());
        assert!(run(&mut agg, 1419, false, FIVE_MIN).is_empty());
        // At 7:00 they have stopped: it delivers.
        let ready = run(&mut agg, 1420, false, FIVE_MIN);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].event.aggregation.as_ref().unwrap().typing_extended_secs, 120);
    }

    #[test]
    fn typing_extension_is_capped() {
        let mut agg = Aggregator::default();
        agg.push("w", message("a", "1", "hi", 0), 0);
        let limit = 300 + TYPING_EXTENSION_CAP_SECS;
        let mut now = 290;
        let mut delivered = None;
        while now < limit + 120 {
            let ready = run(&mut agg, now, true, FIVE_MIN);
            if let Some(r) = ready.into_iter().next() {
                delivered = Some((now, r));
                break;
            }
            now += 10;
        }
        let (at, ready) = delivered.expect("delivered despite constant typing");
        assert!(at <= limit + 10, "delivered at {at}, cap {limit}");
        assert_eq!(
            ready.event.aggregation.unwrap().typing_extended_secs,
            TYPING_EXTENSION_CAP_SECS
        );
    }

    #[test]
    fn extension_switched_off_never_waits_for_typing() {
        let mut agg = Aggregator::default();
        agg.push("w", message("a", "1", "hi", 0), 0);
        let params = WindowParams {
            delay_secs: 300,
            typing_extend_secs: None,
        };
        assert_eq!(run(&mut agg, 300, true, params).len(), 1);
    }

    #[test]
    fn chats_and_webhooks_have_separate_windows() {
        let mut agg = Aggregator::default();
        agg.push("w1", message("a", "1", "hi", 0), 0);
        agg.push("w1", message("b", "2", "yo", 100), 100);
        agg.push("w2", message("a", "3", "hey", 100), 100);
        assert_eq!(agg.len(), 3);
        let ready = run(&mut agg, 300, false, FIVE_MIN);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].webhook_id, "w1");
        assert_eq!(agg.len(), 2);
        agg.discard_webhook("w2");
        assert_eq!(agg.len(), 1);
    }

    #[test]
    fn directives_flush_hold_and_discard() {
        let mut agg = Aggregator::default();
        agg.push("hold", message("a", "1", "hi", 0), 0);
        agg.push("flush", message("a", "2", "hi", 0), 0);
        agg.push("drop", message("a", "3", "hi", 0), 0);
        let ready = agg.tick(1, &|_| false, &mut |id, _| match id {
            "hold" => Directive::Hold,
            "flush" => Directive::FlushNow,
            _ => Directive::Discard,
        });
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].webhook_id, "flush");
        assert_eq!(agg.len(), 1);
        assert!(agg.has_window("hold", &"a".to_owned()));
    }

    #[test]
    fn a_full_window_delivers_early() {
        let mut agg = Aggregator::default();
        let mut early = None;
        for n in 0..MAX_WINDOW_MESSAGES {
            early = agg.push("w", message("a", &n.to_string(), "x", n as i64), 0);
        }
        let ready = early.expect("delivered at the cap");
        assert_eq!(ready.event.aggregation.unwrap().message_count, MAX_WINDOW_MESSAGES);
        assert!(agg.is_empty());
    }

    #[test]
    fn group_text_names_the_speaker_and_mixed_kinds_are_labelled() {
        let mut agg = Aggregator::default();
        let mut one = message("g@g.us", "1", "hello", 0);
        one.chat_kind = ChatKind::Group;
        one.sender_name = Some("Sam".into());
        let mut two = message("g@g.us", "2", "", 1);
        two.chat_kind = ChatKind::Group;
        two.sender_name = Some("Lee".into());
        two.text_for_trigger = Some("see photo".into());
        two.content_kind = Some("image".into());
        two.has_media = true;
        agg.push("w", one, 0);
        agg.push("w", two, 1);
        let ready = run(&mut agg, 300, false, FIVE_MIN);
        let event = &ready[0].event;
        assert_eq!(event.text_for_trigger.as_deref(), Some("Sam: hello\nLee: see photo"));
        assert_eq!(event.content_kind.as_deref(), Some("mixed"));
        assert!(event.has_media);
    }

    #[test]
    fn live_state_tracks_typing_and_locks_per_account() {
        let live = LiveChatState::default();
        let typing: HashSet<_> = [("1".to_owned(), "a".to_owned())].into();
        assert!(live.typing_differs(&typing));
        live.publish(typing.clone(), HashSet::new());
        assert!(!live.typing_differs(&typing));
        assert!(live.is_typing("1", &"a".to_owned()));
        assert!(!live.is_typing("2", &"a".to_owned()));
        assert!(!live.is_locked("1", &"a".to_owned()));
        live.set_pending(3);
        assert_eq!(live.pending(), 3);
    }
}
