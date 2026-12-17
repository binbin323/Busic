use std::sync::Arc;

use busic_core::model::{ArtworkPalette, AudioTrack, BusicBottomTab, format_duration_ms};
use egui::text::{CCursor, CCursorRange};
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Mesh, Order, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, TextureHandle, Ui, UiBuilder, pos2, vec2,
};

use crate::artwork::{ArtworkCache, color32_from_rgb};
use crate::state::BusicState;
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::motion::{
    DissolveWeights, SpringSpec, advance_phase, animate_spring, automix_dissolve_weights,
    automix_waveform_morph_state, smoothstep,
};
use crate::ui::shapes::{
    connected_segment_radius, paint_acoustic_waveform_progress_scaled, paint_bottom_scrim,
    paint_elevation_shadow, paint_equalizer_bars, paint_rounded_progress_wash,
    segmented_item_radius, track_waveform_seed,
};
use crate::ui::theme::{BusicTheme, font_bold, font_medium, font_regular, has_native_bold_cjk};

/// Paints crisp bold text: uses the dedicated Bold font family (native Bold Latin + native Bold
/// CJK when available) and applies an ultra-clean sub-pixel optical weight pass for CJK on
/// variable-font-only Android devices so headings and titles carry true MD3E visual authority.
pub fn paint_bold_text(
    painter: &egui::Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    size: f32,
    color: Color32,
) {
    let font = font_bold(size);
    let galley = painter.layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let sz = galley.size();
    let origin = align_origin(pos, sz, align);
    if !has_native_bold_cjk() && !text.is_ascii() {
        painter.galley_with_override_text_color(
            origin + vec2(0.48, 0.0),
            Arc::clone(&galley),
            color.gamma_multiply(0.88),
        );
    }
    painter.galley_with_override_text_color(origin, galley, color);
}

/// Paints crisp medium-weight text (for buttons, chips, and subtitles with prominence).
pub fn paint_medium_text(
    painter: &egui::Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    size: f32,
    color: Color32,
) {
    let font = font_medium(size);
    let galley = painter.layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let sz = galley.size();
    let origin = align_origin(pos, sz, align);
    if !has_native_bold_cjk() && !text.is_ascii() {
        painter.galley_with_override_text_color(
            origin + vec2(0.32, 0.0),
            Arc::clone(&galley),
            color.gamma_multiply(0.55),
        );
    }
    painter.galley_with_override_text_color(origin, galley, color);
}

/// Layout-friendly bold label widget with true CJK optical bold weight.
pub fn bold_label(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    let font = font_bold(size);
    let max_w = ui.available_width().max(80.0);
    let galley = ui
        .painter()
        .layout(text.to_string(), font, Color32::WHITE, max_w);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if !has_native_bold_cjk() && !text.is_ascii() {
        ui.painter().galley_with_override_text_color(
            rect.min + vec2(0.48, 0.0),
            Arc::clone(&galley),
            color.gamma_multiply(0.88),
        );
    }
    ui.painter()
        .galley_with_override_text_color(rect.min, galley, color);
    resp
}

/// Layout-friendly medium-weight label widget.
pub fn medium_label(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    let font = font_medium(size);
    let max_w = ui.available_width().max(80.0);
    let galley = ui
        .painter()
        .layout(text.to_string(), font, Color32::WHITE, max_w);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if !has_native_bold_cjk() && !text.is_ascii() {
        ui.painter().galley_with_override_text_color(
            rect.min + vec2(0.32, 0.0),
            Arc::clone(&galley),
            color.gamma_multiply(0.55),
        );
    }
    ui.painter()
        .galley_with_override_text_color(rect.min, galley, color);
    resp
}

/// Paints a single-line text label with optional optical-defocus dissolve (`blur` in `0.0..=1.0`),
/// reusing a single white-laid-out `Galley` so `GalleyCache` stays warm on every animation frame.
#[allow(clippy::too_many_arguments)]
pub fn paint_dissolving_text(
    painter: &egui::Painter,
    pos: Pos2,
    align: Align2,
    font: FontId,
    text: &str,
    color: Color32,
    faux_bold_offset: f32,
    faux_bold_alpha: f32,
    alpha: f32,
    blur: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.004 || text.is_empty() {
        return;
    }
    let b = blur.clamp(0.0, 1.0);
    let galley = painter.layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let origin = align_origin(pos, galley.size(), align);
    if b > 0.005 {
        let dx = 2.4 * b;
        let dy = 0.95 * b;
        let ghost = color.gamma_multiply(a * 0.14 * b);
        for (ox, oy) in [(-dx, -dy), (dx, -dy), (-dx, dy), (dx, dy)] {
            painter.galley_with_override_text_color(
                origin + vec2(ox, oy),
                Arc::clone(&galley),
                ghost,
            );
        }
    }
    let core_a = a * (1.0 - 0.30 * b);
    if faux_bold_offset > 0.0 && !has_native_bold_cjk() && !text.is_ascii() {
        painter.galley_with_override_text_color(
            origin + vec2(faux_bold_offset, 0.0),
            Arc::clone(&galley),
            color.gamma_multiply(core_a * faux_bold_alpha),
        );
    }
    painter.galley_with_override_text_color(origin, galley, color.gamma_multiply(core_a));
}

fn align_origin(pos: Pos2, size: egui::Vec2, align: Align2) -> Pos2 {
    let x = match align.x() {
        Align::LEFT => pos.x,
        Align::Center => pos.x - size.x * 0.5,
        Align::RIGHT => pos.x - size.x,
    };
    let y = match align.y() {
        Align::TOP => pos.y,
        Align::Center => pos.y - size.y * 0.5,
        Align::BOTTOM => pos.y - size.y,
    };
    pos2(x, y)
}

/// Standard MD3E tonal card frame (`surface_container_low`, zero harsh borders).
pub fn card_frame(theme: &BusicTheme, radius: u8) -> egui::Frame {
    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(Margin::same(16))
}

/// Custom tonal container frame (`primary_container`, `secondary_container`, `tertiary_container`).
pub fn tonal_card_frame(fill: Color32, radius: u8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(Margin::same(16))
}

/// MD3E Pill Search / Text Input Field (`surface_container_highest`, 23dp pill radius,
/// focus outline ring, leading icon, and trailing clear button).
/// Returns `(Response, submitted_via_enter)`.
/// Per-frame Android `GameTextInput` IME events drained from `PlatformEvent`.
#[derive(Debug, Clone, Default)]
pub struct ImeFrameEvents {
    pub pending_text: Option<(String, i32, i32)>,
    pub submit_pressed: bool,
    pub dismissed: bool,
}

/// Outbound Android IME synchronization command flushed at the end of each UI frame.
#[derive(Debug, Clone, Default)]
pub enum ImeSyncCommand {
    #[default]
    None,
    Open {
        text: String,
        is_search: bool,
    },
    SyncText(String),
}

pub fn ime_events_id() -> Id {
    Id::unique("busic_ime_frame_events")
}

pub fn ime_cmd_id() -> Id {
    Id::unique("busic_ime_sync_cmd")
}

pub fn ime_visible_id() -> Id {
    Id::unique("busic_ime_visible_flag")
}

pub fn ime_bottom_id() -> Id {
    Id::unique("busic_ime_bottom_dp")
}

pub fn top_inset_id() -> Id {
    Id::unique("busic_top_inset_dp")
}

pub fn queue_ime_open(ctx: &egui::Context, text: &str, is_search: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(
            ime_cmd_id(),
            ImeSyncCommand::Open {
                text: text.to_string(),
                is_search,
            },
        );
    });
}

pub fn queue_ime_sync_text(ctx: &egui::Context, text: &str) {
    ctx.data_mut(|d| {
        // Don't overwrite a pending Open command in the same frame
        if !matches!(
            d.get_temp::<ImeSyncCommand>(ime_cmd_id()),
            Some(ImeSyncCommand::Open { .. })
        ) {
            d.insert_temp(ime_cmd_id(), ImeSyncCommand::SyncText(text.to_string()));
        }
    });
}

/// Converts a UTF-16 code-unit offset (from Android Java `String`) into a Rust `char` index.
pub fn utf16_to_char_idx(s: &str, utf16_offset: i32) -> usize {
    if utf16_offset <= 0 {
        return 0;
    }
    let target = utf16_offset as usize;
    let mut u16_acc = 0usize;
    for (char_idx, ch) in s.chars().enumerate() {
        if u16_acc >= target {
            return char_idx;
        }
        u16_acc += ch.len_utf16();
    }
    s.chars().count()
}

/// Consumes any pending Android `GameTextInput` state for a focused `TextEdit` BEFORE `.show(ui)`
/// so text & cursor update on the exact same frame with zero lag.
/// Returns `(ime_submitted, ime_dismissed)`.
pub fn apply_pending_android_ime_before_edit(
    ctx: &egui::Context,
    edit_id: Id,
    value: &mut String,
) -> (bool, bool) {
    if !ctx.memory(|m| m.has_focus(edit_id)) {
        return (false, false);
    }
    let ev = ctx.data_mut(|d| {
        let cur = d
            .get_temp::<ImeFrameEvents>(ime_events_id())
            .unwrap_or_default();
        d.insert_temp(ime_events_id(), ImeFrameEvents::default());
        cur
    });
    if let Some((new_text, sel_start, sel_end)) = ev.pending_text {
        *value = new_text;
        let c_start = utf16_to_char_idx(value, sel_start);
        let c_end = utf16_to_char_idx(value, sel_end);
        let mut te_state = egui::text_edit::TextEditState::load(ctx, edit_id).unwrap_or_default();
        te_state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(c_start),
            CCursor::new(c_end),
        )));
        te_state.store(ctx, edit_id);
    }
    (ev.submit_pressed, ev.dismissed)
}

/// Finishes Android IME synchronization AFTER `TextEdit::show(ui)`: handles focus gain,
/// re-tapping while keyboard is hidden, programmatic text changes, submit, and dismissal.
#[allow(clippy::too_many_arguments)]
pub fn finalize_android_ime_after_edit(
    ui: &Ui,
    edit: &Response,
    container_rect: Rect,
    clear_clicked: bool,
    value: &str,
    prev_value: &str,
    is_search: bool,
    ime_submitted: bool,
    ime_dismissed: bool,
) -> bool {
    let ctx = ui.ctx();
    let mut submitted = ime_submitted;
    if (edit.has_focus() || edit.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        submitted = true;
    }

    // Tapping anywhere inside the text field pill focuses it & ensures keyboard opens
    let tapped_container = !clear_clicked
        && ui.input(|i| {
            i.pointer.primary_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| container_rect.contains(p))
        });

    if tapped_container && !edit.has_focus() {
        edit.request_focus();
        queue_ime_open(ctx, value, is_search);
    } else if edit.gained_focus() {
        queue_ime_open(ctx, value, is_search);
    } else if edit.has_focus() {
        let ime_vis = ctx.data(|d| d.get_temp::<bool>(ime_visible_id()).unwrap_or(false));
        if (edit.clicked() || tapped_container) && !ime_vis {
            queue_ime_open(ctx, value, is_search);
        } else if value != prev_value {
            queue_ime_sync_text(ctx, value);
        }
    }

    if submitted {
        edit.surrender_focus();
    } else if ime_dismissed && edit.has_focus() && !tapped_container && !edit.gained_focus() {
        edit.surrender_focus();
    }
    submitted
}

pub fn m3e_text_field(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    leading_icon: Option<Icon>,
    theme: &BusicTheme,
) -> (Response, bool) {
    let avail_w = ui.available_width().max(120.0);
    let mut submitted = false;
    let edit_id = ui.make_persistent_id(("m3e_tf_edit", hint));
    let is_search = matches!(leading_icon, Some(Icon::Search));
    let was_focused = ui.ctx().memory(|m| m.has_focus(edit_id));
    let (ime_sub, ime_dis) = apply_pending_android_ime_before_edit(ui.ctx(), edit_id, value);
    let prev_val = value.clone();
    let mut clear_clicked = false;

    let frame_resp = egui::Frame::new()
        .fill(theme.surface_container_highest)
        .corner_radius(CornerRadius::same(23))
        .stroke(if was_focused {
            Stroke::new(1.6, theme.primary)
        } else {
            Stroke::NONE
        })
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            let inner_w = (avail_w - 28.0).max(80.0);
            ui.set_width(inner_w);
            ui.allocate_ui_with_layout(
                vec2(inner_w, 26.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.spacing_mut().interact_size.y = 24.0;
                    if let Some(ic) = leading_icon {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
                        paint_icon(
                            ui.painter(),
                            r.center(),
                            17.0,
                            ic,
                            if was_focused {
                                theme.primary
                            } else {
                                theme.on_surface_variant
                            },
                        );
                    }
                    let has_clear = !value.is_empty();
                    let reserve = if has_clear { 30.0 } else { 4.0 };
                    let edit_w = (ui.available_width() - reserve).max(60.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(value)
                            .id(edit_id)
                            .frame(egui::Frame::NONE)
                            .margin(Margin::ZERO)
                            .align(Align2::LEFT_CENTER)
                            .desired_width(edit_w)
                            .font(font_regular(14.5))
                            .text_color(theme.on_surface)
                            .hint_text(
                                RichText::new(hint)
                                    .size(14.5)
                                    .color(theme.on_surface_variant.gamma_multiply(0.75)),
                            ),
                    );
                    if has_clear {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (cr, cresp) =
                                ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            ui.painter().circle_filled(
                                cr.center(),
                                10.0,
                                theme.surface_container_low,
                            );
                            paint_icon(
                                ui.painter(),
                                cr.center(),
                                10.0,
                                Icon::Close,
                                theme.on_surface_variant,
                            );
                            if cresp.clicked() {
                                value.clear();
                                clear_clicked = true;
                                queue_ime_sync_text(ui.ctx(), "");
                            }
                        });
                    }
                    edit
                },
            )
            .inner
        });
    let edit = frame_resp.inner;
    if finalize_android_ime_after_edit(
        ui,
        &edit,
        frame_resp.response.rect,
        clear_clicked,
        value,
        &prev_val,
        is_search,
        ime_sub,
        ime_dis,
    ) {
        submitted = true;
    }
    (edit, submitted)
}

/// MD3E Tonal / Standard Icon Button with spring press scale feedback.
pub fn icon_button(
    ui: &mut Ui,
    size: f32,
    icon: Icon,
    icon_size: f32,
    bg: Color32,
    fg: Color32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let pressed = resp.is_pointer_button_down_on();
    let scale = animate_spring(
        ui.ctx(),
        resp.id.with("m3e_ib_sc"),
        if pressed { 0.90 } else { 1.0 },
        SpringSpec::FAST_SPATIAL,
    );
    let draw_r = (size * 0.5) * scale;
    let fill = if pressed {
        bg.gamma_multiply(0.90)
    } else if resp.hovered() {
        bg.gamma_multiply(0.96)
    } else {
        bg
    };
    if fill.a() > 0 {
        ui.painter().circle_filled(rect.center(), draw_r, fill);
    }
    paint_icon(ui.painter(), rect.center(), icon_size * scale, icon, fg);
    resp
}

/// MD3E Expressive Pill Button (`primary` when selected, `surface_container_high` when unselected).
pub fn pill_button(ui: &mut Ui, label: &str, selected: bool, theme: &BusicTheme) -> Response {
    let bg = if selected {
        theme.primary
    } else {
        theme.surface_container_high
    };
    let fg = if selected {
        theme.on_primary
    } else {
        theme.on_surface_variant
    };
    filled_pill_button(ui, label, None, bg, fg)
}

/// MD3E Filled / Tonal Pill Button with optional leading vector icon, medium typography & spring bounce.
pub fn filled_pill_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    bg: Color32,
    fg: Color32,
) -> Response {
    let font = font_medium(13.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let icon_pad = if icon.is_some() { 20.0 } else { 0.0 };
    let desired = vec2((galley.size().x + 32.0 + icon_pad).max(66.0), 39.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let pressed = resp.is_pointer_button_down_on();
    let scale = animate_spring(
        ui.ctx(),
        resp.id.with("m3e_pill_sc"),
        if pressed { 0.95 } else { 1.0 },
        SpringSpec::FAST_SPATIAL,
    );
    let draw_rect = Rect::from_center_size(rect.center(), rect.size() * scale);
    let radius = (draw_rect.height() * 0.5).round().clamp(8.0, 255.0) as u8;
    ui.painter()
        .rect_filled(draw_rect, CornerRadius::same(radius), bg);

    let total_content_w = galley.size().x + if icon.is_some() { 20.0 } else { 0.0 };
    let start_x = draw_rect.center().x - total_content_w * 0.5;
    if let Some(ic) = icon {
        paint_icon(
            ui.painter(),
            pos2(start_x + 7.0, draw_rect.center().y),
            15.0,
            ic,
            fg,
        );
        paint_medium_text(
            ui.painter(),
            pos2(start_x + 20.0, draw_rect.center().y),
            Align2::LEFT_CENTER,
            label,
            13.5,
            fg,
        );
    } else {
        paint_medium_text(
            ui.painter(),
            draw_rect.center(),
            Align2::CENTER_CENTER,
            label,
            13.5,
            fg,
        );
    }
    resp
}

/// Authentic Material 3 Expressive Connected Button Group.
pub fn connected_button_group<T: Copy + PartialEq>(
    ui: &mut Ui,
    id_salt: &str,
    items: &[(T, &str)],
    current: T,
    theme: &BusicTheme,
) -> Option<T> {
    if items.is_empty() {
        return None;
    }
    let mut selected_out = None;
    let avail_w = ui.available_width().max(120.0);
    let gap = 3.0;
    let h = 40.0;
    let n = items.len();
    let total_gap = gap * (n.saturating_sub(1)) as f32;

    let mut weights = Vec::with_capacity(n);
    let mut morphs = Vec::with_capacity(n);
    let mut weight_sum = 0.0f32;
    for (i, (val, _)) in items.iter().enumerate() {
        let is_sel = *val == current;
        let m = animate_spring(
            ui.ctx(),
            Id::unique((id_salt, "seg_m", i)),
            if is_sel { 1.0 } else { 0.0 },
            SpringSpec::FAST_SPATIAL,
        );
        let w = 1.0 + 0.14 * m.clamp(0.0, 1.2);
        morphs.push(m);
        weights.push(w);
        weight_sum += w;
    }

    let (group_rect, _) = ui.allocate_exact_size(vec2(avail_w, h), Sense::hover());
    let usable_w = (avail_w - total_gap).max(40.0);
    let mut cursor_x = group_rect.left();

    for (i, (val, label)) in items.iter().enumerate() {
        let seg_w = usable_w * (weights[i] / weight_sum);
        let seg_rect = Rect::from_min_size(pos2(cursor_x, group_rect.top()), vec2(seg_w, h));
        cursor_x += seg_w + gap;

        let resp = ui.interact(
            seg_rect,
            Id::unique((id_salt, "seg_btn", i)),
            Sense::click(),
        );
        if resp.clicked() {
            selected_out = Some(*val);
        }

        let m = morphs[i].clamp(0.0, 1.0);
        let bg = lerp_color(theme.surface_container_high, theme.primary_container, m);
        let fg = lerp_color(theme.on_surface_variant, theme.on_primary_container, m);
        let radius = connected_segment_radius(i, n, m, 20.0, 7.0);

        ui.painter().rect_filled(seg_rect, radius, bg);
        let font = font_medium(13.0);
        let clipped = truncate_to_width(ui.painter(), label, font, (seg_w - 12.0).max(20.0));
        if m > 0.5 {
            paint_bold_text(
                ui.painter(),
                seg_rect.center(),
                Align2::CENTER_CENTER,
                &clipped,
                13.0,
                fg,
            );
        } else {
            paint_medium_text(
                ui.painter(),
                seg_rect.center(),
                Align2::CENTER_CENTER,
                &clipped,
                13.0,
                fg,
            );
        }
    }

    selected_out
}

/// Material 3 Expressive Checked Switch (50x30 track, outline border when off, 22dp thumb with
/// embedded checkmark icon when on, animated via `SpringSpec::FAST_SPATIAL`).
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, theme: &BusicTheme) -> Response {
    let desired = vec2(50.0, 30.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }

    let t = animate_spring(
        ui.ctx(),
        resp.id.with("m3e_sw"),
        if *on { 1.0 } else { 0.0 },
        SpringSpec::FAST_SPATIAL,
    );
    let tc = t.clamp(0.0, 1.0);

    let track_bg = lerp_color(theme.surface_container_highest, theme.primary, tc);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(15), track_bg);

    if tc < 0.98 {
        let border_col = lerp_color(theme.outline, theme.primary, tc);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(15),
            Stroke::new(1.8 * (1.0 - tc * 0.5), border_col),
            egui::StrokeKind::Inside,
        );
    }

    let thumb_x = egui::lerp((rect.left() + 15.0)..=(rect.right() - 15.0), t);
    let thumb_r = egui::lerp(7.5f32..=11.0f32, tc);
    let thumb_col = lerp_color(theme.outline, theme.on_primary, tc);
    let thumb_center = pos2(thumb_x, rect.center().y);
    ui.painter().circle_filled(thumb_center, thumb_r, thumb_col);

    if tc > 0.35 {
        let alpha = ((tc - 0.35) / 0.65 * 255.0).round().clamp(0.0, 255.0) as u8;
        let check_col = Color32::from_rgba_unmultiplied(
            theme.primary.r(),
            theme.primary.g(),
            theme.primary.b(),
            alpha,
        );
        paint_icon(
            ui.painter(),
            thumb_center,
            11.5 * tc,
            Icon::Check,
            check_col,
        );
    }

    resp
}

/// Iconic Android 16 MD3E Morphing Play/Pause FAB:
/// Smoothly morphs from a wide expressive Squircle-Pill (`size * 1.12 x size`, `size * 0.31` radius)
/// while playing to a Full Circle (`size x size`, `size * 0.50` radius) while paused!
pub fn morphing_play_button(
    ui: &mut Ui,
    id_salt: &str,
    size: f32,
    is_playing: bool,
    bg: Color32,
    fg: Color32,
) -> Response {
    let max_w = size * 1.14;
    let (slot, resp) = ui.allocate_exact_size(vec2(max_w, size), Sense::click());
    let pressed = resp.is_pointer_button_down_on();
    let morph = animate_spring(
        ui.ctx(),
        Id::unique((id_salt, "m3e_morph")),
        if is_playing { 1.0 } else { 0.0 },
        SpringSpec::DEFAULT_SPATIAL,
    );
    let scale = animate_spring(
        ui.ctx(),
        Id::unique((id_salt, "m3e_press")),
        if pressed { 0.92 } else { 1.0 },
        SpringSpec::FAST_SPATIAL,
    );

    let mc = morph.clamp(0.0, 1.0);
    let w = egui::lerp(size..=(size * 1.12), mc) * scale;
    let h = size * scale;
    let draw_rect = Rect::from_center_size(slot.center(), vec2(w, h));
    let r_circle = h * 0.5;
    let r_squircle = h * 0.32;
    let r = egui::lerp(r_circle..=r_squircle, mc)
        .round()
        .clamp(4.0, 255.0) as u8;

    ui.painter()
        .rect_filled(draw_rect, CornerRadius::same(r), bg);
    paint_icon(
        ui.painter(),
        draw_rect.center(),
        size * 0.40 * scale,
        if is_playing { Icon::Pause } else { Icon::Play },
        fg,
    );
    resp
}

/// Paints rounded album/playlist artwork with true aspect-ratio-preserving center-crop UVs
/// so non-square images never stretch, plus a subtle specular inner rim.
#[allow(clippy::too_many_arguments)]
pub fn paint_artwork_rect(
    ui: &Ui,
    rect: Rect,
    radius: f32,
    art_uri: Option<&str>,
    track_uri: Option<&str>,
    file_path: Option<&str>,
    palette: ArtworkPalette,
    artwork: &mut ArtworkCache,
) {
    paint_artwork_rect_inner(
        ui, rect, radius, None, 1.0, art_uri, track_uri, file_path, palette, artwork,
    );
}

/// Same as `paint_artwork_rect`, with smooth, continuous horizontal scroll-linked parallax UV pan
/// (`parallax` in `-1.0..=1.0`, applying a constant subtle 4.5% overscan so crossing `0.0` never pops)
/// and GPU opacity fade (`alpha` in `0.0..=1.0`) for launch entrance choreography.
#[allow(clippy::too_many_arguments)]
pub fn paint_artwork_rect_parallax(
    ui: &Ui,
    rect: Rect,
    radius: f32,
    parallax: f32,
    alpha: f32,
    art_uri: Option<&str>,
    track_uri: Option<&str>,
    file_path: Option<&str>,
    palette: ArtworkPalette,
    artwork: &mut ArtworkCache,
) {
    paint_artwork_rect_inner(
        ui,
        rect,
        radius,
        Some(parallax.clamp(-1.0, 1.0)),
        alpha.clamp(0.0, 1.0),
        art_uri,
        track_uri,
        file_path,
        palette,
        artwork,
    );
}

fn center_crop_artwork_uv(tex: &TextureHandle, rect: Rect, zoom: f32) -> Rect {
    let [tw, th] = tex.resolution();
    let tex_aspect = (tw.max(1) as f32) / (th.max(1) as f32);
    let dst_aspect = (rect.width().max(1.0)) / (rect.height().max(1.0));
    let mut uv = if (tex_aspect - dst_aspect).abs() < 0.005 {
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
    } else if tex_aspect > dst_aspect {
        let keep = dst_aspect / tex_aspect;
        let margin = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(margin, 0.0), pos2(1.0 - margin, 1.0))
    } else {
        let keep = tex_aspect / dst_aspect;
        let margin = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(0.0, margin), pos2(1.0, 1.0 - margin))
    };
    let z = zoom.max(1.0);
    if z > 1.0005 {
        let keep = 1.0 / z;
        uv = Rect::from_center_size(uv.center(), uv.size() * keep);
    }
    uv
}

fn paint_fallback_artwork_card(
    painter: &egui::Painter,
    rect: Rect,
    r_u8: u8,
    alpha: f32,
    palette: ArtworkPalette,
    show_icon: bool,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.005 {
        return;
    }
    let c0 = color32_from_rgb(palette.start).gamma_multiply(a);
    let c1 = color32_from_rgb(palette.end);
    painter.rect_filled(rect, CornerRadius::same(r_u8), c0);
    let lower = Rect::from_min_max(pos2(rect.left(), rect.center().y), rect.right_bottom());
    painter.rect_filled(
        lower,
        CornerRadius {
            nw: 0,
            ne: 0,
            sw: r_u8,
            se: r_u8,
        },
        Color32::from_rgba_unmultiplied(c1.r(), c1.g(), c1.b(), (175.0 * a).round() as u8),
    );
    if show_icon {
        paint_icon(
            painter,
            rect.center(),
            (rect.width() * 0.42).clamp(14.0, 48.0),
            Icon::MusicNote,
            Color32::from_rgba_unmultiplied(255, 255, 255, (225.0 * a).round() as u8),
        );
    }
}

/// Paints an optical blur cross-dissolve between `from_track` and `to_track` inside a single
/// rounded artwork card using each track's cached sharp & pre-blurred GPU textures.
/// Returns `(from_has_art, to_has_art)`.
#[allow(clippy::too_many_arguments)]
pub fn paint_dissolving_artwork(
    ui: &Ui,
    rect: Rect,
    radius: f32,
    alpha: f32,
    from_track: &AudioTrack,
    to_track: &AudioTrack,
    weights: DissolveWeights,
    show_fallback_icon: bool,
    artwork: &mut ArtworkCache,
) -> (bool, bool) {
    let from_art = artwork
        .get_or_load(
            from_track.album_art_uri.as_deref(),
            Some(from_track.uri.as_str()),
            from_track.file_path.as_deref(),
            ui.ctx(),
        )
        .map(|c| (c.texture.clone(), c.blurred_texture.clone(), c.accent_rgb));
    let to_art = artwork
        .get_or_load(
            to_track.album_art_uri.as_deref(),
            Some(to_track.uri.as_str()),
            to_track.file_path.as_deref(),
            ui.ctx(),
        )
        .map(|c| (c.texture.clone(), c.blurred_texture.clone(), c.accent_rgb));
    let has_pair = (from_art.is_some(), to_art.is_some());

    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return has_pair;
    }

    let painter = ui.painter();
    let r_u8 = radius.round().clamp(0.0, 255.0) as u8;
    let cr = CornerRadius::same(r_u8);

    // Solid color backing prevents any hollow dip at the dissolve midpoint
    let from_bg = from_art
        .as_ref()
        .map(|(_, _, rgb)| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or_else(|| color32_from_rgb(from_track.palette().start));
    let to_bg = to_art
        .as_ref()
        .map(|(_, _, rgb)| Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
        .unwrap_or_else(|| color32_from_rgb(to_track.palette().start));
    painter.rect_filled(
        rect,
        cr,
        lerp_color(from_bg, to_bg, smoothstep(0.10, 0.90, weights.progress)).gamma_multiply(a),
    );

    let paint_tex = |tex: &TextureHandle, opacity: f32, zoom: f32| {
        let op = (opacity * a).clamp(0.0, 1.0);
        if op <= 0.005 {
            return;
        }
        let uv = center_crop_artwork_uv(tex, rect, zoom);
        let tint = if op >= 0.995 {
            Color32::WHITE
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, (op * 255.0).round() as u8)
        };
        painter.add(Shape::Rect(
            egui::epaint::RectShape::filled(rect, cr, tint).with_texture(tex.id(), uv),
        ));
    };

    if let Some((sharp, blur, _)) = &from_art {
        paint_tex(blur, weights.out_blur, weights.out_zoom);
        paint_tex(sharp, weights.out_sharp, weights.out_zoom);
    } else {
        paint_fallback_artwork_card(
            painter,
            rect,
            r_u8,
            weights.out_blur * a,
            from_track.palette(),
            show_fallback_icon,
        );
    }

    if let Some((sharp, blur, _)) = &to_art {
        paint_tex(blur, weights.in_blur, weights.in_zoom);
        paint_tex(sharp, weights.in_sharp, weights.in_zoom);
    } else {
        paint_fallback_artwork_card(
            painter,
            rect,
            r_u8,
            weights.in_blur * a,
            to_track.palette(),
            show_fallback_icon,
        );
    }

    if radius > 0.0 {
        painter.rect_stroke(
            rect,
            cr,
            Stroke::new(
                0.8,
                Color32::from_rgba_unmultiplied(255, 255, 255, (26.0 * a).round() as u8),
            ),
            egui::StrokeKind::Inside,
        );
    }

    has_pair
}

#[allow(clippy::too_many_arguments)]
fn paint_artwork_rect_inner(
    ui: &Ui,
    rect: Rect,
    radius: f32,
    parallax: Option<f32>,
    alpha: f32,
    art_uri: Option<&str>,
    track_uri: Option<&str>,
    file_path: Option<&str>,
    palette: ArtworkPalette,
    artwork: &mut ArtworkCache,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return;
    }
    let painter = ui.painter();
    let r_u8 = radius.round().clamp(0.0, 255.0) as u8;
    if let Some(cached) = artwork.get_or_load(art_uri, track_uri, file_path, ui.ctx()) {
        // Aspect-preserving center-crop UV calculation with continuous parallax overscan
        let mut uv = center_crop_artwork_uv(&cached.texture, rect, 1.0);

        if let Some(p) = parallax {
            let zoom_x = uv.width() * 0.045;
            let zoom_y = uv.height() * 0.045;
            let shift_x = p * zoom_x * 0.85;
            uv = Rect::from_min_max(
                pos2(uv.left() + zoom_x + shift_x, uv.top() + zoom_y),
                pos2(uv.right() - zoom_x + shift_x, uv.bottom() - zoom_y),
            );
        }

        let tint = if a >= 0.995 {
            Color32::WHITE
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, (a * 255.0).round() as u8)
        };
        painter.add(Shape::Rect(
            egui::epaint::RectShape::filled(rect, CornerRadius::same(r_u8), tint)
                .with_texture(cached.texture.id(), uv),
        ));
        if radius > 0.0 {
            painter.rect_stroke(
                rect,
                CornerRadius::same(r_u8),
                Stroke::new(
                    0.8,
                    Color32::from_rgba_unmultiplied(255, 255, 255, (26.0 * a).round() as u8),
                ),
                egui::StrokeKind::Inside,
            );
        }
        return;
    }

    // Vibrant MD3E fallback gradient card with solid music emblem
    paint_fallback_artwork_card(painter, rect, r_u8, a, palette, true);
}

pub fn top_bar(
    ui: &mut Ui,
    title: &str,
    theme: &BusicTheme,
    show_back: bool,
    trailing: impl FnOnce(&mut Ui),
) -> bool {
    let mut back_clicked = false;
    ui.horizontal(|ui| {
        ui.set_min_height(48.0);
        if show_back {
            if icon_button(
                ui,
                40.0,
                Icon::Back,
                18.0,
                theme.surface_container_high,
                theme.on_surface,
            )
            .clicked()
            {
                back_clicked = true;
            }
            ui.add_space(8.0);
        }
        bold_label(ui, title, 22.0, theme.on_surface);
        ui.with_layout(Layout::right_to_left(Align::Center), trailing);
    });
    back_clicked
}

pub fn section_header(
    ui: &mut Ui,
    title: &str,
    action_label: Option<&str>,
    theme: &BusicTheme,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        bold_label(ui, title, 19.5, theme.on_surface);
        if let Some(lbl) = action_label {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let font = font_medium(12.2);
                let galley = ui.painter().layout_no_wrap(
                    lbl.to_string(),
                    font,
                    theme.on_secondary_container,
                );
                let sz = vec2((galley.size().x + 30.0).max(60.0), 29.0);
                let (slot, resp) = ui.allocate_exact_size(sz, Sense::click());
                let sc = animate_spring(
                    ui.ctx(),
                    resp.id.with("sec_act_sc"),
                    if resp.is_pointer_button_down_on() {
                        0.93
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                let r = Rect::from_center_size(slot.center(), slot.size() * sc);
                ui.painter()
                    .rect_filled(r, CornerRadius::same(15), theme.secondary_container);
                paint_medium_text(
                    ui.painter(),
                    pos2(r.center().x - 4.5, r.center().y),
                    Align2::CENTER_CENTER,
                    lbl,
                    12.2,
                    theme.on_secondary_container,
                );
                paint_icon(
                    ui.painter(),
                    pos2(r.right() - 12.0, r.center().y),
                    11.0,
                    Icon::ChevronRight,
                    theme.on_secondary_container.gamma_multiply(0.75),
                );
                if resp.clicked() {
                    clicked = true;
                }
            });
        }
    });
    clicked
}

/// MD3E Settings / Section Sub-label in bold `primary` color.
pub fn group_label(ui: &mut Ui, label: &str, theme: &BusicTheme) {
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        bold_label(ui, label, 13.0, theme.primary);
    });
}

pub enum TrackRowAction {
    None,
    Play,
    More,
}

/// Android 16 / MD3E Segmented Track Row with true bold title, center-cropped rounded cover,
/// live 3-bar equalizer overlay, and subtle press feedback.
#[allow(clippy::too_many_arguments)]
pub fn track_row_segmented(
    ui: &mut Ui,
    track: &AudioTrack,
    index: usize,
    len: usize,
    is_current: bool,
    is_playing: bool,
    theme: &BusicTheme,
    artwork: &mut ArtworkCache,
) -> TrackRowAction {
    let mut action = TrackRowAction::None;
    let avail_w = ui.available_width();
    let row_h = 68.0;

    let (raw_rect, row_resp) = ui.allocate_exact_size(vec2(avail_w, row_h), Sense::click());
    if row_resp.clicked() {
        action = TrackRowAction::Play;
    }
    let press_scale = animate_spring(
        ui.ctx(),
        ui.make_persistent_id(("trk_row_sc", &track.id, index)),
        if row_resp.is_pointer_button_down_on() {
            0.978
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let row_rect = Rect::from_center_size(
        raw_rect.center(),
        vec2(
            raw_rect.width() * press_scale,
            raw_rect.height() * (0.5 + 0.5 * press_scale),
        ),
    );

    let bg = if is_current {
        theme.secondary_container
    } else if row_resp.is_pointer_button_down_on() {
        theme.surface_container_high
    } else if row_resp.hovered() {
        theme.surface_container
    } else {
        theme.surface_container_low
    };
    let radius = if is_current {
        CornerRadius::same(20)
    } else {
        segmented_item_radius(index, len, 22, 6)
    };
    ui.painter().rect_filled(row_rect, radius, bg);

    // Cover artwork (48x48, 14dp expressive rounded square)
    let cover_size = 48.0;
    let cover_rect = Rect::from_min_size(
        pos2(
            row_rect.left() + 10.0,
            row_rect.center().y - cover_size * 0.5,
        ),
        vec2(cover_size, cover_size),
    );
    paint_artwork_rect(
        ui,
        cover_rect,
        14.0,
        track.album_art_uri.as_deref(),
        Some(track.uri.as_str()),
        track.file_path.as_deref(),
        track.palette(),
        artwork,
    );

    if is_current {
        ui.painter().rect_filled(
            cover_rect,
            CornerRadius::same(14),
            Color32::from_rgba_unmultiplied(0, 0, 0, 102),
        );
        let t = ui.ctx().input(|i| i.time);
        paint_equalizer_bars(ui.painter(), cover_rect, t, is_playing, Color32::WHITE);
    }

    // Trailing "more" button
    let more_rect = Rect::from_center_size(
        pos2(row_rect.right() - 22.0, row_rect.center().y),
        vec2(36.0, 36.0),
    );
    let more_resp = ui.interact(
        more_rect,
        ui.make_persistent_id(("trk_more", &track.id, index)),
        Sense::click(),
    );
    if more_resp.clicked() {
        action = TrackRowAction::More;
    }
    let primary_fg = if is_current {
        theme.on_secondary_container
    } else {
        theme.on_surface
    };
    let secondary_fg = if is_current {
        theme.on_secondary_container.gamma_multiply(0.78)
    } else {
        theme.on_surface_variant
    };
    paint_icon(
        ui.painter(),
        more_rect.center(),
        16.0,
        Icon::MoreDots,
        secondary_fg,
    );

    // Duration label
    let dur_str = if track.duration_ms > 0 {
        format_duration_ms(track.duration_ms)
    } else {
        String::new()
    };
    let dur_w = if dur_str.is_empty() {
        0.0
    } else {
        let g = ui
            .painter()
            .layout_no_wrap(dur_str.clone(), font_regular(11.5), secondary_fg);
        let w = g.size().x;
        ui.painter().galley(
            pos2(
                more_rect.left() - w - 4.0,
                row_rect.center().y - g.size().y * 0.5,
            ),
            g,
            secondary_fg,
        );
        w + 10.0
    };

    // Bold title & subtitle with tonal format chip
    let text_left = cover_rect.right() + 12.0;
    let text_right = more_rect.left() - dur_w - 6.0;
    let text_w = (text_right - text_left).max(40.0);

    let title_str = truncate_to_width(ui.painter(), &track.title, font_bold(15.0), text_w);
    if is_current {
        paint_bold_text(
            ui.painter(),
            pos2(text_left, row_rect.center().y - 10.5),
            Align2::LEFT_CENTER,
            &title_str,
            15.0,
            primary_fg,
        );
    } else {
        paint_medium_text(
            ui.painter(),
            pos2(text_left, row_rect.center().y - 10.5),
            Align2::LEFT_CENTER,
            &title_str,
            15.0,
            primary_fg,
        );
    }

    let mut sub_x = text_left;
    if let Some(badge) = track.source.online_badge() {
        let bg_chip = if is_current {
            theme.primary
        } else {
            theme.surface_container_highest
        };
        let fg_chip = if is_current {
            theme.on_primary
        } else {
            theme.on_surface_variant
        };
        let bg_galley = ui
            .painter()
            .layout_no_wrap(badge.to_string(), font_bold(9.8), fg_chip);
        let cw = bg_galley.size().x + 10.0;
        let chip_rect = Rect::from_min_size(pos2(sub_x, row_rect.center().y + 3.0), vec2(cw, 16.0));
        ui.painter()
            .rect_filled(chip_rect, CornerRadius::same(6), bg_chip);
        ui.painter().galley(
            pos2(
                chip_rect.center().x - bg_galley.size().x * 0.5,
                chip_rect.center().y - bg_galley.size().y * 0.5,
            ),
            bg_galley,
            fg_chip,
        );
        sub_x += cw + 6.0;
    }

    let sub = format!("{} · {}", track.artist, track.album);
    let sub_w = (text_right - sub_x).max(30.0);
    let sub_str = truncate_to_width(ui.painter(), &sub, font_regular(12.2), sub_w);
    ui.painter().text(
        pos2(sub_x, row_rect.center().y + 11.0),
        Align2::LEFT_CENTER,
        sub_str,
        font_regular(12.2),
        secondary_fg,
    );

    action
}

pub fn track_row(
    ui: &mut Ui,
    track: &AudioTrack,
    is_current: bool,
    is_playing: bool,
    theme: &BusicTheme,
    artwork: &mut ArtworkCache,
) -> TrackRowAction {
    track_row_segmented(ui, track, 0, 1, is_current, is_playing, theme, artwork)
}

pub fn render_segmented_tracks(
    ui: &mut Ui,
    tracks: &[AudioTrack],
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let cur_id = state.playback.current_track.as_ref().map(|t| t.id.clone());
    let is_playing = state.playback.is_playing;
    let total = tracks.len();
    ui.spacing_mut().item_spacing.y = 3.0;
    for (idx, track) in tracks.iter().enumerate() {
        let is_cur = cur_id.as_deref() == Some(track.id.as_str());
        match track_row_segmented(
            ui,
            track,
            idx,
            total,
            is_cur,
            is_playing,
            theme,
            &mut state.artwork,
        ) {
            TrackRowAction::Play => {
                state.play_track(track.clone(), tracks.to_vec());
            }
            TrackRowAction::More => {
                state.track_action_target = Some(track.clone());
            }
            TrackRowAction::None => {}
        }
    }
}

/// Shared-element resting geometry of the floating Mini-Player card, used to drive
/// pixel-exact seamless expand/collapse container transforms into/from Now Playing.
#[derive(Debug, Clone, Copy)]
pub struct MiniPlayerAnchor {
    pub dock_rect: Rect,
    pub mini_rect: Rect,
    pub mini_radius: f32,
    pub cover_rect: Rect,
    pub cover_radius: f32,
    pub play_rect: Rect,
    pub next_rect: Rect,
    pub mini_bg: Color32,
    pub has_nav_strip: bool,
}

fn mini_anchor_id() -> Id {
    Id::unique("m3e_mini_player_anchor")
}

#[inline]
pub fn mini_player_surface_color(theme: &BusicTheme) -> Color32 {
    if theme.dark {
        lerp_color(
            theme.surface_container_highest,
            theme.primary_container,
            0.28,
        )
    } else {
        lerp_color(theme.surface_container_high, theme.primary_container, 0.34)
    }
}

/// Computes the deterministic resting Mini-Player anchor geometry for the current screen,
/// or returns the exact latest anchor recorded by `floating_bottom_dock`.
pub fn resolve_mini_player_anchor(
    ctx: &egui::Context,
    screen: Rect,
    bottom_inset: f32,
    show_nav: bool,
    theme: &BusicTheme,
) -> MiniPlayerAnchor {
    if let Some((saved_screen, anchor)) =
        ctx.data(|d| d.get_temp::<(Rect, MiniPlayerAnchor)>(mini_anchor_id()))
    {
        if (saved_screen.width() - screen.width()).abs() < 2.0
            && (saved_screen.height() - screen.height()).abs() < 2.0
            && anchor.has_nav_strip == show_nav
        {
            return anchor;
        }
    }
    let nav_t = if show_nav { 1.0f32 } else { 0.0f32 };
    let pad_x = 12.0;
    let dock_w = (screen.width() - pad_x * 2.0).clamp(220.0, 520.0);
    let outer_pad = 6.0 * nav_t;
    let mini_h = 70.0;
    let nav_h = 44.0 * nav_t;
    let gap_h = 5.0 * nav_t;
    let dock_h = outer_pad * 2.0 + mini_h + gap_h + nav_h;
    let bottom_y = screen.bottom() - bottom_inset - 10.0;
    let dock_left = screen.center().x - dock_w * 0.5;
    let dock_rect = Rect::from_min_size(pos2(dock_left, bottom_y - dock_h), vec2(dock_w, dock_h));
    let inner_w = (dock_w - outer_pad * 2.0).max(40.0);
    let mini_rect = Rect::from_min_size(
        pos2(dock_rect.left() + outer_pad, dock_rect.top() + outer_pad),
        vec2(inner_w, mini_h),
    );
    let y_mid = mini_rect.top() + (mini_h - 16.0) * 0.5;
    MiniPlayerAnchor {
        dock_rect,
        mini_rect,
        mini_radius: egui::lerp(24.0f32..=22.0f32, nav_t),
        cover_rect: Rect::from_center_size(pos2(mini_rect.left() + 30.0, y_mid), vec2(40.0, 40.0)),
        cover_radius: 12.0,
        play_rect: Rect::from_center_size(pos2(mini_rect.right() - 59.0, y_mid), vec2(36.0, 36.0)),
        next_rect: Rect::from_center_size(pos2(mini_rect.right() - 22.0, y_mid), vec2(32.0, 36.0)),
        mini_bg: mini_player_surface_color(theme),
        has_nav_strip: show_nav,
    }
}

/// Material 3 Expressive Unified Sculpted Bottom Dock (Scheme B):
/// - On Root (`Home` / `Mine`): single sculpted borderless container uniting the full-width
///   `primary_container` mini-player deck above and the horizontal `[ Home | Mine ]` nav strip below.
/// - On Sub-pages (`route_stack.len() > 1`): smoothly collapses the bottom navigation strip and
///   melts the outer bezel into a pure solo floating mini-player card.
/// - Synchronizes seamlessly with Now Playing expand/collapse (`np_open_t`): hands off the upper
///   Mini-Player card to the shared-element container transform while gently sliding the bottom
///   navigation cradle away and bringing it right back on collapse.
pub fn floating_bottom_dock(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
    hide_all: bool,
    np_open_t: f32,
) {
    const DOCK_MORPH: SpringSpec = SpringSpec {
        stiffness: 340.0,
        damping_ratio: 0.90,
    };

    let has_track = state.playback.current_track.is_some();
    let show_nav = state.route_stack.len() == 1;
    let should_show_dock = !hide_all && (has_track || show_nav);
    let np_t = np_open_t.clamp(0.0, 1.0);
    let np_taking_mini = has_track && np_t > 0.004;

    let dock_vis = animate_spring(
        ctx,
        Id::unique("m3e_dock_visible"),
        if should_show_dock { 1.0 } else { 0.0 },
        SpringSpec::EFFECTS,
    )
    .clamp(0.0, 1.0);

    // Freeze nav morph target while entire dock is sliding out (e.g., entering Search)
    // so the dock glides away as one solid piece instead of collapsing mid-fade.
    let nav_tgt_id = Id::unique("m3e_dock_nav_tgt");
    let prev_nav_target = ctx.data(|d| d.get_temp::<f32>(nav_tgt_id).unwrap_or(1.0));
    let nav_target = if hide_all {
        prev_nav_target
    } else if show_nav {
        1.0
    } else {
        0.0
    };
    ctx.data_mut(|d| d.insert_temp(nav_tgt_id, nav_target));
    let nav_t = animate_spring(ctx, Id::unique("m3e_dock_nav_open"), nav_target, DOCK_MORPH)
        .clamp(0.0, 1.0);

    let mini_t = animate_spring(
        ctx,
        Id::unique("m3e_dock_mini_open"),
        if has_track { 1.0 } else { 0.0 },
        DOCK_MORPH,
    )
    .clamp(0.0, 1.0);

    if dock_vis <= 0.015 {
        return;
    }

    let screen = ctx.content_rect();
    let pad_x = 12.0;
    let full_w = (screen.width() - pad_x * 2.0).clamp(220.0, 520.0);
    let nav_only_w = full_w.min(236.0);
    let dock_w = egui::lerp(nav_only_w..=full_w, mini_t);

    // Smooth concentric bezel morph:
    // - Home/Mine (`nav_t = 1`): 6dp sculpted outer shell (`outer_r = 28`, nested `mini_r = 22`)
    // - Sub-page (`nav_t = 0`): 0dp bezel (`outer_r = 24`, `mini_r = 24`) -> pure solo mini-player!
    // - Nav-only (`mini_t = 0, nav_t = 1`): 6dp centered pill (`outer_r = 28`, height `56dp`)
    let outer_pad = 6.0 * nav_t;
    let mini_h_full = 70.0;
    let nav_h_full = 44.0;
    let gap_full = 5.0;

    let mini_h = mini_h_full * mini_t;
    let nav_h = nav_h_full * nav_t;
    let gap_h = gap_full * (mini_t * nav_t);
    let dock_h = (outer_pad * 2.0 + mini_h + gap_h + nav_h).max(12.0);

    let hide_slide_y = (1.0 - dock_vis) * 24.0;
    let rest_bottom_y = screen.bottom() - state.insets.bottom - 10.0 + hide_slide_y;
    let dock_left = screen.center().x - dock_w * 0.5;
    let rest_dock_rect = Rect::from_min_size(
        pos2(dock_left, rest_bottom_y - dock_h),
        vec2(dock_w, dock_h),
    );

    let outer_r = egui::lerp(24.0f32..=28.0f32, nav_t);
    let mini_r = egui::lerp(24.0f32..=22.0f32, nav_t);
    let mini_base_bg = mini_player_surface_color(theme);

    // Record exact resting Mini-Player anchor before any Now Playing liftoff shift
    if has_track && mini_t > 0.5 && !hide_all {
        let rest_inner_left = rest_dock_rect.left() + outer_pad;
        let rest_inner_w = (dock_w - outer_pad * 2.0).max(40.0);
        let rest_mini_rect = Rect::from_min_size(
            pos2(rest_inner_left, rest_dock_rect.top() + outer_pad),
            vec2(rest_inner_w, mini_h),
        );
        let rest_y_mid = rest_mini_rect.top() + (mini_h - 16.0).max(20.0) * 0.5;
        let anchor = MiniPlayerAnchor {
            dock_rect: rest_dock_rect,
            mini_rect: rest_mini_rect,
            mini_radius: mini_r,
            cover_rect: Rect::from_center_size(
                pos2(rest_mini_rect.left() + 30.0, rest_y_mid),
                vec2(40.0, 40.0),
            ),
            cover_radius: 12.0,
            play_rect: Rect::from_center_size(
                pos2(rest_mini_rect.right() - 59.0, rest_y_mid),
                vec2(36.0, 36.0),
            ),
            next_rect: Rect::from_center_size(
                pos2(rest_mini_rect.right() - 22.0, rest_y_mid),
                vec2(32.0, 36.0),
            ),
            mini_bg: mini_base_bg,
            has_nav_strip: show_nav,
        };
        ctx.data_mut(|d| d.insert_temp(mini_anchor_id(), (screen, anchor)));
    }

    // Smoothly glide and fade the remaining dock cradle / bottom navigation strip out of the way
    // as Now Playing lifts off, and slide it cleanly back underneath on collapse.
    let cradle_vis = if np_taking_mini {
        if nav_t <= 0.02 {
            // Solo mini-player on sub-pages: completely handed off to the flying Now Playing container
            return;
        }
        1.0 - smoothstep(0.0, 0.36, np_t)
    } else {
        1.0
    };
    if cradle_vis <= 0.01 {
        return;
    }

    let cradle_slide_y = if np_taking_mini {
        (1.0 - cradle_vis) * 22.0
    } else {
        0.0
    };
    let eff_vis = dock_vis * cradle_vis;
    let bottom_y = rest_bottom_y + cradle_slide_y;
    let dock_rect = rest_dock_rect.translate(vec2(0.0, cradle_slide_y));

    // 1. Dynamic subtle surface scrim behind the floating dock
    let scrim_rect = Rect::from_min_max(
        pos2(screen.left(), bottom_y - dock_h - 30.0),
        screen.right_bottom(),
    );
    egui::Area::new(Id::unique("busic_dock_scrim"))
        .order(Order::Middle)
        .fixed_pos(scrim_rect.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.set_min_size(scrim_rect.size());
            paint_bottom_scrim(
                ui.painter(),
                scrim_rect,
                theme.surface.gamma_multiply(eff_vis),
            );
        });

    egui::Area::new(Id::unique("busic_floating_dock"))
        .order(Order::Middle)
        .fixed_pos(dock_rect.min)
        .show(ctx, |ui| {
            ui.set_min_size(dock_rect.size());
            ui.set_max_size(dock_rect.size());

            // Unified elevation shadow
            let shadow_col = if theme.dark {
                Color32::BLACK
            } else {
                lerp_color(theme.primary, Color32::BLACK, nav_t * 0.65)
            };
            paint_elevation_shadow(
                ui.painter(),
                dock_rect,
                outer_r,
                0.95 * eff_vis,
                shadow_col,
                theme.dark,
            );

            // Outer sculpted container fill
            let nav_shell_bg = if theme.dark {
                theme.surface_container_high
            } else {
                theme.surface_container_lowest
            };
            let shell_mix = if mini_t > 0.01 { nav_t.sqrt() } else { 1.0 };
            let outer_bg =
                lerp_color(mini_base_bg, nav_shell_bg, shell_mix).gamma_multiply(eff_vis);
            ui.painter().rect_filled(
                dock_rect,
                CornerRadius::same(outer_r.round() as u8),
                outer_bg,
            );

            let inner_left = dock_rect.left() + outer_pad;
            let inner_right = dock_rect.right() - outer_pad;
            let inner_w = (inner_right - inner_left).max(40.0);

            // ===== Upper Integrated Mini-Player Deck (handed off to Now Playing when `np_taking_mini`) =====
            if !np_taking_mini
                && mini_t > 0.02
                && let Some(track) = state.playback.current_track.clone()
            {
                let mini_alpha = smoothstep(0.12, 0.92, mini_t) * dock_vis;
                let mini_rect = Rect::from_min_size(
                    pos2(inner_left, dock_rect.top() + outer_pad),
                    vec2(inner_w, mini_h),
                );
                let mini_r_u8 = mini_r.round() as u8;

                // Resolve live playback & direct mini-waveform scrub state BEFORE painting wash
                let dur_ms = state.playback.duration_ms.max(track.duration_ms).max(0);
                let scrub_id = Id::unique("m3e_mini_scrub_ms");
                let scrub_hit_rect = Rect::from_min_max(
                    pos2(
                        mini_rect.left() + 12.0,
                        (mini_rect.bottom() - 18.0).max(mini_rect.top()),
                    ),
                    pos2(mini_rect.right() - 12.0, mini_rect.bottom()),
                );
                let scrub_resp = ui.interact(
                    scrub_hit_rect,
                    Id::unique("dock_mini_waveform_scrub"),
                    if dock_vis > 0.7 && mini_h > 44.0 && dur_ms > 0 {
                        Sense::click_and_drag()
                    } else {
                        Sense::hover()
                    },
                );
                let mut active_scrub_ms =
                    ctx.data(|d| d.get_temp::<Option<i64>>(scrub_id).flatten());
                if (scrub_resp.dragged() || scrub_resp.clicked()) && dur_ms > 0 {
                    if let Some(p) = scrub_resp.interact_pointer_pos() {
                        let pad = 6.0;
                        let span = (scrub_hit_rect.width() - pad * 2.0).max(1.0);
                        let frac = ((p.x - (scrub_hit_rect.left() + pad)) / span).clamp(0.0, 1.0);
                        let target_ms = (frac * dur_ms as f32).round() as i64;
                        if scrub_resp.clicked() {
                            active_scrub_ms = None;
                            state.engine.seek_to(target_ms);
                        } else {
                            active_scrub_ms = Some(target_ms);
                        }
                    }
                }
                if scrub_resp.drag_stopped() {
                    if let Some(target_ms) = active_scrub_ms.take() {
                        state.engine.seek_to(target_ms);
                    }
                }
                ctx.data_mut(|d| d.insert_temp(scrub_id, active_scrub_ms));

                let display_pos_ms = active_scrub_ms.unwrap_or(state.playback.position_ms).max(0);
                let prog = if dur_ms > 0 {
                    (display_pos_ms as f32 / dur_ms as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };

                // Continuous motion phase & smooth play/pause + scrub springs
                let wave_phase = advance_phase(
                    ctx,
                    Id::unique("m3e_mini_wave_phase"),
                    if state.playback.is_playing { 3.8 } else { 0.0 },
                );
                let play_energy = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_play_energy"),
                    if state.playback.is_playing { 1.0 } else { 0.0 },
                    SpringSpec::EFFECTS,
                )
                .clamp(0.0, 1.0);
                let scrub_expand = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_scrub_exp"),
                    if active_scrub_ms.is_some() || scrub_resp.is_pointer_button_down_on() {
                        1.0
                    } else {
                        0.0
                    },
                    SpringSpec::FAST_SPATIAL,
                )
                .clamp(0.0, 1.0);

                // Layer 1: Airy base surface + Creative Living Liquid Wave Tonal Wash
                ui.painter().rect_filled(
                    mini_rect,
                    CornerRadius::same(mini_r_u8),
                    mini_base_bg.gamma_multiply(dock_vis),
                );
                paint_rounded_progress_wash(
                    ui.painter(),
                    mini_rect,
                    mini_r,
                    prog,
                    wave_phase,
                    4.5 * play_energy + 2.5 * scrub_expand,
                    theme.primary_container.gamma_multiply(dock_vis),
                );

                // Controls pinned on the right edge (vertical center of upper 52dp content row)
                let y_mid = mini_rect.top() + (mini_h - 16.0).max(20.0) * 0.5;
                let next_rect =
                    Rect::from_center_size(pos2(mini_rect.right() - 22.0, y_mid), vec2(32.0, 36.0));
                let play_rect =
                    Rect::from_center_size(pos2(mini_rect.right() - 59.0, y_mid), vec2(36.0, 36.0));
                let open_rect = Rect::from_min_max(
                    mini_rect.min,
                    pos2(
                        (play_rect.left() - 6.0).max(mini_rect.left() + 40.0),
                        (mini_rect.bottom() - 18.0).max(mini_rect.top() + 20.0),
                    ),
                );

                // Horizontal swipe-to-skip & upward swipe-to-expand gestures on the upper cover + title region
                let swipe_id = Id::unique("m3e_mini_swipe_dx");
                let swipe_y_id = Id::unique("m3e_mini_swipe_dy");
                let open_resp = ui.interact(
                    open_rect,
                    Id::unique("dock_open_np"),
                    if dock_vis > 0.7 {
                        Sense::click_and_drag()
                    } else {
                        Sense::hover()
                    },
                );
                let mut raw_drag = ctx.data(|d| d.get_temp::<f32>(swipe_id).unwrap_or(0.0));
                let mut raw_drag_y = ctx.data(|d| d.get_temp::<f32>(swipe_y_id).unwrap_or(0.0));
                if open_resp.dragged() {
                    let delta = open_resp.drag_delta();
                    if raw_drag_y <= -6.0
                        || (raw_drag.abs() < 6.0
                            && delta.y < 0.0
                            && delta.y.abs() > delta.x.abs() * 1.1)
                    {
                        raw_drag_y = (raw_drag_y + delta.y).clamp(-80.0, 0.0);
                        if raw_drag_y <= -24.0 {
                            state.show_now_playing = true;
                            raw_drag = 0.0;
                            raw_drag_y = 0.0;
                        }
                    } else if delta.x.abs() >= delta.y.abs() * 0.8 {
                        raw_drag = (raw_drag + delta.x).clamp(-96.0, 96.0);
                    }
                    ctx.data_mut(|d| {
                        d.insert_temp(swipe_id, raw_drag);
                        d.insert_temp(swipe_y_id, raw_drag_y);
                    });
                } else if open_resp.drag_stopped() {
                    if raw_drag_y <= -16.0 {
                        state.show_now_playing = true;
                    } else if raw_drag <= -42.0 {
                        state.engine.skip_next();
                    } else if raw_drag >= 42.0 {
                        state.engine.skip_previous();
                    }
                    raw_drag = 0.0;
                    ctx.data_mut(|d| {
                        d.insert_temp(swipe_id, 0.0f32);
                        d.insert_temp(swipe_y_id, 0.0f32);
                    });
                } else if raw_drag != 0.0 || raw_drag_y != 0.0 {
                    raw_drag = 0.0;
                    ctx.data_mut(|d| {
                        d.insert_temp(swipe_id, 0.0f32);
                        d.insert_temp(swipe_y_id, 0.0f32);
                    });
                }

                let swipe_vis = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_swipe_vis"),
                    raw_drag * 0.40,
                    SpringSpec::FAST_SPATIAL,
                );

                // Clipped cover + wide 2-line track metadata
                let info_clip = Rect::from_min_max(
                    pos2(mini_rect.left() + 4.0, mini_rect.top()),
                    pos2(
                        (play_rect.left() - 6.0).max(mini_rect.left() + 40.0),
                        (mini_rect.bottom() - 16.0).max(mini_rect.top() + 20.0),
                    ),
                );
                let cover_size = (40.0 * mini_t.clamp(0.6, 1.0)).min(40.0);
                let cover_rect = Rect::from_center_size(
                    pos2(mini_rect.left() + 30.0 + swipe_vis, y_mid),
                    vec2(cover_size, cover_size),
                );
                let automix_tr = state
                    .automix_visual_transition
                    .as_ref()
                    .filter(|v| v.to_track_id == track.id)
                    .cloned();
                let automix_elapsed = automix_tr
                    .as_ref()
                    .map(|v| v.elapsed_secs(std::time::Instant::now()));
                let automix_dissolve = automix_elapsed.map(automix_dissolve_weights);
                if automix_tr.is_some() {
                    ctx.request_repaint();
                }

                ui.scope_builder(UiBuilder::new().max_rect(info_clip), |ui| {
                    ui.set_clip_rect(info_clip);
                    if let (Some(vtr), Some(dw)) = (automix_tr.as_ref(), automix_dissolve) {
                        paint_dissolving_artwork(
                            ui,
                            cover_rect,
                            12.0,
                            mini_alpha,
                            &vtr.from_track,
                            &track,
                            dw,
                            true,
                            &mut state.artwork,
                        );
                    } else {
                        paint_artwork_rect_inner(
                            ui,
                            cover_rect,
                            12.0,
                            None,
                            mini_alpha,
                            track.album_art_uri.as_deref(),
                            Some(track.uri.as_str()),
                            track.file_path.as_deref(),
                            track.palette(),
                            &mut state.artwork,
                        );
                    }
                });

                let info_painter = ui.painter().with_clip_rect(info_clip);
                let tx = cover_rect.right() + 10.0;
                let tw = (info_clip.right() - tx - 2.0).max(24.0);
                let sub_alpha_base = if active_scrub_ms.is_some() {
                    0.95
                } else {
                    0.74
                };
                let sub_raw = if dur_ms > 0 {
                    format!(
                        "{} · {} / {}",
                        track.artist,
                        format_duration_ms(display_pos_ms),
                        format_duration_ms(dur_ms)
                    )
                } else {
                    track.artist.clone()
                };
                if let (Some(vtr), Some(dw)) = (automix_tr.as_ref(), automix_dissolve) {
                    let old_t = truncate_to_width(
                        &info_painter,
                        &vtr.from_track.title,
                        font_bold(13.6),
                        tw,
                    );
                    paint_dissolving_text(
                        &info_painter,
                        pos2(tx, y_mid - 8.5),
                        Align2::LEFT_CENTER,
                        font_bold(13.6),
                        &old_t,
                        theme.on_primary_container,
                        0.48,
                        0.88,
                        dw.out_title_alpha * mini_alpha,
                        dw.out_title_blur,
                    );
                    let old_s = truncate_to_width(
                        &info_painter,
                        &vtr.from_track.artist,
                        font_regular(11.3),
                        tw,
                    );
                    paint_dissolving_text(
                        &info_painter,
                        pos2(tx, y_mid + 8.5),
                        Align2::LEFT_CENTER,
                        font_regular(11.3),
                        &old_s,
                        theme.on_primary_container.gamma_multiply(sub_alpha_base),
                        0.0,
                        0.0,
                        dw.out_sub_alpha * mini_alpha,
                        dw.out_sub_blur,
                    );
                    let new_t = truncate_to_width(&info_painter, &track.title, font_bold(13.6), tw);
                    paint_dissolving_text(
                        &info_painter,
                        pos2(tx, y_mid - 8.5),
                        Align2::LEFT_CENTER,
                        font_bold(13.6),
                        &new_t,
                        theme.on_primary_container,
                        0.48,
                        0.88,
                        dw.in_title_alpha * mini_alpha,
                        dw.in_title_blur,
                    );
                    let new_s = truncate_to_width(&info_painter, &sub_raw, font_regular(11.3), tw);
                    paint_dissolving_text(
                        &info_painter,
                        pos2(tx, y_mid + 8.5),
                        Align2::LEFT_CENTER,
                        font_regular(11.3),
                        &new_s,
                        theme.on_primary_container.gamma_multiply(sub_alpha_base),
                        0.0,
                        0.0,
                        dw.in_sub_alpha * mini_alpha,
                        dw.in_sub_blur,
                    );
                } else {
                    let title_s =
                        truncate_to_width(&info_painter, &track.title, font_bold(13.6), tw);
                    paint_bold_text(
                        &info_painter,
                        pos2(tx, y_mid - 8.5),
                        Align2::LEFT_CENTER,
                        &title_s,
                        13.6,
                        theme.on_primary_container.gamma_multiply(mini_alpha),
                    );
                    let sub_s = truncate_to_width(&info_painter, &sub_raw, font_regular(11.3), tw);
                    info_painter.text(
                        pos2(tx, y_mid + 8.5),
                        Align2::LEFT_CENTER,
                        sub_s,
                        font_regular(11.3),
                        theme
                            .on_primary_container
                            .gamma_multiply(sub_alpha_base * mini_alpha),
                    );
                }

                // Subtle directional swipe cue when dragging horizontally
                let cue_alpha =
                    ((raw_drag.abs() - 14.0) / 30.0).clamp(0.0, 1.0) * 0.72 * mini_alpha;
                if cue_alpha > 0.05 {
                    let (cue_pos, cue_ic) = if raw_drag < 0.0 {
                        (pos2(info_clip.right() - 12.0, y_mid), Icon::Next)
                    } else {
                        (pos2(mini_rect.left() + 14.0, y_mid), Icon::Prev)
                    };
                    paint_icon(
                        &info_painter,
                        cue_pos,
                        14.0,
                        cue_ic,
                        theme.primary.gamma_multiply(cue_alpha),
                    );
                }

                // Morphing Squircle↔Circle Play/Pause button
                let play_resp = ui.interact(
                    play_rect,
                    Id::unique("dock_play_toggle"),
                    if dock_vis > 0.7 {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let play_morph = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_morph"),
                    if state.playback.is_playing { 1.0 } else { 0.0 },
                    SpringSpec::DEFAULT_SPATIAL,
                );
                let play_sc = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_press"),
                    if play_resp.is_pointer_button_down_on() {
                        0.88
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                let play_draw =
                    Rect::from_center_size(play_rect.center(), play_rect.size() * play_sc);
                let play_r =
                    egui::lerp(18.0f32..=12.0f32, play_morph.clamp(0.0, 1.0)).round() as u8;
                ui.painter().rect_filled(
                    play_draw,
                    CornerRadius::same(play_r),
                    theme.primary.gamma_multiply(mini_alpha),
                );
                paint_icon(
                    ui.painter(),
                    play_draw.center(),
                    15.5 * play_sc,
                    if state.playback.is_playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    theme.on_primary.gamma_multiply(mini_alpha),
                );

                // Dedicated Next Track button
                let next_resp = ui.interact(
                    next_rect,
                    Id::unique("dock_next_track"),
                    if dock_vis > 0.7 {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let next_sc = animate_spring(
                    ctx,
                    Id::unique("m3e_mini_next_press"),
                    if next_resp.is_pointer_button_down_on() {
                        0.86
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                if next_resp.is_pointer_button_down_on() || next_resp.hovered() {
                    ui.painter().circle_filled(
                        next_rect.center(),
                        15.0 * next_sc,
                        theme.on_primary_container.gamma_multiply(0.10 * mini_alpha),
                    );
                }
                paint_icon(
                    ui.painter(),
                    next_rect.center(),
                    16.0 * next_sc,
                    Icon::Next,
                    theme.on_primary_container.gamma_multiply(0.86 * mini_alpha),
                );

                // Layer 2: Creative Per-Track Acoustic Micro-Waveform Progress Scrubber
                if mini_h > 44.0 {
                    let wave_rect = Rect::from_min_max(
                        pos2(mini_rect.left() + 18.0, mini_rect.bottom() - 15.0),
                        pos2(mini_rect.right() - 18.0, mini_rect.bottom() - 4.5),
                    );
                    let (wave_seed, wave_prog, wave_v_scale) = if active_scrub_ms.is_none()
                        && scrub_expand <= 0.05
                        && let (Some(vtr), Some(el)) = (automix_tr.as_ref(), automix_elapsed)
                    {
                        let wm = automix_waveform_morph_state(el);
                        if wm.use_incoming {
                            (track_waveform_seed(&track.id), prog, wm.vertical_scale)
                        } else {
                            (
                                track_waveform_seed(&vtr.from_track.id),
                                vtr.from_progress,
                                wm.vertical_scale,
                            )
                        }
                    } else {
                        (track_waveform_seed(&track.id), prog, 1.0)
                    };
                    paint_acoustic_waveform_progress_scaled(
                        ui.painter(),
                        wave_rect,
                        wave_seed,
                        wave_prog,
                        play_energy,
                        wave_phase,
                        theme.primary.gamma_multiply(mini_alpha),
                        theme
                            .on_primary_container
                            .gamma_multiply((if theme.dark { 0.24 } else { 0.19 }) * mini_alpha),
                        theme.primary.gamma_multiply(mini_alpha),
                        scrub_expand,
                        wave_v_scale,
                    );
                }

                // Dispatch mini-player interactions cleanly
                if play_resp.clicked() {
                    state.engine.toggle_play_pause();
                } else if next_resp.clicked() {
                    state.engine.skip_next();
                } else if open_resp.clicked() && raw_drag.abs() < 6.0 {
                    state.show_now_playing = true;
                }
            }

            // ===== Lower Unified Navigation Strip (smoothly collapses to 0dp on sub-pages) =====
            if nav_t > 0.02 {
                let nav_top = dock_rect.top() + outer_pad + mini_h + gap_h;
                let nav_clip =
                    Rect::from_min_size(pos2(inner_left, nav_top), vec2(inner_w, nav_h.max(0.0)));
                let nav_alpha = smoothstep(0.18, 0.90, nav_t) * eff_vis;
                let nav_dy = -(1.0 - nav_t) * 10.0;
                // Logical full-height 44dp strip tucked smoothly inside `nav_clip`
                let nav_full_rect = Rect::from_min_size(
                    pos2(inner_left, nav_top + nav_dy),
                    vec2(inner_w, nav_h_full),
                );
                let nav_painter = ui.painter().with_clip_rect(nav_clip);

                let half_w = (inner_w - 4.0) * 0.5;
                let active_idx = if state.bottom_tab == BusicBottomTab::Home {
                    0.0f32
                } else {
                    1.0f32
                };
                let pill_t = animate_spring(
                    ctx,
                    Id::unique("m3e_dock_indicator"),
                    active_idx,
                    SpringSpec::DEFAULT_SPATIAL,
                );

                // Sliding MD3 `secondary_container` rounded indicator pill
                let ind_rect = Rect::from_min_size(
                    pos2(
                        nav_full_rect.left() + 2.0 + pill_t.clamp(0.0, 1.0) * half_w,
                        nav_full_rect.top() + 2.0,
                    ),
                    vec2(half_w, nav_h_full - 4.0),
                );
                nav_painter.rect_filled(
                    ind_rect,
                    CornerRadius::same(20),
                    theme.secondary_container.gamma_multiply(nav_alpha),
                );

                let tabs = [
                    (
                        BusicBottomTab::Home,
                        Icon::HomeFilled,
                        Icon::Home,
                        state.t("首页", "Home"),
                    ),
                    (
                        BusicBottomTab::Mine,
                        Icon::PersonFilled,
                        Icon::Person,
                        state.t("我的", "Mine"),
                    ),
                ];

                let interactive_nav = show_nav && nav_t > 0.65 && eff_vis > 0.7 && !np_taking_mini;
                for (i, (tab, active_icon, inactive_icon, label)) in tabs.into_iter().enumerate() {
                    let tab_rect = Rect::from_min_size(
                        pos2(
                            nav_full_rect.left() + 2.0 + i as f32 * half_w,
                            nav_full_rect.top(),
                        ),
                        vec2(half_w, nav_h_full),
                    );
                    let resp = ui.interact(
                        tab_rect.intersect(nav_clip),
                        Id::unique(("dock_tab", i)),
                        if interactive_nav {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let tab_sc = animate_spring(
                        ctx,
                        Id::unique(("dock_tab_sc", i)),
                        if resp.is_pointer_button_down_on() {
                            0.93
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    let active = state.bottom_tab == tab;
                    let fg = if active {
                        theme.on_secondary_container
                    } else {
                        theme.on_surface_variant
                    }
                    .gamma_multiply(nav_alpha);

                    let label_font = if active {
                        font_bold(12.8)
                    } else {
                        font_medium(12.8)
                    };
                    let galley = nav_painter.layout_no_wrap(label.to_string(), label_font, fg);
                    let icon_sz = 18.0 * tab_sc;
                    let gap_il = 6.0;
                    let content_w = icon_sz + gap_il + galley.size().x;
                    let start_x = tab_rect.center().x - content_w * 0.5;
                    let cy = tab_rect.center().y;

                    paint_icon(
                        &nav_painter,
                        pos2(start_x + icon_sz * 0.5, cy),
                        icon_sz,
                        if active { active_icon } else { inactive_icon },
                        fg,
                    );
                    let text_x = start_x + icon_sz + gap_il;
                    if active {
                        paint_bold_text(
                            &nav_painter,
                            pos2(text_x, cy),
                            Align2::LEFT_CENTER,
                            label,
                            12.8,
                            fg,
                        );
                    } else {
                        paint_medium_text(
                            &nav_painter,
                            pos2(text_x, cy),
                            Align2::LEFT_CENTER,
                            label,
                            12.8,
                            fg,
                        );
                    }

                    if interactive_nav && resp.clicked() {
                        state.switch_bottom_tab(tab);
                    }
                }
            }
        });
}

/// Material 3 Expressive Modal Bottom Sheet. Returns `true` if dismissed.
pub fn modal_bottom_sheet(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    max_height_fraction: f32,
    theme: &BusicTheme,
    bottom_inset: f32,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let mut dismissed = false;
    let screen = ctx.content_rect();

    let backdrop_id = Id::unique((id, "backdrop"));
    let sheet_id = Id::unique((id, "sheet"));

    egui::Area::new(backdrop_id)
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 142));
            if resp.clicked() {
                dismissed = true;
            }
        });

    let ime_bottom = ctx.data(|d| d.get_temp::<f32>(ime_bottom_id()).unwrap_or(0.0));
    let top_inset = ctx.data(|d| d.get_temp::<f32>(top_inset_id()).unwrap_or(0.0));
    let ime_lift = if ime_bottom > 1.0 {
        ime_bottom
    } else if bottom_inset > 72.0 {
        bottom_inset
    } else {
        0.0
    };

    let sheet_w = screen.width().min(540.0);
    let content_w = (sheet_w - 36.0).max(160.0);
    let max_above_ime = (screen.height() - ime_lift - top_inset.max(16.0) - 18.0).max(180.0);
    let sheet_max_h = (screen.height() * max_height_fraction)
        .max(220.0)
        .min(max_above_ime);
    let frame_bottom_pad: i8 = if ime_lift > 1.0 {
        16
    } else {
        bottom_inset.clamp(20.0, 64.0).round() as i8
    };

    let sheet_resp = egui::Area::new(sheet_id)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -ime_lift))
        .constrain(true)
        .show(ctx, |ui| {
            ui.set_max_width(sheet_w);
            egui::Frame::new()
                .fill(theme.surface_container_low)
                .corner_radius(CornerRadius {
                    nw: 28,
                    ne: 28,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin {
                    left: 18,
                    right: 18,
                    top: 10,
                    bottom: frame_bottom_pad,
                })
                .show(ui, |ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    ui.set_max_height(sheet_max_h);

                    ui.vertical_centered(|ui| {
                        let (hrect, _) = ui.allocate_exact_size(vec2(36.0, 4.0), Sense::hover());
                        ui.painter().rect_filled(
                            hrect,
                            CornerRadius::same(2),
                            theme.outline_variant,
                        );
                    });
                    ui.add_space(10.0);

                    if !title.is_empty() {
                        ui.horizontal(|ui| {
                            bold_label(ui, title, 19.5, theme.on_surface);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(
                                    ui,
                                    34.0,
                                    Icon::Close,
                                    14.0,
                                    theme.surface_container_high,
                                    theme.on_surface_variant,
                                )
                                .clicked()
                                {
                                    dismissed = true;
                                }
                            });
                        });
                        ui.add_space(12.0);
                    }

                    content(ui);
                });
        });
    if ime_lift > 1.0 {
        // Paint a subtle 12dp matching apron flush under the lifted sheet to prevent
        // any 1px dark seam against the Android keyboard edge during 120Hz IME animation.
        let r = sheet_resp.response.rect;
        let apron = Rect::from_min_size(pos2(r.left(), r.bottom() - 1.0), vec2(r.width(), 12.0));
        ctx.layer_painter(egui::LayerId::new(Order::Foreground, sheet_id))
            .rect_filled(apron, 0.0, theme.surface_container_low);
    }
    ctx.move_to_top(egui::LayerId::new(Order::Foreground, sheet_id));

    dismissed
}

pub fn paint_vertical_gradient(
    painter: &egui::Painter,
    rect: Rect,
    top: Color32,
    mid: Color32,
    bottom: Color32,
) {
    let mut mesh = Mesh::default();
    let y_mid = rect.center().y;
    let v0 = mesh.vertices.len() as u32;
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(pos2(rect.left(), y_mid), mid);
    mesh.colored_vertex(pos2(rect.right(), y_mid), mid);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);

    mesh.add_triangle(v0, v0 + 1, v0 + 2);
    mesh.add_triangle(v0 + 1, v0 + 3, v0 + 2);
    mesh.add_triangle(v0 + 2, v0 + 3, v0 + 4);
    mesh.add_triangle(v0 + 3, v0 + 5, v0 + 4);
    painter.add(Shape::mesh(mesh));
}

pub fn paint_toast(ctx: &egui::Context, msg: &str, top_inset: f32, theme: &BusicTheme) {
    let screen = ctx.content_rect();
    egui::Area::new(Id::unique("busic_toast"))
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_TOP, vec2(0.0, top_inset + 14.0))
        .interactable(false)
        .show(ctx, |ui| {
            let max_w = (screen.width() - 48.0).max(160.0);
            egui::Frame::new()
                .fill(theme.inverse_surface)
                .corner_radius(CornerRadius::same(22))
                .inner_margin(Margin::symmetric(18, 10))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    medium_label(ui, msg, 13.5, theme.inverse_on_surface);
                });
        });
}

pub fn truncate_to_width(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    max_width: f32,
) -> String {
    let g = painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE);
    if g.size().x <= max_width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand: String = chars[..mid].iter().collect::<String>() + "…";
        let w = painter
            .layout_no_wrap(cand, font.clone(), Color32::WHITE)
            .size()
            .x;
        if w <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        "…".to_string()
    } else {
        chars[..lo].iter().collect::<String>() + "…"
    }
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8,
    )
}
