//! The navigation rail on the left of the chat list, as WhatsApp's desktop
//! clients have it: Chats, Calls, Updates and Communities at the top;
//! Starred, Archived and Locked chats (while there are any), Settings and our
//! own avatar (the account switcher) at the bottom. While the chat list is
//! hidden, the chats'
//! avatars fill the rail between the two, so every chat is still one click
//! away. Beside the list they would only repeat it.

use egui::{Frame, Margin, Rect, Sense, Vec2, vec2};

use crate::app::App;
use crate::i18n::gettext;
use crate::model::{Action, Page};
use crate::theme::{self, Icon, Palette};

use super::focus::{Stop, TabStop};
use super::widgets;

/// Width of the rail, on every platform.
pub const WIDTH: f32 = 52.0;
/// Height of the cell that holds the button bringing the chat list back.
const CELL: f32 = 48.0;
/// The lit square behind a destination's icon.
const PLATE: f32 = 36.0;
/// A destination's icon.
const ICON: f32 = 20.0;
/// Our avatar at the foot of the rail.
const AVATAR: f32 = 32.0;
/// Room around every plate: above the first, between each and the next, below
/// the avatar, and beside each (the rail is a plate and twice this wide), so a
/// plate sits as far from the window's top and bottom as from its side.
const GAP: f32 = 8.0;
/// The least room between a destination's count and the rail's right edge.
const BADGE_MARGIN: f32 = 2.0;
/// The least height the chats' avatars take. If the rail cannot fit this
/// and both groups, the whole rail scrolls below the window buttons.
const MIN_AVATARS: f32 = 64.0;
/// Width of the line between the destinations and the chats' avatars.
const DIVIDER: f32 = 24.0;
/// The left margin of the chat list's and the conversation's headers.
const HEADER_MARGIN: f32 = 14.0;

/// Where the rail was laid out, for layout tests.
pub(crate) fn rect_id() -> egui::Id {
    egui::Id::unique("nav-rail")
}

/// Stable id of a destination's button, for tests and the demo.
pub fn destination_id(destination: Destination) -> egui::Id {
    egui::Id::unique(("nav-rail-destination", destination as u8))
}

/// How far the macOS traffic lights reach past the rail: what a header
/// beside the rail leaves free at its left. Zero elsewhere and in full
/// screen. The caption buttons ZapFast draws on the left (GNOME) are not
/// counted here: headers measure their room from `ui::caption_room`.
pub fn lights_overhang(ctx: &egui::Context) -> f32 {
    lights_past(ctx, WIDTH)
}

/// How far the macOS traffic lights reach into a header that starts `left`
/// points from the window's edge, past the header's own margin. Their
/// footprint already ends AppKit's gap after the zoom button, so the margin
/// is not added to it.
pub(crate) fn lights_past(ctx: &egui::Context, left: f32) -> f32 {
    if !theme::macos_chrome(ctx) {
        return 0.0;
    }
    (theme::traffic_light_inset(ctx) - left - HEADER_MARGIN).max(0.0)
}

/// Where a destination's count was drawn, for layout tests.
pub(crate) fn badge_rect_id(destination: Destination) -> egui::Id {
    egui::Id::unique(("nav-rail-badge", destination as u8))
}

/// The height of the window buttons' row over the rail's top. The first
/// plate starts [`GAP`] under it, as far as every plate sits from the rail's
/// side. Beside the list the row is the title bar the buttons share with the
/// headers. With the list hidden, macOS's lights have a strip of their own
/// above the rail instead ([`super::macos_title_strip`]), and the caption
/// buttons ZapFast draws on the left (GNOME's) their own row. Zero when no
/// buttons sit over the rail.
pub(crate) fn buttons_row(ctx: &egui::Context, hidden: bool, strip: bool) -> f32 {
    if strip || theme::traffic_light_inset(ctx) <= 0.0 {
        0.0
    } else if !hidden || theme::macos_chrome(ctx) {
        theme::TOP_BAR_HEIGHT
    } else {
        theme::caption_footprint(ctx).height
    }
}

/// A place the rail leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Chats,
    Calls,
    Status,
    Files,
    McpQueue,
    Updates,
    Communities,
    /// The unread chats of every account, with a second account linked.
    AllUnread,
    Starred,
    Archived,
    Locked,
    Settings,
}

impl Destination {
    /// Whether the window shows this destination now: its icon is lit.
    pub fn lit(self, app: &App) -> bool {
        let every = app.page == Page::Chats && app.show_all_unread;
        let chats = app.page == Page::Chats && !app.show_starred && !every;
        match self {
            Self::Chats => chats && !app.show_archived && !app.locked_folder_open(),
            Self::Calls => app.page == Page::Calls,
            Self::Status => app.page == Page::Status,
            Self::Files => app.page == Page::Files,
            Self::McpQueue => app.page == Page::McpQueue,
            Self::Updates => app.page == Page::Updates,
            Self::Communities => app.page == Page::Communities,
            Self::AllUnread => every,
            Self::Starred => app.page == Page::Chats && app.show_starred && !every,
            Self::Archived => chats && app.show_archived,
            Self::Locked => chats && app.locked_folder_open(),
            Self::Settings => matches!(app.page, Page::Settings | Page::Wallpaper),
        }
    }

    /// Whether the rail offers this destination: Archived while chats are
    /// archived, Locked while chats are locked, AllUnread while multiple
    /// accounts are linked, and MCP Review Queue while MCP is enabled or
    /// queued requests are waiting.
    pub fn offered(self, app: &App) -> bool {
        match self {
            Self::McpQueue => {
                app.mcp.review_queue_len() > 0
                    || app.mcp.config_snapshot().enabled
                    || app.page == Page::McpQueue
            }
            Self::AllUnread => app.offers_all_unread(),
            Self::Archived => app.archived_count() > 0 || app.show_archived,
            Self::Locked => app.locked_count() > 0 || app.locked_folder_open(),
            _ => true,
        }
    }

    /// The actions that bring the window here. None of the destinations is
    /// a toggle but Settings, whose button closes it again as Escape does.
    pub fn actions(self, app: &App) -> Vec<Action> {
        let mut actions = Vec::new();
        // Every other destination but Settings leaves every account's
        // unread chats, which are not a toggle either.
        if app.show_all_unread && !matches!(self, Self::AllUnread | Self::Settings) {
            actions.push(Action::ShowAllUnread(false));
        }
        let to_chats = |actions: &mut Vec<Action>| {
            if app.page != Page::Chats {
                actions.push(Action::Open(Page::Chats));
            }
            if app.show_starred {
                actions.push(Action::ToggleStarred);
            }
        };
        match self {
            Self::Chats => {
                to_chats(&mut actions);
                if app.show_archived {
                    actions.push(Action::ShowArchived(false));
                }
                if app.locked_folder {
                    actions.push(Action::CloseLockedFolder);
                }
            }
            Self::Calls => {
                if app.page != Page::Calls {
                    actions.push(Action::Open(Page::Calls));
                }
            }
            Self::Status => {
                if app.page != Page::Status {
                    actions.push(Action::Open(Page::Status));
                }
            }
            Self::Files => {
                if app.page != Page::Files {
                    actions.push(Action::Open(Page::Files));
                }
            }
            Self::McpQueue => {
                if app.page != Page::McpQueue {
                    actions.push(Action::Open(Page::McpQueue));
                }
            }
            Self::Updates => {
                if app.page != Page::Updates {
                    actions.push(Action::Open(Page::Updates));
                }
            }
            Self::Communities => {
                if app.page != Page::Communities {
                    actions.push(Action::Open(Page::Communities));
                }
            }
            Self::AllUnread => {
                if !self.lit(app) {
                    actions.push(Action::ShowAllUnread(true));
                }
            }
            Self::Starred => {
                if app.page != Page::Chats {
                    actions.push(Action::Open(Page::Chats));
                }
                if !app.show_starred {
                    actions.push(Action::ToggleStarred);
                }
            }
            Self::Archived => {
                if !self.lit(app) {
                    to_chats(&mut actions);
                    // The archive opens in the list column, as it did.
                    if !app.sidebar_visible {
                        actions.push(Action::ToggleSidebar);
                    }
                    actions.push(Action::ShowArchived(true));
                }
            }
            Self::Locked => {
                if !self.lit(app) {
                    to_chats(&mut actions);
                    actions.push(Action::OpenLockedFolder);
                }
            }
            Self::Settings => actions.push(Action::ToggleSettings),
        }
        actions
    }
}

/// The rail as a fixed panel on the left, with the chats' avatars between
/// its two groups. `hidden` says the chat list is hidden: the rail then
/// offers to show it again and stands beside the conversation.
pub fn show(app: &mut App, ui: &mut egui::Ui, hidden: bool) {
    let palette = app.palette;
    let strip = super::macos_title_strip(app, ui.ctx());
    // Beside the list, the window's buttons over the rail (the traffic
    // lights, or the caption buttons ZapFast draws on the left) sit in one
    // title bar with the headers, so the rail's top takes the list's colour.
    let title_bar = !hidden && buttons_row(ui.ctx(), hidden, strip) > 0.0;
    // Its own panel id: sharing the list's would hand that resizable panel
    // this narrow width, and it would save it as the list's width.
    let panel = egui::Panel::left("chat-rail")
        .resizable(false)
        .exact_size(WIDTH)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(if title_bar {
                    egui::Color32::TRANSPARENT
                } else {
                    palette.rail()
                })
                .inner_margin(Margin::ZERO),
        );
    let response = panel.show(ui, |ui| {
        if title_bar {
            // Side by side, never one over the other: a translucent palette
            // would show both.
            let rect = ui.max_rect();
            let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + theme::TOP_BAR_HEIGHT);
            ui.painter().rect_filled(bar, 0.0, palette.sidebar());
            ui.painter().rect_filled(rest, 0.0, palette.rail());
        }
        // The avatars keep the spacing they always had; the rest is tight.
        let row_gap = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        let above = buttons_row(ui.ctx(), hidden, strip);
        if above > 0.0 || strip {
            // The window's buttons take the rail's top, or the strip above
            // it: the first plate starts as far under them as it sits from
            // the rail's side, and the room above it drags the window.
            let (top, _) = ui.allocate_exact_size(vec2(width, above + GAP), Sense::hover());
            super::titlebar_drag(ui, top);
        } else {
            ui.add_space(GAP);
        }
        let top: Vec<Destination> = [
            Destination::Chats,
            Destination::Calls,
            Destination::Status,
            Destination::Files,
            Destination::McpQueue,
        ]
        .into_iter()
        .filter(|destination| destination.offered(app))
        .collect();
        let bottom: Vec<Destination> = [
            Destination::AllUnread,
            Destination::Starred,
            Destination::Archived,
            Destination::Settings,
        ]
        .into_iter()
        .filter(|destination| destination.offered(app))
        .collect();
        let show_downloads =
            !app.gb.active_downloads.is_empty() || app.settings.gb.download_rules.paused;
        let plus_slots = 1 + usize::from(show_downloads);
        let foot = (bottom.len() + plus_slots) as f32 * (PLATE + GAP) + GAP + AVATAR + GAP;
        let minimum = top.len() as f32 * PLATE
            + top.len().saturating_sub(1) as f32 * GAP
            + foot
            + if hidden {
                CELL + GAP + MIN_AVATARS
            } else {
                0.0
            };
        // Only a window too short for the rail scrolls it. One that fits
        // holds it still, so a touchpad over it cannot nudge the top plate
        // under the edge.
        let fits = ui.available_height() >= minimum;
        let height = ui.available_height().max(minimum);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("navigation-rail")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .vscroll(!fits);
        if fits {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            // Keep the usual spacing in a tall window. In a short one
            // the content keeps its minimum height and scrolls instead
            // of leaving the bottom buttons beyond the window.
            ui.set_height(height);
            for (index, destination) in top.into_iter().enumerate() {
                if index > 0 {
                    ui.add_space(GAP);
                }
                destination_button(app, ui, &palette, destination, PLATE);
            }
            if hidden {
                // A cell of its own under the top buttons: nothing above it moves
                // when the list comes and goes.
                show_list_button(app, ui, &palette);
                ui.add_space(GAP / 2.0);
                let line = Rect::from_center_size(
                    ui.cursor().min + vec2(width / 2.0, 0.0),
                    vec2(DIVIDER, 1.0),
                );
                ui.painter().rect_filled(line, 0.0, palette.outline);
                ui.add_space(GAP / 2.0);
                let middle = (ui.available_height() - foot).max(MIN_AVATARS);
                ui.allocate_ui_with_layout(
                    vec2(width, middle),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = row_gap;
                        super::chats::compact_list(app, ui);
                    },
                );
            }
            let rest = (ui.available_height() - foot).max(0.0);
            ui.add_space(rest);

            if show_downloads {
                ui.add_space(GAP);
                ui.vertical_centered(|ui| {
                    let dl_paused = app.settings.gb.download_rules.paused;
                    let dl_tip = if dl_paused {
                        gettext(app.locale, "Downloads paused").into_owned()
                    } else {
                        gettext(app.locale, "Active downloads ({count})")
                            .replace("{count}", &app.gb.active_downloads.len().to_string())
                    };
                    if theme::icon_button(
                        ui,
                        Icon::Download,
                        18.0,
                        palette.accent,
                        palette.text,
                        &dl_tip,
                    )
                    .clicked()
                    {
                        app.actions
                            .push(Action::ShowDialog(crate::model::Dialog::GbDownloads));
                    }
                });
            }

            // Clean single Plus Quick Tools popover (replaces stacked rail buttons,
            // including Locked chats).
            ui.add_space(GAP);
            plus_quick_menu_button(app, ui, &palette);

            for destination in bottom {
                ui.add_space(GAP);
                destination_button(app, ui, &palette, destination, PLATE);
            }
            ui.add_space(GAP);
            ui.vertical_centered(|ui| {
                super::accounts::avatar_button(app, ui, AVATAR).tab_stop(Stop::Profile);
            });
        });
    });
    let rect = response.response.rect;
    ui.ctx().data_mut(|data| data.insert_temp(rect_id(), rect));
    // No line between the rail and the list, whose shades tell them apart;
    // beside the conversation the rail ends as the list does.
    if hidden {
        widgets::paint_edge_beside(ui, &palette, rect);
    }
}

/// The button that brings the hidden chat list back.
fn show_list_button(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), CELL),
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
        |ui| {
            if theme::icon_button(
                ui,
                Icon::PanelLeft,
                18.0,
                palette.secondary,
                palette.text,
                &super::keys::label(&crate::i18n::gettext(
                    app.locale,
                    "Show the chat list (Ctrl+B)",
                )),
            )
            .tab_stop(Stop::Sidebar)
            .clicked()
            {
                app.actions.push(Action::ToggleSidebar);
            }
        },
    );
}

/// Single compact rail button that opens a clean popover containing the
/// WhatZap Desktop quick toggles (Ghost Mode, Privacy Blur, DND, Locked Chats,
/// Sticker Maker, and Plus Settings) without crowding the navigation rail.
fn plus_quick_menu_button(app: &mut App, ui: &mut egui::Ui, palette: &Palette) {
    let any_active = app.settings.gb.ghost_mode
        || app.settings.gb.privacy_blur_mode
        || app.settings.gb.dnd_mode
        || app.locked_folder_open();
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), PLATE), Sense::hover());
    let plate = Rect::from_center_size(cell.center(), Vec2::splat(PLATE));
    let id = egui::Id::unique("rail-plus-tools-btn");
    let response = ui
        .interact(plate, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(plate) {
        if response.hovered() {
            widgets::highlight_card(ui, palette, plate, palette.surface_hover);
        }
        let tint = if any_active {
            palette.accent
        } else if response.hovered() {
            palette.text
        } else {
            palette.secondary
        };
        theme::paint_icon(ui, Icon::Shield, plate, 19.0, tint);
        if any_active {
            ui.painter().circle_filled(
                plate.right_top() + vec2(-6.0, 6.0),
                3.5,
                palette.accent,
            );
        }
    }
    let response = response.on_hover_text(
        crate::i18n::gettext(app.locale, "Plus privacy & tools").as_ref(),
    );
    let ghost_label = if app.settings.gb.ghost_mode {
        crate::i18n::gettext(app.locale, "Ghost mode: On")
    } else {
        crate::i18n::gettext(app.locale, "Ghost mode: Off")
    };
    let blur_label = if app.settings.gb.privacy_blur_mode {
        crate::i18n::gettext(app.locale, "Privacy blur: On (Ctrl+Shift+B)")
    } else {
        crate::i18n::gettext(app.locale, "Privacy blur: Off (Ctrl+Shift+B)")
    };
    let dnd_label = if app.settings.gb.dnd_mode {
        crate::i18n::gettext(app.locale, "Do Not Disturb: On")
    } else {
        crate::i18n::gettext(app.locale, "Do Not Disturb: Off")
    };
    let locked_count = app.locked_count();
    let locked_open = app.locked_folder_open();
    let show_locked = locked_count > 0 || locked_open;
    let locked_label = if locked_open {
        crate::i18n::gettext(app.locale, "Close locked chats").into_owned()
    } else {
        crate::i18n::gettext(app.locale, "Locked chats ({count})")
            .replace("{count}", &locked_count.to_string())
    };
    let sticker_label = crate::i18n::gettext(app.locale, "Sticker maker");
    let settings_label = crate::i18n::gettext(app.locale, "All Plus settings…");
    let menu_w = widgets::menu_width(
        ui,
        &[
            ghost_label.as_ref(),
            blur_label.as_ref(),
            dnd_label.as_ref(),
            locked_label.as_str(),
            sticker_label.as_ref(),
            settings_label.as_ref(),
        ],
        true,
    )
    .clamp(215.0, 295.0);
    egui::Popup::menu(&response)
        .align(egui::RectAlign::RIGHT_END)
        .width(menu_w)
        .frame(widgets::menu_frame(palette))
        .show(|ui| {
            ui.set_max_width(menu_w);
            widgets::scrollable_menu_body(ui, "rail-plus-menu-scroll", |ui| {
                if widgets::menu_item(ui, palette, Some(Icon::ShieldOff), ghost_label.as_ref()) {
                    app.actions.push(Action::GbToggleGhostMode);
                    ui.close();
                }
                if widgets::menu_item(ui, palette, Some(Icon::EyeOff), blur_label.as_ref()) {
                    app.actions.push(Action::GbTogglePrivacyBlur);
                    ui.close();
                }
                if widgets::menu_item(ui, palette, Some(Icon::BellOff), dnd_label.as_ref()) {
                    app.actions.push(Action::GbToggleDnd);
                    ui.close();
                }
                if show_locked {
                    widgets::menu_separator(ui, palette);
                    if widgets::menu_item(
                        ui,
                        palette,
                        Some(if locked_open {
                            Icon::LockOpen
                        } else {
                            Icon::Lock
                        }),
                        &locked_label,
                    ) {
                        if locked_open {
                            app.actions.push(Action::CloseLockedFolder);
                        } else {
                            app.actions.extend(Destination::Locked.actions(app));
                        }
                        ui.close();
                    }
                }
                widgets::menu_separator(ui, palette);
                if widgets::menu_item(ui, palette, Some(Icon::Sticker), sticker_label.as_ref()) {
                    app.actions.push(Action::OpenStickerMaker);
                    ui.close();
                }
                if widgets::menu_item(ui, palette, Some(Icon::Settings), settings_label.as_ref()) {
                    app.actions.push(Action::SelectSettingsTab(
                        crate::model::SettingsTab::PlusTools,
                    ));
                    app.actions.push(Action::Open(Page::Settings));
                    ui.close();
                }
            });
        });
}

/// One destination: its icon on a rounded plate, lit as the selected chat
/// row is while the window shows it, with its name and shortcut in the
/// tooltip, in a cell `height` points tall.
fn destination_button(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    destination: Destination,
    height: f32,
) {
    let lit = destination.lit(app);
    let mut badge = 0;
    let mut dot = false;
    let (icon, stop, label) = match destination {
        Destination::Chats => {
            badge = app.unread_chats(crate::model::ChatFilter::Unread) as u32;
            (
                Icon::MessageCircle,
                Stop::Chats,
                format!(
                    "{} ({})",
                    gettext(app.locale, "Chats"),
                    super::keys::label("Ctrl+Shift+1")
                ),
            )
        }
        Destination::Calls => (
            Icon::Phone,
            Stop::Calls,
            format!(
                "{} ({})",
                gettext(app.locale, "Calls"),
                super::keys::label("Ctrl+Shift+2")
            ),
        ),
        Destination::Status => {
            dot = app.gb.statuses.iter().any(|s| !s.viewed);
            let label = if app.gb.statuses.is_empty() {
                gettext(app.locale, "Status").into_owned()
            } else {
                format!(
                    "{} ({})",
                    gettext(app.locale, "Status"),
                    app.gb.statuses.len()
                )
            };
            (Icon::CircleDashed, Stop::Status, label)
        }
        Destination::Files => (
            Icon::FileText,
            Stop::Files,
            gettext(app.locale, "Files & PDFs").into_owned(),
        ),
        Destination::McpQueue => {
            badge = app.mcp.review_queue_len() as u32;
            let label = if badge > 0 {
                gettext(app.locale, "MCP Review Queue ({count})")
                    .replace("{count}", &badge.to_string())
            } else {
                gettext(app.locale, "MCP Review Queue").into_owned()
            };
            (Icon::ListChecks, Stop::McpQueue, label)
        }
        Destination::Updates => (
            Icon::CircleDashed,
            Stop::Updates,
            format!(
                "{} ({})",
                gettext(app.locale, "Updates"),
                super::keys::label("Ctrl+Shift+3")
            ),
        ),
        Destination::Communities => {
            badge = app
                .communities
                .iter()
                .map(|c| app.community_unread(c))
                .sum::<usize>() as u32;
            (
                Icon::Users,
                Stop::Communities,
                format!(
                    "{} ({})",
                    gettext(app.locale, "Communities"),
                    super::keys::label("Ctrl+Shift+4")
                ),
            )
        }
        Destination::AllUnread => {
            // As the app icon counts them: a muted number's chats stay out.
            badge = app.unread_chat_count_everywhere();
            (
                Icon::Inbox,
                Stop::AllUnread,
                gettext(app.locale, "Unread in every account").into_owned(),
            )
        }
        Destination::Starred => (
            Icon::Star,
            Stop::Starred,
            gettext(app.locale, "Starred messages").into_owned(),
        ),
        Destination::Archived => {
            // The count the Archived chip carried: archived chats unread.
            badge = app.archived_unread() as u32;
            (
                Icon::Archive,
                Stop::Archived,
                gettext(app.locale, "Archived").into_owned(),
            )
        }
        Destination::Locked => (
            Icon::Lock,
            Stop::Locked,
            gettext(app.locale, "Locked").into_owned(),
        ),
        // Same as before the rail: the label says what the click does now,
        // plus live update progress when checking/downloading/ready.
        Destination::Settings => {
            let tip = match &app.update_download {
                crate::updates::DownloadState::Downloading { received, total } if *total > 0 => {
                    let pct = ((*received as f64 / *total as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Downloading update… {pct:.0}%")
                }
                crate::updates::DownloadState::Downloading { .. } => {
                    "Downloading update…".to_owned()
                }
                crate::updates::DownloadState::Installing => "Installing update…".to_owned(),
                crate::updates::DownloadState::Ready(_) => {
                    "Update ready — click to restart & install".to_owned()
                }
                _ if matches!(
                    app.update_check,
                    crate::updates::UpdateCheckState::Checking
                ) =>
                {
                    "Checking for updates…".to_owned()
                }
                _ if app.update.is_some() => "Settings · Update available".to_owned(),
                _ => {
                    let text = if lit {
                        crate::i18n::gettext(app.locale, "Close settings (Ctrl+,)")
                    } else {
                        crate::i18n::gettext(app.locale, "Settings (Ctrl+,)")
                    };
                    super::keys::label(&text)
                }
            };
            (Icon::Settings, Stop::Settings, tip)
        }
    };
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let plate = Rect::from_center_size(cell.center(), Vec2::splat(PLATE));
    let response = ui
        .interact(plate, destination_id(destination), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    theme::reveal_focus(&response);
    let spoken = if badge > 0 {
        format!("{label}, {badge}")
    } else {
        label.clone()
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), lit, spoken.as_str())
    });
    if ui.is_rect_visible(plate) {
        let hovered = response.hovered() || response.has_focus();
        if lit {
            widgets::highlight_card(ui, palette, plate, palette.surface_active);
        } else if hovered {
            widgets::highlight_card(ui, palette, plate, palette.surface_hover);
        }
        let tint = if lit && palette.amoled_edges() {
            palette.accent
        } else if lit || hovered {
            palette.text
        } else {
            palette.secondary
        };
        let scale = if response.is_pointer_button_down_on() {
            0.92
        } else {
            1.0
        };
        theme::paint_icon(ui, icon, plate, ICON * scale, tint);
        if destination == Destination::Settings {
            let busy = matches!(
                app.update_check,
                crate::updates::UpdateCheckState::Checking
            ) || matches!(
                app.update_download,
                crate::updates::DownloadState::Downloading { .. }
                    | crate::updates::DownloadState::Installing
            );
            if busy {
                let spin_rect = Rect::from_center_size(
                    plate.right_top() + vec2(-6.0, 6.0),
                    Vec2::splat(11.0),
                );
                theme::paint_spinner(ui, spin_rect, 10.0, palette.accent);
            } else if app.update.is_some()
                || matches!(app.update_download, crate::updates::DownloadState::Ready(_))
            {
                ui.painter().circle_filled(
                    plate.right_top() + vec2(-6.0, 6.0),
                    4.0,
                    palette.accent,
                );
            }
        }
        if badge > 0 {
            // Ringed in what lies behind it, mostly the plate when it is
            // lit. A vibrant window's tint, or a translucent rail, would
            // paint that colour a second time, so the badge has no ring there.
            let behind = if lit {
                palette.surface_active
            } else if hovered {
                palette.surface_hover
            } else {
                palette.rail()
            };
            let ring =
                (behind.is_opaque() && !(palette.vibrant() && (lit || hovered))).then_some(behind);
            // Inside the rail however wide the count.
            let drawn = widgets::icon_badge(
                ui,
                palette,
                Rect::from_center_size(plate.center(), Vec2::splat(ICON)),
                badge,
                ring,
                cell.right() - BADGE_MARGIN,
            );
            ui.ctx()
                .data_mut(|data| data.insert_temp(badge_rect_id(destination), drawn));
        } else if dot {
            ui.painter().circle_filled(
                plate.right_top() + vec2(-5.0, 6.0),
                4.0,
                palette.accent,
            );
        }
    }
    let response = response.on_hover_text(label).tab_stop(stop);
    if response.clicked() {
        let actions = destination.actions(app);
        app.actions.extend(actions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().unwrap();
        let app = App::headless(
            crate::paths::AppDirs::under(root.path()),
            crate::settings::Settings::default(),
        )
        .0;
        (root, app)
    }

    #[test]
    fn one_destination_is_lit_at_a_time() {
        let (_root, mut app) = app();
        let lit = |app: &App| {
            [
                Destination::Chats,
                Destination::Calls,
                Destination::Updates,
                Destination::Communities,
                Destination::AllUnread,
                Destination::Starred,
                Destination::Archived,
                Destination::Locked,
                Destination::Settings,
            ]
            .into_iter()
            .filter(|destination| destination.lit(app))
            .collect::<Vec<_>>()
        };
        assert_eq!(lit(&app), [Destination::Chats]);
        app.show_archived = true;
        assert_eq!(lit(&app), [Destination::Archived]);
        app.show_archived = false;
        app.show_starred = true;
        assert_eq!(lit(&app), [Destination::Starred]);
        app.page = Page::Calls;
        assert_eq!(lit(&app), [Destination::Calls]);
        app.page = Page::Wallpaper;
        assert_eq!(lit(&app), [Destination::Settings]);
    }

    #[test]
    fn calls_and_starred_are_left_through_chats_not_toggled() {
        let (_root, mut app) = app();
        app.page = Page::Calls;
        assert!(
            Destination::Calls.actions(&app).is_empty(),
            "Calls is not a toggle"
        );
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::Open(Page::Chats)]
        ));
        assert!(matches!(
            Destination::Starred.actions(&app).as_slice(),
            [Action::Open(Page::Chats), Action::ToggleStarred]
        ));
        app.page = Page::Chats;
        app.show_starred = true;
        assert!(Destination::Starred.actions(&app).is_empty());
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::ToggleStarred]
        ));
    }

    /// Every account's unread chats are offered once a second account is
    /// linked, lit alone while shown, and left through any other
    /// destination but Settings.
    #[test]
    fn every_accounts_unread_needs_a_second_account() {
        let (root, mut app) = app();
        assert!(!Destination::AllUnread.offered(&app));
        let mut second = crate::account::Account::detached(
            &crate::paths::AppDirs::under(root.path()),
            crate::model::AccountId::parse("2").unwrap(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap()
        .0;
        second.link = crate::backend::LinkStatus::Connected;
        app.accounts[0].link = crate::backend::LinkStatus::Connected;
        app.accounts.push(second);
        assert!(Destination::AllUnread.offered(&app));
        assert!(matches!(
            Destination::AllUnread.actions(&app).as_slice(),
            [Action::ShowAllUnread(true)]
        ));
        app.show_all_unread = true;
        assert!(Destination::AllUnread.lit(&app));
        assert!(!Destination::Chats.lit(&app));
        assert!(Destination::AllUnread.actions(&app).is_empty());
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::ShowAllUnread(false)]
        ));
        assert!(matches!(
            Destination::Calls.actions(&app).as_slice(),
            [Action::ShowAllUnread(false), Action::Open(Page::Calls)]
        ));
        assert!(matches!(
            Destination::Settings.actions(&app).as_slice(),
            [Action::ToggleSettings]
        ));
    }

    /// Archived opens the archive in the list column, bringing a hidden
    /// list back, and Chats leaves it; it is offered only while chats are
    /// archived.
    #[test]
    fn archived_opens_in_the_list_and_chats_leaves_it() {
        let (_root, mut app) = app();
        assert!(!Destination::Archived.offered(&app));
        assert!(!Destination::Locked.offered(&app));
        let mut chat = crate::model::Chat::new("1@s.whatsapp.net".into(), "Ada".into());
        chat.archived = true;
        chat.last_activity = 1;
        app.chats.push(chat);
        assert!(Destination::Archived.offered(&app));
        app.sidebar_visible = false;
        assert!(matches!(
            Destination::Archived.actions(&app).as_slice(),
            [Action::ToggleSidebar, Action::ShowArchived(true)]
        ));
        app.sidebar_visible = true;
        app.show_archived = true;
        assert!(Destination::Archived.actions(&app).is_empty());
        assert!(matches!(
            Destination::Chats.actions(&app).as_slice(),
            [Action::ShowArchived(false)]
        ));
    }
}
