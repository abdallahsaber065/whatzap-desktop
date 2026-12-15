//! Modal UI for the integrated in-app browser / reader (module 26).

use std::ops::Range;

use egui::{
    Align, CornerRadius, FontId, Frame, Layout, Margin, Rect, Sense, Stroke, TextFormat, Vec2, vec2,
};

use crate::browser::{BrowserImageState, BrowserPage, BrowserState, PageBlock, TextSpan};
use crate::i18n::{Locale, gettext};
use crate::theme::{self, Icon, Palette};

/// Side-effect actions requested by the integrated browser UI for the host dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserUiAction {
    OpenExternal(String),
    CopyUrl(String),
    Close,
}

/// Renders the integrated browser toolbar and readable article view inside a modal.
///
/// Internal navigation (Back, Forward, Reload, URL submit, and inline link clicks)
/// updates `state` directly; host actions (`OpenExternal`, `CopyUrl`, `Close`) are
/// returned to the caller.
pub fn show_browser(
    state: &mut BrowserState,
    palette: &Palette,
    locale: Locale,
    ui: &mut egui::Ui,
) -> Option<BrowserUiAction> {
    let ctx = ui.ctx().clone();
    state.poll(&ctx);

    let mut action: Option<BrowserUiAction> = None;

    // Header row: icon, title, and close button.
    let title = state
        .page
        .as_ref()
        .map(|p| p.title.as_str())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| gettext(locale, "Built-in browser").into_owned());

    ui.horizontal(|ui| {
        theme::icon(ui, Icon::Link, 16.0, palette.accent);
        ui.add_space(2.0);
        let max_title_width = (ui.available_width() - 40.0).max(80.0);
        ui.allocate_ui_with_layout(
            vec2(max_title_width, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                theme::text(ui, &title, theme::semibold(15.5), palette.text);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::X,
                16.0,
                palette.secondary,
                palette.text,
                &gettext(locale, "Close"),
            )
            .clicked()
            {
                action = Some(BrowserUiAction::Close);
            }
        });
    });

    // Navigation toolbar: Back, Forward, Reload, editable URL bar, Copy URL, Open externally.
    let active_url = state.current_url().map(str::to_owned).or_else(|| {
        let trimmed = state.url_input.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    });

    let mut submit_url: Option<String> = None;
    let mut nav_back = false;
    let mut nav_forward = false;
    let mut nav_reload = false;

    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                ui.add_enabled_ui(state.can_go_back(), |ui| {
                    if theme::icon_button(
                        ui,
                        Icon::ChevronLeft,
                        15.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Back"),
                    )
                    .clicked()
                    {
                        nav_back = true;
                    }
                });

                ui.add_enabled_ui(state.can_go_forward(), |ui| {
                    if theme::icon_button(
                        ui,
                        Icon::ChevronRight,
                        15.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Forward"),
                    )
                    .clicked()
                    {
                        nav_forward = true;
                    }
                });

                if theme::icon_button(
                    ui,
                    Icon::Refresh,
                    14.0,
                    palette.secondary,
                    palette.text,
                    &gettext(locale, "Reload"),
                )
                .clicked()
                {
                    nav_reload = true;
                }

                // Reserve space for the two action buttons on the right.
                let right_buttons_w = 2.0 * (15.0 + theme::ICON_BUTTON_PAD) + 12.0;
                let url_w = (ui.available_width() - right_buttons_w).max(120.0);

                let response = ui.add_sized(
                    vec2(url_w, 28.0),
                    egui::TextEdit::singleline(&mut state.url_input)
                        .hint_text(gettext(locale, "Enter URL…").as_ref())
                        .font(theme::regular(13.0))
                        .margin(Margin::symmetric(8, 5)),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let entered = state.url_input.trim().to_owned();
                    if !entered.is_empty() {
                        submit_url = Some(entered);
                    }
                }

                ui.add_enabled_ui(active_url.is_some(), |ui| {
                    if theme::icon_button(
                        ui,
                        Icon::Copy,
                        14.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Copy link"),
                    )
                    .clicked()
                        && let Some(url) = active_url.clone()
                    {
                        action = Some(BrowserUiAction::CopyUrl(url));
                    }

                    if theme::icon_button(
                        ui,
                        Icon::ExternalLink,
                        14.0,
                        palette.secondary,
                        palette.text,
                        &gettext(locale, "Open externally"),
                    )
                    .clicked()
                        && let Some(url) = active_url.clone()
                    {
                        action = Some(BrowserUiAction::OpenExternal(url));
                    }
                });
            });
        });

    if nav_back {
        state.go_back(ctx.clone());
    } else if nav_forward {
        state.go_forward(ctx.clone());
    } else if nav_reload {
        state.reload(ctx.clone());
    } else if let Some(target) = submit_url {
        state.open(&target, ctx.clone());
    }

    ui.add_space(4.0);

    // Main readable content viewport.
    let viewport_h = (ui.ctx().content_rect().height() - 230.0).clamp(260.0, 620.0);
    let mut navigate_to: Option<String> = None;
    let mut retry_clicked = false;

    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("gb-browser-article-scroll")
                .max_height(viewport_h)
                .min_scrolled_height(viewport_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 10.0;

                    if state.loading && state.page.is_none() {
                        show_loading_state(
                            ui,
                            palette,
                            locale,
                            state.current_url().unwrap_or(&state.url_input),
                        );
                        return;
                    }

                    if state.loading {
                        ui.horizontal(|ui| {
                            theme::spinner(ui, 15.0, palette.accent);
                            theme::text(
                                ui,
                                gettext(locale, "Loading page…"),
                                theme::medium(12.5),
                                palette.secondary,
                            );
                        });
                    }

                    if let Some(error) = state.error.clone() {
                        show_error_card(
                            ui,
                            palette,
                            locale,
                            &error,
                            active_url.as_deref(),
                            &mut retry_clicked,
                            &mut action,
                        );
                    }

                    if let Some(page) = state.page.clone() {
                        render_page(
                            ui,
                            palette,
                            locale,
                            &page,
                            &state.images,
                            &mut navigate_to,
                            &mut action,
                        );
                    } else if state.error.is_none() && !state.loading {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            theme::icon(ui, Icon::Link, 28.0, palette.dim);
                            ui.add_space(6.0);
                            theme::text(
                                ui,
                                gettext(locale, "Enter a link above to open it here."),
                                theme::regular(13.5),
                                palette.secondary,
                            );
                        });
                    }
                });
        });

    if retry_clicked {
        state.reload(ctx);
    } else if let Some(next_url) = navigate_to {
        state.open(&next_url, ctx);
    }

    action
}

fn show_loading_state(ui: &mut egui::Ui, palette: &Palette, locale: Locale, url: &str) {
    ui.add_space(56.0);
    ui.vertical_centered(|ui| {
        theme::spinner(ui, 26.0, palette.accent);
        ui.add_space(10.0);
        theme::text(
            ui,
            gettext(locale, "Loading page…"),
            theme::semibold(14.5),
            palette.text,
        );
        if !url.is_empty() {
            ui.add_space(2.0);
            theme::text(ui, url, theme::regular(12.0), palette.secondary);
        }
    });
}

fn show_error_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    error: &str,
    url: Option<&str>,
    retry_clicked: &mut bool,
    action: &mut Option<BrowserUiAction>,
) {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.danger))
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::CircleAlert, 18.0, palette.danger);
                theme::text(
                    ui,
                    gettext(locale, "Could not load this page"),
                    theme::semibold(14.5),
                    palette.text,
                );
            });
            ui.add_space(4.0);
            theme::paragraph(ui, error, theme::regular(13.0), palette.secondary);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::pill_button(ui, palette, &gettext(locale, "Retry"), true).clicked() {
                    *retry_clicked = true;
                }
                if let Some(url) = url
                    && theme::soft_button(
                        ui,
                        palette,
                        Some(Icon::ExternalLink),
                        &gettext(locale, "Open externally"),
                        false,
                    )
                    .clicked()
                {
                    *action = Some(BrowserUiAction::OpenExternal(url.to_owned()));
                }
            });
        });
}

fn render_page(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    page: &BrowserPage,
    images: &std::collections::HashMap<String, BrowserImageState>,
    navigate_to: &mut Option<String>,
    action: &mut Option<BrowserUiAction>,
) {
    // Domain / content-type meta strip.
    let host = reqwest::Url::parse(&page.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| page.url.clone());

    ui.horizontal_wrapped(|ui| {
        theme::text(ui, &host, theme::medium(12.0), palette.accent);
        if !page.content_type.is_empty() && !page.content_type.contains("html") {
            Frame::new()
                .fill(palette.surface)
                .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
                .inner_margin(Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    theme::text(
                        ui,
                        &page.content_type,
                        theme::regular(11.0),
                        palette.secondary,
                    );
                });
        }
    });

    // Show page title header unless the first block is already an identical H1.
    let first_is_same_h1 = matches!(
        page.blocks.first(),
        Some(PageBlock::Heading { level: 1, text }) if text.eq_ignore_ascii_case(&page.title)
    );
    if !page.title.is_empty() && !first_is_same_h1 {
        theme::paragraph(ui, &page.title, theme::bold(20.0), palette.text);
    }

    if let Some(desc) = &page.description
        && !desc.is_empty()
    {
        theme::paragraph(ui, desc, theme::regular(13.5), palette.secondary);
    }

    // Show OpenGraph preview banner when it is not already embedded in the body.
    if let Some(og_url) = &page.og_image {
        let already_in_body = page
            .blocks
            .iter()
            .any(|b| matches!(b, PageBlock::Image { url, .. } if url == og_url));
        if !already_in_body {
            render_image_block(ui, palette, locale, og_url, "", images);
        }
    }

    if !page.blocks.is_empty() {
        paint_divider(ui, palette);
    }

    for (idx, block) in page.blocks.iter().enumerate() {
        match block {
            PageBlock::Heading { level, text } => {
                if idx > 0 {
                    ui.add_space(4.0);
                }
                let font = match *level {
                    1 => theme::bold(20.0),
                    2 => theme::bold(17.5),
                    3 => theme::semibold(15.5),
                    _ => theme::semibold(14.0),
                };
                theme::paragraph(ui, text, font, palette.text);
            }
            PageBlock::Paragraph(spans) => {
                render_spans(ui, palette, spans, navigate_to);
            }
            PageBlock::Quote(text) => {
                render_quote(ui, palette, text);
            }
            PageBlock::CodeBlock(code) => {
                render_code_block(ui, palette, idx, code);
            }
            PageBlock::ListItem(spans) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(8.0);
                    theme::text(ui, "•", theme::bold(14.0), palette.accent);
                    ui.vertical(|ui| {
                        render_spans(ui, palette, spans, navigate_to);
                    });
                });
            }
            PageBlock::Image { url, alt } => {
                render_image_block(ui, palette, locale, url, alt, images);
            }
            PageBlock::Divider => {
                paint_divider(ui, palette);
            }
        }
    }

    if page.blocks.is_empty() && page.description.is_none() {
        ui.add_space(12.0);
        Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.outline))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                theme::paragraph(
                    ui,
                    gettext(
                        locale,
                        "This page has no readable text content. It may require a full web browser.",
                    ),
                    theme::regular(13.5),
                    palette.secondary,
                );
                ui.add_space(8.0);
                if theme::soft_button(
                    ui,
                    palette,
                    Some(Icon::ExternalLink),
                    &gettext(locale, "Open externally"),
                    false,
                )
                .clicked()
                {
                    *action = Some(BrowserUiAction::OpenExternal(page.url.clone()));
                }
            });
    }
}

fn render_spans(
    ui: &mut egui::Ui,
    palette: &Palette,
    spans: &[TextSpan],
    navigate_to: &mut Option<String>,
) {
    if spans.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(60.0);

    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut char_offset = 0usize;

    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let font_id = if span.code {
            FontId::monospace(13.0)
        } else if span.bold {
            theme::bold(14.0)
        } else {
            theme::regular(14.0)
        };
        let is_link = span.link.is_some();
        let color = if is_link { palette.link } else { palette.text };
        let mut format = TextFormat::simple(font_id, color);
        format.italics = span.italic;
        if span.code {
            format.background = palette.surface;
        }
        if is_link {
            format.underline = Stroke::new(1.0, palette.link);
        }
        let len_chars = span.text.chars().count();
        if let Some(url) = &span.link {
            links.push((char_offset..char_offset + len_chars, url.clone()));
        }
        job.append(&span.text, 0.0, format);
        char_offset += len_chars;
    }

    if job.text.is_empty() {
        return;
    }

    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let sense = if links.is_empty() {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(galley.size(), sense);
    ui.painter().galley(rect.min, galley.clone(), palette.text);

    if !links.is_empty()
        && let Some(pos) = response.hover_pos()
        && galley.rows.iter().any(|row| {
            Rect::from_min_size(rect.min + row.pos.to_vec2(), row.row.size).contains(pos)
        })
    {
        let cursor = galley.cursor_from_pos(pos - rect.min);
        let idx = cursor.index.0;
        if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&idx)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if response.clicked() {
                *navigate_to = Some(url.clone());
            }
            response.on_hover_text(url.as_str());
        }
    }
}

fn render_quote(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let response = Frame::new()
        .fill(palette.surface.gamma_multiply(0.55))
        .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
        .inner_margin(Margin {
            left: 14,
            right: 12,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0).max(60.0));
            let rich = egui::RichText::new(text)
                .font(theme::regular(13.5))
                .italics()
                .color(palette.secondary);
            ui.add(egui::Label::new(rich).wrap().selectable(true));
        });
    let bar = Rect::from_min_max(
        response.response.rect.left_top(),
        egui::pos2(
            response.response.rect.left() + 3.0,
            response.response.rect.bottom(),
        ),
    );
    ui.painter()
        .rect_filled(bar, CornerRadius::same(2), palette.accent);
}

fn render_code_block(ui: &mut egui::Ui, palette: &Palette, index: usize, code: &str) {
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt(("gb-browser-code", index))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let rich = egui::RichText::new(code)
                        .font(FontId::monospace(12.5))
                        .color(palette.text);
                    ui.add(egui::Label::new(rich).selectable(true));
                });
        });
}

fn render_image_block(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    url: &str,
    alt: &str,
    images: &std::collections::HashMap<String, BrowserImageState>,
) {
    match images.get(url) {
        Some(BrowserImageState::Ready(tex)) => {
            let natural = tex.resolution_vec2();
            if natural.x > 0.0 && natural.y > 0.0 {
                let max_w = ui.available_width().clamp(80.0, 680.0);
                let max_h = 420.0;
                let scale = (max_w / natural.x).min(max_h / natural.y).min(1.0);
                let display =
                    Vec2::new((natural.x * scale).max(16.0), (natural.y * scale).max(16.0));
                ui.add(
                    egui::Image::new((tex.id(), display))
                        .corner_radius(CornerRadius::same(theme::RADIUS_SMALL)),
                );
            }
            if !alt.is_empty() {
                theme::paragraph(ui, alt, theme::regular(12.0), palette.secondary);
            }
        }
        Some(BrowserImageState::Loading) => {
            Frame::new()
                .fill(palette.surface)
                .stroke(Stroke::new(1.0, palette.outline))
                .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        theme::spinner(ui, 14.0, palette.accent);
                        let label = if alt.is_empty() {
                            gettext(locale, "Loading image…").into_owned()
                        } else {
                            alt.to_owned()
                        };
                        theme::text(ui, label, theme::regular(12.0), palette.secondary);
                    });
                });
        }
        Some(BrowserImageState::Failed(_)) | None => {
            if !alt.is_empty() {
                ui.horizontal(|ui| {
                    theme::icon(ui, Icon::Image, 14.0, palette.dim);
                    theme::text(ui, alt, theme::regular(12.0), palette.secondary);
                });
            }
        }
    }
}

fn paint_divider(ui: &mut egui::Ui, palette: &Palette) {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    let y = rect.center().y;
    ui.painter()
        .hline(rect.x_range(), y, Stroke::new(1.0, palette.outline));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::parse_html;

    #[test]
    fn renders_loaded_page_and_error_card_without_panicking() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let palette = Palette::dark();
        let mut state = BrowserState::default();
        state.history.push("https://example.com/article".to_owned());
        state.url_input = "https://example.com/article".to_owned();
        state.page = Some(parse_html(
            "https://example.com/article",
            r#"<html><head>
                <title>Test</title>
                <meta property="og:description" content="Summary text">
                <meta property="og:image" content="/hero.png">
            </head><body>
                <h1>Hello</h1>
                <p>See <a href="/next">next page</a> and <code>code</code>.</p>
                <blockquote>A quote</blockquote>
                <pre>let x = 1;</pre>
                <ul><li>Bullet 1</li></ul>
                <img src="/ready.png" alt="Ready image">
                <img src="/loading.png" alt="Loading image">
                <img src="/failed.png" alt="Failed image">
                <hr/>
            </body></html>"#,
        ));
        let tex = ctx.load_texture(
            "test-ready",
            egui::ColorImage::filled([8, 8], egui::Color32::BLUE),
            egui::TextureOptions::LINEAR,
        );
        state.images.insert(
            "https://example.com/ready.png".to_owned(),
            BrowserImageState::Ready(tex),
        );
        state.images.insert(
            "https://example.com/loading.png".to_owned(),
            BrowserImageState::Loading,
        );
        state.images.insert(
            "https://example.com/failed.png".to_owned(),
            BrowserImageState::Failed("404".to_owned()),
        );

        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let action = show_browser(&mut state, &palette, Locale::English, ui);
            assert_eq!(action, None);
        });
        output.textures_delta.clear();

        // Also render error state cleanly.
        state.page = None;
        state.error = Some("HTTP error 404".to_owned());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let action = show_browser(&mut state, &palette, Locale::English, ui);
            assert_eq!(action, None);
        });
        output.textures_delta.clear();
    }
}
