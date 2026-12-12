use busic_core::model::{StemEngineStatus, StemPreset, StemSeparationConfig};
use egui::{
    Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, RichText, Sense, Stroke, pos2, vec2,
};

use crate::state::BusicState;
use crate::ui::components::{
    bold_label, connected_button_group, lerp_color, modal_bottom_sheet, paint_bold_text,
    toggle_switch, tonal_card_frame,
};
use crate::ui::theme::BusicTheme;

/// Exact 61-bar fixed waveform amplitudes for Breeze live stem balance slider.
const FIXED_WAVEFORM_AMPLITUDES: [f32; 61] = [
    0.16, 0.24, 0.34, 0.28, 0.44, 0.52, 0.38, 0.62, 0.48, 0.72, 0.58, 0.42, 0.68, 0.80, 0.64, 0.46,
    0.74, 0.88, 0.70, 0.54, 0.82, 0.94, 0.76, 0.60, 0.86, 0.98, 0.78, 0.66, 0.90, 0.84, 1.00, 0.84,
    0.90, 0.66, 0.78, 0.98, 0.86, 0.60, 0.76, 0.94, 0.82, 0.54, 0.70, 0.88, 0.74, 0.46, 0.64, 0.80,
    0.68, 0.42, 0.58, 0.72, 0.48, 0.62, 0.38, 0.52, 0.44, 0.28, 0.34, 0.24, 0.16,
];

pub fn show_stem_mixer_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state
        .t("Breeze 人声分轨", "Breeze Vocal Separation")
        .to_string();
    let time_s = ctx.input(|i| i.time) as f32;
    let dismissed = modal_bottom_sheet(
        ctx,
        "stem_mixer_sheet",
        &title,
        0.74,
        theme,
        state.insets.bottom,
        |ui| {
            let mut cfg = state.stem_config;
            let status = state.stem_status;

            // MD3E Tonal Status Card with painted vector status indicator + M3E Checked Switch
            tonal_card_frame(theme.surface_container, 24)
                .inner_margin(Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            bold_label(
                                ui,
                                state.t("端侧 ONNX 实时分离", "On-Device ONNX Live Separation"),
                                15.0,
                                theme.on_surface,
                            );
                            let (status_text, dot_color, pulse) = match status {
                                StemEngineStatus::Idle => (
                                    state.t(
                                        "待机 · 开启后实时分离人声与伴奏",
                                        "Idle · Enable for live separation",
                                    ),
                                    theme.outline,
                                    false,
                                ),
                                StemEngineStatus::Buffering => (
                                    state.t(
                                        "正在初始化 Breeze ONNX 引擎…",
                                        "Initializing Breeze ONNX engine…",
                                    ),
                                    theme.tertiary,
                                    true,
                                ),
                                StemEngineStatus::Active => (
                                    state.t(
                                        "Breeze 引擎运行中 · 低延迟",
                                        "Breeze engine active · low latency",
                                    ),
                                    theme.primary,
                                    true,
                                ),
                                StemEngineStatus::Unsupported => (
                                    state.t(
                                        "当前音频采样率不支持分轨",
                                        "Sample rate unsupported for separation",
                                    ),
                                    theme.error,
                                    false,
                                ),
                                StemEngineStatus::Failed => (
                                    state.t(
                                        "ONNX 运行时不可用，已自动降级为原声",
                                        "ONNX unavailable; playing original mix",
                                    ),
                                    theme.error,
                                    false,
                                ),
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (dr, _) =
                                    ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                                if pulse {
                                    let halo_r = 4.5 + 2.2 * (time_s * 3.5).sin().abs();
                                    ui.painter().circle_filled(
                                        dr.center(),
                                        halo_r,
                                        Color32::from_rgba_unmultiplied(
                                            dot_color.r(),
                                            dot_color.g(),
                                            dot_color.b(),
                                            55,
                                        ),
                                    );
                                }
                                ui.painter().circle_filled(dr.center(), 3.8, dot_color);
                                ui.label(RichText::new(status_text).size(12.0).color(if pulse {
                                    dot_color
                                } else {
                                    theme.on_surface_variant
                                }));
                            });
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut enabled = cfg.enabled;
                            if toggle_switch(ui, &mut enabled, theme).changed() {
                                cfg.enabled = enabled;
                                if !enabled {
                                    cfg = StemSeparationConfig::from_preset(StemPreset::Original);
                                } else if (cfg.vocal_gain - 1.0).abs() < 1e-4
                                    && (cfg.accompaniment_gain - 1.0).abs() < 1e-4
                                {
                                    cfg = StemSeparationConfig::from_preset(
                                        StemPreset::Accompaniment,
                                    );
                                }
                                state.update_stem_config(cfg);
                            }
                        });
                    });
                });

            ui.add_space(16.0);

            // Expressive Balance Readout (single crisp non-wrapping row)
            let balance = cfg.balance();
            let badge = if state.is_zh() {
                cfg.badge_label()
            } else {
                match cfg.active_preset() {
                    StemPreset::Original => "Original",
                    StemPreset::VocalsOnly => "Vocals Only",
                    StemPreset::Accompaniment => "Instrumental",
                    StemPreset::KaraokeGuide => "Karaoke Guide",
                    StemPreset::Custom => "Custom Mix",
                }
            };
            let readout = format!(
                "{badge} · {} {}% / {} {}%",
                state.t("人声", "V"),
                (cfg.vocal_gain * 100.0).round() as i32,
                state.t("伴奏", "A"),
                (cfg.accompaniment_gain * 100.0).round() as i32
            );
            let (read_rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            paint_bold_text(
                ui.painter(),
                pos2(read_rect.left() + 2.0, read_rect.center().y),
                Align2::LEFT_CENTER,
                state.t("纯人声", "Vocals"),
                13.0,
                if balance < -0.1 {
                    theme.primary
                } else {
                    theme.on_surface_variant
                },
            );
            paint_bold_text(
                ui.painter(),
                read_rect.center(),
                Align2::CENTER_CENTER,
                &readout,
                12.5,
                theme.on_surface,
            );
            paint_bold_text(
                ui.painter(),
                pos2(read_rect.right() - 2.0, read_rect.center().y),
                Align2::RIGHT_CENTER,
                state.t("纯伴奏", "Inst"),
                13.0,
                if balance > 0.1 {
                    theme.tertiary
                } else {
                    theme.on_surface_variant
                },
            );

            ui.add_space(8.0);

            // MD3E 61-Bar Interactive Tonal Waveform Balance Slider (primary -> tertiary gradient)
            let slider_w = ui.available_width();
            let slider_h = 86.0;
            let (rect, resp) =
                ui.allocate_exact_size(vec2(slider_w, slider_h), Sense::click_and_drag());

            if resp.clicked() || resp.dragged() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let norm = ((pos.x - (rect.left() + 14.0)) / (rect.width() - 28.0).max(1.0))
                        .clamp(0.0, 1.0);
                    let raw = norm * 2.0 - 1.0;
                    let snapped = if raw.abs() < 0.045 { 0.0 } else { raw };
                    let updated = StemSeparationConfig::from_balance(snapped, true);
                    state.update_stem_config(updated);
                    cfg = updated;
                }
            }

            let cur_bal = if cfg.enabled { cfg.balance() } else { 0.0 };
            let pad_x = 14.0;
            let inner_w = (rect.width() - pad_x * 2.0).max(60.0);
            let thumb_x = rect.left() + pad_x + ((cur_bal + 1.0) * 0.5) * inner_w;
            let center_x = rect.center().x;

            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(24), theme.surface_container_high);

            let count = FIXED_WAVEFORM_AMPLITUDES.len();
            let step = inner_w / count as f32;
            let bar_w = (step * 0.56).clamp(2.2, 4.0);
            let max_bar_h = rect.height() * 0.60;

            for (i, &amp) in FIXED_WAVEFORM_AMPLITUDES.iter().enumerate() {
                let x = rect.left() + pad_x + (i as f32 + 0.5) * step;
                let dist_thumb = ((x - thumb_x).abs() / 28.0).min(1.0);
                let boost = 1.0 + 0.14 * (1.0 - dist_thumb) * (1.0 - dist_thumb);
                let h = (amp * max_bar_h * boost).clamp(6.0, rect.height() - 18.0);
                let bar_rect = Rect::from_center_size(pos2(x, rect.center().y), vec2(bar_w, h));
                let active_span = (x >= center_x.min(thumb_x)) && (x <= center_x.max(thumb_x));
                let color = if cfg.enabled && active_span {
                    let grad_t = ((x - center_x).abs() / (inner_w * 0.5)).clamp(0.0, 1.0);
                    lerp_color(theme.primary, theme.tertiary, grad_t)
                } else {
                    theme.outline_variant
                };
                painter.rect_filled(bar_rect, CornerRadius::same(2), color);
            }

            // Center detent tick
            painter.line_segment(
                [
                    pos2(center_x, rect.top() + 9.0),
                    pos2(center_x, rect.bottom() - 9.0),
                ],
                Stroke::new(1.2, theme.outline.gamma_multiply(0.45)),
            );

            // MD3E Vertical Capsule Thumb with surface halo
            let thumb_color = if cfg.enabled {
                lerp_color(theme.primary, theme.tertiary, cur_bal.abs())
            } else {
                theme.outline
            };
            let halo_rect = Rect::from_center_size(
                pos2(thumb_x, rect.center().y),
                vec2(12.0, rect.height() - 10.0),
            );
            painter.rect_filled(
                halo_rect,
                CornerRadius::same(6),
                theme.surface_container_low,
            );
            let thumb_rect = Rect::from_center_size(
                pos2(thumb_x, rect.center().y),
                vec2(5.5, rect.height() - 16.0),
            );
            painter.rect_filled(thumb_rect, CornerRadius::same(3), thumb_color);

            ui.add_space(16.0);

            if let Some(preset) = connected_button_group(
                ui,
                "breeze_presets",
                &[
                    (StemPreset::VocalsOnly, state.t("纯人声", "Vocals")),
                    (StemPreset::Original, state.t("原声", "Original")),
                    (StemPreset::KaraokeGuide, state.t("导唱", "Guide")),
                    (StemPreset::Accompaniment, state.t("纯伴奏", "Inst")),
                ],
                cfg.active_preset(),
                theme,
            ) {
                state.update_stem_config(StemSeparationConfig::from_preset(preset));
            }

            ui.add_space(10.0);
            ui.label(
                RichText::new(state.t(
                    "滑动波形条向左增强人声、向右淡出人声保留伴奏，居中自动吸附原声。",
                    "Slide left for vocals, right for accompaniment. Snaps magnetically to center.",
                ))
                .size(12.0)
                .color(theme.on_surface_variant),
            );
        },
    );

    if dismissed {
        state.show_stem_mixer_sheet = false;
    }
}
