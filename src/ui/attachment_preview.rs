//! Review staged files before sending them, without leaving the chat's composer.

use egui::{Align, Color32, Frame, Layout, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::app::{App, Pending, Staged};
use crate::model::Action;
use crate::theme::{self, Icon};

use super::focus::{Stop, TabStop};
use super::widgets;

const TILE: f32 = 56.0;

/// Keep each chat and account's file selection independent.
fn selection_key(app: &App) -> egui::Id {
    egui::Id::unique(("attachment-review", &app.account().id, &app.open_chat))
}

/// Resolve the selected attachment by identity after additions and removals.
fn selected(app: &App, ctx: &egui::Context) -> usize {
    let id = ctx.data(|data| data.get_temp::<u64>(selection_key(app)));
    app.pending
        .iter()
        .position(|item| Some(item.id) == id)
        .unwrap_or(0)
}

/// Name a file without exposing its directory.
fn file_name(item: &Pending) -> String {
    match item {
        Pending::Picture { .. } => String::new(),
        Pending::File(path) | Pending::Document(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// Only photos sent as photos may enter the cropper.
fn editable(item: &Pending) -> bool {
    match item {
        Pending::Picture { .. } => true,
        Pending::File(path) => Pending::is_picture_file(path),
        Pending::Document(_) => false,
    }
}

/// Whether `path` is a picture or video file that can be toggled between media
/// and lossless document sending.
fn is_media_file(path: &std::path::Path) -> bool {
    Pending::is_picture_file(path) || crate::backend::status_publisher::is_video_path(path)
}

/// Reuses one bounded preview texture for a pasted picture or staged photo file,
/// in its tile and on the stage, avoiding decoding 90 full-resolution bitmaps on
/// the UI thread.
fn image(ui: &egui::Ui, staged: &mut Staged) -> Option<egui::Image<'static>> {
    match &mut staged.item {
        Pending::Picture {
            width,
            height,
            rgba,
            texture,
        } => {
            if texture.is_none()
                && let Some(image) = &staged.preview
            {
                *texture = Some(ui.ctx().load_texture(
                    format!("pending-picture-{}", staged.id),
                    std::sync::Arc::clone(image),
                    egui::TextureOptions::LINEAR,
                ));
            }
            if texture.is_none() {
                // Larger buffers are resized by the backend before the UI sees them.
                if *width > crate::backend::picture_edit::PREVIEW_SIDE
                    || *height > crate::backend::picture_edit::PREVIEW_SIDE
                {
                    return None;
                }
                *texture = Some(ui.ctx().load_texture(
                    format!("pending-picture-{}", staged.id),
                    egui::ColorImage::from_rgba_unmultiplied([*width, *height], rgba),
                    egui::TextureOptions::LINEAR,
                ));
            }
            let handle = texture.as_ref().expect("prepared above");
            Some(egui::Image::from_texture(handle))
        }
        Pending::File(path) if Pending::is_picture_file(path) => {
            if let Some(preview) = &staged.preview {
                let key = egui::Id::unique(("pending-file-preview", staged.id));
                let handle = ui
                    .ctx()
                    .data(|data| data.get_temp::<egui::TextureHandle>(key))
                    .unwrap_or_else(|| {
                        let tex = ui.ctx().load_texture(
                            format!("pending-file-preview-{}", staged.id),
                            std::sync::Arc::clone(preview),
                            egui::TextureOptions::LINEAR,
                        );
                        ui.ctx().data_mut(|data| data.insert_temp(key, tex.clone()));
                        tex
                    });
                Some(egui::Image::from_texture(&handle))
            } else if cfg!(test) {
                Some(widgets::file_image(ui, path))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Bottom file strip and Send. The composer consumes the click through its normal send path.
pub fn bar(app: &mut App, ui: &mut egui::Ui) -> bool {
    let palette = app.palette;
    let selection_key = selection_key(app);
    let selected = selected(app, ui.ctx());
    let locale = app.locale;
    let mut send = false;
    let mut remove = None;
    let mut add = false;
    egui::Panel::bottom("attachment-review-strip")
        .show_separator_line(false)
        .resizable(false)
        .exact_size(TILE + 12.0)
        .frame(
            Frame::new()
                .fill(palette.surface)
                // In line with the caption field above it.
                .inner_margin(Margin {
                    left: 8,
                    right: 8,
                    top: 2,
                    bottom: 10,
                }),
        )
        .show(ui, |ui| {
            // Rows as tall as a tile: a shorter centred row pushes tiles down
            // and off the bottom of the panel.
            let row = vec2(ui.available_width(), TILE);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                let width = (ui.available_width() - 60.0).max(0.0);
                ui.allocate_ui_with_layout(
                    vec2(width, TILE),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("pending-files")
                            .max_height(TILE)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                                    for (index, item) in app.pending.iter_mut().enumerate() {
                                        let (clicked, removed) = tile(
                                            ui,
                                            &palette,
                                            item,
                                            index,
                                            index == selected,
                                            locale,
                                        );
                                        if removed {
                                            remove = Some(index);
                                        } else if clicked {
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(selection_key, item.id)
                                            });
                                        }
                                    }
                                    let max_batch = app
                                        .settings
                                        .gb
                                        .max_batch_attachments
                                        .clamp(1, crate::model::MAX_BATCH_ATTACHMENTS);
                                    if app.pending.len() < max_batch {
                                        let button = add_tile(ui, &palette);
                                        button.widget_info(|| {
                                            egui::WidgetInfo::labeled(
                                                egui::Role::Button,
                                                true,
                                                crate::i18n::gettext(locale, "Add attachments"),
                                            )
                                        });
                                        add = button
                                            .on_hover_text(crate::i18n::gettext(
                                                locale,
                                                "Add attachments",
                                            ))
                                            .clicked();
                                    }
                                });
                            });
                    },
                );
                send = theme::circle_button(
                    ui,
                    Icon::Send,
                    44.0,
                    palette.accent,
                    palette.accent_hover,
                    palette.on_accent,
                    crate::i18n::gettext(app.locale, "Send").as_ref(),
                )
                .tab_stop(Stop::Send)
                .clicked();
            });
        });
    if let Some(index) = remove {
        app.actions.push(Action::RemovePending(index));
    }
    if add {
        app.actions.push(Action::Attach { documents: false });
    }
    send
}

/// The tile after the files, the same size, that adds another.
fn add_tile(ui: &mut egui::Ui, palette: &theme::Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
    let response = response.tab_stop(Stop::ReviewAdd);
    theme::reveal_focus(&response);
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.has_focus();
        ui.painter().rect(
            rect,
            6.0,
            if hovered {
                palette.surface_hover
            } else {
                egui::Color32::TRANSPARENT
            },
            Stroke::new(1.0, palette.secondary.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
        theme::paint_icon(
            ui,
            Icon::Plus,
            Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
            22.0,
            if hovered {
                palette.text
            } else {
                palette.secondary
            },
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A visible tile selects its file; its corner button removes only that file.
fn tile(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    item: &mut Staged,
    index: usize,
    selected: bool,
    locale: crate::i18n::Locale,
) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
    let response = response.tab_stop(Stop::ReviewFile(index));
    theme::reveal_focus(&response);
    let name = file_name(&item.item);
    let label = if name.is_empty() {
        crate::i18n::gettext(locale, "Photo {}").replace("{}", &(index + 1).to_string())
    } else {
        format!(
            "{}: {name}",
            crate::i18n::gettext(locale, "Attachment {}").replace("{}", &(index + 1).to_string())
        )
    };
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
    if !ui.is_rect_visible(rect) {
        return (false, false);
    }
    ui.painter().rect_filled(rect, 6.0, palette.surface_hover);
    if let Some(image) = image(ui, item) {
        image
            .fit_to_exact_size(rect.size() - Vec2::splat(8.0))
            .corner_radius(4.0)
            .paint_at(ui, rect.shrink(4.0));
    } else {
        let is_video = matches!(
            &item.item,
            Pending::File(path) | Pending::Document(path)
                if crate::backend::status_publisher::is_video_path(path)
        );
        theme::paint_icon(
            ui,
            if is_video {
                Icon::Video
            } else {
                Icon::FileText
            },
            rect,
            24.0,
            palette.secondary,
        );
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(2.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let mut removed = false;
    if response.hovered() || response.has_focus() || selected {
        let close = Rect::from_min_size(rect.right_top() + vec2(-20.0, 0.0), Vec2::splat(20.0));
        let close_response = ui
            .interact(
                close,
                ui.scope_id().with(("unstage", item.id)),
                Sense::click(),
            )
            .tab_stop(Stop::ReviewRemove(index));
        close_response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                crate::i18n::gettext(locale, "Remove attachment"),
            )
        });
        ui.painter()
            .circle_filled(close.center(), 10.0, palette.overlay);
        theme::paint_icon(ui, Icon::X, close, 12.0, palette.text);
        removed = close_response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    }
    let clicked = response.clicked();
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (clicked, removed)
}

/// Large selected file, below the chat header and above its existing caption field.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let selected = selected(app, ui.ctx());
    let total = app.pending.len();
    let has_photos = app.pending.iter().any(|staged| match &staged.item {
        Pending::Picture { .. } => true,
        Pending::File(path) | Pending::Document(path) => Pending::is_picture_file(path),
    });
    let has_media_files = app.pending.iter().any(|staged| match &staged.item {
        Pending::File(path) | Pending::Document(path) => is_media_file(path),
        Pending::Picture { .. } => false,
    });
    let mut as_documents = has_media_files
        && app
            .pending
            .iter()
            .filter(|staged| match &staged.item {
                Pending::File(path) | Pending::Document(path) => is_media_file(path),
                Pending::Picture { .. } => false,
            })
            .all(|staged| matches!(&staged.item, Pending::Document(_)));
    let mut photo_hd = has_photos && !as_documents && app.settings.gb.send_images_hd;
    let can_view_once = total == 1
        && matches!(
            app.pending.first().map(|s| &s.item),
            Some(Pending::Picture { .. })
        )
        || (total == 1
            && matches!(
                app.pending.first().map(|s| &s.item),
                Some(Pending::File(path) | Pending::Document(path))
                    if Pending::is_view_once_media_file(path)
            ));
    let mut view_once = app.pending_view_once && !as_documents;
    let max_inline_video_bytes =
        u64::from(app.settings.gb.effective_max_inline_video_mb()) * 1024 * 1024;
    let Some(item) = app.pending.get_mut(selected) else {
        return;
    };
    let target = item.id;
    let can_edit = editable(&item.item);
    let name = file_name(&item.item);
    let selected_size = match &item.item {
        Pending::Picture { .. } => None,
        Pending::File(path) | Pending::Document(path) => file_size(ui.ctx(), path),
    };
    let is_inline_video = match &item.item {
        Pending::File(path) => crate::backend::status_publisher::is_video_path(path),
        _ => false,
    };
    let is_any_video = match &item.item {
        Pending::File(path) | Pending::Document(path) => {
            crate::backend::status_publisher::is_video_path(path)
        }
        _ => false,
    };
    let video_path = match &item.item {
        Pending::File(path) | Pending::Document(path)
            if crate::backend::status_publisher::is_video_path(path) =>
        {
            Some(path.clone())
        }
        _ => None,
    };
    let exceeds_limit =
        selected_size.is_some_and(|size| size > crate::model::WHATSAPP_MAX_DOCUMENT_BYTES);
    let mut edit_tool: Option<crate::model::PictureEditTool> = None;
    let mut close = false;
    let mut schedule_media: Option<std::path::PathBuf> = None;
    let mut toggle_documents: Option<bool> = None;
    let mut toggle_photo_hd: Option<bool> = None;
    let mut toggle_view_once: Option<bool> = None;
    let mut apply_video_edit: Option<(std::path::PathBuf, crate::backend::video_edit::VideoEditSpec)> =
        None;

    // Prepare video edit spec (duration probed off-thread) when a video is staged inline.
    let mut video_spec: Option<crate::backend::video_edit::VideoEditSpec> = None;
    let mut video_source_for_edit: Option<std::path::PathBuf> = None;
    let video_busy = app.gb.video_edit_busy.contains(&target);
    if is_inline_video
        && !as_documents
        && let Some(ref vpath) = video_path
    {
        let origin_path = app
            .gb
            .video_origins
            .get(&target)
            .map(|(p, _)| p.clone())
            .unwrap_or_else(|| vpath.clone());
        let probed = super::video_editor::probe_video_duration(ui.ctx(), &origin_path);
        let entry = app
            .gb
            .video_edits
            .entry(target)
            .or_insert_with(|| crate::backend::video_edit::VideoEditSpec::full(probed.unwrap_or(0.0)));
        if entry.total_secs <= 0.1
            && let Some(dur) = probed
        {
            *entry = crate::backend::video_edit::VideoEditSpec::full(dur);
        }
        video_spec = Some(*entry);
        video_source_for_edit = Some(origin_path);
    }
    let applied_video_spec = app.gb.video_origins.get(&target).map(|(_, s)| *s);

    ui.painter()
        .rect_filled(ui.available_rect_before_wrap(), 0.0, palette.surface);
    ui.add_space(8.0);

    // Unified Official-WhatsApp top toolbar:
    // Left: Close + counter/size | Center: Photo/Video editor tools | Right: View-once / HD / File pills
    let header_rect = ui
        .allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover())
        .0;
    let side_pad = 12.0;
    let left_w = 170.0_f32.min(header_rect.width() * 0.28);
    let right_w = 240.0_f32.min(header_rect.width() * 0.34);
    let left_box = Rect::from_min_max(
        pos2(header_rect.left() + side_pad, header_rect.top()),
        pos2(header_rect.left() + side_pad + left_w, header_rect.bottom()),
    );
    let right_box = Rect::from_min_max(
        pos2(header_rect.right() - side_pad - right_w, header_rect.top()),
        pos2(header_rect.right() - side_pad, header_rect.bottom()),
    );
    let center_box = Rect::from_min_max(
        pos2(left_box.right() + 6.0, header_rect.top()),
        pos2((right_box.left() - 6.0).max(left_box.right() + 6.0), header_rect.bottom()),
    );

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(left_box)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if theme::icon_button(
                ui,
                Icon::X,
                19.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(locale, "Discard attachments"),
            )
            .tab_stop(Stop::ReviewClose)
            .clicked()
            {
                close = true;
            }
            if total > 1 {
                let counter = format!("{} / {}", selected + 1, total);
                Frame::new()
                    .fill(palette.surface_hover)
                    .corner_radius(10.0)
                    .inner_margin(Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        theme::text(
                            ui,
                            counter,
                            theme::tabular(fastframe_fonts::Weight::Medium, 12.0),
                            palette.text,
                        );
                    });
                if theme::icon_button(
                    ui,
                    Icon::Trash,
                    16.0,
                    palette.secondary,
                    palette.danger,
                    &crate::i18n::gettext(locale, "Clear all"),
                )
                .clicked()
                {
                    close = true;
                }
            }
            let schedulable_media = if !as_documents {
                match &item.item {
                    Pending::File(path)
                        if crate::backend::status_publisher::is_video_path(path)
                            || mime_guess2::from_path(path)
                                .first_or_octet_stream()
                                .type_()
                                == "image" =>
                    {
                        Some(path.clone())
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(media_path) = schedulable_media
                && theme::icon_button(
                    ui,
                    Icon::Clock,
                    16.0,
                    palette.secondary,
                    palette.accent,
                    &crate::i18n::gettext(locale, "Schedule media"),
                )
                .clicked()
            {
                schedule_media = Some(media_path);
                close = true;
            }
            // Metadata arrives asynchronously. Always allocate the label so the
            // Edit and Close buttons keep their IDs across clicks and cropper focus returns.
            theme::text(
                ui,
                selected_size.map(crate::util::bytes).unwrap_or_default(),
                theme::tabular(fastframe_fonts::Weight::Medium, 11.5),
                if exceeds_limit {
                    palette.danger
                } else {
                    palette.secondary
                },
            );
        },
    );

    // Center floating tool pill: direct 1-click Photo (Crop/Paint/Blur) or Video (Mute/Rotate/Apply) tools.
    super::image_editor::paint_centered_bar(
        ui,
        center_box,
        ("review-center-bar", can_edit, video_spec.is_some()),
        |ui| {
            if can_edit {
                Frame::new()
                    .fill(palette.panel)
                    .stroke(Stroke::new(1.0, palette.outline))
                    .corner_radius(egui::CornerRadius::same(99))
                    .inner_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let crop_resp = review_tool_icon(
                                ui,
                                &palette,
                                Icon::Maximize,
                                &crate::i18n::gettext(locale, "Edit picture"),
                            )
                            .tab_stop(Stop::ReviewEdit);
                            if crop_resp.clicked() {
                                edit_tool = Some(crate::model::PictureEditTool::Crop);
                            }
                            if review_tool_icon(
                                ui,
                                &palette,
                                Icon::Pencil,
                                &crate::i18n::gettext(locale, "Paint"),
                            )
                            .clicked()
                            {
                                edit_tool = Some(crate::model::PictureEditTool::Paint);
                            }
                            if review_tool_icon(
                                ui,
                                &palette,
                                Icon::EyeOff,
                                &crate::i18n::gettext(locale, "Blur"),
                            )
                            .clicked()
                            {
                                edit_tool = Some(crate::model::PictureEditTool::Blur);
                            }
                        });
                    });
            } else if let Some(ref mut spec) = video_spec {
                let can_apply = match applied_video_spec {
                    Some(prev) => prev != *spec,
                    None => !spec.is_identity(),
                };
                let outcome = super::video_editor::video_toolbar(
                    ui,
                    &palette,
                    locale,
                    spec,
                    video_busy,
                    true,
                    can_apply,
                );
                if (outcome.apply_clicked || outcome.reset_clicked)
                    && let Some(ref orig) = video_source_for_edit
                {
                    apply_video_edit = Some((orig.clone(), *spec));
                }
            }
        },
    );

    // Right: crisp Official-WhatsApp toggle pills (View once, HD, File).
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(right_box)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if has_media_files {
                let tip = crate::i18n::gettext(locale, "Send as file / document (up to 2 GB)");
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::FileText),
                    &crate::i18n::gettext(locale, "File"),
                    as_documents,
                )
                .on_hover_text(tip.as_ref())
                .clicked()
                {
                    as_documents = !as_documents;
                    toggle_documents = Some(as_documents);
                }
            }
            if has_photos {
                let tip = crate::i18n::gettext(locale, "Send photo in HD (original quality)");
                if theme::soft_button(ui, &palette, None, "HD", photo_hd)
                    .on_hover_text(tip.as_ref())
                    .clicked()
                {
                    photo_hd = !photo_hd;
                    toggle_photo_hd = Some(photo_hd);
                }
            }
            if can_view_once && !exceeds_limit {
                let vo_label = crate::i18n::gettext(locale, "View once");
                if theme::soft_button(ui, &palette, Some(Icon::Timer), &vo_label, view_once)
                    .on_hover_text(
                        crate::i18n::gettext(
                            locale,
                            "Send as view once (can only be opened once)",
                        )
                        .as_ref(),
                    )
                    .clicked()
                {
                    view_once = !view_once;
                    toggle_view_once = Some(view_once);
                }
            }
        },
    );

    if exceeds_limit {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            theme::icon(ui, Icon::CircleAlert, 15.0, palette.danger);
            theme::text(
                ui,
                crate::i18n::gettext(
                    locale,
                    "File exceeds WhatsApp's 2 GB limit and cannot be sent.",
                ),
                theme::medium(12.0),
                palette.danger,
            );
        });
    } else if is_inline_video
        && selected_size.is_some_and(|size| size > max_inline_video_bytes)
    {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            theme::text(
                ui,
                crate::i18n::gettext(
                    locale,
                    "Large video: will be compressed or sent as document according to settings.",
                ),
                theme::regular(11.5),
                palette.secondary,
            );
        });
    }

    let rect = ui.available_rect_before_wrap().shrink(16.0);
    let mut video_actions: Vec<Action> = Vec::new();
    if rect.is_positive() {
        if let Some(vpath) = &video_path {
            let video_key = format!("pending-video-{target}");
            let vstatus = app.video.status(&video_key);
            if vstatus.is_some() {
                app.video.saw(&video_key);
            }
            let poster = video_poster(ui.ctx(), vpath);
            let active_frame = vstatus.as_ref().and_then(|s| s.frame.clone());
            let is_playing = vstatus
                .as_ref()
                .is_some_and(|s| matches!(s.state, crate::video::State::Playing));
            let is_loading = vstatus.is_some() && active_frame.is_none();

            // Reserve space below the video frame for the interactive trim timeline + filename.
            let show_trim = video_spec
                .as_ref()
                .is_some_and(|s| s.total_secs > 0.5 && !as_documents);
            let trim_h = if show_trim { 66.0 } else { 0.0 };
            let footer_h = 22.0;
            let media_rect = Rect::from_min_max(
                rect.min,
                pos2(
                    rect.right(),
                    (rect.bottom() - trim_h - footer_h - 8.0).max(rect.top() + 60.0),
                ),
            );

            let turns = video_spec.map_or(0, |s| s.turns % 4);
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
                let box_w = media_rect.width().min(360.0);
                let box_h = media_rect.height().min(220.0);
                let fit = Rect::from_center_size(media_rect.center(), vec2(box_w, box_h));
                ui.painter().rect_filled(fit, 10.0, palette.surface_hover);
                fit
            };

            let bar_h = if vstatus.is_some() { 32.0 } else { 0.0 };
            let click_rect = Rect::from_min_max(
                fit.min,
                pos2(fit.right(), (fit.bottom() - bar_h).max(fit.top())),
            );
            let hit = ui
                .interact(
                    click_rect,
                    ui.scope_id().with(("pending-video-hit", target)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                video_actions.push(Action::PlayVideo {
                    message: video_key.clone(),
                    path: vpath.clone(),
                });
            }

            if is_loading {
                ui.painter()
                    .circle_filled(fit.center(), 28.0, Color32::from_black_alpha(150));
                theme::paint_spinner(
                    ui,
                    Rect::from_center_size(fit.center(), Vec2::splat(26.0)),
                    26.0,
                    Color32::WHITE,
                );
            } else if !is_playing {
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
                // Keep playback inside `[start_secs .. end_secs]` when trimmed.
                if let Some(spec) = video_spec
                    && is_playing
                    && !spec.is_identity()
                    && applied_video_spec.is_none()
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
                        window: false,
                    },
                    &video_key,
                    vpath,
                    controls_rect,
                    st,
                    &mut video_actions,
                );
            }

            // Interactive filmstrip trim timeline directly under the video frame.
            if show_trim && let Some(ref mut spec) = video_spec {
                let trim_w = rect.width().min(560.0);
                let trim_rect = Rect::from_min_size(
                    pos2(rect.center().x - trim_w * 0.5, media_rect.bottom() + 8.0),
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
                            ("pending-trim", target),
                            spec,
                            playhead,
                            None,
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

            let footer_top = media_rect.bottom() + trim_h + 10.0;
            let footer_rect = Rect::from_min_max(pos2(rect.left(), footer_top), rect.max);
            if footer_rect.is_positive() {
                let mut footer = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(footer_rect)
                        .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
                );
                let meta_txt = match selected_size {
                    Some(size) => format!("{name} · {}", crate::util::bytes(size)),
                    None => name.clone(),
                };
                theme::text(
                    &mut footer,
                    meta_txt,
                    theme::regular(11.5),
                    if exceeds_limit {
                        palette.danger
                    } else {
                        palette.secondary
                    },
                );
            }
        } else if let Some(image) = image(ui, item) {
            if let Ok(egui::load::TexturePoll::Ready { texture }) =
                image.load_for_size(ui.ctx(), rect.size())
            {
                let scale = (rect.width() / texture.size.x).min(rect.height() / texture.size.y);
                image.paint_at(
                    ui,
                    Rect::from_center_size(rect.center(), texture.size * scale),
                );
            } else {
                image.max_size(rect.size()).paint_at(ui, rect);
            }
        } else if matches!(item.item, Pending::Picture { .. })
            || matches!(&item.item, Pending::File(path) if Pending::is_picture_file(path))
        {
            theme::paint_spinner(ui, rect, 24.0, palette.secondary);
        } else {
            let mut body = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Center)),
            );
            body.add_space((rect.height() / 2.0 - 65.0).max(0.0));
            let (icon, _) = body.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
            theme::paint_icon(
                &body,
                if is_any_video {
                    Icon::Video
                } else {
                    Icon::FileText
                },
                icon,
                54.0,
                palette.secondary,
            );
            body.add(egui::Label::new(egui::RichText::new(name).color(palette.text)).wrap());
            if let Some(size) = selected_size {
                body.label(
                    egui::RichText::new(crate::util::bytes(size)).color(if exceeds_limit {
                        palette.danger
                    } else {
                        palette.secondary
                    }),
                );
            }
        }
    }

    if let Some(spec) = video_spec {
        app.gb.video_edits.insert(target, spec);
    }
    if let Some((source, spec)) = apply_video_edit {
        app.actions.push(Action::ApplyVideoEdit {
            target,
            source,
            spec,
        });
    }
    app.actions.extend(video_actions);
    if let Some(vo) = toggle_view_once {
        app.actions.push(Action::SetPendingViewOnce(vo));
    }
    if let Some(hd) = toggle_photo_hd {
        app.settings.gb.send_images_hd = hd;
        app.actions.push(Action::GbSyncSettings);
        if hd && as_documents {
            app.actions.push(Action::SetPendingAsDocuments(false));
        }
    }
    if let Some(as_docs) = toggle_documents {
        app.actions.push(Action::SetPendingAsDocuments(as_docs));
    }
    if let Some(tool) = edit_tool {
        app.actions.push(Action::EditPictureWithTool { target, tool });
    }
    if let Some(media_path) = schedule_media
        && let Some(chat_id) = app.open_chat.clone()
    {
        app.actions.push(Action::OpenScheduleDialog {
            chat: chat_id,
            text: app.composer.clone(),
            attachment: Some(media_path),
        });
    }
    if close {
        app.video.stop();
        app.actions.push(Action::ClearPending);
    }
}

/// Circular tool icon button inside the Attachment Review floating toolbar pill.
fn review_tool_icon(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    icon: Icon,
    tooltip: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tooltip));
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.has_focus() {
            ui.painter()
                .circle_filled(rect.center(), 14.5, palette.surface_hover);
        }
        theme::paint_icon(
            ui,
            icon,
            rect,
            16.0,
            if response.hovered() {
                palette.text
            } else {
                palette.secondary
            },
        );
    }
    response
        .on_hover_text(tooltip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone)]
struct VideoPosterState {
    path: std::path::PathBuf,
    image: std::sync::Arc<std::sync::OnceLock<Option<std::sync::Arc<egui::ColorImage>>>>,
    texture: Option<egui::TextureHandle>,
}

pub(crate) fn video_poster(ctx: &egui::Context, path: &std::path::Path) -> Option<egui::TextureHandle> {
    let key = egui::Id::unique("attachment-review-video-poster");
    let mut state = ctx.data(|data| data.get_temp::<VideoPosterState>(key));
    if let Some(ref mut current) = state
        && current.path == path
    {
        if let Some(ref tex) = current.texture {
            return Some(tex.clone());
        }
        if let Some(maybe_img) = current.image.get() {
            if let Some(img) = maybe_img {
                let tex = ctx.load_texture(
                    format!("pending-video-poster-{}", path.display()),
                    std::sync::Arc::clone(img),
                    egui::TextureOptions::LINEAR,
                );
                current.texture = Some(tex.clone());
                let updated = current.clone();
                ctx.data_mut(|data| data.insert_temp(key, updated));
                return Some(tex);
            }
            return None;
        }
        return None;
    }

    let slot = std::sync::Arc::new(std::sync::OnceLock::new());
    ctx.data_mut(|data| {
        data.insert_temp(
            key,
            VideoPosterState {
                path: path.to_owned(),
                image: std::sync::Arc::clone(&slot),
                texture: None,
            },
        );
    });
    let path_owned = path.to_owned();
    let ctx_wake = ctx.clone();
    std::thread::Builder::new()
        .name("attachment-video-poster".into())
        .spawn(move || {
            let color = crate::animation::poster_file(&path_owned).and_then(|poster| {
                let rgb = poster.picture?;
                let size = [rgb.width() as usize, rgb.height() as usize];
                Some(std::sync::Arc::new(egui::ColorImage::from_rgb(
                    size,
                    rgb.as_raw(),
                )))
            });
            let _ = slot.set(color);
            ctx_wake.request_repaint();
        })
        .ok();
    None
}

/// File inspection happens off the UI thread; only the selected file's answer is retained.
#[derive(Clone)]
struct FileSize {
    path: std::path::PathBuf,
    size: std::sync::Arc<std::sync::OnceLock<Option<u64>>>,
}

fn file_size(ctx: &egui::Context, path: &std::path::Path) -> Option<u64> {
    let key = egui::Id::unique("attachment-review-file-size");
    let current = ctx.data(|data| data.get_temp::<FileSize>(key));
    if let Some(current) = current.filter(|current| current.path == path) {
        return current.size.get().copied().flatten();
    }
    let size = std::sync::Arc::new(std::sync::OnceLock::new());
    ctx.data_mut(|data| {
        data.insert_temp(
            key,
            FileSize {
                path: path.to_owned(),
                size: size.clone(),
            },
        )
    });
    let path = path.to_owned();
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("attachment-info".into())
        .spawn(move || {
            let _ = size.set(std::fs::metadata(path).ok().map(|info| info.len()));
            ctx.request_repaint();
        });
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_file_preview_loads_texture_without_deadlocking_ctx_lock() {
        let ctx = egui::Context::default();
        let preview = std::sync::Arc::new(egui::ColorImage::filled([64, 48], egui::Color32::RED));
        let mut staged = Staged {
            id: 42,
            item: Pending::File(std::path::PathBuf::from("/tmp/heavy-photo.jpg")),
            preview: Some(preview),
        };
        let mut loaded = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            loaded = image(ui, &mut staged).is_some();
        });
        output.textures_delta.clear();
        assert!(loaded, "bounded file preview should produce a texture");
    }
}
