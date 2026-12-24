//! Blocking controls shared by the contact panel, menus and privacy dialog.

use crate::app::App;
use crate::i18n::gettext;
use crate::model::{Action, Dialog};
use crate::theme::{self, Icon};

use super::focus::{Stop, TabStop};
use super::widgets;

pub(super) fn label(app: &App, chat: &str) -> std::borrow::Cow<'static, str> {
    if app.blocklist.contains(chat) {
        gettext(app.locale, "Unblock contact")
    } else {
        gettext(app.locale, "Block contact")
    }
}

fn confirm(chat: &str, blocked: bool, from_list: bool) -> Action {
    Action::ShowDialog(Dialog::ConfirmBlock {
        chat: chat.into(),
        blocked,
        from_list,
    })
}

pub(super) fn menu(app: &mut App, ui: &mut fastframe_ui::MenuUi<'_>, chat: &str) {
    if !crate::blocking::eligible(chat, app.me.as_deref(), app.me_lid.as_deref()) {
        return;
    }
    if super::menu::item_enabled(
        ui,
        Some(Icon::Ban),
        &label(app, chat),
        app.is_connected() && app.blocklist.editable(),
    ) {
        app.actions
            .push(confirm(chat, !app.blocklist.contains(chat), false));
    }
}

pub(super) fn button(app: &mut App, ui: &mut egui::Ui, chat: &str, stop: Stop) {
    if !crate::blocking::eligible(chat, app.me.as_deref(), app.me_lid.as_deref()) {
        return;
    }
    let text = label(app, chat);
    let enabled = app.is_connected() && app.blocklist.editable();
    if ui
        .add_enabled_ui(enabled, |ui| {
            theme::soft_button(ui, &app.palette, Some(Icon::Ban), &text, false)
        })
        .inner
        .tab_stop(stop)
        .clicked()
    {
        app.actions
            .push(confirm(chat, !app.blocklist.contains(chat), false));
    }
}

fn hidden(app: &App, chat: &str) -> bool {
    app.chat(chat).is_some_and(|chat| chat.locked) && !app.locked_folder_open()
}

fn name(app: &App, chat: &str) -> String {
    if hidden(app, chat) {
        gettext(app.locale, "Locked chat").into_owned()
    } else {
        app.chat_title_of(chat)
    }
}

pub(super) fn confirmation(app: &mut App, ui: &mut egui::Ui, chat: &str, blocked: bool) {
    let title = if blocked {
        gettext(app.locale, "Block contact?")
    } else {
        gettext(app.locale, "Unblock contact?")
    };
    let body = if blocked {
        gettext(app.locale, "Block {name}? You will no longer receive their direct messages or calls. This keeps your chat history.")
    } else {
        gettext(app.locale, "Unblock {name}? You will be able to exchange messages and calls again.")
    }.replace("{name}", &name(app, chat));
    let button = if blocked {
        gettext(app.locale, "Block")
    } else {
        gettext(app.locale, "Unblock")
    };
    super::dialogs::confirm_destructive(
        app,
        ui,
        &title,
        &[&body],
        &button,
        [Action::SetBlocked {
            chat: chat.into(),
            blocked,
        }],
    );
}

pub(super) fn list(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    theme::text(
        ui,
        gettext(app.locale, "Blocked contacts"),
        theme::semibold(20.0),
        palette.text,
    );
    if app.blocklist.loading || app.blocklist.pending {
        theme::spinner(ui, 16.0, palette.accent);
    }
    if !app.is_connected() {
        theme::paragraph(
            ui,
            gettext(
                app.locale,
                "Connect to WhatsApp to block or unblock contacts.",
            ),
            theme::regular(13.5),
            palette.secondary,
        );
    }
    if app.blocklist.failed {
        theme::paragraph(
            ui,
            gettext(app.locale, "Could not load blocked contacts."),
            theme::regular(13.5),
            palette.secondary,
        );
        if ui
            .add_enabled_ui(app.is_connected(), |ui| {
                theme::pill_button(ui, &palette, &gettext(app.locale, "Try again"), false)
            })
            .inner
            .clicked()
        {
            app.actions.push(Action::FetchBlocklist);
        }
    }
    let mut ids: Vec<_> = app.blocklist.ids.iter().flatten().cloned().collect();
    ids.sort_by_cached_key(|id| crate::util::search_key(&name(app, id)));
    if app.blocklist.ids.is_some() && ids.is_empty() {
        theme::paragraph(
            ui,
            gettext(app.locale, "No blocked contacts"),
            theme::regular(13.5),
            palette.secondary,
        );
    }
    let unblock = gettext(app.locale, "Unblock");
    let button_width = ui
        .painter()
        .layout_no_wrap(unblock.to_string(), theme::semibold(13.0), palette.text)
        .size()
        .x
        + 36.0
        + ui.spacing().item_spacing.x;
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 220.0).max(80.0))
        .show_rows(ui, 36.0, ids.len(), |ui, range| {
            for id in &ids[range] {
                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        let private = hidden(app, id);
                        let name = name(app, id);
                        let picture = (!private).then(|| app.avatar(id)).flatten();
                        widgets::avatar(
                            ui,
                            &palette,
                            &name,
                            if private { "locked" } else { id },
                            32.0,
                            picture.as_deref(),
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2((ui.available_width() - button_width).max(20.0), 36.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(ui.available_width());
                                theme::text(ui, &name, theme::regular(14.0), palette.text);
                            },
                        );
                        if ui
                            .add_enabled_ui(app.is_connected() && app.blocklist.editable(), |ui| {
                                theme::pill_button(ui, &palette, &unblock, false)
                            })
                            .inner
                            .clicked()
                        {
                            app.actions.push(confirm(id, false, true));
                        }
                    });
                });
            }
        });
    if theme::pill_button(ui, &palette, &gettext(app.locale, "Close"), false).clicked() {
        app.actions.push(Action::CloseDialog);
    }
}

/// Colors (text/accent, background fill, border) for an observational signals card.
fn badge_colors(
    palette: &theme::Palette,
    likelihood: crate::block_detect::BlockLikelihood,
) -> (egui::Color32, egui::Color32, egui::Color32) {
    match likelihood {
        crate::block_detect::BlockLikelihood::Confirmed
        | crate::block_detect::BlockLikelihood::Likely => (
            palette.warning,
            palette.warning.gamma_multiply(0.14),
            palette.warning.gamma_multiply(0.45),
        ),
        crate::block_detect::BlockLikelihood::Possible
        | crate::block_detect::BlockLikelihood::None => (
            palette.secondary,
            palette.surface_active.gamma_multiply(0.65),
            palette.outline,
        ),
    }
}

/// Renders the observational privacy/delivery signal card in Contact Info when
/// manual checks observed signals.
pub(super) fn info_block_banner(app: &App, ui: &mut egui::Ui, chat: &str) {
    if !crate::blocking::eligible(chat, app.me.as_deref(), app.me_lid.as_deref())
        || app.blocklist.contains(chat)
    {
        return;
    }
    let palette = app.palette;
    let Some(report) = app.block_report(chat) else {
        return;
    };
    let Some(tag) = report.tag_label(app.locale) else {
        return;
    };
    let (fg, bg, border) = badge_colors(&palette, report.likelihood);
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(15.0), egui::Sense::hover());
                Icon::Shield.image(fg, 15.0).paint_at(ui, icon_rect);
                theme::text(ui, tag.as_ref(), theme::bold(13.5), fg);
            });
            if let Some(disclaimer) = report.disclaimer(app.locale) {
                ui.add_space(4.0);
                theme::paragraph(ui, disclaimer, theme::regular(12.5), palette.text);
            }
            let lines = report.reason_lines(app.locale);
            if !lines.is_empty() {
                ui.add_space(4.0);
                for line in lines {
                    theme::paragraph(
                        ui,
                        format!("• {line}"),
                        theme::regular(11.5),
                        palette.secondary,
                    );
                }
            }
        });
}

/// Clean organized Safety & Blocking card in Contact Info (replaces stacked
/// header pill buttons with tidy inline rows).
pub(super) fn info_safety_card(app: &mut App, ui: &mut egui::Ui, chat: &str, stop: Stop) {
    if !crate::blocking::eligible(chat, app.me.as_deref(), app.me_lid.as_deref()) {
        return;
    }
    let palette = app.palette;
    let locale = app.locale;
    let is_blocked = app.blocklist.contains(chat);
    let checking = app.block_checking.contains(chat);
    let report = app.block_report(chat).cloned();

    egui::Frame::new()
        .fill(palette.surface.gamma_multiply(0.6))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;

            // Block / Unblock contact row
            let text = label(app, chat);
            let enabled = app.is_connected() && app.blocklist.editable();
            ui.horizontal(|ui| {
                theme::icon(
                    ui,
                    Icon::Ban,
                    15.0,
                    if is_blocked {
                        palette.accent
                    } else {
                        palette.danger
                    },
                );
                theme::text(
                    ui,
                    text.as_ref(),
                    theme::regular(13.0),
                    if is_blocked {
                        palette.text
                    } else {
                        palette.danger
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let action_lbl = if is_blocked {
                        gettext(locale, "Unblock")
                    } else {
                        gettext(locale, "Block")
                    };
                    if ui
                        .add_enabled_ui(enabled, |ui| {
                            theme::soft_button(ui, &palette, Some(Icon::Ban), &action_lbl, false)
                        })
                        .inner
                        .tab_stop(stop)
                        .clicked()
                    {
                        app.actions.push(confirm(chat, !is_blocked, false));
                    }
                });
            });

            // Observational privacy & delivery signals check row (when not already blocked by us)
            if !is_blocked {
                let btn_label = if checking {
                    gettext(locale, "Checking signals…")
                } else {
                    gettext(locale, "Check")
                };
                let check_enabled = app.is_connected() && !checking;
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::Shield, 15.0, palette.secondary);
                    theme::text(
                        ui,
                        gettext(locale, "Check privacy & delivery signals"),
                        theme::regular(13.0),
                        palette.text,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(check_enabled, |ui| {
                                theme::soft_button(
                                    ui,
                                    &palette,
                                    Some(Icon::Shield),
                                    &btn_label,
                                    false,
                                )
                            })
                            .inner
                            .clicked()
                        {
                            app.actions.push(Action::CheckContactBlocked {
                                chat: chat.to_owned(),
                                manual: true,
                            });
                        }
                    });
                });
                if let Some(report) = &report
                    && !report.likelihood.is_detected()
                {
                    let note = if report.picture == crate::block_detect::PictureAccess::NotFound
                        && report.stuck_sent_count == 0
                    {
                        gettext(
                            locale,
                            "No block signals (contact has no profile photo)",
                        )
                    } else if report.stuck_sent_count > 0
                        && report.picture != crate::block_detect::PictureAccess::NotAuthorized
                        && report.status != crate::block_detect::StatusAccess::NotAuthorized
                        && !report.group_active_after_stuck_sent
                    {
                        gettext(locale, "No block signals (contact may be offline)")
                    } else {
                        gettext(locale, "No block signals observed")
                    };
                    theme::paragraph(ui, note, theme::regular(11.5), palette.dim);
                }
            }
        });
}
