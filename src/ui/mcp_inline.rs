//! Inline live MCP proposals rendered inside the conversation and as a
//! non-modal floating access-request panel below the top bar.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Stroke, pos2, vec2};

use crate::app::App;
use crate::app::mcp::InlineProposalSnapshot;
use crate::i18n::{gettext, ngettext};
use crate::mcp::approval::{McpBatchPreviewItem, McpWritePreview};
use crate::model::Action;
use crate::theme::{self, Icon, Palette};

fn agent_badge(ui: &mut egui::Ui, _palette: &Palette, name: &str, color_index: usize) {
    let color = super::mcp_approval::AGENT_AVATAR_COLORS
        [color_index % super::mcp_approval::AGENT_AVATAR_COLORS.len()];
    let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 12.0, color);
    let initial = name.chars().next().unwrap_or('A').to_string();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initial,
        theme::semibold(12.0),
        egui::Color32::WHITE,
    );
}

fn reply_strip(ui: &mut egui::Ui, palette: &Palette, quoted: &crate::mcp::approval::QuotedPreview) {
    super::mcp_approval::draw_quoted_strip(ui, palette, &quoted.sender_name, &quoted.summary);
    ui.add_space(6.0);
}

fn file_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    file: &crate::mcp::approval::MediaPreviewItem,
) {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let rtl = matches!(locale, crate::i18n::Locale::Arabic);
            let row_layout = if rtl {
                Layout::right_to_left(Align::Min)
            } else {
                Layout::left_to_right(Align::Min)
            };
            ui.with_layout(row_layout, |ui| {
                let icon = if file.mime.starts_with("image/") {
                    Icon::Image
                } else if file.mime.starts_with("video/") {
                    Icon::Video
                } else if file.mime.starts_with("audio/") {
                    Icon::Mic
                } else {
                    Icon::FileText
                };
                theme::icon(ui, icon, 15.0, palette.accent);
                ui.vertical(|ui| {
                    theme::text(ui, &file.name, theme::medium(12.5), palette.text);
                    let kind = if file.mime.starts_with("image/") {
                        gettext(locale, "Image").into_owned()
                    } else if file.mime.starts_with("video/") {
                        gettext(locale, "Video").into_owned()
                    } else if file.mime.starts_with("audio/") {
                        gettext(locale, "Audio").into_owned()
                    } else {
                        gettext(locale, "Document").into_owned()
                    };
                    let kind = if file.as_document {
                        format!(
                            "{} · {} · {}",
                            kind,
                            gettext(locale, "Sent as document"),
                            crate::util::bytes(file.size)
                        )
                    } else {
                        format!("{} · {}", kind, crate::util::bytes(file.size))
                    };
                    theme::text(ui, &kind, theme::regular(11.0), palette.secondary);
                    theme::text(ui, &file.path, theme::regular(10.5), palette.dim)
                        .on_hover_text(&file.path);
                });
            });
        });
    ui.add_space(4.0);
}

fn batch_item(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    action: &McpBatchPreviewItem,
) {
    match action {
        McpBatchPreviewItem::SendMessage { text, reply_to } => {
            if let Some(quoted) = reply_to {
                reply_strip(ui, palette, quoted);
            }
            theme::paragraph(ui, text, theme::regular(13.5), palette.text);
        }
        McpBatchPreviewItem::SendMedia {
            files,
            caption,
            reply_to,
            ..
        } => {
            if let Some(quoted) = reply_to {
                reply_strip(ui, palette, quoted);
            }
            for file in files {
                file_card(ui, palette, locale, file);
            }
            if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
                theme::paragraph(ui, caption, theme::regular(13.5), palette.text);
            }
        }
        McpBatchPreviewItem::SendReaction {
            emoji,
            target_summary,
            ..
        } => {
            ui.horizontal(|ui| {
                theme::text(ui, emoji, theme::regular(20.0), palette.text);
                if let Some(summary) = target_summary {
                    theme::text(ui, summary, theme::regular(12.5), palette.secondary);
                }
            });
        }
    }
    ui.add_space(6.0);
}

pub(crate) fn preview_body(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    preview: &McpWritePreview,
) {
    match preview {
        McpWritePreview::SendMessage { text, reply_to } => {
            if let Some(quoted) = reply_to {
                reply_strip(ui, palette, quoted);
            }
            theme::paragraph(ui, text, theme::regular(14.0), palette.text);
        }
        McpWritePreview::SendMedia {
            files,
            caption,
            reply_to,
            ..
        } => {
            if let Some(quoted) = reply_to {
                reply_strip(ui, palette, quoted);
            }
            for file in files {
                file_card(ui, palette, locale, file);
            }
            if let Some(caption) = caption.as_deref().filter(|c| !c.trim().is_empty()) {
                theme::paragraph(ui, caption, theme::regular(14.0), palette.text);
            }
        }
        McpWritePreview::ForwardMessages {
            from_chat_title,
            messages,
            to_chats,
            ..
        } => {
            theme::text(
                ui,
                gettext(locale, "Forwarded from {chat}").replace("{chat}", from_chat_title),
                theme::medium(12.5),
                palette.accent,
            );
            ui.add_space(4.0);
            for message in messages.iter().take(6) {
                theme::text(
                    ui,
                    format!("{}: {}", message.sender_name, message.summary),
                    theme::regular(12.5),
                    palette.text,
                );
            }
            if messages.len() > 6 {
                theme::text(
                    ui,
                    gettext(locale, "and {count} more")
                        .replace("{count}", &(messages.len() - 6).to_string()),
                    theme::regular(11.5),
                    palette.secondary,
                );
            }
            ui.add_space(6.0);
            let names: Vec<String> = to_chats.iter().map(|c| c.title.clone()).collect();
            theme::text(
                ui,
                gettext(locale, "To: {chats}").replace("{chats}", &names.join(", ")),
                theme::regular(12.0),
                palette.secondary,
            );
        }
        McpWritePreview::SendBatch { actions } => {
            theme::text(
                ui,
                ngettext(
                    locale,
                    "{count} action",
                    "{count} actions",
                    actions.len() as u32,
                )
                .replace("{count}", &actions.len().to_string()),
                theme::semibold(12.0),
                palette.accent,
            );
            ui.add_space(4.0);
            for (index, action) in actions.iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                batch_item(ui, palette, locale, action);
            }
        }
        McpWritePreview::SendReaction {
            emoji,
            target_summary,
            ..
        } => {
            ui.horizontal(|ui| {
                theme::text(ui, emoji, theme::regular(22.0), palette.text);
                ui.vertical(|ui| {
                    theme::text(
                        ui,
                        if emoji.is_empty() {
                            gettext(locale, "Remove reaction").into_owned()
                        } else {
                            gettext(locale, "React with {emoji}").replace("{emoji}", emoji)
                        },
                        theme::medium(13.0),
                        palette.text,
                    );
                    if let Some(summary) = target_summary {
                        theme::text(ui, summary, theme::regular(11.5), palette.secondary);
                    }
                });
            });
        }
        McpWritePreview::AccessRequest { .. } => {}
        other => {
            theme::paragraph(
                ui,
                other.short_summary(),
                theme::regular(14.0),
                palette.text,
            );
        }
    }
}

/// Whether "Always in this chat" trust is meaningful for the proposal.
pub(crate) fn supports_chat_trust(preview: &McpWritePreview) -> bool {
    match preview {
        McpWritePreview::ForwardMessages { to_chats, .. } => to_chats.len() == 1,
        McpWritePreview::AccessRequest { .. } => false,
        McpWritePreview::PublishStatus { .. }
        | McpWritePreview::LikeStatus { .. }
        | McpWritePreview::DeleteStatus { .. } => false,
        _ => true,
    }
}

/// Draws the active pending message/media/reaction/batch proposal in the
/// conversation transcript. Virtual only: never inserted into `messages`.
pub(crate) fn transcript_proposal(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    proposal: &InlineProposalSnapshot,
    actions: &mut Vec<Action>,
) {
    let request_id = &proposal.request_id;
    let counting = proposal.countdown_remaining;
    let rtl = matches!(locale, crate::i18n::Locale::Arabic);
    let bubble_align = if rtl { Align::Min } else { Align::Max };
    let text_align = if rtl { Align::Max } else { Align::Min };
    let header_layout = if rtl {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.add_space(6.0);
    ui.with_layout(Layout::top_down(bubble_align), |ui| {
        let max_width = (ui.available_width() * 0.88).max(220.0);
        Frame::new()
            .fill(palette.bubble_out)
            .stroke(Stroke::new(
                1.2,
                palette
                    .accent
                    .gamma_multiply(impl_countdown_alpha(counting.is_some())),
            ))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_max_width(max_width);
                ui.with_layout(Layout::top_down(text_align), |ui| {
                    ui.set_max_width(max_width);
                    ui.with_layout(header_layout, |ui| {
                        agent_badge(
                            ui,
                            palette,
                            &proposal.agent_name,
                            proposal.agent_color_index,
                        );
                        ui.with_layout(Layout::top_down(text_align), |ui| {
                            theme::text(
                                ui,
                                &proposal.agent_name,
                                theme::semibold(12.5),
                                palette.accent,
                            );
                            if let Some((secs, _)) = counting {
                                theme::text(
                                    ui,
                                    gettext(locale, "Sending in {secs}s")
                                        .replace("{secs}", &secs.to_string()),
                                    theme::medium(11.5),
                                    palette.accent,
                                );
                            } else {
                                theme::text(
                                    ui,
                                    gettext(locale, "Pending approval · Not sent yet"),
                                    theme::regular(11.5),
                                    palette.secondary,
                                );
                            }
                        });
                    });
                    ui.add_space(6.0);
                    preview_body(ui, palette, locale, &proposal.preview);
                    if let Some((_, fraction)) = counting {
                        ui.add_space(6.0);
                        let bar_w = ui.available_width().max(80.0);
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(bar_w, 4.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, palette.surface);
                        let fill = rect.with_max_x(rect.left() + rect.width() * fraction);
                        ui.painter().rect_filled(fill, 2.0, palette.accent);
                    }
                });
            });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if counting.is_some() {
                let undo = gettext(locale, "Undo");
                if theme::soft_button(ui, palette, None, undo.as_ref(), false).clicked() {
                    actions.push(Action::McpInlineUndo {
                        request_id: request_id.clone(),
                    });
                }
            } else {
                let decline = gettext(locale, "Decline");
                if theme::icon_button(
                    ui,
                    Icon::X,
                    16.0,
                    palette.danger,
                    palette.text,
                    decline.as_ref(),
                )
                .clicked()
                {
                    actions.push(Action::McpResolveApproval {
                        request_id: request_id.clone(),
                        decision: crate::mcp::approval::ApprovalDecision::Deny,
                    });
                }
                let approve = if proposal.preview.is_reaction() {
                    gettext(locale, "Approve reaction")
                } else {
                    gettext(locale, "Approve and send")
                };
                if theme::icon_button(
                    ui,
                    Icon::Check,
                    16.0,
                    palette.accent,
                    palette.text,
                    approve.as_ref(),
                )
                .clicked()
                {
                    actions.push(Action::McpInlineApprove {
                        request_id: request_id.clone(),
                    });
                }
                let more = gettext(locale, "More approval actions");
                if theme::icon_button(
                    ui,
                    Icon::Ellipsis,
                    16.0,
                    palette.secondary,
                    palette.text,
                    more.as_ref(),
                )
                .clicked()
                {
                    actions.push(Action::McpInlineToggleMenu {
                        open: !proposal.menu_open,
                    });
                }
            }
        });
        if proposal.menu_open && counting.is_none() {
            ui.add_space(4.0);
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if matches!(proposal.preview, McpWritePreview::SendMessage { .. }) {
                            let save = gettext(locale, "Save as Draft");
                            if theme::soft_button(ui, palette, None, save.as_ref(), false).clicked()
                            {
                                actions.push(Action::McpResolveApproval {
                                    request_id: request_id.clone(),
                                    decision: crate::mcp::approval::ApprovalDecision::SaveAsDraft,
                                });
                            }
                        }
                        let later = gettext(locale, "Review later");
                        if theme::soft_button(ui, palette, None, later.as_ref(), false).clicked() {
                            actions.push(Action::McpResolveApproval {
                                request_id: request_id.clone(),
                                decision: crate::mcp::approval::ApprovalDecision::MoveToQueue,
                            });
                        }
                        if proposal.preview.requires_send_countdown()
                            && supports_chat_trust(&proposal.preview)
                        {
                            let chat = gettext(locale, "Always in this chat");
                            if theme::soft_button(ui, palette, None, chat.as_ref(), false).clicked()
                            {
                                actions.push(Action::McpResolveApproval {
                                    request_id: request_id.clone(),
                                    decision:
                                        crate::mcp::approval::ApprovalDecision::AllowAlwaysForChat,
                                });
                            }
                            let agent = gettext(locale, "Always for {agent}")
                                .replace("{agent}", &proposal.agent_name);
                            if theme::soft_button(ui, palette, None, agent.as_ref(), false)
                                .clicked()
                            {
                                actions.push(Action::McpResolveApproval {
                                    request_id: request_id.clone(),
                                    decision:
                                        crate::mcp::approval::ApprovalDecision::AllowAlwaysForAgent,
                                });
                            }
                        }
                    });
                });
        }
    });
}

fn impl_countdown_alpha(counting: bool) -> f32 {
    if counting { 0.95 } else { 0.55 }
}

/// Renders a proposed reaction chip attached to its target message bubble.
pub(crate) fn reaction_proposal_inline(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    proposal: &InlineProposalSnapshot,
    actions: &mut Vec<Action>,
) {
    let McpWritePreview::SendReaction { emoji, .. } = &proposal.preview else {
        return;
    };
    if proposal.countdown_remaining.is_some() {
        return;
    }
    let rtl = matches!(locale, crate::i18n::Locale::Arabic);
    let side = if rtl { Align::Min } else { Align::Max };
    ui.add_space(3.0);
    ui.with_layout(Layout::top_down(side), |ui| {
        Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.55)))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    agent_badge(
                        ui,
                        palette,
                        &proposal.agent_name,
                        proposal.agent_color_index,
                    );
                    theme::text(
                        ui,
                        if emoji.is_empty() {
                            gettext(locale, "Remove reaction").into_owned()
                        } else {
                            format!("{emoji} {}", gettext(locale, "Reaction"))
                        },
                        theme::medium(13.0),
                        palette.text,
                    );
                    let decline = gettext(locale, "Decline");
                    if theme::icon_button(
                        ui,
                        Icon::X,
                        13.0,
                        palette.danger,
                        palette.text,
                        decline.as_ref(),
                    )
                    .clicked()
                    {
                        actions.push(Action::McpResolveApproval {
                            request_id: proposal.request_id.clone(),
                            decision: crate::mcp::approval::ApprovalDecision::Deny,
                        });
                    }
                    let approve = gettext(locale, "Approve reaction");
                    if theme::icon_button(
                        ui,
                        Icon::Check,
                        13.0,
                        palette.accent,
                        palette.text,
                        approve.as_ref(),
                    )
                    .clicked()
                    {
                        actions.push(Action::McpInlineApprove {
                            request_id: proposal.request_id.clone(),
                        });
                    }
                });
            });
    });
}

/// Floating access-request panel under the top bar on the right. No modal
/// backdrop and no countdown, because grants are immediately reversible.
pub(crate) fn show_access_panel(app: &mut App, ctx: &egui::Context) {
    let Some((request_id, agent_name, agent_color_index, summary, chats)) = app
        .mcp_ui
        .active_approval
        .as_ref()
        .filter(|req| req.preview.is_access_request())
        .and_then(|req| match &req.preview {
            McpWritePreview::AccessRequest { summary, chats } => Some((
                req.request_id.clone(),
                req.agent_name.clone(),
                req.agent_color_index,
                summary.clone(),
                chats.clone(),
            )),
            _ => None,
        })
    else {
        return;
    };
    if app.mcp_ui.access_draft_request.as_deref() != Some(request_id.as_str())
        || app.mcp_ui.access_draft_choices.len() != chats.len()
    {
        app.mcp_ui.access_draft_choices = chats
            .iter()
            .map(|chat| (chat.chat_id.clone(), true, chat.requested_level))
            .collect();
        app.mcp_ui.access_draft_request = Some(request_id.clone());
    }
    let palette = app.palette;
    let locale = app.locale;
    let screen = ctx.content_rect();
    let width = 420.0_f32.min((screen.width() - 24.0).max(240.0));
    let top_room = super::caption_room(ctx, screen, f32::INFINITY);
    let position = pos2(
        (screen.right() - width - 12.0).max(screen.left() + 12.0),
        screen.top() + top_room.top + 58.0,
    );
    let list_height = (screen.bottom() - position.y - 170.0).clamp(120.0, 300.0);
    let mut actions: Vec<Action> = Vec::new();
    egui::Area::new(egui::Id::unique("whatzap-mcp-access-panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(position)
        .show(ctx, |ui| {
            Frame::new()
                .fill(palette.overlay)
                .stroke(Stroke::new(1.2, palette.accent.gamma_multiply(0.7)))
                .corner_radius(CornerRadius::same(theme::RADIUS + 4))
                .inner_margin(Margin::same(12))
                .shadow(palette.modal_shadow())
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.horizontal(|ui| {
                        agent_badge(ui, &palette, &agent_name, agent_color_index);
                        ui.vertical(|ui| {
                            theme::text(
                                ui,
                                gettext(locale, "Agent requests chat access"),
                                theme::semibold(14.0),
                                palette.text,
                            );
                            theme::text(ui, &agent_name, theme::regular(11.5), palette.secondary);
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let close = gettext(locale, "Deny access request");
                            if theme::icon_button(
                                ui,
                                Icon::X,
                                15.0,
                                palette.danger,
                                palette.text,
                                close.as_ref(),
                            )
                            .clicked()
                            {
                                actions.push(Action::McpResolveApproval {
                                    request_id: request_id.clone(),
                                    decision: crate::mcp::approval::ApprovalDecision::Deny,
                                });
                            }
                        });
                    });
                    if let Some(summary) = summary.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    {
                        ui.add_space(5.0);
                        theme::paragraph(ui, summary, theme::regular(12.0), palette.secondary);
                    }
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("mcp-inline-access", &request_id))
                        .max_height(list_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (index, chat) in chats.iter().enumerate() {
                                let Some((_, selected, level)) =
                                    app.mcp_ui.access_draft_choices.get_mut(index)
                                else {
                                    continue;
                                };
                                if chat.chat_kind == "channel"
                                    && *level == crate::mcp::config::ChatAccessLevel::Full
                                {
                                    *level = crate::mcp::config::ChatAccessLevel::ReadOnly;
                                }
                                Frame::new()
                                    .fill(palette.surface)
                                    .stroke(Stroke::new(1.0, palette.outline))
                                    .corner_radius(CornerRadius::same(7))
                                    .inner_margin(Margin::symmetric(8, 5))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.checkbox(selected, "");
                                            ui.vertical(|ui| {
                                                theme::text(
                                                    ui,
                                                    &chat.chat_title,
                                                    theme::medium(12.5),
                                                    palette.text,
                                                );
                                                if !chat.reason.trim().is_empty() {
                                                    theme::text(
                                                        ui,
                                                        chat.reason.trim(),
                                                        theme::regular(10.5),
                                                        palette.secondary,
                                                    );
                                                }
                                            });
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if chat.chat_kind == "channel" {
                                                        theme::pill_button(
                                                            ui,
                                                            &palette,
                                                            &gettext(locale, "Read-only"),
                                                            true,
                                                        );
                                                    } else {
                                                        for candidate in [
                                                            crate::mcp::config::ChatAccessLevel::ReadOnly,
                                                            crate::mcp::config::ChatAccessLevel::Full,
                                                        ] {
                                                            let active = *level == candidate;
                                                            let label = gettext(
                                                                locale,
                                                                candidate.label(),
                                                            );
                                                            if theme::pill_button(
                                                                ui,
                                                                &palette,
                                                                label.as_ref(),
                                                                active,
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
                                ui.add_space(4.0);
                            }
                        });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let grant = gettext(locale, "Grant selected");
                        if theme::pill_button(ui, &palette, grant.as_ref(), true).clicked() {
                            actions.push(Action::McpInlineApprove {
                                request_id: request_id.clone(),
                            });
                        }
                        let later = gettext(locale, "Review later");
                        if theme::soft_button(ui, &palette, None, later.as_ref(), false).clicked()
                        {
                            actions.push(Action::McpResolveApproval {
                                request_id: request_id.clone(),
                                decision: crate::mcp::approval::ApprovalDecision::MoveToQueue,
                            });
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let deny = gettext(locale, "Deny all");
                            if theme::soft_button(ui, &palette, None, deny.as_ref(), false).clicked()
                            {
                                actions.push(Action::McpResolveApproval {
                                    request_id: request_id.clone(),
                                    decision: crate::mcp::approval::ApprovalDecision::Deny,
                                });
                            }
                        });
                    });
                });
        });
    app.actions.extend(actions);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }

    fn draw_app(app: &mut App, width: f32, height: f32) -> Vec<String> {
        let ctx = egui::Context::default();
        app.attach(&ctx);
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let ctx = ui.ctx().clone();
                    app.background_frame(&ctx);
                    app.frame_ui(ui);
                },
            );
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let mut out = Vec::new();
        for clipped in &shapes {
            texts(&clipped.shape, &mut out);
        }
        out
    }

    fn draw(flags: &str, width: f32, height: f32) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        let (mut app, _events) = App::headless(AppDirs::under(root.path()), Settings::default());
        crate::demo::populate(&mut app);
        crate::demo::apply_flags(&mut app, Some(flags));
        draw_app(&mut app, width, height)
    }

    #[test]
    fn inline_message_renders_in_english_and_arabic_without_touching_messages() {
        for (flags, expected) in [
            (
                "mcp-popup",
                "Hi! I reviewed the revised PDF contract and everything looks ready for signature tomorrow at 10:00 AM.",
            ),
            (
                "ar,mcp-popup",
                "مرحباً! راجعت ملف العقد contract_v2.pdf وكل شيء جاهز للتوقيع غداً الساعة 10:00 صباحاً.",
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (mut app, _events) =
                App::headless(AppDirs::under(root.path()), Settings::default());
            crate::demo::populate(&mut app);
            crate::demo::apply_flags(&mut app, Some(flags));
            let chat = app.open_chat.clone().unwrap();
            let before = app.conversations[&chat].messages.len();
            assert!(app.mcp_ui.active_approval.is_some());
            let snapshot = app.mcp_inline_proposal(&app.account().id, &chat).unwrap();
            assert!(!snapshot.1);
            assert!(app.mcp_pending_for_chat(&app.account().id, &chat));
            let drawn = draw_app(&mut app, 1180.0, 780.0);
            assert!(drawn.iter().any(|text| text == expected), "{drawn:?}");
            assert!(drawn.iter().any(|text| text == "Claude Desktop"));
            assert_eq!(
                app.mcp_ui.active_approval.as_ref().unwrap().request_id,
                "req_demo_1"
            );
            assert_eq!(
                app.conversations
                    .get(&chat)
                    .map_or(before, |conversation| conversation.messages.len()),
                before,
                "the proposal is virtual, never inserted into archived messages"
            );
        }
    }

    #[test]
    fn inline_countdown_shows_remaining_time_progress_and_undo() {
        let drawn = draw("mcp-countdown", 1180.0, 780.0);
        assert!(
            drawn.iter().any(|text| text.starts_with("Sending in")),
            "{drawn:?}"
        );
        assert!(drawn.iter().any(|text| text == "Undo"), "{drawn:?}");
        assert!(!drawn.iter().any(|text| text == "Approve and send"));
    }

    #[test]
    fn access_request_panel_renders_english_arabic_and_narrow() {
        for (flags, width, height) in [
            ("mcp-access-popup", 1180.0, 780.0),
            ("ar,mcp-access-popup", 1180.0, 780.0),
            ("mcp-access-popup", 330.0, 560.0),
            ("ar,mcp-access-popup", 330.0, 560.0),
        ] {
            let drawn = draw(flags, width, height);
            assert!(
                drawn.iter().any(|text| text == "Claude Desktop"),
                "{flags}: {drawn:?}"
            );
            assert!(!drawn.iter().any(|text| text == "Sending in 10s"));
        }
    }

    #[test]
    fn trust_option_is_only_offered_for_single_chat_proposals() {
        let single = McpWritePreview::ForwardMessages {
            from_chat_id: "1@g.us".into(),
            from_chat_title: "Group".into(),
            messages: Vec::new(),
            to_chats: vec![crate::mcp::approval::ChatSummary {
                chat_id: "2@s.whatsapp.net".into(),
                title: "Ada".into(),
            }],
            strip_forward_tag: None,
        };
        assert!(supports_chat_trust(&single));
        let multiple = McpWritePreview::ForwardMessages {
            from_chat_id: "1@g.us".into(),
            from_chat_title: "Group".into(),
            messages: Vec::new(),
            to_chats: vec![
                crate::mcp::approval::ChatSummary {
                    chat_id: "2@s.whatsapp.net".into(),
                    title: "Ada".into(),
                },
                crate::mcp::approval::ChatSummary {
                    chat_id: "3@s.whatsapp.net".into(),
                    title: "Bob".into(),
                },
            ],
            strip_forward_tag: None,
        };
        assert!(!supports_chat_trust(&multiple));
        assert!(!supports_chat_trust(&McpWritePreview::AccessRequest {
            summary: None,
            chats: Vec::new(),
        }));
    }
}
