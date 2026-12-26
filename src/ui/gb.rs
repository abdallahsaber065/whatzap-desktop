//! UI for all 30 GBWhatsApp-inspired settings, dialogs, status viewer, and banners.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2,
};

use crate::app::App;
use crate::emoji::EmojiStyle;
use crate::gb::{
    AutoReplyRule, CallBlockAction, ChatMediaVisibility, ChatPrivacyOverride, QuickReply,
    StatusKind, TRANSLATE_LANGS, VideoSendMode,
};
use crate::i18n::gettext;
use crate::model::{Action, ChatKind, Dialog};
use crate::settings::WallpaperColor;
use crate::theme::{self, Icon};
use crate::voice::VoiceEffect;

use super::settings::{Section, Text, translated};
use super::widgets;

/// Appends the four GBWhatsApp-inspired sections into Settings (all searchable).
pub(super) fn append_sections(app: &App, out: &mut Vec<Section>) {
    out.push(privacy_section(app));
    out.push(productivity_section(app));
    out.push(media_status_section(app));
    out.push(interface_section(app));
}

fn gb_switch(
    ui: &mut egui::Ui,
    app: &mut App,
    get: fn(&crate::gb::GbSettings) -> bool,
    set: fn(&mut crate::gb::GbSettings, bool),
) {
    let mut val = get(&app.settings.gb);
    let palette = app.palette;
    let resp = widgets::switch(ui, &palette, &mut val);
    theme::reveal_focus(&resp);
    if resp.changed() {
        set(&mut app.settings.gb, val);
        app.actions.push(Action::GbSyncSettings);
    }
}

/// 1..10: Privacidade e discrição.
fn privacy_section(app: &App) -> Section {
    let locale = app.locale;
    let palette = app.palette;
    let mut s = Section::with_tab(
        crate::model::SettingsTab::Privacy,
        Text::from(gettext(locale, "Enhanced privacy & discretion").into_owned()),
    );

    // #4 Modo fantasma (master switch)
    s.row(
        gettext(locale, "Ghost mode").into_owned(),
        gettext(locale, "Freezes last seen, enables passive receipts (1 local tick), hides typing, pauses auto-replies, and blocks read, audio, status, and call receipts.").into_owned(),
        |ui, app| {
            let mut on = app.settings.gb.ghost_mode;
            let resp = widgets::switch(ui, &app.palette, &mut on);
            theme::reveal_focus(&resp);
            if resp.changed() {
                app.actions.push(Action::GbToggleGhostMode);
            }
        },
    );

    // #4b Sincronizar privacidade na conta no Modo Fantasma
    s.row(
        gettext(locale, "Sync account privacy in Ghost mode").into_owned(),
        gettext(locale, "Applies on WhatsApp servers: Last seen = Nobody (keeping exceptions), Online = Same as last seen, and Read receipts = Off, preventing Online, Last seen, blue tick, and Status view leaks from your linked phone. Restores previous values when disabled.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.ghost_sync_account_privacy,
                |g, v| g.ghost_sync_account_privacy = v,
            );
        },
    );

    // #1 Congelar visto por último
    s.row(
        gettext(locale, "Freeze last seen").into_owned(),
        gettext(
            locale,
            "Prevents WhatZap Desktop from announcing online presence while the app is open.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.freeze_last_seen,
                |g, v| g.freeze_last_seen = v,
            );
        },
    );

    // #2 Ocultar segundo visto (manter apenas 1 visto)
    s.row(
        gettext(locale, "Hide 2nd tick (1 tick)").into_owned(),
        gettext(locale, "WhatZap Desktop sends only passive receipts (inactive) and blocks all local leaks (typing, read, played audio, status, and call receipts). Your linked primary phone still confirms delivery while online.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.hide_second_tick,
                |g, v| g.hide_second_tick = v,
            );
        },
    );

    // #3 Confirmação de leitura somente após responder
    s.row(
        gettext(locale, "Read receipts only after replying").into_owned(),
        gettext(locale, "Holds blue ticks when opening a chat and only sends the receipt once you reply in that conversation.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.read_receipts_on_reply,
                |g, v| g.read_receipts_on_reply = v,
            );
        },
    );

    // #5 Anti-apagar mensagens
    s.row(
        gettext(locale, "Anti-delete messages").into_owned(),
        gettext(locale, "Keeps the original content locally when the sender deletes a message for everyone, showing a notice in the bubble.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.anti_delete_messages,
                |g, v| g.anti_delete_messages = v,
            );
        },
    );

    // #6 Anti-apagar status
    s.row(
        gettext(locale, "Anti-delete statuses").into_owned(),
        gettext(
            locale,
            "Keeps captured statuses saved locally even when the contact deletes them later.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.anti_delete_status,
                |g, v| g.anti_delete_status = v,
            );
        },
    );

    // Visualização única: preservação, máscara ao clicar e modo de pareamento Android
    s.row(
        gettext(locale, "View and preserve view-once media").into_owned(),
        gettext(locale, "Decrypts and saves view-once photos, videos, and audio locally when media keys arrive, allowing unlimited replay and saving without sending an open receipt.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.preserve_view_once,
                |g, v| g.preserve_view_once = v,
            );
        },
    );

    s.row(
        gettext(locale, "Hide preview until clicked (view-once)").into_owned(),
        gettext(locale, "Shows preserved view-once media as a discreet card until you click to reveal it, with an option to hide it again.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.view_once_reveal_on_click,
                |g, v| g.view_once_reveal_on_click = v,
            );
        },
    );

    let linked = app.is_linked();
    let android_pairing_on = app.settings.gb.view_once_android_pairing;
    s.row(
        gettext(locale, "View-once compatible pairing (mobile mode)").into_owned(),
        gettext(locale, "Sets a mobile profile (Android, iOS, or Business) during registration so WhatsApp delivers live view-once media keys. Requires unlinking and scanning the QR code again.").into_owned(),
        move |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.view_once_android_pairing,
                |g, v| g.view_once_android_pairing = v,
            );
            if linked {
                ui.add_space(6.0);
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Smartphone),
                    &gettext(app.locale, "Unlink to re-pair…"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::ShowDialog(Dialog::ConfirmUnlink));
                }
            }
        },
    );

    if android_pairing_on {
        s.row(
            gettext(locale, "Pairing profile (view-once)").into_owned(),
            gettext(locale, "Choose the registration profile used when generating a new QR code. Changing it after pairing requires unlinking and re-pairing.").into_owned(),
            move |ui, app| {
                let current = app.settings.gb.effective_view_once_pairing_profile();
                egui::ComboBox::from_id_salt("gb-view-once-pairing-profile")
                    .selected_text(crate::i18n::localized(locale, current.label()))
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for profile in crate::gb::ViewOncePairingProfile::ALL {
                            let resp = ui
                                .selectable_label(
                                    current == profile,
                                    crate::i18n::localized(locale, profile.label()),
                                )
                                .on_hover_text(crate::i18n::localized(locale, profile.hint()));
                            if resp.clicked() && current != profile {
                                app.settings.gb.set_view_once_pairing_profile(profile);
                                app.actions.push(Action::GbSyncSettings);
                            }
                        }
                    });
            },
        );
    }

    // #7 View statuses anonymously
    s.row(
        gettext(locale, "View statuses anonymously").into_owned(),
        gettext(
            locale,
            "Does not send a view receipt when opening statuses in WhatZap Desktop's viewer.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.anonymous_status_view,
                |g, v| g.anonymous_status_view = v,
            );
        },
    );

    // #8 Modo privacidade de tela (blur)
    s.row(
        gettext(locale, "Screen privacy mode").into_owned(),
        gettext(locale, "Hides names, avatars, and previews in the chat list, revealing them only on hover (Ctrl+Shift+B).").into_owned(),
        |ui, app| {
            let mut on = app.settings.gb.privacy_blur_mode;
            let resp = widgets::switch(ui, &app.palette, &mut on);
            theme::reveal_focus(&resp);
            if resp.changed() {
                app.actions.push(Action::GbTogglePrivacyBlur);
            }
        },
    );

    s.row(
        gettext(locale, "Also blur message text in privacy mode").into_owned(),
        gettext(
            locale,
            "Keeps message contents blurred until you hover over the bubble.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.privacy_blur_messages,
                |g, v| g.privacy_blur_messages = v,
            );
        },
    );

    // DND: Do Not Disturb mode
    s.row(
        translated(locale, "Do Not Disturb mode (DND)"),
        translated(
            locale,
            "Pauses the WhatsApp connection inside WhatZap Desktop and silences notifications without disconnecting your device from the internet.",
        ),
        |ui, app| {
            let mut on = app.settings.gb.dnd_mode;
            let resp = widgets::switch(ui, &app.palette, &mut on);
            theme::reveal_focus(&resp);
            if resp.changed() {
                app.actions.push(Action::GbToggleDnd);
            }
        },
    );

    // #13 Always Online
    s.row(
        translated(locale, "Always online"),
        translated(
            locale,
            "Keeps your account appearing online while WhatZap Desktop is connected. Enabling this automatically turns off Ghost mode and Freeze last seen.",
        ),
        |ui, app| {
            let mut on = app.settings.gb.always_online;
            let resp = widgets::switch(ui, &app.palette, &mut on);
            theme::reveal_focus(&resp);
            if resp.changed() {
                app.settings.gb.always_online = on;
                if on {
                    if app.settings.gb.ghost_mode {
                        app.actions.push(Action::GbToggleGhostMode);
                    }
                    app.settings.gb.freeze_last_seen = false;
                }
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );

    // #61 Notification protection
    s.row(
        translated(locale, "Hide sender in notifications"),
        translated(
            locale,
            "Replaces contact and group names and hides avatars in desktop notifications.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.notify_hide_sender,
                |g, v| g.notify_hide_sender = v,
            );
        },
    );
    s.row(
        translated(locale, "Hide message preview in notifications"),
        translated(
            locale,
            "Hides the message text body in desktop notifications while keeping alerts active.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.notify_hide_preview,
                |g, v| g.notify_hide_preview = v,
            );
        },
    );
    s.row(
        translated(locale, "Hide caller in call notifications"),
        translated(
            locale,
            "Hides the caller's name in incoming voice and video call alerts.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.notify_hide_caller,
                |g, v| g.notify_hide_caller = v,
            );
        },
    );

    // #9 & #10 Per-contact / Per-group privacy
    let custom_privacy_count = app.settings.gb.chat_privacy.len();
    s.row(
        translated(locale, "Per-contact & per-group privacy"),
        gettext(
            locale,
            "{count} chat(s) with custom privacy overrides (blue ticks, 2nd tick, typing, status views, view-once, or group ghost mode).",
        )
        .replace("{count}", &custom_privacy_count.to_string()),
        move |ui, app| {
            let enabled = app.open_chat.is_some();
            ui.add_enabled_ui(enabled, |ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Shield),
                    &gettext(app.locale, "Configure open chat…"),
                    false,
                )
                .clicked()
                    && let Some(chat) = app.open_chat.clone()
                {
                    app.actions.push(Action::GbOpenChatPrivacy(chat));
                }
            });
        },
    );

    // #11 Call blocker
    let blocked_call_count = app.settings.gb.blocked_callers.len();
    let unknown_status = if app.settings.gb.block_unknown_callers {
        gettext(locale, "blocking unknown callers")
    } else {
        gettext(locale, "allowing unknown callers")
    };
    s.row(
        translated(locale, "Call blocker"),
        gettext(locale, "{count} per-contact call rule(s) • {unknown}.")
            .replace("{count}", &blocked_call_count.to_string())
            .replace("{unknown}", &unknown_status),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::PhoneOff),
                &gettext(app.locale, "Manage call blocker…"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::GbCallBlocker));
            }
        },
    );

    // #55 & #57 App Lock & Locked Chats active method quick status
    let app_lock_status = if app.settings.app_lock_hash.is_some() {
        gettext(locale, "App lock: {method}").replace(
            "{method}",
            &crate::i18n::localized(locale, app.settings.app_lock_method.label()),
        )
    } else {
        gettext(locale, "App lock: Off").into_owned()
    };
    let chat_lock_status = if app.settings.chat_lock_code_hash.is_some() {
        gettext(locale, "Locked chats: {method}").replace(
            "{method}",
            &crate::i18n::localized(locale, app.settings.chat_lock_method.label()),
        )
    } else {
        gettext(locale, "Locked chats: Off").into_owned()
    };
    let auto_lock_label = app.settings.app_lock_after.label(app.locale).into_owned();
    s.row(
        translated(locale, "App lock & locked chats"),
        gettext(
            locale,
            "{app_lock} • {chat_lock} • Inactivity lock: {timeout}.",
        )
        .replace("{app_lock}", &app_lock_status)
        .replace("{chat_lock}", &chat_lock_status)
        .replace("{timeout}", &auto_lock_label),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Lock),
                &gettext(app.locale, "Lock now"),
                false,
            )
            .clicked()
            {
                if app.settings.app_lock_hash.is_some() {
                    app.actions.push(Action::LockApp);
                } else {
                    app.toast(gettext(
                        app.locale,
                        "Set a password, PIN, or pattern in Privacy > App lock to lock the app.",
                    ));
                }
            }
        },
    );

    s
}

/// 11..20: Mensagens e produtividade.
fn productivity_section(app: &App) -> Section {
    let locale = app.locale;
    let palette = app.palette;
    let mut s = Section::with_tab(
        crate::model::SettingsTab::PlusTools,
        Text::from(gettext(locale, "Messaging & productivity").into_owned()),
    );

    // #13 Mensagem rápida para número não salvo
    s.block(
        vec![
            Text::from(gettext(locale, "Quick message to unsaved number").into_owned()),
            Text::from("telefone numero"),
        ],
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Quick message to unsaved number"),
                theme::medium(13.5),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    app.locale,
                    "Enter country + area + number (e.g. 5511999998888) and an optional message.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_phone)
                        .hint_text("5511999998888")
                        .desired_width(155.0)
                        .font(theme::regular(13.0))
                        .text_color(palette.text),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_phone_msg)
                        .hint_text(gettext(app.locale, "Optional message…").as_ref())
                        .desired_width(210.0)
                        .font(theme::regular(13.0))
                        .text_color(palette.text),
                );
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Open / Send"), true)
                    .clicked()
                {
                    let phone = std::mem::take(&mut app.gb.draft_phone);
                    let message = std::mem::take(&mut app.gb.draft_phone_msg);
                    app.actions.push(Action::GbSendToNumber { phone, message });
                }
            });
            ui.add_space(8.0);
        },
    );

    // #14 Transmissão / envio em massa
    s.row(
        gettext(locale, "Broadcast & bulk send").into_owned(),
        gettext(
            locale,
            "Select multiple chats at once and send the same message to all of them.",
        )
        .into_owned(),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Send),
                &gettext(app.locale, "Open broadcast…"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::GbBroadcast));
            }
        },
    );

    // #16 Tradutor integrado na bolha
    s.row(
        gettext(locale, "Built-in message translator").into_owned(),
        gettext(locale, "Adds a \"Translate\" button to each message menu (sends the selected message text to translate.googleapis.com) and displays the translation inside the bubble.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.translator_enabled,
                |g, v| g.translator_enabled = v,
            );
        },
    );
    s.row(
        gettext(locale, "Translation target language").into_owned(),
        gettext(locale, "Language used by the built-in translator.").into_owned(),
        move |ui, app| {
            let current = app.settings.gb.translator_target_lang.clone();
            let current_label = TRANSLATE_LANGS
                .iter()
                .find(|(code, _)| *code == current)
                .map(|(_, label)| *label)
                .unwrap_or(&current);
            egui::ComboBox::from_id_salt("gb-translate-lang")
                .selected_text(current_label)
                .width(150.0)
                .show_ui(ui, |ui| {
                    for &(code, label) in TRANSLATE_LANGS {
                        if ui.selectable_label(current == code, label).clicked() {
                            app.settings.gb.translator_target_lang = code.to_owned();
                            app.actions.push(Action::GbSyncSettings);
                        }
                    }
                });
        },
    );

    // #17 Confirmação antes de enviar figurinha ou áudio
    s.row(
        gettext(locale, "Confirm before sending sticker").into_owned(),
        gettext(
            locale,
            "Asks for confirmation before sending stickers to prevent accidental sends.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.confirm_before_send_sticker,
                |g, v| g.confirm_before_send_sticker = v,
            );
        },
    );
    s.row(
        gettext(locale, "Confirm before sending voice note").into_owned(),
        gettext(
            locale,
            "Asks for confirmation after recording a voice note before sending.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.confirm_before_send_voice,
                |g, v| g.confirm_before_send_voice = v,
            );
        },
    );

    // #18 Desativar / confirmar chamadas acidentais
    s.row(
        gettext(locale, "Hide call buttons in header").into_owned(),
        gettext(
            locale,
            "Hides the voice and video call icons at the top of the chat.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.hide_call_buttons,
                |g, v| g.hide_call_buttons = v,
            );
        },
    );
    s.row(
        gettext(locale, "Confirm before starting call").into_owned(),
        gettext(
            locale,
            "Shows a confirmation prompt before placing a voice or video call.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.confirm_before_call,
                |g, v| g.confirm_before_call = v,
            );
        },
    );

    // #15 Modelos de respostas rápidas (/atalho)
    s.block(
        vec![
            Text::from(gettext(locale, "Quick replies").into_owned()),
            Text::from("atalhos templates /pix"),
        ],
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Quick reply templates (/shortcut)"),
                theme::medium(13.5),
                palette.text,
            );
            theme::text(
                ui,
                gettext(app.locale, "Type the shortcut followed by a space or send it directly in chat to expand automatically."),
                theme::regular(12.0),
                palette.secondary,
            );
            ui.add_space(4.0);
            let mut remove_idx = None;
            for (idx, qr) in app.settings.gb.quick_replies.iter().enumerate() {
                ui.horizontal(|ui| {
                    theme::text(ui, &qr.shortcut, theme::semibold(12.5), palette.accent);
                    theme::text(ui, "->", theme::regular(12.0), palette.dim);
                    theme::text(ui, &qr.text, theme::regular(12.5), palette.text);
                    if ui.small_button(gettext(app.locale, "Remove")).clicked() {
                        remove_idx = Some(idx);
                    }
                });
            }
            if let Some(idx) = remove_idx {
                app.settings.gb.quick_replies.remove(idx);
                app.actions.push(Action::GbSyncSettings);
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_qr_shortcut)
                        .hint_text("/pix")
                        .desired_width(90.0)
                        .font(theme::regular(12.5))
                        .text_color(palette.text),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_qr_text)
                        .hint_text(gettext(app.locale, "Quick reply text…").as_ref())
                        .desired_width(250.0)
                        .font(theme::regular(12.5))
                        .text_color(palette.text),
                );
                if theme::soft_button(ui, &palette, Some(Icon::Plus), &gettext(app.locale, "Add"), false).clicked()
                {
                    let mut sc = app.gb.draft_qr_shortcut.trim().to_owned();
                    let txt = app.gb.draft_qr_text.trim().to_owned();
                    if !sc.is_empty() && !txt.is_empty() {
                        if !sc.starts_with('/') {
                            sc.insert(0, '/');
                        }
                        app.settings
                            .gb
                            .quick_replies
                            .push(QuickReply { shortcut: sc, text: txt });
                        app.gb.draft_qr_shortcut.clear();
                        app.gb.draft_qr_text.clear();
                        app.actions.push(Action::GbSyncSettings);
                    }
                }
            });
            ui.add_space(8.0);
        },
    );

    // #12 Resposta automática por palavra-chave ou horário
    s.row(
        gettext(locale, "Keyword or schedule auto-reply").into_owned(),
        gettext(locale, "Automatically replies to incoming messages matching the rules below (5-minute cooldown per chat).").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.auto_reply_enabled,
                |g, v| g.auto_reply_enabled = v,
            );
        },
    );
    s.block(
        vec![
            Text::from(gettext(locale, "Auto-reply rules").into_owned()),
            Text::from("auto reply schedule keyword"),
        ],
        move |ui, app| {
            let mut remove_id = None;
            let mut changed = false;
            for rule in &mut app.settings.gb.auto_reply_rules {
                ui.horizontal_wrapped(|ui| {
                    if ui.checkbox(&mut rule.enabled, "").changed() {
                        changed = true;
                    }
                    let kw = if rule.keyword.trim().is_empty() {
                        gettext(app.locale, "(any text)").into_owned()
                    } else {
                        format!("\"{}\"", rule.keyword)
                    };
                    let grp = if rule.allow_groups {
                        gettext(app.locale, "groups+private")
                    } else {
                        gettext(app.locale, "private")
                    };
                    theme::text(
                        ui,
                        format!(
                            "{kw} [{:02}h-{:02}h, {grp}] -> {}",
                            rule.start_hour, rule.end_hour, rule.reply
                        ),
                        theme::regular(12.5),
                        palette.text,
                    );
                    if ui.small_button(gettext(app.locale, "Remove")).clicked() {
                        remove_id = Some(rule.id);
                    }
                });
            }
            if let Some(id) = remove_id {
                app.settings.gb.auto_reply_rules.retain(|r| r.id != id);
                changed = true;
            }
            if changed {
                app.actions.push(Action::GbSyncSettings);
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_ar_keyword)
                        .hint_text(gettext(app.locale, "Keyword (empty = all)").as_ref())
                        .desired_width(145.0)
                        .font(theme::regular(12.5))
                        .text_color(palette.text),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.gb.draft_ar_reply)
                        .hint_text(gettext(app.locale, "Auto-reply text…").as_ref())
                        .desired_width(195.0)
                        .font(theme::regular(12.5))
                        .text_color(palette.text),
                );
            });
            ui.horizontal_wrapped(|ui| {
                theme::text(
                    ui,
                    gettext(app.locale, "Hours:"),
                    theme::regular(12.0),
                    palette.secondary,
                );
                ui.add(
                    egui::DragValue::new(&mut app.gb.draft_ar_start_hour)
                        .range(0..=23)
                        .suffix("h"),
                );
                theme::text(
                    ui,
                    gettext(app.locale, "to"),
                    theme::regular(12.0),
                    palette.secondary,
                );
                ui.add(
                    egui::DragValue::new(&mut app.gb.draft_ar_end_hour)
                        .range(1..=24)
                        .suffix("h"),
                );
                ui.checkbox(
                    &mut app.gb.draft_ar_groups,
                    gettext(app.locale, "Include groups").as_ref(),
                );
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Plus),
                    &gettext(app.locale, "Add rule"),
                    false,
                )
                .clicked()
                {
                    let reply = app.gb.draft_ar_reply.trim().to_owned();
                    if !reply.is_empty() {
                        let id = app.settings.gb.next_id();
                        app.settings.gb.auto_reply_rules.push(AutoReplyRule {
                            id,
                            enabled: true,
                            keyword: app.gb.draft_ar_keyword.trim().to_owned(),
                            reply,
                            start_hour: app.gb.draft_ar_start_hour,
                            end_hour: app.gb.draft_ar_end_hour,
                            allow_groups: app.gb.draft_ar_groups,
                        });
                        app.gb.draft_ar_keyword.clear();
                        app.gb.draft_ar_reply.clear();
                        app.actions.push(Action::GbSyncSettings);
                    }
                }
            });
            ui.add_space(8.0);
        },
    );

    // #11 Agendamento de mensagens + #20 Lembretes ativos
    s.block(
        vec![
            Text::from(gettext(locale, "Scheduled messages").into_owned()),
            Text::from(gettext(locale, "Scheduled reminders").into_owned()),
        ],
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Scheduled messages"),
                theme::medium(13.5),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    app.locale,
                    "WhatsApp Cloud scheduled messages sync with your phone and deliver even when this PC is offline. Local messages send while WhatZap Desktop is running.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
            let native_items = app.native_scheduled.clone();
            let account_id = &app.account().id;
            let account_count = app.accounts.len();
            let scheduled: Vec<crate::gb::ScheduledMessage> = app
                .settings
                .gb
                .scheduled_messages
                .iter()
                .filter(|item| {
                    crate::gb::belongs_to_account(
                        item.account_id.as_ref(),
                        account_id,
                        account_count,
                    )
                })
                .cloned()
                .collect();
            if native_items.is_empty() && scheduled.is_empty() {
                theme::text(
                    ui,
                    gettext(app.locale, "No scheduled messages."),
                    theme::regular(12.0),
                    palette.dim,
                );
            } else {
                for item in &native_items {
                    let chat_label = app
                        .chat(&item.chat)
                        .map(|c| app.chat_title(c))
                        .unwrap_or_else(|| app.display_name(&item.chat));
                    ui.horizontal_wrapped(|ui| {
                        egui::Frame::new()
                            .fill(palette.accent.gamma_multiply(0.16))
                            .corner_radius(CornerRadius::same(99))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                theme::text(
                                    ui,
                                    gettext(app.locale, "Synced"),
                                    theme::semibold(10.5),
                                    palette.accent,
                                );
                            });
                        theme::text(
                            ui,
                            format!(
                                "{} • {} • {}",
                                crate::gb::format_local_short(item.scheduled_at),
                                chat_label,
                                item.preview
                            ),
                            theme::regular(12.5),
                            palette.text,
                        );
                        if ui.small_button(gettext(app.locale, "Cancel")).clicked() {
                            app.actions.push(Action::UnscheduleNativeMessage {
                                chat: item.chat.clone(),
                                message_id: item.message_id.clone(),
                                reveal_key_id: item.reveal_key_id.clone(),
                            });
                        }
                    });
                }
                let mut cancel_id = None;
                for item in &scheduled {
                    ui.horizontal_wrapped(|ui| {
                        egui::Frame::new()
                            .fill(palette.surface_active)
                            .corner_radius(CornerRadius::same(99))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                theme::text(
                                    ui,
                                    gettext(app.locale, "Local"),
                                    theme::semibold(10.5),
                                    palette.secondary,
                                );
                            });
                        theme::text(
                            ui,
                            format!(
                                "{} • {} • {}",
                                crate::gb::format_local_short(item.send_at),
                                item.chat_label,
                                item.text
                            ),
                            theme::regular(12.5),
                            palette.text,
                        );
                        if ui.small_button(gettext(app.locale, "Cancel")).clicked() {
                            cancel_id = Some(item.id);
                        }
                    });
                }
                if let Some(id) = cancel_id {
                    app.settings.gb.scheduled_messages.retain(|m| m.id != id);
                    app.actions.push(Action::GbSyncSettings);
                }
            }
            if let Some(open) = app.open_chat.clone()
                && theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Clock),
                    &gettext(app.locale, "Schedule in open chat…"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::OpenScheduleDialog {
                    chat: open,
                    text: app.composer.clone(),
                    attachment: None,
                });
            }

            ui.add_space(6.0);
            theme::text(
                ui,
                gettext(app.locale, "Message reminders"),
                theme::medium(13.5),
                palette.text,
            );
            theme::text(
                ui,
                gettext(app.locale, "Right-click any message to create a reminder (15 min, 1 hour, or tomorrow)."),
                theme::regular(12.0),
                palette.secondary,
            );
            let account_id = &app.account().id;
            let account_count = app.accounts.len();
            let reminders: Vec<crate::gb::MessageReminder> = app
                .settings
                .gb
                .reminders
                .iter()
                .filter(|rem| {
                    crate::gb::belongs_to_account(
                        rem.account_id.as_ref(),
                        account_id,
                        account_count,
                    )
                })
                .cloned()
                .collect();
            if reminders.is_empty() {
                theme::text(ui, gettext(app.locale, "No pending reminders."), theme::regular(12.0), palette.dim);
            } else {
                let mut cancel_rem = None;
                for rem in &reminders {
                    ui.horizontal(|ui| {
                        theme::text(
                            ui,
                            format!(
                                "{} • {}: {}",
                                crate::gb::format_local_short(rem.remind_at),
                                rem.chat_label,
                                rem.preview
                            ),
                            theme::regular(12.5),
                            palette.text,
                        );
                        if ui.small_button(gettext(app.locale, "Remove")).clicked() {
                            cancel_rem = Some(rem.id);
                        }
                    });
                }
                if let Some(id) = cancel_rem {
                    app.settings.gb.reminders.retain(|r| r.id != id);
                    app.actions.push(Action::GbSyncSettings);
                }
            }
            ui.add_space(8.0);
        },
    );

    // #20 Forward without "Forwarded" tag
    s.row(
        translated(locale, "Forward without tag"),
        translated(
            locale,
            "Strips the \"Forwarded\" label by default when forwarding messages (also toggleable per forward).",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.strip_forward_tag,
                |g, v| g.strip_forward_tag = v,
            );
        },
    );

    // #20b Forward audio as recorded voice note
    s.row(
        translated(locale, "Forward audio as recorded voice note"),
        translated(
            locale,
            "Re-encodes forwarded audio files as freshly recorded voice notes by default.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.forward_audio_as_voice,
                |g, v| g.forward_audio_as_voice = v,
            );
        },
    );

    // #26 Integrated browser
    s.row(
        translated(locale, "Integrated browser"),
        translated(
            locale,
            "Opens HTTP/HTTPS message links inside WhatZap Desktop's built-in reader instead of your external web browser.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.integrated_browser,
                |g, v| g.integrated_browser = v,
            );
        },
    );

    // #25 Selective message cleanup
    s.row(
        translated(locale, "Selective message cleanup"),
        translated(
            locale,
            "Preview and delete archived messages and cached media by chat, media type, or age.",
        ),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Eraser),
                &gettext(app.locale, "Open cleanup…"),
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::ShowDialog(Dialog::GbSelectiveCleanup));
            }
        },
    );

    // #75 Local backup & restore
    s.row(
        translated(locale, "Local backup & restore"),
        translated(
            locale,
            "Export or restore an encrypted .zfbackup archive of your settings, GB rules, chat history, stickers, and media.",
        ),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Archive),
                &gettext(app.locale, "Backup & restore…"),
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::ShowDialog(Dialog::GbBackupRestore));
            }
        },
    );

    // #76 Device history transfer
    s.row(
        translated(locale, "Device history transfer"),
        translated(
            locale,
            "Export or merge an encrypted .zftransfer bundle between devices without copying session keys.",
        ),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Smartphone),
                &gettext(app.locale, "Transfer history…"),
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::ShowDialog(Dialog::GbHistoryTransfer));
            }
        },
    );

    s
}

/// 21..25: Mídia, áudio e status.
fn media_status_section(app: &App) -> Section {
    let locale = app.locale;
    let palette = app.palette;
    let mut s = Section::with_tab(
        crate::model::SettingsTab::StorageFiles,
        Text::from(gettext(locale, "Media, downloads & status").into_owned()),
    );

    // #21 Visualizador + download de status com um clique
    let status_count = app.gb.statuses.len();
    s.row(
        gettext(locale, "Captured statuses (download & anonymous mode)").into_owned(),
        gettext(locale, "{count} status(es) saved locally. View anonymously and download photos/videos in one click.").replace("{count}", &status_count.to_string()),
        move |ui, app| {
            if theme::soft_button(ui, &palette, Some(Icon::Eye), &gettext(app.locale, "Open statuses…"), false).clicked() {
                app.actions.push(Action::ShowDialog(Dialog::GbStatuses));
            }
        },
    );

    // #22 Download em massa de mídias de uma conversa
    s.row(
        gettext(locale, "Bulk chat media download").into_owned(),
        gettext(locale, "Downloads and exports all media from the currently open chat to your Downloads folder.").into_owned(),
        move |ui, app| {
            let enabled = app.open_chat.is_some();
            ui.add_enabled_ui(enabled, |ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Download),
                    &gettext(app.locale, "Download chat media"),
                    false,
                )
                .clicked()
                    && let Some(chat) = app.open_chat.clone()
                {
                    app.actions.push(Action::GbDownloadAllChatMedia(chat));
                }
            });
        },
    );

    // #23 Velocidade de áudio personalizada (1x, 1.25x, 1.5x, 1.75x, 2x, 2.5x)
    s.row(
        gettext(locale, "Default voice playback speed").into_owned(),
        gettext(locale, "Choose the default speed (1x to 2.5x).").into_owned(),
        move |ui, app| {
            let current = app.settings.voice_speed;
            egui::ComboBox::from_id_salt("gb-voice-speed")
                .selected_text(crate::audio::speed_label(current))
                .width(100.0)
                .show_ui(ui, |ui| {
                    for speed in crate::audio::SPEEDS {
                        let label = crate::audio::speed_label(speed);
                        if ui
                            .selectable_label((current - speed).abs() < 0.01, label)
                            .clicked()
                        {
                            app.actions.push(Action::SetVoiceSpeed(speed));
                        }
                    }
                });
        },
    );
    s.row(
        gettext(locale, "Cycle all speeds on voice button").into_owned(),
        gettext(
            locale,
            "Clicking the speed button (1x) cycles through 1x, 1.25x, 1.5x, 1.75x, 2x, and 2.5x.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.cycle_all_voice_speeds,
                |g, v| g.cycle_all_voice_speeds = v,
            );
        },
    );

    // #24 Download de figurinhas (informativo + disponível no menu de cada figurinha)
    s.row(
        gettext(locale, "Save stickers as PNG / WebP").into_owned(),
        gettext(
            locale,
            "Available in any sticker's context menu in chat (Save sticker PNG or WebP).",
        )
        .into_owned(),
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Active in chat"),
                theme::medium(12.5),
                palette.accent,
            );
        },
    );

    // #25 Enviar imagens sempre em qualidade máxima (HD)
    s.row(
        translated(locale, "High quality (JPEG 98) when converting images"),
        translated(
            locale,
            "Uses JPEG quality 98 when converting PNG/WebP and pasted images; original JPEGs are sent without recompression.",
        ),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.send_images_hd,
                |g, v| g.send_images_hd = v,
            );
        },
    );

    // #22 Voice changer preset
    s.row(
        translated(locale, "Voice changer preset"),
        translated(
            locale,
            "Default voice effect applied to outgoing voice notes (also selectable in the voice confirmation dialog).",
        ),
        move |ui, app| {
            let current = app.settings.gb.voice_changer;
            let locale = app.locale;
            egui::ComboBox::from_id_salt("gb-voice-changer")
                .selected_text(crate::i18n::localized(locale, current.label()))
                .width(150.0)
                .show_ui(ui, |ui| {
                    for &effect in VoiceEffect::all() {
                        if ui
                            .selectable_label(current == effect, crate::i18n::localized(locale, effect.label()))
                            .clicked()
                        {
                            app.actions.push(Action::GbSetVoiceEffect(effect));
                        }
                    }
                });
        },
    );

    // #36 Large videos send mode & inline size ceiling
    s.row(
        translated(locale, "Large videos send mode"),
        translated(
            locale,
            "Choose how WhatZap Desktop sends videos larger than the inline limit or in non-MP4 formats.",
        ),
        move |ui, app| {
            let current = app.settings.gb.video_send_mode;
            let locale = app.locale;
            egui::ComboBox::from_id_salt("gb-video-send-mode")
                .selected_text(crate::i18n::localized(locale, current.label()))
                .width(210.0)
                .show_ui(ui, |ui| {
                    for mode in VideoSendMode::ALL {
                        if ui
                            .selectable_label(current == mode, crate::i18n::localized(locale, mode.label()))
                            .clicked()
                            && current != mode
                        {
                            app.settings.gb.video_send_mode = mode;
                            app.actions.push(Action::GbSyncSettings);
                        }
                    }
                });
        },
    );
    s.row(
        translated(locale, "Max inline video size (MB)"),
        translated(
            locale,
            "Videos above this limit are compressed or sent as a lossless document (16 to 100 MB).",
        ),
        move |ui, app| {
            let resp = ui.add(
                egui::Slider::new(&mut app.settings.gb.max_inline_video_mb, 16..=100).suffix(" MB"),
            );
            if resp.changed() {
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );

    // #37 Large files streaming
    s.row(
        translated(locale, "Large file streaming"),
        translated(
            locale,
            "Documents and media up to 2 GB are encrypted, uploaded, and downloaded directly from disk without loading the full file into RAM.",
        ),
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Up to 2 GB"),
                theme::medium(12.5),
                palette.accent,
            );
        },
    );

    // #38 Batch photos / attachments limit
    s.row(
        translated(locale, "Batch attachments limit"),
        translated(
            locale,
            "Maximum number of photos or files that can be staged and sent in a single batch (10 to 90).",
        ),
        move |ui, app| {
            let mut limit = app.settings.gb.max_batch_attachments.clamp(10, 90);
            let resp = ui.add(egui::Slider::new(&mut limit, 10..=90));
            if resp.changed() {
                app.settings.gb.max_batch_attachments = limit;
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );

    // #41 Per-chat media visibility summary
    let hidden_media_chats = app
        .settings
        .gb
        .media_visibility_count_for_account(&app.account().id);
    s.row(
        translated(locale, "Per-chat media visibility"),
        gettext(
            locale,
            "{count} chat(s) with custom media privacy rules (hide inline media, keep in private cache, or skip bulk export). Configure inside any chat's info panel.",
        )
        .replace("{count}", &hidden_media_chats.to_string()),
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Per chat"),
                theme::medium(12.5),
                palette.secondary,
            );
        },
    );

    // #42 Advanced download manager
    let active_dl_count = app.gb.active_downloads.len();
    let dl_state_lbl = if app.settings.gb.download_rules.paused {
        gettext(locale, "Paused")
    } else {
        gettext(locale, "Active")
    };
    s.row(
        translated(locale, "Advanced download manager"),
        gettext(
            locale,
            "{state} • {count} active/queued download(s) • Auto-download ceiling: {mb} MB.",
        )
        .replace("{state}", &dl_state_lbl)
        .replace("{count}", &active_dl_count.to_string())
        .replace(
            "{mb}",
            &app.settings.gb.download_rules.max_auto_mb.to_string(),
        ),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Download),
                &gettext(app.locale, "Download manager…"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::ShowDialog(Dialog::GbDownloads));
            }
        },
    );

    // #31 Status HD quality
    s.row(
        translated(locale, "Publish statuses in HD quality"),
        translated(
            locale,
            "Uploads status photos and videos at higher resolution and bitrate by default.",
        ),
        |ui, app| {
            let mut on = app.settings.gb.status_hd_quality;
            let resp = widgets::switch(ui, &app.palette, &mut on);
            theme::reveal_focus(&resp);
            if resp.changed() {
                app.settings.gb.status_hd_quality = on;
                app.gb.status_publish_hd = on;
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );

    // #30 Status long video split segment length
    s.row(
        translated(locale, "Long status video clip length"),
        translated(
            locale,
            "Automatically splits longer status videos into consecutive 30s or 60s parts.",
        ),
        move |ui, app| {
            let current = if app.settings.gb.status_video_segment_secs >= 60 {
                60
            } else {
                30
            };
            ui.horizontal(|ui| {
                for secs in [30u32, 60u32] {
                    let label = format!("{secs}s");
                    if theme::soft_button(ui, &palette, None, &label, current == secs).clicked() {
                        app.settings.gb.status_video_segment_secs = secs;
                        app.gb.status_publish_seg_secs = secs;
                        app.actions.push(Action::GbSyncSettings);
                    }
                }
            });
        },
    );

    // #32 New status notifications
    let watched_status_count = app.settings.gb.notify_status_contacts.len();
    let watched_desc = if watched_status_count == 0 {
        gettext(
            locale,
            "Notify when any contact publishes a new Status update (use the bell icon in Statuses to watch specific contacts).",
        )
        .into_owned()
    } else {
        gettext(
            locale,
            "Notify when watched contacts publish a new Status update ({count} contact(s) watched).",
        )
        .replace("{count}", &watched_status_count.to_string())
    };
    s.row(
        translated(locale, "New status notifications"),
        watched_desc,
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.notify_new_status,
                |g, v| g.notify_new_status = v,
            );
        },
    );

    s
}

/// 26..30: Interface e organização.
fn interface_section(app: &App) -> Section {
    let locale = app.locale;
    let palette = app.palette;
    let mut s = Section::with_tab(
        crate::model::SettingsTab::PlusTools,
        Text::from(gettext(locale, "Interface & organization").into_owned()),
    );

    // #26 Abas separadas no topo (Conversas, Não lidas, Grupos, Favoritos)
    s.row(
        gettext(locale, "Separate top tabs (GB style)").into_owned(),
        gettext(
            locale,
            "Shows a tab bar with unread counters for Chats, Unread, Groups, and Favorites.",
        )
        .into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.classic_chat_tabs,
                |g, v| g.classic_chat_tabs = v,
            );
        },
    );

    // #27 Fixar mais de 3 conversas no topo
    let local_pins = app.settings.gb.local_pinned_chats.len();
    s.row(
        gettext(locale, "Pin more than 3 chats to top").into_owned(),
        gettext(
            locale,
            "Pins extra chats locally beyond WhatsApp's 3-pin limit ({count} pinned locally).",
        )
        .replace("{count}", &local_pins.to_string()),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.unlimited_local_pins,
                |g, v| g.unlimited_local_pins = v,
            );
        },
    );

    // #28 Notificação personalizada por contato (som + alerta de online)
    s.block(
        vec![
            Text::from(gettext(locale, "Contact online alerts").into_owned()),
            Text::from("custom notification contact online"),
        ],
        move |ui, app| {
            theme::text(
                ui,
                gettext(app.locale, "Contact online alerts"),
                theme::medium(13.5),
                palette.text,
            );
            theme::text(
                ui,
                gettext(app.locale, "Sends a native notification when a watched contact comes online (also configurable from the chat menu or contact info)."),
                theme::regular(12.0),
                palette.secondary,
            );
            if app.settings.gb.notify_online_contacts.is_empty() {
                theme::text(
                    ui,
                    gettext(app.locale, "No watched contacts yet."),
                    theme::regular(12.0),
                    palette.dim,
                );
            } else {
                let mut remove_jid = None;
                for jid in &app.settings.gb.notify_online_contacts {
                    let name = app.display_name(jid);
                    ui.horizontal(|ui| {
                        theme::text(ui, &name, theme::regular(12.5), palette.text);
                        if ui.small_button(gettext(app.locale, "Remove")).clicked() {
                            remove_jid = Some(jid.clone());
                        }
                    });
                }
                if let Some(jid) = remove_jid {
                    app.actions.push(Action::GbToggleWatchOnline(jid));
                }
            }
            if let Some(open) = app.open_chat.clone() {
                let watched = app.settings.gb.is_watching_online(&open);
                let label = if watched {
                    gettext(app.locale, "Stop watching open chat")
                } else {
                    gettext(app.locale, "Watch open chat online")
                };
                if theme::soft_button(ui, &palette, Some(Icon::Bell), &label, watched).clicked() {
                    app.actions.push(Action::GbToggleWatchOnline(open));
                }
            }
            ui.add_space(8.0);
        },
    );

    // #29 Personalização de fontes, tamanho do texto e arredondamento das bolhas
    s.row(
        gettext(locale, "Bubble corner radius").into_owned(),
        gettext(
            locale,
            "Adjust bubble corner rounding (0 = theme default, up to 24 px).",
        )
        .into_owned(),
        move |ui, app| {
            let resp = ui.add(
                egui::Slider::new(&mut app.settings.gb.bubble_corner_radius, 0.0..=24.0)
                    .step_by(1.0)
                    .suffix(" px"),
            );
            if resp.changed() {
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );
    s.row(
        gettext(locale, "Message text size").into_owned(),
        gettext(
            locale,
            "Dedicated scale for text inside message bubbles (80% to 150%).",
        )
        .into_owned(),
        move |ui, app| {
            let mut pct = (app.settings.gb.message_font_scale * 100.0).round();
            let resp = ui.add(
                egui::Slider::new(&mut pct, 80.0..=150.0)
                    .step_by(5.0)
                    .suffix("%"),
            );
            if resp.changed() {
                app.settings.gb.message_font_scale = (pct / 100.0).clamp(0.8, 1.5);
                app.actions.push(Action::GbSyncSettings);
            }
        },
    );
    s.row(
        gettext(locale, "Use monospace font in messages").into_owned(),
        gettext(locale, "Applies monospace typography to message bodies.").into_owned(),
        |ui, app| {
            gb_switch(
                ui,
                app,
                |g| g.monospace_messages,
                |g, v| g.monospace_messages = v,
            );
        },
    );

    // #30 Papel de parede diferente por conversa
    let wp_count = app
        .settings
        .gb
        .chat_wallpapers_count_for_account(&app.account().id);
    s.row(
        gettext(locale, "Per-chat wallpaper").into_owned(),
        gettext(locale, "{count} chat(s) with a custom wallpaper. Also accessible from the \"More\" menu at the top of each chat.").replace("{count}", &wp_count.to_string()),
        move |ui, app| {
            let enabled = app.open_chat.is_some();
            ui.add_enabled_ui(enabled, |ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Image),
                    &gettext(app.locale, "Customize open chat…"),
                    false,
                )
                .clicked()
                    && let Some(chat) = app.open_chat.clone()
                {
                    app.actions
                        .push(Action::ShowDialog(Dialog::GbChatWallpaper(chat)));
                }
            });
        },
    );

    // #47 Emoji style switcher + live preview + custom folder + cache clear
    s.row(
        translated(locale, "Emoji style"),
        translated(
            locale,
            "Choose the emoji pack rendered across chats, sidebar, and pickers at runtime.",
        ),
        move |ui, app| {
            let current = app.settings.gb.emoji_style;
            let locale = app.locale;
            egui::ComboBox::from_id_salt("gb-emoji-style")
                .selected_text(crate::i18n::localized(locale, current.label()))
                .width(175.0)
                .show_ui(ui, |ui| {
                    for &style in EmojiStyle::all() {
                        if ui
                            .selectable_label(
                                current == style,
                                crate::i18n::localized(locale, style.label()),
                            )
                            .clicked()
                            && current != style
                        {
                            app.actions.push(Action::GbSetEmojiStyle(style));
                        }
                    }
                });
        },
    );
    s.block(
        vec![
            translated(locale, "Emoji style"),
            translated(locale, "Emoji preview"),
            translated(locale, "Custom emoji folder"),
            translated(locale, "Clear emoji cache"),
        ],
        move |ui, app| {
            const PREVIEW_EMOJIS: [&str; 8] = ["😀", "😂", "❤️", "🔥", "👍🏽", "🇧🇷", "🎉", "🚀"];
            let locale = app.locale;
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        theme::text(
                            ui,
                            gettext(locale, "Preview:"),
                            theme::medium(12.5),
                            palette.secondary,
                        );
                        for cluster in PREVIEW_EMOJIS {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                            if ui.is_rect_visible(rect) {
                                crate::emoji::paint_cluster(ui, cluster, rect);
                            }
                        }
                    });
                });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Smile),
                    &gettext(locale, "Choose custom emoji folder…"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::GbPickEmojiDir);
                }
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Trash),
                    &gettext(locale, "Clear emoji cache"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::GbClearEmojiCache);
                }
            });
            if let Some(dir) = &app.settings.gb.emoji_custom_dir {
                theme::text(
                    ui,
                    gettext(locale, "Custom emoji folder: {path}")
                        .replace("{path}", &dir.display().to_string()),
                    theme::regular(11.5),
                    palette.secondary,
                );
            }
            ui.add_space(8.0);
        },
    );

    s
}

/// Renders fired reminder banners at the top of the conversation area (#20).
pub fn reminder_banner(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let account_id = &app.account().id;
    let account_count = app.accounts.len();
    let list: Vec<crate::gb::MessageReminder> = app
        .gb
        .active_reminders
        .iter()
        .filter(|rem| {
            crate::gb::belongs_to_account(rem.account_id.as_ref(), account_id, account_count)
        })
        .cloned()
        .collect();
    if list.is_empty() {
        return;
    }
    let palette = app.palette;
    for rem in list {
        Frame::new()
            .fill(palette.surface_active)
            .stroke(Stroke::new(1.0, palette.accent))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    theme::icon(ui, Icon::Bell, 15.0, palette.accent);
                    theme::text(
                        ui,
                        gettext(locale, "Reminder ({name}): {preview}")
                            .replace("{name}", &rem.chat_label)
                            .replace("{preview}", &rem.preview),
                        theme::medium(13.0),
                        palette.text,
                    );
                    if theme::soft_button(
                        ui,
                        &palette,
                        None,
                        &gettext(app.locale, "Go to message"),
                        true,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::OpenMessage {
                            chat: rem.chat.clone(),
                            message: rem.message_id.clone(),
                        });
                        app.actions.push(Action::GbDismissReminder(rem.id));
                    }
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::X),
                        &gettext(app.locale, "Dismiss"),
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::GbDismissReminder(rem.id));
                    }
                });
            });
    }
}

/// Preferred width for GB modal dialogs.
pub fn dialog_width(dialog: &Dialog, viewport_width: f32) -> Option<f32> {
    let max_fit = (viewport_width - 48.0).max(300.0);
    match dialog {
        Dialog::GbStatuses => Some(580.0_f32.min(max_fit)),
        Dialog::GbBroadcast => Some(480.0_f32.min(max_fit)),
        Dialog::GbScheduleMessage(_) => Some(420.0_f32.min(max_fit)),
        Dialog::GbConfirmSticker | Dialog::GbConfirmCall { .. } => Some(380.0_f32.min(max_fit)),
        Dialog::GbConfirmVoice => Some(420.0_f32.min(max_fit)),
        Dialog::GbSelectText(_) | Dialog::GbChatWallpaper(_) => Some(460.0_f32.min(max_fit)),
        Dialog::GbBrowser => Some((viewport_width * 0.78).clamp(520.0, 920.0).min(max_fit)),
        Dialog::GbChatPrivacy(_) => Some(460.0_f32.min(max_fit)),
        Dialog::GbCallBlocker => Some(520.0_f32.min(max_fit)),
        Dialog::GbSelectiveCleanup => Some(520.0_f32.min(max_fit)),
        Dialog::GbBackupRestore | Dialog::GbHistoryTransfer => Some(500.0_f32.min(max_fit)),
        Dialog::GbDownloads => Some(540.0_f32.min(max_fit)),
        Dialog::GbConfirmFfmpegDownload => Some(480.0_f32.min(max_fit)),
        _ => None,
    }
}

/// Renders GB dialogs inside `dialogs::show`. Returns `true` if `dialog` was handled.
pub fn show_dialog(app: &mut App, ui: &mut egui::Ui, dialog: &Dialog) -> bool {
    let locale = app.locale;
    let palette = app.palette;
    match dialog {
        Dialog::GbStatuses => {
            show_statuses_dialog(app, ui);
            true
        }
        Dialog::GbBroadcast => {
            show_broadcast_dialog(app, ui);
            true
        }
        Dialog::GbScheduleMessage(chat) => {
            show_schedule_dialog(app, ui, chat);
            true
        }
        Dialog::GbConfirmSticker => {
            theme::text(
                ui,
                gettext(app.locale, "Send sticker?"),
                theme::semibold(16.0),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    app.locale,
                    "Sticker send confirmation is enabled in GB settings.",
                ),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Send"), true).clicked() {
                    app.actions.push(Action::GbSendConfirmedSticker);
                }
                if theme::soft_button(ui, &palette, None, &gettext(app.locale, "Cancel"), false)
                    .clicked()
                {
                    app.gb.pending_sticker_confirm = None;
                    app.dialog = None;
                }
            });
            true
        }
        Dialog::GbConfirmFfmpegDownload => {
            theme::text(
                ui,
                gettext(locale, "FFmpeg not found on this PC"),
                theme::semibold(16.0),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    locale,
                    "This feature requires FFmpeg (with libwebp and libopus), and no compatible copy was found in PATH, ZAPFAST_FFMPEG, or beside the app.",
                ),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(6.0);
            if let Some(build) = crate::ffmpeg::pinned_build() {
                egui::Frame::new()
                    .fill(palette.surface)
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            format!("Source: {}", build.source_label),
                            theme::medium(12.0),
                            palette.text,
                        );
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("SHA-256: {}", build.sha256))
                                    .font(theme::regular(11.0))
                                    .color(palette.secondary),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let busy = crate::ffmpeg::download_in_progress();
                    if !busy
                        && theme::pill_button(
                            ui,
                            &palette,
                            &gettext(locale, "Download & Verify"),
                            true,
                        )
                        .clicked()
                    {
                        app.actions.push(Action::GbConfirmFfmpegDownload);
                    }
                    if theme::soft_button(ui, &palette, None, &gettext(locale, "Cancel"), false)
                        .clicked()
                    {
                        app.actions.push(Action::CloseDialog);
                    }
                });
            } else {
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "No pinned FFmpeg build exists for this platform. Please install ffmpeg manually and ensure it is on PATH.",
                    ),
                    theme::regular(13.0),
                    palette.danger,
                );
                ui.add_space(6.0);
                if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false)
                    .clicked()
                {
                    app.actions.push(Action::CloseDialog);
                }
            }
            true
        }
        Dialog::GbConfirmVoice => {
            theme::text(
                ui,
                gettext(locale, "Send voice note?"),
                theme::semibold(16.0),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    locale,
                    "Voice note send confirmation is enabled in GB settings.",
                ),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(4.0);
            let current_effect = app.settings.gb.voice_changer;
            let preview_busy = app.gb.voice_preview_busy;
            ui.horizontal_wrapped(|ui| {
                theme::text(
                    ui,
                    gettext(locale, "Voice effect:"),
                    theme::medium(12.5),
                    palette.secondary,
                );
                egui::ComboBox::from_id_salt("gb-confirm-voice-effect")
                    .selected_text(crate::i18n::localized(locale, current_effect.label()))
                    .width(145.0)
                    .show_ui(ui, |ui| {
                        for &effect in VoiceEffect::all() {
                            if ui
                                .selectable_label(
                                    current_effect == effect,
                                    crate::i18n::localized(locale, effect.label()),
                                )
                                .clicked()
                            {
                                app.actions.push(Action::GbSetVoiceEffect(effect));
                            }
                        }
                    });
                ui.add_enabled_ui(!preview_busy, |ui| {
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::Play),
                        &gettext(locale, "Preview voice"),
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::GbPreviewVoiceEffect);
                    }
                });
                if preview_busy {
                    theme::spinner(ui, 15.0, palette.accent);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::pill_button(ui, &palette, &gettext(locale, "Send voice note"), true)
                    .clicked()
                {
                    app.actions.push(Action::GbSendConfirmedVoice);
                }
                if theme::soft_button(ui, &palette, None, &gettext(locale, "Discard"), false)
                    .clicked()
                {
                    app.gb.pending_voice_confirm = None;
                    app.gb.voice_preview_samples = None;
                    app.dialog = None;
                }
            });
            true
        }
        Dialog::GbConfirmCall { chat, video } => {
            let kind_video = *video;
            let name = app.display_name(chat);
            theme::text(
                ui,
                if kind_video {
                    gettext(locale, "Start video call?")
                } else {
                    gettext(locale, "Start voice call?")
                },
                theme::semibold(16.0),
                palette.text,
            );
            theme::text(
                ui,
                gettext(locale, "Do you really want to call {name}?").replace("{name}", &name),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Call"), true).clicked() {
                    app.actions.push(Action::GbStartConfirmedCall {
                        chat: chat.clone(),
                        video: *video,
                    });
                }
                if theme::soft_button(ui, &palette, None, &gettext(app.locale, "Cancel"), false)
                    .clicked()
                {
                    app.dialog = None;
                }
            });
            true
        }
        Dialog::GbSelectText(text) => {
            theme::text(
                ui,
                gettext(app.locale, "Copy message excerpt"),
                theme::semibold(16.0),
                palette.text,
            );
            theme::text(
                ui,
                gettext(
                    app.locale,
                    "Select the exact part you want and copy with Ctrl+C.",
                ),
                theme::regular(12.5),
                palette.secondary,
            );
            let mut copy = text.clone();
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut copy)
                            .desired_width(f32::INFINITY)
                            .desired_rows(6)
                            .font(theme::regular(13.5))
                            .text_color(palette.text),
                    );
                });
            ui.horizontal(|ui| {
                if theme::pill_button(ui, &palette, &gettext(app.locale, "Copy all"), true)
                    .clicked()
                {
                    app.actions.push(Action::CopyText(text.clone()));
                    app.dialog = None;
                }
                if theme::soft_button(ui, &palette, None, &gettext(app.locale, "Close"), false)
                    .clicked()
                {
                    app.dialog = None;
                }
            });
            true
        }
        Dialog::GbChatWallpaper(chat) => {
            show_chat_wallpaper_dialog(app, ui, chat);
            true
        }
        Dialog::GbBrowser => {
            if let Some(browser_action) =
                super::browser::show_browser(&mut app.gb.browser, &palette, locale, ui)
            {
                match browser_action {
                    super::browser::BrowserUiAction::OpenExternal(url) => {
                        app.actions.push(Action::OpenUrlExternal(url));
                    }
                    super::browser::BrowserUiAction::CopyUrl(url) => {
                        app.actions.push(Action::CopyText(url));
                    }
                    super::browser::BrowserUiAction::Close => {
                        app.dialog = None;
                    }
                }
            }
            true
        }
        Dialog::GbChatPrivacy(chat) => {
            show_chat_privacy_dialog(app, ui, chat);
            true
        }
        Dialog::GbCallBlocker => {
            show_call_blocker_dialog(app, ui);
            true
        }
        Dialog::GbSelectiveCleanup => {
            show_selective_cleanup_dialog(app, ui);
            true
        }
        Dialog::GbBackupRestore => {
            show_backup_restore_dialog(app, ui);
            true
        }
        Dialog::GbHistoryTransfer => {
            show_history_transfer_dialog(app, ui);
            true
        }
        Dialog::GbDownloads => {
            show_downloads_dialog(app, ui);
            true
        }
        _ => false,
    }
}

/// Grouped captured statuses ordered by most-recent sender, with each sender's
/// items sorted oldest -> newest like WhatsApp Stories.
struct StatusGroups {
    sender_order: Vec<String>,
    by_sender: std::collections::HashMap<String, Vec<crate::gb::StatusEntry>>,
    flat: Vec<(usize, usize, String)>,
}

fn collect_status_groups(app: &App) -> StatusGroups {
    let mut sender_order: Vec<String> = Vec::new();
    let mut by_sender: std::collections::HashMap<String, Vec<crate::gb::StatusEntry>> =
        std::collections::HashMap::new();
    for entry in &app.gb.statuses {
        if app.status_sender_muted(&entry.sender) {
            continue;
        }
        if !by_sender.contains_key(&entry.sender) {
            sender_order.push(entry.sender.clone());
        }
        by_sender
            .entry(entry.sender.clone())
            .or_default()
            .push(entry.clone());
    }
    for list in by_sender.values_mut() {
        list.sort_by_key(|s| s.timestamp);
    }
    let mut flat = Vec::new();
    for (s_idx, sender) in sender_order.iter().enumerate() {
        if let Some(list) = by_sender.get(sender) {
            for (i_idx, entry) in list.iter().enumerate() {
                flat.push((s_idx, i_idx, entry.id.clone()));
            }
        }
    }
    StatusGroups {
        sender_order,
        by_sender,
        flat,
    }
}

fn select_status_entry(app: &mut App, id: String) {
    app.video.stop();
    app.gb.status_video_started = None;
    app.gb.status_video_failed = None;
    app.gb.status_selected = Some(id.clone());
    app.gb.status_story_started = Some(std::time::Instant::now());
    app.gb.status_story_elapsed = 0.0;
    app.gb.status_story_last_tick = Some(std::time::Instant::now());
    app.gb.status_story_paused = false;
    app.gb.status_viewers_open = false;
    app.gb.status_text_expanded = false;
    app.gb.status_creator = crate::gb::StatusCreatorMode::Closed;
    app.gb.status_privacy_open = false;
    app.actions.push(Action::GbMarkStatusViewed(id));
}

/// Seamless left sidebar rendered in place of the chat list when
/// `app.page == Page::Status`, matching Official WhatsApp Desktop.
pub fn statuses_sidebar(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let width = app.settings.sidebar_width;
    let anonymous = app.settings.gb.anonymous_status_view
        || app.settings.gb.ghost_mode
        || app.settings.gb.hide_second_tick;
    let groups = collect_status_groups(app);
    let our_ids: Vec<String> = app.me.iter().chain(app.me_lid.iter()).cloned().collect();
    let my_sender = groups
        .sender_order
        .iter()
        .find(|sender| our_ids.iter().any(|me| me == *sender))
        .cloned();
    let my_entries = my_sender.as_ref().and_then(|s| groups.by_sender.get(s));
    let my_count = my_entries.map_or(0, Vec::len);
    let my_latest_ts = my_entries.and_then(|l| l.last()).map(|s| s.timestamp);
    let my_first_id = my_entries
        .and_then(|l| l.iter().find(|s| !s.viewed).or_else(|| l.first()))
        .map(|s| s.id.clone());
    let active_sender = app.gb.status_selected.as_deref().and_then(|sel| {
        groups
            .flat
            .iter()
            .find(|(_, _, id)| id == sel)
            .and_then(|(s_idx, _, _)| groups.sender_order.get(*s_idx))
            .cloned()
    });
    let my_status_active = my_sender.is_some() && active_sender == my_sender;
    let creator_active = !matches!(app.gb.status_creator, crate::gb::StatusCreatorMode::Closed);

    let panel = egui::Panel::left("status-sidebar")
        .resizable(true)
        .default_size(width)
        .min_size(240.0)
        .max_size(420.0)
        .show_separator_line(false)
        .frame(Frame::new().fill(palette.panel).inner_margin(Margin::ZERO));
    let response = panel.show(ui, |ui| {
        let caption_room = super::caption_room(ui.ctx(), ui.max_rect(), f32::INFINITY);
        let top_pad = if super::macos_title_strip(app, ui.ctx()) {
            8.0
        } else {
            14.0
        };
        Frame::new()
            .inner_margin(Margin {
                left: 16,
                right: 16,
                top: top_pad as i8,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.add_space(caption_room.top);
                let mut add_btn_resp: Option<egui::Response> = None;
                ui.horizontal(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Status"),
                        theme::bold(20.0),
                        palette.text,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = theme::icon_button(
                            ui,
                            Icon::Plus,
                            18.0,
                            if creator_active {
                                palette.accent
                            } else {
                                palette.secondary
                            },
                            palette.text,
                            gettext(locale, "Add status").as_ref(),
                        );
                        add_btn_resp = Some(btn);
                    });
                });

                let add_menu_id = ui.make_persistent_id("status-add-menu");
                if let Some(add_btn) = add_btn_resp {
                    let busy = app.gb.status_publish_busy;
                    let photos_label = gettext(locale, "Photos & videos");
                    let text_label = gettext(locale, "Text");
                    let add_menu_width = super::widgets::menu_width(
                        ui,
                        &[photos_label.as_ref(), text_label.as_ref()],
                        true,
                    );
                    egui::Popup::menu(&add_btn)
                        .id(add_menu_id)
                        .width(add_menu_width)
                        .frame(super::widgets::menu_frame(&palette))
                        .show(|ui| {
                            if super::widgets::menu_item_enabled(
                                ui,
                                &palette,
                                Some(Icon::Image),
                                photos_label.as_ref(),
                                !busy,
                            ) {
                                app.actions.push(Action::GbPickStatusMediaDraft);
                                ui.close();
                            }
                            if super::widgets::menu_item_enabled(
                                ui,
                                &palette,
                                Some(Icon::Pencil),
                                text_label.as_ref(),
                                !busy,
                            ) {
                                app.video.stop();
                                app.gb.status_selected = None;
                                app.gb.status_privacy_open = false;
                                app.gb.status_creator = crate::gb::StatusCreatorMode::Text;
                                ui.close();
                            }
                        });
                }

                if anonymous {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(palette.accent.gamma_multiply(0.14))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                theme::icon(ui, Icon::EyeOff, 13.0, palette.accent);
                                theme::text(
                                    ui,
                                    gettext(locale, "Anonymous viewing active"),
                                    theme::medium(11.5),
                                    palette.accent,
                                );
                            });
                        });
                }

                // Official WhatsApp "My status" card
                ui.add_space(10.0);
                let my_name = app
                    .me_name
                    .clone()
                    .unwrap_or_else(|| gettext(locale, "My status").into_owned());
                let my_id = app.me.clone().unwrap_or_default();
                let my_pic = if my_id.is_empty() {
                    None
                } else {
                    app.avatar(&my_id)
                };
                let my_card = Frame::new()
                    .fill(if my_status_active || creator_active {
                        palette.surface_active
                    } else {
                        palette.surface
                    })
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(10, 9))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (av_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                            if my_count > 0 {
                                ui.painter().circle_stroke(
                                    av_rect.center(),
                                    av_rect.width() * 0.5,
                                    Stroke::new(2.0, palette.accent),
                                );
                                super::widgets::paint_avatar(
                                    ui,
                                    &palette,
                                    av_rect.shrink(3.5),
                                    &my_name,
                                    &my_id,
                                    my_pic.as_deref(),
                                );
                            } else {
                                super::widgets::paint_avatar(
                                    ui,
                                    &palette,
                                    av_rect.shrink(1.0),
                                    &my_name,
                                    &my_id,
                                    my_pic.as_deref(),
                                );
                                // Green '+' badge on bottom-right of avatar
                                let badge = Rect::from_center_size(
                                    pos2(av_rect.right() - 5.0, av_rect.bottom() - 5.0),
                                    Vec2::splat(16.0),
                                );
                                ui.painter()
                                    .circle_filled(badge.center(), 9.0, palette.panel);
                                ui.painter()
                                    .circle_filled(badge.center(), 7.5, palette.accent);
                                theme::paint_icon(ui, Icon::Plus, badge, 10.0, palette.on_accent);
                            }
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                theme::text(
                                    ui,
                                    gettext(locale, "My status"),
                                    theme::semibold(14.0),
                                    palette.text,
                                );
                                let subtitle = if let Some(ts) = my_latest_ts {
                                    let t = crate::gb::format_local_short(ts);
                                    if my_count > 1 {
                                        format!("{t} · {my_count}")
                                    } else {
                                        t
                                    }
                                } else {
                                    gettext(locale, "Click to add status update").into_owned()
                                };
                                theme::text(ui, subtitle, theme::regular(12.0), palette.secondary);
                            });
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if my_card.clicked() {
                    if let Some(id) = my_first_id {
                        select_status_entry(app, id);
                    } else {
                        egui::Popup::toggle_id(ui.ctx(), add_menu_id);
                    }
                }

                // Slim non-intrusive upload progress strip while publishing
                if app.gb.status_publish_busy || app.gb.status_publish_progress.is_some() {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0, palette.outline))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                theme::spinner(ui, 13.0, palette.accent);
                                let progress_text =
                                    if let Some((part, total)) = app.gb.status_publish_progress {
                                        gettext(locale, "Publishing part {part} of {total}…")
                                            .replace("{part}", &part.to_string())
                                            .replace("{total}", &total.to_string())
                                    } else {
                                        gettext(locale, "Publishing status…").into_owned()
                                    };
                                theme::text(ui, progress_text, theme::medium(11.5), palette.accent);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if theme::soft_button(
                                        ui,
                                        &palette,
                                        None,
                                        &gettext(locale, "Cancel"),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        app.actions.push(Action::GbCancelStatusPublish);
                                    }
                                });
                            });
                        });
                }
            });

        // Split other contacts into Recent (unviewed) and Viewed sections like Official WhatsApp.
        let mut recent: Vec<&String> = Vec::new();
        let mut viewed: Vec<&String> = Vec::new();
        for sender in &groups.sender_order {
            if our_ids.iter().any(|me| me == sender) {
                continue;
            }
            if let Some(list) = groups.by_sender.get(sender) {
                if list.iter().any(|s| !s.viewed) {
                    recent.push(sender);
                } else {
                    viewed.push(sender);
                }
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("status-sidebar-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        if groups.sender_order.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                theme::text(
                                    ui,
                                    gettext(locale, "No statuses received yet in this session."),
                                    theme::regular(13.0),
                                    palette.dim,
                                );
                            });
                            return;
                        }
                        let mut draw_section =
                            |ui: &mut egui::Ui, heading: &str, list_senders: &[&String]| {
                                if list_senders.is_empty() {
                                    return;
                                }
                                ui.add_space(6.0);
                                Frame::new()
                                    .inner_margin(Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        theme::text(
                                            ui,
                                            heading,
                                            theme::semibold(11.5),
                                            palette.secondary,
                                        );
                                    });
                                for sender in list_senders {
                                    let Some(list) = groups.by_sender.get(*sender) else {
                                        continue;
                                    };
                                    let Some(latest) = list.last() else {
                                        continue;
                                    };
                                    let is_own = our_ids.iter().any(|me| me == *sender);
                                    let who = if is_own {
                                        gettext(locale, "My status").into_owned()
                                    } else {
                                        latest
                                            .sender_name
                                            .clone()
                                            .unwrap_or_else(|| app.display_name(sender))
                                    };
                                    let has_unviewed = list.iter().any(|s| !s.viewed);
                                    let has_deleted = list.iter().any(|s| s.deleted_by_sender);
                                    let is_active =
                                        active_sender.as_deref() == Some(sender.as_str());
                                    let picture = app.avatar(sender);

                                    let row_resp = Frame::new()
                                        .fill(if is_active {
                                            palette.surface_active
                                        } else {
                                            Color32::TRANSPARENT
                                        })
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::symmetric(8, 8))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let (av_rect, _) = ui.allocate_exact_size(
                                                    Vec2::splat(44.0),
                                                    Sense::hover(),
                                                );
                                                let ring_color = if has_unviewed {
                                                    palette.accent
                                                } else {
                                                    palette.secondary.gamma_multiply(0.45)
                                                };
                                                ui.painter().circle_stroke(
                                                    av_rect.center(),
                                                    21.5,
                                                    Stroke::new(2.2, ring_color),
                                                );
                                                super::widgets::paint_avatar(
                                                    ui,
                                                    &palette,
                                                    av_rect.shrink(3.5),
                                                    &who,
                                                    sender,
                                                    picture.as_deref(),
                                                );
                                                if has_deleted {
                                                    ui.painter().circle_filled(
                                                        pos2(
                                                            av_rect.right() - 4.0,
                                                            av_rect.bottom() - 4.0,
                                                        ),
                                                        5.0,
                                                        palette.danger,
                                                    );
                                                }
                                                ui.add_space(6.0);
                                                ui.vertical(|ui| {
                                                    theme::text(
                                                        ui,
                                                        &who,
                                                        theme::semibold(14.0),
                                                        palette.text,
                                                    );
                                                    let count_txt = format!(
                                                        "{} · {}",
                                                        list.len(),
                                                        crate::gb::format_local_short(
                                                            latest.timestamp
                                                        )
                                                    );
                                                    theme::text(
                                                        ui,
                                                        count_txt,
                                                        theme::regular(12.0),
                                                        palette.secondary,
                                                    );
                                                });
                                            });
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);

                                    if row_resp.clicked() {
                                        let target_id = list
                                            .iter()
                                            .find(|s| !s.viewed)
                                            .or_else(|| list.first())
                                            .map(|s| s.id.clone());
                                        if let Some(id) = target_id {
                                            select_status_entry(app, id);
                                        }
                                    }
                                    let is_muted_sender = app.status_muted_senders().iter().any(|m| m == *sender);
                                    let mute_lbl = if is_muted_sender {
                                        gettext(locale, "Unhide this contact's statuses")
                                    } else {
                                        gettext(locale, "Hide this contact's statuses")
                                    };
                                    row_resp.context_menu(|ui| {
                                        if ui.button(mute_lbl.as_ref()).clicked() {
                                            app.actions.push(Action::GbSetStatusMute {
                                                chat: (*sender).clone(),
                                                muted: !is_muted_sender,
                                            });
                                            ui.close();
                                        }
                                    });
                                    ui.add_space(2.0);
                                }
                            };

                        draw_section(ui, gettext(locale, "RECENT").as_ref(), &recent);
                        draw_section(ui, gettext(locale, "VIEWED").as_ref(), &viewed);
                        let hidden = app.status_muted_senders();
                        if !hidden.is_empty() {
                            ui.add_space(10.0);
                            Frame::new()
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    theme::text(
                                        ui,
                                        gettext(locale, "HIDDEN STATUS UPDATES"),
                                        theme::semibold(11.5),
                                        palette.secondary,
                                    );
                                });
                            for sender in hidden {
                                let who = app.display_name(&sender);
                                Frame::new()
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(8, 8))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            theme::icon(ui, Icon::EyeOff, 16.0, palette.secondary);
                                            ui.add_space(4.0);
                                            theme::text(
                                                ui,
                                                &who,
                                                theme::medium(13.5),
                                                palette.text,
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if theme::soft_button(
                                                        ui,
                                                        &palette,
                                                        None,
                                                        &gettext(locale, "Show"),
                                                        false,
                                                    )
                                                    .clicked()
                                                    {
                                                        app.actions.push(Action::GbSetStatusMute {
                                                            chat: sender.clone(),
                                                            muted: false,
                                                        });
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(2.0);
                            }
                        }
                    });
            });
    });
    let actual = response.response.rect.width();
    if (actual - width).abs() > 1.0 {
        app.settings.sidebar_width = actual;
        app.actions.push(Action::SettingsChanged);
    }
    super::widgets::paint_edge_beside(ui, &palette, response.response.rect);
}

fn argb_to_color32(argb: u32) -> Color32 {
    let r = ((argb >> 16) & 0xFF) as u8;
    let g = ((argb >> 8) & 0xFF) as u8;
    let b = (argb & 0xFF) as u8;
    Color32::from_rgb(r, g, b)
}

fn status_font_id(font: crate::gb::StatusTextFont, size: f32) -> egui::FontId {
    match font {
        crate::gb::StatusTextFont::Sans => theme::regular(size),
        crate::gb::StatusTextFont::Bold => theme::semibold(size),
        crate::gb::StatusTextFont::Heavy => theme::bold(size + 2.0),
        crate::gb::StatusTextFont::Mono => {
            egui::FontId::new(size - 2.0, egui::FontFamily::Monospace)
        }
    }
}

fn status_audience_pill_label(app: &App) -> String {
    let locale = app.locale;
    let effective_mode = match app.gb.status_audience_mode {
        crate::gb::StatusAudienceMode::Default => app
            .gb
            .synced_status_privacy
            .as_ref()
            .map(|p| p.mode)
            .unwrap_or(crate::gb::StatusAudienceMode::Contacts),
        other => other,
    };
    let effective_count = match app.gb.status_audience_mode {
        crate::gb::StatusAudienceMode::Default => app
            .gb
            .synced_status_privacy
            .as_ref()
            .map(|p| p.user_jids.len())
            .unwrap_or(0),
        _ => app.gb.status_audience_selected.len(),
    };
    match effective_mode {
        crate::gb::StatusAudienceMode::Default | crate::gb::StatusAudienceMode::Contacts => {
            gettext(locale, "My contacts").into_owned()
        }
        crate::gb::StatusAudienceMode::Exclude => {
            if effective_count == 0 {
                gettext(locale, "My contacts").into_owned()
            } else {
                gettext(locale, "Excluded: {count}")
                    .replace("{count}", &effective_count.to_string())
            }
        }
        crate::gb::StatusAudienceMode::OnlyShareWith => {
            gettext(locale, "Selected: {count}").replace("{count}", &effective_count.to_string())
        }
    }
}

/// Floating Privacy Audience popover card rendered inside the Status Studio when open.
/// Uses a viewport-clamped foreground `Area` with explicit max-width and vertical
/// scrolling so localized LTR/RTL labels never overflow off any screen edge.
fn status_privacy_popover(
    app: &mut App,
    ui: &mut egui::Ui,
    stage_rect: Rect,
    locale: crate::i18n::Locale,
    palette: &theme::Palette,
    busy: bool,
) {
    if !app.gb.status_privacy_open {
        return;
    }
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let margin = 12.0;
    let max_avail_w = (screen.width() - margin * 2.0).max(220.0);
    let pop_w = 356.0_f32
        .min((stage_rect.width() - 28.0).max(240.0))
        .min(max_avail_w);
    let max_body_h = (screen.height() - 130.0).clamp(180.0, 420.0);

    // Clamp anchor strictly inside the visible viewport in both LTR and RTL.
    let anchor_x = (stage_rect.right() - pop_w - 16.0).clamp(
        screen.left() + margin,
        (screen.right() - pop_w - margin).max(screen.left() + margin),
    );
    let anchor_y = (stage_rect.top() + 58.0).clamp(
        screen.top() + margin,
        (screen.bottom() - 200.0).max(screen.top() + margin),
    );

    let inner_w = (pop_w - 24.0).max(180.0);
    egui::Area::new(egui::Id::unique("whatzap-status-privacy-popover"))
        .order(egui::Order::Foreground)
        .constrain(true)
        .fixed_pos(pos2(anchor_x, anchor_y))
        .show(&ctx, |ui| {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(12))
                .shadow(egui::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(120),
                })
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.horizontal(|ui| {
                        theme::text(
                            ui,
                            gettext(locale, "Status privacy"),
                            theme::semibold(14.0),
                            palette.text,
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(
                                ui,
                                Icon::X,
                                15.0,
                                palette.secondary,
                                palette.text,
                                &gettext(locale, "Close"),
                            )
                            .clicked()
                            {
                                app.gb.status_privacy_open = false;
                            }
                            if theme::icon_button(
                                ui,
                                Icon::Refresh,
                                14.0,
                                palette.secondary,
                                palette.text,
                                &gettext(locale, "Sync hidden contacts from phone"),
                            )
                            .clicked()
                            {
                                app.actions.push(Action::GbRefreshStatusPrivacy);
                            }
                        });
                    });
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .id_salt("whatzap-status-privacy-body")
                        .max_height(max_body_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_max_width(inner_w);
                            status_audience_controls(app, ui, locale, palette, busy);
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if theme::soft_button(
                            ui,
                            palette,
                            Some(Icon::Smartphone),
                            &gettext(locale, "Sync to phone"),
                            false,
                        )
                        .on_hover_text(
                            gettext(
                                locale,
                                "Save this privacy audience to your phone as your default",
                            )
                            .as_ref(),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::GbSyncStatusPrivacyToPhone);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::pill_button(ui, palette, &gettext(locale, "Done"), true)
                                .clicked()
                            {
                                app.gb.status_privacy_open = false;
                            }
                        });
                    });
                });
        });
}

/// Official-WhatsApp-style full-stage Text Status Creation Studio.
fn status_text_studio(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let busy = app.gb.status_publish_busy;
    let stage_rect = ui.available_rect_before_wrap();
    let backgrounds = crate::gb::STATUS_TEXT_BACKGROUNDS;
    let bg_idx = app.gb.status_text_bg_idx % backgrounds.len();
    let bg_argb = backgrounds[bg_idx].0;
    let bg_color = argb_to_color32(bg_argb);

    // Full-bleed vibrant WhatsApp Status canvas.
    ui.painter().rect_filled(stage_rect, 0.0, bg_color);

    let pad = 18.0;
    let top_rect = Rect::from_min_size(
        pos2(stage_rect.left() + pad, stage_rect.top() + 14.0),
        vec2((stage_rect.width() - pad * 2.0).max(120.0), 42.0),
    );
    let bottom_rect = Rect::from_min_size(
        pos2(stage_rect.left() + pad, stage_rect.bottom() - 68.0),
        vec2((stage_rect.width() - pad * 2.0).max(120.0), 54.0),
    );

    // 1. Top floating bar: Close | Font + Color palette + Switch to Media | Privacy pill
    let left_w = 48.0;
    let right_w = 210.0_f32.min(top_rect.width() * 0.36);
    let top_left = Rect::from_min_size(top_rect.min, vec2(left_w, 42.0));
    let top_right = Rect::from_min_max(
        pos2(top_rect.right() - right_w, top_rect.top()),
        top_rect.max,
    );
    let top_center = Rect::from_min_max(
        pos2(top_left.right() + 8.0, top_rect.top()),
        pos2(
            (top_right.left() - 8.0).max(top_left.right() + 8.0),
            top_rect.bottom(),
        ),
    );

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(top_left)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
            let fill = if resp.hovered() {
                Color32::from_black_alpha(120)
            } else {
                Color32::from_black_alpha(75)
            };
            ui.painter().circle_filled(rect.center(), 17.0, fill);
            theme::paint_icon(ui, Icon::X, rect, 17.0, Color32::WHITE);
            if resp
                .on_hover_text(gettext(locale, "Close").as_ref())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.gb.status_creator = crate::gb::StatusCreatorMode::Closed;
                app.gb.status_privacy_open = false;
            }
        },
    );

    super::image_editor::paint_centered_bar(ui, top_center, "status-text-top-pill", |ui| {
        Frame::new()
            .fill(Color32::from_black_alpha(85))
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(38)))
            .corner_radius(CornerRadius::same(99))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Universal font cycler pill (`Aa` rendered in the active font style)
                    let (frect, fresp) = ui.allocate_exact_size(vec2(34.0, 26.0), Sense::click());
                    if fresp.hovered() {
                        ui.painter().rect_filled(
                            frect,
                            CornerRadius::same(13),
                            Color32::from_white_alpha(32),
                        );
                    }
                    theme::paint_text(
                        ui,
                        frect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Aa",
                        status_font_id(app.gb.status_text_font, 14.0),
                        Color32::WHITE,
                    );
                    if fresp
                        .on_hover_text(gettext(locale, "Change font style").as_ref())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !busy
                    {
                        app.gb.status_text_font = app.gb.status_text_font.next();
                    }

                    // Divider
                    let (div, _) = ui.allocate_exact_size(vec2(4.0, 18.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            pos2(div.center().x, div.top()),
                            pos2(div.center().x, div.bottom()),
                        ],
                        Stroke::new(1.0, Color32::from_white_alpha(55)),
                    );

                    // 8 vibrant WhatsApp Status background circles
                    for (i, &(argb, name)) in backgrounds.iter().enumerate() {
                        let selected = i == bg_idx;
                        let (srect, sresp) =
                            ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                        let r = if selected { 8.5 } else { 7.0 };
                        ui.painter()
                            .circle_filled(srect.center(), r, argb_to_color32(argb));
                        ui.painter().circle_stroke(
                            srect.center(),
                            r + 1.8,
                            Stroke::new(
                                if selected { 2.0 } else { 1.0 },
                                if selected {
                                    Color32::WHITE
                                } else {
                                    Color32::from_white_alpha(110)
                                },
                            ),
                        );
                        if sresp
                            .on_hover_text(gettext(locale, name).as_ref())
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                            && !busy
                        {
                            app.gb.status_text_bg_idx = i;
                        }
                    }

                    // Divider + quick switch to Photos & videos
                    let (div2, _) = ui.allocate_exact_size(vec2(4.0, 18.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            pos2(div2.center().x, div2.top()),
                            pos2(div2.center().x, div2.bottom()),
                        ],
                        Stroke::new(1.0, Color32::from_white_alpha(55)),
                    );
                    let (mrect, mresp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                    if mresp.hovered() {
                        ui.painter().circle_filled(
                            mrect.center(),
                            13.0,
                            Color32::from_white_alpha(32),
                        );
                    }
                    theme::paint_icon(ui, Icon::Image, mrect, 15.0, Color32::WHITE);
                    if mresp
                        .on_hover_text(gettext(locale, "Photos & videos").as_ref())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !busy
                    {
                        app.actions.push(Action::GbPickStatusMediaDraft);
                    }
                });
            });
    });

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(top_right)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            let privacy_label = status_audience_pill_label(app);
            let priv_resp = Frame::new()
                .fill(if app.gb.status_privacy_open {
                    Color32::from_black_alpha(145)
                } else {
                    Color32::from_black_alpha(85)
                })
                .stroke(Stroke::new(1.0, Color32::from_white_alpha(48)))
                .corner_radius(CornerRadius::same(99))
                .inner_margin(Margin::symmetric(11, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        theme::icon(ui, Icon::Users, 14.0, Color32::WHITE);
                        theme::text(ui, &privacy_label, theme::medium(12.0), Color32::WHITE);
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if priv_resp.clicked() && !busy {
                app.gb.status_privacy_open = !app.gb.status_privacy_open;
            }
        },
    );

    // 2. Center live editable canvas
    let text_w = (stage_rect.width() - 96.0).clamp(260.0, 560.0);
    let text_h = (stage_rect.height() - 180.0).clamp(140.0, 320.0);
    let text_box = Rect::from_center_size(stage_rect.center(), vec2(text_w, text_h));
    let mut center_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_box)
            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
    );
    let font_id = status_font_id(app.gb.status_text_font, 28.0);
    center_ui.add_enabled(
        !busy,
        egui::TextEdit::multiline(&mut app.gb.status_publish_text)
            .frame(Frame::NONE)
            .hint_text(theme::hint_text(
                &center_ui,
                gettext(locale, "Type a status").as_ref(),
                font_id.clone(),
                Color32::from_white_alpha(150),
            ))
            .font(font_id)
            .text_color(Color32::WHITE)
            .desired_width(text_w)
            .desired_rows(4)
            .align(egui::Align2::CENTER_CENTER),
    );

    // 3. Bottom action bar: privacy hint on left, big Send circle (or spinner + Cancel) on right
    let mut bot_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bottom_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    Frame::new()
        .fill(Color32::from_black_alpha(75))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(12, 6))
        .show(&mut bot_ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                theme::icon(ui, Icon::Lock, 12.5, Color32::from_white_alpha(200));
                theme::text(
                    ui,
                    format!(
                        "{} ({})",
                        gettext(locale, "Status"),
                        status_audience_pill_label(app)
                    ),
                    theme::medium(12.0),
                    Color32::from_white_alpha(225),
                );
            });
        });

    bot_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if busy || app.gb.status_publish_progress.is_some() {
            if theme::soft_button(ui, &palette, None, &gettext(locale, "Cancel"), false).clicked() {
                app.actions.push(Action::GbCancelStatusPublish);
            }
            theme::text(
                ui,
                gettext(locale, "Publishing status…"),
                theme::medium(12.5),
                Color32::WHITE,
            );
            theme::spinner(ui, 16.0, Color32::WHITE);
        } else {
            let can_send = !app.gb.status_publish_text.trim().is_empty();
            ui.add_enabled_ui(can_send, |ui| {
                if theme::circle_button(
                    ui,
                    Icon::Send,
                    46.0,
                    palette.accent,
                    palette.accent_hover,
                    palette.on_accent,
                    &gettext(locale, "Post text status"),
                )
                .clicked()
                {
                    let text = std::mem::take(&mut app.gb.status_publish_text);
                    app.actions.push(Action::GbPublishStatusText {
                        text,
                        background_argb: Some(bg_argb),
                        font: app.gb.status_text_font,
                    });
                }
            });
        }
    });

    // Floating Privacy Popover (on top of stage when toggled)
    status_privacy_popover(app, ui, stage_rect, locale, &palette, busy);
}

/// Official-WhatsApp-style full-stage Photo & Video Status Studio with inline
/// Image Editor (Crop / Paint / Blur / Rotate) and Video Editor (Trim / Mute / Rotate).
fn status_media_studio(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let busy = app.gb.status_publish_busy;
    let stage_rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(stage_rect, 0.0, palette.window);

    let crate::gb::StatusCreatorMode::Media(mut draft) = std::mem::take(&mut app.gb.status_creator)
    else {
        return;
    };

    let mut close_studio = false;
    let mut publish_now = false;
    let mut video_actions: Vec<Action> = Vec::new();

    let pad = 16.0;
    let top_rect = Rect::from_min_size(
        pos2(stage_rect.left() + pad, stage_rect.top() + 12.0),
        vec2((stage_rect.width() - pad * 2.0).max(120.0), 42.0),
    );
    let bottom_h = 58.0;
    let bottom_rect = Rect::from_min_size(
        pos2(
            stage_rect.left() + pad,
            stage_rect.bottom() - bottom_h - 10.0,
        ),
        vec2((stage_rect.width() - pad * 2.0).max(120.0), bottom_h),
    );

    let left_w = 48.0;
    let right_w = 270.0_f32.min(top_rect.width() * 0.42);
    let top_left = Rect::from_min_size(top_rect.min, vec2(left_w, 42.0));
    let top_right = Rect::from_min_max(
        pos2(top_rect.right() - right_w, top_rect.top()),
        top_rect.max,
    );
    let top_center = Rect::from_min_max(
        pos2(top_left.right() + 6.0, top_rect.top()),
        pos2(
            (top_right.left() - 6.0).max(top_left.right() + 6.0),
            top_rect.bottom(),
        ),
    );

    // Top-left Close button
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(top_left)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            if theme::icon_button(
                ui,
                Icon::X,
                19.0,
                palette.secondary,
                palette.text,
                &gettext(locale, "Close"),
            )
            .clicked()
            {
                close_studio = true;
            }
        },
    );

    // Top-right: Privacy pill + HD pill (+ 30s/60s for long videos)
    let is_long_video = matches!(
        draft.as_ref(),
        crate::gb::StatusMediaDraft::Video { spec, .. } if spec.trimmed_duration() > 30.5
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(top_right)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let privacy_label = status_audience_pill_label(app);
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Users),
                &privacy_label,
                app.gb.status_privacy_open,
            )
            .clicked()
                && !busy
            {
                app.gb.status_privacy_open = !app.gb.status_privacy_open;
            }
            if theme::soft_button(ui, &palette, None, "HD", app.gb.status_publish_hd)
                .on_hover_text(gettext(locale, "HD quality").as_ref())
                .clicked()
                && !busy
            {
                app.gb.status_publish_hd = !app.gb.status_publish_hd;
            }
            if is_long_video {
                let seg_label = format!("{}s", app.gb.status_publish_seg_secs);
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Clock),
                    &seg_label,
                    app.gb.status_publish_seg_secs >= 60,
                )
                .on_hover_text(gettext(locale, "Toggle 30s / 60s status video split").as_ref())
                .clicked()
                    && !busy
                {
                    app.gb.status_publish_seg_secs = if app.gb.status_publish_seg_secs >= 60 {
                        30
                    } else {
                        60
                    };
                }
            }
        },
    );

    // Main editor body: Photo Studio OR Video Studio
    match draft.as_mut() {
        crate::gb::StatusMediaDraft::Photo { edit, .. } => {
            let change = super::image_editor::paint_centered_bar(
                ui,
                top_center,
                "status-photo-top-pill",
                |ui| super::image_editor::paint_toolbar_pill(ui, &palette, locale, edit),
            );
            super::image_editor::apply_change(edit, change);

            let sub_rect = Rect::from_min_size(
                pos2(stage_rect.left() + pad, top_rect.bottom() + 6.0),
                vec2((stage_rect.width() - pad * 2.0).max(120.0), 38.0),
            );
            super::image_editor::paint_centered_bar(
                ui,
                sub_rect,
                ("status-photo-sub-pill", edit.tool),
                |ui| {
                    super::image_editor::paint_tool_subbar(ui, &palette, locale, edit);
                },
            );

            let canvas_rect = Rect::from_min_max(
                pos2(stage_rect.left() + pad, sub_rect.bottom() + 8.0),
                pos2(stage_rect.right() - pad, bottom_rect.top() - 10.0),
            );
            let tex_id = super::image_editor::texture(ui, &edit.source, None, canvas_rect.size());
            super::image_editor::paint_interactive_canvas(ui, &palette, canvas_rect, tex_id, edit);
        }
        crate::gb::StatusMediaDraft::Video { path, spec } => {
            if spec.total_secs <= 0.1
                && let Some(dur) = super::video_editor::probe_video_duration(ui.ctx(), path)
            {
                *spec = crate::backend::video_edit::VideoEditSpec::full(dur);
            }
            super::image_editor::paint_centered_bar(
                ui,
                top_center,
                "status-video-top-pill",
                |ui| {
                    super::video_editor::video_toolbar(
                        ui, &palette, locale, spec, busy, false, false,
                    );
                },
            );

            let trim_h = if spec.total_secs > 0.5 { 68.0 } else { 0.0 };
            let media_rect = Rect::from_min_max(
                pos2(stage_rect.left() + pad, top_rect.bottom() + 12.0),
                pos2(
                    stage_rect.right() - pad,
                    (bottom_rect.top() - trim_h - 14.0).max(top_rect.bottom() + 80.0),
                ),
            );
            let video_key = "status-draft-video".to_owned();
            let vstatus = app.video.status(&video_key);
            if vstatus.is_some() {
                app.video.saw(&video_key);
            }
            let poster = super::attachment_preview::video_poster(ui.ctx(), path);
            let active_frame = vstatus.as_ref().and_then(|s| s.frame.clone());
            let is_playing = vstatus
                .as_ref()
                .is_some_and(|s| matches!(s.state, crate::video::State::Playing));
            let turns = spec.turns % 4;
            let fit = if let Some(ref frame) = active_frame {
                let raw = frame.resolution_vec2();
                let fsize = if turns % 2 == 1 {
                    vec2(raw.y, raw.x)
                } else {
                    raw
                };
                let scale = (media_rect.width() / fsize.x.max(1.0))
                    .min(media_rect.height() / fsize.y.max(1.0));
                let fit = Rect::from_center_size(media_rect.center(), fsize * scale);
                super::image_editor::paint_turned(ui, frame.id(), fit, turns);
                fit
            } else if let Some(ref tex) = poster {
                let raw = tex.resolution_vec2();
                let fsize = if turns % 2 == 1 {
                    vec2(raw.y, raw.x)
                } else {
                    raw
                };
                let scale = (media_rect.width() / fsize.x.max(1.0))
                    .min(media_rect.height() / fsize.y.max(1.0));
                let fit = Rect::from_center_size(media_rect.center(), fsize * scale);
                super::image_editor::paint_turned(ui, tex.id(), fit, turns);
                fit
            } else {
                let fit = Rect::from_center_size(
                    media_rect.center(),
                    vec2(
                        media_rect.width().min(400.0),
                        media_rect.height().min(240.0),
                    ),
                );
                ui.painter().rect_filled(fit, 10.0, palette.surface);
                fit
            };

            let bar_h = if vstatus.is_some() { 32.0 } else { 0.0 };
            let click_rect = Rect::from_min_max(
                fit.min,
                pos2(fit.right(), (fit.bottom() - bar_h).max(fit.top())),
            );
            if ui
                .interact(
                    click_rect,
                    ui.scope_id().with("status-draft-video-hit"),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.video.toggle(&video_key, path);
            }
            if !is_playing {
                ui.painter()
                    .circle_filled(fit.center(), 28.0, Color32::from_black_alpha(165));
                theme::paint_icon(
                    ui,
                    Icon::Play,
                    Rect::from_center_size(fit.center() + vec2(2.0, 0.0), Vec2::splat(26.0)),
                    26.0,
                    Color32::WHITE,
                );
            }
            if let Some(ref st) = vstatus {
                if is_playing
                    && !spec.is_identity()
                    && spec.total_secs > 0.0
                    && st.position.as_secs_f32() > spec.end_secs + 0.15
                {
                    video_actions.push(Action::SeekVideo {
                        message: video_key.clone(),
                        fraction: (spec.start_secs / spec.total_secs).clamp(0.0, 1.0),
                    });
                }
                let bar_w = fit.width().max(340.0_f32.min(media_rect.width()));
                let controls_rect = Rect::from_min_max(
                    pos2(fit.center().x - bar_w / 2.0, fit.top()),
                    pos2(fit.center().x + bar_w / 2.0, fit.bottom()),
                );
                super::conversation::video_controls(
                    ui,
                    &super::conversation::VideoControls {
                        player: &app.video,
                        locale,
                        accent: palette.accent,
                        expanded: true,
                        show_window_button: false,
                    },
                    &video_key,
                    path,
                    controls_rect,
                    st,
                    &mut video_actions,
                );
            }

            if spec.total_secs > 0.5 {
                let trim_w = (stage_rect.width() - pad * 2.0).min(580.0);
                let trim_rect = Rect::from_min_size(
                    pos2(
                        stage_rect.center().x - trim_w * 0.5,
                        media_rect.bottom() + 8.0,
                    ),
                    vec2(trim_w, trim_h),
                );
                let playhead = vstatus.as_ref().map(|s| s.position.as_secs_f32());
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(trim_rect)
                        .layout(Layout::top_down(Align::Min)),
                    |ui| {
                        if let Some(seek_secs) = super::video_editor::video_trim_timeline(
                            ui,
                            &palette,
                            locale,
                            "status-draft-trim",
                            spec,
                            playhead,
                            Some(app.gb.status_publish_seg_secs),
                        ) && vstatus.is_some()
                            && spec.total_secs > 0.0
                        {
                            video_actions.push(Action::SeekVideo {
                                message: video_key.clone(),
                                fraction: (seek_secs / spec.total_secs).clamp(0.0, 1.0),
                            });
                        }
                    },
                );
            }
        }
    }

    // Bottom WhatsApp-style caption pill + big green Send button (or uploading progress + Cancel)
    let cap_w = (bottom_rect.width() - 62.0).clamp(200.0, 580.0);
    let total_row_w = cap_w + 56.0;
    let row_x = bottom_rect.center().x - total_row_w * 0.5;
    let row_rect = Rect::from_min_size(
        pos2(row_x, bottom_rect.top() + 6.0),
        vec2(total_row_w, 46.0),
    );
    let mut row_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row_ui.spacing_mut().item_spacing.x = 10.0;
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::symmetric(16, 10))
        .show(&mut row_ui, |ui| {
            ui.set_min_size(vec2((cap_w - 32.0).max(120.0), 22.0));
            let resp = ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.gb.status_publish_caption)
                    .frame(Frame::NONE)
                    .hint_text(theme::hint_text(
                        ui,
                        gettext(locale, "Add a caption…").as_ref(),
                        theme::regular(14.0),
                        palette.dim,
                    ))
                    .desired_width((cap_w - 32.0).max(120.0))
                    .font(theme::regular(14.0))
                    .text_color(palette.text),
            );
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !busy {
                publish_now = true;
            }
        });
    if busy || app.gb.status_publish_progress.is_some() {
        theme::spinner(&mut row_ui, 20.0, palette.accent);
        if theme::soft_button(
            &mut row_ui,
            &palette,
            None,
            &gettext(locale, "Cancel"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::GbCancelStatusPublish);
        }
    } else if theme::circle_button(
        &mut row_ui,
        Icon::Send,
        44.0,
        palette.accent,
        palette.accent_hover,
        palette.on_accent,
        &gettext(locale, "Post a status"),
    )
    .clicked()
    {
        publish_now = true;
    }

    if close_studio {
        app.video.stop();
        app.gb.status_creator = crate::gb::StatusCreatorMode::Closed;
        app.gb.status_privacy_open = false;
    } else {
        app.gb.status_creator = crate::gb::StatusCreatorMode::Media(draft);
    }
    app.actions.extend(video_actions);
    if publish_now {
        app.actions.push(Action::GbPublishStatusDraft);
    }

    // Floating Privacy Popover (on top when open)
    status_privacy_popover(app, ui, stage_rect, locale, &palette, busy);
}

/// Paints wrapped text centred in `rect` through the bidi-aware layout, so
/// Arabic and Hebrew status text and captions read right to left without
/// overflowing `rect`.
#[allow(dead_code)]
fn paint_bidi_center(ui: &egui::Ui, rect: Rect, text: &str, font: egui::FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_format(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.halign = Align::Center;
    job.wrap.max_width = rect.width().max(1.0);
    let galley = crate::bidi::layout_job(ui, job);
    let pos = pos2(
        rect.center().x - galley.rect.center().x,
        rect.center().y - galley.size().y / 2.0 - galley.rect.min.y,
    );
    let hit = Rect::from_min_size(
        pos2(pos.x + galley.rect.min.x, pos.y + galley.rect.min.y),
        galley.size(),
    )
    .intersect(rect);
    ui.interact(
        hit,
        ui.scope_id().with(("status-text", text)),
        Sense::hover(),
    );
    ui.painter().with_clip_rect(rect).galley(pos, galley, color);
}

/// Paints a photo/video status caption anchored inside the bottom of `media_rect`,
/// properly centered for LTR and RTL text, truncated to 3 lines when long with an
/// interactive "Show more" / "Show less" scrollable overlay that never spills outside
/// the status frame or onto the reaction bar.
fn paint_status_caption_overlay(
    ui: &mut egui::Ui,
    media_rect: Rect,
    entry_id: &str,
    caption: &str,
    expanded: &mut bool,
    locale: crate::i18n::Locale,
    id_salt: &str,
) {
    let trimmed = caption.trim();
    if trimmed.is_empty() {
        return;
    }
    let pad_x = 12.0;
    let pad_y = 8.0;
    let max_box_w = (media_rect.width() - 24.0).max(80.0);
    let text_w = (max_box_w - pad_x * 2.0).max(60.0);
    let font_size = 13.5;
    let line_h = font_size * 1.38;

    let make_job = |max_w: f32, max_rows: Option<usize>| {
        let mut job = egui::text::LayoutJob::single_section(
            trimmed.to_owned(),
            egui::text::TextFormat {
                font_id: theme::regular(font_size),
                color: Color32::WHITE,
                line_height: Some(line_h),
                ..Default::default()
            },
        );
        job.halign = Align::Center;
        job.wrap.max_width = max_w.max(60.0);
        job.wrap.break_anywhere = false;
        if let Some(rows) = max_rows {
            job.wrap.max_rows = rows.max(1);
            job.wrap.overflow_character = Some('…');
        }
        job
    };

    let full_galley = crate::bidi::layout_job(ui, make_job(text_w, None));
    let max_collapsed_rows = 3usize;
    let overflows = full_galley.rows.len() > max_collapsed_rows;

    if !overflows {
        let box_h = (full_galley.size().y + pad_y * 2.0).min(media_rect.height() * 0.45);
        let cap_rect = Rect::from_min_max(
            pos2(media_rect.left() + 12.0, media_rect.bottom() - 8.0 - box_h),
            pos2(media_rect.right() - 12.0, media_rect.bottom() - 8.0),
        );
        ui.painter().rect_filled(
            cap_rect,
            CornerRadius::same(10),
            Color32::from_black_alpha(180),
        );
        let inner = cap_rect.shrink2(vec2(pad_x, pad_y));
        let pos = pos2(
            inner.center().x - full_galley.rect.center().x,
            inner.center().y - full_galley.size().y * 0.5 - full_galley.rect.min.y,
        );
        ui.painter()
            .with_clip_rect(inner)
            .galley(pos, full_galley, Color32::WHITE);
        return;
    }

    let toggle_h = 26.0;
    if !*expanded {
        let preview = crate::bidi::layout_job(ui, make_job(text_w, Some(max_collapsed_rows)));
        let box_h = (preview.size().y + toggle_h + pad_y * 2.0 + 4.0)
            .min(media_rect.height() * 0.45);
        let cap_rect = Rect::from_min_max(
            pos2(media_rect.left() + 12.0, media_rect.bottom() - 8.0 - box_h),
            pos2(media_rect.right() - 12.0, media_rect.bottom() - 8.0),
        );
        ui.painter().rect_filled(
            cap_rect,
            CornerRadius::same(10),
            Color32::from_black_alpha(190),
        );
        let inner = cap_rect.shrink2(vec2(pad_x, pad_y));
        let text_area = Rect::from_min_max(
            inner.min,
            pos2(inner.right(), (inner.bottom() - toggle_h - 4.0).max(inner.top() + line_h)),
        );
        let pos = pos2(
            text_area.center().x - preview.rect.center().x,
            text_area.top() - preview.rect.min.y,
        );
        ui.painter()
            .with_clip_rect(text_area)
            .galley(pos, preview, Color32::WHITE);

        let toggle_rect = Rect::from_min_max(
            pos2(inner.left(), inner.bottom() - toggle_h),
            inner.max,
        );
        let lbl = gettext(locale, "Show more");
        let lbl_galley = crate::bidi::layout_job(ui, egui::text::LayoutJob::simple_singleline(lbl.into_owned(), theme::semibold(12.0), Color32::WHITE));
        let pill_w = (lbl_galley.size().x + 22.0).min(toggle_rect.width());
        let pill = Rect::from_center_size(toggle_rect.center(), vec2(pill_w, 22.0));
        let resp = ui
            .interact(pill, ui.scope_id().with((id_salt, "cap-more", entry_id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let bg = if resp.hovered() {
            Color32::from_white_alpha(48)
        } else {
            Color32::from_white_alpha(28)
        };
        ui.painter().rect_filled(pill, CornerRadius::same(11), bg);
        ui.painter().galley(
            pos2(
                pill.center().x - lbl_galley.rect.center().x,
                pill.center().y - lbl_galley.size().y * 0.5 - lbl_galley.rect.min.y,
            ),
            lbl_galley,
            Color32::WHITE,
        );
        if resp.clicked() {
            *expanded = true;
        }
    } else {
        let max_expanded_h = (media_rect.height() * 0.65).max(120.0);
        let scroll_w = (text_w - 14.0).max(60.0);
        let scroll_galley = crate::bidi::layout_job(ui, make_job(scroll_w, None));
        let desired_h = scroll_galley.size().y + toggle_h + pad_y * 2.0 + 8.0;
        let box_h = desired_h.min(max_expanded_h);
        let cap_rect = Rect::from_min_max(
            pos2(media_rect.left() + 12.0, media_rect.bottom() - 8.0 - box_h),
            pos2(media_rect.right() - 12.0, media_rect.bottom() - 8.0),
        );
        ui.painter().rect_filled(
            cap_rect,
            CornerRadius::same(12),
            Color32::from_black_alpha(215),
        );
        let inner = cap_rect.shrink2(vec2(pad_x, pad_y));
        let text_area = Rect::from_min_max(
            inner.min,
            pos2(inner.right(), (inner.bottom() - toggle_h - 6.0).max(inner.top() + line_h)),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_area)
                .layout(Layout::top_down(Align::Center)),
        );
        child.set_clip_rect(text_area);
        egui::ScrollArea::vertical()
            .id_salt((id_salt, "cap-scroll", entry_id))
            .max_height(text_area.height())
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    vec2(text_area.width() - 12.0, scroll_galley.size().y + 4.0),
                    Sense::hover(),
                );
                let pos = pos2(
                    rect.center().x - scroll_galley.rect.center().x,
                    rect.top() - scroll_galley.rect.min.y,
                );
                ui.painter().galley(pos, scroll_galley, Color32::WHITE);
            });

        let toggle_rect = Rect::from_min_max(
            pos2(inner.left(), inner.bottom() - toggle_h),
            inner.max,
        );
        let lbl = gettext(locale, "Show less");
        let lbl_galley = crate::bidi::layout_job(ui, egui::text::LayoutJob::simple_singleline(lbl.into_owned(), theme::semibold(12.0), Color32::WHITE));
        let pill_w = (lbl_galley.size().x + 22.0).min(toggle_rect.width());
        let pill = Rect::from_center_size(toggle_rect.center(), vec2(pill_w, 22.0));
        let resp = ui
            .interact(pill, ui.scope_id().with((id_salt, "cap-less", entry_id)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let bg = if resp.hovered() {
            Color32::from_white_alpha(48)
        } else {
            Color32::from_white_alpha(28)
        };
        ui.painter().rect_filled(pill, CornerRadius::same(11), bg);
        ui.painter().galley(
            pos2(
                pill.center().x - lbl_galley.rect.center().x,
                pill.center().y - lbl_galley.size().y * 0.5 - lbl_galley.rect.min.y,
            ),
            lbl_galley,
            Color32::WHITE,
        );
        if resp.clicked() {
            *expanded = false;
        }
    }
}

/// Seamless right-hand Status viewer & creation stage rendered inside `CentralPanel`
/// when `app.page == Page::Status`.
pub fn statuses_stage(app: &mut App, ui: &mut egui::Ui) {
    // 1. If the user is actively creating a Text or Photo/Video status, show the Studio!
    match &app.gb.status_creator {
        crate::gb::StatusCreatorMode::Text => {
            status_text_studio(app, ui);
            return;
        }
        crate::gb::StatusCreatorMode::Media(_) => {
            status_media_studio(app, ui);
            return;
        }
        crate::gb::StatusCreatorMode::Closed => {}
    }

    let locale = app.locale;
    let palette = app.palette;
    let ctx = ui.ctx().clone();
    let anonymous = app.settings.gb.anonymous_status_view
        || app.settings.gb.ghost_mode
        || app.settings.gb.hide_second_tick;
    let groups = collect_status_groups(app);

    if let Some(sel) = app.gb.status_selected.as_deref()
        && !groups.flat.iter().any(|(_, _, id)| id == sel)
    {
        app.gb.status_selected = None;
    }

    let current_flat_idx = app
        .gb
        .status_selected
        .as_deref()
        .and_then(|sel| groups.flat.iter().position(|(_, _, id)| id == sel));

    let Some(f_idx) = current_flat_idx else {
        // Official WhatsApp Desktop Status idle stage with 2 clean creation entry points
        ui.vertical_centered(|ui| {
            let h = ui.available_height();
            ui.add_space((h * 0.28).max(40.0));
            let circle = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover()).0;
            ui.painter()
                .circle_filled(circle.center(), 32.0, palette.surface);
            theme::paint_icon(ui, Icon::CircleCheck, circle, 30.0, palette.secondary);
            ui.add_space(16.0);
            theme::text(
                ui,
                gettext(locale, "Share status updates"),
                theme::semibold(22.0),
                palette.text,
            );
            ui.add_space(8.0);
            theme::text(
                ui,
                gettext(locale, "Click on a contact to view their status updates."),
                theme::regular(14.0),
                palette.secondary,
            );
            ui.add_space(22.0);
            let (btn_row_rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
            super::image_editor::paint_centered_bar(
                ui,
                btn_row_rect,
                "status-idle-buttons",
                |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::Image),
                        &gettext(locale, "Photos & videos"),
                        true,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::GbPickStatusMediaDraft);
                    }
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::Pencil),
                        &gettext(locale, "Text"),
                        false,
                    )
                    .clicked()
                    {
                        app.gb.status_selected = None;
                        app.gb.status_privacy_open = false;
                        app.gb.status_creator = crate::gb::StatusCreatorMode::Text;
                    }
                },
            );
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                let note = gettext(locale, "Status updates are end-to-end encrypted");
                let text_w = note.len() as f32 * 6.2 + 20.0;
                ui.add_space(((ui.available_width() - text_w) / 2.0).max(0.0));
                theme::icon(ui, Icon::Lock, 12.5, palette.dim);
                theme::text(ui, note, theme::regular(12.0), palette.dim);
            });
        });
        return;
    };

    // Active story view rendered right inside the CentralPanel (no modal takeover!)
    let stage_rect = ui.available_rect_before_wrap();
    ui.painter()
        .rect_filled(stage_rect, 0.0, Color32::from_rgb(11, 14, 17));

    let reply_id = egui::Id::unique("gb-status-reply-input");
    let reply_focused = ctx.memory(|m| m.has_focus(reply_id));
    let mut step_prev = false;
    let mut step_next = false;
    let mut toggle_pause = false;
    let mut close_story = false;

    if !reply_focused {
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            step_prev = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            step_next = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            toggle_pause = true;
        }
    }

    let (s_idx, i_idx, _) = groups.flat[f_idx].clone();
    let sender = &groups.sender_order[s_idx];
    let contact_list = &groups.by_sender[sender];
    let entry = &contact_list[i_idx];
    let our_ids: Vec<String> = app.me.iter().chain(app.me_lid.iter()).cloned().collect();
    let is_own = our_ids.iter().any(|me| me == sender);
    let who = if is_own {
        gettext(locale, "My status").into_owned()
    } else {
        entry
            .sender_name
            .clone()
            .unwrap_or_else(|| app.display_name(sender))
    };
    let picture = app.avatar(sender);
    let watching = !is_own
        && app
            .settings
            .gb
            .notify_status_contacts
            .iter()
            .any(|id| id == sender);

    const STORY_SECS: f32 = 6.0;
    let image_loading = entry.kind == StatusKind::Image
        && entry.media_path.as_ref().is_some_and(|p| p.exists())
        && matches!(
            super::widgets::file_image(ui, entry.media_path.as_ref().unwrap())
                .load_for_size(&ctx, vec2(400.0, 400.0)),
            Ok(egui::load::TexturePoll::Pending { .. })
        );
    let story_progress = if entry.kind == StatusKind::Video {
        let video_key = format!("status-video-{}", entry.id);
        app.video
            .status(&video_key)
            .and_then(|st| {
                let total = st.total.as_secs_f32();
                (total > 0.05).then_some((st.position.as_secs_f32() / total).clamp(0.0, 1.0))
            })
            .unwrap_or(0.0)
    } else {
        let now = std::time::Instant::now();
        let effectively_paused = app.gb.status_story_paused
            || reply_focused
            || app.gb.status_text_expanded
            || (is_own && app.gb.status_viewers_open)
            || image_loading;
        if effectively_paused {
            app.gb.status_story_last_tick = None;
        } else {
            if let Some(prev) = app.gb.status_story_last_tick {
                let dt = now.saturating_duration_since(prev).as_secs_f32().min(0.25);
                app.gb.status_story_elapsed = (app.gb.status_story_elapsed + dt).min(STORY_SECS);
            }
            app.gb.status_story_last_tick = Some(now);
            if app.gb.status_story_elapsed >= STORY_SECS {
                step_next = true;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        (app.gb.status_story_elapsed / STORY_SECS).clamp(0.0, 1.0)
    };
    if !reply_focused && ctx.input(|i| i.key_pressed(egui::Key::Space) && !i.modifiers.any()) {
        toggle_pause = true;
    }

    let content_w = (stage_rect.width() - 120.0).clamp(280.0, 620.0);
    let content_x = stage_rect.center().x - content_w / 2.0;

    // 1. Top Segmented Progress Bar
    let bar_y = stage_rect.top() + 16.0;
    let seg_count = contact_list.len().max(1);
    let seg_gap = 5.0;
    let seg_w = (content_w - seg_gap * (seg_count.saturating_sub(1) as f32)) / seg_count as f32;
    for (seg, seg_entry) in contact_list.iter().enumerate() {
        let x = content_x + seg as f32 * (seg_w + seg_gap);
        let seg_rect = Rect::from_min_size(pos2(x, bar_y), vec2(seg_w, 3.5));
        ui.painter()
            .rect_filled(seg_rect, 2.0, Color32::from_white_alpha(65));
        let fill = if seg < i_idx {
            1.0
        } else if seg == i_idx {
            story_progress
        } else {
            0.0
        };
        if fill > 0.0 {
            let filled_rect = Rect::from_min_size(seg_rect.min, vec2(seg_w * fill, 3.5));
            ui.painter().rect_filled(filled_rect, 2.0, Color32::WHITE);
        }
        let hit = ui.interact(
            seg_rect.expand2(vec2(0.0, 6.0)),
            ui.scope_id().with(("status-pane-seg", &entry.sender, seg)),
            Sense::click(),
        );
        if hit.clicked() {
            select_status_entry(app, seg_entry.id.clone());
        }
    }

    // 2. Story Header
    let header_rect = Rect::from_min_size(pos2(content_x, bar_y + 12.0), vec2(content_w, 46.0));
    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(header_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let (av_rect, _) = header_ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
    super::widgets::paint_avatar(
        &header_ui,
        &palette,
        av_rect,
        &who,
        sender,
        picture.as_deref(),
    );
    header_ui.add_space(6.0);
    header_ui.vertical(|ui| {
        ui.horizontal(|ui| {
            theme::text(ui, &who, theme::semibold(14.0), Color32::WHITE);
            if anonymous {
                Frame::new()
                    .fill(palette.accent.gamma_multiply(0.28))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(6, 1))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            gettext(locale, "Anonymous"),
                            theme::medium(10.5),
                            Color32::from_rgb(160, 245, 195),
                        );
                    });
            }
            if entry.deleted_by_sender {
                Frame::new()
                    .fill(palette.danger.gamma_multiply(0.32))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(6, 1))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            gettext(locale, "Deleted by sender"),
                            theme::medium(10.5),
                            Color32::from_rgb(255, 185, 185),
                        );
                    });
            }
        });
        theme::text(
            ui,
            crate::gb::format_local_short(entry.timestamp),
            theme::regular(11.5),
            Color32::from_white_alpha(180),
        );
    });
    header_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if theme::icon_button(
            ui,
            Icon::X,
            18.0,
            Color32::from_white_alpha(200),
            Color32::WHITE,
            &gettext(locale, "Close"),
        )
        .clicked()
        {
            close_story = true;
        }
        let pause_tip = if app.gb.status_story_paused {
            gettext(locale, "Resume")
        } else {
            gettext(locale, "Pause")
        };
        if theme::icon_button(
            ui,
            if app.gb.status_story_paused {
                Icon::Play
            } else {
                Icon::Pause
            },
            17.0,
            Color32::from_white_alpha(200),
            Color32::WHITE,
            &pause_tip,
        )
        .clicked()
        {
            toggle_pause = true;
        }
        if is_own
            && theme::icon_button(
                ui,
                Icon::Trash,
                17.0,
                Color32::from_white_alpha(200),
                palette.danger,
                &gettext(locale, "Delete status"),
            )
            .clicked()
        {
            app.actions.push(Action::GbDeleteStatus(entry.id.clone()));
        }
        let resharing_now = app.gb.pending_reshare_status_id.as_deref() == Some(entry.id.as_str());
        if resharing_now {
            let (sr, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            theme::paint_spinner(ui, sr, 15.0, palette.accent);
        } else if theme::icon_button(
            ui,
            Icon::Forward,
            17.0,
            Color32::from_white_alpha(200),
            palette.accent,
            &gettext(locale, "Reshare to my status"),
        )
        .clicked()
        {
            app.actions.push(Action::GbReshareStatus(entry.id.clone()));
        }
        if entry.media_path.is_some()
            && theme::icon_button(
                ui,
                Icon::Download,
                17.0,
                Color32::from_white_alpha(200),
                Color32::WHITE,
                &gettext(locale, "Download status"),
            )
            .clicked()
        {
            app.actions.push(Action::GbSaveStatus(entry.id.clone()));
        }
        if !is_own
            && theme::icon_button(
                ui,
                Icon::EyeOff,
                16.0,
                Color32::from_white_alpha(200),
                Color32::WHITE,
                &gettext(locale, "Hide status updates from this contact"),
            )
            .clicked()
        {
            app.actions.push(Action::GbSetStatusMute {
                chat: sender.clone(),
                muted: true,
            });
        }
        let bell_tip = if watching {
            gettext(locale, "Stop watching this contact's statuses")
        } else {
            gettext(locale, "Notify when this contact posts a status")
        };
        if theme::icon_button(
            ui,
            if watching { Icon::Bell } else { Icon::BellOff },
            16.0,
            if watching {
                palette.accent
            } else {
                Color32::from_white_alpha(180)
            },
            Color32::WHITE,
            &bell_tip,
        )
        .clicked()
        {
            app.actions
                .push(Action::GbToggleWatchStatus(sender.clone()));
        }
    });

    // 3. Center Media Canvas
    let media_top = header_rect.bottom() + 10.0;
    let reply_bar_h = 104.0;
    let media_bottom = (stage_rect.bottom() - reply_bar_h - 10.0).max(media_top + 80.0);
    let media_rect = Rect::from_min_max(
        pos2(content_x, media_top),
        pos2(content_x + content_w, media_bottom),
    );
    let draw_unavailable = |ui: &mut egui::Ui, rect: Rect, msg: &str| {
        let mut err_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Center)),
        );
        err_ui.add_space((rect.height() * 0.4).max(16.0));
        theme::icon(
            &mut err_ui,
            Icon::CircleAlert,
            32.0,
            Color32::from_white_alpha(140),
        );
        err_ui.add_space(8.0);
        theme::text(
            &mut err_ui,
            msg,
            theme::regular(13.5),
            Color32::from_white_alpha(180),
        );
    };

    match entry.kind {
        StatusKind::Image => match &entry.media_path {
            Some(path) if path.exists() => {
                let img = super::widgets::file_image(ui, path);
                match img.load_for_size(&ctx, media_rect.size()) {
                    Ok(egui::load::TexturePoll::Ready { texture }) => {
                        let scale = (media_rect.width() / texture.size.x)
                            .min(media_rect.height() / texture.size.y);
                        let fit = Rect::from_center_size(media_rect.center(), texture.size * scale);
                        img.corner_radius(CornerRadius::same(10)).paint_at(ui, fit);
                        if ui
                            .interact(
                                fit,
                                ui.scope_id().with(("status-pane-img", &entry.id)),
                                Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            toggle_pause = true;
                        }
                        if app.gb.status_story_paused {
                            let badge = Rect::from_center_size(fit.center(), Vec2::splat(52.0));
                            ui.painter().circle_filled(
                                badge.center(),
                                26.0,
                                Color32::from_black_alpha(145),
                            );
                            theme::paint_icon(ui, Icon::Pause, badge, 22.0, Color32::WHITE);
                        }
                    }
                    Ok(egui::load::TexturePoll::Pending { .. }) => {
                        theme::paint_spinner(
                            ui,
                            Rect::from_center_size(media_rect.center(), Vec2::splat(28.0)),
                            28.0,
                            Color32::WHITE,
                        );
                    }
                    Err(_) => {
                        draw_unavailable(ui, media_rect, &gettext(locale, "Media unavailable"))
                    }
                }
            }
            _ => draw_unavailable(ui, media_rect, &gettext(locale, "Media unavailable")),
        },
        StatusKind::Video => match &entry.media_path {
            Some(path) if path.exists() => {
                let video_key = format!("status-video-{}", entry.id);
                let already_started =
                    app.gb.status_video_started.as_deref() == Some(video_key.as_str());
                let failed = app.gb.status_video_failed.as_deref() == Some(video_key.as_str());
                if !already_started && !failed && !app.gb.status_story_paused {
                    app.gb.status_video_started = Some(video_key.clone());
                    app.video.toggle(&video_key, path);
                }
                app.video.saw(&video_key);
                let vstatus = app.video.status(&video_key);
                if already_started && !failed && vstatus.is_none() && !app.gb.status_story_paused {
                    step_next = true;
                }
                if let Some(frame) = vstatus.as_ref().and_then(|s| s.frame.clone()) {
                    let fsize = frame.resolution_vec2();
                    let scale = (media_rect.width() / fsize.x.max(1.0))
                        .min(media_rect.height() / fsize.y.max(1.0));
                    let fit = Rect::from_center_size(media_rect.center(), fsize * scale);
                    ui.painter().image(
                        frame.id(),
                        fit,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    if ui
                        .interact(
                            fit,
                            ui.scope_id().with(("status-pane-vid", &entry.id)),
                            Sense::click(),
                        )
                        .clicked()
                    {
                        app.video.toggle(&video_key, path);
                        app.gb.status_story_paused = !app.gb.status_story_paused;
                    }
                    let vol_pill = Rect::from_min_size(
                        pos2(fit.right() - 108.0, fit.top() + 10.0),
                        vec2(98.0, 28.0),
                    );
                    ui.painter()
                        .rect_filled(vol_pill, 14.0, Color32::from_black_alpha(150));
                    let mute_rect = Rect::from_min_size(vol_pill.min, Vec2::splat(28.0));
                    let muted = app.video.muted();
                    let effective_vol = app.video.effective_volume();
                    theme::paint_icon(
                        ui,
                        if muted || effective_vol <= 0.001 {
                            Icon::VolumeX
                        } else {
                            Icon::Volume2
                        },
                        mute_rect,
                        15.0,
                        Color32::WHITE,
                    );
                    if ui
                        .interact(
                            mute_rect,
                            ui.scope_id().with(("status-pane-mute", &entry.id)),
                            Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        app.video.toggle_mute();
                    }
                    let vrect = Rect::from_min_max(
                        pos2(mute_rect.right() + 2.0, vol_pill.top() + 4.0),
                        pos2(vol_pill.right() - 10.0, vol_pill.bottom() - 4.0),
                    );
                    let vresp = ui
                        .interact(
                            vrect,
                            ui.scope_id().with(("status-pane-vol", &entry.id)),
                            Sense::click_and_drag(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let mut shown_vol = effective_vol;
                    if (vresp.clicked() || vresp.dragged())
                        && let Some(pointer) = vresp.interact_pointer_pos()
                    {
                        let next = ((pointer.x - vrect.left()) / vrect.width()).clamp(0.0, 1.0);
                        shown_vol = next;
                        app.video.set_volume(next);
                    }
                    let vline = Rect::from_center_size(vrect.center(), vec2(vrect.width(), 3.0));
                    ui.painter()
                        .rect_filled(vline, 1.5, Color32::from_white_alpha(90));
                    let knob_x = vline.left() + shown_vol * vline.width();
                    ui.painter().rect_filled(
                        Rect::from_min_max(vline.min, pos2(knob_x, vline.bottom())),
                        1.5,
                        palette.accent,
                    );
                    ui.painter()
                        .circle_filled(pos2(knob_x, vline.center().y), 4.5, Color32::WHITE);
                } else if !failed {
                    let mut load_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(media_rect)
                            .layout(Layout::top_down(Align::Center)),
                    );
                    load_ui.add_space((media_rect.height() * 0.42).max(16.0));
                    theme::spinner(&mut load_ui, 28.0, Color32::WHITE);
                    load_ui.add_space(10.0);
                    theme::text(
                        &mut load_ui,
                        gettext(locale, "Loading video…"),
                        theme::regular(13.0),
                        Color32::from_white_alpha(180),
                    );
                } else {
                    let mut err_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(media_rect)
                            .layout(Layout::top_down(Align::Center)),
                    );
                    err_ui.add_space((media_rect.height() * 0.38).max(16.0));
                    theme::icon(
                        &mut err_ui,
                        Icon::CircleAlert,
                        32.0,
                        Color32::from_white_alpha(140),
                    );
                    err_ui.add_space(8.0);
                    theme::text(
                        &mut err_ui,
                        gettext(locale, "Media unavailable"),
                        theme::regular(13.5),
                        Color32::from_white_alpha(180),
                    );
                    err_ui.add_space(10.0);
                    if theme::soft_button(
                        &mut err_ui,
                        &palette,
                        Some(Icon::Play),
                        &gettext(locale, "Open in external player"),
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::OpenFile(path.clone()));
                    }
                }
            }
            _ => draw_unavailable(ui, media_rect, &gettext(locale, "Media unavailable")),
        },
        StatusKind::Text => {
            if paint_status_text_card(
                ui,
                media_rect,
                entry,
                &mut app.gb.status_text_expanded,
                app.gb.status_story_paused,
                locale,
                "status-pane-text",
            ) {
                toggle_pause = true;
            }
        }
    }

    // Caption overlay
    if entry.kind != StatusKind::Text
        && let Some(caption) = entry.text.as_deref().filter(|t| !t.trim().is_empty())
    {
        paint_status_caption_overlay(
            ui,
            media_rect,
            &entry.id,
            caption,
            &mut app.gb.status_text_expanded,
            locale,
            "status-pane-cap",
        );
    }

    // 4. Prev / Next Arrows
    if f_idx > 0 {
        let left_btn = Rect::from_center_size(
            pos2(stage_rect.left() + 34.0, media_rect.center().y),
            Vec2::splat(42.0),
        );
        ui.painter()
            .circle_filled(left_btn.center(), 21.0, Color32::from_white_alpha(32));
        theme::paint_icon(ui, Icon::ChevronLeft, left_btn, 22.0, Color32::WHITE);
        if ui
            .interact(
                left_btn,
                ui.scope_id().with("gb-status-pane-prev"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            step_prev = true;
        }
    }
    if f_idx + 1 < groups.flat.len() {
        let right_btn = Rect::from_center_size(
            pos2(stage_rect.right() - 34.0, media_rect.center().y),
            Vec2::splat(42.0),
        );
        ui.painter()
            .circle_filled(right_btn.center(), 21.0, Color32::from_white_alpha(32));
        theme::paint_icon(ui, Icon::ChevronRight, right_btn, 22.0, Color32::WHITE);
        if ui
            .interact(
                right_btn,
                ui.scope_id().with("gb-status-pane-next"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            step_next = true;
        }
    }

    // 5. Bottom bar: viewer drawer for own status, or Quick Reactions & Reply Bar for contacts
    if is_own {
        let viewer_count = entry.viewers.len();
        let pill_label =
            gettext(locale, "Viewed by {count}").replace("{count}", &viewer_count.to_string());
        let pill_area = Rect::from_min_max(
            pos2(content_x, stage_rect.bottom() - 56.0),
            pos2(content_x + content_w, stage_rect.bottom() - 14.0),
        );
        let mut pill_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(pill_area)
                .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
        );
        let toggle_resp = Frame::new()
            .fill(Color32::from_white_alpha(28))
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(48)))
            .corner_radius(CornerRadius::same(18))
            .inner_margin(Margin::symmetric(14, 7))
            .show(&mut pill_ui, |ui| {
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::Eye, 15.0, Color32::WHITE);
                    ui.add_space(4.0);
                    theme::text(ui, &pill_label, theme::medium(13.0), Color32::WHITE);
                });
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if toggle_resp.clicked() {
            app.gb.status_viewers_open = !app.gb.status_viewers_open;
        }

        if app.gb.status_viewers_open {
            let drawer_h = 260.0_f32.min((stage_rect.height() - 140.0).max(120.0));
            let drawer_rect = Rect::from_min_max(
                pos2(content_x, stage_rect.bottom() - 62.0 - drawer_h),
                pos2(content_x + content_w, stage_rect.bottom() - 62.0),
            );
            let mut drawer_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(drawer_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            Frame::new()
                .fill(Color32::from_black_alpha(228))
                .stroke(Stroke::new(1.0, Color32::from_white_alpha(42)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(14))
                .show(&mut drawer_ui, |ui| {
                    ui.set_min_size(vec2(
                        (drawer_rect.width() - 28.0).max(160.0),
                        (drawer_rect.height() - 28.0).max(80.0),
                    ));
                    ui.horizontal(|ui| {
                        theme::text(ui, &pill_label, theme::semibold(13.5), Color32::WHITE);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(
                                ui,
                                Icon::X,
                                15.0,
                                Color32::from_white_alpha(190),
                                Color32::WHITE,
                                &gettext(locale, "Close"),
                            )
                            .clicked()
                            {
                                app.gb.status_viewers_open = false;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if entry.viewers.is_empty() {
                        theme::text(
                            ui,
                            gettext(locale, "No views yet"),
                            theme::regular(13.0),
                            Color32::from_white_alpha(160),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt(("gb-status-pane-viewers-scroll", &entry.id))
                            .max_height((drawer_h - 68.0).max(60.0))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for viewer in &entry.viewers {
                                    let v_name = viewer
                                        .name
                                        .clone()
                                        .unwrap_or_else(|| app.display_name(&viewer.id));
                                    let v_pic = app.avatar(&viewer.id);
                                    ui.horizontal(|ui| {
                                        let (av_rect, _) = ui
                                            .allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                                        super::widgets::paint_avatar(
                                            ui,
                                            &palette,
                                            av_rect,
                                            &v_name,
                                            &viewer.id,
                                            v_pic.as_deref(),
                                        );
                                        ui.add_space(4.0);
                                        theme::text(
                                            ui,
                                            &v_name,
                                            theme::medium(13.0),
                                            Color32::WHITE,
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                theme::text(
                                                    ui,
                                                    crate::gb::format_local_short(viewer.viewed_at),
                                                    theme::regular(11.5),
                                                    Color32::from_white_alpha(160),
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(4.0);
                                }
                            });
                    }
                });
        }
    } else {
        let reply_area = Rect::from_min_max(
            pos2(content_x, stage_rect.bottom() - reply_bar_h),
            pos2(content_x + content_w, stage_rect.bottom() - 12.0),
        );
        let mut reply_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(reply_area)
                .layout(Layout::top_down(Align::Min)),
        );
        reply_ui.horizontal(|ui| {
            let reactions = ["😂", "😮", "😍", "😢", "👏", "🔥"];
            let btn_size = 34.0;
            let gap = 8.0;
            ui.spacing_mut().item_spacing.x = gap;
            let row_w = reactions.len() as f32 * btn_size
                + (reactions.len().saturating_sub(1)) as f32 * gap;
            let lead = ((content_w - row_w) / 2.0 - gap).max(0.0);
            if lead > 0.0 {
                ui.add_space(lead);
            }
            for emoji in reactions {
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new(emoji).size(18.0))
                            .min_size(Vec2::splat(btn_size))
                            .fill(Color32::from_white_alpha(22))
                            .corner_radius(CornerRadius::same(17)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.actions.push(Action::GbReplyStatus {
                        sender: sender.clone(),
                        status_id: entry.id.clone(),
                        text: emoji.to_owned(),
                    });
                }
            }
        });
        reply_ui.add_space(8.0);
        let send_size = 40.0;
        let input_row_rect = reply_ui
            .allocate_exact_size(vec2(content_w, send_size), Sense::hover())
            .0;
        let mut input_row = reply_ui.new_child(
            egui::UiBuilder::new()
                .max_rect(input_row_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        input_row.spacing_mut().item_spacing.x = 10.0;
        let pill_w = (content_w - send_size - 10.0).max(160.0);
        let mut enter_pressed = false;
        let liked = entry.liked;
        let heart_fill = if liked {
            palette.accent
        } else {
            Color32::from_white_alpha(26)
        };
        let heart_hover = if liked {
            palette.accent_hover
        } else {
            Color32::from_white_alpha(46)
        };
        let heart_fg = if liked {
            palette.on_accent
        } else {
            Color32::WHITE
        };
        let heart_tip = if liked {
            gettext(locale, "Unlike status")
        } else {
            gettext(locale, "Like status")
        };
        if theme::circle_button(
            &mut input_row,
            Icon::Heart,
            send_size,
            heart_fill,
            heart_hover,
            heart_fg,
            heart_tip.as_ref(),
        )
        .clicked()
        {
            app.actions.push(Action::GbLikeStatus {
                sender: sender.clone(),
                status_id: entry.id.clone(),
                like: !liked,
            });
        }
        let pill_w = (pill_w - send_size - 8.0).max(120.0);
        Frame::new()
            .fill(Color32::from_white_alpha(26))
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(40)))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(14, 9))
            .show(&mut input_row, |ui| {
                ui.set_min_size(vec2((pill_w - 28.0).max(120.0), 20.0));
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut app.gb.status_reply_draft)
                        .id(reply_id)
                        .frame(Frame::NONE)
                        .hint_text(theme::hint_text(
                            ui,
                            gettext(locale, "Reply to status…").as_ref(),
                            theme::regular(14.0),
                            Color32::from_white_alpha(150),
                        ))
                        .desired_width((pill_w - 28.0).max(120.0))
                        .font(theme::regular(14.0))
                        .text_color(Color32::WHITE),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    enter_pressed = true;
                }
            });
        let send_clicked = theme::circle_button(
            &mut input_row,
            Icon::Send,
            send_size,
            palette.accent,
            palette.accent_hover,
            palette.on_accent,
            &gettext(locale, "Send"),
        )
        .clicked();
        if (enter_pressed || send_clicked) && !app.gb.status_reply_draft.trim().is_empty() {
            let text = std::mem::take(&mut app.gb.status_reply_draft);
            app.actions.push(Action::GbReplyStatus {
                sender: sender.clone(),
                status_id: entry.id.clone(),
                text,
            });
        }
    }

    if toggle_pause {
        app.gb.status_story_paused = !app.gb.status_story_paused;
        if entry.kind == StatusKind::Video
            && let Some(path) = &entry.media_path
        {
            let video_key = format!("status-video-{}", entry.id);
            app.video.toggle(&video_key, path);
        } else if app.gb.status_story_paused {
            app.gb.status_story_last_tick = None;
        } else {
            app.gb.status_story_last_tick = Some(std::time::Instant::now());
        }
    }
    if step_prev && f_idx > 0 {
        select_status_entry(app, groups.flat[f_idx - 1].2.clone());
    }
    if step_next {
        if f_idx + 1 < groups.flat.len() {
            select_status_entry(app, groups.flat[f_idx + 1].2.clone());
        } else {
            app.video.stop();
            app.gb.status_selected = None;
        }
    }
    if close_story {
        app.video.stop();
        app.gb.status_video_started = None;
        app.gb.status_video_failed = None;
        app.gb.status_selected = None;
        app.gb.status_reply_draft.clear();
    }
}

/// Audience/privacy selector shown when publishing a WhatsApp Status:
/// Phone default, My contacts, My contacts except..., or Only share with...
/// Picks a balanced font size for a Text Status based on character count and line breaks.
fn status_text_font_size(text: &str) -> f32 {
    let chars = text.chars().count();
    let lines = text.lines().count();
    if chars <= 45 && lines <= 2 {
        28.0
    } else if chars <= 115 && lines <= 4 {
        23.0
    } else if chars <= 240 && lines <= 7 {
        19.0
    } else {
        16.5
    }
}

/// Paints a Text Status card inside `media_rect` with BiDi-aware shaping, strict box clipping,
/// dynamic scaling, and long-text truncation ("Show more" -> scrollable expanded view).
/// Returns `true` if the user clicked the card background to pause/resume.
fn paint_status_text_card(
    ui: &mut egui::Ui,
    media_rect: Rect,
    entry: &crate::gb::StatusEntry,
    expanded: &mut bool,
    paused: bool,
    locale: crate::i18n::Locale,
    id_salt: &str,
) -> bool {
    let bg_color = entry
        .background_argb
        .map(argb_to_color32)
        .unwrap_or_else(|| {
            let hash = entry
                .id
                .bytes()
                .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
            let palette = crate::gb::STATUS_TEXT_BACKGROUNDS;
            argb_to_color32(palette[hash % palette.len()].0)
        });
    ui.painter()
        .rect_filled(media_rect, CornerRadius::same(14), bg_color);

    let txt = entry.text.as_deref().unwrap_or("").trim();
    let pad_x = (media_rect.width() * 0.08).clamp(22.0, 42.0);
    let pad_y = (media_rect.height() * 0.06).clamp(18.0, 32.0);
    let inner_rect = media_rect.shrink2(vec2(pad_x, pad_y));
    if inner_rect.width() <= 20.0 || inner_rect.height() <= 20.0 {
        return false;
    }

    let font_size = status_text_font_size(txt);
    let line_h = font_size * 1.42;
    let inner_w = inner_rect.width();

    let make_job = |max_w: f32, max_rows: Option<usize>| {
        let mut job = egui::text::LayoutJob::single_section(
            txt.to_owned(),
            egui::text::TextFormat {
                font_id: status_font_id(entry.font, font_size),
                color: Color32::WHITE,
                line_height: Some(line_h),
                ..Default::default()
            },
        );
        job.halign = Align::Center;
        job.wrap.max_width = max_w.max(60.0);
        job.wrap.break_anywhere = false;
        if let Some(rows) = max_rows {
            job.wrap.max_rows = rows.max(1);
            job.wrap.overflow_character = Some('…');
        }
        job
    };

    let full_galley = crate::bidi::layout_job(ui, make_job(inner_w, None));
    let toggle_bar_h = 38.0;
    let max_collapsed_h = (inner_rect.height() - toggle_bar_h - 12.0).max(line_h * 2.0);
    let max_collapsed_rows = ((max_collapsed_h / line_h).floor() as usize).clamp(2, 7);
    let overflows = full_galley.size().y > inner_rect.height() - 8.0
        || (full_galley.rows.len() > max_collapsed_rows
            && full_galley.size().y > max_collapsed_h * 0.62);

    let paint_paused_pill = |ui: &egui::Ui| {
        if paused {
            let badge = Rect::from_min_size(
                pos2(media_rect.right() - 42.0, media_rect.bottom() - 42.0),
                Vec2::splat(30.0),
            );
            ui.painter()
                .circle_filled(badge.center(), 15.0, Color32::from_black_alpha(120));
            theme::paint_icon(ui, Icon::Pause, badge, 13.0, Color32::WHITE);
        }
    };

    if !overflows {
        *expanded = false;
        let clipped = ui.painter().with_clip_rect(inner_rect);
        let y = inner_rect.center().y - full_galley.size().y * 0.5;
        let x = inner_rect.center().x - full_galley.rect.center().x;
        clipped.galley(pos2(x, y - full_galley.rect.min.y), full_galley, Color32::WHITE);
        let clicked = ui
            .interact(
                media_rect,
                ui.scope_id().with((id_salt, &entry.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
        paint_paused_pill(ui);
        return clicked;
    }

    let toggle_rect = Rect::from_min_max(
        pos2(inner_rect.left(), inner_rect.bottom() - toggle_bar_h),
        inner_rect.max,
    );
    let text_area = Rect::from_min_max(
        inner_rect.min,
        pos2(inner_rect.right(), (toggle_rect.top() - 8.0).max(inner_rect.top() + line_h)),
    );

    let mut clicked_bg = false;
    if !*expanded {
        let preview_galley =
            crate::bidi::layout_job(ui, make_job(inner_w, Some(max_collapsed_rows)));
        let clipped = ui.painter().with_clip_rect(text_area);
        let y = (text_area.center().y - preview_galley.size().y * 0.5).max(text_area.top());
        let x = text_area.center().x - preview_galley.rect.center().x;
        clipped.galley(
            pos2(x, y - preview_galley.rect.min.y),
            preview_galley,
            Color32::WHITE,
        );
        clicked_bg = ui
            .interact(
                text_area,
                ui.scope_id().with((id_salt, "collapsed", &entry.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    } else {
        // Reserve slight scrollbar margin so scrolled text never touches the scrollbar.
        let scroll_galley = crate::bidi::layout_job(ui, make_job((inner_w - 16.0).max(60.0), None));
        let mut scroll_child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_area)
                .layout(Layout::top_down(Align::Center)),
        );
        scroll_child.set_clip_rect(text_area);
        egui::ScrollArea::vertical()
            .id_salt((id_salt, "scroll", &entry.id))
            .max_height(text_area.height())
            .auto_shrink([false, false])
            .show(&mut scroll_child, |ui| {
                let alloc_w = (text_area.width() - 12.0).max(60.0);
                let alloc_h = scroll_galley.size().y.max(24.0);
                let (rect, _) = ui.allocate_exact_size(vec2(alloc_w, alloc_h), Sense::hover());
                let x = rect.center().x - scroll_galley.rect.center().x;
                ui.painter().galley(
                    pos2(x, rect.top() - scroll_galley.rect.min.y),
                    scroll_galley,
                    Color32::WHITE,
                );
            });
    }

    let toggle_label = if *expanded {
        gettext(locale, "Show less")
    } else {
        gettext(locale, "Show more")
    };
    super::image_editor::paint_centered_bar(ui, toggle_rect, (id_salt, "toggle", &entry.id), |ui| {
        let resp = Frame::new()
            .fill(Color32::from_black_alpha(95))
            .stroke(Stroke::new(1.0, Color32::from_white_alpha(70)))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::symmetric(14, 5))
            .show(ui, |ui| {
                theme::text(ui, toggle_label.as_ref(), theme::semibold(12.5), Color32::WHITE);
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            *expanded = !*expanded;
        }
    });
    paint_paused_pill(ui);

    clicked_bg
}

/// Audience/privacy selector shown when publishing a WhatsApp Status:
/// Phone default, My contacts, My contacts except..., or Only share with...
fn status_audience_controls(
    app: &mut App,
    ui: &mut egui::Ui,
    locale: crate::i18n::Locale,
    palette: &theme::Palette,
    busy: bool,
) {
    use crate::gb::StatusAudienceMode;
    theme::text(
        ui,
        gettext(locale, "Who can see this status:"),
        theme::medium(11.5),
        palette.secondary,
    );
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let choices = [
            (StatusAudienceMode::Default, gettext(locale, "Default")),
            (StatusAudienceMode::Contacts, gettext(locale, "My contacts")),
            (StatusAudienceMode::Exclude, gettext(locale, "Except…")),
            (
                StatusAudienceMode::OnlyShareWith,
                gettext(locale, "Only with…"),
            ),
        ];
        for (mode, label) in choices {
            let active = app.gb.status_audience_mode == mode;
            ui.add_enabled_ui(!busy, |ui| {
                if theme::soft_button(ui, palette, None, &label, active).clicked() {
                    app.gb.status_audience_mode = mode;
                    app.gb.status_audience_dirty = mode != StatusAudienceMode::Default;
                    if mode == StatusAudienceMode::Default
                        && let Some(ref synced) = app.gb.synced_status_privacy
                    {
                        app.gb.status_audience_selected =
                            synced.user_jids.iter().cloned().collect();
                    }
                }
            });
        }
    });

    if app.gb.status_audience_mode == StatusAudienceMode::Default
        && let Some(ref synced) = app.gb.synced_status_privacy
    {
        ui.add_space(4.0);
        let synced_summary = match synced.mode {
            StatusAudienceMode::Exclude if !synced.user_jids.is_empty() => gettext(
                locale,
                "Synced from phone: My contacts except {count} hidden",
            )
            .replace("{count}", &synced.user_jids.len().to_string()),
            StatusAudienceMode::OnlyShareWith => gettext(
                locale,
                "Synced from phone: Only share with {count} contacts",
            )
            .replace("{count}", &synced.user_jids.len().to_string()),
            _ => gettext(locale, "Synced from phone: My contacts").into_owned(),
        };
        theme::paragraph(ui, &synced_summary, theme::regular(11.0), palette.accent);
    }

    if matches!(
        app.gb.status_audience_mode,
        StatusAudienceMode::Exclude | StatusAudienceMode::OnlyShareWith
    ) {
        ui.add_space(4.0);
        let count = app.gb.status_audience_selected.len();
        let hint_line = if app.gb.status_audience_mode == StatusAudienceMode::Exclude {
            gettext(locale, "Excluded contacts: {count}").replace("{count}", &count.to_string())
        } else {
            gettext(locale, "Selected contacts: {count}").replace("{count}", &count.to_string())
        };
        ui.horizontal(|ui| {
            theme::text(ui, hint_line, theme::medium(11.5), palette.accent);
            if count > 0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                egui::RichText::new(gettext(locale, "Clear").as_ref())
                                    .font(theme::regular(11.0))
                                    .color(palette.secondary),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        app.gb.status_audience_selected.clear();
                        app.gb.status_audience_dirty = true;
                    }
                });
            }
        });
        ui.add_space(2.0);
        ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(&mut app.gb.status_audience_search)
                .hint_text(theme::hint_text(
                    ui,
                    gettext(locale, "Filter contacts…").as_ref(),
                    theme::regular(11.5),
                    palette.dim,
                ))
                .desired_width(f32::INFINITY)
                .font(theme::regular(11.5))
                .text_color(palette.text),
        );
        ui.add_space(3.0);
        let query = app.gb.status_audience_search.trim().to_lowercase();
        let mut candidates: Vec<(String, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let me = app.me.clone();
        let me_lid = app.me_lid.clone();
        for jid in &app.gb.status_audience_selected {
            if seen.insert(jid.clone()) {
                let name = app.display_name(jid);
                candidates.push((jid.clone(), name));
            }
        }
        for chat in &app.chats {
            if crate::blocking::eligible(&chat.id, me.as_deref(), me_lid.as_deref())
                && seen.insert(chat.id.clone())
            {
                let name = app.chat_title(chat);
                candidates.push((chat.id.clone(), name));
            }
        }
        for contact in app.contacts.values() {
            if crate::blocking::eligible(&contact.id, me.as_deref(), me_lid.as_deref())
                && seen.insert(contact.id.clone())
            {
                let name = app.display_name(&contact.id);
                candidates.push((contact.id.clone(), name));
            }
        }
        if !query.is_empty() {
            candidates.retain(|(id, name)| {
                name.to_lowercase().contains(&query) || id.to_lowercase().contains(&query)
            });
        }
        // Keep checked (hidden/selected) contacts pinned at the top for effortless inspection.
        candidates.sort_by(|a, b| {
            let a_sel = app.gb.status_audience_selected.contains(&a.0);
            let b_sel = app.gb.status_audience_selected.contains(&b.0);
            b_sel
                .cmp(&a_sel)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        Frame::new()
            .fill(palette.panel)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(6, 4))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("gb-status-audience-list")
                    .max_height(148.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if candidates.is_empty() {
                            theme::text(
                                ui,
                                gettext(locale, "No contacts found"),
                                theme::regular(11.5),
                                palette.dim,
                            );
                        } else {
                            for (jid, name) in candidates.iter().take(200) {
                                let mut checked = app.gb.status_audience_selected.contains(jid);
                                if ui
                                    .add_enabled(!busy, egui::Checkbox::new(&mut checked, name))
                                    .changed()
                                {
                                    app.gb.status_audience_dirty = true;
                                    if checked {
                                        app.gb.status_audience_selected.insert(jid.clone());
                                    } else {
                                        app.gb.status_audience_selected.remove(jid);
                                    }
                                }
                            }
                        }
                    });
            });
    }
}

/// Full-window WhatsApp-style Status viewer with contact list, segmented story
/// progress bar, left/right navigation, native in-app video playback, direct
/// reply bar, anonymous viewing, 1-click download, deleted-status preservation,
/// and built-in status publisher.
pub fn show_statuses_fullscreen(app: &mut App, ctx: &egui::Context) {
    let locale = app.locale;
    let palette = app.palette;
    let viewport = ctx.content_rect();
    let narrow = viewport.width() < 760.0;

    let anonymous = app.settings.gb.anonymous_status_view
        || app.settings.gb.ghost_mode
        || app.settings.gb.hide_second_tick;

    // Prune expired (>24h) statuses before grouping so only active WhatsApp
    // Status updates appear in the viewer.
    let now = crate::util::now();
    app.gb.prune_expired_statuses(now);

    // Group captured statuses by sender (most recently updated sender first;
    // within each sender, chronological oldest -> newest like WhatsApp Stories).
    let mut sender_order: Vec<String> = Vec::new();
    let mut by_sender: std::collections::HashMap<String, Vec<crate::gb::StatusEntry>> =
        std::collections::HashMap::new();
    for entry in &app.gb.statuses {
        if entry.timestamp > 0
            && now.saturating_sub(entry.timestamp) >= crate::gb::STATUS_EXPIRY_SECS
        {
            continue;
        }
        if app.status_sender_muted(&entry.sender) {
            continue;
        }
        if !by_sender.contains_key(&entry.sender) {
            sender_order.push(entry.sender.clone());
        }
        by_sender
            .entry(entry.sender.clone())
            .or_default()
            .push(entry.clone());
    }
    for list in by_sender.values_mut() {
        list.sort_by_key(|s| s.timestamp);
    }
    let our_ids: Vec<String> = app.our_ids().into_iter().map(str::to_owned).collect();
    if let Some(pos) = sender_order
        .iter()
        .position(|s| our_ids.iter().any(|me| me == s))
        && pos > 0
    {
        let own = sender_order.remove(pos);
        sender_order.insert(0, own);
    }

    // Flat ordered list of (sender_index, item_index, status_id) for seamless
    // previous/next navigation across statuses and across contacts.
    let mut flat: Vec<(usize, usize, String)> = Vec::new();
    for (s_idx, sender) in sender_order.iter().enumerate() {
        if let Some(list) = by_sender.get(sender) {
            for (i_idx, entry) in list.iter().enumerate() {
                flat.push((s_idx, i_idx, entry.id.clone()));
            }
        }
    }

    // If a status_selected is not in the list anymore, clear it.
    if let Some(sel) = app.gb.status_selected.as_deref()
        && !flat.iter().any(|(_, _, id)| id == sel)
    {
        app.gb.status_selected = None;
    }

    let select_status = |app: &mut App, id: String| {
        app.video.stop();
        app.gb.status_video_started = None;
        app.gb.status_video_failed = None;
        app.gb.status_selected = Some(id.clone());
        app.gb.status_story_started = Some(std::time::Instant::now());
        app.gb.status_story_elapsed = 0.0;
        app.gb.status_story_last_tick = Some(std::time::Instant::now());
        app.gb.status_story_paused = false;
        app.gb.status_viewers_open = false;
        app.actions.push(Action::GbMarkStatusViewed(id));
    };

    let current_flat_idx = app
        .gb
        .status_selected
        .as_deref()
        .and_then(|sel| flat.iter().position(|(_, _, id)| id == sel));

    let mut close_viewer = false;
    let mut step_prev = false;
    let mut step_next = false;
    let mut toggle_pause = false;

    let reply_id = egui::Id::unique("gb-status-reply-input");
    let reply_focused = ctx.memory(|m| m.has_focus(reply_id));

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close_viewer = true;
    }
    if current_flat_idx.is_some() && !reply_focused {
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            step_prev = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            step_next = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            toggle_pause = true;
        }
    }

    egui::Area::new(egui::Id::unique("gb-statuses-fullscreen"))
        .order(egui::Order::Foreground)
        .fixed_pos(viewport.min)
        .show(ctx, |ui| {
            let full_rect = Rect::from_min_size(viewport.min, viewport.size());
            ui.set_clip_rect(full_rect);
            ui.painter()
                .rect_filled(full_rect, 0.0, Color32::from_rgb(12, 16, 20));
            // Absorb pointer clicks on the backdrop so nothing leaks to the chat behind.
            let _ = ui.allocate_rect(full_rect, Sense::click());

            let show_sidebar = !narrow || current_flat_idx.is_none();
            let sidebar_w = if show_sidebar {
                if narrow { viewport.width() } else { 300.0 }
            } else {
                0.0
            };

            // --- Left Sidebar: Contacts & Publish Status ---
            if show_sidebar {
                let sidebar_rect =
                    Rect::from_min_size(full_rect.min, vec2(sidebar_w, full_rect.height()));
                ui.painter().rect_filled(sidebar_rect, 0.0, palette.panel);
                ui.painter().line_segment(
                    [sidebar_rect.right_top(), sidebar_rect.right_bottom()],
                    Stroke::new(1.0, palette.outline),
                );
                let mut side_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(sidebar_rect.shrink(12.0))
                        .layout(Layout::top_down(Align::Min)),
                );

                // Sidebar Header
                side_ui.horizontal(|ui| {
                    theme::text(
                        ui,
                        gettext(locale, "Status"),
                        theme::semibold(18.0),
                        palette.text,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::X,
                            18.0,
                            palette.secondary,
                            palette.text,
                            &gettext(locale, "Close"),
                        )
                        .clicked()
                        {
                            close_viewer = true;
                        }
                        if theme::soft_button(
                            ui,
                            &palette,
                            Some(Icon::Plus),
                            &gettext(locale, "Publish"),
                            app.gb.status_show_composer,
                        )
                        .clicked()
                        {
                            app.gb.status_show_composer = !app.gb.status_show_composer;
                        }
                    });
                });

                if anonymous {
                    side_ui.add_space(4.0);
                    Frame::new()
                        .fill(palette.accent.gamma_multiply(0.14))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(&mut side_ui, |ui| {
                            ui.horizontal(|ui| {
                                theme::icon(ui, Icon::EyeOff, 13.0, palette.accent);
                                theme::text(
                                    ui,
                                    gettext(locale, "Anonymous viewing active"),
                                    theme::medium(11.5),
                                    palette.accent,
                                );
                            });
                        });
                }

                // Collapsible Publish Status panel (modules 30 & 31)
                if app.gb.status_show_composer {
                    side_ui.add_space(6.0);
                    Frame::new()
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0, palette.outline))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(&mut side_ui, |ui| {
                            let busy = app.gb.status_publish_busy;
                            ui.add_enabled(
                                !busy,
                                egui::TextEdit::singleline(&mut app.gb.status_publish_text)
                                    .hint_text(gettext(locale, "Write a text status…").as_ref())
                                    .desired_width(f32::INFINITY)
                                    .font(theme::regular(12.5))
                                    .text_color(palette.text),
                            );
                            ui.add_space(4.0);
                            let can_post_text =
                                !busy && !app.gb.status_publish_text.trim().is_empty();
                            ui.add_enabled_ui(can_post_text, |ui| {
                                if theme::pill_button(
                                    ui,
                                    &palette,
                                    &gettext(locale, "Post text status"),
                                    true,
                                )
                                .clicked()
                                {
                                    let text = std::mem::take(&mut app.gb.status_publish_text);
                                    app.actions.push(Action::GbPublishStatusText {
                                        text,
                                        background_argb: None,
                                        font: crate::gb::StatusTextFont::Sans,
                                    });
                                }
                            });
                            ui.add_space(6.0);
                            ui.add_enabled(
                                !busy,
                                egui::TextEdit::singleline(&mut app.gb.status_publish_caption)
                                    .hint_text(
                                        gettext(locale, "Optional caption for photo or video…")
                                            .as_ref(),
                                    )
                                    .desired_width(f32::INFINITY)
                                    .font(theme::regular(12.0))
                                    .text_color(palette.text),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.add_enabled(
                                    !busy,
                                    egui::Checkbox::new(
                                        &mut app.gb.status_publish_hd,
                                        gettext(locale, "HD quality").as_ref(),
                                    ),
                                );
                                for secs in [30u32, 60u32] {
                                    let selected = if secs == 60 {
                                        app.gb.status_publish_seg_secs >= 60
                                    } else {
                                        app.gb.status_publish_seg_secs < 60
                                    };
                                    ui.add_enabled_ui(!busy, |ui| {
                                        if theme::soft_button(
                                            ui,
                                            &palette,
                                            None,
                                            &format!("{secs}s"),
                                            selected,
                                        )
                                        .clicked()
                                        {
                                            app.gb.status_publish_seg_secs = secs;
                                        }
                                    });
                                }
                            });
                            ui.add_space(6.0);
                            status_audience_controls(app, ui, locale, &palette, busy);
                            ui.add_space(6.0);
                            ui.add_enabled_ui(!busy, |ui| {
                                if theme::soft_button(
                                    ui,
                                    &palette,
                                    Some(Icon::Image),
                                    &gettext(locale, "Post photo / long video…"),
                                    false,
                                )
                                .clicked()
                                {
                                    app.actions.push(Action::GbPickStatusMedia {
                                        hd: app.gb.status_publish_hd,
                                        segment_secs: app.gb.status_publish_seg_secs,
                                        caption: app.gb.status_publish_caption.clone(),
                                    });
                                }
                            });
                            if busy || app.gb.status_publish_progress.is_some() {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    theme::spinner(ui, 13.0, palette.accent);
                                    let progress_text = if let Some((part, total)) =
                                        app.gb.status_publish_progress
                                    {
                                        gettext(locale, "Publishing part {part} of {total}…")
                                            .replace("{part}", &part.to_string())
                                            .replace("{total}", &total.to_string())
                                    } else {
                                        gettext(locale, "Publishing status…").into_owned()
                                    };
                                    theme::text(
                                        ui,
                                        progress_text,
                                        theme::medium(11.5),
                                        palette.accent,
                                    );
                                    ui.add_space(6.0);
                                    if theme::soft_button(
                                        ui,
                                        &palette,
                                        None,
                                        &gettext(locale, "Cancel"),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        app.actions.push(Action::GbCancelStatusPublish);
                                    }
                                });
                            }
                        });
                }

                side_ui.add_space(8.0);
                if sender_order.is_empty() {
                    side_ui.add_space(16.0);
                    theme::text(
                        &mut side_ui,
                        gettext(locale, "No statuses received yet in this session."),
                        theme::regular(13.0),
                        palette.dim,
                    );
                } else {
                    let active_sender = current_flat_idx
                        .and_then(|idx| flat.get(idx))
                        .and_then(|(s_idx, _, _)| sender_order.get(*s_idx))
                        .cloned();
                    egui::ScrollArea::vertical()
                        .id_salt("gb-status-contacts-scroll")
                        .auto_shrink([false, false])
                        .show(&mut side_ui, |ui| {
                            let row_w = (ui.available_width() - 6.0).max(160.0);
                            for sender in &sender_order {
                                let Some(list) = by_sender.get(sender) else {
                                    continue;
                                };
                                let Some(latest) = list.last() else {
                                    continue;
                                };
                                let is_own = our_ids.iter().any(|me| me == sender);
                                let who = if is_own {
                                    gettext(locale, "My status").into_owned()
                                } else {
                                    latest
                                        .sender_name
                                        .clone()
                                        .unwrap_or_else(|| app.display_name(sender))
                                };
                                let has_unviewed = !is_own && list.iter().any(|s| !s.viewed);
                                let has_deleted = list.iter().any(|s| s.deleted_by_sender);
                                let is_active = active_sender.as_deref() == Some(sender.as_str());
                                let picture = app.avatar(sender);

                                let row_resp = Frame::new()
                                    .fill(if is_active {
                                        palette.surface_active
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(8, 7))
                                    .show(ui, |ui| {
                                        ui.set_min_width((row_w - 16.0).max(120.0));
                                        ui.horizontal(|ui| {
                                            let (av_rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(42.0),
                                                Sense::hover(),
                                            );
                                            let ring_color = if has_unviewed {
                                                palette.accent
                                            } else {
                                                palette.secondary.gamma_multiply(0.5)
                                            };
                                            ui.painter().circle_stroke(
                                                av_rect.center(),
                                                21.0,
                                                Stroke::new(2.2, ring_color),
                                            );
                                            super::widgets::paint_avatar(
                                                ui,
                                                &palette,
                                                av_rect.shrink(3.5),
                                                &who,
                                                sender,
                                                picture.as_deref(),
                                            );
                                            if has_deleted {
                                                ui.painter().circle_filled(
                                                    pos2(
                                                        av_rect.right() - 4.0,
                                                        av_rect.bottom() - 4.0,
                                                    ),
                                                    5.0,
                                                    palette.danger,
                                                );
                                            }
                                            ui.add_space(4.0);
                                            ui.vertical(|ui| {
                                                theme::text(
                                                    ui,
                                                    &who,
                                                    theme::semibold(13.5),
                                                    palette.text,
                                                );
                                                let count_txt = if is_own {
                                                    let views = latest.viewers.len();
                                                    let views_txt =
                                                        gettext(locale, "Viewed by {count}")
                                                            .replace("{count}", &views.to_string());
                                                    format!(
                                                        "{views_txt} · {}",
                                                        crate::gb::format_local_short(
                                                            latest.timestamp
                                                        )
                                                    )
                                                } else if list.len() == 1 {
                                                    format!(
                                                        "1 status · {}",
                                                        crate::gb::format_local_short(
                                                            latest.timestamp
                                                        )
                                                    )
                                                } else {
                                                    format!(
                                                        "{} status · {}",
                                                        list.len(),
                                                        crate::gb::format_local_short(
                                                            latest.timestamp
                                                        )
                                                    )
                                                };
                                                theme::text(
                                                    ui,
                                                    count_txt,
                                                    theme::regular(11.5),
                                                    palette.secondary,
                                                );
                                            });
                                        });
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                                if row_resp.clicked() {
                                    let target_id = list
                                        .iter()
                                        .find(|s| !s.viewed)
                                        .or_else(|| list.first())
                                        .map(|s| s.id.clone());
                                    if let Some(id) = target_id {
                                        select_status(app, id);
                                    }
                                }
                                ui.add_space(2.0);
                            }
                        });
                }
            }

            // --- Right Full-Screen Story Stage ---
            let stage_rect = Rect::from_min_size(
                pos2(full_rect.left() + sidebar_w, full_rect.top()),
                vec2((full_rect.width() - sidebar_w).max(0.0), full_rect.height()),
            );

            if stage_rect.width() > 80.0 {
                if let Some(f_idx) = current_flat_idx {
                    let (s_idx, i_idx, _) = flat[f_idx].clone();
                    let sender = &sender_order[s_idx];
                    let contact_list = &by_sender[sender];
                    let entry = &contact_list[i_idx];
                    let is_own = our_ids.iter().any(|me| me == sender);
                    let who = if is_own {
                        gettext(locale, "My status").into_owned()
                    } else {
                        entry
                            .sender_name
                            .clone()
                            .unwrap_or_else(|| app.display_name(sender))
                    };
                    let picture = app.avatar(sender);
                    let watching = app
                        .settings
                        .gb
                        .notify_status_contacts
                        .iter()
                        .any(|id| id == sender);

                    // Auto-advance timer for photo and text stories (6 seconds).
                    const STORY_SECS: f32 = 6.0;
                    let image_loading = entry.kind == StatusKind::Image
                        && entry.media_path.as_ref().is_some_and(|p| p.exists())
                        && matches!(
                            super::widgets::file_image(ui, entry.media_path.as_ref().unwrap())
                                .load_for_size(ctx, vec2(400.0, 400.0)),
                            Ok(egui::load::TexturePoll::Pending { .. })
                        );
                    let story_progress = if entry.kind == StatusKind::Video {
                        let video_key = format!("status-video-{}", entry.id);
                        app.video
                            .status(&video_key)
                            .and_then(|st| {
                                let total = st.total.as_secs_f32();
                                (total > 0.05)
                                    .then_some((st.position.as_secs_f32() / total).clamp(0.0, 1.0))
                            })
                            .unwrap_or(0.0)
                    } else {
                        let now = std::time::Instant::now();
                        let effectively_paused = app.gb.status_story_paused
                            || reply_focused
                            || app.gb.status_text_expanded
                            || (is_own && app.gb.status_viewers_open)
                            || image_loading;
                        if effectively_paused {
                            app.gb.status_story_last_tick = None;
                        } else {
                            if let Some(prev) = app.gb.status_story_last_tick {
                                let dt =
                                    now.saturating_duration_since(prev).as_secs_f32().min(0.25);
                                app.gb.status_story_elapsed =
                                    (app.gb.status_story_elapsed + dt).min(STORY_SECS);
                            }
                            app.gb.status_story_last_tick = Some(now);
                            if app.gb.status_story_elapsed >= STORY_SECS {
                                step_next = true;
                            } else {
                                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                            }
                        }
                        (app.gb.status_story_elapsed / STORY_SECS).clamp(0.0, 1.0)
                    };
                    if !reply_focused
                        && ctx.input(|i| i.key_pressed(egui::Key::Space) && !i.modifiers.any())
                    {
                        toggle_pause = true;
                    }

                    let content_w = (stage_rect.width() - 120.0).clamp(280.0, 620.0);
                    let content_x = stage_rect.center().x - content_w / 2.0;

                    // 1. Top Segmented Progress Bar
                    let bar_y = stage_rect.top() + 16.0;
                    let seg_count = contact_list.len().max(1);
                    let seg_gap = 5.0;
                    let seg_w = (content_w - seg_gap * (seg_count.saturating_sub(1) as f32))
                        / seg_count as f32;
                    for (seg, seg_entry) in contact_list.iter().enumerate() {
                        let x = content_x + seg as f32 * (seg_w + seg_gap);
                        let seg_rect = Rect::from_min_size(pos2(x, bar_y), vec2(seg_w, 3.5));
                        ui.painter()
                            .rect_filled(seg_rect, 2.0, Color32::from_white_alpha(65));
                        let fill = if seg < i_idx {
                            1.0
                        } else if seg == i_idx {
                            story_progress
                        } else {
                            0.0
                        };
                        if fill > 0.0 {
                            let filled_rect =
                                Rect::from_min_size(seg_rect.min, vec2(seg_w * fill, 3.5));
                            ui.painter().rect_filled(filled_rect, 2.0, Color32::WHITE);
                        }
                        let hit = ui.interact(
                            seg_rect.expand2(vec2(0.0, 6.0)),
                            ui.scope_id().with(("status-seg", &entry.sender, seg)),
                            Sense::click(),
                        );
                        if hit.clicked() {
                            select_status(app, seg_entry.id.clone());
                        }
                    }

                    // 2. Top Story Header (avatar, name, timestamp, anonymous/deleted badges, controls)
                    let header_rect =
                        Rect::from_min_size(pos2(content_x, bar_y + 12.0), vec2(content_w, 46.0));
                    let mut header_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(header_rect)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    if narrow
                        && theme::icon_button(
                            &mut header_ui,
                            Icon::ChevronLeft,
                            20.0,
                            Color32::WHITE,
                            Color32::WHITE,
                            &gettext(locale, "Back"),
                        )
                        .clicked()
                    {
                        app.video.stop();
                        app.gb.status_selected = None;
                    }
                    let (av_rect, _) =
                        header_ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                    super::widgets::paint_avatar(
                        &header_ui,
                        &palette,
                        av_rect,
                        &who,
                        sender,
                        picture.as_deref(),
                    );
                    header_ui.add_space(6.0);
                    header_ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            theme::text(ui, &who, theme::semibold(14.0), Color32::WHITE);
                            if anonymous {
                                Frame::new()
                                    .fill(palette.accent.gamma_multiply(0.28))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        theme::text(
                                            ui,
                                            gettext(locale, "Anonymous"),
                                            theme::medium(10.5),
                                            Color32::from_rgb(160, 245, 195),
                                        );
                                    });
                            }
                            if entry.deleted_by_sender {
                                Frame::new()
                                    .fill(palette.danger.gamma_multiply(0.32))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        theme::text(
                                            ui,
                                            gettext(locale, "Deleted by sender"),
                                            theme::medium(10.5),
                                            Color32::from_rgb(255, 185, 185),
                                        );
                                    });
                            }
                        });
                        theme::text(
                            ui,
                            crate::gb::format_local_short(entry.timestamp),
                            theme::regular(11.5),
                            Color32::from_white_alpha(180),
                        );
                    });

                    header_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::X,
                            18.0,
                            Color32::from_white_alpha(200),
                            Color32::WHITE,
                            &gettext(locale, "Close"),
                        )
                        .clicked()
                        {
                            close_viewer = true;
                        }
                        let pause_tip = if app.gb.status_story_paused {
                            gettext(locale, "Resume")
                        } else {
                            gettext(locale, "Pause")
                        };
                        if theme::icon_button(
                            ui,
                            if app.gb.status_story_paused {
                                Icon::Play
                            } else {
                                Icon::Pause
                            },
                            17.0,
                            Color32::from_white_alpha(200),
                            Color32::WHITE,
                            &pause_tip,
                        )
                        .clicked()
                        {
                            toggle_pause = true;
                        }
                        if is_own
                            && theme::icon_button(
                                ui,
                                Icon::Trash,
                                17.0,
                                Color32::from_white_alpha(200),
                                palette.danger,
                                &gettext(locale, "Delete status"),
                            )
                            .clicked()
                        {
                            app.actions.push(Action::GbDeleteStatus(entry.id.clone()));
                        }
                        let resharing_now =
                            app.gb.pending_reshare_status_id.as_deref() == Some(entry.id.as_str());
                        if resharing_now {
                            let (sr, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                            theme::paint_spinner(ui, sr, 15.0, palette.accent);
                        } else if theme::icon_button(
                            ui,
                            Icon::Forward,
                            17.0,
                            Color32::from_white_alpha(200),
                            palette.accent,
                            &gettext(locale, "Reshare to my status"),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::GbReshareStatus(entry.id.clone()));
                        }
                        if entry.media_path.is_some()
                            && theme::icon_button(
                                ui,
                                Icon::Download,
                                17.0,
                                Color32::from_white_alpha(200),
                                Color32::WHITE,
                                &gettext(locale, "Download status"),
                            )
                            .clicked()
                        {
                            app.actions.push(Action::GbSaveStatus(entry.id.clone()));
                        }
                        if !is_own
                            && theme::icon_button(
                                ui,
                                Icon::EyeOff,
                                16.0,
                                Color32::from_white_alpha(200),
                                Color32::WHITE,
                                &gettext(locale, "Hide status updates from this contact"),
                            )
                            .clicked()
                        {
                            app.actions.push(Action::GbSetStatusMute {
                                chat: sender.clone(),
                                muted: true,
                            });
                        }
                        let bell_tip = if watching {
                            gettext(locale, "Stop watching this contact's statuses")
                        } else {
                            gettext(locale, "Notify when this contact posts a status")
                        };
                        if theme::icon_button(
                            ui,
                            if watching { Icon::Bell } else { Icon::BellOff },
                            16.0,
                            if watching {
                                palette.accent
                            } else {
                                Color32::from_white_alpha(180)
                            },
                            Color32::WHITE,
                            &bell_tip,
                        )
                        .clicked()
                        {
                            app.actions
                                .push(Action::GbToggleWatchStatus(sender.clone()));
                        }
                    });

                    // 3. Center Full-Screen Media Canvas
                    let media_top = header_rect.bottom() + 10.0;
                    let reply_bar_h = 104.0;
                    let media_bottom =
                        (stage_rect.bottom() - reply_bar_h - 10.0).max(media_top + 80.0);
                    let media_rect = Rect::from_min_max(
                        pos2(content_x, media_top),
                        pos2(content_x + content_w, media_bottom),
                    );

                    let draw_unavailable = |ui: &mut egui::Ui, rect: Rect, msg: &str| {
                        let mut err_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect)
                                .layout(Layout::top_down(Align::Center)),
                        );
                        err_ui.add_space((rect.height() * 0.4).max(16.0));
                        theme::icon(
                            &mut err_ui,
                            Icon::CircleAlert,
                            32.0,
                            Color32::from_white_alpha(140),
                        );
                        err_ui.add_space(8.0);
                        theme::text(
                            &mut err_ui,
                            msg,
                            theme::regular(13.5),
                            Color32::from_white_alpha(180),
                        );
                    };

                    match entry.kind {
                        StatusKind::Image => match &entry.media_path {
                            Some(path) if path.exists() => {
                                let img = super::widgets::file_image(ui, path);
                                match img.load_for_size(ctx, media_rect.size()) {
                                    Ok(egui::load::TexturePoll::Ready { texture }) => {
                                        let scale = (media_rect.width() / texture.size.x)
                                            .min(media_rect.height() / texture.size.y);
                                        let fit = Rect::from_center_size(
                                            media_rect.center(),
                                            texture.size * scale,
                                        );
                                        img.corner_radius(CornerRadius::same(10)).paint_at(ui, fit);
                                        if ui
                                            .interact(
                                                fit,
                                                ui.scope_id().with(("status-dlg-img", &entry.id)),
                                                Sense::click(),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            toggle_pause = true;
                                        }
                                        if app.gb.status_story_paused {
                                            let badge = Rect::from_center_size(
                                                fit.center(),
                                                Vec2::splat(52.0),
                                            );
                                            ui.painter().circle_filled(
                                                badge.center(),
                                                26.0,
                                                Color32::from_black_alpha(145),
                                            );
                                            theme::paint_icon(
                                                ui,
                                                Icon::Pause,
                                                badge,
                                                22.0,
                                                Color32::WHITE,
                                            );
                                        }
                                    }
                                    Ok(egui::load::TexturePoll::Pending { .. }) => {
                                        theme::paint_spinner(
                                            ui,
                                            Rect::from_center_size(
                                                media_rect.center(),
                                                Vec2::splat(28.0),
                                            ),
                                            28.0,
                                            Color32::WHITE,
                                        );
                                    }
                                    Err(_) => {
                                        draw_unavailable(
                                            ui,
                                            media_rect,
                                            &gettext(locale, "Media unavailable"),
                                        );
                                    }
                                }
                            }
                            _ => {
                                draw_unavailable(
                                    ui,
                                    media_rect,
                                    &gettext(locale, "Media unavailable"),
                                );
                            }
                        },
                        StatusKind::Video => match &entry.media_path {
                            Some(path) if path.exists() => {
                                let video_key = format!("status-video-{}", entry.id);
                                let already_started = app.gb.status_video_started.as_deref()
                                    == Some(video_key.as_str());
                                let failed = app.gb.status_video_failed.as_deref()
                                    == Some(video_key.as_str());
                                if !already_started && !failed && !app.gb.status_story_paused {
                                    app.gb.status_video_started = Some(video_key.clone());
                                    app.video.toggle(&video_key, path);
                                }
                                app.video.saw(&video_key);
                                let vstatus = app.video.status(&video_key);
                                if already_started && !failed && vstatus.is_none() {
                                    // Video reached EOF cleanly: advance to the next story.
                                    if !app.gb.status_story_paused {
                                        step_next = true;
                                    }
                                }
                                if let Some(frame) = vstatus.as_ref().and_then(|s| s.frame.clone())
                                {
                                    let fsize = frame.resolution_vec2();
                                    let scale = (media_rect.width() / fsize.x.max(1.0))
                                        .min(media_rect.height() / fsize.y.max(1.0));
                                    let fit =
                                        Rect::from_center_size(media_rect.center(), fsize * scale);
                                    ui.painter().image(
                                        frame.id(),
                                        fit,
                                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                    let hit = ui.interact(
                                        fit,
                                        ui.scope_id().with(("status-video-hit", &entry.id)),
                                        Sense::click(),
                                    );
                                    if hit.clicked() {
                                        app.video.toggle(&video_key, path);
                                        app.gb.status_story_paused = !app.gb.status_story_paused;
                                    }
                                    // Mute + Volume slider pill in top-right of status video frame
                                    let vol_pill = Rect::from_min_size(
                                        pos2(fit.right() - 108.0, fit.top() + 10.0),
                                        vec2(98.0, 28.0),
                                    );
                                    ui.painter().rect_filled(
                                        vol_pill,
                                        14.0,
                                        Color32::from_black_alpha(150),
                                    );
                                    let mute_rect =
                                        Rect::from_min_size(vol_pill.min, Vec2::splat(28.0));
                                    let muted = app.video.muted();
                                    let effective_vol = app.video.effective_volume();
                                    theme::paint_icon(
                                        ui,
                                        if muted || effective_vol <= 0.001 {
                                            Icon::VolumeX
                                        } else {
                                            Icon::Volume2
                                        },
                                        mute_rect,
                                        15.0,
                                        Color32::WHITE,
                                    );
                                    if ui
                                        .interact(
                                            mute_rect,
                                            ui.scope_id().with(("status-video-mute", &entry.id)),
                                            Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        app.video.toggle_mute();
                                    }
                                    let vrect = Rect::from_min_max(
                                        pos2(mute_rect.right() + 2.0, vol_pill.top() + 4.0),
                                        pos2(vol_pill.right() - 10.0, vol_pill.bottom() - 4.0),
                                    );
                                    let vresp = ui
                                        .interact(
                                            vrect,
                                            ui.scope_id().with(("status-video-vol", &entry.id)),
                                            Sense::click_and_drag(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let mut shown_vol = effective_vol;
                                    if (vresp.clicked() || vresp.dragged())
                                        && let Some(pointer) = vresp.interact_pointer_pos()
                                    {
                                        let next = ((pointer.x - vrect.left()) / vrect.width())
                                            .clamp(0.0, 1.0);
                                        shown_vol = next;
                                        app.video.set_volume(next);
                                    }
                                    let vline = Rect::from_center_size(
                                        vrect.center(),
                                        vec2(vrect.width(), 3.0),
                                    );
                                    ui.painter().rect_filled(
                                        vline,
                                        1.5,
                                        Color32::from_white_alpha(90),
                                    );
                                    let knob_x = vline.left() + shown_vol * vline.width();
                                    ui.painter().rect_filled(
                                        Rect::from_min_max(vline.min, pos2(knob_x, vline.bottom())),
                                        1.5,
                                        palette.accent,
                                    );
                                    ui.painter().circle_filled(
                                        pos2(knob_x, vline.center().y),
                                        4.5,
                                        Color32::WHITE,
                                    );
                                } else if !failed {
                                    let mut load_ui = ui.new_child(
                                        egui::UiBuilder::new()
                                            .max_rect(media_rect)
                                            .layout(Layout::top_down(Align::Center)),
                                    );
                                    load_ui.add_space((media_rect.height() * 0.42).max(16.0));
                                    theme::spinner(&mut load_ui, 28.0, Color32::WHITE);
                                    load_ui.add_space(10.0);
                                    theme::text(
                                        &mut load_ui,
                                        gettext(locale, "Loading video…"),
                                        theme::regular(13.0),
                                        Color32::from_white_alpha(180),
                                    );
                                } else {
                                    let mut err_ui = ui.new_child(
                                        egui::UiBuilder::new()
                                            .max_rect(media_rect)
                                            .layout(Layout::top_down(Align::Center)),
                                    );
                                    err_ui.add_space((media_rect.height() * 0.38).max(16.0));
                                    theme::icon(
                                        &mut err_ui,
                                        Icon::CircleAlert,
                                        32.0,
                                        Color32::from_white_alpha(140),
                                    );
                                    err_ui.add_space(8.0);
                                    theme::text(
                                        &mut err_ui,
                                        gettext(locale, "Media unavailable"),
                                        theme::regular(13.5),
                                        Color32::from_white_alpha(180),
                                    );
                                    err_ui.add_space(10.0);
                                    if theme::soft_button(
                                        &mut err_ui,
                                        &palette,
                                        Some(Icon::Play),
                                        &gettext(locale, "Open in external player"),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        app.actions.push(Action::OpenFile(path.clone()));
                                    }
                                }
                            }
                            _ => {
                                draw_unavailable(
                                    ui,
                                    media_rect,
                                    &gettext(locale, "Media unavailable"),
                                );
                            }
                        },
                        StatusKind::Text => {
                            if paint_status_text_card(
                                ui,
                                media_rect,
                                entry,
                                &mut app.gb.status_text_expanded,
                                app.gb.status_story_paused,
                                locale,
                                "status-fs-text",
                            ) {
                                toggle_pause = true;
                            }
                        }
                    }

                    // Caption overlay for photo / video statuses
                    if entry.kind != StatusKind::Text
                        && let Some(caption) =
                            entry.text.as_deref().filter(|t| !t.trim().is_empty())
                    {
                        paint_status_caption_overlay(
                            ui,
                            media_rect,
                            &entry.id,
                            caption,
                            &mut app.gb.status_text_expanded,
                            locale,
                            "status-fs-cap",
                        );
                    }

                    // 4. Floating Previous (<) and Next (>) Navigation Arrows
                    if f_idx > 0 {
                        let left_btn = Rect::from_center_size(
                            pos2(stage_rect.left() + 34.0, media_rect.center().y),
                            Vec2::splat(42.0),
                        );
                        ui.painter().circle_filled(
                            left_btn.center(),
                            21.0,
                            Color32::from_white_alpha(32),
                        );
                        theme::paint_icon(ui, Icon::ChevronLeft, left_btn, 22.0, Color32::WHITE);
                        if ui
                            .interact(
                                left_btn,
                                ui.scope_id().with("gb-status-prev"),
                                Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            step_prev = true;
                        }
                    }
                    if f_idx + 1 < flat.len() {
                        let right_btn = Rect::from_center_size(
                            pos2(stage_rect.right() - 34.0, media_rect.center().y),
                            Vec2::splat(42.0),
                        );
                        ui.painter().circle_filled(
                            right_btn.center(),
                            21.0,
                            Color32::from_white_alpha(32),
                        );
                        theme::paint_icon(ui, Icon::ChevronRight, right_btn, 22.0, Color32::WHITE);
                        if ui
                            .interact(
                                right_btn,
                                ui.scope_id().with("gb-status-next"),
                                Sense::click(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            step_next = true;
                        }
                    }

                    // 5. Bottom bar: viewer drawer for own status, or reply bar for contacts
                    if is_own {
                        let viewer_count = entry.viewers.len();
                        let pill_label = gettext(locale, "Viewed by {count}")
                            .replace("{count}", &viewer_count.to_string());
                        let pill_area = Rect::from_min_max(
                            pos2(content_x, stage_rect.bottom() - 56.0),
                            pos2(content_x + content_w, stage_rect.bottom() - 14.0),
                        );
                        let mut pill_ui =
                            ui.new_child(egui::UiBuilder::new().max_rect(pill_area).layout(
                                Layout::centered_and_justified(egui::Direction::LeftToRight),
                            ));
                        let toggle_resp = Frame::new()
                            .fill(Color32::from_white_alpha(28))
                            .stroke(Stroke::new(1.0, Color32::from_white_alpha(48)))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::symmetric(14, 7))
                            .show(&mut pill_ui, |ui| {
                                ui.horizontal(|ui| {
                                    theme::icon(ui, Icon::Eye, 15.0, Color32::WHITE);
                                    ui.add_space(4.0);
                                    theme::text(
                                        ui,
                                        &pill_label,
                                        theme::medium(13.0),
                                        Color32::WHITE,
                                    );
                                });
                            })
                            .response
                            .interact(Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if toggle_resp.clicked() {
                            app.gb.status_viewers_open = !app.gb.status_viewers_open;
                        }

                        if app.gb.status_viewers_open {
                            let drawer_h = 260.0_f32.min((stage_rect.height() - 140.0).max(120.0));
                            let drawer_rect = Rect::from_min_max(
                                pos2(content_x, stage_rect.bottom() - 62.0 - drawer_h),
                                pos2(content_x + content_w, stage_rect.bottom() - 62.0),
                            );
                            let mut drawer_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(drawer_rect)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            Frame::new()
                                .fill(Color32::from_black_alpha(228))
                                .stroke(Stroke::new(1.0, Color32::from_white_alpha(42)))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(14))
                                .show(&mut drawer_ui, |ui| {
                                    ui.set_min_size(vec2(
                                        (drawer_rect.width() - 28.0).max(160.0),
                                        (drawer_rect.height() - 28.0).max(80.0),
                                    ));
                                    ui.horizontal(|ui| {
                                        theme::text(
                                            ui,
                                            &pill_label,
                                            theme::semibold(13.5),
                                            Color32::WHITE,
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if theme::icon_button(
                                                    ui,
                                                    Icon::X,
                                                    15.0,
                                                    Color32::from_white_alpha(190),
                                                    Color32::WHITE,
                                                    &gettext(locale, "Close"),
                                                )
                                                .clicked()
                                                {
                                                    app.gb.status_viewers_open = false;
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                    if entry.viewers.is_empty() {
                                        theme::text(
                                            ui,
                                            gettext(locale, "No views yet"),
                                            theme::regular(13.0),
                                            Color32::from_white_alpha(160),
                                        );
                                    } else {
                                        egui::ScrollArea::vertical()
                                            .id_salt(("gb-status-viewers-scroll", &entry.id))
                                            .max_height((drawer_h - 68.0).max(60.0))
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                for viewer in &entry.viewers {
                                                    let v_name =
                                                        viewer.name.clone().unwrap_or_else(|| {
                                                            app.display_name(&viewer.id)
                                                        });
                                                    let v_pic = app.avatar(&viewer.id);
                                                    ui.horizontal(|ui| {
                                                        let (av_rect, _) = ui.allocate_exact_size(
                                                            Vec2::splat(28.0),
                                                            Sense::hover(),
                                                        );
                                                        super::widgets::paint_avatar(
                                                            ui,
                                                            &palette,
                                                            av_rect,
                                                            &v_name,
                                                            &viewer.id,
                                                            v_pic.as_deref(),
                                                        );
                                                        ui.add_space(4.0);
                                                        theme::text(
                                                            ui,
                                                            &v_name,
                                                            theme::medium(13.0),
                                                            Color32::WHITE,
                                                        );
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                theme::text(
                                                                    ui,
                                                                    crate::gb::format_local_short(
                                                                        viewer.viewed_at,
                                                                    ),
                                                                    theme::regular(11.5),
                                                                    Color32::from_white_alpha(160),
                                                                );
                                                            },
                                                        );
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                            });
                                    }
                                });
                        }
                    } else {
                        let reply_area = Rect::from_min_max(
                            pos2(content_x, stage_rect.bottom() - reply_bar_h),
                            pos2(content_x + content_w, stage_rect.bottom() - 12.0),
                        );
                        let mut reply_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(reply_area)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        // Mathematically centered quick emoji reactions
                        reply_ui.horizontal(|ui| {
                            let reactions = ["😂", "😮", "😍", "😢", "👏", "🔥"];
                            let btn_size = 34.0;
                            let gap = 8.0;
                            ui.spacing_mut().item_spacing.x = gap;
                            let row_w = reactions.len() as f32 * btn_size
                                + (reactions.len().saturating_sub(1)) as f32 * gap;
                            let lead = ((content_w - row_w) / 2.0 - gap).max(0.0);
                            if lead > 0.0 {
                                ui.add_space(lead);
                            }
                            for emoji in reactions {
                                if ui
                                    .add(
                                        egui::Button::new(egui::RichText::new(emoji).size(18.0))
                                            .min_size(Vec2::splat(btn_size))
                                            .fill(Color32::from_white_alpha(22))
                                            .corner_radius(CornerRadius::same(17)),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    app.actions.push(Action::GbReplyStatus {
                                        sender: sender.clone(),
                                        status_id: entry.id.clone(),
                                        text: emoji.to_owned(),
                                    });
                                }
                            }
                        });
                        reply_ui.add_space(8.0);
                        let send_size = 40.0;
                        let input_row_rect = reply_ui
                            .allocate_exact_size(vec2(content_w, send_size), Sense::hover())
                            .0;
                        let mut input_row = reply_ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(input_row_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        input_row.spacing_mut().item_spacing.x = 10.0;
                        let pill_w = (content_w - send_size - 10.0).max(160.0);
                        let mut enter_pressed = false;
                        let liked = entry.liked;
                        let heart_fill = if liked {
                            palette.accent
                        } else {
                            Color32::from_white_alpha(26)
                        };
                        let heart_hover = if liked {
                            palette.accent_hover
                        } else {
                            Color32::from_white_alpha(46)
                        };
                        let heart_fg = if liked {
                            palette.on_accent
                        } else {
                            Color32::WHITE
                        };
                        let heart_tip = if liked {
                            gettext(locale, "Unlike status")
                        } else {
                            gettext(locale, "Like status")
                        };
                        if theme::circle_button(
                            &mut input_row,
                            Icon::Heart,
                            send_size,
                            heart_fill,
                            heart_hover,
                            heart_fg,
                            heart_tip.as_ref(),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::GbLikeStatus {
                                sender: sender.clone(),
                                status_id: entry.id.clone(),
                                like: !liked,
                            });
                        }
                        let pill_w = (pill_w - send_size - 8.0).max(120.0);
                        Frame::new()
                            .fill(Color32::from_white_alpha(26))
                            .stroke(Stroke::new(1.0, Color32::from_white_alpha(40)))
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(&mut input_row, |ui| {
                                ui.set_min_size(vec2((pill_w - 28.0).max(120.0), 20.0));
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut app.gb.status_reply_draft)
                                        .id(reply_id)
                                        .frame(Frame::NONE)
                                        .hint_text(
                                            egui::RichText::new(gettext(
                                                locale,
                                                "Reply to status…",
                                            ))
                                            .color(Color32::from_white_alpha(150)),
                                        )
                                        .desired_width((pill_w - 28.0).max(120.0))
                                        .font(theme::regular(14.0))
                                        .text_color(Color32::WHITE),
                                );
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    enter_pressed = true;
                                }
                            });
                        let send_clicked = theme::circle_button(
                            &mut input_row,
                            Icon::Send,
                            send_size,
                            palette.accent,
                            palette.accent_hover,
                            palette.on_accent,
                            &gettext(locale, "Send"),
                        )
                        .clicked();
                        if (enter_pressed || send_clicked)
                            && !app.gb.status_reply_draft.trim().is_empty()
                        {
                            let text = std::mem::take(&mut app.gb.status_reply_draft);
                            app.actions.push(Action::GbReplyStatus {
                                sender: sender.clone(),
                                status_id: entry.id.clone(),
                                text,
                            });
                        }
                    }
                } else {
                    // Empty state on right stage
                    let mut empty_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(stage_rect.shrink(40.0))
                            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
                    );
                    empty_ui.vertical_centered(|ui| {
                        ui.add_space((stage_rect.height() * 0.35).max(20.0));
                        theme::icon(ui, Icon::Eye, 42.0, Color32::from_white_alpha(80));
                        ui.add_space(10.0);
                        theme::text(
                            ui,
                            gettext(
                                locale,
                                "Select a contact on the left to view their statuses anonymously",
                            ),
                            theme::regular(14.0),
                            Color32::from_white_alpha(150),
                        );
                    });
                }
            }
        });

    if toggle_pause {
        app.gb.status_story_paused = !app.gb.status_story_paused;
        if let Some(f_idx) = current_flat_idx {
            let (s_idx, i_idx, _) = &flat[f_idx];
            let entry = &by_sender[&sender_order[*s_idx]][*i_idx];
            if entry.kind == StatusKind::Video
                && let Some(path) = &entry.media_path
            {
                let video_key = format!("status-video-{}", entry.id);
                app.video.toggle(&video_key, path);
            } else if app.gb.status_story_paused {
                app.gb.status_story_last_tick = None;
            } else {
                app.gb.status_story_last_tick = Some(std::time::Instant::now());
            }
        }
    }
    if step_prev
        && let Some(f_idx) = current_flat_idx
        && f_idx > 0
    {
        select_status(app, flat[f_idx - 1].2.clone());
    }
    if step_next && let Some(f_idx) = current_flat_idx {
        if f_idx + 1 < flat.len() {
            select_status(app, flat[f_idx + 1].2.clone());
        } else {
            app.video.stop();
            app.gb.status_selected = None;
        }
    }
    if close_viewer {
        app.video.stop();
        app.gb.status_video_started = None;
        app.gb.status_video_failed = None;
        app.gb.status_selected = None;
        app.gb.status_reply_draft.clear();
        app.dialog = None;
    }
}

fn show_statuses_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;

    // Publish Status section (modules 30 & 31)
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            theme::text(
                ui,
                gettext(locale, "Publish status"),
                theme::semibold(14.5),
                palette.text,
            );
            let busy = app.gb.status_publish_busy;
            ui.horizontal(|ui| {
                let text_w = (ui.available_width() - 140.0).max(160.0);
                ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut app.gb.status_publish_text)
                        .hint_text(gettext(locale, "Write a text status…").as_ref())
                        .desired_width(text_w)
                        .font(theme::regular(13.0))
                        .text_color(palette.text),
                );
                let can_post_text = !busy && !app.gb.status_publish_text.trim().is_empty();
                ui.add_enabled_ui(can_post_text, |ui| {
                    if theme::pill_button(ui, &palette, &gettext(locale, "Post text status"), true)
                        .clicked()
                    {
                        let text = std::mem::take(&mut app.gb.status_publish_text);
                        app.actions.push(Action::GbPublishStatusText {
                            text,
                            background_argb: None,
                            font: crate::gb::StatusTextFont::Sans,
                        });
                    }
                });
            });
            ui.add_space(4.0);
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.gb.status_publish_caption)
                    .hint_text(gettext(locale, "Optional caption for photo or video…").as_ref())
                    .desired_width(f32::INFINITY)
                    .font(theme::regular(12.5))
                    .text_color(palette.text),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    !busy,
                    egui::Checkbox::new(
                        &mut app.gb.status_publish_hd,
                        gettext(locale, "HD quality").as_ref(),
                    ),
                );
                theme::text(
                    ui,
                    gettext(locale, "Split long video:"),
                    theme::regular(12.0),
                    palette.secondary,
                );
                for secs in [30u32, 60u32] {
                    let selected = if secs == 60 {
                        app.gb.status_publish_seg_secs >= 60
                    } else {
                        app.gb.status_publish_seg_secs < 60
                    };
                    ui.add_enabled_ui(!busy, |ui| {
                        if theme::soft_button(ui, &palette, None, &format!("{secs}s"), selected)
                            .clicked()
                        {
                            app.gb.status_publish_seg_secs = secs;
                        }
                    });
                }
                ui.add_enabled_ui(!busy, |ui| {
                    if theme::soft_button(
                        ui,
                        &palette,
                        Some(Icon::Image),
                        &gettext(locale, "Post photo / long video…"),
                        false,
                    )
                    .clicked()
                    {
                        app.actions.push(Action::GbPickStatusMedia {
                            hd: app.gb.status_publish_hd,
                            segment_secs: app.gb.status_publish_seg_secs,
                            caption: app.gb.status_publish_caption.clone(),
                        });
                    }
                });
            });
            if busy || app.gb.status_publish_progress.is_some() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    theme::spinner(ui, 14.0, palette.accent);
                    let progress_text = if let Some((part, total)) = app.gb.status_publish_progress
                    {
                        gettext(locale, "Publishing part {part} of {total}…")
                            .replace("{part}", &part.to_string())
                            .replace("{total}", &total.to_string())
                    } else {
                        gettext(locale, "Publishing status…").into_owned()
                    };
                    theme::text(ui, progress_text, theme::medium(12.0), palette.accent);
                    ui.add_space(6.0);
                    if theme::soft_button(ui, &palette, None, &gettext(locale, "Cancel"), false)
                        .clicked()
                    {
                        app.actions.push(Action::GbCancelStatusPublish);
                    }
                });
            }
        });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        theme::text(
            ui,
            gettext(locale, "Captured statuses"),
            theme::semibold(16.0),
            palette.text,
        );
        ui.add_space(8.0);
        if app.settings.gb.anonymous_status_view
            || app.settings.gb.ghost_mode
            || app.settings.gb.hide_second_tick
        {
            theme::text(
                ui,
                gettext(locale, "• Anonymous viewing active"),
                theme::medium(12.0),
                palette.accent,
            );
        }
    });
    theme::text(
        ui,
        gettext(
            locale,
            "New statuses received while WhatZap Desktop is connected appear here automatically.",
        ),
        theme::regular(12.0),
        palette.secondary,
    );
    ui.add_space(4.0);
    if app.gb.statuses.is_empty() {
        theme::text(
            ui,
            gettext(locale, "No statuses received yet in this session."),
            theme::regular(13.0),
            palette.dim,
        );
    } else {
        let statuses: Vec<_> = app
            .gb
            .statuses
            .iter()
            .filter(|entry| !app.status_sender_muted(&entry.sender))
            .cloned()
            .collect();
        let compact_our_ids: Vec<String> = app.our_ids().into_iter().map(str::to_owned).collect();
        egui::ScrollArea::vertical()
            .max_height(310.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in &statuses {
                    let is_own = compact_our_ids.iter().any(|me| me == &entry.sender);
                    let selected = app.gb.status_selected.as_deref() == Some(entry.id.as_str());
                    let watching = app
                        .settings
                        .gb
                        .notify_status_contacts
                        .iter()
                        .any(|id| id == &entry.sender);
                    let who = if is_own {
                        gettext(locale, "My status").into_owned()
                    } else {
                        entry
                            .sender_name
                            .clone()
                            .unwrap_or_else(|| app.display_name(&entry.sender))
                    };
                    let kind_lbl = match entry.kind {
                        StatusKind::Text => gettext(locale, "Text"),
                        StatusKind::Image => gettext(locale, "Photo"),
                        StatusKind::Video => gettext(locale, "Video"),
                    };
                    Frame::new()
                        .fill(if selected {
                            palette.surface_active
                        } else {
                            palette.surface
                        })
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                theme::text(ui, &who, theme::semibold(13.5), palette.text);
                                theme::text(
                                    ui,
                                    format!(
                                        "• {kind_lbl} • {}",
                                        crate::gb::format_local_short(entry.timestamp)
                                    ),
                                    theme::regular(12.0),
                                    palette.secondary,
                                );
                                if is_own {
                                    let views_txt = gettext(locale, "Viewed by {count}")
                                        .replace("{count}", &entry.viewers.len().to_string());
                                    theme::text(
                                        ui,
                                        format!("• {views_txt}"),
                                        theme::medium(12.0),
                                        palette.accent,
                                    );
                                }
                                if entry.deleted_by_sender {
                                    theme::text(
                                        ui,
                                        gettext(locale, "• Deleted by sender (preserved)"),
                                        theme::medium(12.0),
                                        palette.danger,
                                    );
                                }
                                if !is_own
                                    && theme::icon_button(
                                        ui,
                                        Icon::EyeOff,
                                        14.0,
                                        palette.secondary,
                                        palette.accent,
                                        &gettext(locale, "Hide status updates from this contact"),
                                    )
                                    .on_hover_text(
                                        gettext(locale, "Hide status updates from this contact")
                                            .as_ref(),
                                    )
                                    .clicked()
                                {
                                    app.actions.push(Action::GbSetStatusMute {
                                        chat: entry.sender.clone(),
                                        muted: true,
                                    });
                                }
                                let bell_tip = if watching {
                                    gettext(locale, "Stop watching this contact's statuses")
                                } else {
                                    gettext(locale, "Notify when this contact posts a status")
                                };
                                if theme::icon_button(
                                    ui,
                                    if watching { Icon::Bell } else { Icon::BellOff },
                                    14.0,
                                    if watching {
                                        palette.accent
                                    } else {
                                        palette.secondary
                                    },
                                    palette.accent,
                                    &bell_tip,
                                )
                                .on_hover_text(bell_tip.as_ref())
                                .clicked()
                                {
                                    app.actions
                                        .push(Action::GbToggleWatchStatus(entry.sender.clone()));
                                }
                            });
                            if let Some(txt) = &entry.text {
                                ui.add_space(3.0);
                                theme::text(ui, txt, theme::regular(13.0), palette.text);
                            }
                            if selected
                                && entry.kind == StatusKind::Image
                                && let Some(path) = &entry.media_path
                            {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Image::new(crate::util::image_uri(path))
                                        .max_size(Vec2::new(480.0, 260.0))
                                        .corner_radius(CornerRadius::same(6)),
                                );
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let view_lbl = if selected {
                                    gettext(locale, "Hide")
                                } else {
                                    gettext(locale, "View")
                                };
                                if theme::soft_button(
                                    ui,
                                    &palette,
                                    Some(Icon::Eye),
                                    &view_lbl,
                                    selected,
                                )
                                .clicked()
                                {
                                    if selected {
                                        app.gb.status_selected = None;
                                    } else {
                                        app.gb.status_selected = Some(entry.id.clone());
                                        app.actions
                                            .push(Action::GbMarkStatusViewed(entry.id.clone()));
                                    }
                                }
                                if let Some(path) = &entry.media_path {
                                    if theme::soft_button(
                                        ui,
                                        &palette,
                                        Some(Icon::Download),
                                        &gettext(locale, "Download status"),
                                        false,
                                    )
                                    .clicked()
                                    {
                                        app.actions.push(Action::GbSaveStatus(entry.id.clone()));
                                    }
                                    if entry.kind == StatusKind::Video
                                        && theme::soft_button(
                                            ui,
                                            &palette,
                                            Some(Icon::Play),
                                            &gettext(locale, "Open video"),
                                            false,
                                        )
                                        .clicked()
                                    {
                                        app.actions.push(Action::PreviewImage {
                                            path: path.clone(),
                                            chat: entry.sender.clone(),
                                            message: entry.id.clone(),
                                            card: None,
                                        });
                                    }
                                }
                            });
                        });
                    ui.add_space(6.0);
                }
            });
    }
    ui.add_space(4.0);
    if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}

fn show_chat_privacy_dialog(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    let locale = app.locale;
    let palette = app.palette;
    let is_group = ChatKind::from_id(chat) == ChatKind::Group;
    let name = app
        .chat(chat)
        .map(|c| app.chat_title(c))
        .unwrap_or_else(|| app.display_name(chat));

    let draft_id = egui::Id::unique("gb-chat-privacy-draft");
    let stored: Option<(String, ChatPrivacyOverride, ChatMediaVisibility)> =
        ui.data_mut(|d| d.get_temp(draft_id));
    let (mut draft, mut media_vis) = match stored {
        Some((ref saved_chat, ov, vis)) if saved_chat == chat => (ov, vis),
        _ => (
            app.settings.gb.chat_privacy_for(chat),
            app.settings
                .gb
                .media_visibility_for_account(&app.account().id, chat),
        ),
    };

    theme::text(
        ui,
        gettext(locale, "Chat privacy: {name}").replace("{name}", &name),
        theme::semibold(16.0),
        palette.text,
    );
    theme::paragraph(
        ui,
        gettext(
            locale,
            "Overrides global privacy settings for this conversation only.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );
    ui.add_space(4.0);

    ui.checkbox(
        &mut draft.hide_blue_ticks,
        gettext(locale, "Hide blue ticks (read receipts)").as_ref(),
    );
    ui.checkbox(
        &mut draft.hide_second_tick,
        gettext(locale, "Hide 2nd tick (passive delivery receipt)").as_ref(),
    );
    ui.checkbox(
        &mut draft.hide_typing_recording,
        gettext(locale, "Hide typing and recording indicator").as_ref(),
    );
    if !is_group {
        ui.checkbox(
            &mut draft.hide_status_view,
            gettext(locale, "Hide status view receipt").as_ref(),
        );
    }
    if is_group {
        ui.checkbox(
            &mut draft.ghost_mode,
            gettext(
                locale,
                "Group ghost mode (hide receipts, typing, and pause auto-replies)",
            )
            .as_ref(),
        );
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        theme::text(
            ui,
            gettext(locale, "View-once preservation:"),
            theme::medium(12.5),
            palette.secondary,
        );
        let vo_label = match draft.hide_view_once {
            None => gettext(locale, "Inherit global"),
            Some(true) => gettext(locale, "Always preserve"),
            Some(false) => gettext(locale, "Do not preserve"),
        };
        egui::ComboBox::from_id_salt("gb-chat-privacy-view-once")
            .selected_text(vo_label)
            .width(160.0)
            .show_ui(ui, |ui| {
                for (val, lbl) in [
                    (None, "Inherit global"),
                    (Some(true), "Always preserve"),
                    (Some(false), "Do not preserve"),
                ] {
                    if ui
                        .selectable_label(draft.hide_view_once == val, gettext(locale, lbl))
                        .clicked()
                    {
                        draft.hide_view_once = val;
                    }
                }
            });
    });

    ui.add_space(6.0);
    theme::text(
        ui,
        gettext(locale, "Media visibility"),
        theme::semibold(13.5),
        palette.text,
    );
    ui.checkbox(
        &mut media_vis.hide_in_chat,
        gettext(locale, "Hide in chat").as_ref(),
    );
    ui.checkbox(
        &mut media_vis.skip_external_save,
        gettext(locale, "Keep in private cache (skip download folder)").as_ref(),
    );
    ui.checkbox(
        &mut media_vis.skip_media_export,
        gettext(locale, "Skip media export").as_ref(),
    );

    ui.add_space(8.0);
    let mut clear_draft = false;
    ui.horizontal(|ui| {
        if theme::pill_button(ui, &palette, &gettext(locale, "Save"), true).clicked() {
            app.actions
                .push(Action::GbSetChatPrivacy(chat.to_owned(), draft));
            app.actions
                .push(Action::GbSetChatMediaVisibility(chat.to_owned(), media_vis));
            app.dialog = None;
            clear_draft = true;
        }
        if theme::soft_button(
            ui,
            &palette,
            None,
            &gettext(locale, "Reset to global"),
            false,
        )
        .clicked()
        {
            app.actions
                .push(Action::GbClearChatPrivacy(chat.to_owned()));
            app.actions.push(Action::GbSetChatMediaVisibility(
                chat.to_owned(),
                ChatMediaVisibility::default(),
            ));
            app.dialog = None;
            clear_draft = true;
        }
        if theme::soft_button(ui, &palette, None, &gettext(locale, "Cancel"), false).clicked() {
            app.dialog = None;
            clear_draft = true;
        }
    });

    ui.data_mut(|d| {
        if clear_draft {
            d.remove::<(String, ChatPrivacyOverride, ChatMediaVisibility)>(draft_id);
        } else {
            d.insert_temp(draft_id, (chat.to_owned(), draft, media_vis));
        }
    });
}

fn show_call_blocker_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;

    theme::text(
        ui,
        gettext(locale, "Call blocker"),
        theme::semibold(16.0),
        palette.text,
    );
    theme::paragraph(
        ui,
        gettext(
            locale,
            "Choose which contacts can call you, or block calls from unknown numbers.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );

    ui.horizontal(|ui| {
        let mut block_unknown = app.settings.gb.block_unknown_callers;
        let resp = widgets::switch(ui, &palette, &mut block_unknown);
        theme::reveal_focus(&resp);
        if resp.changed() {
            app.settings.gb.block_unknown_callers = block_unknown;
            app.actions.push(Action::GbSyncSettings);
        }
        theme::text(
            ui,
            gettext(locale, "Block unknown callers"),
            theme::medium(13.5),
            palette.text,
        );
    });

    ui.add_space(6.0);
    let blocked: Vec<(String, CallBlockAction)> = app
        .settings
        .gb
        .blocked_callers
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    theme::text(
        ui,
        gettext(locale, "Blocked callers ({count})").replace("{count}", &blocked.len().to_string()),
        theme::medium(13.0),
        palette.text,
    );
    if blocked.is_empty() {
        theme::text(
            ui,
            gettext(locale, "No per-contact call rules yet."),
            theme::regular(12.0),
            palette.dim,
        );
    } else {
        egui::ScrollArea::vertical()
            .id_salt("gb-blocked-callers-list")
            .max_height(130.0)
            .show(ui, |ui| {
                for (jid, action) in &blocked {
                    let label = app
                        .chat(jid)
                        .map(|c| app.chat_title(c))
                        .unwrap_or_else(|| app.display_name(jid));
                    ui.horizontal(|ui| {
                        theme::text(ui, &label, theme::regular(12.5), palette.text);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(gettext(locale, "Allow")).clicked() {
                                app.actions.push(Action::GbSetCallBlock(jid.clone(), None));
                            }
                            egui::ComboBox::from_id_salt(("gb-call-rule-existing", jid))
                                .selected_text(crate::i18n::localized(locale, action.label()))
                                .width(130.0)
                                .show_ui(ui, |ui| {
                                    for opt in CallBlockAction::ALL {
                                        if ui
                                            .selectable_label(
                                                *action == opt,
                                                crate::i18n::localized(locale, opt.label()),
                                            )
                                            .clicked()
                                        {
                                            app.actions.push(Action::GbSetCallBlock(
                                                jid.clone(),
                                                Some(opt),
                                            ));
                                        }
                                    }
                                });
                        });
                    });
                }
            });
    }

    ui.add_space(6.0);
    theme::text(
        ui,
        gettext(locale, "Contacts"),
        theme::medium(13.0),
        palette.text,
    );
    ui.add(
        egui::TextEdit::singleline(&mut app.gb.call_blocker_search)
            .hint_text(gettext(locale, "Search contacts…").as_ref())
            .desired_width(f32::INFINITY)
            .font(theme::regular(13.0))
            .text_color(palette.text),
    );
    let needle = app.gb.call_blocker_search.trim().to_lowercase();
    let contacts: Vec<(String, String)> = app
        .chats
        .iter()
        .filter(|c| !c.is_group() && !c.is_channel())
        .map(|c| (c.id.clone(), app.chat_title(c)))
        .filter(|(_, name)| needle.is_empty() || name.to_lowercase().contains(&needle))
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("gb-call-blocker-contacts")
        .max_height(180.0)
        .show(ui, |ui| {
            for (jid, name) in &contacts {
                let current = app.settings.gb.blocked_callers.get(jid).copied();
                let current_lbl = match current {
                    None => gettext(locale, "Allow"),
                    Some(act) => crate::i18n::localized(locale, act.label()),
                };
                ui.horizontal(|ui| {
                    theme::text(ui, name, theme::regular(12.5), palette.text);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::ComboBox::from_id_salt(("gb-call-rule-contact", jid))
                            .selected_text(current_lbl)
                            .width(135.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(current.is_none(), gettext(locale, "Allow"))
                                    .clicked()
                                {
                                    app.actions.push(Action::GbSetCallBlock(jid.clone(), None));
                                }
                                for opt in CallBlockAction::ALL {
                                    if ui
                                        .selectable_label(
                                            current == Some(opt),
                                            crate::i18n::localized(locale, opt.label()),
                                        )
                                        .clicked()
                                    {
                                        app.actions
                                            .push(Action::GbSetCallBlock(jid.clone(), Some(opt)));
                                    }
                                }
                            });
                    });
                });
            }
        });

    ui.add_space(6.0);
    if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}

fn show_selective_cleanup_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let busy = app.gb.cleanup_busy;
    let mut filter_changed = false;

    theme::text(
        ui,
        gettext(locale, "Selective message cleanup"),
        theme::semibold(16.0),
        palette.text,
    );
    theme::paragraph(
        ui,
        gettext(
            locale,
            "Filter local archived messages and cached files, preview the impact, and clean safely.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );

    // Scope selector
    let chat_choices: Vec<(String, String)> = app
        .chats
        .iter()
        .map(|c| (c.id.clone(), app.chat_title(c)))
        .collect();
    let scope_label = match app.gb.cleanup_filter.chat.as_deref() {
        None => gettext(locale, "All chats").into_owned(),
        Some(id) => chat_choices
            .iter()
            .find(|(cid, _)| cid == id)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| app.display_name(id)),
    };
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal(|ui| {
            theme::text(
                ui,
                gettext(locale, "Scope:"),
                theme::medium(12.5),
                palette.secondary,
            );
            egui::ComboBox::from_id_salt("gb-cleanup-scope")
                .selected_text(&scope_label)
                .width(260.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            app.gb.cleanup_filter.chat.is_none(),
                            gettext(locale, "All chats"),
                        )
                        .clicked()
                    {
                        app.gb.cleanup_filter.chat = None;
                        filter_changed = true;
                    }
                    for (id, name) in &chat_choices {
                        let selected = app.gb.cleanup_filter.chat.as_deref() == Some(id.as_str());
                        if ui.selectable_label(selected, name).clicked() {
                            app.gb.cleanup_filter.chat = Some(id.clone());
                            filter_changed = true;
                        }
                    }
                });
        });

        ui.add_space(4.0);
        theme::text(
            ui,
            gettext(locale, "Message types (leave all unchecked for all types):"),
            theme::medium(12.5),
            palette.secondary,
        );
        ui.horizontal_wrapped(|ui| {
            for (kind_key, label) in [
                ("text", "Text"),
                ("image", "Photos"),
                ("video", "Videos"),
                ("audio", "Audio"),
                ("document", "Documents"),
                ("sticker", "Stickers"),
            ] {
                let mut checked = app.gb.cleanup_filter.kinds.iter().any(|k| k == kind_key);
                if ui
                    .checkbox(&mut checked, gettext(locale, label).as_ref())
                    .changed()
                {
                    if checked {
                        app.gb.cleanup_filter.kinds.push(kind_key.to_owned());
                    } else {
                        app.gb.cleanup_filter.kinds.retain(|k| k != kind_key);
                    }
                    filter_changed = true;
                }
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            theme::text(
                ui,
                gettext(locale, "Message age:"),
                theme::medium(12.5),
                palette.secondary,
            );
            let age_label = match app.gb.cleanup_filter.older_than_days {
                None => gettext(locale, "All"),
                Some(7) => gettext(locale, "Older than 7 days"),
                Some(30) => gettext(locale, "Older than 30 days"),
                Some(90) => gettext(locale, "Older than 90 days"),
                Some(365) => gettext(locale, "Older than 365 days"),
                Some(_) => gettext(locale, "Custom"),
            };
            egui::ComboBox::from_id_salt("gb-cleanup-age")
                .selected_text(age_label)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for (days, lbl) in [
                        (None, "All"),
                        (Some(7), "Older than 7 days"),
                        (Some(30), "Older than 30 days"),
                        (Some(90), "Older than 90 days"),
                        (Some(365), "Older than 365 days"),
                    ] {
                        if ui
                            .selectable_label(
                                app.gb.cleanup_filter.older_than_days == days,
                                gettext(locale, lbl),
                            )
                            .clicked()
                        {
                            app.gb.cleanup_filter.older_than_days = days;
                            filter_changed = true;
                        }
                    }
                });
        });

        ui.add_space(4.0);
        if ui
            .checkbox(
                &mut app.gb.cleanup_filter.exclude_starred,
                gettext(locale, "Exclude starred").as_ref(),
            )
            .changed()
        {
            filter_changed = true;
        }
        if ui
            .checkbox(
                &mut app.gb.cleanup_filter.exclude_pinned,
                gettext(locale, "Exclude pinned").as_ref(),
            )
            .changed()
        {
            filter_changed = true;
        }
        if ui
            .checkbox(
                &mut app.gb.cleanup_filter.delete_media_files,
                gettext(locale, "Delete cached media files").as_ref(),
            )
            .changed()
        {
            filter_changed = true;
        }
        if ui
            .checkbox(
                &mut app.gb.cleanup_filter.prevent_replay,
                gettext(locale, "Prevent replay").as_ref(),
            )
            .changed()
        {
            filter_changed = true;
        }
    });

    if filter_changed {
        app.gb.cleanup_preview = None;
    }

    if let Some(preview) = &app.gb.cleanup_preview {
        ui.add_space(4.0);
        let mb = format!("{:.2}", preview.estimated_bytes as f64 / (1024.0 * 1024.0));
        Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                theme::text(
                    ui,
                    gettext(
                        locale,
                        "Preview: {messages} message(s) • {media} media file(s) • {mb} MB",
                    )
                    .replace("{messages}", &preview.message_count.to_string())
                    .replace("{media}", &preview.media_count.to_string())
                    .replace("{mb}", &mb),
                    theme::medium(12.5),
                    palette.text,
                );
            });
    }

    if let Some(status) = &app.gb.cleanup_status {
        ui.add_space(4.0);
        theme::paragraph(ui, status, theme::regular(12.5), palette.accent);
    }

    ui.add_space(8.0);
    let mut trigger_preview = false;
    let mut trigger_execute = false;
    let mut close_dialog = false;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!busy, |ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Eye),
                &gettext(locale, "Preview"),
                false,
            )
            .clicked()
            {
                trigger_preview = true;
            }
            if super::dialogs::danger_button(ui, app, &gettext(locale, "Clean now")).clicked() {
                trigger_execute = true;
            }
        });
        if busy {
            theme::spinner(ui, 16.0, palette.accent);
        }
        if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
            close_dialog = true;
        }
    });
    if trigger_preview {
        app.actions.push(Action::GbPreviewSelectiveCleanup);
    }
    if trigger_execute {
        app.actions.push(Action::GbExecuteSelectiveCleanup);
    }
    if close_dialog {
        app.dialog = None;
    }
}

fn show_backup_restore_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let busy = app.gb.backup_busy;

    theme::text(
        ui,
        gettext(locale, "Local backup & restore (.zfbackup)"),
        theme::semibold(16.0),
        palette.text,
    );
    theme::paragraph(
        ui,
        gettext(
            locale,
            "Export your settings, GB rules, chat archive, and optional stickers or cached media into a single .zfbackup file.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );

    // Export section
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            theme::text(
                ui,
                gettext(locale, "Export .zfbackup"),
                theme::semibold(13.5),
                palette.text,
            );
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut app.gb.backup_passphrase)
                    .password(true)
                    .hint_text(gettext(locale, "Optional passphrase to encrypt backup…").as_ref())
                    .desired_width(f32::INFINITY)
                    .font(theme::regular(13.0))
                    .text_color(palette.text),
            );
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    !busy,
                    egui::Checkbox::new(
                        &mut app.gb.backup_include_stickers,
                        gettext(locale, "Include stickers").as_ref(),
                    ),
                );
                ui.add_enabled(
                    !busy,
                    egui::Checkbox::new(
                        &mut app.gb.backup_include_media,
                        gettext(locale, "Include media").as_ref(),
                    ),
                );
            });
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy, |ui| {
                if theme::pill_button(ui, &palette, &gettext(locale, "Export backup…"), true)
                    .clicked()
                {
                    app.actions.push(Action::GbExportBackup);
                }
            });
        });

    ui.add_space(6.0);

    // Restore section
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            theme::text(
                ui,
                gettext(locale, "Restore .zfbackup"),
                theme::semibold(13.5),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Enter the passphrase above if the backup is encrypted, then select a .zfbackup file to restore.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy, |ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Archive),
                    &gettext(locale, "Restore from backup…"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::GbImportBackup);
                }
            });
        });

    if busy {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Working on backup…"),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    }
    if let Some(status) = &app.gb.backup_status {
        ui.add_space(4.0);
        theme::paragraph(ui, status, theme::regular(12.5), palette.accent);
    }

    ui.add_space(6.0);
    if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}

fn show_history_transfer_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    let busy = app.gb.transfer_busy;
    let pass_ok = app.gb.transfer_passphrase.chars().count() >= 4;

    theme::text(
        ui,
        gettext(locale, "Device history transfer (.zftransfer)"),
        theme::semibold(16.0),
        palette.text,
    );
    Frame::new()
        .fill(palette.surface_active)
        .stroke(Stroke::new(1.0, palette.accent))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Security note: session.db is never copied, keeping your end-to-end encryption keys safe across devices.",
                ),
                theme::regular(12.5),
                palette.text,
            );
        });

    ui.add_space(4.0);
    ui.add_enabled(
        !busy,
        egui::TextEdit::singleline(&mut app.gb.transfer_passphrase)
            .password(true)
            .hint_text(gettext(locale, "Transfer passphrase (at least 4 characters)…").as_ref())
            .desired_width(f32::INFINITY)
            .font(theme::regular(13.0))
            .text_color(palette.text),
    );
    if !pass_ok {
        theme::text(
            ui,
            gettext(
                locale,
                "Enter a passphrase of at least 4 characters to export or import.",
            ),
            theme::regular(11.5),
            palette.secondary,
        );
    }

    ui.add_space(4.0);
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            theme::text(
                ui,
                gettext(locale, "Export .zftransfer"),
                theme::semibold(13.5),
                palette.text,
            );
            ui.add_enabled(
                !busy,
                egui::Checkbox::new(
                    &mut app.gb.transfer_include_media,
                    gettext(locale, "Include media").as_ref(),
                ),
            );
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy && pass_ok, |ui| {
                if theme::pill_button(ui, &palette, &gettext(locale, "Export history…"), true)
                    .clicked()
                {
                    app.actions.push(Action::GbExportTransfer);
                }
            });
        });

    ui.add_space(6.0);
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            theme::text(
                ui,
                gettext(locale, "Merge import .zftransfer"),
                theme::semibold(13.5),
                palette.text,
            );
            theme::paragraph(
                ui,
                gettext(
                    locale,
                    "Merges chats and messages from another device without overwriting newer local messages.",
                ),
                theme::regular(12.0),
                palette.secondary,
            );
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy && pass_ok, |ui| {
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Smartphone),
                    &gettext(locale, "Import history…"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::GbImportTransfer);
                }
            });
        });

    if busy {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                gettext(locale, "Transferring history…"),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    }
    if let Some(status) = &app.gb.transfer_status {
        ui.add_space(4.0);
        theme::paragraph(ui, status, theme::regular(12.5), palette.accent);
    }

    ui.add_space(6.0);
    if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}

/// Modern icon-driven Download Manager panel embedded in Settings → Storage & files
/// and also shown when opened from the navigation rail's active downloads indicator.
pub(super) fn download_manager_card(ui: &mut egui::Ui, app: &mut App) {
    let locale = app.locale;
    let palette = app.palette;
    let paused = app.settings.gb.download_rules.paused;
    let mut master_auto = app.account().settings.auto_download;
    let downloads = app.gb.active_downloads.clone();

    // Header bar: icon + title + live status pill + Pause/Resume button
    ui.horizontal(|ui| {
        theme::icon(
            ui,
            Icon::Download,
            18.0,
            if paused {
                palette.warning
            } else if master_auto {
                palette.accent
            } else {
                palette.secondary
            },
        );
        theme::text(
            ui,
            gettext(locale, "Download manager"),
            theme::semibold(15.0),
            palette.text,
        );
        let (status_txt, status_col) = if paused {
            (gettext(locale, "Paused"), palette.warning)
        } else if master_auto {
            (gettext(locale, "Active"), palette.accent)
        } else {
            (gettext(locale, "Manual"), palette.dim)
        };
        Frame::new()
            .fill(status_col.gamma_multiply(0.16))
            .corner_radius(CornerRadius::same(99))
            .inner_margin(Margin::symmetric(8, 2))
            .show(ui, |ui| {
                theme::text(ui, status_txt.as_ref(), theme::medium(11.0), status_col);
            });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (icon, lbl) = if paused {
                (Icon::Play, gettext(locale, "Resume downloads"))
            } else {
                (Icon::Pause, gettext(locale, "Pause all downloads"))
            };
            if theme::soft_button(ui, &palette, Some(icon), &lbl, paused).clicked() {
                app.actions.push(Action::GbPauseDownloads(!paused));
            }
        });
    });

    ui.add_space(6.0);

    // Master auto-download toggle (including background & tray)
    let mut rules_changed = false;
    let mut settings_changed = false;
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    theme::text(
                        ui,
                        gettext(locale, "Auto-download incoming media"),
                        theme::semibold(13.5),
                        palette.text,
                    );
                    theme::paragraph(
                        ui,
                        gettext(
                            locale,
                            "Downloads selected media types as soon as messages arrive, even in the background or tray.",
                        ),
                        theme::regular(11.5),
                        palette.secondary,
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let resp = widgets::switch(ui, &palette, &mut master_auto);
                    theme::reveal_focus(&resp);
                    if resp.changed() {
                        app.account_mut().settings.auto_download = master_auto;
                        app.account_mut().mark_settings_dirty();
                        if master_auto {
                            let r = &mut app.settings.gb.download_rules;
                            if !r.auto_photos && !r.auto_audio && !r.auto_videos && !r.auto_documents
                            {
                                r.auto_photos = true;
                                r.auto_audio = true;
                                r.auto_documents = true;
                                rules_changed = true;
                            }
                        }
                        settings_changed = true;
                    }
                });
            });

            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                Stroke::new(1.0, palette.outline),
            );
            ui.add_space(2.0);

            theme::text(
                ui,
                gettext(locale, "Auto-download media types"),
                theme::medium(12.5),
                palette.secondary,
            );
            // Modern icon-backed selectable toggle chips for each media category.
            let mut toggled_non_sticker_on = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                let rules = &mut app.settings.gb.download_rules;
                let items: [(Icon, &str, &mut bool, bool); 5] = [
                    (Icon::Image, "Photos", &mut rules.auto_photos, true),
                    (Icon::Mic, "Audio", &mut rules.auto_audio, true),
                    (Icon::Video, "Videos", &mut rules.auto_videos, true),
                    (Icon::FileText, "Documents", &mut rules.auto_documents, true),
                    (Icon::Sticker, "Stickers", &mut rules.auto_stickers, false),
                ];
                for (icon, key, flag, needs_master) in items {
                    let lbl = gettext(locale, key);
                    let active = *flag && (!needs_master || master_auto);
                    let fill = if active {
                        palette.accent.gamma_multiply(0.18)
                    } else {
                        palette.panel
                    };
                    let stroke = if active {
                        Stroke::new(1.0, palette.accent.gamma_multiply(0.55))
                    } else {
                        Stroke::new(1.0, palette.outline)
                    };
                    let fg = if active {
                        palette.accent
                    } else {
                        palette.secondary
                    };
                    let resp = Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(99))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                theme::icon(ui, icon, 14.0, fg);
                                theme::text(ui, lbl.as_ref(), theme::medium(12.5), fg);
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.clicked() {
                        if needs_master && !master_auto {
                            *flag = true;
                            toggled_non_sticker_on = true;
                        } else {
                            *flag = !*flag;
                        }
                        rules_changed = true;
                    }
                }
            });
            if toggled_non_sticker_on {
                app.account_mut().settings.auto_download = true;
                app.account_mut().mark_settings_dirty();
                settings_changed = true;
            }

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::FileText, 14.0, palette.secondary);
                theme::text(
                    ui,
                    gettext(locale, "Max auto-download (MB):"),
                    theme::regular(12.5),
                    palette.secondary,
                );
                rules_changed |= ui
                    .add(
                        egui::Slider::new(&mut app.settings.gb.download_rules.max_auto_mb, 1..=512)
                            .suffix(" MB"),
                    )
                    .changed();
            });
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Refresh, 14.0, palette.secondary);
                theme::text(
                    ui,
                    gettext(locale, "Max concurrent downloads:"),
                    theme::regular(12.5),
                    palette.secondary,
                );
                rules_changed |= ui
                    .add(egui::Slider::new(
                        &mut app.settings.gb.download_rules.max_concurrent,
                        1..=8,
                    ))
                    .changed();
            });
        });
    if settings_changed {
        app.actions.push(Action::SettingsChanged);
    }
    if rules_changed {
        app.actions.push(Action::GbSyncSettings);
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        theme::icon(ui, Icon::Clock, 14.0, palette.secondary);
        theme::text(
            ui,
            gettext(locale, "Active downloads ({count})")
                .replace("{count}", &downloads.len().to_string()),
            theme::medium(13.0),
            palette.text,
        );
    });
    ui.add_space(4.0);
    if downloads.is_empty() {
        Frame::new()
            .fill(palette.surface.gamma_multiply(0.55))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::CircleCheck, 15.0, palette.dim);
                    theme::text(
                        ui,
                        gettext(locale, "No active or queued downloads."),
                        theme::regular(12.5),
                        palette.dim,
                    );
                });
            });
    } else {
        egui::ScrollArea::vertical()
            .id_salt("gb-active-downloads")
            .max_height(220.0)
            .show(ui, |ui| {
                for item in &downloads {
                    let size_lbl = format_download_bytes(item.size);
                    let status_lbl = if item.queued {
                        gettext(locale, "Queued").into_owned()
                    } else {
                        format!("{}%", item.percent.min(100))
                    };
                    let item_icon = match item.name.as_str() {
                        "Photo" => Icon::Image,
                        "Video" => Icon::Video,
                        "Audio" => Icon::Mic,
                        "Sticker" => Icon::Sticker,
                        _ => Icon::FileText,
                    };
                    Frame::new()
                        .fill(palette.surface)
                        .stroke(Stroke::new(1.0, palette.outline))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                theme::icon(ui, item_icon, 16.0, palette.accent);
                                let display_name: std::borrow::Cow<'_, str> =
                                    match item.name.as_str() {
                                        "Photo" => gettext(locale, "Photo"),
                                        "Video" => gettext(locale, "Video"),
                                        "Audio" => gettext(locale, "Audio"),
                                        "Sticker" => gettext(locale, "Sticker"),
                                        "Document" => gettext(locale, "Document"),
                                        other => std::borrow::Cow::Borrowed(other),
                                    };
                                theme::text(
                                    ui,
                                    display_name.as_ref(),
                                    theme::medium(12.5),
                                    palette.text,
                                );
                                theme::text(
                                    ui,
                                    format!("• {size_lbl} • {status_lbl}"),
                                    theme::regular(11.5),
                                    palette.secondary,
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::icon_button(
                                            ui,
                                            Icon::X,
                                            14.0,
                                            palette.secondary,
                                            palette.danger,
                                            &gettext(locale, "Cancel"),
                                        )
                                        .clicked()
                                        {
                                            app.actions.push(Action::GbCancelDownload {
                                                chat: item.chat.clone(),
                                                message: item.message.clone(),
                                                card: item.card,
                                            });
                                        }
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.add(
                                egui::ProgressBar::new((item.percent.min(100) as f32) / 100.0)
                                    .fill(palette.accent)
                                    .desired_height(5.0),
                            );
                        });
                    ui.add_space(4.0);
                }
            });
    }
}

fn show_downloads_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    download_manager_card(ui, app);
    ui.add_space(6.0);
    if theme::soft_button(ui, &palette, None, &gettext(locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}

fn format_download_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn show_broadcast_dialog(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let palette = app.palette;
    theme::text(
        ui,
        gettext(app.locale, "Broadcast / Bulk send"),
        theme::semibold(16.0),
        palette.text,
    );
    theme::text(
        ui,
        gettext(
            app.locale,
            "Choose the target chats and write your message once.",
        ),
        theme::regular(12.5),
        palette.secondary,
    );
    ui.add(
        egui::TextEdit::singleline(&mut app.gb.draft_broadcast_search)
            .hint_text(gettext(app.locale, "Filter chats…").as_ref())
            .desired_width(f32::INFINITY)
            .font(theme::regular(13.0))
            .text_color(palette.text),
    );
    let needle = app.gb.draft_broadcast_search.trim().to_lowercase();
    let chats: Vec<(String, String)> = app
        .chats
        .iter()
        .filter(|c| !c.is_channel())
        .map(|c| (c.id.clone(), app.chat_title(c)))
        .filter(|(_, name)| needle.is_empty() || name.to_lowercase().contains(&needle))
        .collect();
    egui::ScrollArea::vertical()
        .max_height(200.0)
        .show(ui, |ui| {
            for (id, name) in &chats {
                let mut checked = app.gb.draft_broadcast_targets.contains(id);
                if ui.checkbox(&mut checked, name).changed() {
                    if checked {
                        app.gb.draft_broadcast_targets.insert(id.clone());
                    } else {
                        app.gb.draft_broadcast_targets.remove(id);
                    }
                }
            }
        });
    ui.add(
        egui::TextEdit::multiline(&mut app.gb.draft_broadcast_text)
            .hint_text(gettext(app.locale, "Type the message to broadcast…").as_ref())
            .desired_width(f32::INFINITY)
            .desired_rows(3)
            .font(theme::regular(13.0))
            .text_color(palette.text),
    );
    let selected = app.gb.draft_broadcast_targets.len();
    ui.horizontal(|ui| {
        if theme::pill_button(
            ui,
            &palette,
            &gettext(locale, "Send to {count}").replace("{count}", &selected.to_string()),
            true,
        )
        .clicked()
        {
            app.actions.push(Action::GbSendBroadcast);
        }
        if theme::soft_button(
            ui,
            &palette,
            None,
            &gettext(app.locale, "Clear selection"),
            false,
        )
        .clicked()
        {
            app.gb.draft_broadcast_targets.clear();
        }
        if theme::soft_button(ui, &palette, None, &gettext(app.locale, "Cancel"), false).clicked() {
            app.dialog = None;
        }
    });
}

fn show_schedule_dialog(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    let locale = app.locale;
    let palette = app.palette;
    let name = app
        .chat(chat)
        .map(|c| app.chat_title(c))
        .unwrap_or_else(|| app.display_name(chat));
    let caps = app.scheduled_capabilities;
    let now = crate::util::now();
    let max_mins = (caps.max_secs / 60).clamp(60, 20_160) as u32;
    let delay_secs = i64::from(app.gb.draft_sched_minutes.max(1)) * 60;
    let send_at = now.saturating_add(delay_secs);
    let in_native_window =
        (delay_secs as u64) >= caps.min_secs && (delay_secs as u64) <= caps.max_secs;
    let has_attachment = app.schedule_draft_attachment.is_some();
    let native_ready = caps.enabled && in_native_window && (!has_attachment || caps.media_enabled);

    ui.horizontal(|ui| {
        theme::icon(ui, Icon::Clock, 18.0, palette.accent);
        theme::text(
            ui,
            gettext(locale, "Schedule message for {name}").replace("{name}", &name),
            theme::semibold(16.0),
            palette.text,
        );
    });
    ui.add_space(4.0);

    // Live delivery mode indicator: WhatsApp Cloud Sync vs Local Desktop fallback.
    egui::Frame::new()
        .fill(if native_ready {
            palette.accent.gamma_multiply(0.14)
        } else {
            palette.surface
        })
        .stroke(Stroke::new(
            1.0,
            if native_ready {
                palette.accent.gamma_multiply(0.45)
            } else {
                palette.outline
            },
        ))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (badge_icon, badge_color, title, sub) = if native_ready {
                (
                    Icon::CheckCheck,
                    palette.accent,
                    gettext(locale, "WhatsApp Cloud · Synced with phone"),
                    gettext(
                        locale,
                        "Stored on WhatsApp servers and delivered automatically even if your PC is offline.",
                    ),
                )
            } else if !caps.enabled {
                (
                    Icon::Clock,
                    palette.secondary,
                    gettext(locale, "Will try WhatsApp Cloud sync (with local fallback)"),
                    gettext(
                        locale,
                        "If WhatsApp cloud scheduling is not yet rolled out for this account, WhatZap Desktop will send it locally while open.",
                    ),
                )
            } else {
                (
                    Icon::Clock,
                    palette.warning,
                    gettext(locale, "Outside WhatsApp cloud window · Local fallback"),
                    gettext(
                        locale,
                        "WhatsApp cloud sync supports 10 min to 14 days ahead; shorter times use local desktop scheduling.",
                    ),
                )
            };
            ui.horizontal(|ui| {
                theme::icon(ui, badge_icon, 14.0, badge_color);
                theme::text(ui, title, theme::semibold(12.0), badge_color);
            });
            theme::paragraph(ui, sub, theme::regular(11.5), palette.secondary);
        });

    ui.add_space(6.0);
    if let Some(ref att) = app.schedule_draft_attachment.clone() {
        let fname = att
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| att.display().to_string());
        egui::Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::Image, 15.0, palette.accent);
                    theme::text(ui, fname, theme::medium(12.5), palette.text);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::X,
                            14.0,
                            palette.secondary,
                            palette.danger,
                            gettext(locale, "Remove attachment").as_ref(),
                        )
                        .clicked()
                        {
                            app.schedule_draft_attachment = None;
                        }
                    });
                });
            });
        ui.add_space(4.0);
    }

    let hint = if app.schedule_draft_attachment.is_some() {
        gettext(locale, "Optional caption…")
    } else {
        gettext(locale, "Message to send…")
    };
    ui.add(
        egui::TextEdit::multiline(&mut app.gb.draft_sched_text)
            .hint_text(hint.as_ref())
            .desired_width(f32::INFINITY)
            .desired_rows(3)
            .font(theme::regular(13.0))
            .text_color(palette.text),
    );
    ui.add_space(6.0);

    // Smart mobile-style quick presets (15m, 1h, Tonight 21:00, Tomorrow 09:00, 24h).
    let tz = jiff::tz::TimeZone::system();
    let local_now = jiff::Timestamp::from_second(now)
        .ok()
        .map(|t| t.to_zoned_datetime(tz));
    let tonight_mins = local_now.as_ref().and_then(|z| {
        let cur_mins = i32::from(z.hour()) * 60 + i32::from(z.minute());
        let diff = 21 * 60 - cur_mins;
        (diff >= 10).then_some(diff as u32)
    });
    let tomorrow_9am_mins = local_now.as_ref().map(|z| {
        let cur_mins = i32::from(z.hour()) * 60 + i32::from(z.minute());
        ((24 + 9) * 60 - cur_mins).max(10) as u32
    });

    ui.horizontal_wrapped(|ui| {
        theme::text(
            ui,
            gettext(locale, "Send in:"),
            theme::regular(12.5),
            palette.secondary,
        );
        ui.add(
            egui::DragValue::new(&mut app.gb.draft_sched_minutes)
                .range(1..=max_mins)
                .suffix(" min"),
        );
        for (lbl, mins) in [
            ("15m", 15u32),
            ("1h", 60),
            ("3h", 180),
            ("24h", 1440),
        ] {
            if theme::soft_button(ui, &palette, None, lbl, app.gb.draft_sched_minutes == mins)
                .clicked()
            {
                app.gb.draft_sched_minutes = mins;
            }
        }
        if let Some(mins) = tonight_mins
            && theme::soft_button(
                ui,
                &palette,
                None,
                &gettext(locale, "Tonight 21:00"),
                app.gb.draft_sched_minutes == mins,
            )
            .clicked()
        {
            app.gb.draft_sched_minutes = mins;
        }
        if let Some(mins) = tomorrow_9am_mins
            && theme::soft_button(
                ui,
                &palette,
                None,
                &gettext(locale, "Tomorrow 09:00"),
                app.gb.draft_sched_minutes == mins,
            )
            .clicked()
        {
            app.gb.draft_sched_minutes = mins;
        }
    });

    ui.add_space(4.0);
    theme::text(
        ui,
        gettext(locale, "Scheduled for: {time}")
            .replace("{time}", &crate::gb::format_local_short(send_at)),
        theme::medium(12.5),
        palette.accent,
    );

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let can_submit = !app.gb.draft_sched_text.trim().is_empty()
            || app.schedule_draft_attachment.is_some();
        ui.add_enabled_ui(can_submit, |ui| {
            if theme::pill_button(ui, &palette, &gettext(locale, "Schedule message"), true)
                .clicked()
            {
                let text = std::mem::take(&mut app.gb.draft_sched_text);
                let attachment = app.schedule_draft_attachment.take();
                let target_at = crate::util::now()
                    .saturating_add(i64::from(app.gb.draft_sched_minutes.max(1)) * 60);
                app.actions.push(Action::ScheduleNativeMessage {
                    chat: chat.to_owned(),
                    text,
                    attachment,
                    send_at: target_at,
                    allow_local_fallback: true,
                });
            }
        });
        if theme::soft_button(ui, &palette, None, &gettext(locale, "Cancel"), false).clicked() {
            app.schedule_draft_attachment = None;
            app.dialog = None;
        }
    });
}

fn show_chat_wallpaper_dialog(app: &mut App, ui: &mut egui::Ui, chat: &str) {
    let locale = app.locale;
    let palette = app.palette;
    let name = app
        .chat(chat)
        .map(|c| app.chat_title(c))
        .unwrap_or_else(|| app.display_name(chat));
    theme::text(
        ui,
        gettext(locale, "Wallpaper: {name}").replace("{name}", &name),
        theme::semibold(16.0),
        palette.text,
    );
    let current = app
        .settings
        .gb
        .chat_wallpaper(&app.account().id, chat)
        .cloned();
    let current_img = current.as_ref().and_then(|c| c.image.clone());
    ui.horizontal_wrapped(|ui| {
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Image),
            &gettext(app.locale, "Choose image…"),
            false,
        )
        .clicked()
        {
            app.actions
                .push(Action::GbPickChatWallpaperImage(chat.to_owned()));
        }
        if current.is_some()
            && theme::soft_button(
                ui,
                &palette,
                Some(Icon::X),
                &gettext(app.locale, "Reset to default"),
                false,
            )
            .clicked()
        {
            app.actions.push(Action::GbSetChatWallpaper {
                chat: chat.to_owned(),
                color: None,
                image: None,
            });
        }
    });
    if let Some(path) = &current_img {
        theme::text(
            ui,
            gettext(locale, "Current image: {path}").replace("{path}", &path.display().to_string()),
            theme::regular(11.5),
            palette.secondary,
        );
    }
    ui.add_space(4.0);
    theme::text(
        ui,
        gettext(app.locale, "Or choose a color:"),
        theme::medium(12.5),
        palette.secondary,
    );
    egui::ScrollArea::vertical()
        .max_height(210.0)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for &color in WallpaperColor::choices(palette.dark) {
                    let c32 = color.color32(&palette);
                    let selected = current.as_ref().and_then(|c| c.color) == Some(color);
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::same(6), c32);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(6),
                        Stroke::new(
                            if selected { 2.5 } else { 1.0 },
                            if selected {
                                palette.accent
                            } else {
                                palette.outline
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    if resp.on_hover_text(color.label()).clicked() {
                        app.actions.push(Action::GbSetChatWallpaper {
                            chat: chat.to_owned(),
                            color: Some(color),
                            image: None,
                        });
                    }
                }
            });
        });
    ui.add_space(4.0);
    if theme::soft_button(ui, &palette, None, &gettext(app.locale, "Close"), false).clicked() {
        app.dialog = None;
    }
}
