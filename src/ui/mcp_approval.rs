//! Custom WhatsApp-themed Write-Guard confirmation popup for mutating MCP calls
//! (`send_message`, `send_reaction`).

use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, Sense, Stroke, pos2, vec2,
};

use crate::app::App;
use crate::i18n::gettext;
use crate::mcp::approval::{ApprovalDecision, McpWritePreview};
use crate::mcp::config::ChatAccessLevel;
use crate::model::{Action, ChatId};
use crate::theme::{self, Icon, Palette};

/// Distinct WhatsApp-harmonized accent tones for agent monogram badges.
pub(super) const AGENT_AVATAR_COLORS: [Color32; 6] = [
    Color32::from_rgb(0x00, 0xa8, 0x84), // WhatsApp Teal
    Color32::from_rgb(0x3b, 0x82, 0xf6), // Cobalt
    Color32::from_rgb(0x8b, 0x5c, 0xf6), // Violet
    Color32::from_rgb(0xf5, 0x9e, 0x0b), // Amber
    Color32::from_rgb(0xec, 0x48, 0x99), // Rose
    Color32::from_rgb(0x14, 0xb8, 0xa6), // Cyan
];

pub fn is_open(app: &App) -> bool {
    app.mcp_ui.active_approval.is_some()
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(ref active) = app.mcp_ui.active_approval else {
        return;
    };

    let now = Instant::now();
    let palette = app.palette;
    let locale = app.locale;
    let screen = ctx.content_rect();
    let multi_account = app.accounts.len() > 1;
    let queued_waiting = app.mcp.review_queue_len();

    // Extract display snapshot of the single active approval request.
    let request_id = active.request_id.clone();
    let agent_name = active.agent_name.clone();
    let agent_prefix = active.agent_prefix.clone();
    let agent_color_idx = active.agent_color_index;
    let account_label = app
        .accounts
        .iter()
        .find(|a| a.id == active.account_id)
        .and_then(|a| a.me_name.clone().or_else(|| a.me.clone()))
        .unwrap_or_else(|| format!("Account {}", active.account_id.as_str()));
    let chat_title = active.chat_title.clone();
    let preview = active.preview.clone();
    let remaining_secs = active.remaining_secs(now);
    let remaining_frac = active.remaining_fraction(now);

    // Sync default-all draft choices if this is a bulk AccessRequest.
    if let McpWritePreview::AccessRequest { ref chats, .. } = preview
        && app.mcp_ui.access_draft_choices.len() != chats.len()
    {
        app.mcp_ui.access_draft_choices = chats
            .iter()
            .map(|c| (c.chat_id.clone(), true, c.requested_level))
            .collect();
    }

    // Keyboard shortcuts: Esc = Deny, Enter = Allow once / Grant Selected.
    let mut chosen: Option<ApprovalDecision> = None;
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        chosen = Some(ApprovalDecision::Deny);
    } else if ctx.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.any()) {
        if preview.is_access_request() {
            let grants: Vec<(ChatId, ChatAccessLevel)> = app
                .mcp_ui
                .access_draft_choices
                .iter()
                .filter(|(_, selected, _)| *selected)
                .map(|(id, _, lvl)| (id.clone(), *lvl))
                .collect();
            chosen = Some(if grants.is_empty() {
                ApprovalDecision::Deny
            } else {
                ApprovalDecision::GrantChats(grants)
            });
        } else {
            chosen = Some(ApprovalDecision::AllowOnce);
        }
    }

    // Fullscreen frosted-glass backdrop matching WhatZap's native modal feel.
    egui::Area::new(egui::Id::unique("whatzap-mcp-approval-backdrop"))
        .fixed_pos(screen.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().add(super::glass::backdrop(rect));
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 165));
        });

    let card_width = if preview.is_access_request() {
        560.0_f32.min((screen.width() - 48.0).max(300.0))
    } else {
        500.0_f32.min((screen.width() - 48.0).max(280.0))
    };
    let frame = Frame::new()
        .fill(palette.overlay)
        .stroke(Stroke::new(1.2, palette.accent.gamma_multiply(0.75)))
        .corner_radius(CornerRadius::same(theme::RADIUS + 8))
        .inner_margin(Margin::same(22))
        .shadow(palette.modal_shadow());

    egui::Window::new(gettext(locale, "MCP write approval"))
        .id(egui::Id::unique("whatzap-mcp-approval-modal"))
        .order(egui::Order::Foreground)
        .title_bar(false)
        .resizable(false)
        .auto_sized()
        .frame(frame)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(card_width);

            // 1. Header bar with WhatsApp shield badge, title, and optional queued counter pill.
            ui.horizontal(|ui| {
                let (badge_rect, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                ui.painter().rect_filled(
                    badge_rect,
                    CornerRadius::same(11),
                    palette.accent.gamma_multiply(0.18),
                );
                ui.painter().rect_stroke(
                    badge_rect,
                    CornerRadius::same(11),
                    Stroke::new(1.0, palette.accent.gamma_multiply(0.55)),
                    egui::StrokeKind::Inside,
                );
                let header_icon = match preview {
                    McpWritePreview::SendMessage { .. } => Icon::Send,
                    McpWritePreview::SendReaction { .. } => Icon::Smile,
                    McpWritePreview::AccessRequest { .. } => Icon::Shield,
                    McpWritePreview::ScheduleMessage { .. } => Icon::Clock,
                    McpWritePreview::CancelScheduledMessage { .. } => Icon::CircleX,
                    McpWritePreview::EditMessage { .. } => Icon::Pencil,
                    McpWritePreview::DeleteMessage { .. } => Icon::Trash,
                    McpWritePreview::ForwardMessage { .. } => Icon::Forward,
                    McpWritePreview::StarMessage { starred, .. } => {
                        if starred { Icon::StarFill } else { Icon::StarOff }
                    }
                    McpWritePreview::PinMessage { pinned, .. } => {
                        if pinned { Icon::Pin } else { Icon::PinOff }
                    }
                    McpWritePreview::SendPoll { .. } | McpWritePreview::VotePoll { .. } => {
                        Icon::ListChecks
                    }
                    McpWritePreview::SetChatState { .. } => Icon::Settings,
                    McpWritePreview::PublishStatus { .. } => Icon::CircleDashed,
                    McpWritePreview::LikeStatus { .. } => Icon::Heart,
                    McpWritePreview::DeleteStatus { .. } => Icon::Trash,
                };
                theme::paint_icon(ui, header_icon, badge_rect, 18.0, palette.accent);

                ui.add_space(6.0);
                ui.vertical(|ui| {
                    let (heading, subheading) = match preview {
                        McpWritePreview::SendMessage { .. } => (
                            gettext(locale, "Agent wants to send a message"),
                            gettext(locale, "Review before WhatZap Desktop sends this to WhatsApp"),
                        ),
                        McpWritePreview::SendReaction { .. } => (
                            gettext(locale, "Agent wants to react to a message"),
                            gettext(locale, "Review before WhatZap Desktop sends this to WhatsApp"),
                        ),
                        McpWritePreview::AccessRequest { .. } => (
                            gettext(locale, "Agent requests access to chats"),
                            gettext(locale, "Select which chats to allow for this agent"),
                        ),
                        McpWritePreview::ScheduleMessage { .. } => (
                            gettext(locale, "Agent wants to schedule a message"),
                            gettext(locale, "Review scheduled delivery time and message"),
                        ),
                        McpWritePreview::CancelScheduledMessage { .. } => (
                            gettext(locale, "Agent wants to cancel a scheduled message"),
                            gettext(locale, "This will cancel the scheduled send on WhatsApp"),
                        ),
                        McpWritePreview::EditMessage { .. } => (
                            gettext(locale, "Agent wants to edit a message"),
                            gettext(locale, "Review the updated message text"),
                        ),
                        McpWritePreview::DeleteMessage { for_everyone, .. } => (
                            if for_everyone {
                                gettext(locale, "Agent wants to delete a message for everyone")
                            } else {
                                gettext(locale, "Agent wants to delete a message for you")
                            },
                            gettext(locale, "Review before removing this message"),
                        ),
                        McpWritePreview::ForwardMessage { .. } => (
                            gettext(locale, "Agent wants to forward a message"),
                            gettext(locale, "Review the source message and destination chat"),
                        ),
                        McpWritePreview::StarMessage { starred, .. } => (
                            if starred {
                                gettext(locale, "Agent wants to star a message")
                            } else {
                                gettext(locale, "Agent wants to unstar a message")
                            },
                            gettext(locale, "Syncs starred state across your devices"),
                        ),
                        McpWritePreview::PinMessage { pinned, .. } => (
                            if pinned {
                                gettext(locale, "Agent wants to pin a message")
                            } else {
                                gettext(locale, "Agent wants to unpin a message")
                            },
                            gettext(locale, "Updates pinned messages in this chat"),
                        ),
                        McpWritePreview::SendPoll { .. } => (
                            gettext(locale, "Agent wants to create a poll"),
                            gettext(locale, "Review the question and options before sending"),
                        ),
                        McpWritePreview::VotePoll { .. } => (
                            gettext(locale, "Agent wants to vote in a poll"),
                            gettext(locale, "Review the selected poll option(s)"),
                        ),
                        McpWritePreview::SetChatState { .. } => (
                            gettext(locale, "Agent wants to update chat settings"),
                            gettext(locale, "Review pin, archive, favorite, or mute changes"),
                        ),
                        McpWritePreview::PublishStatus { .. } => (
                            gettext(locale, "Agent wants to post a WhatsApp Status"),
                            gettext(locale, "Review before publishing to your Status"),
                        ),
                        McpWritePreview::LikeStatus { like, .. } => (
                            if like {
                                gettext(locale, "Agent wants to like a Status")
                            } else {
                                gettext(locale, "Agent wants to remove a Status like")
                            },
                            gettext(locale, "Review before reacting to this Status"),
                        ),
                        McpWritePreview::DeleteStatus { .. } => (
                            gettext(locale, "Agent wants to delete your Status"),
                            gettext(locale, "This will delete your published Status update"),
                        ),
                    };
                    theme::text(ui, heading, theme::bold(17.0), palette.text);
                    theme::text(ui, subheading, theme::regular(12.0), palette.secondary);
                });

                if queued_waiting > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        pill_badge(
                            ui,
                            &gettext(locale, "+{count} queued")
                                .replace("{count}", &queued_waiting.to_string()),
                            palette.accent.gamma_multiply(0.16),
                            palette.accent,
                        );
                    });
                }
            });

            ui.add_space(10.0);

            // 2. Animated countdown bar (moves safely into Review Queue when timer ends).
            let bar_color = if remaining_secs <= 10.0 {
                palette.danger
            } else if remaining_secs <= 25.0 {
                palette.warning
            } else {
                palette.accent
            };
            ui.horizontal(|ui| {
                let bar_w = (ui.available_width() - 104.0).max(80.0);
                let (track_rect, _) = ui.allocate_exact_size(vec2(bar_w, 5.0), Sense::hover());
                ui.painter()
                    .rect_filled(track_rect, CornerRadius::same(3), palette.surface);
                let fill_w = (track_rect.width() * remaining_frac).max(2.0);
                let fill_rect =
                    Rect::from_min_size(track_rect.min, vec2(fill_w, track_rect.height()));
                ui.painter()
                    .rect_filled(fill_rect, CornerRadius::same(3), bar_color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    theme::text(
                        ui,
                        gettext(locale, "{secs}s -> Queue")
                            .replace("{secs}", &(remaining_secs.ceil() as u64).to_string()),
                        theme::medium(11.0),
                        bar_color,
                    );
                });
            });

            ui.add_space(12.0);

            // 3. Agent -> Target Chat routing card.
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS + 2))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let agent_color =
                            AGENT_AVATAR_COLORS[agent_color_idx % AGENT_AVATAR_COLORS.len()];
                        paint_monogram_circle(ui, &agent_name, agent_color, 26.0);
                        ui.vertical(|ui| {
                            theme::text(ui, &agent_name, theme::semibold(13.5), palette.text);
                            theme::text(
                                ui,
                                format!("{agent_prefix}…"),
                                theme::regular(11.0),
                                palette.dim,
                            );
                        });
                        ui.add_space(6.0);
                        theme::text(ui, "→", theme::bold(15.0), palette.accent);
                        ui.add_space(6.0);
                        paint_monogram_circle(ui, &chat_title, palette.accent, 26.0);
                        ui.vertical(|ui| {
                            theme::text(ui, &chat_title, theme::semibold(13.5), palette.text);
                            if multi_account {
                                theme::text(
                                    ui,
                                    &account_label,
                                    theme::regular(11.0),
                                    palette.secondary,
                                );
                            } else {
                                theme::text(
                                    ui,
                                    gettext(locale, "WhatsApp chat"),
                                    theme::regular(11.0),
                                    palette.dim,
                                );
                            }
                        });
                    });
                });

            ui.add_space(12.0);

            // 4. Authentic WhatsApp-style outgoing message bubble preview.
            Frame::new()
                .fill(palette.chat)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS + 4))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match &preview {
                        McpWritePreview::AccessRequest { summary, chats } => {
                            if let Some(summary_text) =
                                summary.as_deref().map(str::trim).filter(|s| !s.is_empty())
                            {
                                theme::paragraph(
                                    ui,
                                    summary_text,
                                    theme::regular(13.0),
                                    palette.text,
                                );
                                ui.add_space(8.0);
                            }

                            let total_count = chats.len();
                            let selected_count = app
                                .mcp_ui
                                .access_draft_choices
                                .iter()
                                .filter(|(_, s, _)| *s)
                                .count();

                            ui.horizontal(|ui| {
                                theme::text(
                                    ui,
                                    gettext(locale, "{selected} of {total} selected")
                                        .replace("{selected}", &selected_count.to_string())
                                        .replace("{total}", &total_count.to_string()),
                                    theme::semibold(12.0),
                                    palette.accent,
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let all_selected = selected_count == total_count && total_count > 0;
                                    let toggle_label = if all_selected {
                                        gettext(locale, "Clear all")
                                    } else {
                                        gettext(locale, "Select all")
                                    };
                                    if pill_button(
                                        ui,
                                        toggle_label.as_ref(),
                                        11.5,
                                        palette.surface,
                                        palette.accent,
                                        Some(palette.outline),
                                    )
                                    .clicked()
                                    {
                                        let next = !all_selected;
                                        for (_, selected, _) in &mut app.mcp_ui.access_draft_choices {
                                            *selected = next;
                                        }
                                    }
                                });
                            });

                            ui.add_space(8.0);

                            egui::ScrollArea::vertical()
                                .id_salt(("mcp-access-req-list", &request_id))
                                .min_scrolled_height(0.0)
                                .max_height(210.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    for (idx, item) in chats.iter().enumerate() {
                                        let Some((_, selected, level)) =
                                            app.mcp_ui.access_draft_choices.get_mut(idx)
                                        else {
                                            continue;
                                        };
                                        let is_channel = item.chat_kind == "channel";
                                        if is_channel && *level == ChatAccessLevel::Full {
                                            *level = ChatAccessLevel::ReadOnly;
                                        }
                                        Frame::new()
                                            .fill(palette.surface)
                                            .stroke(Stroke::new(
                                                1.0,
                                                if *selected {
                                                    palette.accent.gamma_multiply(0.45)
                                                } else {
                                                    palette.outline
                                                },
                                            ))
                                            .corner_radius(CornerRadius::same(theme::RADIUS))
                                            .inner_margin(Margin::symmetric(10, 8))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    ui.checkbox(selected, "");
                                                    paint_monogram_circle(
                                                        ui,
                                                        &item.chat_title,
                                                        if item.chat_kind == "group" {
                                                            palette.accent
                                                        } else {
                                                            palette.secondary
                                                        },
                                                        24.0,
                                                    );
                                                    ui.vertical(|ui| {
                                                        ui.horizontal_wrapped(|ui| {
                                                            theme::text(
                                                                ui,
                                                                &item.chat_title,
                                                                theme::semibold(13.0),
                                                                palette.text,
                                                            );
                                                            if item.chat_kind == "group" {
                                                                pill_badge(
                                                                    ui,
                                                                    &gettext(locale, "Group"),
                                                                    palette.panel,
                                                                    palette.dim,
                                                                );
                                                            } else if is_channel {
                                                                pill_badge(
                                                                    ui,
                                                                    &gettext(locale, "Channel"),
                                                                    palette.panel,
                                                                    palette.dim,
                                                                );
                                                            }
                                                            if item.relaxes_global_rule {
                                                                pill_badge(
                                                                    ui,
                                                                    &gettext(locale, "Global override"),
                                                                    palette.warning.gamma_multiply(0.20),
                                                                    palette.warning,
                                                                );
                                                            }
                                                        });
                                                        if !item.reason.trim().is_empty() {
                                                            theme::text(
                                                                ui,
                                                                item.reason.trim(),
                                                                theme::regular(11.0),
                                                                palette.secondary,
                                                            );
                                                        }
                                                    });

                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if is_channel {
                                                                pill_badge(
                                                                    ui,
                                                                    &gettext(locale, "Read-only"),
                                                                    palette.warning.gamma_multiply(0.18),
                                                                    palette.warning,
                                                                );
                                                            } else {
                                                                for candidate in [
                                                                    ChatAccessLevel::Full,
                                                                    ChatAccessLevel::ReadOnly,
                                                                ] {
                                                                    let active = *level == candidate;
                                                                    let (bg, fg) = if active {
                                                                        match candidate {
                                                                            ChatAccessLevel::Full => (
                                                                                palette.accent,
                                                                                palette.on_accent,
                                                                            ),
                                                                            ChatAccessLevel::ReadOnly => (
                                                                                palette.warning,
                                                                                Color32::from_rgb(20, 20, 20),
                                                                            ),
                                                                            ChatAccessLevel::Blocked => {
                                                                                (palette.danger, Color32::WHITE)
                                                                            }
                                                                        }
                                                                    } else {
                                                                        (palette.panel, palette.secondary)
                                                                    };
                                                                    if pill_button(
                                                                        ui,
                                                                        gettext(
                                                                            locale,
                                                                            candidate.label(),
                                                                        )
                                                                        .as_ref(),
                                                                        11.0,
                                                                        bg,
                                                                        fg,
                                                                        None,
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        *level = candidate;
                                                                    }
                                                                }
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                    }
                                });
                        }
                        other => {
                            draw_rich_write_preview(
                                ui,
                                &palette,
                                locale,
                                other,
                                (card_width - 70.0).max(200.0),
                                &request_id,
                                gettext(locale, "Pending approval").as_ref(),
                                None,
                            );
                        }
                    }
                });

            ui.add_space(14.0);

            if preview.is_access_request() {
                let grants: Vec<(ChatId, ChatAccessLevel)> = app
                    .mcp_ui
                    .access_draft_choices
                    .iter()
                    .filter(|(_, selected, _)| *selected)
                    .map(|(id, _, lvl)| (id.clone(), *lvl))
                    .collect();
                let selected_count = grants.len();
                let grant_label = if selected_count > 0 {
                    gettext(locale, "Grant Selected ({count}) (Enter)")
                        .replace("{count}", &selected_count.to_string())
                } else {
                    gettext(locale, "Select at least 1 chat").into_owned()
                };

                ui.columns(2, |cols| {
                    if styled_action_button(
                        &mut cols[0],
                        &gettext(locale, "Deny all (Esc)"),
                        Icon::X,
                        palette.danger.gamma_multiply(0.16),
                        palette.danger.gamma_multiply(0.28),
                        palette.danger,
                        Some(palette.danger.gamma_multiply(0.5)),
                    )
                    .clicked()
                    {
                        chosen = Some(ApprovalDecision::Deny);
                    }

                    let btn = styled_action_button(
                        &mut cols[1],
                        &grant_label,
                        Icon::Check,
                        if selected_count > 0 {
                            palette.accent
                        } else {
                            palette.surface
                        },
                        if selected_count > 0 {
                            palette.accent_hover
                        } else {
                            palette.surface
                        },
                        if selected_count > 0 {
                            palette.on_accent
                        } else {
                            palette.dim
                        },
                        (selected_count == 0).then_some(palette.outline),
                    );
                    if btn.clicked() && selected_count > 0 {
                        chosen = Some(ApprovalDecision::GrantChats(grants));
                    }
                });

                ui.add_space(8.0);

                if styled_action_button(
                    ui,
                    &gettext(locale, "Review later (Move to Queue)"),
                    Icon::Clock,
                    palette.surface,
                    palette.surface_hover,
                    palette.text,
                    Some(palette.outline),
                )
                .clicked()
                {
                    chosen = Some(ApprovalDecision::MoveToQueue);
                }
            } else {
                // 5. Primary decision row: Deny (Esc) | Allow once (Enter)
                ui.columns(2, |cols| {
                    if styled_action_button(
                        &mut cols[0],
                        &gettext(locale, "Deny (Esc)"),
                        Icon::X,
                        palette.danger.gamma_multiply(0.16),
                        palette.danger.gamma_multiply(0.28),
                        palette.danger,
                        Some(palette.danger.gamma_multiply(0.5)),
                    )
                    .clicked()
                    {
                        chosen = Some(ApprovalDecision::Deny);
                    }

                    if styled_action_button(
                        &mut cols[1],
                        &gettext(locale, "Allow once (Enter)"),
                        Icon::Check,
                        palette.accent,
                        palette.accent_hover,
                        palette.on_accent,
                        None,
                    )
                    .clicked()
                    {
                        chosen = Some(ApprovalDecision::AllowOnce);
                    }
                });

                ui.add_space(8.0);

                // 6. Secondary non-blocking actions: Save as Draft | Review later
                if matches!(
                    preview,
                    McpWritePreview::SendMessage { .. } | McpWritePreview::ScheduleMessage { .. }
                ) {
                    ui.columns(2, |cols| {
                        if styled_action_button(
                            &mut cols[0],
                            &gettext(locale, "Save as Draft"),
                            Icon::SquarePen,
                            palette.surface,
                            palette.surface_hover,
                            palette.text,
                            Some(palette.outline),
                        )
                        .clicked()
                        {
                            chosen = Some(ApprovalDecision::SaveAsDraft);
                        }

                        if styled_action_button(
                            &mut cols[1],
                            &gettext(locale, "Review later"),
                            Icon::Clock,
                            palette.surface,
                            palette.surface_hover,
                            palette.text,
                            Some(palette.outline),
                        )
                        .clicked()
                        {
                            chosen = Some(ApprovalDecision::MoveToQueue);
                        }
                    });
                } else if styled_action_button(
                    ui,
                    &gettext(locale, "Review later (Move to Queue)"),
                    Icon::Clock,
                    palette.surface,
                    palette.surface_hover,
                    palette.text,
                    Some(palette.outline),
                )
                .clicked()
                {
                    chosen = Some(ApprovalDecision::MoveToQueue);
                }

                ui.add_space(12.0);

                // 7. Scoped Trust Strip (strictly for THIS agent, never global).
                Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(CornerRadius::same(theme::RADIUS + 2))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::icon(ui, Icon::Shield, 14.0, palette.accent);
                            theme::text(
                                ui,
                                gettext(locale, "Always allow (for {agent} only)")
                                    .replace("{agent}", &agent_name),
                                theme::semibold(12.0),
                                palette.text,
                            );
                        });
                        ui.add_space(8.0);
                        ui.columns(2, |cols| {
                            if styled_action_button(
                                &mut cols[0],
                                &gettext(locale, "Always in this chat"),
                                Icon::MessageCircle,
                                palette.surface,
                                palette.surface_hover,
                                palette.text,
                                Some(palette.outline),
                            )
                            .clicked()
                            {
                                chosen = Some(ApprovalDecision::AllowAlwaysForChat);
                            }

                            if styled_action_button(
                                &mut cols[1],
                                &gettext(locale, "Always for {agent}").replace("{agent}", &agent_name),
                                Icon::Shield,
                                palette.surface,
                                palette.surface_hover,
                                palette.text,
                                Some(palette.outline),
                            )
                            .clicked()
                            {
                                chosen = Some(ApprovalDecision::AllowAlwaysForAgent);
                            }
                        });
                        ui.add_space(6.0);
                        theme::paragraph(
                            ui,
                            gettext(
                                locale,
                                "Scoped strictly to this agent. Other agents still ask for confirmation, and Read-only, Blocked, and Locked chats stay protected.",
                            ),
                            theme::regular(11.0),
                            palette.dim,
                        );
                    });
            }
        });

    if let Some(decision) = chosen {
        app.actions.push(Action::McpResolveApproval {
            request_id,
            decision,
        });
    }
}

pub(super) fn draw_quoted_strip(ui: &mut egui::Ui, palette: &Palette, sender: &str, summary: &str) {
    let resp = Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            0,
            0,
            0,
            if palette.dark { 60 } else { 18 },
        ))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin {
            left: 12,
            right: 10,
            top: 6,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.vertical(|ui| {
                theme::text(ui, sender, theme::semibold(11.5), palette.accent);
                theme::text(ui, summary, theme::regular(11.5), palette.secondary);
            });
        });
    let r = resp.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_max(pos2(r.left(), r.top()), pos2(r.left() + 3.5, r.bottom())),
        CornerRadius {
            nw: 6,
            sw: 6,
            ne: 0,
            se: 0,
        },
        palette.accent,
    );
}

pub(super) fn paint_monogram_circle(ui: &mut egui::Ui, name: &str, color: Color32, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), size / 2.0, color.gamma_multiply(0.24));
    ui.painter().circle_stroke(
        rect.center(),
        size / 2.0,
        Stroke::new(1.0, color.gamma_multiply(0.65)),
    );
    let mut parts = name.split_whitespace();
    let first = parts.next().and_then(|w| w.chars().next()).unwrap_or('?');
    let initials: String = match parts.next().and_then(|w| w.chars().next()) {
        Some(second) => format!("{}{}", first.to_uppercase(), second.to_uppercase()),
        None => first.to_uppercase().to_string(),
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initials,
        theme::bold(size * 0.40),
        color,
    );
}

pub(super) fn pill_badge(ui: &mut egui::Ui, label: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            theme::text(ui, label, theme::medium(11.0), fg);
        });
}

pub(super) fn pill_button(
    ui: &mut egui::Ui,
    label: &str,
    size: f32,
    fill: Color32,
    fg: Color32,
    border: Option<Color32>,
) -> egui::Response {
    let font = theme::medium(size);
    let galley = if label.chars().any(crate::bidi::is_rtl) {
        crate::bidi::layout_job(
            ui,
            egui::text::LayoutJob::simple_singleline(label.to_string(), font, fg),
        )
    } else {
        ui.painter().layout_no_wrap(label.to_string(), font, fg)
    };
    let desired = galley.size() + vec2(16.0, 8.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(99), fill);
    if let Some(stroke_color) = border {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(99),
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn styled_action_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Icon,
    fill: Color32,
    hover: Color32,
    text_color: Color32,
    border: Option<Color32>,
) -> egui::Response {
    let desired = vec2(ui.available_width(), 36.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let bg = if response.hovered() { hover } else { fill };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme::RADIUS + 2), bg);
    if let Some(stroke_color) = border {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS + 2),
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );
    }
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(15.0, 15.0));
    theme::paint_icon(ui, icon, icon_rect, 15.0, text_color);
    let text_rect = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom()));
    let galley = if label.chars().any(crate::bidi::is_rtl) {
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_string(),
            theme::semibold(13.0),
            text_color,
        );
        job.wrap.max_width = text_rect.width();
        crate::bidi::layout_job(ui, job)
    } else {
        ui.painter().layout(
            label.to_string(),
            theme::semibold(13.0),
            text_color,
            text_rect.width(),
        )
    };
    let text_pos = pos2(
        (rect.center().x + 6.0 - galley.size().x / 2.0).max(text_rect.left()),
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, text_color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_rich_write_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    preview: &McpWritePreview,
    max_bubble_w: f32,
    scroll_salt: &str,
    footer_status: &str,
    mut edit_target: Option<(&str, &mut Option<(String, String)>)>,
) {
    let draw_edit_btn = |ui: &mut egui::Ui, edit_target: &mut Option<(&str, &mut Option<(String, String)>)>, text: &str| {
        if let Some((item_id, ref mut queue_editing)) = *edit_target
            && theme::icon_button(
                ui,
                Icon::Pencil,
                12.0,
                palette.secondary,
                palette.text,
                gettext(locale, "Edit text").as_ref(),
            )
            .clicked()
        {
            **queue_editing = Some((item_id.to_string(), text.to_string()));
        }
    };

    match preview {
        McpWritePreview::SendMessage { text, reply_to } => {
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                Frame::new()
                    .fill(palette.bubble_out)
                    .stroke(Stroke::new(0.8, palette.accent.gamma_multiply(0.35)))
                    .corner_radius(CornerRadius {
                        nw: 12,
                        ne: 4,
                        sw: 12,
                        se: 12,
                    })
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_max_width(max_bubble_w);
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
                            egui::ScrollArea::vertical()
                                .id_salt(("mcp-msg-body", scroll_salt))
                                .min_scrolled_height(0.0)
                                .max_height(126.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    theme::paragraph(ui, text, theme::regular(14.0), palette.text);
                                });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                    draw_edit_btn(ui, &mut edit_target, text);
                                    theme::icon(ui, Icon::Clock, 11.0, palette.secondary);
                                    theme::text(
                                        ui,
                                        footer_status,
                                        theme::regular(10.5),
                                        palette.secondary,
                                    );
                                });
                            });
                        });
                    });
            });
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
                    ui.horizontal(|ui| {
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
                });
        }
        McpWritePreview::ScheduleMessage {
            text,
            send_at,
            allow_local_fallback,
        } => {
            ui.horizontal_wrapped(|ui| {
                pill_badge(
                    ui,
                    &format!("🕒 {}", crate::gb::format_local_short(*send_at)),
                    palette.accent.gamma_multiply(0.18),
                    palette.accent,
                );
                if *allow_local_fallback {
                    pill_badge(
                        ui,
                        gettext(locale, "Synced with mobile").as_ref(),
                        palette.surface,
                        palette.secondary,
                    );
                }
            });
            ui.add_space(8.0);
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                Frame::new()
                    .fill(palette.bubble_out)
                    .stroke(Stroke::new(0.8, palette.accent.gamma_multiply(0.35)))
                    .corner_radius(CornerRadius {
                        nw: 12,
                        ne: 4,
                        sw: 12,
                        se: 12,
                    })
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_max_width(max_bubble_w);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            theme::paragraph(ui, text, theme::regular(14.0), palette.text);
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                    draw_edit_btn(ui, &mut edit_target, text);
                                    theme::text(
                                        ui,
                                        footer_status,
                                        theme::regular(10.5),
                                        palette.secondary,
                                    );
                                });
                            });
                        });
                    });
            });
        }
        McpWritePreview::CancelScheduledMessage {
            message_id,
            preview: msg_preview,
            ..
        } => {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.danger.gamma_multiply(0.4)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    pill_badge(
                        ui,
                        gettext(locale, "Cancel scheduled message").as_ref(),
                        palette.danger.gamma_multiply(0.18),
                        palette.danger,
                    );
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        msg_preview
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::regular(13.5),
                        palette.text,
                    );
                });
        }
        McpWritePreview::EditMessage {
            text,
            original_summary,
            ..
        } => {
            if let Some(orig) = original_summary.as_deref().filter(|s| !s.is_empty()) {
                draw_quoted_strip(ui, palette, gettext(locale, "Original").as_ref(), orig);
                ui.add_space(8.0);
            }
            Frame::new()
                .fill(palette.bubble_out)
                .stroke(Stroke::new(0.8, palette.accent.gamma_multiply(0.4)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::paragraph(ui, text, theme::regular(14.0), palette.text);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        pill_badge(
                            ui,
                            gettext(locale, "Edited text").as_ref(),
                            palette.accent.gamma_multiply(0.18),
                            palette.accent,
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_edit_btn(ui, &mut edit_target, text);
                        });
                    });
                });
        }
        McpWritePreview::DeleteMessage {
            message_id,
            for_everyone,
            target_summary,
        } => {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.danger.gamma_multiply(0.45)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let label = if *for_everyone {
                        gettext(locale, "Delete for everyone")
                    } else {
                        gettext(locale, "Delete for me")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.danger.gamma_multiply(0.18),
                        palette.danger,
                    );
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        target_summary
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::regular(13.5),
                        palette.text,
                    );
                });
        }
        McpWritePreview::ForwardMessage {
            from_chat_title,
            message_id,
            summary,
            ..
        } => {
            Frame::new()
                .fill(palette.bubble_in)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    pill_badge(
                        ui,
                        &gettext(locale, "Forwarded from {chat}")
                            .replace("{chat}", from_chat_title),
                        palette.accent.gamma_multiply(0.16),
                        palette.accent,
                    );
                    ui.add_space(6.0);
                    theme::paragraph(
                        ui,
                        summary
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::regular(13.5),
                        palette.text,
                    );
                });
        }
        McpWritePreview::StarMessage {
            message_id,
            starred,
            target_summary,
        } => {
            Frame::new()
                .fill(palette.bubble_in)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let label = if *starred {
                        gettext(locale, "Star message")
                    } else {
                        gettext(locale, "Unstar message")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.warning.gamma_multiply(0.18),
                        palette.warning,
                    );
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        target_summary
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::regular(13.5),
                        palette.text,
                    );
                });
        }
        McpWritePreview::PinMessage {
            message_id,
            pinned,
            target_summary,
        } => {
            Frame::new()
                .fill(palette.bubble_in)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let label = if *pinned {
                        gettext(locale, "Pin message")
                    } else {
                        gettext(locale, "Unpin message")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.accent.gamma_multiply(0.18),
                        palette.accent,
                    );
                    ui.add_space(6.0);
                    theme::text(
                        ui,
                        target_summary
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::regular(13.5),
                        palette.text,
                    );
                });
        }
        McpWritePreview::SendPoll {
            question,
            options,
            allow_multiple,
        } => {
            Frame::new()
                .fill(palette.bubble_out)
                .stroke(Stroke::new(0.8, palette.accent.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::icon(ui, Icon::ListChecks, 15.0, palette.accent);
                        theme::text(ui, question, theme::semibold(14.0), palette.text);
                    });
                    ui.add_space(6.0);
                    for (idx, opt) in options.iter().enumerate() {
                        Frame::new()
                            .fill(palette.surface)
                            .stroke(Stroke::new(1.0, palette.outline))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                theme::text(
                                    ui,
                                    format!("{}. {opt}", idx + 1),
                                    theme::regular(13.0),
                                    palette.text,
                                );
                            });
                    }
                    ui.add_space(4.0);
                    theme::text(
                        ui,
                        if *allow_multiple {
                            gettext(locale, "Multiple answers allowed")
                        } else {
                            gettext(locale, "Single answer")
                        },
                        theme::regular(11.0),
                        palette.secondary,
                    );
                });
        }
        McpWritePreview::VotePoll {
            message_id,
            option_indices,
            poll_question,
        } => {
            Frame::new()
                .fill(palette.bubble_in)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::text(
                        ui,
                        poll_question
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(message_id.as_str()),
                        theme::semibold(13.5),
                        palette.text,
                    );
                    ui.add_space(6.0);
                    let picked: Vec<String> = option_indices
                        .iter()
                        .map(|i| format!("#{}", i + 1))
                        .collect();
                    pill_badge(
                        ui,
                        &format!("{} {}", gettext(locale, "Vote:"), picked.join(", ")),
                        palette.accent.gamma_multiply(0.18),
                        palette.accent,
                    );
                });
        }
        McpWritePreview::SetChatState {
            pinned,
            archived,
            favorite,
            muted_until,
        } => {
            ui.horizontal_wrapped(|ui| {
                if let Some(p) = pinned {
                    let label = if *p {
                        gettext(locale, "Pin chat")
                    } else {
                        gettext(locale, "Unpin chat")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.accent.gamma_multiply(0.18),
                        palette.accent,
                    );
                }
                if let Some(a) = archived {
                    let label = if *a {
                        gettext(locale, "Archive chat")
                    } else {
                        gettext(locale, "Unarchive chat")
                    };
                    pill_badge(ui, label.as_ref(), palette.surface, palette.text);
                }
                if let Some(f) = favorite {
                    let label = if *f {
                        gettext(locale, "Add to Favorites")
                    } else {
                        gettext(locale, "Remove from Favorites")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.accent.gamma_multiply(0.18),
                        palette.accent,
                    );
                }
                if let Some(m) = muted_until {
                    let label = if m.is_some() {
                        gettext(locale, "Mute chat")
                    } else {
                        gettext(locale, "Unmute chat")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.warning.gamma_multiply(0.18),
                        palette.warning,
                    );
                }
            });
        }
        McpWritePreview::PublishStatus {
            text,
            background_argb,
        } => {
            let bg = background_argb
                .map(|c| {
                    let r = ((c >> 16) & 0xff) as u8;
                    let g = ((c >> 8) & 0xff) as u8;
                    let b = (c & 0xff) as u8;
                    Color32::from_rgb(r, g, b)
                })
                .unwrap_or_else(|| Color32::from_rgb(0x1f, 0x6f, 0x5c));
            Frame::new()
                .fill(bg)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::paragraph(ui, text, theme::semibold(15.0), Color32::WHITE);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        pill_badge(
                            ui,
                            gettext(locale, "WhatsApp Status").as_ref(),
                            Color32::from_rgba_unmultiplied(0, 0, 0, 80),
                            Color32::WHITE,
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_edit_btn(ui, &mut edit_target, text);
                        });
                    });
                });
        }
        McpWritePreview::LikeStatus {
            status_id,
            sender_id,
            like,
        } => {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let label = if *like {
                        gettext(locale, "❤️ Like Status")
                    } else {
                        gettext(locale, "Remove Status like")
                    };
                    pill_badge(
                        ui,
                        label.as_ref(),
                        palette.accent.gamma_multiply(0.18),
                        palette.accent,
                    );
                    ui.add_space(4.0);
                    theme::text(
                        ui,
                        format!("{sender_id} · {status_id}"),
                        theme::regular(11.5),
                        palette.secondary,
                    );
                });
        }
        McpWritePreview::DeleteStatus { status_id } => {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.danger.gamma_multiply(0.45)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    pill_badge(
                        ui,
                        gettext(locale, "Delete own Status").as_ref(),
                        palette.danger.gamma_multiply(0.18),
                        palette.danger,
                    );
                    ui.add_space(4.0);
                    theme::text(ui, status_id, theme::regular(11.5), palette.secondary);
                });
        }
        McpWritePreview::AccessRequest { .. } => {}
    }
}
