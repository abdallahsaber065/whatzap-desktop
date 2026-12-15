//! Reusable PIN keypad and 3x3 pattern grid widgets for app lock and locked chats.

use egui::{
    Align, CornerRadius, Id, Key, Layout, Modifiers, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2,
    pos2, vec2,
};

use crate::app_lock::{
    LockMethod, MAX_PIN_DIGITS, MIN_PATTERN_NODES, MIN_PIN_DIGITS, normalize_pattern,
};
use crate::i18n::{Locale, gettext};
use crate::theme::{self, Icon, Palette};

/// Width of the PIN pad and pattern canvas blocks so both align cleanly inside
/// centered cards, dialogs, and Settings columns.
pub const WIDGET_WIDTH: f32 = 220.0;

/// Edge length of the square 3x3 pattern grid canvas.
pub const PATTERN_CANVAS_SIZE: f32 = 220.0;

/// Result of one frame of [`show_pin_pad`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinPadOutcome {
    /// True when the user pressed Enter with a valid PIN length (`>= 4` digits).
    pub submitted: bool,
}

/// Result of one frame of [`show_pattern_grid`] or [`show_pattern_grid_localized`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PatternOutcome {
    /// True when the user completed a drag (or pressed Enter) with `>= 4` nodes.
    pub completed: bool,
}

/// Segmented method selector (`Password` / `PIN` / `Pattern`) for Settings and
/// locked-chats setup dialogs. Returns `true` when `selected` changes.
pub fn show_method_selector(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    selected: &mut LockMethod,
    enabled: bool,
) -> bool {
    let mut changed = false;
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for method in LockMethod::ALL {
                let active = *selected == method;
                let label = crate::i18n::localized(locale, method.label());
                let font = theme::medium(13.0);
                let color = if active { palette.accent } else { palette.text };
                let galley = theme::button_label(ui, &label, font, color);
                let padding = vec2(12.0, 7.0);
                let size = galley.size() + padding * 2.0;
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                theme::reveal_focus(&response);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::Button,
                        ui.is_enabled(),
                        active,
                        label.as_ref(),
                    )
                });
                theme::focus_outline(ui, response.id, rect, rect.height() / 2.0);
                if ui.is_rect_visible(rect) {
                    let hovered = ui.is_enabled() && response.hovered();
                    let fill = if active {
                        palette.accent.gamma_multiply(0.18)
                    } else if hovered {
                        palette.surface_hover
                    } else {
                        palette.surface
                    };
                    // Soft background fill without a painted accent stroke (`Stroke::NONE`),
                    // so Tab keyboard focus renders a single border on every palette.
                    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
                    let pos = rect.center() - galley.size() / 2.0;
                    ui.painter().galley(pos, galley, color);
                }
                let response = if ui.is_enabled() {
                    response.on_hover_cursor(egui::CursorIcon::PointingHand)
                } else {
                    response
                };
                if response.clicked() && !active {
                    *selected = method;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Renders masked PIN indicator dots (up to 8 digits) plus a 3x4 numeric
/// keypad (`1..9`, Clear, `0`, Backspace) with full keyboard support (`0..9`,
/// `Backspace`, `Escape`, and `Enter` when `>= 4` digits).
pub fn show_pin_pad(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    id: Id,
    digits: &mut String,
    enabled: bool,
    error: bool,
) -> PinPadOutcome {
    sanitize_pin_digits(digits);

    let mut outcome = PinPadOutcome::default();

    ui.allocate_ui_with_layout(
        vec2(WIDGET_WIDTH, 0.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.set_width(WIDGET_WIDTH);
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

            // Masked dot display bar; owns focus for keyboard PIN entry.
            let (_, dots_rect) = ui.allocate_space(vec2(WIDGET_WIDTH, 44.0));
            let dots_response = ui.interact(dots_rect, id, Sense::click());
            theme::reveal_focus(&dots_response);
            theme::focus_outline(ui, dots_response.id, dots_rect, f32::from(theme::RADIUS));
            let count_label = format!("{} / {}", digits.len(), MAX_PIN_DIGITS);
            dots_response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::TextInput,
                    enabled && ui.is_enabled(),
                    format!("{}: {count_label}", gettext(locale, "PIN")),
                )
            });

            let mut auto_focused = false;
            if enabled && ui.memory(|m| m.focused().is_none()) {
                dots_response.request_focus();
                auto_focused = true;
            }
            if enabled && dots_response.clicked() {
                dots_response.request_focus();
            }

            let focused = enabled
                && !ui.ctx().text_edit_focused()
                && (auto_focused || ui.memory(|m| m.has_focus(id)));

            if focused {
                handle_pin_keyboard(ui, digits, &mut outcome);
            }

            if ui.is_rect_visible(dots_rect) {
                paint_pin_dots(
                    ui,
                    palette,
                    dots_rect,
                    digits.len(),
                    enabled,
                    focused,
                    error,
                );
            }

            // 3x4 keypad grid: 3 columns of 68 px + two 8 px gaps = 220 px.
            let key_size = vec2(68.0, 44.0);
            let rows: [[PinKey; 3]; 4] = [
                [PinKey::Digit('1'), PinKey::Digit('2'), PinKey::Digit('3')],
                [PinKey::Digit('4'), PinKey::Digit('5'), PinKey::Digit('6')],
                [PinKey::Digit('7'), PinKey::Digit('8'), PinKey::Digit('9')],
                [PinKey::Clear, PinKey::Digit('0'), PinKey::Backspace],
            ];

            for (row_idx, row) in rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (col_idx, &key) in row.iter().enumerate() {
                        let key_enabled = enabled
                            && match key {
                                PinKey::Digit(_) => digits.len() < MAX_PIN_DIGITS,
                                PinKey::Clear | PinKey::Backspace => !digits.is_empty(),
                            };
                        let key_id = id.with(("pin-key", row_idx, col_idx));
                        if pin_key_button(ui, palette, locale, key_id, key_size, key, key_enabled) {
                            ui.memory_mut(|m| m.request_focus(id));
                            match key {
                                PinKey::Digit(ch) => {
                                    if digits.len() < MAX_PIN_DIGITS {
                                        digits.push(ch);
                                    }
                                }
                                PinKey::Clear => digits.clear(),
                                PinKey::Backspace => {
                                    digits.pop();
                                }
                            }
                        }
                    }
                });
            }
        },
    );

    outcome
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PinKey {
    Digit(char),
    Clear,
    Backspace,
}

fn sanitize_pin_digits(digits: &mut String) {
    digits.retain(|ch| ch.is_ascii_digit());
    if digits.len() > MAX_PIN_DIGITS {
        digits.truncate(MAX_PIN_DIGITS);
    }
}

fn handle_pin_keyboard(ui: &Ui, digits: &mut String, outcome: &mut PinPadOutcome) {
    ui.input_mut(|input| {
        let ctrl_or_cmd = input.modifiers.command || input.modifiers.ctrl || input.modifiers.alt;

        // Prefer Event::Text for digits (handles numpad and AZERTY/non-US layouts),
        // removing matching Key::Num* presses so nothing is double-counted.
        if !ctrl_or_cmd {
            let mut typed_digits = Vec::new();
            let mut had_text_digit = false;
            input.events.retain(|event| match event {
                egui::Event::Text(text)
                    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    had_text_digit = true;
                    typed_digits.extend(text.chars());
                    false
                }
                _ => true,
            });
            if had_text_digit {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        egui::Event::Key {
                            key,
                            pressed: true,
                            ..
                        } if key_to_digit(*key).is_some()
                    )
                });
            } else {
                input.events.retain(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.command && !modifiers.ctrl && !modifiers.alt => {
                        if let Some(ch) = key_to_digit(*key) {
                            typed_digits.push(ch);
                            false
                        } else {
                            true
                        }
                    }
                    _ => true,
                });
            }
            for ch in typed_digits {
                if digits.len() < MAX_PIN_DIGITS {
                    digits.push(ch);
                }
            }
        }

        if input.consume_key(Modifiers::NONE, Key::Backspace) {
            digits.pop();
        }
        if !digits.is_empty() && input.consume_key(Modifiers::NONE, Key::Escape) {
            digits.clear();
        }
        if digits.len() >= MIN_PIN_DIGITS && input.consume_key(Modifiers::NONE, Key::Enter) {
            outcome.submitted = true;
        }
    });
}

fn key_to_digit(key: Key) -> Option<char> {
    Some(match key {
        Key::Num0 => '0',
        Key::Num1 => '1',
        Key::Num2 => '2',
        Key::Num3 => '3',
        Key::Num4 => '4',
        Key::Num5 => '5',
        Key::Num6 => '6',
        Key::Num7 => '7',
        Key::Num8 => '8',
        Key::Num9 => '9',
        _ => return None,
    })
}

fn paint_pin_dots(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    entered: usize,
    enabled: bool,
    focused: bool,
    error: bool,
) {
    let painter = ui.painter();
    let ring_color = if error {
        palette.danger
    } else if focused || entered > 0 {
        palette.accent
    } else {
        palette.outline
    };
    let fill = if enabled {
        palette.surface
    } else {
        palette.surface.gamma_multiply(0.6)
    };
    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS),
        Stroke::new(if error || focused { 1.5 } else { 1.0 }, ring_color),
        egui::StrokeKind::Inside,
    );

    let step = 22.0;
    let total_span = step * (MAX_PIN_DIGITS.saturating_sub(1) as f32);
    let start_x = rect.center().x - total_span / 2.0;
    let y = rect.center().y;
    let dot_color = if error {
        palette.danger
    } else {
        palette.accent
    };

    for idx in 0..MAX_PIN_DIGITS {
        let center = pos2(start_x + step * (idx as f32), y);
        if idx < entered {
            painter.circle_filled(center, 8.5, dot_color.gamma_multiply(0.22));
            painter.circle_filled(center, 5.5, dot_color);
        } else if idx < MIN_PIN_DIGITS {
            let stroke_color = if error {
                palette.danger.gamma_multiply(0.55)
            } else {
                palette.secondary.gamma_multiply(0.75)
            };
            painter.circle_stroke(center, 5.0, Stroke::new(1.5, stroke_color));
        } else {
            painter.circle_stroke(
                center,
                3.5,
                Stroke::new(1.0, palette.dim.gamma_multiply(0.55)),
            );
        }
    }
}

fn pin_key_button(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    id: Id,
    size: Vec2,
    key: PinKey,
    enabled: bool,
) -> bool {
    let (_, rect) = ui.allocate_space(size);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    if enabled {
        theme::reveal_focus(&response);
        theme::focus_outline(ui, response.id, rect, f32::from(theme::RADIUS));
    }

    let accessible = match key {
        PinKey::Digit(ch) => ch.to_string(),
        PinKey::Clear => gettext(locale, "Clear").into_owned(),
        PinKey::Backspace => gettext(locale, "Backspace").into_owned(),
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            enabled && ui.is_enabled(),
            &accessible,
        )
    });

    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let active = enabled && response.is_pointer_button_down_on();
        let fill = if !enabled {
            palette.surface.gamma_multiply(0.55)
        } else if active {
            palette.surface_active
        } else if hovered {
            palette.surface_hover
        } else {
            palette.surface
        };
        let stroke_color = if active || hovered {
            palette.accent
        } else {
            palette.outline
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.0, stroke_color),
            egui::StrokeKind::Inside,
        );

        let fg = if !enabled {
            palette.dim
        } else if matches!(key, PinKey::Clear | PinKey::Backspace) {
            palette.secondary
        } else {
            palette.text
        };

        match key {
            PinKey::Digit(ch) => {
                let mut buf = [0u8; 4];
                let label = ch.encode_utf8(&mut buf);
                let galley = theme::button_label(ui, label, theme::semibold(17.0), fg);
                let pos = rect.center() - galley.size() / 2.0;
                ui.painter().galley(pos, galley, fg);
            }
            PinKey::Clear => {
                let text = gettext(locale, "Clear");
                let galley = theme::button_label(ui, &text, theme::medium(12.5), fg);
                let pos = rect.center() - galley.size() / 2.0;
                ui.painter().galley(pos, galley, fg);
            }
            PinKey::Backspace => {
                theme::paint_icon(ui, Icon::ArrowLeft, rect, 17.0, fg);
            }
        }
    }

    let clicked = enabled && response.clicked();
    if enabled {
        let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

/// Center position of `node` (`0..9`) on a square 3x3 pattern canvas `rect`.
pub fn pattern_node_center(rect: Rect, node: u8) -> Pos2 {
    let clamped = node.min(8);
    let row = clamped / 3;
    let col = clamped % 3;
    let side = rect.width().min(rect.height());
    let inset = side * 0.175;
    let step_x = (rect.width() - 2.0 * inset) / 2.0;
    let step_y = (rect.height() - 2.0 * inset) / 2.0;
    pos2(
        rect.left() + inset + f32::from(col) * step_x,
        rect.top() + inset + f32::from(row) * step_y,
    )
}

/// Hit radius for picking a dot on `rect`, sized so diagonal knight moves pass
/// cleanly between neighboring dots without false captures.
pub fn pattern_hit_radius(rect: Rect) -> f32 {
    (rect.width().min(rect.height()) * 0.109).clamp(12.0, 28.0)
}

/// Returns the 3x3 node index (`0..9`) under `pointer`, if within hit radius.
pub fn hit_pattern_node(rect: Rect, pointer: Pos2) -> Option<u8> {
    let max_dist_sq = pattern_hit_radius(rect).powi(2);
    let mut best: Option<(u8, f32)> = None;
    for node in 0..9u8 {
        let dist_sq = pattern_node_center(rect, node).distance_sq(pointer);
        if dist_sq <= max_dist_sq && best.is_none_or(|(_, best_sq)| dist_sq < best_sq) {
            best = Some((node, dist_sq));
        }
    }
    best.map(|(node, _)| node)
}

/// Appends `node` (`0..9`) to `nodes` if valid and not already present,
/// normalizing collinear midpoints via [`crate::app_lock::normalize_pattern`].
/// Returns `true` when `nodes` changed.
pub fn append_pattern_node(nodes: &mut Vec<u8>, node: u8) -> bool {
    if node >= 9 || nodes.contains(&node) {
        return false;
    }
    let before = nodes.len();
    nodes.push(node);
    *nodes = normalize_pattern(nodes);
    nodes.len() != before
}

#[derive(Clone, Copy, Debug, Default)]
struct PatternDragState {
    dragging: bool,
    drag_moved: bool,
    last_was_drag: bool,
    press_pos: Option<Pos2>,
    start_node: Option<u8>,
}

/// Renders an interactive 220x220 3x3 pattern lock canvas (with English fallback
/// labels). Supports dragging across dots with collinear midpoint insertion,
/// clicking individual dots, a Clear button, and keyboard keys `1..9`.
pub fn show_pattern_grid(
    ui: &mut Ui,
    palette: &Palette,
    id: Id,
    nodes: &mut Vec<u8>,
    enabled: bool,
    error: bool,
) -> PatternOutcome {
    show_pattern_grid_localized(ui, palette, Locale::English, id, nodes, enabled, error)
}

/// Localized variant of [`show_pattern_grid`].
pub fn show_pattern_grid_localized(
    ui: &mut Ui,
    palette: &Palette,
    locale: Locale,
    id: Id,
    nodes: &mut Vec<u8>,
    enabled: bool,
    error: bool,
) -> PatternOutcome {
    // Keep external mutations normalized.
    let normalized = normalize_pattern(nodes);
    if *nodes != normalized {
        *nodes = normalized;
    }

    let state_id = id.with("pattern-drag-state");
    let mut state = ui
        .ctx()
        .data(|data| data.get_temp::<PatternDragState>(state_id))
        .unwrap_or_default();
    if !enabled {
        state.dragging = false;
    }

    let mut outcome = PatternOutcome::default();

    ui.allocate_ui_with_layout(
        vec2(PATTERN_CANVAS_SIZE, 0.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.set_width(PATTERN_CANVAS_SIZE);
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);

            let (_, rect) = ui.allocate_space(Vec2::splat(PATTERN_CANVAS_SIZE));
            let sense = if enabled {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            };
            let response = ui.interact(rect, id, sense);
            if enabled {
                theme::reveal_focus(&response);
                theme::focus_outline(ui, response.id, rect, 12.0);
            }
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    enabled && ui.is_enabled(),
                    format!(
                        "{} ({}/{}+)",
                        gettext(locale, "Pattern"),
                        nodes.len(),
                        MIN_PATTERN_NODES
                    ),
                )
            });

            let mut auto_focused = false;
            if enabled && ui.memory(|m| m.focused().is_none()) {
                response.request_focus();
                auto_focused = true;
            }

            let pointer_pos = ui.input(|input| input.pointer.interact_pos());

            if enabled {
                if response.drag_started() {
                    response.request_focus();
                    let hit = pointer_pos.and_then(|pos| hit_pattern_node(rect, pos));
                    if state.last_was_drag || error {
                        nodes.clear();
                    }
                    state.dragging = true;
                    state.drag_moved = false;
                    state.press_pos = pointer_pos;
                    state.start_node = hit;
                    if let Some(node) = hit
                        && nodes.is_empty()
                    {
                        append_pattern_node(nodes, node);
                    }
                }

                if state.dragging
                    && response.dragged()
                    && let Some(pos) = pointer_pos
                {
                        let moved_far = state
                            .press_pos
                            .is_some_and(|start| start.distance(pos) > 6.0);
                        let hit = hit_pattern_node(rect, pos);
                        if moved_far || (hit.is_some() && hit != state.start_node) {
                            if !state.drag_moved {
                                // Promote a press that began over an existing click pattern
                                // when the user actually drags across dots.
                                if let Some(start) = state.start_node
                                    && nodes.len() >= MIN_PATTERN_NODES
                                {
                                    nodes.clear();
                                    append_pattern_node(nodes, start);
                                }
                            }
                            state.drag_moved = true;
                            state.last_was_drag = true;
                        }
                        if let Some(node) = hit
                            && (state.drag_moved || nodes.is_empty())
                        {
                            append_pattern_node(nodes, node);
                        }
                }

                if response.drag_stopped() {
                    state.dragging = false;
                    if state.drag_moved {
                        state.last_was_drag = true;
                        if nodes.len() >= MIN_PATTERN_NODES {
                            outcome.completed = true;
                        }
                    } else {
                        state.last_was_drag = false;
                        if let Some(node) = state.start_node {
                            append_pattern_node(nodes, node);
                        }
                    }
                    state.press_pos = None;
                    state.start_node = None;
                } else if response.clicked() && !state.dragging {
                    response.request_focus();
                    state.last_was_drag = false;
                    if error {
                        nodes.clear();
                    }
                    if let Some(node) = pointer_pos.and_then(|pos| hit_pattern_node(rect, pos)) {
                        append_pattern_node(nodes, node);
                    }
                }
            }

            let focused = enabled
                && !ui.ctx().text_edit_focused()
                && (auto_focused || ui.memory(|m| m.has_focus(id)));
            if focused {
                handle_pattern_keyboard(ui, nodes, &mut state, &mut outcome);
            }

            if ui.is_rect_visible(rect) {
                let hover_node = if enabled && response.hovered() {
                    pointer_pos.and_then(|pos| hit_pattern_node(rect, pos))
                } else {
                    None
                };
                let rubber_band_to = if state.dragging && !nodes.is_empty() {
                    pointer_pos.map(|pos| pos.clamp(rect.min, rect.max))
                } else {
                    None
                };
                paint_pattern_grid(
                    ui,
                    palette,
                    rect,
                    nodes,
                    enabled,
                    focused || state.dragging,
                    error,
                    hover_node,
                    rubber_band_to,
                );
            }

            if enabled {
                let _ = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }

            // Compact footer row with dot count and Clear button.
            ui.horizontal(|ui| {
                ui.set_width(PATTERN_CANVAS_SIZE);
                let dots_text = gettext(locale, "{count} / {min}+ dots")
                    .replace("{count}", &nodes.len().to_string())
                    .replace("{min}", &MIN_PATTERN_NODES.to_string());
                let count_color = if error {
                    palette.danger
                } else if nodes.len() >= MIN_PATTERN_NODES {
                    palette.accent
                } else {
                    palette.secondary
                };
                theme::text(ui, dots_text, theme::regular(12.0), count_color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_clear = enabled && !nodes.is_empty();
                    if ui
                        .add_enabled_ui(can_clear, |ui| {
                            theme::soft_button(
                                ui,
                                palette,
                                Some(Icon::RotateLeft),
                                &gettext(locale, "Clear"),
                                false,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        nodes.clear();
                        state.dragging = false;
                        state.drag_moved = false;
                        state.last_was_drag = false;
                    }
                });
            });
        },
    );

    ui.ctx().data_mut(|data| data.insert_temp(state_id, state));

    outcome
}

fn handle_pattern_keyboard(
    ui: &Ui,
    nodes: &mut Vec<u8>,
    state: &mut PatternDragState,
    outcome: &mut PatternOutcome,
) {
    ui.input_mut(|input| {
        let ctrl_or_cmd = input.modifiers.command || input.modifiers.ctrl || input.modifiers.alt;

        if !ctrl_or_cmd {
            let mut typed_nodes = Vec::new();
            let mut had_text_digit = false;
            input.events.retain(|event| match event {
                egui::Event::Text(text)
                    if !text.is_empty() && text.bytes().all(|b| (b'1'..=b'9').contains(&b)) =>
                {
                    had_text_digit = true;
                    typed_nodes.extend(text.bytes().map(|b| b - b'1'));
                    false
                }
                _ => true,
            });
            if had_text_digit {
                input.events.retain(|event| {
                    !matches!(
                        event,
                        egui::Event::Key {
                            key,
                            pressed: true,
                            ..
                        } if key_to_pattern_node(*key).is_some()
                    )
                });
            } else {
                input.events.retain(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if !modifiers.command && !modifiers.ctrl && !modifiers.alt => {
                        if let Some(node) = key_to_pattern_node(*key) {
                            typed_nodes.push(node);
                            false
                        } else {
                            true
                        }
                    }
                    _ => true,
                });
            }
            if !typed_nodes.is_empty() {
                state.last_was_drag = false;
                for node in typed_nodes {
                    append_pattern_node(nodes, node);
                }
            }
        }

        if input.consume_key(Modifiers::NONE, Key::Backspace) {
            nodes.pop();
            state.last_was_drag = false;
        }
        if !nodes.is_empty() && input.consume_key(Modifiers::NONE, Key::Escape) {
            nodes.clear();
            state.last_was_drag = false;
        }
        if nodes.len() >= MIN_PATTERN_NODES && input.consume_key(Modifiers::NONE, Key::Enter) {
            outcome.completed = true;
        }
    });
}

fn key_to_pattern_node(key: Key) -> Option<u8> {
    Some(match key {
        Key::Num1 => 0,
        Key::Num2 => 1,
        Key::Num3 => 2,
        Key::Num4 => 3,
        Key::Num5 => 4,
        Key::Num6 => 5,
        Key::Num7 => 6,
        Key::Num8 => 7,
        Key::Num9 => 8,
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)]
fn paint_pattern_grid(
    ui: &Ui,
    palette: &Palette,
    rect: Rect,
    nodes: &[u8],
    enabled: bool,
    active_border: bool,
    error: bool,
    hover_node: Option<u8>,
    rubber_band_to: Option<Pos2>,
) {
    let painter = ui.painter();
    let line_color = if error {
        palette.danger
    } else {
        palette.accent
    };
    let bg = if enabled {
        palette.surface
    } else {
        palette.surface.gamma_multiply(0.6)
    };
    let border_color = if error {
        palette.danger
    } else if active_border {
        palette.accent
    } else {
        palette.outline
    };

    painter.rect_filled(rect, CornerRadius::same(12), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(if error || active_border { 1.5 } else { 1.0 }, border_color),
        egui::StrokeKind::Inside,
    );

    // Connected path segments between visited nodes.
    if nodes.len() >= 2 {
        let points: Vec<Pos2> = nodes
            .iter()
            .map(|&node| pattern_node_center(rect, node))
            .collect();
        painter.add(Shape::line(
            points.clone(),
            Stroke::new(8.0, line_color.gamma_multiply(0.20)),
        ));
        painter.add(Shape::line(points, Stroke::new(3.5, line_color)));
    }

    // Active rubber-band segment from the last node to the dragged pointer.
    if let (Some(&last), Some(target)) = (nodes.last(), rubber_band_to) {
        let origin = pattern_node_center(rect, last);
        painter.line_segment(
            [origin, target],
            Stroke::new(2.5, line_color.gamma_multiply(0.65)),
        );
    }

    // Draw the 9 grid nodes.
    for node in 0..9u8 {
        let center = pattern_node_center(rect, node);
        let visited = nodes.contains(&node);
        let hovered = hover_node == Some(node);

        if visited {
            painter.circle_filled(center, 18.0, line_color.gamma_multiply(0.16));
            painter.circle_filled(center, 14.0, bg);
            painter.circle_stroke(center, 14.0, Stroke::new(2.0, line_color));
            painter.circle_filled(center, 5.5, line_color);
        } else {
            if hovered {
                painter.circle_filled(center, 15.0, palette.surface_hover);
            }
            let ring_color = if hovered {
                palette.accent.gamma_multiply(0.75)
            } else {
                palette.outline
            };
            let dot_color = if !enabled {
                palette.dim.gamma_multiply(0.6)
            } else if hovered {
                palette.text
            } else {
                palette.dim
            };
            painter.circle_stroke(center, 12.0, Stroke::new(1.0, ring_color));
            painter.circle_filled(center, 4.5, dot_color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_canvas() -> Rect {
        Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(PATTERN_CANVAS_SIZE))
    }

    #[test]
    fn pattern_grid_geometry_lays_out_3x3_symmetrically() {
        let rect = test_canvas();
        let top_left = pattern_node_center(rect, 0);
        let center = pattern_node_center(rect, 4);
        let bottom_right = pattern_node_center(rect, 8);
        assert!((center.x - rect.center().x).abs() < 0.01);
        assert!((center.y - rect.center().y).abs() < 0.01);
        assert!(top_left.x < center.x && center.x < bottom_right.x);
        assert!(top_left.y < center.y && center.y < bottom_right.y);

        // Every node center hits itself accurately.
        for node in 0..9u8 {
            let pos = pattern_node_center(rect, node);
            assert_eq!(hit_pattern_node(rect, pos), Some(node));
        }

        // Corners outside the hit radius return None.
        assert_eq!(hit_pattern_node(rect, rect.min), None);
        assert_eq!(hit_pattern_node(rect, rect.max), None);
    }

    #[test]
    fn knight_move_midpoint_passes_cleanly_between_adjacent_nodes() {
        let rect = test_canvas();
        // Midpoint along knight move 0 -> 5 sits midway between nodes 1 and 4
        // and must not falsely capture either node.
        let p0 = pattern_node_center(rect, 0);
        let p5 = pattern_node_center(rect, 5);
        let mid = pos2((p0.x + p5.x) * 0.5, (p0.y + p5.y) * 0.5);
        assert_eq!(hit_pattern_node(rect, mid), None);
    }

    #[test]
    fn append_pattern_node_inserts_collinear_midpoints_and_deduplicates() {
        let mut nodes = Vec::new();
        assert!(append_pattern_node(&mut nodes, 0));
        assert!(!append_pattern_node(&mut nodes, 0));
        assert!(append_pattern_node(&mut nodes, 2));
        assert_eq!(nodes, vec![0, 1, 2]);
        assert!(append_pattern_node(&mut nodes, 8));
        assert_eq!(nodes, vec![0, 1, 2, 5, 8]);
        assert!(!append_pattern_node(&mut nodes, 9));
        assert_eq!(nodes, vec![0, 1, 2, 5, 8]);
    }

    #[test]
    fn pin_pad_handles_keyboard_digits_backspace_and_enter() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let palette = Palette::dark();
        let id = Id::unique("test-pin-pad");
        let mut digits = String::new();

        // Type "123" + Enter (too short: must not submit).
        let mut outcome = PinPadOutcome::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::Text("123".into()),
                    egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                outcome = show_pin_pad(ui, &palette, Locale::English, id, &mut digits, true, false);
            },
        );
        output.textures_delta.clear();
        assert_eq!(digits, "123");
        assert!(!outcome.submitted);

        // Press '4', then '5', then Backspace -> "1234", not yet submitted.
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::Key {
                        key: Key::Num4,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: Key::Num5,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: Key::Backspace,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                outcome = show_pin_pad(ui, &palette, Locale::English, id, &mut digits, true, false);
            },
        );
        output.textures_delta.clear();
        assert_eq!(digits, "1234");
        assert!(!outcome.submitted);

        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                outcome = show_pin_pad(ui, &palette, Locale::English, id, &mut digits, true, false);
            },
        );
        output.textures_delta.clear();
        assert!(outcome.submitted);
    }

    #[test]
    fn pattern_grid_keyboard_input_inserts_midpoints_and_completes_on_enter() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let palette = Palette::dark();
        let id = Id::unique("test-pattern-grid");
        let mut nodes = Vec::new();
        let mut outcome = PatternOutcome::default();

        // Keys 1 -> 3 -> 9 map to nodes 0 -> 2 -> 8 => normalized [0, 1, 2, 5, 8].
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::Key {
                        key: Key::Num1,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: Key::Num3,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: Key::Num9,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| {
                outcome = show_pattern_grid(ui, &palette, id, &mut nodes, true, false);
            },
        );
        output.textures_delta.clear();
        assert_eq!(nodes, vec![0, 1, 2, 5, 8]);
        assert!(!outcome.completed);

        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                outcome = show_pattern_grid(ui, &palette, id, &mut nodes, true, false);
            },
        );
        output.textures_delta.clear();
        assert!(outcome.completed);
    }
}
