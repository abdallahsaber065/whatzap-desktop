//! The info panel beside the open chat: a contact's, group's or channel's
//! picture, name and actions, its members, and the pictures, videos,
//! documents and links shared in it. It takes a column at the right, and
//! the conversation narrows beside it; when the chat list leaves too little
//! room, the list steps aside. In the narrow window mode it is a page of its
//! own over the chat, with Back.

use egui::{Align, Align2, Color32, CornerRadius, Frame, Margin, Rect, Sense, Stroke, Vec2};
use egui::{pos2, vec2};

use crate::app::{App, InfoFocus};
use crate::model::{Action, ChatMedia, Content, Dialog, InfoView, MediaTab, Message};
use crate::theme::{self, Icon};

use super::focus::{Stop, TabStop};
use super::pane::{self, Docking};
use super::widgets;

/// The panel's side margin.
const MARGIN: f32 = 14.0;
/// Space between the cells of the picture grid and strip.
const GAP: f32 = 4.0;
/// A document or link row.
const ROW_HEIGHT: f32 = 60.0;
/// The panel's Tab stops after its close button, in reading order: the
/// group photo, the rename pencil, the name editor's check, the action
/// buttons, the media row, the group's permissions row, Add members, the
/// invite link's buttons, the members' View all, the description's Read
/// more, the Members page's search field, the media view's tabs (or the
/// permission switches), Leave, and Try again; a person's groups in common
/// come last, one stop per row, then their View all.
const PHOTO_STOP: u8 = 0;
const PENCIL_STOP: u8 = 1;
const NAME_CHECK_STOP: u8 = 2;
const ACTION_STOP: u8 = 3;
const BLOCK_STOP: u8 = 9;
pub const MEDIA_ROW_STOP: u8 = 10;
const PERMISSIONS_STOP: u8 = 11;
const ADD_MEMBERS_STOP: u8 = 12;
const COPY_LINK_STOP: u8 = 13;
const RESET_LINK_STOP: u8 = 14;
const VIEW_MEMBERS_STOP: u8 = 15;
const READ_MORE_STOP: u8 = 16;
const MEMBER_SEARCH_STOP: u8 = 17;
const TAB_STOP: u8 = 20;
const LEAVE_STOP: u8 = 30;
const RETRY_STOP: u8 = 31;
const TIMER_STOP: u8 = 32;
const GROUPS_STOP: u8 = 40;
/// The members the overview lists before View all opens the Members page.
const MEMBERS_SHOWN: usize = 10;
/// The groups in common the overview lists before View all shows the rest.
const COMMON_GROUPS_SHOWN: usize = 5;
/// The lines of a group's description shown before Read more.
const DESCRIPTION_LINES: usize = 6;
/// A member's or a group in common's row.
const MEMBER_ROW: f32 = 30.0;

/// The media view's title, and the overview row that opens it.
fn media_title(app: &App) -> String {
    crate::i18n::gettext(app.locale, "Media, links and docs").into_owned()
}

/// The texture name a listed picture's preview is drawn under: the panel's
/// own, so freeing it when the panel closes leaves the bubbles' alone.
pub(crate) fn thumbnail_uri(chat: &str, id: &str) -> String {
    format!(
        "bytes://info-{}-{}",
        chat.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>(),
        id
    )
}

/// Frees the pictures the panel no longer lists. Called on every frame,
/// the lock and login screens included, so a closed panel's pictures do
/// not wait for the chats to be drawn again.
pub fn release_thumbnails(app: &mut App, ctx: &egui::Context) {
    for uri in std::mem::take(&mut app.info_released) {
        app.info_textures.remove(&uri);
        crate::image_cache::forget(ctx, &uri);
    }
}

/// Docks the panel when there is room, before the conversation is laid out.
/// Otherwise returns the conversation's rect for [`show_overlay`], drawn
/// after the conversation so it lies on top.
pub fn show(app: &mut App, ui: &mut egui::Ui) -> Option<Rect> {
    if !app.info_visible() {
        ui.ctx().data_mut(|data| data.remove::<bool>(docked_id()));
        // The thumbnails go with the panel, not with the resident window.
        for uri in std::mem::take(&mut app.info_textures) {
            crate::image_cache::forget(ui.ctx(), &uri);
        }
        return None;
    }
    // When full-view mode is active, the CentralPanel renders `show_full` in
    // place of the conversation instead of docking a narrow side panel.
    if app.settings.info_full_view {
        ui.ctx()
            .data_mut(|data| data.insert_temp(docked_id(), false));
        return None;
    }
    // A narrow window shows the panel as a page of its own over the chat.
    if super::narrow(ui.ctx()) {
        return Some(ui.available_rect_before_wrap());
    }
    // Otherwise it takes a column beside the conversation, which narrows.
    let wanted = app.settings.info_pane_width;
    match pane::docked(
        app,
        ui,
        "chat-info-pane",
        wanted,
        pane::INFO_MIN,
        pane::INFO_CONVERSATION_MIN,
        |app, ui| contents(app, ui, false),
    ) {
        Docking::Docked { width, wanted } => {
            // Only a drag moves the edge off the width asked for.
            if (width - wanted).abs() > 1.0 {
                app.settings.info_pane_width = width;
                app.actions.push(Action::SettingsChanged);
            }
            ui.ctx()
                .data_mut(|data| data.insert_temp(docked_id(), true));
            None
        }
        Docking::Overlay(region) => Some(region),
    }
}

/// Renders Contact / Group Info full-width in place of the conversation when
/// `app.settings.info_full_view` is enabled.
pub fn show_full(app: &mut App, ui: &mut egui::Ui) {
    contents(app, ui, false);
}

/// The panel as a page over the whole conversation in a narrow window.
pub fn show_overlay(app: &mut App, ctx: &egui::Context, region: Rect) {
    let width = region.width();
    pane::overlay(app, ctx, "chat-info-overlay", width, region, |app, ui| {
        contents(app, ui, true)
    });
    ctx.data_mut(|data| data.insert_temp(docked_id(), false));
}

/// Whether the panel was docked (`true`) or laid over the chat (`false`)
/// this frame, for interaction tests.
pub fn docked_id() -> egui::Id {
    egui::Id::unique("chat-info-docked")
}

/// The panel's contents. Over a narrow conversation (`overlay`) an item
/// that goes to a message closes the panel, so the message can be seen.
fn contents(app: &mut App, ui: &mut egui::Ui, overlay: bool) {
    let (chat, view) = match &app.info {
        Some(info) => (info.chat.clone(), info.view),
        None => return,
    };
    match view {
        InfoView::Overview => overview(app, ui, &chat, overlay),
        // A locked chat's media is never drawn: the overview shows instead.
        InfoView::Media(_) if !app.info_media_allowed() => {
            app.actions.push(Action::ShowInfo(InfoView::Overview));
            overview(app, ui, &chat, overlay);
        }
        InfoView::Media(tab) => media_view(app, ui, &chat, tab, overlay),
        // Only the group's admins see its permissions.
        InfoView::Permissions
            if !app
                .chat(&chat)
                .is_some_and(crate::model::Chat::can_manage_group) =>
        {
            app.actions.push(Action::ShowInfo(InfoView::Overview));
            overview(app, ui, &chat, overlay);
        }
        InfoView::Permissions => permissions_view(app, ui, &chat),
        // A group we left, or a chat that is no group, has no members page.
        InfoView::Members
            if !app
                .chat(&chat)
                .is_some_and(|row| row.is_group() && !row.left && !row.participants.is_empty()) =>
        {
            app.actions.push(Action::ShowInfo(InfoView::Overview));
            overview(app, ui, &chat, overlay);
        }
        InfoView::Members => members_view(app, ui, &chat),
    }
}

/// The pane-style header: a button at the left, then the title. `focus`
/// says whether the keyboard moves to the button this frame.
fn header(
    app: &mut App,
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    title: &str,
    action: Action,
    focus: bool,
) {
    let palette = app.palette;
    let top = ui.cursor().top();
    let frame = Frame::new()
        .inner_margin(Margin::symmetric(14, 8))
        .show(ui, |ui| {
            let room = pane::caption_header(ui, vec2(14.0, 8.0));
            ui.horizontal(|ui| {
                ui.set_min_height(super::conversation::HEADER_ROW);
                ui.add_space(room.left);
                let button =
                    theme::icon_button(ui, icon, 18.0, palette.secondary, palette.text, label)
                        .tab_stop(Stop::InfoClose);
                if focus {
                    button.request_focus();
                }
                if button.clicked() {
                    app.actions.push(action);
                }
                ui.add_space(6.0);
                theme::text(ui, title, theme::semibold(16.0), palette.text);
                if !super::narrow(ui.ctx()) {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let (mode_icon, mode_tip) = if app.settings.info_full_view {
                            (
                                Icon::PanelLeft,
                                crate::i18n::gettext(app.locale, "Dock as side panel"),
                            )
                        } else {
                            (
                                Icon::Maximize,
                                crate::i18n::gettext(app.locale, "Expand to full view"),
                            )
                        };
                        if theme::icon_button(
                            ui,
                            mode_icon,
                            17.0,
                            palette.secondary,
                            palette.text,
                            mode_tip.as_ref(),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::ToggleInfoFullView);
                        }
                    });
                }
            });
        })
        .response
        .rect;
    // The edge is the chat header's beside it, whichever of the two would be
    // taller on its own: their rows differ by a few points with some fonts.
    let chat_header = ui
        .ctx()
        .data(|data| data.get_temp::<Rect>(super::conversation::header_rect_id()));
    let bottom = chat_header
        .filter(|chat| (chat.top() - top).abs() < 1.0)
        .map_or(frame.bottom(), |chat| chat.bottom());
    ui.ctx()
        .data_mut(|data| data.insert_temp(header_edge_id(), bottom));
    let short = bottom - ui.cursor().top();
    if short > 0.0 {
        ui.add_space(short);
    }
    // A vibrant chat header has no edge (its messages scroll on under it),
    // so this one draws none either. Otherwise its hairline sits inside the
    // header, as the chat header's does, so the two meet in one line at
    // every display scale.
    if !palette.vibrant() {
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(ui.max_rect().x_range(), (bottom - 1.0)..=bottom),
            0.0,
            palette.outline,
        );
    }
}

/// Where the pane header's edge was last drawn, for layout tests.
pub(crate) fn header_edge_id() -> egui::Id {
    egui::Id::unique("info-header-edge")
}

/// What the overview shows of the chat, read once per frame from the chat
/// list without copying its member list.
struct Shown {
    id: String,
    /// The name the chat list shows.
    name: String,
    /// The group's subject as the phone named it, for the rename editor.
    subject: String,
    subject_known: bool,
    has_chat: bool,
    group: bool,
    channel: bool,
    phone: Option<String>,
    members: usize,
    can_leave: bool,
    can_edit_info: bool,
    can_add: bool,
    can_share_link: bool,
    can_manage: bool,
    muted_until: Option<i64>,
    muted: bool,
    pinned: bool,
    archived: bool,
    /// A chat we have left. It stays readable but takes no new settings.
    left: bool,
    /// A group's description, when it has one.
    description: Option<String>,
    /// The disappearing-message timer line, when the timer is known.
    timer: Option<String>,
    timer_seconds: Option<u32>,
    is_community: bool,
    community_parent: Option<String>,
    community_name: Option<String>,
}

impl Shown {
    fn of(app: &App, id: &str) -> Self {
        // Group members may not have an existing chat.
        let fallback;
        let (chat, has_chat) = match app.chat(id) {
            Some(chat) => (chat, true),
            None => {
                fallback = crate::model::Chat::new(id.to_owned(), app.display_name(id));
                (&fallback, false)
            }
        };
        let ours = app.our_ids();
        Self {
            id: chat.id.clone(),
            name: app.chat_title(chat),
            subject: chat.name.clone(),
            subject_known: chat.group_subject_known,
            has_chat,
            group: chat.is_group(),
            channel: chat.is_channel(),
            phone: chat.phone().map(str::to_owned),
            members: chat.participants.len(),
            can_leave: chat.can_leave(&ours),
            can_edit_info: chat.can_edit_info(),
            can_add: chat.can_add_members(),
            can_share_link: chat.can_share_invite_link(),
            can_manage: chat.can_manage_group(),
            muted_until: chat.muted_until,
            muted: chat.muted(crate::util::now()),
            pinned: chat.pinned,
            archived: chat.archived,
            left: chat.left,
            description: chat
                .group_description
                .clone()
                .filter(|text| chat.is_group() && !text.trim().is_empty()),
            timer: crate::util::disappearing_line(app.locale, chat.ephemeral_expiration),
            timer_seconds: chat.ephemeral_expiration,
            is_community: chat.is_community,
            community_parent: chat.community_parent.clone(),
            community_name: chat.community_name.clone(),
        }
    }
}

/// The chat's picture, name, details, actions and members.
fn overview(app: &mut App, ui: &mut egui::Ui, id: &str, overlay: bool) {
    let shown = Shown::of(app, id);
    let is_announcements = app
        .chat(id)
        .is_some_and(|chat| app.is_community_announcements(chat));
    let title = if is_announcements {
        crate::i18n::gettext(app.locale, "Community info")
    } else if shown.group {
        crate::i18n::gettext(app.locale, "Group info")
    } else if shown.channel {
        crate::i18n::gettext(app.locale, "Channel info")
    } else {
        crate::i18n::gettext(app.locale, "Contact info")
    };
    // As a page of its own, the panel goes back to the chat it covers.
    let (icon, close) = if overlay {
        (Icon::ChevronLeft, crate::i18n::gettext(app.locale, "Back"))
    } else {
        (Icon::X, crate::i18n::gettext(app.locale, "Close"))
    };
    header(app, ui, icon, &close, &title, Action::CloseInfo, false);
    egui::ScrollArea::vertical()
        .id_salt(("chat-info", id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let full = app.settings.info_full_view && !overlay;
            let avail = ui.available_width();
            let max_col = if full { 680.0_f32.min(avail) } else { avail };
            let side_pad = ((avail - max_col) / 2.0).max(0.0);
            Frame::new()
                .inner_margin(Margin {
                    left: (MARGIN + side_pad) as i8,
                    right: (MARGIN + side_pad) as i8,
                    top: 16,
                    bottom: 20,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    identity(app, ui, &shown, overlay);
                });
        });
}

/// Opens a profile picture in the image viewer. It belongs to no message, so
/// the viewer has no album of a chat to browse from it.
#[cfg(test)]
fn view_photo(picture: &std::path::Path) -> Action {
    Action::PreviewImage {
        path: picture.to_path_buf(),
        chat: String::new(),
        message: String::new(),
        card: None,
    }
}

/// The picture, name, details, actions and members, top to bottom.
fn identity(app: &mut App, ui: &mut egui::Ui, shown: &Shown, overlay: bool) {
    let palette = app.palette;
    let locale = app.locale;
    let id = shown.id.as_str();
    let name = shown.name.as_str();
    // Clean, unclipped portrait avatar sized proportionally to the pane.
    let max_photo = if app.settings.info_full_view && !overlay {
        164.0
    } else {
        136.0
    };
    let photo = (ui.available_width() * 0.42).clamp(108.0, max_photo);
    let picture = app.avatar_full(id).or_else(|| app.avatar(id));
    let mine = app.me.as_deref() == Some(id);
    let editable = shown.phone.is_some() && !mine;
    // Saving or cancelling leaves the editor buffer checked out.
    let mut editing = app.contact_edit.take().filter(|_| editable);
    let mut saved = None;
    let mut leave = false;
    // A group's name and photo, when WhatsApp lets us change them. Nothing is
    // offered while a change is on its way.
    let saving = app.group_saving.contains(id);
    let group_editable = shown.can_edit_info && !saving;
    let mut renaming = app.group_name_edit.take().filter(|_| group_editable);
    let mut group_action = None;
    ui.vertical_centered(|ui| {
        if group_editable {
            group_action = group_photo(app, ui, name, id, photo, picture.as_deref());
        } else if let Some(picture) = picture.as_deref() {
            let label = crate::i18n::gettext(app.locale, "View photo");
            if widgets::clickable_avatar(ui, &palette, name, id, photo, Some(picture), &label)
                .tab_stop(Stop::InfoControl(PHOTO_STOP))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(label.as_ref())
                .clicked()
            {
                app.actions.push(Action::PreviewProfilePicture {
                    id: id.to_owned(),
                    fallback: Some(picture.to_path_buf()),
                });
            }
        } else {
            widgets::avatar(ui, &palette, name, id, photo, None);
        }
        ui.add_space(6.0);
        if let Some(draft) = renaming.as_mut() {
            match group_name_field(app, ui, draft) {
                Some(true) => {
                    let typed = draft.trim();
                    // An empty or unchanged name closes the editor and sends nothing.
                    group_action = Some(if typed.is_empty() || typed == shown.subject {
                        Action::CloseGroupName
                    } else {
                        Action::SetGroupName {
                            chat: id.to_owned(),
                            name: typed.to_owned(),
                        }
                    });
                }
                Some(false) => group_action = Some(Action::CloseGroupName),
                None => {}
            }
        } else if group_editable {
            let edit = crate::i18n::gettext(app.locale, "Edit group name");
            // Center the name and its pencil together.
            let button = 15.0 + 12.0;
            let spacing = ui.spacing().item_spacing.x;
            let available = ui.available_width();
            let text_width = widgets::line(
                ui,
                name,
                theme::bold(19.0),
                palette.text,
                (available - button - spacing).max(40.0),
                1,
            )
            .size()
            .x;
            ui.horizontal(|ui| {
                ui.add_space(((available - text_width - spacing - button) / 2.0).max(0.0));
                ui.allocate_ui(vec2(text_width + 1.0, 30.0), |ui| {
                    widgets::selectable_rich_text(ui, name, theme::bold(19.0), palette.text);
                });
                let pencil = theme::icon_button(
                    ui,
                    Icon::Pencil,
                    15.0,
                    palette.secondary,
                    palette.text,
                    &edit,
                )
                .tab_stop(Stop::InfoControl(PENCIL_STOP));
                ui.ctx()
                    .data_mut(|data| data.insert_temp(group_name_button_id(), pencil.rect));
                if pencil.clicked() {
                    // The field appears next frame; egui keeps a focus
                    // request that long.
                    ui.memory_mut(|memory| memory.request_focus(group_name_field_id()));
                    // An unnamed group starts empty rather than from its
                    // members' summary, the title `chat_title` falls back to.
                    let unnamed = shown.subject.trim().is_empty()
                        || (shown.subject == "Group" && !shown.subject_known);
                    group_action = Some(Action::EditGroupName(if unnamed {
                        String::new()
                    } else {
                        shown.subject.clone()
                    }));
                }
            });
        } else if let Some((first, last)) = editing.as_mut() {
            let mut submit = false;
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 288.0).max(0.0) / 2.0);
                let name_field = |ui: &mut egui::Ui, buffer: &mut String, salt: &str, hint: &str| {
                    let format = egui::TextFormat::simple(theme::semibold(15.0), palette.text);
                    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
                        crate::bidi::layout_field(ui, text.as_str(), &format)
                    };
                    let align = if crate::bidi::base_rtl(buffer) {
                        Align::RIGHT
                    } else {
                        Align::LEFT
                    };
                    let field = Frame::new()
                        .fill(palette.surface)
                        .corner_radius(CornerRadius::same(theme::RADIUS))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(buffer)
                                    .id(egui::Id::unique(salt))
                                    .hint_text(theme::hint_text(
                                        ui,
                                        hint,
                                        theme::semibold(15.0),
                                        palette.dim,
                                    ))
                                    .font(theme::semibold(15.0))
                                    .text_color(palette.text)
                                    .frame(Frame::NONE)
                                    .desired_width(108.0)
                                    .align(egui::Align2([align, egui::Align::TOP]))
                                    .layouter(&mut layouter),
                            )
                        });
                    theme::focus_outline(
                        ui,
                        field.inner.id,
                        field.response.rect,
                        f32::from(theme::RADIUS),
                    );
                    field.inner
                };
                let first_hint = crate::i18n::gettext(locale, "First name");
                let last_hint = crate::i18n::gettext(locale, "Surname");
                let first_field = name_field(ui, first, "contact-first", first_hint.as_ref());
                let last_field = name_field(ui, last, "contact-last", last_hint.as_ref());
                if ui.memory(|memory| memory.focused().is_none()) {
                    first_field.request_focus();
                }
                submit = (first_field.lost_focus() || last_field.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if theme::icon_button(
                    ui,
                    Icon::Check,
                    18.0,
                    palette.secondary,
                    palette.accent,
                    &crate::i18n::gettext(locale, "Save name (Enter)"),
                )
                .tab_stop(Stop::InfoControl(NAME_CHECK_STOP))
                .clicked()
                {
                    submit = true;
                }
            });
            if submit && !(first.trim().is_empty() && last.trim().is_empty()) {
                saved = Some((first.trim().to_owned(), last.trim().to_owned()));
            }
        } else if editable {
            let known = app
                .contacts
                .get(id)
                .and_then(|contact| contact.full_name.as_deref())
                .is_some_and(|full| !full.is_empty());
            let edit_tip = if known {
                crate::i18n::gettext(app.locale, "Rename")
            } else {
                crate::i18n::gettext(app.locale, "Add to contacts")
            };
            let button = 15.0 + 12.0;
            let spacing = ui.spacing().item_spacing.x;
            let available = ui.available_width();
            let text_width = widgets::line(
                ui,
                name,
                theme::bold(19.0),
                palette.text,
                (available - button - spacing).max(40.0),
                1,
            )
            .size()
            .x;
            ui.horizontal(|ui| {
                ui.add_space(((available - text_width - spacing - button) / 2.0).max(0.0));
                ui.allocate_ui(vec2(text_width + 1.0, 30.0), |ui| {
                    widgets::selectable_rich_text(ui, name, theme::bold(19.0), palette.text);
                });
                if theme::icon_button(
                    ui,
                    Icon::Pencil,
                    15.0,
                    palette.secondary,
                    palette.text,
                    edit_tip.as_ref(),
                )
                .tab_stop(Stop::InfoControl(PENCIL_STOP))
                .clicked()
                {
                    app.actions.push(Action::EditContact {
                        id: id.to_owned(),
                        name: shown.name.trim_start_matches('~').to_owned(),
                    });
                }
            });
        } else {
            widgets::selectable_rich_text(ui, name, theme::bold(19.0), palette.text);
        }
        if let Some(phone) = &shown.phone {
            let formatted = crate::util::phone(phone);
            let copy_tip = crate::i18n::gettext(app.locale, "Copy number");
            let text_w = theme::button_label(ui, &formatted, theme::regular(13.5), palette.secondary)
                .size()
                .x;
            let btn_w = 14.0 + theme::ICON_BUTTON_PAD;
            let spacing = 4.0;
            let available = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                ui.add_space(((available - text_w - spacing - btn_w) / 2.0).max(0.0));
                theme::selectable_text(ui, formatted, theme::regular(13.5), palette.secondary);
                if theme::icon_button(
                    ui,
                    Icon::Copy,
                    14.0,
                    palette.secondary,
                    palette.accent,
                    copy_tip.as_ref(),
                )
                .clicked()
                {
                    app.actions.push(Action::CopyText(format!("+{phone}")));
                }
            });
        }
        if saving {
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "Saving…"),
                theme::regular(12.5),
                palette.dim,
            );
        }
        if shown.group && shown.members > 0 {
            theme::text(
                ui,
                crate::i18n::ngettext(app.locale, "{} member", "{} members", shown.members as u32)
                    .replace("{}", &shown.members.to_string()),
                theme::regular(13.5),
                palette.secondary,
            );
        }
        if shown.group
            && (shown.is_community
                || shown.community_name.is_some()
                || shown.community_parent.is_some())
        {
            let comm_label = if let Some(comm) = shown.community_name.as_deref() {
                crate::i18n::gettext(app.locale, "Community: {name}").replace("{name}", comm)
            } else if shown.is_community {
                crate::i18n::gettext(app.locale, "Community").into_owned()
            } else {
                crate::i18n::gettext(app.locale, "Community group").into_owned()
            };
            Frame::new()
                .fill(palette.accent.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.45)))
                .corner_radius(CornerRadius::same(99))
                .inner_margin(Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        theme::icon(ui, Icon::Users, 13.0, palette.accent);
                        theme::text(ui, comm_label, theme::semibold(12.0), palette.accent);
                    });
                });
        }
        if let Some(presence) = app.presence.get(id) {
            let status = if presence.online {
                crate::i18n::gettext(app.locale, "online").into_owned()
            } else if let Some(seen) = presence.last_seen {
                crate::util::last_seen(app.locale, seen)
            } else {
                String::new()
            };
            if !status.is_empty() {
                theme::text(ui, status, theme::regular(12.5), palette.dim);
            }
        }
        if let Some(until) = shown.muted_until {
            let muted = if until == 0 {
                crate::i18n::gettext(locale, "Muted").into_owned()
            } else {
                crate::i18n::gettext(locale, "Muted until {}")
                    .replace("{}", &crate::util::chat_stamp(locale, until))
            };
            theme::text(ui, muted, theme::regular(12.5), palette.secondary);
        }
        // Keep a known timer visible even when the group's permissions make
        // it read-only. An editable chat with no known timer still offers the
        // choice without guessing "Off". Record the marker every frame so a
        // hidden row cannot leave the previous chat's value behind.
        let eligible = shown.has_chat && !shown.channel && !shown.left;
        let changeable = eligible && (!shown.group || shown.can_edit_info);
        let showable = eligible && (changeable || shown.timer.is_some());
        let label = shown.timer.clone().unwrap_or_else(|| {
            crate::i18n::gettext(app.locale, "Disappearing messages").into_owned()
        });
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                super::dialogs::disappearing_timer_id(),
                showable.then(|| super::dialogs::TimerRow {
                    text: label.clone(),
                    rect: Rect::NOTHING,
                }),
            )
        });
        if showable {
            let text = label.as_str();
            // A hover highlight painted under the row: the placeholder is
            // added first and filled in once the row's rect is known.
            let painter = ui.painter().clone();
            let highlight = painter.add(egui::Shape::Noop);
            let drawn = super::dialogs::disappearing_timer_row(ui, &palette, text);
            ui.ctx().data_mut(|data| {
                data.insert_temp(super::dialogs::disappearing_timer_id(), Some(drawn.clone()))
            });
            let saving = app.timer_saving.contains(id);
            let can_change = changeable && !saving;
            let response = ui.interact(
                drawn.rect.expand2(vec2(8.0, 4.0)),
                egui::Id::unique(("disappearing-timer-control", id)),
                if can_change {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let response = if can_change {
                response.tab_stop(Stop::InfoControl(TIMER_STOP))
            } else {
                response
            };
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can_change, text));
            // Keyboard focus shows the same way the media row's does.
            theme::reveal_focus(&response);
            theme::focus_outline(ui, response.id, drawn.rect.expand2(vec2(8.0, 4.0)), 6.0);
            // A clickable row reads as one: the pointer changes over it and a
            // soft fill appears behind it. The placeholder was added before
            // the row, so the fill stays under its icon and text.
            if can_change && response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.set(
                    highlight,
                    egui::Shape::rect_filled(
                        drawn.rect.expand2(vec2(8.0, 4.0)),
                        6.0,
                        palette.surface_hover,
                    ),
                );
            }
            // Demo/test: hold this menu open for a screenshot.
            #[cfg(any(test, feature = "demo"))]
            if can_change && app.open_timer_menu.as_deref() == Some(id) {
                egui::Popup::open_id(ui.ctx(), response.id.with("popup"));
            }
            let choices = [
                (0, crate::i18n::gettext(app.locale, "Off")),
                (86_400, crate::i18n::gettext(app.locale, "24 hours")),
                (604_800, crate::i18n::gettext(app.locale, "7 days")),
                (7_776_000, crate::i18n::gettext(app.locale, "90 days")),
            ];
            let mut selected = None;
            let menu_id = response.id.with("popup");
            if !can_change {
                egui::Popup::close_id(ui.ctx(), menu_id);
            }
            fastframe_ui::Menu::new().id(menu_id).show(&response, |ui| {
                for (seconds, label) in &choices {
                    if super::menu::item_enabled(
                        ui,
                        (shown.timer_seconds == Some(*seconds)).then_some(Icon::Check),
                        label,
                        can_change,
                    ) {
                        selected = Some(*seconds);
                    }
                }
            });
            if let Some(seconds) = selected {
                app.actions.push(Action::SetDisappearingTimer {
                    chat: id.to_owned(),
                    seconds,
                });
            }
            // Both direct and group changes disable the row while waiting.
            if saving {
                theme::text(
                    ui,
                    crate::i18n::gettext(app.locale, "Saving…"),
                    theme::regular(12.5),
                    palette.dim,
                );
            }
        }
        // Always-available MCP & Webhook Policy card, bidirectionally synced
        // with Settings -> MCP & Webhooks -> Chat Access.
        if shown.has_chat {
            let mcp_cfg = app.mcp.config_snapshot();
            let account_id = app.account().id.clone();
            let is_locked = app
                .chats
                .iter()
                .find(|c| c.id == id)
                .is_some_and(|c| c.locked);
            let current = mcp_cfg.global_chat_level(&account_id, id);
            let account_agents: Vec<_> = mcp_cfg
                .agents
                .iter()
                .filter(|a| a.account_id == account_id)
                .cloned()
                .collect();

            ui.add_space(8.0);
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS + 2))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.horizontal(|ui| {
                            theme::icon(ui, Icon::Shield, 15.0, palette.accent);
                            theme::text(
                                ui,
                                crate::i18n::gettext(app.locale, "MCP & Webhook Policy"),
                                theme::semibold(12.5),
                                palette.text,
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if !mcp_cfg.enabled && mcp_cfg.webhooks.is_empty() {
                                        super::mcp_approval::pill_badge(
                                            ui,
                                            crate::i18n::gettext(app.locale, "Server off").as_ref(),
                                            palette.panel,
                                            palette.dim,
                                        );
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);
                        theme::text(
                            ui,
                            crate::i18n::gettext(app.locale, "All agents & webhooks"),
                            theme::regular(11.0),
                            palette.secondary,
                        );
                        ui.add_space(4.0);
                        if let Some(level) = super::mcp::access_level_pills(
                            ui,
                            &palette,
                            app.locale,
                            current,
                            is_locked,
                        ) {
                            app.actions.push(Action::McpSetGlobalChatRule {
                                account_id: account_id.clone(),
                                chat_id: id.to_owned(),
                                level,
                            });
                        }

                        if !account_agents.is_empty() && !is_locked {
                            ui.add_space(10.0);
                            let (sep, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 1.0),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(sep, 0.0, palette.outline);
                            ui.add_space(8.0);
                            theme::text(
                                ui,
                                crate::i18n::gettext(app.locale, "Per-agent overrides"),
                                theme::regular(11.0),
                                palette.secondary,
                            );
                            ui.add_space(6.0);
                            for (idx, agent) in account_agents.iter().enumerate() {
                                let agent_level = agent
                                    .chat_overrides
                                    .get(id)
                                    .copied()
                                    .unwrap_or(crate::mcp::config::ChatAccessLevel::Full);
                                let auto_approved = agent.auto_approved_chats.contains(id);
                                ui.horizontal(|ui| {
                                    theme::text(
                                        ui,
                                        &agent.name,
                                        theme::semibold(12.0),
                                        palette.text,
                                    );
                                    if auto_approved {
                                        super::mcp_approval::pill_badge(
                                            ui,
                                            crate::i18n::gettext(app.locale, "Auto-send").as_ref(),
                                            palette.accent.gamma_multiply(0.16),
                                            palette.accent,
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let link = ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new(
                                                                crate::i18n::gettext(
                                                                    app.locale,
                                                                    "Revoke",
                                                                )
                                                                .as_ref(),
                                                            )
                                                            .font(theme::medium(11.0))
                                                            .color(palette.danger),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .on_hover_cursor(
                                                        egui::CursorIcon::PointingHand,
                                                    );
                                                if link.clicked() {
                                                    app.actions.push(
                                                        Action::McpClearAgentChatAutoApprove {
                                                            agent_id: agent.id.clone(),
                                                            chat_id: id.to_owned(),
                                                        },
                                                    );
                                                }
                                            },
                                        );
                                    }
                                });
                                ui.add_space(3.0);
                                if let Some(level) = super::mcp::access_level_pills(
                                    ui,
                                    &palette,
                                    app.locale,
                                    agent_level,
                                    false,
                                ) {
                                    app.actions.push(Action::McpSetAgentChatRule {
                                        agent_id: agent.id.clone(),
                                        chat_id: id.to_owned(),
                                        level,
                                    });
                                }
                                if idx + 1 < account_agents.len() {
                                    ui.add_space(8.0);
                                }
                            }
                        }

                        ui.add_space(8.0);
                        let link = ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(
                                        crate::i18n::gettext(
                                            app.locale,
                                            "Manage all chats in Settings →",
                                        )
                                        .as_ref(),
                                    )
                                    .font(theme::medium(11.5))
                                    .color(palette.accent),
                                )
                                .frame(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if link.clicked() {
                            app.actions.push(Action::McpOpenChatAccessSettings);
                        }
                    });
                });
        }
    });
    if let Some((first, last)) = saved {
        editing = None;
        app.actions.push(Action::SaveContact {
            id: id.to_owned(),
            first,
            last,
        });
    }
    app.contact_edit = editing;
    app.group_name_edit = renaming;
    if let Some(action) = group_action {
        app.actions.push(action);
    }
    ui.add_space(4.0);
    actions(app, ui, shown, mine);
    super::blocking::info_block_banner(app, ui, id);
    let describing = app.group_description_edit.take().filter(|_| group_editable);
    if let Some(mut draft) = describing {
        ui.add_space(8.0);
        match group_description_field(app, ui, &mut draft) {
            Some(true) => app.actions.push(Action::SetGroupDescription {
                chat: id.to_owned(),
                description: draft,
            }),
            Some(false) => app.actions.push(Action::CloseGroupDescription),
            None => app.group_description_edit = Some(draft),
        }
    } else if group_editable && shown.description.is_none() {
        ui.add_space(8.0);
        let add = crate::i18n::gettext(app.locale, "Add group description");
        if widgets::menu_item(ui, &palette, Some(Icon::Pencil), add.as_ref()) {
            app.actions
                .push(Action::EditGroupDescription(String::new()));
        }
    } else if let Some(description) = shown.description.as_deref() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "Description"),
                theme::medium(12.5),
                palette.secondary,
            );
            if group_editable
                && theme::icon_button(
                    ui,
                    Icon::Pencil,
                    15.0,
                    palette.secondary,
                    palette.text,
                    &crate::i18n::gettext(app.locale, "Edit group description"),
                )
                .clicked()
            {
                app.actions
                    .push(Action::EditGroupDescription(description.to_owned()));
            }
        });
        ui.add_space(4.0);
        // A long description shows its first lines and Read more, which
        // opens the rest in place, so the media and the members stay close
        // under it without a scroll of its own inside the panel's.
        let lines = (!app.info_expanded.description).then_some(DESCRIPTION_LINES);
        let (url, clamped) = linked_text(ui, &palette, description, 13.5, lines);
        if let Some(url) = url {
            app.actions.push(Action::OpenUrl(url));
        }
        if clamped {
            let label = crate::i18n::gettext(app.locale, "Read more");
            let more = text_link(ui, &palette, &label, READ_MORE_STOP);
            ui.ctx()
                .data_mut(|data| data.insert_temp(read_more_id(), more.rect));
            if more.clicked() {
                app.info_expanded.description = true;
            }
        }
    }
    // A locked chat's media stays in the locked folder: the section is not
    // there, rather than empty.
    if let Some(chat_snapshot) = app.chat(id).cloned()
        && let Some(community) = app.community_of_chat(&chat_snapshot).cloned()
    {
        let is_announcements = app.is_community_announcements(&chat_snapshot);
        super::communities::info_section(app, ui, &community, id, is_announcements);
    }
    if app.info_media_allowed() {
        ui.add_space(8.0);
        media_row(app, ui, id, overlay);
    }
    // Our own details, under either of our ids, share no groups with us.
    if !shown.group && !shown.channel && !app.our_ids().contains(&id) {
        let groups = groups_in_common(app, id);
        if !groups.is_empty() {
            ui.add_space(8.0);
            common_groups(app, ui, &groups);
        }
    }
    if shown.can_manage {
        ui.add_space(4.0);
        let label = crate::i18n::gettext(app.locale, "Group permissions");
        let response = nav_row(app, ui, Icon::Shield, &label, PERMISSIONS_STOP);
        ui.ctx()
            .data_mut(|data| data.insert_temp(permissions_row_id(), response.rect));
        if response.clicked() {
            app.actions.push(Action::ShowInfo(InfoView::Permissions));
        }
    }
    // Sibling groups belonging to the same WhatsApp Community so subgroups
    // like "Geral" always link back to their Community and peer groups.
    let community_root = if shown.is_community {
        Some(shown.id.as_str())
    } else {
        shown.community_parent.as_deref()
    };
    if let Some(root) = community_root {
        let siblings: Vec<(String, String)> = app
            .chats
            .iter()
            .filter(|c| {
                c.id != shown.id
                    && (c.id == root || c.community_parent.as_deref() == Some(root))
            })
            .map(|c| (c.id.clone(), app.chat_title(c)))
            .collect();
        if !siblings.is_empty() {
            ui.add_space(8.0);
            let heading = match shown.community_name.as_deref() {
                Some(name) => crate::i18n::gettext(app.locale, "Groups in {name}")
                    .replace("{name}", name),
                None => crate::i18n::gettext(app.locale, "Groups in this community").into_owned(),
            };
            theme::text(ui, heading, theme::medium(12.5), palette.secondary);
            ui.add_space(4.0);
            for (gid, gname) in siblings {
                if widgets::menu_item(ui, &palette, Some(Icon::Users), &gname) {
                    app.actions.extend([Action::OpenChat(gid), Action::CloseInfo]);
                }
            }
        }
    }
    if shown.group && shown.members > 0 {
        ui.add_space(8.0);
        members(app, ui, shown);
    }
    if shown.has_chat && !mine {
        ui.add_space(8.0);
        gb_chat_controls(app, ui, shown);
    }
    if !shown.group && !shown.channel && !mine {
        ui.add_space(6.0);
        super::blocking::info_safety_card(app, ui, id, Stop::InfoControl(BLOCK_STOP));
    }
    if shown.can_leave {
        ui.add_space(8.0);
        let leave_label = if shown.channel {
            crate::i18n::gettext(app.locale, "Leave channel")
        } else {
            crate::i18n::gettext(app.locale, "Leave group")
        };
        ui.vertical_centered(|ui| {
            if super::dialogs::danger_button(ui, app, leave_label.as_ref())
                .tab_stop(Stop::InfoControl(LEAVE_STOP))
                .clicked()
            {
                leave = true;
            }
        });
    }
    if leave {
        app.actions
            .push(Action::ShowDialog(Dialog::ConfirmLeaveGroup(id.to_owned())));
    }
}

/// Compact quick-action tiles centered under the chat's identity (Rename and
/// Copy number live inline beside the name and phone number instead).
fn actions(app: &mut App, ui: &mut egui::Ui, shown: &Shown, mine: bool) {
    let palette = app.palette;
    let locale = app.locale;
    let id = shown.id.as_str();
    let mut buttons: Vec<(Icon, std::borrow::Cow<'static, str>, bool, Vec<Action>)> = Vec::new();
    if !shown.group && !mine {
        buttons.push((
            Icon::MessageCircle,
            crate::i18n::gettext(locale, "Message"),
            false,
            vec![
                Action::StartChat {
                    id: id.to_owned(),
                    name: shown.name.clone(),
                    // The panel is not a dialog: whatever dialog is up stays.
                    dismiss_dialog: false,
                },
                Action::CloseInfo,
            ],
        ));
    }
    if shown.has_chat {
        buttons.push(if shown.muted {
            (
                Icon::Bell,
                crate::i18n::gettext(locale, "Unmute"),
                true,
                vec![Action::SetMuted(id.to_owned(), None)],
            )
        } else {
            (
                Icon::BellOff,
                crate::i18n::gettext(locale, "Mute"),
                false,
                vec![Action::SetMuted(id.to_owned(), Some(0))],
            )
        });
        buttons.push((
            if shown.pinned {
                Icon::PinOff
            } else {
                Icon::Pin
            },
            if shown.pinned {
                crate::i18n::gettext(locale, "Unpin")
            } else {
                crate::i18n::gettext(locale, "Pin")
            },
            shown.pinned,
            vec![Action::SetPinned(id.to_owned(), !shown.pinned)],
        ));
        buttons.push((
            Icon::Archive,
            if shown.archived {
                crate::i18n::gettext(locale, "Unarchive")
            } else {
                crate::i18n::gettext(locale, "Archive")
            },
            shown.archived,
            vec![
                Action::SetArchived(id.to_owned(), !shown.archived),
                Action::CloseInfo,
            ],
        ));
    }
    if buttons.is_empty() {
        return;
    }
    let spacing = 8.0;
    let available = ui.available_width();
    let tile_w = ((available - spacing * (buttons.len().saturating_sub(1) as f32))
        / buttons.len() as f32)
        .clamp(68.0, 96.0);
    let tile_h = 54.0;
    let row_w = tile_w * buttons.len() as f32 + spacing * (buttons.len().saturating_sub(1) as f32);
    let mut fired: Option<Vec<Action>> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing;
        ui.add_space(((available - row_w) / 2.0).max(0.0));
        for (index, (icon, label, active, actions)) in buttons.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(tile_w, tile_h), Sense::click());
            let response = response.tab_stop(Stop::InfoControl(ACTION_STOP + index as u8));
            theme::reveal_focus(&response);
            theme::focus_outline(ui, response.id, rect, 10.0);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, *active, label.as_ref())
            });
            if ui.is_rect_visible(rect) {
                let fill = if *active {
                    palette.accent.gamma_multiply(0.16)
                } else if response.hovered() {
                    palette.surface_hover
                } else {
                    palette.surface
                };
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(10), fill);
                let stroke = if *active || response.hovered() {
                    palette.accent.gamma_multiply(0.45)
                } else {
                    palette.outline
                };
                ui.painter().rect_stroke(
                    rect,
                    CornerRadius::same(10),
                    Stroke::new(1.0, stroke),
                    egui::StrokeKind::Inside,
                );
                let icon_rect = Rect::from_center_size(
                    pos2(rect.center().x, rect.top() + 19.0),
                    Vec2::splat(18.0),
                );
                theme::paint_icon(ui, *icon, icon_rect, 17.0, palette.accent);
                theme::paint_text(
                    ui,
                    pos2(rect.center().x, rect.bottom() - 14.0),
                    Align2::CENTER_CENTER,
                    label.as_ref(),
                    theme::medium(11.5),
                    if *active { palette.accent } else { palette.text },
                );
            }
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                fired = Some(actions.clone());
            }
        }
    });
    if let Some(actions) = fired {
        app.actions.extend(actions);
    }
}

/// Compact GB quick-action rows in the chat Info panel: per-chat privacy,
/// media visibility, automatic download policy, and (for DMs) call blocking.
fn gb_chat_controls(app: &mut App, ui: &mut egui::Ui, shown: &Shown) {
    let palette = app.palette;
    let locale = app.locale;
    let id = shown.id.as_str();
    let has_custom_privacy = !app.settings.gb.chat_privacy_for(id).is_default();
    let media_hidden = app
        .settings
        .gb
        .media_visibility_for_account(&app.account().id, id)
        .hide_in_chat;
    let dl_policy = app.settings.gb.download_rules.policy_for(id);
    let call_block = app.settings.gb.blocked_callers.get(id).copied();

    Frame::new()
        .fill(palette.surface.gamma_multiply(0.6))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;

            // (9)/(10) Per-chat privacy dialog button
            ui.horizontal(|ui| {
                theme::icon(
                    ui,
                    Icon::Shield,
                    15.0,
                    if has_custom_privacy {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                );
                let label = crate::i18n::gettext(locale, "Chat privacy");
                theme::text(ui, label.as_ref(), theme::regular(13.0), palette.text);
                if has_custom_privacy {
                    theme::text(
                        ui,
                        crate::i18n::gettext(locale, "Custom"),
                        theme::medium(11.0),
                        palette.accent,
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if theme::soft_button(
                        ui,
                        &palette,
                        None,
                        &crate::i18n::gettext(locale, "Configure…"),
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::GbOpenChatPrivacy(id.to_owned()));
                    }
                });
            });

            // (41) Per-chat media visibility toggle
            ui.horizontal(|ui| {
                theme::icon(
                    ui,
                    if media_hidden {
                        Icon::EyeOff
                    } else {
                        Icon::Eye
                    },
                    15.0,
                    if media_hidden {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                );
                let mut hide = media_hidden;
                theme::text(
                    ui,
                    crate::i18n::gettext(locale, "Hide media in this chat"),
                    theme::regular(13.0),
                    palette.text,
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if widgets::switch(ui, &mut hide).changed() {
                        app.actions
                            .push(Action::GbToggleChatMediaHidden(id.to_owned()));
                    }
                });
            });

            // (42) Per-chat download policy ComboBox
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Download, 15.0, palette.secondary);
                theme::text(
                    ui,
                    crate::i18n::gettext(locale, "Downloads"),
                    theme::regular(13.0),
                    palette.text,
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let current = crate::i18n::gettext(locale, dl_policy.label());
                    egui::ComboBox::from_id_salt(("gb-chat-dl-policy", id))
                        .selected_text(theme::hint_text(
                            ui,
                            current.as_ref(),
                            theme::regular(13.0),
                            palette.text,
                        ))
                        .width(164.0)
                        .show_ui(ui, |ui| {
                            for policy in crate::gb::ChatDownloadPolicy::ALL {
                                let label = crate::i18n::gettext(locale, policy.label());
                                let item = theme::hint_text(
                                    ui,
                                    label.as_ref(),
                                    theme::regular(13.0),
                                    palette.text,
                                );
                                if ui.selectable_label(policy == dl_policy, item).clicked()
                                    && policy != dl_policy
                                {
                                    app.actions.push(Action::GbSetChatDownloadPolicy(
                                        id.to_owned(),
                                        policy,
                                    ));
                                }
                            }
                        });
                });
            });

            // (11) Per-contact call blocker ComboBox (DMs only)
            if !shown.group && !shown.channel {
                ui.horizontal(|ui| {
                    theme::icon(
                        ui,
                        Icon::PhoneOff,
                        15.0,
                        if call_block.is_some() {
                            palette.danger
                        } else {
                            palette.secondary
                        },
                    );
                    theme::text(
                        ui,
                        crate::i18n::gettext(locale, "Incoming calls"),
                        theme::regular(13.0),
                        palette.text,
                    );
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let selected_label = match call_block {
                            None => crate::i18n::gettext(locale, "Allow"),
                            Some(action) => crate::i18n::gettext(locale, action.label()),
                        };
                        egui::ComboBox::from_id_salt(("gb-chat-call-block", id))
                            .selected_text(theme::hint_text(
                                ui,
                                selected_label.as_ref(),
                                theme::regular(13.0),
                                palette.text,
                            ))
                            .width(164.0)
                            .show_ui(ui, |ui| {
                                let allow_label = crate::i18n::gettext(locale, "Allow");
                                let allow_item = theme::hint_text(
                                    ui,
                                    allow_label.as_ref(),
                                    theme::regular(13.0),
                                    palette.text,
                                );
                                if ui.selectable_label(call_block.is_none(), allow_item).clicked()
                                    && call_block.is_some()
                                {
                                    app.actions
                                        .push(Action::GbSetCallBlock(id.to_owned(), None));
                                }
                                for action in crate::gb::CallBlockAction::ALL {
                                    let label = crate::i18n::gettext(locale, action.label());
                                    let item = theme::hint_text(
                                        ui,
                                        label.as_ref(),
                                        theme::regular(13.0),
                                        palette.text,
                                    );
                                    if ui
                                        .selectable_label(call_block == Some(action), item)
                                        .clicked()
                                        && call_block != Some(action)
                                    {
                                        app.actions.push(Action::GbSetCallBlock(
                                            id.to_owned(),
                                            Some(action),
                                        ));
                                    }
                                }
                            });
                    });
                });
            }
        });
}

/// The group in the info panel. Dropping its sorted rows also drops the
/// search results that index them, even if the query stays the same.
pub(crate) struct MemberList {
    chat: String,
    rows: Vec<(String, String)>,
    query: String,
    /// None shows every row directly. An empty vector means no matches.
    matches: Option<Vec<usize>>,
}

impl MemberList {
    pub(crate) fn new(chat: &str, rows: Vec<(String, String)>) -> Self {
        Self {
            chat: chat.to_owned(),
            rows,
            query: String::new(),
            matches: None,
        }
    }

    /// Scrolling and repainting need only the rows in view, not another
    /// pass over every name and number in the group.
    fn filter(&mut self, query: &str) {
        let typed = query.trim();
        if self.query == typed {
            return;
        }
        self.query = typed.to_owned();
        let needle = crate::util::search_key(typed);
        if needle.is_empty() {
            self.matches = None;
            return;
        }
        let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
        let matches = self.matches.get_or_insert_with(Vec::new);
        matches.clear();
        matches.extend(
            self.rows
                .iter()
                .enumerate()
                .filter(|(_, (id, name))| member_matches(id, name, &needle, &digits))
                .map(|(index, _)| index),
        );
    }

    fn shown(&self) -> usize {
        self.matches.as_ref().map_or(self.rows.len(), Vec::len)
    }

    fn row(&self, position: usize) -> &(String, String) {
        let index = self
            .matches
            .as_ref()
            .map_or(position, |rows| rows[position]);
        &self.rows[index]
    }
}

/// Take the list for the frame rather than clone it. The member rows only
/// push actions; put the list back in `app.info_members` after drawing.
fn take_members(app: &mut App, id: &str) -> MemberList {
    if let Some(list) = app.info_members.take()
        && list.chat == id
    {
        return list;
    }
    let rows = app
        .chat(id)
        .map(|chat| app.participant_list(chat))
        .unwrap_or_default();
    MemberList::new(id, rows)
}

/// What the member rows of a frame asked for: a member's panel, or a change
/// from a member's menu.
#[derive(Default)]
struct MemberPicks {
    open: Option<String>,
    change: Option<(String, crate::group_admin::MemberChange)>,
}

impl MemberPicks {
    /// Pushes the actions asked for in the group `chat`.
    fn apply(self, app: &mut App, chat: &str) {
        if let Some((member, change)) = self.change {
            app.actions.push(match change {
                crate::group_admin::MemberChange::Remove => {
                    Action::ShowDialog(Dialog::ConfirmRemoveMember {
                        chat: chat.to_owned(),
                        member,
                    })
                }
                change => Action::ChangeGroupMember {
                    chat: chat.to_owned(),
                    member,
                    change,
                },
            });
        }
        if let Some(member) = self.open
            && Some(member.as_str()) != app.me.as_deref()
        {
            app.actions.push(Action::OpenInfo(member));
        }
    }
}

/// What every member row of a group shares: who its admins are and which of
/// the ids are ours, read once per frame.
struct MemberRoles {
    roles: crate::group_admin::Roles,
    ours: Vec<String>,
}

impl MemberRoles {
    fn of(app: &App, chat: &str) -> Self {
        Self {
            roles: app
                .chat(chat)
                .map(crate::group_admin::Roles::of)
                .unwrap_or_default(),
            ours: app.our_ids().into_iter().map(str::to_owned).collect(),
        }
    }
}

/// One member's row: their picture and name, the Group admin tag, and the
/// menu of changes we may make to them, from its button or a right-click.
/// A click opens their own panel. It is a pointer and accessibility target,
/// like a chat row, not a Tab stop.
fn member_row(
    app: &mut App,
    ui: &mut egui::Ui,
    shared: &MemberRoles,
    member: &str,
    name: &str,
    picks: &mut MemberPicks,
) {
    let palette = app.palette;
    let locale = app.locale;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), MEMBER_ROW), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let admin = shared.roles.is_admin(member);
    let ours: Vec<&str> = shared.ours.iter().map(String::as_str).collect();
    let changes = shared.roles.changes(member, &ours);
    // The menu's button sits at the row's end, over the row.
    let more = (!changes.is_empty()).then(|| {
        let spot = Rect::from_center_size(
            pos2(rect.right() - 14.0, rect.center().y),
            Vec2::splat(24.0),
        );
        let more = ui
            .interact(
                spot,
                ui.scope_id().with(("member-menu", member)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let label = crate::i18n::gettext(locale, "Options for {name}").replace("{name}", name);
        more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        #[cfg(any(test, feature = "demo"))]
        {
            ui.ctx()
                .data_mut(|data| data.insert_temp(member_menu_id(member), spot));
            if app.open_member_menu.as_deref() == Some(member) {
                egui::Popup::open_id(ui.ctx(), more.id.with("popup"));
            }
        }
        more
    });
    #[cfg(any(test, feature = "demo"))]
    ui.ctx()
        .data_mut(|data| data.insert_temp(member_row_id(member), rect));
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter().rect_filled(rect, 6.0, palette.surface_hover);
        }
        let picture = app.avatar(member);
        let avatar = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 16.0, rect.center().y),
            egui::Vec2::splat(24.0),
        );
        widgets::paint_avatar(
            ui,
            &palette,
            avatar,
            name.trim_start_matches('~'),
            member,
            picture.as_deref(),
        );
        // The end of the row: the admin tag and the menu button.
        let mut end = rect.right() - 4.0;
        if let Some(more) = &more {
            let color = if more.hovered() {
                palette.text
            } else {
                palette.secondary
            };
            if more.hovered() {
                ui.painter()
                    .circle_filled(more.rect.center(), 12.0, palette.surface_active);
            }
            theme::paint_icon(ui, Icon::Ellipsis, more.rect, 16.0, color);
            end = more.rect.left() - 4.0;
        }
        if admin {
            let tag = widgets::line(
                ui,
                &crate::i18n::gettext(locale, "Group admin"),
                theme::regular(11.5),
                palette.accent,
                90.0,
                1,
            );
            let pill = Rect::from_min_size(
                pos2(
                    end - tag.size().x - 12.0,
                    rect.center().y - tag.size().y / 2.0 - 2.0,
                ),
                tag.size() + vec2(12.0, 4.0),
            );
            ui.painter()
                .rect_filled(pill, 6.0, palette.accent.gamma_multiply(0.14));
            tag.paint(ui, pill.min + vec2(6.0, 2.0), palette.accent);
            end = pill.left() - 6.0;
        }
        let line = widgets::line(
            ui,
            name,
            theme::regular(13.0),
            palette.text,
            (end - rect.left() - 34.0).max(20.0),
            1,
        );
        line.paint(
            ui,
            egui::pos2(rect.left() + 34.0, rect.center().y - line.size().y / 2.0),
            palette.text,
        );
    }
    // The menu opens from its button or a right-click on the row.
    if let Some(more) = &more {
        let pick = |ui: &mut fastframe_ui::MenuUi<'_>| member_menu(ui, locale, &changes);
        let from_button = fastframe_ui::Menu::new()
            .id(more.id.with("popup"))
            .show(more, pick)
            .flatten();
        let from_row = fastframe_ui::Menu::new()
            .show_context(&response, pick)
            .flatten();
        if let Some(change) = from_button.or(from_row) {
            picks.change = Some((member.to_owned(), change));
        }
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        picks.open = Some(member.to_owned());
    }
}

/// The group's members: Add members and the invite link, then the first
/// [`MEMBERS_SHOWN`] in the panel's own scroll, each opening their own panel,
/// and View all for the Members page when there are more.
fn members(app: &mut App, ui: &mut egui::Ui, shown: &Shown) {
    let palette = app.palette;
    let locale = app.locale;
    let id = shown.id.as_str();
    let members = take_members(app, id);
    let heading = crate::i18n::gettext(app.locale, "Members ({})")
        .replace("{}", &members.rows.len().to_string());
    theme::text(ui, heading, theme::medium(12.5), palette.secondary);
    ui.add_space(4.0);
    if shown.can_add {
        let label = crate::i18n::gettext(locale, "Add members");
        let response = nav_row(app, ui, Icon::UserPlus, &label, ADD_MEMBERS_STOP);
        ui.ctx()
            .data_mut(|data| data.insert_temp(add_members_row_id(), response.rect));
        if response.clicked() {
            app.actions
                .push(Action::ShowDialog(Dialog::AddGroupMembers(id.to_owned())));
        }
    }
    if shown.can_share_link {
        invite_link(app, ui, id, shown.can_manage);
        ui.add_space(4.0);
    }
    let shared = MemberRoles::of(app, id);
    let mut picks = MemberPicks::default();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (member, name) in members.rows.iter().take(MEMBERS_SHOWN) {
            member_row(app, ui, &shared, member, name, &mut picks);
        }
    });
    let more = members.rows.len().saturating_sub(MEMBERS_SHOWN);
    app.info_members = Some(members);
    if more > 0 {
        ui.add_space(4.0);
        let label = crate::i18n::ngettext(
            app.locale,
            "View all ({} more)",
            "View all ({} more)",
            more as u32,
        )
        .replace("{}", &more.to_string());
        let response = nav_row(app, ui, Icon::Users, &label, VIEW_MEMBERS_STOP);
        if app.info_focus == Some(InfoFocus::MembersRow) {
            app.info_focus = None;
            response.request_focus();
        }
        ui.ctx()
            .data_mut(|data| data.insert_temp(view_members_id(), response.rect));
        if response.clicked() {
            app.actions.push(Action::ShowInfo(InfoView::Members));
        }
    }
    picks.apply(app, id);
}

/// Whether the member `id` named `name` matches `needle`, the `search_key` of
/// what was typed: by name, or by the digits of their number.
fn member_matches(id: &str, name: &str, needle: &str, digits: &str) -> bool {
    crate::util::search_matches(&crate::util::search_key(name), needle)
        || (!digits.is_empty()
            && crate::model::phone_of(id).is_some_and(|phone| phone.contains(digits)))
}

/// Every member of a group, as WhatsApp's own "View all" lists them: a
/// search over their names and numbers, then the list, which fills the
/// panel and draws only the rows in view.
fn members_view(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    let palette = app.palette;
    let locale = app.locale;
    let back = crate::i18n::gettext(locale, "Back");
    let title = crate::i18n::gettext(locale, "Members");
    let focus_back = app.info_focus == Some(InfoFocus::Back);
    if focus_back {
        app.info_focus = None;
    }
    header(
        app,
        ui,
        Icon::ChevronLeft,
        &back,
        &title,
        Action::ShowInfo(InfoView::Overview),
        focus_back,
    );
    let mut members = take_members(app, chat);
    let shared = MemberRoles::of(app, chat);
    let mut picks = MemberPicks::default();
    Frame::new()
        .inner_margin(Margin {
            left: MARGIN as i8,
            right: MARGIN as i8,
            top: 12,
            bottom: 0,
        })
        .show(ui, |ui| {
            let hint = crate::i18n::gettext(locale, "Search name or number");
            let width = ui.available_width();
            let mut search = std::mem::take(&mut app.info_member_search);
            widgets::search_field(
                ui,
                locale,
                &palette,
                member_search_id(),
                &mut search,
                &hint,
                width,
            )
            .tab_stop(Stop::InfoControl(MEMBER_SEARCH_STOP));
            app.info_member_search = search;
        });
    ui.add_space(8.0);
    members.filter(&app.info_member_search);
    let shown = members.shown();
    #[cfg(any(test, feature = "demo"))]
    ui.ctx()
        .data_mut(|data| data.insert_temp(member_matches_id(), shown));
    if shown == 0 {
        Frame::new()
            .inner_margin(Margin::symmetric(MARGIN as i8, 4))
            .show(ui, |ui| {
                theme::text(
                    ui,
                    crate::i18n::gettext(locale, "No matching contacts"),
                    theme::regular(13.0),
                    palette.secondary,
                );
            });
    } else {
        // `show_rows` reads the spacing from outside its closure.
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt(("group-members", chat))
            .auto_shrink([false, false])
            .show_rows(ui, MEMBER_ROW, shown, |ui, range| {
                Frame::new()
                    .inner_margin(Margin::symmetric(MARGIN as i8, 0))
                    .show(ui, |ui| {
                        for position in range {
                            let (member, name) = members.row(position);
                            member_row(app, ui, &shared, member, name, &mut picks);
                        }
                    });
            });
    }
    app.info_members = Some(members);
    picks.apply(app, chat);
}

/// The groups `person` shares with us, by name, as `(id, name)`: those whose
/// member list includes them and us. Groups we left are not shared any more,
/// and a locked group stays in the locked folder rather than showing here.
fn groups_in_common(app: &App, person: &str) -> Vec<(String, String)> {
    let ours = app.our_ids();
    let mut groups: Vec<(String, String)> = app
        .chats
        .iter()
        .filter(|chat| chat.is_group() && !chat.left && !chat.locked)
        // A member list without us is a group we are out of, however we got
        // out of it.
        .filter(|chat| {
            let has = |id: &str| chat.participants.iter().any(|member| member == id);
            has(person) && ours.iter().copied().any(has)
        })
        .map(|chat| (chat.id.clone(), app.chat_title(chat)))
        .collect();
    groups.sort_by_key(|(_, name)| name.to_lowercase());
    groups
}

/// The groups in common with `person`, each opening its chat: the first
/// [`COMMON_GROUPS_SHOWN`] in the panel's own scroll, and View all, which
/// shows the rest in place.
fn common_groups(app: &mut App, ui: &mut egui::Ui, groups: &[(String, String)]) {
    let palette = app.palette;
    theme::text(
        ui,
        crate::i18n::ngettext(
            app.locale,
            "{} group in common",
            "{} groups in common",
            groups.len() as u32,
        )
        .replace("{}", &groups.len().to_string()),
        theme::medium(12.5),
        palette.secondary,
    );
    ui.add_space(4.0);
    let expanded = app.info_expanded.common_groups;
    let listed = if expanded {
        groups.len()
    } else {
        groups.len().min(COMMON_GROUPS_SHOWN)
    };
    let mut open = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, (group, name)) in groups.iter().take(listed).enumerate() {
            // The id comes from the group alone, not its place in the list,
            // so focus stays with the group when the list reorders.
            let size = egui::vec2(ui.available_width(), MEMBER_ROW);
            let (_, rect) = ui.allocate_space(size);
            let id = ui.make_persistent_id(group);
            let response = ui.interact(rect, id, egui::Sense::click());
            let slot = u8::try_from(index).unwrap_or(u8::MAX);
            let stop = Stop::InfoControl(GROUPS_STOP.saturating_add(slot));
            let response = response.tab_stop(stop);
            if app.info_focus == Some(InfoFocus::CommonGroup(index)) {
                app.info_focus = None;
                response.request_focus();
            }
            theme::reveal_focus(&response);
            theme::focus_outline(ui, response.id, rect, 6.0);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if ui.is_rect_visible(rect) {
                if response.hovered() {
                    ui.painter().rect_filled(rect, 6.0, palette.surface_hover);
                }
                let picture = app.avatar(group);
                let avatar = egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 16.0, rect.center().y),
                    egui::Vec2::splat(24.0),
                );
                widgets::paint_avatar(ui, &palette, avatar, name, group, picture.as_deref());
                let line = widgets::line(
                    ui,
                    name,
                    theme::regular(13.0),
                    palette.text,
                    (rect.width() - 38.0).max(20.0),
                    1,
                );
                line.paint(
                    ui,
                    egui::pos2(rect.left() + 34.0, rect.center().y - line.size().y / 2.0),
                    palette.text,
                );
            }
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                open = Some(group.clone());
            }
        }
    });
    let more = groups.len() - listed;
    if more > 0 {
        ui.add_space(4.0);
        let label = crate::i18n::ngettext(
            app.locale,
            "View all ({} more)",
            "View all ({} more)",
            more as u32,
        )
        .replace("{}", &more.to_string());
        let slot = u8::try_from(listed).unwrap_or(u8::MAX);
        let response = nav_row(
            app,
            ui,
            Icon::Users,
            &label,
            GROUPS_STOP.saturating_add(slot),
        );
        ui.ctx()
            .data_mut(|data| data.insert_temp(view_common_groups_id(), response.rect));
        if response.clicked() {
            app.info_expanded.common_groups = true;
            // The keyboard moves on to the first group it brought in.
            if response.has_focus() {
                app.info_focus = Some(InfoFocus::CommonGroup(listed));
            }
        }
    }
    if let Some(group) = open {
        app.actions
            .extend([Action::OpenChat(group), Action::CloseInfo]);
    }
}

/// The "Media, links and docs" row: its count once the listing is in, a
/// chevron, and the newest pictures under it. The row opens the media view;
/// a picture goes to its message.
fn media_row(app: &mut App, ui: &mut egui::Ui, chat: &str, overlay: bool) {
    let palette = app.palette;
    // Taken for the frame rather than cloned: the cells only push actions.
    let listing = app.info_media.take();
    let uris = std::mem::take(&mut app.info_uris);
    let shown = listing.as_ref().filter(|media| media.chat == chat);
    let count = shown.map(|media| {
        (
            media.media.len() + media.docs.len() + media.links.len(),
            media.truncated(),
        )
    });
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let response = response.tab_stop(Stop::InfoControl(MEDIA_ROW_STOP));
    if app.info_focus == Some(InfoFocus::MediaRow) {
        app.info_focus = None;
        response.request_focus();
    }
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, 6.0);
    let title = media_title(app);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &title));
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            // The label sits on the panel's margin, in line with the members
            // header and the pictures under it; the highlight reaches past.
            ui.painter()
                .rect_filled(rect.expand2(vec2(6.0, 0.0)), 6.0, palette.surface_hover);
        }
        theme::paint_text(
            ui,
            pos2(rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            &title,
            theme::regular(13.5),
            palette.secondary,
        );
        let chevron = Rect::from_center_size(
            pos2(rect.right() - 15.0, rect.center().y),
            Vec2::splat(18.0),
        );
        theme::paint_icon(ui, Icon::ChevronRight, chevron, 18.0, palette.dim);
        if let Some((count, cut)) = count {
            // A "+" says the lists were cut, so the count is a floor.
            let count = if cut {
                crate::i18n::gettext(app.locale, "{}+").replace("{}", &count.to_string())
            } else {
                count.to_string()
            };
            theme::paint_text(
                ui,
                pos2(chevron.left() - 2.0, rect.center().y),
                Align2::RIGHT_CENTER,
                &count,
                theme::regular(13.0),
                palette.dim,
            );
        }
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        app.actions
            .push(Action::ShowInfo(InfoView::Media(MediaTab::Media)));
    }
    if app.info_media_failed {
        failure_line(app, ui);
    }
    if let Some(media) = shown
        && !media.media.is_empty()
    {
        if app
            .settings
            .gb
            .media_visibility_for_account(&app.account().id, chat)
            .hide_in_chat
        {
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::EyeOff, 13.0, palette.accent);
                theme::text(
                    ui,
                    crate::i18n::gettext(app.locale, "Media hidden in this chat"),
                    theme::regular(11.5),
                    palette.secondary,
                );
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Eye),
                    &crate::i18n::gettext(app.locale, "Show media"),
                    false,
                )
                .clicked()
                {
                    app.actions
                        .push(Action::GbToggleChatMediaHidden(chat.to_owned()));
                }
            });
            ui.add_space(4.0);
        }
        let cell = ((ui.available_width() - 2.0 * GAP) / 3.0).min(110.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (index, message) in media.media.iter().take(3).enumerate() {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                media_cell(
                    app,
                    ui,
                    rect,
                    response,
                    message,
                    uris.get(index).map(String::as_str),
                    overlay,
                );
            }
        });
    }
    app.info_uris = uris;
    app.info_media = listing;
}

/// Says the listing could not be made, with a button that asks again.
fn failure_line(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.horizontal_wrapped(|ui| {
        theme::text(
            ui,
            crate::i18n::gettext(app.locale, "Could not list the media."),
            theme::regular(12.5),
            palette.dim,
        );
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Refresh),
            &crate::i18n::gettext(app.locale, "Try again"),
            false,
        )
        .tab_stop(Stop::InfoControl(RETRY_STOP))
        .clicked()
        {
            app.actions.push(Action::RetryInfoMedia);
        }
    });
}

/// The media view: a back header, the three tabs, and the tab's list.
fn media_view(app: &mut App, ui: &mut egui::Ui, chat: &str, tab: MediaTab, overlay: bool) {
    let palette = app.palette;
    let back = crate::i18n::gettext(app.locale, "Back");
    let title = media_title(app);
    let focus_back = app.info_focus == Some(InfoFocus::Back);
    if focus_back {
        app.info_focus = None;
    }
    header(
        app,
        ui,
        Icon::ChevronLeft,
        &back,
        &title,
        Action::ShowInfo(InfoView::Overview),
        focus_back,
    );
    // Taken for the frame rather than cloned: the rows only push actions.
    let listing = app.info_media.take();
    let uris = std::mem::take(&mut app.info_uris);
    let shown = listing.as_ref().filter(|media| media.chat == chat);
    Frame::new()
        .inner_margin(Margin::symmetric(MARGIN as i8, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (index, choice) in [MediaTab::Media, MediaTab::Docs, MediaTab::Links]
                    .into_iter()
                    .enumerate()
                {
                    let count = shown.map_or(0, |media| match choice {
                        MediaTab::Media => media.media.len(),
                        MediaTab::Docs => media.docs.len(),
                        MediaTab::Links => media.links.len(),
                    });
                    let label = tab_label(app, choice);
                    if widgets::filter_chip(ui, &palette, &label, count, choice == tab)
                        .tab_stop(Stop::InfoControl(TAB_STOP + index as u8))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        app.actions.push(Action::ShowInfo(InfoView::Media(choice)));
                    }
                }
            });
        });
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().top(),
        Stroke::new(1.0, palette.outline),
    );
    match shown {
        Some(media) => {
            let cut = match tab {
                MediaTab::Media => media.media_truncated,
                MediaTab::Docs => media.docs_truncated,
                MediaTab::Links => media.links_truncated,
            };
            if cut {
                truncated_note(app, ui);
            }
            match tab {
                MediaTab::Media => media_grid(app, ui, media, &uris, overlay),
                MediaTab::Docs => docs_list(app, ui, media, overlay),
                MediaTab::Links => links_list(app, ui, media),
            }
        }
        None if app.info_media_failed => {
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space(MARGIN);
                failure_line(app, ui);
            });
        }
        None if app.info_media_pending => {
            ui.add_space(32.0);
            ui.vertical_centered(|ui| theme::spinner(ui, 22.0, palette.secondary));
        }
        None => {}
    }
    app.info_uris = uris;
    app.info_media = listing;
}

/// The chat's pictures and videos, newest first, in square cells as wide as
/// the panel allows. Only the rows on screen are laid out, so only their
/// thumbnails are decoded.
fn media_grid(
    app: &mut App,
    ui: &mut egui::Ui,
    listing: &ChatMedia,
    uris: &[String],
    overlay: bool,
) {
    let palette = app.palette;
    if listing.media.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Image,
            &crate::i18n::gettext(app.locale, "No media"),
            &crate::i18n::gettext(
                app.locale,
                "Photos and videos shared in this chat will show here.",
            ),
        );
        return;
    }
    let width = ui.available_width() - 2.0 * MARGIN;
    let columns = if width >= 4.0 * 84.0 + 3.0 * GAP {
        4
    } else {
        3
    };
    let cell = (width - (columns - 1) as f32 * GAP) / columns as f32;
    let rows = listing.media.len().div_ceil(columns);
    ui.add_space(6.0);
    // `show_rows` reads the spacing from outside its closure.
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    egui::ScrollArea::vertical()
        .id_salt(("info-media-grid", listing.chat.as_str()))
        .auto_shrink([false, false])
        .show_rows(ui, cell + GAP, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    ui.add_space(MARGIN);
                    for column in 0..columns {
                        let index = row * columns + column;
                        let Some(message) = listing.media.get(index) else {
                            break;
                        };
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(cell), Sense::click());
                        media_cell(
                            app,
                            ui,
                            rect,
                            response,
                            message,
                            uris.get(index).map(String::as_str),
                            overlay,
                        );
                    }
                });
            }
        });
}

/// One square picture or video: renders full downloaded resolution when
/// available (falling back to the archived preview), opens directly in the
/// lightbox / video player on click (auto-downloading first if needed), and
/// offers "Go to message" on right-click.
fn media_cell(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    response: egui::Response,
    message: &Message,
    uri: Option<&str>,
    overlay: bool,
) {
    let palette = app.palette;
    let locale = app.locale;
    let hidden_masked = app
        .settings
        .gb
        .media_visibility_for_account(&app.account().id, &message.chat)
        .hide_in_chat
        && !app
            .gb
            .revealed_hidden_media
            .contains(&(message.chat.clone(), message.id.clone()));
    if hidden_masked {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                crate::i18n::gettext(locale, "Hidden media, click to reveal"),
            )
        });
        if ui.is_rect_visible(rect) {
            ui.painter().rect_filled(rect, 6.0, palette.surface);
            ui.painter().rect_stroke(
                rect,
                6.0,
                Stroke::new(1.0, palette.outline),
                egui::StrokeKind::Inside,
            );
            let icon_rect = if rect.height() >= 60.0 {
                Rect::from_center_size(rect.center() - vec2(0.0, 8.0), Vec2::splat(20.0))
            } else {
                rect
            };
            theme::paint_icon(ui, Icon::EyeOff, icon_rect, 18.0, palette.secondary);
            if rect.height() >= 60.0 {
                theme::paint_text(
                    ui,
                    rect.center() + vec2(0.0, 14.0),
                    Align2::CENTER_CENTER,
                    crate::i18n::gettext(locale, "Hidden").as_ref(),
                    theme::regular(11.0),
                    palette.secondary,
                );
            }
            if response.hovered() {
                ui.painter()
                    .rect_filled(rect, 6.0, Color32::from_white_alpha(20));
            }
        }
        if response
            .on_hover_text(crate::i18n::gettext(locale, "Click to reveal").as_ref())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            app.actions.push(Action::GbRevealHiddenMedia {
                chat: message.chat.clone(),
                message: message.id.clone(),
            });
        }
        return;
    }
    let video = matches!(message.content, Content::Video { .. });
    let seconds = match &message.content {
        Content::Video { seconds, .. } => *seconds,
        _ => None,
    };
    let media_ref = message.content.media();
    let local_path = media_ref
        .and_then(|media| media.path.as_ref())
        .filter(|path| path.is_file())
        .cloned();
    let is_downloading = media_ref
        .is_some_and(|media| matches!(media.state, crate::model::MediaState::Downloading));

    // When auto-download allows photos, sharpen visible undownloaded photo tiles
    // automatically instead of leaving them as blurry 32px previews.
    if !video
        && local_path.is_none()
        && !is_downloading
        && ui.is_rect_visible(rect)
        && let Some(media) = media_ref
        && matches!(media.state, crate::model::MediaState::Idle)
        && !media.view_once
        && app.is_connected()
        && app.settings.gb.download_rules.allows_auto(
            app.account().settings.auto_download,
            &message.chat,
            crate::gb::DownloadMediaKind::Photo,
            media.size,
        )
    {
        app.actions.push(Action::Download {
            chat: message.chat.clone(),
            message: message.id.clone(),
            card: None,
            manual: false,
        });
    }

    let stamp = crate::util::chat_stamp(locale, message.timestamp);
    response.widget_info(|| {
        let what = if video {
            crate::i18n::gettext(locale, "Video")
        } else {
            crate::i18n::gettext(locale, "Photo")
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{what}, {stamp}"))
    });
    if ui.is_rect_visible(rect) {
        if !thumbnail(ui, &palette, rect, message, uri) {
            ui.painter().rect_filled(rect, 6.0, palette.surface);
            let icon = if video { Icon::Video } else { Icon::Image };
            theme::paint_icon(ui, icon, rect, 22.0, palette.dim);
        }
        if is_downloading {
            let disc = Rect::from_center_size(rect.center(), Vec2::splat(30.0));
            ui.painter()
                .circle_filled(disc.center(), 15.0, Color32::from_black_alpha(150));
            let frac = app
                .download_progress
                .get(&message.chat)
                .and_then(|map| map.get(&message.id))
                .map(|pct| f32::from(*pct) / 100.0);
            theme::paint_progress(ui, disc, 18.0, frac, Color32::WHITE);
        } else if video {
            let disc = Rect::from_center_size(rect.center(), Vec2::splat(30.0));
            ui.painter()
                .circle_filled(disc.center(), 15.0, Color32::from_black_alpha(140));
            theme::paint_icon(
                ui,
                if local_path.is_some() {
                    Icon::Play
                } else {
                    Icon::Download
                },
                disc,
                14.0,
                Color32::WHITE,
            );
            if let Some(seconds) = seconds {
                let galley = ui.painter().layout_no_wrap(
                    crate::util::duration(seconds),
                    theme::medium(11.0),
                    Color32::WHITE,
                );
                let pad = vec2(4.0, 2.0);
                let label = Rect::from_min_max(
                    rect.max - galley.size() - pad * 2.0 - Vec2::splat(4.0),
                    rect.max - Vec2::splat(4.0),
                );
                ui.painter()
                    .rect_filled(label, 3.0, Color32::from_black_alpha(140));
                ui.painter().galley(label.min + pad, galley, Color32::WHITE);
            }
        } else if local_path.is_none() {
            // Subtle badge on undownloaded photos so users know one click fetches full HD.
            let badge = Rect::from_center_size(
                pos2(rect.right() - 14.0, rect.bottom() - 14.0),
                Vec2::splat(20.0),
            );
            ui.painter()
                .circle_filled(badge.center(), 10.0, Color32::from_black_alpha(140));
            theme::paint_icon(ui, Icon::Download, badge, 11.0, Color32::WHITE);
        }
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, 6.0, Color32::from_white_alpha(24));
        }
    }

    let open_media = |app: &mut App| {
        if video {
            if let Some(path) = local_path.clone() {
                app.actions.push(Action::ExpandVideo {
                    message: message.id.clone(),
                    path,
                });
            } else {
                app.actions
                    .push(Action::PlayVideoWhenDownloaded(message.id.clone()));
                app.actions.push(Action::Download {
                    chat: message.chat.clone(),
                    message: message.id.clone(),
                    card: None,
                    manual: true,
                });
            }
        } else if let Some(path) = local_path.clone() {
            app.actions.push(Action::PreviewImage {
                path,
                chat: message.chat.clone(),
                message: message.id.clone(),
                card: None,
            });
        } else {
            app.actions.push(Action::OpenImageWhenDownloaded {
                chat: message.chat.clone(),
                message: message.id.clone(),
            });
            app.actions.push(Action::Download {
                chat: message.chat.clone(),
                message: message.id.clone(),
                card: None,
                manual: true,
            });
        }
    };

    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        open_media(app);
    }

    let open_lbl = if local_path.is_some() {
        crate::i18n::gettext(locale, "Open")
    } else {
        crate::i18n::gettext(locale, "Download and open")
    };
    let goto_lbl = crate::i18n::gettext(locale, "Go to message");
    egui::Popup::context_menu(&response)
        .width(widgets::menu_width(
            ui,
            &[open_lbl.as_ref(), goto_lbl.as_ref()],
            true,
        ))
        .frame(widgets::menu_frame(&palette))
        .show(|ui| {
            if widgets::menu_item(
                ui,
                &palette,
                Some(if local_path.is_some() {
                    Icon::Maximize
                } else {
                    Icon::Download
                }),
                open_lbl.as_ref(),
            ) {
                open_media(app);
            }
            if widgets::menu_item(ui, &palette, Some(Icon::MessageCircle), goto_lbl.as_ref()) {
                go_to(app, message, overlay);
            }
        });
}

/// Goes to a listed message. Over a narrow chat or full-view info panel the
/// panel would hide the message, so close the info view first.
fn go_to(app: &mut App, message: &Message, overlay: bool) {
    app.actions.push(Action::OpenMessage {
        chat: message.chat.clone(),
        message: message.id.clone(),
    });
    if overlay || app.settings.info_full_view {
        app.actions.push(Action::CloseInfo);
    }
}

/// Paints the message's preview cropped to fill `rect`, and reports whether
/// there was one. Prefers the full downloaded image file when present on disk
/// so Contact/Group Info shows crisp previews instead of blurry 32px stubs;
/// falls back to the archived JPEG preview until the full file is downloaded.
fn thumbnail(
    ui: &egui::Ui,
    palette: &theme::Palette,
    rect: Rect,
    message: &Message,
    uri: Option<&str>,
) -> bool {
    let image = match (&message.content, &message.thumbnail, uri) {
        (Content::Image { media, .. }, _, _)
            if media.path.as_deref().is_some_and(std::path::Path::is_file) =>
        {
            let path = media.path.as_deref().expect("checked");
            widgets::file_image(ui, path)
        }
        (_, Some(bytes), Some(uri)) => {
            crate::image_cache::include(ui.ctx(), uri, bytes);
            egui::Image::new(uri.to_owned())
        }
        _ => return false,
    };
    // The texture's shape is known once it is decoded; until then the cell
    // is a plain surface rather than a stretched placeholder.
    let Ok(egui::load::TexturePoll::Ready { texture }) = image.load_for_size(ui.ctx(), rect.size())
    else {
        ui.painter().rect_filled(rect, 6.0, palette.surface);
        return true;
    };
    // Cover the square: the longer side is cropped at both ends.
    let (width, height) = (texture.size.x.max(1.0), texture.size.y.max(1.0));
    let uv = if width > height {
        let cut = (1.0 - height / width) / 2.0;
        Rect::from_min_max(pos2(cut, 0.0), pos2(1.0 - cut, 1.0))
    } else {
        let cut = (1.0 - width / height) / 2.0;
        Rect::from_min_max(pos2(0.0, cut), pos2(1.0, 1.0 - cut))
    };
    image.uv(uv).corner_radius(6.0).paint_at(ui, rect);
    true
}

/// The chat's documents, newest first: a file icon, the name, and its
/// pages, size and day. A row goes to its message.
fn docs_list(app: &mut App, ui: &mut egui::Ui, listing: &ChatMedia, overlay: bool) {
    use crate::pdf_viewer::FileCategory;
    let palette = app.palette;
    if listing.docs.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::FileText,
            &crate::i18n::gettext(app.locale, "No documents"),
            &crate::i18n::gettext(app.locale, "Files shared in this chat will show here."),
        );
        return;
    }

    let filter_id = egui::Id::unique(("info-docs-filter", listing.chat.as_str()));
    let mut active_filter = ui
        .ctx()
        .data(|d| d.get_temp::<u8>(filter_id))
        .unwrap_or(0);

    Frame::new()
        .inner_margin(Margin::symmetric(MARGIN as i8, 8))
        .show(ui, |ui| {
            widgets::chip_scroll_row(ui, "info-docs-chips", |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (idx, label) in [
                        (0u8, "All"),
                        (1, "PDF"),
                        (2, "Docs"),
                        (3, "Archives"),
                        (4, "Other"),
                    ] {
                        let shown = crate::i18n::gettext(app.locale, label);
                        if widgets::chip_button(ui, &palette, shown.as_ref(), active_filter == idx)
                            .clicked()
                        {
                            active_filter = idx;
                            ui.ctx().data_mut(|d| d.insert_temp(filter_id, idx));
                        }
                    }
                });
            });
        });

    let filtered: Vec<&Message> = listing
        .docs
        .iter()
        .filter(|message| {
            let Content::Document {
                media, file_name, ..
            } = &message.content
            else {
                return false;
            };
            let cat = FileCategory::classify(file_name, &media.mime);
            match active_filter {
                1 => cat == FileCategory::Pdf,
                2 => matches!(
                    cat,
                    FileCategory::Document
                        | FileCategory::Spreadsheet
                        | FileCategory::Presentation
                        | FileCategory::CodeText
                ),
                3 => cat == FileCategory::Archive,
                4 => cat == FileCategory::Other,
                _ => true,
            }
        })
        .collect();

    if filtered.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::FileText,
            "No files in this filter",
            "Try switching back to All to see every document shared in this chat.",
        );
        return;
    }

    // `show_rows` reads the spacing from outside its closure.
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt(("info-docs", listing.chat.as_str()))
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, filtered.len(), |ui, range| {
            for message in &filtered[range] {
                let Content::Document {
                    media,
                    file_name,
                    pages,
                    ..
                } = &message.content
                else {
                    continue;
                };
                let cat = FileCategory::classify(file_name, &media.mime);
                let mut detail = Vec::new();
                detail.extend(super::conversation::page_count(app.locale, *pages));
                detail.push(crate::util::bytes(media.size));
                detail.push(crate::util::chat_stamp(app.locale, message.timestamp));

                let (rect, response) = ui
                    .allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
                let jump_rect = Rect::from_center_size(
                    pos2(rect.right() - MARGIN - 14.0, rect.center().y),
                    Vec2::splat(28.0),
                );
                let jump_resp = ui
                    .interact(
                        jump_rect,
                        ui.scope_id().with(("doc-jump", &message.id)),
                        Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(
                        crate::i18n::gettext(app.locale, "Jump to message in chat").as_ref(),
                    );

                if ui.is_rect_visible(rect) {
                    if response.hovered() {
                        ui.painter().rect_filled(rect, 0.0, palette.surface_hover);
                    }
                    let tile = Rect::from_center_size(
                        pos2(rect.left() + MARGIN + 20.0, rect.center().y),
                        Vec2::splat(40.0),
                    );
                    ui.painter()
                        .rect_filled(tile, CornerRadius::same(8), cat.badge_color());
                    ui.painter().text(
                        tile.center(),
                        egui::Align2::CENTER_CENTER,
                        cat.badge(),
                        theme::bold(10.5),
                        egui::Color32::WHITE,
                    );
                    let left = tile.right() + 12.0;
                    let width = (jump_rect.left() - 6.0 - left).max(40.0);
                    let name =
                        widgets::line(ui, file_name, theme::medium(13.5), palette.text, width, 1);
                    name.paint(ui, pos2(left, rect.top() + 12.0), palette.text);
                    let line = widgets::line(
                        ui,
                        &detail.join(" · "),
                        theme::regular(12.0),
                        palette.dim,
                        width,
                        1,
                    );
                    line.paint(ui, pos2(left, rect.top() + 33.0), palette.dim);
                    theme::paint_icon(
                        ui,
                        Icon::MessageCircle,
                        jump_rect,
                        15.0,
                        if jump_resp.hovered() {
                            palette.text
                        } else {
                            palette.secondary
                        },
                    );
                    ui.painter().hline(
                        left..=rect.right() - MARGIN,
                        rect.bottom() - 0.5,
                        Stroke::new(1.0, palette.outline),
                    );
                }

                if jump_resp.clicked() {
                    go_to(app, message, overlay);
                } else if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    if let Some(path) = &media.path
                        && path.is_file()
                    {
                        if crate::pdf_viewer::is_quick_previewable(path) {
                            let sender = if message.from_me {
                                "You".to_owned()
                            } else {
                                message.sender_name.clone().unwrap_or_default()
                            };
                            app.actions.push(Action::OpenDocument {
                                path: path.clone(),
                                file_name: file_name.clone(),
                                chat: listing.chat.clone(),
                                message: message.id.clone(),
                                sender,
                                timestamp: message.timestamp,
                            });
                        } else {
                            app.actions.push(Action::OpenFile(path.clone()));
                        }
                    } else {
                        go_to(app, message, overlay);
                    }
                }
            }
        });
}

/// The web links written in the chat, newest first: the preview's title or
/// the address, and the site. A row opens the address in the browser.
fn links_list(app: &mut App, ui: &mut egui::Ui, listing: &ChatMedia) {
    let palette = app.palette;
    if listing.links.is_empty() {
        widgets::empty_state(
            ui,
            &palette,
            Icon::ExternalLink,
            &crate::i18n::gettext(app.locale, "No links"),
            &crate::i18n::gettext(app.locale, "Links shared in this chat will show here."),
        );
        return;
    }
    // `show_rows` reads the spacing from outside its closure.
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt(("info-links", listing.chat.as_str()))
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, listing.links.len(), |ui, range| {
            for link in &listing.links[range] {
                let title = link.title.as_deref().unwrap_or(&link.url);
                let detail = format!(
                    "{} · {}",
                    domain(&link.url),
                    crate::util::chat_stamp(app.locale, link.timestamp)
                );
                if item_row(app, ui, Icon::ExternalLink, title, &detail).clicked() {
                    app.actions.push(Action::OpenUrl(link.url.clone()));
                }
            }
        });
}

/// One document or link row: an icon in a tile, a title, and a detail line.
/// A pointer and accessibility target, like a chat row, not a Tab stop.
fn item_row(
    app: &mut App,
    ui: &mut egui::Ui,
    icon: Icon,
    title: &str,
    detail: &str,
) -> egui::Response {
    let palette = app.palette;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title}, {detail}"))
    });
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, palette.surface_hover);
        }
        let tile = Rect::from_center_size(
            pos2(rect.left() + MARGIN + 20.0, rect.center().y),
            Vec2::splat(40.0),
        );
        ui.painter().rect_filled(tile, 8.0, palette.surface);
        theme::paint_icon(ui, icon, tile, 20.0, palette.secondary);
        let left = tile.right() + 12.0;
        let width = rect.right() - MARGIN - left;
        let name = widgets::line(ui, title, theme::medium(13.5), palette.text, width, 1);
        name.paint(ui, pos2(left, rect.top() + 12.0), palette.text);
        let line = widgets::line(ui, detail, theme::regular(12.0), palette.dim, width, 1);
        line.paint(ui, pos2(left, rect.top() + 33.0), palette.dim);
        ui.painter().hline(
            left..=rect.right() - MARGIN,
            rect.bottom() - 0.5,
            Stroke::new(1.0, palette.outline),
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Says the open tab's list was cut, above it, when the archive held more
/// than it carries.
fn truncated_note(app: &App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(MARGIN);
        let line = widgets::line(
            ui,
            &crate::i18n::gettext(app.locale, "Only the newest items are listed."),
            theme::regular(12.0),
            palette.dim,
            ui.available_width() - MARGIN,
            2,
        );
        let (rect, _) = ui.allocate_exact_size(line.size(), Sense::hover());
        line.paint(ui, rect.min, palette.dim);
    });
    ui.add_space(4.0);
}

/// A tab's label. The words are short, so each carries the context that
/// tells a translator where it sits.
pub fn tab_label(app: &App, tab: MediaTab) -> String {
    match tab {
        MediaTab::Media => crate::i18n::pgettext(app.locale, "info tab", "Media"),
        MediaTab::Docs => crate::i18n::pgettext(app.locale, "info tab", "Docs"),
        MediaTab::Links => crate::i18n::pgettext(app.locale, "info tab", "Links"),
    }
    .into_owned()
}

/// The host an address opens, without a leading `www.`. It is parsed, not
/// sliced, so userinfo such as `bank.example@` cannot pose as the site.
pub fn domain(url: &str) -> String {
    let parsed = reqwest::Url::parse(url)
        .or_else(|_| reqwest::Url::parse(&format!("https://{url}")))
        .ok();
    match parsed.as_ref().and_then(reqwest::Url::host_str) {
        Some(host) => host.trim_start_matches("www.").to_owned(),
        None => url.to_owned(),
    }
}

/// A link-coloured line of text that does something in the panel, such as
/// the description's Read more.
fn text_link(ui: &mut egui::Ui, palette: &theme::Palette, label: &str, stop: u8) -> egui::Response {
    let line = widgets::line(
        ui,
        label,
        theme::medium(13.0),
        palette.link,
        ui.available_width(),
        1,
    );
    let (rect, response) = ui.allocate_exact_size(line.size(), Sense::click());
    let response = response.tab_stop(Stop::InfoControl(stop));
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect.expand(2.0), 4.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, label));
    if ui.is_rect_visible(rect) {
        line.paint(ui, rect.min, palette.link);
        if response.hovered() {
            let y = rect.bottom() - 1.0;
            ui.painter()
                .hline(rect.x_range(), y, Stroke::new(1.0, palette.link));
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A row that leads somewhere: an icon in a round tile, a label, and a
/// chevron, as the panel's "Group permissions" and "Add members".
fn nav_row(app: &mut App, ui: &mut egui::Ui, icon: Icon, label: &str, stop: u8) -> egui::Response {
    let palette = app.palette;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let response = response.tab_stop(Stop::InfoControl(stop));
    theme::reveal_focus(&response);
    theme::focus_outline(ui, response.id, rect, 6.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect.expand2(vec2(6.0, 0.0)), 6.0, palette.surface_hover);
        }
        let tile =
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(32.0));
        ui.painter()
            .circle_filled(tile.center(), 16.0, palette.accent.gamma_multiply(0.16));
        theme::paint_icon(ui, icon, tile, 17.0, palette.accent);
        let line = widgets::line(
            ui,
            label,
            theme::medium(13.5),
            palette.text,
            rect.width() - 70.0,
            1,
        );
        line.paint(
            ui,
            pos2(tile.right() + 10.0, rect.center().y - line.size().y / 2.0),
            palette.text,
        );
        let chevron = Rect::from_center_size(
            pos2(rect.right() - 15.0, rect.center().y),
            Vec2::splat(18.0),
        );
        theme::paint_icon(ui, Icon::ChevronRight, chevron, 18.0, palette.dim);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The group's invite link: the address, Copy link, and for admins Reset
/// link. It is asked for the first time the row is drawn.
fn invite_link(app: &mut App, ui: &mut egui::Ui, id: &str, can_reset: bool) {
    use crate::group_admin::LinkState;
    let palette = app.palette;
    let locale = app.locale;
    let state = app
        .info_invite
        .as_ref()
        .filter(|(chat, _)| chat == id)
        .map(|(_, state)| state.clone());
    if state.is_none() {
        app.actions.push(Action::FetchInviteLink(id.to_owned()));
    }
    let state = state.unwrap_or(LinkState::Loading);
    let response = ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        ui.painter()
            .circle_filled(tile.center(), 16.0, palette.accent.gamma_multiply(0.16));
        theme::paint_icon(ui, Icon::Link, tile, 17.0, palette.accent);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let title_rect = theme::text(
                ui,
                crate::i18n::gettext(locale, "Invite via link"),
                theme::medium(13.5),
                palette.text,
            )
            .rect;
            if matches!(state, LinkState::Known(_)) {
                let qr_tip = if app.gb.show_invite_qr {
                    crate::i18n::gettext(locale, "Hide QR")
                } else {
                    crate::i18n::gettext(locale, "QR code")
                };
                let qr_rect = Rect::from_center_size(
                    pos2(title_rect.right() + 14.0, title_rect.center().y),
                    vec2(20.0, 18.0),
                );
                let qr_resp =
                    ui.interact(qr_rect, egui::Id::unique(("invite-qr-btn", id)), Sense::click());
                let qr_tint = if app.gb.show_invite_qr {
                    palette.accent
                } else if qr_resp.hovered() {
                    palette.text
                } else {
                    palette.secondary
                };
                if ui.is_rect_visible(qr_rect) {
                    theme::paint_icon(ui, Icon::QrCode, qr_rect, 14.0, qr_tint);
                }
                if qr_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(qr_tip.as_ref())
                    .clicked()
                {
                    app.gb.show_invite_qr = !app.gb.show_invite_qr;
                }
            }
            match &state {
                LinkState::Loading => {
                    ui.horizontal(|ui| {
                        theme::spinner(ui, 12.0, palette.secondary);
                        theme::text(
                            ui,
                            crate::i18n::gettext(locale, "Getting the link…"),
                            theme::regular(12.5),
                            palette.dim,
                        );
                    });
                }
                LinkState::Known(link) => {
                    theme::selectable_text(
                        ui,
                        link.as_str(),
                        theme::regular(12.5),
                        palette.secondary,
                    );
                }
                LinkState::Failed(failure) => {
                    theme::paragraph(
                        ui,
                        failure.link_message(locale),
                        theme::regular(12.5),
                        palette.dim,
                    );
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                match &state {
                    LinkState::Failed(_) => {
                        let retry = crate::i18n::gettext(locale, "Try again");
                        if theme::soft_button(ui, &palette, Some(Icon::Refresh), &retry, false)
                            .tab_stop(Stop::InfoControl(COPY_LINK_STOP))
                            .clicked()
                        {
                            app.actions.push(Action::FetchInviteLink(id.to_owned()));
                        }
                    }
                    _ => {
                        let known = matches!(state, LinkState::Known(_));
                        let copy = crate::i18n::gettext(locale, "Copy link");
                        let copied = ui
                            .add_enabled_ui(known, |ui| {
                                theme::soft_button(ui, &palette, Some(Icon::Copy), &copy, false)
                                    .tab_stop(Stop::InfoControl(COPY_LINK_STOP))
                            })
                            .inner;
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(copy_link_id(), copied.rect));
                        if copied.clicked() {
                            app.actions.push(Action::CopyInviteLink(id.to_owned()));
                        }
                    }
                }
                if can_reset {
                    let reset = crate::i18n::gettext(locale, "Reset link");
                    let loading = matches!(state, LinkState::Loading);
                    let button = ui
                        .add_enabled_ui(!loading, |ui| {
                            theme::soft_button(ui, &palette, Some(Icon::RotateLeft), &reset, false)
                                .tab_stop(Stop::InfoControl(RESET_LINK_STOP))
                        })
                        .inner;
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(reset_link_id(), button.rect));
                    if button.clicked() {
                        app.actions
                            .push(Action::ShowDialog(Dialog::ConfirmResetInviteLink(
                                id.to_owned(),
                            )));
                    }
                }
            });
            if app.gb.show_invite_qr
                && let LinkState::Known(link) = &state
            {
                ui.add_space(6.0);
                let qr_key = egui::Id::unique(("invite-link-qr", link.as_str()));
                let qr = ui.ctx().data_mut(|data| {
                    data.get_temp::<std::sync::Arc<crate::qr::Qr>>(qr_key)
                        .or_else(|| {
                            let encoded =
                                crate::qr::Qr::encode(link.as_str()).map(std::sync::Arc::new);
                            if let Some(ref arc) = encoded {
                                data.insert_temp(qr_key, std::sync::Arc::clone(arc));
                            }
                            encoded
                        })
                });
                if let Some(qr) = qr {
                    let (qr_rect, _) = ui.allocate_exact_size(Vec2::splat(168.0), Sense::hover());
                    qr.paint(ui, qr_rect, Color32::BLACK, Color32::WHITE);
                }
            }
        });
    });
    ui.ctx()
        .data_mut(|data| data.insert_temp(invite_link_id(), response.response.rect));
}

/// The member menu's items for `changes`, returning the one picked.
fn member_menu(
    ui: &mut fastframe_ui::MenuUi<'_>,
    locale: crate::i18n::Locale,
    changes: &[crate::group_admin::MemberChange],
) -> Option<crate::group_admin::MemberChange> {
    let mut picked = None;
    for change in changes {
        let (icon, label) = member_menu_item(locale, *change);
        if super::menu::item(ui, Some(icon), &label) {
            picked = Some(*change);
        }
    }
    picked
}

fn member_menu_item(
    locale: crate::i18n::Locale,
    change: crate::group_admin::MemberChange,
) -> (Icon, String) {
    use crate::group_admin::MemberChange;
    match change {
        MemberChange::Promote => (
            Icon::Shield,
            crate::i18n::gettext(locale, "Make group admin").into_owned(),
        ),
        MemberChange::Demote => (
            Icon::ShieldOff,
            crate::i18n::gettext(locale, "Dismiss as admin").into_owned(),
        ),
        MemberChange::Remove => (
            Icon::UserMinus,
            crate::i18n::gettext(locale, "Remove from group").into_owned(),
        ),
    }
}

/// The group's permissions, for its admins: what members may do, as
/// WhatsApp's own "Group permissions" lists it. A switch moves once
/// WhatsApp accepts the change.
fn permissions_view(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    use crate::group_admin::Permission;
    let palette = app.palette;
    let locale = app.locale;
    let back = crate::i18n::gettext(locale, "Back");
    let title = crate::i18n::gettext(locale, "Group permissions");
    let focus_back = app.info_focus == Some(InfoFocus::Back);
    if focus_back {
        app.info_focus = None;
    }
    header(
        app,
        ui,
        Icon::ChevronLeft,
        &back,
        &title,
        Action::ShowInfo(InfoView::Overview),
        focus_back,
    );
    let values: Vec<(Permission, Option<bool>)> = app
        .chat(chat)
        .map(|row| {
            Permission::ALL
                .iter()
                .map(|permission| (*permission, permission.value(row)))
                .collect()
        })
        .unwrap_or_default();
    let saving = app.group_saving.contains(chat);
    let mut changed = None;
    egui::ScrollArea::vertical()
        .id_salt(("group-permissions", chat))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin::symmetric(MARGIN as i8, 12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (index, (permission, value)) in values.iter().enumerate() {
                        if index == 0 || *permission == Permission::ApproveMembers {
                            if index > 0 {
                                ui.add_space(8.0);
                            }
                            let heading = if *permission == Permission::ApproveMembers {
                                crate::i18n::gettext(locale, "Admins can:")
                            } else {
                                crate::i18n::gettext(locale, "Members can:")
                            };
                            theme::text(ui, heading, theme::medium(12.5), palette.secondary);
                        }
                        let stop = TAB_STOP + index as u8;
                        if let Some(members) =
                            permission_row(app, ui, *permission, *value, !saving, stop)
                        {
                            changed = Some((*permission, members));
                        }
                    }
                    if saving {
                        theme::text(
                            ui,
                            crate::i18n::gettext(locale, "Saving…"),
                            theme::regular(12.5),
                            palette.dim,
                        );
                    }
                });
        });
    if let Some((permission, members)) = changed {
        app.actions.push(Action::SetGroupPermission {
            chat: chat.to_owned(),
            permission,
            members,
        });
    }
}

/// One permission: its label and line, and a switch. Returns the value
/// asked for when the switch is turned.
fn permission_row(
    app: &App,
    ui: &mut egui::Ui,
    permission: crate::group_admin::Permission,
    value: Option<bool>,
    enabled: bool,
    stop: u8,
) -> Option<bool> {
    let palette = app.palette;
    let label = permission.label(app.locale);
    let description = permission.description(app.locale);
    let mut turned = None;
    let row = ui.horizontal(|ui| {
        let switch_room = 52.0;
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - switch_room).max(80.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            let width = ui.available_width();
            let title = widgets::line(ui, &label, theme::medium(14.0), palette.text, width, 2);
            let (spot, _) = ui.allocate_exact_size(title.size(), Sense::hover());
            title.paint(ui, spot.min, palette.text);
            let line = widgets::line(
                ui,
                &description,
                theme::regular(12.5),
                palette.secondary,
                width,
                usize::MAX,
            );
            let (spot, _) = ui.allocate_exact_size(line.size(), Sense::hover());
            line.paint(ui, spot.min, palette.secondary);
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let mut on = value.unwrap_or(false);
            let response = ui
                .add_enabled_ui(enabled && value.is_some(), |ui| {
                    widgets::switch(ui, &mut on).tab_stop(Stop::InfoControl(stop))
                })
                .inner;
            theme::reveal_focus(&response);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), on, &label)
            });
            ui.ctx()
                .data_mut(|data| data.insert_temp(permission_switch_id(permission), response.rect));
            if response.changed() {
                turned = Some(on);
            }
        });
    });
    let _ = row;
    ui.add_space(4.0);
    turned
}

/// Where the "Group permissions" row was drawn, for interaction tests.
pub fn permissions_row_id() -> egui::Id {
    egui::Id::unique("group-permissions-row")
}

/// Where the "Add members" row was drawn, for interaction tests.
pub fn add_members_row_id() -> egui::Id {
    egui::Id::unique("group-add-members-row")
}

/// Where the invite link block was drawn, for interaction tests.
pub fn invite_link_id() -> egui::Id {
    egui::Id::unique("group-invite-link")
}

/// Where Copy link was drawn, for interaction tests.
pub fn copy_link_id() -> egui::Id {
    egui::Id::unique("group-copy-link")
}

/// Where Reset link was drawn, for interaction tests.
pub fn reset_link_id() -> egui::Id {
    egui::Id::unique("group-reset-link")
}

/// Where a permission's switch was drawn, for interaction tests.
pub fn permission_switch_id(permission: crate::group_admin::Permission) -> egui::Id {
    egui::Id::unique(("group-permission", permission))
}

/// Where the members' View all row was drawn, for layout tests.
pub fn view_members_id() -> egui::Id {
    egui::Id::unique("info-view-members")
}

/// Where the groups in common's View all row was drawn, for layout tests.
pub fn view_common_groups_id() -> egui::Id {
    egui::Id::unique("info-view-common-groups")
}

/// Where the description's Read more was drawn, for layout tests.
pub fn read_more_id() -> egui::Id {
    egui::Id::unique("info-read-more")
}

/// The Members page's search field.
pub fn member_search_id() -> egui::Id {
    egui::Id::unique("info-member-search")
}

/// Where a member's row was drawn, for layout tests.
#[cfg(any(test, feature = "demo"))]
pub fn member_row_id(member: &str) -> egui::Id {
    egui::Id::unique(("info-member-row", member))
}

/// How many members the Members page lists for its search, for tests.
#[cfg(any(test, feature = "demo"))]
pub fn member_matches_id() -> egui::Id {
    egui::Id::unique("info-member-matches")
}

/// Where a member's menu button was drawn, for interaction tests.
#[cfg(any(test, feature = "demo"))]
pub fn member_menu_id(member: &str) -> egui::Id {
    egui::Id::unique(("group-member-menu", member))
}

/// Where the pencil that renames a group was drawn, for interaction tests.
pub fn group_name_button_id() -> egui::Id {
    egui::Id::unique("group-name-edit")
}

/// Where the group photo that opens its menu was drawn, for interaction tests.
pub fn group_photo_id() -> egui::Id {
    egui::Id::unique("group-photo")
}

/// The group's big photo, which opens a menu to change or remove it.
fn group_photo(
    app: &App,
    ui: &mut egui::Ui,
    name: &str,
    id: &str,
    size: f32,
    picture: Option<&std::path::Path>,
) -> Option<Action> {
    let palette = app.palette;
    let label = crate::i18n::gettext(app.locale, "Change group photo");
    let response = widgets::clickable_avatar(ui, &palette, name, id, size, picture, &label)
        .tab_stop(Stop::InfoControl(PHOTO_STOP))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label.as_ref());
    ui.ctx()
        .data_mut(|data| data.insert_temp(group_photo_id(), response.rect));
    let view = crate::i18n::gettext(app.locale, "View photo");
    let change = crate::i18n::gettext(app.locale, "Change photo");
    let remove = crate::i18n::gettext(app.locale, "Remove photo");
    let mut chosen = None;
    fastframe_ui::Menu::new().show(&response, |ui| {
        if let Some(picture) = picture
            && super::menu::item(ui, Some(Icon::Eye), &view)
        {
            chosen = Some(Action::PreviewProfilePicture {
                id: id.to_owned(),
                fallback: Some(picture.to_path_buf()),
            });
        }
        if super::menu::item(ui, Some(Icon::Image), &change) {
            chosen = Some(Action::PickGroupPicture(id.to_owned()));
        }
        // Only a photo that is there can be removed.
        if picture.is_some() && super::menu::item(ui, Some(Icon::Trash), &remove) {
            chosen = Some(Action::RemoveGroupPicture(id.to_owned()));
        }
    });
    chosen
}

/// Selectable text with WhatsApp's markup whose web addresses open when
/// clicked, as they do in a message: the clicked address, if any, and
/// whether the text was cut short at `lines` lines.
fn linked_text(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
    size: f32,
    lines: Option<usize>,
) -> (Option<String>, bool) {
    let mut clamped = false;
    let url = linked_text_inner(ui, palette, text, size, lines, &mut clamped);
    (url, clamped)
}

fn linked_text_inner(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
    size: f32,
    lines: Option<usize>,
    clamped: &mut bool,
) -> Option<String> {
    let style = crate::markup::Style {
        size,
        color: palette.text,
        secondary: palette.secondary,
        link: palette.link,
        mention: palette.accent,
    };
    let laid = crate::markup::layout(ui, text, &[], &style, ui.available_width());
    // Cut short, the text keeps its whole layout and only the first lines
    // show: markup and emoji stay as they are, and copying a selection that
    // runs past the fold still gets the original text.
    let mut size = laid.galley.size();
    if let Some(lines) = lines
        && laid.galley.rows.len() > lines
        && let Some(row) = laid.galley.rows.get(lines.saturating_sub(1))
    {
        size.y = row.rect().max.y;
        *clamped = true;
    }
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    // Register the emoji placements so a copy restores the original sequences.
    if let Some(rows) = ui.ctx().data(|data| {
        data.get_temp::<std::sync::Arc<std::sync::Mutex<Vec<crate::transcript::Row>>>>(
            egui::Id::unique("copy-rows"),
        )
    }) {
        rows.lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(crate::transcript::Row {
                body: laid.galley.text().to_owned(),
                placements: laid.placements().to_vec(),
                ..Default::default()
            });
    }
    let visible = ui.is_rect_visible(rect);
    ui.scope(|ui| {
        ui.shrink_clip_rect(rect);
        crate::markup::paint_selectable(ui, &laid, &response, rect.min, palette.text, visible);
    });
    let pos = response.hover_pos()?;
    // Past a line's end the nearest character would be its last one.
    laid.galley
        .rows
        .iter()
        .any(|row| Rect::from_min_size(rect.min + row.pos.to_vec2(), row.row.size).contains(pos))
        .then_some(())?;
    let cursor = laid.galley.cursor_from_pos(pos - rect.min);
    let url = laid.link_at(cursor.index.0)?;
    if url.starts_with("tel:") {
        return None;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    response.clicked().then(|| url.to_owned())
}

/// The description's editor: `Some(true)` to save and `Some(false)` to cancel.
/// Enter starts a new line, as a description may have several.
fn group_description_field(app: &App, ui: &mut egui::Ui, draft: &mut String) -> Option<bool> {
    let palette = app.palette;
    let hint = crate::i18n::gettext(app.locale, "Group description");
    let field = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(draft)
                    .id(group_description_field_id())
                    .hint_text(
                        egui::RichText::new(hint.as_ref())
                            .color(palette.dim)
                            .font(theme::regular(13.5)),
                    )
                    .font(theme::regular(13.5))
                    .text_color(palette.text)
                    .frame(Frame::NONE)
                    .char_limit(crate::model::GROUP_DESCRIPTION_LIMIT)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            )
        });
    theme::focus_outline(
        ui,
        field.inner.id,
        field.response.rect,
        f32::from(theme::RADIUS),
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        field.inner.request_focus();
    }
    let mut outcome = None;
    ui.horizontal(|ui| {
        if theme::icon_button(
            ui,
            Icon::Check,
            18.0,
            palette.secondary,
            palette.accent,
            &crate::i18n::gettext(app.locale, "Save description"),
        )
        .clicked()
        {
            outcome = Some(true);
        }
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            palette.secondary,
            palette.text,
            &crate::i18n::gettext(app.locale, "Cancel"),
        )
        .clicked()
        {
            outcome = Some(false);
        }
    });
    outcome
}

fn group_description_field_id() -> egui::Id {
    egui::Id::unique("group-description-field")
}

/// The group name being typed. Returns `Some(true)` when Enter or the check
/// submits it, `Some(false)` when the cross cancels it.
fn group_name_field(app: &App, ui: &mut egui::Ui, draft: &mut String) -> Option<bool> {
    let palette = app.palette;
    let mut outcome = None;
    ui.horizontal(|ui| {
        let buttons = 2.0 * (18.0 + 12.0) + 2.0 * ui.spacing().item_spacing.x;
        let width = 240.0_f32.min(ui.available_width() - buttons);
        ui.add_space(((ui.available_width() - width - buttons) / 2.0).max(0.0));
        let format = egui::TextFormat::simple(theme::semibold(15.0), palette.text);
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
            crate::bidi::layout_field(ui, text.as_str(), &format)
        };
        let align = if crate::bidi::base_rtl(draft) {
            Align::RIGHT
        } else {
            Align::LEFT
        };
        let hint = crate::i18n::gettext(app.locale, "Group name");
        let field = Frame::new()
            .fill(palette.surface)
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(draft)
                        .id(group_name_field_id())
                        .hint_text(
                            egui::RichText::new(hint.as_ref())
                                .color(palette.dim)
                                .font(theme::semibold(15.0)),
                        )
                        .font(theme::semibold(15.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        // WhatsApp refuses longer names.
                        .char_limit(crate::model::GROUP_NAME_LIMIT)
                        .desired_width(width - 20.0)
                        .align(egui::Align2([align, egui::Align::TOP]))
                        .layouter(&mut layouter),
                )
            });
        theme::focus_outline(
            ui,
            field.inner.id,
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        // Read before focus is requested again below: egui answers
        // `lost_focus` from the current focus, not from this frame's input.
        if field.inner.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            outcome = Some(true);
        } else if ui.memory(|memory| memory.focused().is_none()) {
            field.inner.request_focus();
        }
        if theme::icon_button(
            ui,
            Icon::Check,
            18.0,
            palette.secondary,
            palette.accent,
            &crate::i18n::gettext(app.locale, "Save name (Enter)"),
        )
        .clicked()
        {
            outcome = Some(true);
        }
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            palette.secondary,
            palette.text,
            &crate::i18n::gettext(app.locale, "Cancel (Escape)"),
        )
        .clicked()
        {
            outcome = Some(false);
        }
    });
    outcome
}

/// The group name editor's text field.
pub fn group_name_field_id() -> egui::Id {
    egui::Id::unique("group-name-field")
}

#[cfg(test)]
mod tests {
    /// The picture opens the viewer on its own, not a chat's album (#640).
    #[test]
    fn a_profile_picture_opens_alone_in_the_viewer() {
        let path = std::path::Path::new("/fixture/1_s_whatsapp_net-full.jpg");
        assert!(crate::image_preview::can_view(path));
        let crate::model::Action::PreviewImage {
            path: shown,
            chat,
            message,
            card,
        } = super::view_photo(path)
        else {
            panic!("the viewer");
        };
        assert_eq!(shown, path);
        assert!(chat.is_empty() && message.is_empty() && card.is_none());
    }

    use super::domain;

    #[test]
    fn a_links_site_drops_the_scheme_the_www_and_the_path() {
        assert_eq!(domain("https://spotifast.rocks/"), "spotifast.rocks");
        assert_eq!(
            domain("https://www.rust-lang.org/learn?x=1"),
            "rust-lang.org"
        );
        assert_eq!(domain("engine.rocks#top"), "engine.rocks");
    }

    #[test]
    fn a_links_site_is_the_host_the_browser_opens_not_its_userinfo() {
        assert_eq!(
            domain("https://bank.example@attacker.example/path"),
            "attacker.example"
        );
        assert_eq!(
            domain("https://user:pass@www.attacker.example:8080/"),
            "attacker.example"
        );
    }

    #[test]
    fn a_search_does_not_carry_a_previous_groups_rows() {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _events) = crate::app::App::headless(
            crate::paths::AppDirs::under(directory.path()),
            crate::settings::Settings::default(),
        );
        let mut first = super::MemberList::new(
            "1@g.us",
            vec![
                ("11@s.whatsapp.net".into(), "Ana".into()),
                ("22@s.whatsapp.net".into(), "Ben".into()),
            ],
        );
        first.filter("22");
        assert_eq!(first.row(0).0, "22@s.whatsapp.net");
        app.info_members = Some(first);
        let mut other = crate::model::Chat::new("2@g.us".into(), "Other".into());
        other.participants.push("221@s.whatsapp.net".into());
        app.chats.push(other);
        let mut list = super::take_members(&mut app, "2@g.us");
        list.filter("22");
        assert_eq!(list.shown(), 1);
        assert_eq!(list.row(0).0, "221@s.whatsapp.net");
    }

    #[test]
    fn member_search_keeps_display_order_and_clears_back_to_every_row() {
        let mut list = super::MemberList::new(
            "1@g.us",
            vec![
                ("11@s.whatsapp.net".into(), "Ana".into()),
                ("22@s.whatsapp.net".into(), "Ben".into()),
                ("33@s.whatsapp.net".into(), "Dána".into()),
            ],
        );
        assert_eq!(list.shown(), 3);
        for query in ["ana", " ana "] {
            list.filter(query);
            assert_eq!(list.shown(), 2);
            assert_eq!(list.row(0).1, "Ana");
            assert_eq!(list.row(1).1, "Dána");
        }
        list.filter("Zoe");
        assert_eq!(list.shown(), 0);
        list.filter("+2 2");
        assert_eq!(list.shown(), 1);
        assert_eq!(list.row(0).1, "Ben");
        list.filter(" ");
        assert_eq!(list.shown(), 3);
        assert_eq!(list.row(2).1, "Dána");
        assert!(list.matches.is_none());
    }

    #[test]
    fn groups_in_common_are_the_groups_we_still_share_by_name() {
        use crate::model::Chat;
        let directory = tempfile::tempdir().unwrap();
        let (mut app, _events) = crate::app::App::headless(
            crate::paths::AppDirs::under(directory.path()),
            crate::settings::Settings::default(),
        );
        let me = "15550001111@s.whatsapp.net";
        app.me = Some(me.to_owned());
        let ada = "1@s.whatsapp.net";
        let group = |id: &str, name: &str, members: &[&str]| {
            let mut chat = Chat::new(id.into(), name.into());
            chat.group_subject_known = true;
            chat.participants = members.iter().map(|member| (*member).to_owned()).collect();
            chat
        };
        let mut left = group("3@g.us", "Left", &[ada, me]);
        left.left = true;
        let mut locked = group("4@g.us", "Locked", &[ada, me]);
        locked.locked = true;
        app.chats = vec![
            group("1@g.us", "Zeta", &[ada, "2@s.whatsapp.net", me]),
            group("2@g.us", "alpha", &[ada, me]),
            group("5@g.us", "Without Ada", &["2@s.whatsapp.net", me]),
            // A member list without us: Ada is still in it, we are not.
            group("6@g.us", "Removed", &[ada]),
            left,
            locked,
            Chat::new(ada.into(), "Ada".into()),
        ];
        let names: Vec<String> = super::groups_in_common(&app, ada)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, ["alpha", "Zeta"]);
        assert!(super::groups_in_common(&app, "9@s.whatsapp.net").is_empty());
    }
}
