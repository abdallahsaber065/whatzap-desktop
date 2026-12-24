//! GBWhatsApp-inspired privacy, productivity, media, status, and appearance
//! extensions for ZapFast.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{AccountId, ChatId, GroupJoinRequest, Message};
use crate::settings::WallpaperColor;

/// Quick reply template expanded from `/shortcut` in the composer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickReply {
    pub shortcut: String,
    pub text: String,
}

/// Returns whether an account-scoped item (`ScheduledMessage` or `MessageReminder`)
/// belongs to `active`. Legacy entries without an owner (`None`) only match
/// single-account setups so multi-account switches never leak data.
pub fn belongs_to_account(
    owner: Option<&AccountId>,
    active: &AccountId,
    account_count: usize,
) -> bool {
    match owner {
        Some(id) => id == active,
        None => account_count <= 1,
    }
}

/// Scheduled message waiting to be sent when `send_at` (Unix seconds) arrives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledMessage {
    pub id: u64,
    #[serde(default)]
    pub account_id: Option<AccountId>,
    pub chat: ChatId,
    pub chat_label: String,
    pub text: String,
    pub send_at: i64,
}

/// Auto-reply rule matched against live incoming direct (or group) messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoReplyRule {
    pub id: u64,
    pub enabled: bool,
    /// Case-insensitive substring; empty matches any incoming text message.
    pub keyword: String,
    pub reply: String,
    /// Local hour window `[start_hour, end_hour)` (`0..=24`; `0..24` = always).
    pub start_hour: u8,
    pub end_hour: u8,
    pub allow_groups: bool,
}

/// Reminder attached to a received or sent message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageReminder {
    pub id: u64,
    #[serde(default)]
    pub account_id: Option<AccountId>,
    pub chat: ChatId,
    pub chat_label: String,
    pub message_id: String,
    pub preview: String,
    pub remind_at: i64,
}

/// Per-chat wallpaper override (colour or local image path).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatWallpaper {
    #[serde(default)]
    pub color: Option<WallpaperColor>,
    #[serde(default)]
    pub image: Option<PathBuf>,
}

/// WhatsApp Status entries expire 24 hours after publication.
pub const STATUS_EXPIRY_SECS: i64 = 24 * 60 * 60;

/// Who may view a Status published from ZapFast Plus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusAudienceMode {
    /// Follow whatever audience list WhatsApp on the phone currently uses.
    #[default]
    Default,
    /// All known contacts.
    Contacts,
    /// All known contacts except the selected JIDs (`DenyList`).
    Exclude,
    /// Only the selected JIDs (`AllowList`).
    OnlyShareWith,
}

/// Resolved audience choice passed to the backend when publishing a Status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusAudienceSpec {
    pub mode: StatusAudienceMode,
    pub jids: Vec<ChatId>,
}

/// Phone-synced WhatsApp Status privacy settings (`RegularHigh` `status_privacy`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncedStatusPrivacy {
    pub mode: StatusAudienceMode,
    /// Canonical JIDs for `Exclude` (hidden contacts) or `OnlyShareWith`.
    pub user_jids: Vec<ChatId>,
}

/// Media kind of a captured WhatsApp Status update (`status@broadcast`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Text,
    Image,
    Video,
}

/// Curated WhatsApp-style background colors for Text Status creation (ARGB).
pub const STATUS_TEXT_BACKGROUNDS: [(u32, &str); 8] = [
    (0xFF1B8755, "Emerald"),
    (0xFF26547C, "Ocean"),
    (0xFF6C3483, "Purple"),
    (0xFFD64550, "Coral"),
    (0xFFC96A1B, "Amber"),
    (0xFF1F6F78, "Teal"),
    (0xFF3B429F, "Indigo"),
    (0xFF2C3E50, "Slate"),
];

/// Font style choices for Text Status updates, mapped to WhatsApp's `FontType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusTextFont {
    #[default]
    Sans,
    Bold,
    Heavy,
    Mono,
}

impl StatusTextFont {
    pub fn next(self) -> Self {
        match self {
            Self::Sans => Self::Bold,
            Self::Bold => Self::Heavy,
            Self::Heavy => Self::Mono,
            Self::Mono => Self::Sans,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Sans => "Sans",
            Self::Bold => "Bold",
            Self::Heavy => "Heavy",
            Self::Mono => "Mono",
        }
    }
}

/// One contact who viewed an outgoing WhatsApp Status update (`status@broadcast`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusViewer {
    pub id: String,
    pub name: Option<String>,
    pub viewed_at: i64,
}

/// Captured WhatsApp Status update stored locally for anonymous viewing,
/// anti-delete preservation, and one-click saving.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusEntry {
    pub id: String,
    pub sender: String,
    pub sender_name: Option<String>,
    pub timestamp: i64,
    pub kind: StatusKind,
    pub text: Option<String>,
    pub media_path: Option<PathBuf>,
    pub mime: Option<String>,
    #[serde(default)]
    pub deleted_by_sender: bool,
    #[serde(default)]
    pub viewed: bool,
    #[serde(default)]
    pub viewers: Vec<StatusViewer>,
    #[serde(default)]
    pub background_argb: Option<u32>,
    #[serde(default)]
    pub font: StatusTextFont,
    #[serde(default)]
    pub liked: bool,
    #[serde(default)]
    pub audience_recipients: Vec<String>,
}

/// Companion pairing identity used when View-Once compatibility mode is enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewOncePairingProfile {
    /// Baileys `Browsers.android('13')` wire shape (`Platform::ANDROID`, no `web_info`,
    /// `passive_login = true`, `DeviceProps(os="13", 10.15.7, ANDROID_PHONE)`, QR `,9`).
    #[default]
    AndroidBaileys,
    /// `@neoxr/baileys` Android + Chrome hybrid (`Platform::ANDROID`, `web_info = WEB_BROWSER`,
    /// `passive_login = true`, `DeviceProps(os="Mac OS", 10.15.7, CHROME)`, QR `,1`).
    AndroidWeb,
    /// `@neoxr/baileys` iOS + Chrome hybrid (`Platform::IOS`, `web_info = WEB_BROWSER`,
    /// `passive_login = true`, `DeviceProps(os="Mac OS", 10.15.7, CHROME)`, QR `,1`).
    Ios,
    /// WhatsApp Business (`Platform::SMB_ANDROID`, `web_info = WEB_BROWSER`,
    /// `passive_login = false`, `DeviceProps(os="Android", app_version, ANDROID_PHONE)`, QR `,1`).
    Business,
}

impl ViewOncePairingProfile {
    pub const ALL: [Self; 4] = [
        Self::AndroidBaileys,
        Self::AndroidWeb,
        Self::Ios,
        Self::Business,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AndroidBaileys => "Android (Baileys)",
            Self::AndroidWeb => "Android (Chrome)",
            Self::Ios => "iOS (iPhone)",
            Self::Business => "WhatsApp Business",
        }
    }

    pub const fn log_name(self) -> &'static str {
        match self {
            Self::AndroidBaileys => "android_baileys",
            Self::AndroidWeb => "android_web",
            Self::Ios => "ios",
            Self::Business => "business",
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::AndroidBaileys => {
                "Android 13 Baileys profile (Platform::ANDROID without web_info, passive_login=true, QR type 9). Recommended for personal WhatsApp."
            }
            Self::AndroidWeb => {
                "Android + Chrome hybrid profile (Platform::ANDROID with web_info, passive_login=true, QR type 1). Alternative for personal WhatsApp."
            }
            Self::Ios => {
                "iOS + Chrome hybrid profile (Platform::IOS with web_info, passive_login=true, QR type 1). Alternative for personal accounts on iPhone."
            }
            Self::Business => {
                "WhatsApp Business profile (Platform::SMB_ANDROID with web_info, QR type 1). Use when your primary phone runs WhatsApp Business."
            }
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_max_inline_video_mb() -> u32 {
    64
}

fn default_max_batch_attachments() -> usize {
    crate::model::MAX_BATCH_ATTACHMENTS
}

fn default_max_auto_mb() -> u32 {
    64
}

fn default_max_concurrent() -> u8 {
    3
}

fn default_status_video_segment_secs() -> u32 {
    30
}

/// How outgoing videos larger than `max_inline_video_mb` (or non-MP4 formats) are handled (module 36).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoSendMode {
    /// Compress videos above `max_inline_video_mb` or non-MP4; send very large files as document.
    #[default]
    AutoSmart,
    /// Always compress/transcode to fit inline within `max_inline_video_mb`.
    CompressToFit,
    /// Send videos above `max_inline_video_mb` losslessly as documents (up to 2 GiB).
    SendLargeAsDocument,
}

impl VideoSendMode {
    pub const ALL: [Self; 3] = [
        Self::AutoSmart,
        Self::CompressToFit,
        Self::SendLargeAsDocument,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoSmart => "Smart (compress or send as document)",
            Self::CompressToFit => "Always compress to fit inline",
            Self::SendLargeAsDocument => "Send large videos as document",
        }
    }
}

/// Per-chat media visibility and external-storage privacy settings (module 41).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMediaVisibility {
    /// Mask media inline in the conversation and info gallery until clicked.
    pub hide_in_chat: bool,
    /// Keep downloaded files in the private cache instead of `download_folder`.
    pub skip_external_save: bool,
    /// Exclude this chat from bulk "Download all media" and media exports.
    pub skip_media_export: bool,
}

impl ChatMediaVisibility {
    pub const fn is_default(self) -> bool {
        !self.hide_in_chat && !self.skip_external_save && !self.skip_media_export
    }
}

/// Attachment media category evaluated by [`DownloadRules::allows_auto`] (module 42).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadMediaKind {
    Photo,
    Audio,
    Video,
    Document,
    Sticker,
}

/// Per-chat automatic download policy override (module 42).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatDownloadPolicy {
    /// Follow the global automatic download rules.
    #[default]
    Inherit,
    /// Always auto-download eligible attachments in this chat (up to `max_auto_mb`).
    AlwaysAuto,
    /// Never auto-download attachments in this chat.
    ManualOnly,
    /// Auto-download only lightweight media (photos, audio/voice, stickers).
    WifiLight,
}

impl ChatDownloadPolicy {
    pub const ALL: [Self; 4] = [
        Self::Inherit,
        Self::AlwaysAuto,
        Self::ManualOnly,
        Self::WifiLight,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Inherit => "Follow global rules",
            Self::AlwaysAuto => "Always auto-download",
            Self::ManualOnly => "Manual only",
            Self::WifiLight => "Light (photos & audio only)",
        }
    }
}

/// Advanced automatic and concurrent attachment download rules (module 42).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadRules {
    pub auto_photos: bool,
    pub auto_audio: bool,
    pub auto_videos: bool,
    pub auto_documents: bool,
    #[serde(default = "default_true")]
    pub auto_stickers: bool,
    /// Maximum automatic download size in MiB (`1..=512`, default `64`).
    #[serde(default = "default_max_auto_mb")]
    pub max_auto_mb: u32,
    /// Maximum concurrent attachment downloads (`1..=8`, default `3`).
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u8,
    /// Pause all automatic background downloads (manual clicks still proceed).
    pub paused: bool,
    /// Per-chat automatic download policy overrides.
    pub chat_overrides: BTreeMap<ChatId, ChatDownloadPolicy>,
}

impl Default for DownloadRules {
    fn default() -> Self {
        Self {
            auto_photos: false,
            auto_audio: false,
            auto_videos: false,
            auto_documents: false,
            auto_stickers: true,
            max_auto_mb: 64,
            max_concurrent: 3,
            paused: false,
            chat_overrides: BTreeMap::new(),
        }
    }
}

impl DownloadRules {
    /// Maximum automatic download size in bytes, clamped to `1..=512` MiB.
    pub fn max_auto_bytes(&self) -> u64 {
        u64::from(self.max_auto_mb.clamp(1, 512)) * 1024 * 1024
    }

    /// Maximum simultaneous downloads, clamped to `1..=8`.
    pub fn effective_max_concurrent(&self) -> usize {
        usize::from(self.max_concurrent.clamp(1, 8))
    }

    /// Effective download policy configured for `chat`.
    pub fn policy_for(&self, chat: &str) -> ChatDownloadPolicy {
        self.chat_overrides
            .get(chat)
            .copied()
            .unwrap_or(ChatDownloadPolicy::Inherit)
    }

    /// Whether an attachment of `kind` and `size` bytes in `chat` may auto-download
    /// given the account's master `global_auto` toggle.
    pub fn allows_auto(
        &self,
        global_auto: bool,
        chat: &str,
        kind: DownloadMediaKind,
        size: u64,
    ) -> bool {
        if self.paused {
            return false;
        }
        if size > self.max_auto_bytes() {
            return false;
        }
        match self.policy_for(chat) {
            ChatDownloadPolicy::ManualOnly => false,
            ChatDownloadPolicy::AlwaysAuto => true,
            ChatDownloadPolicy::WifiLight => matches!(
                kind,
                DownloadMediaKind::Photo | DownloadMediaKind::Audio | DownloadMediaKind::Sticker
            ),
            ChatDownloadPolicy::Inherit => {
                // Stickers auto-download by default even when global auto-download
                // is off, while remaining toggleable via `auto_stickers`.
                if matches!(kind, DownloadMediaKind::Sticker) {
                    return self.auto_stickers;
                }
                if !global_auto {
                    return false;
                }
                match kind {
                    DownloadMediaKind::Photo => self.auto_photos,
                    DownloadMediaKind::Audio => self.auto_audio,
                    DownloadMediaKind::Video => self.auto_videos,
                    DownloadMediaKind::Document => self.auto_documents,
                    DownloadMediaKind::Sticker => self.auto_stickers,
                }
            }
        }
    }
}

/// Snapshot of an active or queued attachment download reported by the worker (module 42).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadItemSnapshot {
    pub chat: ChatId,
    pub message: String,
    pub card: Option<usize>,
    pub name: String,
    pub size: u64,
    pub percent: u8,
    pub manual: bool,
    pub queued: bool,
}

/// Per-contact or per-group privacy overrides (modules 9 & 10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatPrivacyOverride {
    /// Suppress read/played receipts (blue ticks) for this chat.
    pub hide_blue_ticks: bool,
    /// Suppress active delivery receipts (second tick) for this chat.
    pub hide_second_tick: bool,
    /// Suppress typing and recording indicators in this chat.
    pub hide_typing_recording: bool,
    /// Suppress status view receipts for this contact's statuses.
    pub hide_status_view: bool,
    /// Override global View-Once preservation (`None` inherits the global setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_view_once: Option<bool>,
    /// Per-chat Ghost Mode: hides blue ticks, typing/recording, status views, and skips auto-replies.
    pub ghost_mode: bool,
}

impl ChatPrivacyOverride {
    pub const fn is_default(self) -> bool {
        !self.hide_blue_ticks
            && !self.hide_second_tick
            && !self.hide_typing_recording
            && !self.hide_status_view
            && self.hide_view_once.is_none()
            && !self.ghost_mode
    }

    /// Merges two overrides (for example when a `@lid` key canonicalizes onto an existing PN key),
    /// preserving any enabled privacy protection from either side.
    pub const fn merge(self, other: Self) -> Self {
        Self {
            hide_blue_ticks: self.hide_blue_ticks || other.hide_blue_ticks,
            hide_second_tick: self.hide_second_tick || other.hide_second_tick,
            hide_typing_recording: self.hide_typing_recording || other.hide_typing_recording,
            hide_status_view: self.hide_status_view || other.hide_status_view,
            hide_view_once: match (self.hide_view_once, other.hide_view_once) {
                (Some(a), Some(b)) => Some(a || b),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            },
            ghost_mode: self.ghost_mode || other.ghost_mode,
        }
    }
}

/// Action applied when a blocked caller places an incoming call (module 11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallBlockAction {
    /// Actively decline the call with a `<reject>` stanza and log a declined call.
    #[default]
    Reject,
    /// Silently suppress the offer locally without ringing or notifying.
    Silence,
}

impl CallBlockAction {
    pub const ALL: [Self; 2] = [Self::Reject, Self::Silence];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reject => "Reject call",
            Self::Silence => "Silence (ignore)",
        }
    }
}

/// Role filter for the group members list in the info panel (module 69).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupMemberFilter {
    #[default]
    All,
    Admins,
    Members,
}

/// Archive metadata key storing this account's pre-Ghost server privacy snapshot.
pub const GHOST_SAVED_PRIVACY_META_KEY: &str = "gb_ghost_saved_privacy";

/// Wire-level privacy snapshot saved per account in its SQLite `archive` metadata
/// before Ghost Mode applies account-wide privacy on WhatsApp's server.
///
/// `None` means a category was absent, protected (`ContactBlacklist` on `last`,
/// which must never be overwritten), or already restored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhostSavedPrivacy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub online: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_receipts: Option<String>,
}

fn ghost_privacy_value_to_wire(
    category: &whatsapp_rust::wacore::iq::privacy::PrivacyCategory,
    value: &whatsapp_rust::wacore::iq::privacy::PrivacyValue,
) -> Option<String> {
    use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
    match (category, value) {
        (PrivacyCategory::Last, PrivacyValue::All) => Some("all".into()),
        (PrivacyCategory::Last, PrivacyValue::Contacts) => Some("contacts".into()),
        (PrivacyCategory::Last, PrivacyValue::None) => Some("none".into()),
        // CRITICAL: never capture or overwrite a ContactBlacklist ("My contacts except...")
        // because writing `last=none` would destroy the user's server exclusion list.
        (PrivacyCategory::Last, PrivacyValue::ContactBlacklist) => None,
        (PrivacyCategory::Online, PrivacyValue::All) => Some("all".into()),
        (PrivacyCategory::Online, PrivacyValue::MatchLastSeen) => Some("match_last_seen".into()),
        (PrivacyCategory::ReadReceipts, PrivacyValue::All) => Some("all".into()),
        (PrivacyCategory::ReadReceipts, PrivacyValue::None) => Some("none".into()),
        _ => None,
    }
}

fn ghost_privacy_value_from_wire(
    category: &whatsapp_rust::wacore::iq::privacy::PrivacyCategory,
    raw: &str,
) -> Option<whatsapp_rust::wacore::iq::privacy::PrivacyValue> {
    use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
    match (category, raw) {
        (PrivacyCategory::Last, "all") => Some(PrivacyValue::All),
        (PrivacyCategory::Last, "contacts") => Some(PrivacyValue::Contacts),
        (PrivacyCategory::Last, "none") => Some(PrivacyValue::None),
        (PrivacyCategory::Online, "all") => Some(PrivacyValue::All),
        (PrivacyCategory::Online, "match_last_seen") => Some(PrivacyValue::MatchLastSeen),
        (PrivacyCategory::ReadReceipts, "all") => Some(PrivacyValue::All),
        (PrivacyCategory::ReadReceipts, "none") => Some(PrivacyValue::None),
        _ => None,
    }
}

impl GhostSavedPrivacy {
    /// Captures the account's current `Last`, `Online`, and `ReadReceipts` values
    /// before Ghost Mode overwrites them. If `Last` is `ContactBlacklist`, records
    /// `last: None` so the exclusion list is preserved untouched.
    pub fn from_response(
        response: &whatsapp_rust::wacore::iq::privacy::PrivacySettingsResponse,
    ) -> Self {
        use whatsapp_rust::wacore::iq::privacy::PrivacyCategory;
        Self {
            last: response
                .get_value(&PrivacyCategory::Last)
                .and_then(|v| ghost_privacy_value_to_wire(&PrivacyCategory::Last, v)),
            online: response
                .get_value(&PrivacyCategory::Online)
                .and_then(|v| ghost_privacy_value_to_wire(&PrivacyCategory::Online, v)),
            read_receipts: response
                .get_value(&PrivacyCategory::ReadReceipts)
                .and_then(|v| ghost_privacy_value_to_wire(&PrivacyCategory::ReadReceipts, v)),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_none() && self.online.is_none() && self.read_receipts.is_none()
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        serde_json::from_str(trimmed).ok()
    }

    /// Fills any `None` fields from `fresh` without overwriting existing `Some(...)`
    /// values. Returns `true` if any field changed.
    ///
    /// Because `from_response` leaves `last: None` for `PrivacyValue::ContactBlacklist`,
    /// merging a fresh server response never captures or overwrites a contact blacklist.
    pub fn merge_missing(&mut self, fresh: &Self) -> bool {
        let mut changed = false;
        if self.last.is_none() && fresh.last.is_some() {
            self.last = fresh.last.clone();
            changed = true;
        }
        if self.online.is_none() && fresh.online.is_some() {
            self.online = fresh.online.clone();
            changed = true;
        }
        if self.read_receipts.is_none() && fresh.read_receipts.is_some() {
            self.read_receipts = fresh.read_receipts.clone();
            changed = true;
        }
        changed
    }

    /// Computes the privacy `set` operations required to enforce Ghost Mode on the server.
    ///
    /// Only writes categories that have a saved pre-Ghost value in `self` (so no
    /// server setting is overwritten without a saved restore value), and never
    /// overwrites `Last` when the current server value is `ContactBlacklist`.
    pub fn apply_ops(
        &self,
        current: &whatsapp_rust::wacore::iq::privacy::PrivacySettingsResponse,
    ) -> Vec<(
        whatsapp_rust::wacore::iq::privacy::PrivacyCategory,
        whatsapp_rust::wacore::iq::privacy::PrivacyValue,
    )> {
        use whatsapp_rust::wacore::iq::privacy::{PrivacyCategory, PrivacyValue};
        let mut ops = Vec::with_capacity(3);
        let current_last = current.get_value(&PrivacyCategory::Last);
        if self.last.is_some()
            && !matches!(
                current_last,
                Some(PrivacyValue::ContactBlacklist | PrivacyValue::None)
            )
        {
            ops.push((PrivacyCategory::Last, PrivacyValue::None));
        }
        if self.online.is_some()
            && !matches!(
                current.get_value(&PrivacyCategory::Online),
                Some(PrivacyValue::MatchLastSeen)
            )
        {
            ops.push((PrivacyCategory::Online, PrivacyValue::MatchLastSeen));
        }
        if self.read_receipts.is_some()
            && !matches!(
                current.get_value(&PrivacyCategory::ReadReceipts),
                Some(PrivacyValue::None)
            )
        {
            ops.push((PrivacyCategory::ReadReceipts, PrivacyValue::None));
        }
        ops
    }

    /// Computes the privacy `set` operations needed to restore every saved category.
    pub fn restore_ops(
        &self,
    ) -> Vec<(
        whatsapp_rust::wacore::iq::privacy::PrivacyCategory,
        whatsapp_rust::wacore::iq::privacy::PrivacyValue,
    )> {
        use whatsapp_rust::wacore::iq::privacy::PrivacyCategory;
        let mut ops = Vec::with_capacity(3);
        if let Some(raw) = self.last.as_deref()
            && let Some(val) = ghost_privacy_value_from_wire(&PrivacyCategory::Last, raw)
        {
            ops.push((PrivacyCategory::Last, val));
        }
        if let Some(raw) = self.online.as_deref()
            && let Some(val) = ghost_privacy_value_from_wire(&PrivacyCategory::Online, raw)
        {
            ops.push((PrivacyCategory::Online, val));
        }
        if let Some(raw) = self.read_receipts.as_deref()
            && let Some(val) = ghost_privacy_value_from_wire(&PrivacyCategory::ReadReceipts, raw)
        {
            ops.push((PrivacyCategory::ReadReceipts, val));
        }
        ops
    }

    /// Removes categories whose restoration IQ succeeded, leaving any failed fields
    /// queued for retry on the next reconnect.
    pub fn clear_restored(
        &mut self,
        restored: &[whatsapp_rust::wacore::iq::privacy::PrivacyCategory],
    ) {
        use whatsapp_rust::wacore::iq::privacy::PrivacyCategory;
        for category in restored {
            match category {
                PrivacyCategory::Last => self.last = None,
                PrivacyCategory::Online => self.online = None,
                PrivacyCategory::ReadReceipts => self.read_receipts = None,
                _ => {}
            }
        }
    }
}

/// Backend-side GB flags forwarded to the WhatsApp worker via `Command::SetGbConfig`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GbWorkerConfig {
    pub freeze_last_seen: bool,
    pub hide_second_tick: bool,
    pub ghost_mode: bool,
    /// Sync account-wide WhatsApp server privacy (`last`, `online`, `readreceipts`) while Ghost Mode is active.
    pub ghost_sync_account_privacy: bool,
    pub read_receipts_on_reply: bool,
    pub anti_delete_messages: bool,
    pub anti_delete_status: bool,
    pub anonymous_status_view: bool,
    pub send_images_hd: bool,
    /// Preserve and decrypt View-Once media locally when media keys arrive.
    pub preserve_view_once: bool,
    /// Pair fresh sessions with a mobile-compatible ClientProfile and DeviceProps for live View-Once keys.
    pub view_once_android_pairing: bool,
    /// Kept in sync with `view_once_pairing_profile == ViewOncePairingProfile::Business`.
    pub view_once_android_business: bool,
    /// Selected companion pairing profile when `view_once_android_pairing` is enabled.
    pub view_once_pairing_profile: ViewOncePairingProfile,
    /// Per-contact and per-group privacy overrides (modules 9 & 10).
    pub chat_privacy: BTreeMap<ChatId, ChatPrivacyOverride>,
    /// Per-contact call block rules (module 11).
    pub blocked_callers: BTreeMap<ChatId, CallBlockAction>,
    /// Automatically reject incoming calls from numbers not in the address book (module 11).
    pub block_unknown_callers: bool,
    /// Keep WhatsApp availability online via periodic heartbeats (module 13).
    pub always_online: bool,
    /// Internal Do Not Disturb mode: pauses WhatsApp connection and silences notifications.
    pub dnd_mode: bool,
    /// Strip forwarded tag when forwarding messages (module 20).
    pub strip_forward_tag: bool,
    /// Re-encode forwarded audio messages as freshly recorded voice notes by default (module 20b).
    pub forward_audio_as_voice: bool,
    /// Active voice-changer effect for outgoing voice notes (module 22).
    pub voice_changer: crate::voice::VoiceEffect,
    /// Handling strategy for large or non-MP4 outgoing videos (module 36).
    pub video_send_mode: VideoSendMode,
    /// Inline video size cap in MiB (`16..=100`, default `64`) (module 36).
    pub max_inline_video_mb: u32,
    /// Chats whose downloaded media stays inside the private app cache (module 41).
    pub private_media_chats: HashSet<ChatId>,
    /// Master per-account auto-download toggle synced to the worker for background/tray downloads.
    pub auto_download: bool,
    /// Advanced automatic and concurrent attachment download rules (module 42).
    pub download_rules: DownloadRules,
    /// Publish outgoing Status images/videos in high quality (module 31).
    pub status_hd_quality: bool,
    /// Segment length in seconds (`30` or `60`) when splitting long Status videos (module 30).
    pub status_video_segment_secs: u32,
}

impl Default for GbWorkerConfig {
    fn default() -> Self {
        Self {
            freeze_last_seen: false,
            hide_second_tick: false,
            ghost_mode: false,
            ghost_sync_account_privacy: true,
            read_receipts_on_reply: false,
            anti_delete_messages: false,
            anti_delete_status: false,
            anonymous_status_view: false,
            send_images_hd: false,
            preserve_view_once: false,
            view_once_android_pairing: false,
            view_once_android_business: false,
            view_once_pairing_profile: ViewOncePairingProfile::default(),
            chat_privacy: BTreeMap::new(),
            blocked_callers: BTreeMap::new(),
            block_unknown_callers: false,
            always_online: false,
            dnd_mode: false,
            strip_forward_tag: false,
            forward_audio_as_voice: false,
            voice_changer: crate::voice::VoiceEffect::default(),
            video_send_mode: VideoSendMode::default(),
            max_inline_video_mb: 64,
            private_media_chats: HashSet::new(),
            auto_download: false,
            download_rules: DownloadRules::default(),
            status_hd_quality: true,
            status_video_segment_secs: 30,
        }
    }
}

impl GbWorkerConfig {
    /// Returns the effective merged privacy flags for `chat` (combining global
    /// settings with any per-chat `chat_privacy` override).
    pub fn effective_privacy(&self, chat: &str) -> ChatPrivacyOverride {
        let ov = self.chat_privacy.get(chat).copied().unwrap_or_default();
        let ghost = self.ghost_mode || ov.ghost_mode;
        ChatPrivacyOverride {
            hide_blue_ticks: ghost
                || self.hide_second_tick
                || ov.hide_blue_ticks
                || ov.hide_second_tick,
            hide_second_tick: ghost || self.hide_second_tick || ov.hide_second_tick,
            hide_typing_recording: ghost || ov.hide_typing_recording,
            hide_status_view: ghost || self.anonymous_status_view || ov.hide_status_view,
            hide_view_once: Some(self.preserve_view_once_for(chat)),
            ghost_mode: ghost,
        }
    }

    /// Whether read/played receipts (blue ticks) are suppressed for `chat`.
    pub fn hide_blue_ticks_for(&self, chat: &str) -> bool {
        let ov = self.chat_privacy.get(chat).copied().unwrap_or_default();
        self.ghost_mode
            || self.hide_second_tick
            || ov.ghost_mode
            || ov.hide_blue_ticks
            || ov.hide_second_tick
    }

    /// Whether active delivery receipts (second tick) are suppressed for `chat`.
    pub fn hide_second_tick_for(&self, chat: &str) -> bool {
        let ov = self.chat_privacy.get(chat).copied().unwrap_or_default();
        self.ghost_mode || self.hide_second_tick || ov.ghost_mode || ov.hide_second_tick
    }

    /// Whether any global or per-chat setting requires passive delivery receipts.
    pub fn any_hide_second_tick(&self) -> bool {
        self.ghost_mode
            || self.hide_second_tick
            || self
                .chat_privacy
                .values()
                .any(|ov| ov.hide_second_tick || ov.ghost_mode)
    }

    /// Whether typing and recording chat-state indicators are suppressed for `chat`.
    pub fn hide_typing_for(&self, chat: &str) -> bool {
        let ov = self.chat_privacy.get(chat).copied().unwrap_or_default();
        self.ghost_mode || ov.ghost_mode || ov.hide_typing_recording
    }

    /// Whether status view receipts are suppressed for `sender`.
    pub fn hide_status_view_for(&self, sender: &str) -> bool {
        let ov = self.chat_privacy.get(sender).copied().unwrap_or_default();
        self.ghost_mode || self.anonymous_status_view || ov.ghost_mode || ov.hide_status_view
    }

    /// Whether incoming View-Once media in `chat` should be preserved locally.
    pub fn preserve_view_once_for(&self, chat: &str) -> bool {
        let ov = self.chat_privacy.get(chat).copied().unwrap_or_default();
        match ov.hide_view_once {
            Some(explicit) => explicit,
            None => self.preserve_view_once || ov.ghost_mode,
        }
    }

    /// Returns the incoming call blocking action for `chat`, if any.
    pub fn call_block_for(&self, chat: &str, is_known_contact: bool) -> Option<CallBlockAction> {
        if let Some(&action) = self.blocked_callers.get(chat) {
            return Some(action);
        }
        if self.block_unknown_callers && !is_known_contact {
            return Some(CallBlockAction::Reject);
        }
        None
    }

    /// Whether Always Online mode is actively allowed (passive presence and DND take precedence).
    pub fn effective_always_online(&self) -> bool {
        self.always_online
            && !self.ghost_mode
            && !self.freeze_last_seen
            && !self.hide_second_tick
            && !self.dnd_mode
    }
}

/// Persistent GBWhatsApp-inspired settings stored under `settings.json -> "gb"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GbSettings {
    // --- Privacidade e discrição ---
    /// 1. Freeze last seen / online presence.
    pub freeze_last_seen: bool,
    /// 2. Hide second delivery tick: keep passive `inactive` delivery receipts and block read/played receipts.
    pub hide_second_tick: bool,
    /// 3. Send read receipts only after replying in a chat.
    pub read_receipts_on_reply: bool,
    /// 4. Ghost mode: freeze last seen, hide typing/recording, block read/status receipts.
    pub ghost_mode: bool,
    /// 4b. Sync server-side account privacy (`last`, `online`, `readreceipts`) while Ghost Mode is active.
    #[serde(default = "default_true")]
    pub ghost_sync_account_privacy: bool,
    /// 5. Anti-delete messages: preserve content when a sender revokes a message.
    pub anti_delete_messages: bool,
    /// 6. Anti-delete status: keep captured status updates even if revoked by sender.
    pub anti_delete_status: bool,
    /// 7. View status anonymously without sending read receipts.
    pub anonymous_status_view: bool,
    /// 8. Privacy blur mode: hide selected chat list details until hovered.
    pub privacy_blur_mode: bool,
    /// Hide contact and group names when privacy blur mode is active.
    #[serde(default = "default_true")]
    pub privacy_blur_names: bool,
    /// Hide contact and group avatars when privacy blur mode is active.
    #[serde(default = "default_true")]
    pub privacy_blur_avatars: bool,
    /// Hide message previews when privacy blur mode is active.
    #[serde(default = "default_true")]
    pub privacy_blur_previews: bool,
    /// 8b. Also obscure open conversation bubbles while privacy blur is active.
    pub privacy_blur_messages: bool,
    /// View-Once preservation: decrypt and store incoming view-once media locally when media keys arrive.
    pub preserve_view_once: bool,
    /// View-Once mask: require clicking a preserved view-once card before revealing its preview inline.
    pub view_once_reveal_on_click: bool,
    /// View-Once pairing compatibility: register fresh sessions with a mobile-compatible profile.
    pub view_once_android_pairing: bool,
    /// Legacy WhatsApp Business flag; kept synced with `view_once_pairing_profile` for backward compatibility.
    pub view_once_android_business: bool,
    /// Selected View-Once pairing profile. When absent in legacy `settings.json`, resolves to
    /// `Business` if `view_once_android_business` is true, else `AndroidBaileys`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_once_pairing_profile: Option<ViewOncePairingProfile>,

    // --- Mensagens e produtividade (11-20) ---
    /// 11. Scheduled messages queued for automatic dispatch (persisted encrypted).
    #[serde(default, skip_serializing)]
    pub scheduled_messages: Vec<ScheduledMessage>,
    /// 12. Master switch for keyword/schedule auto-replies.
    pub auto_reply_enabled: bool,
    /// 12b. Configured auto-reply rules (persisted encrypted).
    #[serde(default, skip_serializing)]
    pub auto_reply_rules: Vec<AutoReplyRule>,
    /// 15. Quick reply `/shortcut` templates (persisted encrypted).
    #[serde(default, skip_serializing)]
    pub quick_replies: Vec<QuickReply>,
    /// 16. Show "Translate" action in message menu and display inline translations.
    pub translator_enabled: bool,
    /// 16b. Target ISO language code for inline translation (e.g. `"pt"`, `"en"`, `"es"`).
    pub translator_target_lang: String,
    /// 17a. Ask confirmation before sending a sticker.
    pub confirm_before_send_sticker: bool,
    /// 17b. Ask confirmation before sending a voice recording.
    pub confirm_before_send_voice: bool,
    /// 18a. Hide voice and video call buttons from the chat header/menu.
    pub hide_call_buttons: bool,
    /// 18b. Ask confirmation before starting any voice or video call.
    pub confirm_before_call: bool,
    /// 20. Pending message reminders (persisted encrypted).
    #[serde(default, skip_serializing)]
    pub reminders: Vec<MessageReminder>,

    // --- Mídia e áudio (21-25) ---
    /// 23. Cycle through all custom voice speeds (1x, 1.25x, 1.5x, 1.75x, 2x, 2.5x).
    pub cycle_all_voice_speeds: bool,
    /// 25. Send outgoing images in high quality (HD) by default.
    pub send_images_hd: bool,

    // --- Interface e organização (26-30) ---
    /// 26. Show GB-style top tabs (Conversas, Não lidas, Grupos, Favoritos) in chat list.
    pub classic_chat_tabs: bool,
    /// Group WhatsApp Community subgroups under clickable parent Community cards (mobile-style).
    #[serde(default)]
    pub community_grouping: bool,
    /// 27a. Allow pinning more than 3 chats locally at the top of the list.
    pub unlimited_local_pins: bool,
    /// 27b. Chat IDs pinned locally beyond WhatsApp's 3-pin limit.
    pub local_pinned_chats: Vec<ChatId>,
    /// 28. Contact JIDs that trigger a desktop notification when coming online.
    pub notify_online_contacts: Vec<ChatId>,
    /// 29a. Custom message bubble corner radius in points (`0.0` = theme default).
    pub bubble_corner_radius: f32,
    /// 29b. Message text font scale multiplier (`0.8..=1.5`, default `1.0`).
    pub message_font_scale: f32,
    /// 29c. Render message bodies in a monospace font.
    pub monospace_messages: bool,
    /// 30. Per-chat wallpaper overrides (colour or image path).
    pub chat_wallpapers: BTreeMap<ChatId, ChatWallpaper>,

    // --- Encaminhamento, voz, navegador e mídia avançada ---
    /// 20. Strip the "Forwarded" tag when forwarding messages.
    pub strip_forward_tag: bool,
    /// 20b. Re-encode forwarded audio as freshly recorded voice notes by default.
    pub forward_audio_as_voice: bool,
    /// 22. Active voice-changer preset applied to outgoing voice recordings.
    pub voice_changer: crate::voice::VoiceEffect,
    /// 26. Open HTTP/HTTPS links inside the built-in reader browser instead of externally.
    pub integrated_browser: bool,
    /// 36. Handling mode for large or non-MP4 outgoing videos.
    pub video_send_mode: VideoSendMode,
    /// 36b. Inline video size ceiling in MiB (`16..=100`, default `64`).
    #[serde(default = "default_max_inline_video_mb")]
    pub max_inline_video_mb: u32,
    /// 38. Maximum number of attachments staged in one batch (default `90`).
    #[serde(default = "default_max_batch_attachments")]
    pub max_batch_attachments: usize,
    /// 41. Per-chat media visibility and external-save privacy controls.
    pub chat_media_visibility: BTreeMap<ChatId, ChatMediaVisibility>,
    /// 42. Advanced automatic and concurrent attachment download rules.
    pub download_rules: DownloadRules,

    // --- Status, privacidade granular, chamadas, notificações, emojis e DND ---
    /// 31. Upload outgoing Status images and videos in high quality (HD).
    #[serde(default = "default_true")]
    pub status_hd_quality: bool,
    /// 30. Target clip length in seconds (`30` or `60`) when auto-splitting long Status videos.
    #[serde(default = "default_status_video_segment_secs")]
    pub status_video_segment_secs: u32,
    /// 32. Notify when contacts publish a new Status update.
    pub notify_new_status: bool,
    /// 32b. Specific contacts watched for new Status notifications (empty = all contacts).
    pub notify_status_contacts: Vec<ChatId>,
    /// 32c. Contacts whose Status updates are muted (per-account keys `<account_id>::<jid>`).
    #[serde(default)]
    pub muted_status_contacts: Vec<ChatId>,
    /// 9 & 10. Per-contact and per-group privacy overrides.
    pub chat_privacy: BTreeMap<ChatId, ChatPrivacyOverride>,
    /// 11. Per-contact incoming call block rules (Reject or Silence).
    pub blocked_callers: BTreeMap<ChatId, CallBlockAction>,
    /// 11b. Automatically reject incoming calls from unknown callers.
    pub block_unknown_callers: bool,
    /// 13. Always Online mode: keep presence available while connected.
    pub always_online: bool,
    /// 61a. Hide sender/chat name and avatar in desktop notifications.
    pub notify_hide_sender: bool,
    /// 61b. Hide message body preview in desktop notifications.
    pub notify_hide_preview: bool,
    /// 61c. Hide caller name in incoming call notifications.
    pub notify_hide_caller: bool,
    /// 47. Runtime-switchable emoji rendering style.
    pub emoji_style: crate::emoji::EmojiStyle,
    /// 47b. Custom directory for `EmojiStyle::CustomDir` PNG/SVG overrides.
    pub emoji_custom_dir: Option<PathBuf>,
    /// DND. Internal Do Not Disturb mode (pauses WhatsApp connection and silences alerts).
    pub dnd_mode: bool,
    /// Encrypted JSON blob holding scheduled messages, reminders, auto-reply rules, and quick replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_content: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct GbSensitiveContent {
    scheduled_messages: Vec<ScheduledMessage>,
    auto_reply_rules: Vec<AutoReplyRule>,
    quick_replies: Vec<QuickReply>,
    reminders: Vec<MessageReminder>,
}

impl Default for GbSettings {
    fn default() -> Self {
        Self {
            freeze_last_seen: false,
            hide_second_tick: false,
            read_receipts_on_reply: false,
            ghost_mode: false,
            ghost_sync_account_privacy: true,
            anti_delete_messages: false,
            anti_delete_status: true,
            anonymous_status_view: true,
            privacy_blur_mode: false,
            privacy_blur_names: true,
            privacy_blur_avatars: true,
            privacy_blur_previews: true,
            privacy_blur_messages: false,
            preserve_view_once: true,
            view_once_reveal_on_click: true,
            view_once_android_pairing: false,
            view_once_android_business: false,
            view_once_pairing_profile: None,
            scheduled_messages: Vec::new(),
            auto_reply_enabled: false,
            auto_reply_rules: Vec::new(),
            quick_replies: vec![
                QuickReply {
                    shortcut: "/hi".into(),
                    text: "Hello! I'll reply soon.".into(),
                },
                QuickReply {
                    shortcut: "/busy".into(),
                    text: "I'm busy right now, I'll get back to you as soon as I can.".into(),
                },
            ],
            translator_enabled: true,
            translator_target_lang: "pt".into(),
            confirm_before_send_sticker: false,
            confirm_before_send_voice: false,
            hide_call_buttons: false,
            confirm_before_call: false,
            reminders: Vec::new(),
            cycle_all_voice_speeds: true,
            send_images_hd: true,
            classic_chat_tabs: false,
            community_grouping: false,
            unlimited_local_pins: true,
            local_pinned_chats: Vec::new(),
            notify_online_contacts: Vec::new(),
            bubble_corner_radius: 0.0,
            message_font_scale: 1.0,
            monospace_messages: false,
            chat_wallpapers: BTreeMap::new(),
            strip_forward_tag: false,
            forward_audio_as_voice: false,
            voice_changer: crate::voice::VoiceEffect::default(),
            integrated_browser: false,
            video_send_mode: VideoSendMode::default(),
            max_inline_video_mb: 64,
            max_batch_attachments: crate::model::MAX_BATCH_ATTACHMENTS,
            chat_media_visibility: BTreeMap::new(),
            download_rules: DownloadRules::default(),
            status_hd_quality: true,
            status_video_segment_secs: 30,
            notify_new_status: false,
            notify_status_contacts: Vec::new(),
            muted_status_contacts: Vec::new(),
            chat_privacy: BTreeMap::new(),
            blocked_callers: BTreeMap::new(),
            block_unknown_callers: false,
            always_online: false,
            notify_hide_sender: false,
            notify_hide_preview: false,
            notify_hide_caller: false,
            emoji_style: crate::emoji::EmojiStyle::default(),
            emoji_custom_dir: None,
            dnd_mode: false,
            encrypted_content: None,
        }
    }
}

impl GbSettings {
    /// Encrypts scheduled messages, reminders, auto-reply rules, and quick replies
    /// with the OS keyring key for safe persistence in `settings.json`.
    pub fn seal_sensitive_content(&self) -> std::io::Result<String> {
        let payload = GbSensitiveContent {
            scheduled_messages: self.scheduled_messages.clone(),
            auto_reply_rules: self.auto_reply_rules.clone(),
            quick_replies: self.quick_replies.clone(),
            reminders: self.reminders.clone(),
        };
        let json = serde_json::to_string(&payload).map_err(std::io::Error::other)?;
        crate::archive::encrypt_sensitive_text(&json).map_err(std::io::Error::other)
    }

    /// Decrypts `encrypted_content` into the in-memory fields, preserving any legacy
    /// plaintext values when `encrypted_content` is absent.
    pub fn unseal_sensitive_content(&mut self) {
        let Some(blob) = self.encrypted_content.take() else {
            return;
        };
        match crate::archive::decrypt_sensitive_text(&blob)
            .and_then(|json| Ok(serde_json::from_str::<GbSensitiveContent>(&json)?))
        {
            Ok(content) => {
                self.scheduled_messages = content.scheduled_messages;
                self.auto_reply_rules = content.auto_reply_rules;
                self.quick_replies = content.quick_replies;
                self.reminders = content.reminders;
            }
            Err(error) => {
                log::warn!("Could not decrypt GB content from settings: {error:#}");
            }
        }
    }
    /// Resolves the active View-Once pairing profile, migrating legacy
    /// `view_once_android_business: true` configs when `view_once_pairing_profile` is absent.
    pub fn effective_view_once_pairing_profile(&self) -> ViewOncePairingProfile {
        match self.view_once_pairing_profile {
            Some(profile) => profile,
            None if self.view_once_android_business => ViewOncePairingProfile::Business,
            None => ViewOncePairingProfile::default(),
        }
    }

    /// Updates the View-Once pairing profile and keeps the legacy business flag in sync.
    pub fn set_view_once_pairing_profile(&mut self, profile: ViewOncePairingProfile) {
        self.view_once_pairing_profile = Some(profile);
        self.view_once_android_business = profile == ViewOncePairingProfile::Business;
    }

    /// Clamped inline video size ceiling in MiB (`16..=100`).
    pub fn effective_max_inline_video_mb(&self) -> u32 {
        self.max_inline_video_mb.clamp(16, 100)
    }

    /// Clamped Status video split segment length in seconds (`15..=60`).
    pub fn effective_status_segment_secs(&self) -> u32 {
        self.status_video_segment_secs.clamp(15, 60)
    }

    /// Account-namespaced key (`"<account_id>::<chat>"`) for per-account chat maps.
    pub fn account_chat_key(account: &AccountId, chat: &str) -> String {
        format!("{}::{chat}", account.as_str())
    }

    fn extract_account_chat<'a>(account: &AccountId, key: &'a str) -> Option<&'a str> {
        let prefix = format!("{}::", account.as_str());
        if let Some(chat) = key.strip_prefix(&prefix) {
            Some(chat)
        } else if account.as_str() == "1" && !key.contains("::") {
            Some(key)
        } else {
            None
        }
    }

    /// Returns per-chat wallpaper override scoped to `account`.
    /// Falls back to legacy unprefixed entries only for account `"1"`.
    pub fn chat_wallpaper(&self, account: &AccountId, chat: &str) -> Option<&ChatWallpaper> {
        let key = Self::account_chat_key(account, chat);
        self.chat_wallpapers.get(&key).or_else(|| {
            (account.as_str() == "1")
                .then(|| self.chat_wallpapers.get(chat))
                .flatten()
        })
    }

    /// Sets or updates per-chat wallpaper override scoped to `account`.
    pub fn set_chat_wallpaper(&mut self, account: &AccountId, chat: &str, wp: ChatWallpaper) {
        let key = Self::account_chat_key(account, chat);
        self.chat_wallpapers.insert(key, wp);
        if account.as_str() == "1" {
            self.chat_wallpapers.remove(chat);
        }
    }

    /// Updates only the image path of a per-chat wallpaper override scoped to `account`.
    pub fn set_chat_wallpaper_image(&mut self, account: &AccountId, chat: &str, image: PathBuf) {
        let existing_color = self.chat_wallpaper(account, chat).and_then(|wp| wp.color);
        self.set_chat_wallpaper(
            account,
            chat,
            ChatWallpaper {
                color: existing_color,
                image: Some(image),
            },
        );
    }

    /// Removes per-chat wallpaper override scoped to `account`.
    pub fn remove_chat_wallpaper(&mut self, account: &AccountId, chat: &str) {
        let key = Self::account_chat_key(account, chat);
        self.chat_wallpapers.remove(&key);
        if account.as_str() == "1" {
            self.chat_wallpapers.remove(chat);
        }
    }

    /// Number of chats with custom wallpaper overrides for `account`.
    pub fn chat_wallpapers_count_for_account(&self, account: &AccountId) -> usize {
        let mut seen = HashSet::new();
        for key in self.chat_wallpapers.keys() {
            if let Some(chat) = Self::extract_account_chat(account, key) {
                seen.insert(chat);
            }
        }
        seen.len()
    }

    /// Returns media visibility rules for `chat` scoped to `account`.
    /// Falls back to legacy unprefixed entries only for account `"1"`.
    pub fn media_visibility_for_account(
        &self,
        account: &AccountId,
        chat: &str,
    ) -> ChatMediaVisibility {
        let key = Self::account_chat_key(account, chat);
        self.chat_media_visibility
            .get(&key)
            .or_else(|| {
                (account.as_str() == "1")
                    .then(|| self.chat_media_visibility.get(chat))
                    .flatten()
            })
            .copied()
            .unwrap_or_default()
    }

    /// Updates media visibility rules for `chat` scoped to `account`.
    pub fn set_media_visibility_for_account(
        &mut self,
        account: &AccountId,
        chat: &str,
        vis: ChatMediaVisibility,
    ) {
        let key = Self::account_chat_key(account, chat);
        if vis.is_default() {
            self.chat_media_visibility.remove(&key);
        } else {
            self.chat_media_visibility.insert(key, vis);
        }
        if account.as_str() == "1" {
            self.chat_media_visibility.remove(chat);
        }
    }

    /// Set of chats whose downloaded files must remain in the private app cache for `account`.
    pub fn private_media_chats_for_account(&self, account: &AccountId) -> HashSet<ChatId> {
        let mut by_chat: HashMap<&str, ChatMediaVisibility> = HashMap::new();
        for (key, vis) in &self.chat_media_visibility {
            if let Some(chat) = Self::extract_account_chat(account, key) {
                if key.contains("::") {
                    by_chat.insert(chat, *vis);
                } else {
                    by_chat.entry(chat).or_insert(*vis);
                }
            }
        }
        by_chat
            .into_iter()
            .filter(|(_, vis)| vis.skip_external_save)
            .map(|(chat, _)| chat.to_owned())
            .collect()
    }

    /// Number of chats with non-default media visibility rules for `account`.
    pub fn media_visibility_count_for_account(&self, account: &AccountId) -> usize {
        let mut by_chat: HashMap<&str, ChatMediaVisibility> = HashMap::new();
        for (key, vis) in &self.chat_media_visibility {
            if let Some(chat) = Self::extract_account_chat(account, key) {
                if key.contains("::") {
                    by_chat.insert(chat, *vis);
                } else {
                    by_chat.entry(chat).or_insert(*vis);
                }
            }
        }
        by_chat.into_values().filter(|v| !v.is_default()).count()
    }

    /// Returns media visibility rules for `chat` (default account fallback helper).
    pub fn media_visibility_for(&self, chat: &str) -> ChatMediaVisibility {
        self.media_visibility_for_account(&AccountId("1".into()), chat)
    }

    /// Set of chats whose downloaded files must remain in the private app cache (default account fallback helper).
    pub fn private_media_chats(&self) -> HashSet<ChatId> {
        self.private_media_chats_for_account(&AccountId("1".into()))
    }

    /// Returns per-chat privacy overrides for `chat` (defaulting to all false/`None`).
    pub fn chat_privacy_for(&self, chat: &str) -> ChatPrivacyOverride {
        self.chat_privacy.get(chat).copied().unwrap_or_default()
    }

    /// Whether a new status published by `sender` should trigger a notification.
    pub fn should_notify_status(&self, sender: &str) -> bool {
        self.notify_new_status
            && (self.notify_status_contacts.is_empty()
                || self.notify_status_contacts.iter().any(|id| id == sender))
    }

    /// Returns whether `contact`'s Status updates are muted for `account`.
    pub fn is_status_muted(&self, account: &AccountId, contact: &str) -> bool {
        let key = Self::account_chat_key(account, contact);
        self.muted_status_contacts.iter().any(|entry| {
            entry == &key || (account.as_str() == "1" && !entry.contains("::") && entry == contact)
        })
    }

    /// Sets whether `contact`'s Status updates are muted for `account`.
    /// Returns `true` if the stored state changed.
    pub fn set_status_muted(
        &mut self,
        account: &AccountId,
        contact: &str,
        muted: bool,
    ) -> bool {
        let key = Self::account_chat_key(account, contact);
        let was_muted = self.is_status_muted(account, contact);
        if muted {
            if account.as_str() == "1" {
                self.muted_status_contacts.retain(|entry| entry != contact);
            }
            if !self.muted_status_contacts.iter().any(|entry| entry == &key) {
                self.muted_status_contacts.push(key);
            }
        } else {
            self.muted_status_contacts.retain(|entry| {
                entry != &key
                    && !(account.as_str() == "1" && !entry.contains("::") && entry == contact)
            });
        }
        was_muted != muted
    }

    /// Toggles `chat` in the per-contact new-status notification watch list.
    pub fn toggle_watch_status(&mut self, chat: &str) -> bool {
        if let Some(pos) = self.notify_status_contacts.iter().position(|id| id == chat) {
            self.notify_status_contacts.remove(pos);
            false
        } else {
            self.notify_status_contacts.push(chat.to_owned());
            true
        }
    }

    pub fn worker_config(&self) -> GbWorkerConfig {
        self.worker_config_for(&AccountId("1".into()))
    }

    pub fn worker_config_for(&self, account: &AccountId) -> GbWorkerConfig {
        let view_once_pairing_profile = self.effective_view_once_pairing_profile();
        GbWorkerConfig {
            freeze_last_seen: self.freeze_last_seen || self.ghost_mode,
            hide_second_tick: self.hide_second_tick || self.ghost_mode,
            ghost_mode: self.ghost_mode,
            ghost_sync_account_privacy: self.ghost_sync_account_privacy,
            read_receipts_on_reply: self.read_receipts_on_reply,
            anti_delete_messages: self.anti_delete_messages,
            anti_delete_status: self.anti_delete_status,
            anonymous_status_view: self.anonymous_status_view || self.ghost_mode,
            send_images_hd: self.send_images_hd,
            preserve_view_once: self.preserve_view_once,
            view_once_android_pairing: self.view_once_android_pairing,
            view_once_android_business: view_once_pairing_profile
                == ViewOncePairingProfile::Business,
            view_once_pairing_profile,
            chat_privacy: self.chat_privacy.clone(),
            blocked_callers: self.blocked_callers.clone(),
            block_unknown_callers: self.block_unknown_callers,
            always_online: self.always_online,
            dnd_mode: self.dnd_mode,
            strip_forward_tag: self.strip_forward_tag,
            forward_audio_as_voice: self.forward_audio_as_voice,
            voice_changer: self.voice_changer,
            video_send_mode: self.video_send_mode,
            max_inline_video_mb: self.effective_max_inline_video_mb(),
            private_media_chats: self.private_media_chats_for_account(account),
            auto_download: true,
            download_rules: self.download_rules.clone(),
            status_hd_quality: self.status_hd_quality,
            status_video_segment_secs: self.effective_status_segment_secs(),
        }
    }

    pub fn is_locally_pinned(&self, chat: &str) -> bool {
        self.unlimited_local_pins && self.local_pinned_chats.iter().any(|id| id == chat)
    }

    pub fn toggle_local_pin(&mut self, chat: &str) -> bool {
        if let Some(pos) = self.local_pinned_chats.iter().position(|id| id == chat) {
            self.local_pinned_chats.remove(pos);
            false
        } else {
            self.local_pinned_chats.push(chat.to_owned());
            true
        }
    }

    pub fn is_watching_online(&self, chat: &str) -> bool {
        self.notify_online_contacts.iter().any(|id| id == chat)
    }

    pub fn toggle_watch_online(&mut self, chat: &str) -> bool {
        if let Some(pos) = self.notify_online_contacts.iter().position(|id| id == chat) {
            self.notify_online_contacts.remove(pos);
            false
        } else {
            self.notify_online_contacts.push(chat.to_owned());
            true
        }
    }

    pub fn next_id(&self) -> u64 {
        let max_sched = self.scheduled_messages.iter().map(|m| m.id).max().unwrap_or(0);
        let max_rule = self.auto_reply_rules.iter().map(|r| r.id).max().unwrap_or(0);
        let max_rem = self.reminders.iter().map(|r| r.id).max().unwrap_or(0);
        max_sched.max(max_rule).max(max_rem).saturating_add(1)
    }
}

/// Ephemeral runtime state for GB features (never serialized directly into `settings.json`).
pub struct GbRuntimeState {
    /// Chats with deferred read receipts waiting for the user to send a reply (#3).
    pub pending_read_receipts: HashSet<ChatId>,
    /// Messages whose sender sent a REVOKE while `anti_delete_messages` was on (#5).
    pub revoked_preserved: HashSet<(ChatId, String)>,
    /// Preserved view-once messages revealed in the current session.
    pub revealed_view_once: HashSet<(ChatId, String)>,
    /// Hidden per-chat media messages revealed in the current session (module 41).
    pub revealed_hidden_media: HashSet<(ChatId, String)>,
    /// Integrated reader/browser runtime state (module 26).
    pub browser: crate::browser::BrowserState,
    /// Selective cleanup dialog filter and status (module 25).
    pub cleanup_filter: crate::archive::cleanup::SelectiveCleanFilter,
    pub cleanup_preview: Option<crate::archive::cleanup::SelectiveCleanupPreview>,
    pub cleanup_busy: bool,
    pub cleanup_status: Option<String>,
    /// Local backup/restore dialog form and status (module 75).
    pub backup_passphrase: String,
    pub backup_include_media: bool,
    pub backup_include_stickers: bool,
    pub backup_busy: bool,
    pub backup_status: Option<String>,
    /// Device history transfer dialog form and status (module 76).
    pub transfer_passphrase: String,
    pub transfer_include_media: bool,
    pub transfer_busy: bool,
    pub transfer_status: Option<String>,
    /// Status publisher form and progress (modules 30 & 31).
    pub status_publish_busy: bool,
    pub status_publish_progress: Option<(usize, usize)>,
    pub status_publish_caption: String,
    pub status_publish_hd: bool,
    pub status_publish_seg_secs: u32,
    pub status_publish_text: String,
    /// Active chat whose per-chat privacy dialog is open (modules 9 & 10).
    pub privacy_edit_chat: Option<ChatId>,
    /// Active and queued attachment downloads snapshot (module 42).
    pub active_downloads: Vec<DownloadItemSnapshot>,
    /// Voice-changer local preview state (module 22).
    pub voice_preview_samples: Option<Vec<f32>>,
    pub voice_preview_effect: crate::voice::VoiceEffect,
    pub voice_preview_busy: bool,
    /// Per-dispatch checkboxes bound inside `Dialog::Forward` (modules 20 & 20b).
    pub forward_strip_tag: bool,
    pub forward_audio_as_voice: bool,
    /// Advanced group member search/filter/selection & join requests (module 69).
    pub group_member_search: String,
    pub group_member_filter: GroupMemberFilter,
    pub group_member_selected: HashSet<ChatId>,
    pub group_join_requests: HashMap<ChatId, Vec<GroupJoinRequest>>,
    pub group_requests_loading: HashSet<ChatId>,
    pub show_invite_qr: bool,
    /// Search filter in `Dialog::GbCallBlocker` (module 11).
    pub call_blocker_search: String,
    /// Captured status updates (`status@broadcast`) newest first (#6, #7, #21).
    pub statuses: Vec<StatusEntry>,
    /// Inline translation results keyed by `(chat_id, message_id)` (#16).
    pub translations: HashMap<(ChatId, String), TranslationState>,
    /// Background translation results channel (#16).
    pub translation_tx: Option<std::sync::mpsc::Sender<TranslationResult>>,
    pub translation_rx: Option<std::sync::mpsc::Receiver<TranslationResult>>,
    /// Background disk / file-dialog results so the UI thread never blocks.
    pub bg_tx: Option<std::sync::mpsc::Sender<GbBgEvent>>,
    pub bg_rx: Option<std::sync::mpsc::Receiver<GbBgEvent>>,
    /// Per-chat cooldown timestamps (Unix secs) to prevent auto-reply loops (#12).
    pub auto_reply_cooldowns: HashMap<ChatId, i64>,
    /// Fired reminders currently shown as in-app alert banners (#20).
    pub active_reminders: Vec<MessageReminder>,
    /// Contacts last observed as online so notifications trigger only on transitions (#28).
    pub known_online: HashSet<ChatId>,
    /// Per-chat custom wallpaper image decoded off the UI thread (#30).
    pub chat_wallpaper: crate::wallpaper::CustomImage,
    /// Pending sticker path waiting for user confirmation (#17).
    pub pending_sticker_confirm: Option<PathBuf>,
    /// Pending voice recording samples waiting for user confirmation (#17).
    pub pending_voice_confirm: Option<(ChatId, Vec<f32>)>,
    /// Pending call waiting for user confirmation (#18): `(chat, is_video)`.
    pub pending_call_confirm: Option<(ChatId, bool)>,
    /// Draft state for Settings quick-send / scheduler / broadcast / rules forms.
    pub draft_phone: String,
    pub draft_phone_msg: String,
    pub draft_sched_chat: String,
    pub draft_sched_text: String,
    pub draft_sched_minutes: u32,
    pub draft_qr_shortcut: String,
    pub draft_qr_text: String,
    pub draft_ar_keyword: String,
    pub draft_ar_reply: String,
    pub draft_ar_start_hour: u8,
    pub draft_ar_end_hour: u8,
    pub draft_ar_groups: bool,
    pub draft_broadcast_text: String,
    pub draft_broadcast_search: String,
    pub draft_broadcast_targets: HashSet<ChatId>,
    pub status_selected: Option<String>,
    pub status_reply_draft: String,
    pub status_story_started: Option<std::time::Instant>,
    pub status_story_elapsed: f32,
    pub status_story_last_tick: Option<std::time::Instant>,
    pub status_story_paused: bool,
    pub status_show_composer: bool,
    pub status_audience_mode: StatusAudienceMode,
    pub status_audience_selected: HashSet<ChatId>,
    pub status_audience_search: String,
    /// Phone-synced Status privacy settings (`RegularHigh` `status_privacy`).
    pub synced_status_privacy: Option<SyncedStatusPrivacy>,
    /// True once the user modifies the Status audience locally before syncing to phone.
    pub status_audience_dirty: bool,
    /// Status ID waiting for on-demand media download before opening the Status Media Studio.
    pub pending_reshare_status_id: Option<String>,
    /// Currently drilled-into WhatsApp Community parent JID when mobile-style grouping is active.
    pub open_community: Option<ChatId>,
    pub status_video_started: Option<String>,
    pub status_video_failed: Option<String>,
    /// Whether the "Viewed by" viewer-list drawer is open on the Story Stage for an own status.
    pub status_viewers_open: bool,
    /// Whether a long text status is currently expanded into its scrollable view.
    pub status_text_expanded: bool,
    /// Whether the collapsible "Muted updates" section in the Status sidebar is expanded.
    pub status_muted_section_open: bool,
    /// Active Official-WhatsApp-style Status Creation Studio mode on the right stage.
    pub status_creator: StatusCreatorMode,
    /// Selected background color index in [`STATUS_TEXT_BACKGROUNDS`] for Text Status.
    pub status_text_bg_idx: usize,
    /// Selected font style for Text Status creation.
    pub status_text_font: StatusTextFont,
    /// Whether the floating Status Privacy audience picker is open inside the Status Studio.
    pub status_privacy_open: bool,
    /// Active non-destructive video edits per staged chat attachment id.
    pub video_edits: HashMap<u64, crate::backend::video_edit::VideoEditSpec>,
    /// Original video path and applied spec for re-editing a staged video attachment.
    pub video_origins: HashMap<u64, (PathBuf, crate::backend::video_edit::VideoEditSpec)>,
    /// Staged video attachment ids currently being rendered by FFmpeg in the background.
    pub video_edit_busy: HashSet<u64>,
    /// Last tick second for scheduled messages / reminders.
    pub last_tick_sec: i64,
    /// Last Unix second when expired (>24h) statuses were pruned.
    pub last_status_prune_sec: i64,
}

/// Active mode of the right-hand Status Creation Studio.
#[derive(Clone, Debug, Default)]
pub enum StatusCreatorMode {
    #[default]
    Closed,
    Text,
    Media(Box<StatusMediaDraft>),
}

/// A staged photo or video being edited inside the Status Creation Studio before publishing.
#[derive(Clone, Debug)]
pub enum StatusMediaDraft {
    Photo {
        path: PathBuf,
        edit: crate::model::PictureEdit,
    },
    Video {
        path: PathBuf,
        spec: crate::backend::video_edit::VideoEditSpec,
    },
}

impl Default for GbRuntimeState {
    fn default() -> Self {
        Self {
            pending_read_receipts: HashSet::new(),
            revoked_preserved: HashSet::new(),
            revealed_view_once: HashSet::new(),
            revealed_hidden_media: HashSet::new(),
            browser: crate::browser::BrowserState::default(),
            cleanup_filter: crate::archive::cleanup::SelectiveCleanFilter {
                exclude_starred: true,
                exclude_pinned: true,
                delete_media_files: true,
                ..Default::default()
            },
            cleanup_preview: None,
            cleanup_busy: false,
            cleanup_status: None,
            backup_passphrase: String::new(),
            backup_include_media: false,
            backup_include_stickers: true,
            backup_busy: false,
            backup_status: None,
            transfer_passphrase: String::new(),
            transfer_include_media: true,
            transfer_busy: false,
            transfer_status: None,
            status_publish_busy: false,
            status_publish_progress: None,
            status_publish_caption: String::new(),
            status_publish_hd: true,
            status_publish_seg_secs: 30,
            status_publish_text: String::new(),
            privacy_edit_chat: None,
            active_downloads: Vec::new(),
            voice_preview_samples: None,
            voice_preview_effect: crate::voice::VoiceEffect::default(),
            voice_preview_busy: false,
            forward_strip_tag: false,
            forward_audio_as_voice: false,
            group_member_search: String::new(),
            group_member_filter: GroupMemberFilter::default(),
            group_member_selected: HashSet::new(),
            group_join_requests: HashMap::new(),
            group_requests_loading: HashSet::new(),
            show_invite_qr: false,
            call_blocker_search: String::new(),
            statuses: Vec::new(),
            translations: HashMap::new(),
            translation_tx: None,
            translation_rx: None,
            bg_tx: None,
            bg_rx: None,
            auto_reply_cooldowns: HashMap::new(),
            active_reminders: Vec::new(),
            known_online: HashSet::new(),
            chat_wallpaper: Default::default(),
            pending_sticker_confirm: None,
            pending_voice_confirm: None,
            pending_call_confirm: None,
            draft_phone: String::new(),
            draft_phone_msg: String::new(),
            draft_sched_chat: String::new(),
            draft_sched_text: String::new(),
            draft_sched_minutes: 0,
            draft_qr_shortcut: String::new(),
            draft_qr_text: String::new(),
            draft_ar_keyword: String::new(),
            draft_ar_reply: String::new(),
            draft_ar_start_hour: 0,
            draft_ar_end_hour: 0,
            draft_ar_groups: false,
            draft_broadcast_text: String::new(),
            draft_broadcast_search: String::new(),
            draft_broadcast_targets: HashSet::new(),
            status_selected: None,
            status_reply_draft: String::new(),
            status_story_started: None,
            status_story_elapsed: 0.0,
            status_story_last_tick: None,
            status_story_paused: false,
            status_show_composer: false,
            status_audience_mode: StatusAudienceMode::Default,
            status_audience_selected: HashSet::new(),
            status_audience_search: String::new(),
            synced_status_privacy: None,
            status_audience_dirty: false,
            pending_reshare_status_id: None,
            open_community: None,
            status_video_started: None,
            status_video_failed: None,
            status_viewers_open: false,
            status_text_expanded: false,
            status_muted_section_open: false,
            status_creator: StatusCreatorMode::Closed,
            status_text_bg_idx: 0,
            status_text_font: StatusTextFont::Sans,
            status_privacy_open: false,
            video_edits: HashMap::new(),
            video_origins: HashMap::new(),
            video_edit_busy: HashSet::new(),
            last_tick_sec: 0,
            last_status_prune_sec: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslationState {
    Loading,
    Ready(String),
    Failed(String),
}

pub struct TranslationResult {
    pub chat: ChatId,
    pub message_id: String,
    pub result: Result<String, String>,
}

/// Completed background task delivered back to the UI thread without blocking it.
pub enum GbBgEvent {
    ToastOk(String),
    ToastErr(String),
    ChatMediaExported {
        chat: ChatId,
        copied: usize,
        missing: Vec<String>,
        folder: PathBuf,
    },
    ChatWallpaperPicked {
        chat: ChatId,
        path: PathBuf,
    },
    /// User picked a folder for `EmojiStyle::CustomDir` (module 47).
    EmojiDirPicked(PathBuf),
    /// User picked an image or video file to publish as a Status update (modules 30 & 31).
    StatusMediaPicked {
        path: PathBuf,
        hd: bool,
        segment_secs: u32,
        caption: String,
    },
    /// User picked an image or video file to stage inside the Status Creation Studio.
    StatusMediaDraftLoaded(StatusMediaDraft),
    /// Existing status media loaded into the Status Creation Studio for resharing with optional caption.
    StatusReshareDraftLoaded {
        draft: StatusMediaDraft,
        caption: Option<String>,
    },
    /// Background photo/video render completed for a Status Studio draft; ready to publish.
    StatusDraftReady {
        result: Result<PathBuf, String>,
        hd: bool,
        segment_secs: u32,
        caption: String,
        audience: StatusAudienceSpec,
    },
    /// Background video trim/mute/rotate render completed for a staged chat attachment.
    VideoEditReady {
        target: u64,
        original: PathBuf,
        spec: crate::backend::video_edit::VideoEditSpec,
        result: Result<PathBuf, String>,
    },
    /// User picked a destination `.zfbackup` file for local backup export (module 75).
    BackupExportTarget(PathBuf),
    /// User picked an existing `.zfbackup` file to restore (module 75).
    BackupImportSource(PathBuf),
    /// User picked a destination `.zftransfer` file for device transfer export (module 76).
    TransferExportTarget(PathBuf),
    /// User picked an existing `.zftransfer` file to merge import (module 76).
    TransferImportSource(PathBuf),
}

impl GbRuntimeState {
    pub fn ensure_translation_channel(&mut self) -> std::sync::mpsc::Sender<TranslationResult> {
        if let Some(tx) = &self.translation_tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.translation_tx = Some(tx.clone());
        self.translation_rx = Some(rx);
        tx
    }

    pub fn ensure_bg_channel(&mut self) -> std::sync::mpsc::Sender<GbBgEvent> {
        if let Some(tx) = &self.bg_tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.bg_tx = Some(tx.clone());
        self.bg_rx = Some(rx);
        tx
    }

    pub fn drain_bg_events(&mut self) -> Vec<GbBgEvent> {
        let Some(rx) = &self.bg_rx else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while let Ok(item) = rx.try_recv() {
            out.push(item);
        }
        out
    }

    pub fn poll_translations(&mut self) -> bool {
        let Some(rx) = &self.translation_rx else {
            return false;
        };
        let mut changed = false;
        while let Ok(item) = rx.try_recv() {
            let state = match item.result {
                Ok(text) => TranslationState::Ready(text),
                Err(err) => TranslationState::Failed(err),
            };
            self.translations.insert((item.chat, item.message_id), state);
            changed = true;
        }
        changed
    }

    /// Builds the audience specification chosen in the Status publisher.
    pub fn status_audience(&self) -> StatusAudienceSpec {
        let mut jids: Vec<ChatId> = self.status_audience_selected.iter().cloned().collect();
        jids.sort();
        StatusAudienceSpec {
            mode: self.status_audience_mode,
            jids,
        }
    }

    /// Removes captured statuses older than 24 hours (`STATUS_EXPIRY_SECS`).
    /// Returns `true` if at least one expired entry was removed.
    pub fn prune_expired_statuses(&mut self, now: i64) -> bool {
        let before = self.statuses.len();
        self.statuses.retain(|entry| {
            entry.timestamp <= 0 || now.saturating_sub(entry.timestamp) < STATUS_EXPIRY_SECS
        });
        let removed = self.statuses.len() != before;
        if removed
            && let Some(selected) = self.status_selected.as_deref()
            && !self.statuses.iter().any(|entry| entry.id == selected)
        {
            self.status_selected = None;
        }
        removed
    }

    /// Loads saved status updates from `path` (decrypting `"ZFENC1:"` blobs or migrating legacy
    /// plaintext JSON), discarding entries that already expired past 24 hours.
    pub fn load_statuses(&mut self, path: &Path) {
        if let Ok(raw) = std::fs::read_to_string(path) {
            let decoded = if crate::archive::is_encrypted_blob(&raw) {
                match crate::archive::decrypt_sensitive_text(&raw) {
                    Ok(plain) => plain,
                    Err(error) => {
                        log::warn!("Could not decrypt statuses.json: {error:#}");
                        return;
                    }
                }
            } else {
                raw
            };
            if let Ok(list) = serde_json::from_str::<Vec<StatusEntry>>(&decoded) {
                self.statuses = list;
                self.prune_expired_statuses(crate::util::now());
            }
        }
    }

    /// Serializes and encrypts active (<24h) captured status updates (capped to the 200 newest)
    /// so `App` can write them off the UI thread via `fastframe_file::Writer`.
    pub fn statuses_json(&mut self) -> Option<String> {
        self.prune_expired_statuses(crate::util::now());
        if self.statuses.len() > 200 {
            self.statuses.truncate(200);
        }
        let json = serde_json::to_string_pretty(&self.statuses).ok()?;
        match crate::archive::encrypt_sensitive_text(&json) {
            Ok(encrypted) => Some(encrypted),
            Err(error) => {
                log::warn!("Could not encrypt statuses.json: {error:#}");
                None
            }
        }
    }

    /// Inserts a newly captured status update or updates an existing entry's
    /// local media/caption metadata. Returns `true` only when `entry.id` is new.
    pub fn upsert_status(&mut self, entry: StatusEntry) -> bool {
        let now = crate::util::now();
        self.prune_expired_statuses(now);
        if entry.timestamp > 0 && now.saturating_sub(entry.timestamp) >= STATUS_EXPIRY_SECS {
            return false;
        }
        if let Some(existing) = self.statuses.iter_mut().find(|s| s.id == entry.id) {
            if entry.media_path.is_some() {
                existing.media_path = entry.media_path;
            }
            if entry.text.is_some() {
                existing.text = entry.text;
            }
            if entry.sender_name.is_some() {
                existing.sender_name = entry.sender_name;
            }
            if entry.liked {
                existing.liked = true;
            }
            if !entry.audience_recipients.is_empty() {
                existing.audience_recipients = entry.audience_recipients;
            }
            for viewer in entry.viewers {
                if let Some(prev) = existing.viewers.iter_mut().find(|v| v.id == viewer.id) {
                    if prev.name.is_none() && viewer.name.is_some() {
                        prev.name = viewer.name;
                    }
                    prev.viewed_at = prev.viewed_at.max(viewer.viewed_at);
                } else {
                    existing.viewers.push(viewer);
                }
            }
            return false;
        }
        self.statuses.insert(0, entry);
        if self.statuses.len() > 200 {
            self.statuses.truncate(200);
        }
        true
    }

    /// Updates the local heart/like state of a captured status update.
    pub fn set_status_liked(&mut self, status_id: &str, liked: bool) -> bool {
        let Some(entry) = self.statuses.iter_mut().find(|s| s.id == status_id) else {
            return false;
        };
        if entry.liked == liked {
            return false;
        }
        entry.liked = liked;
        true
    }

    /// Permanently removes a status entry locally (e.g. after deleting one of our own statuses).
    pub fn remove_status(&mut self, status_id: &str) -> bool {
        let before = self.statuses.len();
        self.statuses.retain(|s| s.id != status_id);
        let removed = self.statuses.len() != before;
        if removed && self.status_selected.as_deref() == Some(status_id) {
            self.status_selected = None;
            self.status_viewers_open = false;
            self.status_text_expanded = false;
        }
        removed
    }

    /// Records that `viewer` read our status with `status_id`, deduplicating by viewer ID
    /// and ordering newest views first. Returns `true` when the entry changed.
    pub fn record_status_viewer(&mut self, status_id: &str, viewer: StatusViewer) -> bool {
        let Some(entry) = self.statuses.iter_mut().find(|s| s.id == status_id) else {
            return false;
        };
        if let Some(existing) = entry.viewers.iter_mut().find(|v| v.id == viewer.id) {
            let mut changed = false;
            if existing.name.is_none() && viewer.name.is_some() {
                existing.name = viewer.name;
                changed = true;
            }
            if viewer.viewed_at > existing.viewed_at {
                existing.viewed_at = viewer.viewed_at;
                changed = true;
            }
            if changed {
                entry.viewers.sort_by_key(|a| std::cmp::Reverse(a.viewed_at));
            }
            return changed;
        }
        entry.viewers.push(viewer);
        entry.viewers.sort_by_key(|a| std::cmp::Reverse(a.viewed_at));
        true
    }

    pub fn handle_status_revoke(&mut self, status_id: &str, anti_delete: bool) -> bool {
        if anti_delete {
            if let Some(entry) = self.statuses.iter_mut().find(|s| s.id == status_id) {
                entry.deleted_by_sender = true;
                return true;
            }
            false
        } else {
            let before = self.statuses.len();
            self.statuses.retain(|s| s.id != status_id);
            self.statuses.len() != before
        }
    }
}

/// Normalizes a user-entered phone number into a WhatsApp JID (`<digits>@s.whatsapp.net`).
pub fn normalize_phone_jid(raw: &str) -> Option<ChatId> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 7 || digits.len() > 16 {
        return None;
    }
    Some(format!("{digits}@s.whatsapp.net"))
}

/// Expands a quick-reply shortcut if `text` equals a shortcut or ends with
/// `<shortcut> ` (space-triggered inline expansion).
pub fn expand_quick_reply(text: &str, replies: &[QuickReply], on_send: bool) -> Option<String> {
    if replies.is_empty() || text.is_empty() {
        return None;
    }
    if on_send {
        let trimmed = text.trim();
        for qr in replies {
            let key = qr.shortcut.trim();
            if !key.is_empty() && trimmed.eq_ignore_ascii_case(key) {
                return Some(qr.text.clone());
            }
        }
        return None;
    }
    // Inline expansion when user finishes typing `<shortcut> ` at the end.
    if let Some(without_space) = text.strip_suffix(' ') {
        for qr in replies {
            let key = qr.shortcut.trim();
            if key.is_empty() {
                continue;
            }
            if let Some(prefix) = without_space.strip_suffix(key)
                && (prefix.is_empty() || prefix.ends_with(char::is_whitespace))
            {
                return Some(format!("{prefix}{} ", qr.text));
            }
        }
    }
    None
}

/// Checks whether `hour` (0..=23) falls inside `[start, end)`.
/// Supports wrap-around windows like `22..7` (10 PM to 7 AM).
pub fn hour_in_window(hour: u8, start: u8, end: u8) -> bool {
    if start == end || (start == 0 && end >= 24) {
        return true;
    }
    let start = start % 24;
    let end = end % 24;
    if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

/// Finds the first enabled auto-reply rule matching an incoming message.
pub fn match_auto_reply<'a>(
    rules: &'a [AutoReplyRule],
    text: &str,
    is_group: bool,
    local_hour: u8,
) -> Option<&'a AutoReplyRule> {
    let lower = text.to_lowercase();
    rules.iter().find(|rule| {
        if !rule.enabled || rule.reply.trim().is_empty() {
            return false;
        }
        if is_group && !rule.allow_groups {
            return false;
        }
        if !hour_in_window(local_hour, rule.start_hour, rule.end_hour) {
            return false;
        }
        let kw = rule.keyword.trim().to_lowercase();
        kw.is_empty() || lower.contains(&kw)
    })
}

/// Current local hour (`0..=23`).
pub fn current_local_hour() -> u8 {
    jiff::ZonedDateTime::now().hour().clamp(0, 23) as u8
}

/// Minimum seconds between automatic replies to the same chat.
pub const AUTO_REPLY_COOLDOWN_SECS: i64 = 300;

/// Supported target languages for inline bubble translation.
pub const TRANSLATE_LANGS: &[(&str, &str)] = &[
    ("pt", "Português"),
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("ja", "日本語"),
];

/// Translates `text` into `target_lang` via Google Translate's public GTX endpoint
/// using ZapFast's proxy-aware `ureq` client.
pub fn translate_text_sync(text: &str, target_lang: &str) -> Result<String, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Empty text".into());
    }
    let encoded = percent_encode(trimmed);
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={target_lang}&dt=t&q={encoded}"
    );
    let agent = crate::proxy::agent();
    let body = agent
        .get(&url)
        .header("User-Agent", "Mozilla/5.0")
        .call()
        .map_err(|e| format!("Translation failed: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Invalid response: {e}"))?;
    parse_gtx_translation(&body).ok_or_else(|| "Could not parse translation".into())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn parse_gtx_translation(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let segments = value.get(0)?.as_array()?;
    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(|v| v.as_str()) {
            out.push_str(piece);
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Resolves the user's Downloads folder cross-platform (configured folder, OS
/// Downloads directory via `directories`, `$HOME`/`%USERPROFILE%/Downloads`, or temp).
pub fn resolve_downloads_dir(configured: Option<&Path>) -> PathBuf {
    if let Some(dir) = configured {
        return dir.to_path_buf();
    }
    if let Some(dl) = directories::UserDirs::new().and_then(|u| u.download_dir().map(Path::to_path_buf))
    {
        return dl;
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let dl = PathBuf::from(home).join("Downloads");
        if dl.exists() {
            return dl;
        }
    }
    std::env::temp_dir()
}

/// Exports a sticker file as either PNG (re-encoded via `image`) or original WebP into `dest_dir`.
pub fn export_sticker_file(
    source: &Path,
    dest_dir: &Path,
    as_png: bool,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("Could not create folder: {e}"))?;
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sticker");
    let ts = crate::util::now();
    if as_png {
        let img = image::open(source)
            .map_err(|e| format!("Could not decode sticker: {e}"))?;
        let dest = dest_dir.join(format!("sticker-{stem}-{ts}.png"));
        img.save_with_format(&dest, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to save PNG: {e}"))?;
        Ok(dest)
    } else {
        let ext = source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("webp");
        let dest = dest_dir.join(format!("sticker-{stem}-{ts}.{ext}"));
        std::fs::copy(source, &dest).map_err(|e| format!("Failed to copy sticker: {e}"))?;
        Ok(dest)
    }
}

/// Copies a captured status media file into `dest_dir` with a readable name.
pub fn save_status_media(entry: &StatusEntry, dest_dir: &Path) -> Result<PathBuf, String> {
    let source = entry
        .media_path
        .as_ref()
        .ok_or_else(|| "This status has no downloaded media yet".to_owned())?;
    if !source.exists() {
        return Err("Status media file not found".into());
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("Could not create folder: {e}"))?;
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or(match entry.kind {
            StatusKind::Video => "mp4",
            StatusKind::Image => "jpg",
            StatusKind::Text => "txt",
        });
    let safe_sender: String = entry
        .sender_name
        .as_deref()
        .unwrap_or(&entry.sender)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(24)
        .collect();
    let dest = dest_dir.join(format!("status-{safe_sender}-{}.{ext}", entry.timestamp));
    std::fs::copy(source, &dest).map_err(|e| format!("Failed to save status: {e}"))?;
    Ok(dest)
}

/// Exports all locally downloaded media files from `messages` into `dest_dir/ZapFast-<label>/`,
/// returning `(copied_count, missing_message_ids, folder_path)`.
pub fn export_chat_media(
    chat_label: &str,
    messages: &[Message],
    dest_root: &Path,
) -> Result<(usize, Vec<String>, PathBuf), String> {
    let safe_name: String = chat_label
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .take(32)
        .collect();
    let folder = dest_root.join(format!(
        "ZapFast-Media-{}",
        if safe_name.is_empty() { "chat" } else { &safe_name }
    ));
    std::fs::create_dir_all(&folder).map_err(|e| format!("Could not create folder: {e}"))?;

    let mut copied = 0usize;
    let mut missing = Vec::new();
    for msg in messages {
        let Some(media) = msg.content.media() else {
            continue;
        };
        if let Some(src) = &media.path
            && src.exists()
        {
            let name = src
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("{}.bin", msg.id));
            let dst = folder.join(format!("{}-{name}", msg.timestamp));
            if std::fs::copy(src, &dst).is_ok() {
                copied += 1;
            }
        } else {
            missing.push(msg.id.clone());
        }
    }
    Ok((copied, missing, folder))
}

/// Formats a Unix timestamp as `DD/MM HH:MM` in local time for reminders/schedules/statuses.
pub fn format_local_short(ts: i64) -> String {
    jiff::Timestamp::from_second(ts)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
        .map(|z| format!("{:02}/{:02} {:02}:{:02}", z.day(), z.month(), z.hour(), z.minute()))
        .unwrap_or_else(|_| ts.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_reply_expands_on_space_and_on_send() {
        let list = vec![
            QuickReply {
                shortcut: "/pix".into(),
                text: "chave@pix.com".into(),
            },
            QuickReply {
                shortcut: "/oi".into(),
                text: "Olá!".into(),
            },
        ];
        assert_eq!(
            expand_quick_reply("/pix ", &list, false).as_deref(),
            Some("chave@pix.com ")
        );
        assert_eq!(
            expand_quick_reply("segue /pix ", &list, false).as_deref(),
            Some("segue chave@pix.com ")
        );
        assert_eq!(
            expand_quick_reply("/pix", &list, true).as_deref(),
            Some("chave@pix.com")
        );
        assert_eq!(expand_quick_reply("foo/pix ", &list, false), None);
    }

    #[test]
    fn auto_reply_matches_keyword_and_wrap_around_hours() {
        let rules = vec![AutoReplyRule {
            id: 1,
            enabled: true,
            keyword: "preço".into(),
            reply: "A tabela está em nosso site.".into(),
            start_hour: 22,
            end_hour: 8,
            allow_groups: false,
        }];
        assert!(match_auto_reply(&rules, "Qual o PREÇO?", false, 23).is_some());
        assert!(match_auto_reply(&rules, "Qual o preço?", false, 7).is_some());
        assert!(match_auto_reply(&rules, "Qual o preço?", false, 14).is_none());
        assert!(match_auto_reply(&rules, "Qual o preço?", true, 23).is_none());
    }

    #[test]
    fn phone_jid_normalization() {
        assert_eq!(
            normalize_phone_jid("+55 (11) 99999-8888").as_deref(),
            Some("5511999998888@s.whatsapp.net")
        );
        assert_eq!(normalize_phone_jid("123"), None);
    }

    #[test]
    fn gtx_translation_parser_joins_segments() {
        let sample = r#"[[["Olá mundo","Hello world",null,null,1],["!","!",null,null,1]],null,"en"]"#;
        assert_eq!(
            parse_gtx_translation(sample).as_deref(),
            Some("Olá mundo!")
        );
    }

    #[test]
    fn status_store_respects_anti_delete() {
        let mut rt = GbRuntimeState::default();
        rt.upsert_status(StatusEntry {
            id: "st1".into(),
            sender: "5511@s.whatsapp.net".into(),
            sender_name: Some("Ana".into()),
            timestamp: crate::util::now(),
            kind: StatusKind::Text,
            text: Some("Bom dia".into()),
            media_path: None,
            mime: None,
            deleted_by_sender: false,
            viewed: false,
            viewers: Vec::new(),
            background_argb: None,
            font: StatusTextFont::Sans,
            liked: false,
            audience_recipients: Vec::new(),
        });
        assert!(rt.handle_status_revoke("st1", true));
        assert_eq!(rt.statuses.len(), 1);
        assert!(rt.statuses[0].deleted_by_sender);
        assert!(rt.handle_status_revoke("st1", false));
        assert!(rt.statuses.is_empty());
    }

    #[test]
    fn hide_second_tick_propagates_to_worker_config() {
        let mut settings = GbSettings::default();
        assert!(!settings.worker_config().hide_second_tick);
        settings.hide_second_tick = true;
        assert!(settings.worker_config().hide_second_tick);
        settings.hide_second_tick = false;
        settings.ghost_mode = true;
        assert!(settings.worker_config().hide_second_tick);
    }

    #[test]
    fn view_once_gb_settings_defaults_and_worker_config() {
        let worker_default = GbWorkerConfig::default();
        assert!(!worker_default.preserve_view_once);
        assert!(!worker_default.view_once_android_pairing);
        assert!(!worker_default.view_once_android_business);
        assert_eq!(
            worker_default.view_once_pairing_profile,
            ViewOncePairingProfile::AndroidBaileys
        );

        let mut settings = GbSettings::default();
        assert!(settings.preserve_view_once);
        assert!(settings.view_once_reveal_on_click);
        assert!(!settings.view_once_android_pairing);
        assert!(!settings.view_once_android_business);
        assert_eq!(settings.view_once_pairing_profile, None);
        assert_eq!(
            settings.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::AndroidBaileys
        );

        let cfg = settings.worker_config();
        assert!(cfg.preserve_view_once);
        assert!(!cfg.view_once_android_pairing);
        assert!(!cfg.view_once_android_business);
        assert_eq!(
            cfg.view_once_pairing_profile,
            ViewOncePairingProfile::AndroidBaileys
        );

        settings.preserve_view_once = false;
        settings.view_once_android_pairing = true;
        settings.set_view_once_pairing_profile(ViewOncePairingProfile::Business);
        let cfg = settings.worker_config();
        assert!(!cfg.preserve_view_once);
        assert!(cfg.view_once_android_pairing);
        assert!(cfg.view_once_android_business);
        assert_eq!(
            cfg.view_once_pairing_profile,
            ViewOncePairingProfile::Business
        );

        // Switching to a non-Business profile clears the legacy business flag.
        settings.set_view_once_pairing_profile(ViewOncePairingProfile::Ios);
        assert!(!settings.view_once_android_business);
        assert_eq!(
            settings.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::Ios
        );
        let cfg = settings.worker_config();
        assert!(!cfg.view_once_android_business);
        assert_eq!(cfg.view_once_pairing_profile, ViewOncePairingProfile::Ios);

        // Older settings.json without the new fields deserializes cleanly via #[serde(default)].
        let parsed: GbSettings = serde_json::from_str("{}").unwrap();
        assert!(parsed.preserve_view_once);
        assert!(parsed.view_once_reveal_on_click);
        assert!(!parsed.view_once_android_pairing);
        assert!(!parsed.view_once_android_business);
        assert_eq!(
            parsed.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::AndroidBaileys
        );
    }

    #[test]
    fn view_once_legacy_business_json_migrates_to_business_profile() {
        let legacy: GbSettings = serde_json::from_str(
            r#"{"view_once_android_pairing": true, "view_once_android_business": true}"#,
        )
        .unwrap();
        assert!(legacy.view_once_android_pairing);
        assert!(legacy.view_once_android_business);
        assert_eq!(legacy.view_once_pairing_profile, None);
        assert_eq!(
            legacy.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::Business
        );
        let cfg = legacy.worker_config();
        assert!(cfg.view_once_android_pairing);
        assert!(cfg.view_once_android_business);
        assert_eq!(
            cfg.view_once_pairing_profile,
            ViewOncePairingProfile::Business
        );

        let legacy_non_biz: GbSettings = serde_json::from_str(
            r#"{"view_once_android_pairing": true, "view_once_android_business": false}"#,
        )
        .unwrap();
        assert_eq!(
            legacy_non_biz.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::AndroidBaileys
        );

        // Explicit view_once_pairing_profile takes precedence over stale legacy bool.
        let explicit: GbSettings = serde_json::from_str(
            r#"{"view_once_android_pairing": true, "view_once_android_business": true, "view_once_pairing_profile": "android_web"}"#,
        )
        .unwrap();
        assert_eq!(
            explicit.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::AndroidWeb
        );
        let explicit_cfg = explicit.worker_config();
        assert_eq!(
            explicit_cfg.view_once_pairing_profile,
            ViewOncePairingProfile::AndroidWeb
        );
        assert!(!explicit_cfg.view_once_android_business);

        // Round-trip serialization preserves explicit profile and legacy flag sync.
        let mut settings = GbSettings {
            view_once_android_pairing: true,
            ..Default::default()
        };
        settings.set_view_once_pairing_profile(ViewOncePairingProfile::Ios);
        let json = serde_json::to_string(&settings).unwrap();
        let roundtrip: GbSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(
            roundtrip.effective_view_once_pairing_profile(),
            ViewOncePairingProfile::Ios
        );
        assert!(!roundtrip.view_once_android_business);
    }

    #[test]
    fn ghost_sync_account_privacy_defaults_true_and_propagates() {
        assert!(GbWorkerConfig::default().ghost_sync_account_privacy);
        let mut settings = GbSettings::default();
        assert!(settings.ghost_sync_account_privacy);
        assert!(settings.worker_config().ghost_sync_account_privacy);

        // Older settings.json without ghost_sync_account_privacy defaults to true.
        let legacy: GbSettings = serde_json::from_str("{}").unwrap();
        assert!(legacy.ghost_sync_account_privacy);

        settings.ghost_sync_account_privacy = false;
        assert!(!settings.worker_config().ghost_sync_account_privacy);
        let json = serde_json::to_string(&settings).unwrap();
        let roundtrip: GbSettings = serde_json::from_str(&json).unwrap();
        assert!(!roundtrip.ghost_sync_account_privacy);
    }

    #[test]
    fn ghost_saved_privacy_serialization_and_apply_restore_ops() {
        use whatsapp_rust::wacore::iq::privacy::{
            PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
        };
        let resp = PrivacySettingsResponse {
            settings: vec![
                PrivacySetting {
                    category: PrivacyCategory::Last,
                    value: PrivacyValue::Contacts,
                },
                PrivacySetting {
                    category: PrivacyCategory::Online,
                    value: PrivacyValue::All,
                },
                PrivacySetting {
                    category: PrivacyCategory::ReadReceipts,
                    value: PrivacyValue::All,
                },
            ],
        };
        let mut snap = GhostSavedPrivacy::from_response(&resp);
        assert_eq!(snap.last.as_deref(), Some("contacts"));
        assert_eq!(snap.online.as_deref(), Some("all"));
        assert_eq!(snap.read_receipts.as_deref(), Some("all"));
        assert!(!snap.is_empty());

        let json = snap.to_json().unwrap();
        let parsed = GhostSavedPrivacy::from_json(&json).unwrap();
        assert_eq!(parsed, snap);
        assert_eq!(GhostSavedPrivacy::from_json("   "), None);

        assert_eq!(
            snap.apply_ops(&resp),
            vec![
                (PrivacyCategory::Last, PrivacyValue::None),
                (PrivacyCategory::Online, PrivacyValue::MatchLastSeen),
                (PrivacyCategory::ReadReceipts, PrivacyValue::None),
            ]
        );
        assert_eq!(
            snap.restore_ops(),
            vec![
                (PrivacyCategory::Last, PrivacyValue::Contacts),
                (PrivacyCategory::Online, PrivacyValue::All),
                (PrivacyCategory::ReadReceipts, PrivacyValue::All),
            ]
        );

        // Partial restore clears only categories that succeeded so failures retry on reconnect.
        snap.clear_restored(&[PrivacyCategory::Last, PrivacyCategory::Online]);
        assert!(!snap.is_empty());
        assert_eq!(
            snap.restore_ops(),
            vec![(PrivacyCategory::ReadReceipts, PrivacyValue::All)]
        );
        snap.clear_restored(&[PrivacyCategory::ReadReceipts]);
        assert!(snap.is_empty());
        assert!(snap.restore_ops().is_empty());
    }

    #[test]
    fn ghost_saved_privacy_preserves_contact_blacklist_for_last_seen() {
        use whatsapp_rust::wacore::iq::privacy::{
            PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
        };
        let resp = PrivacySettingsResponse {
            settings: vec![
                PrivacySetting {
                    category: PrivacyCategory::Last,
                    value: PrivacyValue::ContactBlacklist,
                },
                PrivacySetting {
                    category: PrivacyCategory::Online,
                    value: PrivacyValue::All,
                },
                PrivacySetting {
                    category: PrivacyCategory::ReadReceipts,
                    value: PrivacyValue::All,
                },
            ],
        };
        let snap = GhostSavedPrivacy::from_response(&resp);
        assert_eq!(
            snap.last, None,
            "ContactBlacklist must never be captured or overwritten"
        );
        assert_eq!(snap.online.as_deref(), Some("all"));
        assert_eq!(snap.read_receipts.as_deref(), Some("all"));

        // Apply MUST skip Last while still applying Online + ReadReceipts.
        assert_eq!(
            snap.apply_ops(&resp),
            vec![
                (PrivacyCategory::Online, PrivacyValue::MatchLastSeen),
                (PrivacyCategory::ReadReceipts, PrivacyValue::None),
            ]
        );
        // Restore MUST skip Last while restoring Online + ReadReceipts.
        assert_eq!(
            snap.restore_ops(),
            vec![
                (PrivacyCategory::Online, PrivacyValue::All),
                (PrivacyCategory::ReadReceipts, PrivacyValue::All),
            ]
        );
        // Even if someone manually injected contact_blacklist in JSON, restore refuses to write it.
        let tampered = GhostSavedPrivacy {
            last: Some("contact_blacklist".into()),
            online: Some("all".into()),
            read_receipts: None,
        };
        assert_eq!(
            tampered.restore_ops(),
            vec![(PrivacyCategory::Online, PrivacyValue::All)]
        );
    }

    #[test]
    fn ghost_saved_privacy_merge_missing_and_apply_ops_guard_unsaved_fields() {
        use whatsapp_rust::wacore::iq::privacy::{
            PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
        };
        let all_open = PrivacySettingsResponse {
            settings: vec![
                PrivacySetting {
                    category: PrivacyCategory::Last,
                    value: PrivacyValue::All,
                },
                PrivacySetting {
                    category: PrivacyCategory::Online,
                    value: PrivacyValue::All,
                },
                PrivacySetting {
                    category: PrivacyCategory::ReadReceipts,
                    value: PrivacyValue::All,
                },
            ],
        };
        // apply_ops never overwrites a category without a saved restore value.
        let only_last = GhostSavedPrivacy {
            last: Some("all".into()),
            online: None,
            read_receipts: None,
        };
        assert_eq!(
            only_last.apply_ops(&all_open),
            vec![(PrivacyCategory::Last, PrivacyValue::None)]
        );

        // merge_missing fills only None fields while keeping existing Some(...) untouched.
        let mut partial = GhostSavedPrivacy {
            last: Some("contacts".into()),
            online: None,
            read_receipts: None,
        };
        let fresh = GhostSavedPrivacy::from_response(&all_open);
        assert!(partial.merge_missing(&fresh));
        assert_eq!(partial.last.as_deref(), Some("contacts"));
        assert_eq!(partial.online.as_deref(), Some("all"));
        assert_eq!(partial.read_receipts.as_deref(), Some("all"));
        assert!(!partial.merge_missing(&fresh));

        // Merging a ContactBlacklist response keeps last=None.
        let mut blacklist_snap = GhostSavedPrivacy {
            last: None,
            online: Some("all".into()),
            read_receipts: None,
        };
        let blacklist_fresh = GhostSavedPrivacy::from_response(&PrivacySettingsResponse {
            settings: vec![
                PrivacySetting {
                    category: PrivacyCategory::Last,
                    value: PrivacyValue::ContactBlacklist,
                },
                PrivacySetting {
                    category: PrivacyCategory::Online,
                    value: PrivacyValue::MatchLastSeen,
                },
                PrivacySetting {
                    category: PrivacyCategory::ReadReceipts,
                    value: PrivacyValue::All,
                },
            ],
        });
        assert!(blacklist_snap.merge_missing(&blacklist_fresh));
        assert_eq!(blacklist_snap.last, None);
        assert_eq!(blacklist_snap.online.as_deref(), Some("all"));
        assert_eq!(blacklist_snap.read_receipts.as_deref(), Some("all"));
    }

    #[test]
    fn upsert_status_returns_true_only_for_new_ids() {
        let mut rt = GbRuntimeState::default();
        let entry = StatusEntry {
            id: "st-new".into(),
            sender: "5511@s.whatsapp.net".into(),
            sender_name: Some("Ana".into()),
            timestamp: crate::util::now(),
            kind: StatusKind::Image,
            text: None,
            media_path: None,
            mime: Some("image/jpeg".into()),
            deleted_by_sender: false,
            viewed: false,
            viewers: Vec::new(),
            background_argb: None,
            font: StatusTextFont::Sans,
            liked: false,
            audience_recipients: Vec::new(),
        };
        assert!(rt.upsert_status(entry.clone()));
        let mut updated = entry;
        updated.media_path = Some(PathBuf::from("/tmp/status.jpg"));
        assert!(!rt.upsert_status(updated));
        assert_eq!(rt.statuses.len(), 1);
        assert_eq!(
            rt.statuses[0].media_path.as_deref(),
            Some(Path::new("/tmp/status.jpg"))
        );
    }

    #[test]
    fn new_gb_settings_fields_deserialize_with_defaults_from_legacy_json() {
        let legacy: GbSettings = serde_json::from_str("{}").unwrap();
        assert!(!legacy.strip_forward_tag);
        assert!(!legacy.forward_audio_as_voice);
        assert_eq!(legacy.voice_changer, crate::voice::VoiceEffect::None);
        assert!(!legacy.integrated_browser);
        assert_eq!(legacy.video_send_mode, VideoSendMode::AutoSmart);
        assert_eq!(legacy.max_inline_video_mb, 64);
        assert_eq!(legacy.max_batch_attachments, crate::model::MAX_BATCH_ATTACHMENTS);
        assert!(legacy.chat_media_visibility.is_empty());
        assert!(!legacy.download_rules.auto_photos);
        assert!(!legacy.download_rules.auto_audio);
        assert!(!legacy.download_rules.auto_videos);
        assert!(!legacy.download_rules.auto_documents);
        assert!(legacy.download_rules.auto_stickers);
        assert_eq!(legacy.download_rules.max_auto_mb, 64);
        assert_eq!(legacy.download_rules.max_concurrent, 3);
        assert!(!legacy.download_rules.paused);
        assert!(legacy.status_hd_quality);
        assert_eq!(legacy.status_video_segment_secs, 30);
        assert!(!legacy.notify_new_status);
        assert!(legacy.notify_status_contacts.is_empty());
        assert!(legacy.chat_privacy.is_empty());
        assert!(legacy.blocked_callers.is_empty());
        assert!(!legacy.block_unknown_callers);
        assert!(!legacy.always_online);
        assert!(!legacy.notify_hide_sender);
        assert!(!legacy.notify_hide_preview);
        assert!(!legacy.notify_hide_caller);
        assert_eq!(legacy.emoji_style, crate::emoji::EmojiStyle::System);
        assert_eq!(legacy.emoji_custom_dir, None);
        assert!(!legacy.dnd_mode);
    }

    #[test]
    fn download_rules_allows_auto_enforces_pause_limit_and_per_chat_policies() {
        let mut rules = DownloadRules {
            max_auto_mb: 10,
            auto_videos: false,
            ..Default::default()
        };
        rules
            .chat_overrides
            .insert("always@s.whatsapp.net".into(), ChatDownloadPolicy::AlwaysAuto);
        rules
            .chat_overrides
            .insert("manual@s.whatsapp.net".into(), ChatDownloadPolicy::ManualOnly);
        rules
            .chat_overrides
            .insert("light@g.us".into(), ChatDownloadPolicy::WifiLight);

        rules.auto_photos = true;
        let five_mb = 5 * 1024 * 1024;
        let eleven_mb = 11 * 1024 * 1024;

        assert!(rules.allows_auto(true, "other@s.whatsapp.net", DownloadMediaKind::Photo, five_mb));
        assert!(rules.allows_auto(false, "other@s.whatsapp.net", DownloadMediaKind::Sticker, five_mb));
        assert!(!rules.allows_auto(true, "other@s.whatsapp.net", DownloadMediaKind::Video, five_mb));
        assert!(!rules.allows_auto(false, "other@s.whatsapp.net", DownloadMediaKind::Photo, five_mb));
        assert!(!rules.allows_auto(true, "other@s.whatsapp.net", DownloadMediaKind::Photo, eleven_mb));

        assert!(rules.allows_auto(false, "always@s.whatsapp.net", DownloadMediaKind::Video, five_mb));
        assert!(!rules.allows_auto(true, "always@s.whatsapp.net", DownloadMediaKind::Video, eleven_mb));

        assert!(!rules.allows_auto(true, "manual@s.whatsapp.net", DownloadMediaKind::Photo, five_mb));

        assert!(rules.allows_auto(false, "light@g.us", DownloadMediaKind::Photo, five_mb));
        assert!(rules.allows_auto(false, "light@g.us", DownloadMediaKind::Audio, five_mb));
        assert!(!rules.allows_auto(true, "light@g.us", DownloadMediaKind::Video, five_mb));
        assert!(!rules.allows_auto(true, "light@g.us", DownloadMediaKind::Document, five_mb));

        rules.paused = true;
        assert!(!rules.allows_auto(true, "always@s.whatsapp.net", DownloadMediaKind::Photo, five_mb));
    }

    #[test]
    fn worker_config_privacy_and_call_blocker_helpers_work_per_chat() {
        let mut settings = GbSettings {
            preserve_view_once: true,
            always_online: true,
            ..Default::default()
        };
        settings.chat_privacy.insert(
            "alice@s.whatsapp.net".into(),
            ChatPrivacyOverride {
                hide_blue_ticks: true,
                hide_second_tick: false,
                hide_typing_recording: true,
                hide_status_view: true,
                hide_view_once: Some(false),
                ghost_mode: false,
            },
        );
        // Without any hide_second_tick or ghost_mode override, passive delivery is off.
        assert!(!settings.worker_config().any_hide_second_tick());

        settings.chat_privacy.insert(
            "group@g.us".into(),
            ChatPrivacyOverride {
                ghost_mode: true,
                ..Default::default()
            },
        );
        settings
            .blocked_callers
            .insert("spam@s.whatsapp.net".into(), CallBlockAction::Silence);
        settings.block_unknown_callers = true;

        let cfg = settings.worker_config();
        assert!(cfg.effective_always_online());
        assert!(cfg.hide_blue_ticks_for("alice@s.whatsapp.net"));
        assert!(!cfg.hide_second_tick_for("alice@s.whatsapp.net"));
        assert!(cfg.hide_second_tick_for("group@g.us"));
        assert!(
            cfg.any_hide_second_tick(),
            "per-chat ghost_mode must activate passive delivery receipts"
        );
        assert!(cfg.hide_typing_for("alice@s.whatsapp.net"));
        assert!(cfg.hide_status_view_for("alice@s.whatsapp.net"));
        assert!(!cfg.preserve_view_once_for("alice@s.whatsapp.net"));

        assert!(cfg.hide_blue_ticks_for("group@g.us"));
        assert!(cfg.hide_typing_for("group@g.us"));
        assert!(cfg.preserve_view_once_for("group@g.us"));

        let merged = ChatPrivacyOverride {
            hide_blue_ticks: true,
            hide_view_once: Some(false),
            ..Default::default()
        }
        .merge(ChatPrivacyOverride {
            hide_typing_recording: true,
            ghost_mode: true,
            hide_view_once: Some(true),
            ..Default::default()
        });
        assert!(merged.hide_blue_ticks);
        assert!(merged.hide_typing_recording);
        assert!(merged.ghost_mode);
        assert_eq!(merged.hide_view_once, Some(true));

        assert!(!cfg.hide_blue_ticks_for("bob@s.whatsapp.net"));
        assert!(cfg.preserve_view_once_for("bob@s.whatsapp.net"));

        assert_eq!(
            cfg.call_block_for("spam@s.whatsapp.net", true),
            Some(CallBlockAction::Silence)
        );
        assert_eq!(
            cfg.call_block_for("unknown@s.whatsapp.net", false),
            Some(CallBlockAction::Reject)
        );
        assert_eq!(cfg.call_block_for("friend@s.whatsapp.net", true), None);

        settings.dnd_mode = true;
        assert!(!settings.worker_config().effective_always_online());
    }

    #[test]
    fn prune_expired_statuses_drops_older_than_24_hours_and_keeps_fresh() {
        let mut runtime = GbRuntimeState::default();
        let now = 1_750_100_000i64;
        let fresh = StatusEntry {
            id: "s-fresh".into(),
            sender: "alice@s.whatsapp.net".into(),
            sender_name: Some("Alice".into()),
            timestamp: now - 3600,
            kind: StatusKind::Text,
            text: Some("hi".into()),
            media_path: None,
            mime: None,
            deleted_by_sender: false,
            viewed: false,
            viewers: Vec::new(),
            background_argb: None,
            font: StatusTextFont::Sans,
            liked: false,
            audience_recipients: Vec::new(),
        };
        let expired = StatusEntry {
            id: "s-old".into(),
            sender: "bob@s.whatsapp.net".into(),
            sender_name: Some("Bob".into()),
            timestamp: now - STATUS_EXPIRY_SECS - 10,
            kind: StatusKind::Text,
            text: Some("old".into()),
            media_path: None,
            mime: None,
            deleted_by_sender: false,
            viewed: false,
            viewers: Vec::new(),
            background_argb: None,
            font: StatusTextFont::Sans,
            liked: false,
            audience_recipients: Vec::new(),
        };
        runtime.statuses.push(fresh);
        runtime.statuses.push(expired);
        assert!(runtime.prune_expired_statuses(now));
        assert_eq!(runtime.statuses.len(), 1);
        assert_eq!(runtime.statuses[0].id, "s-fresh");
        assert!(!runtime.prune_expired_statuses(now));
    }

    #[test]
    fn record_status_viewer_deduplicates_orders_newest_first_and_serde_defaults() {
        let legacy_json = r#"{
            "id": "st-own",
            "sender": "551100000000@s.whatsapp.net",
            "sender_name": "You",
            "timestamp": 1750100000,
            "kind": "image",
            "text": null,
            "media_path": null,
            "mime": "image/jpeg",
            "deleted_by_sender": false,
            "viewed": true
        }"#;
        let parsed: StatusEntry = serde_json::from_str(legacy_json).expect("legacy status json");
        assert!(parsed.viewers.is_empty());

        let mut rt = GbRuntimeState::default();
        rt.statuses.push(parsed);
        assert!(rt.record_status_viewer(
            "st-own",
            StatusViewer {
                id: "alice@s.whatsapp.net".into(),
                name: None,
                viewed_at: 100,
            }
        ));
        assert!(rt.record_status_viewer(
            "st-own",
            StatusViewer {
                id: "bob@s.whatsapp.net".into(),
                name: Some("Bob".into()),
                viewed_at: 200,
            }
        ));
        assert!(rt.record_status_viewer(
            "st-own",
            StatusViewer {
                id: "alice@s.whatsapp.net".into(),
                name: Some("Alice".into()),
                viewed_at: 300,
            }
        ));
        assert!(!rt.record_status_viewer(
            "st-own",
            StatusViewer {
                id: "alice@s.whatsapp.net".into(),
                name: Some("Alice".into()),
                viewed_at: 250,
            }
        ));
        let viewers = &rt.statuses[0].viewers;
        assert_eq!(viewers.len(), 2);
        assert_eq!(viewers[0].id, "alice@s.whatsapp.net");
        assert_eq!(viewers[0].name.as_deref(), Some("Alice"));
        assert_eq!(viewers[0].viewed_at, 300);
        assert_eq!(viewers[1].id, "bob@s.whatsapp.net");
    }

    #[test]
    fn status_mute_like_and_remove_helpers_preserve_account_isolation() {
        let mut settings = GbSettings::default();
        let acc1 = AccountId("1".into());
        let acc2 = AccountId("2".into());
        let contact = "201001112233@s.whatsapp.net";

        assert!(!settings.is_status_muted(&acc1, contact));
        assert!(settings.set_status_muted(&acc1, contact, true));
        assert!(settings.is_status_muted(&acc1, contact));
        // Account 2 must stay completely isolated from account 1.
        assert!(!settings.is_status_muted(&acc2, contact));
        assert!(!settings.set_status_muted(&acc1, contact, true));
        assert!(settings.set_status_muted(&acc1, contact, false));
        assert!(!settings.is_status_muted(&acc1, contact));

        let mut rt = GbRuntimeState::default();
        rt.statuses.push(StatusEntry {
            id: "st-like-1".into(),
            sender: contact.into(),
            sender_name: Some("Sara".into()),
            timestamp: crate::util::now(),
            kind: StatusKind::Text,
            text: Some("Hello".into()),
            media_path: None,
            mime: None,
            deleted_by_sender: false,
            viewed: false,
            viewers: Vec::new(),
            background_argb: None,
            font: StatusTextFont::Sans,
            liked: false,
            audience_recipients: vec![contact.into()],
        });
        rt.status_selected = Some("st-like-1".into());
        rt.status_text_expanded = true;

        assert!(rt.set_status_liked("st-like-1", true));
        assert!(rt.statuses[0].liked);
        assert!(!rt.set_status_liked("st-like-1", true));

        assert!(rt.remove_status("st-like-1"));
        assert!(rt.statuses.is_empty());
        assert!(rt.status_selected.is_none());
        assert!(!rt.status_text_expanded);
    }
}
