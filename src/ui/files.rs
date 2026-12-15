//! Global Files & PDFs Overview (`Page::Files`) in the same 2-pane layout as
//! Official WhatsApp Desktop:
//! - Left sidebar (`files::sidebar`, shown in place of the chat list): search,
//!   file-category tabs with live counts, and storage summary.
//! - Right workspace (`files::show`): sort & grid/list toggle, rich PDF cover
//!   preview cards, color-coded type badges, and one-click built-in viewer,
//!   download, Save As, and Jump-to-chat actions.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2,
};

use crate::app::App;
use crate::model::{Action, FilesFilter, FilesSort, SharedFileRow};
use crate::pdf_viewer::FileCategory;
use crate::theme::{self, Icon, Palette};

use super::widgets;

/// Left panel rendered in place of the chat list when `app.page == Page::Files`.
pub fn sidebar(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let panel = egui::Panel::left("files-sidebar")
        .resizable(true)
        .default_size(app.settings.sidebar_width)
        .size_range(260.0..=520.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.sidebar())
                .inner_margin(Margin::ZERO),
        );

    let response = panel.show(ui, |ui| {
        let caption_room = super::caption_room(ui.ctx(), ui.max_rect(), f32::INFINITY);
        Frame::new()
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 12,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.add_space(caption_room.top);
                // Header row.
                ui.horizontal(|ui| {
                    theme::text(
                        ui,
                        crate::i18n::gettext(locale, "Files"),
                        theme::bold(20.0),
                        palette.text,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::icon_button(
                            ui,
                            Icon::Refresh,
                            17.0,
                            palette.secondary,
                            palette.text,
                            crate::i18n::gettext(locale, "Refresh files").as_ref(),
                        )
                        .clicked()
                        {
                            app.actions.push(Action::RefreshAllFiles);
                        }
                    });
                });
                ui.add_space(10.0);

                // Pill search field.
                let width = ui.available_width();
                widgets::search_field(
                    ui,
                    locale,
                    &palette,
                    egui::Id::unique("files-overview-search"),
                    &mut app.files_search,
                    crate::i18n::gettext(locale, "Search files or chats").as_ref(),
                    width,
                );
                ui.add_space(12.0);

                // Category navigation list (mirrors WhatsApp Settings/Calls sidebar).
                let counts = category_counts(&app.all_files);
                egui::ScrollArea::vertical()
                    .id_salt("files-categories")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for filter in FilesFilter::ALL {
                            let selected = app.files_filter == filter;
                            let count = counts[filter_index(filter)];
                            let icon = match filter {
                                FilesFilter::All => Icon::FileText,
                                FilesFilter::Pdf => Icon::FileText,
                                FilesFilter::Documents => Icon::FileText,
                                FilesFilter::Spreadsheets => Icon::ListChecks,
                                FilesFilter::Presentations => Icon::Monitor,
                                FilesFilter::Archives => Icon::Archive,
                                FilesFilter::CodeText => Icon::Keyboard,
                                FilesFilter::Downloaded => Icon::Download,
                            };
                            let accent = match filter {
                                FilesFilter::Pdf => FileCategory::Pdf.badge_color(),
                                FilesFilter::Documents => FileCategory::Document.badge_color(),
                                FilesFilter::Spreadsheets => {
                                    FileCategory::Spreadsheet.badge_color()
                                }
                                FilesFilter::Presentations => {
                                    FileCategory::Presentation.badge_color()
                                }
                                FilesFilter::Archives => FileCategory::Archive.badge_color(),
                                FilesFilter::CodeText => FileCategory::CodeText.badge_color(),
                                _ => palette.accent,
                            };
                            let label = crate::i18n::localized(locale, filter.label());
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
                                app.files_filter = filter;
                            }
                        }

                        ui.add_space(14.0);
                        // Storage summary card.
                        let downloaded_count =
                            app.all_files.iter().filter(|f| f.path.is_some()).count();
                        let downloaded_bytes: u64 = app
                            .all_files
                            .iter()
                            .filter(|f| f.path.is_some())
                            .map(|f| f.size)
                            .sum();
                        Frame::new()
                            .fill(palette.surface)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                theme::text(
                                    ui,
                                    crate::i18n::gettext(locale, "Local downloads"),
                                    theme::semibold(12.5),
                                    palette.text,
                                );
                                ui.add_space(3.0);
                                let summary = crate::i18n::gettext(
                                    locale,
                                    "{downloaded} of {total} files cached ({size})",
                                )
                                .replace("{downloaded}", &downloaded_count.to_string())
                                .replace("{total}", &app.all_files.len().to_string())
                                .replace("{size}", &crate::util::bytes(downloaded_bytes));
                                theme::text(ui, summary, theme::regular(11.5), palette.secondary);
                            });
                    });
            });
    });

    let width = response.response.rect.width();
    if (width - app.settings.sidebar_width).abs() > 1.0 {
        app.settings.sidebar_width = width;
        app.actions.push(Action::SettingsChanged);
    }
    widgets::paint_edge_beside(ui, &palette, response.response.rect);
}

/// Right main pane showing filtered files in Grid (with PDF cover previews) or List mode.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;

    // Trigger initial load once when opening Page::Files.
    if !app.all_files_loaded {
        app.all_files_loaded = true;
        app.actions.push(Action::RefreshAllFiles);
    }

    let query = crate::util::search_key(app.files_search.trim());
    let mut items: Vec<&SharedFileRow> = app
        .all_files
        .iter()
        .filter(|row| matches_filter(row, app.files_filter))
        .filter(|row| {
            query.is_empty()
                || crate::util::search_key(&row.file_name).contains(&query)
                || crate::util::search_key(&row.chat_name).contains(&query)
                || crate::util::search_key(&row.sender).contains(&query)
        })
        .collect();

    match app.files_sort {
        FilesSort::Newest => items.sort_by_key(|item| std::cmp::Reverse(item.timestamp)),
        FilesSort::Oldest => items.sort_by_key(|item| item.timestamp),
        FilesSort::Largest => items.sort_by_key(|item| std::cmp::Reverse(item.size)),
        FilesSort::NameAsc => items.sort_by_key(|item| item.file_name.to_lowercase()),
    }

    // Header bar.
    let header_frame = Frame::new()
        .fill(palette.panel)
        .inner_margin(Margin::symmetric(20, 12));
    header_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                theme::text(
                    ui,
                    crate::i18n::localized(locale, app.files_filter.label()),
                    theme::bold(18.0),
                    palette.text,
                );
                let count_line =
                    crate::i18n::gettext(locale, "{count} files across unlocked chats")
                        .replace("{count}", &items.len().to_string());
                theme::text(ui, count_line, theme::regular(12.5), palette.secondary);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if widgets::chip_button(
                    ui,
                    &palette,
                    crate::i18n::gettext(locale, "List").as_ref(),
                    !app.files_grid_mode,
                )
                .clicked()
                {
                    app.files_grid_mode = false;
                }
                if widgets::chip_button(
                    ui,
                    &palette,
                    crate::i18n::gettext(locale, "Grid").as_ref(),
                    app.files_grid_mode,
                )
                .clicked()
                {
                    app.files_grid_mode = true;
                }
                egui::ComboBox::from_id_salt("files-sort-combo")
                    .selected_text(crate::i18n::localized(locale, app.files_sort.label()).as_ref())
                    .width(136.0)
                    .show_ui(ui, |ui| {
                        for sort in FilesSort::ALL {
                            ui.selectable_value(
                                &mut app.files_sort,
                                sort,
                                crate::i18n::localized(locale, sort.label()).as_ref(),
                            );
                        }
                    });
            });
        });
    });
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().top(),
        Stroke::new(1.0, palette.outline),
    );

    if items.is_empty() {
        let empty_title = crate::i18n::gettext(locale, "No matching files");
        let empty_body = if app.all_files.is_empty() {
            crate::i18n::gettext(
                locale,
                "PDFs and documents shared across your chats will appear here.",
            )
        } else {
            crate::i18n::gettext(
                locale,
                "Try clearing your search or switching to another category.",
            )
        };
        widgets::empty_state(
            ui,
            &palette,
            Icon::FileText,
            empty_title.as_ref(),
            empty_body.as_ref(),
        );
        return;
    }

    let mut actions = Vec::new();
    let grid_mode = app.files_grid_mode;

    Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("files-overview-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if grid_mode {
                    let avail = ui.available_width();
                    let cols = ((avail / 250.0).floor() as usize).clamp(1, 5);
                    let gap = 12.0;
                    let card_w =
                        ((avail - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(190.0);
                    for chunk in items.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for row in chunk {
                                draw_grid_card(ui, &palette, locale, row, card_w, &mut actions);
                            }
                        });
                        ui.add_space(gap);
                    }
                } else {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for row in &items {
                        draw_list_row(ui, &palette, locale, row, &mut actions);
                    }
                }
            });
    });

    app.actions.extend(actions);
}

fn draw_grid_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    row: &SharedFileRow,
    width: f32,
    actions: &mut Vec<Action>,
) {
    let cat = FileCategory::classify(&row.file_name, &row.mime);
    let inner_w = (width - 20.0).max(150.0);
    let resp = Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            // Parent row is `ui.horizontal`, so switch explicitly to vertical
            // stacking for the card contents (preview -> title -> meta -> actions).
            ui.vertical(|ui| {
                ui.set_width(inner_w);
                ui.spacing_mut().item_spacing.y = 4.0;

                // Preview header area (PDF page-1 thumbnail or clean type banner).
                let preview_h = 116.0;
                let (preview_rect, preview_resp) =
                    ui.allocate_exact_size(vec2(inner_w, preview_h), Sense::click());
                ui.painter()
                    .rect_filled(preview_rect, CornerRadius::same(8), palette.surface);

                let has_thumb = row.thumbnail.as_deref().is_some_and(|t| !t.is_empty());
                if let Some(thumb) = row.thumbnail.as_deref()
                    && !thumb.is_empty()
                {
                    let uri = super::conversation::thumbnail_uri(
                        ui.ctx(),
                        &row.chat,
                        &row.message_id,
                        thumb,
                    );
                    egui::Image::new(uri)
                        .fit_to_exact_size(preview_rect.size())
                        .corner_radius(CornerRadius::same(8))
                        .paint_at(ui, preview_rect);
                    // Subtle corner type pill over thumbnail.
                    let pill =
                        Rect::from_min_size(preview_rect.min + vec2(8.0, 8.0), vec2(38.0, 18.0));
                    ui.painter()
                        .rect_filled(pill, CornerRadius::same(5), cat.badge_color());
                    ui.painter().text(
                        pill.center(),
                        egui::Align2::CENTER_CENTER,
                        cat.badge(),
                        theme::bold(9.5),
                        Color32::WHITE,
                    );
                } else {
                    // Clean centered document icon + single extension pill (no duplicate badge).
                    let tint = cat.badge_color();
                    ui.painter().rect_filled(
                        preview_rect,
                        CornerRadius::same(8),
                        tint.gamma_multiply(0.10),
                    );
                    let icon_rect = Rect::from_center_size(
                        preview_rect.center() - vec2(0.0, 12.0),
                        Vec2::splat(34.0),
                    );
                    theme::paint_icon(ui, Icon::FileText, icon_rect, 28.0, tint);
                    let badge = Rect::from_center_size(
                        preview_rect.center() + vec2(0.0, 22.0),
                        vec2(52.0, 22.0),
                    );
                    ui.painter().rect_filled(badge, CornerRadius::same(6), tint);
                    ui.painter().text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        cat.badge(),
                        theme::bold(11.0),
                        Color32::WHITE,
                    );
                }

                if !has_thumb && row.path.is_some() {
                    // Subtle downloaded indicator dot in top-right corner.
                    let dot_center = preview_rect.right_top() + vec2(-10.0, 10.0);
                    ui.painter().circle_filled(dot_center, 4.0, palette.accent);
                }

                if preview_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    push_primary_file_action(row, actions);
                }

                ui.add_space(4.0);
                let title = widgets::line(
                    ui,
                    &row.file_name,
                    theme::semibold(13.0),
                    palette.text,
                    inner_w,
                    1,
                );
                let (title_rect, title_resp) =
                    ui.allocate_exact_size(vec2(inner_w, title.size().y.max(16.0)), Sense::hover());
                title.paint(ui, title_rect.min, palette.text);
                title_resp.on_hover_text(&row.file_name);

                let mut detail = Vec::new();
                if let Some(pages) = row.pages.filter(|&p| p > 0) {
                    detail.push(format!("{pages}p"));
                }
                detail.push(crate::util::bytes(row.size));
                detail.push(crate::util::chat_stamp(locale, row.timestamp));
                let meta = widgets::line(
                    ui,
                    &detail.join(" · "),
                    theme::regular(11.5),
                    palette.secondary,
                    inner_w,
                    1,
                );
                meta.paint_in(ui, palette.secondary);

                let chat_line = widgets::line(
                    ui,
                    &row.chat_name,
                    theme::regular(11.5),
                    palette.dim,
                    inner_w,
                    1,
                );
                chat_line.paint_in(ui, palette.dim);

                ui.add_space(4.0);
                ui.allocate_ui_with_layout(
                    vec2(inner_w, 28.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let open_label = if row.path.is_some() {
                            if crate::pdf_viewer::is_pdf_path(row.path.as_deref().unwrap()) {
                                crate::i18n::gettext(locale, "Read PDF")
                            } else if crate::pdf_viewer::is_quick_previewable(
                                row.path.as_deref().unwrap(),
                            ) {
                                crate::i18n::gettext(locale, "Preview")
                            } else {
                                crate::i18n::gettext(locale, "Open")
                            }
                        } else {
                            crate::i18n::gettext(locale, "Download")
                        };
                        if widgets::chip_button(
                            ui,
                            palette,
                            open_label.as_ref(),
                            row.path.is_some(),
                        )
                        .clicked()
                        {
                            push_primary_file_action(row, actions);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if theme::icon_button(
                                ui,
                                Icon::MessageCircle,
                                15.0,
                                palette.secondary,
                                palette.text,
                                crate::i18n::gettext(locale, "Jump to message").as_ref(),
                            )
                            .clicked()
                            {
                                actions.push(Action::OpenMessage {
                                    chat: row.chat.clone(),
                                    message: row.message_id.clone(),
                                });
                            }
                            if let Some(path) = &row.path
                                && theme::icon_button(
                                    ui,
                                    Icon::Download,
                                    15.0,
                                    palette.secondary,
                                    palette.text,
                                    crate::i18n::gettext(locale, "Save copy as…").as_ref(),
                                )
                                .clicked()
                            {
                                actions.push(Action::SaveAttachmentAs {
                                    path: path.clone(),
                                    name: row.file_name.clone(),
                                });
                            }
                        });
                    },
                );
            });
        })
        .response;
    let _ = resp;
}

fn draw_list_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: crate::i18n::Locale,
    row: &SharedFileRow,
    actions: &mut Vec<Action>,
) {
    let cat = FileCategory::classify(&row.file_name, &row.mime);
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (tile, tile_resp) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
                ui.painter()
                    .rect_filled(tile, CornerRadius::same(8), cat.badge_color());
                ui.painter().text(
                    tile.center(),
                    egui::Align2::CENTER_CENTER,
                    cat.badge(),
                    theme::bold(11.0),
                    Color32::WHITE,
                );
                if tile_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    push_primary_file_action(row, actions);
                }

                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let text_w = (ui.available_width() - 180.0).max(120.0);
                    let title = widgets::line(
                        ui,
                        &row.file_name,
                        theme::semibold(13.5),
                        palette.text,
                        text_w,
                        1,
                    );
                    title.paint_in(ui, palette.text);
                    let mut meta = vec![row.chat_name.clone()];
                    if let Some(pages) = row.pages.filter(|&p| p > 0) {
                        meta.push(format!("{pages} pages"));
                    }
                    meta.push(crate::util::bytes(row.size));
                    meta.push(crate::util::chat_stamp(locale, row.timestamp));
                    theme::text(
                        ui,
                        meta.join(" · "),
                        theme::regular(12.0),
                        palette.secondary,
                    );
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::icon_button(
                        ui,
                        Icon::MessageCircle,
                        16.0,
                        palette.secondary,
                        palette.text,
                        "Jump to chat",
                    )
                    .clicked()
                    {
                        actions.push(Action::OpenMessage {
                            chat: row.chat.clone(),
                            message: row.message_id.clone(),
                        });
                    }
                    if let Some(path) = &row.path {
                        if theme::icon_button(
                            ui,
                            Icon::ExternalLink,
                            16.0,
                            palette.secondary,
                            palette.text,
                            "Open in external app",
                        )
                        .clicked()
                        {
                            actions.push(Action::OpenFile(path.clone()));
                        }
                        if widgets::chip_button(
                            ui,
                            palette,
                            if crate::pdf_viewer::is_pdf_path(path) {
                                "Read PDF"
                            } else if crate::pdf_viewer::is_quick_previewable(path) {
                                "Preview"
                            } else {
                                "Open"
                            },
                            true,
                        )
                        .clicked()
                        {
                            push_primary_file_action(row, actions);
                        }
                    } else if widgets::chip_button(ui, palette, "Download", false).clicked() {
                        push_primary_file_action(row, actions);
                    }
                });
            });
        });
}

fn push_primary_file_action(row: &SharedFileRow, actions: &mut Vec<Action>) {
    if let Some(path) = &row.path {
        if crate::pdf_viewer::is_quick_previewable(path) {
            actions.push(Action::OpenDocument {
                path: path.clone(),
                file_name: row.file_name.clone(),
                chat: row.chat.clone(),
                message: row.message_id.clone(),
                sender: row.sender.clone(),
                timestamp: row.timestamp,
            });
        } else {
            actions.push(Action::OpenFile(path.clone()));
        }
    } else {
        actions.push(Action::Download {
            manual: true,
            card: None,
            chat: row.chat.clone(),
            message: row.message_id.clone(),
        });
    }
}

fn category_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    icon_tint: Color32,
    label: &str,
    count: usize,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), palette.surface_active);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(8), palette.surface_hover);
        }
        let icon_box =
            Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(20.0));
        theme::paint_icon(
            ui,
            icon,
            icon_box,
            17.0,
            if selected {
                icon_tint
            } else {
                palette.secondary
            },
        );
        theme::paint_text(
            ui,
            pos2(rect.left() + 40.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            if selected {
                theme::semibold(13.5)
            } else {
                theme::medium(13.5)
            },
            palette.text,
        );
        if count > 0 {
            ui.painter().text(
                pos2(rect.right() - 12.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                count.to_string(),
                theme::regular(12.0),
                if selected {
                    palette.accent
                } else {
                    palette.dim
                },
            );
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn filter_index(f: FilesFilter) -> usize {
    match f {
        FilesFilter::All => 0,
        FilesFilter::Pdf => 1,
        FilesFilter::Documents => 2,
        FilesFilter::Spreadsheets => 3,
        FilesFilter::Presentations => 4,
        FilesFilter::Archives => 5,
        FilesFilter::CodeText => 6,
        FilesFilter::Downloaded => 7,
    }
}

fn matches_filter(row: &SharedFileRow, filter: FilesFilter) -> bool {
    let cat = FileCategory::classify(&row.file_name, &row.mime);
    match filter {
        FilesFilter::All => true,
        FilesFilter::Pdf => cat == FileCategory::Pdf,
        FilesFilter::Documents => cat == FileCategory::Document,
        FilesFilter::Spreadsheets => cat == FileCategory::Spreadsheet,
        FilesFilter::Presentations => cat == FileCategory::Presentation,
        FilesFilter::Archives => cat == FileCategory::Archive,
        FilesFilter::CodeText => cat == FileCategory::CodeText,
        FilesFilter::Downloaded => row.path.is_some(),
    }
}

fn category_counts(files: &[SharedFileRow]) -> [usize; 8] {
    let mut counts = [0usize; 8];
    counts[0] = files.len();
    for f in files {
        match FileCategory::classify(&f.file_name, &f.mime) {
            FileCategory::Pdf => counts[1] += 1,
            FileCategory::Document => counts[2] += 1,
            FileCategory::Spreadsheet => counts[3] += 1,
            FileCategory::Presentation => counts[4] += 1,
            FileCategory::Archive => counts[5] += 1,
            FileCategory::CodeText => counts[6] += 1,
            FileCategory::Other => {}
        }
        if f.path.is_some() {
            counts[7] += 1;
        }
    }
    counts
}
