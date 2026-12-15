//! Seamless Official-WhatsApp-style image editor (Crop with rule-of-thirds &
//! aspect presets, Paint, Blur, Rotate, Undo/Redo) following ZapFast's native
//! design language. Shared between chat attachment editing and the Status Studio.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind,
    Vec2, pos2, vec2,
};

use super::widgets;
use crate::app::{App, Pending};
use crate::i18n::{Locale, gettext};
use crate::model::{
    Action, CropAspect, CropEdge, PictureCrop, PictureEdit, PictureEditTool, PictureSource,
    PictureStroke, PictureStrokeKind,
};
use crate::theme::{self, Icon, Palette};

/// Room left around the overlay editor, in points.
const MARGIN: f32 = 20.0;
/// Height of the top floating toolbar row.
const TOP_BAR: f32 = 44.0;
/// Height of the contextual sub-toolbar (aspect presets / brush colors & dots).
const SUB_BAR: f32 = 38.0;
/// How far around a crop corner or edge a drag still grips it.
const GRIP: f32 = 24.0;
/// The round accent confirm button diameter.
const KEEP: f32 = 36.0;

/// Preset colors offered for the freehand Paint brush.
pub(crate) const BRUSH_COLORS: [([u8; 4], &str); 8] = [
    ([239, 68, 68, 255], "Red"),
    ([249, 115, 22, 255], "Orange"),
    ([250, 204, 21, 255], "Yellow"),
    ([34, 197, 94, 255], "Green"),
    ([6, 182, 212, 255], "Cyan"),
    ([59, 130, 246, 255], "Blue"),
    ([255, 255, 255, 255], "White"),
    ([17, 24, 39, 255], "Black"),
];

/// Four clickable brush/blur thickness presets (fraction of image longest edge).
const BRUSH_SIZES: [(f32, f32); 4] = [(0.014, 4.0), (0.028, 6.0), (0.050, 8.0), (0.080, 10.5)];

/// A change asked for by the editor toolbar.
#[derive(Clone, Copy)]
pub(crate) enum EditorChange {
    Reset,
    Turn { clockwise: bool },
    Undo,
    Redo,
}

/// The picture editor's modal layer id.
pub(crate) fn area_id() -> egui::Id {
    egui::Id::unique("picture-editor")
}

/// Focus anchor for the "Keep" confirm button.
pub(crate) fn keep_note_id() -> egui::Id {
    egui::Id::unique("picture-editor-keep")
}

/// Draws the seamless photo editor over the window for a staged chat picture.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut edit) = app.picture_edit.clone() else {
        return;
    };
    let palette = app.palette;
    let locale = app.locale;
    let source = edit.source.clone();
    let pasted = pasted_texture(app, ctx, &edit);
    let screen = ctx.content_rect();
    let mut actions = Vec::new();
    let mut change = None;

    ctx.memory_mut(|memory| {
        memory.set_modal_layer(egui::LayerId::new(egui::Order::Foreground, area_id()));
    });

    egui::Area::new(area_id())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::hover());
            ui.painter().rect_filled(rect, 0.0, palette.window);

            let room = rect.shrink(MARGIN);
            let top = Rect::from_min_size(room.min, vec2(room.width(), TOP_BAR));
            let sub = Rect::from_min_size(
                pos2(room.min.x, top.max.y + 6.0),
                vec2(room.width(), SUB_BAR),
            );
            let canvas_room = Rect::from_min_max(
                pos2(room.min.x, sub.max.y + 10.0),
                pos2(room.max.x, room.max.y - 6.0),
            );

            // Top bar: Close on left, centered floating Official-WhatsApp tool pill, Keep on right.
            let side_w = 56.0;
            let left_rect = Rect::from_min_size(top.min, vec2(side_w, TOP_BAR));
            let right_rect = Rect::from_min_max(pos2(top.max.x - side_w, top.min.y), top.max);
            let center_rect = Rect::from_min_max(
                pos2(left_rect.max.x + 8.0, top.min.y),
                pos2(
                    (right_rect.min.x - 8.0).max(left_rect.max.x + 8.0),
                    top.max.y,
                ),
            );

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    let close = gettext(locale, "Cancel (Esc)");
                    if theme::icon_button(
                        ui,
                        Icon::X,
                        19.0,
                        palette.secondary,
                        palette.text,
                        &close,
                    )
                    .clicked()
                    {
                        actions.push(Action::CancelPictureEdit);
                    }
                },
            );

            let c = paint_centered_bar(ui, center_rect, "img-editor-top", |ui| {
                paint_toolbar_pill(ui, &palette, locale, &mut edit)
            });
            if c.is_some() {
                change = c;
            }

            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(right_rect)
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    let keep = gettext(locale, "Keep this crop");
                    let kept = theme::circle_button(
                        ui,
                        Icon::Check,
                        KEEP,
                        palette.accent,
                        palette.accent_hover,
                        palette.on_accent,
                        &keep,
                    );
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(keep_note_id(), kept.id));
                    if kept.clicked() {
                        actions.push(Action::ApplyPictureEdit);
                    }
                },
            );

            // Contextual floating options bar right under the top pill (aspect presets / swatches & dots).
            paint_centered_bar(ui, sub, ("img-editor-sub", edit.tool), |ui| {
                paint_tool_subbar(ui, &palette, locale, &mut edit);
            });

            // Interactive image canvas (Crop L-brackets + rule-of-thirds / Draw / Blur).
            let tex_id = texture(ui, &source, pasted.as_ref(), canvas_room.size());
            paint_interactive_canvas(ui, &palette, canvas_room, tex_id, &mut edit);
        });

    apply_change(&mut edit, change);
    app.picture_edit = Some(edit);
    app.actions.extend(actions);
}

/// Renders `content` horizontally centered inside `container`, remembering its
/// measured width across frames so floating toolbars sit dead-center.
pub(crate) fn paint_centered_bar<R>(
    ui: &mut egui::Ui,
    container: Rect,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let key = ui.scope_id().with(("centered-bar", id_salt));
    let remembered: Option<f32> = ui.ctx().data(|d| d.get_temp(key));
    let width = remembered
        .unwrap_or(container.width())
        .min(container.width());
    let x = (container.center().x - width * 0.5).max(container.left());
    let inner_rect = Rect::from_min_max(
        pos2(x, container.top()),
        pos2(container.right(), container.bottom()),
    );
    let mut out = None;
    let resp = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let inner = ui.horizontal(|ui| content(ui));
            out = Some(inner.inner);
            inner.response.rect.width()
        },
    );
    let measured = resp.inner;
    if measured > 1.0 && remembered.is_none_or(|prev| (prev - measured).abs() > 0.5) {
        ui.ctx().data_mut(|d| d.insert_temp(key, measured));
        ui.ctx().request_repaint();
    }
    out.expect("horizontal always runs")
}

/// Applies a pending toolbar mutation to `edit`.
pub(crate) fn apply_change(edit: &mut PictureEdit, change: Option<EditorChange>) {
    match change {
        Some(EditorChange::Reset) => *edit = edit.clone().reset(),
        Some(EditorChange::Turn { clockwise }) => *edit = edit.clone().turned(clockwise),
        Some(EditorChange::Undo) => edit.undo(),
        Some(EditorChange::Redo) => edit.redo(),
        None => {}
    }
}

/// Renders the Official-WhatsApp-style floating icon toolbar pill (Crop, Paint,
/// Blur, Rotate Left/Right, Undo, Redo, Reset). Shared with the Status Studio.
pub(crate) fn paint_toolbar_pill(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    edit: &mut PictureEdit,
) -> Option<EditorChange> {
    let mut change = None;
    Frame::new()
        .fill(palette.surface)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if circle_tool_btn(
                    ui,
                    palette,
                    Icon::Maximize,
                    edit.tool == PictureEditTool::Crop,
                    true,
                    &gettext(locale, "Crop"),
                )
                .clicked()
                {
                    edit.tool = PictureEditTool::Crop;
                }
                if circle_tool_btn(
                    ui,
                    palette,
                    Icon::Pencil,
                    edit.tool == PictureEditTool::Paint,
                    true,
                    &gettext(locale, "Paint"),
                )
                .clicked()
                {
                    edit.tool = PictureEditTool::Paint;
                }
                if circle_tool_btn(
                    ui,
                    palette,
                    Icon::EyeOff,
                    edit.tool == PictureEditTool::Blur,
                    true,
                    &gettext(locale, "Blur"),
                )
                .clicked()
                {
                    edit.tool = PictureEditTool::Blur;
                }

                toolbar_divider(ui, palette);

                if circle_tool_btn(
                    ui,
                    palette,
                    Icon::RotateLeft,
                    false,
                    true,
                    &gettext(locale, "Turn left"),
                )
                .clicked()
                {
                    change = Some(EditorChange::Turn { clockwise: false });
                }
                if circle_tool_btn(
                    ui,
                    palette,
                    Icon::RotateRight,
                    false,
                    true,
                    &gettext(locale, "Turn right"),
                )
                .clicked()
                {
                    change = Some(EditorChange::Turn { clockwise: true });
                }

                if !edit.strokes.is_empty() || !edit.redo_strokes.is_empty() {
                    toolbar_divider(ui, palette);
                    if circle_tool_btn(
                        ui,
                        palette,
                        Icon::Reply,
                        false,
                        !edit.strokes.is_empty(),
                        &format!("{} (Ctrl+Z)", gettext(locale, "Undo")),
                    )
                    .clicked()
                    {
                        change = Some(EditorChange::Undo);
                    }
                    if !edit.redo_strokes.is_empty()
                        && circle_tool_btn(
                            ui,
                            palette,
                            Icon::Forward,
                            false,
                            true,
                            &format!("{} (Ctrl+Y)", gettext(locale, "Redo")),
                        )
                        .clicked()
                    {
                        change = Some(EditorChange::Redo);
                    }
                }

                if edit.is_modified() {
                    toolbar_divider(ui, palette);
                    if theme::soft_button(ui, palette, None, &gettext(locale, "Reset"), false)
                        .clicked()
                    {
                        change = Some(EditorChange::Reset);
                    }
                }
            });
        });
    change
}

/// Renders the contextual floating sub-bar below the toolbar:
/// - `Crop`: aspect ratio chips (`Free`, `1:1`, `4:3`, `16:9`) + dimensions
/// - `Paint`: 8 color circles + 4 brush thickness dots
/// - `Blur`: 4 blur thickness dots
pub(crate) fn paint_tool_subbar(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    edit: &mut PictureEdit,
) {
    Frame::new()
        .fill(palette.surface.gamma_multiply(0.92))
        .stroke(Stroke::new(1.0, palette.outline.gamma_multiply(0.85)))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match edit.tool {
                    PictureEditTool::Crop => {
                        let presets = [
                            (CropAspect::Free, gettext(locale, "Free")),
                            (CropAspect::Square, std::borrow::Cow::Borrowed("1:1")),
                            (CropAspect::FourThree, std::borrow::Cow::Borrowed("4:3")),
                            (CropAspect::SixteenNine, std::borrow::Cow::Borrowed("16:9")),
                        ];
                        let (w, h) = edit.displayed_size();
                        for (aspect, label) in presets {
                            if theme::soft_button(
                                ui,
                                palette,
                                None,
                                label.as_ref(),
                                edit.aspect == aspect,
                            )
                            .clicked()
                            {
                                edit.aspect = aspect;
                                edit.crop = aspect.centered_crop(w, h);
                            }
                        }
                        toolbar_divider(ui, palette);
                        theme::text(
                            ui,
                            format!("{} × {}", edit.crop.width, edit.crop.height),
                            theme::tabular(fastframe_fonts::Weight::Regular, 11.5),
                            palette.secondary,
                        );
                    }
                    PictureEditTool::Paint => {
                        for (rgba, name) in BRUSH_COLORS {
                            let label = gettext(locale, name);
                            if color_swatch(ui, palette, rgba, edit.brush_color == rgba, &label)
                                .clicked()
                            {
                                edit.brush_color = rgba;
                            }
                        }
                        toolbar_divider(ui, palette);
                        let fill = Color32::from_rgba_unmultiplied(
                            edit.brush_color[0],
                            edit.brush_color[1],
                            edit.brush_color[2],
                            255,
                        );
                        paint_size_dots(ui, palette, &mut edit.brush_size_frac, fill);
                    }
                    PictureEditTool::Blur => {
                        theme::text(
                            ui,
                            gettext(locale, "Blur size"),
                            theme::medium(12.0),
                            palette.secondary,
                        );
                        paint_size_dots(
                            ui,
                            palette,
                            &mut edit.brush_size_frac,
                            Color32::from_rgba_unmultiplied(186, 198, 212, 230),
                        );
                    }
                }
            });
        });
}

/// Draws the interactive photo canvas (rotated texture, strokes, crop handles,
/// rule-of-thirds grid, or freehand Paint/Blur brush cursor).
pub(crate) fn paint_interactive_canvas(
    ui: &mut egui::Ui,
    palette: &Palette,
    room: Rect,
    tex_id: Option<egui::TextureId>,
    edit: &mut PictureEdit,
) {
    if !room.is_positive() {
        return;
    }
    let (wide, tall) = edit.displayed_size();
    let picture = fitted(vec2(wide as f32, tall as f32), room);
    let scale = picture.width() / wide.max(1) as f32;

    if let Some(id) = tex_id {
        paint_turned(ui, id, picture, edit.turns);
    }
    paint_strokes(ui, &edit.strokes, picture, scale);

    let crop_rect = to_screen(edit.crop, picture, scale);
    match edit.tool {
        PictureEditTool::Crop => {
            let moving = ui.interact(crop_rect, ui.scope_id().with("crop-inside"), Sense::DRAG);
            if moving.dragged() {
                let delta = moving.drag_delta() / scale;
                edit.crop = edit.crop.drag(
                    CropEdge::Inside,
                    delta.x.round() as i64,
                    delta.y.round() as i64,
                    wide,
                    tall,
                );
            }
            for (edge, at) in handles(to_screen(edit.crop, picture, scale)) {
                let grip = Rect::from_center_size(at, Vec2::splat(GRIP));
                let response = ui
                    .interact(
                        grip,
                        ui.scope_id().with(("crop-edge", edge as u8)),
                        Sense::DRAG,
                    )
                    .on_hover_cursor(cursor(edge));
                if response.dragged() {
                    let delta = response.drag_delta() / scale;
                    edit.aspect = CropAspect::Free;
                    edit.crop = edit.crop.drag(
                        edge,
                        delta.x.round() as i64,
                        delta.y.round() as i64,
                        wide,
                        tall,
                    );
                }
            }
            shade_outside_whatsapp(ui, *palette, picture, to_screen(edit.crop, picture, scale));
        }
        PictureEditTool::Paint | PictureEditTool::Blur => {
            shade_outside_only(ui, *palette, picture, crop_rect);
            let longest = wide.max(tall).max(1) as f32;
            let brush_px = (edit.brush_size_frac * longest).max(4.0);
            let draw_id = ui.scope_id().with("draw-canvas");
            let draw_resp = ui
                .interact(picture, draw_id, Sense::DRAG)
                .on_hover_cursor(egui::CursorIcon::Crosshair);
            let active_key = draw_id.with("active");
            let to_pixel = |pos: Pos2| -> [f32; 2] {
                [
                    ((pos.x - picture.min.x) / scale).clamp(0.0, wide as f32),
                    ((pos.y - picture.min.y) / scale).clamp(0.0, tall as f32),
                ]
            };
            if draw_resp.drag_started()
                && let Some(pos) = draw_resp.interact_pointer_pos()
            {
                let kind = match edit.tool {
                    PictureEditTool::Paint => PictureStrokeKind::Paint {
                        color: edit.brush_color,
                    },
                    PictureEditTool::Blur => PictureStrokeKind::Blur,
                    PictureEditTool::Crop => unreachable!(),
                };
                edit.redo_strokes.clear();
                edit.strokes.push(PictureStroke {
                    kind,
                    width: brush_px,
                    points: vec![to_pixel(pos)],
                });
                ui.ctx().data_mut(|d| d.insert_temp(active_key, true));
            } else if draw_resp.dragged()
                && ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(active_key).unwrap_or(false))
                && let Some(pos) = draw_resp.interact_pointer_pos()
            {
                let pt = to_pixel(pos);
                if let Some(stroke) = edit.strokes.last_mut() {
                    let min_step = (brush_px * 0.12).max(1.5);
                    let should_push = stroke.points.last().is_none_or(|last| {
                        let dx = pt[0] - last[0];
                        let dy = pt[1] - last[1];
                        dx * dx + dy * dy >= min_step * min_step
                    });
                    if should_push {
                        stroke.points.push(pt);
                    }
                }
            } else if !draw_resp.dragged() {
                ui.ctx().data_mut(|d| d.insert_temp(active_key, false));
            }
            if let Some(hover) = draw_resp.hover_pos() {
                let r = (brush_px * scale * 0.5).max(3.0);
                let ring_color = match edit.tool {
                    PictureEditTool::Paint => Color32::from_rgba_unmultiplied(
                        edit.brush_color[0],
                        edit.brush_color[1],
                        edit.brush_color[2],
                        230,
                    ),
                    PictureEditTool::Blur => Color32::from_rgba_unmultiplied(220, 230, 240, 220),
                    PictureEditTool::Crop => palette.accent,
                };
                let clipped = ui.painter().with_clip_rect(picture);
                clipped.circle_stroke(
                    hover,
                    r + 1.0,
                    Stroke::new(1.5, Color32::from_black_alpha(150)),
                );
                clipped.circle_stroke(hover, r, Stroke::new(1.5, ring_color));
            }
        }
    }
}

/// Sleek circular icon button used inside the floating media editor toolbar.
fn circle_tool_btn(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    active: bool,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, active, tooltip)
        });
        if ui.is_rect_visible(rect) {
            let bg = if active {
                palette.accent
            } else if response.hovered() && enabled {
                palette.surface_hover
            } else {
                Color32::TRANSPARENT
            };
            if bg != Color32::TRANSPARENT {
                ui.painter().circle_filled(rect.center(), 15.0, bg);
            }
            let fg = if active {
                palette.on_accent
            } else if !enabled {
                palette.dim
            } else if response.hovered() {
                palette.text
            } else {
                palette.secondary
            };
            theme::paint_icon(ui, icon, rect, 16.0, fg);
        }
        response
            .on_hover_text(tooltip)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// Thin vertical divider inside a floating toolbar pill.
fn toolbar_divider(ui: &mut egui::Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(6.0, 20.0), Sense::hover());
    ui.painter().line_segment(
        [
            pos2(rect.center().x, rect.top() + 2.0),
            pos2(rect.center().x, rect.bottom() - 2.0),
        ],
        Stroke::new(1.0, palette.outline),
    );
}

/// Four clickable circular size dots (S / M / L / XL) replacing raw sliders.
fn paint_size_dots(ui: &mut egui::Ui, palette: &Palette, size_frac: &mut f32, fill: Color32) {
    let closest = BRUSH_SIZES
        .iter()
        .enumerate()
        .min_by(|(_, (a, _)), (_, (b, _))| {
            (*a - *size_frac).abs().total_cmp(&(*b - *size_frac).abs())
        })
        .map_or(1, |(i, _)| i);

    for (idx, &(frac, radius)) in BRUSH_SIZES.iter().enumerate() {
        let selected = idx == closest;
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                true,
                selected,
                format!("Size {}", idx + 1),
            )
        });
        if ui.is_rect_visible(rect) {
            if selected {
                ui.painter().circle_filled(
                    rect.center(),
                    12.5,
                    palette.accent.gamma_multiply(0.22),
                );
                ui.painter()
                    .circle_stroke(rect.center(), 12.5, Stroke::new(1.5, palette.accent));
            } else if resp.hovered() {
                ui.painter()
                    .circle_filled(rect.center(), 12.0, palette.surface_hover);
            }
            ui.painter().circle_filled(rect.center(), radius, fill);
            ui.painter().circle_stroke(
                rect.center(),
                radius,
                Stroke::new(1.0, Color32::from_black_alpha(70)),
            );
        }
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *size_frac = frac;
        }
    }
}

/// The largest rectangle of `shape`'s proportions centred in `room`.
fn fitted(shape: Vec2, room: Rect) -> Rect {
    let scale = (room.width() / shape.x.max(1.0)).min(room.height() / shape.y.max(1.0));
    Rect::from_center_size(room.center(), shape * scale)
}

/// The texture to draw a pasted picture with, built from its buffer when the
/// strip no longer has it.
fn pasted_texture(
    app: &mut App,
    ctx: &egui::Context,
    edit: &PictureEdit,
) -> Option<egui::TextureHandle> {
    if let Some(at) = app.staged_at(edit.target)
        && let Some(Pending::Picture {
            texture: Some(handle),
            ..
        }) = app.pending.get(at).map(|staged| &staged.item)
    {
        return Some(handle.clone());
    }
    let PictureSource::Pasted(rgba) = &edit.source else {
        return None;
    };
    let key = std::sync::Arc::as_ptr(rgba) as usize;
    if let Some((cached, handle)) = &app.picture_texture
        && *cached == key
    {
        return Some(handle.clone());
    }
    let image = pasted_image(rgba, edit.width, edit.height)?;
    let handle = ctx.load_texture(
        format!("edited-picture-{key}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    app.picture_texture = Some((key, handle.clone()));
    Some(handle)
}

/// A pasted buffer as an image to upload, capped to stay within GPU limits.
fn pasted_image(rgba: &[u8], width: u32, height: u32) -> Option<egui::ColorImage> {
    let full = image::RgbaImage::from_raw(width.max(1), height.max(1), rgba.to_vec())?;
    let small = if width > 1024 || height > 1024 {
        let scale = 1024.0 / width.max(height) as f32;
        let (wide, tall) = (
            ((width as f32 * scale) as u32).max(1),
            ((height as f32 * scale) as u32).max(1),
        );
        image::imageops::resize(&full, wide, tall, image::imageops::FilterType::Triangle)
    } else {
        full
    };
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [small.width() as usize, small.height() as usize],
        &small,
    ))
}

/// Resolves a file or pasted picture's texture id for drawing.
pub(crate) fn texture(
    ui: &mut egui::Ui,
    source: &PictureSource,
    pasted: Option<&egui::TextureHandle>,
    size: Vec2,
) -> Option<egui::TextureId> {
    match source {
        PictureSource::File(path) => {
            let image = widgets::file_image(ui, path);
            match image.load_for_size(ui.ctx(), size) {
                Ok(egui::load::TexturePoll::Ready { texture }) => Some(texture.id),
                _ => None,
            }
        }
        PictureSource::Pasted(_) => pasted.map(egui::TextureHandle::id),
    }
}

/// Which corner of the texture each corner of the picture takes, turned by
/// whole quarter turns clockwise.
fn turned_corners(turns: u8) -> [Pos2; 4] {
    let quarter = usize::from(turns % 4);
    let corners = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    [
        corners[(4 - quarter) % 4],
        corners[(5 - quarter) % 4],
        corners[(6 - quarter) % 4],
        corners[(7 - quarter) % 4],
    ]
}

/// Draws a texture rotated by whole quarter turns clockwise.
pub(crate) fn paint_turned(ui: &egui::Ui, texture: egui::TextureId, rect: Rect, turns: u8) {
    let places = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    let mut mesh = egui::epaint::Mesh {
        texture_id: texture,
        ..Default::default()
    };
    for (place, uv) in places.into_iter().zip(turned_corners(turns)) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: place,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn handles(crop: Rect) -> [(CropEdge, Pos2); 8] {
    [
        (CropEdge::TopLeft, crop.left_top()),
        (CropEdge::Top, crop.center_top()),
        (CropEdge::TopRight, crop.right_top()),
        (CropEdge::Right, crop.right_center()),
        (CropEdge::BottomRight, crop.right_bottom()),
        (CropEdge::Bottom, crop.center_bottom()),
        (CropEdge::BottomLeft, crop.left_bottom()),
        (CropEdge::Left, crop.left_center()),
    ]
}

fn to_screen(crop: PictureCrop, picture: Rect, scale: f32) -> Rect {
    Rect::from_min_size(
        picture.min + vec2(crop.x as f32 * scale, crop.y as f32 * scale),
        vec2(crop.width as f32 * scale, crop.height as f32 * scale),
    )
}

fn cursor(edge: CropEdge) -> egui::CursorIcon {
    match edge {
        CropEdge::Left | CropEdge::Right => egui::CursorIcon::ResizeHorizontal,
        CropEdge::Top | CropEdge::Bottom => egui::CursorIcon::ResizeVertical,
        CropEdge::TopLeft | CropEdge::BottomRight => egui::CursorIcon::ResizeNwSe,
        CropEdge::TopRight | CropEdge::BottomLeft => egui::CursorIcon::ResizeNeSw,
        CropEdge::Inside => egui::CursorIcon::Grab,
    }
}

/// Renders freehand paint and blur strokes over `picture`, clipped to its bounds.
fn paint_strokes(ui: &egui::Ui, strokes: &[PictureStroke], picture: Rect, scale: f32) {
    if strokes.is_empty() {
        return;
    }
    let painter = ui.painter().with_clip_rect(picture);
    for stroke in strokes {
        if stroke.points.is_empty() {
            continue;
        }
        let width = (stroke.width * scale).max(2.0);
        let radius = width * 0.5;
        let to_pos = |&[x, y]: &[f32; 2]| picture.min + vec2(x * scale, y * scale);
        match stroke.kind {
            PictureStrokeKind::Paint { color } => {
                let c = Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]);
                let mut prev: Option<Pos2> = None;
                for pt in &stroke.points {
                    let pos = to_pos(pt);
                    if let Some(a) = prev {
                        painter.line_segment([a, pos], Stroke::new(width, c));
                    }
                    painter.circle_filled(pos, radius, c);
                    prev = Some(pos);
                }
            }
            PictureStrokeKind::Blur => {
                let outer = Color32::from_rgba_unmultiplied(150, 160, 174, 155);
                let inner = Color32::from_rgba_unmultiplied(226, 232, 240, 95);
                let tile = Color32::from_rgba_unmultiplied(40, 48, 58, 70);
                let mut prev: Option<Pos2> = None;
                for pt in &stroke.points {
                    let pos = to_pos(pt);
                    if let Some(a) = prev {
                        painter.line_segment([a, pos], Stroke::new(width, outer));
                        painter.line_segment([a, pos], Stroke::new((width * 0.65).max(1.5), inner));
                    }
                    painter.circle_filled(pos, radius, outer);
                    painter.circle_filled(pos, radius * 0.65, inner);
                    let cell = (radius * 0.45).clamp(3.0, 9.0);
                    let r1 = Rect::from_center_size(
                        pos + vec2(-cell * 0.5, -cell * 0.5),
                        Vec2::splat(cell * 0.85),
                    );
                    let r2 = Rect::from_center_size(
                        pos + vec2(cell * 0.5, cell * 0.5),
                        Vec2::splat(cell * 0.85),
                    );
                    painter.rect_filled(r1, 1.0, tile);
                    painter.rect_filled(r2, 1.0, tile);
                    prev = Some(pos);
                }
            }
        }
    }
}

fn shade_outside_only(ui: &egui::Ui, palette: Palette, picture: Rect, crop: Rect) {
    let shade = palette.window.gamma_multiply(0.55);
    for outside in [
        Rect::from_min_max(picture.min, pos2(picture.max.x, crop.min.y)),
        Rect::from_min_max(pos2(picture.min.x, crop.max.y), picture.max),
        Rect::from_min_max(
            pos2(picture.min.x, crop.min.y),
            pos2(crop.min.x, crop.max.y),
        ),
        Rect::from_min_max(
            pos2(crop.max.x, crop.min.y),
            pos2(picture.max.x, crop.max.y),
        ),
    ] {
        if outside.is_positive() {
            ui.painter().rect_filled(outside, 0.0, shade);
        }
    }
    ui.painter().rect_stroke(
        crop,
        0.0,
        Stroke::new(1.0, Color32::from_white_alpha(150)),
        StrokeKind::Inside,
    );
}

/// Official-WhatsApp-style crop overlay: dark outer vignette, subtle rule-of-thirds
/// 3×3 grid, crisp white border, and sleek L-shaped corner brackets + edge pills.
fn shade_outside_whatsapp(ui: &egui::Ui, _palette: Palette, picture: Rect, crop: Rect) {
    let painter = ui.painter();
    let shade = Color32::from_black_alpha(155);
    for outside in [
        Rect::from_min_max(picture.min, pos2(picture.max.x, crop.min.y)),
        Rect::from_min_max(pos2(picture.min.x, crop.max.y), picture.max),
        Rect::from_min_max(
            pos2(picture.min.x, crop.min.y),
            pos2(crop.min.x, crop.max.y),
        ),
        Rect::from_min_max(
            pos2(crop.max.x, crop.min.y),
            pos2(picture.max.x, crop.max.y),
        ),
    ] {
        if outside.is_positive() {
            painter.rect_filled(outside, 0.0, shade);
        }
    }

    // Subtle rule-of-thirds grid lines.
    let grid = Stroke::new(1.0, Color32::from_white_alpha(65));
    for frac in [1.0 / 3.0, 2.0 / 3.0] {
        let gx = crop.left() + crop.width() * frac;
        let gy = crop.top() + crop.height() * frac;
        painter.line_segment([pos2(gx, crop.top()), pos2(gx, crop.bottom())], grid);
        painter.line_segment([pos2(crop.left(), gy), pos2(crop.right(), gy)], grid);
    }

    // Crisp outer crop frame.
    painter.rect_stroke(
        crop,
        0.0,
        Stroke::new(1.5, Color32::from_white_alpha(230)),
        StrokeKind::Inside,
    );

    // White L-shaped corner brackets.
    let arm = 18.0_f32
        .min(crop.width() * 0.28)
        .min(crop.height() * 0.28)
        .max(6.0);
    let bracket = Stroke::new(3.2, Color32::WHITE);
    let corners = [
        (crop.left_top(), vec2(arm, 0.0), vec2(0.0, arm)),
        (crop.right_top(), vec2(-arm, 0.0), vec2(0.0, arm)),
        (crop.left_bottom(), vec2(arm, 0.0), vec2(0.0, -arm)),
        (crop.right_bottom(), vec2(-arm, 0.0), vec2(0.0, -arm)),
    ];
    for (origin, dx, dy) in corners {
        painter.line_segment([origin, origin + dx], bracket);
        painter.line_segment([origin, origin + dy], bracket);
    }

    // Subtle midpoint edge pills.
    let pill_len = 16.0_f32.min(crop.width() * 0.2).max(6.0);
    let pill_v = 16.0_f32.min(crop.height() * 0.2).max(6.0);
    for r in [
        Rect::from_center_size(crop.center_top(), vec2(pill_len, 3.2)),
        Rect::from_center_size(crop.center_bottom(), vec2(pill_len, 3.2)),
        Rect::from_center_size(crop.left_center(), vec2(3.2, pill_v)),
        Rect::from_center_size(crop.right_center(), vec2(3.2, pill_v)),
    ] {
        painter.rect_filled(r, 1.5, Color32::WHITE);
    }
}

/// Clickable color swatch for the Paint tool.
fn color_swatch(
    ui: &mut egui::Ui,
    palette: &Palette,
    rgba: [u8; 4],
    selected: bool,
    label: &str,
) -> egui::Response {
    let size = Vec2::splat(24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
    });
    if ui.is_rect_visible(rect) {
        let color = Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]);
        let r = if selected { 9.0 } else { 7.5 };
        ui.painter().circle_filled(rect.center(), r, color);
        let ring = if selected {
            Stroke::new(2.0, palette.accent)
        } else if response.hovered() {
            Stroke::new(1.5, palette.text)
        } else {
            Stroke::new(1.0, palette.outline)
        };
        ui.painter().circle_stroke(rect.center(), r + 2.0, ring);
    }
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_fills_the_room_in_one_direction() {
        let room = Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(1000.0, 500.0));
        let wide = fitted(vec2(1920.0, 1080.0), room);
        assert!((wide.height() - 500.0).abs() < 0.01);
        assert!((wide.width() - 500.0 * 16.0 / 9.0).abs() < 0.01);
        assert_eq!(wide.center(), room.center());
        let tall = fitted(vec2(100.0, 1000.0), room);
        assert!((tall.height() - 500.0).abs() < 0.01 && tall.width() < 60.0);
    }

    #[test]
    fn a_quarter_turn_clockwise_puts_the_top_left_at_the_top_right() {
        assert_eq!(
            turned_corners(1),
            [
                Pos2::new(0.0, 1.0),
                Pos2::new(0.0, 0.0),
                Pos2::new(1.0, 0.0),
                Pos2::new(1.0, 1.0),
            ]
        );
    }

    #[test]
    fn turning_takes_whole_quarters_and_comes_back_round() {
        assert_eq!(
            turned_corners(0),
            [
                Pos2::new(0.0, 0.0),
                Pos2::new(1.0, 0.0),
                Pos2::new(1.0, 1.0),
                Pos2::new(0.0, 1.0),
            ]
        );
        assert_eq!(turned_corners(4), turned_corners(0));
        assert_eq!(turned_corners(7), turned_corners(3));
        assert_eq!(turned_corners(2)[0], Pos2::new(1.0, 1.0));
        assert_eq!(turned_corners(2)[1], Pos2::new(0.0, 1.0));
    }
}
