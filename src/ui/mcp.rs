//! Modern WhatsApp-themed MCP Server & Outbound Webhooks settings workspace
//! and custom components (status hero card, segmented pills, agent/webhook cards,
//! inline chat access control, audit timeline, and secret-reveal modal).

use std::time::{Duration, Instant};

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, TextEdit, pos2, vec2,
};

use crate::app::App;
use crate::app::mcp::{McpChatKindFilter, McpChatListFilter, McpSnippetMode};
use crate::i18n::{Locale, gettext};
use crate::mcp::audit::{AuditDecisionFilter, AuditSource};
use crate::mcp::config::{
    ChatAccessLevel, ChatScopeMode, McpConfig, WebhookEventKind, WebhookNetworkMode,
    WebhookPayloadMode, WritePolicy,
};
use crate::mcp::webhooks::{unix_now, validate_webhook_url_syntax};
use crate::mcp::{McpManager, McpServerStatus};
use crate::model::{Action, ChatKind, McpSubTab};
use crate::theme::{self, Icon, Palette};

use super::mcp_approval::{AGENT_AVATAR_COLORS, paint_monogram_circle, pill_badge};

/// Renders the full Settings -> MCP & Webhooks workspace.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let config = app.mcp.config_snapshot();
    let status = app.mcp.status();

    status_hero_card(app, ui, &config, &status);
    ui.add_space(12.0);
    sub_tab_bar(app, ui);
    ui.add_space(14.0);

    match app.mcp_ui.sub_tab {
        McpSubTab::Server => show_server_tab(app, ui, &config),
        McpSubTab::Agents => show_agents_tab(app, ui, &config),
        McpSubTab::ChatAccess => show_chat_access_tab(app, ui, &config),
        McpSubTab::Webhooks => show_webhooks_tab(app, ui, &config),
        McpSubTab::AccessLog => show_audit_log_tab(app, ui, &config),
    }
}

/// Reusable WhatsApp-styled 3-way segmented pill control (`Full` | `Read-only` | `Blocked`).
/// Used in both Settings -> MCP -> Chat Access and inline in Chat Info.
pub fn access_level_pills(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    current: ChatAccessLevel,
    locked: bool,
) -> Option<ChatAccessLevel> {
    if locked {
        pill_badge(
            ui,
            &gettext(locale, "Locked (Blocked)"),
            palette.danger.gamma_multiply(0.18),
            palette.danger,
        );
        return None;
    }

    let mut picked = None;
    let rtl_parent = ui.layout().main_dir() == egui::Direction::RightToLeft;
    let levels = if rtl_parent {
        [
            ChatAccessLevel::Blocked,
            ChatAccessLevel::ReadOnly,
            ChatAccessLevel::Full,
        ]
    } else {
        [
            ChatAccessLevel::Full,
            ChatAccessLevel::ReadOnly,
            ChatAccessLevel::Blocked,
        ]
    };

    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for level in levels {
                    let active = current == level;
                    let (bg, fg) = if active {
                        match level {
                            ChatAccessLevel::Full => (palette.accent, palette.on_accent),
                            ChatAccessLevel::ReadOnly => {
                                (palette.warning, Color32::from_rgb(20, 20, 20))
                            }
                            ChatAccessLevel::Blocked => (palette.danger, Color32::WHITE),
                        }
                    } else {
                        (Color32::TRANSPARENT, palette.secondary)
                    };
                    let label = crate::i18n::localized(locale, level.label());
                    let resp =
                        seg_pill_btn(ui, label.as_ref(), bg, fg, palette.surface_hover, active);
                    if resp.clicked() && !active {
                        picked = Some(level);
                    }
                }
            });
        });
    picked
}

/// 2-way segmented pill control (`Read-only` | `Blocked`) for WhatsApp Channels.
fn channel_access_level_pills(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    current: ChatAccessLevel,
) -> Option<ChatAccessLevel> {
    let effective = if current == ChatAccessLevel::Full {
        ChatAccessLevel::ReadOnly
    } else {
        current
    };
    let mut picked = None;
    let rtl_parent = ui.layout().main_dir() == egui::Direction::RightToLeft;
    let levels = if rtl_parent {
        [ChatAccessLevel::Blocked, ChatAccessLevel::ReadOnly]
    } else {
        [ChatAccessLevel::ReadOnly, ChatAccessLevel::Blocked]
    };
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for level in levels {
                    let active = effective == level;
                    let (bg, fg) = if active {
                        match level {
                            ChatAccessLevel::ReadOnly => {
                                (palette.warning, Color32::from_rgb(20, 20, 20))
                            }
                            ChatAccessLevel::Blocked => (palette.danger, Color32::WHITE),
                            ChatAccessLevel::Full => (palette.accent, palette.on_accent),
                        }
                    } else {
                        (Color32::TRANSPARENT, palette.secondary)
                    };
                    let label = crate::i18n::localized(locale, level.label());
                    if seg_pill_btn(ui, label.as_ref(), bg, fg, palette.surface_hover, active)
                        .clicked()
                        && !active
                    {
                        picked = Some(level);
                    }
                }
            });
        });
    picked
}

/// Sleek WhatsApp-green rounded toggle switch.
pub fn whatsapp_toggle(ui: &mut egui::Ui, palette: &Palette, on: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    let bg = if on {
        if response.hovered() {
            palette.accent_hover
        } else {
            palette.accent
        }
    } else if response.hovered() {
        palette.surface_hover
    } else {
        palette.outline
    };
    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
    let knob_x = if on {
        rect.right() - 11.0
    } else {
        rect.left() + 11.0
    };
    ui.painter().circle_filled(
        pos2(knob_x, rect.center().y),
        8.0,
        if on { palette.on_accent } else { palette.text },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn status_hero_card(
    app: &mut App,
    ui: &mut egui::Ui,
    config: &McpConfig,
    status: &McpServerStatus,
) {
    let palette = app.palette;
    let locale = app.locale;
    let locked_paused = app.mcp.is_app_locked() && config.pause_when_locked;
    let active_agents = config.agents.iter().filter(|a| a.enabled).count();
    let active_webhooks = config.webhooks.iter().filter(|w| w.enabled).count();
    let calls_24h = app.mcp.calls_last_24h();

    let (dot_color, status_text) = if locked_paused && config.enabled {
        (
            palette.warning,
            gettext(locale, "Paused while locked").into_owned(),
        )
    } else {
        match status {
            McpServerStatus::Listening { port } => (
                palette.accent,
                gettext(locale, "Listening on 127.0.0.1:{port}")
                    .replace("{port}", &port.to_string()),
            ),
            McpServerStatus::Stopped => (
                palette.dim,
                gettext(locale, "Server stopped (local-only)").into_owned(),
            ),
            McpServerStatus::Error(err) => (palette.danger, err.clone()),
        }
    };

    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(
            1.1,
            if matches!(status, McpServerStatus::Listening { .. }) && !locked_paused {
                palette.accent.gamma_multiply(0.55)
            } else {
                palette.outline
            },
        ))
        .corner_radius(CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Pulsing live indicator dot
                let (dot_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                if matches!(status, McpServerStatus::Listening { .. }) && !locked_paused {
                    ui.painter().circle_filled(
                        dot_rect.center(),
                        7.0,
                        dot_color.gamma_multiply(0.26),
                    );
                }
                ui.painter()
                    .circle_filled(dot_rect.center(), 4.2, dot_color);

                ui.vertical(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Local MCP & Webhook Bridge"),
                        theme::bold(15.5),
                        palette.text,
                    );
                    theme::text(ui, &status_text, theme::regular(12.5), palette.secondary);
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if whatsapp_toggle(ui, &palette, config.enabled).clicked() {
                        app.actions.push(Action::McpSetEnabled(!config.enabled));
                    }
                    ui.add_space(6.0);
                    if config.enabled || active_webhooks > 0 {
                        let kill = mini_pill_button(
                            ui,
                            &gettext(locale, "Kill Switch"),
                            Some(Icon::ShieldOff),
                            palette.danger.gamma_multiply(0.16),
                            palette.danger.gamma_multiply(0.28),
                            palette.danger,
                        );
                        if kill.clicked() {
                            app.actions.push(Action::McpKillSwitch);
                        }
                    }
                });
            });

            ui.add_space(12.0);

            // Endpoint copy pill + compact live stat chips
            ui.horizontal_wrapped(|ui| {
                let endpoint = config.endpoint_url();
                let copied = app
                    .mcp_ui
                    .copied_feedback_until
                    .is_some_and(|t| t > Instant::now());
                let copied_text = gettext(locale, "Copied endpoint!");
                let ep_btn = mini_pill_button(
                    ui,
                    if copied {
                        copied_text.as_ref()
                    } else {
                        &endpoint
                    },
                    Some(if copied { Icon::Check } else { Icon::Copy }),
                    palette.panel,
                    palette.surface_hover,
                    if copied { palette.accent } else { palette.text },
                );
                if ep_btn.clicked() {
                    ui.ctx().copy_text(endpoint);
                    app.mcp_ui.copied_feedback_until =
                        Some(Instant::now() + Duration::from_secs(2));
                }

                stat_chip(
                    ui,
                    &palette,
                    &format!("{active_agents} {}", gettext(locale, "agents")),
                );
                stat_chip(
                    ui,
                    &palette,
                    &format!("{active_webhooks} {}", gettext(locale, "webhooks")),
                );
                stat_chip(
                    ui,
                    &palette,
                    &format!("{calls_24h} {}", gettext(locale, "events (24h)")),
                );
            });
        });
}

fn sub_tab_bar(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                for tab in McpSubTab::ALL {
                    let active = app.mcp_ui.sub_tab == tab;
                    let (bg, fg) = if active {
                        (palette.accent, palette.on_accent)
                    } else {
                        (Color32::TRANSPARENT, palette.secondary)
                    };
                    let resp = seg_pill_btn(
                        ui,
                        crate::i18n::localized(locale, tab.label()).as_ref(),
                        bg,
                        fg,
                        palette.surface_hover,
                        active,
                    );
                    if resp.clicked() && !active {
                        app.actions.push(Action::McpSelectSubTab(tab));
                    }
                }
            });
        });
}

fn show_server_tab(app: &mut App, ui: &mut egui::Ui, config: &McpConfig) {
    let palette = app.palette;
    let locale = app.locale;

    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        theme::text(
            ui,
            gettext(locale, "Server & Security Controls"),
            theme::semibold(14.5),
            palette.text,
        );
        ui.add_space(10.0);

        // Localhost port setting
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Localhost Port"),
                    theme::medium(13.5),
                    palette.text,
                );
                theme::text(
                    ui,
                    gettext(locale, "Strictly bound to 127.0.0.1 (never exposed to LAN)"),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if mini_pill_button(
                    ui,
                    &gettext(locale, "Apply"),
                    None,
                    palette.accent,
                    palette.accent_hover,
                    palette.on_accent,
                )
                .clicked()
                    && let Ok(port) = app.mcp_ui.port_input.trim().parse::<u16>()
                {
                    app.actions.push(Action::McpSetPort(port));
                }
                let port_hint = theme::hint_text(ui, "3847", theme::regular(13.0), palette.dim);
                ui.add(
                    TextEdit::singleline(&mut app.mcp_ui.port_input)
                        .desired_width(72.0)
                        .hint_text(port_hint),
                );
            });
        });

        row_divider(ui, &palette);

        // Pause when App Lock is active
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Pause when App Lock is engaged"),
                    theme::medium(13.5),
                    palette.text,
                );
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "Blocks MCP calls and pauses webhook deliveries while locked",
                    ),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if whatsapp_toggle(ui, &palette, config.pause_when_locked).clicked() {
                    app.actions
                        .push(Action::McpSetPauseWhenLocked(!config.pause_when_locked));
                }
            });
        });

        row_divider(ui, &palette);

        // Write approval timeout
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Write approval popup timeout"),
                    theme::medium(13.5),
                    palette.text,
                );
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "Unhandled proposals move to the Review Queue after this long",
                    ),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for secs in [120u64, 60, 30] {
                    let active = config.approval_timeout_secs == secs;
                    let (bg, fg) = if active {
                        (palette.accent, palette.on_accent)
                    } else {
                        (palette.panel, palette.secondary)
                    };
                    if seg_pill_btn(
                        ui,
                        &format!("{secs}s"),
                        bg,
                        fg,
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::McpSetApprovalTimeout(secs));
                    }
                }
            });
        });

        row_divider(ui, &palette);

        // Delayed send countdown
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Send countdown after approval"),
                    theme::medium(13.5),
                    palette.text,
                );
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "Wait this long before sending so you can undo a mistaken approval",
                    ),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for secs in crate::mcp::config::SEND_COUNTDOWN_PRESETS.into_iter().rev() {
                    let active = config.send_countdown_secs == secs;
                    let label = if secs == 0 {
                        gettext(locale, "Off").into_owned()
                    } else {
                        format!("{secs}s")
                    };
                    let (bg, fg) = if active {
                        (palette.accent, palette.on_accent)
                    } else {
                        (palette.panel, palette.secondary)
                    };
                    if seg_pill_btn(ui, &label, bg, fg, palette.surface_hover, active).clicked() {
                        app.actions.push(Action::McpSetSendCountdown(secs));
                    }
                }
            });
        });

        row_divider(ui, &palette);

        // Audit preview redaction toggle
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Store message previews in encrypted access log"),
                    theme::medium(13.5),
                    palette.text,
                );
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "When off, previews are stored as [redacted] in mcp_audit.db",
                    ),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if whatsapp_toggle(ui, &palette, config.log_message_previews).clicked() {
                    app.actions
                        .push(Action::McpSetLogPreviews(!config.log_message_previews));
                }
            });
        });
    });

    ui.add_space(12.0);

    // Phone Approval Relay card
    let mut relay = config.phone_relay.clone();
    let mut relay_changed = false;
    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let relay_hdr_w = ui.available_width();
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::MessageCircle, 16.0, palette.accent);
            ui.vertical(|ui| {
                ui.set_max_width((relay_hdr_w - 84.0).max(160.0));
                theme::text(
                    ui,
                    gettext(locale, "Phone Approval Relay"),
                    theme::semibold(14.5),
                    palette.text,
                );
                theme::paragraph(
                    ui,
                    gettext(
                        locale,
                        "Forward queued MCP approvals to WhatsApp so you can approve, edit, or save drafts from your phone.",
                    ),
                    theme::regular(11.5),
                    palette.secondary,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if whatsapp_toggle(ui, &palette, relay.enabled).clicked() {
                    relay.enabled = !relay.enabled;
                    relay_changed = true;
                }
            });
        });

        if relay.enabled {
            row_divider(ui, &palette);

            if app.accounts.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Relay account:"),
                        theme::medium(12.5),
                        palette.text,
                    );
                    for acct in &app.accounts {
                        let acct_name = acct
                            .me_name
                            .clone()
                            .or_else(|| acct.me.clone())
                            .unwrap_or_else(|| format!("Account {}", acct.id.as_str()));
                        let selected = relay.account_id == acct.id;
                        if seg_pill_btn(
                            ui,
                            &acct_name,
                            if selected { palette.accent } else { palette.panel },
                            if selected {
                                palette.on_accent
                            } else {
                                palette.secondary
                            },
                            palette.surface_hover,
                            selected,
                        )
                        .clicked()
                            && !selected
                        {
                            relay.account_id = acct.id.clone();
                            relay.chat_id = None;
                            relay_changed = true;
                        }
                    }
                });
                ui.add_space(8.0);
            }

            let target_acct = app
                .accounts
                .iter()
                .find(|a| a.id == relay.account_id)
                .unwrap_or_else(|| app.account());
            let current_target_label = match relay.chat_id.as_deref() {
                None => gettext(locale, "Self-chat (Message Yourself)").into_owned(),
                Some(cid) => target_acct
                    .chats
                    .iter()
                    .find(|c| c.id == cid)
                    .map(|c| c.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| cid.to_string()),
            };
            let relay_chat_rows: Vec<(String, String, bool, i64)> = target_acct
                .chats
                .iter()
                .filter(|c| !c.locked && c.kind != ChatKind::Broadcast)
                .map(|c| (c.id.clone(), c.name.clone(), c.is_group(), c.last_activity))
                .collect();

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Relay destination"),
                        theme::medium(13.0),
                        palette.text,
                    );
                    theme::text(
                        ui,
                        gettext(
                            locale,
                            "Current: {target}",
                        )
                        .replace("{target}", &current_target_label),
                        theme::regular(11.5),
                        palette.accent,
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let is_self = relay.chat_id.is_none();
                    if seg_pill_btn(
                        ui,
                        gettext(locale, "Self-chat (Message Yourself)").as_ref(),
                        if is_self { palette.accent } else { palette.panel },
                        if is_self {
                            palette.on_accent
                        } else {
                            palette.secondary
                        },
                        palette.surface_hover,
                        is_self,
                    )
                    .clicked()
                        && !is_self
                    {
                        relay.chat_id = None;
                        relay_changed = true;
                    }
                });
            });

            ui.add_space(6.0);

            // Searchable picker of groups/chats for dedicated relay group.
            let relay_hint = theme::hint_text(
                ui,
                gettext(locale, "Pick a group or chat for relay…").as_ref(),
                theme::regular(12.5),
                palette.dim,
            );
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.relay_chat_search)
                    .desired_width(ui.available_width())
                    .hint_text(relay_hint),
            );
            let relay_q = app.mcp_ui.relay_chat_search.trim().to_lowercase();
            let mut relay_candidates: Vec<_> = relay_chat_rows
                .into_iter()
                .filter(|(id, name, _, _)| {
                    relay_q.is_empty()
                        || name.to_lowercase().contains(&relay_q)
                        || id.to_lowercase().contains(&relay_q)
                })
                .collect();
            relay_candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3)));
            if !relay_candidates.is_empty() {
                ui.add_space(6.0);
                Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(CornerRadius::same(theme::RADIUS))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("mcp-phone-relay-chats")
                            .max_height(110.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                    for (cid, cname, is_group, _) in relay_candidates.into_iter().take(24) {
                                        let active = relay.chat_id.as_deref() == Some(cid.as_str());
                                        let title = if is_group {
                                            format!("{cname} ({})", gettext(locale, "Group"))
                                        } else {
                                            cname
                                        };
                                        if seg_pill_btn(
                                            ui,
                                            &title,
                                            if active { palette.accent } else { palette.surface },
                                            if active { palette.on_accent } else { palette.text },
                                            palette.surface_hover,
                                            active,
                                        )
                                        .clicked()
                                        {
                                            relay.chat_id = Some(cid);
                                            relay_changed = true;
                                        }
                                    }
                                });
                            });
                    });
            }

            row_divider(ui, &palette);

            ui.horizontal_wrapped(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Forward triggers:"),
                    theme::medium(12.5),
                    palette.text,
                );
                for (label, flag) in [
                    (gettext(locale, "Timed out"), &mut relay.relay_on_timeout),
                    (gettext(locale, "Popup busy"), &mut relay.relay_on_busy),
                    (gettext(locale, "Deferred"), &mut relay.relay_on_defer),
                ] {
                    let active = *flag;
                    if seg_pill_btn(
                        ui,
                        label.as_ref(),
                        if active {
                            palette.accent.gamma_multiply(0.22)
                        } else {
                            palette.panel
                        },
                        if active { palette.accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        *flag = !*flag;
                        relay_changed = true;
                    }
                }
            });

            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Allow reply-to-edit from phone"),
                        theme::medium(13.0),
                        palette.text,
                    );
                    theme::text(
                        ui,
                        gettext(
                            locale,
                            "Replying to a relay card with new text edits and sends it immediately.",
                        ),
                        theme::regular(11.5),
                        palette.secondary,
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if whatsapp_toggle(ui, &palette, relay.allow_reply_edit).clicked() {
                        relay.allow_reply_edit = !relay.allow_reply_edit;
                        relay_changed = true;
                    }
                });
            });

            ui.add_space(8.0);
            Frame::new()
                .fill(palette.panel)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::paragraph(
                        ui,
                        gettext(
                            locale,
                            "Phone controls: React 👍 / ❤️ / ✅ to approve · 📝 / 💾 to save draft · ❌ / 👎 to dismiss · Reply with new text to edit & send, or /draft, /send, /cancel.",
                        ),
                        theme::regular(11.5),
                        palette.secondary,
                    );
                });
        }
    });
    if relay_changed {
        app.actions.push(Action::McpSetPhoneRelay(relay));
    }

    ui.add_space(12.0);

    // Quick-connect snippet generator card
    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::Link, 16.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Quick Connect Client Config"),
                theme::semibold(14.5),
                palette.text,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (mode, label) in [
                    (McpSnippetMode::Stdio, "Stdio Bridge (Claude Desktop)"),
                    (McpSnippetMode::Http, "Streamable HTTP"),
                ] {
                    let active = app.mcp_ui.snippet_mode == mode;
                    let (bg, fg) = if active {
                        (palette.accent, palette.on_accent)
                    } else {
                        (palette.panel, palette.secondary)
                    };
                    if seg_pill_btn(
                        ui,
                        gettext(locale, label).as_ref(),
                        bg,
                        fg,
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.snippet_mode = mode;
                    }
                }
            });
        });
        ui.add_space(8.0);
        let endpoint = config.endpoint_url();
        let snippet = match app.mcp_ui.snippet_mode {
            McpSnippetMode::Http => {
                McpManager::http_client_snippet(&endpoint, "<YOUR_AGENT_API_KEY>")
            }
            McpSnippetMode::Stdio => {
                McpManager::stdio_client_snippet(&endpoint, "<YOUR_AGENT_API_KEY>")
            }
        };
        Frame::new()
            .fill(palette.panel)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&snippet)
                            .monospace()
                            .size(11.5)
                            .color(palette.text),
                    )
                    .selectable(true),
                );
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if mini_pill_button(
                ui,
                &gettext(locale, "Copy JSON Config"),
                Some(Icon::Copy),
                palette.accent.gamma_multiply(0.18),
                palette.accent.gamma_multiply(0.30),
                palette.accent,
            )
            .clicked()
            {
                ui.ctx().copy_text(snippet);
            }
            theme::text(
                ui,
                gettext(
                    locale,
                    "Create an agent in Agents & Keys to obtain your bearer key.",
                ),
                theme::regular(11.5),
                palette.dim,
            );
        });
    });
}

fn show_agents_tab(app: &mut App, ui: &mut egui::Ui, config: &McpConfig) {
    let palette = app.palette;
    let locale = app.locale;

    let header_w = ui.available_width();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((header_w - 135.0).max(180.0));
            theme::text(
                ui,
                gettext(locale, "Registered AI Agents & API Keys"),
                theme::semibold(15.0),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Each agent has its own revocable key, account scope, write guard, and chat permissions.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if mini_pill_button(
                ui,
                &gettext(locale, "+ New Agent"),
                None,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
            )
            .clicked()
            {
                app.actions.push(Action::McpOpenAgentDialog(None));
            }
        });
    });

    ui.add_space(10.0);

    if config.agents.is_empty() {
        empty_state_card(
            ui,
            &palette,
            Icon::Shield,
            &gettext(locale, "No MCP agents yet"),
            &gettext(
                locale,
                "Create a dedicated agent key for Claude Desktop, Cursor, or your local assistant. Keys are hashed with an OS-keyring pepper and can be revoked anytime.",
            ),
        );
        return;
    }

    for agent in &config.agents {
        let color = AGENT_AVATAR_COLORS[agent.avatar_color_index() % AGENT_AVATAR_COLORS.len()];
        card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                paint_monogram_circle(ui, &agent.name, color, 34.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        theme::text(ui, &agent.name, theme::semibold(14.5), palette.text);
                        pill_badge(
                            ui,
                            &format!("{}…", agent.key_prefix),
                            palette.panel,
                            palette.secondary,
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        if agent.allow_read {
                            pill_badge(
                                ui,
                                &gettext(locale, "Read"),
                                palette.accent.gamma_multiply(0.16),
                                palette.accent,
                            );
                        }
                        if agent.allow_media_download {
                            pill_badge(
                                ui,
                                &gettext(locale, "Media"),
                                palette.accent.gamma_multiply(0.16),
                                palette.accent,
                            );
                        }
                        let (wp_bg, wp_fg, wp_text) =
                            if !agent.allow_write || agent.write_policy == WritePolicy::DenyAll {
                                (
                                    palette.panel,
                                    palette.secondary,
                                    gettext(locale, "Write: Off").into_owned(),
                                )
                            } else if agent.write_policy == WritePolicy::AllowAlways {
                                (
                                    palette.warning.gamma_multiply(0.20),
                                    palette.warning,
                                    gettext(locale, "Write: Always allow").into_owned(),
                                )
                            } else {
                                (
                                    palette.accent.gamma_multiply(0.16),
                                    palette.accent,
                                    gettext(locale, "Write: Ask popup").into_owned(),
                                )
                            };
                        pill_badge(ui, &wp_text, wp_bg, wp_fg);

                        if agent.chat_scope == ChatScopeMode::AllowlistOnly {
                            pill_badge(
                                ui,
                                &format!("Allowlist ({})", agent.allowed_chats.len()),
                                palette.panel,
                                palette.text,
                            );
                        }
                        if !agent.auto_approved_chats.is_empty() {
                            pill_badge(
                                ui,
                                &format!(
                                    "{} {}",
                                    agent.auto_approved_chats.len(),
                                    gettext(locale, "trusted chats")
                                ),
                                palette.warning.gamma_multiply(0.16),
                                palette.warning,
                            );
                        }
                    });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if whatsapp_toggle(ui, &palette, agent.enabled).clicked() {
                        app.actions.push(Action::McpToggleAgentEnabled {
                            agent_id: agent.id.clone(),
                            enabled: !agent.enabled,
                        });
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Trash,
                        15.0,
                        palette.secondary,
                        palette.danger,
                        &gettext(locale, "Delete agent"),
                    )
                    .clicked()
                    {
                        app.actions.push(Action::McpDeleteAgent(agent.id.clone()));
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Refresh,
                        15.0,
                        palette.secondary,
                        palette.accent,
                        &gettext(locale, "Rotate API key"),
                    )
                    .clicked()
                    {
                        app.actions
                            .push(Action::McpRotateAgentKey(agent.id.clone()));
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Pencil,
                        15.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Edit agent"),
                    )
                    .clicked()
                    {
                        app.actions
                            .push(Action::McpOpenAgentDialog(Some(agent.id.clone())));
                    }
                });
            });
        });
        ui.add_space(8.0);
    }
}

fn show_chat_access_tab(app: &mut App, ui: &mut egui::Ui, config: &McpConfig) {
    let palette = app.palette;
    let locale = app.locale;

    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            theme::text(
                ui,
                gettext(locale, "Scope:"),
                theme::semibold(13.0),
                palette.text,
            );
            let is_global = app.mcp_ui.chat_scope_agent.is_none();
            if seg_pill_btn(
                ui,
                gettext(locale, "Global (All Agents & Webhooks)").as_ref(),
                if is_global {
                    palette.accent
                } else {
                    palette.panel
                },
                if is_global {
                    palette.on_accent
                } else {
                    palette.secondary
                },
                palette.surface_hover,
                is_global,
            )
            .clicked()
            {
                app.mcp_ui.chat_scope_agent = None;
            }
            for agent in &config.agents {
                let selected = app.mcp_ui.chat_scope_agent.as_deref() == Some(agent.id.as_str());
                if seg_pill_btn(
                    ui,
                    &agent.name,
                    if selected {
                        palette.accent
                    } else {
                        palette.panel
                    },
                    if selected {
                        palette.on_accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    selected,
                )
                .clicked()
                {
                    app.mcp_ui.chat_scope_agent = Some(agent.id.clone());
                }
            }
        });

        ui.add_space(10.0);

        ui.horizontal_wrapped(|ui| {
            let chat_hint = theme::hint_text(
                ui,
                gettext(locale, "Filter chats…").as_ref(),
                theme::regular(13.0),
                palette.dim,
            );
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.chat_search)
                    .desired_width(210.0)
                    .hint_text(chat_hint),
            );
            ui.add_space(6.0);
            for flt in McpChatListFilter::ALL {
                let active = app.mcp_ui.chat_filter == flt;
                if seg_pill_btn(
                    ui,
                    crate::i18n::localized(locale, flt.label()).as_ref(),
                    if active {
                        palette.accent.gamma_multiply(0.22)
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.chat_filter = flt;
                }
            }
        });

        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            theme::text(
                ui,
                gettext(locale, "Type:"),
                theme::medium(12.0),
                palette.secondary,
            );
            for kind_flt in McpChatKindFilter::ALL {
                let active = app.mcp_ui.chat_kind_filter == kind_flt;
                if seg_pill_btn(
                    ui,
                    crate::i18n::localized(locale, kind_flt.label()).as_ref(),
                    if active {
                        palette.accent.gamma_multiply(0.22)
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.chat_kind_filter = kind_flt;
                }
            }
        });
    });

    ui.add_space(10.0);

    let needle = app.mcp_ui.chat_search.trim().to_lowercase();
    let scope_agent = app
        .mcp_ui
        .chat_scope_agent
        .as_deref()
        .and_then(|id| config.agent(id));

    // Resolve chats from the selected agent's account (or active account in Global scope).
    let target_account_id = scope_agent
        .map(|a| a.account_id.clone())
        .unwrap_or_else(|| app.account().id.clone());
    let target_account = app
        .accounts
        .iter()
        .find(|a| a.id == target_account_id)
        .unwrap_or_else(|| app.account());

    struct AccessRow {
        id: String,
        name: String,
        kind: ChatKind,
        is_community: bool,
        locked: bool,
        last_activity: i64,
        level: ChatAccessLevel,
    }

    let mut chats_and_groups: Vec<AccessRow> = Vec::new();
    let mut channels: Vec<AccessRow> = Vec::new();
    let mut locked_chats: Vec<AccessRow> = Vec::new();

    for c in &target_account.chats {
        if !needle.is_empty()
            && !c.name.to_lowercase().contains(&needle)
            && !c.id.to_lowercase().contains(&needle)
        {
            continue;
        }
        let level = if c.locked {
            ChatAccessLevel::Blocked
        } else if let Some(agent) = scope_agent {
            agent
                .chat_overrides
                .get(&c.id)
                .copied()
                .unwrap_or_else(|| config.global_chat_level(&target_account_id, &c.id))
        } else {
            config.global_chat_level(&target_account_id, &c.id)
        };

        let filter_ok = match app.mcp_ui.chat_filter {
            McpChatListFilter::All => true,
            McpChatListFilter::Restricted => level != ChatAccessLevel::Full,
            McpChatListFilter::ReadOnly => level == ChatAccessLevel::ReadOnly,
            McpChatListFilter::Blocked => level == ChatAccessLevel::Blocked,
        };
        if !filter_ok {
            continue;
        }

        let row = AccessRow {
            id: c.id.clone(),
            name: c.name.clone(),
            kind: c.kind,
            is_community: c.is_community,
            locked: c.locked,
            last_activity: c.last_activity,
            level,
        };

        if row.locked {
            locked_chats.push(row);
        } else if row.kind == ChatKind::Broadcast {
            channels.push(row);
        } else {
            let kind_ok = match app.mcp_ui.chat_kind_filter {
                McpChatKindFilter::All => true,
                McpChatKindFilter::Direct => row.kind == ChatKind::Direct,
                McpChatKindFilter::Groups => row.kind == ChatKind::Group,
            };
            if kind_ok {
                chats_and_groups.push(row);
            }
        }
    }

    // Sort Chats & Groups and Channels strictly by recent activity descending (name tie-breaker).
    let by_activity = |a: &AccessRow, b: &AccessRow| {
        b.last_activity
            .cmp(&a.last_activity)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    };
    chats_and_groups.sort_by(by_activity);
    channels.sort_by(by_activity);
    locked_chats.sort_by(by_activity);

    // 1. Chats & Groups card
    let total_cg = chats_and_groups.len();
    let shown_cg = total_cg.min(app.mcp_ui.chat_list_limit);
    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::MessageCircle, 15.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Chats & Groups"),
                theme::semibold(14.5),
                palette.text,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                stat_chip(
                    ui,
                    &palette,
                    &gettext(locale, "Showing {shown} of {total}")
                        .replace("{shown}", &shown_cg.to_string())
                        .replace("{total}", &total_cg.to_string()),
                );
            });
        });
        ui.add_space(8.0);

        if total_cg == 0 {
            theme::text(
                ui,
                gettext(locale, "No chats or groups match the current filter."),
                theme::regular(13.0),
                palette.secondary,
            );
        } else {
            for (idx, row) in chats_and_groups.iter().take(shown_cg).enumerate() {
                if idx > 0 {
                    row_divider(ui, &palette);
                }
                let is_group = row.kind == ChatKind::Group;
                let picture = app.avatar_for(&target_account_id, &row.id);
                ui.horizontal(|ui| {
                    let (av_rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    super::widgets::paint_avatar(
                        ui,
                        &palette,
                        av_rect,
                        &row.name,
                        &row.id,
                        picture.as_deref(),
                    );
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            theme::text(ui, &row.name, theme::medium(13.5), palette.text);
                            if row.is_community {
                                pill_badge(
                                    ui,
                                    &gettext(locale, "Community"),
                                    palette.accent.gamma_multiply(0.16),
                                    palette.accent,
                                );
                            } else if is_group {
                                pill_badge(
                                    ui,
                                    &gettext(locale, "Group"),
                                    palette.panel,
                                    palette.dim,
                                );
                            }
                        });
                        if let Some(agent) = scope_agent
                            && agent.auto_approved_chats.contains(&row.id)
                        {
                            ui.horizontal(|ui| {
                                theme::text(
                                    ui,
                                    gettext(locale, "Auto-approved writes for this agent"),
                                    theme::regular(11.0),
                                    palette.warning,
                                );
                                if mini_pill_button(
                                    ui,
                                    &gettext(locale, "Revoke"),
                                    None,
                                    palette.panel,
                                    palette.surface_hover,
                                    palette.danger,
                                )
                                .clicked()
                                {
                                    app.actions.push(Action::McpClearAgentChatAutoApprove {
                                        agent_id: agent.id.clone(),
                                        chat_id: row.id.clone(),
                                    });
                                }
                            });
                        }
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(new_level) =
                            access_level_pills(ui, &palette, locale, row.level, false)
                        {
                            if let Some(agent) = scope_agent {
                                app.actions.push(Action::McpSetAgentChatRule {
                                    agent_id: agent.id.clone(),
                                    chat_id: row.id.clone(),
                                    level: new_level,
                                });
                            } else {
                                app.actions.push(Action::McpSetGlobalChatRule {
                                    account_id: target_account_id.clone(),
                                    chat_id: row.id.clone(),
                                    level: new_level,
                                });
                            }
                        }

                        if let Some(agent) = scope_agent
                            && agent.chat_scope == ChatScopeMode::AllowlistOnly
                        {
                            let in_list = agent.allowed_chats.contains(&row.id);
                            let allow_lbl = if in_list {
                                gettext(locale, "In allowlist")
                            } else {
                                gettext(locale, "+ Allow")
                            };
                            if seg_pill_btn(
                                ui,
                                allow_lbl.as_ref(),
                                if in_list {
                                    palette.accent.gamma_multiply(0.2)
                                } else {
                                    palette.panel
                                },
                                if in_list {
                                    palette.accent
                                } else {
                                    palette.secondary
                                },
                                palette.surface_hover,
                                in_list,
                            )
                            .clicked()
                            {
                                app.actions.push(Action::McpToggleAgentAllowlistChat {
                                    agent_id: agent.id.clone(),
                                    chat_id: row.id.clone(),
                                    allowed: !in_list,
                                });
                            }
                        }
                    });
                });
            }

            if total_cg > shown_cg {
                ui.add_space(10.0);
                ui.centered_and_justified(|ui| {
                    if mini_pill_button(
                        ui,
                        &gettext(locale, "Show more ({remaining} remaining)")
                            .replace("{remaining}", &(total_cg - shown_cg).to_string()),
                        None,
                        palette.panel,
                        palette.surface_hover,
                        palette.accent,
                    )
                    .clicked()
                    {
                        app.mcp_ui.chat_list_limit += 50;
                    }
                });
            }
        }
    });

    ui.add_space(12.0);

    // 2. Channels separate dedicated card (Read-only | Blocked only)
    let total_ch = channels.len();
    let shown_ch = total_ch.min(app.mcp_ui.channel_list_limit);
    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            theme::icon(ui, Icon::Bell, 15.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Channels"),
                theme::semibold(14.5),
                palette.text,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                stat_chip(
                    ui,
                    &palette,
                    &gettext(locale, "Showing {shown} of {total}")
                        .replace("{shown}", &shown_ch.to_string())
                        .replace("{total}", &total_ch.to_string()),
                );
            });
        });
        ui.add_space(8.0);

        if total_ch == 0 {
            theme::text(
                ui,
                gettext(locale, "No channels match the current filter."),
                theme::regular(13.0),
                palette.secondary,
            );
        } else {
            for (idx, row) in channels.iter().take(shown_ch).enumerate() {
                if idx > 0 {
                    row_divider(ui, &palette);
                }
                let picture = app.avatar_for(&target_account_id, &row.id);
                ui.horizontal(|ui| {
                    let (av_rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                    super::widgets::paint_avatar(
                        ui,
                        &palette,
                        av_rect,
                        &row.name,
                        &row.id,
                        picture.as_deref(),
                    );
                    ui.horizontal(|ui| {
                        theme::text(ui, &row.name, theme::medium(13.5), palette.text);
                        pill_badge(ui, &gettext(locale, "Channel"), palette.panel, palette.dim);
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(new_level) =
                            channel_access_level_pills(ui, &palette, locale, row.level)
                        {
                            if let Some(agent) = scope_agent {
                                app.actions.push(Action::McpSetAgentChatRule {
                                    agent_id: agent.id.clone(),
                                    chat_id: row.id.clone(),
                                    level: new_level,
                                });
                            } else {
                                app.actions.push(Action::McpSetGlobalChatRule {
                                    account_id: target_account_id.clone(),
                                    chat_id: row.id.clone(),
                                    level: new_level,
                                });
                            }
                        }

                        if let Some(agent) = scope_agent
                            && agent.chat_scope == ChatScopeMode::AllowlistOnly
                        {
                            let in_list = agent.allowed_chats.contains(&row.id);
                            let allow_lbl = if in_list {
                                gettext(locale, "In allowlist")
                            } else {
                                gettext(locale, "+ Allow")
                            };
                            if seg_pill_btn(
                                ui,
                                allow_lbl.as_ref(),
                                if in_list {
                                    palette.accent.gamma_multiply(0.2)
                                } else {
                                    palette.panel
                                },
                                if in_list {
                                    palette.accent
                                } else {
                                    palette.secondary
                                },
                                palette.surface_hover,
                                in_list,
                            )
                            .clicked()
                            {
                                app.actions.push(Action::McpToggleAgentAllowlistChat {
                                    agent_id: agent.id.clone(),
                                    chat_id: row.id.clone(),
                                    allowed: !in_list,
                                });
                            }
                        }
                    });
                });
            }

            if total_ch > shown_ch {
                ui.add_space(10.0);
                ui.centered_and_justified(|ui| {
                    if mini_pill_button(
                        ui,
                        &gettext(locale, "Show more ({remaining} remaining)")
                            .replace("{remaining}", &(total_ch - shown_ch).to_string()),
                        None,
                        palette.panel,
                        palette.surface_hover,
                        palette.accent,
                    )
                    .clicked()
                    {
                        app.mcp_ui.channel_list_limit += 30;
                    }
                });
            }
        }
    });

    // 3. Collapsible Locked Chats footer
    if !locked_chats.is_empty() {
        ui.add_space(12.0);
        card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Lock, 14.0, palette.danger);
                theme::text(
                    ui,
                    gettext(locale, "Locked chats ({count})")
                        .replace("{count}", &locked_chats.len().to_string()),
                    theme::medium(13.5),
                    palette.text,
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let toggle_lbl = if app.mcp_ui.show_locked_chats_footer {
                        gettext(locale, "Hide")
                    } else {
                        gettext(locale, "Show")
                    };
                    if mini_pill_button(
                        ui,
                        toggle_lbl.as_ref(),
                        None,
                        palette.panel,
                        palette.surface_hover,
                        palette.secondary,
                    )
                    .clicked()
                    {
                        app.mcp_ui.show_locked_chats_footer = !app.mcp_ui.show_locked_chats_footer;
                    }
                });
            });
            if app.mcp_ui.show_locked_chats_footer {
                ui.add_space(8.0);
                for (idx, row) in locked_chats.iter().enumerate() {
                    if idx > 0 {
                        row_divider(ui, &palette);
                    }
                    let picture = app.avatar_for(&target_account_id, &row.id);
                    ui.horizontal(|ui| {
                        let (av_rect, _) =
                            ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                        super::widgets::paint_avatar(
                            ui,
                            &palette,
                            av_rect,
                            &row.name,
                            &row.id,
                            picture.as_deref(),
                        );
                        theme::text(ui, &row.name, theme::medium(13.0), palette.text);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            access_level_pills(ui, &palette, locale, row.level, true);
                        });
                    });
                }
            }
        });
    }
}

fn show_webhooks_tab(app: &mut App, ui: &mut egui::Ui, config: &McpConfig) {
    let palette = app.palette;
    let locale = app.locale;
    let now = unix_now();

    let wh_header_w = ui.available_width();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((wh_header_w - 155.0).max(180.0));
            theme::text(
                ui,
                gettext(locale, "Secure Outbound Webhooks"),
                theme::semibold(15.0),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Wake local agents or custom apps with HMAC-SHA256 signed events & SSRF protection.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if mini_pill_button(
                ui,
                &gettext(locale, "+ New Webhook"),
                None,
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
            )
            .clicked()
            {
                app.actions.push(Action::McpOpenWebhookDialog(None));
            }
        });
    });

    ui.add_space(10.0);

    if config.webhooks.is_empty() {
        empty_state_card(
            ui,
            &palette,
            Icon::Link,
            &gettext(locale, "No webhooks configured"),
            &gettext(
                locale,
                "Add a localhost or remote HTTPS webhook to wake agents on incoming messages, reactions, @mentions, or completed media downloads. Blocked and locked chats are never sent.",
            ),
        );
        return;
    }

    for wh in &config.webhooks {
        let circuit_open = wh.is_circuit_open(now);
        let status_color = if !wh.enabled {
            palette.dim
        } else if circuit_open {
            palette.danger
        } else if wh.consecutive_failures > 0 {
            palette.warning
        } else {
            palette.accent
        };

        card_frame(&palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Row 1: status dot + name on left; Test + Edit + Rotate + Delete + Toggle on right.
            ui.horizontal(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 4.2, status_color);
                theme::text(ui, &wh.name, theme::semibold(14.5), palette.text);
                if circuit_open {
                    pill_badge(
                        ui,
                        &gettext(locale, "Circuit open"),
                        palette.danger.gamma_multiply(0.18),
                        palette.danger,
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if whatsapp_toggle(ui, &palette, wh.enabled).clicked() {
                        app.actions.push(Action::McpToggleWebhookEnabled {
                            webhook_id: wh.id.clone(),
                            enabled: !wh.enabled,
                        });
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Trash,
                        15.0,
                        palette.secondary,
                        palette.danger,
                        &gettext(locale, "Delete webhook"),
                    )
                    .clicked()
                    {
                        app.actions.push(Action::McpDeleteWebhook(wh.id.clone()));
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Refresh,
                        15.0,
                        palette.secondary,
                        palette.accent,
                        &gettext(locale, "Rotate HMAC signing secret"),
                    )
                    .clicked()
                    {
                        app.actions
                            .push(Action::McpRotateWebhookSecret(wh.id.clone()));
                    }
                    if theme::icon_button(
                        ui,
                        Icon::Pencil,
                        15.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Edit webhook"),
                    )
                    .clicked()
                    {
                        app.actions
                            .push(Action::McpOpenWebhookDialog(Some(wh.id.clone())));
                    }
                    if mini_pill_button(
                        ui,
                        &gettext(locale, "Test"),
                        Some(Icon::Send),
                        palette.panel,
                        palette.surface_hover,
                        palette.text,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::McpTestWebhook(wh.id.clone()));
                    }
                });
            });

            ui.add_space(4.0);
            // Row 2: URL + network/privacy badges.
            ui.horizontal_wrapped(|ui| {
                theme::text(ui, &wh.url, theme::regular(12.0), palette.secondary);
                pill_badge(
                    ui,
                    crate::i18n::localized(locale, wh.network_mode.label()).as_ref(),
                    palette.panel,
                    if wh.network_mode == WebhookNetworkMode::LocalhostOnly {
                        palette.accent
                    } else {
                        palette.warning
                    },
                );
                pill_badge(
                    ui,
                    crate::i18n::localized(locale, wh.payload_mode.label()).as_ref(),
                    palette.panel,
                    palette.secondary,
                );
            });

            ui.add_space(6.0);
            // Row 3: subscribed event chips + trigger prefix.
            ui.horizontal_wrapped(|ui| {
                for ev in &wh.events {
                    pill_badge(
                        ui,
                        ev.wire_name(),
                        palette.accent.gamma_multiply(0.14),
                        palette.accent,
                    );
                }
                if !wh.trigger_prefix.is_empty() {
                    pill_badge(
                        ui,
                        &format!("Prefix: {}", wh.trigger_prefix),
                        palette.panel,
                        palette.text,
                    );
                }
                if wh.payload_format == crate::mcp::config::WebhookPayloadFormat::WakeCompatible {
                    pill_badge(
                        ui,
                        gettext(locale, "Wake format").as_ref(),
                        palette.panel,
                        palette.accent,
                    );
                }
                match wh.auth_mode {
                    crate::mcp::config::WebhookAuthMode::None => {}
                    crate::mcp::config::WebhookAuthMode::BearerToken => {
                        pill_badge(
                            ui,
                            gettext(locale, "Bearer auth").as_ref(),
                            palette.panel,
                            palette.accent,
                        );
                    }
                    crate::mcp::config::WebhookAuthMode::CustomHeader => {
                        let lbl = if wh.auth_header_name.trim().is_empty() {
                            gettext(locale, "Header auth").into_owned()
                        } else {
                            format!("Header: {}", wh.auth_header_name.trim())
                        };
                        pill_badge(ui, &lbl, palette.panel, palette.accent);
                    }
                }
                if wh.from_me_filter != crate::mcp::config::WebhookDirectionFilter::All {
                    pill_badge(
                        ui,
                        gettext(locale, wh.from_me_filter.label()).as_ref(),
                        palette.panel,
                        palette.secondary,
                    );
                }
                if wh.only_with_media {
                    pill_badge(
                        ui,
                        gettext(locale, "Media only").as_ref(),
                        palette.panel,
                        palette.secondary,
                    );
                }
                if wh.only_with_reply {
                    pill_badge(
                        ui,
                        gettext(locale, "Replies only").as_ref(),
                        palette.panel,
                        palette.secondary,
                    );
                }
                if wh.aggregate_enabled {
                    let secs = wh.aggregate_delay();
                    let wait = if secs % 60 == 0 {
                        gettext(locale, "Combines for {n} min").replace("{n}", &(secs / 60).to_string())
                    } else {
                        gettext(locale, "Combines for {n} s").replace("{n}", &secs.to_string())
                    };
                    pill_badge(ui, &wait, palette.panel, palette.accent);
                }
            });

            if wh.total_delivered > 0 || wh.total_failed > 0 {
                ui.add_space(5.0);
                let latency = wh
                    .last_latency_ms
                    .map(|ms| format!(" · {ms} ms"))
                    .unwrap_or_default();
                theme::text(
                    ui,
                    format!(
                        "{} ok · {} failed{latency}",
                        wh.total_delivered, wh.total_failed
                    ),
                    theme::regular(11.0),
                    palette.dim,
                );
            }
            if let Some(outcome) = app.mcp_ui.webhook_test_results.get(&wh.id) {
                ui.add_space(3.0);
                theme::text(
                    ui,
                    &outcome.message,
                    theme::medium(11.5),
                    if outcome.ok {
                        palette.accent
                    } else {
                        palette.danger
                    },
                );
            }
        });
        ui.add_space(8.0);
    }
}

fn show_audit_log_tab(app: &mut App, ui: &mut egui::Ui, _config: &McpConfig) {
    let palette = app.palette;
    let locale = app.locale;

    if !app.mcp_ui.audit_loaded {
        app.refresh_mcp_audit_log();
    }

    let mut filter_changed = false;
    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            for (src, label) in [
                (None, "All"),
                (Some(AuditSource::Mcp), "MCP"),
                (Some(AuditSource::Webhook), "Webhooks"),
            ] {
                let active = app.mcp_ui.audit_filter.source == src;
                if seg_pill_btn(
                    ui,
                    gettext(locale, label).as_ref(),
                    if active {
                        palette.accent
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.on_accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.audit_filter.source = src;
                    filter_changed = true;
                }
            }

            ui.add_space(6.0);
            for grp in [
                AuditDecisionFilter::All,
                AuditDecisionFilter::Success,
                AuditDecisionFilter::DeniedOrBlocked,
                AuditDecisionFilter::Failed,
            ] {
                let active = app.mcp_ui.audit_filter.decision_group == grp;
                if seg_pill_btn(
                    ui,
                    crate::i18n::localized(locale, grp.label()).as_ref(),
                    if active {
                        palette.accent.gamma_multiply(0.22)
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.audit_filter.decision_group = grp;
                    filter_changed = true;
                }
            }
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let audit_hint = theme::hint_text(
                ui,
                gettext(locale, "Search agent, tool, chat…").as_ref(),
                theme::regular(13.0),
                palette.dim,
            );
            let search_resp = ui.add(
                TextEdit::singleline(&mut app.mcp_ui.audit_filter.search)
                    .desired_width(220.0)
                    .hint_text(audit_hint),
            );
            if search_resp.changed() {
                filter_changed = true;
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if mini_pill_button(
                    ui,
                    &gettext(locale, "Clear"),
                    Some(Icon::Trash),
                    palette.danger.gamma_multiply(0.14),
                    palette.danger.gamma_multiply(0.24),
                    palette.danger,
                )
                .clicked()
                {
                    app.actions.push(Action::McpClearAuditLog);
                }
                if mini_pill_button(
                    ui,
                    &gettext(locale, "Export JSON"),
                    Some(Icon::Download),
                    palette.panel,
                    palette.surface_hover,
                    palette.text,
                )
                .clicked()
                {
                    app.actions.push(Action::McpExportAuditLog);
                }
                if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    15.0,
                    palette.secondary,
                    palette.text,
                    &gettext(locale, "Refresh log"),
                )
                .clicked()
                {
                    app.actions.push(Action::McpRefreshAuditLog);
                }
            });
        });
    });

    if filter_changed {
        app.refresh_mcp_audit_log();
    }

    ui.add_space(10.0);

    if app.mcp_ui.audit_rows.is_empty() {
        empty_state_card(
            ui,
            &palette,
            Icon::FileText,
            &gettext(locale, "No access log entries yet"),
            &gettext(
                locale,
                "Every MCP tool call, policy block, approval decision, and webhook delivery is recorded inside your SQLCipher-encrypted audit database.",
            ),
        );
        return;
    }

    card_frame(&palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let rows = app.mcp_ui.audit_rows.clone();
        for (idx, row) in rows.iter().enumerate() {
            if idx > 0 {
                row_divider(ui, &palette);
            }
            let (badge_bg, badge_fg) = if row.decision.is_success() {
                (palette.accent.gamma_multiply(0.18), palette.accent)
            } else if row.decision.is_warning() {
                (palette.warning.gamma_multiply(0.20), palette.warning)
            } else {
                (palette.danger.gamma_multiply(0.18), palette.danger)
            };

            ui.horizontal(|ui| {
                pill_badge(
                    ui,
                    if row.source == AuditSource::Webhook {
                        "HOOK"
                    } else {
                        "MCP"
                    },
                    palette.panel,
                    palette.secondary,
                );
                theme::text(ui, &row.actor_name, theme::semibold(13.0), palette.text);
                theme::text(ui, &row.action, theme::medium(12.5), palette.accent);
                if let Some(ref title) = row.chat_title {
                    theme::text(
                        ui,
                        format!("· {title}"),
                        theme::regular(12.0),
                        palette.secondary,
                    );
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    theme::text(
                        ui,
                        format!("{} ms", row.latency_ms),
                        theme::regular(11.0),
                        palette.dim,
                    );
                    pill_badge(
                        ui,
                        crate::i18n::localized(locale, row.decision.label()).as_ref(),
                        badge_bg,
                        badge_fg,
                    );
                });
            });

            if row.detail.is_some() || row.preview.is_some() {
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(ref detail) = row.detail {
                        theme::text(ui, detail, theme::regular(11.5), palette.secondary);
                    }
                    if let Some(ref preview) = row.preview {
                        theme::text(
                            ui,
                            format!("“{preview}”"),
                            theme::regular(11.5),
                            palette.dim,
                        );
                    }
                });
            }
        }
    });
}

/// Custom modal dialog for creating or editing an MCP Agent.
pub fn draw_agent_dialog(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let is_edit = app.mcp_ui.agent_draft.editing_id.is_some();

    theme::text(
        ui,
        if is_edit {
            gettext(locale, "Edit MCP Agent")
        } else {
            gettext(locale, "New MCP Agent")
        },
        theme::bold(18.0),
        palette.text,
    );
    ui.add_space(10.0);

    theme::text(
        ui,
        gettext(locale, "Agent name"),
        theme::medium(12.5),
        palette.secondary,
    );
    let name_hint = theme::hint_text(
        ui,
        "e.g. Claude Desktop, Cursor, Local Assistant",
        theme::regular(13.0),
        palette.dim,
    );
    ui.add(
        TextEdit::singleline(&mut app.mcp_ui.agent_draft.name)
            .desired_width(ui.available_width())
            .hint_text(name_hint),
    );

    if app.accounts.len() > 1 {
        ui.add_space(10.0);
        theme::text(
            ui,
            gettext(locale, "Bound WhatsApp account"),
            theme::medium(12.5),
            palette.secondary,
        );
        ui.horizontal_wrapped(|ui| {
            for acct in &app.accounts {
                let label = acct
                    .me_name
                    .as_deref()
                    .or(acct.me.as_deref())
                    .unwrap_or(acct.id.as_str());
                let active = app.mcp_ui.agent_draft.account_id == acct.id;
                if seg_pill_btn(
                    ui,
                    label,
                    if active {
                        palette.accent
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.on_accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.agent_draft.account_id = acct.id.clone();
                }
            }
        });
    }

    ui.add_space(10.0);
    theme::text(
        ui,
        gettext(locale, "Capabilities"),
        theme::medium(12.5),
        palette.secondary,
    );
    ui.checkbox(
        &mut app.mcp_ui.agent_draft.allow_read,
        gettext(locale, "Read chats, messages, contacts & search").as_ref(),
    );
    ui.checkbox(
        &mut app.mcp_ui.agent_draft.allow_media_download,
        gettext(locale, "Download media/files & read local attachment paths").as_ref(),
    );
    ui.checkbox(
        &mut app.mcp_ui.agent_draft.allow_write,
        gettext(locale, "Send messages & reactions").as_ref(),
    );

    if app.mcp_ui.agent_draft.allow_write {
        ui.add_space(8.0);
        theme::text(
            ui,
            gettext(locale, "Write guard (for this agent)"),
            theme::medium(12.5),
            palette.secondary,
        );
        ui.horizontal_wrapped(|ui| {
            for policy in [
                WritePolicy::AlwaysAsk,
                WritePolicy::AllowAlways,
                WritePolicy::DenyAll,
            ] {
                let active = app.mcp_ui.agent_draft.write_policy == policy;
                if seg_pill_btn(
                    ui,
                    crate::i18n::localized(locale, policy.label()).as_ref(),
                    if active {
                        palette.accent
                    } else {
                        palette.panel
                    },
                    if active {
                        palette.on_accent
                    } else {
                        palette.secondary
                    },
                    palette.surface_hover,
                    active,
                )
                .clicked()
                {
                    app.mcp_ui.agent_draft.write_policy = policy;
                }
            }
        });
    }

    ui.add_space(8.0);
    theme::text(
        ui,
        gettext(locale, "Chat scope"),
        theme::medium(12.5),
        palette.secondary,
    );
    ui.horizontal_wrapped(|ui| {
        for scope in [
            ChatScopeMode::AllExceptBlocked,
            ChatScopeMode::AllowlistOnly,
        ] {
            let active = app.mcp_ui.agent_draft.chat_scope == scope;
            if seg_pill_btn(
                ui,
                crate::i18n::localized(locale, scope.label()).as_ref(),
                if active {
                    palette.accent
                } else {
                    palette.panel
                },
                if active {
                    palette.on_accent
                } else {
                    palette.secondary
                },
                palette.surface_hover,
                active,
            )
            .clicked()
            {
                app.mcp_ui.agent_draft.chat_scope = scope;
            }
        }
    });

    ui.add_space(16.0);
    ui.horizontal(|ui| {
        if mini_pill_button(
            ui,
            &gettext(locale, "Cancel"),
            None,
            palette.panel,
            palette.surface_hover,
            palette.text,
        )
        .clicked()
        {
            app.dialog = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let save_label = if is_edit {
                gettext(locale, "Save changes")
            } else {
                gettext(locale, "Create & Generate Key")
            };
            if mini_pill_button(
                ui,
                save_label.as_ref(),
                Some(Icon::Check),
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
            )
            .clicked()
            {
                app.actions.push(Action::McpSaveAgentDraft);
            }
        });
    });
}

/// Custom modal dialog for creating or editing a hardened outbound Webhook.
pub fn draw_webhook_dialog(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let is_edit = app.mcp_ui.webhook_draft.editing_id.is_some();
    let config = app.mcp.config_snapshot();

    theme::text(
        ui,
        if is_edit {
            gettext(locale, "Edit Outbound Webhook")
        } else {
            gettext(locale, "New Outbound Webhook")
        },
        theme::bold(18.0),
        palette.text,
    );
    ui.add_space(8.0);

    let dialog_scroll = egui::ScrollArea::vertical()
        .id_salt("mcp-webhook-dialog-scroll")
        .max_height(430.0);
    // Demo captures of the lower sections.
    #[cfg(feature = "demo")]
    let dialog_scroll = if let Some(offset) = std::env::var("WHATZAP_DEMO_SCROLL")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        dialog_scroll.vertical_scroll_offset(offset)
    } else {
        dialog_scroll
    };
    dialog_scroll.show(ui, |ui| {
            theme::text(ui, gettext(locale, "Webhook name"), theme::medium(12.0), palette.secondary);
            let wh_name_hint =
                theme::hint_text(ui, "e.g. Wake Local Agent", theme::regular(13.0), palette.dim);
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.webhook_draft.name)
                    .desired_width(ui.available_width())
                    .hint_text(wh_name_hint),
            );

            ui.add_space(8.0);
            theme::text(ui, gettext(locale, "Network security mode"), theme::medium(12.0), palette.secondary);
            ui.horizontal(|ui| {
                for mode in [
                    WebhookNetworkMode::LocalhostOnly,
                    WebhookNetworkMode::HttpsRemote,
                ] {
                    let active = app.mcp_ui.webhook_draft.network_mode == mode;
                    if seg_pill_btn(
                        ui,
                        gettext(locale, mode.label()).as_ref(),
                        if active { palette.accent } else { palette.panel },
                        if active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.network_mode = mode;
                    }
                }
            });

            ui.add_space(6.0);
            theme::text(ui, gettext(locale, "Target URL"), theme::medium(12.0), palette.secondary);
            let url_hint = theme::hint_text(
                ui,
                "http://127.0.0.1:8787/webhook",
                theme::regular(13.0),
                palette.dim,
            );
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.webhook_draft.url)
                    .desired_width(ui.available_width())
                    .hint_text(url_hint),
            );
            match validate_webhook_url_syntax(
                &app.mcp_ui.webhook_draft.url,
                app.mcp_ui.webhook_draft.network_mode,
            ) {
                Ok(_) => {
                    theme::text(
                        ui,
                        gettext(locale, "URL passes SSRF & scheme checks (redirects disabled, HMAC-SHA256 signed)"),
                        theme::regular(11.0),
                        palette.accent,
                    );
                }
                Err(err) => {
                    theme::text(ui, format!("{err}"), theme::regular(11.0), palette.danger);
                }
            }

            ui.add_space(8.0);
            theme::text(
                ui,
                gettext(locale, "Outbound authentication"),
                theme::medium(12.0),
                palette.secondary,
            );
            ui.horizontal_wrapped(|ui| {
                for mode in [
                    crate::mcp::config::WebhookAuthMode::None,
                    crate::mcp::config::WebhookAuthMode::BearerToken,
                    crate::mcp::config::WebhookAuthMode::CustomHeader,
                ] {
                    let active = app.mcp_ui.webhook_draft.auth_mode == mode;
                    if seg_pill_btn(
                        ui,
                        gettext(locale, mode.label()).as_ref(),
                        if active { palette.accent } else { palette.panel },
                        if active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.auth_mode = mode;
                    }
                }
            });
            if app.mcp_ui.webhook_draft.auth_mode == crate::mcp::config::WebhookAuthMode::CustomHeader {
                ui.add_space(4.0);
                theme::text(
                    ui,
                    gettext(locale, "Custom auth header name"),
                    theme::medium(11.5),
                    palette.secondary,
                );
                let hdr_hint = theme::hint_text(ui, "X-OpenClaw-Token", theme::regular(13.0), palette.dim);
                ui.add(
                    TextEdit::singleline(&mut app.mcp_ui.webhook_draft.auth_header_name)
                        .desired_width(ui.available_width())
                        .hint_text(hdr_hint),
                );
            }
            if app.mcp_ui.webhook_draft.auth_mode != crate::mcp::config::WebhookAuthMode::None {
                ui.add_space(4.0);
                theme::text(
                    ui,
                    gettext(locale, "Auth token (stored encrypted)"),
                    theme::medium(11.5),
                    palette.secondary,
                );
                ui.horizontal(|ui| {
                    let tok_hint = theme::hint_text(
                        ui,
                        gettext(locale, "Paste receiver bearer or API token…").as_ref(),
                        theme::regular(13.0),
                        palette.dim,
                    );
                    let w = (ui.available_width() - 34.0).max(120.0);
                    ui.add(
                        TextEdit::singleline(&mut app.mcp_ui.webhook_draft.auth_token)
                            .password(!app.mcp_ui.webhook_draft.show_auth_token)
                            .desired_width(w)
                            .hint_text(tok_hint),
                    );
                    let eye_tip = if app.mcp_ui.webhook_draft.show_auth_token {
                        gettext(locale, "Hide token")
                    } else {
                        gettext(locale, "Show token")
                    };
                    if theme::icon_button(
                        ui,
                        if app.mcp_ui.webhook_draft.show_auth_token {
                            Icon::EyeOff
                        } else {
                            Icon::Eye
                        },
                        16.0,
                        palette.secondary,
                        palette.text,
                        &eye_tip,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.show_auth_token =
                            !app.mcp_ui.webhook_draft.show_auth_token;
                    }
                });
            }

            ui.add_space(8.0);
            theme::text(ui, gettext(locale, "Trigger events"), theme::medium(12.0), palette.secondary);
            for ev in WebhookEventKind::ALL {
                let mut checked = app.mcp_ui.webhook_draft.events.contains(&ev);
                if ui
                    .checkbox(&mut checked, gettext(locale, ev.label()).as_ref())
                    .changed()
                {
                    if checked {
                        app.mcp_ui.webhook_draft.events.insert(ev);
                    } else {
                        app.mcp_ui.webhook_draft.events.remove(&ev);
                    }
                }
            }

            ui.add_space(8.0);
            theme::text(ui, gettext(locale, "Payload privacy mode"), theme::medium(12.0), palette.secondary);
            ui.horizontal(|ui| {
                for mode in [WebhookPayloadMode::Full, WebhookPayloadMode::MetadataOnly] {
                    let active = app.mcp_ui.webhook_draft.payload_mode == mode;
                    if seg_pill_btn(
                        ui,
                        gettext(locale, mode.label()).as_ref(),
                        if active { palette.accent } else { palette.panel },
                        if active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.payload_mode = mode;
                    }
                }
            });

            ui.add_space(6.0);
            theme::text(
                ui,
                gettext(locale, "Payload format"),
                theme::medium(12.0),
                palette.secondary,
            );
            ui.horizontal_wrapped(|ui| {
                for fmt in [
                    crate::mcp::config::WebhookPayloadFormat::WhatZapStandard,
                    crate::mcp::config::WebhookPayloadFormat::WakeCompatible,
                ] {
                    let active = app.mcp_ui.webhook_draft.payload_format == fmt;
                    if seg_pill_btn(
                        ui,
                        gettext(locale, fmt.label()).as_ref(),
                        if active { palette.accent } else { palette.panel },
                        if active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.payload_format = fmt;
                    }
                }
            });

            ui.add_space(8.0);
            theme::text(ui, gettext(locale, "Chat kinds"), theme::medium(12.0), palette.secondary);
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.include_direct,
                    gettext(locale, "Direct").as_ref(),
                );
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.include_groups,
                    gettext(locale, "Groups").as_ref(),
                );
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.include_channels,
                    gettext(locale, "Channels").as_ref(),
                );
            });

            ui.add_space(6.0);
            theme::text(
                ui,
                gettext(locale, "Direction & content filters"),
                theme::medium(12.0),
                palette.secondary,
            );
            ui.horizontal_wrapped(|ui| {
                for dir in [
                    crate::mcp::config::WebhookDirectionFilter::All,
                    crate::mcp::config::WebhookDirectionFilter::IncomingOnly,
                    crate::mcp::config::WebhookDirectionFilter::OutgoingOnly,
                ] {
                    let active = app.mcp_ui.webhook_draft.from_me_filter == dir;
                    if seg_pill_btn(
                        ui,
                        gettext(locale, dir.label()).as_ref(),
                        if active { palette.accent } else { palette.panel },
                        if active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.from_me_filter = dir;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.only_with_media,
                    gettext(locale, "Only messages with media").as_ref(),
                );
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.only_with_reply,
                    gettext(locale, "Only quoted replies").as_ref(),
                );
            });

            if !config.agents.is_empty() {
                ui.add_space(8.0);
                theme::text(
                    ui,
                    gettext(locale, "Chat access scope"),
                    theme::medium(12.0),
                    palette.secondary,
                );
                ui.horizontal_wrapped(|ui| {
                    let custom_active = app.mcp_ui.webhook_draft.linked_agent_id.is_none();
                    if seg_pill_btn(
                        ui,
                        gettext(locale, "All non-blocked chats").as_ref(),
                        if custom_active { palette.accent } else { palette.panel },
                        if custom_active { palette.on_accent } else { palette.secondary },
                        palette.surface_hover,
                        custom_active,
                    )
                    .clicked()
                    {
                        app.mcp_ui.webhook_draft.linked_agent_id = None;
                    }
                    for agent in &config.agents {
                        let active = app.mcp_ui.webhook_draft.linked_agent_id.as_deref()
                            == Some(agent.id.as_str());
                        if seg_pill_btn(
                            ui,
                            &format!("Match {}", agent.name),
                            if active { palette.accent } else { palette.panel },
                            if active { palette.on_accent } else { palette.secondary },
                            palette.surface_hover,
                            active,
                        )
                        .clicked()
                        {
                            app.mcp_ui.webhook_draft.linked_agent_id = Some(agent.id.clone());
                        }
                    }
                });
            }

            ui.add_space(8.0);
            theme::text(
                ui,
                gettext(locale, "Optional wake trigger prefix (e.g. @ai or /ask)"),
                theme::medium(12.0),
                palette.secondary,
            );
            let prefix_hint = theme::hint_text(
                ui,
                "Leave empty to fire on all matching messages",
                theme::regular(13.0),
                palette.dim,
            );
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.webhook_draft.trigger_prefix)
                    .desired_width(ui.available_width())
                    .hint_text(prefix_hint),
            );
            ui.add_space(4.0);
            theme::text(
                ui,
                gettext(locale, "Optional wake keywords (comma-separated)"),
                theme::medium(12.0),
                palette.secondary,
            );
            let kw_hint = theme::hint_text(
                ui,
                "urgent, invoice, deploy",
                theme::regular(13.0),
                palette.dim,
            );
            ui.add(
                TextEdit::singleline(&mut app.mcp_ui.webhook_draft.trigger_keywords_csv)
                    .desired_width(ui.available_width())
                    .hint_text(kw_hint),
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.trigger_keywords_all,
                    gettext(locale, "Require all keywords").as_ref(),
                );
                ui.checkbox(
                    &mut app.mcp_ui.webhook_draft.case_sensitive,
                    gettext(locale, "Case-sensitive trigger").as_ref(),
                );
            });

            ui.add_space(12.0);
            theme::text(
                ui,
                gettext(locale, "Delay & combine messages"),
                theme::medium(12.0),
                palette.secondary,
            );
            let combine_on = app.mcp_ui.webhook_draft.aggregate_enabled;
            ui.horizontal(|ui| {
                if whatsapp_toggle(ui, &palette, combine_on).clicked() {
                    app.mcp_ui.webhook_draft.aggregate_enabled = !combine_on;
                }
                let label = if combine_on {
                    gettext(locale, "Wait and combine messages of a chat")
                } else {
                    gettext(locale, "Send directly (no delay)")
                };
                theme::text(ui, label, theme::regular(13.0), palette.text);
            });
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Counts from the first message of a chat, so the agent receives the whole conversation instead of just a greeting.",
                )
                .as_ref(),
                theme::regular(11.0),
                palette.dim,
            );
            if combine_on {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (secs, label) in [
                        (60_u32, "1 min"),
                        (300, "5 min"),
                        (600, "10 min"),
                        (1800, "30 min"),
                        (3600, "1 hour"),
                    ] {
                        let active = app.mcp_ui.webhook_draft.aggregate_delay_secs == secs;
                        let text = gettext(locale, label);
                        if seg_pill_btn(
                            ui,
                            text.as_ref(),
                            if active { palette.accent } else { palette.panel },
                            if active { palette.on_accent } else { palette.secondary },
                            palette.surface_hover,
                            active,
                        )
                        .clicked()
                        {
                            app.mcp_ui.webhook_draft.aggregate_delay_secs = secs;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Delay (seconds)"),
                        theme::regular(12.0),
                        palette.secondary,
                    );
                    ui.add(
                        egui::DragValue::new(&mut app.mcp_ui.webhook_draft.aggregate_delay_secs)
                            .range(
                                crate::mcp::config::WEBHOOK_AGGREGATE_MIN_SECS
                                    ..=crate::mcp::config::WEBHOOK_AGGREGATE_MAX_SECS,
                            )
                            .speed(5.0),
                    );
                });
                ui.add_space(4.0);
                let extend_on = app.mcp_ui.webhook_draft.typing_extend_enabled;
                ui.horizontal(|ui| {
                    if whatsapp_toggle(ui, &palette, extend_on).clicked() {
                        app.mcp_ui.webhook_draft.typing_extend_enabled = !extend_on;
                    }
                    theme::text(
                        ui,
                        gettext(locale, "Extend while the contact is typing"),
                        theme::regular(13.0),
                        palette.text,
                    );
                });
                if extend_on {
                    ui.horizontal(|ui| {
                        theme::text(
                            ui,
                            gettext(locale, "Extend by (seconds)"),
                            theme::regular(12.0),
                            palette.secondary,
                        );
                        ui.add(
                            egui::DragValue::new(&mut app.mcp_ui.webhook_draft.typing_extend_secs)
                                .range(
                                    crate::mcp::config::WEBHOOK_TYPING_EXTEND_MIN_SECS
                                        ..=crate::mcp::config::WEBHOOK_TYPING_EXTEND_MAX_SECS,
                                )
                                .speed(1.0),
                        );
                    });
                    theme::paragraph(
                        ui,
                        gettext(
                            locale,
                            "If they are still typing when the countdown ends, it waits this much longer and checks again, up to 10 minutes in total.",
                        )
                        .as_ref(),
                        theme::regular(11.0),
                        palette.dim,
                    );
                }
            }
        });

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if mini_pill_button(
            ui,
            &gettext(locale, "Cancel"),
            None,
            palette.panel,
            palette.surface_hover,
            palette.text,
        )
        .clicked()
        {
            app.dialog = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let save_label = if is_edit {
                gettext(locale, "Save webhook")
            } else {
                gettext(locale, "Create & Generate Secret")
            };
            if mini_pill_button(
                ui,
                save_label.as_ref(),
                Some(Icon::Check),
                palette.accent,
                palette.accent_hover,
                palette.on_accent,
            )
            .clicked()
            {
                app.actions.push(Action::McpSaveWebhookDraft);
            }
        });
    });
}

/// One-time secret reveal dialog for newly generated agent API keys and webhook HMAC secrets.
pub fn draw_secret_reveal_dialog(
    app: &mut App,
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    secret: &str,
    endpoint: Option<&str>,
    is_webhook: bool,
) {
    let palette = app.palette;
    let locale = app.locale;

    ui.horizontal(|ui| {
        theme::icon(ui, Icon::Lock, 20.0, palette.accent);
        theme::text(ui, title, theme::bold(17.5), palette.text);
    });
    ui.add_space(6.0);
    theme::paragraph(ui, subtitle, theme::regular(13.0), palette.secondary);
    ui.add_space(12.0);

    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(secret)
                        .monospace()
                        .size(12.5)
                        .color(palette.text),
                )
                .selectable(true),
            );
        });

    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        if mini_pill_button(
            ui,
            &gettext(locale, "Copy Secret"),
            Some(Icon::Copy),
            palette.accent,
            palette.accent_hover,
            palette.on_accent,
        )
        .clicked()
        {
            ui.ctx().copy_text(secret.to_string());
        }
        if !is_webhook
            && let Some(ep) = endpoint
            && mini_pill_button(
                ui,
                &gettext(locale, "Copy MCP JSON Config"),
                Some(Icon::Link),
                palette.surface,
                palette.surface_hover,
                palette.text,
            )
            .clicked()
        {
            ui.ctx()
                .copy_text(McpManager::http_client_snippet(ep, secret));
        }
    });

    ui.add_space(14.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if mini_pill_button(
            ui,
            &gettext(locale, "Done"),
            None,
            palette.panel,
            palette.surface_hover,
            palette.text,
        )
        .clicked()
        {
            app.dialog = None;
        }
    });
}

fn card_frame(palette: &Palette) -> Frame {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 3))
        .inner_margin(Margin::same(14))
}

fn empty_state_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    title: &str,
    description: &str,
) {
    card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            theme::icon(ui, icon, 28.0, palette.accent.gamma_multiply(0.75));
            ui.add_space(6.0);
            theme::text(ui, title, theme::semibold(14.5), palette.text);
            ui.add_space(4.0);
            theme::paragraph(ui, description, theme::regular(12.5), palette.secondary);
            ui.add_space(10.0);
        });
    });
}

fn stat_chip(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            theme::text(ui, text, theme::medium(11.5), palette.secondary);
        });
}

fn row_divider(ui: &mut egui::Ui, palette: &Palette) {
    ui.add_space(7.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, palette.outline);
    ui.add_space(7.0);
}

fn seg_pill_btn(
    ui: &mut egui::Ui,
    label: &str,
    fill: Color32,
    fg: Color32,
    hover: Color32,
    active: bool,
) -> egui::Response {
    let font = if active {
        theme::semibold(12.0)
    } else {
        theme::medium(12.0)
    };
    let galley = if label.chars().any(crate::bidi::is_rtl) {
        crate::bidi::layout_job(
            ui,
            egui::text::LayoutJob::simple_singleline(label.to_string(), font, fg),
        )
    } else {
        ui.painter().layout_no_wrap(label.to_string(), font, fg)
    };
    let size = galley.size() + vec2(18.0, 10.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if active {
        fill
    } else if resp.hovered() {
        hover
    } else {
        fill
    };
    ui.painter().rect_filled(rect, CornerRadius::same(99), bg);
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

fn mini_pill_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<Icon>,
    fill: Color32,
    hover: Color32,
    fg: Color32,
) -> egui::Response {
    let galley = if label.chars().any(crate::bidi::is_rtl) {
        crate::bidi::layout_job(
            ui,
            egui::text::LayoutJob::simple_singleline(label.to_string(), theme::semibold(12.0), fg),
        )
    } else {
        ui.painter()
            .layout_no_wrap(label.to_string(), theme::semibold(12.0), fg)
    };
    let icon_pad = if icon.is_some() { 18.0 } else { 0.0 };
    let size = galley.size() + vec2(20.0 + icon_pad, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if resp.hovered() { hover } else { fill };
    ui.painter().rect_filled(rect, CornerRadius::same(99), bg);
    let mut text_x = rect.left() + 10.0;
    if let Some(ic) = icon {
        let ic_rect =
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(13.0, 13.0));
        theme::paint_icon(ui, ic, ic_rect, 13.0, fg);
        text_x += 18.0;
    }
    ui.painter().galley(
        pos2(text_x, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
