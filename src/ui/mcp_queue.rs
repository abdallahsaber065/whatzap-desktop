//! Dedicated 2-pane MCP Review Queue page (`Page::McpQueue`).
//!
//! Shows strictly queued write requests (timed-out popups, concurrent writes
//! while another popup was open, or items deferred with "Review later") so the
//! user can review, inline-edit, send, save as WhatsApp chat drafts, or dismiss
//! them at their own pace.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, TextEdit, pos2, vec2,
};

use crate::app::App;
use crate::i18n::gettext;
use crate::mcp::approval::{McpWritePreview, QueueReason, QueuedWriteItem};
use crate::mcp::webhooks::unix_now;
use crate::model::{Action, McpQueueFilter, McpQueueTrust, McpSubTab, Page, SettingsTab};
use crate::theme::{self, Icon, Palette};

use super::mcp_approval::{AGENT_AVATAR_COLORS, draw_quoted_strip, paint_monogram_circle, pill_badge};
use super::widgets;

/// Left sidebar rendered in place of the chat list when `app.page == Page::McpQueue`.
pub fn sidebar(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let items = app.mcp.review_queue_snapshot();

    let panel = egui::Panel::left("mcp-queue-sidebar")
        .resizable(true)
        .default_size(app.settings.sidebar_width)
        .size_range(260.0..=520.0)
        .show_separator_line(false)
        .frame(Frame::new().fill(palette.sidebar()).inner_margin(Margin::ZERO));

    let response = panel.show(ui, |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 12,
                bottom: 10,
            })
            .show(ui, |ui| {
                // Header row.
                ui.horizontal(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Review Queue"),
                        theme::bold(20.0),
                        palette.text,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::Settings,
                            17.0,
                            palette.secondary,
                            palette.text,
                            gettext(locale, "MCP & Webhooks settings").as_ref(),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::SelectSettingsTab(SettingsTab::Mcp));
                            app.actions.push(Action::McpSelectSubTab(McpSubTab::Server));
                            app.actions.push(Action::Open(Page::Settings));
                        }
                    });
                });
                ui.add_space(10.0);

                // Search input.
                let width = ui.available_width();
                widgets::search_field(
                    ui,
                    &palette,
                    egui::Id::unique("mcp-queue-search"),
                    &mut app.mcp_ui.queue_search,
                    gettext(locale, "Search agent, chat, or text").as_ref(),
                    width,
                );
                ui.add_space(12.0);

                // Category filter rows with live counts.
                let total = items.len();
                let messages_count = items.iter().filter(|i| i.preview.is_message()).count();
                let reactions_count = total.saturating_sub(messages_count);
                let timed_out_count = items
                    .iter()
                    .filter(|i| i.reason == QueueReason::PopupTimedOut)
                    .count();

                egui::ScrollArea::vertical()
                    .id_salt("mcp-queue-categories")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for filter in McpQueueFilter::ALL {
                            let selected = app.mcp_ui.queue_filter == filter;
                            let (icon, accent, count) = match filter {
                                McpQueueFilter::All => (Icon::ListChecks, palette.accent, total),
                                McpQueueFilter::Messages => (
                                    Icon::MessageCircle,
                                    Color32::from_rgb(0x00, 0xa8, 0x84),
                                    messages_count,
                                ),
                                McpQueueFilter::Reactions => (
                                    Icon::Smile,
                                    Color32::from_rgb(0x8b, 0x5c, 0xf6),
                                    reactions_count,
                                ),
                                McpQueueFilter::TimedOut => {
                                    (Icon::Clock, palette.warning, timed_out_count)
                                }
                            };
                            let label = gettext(locale, filter.label());
                            if category_row(
                                ui,
                                &palette,
                                icon,
                                accent,
                                label.as_ref(),
                                count,
                                selected,
                            )
                            .clicked()
                            {
                                app.mcp_ui.queue_filter = filter;
                            }
                        }

                        ui.add_space(14.0);

                        // Calm explanatory card.
                        Frame::new()
                            .fill(palette.surface)
                            .stroke(Stroke::new(1.0, palette.outline))
                            .corner_radius(CornerRadius::same(theme::RADIUS + 2))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    theme::icon(ui, Icon::Shield, 15.0, palette.accent);
                                    theme::text(
                                        ui,
                                        gettext(locale, "How Review Queue works"),
                                        theme::semibold(12.5),
                                        palette.text,
                                    );
                                });
                                ui.add_space(6.0);
                                theme::paragraph(
                                    ui,
                                    gettext(
                                        locale,
                                        "Only one confirmation popup appears at a time. Timed-out or concurrent AI write requests wait safely here, and agents are told not to resend them.",
                                    ),
                                    theme::regular(11.5),
                                    palette.secondary,
                                );
                                ui.add_space(8.0);
                                if compact_pill_button(
                                    ui,
                                    gettext(locale, "Manage Chat Access").as_ref(),
                                    Icon::Lock,
                                    palette.panel,
                                    palette.surface_hover,
                                    palette.text,
                                    Some(palette.outline),
                                )
                                .clicked()
                                {
                                    app.actions.push(Action::McpOpenChatAccessSettings);
                                }
                            });
                    });
            });
    });

    let width = response.response.rect.width();
    if (width - app.settings.sidebar_width).abs() > 1.0 {
        app.settings.sidebar_width = width;
    }
    widgets::paint_edge_beside(ui, &palette, response.response.rect);
}

/// Main right workspace for `Page::McpQueue`.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let all_items = app.mcp.review_queue_snapshot();
    let multi_account = app.accounts.len() > 1;
    let query = app.mcp_ui.queue_search.trim().to_lowercase();

    let filtered: Vec<QueuedWriteItem> = all_items
        .iter()
        .filter(|item| {
            let filter_ok = match app.mcp_ui.queue_filter {
                McpQueueFilter::All => true,
                McpQueueFilter::Messages => item.preview.is_message(),
                McpQueueFilter::Reactions => !item.preview.is_message(),
                McpQueueFilter::TimedOut => item.reason == QueueReason::PopupTimedOut,
            };
            if !filter_ok {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            item.agent_name.to_lowercase().contains(&query)
                || item.chat_title.to_lowercase().contains(&query)
                || item.preview.short_summary().to_lowercase().contains(&query)
        })
        .cloned()
        .collect();

    let total_count = all_items.len();
    let has_messages = all_items.iter().any(|i| i.preview.is_message());

    // Top bar header matching WhatZap Desktop's calm native workspace.
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(0.0, Color32::TRANSPARENT))
        .inner_margin(Margin {
            left: 24,
            right: 24,
            top: 16,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        theme::text(
                            ui,
                            gettext(locale, "Pending AI Write Requests"),
                            theme::bold(18.5),
                            palette.text,
                        );
                        ui.add_space(6.0);
                        let badge_bg = if total_count > 0 {
                            palette.accent.gamma_multiply(0.18)
                        } else {
                            palette.surface
                        };
                        let badge_fg = if total_count > 0 {
                            palette.accent
                        } else {
                            palette.secondary
                        };
                        pill_badge(
                            ui,
                            &gettext(locale, "{count} waiting")
                                .replace("{count}", &total_count.to_string()),
                            badge_bg,
                            badge_fg,
                        );
                    });
                    theme::text(
                        ui,
                        gettext(
                            locale,
                            "Approve to send now, save to a chat's draft composer, or dismiss.",
                        ),
                        theme::regular(12.5),
                        palette.secondary,
                    );
                });

                if total_count > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if compact_pill_button(
                            ui,
                            gettext(locale, "Dismiss all").as_ref(),
                            Icon::Trash,
                            palette.danger.gamma_multiply(0.14),
                            palette.danger.gamma_multiply(0.24),
                            palette.danger,
                            Some(palette.danger.gamma_multiply(0.4)),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::McpQueueDismissAll);
                        }
                        if has_messages
                            && compact_pill_button(
                                ui,
                                gettext(locale, "Save all drafts").as_ref(),
                                Icon::SquarePen,
                                palette.surface,
                                palette.surface_hover,
                                palette.text,
                                Some(palette.outline),
                            )
                            .clicked()
                        {
                            app.actions.push(Action::McpQueueSaveAllDrafts);
                        }
                        if compact_pill_button(
                            ui,
                            gettext(locale, "Send all").as_ref(),
                            Icon::CheckCheck,
                            palette.accent,
                            palette.accent_hover,
                            palette.on_accent,
                            None,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::McpQueueApproveAll);
                        }
                    });
                }
            });
        });

    // Subtle 1px divider under top bar.
    let (div_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(div_rect, 0.0, palette.outline);

    // Body area.
    if filtered.is_empty() {
        empty_state(app, ui, &palette, total_count > 0);
        return;
    }

    let now_unix = unix_now();
    egui::ScrollArea::vertical()
        .id_salt("mcp-queue-list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin::symmetric(24, 18))
                .show(ui, |ui| {
                    let max_w = ui.available_width().min(820.0);
                    ui.set_max_width(max_w);
                    ui.spacing_mut().item_spacing.y = 14.0;

                    for item in &filtered {
                        let account_label = app
                            .accounts
                            .iter()
                            .find(|a| a.id == item.account_id)
                            .and_then(|a| a.me_name.clone().or_else(|| a.me.clone()))
                            .unwrap_or_else(|| format!("Account {}", item.account_id.as_str()));
                        draw_queue_card(
                            app,
                            ui,
                            &palette,
                            item,
                            multi_account.then_some(account_label.as_str()),
                            now_unix,
                        );
                    }
                    ui.add_space(16.0);
                });
        });
}

fn empty_state(app: &mut App, ui: &mut egui::Ui, palette: &Palette, has_hidden_by_filter: bool) {
    let locale = app.locale;
    ui.centered_and_justified(|ui| {
        Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(theme::RADIUS + 6))
            .inner_margin(Margin::symmetric(32, 28))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.vertical_centered(|ui| {
                    let (badge, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                    ui.painter().rect_filled(
                        badge,
                        CornerRadius::same(14),
                        palette.accent.gamma_multiply(0.15),
                    );
                    theme::paint_icon(ui, Icon::ListChecks, badge, 26.0, palette.accent);
                    ui.add_space(14.0);
                    if has_hidden_by_filter {
                        theme::text(
                            ui,
                            gettext(locale, "No matching queued requests"),
                            theme::bold(16.5),
                            palette.text,
                        );
                        ui.add_space(6.0);
                        theme::paragraph(
                            ui,
                            gettext(
                                locale,
                                "Try clearing your search or switching back to All queued in the sidebar.",
                            ),
                            theme::regular(13.0),
                            palette.secondary,
                        );
                    } else {
                        theme::text(
                            ui,
                            gettext(locale, "Review Queue is empty"),
                            theme::bold(16.5),
                            palette.text,
                        );
                        ui.add_space(6.0);
                        theme::paragraph(
                            ui,
                            gettext(
                                locale,
                                "When an AI agent tries to send a message while you are away or another approval popup is open, it will land here safely for your review.",
                            ),
                            theme::regular(13.0),
                            palette.secondary,
                        );
                        ui.add_space(14.0);
                        if compact_pill_button(
                            ui,
                            gettext(locale, "Open MCP & Webhooks settings").as_ref(),
                            Icon::Settings,
                            palette.accent,
                            palette.accent_hover,
                            palette.on_accent,
                            None,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::SelectSettingsTab(SettingsTab::Mcp));
                            app.actions.push(Action::McpSelectSubTab(McpSubTab::Server));
                            app.actions.push(Action::Open(Page::Settings));
                        }
                    }
                });
            });
    });
}

fn draw_queue_card(
    app: &mut App,
    ui: &mut egui::Ui,
    palette: &Palette,
    item: &QueuedWriteItem,
    account_label: Option<&str>,
    now_unix: i64,
) {
    let locale = app.locale;
    let is_editing = app
        .mcp_ui
        .queue_editing
        .as_ref()
        .is_some_and(|(id, _)| id == &item.id);

    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // 1. Header: Agent -> clickable Target Chat chip | Reason pill + relative age.
            ui.horizontal(|ui| {
                let agent_color =
                    AGENT_AVATAR_COLORS[item.agent_color_index % AGENT_AVATAR_COLORS.len()];
                paint_monogram_circle(ui, &item.agent_name, agent_color, 28.0);
                ui.vertical(|ui| {
                    theme::text(ui, &item.agent_name, theme::semibold(13.5), palette.text);
                    theme::text(
                        ui,
                        format!("{}…", item.agent_prefix),
                        theme::regular(11.0),
                        palette.dim,
                    );
                });

                ui.add_space(4.0);
                theme::text(ui, "→", theme::bold(15.0), palette.accent);
                ui.add_space(4.0);

                // Clickable target chat chip to jump straight to that chat.
                let chat_chip = Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(CornerRadius::same(99))
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            theme::icon(ui, Icon::MessageCircle, 13.0, palette.accent);
                            theme::text(ui, &item.chat_title, theme::semibold(12.5), palette.text);
                            if let Some(acct) = account_label {
                                theme::text(
                                    ui,
                                    format!("· {acct}"),
                                    theme::regular(11.0),
                                    palette.secondary,
                                );
                            }
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(gettext(locale, "Open this chat").as_ref());
                if chat_chip.clicked() {
                    app.actions.push(Action::McpQueueOpenChat {
                        account_id: item.account_id.clone(),
                        chat_id: item.chat_id.clone(),
                    });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    theme::text(
                        ui,
                        relative_age(now_unix, item.queued_at),
                        theme::regular(11.5),
                        palette.dim,
                    );
                    ui.add_space(4.0);
                    let (reason_bg, reason_fg) = match item.reason {
                        QueueReason::PopupTimedOut => {
                            (palette.warning.gamma_multiply(0.18), palette.warning)
                        }
                        QueueReason::PopupBusy => (
                            Color32::from_rgb(0x3b, 0x82, 0xf6).gamma_multiply(0.18),
                            Color32::from_rgb(0x60, 0xa5, 0xfa),
                        ),
                        QueueReason::DeferredByUser => {
                            (palette.accent.gamma_multiply(0.16), palette.accent)
                        }
                    };
                    pill_badge(
                        ui,
                        gettext(locale, item.reason.label()).as_ref(),
                        reason_bg,
                        reason_fg,
                    );
                });
            });

            ui.add_space(12.0);

            // 2. WhatsApp-themed preview canvas (with optional inline editor for messages).
            Frame::new()
                .fill(palette.chat)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS + 2))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match &item.preview {
                        McpWritePreview::SendMessage { text, reply_to } => {
                            if is_editing {
                                if let Some((_, ref mut draft_buf)) = app.mcp_ui.queue_editing {
                                    if let Some(quoted) = reply_to {
                                        draw_quoted_strip(
                                            ui,
                                            palette,
                                            &quoted.sender_name,
                                            &quoted.summary,
                                        );
                                        ui.add_space(8.0);
                                    }
                                    let hint = theme::hint_text(
                                        ui,
                                        gettext(locale, "Edit message before sending…").as_ref(),
                                        theme::regular(13.5),
                                        palette.dim,
                                    );
                                    ui.add(
                                        TextEdit::multiline(draft_buf)
                                            .id_salt(("mcp-queue-edit", &item.id))
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(3)
                                            .hint_text(hint)
                                            .font(theme::regular(13.5)),
                                    );
                                    let updated_text = draft_buf.clone();
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        if compact_pill_button(
                                            ui,
                                            gettext(locale, "Save edit").as_ref(),
                                            Icon::Check,
                                            palette.accent,
                                            palette.accent_hover,
                                            palette.on_accent,
                                            None,
                                        )
                                        .clicked()
                                        {
                                            app.actions.push(Action::McpQueueUpdateText {
                                                item_id: item.id.clone(),
                                                text: updated_text,
                                            });
                                        }
                                        if compact_pill_button(
                                            ui,
                                            gettext(locale, "Cancel").as_ref(),
                                            Icon::X,
                                            palette.surface,
                                            palette.surface_hover,
                                            palette.text,
                                            Some(palette.outline),
                                        )
                                        .clicked()
                                        {
                                            app.mcp_ui.queue_editing = None;
                                        }
                                    });
                                }
                            } else {
                                ui.with_layout(Layout::top_down(Align::Max), |ui| {
                                    let bubble_max = (ui.available_width() * 0.86).max(220.0);
                                    Frame::new()
                                        .fill(palette.bubble_out)
                                        .stroke(Stroke::new(
                                            0.8,
                                            palette.accent.gamma_multiply(0.35),
                                        ))
                                        .corner_radius(CornerRadius {
                                            nw: 12,
                                            ne: 4,
                                            sw: 12,
                                            se: 12,
                                        })
                                        .inner_margin(Margin::symmetric(12, 9))
                                        .show(ui, |ui| {
                                            ui.set_max_width(bubble_max);
                                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                                if let Some(quoted) = reply_to {
                                                    draw_quoted_strip(
                                                        ui,
                                                        palette,
                                                        &quoted.sender_name,
                                                        &quoted.summary,
                                                    );
                                                    ui.add_space(6.0);
                                                }
                                                theme::paragraph(
                                                    ui,
                                                    text,
                                                    theme::regular(14.0),
                                                    palette.text,
                                                );
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Min),
                                                        |ui| {
                                                            if theme::icon_button(
                                                                ui,
                                                                Icon::Pencil,
                                                                12.0,
                                                                palette.secondary,
                                                                palette.text,
                                                                gettext(locale, "Edit message text")
                                                                    .as_ref(),
                                                            )
                                                            .clicked()
                                                            {
                                                                app.mcp_ui.queue_editing = Some((
                                                                    item.id.clone(),
                                                                    text.clone(),
                                                                ));
                                                            }
                                                            theme::text(
                                                                ui,
                                                                gettext(locale, "Queued draft"),
                                                                theme::regular(10.5),
                                                                palette.secondary,
                                                            );
                                                        },
                                                    );
                                                });
                                            });
                                        });
                                });
                            }
                        }
                        McpWritePreview::SendReaction {
                            message_id,
                            emoji,
                            target_summary,
                        } => {
                            Frame::new()
                                .fill(palette.bubble_in)
                                .stroke(Stroke::new(1.0, palette.outline))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::symmetric(12, 10))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    theme::text(
                                        ui,
                                        target_summary
                                            .as_deref()
                                            .filter(|s| !s.is_empty())
                                            .unwrap_or(message_id.as_str()),
                                        theme::regular(13.5),
                                        palette.text,
                                    );
                                    ui.add_space(8.0);
                                    let label = if emoji.is_empty() {
                                        gettext(locale, "Remove reaction").into_owned()
                                    } else {
                                        format!("{emoji}  {}", gettext(locale, "Add reaction"))
                                    };
                                    pill_badge(
                                        ui,
                                        &label,
                                        palette.accent.gamma_multiply(0.22),
                                        palette.text,
                                    );
                                });
                        }
                    }
                });

            ui.add_space(12.0);

            // 3. Action bar: Send now | Save as Draft | Always in this chat | (right) Dismiss
            ui.horizontal_wrapped(|ui| {
                if compact_pill_button(
                    ui,
                    gettext(locale, "Send now").as_ref(),
                    Icon::Send,
                    palette.accent,
                    palette.accent_hover,
                    palette.on_accent,
                    None,
                )
                .clicked()
                {
                    app.actions.push(Action::McpQueueApprove {
                        item_id: item.id.clone(),
                        trust: None,
                    });
                }

                if item.preview.is_message()
                    && compact_pill_button(
                        ui,
                        gettext(locale, "Save as Draft").as_ref(),
                        Icon::SquarePen,
                        palette.panel,
                        palette.surface_hover,
                        palette.text,
                        Some(palette.outline),
                    )
                    .clicked()
                {
                    app.actions.push(Action::McpQueueSaveDraft(item.id.clone()));
                }

                if compact_pill_button(
                    ui,
                    gettext(locale, "Send & always allow in chat").as_ref(),
                    Icon::Shield,
                    palette.panel,
                    palette.surface_hover,
                    palette.text,
                    Some(palette.outline),
                )
                .on_hover_text(
                    gettext(
                        locale,
                        "Sends now and auto-approves future writes in this chat for {agent} only",
                    )
                    .replace("{agent}", &item.agent_name),
                )
                .clicked()
                {
                    app.actions.push(Action::McpQueueApprove {
                        item_id: item.id.clone(),
                        trust: Some(McpQueueTrust::AlwaysForChat),
                    });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if compact_pill_button(
                        ui,
                        gettext(locale, "Dismiss").as_ref(),
                        Icon::X,
                        palette.danger.gamma_multiply(0.14),
                        palette.danger.gamma_multiply(0.25),
                        palette.danger,
                        Some(palette.danger.gamma_multiply(0.45)),
                    )
                    .clicked()
                    {
                        app.actions.push(Action::McpQueueDismiss(item.id.clone()));
                    }
                });
            });
        });
}

fn category_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    accent: Color32,
    label: &str,
    count: usize,
    selected: bool,
) -> egui::Response {
    let desired = vec2(ui.available_width(), 40.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let bg = if selected {
        palette.surface_active
    } else if response.hovered() {
        palette.surface_hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS), bg);
    }

    let badge_rect = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(26.0, 26.0));
    ui.painter()
        .rect_filled(badge_rect, CornerRadius::same(7), accent.gamma_multiply(0.16));
    theme::paint_icon(ui, icon, badge_rect, 15.0, accent);

    let count_text = count.to_string();
    let count_galley = ui.painter().layout_no_wrap(
        count_text,
        theme::semibold(11.5),
        if count > 0 { palette.text } else { palette.dim },
    );
    let count_w = (count_galley.size().x + 14.0).max(24.0);
    let count_rect = Rect::from_center_size(
        pos2(rect.right() - count_w / 2.0 - 8.0, rect.center().y),
        vec2(count_w, 20.0),
    );
    ui.painter().rect_filled(
        count_rect,
        CornerRadius::same(10),
        if count > 0 && selected {
            palette.accent.gamma_multiply(0.24)
        } else {
            palette.surface
        },
    );
    ui.painter().galley(
        pos2(
            count_rect.center().x - count_galley.size().x / 2.0,
            count_rect.center().y - count_galley.size().y / 2.0,
        ),
        count_galley,
        palette.text,
    );

    let label_max = (count_rect.left() - (badge_rect.right() + 14.0)).max(40.0);
    let label_galley = ui.painter().layout(
        label.to_string(),
        if selected {
            theme::semibold(13.5)
        } else {
            theme::regular(13.5)
        },
        palette.text,
        label_max,
    );
    ui.painter().galley(
        pos2(
            badge_rect.right() + 10.0,
            rect.center().y - label_galley.size().y / 2.0,
        ),
        label_galley,
        palette.text,
    );

    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn compact_pill_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Icon,
    fill: Color32,
    hover: Color32,
    fg: Color32,
    border: Option<Color32>,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), theme::semibold(12.5), fg);
    let width = galley.size().x + 38.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    let bg = if response.hovered() { hover } else { fill };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme::RADIUS + 1), bg);
    if let Some(stroke_color) = border {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS + 1),
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );
    }
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(14.0, 14.0));
    theme::paint_icon(ui, icon, icon_rect, 14.0, fg);
    ui.painter().galley(
        pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn relative_age(now: i64, then: i64) -> String {
    let diff = now.saturating_sub(then).max(0);
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}
