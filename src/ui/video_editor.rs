//! Official-WhatsApp-style inline video editor controls: interactive trim
//! timeline, mute-audio toggle, rotation, and async duration probing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Vec2,
    pos2, vec2,
};

use crate::backend::video_edit::VideoEditSpec;
use crate::i18n::{Locale, gettext};
use crate::theme::{self, Icon, Palette};

/// Action emitted by [`video_toolbar`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoToolbarOutcome {
    pub apply_clicked: bool,
    pub reset_clicked: bool,
}

#[derive(Clone)]
struct DurationProbe {
    path: PathBuf,
    secs: Arc<OnceLock<Option<f32>>>,
}

/// Non-blocking duration probe cached per path in egui temporary memory.
pub fn probe_video_duration(ctx: &egui::Context, path: &Path) -> Option<f32> {
    let key = egui::Id::unique(("video-editor-duration", path));
    if let Some(probe) = ctx.data(|d| d.get_temp::<DurationProbe>(key))
        && probe.path == path
    {
        return probe.secs.get().copied().flatten();
    }
    let slot = Arc::new(OnceLock::new());
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            DurationProbe {
                path: path.to_owned(),
                secs: Arc::clone(&slot),
            },
        );
    });
    let path_owned = path.to_owned();
    let ctx_wake = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("video-editor-probe".into())
        .spawn(move || {
            let dur = crate::backend::video_edit::probe_duration_secs(&path_owned);
            let _ = slot.set(dur);
            ctx_wake.request_repaint();
        });
    None
}

/// Formats seconds as `M:SS`.
pub fn format_mmss(secs: f32) -> String {
    let total = secs.max(0.0).round() as u32;
    let mins = total / 60;
    let rem = total % 60;
    format!("{mins}:{rem:02}")
}

/// Compact floating pill toolbar for editing a video (mute audio, rotate 90°,
/// reset, and optional Apply button for chat attachments).
pub fn video_toolbar(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    spec: &mut VideoEditSpec,
    busy: bool,
    show_apply: bool,
    can_apply: bool,
) -> VideoToolbarOutcome {
    let mut outcome = VideoToolbarOutcome::default();
    Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mute_tip = if spec.muted {
                    gettext(locale, "Audio muted on export (click to keep sound)")
                } else {
                    gettext(locale, "Mute video audio")
                };
                let muted_label = gettext(locale, "Muted");
                if tool_chip(
                    ui,
                    palette,
                    if spec.muted {
                        Icon::VolumeX
                    } else {
                        Icon::Volume2
                    },
                    spec.muted.then_some(muted_label.as_ref()),
                    spec.muted,
                    &mute_tip,
                    !busy,
                )
                .clicked()
                {
                    spec.muted = !spec.muted;
                }

                let rot_deg = (u16::from(spec.turns % 4)) * 90;
                let rot_label = (rot_deg != 0).then(|| format!("{rot_deg}°"));
                if tool_chip(
                    ui,
                    palette,
                    Icon::RotateRight,
                    rot_label.as_deref(),
                    rot_deg != 0,
                    &gettext(locale, "Rotate video 90°"),
                    !busy,
                )
                .clicked()
                {
                    *spec = spec.turned_clockwise();
                }

                if !spec.is_identity() {
                    let reset_label = gettext(locale, "Reset");
                    if tool_chip(
                        ui,
                        palette,
                        Icon::RotateLeft,
                        Some(reset_label.as_ref()),
                        false,
                        &gettext(locale, "Reset video edits"),
                        !busy,
                    )
                    .clicked()
                    {
                        *spec = spec.reset();
                        outcome.reset_clicked = true;
                    }
                }

                if show_apply && (can_apply || busy) {
                    ui.add_space(2.0);
                    if busy {
                        theme::spinner(ui, 15.0, palette.accent);
                    } else if theme::pill_button(ui, palette, &gettext(locale, "Apply"), true)
                        .clicked()
                    {
                        outcome.apply_clicked = true;
                    }
                }
            });
        });
    outcome
}

/// Interactive Official-WhatsApp-style filmstrip trim timeline.
///
/// Returns `Some(seek_secs)` whenever the user drags either trim handle so the
/// caller can live-seek the video preview to the active boundary frame.
pub fn video_trim_timeline(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    spec: &mut VideoEditSpec,
    playhead_secs: Option<f32>,
    max_segment_secs: Option<u32>,
) -> Option<f32> {
    let total = spec.total_secs;
    if !total.is_finite() || total <= 0.5 {
        return None;
    }
    *spec = spec.clamped();
    let mut seek_to: Option<f32> = None;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        let trimmed_dur = spec.trimmed_duration();
        let range_txt = format!(
            "{} – {}  ·  {}",
            format_mmss(spec.start_secs),
            format_mmss(spec.end_secs),
            format_mmss(trimmed_dur),
        );
        ui.horizontal(|ui| {
            theme::text(
                ui,
                range_txt,
                theme::tabular(fastframe_fonts::Weight::Medium, 12.0),
                palette.text,
            );
            if let Some(seg) = max_segment_secs
                && seg > 0
                && trimmed_dur > seg as f32 + 0.5
            {
                let clips = (trimmed_dur / seg as f32).ceil() as u32;
                let badge = gettext(locale, "{count} parts · {s}s")
                    .replace("{count}", &clips.to_string())
                    .replace("{s}", &seg.to_string());
                Frame::new()
                    .fill(palette.accent.gamma_multiply(0.16))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        theme::text(ui, badge, theme::medium(11.0), palette.accent);
                    });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme::text(
                    ui,
                    format_mmss(total),
                    theme::tabular(fastframe_fonts::Weight::Regular, 11.5),
                    palette.secondary,
                );
            });
        });

        let track_h = 34.0;
        let handle_w = 12.0;
        let full_w = ui.available_width().max(120.0);
        let (outer, _) = ui.allocate_exact_size(vec2(full_w, track_h), Sense::hover());
        let inner = Rect::from_min_max(
            pos2(outer.left() + handle_w * 0.5, outer.top()),
            pos2(outer.right() - handle_w * 0.5, outer.bottom()),
        );
        let inner_w = inner.width().max(1.0);

        // Filmstrip base track.
        let painter = ui.painter();
        painter.rect_filled(outer, CornerRadius::same(8), palette.panel);
        painter.rect_stroke(
            outer,
            CornerRadius::same(8),
            Stroke::new(1.0, palette.outline),
            StrokeKind::Inside,
        );

        // Subtle filmstrip frame dividers across the track.
        let segments = ((inner_w / 28.0).floor() as usize).clamp(6, 24);
        let step = inner_w / segments as f32;
        for i in 1..segments {
            let x = inner.left() + i as f32 * step;
            painter.line_segment(
                [pos2(x, inner.top() + 5.0), pos2(x, inner.bottom() - 5.0)],
                Stroke::new(1.0, palette.outline.gamma_multiply(0.55)),
            );
        }

        let start_x = inner.left() + (spec.start_secs / total).clamp(0.0, 1.0) * inner_w;
        let end_x = inner.left() + (spec.end_secs / total).clamp(0.0, 1.0) * inner_w;

        // Dimmed excluded regions outside `[start_x..end_x]`.
        let dim = Color32::from_black_alpha(125);
        if start_x > outer.left() + 1.0 {
            painter.rect_filled(
                Rect::from_min_max(outer.min, pos2(start_x, outer.bottom())),
                CornerRadius {
                    nw: 8,
                    sw: 8,
                    ne: 0,
                    se: 0,
                },
                dim,
            );
        }
        if end_x < outer.right() - 1.0 {
            painter.rect_filled(
                Rect::from_min_max(pos2(end_x, outer.top()), outer.max),
                CornerRadius {
                    nw: 0,
                    sw: 0,
                    ne: 8,
                    se: 8,
                },
                dim,
            );
        }

        // Active selection border & tint.
        let sel_rect = Rect::from_min_max(pos2(start_x, outer.top()), pos2(end_x, outer.bottom()));
        painter.rect_filled(sel_rect, 2.0, palette.accent.gamma_multiply(0.14));
        painter.rect_stroke(
            sel_rect,
            4.0,
            Stroke::new(2.0, palette.accent),
            StrokeKind::Inside,
        );

        // Playhead indicator inside the track.
        if let Some(pos) = playhead_secs {
            let px = inner.left() + (pos / total).clamp(0.0, 1.0) * inner_w;
            painter.line_segment(
                [pos2(px, outer.top() + 2.0), pos2(px, outer.bottom() - 2.0)],
                Stroke::new(2.0, Color32::WHITE),
            );
        }

        // Interactive left & right trim handles.
        let base_id = ui.scope_id().with(id_salt);
        let left_hit = Rect::from_center_size(
            pos2(start_x, outer.center().y),
            vec2(handle_w + 10.0, track_h + 4.0),
        );
        let right_hit = Rect::from_center_size(
            pos2(end_x, outer.center().y),
            vec2(handle_w + 10.0, track_h + 4.0),
        );

        let left_resp = ui
            .interact(
                left_hit,
                base_id.with("trim-start"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if left_resp.dragged()
            && let Some(pointer) = left_resp.interact_pointer_pos()
        {
            let frac = ((pointer.x - inner.left()) / inner_w).clamp(0.0, 1.0);
            let min_span = 1.0_f32.min(total);
            spec.start_secs = (frac * total).clamp(0.0, (spec.end_secs - min_span).max(0.0));
            seek_to = Some(spec.start_secs);
        }

        let right_resp = ui
            .interact(right_hit, base_id.with("trim-end"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if right_resp.dragged()
            && let Some(pointer) = right_resp.interact_pointer_pos()
        {
            let frac = ((pointer.x - inner.left()) / inner_w).clamp(0.0, 1.0);
            let min_span = 1.0_f32.min(total);
            spec.end_secs = (frac * total).clamp((spec.start_secs + min_span).min(total), total);
            seek_to = Some(spec.end_secs);
        }

        // Paint crisp white pill handles with subtle grip lines.
        let draw_handle = |cx: f32, active: bool| {
            let pill = Rect::from_center_size(pos2(cx, outer.center().y), vec2(handle_w, track_h));
            let fill = if active {
                palette.accent
            } else {
                Color32::WHITE
            };
            let grip_color = if active {
                palette.on_accent
            } else {
                Color32::from_rgb(40, 48, 56)
            };
            painter.rect_filled(pill, CornerRadius::same(5), fill);
            painter.rect_stroke(
                pill,
                CornerRadius::same(5),
                Stroke::new(1.0, palette.accent),
                StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    pos2(cx, outer.center().y - 6.0),
                    pos2(cx, outer.center().y + 6.0),
                ],
                Stroke::new(1.6, grip_color),
            );
        };
        draw_handle(start_x, left_resp.dragged() || left_resp.hovered());
        draw_handle(end_x, right_resp.dragged() || right_resp.hovered());
    });

    seek_to
}

/// Sleek circular/pill tool button shared by the video editor toolbar.
fn tool_chip(
    ui: &mut egui::Ui,
    palette: &Palette,
    icon: Icon,
    label: Option<&str>,
    active: bool,
    tooltip: &str,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        if let Some(text) = label {
            theme::soft_button(ui, palette, Some(icon), text, active)
        } else {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if active {
                    palette.accent.gamma_multiply(0.22)
                } else if resp.hovered() {
                    palette.surface_hover
                } else {
                    Color32::TRANSPARENT
                };
                if bg != Color32::TRANSPARENT {
                    ui.painter().circle_filled(rect.center(), 15.0, bg);
                }
                let fg = if active {
                    palette.accent
                } else if resp.hovered() {
                    palette.text
                } else {
                    palette.secondary
                };
                theme::paint_icon(ui, icon, rect, 16.0, fg);
            }
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        }
        .on_hover_text(tooltip)
    })
    .inner
}
