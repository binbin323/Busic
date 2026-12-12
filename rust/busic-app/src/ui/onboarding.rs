use busic_core::i18n::AppLanguageOption;
use busic_core::model::{Md3ColorSeed, ThemeColorSource, ThemeMode};
use egui::{
    Align2, Color32, CornerRadius, Id, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui,
    UiBuilder, pos2, vec2,
};

use crate::platform::PermissionKind;
use crate::state::BusicState;
use crate::ui::components::{
    bold_label, connected_button_group, paint_bold_text, paint_medium_text,
};
use crate::ui::icons::{Icon, paint_icon, paint_icon_rotated};
use crate::ui::motion::{SpringSpec, animate_spring, animate_spring_from, set_spring_state};
use crate::ui::shapes::{paint_scallop, segmented_item_radius};
use crate::ui::theme::{BusicTheme, font_bold, font_regular};

const TOTAL_STEPS: usize = 4;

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
    paint_icon(
        ui.painter(),
        center,
        36.0,
        Icon::MusicNote,
        theme.on_primary,
    );

    paint_bold_text(
        ui.painter(),
        pos2(rect.center().x, center.y + 88.0),
        Align2::CENTER_CENTER,
        "Busic",
        34.0,
        theme.on_surface,
    );
    ui.ctx().request_repaint();
}

fn finish_onboarding(state: &mut BusicState) {
    state.has_completed_onboarding = true;
    state.home_entrance_epoch = state.home_entrance_epoch.wrapping_add(1);
    state.mark_dirty();
    state.flush_persistence();
    state.trigger_local_scan();
}

pub fn show_onboarding(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    let rect = ui.max_rect();
    let time_s = ctx.input(|i| i.time) as f32;

    // Pure solid dynamic-color canvas adapting seamlessly to Wallpaper / Artwork / Preset & Light / Dark
    ui.painter().rect_filled(rect, 0.0, theme.surface);

    // Track step transitions for smooth directional slide & fade entrance
    let step = state.onboarding_step.min(TOTAL_STEPS - 1);
    let step_mem_id = Id::unique("onb_step_tracker");
    let (prev_step, dir_sign) = ctx.data_mut(|d| {
        let (last_s, last_dir) = d
            .get_temp::<(usize, f32)>(step_mem_id)
            .unwrap_or((step, 1.0));
        let next_dir = if step > last_s {
            1.0
        } else if step < last_s {
            -1.0
        } else {
            last_dir
        };
        d.insert_temp(step_mem_id, (step, next_dir));
        (last_s, next_dir)
    });
    let enter_id = Id::unique("onb_step_enter");
    if step != prev_step {
        set_spring_state(&ctx, enter_id, 0.0, 0.0);
    }

    let step_t =
        animate_spring_from(&ctx, enter_id, 0.0, 1.0, SpringSpec::DEFAULT_SPATIAL).clamp(0.0, 1.0);
    let slide_dx = (1.0 - step_t) * 28.0 * dir_sign;

    let top_pad = state.insets.top.max(20.0) + 14.0;
    let bot_pad = state.insets.bottom.max(20.0) + 18.0;
    let side_pad = 22.0;
    let content_w = (rect.width() - side_pad * 2.0).max(220.0);

    // ===== 1. Top Bar: Spring-Morphing Step Pills =====
    let header_rect = Rect::from_min_size(
        pos2(rect.left() + side_pad, rect.top() + top_pad),
        vec2(content_w, 34.0),
    );
    let mut pill_x = header_rect.left();
    let pill_cy = header_rect.center().y;
    for i in 0..TOTAL_STEPS {
        let target_w = if i == step { 30.0 } else { 8.0 };
        let w = animate_spring(
            &ctx,
            Id::unique(("onb_dot_w", i)),
            target_w,
            SpringSpec::DEFAULT_SPATIAL,
        )
        .clamp(7.0, 34.0);
        let r = Rect::from_center_size(pos2(pill_x + w * 0.5, pill_cy), vec2(w, 7.0));
        let fill = if i == step {
            theme.primary
        } else if i < step {
            theme.primary.gamma_multiply(0.45)
        } else {
            theme.on_surface.gamma_multiply(0.16)
        };
        ui.painter().rect_filled(r, CornerRadius::same(4), fill);
        pill_x += w + 6.0;
    }

    // ===== 2. Middle Stage Body (Scroll-Safe, Smooth Step Slide + Fade) =====
    let footer_h = 56.0;
    let footer_rect = Rect::from_min_size(
        pos2(rect.left() + side_pad, rect.bottom() - bot_pad - footer_h),
        vec2(content_w, footer_h),
    );
    let body_rect = Rect::from_min_max(
        pos2(rect.left() + side_pad, header_rect.bottom() + 14.0),
        pos2(rect.right() - side_pad, footer_rect.top() - 16.0),
    );

    let shifted_body = body_rect.translate(vec2(slide_dx, 0.0));
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(shifted_body));
    body_ui.set_clip_rect(body_rect.expand2(vec2(6.0, 2.0)));
    body_ui.multiply_opacity(step_t.clamp(0.05, 1.0));

    ScrollArea::vertical()
        .id_salt(("onb_step_scroll", step))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .max_height(body_rect.height().max(220.0))
        .auto_shrink([false, false])
        .show(&mut body_ui, |ui| {
            ui.set_width(content_w);
            match step {
                0 => paint_step_welcome(ui, state, theme, time_s, content_w),
                1 => paint_step_permissions(ui, state, theme),
                2 => paint_step_personalize(ui, state, theme),
                _ => paint_step_ready(ui, state, theme, time_s, content_w),
            }
            ui.add_space(12.0);
        });

    // ===== 3. Anchored Bottom Action Bar (Back Pill + Tactile Primary CTA) =====
    if step > 0 {
        let back_w = 104.0;
        let back_rect = Rect::from_min_size(footer_rect.min, vec2(back_w, 52.0));
        let back_resp = ui.interact(back_rect, Id::unique("onb_back_btn"), Sense::click());
        let bsc = animate_spring(
            &ctx,
            Id::unique("onb_back_sc"),
            if back_resp.is_pointer_button_down_on() {
                0.94
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let bdraw = Rect::from_center_size(back_rect.center(), back_rect.size() * bsc);
        ui.painter()
            .rect_filled(bdraw, CornerRadius::same(26), theme.surface_container_high);
        let back_lbl = state.t("上一步", "Back");
        paint_icon(
            ui.painter(),
            pos2(bdraw.left() + 24.0, bdraw.center().y),
            16.0 * bsc,
            Icon::Back,
            theme.on_surface,
        );
        paint_medium_text(
            ui.painter(),
            pos2(bdraw.left() + 38.0, bdraw.center().y),
            Align2::LEFT_CENTER,
            back_lbl,
            14.5,
            theme.on_surface,
        );
        if back_resp.clicked() {
            state.onboarding_step = step.saturating_sub(1);
        }
    }

    let is_last = step >= TOTAL_STEPS - 1;
    let cta_w = if step == 0 {
        content_w
    } else {
        (content_w - 116.0).max(150.0)
    };
    let cta_rect = Rect::from_min_size(
        pos2(footer_rect.right() - cta_w, footer_rect.top()),
        vec2(cta_w, 52.0),
    );
    let cta_resp = ui.interact(cta_rect, Id::unique("onb_next_cta"), Sense::click());
    let csc = animate_spring(
        &ctx,
        Id::unique("onb_cta_sc"),
        if cta_resp.is_pointer_button_down_on() {
            0.96
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let cdraw = Rect::from_center_size(cta_rect.center(), cta_rect.size() * csc);
    ui.painter()
        .rect_filled(cdraw, CornerRadius::same(26), theme.primary);

    let cta_lbl = if is_last {
        state.t("开始聆听", "Start Listening")
    } else if step == 0 {
        state.t("开启探索", "Get Started")
    } else {
        state.t("继续", "Continue")
    };
    let cg = ui
        .painter()
        .layout_no_wrap(cta_lbl.to_string(), font_bold(15.5), theme.on_primary);
    let icon_gap = 22.0;
    let start_x = cdraw.center().x - (cg.size().x + icon_gap) * 0.5;
    paint_bold_text(
        ui.painter(),
        pos2(start_x, cdraw.center().y),
        Align2::LEFT_CENTER,
        cta_lbl,
        15.5,
        theme.on_primary,
    );
    paint_icon(
        ui.painter(),
        pos2(start_x + cg.size().x + 14.0, cdraw.center().y),
        16.5 * csc,
        if is_last {
            Icon::Play
        } else {
            Icon::ChevronRight
        },
        theme.on_primary,
    );

    if cta_resp.clicked() {
        if is_last {
            finish_onboarding(state);
        } else {
            state.onboarding_step = (step + 1).min(TOTAL_STEPS - 1);
        }
    }
}

/// Step 0: Editorial Hero Sonic Emblem + Pure Rust Feature Highlights
fn paint_step_welcome(
    ui: &mut Ui,
    state: &BusicState,
    theme: &BusicTheme,
    time_s: f32,
    content_w: f32,
) {
    ui.add_space(10.0);

    // Expressive animated Sonic Emblem with flanking rhythmic sound bars
    ui.ctx().request_repaint();
    let (stage, _) = ui.allocate_exact_size(vec2(content_w, 168.0), Sense::hover());
    let c = stage.center();
    let pulse = 1.0 + 0.035 * (time_s * 2.2).sin();

    // Flanking animated mini acoustic equalizer bars
    let bar_heights = [0.42f32, 0.82, 0.56];
    for side in [-1.0f32, 1.0f32] {
        for (i, &h_base) in bar_heights.iter().enumerate() {
            let bx = c.x + side * (62.0 + i as f32 * 9.0);
            let anim = 0.65 + 0.35 * (time_s * 3.6 + i as f32 * 1.15 + side).sin().abs();
            let bh = 28.0 * h_base * anim;
            let br = Rect::from_center_size(pos2(bx, c.y), vec2(4.2, bh));
            ui.painter().rect_filled(
                br,
                CornerRadius::same(2),
                theme.primary.gamma_multiply(0.38 - i as f32 * 0.08),
            );
        }
    }

    // Dual-layer rotating organic emblem + crisp IconPark music note
    paint_scallop(
        ui.painter(),
        c,
        49.0 * pulse,
        42.5 * pulse,
        8,
        time_s * 0.26,
        theme.primary_container,
    );
    paint_scallop(
        ui.painter(),
        c,
        36.0,
        31.5,
        8,
        -time_s * 0.16,
        theme.primary,
    );
    paint_icon(ui.painter(), c, 30.0, Icon::MusicNote, theme.on_primary);

    ui.add_space(12.0);
    ui.vertical_centered(|ui| {
        bold_label(ui, "Busic", 34.0, theme.on_surface);
        ui.add_space(6.0);
        ui.label(
            RichText::new(state.t(
                "由 Rust 驱动的纯净原生音乐播放器",
                "A pure native music player powered by Rust",
            ))
            .size(15.0)
            .color(theme.on_surface_variant),
        );
    });

    ui.add_space(28.0);

    // Compact 3-highlight feature cards (clean, factual, zero jargon!)
    let highlights = [
        (
            Icon::Disc,
            theme.primary_container,
            theme.on_primary_container,
            state.t("原生无损解码", "Native Lossless Playback"),
            state.t(
                "内置纯 Rust 音频内核，流畅播放 FLAC / MP3 / M4A 等多种格式",
                "Pure Rust audio engine built for smooth, low-latency lossless playback",
            ),
        ),
        (
            Icon::Lyrics,
            theme.tertiary_container,
            theme.on_tertiary_container,
            state.t("逐字同步歌词", "Word-by-Word Lyrics"),
            state.t(
                "支持逐字节奏渲染、翻译与音译智能分辨，长按自由多选复制",
                "Synced karaoke lyrics with smart translation/romaji detection and multi-select copy",
            ),
        ),
        (
            Icon::Sliders,
            theme.secondary_container,
            theme.on_secondary_container,
            state.t("Breeze 端侧分轨", "Breeze On-Device Stems"),
            state.t(
                "本地实时分离人声与伴奏，随时自由微调听感",
                "Real-time on-device vocal and accompaniment separation anytime",
            ),
        ),
    ];

    ui.spacing_mut().item_spacing.y = 3.0;
    for (idx, (ic, ibg, ifg, title, desc)) in highlights.into_iter().enumerate() {
        egui::Frame::new()
            .fill(theme.surface_container_low)
            .corner_radius(segmented_item_radius(idx, 3, 24, 6))
            .inner_margin(Margin::symmetric(14, 13))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (ib, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                    ui.painter().rect_filled(ib, CornerRadius::same(14), ibg);
                    paint_icon(ui.painter(), ib.center(), 19.0, ic, ifg);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        bold_label(ui, title, 14.8, theme.on_surface);
                        ui.label(
                            RichText::new(desc)
                                .size(12.2)
                                .color(theme.on_surface_variant),
                        );
                    });
                });
            });
    }
    ui.spacing_mut().item_spacing.y = 10.0;
}

/// Step 1: Permissions Setup with Live Granted Summary
fn paint_step_permissions(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    paint_step_header(
        ui,
        Icon::Headphones,
        theme.primary_container,
        theme.on_primary_container,
        state.t("就绪所需权限", "Permissions"),
        state.t(
            "按需授予以下权限以扫描本地曲库、展示系统媒体卡片与响应耳机控制。",
            "Grant permissions as needed to scan local tracks, show media controls, and handle headset events.",
        ),
        theme,
    );

    let perms = [
        (
            PermissionKind::Audio,
            Icon::MusicNote,
            state.t("读取本地音频", "Local Audio Access"),
            state.t(
                "扫描设备中的 FLAC / MP3 / M4A 歌曲与封面",
                "Scan local tracks and embedded covers",
            ),
        ),
        (
            PermissionKind::Notification,
            Icon::Info,
            state.t("播放通知", "Playback Notifications"),
            state.t(
                "在状态栏与锁屏展示实时媒体播放控制",
                "Display live media controls on lock screen",
            ),
        ),
        (
            PermissionKind::Bluetooth,
            Icon::Headphones,
            state.t("蓝牙耳机状态", "Bluetooth Audio"),
            state.t(
                "识别蓝牙耳机断开事件并自动暂停播放",
                "Auto-pause when Bluetooth headsets disconnect",
            ),
        ),
    ];

    let granted_cnt = perms
        .iter()
        .filter(|(k, _, _, _)| state.platform.has_permission(*k))
        .count();

    ui.add_space(16.0);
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
                    let (ib, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                    ui.painter().rect_filled(
                        ib,
                        CornerRadius::same(14),
                        if granted {
                            theme.primary
                        } else {
                            theme.primary_container
                        },
                    );
                    paint_icon(
                        ui.painter(),
                        ib.center(),
                        19.0,
                        if granted { Icon::Check } else { ic },
                        if granted {
                            theme.on_primary
                        } else {
                            theme.on_primary_container
                        },
                    );
                    ui.add_space(8.0);

                    let btn_reserve = 82.0;
                    let text_w = (ui.available_width() - btn_reserve).max(90.0);
                    ui.allocate_ui(vec2(text_w, 42.0), |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            bold_label(ui, title, 14.8, theme.on_surface);
                            ui.label(
                                RichText::new(desc)
                                    .size(12.0)
                                    .color(theme.on_surface_variant),
                            );
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lbl = if granted {
                            state.t("已开启", "On")
                        } else {
                            state.t("授权", "Allow")
                        };
                        let (br, resp) = ui.allocate_exact_size(
                            vec2(68.0, 34.0),
                            if granted {
                                Sense::hover()
                            } else {
                                Sense::click()
                            },
                        );
                        ui.painter().rect_filled(
                            br,
                            CornerRadius::same(17),
                            if granted {
                                theme.secondary_container
                            } else {
                                theme.primary
                            },
                        );
                        paint_medium_text(
                            ui.painter(),
                            br.center(),
                            Align2::CENTER_CENTER,
                            lbl,
                            12.8,
                            if granted {
                                theme.on_secondary_container
                            } else {
                                theme.on_primary
                            },
                        );
                        if !granted && resp.clicked() {
                            state.platform.request_permission(kind);
                        }
                    });
                });
            });
    }
    ui.spacing_mut().item_spacing.y = 10.0;

    ui.add_space(12.0);
    let summary = if state.is_zh() {
        format!("已开启 {granted_cnt} / 3 项 · 后续也可随时在系统设置中调整")
    } else {
        format!("{granted_cnt} of 3 granted · You can change these anytime in Settings")
    };
    ui.label(
        RichText::new(summary)
            .size(12.2)
            .color(theme.on_surface_variant.gamma_multiply(0.82)),
    );
}

/// Step 2: Personalize Language, Theme Mode & Dynamic Color Source (Live Real-Time Preview)
fn paint_step_personalize(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    paint_step_header(
        ui,
        Icon::Palette,
        theme.tertiary_container,
        theme.on_tertiary_container,
        state.t("定制外观与语言", "Personalize"),
        state.t(
            "选择顺手的语言与配色风格，所有更改都会实时生效。",
            "Choose your preferred language and appearance. Changes apply immediately.",
        ),
        theme,
    );

    ui.add_space(16.0);
    ui.spacing_mut().item_spacing.y = 3.0;

    // Card 0: App Language
    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(segmented_item_radius(0, 3, 24, 6))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                paint_icon(ui.painter(), ir.center(), 17.0, Icon::Globe, theme.primary);
                ui.add_space(6.0);
                bold_label(ui, state.t("界面语言", "Language"), 14.8, theme.on_surface);
            });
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

    // Card 1: Theme Mode
    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(segmented_item_radius(1, 3, 24, 6))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                paint_icon(
                    ui.painter(),
                    ir.center(),
                    17.0,
                    Icon::Palette,
                    theme.primary,
                );
                ui.add_space(6.0);
                bold_label(
                    ui,
                    state.t("深浅色主题", "Appearance"),
                    14.8,
                    theme.on_surface,
                );
            });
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

    // Card 2: Dynamic Color Source (Preset swatches shown cleanly only when Preset is active)
    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(segmented_item_radius(2, 3, 24, 6))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                paint_icon(
                    ui.painter(),
                    ir.center(),
                    17.0,
                    Icon::Sparkles,
                    theme.primary,
                );
                ui.add_space(6.0);
                bold_label(
                    ui,
                    state.t("动态取色来源", "Color Source"),
                    14.8,
                    theme.on_surface,
                );
            });
            ui.add_space(10.0);
            if let Some(src) = connected_button_group(
                ui,
                "onb_color_src",
                &[
                    (
                        ThemeColorSource::Wallpaper,
                        state.t("壁纸取色", "Wallpaper"),
                    ),
                    (ThemeColorSource::Artwork, state.t("专辑封面", "Artwork")),
                    (ThemeColorSource::Preset, state.t("预设色阶", "Preset")),
                ],
                state.settings.color_source,
                theme,
            ) {
                state.set_color_source(src);
            }

            if state.settings.color_source == ThemeColorSource::Preset {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for seed in Md3ColorSeed::ALL {
                        let [r, g, b] = seed.seed_rgb();
                        let col = Color32::from_rgb(r, g, b);
                        let selected = state.settings.color_seed == seed;
                        let (sr, resp) = ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
                        if selected {
                            ui.painter()
                                .circle_stroke(sr.center(), 20.0, Stroke::new(2.4, col));
                        }
                        ui.painter().circle_filled(sr.center(), 16.0, col);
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
            }
        });
    ui.spacing_mut().item_spacing.y = 10.0;
}

/// Step 3: Celebratory Finale Ready to Enter Busic
fn paint_step_ready(
    ui: &mut Ui,
    state: &BusicState,
    theme: &BusicTheme,
    time_s: f32,
    content_w: f32,
) {
    ui.add_space(28.0);
    ui.ctx().request_repaint();
    let (stage, _) = ui.allocate_exact_size(vec2(content_w, 176.0), Sense::hover());
    let c = stage.center();
    let pulse = 1.0 + 0.03 * (time_s * 2.4).sin();

    // Clean rotating organic bloom + gentle orbiting stars
    paint_scallop(
        ui.painter(),
        c,
        54.0 * pulse,
        46.5 * pulse,
        10,
        time_s * 0.22,
        theme.tertiary_container,
    );
    paint_scallop(
        ui.painter(),
        c,
        39.0,
        34.0,
        10,
        -time_s * 0.14,
        theme.primary,
    );
    paint_icon(ui.painter(), c, 30.0, Icon::Check, theme.on_primary);

    // Subtle twinkling IconPark star accents around the bloom
    for (ang, dist, sz) in [(0.65f32, 68.0f32, 13.0f32), (3.85, 66.0, 11.0)] {
        let a = ang + time_s * 0.18;
        let sp = pos2(c.x + a.cos() * dist, c.y + a.sin() * dist);
        paint_icon_rotated(
            ui.painter(),
            sp,
            sz,
            Icon::Sparkles,
            time_s * 0.4,
            theme.tertiary.gamma_multiply(0.75),
        );
    }

    ui.add_space(18.0);
    ui.vertical_centered(|ui| {
        bold_label(
            ui,
            state.t("一切就绪", "You're All Set"),
            30.0,
            theme.on_surface,
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(state.t(
                "由 Rust 驱动的纯净音乐空间已准备就绪，现在开始聆听吧。",
                "Your pure music space powered by Rust is ready. Enjoy listening.",
            ))
            .size(14.8)
            .color(theme.on_surface_variant),
        );
    });

    ui.add_space(28.0);

    // Compact readiness summary pill card
    let local_count = state.local_tracks.len();
    let status_text = if local_count > 0 {
        if state.is_zh() {
            format!("已就绪 · 检测到 {local_count} 首本地音频")
        } else {
            format!("Ready · {local_count} local tracks discovered")
        }
    } else if state.platform.has_permission(PermissionKind::Audio) {
        state
            .t(
                "已授权音频读取 · 进入后自动扫描曲库",
                "Audio access ready · Library will scan on entry",
            )
            .to_string()
    } else {
        state
            .t(
                "进入后随时可在首页探索或添加音乐源",
                "Explore music or add audio sources anytime",
            )
            .to_string()
    };

    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(CornerRadius::same(22))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (ib, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                ui.painter()
                    .rect_filled(ib, CornerRadius::same(12), theme.primary_container);
                paint_icon(
                    ui.painter(),
                    ib.center(),
                    17.0,
                    Icon::MusicNote,
                    theme.on_primary_container,
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(status_text)
                        .font(font_regular(13.2))
                        .color(theme.on_surface),
                );
            });
        });
}

fn paint_step_header(
    ui: &mut Ui,
    icon: Icon,
    badge_bg: Color32,
    badge_fg: Color32,
    title: &str,
    subtitle: &str,
    theme: &BusicTheme,
) {
    ui.add_space(6.0);
    let (ib, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
    ui.painter()
        .rect_filled(ib, CornerRadius::same(18), badge_bg);
    paint_icon(ui.painter(), ib.center(), 24.0, icon, badge_fg);
    ui.add_space(16.0);
    bold_label(ui, title, 28.0, theme.on_surface);
    ui.add_space(6.0);
    ui.label(
        RichText::new(subtitle)
            .size(14.0)
            .color(theme.on_surface_variant),
    );
}
