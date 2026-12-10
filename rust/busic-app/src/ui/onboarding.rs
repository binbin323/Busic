use busic_core::i18n::AppLanguageOption;
use busic_core::model::{Md3ColorSeed, ThemeMode};
use egui::{Align2, Color32, CornerRadius, Margin, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::platform::PermissionKind;
use crate::state::BusicState;
use crate::ui::components::{
    bold_label, connected_button_group, filled_pill_button, paint_bold_text, pill_button,
};
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::shapes::{paint_scallop, segmented_item_radius};
use crate::ui::theme::BusicTheme;

pub fn show_splash(ui: &mut Ui, theme: &BusicTheme) {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, theme.surface);
    let center = pos2(rect.center().x, rect.center().y - 26.0);
    let t = ui.ctx().input(|i| i.time) as f32;
    let rot = t * 0.55;
    let pulse = 1.0 + 0.045 * (t * 2.6).sin();

    paint_scallop(
        ui.painter(),
        center,
        62.0 * pulse,
        54.0 * pulse,
        8,
        -rot * 0.45,
        theme.primary_container,
    );
    paint_scallop(ui.painter(), center, 44.0, 38.0, 8, rot, theme.primary);
    paint_icon(ui.painter(), center, 38.0, Icon::MusicNote, theme.on_primary);

    paint_bold_text(
        ui.painter(),
        pos2(rect.center().x, center.y + 88.0),
        Align2::CENTER_CENTER,
        "Busic",
        34.0,
        theme.on_surface,
    );
}

pub fn show_onboarding(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, theme.surface);
    let rot = ui.ctx().input(|i| i.time) as f32 * 0.35;

    egui::Frame::new()
        .inner_margin(Margin {
            left: 22,
            right: 22,
            top: (state.insets.top as i8).max(24) + 16,
            bottom: (state.insets.bottom as i8).max(24) + 14,
        })
        .show(ui, |ui| {
            ui.set_min_size(vec2(rect.width() - 44.0, rect.height() - 80.0));

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for i in 0..4 {
                    let w = if i == state.onboarding_step { 34.0 } else { 10.0 };
                    let (r, _) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
                    ui.painter().rect_filled(
                        r,
                        CornerRadius::same(4),
                        if i <= state.onboarding_step {
                            theme.primary
                        } else {
                            theme.surface_container_highest
                        },
                    );
                }
            });

            ui.add_space(28.0);

            match state.onboarding_step {
                0 => {
                    let (badge, _) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::hover());
                    paint_scallop(
                        ui.painter(),
                        badge.center(),
                        42.0,
                        36.0,
                        8,
                        rot,
                        theme.primary_container,
                    );
                    paint_scallop(
                        ui.painter(),
                        badge.center(),
                        31.0,
                        26.5,
                        8,
                        -rot * 0.5,
                        theme.primary,
                    );
                    paint_icon(
                        ui.painter(),
                        badge.center(),
                        28.0,
                        Icon::MusicNote,
                        theme.on_primary,
                    );
                    ui.add_space(22.0);
                    bold_label(
                        ui,
                        state.t("欢迎使用 Busic", "Welcome to Busic"),
                        30.0,
                        theme.on_surface,
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(state.t(
                            "全新 Material 3 Expressive 视觉与纯 Rust 原生音频内核，支持无损解码、逐字卡拉 OK 歌词与 Breeze 端侧实时人声分轨。",
                            "Material 3 Expressive design powered by a pure Rust audio engine with lossless playback, karaoke lyrics, and on-device Breeze stem separation.",
                        ))
                        .size(15.0)
                        .color(theme.on_surface_variant),
                    );
                }
                1 => {
                    bold_label(
                        ui,
                        state.t("权限设置", "Permissions"),
                        28.0,
                        theme.on_surface,
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(state.t(
                            "按需授予权限以扫描本地无损音频、展示系统媒体卡片与耳机控制。",
                            "Grant permissions as needed to scan local music and display media controls.",
                        ))
                        .size(14.0)
                        .color(theme.on_surface_variant),
                    );
                    ui.add_space(18.0);

                    let perms = [
                        (
                            PermissionKind::Audio,
                            Icon::MusicNote,
                            state.t("读取本地音频", "Read Local Audio"),
                            state.t("扫描设备内的 FLAC / MP3 / M4A 歌曲", "Scan local audio files"),
                        ),
                        (
                            PermissionKind::Notification,
                            Icon::Info,
                            state.t("播放通知", "Playback Notifications"),
                            state.t("展示锁屏与状态栏媒体播放卡片", "Show lock-screen media controls"),
                        ),
                        (
                            PermissionKind::Bluetooth,
                            Icon::Headphones,
                            state.t("蓝牙耳机控制", "Bluetooth Audio"),
                            state.t("检测耳机连接与拔出自动暂停", "Detect headset disconnect events"),
                        ),
                    ];
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (idx, (kind, ic, title, desc)) in perms.into_iter().enumerate() {
                        let granted = state.platform.has_permission(kind);
                        egui::Frame::new()
                            .fill(theme.surface_container_low)
                            .corner_radius(segmented_item_radius(idx, 3, 24, 6))
                            .inner_margin(Margin::symmetric(14, 14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (ib, _) =
                                        ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                                    ui.painter().rect_filled(
                                        ib,
                                        CornerRadius::same(13),
                                        theme.primary_container,
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        ib.center(),
                                        18.0,
                                        ic,
                                        theme.on_primary_container,
                                    );
                                    ui.add_space(6.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        bold_label(ui, title, 15.0, theme.on_surface);
                                        ui.label(
                                            RichText::new(desc)
                                                .size(12.2)
                                                .color(theme.on_surface_variant),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if granted {
                                                let _ = filled_pill_button(
                                                    ui,
                                                    state.t("已授权", "Granted"),
                                                    Some(Icon::Check),
                                                    theme.secondary_container,
                                                    theme.on_secondary_container,
                                                );
                                            } else if pill_button(
                                                ui,
                                                state.t("授权", "Allow"),
                                                true,
                                                theme,
                                            )
                                            .clicked()
                                            {
                                                state.platform.request_permission(kind);
                                            }
                                        },
                                    );
                                });
                            });
                    }
                    ui.spacing_mut().item_spacing.y = 10.0;
                }
                2 => {
                    bold_label(
                        ui,
                        state.t("个性外观与语言", "Personalize"),
                        28.0,
                        theme.on_surface,
                    );
                    ui.add_space(16.0);

                    ui.spacing_mut().item_spacing.y = 3.0;
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(0, 3, 24, 6))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            bold_label(ui, state.t("界面语言", "App Language"), 14.5, theme.on_surface);
                            ui.add_space(10.0);
                            if let Some(opt) = connected_button_group(
                                ui,
                                "onb_lang",
                                &[
                                    (AppLanguageOption::System, state.t("跟随系统", "System")),
                                    (AppLanguageOption::Chinese, "中文"),
                                    (AppLanguageOption::English, "English"),
                                ],
                                state.language_option,
                                theme,
                            ) {
                                state.set_language(opt);
                            }
                        });

                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(1, 3, 24, 6))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            bold_label(ui, state.t("主题模式", "Theme Mode"), 14.5, theme.on_surface);
                            ui.add_space(10.0);
                            if let Some(mode) = connected_button_group(
                                ui,
                                "onb_theme",
                                &[
                                    (ThemeMode::System, state.t("跟随系统", "System")),
                                    (ThemeMode::Light, state.t("浅色", "Light")),
                                    (ThemeMode::Dark, state.t("深色", "Dark")),
                                ],
                                state.settings.theme_mode,
                                theme,
                            ) {
                                state.set_theme_mode(mode);
                            }
                        });

                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(2, 3, 24, 6))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            bold_label(
                                ui,
                                state.t("默认 MD3E 主题色", "Default MD3E Color"),
                                14.5,
                                theme.on_surface,
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                for seed in Md3ColorSeed::ALL {
                                    let [r, g, b] = seed.seed_rgb();
                                    let col = Color32::from_rgb(r, g, b);
                                    let selected = state.settings.color_seed == seed;
                                    let (sr, resp) =
                                        ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
                                    if selected {
                                        ui.painter().circle_stroke(
                                            sr.center(),
                                            20.5,
                                            Stroke::new(2.4, col),
                                        );
                                    }
                                    ui.painter().circle_filled(sr.center(), 16.5, col);
                                    if selected {
                                        paint_icon(
                                            ui.painter(),
                                            sr.center(),
                                            15.0,
                                            Icon::Check,
                                            Color32::WHITE,
                                        );
                                    }
                                    if resp.clicked() {
                                        state.set_color_seed(seed);
                                    }
                                }
                            });
                        });
                    ui.spacing_mut().item_spacing.y = 10.0;
                }
                _ => {
                    let (badge, _) = ui.allocate_exact_size(vec2(88.0, 88.0), Sense::hover());
                    paint_scallop(
                        ui.painter(),
                        badge.center(),
                        40.0,
                        33.5,
                        4,
                        0.39,
                        theme.tertiary_container,
                    );
                    paint_scallop(
                        ui.painter(),
                        badge.center(),
                        29.0,
                        24.5,
                        4,
                        0.39,
                        theme.tertiary,
                    );
                    paint_icon(
                        ui.painter(),
                        badge.center(),
                        26.0,
                        Icon::Check,
                        theme.on_tertiary,
                    );
                    ui.add_space(22.0);
                    bold_label(ui, state.t("一切就绪", "All Set"), 30.0, theme.on_surface);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(state.t(
                            "现在就开始享受灵动、纯净的 MD3E 原生音乐体验吧。",
                            "Enjoy an expressive, pure-Rust native music experience.",
                        ))
                        .size(15.0)
                        .color(theme.on_surface_variant),
                    );
                }
            }

            ui.add_space(32.0);

            ui.horizontal(|ui| {
                if state.onboarding_step > 0 {
                    if filled_pill_button(
                        ui,
                        state.t("上一步", "Back"),
                        None,
                        theme.surface_container_high,
                        theme.on_surface,
                    )
                    .clicked()
                    {
                        state.onboarding_step -= 1;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let next_label = if state.onboarding_step >= 3 {
                        state.t("开始使用", "Get Started")
                    } else {
                        state.t("下一步", "Next")
                    };
                    if filled_pill_button(
                        ui,
                        next_label,
                        None,
                        theme.primary,
                        theme.on_primary,
                    )
                    .clicked()
                    {
                        if state.onboarding_step >= 3 {
                            state.has_completed_onboarding = true;
                            state.mark_dirty();
                            state.flush_persistence();
                            state.trigger_local_scan();
                        } else {
                            state.onboarding_step += 1;
                        }
                    }
                });
            });
        });
}
