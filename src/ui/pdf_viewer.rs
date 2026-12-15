//! Full-window built-in PDF viewer and read-only text/ZIP quick preview modal,
//! styled to match WhatsApp's native media viewer (`src/ui/image_preview.rs`).

use egui::{
    Align, Color32, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Rect, Sense, Stroke,
    UiBuilder, Vec2, pos2, vec2,
};

use crate::app::App;
use crate::model::Action;
use crate::pdf_viewer::{
    DocumentViewerState, FitMode, PageLayoutMode, PdfDocState, PdfLinkTarget, PdfLoadState,
    PdfSidebarTab, ViewerContent,
};
use crate::theme::{self, Icon, Palette};

use super::widgets;

const HEADER_H: f32 = 56.0;
const TOOLBAR_H: f32 = 44.0;
const SIDEBAR_W: f32 = 216.0;
const PAGE_GAP: f32 = 16.0;

pub(crate) fn modal_id() -> egui::Id {
    egui::Id::unique("document-viewer-modal")
}

/// Draws the built-in PDF / quick-file viewer if open.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut viewer) = app.document_viewer.take() else {
        return;
    };
    viewer.poll(ctx);

    let palette = app.palette;
    let mut actions: Vec<Action> = Vec::new();
    let mut keep_open = true;

    handle_shortcuts(&mut viewer, ctx, &mut keep_open, &mut actions);

    let screen = ctx.content_rect();
    let area = egui::Area::new(modal_id())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min);

    let response = egui::Modal::new(modal_id())
        .area(area)
        .frame(egui::Frame::new().fill(palette.window))
        .backdrop_color(palette.shadow)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let window = Rect::from_min_size(screen.min, screen.size());
            ui.painter().rect_filled(window, 0.0, palette.window);

            // Top WhatsApp-style viewer header bar.
            let header_rect = Rect::from_min_size(window.min, vec2(window.width(), HEADER_H));
            ui.painter().rect_filled(header_rect, 0.0, palette.panel);
            ui.painter().hline(
                header_rect.x_range(),
                header_rect.bottom() - 0.5,
                Stroke::new(1.0, palette.outline),
            );
            super::caption_drag(ui, header_rect);
            let room = super::caption_room(ui.ctx(), header_rect, 0.0);
            let head_inset = Rect::from_min_max(
                header_rect.min + vec2(14.0 + room.left, 0.0),
                header_rect.max - vec2(14.0 + room.right, 0.0),
            );
            let mut head_ui = ui.new_child(UiBuilder::new().max_rect(head_inset));
            head_ui.set_clip_rect(header_rect);
            draw_header(
                app,
                &mut head_ui,
                &viewer,
                &palette,
                &mut keep_open,
                &mut actions,
            );

            let body_rect =
                Rect::from_min_max(pos2(window.left(), header_rect.bottom()), window.max);
            let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body_rect));
            body_ui.set_clip_rect(body_rect);

            match &mut viewer.content {
                ViewerContent::Pdf(pdf) => {
                    draw_pdf_body(&mut body_ui, pdf, &viewer.path, &palette, &mut actions);
                }
                ViewerContent::Text {
                    text,
                    truncated,
                    search_open,
                    search_query,
                    line_count,
                } => {
                    draw_text_body(
                        &mut body_ui,
                        text,
                        *truncated,
                        search_open,
                        search_query,
                        *line_count,
                        &palette,
                    );
                }
                ViewerContent::Zip {
                    entries,
                    total_uncompressed,
                    truncated,
                    filter,
                } => {
                    draw_zip_body(
                        &mut body_ui,
                        entries,
                        *total_uncompressed,
                        *truncated,
                        filter,
                        &palette,
                    );
                }
                ViewerContent::Error(err) => {
                    draw_error_body(&mut body_ui, err, &viewer.path, &palette, &mut actions);
                }
            }
        });

    if response.should_close() {
        keep_open = false;
    }

    if keep_open {
        app.document_viewer = Some(viewer);
    } else {
        actions.push(Action::CloseDocumentViewer);
    }
    app.actions.extend(actions);
}

fn handle_shortcuts(
    viewer: &mut DocumentViewerState,
    ctx: &egui::Context,
    keep_open: &mut bool,
    actions: &mut Vec<Action>,
) {
    let text_editing = ctx.egui_wants_keyboard_input();
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::NONE, Key::Escape) {
            if let Some(pdf) = viewer.pdf_mut()
                && pdf.search_open
            {
                pdf.search_open = false;
                pdf.search_query.clear();
                pdf.search_hits.clear();
                return;
            }
            *keep_open = false;
            return;
        }
        if input.consume_key(Modifiers::COMMAND, Key::F) {
            if let Some(pdf) = viewer.pdf_mut() {
                pdf.search_open = true;
                pdf.search_focus_requested = true;
                pdf.ensure_text_extraction();
            } else if let ViewerContent::Text { search_open, .. } = &mut viewer.content {
                *search_open = true;
            }
            return;
        }
        if input.consume_key(Modifiers::COMMAND, Key::P) {
            actions.push(Action::PrintFile(viewer.path.clone()));
            return;
        }
        if let Some(pdf) = viewer.pdf_mut() {
            if input.consume_key(Modifiers::COMMAND, Key::Plus)
                || input.consume_key(Modifiers::COMMAND, Key::Equals)
            {
                pdf.zoom_in();
            } else if input.consume_key(Modifiers::COMMAND, Key::Minus) {
                pdf.zoom_out();
            } else if input.consume_key(Modifiers::COMMAND, Key::Num0) {
                pdf.fit_mode = FitMode::FitWidth;
            }
            if !text_editing {
                if input.consume_key(Modifiers::COMMAND, Key::C) && !pdf.selected_text.is_empty() {
                    actions.push(Action::CopyText(pdf.selected_text.clone()));
                } else if input.consume_key(Modifiers::COMMAND, Key::A) {
                    pdf.select_all_on_page(pdf.current_page);
                } else if input.consume_key(Modifiers::NONE, Key::F3) {
                    pdf.next_search_hit();
                } else if input.consume_key(Modifiers::SHIFT, Key::F3) {
                    pdf.prev_search_hit();
                } else if input.consume_key(Modifiers::NONE, Key::R) {
                    pdf.rotate_cw();
                } else if input.consume_key(Modifiers::SHIFT, Key::R) {
                    pdf.rotate_ccw();
                } else if input.consume_key(Modifiers::NONE, Key::PageDown)
                    || input.consume_key(Modifiers::NONE, Key::ArrowRight)
                {
                    if pdf.current_page + 1 < pdf.page_count() {
                        pdf.jump_to_page(pdf.current_page + 1);
                    }
                } else if input.consume_key(Modifiers::NONE, Key::PageUp)
                    || input.consume_key(Modifiers::NONE, Key::ArrowLeft)
                {
                    if pdf.current_page > 0 {
                        pdf.jump_to_page(pdf.current_page - 1);
                    }
                } else if input.consume_key(Modifiers::NONE, Key::Home) {
                    pdf.jump_to_page(0);
                } else if input.consume_key(Modifiers::NONE, Key::End) && pdf.page_count() > 0 {
                    pdf.jump_to_page(pdf.page_count() - 1);
                }
            }
            // Ctrl+Wheel zoom.
            if input.modifiers.command && input.smooth_scroll_delta.y.abs() > 0.0 {
                if input.smooth_scroll_delta.y > 0.0 {
                    pdf.zoom_in();
                } else {
                    pdf.zoom_out();
                }
                input.smooth_scroll_delta.y = 0.0;
            }
        }
    });
}

fn draw_header(
    app: &App,
    ui: &mut egui::Ui,
    viewer: &DocumentViewerState,
    palette: &Palette,
    keep_open: &mut bool,
    actions: &mut Vec<Action>,
) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;

        // File-type color badge tile.
        let cat = crate::pdf_viewer::FileCategory::classify(&viewer.file_name, "");
        let (badge_rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        ui.painter()
            .rect_filled(badge_rect, CornerRadius::same(8), cat.badge_color());
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            cat.badge(),
            theme::bold(10.5),
            Color32::WHITE,
        );

        // Filename & sender/timestamp metadata.
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let title = widgets::line(
                ui,
                &viewer.file_name,
                theme::semibold(14.0),
                palette.text,
                340.0,
                1,
            );
            title.paint_in(ui, palette.text);
            let mut meta_parts = Vec::new();
            if !viewer.sender.trim().is_empty() {
                meta_parts.push(viewer.sender.clone());
            }
            if viewer.timestamp > 0 {
                meta_parts.push(crate::util::chat_stamp(app.locale, viewer.timestamp));
            }
            if let Some(pdf) = viewer.pdf()
                && pdf.page_count() > 0
            {
                meta_parts.push(format!(
                    "Page {} of {}",
                    pdf.current_page + 1,
                    pdf.page_count()
                ));
            }
            if !meta_parts.is_empty() {
                theme::text(
                    ui,
                    meta_parts.join(" · "),
                    theme::regular(11.5),
                    palette.secondary,
                );
            }
        });

        // Right-aligned WhatsApp viewer action controls.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if theme::icon_button(
                ui,
                Icon::X,
                18.0,
                palette.secondary,
                palette.text,
                "Close (Esc)",
            )
            .clicked()
            {
                *keep_open = false;
            }
            if theme::icon_button(
                ui,
                Icon::ExternalLink,
                17.0,
                palette.secondary,
                palette.text,
                "Open in external app",
            )
            .clicked()
            {
                actions.push(Action::OpenFile(viewer.path.clone()));
            }
            if theme::icon_button(
                ui,
                Icon::Download,
                17.0,
                palette.secondary,
                palette.text,
                "Save copy as…",
            )
            .clicked()
            {
                actions.push(Action::SaveAttachmentAs {
                    path: viewer.path.clone(),
                    name: viewer.file_name.clone(),
                });
            }
            if viewer.pdf().is_some()
                && widgets::chip_button(ui, palette, "Print", false)
                    .on_hover_text("Print PDF (Ctrl+P)")
                    .clicked()
            {
                actions.push(Action::PrintFile(viewer.path.clone()));
            }
            if !viewer.chat.is_empty() && !viewer.message.is_empty() {
                if theme::icon_button(
                    ui,
                    Icon::Forward,
                    17.0,
                    palette.secondary,
                    palette.text,
                    "Forward",
                )
                .clicked()
                {
                    actions.push(Action::ShowDialog(crate::model::Dialog::Forward {
                        chat: viewer.chat.clone(),
                        messages: vec![viewer.message.clone()],
                    }));
                    *keep_open = false;
                }
                if theme::icon_button(
                    ui,
                    Icon::MessageCircle,
                    17.0,
                    palette.secondary,
                    palette.text,
                    "Go to message in chat",
                )
                .clicked()
                {
                    actions.push(Action::OpenMessage {
                        chat: viewer.chat.clone(),
                        message: viewer.message.clone(),
                    });
                    *keep_open = false;
                }
            }
            // Quick switch menu when chat has other downloaded documents.
            if viewer.chat_docs.len() > 1 {
                egui::ComboBox::from_id_salt("pdf-chat-doc-switch")
                    .selected_text(format!("Chat files ({})", viewer.chat_docs.len()))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for doc in &viewer.chat_docs {
                            let is_current = doc.message == viewer.message;
                            if ui.selectable_label(is_current, &doc.file_name).clicked()
                                && !is_current
                                && let Some(path) = &doc.path
                            {
                                actions.push(Action::OpenDocument {
                                    path: path.clone(),
                                    file_name: doc.file_name.clone(),
                                    chat: doc.chat.clone(),
                                    message: doc.message.clone(),
                                    sender: doc.sender.clone(),
                                    timestamp: doc.timestamp,
                                });
                            }
                        }
                    });
            }
        });
    });
}

fn draw_pdf_body(
    ui: &mut egui::Ui,
    pdf: &mut PdfDocState,
    path: &std::path::Path,
    palette: &Palette,
    actions: &mut Vec<Action>,
) {
    match &pdf.load_state.clone() {
        PdfLoadState::Loading => {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    theme::text(ui, "Opening PDF…", theme::medium(14.0), palette.secondary);
                });
            });
            return;
        }
        PdfLoadState::PasswordRequired { wrong_password } => {
            draw_password_prompt(ui, pdf, *wrong_password, palette);
            return;
        }
        PdfLoadState::Failed(err) => {
            draw_error_body(ui, err, path, palette, actions);
            return;
        }
        PdfLoadState::Ready => {}
    }

    let full = ui.max_rect();
    // Secondary PDF control toolbar.
    let toolbar_rect = Rect::from_min_size(full.min, vec2(full.width(), TOOLBAR_H));
    ui.painter().rect_filled(toolbar_rect, 0.0, palette.surface);
    ui.painter().hline(
        toolbar_rect.x_range(),
        toolbar_rect.bottom() - 0.5,
        Stroke::new(1.0, palette.outline),
    );
    let mut tb_ui = ui.new_child(UiBuilder::new().max_rect(toolbar_rect.shrink2(vec2(12.0, 0.0))));
    tb_ui.set_clip_rect(toolbar_rect);
    draw_pdf_toolbar(&mut tb_ui, pdf, palette);

    let mut content_top = toolbar_rect.bottom();

    // Optional Find-in-PDF bar (Ctrl+F).
    if pdf.search_open {
        let find_rect =
            Rect::from_min_size(pos2(full.left(), content_top), vec2(full.width(), 42.0));
        ui.painter().rect_filled(find_rect, 0.0, palette.panel);
        ui.painter().hline(
            find_rect.x_range(),
            find_rect.bottom() - 0.5,
            Stroke::new(1.0, palette.outline),
        );
        let mut find_ui =
            ui.new_child(UiBuilder::new().max_rect(find_rect.shrink2(vec2(14.0, 0.0))));
        find_ui.set_clip_rect(find_rect);
        draw_pdf_search_bar(&mut find_ui, pdf, palette);
        content_top = find_rect.bottom();
    }

    let workspace = Rect::from_min_max(pos2(full.left(), content_top), full.max);

    // Optional left sidebar (Thumbnails / Table of Contents).
    let stage_rect = if pdf.sidebar_open && workspace.width() > SIDEBAR_W + 240.0 {
        let side_rect = Rect::from_min_size(workspace.min, vec2(SIDEBAR_W, workspace.height()));
        ui.painter().rect_filled(side_rect, 0.0, palette.panel);
        ui.painter().vline(
            side_rect.right() - 0.5,
            side_rect.y_range(),
            Stroke::new(1.0, palette.outline),
        );
        let mut side_ui = ui.new_child(UiBuilder::new().max_rect(side_rect));
        side_ui.set_clip_rect(side_rect);
        draw_pdf_sidebar(&mut side_ui, pdf, palette);
        Rect::from_min_max(pos2(side_rect.right(), workspace.top()), workspace.max)
    } else {
        workspace
    };

    let mut stage_ui = ui.new_child(UiBuilder::new().max_rect(stage_rect));
    stage_ui.set_clip_rect(stage_rect);
    draw_pdf_stage(&mut stage_ui, pdf, palette, actions);
}

fn draw_password_prompt(
    ui: &mut egui::Ui,
    pdf: &mut PdfDocState,
    wrong_password: bool,
    palette: &Palette,
) {
    ui.centered_and_justified(|ui| {
        Frame::new()
            .fill(palette.panel)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(24))
            .show(ui, |ui| {
                ui.set_max_width(340.0);
                ui.vertical_centered(|ui| {
                    theme::icon(ui, Icon::Lock, 28.0, palette.accent);
                    ui.add_space(10.0);
                    theme::text(
                        ui,
                        "This PDF is password protected",
                        theme::semibold(15.5),
                        palette.text,
                    );
                    ui.add_space(4.0);
                    theme::text(
                        ui,
                        "Enter the document password to unlock and view it.",
                        theme::regular(12.5),
                        palette.secondary,
                    );
                    ui.add_space(14.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut pdf.password_input)
                            .password(true)
                            .hint_text("Password")
                            .desired_width(260.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if wrong_password {
                        ui.add_space(6.0);
                        theme::text(
                            ui,
                            "Incorrect password. Please try again.",
                            theme::regular(12.0),
                            palette.danger,
                        );
                    }
                    ui.add_space(12.0);
                    if (widgets::accent_button(ui, palette, "Unlock PDF").clicked() || enter)
                        && !pdf.password_input.is_empty()
                    {
                        let pw = std::mem::take(&mut pdf.password_input);
                        pdf.submit_password(pw);
                    }
                });
            });
    });
}

fn draw_pdf_toolbar(ui: &mut egui::Ui, pdf: &mut PdfDocState, palette: &Palette) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;

        // Sidebar toggle (Thumbnails / Outline).
        let side_tint = if pdf.sidebar_open {
            palette.accent
        } else {
            palette.secondary
        };
        if theme::icon_button(
            ui,
            Icon::PanelLeft,
            17.0,
            side_tint,
            palette.text,
            "Toggle pages & table of contents sidebar",
        )
        .clicked()
        {
            pdf.sidebar_open = !pdf.sidebar_open;
        }

        ui.separator();

        // Page navigation controls.
        if theme::icon_button(
            ui,
            Icon::ChevronLeft,
            16.0,
            palette.secondary,
            palette.text,
            "Previous page",
        )
        .clicked()
            && pdf.current_page > 0
        {
            pdf.jump_to_page(pdf.current_page - 1);
        }

        let jump = ui.add(
            egui::TextEdit::singleline(&mut pdf.page_jump_text)
                .desired_width(40.0)
                .align(egui::Align2::CENTER_CENTER),
        );
        if jump.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            if let Ok(n) = pdf.page_jump_text.trim().parse::<usize>()
                && n >= 1
            {
                pdf.jump_to_page(n - 1);
            } else {
                pdf.page_jump_text = (pdf.current_page + 1).to_string();
            }
        }
        theme::text(
            ui,
            format!("/ {}", pdf.page_count()),
            theme::regular(12.5),
            palette.secondary,
        );

        if theme::icon_button(
            ui,
            Icon::ChevronRight,
            16.0,
            palette.secondary,
            palette.text,
            "Next page",
        )
        .clicked()
            && pdf.current_page + 1 < pdf.page_count()
        {
            pdf.jump_to_page(pdf.current_page + 1);
        }

        ui.separator();

        // Zoom & Fit controls.
        if theme::icon_button(
            ui,
            Icon::Minus,
            15.0,
            palette.secondary,
            palette.text,
            "Zoom out (Ctrl+-)",
        )
        .clicked()
        {
            pdf.zoom_out();
        }
        theme::text(
            ui,
            format!("{}%", (pdf.effective_zoom * 100.0).round() as u32),
            theme::medium(12.5),
            palette.text,
        );
        if theme::icon_button(
            ui,
            Icon::Plus,
            15.0,
            palette.secondary,
            palette.text,
            "Zoom in (Ctrl++)",
        )
        .clicked()
        {
            pdf.zoom_in();
        }
        if widgets::chip_button(
            ui,
            palette,
            "Fit width",
            matches!(pdf.fit_mode, FitMode::FitWidth),
        )
        .clicked()
        {
            pdf.fit_mode = FitMode::FitWidth;
        }
        if widgets::chip_button(
            ui,
            palette,
            "Fit page",
            matches!(pdf.fit_mode, FitMode::FitPage),
        )
        .clicked()
        {
            pdf.fit_mode = FitMode::FitPage;
        }

        ui.separator();

        // Rotate, Layout mode, Dark paper, Search.
        if theme::icon_button(
            ui,
            Icon::RotateLeft,
            16.0,
            palette.secondary,
            palette.text,
            "Rotate counter-clockwise (Shift+R)",
        )
        .clicked()
        {
            pdf.rotate_ccw();
        }
        if theme::icon_button(
            ui,
            Icon::RotateRight,
            16.0,
            palette.secondary,
            palette.text,
            "Rotate clockwise (R)",
        )
        .clicked()
        {
            pdf.rotate_cw();
        }

        let single = pdf.layout_mode == PageLayoutMode::SinglePage;
        if widgets::chip_button(
            ui,
            palette,
            if single { "Single page" } else { "Continuous" },
            single,
        )
        .on_hover_text("Switch between continuous scroll and single-page view")
        .clicked()
        {
            pdf.layout_mode = if single {
                PageLayoutMode::Continuous
            } else {
                PageLayoutMode::SinglePage
            };
        }

        if theme::icon_button(
            ui,
            if pdf.dark_paper {
                Icon::Sun
            } else {
                Icon::Moon
            },
            16.0,
            if pdf.dark_paper {
                palette.accent
            } else {
                palette.secondary
            },
            palette.text,
            "Toggle night-reading paper tint",
        )
        .clicked()
        {
            pdf.dark_paper = !pdf.dark_paper;
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::Search,
                16.0,
                if pdf.search_open {
                    palette.accent
                } else {
                    palette.secondary
                },
                palette.text,
                "Find in PDF (Ctrl+F)",
            )
            .clicked()
            {
                pdf.search_open = !pdf.search_open;
                if pdf.search_open {
                    pdf.search_focus_requested = true;
                    pdf.ensure_text_extraction();
                }
            }
            if !pdf.selected_text.is_empty()
                && widgets::chip_button(ui, palette, "Copy selection", true).clicked()
            {
                ui.ctx().copy_text(pdf.selected_text.clone());
            }
        });
    });
}

fn draw_pdf_search_bar(ui: &mut egui::Ui, pdf: &mut PdfDocState, palette: &Palette) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        theme::icon(ui, Icon::Search, 15.0, palette.secondary);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut pdf.search_query)
                .hint_text("Find text in document…")
                .desired_width(260.0),
        );
        if pdf.search_focus_requested {
            pdf.search_focus_requested = false;
            edit.request_focus();
        }
        if pdf.search_query != pdf.last_searched_query {
            pdf.ensure_text_extraction();
            pdf.recompute_search();
            if !pdf.search_hits.is_empty() {
                pdf.jump_to_hit(0);
            }
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            if ui.input(|i| i.modifiers.shift) {
                pdf.prev_search_hit();
            } else {
                pdf.next_search_hit();
            }
            edit.request_focus();
        }

        let status = if pdf.search_query.trim().is_empty() {
            String::new()
        } else if pdf.search_hits.is_empty() {
            if pdf.text_pages.len() < pdf.page_count() {
                format!("Indexing {}/{}…", pdf.text_pages.len(), pdf.page_count())
            } else {
                "No matches".to_owned()
            }
        } else {
            format!("{} / {}", pdf.active_hit + 1, pdf.search_hits.len())
        };
        if !status.is_empty() {
            theme::text(ui, status, theme::regular(12.0), palette.secondary);
        }
        if theme::icon_button(
            ui,
            Icon::ChevronUp,
            15.0,
            palette.secondary,
            palette.text,
            "Previous match",
        )
        .clicked()
        {
            pdf.prev_search_hit();
        }
        if theme::icon_button(
            ui,
            Icon::ChevronDown,
            15.0,
            palette.secondary,
            palette.text,
            "Next match",
        )
        .clicked()
        {
            pdf.next_search_hit();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::X,
                15.0,
                palette.secondary,
                palette.text,
                "Close search",
            )
            .clicked()
            {
                pdf.search_open = false;
                pdf.search_query.clear();
                pdf.search_hits.clear();
            }
        });
    });
}

fn draw_pdf_sidebar(ui: &mut egui::Ui, pdf: &mut PdfDocState, palette: &Palette) {
    Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.horizontal(|ui| {
            if widgets::chip_button(
                ui,
                palette,
                "Pages",
                pdf.sidebar_tab == PdfSidebarTab::Thumbnails,
            )
            .clicked()
            {
                pdf.sidebar_tab = PdfSidebarTab::Thumbnails;
            }
            let toc_label = if pdf.outline.is_empty() {
                "Contents".to_owned()
            } else {
                format!("Contents ({})", pdf.outline.len())
            };
            if widgets::chip_button(
                ui,
                palette,
                &toc_label,
                pdf.sidebar_tab == PdfSidebarTab::Outline,
            )
            .clicked()
            {
                pdf.sidebar_tab = PdfSidebarTab::Outline;
            }
        });
        ui.add_space(8.0);
        match pdf.sidebar_tab {
            PdfSidebarTab::Thumbnails => {
                let count = pdf.page_count();
                let row_h = 196.0;
                egui::ScrollArea::vertical()
                    .id_salt("pdf-thumbs-scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, count, |ui, range| {
                        for page in range {
                            pdf.request_thumb(page);
                            let selected = pdf.current_page == page;
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), row_h - 8.0),
                                Sense::click(),
                            );
                            if selected {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(8),
                                    palette.accent.gamma_multiply(0.18),
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(8),
                                    palette.surface_hover,
                                );
                            }
                            let thumb_box = Rect::from_min_max(
                                rect.min + vec2(12.0, 8.0),
                                pos2(rect.right() - 12.0, rect.bottom() - 26.0),
                            );
                            if let Some(tex) = pdf.thumb_textures.get(&page) {
                                let fitted = fit_aspect(tex.resolution_vec2(), thumb_box);
                                ui.painter().rect_filled(
                                    fitted,
                                    CornerRadius::same(4),
                                    Color32::WHITE,
                                );
                                ui.painter().image(
                                    tex.id(),
                                    fitted,
                                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                                if selected {
                                    ui.painter().rect_stroke(
                                        fitted,
                                        CornerRadius::same(4),
                                        Stroke::new(2.0, palette.accent),
                                        egui::StrokeKind::Outside,
                                    );
                                }
                            } else {
                                ui.painter().rect_filled(
                                    thumb_box,
                                    CornerRadius::same(4),
                                    palette.surface,
                                );
                            }
                            ui.painter().text(
                                pos2(rect.center().x, rect.bottom() - 13.0),
                                egui::Align2::CENTER_CENTER,
                                format!("{}", page + 1),
                                if selected {
                                    theme::semibold(12.0)
                                } else {
                                    theme::regular(12.0)
                                },
                                if selected {
                                    palette.accent
                                } else {
                                    palette.secondary
                                },
                            );
                            if resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                pdf.jump_to_page(page);
                            }
                            ui.add_space(8.0);
                        }
                    });
            }
            PdfSidebarTab::Outline => {
                if pdf.outline.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        theme::text(
                            ui,
                            "No table of contents",
                            theme::regular(13.0),
                            palette.secondary,
                        );
                    });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("pdf-outline-scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut jump = None;
                            for item in &pdf.outline {
                                ui.horizontal(|ui| {
                                    ui.add_space((item.depth as f32 * 12.0).min(72.0));
                                    let resp = ui.add(
                                        egui::Button::new(
                                            egui::RichText::new(&item.title)
                                                .font(theme::regular(12.5))
                                                .color(palette.text),
                                        )
                                        .frame(false)
                                        .wrap(),
                                    );
                                    if resp
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                        && let Some(p) = item.page
                                    {
                                        jump = Some(p);
                                    }
                                });
                            }
                            if let Some(p) = jump {
                                pdf.jump_to_page(p);
                            }
                        });
                }
            }
        }
    });
}

fn draw_pdf_stage(
    ui: &mut egui::Ui,
    pdf: &mut PdfDocState,
    palette: &Palette,
    actions: &mut Vec<Action>,
) {
    let stage = ui.max_rect();
    let avail_w = (stage.width() - 48.0).max(200.0);
    let avail_h = (stage.height() - 36.0).max(200.0);
    let (cur_w, cur_h) = pdf.rotated_page_size(pdf.current_page);

    let zoom = match pdf.fit_mode {
        FitMode::FitWidth => (avail_w / cur_w.max(1.0)).clamp(0.25, 3.5),
        FitMode::FitPage => (avail_w / cur_w.max(1.0))
            .min(avail_h / cur_h.max(1.0))
            .clamp(0.25, 3.5),
        FitMode::Custom(z) => z.clamp(0.25, 4.0),
    };
    pdf.effective_zoom = zoom;
    let ppp = ui.ctx().pixels_per_point().clamp(1.0, 2.5);
    let render_scale = (zoom * ppp).clamp(0.4, 4.0);

    let mut link_action: Option<PdfLinkTarget> = None;

    egui::ScrollArea::both()
        .id_salt("pdf-pages-scroll")
        .scroll_source(
            egui::scroll_area::ScrollSource::MOUSE_WHEEL
                | egui::scroll_area::ScrollSource::SCROLL_BAR,
        )
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let pages_to_draw: Vec<usize> = match pdf.layout_mode {
                PageLayoutMode::SinglePage => vec![pdf.current_page],
                PageLayoutMode::Continuous => (0..pdf.page_count()).collect(),
            };

            let viewport = ui.clip_rect();
            let mut best_visible_page = pdf.current_page;
            let mut best_overlap = 0.0f32;

            ui.vertical_centered(|ui| {
                ui.add_space(16.0);
                for page in pages_to_draw {
                    let (pw, ph) = pdf.rotated_page_size(page);
                    let display_size = vec2((pw * zoom).max(80.0), (ph * zoom).max(80.0));
                    let (page_rect, resp) =
                        ui.allocate_exact_size(display_size, Sense::click_and_drag());

                    if let Some((hit_page, hit_norm)) = pdf.pending_scroll_to_hit
                        && hit_page == page
                    {
                        let hit_rect = norm_to_screen(page_rect, hit_norm);
                        ui.scroll_to_rect(hit_rect.expand(60.0), Some(Align::Center));
                        pdf.pending_scroll_to_hit = None;
                    } else if pdf.pending_scroll_to_page == Some(page) {
                        ui.scroll_to_rect(page_rect, Some(Align::TOP));
                        pdf.pending_scroll_to_page = None;
                    }

                    let visible = page_rect.intersects(viewport.expand(page_rect.height() * 0.5));
                    if visible {
                        pdf.request_page(page, render_scale);
                        let inter = page_rect.intersect(viewport);
                        if inter.is_positive() && inter.height() > best_overlap {
                            best_overlap = inter.height();
                            best_visible_page = page;
                        }
                    }

                    if ui.is_rect_visible(page_rect) {
                        // Subtle browser-style drop shadow + crisp paper sheet.
                        ui.painter().rect_filled(
                            page_rect.translate(vec2(0.0, 3.0)),
                            CornerRadius::same(4),
                            Color32::from_black_alpha(75),
                        );
                        let paper_tint = if pdf.dark_paper {
                            Color32::from_rgb(0xd4, 0xd8, 0xdc)
                        } else {
                            Color32::WHITE
                        };
                        ui.painter()
                            .rect_filled(page_rect, CornerRadius::same(3), paper_tint);
                        if let Some(cached) = pdf.page_textures.get(&page) {
                            ui.painter().image(
                                cached.texture.id(),
                                page_rect,
                                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                paper_tint,
                            );
                        } else {
                            ui.painter().text(
                                page_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                format!("Rendering page {}…", page + 1),
                                theme::regular(13.0),
                                Color32::from_rgb(0x66, 0x6c, 0x72),
                            );
                        }

                        // Paint exact search match highlights & reading-order text selection.
                        if pdf.rotation == 0 {
                            for (idx, hit) in pdf.search_hits.iter().enumerate() {
                                if hit.page != page {
                                    continue;
                                }
                                let r = norm_to_screen(page_rect, hit.rect_norm).expand(1.5);
                                if idx == pdf.active_hit {
                                    ui.painter().rect_filled(
                                        r,
                                        CornerRadius::same(2),
                                        Color32::from_rgba_unmultiplied(0xff, 0x8c, 0x00, 150),
                                    );
                                    ui.painter().rect_stroke(
                                        r,
                                        CornerRadius::same(2),
                                        Stroke::new(1.2, Color32::from_rgb(0xff, 0x6d, 0x00)),
                                        egui::StrokeKind::Outside,
                                    );
                                } else {
                                    ui.painter().rect_filled(
                                        r,
                                        CornerRadius::same(2),
                                        Color32::from_rgba_unmultiplied(0xff, 0xe1, 0x35, 115),
                                    );
                                }
                            }

                            // Browser-style translucent blue per-line text selection highlight.
                            for &(sel_page, sel_rect) in &pdf.selected_rects {
                                if sel_page != page {
                                    continue;
                                }
                                let sr = norm_to_screen(page_rect, sel_rect);
                                ui.painter().rect_filled(
                                    sr,
                                    CornerRadius::same(2),
                                    Color32::from_rgba_unmultiplied(0x3b, 0x82, 0xf6, 95),
                                );
                            }

                            // Hover cursor: pointer over links, I-beam over selectable text.
                            let pointer = resp.hover_pos();
                            let mut over_link = false;
                            if let Some(page_links) = pdf.links.get(page) {
                                for link in page_links {
                                    let lr = norm_to_screen(page_rect, link.rect_norm);
                                    if pointer.is_some_and(|p| lr.contains(p)) {
                                        over_link = true;
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        ui.painter().rect_filled(
                                            lr,
                                            CornerRadius::same(2),
                                            palette.link.gamma_multiply(0.18),
                                        );
                                        if resp.clicked() {
                                            link_action = Some(link.target.clone());
                                        }
                                    }
                                }
                            }
                            if !over_link
                                && let Some(p) = pointer
                                && pdf.hit_test_text(page, screen_to_norm(page_rect, p))
                            {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                            }
                        }
                    }

                    // Native text selection: double-click word, drag in reading order, right-click Copy.
                    if pdf.rotation == 0 {
                        if resp.double_clicked()
                            && let Some(pos) = resp.interact_pointer_pos()
                        {
                            pdf.ensure_text_extraction();
                            pdf.select_word_at(page, screen_to_norm(page_rect, pos));
                        } else if resp.drag_started_by(egui::PointerButton::Primary)
                            && let Some(pos) = resp.interact_pointer_pos()
                        {
                            let n = screen_to_norm(page_rect, pos);
                            pdf.selection = Some((page, n, n));
                            pdf.ensure_text_extraction();
                            pdf.update_selection_text();
                        } else if resp.dragged_by(egui::PointerButton::Primary)
                            && let Some(pos) = resp.interact_pointer_pos()
                            && let Some((sp, start, _)) = pdf.selection
                            && sp == page
                        {
                            let n = screen_to_norm(page_rect, pos);
                            pdf.selection = Some((page, start, n));
                            pdf.update_selection_text();
                        } else if resp.clicked() && link_action.is_none() {
                            pdf.clear_selection();
                        }

                        // Right-click browser context menu on the page.
                        egui::Popup::context_menu(&resp)
                            .width(190.0)
                            .frame(widgets::menu_frame(palette))
                            .show(|ui| {
                                if widgets::menu_item_enabled(
                                    ui,
                                    palette,
                                    Some(Icon::Copy),
                                    "Copy",
                                    !pdf.selected_text.is_empty(),
                                ) {
                                    actions.push(Action::CopyText(pdf.selected_text.clone()));
                                    ui.close();
                                }
                                if widgets::menu_item(
                                    ui,
                                    palette,
                                    Some(Icon::FileText),
                                    "Select all on page",
                                ) {
                                    pdf.ensure_text_extraction();
                                    pdf.select_all_on_page(page);
                                    ui.close();
                                }
                            });
                    }

                    ui.add_space(PAGE_GAP);
                }
            });

            if pdf.layout_mode == PageLayoutMode::Continuous
                && best_overlap > 0.0
                && best_visible_page != pdf.current_page
            {
                pdf.current_page = best_visible_page;
                pdf.page_jump_text = (best_visible_page + 1).to_string();
            }
        });

    if let Some(target) = link_action {
        match target {
            PdfLinkTarget::Page(p) => pdf.jump_to_page(p),
            PdfLinkTarget::Uri(url) => actions.push(Action::OpenUrl(url)),
        }
    }
}

fn draw_text_body(
    ui: &mut egui::Ui,
    text: &str,
    truncated: bool,
    search_open: &mut bool,
    search_query: &mut String,
    line_count: usize,
    palette: &Palette,
) {
    let full = ui.max_rect();
    let bar = Rect::from_min_size(full.min, vec2(full.width(), 40.0));
    ui.painter().rect_filled(bar, 0.0, palette.surface);
    ui.painter().hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, palette.outline),
    );

    let mut bar_ui = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(14.0, 0.0))));
    bar_ui.horizontal_centered(|ui| {
        theme::text(
            ui,
            if truncated {
                format!("{line_count} lines (truncated at 1 MiB preview limit)")
            } else {
                format!("{line_count} lines · Read-only preview")
            },
            theme::regular(12.0),
            palette.secondary,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::chip_button(ui, palette, "Copy all", false).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
            if *search_open {
                ui.add(
                    egui::TextEdit::singleline(search_query)
                        .hint_text("Filter lines…")
                        .desired_width(220.0),
                );
            }
            if theme::icon_button(
                ui,
                Icon::Search,
                15.0,
                palette.secondary,
                palette.text,
                "Search",
            )
            .clicked()
            {
                *search_open = !*search_open;
            }
        });
    });

    let body = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body));
    Frame::new()
        .inner_margin(Margin::same(18))
        .show(&mut body_ui, |ui| {
            egui::ScrollArea::both()
                .id_salt("text-preview-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let needle = search_query.trim().to_lowercase();
                    let shown: String = if needle.is_empty() {
                        text.to_owned()
                    } else {
                        text.lines()
                            .enumerate()
                            .filter(|(_, line)| line.to_lowercase().contains(&needle))
                            .map(|(i, line)| format!("{:>5} | {line}", i + 1))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    let mut ro = shown;
                    ui.add(
                        egui::TextEdit::multiline(&mut ro)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .interactive(true),
                    );
                });
        });
}

fn draw_zip_body(
    ui: &mut egui::Ui,
    entries: &[crate::pdf_viewer::ZipPreviewEntry],
    total_uncompressed: u64,
    truncated: bool,
    filter: &mut String,
    palette: &Palette,
) {
    let full = ui.max_rect();
    let bar = Rect::from_min_size(full.min, vec2(full.width(), 44.0));
    ui.painter().rect_filled(bar, 0.0, palette.surface);
    ui.painter().hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, palette.outline),
    );

    let mut bar_ui = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(14.0, 0.0))));
    bar_ui.horizontal_centered(|ui| {
        theme::text(
            ui,
            format!(
                "{} items{} · {} uncompressed (read-only inspection)",
                entries.len(),
                if truncated { "+" } else { "" },
                crate::util::bytes(total_uncompressed)
            ),
            theme::regular(12.5),
            palette.secondary,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(
                egui::TextEdit::singleline(filter)
                    .hint_text("Filter archive entries…")
                    .desired_width(240.0),
            );
        });
    });

    let body = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body));
    let needle = filter.trim().to_lowercase();
    let filtered: Vec<_> = entries
        .iter()
        .filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle))
        .collect();

    Frame::new()
        .inner_margin(Margin::same(16))
        .show(&mut body_ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("zip-preview-scroll")
                .auto_shrink([false, false])
                .show_rows(ui, 30.0, filtered.len(), |ui, range| {
                    for entry in &filtered[range] {
                        ui.horizontal(|ui| {
                            theme::icon(
                                ui,
                                if entry.is_dir {
                                    Icon::Archive
                                } else {
                                    Icon::FileText
                                },
                                15.0,
                                palette.secondary,
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&entry.name)
                                        .font(theme::regular(13.0))
                                        .color(palette.text),
                                )
                                .truncate(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !entry.is_dir {
                                    theme::text(
                                        ui,
                                        crate::util::bytes(entry.size),
                                        theme::regular(12.0),
                                        palette.dim,
                                    );
                                }
                            });
                        });
                    }
                });
        });
}

fn draw_error_body(
    ui: &mut egui::Ui,
    error: &str,
    path: &std::path::Path,
    palette: &Palette,
    actions: &mut Vec<Action>,
) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            theme::icon(ui, Icon::CircleAlert, 32.0, palette.warning);
            ui.add_space(10.0);
            theme::text(ui, error, theme::regular(14.0), palette.text);
            ui.add_space(14.0);
            if widgets::accent_button(ui, palette, "Open with system viewer").clicked() {
                actions.push(Action::OpenFile(path.to_path_buf()));
            }
        });
    });
}

fn fit_aspect(src: Vec2, bounds: Rect) -> Rect {
    if src.x <= 0.0 || src.y <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width() / src.x).min(bounds.height() / src.y);
    Rect::from_center_size(bounds.center(), src * scale)
}

fn norm_to_screen(page_rect: Rect, norm: [f32; 4]) -> Rect {
    Rect::from_min_max(
        pos2(
            page_rect.left() + norm[0] * page_rect.width(),
            page_rect.top() + norm[1] * page_rect.height(),
        ),
        pos2(
            page_rect.left() + norm[2] * page_rect.width(),
            page_rect.top() + norm[3] * page_rect.height(),
        ),
    )
}

fn screen_to_norm(page_rect: Rect, p: egui::Pos2) -> [f32; 2] {
    [
        ((p.x - page_rect.left()) / page_rect.width().max(1.0)).clamp(0.0, 1.0),
        ((p.y - page_rect.top()) / page_rect.height().max(1.0)).clamp(0.0, 1.0),
    ]
}
