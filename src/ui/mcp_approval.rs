//! Custom WhatsApp-themed Write-Guard confirmation popup for mutating MCP calls
//! (`send_message`, `send_reaction`).

use std::time::Instant;

use egui::{
    Align, Color32, CornerRadius, Frame, Key, Layout, Margin, Rect, Sense, Stroke, pos2, vec2,
};

use crate::app::App;
use crate::i18n::gettext;
use crate::mcp::approval::{ApprovalDecision, McpWritePreview};
use crate::model::Action;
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

    // Keyboard shortcuts: Esc = Deny, Enter = Allow once.
    let mut chosen: Option<ApprovalDecision> = None;
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        chosen = Some(ApprovalDecision::Deny);
    } else if ctx.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.any()) {
        chosen = Some(ApprovalDecision::AllowOnce);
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

    let card_width = 500.0_f32.min((screen.width() - 48.0).max(280.0));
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
                };
                theme::paint_icon(ui, header_icon, badge_rect, 18.0, palette.accent);

                ui.add_space(6.0);
                ui.vertical(|ui| {
                    let heading = match preview {
                        McpWritePreview::SendMessage { .. } => {
                            gettext(locale, "Agent wants to send a message")
                        }
                        McpWritePreview::SendReaction { .. } => {
                            gettext(locale, "Agent wants to react to a message")
                        }
                    };
                    theme::text(ui, heading, theme::bold(17.0), palette.text);
                    theme::text(
                        ui,
                        gettext(locale, "Review before WhatZap Desktop sends this to WhatsApp"),
                        theme::regular(12.0),
                        palette.secondary,
                    );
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
                        McpWritePreview::SendMessage { text, reply_to } => {
                            // Align bubble to trailing side like a real outgoing WhatsApp message.
                            ui.with_layout(Layout::top_down(Align::Max), |ui| {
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
                                        ui.set_max_width((card_width - 70.0).max(200.0));
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                            if let Some(quoted) = reply_to {
                                                draw_quoted_strip(
                                                    ui,
                                                    &palette,
                                                    &quoted.sender_name,
                                                    &quoted.summary,
                                                );
                                                ui.add_space(6.0);
                                            }
                                            egui::ScrollArea::vertical()
                                                .id_salt(("mcp-approval-msg", &request_id))
                                                .min_scrolled_height(0.0)
                                                .max_height(126.0)
                                                .auto_shrink([false, true])
                                                .show(ui, |ui| {
                                                    theme::paragraph(
                                                        ui,
                                                        text,
                                                        theme::regular(14.0),
                                                        palette.text,
                                                    );
                                                });
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Min),
                                                    |ui| {
                                                        theme::icon(
                                                            ui,
                                                            Icon::Clock,
                                                            11.0,
                                                            palette.secondary,
                                                        );
                                                        theme::text(
                                                            ui,
                                                            gettext(locale, "Pending approval"),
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
                    }
                });

            ui.add_space(14.0);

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
            if preview.is_message() {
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
    let galley = ui.painter().layout(
        label.to_string(),
        theme::semibold(13.0),
        text_color,
        text_rect.width(),
    );
    let text_pos = pos2(
        (rect.center().x + 6.0 - galley.size().x / 2.0).max(text_rect.left()),
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, text_color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
